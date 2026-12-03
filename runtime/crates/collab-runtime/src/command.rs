//! Transactions and local command execution (RM4.2 item 1 split; RM4.6 P3, BK5).
//!
//! A transaction stages its commands in an overlay (`OpenTransaction::stage` and `layers`) that holds
//! only the entries it touched and no handle on the live stores, and the commit installs that overlay
//! after the incremental validation of its entries. A single text or comment command stages and
//! installs the same way without opening a transaction. Nothing clones the runtime, a base map, or an
//! entry that the change did not touch, and every operation is atomic (the kernel checks before it
//! writes, a text operation validates before its first write, and the placement reducer refuses an
//! entry without changing), so a refused command leaves its overlay as it was.

use super::*;
use crate::affected::ComponentBefore;
use crate::budget::{count_breach, BudgetLimit, PlacementTouch, StagedBudget};
use crate::causal::{AuthoringCausalContext, GraphCausalContext};
use crate::document::OpenTransaction;
use crate::lower::lower_command_ops;
use crate::materialize::{
    apply_operation_to_materialized, change_metadata_from_transaction, transaction_id_for,
};
use crate::overlay::{
    CowRead, CowWrite, MaterializedCowReads, MaterializedRefsMut, MaterializedState, Stage,
};
use crate::patches::{
    component_patches, is_component_command, mark_patches_of_appended, mark_texts_before,
    patches_for_command, PlacementChange,
};
use crate::replay::rebuild_materialized_state;
use crate::stage::{validate_staged_change, Touched};

/// Error returned by persist-before-install authoring and undo/redo commits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StagedCommitError<E> {
    Runtime(CollabError),
    ConflictingDefinitions,
    Persist(E),
}

/// Whether `command` places a component (operation 128), so that a transaction forks the placement
/// reducer before it runs the step.
fn is_placement_command(command: &Command) -> bool {
    matches!(
        command,
        Command::AttachComponent { .. }
            | Command::MoveComponent { .. }
            | Command::DetachComponent { .. }
            | Command::TombstoneComponent { .. }
            | Command::RestoreComponent { .. }
    )
}

impl DocumentRuntime {
    pub fn transact(
        &mut self,
        metadata: TransactionMetadata,
        commands: &[Command],
    ) -> Result<CommitResult> {
        let result = self.transact_deferred_hash(metadata, commands)?;
        let state_hash = self.state_hash()?;
        Ok(result.with_state_hash(state_hash))
    }

    pub fn transact_deferred_hash(
        &mut self,
        metadata: TransactionMetadata,
        commands: &[Command],
    ) -> Result<DeferredCommitResult> {
        // Reject exhausted convenience transactions before allocating a handle
        // or building previews which could not possibly be committed.
        self.ensure_mutation_capacity()?;
        self.next_sequence
            .checked_add(1)
            .ok_or(CollabError::ActorSequenceExhausted)?;
        if let [command] = commands {
            // A component-layer patch is a difference of states (register outcome, placement
            // reducer, registry), so such a command takes the transaction path that computes the
            // patches from the applied state (ADR-0022 decision 9). A text or comment command
            // computes its exact patches before the apply.
            if !is_component_command(command) && self.queued_remote_changes.is_empty() {
                // The inverse of the command is read before the command changes the state.
                let inverses = if metadata.undoable {
                    match OperationId::new(self.actor_id, self.next_sequence, 0) {
                        Ok(creating) => crate::undo_stack::capture_inverse(
                            command,
                            MaterializedCowReads {
                                component_kernel: &self.component_kernel,
                                texts: CowRead::Base(self.texts.as_map()),
                                comments: CowRead::Base(self.comments.as_map()),
                            },
                            creating,
                            &AuthoringCausalContext::new(
                                &self.graph,
                                self.actor_id,
                                self.next_sequence,
                            ),
                        ),
                        Err(_) => Vec::new(),
                    }
                } else {
                    Vec::new()
                };
                let result =
                    self.commit_single_command_deferred_hash(metadata.clone(), command.clone())?;
                self.undo_stack.record(&metadata, inverses);
                return Ok(result);
            }
        }
        // A refused convenience transaction leaves the runtime as it was, the handle counter
        // included.
        let handle_counter = self.next_transaction_handle;
        let handle = self.begin_transaction(metadata)?;
        for command in commands {
            if let Err(error) = self.execute(handle, command.clone()) {
                self.abort(handle)?;
                self.next_transaction_handle = handle_counter;
                return Err(error);
            }
        }
        let result = self.commit_deferred_hash(handle);
        if result.is_err() {
            let _ = self.abort(handle);
            self.next_transaction_handle = handle_counter;
        }
        result
    }

    /// The creating operations (129 and 80) among `operations`, in operation order.
    pub(crate) fn creating_operation_ids(
        &self,
        actor_id: collab_types::ActorId,
        actor_sequence: u64,
        operations: &[Operation],
    ) -> Vec<Creating> {
        creating_operations(actor_id, actor_sequence, 0, operations)
    }

    /// The identities that the creating operations of a committed change created: the component,
    /// then its owned texts in field-name order, or the comment thread (ADR-0022 decision 2.1).
    pub(crate) fn created_identities(&self, creating: &[Creating]) -> Vec<CreatedIdentity> {
        created_identities_in(&self.component_kernel, creating)
    }

    /// Stages `operations` (the first operation of the change authored here) over the live stores
    /// with the authoring causal context, validates the touched entries, and returns the stage
    /// ready to install with the components and slots that its placements touched. A failure drops
    /// the stage and removes the placement entries it inserted.
    pub(crate) fn stage_authored(
        &mut self,
        actor_id: collab_types::ActorId,
        actor_sequence: u64,
        operations: &[Operation],
    ) -> Result<(Stage, PlacementTouch)> {
        let places = operations
            .iter()
            .any(|operation| matches!(operation, Operation::ComponentPlacement(_)));
        let mut stage = self.begin_stage();
        if places {
            // The reducer reports the components and slots that the placements touch, for the growth
            // bound of the change (`budget.rs`).
            self.component_kernel.begin_placement_delta();
        }
        let staged = {
            let causal = AuthoringCausalContext::new(&self.graph, actor_id, actor_sequence);
            let applied: Result<()> = operations.iter().enumerate().try_for_each(|(index, op)| {
                let operation_id = OperationId::new(
                    actor_id,
                    actor_sequence,
                    u32::try_from(index).map_err(|_| CollabError::InvalidOperationIndex)?,
                )?;
                apply_operation_to_materialized(
                    stage.refs_mut(&mut self.component_kernel, &self.texts, &self.comments),
                    operation_id,
                    self.scope_id,
                    op,
                    &causal,
                )
            });
            applied.and_then(|()| {
                let mut touched = Touched::default();
                touched.add_operations(actor_id, actor_sequence, 0, operations);
                let (texts, comments) = stage.reads(&self.texts, &self.comments);
                validate_staged_change(
                    &self.component_kernel,
                    texts,
                    comments,
                    self.scope_id,
                    &touched,
                    &causal,
                )
            })
        };
        let touch = if places {
            PlacementTouch::of(&self.component_kernel.take_placement_delta())
        } else {
            PlacementTouch::default()
        };
        if let Err(error) = staged {
            let causal = AuthoringCausalContext::new(&self.graph, actor_id, actor_sequence);
            self.component_kernel.abort_window(&causal)?;
            return Err(error);
        }
        Ok((stage, touch))
    }

