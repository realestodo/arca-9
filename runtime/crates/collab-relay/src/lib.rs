use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use collab_history::ChangeRecord;
use collab_provider::{AppendReceipt, DurableDocumentStore, ProviderError};
use collab_runtime::{
    BudgetLimit, DocumentRuntime, ScopePolicyBatchReport, ScopePolicyRefusal, StagedCommitError,
    UndoStack,
};
use collab_snapshot::Snapshot;
use collab_types::{
    ActorId, AuthoringPrivileges, ChangeId, CollabError, Command, ComponentKernelError, DocumentId,
    KernelStateHash, MetadataValue, ScopeId,
};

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
    /// names the policy (`DefinitionKeyConflict`, rule R-e; `PolicyRefused`, ADR-0027). Terminal.
    PolicyRefused {
        code: &'static str,
        detail: String,
    },
    /// The caller lacks the required authoring permission (`SPEC-013` `"structural"` permission
    /// for operation `132` `ScopePolicySet` or `scope_policy.protected_definitions`). Terminal.
    Forbidden {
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

impl RelayError {
    pub fn is_lease_lost(&self) -> bool {
        matches!(self, Self::Provider(ProviderError::LeaseLost { .. }))
    }

    pub fn is_lease_held(&self) -> bool {
        matches!(self, Self::Provider(ProviderError::LeaseHeld { .. }))
    }

    pub fn is_scope_purged(&self) -> bool {
        matches!(self, Self::Provider(ProviderError::ScopePurged { .. }))
    }

    pub fn is_cursor_pruned(&self) -> bool {
        matches!(self, Self::Provider(ProviderError::CursorPruned { .. }))
    }

    pub fn is_checkpoint_not_found(&self) -> bool {
        matches!(
            self,
            Self::Provider(ProviderError::CheckpointNotFound { .. })
        )
    }
}

/// Validates that a durable covering snapshot decodes canonically via `Snapshot::decode_canonical`,
/// matches all stored metadata (`format_version`, `canonical_state_epoch`, `actor_max`, `heads`,
/// `document_id`, `scope_id`, `snapshot_blob_hash`), and computes a canonical `state_hash`.
/// Used by [`prune_scope_changes`] (`ADR-0031` Item 14e Hazard 2) before pruning any change rows.
pub fn verify_covering_snapshot(
    document_id: DocumentId,
    scope_id: ScopeId,
    record: &collab_provider::SnapshotRecord,
) -> collab_provider::ProviderResult<()> {
    let expected_blob_hash = collab_provider::compute_snapshot_blob_hash(
        record.snapshot_format_version,
        &record.snapshot_bytes,
    );
    if expected_blob_hash != record.snapshot_blob_hash {
        return Err(ProviderError::SnapshotChecksumMismatch);
    }
    let validated = Snapshot::decode_canonical(&record.snapshot_bytes).map_err(|error| {
        ProviderError::CorruptStore(format!(
            "covering snapshot failed canonical decode: {error}"
        ))
    })?;
    let blob_hash_from_snapshot =
        collab_snapshot::snapshot_blob_hash_for_bytes(&record.snapshot_bytes).map_err(|error| {
            ProviderError::CorruptStore(format!(
                "covering snapshot failed blob hash calculation: {error}"
            ))
        })?;
    if blob_hash_from_snapshot != record.snapshot_blob_hash {
        return Err(ProviderError::SnapshotChecksumMismatch);
    }
    let metadata_matches = record.snapshot_format_version == validated.format_version()
        && record.canonical_state_epoch == validated.canonical_state_epoch()
        && record.actor_max == validated.version().actor_max
        && record.heads == validated.version().heads
        && validated.document_id() == document_id
        && validated.scope_id() == scope_id;
    let cursor_ahead_of_empty = record.ingest_cursor > 0
        && validated.actor_clock().is_empty()
        && validated.quarantined().is_empty();
    if !metadata_matches || cursor_ahead_of_empty {
        return Err(ProviderError::CorruptStore(
            "covering snapshot metadata does not match canonical snapshot payload".into(),
        ));
    }
    validated.state_hash().map_err(|error| {
        ProviderError::CorruptStore(format!(
            "covering snapshot failed canonical state hash verification: {error}"
        ))
    })?;
    Ok(())
}

/// Prunes changes for `(document_id, scope_id)` after verifying the covering snapshot with
/// [`verify_covering_snapshot`] (`Snapshot::decode_canonical` + canonical hash + metadata).
pub fn prune_scope_changes<P: DurableDocumentStore>(
    provider: &P,
    document_id: DocumentId,
    scope_id: ScopeId,
    policy: collab_provider::PruneChangesPolicy,
    chunk_size: usize,
) -> RelayResult<collab_provider::PruneChangesReport> {
    provider
        .prune_changes_with_verifier(document_id, scope_id, policy, chunk_size, &|record| {
            verify_covering_snapshot(document_id, scope_id, record)
        })
        .map_err(RelayError::Provider)
}

/// Evaluates any canonical `read-query` (`1..=13`) against the pinned snapshot of a named
/// checkpoint completely off-room (`ADR-0030` Item 9).
///
/// Never acquires a live room write lock or mutates live room state: loads `CheckpointRecord` and
/// its pinned `SnapshotRecord` by exact `snapshot_generation`, verifies `SnapshotBlobHash`,
/// `Snapshot::decode_canonical`, and `KernelStateHash == checkpoint.state_hash`, instantiates an
/// ephemeral `DocumentRuntime::from_snapshot`, and runs `runtime.read(query_bytes)`.
/// Maximum predecessor lineage hops walked when resolving an ancestor checkpoint (`ADR-0031` EG-V1).
pub const MAX_CHECKPOINT_LINEAGE_HOPS: usize = 1024;

/// Resolves `checkpoint_id` in `(document_id, scope_id)` or, if absent there, walks backwards
/// through `ScopePredecessorRecord` links within the same `document_id`. Returns
/// `(owning_scope_id, checkpoint_record, chain_from_owner_to_start)`.
fn resolve_checkpoint_in_document_lineage<P: DurableDocumentStore>(
    provider: &P,
    document_id: DocumentId,
    start_scope_id: ScopeId,
    checkpoint_id: collab_provider::CheckpointId,
    explicit_source_scope: Option<ScopeId>,
) -> RelayResult<(ScopeId, collab_provider::CheckpointRecord, Vec<ScopeId>)> {
    let mut visited = BTreeSet::new();
    let mut chain_rev = Vec::new();
    let mut current = start_scope_id;
    for _ in 0..=MAX_CHECKPOINT_LINEAGE_HOPS {
        if !visited.insert(current) {
            break;
        }
        chain_rev.push(current);
        let should_check = match explicit_source_scope {
            Some(target) => current == target,
            None => true,
        };
        if should_check {
            if let Some(record) = provider.read_checkpoint(document_id, current, checkpoint_id)? {
                chain_rev.reverse();
                return Ok((current, record, chain_rev));
            }
            if explicit_source_scope == Some(current) {
                return Err(RelayError::Provider(ProviderError::CheckpointNotFound {
                    document_id,
                    scope_id: current,
                    checkpoint_id,
                }));
            }
        }
        let lineage = provider.read_scope_lineage(document_id, current)?;
        match lineage.predecessor {
            Some(pred) if pred.predecessor_document_id == document_id => {
                current = pred.predecessor_scope_id;
            }
            _ => break,
        }
    }
    Err(RelayError::Provider(ProviderError::CheckpointNotFound {
        document_id,
        scope_id: explicit_source_scope.unwrap_or(start_scope_id),
        checkpoint_id,
    }))
}

pub fn read_as_of_checkpoint<P: DurableDocumentStore>(
    provider: &P,
    document_id: DocumentId,
    scope_id: ScopeId,
    checkpoint_id: collab_provider::CheckpointId,
    query_bytes: &[u8],
) -> RelayResult<(KernelStateHash, Vec<u8>)> {
    let (owner_scope_id, checkpoint, _chain) = resolve_checkpoint_in_document_lineage(
        provider,
        document_id,
        scope_id,
        checkpoint_id,
        None,
    )?;
    let snapshot_record = provider
        .read_snapshot_by_generation(document_id, owner_scope_id, checkpoint.snapshot_generation)?
        .ok_or_else(|| {
            ProviderError::CorruptStore(format!(
                "pinned snapshot generation {} missing for checkpoint {}",
                checkpoint.snapshot_generation, checkpoint_id
            ))
        })?;
    verify_covering_snapshot(document_id, owner_scope_id, &snapshot_record)?;
    let validated = Snapshot::decode_canonical(&snapshot_record.snapshot_bytes).map_err(|err| {
        ProviderError::CorruptStore(format!(
            "checkpoint snapshot failed canonical decode: {err}"
        ))
    })?;
    let actual_state_hash = validated.state_hash().map_err(|err| {
        ProviderError::CorruptStore(format!(
            "checkpoint snapshot failed canonical state hash verification: {err}"
        ))
    })?;
    if actual_state_hash != checkpoint.state_hash {
        return Err(RelayError::Provider(ProviderError::CorruptStore(
            "checkpoint state_hash does not match pinned snapshot".into(),
        )));
    }
    let runtime = DocumentRuntime::from_snapshot(validated, ActorId::from_bytes([1; 16]))
        .map_err(RelayError::InvalidChange)?;
    let view_bytes = runtime
        .read(query_bytes)
        .map_err(RelayError::CommandRejected)?;
    Ok((actual_state_hash, view_bytes))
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
    // `PolicyRefused` code `DefinitionKeyConflict`. On by default (fail-closed); pass
    // `--allow-conflicting-definitions` only when conflict diagnostics are explicitly desired.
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
            refuse_conflicting_definitions: true,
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

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum ThinActorMode {
    #[default]
    SessionActor,
    ServiceWriter,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThinSessionActorSpec {
    pub subject: String,
    pub device_id: Option<String>,
    pub mode: ThinActorMode,
    /// Verified Room Ticket `sub` claim to stamp into `ChangeMetadata.principal_id` on every thin
    /// write, bulk command, reapply plan, undo, redo, and undo-to-mark executed by this session.
    /// `None` for unauthenticated dev/test sessions.
    pub principal_id: Option<String>,
    /// Verified Room Ticket `origin` override stamped into `ChangeMetadata.origin` (`ADR-0031` EG2).
    pub origin: Option<String>,
    /// Verified Room Ticket `acting_for` claim stamped into `ChangeMetadata.extension["arcanine.acting_for"]`
    /// (`ADR-0031` EG2).
    pub acting_for: Option<String>,
}

impl Default for ThinSessionActorSpec {
    fn default() -> Self {
        Self {
            subject: String::new(),
            device_id: None,
            mode: ThinActorMode::SessionActor,
            principal_id: None,
            origin: None,
            acting_for: None,
        }
    }
}

/// Authenticated principal-attribution enforcement policy for incoming embedded change submissions
/// (`SPEC-013`, `ADR-0029` §5.2, `ADR-0031` EG2).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EmbeddedPrincipalPolicy<'a> {
    /// Verified Room Ticket `sub` claim that every submitted change's `principal_id` must match.
    pub expected_subject: &'a str,
    /// Dev-only opt-out (`--allow-unattributed-embedded`). When `false` (default, fail-closed),
    /// changes missing `ChangeMetadata.principal_id` are refused with `Forbidden`
    /// (`reason=principal_required;`). Spoofed mismatches (`principal_id != expected_subject`)
    /// are ALWAYS refused regardless of this flag (`reason=principal_mismatch;`).
    pub allow_unattributed: bool,
    /// Optional exact `ChangeMetadata.origin` required by the Room Ticket's `origin` claim.
    pub expected_origin: Option<&'a str>,
    /// Optional allowlist of `ChangeMetadata.origin` values from the Room Ticket's `allowed_origins`
    /// claim. Ignored when `expected_origin` is set.
    pub allowed_origins: Option<&'a [String]>,
    /// Optional exact `arcanine.acting_for` value required by the Room Ticket's `acting_for` claim.
    /// When `None`, any submitted change carrying `arcanine.acting_for` is refused fail-closed.
    pub expected_acting_for: Option<&'a str>,
}

/// Optional compare-and-swap preconditions evaluated atomically before sealing (`ADR-0031` EG-V2).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SealPreconditions {
    pub expected_state_hash: Option<KernelStateHash>,
    pub expected_cursor: Option<u64>,
}

/// Options for [`RelayRoom::seal_from_checkpoint_outcome_with_options`] (`ADR-0031` EG-V1 & EG-V2).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SealFromCheckpointOptions {
    pub expected_state_hash: Option<KernelStateHash>,
    pub expected_cursor: Option<u64>,
    /// Optional scope in this document's predecessor lineage that owns the checkpoint.
    /// When `None`, the current scope is checked first, then predecessors within the same document.
    pub source_scope_id: Option<ScopeId>,
}

/// Derives the deterministic room-wide `ServiceWriter` `ActorId` for `(document_id, scope_id)`
/// (`ADR-0029` Q(a) / Addition C): `SHA-256("arca9/service-writer-actor/v1" || 0x00 || doc_id || scope_id)[..16]`.
pub fn derive_service_writer_actor_id(document_id: DocumentId, scope_id: ScopeId) -> ActorId {
    let mut input = Vec::with_capacity(29 + 1 + 16 + 16);
    input.extend_from_slice(b"arca9/service-writer-actor/v1");
    input.push(0x00);
    input.extend_from_slice(document_id.as_bytes());
    input.extend_from_slice(scope_id.as_bytes());
    let digest = collab_history::sha256_bytes(&input);
    let mut bytes = [0u8; 16];
    bytes.copy_from_slice(&digest[..16]);
    if bytes == [0u8; 16] {
        bytes[15] = 1;
    }
    ActorId::from_bytes(bytes)
}

/// Derives the deterministic device-scoped thin `ActorId` for `(document_id, scope_id, subject,
/// device_id, slot)` (`ADR-0029` Addition C):
/// `SHA-256("arca9/thin-device-actor/v1" || 0x00 || doc_id || scope_id || len(sub) || sub || len(dev) || dev || slot)[..16]`.
pub fn derive_thin_device_actor_id(
    document_id: DocumentId,
    scope_id: ScopeId,
    subject: &str,
    device_id: &str,
    slot: u64,
) -> ActorId {
    let mut input =
        Vec::with_capacity(26 + 1 + 16 + 16 + 4 + subject.len() + 4 + device_id.len() + 8);
    input.extend_from_slice(b"arca9/thin-device-actor/v1");
    input.push(0x00);
    input.extend_from_slice(document_id.as_bytes());
    input.extend_from_slice(scope_id.as_bytes());
    input.extend_from_slice(&(subject.len() as u32).to_be_bytes());
    input.extend_from_slice(subject.as_bytes());
    input.extend_from_slice(&(device_id.len() as u32).to_be_bytes());
    input.extend_from_slice(device_id.as_bytes());
    input.extend_from_slice(&slot.to_be_bytes());
    let digest = collab_history::sha256_bytes(&input);
    let mut bytes = [0u8; 16];
    bytes.copy_from_slice(&digest[..16]);
    if bytes == [0u8; 16] {
        bytes[15] = 1;
    }
    ActorId::from_bytes(bytes)
}

