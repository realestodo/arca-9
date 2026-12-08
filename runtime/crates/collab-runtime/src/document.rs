//! DocumentRuntime state, constructors, and dependency journal (RM4.2 item 1 split).

use super::*;
use crate::materialize::next_reservation_sequence;
use crate::overlay::{MaterializedState, Stage};

#[derive(Debug)]
pub struct DocumentRuntime {
    pub(crate) document_id: DocumentId,
    pub(crate) scope_id: ScopeId,
    pub(crate) actor_id: collab_types::ActorId,
    pub(crate) next_sequence: u64,
    pub(crate) next_transaction_handle: u64,
    pub(crate) revision: u64,
    pub(crate) projection: ProjectionState,
    pub(crate) config: RuntimeConfig,
    pub(crate) graph: ChangeGraph,
    pub(crate) component_kernel: collab_snapshot::kernel::ComponentKernelMetadata,
    /// The materialized text and comment maps hold `Arc` entries behind an `Arc`
    /// (`SharedMap`), so `current_snapshot` shares them with the per-revision snapshot as handle
    /// clones instead of deep-cloning the document, and a write clones only the entry it touches
    /// (RM4.6 P3). Components of every profile live in the kernel store. A change is staged in an
    /// overlay and installed whole: while the maps are uniquely owned (the steady state between
    /// snapshots) an install writes them in place, and a map that a snapshot still shares copies
    /// its outer map once, one pointer per entry.
    pub(crate) texts: SharedMap<TextId, TextEntry>,
    pub(crate) comments: SharedMap<CommentId, CommentEntry>,
    /// Immutable materialized prefix represented only by compacted graph
    /// coverage. Rebuilds clone these shared handles and replay the live tail;
    /// starting from empty maps would erase restored state whose change bodies
    /// are intentionally absent.
    pub(crate) rebuild_base: Option<MaterializedState>,
    pub(crate) open_transactions: BTreeMap<TransactionHandle, OpenTransaction>,
    pub(crate) queued_remote_changes: Vec<ChangeRecord>,
    pub(crate) snapshot_cache: std::sync::OnceLock<Snapshot>,
    /// Journaled dependency-edge maintenance for the snapshot-v2 wrapper. The
    /// accept hooks only push the accepted `ChangeId` (the cheapest possible
    /// per-commit bookkeeping); the cold snapshot folds pending identities
    /// into the shared dependency-edge map once per revision and shares it
    /// with the snapshot by `Arc`. Stale keys stranded by internal graph
    /// quarantines fail the exact identity-coverage check and force the
    /// rebuilding constructor. The actor-clock index has no incremental map:
    /// it is rebuilt from the graph on each cold snapshot, which is exact by
    /// construction.
    pub(crate) dependency_journal: JournalCell,
    /// The budgets of ADR-0022 decision 8.5 that this runtime answers to: the contract's, unless a
    /// test build lowered them when the runtime was built (`budget.rs`).
    pub(crate) budgets: collab_snapshot::kernel::Budgets,
    /// The running upper bound of the values and bytes of the snapshot (`budget.rs`). Derived,
    /// never canonical, and never part of a hash.
    pub(crate) budget_upper: crate::budget::BudgetCell,
    /// The undo and redo stacks of this session (`undo_stack.rs`). Not part of the document state.
    pub(crate) undo_stack: crate::undo_stack::UndoStack,
    /// Local seal metadata (`ADR-0026`). Derived/session state: never part of canonical snapshot bytes.
    pub(crate) seal: Option<collab_types::DocumentSeal>,
    /// Session-scoped authoring privileges evaluated for Tier 3 protected operations (ADR-0027 /
    /// SPEC-013). Derived/session state: never part of canonical snapshot bytes.
    pub(crate) authoring_privileges: collab_types::AuthoringPrivileges,
    /// Session-scoped default `ChangeMetadata.principal_id` stamped onto locally authored changes
    /// whenever [`TransactionMetadata::principal_id`] is `None` (`SPEC-013`, `ADR-0029` §5.2).
    /// Derived/session state: never part of canonical snapshot bytes.
    pub(crate) default_principal_id: Option<String>,
    /// Session-scoped default `ChangeMetadata.origin` stamped onto locally authored changes
    /// whenever `TransactionMetadata::origin` is `"local"`. Derived/session state only.
    pub(crate) default_origin: Option<String>,
    /// Session-scoped default `acting_for` principal stamped into `ChangeMetadata.extension`
    /// under `"arcanine.acting_for"`. Derived/session state only.
    pub(crate) default_acting_for: Option<String>,
    /// Structured sanitized detail of the most recent local authoring/kernel refusal (`ADR-0029`
    /// Item 10). Derived/session state: never part of canonical snapshot bytes.
    pub(crate) last_error_detail: Option<collab_types::StructuredRefusalDetail>,
}