    /// Stages the authored change `record` (see `stage_authored`) and applies the local reserve of
    /// rule B-2 to the staged state: a refusal drops the stage and leaves the runtime as it was, the
    /// error class of any other refusal of a command.
    pub(crate) fn stage_authored_checked(
        &mut self,
        record: &ChangeRecord,
        operations: &[Operation],
    ) -> Result<(Stage, StagedBudget)> {
        let actor_id = record.body().actor_id();
        let actor_sequence = record.body().actor_sequence();
        let (stage, touch) = self.stage_authored(actor_id, actor_sequence, operations)?;
        let thresholds = self.thresholds(BudgetLimit::LocalReserve);
        let growth = self.growth_of(record, operations, touch);
        match self.judge_staged(&thresholds, growth, &stage, || {
            self.graph_with_local(record)
        }) {
            Ok(staged) => Ok((stage, staged)),
            Err(error) => {
                drop(stage);
                let causal = AuthoringCausalContext::new(&self.graph, actor_id, actor_sequence);
                self.component_kernel.abort_window(&causal)?;
                Err(error)
            }
        }
    }

    /// The local reserve of rule B-2 for an authored change that applies through the replicated path
    /// because remote changes wait for their dependencies (rule B-1 keeps that path free of budgets,
    /// and the change may satisfy a waiting one). The change is staged exactly as the plain path
    /// stages it and judged on the staged state, so the two paths decide alike; a refusal returns
    /// the error with nothing mutated, and an admitted change has its stage discarded whole
    /// (overlays dropped, reducer entries removed newest first, registry and layers restored) before
    /// the replicated apply writes the change. The work is done twice only while changes are pending.
    pub(crate) fn require_local_reserve_on_stage(
        &mut self,
        record: &ChangeRecord,
        operations: &[Operation],
    ) -> Result<()> {
        let actor_id = record.body().actor_id();
        let actor_sequence = record.body().actor_sequence();
        let (stage, _) = self.stage_authored_checked(record, operations)?;
        drop(stage);
        let causal = AuthoringCausalContext::new(&self.graph, actor_id, actor_sequence);
        self.component_kernel.abort_window(&causal)
    }

    pub(crate) fn commit_single_command_deferred_hash(
        &mut self,
        metadata: TransactionMetadata,
        command: Command,
    ) -> Result<DeferredCommitResult> {
        self.ensure_mutation_capacity()?;
        self.next_sequence
            .checked_add(1)
            .ok_or(CollabError::ActorSequenceExhausted)?;
        let actor_sequence = self.next_sequence;
        let reads = MaterializedCowReads {
            component_kernel: &self.component_kernel,
            texts: CowRead::Base(self.texts.as_map()),
            comments: CowRead::Base(self.comments.as_map()),
        };
        let first = OperationId::new(self.actor_id, actor_sequence, 0)?;
        let operations = lower_command_ops(&command, reads, first)?;
        let mut patches = patches_for_command(&command, reads, first)?;
        // The texts that a mark command writes, as they are before the stage installs.
        let mark_before =
            mark_texts_before(&operations, |text_id| self.texts.get(text_id).cloned());
        let creating = self.creating_operation_ids(self.actor_id, actor_sequence, &operations);
        let body = self.new_change_body(ChangeBodyInit {
            document_id: self.document_id,
            scope_id: self.scope_id,
            actor_id: self.actor_id,
            actor_sequence,
            dependencies: self.graph.canonical_dependencies_for_actor(self.actor_id),
            transaction_id: transaction_id_for(self.actor_id, actor_sequence),
            metadata: change_metadata_from_transaction(metadata),
            operations: operations.clone(),
        })?;
        let record = ChangeRecord::from_body(body)?;
        let change_id = record.id();
        let outbound_change = record.canonical_bytes().to_vec();
        // Local authors can satisfy remote pending dependencies. Reuse the
        // shared promotion/quarantine/rollback path so the committed patches
        // include every promoted effect, not just the authored commands.
        if !self.graph.pending().is_empty() {
            self.require_local_acceptance(&record)?;
            self.require_local_reserve_on_stage(&record, &operations)?;
            let applied = self.apply_drained_remote_record(record)?;
            let created = self.created_identities(&creating);
            return Ok(DeferredCommitResult {
                change_id,
                outbound_change,
                patches: applied.patches,
                created,
            });
        }
        self.install_authored(record, &operations)?;
        // A mark command reports the winners that it changed, from the text before and after.
        let causal = GraphCausalContext::new(&self.graph);
        for (text_id, before) in &mark_before {
            if let Some(after) = self.texts.get(text_id) {
                patches.extend(mark_patches_of_appended(before, after, &causal));
            }
        }
        let created = self.created_identities(&creating);
        Ok(DeferredCommitResult {
            change_id,
            outbound_change,
            patches,
            created,
        })
    }

    /// Stages, validates, and installs the change `record`, which this runtime authored with the
    /// operations `operations` and which waits on nothing. The limits of the record are judged first,
    /// as its admission to the graph judges them, so the error precedence of the graph is kept. The
    /// graph takes the record after the staged change validates and before it installs: a refusal of
    /// either leaves the runtime as it was.
    fn install_authored(&mut self, record: ChangeRecord, operations: &[Operation]) -> Result<()> {
        record.validate_limits(&self.config)?;
        let actor_sequence = record.body().actor_sequence();
        let change_id = record.id();
        let (stage, staged) = self.stage_authored_checked(&record, operations)?;
        self.finish_authored(record, change_id, actor_sequence, stage, staged)
            .map(|_| ())
    }

    /// Ingests the record of an authored change whose stage validated, and installs the stage. A
    /// local change never replaces an accepted fork winner, so a rebuild is not expected; if the
    /// graph asks for one, the stage is dropped, the stores are rebuilt from the graph, and the
    /// state before the call is returned.
    pub(crate) fn finish_authored(
        &mut self,
        record: ChangeRecord,
        change_id: ChangeId,
        actor_sequence: u64,
        stage: Stage,
        staged: StagedBudget,
    ) -> Result<Option<MaterializedState>> {
        let actor_id = record.body().actor_id();
        match self.graph.ingest_local_record(record, &self.config) {
            Ok(IngestStatus::Accepted {
                rebuild_required: false,
                ..
            }) => {}
            Ok(IngestStatus::Accepted {
                rebuild_required: true,
                ..
            }) => {
                drop(stage);
                let causal = AuthoringCausalContext::new(&self.graph, actor_id, actor_sequence);
                self.component_kernel.abort_window(&causal)?;
                self.next_sequence = actor_sequence + 1;
                let rebuilt = rebuild_materialized_state(&self.graph, self.rebuild_base.as_ref())?;
                let before = self.take_materialized();
                self.install_materialized(rebuilt);
                self.rebuild_dependency_edges_from_graph();
                self.bump_revision();
                return Ok(Some(before));
            }
            Ok(other) => {
                let causal = AuthoringCausalContext::new(&self.graph, actor_id, actor_sequence);
                self.component_kernel.abort_window(&causal)?;
                return Err(CollabError::Structural(format!(
                    "local change was not immediately accepted: {other:?}"
                )));
            }
            Err(error) => {
                let causal = AuthoringCausalContext::new(&self.graph, actor_id, actor_sequence);
                self.component_kernel.abort_window(&causal)?;
                return Err(error);
            }
        }
        self.next_sequence = actor_sequence + 1;
        self.dependency_journal.record(change_id);
        self.commit_stage(stage);
        staged.install(&self.budget_upper);
        self.bump_revision();
        Ok(None)
    }

