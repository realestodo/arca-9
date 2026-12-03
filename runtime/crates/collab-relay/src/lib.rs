use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use collab_history::ChangeRecord;
use collab_provider::{AppendReceipt, DurableDocumentStore, ProviderError};
use collab_runtime::{BudgetLimit, DocumentRuntime, StagedCommitError, UndoStack};
use collab_snapshot::Snapshot;
use collab_types::{ActorId, ChangeId, CollabError, DocumentId, KernelStateHash, ScopeId};

pub type RelayResult<T> = std::result::Result<T, RelayError>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RelayError {
    InvalidConfig(&'static str),
    InvalidChange(CollabError),
    WrongDocumentScope {
        change_id: ChangeId,
    },
    DuplicateChangeIdCollision(ChangeId),
    SemanticRejected {
        change_id: ChangeId,
        error: CollabError,
    },
    PendingDependencies {
        change_ids: Vec<ChangeId>,
    },
    RecoveryPendingDependencies {
        change_ids: Vec<ChangeId>,
    },
    /// The batch would push the room past a budget of ADR-0022 decision 8.5 (rule B-3). Terminal: the
    /// refusal is relay policy and not a merge rule, and resubmitting the same bytes cannot succeed.
    /// `error` is the `LimitExceeded` of the budget (`LimitKind`, actual, maximum).
    BudgetExceeded {
        error: CollabError,
    },
    /// The batch is refused by a relay policy that the room's configuration enables, and the code
    /// names the policy (`DefinitionKeyConflict`, rule R-e). Terminal.
    PolicyRefused {
        code: &'static str,
        detail: String,
    },
    UnknownThinSession(ActorId),
    CommandRejected(CollabError),
    DocumentSealed {
        seal: Box<collab_provider::ScopeSealRecord>,
    },
    SealNotAllowed {
        detail: String,
    },
    NotSealed,
    Provider(ProviderError),
}

impl From<ProviderError> for RelayError {
    fn from(error: ProviderError) -> Self {
        Self::Provider(error)
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum SealPolicy {
    #[default]
    TriggeredByLimit,
    Anytime,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RelayRoomConfig {
    pub recovery_page_limit: usize,
    // Durable snapshot cadence: after this many durably inserted changes the
    // room captures a snapshot and compare-and-swaps it at its next
    // generation. Zero disables the cadence. The cadence assumes the
    // deployment contract of exactly one live room per (DocumentId, ScopeId):
    // the CAS generation is the failover guard (a stale instance that loses
    // the CAS never resyncs, so it can never overwrite the live owner), and a
    // contract-violating concurrent writer can produce snapshots that hide
    // its interleaved changes from snapshot-based recovery.
    pub snapshot_every_changes: usize,
    // After a persisted cadence snapshot, compact the room runtime's proven
    // history (freeing change bytes and bodies) — the snapshot is the
    // durable SPEC-011 coverage the compaction relies on. Disabling this (or
    // the cadence itself) is the explicit never-prune policy mode.
    pub compact_after_snapshot: bool,
    // Relay policy for operation 131 (ADR-0022 rule B-3 and rule R-e): when set, a batch that
    // appends a definition whose key another entry of the effective registry already holds, so that
    // the room would gain a `DefinitionKeyConflict` diagnostic, is refused with the terminal
    // `PolicyRefused` code `DefinitionKeyConflict`. Off by default: the conflict is a registry
    // diagnostic and both definitions stay admitted.
    pub refuse_conflicting_definitions: bool,
    // Policy governing when explicit `seal_and_seed_successor` is permitted (`ADR-0026`).
    pub seal_policy: SealPolicy,
}

impl Default for RelayRoomConfig {
    fn default() -> Self {
        Self {
            recovery_page_limit: 1024,
            snapshot_every_changes: 1024,
            compact_after_snapshot: true,
            refuse_conflicting_definitions: false,
            seal_policy: SealPolicy::TriggeredByLimit,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubmitChangesResult {
    pub received_ids: Vec<ChangeId>,
    pub durable_ids: Vec<ChangeId>,
    pub existing_ids: Vec<ChangeId>,
    pub fanout_changes: Vec<Vec<u8>>,
    pub patches: Vec<collab_types::Patch>,
    pub receipt: AppendReceipt,
    pub state_hash: KernelStateHash,
    // Some when this submit crossed the snapshot cadence; snapshot-write
    // problems never fail the submit (the changes are already durable) and
    // are reported here instead of being swallowed.
    pub snapshot_write: Option<SnapshotWriteOutcome>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThinSessionOpen {
    pub actor_id: ActorId,
    pub state_hash: KernelStateHash,
    pub registry_keys_cbor: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThinCommandResult {
    pub change_id: Option<ChangeId>,
    pub state_hash: KernelStateHash,
    pub patches_cbor: Vec<u8>,
    pub created_cbor: Vec<u8>,
    pub can_undo: bool,
    pub can_redo: bool,
    pub fanout_changes: Vec<Vec<u8>>,
    pub receipt: Option<AppendReceipt>,
    pub snapshot_write: Option<SnapshotWriteOutcome>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThinReadResult {
    pub state_hash: KernelStateHash,
    pub view_cbor: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SnapshotWriteOutcome {
    // The snapshot was persisted at this generation.
    Persisted { generation: u64 },
    // Another writer holds a newer generation. The room deliberately does
    // NOT adopt it: under the one-live-room-per-scope contract a lost CAS
    // marks this instance as stale, and a stale instance must never win a
    // later CAS with state that may miss the live owner's changes. A
    // legitimate failback owner regains snapshot liveness by re-recovering,
    // which re-adopts the latest generation.
    Lost,
    // The snapshot persisted, but compacting the proven history afterwards
    // failed; the room keeps serving with an uncompacted graph.
    CompactionFailed { generation: u64, error: CollabError },
    // Building the snapshot locally failed before any provider write.
    EncodeFailed(CollabError),
    // Persisting the snapshot failed; recovery falls back to longer tails
    // until a later cadence write succeeds.
    WriteFailed(ProviderError),
    // The snapshot blob failed the admission round trip that recovery applies
    // (Snapshot::decode_canonical), so nothing was persisted and the history is
    // not compacted. Recovery keeps using the previous snapshot and its tail.
    RoundTripRefused(CollabError),
}

#[derive(Debug, Clone)]
pub struct PendingSnapshotWrite {
    pub document_id: DocumentId,
    pub scope_id: ScopeId,
    pub expected_generation: u64,
    pub ingest_cursor: u64,
    pub snapshot: Snapshot,
    pub covered_base: collab_runtime::RebuildBaseHandle,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SnapshotPersistResult {
    Persisted { generation: u64 },
    Lost,
    EncodeFailed(CollabError),
    RoundTripRefused(CollabError),
    WriteFailed(ProviderError),
}

impl PendingSnapshotWrite {
    pub fn persist<P: DurableDocumentStore>(&self, provider: &P) -> SnapshotPersistResult {
        let snapshot_bytes = match self.snapshot.snapshot_blob_bytes() {
            Ok(bytes) => bytes,
            Err(error) => return SnapshotPersistResult::EncodeFailed(error),
        };
        if let Err(error) = Snapshot::decode_canonical(&snapshot_bytes) {
            return SnapshotPersistResult::RoundTripRefused(error);
        }
        let snapshot_blob_hash =
            match collab_snapshot::snapshot_blob_hash_for_bytes(&snapshot_bytes) {
                Ok(hash) => hash,
                Err(error) => return SnapshotPersistResult::EncodeFailed(error),
            };
        let version = self.snapshot.version();
        let next_generation = self.expected_generation + 1;
        let record = collab_provider::SnapshotRecord {
            generation: next_generation,
            actor_max: version.actor_max.clone(),
            heads: version.heads.clone(),
            snapshot_format_version: self.snapshot.format_version(),
            canonical_state_epoch: self.snapshot.canonical_state_epoch(),
            snapshot_bytes,
            snapshot_blob_hash,
            ingest_cursor: self.ingest_cursor,
        };
        match provider.compare_and_swap_snapshot(
            self.document_id,
            self.scope_id,
            self.expected_generation,
            record,
        ) {
            Ok(true) => SnapshotPersistResult::Persisted {
                generation: next_generation,
            },
            Ok(false) => SnapshotPersistResult::Lost,
            Err(error) => SnapshotPersistResult::WriteFailed(error),
        }
    }
}

#[derive(Debug, Clone)]
pub struct DeferredSubmitResult {
    pub received_ids: Vec<ChangeId>,
    pub durable_ids: Vec<ChangeId>,
    pub existing_ids: Vec<ChangeId>,
    pub fanout_changes: Vec<Vec<u8>>,
    pub patches: Vec<collab_types::Patch>,
    pub receipt: AppendReceipt,
    /// Populated (`O(1)` Arc clone) ONLY when `thin_sessions` is non-empty so the caller
    /// computes `state_hash` outside the room lock; `None` when no thin sessions exist.
    pub thin_state_snapshot: Option<Snapshot>,
    pub pending_snapshot: Option<PendingSnapshotWrite>,
}

#[derive(Debug, Clone)]
pub struct DeferredThinCommandResult {
    pub change_id: Option<ChangeId>,
    pub state_snapshot: Snapshot,
    pub patches: Vec<collab_types::Patch>,
    pub created: Vec<collab_types::CreatedIdentity>,
    pub can_undo: bool,
    pub can_redo: bool,
    pub fanout_changes: Vec<Vec<u8>>,
    pub receipt: Option<AppendReceipt>,
    pub pending_snapshot: Option<PendingSnapshotWrite>,
}

impl DeferredThinCommandResult {
    /// Encodes `state_hash`, `patches`, and `created` outside the room lock, returning the
    /// ready-to-deliver `ThinCommandResult` alongside any `PendingSnapshotWrite` to persist
    /// asynchronously.
    pub fn into_command_result(
        self,
    ) -> RelayResult<(ThinCommandResult, Option<PendingSnapshotWrite>)> {
        let state_hash = self
            .state_snapshot
            .state_hash()
            .map_err(RelayError::CommandRejected)?;
        let patches_cbor = collab_types::Patch::encode_list_v1(&self.patches)
            .map_err(RelayError::CommandRejected)?;
        let created_cbor = collab_history::encode_created_identities(&self.created)
            .map_err(RelayError::CommandRejected)?;
        Ok((
            ThinCommandResult {
                change_id: self.change_id,
                state_hash,
                patches_cbor,
                created_cbor,
                can_undo: self.can_undo,
                can_redo: self.can_redo,
                fanout_changes: self.fanout_changes,
                receipt: self.receipt,
                snapshot_write: None,
            },
            self.pending_snapshot,
        ))
    }
}

#[derive(Debug, Clone)]
pub struct SealedReapplyContext {
    sealed_snapshot: Snapshot,
    sealed_runtime: DocumentRuntime,
    seal: collab_provider::ScopeSealRecord,
}

impl SealedReapplyContext {
    pub fn seal(&self) -> &collab_provider::ScopeSealRecord {
        &self.seal
    }

    pub fn plan_changes(&self, changes: &[Vec<u8>]) -> RelayResult<Vec<u8>> {
        let plan = collab_runtime::plan_refused_changes_reapplication(
            &self.sealed_snapshot,
            self.seal.successor_document_id,
            self.seal.successor_scope_id,
            changes,
        )
        .map_err(RelayError::InvalidChange)?;
        collab_history::encode_successor_reapply_plan(&plan).map_err(RelayError::InvalidChange)
    }

    pub fn plan_commands(&self, commands: &[Vec<u8>]) -> RelayResult<Vec<u8>> {
        let plan = collab_runtime::plan_refused_commands_reapplication(
            &self.sealed_runtime,
            self.seal.successor_document_id,
            self.seal.successor_scope_id,
            commands,
        )
        .map_err(RelayError::CommandRejected)?;
        collab_history::encode_successor_reapply_plan(&plan).map_err(RelayError::CommandRejected)
    }
}

#[derive(Debug, Clone)]
pub struct CatchUpRoomAnchor<P> {
    pub document_id: DocumentId,
    pub scope_id: ScopeId,
    pub provider: P,
    pub room_actor_max: BTreeMap<ActorId, u64>,
    pub room_heads: BTreeSet<ChangeId>,
    pub room_cursor: Option<u64>,
    pub room_snapshot: Snapshot,
    pub room_generation: u64,
    pub recovery_page_limit: usize,
    pub force_snapshot: bool,
}

#[derive(Debug, Clone)]
pub struct RelayRoom<P> {
    document_id: DocumentId,
    scope_id: ScopeId,
    relay_actor_id: ActorId,
    provider: P,
    runtime: DocumentRuntime,
    registry_identity: collab_types::ComponentRegistryIdentity,
    recovered_cursor: Option<u64>,
    recovered_from_corrupt_snapshot: bool,
    config: RelayRoomConfig,
    snapshot_generation: u64,
    accepted_since_snapshot: usize,
    snapshot_in_flight: bool,
    thin_sessions: BTreeMap<ActorId, UndoStack>,
    thin_actor_seed: (u64, u64),
    next_thin_actor_counter: u64,
    lineage: collab_provider::ScopeLineage,
    had_budget_refusal: bool,
}

impl<P> RelayRoom<P>
where
    P: DurableDocumentStore,
{
    /// Recovers the room over the official component registry.
    pub fn recover(
        provider: P,
        document_id: DocumentId,
        scope_id: ScopeId,
        relay_actor_id: ActorId,
        config: RelayRoomConfig,
    ) -> RelayResult<Self> {
        Self::recover_pinned(
            provider,
            document_id,
            scope_id,
            relay_actor_id,
            config,
            None,
        )
    }

    /// Recovers the room pinned to an explicit component registry. A stored
    /// snapshot pinned to a different registry is rejected.
    pub fn recover_with_component_registry(
        provider: P,
        document_id: DocumentId,
        scope_id: ScopeId,
        relay_actor_id: ActorId,
        config: RelayRoomConfig,
        registry: collab_snapshot::kernel::ComponentRegistry,
    ) -> RelayResult<Self> {
        Self::recover_pinned(
            provider,
            document_id,
            scope_id,
            relay_actor_id,
            config,
            Some(registry),
        )
    }

    fn recover_pinned(
        provider: P,
        document_id: DocumentId,
        scope_id: ScopeId,
        relay_actor_id: ActorId,
        config: RelayRoomConfig,
        component_registry: Option<collab_snapshot::kernel::ComponentRegistry>,
    ) -> RelayResult<Self> {
        if config.recovery_page_limit == 0 {
            return Err(RelayError::InvalidConfig(
                "recovery_page_limit must be greater than zero",
            ));
        }
        let build_fresh_runtime = || -> RelayResult<DocumentRuntime> {
            match &component_registry {
                Some(registry) => DocumentRuntime::new_with_component_registry(
                    document_id,
                    scope_id,
                    relay_actor_id,
                    registry.clone(),
                )
                .map_err(RelayError::InvalidChange),
                None => Ok(DocumentRuntime::new(document_id, scope_id, relay_actor_id)),
            }
        };
        let (mut runtime, mut cursor, snapshot_generation, recovered_from_corrupt_snapshot) =
            match provider.read_latest_snapshot(document_id, scope_id) {
                Ok(None) => (build_fresh_runtime()?, None, 0, false),
                Ok(Some(record)) => match Snapshot::decode_canonical(&record.snapshot_bytes) {
                    Ok(snapshot) => {
                        let metadata_matches = record.snapshot_format_version
                            == snapshot.format_version()
                            && record.canonical_state_epoch == snapshot.canonical_state_epoch()
                            && record.actor_max == snapshot.version().actor_max
                            && record.heads == snapshot.version().heads
                            && snapshot.document_id() == document_id
                            && snapshot.scope_id() == scope_id;
                        let cursor_ahead_of_empty_snapshot = record.ingest_cursor > 0
                            && snapshot.actor_clock().is_empty()
                            && snapshot.quarantined().is_empty();
                        let provider_cursor_ok =
                            match provider.latest_ingest_cursor(document_id, scope_id) {
                                Ok(Some(latest_cursor)) => record.ingest_cursor <= latest_cursor,
                                Ok(None) => true,
                                Err(other) => return Err(RelayError::Provider(other)),
                            };
                        if !metadata_matches
                            || cursor_ahead_of_empty_snapshot
                            || !provider_cursor_ok
                        {
                            (build_fresh_runtime()?, None, record.generation, true)
                        } else {
                            match DocumentRuntime::from_snapshot(snapshot, relay_actor_id) {
                                Ok(runtime) => {
                                    if let Some(required) = &component_registry {
                                        if runtime.component_registry() != required {
                                            return Err(RelayError::InvalidChange(
                                                collab_types::ComponentKernelError::RegistryMismatch
                                                    .into(),
                                            ));
                                        }
                                    }
                                    (
                                        runtime,
                                        Some(record.ingest_cursor),
                                        record.generation,
                                        false,
                                    )
                                }
                                Err(
                                    error @ CollabError::ComponentKernel(
                                        collab_types::ComponentKernelError::RegistryMismatch,
                                    ),
                                ) => {
                                    return Err(RelayError::InvalidChange(error));
                                }
                                Err(_) => (build_fresh_runtime()?, None, record.generation, true),
                            }
                        }
                    }
                    Err(
                        error @ CollabError::ComponentKernel(
                            collab_types::ComponentKernelError::RegistryMismatch,
                        ),
                    ) => {
                        return Err(RelayError::InvalidChange(error));
                    }
                    Err(_) => (build_fresh_runtime()?, None, record.generation, true),
                },
                Err(
                    ProviderError::SnapshotChecksumMismatch
                    | ProviderError::CorruptStore(_)
                    | ProviderError::Io(_),
                ) => {
                    let gen = provider
                        .latest_snapshot_generation(document_id, scope_id)
                        .ok()
                        .flatten()
                        .unwrap_or(0);
                    (build_fresh_runtime()?, None, gen, true)
                }
                Err(other) => return Err(RelayError::Provider(other)),
            };
        let registry = runtime.component_registry();
        // Every document base is the official set O (rule R-a), so the room identity is
        // the official SHA-256. A required registry must match the runtime's exactly.
        let registry_identity = collab_types::ComponentRegistryIdentity {
            hash: collab_types::ComponentRegistryHash::from_bytes(
                collab_snapshot::kernel::official_registry_sha256(),
            ),
        };
        if let Some(required) = &component_registry {
            if registry != required {
                return Err(RelayError::InvalidChange(
                    collab_types::ComponentKernelError::RegistryMismatch.into(),
                ));
            }
        }
        loop {
            let page = provider.load_after_cursor(
                document_id,
                scope_id,
                cursor,
                config.recovery_page_limit,
            )?;
            if page.records.is_empty() {
                break;
            }
            // One batch (one savepoint of the change graph) per recovery
            // page instead of per change; each stored record is decoded
            // exactly once.
            let mut batch = runtime.begin_silent_record_batch();
            for stored in &page.records {
                let record = ChangeRecord::decode(&stored.canonical_bytes).map_err(|error| {
                    RelayError::SemanticRejected {
                        change_id: stored.change_id,
                        error,
                    }
                })?;
                batch
                    .apply(Arc::new(record))
                    .map_err(|error| RelayError::SemanticRejected {
                        change_id: stored.change_id,
                        error,
                    })?;
            }
            batch.commit();
            cursor = page.next_cursor;
            if page.records.len() < config.recovery_page_limit {
                break;
            }
        }
        let pending = pending_change_ids(&runtime);
        if !pending.is_empty() {
            return Err(RelayError::RecoveryPendingDependencies {
                change_ids: pending,
            });
        }
        let mut runtime = runtime.into_fresh_projection();
        let mut lineage = provider.read_scope_lineage(document_id, scope_id)?;
        if lineage.predecessor.is_none() {
            if let Some(link) = runtime.genesis_predecessor_link() {
                lineage.predecessor = Some(collab_provider::ScopePredecessorRecord {
                    document_id,
                    scope_id,
                    predecessor_document_id: link.predecessor_document_id,
                    predecessor_scope_id: link.predecessor_scope_id,
                    predecessor_state_hash: link.predecessor_state_hash,
                    predecessor_heads: link.predecessor_heads,
                });
            }
        }
        if let Some(seal) = &lineage.seal {
            let runtime_seal = runtime
                .seal(seal.successor_document_id, seal.successor_scope_id)
                .map_err(RelayError::InvalidChange)?;
            if runtime_seal.sealed_state_hash != seal.sealed_state_hash
                || runtime_seal.sealed_heads != seal.sealed_heads
            {
                return Err(RelayError::Provider(ProviderError::CorruptStore(
                    "sealed scope record does not match recovered document state".to_owned(),
                )));
            }
        }
        let thin_actor_seed = {
            use std::collections::hash_map::RandomState;
            use std::hash::BuildHasher;
            let input = (
                document_id,
                scope_id,
                relay_actor_id,
                snapshot_generation,
                cursor,
            );
            let high = RandomState::new().hash_one(input);
            let low = RandomState::new().hash_one(input);
            (high, low)
        };
        Ok(Self {
            document_id,
            scope_id,
            relay_actor_id,
            provider,
            runtime,
            registry_identity,
            recovered_cursor: cursor,
            recovered_from_corrupt_snapshot,
            config,
            snapshot_generation,
            accepted_since_snapshot: 0,
            snapshot_in_flight: false,
            thin_sessions: BTreeMap::new(),
            thin_actor_seed,
            next_thin_actor_counter: 0,
            lineage,
            had_budget_refusal: false,
        })
    }

    pub fn document_id(&self) -> DocumentId {
        self.document_id
    }

    pub fn scope_id(&self) -> ScopeId {
        self.scope_id
    }

    pub fn provider(&self) -> &P {
        &self.provider
    }

    pub fn component_registry_identity(&self) -> collab_types::ComponentRegistryIdentity {
        self.registry_identity
    }

    pub fn runtime(&self) -> &DocumentRuntime {
        &self.runtime
    }

    pub fn recovered_cursor(&self) -> Option<u64> {
        self.recovered_cursor
    }

    pub fn recovered_from_corrupt_snapshot(&self) -> bool {
        self.recovered_from_corrupt_snapshot
    }

    pub fn config(&self) -> RelayRoomConfig {
        self.config
    }

    pub fn state_hash(&self) -> RelayResult<KernelStateHash> {
        self.runtime.state_hash().map_err(RelayError::InvalidChange)
    }

    pub fn capture_catch_up_anchor(
        &self,
        _client_actor_max: &[(ActorId, u64)],
        _client_heads: &[ChangeId],
    ) -> CatchUpRoomAnchor<P>
    where
        P: Clone,
    {
        let room_snapshot = self.runtime.capture_snapshot_unencoded();
        let version = room_snapshot.version();
        CatchUpRoomAnchor {
            document_id: self.document_id,
            scope_id: self.scope_id,
            provider: self.provider.clone(),
            room_actor_max: version.actor_max.clone(),
            room_heads: version.heads.clone(),
            room_cursor: self.recovered_cursor,
            room_snapshot,
            room_generation: self.snapshot_generation,
            recovery_page_limit: self.config.recovery_page_limit,
            force_snapshot: false,
        }
    }

    pub fn submit_changes(&mut self, changes: &[Vec<u8>]) -> RelayResult<SubmitChangesResult> {
        let deferred = self.submit_changes_inner(changes, true)?;
        let state_hash = match &deferred.thin_state_snapshot {
            Some(snapshot) => snapshot.state_hash().map_err(RelayError::InvalidChange)?,
            None => self.state_hash()?,
        };
        let snapshot_write = deferred.pending_snapshot.map(|pending| {
            let persist_result = pending.persist(&self.provider);
            self.complete_snapshot_write(pending, persist_result)
        });
        Ok(SubmitChangesResult {
            received_ids: deferred.received_ids,
            durable_ids: deferred.durable_ids,
            existing_ids: deferred.existing_ids,
            fanout_changes: deferred.fanout_changes,
            patches: deferred.patches,
            receipt: deferred.receipt,
            state_hash,
            snapshot_write,
        })
    }

    pub fn submit_changes_deferred(
        &mut self,
        changes: &[Vec<u8>],
    ) -> RelayResult<DeferredSubmitResult> {
        self.submit_changes_inner(changes, false)
    }

    fn submit_changes_inner(
        &mut self,
        changes: &[Vec<u8>],
        force_patches: bool,
    ) -> RelayResult<DeferredSubmitResult> {
        if let Some(seal) = &self.lineage.seal {
            return Err(RelayError::DocumentSealed {
                seal: Box::new(seal.clone()),
            });
        }
        // The edge decode: every downstream step (runtime apply, provider
        // append, fan-out) consumes the validated records without re-decoding.
        let submitted = decode_submitted_changes(self.document_id, self.scope_id, changes)?;
        let received_ids = submitted.keys().copied().collect::<Vec<_>>();
        // The definition conflicts that the room already has, for the policy of rule R-e below.
        let conflicts_before: BTreeSet<[u8; 32]> = if self.config.refuse_conflicting_definitions {
            self.runtime
                .component_registry()
                .diagnostics()
                .iter()
                .map(|diagnostic| diagnostic.definition_hash)
                .collect()
        } else {
            BTreeSet::new()
        };

        // In-place apply with an RAII rollback journal: any error return
        // below (semantic rejection, unresolved dependencies, provider append
        // failure) drops the batch, which restores the exact pre-submit room
        // state — the same whole-batch atomicity the historical working
        // runtime clone provided, without cloning the runtime.
        let mut hit_limit_exceeded = false;
        let result = (|| -> RelayResult<DeferredSubmitResult> {
            let mut batch = self.runtime.begin_silent_record_batch();
            for record in submitted.values() {
                let change_id = record.id();
                batch.apply(Arc::clone(record)).map_err(|error| {
                    if matches!(error, CollabError::LimitExceeded { .. }) {
                        hit_limit_exceeded = true;
                    }
                    RelayError::SemanticRejected { change_id, error }
                })?;
            }

            // A quarantined change (an actor fork or a descendant of one) can
            // never be accepted: reject it terminally before reporting genuinely
            // missing dependencies, which the client may resubmit after.
            if let Some((change_id, error)) = submitted.iter().find_map(|(change_id, record)| {
                Some((*change_id, batch.quarantine_reason(record)?))
            }) {
                return Err(RelayError::SemanticRejected { change_id, error });
            }
            let unresolved = submitted
                .keys()
                .filter(|change_id| !batch.contains_change(change_id))
                .copied()
                .collect::<Vec<_>>();
            if !unresolved.is_empty() {
                return Err(RelayError::PendingDependencies {
                    change_ids: unresolved,
                });
            }

            // Rule B-3 (ADR-0022 decision 8.5): the room is the durability point, so a batch whose
            // staged state would be past a budget is refused with the terminal `LimitExceeded` before
            // anything is persisted. Dropping the batch returns the room to its state before the
            // submit: the provider, the cursor, and the fan-out are untouched. The refusal is relay
            // policy and not a merge rule: a replica that applies the same changes admits them
            // (rule B-1), so the room never reaches a state whose snapshot admission would refuse.
            if let Err(error) = batch.check_budget(BudgetLimit::Hard) {
                hit_limit_exceeded = true;
                return Err(RelayError::BudgetExceeded { error });
            }
            // Rule R-e as a relay policy: when it is enabled, a batch that gives the room a definition
            // key conflict that it did not have is refused.
            if self.config.refuse_conflicting_definitions {
                let introduced = batch
                    .staged_registry_diagnostics()
                    .into_iter()
                    .any(|diagnostic| !conflicts_before.contains(&diagnostic.definition_hash));
                if introduced {
                    return Err(RelayError::PolicyRefused {
                        code: "DefinitionKeyConflict",
                        detail: "the batch appends a definition whose key another definition holds"
                            .to_owned(),
                    });
                }
            }

            // SPEC-007 persist-before-fanout: the provider append must succeed
            // while the batch is still uncommitted, so an append failure rolls
            // the room back and surfaces the provider error.
            let accepted_records = submitted.into_values().collect::<Vec<_>>();
            let receipt = self.provider.append_validated_batch(
                self.document_id,
                self.scope_id,
                &accepted_records,
            )?;
            let has_thin = !self.thin_sessions.is_empty();
            let patches = if has_thin || force_patches {
                batch
                    .commit_with_patches()
                    .map_err(RelayError::InvalidChange)?
            } else {
                batch.commit();
                Vec::new()
            };
            let thin_state_snapshot = has_thin.then(|| self.runtime.capture_snapshot_unencoded());
            let inserted = receipt
                .inserted_ids
                .iter()
                .copied()
                .collect::<BTreeSet<_>>();
            let fanout_changes = accepted_records
                .iter()
                .filter(|record| inserted.contains(&record.id()))
                .map(|record| record.canonical_bytes().to_vec())
                .collect::<Vec<_>>();
            self.recovered_cursor = Some(receipt.next_cursor);
            self.accepted_since_snapshot = self
                .accepted_since_snapshot
                .saturating_add(receipt.inserted_ids.len());
            let pending_snapshot = self.capture_pending_snapshot_if_due();
            Ok(DeferredSubmitResult {
                received_ids,
                durable_ids: receipt.inserted_ids.clone(),
                existing_ids: receipt.existing_ids.clone(),
                fanout_changes,
                patches,
                receipt,
                thin_state_snapshot,
                pending_snapshot,
            })
        })();
        if hit_limit_exceeded {
            self.had_budget_refusal = true;
        }
        result
    }

    pub fn complete_snapshot_write(
        &mut self,
        pending: PendingSnapshotWrite,
        result: SnapshotPersistResult,
    ) -> SnapshotWriteOutcome {
        self.snapshot_in_flight = false;
        match result {
            SnapshotPersistResult::Persisted { generation } => {
                if generation > self.snapshot_generation {
                    self.snapshot_generation = generation;
                }
                if self.config.compact_after_snapshot {
                    if let Err(error) = self
                        .runtime
                        .compact_history_up_to(&pending.snapshot, pending.covered_base)
                    {
                        return SnapshotWriteOutcome::CompactionFailed { generation, error };
                    }
                }
                SnapshotWriteOutcome::Persisted { generation }
            }
            SnapshotPersistResult::Lost => SnapshotWriteOutcome::Lost,
            SnapshotPersistResult::EncodeFailed(error) => SnapshotWriteOutcome::EncodeFailed(error),
            SnapshotPersistResult::RoundTripRefused(error) => {
                SnapshotWriteOutcome::RoundTripRefused(error)
            }
            SnapshotPersistResult::WriteFailed(error) => SnapshotWriteOutcome::WriteFailed(error),
        }
    }

    pub fn snapshot_generation(&self) -> u64 {
        self.snapshot_generation
    }

    pub fn is_snapshot_in_flight(&self) -> bool {
        self.snapshot_in_flight
    }

    fn allocate_thin_actor_excluding(
        &mut self,
        mut is_excluded: impl FnMut(ActorId) -> bool,
    ) -> ActorId {
        loop {
            let step = self.next_thin_actor_counter;
            self.next_thin_actor_counter = self.next_thin_actor_counter.wrapping_add(1);
            let hi = splitmix64(self.thin_actor_seed.0 ^ step);
            let lo = splitmix64(
                self.thin_actor_seed
                    .1
                    .wrapping_add(step.wrapping_mul(0x9e37_79b9_7f4a_7c15)),
            );
            let mut bytes = [0u8; 16];
            bytes[..8].copy_from_slice(&hi.to_be_bytes());
            bytes[8..].copy_from_slice(&lo.to_be_bytes());
            let candidate = ActorId::from_bytes(bytes);
            if candidate != ActorId::from_bytes([0; 16])
                && candidate != self.relay_actor_id
                && !self
                    .runtime
                    .graph()
                    .version()
                    .actor_max
                    .contains_key(&candidate)
                && !self.thin_sessions.contains_key(&candidate)
                && !is_excluded(candidate)
            {
                return candidate;
            }
        }
    }

    pub fn open_thin_session(&mut self) -> RelayResult<ThinSessionOpen> {
        self.open_thin_session_excluding(|_| false)
    }

    pub fn open_thin_session_excluding(
        &mut self,
        is_excluded: impl FnMut(ActorId) -> bool,
    ) -> RelayResult<ThinSessionOpen> {
        let actor_id = self.allocate_thin_actor_excluding(is_excluded);
        let state_hash = self.state_hash()?;
        let registry_keys_cbor = self
            .runtime
            .component_registry()
            .keys_cbor()
            .map_err(RelayError::InvalidChange)?;
        self.thin_sessions.insert(actor_id, UndoStack::default());
        Ok(ThinSessionOpen {
            actor_id,
            state_hash,
            registry_keys_cbor,
        })
    }

    #[cfg(test)]
    pub(crate) fn open_thin_session_with_actor_for_test(
        &mut self,
        actor_id: ActorId,
    ) -> RelayResult<ThinSessionOpen> {
        let state_hash = self.state_hash()?;
        let registry_keys_cbor = self
            .runtime
            .component_registry()
            .keys_cbor()
            .map_err(RelayError::InvalidChange)?;
        self.thin_sessions.insert(actor_id, UndoStack::default());
        Ok(ThinSessionOpen {
            actor_id,
            state_hash,
            registry_keys_cbor,
        })
    }

    pub fn close_thin_session(&mut self, actor_id: ActorId) -> bool {
        self.thin_sessions.remove(&actor_id).is_some()
    }

    pub fn has_thin_session(&self, actor_id: ActorId) -> bool {
        self.thin_sessions.contains_key(&actor_id)
    }

    pub fn thin_session_count(&self) -> usize {
        self.thin_sessions.len()
    }

    pub fn execute_thin_command(
        &mut self,
        actor_id: ActorId,
        command_cbor: &[u8],
        undoable: bool,
        undo_group: Option<String>,
    ) -> RelayResult<ThinCommandResult> {
        let deferred =
            self.execute_thin_command_deferred(actor_id, command_cbor, undoable, undo_group)?;
        self.resolve_thin_command_sync(deferred)
    }

    pub fn execute_thin_command_deferred(
        &mut self,
        actor_id: ActorId,
        command_cbor: &[u8],
        undoable: bool,
        undo_group: Option<String>,
    ) -> RelayResult<DeferredThinCommandResult> {
        if let Some(seal) = &self.lineage.seal {
            return Err(RelayError::DocumentSealed {
                seal: Box::new(seal.clone()),
            });
        }
        if !self.thin_sessions.contains_key(&actor_id) {
            return Err(RelayError::UnknownThinSession(actor_id));
        }
        let commands = match collab_history::decode_host_command(command_cbor)
            .map_err(RelayError::CommandRejected)?
        {
            collab_history::HostCommand::Step(command) => vec![command],
            collab_history::HostCommand::Transaction(commands) => commands,
        };
        let metadata = collab_types::TransactionMetadata {
            undoable,
            undo_group,
            ..collab_types::TransactionMetadata::default()
        };
        let mut persist_receipt: Option<AppendReceipt> = None;
        let commit = {
            let Self {
                document_id,
                scope_id,
                provider,
                runtime,
                config,
                thin_sessions,
                ..
            } = self;
            let undo_stack = thin_sessions
                .get_mut(&actor_id)
                .ok_or(RelayError::UnknownThinSession(actor_id))?;
            runtime
                .with_actor_session(actor_id, undo_stack, |runtime| {
                    runtime.transact_gated_deferred_hash(
                        metadata,
                        &commands,
                        BudgetLimit::Hard,
                        config.refuse_conflicting_definitions,
                        |record| {
                            let receipt = provider.append_validated_batch(
                                *document_id,
                                *scope_id,
                                std::slice::from_ref(record),
                            )?;
                            persist_receipt = Some(receipt);
                            Ok(())
                        },
                    )
                })
                .map_err(map_staged_commit_error)
        };
        let commit = commit.map_err(|err| self.note_mutation_error(err))?;
        Ok(self.finish_thin_commit_deferred(actor_id, commit, persist_receipt))
    }

    pub fn execute_thin_reapply_plan(
        &mut self,
        actor_id: ActorId,
        plan_cbor: &[u8],
        undoable: bool,
        undo_group: Option<String>,
    ) -> RelayResult<ThinCommandResult> {
        let deferred =
            self.execute_thin_reapply_plan_deferred(actor_id, plan_cbor, undoable, undo_group)?;
        self.resolve_thin_command_sync(deferred)
    }

    pub fn execute_thin_reapply_plan_deferred(
        &mut self,
        actor_id: ActorId,
        plan_cbor: &[u8],
        undoable: bool,
        undo_group: Option<String>,
    ) -> RelayResult<DeferredThinCommandResult> {
        if let Some(seal) = &self.lineage.seal {
            return Err(RelayError::DocumentSealed {
                seal: Box::new(seal.clone()),
            });
        }
        if !self.thin_sessions.contains_key(&actor_id) {
            return Err(RelayError::UnknownThinSession(actor_id));
        }
        let plan = collab_history::decode_successor_reapply_plan(plan_cbor)
            .map_err(RelayError::CommandRejected)?;
        let metadata = collab_types::TransactionMetadata {
            undoable,
            undo_group,
            ..collab_types::TransactionMetadata::default()
        };
        let mut receipt_opt: Option<AppendReceipt> = None;
        let commits = {
            let Self {
                document_id,
                scope_id,
                provider,
                runtime,
                config,
                thin_sessions,
                ..
            } = self;
            let undo_stack = thin_sessions
                .get_mut(&actor_id)
                .ok_or(RelayError::UnknownThinSession(actor_id))?;
            runtime
                .with_actor_session(actor_id, undo_stack, |runtime| {
                    runtime.apply_reapply_plan_gated_deferred_hash(
                        &plan,
                        metadata,
                        BudgetLimit::Hard,
                        config.refuse_conflicting_definitions,
                        |records| {
                            let receipt = provider.append_validated_batch(
                                *document_id,
                                *scope_id,
                                records,
                            )?;
                            receipt_opt = Some(receipt);
                            Ok(())
                        },
                    )
                })
                .map_err(map_staged_commit_error)
        };
        let commits = match commits {
            Ok(commits) => commits,
            Err(err) => {
                return Err(self.note_mutation_error(err));
            }
        };
        if commits.is_empty() {
            return self.noop_thin_command_deferred(actor_id);
        }
        let receipt = receipt_opt.expect("non-empty commits must invoke persist_batch once");
        let mut all_patches = Vec::new();
        let mut all_created = Vec::new();
        let mut all_fanout_changes = Vec::new();
        let mut last_change_id = None;
        for commit in commits {
            if receipt.inserted_ids.contains(&commit.change_id) {
                all_fanout_changes.push(commit.outbound_change);
            }
            last_change_id = Some(commit.change_id);
            all_patches.extend(commit.patches);
            all_created.extend(commit.created);
        }
        let state_snapshot = self.runtime.capture_snapshot_unencoded();
        self.recovered_cursor = Some(receipt.next_cursor);
        self.accepted_since_snapshot = self
            .accepted_since_snapshot
            .saturating_add(receipt.inserted_ids.len());
        let pending_snapshot = self.capture_pending_snapshot_if_due();
        let stack = &self.thin_sessions[&actor_id];
        Ok(DeferredThinCommandResult {
            change_id: last_change_id,
            state_snapshot,
            patches: all_patches,
            created: all_created,
            can_undo: stack.can_undo(),
            can_redo: stack.can_redo(),
            fanout_changes: all_fanout_changes,
            receipt: Some(receipt),
            pending_snapshot,
        })
    }

    pub fn thin_undo(&mut self, actor_id: ActorId) -> RelayResult<ThinCommandResult> {
        let deferred = self.thin_undo_deferred(actor_id)?;
        self.resolve_thin_command_sync(deferred)
    }

    pub fn thin_undo_deferred(
        &mut self,
        actor_id: ActorId,
    ) -> RelayResult<DeferredThinCommandResult> {
        self.thin_replay_deferred(actor_id, true)
    }

    pub fn thin_redo(&mut self, actor_id: ActorId) -> RelayResult<ThinCommandResult> {
        let deferred = self.thin_redo_deferred(actor_id)?;
        self.resolve_thin_command_sync(deferred)
    }

    pub fn thin_redo_deferred(
        &mut self,
        actor_id: ActorId,
    ) -> RelayResult<DeferredThinCommandResult> {
        self.thin_replay_deferred(actor_id, false)
    }

    fn thin_replay_deferred(
        &mut self,
        actor_id: ActorId,
        undo: bool,
    ) -> RelayResult<DeferredThinCommandResult> {
        if let Some(seal) = &self.lineage.seal {
            return Err(RelayError::DocumentSealed {
                seal: Box::new(seal.clone()),
            });
        }
        let mut persist_receipt: Option<AppendReceipt> = None;
        let committed = {
            let Self {
                document_id,
                scope_id,
                provider,
                runtime,
                config,
                thin_sessions,
                ..
            } = self;
            let undo_stack = thin_sessions
                .get_mut(&actor_id)
                .ok_or(RelayError::UnknownThinSession(actor_id))?;
            runtime
                .with_actor_session(actor_id, undo_stack, |runtime| {
                    let mut persist = |record: &Arc<ChangeRecord>| {
                        let receipt = provider.append_validated_batch(
                            *document_id,
                            *scope_id,
                            std::slice::from_ref(record),
                        )?;
                        persist_receipt = Some(receipt);
                        Ok(())
                    };
                    if undo {
                        runtime.undo_gated_deferred_hash(
                            BudgetLimit::Hard,
                            config.refuse_conflicting_definitions,
                            &mut persist,
                        )
                    } else {
                        runtime.redo_gated_deferred_hash(
                            BudgetLimit::Hard,
                            config.refuse_conflicting_definitions,
                            &mut persist,
                        )
                    }
                })
                .map_err(map_staged_commit_error)
        };
        let committed = committed.map_err(|err| self.note_mutation_error(err))?;
        match committed {
            Some(commit) => Ok(self.finish_thin_commit_deferred(actor_id, commit, persist_receipt)),
            None => self.noop_thin_command_deferred(actor_id),
        }
    }

    pub fn thin_close_undo_group(&mut self, actor_id: ActorId) -> RelayResult<ThinCommandResult> {
        let deferred = self.thin_close_undo_group_deferred(actor_id)?;
        self.resolve_thin_command_sync(deferred)
    }

    pub fn thin_close_undo_group_deferred(
        &mut self,
        actor_id: ActorId,
    ) -> RelayResult<DeferredThinCommandResult> {
        if let Some(seal) = &self.lineage.seal {
            return Err(RelayError::DocumentSealed {
                seal: Box::new(seal.clone()),
            });
        }
        let stack = self
            .thin_sessions
            .get_mut(&actor_id)
            .ok_or(RelayError::UnknownThinSession(actor_id))?;
        stack.close_group();
        self.noop_thin_command_deferred(actor_id)
    }

    pub fn lineage(&self) -> &collab_provider::ScopeLineage {
        &self.lineage
    }

    pub fn seal_and_seed_successor(
        &mut self,
        successor_document_id: DocumentId,
        successor_scope_id: ScopeId,
    ) -> RelayResult<collab_provider::ScopeLineage> {
        if (successor_document_id, successor_scope_id) == (self.document_id, self.scope_id) {
            return Err(RelayError::InvalidChange(CollabError::InvalidRange));
        }
        if let Some(existing) = &self.lineage.seal {
            if (existing.successor_document_id, existing.successor_scope_id)
                == (successor_document_id, successor_scope_id)
            {
                return Ok(self.lineage.clone());
            }
            return Err(RelayError::DocumentSealed {
                seal: Box::new(existing.clone()),
            });
        }
        if !self.is_seal_permitted_by_policy()? {
            return Err(RelayError::SealNotAllowed {
                detail: "room has not reached a budget limit or critical threshold".to_owned(),
            });
        }

        let sealed_snapshot = self.runtime.current_snapshot();
        let sealed_state_hash = sealed_snapshot
            .state_hash()
            .map_err(RelayError::InvalidChange)?;
        let sealed_heads = sealed_snapshot.version().heads.clone();
        let sealed_ingest_cursor = self.recovered_cursor.unwrap_or(0);

        let seeded = collab_runtime::seed_successor_from_snapshot(
            &sealed_snapshot,
            successor_document_id,
            successor_scope_id,
            self.relay_actor_id,
        )
        .map_err(RelayError::InvalidChange)?;

        let pred_record = collab_provider::ScopePredecessorRecord {
            document_id: successor_document_id,
            scope_id: successor_scope_id,
            predecessor_document_id: self.document_id,
            predecessor_scope_id: self.scope_id,
            predecessor_state_hash: sealed_state_hash,
            predecessor_heads: sealed_heads.clone(),
        };
        let seal_record = collab_provider::ScopeSealRecord {
            document_id: self.document_id,
            scope_id: self.scope_id,
            sealed_state_hash,
            sealed_heads,
            sealed_ingest_cursor,
            successor_document_id,
            successor_scope_id,
        };

        // Step A: Record predecessor link on successor scope BEFORE sealing predecessor.
        match self.provider.record_scope_predecessor(pred_record) {
            Ok(()) => {}
            Err(
                ProviderError::NonEmptySuccessorScope
                | ProviderError::PredecessorAlreadyRecorded(_),
            ) => {
                return Err(RelayError::PolicyRefused {
                    code: "Rejected",
                    detail: "successor scope is not empty".to_owned(),
                });
            }
            Err(ProviderError::InvalidLineageTarget) => {
                return Err(RelayError::InvalidChange(CollabError::InvalidRange));
            }
            Err(other) => return Err(RelayError::Provider(other)),
        }

        // Step B: Persist seeded changes and generation-1 snapshot on successor scope.
        let seeded_arc_records: Vec<Arc<ChangeRecord>> =
            seeded.seed_changes.into_iter().map(Arc::new).collect();
        let receipt = self.provider.append_validated_batch(
            successor_document_id,
            successor_scope_id,
            &seeded_arc_records,
        )?;
        if self
            .provider
            .latest_snapshot_generation(successor_document_id, successor_scope_id)?
            .is_none()
        {
            let pending_snapshot = PendingSnapshotWrite {
                document_id: successor_document_id,
                scope_id: successor_scope_id,
                expected_generation: 0,
                ingest_cursor: receipt.next_cursor,
                snapshot: seeded.runtime.capture_snapshot_unencoded(),
                covered_base: seeded.runtime.capture_rebuild_base(),
            };
            match pending_snapshot.persist(&self.provider) {
                SnapshotPersistResult::Persisted { .. } | SnapshotPersistResult::Lost => {}
                SnapshotPersistResult::EncodeFailed(error)
                | SnapshotPersistResult::RoundTripRefused(error) => {
                    return Err(RelayError::InvalidChange(error));
                }
                SnapshotPersistResult::WriteFailed(error) => {
                    return Err(RelayError::Provider(error));
                }
            }
        }

        // Step C: Durably seal the predecessor scope.
        match self.provider.seal_scope(seal_record.clone()) {
            Ok(()) => {}
            Err(ProviderError::ScopeAlreadySealed(existing)) => {
                return Err(RelayError::DocumentSealed { seal: existing });
            }
            Err(other) => return Err(RelayError::Provider(other)),
        }

        // Step D: Seal in-memory runtime and update cached lineage.
        self.runtime
            .seal(successor_document_id, successor_scope_id)
            .map_err(RelayError::InvalidChange)?;
        self.lineage.seal = Some(seal_record);
        Ok(self.lineage.clone())
    }

    pub fn capture_sealed_reapply_context(&self) -> RelayResult<SealedReapplyContext> {
        let seal = self
            .lineage
            .seal
            .as_ref()
            .ok_or(RelayError::NotSealed)?
            .clone();
        let sealed_snapshot = self.runtime.current_snapshot();
        Ok(SealedReapplyContext {
            sealed_snapshot,
            sealed_runtime: self.runtime.clone(),
            seal,
        })
    }

    pub fn plan_reapply_changes(&self, changes: &[Vec<u8>]) -> RelayResult<Vec<u8>> {
        self.capture_sealed_reapply_context()?.plan_changes(changes)
    }

    pub fn plan_reapply_commands(&self, commands: &[Vec<u8>]) -> RelayResult<Vec<u8>> {
        self.capture_sealed_reapply_context()?
            .plan_commands(commands)
    }

    fn is_seal_permitted_by_policy(&mut self) -> RelayResult<bool> {
        match self.config.seal_policy {
            SealPolicy::Anytime => Ok(true),
            SealPolicy::TriggeredByLimit => {
                if self.had_budget_refusal {
                    return Ok(true);
                }
                let max_heads = collab_types::MAX_FRONTIER_HEADS_V1.max(1);
                if self
                    .runtime
                    .graph()
                    .version()
                    .heads
                    .len()
                    .saturating_mul(100)
                    >= max_heads.saturating_mul(90)
                {
                    return Ok(true);
                }
                if self.runtime.check_budget(BudgetLimit::Hard).is_err() {
                    return Ok(true);
                }
                let report = self
                    .runtime
                    .checked_budget_report()
                    .map_err(RelayError::InvalidChange)?;
                Ok(report
                    .warnings
                    .iter()
                    .any(|m| m.warning >= Some(collab_runtime::BudgetWarningLevel::Critical90)))
            }
        }
    }

    fn note_mutation_error(&mut self, error: RelayError) -> RelayError {
        if matches!(
            error,
            RelayError::BudgetExceeded { .. }
                | RelayError::SemanticRejected {
                    error: CollabError::LimitExceeded { .. },
                    ..
                }
                | RelayError::CommandRejected(CollabError::LimitExceeded { .. })
        ) {
            self.had_budget_refusal = true;
        }
        error
    }

    pub fn thin_read(&self, actor_id: ActorId, query_cbor: &[u8]) -> RelayResult<ThinReadResult> {
        if !self.thin_sessions.contains_key(&actor_id) {
            return Err(RelayError::UnknownThinSession(actor_id));
        }
        let view_cbor = self
            .runtime
            .read(query_cbor)
            .map_err(RelayError::CommandRejected)?;
        let state_hash = self.state_hash()?;
        Ok(ThinReadResult {
            state_hash,
            view_cbor,
        })
    }

    pub fn thin_registry_keys(&self, actor_id: ActorId) -> RelayResult<ThinReadResult> {
        if !self.thin_sessions.contains_key(&actor_id) {
            return Err(RelayError::UnknownThinSession(actor_id));
        }
        let view_cbor = self
            .runtime
            .component_registry()
            .keys_cbor()
            .map_err(RelayError::CommandRejected)?;
        let state_hash = self.state_hash()?;
        Ok(ThinReadResult {
            state_hash,
            view_cbor,
        })
    }

    fn finish_thin_commit_deferred(
        &mut self,
        actor_id: ActorId,
        commit: collab_runtime::DeferredCommitResult,
        persist_receipt: Option<AppendReceipt>,
    ) -> DeferredThinCommandResult {
        let receipt = persist_receipt.expect("persisted before install");
        let fanout_changes = if receipt.inserted_ids.contains(&commit.change_id) {
            vec![commit.outbound_change]
        } else {
            Vec::new()
        };
        let state_snapshot = self.runtime.capture_snapshot_unencoded();
        self.recovered_cursor = Some(receipt.next_cursor);
        self.accepted_since_snapshot = self
            .accepted_since_snapshot
            .saturating_add(receipt.inserted_ids.len());
        let pending_snapshot = self.capture_pending_snapshot_if_due();
        let stack = &self.thin_sessions[&actor_id];
        DeferredThinCommandResult {
            change_id: Some(commit.change_id),
            state_snapshot,
            patches: commit.patches,
            created: commit.created,
            can_undo: stack.can_undo(),
            can_redo: stack.can_redo(),
            fanout_changes,
            receipt: Some(receipt),
            pending_snapshot,
        }
    }

    fn noop_thin_command_deferred(
        &self,
        actor_id: ActorId,
    ) -> RelayResult<DeferredThinCommandResult> {
        let stack = self
            .thin_sessions
            .get(&actor_id)
            .ok_or(RelayError::UnknownThinSession(actor_id))?;
        Ok(DeferredThinCommandResult {
            change_id: None,
            state_snapshot: self.runtime.capture_snapshot_unencoded(),
            patches: Vec::new(),
            created: Vec::new(),
            can_undo: stack.can_undo(),
            can_redo: stack.can_redo(),
            fanout_changes: Vec::new(),
            receipt: None,
            pending_snapshot: None,
        })
    }

    fn resolve_thin_command_sync(
        &mut self,
        deferred: DeferredThinCommandResult,
    ) -> RelayResult<ThinCommandResult> {
        let (mut result, pending_snapshot) = deferred.into_command_result()?;
        result.snapshot_write = pending_snapshot.map(|pending| {
            let persist_result = pending.persist(&self.provider);
            self.complete_snapshot_write(pending, persist_result)
        });
        Ok(result)
    }

    fn capture_pending_snapshot_if_due(&mut self) -> Option<PendingSnapshotWrite> {
        if self.config.snapshot_every_changes == 0
            || self.snapshot_in_flight
            || self.accepted_since_snapshot < self.config.snapshot_every_changes
        {
            return None;
        }
        self.accepted_since_snapshot = 0;
        self.snapshot_in_flight = true;
        Some(PendingSnapshotWrite {
            document_id: self.document_id,
            scope_id: self.scope_id,
            expected_generation: self.snapshot_generation,
            ingest_cursor: self.recovered_cursor.unwrap_or(0),
            snapshot: self.runtime.capture_snapshot_unencoded(),
            covered_base: self.runtime.capture_rebuild_base(),
        })
    }

    #[cfg(test)]
    fn write_snapshot_record(&mut self) -> SnapshotWriteOutcome {
        let pending = PendingSnapshotWrite {
            document_id: self.document_id,
            scope_id: self.scope_id,
            expected_generation: self.snapshot_generation,
            ingest_cursor: self.recovered_cursor.unwrap_or(0),
            snapshot: self.runtime.capture_snapshot_unencoded(),
            covered_base: self.runtime.capture_rebuild_base(),
        };
        let persist_result = pending.persist(&self.provider);
        self.complete_snapshot_write(pending, persist_result)
    }
}

fn decode_submitted_changes(
    document_id: DocumentId,
    scope_id: ScopeId,
    changes: &[Vec<u8>],
) -> RelayResult<BTreeMap<ChangeId, Arc<ChangeRecord>>> {
    let mut submitted: BTreeMap<ChangeId, Arc<ChangeRecord>> = BTreeMap::new();
    for bytes in changes {
        let record = ChangeRecord::decode(bytes).map_err(RelayError::InvalidChange)?;
        if record.body().document_id() != document_id || record.body().scope_id() != scope_id {
            return Err(RelayError::WrongDocumentScope {
                change_id: record.id(),
            });
        }
        if let Some(existing) = submitted.get(&record.id()) {
            if existing.canonical_bytes() != record.canonical_bytes() {
                return Err(RelayError::DuplicateChangeIdCollision(record.id()));
            }
            continue;
        }
        // One Arc per change, shared by the runtime batch, the provider
        // append, and (as a byte copy only at fan-out assembly) the fan-out.
        submitted.insert(record.id(), Arc::new(record));
    }
    Ok(submitted)
}

fn pending_change_ids(runtime: &DocumentRuntime) -> Vec<ChangeId> {
    runtime.graph().pending().keys().copied().collect()
}

fn splitmix64(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9e37_79b9_7f4a_7c15);
    x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    x ^ (x >> 31)
}

fn map_thin_runtime_error(error: CollabError) -> RelayError {
    match error {
        CollabError::LimitExceeded {
            limit:
                collab_types::LimitKind::LiveComponents
                | collab_types::LimitKind::TombstonedComponents
                | collab_types::LimitKind::ComponentDefinitions
                | collab_types::LimitKind::SnapshotValues
                | collab_types::LimitKind::SnapshotBytes
                | collab_types::LimitKind::FrontierHeads,
            ..
        } => RelayError::BudgetExceeded { error },
        other => RelayError::CommandRejected(other),
    }
}

fn map_staged_commit_error(error: StagedCommitError<ProviderError>) -> RelayError {
    match error {
        StagedCommitError::Runtime(error) => map_thin_runtime_error(error),
        StagedCommitError::ConflictingDefinitions => RelayError::PolicyRefused {
            code: "DefinitionKeyConflict",
            detail: "the command appends a definition whose key another definition holds"
                .to_owned(),
        },
        StagedCommitError::Persist(error) => RelayError::Provider(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use collab_history::{ChangeBody, ChangeBodyInit};
    use collab_provider::{FileSystemProvider, MemoryProvider, PostgresProvider};
    use collab_runtime::DocumentRuntime;
    use collab_types::{
        AtomInterval, Command, Operation, OperationId, TextDeleteAtoms, TextId, TextInsertRun,
        TransactionId, TransactionMetadata,
    };
    use std::time::{SystemTime, UNIX_EPOCH};

    /// The root text that a commit created (ADR-0022 decision 2.3, RT1): a host reads the identity
    /// that the operation 36 derived and never chooses one.
    fn root_text_id(result: &collab_runtime::CommitResult) -> collab_types::TextId {
        match result.created.as_slice() {
            [collab_types::CreatedIdentity::RootText(text_id)] => *text_id,
            other => panic!("a root text creation reports exactly one root text, got {other:?}"),
        }
    }

    fn actor(byte: u8) -> ActorId {
        ActorId::from_bytes([byte; 16])
    }

    fn document(byte: u8) -> DocumentId {
        DocumentId::from_bytes([byte; 16])
    }

    fn unique_document(byte: u8) -> DocumentId {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos() as u64;
        let mut bytes = [byte; 16];
        bytes[8..].copy_from_slice(&nanos.to_be_bytes());
        DocumentId::from_bytes(bytes)
    }

    fn scope(byte: u8) -> ScopeId {
        ScopeId::from_bytes([byte; 16])
    }

    fn room(
        provider: MemoryProvider,
        document_id: DocumentId,
        scope_id: ScopeId,
    ) -> RelayRoom<MemoryProvider> {
        RelayRoom::recover(
            provider,
            document_id,
            scope_id,
            actor(250),
            RelayRoomConfig::default(),
        )
        .unwrap()
    }

    fn filesystem_room(
        provider: FileSystemProvider,
        document_id: DocumentId,
        scope_id: ScopeId,
    ) -> RelayRoom<FileSystemProvider> {
        RelayRoom::recover(
            provider,
            document_id,
            scope_id,
            actor(250),
            RelayRoomConfig::default(),
        )
        .unwrap()
    }

    fn postgres_room(
        provider: PostgresProvider,
        document_id: DocumentId,
        scope_id: ScopeId,
    ) -> RelayRoom<PostgresProvider> {
        RelayRoom::recover(
            provider,
            document_id,
            scope_id,
            actor(250),
            RelayRoomConfig::default(),
        )
        .unwrap()
    }

    fn postgres_provider_from_env() -> Option<PostgresProvider> {
        let database_url = std::env::var("ARCANINE_TEST_DATABASE_URL").ok()?;
        let provider = PostgresProvider::connect(&database_url).unwrap();
        provider.install_schema().unwrap();
        Some(provider)
    }

    fn temp_relay_dir(label: &str) -> std::path::PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!(
            "arcanine-relay-{label}-{}-{nanos}",
            std::process::id()
        ))
    }

    #[derive(Clone)]
    struct FailingAppendProvider {
        inner: MemoryProvider,
        fail_appends: std::sync::Arc<std::sync::atomic::AtomicBool>,
        fail_snapshots: std::sync::Arc<std::sync::atomic::AtomicBool>,
    }

    impl FailingAppendProvider {
        fn new() -> Self {
            Self {
                inner: MemoryProvider::default(),
                fail_appends: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
                fail_snapshots: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
            }
        }
    }

    impl DurableDocumentStore for FailingAppendProvider {
        fn append_batch(
            &self,
            document_id: DocumentId,
            scope_id: ScopeId,
            changes: &[Vec<u8>],
        ) -> collab_provider::ProviderResult<AppendReceipt> {
            if self.fail_appends.load(std::sync::atomic::Ordering::SeqCst) {
                return Err(ProviderError::CorruptStore(
                    "injected append failure".into(),
                ));
            }
            self.inner.append_batch(document_id, scope_id, changes)
        }

        fn append_validated_batch(
            &self,
            document_id: DocumentId,
            scope_id: ScopeId,
            changes: &[Arc<ChangeRecord>],
        ) -> collab_provider::ProviderResult<AppendReceipt> {
            if self.fail_appends.load(std::sync::atomic::Ordering::SeqCst) {
                return Err(ProviderError::CorruptStore(
                    "injected append failure".into(),
                ));
            }
            self.inner
                .append_validated_batch(document_id, scope_id, changes)
        }

        fn load_actor_range(
            &self,
            document_id: DocumentId,
            scope_id: ScopeId,
            actor_id: ActorId,
            start_sequence: u64,
            end_sequence: u64,
        ) -> collab_provider::ProviderResult<collab_provider::ChangePage> {
            self.inner.load_actor_range(
                document_id,
                scope_id,
                actor_id,
                start_sequence,
                end_sequence,
            )
        }

        fn load_by_ids(
            &self,
            document_id: DocumentId,
            scope_id: ScopeId,
            change_ids: &[ChangeId],
        ) -> collab_provider::ProviderResult<Vec<collab_provider::StoredChange>> {
            self.inner.load_by_ids(document_id, scope_id, change_ids)
        }

        fn load_after_cursor(
            &self,
            document_id: DocumentId,
            scope_id: ScopeId,
            cursor: Option<u64>,
            limit: usize,
        ) -> collab_provider::ProviderResult<collab_provider::ChangePage> {
            self.inner
                .load_after_cursor(document_id, scope_id, cursor, limit)
        }

        fn latest_ingest_cursor(
            &self,
            document_id: DocumentId,
            scope_id: ScopeId,
        ) -> collab_provider::ProviderResult<Option<u64>> {
            self.inner.latest_ingest_cursor(document_id, scope_id)
        }

        fn read_latest_snapshot(
            &self,
            document_id: DocumentId,
            scope_id: ScopeId,
        ) -> collab_provider::ProviderResult<Option<collab_provider::SnapshotRecord>> {
            self.inner.read_latest_snapshot(document_id, scope_id)
        }

        fn compare_and_swap_snapshot(
            &self,
            document_id: DocumentId,
            scope_id: ScopeId,
            expected_generation: u64,
            snapshot: collab_provider::SnapshotRecord,
        ) -> collab_provider::ProviderResult<bool> {
            if self
                .fail_snapshots
                .load(std::sync::atomic::Ordering::SeqCst)
            {
                return Err(ProviderError::CorruptStore(
                    "injected snapshot failure".into(),
                ));
            }
            self.inner.compare_and_swap_snapshot(
                document_id,
                scope_id,
                expected_generation,
                snapshot,
            )
        }

        fn list_scopes(
            &self,
            document_id: DocumentId,
        ) -> collab_provider::ProviderResult<Vec<ScopeId>> {
            self.inner.list_scopes(document_id)
        }

        fn read_scope_lineage(
            &self,
            document_id: DocumentId,
            scope_id: ScopeId,
        ) -> collab_provider::ProviderResult<collab_provider::ScopeLineage> {
            self.inner.read_scope_lineage(document_id, scope_id)
        }

        fn record_scope_predecessor(
            &self,
            record: collab_provider::ScopePredecessorRecord,
        ) -> collab_provider::ProviderResult<()> {
            self.inner.record_scope_predecessor(record)
        }

        fn seal_scope(
            &self,
            record: collab_provider::ScopeSealRecord,
        ) -> collab_provider::ProviderResult<()> {
            self.inner.seal_scope(record)
        }

        fn health_check(&self) -> collab_provider::ProviderResult<collab_provider::ProviderHealth> {
            self.inner.health_check()
        }
    }

    #[derive(Clone)]
    struct TailProbeProvider {
        inner: MemoryProvider,
        first_load_cursor: std::sync::Arc<std::sync::Mutex<Option<Option<u64>>>>,
    }

    impl TailProbeProvider {
        fn new(inner: MemoryProvider) -> Self {
            Self {
                inner,
                first_load_cursor: std::sync::Arc::new(std::sync::Mutex::new(None)),
            }
        }
    }

    impl DurableDocumentStore for TailProbeProvider {
        fn append_batch(
            &self,
            document_id: DocumentId,
            scope_id: ScopeId,
            changes: &[Vec<u8>],
        ) -> collab_provider::ProviderResult<AppendReceipt> {
            self.inner.append_batch(document_id, scope_id, changes)
        }

        fn append_validated_batch(
            &self,
            document_id: DocumentId,
            scope_id: ScopeId,
            changes: &[Arc<ChangeRecord>],
        ) -> collab_provider::ProviderResult<AppendReceipt> {
            self.inner
                .append_validated_batch(document_id, scope_id, changes)
        }

        fn load_actor_range(
            &self,
            document_id: DocumentId,
            scope_id: ScopeId,
            actor_id: ActorId,
            start_sequence: u64,
            end_sequence: u64,
        ) -> collab_provider::ProviderResult<collab_provider::ChangePage> {
            self.inner.load_actor_range(
                document_id,
                scope_id,
                actor_id,
                start_sequence,
                end_sequence,
            )
        }

        fn load_by_ids(
            &self,
            document_id: DocumentId,
            scope_id: ScopeId,
            change_ids: &[ChangeId],
        ) -> collab_provider::ProviderResult<Vec<collab_provider::StoredChange>> {
            self.inner.load_by_ids(document_id, scope_id, change_ids)
        }

        fn load_after_cursor(
            &self,
            document_id: DocumentId,
            scope_id: ScopeId,
            cursor: Option<u64>,
            limit: usize,
        ) -> collab_provider::ProviderResult<collab_provider::ChangePage> {
            self.first_load_cursor.lock().unwrap().get_or_insert(cursor);
            self.inner
                .load_after_cursor(document_id, scope_id, cursor, limit)
        }

        fn latest_ingest_cursor(
            &self,
            document_id: DocumentId,
            scope_id: ScopeId,
        ) -> collab_provider::ProviderResult<Option<u64>> {
            self.inner.latest_ingest_cursor(document_id, scope_id)
        }

        fn read_latest_snapshot(
            &self,
            document_id: DocumentId,
            scope_id: ScopeId,
        ) -> collab_provider::ProviderResult<Option<collab_provider::SnapshotRecord>> {
            self.inner.read_latest_snapshot(document_id, scope_id)
        }

        fn compare_and_swap_snapshot(
            &self,
            document_id: DocumentId,
            scope_id: ScopeId,
            expected_generation: u64,
            snapshot: collab_provider::SnapshotRecord,
        ) -> collab_provider::ProviderResult<bool> {
            self.inner.compare_and_swap_snapshot(
                document_id,
                scope_id,
                expected_generation,
                snapshot,
            )
        }

        fn list_scopes(
            &self,
            document_id: DocumentId,
        ) -> collab_provider::ProviderResult<Vec<ScopeId>> {
            self.inner.list_scopes(document_id)
        }

        fn read_scope_lineage(
            &self,
            document_id: DocumentId,
            scope_id: ScopeId,
        ) -> collab_provider::ProviderResult<collab_provider::ScopeLineage> {
            self.inner.read_scope_lineage(document_id, scope_id)
        }

        fn record_scope_predecessor(
            &self,
            record: collab_provider::ScopePredecessorRecord,
        ) -> collab_provider::ProviderResult<()> {
            self.inner.record_scope_predecessor(record)
        }

        fn seal_scope(
            &self,
            record: collab_provider::ScopeSealRecord,
        ) -> collab_provider::ProviderResult<()> {
            self.inner.seal_scope(record)
        }

        fn health_check(&self) -> collab_provider::ProviderResult<collab_provider::ProviderHealth> {
            self.inner.health_check()
        }
    }

    /// The root text that the first change of the author of `author_changes` creates (ADR-0022
    /// decision 2.3, RT1): its identity is derived from the first operation of that change.
    fn author_root_text() -> TextId {
        collab_history::root_text_id_for_create(OperationId::new(actor(200), 1, 0).unwrap())
            .unwrap()
    }

    /// `count` changes of one author: the first creates the root text and inserts into it, and
    /// every later one inserts one more character.
    fn author_changes(
        document_id: DocumentId,
        scope_id: ScopeId,
        count: usize,
    ) -> (DocumentRuntime, Vec<Vec<u8>>) {
        let text_id = author_root_text();
        let mut author = DocumentRuntime::new(document_id, scope_id, actor(200));
        let mut changes = Vec::with_capacity(count);
        for index in 0..count {
            let mut commands = Vec::with_capacity(2);
            if index == 0 {
                commands.push(Command::CreateRootText);
            }
            commands.push(Command::InsertText {
                text_id,
                scalar_index: index,
                text: "x".into(),
            });
            let commit = author
                .transact(TransactionMetadata::default(), &commands)
                .unwrap();
            changes.push(commit.outbound_change);
        }
        (author, changes)
    }

    #[test]
    fn snapshot_cadence_writes_current_records_and_reports_outcomes() {
        let provider = MemoryProvider::default();
        let document_id = document(80);
        let scope_id = scope(81);
        let (author, changes) = author_changes(document_id, scope_id, 5);
        let mut room = RelayRoom::recover(
            provider.clone(),
            document_id,
            scope_id,
            actor(83),
            RelayRoomConfig {
                snapshot_every_changes: 2,
                ..RelayRoomConfig::default()
            },
        )
        .unwrap();

        let mut outcomes = Vec::new();
        for change in &changes {
            let result = room.submit_changes(std::slice::from_ref(change)).unwrap();
            outcomes.push(result.snapshot_write);
        }
        assert_eq!(
            outcomes,
            vec![
                None,
                Some(SnapshotWriteOutcome::Persisted { generation: 1 }),
                None,
                Some(SnapshotWriteOutcome::Persisted { generation: 2 }),
                None,
            ]
        );
        let record = provider
            .read_latest_snapshot(document_id, scope_id)
            .unwrap()
            .expect("cadence must persist a snapshot record");
        assert_eq!(record.generation, 2);
        assert_eq!(
            record.snapshot_format_version,
            collab_snapshot::SNAPSHOT_FORMAT_VERSION
        );
        assert_eq!(
            record.canonical_state_epoch,
            collab_snapshot::CANONICAL_STATE_EPOCH
        );
        assert_eq!(record.ingest_cursor, 4);
        assert_eq!(room.snapshot_generation(), 2);
        assert_eq!(room.state_hash().unwrap(), author.state_hash().unwrap());
    }

    #[test]
    fn recovery_restores_the_snapshot_and_replays_only_the_tail() {
        let base = MemoryProvider::default();
        let document_id = document(84);
        let scope_id = scope(85);
        let text_id = author_root_text();
        let (author, changes) = author_changes(document_id, scope_id, 5);
        {
            let mut room = RelayRoom::recover(
                base.clone(),
                document_id,
                scope_id,
                actor(87),
                RelayRoomConfig {
                    snapshot_every_changes: 4,
                    ..RelayRoomConfig::default()
                },
            )
            .unwrap();
            for change in &changes {
                room.submit_changes(std::slice::from_ref(change)).unwrap();
            }
        }

        // Snapshot at cursor 4, one-change tail: the tail read must start at
        // the record's cursor and the recovered state must equal both the
        // author and a fresh full-replay recovery.
        let probe = TailProbeProvider::new(base.clone());
        let recovered = RelayRoom::recover(
            probe.clone(),
            document_id,
            scope_id,
            actor(88),
            RelayRoomConfig::default(),
        )
        .unwrap();
        assert_eq!(recovered.runtime().projection_cursor().revision().0, 0);
        assert_eq!(*probe.first_load_cursor.lock().unwrap(), Some(Some(4)));
        assert_eq!(recovered.snapshot_generation(), 1);
        assert_eq!(recovered.recovered_cursor(), Some(5));
        assert_eq!(
            recovered.state_hash().unwrap(),
            author.state_hash().unwrap()
        );

        // Full replay (no snapshot) equivalence: replay the same changes into
        // a fresh provider without any snapshot record.
        let fresh = MemoryProvider::default();
        {
            let mut seed_room = RelayRoom::recover(
                fresh.clone(),
                document_id,
                scope_id,
                actor(89),
                RelayRoomConfig {
                    snapshot_every_changes: 0,
                    ..RelayRoomConfig::default()
                },
            )
            .unwrap();
            for change in &changes {
                seed_room
                    .submit_changes(std::slice::from_ref(change))
                    .unwrap();
            }
        }
        let full_replay = RelayRoom::recover(
            fresh,
            document_id,
            scope_id,
            actor(90),
            RelayRoomConfig {
                recovery_page_limit: 1,
                ..RelayRoomConfig::default()
            },
        )
        .unwrap();
        assert_eq!(
            full_replay.state_hash().unwrap(),
            recovered.state_hash().unwrap()
        );
        assert_eq!(full_replay.runtime().projection_cursor().revision().0, 0);
        assert_ne!(
            full_replay.runtime().projection_cursor().instance(),
            recovered.runtime().projection_cursor().instance()
        );
        assert_eq!(
            full_replay.runtime().visible_text(text_id),
            recovered.runtime().visible_text(text_id)
        );
    }

    #[test]
    fn stale_room_loses_the_snapshot_cas_and_never_resyncs() {
        let provider = MemoryProvider::default();
        let document_id = document(91);
        let scope_id = scope(92);
        // Independent single-change chains from two different actors, so
        // each room can accept its own submissions without seeing the
        // other's history.
        let mut author_a = DocumentRuntime::new(document_id, scope_id, actor(200));
        let mut author_b = DocumentRuntime::new(document_id, scope_id, actor(201));
        let live_seed = author_a.seed_root_text("a").unwrap();
        let text_id = root_text_id(&live_seed);
        let live_changes = [
            live_seed.outbound_change,
            author_a
                .transact(
                    TransactionMetadata::default(),
                    &[Command::InsertText {
                        text_id,
                        scalar_index: 1,
                        text: "b".into(),
                    }],
                )
                .unwrap()
                .outbound_change,
        ];
        let stale_seed = author_b.seed_root_text("c").unwrap();
        let stale_text = root_text_id(&stale_seed);
        let stale_changes = [
            stale_seed.outbound_change,
            author_b
                .transact(
                    TransactionMetadata::default(),
                    &[Command::InsertText {
                        text_id: stale_text,
                        scalar_index: 1,
                        text: "d".into(),
                    }],
                )
                .unwrap()
                .outbound_change,
        ];
        let cadence = RelayRoomConfig {
            snapshot_every_changes: 1,
            ..RelayRoomConfig::default()
        };
        // Two rooms recover at generation zero (a contract-violating overlap
        // window); the first to write wins, the second stays stale forever.
        let mut live =
            RelayRoom::recover(provider.clone(), document_id, scope_id, actor(94), cadence)
                .unwrap();
        let mut stale =
            RelayRoom::recover(provider.clone(), document_id, scope_id, actor(95), cadence)
                .unwrap();

        let live_first = live
            .submit_changes(std::slice::from_ref(&live_changes[0]))
            .unwrap();
        assert_eq!(
            live_first.snapshot_write,
            Some(SnapshotWriteOutcome::Persisted { generation: 1 })
        );
        let stale_first = stale
            .submit_changes(std::slice::from_ref(&stale_changes[0]))
            .unwrap();
        assert_eq!(stale_first.snapshot_write, Some(SnapshotWriteOutcome::Lost));
        // The stale instance keeps losing: it never adopts the winner's
        // generation, so it can never overwrite the live owner's snapshots.
        let stale_second = stale
            .submit_changes(std::slice::from_ref(&stale_changes[1]))
            .unwrap();
        assert_eq!(
            stale_second.snapshot_write,
            Some(SnapshotWriteOutcome::Lost)
        );
        let record = provider
            .read_latest_snapshot(document_id, scope_id)
            .unwrap()
            .unwrap();
        assert_eq!(record.generation, 1);
        // The live owner keeps advancing generations.
        let live_second = live
            .submit_changes(std::slice::from_ref(&live_changes[1]))
            .unwrap();
        assert_eq!(
            live_second.snapshot_write,
            Some(SnapshotWriteOutcome::Persisted { generation: 2 })
        );
    }

    #[test]
    fn cadence_persisted_snapshot_compacts_the_room_and_service_continues() {
        let provider = MemoryProvider::default();
        let document_id = document(130);
        let scope_id = scope(131);
        let text_id = author_root_text();
        let (author, changes) = author_changes(document_id, scope_id, 5);
        let mut room = RelayRoom::recover(
            provider.clone(),
            document_id,
            scope_id,
            actor(133),
            RelayRoomConfig {
                snapshot_every_changes: 3,
                ..RelayRoomConfig::default()
            },
        )
        .unwrap();

        for change in changes.iter().take(3) {
            room.submit_changes(std::slice::from_ref(change)).unwrap();
        }
        // The persisted cadence snapshot compacted the proven history.
        assert!(room.runtime().graph().accepted().is_empty());
        assert!(room
            .runtime()
            .graph()
            .contains_change(&ChangeRecord::decode(&changes[2]).unwrap().id()));

        // Service continues across the seam: tail accepted, covered change
        // redelivered as existing.
        let tail = room
            .submit_changes(std::slice::from_ref(&changes[3]))
            .unwrap();
        assert_eq!(tail.durable_ids.len(), 1);
        let redelivered = room
            .submit_changes(std::slice::from_ref(&changes[1]))
            .unwrap();
        assert!(redelivered.durable_ids.is_empty());
        assert_eq!(redelivered.existing_ids.len(), 1);
        room.submit_changes(std::slice::from_ref(&changes[4]))
            .unwrap();
        assert_eq!(room.state_hash().unwrap(), author.state_hash().unwrap());

        // A fresh recovery from the compacted room's provider state
        // converges with the room.
        let recovered = RelayRoom::recover(
            provider,
            document_id,
            scope_id,
            actor(134),
            RelayRoomConfig::default(),
        )
        .unwrap();
        assert_eq!(recovered.state_hash().unwrap(), room.state_hash().unwrap());
        assert_eq!(recovered.runtime().visible_text(text_id), "xxxxx");
    }

    #[test]
    fn compact_after_snapshot_disabled_keeps_live_history() {
        let provider = MemoryProvider::default();
        let document_id = document(135);
        let scope_id = scope(136);
        let (_, changes) = author_changes(document_id, scope_id, 2);
        let mut room = RelayRoom::recover(
            provider,
            document_id,
            scope_id,
            actor(138),
            RelayRoomConfig {
                snapshot_every_changes: 2,
                compact_after_snapshot: false,
                ..RelayRoomConfig::default()
            },
        )
        .unwrap();
        for change in &changes {
            room.submit_changes(std::slice::from_ref(change)).unwrap();
        }
        // never-prune mode: the snapshot persisted but history stays live.
        assert_eq!(room.snapshot_generation(), 1);
        assert_eq!(room.runtime().graph().accepted().len(), 2);
    }

    #[test]
    fn snapshot_recovered_room_accepts_redelivered_covered_changes() {
        let provider = MemoryProvider::default();
        let document_id = document(101);
        let scope_id = scope(102);
        let (author, changes) = author_changes(document_id, scope_id, 3);
        {
            let mut room = RelayRoom::recover(
                provider.clone(),
                document_id,
                scope_id,
                actor(104),
                RelayRoomConfig {
                    snapshot_every_changes: 3,
                    ..RelayRoomConfig::default()
                },
            )
            .unwrap();
            for change in &changes {
                room.submit_changes(std::slice::from_ref(change)).unwrap();
            }
        }

        // The snapshot covers all three changes; the recovered room holds
        // them as compacted coverage, not live accepted records.
        // At-least-once redelivery (a client retrying after a lost ack) must
        // classify them as durable existing changes exactly like a
        // full-replay room.
        let mut recovered = RelayRoom::recover(
            provider.clone(),
            document_id,
            scope_id,
            actor(105),
            RelayRoomConfig::default(),
        )
        .unwrap();
        let redelivered = recovered
            .submit_changes(std::slice::from_ref(&changes[1]))
            .unwrap();
        assert!(redelivered.durable_ids.is_empty());
        assert_eq!(
            redelivered.existing_ids,
            vec![ChangeRecord::decode(&changes[1]).unwrap().id()]
        );
        assert!(redelivered.fanout_changes.is_empty());
        assert_eq!(
            recovered.state_hash().unwrap(),
            author.state_hash().unwrap()
        );
    }

    /// One replicated operation 131 carrying `definitions`. A relay test cannot reach the registry
    /// budget through a local command (rule B-2 refuses past 1,014), so it authors the change.
    fn registry_change(
        document_id: DocumentId,
        scope_id: ScopeId,
        author: ActorId,
        sequence: u64,
        dependencies: Vec<collab_types::ChangeId>,
        definitions: Vec<collab_types::CanonicalValue>,
    ) -> (collab_types::ChangeId, Vec<u8>) {
        let body = ChangeBody::new(ChangeBodyInit {
            document_id,
            scope_id,
            actor_id: author,
            actor_sequence: sequence,
            dependencies,
            transaction_id: TransactionId::from_bytes([sequence as u8; 16]),
            metadata: collab_types::ChangeMetadata::default(),
            operations: vec![Operation::RegistryAppend(collab_types::RegistryAppend {
                definitions,
            })],
        })
        .unwrap();
        (body.change_id().unwrap(), body.canonical_bytes().unwrap())
    }

    /// The official dataset manifest under a new type identifier (a distinct definition hash).
    fn bulk_dataset(type_id: &str) -> collab_types::CanonicalValue {
        let mut manifest = collab_snapshot::kernel::ComponentRegistry::official()
            .definition(&collab_snapshot::kernel::ComponentDefinitionKey {
                type_id: "core.dataset".into(),
                schema_version: 1,
            })
            .unwrap()
            .manifest()
            .unwrap();
        let collab_types::CanonicalValue::Map(entries) = &mut manifest else {
            panic!("official manifests are maps")
        };
        for (key, value) in entries.iter_mut() {
            if key == &collab_types::CanonicalValue::Text("type_id".into()) {
                *value = collab_types::CanonicalValue::Text(type_id.into());
            }
        }
        manifest
    }

    #[test]
    fn room_past_the_definition_budget_keeps_recovering_from_its_previous_snapshot_and_tail() {
        // RM4.4 run 8 (R2), migrated by RM4.6 P4: a cadence snapshot whose registry is past the
        // definition budget fails the admission round trip. Nothing is written, nothing is
        // compacted, and recovery keeps using the previous snapshot and its tail. The terminal relay
        // refusal (rule B-3) now keeps a live room from crossing the budget through a submit, so the
        // over-budget room is a recovered one (recovery admits whatever the provider holds, rule
        // B-1: a room that an older relay carried past the budget) and the round trip is the safety
        // net that this test keeps.
        let provider = MemoryProvider::default();
        let document_id = document(150);
        let scope_id = scope(151);
        let (_author, text_changes) = author_changes(document_id, scope_id, 2);
        let mut room = RelayRoom::recover(
            provider.clone(),
            document_id,
            scope_id,
            actor(153),
            RelayRoomConfig {
                snapshot_every_changes: 2,
                ..RelayRoomConfig::default()
            },
        )
        .unwrap();
        for change in &text_changes {
            room.submit_changes(std::slice::from_ref(change)).unwrap();
        }
        let previous = provider
            .read_latest_snapshot(document_id, scope_id)
            .unwrap()
            .expect("the first cadence snapshot is persisted");
        assert_eq!(previous.generation, 1);

        // The tail of an older relay: changes of at most 100 definitions that bring the registry to
        // 1,025, one past the budget, persisted by the provider.
        let official = collab_snapshot::kernel::ComponentRegistry::official()
            .definitions()
            .count();
        let target = 1025 - official;
        let author = actor(155);
        let mut dependencies: Vec<collab_types::ChangeId> = Vec::new();
        let mut tail = Vec::new();
        for sequence in 1..=(target.div_ceil(100) as u64) {
            let count = (target - (sequence as usize - 1) * 100).min(100);
            let definitions = (0..count)
                .map(|index| bulk_dataset(&format!("example.tail-{sequence:02}-{index:03}")))
                .collect();
            let (id, bytes) = registry_change(
                document_id,
                scope_id,
                author,
                sequence,
                dependencies.clone(),
                definitions,
            );
            dependencies = vec![id];
            tail.push(Arc::new(ChangeRecord::decode(&bytes).unwrap()));
        }
        provider
            .append_validated_batch(document_id, scope_id, &tail)
            .unwrap();

        // Recovery from the previous snapshot and the tail reaches the state past the budget.
        let mut room = RelayRoom::recover(
            provider.clone(),
            document_id,
            scope_id,
            actor(154),
            RelayRoomConfig {
                snapshot_every_changes: 11,
                ..RelayRoomConfig::default()
            },
        )
        .expect("recovery admits the tail (rule B-1)");
        assert_eq!(
            room.runtime().component_registry().definitions().count(),
            1025
        );
        let last_write = room.write_snapshot_record();
        assert!(
            matches!(last_write, SnapshotWriteOutcome::RoundTripRefused(_)),
            "the snapshot past the budget is refused by its round trip, got {last_write:?}"
        );
        // Rule B-3 judges the whole state, so a room that recovery brought past the budget refuses
        // even a change that adds no definition, until its history is pruned (SPEC-011 level 4).
        let before = room_observed(&room);
        assert_budget_refusal(
            room.submit_changes(&[small_change(document_id, scope_id, 157)]),
            collab_types::LimitKind::ComponentDefinitions,
            1025,
            1024,
        );
        assert_eq!(room_observed(&room), before);

        // Nothing was persisted, nothing was compacted, and the live room keeps its history.
        assert_eq!(
            provider
                .read_latest_snapshot(document_id, scope_id)
                .unwrap()
                .unwrap()
                .generation,
            1
        );
        assert!(!room.runtime().graph().accepted().is_empty());

        // Recovery takes the previous snapshot plus the tail and reproduces the live state.
        let recovered = RelayRoom::recover(
            provider.clone(),
            document_id,
            scope_id,
            actor(156),
            RelayRoomConfig::default(),
        )
        .expect("recovery from the previous snapshot and its tail");
        assert_eq!(
            recovered.runtime().state_hash().unwrap(),
            room.runtime().state_hash().unwrap()
        );
        assert_eq!(
            recovered
                .runtime()
                .component_registry()
                .definitions()
                .count(),
            1025
        );
    }

    // ---- RM4.6 P4 (BK7): rule B-3, the terminal refusal of a batch past a budget ----------------

    use collab_snapshot::kernel::{budget_override, Budgets};

    fn dataset_fields() -> Vec<collab_types::DatasetField> {
        vec![collab_types::DatasetField {
            field_id: "score".into(),
            field_type: collab_types::DatasetFieldType::Int,
        }]
    }

    /// The change that a runtime authors for `commands`, as the bytes a client submits.
    fn authored(runtime: &mut DocumentRuntime, commands: &[Command]) -> Vec<u8> {
        runtime
            .transact_deferred_hash(TransactionMetadata::default(), commands)
            .unwrap()
            .outbound_change
    }

    fn create_dataset(runtime: &mut DocumentRuntime) -> (Vec<u8>, collab_types::ComponentId) {
        let create =
            collab_runtime::sugar::create_dataset_command(runtime, &dataset_fields()).unwrap();
        let result = runtime
            .transact_deferred_hash(TransactionMetadata::default(), &[create])
            .unwrap();
        let component = collab_runtime::sugar::created_component(&result.created).unwrap();
        (result.outbound_change, component)
    }

    /// What a refused submit must leave as it was: the room state, the provider cursor, and the
    /// records the provider holds.
    fn room_observed(
        room: &RelayRoom<MemoryProvider>,
    ) -> (collab_types::KernelStateHash, Option<u64>, usize) {
        let stored = room
            .provider()
            .load_after_cursor(room.document_id(), room.scope_id(), None, 1_000_000)
            .unwrap()
            .records
            .len();
        (room.state_hash().unwrap(), room.recovered_cursor(), stored)
    }

    fn assert_budget_refusal(
        result: RelayResult<SubmitChangesResult>,
        kind: collab_types::LimitKind,
        actual: u64,
        maximum: u64,
    ) {
        assert_eq!(
            result.unwrap_err(),
            RelayError::BudgetExceeded {
                error: CollabError::LimitExceeded {
                    limit: kind,
                    actual,
                    maximum
                }
            }
        );
    }

    /// A submit by an author with no component: a root text and an insert, within every budget.
    fn small_change(document_id: DocumentId, scope_id: ScopeId, author: u8) -> Vec<u8> {
        let mut runtime = DocumentRuntime::new(document_id, scope_id, actor(author));
        let created = runtime
            .transact_deferred_hash(TransactionMetadata::default(), &[Command::CreateRootText])
            .unwrap();
        let text_id = root_text_id_of(&created.created);
        authored(
            &mut runtime,
            &[Command::InsertText {
                text_id,
                scalar_index: 0,
                text: "k".into(),
            }],
        );
        created.outbound_change
    }

    fn root_text_id_of(created: &[collab_types::CreatedIdentity]) -> TextId {
        match created {
            [collab_types::CreatedIdentity::RootText(text_id)] => *text_id,
            other => panic!("a root text, got {other:?}"),
        }
    }

    #[test]
    fn a_submit_that_would_cross_a_component_or_definition_budget_is_refused_and_changes_nothing() {
        let document_id = document(160);
        let scope_id = scope(161);
        // The remote author holds the hard budgets, so it authors changes that a smaller room refuses.
        let mut author = DocumentRuntime::new(document_id, scope_id, actor(162));
        let (first, dataset_a) = create_dataset(&mut author);
        let (second, dataset_b) = create_dataset(&mut author);
        let (third, _) = create_dataset(&mut author);
        let tombstone_a = authored(
            &mut author,
            &[Command::TombstoneComponent {
                component_id: dataset_a,
            }],
        );
        let tombstone_b = authored(
            &mut author,
            &[Command::TombstoneComponent {
                component_id: dataset_b,
            }],
        );
        let tail = small_change(document_id, scope_id, 163);

        // Live components: the budget is two.
        {
            let _lowered = budget_override(Budgets {
                live_components: 2,
                ..Budgets::HARD
            });
            let mut room = room(MemoryProvider::default(), document_id, scope_id);
            room.submit_changes(std::slice::from_ref(&first)).unwrap();
            room.submit_changes(std::slice::from_ref(&second)).unwrap();
            let before = room_observed(&room);
            assert_budget_refusal(
                room.submit_changes(std::slice::from_ref(&third)),
                collab_types::LimitKind::LiveComponents,
                3,
                2,
            );
            assert_eq!(
                room_observed(&room),
                before,
                "the room, the cursor, the provider"
            );
            // The same bytes are refused again: the refusal is terminal, not transient.
            assert_budget_refusal(
                room.submit_changes(std::slice::from_ref(&third)),
                collab_types::LimitKind::LiveComponents,
                3,
                2,
            );
            room.submit_changes(std::slice::from_ref(&tail))
                .expect("a following change within the budget is accepted");
        }

        // Tombstoned components: the budget is one. Two datasets and a tombstone of each.
        {
            let _lowered = budget_override(Budgets {
                tombstoned_components: 1,
                ..Budgets::HARD
            });
            let mut room = room(MemoryProvider::default(), document_id, scope_id);
            for change in [&first, &second, &third, &tombstone_a] {
                room.submit_changes(std::slice::from_ref(change)).unwrap();
            }
            let before = room_observed(&room);
            assert_budget_refusal(
                room.submit_changes(std::slice::from_ref(&tombstone_b)),
                collab_types::LimitKind::TombstonedComponents,
                2,
                1,
            );
            assert_eq!(room_observed(&room), before);
            room.submit_changes(std::slice::from_ref(&tail))
                .expect("a following change within the budget is accepted");
        }

        // Definitions: the budget is the official set and two.
        {
            let official = collab_snapshot::kernel::ComponentRegistry::official()
                .definitions()
                .count();
            let _lowered = budget_override(Budgets {
                definitions: official + 2,
                ..Budgets::HARD
            });
            let mut room = room(MemoryProvider::default(), document_id, scope_id);
            let remote = actor(164);
            let (id, two) = registry_change(
                document_id,
                scope_id,
                remote,
                1,
                Vec::new(),
                vec![bulk_dataset("example.one"), bulk_dataset("example.two")],
            );
            room.submit_changes(std::slice::from_ref(&two)).unwrap();
            let (_, one_more) = registry_change(
                document_id,
                scope_id,
                remote,
                2,
                vec![id],
                vec![bulk_dataset("example.three")],
            );
            let before = room_observed(&room);
            assert_budget_refusal(
                room.submit_changes(std::slice::from_ref(&one_more)),
                collab_types::LimitKind::ComponentDefinitions,
                (official + 3) as u64,
                (official + 2) as u64,
            );
            assert_eq!(room_observed(&room), before);
            room.submit_changes(std::slice::from_ref(&tail))
                .expect("a following change within the budget is accepted");
        }
    }

    #[test]
    fn a_submit_that_would_cross_the_value_or_byte_budget_is_refused_by_the_exact_staged_measure() {
        let document_id = document(165);
        let scope_id = scope(166);
        let mut author = DocumentRuntime::new(document_id, scope_id, actor(167));
        let baseline = authored(&mut author, &[Command::CreateRootText]);
        let text_id =
            collab_history::root_text_id_for_create(OperationId::new(actor(167), 1, 0).unwrap())
                .unwrap();
        let small = authored(
            &mut author,
            &[Command::InsertText {
                text_id,
                scalar_index: 0,
                text: "k".into(),
            }],
        );
        let big = {
            let mut other = DocumentRuntime::new(document_id, scope_id, actor(168));
            let commands: Vec<Command> = (0..10).map(|_| Command::CreateRootText).collect();
            authored(&mut other, &commands)
        };
        // The exact numbers of the room after the baseline and the small change.
        let measure = |changes: &[&Vec<u8>]| {
            let mut probe = room(MemoryProvider::default(), document_id, scope_id);
            for change in changes {
                probe.submit_changes(std::slice::from_ref(*change)).unwrap();
            }
            probe.runtime.exact_budget_usage().unwrap()
        };
        let after_small = measure(&[&baseline, &small]);
        for (name, budgets, kind) in [
            (
                "values",
                Budgets {
                    values: after_small.values_upper as usize,
                    ..Budgets::HARD
                },
                collab_types::LimitKind::SnapshotValues,
            ),
            (
                "bytes",
                Budgets {
                    bytes: after_small.bytes_upper as usize,
                    ..Budgets::HARD
                },
                collab_types::LimitKind::SnapshotBytes,
            ),
        ] {
            let _lowered = budget_override(budgets);
            let mut room = room(MemoryProvider::default(), document_id, scope_id);
            room.submit_changes(std::slice::from_ref(&baseline))
                .unwrap();
            let before = room_observed(&room);
            let refused = room
                .submit_changes(std::slice::from_ref(&big))
                .expect_err(&format!("{name}: ten root texts cross the budget"));
            let maximum = match kind {
                collab_types::LimitKind::SnapshotValues => budgets.values,
                _ => budgets.bytes,
            } as u64;
            match refused {
                RelayError::BudgetExceeded {
                    error:
                        CollabError::LimitExceeded {
                            limit,
                            actual: found,
                            maximum: found_maximum,
                        },
                } => {
                    assert_eq!(limit, kind, "{name}");
                    assert_eq!(found_maximum, maximum, "{name}");
                    assert!(
                        found > maximum,
                        "{name}: the exact measure is past the budget"
                    );
                }
                other => panic!("{name}: expected a budget refusal, got {other:?}"),
            }
            assert_eq!(room_observed(&room), before, "{name}: nothing changed");
            // The small change takes the state to the budget exactly, and is accepted.
            room.submit_changes(std::slice::from_ref(&small))
                .unwrap_or_else(|error| panic!("{name}: a change at the budget: {error:?}"));
        }
    }

    #[test]
    fn with_the_budget_refusal_a_room_never_reaches_the_snapshot_round_trip_refusal() {
        // The overflow scenario of RM4.4 run 8 (changes of at most 100 definitions that would bring
        // the registry to 1,025) meets the refusal at the last submit: the room stays within the
        // budget, its cadence snapshots keep being persisted, and the round trip (the safety net)
        // never refuses one.
        let official = collab_snapshot::kernel::ComponentRegistry::official()
            .definitions()
            .count();
        let target = 1025 - official;
        let submits = target.div_ceil(100) as u64;
        let provider = MemoryProvider::default();
        let document_id = document(170);
        let scope_id = scope(171);
        let mut room = RelayRoom::recover(
            provider.clone(),
            document_id,
            scope_id,
            actor(172),
            RelayRoomConfig {
                snapshot_every_changes: 4,
                ..RelayRoomConfig::default()
            },
        )
        .unwrap();
        let author = actor(173);
        let mut dependencies: Vec<collab_types::ChangeId> = Vec::new();
        let mut outcomes = Vec::new();
        for sequence in 1..=submits {
            let count = (target - (sequence as usize - 1) * 100).min(100);
            let definitions = (0..count)
                .map(|index| bulk_dataset(&format!("example.tail-{sequence:02}-{index:03}")))
                .collect();
            let (id, bytes) = registry_change(
                document_id,
                scope_id,
                author,
                sequence,
                dependencies.clone(),
                definitions,
            );
            match room.submit_changes(std::slice::from_ref(&bytes)) {
                Ok(result) => {
                    dependencies = vec![id];
                    outcomes.push(result.snapshot_write);
                }
                Err(error) => {
                    assert_eq!(sequence, submits, "only the last submit crosses");
                    assert_budget_refusal(
                        Err(error),
                        collab_types::LimitKind::ComponentDefinitions,
                        1025,
                        1024,
                    );
                }
            }
        }
        assert_eq!(
            room.runtime().component_registry().definitions().count(),
            official + (submits as usize - 1) * 100
        );
        assert!(
            outcomes
                .iter()
                .flatten()
                .all(|outcome| matches!(outcome, SnapshotWriteOutcome::Persisted { .. })),
            "no cadence snapshot was refused by its round trip: {outcomes:?}"
        );
        assert!(
            outcomes.iter().flatten().count() >= 2,
            "snapshots were written"
        );
        // The room is within the budget, and a later in-budget change is accepted.
        room.submit_changes(&[small_change(document_id, scope_id, 174)])
            .expect("an in-budget change after the refusal");
    }

    #[test]
    fn the_definition_conflict_policy_refuses_a_conflicting_append_only_when_it_is_enabled() {
        let document_id = document(175);
        let scope_id = scope(176);
        let manifest = |builtin: &str, type_id: &str| {
            let mut manifest = collab_snapshot::kernel::ComponentRegistry::official()
                .definition(&collab_snapshot::kernel::ComponentDefinitionKey {
                    type_id: builtin.into(),
                    schema_version: 1,
                })
                .unwrap()
                .manifest()
                .unwrap();
            let collab_types::CanonicalValue::Map(entries) = &mut manifest else {
                panic!("official manifests are maps")
            };
            for (key, value) in entries.iter_mut() {
                if key == &collab_types::CanonicalValue::Text("type_id".into()) {
                    *value = collab_types::CanonicalValue::Text(type_id.into());
                }
            }
            manifest
        };
        let remote = actor(177);
        let (id, first) = registry_change(
            document_id,
            scope_id,
            remote,
            1,
            Vec::new(),
            vec![manifest("core.dataset", "example.shared")],
        );
        // The same key, another definition: a table view retyped as `example.shared@1`.
        let (_, conflicting) = registry_change(
            document_id,
            scope_id,
            remote,
            2,
            vec![id],
            vec![manifest("core.table-view", "example.shared")],
        );
        for (refuse, expected) in [(false, true), (true, false)] {
            let mut room = RelayRoom::recover(
                MemoryProvider::default(),
                document_id,
                scope_id,
                actor(178),
                RelayRoomConfig {
                    refuse_conflicting_definitions: refuse,
                    ..RelayRoomConfig::default()
                },
            )
            .unwrap();
            room.submit_changes(std::slice::from_ref(&first)).unwrap();
            let before = room_observed(&room);
            let result = room.submit_changes(std::slice::from_ref(&conflicting));
            if expected {
                result.expect("the conflict is a diagnostic and both definitions are admitted");
                assert_eq!(room.runtime().component_registry().diagnostics().len(), 2);
            } else {
                assert!(
                    matches!(
                        result,
                        Err(RelayError::PolicyRefused {
                            code: "DefinitionKeyConflict",
                            ..
                        })
                    ),
                    "the policy refuses the conflicting append, got {result:?}"
                );
                assert_eq!(room_observed(&room), before, "the room is untouched");
            }
        }
    }

    #[test]
    fn cadence_write_failure_never_fails_the_submit() {
        let provider = FailingAppendProvider::new();
        let document_id = document(106);
        let scope_id = scope(107);
        let (author, changes) = author_changes(document_id, scope_id, 2);
        let mut room = RelayRoom::recover(
            provider.clone(),
            document_id,
            scope_id,
            actor(109),
            RelayRoomConfig {
                snapshot_every_changes: 1,
                ..RelayRoomConfig::default()
            },
        )
        .unwrap();

        // Appends succeed while the snapshot CAS fails: the submit must
        // still ack durably and report the failure in snapshot_write.
        provider
            .fail_snapshots
            .store(true, std::sync::atomic::Ordering::SeqCst);
        let result = room
            .submit_changes(std::slice::from_ref(&changes[0]))
            .unwrap();
        assert_eq!(result.durable_ids.len(), 1);
        assert!(matches!(
            result.snapshot_write,
            Some(SnapshotWriteOutcome::WriteFailed(_))
        ));

        // Once snapshot writes recover, the next cadence persists.
        provider
            .fail_snapshots
            .store(false, std::sync::atomic::Ordering::SeqCst);
        let result = room
            .submit_changes(std::slice::from_ref(&changes[1]))
            .unwrap();
        assert_eq!(
            result.snapshot_write,
            Some(SnapshotWriteOutcome::Persisted { generation: 1 })
        );
        assert_eq!(room.state_hash().unwrap(), author.state_hash().unwrap());
    }

    #[test]
    fn provider_append_failure_rolls_the_room_back() {
        let provider = FailingAppendProvider::new();
        let document_id = document(70);
        let scope_id = scope(71);
        let mut author = DocumentRuntime::new(document_id, scope_id, actor(73));
        let first = author.seed_root_text("kept").unwrap();
        let text_id = root_text_id(&first);
        let second = author
            .transact(
                TransactionMetadata::default(),
                &[Command::InsertText {
                    text_id,
                    scalar_index: 4,
                    text: "-later".into(),
                }],
            )
            .unwrap();
        let mut room = RelayRoom::recover(
            provider.clone(),
            document_id,
            scope_id,
            actor(74),
            RelayRoomConfig::default(),
        )
        .unwrap();
        room.submit_changes(std::slice::from_ref(&first.outbound_change))
            .unwrap();
        let hash_after_first = room.state_hash().unwrap();

        // Injected append failure: the submit must surface the provider
        // error and leave the room exactly as it was, with nothing durable.
        provider
            .fail_appends
            .store(true, std::sync::atomic::Ordering::SeqCst);
        let error = room
            .submit_changes(std::slice::from_ref(&second.outbound_change))
            .unwrap_err();
        assert!(matches!(error, RelayError::Provider(_)));
        assert_eq!(room.state_hash().unwrap(), hash_after_first);
        assert_eq!(room.runtime().visible_text(text_id), "kept");
        assert!(provider
            .load_by_ids(document_id, scope_id, &[second.change_id])
            .unwrap()
            .is_empty());

        // Service restores once appends succeed again.
        provider
            .fail_appends
            .store(false, std::sync::atomic::Ordering::SeqCst);
        let accepted = room
            .submit_changes(std::slice::from_ref(&second.outbound_change))
            .unwrap();
        assert_eq!(accepted.durable_ids, vec![second.change_id]);
        assert_eq!(room.runtime().visible_text(text_id), "kept-later");
        assert_eq!(room.state_hash().unwrap(), author.state_hash().unwrap());
    }

    #[test]
    fn accepted_change_is_persisted_before_fanout() {
        let provider = MemoryProvider::default();
        let document_id = document(1);
        let scope_id = scope(2);
        let mut author = DocumentRuntime::new(document_id, scope_id, actor(4));
        let change = author.seed_root_text("hello").unwrap();
        let text_id = root_text_id(&change);
        let mut room = room(provider.clone(), document_id, scope_id);

        let result = room
            .submit_changes(std::slice::from_ref(&change.outbound_change))
            .unwrap();

        assert_eq!(result.received_ids, vec![change.change_id]);
        assert_eq!(result.durable_ids, vec![change.change_id]);
        assert!(result.existing_ids.is_empty());
        assert_eq!(result.fanout_changes, vec![change.outbound_change.clone()]);
        assert_eq!(room.runtime().visible_text(text_id), "hello");
        assert_eq!(room.state_hash().unwrap(), author.state_hash().unwrap());
        assert_eq!(
            provider
                .load_by_ids(document_id, scope_id, &[change.change_id])
                .unwrap()[0]
                .canonical_bytes[..],
            change.outbound_change[..]
        );
    }

    #[test]
    fn duplicate_change_is_durable_ack_without_fanout() {
        let provider = MemoryProvider::default();
        let document_id = document(5);
        let scope_id = scope(6);
        let mut author = DocumentRuntime::new(document_id, scope_id, actor(8));
        let change = author.seed_root_text("a").unwrap();
        let text_id = root_text_id(&change);
        let mut room = room(provider, document_id, scope_id);
        room.submit_changes(std::slice::from_ref(&change.outbound_change))
            .unwrap();

        let duplicate = room
            .submit_changes(std::slice::from_ref(&change.outbound_change))
            .unwrap();

        assert!(duplicate.durable_ids.is_empty());
        assert_eq!(duplicate.existing_ids, vec![change.change_id]);
        assert!(duplicate.fanout_changes.is_empty());
        assert_eq!(room.runtime().visible_text(text_id), "a");
    }

    #[test]
    fn unresolved_dependency_is_not_durable() {
        let provider = MemoryProvider::default();
        let document_id = document(9);
        let scope_id = scope(10);
        let mut author = DocumentRuntime::new(document_id, scope_id, actor(12));
        let first = author.seed_root_text("a").unwrap();
        let text_id = root_text_id(&first);
        let second = author
            .transact(
                TransactionMetadata::default(),
                &[Command::InsertText {
                    text_id,
                    scalar_index: 1,
                    text: "b".into(),
                }],
            )
            .unwrap();
        let mut room = room(provider.clone(), document_id, scope_id);

        let pending = room
            .submit_changes(std::slice::from_ref(&second.outbound_change))
            .unwrap_err();

        assert_eq!(
            pending,
            RelayError::PendingDependencies {
                change_ids: vec![second.change_id],
            }
        );
        assert!(provider
            .load_by_ids(document_id, scope_id, &[second.change_id])
            .unwrap()
            .is_empty());
        assert_eq!(room.runtime().visible_text(text_id), "");

        let accepted = room
            .submit_changes(&[
                second.outbound_change.clone(),
                first.outbound_change.clone(),
            ])
            .unwrap();
        assert_eq!(
            accepted
                .durable_ids
                .iter()
                .copied()
                .collect::<BTreeSet<_>>(),
            [first.change_id, second.change_id].into_iter().collect()
        );
        assert_eq!(room.runtime().visible_text(text_id), "ab");
    }

    #[test]
    fn semantic_rejection_is_not_appended() {
        let provider = MemoryProvider::default();
        let document_id = document(13);
        let scope_id = scope(14);
        let actor_id = actor(15);
        // The change creates its root text (operation 36 at index 0), then deletes atoms of a run
        // that the text never held: the text-creator rule holds and the failure is the semantic one.
        let text_id =
            collab_history::root_text_id_for_create(OperationId::new(actor_id, 1, 0).unwrap())
                .unwrap();
        let unknown_run = OperationId::new(actor_id, 1, 0).unwrap();
        let body = ChangeBody::new(ChangeBodyInit {
            document_id,
            scope_id,
            actor_id,
            actor_sequence: 1,
            dependencies: Vec::new(),
            transaction_id: TransactionId::from_bytes([1; 16]),
            metadata: Default::default(),
            operations: vec![
                Operation::RootTextCreate,
                Operation::TextDeleteAtoms(TextDeleteAtoms {
                    text_id,
                    intervals: vec![AtomInterval {
                        run_id: unknown_run,
                        start_scalar: 0,
                        scalar_count: 1,
                    }],
                }),
            ],
        })
        .unwrap();
        let change = ChangeRecord::from_body(body).unwrap();
        let mut room = room(provider.clone(), document_id, scope_id);

        let error = room
            .submit_changes(&[change.canonical_bytes().to_vec()])
            .unwrap_err();

        assert!(matches!(
            error,
            RelayError::SemanticRejected {
                change_id,
                error: CollabError::UnknownAtom,
            } if change_id == change.id()
        ));
        assert!(provider
            .load_by_ids(document_id, scope_id, &[change.id()])
            .unwrap()
            .is_empty());
    }

    #[test]
    fn recovered_room_accepts_tail_after_restart() {
        let provider = MemoryProvider::default();
        let document_id = document(17);
        let scope_id = scope(18);
        let mut author = DocumentRuntime::new(document_id, scope_id, actor(20));
        let first = author.seed_root_text("a").unwrap();
        let text_id = root_text_id(&first);
        let second = author
            .transact(
                TransactionMetadata::default(),
                &[Command::InsertText {
                    text_id,
                    scalar_index: 1,
                    text: "b".into(),
                }],
            )
            .unwrap();
        let mut first_room = room(provider.clone(), document_id, scope_id);
        first_room
            .submit_changes(std::slice::from_ref(&first.outbound_change))
            .unwrap();

        let mut recovered = room(provider.clone(), document_id, scope_id);
        assert_eq!(recovered.runtime().visible_text(text_id), "a");
        let accepted_tail = recovered
            .submit_changes(std::slice::from_ref(&second.outbound_change))
            .unwrap();

        assert_eq!(accepted_tail.durable_ids, vec![second.change_id]);
        assert_eq!(recovered.runtime().visible_text(text_id), "ab");
        assert_eq!(
            recovered.state_hash().unwrap(),
            author.state_hash().unwrap()
        );
    }

    #[test]
    fn wrong_document_scope_is_rejected_before_provider_append() {
        let provider = MemoryProvider::default();
        let document_id = document(21);
        let scope_id = scope(22);
        let mut wrong_author = DocumentRuntime::new(document(24), scope_id, actor(25));
        let change = wrong_author.seed_root_text("wrong").unwrap();
        let mut room = room(provider.clone(), document_id, scope_id);

        let error = room
            .submit_changes(std::slice::from_ref(&change.outbound_change))
            .unwrap_err();

        assert_eq!(
            error,
            RelayError::WrongDocumentScope {
                change_id: change.change_id,
            }
        );
        assert!(provider
            .load_by_ids(document_id, scope_id, &[change.change_id])
            .unwrap()
            .is_empty());
    }

    #[test]
    fn insert_change_round_trips_through_recovered_provider_order() {
        let provider = MemoryProvider::default();
        let document_id = document(26);
        let scope_id = scope(27);
        let actor_id = actor(29);
        let text_id =
            collab_history::root_text_id_for_create(OperationId::new(actor_id, 1, 0).unwrap())
                .unwrap();
        let insert = TextInsertRun::new(
            text_id,
            collab_types::AtomRef::Start,
            collab_types::AtomRef::End,
            "x",
        )
        .unwrap();
        let body = ChangeBody::new(ChangeBodyInit {
            document_id,
            scope_id,
            actor_id,
            actor_sequence: 1,
            dependencies: Vec::new(),
            transaction_id: TransactionId::from_bytes([2; 16]),
            metadata: Default::default(),
            operations: vec![Operation::RootTextCreate, Operation::TextInsertRun(insert)],
        })
        .unwrap();
        let change = ChangeRecord::from_body(body).unwrap();
        let mut first_room = room(provider.clone(), document_id, scope_id);

        first_room
            .submit_changes(&[change.canonical_bytes().to_vec()])
            .unwrap();
        let recovered = room(provider, document_id, scope_id);

        assert_eq!(recovered.runtime().visible_text(text_id), "x");
    }

    #[test]
    fn filesystem_relay_restart_preserves_durable_acknowledgement() {
        let root = temp_relay_dir("filesystem-restart");
        let document_id = document(40);
        let scope_id = scope(41);
        let mut author = DocumentRuntime::new(document_id, scope_id, actor(43));
        let first = author.seed_root_text("durable").unwrap();
        let text_id = root_text_id(&first);

        {
            let provider = FileSystemProvider::open(&root).unwrap();
            let mut room = filesystem_room(provider, document_id, scope_id);
            let accepted = room
                .submit_changes(std::slice::from_ref(&first.outbound_change))
                .unwrap();
            assert_eq!(accepted.durable_ids, vec![first.change_id]);
            assert_eq!(room.runtime().visible_text(text_id), "durable");
        }

        let reopened_provider = FileSystemProvider::open(&root).unwrap();
        let recovered = filesystem_room(reopened_provider, document_id, scope_id);
        assert_eq!(recovered.runtime().visible_text(text_id), "durable");
        assert_eq!(
            recovered.state_hash().unwrap(),
            author.state_hash().unwrap()
        );

        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn postgres_relay_restart_preserves_durable_acknowledgement_when_database_url_is_set() {
        let Some(provider) = postgres_provider_from_env() else {
            return;
        };
        let document_id = unique_document(90);
        let scope_id = scope(91);
        let mut author = DocumentRuntime::new(document_id, scope_id, actor(93));
        let first = author.seed_root_text("durable").unwrap();
        let text_id = root_text_id(&first);

        {
            let mut room = postgres_room(provider.clone(), document_id, scope_id);
            let accepted = room
                .submit_changes(std::slice::from_ref(&first.outbound_change))
                .unwrap();
            assert_eq!(accepted.durable_ids, vec![first.change_id]);
            assert_eq!(room.runtime().visible_text(text_id), "durable");
        }

        let recovered = postgres_room(provider, document_id, scope_id);
        assert_eq!(recovered.runtime().visible_text(text_id), "durable");
        assert_eq!(
            recovered.state_hash().unwrap(),
            author.state_hash().unwrap()
        );
    }

    #[test]
    fn recovery_adopts_the_persisted_registry_without_using_current_defaults() {
        use collab_types::{CanonicalValue, Command};
        // The retained registry is the official set plus a definition introduced by
        // operation 131 (rule R-p), so it carries its provenance.
        let mut author = DocumentRuntime::new(document(91), scope(91), actor(91));
        let CanonicalValue::Map(mut manifest_entries) =
            collab_snapshot::kernel::ComponentRegistry::official()
                .definition(&collab_snapshot::kernel::ComponentDefinitionKey {
                    type_id: "core.dataset".into(),
                    schema_version: 1,
                })
                .unwrap()
                .manifest()
                .unwrap()
        else {
            panic!()
        };
        let (_, name) = manifest_entries
            .iter_mut()
            .find(|(key, _)| key == &CanonicalValue::Text("type_id".into()))
            .unwrap();
        *name = CanonicalValue::Text("example.retained".into());
        author
            .transact(
                collab_types::TransactionMetadata::default(),
                &[Command::AppendRegistryDefinitions {
                    definitions: vec![CanonicalValue::Map(manifest_entries)],
                }],
            )
            .unwrap();
        let retained = author.component_registry().clone();
        assert_eq!(
            retained.definitions().count(),
            collab_snapshot::kernel::ComponentRegistry::official()
                .definitions()
                .count()
                + 1
        );
        let official = collab_snapshot::kernel::ComponentRegistry::official();
        let runtime = author;
        let snapshot = runtime.current_snapshot();
        let provider = MemoryProvider::default();
        provider
            .compare_and_swap_snapshot(
                document(91),
                scope(91),
                0,
                collab_provider::SnapshotRecord {
                    generation: 1,
                    actor_max: snapshot.version().actor_max.clone(),
                    heads: snapshot.version().heads.clone(),
                    snapshot_format_version: collab_snapshot::SNAPSHOT_FORMAT_VERSION,
                    canonical_state_epoch: collab_snapshot::CANONICAL_STATE_EPOCH,
                    snapshot_bytes: snapshot.snapshot_blob_bytes().unwrap(),
                    snapshot_blob_hash: snapshot.snapshot_blob_hash().unwrap(),
                    ingest_cursor: 0,
                },
            )
            .unwrap();
        let restored = RelayRoom::recover(
            provider.clone(),
            document(91),
            scope(91),
            actor(92),
            RelayRoomConfig::default(),
        )
        .unwrap();
        assert_eq!(restored.runtime().component_registry(), &retained);
        assert_eq!(
            restored.state_hash().unwrap(),
            runtime.state_hash().unwrap()
        );
        assert!(matches!(
            RelayRoom::recover_with_component_registry(
                provider,
                document(91),
                scope(91),
                actor(92),
                RelayRoomConfig::default(),
                official
            ),
            Err(RelayError::InvalidChange(CollabError::ComponentKernel(
                collab_types::ComponentKernelError::RegistryMismatch
            )))
        ));
    }

    mod thin_sessions {
        use super::*;
        use collab_history::{
            decode_created_identities, encode_host_command, encode_host_step, encode_read_query,
            HostCommand, ReadQuery,
        };
        use collab_runtime::sugar::{
            create_dataset_command, create_table_view_command, create_text_block_command,
            pinned_definition, set_dataset_cell_command, TextBlockKind,
        };
        use collab_types::inline_catalog::InlineKind;
        use collab_types::{
            BlockRef, CanonicalValue, ComponentId, ComponentLifecycleState, CreatedIdentity,
            DatasetCellValue, DatasetField, DatasetFieldType, LimitKind, MarkBoundaryMode,
            MarkValue, Patch, PlacementTarget,
        };

        fn host_step_bytes(command: &Command) -> Vec<u8> {
            encode_host_step(command).expect("host step command encodes")
        }

        fn host_tx_bytes(commands: &[Command]) -> Vec<u8> {
            encode_host_command(&HostCommand::Transaction(commands.to_vec()))
                .expect("host transaction encodes")
        }

        fn created_root_text(created_cbor: &[u8]) -> TextId {
            match decode_created_identities(created_cbor)
                .expect("created identities decode")
                .as_slice()
            {
                [CreatedIdentity::RootText(text_id)] => *text_id,
                other => panic!("expected one created root text, got {other:?}"),
            }
        }

        fn created_paragraph(created_cbor: &[u8]) -> (ComponentId, TextId) {
            match decode_created_identities(created_cbor)
                .expect("created identities decode")
                .as_slice()
            {
                [CreatedIdentity::Component(component_id), CreatedIdentity::Text(text_id)] => {
                    (*component_id, *text_id)
                }
                other => panic!("expected paragraph component and owned text, got {other:?}"),
            }
        }

        fn retyped_manifest(builtin: &str, type_id: &str) -> CanonicalValue {
            let mut manifest = collab_snapshot::kernel::ComponentRegistry::official()
                .definition(&collab_snapshot::kernel::ComponentDefinitionKey {
                    type_id: builtin.into(),
                    schema_version: 1,
                })
                .unwrap()
                .manifest()
                .unwrap();
            let CanonicalValue::Map(entries) = &mut manifest else {
                panic!("official manifests are maps")
            };
            for (key, value) in entries.iter_mut() {
                if key == &CanonicalValue::Text("type_id".into()) {
                    *value = CanonicalValue::Text(type_id.into());
                }
            }
            manifest
        }

        fn hex_bytes(hex: &str) -> Vec<u8> {
            assert_eq!(hex.len() % 2, 0, "hex length must be even");
            let mut out = Vec::with_capacity(hex.len() / 2);
            let raw = hex.as_bytes();
            let nibble = |byte: u8| -> u8 {
                match byte {
                    b'0'..=b'9' => byte - b'0',
                    b'a'..=b'f' => byte - b'a' + 10,
                    b'A'..=b'F' => byte - b'A' + 10,
                    other => panic!("invalid hex digit {other}"),
                }
            };
            for pair in raw.chunks_exact(2) {
                out.push((nibble(pair[0]) << 4) | nibble(pair[1]));
            }
            out
        }

        fn actor_from_hex(hex: &str) -> ActorId {
            let bytes: [u8; 16] = hex_bytes(hex).try_into().expect("16-byte actor id");
            ActorId::from_bytes(bytes)
        }

        #[derive(Debug, Clone)]
        enum JsonVal {
            Null,
            Bool,
            Number,
            Str(String),
            Array(Vec<JsonVal>),
            Object(BTreeMap<String, JsonVal>),
        }

        impl JsonVal {
            fn as_str(&self) -> Option<&str> {
                match self {
                    Self::Str(s) => Some(s.as_str()),
                    _ => None,
                }
            }

            fn as_array(&self) -> Option<&[JsonVal]> {
                match self {
                    Self::Array(items) => Some(items.as_slice()),
                    _ => None,
                }
            }

            fn get(&self, key: &str) -> Option<&JsonVal> {
                match self {
                    Self::Object(entries) => entries.get(key),
                    _ => None,
                }
            }
        }

        struct JsonParser<'a> {
            bytes: &'a [u8],
            pos: usize,
        }

        impl<'a> JsonParser<'a> {
            fn parse(input: &'a str) -> JsonVal {
                let mut parser = Self {
                    bytes: input.as_bytes(),
                    pos: 0,
                };
                let value = parser.parse_value();
                parser.skip_ws();
                assert_eq!(parser.pos, parser.bytes.len(), "trailing json bytes");
                value
            }

            fn skip_ws(&mut self) {
                while self.pos < self.bytes.len()
                    && matches!(self.bytes[self.pos], b' ' | b'\n' | b'\r' | b'\t')
                {
                    self.pos += 1;
                }
            }

            fn peek(&self) -> u8 {
                self.bytes[self.pos]
            }

            fn expect_byte(&mut self, expected: u8) {
                self.skip_ws();
                assert_eq!(self.bytes[self.pos], expected);
                self.pos += 1;
            }

            fn parse_value(&mut self) -> JsonVal {
                self.skip_ws();
                match self.peek() {
                    b'"' => JsonVal::Str(self.parse_string()),
                    b'[' => self.parse_array(),
                    b'{' => self.parse_object(),
                    b't' => {
                        assert!(self.bytes[self.pos..].starts_with(b"true"));
                        self.pos += 4;
                        JsonVal::Bool
                    }
                    b'f' => {
                        assert!(self.bytes[self.pos..].starts_with(b"false"));
                        self.pos += 5;
                        JsonVal::Bool
                    }
                    b'n' => {
                        assert!(self.bytes[self.pos..].starts_with(b"null"));
                        self.pos += 4;
                        JsonVal::Null
                    }
                    b'-' | b'0'..=b'9' => {
                        while self.pos < self.bytes.len()
                            && matches!(
                                self.bytes[self.pos],
                                b'-' | b'+' | b'0'..=b'9' | b'.' | b'e' | b'E'
                            )
                        {
                            self.pos += 1;
                        }
                        JsonVal::Number
                    }
                    other => panic!("unexpected json token byte {other}"),
                }
            }

            fn parse_string(&mut self) -> String {
                self.expect_byte(b'"');
                let mut out = String::new();
                while self.pos < self.bytes.len() {
                    let byte = self.bytes[self.pos];
                    self.pos += 1;
                    match byte {
                        b'"' => return out,
                        b'\\' => {
                            let esc = self.bytes[self.pos];
                            self.pos += 1;
                            match esc {
                                b'"' => out.push('"'),
                                b'\\' => out.push('\\'),
                                b'/' => out.push('/'),
                                b'b' => out.push('\u{0008}'),
                                b'f' => out.push('\u{000c}'),
                                b'n' => out.push('\n'),
                                b'r' => out.push('\r'),
                                b't' => out.push('\t'),
                                b'u' => {
                                    let hex =
                                        std::str::from_utf8(&self.bytes[self.pos..self.pos + 4])
                                            .unwrap();
                                    self.pos += 4;
                                    let code = u32::from_str_radix(hex, 16).unwrap();
                                    out.push(char::from_u32(code).unwrap());
                                }
                                other => panic!("unsupported json escape {other}"),
                            }
                        }
                        _ => {
                            let start = self.pos - 1;
                            while self.pos < self.bytes.len()
                                && self.bytes[self.pos] != b'"'
                                && self.bytes[self.pos] != b'\\'
                            {
                                self.pos += 1;
                            }
                            out.push_str(
                                std::str::from_utf8(&self.bytes[start..self.pos]).unwrap(),
                            );
                        }
                    }
                }
                panic!("unterminated json string");
            }

            fn parse_array(&mut self) -> JsonVal {
                self.expect_byte(b'[');
                self.skip_ws();
                let mut items = Vec::new();
                if self.peek() == b']' {
                    self.pos += 1;
                    return JsonVal::Array(items);
                }
                loop {
                    items.push(self.parse_value());
                    self.skip_ws();
                    match self.peek() {
                        b',' => self.pos += 1,
                        b']' => {
                            self.pos += 1;
                            return JsonVal::Array(items);
                        }
                        other => panic!("unexpected array delimiter {other}"),
                    }
                }
            }

            fn parse_object(&mut self) -> JsonVal {
                self.expect_byte(b'{');
                self.skip_ws();
                let mut entries = BTreeMap::new();
                if self.peek() == b'}' {
                    self.pos += 1;
                    return JsonVal::Object(entries);
                }
                loop {
                    let key = self.parse_string();
                    self.expect_byte(b':');
                    let val = self.parse_value();
                    entries.insert(key, val);
                    self.skip_ws();
                    match self.peek() {
                        b',' => self.pos += 1,
                        b'}' => {
                            self.pos += 1;
                            return JsonVal::Object(entries);
                        }
                        other => panic!("unexpected object delimiter {other}"),
                    }
                }
            }
        }

        #[test]
        fn thin_sessions_assign_distinct_non_colliding_actors_even_after_recovery() {
            let provider = MemoryProvider::default();
            let document_id = document(201);
            let scope_id = scope(201);

            let mut embedded = DocumentRuntime::new(document_id, scope_id, actor(7));
            let seeded = embedded.seed_root_text("seeded").unwrap();
            let mut seed_room = room(provider.clone(), document_id, scope_id);
            seed_room
                .submit_changes(std::slice::from_ref(&seeded.outbound_change))
                .unwrap();

            let mut live_room = RelayRoom::recover(
                provider.clone(),
                document_id,
                scope_id,
                actor(250),
                RelayRoomConfig::default(),
            )
            .unwrap();
            let s1 = live_room.open_thin_session().unwrap();
            let s2 = live_room.open_thin_session().unwrap();

            assert_ne!(s1.actor_id, ActorId::from_bytes([0; 16]));
            assert_ne!(s1.actor_id, actor(250));
            assert_ne!(s1.actor_id, actor(7));
            assert_ne!(s2.actor_id, ActorId::from_bytes([0; 16]));
            assert_ne!(s2.actor_id, actor(250));
            assert_ne!(s2.actor_id, actor(7));
            assert_ne!(s2.actor_id, s1.actor_id);
            assert!(live_room.has_thin_session(s1.actor_id));
            assert!(live_room.has_thin_session(s2.actor_id));
            assert_eq!(live_room.thin_session_count(), 2);
            assert_eq!(s1.state_hash, live_room.state_hash().unwrap());
            assert_eq!(
                s1.registry_keys_cbor,
                live_room
                    .runtime()
                    .component_registry()
                    .keys_cbor()
                    .unwrap()
            );

            let commit = live_room
                .execute_thin_command(
                    s1.actor_id,
                    &host_step_bytes(&Command::CreateRootText),
                    true,
                    None,
                )
                .unwrap();
            assert!(commit.change_id.is_some());

            let mut recovered = RelayRoom::recover(
                provider,
                document_id,
                scope_id,
                actor(250),
                RelayRoomConfig::default(),
            )
            .unwrap();
            let s3 = recovered.open_thin_session().unwrap();
            assert_ne!(s3.actor_id, ActorId::from_bytes([0; 16]));
            assert_ne!(s3.actor_id, actor(250));
            assert_ne!(s3.actor_id, actor(7));
            assert_ne!(s3.actor_id, s1.actor_id);
            assert_eq!(s3.state_hash, recovered.state_hash().unwrap());
            assert_eq!(s3.state_hash, live_room.state_hash().unwrap());
        }

        #[test]
        fn two_thin_sessions_have_isolated_undo_stacks_and_preserve_foreign_work() {
            let provider = MemoryProvider::default();
            let document_id = document(202);
            let scope_id = scope(202);
            let mut room = room(provider, document_id, scope_id);
            let mut replica = DocumentRuntime::new(document_id, scope_id, actor(251));
            let mut apply_fanout = |result: &ThinCommandResult| {
                for change in &result.fanout_changes {
                    replica.apply_change(change).unwrap();
                }
            };

            let s1 = room.open_thin_session().unwrap();
            let s2 = room.open_thin_session().unwrap();

            let create_cmd =
                create_text_block_command(room.runtime(), TextBlockKind::Paragraph).unwrap();
            let created = room
                .execute_thin_command(
                    s1.actor_id,
                    &host_step_bytes(&create_cmd),
                    true,
                    Some("create-para".into()),
                )
                .unwrap();
            apply_fanout(&created);
            let (para_id, para_text_id) = created_paragraph(&created.created_cbor);

            let attached = room
                .execute_thin_command(
                    s1.actor_id,
                    &host_step_bytes(&Command::AttachComponent {
                        component_id: para_id,
                        target: PlacementTarget::ScopeRoot,
                        before: BlockRef::Start,
                        after: BlockRef::End,
                    }),
                    true,
                    Some("create-para".into()),
                )
                .unwrap();
            apply_fanout(&attached);
            room.thin_close_undo_group(s1.actor_id).unwrap();

            let typed_alpha = room
                .execute_thin_command(
                    s1.actor_id,
                    &host_step_bytes(&Command::InsertText {
                        text_id: para_text_id,
                        scalar_index: 0,
                        text: "Alpha".into(),
                    }),
                    true,
                    None,
                )
                .unwrap();
            apply_fanout(&typed_alpha);
            let closed_s1 = room.thin_close_undo_group(s1.actor_id).unwrap();
            assert!(closed_s1.can_undo);
            assert!(!closed_s1.can_redo);

            let typed_beta = room
                .execute_thin_command(
                    s2.actor_id,
                    &host_step_bytes(&Command::InsertText {
                        text_id: para_text_id,
                        scalar_index: 5,
                        text: " Beta".into(),
                    }),
                    true,
                    None,
                )
                .unwrap();
            apply_fanout(&typed_beta);
            assert!(typed_beta.can_undo);
            assert!(!typed_beta.can_redo);

            let undo1 = room.thin_undo(s1.actor_id).unwrap();
            apply_fanout(&undo1);
            assert!(undo1.change_id.is_some());
            assert_eq!(room.runtime().visible_text(para_text_id), " Beta");
            assert!(undo1.can_undo);
            assert!(undo1.can_redo);

            // Second undo on s1 attempts to retire the paragraph creation, which must not hide
            // s2's foreign text (" Beta") under the holds_foreign_content rule.
            let undo2 = room.thin_undo(s1.actor_id).unwrap();
            apply_fanout(&undo2);
            assert!(undo2.change_id.is_none());
            assert_eq!(
                room.runtime().component_view(para_id).unwrap().lifecycle,
                ComponentLifecycleState::Attached {
                    target: PlacementTarget::ScopeRoot,
                    index: 0,
                }
            );
            assert_eq!(room.runtime().visible_text(para_text_id), " Beta");

            let redo1 = room.thin_redo(s1.actor_id).unwrap();
            apply_fanout(&redo1);
            assert!(redo1.change_id.is_some());
            assert_eq!(room.runtime().visible_text(para_text_id), "Alpha Beta");

            let undo_s2 = room.thin_undo(s2.actor_id).unwrap();
            apply_fanout(&undo_s2);
            assert!(undo_s2.change_id.is_some());
            assert_eq!(room.runtime().visible_text(para_text_id), "Alpha");

            assert_eq!(replica.state_hash().unwrap(), room.state_hash().unwrap());
            for query in [
                ReadQuery::Children(PlacementTarget::ScopeRoot),
                ReadQuery::Component(para_id),
                ReadQuery::Text(para_text_id),
            ] {
                let query_cbor = encode_read_query(&query).unwrap();
                let room_view = room.thin_read(s2.actor_id, &query_cbor).unwrap();
                assert_eq!(room_view.state_hash, room.state_hash().unwrap());
                assert_eq!(room_view.view_cbor, replica.read(&query_cbor).unwrap());
            }

            assert!(room.close_thin_session(s1.actor_id));
            assert!(!room.close_thin_session(s1.actor_id));
            assert!(!room.has_thin_session(s1.actor_id));
            assert_eq!(room.thin_session_count(), 1);
            assert_eq!(
                room.thin_undo(s1.actor_id),
                Err(RelayError::UnknownThinSession(s1.actor_id))
            );
        }

        #[test]
        fn provider_append_failure_leaves_room_sequence_and_undo_stack_untouched_and_keeps_undo_entry(
        ) {
            let provider = FailingAppendProvider::new();
            let document_id = document(203);
            let scope_id = scope(203);
            let mut room = RelayRoom::recover(
                provider.clone(),
                document_id,
                scope_id,
                actor(250),
                RelayRoomConfig::default(),
            )
            .unwrap();

            let s1 = room.open_thin_session().unwrap();
            let created = room
                .execute_thin_command(
                    s1.actor_id,
                    &host_step_bytes(&Command::CreateRootText),
                    true,
                    None,
                )
                .unwrap();
            let text_id = created_root_text(&created.created_cbor);
            let inserted = room
                .execute_thin_command(
                    s1.actor_id,
                    &host_step_bytes(&Command::InsertText {
                        text_id,
                        scalar_index: 0,
                        text: "Hello".into(),
                    }),
                    true,
                    None,
                )
                .unwrap();
            assert!(inserted.can_undo);
            let state_before = room.state_hash().unwrap();
            let query_cbor = encode_read_query(&ReadQuery::Text(text_id)).unwrap();
            let view_before = room.thin_read(s1.actor_id, &query_cbor).unwrap().view_cbor;

            provider
                .fail_appends
                .store(true, std::sync::atomic::Ordering::SeqCst);

            let failed_cmd = room.execute_thin_command(
                s1.actor_id,
                &host_step_bytes(&Command::InsertText {
                    text_id,
                    scalar_index: 5,
                    text: " world".into(),
                }),
                true,
                None,
            );
            assert!(matches!(failed_cmd, Err(RelayError::Provider(_))));
            assert_eq!(room.state_hash().unwrap(), state_before);
            assert_eq!(room.runtime().visible_text(text_id), "Hello");
            assert_eq!(
                room.thin_read(s1.actor_id, &query_cbor).unwrap().view_cbor,
                view_before
            );

            let failed_undo = room.thin_undo(s1.actor_id);
            assert!(matches!(failed_undo, Err(RelayError::Provider(_))));
            assert_eq!(room.state_hash().unwrap(), state_before);
            assert_eq!(room.runtime().visible_text(text_id), "Hello");

            provider
                .fail_appends
                .store(false, std::sync::atomic::Ordering::SeqCst);

            let retried_undo = room.thin_undo(s1.actor_id).unwrap();
            assert!(retried_undo.change_id.is_some());
            assert_eq!(room.runtime().visible_text(text_id), "");

            let fresh = room
                .execute_thin_command(
                    s1.actor_id,
                    &host_step_bytes(&Command::InsertText {
                        text_id,
                        scalar_index: 0,
                        text: "Fresh".into(),
                    }),
                    true,
                    None,
                )
                .unwrap();
            assert!(fresh.change_id.is_some());
            assert_eq!(room.runtime().visible_text(text_id), "Fresh");
            assert!(room.runtime().graph().quarantined().is_empty());

            let recovered = RelayRoom::recover(
                provider,
                document_id,
                scope_id,
                actor(250),
                RelayRoomConfig::default(),
            )
            .unwrap();
            assert_eq!(recovered.state_hash().unwrap(), room.state_hash().unwrap());
            assert_eq!(recovered.runtime().visible_text(text_id), "Fresh");
        }

        #[test]
        fn thin_session_enforces_hard_budget_and_conflicting_definition_policy_without_mutating_room(
        ) {
            // 1. Live component budget at 1: first paragraph succeeds, second fails with BudgetExceeded.
            {
                let _lowered = budget_override(Budgets {
                    live_components: 1,
                    ..Budgets::HARD
                });
                let mut room = room(MemoryProvider::default(), document(204), scope(204));
                let s1 = room.open_thin_session().unwrap();
                let create_para =
                    create_text_block_command(room.runtime(), TextBlockKind::Paragraph).unwrap();
                let cmd_bytes = host_step_bytes(&create_para);

                room.execute_thin_command(s1.actor_id, &cmd_bytes, true, None)
                    .unwrap();
                let before = room_observed(&room);

                let second = room.execute_thin_command(s1.actor_id, &cmd_bytes, true, None);
                assert_eq!(
                    second,
                    Err(RelayError::BudgetExceeded {
                        error: CollabError::LimitExceeded {
                            limit: LimitKind::LiveComponents,
                            actual: 2,
                            maximum: 1,
                        },
                    })
                );
                assert_eq!(room_observed(&room), before);
            }

            // 2. Hard budget vs 99% LocalReserve: with definitions = 200 (LocalReserve = 198),
            // thin sessions admit right up to 200 (100% of Hard) and refuse the 201st.
            {
                let official = collab_snapshot::kernel::ComponentRegistry::official()
                    .definitions()
                    .count();
                let _lowered = budget_override(Budgets {
                    definitions: 200,
                    ..Budgets::HARD
                });
                let mut room = room(MemoryProvider::default(), document(205), scope(205));
                let s1 = room.open_thin_session().unwrap();
                let remaining = 200 - official;
                let first_batch: Vec<CanonicalValue> = (0..100)
                    .map(|idx| retyped_manifest("core.dataset", &format!("example.hard-a-{idx}")))
                    .collect();
                let second_batch: Vec<CanonicalValue> = (100..remaining)
                    .map(|idx| retyped_manifest("core.dataset", &format!("example.hard-b-{idx}")))
                    .collect();
                room.execute_thin_command(
                    s1.actor_id,
                    &host_step_bytes(&Command::AppendRegistryDefinitions {
                        definitions: first_batch,
                    }),
                    false,
                    None,
                )
                .unwrap();
                room.execute_thin_command(
                    s1.actor_id,
                    &host_step_bytes(&Command::AppendRegistryDefinitions {
                        definitions: second_batch,
                    }),
                    false,
                    None,
                )
                .expect("thin session uses BudgetLimit::Hard (200 > 198 LocalReserve)");
                assert_eq!(
                    room.runtime().component_registry().definitions().count(),
                    200
                );
                let before = room_observed(&room);
                let overflow = room.execute_thin_command(
                    s1.actor_id,
                    &host_step_bytes(&Command::AppendRegistryDefinitions {
                        definitions: vec![retyped_manifest("core.dataset", "example.hard-over")],
                    }),
                    false,
                    None,
                );
                assert_eq!(
                    overflow,
                    Err(RelayError::BudgetExceeded {
                        error: CollabError::LimitExceeded {
                            limit: LimitKind::ComponentDefinitions,
                            actual: 201,
                            maximum: 200,
                        },
                    })
                );
                assert_eq!(room_observed(&room), before);
            }

            // 3. Conflicting definition policy on thin sessions refuses conflicting example.card@1.
            {
                let mut room = RelayRoom::recover(
                    MemoryProvider::default(),
                    document(206),
                    scope(206),
                    actor(250),
                    RelayRoomConfig {
                        refuse_conflicting_definitions: true,
                        ..RelayRoomConfig::default()
                    },
                )
                .unwrap();
                let s1 = room.open_thin_session().unwrap();
                room.execute_thin_command(
                    s1.actor_id,
                    &host_step_bytes(&Command::AppendRegistryDefinitions {
                        definitions: vec![retyped_manifest("core.dataset", "example.card")],
                    }),
                    false,
                    None,
                )
                .unwrap();
                let before = room_observed(&room);
                let refused = room.execute_thin_command(
                    s1.actor_id,
                    &host_step_bytes(&Command::AppendRegistryDefinitions {
                        definitions: vec![retyped_manifest("core.table-view", "example.card")],
                    }),
                    false,
                    None,
                );
                assert!(matches!(
                    refused,
                    Err(RelayError::PolicyRefused {
                        code: "DefinitionKeyConflict",
                        ..
                    })
                ));
                assert_eq!(room_observed(&room), before);
            }
        }

        #[test]
        fn thin_undo_and_redo_work_across_snapshot_cadence_and_history_compaction() {
            let provider = MemoryProvider::default();
            let document_id = document(207);
            let scope_id = scope(207);
            let mut room = RelayRoom::recover(
                provider,
                document_id,
                scope_id,
                actor(250),
                RelayRoomConfig {
                    snapshot_every_changes: 2,
                    compact_after_snapshot: true,
                    ..RelayRoomConfig::default()
                },
            )
            .unwrap();
            let mut replica = DocumentRuntime::new(document_id, scope_id, actor(251));
            let mut apply_fanout = |result: &ThinCommandResult| {
                for change in &result.fanout_changes {
                    replica.apply_change(change).unwrap();
                }
            };

            let s1 = room.open_thin_session().unwrap();
            let c1 = room
                .execute_thin_command(
                    s1.actor_id,
                    &host_step_bytes(&Command::CreateRootText),
                    true,
                    None,
                )
                .unwrap();
            apply_fanout(&c1);
            let text_id = created_root_text(&c1.created_cbor);

            let c2 = room
                .execute_thin_command(
                    s1.actor_id,
                    &host_step_bytes(&Command::InsertText {
                        text_id,
                        scalar_index: 0,
                        text: "A".into(),
                    }),
                    true,
                    None,
                )
                .unwrap();
            apply_fanout(&c2);
            assert_eq!(
                c2.snapshot_write,
                Some(SnapshotWriteOutcome::Persisted { generation: 1 })
            );
            assert!(room.snapshot_generation() >= 1);
            assert!(room.runtime().graph().accepted().is_empty());

            room.thin_close_undo_group(s1.actor_id).unwrap();

            let c3 = room
                .execute_thin_command(
                    s1.actor_id,
                    &host_step_bytes(&Command::InsertText {
                        text_id,
                        scalar_index: 1,
                        text: "B".into(),
                    }),
                    true,
                    None,
                )
                .unwrap();
            apply_fanout(&c3);
            assert_eq!(room.runtime().visible_text(text_id), "AB");

            let u1 = room.thin_undo(s1.actor_id).unwrap();
            apply_fanout(&u1);
            assert_eq!(room.runtime().visible_text(text_id), "A");

            let u2 = room.thin_undo(s1.actor_id).unwrap();
            apply_fanout(&u2);
            assert_eq!(room.runtime().visible_text(text_id), "");

            let r1 = room.thin_redo(s1.actor_id).unwrap();
            apply_fanout(&r1);
            assert_eq!(room.runtime().visible_text(text_id), "A");

            let r2 = room.thin_redo(s1.actor_id).unwrap();
            apply_fanout(&r2);
            assert_eq!(room.runtime().visible_text(text_id), "AB");

            assert_eq!(replica.state_hash().unwrap(), room.state_hash().unwrap());
            assert_eq!(replica.visible_text(text_id), "AB");
        }

        #[test]
        fn submit_changes_emits_exact_patches_for_single_multi_and_rebuilding_batches() {
            #[derive(Clone, Default)]
            struct ForkAcceptingProvider {
                inner: MemoryProvider,
            }

            impl DurableDocumentStore for ForkAcceptingProvider {
                fn append_batch(
                    &self,
                    document_id: DocumentId,
                    scope_id: ScopeId,
                    changes: &[Vec<u8>],
                ) -> collab_provider::ProviderResult<AppendReceipt> {
                    self.inner.append_batch(document_id, scope_id, changes)
                }

                fn append_validated_batch(
                    &self,
                    document_id: DocumentId,
                    scope_id: ScopeId,
                    changes: &[Arc<ChangeRecord>],
                ) -> collab_provider::ProviderResult<AppendReceipt> {
                    match self
                        .inner
                        .append_validated_batch(document_id, scope_id, changes)
                    {
                        Ok(receipt) => Ok(receipt),
                        Err(ProviderError::ActorClockConflict { .. }) => Ok(AppendReceipt {
                            inserted_ids: changes.iter().map(|record| record.id()).collect(),
                            existing_ids: Vec::new(),
                            next_cursor: 1_000,
                        }),
                        Err(other) => Err(other),
                    }
                }

                fn load_actor_range(
                    &self,
                    document_id: DocumentId,
                    scope_id: ScopeId,
                    actor_id: ActorId,
                    start_sequence: u64,
                    end_sequence: u64,
                ) -> collab_provider::ProviderResult<collab_provider::ChangePage> {
                    self.inner.load_actor_range(
                        document_id,
                        scope_id,
                        actor_id,
                        start_sequence,
                        end_sequence,
                    )
                }

                fn load_by_ids(
                    &self,
                    document_id: DocumentId,
                    scope_id: ScopeId,
                    change_ids: &[ChangeId],
                ) -> collab_provider::ProviderResult<Vec<collab_provider::StoredChange>>
                {
                    self.inner.load_by_ids(document_id, scope_id, change_ids)
                }

                fn load_after_cursor(
                    &self,
                    document_id: DocumentId,
                    scope_id: ScopeId,
                    cursor: Option<u64>,
                    limit: usize,
                ) -> collab_provider::ProviderResult<collab_provider::ChangePage> {
                    self.inner
                        .load_after_cursor(document_id, scope_id, cursor, limit)
                }

                fn latest_ingest_cursor(
                    &self,
                    document_id: DocumentId,
                    scope_id: ScopeId,
                ) -> collab_provider::ProviderResult<Option<u64>> {
                    self.inner.latest_ingest_cursor(document_id, scope_id)
                }

                fn read_latest_snapshot(
                    &self,
                    document_id: DocumentId,
                    scope_id: ScopeId,
                ) -> collab_provider::ProviderResult<Option<collab_provider::SnapshotRecord>>
                {
                    self.inner.read_latest_snapshot(document_id, scope_id)
                }

                fn compare_and_swap_snapshot(
                    &self,
                    document_id: DocumentId,
                    scope_id: ScopeId,
                    expected_generation: u64,
                    snapshot: collab_provider::SnapshotRecord,
                ) -> collab_provider::ProviderResult<bool> {
                    self.inner.compare_and_swap_snapshot(
                        document_id,
                        scope_id,
                        expected_generation,
                        snapshot,
                    )
                }

                fn list_scopes(
                    &self,
                    document_id: DocumentId,
                ) -> collab_provider::ProviderResult<Vec<ScopeId>> {
                    self.inner.list_scopes(document_id)
                }

                fn read_scope_lineage(
                    &self,
                    document_id: DocumentId,
                    scope_id: ScopeId,
                ) -> collab_provider::ProviderResult<collab_provider::ScopeLineage>
                {
                    self.inner.read_scope_lineage(document_id, scope_id)
                }

                fn record_scope_predecessor(
                    &self,
                    record: collab_provider::ScopePredecessorRecord,
                ) -> collab_provider::ProviderResult<()> {
                    self.inner.record_scope_predecessor(record)
                }

                fn seal_scope(
                    &self,
                    record: collab_provider::ScopeSealRecord,
                ) -> collab_provider::ProviderResult<()> {
                    self.inner.seal_scope(record)
                }

                fn health_check(
                    &self,
                ) -> collab_provider::ProviderResult<collab_provider::ProviderHealth>
                {
                    self.inner.health_check()
                }
            }

            let document_id = document(208);
            let scope_id = scope(208);
            let mut room = RelayRoom::recover(
                ForkAcceptingProvider::default(),
                document_id,
                scope_id,
                actor(250),
                RelayRoomConfig::default(),
            )
            .unwrap();
            let mut oracle = DocumentRuntime::new(document_id, scope_id, actor(252));

            let assert_submit_matches_oracle =
                |room: &mut RelayRoom<ForkAcceptingProvider>,
                 oracle: &mut DocumentRuntime,
                 batch: &[Vec<u8>]| {
                    let submitted = room.submit_changes(batch).unwrap();
                    // Apply dependents first so they queue as pending, then apply batch[0] so
                    // DocumentRuntime::apply_change promotes the entire batch in one diff pass.
                    for dependent in &batch[1..] {
                        let staged = oracle.apply_change(dependent).unwrap();
                        assert_eq!(staged.accepted_changes, 0);
                        assert!(staged.patches.is_empty());
                    }
                    let applied = oracle.apply_change(&batch[0]).unwrap();
                    assert_eq!(
                        Patch::encode_list_v1(&submitted.patches).unwrap(),
                        Patch::encode_list_v1(&applied.patches).unwrap(),
                    );
                    assert_eq!(submitted.patches, applied.patches);
                    assert_eq!(submitted.state_hash, applied.state_hash);
                };

            // 1. Single-change batch: root text + text insert + inline mention + bold mark.
            let mut a11 = DocumentRuntime::new(document_id, scope_id, actor(11));
            let root_commit = a11
                .transact(TransactionMetadata::default(), &[Command::CreateRootText])
                .unwrap();
            let root_text = root_text_id(&root_commit);
            assert_submit_matches_oracle(
                &mut room,
                &mut oracle,
                std::slice::from_ref(&root_commit.outbound_change),
            );

            let rich_text_commit = a11
                .transact(
                    TransactionMetadata::default(),
                    &[
                        Command::InsertText {
                            text_id: root_text,
                            scalar_index: 0,
                            text: "Hello world".into(),
                        },
                        Command::InsertInline {
                            text_id: root_text,
                            scalar_index: 5,
                            kind: InlineKind::Mention,
                            value: CanonicalValue::Map(vec![
                                (
                                    CanonicalValue::Text("ref".into()),
                                    CanonicalValue::Text("user:1".into()),
                                ),
                                (
                                    CanonicalValue::Text("label".into()),
                                    CanonicalValue::Text("Ada".into()),
                                ),
                            ]),
                        },
                        Command::SetMark {
                            text_id: root_text,
                            start_scalar: 0,
                            end_scalar: 5,
                            key: "core.bold".into(),
                            value: CanonicalValue::Bool(true),
                            boundary_mode: MarkBoundaryMode::Expanding,
                        },
                    ],
                )
                .unwrap();
            assert_submit_matches_oracle(
                &mut room,
                &mut oracle,
                std::slice::from_ref(&rich_text_commit.outbound_change),
            );

            // Duplicate re-submission emits no patches.
            let duplicate = room
                .submit_changes(std::slice::from_ref(&rich_text_commit.outbound_change))
                .unwrap();
            assert!(duplicate.patches.is_empty());

            // 2. Multi-change batch: component creation + attach + move + field write.
            let create_quote = Command::CreateComponent {
                definition: pinned_definition(&a11, "core.blockquote").unwrap(),
                initial_fields: BTreeMap::new(),
                references: BTreeMap::new(),
            };
            let quote_commit = a11
                .transact(TransactionMetadata::default(), &[create_quote])
                .unwrap();
            let quote_id = collab_runtime::sugar::created_component(&quote_commit.created).unwrap();
            let create_p1 = create_text_block_command(&a11, TextBlockKind::Paragraph).unwrap();
            let p1_commit = a11
                .transact(TransactionMetadata::default(), &[create_p1])
                .unwrap();
            let p1_id = collab_runtime::sugar::created_component(&p1_commit.created).unwrap();
            let attach_and_move = a11
                .transact(
                    TransactionMetadata::default(),
                    &[
                        Command::AttachComponent {
                            component_id: quote_id,
                            target: PlacementTarget::ScopeRoot,
                            before: BlockRef::Start,
                            after: BlockRef::End,
                        },
                        Command::AttachComponent {
                            component_id: p1_id,
                            target: PlacementTarget::ScopeRoot,
                            before: BlockRef::Component(quote_id),
                            after: BlockRef::End,
                        },
                        Command::MoveComponent {
                            component_id: p1_id,
                            target: PlacementTarget::ComponentSlot {
                                parent: quote_id,
                                slot: "content".into(),
                            },
                            before: BlockRef::Start,
                            after: BlockRef::End,
                        },
                        Command::SetField {
                            component_id: p1_id,
                            field: "indent".into(),
                            key: None,
                            value: MarkValue::Set(CanonicalValue::Int(2)),
                        },
                    ],
                )
                .unwrap();
            assert_submit_matches_oracle(
                &mut room,
                &mut oracle,
                &[
                    quote_commit.outbound_change,
                    p1_commit.outbound_change,
                    attach_and_move.outbound_change,
                ],
            );

            // 3. Multi-change batch: dataset + cell writes + table view.
            let ds_cmd = create_dataset_command(
                &a11,
                &[
                    DatasetField {
                        field_id: "label".into(),
                        field_type: DatasetFieldType::Text,
                    },
                    DatasetField {
                        field_id: "score".into(),
                        field_type: DatasetFieldType::Int,
                    },
                ],
            )
            .unwrap();
            let ds_commit = a11
                .transact(TransactionMetadata::default(), &[ds_cmd])
                .unwrap();
            let ds_id = collab_runtime::sugar::created_component(&ds_commit.created).unwrap();
            let cells_and_view = a11
                .transact(
                    TransactionMetadata::default(),
                    &[
                        set_dataset_cell_command(
                            ds_id,
                            "r1",
                            "label",
                            &DatasetCellValue::Text("alpha".into()),
                        )
                        .unwrap(),
                        set_dataset_cell_command(ds_id, "r1", "score", &DatasetCellValue::Int(42))
                            .unwrap(),
                        create_table_view_command(&a11, ds_id).unwrap(),
                    ],
                )
                .unwrap();
            assert_submit_matches_oracle(
                &mut room,
                &mut oracle,
                &[ds_commit.outbound_change, cells_and_view.outbound_change],
            );

            // 4. Actor-fork rebuilding batch: actor(12) seeds a root text, then two divergent
            // sequence-2 changes are authored; the higher-ChangeId loser is submitted first, and
            // then the lower-ChangeId winner arrives and forces a full materialized rebuild.
            let mut a12_base = DocumentRuntime::new(document_id, scope_id, actor(12));
            let fork_root = a12_base
                .transact(TransactionMetadata::default(), &[Command::CreateRootText])
                .unwrap();
            let fork_text = root_text_id(&fork_root);
            assert_submit_matches_oracle(
                &mut room,
                &mut oracle,
                std::slice::from_ref(&fork_root.outbound_change),
            );

            let mut a12_left = a12_base.clone();
            let left_fork = a12_left
                .transact(
                    TransactionMetadata::default(),
                    &[Command::InsertText {
                        text_id: fork_text,
                        scalar_index: 0,
                        text: "branch-left".into(),
                    }],
                )
                .unwrap();
            let mut a12_right = a12_base;
            let right_fork = a12_right
                .transact(
                    TransactionMetadata::default(),
                    &[Command::InsertText {
                        text_id: fork_text,
                        scalar_index: 0,
                        text: "branch-right".into(),
                    }],
                )
                .unwrap();
            let (winner, loser) = if left_fork.change_id < right_fork.change_id {
                (left_fork, right_fork)
            } else {
                (right_fork, left_fork)
            };

            assert_submit_matches_oracle(
                &mut room,
                &mut oracle,
                std::slice::from_ref(&loser.outbound_change),
            );
            assert!(!room
                .runtime()
                .graph()
                .quarantined()
                .contains(&loser.change_id));

            a11.apply_change(&fork_root.outbound_change).unwrap();
            a11.apply_change(&winner.outbound_change).unwrap();
            let tail_a11 = a11
                .transact(
                    TransactionMetadata::default(),
                    &[Command::InsertText {
                        text_id: root_text,
                        scalar_index: 0,
                        text: "Prefix: ".into(),
                    }],
                )
                .unwrap();
            assert_submit_matches_oracle(
                &mut room,
                &mut oracle,
                &[winner.outbound_change, tail_a11.outbound_change],
            );
            assert!(room
                .runtime()
                .graph()
                .quarantined()
                .contains(&loser.change_id));

            // 5. Mixed batch where `non_rebuilding_change_a` promotes FIRST without rebuild
            // (`non_rebuilding_change_a.change_id < fork_winner_b.change_id`) and `fork_winner_b`
            // triggers `replace_with_rebuild` SECOND in the same `submit_changes` batch.
            let mut a13_base = DocumentRuntime::new(document_id, scope_id, actor(13));
            let fork_root2 = a13_base
                .transact(TransactionMetadata::default(), &[Command::CreateRootText])
                .unwrap();
            let fork_text2 = root_text_id(&fork_root2);
            assert_submit_matches_oracle(
                &mut room,
                &mut oracle,
                std::slice::from_ref(&fork_root2.outbound_change),
            );

            // Pick two divergent sequence-2 changes on actor(13) where `fork_winner_b` has plenty
            // of lower-ChangeId headroom (`first_byte >= 0x40`) and `fork_winner_b < loser2`.
            let mut fork_candidates = Vec::new();
            for attempt in 0..64u32 {
                let mut candidate_rt = a13_base.clone();
                let candidate = candidate_rt
                    .transact(
                        TransactionMetadata::default(),
                        &[Command::InsertText {
                            text_id: fork_text2,
                            scalar_index: 0,
                            text: format!("fork-v2-{attempt}"),
                        }],
                    )
                    .unwrap();
                fork_candidates.push(candidate);
            }
            fork_candidates.sort_by_key(|c| c.change_id);
            let loser2 = fork_candidates.pop().unwrap();
            let fork_winner_b = fork_candidates
                .into_iter()
                .rfind(|c| c.change_id < loser2.change_id)
                .unwrap();
            assert!(fork_winner_b.change_id < loser2.change_id);

            assert_submit_matches_oracle(
                &mut room,
                &mut oracle,
                std::slice::from_ref(&loser2.outbound_change),
            );

            // Pick a non-rebuilding change on `a11` (creating & attaching a paragraph so placement
            // fork and kernel layers are populated) whose ChangeId sorts strictly before
            // `fork_winner_b.change_id`, ensuring `submitted.values()` promotes it FIRST!
            let non_rebuilding_change_a = (0..256u32)
                .find_map(|attempt| {
                    let mut candidate_tx = a11.clone();
                    let create_p_tx =
                        create_text_block_command(&candidate_tx, TextBlockKind::Paragraph).unwrap();
                    let handle = candidate_tx
                        .begin_transaction(TransactionMetadata {
                            origin: format!("promo-tx-{attempt}"),
                            ..TransactionMetadata::default()
                        })
                        .unwrap();
                    let created_step = candidate_tx.execute(handle, create_p_tx).unwrap();
                    let step_comp_id =
                        collab_runtime::sugar::created_component(&created_step.created).unwrap();
                    candidate_tx
                        .execute(
                            handle,
                            Command::AttachComponent {
                                component_id: step_comp_id,
                                target: PlacementTarget::ScopeRoot,
                                before: BlockRef::Component(quote_id),
                                after: BlockRef::End,
                            },
                        )
                        .unwrap();
                    let committed = candidate_tx.commit(handle).unwrap();
                    if committed.change_id < fork_winner_b.change_id {
                        a11 = candidate_tx;
                        return Some(committed);
                    }
                    None
                })
                .expect("must find non_rebuilding_change_a with ChangeId < fork_winner_b");
            assert!(non_rebuilding_change_a.change_id < fork_winner_b.change_id);

            let mixed_submitted = room
                .submit_changes(&[
                    non_rebuilding_change_a.outbound_change.clone(),
                    fork_winner_b.outbound_change.clone(),
                ])
                .unwrap();
            let applied_b = oracle.apply_change(&fork_winner_b.outbound_change).unwrap();
            let applied_a = oracle
                .apply_change(&non_rebuilding_change_a.outbound_change)
                .unwrap();
            let mut expected_mixed_patches = applied_b.patches;
            expected_mixed_patches.extend(applied_a.patches);
            assert_eq!(
                Patch::encode_list_v1(&mixed_submitted.patches).unwrap(),
                Patch::encode_list_v1(&expected_mixed_patches).unwrap(),
            );
            assert_eq!(mixed_submitted.patches, expected_mixed_patches);
            assert_eq!(mixed_submitted.state_hash, oracle.state_hash().unwrap());
            assert!(room
                .runtime()
                .graph()
                .quarantined()
                .contains(&loser2.change_id));

            let _ = host_tx_bytes(&[Command::CreateRootText]);
        }

        #[test]
        fn open_thin_session_excluding_skips_excluded_live_embedded_actors() {
            let mut room = RelayRoom::recover(
                MemoryProvider::default(),
                document(209),
                scope(209),
                actor(250),
                RelayRoomConfig::default(),
            )
            .unwrap();
            let mut probe = room.clone();
            let first_candidate = probe.open_thin_session().unwrap().actor_id;

            let opened = room
                .open_thin_session_excluding(|candidate| candidate == first_candidate)
                .unwrap();
            assert_ne!(opened.actor_id, first_candidate);
            assert!(room.has_thin_session(opened.actor_id));
            assert!(!room.has_thin_session(first_candidate));
        }

        #[test]
        fn relay_room_replays_recorded_host_defined_block_and_read_scenarios_byte_for_byte() {
            let goldens_raw =
                include_str!("../../../../tests/conformance/vectors/host-command-goldens.json");
            let goldens = JsonParser::parse(goldens_raw);

            let scenarios = goldens.get("scenarios").unwrap().as_array().unwrap();
            let read_scenarios = goldens.get("read_scenarios").unwrap().as_array().unwrap();
            assert_eq!(scenarios.len(), 1);
            assert_eq!(read_scenarios.len(), 2);

            let mut total_reads = 0usize;
            for scenario in scenarios.iter().chain(read_scenarios.iter()) {
                let id = scenario.get("id").unwrap().as_str().unwrap();
                let scenario_actor =
                    actor_from_hex(scenario.get("actor_id_hex").unwrap().as_str().unwrap());

                let mut room = RelayRoom::recover(
                    MemoryProvider::default(),
                    DocumentId::default(),
                    ScopeId::default(),
                    actor(250),
                    RelayRoomConfig::default(),
                )
                .unwrap();
                let opened = room
                    .open_thin_session_with_actor_for_test(scenario_actor)
                    .unwrap();
                assert_eq!(opened.actor_id, scenario_actor);

                for step in scenario.get("steps").unwrap().as_array().unwrap() {
                    let step_id = step.get("id").unwrap().as_str().unwrap();
                    let expected_hash = step.get("kernel_state_hash").unwrap().as_str().unwrap();

                    if let Some(remote_hex) = step.get("remote_change_cbor_hex") {
                        let remote_bytes = hex_bytes(remote_hex.as_str().unwrap());
                        let submitted = room.submit_changes(&[remote_bytes]).unwrap();
                        assert_eq!(
                            submitted.state_hash.to_hex(),
                            expected_hash,
                            "{id}/{step_id}: remote state hash"
                        );
                        continue;
                    }

                    let cmd_bytes =
                        hex_bytes(step.get("host_command_cbor_hex").unwrap().as_str().unwrap());
                    let expected_created = hex_bytes(
                        step.get("created_identities_cbor_hex")
                            .unwrap()
                            .as_str()
                            .unwrap(),
                    );
                    let expected_change = hex_bytes(
                        step.get("outbound_change_cbor_hex")
                            .unwrap()
                            .as_str()
                            .unwrap(),
                    );

                    let res = room
                        .execute_thin_command(scenario_actor, &cmd_bytes, true, None)
                        .unwrap_or_else(|err| panic!("{id}/{step_id}: {err:?}"));
                    assert_eq!(
                        res.created_cbor, expected_created,
                        "{id}/{step_id}: created_cbor"
                    );
                    assert_eq!(
                        res.fanout_changes,
                        vec![expected_change],
                        "{id}/{step_id}: outbound_change"
                    );
                    assert_eq!(
                        res.state_hash.to_hex(),
                        expected_hash,
                        "{id}/{step_id}: state_hash"
                    );
                }

                let final_hash = scenario.get("kernel_state_hash").unwrap().as_str().unwrap();
                assert_eq!(
                    room.state_hash().unwrap().to_hex(),
                    final_hash,
                    "{id}: final"
                );

                if let Some(expected_reg_hex) = scenario.get("registry_keys_cbor_hex") {
                    let reg = room.thin_registry_keys(scenario_actor).unwrap();
                    assert_eq!(reg.state_hash.to_hex(), final_hash, "{id}: reg state_hash");
                    assert_eq!(
                        reg.view_cbor,
                        hex_bytes(expected_reg_hex.as_str().unwrap()),
                        "{id}: registry_keys_cbor"
                    );
                }

                let reads = scenario.get("reads").unwrap().as_array().unwrap();
                for read in reads {
                    let read_id = read.get("id").unwrap().as_str().unwrap();
                    let query = hex_bytes(read.get("query_cbor_hex").unwrap().as_str().unwrap());
                    let expected_view =
                        hex_bytes(read.get("view_cbor_hex").unwrap().as_str().unwrap());
                    let actual = room
                        .thin_read(scenario_actor, &query)
                        .unwrap_or_else(|err| panic!("{id}/{read_id}: {err:?}"));
                    assert_eq!(
                        actual.state_hash.to_hex(),
                        final_hash,
                        "{id}/{read_id}: read state_hash"
                    );
                    assert_eq!(actual.view_cbor, expected_view, "{id}/{read_id}: view_cbor");
                    total_reads += 1;
                }
            }
            assert_eq!(total_reads, 10 + 9 + 15);
        }

        #[test]
        fn map_thin_runtime_error_maps_frontier_heads_to_budget_exceeded() {
            let err = CollabError::limit_exceeded(collab_types::LimitKind::FrontierHeads, 257, 256);
            assert!(matches!(
                map_thin_runtime_error(err.clone()),
                RelayError::BudgetExceeded { error } if error == err
            ));
        }
    }

    #[test]
    fn relay_room_recovers_from_corrupt_snapshot_via_full_log_and_heals_next_snapshot() {
        let document_id = document(160);
        let scope_id = scope(161);
        let text_id = author_root_text();
        let (author_3, _) = author_changes(document_id, scope_id, 3);
        let (author_5, all_changes) = author_changes(document_id, scope_id, 5);
        let cadence = RelayRoomConfig {
            snapshot_every_changes: 2,
            ..RelayRoomConfig::default()
        };

        for (mode_idx, expected_healed_gen) in [(0usize, 2u64), (1, 2), (2, 1)] {
            let root = temp_relay_dir(&format!("corrupt-snapshot-{mode_idx}"));
            {
                let provider = FileSystemProvider::open(&root).unwrap();
                let mut room =
                    RelayRoom::recover(provider, document_id, scope_id, actor(162), cadence)
                        .unwrap();
                assert!(!room.recovered_from_corrupt_snapshot());
                for change in &all_changes[..3] {
                    room.submit_changes(std::slice::from_ref(change)).unwrap();
                }
                assert_eq!(room.snapshot_generation(), 1);
            }

            let snapshots_dir = root
                .join(document_id.to_hex())
                .join(scope_id.to_hex())
                .join("snapshots");
            let blob_path = snapshots_dir.join("1.bin");
            let meta_path = snapshots_dir.join("latest.meta");

            match mode_idx {
                0 => {
                    // Mode 1: flip a byte in 1.bin -> SnapshotChecksumMismatch.
                    let mut bytes = std::fs::read(&blob_path).unwrap();
                    bytes[0] ^= 0xff;
                    std::fs::write(&blob_path, bytes).unwrap();
                }
                1 => {
                    // Mode 2: non-snapshot bytes with valid checksum -> Snapshot::decode_canonical fails.
                    let garbage = b"valid-checksum-but-not-snapshot-cbor";
                    let hash = collab_provider::compute_snapshot_blob_hash(
                        collab_snapshot::SNAPSHOT_FORMAT_VERSION,
                        garbage,
                    );
                    std::fs::write(&blob_path, garbage).unwrap();
                    let meta = std::fs::read_to_string(&meta_path).unwrap();
                    let rewritten = meta
                        .lines()
                        .map(|line| {
                            if line.starts_with("checksum\t") {
                                format!("checksum\t{}", hash.to_hex())
                            } else {
                                line.to_owned()
                            }
                        })
                        .collect::<Vec<_>>()
                        .join("\n")
                        + "\n";
                    std::fs::write(&meta_path, rewritten).unwrap();
                }
                _ => {
                    // Mode 3: corrupt latest.meta -> ProviderError::CorruptStore.
                    std::fs::write(&meta_path, b"corrupt-latest-meta\n").unwrap();
                }
            }

            let reopened_provider = FileSystemProvider::open(&root).unwrap();
            let mut recovered = RelayRoom::recover(
                reopened_provider,
                document_id,
                scope_id,
                actor(163),
                cadence,
            )
            .unwrap();
            assert!(recovered.recovered_from_corrupt_snapshot());
            assert_eq!(
                recovered.state_hash().unwrap(),
                author_3.state_hash().unwrap()
            );
            assert_eq!(recovered.runtime().visible_text(text_id), "xxx");

            // Submit 2 more changes to trigger the next cadence snapshot and heal the store.
            let fourth = recovered
                .submit_changes(std::slice::from_ref(&all_changes[3]))
                .unwrap();
            assert_eq!(fourth.snapshot_write, None);
            let fifth = recovered
                .submit_changes(std::slice::from_ref(&all_changes[4]))
                .unwrap();
            assert_eq!(
                fifth.snapshot_write,
                Some(SnapshotWriteOutcome::Persisted {
                    generation: expected_healed_gen,
                })
            );
            drop(recovered);

            let healed_provider = FileSystemProvider::open(&root).unwrap();
            let healed =
                RelayRoom::recover(healed_provider, document_id, scope_id, actor(164), cadence)
                    .unwrap();
            assert!(!healed.recovered_from_corrupt_snapshot());
            assert_eq!(healed.snapshot_generation(), expected_healed_gen);
            assert_eq!(healed.state_hash().unwrap(), author_5.state_hash().unwrap());
            assert_eq!(healed.runtime().visible_text(text_id), "xxxxx");

            let _ = std::fs::remove_dir_all(root);
        }
    }

    #[test]
    fn relay_room_recovers_from_snapshot_metadata_and_cursor_mismatch_via_full_log() {
        let document_id = document(165);
        let scope_id = scope(166);
        let text_id = author_root_text();
        let (author_3, _) = author_changes(document_id, scope_id, 3);
        let (author_5, all_changes) = author_changes(document_id, scope_id, 5);
        let cadence = RelayRoomConfig {
            snapshot_every_changes: 2,
            ..RelayRoomConfig::default()
        };

        for mode_idx in 0..5usize {
            let root = temp_relay_dir(&format!("snapshot-meta-mismatch-{mode_idx}"));
            {
                let provider = FileSystemProvider::open(&root).unwrap();
                let mut room =
                    RelayRoom::recover(provider, document_id, scope_id, actor(167), cadence)
                        .unwrap();
                assert!(!room.recovered_from_corrupt_snapshot());
                for change in &all_changes[..3] {
                    room.submit_changes(std::slice::from_ref(change)).unwrap();
                }
                assert_eq!(room.snapshot_generation(), 1);
            }

            let snapshots_dir = root
                .join(document_id.to_hex())
                .join(scope_id.to_hex())
                .join("snapshots");
            let blob_path = snapshots_dir.join("1.bin");
            let meta_path = snapshots_dir.join("latest.meta");
            let blob_bytes = std::fs::read(&blob_path).unwrap();
            let meta = std::fs::read_to_string(&meta_path).unwrap();

            let rewritten = match mode_idx {
                0 => {
                    // Valid v4 blob with mismatched format_version metadata and
                    // matching checksum under that mismatched format_version.
                    let wrong_ver: u16 = collab_snapshot::SNAPSHOT_FORMAT_VERSION + 1;
                    let hash = collab_provider::compute_snapshot_blob_hash(wrong_ver, &blob_bytes);
                    meta.lines()
                        .map(|line| {
                            if line.starts_with("format_version\t") {
                                format!("format_version\t{wrong_ver}")
                            } else if line.starts_with("checksum\t") {
                                format!("checksum\t{}", hash.to_hex())
                            } else {
                                line.to_owned()
                            }
                        })
                        .collect::<Vec<_>>()
                        .join("\n")
                        + "\n"
                }
                1 => {
                    // Valid v4 blob + checksum, mismatched canonical_state_epoch metadata.
                    let wrong_epoch: u16 = collab_snapshot::CANONICAL_STATE_EPOCH + 1;
                    meta.lines()
                        .map(|line| {
                            if line.starts_with("canonical_state_epoch\t") {
                                format!("canonical_state_epoch\t{wrong_epoch}")
                            } else {
                                line.to_owned()
                            }
                        })
                        .collect::<Vec<_>>()
                        .join("\n")
                        + "\n"
                }
                2 => {
                    // Valid v4 blob + checksum, mismatched actor_max metadata.
                    meta.lines()
                        .map(|line| {
                            if let Some(rest) = line.strip_prefix("actor\t") {
                                let actor_hex = rest.split('\t').next().unwrap();
                                format!("actor\t{actor_hex}\t99")
                            } else {
                                line.to_owned()
                            }
                        })
                        .collect::<Vec<_>>()
                        .join("\n")
                        + "\n"
                }
                3 => {
                    // Valid v4 blob + checksum, mismatched heads metadata.
                    let bogus_head = ChangeId::from_bytes([0xee; 32]).to_hex();
                    meta.lines()
                        .map(|line| {
                            if line.starts_with("head\t") {
                                format!("head\t{bogus_head}")
                            } else {
                                line.to_owned()
                            }
                        })
                        .collect::<Vec<_>>()
                        .join("\n")
                        + "\n"
                }
                _ => {
                    // Valid v4 blob + checksum + version metadata, but ingest_cursor
                    // is ahead of the provider's latest stored cursor (3).
                    meta.lines()
                        .map(|line| {
                            if line.starts_with("ingest_cursor\t") {
                                "ingest_cursor\t4".to_owned()
                            } else {
                                line.to_owned()
                            }
                        })
                        .collect::<Vec<_>>()
                        .join("\n")
                        + "\n"
                }
            };
            std::fs::write(&meta_path, rewritten).unwrap();

            let reopened_provider = FileSystemProvider::open(&root).unwrap();
            let mut recovered = RelayRoom::recover(
                reopened_provider,
                document_id,
                scope_id,
                actor(168),
                cadence,
            )
            .unwrap();
            assert!(
                recovered.recovered_from_corrupt_snapshot(),
                "mode {mode_idx} must fall back to full-log replay"
            );
            assert_eq!(recovered.snapshot_generation(), 1, "mode {mode_idx}");
            assert_eq!(recovered.recovered_cursor(), Some(3), "mode {mode_idx}");
            assert_eq!(
                recovered.state_hash().unwrap(),
                author_3.state_hash().unwrap(),
                "mode {mode_idx}"
            );
            assert_eq!(
                recovered.runtime().visible_text(text_id),
                "xxx",
                "mode {mode_idx}"
            );

            // Submitting 2 more changes triggers generation 2 and heals the store.
            let fourth = recovered
                .submit_changes(std::slice::from_ref(&all_changes[3]))
                .unwrap();
            assert_eq!(fourth.snapshot_write, None);
            let fifth = recovered
                .submit_changes(std::slice::from_ref(&all_changes[4]))
                .unwrap();
            assert_eq!(
                fifth.snapshot_write,
                Some(SnapshotWriteOutcome::Persisted { generation: 2 })
            );
            drop(recovered);

            let healed_provider = FileSystemProvider::open(&root).unwrap();
            let healed =
                RelayRoom::recover(healed_provider, document_id, scope_id, actor(169), cadence)
                    .unwrap();
            assert!(!healed.recovered_from_corrupt_snapshot(), "mode {mode_idx}");
            assert_eq!(healed.snapshot_generation(), 2, "mode {mode_idx}");
            assert_eq!(
                healed.state_hash().unwrap(),
                author_5.state_hash().unwrap(),
                "mode {mode_idx}"
            );
            assert_eq!(
                healed.runtime().visible_text(text_id),
                "xxxxx",
                "mode {mode_idx}"
            );
            drop(healed);

            let _ = std::fs::remove_dir_all(root);
        }
    }

    #[test]
    fn submit_changes_deferred_skips_state_hash_and_patches_without_thin_sessions_and_persists_outside_lock(
    ) {
        let document_id = document(170);
        let scope_id = scope(170);
        let provider = MemoryProvider::default();
        let config = RelayRoomConfig {
            recovery_page_limit: 16,
            snapshot_every_changes: 2,
            compact_after_snapshot: true,
            refuse_conflicting_definitions: false,
            ..RelayRoomConfig::default()
        };
        let mut room =
            RelayRoom::recover(provider.clone(), document_id, scope_id, actor(170), config)
                .unwrap();

        let mut author = DocumentRuntime::new(document_id, scope_id, actor(171));
        let c1 = author.seed_root_text("hello").unwrap();
        let text_id = root_text_id(&c1);
        let c2 = author
            .transact(
                collab_types::TransactionMetadata::default(),
                &[collab_types::Command::InsertText {
                    text_id,
                    scalar_index: 5,
                    text: " world".into(),
                }],
            )
            .unwrap();
        let c3 = author
            .transact(
                collab_types::TransactionMetadata::default(),
                &[collab_types::Command::InsertText {
                    text_id,
                    scalar_index: 11,
                    text: "!".into(),
                }],
            )
            .unwrap();

        let res1: DeferredSubmitResult = room
            .submit_changes_deferred(std::slice::from_ref(&c1.outbound_change))
            .unwrap();
        assert!(res1.thin_state_snapshot.is_none());
        assert!(res1.patches.is_empty());
        assert!(res1.pending_snapshot.is_none());
        assert!(!room.runtime().has_cached_snapshot());

        let res2 = room
            .submit_changes_deferred(std::slice::from_ref(&c2.outbound_change))
            .unwrap();
        assert!(res2.thin_state_snapshot.is_none());
        assert!(res2.patches.is_empty());
        assert!(!room.runtime().has_cached_snapshot());
        let pending: PendingSnapshotWrite = res2
            .pending_snapshot
            .expect("crossing snapshot_every_changes captures PendingSnapshotWrite");

        // Submit c3 BEFORE pending snapshot finishes persisting; c3 joins the live accepted tail.
        let res3 = room
            .submit_changes_deferred(std::slice::from_ref(&c3.outbound_change))
            .unwrap();
        assert!(res3.pending_snapshot.is_none());

        let persist_result = pending.persist(&provider);
        assert!(matches!(
            persist_result,
            SnapshotPersistResult::Persisted { generation: 1 }
        ));
        let outcome = room.complete_snapshot_write(pending, persist_result);
        assert_eq!(outcome, SnapshotWriteOutcome::Persisted { generation: 1 });

        assert!(!room
            .runtime()
            .graph()
            .accepted()
            .contains_key(&c1.change_id));
        assert!(!room
            .runtime()
            .graph()
            .accepted()
            .contains_key(&c2.change_id));
        assert!(room
            .runtime()
            .graph()
            .accepted()
            .contains_key(&c3.change_id));
        assert_eq!(room.runtime().visible_text(text_id), "hello world!");
        assert_eq!(room.state_hash().unwrap(), author.state_hash().unwrap());
    }

    #[derive(Clone, Default)]
    struct FailOnceSealProvider {
        inner: MemoryProvider,
        fail_seal: Arc<std::sync::atomic::AtomicBool>,
    }

    impl DurableDocumentStore for FailOnceSealProvider {
        fn append_batch(
            &self,
            document_id: DocumentId,
            scope_id: ScopeId,
            changes: &[Vec<u8>],
        ) -> collab_provider::ProviderResult<AppendReceipt> {
            self.inner.append_batch(document_id, scope_id, changes)
        }

        fn append_validated_batch(
            &self,
            document_id: DocumentId,
            scope_id: ScopeId,
            changes: &[Arc<ChangeRecord>],
        ) -> collab_provider::ProviderResult<AppendReceipt> {
            self.inner
                .append_validated_batch(document_id, scope_id, changes)
        }

        fn load_actor_range(
            &self,
            document_id: DocumentId,
            scope_id: ScopeId,
            actor_id: ActorId,
            start_sequence: u64,
            end_sequence: u64,
        ) -> collab_provider::ProviderResult<collab_provider::ChangePage> {
            self.inner.load_actor_range(
                document_id,
                scope_id,
                actor_id,
                start_sequence,
                end_sequence,
            )
        }

        fn load_by_ids(
            &self,
            document_id: DocumentId,
            scope_id: ScopeId,
            change_ids: &[ChangeId],
        ) -> collab_provider::ProviderResult<Vec<collab_provider::StoredChange>> {
            self.inner.load_by_ids(document_id, scope_id, change_ids)
        }

        fn load_after_cursor(
            &self,
            document_id: DocumentId,
            scope_id: ScopeId,
            cursor: Option<u64>,
            limit: usize,
        ) -> collab_provider::ProviderResult<collab_provider::ChangePage> {
            self.inner
                .load_after_cursor(document_id, scope_id, cursor, limit)
        }

        fn latest_ingest_cursor(
            &self,
            document_id: DocumentId,
            scope_id: ScopeId,
        ) -> collab_provider::ProviderResult<Option<u64>> {
            self.inner.latest_ingest_cursor(document_id, scope_id)
        }

        fn read_latest_snapshot(
            &self,
            document_id: DocumentId,
            scope_id: ScopeId,
        ) -> collab_provider::ProviderResult<Option<collab_provider::SnapshotRecord>> {
            self.inner.read_latest_snapshot(document_id, scope_id)
        }

        fn compare_and_swap_snapshot(
            &self,
            document_id: DocumentId,
            scope_id: ScopeId,
            expected_generation: u64,
            snapshot: collab_provider::SnapshotRecord,
        ) -> collab_provider::ProviderResult<bool> {
            self.inner.compare_and_swap_snapshot(
                document_id,
                scope_id,
                expected_generation,
                snapshot,
            )
        }

        fn read_scope_lineage(
            &self,
            document_id: DocumentId,
            scope_id: ScopeId,
        ) -> collab_provider::ProviderResult<collab_provider::ScopeLineage> {
            self.inner.read_scope_lineage(document_id, scope_id)
        }

        fn record_scope_predecessor(
            &self,
            record: collab_provider::ScopePredecessorRecord,
        ) -> collab_provider::ProviderResult<()> {
            self.inner.record_scope_predecessor(record)
        }

        fn seal_scope(
            &self,
            record: collab_provider::ScopeSealRecord,
        ) -> collab_provider::ProviderResult<()> {
            if self.fail_seal.load(std::sync::atomic::Ordering::SeqCst) {
                return Err(ProviderError::Io("injected seal_scope failure".into()));
            }
            self.inner.seal_scope(record)
        }

        fn list_scopes(
            &self,
            document_id: DocumentId,
        ) -> collab_provider::ProviderResult<Vec<ScopeId>> {
            self.inner.list_scopes(document_id)
        }

        fn health_check(&self) -> collab_provider::ProviderResult<collab_provider::ProviderHealth> {
            self.inner.health_check()
        }
    }

    #[test]
    fn seal_policy_gates_premature_sealing_and_allows_critical90_refusal_and_anytime() {
        let doc_1 = document(201);
        let scope_1 = scope(201);
        let doc_2 = document(202);
        let scope_2 = scope(202);

        // 1. Default TriggeredByLimit rejects premature sealing on healthy room.
        {
            let provider = MemoryProvider::default();
            let mut room = RelayRoom::recover(
                provider,
                doc_1,
                scope_1,
                actor(250),
                RelayRoomConfig::default(),
            )
            .unwrap();
            assert_eq!(room.config().seal_policy, SealPolicy::TriggeredByLimit);
            assert!(matches!(
                room.seal_and_seed_successor(doc_2, scope_2),
                Err(RelayError::SealNotAllowed { .. })
            ));
            assert_eq!(room.plan_reapply_changes(&[]), Err(RelayError::NotSealed));
            assert_eq!(room.plan_reapply_commands(&[]), Err(RelayError::NotSealed));
        }

        // 2. Critical90 threshold (>= 90% of budget, before refusal) unlocks sealing.
        {
            let _lowered = budget_override(Budgets {
                live_components: 10,
                ..Budgets::HARD
            });
            let provider = MemoryProvider::default();
            let mut room = RelayRoom::recover(
                provider.clone(),
                doc_1,
                scope_1,
                actor(250),
                RelayRoomConfig::default(),
            )
            .unwrap();
            let mut author = DocumentRuntime::new(doc_1, scope_1, actor(180));
            for idx in 0..9 {
                let (change, _) = create_dataset(&mut author);
                room.submit_changes(std::slice::from_ref(&change)).unwrap();
                if idx < 8 {
                    assert!(matches!(
                        room.seal_and_seed_successor(doc_2, scope_2),
                        Err(RelayError::SealNotAllowed { .. })
                    ));
                }
            }
            let lineage = room.seal_and_seed_successor(doc_2, scope_2).unwrap();
            assert!(lineage.seal.is_some());
        }

        // 3. BudgetExceeded refusal (even while room stays < 90%, e.g. 1 of 2 live_components
        //    followed by a 2-component batch that would jump to 3 > 2) sets had_budget_refusal and unlocks sealing.
        {
            let mut author = DocumentRuntime::new(doc_1, scope_1, actor(181));
            let _lowered = budget_override(Budgets {
                live_components: 2,
                ..Budgets::HARD
            });
            let provider = MemoryProvider::default();
            let mut room = RelayRoom::recover(
                provider,
                doc_1,
                scope_1,
                actor(250),
                RelayRoomConfig::default(),
            )
            .unwrap();
            let (first, _) = create_dataset(&mut author);
            room.submit_changes(std::slice::from_ref(&first)).unwrap();
            // 1 of 2 is 50% (< 90%), so premature seal is still refused:
            assert!(matches!(
                room.seal_and_seed_successor(doc_2, scope_2),
                Err(RelayError::SealNotAllowed { .. })
            ));
            // Submit a single transaction creating 2 datasets (total 3 > 2) -> BudgetExceeded!
            let c_a =
                collab_runtime::sugar::create_dataset_command(&author, &dataset_fields()).unwrap();
            let c_b =
                collab_runtime::sugar::create_dataset_command(&author, &dataset_fields()).unwrap();
            let over = authored(&mut author, &[c_a, c_b]);
            assert!(matches!(
                room.submit_changes(std::slice::from_ref(&over)),
                Err(RelayError::BudgetExceeded { .. })
            ));
            // Now had_budget_refusal is true, so sealing succeeds!
            let lineage = room.seal_and_seed_successor(doc_2, scope_2).unwrap();
            assert_eq!(lineage.seal.as_ref().unwrap().successor_document_id, doc_2);
        }

        // 4. SealPolicy::Anytime allows explicit sealing immediately.
        {
            let provider = MemoryProvider::default();
            let mut room = RelayRoom::recover(
                provider,
                doc_1,
                scope_1,
                actor(250),
                RelayRoomConfig {
                    seal_policy: SealPolicy::Anytime,
                    ..RelayRoomConfig::default()
                },
            )
            .unwrap();
            let lineage = room.seal_and_seed_successor(doc_2, scope_2).unwrap();
            assert!(lineage.seal.is_some());
        }
    }

    #[test]
    fn seal_and_seed_successor_persists_successor_before_sealing_recovers_and_executes_reapply_plans(
    ) {
        let doc_1 = document(210);
        let scope_1 = scope(210);
        let doc_2 = document(211);
        let scope_2 = scope(211);
        let doc_3 = document(212);

        let provider = FailOnceSealProvider::default();
        provider
            .fail_seal
            .store(true, std::sync::atomic::Ordering::SeqCst);

        let mut room_1 = RelayRoom::recover(
            provider.clone(),
            doc_1,
            scope_1,
            actor(250),
            RelayRoomConfig {
                seal_policy: SealPolicy::Anytime,
                ..RelayRoomConfig::default()
            },
        )
        .unwrap();

        let mut author_a = DocumentRuntime::new(doc_1, scope_1, actor(190));
        let seed_commit = author_a.seed_root_text("Hello world").unwrap();
        let old_text_id = root_text_id(&seed_commit);
        room_1
            .submit_changes(std::slice::from_ref(&seed_commit.outbound_change))
            .unwrap();

        // Self-seal rejected; non-empty target rejected without touching predecessor.
        assert_eq!(
            room_1.seal_and_seed_successor(doc_1, scope_1),
            Err(RelayError::InvalidChange(CollabError::InvalidRange))
        );
        let occupied = small_change(doc_3, scope_2, 191);
        provider
            .append_batch(doc_3, scope_2, std::slice::from_ref(&occupied))
            .unwrap();
        assert!(matches!(
            room_1.seal_and_seed_successor(doc_3, scope_2),
            Err(RelayError::PolicyRefused {
                code: "Rejected",
                ..
            })
        ));

        // Crash simulation: fail at Step C (seal_scope). Successor MUST already have
        // predecessor lineage, seeded changes, and generation-1 snapshot, while predecessor
        // remains unsealed!
        assert!(matches!(
            room_1.seal_and_seed_successor(doc_2, scope_2),
            Err(RelayError::Provider(ProviderError::Io(_)))
        ));
        assert!(room_1.lineage().seal.is_none());
        let succ_lineage = provider.read_scope_lineage(doc_2, scope_2).unwrap();
        assert_eq!(
            succ_lineage
                .predecessor
                .as_ref()
                .unwrap()
                .predecessor_document_id,
            doc_1
        );
        assert_eq!(
            provider.latest_snapshot_generation(doc_2, scope_2).unwrap(),
            Some(1)
        );
        assert!(provider
            .read_scope_lineage(doc_1, scope_1)
            .unwrap()
            .seal
            .is_none());

        // Clear fault and retry: idempotently heals and completes sealing!
        provider
            .fail_seal
            .store(false, std::sync::atomic::Ordering::SeqCst);
        let sealed_lineage = room_1.seal_and_seed_successor(doc_2, scope_2).unwrap();
        let seal_rec = sealed_lineage.seal.clone().unwrap();
        assert_eq!(seal_rec.sealed_ingest_cursor, 1);
        assert_eq!(seal_rec.successor_document_id, doc_2);
        assert_eq!(seal_rec.successor_scope_id, scope_2);

        // Idempotent repeat returns same lineage; different target returns DocumentSealed.
        assert_eq!(
            room_1.seal_and_seed_successor(doc_2, scope_2).unwrap(),
            sealed_lineage
        );
        assert_eq!(
            room_1.seal_and_seed_successor(doc_3, scope_1),
            Err(RelayError::DocumentSealed {
                seal: Box::new(seal_rec.clone()),
            })
        );

        // Recover sealed room_1 and verify all mutations fail with DocumentSealed while
        // catch-up, thin open/read/registry_keys, lineage, and plan_reapply_* work!
        let mut recovered_1 = RelayRoom::recover(
            provider.inner.clone(),
            doc_1,
            scope_1,
            actor(251),
            RelayRoomConfig::default(),
        )
        .unwrap();
        assert_eq!(recovered_1.lineage(), &sealed_lineage);

        // Author refused change (insert " brave" after "Hello") and refused command (insert "!" at end).
        let refused_change = author_a
            .transact(
                TransactionMetadata::default(),
                &[Command::InsertText {
                    text_id: old_text_id,
                    scalar_index: 5,
                    text: " brave".into(),
                }],
            )
            .unwrap()
            .outbound_change;
        let refused_cmd_cbor = collab_history::encode_host_step(&Command::InsertText {
            text_id: old_text_id,
            scalar_index: 11,
            text: "!".into(),
        })
        .unwrap();

        assert_eq!(
            recovered_1.submit_changes(std::slice::from_ref(&refused_change)),
            Err(RelayError::DocumentSealed {
                seal: Box::new(seal_rec.clone()),
            })
        );
        let thin_on_sealed = recovered_1.open_thin_session().unwrap();
        assert_eq!(
            recovered_1
                .execute_thin_command(thin_on_sealed.actor_id, &refused_cmd_cbor, true, None)
                .unwrap_err(),
            RelayError::DocumentSealed {
                seal: Box::new(seal_rec.clone()),
            }
        );
        assert_eq!(
            recovered_1.thin_undo(thin_on_sealed.actor_id).unwrap_err(),
            RelayError::DocumentSealed {
                seal: Box::new(seal_rec.clone()),
            }
        );
        assert_eq!(
            recovered_1.thin_redo(thin_on_sealed.actor_id).unwrap_err(),
            RelayError::DocumentSealed {
                seal: Box::new(seal_rec.clone()),
            }
        );
        assert_eq!(
            recovered_1
                .thin_close_undo_group(thin_on_sealed.actor_id)
                .unwrap_err(),
            RelayError::DocumentSealed {
                seal: Box::new(seal_rec.clone()),
            }
        );

        // Reads & catch-up anchor still work on sealed room:
        let anchor = recovered_1.capture_catch_up_anchor(&[], &[]);
        assert_eq!(anchor.room_cursor, Some(1));
        let query_cbor =
            collab_history::encode_read_query(&collab_history::ReadQuery::RootTexts).unwrap();
        let read_res = recovered_1
            .thin_read(thin_on_sealed.actor_id, &query_cbor)
            .unwrap();
        assert_eq!(read_res.state_hash, seal_rec.sealed_state_hash);
        assert!(recovered_1
            .thin_registry_keys(thin_on_sealed.actor_id)
            .is_ok());

        // Plan reapplication for both refused ChangeBody and refused HostCommand!
        let change_plan_cbor = recovered_1
            .plan_reapply_changes(std::slice::from_ref(&refused_change))
            .unwrap();
        let cmd_plan_cbor = recovered_1
            .plan_reapply_commands(std::slice::from_ref(&refused_cmd_cbor))
            .unwrap();

        // Recover successor room_2 (verifying O(1) snapshot generation 1 + predecessor lineage)
        // and execute both reapply plans with concurrent peer edit + thin undo/redo!
        let mut room_2 = RelayRoom::recover(
            provider.inner.clone(),
            doc_2,
            scope_2,
            actor(252),
            RelayRoomConfig::default(),
        )
        .unwrap();
        assert_eq!(room_2.snapshot_generation(), 1);
        assert_eq!(
            room_2
                .lineage()
                .predecessor
                .as_ref()
                .unwrap()
                .predecessor_state_hash,
            seal_rec.sealed_state_hash
        );

        let seed_actor = collab_runtime::derive_successor_seed_actor(
            doc_1,
            scope_1,
            seal_rec.sealed_state_hash,
            doc_2,
            scope_2,
        );
        let new_text_id =
            collab_history::root_text_id_for_create(OperationId::new(seed_actor, 1, 0).unwrap())
                .unwrap();
        assert_eq!(room_2.runtime().visible_text(new_text_id), "Hello world");

        // Concurrent peer prepends ">> " in successor BEFORE plans execute!
        let thin_peer = room_2.open_thin_session().unwrap();
        let prepend_cbor = collab_history::encode_host_step(&Command::InsertText {
            text_id: new_text_id,
            scalar_index: 0,
            text: ">> ".into(),
        })
        .unwrap();
        room_2
            .execute_thin_command(thin_peer.actor_id, &prepend_cbor, true, None)
            .unwrap();
        assert_eq!(room_2.runtime().visible_text(new_text_id), ">> Hello world");

        // Thin author opens session on room_2 and executes both reapply plans with undoable=true!
        let thin_author = room_2.open_thin_session().unwrap();
        let r_change_plan = room_2
            .execute_thin_reapply_plan(thin_author.actor_id, &change_plan_cbor, true, None)
            .unwrap();
        assert!(r_change_plan.change_id.is_some());
        assert!(r_change_plan.can_undo);
        assert!(!r_change_plan.fanout_changes.is_empty());
        assert_eq!(
            room_2.runtime().visible_text(new_text_id),
            ">> Hello brave world"
        );

        let r_cmd_plan = room_2
            .execute_thin_reapply_plan(thin_author.actor_id, &cmd_plan_cbor, true, None)
            .unwrap();
        assert!(r_cmd_plan.change_id.is_some());
        assert_eq!(
            room_2.runtime().visible_text(new_text_id),
            ">> Hello brave world!"
        );

        // Undo & redo of reapplied plan on successor thin session!
        let undone = room_2.thin_undo(thin_author.actor_id).unwrap();
        assert!(undone.can_redo);
        assert_eq!(
            room_2.runtime().visible_text(new_text_id),
            ">> Hello brave world"
        );
        let redone = room_2.thin_redo(thin_author.actor_id).unwrap();
        assert_eq!(redone.state_hash, room_2.state_hash().unwrap());
        assert_eq!(
            room_2.runtime().visible_text(new_text_id),
            ">> Hello brave world!"
        );

        // B2: 513-step plan where step 512 is out-of-range DeleteText [0, 10] on { step_index: 0, slot: 0 }
        // must fail with InvalidRange, persist 0 changes to provider, and leave room_2 + undo stack intact!
        let cursor_before_b2 = provider
            .load_after_cursor(doc_2, scope_2, None, usize::MAX)
            .unwrap()
            .next_cursor;
        let hash_before_b2 = room_2.state_hash().unwrap();
        let roots_before_b2 = room_2
            .runtime()
            .current_snapshot()
            .component_kernel()
            .root_texts()
            .count();
        let mut b2_steps: Vec<collab_history::ReapplyStep> = (0..512)
            .map(|_| collab_history::ReapplyStep::CreateRootText)
            .collect();
        b2_steps.push(collab_history::ReapplyStep::DeleteText {
            text: collab_history::ReapplyIdRef::Created {
                step_index: 0,
                slot: 0,
            },
            span: collab_history::ReapplyTextSpan {
                start: collab_history::ReapplyTextPos::Scalar(0),
                end: collab_history::ReapplyTextPos::Scalar(10),
            },
        });
        let b2_plan = collab_history::SuccessorReapplyPlan {
            plan_format_version: collab_history::SUCCESSOR_REAPPLY_PLAN_VERSION,
            predecessor_document_id: doc_1,
            predecessor_scope_id: scope_1,
            predecessor_state_hash: seal_rec.sealed_state_hash,
            successor_document_id: doc_2,
            successor_scope_id: scope_2,
            source_change_ids: Vec::new(),
            steps: b2_steps,
            skipped: Vec::new(),
        };
        let b2_plan_cbor = collab_history::encode_successor_reapply_plan(&b2_plan).unwrap();
        let b2_err = room_2
            .execute_thin_reapply_plan(thin_author.actor_id, &b2_plan_cbor, true, None)
            .unwrap_err();
        assert_eq!(
            b2_err,
            RelayError::CommandRejected(CollabError::InvalidRange)
        );
        assert!(provider
            .load_after_cursor(doc_2, scope_2, cursor_before_b2, usize::MAX)
            .unwrap()
            .records
            .is_empty());
        assert_eq!(room_2.state_hash().unwrap(), hash_before_b2);
        assert_eq!(
            room_2
                .runtime()
                .current_snapshot()
                .component_kernel()
                .root_texts()
                .count(),
            roots_before_b2
        );
        // Undo of the earlier valid reapply still works cleanly!
        let undone_after_b2 = room_2.thin_undo(thin_author.actor_id).unwrap();
        assert!(undone_after_b2.can_redo);
        let redone_after_b2 = room_2.thin_redo(thin_author.actor_id).unwrap();
        assert_eq!(
            room_2.runtime().visible_text(new_text_id),
            ">> Hello brave world!"
        );
        let _ = redone_after_b2;

        // Also verify genesis_predecessor_link fallback when recovering from raw seed changes
        // without record_scope_predecessor!
        let raw_provider = MemoryProvider::default();
        let seeded = collab_runtime::seed_successor_from_snapshot(
            &recovered_1.runtime().current_snapshot(),
            document(213),
            scope(213),
            actor(253),
        )
        .unwrap();
        let raw_arcs: Vec<Arc<ChangeRecord>> =
            seeded.seed_changes.into_iter().map(Arc::new).collect();
        raw_provider
            .append_validated_batch(document(213), scope(213), &raw_arcs)
            .unwrap();
        let fallback_room = RelayRoom::recover(
            raw_provider,
            document(213),
            scope(213),
            actor(254),
            RelayRoomConfig::default(),
        )
        .unwrap();
        assert_eq!(
            fallback_room
                .lineage()
                .predecessor
                .as_ref()
                .unwrap()
                .predecessor_document_id,
            doc_1
        );
    }
}