impl Clone for DocumentRuntime {
    fn clone(&self) -> Self {
        #[cfg(test)]
        crate::counters::count_runtime_clone();
        Self {
            document_id: self.document_id,
            scope_id: self.scope_id,
            actor_id: self.actor_id,
            next_sequence: self.next_sequence,
            next_transaction_handle: self.next_transaction_handle,
            revision: self.revision,
            projection: self.projection.clone(),
            config: self.config,
            graph: self.graph.clone(),
            component_kernel: self.component_kernel.clone(),
            texts: self.texts.clone(),
            comments: self.comments.clone(),
            rebuild_base: self.rebuild_base.clone(),
            open_transactions: self.open_transactions.clone(),
            queued_remote_changes: self.queued_remote_changes.clone(),
            snapshot_cache: self.snapshot_cache.clone(),
            dependency_journal: self.dependency_journal.clone(),
            budgets: self.budgets,
            budget_upper: self.budget_upper.clone(),
            undo_stack: self.undo_stack.clone(),
            seal: self.seal.clone(),
            authoring_privileges: self.authoring_privileges,
            default_principal_id: self.default_principal_id.clone(),
            default_origin: self.default_origin.clone(),
            default_acting_for: self.default_acting_for.clone(),
            last_error_detail: self.last_error_detail.clone(),
        }
    }
}

/// Pending accepted identities plus the folded dependency-edge map they
/// maintain. Derived state: rebuilt from the graph whenever the coverage
/// check fails, so losing it can never change canonical bytes.
#[derive(Debug, Clone)]
pub(crate) struct DependencyJournal {
    pub(crate) pending: Vec<ChangeId>,
    pub(crate) edges: std::sync::Arc<BTreeMap<ChangeId, BTreeSet<ChangeId>>>,
}

/// Interior-mutable holder for [`DependencyJournal`] so the fold can run
/// inside `current_snapshot(&self)`. Mutable-path writers use the lock-free
/// `get_mut` accessors; `Clone` snapshots the journal state so cloned
/// runtimes maintain their own edges independently.
#[derive(Debug)]
pub(crate) struct JournalCell(std::sync::Mutex<DependencyJournal>);

impl Clone for JournalCell {
    fn clone(&self) -> Self {
        Self(std::sync::Mutex::new(self.lock().clone()))
    }
}

impl JournalCell {
    pub(crate) fn new() -> Self {
        Self(std::sync::Mutex::new(DependencyJournal {
            pending: Vec::new(),
            edges: std::sync::Arc::new(BTreeMap::new()),
        }))
    }