    pub fn begin_transaction(
        &mut self,
        metadata: TransactionMetadata,
    ) -> Result<TransactionHandle> {
        self.begin_transaction_with_budget(metadata, BudgetLimit::LocalReserve)
    }

    pub fn begin_transaction_with_budget(
        &mut self,
        metadata: TransactionMetadata,
        budget_limit: BudgetLimit,
    ) -> Result<TransactionHandle> {
        self.ensure_not_sealed()?;
        let next_handle = self
            .next_transaction_handle
            .checked_add(1)
            .ok_or(CollabError::RevisionExhausted)?;
        let handle = TransactionHandle::new(self.next_transaction_handle)?;
        self.next_transaction_handle = next_handle;
        let sequence = self.next_sequence;
        let transaction = OpenTransaction {
            metadata,
            actor_id: self.actor_id,
            actor_sequence: sequence,
            dependencies: self.graph.canonical_dependencies_for_actor(self.actor_id),
            transaction_id: transaction_id_for(self.actor_id, sequence),
            base_revision: self.revision,
            operations: Vec::new(),
            patches: Vec::new(),
            stage: Stage::default(),
            layers: collab_snapshot::kernel::KernelLayers::default(),
            placement_touch: PlacementTouch::default(),
            inverses: Vec::new(),
            budget_limit,
            preconditions: Vec::new(),
            poisoned: false,
        };
        self.open_transactions.insert(handle, transaction);
        Ok(handle)
    }

    pub fn execute(
        &mut self,
        handle: TransactionHandle,
        command: Command,
    ) -> Result<CommandResult> {
        let transaction = self
            .open_transactions
            .get(&handle)
            .ok_or(CollabError::UnknownTransaction)?;
        if transaction.poisoned
            || transaction.base_revision != self.revision
            || transaction.actor_id != self.actor_id
            || transaction.actor_sequence != self.next_sequence
        {
            return Err(CollabError::StaleTransaction);
        }
        // Disjoint field borrows: the live base maps and the kernel stay readable while the
        // transaction's overlays are written. `execute` drives the overlays only; it never writes
        // the live stores.
        let Self {
            scope_id,
            graph,
            texts,
            comments,
            component_kernel,
            open_transactions,
            snapshot_cache,
            budgets,
            ..
        } = self;
        let transaction = open_transactions
            .get_mut(&handle)
            .ok_or(CollabError::UnknownTransaction)?;
        if is_placement_command(&command) {
            // The dry run of a placement writes a reducer of its own, forked once per transaction,
            // and reads the base one in place, so a held snapshot must not share it.
            *snapshot_cache = std::sync::OnceLock::new();
            component_kernel.fork_placement(&mut transaction.layers);
        }
        let mounted = component_kernel.mount(&mut transaction.layers);
        // The inverse of the step, read from the state that the step is about to change.
        let inverses = if transaction.metadata.undoable {
            match OperationId::new(
                transaction.actor_id,
                transaction.actor_sequence,
                u32::try_from(transaction.operations.len()).unwrap_or(u32::MAX),
            ) {
                Ok(creating) => crate::undo_stack::capture_inverse(
                    &command,
                    MaterializedCowReads {
                        component_kernel: &*component_kernel,
                        texts: CowRead::Overlay {
                            base: texts.as_map(),
                            overlay: &transaction.stage.texts.entries,
                        },
                        comments: CowRead::Overlay {
                            base: comments.as_map(),
                            overlay: &transaction.stage.comments.entries,
                        },
                    },
                    creating,
                    &AuthoringCausalContext::new(
                        graph,
                        transaction.actor_id,
                        transaction.actor_sequence,
                    ),
                ),
                Err(_) => Vec::new(),
            }
        } else {
            Vec::new()
        };
        let step = run_command_step(
            &command,
            *scope_id,
            graph,
            texts,
            comments,
            component_kernel,
            transaction,
        );
        // Rule B-2 / B-3: the counts of the staged state are judged at each step against the
        // transaction's configured budget limit, with the layers still mounted, so the second
        // command of a transaction sees the first. The values and the bytes are judged once, at
        // the commit, on the whole staged state.
        let refusal = match &step {
            Ok(_) => {
                let step_budgets = match transaction.budget_limit {
                    BudgetLimit::Hard => *budgets,
                    BudgetLimit::LocalReserve => budgets.local_reserve(),
                };
                count_breach(component_kernel, &step_budgets)
            }
            Err(_) => None,
        };
        component_kernel.unmount(&mut transaction.layers, mounted);
        let (operations, patches, created, touch) = step?;
        if let Some(error) = refusal {
            // The step was applied to the overlays before it was judged, so the overlays are built
            // again from the operations that were accepted: a refused command leaves the
            // transaction as it was, open and usable.
            restore_overlays(
                *scope_id,
                graph,
                texts,
                comments,
                component_kernel,
                transaction,
            )?;
            return Err(error);
        }
        transaction.inverses.extend(inverses);
        if transaction.metadata.undoable && matches!(command, Command::CreateComponent { .. }) {
            // The identity of a created component is known after the step.
            if let Some(CreatedIdentity::Component(component_id)) = created.first() {
                transaction
                    .inverses
                    .push(crate::undo_stack::Inverse::RetireCreated {
                        component_id: *component_id,
                    });
            }
        }
        transaction.operations.extend(operations);
        transaction.patches.extend(patches.clone());
        transaction.placement_touch = transaction.placement_touch.merge(touch);
        Ok(CommandResult { patches, created })
    }

    pub fn add_precondition(
        &mut self,
        handle: TransactionHandle,
        precondition: collab_types::TransactionPrecondition,
    ) -> Result<()> {
        let transaction = self
            .open_transactions
            .get_mut(&handle)
            .ok_or(CollabError::UnknownTransaction)?;
        transaction.preconditions.push(precondition);
        Ok(())
    }

    pub fn commit(&mut self, handle: TransactionHandle) -> Result<CommitResult> {
        self.commit_with_preconditions(handle, &[])
    }

    pub fn commit_with_preconditions(
        &mut self,
        handle: TransactionHandle,
        preconditions: &[collab_types::TransactionPrecondition],
    ) -> Result<CommitResult> {
        let result = self.commit_deferred_hash_with_preconditions(handle, preconditions)?;
        let state_hash = self.state_hash()?;
        Ok(result.with_state_hash(state_hash))
    }

    pub fn commit_deferred_hash(
        &mut self,
        handle: TransactionHandle,
    ) -> Result<DeferredCommitResult> {
        self.commit_deferred_hash_with_preconditions(handle, &[])
    }