/// Derives the deterministic device-scoped embedded `ActorId` for `(document_id, scope_id,
/// subject, device_id, slot)` (Item 9b):
/// `SHA-256("arca9/embedded-device-actor/v1" || 0x00 || doc_id || scope_id || len(sub) || sub || len(dev) || dev || slot)[..16]`.
/// Uses a distinct domain separator from `derive_thin_device_actor_id` so embedded slots never
/// collide with thin `SessionActor` slots for the same `(subject, device_id)`.
pub fn derive_embedded_device_actor_id(
    document_id: DocumentId,
    scope_id: ScopeId,
    subject: &str,
    device_id: &str,
    slot: u64,
) -> ActorId {
    let mut input =
        Vec::with_capacity(30 + 1 + 16 + 16 + 4 + subject.len() + 4 + device_id.len() + 8);
    input.extend_from_slice(b"arca9/embedded-device-actor/v1");
    input.push(0x00);
    input.extend_from_slice(document_id.as_bytes());
    input.extend_from_slice(scope_id.as_bytes());
    input.extend_from_slice(&(subject.len() as u32).to_be_bytes());
    input.extend_from_slice(subject.as_bytes());
    input.extend_from_slice(&(device_id.len() as u32).to_be_bytes());
    input.extend_from_slice(device_id.as_bytes());
    input.extend_from_slice(&slot.to_be_bytes());
    let digest = collab_history::sha256_bytes(&input);
    let mut bytes = [0u8; 16];
    bytes.copy_from_slice(&digest[..16]);
    if bytes == [0u8; 16] {
        bytes[15] = 1;
    }
    ActorId::from_bytes(bytes)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SealOutcome {
    pub lineage: collab_provider::ScopeLineage,
    pub successor_id_map_cbor: Vec<u8>,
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
pub struct ThinBulkCommandResult {
    pub change_ids: Vec<ChangeId>,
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
pub struct ThinUndoMarkResult {
    pub mark_id: u64,
    pub undo_depth: u64,
    pub redo_depth: u64,
    pub change_ids: Vec<ChangeId>,
    pub state_hash: KernelStateHash,
    pub patches_cbor: Vec<u8>,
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
    pub lease: Option<collab_provider::RoomLease>,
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
        match provider.compare_and_swap_snapshot_fenced(
            self.document_id,
            self.scope_id,
            self.expected_generation,
            record,
            self.lease.as_ref(),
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
    /// `true` when `client_operation_id` matched an already-committed operation and the original
    /// `Ack` was returned without re-evaluating preconditions or re-applying ops (`ADR-0031` EG1).
    pub deduplicated: bool,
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
pub struct DeferredThinBulkCommandResult {
    pub change_ids: Vec<ChangeId>,
    pub state_snapshot: Snapshot,
    pub patches: Vec<collab_types::Patch>,
    pub created: Vec<collab_types::CreatedIdentity>,
    pub can_undo: bool,
    pub can_redo: bool,
    pub fanout_changes: Vec<Vec<u8>>,
    pub receipt: Option<AppendReceipt>,
    pub pending_snapshot: Option<PendingSnapshotWrite>,
}

impl DeferredThinBulkCommandResult {
    pub fn into_bulk_command_result(
        self,
    ) -> RelayResult<(ThinBulkCommandResult, Option<PendingSnapshotWrite>)> {
        let state_hash = self
            .state_snapshot
            .state_hash()
            .map_err(RelayError::CommandRejected)?;
        let patches_cbor = collab_types::Patch::encode_list_v1(&self.patches)
            .map_err(RelayError::CommandRejected)?;
        let created_cbor = collab_history::encode_created_identities(&self.created)
            .map_err(RelayError::CommandRejected)?;
        Ok((
            ThinBulkCommandResult {
                change_ids: self.change_ids,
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
pub struct DeferredThinUndoMarkResult {
    pub mark_id: u64,
    pub undo_depth: u64,
    pub redo_depth: u64,
    pub change_ids: Vec<ChangeId>,
    pub state_snapshot: Snapshot,
    pub patches: Vec<collab_types::Patch>,
    pub can_undo: bool,
    pub can_redo: bool,
    pub fanout_changes: Vec<Vec<u8>>,
    pub receipt: Option<AppendReceipt>,
    pub pending_snapshot: Option<PendingSnapshotWrite>,
}

impl DeferredThinUndoMarkResult {
    pub fn into_undo_mark_result(
        self,
    ) -> RelayResult<(ThinUndoMarkResult, Option<PendingSnapshotWrite>)> {
        let state_hash = self
            .state_snapshot
            .state_hash()
            .map_err(RelayError::CommandRejected)?;
        let patches_cbor = collab_types::Patch::encode_list_v1(&self.patches)
            .map_err(RelayError::CommandRejected)?;
        Ok((
            ThinUndoMarkResult {
                mark_id: self.mark_id,
                undo_depth: self.undo_depth,
                redo_depth: self.redo_depth,
                change_ids: self.change_ids,
                state_hash,
                patches_cbor,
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
        if matches!(
            self.seal.seal_reason,
            collab_provider::SealReason::CheckpointRestore { .. }
        ) {
            return Err(RelayError::PolicyRefused {
                code: "PolicyRefused",
                detail: "reason=checkpoint_restore_blocks_reapply".to_owned(),
            });
        }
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
        if matches!(
            self.seal.seal_reason,
            collab_provider::SealReason::CheckpointRestore { .. }
        ) {
            return Err(RelayError::PolicyRefused {
                code: "PolicyRefused",
                detail: "reason=checkpoint_restore_blocks_reapply".to_owned(),
            });
        }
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
struct ThinSessionState {
    writer_actor_id: ActorId,
    mode: ThinActorMode,
    device_slot: Option<(String, String, u64)>,
    principal_id: Option<String>,
    origin: Option<String>,
    acting_for: Option<String>,
    undo_stack: Option<UndoStack>,
}

impl ThinSessionState {
    fn session_actor(
        actor_id: ActorId,
        device_slot: Option<(String, String, u64)>,
        principal_id: Option<String>,
        origin: Option<String>,
        acting_for: Option<String>,
    ) -> Self {
        Self {
            writer_actor_id: actor_id,
            mode: ThinActorMode::SessionActor,
            device_slot,
            principal_id,
            origin,
            acting_for,
            undo_stack: Some(UndoStack::default()),
        }
    }

    fn service_writer(
        writer_actor_id: ActorId,
        principal_id: Option<String>,
        origin: Option<String>,
        acting_for: Option<String>,
    ) -> Self {
        Self {
            writer_actor_id,
            mode: ThinActorMode::ServiceWriter,
            device_slot: None,
            principal_id,
            origin,
            acting_for,
            undo_stack: None,
        }
    }

    fn can_undo(&self) -> bool {
        self.undo_stack.as_ref().is_some_and(UndoStack::can_undo)
    }

    fn can_redo(&self) -> bool {
        self.undo_stack.as_ref().is_some_and(UndoStack::can_redo)
    }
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
    thin_sessions: BTreeMap<ActorId, ThinSessionState>,
    thin_device_slots: BTreeMap<(String, String), BTreeSet<u64>>,
    thin_actor_seed: (u64, u64),
    next_thin_actor_counter: u64,
    lineage: collab_provider::ScopeLineage,
    had_budget_refusal: bool,
    active_lease: Option<collab_provider::RoomLease>,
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
            None,
        )
    }

    /// Recovers the room over the official component registry with an active fenced room lease.
    pub fn recover_with_lease(
        provider: P,
        document_id: DocumentId,
        scope_id: ScopeId,
        relay_actor_id: ActorId,
        config: RelayRoomConfig,
        lease: Option<collab_provider::RoomLease>,
    ) -> RelayResult<Self> {
        Self::recover_pinned(
            provider,
            document_id,
            scope_id,
            relay_actor_id,
            config,
            None,
            lease,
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
            None,
        )
    }

    /// Recovers the room pinned to an explicit component registry with an active fenced room lease.
    pub fn recover_with_component_registry_and_lease(
        provider: P,
        document_id: DocumentId,
        scope_id: ScopeId,
        relay_actor_id: ActorId,
        config: RelayRoomConfig,
        registry: collab_snapshot::kernel::ComponentRegistry,
        lease: Option<collab_provider::RoomLease>,
    ) -> RelayResult<Self> {
        Self::recover_pinned(
            provider,
            document_id,
            scope_id,
            relay_actor_id,
            config,
            Some(registry),
            lease,
        )
    }

    fn recover_pinned(
        provider: P,
        document_id: DocumentId,
        scope_id: ScopeId,
        relay_actor_id: ActorId,
        config: RelayRoomConfig,
        component_registry: Option<collab_snapshot::kernel::ComponentRegistry>,
        active_lease: Option<collab_provider::RoomLease>,
    ) -> RelayResult<Self> {
        if config.recovery_page_limit == 0 {
            return Err(RelayError::InvalidConfig(
                "recovery_page_limit must be greater than zero",
            ));
        }
        if provider.is_scope_purged(document_id, scope_id)? {
            return Err(RelayError::Provider(ProviderError::ScopePurged {
                document_id,
                scope_id,
            }));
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
            thin_device_slots: BTreeMap::new(),
            thin_actor_seed,
            next_thin_actor_counter: 0,
            lineage,
            had_budget_refusal: false,
            active_lease,
        })
    }

    pub fn room_lease(&self) -> Option<collab_provider::RoomLease> {
        self.active_lease
    }

    pub fn set_room_lease(&mut self, lease: Option<collab_provider::RoomLease>) {
        self.active_lease = lease;
    }

    /// Runs snapshot-verified change pruning for this room's `(document_id, scope_id)`.
    pub fn prune_changes(
        &self,
        policy: collab_provider::PruneChangesPolicy,
        chunk_size: usize,
    ) -> RelayResult<collab_provider::PruneChangesReport> {
        prune_scope_changes(
            &self.provider,
            self.document_id,
            self.scope_id,
            policy,
            chunk_size,
        )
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

    /// Returns the sanitized `key=value;` refusal diagnostic from the most recent failed local
    /// command, precondition check, or undo-to-mark call (`ADR-0029` Item 10).
    pub fn last_error_message(&self) -> Option<&str> {
        self.runtime.last_error_message()
    }

    /// Returns the structured refusal detail recorded by the most recent failed runtime call.
    pub fn last_error_detail(&self) -> Option<&collab_types::StructuredRefusalDetail> {
        self.runtime.last_error_detail()
    }

    /// Returns the canonical `budget-report-view` CBOR bytes alongside the current
    /// `KernelStateHash` (`ADR-0029` Item 8 / `ReadRequest` kind `2`).
    pub fn read_budget_report_cbor(&self) -> RelayResult<(KernelStateHash, Vec<u8>)> {
        let state_hash = self.state_hash()?;
        let report_cbor = self.runtime.budget_report_cbor();
        Ok((state_hash, report_cbor))
    }

    /// Reads the durable seal record and canonical `successor-id-map` CBOR bytes for a sealed
    /// scope (`ADR-0029` Addition A), returning `Ok(None)` when the scope is not sealed or has no
    /// stored successor identity map.
    pub fn read_successor_id_map(
        &self,
    ) -> RelayResult<Option<(collab_provider::ScopeSealRecord, Vec<u8>)>> {
        let seal = match self.lineage.seal.clone() {
            Some(seal) => Some(seal),
            None => self
                .provider
                .read_seal_record(self.document_id, self.scope_id)?,
        };
        let Some(seal) = seal else {
            return Ok(None);
        };
        if let Some(bytes) = seal.successor_id_map.clone() {
            return Ok(Some((seal, bytes)));
        }
        let Some(bytes) = self
            .provider
            .read_successor_id_map(self.document_id, self.scope_id)?
        else {
            return Ok(None);
        };
        Ok(Some((seal, bytes)))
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
        self.submit_changes_with_privileges(changes, AuthoringPrivileges::structural())
    }

    pub fn submit_changes_with_privileges(
        &mut self,
        changes: &[Vec<u8>],
        privileges: AuthoringPrivileges,
    ) -> RelayResult<SubmitChangesResult> {
        let deferred = self.submit_changes_inner(changes, true, privileges, None, None)?;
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
        self.submit_changes_deferred_with_privileges(changes, AuthoringPrivileges::structural())
    }

    pub fn submit_changes_deferred_with_privileges(
        &mut self,
        changes: &[Vec<u8>],
        privileges: AuthoringPrivileges,
    ) -> RelayResult<DeferredSubmitResult> {
        self.submit_changes_inner(changes, false, privileges, None, None)
    }

    pub fn submit_changes_deferred_with_privileges_and_principal(
        &mut self,
        changes: &[Vec<u8>],
        privileges: AuthoringPrivileges,
        principal_policy: Option<EmbeddedPrincipalPolicy<'_>>,
    ) -> RelayResult<DeferredSubmitResult> {
        self.submit_changes_inner(changes, false, privileges, principal_policy, None)
    }

    pub fn submit_changes_deferred_with_options(
        &mut self,
        changes: &[Vec<u8>],
        privileges: AuthoringPrivileges,
        principal_policy: Option<EmbeddedPrincipalPolicy<'_>>,
        client_operation_id: Option<&str>,
    ) -> RelayResult<DeferredSubmitResult> {
        self.submit_changes_inner(
            changes,
            false,
            privileges,
            principal_policy,
            client_operation_id,
        )
    }

    pub fn submit_conditional_changes(
        &mut self,
        changes: &[Vec<u8>],
        preconditions: &[collab_types::TransactionPrecondition],
    ) -> RelayResult<SubmitChangesResult> {
        self.submit_conditional_changes_with_privileges(
            changes,
            preconditions,
            AuthoringPrivileges::structural(),
        )
    }

    pub fn submit_conditional_changes_with_privileges(
        &mut self,
        changes: &[Vec<u8>],
        preconditions: &[collab_types::TransactionPrecondition],
        privileges: AuthoringPrivileges,
    ) -> RelayResult<SubmitChangesResult> {
        let deferred = self.submit_conditional_changes_inner(
            changes,
            preconditions,
            true,
            privileges,
            None,
            None,
        )?;
        self.resolve_submit_sync(deferred)
    }

    pub fn submit_conditional_changes_deferred(
        &mut self,
        changes: &[Vec<u8>],
        preconditions: &[collab_types::TransactionPrecondition],
    ) -> RelayResult<DeferredSubmitResult> {
        self.submit_conditional_changes_deferred_with_privileges(
            changes,
            preconditions,
            AuthoringPrivileges::structural(),
        )
    }

    pub fn submit_conditional_changes_deferred_with_privileges(
        &mut self,
        changes: &[Vec<u8>],
        preconditions: &[collab_types::TransactionPrecondition],
        privileges: AuthoringPrivileges,
    ) -> RelayResult<DeferredSubmitResult> {
        self.submit_conditional_changes_inner(changes, preconditions, false, privileges, None, None)
    }

    pub fn submit_conditional_changes_deferred_with_privileges_and_principal(
        &mut self,
        changes: &[Vec<u8>],
        preconditions: &[collab_types::TransactionPrecondition],
        privileges: AuthoringPrivileges,
        principal_policy: Option<EmbeddedPrincipalPolicy<'_>>,
    ) -> RelayResult<DeferredSubmitResult> {
        self.submit_conditional_changes_inner(
            changes,
            preconditions,
            false,
            privileges,
            principal_policy,
            None,
        )
    }

    pub fn submit_conditional_changes_deferred_with_options(
        &mut self,
        changes: &[Vec<u8>],
        preconditions: &[collab_types::TransactionPrecondition],
        privileges: AuthoringPrivileges,
        principal_policy: Option<EmbeddedPrincipalPolicy<'_>>,
        client_operation_id: Option<&str>,
    ) -> RelayResult<DeferredSubmitResult> {
        self.submit_conditional_changes_inner(
            changes,
            preconditions,
            false,
            privileges,
            principal_policy,
            client_operation_id,
        )
    }

    fn deduplicated_submit_result(
        &self,
        received_ids: Vec<ChangeId>,
        existing_op: collab_provider::ClientOperationRecord,
    ) -> DeferredSubmitResult {
        let existing_ids = existing_op.accepted_change_ids;
        let next_cursor = existing_op.resulting_ingest_cursor;
        DeferredSubmitResult {
            received_ids,
            durable_ids: Vec::new(),
            existing_ids: existing_ids.clone(),
            fanout_changes: Vec::new(),
            patches: Vec::new(),
            receipt: AppendReceipt {
                inserted_ids: Vec::new(),
                existing_ids,
                next_cursor,
                inserted_cursors: Vec::new(),
            },
            thin_state_snapshot: None,
            pending_snapshot: None,
            deduplicated: true,
        }
    }

    fn submit_conditional_changes_inner(
        &mut self,
        changes: &[Vec<u8>],
        preconditions: &[collab_types::TransactionPrecondition],
        force_patches: bool,
        privileges: AuthoringPrivileges,
        principal_policy: Option<EmbeddedPrincipalPolicy<'_>>,
        client_operation_id: Option<&str>,
    ) -> RelayResult<DeferredSubmitResult> {
        self.runtime.clear_last_error();
        if let Some(op_id) = client_operation_id {
            collab_provider::validate_client_operation_id(op_id)?;
        }
        let submitted = decode_submitted_changes(self.document_id, self.scope_id, changes)?;
        validate_embedded_principals(&submitted, principal_policy)?;
        if let Some(op_id) = client_operation_id {
            if let Some(existing_op) =
                self.provider
                    .lookup_client_operation(self.document_id, self.scope_id, op_id)?
            {
                let received_ids = submitted.keys().copied().collect();
                return Ok(self.deduplicated_submit_result(received_ids, existing_op));
            }
        }
        if let Some(seal) = &self.lineage.seal {
            return Err(RelayError::DocumentSealed {
                seal: Box::new(seal.clone()),
            });
        }
        if preconditions.is_empty() {
            return Err(RelayError::CommandRejected(CollabError::Structural(
                "conditional change batch requires at least one precondition".into(),
            )));
        }
        if preconditions.len() > collab_history::MAX_HOST_PRECONDITIONS {
            return Err(RelayError::CommandRejected(CollabError::LimitExceeded {
                limit: collab_types::LimitKind::CborArrayEntries,
                actual: preconditions.len() as u64,
                maximum: collab_history::MAX_HOST_PRECONDITIONS as u64,
            }));
        }
        self.runtime
            .evaluate_preconditions(preconditions)
            .map_err(RelayError::CommandRejected)?;
        self.submit_changes_decoded(submitted, force_patches, privileges, client_operation_id)
    }

    pub fn submit_change_group(&mut self, changes: &[Vec<u8>]) -> RelayResult<SubmitChangesResult> {
        self.submit_change_group_with_privileges(changes, AuthoringPrivileges::structural())
    }

    pub fn submit_change_group_with_privileges(
        &mut self,
        changes: &[Vec<u8>],
        privileges: AuthoringPrivileges,
    ) -> RelayResult<SubmitChangesResult> {
        let deferred =
            self.submit_change_group_inner(changes, None, true, privileges, None, None)?;
        self.resolve_submit_sync(deferred)
    }

    pub fn submit_conditional_change_group(
        &mut self,
        changes: &[Vec<u8>],
        preconditions: &[collab_types::TransactionPrecondition],
    ) -> RelayResult<SubmitChangesResult> {
        let deferred = self.submit_change_group_inner(
            changes,
            Some(preconditions),
            true,
            AuthoringPrivileges::structural(),
            None,
            None,
        )?;
        self.resolve_submit_sync(deferred)
    }

    pub fn submit_change_group_deferred(
        &mut self,
        changes: &[Vec<u8>],
    ) -> RelayResult<DeferredSubmitResult> {
        self.submit_change_group_deferred_with_privileges(
            changes,
            AuthoringPrivileges::structural(),
        )
    }

    pub fn submit_change_group_deferred_with_privileges(
        &mut self,
        changes: &[Vec<u8>],
        privileges: AuthoringPrivileges,
    ) -> RelayResult<DeferredSubmitResult> {
        self.submit_change_group_inner(changes, None, false, privileges, None, None)
    }

    pub fn submit_change_group_deferred_with_privileges_and_principal(
        &mut self,
        changes: &[Vec<u8>],
        privileges: AuthoringPrivileges,
        principal_policy: Option<EmbeddedPrincipalPolicy<'_>>,
    ) -> RelayResult<DeferredSubmitResult> {
        self.submit_change_group_inner(changes, None, false, privileges, principal_policy, None)
    }

    pub fn submit_conditional_change_group_deferred_with_privileges_and_principal(
        &mut self,
        changes: &[Vec<u8>],
        preconditions: Option<&[collab_types::TransactionPrecondition]>,
        privileges: AuthoringPrivileges,
        principal_policy: Option<EmbeddedPrincipalPolicy<'_>>,
    ) -> RelayResult<DeferredSubmitResult> {
        self.submit_change_group_inner(
            changes,
            preconditions,
            false,
            privileges,
            principal_policy,
            None,
        )
    }

    pub fn submit_conditional_change_group_deferred_with_options(
        &mut self,
        changes: &[Vec<u8>],
        preconditions: Option<&[collab_types::TransactionPrecondition]>,
        privileges: AuthoringPrivileges,
        principal_policy: Option<EmbeddedPrincipalPolicy<'_>>,
        client_operation_id: Option<&str>,
    ) -> RelayResult<DeferredSubmitResult> {
        self.submit_change_group_inner(
            changes,
            preconditions,
            false,
            privileges,
            principal_policy,
            client_operation_id,
        )
    }

    fn submit_change_group_inner(
        &mut self,
        changes: &[Vec<u8>],
        preconditions: Option<&[collab_types::TransactionPrecondition]>,
        force_patches: bool,
        privileges: AuthoringPrivileges,
        principal_policy: Option<EmbeddedPrincipalPolicy<'_>>,
        client_operation_id: Option<&str>,
    ) -> RelayResult<DeferredSubmitResult> {
        self.runtime.clear_last_error();
        if let Some(op_id) = client_operation_id {
            collab_provider::validate_client_operation_id(op_id)?;
        }
        if changes.is_empty() {
            return Err(RelayError::InvalidChange(CollabError::EmptyOperations));
        }
        let total_bytes: usize = changes.iter().map(Vec::len).sum();
        if total_bytes > collab_history::MAX_BULK_HOST_COMMAND_BYTES {
            return Err(RelayError::InvalidChange(CollabError::LimitExceeded {
                limit: collab_types::LimitKind::CborInputBytes,
                actual: total_bytes as u64,
                maximum: collab_history::MAX_BULK_HOST_COMMAND_BYTES as u64,
            }));
        }
        let submitted = decode_submitted_changes(self.document_id, self.scope_id, changes)?;
        validate_embedded_principals(&submitted, principal_policy)?;
        if let Some(op_id) = client_operation_id {
            if let Some(existing_op) =
                self.provider
                    .lookup_client_operation(self.document_id, self.scope_id, op_id)?
            {
                let received_ids = submitted.keys().copied().collect();
                return Ok(self.deduplicated_submit_result(received_ids, existing_op));
            }
        }
        if let Some(seal) = &self.lineage.seal {
            return Err(RelayError::DocumentSealed {
                seal: Box::new(seal.clone()),
            });
        }
        if let Some(preconditions) = preconditions {
            if preconditions.is_empty() {
                return Err(RelayError::CommandRejected(CollabError::Structural(
                    "conditional change group requires at least one precondition".into(),
                )));
            }
            if preconditions.len() > collab_history::MAX_HOST_PRECONDITIONS {
                return Err(RelayError::CommandRejected(CollabError::LimitExceeded {
                    limit: collab_types::LimitKind::CborArrayEntries,
                    actual: preconditions.len() as u64,
                    maximum: collab_history::MAX_HOST_PRECONDITIONS as u64,
                }));
            }
        }
        let total_ops: usize = submitted
            .values()
            .map(|record| record.body().operations().len())
            .sum();
        if total_ops > collab_history::MAX_BULK_HOST_COMMAND_OPS {
            return Err(RelayError::InvalidChange(CollabError::LimitExceeded {
                limit: collab_types::LimitKind::CborArrayEntries,
                actual: total_ops as u64,
                maximum: collab_history::MAX_BULK_HOST_COMMAND_OPS as u64,
            }));
        }
        if let Some(preconditions) = preconditions {
            self.runtime
                .evaluate_preconditions(preconditions)
                .map_err(RelayError::CommandRejected)?;
        }
        self.submit_changes_decoded(submitted, force_patches, privileges, client_operation_id)
    }

    fn resolve_submit_sync(
        &mut self,
        deferred: DeferredSubmitResult,
    ) -> RelayResult<SubmitChangesResult> {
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

    fn submit_changes_inner(
        &mut self,
        changes: &[Vec<u8>],
        force_patches: bool,
        privileges: AuthoringPrivileges,
        principal_policy: Option<EmbeddedPrincipalPolicy<'_>>,
        client_operation_id: Option<&str>,
    ) -> RelayResult<DeferredSubmitResult> {
        self.runtime.clear_last_error();
        if let Some(op_id) = client_operation_id {
            collab_provider::validate_client_operation_id(op_id)?;
        }
        // The edge decode: every downstream step (runtime apply, provider
        // append, fan-out) consumes the validated records without re-decoding.
        let submitted = decode_submitted_changes(self.document_id, self.scope_id, changes)?;
        validate_embedded_principals(&submitted, principal_policy)?;
        if let Some(op_id) = client_operation_id {
            if let Some(existing_op) =
                self.provider
                    .lookup_client_operation(self.document_id, self.scope_id, op_id)?
            {
                let received_ids = submitted.keys().copied().collect();
                return Ok(self.deduplicated_submit_result(received_ids, existing_op));
            }
        }
        if let Some(seal) = &self.lineage.seal {
            return Err(RelayError::DocumentSealed {
                seal: Box::new(seal.clone()),
            });
        }
        self.submit_changes_decoded(submitted, force_patches, privileges, client_operation_id)
    }

    fn submit_changes_decoded(
        &mut self,
        submitted: BTreeMap<ChangeId, Arc<ChangeRecord>>,
        force_patches: bool,
        privileges: AuthoringPrivileges,
        client_operation_id: Option<&str>,
    ) -> RelayResult<DeferredSubmitResult> {
        let received_ids = submitted.keys().copied().collect::<Vec<_>>();
        // Item 14e Hazard 1: pre-classify changes whose exact `(actor_id, actor_sequence) ->
        // ChangeId` mapping is already accepted in the room's graph (including compacted snapshot
        // coverage) so duplicate resubmissions after `arca_changes` pruning are never re-sent to
        // `append_validated_batch` or re-fanned-out. A conflicting `ChangeId` at the same actor
        // clock is NOT matched here and proceeds to `batch.apply` -> `ActorFork` rejection.
        let already_known_ids: BTreeSet<ChangeId> = submitted
            .iter()
            .filter_map(|(&change_id, record)| {
                let body = record.body();
                (self
                    .runtime
                    .graph()
                    .change_id_for_actor_clock(body.actor_id(), body.actor_sequence())
                    == Some(change_id))
                .then_some(change_id)
            })
            .collect();
        // ADR-0027 / SPEC-013 durability-point policy and structural permission gate.
        // Evaluated before mutating or persisting anything.
        let policy_records: Vec<ChangeRecord> = submitted
            .values()
            .map(|record| (**record).clone())
            .collect();
        let mut deferred_policy_eval_error: Option<CollabError> = None;
        match self
            .runtime
            .validate_batch_against_scope_policy(&policy_records, privileges)
        {
            Ok(ScopePolicyBatchReport::Allowed) => {}
            Ok(ScopePolicyBatchReport::Refused(refusal)) => {
                return Err(map_scope_policy_refusal(refusal));
            }
            Err(error) => {
                // Defer to `begin_silent_record_batch` so semantic rejections preserve the exact
                // `change_id` and budget refusals still set `had_budget_refusal`, while failing
                // closed before persistence if the batch somehow succeeded without error.
                deferred_policy_eval_error = Some(error);
            }
        }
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

            if let Some(error) = deferred_policy_eval_error {
                return Err(RelayError::InvalidChange(error));
            }

            // SPEC-007 persist-before-fanout: the provider append must succeed
            // while the batch is still uncommitted, so an append failure rolls
            // the room back and surfaces the provider error. Already-known
            // changes (including changes compacted into a snapshot whose rows
            // may have been pruned) are withheld from provider insertion while
            // still running the fenced provider check (purged / lease / seal).
            // Persist and fan out accepted records in deterministic `(actor_id, actor_sequence,
            // change_id)` order rather than random SHA-256 `ChangeId` order so per-actor causal
            // chains and multi-chunk `arcanine.atomic-group.v1` commits remain contiguous across
            // provider cursors, change feeds, and embedded peer fanout.
            let mut accepted_records = submitted.into_values().collect::<Vec<_>>();
            accepted_records.sort_by_key(|record| {
                (
                    record.body().actor_id(),
                    record.body().actor_sequence(),
                    record.id(),
                )
            });
            let records_to_persist = accepted_records
                .iter()
                .filter(|record| !already_known_ids.contains(&record.id()))
                .cloned()
                .collect::<Vec<_>>();
            let append_outcome = self.provider.append_validated_batch_fenced_with_op_id(
                self.document_id,
                self.scope_id,
                &records_to_persist,
                self.active_lease.as_ref(),
                client_operation_id,
            )?;
            if let Some(existing_op) = append_outcome.deduplicated {
                drop(batch);
                return Ok(self.deduplicated_submit_result(received_ids, existing_op));
            }
            let mut receipt = append_outcome.receipt;
            if !already_known_ids.is_empty() {
                let mut merged_existing = already_known_ids;
                merged_existing.extend(receipt.existing_ids.iter().copied());
                receipt.existing_ids = merged_existing.into_iter().collect();
            }
            let next_cursor = self.recovered_cursor.unwrap_or(0).max(receipt.next_cursor);
            receipt.next_cursor = next_cursor;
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
            self.recovered_cursor = Some(next_cursor);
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
                deduplicated: false,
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
        self.apply_snapshot_write_result(pending, result)
    }

    fn apply_snapshot_write_result(
        &mut self,
        pending: PendingSnapshotWrite,
        result: SnapshotPersistResult,
    ) -> SnapshotWriteOutcome {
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
        let service_writer = derive_service_writer_actor_id(self.document_id, self.scope_id);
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
                && candidate != service_writer
                && !self
                    .runtime
                    .graph()
                    .version()
                    .actor_max
                    .contains_key(&candidate)
                && !self.thin_sessions.contains_key(&candidate)
                && !self
                    .thin_sessions
                    .values()
                    .any(|session| session.writer_actor_id == candidate)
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
        self.open_thin_session_with_spec_excluding(ThinSessionActorSpec::default(), is_excluded)
    }

    pub fn open_thin_session_with_spec(
        &mut self,
        spec: ThinSessionActorSpec,
    ) -> RelayResult<ThinSessionOpen> {
        self.open_thin_session_with_spec_excluding(spec, |_| false)
    }

    pub fn open_thin_session_with_spec_excluding(
        &mut self,
        spec: ThinSessionActorSpec,
        mut is_excluded: impl FnMut(ActorId) -> bool,
    ) -> RelayResult<ThinSessionOpen> {
        if let Some(ref dev) = spec.device_id {
            if dev.is_empty() || dev.len() > 128 {
                return Err(RelayError::CommandRejected(CollabError::Structural(
                    "device_id must be 1..=128 UTF-8 bytes".into(),
                )));
            }
        }
        let state_hash = self.state_hash()?;
        let registry_keys_cbor = self
            .runtime
            .component_registry()
            .keys_cbor()
            .map_err(RelayError::InvalidChange)?;
        let principal_id = spec.principal_id.filter(|s| !s.is_empty());
        let origin = spec.origin.filter(|s| !s.is_empty());
        let acting_for = spec.acting_for.filter(|s| !s.is_empty());
        let (session_id, state) = match spec.mode {
            ThinActorMode::ServiceWriter => {
                let writer_actor_id =
                    derive_service_writer_actor_id(self.document_id, self.scope_id);
                let session_id = self.allocate_thin_actor_excluding(|candidate| {
                    candidate == writer_actor_id || is_excluded(candidate)
                });
                (
                    session_id,
                    ThinSessionState::service_writer(
                        writer_actor_id,
                        principal_id,
                        origin,
                        acting_for,
                    ),
                )
            }
            ThinActorMode::SessionActor => match spec.device_id {
                None => {
                    let actor_id = self.allocate_thin_actor_excluding(is_excluded);
                    (
                        actor_id,
                        ThinSessionState::session_actor(
                            actor_id,
                            None,
                            principal_id,
                            origin,
                            acting_for,
                        ),
                    )
                }
                Some(device_id) => {
                    let service_writer =
                        derive_service_writer_actor_id(self.document_id, self.scope_id);
                    let key = (spec.subject.clone(), device_id.clone());
                    let active_slots = self.thin_device_slots.get(&key);
                    let mut slot = 0u64;
                    let actor_id = loop {
                        let slot_in_use = active_slots.is_some_and(|set| set.contains(&slot));
                        if !slot_in_use {
                            let candidate = derive_thin_device_actor_id(
                                self.document_id,
                                self.scope_id,
                                &spec.subject,
                                &device_id,
                                slot,
                            );
                            let collides = candidate == ActorId::from_bytes([0; 16])
                                || candidate == self.relay_actor_id
                                || candidate == service_writer
                                || self.thin_sessions.contains_key(&candidate)
                                || self
                                    .thin_sessions
                                    .values()
                                    .any(|session| session.writer_actor_id == candidate)
                                || is_excluded(candidate);
                            if !collides {
                                break candidate;
                            }
                        }
                        slot = slot.checked_add(1).ok_or(RelayError::CommandRejected(
                            CollabError::ActorSequenceExhausted,
                        ))?;
                    };
                    self.thin_device_slots.entry(key).or_default().insert(slot);
                    (
                        actor_id,
                        ThinSessionState::session_actor(
                            actor_id,
                            Some((spec.subject, device_id, slot)),
                            principal_id,
                            origin,
                            acting_for,
                        ),
                    )
                }
            },
        };
        self.thin_sessions.insert(session_id, state);
        Ok(ThinSessionOpen {
            actor_id: session_id,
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
        self.thin_sessions.insert(
            actor_id,
            ThinSessionState::session_actor(actor_id, None, None, None, None),
        );
        Ok(ThinSessionOpen {
            actor_id,
            state_hash,
            registry_keys_cbor,
        })
    }

    pub fn close_thin_session(&mut self, actor_id: ActorId) -> bool {
        let Some(removed) = self.thin_sessions.remove(&actor_id) else {
            return false;
        };
        if let Some((subject, device_id, slot)) = removed.device_slot {
            let key = (subject, device_id);
            if let Some(slots) = self.thin_device_slots.get_mut(&key) {
                slots.remove(&slot);
                if slots.is_empty() {
                    self.thin_device_slots.remove(&key);
                }
            }
        }
        true
    }

    pub fn release_thin_session_actor(&mut self, session_id: ActorId) -> bool {
        self.close_thin_session(session_id)
    }

    pub fn thin_writer_actor_id(&self, session_id: ActorId) -> Option<ActorId> {
        self.thin_sessions
            .get(&session_id)
            .map(|session| session.writer_actor_id)
    }

    /// Returns `true` if `actor_id` is currently reserved by this room's relay actor,
    /// `ServiceWriter`, or any active thin session (session ID or writer actor ID).
    pub fn is_reserved_actor_id(&self, actor_id: ActorId) -> bool {
        actor_id == ActorId::from_bytes([0; 16])
            || actor_id == self.relay_actor_id
            || actor_id == derive_service_writer_actor_id(self.document_id, self.scope_id)
            || self.thin_sessions.contains_key(&actor_id)
            || self
                .thin_sessions
                .values()
                .any(|session| session.writer_actor_id == actor_id)
    }

    pub fn thin_actor_mode(&self, session_id: ActorId) -> Option<ThinActorMode> {
        self.thin_sessions
            .get(&session_id)
            .map(|session| session.mode)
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
        self.execute_thin_command_with_privileges(
            actor_id,
            command_cbor,
            undoable,
            undo_group,
            AuthoringPrivileges::structural(),
        )
    }

    pub fn execute_thin_command_with_privileges(
        &mut self,
        actor_id: ActorId,
        command_cbor: &[u8],
        undoable: bool,
        undo_group: Option<String>,
        privileges: AuthoringPrivileges,
    ) -> RelayResult<ThinCommandResult> {
        let deferred = self.execute_thin_command_deferred_with_privileges(
            actor_id,
            command_cbor,
            undoable,
            undo_group,
            privileges,
        )?;
        self.resolve_thin_command_sync(deferred)
    }

    pub fn execute_thin_command_deferred(
        &mut self,
        actor_id: ActorId,
        command_cbor: &[u8],
        undoable: bool,
        undo_group: Option<String>,
    ) -> RelayResult<DeferredThinCommandResult> {
        self.execute_thin_command_deferred_with_privileges(
            actor_id,
            command_cbor,
            undoable,
            undo_group,
            AuthoringPrivileges::structural(),
        )
    }

    pub fn execute_thin_command_deferred_with_privileges(
        &mut self,
        actor_id: ActorId,
        command_cbor: &[u8],
        undoable: bool,
        undo_group: Option<String>,
        privileges: AuthoringPrivileges,
    ) -> RelayResult<DeferredThinCommandResult> {
        self.runtime.clear_last_error();
        if let Some(seal) = &self.lineage.seal {
            return Err(RelayError::DocumentSealed {
                seal: Box::new(seal.clone()),
            });
        }
        let (writer_actor_id, is_service_writer, principal_id, session_origin, acting_for) = {
            let session = self
                .thin_sessions
                .get(&actor_id)
                .ok_or(RelayError::UnknownThinSession(actor_id))?;
            (
                session.writer_actor_id,
                session.mode == ThinActorMode::ServiceWriter,
                session.principal_id.clone(),
                session.origin.clone(),
                session.acting_for.clone(),
            )
        };
        let (preconditions, commands) = collab_history::decode_host_command(command_cbor)
            .map_err(RelayError::CommandRejected)?
            .into_parts();
        let metadata = collab_types::TransactionMetadata {
            origin: session_origin.clone().unwrap_or_else(|| {
                if is_service_writer {
                    "service-writer".to_owned()
                } else if principal_id.is_some() {
                    "thin".to_owned()
                } else {
                    "local".to_owned()
                }
            }),
            principal_id: principal_id.clone(),
            undoable: if is_service_writer { false } else { undoable },
            undo_group: if is_service_writer { None } else { undo_group },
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
                active_lease,
                ..
            } = self;
            let session = thin_sessions
                .get_mut(&actor_id)
                .ok_or(RelayError::UnknownThinSession(actor_id))?;
            let mut service_dummy = UndoStack::default();
            let undo_stack = session.undo_stack.as_mut().unwrap_or(&mut service_dummy);
            let pre_commit_runtime = (!runtime.scope_policy().is_empty()
                || commands_may_touch_scope_policy(&commands))
            .then(|| runtime.clone());
            runtime
                .with_actor_session_attribution_context(
                    writer_actor_id,
                    undo_stack,
                    privileges,
                    principal_id,
                    session_origin,
                    acting_for,
                    |runtime| {
                        runtime.transact_gated_with_preconditions_deferred_hash(
                            metadata,
                            &preconditions,
                            &commands,
                            BudgetLimit::Hard,
                            config.refuse_conflicting_definitions,
                            |record| {
                                if let Some(ref pre) = pre_commit_runtime {
                                    match pre.validate_batch_against_scope_policy(
                                        std::slice::from_ref(record.as_ref()),
                                        privileges,
                                    ) {
                                        Ok(ScopePolicyBatchReport::Allowed) => {}
                                        Ok(ScopePolicyBatchReport::Refused(refusal)) => {
                                            return Err(ThinPersistError::ScopePolicy(refusal));
                                        }
                                        Err(error) => return Err(ThinPersistError::Runtime(error)),
                                    }
                                }
                                let receipt = provider
                                    .append_validated_batch_fenced(
                                        *document_id,
                                        *scope_id,
                                        std::slice::from_ref(record),
                                        active_lease.as_ref(),
                                    )
                                    .map_err(ThinPersistError::Provider)?;
                                persist_receipt = Some(receipt);
                                Ok(())
                            },
                        )
                    },
                )
                .map_err(map_staged_commit_error)
        };
        let commit = match commit {
            Ok(commit) => commit,
            Err(RelayError::CommandRejected(CollabError::ComponentKernel(
                ComponentKernelError::InvalidPlacement,
            ))) => {
                if let Some(refusal) = self.runtime.classify_invalid_placement_for_commands(
                    writer_actor_id,
                    &commands,
                    privileges,
                ) {
                    return Err(map_scope_policy_refusal(refusal));
                }
                return Err(self.note_mutation_error(RelayError::CommandRejected(
                    CollabError::ComponentKernel(ComponentKernelError::InvalidPlacement),
                )));
            }
            Err(err) => return Err(self.note_mutation_error(err)),
        };
        Ok(self.finish_thin_commit_deferred(actor_id, commit, persist_receipt))
    }

    pub fn execute_thin_bulk_command(
        &mut self,
        actor_id: ActorId,
        command_cbor: &[u8],
        undoable: bool,
        undo_group: Option<String>,
    ) -> RelayResult<ThinBulkCommandResult> {
        self.execute_thin_bulk_command_with_privileges(
            actor_id,
            command_cbor,
            undoable,
            undo_group,
            AuthoringPrivileges::structural(),
        )
    }

    pub fn execute_thin_bulk_command_with_privileges(
        &mut self,
        actor_id: ActorId,
        command_cbor: &[u8],
        undoable: bool,
        undo_group: Option<String>,
        privileges: AuthoringPrivileges,
    ) -> RelayResult<ThinBulkCommandResult> {
        let deferred = self.execute_thin_bulk_command_deferred_with_privileges(
            actor_id,
            command_cbor,
            undoable,
            undo_group,
            privileges,
        )?;
        let (mut result, pending_snapshot) = deferred.into_bulk_command_result()?;
        result.snapshot_write = pending_snapshot.map(|pending| {
            let persist_result = pending.persist(&self.provider);
            self.complete_snapshot_write(pending, persist_result)
        });
        Ok(result)
    }

    pub fn execute_thin_bulk_command_deferred(
        &mut self,
        actor_id: ActorId,
        command_cbor: &[u8],
        undoable: bool,
        undo_group: Option<String>,
    ) -> RelayResult<DeferredThinBulkCommandResult> {
        self.execute_thin_bulk_command_deferred_with_privileges(
            actor_id,
            command_cbor,
            undoable,
            undo_group,
            AuthoringPrivileges::structural(),
        )
    }

    pub fn execute_thin_bulk_command_deferred_with_privileges(
        &mut self,
        actor_id: ActorId,
        command_cbor: &[u8],
        undoable: bool,
        undo_group: Option<String>,
        privileges: AuthoringPrivileges,
    ) -> RelayResult<DeferredThinBulkCommandResult> {
        self.runtime.clear_last_error();
        if let Some(seal) = &self.lineage.seal {
            return Err(RelayError::DocumentSealed {
                seal: Box::new(seal.clone()),
            });
        }
        if !self.thin_sessions.contains_key(&actor_id) {
            return Err(RelayError::UnknownThinSession(actor_id));
        }
        let command = collab_history::decode_bulk_host_command(command_cbor)
            .map_err(RelayError::CommandRejected)?;
        self.execute_thin_bulk_command_decoded_deferred_with_privileges(
            actor_id, command, undoable, undo_group, privileges,
        )
    }

    /// Executes an already-decoded [`collab_history::HostCommand`] on a thin session via chunked
    /// commit so callers (such as `collab-ws` `BulkCommandCommit`) can decode and authorize a
    /// large CBOR upload once off the async reactor without decoding it a second time under the
    /// room write lock (`ADR-0029` Item 7).
    pub fn execute_thin_bulk_command_decoded_deferred_with_privileges(
        &mut self,
        actor_id: ActorId,
        command: collab_history::HostCommand,
        undoable: bool,
        undo_group: Option<String>,
        privileges: AuthoringPrivileges,
    ) -> RelayResult<DeferredThinBulkCommandResult> {
        self.runtime.clear_last_error();
        if let Some(seal) = &self.lineage.seal {
            return Err(RelayError::DocumentSealed {
                seal: Box::new(seal.clone()),
            });
        }
        let (writer_actor_id, is_service_writer, principal_id, session_origin, acting_for) = {
            let session = self
                .thin_sessions
                .get(&actor_id)
                .ok_or(RelayError::UnknownThinSession(actor_id))?;
            (
                session.writer_actor_id,
                session.mode == ThinActorMode::ServiceWriter,
                session.principal_id.clone(),
                session.origin.clone(),
                session.acting_for.clone(),
            )
        };
        let (preconditions, commands) = command.into_parts();
        let metadata = collab_types::TransactionMetadata {
            origin: session_origin.clone().unwrap_or_else(|| {
                if is_service_writer {
                    "service-writer".to_owned()
                } else if principal_id.is_some() {
                    "thin".to_owned()
                } else {
                    "local".to_owned()
                }
            }),
            principal_id: principal_id.clone(),
            undoable: if is_service_writer { false } else { undoable },
            undo_group: if is_service_writer { None } else { undo_group },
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
                active_lease,
                ..
            } = self;
            let session = thin_sessions
                .get_mut(&actor_id)
                .ok_or(RelayError::UnknownThinSession(actor_id))?;
            let mut service_dummy = UndoStack::default();
            let undo_stack = session.undo_stack.as_mut().unwrap_or(&mut service_dummy);
            let pre_commit_runtime = (!runtime.scope_policy().is_empty()
                || commands_may_touch_scope_policy(&commands))
            .then(|| runtime.clone());
            runtime
                .with_actor_session_attribution_context(
                    writer_actor_id,
                    undo_stack,
                    privileges,
                    principal_id,
                    session_origin,
                    acting_for,
                    |runtime| {
                        runtime.transact_chunked_with_preconditions_gated_deferred_hash(
                            metadata,
                            &preconditions,
                            &commands,
                            BudgetLimit::Hard,
                            config.refuse_conflicting_definitions,
                            |records| {
                                if let Some(ref pre) = pre_commit_runtime {
                                    let plain_records: Vec<ChangeRecord> =
                                        records.iter().map(|record| (**record).clone()).collect();
                                    match pre.validate_batch_against_scope_policy(
                                        &plain_records,
                                        privileges,
                                    ) {
                                        Ok(ScopePolicyBatchReport::Allowed) => {}
                                        Ok(ScopePolicyBatchReport::Refused(refusal)) => {
                                            return Err(ThinPersistError::ScopePolicy(refusal));
                                        }
                                        Err(error) => return Err(ThinPersistError::Runtime(error)),
                                    }
                                }
                                let receipt = provider
                                    .append_validated_batch_fenced(
                                        *document_id,
                                        *scope_id,
                                        records,
                                        active_lease.as_ref(),
                                    )
                                    .map_err(ThinPersistError::Provider)?;
                                persist_receipt = Some(receipt);
                                Ok(())
                            },
                        )
                    },
                )
                .map_err(map_staged_commit_error)
        };
        let commit = match commit {
            Ok(commit) => commit,
            Err(RelayError::CommandRejected(CollabError::ComponentKernel(
                ComponentKernelError::InvalidPlacement,
            ))) => {
                if let Some(refusal) = self.runtime.classify_invalid_placement_for_commands(
                    writer_actor_id,
                    &commands,
                    privileges,
                ) {
                    return Err(map_scope_policy_refusal(refusal));
                }
                return Err(self.note_mutation_error(RelayError::CommandRejected(
                    CollabError::ComponentKernel(ComponentKernelError::InvalidPlacement),
                )));
            }
            Err(err) => return Err(self.note_mutation_error(err)),
        };
        let receipt = persist_receipt.expect("bulk commit must invoke persist_batch once");
        let inserted: BTreeSet<ChangeId> = receipt.inserted_ids.iter().copied().collect();
        let mut change_ids = Vec::with_capacity(commit.changes.len());
        let mut fanout_changes = Vec::with_capacity(commit.changes.len());
        for record in &commit.changes {
            change_ids.push(record.id());
            if inserted.contains(&record.id()) {
                fanout_changes.push(record.canonical_bytes().to_vec());
            }
        }
        let state_snapshot = self.runtime.capture_snapshot_unencoded();
        self.recovered_cursor = Some(receipt.next_cursor);
        self.accepted_since_snapshot = self
            .accepted_since_snapshot
            .saturating_add(receipt.inserted_ids.len());
        let pending_snapshot = self.capture_pending_snapshot_if_due();
        let session = &self.thin_sessions[&actor_id];
        Ok(DeferredThinBulkCommandResult {
            change_ids,
            state_snapshot,
            patches: commit.patches,
            created: commit.created,
            can_undo: session.can_undo(),
            can_redo: session.can_redo(),
            fanout_changes,
            receipt: Some(receipt),
            pending_snapshot,
        })
    }

    pub fn execute_thin_reapply_plan(
        &mut self,
        actor_id: ActorId,
        plan_cbor: &[u8],
        undoable: bool,
        undo_group: Option<String>,
    ) -> RelayResult<ThinCommandResult> {
        self.execute_thin_reapply_plan_with_privileges(
            actor_id,
            plan_cbor,
            undoable,
            undo_group,
            AuthoringPrivileges::structural(),
        )
    }

    pub fn execute_thin_reapply_plan_with_privileges(
        &mut self,
        actor_id: ActorId,
        plan_cbor: &[u8],
        undoable: bool,
        undo_group: Option<String>,
        privileges: AuthoringPrivileges,
    ) -> RelayResult<ThinCommandResult> {
        let deferred = self.execute_thin_reapply_plan_deferred_with_privileges(
            actor_id, plan_cbor, undoable, undo_group, privileges,
        )?;
        self.resolve_thin_command_sync(deferred)
    }

    pub fn execute_thin_reapply_plan_deferred(
        &mut self,
        actor_id: ActorId,
        plan_cbor: &[u8],
        undoable: bool,
        undo_group: Option<String>,
    ) -> RelayResult<DeferredThinCommandResult> {
        self.execute_thin_reapply_plan_deferred_with_privileges(
            actor_id,
            plan_cbor,
            undoable,
            undo_group,
            AuthoringPrivileges::structural(),
        )
    }

    pub fn execute_thin_reapply_plan_deferred_with_privileges(
        &mut self,
        actor_id: ActorId,
        plan_cbor: &[u8],
        undoable: bool,
        undo_group: Option<String>,
        privileges: AuthoringPrivileges,
    ) -> RelayResult<DeferredThinCommandResult> {
        self.runtime.clear_last_error();
        if let Some(seal) = &self.lineage.seal {
            return Err(RelayError::DocumentSealed {
                seal: Box::new(seal.clone()),
            });
        }
        let (writer_actor_id, is_service_writer, principal_id, session_origin, acting_for) = {
            let session = self
                .thin_sessions
                .get(&actor_id)
                .ok_or(RelayError::UnknownThinSession(actor_id))?;
            (
                session.writer_actor_id,
                session.mode == ThinActorMode::ServiceWriter,
                session.principal_id.clone(),
                session.origin.clone(),
                session.acting_for.clone(),
            )
        };
        let plan = collab_history::decode_successor_reapply_plan(plan_cbor)
            .map_err(RelayError::CommandRejected)?;
        let metadata = collab_types::TransactionMetadata {
            origin: session_origin.clone().unwrap_or_else(|| {
                if is_service_writer {
                    "service-writer".to_owned()
                } else if principal_id.is_some() {
                    "thin".to_owned()
                } else {
                    "local".to_owned()
                }
            }),
            principal_id: principal_id.clone(),
            undoable: if is_service_writer { false } else { undoable },
            undo_group: if is_service_writer { None } else { undo_group },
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
                active_lease,
                ..
            } = self;
            let session = thin_sessions
                .get_mut(&actor_id)
                .ok_or(RelayError::UnknownThinSession(actor_id))?;
            let mut service_dummy = UndoStack::default();
            let undo_stack = session.undo_stack.as_mut().unwrap_or(&mut service_dummy);
            let pre_commit_runtime = runtime.clone();
            runtime
                .with_actor_session_attribution_context(
                    writer_actor_id,
                    undo_stack,
                    privileges,
                    principal_id,
                    session_origin,
                    acting_for,
                    |runtime| {
                        runtime.apply_reapply_plan_gated_deferred_hash(
                            &plan,
                            metadata,
                            BudgetLimit::Hard,
                            config.refuse_conflicting_definitions,
                            |records| {
                                let plain_records: Vec<ChangeRecord> =
                                    records.iter().map(|record| (**record).clone()).collect();
                                match pre_commit_runtime
                                    .validate_batch_against_scope_policy(&plain_records, privileges)
                                {
                                    Ok(ScopePolicyBatchReport::Allowed) => {}
                                    Ok(ScopePolicyBatchReport::Refused(refusal)) => {
                                        return Err(ThinPersistError::ScopePolicy(refusal));
                                    }
                                    Err(error) => return Err(ThinPersistError::Runtime(error)),
                                }
                                let receipt = provider
                                    .append_validated_batch_fenced(
                                        *document_id,
                                        *scope_id,
                                        records,
                                        active_lease.as_ref(),
                                    )
                                    .map_err(ThinPersistError::Provider)?;
                                receipt_opt = Some(receipt);
                                Ok(())
                            },
                        )
                    },
                )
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
        self.thin_undo_with_privileges(actor_id, AuthoringPrivileges::structural())
    }

    pub fn thin_undo_with_privileges(
        &mut self,
        actor_id: ActorId,
        privileges: AuthoringPrivileges,
    ) -> RelayResult<ThinCommandResult> {
        let deferred = self.thin_undo_deferred_with_privileges(actor_id, privileges)?;
        self.resolve_thin_command_sync(deferred)
    }

    pub fn thin_undo_deferred(
        &mut self,
        actor_id: ActorId,
    ) -> RelayResult<DeferredThinCommandResult> {
        self.thin_undo_deferred_with_privileges(actor_id, AuthoringPrivileges::structural())
    }

    pub fn thin_undo_deferred_with_privileges(
        &mut self,
        actor_id: ActorId,
        privileges: AuthoringPrivileges,
    ) -> RelayResult<DeferredThinCommandResult> {
        self.thin_replay_deferred(actor_id, true, privileges)
    }

    pub fn thin_redo(&mut self, actor_id: ActorId) -> RelayResult<ThinCommandResult> {
        self.thin_redo_with_privileges(actor_id, AuthoringPrivileges::structural())
    }

    pub fn thin_redo_with_privileges(
        &mut self,
        actor_id: ActorId,
        privileges: AuthoringPrivileges,
    ) -> RelayResult<ThinCommandResult> {
        let deferred = self.thin_redo_deferred_with_privileges(actor_id, privileges)?;
        self.resolve_thin_command_sync(deferred)
    }

    pub fn thin_redo_deferred(
        &mut self,
        actor_id: ActorId,
    ) -> RelayResult<DeferredThinCommandResult> {
        self.thin_redo_deferred_with_privileges(actor_id, AuthoringPrivileges::structural())
    }

    pub fn thin_redo_deferred_with_privileges(
        &mut self,
        actor_id: ActorId,
        privileges: AuthoringPrivileges,
    ) -> RelayResult<DeferredThinCommandResult> {
        self.thin_replay_deferred(actor_id, false, privileges)
    }

    fn thin_replay_deferred(
        &mut self,
        actor_id: ActorId,
        undo: bool,
        privileges: AuthoringPrivileges,
    ) -> RelayResult<DeferredThinCommandResult> {
        self.runtime.clear_last_error();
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
                active_lease,
                ..
            } = self;
            let session = thin_sessions
                .get_mut(&actor_id)
                .ok_or(RelayError::UnknownThinSession(actor_id))?;
            let writer_actor_id = session.writer_actor_id;
            let principal_id = session.principal_id.clone();
            let session_origin = session.origin.clone();
            let acting_for = session.acting_for.clone();
            let Some(undo_stack) = session.undo_stack.as_mut() else {
                return Err(RelayError::PolicyRefused {
                    code: "Rejected",
                    detail: "reason=service_writer_no_undo; mode=service_writer;".to_owned(),
                });
            };
            let pre_commit_runtime = runtime.clone();
            runtime
                .with_actor_session_attribution_context(
                    writer_actor_id,
                    undo_stack,
                    privileges,
                    principal_id,
                    session_origin,
                    acting_for,
                    |runtime| {
                        let mut persist = |records: &[Arc<ChangeRecord>]| {
                            let plain_records: Vec<ChangeRecord> =
                                records.iter().map(|record| (**record).clone()).collect();
                            match pre_commit_runtime
                                .validate_batch_against_scope_policy(&plain_records, privileges)
                            {
                                Ok(ScopePolicyBatchReport::Allowed) => {}
                                Ok(ScopePolicyBatchReport::Refused(refusal)) => {
                                    return Err(ThinPersistError::ScopePolicy(refusal));
                                }
                                Err(error) => return Err(ThinPersistError::Runtime(error)),
                            }
                            let receipt = provider
                                .append_validated_batch_fenced(
                                    *document_id,
                                    *scope_id,
                                    records,
                                    active_lease.as_ref(),
                                )
                                .map_err(ThinPersistError::Provider)?;
                            persist_receipt = Some(receipt);
                            Ok(())
                        };
                        if undo {
                            runtime.undo_chunked_gated_deferred_hash(
                                BudgetLimit::Hard,
                                config.refuse_conflicting_definitions,
                                &mut persist,
                            )
                        } else {
                            runtime.redo_chunked_gated_deferred_hash(
                                BudgetLimit::Hard,
                                config.refuse_conflicting_definitions,
                                &mut persist,
                            )
                        }
                    },
                )
                .map_err(map_staged_commit_error)
        };
        let committed = committed.map_err(|err| self.note_mutation_error(err))?;
        match committed {
            Some(commit) => {
                let receipt = persist_receipt.expect("persisted before install");
                let inserted: BTreeSet<ChangeId> = receipt.inserted_ids.iter().copied().collect();
                let mut fanout_changes = Vec::with_capacity(commit.changes.len());
                for record in &commit.changes {
                    if inserted.contains(&record.id()) {
                        fanout_changes.push(record.canonical_bytes().to_vec());
                    }
                }
                let last_change_id = commit.changes.last().map(|record| record.id());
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
                    patches: commit.patches,
                    created: commit.created,
                    can_undo: stack.can_undo(),
                    can_redo: stack.can_redo(),
                    fanout_changes,
                    receipt: Some(receipt),
                    pending_snapshot,
                })
            }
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
        self.runtime.clear_last_error();
        if let Some(seal) = &self.lineage.seal {
            return Err(RelayError::DocumentSealed {
                seal: Box::new(seal.clone()),
            });
        }
        let session = self
            .thin_sessions
            .get_mut(&actor_id)
            .ok_or(RelayError::UnknownThinSession(actor_id))?;
        let Some(stack) = session.undo_stack.as_mut() else {
            return Err(RelayError::PolicyRefused {
                code: "Rejected",
                detail: "reason=service_writer_no_undo; mode=service_writer;".to_owned(),
            });
        };
        stack.close_group();
        self.noop_thin_command_deferred(actor_id)
    }

    pub fn create_thin_undo_mark(&mut self, actor_id: ActorId) -> RelayResult<ThinUndoMarkResult> {
        let deferred = self.create_thin_undo_mark_deferred(actor_id)?;
        let (result, _) = deferred.into_undo_mark_result()?;
        Ok(result)
    }

    pub fn create_thin_undo_mark_deferred(
        &mut self,
        actor_id: ActorId,
    ) -> RelayResult<DeferredThinUndoMarkResult> {
        self.runtime.clear_last_error();
        if let Some(seal) = &self.lineage.seal {
            return Err(RelayError::DocumentSealed {
                seal: Box::new(seal.clone()),
            });
        }
        let session = self
            .thin_sessions
            .get_mut(&actor_id)
            .ok_or(RelayError::UnknownThinSession(actor_id))?;
        let Some(stack) = session.undo_stack.as_mut() else {
            return Err(RelayError::PolicyRefused {
                code: "Rejected",
                detail: "reason=service_writer_no_undo; mode=service_writer;".to_owned(),
            });
        };
        let mark_id = stack.undo_mark();
        let undo_depth = stack.undo_depth() as u64;
        let redo_depth = stack.redo_depth() as u64;
        let can_undo = stack.can_undo();
        let can_redo = stack.can_redo();
        Ok(DeferredThinUndoMarkResult {
            mark_id,
            undo_depth,
            redo_depth,
            change_ids: Vec::new(),
            state_snapshot: self.runtime.capture_snapshot_unencoded(),
            patches: Vec::new(),
            can_undo,
            can_redo,
            fanout_changes: Vec::new(),
            receipt: None,
            pending_snapshot: None,
        })
    }

    pub fn thin_undo_to_mark(
        &mut self,
        actor_id: ActorId,
        mark_id: u64,
    ) -> RelayResult<ThinUndoMarkResult> {
        self.thin_undo_to_mark_with_privileges(actor_id, mark_id, AuthoringPrivileges::structural())
    }

    pub fn thin_undo_to_mark_with_privileges(
        &mut self,
        actor_id: ActorId,
        mark_id: u64,
        privileges: AuthoringPrivileges,
    ) -> RelayResult<ThinUndoMarkResult> {
        let deferred =
            self.thin_undo_to_mark_deferred_with_privileges(actor_id, mark_id, privileges)?;
        let (mut result, pending_snapshot) = deferred.into_undo_mark_result()?;
        result.snapshot_write = pending_snapshot.map(|pending| {
            let persist_result = pending.persist(&self.provider);
            self.complete_snapshot_write(pending, persist_result)
        });
        Ok(result)
    }

    pub fn thin_undo_to_mark_deferred(
        &mut self,
        actor_id: ActorId,
        mark_id: u64,
    ) -> RelayResult<DeferredThinUndoMarkResult> {
        self.thin_undo_to_mark_deferred_with_privileges(
            actor_id,
            mark_id,
            AuthoringPrivileges::structural(),
        )
    }

    pub fn thin_undo_to_mark_deferred_with_privileges(
        &mut self,
        actor_id: ActorId,
        mark_id: u64,
        privileges: AuthoringPrivileges,
    ) -> RelayResult<DeferredThinUndoMarkResult> {
        self.runtime.clear_last_error();
        if let Some(seal) = &self.lineage.seal {
            return Err(RelayError::DocumentSealed {
                seal: Box::new(seal.clone()),
            });
        }
        let mut persist_receipt: Option<AppendReceipt> = None;
        let undone = {
            let Self {
                document_id,
                scope_id,
                provider,
                runtime,
                config,
                thin_sessions,
                active_lease,
                ..
            } = self;
            let session = thin_sessions
                .get_mut(&actor_id)
                .ok_or(RelayError::UnknownThinSession(actor_id))?;
            let writer_actor_id = session.writer_actor_id;
            let principal_id = session.principal_id.clone();
            let session_origin = session.origin.clone();
            let acting_for = session.acting_for.clone();
            let Some(undo_stack) = session.undo_stack.as_mut() else {
                return Err(RelayError::PolicyRefused {
                    code: "Rejected",
                    detail: "reason=service_writer_no_undo; mode=service_writer;".to_owned(),
                });
            };
            let pre_commit_runtime = runtime.clone();
            runtime
                .with_actor_session_attribution_context(
                    writer_actor_id,
                    undo_stack,
                    privileges,
                    principal_id,
                    session_origin,
                    acting_for,
                    |runtime| {
                        runtime.undo_to_mark_gated_deferred_hash(
                            mark_id,
                            BudgetLimit::Hard,
                            config.refuse_conflicting_definitions,
                            |records| {
                                let plain_records: Vec<ChangeRecord> =
                                    records.iter().map(|record| (**record).clone()).collect();
                                match pre_commit_runtime
                                    .validate_batch_against_scope_policy(&plain_records, privileges)
                                {
                                    Ok(ScopePolicyBatchReport::Allowed) => {}
                                    Ok(ScopePolicyBatchReport::Refused(refusal)) => {
                                        return Err(ThinPersistError::ScopePolicy(refusal));
                                    }
                                    Err(error) => return Err(ThinPersistError::Runtime(error)),
                                }
                                let receipt = provider
                                    .append_validated_batch_fenced(
                                        *document_id,
                                        *scope_id,
                                        records,
                                        active_lease.as_ref(),
                                    )
                                    .map_err(ThinPersistError::Provider)?;
                                persist_receipt = Some(receipt);
                                Ok(())
                            },
                        )
                    },
                )
                .map_err(map_staged_commit_error)
        };
        let undone = undone.map_err(|err| self.note_mutation_error(err))?;
        let state_snapshot = self.runtime.capture_snapshot_unencoded();
        let (fanout_changes, pending_snapshot) = if let Some(ref receipt) = persist_receipt {
            let inserted: BTreeSet<ChangeId> = receipt.inserted_ids.iter().copied().collect();
            let fanout: Vec<Vec<u8>> = undone
                .change_ids
                .iter()
                .zip(undone.changes)
                .filter(|(id, _)| inserted.contains(id))
                .map(|(_, bytes)| bytes)
                .collect();
            self.recovered_cursor = Some(receipt.next_cursor);
            self.accepted_since_snapshot = self
                .accepted_since_snapshot
                .saturating_add(receipt.inserted_ids.len());
            (fanout, self.capture_pending_snapshot_if_due())
        } else {
            (Vec::new(), None)
        };
        Ok(DeferredThinUndoMarkResult {
            mark_id: undone.mark_id,
            undo_depth: undone.undo_depth as u64,
            redo_depth: undone.redo_depth as u64,
            change_ids: undone.change_ids,
            state_snapshot,
            patches: undone.patches,
            can_undo: undone.can_undo,
            can_redo: undone.can_redo,
            fanout_changes,
            receipt: persist_receipt,
            pending_snapshot,
        })
    }

    pub fn lineage(&self) -> &collab_provider::ScopeLineage {
        &self.lineage
    }

    fn evaluate_seal_preconditions(
        &self,
        expected_state_hash: Option<KernelStateHash>,
        expected_cursor: Option<u64>,
    ) -> RelayResult<()> {
        if let Some(expected) = expected_state_hash {
            let actual = self.state_hash()?;
            if actual != expected {
                return Err(RelayError::CommandRejected(
                    CollabError::PreconditionFailed {
                        reason: format!(
                            "index=0; kind=state_hash; expected={}; actual={}; detail=seal_state_hash_mismatch;",
                            expected.to_hex(),
                            actual.to_hex(),
                        ),
                    },
                ));
            }
        }
        if let Some(expected) = expected_cursor {
            let actual = self.recovered_cursor.unwrap_or(0);
            if actual != expected {
                return Err(RelayError::CommandRejected(
                    CollabError::PreconditionFailed {
                        reason: format!(
                            "index=0; kind=ingest_cursor; expected={expected}; actual={actual}; detail=seal_cursor_mismatch;",
                        ),
                    },
                ));
            }
        }
        Ok(())
    }

    /// Composes a 1-to-1 injective [`collab_types::SuccessorIdMap`] when restoring a checkpoint
    /// from an ancestor scope `chain[0]` while sealing the active scope `chain[chain.len() - 1]`.
    ///
    /// - For every component/text in the restored checkpoint that survived along `chain` into the
    ///   active scope as `curr_id`, emits `curr_id -> new_id` (re-keying live threads cleanly).
    /// - For every component/text in the restored checkpoint that was deleted in an intermediate
    ///   scope before the active scope (and is now revived by the restore), emits `anc_id -> new_id`
    ///   (provided `anc_id` does not collide with any live `curr_id` key).
    fn compose_predecessor_successor_id_map(
        &self,
        chain_from_anc_to_curr: &[ScopeId],
        anc_to_new: &collab_types::SuccessorIdMap,
    ) -> RelayResult<collab_types::SuccessorIdMap> {
        if chain_from_anc_to_curr.len() <= 1 {
            return Ok(anc_to_new.clone());
        }
        let mut hop_maps = Vec::with_capacity(chain_from_anc_to_curr.len() - 1);
        for &scope_id in &chain_from_anc_to_curr[..chain_from_anc_to_curr.len() - 1] {
            let decoded = match self
                .provider
                .read_successor_id_map(self.document_id, scope_id)?
            {
                Some(bytes) if !bytes.is_empty() => Some(
                    collab_history::decode_successor_id_map(&bytes)
                        .map_err(RelayError::InvalidChange)?,
                ),
                _ => None,
            };
            hop_maps.push(decoded);
        }

        let mut composed_components = BTreeMap::new();
        let mut revived_components = Vec::new();
        for (&anc_id, &new_id) in &anc_to_new.components {
            let mut cur = Some(anc_id);
            for hop in &hop_maps {
                cur = match (cur, hop) {
                    (Some(id), Some(map)) => map.components.get(&id).copied(),
                    _ => None,
                };
            }
            if let Some(curr_id) = cur {
                composed_components.insert(curr_id, new_id);
            } else {
                revived_components.push((anc_id, new_id));
            }
        }
        for (anc_id, new_id) in revived_components {
            composed_components.entry(anc_id).or_insert(new_id);
        }

        let mut composed_texts = BTreeMap::new();
        let mut revived_texts = Vec::new();
        for (&anc_id, &new_id) in &anc_to_new.texts {
            let mut cur = Some(anc_id);
            for hop in &hop_maps {
                cur = match (cur, hop) {
                    (Some(id), Some(map)) => map.texts.get(&id).copied(),
                    _ => None,
                };
            }
            if let Some(curr_id) = cur {
                composed_texts.insert(curr_id, new_id);
            } else {
                revived_texts.push((anc_id, new_id));
            }
        }
        for (anc_id, new_id) in revived_texts {
            composed_texts.entry(anc_id).or_insert(new_id);
        }

        let mut composed_comments = BTreeMap::new();
        let mut revived_comments = Vec::new();
        for (&anc_id, &new_id) in &anc_to_new.comments {
            let mut cur = Some(anc_id);
            for hop in &hop_maps {
                cur = match (cur, hop) {
                    (Some(id), Some(map)) => map.comments.get(&id).copied(),
                    _ => None,
                };
            }
            if let Some(curr_id) = cur {
                composed_comments.insert(curr_id, new_id);
            } else {
                revived_comments.push((anc_id, new_id));
            }
        }
        for (anc_id, new_id) in revived_comments {
            composed_comments.entry(anc_id).or_insert(new_id);
        }

        Ok(collab_types::SuccessorIdMap {
            components: composed_components,
            texts: composed_texts,
            comments: composed_comments,
            seed_text_runs: anc_to_new.seed_text_runs.clone(),
        })
    }

    pub fn seal_and_seed_successor(
        &mut self,
        successor_document_id: DocumentId,
        successor_scope_id: ScopeId,
    ) -> RelayResult<collab_provider::ScopeLineage> {
        self.seal_and_seed_successor_outcome(successor_document_id, successor_scope_id)
            .map(|outcome| outcome.lineage)
    }

    pub fn seal_and_seed_successor_outcome(
        &mut self,
        successor_document_id: DocumentId,
        successor_scope_id: ScopeId,
    ) -> RelayResult<SealOutcome> {
        self.seal_and_seed_successor_outcome_with_preconditions(
            successor_document_id,
            successor_scope_id,
            SealPreconditions::default(),
        )
    }

    pub fn seal_and_seed_successor_outcome_with_preconditions(
        &mut self,
        successor_document_id: DocumentId,
        successor_scope_id: ScopeId,
        preconditions: SealPreconditions,
    ) -> RelayResult<SealOutcome> {
        self.runtime.clear_last_error();
        if (successor_document_id, successor_scope_id) == (self.document_id, self.scope_id) {
            return Err(RelayError::InvalidChange(CollabError::InvalidRange));
        }
        if let Some(existing) = &self.lineage.seal {
            if (existing.successor_document_id, existing.successor_scope_id)
                == (successor_document_id, successor_scope_id)
            {
                let successor_id_map_cbor = match existing.successor_id_map.clone() {
                    Some(bytes) => bytes,
                    None => self
                        .provider
                        .read_successor_id_map(self.document_id, self.scope_id)?
                        .unwrap_or_default(),
                };
                return Ok(SealOutcome {
                    lineage: self.lineage.clone(),
                    successor_id_map_cbor,
                });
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
        self.evaluate_seal_preconditions(
            preconditions.expected_state_hash,
            preconditions.expected_cursor,
        )?;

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
        let successor_id_map_cbor = collab_history::encode_successor_id_map(&seeded.id_map)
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
            successor_id_map: None,
            seal_reason: collab_provider::SealReason::LimitOrCompaction,
        }
        .with_successor_id_map(successor_id_map_cbor.clone());

        // If this room is fenced by a lease, verify the predecessor lease before touching the
        // successor scope so a fenced-out relay cannot leave orphan seed records behind.
        if let Some(lease) = self.active_lease.as_ref() {
            self.provider
                .verify_room_lease(self.document_id, self.scope_id, lease)?;
        }

        // Step A: Record predecessor link on successor scope BEFORE sealing predecessor.
        match self
            .provider
            .record_scope_predecessor_fenced(pred_record, None)
        {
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
        let receipt = self.provider.append_validated_batch_fenced(
            successor_document_id,
            successor_scope_id,
            &seeded_arc_records,
            None,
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
                lease: None,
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

        // Step C: Durably seal the predecessor scope (fenced by active_lease when present).
        match self
            .provider
            .seal_scope_fenced(seal_record.clone(), self.active_lease.as_ref())
        {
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
        Ok(SealOutcome {
            lineage: self.lineage.clone(),
            successor_id_map_cbor,
        })
    }

    /// Creates a host-named checkpoint pinning the room's current state (`ADR-0030` Item 9).
    ///
    /// Reuses the latest persisted snapshot when its `ingest_cursor` and verified `state_hash`
    /// already match the room's current tip; otherwise persists a fresh CAS snapshot fenced by
    /// `active_lease` and pins its generation via `create_checkpoint_fenced`.
    pub fn create_checkpoint(
        &mut self,
        label: String,
        created_by: Option<String>,
    ) -> RelayResult<collab_provider::CheckpointRecord> {
        if label.len() > collab_provider::MAX_CHECKPOINT_LABEL_BYTES {
            return Err(RelayError::PolicyRefused {
                code: "InvalidFrame",
                detail: "reason=checkpoint_label_too_long;".to_owned(),
            });
        }
        if let Some(lease) = self.active_lease.as_ref() {
            self.provider
                .verify_room_lease(self.document_id, self.scope_id, lease)?;
        } else if self
            .provider
            .is_scope_purged(self.document_id, self.scope_id)?
        {
            return Err(RelayError::Provider(ProviderError::ScopePurged {
                document_id: self.document_id,
                scope_id: self.scope_id,
            }));
        }
        let current_state_hash = self.state_hash()?;
        let current_cursor = self.recovered_cursor.unwrap_or(0);
        let match_or_sync_latest = |room: &mut Self| -> RelayResult<Option<u64>> {
            match room
                .provider
                .read_latest_snapshot(room.document_id, room.scope_id)?
            {
                Some(latest) => {
                    room.snapshot_generation = room.snapshot_generation.max(latest.generation);
                    if latest.ingest_cursor == current_cursor {
                        match Snapshot::decode_canonical(&latest.snapshot_bytes)
                            .and_then(|snap| snap.state_hash())
                        {
                            Ok(hash) if hash == current_state_hash => Ok(Some(latest.generation)),
                            _ => Ok(None),
                        }
                    } else {
                        Ok(None)
                    }
                }
                None => Ok(None),
            }
        };
        let snapshot_generation = match match_or_sync_latest(self)? {
            Some(gen) => gen,
            None => {
                let mut retried_after_loss = false;
                loop {
                    match self.persist_snapshot() {
                        SnapshotWriteOutcome::Persisted { generation }
                        | SnapshotWriteOutcome::CompactionFailed { generation, .. } => {
                            break generation;
                        }
                        SnapshotWriteOutcome::WriteFailed(error) => {
                            return Err(RelayError::Provider(error));
                        }
                        SnapshotWriteOutcome::EncodeFailed(error)
                        | SnapshotWriteOutcome::RoundTripRefused(error) => {
                            return Err(RelayError::InvalidChange(error));
                        }
                        SnapshotWriteOutcome::Lost => {
                            // Re-sync `snapshot_generation` from the provider's latest snapshot:
                            // if a concurrent background snapshot task landed the exact current
                            // state, adopt its generation; otherwise retry CAS once against the
                            // synced generation.
                            if let Some(gen) = match_or_sync_latest(self)? {
                                break gen;
                            }
                            if !retried_after_loss {
                                retried_after_loss = true;
                                continue;
                            }
                            return Err(RelayError::Provider(ProviderError::Database(
                                "snapshot CAS lost while creating checkpoint".into(),
                            )));
                        }
                    }
                }
            }
        };
        let record = collab_provider::CheckpointRecord {
            document_id: self.document_id,
            scope_id: self.scope_id,
            checkpoint_id: collab_provider::CheckpointId::random(),
            snapshot_generation,
            state_hash: current_state_hash,
            ingest_cursor: current_cursor,
            label,
            created_by,
            created_at_unix_secs: 0,
        };
        self.provider
            .create_checkpoint_fenced(record, self.active_lease.as_ref())
            .map_err(RelayError::Provider)
    }

    /// Lists all named checkpoints for this room ordered ascending by `(snapshot_generation, checkpoint_id)`.
    pub fn list_checkpoints(&self) -> RelayResult<Vec<collab_provider::CheckpointRecord>> {
        self.provider
            .list_checkpoints(self.document_id, self.scope_id)
            .map_err(RelayError::Provider)
    }

    /// Deletes a named checkpoint from this room (fenced by `active_lease`), returning `true` if
    /// it existed.
    pub fn delete_checkpoint(
        &mut self,
        checkpoint_id: collab_provider::CheckpointId,
    ) -> RelayResult<bool> {
        self.provider
            .delete_checkpoint_fenced(
                self.document_id,
                self.scope_id,
                checkpoint_id,
                self.active_lease.as_ref(),
            )
            .map_err(RelayError::Provider)
    }

    /// Seals this room and seeds `(successor_document_id, successor_scope_id)` from the pinned
    /// snapshot of `checkpoint_id` (`ADR-0030` Item 9), returning only the updated [`ScopeLineage`].
    pub fn seal_from_checkpoint(
        &mut self,
        checkpoint_id: collab_provider::CheckpointId,
        successor_document_id: DocumentId,
        successor_scope_id: ScopeId,
    ) -> RelayResult<collab_provider::ScopeLineage> {
        self.seal_from_checkpoint_outcome(checkpoint_id, successor_document_id, successor_scope_id)
            .map(|outcome| outcome.lineage)
    }

    /// Seals this room and seeds `(successor_document_id, successor_scope_id)` from the pinned
    /// snapshot of `checkpoint_id` (`ADR-0030` Item 9).
    ///
    /// Permitted regardless of `SealPolicy::TriggeredByLimit`. Records `SealReason::CheckpointRestore`
    /// on the sealed scope (blocking silent `PlanReapply` of pre-restore offline changes) and embeds
    /// `arcanine.checkpoint-restore.v1` in the successor's genesis change metadata alongside
    /// `predecessor` lineage and carried-forward canonical `scope_policy` (op `132`).
    pub fn seal_from_checkpoint_outcome(
        &mut self,
        checkpoint_id: collab_provider::CheckpointId,
        successor_document_id: DocumentId,
        successor_scope_id: ScopeId,
    ) -> RelayResult<SealOutcome> {
        self.seal_from_checkpoint_outcome_with_options(
            checkpoint_id,
            successor_document_id,
            successor_scope_id,
            SealFromCheckpointOptions::default(),
        )
    }

    pub fn seal_from_checkpoint_outcome_with_options(
        &mut self,
        checkpoint_id: collab_provider::CheckpointId,
        successor_document_id: DocumentId,
        successor_scope_id: ScopeId,
        options: SealFromCheckpointOptions,
    ) -> RelayResult<SealOutcome> {
        self.runtime.clear_last_error();
        if (successor_document_id, successor_scope_id) == (self.document_id, self.scope_id) {
            return Err(RelayError::InvalidChange(CollabError::InvalidRange));
        }
        if let Some(existing) = &self.lineage.seal {
            let same_target = (existing.successor_document_id, existing.successor_scope_id)
                == (successor_document_id, successor_scope_id);
            let same_checkpoint = matches!(
                existing.seal_reason,
                collab_provider::SealReason::CheckpointRestore {
                    checkpoint_id: existing_ckpt,
                    ..
                } if existing_ckpt == checkpoint_id
            );
            if same_target && same_checkpoint {
                let successor_id_map_cbor = match existing.successor_id_map.clone() {
                    Some(bytes) => bytes,
                    None => self
                        .provider
                        .read_successor_id_map(self.document_id, self.scope_id)?
                        .unwrap_or_default(),
                };
                return Ok(SealOutcome {
                    lineage: self.lineage.clone(),
                    successor_id_map_cbor,
                });
            }
            return Err(RelayError::DocumentSealed {
                seal: Box::new(existing.clone()),
            });
        }

        // Verify the active lease (or purge state) BEFORE reading/seeding the successor scope.
        if let Some(lease) = self.active_lease.as_ref() {
            self.provider
                .verify_room_lease(self.document_id, self.scope_id, lease)?;
        } else if self
            .provider
            .is_scope_purged(self.document_id, self.scope_id)?
        {
            return Err(RelayError::Provider(ProviderError::ScopePurged {
                document_id: self.document_id,
                scope_id: self.scope_id,
            }));
        }

        self.evaluate_seal_preconditions(options.expected_state_hash, options.expected_cursor)?;

        let (owner_scope_id, checkpoint, lineage_chain) = resolve_checkpoint_in_document_lineage(
            &self.provider,
            self.document_id,
            self.scope_id,
            checkpoint_id,
            options.source_scope_id,
        )?;
        let snapshot_record = self
            .provider
            .read_snapshot_by_generation(
                self.document_id,
                owner_scope_id,
                checkpoint.snapshot_generation,
            )?
            .ok_or_else(|| {
                ProviderError::CorruptStore(format!(
                    "pinned snapshot generation {} missing for checkpoint {}",
                    checkpoint.snapshot_generation, checkpoint_id
                ))
            })?;
        verify_covering_snapshot(self.document_id, owner_scope_id, &snapshot_record)?;
        let ckpt_snapshot =
            Snapshot::decode_canonical(&snapshot_record.snapshot_bytes).map_err(|error| {
                ProviderError::CorruptStore(format!(
                    "checkpoint snapshot failed canonical decode: {error}"
                ))
            })?;
        let restored_state_hash = ckpt_snapshot.state_hash().map_err(|error| {
            ProviderError::CorruptStore(format!(
                "checkpoint snapshot failed canonical state hash verification: {error}"
            ))
        })?;
        if restored_state_hash != checkpoint.state_hash {
            return Err(RelayError::Provider(ProviderError::CorruptStore(
                "checkpoint state_hash does not match pinned snapshot".into(),
            )));
        }

        let live_snapshot = self.runtime.current_snapshot();
        let sealed_state_hash = live_snapshot
            .state_hash()
            .map_err(RelayError::InvalidChange)?;
        let sealed_heads = live_snapshot.version().heads.clone();
        let sealed_ingest_cursor = self.recovered_cursor.unwrap_or(0);

        let restore_meta = collab_runtime::CheckpointRestoreExtension {
            checkpoint_id: *checkpoint_id.as_bytes(),
            restored_state_hash,
        };
        let seeded = collab_runtime::seed_successor_from_snapshot_with_restore_metadata(
            &ckpt_snapshot,
            successor_document_id,
            successor_scope_id,
            self.relay_actor_id,
            Some(restore_meta),
        )
        .map_err(RelayError::InvalidChange)?;
        let composed_id_map =
            self.compose_predecessor_successor_id_map(&lineage_chain, &seeded.id_map)?;
        let successor_id_map_cbor = collab_history::encode_successor_id_map(&composed_id_map)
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
            successor_id_map: None,
            seal_reason: collab_provider::SealReason::CheckpointRestore {
                checkpoint_id,
                restored_state_hash,
            },
        }
        .with_successor_id_map(successor_id_map_cbor.clone());

        // Step A: Record predecessor link on successor scope BEFORE sealing predecessor.
        match self
            .provider
            .record_scope_predecessor_fenced(pred_record, None)
        {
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
        let receipt = self.provider.append_validated_batch_fenced(
            successor_document_id,
            successor_scope_id,
            &seeded_arc_records,
            None,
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
                lease: None,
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

        // Step C: Durably seal the predecessor scope (fenced by active_lease when present).
        match self
            .provider
            .seal_scope_fenced(seal_record.clone(), self.active_lease.as_ref())
        {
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
        Ok(SealOutcome {
            lineage: self.lineage.clone(),
            successor_id_map_cbor,
        })
    }

    pub fn capture_sealed_reapply_context(&self) -> RelayResult<SealedReapplyContext> {
        let seal = self
            .lineage
            .seal
            .as_ref()
            .ok_or(RelayError::NotSealed)?
            .clone();
        if matches!(
            seal.seal_reason,
            collab_provider::SealReason::CheckpointRestore { .. }
        ) {
            return Err(RelayError::PolicyRefused {
                code: "PolicyRefused",
                detail: "reason=checkpoint_restore_blocks_reapply".to_owned(),
            });
        }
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

    pub fn thin_budget_report(&self, actor_id: ActorId) -> RelayResult<ThinReadResult> {
        if !self.thin_sessions.contains_key(&actor_id) {
            return Err(RelayError::UnknownThinSession(actor_id));
        }
        let (state_hash, view_cbor) = self.read_budget_report_cbor()?;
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
            lease: self.active_lease,
        })
    }

    /// Captures and persists a snapshot immediately (fenced by `active_lease` when present),
    /// advancing `snapshot_generation` and compacting proven history when configured.
    pub fn persist_snapshot(&mut self) -> SnapshotWriteOutcome {
        let pending = PendingSnapshotWrite {
            document_id: self.document_id,
            scope_id: self.scope_id,
            expected_generation: self.snapshot_generation,
            ingest_cursor: self.recovered_cursor.unwrap_or(0),
            snapshot: self.runtime.capture_snapshot_unencoded(),
            covered_base: self.runtime.capture_rebuild_base(),
            lease: self.active_lease,
        };
        let persist_result = pending.persist(&self.provider);
        self.apply_snapshot_write_result(pending, persist_result)
    }

    #[cfg(test)]
    fn write_snapshot_record(&mut self) -> SnapshotWriteOutcome {
        self.persist_snapshot()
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

fn validate_embedded_principals(
    submitted: &BTreeMap<ChangeId, Arc<ChangeRecord>>,
    policy: Option<EmbeddedPrincipalPolicy<'_>>,
) -> RelayResult<()> {
    let Some(policy) = policy else {
        return Ok(());
    };
    for record in submitted.values() {
        let meta = record.body().metadata();
        match meta.principal_id.as_ref() {
            Some(MetadataValue::Text(subject)) if subject == policy.expected_subject => {}
            Some(_) => {
                return Err(RelayError::Forbidden {
                    detail: "reason=principal_mismatch;".to_owned(),
                });
            }
            None if policy.allow_unattributed => {}
            None => {
                return Err(RelayError::Forbidden {
                    detail: "reason=principal_required;".to_owned(),
                });
            }
        }
        if let Some(expected_origin) = policy.expected_origin {
            if meta.origin.as_deref() != Some(expected_origin) {
                return Err(RelayError::Forbidden {
                    detail: "reason=origin_mismatch;".to_owned(),
                });
            }
        } else if let Some(allowed) = policy.allowed_origins {
            let actual = meta.origin.as_deref();
            if !actual.is_some_and(|origin| allowed.iter().any(|candidate| candidate == origin)) {
                return Err(RelayError::Forbidden {
                    detail: "reason=origin_not_allowed;".to_owned(),
                });
            }
        }
        let actual_acting_for = meta.acting_for();
        match (policy.expected_acting_for, actual_acting_for) {
            (Some(expected), Some(actual)) if actual == expected => {}
            (Some(_), _) => {
                return Err(RelayError::Forbidden {
                    detail: "reason=acting_for_mismatch;".to_owned(),
                });
            }
            (None, Some(_)) => {
                return Err(RelayError::Forbidden {
                    detail: "reason=acting_for_not_authorized;".to_owned(),
                });
            }
            (None, None) => {}
        }
    }
    Ok(())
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

enum ThinPersistError {
    Provider(ProviderError),
    ScopePolicy(ScopePolicyRefusal),
    Runtime(CollabError),
}

fn map_scope_policy_refusal(refusal: ScopePolicyRefusal) -> RelayError {
    match refusal {
        ScopePolicyRefusal::StructuralPermissionRequired { detail, .. } => {
            RelayError::Forbidden { detail }
        }
        ScopePolicyRefusal::PolicyViolation { code, detail, .. } => RelayError::PolicyRefused {
            code: "PolicyRefused",
            detail: format!("policy={code}; {detail}"),
        },
    }
}

fn commands_may_touch_scope_policy(commands: &[Command]) -> bool {
    commands.iter().any(|cmd| {
        matches!(
            cmd,
            Command::SetScopePolicy(_)
                | Command::AppendRegistryDefinitions { .. }
                | Command::CreateComponent { .. }
                | Command::AttachComponent { .. }
                | Command::MoveComponent { .. }
                | Command::RestoreComponent { .. }
        )
    })
}

fn is_scope_policy_structural_error(message: &str) -> bool {
    message.contains("scope_policy.")
        || message.contains("scope policy")
        || message.starts_with("reason=text_policy_override_violation;")
}

fn map_thin_runtime_error(error: CollabError) -> RelayError {
    match error {
        CollabError::PermissionDenied { reason } => RelayError::Forbidden { detail: reason },
        CollabError::Structural(detail) if is_scope_policy_structural_error(&detail) => {
            RelayError::PolicyRefused {
                code: "PolicyRefused",
                detail,
            }
        }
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

fn map_staged_commit_error(error: StagedCommitError<ThinPersistError>) -> RelayError {
    match error {
        StagedCommitError::Runtime(error) => map_thin_runtime_error(error),
        StagedCommitError::ConflictingDefinitions => RelayError::PolicyRefused {
            code: "DefinitionKeyConflict",
            detail: "the command appends a definition whose key another definition holds"
                .to_owned(),
        },
        StagedCommitError::Persist(ThinPersistError::Provider(error)) => {
            RelayError::Provider(error)
        }
        StagedCommitError::Persist(ThinPersistError::ScopePolicy(refusal)) => {
            map_scope_policy_refusal(refusal)
        }
        StagedCommitError::Persist(ThinPersistError::Runtime(error)) => {
            map_thin_runtime_error(error)
        }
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
                            inserted_cursors: changes
                                .iter()
                                .enumerate()
                                .map(|(idx, record)| {
                                    (record.id(), 1_000 - changes.len() as u64 + 1 + idx as u64)
                                })
                                .collect(),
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
            assert_eq!(total_reads, 10 + 10 + 15);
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

    #[test]
    fn scope_policy_enforces_structural_privileges_policy_refusals_and_successor_carry_forward() {
        use collab_history::{
            decode_created_identities, decode_scope_policy_view, encode_host_command,
            encode_host_step, encode_read_query, HostCommand, ReadQuery,
        };
        use collab_snapshot::kernel::{
            ComponentDefinition, ComponentDefinitionKey, ComponentRegistry,
        };
        use collab_types::{
            AnchorAssociation, AtomRef, BlockRef, CanonicalValue, ComponentCreate,
            ComponentPlacementOp, ComponentSetField, CreatedIdentity, DefinitionKey,
            MarkBoundaryMode, MarkValue, PinnedDefinitionKey, PlacementAction, PlacementTarget,
            ProtectedAction, ProtectedDefinitionRule, ScopePolicyV1, ScopeRootLeading,
            ScopeRootLeadingEntry, ScopeRootPolicy, TextMarkSpan, TextPolicyOverride,
        };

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

        fn official_pin(type_id: &str) -> PinnedDefinitionKey {
            let key = ComponentDefinitionKey {
                type_id: type_id.to_owned(),
                schema_version: 1,
            };
            let official = ComponentRegistry::official();
            let def = official.definition(&key).unwrap();
            PinnedDefinitionKey {
                type_id: type_id.to_owned(),
                schema_version: 1,
                definition_hash: def.hash(),
            }
        }

        let section_manifest = cv_map(vec![
            ("manifest_format", CanonicalValue::Int(1)),
            (
                "type_id",
                CanonicalValue::Text("com.irrumpe.section".into()),
            ),
            ("schema_version", CanonicalValue::Int(1)),
            (
                "state_profile",
                CanonicalValue::Text("core.generic.v1".into()),
            ),
            ("capabilities", CanonicalValue::Array(Vec::new())),
            (
                "fields",
                cv_map(vec![
                    (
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
                    ),
                    (
                        "title",
                        cv_map(vec![
                            ("kind", CanonicalValue::Text("profile_state".into())),
                            ("state_class", CanonicalValue::Text("replicated".into())),
                            (
                                "value_schema",
                                cv_map(vec![
                                    ("type", CanonicalValue::Text("text".into())),
                                    ("max_bytes", CanonicalValue::Int(128)),
                                ]),
                            ),
                            ("required", CanonicalValue::Bool(false)),
                            ("immutable", CanonicalValue::Bool(false)),
                        ]),
                    ),
                ]),
            ),
            (
                "slots",
                cv_map(vec![(
                    "content",
                    cv_map(vec![
                        ("allowed_definitions", CanonicalValue::Array(Vec::new())),
                        (
                            "allowed_capabilities",
                            CanonicalValue::Array(vec![CanonicalValue::Text(
                                "core.flow-block".into(),
                            )]),
                        ),
                        ("min", CanonicalValue::Int(0)),
                        ("max", CanonicalValue::Null),
                    ]),
                )]),
            ),
            ("commands", CanonicalValue::Array(Vec::new())),
            ("anchors", CanonicalValue::Array(Vec::new())),
            (
                "migration_policy",
                CanonicalValue::Text("explicit_only".into()),
            ),
        ]);
        let section_def = ComponentDefinition::from_manifest(section_manifest.clone()).unwrap();
        let section_pin = PinnedDefinitionKey {
            type_id: section_def.key().type_id.clone(),
            schema_version: section_def.key().schema_version,
            definition_hash: section_def.hash(),
        };
        let heading_pin = official_pin("core.heading");
        let paragraph_pin = official_pin("core.paragraph");
        let code_pin = official_pin("core.code-block");

        let policy = ScopePolicyV1 {
            scope_root: Some(ScopeRootPolicy {
                allowed_definitions: vec![DefinitionKey::new("com.irrumpe.section", 1)],
                allowed_capabilities: Vec::new(),
                max: Some(64),
                leading: Some(ScopeRootLeading {
                    entries: vec![
                        ScopeRootLeadingEntry {
                            definition: DefinitionKey::new("core.heading", 1),
                            field_equals: BTreeMap::from([(
                                "level".into(),
                                CanonicalValue::Int(1),
                            )]),
                            empty_texts: BTreeSet::new(),
                        },
                        ScopeRootLeadingEntry {
                            definition: DefinitionKey::new("core.paragraph", 1),
                            field_equals: BTreeMap::new(),
                            empty_texts: BTreeSet::from(["text".into()]),
                        },
                    ],
                    max: 4,
                }),
            }),
            protected_definitions: vec![ProtectedDefinitionRule {
                definition: DefinitionKey::new("com.irrumpe.section", 1),
                protected_actions: BTreeSet::from([
                    ProtectedAction::Create,
                    ProtectedAction::Attach,
                    ProtectedAction::Move,
                    ProtectedAction::Detach,
                    ProtectedAction::Tombstone,
                    ProtectedAction::Restore,
                ]),
                protected_fields: BTreeSet::from(["title".into()]),
            }],
            text_policy_overrides: vec![TextPolicyOverride {
                definition: DefinitionKey::new("core.heading", 1),
                field: "text".into(),
                allowed_marks: Some(BTreeSet::from(["core.bold".into(), "core.italic".into()])),
                allowed_inlines: Some(BTreeSet::new()),
            }],
        };

        let doc_id = document(220);
        let scope_id = scope(220);
        let provider = MemoryProvider::default();
        let mut relay = RelayRoom::recover(
            provider.clone(),
            doc_id,
            scope_id,
            actor(250),
            RelayRoomConfig {
                seal_policy: SealPolicy::Anytime,
                ..RelayRoomConfig::default()
            },
        )
        .unwrap();
        let thin_session = relay.open_thin_session().unwrap().actor_id;

        let persisted_count = |p: &MemoryProvider, d: DocumentId, s: ScopeId| -> usize {
            p.load_after_cursor(d, s, None, usize::MAX)
                .unwrap()
                .records
                .len()
        };

        // 1. Standard (non-structural) privileges cannot set scope_policy over embedded OR thin.
        let mut admin_client = DocumentRuntime::new(doc_id, scope_id, actor(1))
            .with_authoring_privileges(AuthoringPrivileges::structural());
        let set_policy_commit = admin_client
            .transact(
                TransactionMetadata::default(),
                &[Command::SetScopePolicy(policy.clone())],
            )
            .unwrap();
        let err = relay
            .submit_changes_with_privileges(
                std::slice::from_ref(&set_policy_commit.outbound_change),
                AuthoringPrivileges::standard(),
            )
            .unwrap_err();
        assert!(matches!(err, RelayError::Forbidden { .. }), "got {err:?}");
        assert_eq!(persisted_count(&provider, doc_id, scope_id), 0);

        let set_policy_cbor = encode_host_step(&Command::SetScopePolicy(policy.clone())).unwrap();
        let err = relay
            .execute_thin_command_with_privileges(
                thin_session,
                &set_policy_cbor,
                false,
                None,
                AuthoringPrivileges::standard(),
            )
            .unwrap_err();
        assert!(matches!(err, RelayError::Forbidden { .. }), "got {err:?}");
        assert_eq!(persisted_count(&provider, doc_id, scope_id), 0);
        // RAII guard must keep room runtime at default standard privileges after error.
        assert_eq!(
            relay.runtime().authoring_privileges(),
            AuthoringPrivileges::standard()
        );

        // 2. Structural privilege sets scope_policy, registers section manifest, and seeds
        //    leading [h1(level=1), empty paragraph] + section("intro") via embedded + thin.
        relay
            .submit_changes_with_privileges(
                std::slice::from_ref(&set_policy_commit.outbound_change),
                AuthoringPrivileges::structural(),
            )
            .unwrap();
        let read_view = relay
            .thin_read(
                thin_session,
                &encode_read_query(&ReadQuery::ScopePolicy).unwrap(),
            )
            .unwrap();
        let active_state = decode_scope_policy_view(&read_view.view_cbor)
            .unwrap()
            .expect("scope policy must be active");
        assert_eq!(active_state.effective(), Some(&policy));

        let reg_commit = admin_client
            .transact(
                TransactionMetadata::default(),
                &[Command::AppendRegistryDefinitions {
                    definitions: vec![section_manifest.clone()],
                }],
            )
            .unwrap();
        relay
            .submit_changes_with_privileges(
                std::slice::from_ref(&reg_commit.outbound_change),
                AuthoringPrivileges::structural(),
            )
            .unwrap();

        // Seed leading h1(level=1) + empty spacer paragraph + section("intro").
        let h1_create = admin_client
            .transact(
                TransactionMetadata::default(),
                &[Command::CreateComponent {
                    definition: heading_pin.clone(),
                    initial_fields: BTreeMap::from([("level".into(), CanonicalValue::Int(1))]),
                    references: BTreeMap::new(),
                }],
            )
            .unwrap();
        let h1_id = h1_create
            .created
            .iter()
            .find_map(|c| match c {
                CreatedIdentity::Component(id) => Some(*id),
                _ => None,
            })
            .unwrap();
        let h1_text_id = h1_create
            .created
            .iter()
            .find_map(|c| match c {
                CreatedIdentity::Text(text_id) => Some(*text_id),
                _ => None,
            })
            .unwrap();
        let h1_attach = admin_client
            .transact(
                TransactionMetadata::default(),
                &[
                    Command::AttachComponent {
                        component_id: h1_id,
                        target: PlacementTarget::ScopeRoot,
                        before: BlockRef::Start,
                        after: BlockRef::End,
                    },
                    Command::InsertText {
                        text_id: h1_text_id,
                        scalar_index: 0,
                        text: "Doc Title".into(),
                    },
                ],
            )
            .unwrap();
        let spacer_create = admin_client
            .transact(
                TransactionMetadata::default(),
                &[Command::CreateComponent {
                    definition: paragraph_pin.clone(),
                    initial_fields: BTreeMap::new(),
                    references: BTreeMap::new(),
                }],
            )
            .unwrap();
        let spacer_id = spacer_create
            .created
            .iter()
            .find_map(|c| match c {
                CreatedIdentity::Component(id) => Some(*id),
                _ => None,
            })
            .unwrap();
        let spacer_text_id = spacer_create
            .created
            .iter()
            .find_map(|c| match c {
                CreatedIdentity::Text(text_id) => Some(*text_id),
                _ => None,
            })
            .unwrap();
        let spacer_attach = admin_client
            .transact(
                TransactionMetadata::default(),
                &[Command::AttachComponent {
                    component_id: spacer_id,
                    target: PlacementTarget::ScopeRoot,
                    before: BlockRef::Component(h1_id),
                    after: BlockRef::End,
                }],
            )
            .unwrap();
        let sec_create = admin_client
            .transact(
                TransactionMetadata::default(),
                &[Command::CreateComponent {
                    definition: section_pin.clone(),
                    initial_fields: BTreeMap::from([
                        ("section_key".into(), CanonicalValue::Text("intro".into())),
                        ("title".into(), CanonicalValue::Text("Intro".into())),
                    ]),
                    references: BTreeMap::new(),
                }],
            )
            .unwrap();
        let sec_id = sec_create
            .created
            .iter()
            .find_map(|c| match c {
                CreatedIdentity::Component(id) => Some(*id),
                _ => None,
            })
            .unwrap();
        let sec_attach = admin_client
            .transact(
                TransactionMetadata::default(),
                &[Command::AttachComponent {
                    component_id: sec_id,
                    target: PlacementTarget::ScopeRoot,
                    before: BlockRef::Component(spacer_id),
                    after: BlockRef::End,
                }],
            )
            .unwrap();
        relay
            .submit_changes_with_privileges(
                &[
                    h1_create.outbound_change,
                    h1_attach.outbound_change,
                    spacer_create.outbound_change,
                    spacer_attach.outbound_change,
                    sec_create.outbound_change,
                    sec_attach.outbound_change,
                ],
                AuthoringPrivileges::structural(),
            )
            .unwrap();

        // Thin structural command creates a second section ("body") undoably, and verify
        // standard privilege cannot thin_undo a protected section creation!
        let thin_sec_res = relay
            .execute_thin_command_with_privileges(
                thin_session,
                &encode_host_step(&Command::CreateComponent {
                    definition: section_pin.clone(),
                    initial_fields: BTreeMap::from([(
                        "section_key".into(),
                        CanonicalValue::Text("body".into()),
                    )]),
                    references: BTreeMap::new(),
                })
                .unwrap(),
                true,
                None,
                AuthoringPrivileges::structural(),
            )
            .unwrap();
        let thin_sec_id = decode_created_identities(&thin_sec_res.created_cbor)
            .unwrap()
            .into_iter()
            .find_map(|c| match c {
                CreatedIdentity::Component(id) => Some(id),
                _ => None,
            })
            .unwrap();
        relay
            .execute_thin_command_with_privileges(
                thin_session,
                &encode_host_step(&Command::AttachComponent {
                    component_id: thin_sec_id,
                    target: PlacementTarget::ScopeRoot,
                    before: BlockRef::Component(sec_id),
                    after: BlockRef::End,
                })
                .unwrap(),
                false,
                None,
                AuthoringPrivileges::structural(),
            )
            .unwrap();
        let count_before_undo_refusal = persisted_count(&provider, doc_id, scope_id);
        let undo_err = relay
            .thin_undo_with_privileges(thin_session, AuthoringPrivileges::standard())
            .unwrap_err();
        assert!(
            matches!(undo_err, RelayError::Forbidden { .. }),
            "thin_undo without structural must be refused on protected section, got {undo_err:?}"
        );
        assert_eq!(
            persisted_count(&provider, doc_id, scope_id),
            count_before_undo_refusal
        );

        // 3. Standard privilege is refused with Forbidden on protected actions/fields over thin,
        //    while editing a paragraph inside section's `content` slot succeeds!
        let count_before_forbidden = persisted_count(&provider, doc_id, scope_id);
        for forbidden_cmd in [
            Command::CreateComponent {
                definition: section_pin.clone(),
                initial_fields: BTreeMap::from([(
                    "section_key".into(),
                    CanonicalValue::Text("rogue".into()),
                )]),
                references: BTreeMap::new(),
            },
            Command::MoveComponent {
                component_id: sec_id,
                target: PlacementTarget::ScopeRoot,
                before: BlockRef::Component(thin_sec_id),
                after: BlockRef::End,
            },
            Command::DetachComponent {
                component_id: sec_id,
            },
            Command::TombstoneComponent {
                component_id: sec_id,
            },
            Command::SetField {
                component_id: sec_id,
                field: "title".into(),
                key: None,
                value: MarkValue::Set(CanonicalValue::Text("Hijacked".into())),
            },
        ] {
            let err = relay
                .execute_thin_command_with_privileges(
                    thin_session,
                    &encode_host_step(&forbidden_cmd).unwrap(),
                    false,
                    None,
                    AuthoringPrivileges::standard(),
                )
                .unwrap_err();
            assert!(matches!(err, RelayError::Forbidden { .. }), "got {err:?}");
        }
        assert_eq!(
            persisted_count(&provider, doc_id, scope_id),
            count_before_forbidden
        );

        let child_para = relay
            .execute_thin_command_with_privileges(
                thin_session,
                &encode_host_step(&Command::CreateComponent {
                    definition: paragraph_pin.clone(),
                    initial_fields: BTreeMap::new(),
                    references: BTreeMap::new(),
                })
                .unwrap(),
                false,
                None,
                AuthoringPrivileges::standard(),
            )
            .unwrap();
        let child_para_created = decode_created_identities(&child_para.created_cbor).unwrap();
        let child_para_id = child_para_created
            .iter()
            .find_map(|c| match c {
                CreatedIdentity::Component(id) => Some(*id),
                _ => None,
            })
            .unwrap();
        let child_para_text = child_para_created
            .iter()
            .find_map(|c| match c {
                CreatedIdentity::Text(text_id) => Some(*text_id),
                _ => None,
            })
            .unwrap();
        relay
            .execute_thin_command_with_privileges(
                thin_session,
                &encode_host_command(&HostCommand::Transaction(vec![
                    Command::AttachComponent {
                        component_id: child_para_id,
                        target: PlacementTarget::ComponentSlot {
                            parent: sec_id,
                            slot: "content".into(),
                        },
                        before: BlockRef::Start,
                        after: BlockRef::End,
                    },
                    Command::InsertText {
                        text_id: child_para_text,
                        scalar_index: 0,
                        text: "Editable content inside protected section".into(),
                    },
                ]))
                .unwrap(),
                false,
                None,
                AuthoringPrivileges::standard(),
            )
            .unwrap();

        // 4. All 6 Tier 2 policy violations are rejected with PolicyRefused and ZERO persistence
        //    on BOTH unauthenticated `submit_changes` AND unauthenticated `execute_thin_command`!
        let baseline_heads: Vec<ChangeId> = relay
            .runtime()
            .graph()
            .version()
            .heads
            .iter()
            .copied()
            .collect();
        let raw_change = |actor_byte: u8, seq: u64, ops: Vec<Operation>| -> Vec<u8> {
            ChangeBody::new(ChangeBodyInit {
                document_id: doc_id,
                scope_id,
                actor_id: actor(actor_byte),
                actor_sequence: seq,
                dependencies: baseline_heads.clone(),
                transaction_id: TransactionId::from_bytes([actor_byte; 16]),
                metadata: collab_types::ChangeMetadata::default(),
                operations: ops,
            })
            .unwrap()
            .canonical_bytes()
            .unwrap()
        };

        let baseline_count = persisted_count(&provider, doc_id, scope_id);
        let baseline_hash = relay.state_hash().unwrap();

        // 4a. Duplicate section_key ("intro")
        let dup_op_id = OperationId::new(actor(50), 1, 0).unwrap();
        let dup_comp_id = collab_history::component_id_for_create(dup_op_id).unwrap();
        let dup_change = raw_change(
            50,
            1,
            vec![
                Operation::ComponentCreate(ComponentCreate {
                    definition: section_pin.clone(),
                    initial_fields: BTreeMap::from([(
                        "section_key".into(),
                        CanonicalValue::Text("intro".into()),
                    )]),
                    references: BTreeMap::new(),
                }),
                Operation::ComponentPlacement(ComponentPlacementOp {
                    component_id: dup_comp_id,
                    action: PlacementAction::Attach {
                        target: PlacementTarget::ScopeRoot,
                        before: BlockRef::Component(thin_sec_id),
                        after: BlockRef::End,
                    },
                }),
            ],
        );
        assert!(matches!(
            relay.submit_changes(&[dup_change]),
            Err(RelayError::PolicyRefused {
                code: "PolicyRefused",
                ..
            })
        ));

        // 4b. Root non-section block (core.code-block@1 at ScopeRoot)
        let code_op_id = OperationId::new(actor(51), 1, 0).unwrap();
        let code_comp_id = collab_history::component_id_for_create(code_op_id).unwrap();
        let root_code_change = raw_change(
            51,
            1,
            vec![
                Operation::ComponentCreate(ComponentCreate {
                    definition: code_pin.clone(),
                    initial_fields: BTreeMap::new(),
                    references: BTreeMap::new(),
                }),
                Operation::ComponentPlacement(ComponentPlacementOp {
                    component_id: code_comp_id,
                    action: PlacementAction::Attach {
                        target: PlacementTarget::ScopeRoot,
                        before: BlockRef::Component(thin_sec_id),
                        after: BlockRef::End,
                    },
                }),
            ],
        );
        assert!(matches!(
            relay.submit_changes(&[root_code_change]),
            Err(RelayError::PolicyRefused {
                code: "PolicyRefused",
                ..
            })
        ));

        // 4c. h2 (level=2) in leading area
        let h2_op_id = OperationId::new(actor(52), 1, 0).unwrap();
        let h2_comp_id = collab_history::component_id_for_create(h2_op_id).unwrap();
        let h2_change = raw_change(
            52,
            1,
            vec![
                Operation::ComponentCreate(ComponentCreate {
                    definition: heading_pin.clone(),
                    initial_fields: BTreeMap::from([("level".into(), CanonicalValue::Int(2))]),
                    references: BTreeMap::new(),
                }),
                Operation::ComponentPlacement(ComponentPlacementOp {
                    component_id: h2_comp_id,
                    action: PlacementAction::Attach {
                        target: PlacementTarget::ScopeRoot,
                        before: BlockRef::Start,
                        after: BlockRef::Component(h1_id),
                    },
                }),
            ],
        );
        assert!(matches!(
            relay.submit_changes(&[h2_change]),
            Err(RelayError::PolicyRefused {
                code: "PolicyRefused",
                ..
            })
        ));

        // 4d. Changing leading h1 to level=2 (embedded + thin)
        let h1_to_h2_change = raw_change(
            53,
            1,
            vec![Operation::ComponentSetField(ComponentSetField {
                component_id: h1_id,
                field: "level".into(),
                key: None,
                value: MarkValue::Set(CanonicalValue::Int(2)),
            })],
        );
        assert!(matches!(
            relay.submit_changes(&[h1_to_h2_change]),
            Err(RelayError::PolicyRefused {
                code: "PolicyRefused",
                ..
            })
        ));
        assert!(matches!(
            relay.execute_thin_command(
                thin_session,
                &encode_host_step(&Command::SetField {
                    component_id: h1_id,
                    field: "level".into(),
                    key: None,
                    value: MarkValue::Set(CanonicalValue::Int(2)),
                })
                .unwrap(),
                false,
                None,
            ),
            Err(RelayError::PolicyRefused {
                code: "PolicyRefused",
                ..
            })
        ));

        // 4e. Typing into leading empty paragraph (embedded + thin)
        let type_spacer_change = raw_change(
            54,
            1,
            vec![Operation::TextInsertRun(
                TextInsertRun::new(spacer_text_id, AtomRef::Start, AtomRef::End, "nope").unwrap(),
            )],
        );
        assert!(matches!(
            relay.submit_changes(&[type_spacer_change]),
            Err(RelayError::PolicyRefused {
                code: "PolicyRefused",
                ..
            })
        ));
        assert!(matches!(
            relay.execute_thin_command(
                thin_session,
                &encode_host_step(&Command::InsertText {
                    text_id: spacer_text_id,
                    scalar_index: 0,
                    text: "nope".into(),
                })
                .unwrap(),
                false,
                None,
            ),
            Err(RelayError::PolicyRefused {
                code: "PolicyRefused",
                ..
            })
        ));

        // 4f. Disallowed mark (`core.highlight`) on heading under text_policy_overrides (embedded + thin)
        let h1_start = relay
            .runtime()
            .anchor_at(h1_text_id, 0, AnchorAssociation::BeforeConcurrent)
            .unwrap();
        let h1_end = relay
            .runtime()
            .anchor_at(h1_text_id, 3, AnchorAssociation::AfterConcurrent)
            .unwrap();
        let bad_mark_change = raw_change(
            55,
            1,
            vec![Operation::TextMarkSpan(TextMarkSpan {
                text_id: h1_text_id,
                start: h1_start,
                end: h1_end,
                key: "core.highlight".into(),
                value: MarkValue::Set(CanonicalValue::Bool(true)),
                boundary_mode: MarkBoundaryMode::Fixed,
                explicit_start_association: None,
                explicit_end_association: None,
            })],
        );
        assert!(matches!(
            relay.submit_changes(&[bad_mark_change]),
            Err(RelayError::PolicyRefused {
                code: "PolicyRefused",
                ..
            })
        ));
        assert!(matches!(
            relay.execute_thin_command(
                thin_session,
                &encode_host_step(&Command::SetMark {
                    text_id: h1_text_id,
                    start_scalar: 0,
                    end_scalar: 3,
                    key: "core.highlight".into(),
                    value: CanonicalValue::Bool(true),
                    boundary_mode: MarkBoundaryMode::Fixed,
                })
                .unwrap(),
                false,
                None,
            ),
            Err(RelayError::PolicyRefused {
                code: "PolicyRefused",
                ..
            })
        ));

        assert_eq!(persisted_count(&provider, doc_id, scope_id), baseline_count);
        assert_eq!(relay.state_hash().unwrap(), baseline_hash);

        // 4g. Also verify thin `AttachComponent(ScopeRoot)` for duplicate `section_key`,
        //     root non-section block, and `h2(level=2)` all return `PolicyRefused`!
        let create_detached = |relay: &mut RelayRoom<MemoryProvider>,
                               def: PinnedDefinitionKey,
                               fields: BTreeMap<String, CanonicalValue>|
         -> collab_types::ComponentId {
            let res = relay
                .execute_thin_command(
                    thin_session,
                    &encode_host_step(&Command::CreateComponent {
                        definition: def,
                        initial_fields: fields,
                        references: BTreeMap::new(),
                    })
                    .unwrap(),
                    false,
                    None,
                )
                .unwrap();
            decode_created_identities(&res.created_cbor)
                .unwrap()
                .into_iter()
                .find_map(|c| match c {
                    CreatedIdentity::Component(id) => Some(id),
                    _ => None,
                })
                .unwrap()
        };
        let detached_dup_sec = create_detached(
            &mut relay,
            section_pin.clone(),
            BTreeMap::from([("section_key".into(), CanonicalValue::Text("intro".into()))]),
        );
        let detached_code = create_detached(&mut relay, code_pin, BTreeMap::new());
        let detached_h2 = create_detached(
            &mut relay,
            heading_pin,
            BTreeMap::from([("level".into(), CanonicalValue::Int(2))]),
        );
        let count_after_detached = persisted_count(&provider, doc_id, scope_id);
        for (bad_id, before, after) in [
            (
                detached_dup_sec,
                BlockRef::Component(thin_sec_id),
                BlockRef::End,
            ),
            (
                detached_code,
                BlockRef::Component(thin_sec_id),
                BlockRef::End,
            ),
            (detached_h2, BlockRef::Start, BlockRef::Component(h1_id)),
        ] {
            let err = relay
                .execute_thin_command(
                    thin_session,
                    &encode_host_step(&Command::AttachComponent {
                        component_id: bad_id,
                        target: PlacementTarget::ScopeRoot,
                        before,
                        after,
                    })
                    .unwrap(),
                    false,
                    None,
                )
                .unwrap_err();
            assert!(
                matches!(
                    err,
                    RelayError::PolicyRefused {
                        code: "PolicyRefused",
                        ..
                    }
                ),
                "expected PolicyRefused for thin AttachComponent of {bad_id}, got {err:?}"
            );
        }
        assert_eq!(
            persisted_count(&provider, doc_id, scope_id),
            count_after_detached
        );

        // 5. Seal and verify successor carries scope_policy forward seamlessly!
        let succ_scope = scope(221);
        relay.seal_and_seed_successor(doc_id, succ_scope).unwrap();
        let mut succ_room = RelayRoom::recover(
            provider.clone(),
            doc_id,
            succ_scope,
            actor(251),
            RelayRoomConfig::default(),
        )
        .unwrap();
        assert_eq!(succ_room.runtime().effective_scope_policy(), Some(&policy));
        let succ_thin = succ_room.open_thin_session().unwrap().actor_id;
        let succ_view = succ_room
            .thin_read(
                succ_thin,
                &encode_read_query(&ReadQuery::ScopePolicy).unwrap(),
            )
            .unwrap();
        assert_eq!(
            decode_scope_policy_view(&succ_view.view_cbor)
                .unwrap()
                .and_then(|s| s.effective().cloned()),
            Some(policy)
        );
        // Successor continues enforcing protected_definitions!
        let succ_err = succ_room
            .execute_thin_command_with_privileges(
                succ_thin,
                &encode_host_step(&Command::CreateComponent {
                    definition: section_pin,
                    initial_fields: BTreeMap::from([(
                        "section_key".into(),
                        CanonicalValue::Text("new-sec".into()),
                    )]),
                    references: BTreeMap::new(),
                })
                .unwrap(),
                false,
                None,
                AuthoringPrivileges::standard(),
            )
            .unwrap_err();
        assert!(matches!(succ_err, RelayError::Forbidden { .. }));
    }

    #[test]
    fn relay_tier2_gate_blocks_lower_change_id_actor_fork_smuggling() {
        use collab_snapshot::kernel::{ComponentDefinitionKey, ComponentRegistry};
        use collab_types::inline_catalog::InlineKind;
        use collab_types::{
            AnchorAssociation, AtomRef, BlockRef, CanonicalValue, ComponentCreate,
            ComponentPlacementOp, ComponentSetField, CreatedIdentity, DefinitionKey,
            MarkBoundaryMode, MarkValue, PinnedDefinitionKey, PlacementAction, PlacementTarget,
            ScopePolicyV1, ScopeRootLeading, ScopeRootLeadingEntry, ScopeRootPolicy,
            TextInsertInline, TextMarkSpan, TextPolicyOverride,
        };

        let official_pin = |type_id: &str| -> PinnedDefinitionKey {
            let key = ComponentDefinitionKey {
                type_id: type_id.into(),
                schema_version: 1,
            };
            let hash = ComponentRegistry::official()
                .definition(&key)
                .unwrap()
                .hash();
            PinnedDefinitionKey {
                type_id: type_id.into(),
                schema_version: 1,
                definition_hash: hash,
            }
        };
        let heading_pin = official_pin("core.heading");
        let paragraph_pin = official_pin("core.paragraph");
        let callout_pin = official_pin("core.callout");

        let policy = ScopePolicyV1 {
            scope_root: Some(ScopeRootPolicy {
                allowed_definitions: vec![DefinitionKey::new("core.callout", 1)],
                allowed_capabilities: Vec::new(),
                max: Some(64),
                leading: Some(ScopeRootLeading {
                    entries: vec![
                        ScopeRootLeadingEntry {
                            definition: DefinitionKey::new("core.heading", 1),
                            field_equals: BTreeMap::from([(
                                "level".into(),
                                CanonicalValue::Int(1),
                            )]),
                            empty_texts: BTreeSet::new(),
                        },
                        ScopeRootLeadingEntry {
                            definition: DefinitionKey::new("core.paragraph", 1),
                            field_equals: BTreeMap::new(),
                            empty_texts: BTreeSet::from(["text".into()]),
                        },
                    ],
                    max: 4,
                }),
            }),
            protected_definitions: Vec::new(),
            text_policy_overrides: vec![TextPolicyOverride {
                definition: DefinitionKey::new("core.heading", 1),
                field: "text".into(),
                allowed_marks: Some(BTreeSet::from(["core.bold".into()])),
                allowed_inlines: Some(BTreeSet::new()),
            }],
        };

        let doc_id = document(225);
        let scope_id = scope(225);
        let provider = MemoryProvider::default();
        let mut relay = RelayRoom::recover(
            provider.clone(),
            doc_id,
            scope_id,
            actor(250),
            RelayRoomConfig::default(),
        )
        .unwrap();

        let persisted_count = |p: &MemoryProvider| -> usize {
            p.load_after_cursor(doc_id, scope_id, None, usize::MAX)
                .unwrap()
                .records
                .len()
        };

        let mut admin = DocumentRuntime::new(doc_id, scope_id, actor(1))
            .with_authoring_privileges(AuthoringPrivileges::structural());
        let set_policy = admin
            .transact(
                TransactionMetadata::default(),
                &[Command::SetScopePolicy(policy)],
            )
            .unwrap();
        let h1_create = admin
            .transact(
                TransactionMetadata::default(),
                &[Command::CreateComponent {
                    definition: heading_pin.clone(),
                    initial_fields: BTreeMap::from([("level".into(), CanonicalValue::Int(1))]),
                    references: BTreeMap::new(),
                }],
            )
            .unwrap();
        let h1_id = h1_create
            .created
            .iter()
            .find_map(|c| match c {
                CreatedIdentity::Component(id) => Some(*id),
                _ => None,
            })
            .unwrap();
        let h1_text_id = h1_create
            .created
            .iter()
            .find_map(|c| match c {
                CreatedIdentity::Text(id) => Some(*id),
                _ => None,
            })
            .unwrap();
        let h1_attach = admin
            .transact(
                TransactionMetadata::default(),
                &[
                    Command::AttachComponent {
                        component_id: h1_id,
                        target: PlacementTarget::ScopeRoot,
                        before: BlockRef::Start,
                        after: BlockRef::End,
                    },
                    Command::InsertText {
                        text_id: h1_text_id,
                        scalar_index: 0,
                        text: "Doc Title".into(),
                    },
                ],
            )
            .unwrap();
        let spacer_create = admin
            .transact(
                TransactionMetadata::default(),
                &[Command::CreateComponent {
                    definition: paragraph_pin.clone(),
                    initial_fields: BTreeMap::new(),
                    references: BTreeMap::new(),
                }],
            )
            .unwrap();
        let spacer_id = spacer_create
            .created
            .iter()
            .find_map(|c| match c {
                CreatedIdentity::Component(id) => Some(*id),
                _ => None,
            })
            .unwrap();
        let spacer_text_id = spacer_create
            .created
            .iter()
            .find_map(|c| match c {
                CreatedIdentity::Text(id) => Some(*id),
                _ => None,
            })
            .unwrap();
        let spacer_attach = admin
            .transact(
                TransactionMetadata::default(),
                &[Command::AttachComponent {
                    component_id: spacer_id,
                    target: PlacementTarget::ScopeRoot,
                    before: BlockRef::Component(h1_id),
                    after: BlockRef::End,
                }],
            )
            .unwrap();
        let callout_create = admin
            .transact(
                TransactionMetadata::default(),
                &[Command::CreateComponent {
                    definition: callout_pin.clone(),
                    initial_fields: BTreeMap::new(),
                    references: BTreeMap::new(),
                }],
            )
            .unwrap();
        let callout_id = callout_create
            .created
            .iter()
            .find_map(|c| match c {
                CreatedIdentity::Component(id) => Some(*id),
                _ => None,
            })
            .unwrap();
        let callout_attach = admin
            .transact(
                TransactionMetadata::default(),
                &[Command::AttachComponent {
                    component_id: callout_id,
                    target: PlacementTarget::ScopeRoot,
                    before: BlockRef::Component(spacer_id),
                    after: BlockRef::End,
                }],
            )
            .unwrap();
        relay
            .submit_changes_with_privileges(
                &[
                    set_policy.outbound_change,
                    h1_create.outbound_change,
                    h1_attach.outbound_change,
                    spacer_create.outbound_change,
                    spacer_attach.outbound_change,
                    callout_create.outbound_change,
                    callout_attach.outbound_change,
                ],
                AuthoringPrivileges::structural(),
            )
            .unwrap();

        let make_change = |actor_id: ActorId,
                           seq: u64,
                           deps: Vec<ChangeId>,
                           nonce: u64,
                           ops: Vec<Operation>|
         -> ChangeRecord {
            let mut tx = [0u8; 16];
            tx[..8].copy_from_slice(&nonce.to_be_bytes());
            tx[8..].copy_from_slice(&seq.to_be_bytes());
            let body = ChangeBody::new(ChangeBodyInit {
                document_id: doc_id,
                scope_id,
                actor_id,
                actor_sequence: seq,
                dependencies: deps,
                transaction_id: TransactionId::from_bytes(tx),
                metadata: collab_types::ChangeMetadata::default(),
                operations: ops,
            })
            .unwrap();
            ChangeRecord::from_body(body).unwrap()
        };

        // Deterministically mine a same-clock pair (C_high, C_low) where C_low.id() < C_high.id().
        let mine_lower_fork = |actor_id: ActorId,
                               seq: u64,
                               deps: &[ChangeId],
                               benign_ops: Vec<Operation>,
                               malicious_ops: Vec<Operation>|
         -> (ChangeRecord, ChangeRecord) {
            for hi_nonce in 1u64..1000 {
                let c_high =
                    make_change(actor_id, seq, deps.to_vec(), hi_nonce, benign_ops.clone());
                for lo_nonce in 10_000u64..10_100 {
                    let c_low = make_change(
                        actor_id,
                        seq,
                        deps.to_vec(),
                        lo_nonce,
                        malicious_ops.clone(),
                    );
                    if c_low.id() < c_high.id() {
                        return (c_high, c_low);
                    }
                }
            }
            panic!("failed to mine lower ChangeId fork");
        };

        let harmless_create = || {
            Operation::ComponentCreate(ComponentCreate {
                definition: paragraph_pin.clone(),
                initial_fields: BTreeMap::new(),
                references: BTreeMap::new(),
            })
        };

        let h1_start = relay
            .runtime()
            .anchor_at(h1_text_id, 0, AnchorAssociation::BeforeConcurrent)
            .unwrap();
        let h1_end = relay
            .runtime()
            .anchor_at(h1_text_id, 3, AnchorAssociation::AfterConcurrent)
            .unwrap();

        let heads_now = |relay: &RelayRoom<MemoryProvider>| -> Vec<ChangeId> {
            relay
                .runtime()
                .graph()
                .version()
                .heads
                .iter()
                .copied()
                .collect()
        };

        // 1. Smuggle h2 (level=2) into ScopeRoot leading via lower-ChangeId fork.
        let a1 = actor(61);
        let h2_comp =
            collab_history::component_id_for_create(OperationId::new(a1, 1, 0).unwrap()).unwrap();
        let (c_hi_1, c_lo_1) = mine_lower_fork(
            a1,
            1,
            &heads_now(&relay),
            vec![harmless_create()],
            vec![
                Operation::ComponentCreate(ComponentCreate {
                    definition: heading_pin.clone(),
                    initial_fields: BTreeMap::from([("level".into(), CanonicalValue::Int(2))]),
                    references: BTreeMap::new(),
                }),
                Operation::ComponentPlacement(ComponentPlacementOp {
                    component_id: h2_comp,
                    action: PlacementAction::Attach {
                        target: PlacementTarget::ScopeRoot,
                        before: BlockRef::Start,
                        after: BlockRef::Component(h1_id),
                    },
                }),
            ],
        );

        // 2. Mutate leading h1 -> level=2 via SetField in lower-ChangeId fork.
        let a2 = actor(62);
        let (c_hi_2, c_lo_2) = mine_lower_fork(
            a2,
            1,
            &heads_now(&relay),
            vec![harmless_create()],
            vec![Operation::ComponentSetField(ComponentSetField {
                component_id: h1_id,
                field: "level".into(),
                key: None,
                value: MarkValue::Set(CanonicalValue::Int(2)),
            })],
        );

        // 3. Insert text into leading empty paragraph via TextInsertRun + harmless ComponentCreate.
        let a3 = actor(63);
        let (c_hi_3, c_lo_3) = mine_lower_fork(
            a3,
            1,
            &heads_now(&relay),
            vec![harmless_create()],
            vec![
                harmless_create(),
                Operation::TextInsertRun(
                    TextInsertRun::new(spacer_text_id, AtomRef::Start, AtomRef::End, "smuggled")
                        .unwrap(),
                ),
            ],
        );

        // 4. Insert inline atom into leading empty paragraph via TextInsertInline + harmless ComponentCreate.
        let a4 = actor(64);
        let (c_hi_4, c_lo_4) = mine_lower_fork(
            a4,
            1,
            &heads_now(&relay),
            vec![harmless_create()],
            vec![
                harmless_create(),
                Operation::TextInsertInline(TextInsertInline {
                    text_id: spacer_text_id,
                    left_origin: AtomRef::Start,
                    right_origin: AtomRef::End,
                    kind: InlineKind::Date,
                    value: CanonicalValue::Map(vec![(
                        CanonicalValue::Text("value".into()),
                        CanonicalValue::Text("2026-12-05".into()),
                    )]),
                }),
            ],
        );

        // 5. Disallowed mark (`core.highlight`) on h1.text under text_policy_overrides + harmless ComponentCreate.
        let a5 = actor(65);
        let (c_hi_5, c_lo_5) = mine_lower_fork(
            a5,
            1,
            &heads_now(&relay),
            vec![harmless_create()],
            vec![
                harmless_create(),
                Operation::TextMarkSpan(TextMarkSpan {
                    text_id: h1_text_id,
                    start: h1_start,
                    end: h1_end,
                    key: "core.highlight".into(),
                    value: MarkValue::Set(CanonicalValue::Bool(true)),
                    boundary_mode: MarkBoundaryMode::Fixed,
                    explicit_start_association: None,
                    explicit_end_association: None,
                }),
            ],
        );

        // 6. Disallowed inline (`core.date`) on h1.text under text_policy_overrides + harmless ComponentCreate.
        let a6 = actor(66);
        let (c_hi_6, c_lo_6) = mine_lower_fork(
            a6,
            1,
            &heads_now(&relay),
            vec![harmless_create()],
            vec![
                harmless_create(),
                Operation::TextInsertInline(TextInsertInline {
                    text_id: h1_text_id,
                    left_origin: AtomRef::Start,
                    right_origin: AtomRef::End,
                    kind: InlineKind::Date,
                    value: CanonicalValue::Map(vec![(
                        CanonicalValue::Text("value".into()),
                        CanonicalValue::Text("2026-12-05".into()),
                    )]),
                }),
            ],
        );

        // 7. Attach non-empty core.paragraph@1 into ScopeRoot via lower-ChangeId fork.
        let a7 = actor(67);
        let ne_op = OperationId::new(a7, 1, 0).unwrap();
        let ne_comp = collab_history::component_id_for_create(ne_op).unwrap();
        let ne_text = collab_history::owned_text_id_for_create(ne_op, "text").unwrap();
        let (c_hi_7, c_lo_7) = mine_lower_fork(
            a7,
            1,
            &heads_now(&relay),
            vec![harmless_create()],
            vec![
                Operation::ComponentCreate(ComponentCreate {
                    definition: paragraph_pin.clone(),
                    initial_fields: BTreeMap::new(),
                    references: BTreeMap::new(),
                }),
                Operation::TextInsertRun(
                    TextInsertRun::new(ne_text, AtomRef::Start, AtomRef::End, "non-empty").unwrap(),
                ),
                Operation::ComponentPlacement(ComponentPlacementOp {
                    component_id: ne_comp,
                    action: PlacementAction::Attach {
                        target: PlacementTarget::ScopeRoot,
                        before: BlockRef::Component(h1_id),
                        after: BlockRef::Component(callout_id),
                    },
                }),
            ],
        );

        for (label, c_high, c_low) in [
            ("smuggle h2 into leading", c_hi_1, c_lo_1),
            ("mutate h1->h2 via SetField", c_hi_2, c_lo_2),
            ("insert text into leading empty paragraph", c_hi_3, c_lo_3),
            ("insert inline into leading empty paragraph", c_hi_4, c_lo_4),
            (
                "disallowed mark under text_policy_overrides",
                c_hi_5,
                c_lo_5,
            ),
            (
                "disallowed inline under text_policy_overrides",
                c_hi_6,
                c_lo_6,
            ),
            ("attach non-empty paragraph into ScopeRoot", c_hi_7, c_lo_7),
        ] {
            relay
                .submit_changes(&[c_high.canonical_bytes().to_vec()])
                .unwrap();
            let count_before = persisted_count(&provider);
            let hash_before = relay.state_hash().unwrap();

            let err = relay
                .submit_changes(&[c_low.canonical_bytes().to_vec()])
                .expect_err(&format!("lower-ChangeId fork MUST be refused for: {label}"));
            assert!(
                matches!(
                    err,
                    RelayError::PolicyRefused {
                        code: "PolicyRefused",
                        ..
                    }
                ),
                "{label}: expected PolicyRefused, got {err:?}"
            );
            assert_eq!(
                persisted_count(&provider),
                count_before,
                "{label}: refused fork must persist zero changes"
            );
            assert_eq!(
                relay.state_hash().unwrap(),
                hash_before,
                "{label}: refused fork must leave state hash unchanged"
            );
        }

        // 8. Pure text-only lower-ChangeId fork replacing a prior Detach on `spacer_id`!
        //    Without fork detection in `needs_scratch`, `!needs_scratch` sees `spacer_id` as
        //    detached (from `c_high_detach`) and would allow `TextInsertRun`, then the rebuild
        //    un-detaches `spacer_id` with smuggled text still attached at ScopeRoot!
        let a8 = actor(68);
        let (c_hi_detach, c_lo_text) = mine_lower_fork(
            a8,
            1,
            &heads_now(&relay),
            vec![Operation::ComponentPlacement(ComponentPlacementOp {
                component_id: spacer_id,
                action: PlacementAction::Detach,
            })],
            vec![Operation::TextInsertRun(
                TextInsertRun::new(spacer_text_id, AtomRef::Start, AtomRef::End, "stealth")
                    .unwrap(),
            )],
        );
        relay
            .submit_changes(&[c_hi_detach.canonical_bytes().to_vec()])
            .unwrap();
        let count_before_a8 = persisted_count(&provider);
        let hash_before_a8 = relay.state_hash().unwrap();
        let err_a8 = relay
            .submit_changes(&[c_lo_text.canonical_bytes().to_vec()])
            .expect_err("text-only lower-ChangeId fork replacing Detach must be refused");
        assert!(
            matches!(
                err_a8,
                RelayError::PolicyRefused {
                    code: "PolicyRefused",
                    ..
                }
            ),
            "expected PolicyRefused for pure-text Detach fork, got {err_a8:?}"
        );
        assert_eq!(persisted_count(&provider), count_before_a8);
        assert_eq!(relay.state_hash().unwrap(), hash_before_a8);

        // 9. Concurrent replay-order inversion fork:
        //    Create a detached heading h1_b (level=1). Low actor commits benign C_high;
        //    high actor concurrently attaches h1_b at ScopeRoot. Low actor then submits
        //    C_low (forking C_high) setting h1_b.level = 2. During rebuild, C_low replays
        //    BEFORE high actor's Attach, so h1_b is still detached when C_low executes,
        //    yet ends up attached at ScopeRoot with level=2 — MUST be refused!
        let h1_b_create = admin
            .transact(
                TransactionMetadata::default(),
                &[Command::CreateComponent {
                    definition: heading_pin.clone(),
                    initial_fields: BTreeMap::from([("level".into(), CanonicalValue::Int(1))]),
                    references: BTreeMap::new(),
                }],
            )
            .unwrap();
        let h1_b_id = h1_b_create
            .created
            .iter()
            .find_map(|c| match c {
                CreatedIdentity::Component(id) => Some(*id),
                _ => None,
            })
            .unwrap();
        relay
            .submit_changes(&[h1_b_create.outbound_change])
            .unwrap();
        let deps_after_h1_b = heads_now(&relay);
        let a_low_inv = actor(2);
        let a_high_inv = actor(200);
        let (c_hi_inv, c_lo_inv) = mine_lower_fork(
            a_low_inv,
            1,
            &deps_after_h1_b,
            vec![harmless_create()],
            vec![Operation::ComponentSetField(ComponentSetField {
                component_id: h1_b_id,
                field: "level".into(),
                key: None,
                value: MarkValue::Set(CanonicalValue::Int(2)),
            })],
        );
        let c_attach_inv = make_change(
            a_high_inv,
            1,
            deps_after_h1_b,
            777,
            vec![Operation::ComponentPlacement(ComponentPlacementOp {
                component_id: h1_b_id,
                action: PlacementAction::Attach {
                    target: PlacementTarget::ScopeRoot,
                    before: BlockRef::Start,
                    after: BlockRef::Component(h1_id),
                },
            })],
        );
        relay
            .submit_changes(&[
                c_hi_inv.canonical_bytes().to_vec(),
                c_attach_inv.canonical_bytes().to_vec(),
            ])
            .unwrap();
        let count_before_inv = persisted_count(&provider);
        let hash_before_inv = relay.state_hash().unwrap();
        let err_inv = relay
            .submit_changes(&[c_lo_inv.canonical_bytes().to_vec()])
            .expect_err("replay-order-inversion lower-ChangeId fork must be refused");
        assert!(
            matches!(
                err_inv,
                RelayError::PolicyRefused {
                    code: "PolicyRefused",
                    ..
                }
            ),
            "expected PolicyRefused for replay-order-inversion fork, got {err_inv:?}"
        );
        assert_eq!(persisted_count(&provider), count_before_inv);
        assert_eq!(relay.state_hash().unwrap(), hash_before_inv);
    }

    #[test]
    fn thin_invalid_placement_classification_distinguishes_policy_and_non_policy_errors() {
        use collab_history::{
            decode_created_identities, encode_host_command, encode_host_step, HostCommand,
        };
        use collab_snapshot::kernel::{
            ComponentDefinition, ComponentDefinitionKey, ComponentRegistry,
        };
        use collab_types::{
            BlockRef, CanonicalValue, CreatedIdentity, DefinitionKey, PinnedDefinitionKey,
            PlacementTarget, ScopePolicyV1, ScopeRootLeading, ScopeRootLeadingEntry,
            ScopeRootPolicy,
        };

        let official_pin = |type_id: &str| -> PinnedDefinitionKey {
            let key = ComponentDefinitionKey {
                type_id: type_id.into(),
                schema_version: 1,
            };
            let hash = ComponentRegistry::official()
                .definition(&key)
                .unwrap()
                .hash();
            PinnedDefinitionKey {
                type_id: type_id.into(),
                schema_version: 1,
                definition_hash: hash,
            }
        };
        let cv_map = |mut pairs: Vec<(&str, CanonicalValue)>| -> CanonicalValue {
            pairs.sort_by(|(a, _), (b, _)| a.len().cmp(&b.len()).then_with(|| a.cmp(b)));
            CanonicalValue::Map(
                pairs
                    .into_iter()
                    .map(|(k, v)| (CanonicalValue::Text(k.into()), v))
                    .collect(),
            )
        };
        let unique_manifest = cv_map(vec![
            ("manifest_format", CanonicalValue::Int(1)),
            (
                "type_id",
                CanonicalValue::Text("com.example.unique-sec".into()),
            ),
            ("schema_version", CanonicalValue::Int(1)),
            (
                "state_profile",
                CanonicalValue::Text("core.generic.v1".into()),
            ),
            ("capabilities", CanonicalValue::Array(Vec::new())),
            (
                "fields",
                cv_map(vec![(
                    "section_key",
                    cv_map(vec![
                        ("kind", CanonicalValue::Text("profile_state".into())),
                        ("state_class", CanonicalValue::Text("replicated".into())),
                        ("required", CanonicalValue::Bool(true)),
                        ("immutable", CanonicalValue::Bool(true)),
                        ("unique_among_siblings", CanonicalValue::Bool(true)),
                        (
                            "value_schema",
                            cv_map(vec![("type", CanonicalValue::Text("text".into()))]),
                        ),
                    ]),
                )]),
            ),
            ("slots", cv_map(Vec::new())),
            ("commands", CanonicalValue::Array(Vec::new())),
            ("anchors", CanonicalValue::Array(Vec::new())),
            (
                "migration_policy",
                CanonicalValue::Text("explicit_only".into()),
            ),
        ]);
        let unique_def = ComponentDefinition::from_manifest(unique_manifest.clone()).unwrap();
        let unique_pin = PinnedDefinitionKey {
            type_id: unique_def.key().type_id.clone(),
            schema_version: unique_def.key().schema_version,
            definition_hash: unique_def.hash(),
        };

        let heading_pin = official_pin("core.heading");
        let code_pin = official_pin("core.code-block");
        let table_row_pin = official_pin("core.table-row");

        // Part A: With `scope_policy.scope_root` (+ leading) active, non-policy errors MUST stay
        // `CommandRejected(InvalidPlacement)`, NOT `PolicyRefused`.
        let doc_a = document(226);
        let scope_a = scope(226);
        let prov_a = MemoryProvider::default();
        let mut relay_a = RelayRoom::recover(
            prov_a.clone(),
            doc_a,
            scope_a,
            actor(250),
            RelayRoomConfig::default(),
        )
        .unwrap();
        let thin_a = relay_a.open_thin_session().unwrap().actor_id;

        let policy = ScopePolicyV1 {
            scope_root: Some(ScopeRootPolicy {
                allowed_definitions: vec![DefinitionKey::new("com.example.unique-sec", 1)],
                allowed_capabilities: Vec::new(),
                max: Some(16),
                leading: Some(ScopeRootLeading {
                    entries: vec![ScopeRootLeadingEntry {
                        definition: DefinitionKey::new("core.heading", 1),
                        field_equals: BTreeMap::from([("level".into(), CanonicalValue::Int(1))]),
                        empty_texts: BTreeSet::new(),
                    }],
                    max: 2,
                }),
            }),
            protected_definitions: Vec::new(),
            text_policy_overrides: Vec::new(),
        };
        relay_a
            .execute_thin_command(
                thin_a,
                &encode_host_command(&HostCommand::Transaction(vec![
                    Command::SetScopePolicy(policy),
                    Command::AppendRegistryDefinitions {
                        definitions: vec![unique_manifest.clone()],
                    },
                ]))
                .unwrap(),
                false,
                None,
            )
            .unwrap();

        let create_thin = |relay: &mut RelayRoom<MemoryProvider>,
                           session: ActorId,
                           def: PinnedDefinitionKey,
                           fields: BTreeMap<String, CanonicalValue>|
         -> collab_types::ComponentId {
            let res = relay
                .execute_thin_command(
                    session,
                    &encode_host_step(&Command::CreateComponent {
                        definition: def,
                        initial_fields: fields,
                        references: BTreeMap::new(),
                    })
                    .unwrap(),
                    false,
                    None,
                )
                .unwrap();
            decode_created_identities(&res.created_cbor)
                .unwrap()
                .into_iter()
                .find_map(|c| match c {
                    CreatedIdentity::Component(id) => Some(id),
                    _ => None,
                })
                .unwrap()
        };

        let sec_ok = create_thin(
            &mut relay_a,
            thin_a,
            unique_pin.clone(),
            BTreeMap::from([("section_key".into(), CanonicalValue::Text("s1".into()))]),
        );
        let row_id = create_thin(&mut relay_a, thin_a, table_row_pin, BTreeMap::new());
        let code_id = create_thin(&mut relay_a, thin_a, code_pin, BTreeMap::new());
        let h2_id = create_thin(
            &mut relay_a,
            thin_a,
            heading_pin,
            BTreeMap::from([("level".into(), CanonicalValue::Int(2))]),
        );
        let tomb_sec = create_thin(
            &mut relay_a,
            thin_a,
            unique_pin.clone(),
            BTreeMap::from([("section_key".into(), CanonicalValue::Text("tomb".into()))]),
        );
        relay_a
            .execute_thin_command(
                thin_a,
                &encode_host_step(&Command::TombstoneComponent {
                    component_id: tomb_sec,
                })
                .unwrap(),
                false,
                None,
            )
            .unwrap();

        // A1: InvalidAnchorOrder (`before: End, after: Start`) on allowed component -> InvalidPlacement!
        let err_anchor = relay_a
            .execute_thin_command(
                thin_a,
                &encode_host_step(&Command::AttachComponent {
                    component_id: sec_ok,
                    target: PlacementTarget::ScopeRoot,
                    before: BlockRef::End,
                    after: BlockRef::Start,
                })
                .unwrap(),
                false,
                None,
            )
            .unwrap_err();
        assert!(
            matches!(
                err_anchor,
                RelayError::CommandRejected(CollabError::ComponentKernel(
                    ComponentKernelError::InvalidPlacement
                ))
            ),
            "InvalidAnchorOrder must NOT be misclassified as PolicyRefused, got {err_anchor:?}"
        );

        // A2: `root_placeable: false` (`core.table-row`) -> InvalidPlacement!
        let err_not_root = relay_a
            .execute_thin_command(
                thin_a,
                &encode_host_step(&Command::AttachComponent {
                    component_id: row_id,
                    target: PlacementTarget::ScopeRoot,
                    before: BlockRef::Start,
                    after: BlockRef::End,
                })
                .unwrap(),
                false,
                None,
            )
            .unwrap_err();
        assert!(
            matches!(
                err_not_root,
                RelayError::CommandRejected(CollabError::ComponentKernel(
                    ComponentKernelError::InvalidPlacement
                ))
            ),
            "root_placeable=false must NOT be misclassified as PolicyRefused, got {err_not_root:?}"
        );

        // A3a: Attaching a tombstoned component stays `CommandRejected(ComponentTombstoned)`!
        let err_tomb = relay_a
            .execute_thin_command(
                thin_a,
                &encode_host_step(&Command::AttachComponent {
                    component_id: tomb_sec,
                    target: PlacementTarget::ScopeRoot,
                    before: BlockRef::Start,
                    after: BlockRef::End,
                })
                .unwrap(),
                false,
                None,
            )
            .unwrap_err();
        assert!(
            matches!(
                err_tomb,
                RelayError::CommandRejected(CollabError::ComponentKernel(
                    ComponentKernelError::ComponentTombstoned
                ))
            ),
            "attaching tombstoned component must stay ComponentTombstoned, got {err_tomb:?}"
        );

        // A3b: InvalidLifecycleTransition (Restore a never-tombstoned component) -> InvalidPlacement!
        let err_lifecycle = relay_a
            .execute_thin_command(
                thin_a,
                &encode_host_step(&Command::RestoreComponent {
                    component_id: sec_ok,
                    target: PlacementTarget::ScopeRoot,
                    before: BlockRef::Start,
                    after: BlockRef::End,
                })
                .unwrap(),
                false,
                None,
            )
            .unwrap_err();
        assert!(
            matches!(
                err_lifecycle,
                RelayError::CommandRejected(CollabError::ComponentKernel(
                    ComponentKernelError::InvalidPlacement
                ))
            ),
            "InvalidLifecycleTransition must NOT be misclassified as PolicyRefused, got {err_lifecycle:?}"
        );

        // A4: Genuine `scope_root` policy violation (`core.code-block`) -> PolicyRefused!
        let err_code = relay_a
            .execute_thin_command(
                thin_a,
                &encode_host_step(&Command::AttachComponent {
                    component_id: code_id,
                    target: PlacementTarget::ScopeRoot,
                    before: BlockRef::Start,
                    after: BlockRef::End,
                })
                .unwrap(),
                false,
                None,
            )
            .unwrap_err();
        assert!(
            matches!(
                err_code,
                RelayError::PolicyRefused {
                    code: "PolicyRefused",
                    ref detail,
                } if detail.contains("ScopeRootPolicyViolation")
            ),
            "disallowed root_placeable block must be PolicyRefused, got {err_code:?}"
        );

        // A5: Genuine `scope_root.leading` live violation (`h2(level=2)`) -> PolicyRefused!
        let err_h2 = relay_a
            .execute_thin_command(
                thin_a,
                &encode_host_step(&Command::AttachComponent {
                    component_id: h2_id,
                    target: PlacementTarget::ScopeRoot,
                    before: BlockRef::Start,
                    after: BlockRef::End,
                })
                .unwrap(),
                false,
                None,
            )
            .unwrap_err();
        assert!(
            matches!(
                err_h2,
                RelayError::PolicyRefused {
                    code: "PolicyRefused",
                    ref detail,
                } if detail.contains("ScopeRootLeadingViolation")
            ),
            "h2(level=2) in leading must be PolicyRefused, got {err_h2:?}"
        );

        // Part B: WITHOUT `scope_policy`, two duplicate-key creates attached in the SAME thin
        // transaction MUST classify as `PolicyRefused("policy=DuplicateSiblingKey; ...")` with zero persistence!
        let doc_b = document(227);
        let scope_b = scope(227);
        let prov_b = MemoryProvider::default();
        let mut relay_b = RelayRoom::recover(
            prov_b.clone(),
            doc_b,
            scope_b,
            actor(250),
            RelayRoomConfig::default(),
        )
        .unwrap();
        let thin_b = relay_b.open_thin_session().unwrap().actor_id;
        relay_b
            .execute_thin_command(
                thin_b,
                &encode_host_step(&Command::AppendRegistryDefinitions {
                    definitions: vec![unique_manifest],
                })
                .unwrap(),
                false,
                None,
            )
            .unwrap();
        let next_seq = relay_b
            .runtime()
            .graph()
            .version()
            .actor_max
            .get(&thin_b)
            .copied()
            .unwrap_or(0)
            + 1;
        let c1_id =
            collab_history::component_id_for_create(OperationId::new(thin_b, next_seq, 0).unwrap())
                .unwrap();
        // Op 0 = Create c1, Op 1 = Attach c1, Op 2 = Create c2, Op 3 = Attach c2
        let c2_id =
            collab_history::component_id_for_create(OperationId::new(thin_b, next_seq, 2).unwrap())
                .unwrap();
        let count_before_b = prov_b
            .load_after_cursor(doc_b, scope_b, None, usize::MAX)
            .unwrap()
            .records
            .len();
        let err_intra_dup = relay_b
            .execute_thin_command(
                thin_b,
                &encode_host_command(&HostCommand::Transaction(vec![
                    Command::CreateComponent {
                        definition: unique_pin.clone(),
                        initial_fields: BTreeMap::from([(
                            "section_key".into(),
                            CanonicalValue::Text("same".into()),
                        )]),
                        references: BTreeMap::new(),
                    },
                    Command::AttachComponent {
                        component_id: c1_id,
                        target: PlacementTarget::ScopeRoot,
                        before: BlockRef::Start,
                        after: BlockRef::End,
                    },
                    Command::CreateComponent {
                        definition: unique_pin,
                        initial_fields: BTreeMap::from([(
                            "section_key".into(),
                            CanonicalValue::Text("same".into()),
                        )]),
                        references: BTreeMap::new(),
                    },
                    Command::AttachComponent {
                        component_id: c2_id,
                        target: PlacementTarget::ScopeRoot,
                        before: BlockRef::Component(c1_id),
                        after: BlockRef::End,
                    },
                ]))
                .unwrap(),
                false,
                None,
            )
            .unwrap_err();
        assert!(
            matches!(
                err_intra_dup,
                RelayError::PolicyRefused {
                    code: "PolicyRefused",
                    ref detail,
                } if detail.contains("DuplicateSiblingKey")
            ),
            "intra-tx duplicate sibling key without scope_policy must be PolicyRefused, got {err_intra_dup:?}"
        );
        assert_eq!(
            prov_b
                .load_after_cursor(doc_b, scope_b, None, usize::MAX)
                .unwrap()
                .records
                .len(),
            count_before_b
        );
    }

    // ---- Wave 2 Stage 2A tests: RelayRoom 14f leases, 14c purge, 14e verified pruning ----

    #[test]
    fn relay_room_fenced_mutations_reject_with_lease_lost_after_takeover() {
        let provider = MemoryProvider::default();
        let doc = document(230);
        let scp = scope(230);
        let succ = scope(231);
        let owner1 = collab_provider::RoomLeaseOwnerId::random();
        let owner2 = collab_provider::RoomLeaseOwnerId::random();

        let lease1 = provider.acquire_room_lease(doc, scp, owner1, 15).unwrap();
        let mut room = RelayRoom::recover_with_lease(
            provider.clone(),
            doc,
            scp,
            actor(10),
            RelayRoomConfig {
                snapshot_every_changes: 0,
                seal_policy: SealPolicy::Anytime,
                ..RelayRoomConfig::default()
            },
            Some(lease1),
        )
        .unwrap();
        assert_eq!(room.room_lease(), Some(lease1));

        // 1. Fenced submit_changes, thin command, and persist_snapshot succeed while lease1 is active.
        let mut client = DocumentRuntime::new(doc, scp, actor(1));
        let c1 = client.seed_root_text("seed").unwrap();
        let text_id = root_text_id(&c1);
        let res1 = room.submit_changes(&[c1.outbound_change]).unwrap();
        assert_eq!(res1.durable_ids.len(), 1);

        let thin = room.open_thin_session().unwrap();
        let cmd_cbor = collab_history::encode_host_command(&collab_history::HostCommand::Step(
            Command::InsertText {
                text_id,
                scalar_index: 0,
                text: "hello".into(),
            },
        ))
        .unwrap();
        let thin_res = room
            .execute_thin_command(thin.actor_id, &cmd_cbor, true, None)
            .unwrap();
        assert!(thin_res.change_id.is_some());
        assert!(matches!(
            room.persist_snapshot(),
            SnapshotWriteOutcome::Persisted { generation: 1 }
        ));
        let hash_before_loss = room.state_hash().unwrap();

        // 2. Owner 1's lease is released and Owner 2 acquires generation 2.
        assert!(provider
            .release_room_lease(doc, scp, owner1, lease1.fencing_generation)
            .unwrap());
        let lease2 = provider.acquire_room_lease(doc, scp, owner2, 15).unwrap();
        assert_eq!(lease2.fencing_generation, 2);

        // 3. Owner 1's submit_changes fails with LeaseLost and rolls back in-memory runtime!
        let c2 = client
            .transact(
                TransactionMetadata::default(),
                &[Command::InsertText {
                    text_id,
                    scalar_index: 0,
                    text: "world".into(),
                }],
            )
            .unwrap();
        let err_submit = room.submit_changes(&[c2.outbound_change]).unwrap_err();
        assert!(
            err_submit.is_lease_lost(),
            "expected LeaseLost on stale submit_changes, got {err_submit:?}"
        );
        assert_eq!(
            room.state_hash().unwrap(),
            hash_before_loss,
            "LeaseLost must roll back in-memory room state"
        );

        // 4. Owner 1's execute_thin_command fails with LeaseLost and rolls back!
        let err_thin = room
            .execute_thin_command(thin.actor_id, &cmd_cbor, true, None)
            .unwrap_err();
        assert!(
            err_thin.is_lease_lost(),
            "expected LeaseLost on stale execute_thin_command, got {err_thin:?}"
        );
        assert_eq!(room.state_hash().unwrap(), hash_before_loss);

        // 5. Owner 1's persist_snapshot surfaces WriteFailed(LeaseLost)!
        let snap_outcome = room.persist_snapshot();
        assert!(
            matches!(
                snap_outcome,
                SnapshotWriteOutcome::WriteFailed(ProviderError::LeaseLost {
                    expected_generation: 1,
                    ..
                })
            ),
            "expected SnapshotWriteOutcome::WriteFailed(LeaseLost), got {snap_outcome:?}"
        );

        // 6. Owner 1's seal_and_seed_successor fails with LeaseLost BEFORE touching successor!
        let err_seal = room.seal_and_seed_successor(doc, succ).unwrap_err();
        assert!(
            err_seal.is_lease_lost(),
            "expected LeaseLost on stale seal_and_seed_successor, got {err_seal:?}"
        );
        assert!(
            provider
                .load_after_cursor(doc, succ, None, 10)
                .unwrap()
                .records
                .is_empty(),
            "fenced-out seal must not leave orphan seed changes in successor scope"
        );
        assert!(
            provider
                .read_scope_lineage(doc, succ)
                .unwrap()
                .predecessor
                .is_none(),
            "fenced-out seal must not record predecessor in successor scope"
        );

        // Updating the room's active lease to lease2 restores fenced sealing.
        room.set_room_lease(Some(lease2));
        let lineage = room.seal_and_seed_successor(doc, succ).unwrap();
        assert!(lineage.seal.is_some());
    }

    #[test]
    fn relay_room_rejects_recovery_and_writes_on_tombstoned_purged_scope() {
        let provider = MemoryProvider::default();
        let doc = document(232);
        let scp = scope(232);

        let mut room = RelayRoom::recover(
            provider.clone(),
            doc,
            scp,
            actor(10),
            RelayRoomConfig::default(),
        )
        .unwrap();
        let mut client = DocumentRuntime::new(doc, scp, actor(1));
        let c1 = client.seed_root_text("initial").unwrap();
        let text_id = root_text_id(&c1);
        room.submit_changes(&[c1.outbound_change]).unwrap();

        let outcome = provider
            .purge_scope(doc, scp, collab_provider::PurgeMode::Tombstone)
            .unwrap();
        assert!(outcome.tombstoned);

        // Recovery on a tombstoned scope fails cleanly with ScopePurged.
        let rec_err = RelayRoom::recover(
            provider.clone(),
            doc,
            scp,
            actor(10),
            RelayRoomConfig::default(),
        )
        .unwrap_err();
        assert!(
            rec_err.is_scope_purged(),
            "expected ScopePurged on recover, got {rec_err:?}"
        );

        // Stale live room attempting to submit fails cleanly with ScopePurged.
        let c2 = client
            .transact(
                TransactionMetadata::default(),
                &[Command::InsertText {
                    text_id,
                    scalar_index: 0,
                    text: "after-purge".into(),
                }],
            )
            .unwrap();
        let sub_err = room.submit_changes(&[c2.outbound_change]).unwrap_err();
        assert!(
            sub_err.is_scope_purged(),
            "expected ScopePurged on submit, got {sub_err:?}"
        );
    }

    fn assert_relay_room_post_prune_lifecycle<P: DurableDocumentStore + Clone>(
        provider: P,
        doc: DocumentId,
        scp: ScopeId,
        succ: ScopeId,
    ) {
        let mut room = RelayRoom::recover(
            provider.clone(),
            doc,
            scp,
            actor(10),
            RelayRoomConfig {
                snapshot_every_changes: 0,
                seal_policy: SealPolicy::Anytime,
                ..RelayRoomConfig::default()
            },
        )
        .unwrap();

        let mut client1 = DocumentRuntime::new(doc, scp, actor(1));
        let c1 = client1.seed_root_text("alpha").unwrap();
        let text_id = root_text_id(&c1);
        let c2 = client1
            .transact(
                TransactionMetadata::default(),
                &[Command::InsertText {
                    text_id,
                    scalar_index: 5,
                    text: " beta".into(),
                }],
            )
            .unwrap();
        let c3 = client1
            .transact(
                TransactionMetadata::default(),
                &[Command::InsertText {
                    text_id,
                    scalar_index: 10,
                    text: " delta".into(),
                }],
            )
            .unwrap();
        room.submit_changes(&[
            c1.outbound_change.clone(),
            c2.outbound_change.clone(),
            c3.outbound_change.clone(),
        ])
        .unwrap();

        // Persist covering snapshot at cursor 3, then run verified pruning of ALL 3 rows!
        assert!(matches!(
            room.persist_snapshot(),
            SnapshotWriteOutcome::Persisted { generation: 1 }
        ));
        let hash_at_prune = room.state_hash().unwrap();

        let report = room
            .prune_changes(
                collab_provider::PruneChangesPolicy::SnapshotAge {
                    min_age_secs: 0,
                    retain_tail: 0,
                },
                2,
            )
            .unwrap();
        assert_eq!(report.pruned_rows, 3);
        assert_eq!(report.pruned_through_cursor, 3);
        assert_eq!(report.high_water_cursor, 3);
        assert_eq!(report.remaining_rows, 0);
        assert_eq!(provider.latest_ingest_cursor(doc, scp).unwrap(), Some(3));

        // 1. Fresh RelayRoom recovery succeeds post-prune with identical state hash!
        let mut recovered = RelayRoom::recover(
            provider.clone(),
            doc,
            scp,
            actor(10),
            RelayRoomConfig {
                snapshot_every_changes: 0,
                seal_policy: SealPolicy::Anytime,
                ..RelayRoomConfig::default()
            },
        )
        .unwrap();
        assert_eq!(recovered.state_hash().unwrap(), hash_at_prune);
        assert_eq!(recovered.recovered_cursor(), Some(3));

        // 2. Hazard 1: Resubmitting already-pruned changes classifies them as existing_ids
        //    with ZERO fan-out and ZERO rows re-inserted into the provider!
        let dup_res = recovered
            .submit_changes(&[c1.outbound_change.clone(), c2.outbound_change.clone()])
            .unwrap();
        assert!(dup_res.durable_ids.is_empty());
        assert!(dup_res.fanout_changes.is_empty());
        assert_eq!(dup_res.existing_ids.len(), 2);
        assert_eq!(dup_res.receipt.next_cursor, 3);
        assert!(provider
            .load_after_cursor(doc, scp, Some(3), 10)
            .unwrap()
            .records
            .is_empty());

        // 3. Conflicting ActorFork at a pruned (actor, seq) is STILL rejected terminally!
        let mut fork_client = DocumentRuntime::new(doc, scp, actor(1));
        let forked_seq1 = fork_client.seed_root_text("conflicting-fork").unwrap();
        let fork_err = recovered
            .submit_changes(&[forked_seq1.outbound_change])
            .unwrap_err();
        assert!(
            matches!(
                fork_err,
                RelayError::SemanticRejected {
                    error: CollabError::ActorFork { .. },
                    ..
                }
            ),
            "conflicting ActorFork at pruned clock must be rejected with ActorFork, got {fork_err:?}"
        );

        // 4. New post-prune commit gets monotonic cursor 4 and sealing succeeds cleanly!
        let c4 = client1
            .transact(
                TransactionMetadata::default(),
                &[Command::InsertText {
                    text_id,
                    scalar_index: 16,
                    text: " gamma".into(),
                }],
            )
            .unwrap();
        let res4 = recovered.submit_changes(&[c4.outbound_change]).unwrap();
        assert_eq!(res4.durable_ids, vec![c4.change_id]);
        assert_eq!(res4.receipt.next_cursor, 4);
        assert_eq!(recovered.recovered_cursor(), Some(4));

        let lineage = recovered.seal_and_seed_successor(doc, succ).unwrap();
        assert_eq!(lineage.seal.as_ref().unwrap().sealed_ingest_cursor, 4);
    }

    #[test]
    fn relay_room_recovers_resubmits_and_seals_cleanly_after_pruning_memory_and_fs() {
        let mem = MemoryProvider::default();
        assert_relay_room_post_prune_lifecycle(mem, document(234), scope(234), scope(235));

        let root = temp_relay_dir("prune-lifecycle");
        let fs_provider = FileSystemProvider::open(&root).unwrap();
        assert_relay_room_post_prune_lifecycle(
            fs_provider.clone(),
            document(236),
            scope(236),
            scope(237),
        );

        // Also verify:
        // (a) corrupt CBOR snapshot with valid blob hash is refused by prune_scope_changes, and
        // (b) corrupting snapshot on disk AFTER pruning makes RelayRoom::recover fail loudly with CursorPruned!
        let doc_bad = document(238);
        let scp_bad = scope(238);
        let mut client = DocumentRuntime::new(doc_bad, scp_bad, actor(1));
        let c1 = client.seed_root_text("corrupt-check").unwrap();
        fs_provider
            .append_batch(doc_bad, scp_bad, &[c1.outbound_change])
            .unwrap();
        let fake_cbor = b"not-a-valid-canonical-snapshot-cbor".to_vec();
        let bad_snap = collab_provider::SnapshotRecord {
            generation: 1,
            actor_max: BTreeMap::from([(actor(1), 1)]),
            heads: BTreeSet::from([c1.change_id]),
            snapshot_format_version: collab_snapshot::SNAPSHOT_FORMAT_VERSION,
            canonical_state_epoch: collab_snapshot::CANONICAL_STATE_EPOCH,
            snapshot_blob_hash: collab_provider::compute_snapshot_blob_hash(
                collab_snapshot::SNAPSHOT_FORMAT_VERSION,
                &fake_cbor,
            ),
            snapshot_bytes: fake_cbor,
            ingest_cursor: 1,
        };
        assert!(fs_provider
            .compare_and_swap_snapshot(doc_bad, scp_bad, 0, bad_snap)
            .unwrap());
        let prune_err = prune_scope_changes(
            &fs_provider,
            doc_bad,
            scp_bad,
            collab_provider::PruneChangesPolicy::SnapshotAge {
                min_age_secs: 0,
                retain_tail: 0,
            },
            10,
        )
        .unwrap_err();
        assert!(
            matches!(prune_err, RelayError::Provider(ProviderError::CorruptStore(_))),
            "prune_scope_changes must refuse corrupt-CBOR snapshot even with valid blob hash, got {prune_err:?}"
        );

        // Now corrupt the snapshot file on disk for the already-pruned scope (236, 236):
        let snap_blob = root
            .join(document(236).to_hex())
            .join(scope(236).to_hex())
            .join("snapshots")
            .join("1.bin");
        std::fs::write(&snap_blob, b"corrupted-after-prune").unwrap();
        let rec_err = RelayRoom::recover(
            fs_provider,
            document(236),
            scope(236),
            actor(10),
            RelayRoomConfig::default(),
        )
        .unwrap_err();
        assert!(
            rec_err.is_cursor_pruned(),
            "recovery with corrupt snapshot after pruning must fail loudly with CursorPruned, got {rec_err:?}"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn adr0029_seal_persists_successor_id_map_and_survives_recovery() {
        let root = temp_relay_dir("adr0029-seal-id-map");
        let fs_provider = FileSystemProvider::open(&root).unwrap();
        let doc_1 = document(240);
        let scope_1 = scope(240);
        let doc_2 = document(241);
        let scope_2 = scope(241);

        let mut room = RelayRoom::recover(
            fs_provider.clone(),
            doc_1,
            scope_1,
            actor(240),
            RelayRoomConfig {
                seal_policy: SealPolicy::Anytime,
                ..RelayRoomConfig::default()
            },
        )
        .unwrap();

        let mut author = DocumentRuntime::new(doc_1, scope_1, actor(241));
        let seed = author.seed_root_text("hello successor").unwrap();
        let old_root_text = root_text_id(&seed);
        let comment = author
            .transact(
                TransactionMetadata::default(),
                &[Command::CreateTextComment {
                    text_id: old_root_text,
                    start_scalar: 0,
                    end_scalar: 5,
                    body: "keep me".into(),
                    created_by: collab_types::MetadataValue::Text("alice".into()),
                    quoted_context: Some("hello".into()),
                }],
            )
            .unwrap();
        let old_comment = comment
            .created
            .iter()
            .find_map(|c| match c {
                collab_types::CreatedIdentity::Comment(id) => Some(*id),
                _ => None,
            })
            .unwrap();
        let (comp_change, old_comp) = create_dataset(&mut author);
        let attach_comp = author
            .transact(
                TransactionMetadata::default(),
                &[Command::AttachComponent {
                    component_id: old_comp,
                    target: collab_types::PlacementTarget::ScopeRoot,
                    before: collab_types::BlockRef::Start,
                    after: collab_types::BlockRef::End,
                }],
            )
            .unwrap();
        room.submit_changes(&[
            seed.outbound_change,
            comment.outbound_change,
            comp_change,
            attach_comp.outbound_change,
        ])
        .unwrap();

        let outcome = room
            .seal_and_seed_successor_outcome(doc_2, scope_2)
            .unwrap();
        assert!(!outcome.successor_id_map_cbor.is_empty());
        let decoded_map =
            collab_history::decode_successor_id_map(&outcome.successor_id_map_cbor).unwrap();
        assert!(decoded_map.components.contains_key(&old_comp));
        assert!(decoded_map.texts.contains_key(&old_root_text));
        assert!(decoded_map.comments.contains_key(&old_comment));
        let new_root_text = decoded_map.texts[&old_root_text];
        assert!(decoded_map.seed_text_runs.contains_key(&new_root_text));

        // Recover sealed room from FileSystemProvider and verify read_successor_id_map().
        let recovered = RelayRoom::recover(
            fs_provider,
            doc_1,
            scope_1,
            actor(242),
            RelayRoomConfig::default(),
        )
        .unwrap();
        let (seal_rec, persisted_bytes) = recovered.read_successor_id_map().unwrap().unwrap();
        assert_eq!(seal_rec.successor_document_id, doc_2);
        assert_eq!(seal_rec.successor_scope_id, scope_2);
        assert_eq!(persisted_bytes, outcome.successor_id_map_cbor);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn adr0029_service_writer_and_thin_device_slot_reuse() {
        let doc = document(242);
        let scp = scope(242);
        let provider = MemoryProvider::default();
        let mut room =
            RelayRoom::recover(provider, doc, scp, actor(243), RelayRoomConfig::default()).unwrap();

        // Seed one root text via an initial ServiceWriter session.
        let sw_spec = ThinSessionActorSpec {
            subject: "svc-bot".into(),
            device_id: None,
            mode: ThinActorMode::ServiceWriter,
            principal_id: Some("svc-bot".into()),
            ..ThinSessionActorSpec::default()
        };
        let sw_open = room.open_thin_session_with_spec(sw_spec.clone()).unwrap();
        let create_cmd = collab_history::encode_host_step(&Command::CreateRootText).unwrap();
        let created = room
            .execute_thin_command(sw_open.actor_id, &create_cmd, true, Some("grp".into()))
            .unwrap();
        assert!(!created.can_undo, "ServiceWriter forces non-undoable");
        assert!(matches!(
            room.thin_undo(sw_open.actor_id),
            Err(RelayError::PolicyRefused { .. })
        ));
        assert!(matches!(
            room.create_thin_undo_mark(sw_open.actor_id),
            Err(RelayError::PolicyRefused { .. })
        ));
        let text_id = collab_history::decode_created_identities(&created.created_cbor)
            .unwrap()
            .into_iter()
            .find_map(|id| match id {
                collab_types::CreatedIdentity::RootText(tid) => Some(tid),
                _ => None,
            })
            .unwrap();
        room.close_thin_session(sw_open.actor_id);

        // 49 more ServiceWriter writes across fresh sessions -> still only 1 writer actor!
        for _ in 0..49 {
            let s = room.open_thin_session_with_spec(sw_spec.clone()).unwrap();
            let cmd = collab_history::encode_host_step(&Command::InsertText {
                text_id,
                scalar_index: 0,
                text: "a".into(),
            })
            .unwrap();
            let res = room
                .execute_thin_command(s.actor_id, &cmd, true, None)
                .unwrap();
            assert!(!res.can_undo);
            room.close_thin_session(s.actor_id);
        }
        let expected_sw_actor = derive_service_writer_actor_id(doc, scp);
        assert_eq!(
            room.runtime().current_snapshot().version().actor_max.len(),
            1
        );
        assert_eq!(
            room.runtime()
                .current_snapshot()
                .version()
                .actor_max
                .get(&expected_sw_actor),
            Some(&50)
        );

        // 200 sequential (sub="alice", device_id="mac-1") sessions -> reuses slot 0 every time!
        let dev_spec = ThinSessionActorSpec {
            subject: "alice".into(),
            device_id: Some("mac-1".into()),
            mode: ThinActorMode::SessionActor,
            principal_id: Some("alice".into()),
            ..ThinSessionActorSpec::default()
        };
        let slot0_actor = derive_thin_device_actor_id(doc, scp, "alice", "mac-1", 0);
        let slot1_actor = derive_thin_device_actor_id(doc, scp, "alice", "mac-1", 1);
        for _ in 0..200 {
            let s = room.open_thin_session_with_spec(dev_spec.clone()).unwrap();
            assert_eq!(s.actor_id, slot0_actor);
            let cmd = collab_history::encode_host_step(&Command::InsertText {
                text_id,
                scalar_index: 0,
                text: "b".into(),
            })
            .unwrap();
            room.execute_thin_command(s.actor_id, &cmd, true, None)
                .unwrap();
            room.close_thin_session(s.actor_id);
        }
        assert_eq!(
            room.runtime()
                .current_snapshot()
                .version()
                .actor_max
                .get(&slot0_actor),
            Some(&200)
        );

        // Two concurrent (sub="alice", device_id="mac-1") sessions get slot 0 and slot 1!
        let c1 = room.open_thin_session_with_spec(dev_spec.clone()).unwrap();
        let c2 = room.open_thin_session_with_spec(dev_spec.clone()).unwrap();
        assert_eq!(c1.actor_id, slot0_actor);
        assert_eq!(c2.actor_id, slot1_actor);
        let cmd = collab_history::encode_host_step(&Command::InsertText {
            text_id,
            scalar_index: 0,
            text: "c".into(),
        })
        .unwrap();
        room.execute_thin_command(c1.actor_id, &cmd, true, None)
            .unwrap();
        room.execute_thin_command(c2.actor_id, &cmd, true, None)
            .unwrap();
        room.close_thin_session(c1.actor_id);
        room.close_thin_session(c2.actor_id);

        // Total actors: 1 service writer + 2 device slots = 3, zero forks/quarantined!
        assert_eq!(
            room.runtime().current_snapshot().version().actor_max.len(),
            3
        );
        assert!(room.runtime().graph().quarantined().is_empty());
        // Reopening after both closed picks slot 0 again!
        let c3 = room.open_thin_session_with_spec(dev_spec).unwrap();
        assert_eq!(c3.actor_id, slot0_actor);
        room.close_thin_session(c3.actor_id);
    }

    #[test]
    fn adr0029_conditional_writes_undo_marks_diagnostics_and_bulk_commits() {
        let doc = document(244);
        let scp = scope(244);
        let provider = MemoryProvider::default();
        let mut room = RelayRoom::recover(
            provider.clone(),
            doc,
            scp,
            actor(244),
            RelayRoomConfig::default(),
        )
        .unwrap();

        // Create two paragraph blocks attached to ScopeRoot so SubtreeHashEquals can isolate them!
        let thin = room.open_thin_session().unwrap();
        let para_pin = {
            let official = collab_snapshot::kernel::ComponentRegistry::official();
            let def = official
                .definition(&collab_snapshot::kernel::ComponentDefinitionKey {
                    type_id: "core.paragraph".into(),
                    schema_version: 1,
                })
                .unwrap();
            collab_types::PinnedDefinitionKey {
                type_id: "core.paragraph".into(),
                schema_version: 1,
                definition_hash: def.hash(),
            }
        };
        let create_para = collab_history::encode_host_step(&Command::CreateComponent {
            definition: para_pin.clone(),
            initial_fields: BTreeMap::new(),
            references: BTreeMap::new(),
        })
        .unwrap();
        let pa = room
            .execute_thin_command(thin.actor_id, &create_para, true, None)
            .unwrap();
        let pb = room
            .execute_thin_command(thin.actor_id, &create_para, true, None)
            .unwrap();
        let created_a = collab_history::decode_created_identities(&pa.created_cbor).unwrap();
        let created_b = collab_history::decode_created_identities(&pb.created_cbor).unwrap();
        let comp_a = match created_a[0] {
            collab_types::CreatedIdentity::Component(id) => id,
            _ => panic!("expected component"),
        };
        let text_a = match created_a[1] {
            collab_types::CreatedIdentity::Text(id) => id,
            _ => panic!("expected owned text"),
        };
        let comp_b = match created_b[0] {
            collab_types::CreatedIdentity::Component(id) => id,
            _ => panic!("expected component"),
        };
        let text_b = match created_b[1] {
            collab_types::CreatedIdentity::Text(id) => id,
            _ => panic!("expected owned text"),
        };

        // Snapshot subtree hash of A BEFORE editing B.
        let hash_a = room
            .runtime()
            .subtree_hash(comp_a, true, true, None)
            .unwrap();
        // Edit B concurrently.
        let edit_b = collab_history::encode_host_step(&Command::InsertText {
            text_id: text_b,
            scalar_index: 0,
            text: "section B".into(),
        })
        .unwrap();
        room.execute_thin_command(thin.actor_id, &edit_b, true, None)
            .unwrap();

        // Conditional write guarded on A's SubtreeHashEquals MUST succeed despite B's edit!
        let cond_a = collab_history::encode_host_conditional_transaction(
            &[collab_types::TransactionPrecondition::SubtreeHashEquals {
                component_id: comp_a,
                include_texts: true,
                include_comments: true,
                max_depth: None,
                expected_subtree_sha256: hash_a,
            }],
            &[Command::InsertText {
                text_id: text_a,
                scalar_index: 0,
                text: "section A".into(),
            }],
        )
        .unwrap();
        room.execute_thin_command(thin.actor_id, &cond_a, true, None)
            .unwrap();
        assert_eq!(room.runtime().visible_text(text_a), "section A");
        assert_eq!(room.runtime().visible_text(text_b), "section B");

        // Re-submitting with stale hash_a fails with PreconditionFailed, leaves state intact, keeps session alive!
        let hash_before_fail = room.state_hash().unwrap();
        let err = room
            .execute_thin_command(thin.actor_id, &cond_a, true, None)
            .unwrap_err();
        assert!(matches!(
            err,
            RelayError::CommandRejected(CollabError::PreconditionFailed { .. })
        ));
        assert_eq!(room.state_hash().unwrap(), hash_before_fail);

        // Embedded submit_conditional_changes checks preconditions atomically.
        let emb_snap = Snapshot::decode_canonical(
            &room
                .runtime()
                .current_snapshot()
                .snapshot_blob_bytes()
                .unwrap(),
        )
        .unwrap();
        let mut emb = DocumentRuntime::from_snapshot(emb_snap, actor(245)).unwrap();
        let emb_c = emb
            .transact(
                TransactionMetadata::default(),
                &[Command::InsertText {
                    text_id: text_b,
                    scalar_index: 9,
                    text: "!".into(),
                }],
            )
            .unwrap();
        let bad_hash = KernelStateHash::from_bytes([0xff; 32]);
        assert!(matches!(
            room.submit_conditional_changes(
                std::slice::from_ref(&emb_c.outbound_change),
                &[collab_types::TransactionPrecondition::StateHashEquals(
                    bad_hash
                )],
            ),
            Err(RelayError::CommandRejected(
                CollabError::PreconditionFailed { .. }
            ))
        ));
        room.submit_conditional_changes(
            std::slice::from_ref(&emb_c.outbound_change),
            &[collab_types::TransactionPrecondition::StateHashEquals(
                hash_before_fail,
            )],
        )
        .unwrap();
        assert_eq!(room.runtime().visible_text(text_b), "section B!");

        // Thin UndoMark: mark -> 2 edits -> undo_to_mark rolls back both in 1 batch!
        let mark = room.create_thin_undo_mark(thin.actor_id).unwrap();
        assert!(mark.change_ids.is_empty());
        let mark_depth = mark.undo_depth;
        for s in [" one", " two"] {
            let cmd = collab_history::encode_host_step(&Command::InsertText {
                text_id: text_a,
                scalar_index: room.runtime().visible_text(text_a).chars().count(),
                text: s.into(),
            })
            .unwrap();
            room.execute_thin_command(thin.actor_id, &cmd, true, None)
                .unwrap();
        }
        assert_eq!(room.runtime().visible_text(text_a), "section A one two");
        let rolled = room.thin_undo_to_mark(thin.actor_id, mark.mark_id).unwrap();
        assert_eq!(rolled.change_ids.len(), 2);
        assert_eq!(rolled.undo_depth, mark_depth);
        assert_eq!(room.runtime().visible_text(text_a), "section A");
        // Calling undo_to_mark for a future mark returns UndoMarkStale.
        assert_eq!(
            room.thin_undo_to_mark(thin.actor_id, mark.mark_id + 99),
            Err(RelayError::CommandRejected(CollabError::UndoMarkStale))
        );

        // BudgetReport read works via thin_budget_report.
        let budget_read = room.thin_budget_report(thin.actor_id).unwrap();
        let report = collab_history::decode_budget_report_view(&budget_read.view_cbor).unwrap();
        assert_eq!(report.version, collab_history::BUDGET_REPORT_VIEW_VERSION);
        assert!(!report.dimensions.is_empty());

        // Invalid placement records structured last_error_message().
        let bad_place = collab_history::encode_host_step(&Command::AttachComponent {
            component_id: comp_b,
            target: collab_types::PlacementTarget::ComponentSlot {
                parent: comp_a,
                slot: "no_such_slot".into(),
            },
            before: collab_types::BlockRef::Start,
            after: collab_types::BlockRef::End,
        })
        .unwrap();
        assert!(room
            .execute_thin_command(thin.actor_id, &bad_place, true, None)
            .is_err());
        let detail = room.last_error_message().unwrap_or_default();
        assert!(
            !detail.is_empty(),
            "structured refusal detail must be recorded"
        );

        // Bulk command (>5,000 ops across multiple chunks) commits atomically in 1 batch!
        let bulk_ops: Vec<Command> = (0..5_100)
            .map(|_| Command::InsertText {
                text_id: text_a,
                scalar_index: 0,
                text: "x".into(),
            })
            .collect();
        let bulk_cbor = collab_history::encode_host_transaction(&bulk_ops).unwrap();
        let bulk_res = room
            .execute_thin_bulk_command(thin.actor_id, &bulk_cbor, false, None)
            .unwrap();
        assert!(bulk_res.change_ids.len() >= 3);
        assert_eq!(
            room.runtime().visible_text(text_a).len(),
            5_100 + "section A".len()
        );

        // Failed bulk command (last op invalid) rolls back completely (0 changes persisted)!
        let cursor_before = provider.latest_ingest_cursor(doc, scp).unwrap();
        let hash_before = room.state_hash().unwrap();
        let mut failing_ops: Vec<Command> = (0..2_100)
            .map(|_| Command::InsertText {
                text_id: text_a,
                scalar_index: 0,
                text: "y".into(),
            })
            .collect();
        failing_ops.push(Command::DeleteText {
            text_id: text_a,
            start_scalar: 999_999,
            end_scalar: 1_000_000,
        });
        let failing_cbor = collab_history::encode_host_transaction(&failing_ops).unwrap();
        assert_eq!(
            room.execute_thin_bulk_command(thin.actor_id, &failing_cbor, false, None),
            Err(RelayError::CommandRejected(CollabError::InvalidRange))
        );
        assert_eq!(
            provider.latest_ingest_cursor(doc, scp).unwrap(),
            cursor_before
        );
        assert_eq!(room.state_hash().unwrap(), hash_before);

        // submit_change_group commits 3 chained changes atomically; invalid 3rd rolls back all!
        let grp_snap = Snapshot::decode_canonical(
            &room
                .runtime()
                .current_snapshot()
                .snapshot_blob_bytes()
                .unwrap(),
        )
        .unwrap();
        let mut grp_author = DocumentRuntime::from_snapshot(grp_snap, actor(246)).unwrap();
        let mut group_changes = Vec::new();
        for ch in ["1", "2", "3"] {
            group_changes.push(
                grp_author
                    .transact(
                        TransactionMetadata::default(),
                        &[Command::InsertText {
                            text_id: text_b,
                            scalar_index: 0,
                            text: ch.into(),
                        }],
                    )
                    .unwrap()
                    .outbound_change,
            );
        }
        let mut bad_group = group_changes.clone();
        bad_group[2] = b"not-cbor".to_vec();
        assert!(room.submit_change_group(&bad_group).is_err());
        assert_eq!(
            provider.latest_ingest_cursor(doc, scp).unwrap(),
            cursor_before
        );
        let grp_res = room.submit_change_group(&group_changes).unwrap();
        assert_eq!(grp_res.durable_ids.len(), 3);
        assert!(room.runtime().visible_text(text_b).starts_with("321"));
    }

    #[test]
    fn adr0030_checkpoint_create_reuse_as_of_read_restore_seal_and_reapply_refusal() {
        let provider = MemoryProvider::default().with_snapshot_retention(
            collab_provider::SnapshotRetention::KeepLatest(std::num::NonZeroUsize::new(2).unwrap()),
        );
        let doc = document(250);
        let scp = scope(250);
        let succ_scp = scope(251);

        // Explicitly use `SealPolicy::TriggeredByLimit` to verify `seal_from_checkpoint_outcome`
        // bypasses the budget ceiling requirement!
        let mut room = RelayRoom::recover(
            provider.clone(),
            doc,
            scp,
            actor(250),
            RelayRoomConfig {
                seal_policy: SealPolicy::TriggeredByLimit,
                snapshot_every_changes: 1,
                ..RelayRoomConfig::default()
            },
        )
        .unwrap();

        let thin = room.open_thin_session().unwrap();
        let encode_step = |cmd: Command| {
            collab_history::encode_host_command(&collab_history::HostCommand::Step(cmd)).unwrap()
        };
        let policy = collab_types::ScopePolicyV1 {
            scope_root: Some(collab_types::ScopeRootPolicy {
                allowed_definitions: vec![collab_types::DefinitionKey {
                    type_id: "core.paragraph".into(),
                    schema_version: 1,
                }],
                allowed_capabilities: Vec::new(),
                max: None,
                leading: None,
            }),
            protected_definitions: Vec::new(),
            text_policy_overrides: Vec::new(),
        };
        let policy_cmd = encode_step(Command::SetScopePolicy(policy.clone()));
        room.execute_thin_command_with_privileges(
            thin.actor_id,
            &policy_cmd,
            false,
            None,
            AuthoringPrivileges::structural(),
        )
        .unwrap();

        let create_text_cmd = encode_step(Command::CreateRootText);
        let created = room
            .execute_thin_command(thin.actor_id, &create_text_cmd, false, None)
            .unwrap();
        let created_ids = collab_history::decode_created_identities(&created.created_cbor).unwrap();
        let collab_types::CreatedIdentity::RootText(text_id) = created_ids[0] else {
            panic!("expected RootText");
        };
        let ins_v1 = encode_step(Command::InsertText {
            text_id,
            scalar_index: 0,
            text: "version-one".into(),
        });
        room.execute_thin_command(thin.actor_id, &ins_v1, true, None)
            .unwrap();

        // Label > 256 bytes rejected cleanly with PolicyRefused("InvalidFrame", ...).
        let long_label = "x".repeat(257);
        assert_eq!(
            room.create_checkpoint(long_label, None),
            Err(RelayError::PolicyRefused {
                code: "InvalidFrame",
                detail: "reason=checkpoint_label_too_long;".to_owned(),
            })
        );

        // Create checkpoint at v1, then create a second checkpoint at the same state -> reuses same generation!
        let ckpt1 = room
            .create_checkpoint("v1".into(), Some("user:alice".into()))
            .unwrap();
        let ckpt1_dup = room
            .create_checkpoint("v1-alias".into(), Some("user:bob".into()))
            .unwrap();
        assert_eq!(ckpt1.snapshot_generation, ckpt1_dup.snapshot_generation);
        assert_eq!(ckpt1.state_hash, ckpt1_dup.state_hash);
        assert_eq!(ckpt1.created_by.as_deref(), Some("user:alice"));
        assert!(room.delete_checkpoint(ckpt1_dup.checkpoint_id).unwrap());

        // Author 3 more edits (generating newer snapshots that trigger KeepLatest(2) pruning!).
        for suffix in [" + edit2", " + edit3", " + edit4"] {
            let len = room.runtime().visible_text(text_id).chars().count();
            let cmd = encode_step(Command::InsertText {
                text_id,
                scalar_index: len,
                text: suffix.into(),
            });
            room.execute_thin_command(thin.actor_id, &cmd, true, None)
                .unwrap();
        }
        let live_hash_before = room.state_hash().unwrap();
        assert_eq!(
            room.runtime().visible_text(text_id),
            "version-one + edit2 + edit3 + edit4"
        );

        // Off-room `read_as_of_checkpoint` reads v1 cleanly without mutating live room!
        let text_query =
            collab_history::encode_read_query(&collab_history::ReadQuery::Text(text_id)).unwrap();
        let (as_of_hash, as_of_view) =
            read_as_of_checkpoint(&provider, doc, scp, ckpt1.checkpoint_id, &text_query).unwrap();
        assert_eq!(as_of_hash, ckpt1.state_hash);
        let decoded_text = collab_history::decode_text_view(&as_of_view).unwrap();
        assert_eq!(decoded_text.visible, "version-one");
        assert_eq!(room.state_hash().unwrap(), live_hash_before);

        // Unknown checkpoint fails with ProviderError::CheckpointNotFound.
        let missing_id = collab_provider::CheckpointId::from_bytes([0xee; 16]);
        assert!(matches!(
            read_as_of_checkpoint(&provider, doc, scp, missing_id, &text_query),
            Err(RelayError::Provider(
                ProviderError::CheckpointNotFound { .. }
            ))
        ));

        // Ordinary `seal_and_seed_successor` is refused under TriggeredByLimit,
        // whereas `seal_from_checkpoint_outcome` succeeds!
        assert!(matches!(
            room.seal_and_seed_successor_outcome(doc, succ_scp),
            Err(RelayError::SealNotAllowed { .. })
        ));
        let outcome = room
            .seal_from_checkpoint_outcome(ckpt1.checkpoint_id, doc, succ_scp)
            .unwrap();
        let seal = outcome.lineage.seal.as_ref().expect("sealed");
        assert_eq!(seal.successor_document_id, doc);
        assert_eq!(seal.successor_scope_id, succ_scp);
        assert_eq!(
            seal.seal_reason,
            collab_provider::SealReason::CheckpointRestore {
                checkpoint_id: ckpt1.checkpoint_id,
                restored_state_hash: ckpt1.state_hash,
            }
        );
        let id_map =
            collab_history::decode_successor_id_map(&outcome.successor_id_map_cbor).unwrap();
        let new_text_id = *id_map.texts.get(&text_id).unwrap();

        // Idempotent repeat of identical (checkpoint_id, target) succeeds; different target returns DocumentSealed.
        let repeat = room
            .seal_from_checkpoint_outcome(ckpt1.checkpoint_id, doc, succ_scp)
            .unwrap();
        assert_eq!(repeat.lineage.seal, outcome.lineage.seal);
        assert!(matches!(
            room.seal_from_checkpoint_outcome(ckpt1.checkpoint_id, doc, scope(252)),
            Err(RelayError::DocumentSealed { .. })
        ));

        // PlanReapply MUST be refused with PolicyRefused("PolicyRefused", "reason=checkpoint_restore_blocks_reapply")!
        assert_eq!(
            room.capture_sealed_reapply_context().unwrap_err(),
            RelayError::PolicyRefused {
                code: "PolicyRefused",
                detail: "reason=checkpoint_restore_blocks_reapply".to_owned(),
            }
        );

        // Recovering successor scope reveals restored v1 content + intact scope_policy,
        // and replaying its persisted genesis seed changes verifies `arcanine.checkpoint-restore.v1`!
        let succ_room = RelayRoom::recover(
            provider.clone(),
            doc,
            succ_scp,
            actor(251),
            RelayRoomConfig::default(),
        )
        .unwrap();
        assert_eq!(succ_room.runtime().visible_text(new_text_id), "version-one");
        assert_eq!(succ_room.runtime().effective_scope_policy(), Some(&policy));
        let seed_page = provider.load_after_cursor(doc, succ_scp, None, 64).unwrap();
        assert!(!seed_page.records.is_empty());
        let mut replayed_succ = DocumentRuntime::new(doc, succ_scp, actor(252));
        for stored in &seed_page.records {
            replayed_succ.apply_change(&stored.canonical_bytes).unwrap();
        }
        assert_eq!(
            replayed_succ.genesis_checkpoint_restore(),
            Some(collab_runtime::CheckpointRestoreExtension {
                checkpoint_id: *ckpt1.checkpoint_id.as_bytes(),
                restored_state_hash: ckpt1.state_hash,
            })
        );
    }

    #[test]
    fn adr0030_create_checkpoint_resyncs_generation_after_earlier_background_snapshot() {
        let doc = document(252);
        let scp = scope(252);
        let provider = MemoryProvider::default();
        let mut room = RelayRoom::recover(
            provider.clone(),
            doc,
            scp,
            actor(252),
            RelayRoomConfig {
                snapshot_every_changes: 1,
                ..RelayRoomConfig::default()
            },
        )
        .unwrap();
        let thin = room.open_thin_session().unwrap();
        let encode_step = |cmd: Command| {
            collab_history::encode_host_command(&collab_history::HostCommand::Step(cmd)).unwrap()
        };

        // Commit 1 (deferred): captures a background `PendingSnapshotWrite` at cursor N
        // (`expected_generation = 0`) and sets `snapshot_in_flight = true`.
        let create_text_cmd = encode_step(Command::CreateRootText);
        let deferred1 = room
            .execute_thin_command_deferred(thin.actor_id, &create_text_cmd, false, None)
            .unwrap();
        let (created1, pending_bg_snap) = deferred1.into_command_result().unwrap();
        let created_ids =
            collab_history::decode_created_identities(&created1.created_cbor).unwrap();
        let collab_types::CreatedIdentity::RootText(text_id) = created_ids[0] else {
            panic!("expected RootText");
        };
        let pending_bg_snap =
            pending_bg_snap.expect("snapshot_every_changes=1 must capture background snapshot");
        assert!(room.is_snapshot_in_flight());
        assert_eq!(room.snapshot_generation(), 0);

        // Simulate the background snapshot task committing generation G=1 at cursor N
        // in the provider BEFORE `complete_snapshot_write` updates `room.snapshot_generation`.
        let bg_persist_res = pending_bg_snap.persist(&provider);
        assert!(matches!(
            bg_persist_res,
            SnapshotPersistResult::Persisted { generation: 1 }
        ));

        // Commit 2 advances `recovered_cursor` to N + 1 while `room.snapshot_generation()` is
        // still 0 and `room.is_snapshot_in_flight()` is still true.
        let ins_v2 = encode_step(Command::InsertText {
            text_id,
            scalar_index: 0,
            text: "after-bg-snap".into(),
        });
        let deferred2 = room
            .execute_thin_command_deferred(thin.actor_id, &ins_v2, true, None)
            .unwrap();
        let (_, pending_snap_2) = deferred2.into_command_result().unwrap();
        assert!(
            pending_snap_2.is_none(),
            "no second background snapshot while snapshot_in_flight == true"
        );
        assert_eq!(room.snapshot_generation(), 0);
        assert!(room.is_snapshot_in_flight());

        // `create_checkpoint` must sync `latest.generation` (G=1), succeed cleanly on G+1=2
        // without CAS Lost / ProviderUnavailable, and MUST NOT prematurely clear
        // `snapshot_in_flight` while the unrelated background task is still pending.
        let ckpt = room
            .create_checkpoint("v2-after-bg-snap".into(), Some("user:race".into()))
            .expect("create_checkpoint must succeed at generation G + 1");
        assert_eq!(ckpt.snapshot_generation, 2);
        assert_eq!(room.snapshot_generation(), 2);
        assert!(
            room.is_snapshot_in_flight(),
            "create_checkpoint must not prematurely clear unrelated background snapshot_in_flight"
        );

        // Completing the earlier background snapshot clears `snapshot_in_flight` without
        // regressing `snapshot_generation`.
        let _ = room.complete_snapshot_write(pending_bg_snap, bg_persist_res);
        assert!(!room.is_snapshot_in_flight());
        assert_eq!(room.snapshot_generation(), 2);
    }
}