    pub(crate) fn lock(&self) -> std::sync::MutexGuard<'_, DependencyJournal> {
        self.0
            .lock()
            .expect("dependency journal lock is never poisoned")
    }

    /// Records one accepted change for a later fold. `&mut self` paths use
    /// the lock-free accessor, so this costs one vector push.
    pub(crate) fn record(&mut self, change_id: ChangeId) {
        self.0
            .get_mut()
            .expect("dependency journal lock is never poisoned")
            .pending
            .push(change_id);
    }

    /// Replaces the folded state with exactly `edges` and clears the pending
    /// journal. Used by bulk restore/rebuild paths.
    pub(crate) fn replace(&mut self, edges: BTreeMap<ChangeId, BTreeSet<ChangeId>>) {
        let journal = self
            .0
            .get_mut()
            .expect("dependency journal lock is never poisoned");
        journal.pending.clear();
        journal.edges = std::sync::Arc::new(edges);
    }

    /// Folds pending identities into the edge map (skipping identities whose
    /// record was quarantined away) and returns a shared handle when the map
    /// covers exactly the graph's actor-clock identities; a mismatch means
    /// stale or missing keys and the caller must fall back to the rebuilding
    /// constructor.
    pub(crate) fn fold_and_share(
        &self,
        graph: &ChangeGraph,
    ) -> Option<std::sync::Arc<BTreeMap<ChangeId, BTreeSet<ChangeId>>>> {
        let mut journal = self.lock();
        if !journal.pending.is_empty() {
            let pending = std::mem::take(&mut journal.pending);
            let edges = std::sync::Arc::make_mut(&mut journal.edges);
            for change_id in pending {
                if let Some(record) = graph.record(&change_id) {
                    edges.insert(
                        change_id,
                        record.body().dependencies().iter().copied().collect(),
                    );
                }
            }
        }
        let exact_coverage = journal.edges.len() == graph.actor_clock_entries().count()
            && graph
                .actor_clock_entries()
                .all(|(_, change_id)| journal.edges.contains_key(&change_id));
        exact_coverage.then(|| std::sync::Arc::clone(&journal.edges))
    }
}

#[derive(Debug, Clone)]
pub(crate) struct OpenTransaction {
    pub(crate) metadata: TransactionMetadata,
    pub(crate) actor_id: collab_types::ActorId,
    pub(crate) actor_sequence: u64,
    pub(crate) dependencies: Vec<ChangeId>,
    pub(crate) transaction_id: TransactionId,
    pub(crate) base_revision: u64,
    pub(crate) operations: Vec<Operation>,
    pub(crate) patches: Vec<Patch>,
    /// The staged overlay of the transaction over the texts and the comments (RM4.6 P3): it starts
    /// empty and accumulates only the entries the transaction touches, so an open transaction never
    /// clones the document and holds no handle on the base maps, which stay visible and unchanged to
    /// reads outside the transaction. The commit installs it.
    pub(crate) stage: Stage,
    /// The staged layers of the transaction over the kernel stores, mounted on the kernel for the
    /// duration of one step. Like the stage, the commit installs them.
    pub(crate) layers: collab_snapshot::kernel::KernelLayers,
    /// The components and slots that the placements of the steps so far touched, for the growth bound
    /// of the change at its commit (`budget.rs`).
    pub(crate) placement_touch: crate::budget::PlacementTouch,
    /// The inverses of the steps so far, in step order (`undo_stack.rs`). The commit records them.
    pub(crate) inverses: Vec<crate::undo_stack::Inverse>,
    /// The budget limit against which this transaction's steps and commit stage are judged.
    pub(crate) budget_limit: crate::budget::BudgetLimit,
    pub(crate) preconditions: Vec<collab_types::TransactionPrecondition>,
    pub(crate) poisoned: bool,
}

impl DocumentRuntime {
    pub(crate) fn has_live_open_transaction(&self) -> bool {
        self.open_transactions.values().any(|tx| {
            !tx.poisoned && tx.actor_id == self.actor_id && tx.actor_sequence == self.next_sequence
        })
    }
    /// A new document runtime over the official component registry. The
    /// Block Kernel is the only document model (ADR-0021).
    pub fn new(
        document_id: DocumentId,
        scope_id: ScopeId,
        actor_id: collab_types::ActorId,
    ) -> Self {
        Self::with_component_kernel(
            document_id,
            scope_id,
            actor_id,
            collab_snapshot::kernel::ComponentKernelMetadata::default(),
        )
    }