    pub fn commit_deferred_hash_with_preconditions(
        &mut self,
        handle: TransactionHandle,
        preconditions: &[collab_types::TransactionPrecondition],
    ) -> Result<DeferredCommitResult> {
        self.ensure_mutation_capacity()?;
        self.next_sequence
            .checked_add(1)
            .ok_or(CollabError::ActorSequenceExhausted)?;
        let mut transaction = self
            .open_transactions
            .remove(&handle)
            .ok_or(CollabError::UnknownTransaction)?;

        if !self.queued_remote_changes.is_empty() {
            if let Err(error) = self.validate_open_transaction_base(&transaction) {
                if matches!(
                    error,
                    CollabError::StaleTransaction | CollabError::PreconditionFailed { .. }
                ) {
                    transaction.poisoned = true;
                }
                self.open_transactions.insert(handle, transaction);
                self.drain_queued_remote_changes_in_order();
                return Err(error);
            }
            return match self.commit_after_draining_queued_remote(
                &mut transaction,
                preconditions,
                false,
                |_| Ok::<(), ()>(()),
            ) {
                Ok(result) => {
                    self.drain_queued_remote_changes_in_order();
                    Ok(result)
                }
                Err(staged_err) => {
                    let error = match staged_err {
                        StagedCommitError::Runtime(error) => error,
                        StagedCommitError::ConflictingDefinitions => {
                            CollabError::Structural("unexpected definition conflict refusal".into())
                        }
                        StagedCommitError::Persist(()) => unreachable!(),
                    };
                    if matches!(
                        error,
                        CollabError::StaleTransaction | CollabError::PreconditionFailed { .. }
                    ) || self.revision != transaction.base_revision
                    {
                        transaction.poisoned = true;
                    }
                    self.open_transactions.insert(handle, transaction);
                    self.drain_queued_remote_changes_in_order();
                    Err(error)
                }
            };
        }

        if let Err(error) = self
            .check_preconditions(&transaction.preconditions)
            .and_then(|()| self.check_preconditions(preconditions))
        {
            transaction.poisoned = true;
            self.open_transactions.insert(handle, transaction);
            self.drain_queued_remote_changes_in_order();
            return Err(error);
        }
        // A refused commit leaves the transaction open, with its overlay as it was.
        match self.commit_transaction(&mut transaction) {
            Ok(result) => {
                self.undo_stack
                    .record(&transaction.metadata, transaction.inverses);
                self.drain_queued_remote_changes_in_order();
                Ok(result)
            }
            Err(error) => {
                if matches!(
                    error,
                    CollabError::StaleTransaction | CollabError::PreconditionFailed { .. }
                ) {
                    transaction.poisoned = true;
                }
                self.open_transactions.insert(handle, transaction);
                self.drain_queued_remote_changes_in_order();
                Err(error)
            }
        }
    }

    fn validate_open_transaction_base(&self, transaction: &OpenTransaction) -> Result<()> {
        if transaction.poisoned {
            return Err(CollabError::StaleTransaction);
        }
        if transaction.operations.is_empty() {
            return Err(CollabError::EmptyOperations);
        }
        if transaction.actor_id != self.actor_id
            || transaction.actor_sequence != self.next_sequence
            || self.revision != transaction.base_revision
        {
            return Err(CollabError::StaleTransaction);
        }
        Ok(())
    }

    pub(crate) fn check_preconditions(
        &self,
        preconditions: &[collab_types::TransactionPrecondition],
    ) -> Result<()> {
        use collab_snapshot::kernel::ComponentFieldKind;
        use collab_types::TransactionPrecondition;

        for precondition in preconditions {
            match precondition {
                TransactionPrecondition::FrontierEquals(expected) => {
                    if &self.graph.version().heads != expected {
                        return Err(CollabError::PreconditionFailed {
                            reason: "frontier changed".into(),
                        });
                    }
                }
                TransactionPrecondition::TextEquals { text_id, expected } => {
                    let actual = self
                        .texts
                        .get(text_id)
                        .map(|t| t.visible_text())
                        .ok_or_else(|| CollabError::PreconditionFailed {
                            reason: format!("text {text_id} is absent"),
                        })?;
                    if actual != *expected {
                        return Err(CollabError::PreconditionFailed {
                            reason: format!("text {text_id} changed"),
                        });
                    }
                }
                TransactionPrecondition::ComponentLifecycle {
                    component_id,
                    expected,
                } => {
                    let actual = if self
                        .component_kernel
                        .generic_component(*component_id)
                        .is_some()
                    {
                        match self.component_kernel.placement_lifecycle(*component_id) {
                            Some(state) => Some(state),
                            None => self.component_state()?.lifecycle(*component_id).cloned(),
                        }
                    } else {
                        None
                    };
                    if &actual != expected {
                        return Err(CollabError::PreconditionFailed {
                            reason: format!("component {component_id} lifecycle changed"),
                        });
                    }
                }
                TransactionPrecondition::FieldValueEquals {
                    component_id,
                    field,
                    key,
                    expected,
                } => {
                    let Some(component) = self.component_kernel.generic_component(*component_id)
                    else {
                        return Err(CollabError::PreconditionFailed {
                            reason: format!("component {component_id} is absent"),
                        });
                    };
                    let Some(definition) = self
                        .component_kernel
                        .registry()
                        .definition_by_hash(&component.definition_hash())
                    else {
                        return Err(CollabError::PreconditionFailed {
                            reason: format!("component {component_id} definition is absent"),
                        });
                    };
                    let Some(spec) = definition.fields().get(field.as_str()) else {
                        return Err(CollabError::PreconditionFailed {
                            reason: format!("component {component_id} field {field} is absent"),
                        });
                    };
                    let visible = match (&spec.kind, key) {
                        (ComponentFieldKind::ProfileState { .. }, None) => {
                            component.visible_value(field)
                        }
                        (ComponentFieldKind::ProfileMap { .. }, Some(map_key)) => {
                            component.visible_map_value(field, map_key)
                        }
                        _ => {
                            return Err(CollabError::PreconditionFailed {
                                reason: format!(
                                    "component {component_id} field {field} kind mismatch"
                                ),
                            });
                        }
                    };
                    let actual = match visible {
                        Some(value) => MarkValue::Set(value.clone()),
                        None => MarkValue::Clear,
                    };
                    if actual != *expected {
                        return Err(CollabError::PreconditionFailed {
                            reason: format!("component {component_id} field {field} changed"),
                        });
                    }
                }
            }
        }
        Ok(())
    }

    pub(crate) fn drain_queued_remote_changes_in_order(&mut self) {
        while !self.has_live_open_transaction() && !self.queued_remote_changes.is_empty() {
            let held = std::mem::take(&mut self.open_transactions);
            let queued = std::mem::take(&mut self.queued_remote_changes);
            for record in queued {
                let _ = self.apply_drained_remote_record(record);
            }
            self.open_transactions = held;
        }
    }

    pub(crate) fn drain_all_queued_remote_changes_for_commit(&mut self) {
        while !self.queued_remote_changes.is_empty() {
            let held = std::mem::take(&mut self.open_transactions);
            let queued = std::mem::take(&mut self.queued_remote_changes);
            for record in queued {
                let _ = self.apply_drained_remote_record(record);
            }
            self.open_transactions = held;
        }
    }

