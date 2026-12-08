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
use crate::materialize::{apply_operation_to_materialized, transaction_id_for};
use crate::overlay::{
    CowRead, CowWrite, MaterializedCowReads, MaterializedRefsMut, MaterializedState, Stage,
};
use crate::patches::{
    component_patches, is_component_command, mark_patches_of_appended, mark_texts_before,
    patches_for_command, PlacementChange,
};
use crate::replay::rebuild_materialized_state;
use crate::stage::{validate_staged_change, Touched};

/// Advisory `ChangeMetadata.extension` (`key 255`) kind for multi-change chunked commits
/// (`ADR-0029` Item 7).
pub const ATOMIC_GROUP_EXTENSION_KIND: &str = collab_history::ATOMIC_GROUP_EXTENSION_KIND;

/// Soft operation count ceiling per chunk in multi-change chunked commits (`ADR-0029` Item 7).
pub const CHUNK_MAX_OPS: usize = 2_048;

/// Soft encoded-byte ceiling per chunk in multi-change chunked commits (`ADR-0029` Item 7).
pub const CHUNK_MAX_BYTES: usize = 512 * 1024;

/// Result of a deferred-hash chunked commit (`ADR-0029` Item 7).
#[derive(Debug, Clone)]
pub struct DeferredChunkedCommitResult {
    pub changes: Vec<Arc<ChangeRecord>>,
    pub created: Vec<CreatedIdentity>,
    pub patches: Vec<Patch>,
    pub group_id: [u8; 16],
}

/// Result of an eager-hash chunked commit (`ADR-0029` Item 7).
#[derive(Debug, Clone)]
pub struct ChunkedCommitResult {
    pub changes: Vec<Arc<ChangeRecord>>,
    pub created: Vec<CreatedIdentity>,
    pub patches: Vec<Patch>,
    pub state_hash: KernelStateHash,
    pub group_id: [u8; 16],
}

impl DeferredChunkedCommitResult {
    pub(crate) fn with_state_hash(self, state_hash: KernelStateHash) -> ChunkedCommitResult {
        ChunkedCommitResult {
            changes: self.changes,
            created: self.created,
            patches: self.patches,
            state_hash,
            group_id: self.group_id,
        }
    }
}

/// Identifier remapping table applied when a large transaction splits across multiple consecutive
/// `ChangeRecord`s (`ADR-0029` Item 7).
#[derive(Debug, Clone, Default)]
pub(crate) struct ChunkIdRemap {
    ops: BTreeMap<OperationId, OperationId>,
    components: BTreeMap<ComponentId, ComponentId>,
    texts: BTreeMap<TextId, TextId>,
    comments: BTreeMap<CommentId, CommentId>,
}

impl ChunkIdRemap {
    pub(crate) fn op(&self, id: OperationId) -> OperationId {
        self.ops.get(&id).copied().unwrap_or(id)
    }

    pub(crate) fn component(&self, id: ComponentId) -> ComponentId {
        self.components.get(&id).copied().unwrap_or(id)
    }

    pub(crate) fn text(&self, id: TextId) -> TextId {
        self.texts.get(&id).copied().unwrap_or(id)
    }

    pub(crate) fn comment(&self, id: CommentId) -> CommentId {
        self.comments.get(&id).copied().unwrap_or(id)
    }

    pub(crate) fn atom(&self, atom: collab_types::AtomId) -> collab_types::AtomId {
        collab_types::AtomId::new(self.op(atom.run_id), atom.scalar_offset)
    }

    pub(crate) fn atom_ref(&self, r: collab_types::AtomRef) -> collab_types::AtomRef {
        match r {
            collab_types::AtomRef::Start => collab_types::AtomRef::Start,
            collab_types::AtomRef::End => collab_types::AtomRef::End,
            collab_types::AtomRef::Atom(atom) => collab_types::AtomRef::Atom(self.atom(atom)),
        }
    }

    pub(crate) fn anchor(&self, anchor: TextAnchor) -> TextAnchor {
        TextAnchor {
            text_id: self.text(anchor.text_id),
            left: self.atom_ref(anchor.left),
            right: self.atom_ref(anchor.right),
            association: anchor.association,
        }
    }

    pub(crate) fn range(&self, range: TextRange) -> TextRange {
        TextRange {
            start: self.anchor(range.start),
            end: self.anchor(range.end),
        }
    }

    pub(crate) fn block_ref(&self, r: BlockRef) -> BlockRef {
        match r {
            BlockRef::Start => BlockRef::Start,
            BlockRef::End => BlockRef::End,
            BlockRef::Component(id) => BlockRef::Component(self.component(id)),
        }
    }

    pub(crate) fn remap_target(&self, target: &PlacementTarget) -> PlacementTarget {
        match target {
            PlacementTarget::ScopeRoot => PlacementTarget::ScopeRoot,
            PlacementTarget::ComponentSlot { parent, slot } => {
                let remapped_slot = if let Some(hex) = slot.strip_prefix("cell:") {
                    if let Ok(col_id) = ComponentId::from_hex(hex) {
                        let mapped = self.component(col_id);
                        if mapped != col_id {
                            format!("cell:{mapped}")
                        } else {
                            slot.clone()
                        }
                    } else {
                        slot.clone()
                    }
                } else {
                    slot.clone()
                };
                PlacementTarget::ComponentSlot {
                    parent: self.component(*parent),
                    slot: remapped_slot,
                }
            }
        }
    }

    pub(crate) fn remap_operation(&self, op: &Operation, scope_id: ScopeId) -> Operation {
        match op {
            Operation::MergeBarrier => Operation::MergeBarrier,
            Operation::RootTextCreate => Operation::RootTextCreate,
            Operation::RegistryAppend(append) => Operation::RegistryAppend(append.clone()),
            Operation::ScopePolicySet(policy) => Operation::ScopePolicySet(policy.clone()),
            Operation::TextInsertRun(run) => Operation::TextInsertRun(TextInsertRun {
                text_id: self.text(run.text_id),
                left_origin: self.atom_ref(run.left_origin),
                right_origin: self.atom_ref(run.right_origin),
                utf8: run.utf8.clone(),
            }),
            Operation::TextInsertInline(inline) => Operation::TextInsertInline(TextInsertInline {
                text_id: self.text(inline.text_id),
                left_origin: self.atom_ref(inline.left_origin),
                right_origin: self.atom_ref(inline.right_origin),
                kind: inline.kind,
                value: inline.value.clone(),
            }),
            Operation::TextDeleteAtoms(del) => Operation::TextDeleteAtoms(TextDeleteAtoms {
                text_id: self.text(del.text_id),
                intervals: del
                    .intervals
                    .iter()
                    .map(|iv| AtomInterval {
                        run_id: self.op(iv.run_id),
                        start_scalar: iv.start_scalar,
                        scalar_count: iv.scalar_count,
                    })
                    .collect(),
            }),
            Operation::TextMarkSpan(span) => Operation::TextMarkSpan(TextMarkSpan {
                text_id: self.text(span.text_id),
                start: self.anchor(span.start),
                end: self.anchor(span.end),
                key: span.key.clone(),
                value: span.value.clone(),
                boundary_mode: span.boundary_mode,
                explicit_start_association: span.explicit_start_association,
                explicit_end_association: span.explicit_end_association,
            }),
            Operation::CommentCreate(comment) => {
                Operation::CommentCreate(collab_types::CommentCreate {
                    anchor: self.range(comment.anchor),
                    status: comment.status,
                    message: comment.message.clone(),
                    quoted_context: comment.quoted_context.clone(),
                    created_by: comment.created_by.clone(),
                })
            }
            Operation::CommentAppendMessage(reply) => {
                Operation::CommentAppendMessage(collab_types::CommentAppendMessage {
                    comment_id: self.comment(reply.comment_id),
                    message: reply.message.clone(),
                })
            }
            Operation::CommentSetStatus(status) => {
                Operation::CommentSetStatus(collab_types::CommentSetStatus {
                    comment_id: self.comment(status.comment_id),
                    status: status.status,
                })
            }
            Operation::ComponentCreate(create) => {
                let mut references = BTreeMap::new();
                for (name, r) in &create.references {
                    let target_component = if r.target_scope == scope_id {
                        self.component(r.target_component)
                    } else {
                        r.target_component
                    };
                    references.insert(
                        name.clone(),
                        collab_types::ComponentReference {
                            target_scope: r.target_scope,
                            target_component,
                        },
                    );
                }
                Operation::ComponentCreate(collab_types::ComponentCreate {
                    definition: create.definition.clone(),
                    initial_fields: create.initial_fields.clone(),
                    references,
                })
            }
            Operation::ComponentSetField(set) => Operation::ComponentSetField(ComponentSetField {
                component_id: self.component(set.component_id),
                field: set.field.clone(),
                key: set.key.clone(),
                value: set.value.clone(),
            }),
            Operation::ComponentPlacement(placement) => {
                let action = match &placement.action {
                    PlacementAction::Attach {
                        target,
                        before,
                        after,
                    } => PlacementAction::Attach {
                        target: self.remap_target(target),
                        before: self.block_ref(*before),
                        after: self.block_ref(*after),
                    },
                    PlacementAction::Move {
                        target,
                        before,
                        after,
                    } => PlacementAction::Move {
                        target: self.remap_target(target),
                        before: self.block_ref(*before),
                        after: self.block_ref(*after),
                    },
                    PlacementAction::Restore {
                        target,
                        before,
                        after,
                    } => PlacementAction::Restore {
                        target: self.remap_target(target),
                        before: self.block_ref(*before),
                        after: self.block_ref(*after),
                    },
                    PlacementAction::Detach => PlacementAction::Detach,
                    PlacementAction::Tombstone => PlacementAction::Tombstone,
                };
                Operation::ComponentPlacement(ComponentPlacementOp {
                    component_id: self.component(placement.component_id),
                    action,
                })
            }
        }
    }
}

/// Error returned by persist-before-install authoring and undo/redo commits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StagedCommitError<E> {
    Runtime(CollabError),
    ConflictingDefinitions,
    Persist(E),
}