    /// A new document runtime pinned to an explicit component registry.
    pub fn new_with_component_registry(
        document_id: DocumentId,
        scope_id: ScopeId,
        actor_id: collab_types::ActorId,
        registry: collab_snapshot::kernel::ComponentRegistry,
    ) -> Result<Self> {
        // A new runtime has no history, so provenance in the registry cannot be covered by an actor
        // clock, and its first snapshot would fail rule R-i (RM4.4 run 8, R8b). The class is the one
        // that snapshot admission gives.
        if registry
            .entries()
            .any(|entry| !entry.introduced_by().is_empty())
        {
            return Err(collab_types::CollabError::InvalidSnapshot {
                invariant: collab_types::SnapshotInvariant::OperationIdentity,
            });
        }
        let runtime = Self::with_component_kernel(
            document_id,
            scope_id,
            actor_id,
            collab_snapshot::kernel::ComponentKernelMetadata::new(registry),
        );
        // A pinned registry is admitted as a snapshot of the new runtime is: the one place a runtime
        // is built from an explicit registry runs the full validation (it is not a commit).
        Snapshot::from_parts(
            runtime.document_id,
            runtime.scope_id,
            &runtime.graph,
            runtime.snapshot_materialized_refs(),
            runtime.component_kernel.clone(),
        )
        .validate()?;
        Ok(runtime)
    }

    pub(crate) fn with_component_kernel(
        document_id: DocumentId,
        scope_id: ScopeId,
        actor_id: collab_types::ActorId,
        mut component_kernel: collab_snapshot::kernel::ComponentKernelMetadata,
    ) -> Self {
        // A runtime stages its changes over flat stores (RM4.6 P3).
        component_kernel.flatten_layers();
        let mut runtime = Self {
            document_id,
            scope_id,
            actor_id,
            next_sequence: 1,
            next_transaction_handle: 1,
            revision: 0,
            projection: ProjectionState::default(),
            config: RuntimeConfig::default(),
            graph: ChangeGraph::default(),
            component_kernel,
            texts: SharedMap::default(),
            comments: SharedMap::default(),
            rebuild_base: None,
            open_transactions: BTreeMap::new(),
            queued_remote_changes: Vec::new(),
            snapshot_cache: std::sync::OnceLock::new(),
            dependency_journal: JournalCell::new(),
            budgets: collab_snapshot::kernel::Budgets::current(),
            // No bound is known yet: the first check measures the state exactly, once.
            budget_upper: crate::budget::BudgetCell::unknown(),
            undo_stack: crate::undo_stack::UndoStack::default(),
            seal: None,
            authoring_privileges: collab_types::AuthoringPrivileges::standard(),
            default_principal_id: None,
            default_origin: None,
            default_acting_for: None,
            last_error_detail: None,
        };
        runtime.rebuild_base = Some(runtime.shared_materialized());
        runtime
    }

    pub fn component_registry(&self) -> &collab_snapshot::kernel::ComponentRegistry {
        self.component_kernel.registry()
    }

    /// The canonical document scope-policy state (ADR-0027).
    pub fn scope_policy(&self) -> &collab_types::ScopePolicyState {
        self.component_kernel.scope_policy()
    }

    /// The effective document scope policy (`entries[0]`), if any (ADR-0027).
    pub fn effective_scope_policy(&self) -> Option<&collab_types::ScopePolicyV1> {
        self.component_kernel.effective_scope_policy()
    }

    /// Current session-scoped authoring privileges (ADR-0027 / SPEC-013). Defaults to
    /// [`collab_types::AuthoringPrivileges::standard`] (`structural: false`).
    pub fn authoring_privileges(&self) -> collab_types::AuthoringPrivileges {
        self.authoring_privileges
    }

    /// Sets the session-scoped authoring privileges used by local authoring commands.
    pub fn set_authoring_privileges(&mut self, privileges: collab_types::AuthoringPrivileges) {
        self.authoring_privileges = privileges;
    }

    /// Builder counterpart to [`Self::set_authoring_privileges`].
    pub fn with_authoring_privileges(
        mut self,
        privileges: collab_types::AuthoringPrivileges,
    ) -> Self {
        self.authoring_privileges = privileges;
        self
    }