    fn commit_after_draining_queued_remote<E>(
        &mut self,
        transaction: &mut OpenTransaction,
        extra_preconditions: &[collab_types::TransactionPrecondition],
        refuse_conflicting_definitions: bool,
        persist: impl FnOnce(&Arc<ChangeRecord>) -> std::result::Result<(), E>,
    ) -> std::result::Result<DeferredCommitResult, StagedCommitError<E>> {
        let before_materialized = self.shared_materialized();
        let graph_before = self.graph.clone();
        self.drain_all_queued_remote_changes_for_commit();

        if self.actor_id != transaction.actor_id || self.next_sequence != transaction.actor_sequence
        {
            return Err(StagedCommitError::Runtime(CollabError::StaleTransaction));
        }
        self.check_preconditions(&transaction.preconditions)
            .and_then(|()| self.check_preconditions(extra_preconditions))
            .map_err(StagedCommitError::Runtime)?;

        let mut remapped = BTreeSet::new();
        for dep in &transaction.dependencies {
            if self.graph.contains_change(dep) {
                remapped.insert(*dep);
            } else if let Some(prev_rec) = graph_before.record(dep) {
                if let Some(replacement) = self
                    .graph
                    .change_id_for_actor_clock(
                        prev_rec.body().actor_id(),
                        prev_rec.body().actor_sequence(),
                    )
                    .filter(|id| self.graph.contains_change(id))
                {
                    remapped.insert(replacement);
                } else {
                    return Err(StagedCommitError::Runtime(CollabError::StaleTransaction));
                }
            } else {
                return Err(StagedCommitError::Runtime(CollabError::StaleTransaction));
            }
        }
        let dependencies: Vec<ChangeId> = remapped.into_iter().collect();
        let creating = self.creating_operation_ids(
            transaction.actor_id,
            transaction.actor_sequence,
            &transaction.operations,
        );
        let body = self
            .new_change_body(ChangeBodyInit {
                document_id: self.document_id,
                scope_id: self.scope_id,
                actor_id: transaction.actor_id,
                actor_sequence: transaction.actor_sequence,
                dependencies,
                transaction_id: transaction.transaction_id,
                metadata: change_metadata_from_transaction(transaction.metadata.clone()),
                operations: transaction.operations.clone(),
            })
            .map_err(StagedCommitError::Runtime)?;
        let record = Arc::new(ChangeRecord::from_body(body).map_err(StagedCommitError::Runtime)?);
        record
            .validate_limits(&self.config)
            .map_err(StagedCommitError::Runtime)?;

        let conflicts_before: BTreeSet<[u8; 32]> = if refuse_conflicting_definitions {
            self.component_kernel
                .registry()
                .diagnostics()
                .into_iter()
                .map(|d| d.definition_hash)
                .collect()
        } else {
            BTreeSet::new()
        };

        let held_open_transactions = std::mem::take(&mut self.open_transactions);
        let staged_outcome = (|| -> std::result::Result<(), StagedCommitError<E>> {
            let mut batch = self.begin_silent_record_batch();
            batch
                .apply(Arc::clone(&record))
                .map_err(StagedCommitError::Runtime)?;
            if !batch.contains_change(&record.id()) {
                let err = batch
                    .quarantine_reason(&record)
                    .unwrap_or(CollabError::PendingDependencies);
                return Err(StagedCommitError::Runtime(err));
            }
            batch
                .check_budget(transaction.budget_limit)
                .map_err(StagedCommitError::Runtime)?;
            if refuse_conflicting_definitions {
                let introduced = batch
                    .staged_registry_diagnostics()
                    .into_iter()
                    .any(|d| !conflicts_before.contains(&d.definition_hash));
                if introduced {
                    return Err(StagedCommitError::ConflictingDefinitions);
                }
            }
            persist(&record).map_err(StagedCommitError::Persist)?;
            batch.commit();
            Ok(())
        })();
        self.open_transactions = held_open_transactions;
        staged_outcome?;

        let placement = crate::apply::rebuild_placement(
            self.scope_id,
            (
                &graph_before,
                crate::replay::materialized_state_refs(&before_materialized),
            ),
            (&self.graph, self.materialized_refs()),
        )
        .map_err(StagedCommitError::Runtime)?;
        let patches = crate::patches::diff_materialized_to_patches(
            crate::replay::materialized_state_refs(&before_materialized),
            self.materialized_refs(),
            placement.as_ref().map(|(left, right)| (left, right)),
            (&graph_before, &self.graph),
        )
        .map_err(StagedCommitError::Runtime)?;
        let created = self.created_identities(&creating);
        let change_id = record.id();
        let outbound_change = record.canonical_bytes().to_vec();
        self.undo_stack.record(
            &transaction.metadata,
            std::mem::take(&mut transaction.inverses),
        );
        Ok(DeferredCommitResult {
            change_id,
            outbound_change,
            patches,
            created,
        })
    }

    /// Validates the entries that the staged change of `transaction` touched, with its layers
    /// mounted on the kernel, and judges the staged state against the local reserve (rule B-2). It
    /// only reads the overlay: the layers are unmounted before it returns, whatever it decides, so
    /// the transaction is as it was.
    fn judge_transaction_stage(
        &mut self,
        record: &ChangeRecord,
        transaction: &mut OpenTransaction,
    ) -> Result<StagedBudget> {
        let mut touched = Touched::default();
        touched.add_operations(
            transaction.actor_id,
            transaction.actor_sequence,
            0,
            &transaction.operations,
        );
        let mounted = self.component_kernel.mount(&mut transaction.layers);
        let validated = {
            let causal = AuthoringCausalContext::new(
                &self.graph,
                transaction.actor_id,
                transaction.actor_sequence,
            );
            let (texts, comments) = transaction.stage.reads(&self.texts, &self.comments);
            validate_staged_change(
                &self.component_kernel,
                texts,
                comments,
                self.scope_id,
                &touched,
                &causal,
            )
        };
        let judged = match &validated {
            Ok(()) => {
                let thresholds = self.thresholds(transaction.budget_limit);
                let growth =
                    self.growth_of(record, &transaction.operations, transaction.placement_touch);
                self.judge_staged(&thresholds, growth, &transaction.stage, || {
                    self.graph_with_local(record)
                })
            }
            Err(_) => Ok(StagedBudget::default()),
        };
        self.component_kernel
            .unmount(&mut transaction.layers, mounted);
        validated?;
        judged
    }