/// Whether `command` places a component (operation 128) or sets scope policy (operation 132),
/// so that a transaction forks the placement reducer before it runs the step.
fn is_placement_command(command: &Command) -> bool {
    matches!(
        command,
        Command::AttachComponent { .. }
            | Command::MoveComponent { .. }
            | Command::DetachComponent { .. }
            | Command::TombstoneComponent { .. }
            | Command::RestoreComponent { .. }
            | Command::SetScopePolicy(_)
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
        self.clear_last_error();
        // Reject exhausted convenience transactions before allocating a handle
        // or building previews which could not possibly be committed.
        if let Err(error) = self.ensure_mutation_capacity() {
            self.ensure_error_detail(&error);
            return Err(error);
        }
        if self.next_sequence.checked_add(1).is_none() {
            let error = CollabError::ActorSequenceExhausted;
            self.ensure_error_detail(&error);
            return Err(error);
        }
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
        if self.open_transactions.is_empty()
            && self.queued_remote_changes.is_empty()
            && self.graph.pending().is_empty()
            && !commands.is_empty()
        {
            return self
                .transact_in_window_deferred_hash(
                    metadata,
                    commands,
                    BudgetLimit::LocalReserve,
                    false,
                    |_| Ok::<(), std::convert::Infallible>(()),
                )
                .map_err(|err| match err {
                    StagedCommitError::Runtime(error) => error,
                    StagedCommitError::ConflictingDefinitions => {
                        unreachable!("refuse_conflicting_definitions is false")
                    }
                    StagedCommitError::Persist(never) => match never {},
                });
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

    /// Stages and commits a one-shot transaction in place via `begin_window` / `commit_window` /
    /// `abort_window` when no explicit open transaction exists, eliminating the O(N)
    /// `fork_placement` deep clone of the placement reducer while preserving atomic rollback on
    /// any mid-transaction, policy, budget, or persistence refusal.
    fn transact_in_window_deferred_hash<E>(
        &mut self,
        metadata: TransactionMetadata,
        commands: &[Command],
        budget_limit: BudgetLimit,
        refuse_conflicting_definitions: bool,
        persist: impl FnOnce(&Arc<ChangeRecord>) -> std::result::Result<(), E>,
    ) -> std::result::Result<DeferredCommitResult, StagedCommitError<E>> {
        let actor_id = self.actor_id;
        let actor_sequence = self.next_sequence;
        let conflicts_before: BTreeSet<[u8; 32]> = if refuse_conflicting_definitions {
            self.component_kernel
                .registry()
                .diagnostics()
                .into_iter()
                .map(|diagnostic| diagnostic.definition_hash)
                .collect()
        } else {
            BTreeSet::new()
        };

        let stage = self.begin_stage();
        let StagedWindowTx {
            record,
            stage,
            staged,
            creating,
            patches,
            inverses,
        } = match self.stage_and_validate_window_tx(
            stage,
            &metadata,
            commands,
            budget_limit,
            refuse_conflicting_definitions,
            &conflicts_before,
            persist,
        ) {
            Ok(ok) => ok,
            Err(error) => {
                let causal = AuthoringCausalContext::new(&self.graph, actor_id, actor_sequence);
                self.component_kernel
                    .abort_window(&causal)
                    .map_err(StagedCommitError::Runtime)?;
                if let StagedCommitError::Runtime(ref rt_err) = error {
                    self.ensure_error_detail(rt_err);
                }
                return Err(error);
            }
        };

        let change_id = record.id();
        let outbound_change = record.canonical_bytes().to_vec();
        match self
            .graph
            .ingest_local_record((*record).clone(), &self.config)
        {
            Ok(IngestStatus::Accepted {
                rebuild_required: false,
                ..
            }) => {
                self.next_sequence = actor_sequence + 1;
                self.dependency_journal.record(change_id);
                self.commit_stage(stage);
                staged.install(&self.budget_upper);
                self.bump_revision();
                self.undo_stack.record(&metadata, inverses);
                let created = self.created_identities(&creating);
                Ok(DeferredCommitResult {
                    change_id,
                    outbound_change,
                    patches,
                    created,
                })
            }
            Ok(IngestStatus::Accepted {
                rebuild_required: true,
                ..
            }) => {
                drop(stage);
                let causal = AuthoringCausalContext::new(&self.graph, actor_id, actor_sequence);
                self.component_kernel
                    .abort_window(&causal)
                    .map_err(StagedCommitError::Runtime)?;
                self.next_sequence = actor_sequence + 1;
                self.rebuild_materialized()
                    .map_err(StagedCommitError::Runtime)?;
                self.bump_revision();
                self.undo_stack.record(&metadata, inverses);
                let created = self.created_identities(&creating);
                Ok(DeferredCommitResult {
                    change_id,
                    outbound_change,
                    patches,
                    created,
                })
            }
            Ok(other) => {
                drop(stage);
                let causal = AuthoringCausalContext::new(&self.graph, actor_id, actor_sequence);
                self.component_kernel
                    .abort_window(&causal)
                    .map_err(StagedCommitError::Runtime)?;
                Err(StagedCommitError::Runtime(CollabError::Structural(
                    format!("local change was not immediately accepted: {other:?}"),
                )))
            }
            Err(error) => {
                drop(stage);
                let causal = AuthoringCausalContext::new(&self.graph, actor_id, actor_sequence);
                self.component_kernel
                    .abort_window(&causal)
                    .map_err(StagedCommitError::Runtime)?;
                Err(StagedCommitError::Runtime(error))
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn stage_and_validate_window_tx<E>(
        &mut self,
        mut stage: Stage,
        metadata: &TransactionMetadata,
        commands: &[Command],
        budget_limit: BudgetLimit,
        refuse_conflicting_definitions: bool,
        conflicts_before: &BTreeSet<[u8; 32]>,
        persist: impl FnOnce(&Arc<ChangeRecord>) -> std::result::Result<(), E>,
    ) -> std::result::Result<StagedWindowTx, StagedCommitError<E>> {
        let actor_id = self.actor_id;
        let actor_sequence = self.next_sequence;
        let dependencies = self.graph.canonical_dependencies_for_actor(actor_id);
        let transaction_id = transaction_id_for(actor_id, actor_sequence);
        let step_budgets = match budget_limit {
            BudgetLimit::Hard => self.budgets,
            BudgetLimit::LocalReserve => self.budgets.local_reserve(),
        };

        let mut operations: Vec<Operation> = Vec::new();
        let mut patches: Vec<Patch> = Vec::new();
        let mut inverses: Vec<crate::undo_stack::Inverse> = Vec::new();
        let mut placement_touch = PlacementTouch::default();

        for command in commands {
            let first_index = u32::try_from(operations.len())
                .map_err(|_| StagedCommitError::Runtime(CollabError::InvalidOperationIndex))?;
            let creating = OperationId::new(actor_id, actor_sequence, first_index)
                .map_err(StagedCommitError::Runtime)?;

            let (step_inverses, step_ops, mut step_patches, mark_before, component_before) =
                (|| {
                    let reads = MaterializedCowReads {
                        component_kernel: &self.component_kernel,
                        texts: CowRead::Overlay {
                            base: self.texts.as_map(),
                            overlay: &stage.texts.entries,
                        },
                        comments: CowRead::Overlay {
                            base: self.comments.as_map(),
                            overlay: &stage.comments.entries,
                        },
                    };
                    let step_inverses = if metadata.undoable {
                        crate::undo_stack::capture_inverse(
                            command,
                            reads,
                            creating,
                            &AuthoringCausalContext::new(&self.graph, actor_id, actor_sequence),
                        )
                    } else {
                        Vec::new()
                    };
                    if let Err(error) = crate::policy::validate_local_command_against_policy(
                        command,
                        reads,
                        self.authoring_privileges,
                    ) {
                        let detail = diagnose_command_refusal(
                            reads.component_kernel,
                            self.scope_id,
                            command,
                            &error,
                        );
                        return Err(Box::new((error, detail)));
                    }
                    let step_ops =
                        lower_command_ops(command, reads, creating).map_err(|error| {
                            let detail = diagnose_command_refusal(
                                reads.component_kernel,
                                self.scope_id,
                                command,
                                &error,
                            );
                            Box::new((error, detail))
                        })?;
                    let step_patches =
                        patches_for_command(command, reads, creating).map_err(|error| {
                            let detail = diagnose_command_refusal(
                                reads.component_kernel,
                                self.scope_id,
                                command,
                                &error,
                            );
                            Box::new((error, detail))
                        })?;
                    let mark_before = mark_texts_before(&step_ops, |text_id| {
                        stage
                            .texts
                            .entries
                            .get(text_id)
                            .or_else(|| self.texts.as_map().get(text_id))
                            .cloned()
                    });
                    let mut component_before = ComponentBefore::default();
                    component_before.capture_operations(
                        reads.component_kernel,
                        actor_id,
                        actor_sequence,
                        first_index,
                        &step_ops,
                    );
                    Ok::<_, StepError>((
                        step_inverses,
                        step_ops,
                        step_patches,
                        mark_before,
                        component_before,
                    ))
                })()
                .map_err(|boxed| {
                    let (error, detail) = *boxed;
                    self.record_error_detail(detail);
                    StagedCommitError::Runtime(error)
                })?;

            if let [Operation::ComponentPlacement(placement)] = step_ops.as_slice() {
                if let Some(reason) = self
                    .component_kernel
                    .placement_would_skip(placement.component_id, &placement.action)
                    .map_err(StagedCommitError::Runtime)?
                {
                    let detail = self.component_kernel.diagnose_placement_refusal(
                        placement.component_id,
                        &placement.action,
                        Some(reason),
                    );
                    self.record_error_detail(detail);
                    return Err(StagedCommitError::Runtime(CollabError::ComponentKernel(
                        ComponentKernelError::InvalidPlacement,
                    )));
                }
            }

            if component_before.placement {
                self.component_kernel.begin_placement_delta();
            }
            {
                let authoring = AuthoringCausalContext::new(&self.graph, actor_id, actor_sequence);
                for (offset, operation) in step_ops.iter().enumerate() {
                    let operation_id =
                        OperationId::new(actor_id, actor_sequence, first_index + offset as u32)
                            .map_err(StagedCommitError::Runtime)?;
                    if let Err(error) = apply_operation_to_materialized(
                        stage.refs_mut(&mut self.component_kernel, &self.texts, &self.comments),
                        operation_id,
                        self.scope_id,
                        operation,
                        &authoring,
                    ) {
                        if component_before.placement {
                            let _ = self.component_kernel.take_placement_delta();
                        }
                        let detail = diagnose_command_refusal(
                            &self.component_kernel,
                            self.scope_id,
                            command,
                            &error,
                        );
                        self.record_error_detail(detail);
                        return Err(StagedCommitError::Runtime(error));
                    }
                }
                for (text_id, before) in &mark_before {
                    if let Some(after) = stage.texts.entries.get(text_id) {
                        step_patches.extend(mark_patches_of_appended(before, after, &authoring));
                    }
                }
            }

            let delta = component_before
                .placement
                .then(|| self.component_kernel.take_placement_delta());
            if let Some(delta) = &delta {
                placement_touch.record_delta(delta);
            }
            step_patches.extend(component_patches(
                &component_before,
                &self.component_kernel,
                delta.as_ref().map(PlacementChange::Delta),
            ));

            if let Some(error) = count_breach(&self.component_kernel, &step_budgets) {
                return Err(StagedCommitError::Runtime(error));
            }

            inverses.extend(step_inverses);
            if metadata.undoable && matches!(command, Command::CreateComponent { .. }) {
                let step_creating =
                    creating_operations(actor_id, actor_sequence, first_index, &step_ops);
                let step_created = created_identities_in(&self.component_kernel, &step_creating);
                if let Some(CreatedIdentity::Component(component_id)) = step_created.first() {
                    inverses.push(crate::undo_stack::Inverse::RetireCreated {
                        component_id: *component_id,
                    });
                }
            }

            operations.extend(step_ops);
            patches.extend(step_patches);
        }

        if operations.is_empty() {
            return Err(StagedCommitError::Runtime(CollabError::EmptyOperations));
        }
        let creating = self.creating_operation_ids(actor_id, actor_sequence, &operations);
        let body = self
            .new_change_body(ChangeBodyInit {
                document_id: self.document_id,
                scope_id: self.scope_id,
                actor_id,
                actor_sequence,
                dependencies,
                transaction_id,
                metadata: self.resolve_change_metadata(metadata.clone()),
                operations: operations.clone(),
            })
            .map_err(StagedCommitError::Runtime)?;
        let record = Arc::new(ChangeRecord::from_body(body).map_err(StagedCommitError::Runtime)?);
        record
            .validate_limits(&self.config)
            .map_err(StagedCommitError::Runtime)?;
        if budget_limit == BudgetLimit::Hard {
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

        {
            let mut touched = Touched::default();
            touched.add_operations(actor_id, actor_sequence, 0, &operations);
            let causal = AuthoringCausalContext::new(&self.graph, actor_id, actor_sequence);
            let (texts_read, comments_read) = stage.reads(&self.texts, &self.comments);
            validate_staged_change(
                &self.component_kernel,
                texts_read,
                comments_read,
                self.scope_id,
                &touched,
                &causal,
            )
            .map_err(StagedCommitError::Runtime)?;
        }

        let thresholds = self.thresholds(budget_limit);
        let growth = self.growth_of(&record, &operations, &placement_touch);
        let staged = self
            .judge_staged(&thresholds, growth, &stage, || {
                self.graph_with_local(&record)
            })
            .map_err(StagedCommitError::Runtime)?;

        if refuse_conflicting_definitions {
            let introduced = self
                .component_kernel
                .registry()
                .diagnostics()
                .into_iter()
                .any(|diagnostic| !conflicts_before.contains(&diagnostic.definition_hash));
            if introduced {
                return Err(StagedCommitError::ConflictingDefinitions);
            }
        }

        persist(&record).map_err(StagedCommitError::Persist)?;

        Ok(StagedWindowTx {
            record,
            stage,
            staged,
            creating,
            patches,
            inverses,
        })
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
        let places = operations.iter().any(|operation| {
            matches!(
                operation,
                Operation::ComponentPlacement(_) | Operation::ScopePolicySet(_)
            )
        });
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
        let growth = self.growth_of(record, operations, &touch);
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
        self.clear_last_error();
        let outcome = self.commit_single_command_deferred_hash_inner(metadata, command);
        if let Err(ref error) = outcome {
            self.ensure_error_detail(error);
        }
        outcome
    }

    fn commit_single_command_deferred_hash_inner(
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
        if let Err(error) = crate::policy::validate_local_command_against_policy(
            &command,
            reads,
            self.authoring_privileges,
        ) {
            let detail =
                diagnose_command_refusal(&self.component_kernel, self.scope_id, &command, &error);
            self.record_error_detail(detail);
            return Err(error);
        }
        let first = OperationId::new(self.actor_id, actor_sequence, 0)?;
        let operations = match lower_command_ops(&command, reads, first) {
            Ok(ops) => ops,
            Err(error) => {
                let detail = diagnose_command_refusal(
                    &self.component_kernel,
                    self.scope_id,
                    &command,
                    &error,
                );
                self.record_error_detail(detail);
                return Err(error);
            }
        };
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
            metadata: self.resolve_change_metadata(metadata),
            operations: operations.clone(),
        })?;
        let record = ChangeRecord::from_body(body)?;
        let change_id = record.id();
        let outbound_change = record.canonical_bytes().to_vec();
        // Local authors can satisfy remote pending dependencies. Reuse the
        // shared promotion/quarantine/rollback path so the committed patches
        // include every promoted effect, not just the authored commands.
        if !self.graph.pending().is_empty() {
            if let Err(error) = self.require_local_acceptance(&record) {
                let detail = diagnose_command_refusal(
                    &self.component_kernel,
                    self.scope_id,
                    &command,
                    &error,
                );
                self.record_error_detail(detail);
                return Err(error);
            }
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
        if let Err(error) = self.install_authored(record, &operations) {
            let detail =
                diagnose_command_refusal(&self.component_kernel, self.scope_id, &command, &error);
            self.record_error_detail(detail);
            return Err(error);
        }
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
        self.clear_last_error();
        let transaction = match self.open_transactions.get(&handle) {
            Some(tx) => tx,
            None => {
                let error = CollabError::UnknownTransaction;
                self.ensure_error_detail(&error);
                return Err(error);
            }
        };
        if transaction.poisoned
            || transaction.base_revision != self.revision
            || transaction.actor_id != self.actor_id
            || transaction.actor_sequence != self.next_sequence
        {
            let error = CollabError::StaleTransaction;
            self.ensure_error_detail(&error);
            return Err(error);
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
            authoring_privileges,
            last_error_detail,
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
            *authoring_privileges,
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
        if let Err(ref boxed) = step {
            *last_error_detail = Some(boxed.1.clone());
        } else if let Some(ref error) = refusal {
            *last_error_detail = Some(collab_types::StructuredRefusalDetail::from_collab_error(
                error,
            ));
        }
        component_kernel.unmount(&mut transaction.layers, mounted);
        let (operations, patches, created, touch) = match step {
            Ok(outcome) => outcome,
            Err(boxed) => return Err(boxed.0),
        };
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
        transaction.placement_touch.merge_from(touch);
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
        self.clear_last_error();
        let outcome = self.commit_deferred_hash_with_preconditions_inner(handle, preconditions);
        if let Err(ref error) = outcome {
            self.ensure_error_detail(error);
        }
        outcome
    }

    fn commit_deferred_hash_with_preconditions_inner(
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

    /// Evaluates every precondition in `preconditions` against the current immutable runtime state
    /// (`ADR-0029` Item 4). Returns `Ok(())` when all preconditions hold, or
    /// `Err(CollabError::PreconditionFailed { .. })` on the first mismatch with zero mutation.
    ///
    /// Shared by local `commit_with_preconditions`, `HostCommand::ConditionalTransaction` (tag 20),
    /// and relay `ConditionalChangeBatch` (frame 26).
    pub fn evaluate_preconditions(
        &self,
        preconditions: &[collab_types::TransactionPrecondition],
    ) -> Result<()> {
        use collab_snapshot::kernel::ComponentFieldKind;
        use collab_types::{
            sanitize_refusal_token, ComponentLifecycleKind, TransactionPrecondition,
        };

        fn hex_bytes(bytes: &[u8]) -> String {
            const HEX: &[u8; 16] = b"0123456789abcdef";
            let mut out = String::with_capacity(bytes.len() * 2);
            for &b in bytes {
                out.push(HEX[(b >> 4) as usize] as char);
                out.push(HEX[(b & 0x0f) as usize] as char);
            }
            out
        }

        fn lifecycle_kind_label(kind: Option<ComponentLifecycleKind>) -> &'static str {
            match kind {
                None => "absent",
                Some(ComponentLifecycleKind::Attached) => "attached",
                Some(ComponentLifecycleKind::Detached) => "detached",
                Some(ComponentLifecycleKind::Tombstoned) => "tombstoned",
            }
        }

        fn hash_mark_value(val: &MarkValue) -> String {
            match val {
                MarkValue::Clear => "clear".to_owned(),
                MarkValue::Set(cv) => match collab_history::canonical_value_to_cbor(cv)
                    .and_then(|cbor| collab_codec::encode(&cbor).map_err(CollabError::from))
                {
                    Ok(bytes) => hex_bytes(&collab_history::sha256_bytes(&bytes)),
                    Err(_) => "unencodable".to_owned(),
                },
            }
        }

        fn hash_component_list(ids: &[ComponentId]) -> String {
            let mut buf = Vec::with_capacity(ids.len() * 16);
            for id in ids {
                buf.extend_from_slice(id.as_bytes());
            }
            format!(
                "{}:{}",
                ids.len(),
                hex_bytes(&collab_history::sha256_bytes(&buf))
            )
        }

        fn summarize_frontier(heads: &BTreeSet<ChangeId>) -> String {
            let mut buf = Vec::with_capacity(heads.len() * 32);
            for h in heads {
                buf.extend_from_slice(h.as_bytes());
            }
            format!(
                "{}:{}",
                heads.len(),
                hex_bytes(&collab_history::sha256_bytes(&buf))
            )
        }

        for (index, precondition) in preconditions.iter().enumerate() {
            match precondition {
                TransactionPrecondition::FrontierEquals(expected) => {
                    let actual = &self.graph.version().heads;
                    if actual != expected {
                        return Err(CollabError::PreconditionFailed {
                            reason: format!(
                                "index={index}; kind=frontier; expected={}; actual={}; detail=frontier_changed;",
                                summarize_frontier(expected),
                                summarize_frontier(actual),
                            ),
                        });
                    }
                }
                TransactionPrecondition::StateHashEquals(expected) => {
                    let actual = self.state_hash()?;
                    if actual != *expected {
                        return Err(CollabError::PreconditionFailed {
                            reason: format!(
                                "index={index}; kind=state_hash; expected={}; actual={}; detail=state_hash_changed;",
                                expected.to_hex(),
                                actual.to_hex(),
                            ),
                        });
                    }
                }
                TransactionPrecondition::TextEquals { text_id, expected } => {
                    let expected_hash =
                        hex_bytes(&collab_history::sha256_bytes(expected.as_bytes()));
                    let actual = self
                        .texts
                        .get(text_id)
                        .map(|t| t.visible_text())
                        .ok_or_else(|| CollabError::PreconditionFailed {
                            reason: format!(
                                "index={index}; kind=text_equals; text={text_id}; expected={expected_hash}; actual=absent; detail=text_absent;",
                            ),
                        })?;
                    if actual != *expected {
                        let actual_hash =
                            hex_bytes(&collab_history::sha256_bytes(actual.as_bytes()));
                        return Err(CollabError::PreconditionFailed {
                            reason: format!(
                                "index={index}; kind=text_equals; text={text_id}; expected={expected_hash}; actual={actual_hash}; detail=text_changed;",
                            ),
                        });
                    }
                }
                TransactionPrecondition::TextHashEquals {
                    text_id,
                    expected_sha256,
                } => {
                    let expected_hex = hex_bytes(expected_sha256);
                    let actual = match self.text_hash(*text_id) {
                        Ok(digest) => digest,
                        Err(CollabError::InvalidRange) => {
                            return Err(CollabError::PreconditionFailed {
                                reason: format!(
                                    "index={index}; kind=text_hash; text={text_id}; expected={expected_hex}; actual=absent; detail=text_absent;",
                                ),
                            });
                        }
                        Err(other) => return Err(other),
                    };
                    if actual != *expected_sha256 {
                        return Err(CollabError::PreconditionFailed {
                            reason: format!(
                                "index={index}; kind=text_hash; text={text_id}; expected={expected_hex}; actual={}; detail=text_hash_changed;",
                                hex_bytes(&actual),
                            ),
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
                            reason: format!(
                                "index={index}; kind=component_lifecycle; component={component_id}; expected={}; actual={}; detail=component_lifecycle_changed;",
                                lifecycle_kind_label(expected.as_ref().map(ComponentLifecycleState::kind)),
                                lifecycle_kind_label(actual.as_ref().map(ComponentLifecycleState::kind)),
                            ),
                        });
                    }
                }
                TransactionPrecondition::ComponentLifecycleKind {
                    component_id,
                    expected,
                } => {
                    let actual = if self
                        .component_kernel
                        .generic_component(*component_id)
                        .is_some()
                    {
                        match self.component_kernel.placement_lifecycle(*component_id) {
                            Some(state) => Some(state.kind()),
                            None => self
                                .component_state()?
                                .lifecycle(*component_id)
                                .map(ComponentLifecycleState::kind),
                        }
                    } else {
                        None
                    };
                    if actual != Some(*expected) {
                        return Err(CollabError::PreconditionFailed {
                            reason: format!(
                                "index={index}; kind=component_lifecycle_kind; component={component_id}; expected={}; actual={}; detail=component_lifecycle_changed;",
                                lifecycle_kind_label(Some(*expected)),
                                lifecycle_kind_label(actual),
                            ),
                        });
                    }
                }
                TransactionPrecondition::FieldValueEquals {
                    component_id,
                    field,
                    key,
                    expected,
                } => {
                    let field_tok = sanitize_refusal_token(field, 64);
                    let expected_tok = hash_mark_value(expected);
                    let Some(component) = self.component_kernel.generic_component(*component_id)
                    else {
                        return Err(CollabError::PreconditionFailed {
                            reason: format!(
                                "index={index}; kind=field_value; component={component_id}; field={field_tok}; expected={expected_tok}; actual=absent; detail=component_absent;",
                            ),
                        });
                    };
                    let Some(definition) = self
                        .component_kernel
                        .registry()
                        .definition_by_hash(&component.definition_hash())
                    else {
                        return Err(CollabError::PreconditionFailed {
                            reason: format!(
                                "index={index}; kind=field_value; component={component_id}; field={field_tok}; expected={expected_tok}; actual=definition_absent; detail=definition_absent;",
                            ),
                        });
                    };
                    let Some(spec) = definition.fields().get(field.as_str()) else {
                        return Err(CollabError::PreconditionFailed {
                            reason: format!(
                                "index={index}; kind=field_value; component={component_id}; field={field_tok}; expected={expected_tok}; actual=field_absent; detail=field_absent;",
                            ),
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
                                    "index={index}; kind=field_value; component={component_id}; field={field_tok}; expected={expected_tok}; actual=field_kind_mismatch; detail=field_kind_mismatch;",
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
                            reason: format!(
                                "index={index}; kind=field_value; component={component_id}; field={field_tok}; expected={expected_tok}; actual={}; detail=field_value_changed;",
                                hash_mark_value(&actual),
                            ),
                        });
                    }
                }
                TransactionPrecondition::SlotChildrenEquals {
                    target,
                    expected_children,
                } => {
                    let (comp_part, slot_tok) = match target {
                        PlacementTarget::ScopeRoot => (String::new(), "$root".to_owned()),
                        PlacementTarget::ComponentSlot { parent, slot } => (
                            format!("component={parent}; "),
                            sanitize_refusal_token(slot, 64),
                        ),
                    };
                    let expected_tok = hash_component_list(expected_children);
                    let actual = match self.children_view(target) {
                        Ok(children) => children,
                        Err(CollabError::InvalidRange) => {
                            return Err(CollabError::PreconditionFailed {
                                reason: format!(
                                    "index={index}; kind=slot_children; {comp_part}slot={slot_tok}; expected={expected_tok}; actual=absent; detail=slot_parent_absent;",
                                ),
                            });
                        }
                        Err(other) => return Err(other),
                    };
                    if actual != *expected_children {
                        return Err(CollabError::PreconditionFailed {
                            reason: format!(
                                "index={index}; kind=slot_children; {comp_part}slot={slot_tok}; expected={expected_tok}; actual={}; detail=slot_children_changed;",
                                hash_component_list(&actual),
                            ),
                        });
                    }
                }
                TransactionPrecondition::SubtreeHashEquals {
                    component_id,
                    include_texts,
                    include_comments,
                    max_depth,
                    expected_subtree_sha256,
                } => {
                    let expected_hex = hex_bytes(expected_subtree_sha256);
                    let actual = match self.subtree_hash(
                        *component_id,
                        *include_texts,
                        *include_comments,
                        *max_depth,
                    ) {
                        Ok(digest) => digest,
                        Err(CollabError::InvalidRange) => {
                            return Err(CollabError::PreconditionFailed {
                                reason: format!(
                                    "index={index}; kind=subtree_hash; component={component_id}; expected={expected_hex}; actual=absent; detail=component_absent;",
                                ),
                            });
                        }
                        Err(other) => return Err(other),
                    };
                    if actual != *expected_subtree_sha256 {
                        return Err(CollabError::PreconditionFailed {
                            reason: format!(
                                "index={index}; kind=subtree_hash; component={component_id}; expected={expected_hex}; actual={}; detail=subtree_hash_changed;",
                                hex_bytes(&actual),
                            ),
                        });
                    }
                }
            }
        }
        Ok(())
    }

    pub(crate) fn check_preconditions(
        &self,
        preconditions: &[collab_types::TransactionPrecondition],
    ) -> Result<()> {
        self.evaluate_preconditions(preconditions)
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
                metadata: self.resolve_change_metadata(transaction.metadata.clone()),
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
                let growth = self.growth_of(
                    record,
                    &transaction.operations,
                    &transaction.placement_touch,
                );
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
            metadata: self.resolve_change_metadata(transaction.metadata.clone()),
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
        self.clear_last_error();
        let outcome =
            self.commit_transaction_gated_outer(handle, refuse_conflicting_definitions, persist);
        if let Err(StagedCommitError::Runtime(ref error)) = outcome {
            self.ensure_error_detail(error);
        }
        outcome
    }

    fn commit_transaction_gated_outer<E>(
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
                metadata: self.resolve_change_metadata(transaction.metadata.clone()),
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
        if self.open_transactions.is_empty()
            && self.queued_remote_changes.is_empty()
            && self.graph.pending().is_empty()
            && !commands.is_empty()
        {
            return self.transact_in_window_deferred_hash(
                metadata,
                commands,
                budget_limit,
                refuse_conflicting_definitions,
                persist,
            );
        }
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

    // ---- Item 4: Preconditioned & Host-Command Convenience Entry Points ----

    /// Executes `commands` as one atomic transaction only if every precondition in `preconditions`
    /// holds, returning `Err(CollabError::PreconditionFailed { .. })` with zero state mutation on
    /// mismatch (`ADR-0029` Item 4).
    pub fn transact_with_preconditions(
        &mut self,
        metadata: TransactionMetadata,
        preconditions: &[collab_types::TransactionPrecondition],
        commands: &[Command],
    ) -> Result<CommitResult> {
        let deferred =
            self.transact_with_preconditions_deferred_hash(metadata, preconditions, commands)?;
        let state_hash = self.state_hash()?;
        Ok(deferred.with_state_hash(state_hash))
    }

    /// Deferred-hash twin of [`Self::transact_with_preconditions`] (`ADR-0029` Item 4).
    pub fn transact_with_preconditions_deferred_hash(
        &mut self,
        metadata: TransactionMetadata,
        preconditions: &[collab_types::TransactionPrecondition],
        commands: &[Command],
    ) -> Result<DeferredCommitResult> {
        if preconditions.is_empty() {
            return self.transact_deferred_hash(metadata, commands);
        }
        self.clear_last_error();
        if let Err(error) = self.ensure_mutation_capacity() {
            self.ensure_error_detail(&error);
            return Err(error);
        }
        if self.next_sequence.checked_add(1).is_none() {
            let error = CollabError::ActorSequenceExhausted;
            self.ensure_error_detail(&error);
            return Err(error);
        }
        if !self.queued_remote_changes.is_empty() {
            let handle_counter = self.next_transaction_handle;
            let handle = self.begin_transaction(metadata)?;
            for precondition in preconditions {
                self.add_precondition(handle, precondition.clone())?;
            }
            for command in commands {
                if let Err(error) = self.execute(handle, command.clone()) {
                    let _ = self.abort(handle);
                    self.next_transaction_handle = handle_counter;
                    return Err(error);
                }
            }
            let result = self.commit_deferred_hash(handle);
            if let Err(ref error) = result {
                let _ = self.abort(handle);
                self.next_transaction_handle = handle_counter;
                self.ensure_error_detail(error);
            }
            return result;
        }
        if let Err(error) = self.evaluate_preconditions(preconditions) {
            self.ensure_error_detail(&error);
            return Err(error);
        }
        self.transact_deferred_hash(metadata, commands)
    }

    /// Persist-before-install twin of [`Self::transact_with_preconditions`] for relay thin
    /// command execution (`ADR-0029` Item 4).
    pub fn transact_gated_with_preconditions<E>(
        &mut self,
        metadata: TransactionMetadata,
        preconditions: &[collab_types::TransactionPrecondition],
        commands: &[Command],
        budget_limit: BudgetLimit,
        refuse_conflicting_definitions: bool,
        persist: impl FnOnce(&Arc<ChangeRecord>) -> std::result::Result<(), E>,
    ) -> std::result::Result<CommitResult, StagedCommitError<E>> {
        let deferred = self.transact_gated_with_preconditions_deferred_hash(
            metadata,
            preconditions,
            commands,
            budget_limit,
            refuse_conflicting_definitions,
            persist,
        )?;
        let state_hash = self.state_hash().map_err(StagedCommitError::Runtime)?;
        Ok(deferred.with_state_hash(state_hash))
    }

    /// Deferred-hash, persist-before-install twin of [`Self::transact_with_preconditions`].
    pub fn transact_gated_with_preconditions_deferred_hash<E>(
        &mut self,
        metadata: TransactionMetadata,
        preconditions: &[collab_types::TransactionPrecondition],
        commands: &[Command],
        budget_limit: BudgetLimit,
        refuse_conflicting_definitions: bool,
        persist: impl FnOnce(&Arc<ChangeRecord>) -> std::result::Result<(), E>,
    ) -> std::result::Result<DeferredCommitResult, StagedCommitError<E>> {
        if preconditions.is_empty() {
            return self.transact_gated_deferred_hash(
                metadata,
                commands,
                budget_limit,
                refuse_conflicting_definitions,
                persist,
            );
        }
        self.clear_last_error();
        if let Err(error) = self.ensure_mutation_capacity() {
            self.ensure_error_detail(&error);
            return Err(StagedCommitError::Runtime(error));
        }
        if self.next_sequence.checked_add(1).is_none() {
            let error = CollabError::ActorSequenceExhausted;
            self.ensure_error_detail(&error);
            return Err(StagedCommitError::Runtime(error));
        }
        if !self.queued_remote_changes.is_empty() {
            let handle_counter = self.next_transaction_handle;
            let handle = self
                .begin_transaction_with_budget(metadata, budget_limit)
                .map_err(StagedCommitError::Runtime)?;
            for precondition in preconditions {
                self.add_precondition(handle, precondition.clone())
                    .map_err(StagedCommitError::Runtime)?;
            }
            for command in commands {
                if let Err(error) = self.execute(handle, command.clone()) {
                    let _ = self.abort(handle);
                    self.next_transaction_handle = handle_counter;
                    return Err(StagedCommitError::Runtime(error));
                }
            }
            return match self.commit_transaction_gated(
                handle,
                refuse_conflicting_definitions,
                persist,
            ) {
                Ok(deferred) => Ok(deferred),
                Err(error) => {
                    let _ = self.abort(handle);
                    self.next_transaction_handle = handle_counter;
                    if let StagedCommitError::Runtime(ref rt_err) = error {
                        self.ensure_error_detail(rt_err);
                    }
                    Err(error)
                }
            };
        }
        if let Err(error) = self.evaluate_preconditions(preconditions) {
            self.ensure_error_detail(&error);
            return Err(StagedCommitError::Runtime(error));
        }
        self.transact_gated_deferred_hash(
            metadata,
            commands,
            budget_limit,
            refuse_conflicting_definitions,
            persist,
        )
    }

    /// Decodes a canonical `host-command` CBOR payload (step, tag-14 transaction, or tag-20
    /// conditional transaction) and commits it atomically with eager `state_hash`.
    pub fn transact_host_command(
        &mut self,
        metadata: TransactionMetadata,
        command_cbor: &[u8],
    ) -> Result<CommitResult> {
        let deferred = self.transact_host_command_deferred_hash(metadata, command_cbor)?;
        let state_hash = self.state_hash()?;
        Ok(deferred.with_state_hash(state_hash))
    }

    /// Deferred-hash twin of [`Self::transact_host_command`] (supports tags `1..=20`, including
    /// `HostCommand::ConditionalTransaction` tag `20`).
    pub fn transact_host_command_deferred_hash(
        &mut self,
        metadata: TransactionMetadata,
        command_cbor: &[u8],
    ) -> Result<DeferredCommitResult> {
        self.clear_last_error();
        let host_command = match collab_history::decode_host_command(command_cbor) {
            Ok(cmd) => cmd,
            Err(error) => {
                self.ensure_error_detail(&error);
                return Err(error);
            }
        };
        let (preconditions, commands) = host_command.into_parts();
        self.transact_with_preconditions_deferred_hash(metadata, &preconditions, &commands)
    }

    /// Persist-before-install twin of [`Self::transact_host_command`] (supports tags `1..=20`).
    pub fn transact_host_command_gated<E>(
        &mut self,
        metadata: TransactionMetadata,
        command_cbor: &[u8],
        budget_limit: BudgetLimit,
        refuse_conflicting_definitions: bool,
        persist: impl FnOnce(&Arc<ChangeRecord>) -> std::result::Result<(), E>,
    ) -> std::result::Result<CommitResult, StagedCommitError<E>> {
        let deferred = self.transact_host_command_gated_deferred_hash(
            metadata,
            command_cbor,
            budget_limit,
            refuse_conflicting_definitions,
            persist,
        )?;
        let state_hash = self.state_hash().map_err(StagedCommitError::Runtime)?;
        Ok(deferred.with_state_hash(state_hash))
    }

    /// Deferred-hash, persist-before-install twin of [`Self::transact_host_command`].
    pub fn transact_host_command_gated_deferred_hash<E>(
        &mut self,
        metadata: TransactionMetadata,
        command_cbor: &[u8],
        budget_limit: BudgetLimit,
        refuse_conflicting_definitions: bool,
        persist: impl FnOnce(&Arc<ChangeRecord>) -> std::result::Result<(), E>,
    ) -> std::result::Result<DeferredCommitResult, StagedCommitError<E>> {
        self.clear_last_error();
        let host_command = match collab_history::decode_host_command(command_cbor) {
            Ok(cmd) => cmd,
            Err(error) => {
                self.ensure_error_detail(&error);
                return Err(StagedCommitError::Runtime(error));
            }
        };
        let (preconditions, commands) = host_command.into_parts();
        self.transact_gated_with_preconditions_deferred_hash(
            metadata,
            &preconditions,
            &commands,
            budget_limit,
            refuse_conflicting_definitions,
            persist,
        )
    }

    /// Decodes a canonical `host-command` CBOR payload (step, tag-14 transaction, or tag-20
    /// conditional transaction), checks `cursor`, and commits it as a projected batch.
    pub fn transact_projected_host_command(
        &mut self,
        cursor: &ProjectionCursor,
        metadata: TransactionMetadata,
        command_cbor: &[u8],
    ) -> Result<ProjectionCommitResult> {
        self.clear_last_error();
        let current = self.projection_cursor();
        if cursor.instance() != current.instance() {
            let error = CollabError::ProjectionInstanceMismatch;
            self.ensure_error_detail(&error);
            return Err(error);
        }
        if cursor.revision() != current.revision() {
            let error = CollabError::StaleProjectionRevision {
                expected: cursor.revision().0,
                actual: current.revision().0,
            };
            self.ensure_error_detail(&error);
            return Err(error);
        }
        let host_command = match collab_history::decode_host_command(command_cbor) {
            Ok(cmd) => cmd,
            Err(error) => {
                self.ensure_error_detail(&error);
                return Err(error);
            }
        };
        let (preconditions, commands) = host_command.into_parts();
        let base = current.revision();
        let previous = self.graph.quarantined().clone();
        let result =
            self.transact_with_preconditions_deferred_hash(metadata, &preconditions, &commands)?;
        Ok(self.build_projected_commit_result(base, result, &previous))
    }

    /// Decodes a canonical `host-step-command` CBOR payload (up to 16 MiB via
    /// `decode_bulk_host_step`, rejecting tag-14 transactions and tag-20 conditional transactions)
    /// and executes it inside open transaction `handle`. Plain `commit_transaction` still enforces
    /// `MAX_CHANGE_BYTES_V1`, while `commit_transaction_chunked` partitions oversized steps across
    /// chained changes.
    pub fn execute_host_command(
        &mut self,
        handle: TransactionHandle,
        step_cbor: &[u8],
    ) -> Result<CommandResult> {
        self.clear_last_error();
        let step = match collab_history::decode_bulk_host_step(step_cbor) {
            Ok(cmd) => cmd,
            Err(error) => {
                self.ensure_error_detail(&error);
                return Err(error);
            }
        };
        self.execute(handle, step)
    }

    // ---- Item 8: Atomic Subtree Tombstoning ----

    /// Collects the ordered `Command::TombstoneComponent` steps needed to tombstone `root` and
    /// every currently attached descendant of `root` (`ADR-0029` Item 8).
    ///
    /// Emits bottom-up post-order for all slots with `min == 0` (preserving full undoability for
    /// all standard FLOW containers) and defers children of `min > 0` structural slots until right
    /// after their parent is tombstoned (cascading them to `Detached` first so `min > 0` never
    /// refuses subtree deletion).
    pub fn collect_tombstone_subtree_commands(&self, root: ComponentId) -> Result<Vec<Command>> {
        let kernel = &self.component_kernel;
        if kernel.generic_component(root).is_none() {
            return Err(CollabError::InvalidRange);
        }
        if matches!(
            kernel.placement_lifecycle(root),
            Some(ComponentLifecycleState::Tombstoned)
        ) {
            return Err(CollabError::ComponentKernel(
                ComponentKernelError::ComponentTombstoned,
            ));
        }

        enum Frame {
            Enter(ComponentId),
            Emit(ComponentId),
            EnterCascaded(ComponentId),
        }

        let mut visited: BTreeSet<ComponentId> = BTreeSet::new();
        let mut commands: Vec<Command> = Vec::new();
        let mut stack: Vec<Frame> = vec![Frame::Enter(root)];

        while let Some(frame) = stack.pop() {
            match frame {
                Frame::Emit(cid) => {
                    commands.push(Command::TombstoneComponent { component_id: cid });
                }
                Frame::Enter(cid) => {
                    if !visited.insert(cid) {
                        continue;
                    }
                    let definition = kernel.generic_component(cid).and_then(|comp| {
                        kernel
                            .registry()
                            .definition_by_hash(&comp.definition_hash())
                    });
                    let mut min_zero_children = Vec::new();
                    let mut min_positive_children = Vec::new();
                    for target in kernel.placement_slots_of(cid).unwrap_or_default() {
                        let slot_has_min = match (&target, definition) {
                            (PlacementTarget::ComponentSlot { slot, .. }, Some(def)) => {
                                def.slot(slot).is_some_and(|spec| spec.min > 0)
                            }
                            _ => false,
                        };
                        let children = kernel.placement_children_vec(&target).unwrap_or_default();
                        if slot_has_min {
                            min_positive_children.extend(children);
                        } else {
                            min_zero_children.extend(children);
                        }
                    }
                    // Stack is LIFO: push post-parent cascaded children first, then Emit(cid),
                    // then min-zero children so min-zero children run bottom-up before cid.
                    for child in min_positive_children.into_iter().rev() {
                        stack.push(Frame::EnterCascaded(child));
                    }
                    stack.push(Frame::Emit(cid));
                    for child in min_zero_children.into_iter().rev() {
                        stack.push(Frame::Enter(child));
                    }
                }
                Frame::EnterCascaded(cid) => {
                    if !visited.insert(cid) {
                        continue;
                    }
                    commands.push(Command::TombstoneComponent { component_id: cid });
                    let mut children = Vec::new();
                    for target in kernel.placement_slots_of(cid).unwrap_or_default() {
                        children.extend(kernel.placement_children_vec(&target).unwrap_or_default());
                    }
                    for child in children.into_iter().rev() {
                        stack.push(Frame::EnterCascaded(child));
                    }
                }
            }
        }
        Ok(commands)
    }

    /// Atomically tombstones `root` and every currently attached descendant in one transaction,
    /// respecting `protected_definitions` and `scope_policy` (`ADR-0029` Item 8).
    pub fn tombstone_subtree(&mut self, root: ComponentId, undoable: bool) -> Result<CommitResult> {
        let deferred = self.tombstone_subtree_deferred_hash(root, undoable)?;
        let state_hash = self.state_hash()?;
        Ok(deferred.with_state_hash(state_hash))
    }

    /// Deferred-hash twin of [`Self::tombstone_subtree`] (`ADR-0029` Item 8).
    pub fn tombstone_subtree_deferred_hash(
        &mut self,
        root: ComponentId,
        undoable: bool,
    ) -> Result<DeferredCommitResult> {
        self.clear_last_error();
        let commands = match self.collect_tombstone_subtree_commands(root) {
            Ok(cmds) => cmds,
            Err(error) => {
                self.ensure_error_detail(&error);
                return Err(error);
            }
        };
        let metadata = TransactionMetadata {
            undoable,
            ..TransactionMetadata::default()
        };
        self.transact_deferred_hash(metadata, &commands)
    }

    /// Atomically tombstones `component` and every currently attached descendant, splitting cleanly
    /// across atomic chained `ChangeRecord`s (`arcanine.atomic-group.v1`) when the subtree exceeds
    /// single-change limits (`> 4,096` live components / `> 512 KiB`), while respecting
    /// `protected_definitions` and `scope_policy`.
    pub fn tombstone_subtree_chunked(
        &mut self,
        metadata: TransactionMetadata,
        component: ComponentId,
    ) -> Result<ChunkedCommitResult> {
        let deferred = self.tombstone_subtree_chunked_deferred_hash(metadata, component)?;
        let state_hash = self.state_hash()?;
        Ok(deferred.with_state_hash(state_hash))
    }

    /// Deferred-hash twin of [`Self::tombstone_subtree_chunked`].
    pub fn tombstone_subtree_chunked_deferred_hash(
        &mut self,
        metadata: TransactionMetadata,
        component: ComponentId,
    ) -> Result<DeferredChunkedCommitResult> {
        self.clear_last_error();
        let commands = match self.collect_tombstone_subtree_commands(component) {
            Ok(cmds) => cmds,
            Err(error) => {
                self.ensure_error_detail(&error);
                return Err(error);
            }
        };
        self.transact_chunked_with_preconditions_gated_deferred_hash(
            metadata,
            &[],
            &commands,
            BudgetLimit::LocalReserve,
            false,
            |_| Ok::<(), std::convert::Infallible>(()),
        )
        .map_err(|err| match err {
            StagedCommitError::Runtime(error) => error,
            StagedCommitError::ConflictingDefinitions => {
                unreachable!("refuse_conflicting_definitions is false")
            }
            StagedCommitError::Persist(never) => match never {},
        })
    }

    // ---- Item 7: Large Staged Multi-Change Chunked Commits ----

    /// Commits `handle` as one normal change when it fits within single-change limits, or splits
    /// its operations atomically into chained `ChangeRecord`s (each `<= 2,048` ops and
    /// `<= 512 KiB`, tagged with `arcanine.atomic-group.v1`) staged under one rollback savepoint
    /// and one undo group (`ADR-0029` Item 7).
    pub fn commit_transaction_chunked(
        &mut self,
        handle: TransactionHandle,
    ) -> Result<ChunkedCommitResult> {
        let deferred = self.commit_transaction_chunked_deferred_hash(handle)?;
        let state_hash = self.state_hash()?;
        Ok(deferred.with_state_hash(state_hash))
    }

    /// Deferred-hash twin of [`Self::commit_transaction_chunked`] (`ADR-0029` Item 7).
    pub fn commit_transaction_chunked_deferred_hash(
        &mut self,
        handle: TransactionHandle,
    ) -> Result<DeferredChunkedCommitResult> {
        self.commit_transaction_chunked_gated_deferred_hash(handle, false, |_| {
            Ok::<(), std::convert::Infallible>(())
        })
        .map_err(|err| match err {
            StagedCommitError::Runtime(error) => error,
            StagedCommitError::ConflictingDefinitions => {
                unreachable!("refuse_conflicting_definitions is false")
            }
            StagedCommitError::Persist(never) => match never {},
        })
    }

    /// Persist-before-install twin of [`Self::commit_transaction_chunked`] (`ADR-0029` Item 7).
    pub fn commit_transaction_chunked_gated<E>(
        &mut self,
        handle: TransactionHandle,
        refuse_conflicting_definitions: bool,
        persist: impl FnOnce(&[Arc<ChangeRecord>]) -> std::result::Result<(), E>,
    ) -> std::result::Result<ChunkedCommitResult, StagedCommitError<E>> {
        let deferred = self.commit_transaction_chunked_gated_deferred_hash(
            handle,
            refuse_conflicting_definitions,
            persist,
        )?;
        let state_hash = self.state_hash().map_err(StagedCommitError::Runtime)?;
        Ok(deferred.with_state_hash(state_hash))
    }

    /// Deferred-hash, persist-before-install twin of [`Self::commit_transaction_chunked`].
    pub fn commit_transaction_chunked_gated_deferred_hash<E>(
        &mut self,
        handle: TransactionHandle,
        refuse_conflicting_definitions: bool,
        persist: impl FnOnce(&[Arc<ChangeRecord>]) -> std::result::Result<(), E>,
    ) -> std::result::Result<DeferredChunkedCommitResult, StagedCommitError<E>> {
        self.commit_transaction_chunked_gated_with_remap(
            handle,
            refuse_conflicting_definitions,
            persist,
        )
        .map(|(result, _)| result)
    }

    pub(crate) fn commit_transaction_chunked_gated_with_remap<E>(
        &mut self,
        handle: TransactionHandle,
        refuse_conflicting_definitions: bool,
        persist: impl FnOnce(&[Arc<ChangeRecord>]) -> std::result::Result<(), E>,
    ) -> std::result::Result<
        (DeferredChunkedCommitResult, Option<ChunkIdRemap>),
        StagedCommitError<E>,
    > {
        self.clear_last_error();
        if let Err(error) = self.ensure_mutation_capacity() {
            self.ensure_error_detail(&error);
            return Err(StagedCommitError::Runtime(error));
        }
        if self.next_sequence.checked_add(1).is_none() {
            let error = CollabError::ActorSequenceExhausted;
            self.ensure_error_detail(&error);
            return Err(StagedCommitError::Runtime(error));
        }

        let mut transaction = match self.open_transactions.remove(&handle) {
            Some(tx) => tx,
            None => {
                let error = CollabError::UnknownTransaction;
                self.ensure_error_detail(&error);
                return Err(StagedCommitError::Runtime(error));
            }
        };

        if let Err(error) = self.validate_open_transaction_base(&transaction) {
            if matches!(
                error,
                CollabError::StaleTransaction | CollabError::PreconditionFailed { .. }
            ) {
                transaction.poisoned = true;
            }
            self.open_transactions.insert(handle, transaction);
            self.drain_queued_remote_changes_in_order();
            self.ensure_error_detail(&error);
            return Err(StagedCommitError::Runtime(error));
        }

        let group_id = *transaction.transaction_id.as_bytes();
        let max_single_ops = self.config.effective_max_operations_per_change();
        let max_single_bytes = self.config.effective_max_change_bytes();

        // Check whether all staged operations fit in ONE normal ChangeRecord.
        let fits_single_change = if transaction.operations.len() <= max_single_ops {
            let candidate = self
                .new_change_body(ChangeBodyInit {
                    document_id: self.document_id,
                    scope_id: self.scope_id,
                    actor_id: transaction.actor_id,
                    actor_sequence: transaction.actor_sequence,
                    dependencies: transaction.dependencies.clone(),
                    transaction_id: transaction.transaction_id,
                    metadata: self.resolve_change_metadata(transaction.metadata.clone()),
                    operations: transaction.operations.clone(),
                })
                .and_then(ChangeRecord::from_body);
            matches!(
                candidate,
                Ok(rec)
                    if rec.canonical_bytes().len() <= max_single_bytes
                        && rec.validate_limits(&self.config).is_ok()
            )
        } else {
            false
        };

        if fits_single_change {
            self.open_transactions.insert(handle, transaction);
            let mut single_record: Option<Arc<ChangeRecord>> = None;
            let committed =
                self.commit_transaction_gated(handle, refuse_conflicting_definitions, |record| {
                    single_record = Some(Arc::clone(record));
                    persist(std::slice::from_ref(record))
                });
            return match committed {
                Ok(deferred) => Ok((
                    DeferredChunkedCommitResult {
                        changes: vec![single_record.expect("persist invoked once on commit")],
                        created: deferred.created,
                        patches: deferred.patches,
                        group_id,
                    },
                    None,
                )),
                Err(error) => {
                    if let StagedCommitError::Runtime(ref rt_err) = error {
                        self.ensure_error_detail(rt_err);
                    }
                    Err(error)
                }
            };
        }

        // Multi-chunk path: partition into chained ChangeRecords each <= CHUNK_MAX_OPS and
        // <= CHUNK_MAX_BYTES, stage all chunks atomically under ONE SilentRecordBatch savepoint,
        // run ONE budget check + ONE persist callback, and record ONE undo group.
        let outcome = self.commit_multi_chunk_inner(
            &mut transaction,
            group_id,
            refuse_conflicting_definitions,
            persist,
        );
        match outcome {
            Ok((result, remap)) => {
                let remapped_inverses: Vec<crate::undo_stack::Inverse> = transaction
                    .inverses
                    .iter()
                    .map(|inv| inv.remap(&remap))
                    .collect();
                self.undo_stack
                    .record(&transaction.metadata, remapped_inverses);
                self.drain_queued_remote_changes_in_order();
                Ok((result, Some(remap)))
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
                if let StagedCommitError::Runtime(ref rt_err) = error {
                    self.ensure_error_detail(rt_err);
                }
                self.open_transactions.insert(handle, transaction);
                self.drain_queued_remote_changes_in_order();
                Err(error)
            }
        }
    }

    fn commit_multi_chunk_inner<E>(
        &mut self,
        transaction: &mut OpenTransaction,
        group_id: [u8; 16],
        refuse_conflicting_definitions: bool,
        persist: impl FnOnce(&[Arc<ChangeRecord>]) -> std::result::Result<(), E>,
    ) -> std::result::Result<(DeferredChunkedCommitResult, ChunkIdRemap), StagedCommitError<E>>
    {
        let initial_dependencies = if !self.queued_remote_changes.is_empty() {
            let graph_before = self.graph.clone();
            self.drain_all_queued_remote_changes_for_commit();
            if self.actor_id != transaction.actor_id
                || self.next_sequence != transaction.actor_sequence
            {
                return Err(StagedCommitError::Runtime(CollabError::StaleTransaction));
            }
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
            remapped.into_iter().collect()
        } else {
            transaction.dependencies.clone()
        };

        self.check_preconditions(&transaction.preconditions)
            .map_err(StagedCommitError::Runtime)?;

        if !self.graph.pending().is_empty() {
            return Err(StagedCommitError::Runtime(CollabError::PendingDependencies));
        }

        // Partition operations into index ranges respecting CHUNK_MAX_OPS and CHUNK_MAX_BYTES.
        let chunk_max_ops = CHUNK_MAX_OPS
            .min(self.config.effective_max_operations_per_change())
            .max(1);
        let chunk_max_bytes = CHUNK_MAX_BYTES
            .min(self.config.effective_max_change_bytes())
            .max(1);

        let op_ranges = partition_operations_into_chunks(
            &transaction.operations,
            chunk_max_ops,
            chunk_max_bytes,
            self.config.effective_max_change_bytes(),
        )
        .map_err(StagedCommitError::Runtime)?;
        let chunk_count = op_ranges.len();
        if chunk_count == 0 {
            return Err(StagedCommitError::Runtime(CollabError::EmptyOperations));
        }
        let chunk_count_u64 = u64::try_from(chunk_count)
            .map_err(|_| StagedCommitError::Runtime(CollabError::ActorSequenceExhausted))?;
        transaction
            .actor_sequence
            .checked_add(chunk_count_u64)
            .ok_or(StagedCommitError::Runtime(
                CollabError::ActorSequenceExhausted,
            ))?;

        // Build complete identifier remapping table using transaction layers mounted so any
        // registry definitions appended in this transaction are visible when enumerating owned
        // resources of newly created components.
        let mut remap = ChunkIdRemap::default();
        let mounted = self.component_kernel.mount(&mut transaction.layers);
        let remap_build_res: Result<()> = (|| {
            for (chunk_idx, range) in op_ranges.iter().enumerate() {
                let new_seq = transaction.actor_sequence + chunk_idx as u64;
                for (new_op_idx, orig_op_idx) in range.clone().enumerate() {
                    let old_op_id = OperationId::new(
                        transaction.actor_id,
                        transaction.actor_sequence,
                        u32::try_from(orig_op_idx)
                            .map_err(|_| CollabError::InvalidOperationIndex)?,
                    )?;
                    let new_op_id = OperationId::new(
                        transaction.actor_id,
                        new_seq,
                        u32::try_from(new_op_idx)
                            .map_err(|_| CollabError::InvalidOperationIndex)?,
                    )?;
                    remap.ops.insert(old_op_id, new_op_id);
                    match &transaction.operations[orig_op_idx] {
                        Operation::ComponentCreate(create) => {
                            let old_cid = collab_history::component_id_for_create(old_op_id)?;
                            let new_cid = collab_history::component_id_for_create(new_op_id)?;
                            remap.components.insert(old_cid, new_cid);
                            if let Some(def) = self
                                .component_kernel
                                .registry()
                                .definition_by_hash(&create.definition.definition_hash)
                            {
                                for (field_name, spec) in def.fields() {
                                    if matches!(
                                        spec.kind,
                                        collab_snapshot::kernel::ComponentFieldKind::OwnedResource { .. }
                                    ) {
                                        let old_tid = collab_history::owned_text_id_for_create(
                                            old_op_id, field_name,
                                        )?;
                                        let new_tid = collab_history::owned_text_id_for_create(
                                            new_op_id, field_name,
                                        )?;
                                        remap.texts.insert(old_tid, new_tid);
                                    }
                                }
                            }
                        }
                        Operation::RootTextCreate => {
                            let old_tid = collab_history::root_text_id_for_create(old_op_id)?;
                            let new_tid = collab_history::root_text_id_for_create(new_op_id)?;
                            remap.texts.insert(old_tid, new_tid);
                        }
                        Operation::CommentCreate(_) => {
                            let old_cmtid = collab_history::comment_id_for_create(old_op_id)?;
                            let new_cmtid = collab_history::comment_id_for_create(new_op_id)?;
                            remap.comments.insert(old_cmtid, new_cmtid);
                        }
                        _ => {}
                    }
                }
            }
            Ok(())
        })();
        self.component_kernel
            .unmount(&mut transaction.layers, mounted);
        remap_build_res.map_err(StagedCommitError::Runtime)?;

        // Build chained ChangeRecords carrying `arcanine.atomic-group.v1` extension metadata.
        let mut records: Vec<Arc<ChangeRecord>> = Vec::with_capacity(chunk_count);
        let mut creating_all: Vec<Creating> = Vec::new();
        let mut prev_deps = initial_dependencies;
        for (chunk_idx, range) in op_ranges.iter().enumerate() {
            let chunk_seq = transaction.actor_sequence + chunk_idx as u64;
            let chunk_ops: Vec<Operation> = range
                .clone()
                .map(|orig_idx| {
                    remap.remap_operation(&transaction.operations[orig_idx], self.scope_id)
                })
                .collect();
            creating_all.extend(self.creating_operation_ids(
                transaction.actor_id,
                chunk_seq,
                &chunk_ops,
            ));
            let mut change_meta = self.resolve_change_metadata(transaction.metadata.clone());
            change_meta.extension = Some(collab_history::encode_atomic_group_extension(
                group_id,
                chunk_idx as u64,
                chunk_count_u64,
            ));
            let body = self
                .new_change_body(ChangeBodyInit {
                    document_id: self.document_id,
                    scope_id: self.scope_id,
                    actor_id: transaction.actor_id,
                    actor_sequence: chunk_seq,
                    dependencies: prev_deps,
                    transaction_id: transaction.transaction_id,
                    metadata: change_meta,
                    operations: chunk_ops,
                })
                .map_err(StagedCommitError::Runtime)?;
            let record =
                Arc::new(ChangeRecord::from_body(body).map_err(StagedCommitError::Runtime)?);
            record
                .validate_limits(&self.config)
                .map_err(StagedCommitError::Runtime)?;
            prev_deps = vec![record.id()];
            records.push(record);
        }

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
        let max_heads = self.config.effective_max_frontier_heads();
        let budget_limit = transaction.budget_limit;
        let staged_patches = (|| -> std::result::Result<Vec<Patch>, StagedCommitError<E>> {
            let mut batch = self.begin_silent_record_batch();
            for record in &records {
                batch
                    .apply(Arc::clone(record))
                    .map_err(StagedCommitError::Runtime)?;
                if !batch.contains_change(&record.id()) {
                    let err = batch
                        .quarantine_reason(record)
                        .unwrap_or(CollabError::PendingDependencies);
                    return Err(StagedCommitError::Runtime(err));
                }
            }
            if budget_limit == BudgetLimit::Hard {
                let heads_len = batch.runtime.graph.version().heads.len();
                if heads_len > max_heads {
                    return Err(StagedCommitError::Runtime(CollabError::limit_exceeded(
                        LimitKind::FrontierHeads,
                        heads_len,
                        max_heads,
                    )));
                }
            }
            batch
                .check_budget(budget_limit)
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
            persist(&records).map_err(StagedCommitError::Persist)?;
            batch
                .commit_with_patches()
                .map_err(StagedCommitError::Runtime)
        })();
        self.open_transactions = held_open_transactions;
        let patches = staged_patches?;
        let created = self.created_identities(&creating_all);
        Ok((
            DeferredChunkedCommitResult {
                changes: records,
                created,
                patches,
                group_id,
            },
            remap,
        ))
    }

    /// Convenience wrapper staging `commands` inside a transaction and committing via
    /// [`Self::commit_transaction_chunked`] (`ADR-0029` Item 7).
    pub fn transact_chunked(
        &mut self,
        metadata: TransactionMetadata,
        commands: &[Command],
    ) -> Result<ChunkedCommitResult> {
        let deferred = self.transact_chunked_deferred_hash(metadata, commands)?;
        let state_hash = self.state_hash()?;
        Ok(deferred.with_state_hash(state_hash))
    }

    /// Deferred-hash twin of [`Self::transact_chunked`] (`ADR-0029` Item 7).
    pub fn transact_chunked_deferred_hash(
        &mut self,
        metadata: TransactionMetadata,
        commands: &[Command],
    ) -> Result<DeferredChunkedCommitResult> {
        self.transact_chunked_gated_deferred_hash(
            metadata,
            commands,
            BudgetLimit::LocalReserve,
            false,
            |_| Ok::<(), std::convert::Infallible>(()),
        )
        .map_err(|err| match err {
            StagedCommitError::Runtime(error) => error,
            StagedCommitError::ConflictingDefinitions => {
                unreachable!("refuse_conflicting_definitions is false")
            }
            StagedCommitError::Persist(never) => match never {},
        })
    }

    /// Persist-before-install twin of [`Self::transact_chunked`] for relay `BulkCommandCommit`
    /// (`ADR-0029` Item 7).
    pub fn transact_chunked_gated<E>(
        &mut self,
        metadata: TransactionMetadata,
        commands: &[Command],
        budget_limit: BudgetLimit,
        refuse_conflicting_definitions: bool,
        persist: impl FnOnce(&[Arc<ChangeRecord>]) -> std::result::Result<(), E>,
    ) -> std::result::Result<ChunkedCommitResult, StagedCommitError<E>> {
        let deferred = self.transact_chunked_gated_deferred_hash(
            metadata,
            commands,
            budget_limit,
            refuse_conflicting_definitions,
            persist,
        )?;
        let state_hash = self.state_hash().map_err(StagedCommitError::Runtime)?;
        Ok(deferred.with_state_hash(state_hash))
    }

    /// Deferred-hash, persist-before-install twin of [`Self::transact_chunked`].
    pub fn transact_chunked_gated_deferred_hash<E>(
        &mut self,
        metadata: TransactionMetadata,
        commands: &[Command],
        budget_limit: BudgetLimit,
        refuse_conflicting_definitions: bool,
        persist: impl FnOnce(&[Arc<ChangeRecord>]) -> std::result::Result<(), E>,
    ) -> std::result::Result<DeferredChunkedCommitResult, StagedCommitError<E>> {
        self.transact_chunked_with_preconditions_gated_deferred_hash(
            metadata,
            &[],
            commands,
            budget_limit,
            refuse_conflicting_definitions,
            persist,
        )
    }

    /// Deferred-hash, persist-before-install chunked commit with optional preconditions (used by
    /// relay `BulkCommandCommit` when the uploaded command is a tag-20 conditional transaction).
    pub fn transact_chunked_with_preconditions_gated_deferred_hash<E>(
        &mut self,
        metadata: TransactionMetadata,
        preconditions: &[collab_types::TransactionPrecondition],
        commands: &[Command],
        budget_limit: BudgetLimit,
        refuse_conflicting_definitions: bool,
        persist: impl FnOnce(&[Arc<ChangeRecord>]) -> std::result::Result<(), E>,
    ) -> std::result::Result<DeferredChunkedCommitResult, StagedCommitError<E>> {
        self.clear_last_error();
        if let Err(error) = self.ensure_mutation_capacity() {
            self.ensure_error_detail(&error);
            return Err(StagedCommitError::Runtime(error));
        }
        if self.next_sequence.checked_add(1).is_none() {
            let error = CollabError::ActorSequenceExhausted;
            self.ensure_error_detail(&error);
            return Err(StagedCommitError::Runtime(error));
        }
        if self.queued_remote_changes.is_empty() && !preconditions.is_empty() {
            if let Err(error) = self.evaluate_preconditions(preconditions) {
                self.ensure_error_detail(&error);
                return Err(StagedCommitError::Runtime(error));
            }
        }
        let handle_counter = self.next_transaction_handle;
        let handle = self
            .begin_transaction_with_budget(metadata, budget_limit)
            .map_err(StagedCommitError::Runtime)?;
        for precondition in preconditions {
            self.add_precondition(handle, precondition.clone())
                .map_err(StagedCommitError::Runtime)?;
        }
        for command in commands {
            if let Err(error) = self.execute(handle, command.clone()) {
                let _ = self.abort(handle);
                self.next_transaction_handle = handle_counter;
                return Err(StagedCommitError::Runtime(error));
            }
        }
        match self.commit_transaction_chunked_gated_deferred_hash(
            handle,
            refuse_conflicting_definitions,
            persist,
        ) {
            Ok(deferred) => Ok(deferred),
            Err(error) => {
                let _ = self.abort(handle);
                self.next_transaction_handle = handle_counter;
                Err(error)
            }
        }
    }
}

/// Estimates the canonical CBOR byte contribution of a single operation for chunk packing.
fn estimate_chunk_op_bytes(op: &Operation) -> usize {
    match op {
        Operation::MergeBarrier | Operation::RootTextCreate => 16,
        Operation::TextInsertRun(run) => run.utf8.len() + 128,
        Operation::TextInsertInline(inline) => {
            collab_history::canonical_value_to_cbor(&inline.value)
                .map(|v| collab_codec::encoded_size(&v) + 128)
                .unwrap_or(256)
        }
        Operation::TextDeleteAtoms(del) => del.intervals.len() * 48 + 64,
        Operation::TextMarkSpan(span) => {
            let val_bytes = match &span.value {
                MarkValue::Clear => 8,
                MarkValue::Set(v) => collab_history::canonical_value_to_cbor(v)
                    .map(|c| collab_codec::encoded_size(&c))
                    .unwrap_or(64),
            };
            span.key.len() + val_bytes + 192
        }
        Operation::CommentCreate(comment) => {
            comment.message.body.len()
                + comment.quoted_context.as_ref().map_or(0, String::len)
                + 256
        }
        Operation::CommentAppendMessage(reply) => reply.message.body.len() + 128,
        Operation::CommentSetStatus(_) => 64,
        Operation::ComponentCreate(create) => {
            let fields_bytes: usize = create
                .initial_fields
                .iter()
                .map(|(k, v)| {
                    k.len()
                        + collab_history::canonical_value_to_cbor(v)
                            .map(|c| collab_codec::encoded_size(&c))
                            .unwrap_or(64)
                        + 16
                })
                .sum();
            create.definition.type_id.len() + fields_bytes + create.references.len() * 80 + 160
        }
        Operation::ComponentSetField(set) => {
            let val_bytes = match &set.value {
                MarkValue::Clear => 8,
                MarkValue::Set(v) => collab_history::canonical_value_to_cbor(v)
                    .map(|c| collab_codec::encoded_size(&c))
                    .unwrap_or(64),
            };
            set.field.len() + set.key.as_ref().map_or(0, String::len) + val_bytes + 96
        }
        Operation::ComponentPlacement(placement) => {
            let slot_len = match &placement.action {
                PlacementAction::Attach {
                    target: PlacementTarget::ComponentSlot { slot, .. },
                    ..
                }
                | PlacementAction::Move {
                    target: PlacementTarget::ComponentSlot { slot, .. },
                    ..
                }
                | PlacementAction::Restore {
                    target: PlacementTarget::ComponentSlot { slot, .. },
                    ..
                } => slot.len(),
                _ => 0,
            };
            slot_len + 128
        }
        Operation::RegistryAppend(append) => append
            .definitions
            .iter()
            .map(|d| {
                collab_history::canonical_value_to_cbor(d)
                    .map(|c| collab_codec::encoded_size(&c) + 32)
                    .unwrap_or(1024)
            })
            .sum::<usize>()
            .saturating_add(64),
        Operation::ScopePolicySet(policy) => collab_history::scope_policy_v1_to_cbor(policy)
            .map(|c| collab_codec::encoded_size(&c) + 64)
            .unwrap_or(512),
    }
}

/// Partitions `operations` into contiguous non-empty index ranges where each range has at most
/// `chunk_max_ops` operations and estimated encoded size at most `chunk_max_bytes` (allowing a
/// single oversized operation alone in its chunk up to `hard_max_bytes`).
fn partition_operations_into_chunks(
    operations: &[Operation],
    chunk_max_ops: usize,
    chunk_max_bytes: usize,
    hard_max_bytes: usize,
) -> Result<Vec<std::ops::Range<usize>>> {
    if operations.is_empty() {
        return Err(CollabError::EmptyOperations);
    }
    const HEADER_OVERHEAD: usize = 1024;
    let mut ranges = Vec::new();
    let mut start = 0usize;
    let mut approx_bytes = HEADER_OVERHEAD;
    for (idx, op) in operations.iter().enumerate() {
        let op_bytes = estimate_chunk_op_bytes(op);
        let cur_len = idx - start;
        if cur_len > 0
            && (cur_len >= chunk_max_ops || approx_bytes.saturating_add(op_bytes) > chunk_max_bytes)
        {
            ranges.push(start..idx);
            start = idx;
            approx_bytes = HEADER_OVERHEAD;
        }
        if approx_bytes.saturating_add(op_bytes) > hard_max_bytes && idx == start {
            // Let `record.validate_limits(&self.config)` report the exact LimitExceeded if a
            // single operation exceeds `hard_max_bytes`.
        }
        approx_bytes = approx_bytes.saturating_add(op_bytes);
    }
    if start < operations.len() {
        ranges.push(start..operations.len());
    }
    Ok(ranges)
}

/// Produces a sanitized structured refusal detail for a failed local command (`ADR-0029` Item 10).
/// Never includes document text content, comment bodies, or user field values.
fn diagnose_command_refusal(
    kernel: &collab_snapshot::kernel::ComponentKernelMetadata,
    scope_id: ScopeId,
    command: &Command,
    error: &CollabError,
) -> collab_types::StructuredRefusalDetail {
    match command {
        Command::AttachComponent {
            component_id,
            target,
            before,
            after,
        }
        | Command::MoveComponent {
            component_id,
            target,
            before,
            after,
        }
        | Command::RestoreComponent {
            component_id,
            target,
            before,
            after,
        } => {
            if matches!(
                error,
                CollabError::ComponentKernel(ComponentKernelError::InvalidPlacement)
            ) {
                let action = match command {
                    Command::AttachComponent { .. } => PlacementAction::Attach {
                        target: target.clone(),
                        before: *before,
                        after: *after,
                    },
                    Command::MoveComponent { .. } => PlacementAction::Move {
                        target: target.clone(),
                        before: *before,
                        after: *after,
                    },
                    Command::RestoreComponent { .. } => PlacementAction::Restore {
                        target: target.clone(),
                        before: *before,
                        after: *after,
                    },
                    _ => unreachable!(),
                };
                let reason = infer_local_placement_reason(kernel, *component_id, &action);
                return kernel.diagnose_placement_refusal(*component_id, &action, reason);
            }
        }
        Command::DetachComponent { component_id } => {
            if matches!(
                error,
                CollabError::ComponentKernel(ComponentKernelError::InvalidPlacement)
            ) {
                let reason =
                    infer_local_placement_reason(kernel, *component_id, &PlacementAction::Detach);
                return kernel.diagnose_placement_refusal(
                    *component_id,
                    &PlacementAction::Detach,
                    reason,
                );
            }
        }
        Command::TombstoneComponent { component_id } => {
            if matches!(
                error,
                CollabError::ComponentKernel(ComponentKernelError::InvalidPlacement)
            ) {
                let reason = infer_local_placement_reason(
                    kernel,
                    *component_id,
                    &PlacementAction::Tombstone,
                );
                return kernel.diagnose_placement_refusal(
                    *component_id,
                    &PlacementAction::Tombstone,
                    reason,
                );
            }
        }
        Command::CreateComponent {
            definition,
            initial_fields,
            references,
        } => {
            let create = collab_types::ComponentCreate {
                definition: definition.clone(),
                initial_fields: initial_fields.clone(),
                references: references.clone(),
            };
            if let Some(detail) = kernel.diagnose_create_generic_refusal(&create, scope_id) {
                return detail;
            }
        }
        Command::SetField {
            component_id,
            field,
            key,
            value,
        } => {
            let write = ComponentSetField {
                component_id: *component_id,
                field: field.clone(),
                key: key.clone(),
                value: value.clone(),
            };
            if let Some(detail) = kernel.diagnose_set_generic_field_refusal(&write) {
                return detail;
            }
            if matches!(
                error,
                CollabError::ComponentKernel(ComponentKernelError::ComponentTombstoned)
            ) {
                return collab_types::StructuredRefusalDetail::field_refusal(
                    error.code(),
                    "component_tombstoned",
                    Some(*component_id),
                    Some(field),
                    key.as_deref(),
                );
            }
        }
        Command::AppendRegistryDefinitions { definitions } => {
            if matches!(
                error,
                CollabError::ComponentKernel(
                    ComponentKernelError::InvalidDefinition
                        | ComponentKernelError::UnsupportedStateProfile
                        | ComponentKernelError::LimitExceeded { .. }
                )
            ) {
                if let Some(detail) =
                    kernel.diagnose_append_registry_definitions_refusal(definitions)
                {
                    return detail;
                }
            }
        }
        Command::SetMark { text_id, key, .. } | Command::ClearMark { text_id, key, .. } => {
            if let CollabError::Structural(msg) = error {
                if msg.starts_with("reason=text_policy_override_violation;") {
                    return crate::policy::text_policy_refusal_detail(
                        kernel,
                        "text_policy_override_violation",
                        *text_id,
                        Some(key.as_str()),
                        None,
                    );
                }
                if msg.starts_with("reason=text_policy_violation;") {
                    return crate::policy::text_policy_refusal_detail(
                        kernel,
                        "text_policy_violation",
                        *text_id,
                        Some(key.as_str()),
                        None,
                    );
                }
            }
        }
        Command::InsertInline { text_id, kind, .. } => {
            if let CollabError::Structural(msg) = error {
                if msg.starts_with("reason=text_policy_override_violation;") {
                    return crate::policy::text_policy_refusal_detail(
                        kernel,
                        "text_policy_override_violation",
                        *text_id,
                        None,
                        Some(kind.id()),
                    );
                }
                if msg.starts_with("reason=text_policy_violation;") {
                    return crate::policy::text_policy_refusal_detail(
                        kernel,
                        "text_policy_violation",
                        *text_id,
                        None,
                        Some(kind.id()),
                    );
                }
            }
        }
        Command::AnchoredText(anchored) => {
            if let CollabError::Structural(msg) = error {
                if let collab_types::AnchoredTextCommand::SetMark { range, key, .. }
                | collab_types::AnchoredTextCommand::ClearMark { range, key, .. } =
                    anchored.as_ref()
                {
                    if msg.starts_with("reason=text_policy_override_violation;") {
                        return crate::policy::text_policy_refusal_detail(
                            kernel,
                            "text_policy_override_violation",
                            range.start.text_id,
                            Some(key.as_str()),
                            None,
                        );
                    }
                    if msg.starts_with("reason=text_policy_violation;") {
                        return crate::policy::text_policy_refusal_detail(
                            kernel,
                            "text_policy_violation",
                            range.start.text_id,
                            Some(key.as_str()),
                            None,
                        );
                    }
                }
            }
        }
        _ => {}
    }
    collab_types::StructuredRefusalDetail::from_collab_error(error)
}

fn infer_local_placement_reason(
    kernel: &collab_snapshot::kernel::ComponentKernelMetadata,
    component_id: ComponentId,
    action: &PlacementAction,
) -> Option<collab_types::PlacementConflictReason> {
    use collab_types::PlacementConflictReason as Reason;
    if kernel.generic_component(component_id).is_none() {
        return Some(Reason::TargetUnavailable);
    }
    let Some(lifecycle) = kernel.placement_lifecycle(component_id) else {
        return Some(Reason::TargetUnavailable);
    };
    let valid_transition = match action {
        PlacementAction::Attach { .. } => matches!(lifecycle, ComponentLifecycleState::Detached),
        PlacementAction::Move { .. } => {
            matches!(lifecycle, ComponentLifecycleState::Attached { .. })
        }
        PlacementAction::Detach => matches!(
            lifecycle,
            ComponentLifecycleState::Attached { .. } | ComponentLifecycleState::Detached
        ),
        PlacementAction::Tombstone => !matches!(lifecycle, ComponentLifecycleState::Tombstoned),
        PlacementAction::Restore { .. } => matches!(lifecycle, ComponentLifecycleState::Tombstoned),
    };
    if !valid_transition {
        return Some(Reason::InvalidLifecycleTransition);
    }
    if let PlacementAction::Attach {
        target,
        before,
        after,
    }
    | PlacementAction::Move {
        target,
        before,
        after,
    }
    | PlacementAction::Restore {
        target,
        before,
        after,
    } = action
    {
        for block_ref in [*before, *after] {
            if let BlockRef::Component(id) = block_ref {
                if id == component_id || !kernel.placement_attached_in(id, target).unwrap_or(false)
                {
                    return Some(Reason::InvalidAnchorOrder);
                }
            }
        }
    }
    kernel
        .placement_would_skip(component_id, action)
        .ok()
        .flatten()
}

/// Outcome of staging and validating a one-shot transaction inside an in-place kernel window.
struct StagedWindowTx {
    record: Arc<ChangeRecord>,
    stage: Stage,
    staged: StagedBudget,
    creating: Vec<Creating>,
    patches: Vec<Patch>,
    inverses: Vec<crate::undo_stack::Inverse>,
}

/// What one step of a transaction produced: its operations, the patches, the identities it created,
/// and the components and slots that its placement touched (for the growth bound of the budgets).
type StepOutcome = (
    Vec<Operation>,
    Vec<Patch>,
    Vec<CreatedIdentity>,
    PlacementTouch,
);

type StepError = Box<(CollabError, collab_types::StructuredRefusalDetail)>;

/// One command of a transaction, run with the transaction's layers mounted on `kernel`: lowers the
/// command, computes its patches, applies its one operation to the transaction's overlays, and
/// reports the operation, the patches, and the identities it created. The overlay is unchanged when
/// the step is refused, because every operation is atomic.
#[allow(clippy::too_many_arguments)]
fn run_command_step(
    command: &Command,
    scope_id: ScopeId,
    authoring_privileges: collab_types::AuthoringPrivileges,
    graph: &ChangeGraph,
    texts: &SharedMap<TextId, TextEntry>,
    comments: &SharedMap<CommentId, CommentEntry>,
    kernel: &mut collab_snapshot::kernel::ComponentKernelMetadata,
    transaction: &mut OpenTransaction,
) -> std::result::Result<StepOutcome, StepError> {
    let first_index = u32::try_from(transaction.operations.len()).map_err(|_| {
        let err = CollabError::InvalidOperationIndex;
        let detail = collab_types::StructuredRefusalDetail::from_collab_error(&err);
        Box::new((err, detail))
    })?;
    // The OperationId of the command's first operation. A creating operation 129 names its
    // component by this identity (ADR-0022 decision 2.1).
    let creating = OperationId::new(
        transaction.actor_id,
        transaction.actor_sequence,
        first_index,
    )
    .map_err(|err| {
        let detail = collab_types::StructuredRefusalDetail::from_collab_error(&err);
        Box::new((err, detail))
    })?;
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
    if let Err(err) =
        crate::policy::validate_local_command_against_policy(command, reads, authoring_privileges)
    {
        let detail = diagnose_command_refusal(reads.component_kernel, scope_id, command, &err);
        return Err(Box::new((err, detail)));
    }
    let operations = lower_command_ops(command, reads, creating).map_err(|err| {
        let detail = diagnose_command_refusal(reads.component_kernel, scope_id, command, &err);
        Box::new((err, detail))
    })?;
    let mut patches = patches_for_command(command, reads, creating).map_err(|err| {
        let detail = diagnose_command_refusal(reads.component_kernel, scope_id, command, &err);
        Box::new((err, detail))
    })?;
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
        let skip = kernel
            .placement_would_skip(placement.component_id, &placement.action)
            .map_err(|err| {
                let detail = collab_types::StructuredRefusalDetail::from_collab_error(&err);
                Box::new((err, detail))
            })?;
        if let Some(reason) = skip {
            let detail = kernel.diagnose_placement_refusal(
                placement.component_id,
                &placement.action,
                Some(reason),
            );
            return Err(Box::new((
                CollabError::ComponentKernel(ComponentKernelError::InvalidPlacement),
                detail,
            )));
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
        )
        .map_err(|err| {
            let detail = collab_types::StructuredRefusalDetail::from_collab_error(&err);
            Box::new((err, detail))
        })?;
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
            let detail = diagnose_command_refusal(kernel, scope_id, command, &error);
            return Err(Box::new((error, detail)));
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
    if transaction.operations.iter().any(|operation| {
        matches!(
            operation,
            Operation::ComponentPlacement(_) | Operation::ScopePolicySet(_)
        )
    }) {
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

#[cfg(test)]
mod item12_scale_and_window_tests {
    use super::*;
    use crate::counters;
    use collab_snapshot::kernel::{ComponentDefinition, ComponentDefinitionKey, ComponentRegistry};
    use collab_types::{
        ActorId, AuthoringPrivileges, CanonicalValue, DefinitionKey, PinnedDefinitionKey,
        ScopePolicyV1, ScopeRootLeading, ScopeRootLeadingEntry, ScopeRootPolicy,
    };

    fn actor(byte: u8) -> ActorId {
        ActorId::from_bytes([byte; 16])
    }

    fn pinned(type_id: &str) -> PinnedDefinitionKey {
        let key = ComponentDefinitionKey {
            type_id: type_id.into(),
            schema_version: 1,
        };
        PinnedDefinitionKey {
            type_id: type_id.into(),
            schema_version: 1,
            definition_hash: ComponentRegistry::official()
                .definition(&key)
                .expect("official definition exists")
                .hash(),
        }
    }

    fn cv_map(entries: Vec<(&str, CanonicalValue)>) -> CanonicalValue {
        let mut mapped: Vec<(CanonicalValue, CanonicalValue)> = entries
            .into_iter()
            .map(|(k, v)| (CanonicalValue::Text(k.to_owned()), v))
            .collect();
        mapped.sort_by(|(a, _), (b, _)| {
            let (CanonicalValue::Text(ak), CanonicalValue::Text(bk)) = (a, b) else {
                unreachable!()
            };
            ak.len().cmp(&bk.len()).then_with(|| ak.cmp(bk))
        });
        CanonicalValue::Map(mapped)
    }

    fn keyed_section_manifest() -> CanonicalValue {
        cv_map(vec![
            ("manifest_format", CanonicalValue::Int(1)),
            (
                "type_id",
                CanonicalValue::Text("com.example.section".into()),
            ),
            ("schema_version", CanonicalValue::Int(1)),
            (
                "state_profile",
                CanonicalValue::Text("core.generic.v1".into()),
            ),
            ("capabilities", CanonicalValue::Array(vec![])),
            (
                "fields",
                cv_map(vec![(
                    "section_key",
                    cv_map(vec![
                        ("kind", CanonicalValue::Text("profile_state".into())),
                        ("state_class", CanonicalValue::Text("replicated".into())),
                        (
                            "value_schema",
                            cv_map(vec![
                                ("type", CanonicalValue::Text("text".into())),
                                ("max_bytes", CanonicalValue::Int(64)),
                            ]),
                        ),
                        ("required", CanonicalValue::Bool(true)),
                        ("immutable", CanonicalValue::Bool(true)),
                        ("unique_among_siblings", CanonicalValue::Bool(true)),
                    ]),
                )]),
            ),
            ("slots", cv_map(vec![])),
            ("commands", CanonicalValue::Array(vec![])),
            ("anchors", CanonicalValue::Array(vec![])),
            (
                "migration_policy",
                CanonicalValue::Text("explicit_only".into()),
            ),
        ])
    }

    #[test]
    fn scale_2000_root_paragraphs_converges_and_matches_snapshot_decoded_replica() {
        let mut author = DocumentRuntime::new(DocumentId::default(), ScopeId::default(), actor(1));
        let mut peer = DocumentRuntime::new(DocumentId::default(), ScopeId::default(), actor(2));
        let para_def = pinned("core.paragraph");

        let count = 2_000usize;
        let mut expected_order = Vec::with_capacity(count);
        let mut changes = Vec::with_capacity(count + 3);

        for i in 0..count {
            let create_op = OperationId::new(author.actor_id, author.next_sequence, 0).unwrap();
            let cid = collab_history::component_id_for_create(create_op).unwrap();
            let before = expected_order
                .last()
                .copied()
                .map_or(BlockRef::Start, BlockRef::Component);

            if i >= count - 20 {
                counters::reset();
            }
            let committed = author
                .transact_deferred_hash(
                    TransactionMetadata::default(),
                    &[
                        Command::CreateComponent {
                            definition: para_def.clone(),
                            initial_fields: BTreeMap::new(),
                            references: BTreeMap::new(),
                        },
                        Command::AttachComponent {
                            component_id: cid,
                            target: PlacementTarget::ScopeRoot,
                            before,
                            after: BlockRef::End,
                        },
                    ],
                )
                .unwrap();
            if i >= count - 20 {
                let counts = counters::read();
                assert_eq!(counts.reducer_clones, 0, "zero reducer clones on transact");
                assert_eq!(counts.runtime_clones, 0, "zero runtime clones on transact");
                assert_eq!(counts.state_derivations, 0, "zero state derivations");
                assert_eq!(counts.state_hashes, 0, "zero state hashes");
            }
            expected_order.push(cid);
            changes.push(committed.outbound_change);
        }

        // Verify sublinear index/access queries across multi-leaf SlotChildren boundaries.
        let root = PlacementTarget::ScopeRoot;
        assert_eq!(
            author.component_kernel.placement_children_len(&root),
            Some(count)
        );
        for probe in [0usize, 31, 32, 63, 64, 65, 1_000, 1_999] {
            let id = expected_order[probe];
            assert_eq!(
                author.component_kernel.placement_child_index(&root, id),
                Some(probe)
            );
            assert_eq!(
                author.component_kernel.placement_child_at(&root, probe),
                Some(id)
            );
            assert_eq!(
                author.component_kernel.placement_attached_in(id, &root),
                Some(true)
            );
        }

        // Exercise moves across the 2,000-sibling tree with zero reducer clones.
        let last = expected_order.pop().unwrap();
        expected_order.insert(0, last);
        counters::reset();
        let mv1 = author
            .transact_deferred_hash(
                TransactionMetadata::default(),
                &[Command::MoveComponent {
                    component_id: last,
                    target: root.clone(),
                    before: BlockRef::Start,
                    after: BlockRef::Component(expected_order[1]),
                }],
            )
            .unwrap();
        assert_eq!(counters::read().reducer_clones, 0);
        changes.push(mv1.outbound_change);

        let mid = expected_order.remove(1_000);
        let anchor_before = *expected_order.last().unwrap();
        expected_order.push(mid);
        counters::reset();
        let mv2 = author
            .transact_deferred_hash(
                TransactionMetadata::default(),
                &[Command::MoveComponent {
                    component_id: mid,
                    target: root.clone(),
                    before: BlockRef::Component(anchor_before),
                    after: BlockRef::End,
                }],
            )
            .unwrap();
        assert_eq!(counters::read().reducer_clones, 0);
        changes.push(mv2.outbound_change);

        // Replicate every change into `peer`.
        for bytes in &changes {
            peer.apply_change_deferred_hash(bytes).unwrap();
        }

        // Decode a 3rd replica from the canonical snapshot blob and prove bit-for-bit identity.
        let blob = author.current_snapshot().snapshot_blob_bytes().unwrap();
        let validated = Snapshot::decode_canonical(&blob).unwrap();
        let decoded = DocumentRuntime::from_snapshot(validated, actor(3)).unwrap();

        assert_eq!(author.children_view(&root).unwrap(), expected_order);
        assert_eq!(peer.children_view(&root).unwrap(), expected_order);
        assert_eq!(decoded.children_view(&root).unwrap(), expected_order);

        let author_hash = author.state_hash().unwrap();
        assert_eq!(peer.state_hash().unwrap(), author_hash);
        assert_eq!(decoded.state_hash().unwrap(), author_hash);
    }

    #[test]
    fn window_transact_atomic_rollback_and_unique_sibling_index_and_shared_would_skip() {
        let mut rt = DocumentRuntime::new(DocumentId::default(), ScopeId::default(), actor(9));
        rt.set_authoring_privileges(AuthoringPrivileges::structural());

        // Register custom `unique_among_siblings` section definition and set a Wave 1 scope policy
        // with `leading` (`core.heading@1` level=1, max=1) + body (`com.example.section@1`).
        let manifest = keyed_section_manifest();
        let def = ComponentDefinition::from_manifest(manifest.clone()).unwrap();
        let section_pinned = PinnedDefinitionKey {
            type_id: def.key().type_id.clone(),
            schema_version: def.key().schema_version,
            definition_hash: def.hash(),
        };
        let policy = ScopePolicyV1 {
            scope_root: Some(ScopeRootPolicy {
                allowed_definitions: vec![DefinitionKey {
                    type_id: "com.example.section".into(),
                    schema_version: 1,
                }],
                allowed_capabilities: vec![],
                max: None,
                leading: Some(ScopeRootLeading {
                    entries: vec![ScopeRootLeadingEntry {
                        definition: DefinitionKey {
                            type_id: "core.heading".into(),
                            schema_version: 1,
                        },
                        field_equals: BTreeMap::from([("level".into(), CanonicalValue::Int(1))]),
                        empty_texts: BTreeSet::new(),
                    }],
                    max: 1,
                }),
            }),
            protected_definitions: vec![],
            text_policy_overrides: vec![],
        };
        rt.transact_deferred_hash(
            TransactionMetadata::default(),
            &[
                Command::AppendRegistryDefinitions {
                    definitions: vec![manifest],
                },
                Command::SetScopePolicy(policy),
            ],
        )
        .unwrap();

        // Attach leading h1 title.
        let h1_op = OperationId::new(rt.actor_id, rt.next_sequence, 0).unwrap();
        let h1_id = collab_history::component_id_for_create(h1_op).unwrap();
        rt.transact_deferred_hash(
            TransactionMetadata::default(),
            &[
                Command::CreateComponent {
                    definition: pinned("core.heading"),
                    initial_fields: BTreeMap::from([("level".into(), CanonicalValue::Int(1))]),
                    references: BTreeMap::new(),
                },
                Command::AttachComponent {
                    component_id: h1_id,
                    target: PlacementTarget::ScopeRoot,
                    before: BlockRef::Start,
                    after: BlockRef::End,
                },
            ],
        )
        .unwrap();

        // Attach 80 uniquely keyed sections (exercises multi-leaf SlotChildren + unique_keys index).
        let mut section_ids = Vec::new();
        for i in 0..80usize {
            let op_id = OperationId::new(rt.actor_id, rt.next_sequence, 0).unwrap();
            let sid = collab_history::component_id_for_create(op_id).unwrap();
            let before = section_ids
                .last()
                .copied()
                .map_or(BlockRef::Component(h1_id), BlockRef::Component);
            counters::reset();
            rt.transact_deferred_hash(
                TransactionMetadata::default(),
                &[
                    Command::CreateComponent {
                        definition: section_pinned.clone(),
                        initial_fields: BTreeMap::from([(
                            "section_key".into(),
                            CanonicalValue::Text(format!("sec-{i}")),
                        )]),
                        references: BTreeMap::new(),
                    },
                    Command::AttachComponent {
                        component_id: sid,
                        target: PlacementTarget::ScopeRoot,
                        before,
                        after: BlockRef::End,
                    },
                ],
            )
            .unwrap();
            assert_eq!(counters::read().reducer_clones, 0);
            section_ids.push(sid);
        }

        let hash_before = rt.state_hash().unwrap();
        let children_before = rt.children_view(&PlacementTarget::ScopeRoot).unwrap();
        assert_eq!(children_before.len(), 81);

        // 1. Mid-transaction Wave 1 duplicate sibling key refusal rolls back atomically (0 clones).
        let dup_op_0 = OperationId::new(rt.actor_id, rt.next_sequence, 0).unwrap();
        let dup_ok = collab_history::component_id_for_create(dup_op_0).unwrap();
        let dup_op_2 = OperationId::new(rt.actor_id, rt.next_sequence, 2).unwrap();
        let dup_bad = collab_history::component_id_for_create(dup_op_2).unwrap();
        counters::reset();
        let dup_err = rt.transact_deferred_hash(
            TransactionMetadata::default(),
            &[
                Command::CreateComponent {
                    definition: section_pinned.clone(),
                    initial_fields: BTreeMap::from([(
                        "section_key".into(),
                        CanonicalValue::Text("sec-fresh".into()),
                    )]),
                    references: BTreeMap::new(),
                },
                Command::AttachComponent {
                    component_id: dup_ok,
                    target: PlacementTarget::ScopeRoot,
                    before: BlockRef::Component(*section_ids.last().unwrap()),
                    after: BlockRef::End,
                },
                Command::CreateComponent {
                    definition: section_pinned.clone(),
                    initial_fields: BTreeMap::from([(
                        "section_key".into(),
                        CanonicalValue::Text("sec-42".into()),
                    )]),
                    references: BTreeMap::new(),
                },
                Command::AttachComponent {
                    component_id: dup_bad,
                    target: PlacementTarget::ScopeRoot,
                    before: BlockRef::Component(dup_ok),
                    after: BlockRef::End,
                },
            ],
        );
        assert!(dup_err.is_err());
        assert_eq!(counters::read().reducer_clones, 0);
        assert_eq!(
            rt.children_view(&PlacementTarget::ScopeRoot).unwrap(),
            children_before
        );
        assert!(rt.component_kernel.generic_component(dup_ok).is_none());
        assert!(rt.component_kernel.generic_component(dup_bad).is_none());
        assert_eq!(rt.state_hash().unwrap(), hash_before);

        // 2. Gated persist failure rolls back atomically with zero reducer clones.
        let persist_op = OperationId::new(rt.actor_id, rt.next_sequence, 0).unwrap();
        let persist_cid = collab_history::component_id_for_create(persist_op).unwrap();
        counters::reset();
        let persist_err = rt.transact_gated_deferred_hash(
            TransactionMetadata::default(),
            &[
                Command::CreateComponent {
                    definition: section_pinned.clone(),
                    initial_fields: BTreeMap::from([(
                        "section_key".into(),
                        CanonicalValue::Text("sec-persist-fail".into()),
                    )]),
                    references: BTreeMap::new(),
                },
                Command::AttachComponent {
                    component_id: persist_cid,
                    target: PlacementTarget::ScopeRoot,
                    before: BlockRef::Component(*section_ids.last().unwrap()),
                    after: BlockRef::End,
                },
            ],
            BudgetLimit::Hard,
            false,
            |_| Err("simulated persist failure"),
        );
        assert!(matches!(persist_err, Err(StagedCommitError::Persist(_))));
        assert_eq!(counters::read().reducer_clones, 0);
        assert_eq!(
            rt.children_view(&PlacementTarget::ScopeRoot).unwrap(),
            children_before
        );
        assert!(rt.component_kernel.generic_component(persist_cid).is_none());
        assert_eq!(rt.state_hash().unwrap(), hash_before);

        // 3. Read-only `placement_would_skip` with a live held Snapshot (Arc::strong_count > 1)
        // performs zero reducer clones and does not mutate the snapshot.
        let held_snapshot = rt.current_snapshot();
        let held_hash = held_snapshot.state_hash().unwrap();
        counters::reset();
        let skip_move = rt
            .component_kernel
            .placement_would_skip(
                section_ids[10],
                &PlacementAction::Move {
                    target: PlacementTarget::ScopeRoot,
                    before: BlockRef::Component(h1_id),
                    after: BlockRef::Component(section_ids[0]),
                },
            )
            .unwrap();
        assert_eq!(skip_move, None);
        assert_eq!(counters::read().reducer_clones, 0);
        assert_eq!(held_snapshot.state_hash().unwrap(), held_hash);
        drop(held_snapshot);

        // 4. Moving a keyed section within the same slot succeeds, and detaching releases its key
        // in `unique_keys` so a new section can claim the released key.
        rt.transact_deferred_hash(
            TransactionMetadata::default(),
            &[Command::MoveComponent {
                component_id: section_ids[10],
                target: PlacementTarget::ScopeRoot,
                before: BlockRef::Component(h1_id),
                after: BlockRef::Component(section_ids[0]),
            }],
        )
        .unwrap();
        rt.transact_deferred_hash(
            TransactionMetadata::default(),
            &[Command::DetachComponent {
                component_id: section_ids[42],
            }],
        )
        .unwrap();
        let reuse_op = OperationId::new(rt.actor_id, rt.next_sequence, 0).unwrap();
        let reuse_cid = collab_history::component_id_for_create(reuse_op).unwrap();
        rt.transact_deferred_hash(
            TransactionMetadata::default(),
            &[
                Command::CreateComponent {
                    definition: section_pinned,
                    initial_fields: BTreeMap::from([(
                        "section_key".into(),
                        CanonicalValue::Text("sec-42".into()),
                    )]),
                    references: BTreeMap::new(),
                },
                Command::AttachComponent {
                    component_id: reuse_cid,
                    target: PlacementTarget::ScopeRoot,
                    before: BlockRef::Component(*section_ids.last().unwrap()),
                    after: BlockRef::End,
                },
            ],
        )
        .unwrap();

        // Snapshot round-trip proves canonical identity after all unique-index & window mutations.
        let blob = rt.current_snapshot().snapshot_blob_bytes().unwrap();
        let validated = Snapshot::decode_canonical(&blob).unwrap();
        let restored = DocumentRuntime::from_snapshot(validated, actor(10)).unwrap();
        assert_eq!(restored.state_hash().unwrap(), rt.state_hash().unwrap());
    }

    #[test]
    fn item_15a_15b_15d_runtime_diagnostics_and_bulk_host_step() {
        let mut rt = DocumentRuntime::new(
            DocumentId::from_bytes([151; 16]),
            ScopeId::from_bytes([151; 16]),
            actor(1),
        );
        rt.set_authoring_privileges(collab_types::AuthoringPrivileges { structural: true });

        let cv_map = |entries: Vec<(&str, CanonicalValue)>| {
            CanonicalValue::Map(
                entries
                    .into_iter()
                    .map(|(k, v)| (CanonicalValue::Text(k.into()), v))
                    .collect(),
            )
        };
        let valid_manifest_entries = |type_id: &str| {
            vec![
                ("manifest_format", CanonicalValue::Int(1)),
                ("type_id", CanonicalValue::Text(type_id.into())),
                ("schema_version", CanonicalValue::Int(1)),
                (
                    "state_profile",
                    CanonicalValue::Text("core.generic.v1".into()),
                ),
                ("fields", CanonicalValue::Map(vec![])),
                ("slots", CanonicalValue::Map(vec![])),
                ("commands", CanonicalValue::Array(vec![])),
                ("anchors", CanonicalValue::Array(vec![])),
                (
                    "capabilities",
                    CanonicalValue::Array(vec![CanonicalValue::Text("core.flow-block".into())]),
                ),
                (
                    "migration_policy",
                    CanonicalValue::Text("explicit_only".into()),
                ),
            ]
        };
        let with_override = |type_id: &str, key: &str, val: CanonicalValue| {
            let mut entries = valid_manifest_entries(type_id);
            for (k, v) in &mut entries {
                if *k == key {
                    *v = val.clone();
                }
            }
            cv_map(entries)
        };

        // --- Item 15(a): Invalid component manifest structured diagnostics ---
        let bad_unique = with_override(
            "com.example.bad-unique",
            "fields",
            cv_map(vec![(
                "sec_key",
                cv_map(vec![
                    ("kind", CanonicalValue::Text("profile_state".into())),
                    ("state_class", CanonicalValue::Text("replicated".into())),
                    ("required", CanonicalValue::Bool(false)),
                    ("immutable", CanonicalValue::Bool(true)),
                    ("unique_among_siblings", CanonicalValue::Bool(true)),
                    (
                        "value_schema",
                        cv_map(vec![("type", CanonicalValue::Text("text".into()))]),
                    ),
                ]),
            )]),
        );
        let err = rt
            .transact(
                TransactionMetadata::default(),
                &[Command::AppendRegistryDefinitions {
                    definitions: vec![bad_unique],
                }],
            )
            .unwrap_err();
        assert_eq!(
            err,
            CollabError::ComponentKernel(ComponentKernelError::InvalidDefinition)
        );
        assert_eq!(
            rt.last_error_message(),
            Some(
                "reason=unique_among_siblings_requires_required_immutable; type_id=com.example.bad-unique; field=sec_key;"
            )
        );

        let bad_plain = with_override(
            "com.example.bad-plain",
            "fields",
            cv_map(vec![(
                "label",
                cv_map(vec![
                    ("kind", CanonicalValue::Text("owned_resource".into())),
                    ("state_class", CanonicalValue::Text("replicated".into())),
                    ("required", CanonicalValue::Bool(true)),
                    ("primitive", CanonicalValue::Text("RText".into())),
                    ("text_policy", CanonicalValue::Text("plain".into())),
                    (
                        "allowed_marks",
                        CanonicalValue::Array(vec![CanonicalValue::Text("core.bold".into())]),
                    ),
                ]),
            )]),
        );
        let _ = rt
            .transact(
                TransactionMetadata::default(),
                &[Command::AppendRegistryDefinitions {
                    definitions: vec![bad_plain],
                }],
            )
            .unwrap_err();
        assert_eq!(
            rt.last_error_message(),
            Some(
                "reason=plain_text_forbids_allowed_marks_or_inlines; type_id=com.example.bad-plain; field=label;"
            )
        );

        let bad_cap = with_override(
            "com.example.bad-cap",
            "capabilities",
            CanonicalValue::Array(vec![CanonicalValue::Text("core.evil".into())]),
        );
        let _ = rt
            .transact(
                TransactionMetadata::default(),
                &[Command::AppendRegistryDefinitions {
                    definitions: vec![bad_cap],
                }],
            )
            .unwrap_err();
        assert_eq!(
            rt.last_error_message(),
            Some("reason=undeclared_core_capability; type_id=com.example.bad-cap;")
        );

        let bad_slot = with_override(
            "com.example.bad-slot",
            "slots",
            cv_map(vec![(
                "body",
                cv_map(vec![
                    ("min", CanonicalValue::Int(0)),
                    ("max", CanonicalValue::Null),
                    ("allowed_definitions", CanonicalValue::Array(vec![])),
                ]),
            )]),
        );
        let _ = rt
            .transact(
                TransactionMetadata::default(),
                &[Command::AppendRegistryDefinitions {
                    definitions: vec![bad_slot],
                }],
            )
            .unwrap_err();
        assert_eq!(
            rt.last_error_message(),
            Some("reason=empty_slot_admission; type_id=com.example.bad-slot; slot=body;")
        );

        // --- Item 15(b): allowed_marks / allowed_inlines & text_policy_overrides details ---
        let restricted_manifest = with_override(
            "com.example.restricted-text",
            "fields",
            cv_map(vec![(
                "caption",
                cv_map(vec![
                    ("kind", CanonicalValue::Text("owned_resource".into())),
                    ("state_class", CanonicalValue::Text("replicated".into())),
                    ("required", CanonicalValue::Bool(true)),
                    ("primitive", CanonicalValue::Text("RText".into())),
                    ("text_policy", CanonicalValue::Text("rich".into())),
                    (
                        "allowed_marks",
                        CanonicalValue::Array(vec![CanonicalValue::Text("core.bold".into())]),
                    ),
                    (
                        "allowed_inlines",
                        CanonicalValue::Array(vec![CanonicalValue::Text("core.mention".into())]),
                    ),
                ]),
            )]),
        );
        let restricted_def = collab_snapshot::kernel::ComponentDefinition::from_manifest(
            restricted_manifest.clone(),
        )
        .unwrap();
        let restricted_pin = collab_types::PinnedDefinitionKey {
            type_id: "com.example.restricted-text".into(),
            schema_version: 1,
            definition_hash: restricted_def.hash(),
        };
        rt.transact(
            TransactionMetadata::default(),
            &[Command::AppendRegistryDefinitions {
                definitions: vec![restricted_manifest],
            }],
        )
        .unwrap();

        let created = rt
            .transact(
                TransactionMetadata::default(),
                &[Command::CreateComponent {
                    definition: restricted_pin,
                    initial_fields: BTreeMap::new(),
                    references: BTreeMap::new(),
                }],
            )
            .unwrap();
        let CreatedIdentity::Component(comp_id) = created.created[0] else {
            panic!("expected Component");
        };
        let CreatedIdentity::Text(caption_tid) = created.created[1] else {
            panic!("expected Text");
        };
        rt.transact(
            TransactionMetadata::default(),
            &[Command::InsertText {
                text_id: caption_tid,
                scalar_index: 0,
                text: "hello".into(),
            }],
        )
        .unwrap();

        let mark_err = rt
            .transact(
                TransactionMetadata::default(),
                &[Command::SetMark {
                    text_id: caption_tid,
                    start_scalar: 0,
                    end_scalar: 5,
                    key: "core.italic".into(),
                    value: CanonicalValue::Bool(true),
                    boundary_mode: collab_types::MarkBoundaryMode::Expanding,
                }],
            )
            .unwrap_err();
        let expected_mark_msg = format!(
            "reason=text_policy_violation; component={comp_id}; field=caption; mark=core.italic;"
        );
        assert_eq!(mark_err, CollabError::Structural(expected_mark_msg.clone()));
        assert_eq!(rt.last_error_message(), Some(expected_mark_msg.as_str()));

        let inline_err = rt
            .transact(
                TransactionMetadata::default(),
                &[Command::InsertInline {
                    text_id: caption_tid,
                    scalar_index: 2,
                    kind: collab_types::inline_catalog::InlineKind::Date,
                    value: cv_map(vec![("value", CanonicalValue::Text("2026-12-06".into()))]),
                }],
            )
            .unwrap_err();
        let expected_inline_msg = format!(
            "reason=text_policy_violation; component={comp_id}; field=caption; inline=core.date;"
        );
        assert_eq!(
            inline_err,
            CollabError::Structural(expected_inline_msg.clone())
        );
        assert_eq!(rt.last_error_message(), Some(expected_inline_msg.as_str()));

        // Tier-2 text_policy_overrides on official core.paragraph.text
        let policy = collab_types::ScopePolicyV1 {
            scope_root: None,
            protected_definitions: Vec::new(),
            text_policy_overrides: vec![collab_types::TextPolicyOverride {
                definition: collab_types::DefinitionKey {
                    type_id: "core.paragraph".into(),
                    schema_version: 1,
                },
                field: "text".into(),
                allowed_marks: Some(BTreeSet::from(["core.bold".into()])),
                allowed_inlines: Some(BTreeSet::from(["core.mention".into()])),
            }],
        };
        rt.transact(
            TransactionMetadata::default(),
            &[Command::SetScopePolicy(policy)],
        )
        .unwrap();
        let para_def = rt
            .component_registry()
            .definition(&collab_types::DefinitionKey {
                type_id: "core.paragraph".into(),
                schema_version: 1,
            })
            .unwrap();
        let para_pin = collab_types::PinnedDefinitionKey {
            type_id: "core.paragraph".into(),
            schema_version: 1,
            definition_hash: para_def.hash(),
        };
        let para_created = rt
            .transact(
                TransactionMetadata::default(),
                &[Command::CreateComponent {
                    definition: para_pin,
                    initial_fields: BTreeMap::new(),
                    references: BTreeMap::new(),
                }],
            )
            .unwrap();
        let CreatedIdentity::Component(para_id) = para_created.created[0] else {
            panic!("expected paragraph Component");
        };
        let CreatedIdentity::Text(para_tid) = para_created.created[1] else {
            panic!("expected paragraph Text");
        };
        rt.transact(
            TransactionMetadata::default(),
            &[Command::InsertText {
                text_id: para_tid,
                scalar_index: 0,
                text: "world".into(),
            }],
        )
        .unwrap();

        let ov_mark_err = rt
            .transact(
                TransactionMetadata::default(),
                &[Command::SetMark {
                    text_id: para_tid,
                    start_scalar: 0,
                    end_scalar: 5,
                    key: "core.highlight".into(),
                    value: CanonicalValue::Bool(true),
                    boundary_mode: collab_types::MarkBoundaryMode::Expanding,
                }],
            )
            .unwrap_err();
        let expected_ov_mark = format!(
            "reason=text_policy_override_violation; component={para_id}; field=text; mark=core.highlight;"
        );
        assert_eq!(
            ov_mark_err,
            CollabError::Structural(expected_ov_mark.clone())
        );
        assert_eq!(rt.last_error_message(), Some(expected_ov_mark.as_str()));

        let ov_inline_err = rt
            .transact(
                TransactionMetadata::default(),
                &[Command::InsertInline {
                    text_id: para_tid,
                    scalar_index: 1,
                    kind: collab_types::inline_catalog::InlineKind::Date,
                    value: cv_map(vec![("value", CanonicalValue::Text("2026-12-06".into()))]),
                }],
            )
            .unwrap_err();
        let expected_ov_inline = format!(
            "reason=text_policy_override_violation; component={para_id}; field=text; inline=core.date;"
        );
        assert_eq!(
            ov_inline_err,
            CollabError::Structural(expected_ov_inline.clone())
        );
        assert_eq!(rt.last_error_message(), Some(expected_ov_inline.as_str()));

        // --- Item 15(d): 1.5 MiB InsertText host step via execute_host_command + commit_transaction_chunked ---
        let big_text = "a".repeat(1_572_864); // 1.5 MiB
        let big_step_cbor = collab_history::encode_host_step(&Command::InsertText {
            text_id: para_tid,
            scalar_index: 5,
            text: big_text.clone(),
        })
        .unwrap();
        assert!(
            big_step_cbor.len() > collab_types::MAX_CHANGE_BYTES_V1,
            "1.5 MiB step must exceed single-change 1 MiB cap"
        );
        // Strict `decode_host_step` stays at 1 MiB, while `decode_bulk_host_step` accepts <= 16 MiB
        // and still rejects host transactions as Structural.
        assert!(matches!(
            collab_history::decode_host_step(&big_step_cbor),
            Err(CollabError::LimitExceeded { .. })
        ));
        let tx_cbor = collab_history::encode_host_transaction(&[Command::CreateRootText]).unwrap();
        assert!(matches!(
            collab_history::decode_bulk_host_step(&tx_cbor),
            Err(CollabError::Structural(_))
        ));

        let tx = rt
            .begin_transaction(TransactionMetadata::default())
            .unwrap();
        rt.execute_host_command(tx, &big_step_cbor)
            .expect("execute_host_command must accept 1.5 MiB step");
        // Plain commit still enforces MAX_CHANGE_BYTES_V1 (1 MiB).
        assert!(matches!(
            rt.commit(tx),
            Err(CollabError::LimitExceeded { .. })
        ));
        // Re-run with commit_transaction_chunked -> chunks cleanly!
        let tx_chunked = rt
            .begin_transaction(TransactionMetadata::default())
            .unwrap();
        rt.execute_host_command(tx_chunked, &big_step_cbor)
            .expect("execute_host_command must accept 1.5 MiB step for chunked commit");
        let chunked = rt.commit_transaction_chunked(tx_chunked).unwrap();
        assert!(
            chunked.changes.len() >= 2,
            "1.5 MiB step must partition across >= 2 chunks"
        );
        let visible = rt.text_view(para_tid).unwrap().visible;
        assert_eq!(visible.len(), 5 + big_text.len());
        assert!(visible.starts_with("world"));
    }
}