    /// Returns the default `ChangeMetadata.principal_id` stamped onto locally authored changes
    /// whenever [`TransactionMetadata::principal_id`] is `None` (`SPEC-013`, `ADR-0029` §5.2).
    pub fn principal_id(&self) -> Option<&str> {
        self.default_principal_id.as_deref()
    }

    /// Sets the session-scoped default `ChangeMetadata.principal_id` inherited by local commits,
    /// chunked commits, undo, redo, and undo-to-mark whenever `TransactionMetadata::principal_id`
    /// is `None`. Passing `None` or an empty string clears the default principal.
    pub fn set_principal_id(&mut self, principal_id: Option<String>) {
        self.default_principal_id = principal_id.filter(|s| !s.is_empty());
    }

    /// Builder counterpart to [`Self::set_principal_id`].
    pub fn with_principal_id(mut self, principal_id: Option<String>) -> Self {
        self.set_principal_id(principal_id);
        self
    }

    /// Returns the session-scoped default `ChangeMetadata.origin` (e.g. `"service-writer"`).
    pub fn origin(&self) -> Option<&str> {
        self.default_origin.as_deref()
    }

    /// Sets the session-scoped default `ChangeMetadata.origin` stamped onto locally authored
    /// changes when `TransactionMetadata::origin` is `"local"`. Passing `None` or empty clears it.
    pub fn set_origin(&mut self, origin: Option<String>) {
        self.default_origin = origin.filter(|s| !s.is_empty());
    }

    /// Builder counterpart to [`Self::set_origin`].
    pub fn with_origin(mut self, origin: Option<String>) -> Self {
        self.set_origin(origin);
        self
    }

    /// Returns the session-scoped default `acting_for` principal stamped into
    /// `ChangeMetadata.extension["arcanine.acting_for"]`.
    pub fn acting_for(&self) -> Option<&str> {
        self.default_acting_for.as_deref()
    }

    /// Sets the session-scoped default `acting_for` principal. Passing `None` or empty clears it.
    pub fn set_acting_for(&mut self, acting_for: Option<String>) {
        self.default_acting_for = acting_for.filter(|s| !s.is_empty());
    }

    /// Builder counterpart to [`Self::set_acting_for`].
    pub fn with_acting_for(mut self, acting_for: Option<String>) -> Self {
        self.set_acting_for(acting_for);
        self
    }

    /// Reads the attribution triple (`principal_id`, `origin`, `acting_for`) of an accepted change
    /// in this replica's change graph, or `None` if `change_id` is not present.
    pub fn change_attribution(
        &self,
        change_id: collab_types::ChangeId,
    ) -> Option<collab_types::ChangeAttribution> {
        self.graph
            .accepted()
            .get(&change_id)
            .map(|record| collab_types::ChangeAttribution::from_metadata(record.body().metadata()))
    }

    pub(crate) fn resolve_change_metadata(
        &self,
        mut metadata: TransactionMetadata,
    ) -> ChangeMetadata {
        if metadata.principal_id.is_none() {
            metadata.principal_id = self.default_principal_id.clone();
        }
        if metadata.origin == "local" {
            if let Some(ref origin) = self.default_origin {
                metadata.origin = origin.clone();
            }
        }
        crate::materialize::change_metadata_from_transaction_with_acting_for(
            metadata,
            self.default_acting_for.clone(),
        )
    }

    /// Returns the structured sanitized refusal detail recorded by the most recent failed local
    /// command, transaction, or undo-to-mark call (`ADR-0029` Item 10). Cleared on the next
    /// successful local mutation.
    pub fn last_error_detail(&self) -> Option<&collab_types::StructuredRefusalDetail> {
        self.last_error_detail.as_ref()
    }

    /// Returns the sanitized `key=value;` diagnostic message of [`Self::last_error_detail`], if
    /// any (`ADR-0029` Item 10). Never contains document text content or user field values.
    pub fn last_error_message(&self) -> Option<&str> {
        self.last_error_detail
            .as_ref()
            .map(|detail| detail.message.as_str())
    }