    fn commit_transaction(
        &mut self,
        transaction: &mut OpenTransaction,
    ) -> Result<DeferredCommitResult> {
        if transaction.poisoned {
            return Err(CollabError::StaleTransaction);
        }
        if transaction.operations.is_empty() {
            return Err(CollabError::EmptyOperations);
        }
        if transaction.actor_id != self.actor_id || transaction.actor_sequence != self.next_sequence
        {
            return Err(CollabError::StaleTransaction);
        }
        if self.revision != transaction.base_revision {
            return Err(CollabError::StaleTransaction);
        }
        let creating = self.creating_operation_ids(
            transaction.actor_id,
            transaction.actor_sequence,
            &transaction.operations,
        );
        let body = self.new_change_body(ChangeBodyInit {
            document_id: self.document_id,
            scope_id: self.scope_id,
            actor_id: transaction.actor_id,
            actor_sequence: transaction.actor_sequence,
            dependencies: transaction.dependencies.clone(),
            transaction_id: transaction.transaction_id,
            metadata: change_metadata_from_transaction(transaction.metadata.clone()),
            operations: transaction.operations.clone(),
        })?;
        let record = ChangeRecord::from_body(body)?;
        let change_id = record.id();
        let outbound_change = record.canonical_bytes().to_vec();
        // Local authors can satisfy remote pending dependencies. Reuse the
        // shared promotion/quarantine/rollback path so the committed patches
        // include every promoted effect, not just the authored commands.
        if !self.graph.pending().is_empty() {
            self.require_local_acceptance(&record)?;
            // The overlay of the transaction is the staged change: it is judged as on the plain
            // path and left as it is (the judgement reads it, and a refused commit keeps the
            // transaction open), and the replicated apply then writes the change.
            self.judge_transaction_stage(&record, transaction)?;
            let applied = self.apply_drained_remote_record(record)?;
            let created = self.created_identities(&creating);
            return Ok(DeferredCommitResult {
                change_id,
                outbound_change,
                patches: applied.patches,
                created,
            });
        }
        record.validate_limits(&self.config)?;
        // The transaction's overlay is the staged change: validate the entries it touched, with its
        // layers mounted on the kernel, judge the staged state against the local reserve (rule
        // B-2), then ingest the record and install the overlay.
        let staged = self.judge_transaction_stage(&record, transaction)?;
        match self.graph.ingest_local_record(record, &self.config)? {
            IngestStatus::Accepted {
                rebuild_required: false,
                ..
            } => {
                self.snapshot_cache = std::sync::OnceLock::new();
                std::mem::take(&mut transaction.stage).install(&mut self.texts, &mut self.comments);
                self.component_kernel
                    .absorb(std::mem::take(&mut transaction.layers));
                staged.install(&self.budget_upper);
                self.next_sequence = transaction.actor_sequence + 1;
                self.dependency_journal.record(change_id);
                self.bump_revision();
                let created = self.created_identities(&creating);
                Ok(DeferredCommitResult {
                    change_id,
                    outbound_change,
                    patches: std::mem::take(&mut transaction.patches),
                    created,
                })
            }
            IngestStatus::Accepted {
                rebuild_required: true,
                ..
            } => {
                self.next_sequence = transaction.actor_sequence + 1;
                self.rebuild_materialized()?;
                self.bump_revision();
                let created = self.created_identities(&creating);
                Ok(DeferredCommitResult {
                    change_id,
                    outbound_change,
                    patches: std::mem::take(&mut transaction.patches),
                    created,
                })
            }
            other => Err(CollabError::Structural(format!(
                "local change was not immediately accepted: {other:?}"
            ))),
        }
    }

    /// Commits `handle` only after `persist(&record)` succeeds: validates the staged change,
    /// checks the transaction's budget limit and optional conflicting-definition policy, runs
    /// `persist`, and only then ingests the record, installs the overlays, advances the sequence,
    /// and records the undo entry. On any error before `persist` succeeds, `handle` remains open
    /// and untouched in `open_transactions` so `abort(handle)` cleans it up cleanly.
    pub fn commit_transaction_gated<E>(
        &mut self,
        handle: TransactionHandle,
        refuse_conflicting_definitions: bool,
        persist: impl FnOnce(&Arc<ChangeRecord>) -> std::result::Result<(), E>,
    ) -> std::result::Result<DeferredCommitResult, StagedCommitError<E>> {
        self.ensure_mutation_capacity()
            .map_err(StagedCommitError::Runtime)?;
        self.next_sequence
            .checked_add(1)
            .ok_or(StagedCommitError::Runtime(
                CollabError::ActorSequenceExhausted,
            ))?;
        let mut transaction = self
            .open_transactions
            .remove(&handle)
            .ok_or(StagedCommitError::Runtime(CollabError::UnknownTransaction))?;
        if !self.queued_remote_changes.is_empty() {
            if let Err(error) = self.validate_open_transaction_base(&transaction) {
                if matches!(
                    error,
                    CollabError::StaleTransaction | CollabError::PreconditionFailed { .. }
                ) {
                    transaction.poisoned = true;
                }
                self.open_transactions.insert(handle, transaction);
                self.drain_queued_remote_changes_in_order();
                return Err(StagedCommitError::Runtime(error));
            }
            return match self.commit_after_draining_queued_remote(
                &mut transaction,
                &[],
                refuse_conflicting_definitions,
                persist,
            ) {
                Ok(result) => {
                    self.drain_queued_remote_changes_in_order();
                    Ok(result)
                }
                Err(error) => {
                    if matches!(
                        error,
                        StagedCommitError::Runtime(
                            CollabError::StaleTransaction | CollabError::PreconditionFailed { .. }
                        )
                    ) || self.revision != transaction.base_revision
                    {
                        transaction.poisoned = true;
                    }
                    self.open_transactions.insert(handle, transaction);
                    self.drain_queued_remote_changes_in_order();
                    Err(error)
                }
            };
        }
        if let Err(error) = self.check_preconditions(&transaction.preconditions) {
            transaction.poisoned = true;
            self.open_transactions.insert(handle, transaction);
            self.drain_queued_remote_changes_in_order();
            return Err(StagedCommitError::Runtime(error));
        }
        match self.commit_transaction_gated_inner(
            &mut transaction,
            refuse_conflicting_definitions,
            persist,
        ) {
            Ok(result) => {
                self.undo_stack
                    .record(&transaction.metadata, transaction.inverses);
                self.drain_queued_remote_changes_in_order();
                Ok(result)
            }
            Err(error) => {
                if matches!(
                    error,
                    StagedCommitError::Runtime(
                        CollabError::StaleTransaction | CollabError::PreconditionFailed { .. }
                    )
                ) {
                    transaction.poisoned = true;
                }
                self.open_transactions.insert(handle, transaction);
                self.drain_queued_remote_changes_in_order();
                Err(error)
            }
        }
    }