    /// Returns the 1-based structured primary value (`1..=6` for [`PlacementConflictReason`],
    /// where `6 = DuplicateSiblingKey`; `0` otherwise) of [`Self::last_error_detail`].
    pub fn last_error_primary_value(&self) -> u32 {
        self.last_error_detail
            .as_ref()
            .map_or(0, |detail| detail.primary_value)
    }

    /// Clears [`Self::last_error_detail`].
    pub fn clear_last_error(&mut self) {
        self.last_error_detail = None;
    }

    pub(crate) fn record_error_detail(&mut self, detail: collab_types::StructuredRefusalDetail) {
        self.last_error_detail = Some(detail);
    }

    pub(crate) fn ensure_error_detail(&mut self, error: &CollabError) {
        if self.last_error_detail.is_none() {
            self.last_error_detail = Some(
                collab_types::StructuredRefusalDetail::from_collab_error(error),
            );
        }
    }

    pub fn component_state(&self) -> Result<collab_snapshot::kernel::ComponentState> {
        self.current_snapshot().component_state()
    }

    pub(crate) fn new_change_body(&self, init: ChangeBodyInit) -> Result<ChangeBody> {
        ChangeBody::new(init)
    }

    pub fn with_config(mut self, config: RuntimeConfig) -> Self {
        self.config = config;
        self
    }

    pub fn from_snapshot(
        snapshot: ValidatedSnapshot,
        actor_id: collab_types::ActorId,
    ) -> Result<Self> {
        // The blob that the runtime restores from measures its budgets exactly: the bound starts as
        // the exact numbers, so the first command pays no encode.
        let measure = snapshot.budget_measure();
        let snapshot = snapshot.into_parts();
        let graph = ChangeGraph::from_snapshot_coverage_with_dependencies(
            snapshot.version,
            snapshot.actor_clock,
            snapshot.actor_dependencies,
            snapshot.quarantined.iter().copied(),
        )?;
        let rebuild_base = MaterializedState {
            component_kernel: snapshot.component_kernel.clone(),
            texts: snapshot.texts.into(),
            comments: snapshot.comments.into(),
        };
        let mut runtime = Self {
            document_id: snapshot.document_id,
            scope_id: snapshot.scope_id,
            actor_id,
            next_sequence: 1,
            next_transaction_handle: 1,
            revision: 0,
            projection: ProjectionState::default(),
            config: RuntimeConfig::default(),
            graph,
            component_kernel: snapshot.component_kernel,
            texts: rebuild_base.texts.clone(),
            comments: rebuild_base.comments.clone(),
            rebuild_base: Some(rebuild_base),
            open_transactions: BTreeMap::new(),
            queued_remote_changes: Vec::new(),
            snapshot_cache: std::sync::OnceLock::new(),
            dependency_journal: JournalCell::new(),
            budgets: collab_snapshot::kernel::Budgets::current(),
            budget_upper: match measure {
                Ok(measure) => crate::budget::BudgetCell::exact(crate::budget::BudgetUpper {
                    bytes: measure.bytes as u64,
                    values: measure.values as u64,
                }),
                Err(_) => crate::budget::BudgetCell::unknown(),
            },
            undo_stack: crate::undo_stack::UndoStack::default(),
            seal: None,
            authoring_privileges: collab_types::AuthoringPrivileges::standard(),
            default_principal_id: None,
            default_origin: None,
            default_acting_for: None,
            last_error_detail: None,
        };
        runtime.rebuild_dependency_edges_from_graph();
        runtime.sync_next_sequence();
        runtime.projection = ProjectionState::default();
        Ok(runtime)
    }

    pub fn document_id(&self) -> DocumentId {
        self.document_id
    }

    pub fn scope_id(&self) -> ScopeId {
        self.scope_id
    }

    pub fn actor_id(&self) -> collab_types::ActorId {
        self.actor_id
    }

    pub fn queued_remote_change_count(&self) -> usize {
        self.queued_remote_changes.len()
    }