    fn commit_transaction_gated_inner<E>(
        &mut self,
        transaction: &mut OpenTransaction,
        refuse_conflicting_definitions: bool,
        persist: impl FnOnce(&Arc<ChangeRecord>) -> std::result::Result<(), E>,
    ) -> std::result::Result<DeferredCommitResult, StagedCommitError<E>> {
        if transaction.operations.is_empty() {
            return Err(StagedCommitError::Runtime(CollabError::EmptyOperations));
        }
        if transaction.poisoned
            || transaction.actor_id != self.actor_id
            || transaction.actor_sequence != self.next_sequence
            || self.revision != transaction.base_revision
        {
            return Err(StagedCommitError::Runtime(CollabError::StaleTransaction));
        }
        if !self.graph.pending().is_empty() {
            return Err(StagedCommitError::Runtime(CollabError::PendingDependencies));
        }
        let creating = self.creating_operation_ids(
            transaction.actor_id,
            transaction.actor_sequence,
            &transaction.operations,
        );
        let body = self
            .new_change_body(ChangeBodyInit {
                document_id: self.document_id,
                scope_id: self.scope_id,
                actor_id: transaction.actor_id,
                actor_sequence: transaction.actor_sequence,
                dependencies: transaction.dependencies.clone(),
                transaction_id: transaction.transaction_id,
                metadata: change_metadata_from_transaction(transaction.metadata.clone()),
                operations: transaction.operations.clone(),
            })
            .map_err(StagedCommitError::Runtime)?;
        let record = Arc::new(ChangeRecord::from_body(body).map_err(StagedCommitError::Runtime)?);
        record
            .validate_limits(&self.config)
            .map_err(StagedCommitError::Runtime)?;
        if transaction.budget_limit == BudgetLimit::Hard {
            let heads_len = self.graph.heads_len_after_accepting(&record);
            let max_heads = self.config.effective_max_frontier_heads();
            if heads_len > max_heads {
                return Err(StagedCommitError::Runtime(CollabError::limit_exceeded(
                    LimitKind::FrontierHeads,
                    heads_len,
                    max_heads,
                )));
            }
        }
        let staged = self
            .judge_transaction_stage(&record, transaction)
            .map_err(StagedCommitError::Runtime)?;
        if refuse_conflicting_definitions {
            let conflicts_before: BTreeSet<[u8; 32]> = self
                .component_kernel
                .registry()
                .diagnostics()
                .into_iter()
                .map(|diagnostic| diagnostic.definition_hash)
                .collect();
            let mounted = self.component_kernel.mount(&mut transaction.layers);
            let introduced = self
                .component_kernel
                .registry()
                .diagnostics()
                .into_iter()
                .any(|diagnostic| !conflicts_before.contains(&diagnostic.definition_hash));
            self.component_kernel
                .unmount(&mut transaction.layers, mounted);
            if introduced {
                return Err(StagedCommitError::ConflictingDefinitions);
            }
        }
        persist(&record).map_err(StagedCommitError::Persist)?;

        let change_id = record.id();
        let outbound_change = record.canonical_bytes().to_vec();
        match self
            .graph
            .ingest_local_record((*record).clone(), &self.config)
            .map_err(StagedCommitError::Runtime)?
        {
            IngestStatus::Accepted {
                rebuild_required: false,
                ..
            } => {
                self.snapshot_cache = std::sync::OnceLock::new();
                std::mem::take(&mut transaction.stage).install(&mut self.texts, &mut self.comments);
                self.component_kernel
                    .absorb(std::mem::take(&mut transaction.layers));
                staged.install(&self.budget_upper);
                self.next_sequence = transaction.actor_sequence + 1;
                self.dependency_journal.record(change_id);
                self.bump_revision();
                let created = self.created_identities(&creating);
                Ok(DeferredCommitResult {
                    change_id,
                    outbound_change,
                    patches: std::mem::take(&mut transaction.patches),
                    created,
                })
            }
            IngestStatus::Accepted {
                rebuild_required: true,
                ..
            } => {
                self.next_sequence = transaction.actor_sequence + 1;
                self.rebuild_materialized()
                    .map_err(StagedCommitError::Runtime)?;
                self.bump_revision();
                let created = self.created_identities(&creating);
                Ok(DeferredCommitResult {
                    change_id,
                    outbound_change,
                    patches: std::mem::take(&mut transaction.patches),
                    created,
                })
            }
            other => Err(StagedCommitError::Runtime(CollabError::Structural(
                format!("local change was not immediately accepted: {other:?}"),
            ))),
        }
    }

    /// Persist-before-install convenience wrapper around [`Self::begin_transaction_with_budget`],
    /// [`Self::execute`], and [`Self::commit_transaction_gated`].
    pub fn transact_gated<E>(
        &mut self,
        metadata: TransactionMetadata,
        commands: &[Command],
        budget_limit: BudgetLimit,
        refuse_conflicting_definitions: bool,
        persist: impl FnOnce(&Arc<ChangeRecord>) -> std::result::Result<(), E>,
    ) -> std::result::Result<CommitResult, StagedCommitError<E>> {
        let deferred = self.transact_gated_deferred_hash(
            metadata,
            commands,
            budget_limit,
            refuse_conflicting_definitions,
            persist,
        )?;
        let state_hash = self.state_hash().map_err(StagedCommitError::Runtime)?;
        Ok(deferred.with_state_hash(state_hash))
    }

    pub fn transact_gated_deferred_hash<E>(
        &mut self,
        metadata: TransactionMetadata,
        commands: &[Command],
        budget_limit: BudgetLimit,
        refuse_conflicting_definitions: bool,
        persist: impl FnOnce(&Arc<ChangeRecord>) -> std::result::Result<(), E>,
    ) -> std::result::Result<DeferredCommitResult, StagedCommitError<E>> {
        self.ensure_mutation_capacity()
            .map_err(StagedCommitError::Runtime)?;
        self.next_sequence
            .checked_add(1)
            .ok_or(StagedCommitError::Runtime(
                CollabError::ActorSequenceExhausted,
            ))?;
        let handle_counter = self.next_transaction_handle;
        let handle = self
            .begin_transaction_with_budget(metadata, budget_limit)
            .map_err(StagedCommitError::Runtime)?;
        for command in commands {
            if let Err(error) = self.execute(handle, command.clone()) {
                let _ = self.abort(handle);
                self.next_transaction_handle = handle_counter;
                return Err(StagedCommitError::Runtime(error));
            }
        }
        match self.commit_transaction_gated(handle, refuse_conflicting_definitions, persist) {
            Ok(deferred) => Ok(deferred),
            Err(error) => {
                let _ = self.abort(handle);
                self.next_transaction_handle = handle_counter;
                Err(error)
            }
        }
    }

    pub fn abort(&mut self, handle: TransactionHandle) -> Result<()> {
        self.open_transactions
            .remove(&handle)
            .ok_or(CollabError::UnknownTransaction)?;
        if !self.has_live_open_transaction() {
            self.drain_queued_remote_changes_in_order();
        }
        Ok(())
    }
}

/// What one step of a transaction produced: its operations, the patches, the identities it created,
/// and the components and slots that its placement touched (for the growth bound of the budgets).
type StepOutcome = (
    Vec<Operation>,
    Vec<Patch>,
    Vec<CreatedIdentity>,
    PlacementTouch,
);