    pub fn set_actor(&mut self, actor_id: collab_types::ActorId) {
        self.actor_id = actor_id;
        self.open_transactions.clear();
        if !self.queued_remote_changes.is_empty() {
            self.drain_queued_remote_changes_in_order();
        }
        self.next_sequence = next_reservation_sequence(
            self.graph
                .version()
                .actor_max
                .get(&actor_id)
                .copied()
                .unwrap_or(0),
        );
    }

    /// Runs `body` with `actor_id` and `undo_stack` temporarily installed as this runtime's
    /// active authoring session, restoring the previous actor and undo stack afterwards.
    pub fn with_actor_session<T>(
        &mut self,
        actor_id: collab_types::ActorId,
        undo_stack: &mut crate::undo_stack::UndoStack,
        body: impl FnOnce(&mut Self) -> T,
    ) -> T {
        struct SessionGuard<'a> {
            runtime: &'a mut DocumentRuntime,
            undo_stack: &'a mut crate::undo_stack::UndoStack,
            previous_actor: collab_types::ActorId,
        }

        impl Drop for SessionGuard<'_> {
            fn drop(&mut self) {
                std::mem::swap(&mut self.runtime.undo_stack, self.undo_stack);
                self.runtime.set_actor(self.previous_actor);
            }
        }

        let previous_actor = self.actor_id;
        self.set_actor(actor_id);
        std::mem::swap(&mut self.undo_stack, undo_stack);
        let guard = SessionGuard {
            runtime: self,
            undo_stack,
            previous_actor,
        };
        body(guard.runtime)
    }

    /// Runs `body` with `actor_id`, `undo_stack`, and `privileges` temporarily installed as this
    /// runtime's active authoring session, restoring the previous actor, undo stack, and
    /// privileges afterwards (even on unwind).
    pub fn with_actor_session_privileges<T>(
        &mut self,
        actor_id: collab_types::ActorId,
        undo_stack: &mut crate::undo_stack::UndoStack,
        privileges: collab_types::AuthoringPrivileges,
        body: impl FnOnce(&mut Self) -> T,
    ) -> T {
        struct SessionGuard<'a> {
            runtime: &'a mut DocumentRuntime,
            undo_stack: &'a mut crate::undo_stack::UndoStack,
            previous_actor: collab_types::ActorId,
            previous_privileges: collab_types::AuthoringPrivileges,
        }

        impl Drop for SessionGuard<'_> {
            fn drop(&mut self) {
                std::mem::swap(&mut self.runtime.undo_stack, self.undo_stack);
                self.runtime.authoring_privileges = self.previous_privileges;
                self.runtime.set_actor(self.previous_actor);
            }
        }

        let previous_actor = self.actor_id;
        let previous_privileges = self.authoring_privileges;
        self.set_actor(actor_id);
        self.authoring_privileges = privileges;
        std::mem::swap(&mut self.undo_stack, undo_stack);
        let guard = SessionGuard {
            runtime: self,
            undo_stack,
            previous_actor,
            previous_privileges,
        };
        body(guard.runtime)
    }

    /// Runs `body` with `actor_id`, `undo_stack`, `privileges`, `principal_id`, `origin`, and
    /// `acting_for` temporarily installed as this runtime's active authoring session, restoring
    /// every field afterwards (even on unwind).
    #[allow(clippy::too_many_arguments)]
    pub fn with_actor_session_attribution_context<T>(
        &mut self,
        actor_id: collab_types::ActorId,
        undo_stack: &mut crate::undo_stack::UndoStack,
        privileges: collab_types::AuthoringPrivileges,
        principal_id: Option<String>,
        origin: Option<String>,
        acting_for: Option<String>,
        body: impl FnOnce(&mut Self) -> T,
    ) -> T {
        struct SessionGuard<'a> {
            runtime: &'a mut DocumentRuntime,
            undo_stack: &'a mut crate::undo_stack::UndoStack,
            previous_actor: collab_types::ActorId,
            previous_privileges: collab_types::AuthoringPrivileges,
            previous_principal_id: Option<String>,
            previous_origin: Option<String>,
            previous_acting_for: Option<String>,
        }

        impl Drop for SessionGuard<'_> {
            fn drop(&mut self) {
                std::mem::swap(&mut self.runtime.undo_stack, self.undo_stack);
                self.runtime.authoring_privileges = self.previous_privileges;
                self.runtime.default_principal_id = self.previous_principal_id.take();
                self.runtime.default_origin = self.previous_origin.take();
                self.runtime.default_acting_for = self.previous_acting_for.take();
                self.runtime.set_actor(self.previous_actor);
            }
        }

        let previous_actor = self.actor_id;
        let previous_privileges = self.authoring_privileges;
        let previous_principal_id = std::mem::replace(
            &mut self.default_principal_id,
            principal_id.filter(|s| !s.is_empty()),
        );
        let previous_origin =
            std::mem::replace(&mut self.default_origin, origin.filter(|s| !s.is_empty()));
        let previous_acting_for = std::mem::replace(
            &mut self.default_acting_for,
            acting_for.filter(|s| !s.is_empty()),
        );
        self.set_actor(actor_id);
        self.authoring_privileges = privileges;
        std::mem::swap(&mut self.undo_stack, undo_stack);
        let guard = SessionGuard {
            runtime: self,
            undo_stack,
            previous_actor,
            previous_privileges,
            previous_principal_id,
            previous_origin,
            previous_acting_for,
        };
        body(guard.runtime)
    }

    /// Runs `body` with `actor_id`, `undo_stack`, `privileges`, and `principal_id` temporarily
    /// installed as this runtime's active authoring session, restoring all four fields afterwards
    /// (even on unwind).
    pub fn with_actor_session_context<T>(
        &mut self,
        actor_id: collab_types::ActorId,
        undo_stack: &mut crate::undo_stack::UndoStack,
        privileges: collab_types::AuthoringPrivileges,
        principal_id: Option<String>,
        body: impl FnOnce(&mut Self) -> T,
    ) -> T {
        self.with_actor_session_attribution_context(
            actor_id,
            undo_stack,
            privileges,
            principal_id,
            None,
            None,
            body,
        )
    }

    /// Seals this runtime permanently against further mutations, pointing callers at
    /// `(successor_document_id, successor_scope_id)` (`ADR-0026`).
    pub fn seal(
        &mut self,
        successor_document_id: DocumentId,
        successor_scope_id: ScopeId,
    ) -> Result<collab_types::DocumentSeal> {
        if (successor_document_id, successor_scope_id) == (self.document_id, self.scope_id) {
            return Err(CollabError::InvalidRange);
        }
        if self.has_live_open_transaction() {
            return Err(CollabError::StaleTransaction);
        }
        if let Some(existing) = &self.seal {
            if (existing.successor_document_id, existing.successor_scope_id)
                == (successor_document_id, successor_scope_id)
            {
                return Ok(existing.clone());
            }
            return Err(CollabError::DocumentSealed {
                successor_document_id: existing.successor_document_id,
                successor_scope_id: existing.successor_scope_id,
            });
        }
        let sealed_state_hash = self.state_hash()?;
        let sealed_heads = self.graph.version().heads.clone();
        let seal = collab_types::DocumentSeal {
            successor_document_id,
            successor_scope_id,
            sealed_state_hash,
            sealed_heads,
        };
        self.seal = Some(seal.clone());
        Ok(seal)
    }

    pub fn seal_info(&self) -> Option<&collab_types::DocumentSeal> {
        self.seal.as_ref()
    }

    pub fn is_sealed(&self) -> bool {
        self.seal.is_some()
    }

    pub(crate) fn ensure_not_sealed(&self) -> Result<()> {
        if let Some(seal) = &self.seal {
            return Err(CollabError::DocumentSealed {
                successor_document_id: seal.successor_document_id,
                successor_scope_id: seal.successor_scope_id,
            });
        }
        Ok(())
    }
}