/// One command of a transaction, run with the transaction's layers mounted on `kernel`: lowers the
/// command, computes its patches, applies its one operation to the transaction's overlays, and
/// reports the operation, the patches, and the identities it created. The overlay is unchanged when
/// the step is refused, because every operation is atomic.
fn run_command_step(
    command: &Command,
    scope_id: ScopeId,
    graph: &ChangeGraph,
    texts: &SharedMap<TextId, TextEntry>,
    comments: &SharedMap<CommentId, CommentEntry>,
    kernel: &mut collab_snapshot::kernel::ComponentKernelMetadata,
    transaction: &mut OpenTransaction,
) -> Result<StepOutcome> {
    let first_index = u32::try_from(transaction.operations.len())
        .map_err(|_| CollabError::InvalidOperationIndex)?;
    // The OperationId of the command's first operation. A creating operation 129 names its
    // component by this identity (ADR-0022 decision 2.1).
    let creating = OperationId::new(
        transaction.actor_id,
        transaction.actor_sequence,
        first_index,
    )?;
    let reads = MaterializedCowReads {
        component_kernel: kernel,
        texts: CowRead::Overlay {
            base: texts.as_map(),
            overlay: &transaction.stage.texts.entries,
        },
        comments: CowRead::Overlay {
            base: comments.as_map(),
            overlay: &transaction.stage.comments.entries,
        },
    };
    let operations = lower_command_ops(command, reads, creating)?;
    let mut patches = patches_for_command(command, reads, creating)?;
    // The texts that a mark command writes, as they are before the step (the staged entry when an
    // earlier step wrote the text, the live one otherwise).
    let mark_before = mark_texts_before(&operations, |text_id| {
        transaction
            .stage
            .texts
            .entries
            .get(text_id)
            .or_else(|| texts.as_map().get(text_id))
            .cloned()
    });
    // The component layer reports the difference of states (ADR-0022 decision 9): what the
    // operations touch is captured before the first write, while `reads` is live, and the
    // placement states are derived from the reducer when an operation 128 is present.
    let mut component_before = ComponentBefore::default();
    component_before.capture_operations(
        reads.component_kernel,
        transaction.actor_id,
        transaction.actor_sequence,
        first_index,
        &operations,
    );
    // The entry runs against the state the reducer holds, applied and undone in place: an entry
    // that the reducer would skip is not authored (BK14).
    if let [Operation::ComponentPlacement(placement)] = operations.as_slice() {
        if kernel
            .placement_would_skip(placement.component_id, &placement.action)?
            .is_some()
        {
            return Err(CollabError::ComponentKernel(
                ComponentKernelError::InvalidPlacement,
            ));
        }
    }
    let authoring =
        AuthoringCausalContext::new(graph, transaction.actor_id, transaction.actor_sequence);
    // The reducer records the components and slots that the operations touch (ADR-0022 rule
    // P-I), so the placement patches read that delta and no full state is derived.
    if component_before.placement {
        kernel.begin_placement_delta();
    }
    for (offset, operation) in operations.iter().enumerate() {
        let operation_id = OperationId::new(
            transaction.actor_id,
            transaction.actor_sequence,
            first_index + offset as u32,
        )?;
        let materialized = MaterializedRefsMut {
            component_kernel: &mut *kernel,
            texts: CowWrite::Overlay {
                base: texts.as_map(),
                overlay: &mut transaction.stage.texts.entries,
            },
            comments: CowWrite::Overlay {
                base: comments.as_map(),
                overlay: &mut transaction.stage.comments.entries,
            },
        };
        if let Err(error) = apply_operation_to_materialized(
            materialized,
            operation_id,
            scope_id,
            operation,
            &authoring,
        ) {
            let _ = kernel.take_placement_delta();
            return Err(error);
        }
    }
    // A mark reports the winners that it changed, from the text before and after the step.
    for (text_id, before) in &mark_before {
        if let Some(after) = transaction.stage.texts.entries.get(text_id) {
            patches.extend(mark_patches_of_appended(before, after, &authoring));
        }
    }
    // The component patches follow from the applied state and the recorded placement delta.
    let delta = component_before
        .placement
        .then(|| kernel.take_placement_delta());
    let touch = delta.as_ref().map(PlacementTouch::of).unwrap_or_default();
    patches.extend(component_patches(
        &component_before,
        kernel,
        delta.as_ref().map(PlacementChange::Delta),
    ));
    let creating = creating_operations(
        transaction.actor_id,
        transaction.actor_sequence,
        first_index,
        &operations,
    );
    let created = created_identities_in(kernel, &creating);
    Ok((operations, patches, created, touch))
}

/// Builds the overlays of `transaction` again from the operations that it accepted, in the state
/// before the step that a budget refused. Every operation applied once, so each applies again.
fn restore_overlays(
    scope_id: ScopeId,
    graph: &ChangeGraph,
    texts: &SharedMap<TextId, TextEntry>,
    comments: &SharedMap<CommentId, CommentEntry>,
    kernel: &mut collab_snapshot::kernel::ComponentKernelMetadata,
    transaction: &mut OpenTransaction,
) -> Result<()> {
    transaction.stage = Stage::default();
    transaction.layers = collab_snapshot::kernel::KernelLayers::default();
    if transaction
        .operations
        .iter()
        .any(|operation| matches!(operation, Operation::ComponentPlacement(_)))
    {
        kernel.fork_placement(&mut transaction.layers);
    }
    let mounted = kernel.mount(&mut transaction.layers);
    let authoring =
        AuthoringCausalContext::new(graph, transaction.actor_id, transaction.actor_sequence);
    let replayed = transaction
        .operations
        .iter()
        .enumerate()
        .try_for_each(|(index, operation)| {
            let operation_id = OperationId::new(
                transaction.actor_id,
                transaction.actor_sequence,
                u32::try_from(index).map_err(|_| CollabError::InvalidOperationIndex)?,
            )?;
            apply_operation_to_materialized(
                MaterializedRefsMut {
                    component_kernel: &mut *kernel,
                    texts: CowWrite::Overlay {
                        base: texts.as_map(),
                        overlay: &mut transaction.stage.texts.entries,
                    },
                    comments: CowWrite::Overlay {
                        base: comments.as_map(),
                        overlay: &mut transaction.stage.comments.entries,
                    },
                },
                operation_id,
                scope_id,
                operation,
                &authoring,
            )
        });
    kernel.unmount(&mut transaction.layers, mounted);
    replayed
}

/// A creating operation of a change: its OperationId names the identity it creates (ADR-0022
/// decision 2.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Creating {
    /// An operation 129: a component and its owned texts.
    Component(OperationId),
    /// An operation 80: a comment thread.
    Comment(OperationId),
    /// An operation 36: a root text (ADR-0022 decision 2.3).
    RootText(OperationId),
}

/// The creating operations (129 and 80) among `operations`, in operation order. `first_index` is
/// the operation index of the first of them within its change.
pub(crate) fn creating_operations(
    actor_id: collab_types::ActorId,
    actor_sequence: u64,
    first_index: u32,
    operations: &[Operation],
) -> Vec<Creating> {
    operations
        .iter()
        .enumerate()
        .filter_map(|(offset, operation)| {
            let index = first_index.checked_add(u32::try_from(offset).ok()?)?;
            let id = OperationId::new(actor_id, actor_sequence, index).ok()?;
            match operation {
                Operation::ComponentCreate(_) => Some(Creating::Component(id)),
                Operation::CommentCreate(_) => Some(Creating::Comment(id)),
                Operation::RootTextCreate => Some(Creating::RootText(id)),
                _ => None,
            }
        })
        .collect()
}

/// The identities that the creating operations created in `kernel`: the component, then its owned
/// texts in field-name order, or the comment thread (ADR-0022 decision 2.1). Shared by commit
/// results and step results.
pub(crate) fn created_identities_in(
    kernel: &collab_snapshot::kernel::ComponentKernelMetadata,
    creating: &[Creating],
) -> Vec<CreatedIdentity> {
    let mut created = Vec::new();
    for operation in creating {
        match operation {
            Creating::Component(operation) => {
                let Ok(component_id) = collab_history::component_id_for_create(*operation) else {
                    continue;
                };
                created.push(CreatedIdentity::Component(component_id));
                if let Some(component) = kernel.generic_component(component_id) {
                    created.extend(
                        component
                            .owned_resources()
                            .values()
                            .map(|text| CreatedIdentity::Text(*text)),
                    );
                }
            }
            Creating::Comment(operation) => {
                if let Ok(comment_id) = collab_history::comment_id_for_create(*operation) {
                    created.push(CreatedIdentity::Comment(comment_id));
                }
            }
            Creating::RootText(operation) => {
                if let Ok(text_id) = collab_history::root_text_id_for_create(*operation) {
                    created.push(CreatedIdentity::RootText(text_id));
                }
            }
        }
    }
    created
}
