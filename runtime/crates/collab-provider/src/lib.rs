use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::Write;
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
#[cfg(feature = "postgres")]
use std::sync::Condvar;
use std::sync::{Arc, Mutex};

use collab_history::{
    decode_predecessor_link, decode_seal_link, encode_predecessor_link, encode_seal_link,
    ChangeRecord,
};
use collab_types::{
    ActorId, ChangeId, CollabError, DocumentId, DocumentSeal, KernelStateHash, PredecessorLink,
    ScopeId, SnapshotBlobHash,
};
#[cfg(feature = "postgres")]
use postgres::{
    types::{ToSql, Type},
    Client, NoTls,
};

pub type ProviderResult<T> = std::result::Result<T, ProviderError>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScopeSealRecord {
    pub document_id: DocumentId,
    pub scope_id: ScopeId,
    pub sealed_state_hash: KernelStateHash,
    pub sealed_heads: BTreeSet<ChangeId>,
    pub sealed_ingest_cursor: u64,
    pub successor_document_id: DocumentId,
    pub successor_scope_id: ScopeId,
}

impl ScopeSealRecord {
    pub fn to_document_seal(&self) -> DocumentSeal {
        DocumentSeal {
            successor_document_id: self.successor_document_id,
            successor_scope_id: self.successor_scope_id,
            sealed_state_hash: self.sealed_state_hash,
            sealed_heads: self.sealed_heads.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScopePredecessorRecord {
    pub document_id: DocumentId,
    pub scope_id: ScopeId,
    pub predecessor_document_id: DocumentId,
    pub predecessor_scope_id: ScopeId,
    pub predecessor_state_hash: KernelStateHash,
    pub predecessor_heads: BTreeSet<ChangeId>,
}

impl ScopePredecessorRecord {
    pub fn to_predecessor_link(&self) -> PredecessorLink {
        PredecessorLink {
            predecessor_document_id: self.predecessor_document_id,
            predecessor_scope_id: self.predecessor_scope_id,
            predecessor_state_hash: self.predecessor_state_hash,
            predecessor_heads: self.predecessor_heads.clone(),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ScopeLineage {
    pub predecessor: Option<ScopePredecessorRecord>,
    pub seal: Option<ScopeSealRecord>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProviderError {
    InvalidChange(CollabError),
    DocumentScopeMismatch,
    ChangeIdCollision(ChangeId),
    ActorClockConflict {
        known: ChangeId,
        attempted: ChangeId,
    },
    SnapshotChecksumMismatch,
    SnapshotGenerationMismatch {
        expected_next: u64,
        actual: u64,
    },
    InvalidLineageTarget,
    ScopeSealed(Box<ScopeSealRecord>),
    ScopeAlreadySealed(Box<ScopeSealRecord>),
    SealCursorMismatch {
        expected: u64,
        actual: u64,
    },
    PredecessorAlreadyRecorded(Box<ScopePredecessorRecord>),
    NonEmptySuccessorScope,
    Io(String),
    StoreInUse(String),
    Database(String),
    CorruptStore(String),
    LockPoisoned,
}

impl From<CollabError> for ProviderError {
    fn from(error: CollabError) -> Self {
        Self::InvalidChange(error)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredChange {
    pub document_id: DocumentId,
    pub scope_id: ScopeId,
    pub change_id: ChangeId,
    pub actor_id: ActorId,
    pub actor_sequence: u64,
    // Shared canonical bytes: a provider read hands out a refcount bump
    // instead of copying the change, so paginated recovery and fan-out reads
    // no longer scale their allocation cost with page size.
    pub canonical_bytes: Arc<[u8]>,
    pub ingest_cursor: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppendReceipt {
    pub inserted_ids: Vec<ChangeId>,
    pub existing_ids: Vec<ChangeId>,
    pub next_cursor: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangePage {
    pub records: Vec<StoredChange>,
    pub next_cursor: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SnapshotRetention {
    KeepLatest(NonZeroUsize),
    KeepAll,
}

impl Default for SnapshotRetention {
    fn default() -> Self {
        Self::KeepLatest(NonZeroUsize::new(2).expect("non-zero"))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SnapshotRecord {
    pub generation: u64,
    pub actor_max: BTreeMap<ActorId, u64>,
    pub heads: BTreeSet<ChangeId>,
    pub snapshot_format_version: u16,
    pub canonical_state_epoch: u16,
    pub snapshot_bytes: Vec<u8>,
    pub snapshot_blob_hash: SnapshotBlobHash,
    // Provider high-water ingest cursor at capture time: the recovery tail
    // starts strictly after this cursor. Zero means unknown and is
    // semantically a full-log replay, because change cursors start at one.
    pub ingest_cursor: u64,
}

pub fn compute_snapshot_blob_hash(format_version: u16, snapshot_bytes: &[u8]) -> SnapshotBlobHash {
    use sha2::{Digest, Sha256};
    let domain = format!("collab-runtime/snapshot-blob/v{format_version}");
    let mut hasher = Sha256::new();
    hasher.update(domain.as_bytes());
    hasher.update([0u8]);
    hasher.update(snapshot_bytes);
    let digest: [u8; 32] = hasher.finalize().into();
    SnapshotBlobHash::from_bytes(digest)
}

fn validate_snapshot_record(snapshot: &SnapshotRecord) -> ProviderResult<()> {
    if compute_snapshot_blob_hash(snapshot.snapshot_format_version, &snapshot.snapshot_bytes)
        != snapshot.snapshot_blob_hash
    {
        return Err(ProviderError::SnapshotChecksumMismatch);
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderHealth {
    pub healthy: bool,
    pub detail: Option<String>,
}

pub trait DurableDocumentStore {
    fn append_batch(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        changes: &[Vec<u8>],
    ) -> ProviderResult<AppendReceipt>;

    /// Appends changes that were already decoded and validated once at the
    /// ingress edge (decode-once contract). Identity extraction, in-batch
    /// uniqueness, ChangeIdCollision, and ActorClockConflict classification
    /// are identical to `append_batch`; only the redundant per-change decode
    /// is skipped. The caller owns the guarantee that each record's canonical
    /// bytes are exactly the bytes to persist.
    fn append_validated_batch(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        changes: &[Arc<ChangeRecord>],
    ) -> ProviderResult<AppendReceipt>;

    fn load_actor_range(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        actor_id: ActorId,
        start_sequence: u64,
        end_sequence: u64,
    ) -> ProviderResult<ChangePage>;

    fn load_by_ids(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        change_ids: &[ChangeId],
    ) -> ProviderResult<Vec<StoredChange>>;

    fn load_after_cursor(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        cursor: Option<u64>,
        limit: usize,
    ) -> ProviderResult<ChangePage>;

    /// Returns the highest ingest cursor currently durable in the provider for
    /// `(document_id, scope_id)` (`Ok(Some(0))` for an empty or absent scope),
    /// or `Ok(None)` if a custom provider wrapper does not expose direct cursor
    /// lookup. Read-only: MUST NOT materialize phantom scopes or read change
    /// payload blobs.
    fn latest_ingest_cursor(
        &self,
        _document_id: DocumentId,
        _scope_id: ScopeId,
    ) -> ProviderResult<Option<u64>> {
        Ok(None)
    }

    fn read_latest_snapshot(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
    ) -> ProviderResult<Option<SnapshotRecord>>;

    fn latest_snapshot_generation(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
    ) -> ProviderResult<Option<u64>> {
        self.read_latest_snapshot(document_id, scope_id)
            .map(|opt| opt.map(|r| r.generation))
    }

    fn compare_and_swap_snapshot(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        expected_generation: u64,
        snapshot: SnapshotRecord,
    ) -> ProviderResult<bool>;

    fn read_scope_lineage(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
    ) -> ProviderResult<ScopeLineage>;

    fn record_scope_predecessor(&self, record: ScopePredecessorRecord) -> ProviderResult<()>;

    fn seal_scope(&self, record: ScopeSealRecord) -> ProviderResult<()>;

    fn list_scopes(&self, document_id: DocumentId) -> ProviderResult<Vec<ScopeId>>;

    fn health_check(&self) -> ProviderResult<ProviderHealth>;
}

#[derive(Debug, Clone, Default)]
pub struct MemoryProvider {
    // The OUTER lock guards only map lookup (insert-or-get the per-scope
    // `Arc<Mutex<ScopeState>>`); the per-scope lock guards the append/read
    // critical section, so unrelated scopes no longer serialize on one
    // another. This mirrors the FileSystemProvider layout below.
    scopes: Arc<Mutex<BTreeMap<ScopeKey, Arc<Mutex<ScopeState>>>>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
struct ScopeKey {
    document_id: DocumentId,
    scope_id: ScopeId,
}

#[derive(Debug, Default)]
struct ScopeState {
    by_id: BTreeMap<ChangeId, StoredChange>,
    actor_clock: BTreeMap<(ActorId, u64), ChangeId>,
    by_cursor: BTreeMap<u64, ChangeId>,
    // Per-scope pagination cursor. SPEC-009 makes `ingest_cursor` a
    // pagination-only value that must not participate in collaboration
    // semantics, and every cursor read is scoped by (document_id, scope_id),
    // so the sequence is per scope exactly like FileSystemProvider and the
    // per-scope MAX that Postgres reads.
    next_cursor: u64,
    snapshot: Option<SnapshotRecord>,
    predecessor: Option<ScopePredecessorRecord>,
    seal: Option<ScopeSealRecord>,
}

impl MemoryProvider {
    /// Insert-or-get the per-scope lock under the outer map lock, then release
    /// the outer lock. The returned `Arc<Mutex<ScopeState>>` is locked by the
    /// caller for the actual critical section, so unrelated scopes never
    /// contend. Racing callers for one key provably receive the same `Arc`
    /// because the entry-or-insert and the clone share one critical section.
    fn scope_state(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
    ) -> ProviderResult<Arc<Mutex<ScopeState>>> {
        let mut map = self
            .scopes
            .lock()
            .map_err(|_| ProviderError::LockPoisoned)?;
        Ok(map
            .entry(ScopeKey {
                document_id,
                scope_id,
            })
            .or_default()
            .clone())
    }

    /// Look up a scope without materializing it. Read paths and rejected
    /// writes must not create entries, because `list_scopes` reports exactly
    /// the keys this map holds.
    fn existing_scope_state(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
    ) -> ProviderResult<Option<Arc<Mutex<ScopeState>>>> {
        let map = self
            .scopes
            .lock()
            .map_err(|_| ProviderError::LockPoisoned)?;
        Ok(map
            .get(&ScopeKey {
                document_id,
                scope_id,
            })
            .cloned())
    }
}

impl MemoryProvider {
    fn append_decoded(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        decoded: BTreeMap<ChangeId, StoredChange>,
    ) -> ProviderResult<AppendReceipt> {
        if decoded.is_empty() {
            // An empty batch must not materialize a scope entry, because
            // `list_scopes` reports exactly the keys the map holds.
            let next_cursor = match self.existing_scope_state(document_id, scope_id)? {
                Some(scope_lock) => {
                    let state = scope_lock.lock().map_err(|_| ProviderError::LockPoisoned)?;
                    if let Some(seal) = &state.seal {
                        return Err(ProviderError::ScopeSealed(Box::new(seal.clone())));
                    }
                    state.next_cursor
                }
                None => 0,
            };
            return Ok(AppendReceipt {
                inserted_ids: Vec::new(),
                existing_ids: Vec::new(),
                next_cursor,
            });
        }
        let scope_lock = self.scope_state(document_id, scope_id)?;
        let mut state = scope_lock.lock().map_err(|_| ProviderError::LockPoisoned)?;
        let state = &mut *state;
        if let Some(seal) = &state.seal {
            return Err(ProviderError::ScopeSealed(Box::new(seal.clone())));
        }
        preflight_append(&state.by_id, &state.actor_clock, &decoded)?;

        let mut inserted_ids = Vec::new();
        let mut existing_ids = Vec::new();
        for mut stored in decoded.into_values() {
            if state.by_id.contains_key(&stored.change_id) {
                existing_ids.push(stored.change_id);
                continue;
            }
            state.next_cursor += 1;
            stored.ingest_cursor = state.next_cursor;
            let id = stored.change_id;
            state
                .actor_clock
                .insert((stored.actor_id, stored.actor_sequence), id);
            state.by_cursor.insert(stored.ingest_cursor, id);
            state.by_id.insert(id, stored);
            inserted_ids.push(id);
        }
        Ok(AppendReceipt {
            inserted_ids,
            existing_ids,
            next_cursor: state.next_cursor,
        })
    }
}

impl DurableDocumentStore for MemoryProvider {
    fn append_batch(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        changes: &[Vec<u8>],
    ) -> ProviderResult<AppendReceipt> {
        let decoded = decode_unique_batch(document_id, scope_id, changes)?;
        self.append_decoded(document_id, scope_id, decoded)
    }

    fn append_validated_batch(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        changes: &[Arc<ChangeRecord>],
    ) -> ProviderResult<AppendReceipt> {
        let decoded = unique_stored_batch(document_id, scope_id, changes)?;
        self.append_decoded(document_id, scope_id, decoded)
    }

    fn load_actor_range(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        actor_id: ActorId,
        start_sequence: u64,
        end_sequence: u64,
    ) -> ProviderResult<ChangePage> {
        if end_sequence < start_sequence {
            return Ok(ChangePage {
                records: Vec::new(),
                next_cursor: None,
            });
        }
        let Some(scope_lock) = self.existing_scope_state(document_id, scope_id)? else {
            return Ok(ChangePage {
                records: Vec::new(),
                next_cursor: None,
            });
        };
        let state = scope_lock.lock().map_err(|_| ProviderError::LockPoisoned)?;
        let mut records = Vec::new();
        for (_, change_id) in state
            .actor_clock
            .range((actor_id, start_sequence)..=(actor_id, end_sequence))
        {
            if let Some(record) = state.by_id.get(change_id) {
                records.push(record.clone());
            }
        }
        let next_cursor = records.last().map(|record| record.ingest_cursor);
        Ok(ChangePage {
            records,
            next_cursor,
        })
    }

    fn load_by_ids(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        change_ids: &[ChangeId],
    ) -> ProviderResult<Vec<StoredChange>> {
        let Some(scope_lock) = self.existing_scope_state(document_id, scope_id)? else {
            return Ok(Vec::new());
        };
        let state = scope_lock.lock().map_err(|_| ProviderError::LockPoisoned)?;
        Ok(change_ids
            .iter()
            .filter_map(|change_id| state.by_id.get(change_id).cloned())
            .collect())
    }

    fn load_after_cursor(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        cursor: Option<u64>,
        limit: usize,
    ) -> ProviderResult<ChangePage> {
        if limit == 0 {
            return Ok(ChangePage {
                records: Vec::new(),
                next_cursor: cursor,
            });
        }
        let Some(scope_lock) = self.existing_scope_state(document_id, scope_id)? else {
            return Ok(ChangePage {
                records: Vec::new(),
                next_cursor: cursor,
            });
        };
        let state = scope_lock.lock().map_err(|_| ProviderError::LockPoisoned)?;
        let records = match cursor {
            Some(cursor) => cursor
                .checked_add(1)
                .map(|start| {
                    state
                        .by_cursor
                        .range(start..)
                        .take(limit)
                        .filter_map(|(_, change_id)| state.by_id.get(change_id).cloned())
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default(),
            None => state
                .by_cursor
                .range(1..)
                .take(limit)
                .filter_map(|(_, change_id)| state.by_id.get(change_id).cloned())
                .collect::<Vec<_>>(),
        };
        let next_cursor = records.last().map(|record| record.ingest_cursor).or(cursor);
        Ok(ChangePage {
            records,
            next_cursor,
        })
    }

    fn latest_ingest_cursor(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
    ) -> ProviderResult<Option<u64>> {
        let Some(scope_lock) = self.existing_scope_state(document_id, scope_id)? else {
            return Ok(Some(0));
        };
        let state = scope_lock.lock().map_err(|_| ProviderError::LockPoisoned)?;
        Ok(Some(state.next_cursor))
    }

    fn read_latest_snapshot(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
    ) -> ProviderResult<Option<SnapshotRecord>> {
        let snapshot = match self.existing_scope_state(document_id, scope_id)? {
            Some(scope_lock) => scope_lock
                .lock()
                .map_err(|_| ProviderError::LockPoisoned)?
                .snapshot
                .clone(),
            None => None,
        };
        if let Some(snapshot) = &snapshot {
            validate_snapshot_record(snapshot)?;
        }
        Ok(snapshot)
    }

    fn latest_snapshot_generation(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
    ) -> ProviderResult<Option<u64>> {
        let Some(scope_lock) = self.existing_scope_state(document_id, scope_id)? else {
            return Ok(None);
        };
        let state = scope_lock.lock().map_err(|_| ProviderError::LockPoisoned)?;
        Ok(state.snapshot.as_ref().map(|r| r.generation))
    }

    fn compare_and_swap_snapshot(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        expected_generation: u64,
        snapshot: SnapshotRecord,
    ) -> ProviderResult<bool> {
        validate_snapshot_record(&snapshot)?;
        let expected_next = expected_generation + 1;
        if snapshot.generation != expected_next {
            return Err(ProviderError::SnapshotGenerationMismatch {
                expected_next,
                actual: snapshot.generation,
            });
        }
        // An absent scope has generation 0, so a CAS that cannot possibly win
        // is answered without materializing an entry; `list_scopes` reports
        // exactly the keys the map holds.
        let scope_lock = match self.existing_scope_state(document_id, scope_id)? {
            Some(scope_lock) => scope_lock,
            None if expected_generation != 0 => return Ok(false),
            None => self.scope_state(document_id, scope_id)?,
        };
        let mut state = scope_lock.lock().map_err(|_| ProviderError::LockPoisoned)?;
        if let Some(seal) = &state.seal {
            if snapshot.ingest_cursor > seal.sealed_ingest_cursor {
                return Err(ProviderError::ScopeSealed(Box::new(seal.clone())));
            }
        }
        let current_generation = state
            .snapshot
            .as_ref()
            .map(|snapshot| snapshot.generation)
            .unwrap_or(0);
        if current_generation != expected_generation {
            return Ok(false);
        }
        state.snapshot = Some(snapshot);
        Ok(true)
    }

    fn read_scope_lineage(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
    ) -> ProviderResult<ScopeLineage> {
        let Some(scope_lock) = self.existing_scope_state(document_id, scope_id)? else {
            return Ok(ScopeLineage::default());
        };
        let state = scope_lock.lock().map_err(|_| ProviderError::LockPoisoned)?;
        Ok(ScopeLineage {
            predecessor: state.predecessor.clone(),
            seal: state.seal.clone(),
        })
    }

    fn record_scope_predecessor(&self, record: ScopePredecessorRecord) -> ProviderResult<()> {
        if (record.document_id, record.scope_id)
            == (record.predecessor_document_id, record.predecessor_scope_id)
        {
            return Err(ProviderError::InvalidLineageTarget);
        }
        let scope_lock = self.scope_state(record.document_id, record.scope_id)?;
        let mut state = scope_lock.lock().map_err(|_| ProviderError::LockPoisoned)?;
        if let Some(existing) = &state.predecessor {
            if existing == &record {
                return Ok(());
            }
            return Err(ProviderError::PredecessorAlreadyRecorded(Box::new(
                existing.clone(),
            )));
        }
        if state.next_cursor > 0 || state.snapshot.is_some() || state.seal.is_some() {
            return Err(ProviderError::NonEmptySuccessorScope);
        }
        state.predecessor = Some(record);
        Ok(())
    }

    fn seal_scope(&self, record: ScopeSealRecord) -> ProviderResult<()> {
        if (record.document_id, record.scope_id)
            == (record.successor_document_id, record.successor_scope_id)
        {
            return Err(ProviderError::InvalidLineageTarget);
        }
        let had_entry = self
            .existing_scope_state(record.document_id, record.scope_id)?
            .is_some();
        if !had_entry && record.sealed_ingest_cursor != 0 {
            return Err(ProviderError::SealCursorMismatch {
                expected: record.sealed_ingest_cursor,
                actual: 0,
            });
        }
        let scope_lock = self.scope_state(record.document_id, record.scope_id)?;
        let mut state = scope_lock.lock().map_err(|_| ProviderError::LockPoisoned)?;
        if let Some(existing) = &state.seal {
            if existing == &record {
                return Ok(());
            }
            return Err(ProviderError::ScopeAlreadySealed(Box::new(
                existing.clone(),
            )));
        }
        if state.next_cursor != record.sealed_ingest_cursor {
            let actual = state.next_cursor;
            let is_empty = state.next_cursor == 0
                && state.snapshot.is_none()
                && state.predecessor.is_none()
                && state.seal.is_none();
            drop(state);
            if !had_entry && is_empty {
                if let Ok(mut map) = self.scopes.lock() {
                    map.remove(&ScopeKey {
                        document_id: record.document_id,
                        scope_id: record.scope_id,
                    });
                }
            }
            return Err(ProviderError::SealCursorMismatch {
                expected: record.sealed_ingest_cursor,
                actual,
            });
        }
        state.seal = Some(record);
        Ok(())
    }

    fn list_scopes(&self, document_id: DocumentId) -> ProviderResult<Vec<ScopeId>> {
        let map = self
            .scopes
            .lock()
            .map_err(|_| ProviderError::LockPoisoned)?;
        Ok(map
            .keys()
            .filter_map(|key| (key.document_id == document_id).then_some(key.scope_id))
            .collect())
    }

    fn health_check(&self) -> ProviderResult<ProviderHealth> {
        Ok(ProviderHealth {
            healthy: true,
            detail: None,
        })
    }
}

const ROOT_LOCK_FILE_NAME: &str = ".arca9-provider.lock";

#[derive(Debug, Clone)]
pub struct FileSystemProvider {
    root: Arc<PathBuf>,
    // In-memory scope index behind per-scope locks: each scope is hydrated from
    // disk once and then serves appends and reads from memory, with the
    // append-only log plus write-once change files as the durability source.
    // Single-owner access to the root is enforced via an exclusive OS advisory
    // lock held on `<root>/.arca9-provider.lock` for the lifetime of the
    // provider and all its clones.
    //
    // The OUTER lock guards only map lookup (insert-or-get the per-scope
    // `Arc<Mutex<FileScopeState>>`); the per-scope lock guards the append/read
    // critical section, so unrelated scopes no longer serialize on one another.
    scopes: Arc<Mutex<BTreeMap<ScopeKey, Arc<Mutex<FileScopeState>>>>>,
    _root_lock: Arc<File>,
    snapshot_retention: SnapshotRetention,
}

impl FileSystemProvider {
    pub fn open(root: impl Into<PathBuf>) -> ProviderResult<Self> {
        let root = root.into();
        fs::create_dir_all(&root).map_err(io_error)?;
        sync_dir(&root)?;
        let lock_path = root.join(ROOT_LOCK_FILE_NAME);
        let root_lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(&lock_path)
            .map_err(io_error)?;
        match root_lock.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => {
                return Err(ProviderError::StoreInUse(format!(
                    "filesystem provider root {} is already open by another handle",
                    root.display()
                )));
            }
            Err(TryLockError::Error(error)) => return Err(io_error(error)),
        }
        Ok(Self {
            root: Arc::new(root),
            scopes: Arc::new(Mutex::new(BTreeMap::new())),
            _root_lock: Arc::new(root_lock),
            snapshot_retention: SnapshotRetention::default(),
        })
    }

    #[must_use]
    pub fn with_snapshot_retention(mut self, retention: SnapshotRetention) -> Self {
        self.snapshot_retention = retention;
        self
    }

    pub fn snapshot_retention(&self) -> SnapshotRetention {
        self.snapshot_retention
    }

    pub fn root(&self) -> &Path {
        self.root.as_path()
    }

    fn scope_dir(&self, document_id: DocumentId, scope_id: ScopeId) -> PathBuf {
        self.root.join(document_id.to_hex()).join(scope_id.to_hex())
    }

    /// Insert-or-get the per-scope lock under the outer map lock, then release
    /// the outer lock. The returned `Arc<Mutex<FileScopeState>>` is locked by the
    /// caller for the actual critical section, so unrelated scopes never contend.
    fn scope_state(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
    ) -> ProviderResult<Arc<Mutex<FileScopeState>>> {
        let mut map = self
            .scopes
            .lock()
            .map_err(|_| ProviderError::LockPoisoned)?;
        Ok(map
            .entry(ScopeKey {
                document_id,
                scope_id,
            })
            .or_default()
            .clone())
    }

    fn existing_scope_state(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
    ) -> ProviderResult<Option<Arc<Mutex<FileScopeState>>>> {
        let map = self
            .scopes
            .lock()
            .map_err(|_| ProviderError::LockPoisoned)?;
        Ok(map
            .get(&ScopeKey {
                document_id,
                scope_id,
            })
            .cloned())
    }

    fn scope_state_if_exists(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
    ) -> ProviderResult<Option<(PathBuf, Arc<Mutex<FileScopeState>>)>> {
        let scope_dir = self.scope_dir(document_id, scope_id);
        if let Some(scope_lock) = self.existing_scope_state(document_id, scope_id)? {
            return Ok(Some((scope_dir, scope_lock)));
        }
        if !scope_dir.exists() {
            return Ok(None);
        }
        Ok(Some((scope_dir, self.scope_state(document_id, scope_id)?)))
    }

    fn remove_scope_entry_if_absent_on_disk(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        scope_dir: &Path,
    ) {
        if !scope_dir.exists() {
            if let Ok(mut map) = self.scopes.lock() {
                map.remove(&ScopeKey {
                    document_id,
                    scope_id,
                });
            }
        }
    }

    /// Hydrate the scope from disk on first touch (running torn-trailing-line
    /// recovery). Callers must hold the per-scope lock; a scope is hydrated at
    /// most once until it is explicitly invalidated (see the append error path).
    fn ensure_hydrated(
        state: &mut FileScopeState,
        document_id: DocumentId,
        scope_id: ScopeId,
        scope_dir: &Path,
    ) -> ProviderResult<()> {
        if !state.hydrated {
            *state = read_filesystem_scope(document_id, scope_id, scope_dir)?;
            state.hydrated = true;
        }
        Ok(())
    }
}

impl FileSystemProvider {
    fn append_decoded(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        decoded: BTreeMap<ChangeId, StoredChange>,
    ) -> ProviderResult<AppendReceipt> {
        if decoded.is_empty() {
            let next_cursor = match self.scope_state_if_exists(document_id, scope_id)? {
                Some((scope_dir, scope_lock)) => {
                    let mut state = scope_lock.lock().map_err(|_| ProviderError::LockPoisoned)?;
                    Self::ensure_hydrated(&mut state, document_id, scope_id, &scope_dir)?;
                    if let Some(seal) = &state.seal {
                        return Err(ProviderError::ScopeSealed(Box::new(seal.clone())));
                    }
                    state.next_cursor
                }
                None => 0,
            };
            return Ok(AppendReceipt {
                inserted_ids: Vec::new(),
                existing_ids: Vec::new(),
                next_cursor,
            });
        }

        let scope_dir = self.scope_dir(document_id, scope_id);
        let had_entry = self.existing_scope_state(document_id, scope_id)?.is_some();
        let scope_lock = self.scope_state(document_id, scope_id)?;
        let mut state = scope_lock.lock().map_err(|_| ProviderError::LockPoisoned)?;
        if let Err(error) = Self::ensure_hydrated(&mut state, document_id, scope_id, &scope_dir) {
            drop(state);
            if !had_entry {
                self.remove_scope_entry_if_absent_on_disk(document_id, scope_id, &scope_dir);
            }
            return Err(error);
        }
        if let Some(seal) = state.seal.clone() {
            drop(state);
            if !had_entry {
                self.remove_scope_entry_if_absent_on_disk(document_id, scope_id, &scope_dir);
            }
            return Err(ProviderError::ScopeSealed(Box::new(seal)));
        }
        if let Err(error) =
            preflight_append_fs(&scope_dir, &state.by_id, &state.actor_clock, &decoded)
        {
            drop(state);
            if !had_entry {
                self.remove_scope_entry_if_absent_on_disk(document_id, scope_id, &scope_dir);
            }
            return Err(error);
        }
        let state = &mut *state;
        if decoded
            .values()
            .any(|change| !state.by_id.contains_key(&change.change_id))
        {
            fs::create_dir_all(changes_dir(&scope_dir)).map_err(io_error)?;
        }

        // Phase 1: persist every new change file before touching the cached
        // index, so an error here leaves cache and disk consistent. Change
        // files land (fsynced) before their log lines; a crash in between
        // leaves an orphan change file that rehydration ignores (the log is
        // the cursor authority) and a later re-append heals idempotently.
        let mut new_changes = Vec::new();
        let mut existing = Vec::new();
        for change in decoded.values() {
            if state.by_id.contains_key(&change.change_id) {
                existing.push(change.change_id);
                continue;
            }
            write_change_file(&scope_dir, change)?;
            new_changes.push(change);
        }
        if !new_changes.is_empty() {
            sync_dir(changes_dir(&scope_dir).as_path())?;
        }

        // Phase 2: assign cursors in memory (infallible).
        let mut inserted = Vec::new();
        let mut new_log_lines = Vec::new();
        for change in new_changes {
            state.next_cursor += 1;
            let cursor = state.next_cursor;
            state
                .actor_clock
                .insert((change.actor_id, change.actor_sequence), change.change_id);
            state.by_cursor.insert(cursor, change.change_id);
            new_log_lines.push((
                cursor,
                change.change_id,
                change.actor_id,
                change.actor_sequence,
            ));
            inserted.push(change.change_id);
            state.by_id.insert(
                change.change_id,
                StoredChangeMeta {
                    actor_id: change.actor_id,
                    actor_sequence: change.actor_sequence,
                    ingest_cursor: cursor,
                },
            );
        }
        let next_cursor = state.next_cursor;

        // Phase 3: append the new log lines (single fsynced write). A line is
        // durable only once its trailing newline is synced, which is what the
        // torn-trailing-line recovery relies on. On failure the cache entry is
        // dropped so the next touch rehydrates from disk, the truth.
        if !new_log_lines.is_empty() {
            if let Err(error) = append_scope_log_lines(&scope_dir, &new_log_lines) {
                // Invalidate the in-memory index so the next touch rehydrates
                // from disk (the truth) rather than trusting the partial state.
                state.hydrated = false;
                return Err(error);
            }
        }

        Ok(AppendReceipt {
            inserted_ids: inserted,
            existing_ids: existing,
            next_cursor,
        })
    }
}

impl DurableDocumentStore for FileSystemProvider {
    fn append_batch(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        changes: &[Vec<u8>],
    ) -> ProviderResult<AppendReceipt> {
        let decoded = decode_unique_batch(document_id, scope_id, changes)?;
        self.append_decoded(document_id, scope_id, decoded)
    }

    fn append_validated_batch(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        changes: &[Arc<ChangeRecord>],
    ) -> ProviderResult<AppendReceipt> {
        let decoded = unique_stored_batch(document_id, scope_id, changes)?;
        self.append_decoded(document_id, scope_id, decoded)
    }

    fn load_actor_range(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        actor_id: ActorId,
        start_sequence: u64,
        end_sequence: u64,
    ) -> ProviderResult<ChangePage> {
        if end_sequence < start_sequence {
            return Ok(ChangePage {
                records: Vec::new(),
                next_cursor: None,
            });
        }
        let Some((scope_dir, scope_lock)) = self.scope_state_if_exists(document_id, scope_id)?
        else {
            return Ok(ChangePage {
                records: Vec::new(),
                next_cursor: None,
            });
        };
        let mut state = scope_lock.lock().map_err(|_| ProviderError::LockPoisoned)?;
        Self::ensure_hydrated(&mut state, document_id, scope_id, &scope_dir)?;
        let mut records = Vec::new();
        for (_, &change_id) in state
            .actor_clock
            .range((actor_id, start_sequence)..=(actor_id, end_sequence))
        {
            if let Some(&meta) = state.by_id.get(&change_id) {
                records.push(read_stored_change(
                    document_id,
                    scope_id,
                    &scope_dir,
                    change_id,
                    meta,
                )?);
            }
        }
        let next_cursor = records.last().map(|record| record.ingest_cursor);
        Ok(ChangePage {
            records,
            next_cursor,
        })
    }

    fn load_by_ids(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        change_ids: &[ChangeId],
    ) -> ProviderResult<Vec<StoredChange>> {
        let Some((scope_dir, scope_lock)) = self.scope_state_if_exists(document_id, scope_id)?
        else {
            return Ok(Vec::new());
        };
        let mut state = scope_lock.lock().map_err(|_| ProviderError::LockPoisoned)?;
        Self::ensure_hydrated(&mut state, document_id, scope_id, &scope_dir)?;
        let mut records = Vec::new();
        for &change_id in change_ids {
            if let Some(&meta) = state.by_id.get(&change_id) {
                records.push(read_stored_change(
                    document_id,
                    scope_id,
                    &scope_dir,
                    change_id,
                    meta,
                )?);
            }
        }
        Ok(records)
    }

    fn load_after_cursor(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        cursor: Option<u64>,
        limit: usize,
    ) -> ProviderResult<ChangePage> {
        if limit == 0 {
            return Ok(ChangePage {
                records: Vec::new(),
                next_cursor: cursor,
            });
        }
        let Some((scope_dir, scope_lock)) = self.scope_state_if_exists(document_id, scope_id)?
        else {
            return Ok(ChangePage {
                records: Vec::new(),
                next_cursor: cursor,
            });
        };
        let mut state = scope_lock.lock().map_err(|_| ProviderError::LockPoisoned)?;
        Self::ensure_hydrated(&mut state, document_id, scope_id, &scope_dir)?;
        let start = match cursor {
            Some(cursor) => match cursor.checked_add(1) {
                Some(start) => start,
                None => {
                    return Ok(ChangePage {
                        records: Vec::new(),
                        next_cursor: Some(cursor),
                    });
                }
            },
            None => 1,
        };
        let mut records = Vec::new();
        for (_, &change_id) in state.by_cursor.range(start..).take(limit) {
            if let Some(&meta) = state.by_id.get(&change_id) {
                records.push(read_stored_change(
                    document_id,
                    scope_id,
                    &scope_dir,
                    change_id,
                    meta,
                )?);
            }
        }
        let next_cursor = records.last().map(|record| record.ingest_cursor).or(cursor);
        Ok(ChangePage {
            records,
            next_cursor,
        })
    }

    fn latest_ingest_cursor(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
    ) -> ProviderResult<Option<u64>> {
        let Some((scope_dir, scope_lock)) = self.scope_state_if_exists(document_id, scope_id)?
        else {
            return Ok(Some(0));
        };
        let mut state = scope_lock.lock().map_err(|_| ProviderError::LockPoisoned)?;
        Self::ensure_hydrated(&mut state, document_id, scope_id, &scope_dir)?;
        Ok(Some(state.next_cursor))
    }

    fn read_latest_snapshot(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
    ) -> ProviderResult<Option<SnapshotRecord>> {
        let Some((scope_dir, scope_lock)) = self.scope_state_if_exists(document_id, scope_id)?
        else {
            return Ok(None);
        };
        let _guard = scope_lock.lock().map_err(|_| ProviderError::LockPoisoned)?;
        read_filesystem_snapshot(&scope_dir)
    }

    fn latest_snapshot_generation(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
    ) -> ProviderResult<Option<u64>> {
        let Some((scope_dir, scope_lock)) = self.scope_state_if_exists(document_id, scope_id)?
        else {
            return Ok(None);
        };
        let _guard = scope_lock.lock().map_err(|_| ProviderError::LockPoisoned)?;
        read_filesystem_latest_generation(&scope_dir)
    }

    fn compare_and_swap_snapshot(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        expected_generation: u64,
        snapshot: SnapshotRecord,
    ) -> ProviderResult<bool> {
        validate_snapshot_record(&snapshot)?;
        let expected_next = expected_generation + 1;
        if snapshot.generation != expected_next {
            return Err(ProviderError::SnapshotGenerationMismatch {
                expected_next,
                actual: snapshot.generation,
            });
        }
        let had_entry = self.existing_scope_state(document_id, scope_id)?.is_some();
        let (scope_dir, scope_lock) = if expected_generation != 0 {
            let Some(found) = self.scope_state_if_exists(document_id, scope_id)? else {
                return Ok(false);
            };
            found
        } else {
            (
                self.scope_dir(document_id, scope_id),
                self.scope_state(document_id, scope_id)?,
            )
        };
        let state = scope_lock.lock().map_err(|_| ProviderError::LockPoisoned)?;
        let active_seal = if state.hydrated {
            state.seal.clone()
        } else {
            match read_filesystem_seal(document_id, scope_id, &scope_dir) {
                Ok(seal) => seal,
                Err(error) => {
                    drop(state);
                    if !had_entry {
                        self.remove_scope_entry_if_absent_on_disk(
                            document_id,
                            scope_id,
                            &scope_dir,
                        );
                    }
                    return Err(error);
                }
            }
        };
        if let Some(seal) = active_seal {
            if snapshot.ingest_cursor > seal.sealed_ingest_cursor {
                return Err(ProviderError::ScopeSealed(Box::new(seal)));
            }
        }
        let current_generation = match read_filesystem_latest_generation(&scope_dir) {
            Ok(Some(generation)) => generation,
            Ok(None) | Err(ProviderError::CorruptStore(_)) => 0,
            Err(other) => return Err(other),
        };
        if current_generation != expected_generation {
            return Ok(false);
        }
        write_filesystem_snapshot(&scope_dir, &snapshot)?;
        if let SnapshotRetention::KeepLatest(keep) = self.snapshot_retention {
            let min_retained_gen = snapshot.generation.saturating_sub((keep.get() - 1) as u64);
            prune_filesystem_snapshots(&scope_dir, min_retained_gen)?;
        }
        Ok(true)
    }

    fn read_scope_lineage(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
    ) -> ProviderResult<ScopeLineage> {
        let had_entry = self.existing_scope_state(document_id, scope_id)?.is_some();
        let Some((scope_dir, scope_lock)) = self.scope_state_if_exists(document_id, scope_id)?
        else {
            return Ok(ScopeLineage::default());
        };
        let mut state = scope_lock.lock().map_err(|_| ProviderError::LockPoisoned)?;
        if let Err(error) = Self::ensure_hydrated(&mut state, document_id, scope_id, &scope_dir) {
            drop(state);
            if !had_entry {
                self.remove_scope_entry_if_absent_on_disk(document_id, scope_id, &scope_dir);
            }
            return Err(error);
        }
        Ok(ScopeLineage {
            predecessor: state.predecessor.clone(),
            seal: state.seal.clone(),
        })
    }

    fn record_scope_predecessor(&self, record: ScopePredecessorRecord) -> ProviderResult<()> {
        if (record.document_id, record.scope_id)
            == (record.predecessor_document_id, record.predecessor_scope_id)
        {
            return Err(ProviderError::InvalidLineageTarget);
        }
        let scope_dir = self.scope_dir(record.document_id, record.scope_id);
        let had_entry = self
            .existing_scope_state(record.document_id, record.scope_id)?
            .is_some();
        let scope_lock = self.scope_state(record.document_id, record.scope_id)?;
        let mut state = scope_lock.lock().map_err(|_| ProviderError::LockPoisoned)?;
        if let Err(error) =
            Self::ensure_hydrated(&mut state, record.document_id, record.scope_id, &scope_dir)
        {
            drop(state);
            if !had_entry {
                self.remove_scope_entry_if_absent_on_disk(
                    record.document_id,
                    record.scope_id,
                    &scope_dir,
                );
            }
            return Err(error);
        }
        if let Some(existing) = &state.predecessor {
            if existing == &record {
                return Ok(());
            }
            return Err(ProviderError::PredecessorAlreadyRecorded(Box::new(
                existing.clone(),
            )));
        }
        let has_snapshot = read_filesystem_latest_generation(&scope_dir)?.is_some();
        if state.next_cursor > 0 || has_snapshot || state.seal.is_some() {
            drop(state);
            if !had_entry {
                self.remove_scope_entry_if_absent_on_disk(
                    record.document_id,
                    record.scope_id,
                    &scope_dir,
                );
            }
            return Err(ProviderError::NonEmptySuccessorScope);
        }
        if let Err(error) = write_filesystem_predecessor(&scope_dir, &record) {
            drop(state);
            if !had_entry {
                self.remove_scope_entry_if_absent_on_disk(
                    record.document_id,
                    record.scope_id,
                    &scope_dir,
                );
            }
            return Err(error);
        }
        state.predecessor = Some(record);
        Ok(())
    }

    fn seal_scope(&self, record: ScopeSealRecord) -> ProviderResult<()> {
        if (record.document_id, record.scope_id)
            == (record.successor_document_id, record.successor_scope_id)
        {
            return Err(ProviderError::InvalidLineageTarget);
        }
        let scope_dir = self.scope_dir(record.document_id, record.scope_id);
        let had_entry = self
            .existing_scope_state(record.document_id, record.scope_id)?
            .is_some();
        if !had_entry && !scope_dir.exists() && record.sealed_ingest_cursor != 0 {
            return Err(ProviderError::SealCursorMismatch {
                expected: record.sealed_ingest_cursor,
                actual: 0,
            });
        }
        let scope_lock = self.scope_state(record.document_id, record.scope_id)?;
        let mut state = scope_lock.lock().map_err(|_| ProviderError::LockPoisoned)?;
        if let Err(error) =
            Self::ensure_hydrated(&mut state, record.document_id, record.scope_id, &scope_dir)
        {
            drop(state);
            if !had_entry {
                self.remove_scope_entry_if_absent_on_disk(
                    record.document_id,
                    record.scope_id,
                    &scope_dir,
                );
            }
            return Err(error);
        }
        if let Some(existing) = &state.seal {
            if existing == &record {
                return Ok(());
            }
            return Err(ProviderError::ScopeAlreadySealed(Box::new(
                existing.clone(),
            )));
        }
        if state.next_cursor != record.sealed_ingest_cursor {
            let actual = state.next_cursor;
            drop(state);
            if !had_entry {
                self.remove_scope_entry_if_absent_on_disk(
                    record.document_id,
                    record.scope_id,
                    &scope_dir,
                );
            }
            return Err(ProviderError::SealCursorMismatch {
                expected: record.sealed_ingest_cursor,
                actual,
            });
        }
        if let Err(error) = write_filesystem_seal(&scope_dir, &record) {
            drop(state);
            if !had_entry {
                self.remove_scope_entry_if_absent_on_disk(
                    record.document_id,
                    record.scope_id,
                    &scope_dir,
                );
            }
            return Err(error);
        }
        state.seal = Some(record);
        Ok(())
    }

    fn list_scopes(&self, document_id: DocumentId) -> ProviderResult<Vec<ScopeId>> {
        let _guard = self
            .scopes
            .lock()
            .map_err(|_| ProviderError::LockPoisoned)?;
        let document_dir = self.root.join(document_id.to_hex());
        if !document_dir.exists() {
            return Ok(Vec::new());
        }
        let mut scopes = Vec::new();
        for entry in fs::read_dir(document_dir).map_err(io_error)? {
            let entry = entry.map_err(io_error)?;
            if !entry.file_type().map_err(io_error)?.is_dir() {
                continue;
            }
            let path = entry.path();
            if !scope_dir_has_durable_state(&path) {
                continue;
            }
            let name = entry.file_name();
            let Some(name) = name.to_str() else {
                continue;
            };
            if let Ok(scope_id) = ScopeId::from_hex(name) {
                scopes.push(scope_id);
            }
        }
        scopes.sort();
        Ok(scopes)
    }

    fn health_check(&self) -> ProviderResult<ProviderHealth> {
        let _guard = self
            .scopes
            .lock()
            .map_err(|_| ProviderError::LockPoisoned)?;
        fs::create_dir_all(self.root.as_path()).map_err(io_error)?;
        Ok(ProviderHealth {
            healthy: true,
            detail: None,
        })
    }
}

#[cfg(feature = "postgres")]
pub const POSTGRES_SCHEMA: &str = r#"
CREATE TABLE IF NOT EXISTS arca_changes (
    document_id BYTEA NOT NULL CHECK (octet_length(document_id) = 16),
    scope_id BYTEA NOT NULL CHECK (octet_length(scope_id) = 16),
    change_id BYTEA NOT NULL CHECK (octet_length(change_id) = 32),
    actor_id BYTEA NOT NULL CHECK (octet_length(actor_id) = 16),
    actor_sequence BYTEA NOT NULL CHECK (octet_length(actor_sequence) = 8),
    canonical_bytes BYTEA NOT NULL,
    ingest_cursor BIGSERIAL NOT NULL,
    accepted_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (document_id, scope_id, change_id),
    UNIQUE (document_id, scope_id, actor_id, actor_sequence),
    UNIQUE (document_id, scope_id, ingest_cursor)
);

CREATE INDEX IF NOT EXISTS arca_changes_actor_range_idx
    ON arca_changes (document_id, scope_id, actor_id, actor_sequence);

CREATE INDEX IF NOT EXISTS arca_changes_cursor_idx
    ON arca_changes (document_id, scope_id, ingest_cursor);

CREATE TABLE IF NOT EXISTS arca_snapshots (
    document_id BYTEA NOT NULL CHECK (octet_length(document_id) = 16),
    scope_id BYTEA NOT NULL CHECK (octet_length(scope_id) = 16),
    generation BYTEA NOT NULL CHECK (octet_length(generation) = 8),
    actor_max BYTEA NOT NULL,
    heads BYTEA NOT NULL,
    format_version INTEGER NOT NULL CHECK (format_version >= 0 AND format_version <= 65535),
    canonical_state_epoch INTEGER NOT NULL CHECK (canonical_state_epoch >= 0 AND canonical_state_epoch <= 65535),
    canonical_bytes BYTEA NOT NULL,
    checksum BYTEA NOT NULL CHECK (octet_length(checksum) = 32),
    ingest_cursor BYTEA NOT NULL CHECK (octet_length(ingest_cursor) = 8),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (document_id, scope_id, generation)
);


CREATE TABLE IF NOT EXISTS arca_latest_snapshots (
    document_id BYTEA NOT NULL CHECK (octet_length(document_id) = 16),
    scope_id BYTEA NOT NULL CHECK (octet_length(scope_id) = 16),
    generation BYTEA NOT NULL CHECK (octet_length(generation) = 8),
    PRIMARY KEY (document_id, scope_id),
    FOREIGN KEY (document_id, scope_id, generation)
        REFERENCES arca_snapshots (document_id, scope_id, generation)
        ON DELETE CASCADE
);

CREATE TABLE IF NOT EXISTS arca_scope_predecessors (
    document_id BYTEA NOT NULL CHECK (octet_length(document_id) = 16),
    scope_id BYTEA NOT NULL CHECK (octet_length(scope_id) = 16),
    predecessor_document_id BYTEA NOT NULL CHECK (octet_length(predecessor_document_id) = 16),
    predecessor_scope_id BYTEA NOT NULL CHECK (octet_length(predecessor_scope_id) = 16),
    predecessor_state_hash BYTEA NOT NULL CHECK (octet_length(predecessor_state_hash) = 32),
    predecessor_heads BYTEA NOT NULL,
    recorded_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (document_id, scope_id),
    CHECK (document_id <> predecessor_document_id OR scope_id <> predecessor_scope_id)
);

CREATE TABLE IF NOT EXISTS arca_sealed_scopes (
    document_id BYTEA NOT NULL CHECK (octet_length(document_id) = 16),
    scope_id BYTEA NOT NULL CHECK (octet_length(scope_id) = 16),
    sealed_state_hash BYTEA NOT NULL CHECK (octet_length(sealed_state_hash) = 32),
    sealed_heads BYTEA NOT NULL,
    sealed_ingest_cursor BYTEA NOT NULL CHECK (octet_length(sealed_ingest_cursor) = 8),
    successor_document_id BYTEA NOT NULL CHECK (octet_length(successor_document_id) = 16),
    successor_scope_id BYTEA NOT NULL CHECK (octet_length(successor_scope_id) = 16),
    sealed_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (document_id, scope_id),
    CHECK (document_id <> successor_document_id OR scope_id <> successor_scope_id)
);
"#;

/// Default bound on concurrently open PostgreSQL connections per provider.
#[cfg(feature = "postgres")]
pub const DEFAULT_POSTGRES_POOL_SIZE: usize = 8;

/// Rows per multi-row INSERT statement. Four per-row bind parameters plus the
/// two shared identity parameters keep a full chunk at 4098 parameters, far
/// below PostgreSQL's 65535-parameter ceiling, and the value mirrors
/// `RelayRoomConfig::recovery_page_limit` so both directions batch alike.
///
/// This is a ROW budget, not a byte budget: a chunk carries up to this many
/// `canonical_bytes` payloads in one frontend message, and PostgreSQL rejects
/// messages above 1 GiB. Changes arriving over the relay are bounded well below
/// that by the WebSocket frame limit, so only a direct `DurableDocumentStore`
/// caller performing a bulk import could approach it.
#[cfg(feature = "postgres")]
const POSTGRES_INSERT_CHUNK_ROWS: usize = 1024;

/// Bounded synchronous connection pool.
///
/// The provider previously held one `Arc<Mutex<Client>>`, so every scope of
/// every document serialized on a single TCP connection. The pool removes that
/// incidental serialization and leaves the per-scope `pg_advisory_xact_lock`
/// as the only writer serialization. Each operation checks out one connection
/// for its whole body, so a transaction and its advisory lock never span two
/// connections - that binding is what the lock's transaction scope requires.
#[cfg(feature = "postgres")]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PostgresTlsMode {
    Disable,
    Prefer,
    Require,
    VerifyFull { root_certs_pem: Vec<u8> },
}

#[cfg(feature = "postgres")]
fn classify_postgres_sslmode(raw: &str) -> ProviderResult<(PostgresTlsMode, &'static str)> {
    match raw {
        "disable" => Ok((PostgresTlsMode::Disable, "disable")),
        "prefer" => Ok((PostgresTlsMode::Prefer, "prefer")),
        "require" | "verify-full" => Ok((PostgresTlsMode::Require, "require")),
        other => Err(ProviderError::Database(format!(
            "unsupported PostgreSQL sslmode {other:?}; expected disable, prefer, require, or verify-full"
        ))),
    }
}

#[cfg(feature = "postgres")]
fn parse_postgres_config_and_tls_hint(
    database_url: &str,
) -> ProviderResult<(postgres::Config, Option<PostgresTlsMode>)> {
    if database_url.starts_with("postgres://") || database_url.starts_with("postgresql://") {
        if let Some((base, after_q)) = database_url.split_once('?') {
            let (query, fragment) = match after_q.split_once('#') {
                Some((q, f)) => (q, Some(f)),
                None => (after_q, None),
            };
            let mut hint: Option<PostgresTlsMode> = None;
            let mut rewritten_parts = Vec::new();
            for part in query.split('&') {
                if let Some((key, value)) = part.split_once('=') {
                    if key == "sslmode" {
                        let (mode, normalized) = classify_postgres_sslmode(value)?;
                        hint = Some(mode);
                        rewritten_parts.push(format!("sslmode={normalized}"));
                        continue;
                    }
                }
                rewritten_parts.push(part.to_owned());
            }
            let mut rewritten = format!("{base}?{}", rewritten_parts.join("&"));
            if let Some(frag) = fragment {
                rewritten.push('#');
                rewritten.push_str(frag);
            }
            let config: postgres::Config = rewritten.parse().map_err(db_error)?;
            return Ok((config, hint));
        }
        let config: postgres::Config = database_url.parse().map_err(db_error)?;
        return Ok((config, None));
    }

    let bytes = database_url.as_bytes();
    let mut i = 0usize;
    let mut hint: Option<PostgresTlsMode> = None;
    let mut replacements: Vec<(usize, usize, &'static str)> = Vec::new();
    while i < bytes.len() {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let key_start = i;
        while i < bytes.len() && bytes[i] != b'=' && !bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let key = &database_url[key_start..i];
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() || bytes[i] != b'=' {
            break;
        }
        i += 1;
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let val_start = i;
        let mut unquoted = String::new();
        if i < bytes.len() && bytes[i] == b'\'' {
            i += 1;
            while i < bytes.len() {
                if bytes[i] == b'\\' && i + 1 < bytes.len() {
                    unquoted.push(bytes[i + 1] as char);
                    i += 2;
                } else if bytes[i] == b'\'' {
                    i += 1;
                    break;
                } else if let Some(ch) = database_url[i..].chars().next() {
                    unquoted.push(ch);
                    i += ch.len_utf8();
                } else {
                    break;
                }
            }
        } else {
            while i < bytes.len() && !bytes[i].is_ascii_whitespace() {
                if bytes[i] == b'\\' && i + 1 < bytes.len() {
                    unquoted.push(bytes[i + 1] as char);
                    i += 2;
                } else if let Some(ch) = database_url[i..].chars().next() {
                    unquoted.push(ch);
                    i += ch.len_utf8();
                } else {
                    break;
                }
            }
        }
        let val_end = i;
        if key == "sslmode" {
            let (mode, normalized) = classify_postgres_sslmode(&unquoted)?;
            hint = Some(mode);
            replacements.push((val_start, val_end, normalized));
        }
    }
    let mut rewritten = database_url.to_owned();
    for (start, end, normalized) in replacements.into_iter().rev() {
        rewritten.replace_range(start..end, normalized);
    }
    let config: postgres::Config = rewritten.parse().map_err(db_error)?;
    Ok((config, hint))
}

#[cfg(feature = "postgres")]
fn default_tls_mode_for_url(database_url: &str) -> ProviderResult<PostgresTlsMode> {
    let (_config, hint) = parse_postgres_config_and_tls_hint(database_url)?;
    Ok(hint.unwrap_or(PostgresTlsMode::Require))
}

#[cfg(feature = "postgres")]
fn build_rustls_connector(
    mode: &PostgresTlsMode,
) -> ProviderResult<Option<tokio_postgres_rustls::MakeRustlsConnect>> {
    match mode {
        PostgresTlsMode::Disable => Ok(None),
        PostgresTlsMode::Prefer | PostgresTlsMode::Require => {
            let mut roots = rustls::RootCertStore::empty();
            roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
            for cert in rustls_native_certs::load_native_certs().certs {
                let _ = roots.add(cert);
            }
            let config = rustls::ClientConfig::builder_with_provider(Arc::new(
                rustls::crypto::ring::default_provider(),
            ))
            .with_safe_default_protocol_versions()
            .map_err(|error| {
                ProviderError::Database(format!("TLS protocol configuration failed: {error}"))
            })?
            .with_root_certificates(roots)
            .with_no_client_auth();
            Ok(Some(tokio_postgres_rustls::MakeRustlsConnect::new(config)))
        }
        PostgresTlsMode::VerifyFull { root_certs_pem } => {
            use rustls::pki_types::pem::PemObject;
            use rustls::pki_types::CertificateDer;
            let mut roots = rustls::RootCertStore::empty();
            let mut added = 0usize;
            for cert in CertificateDer::pem_slice_iter(root_certs_pem) {
                let cert = cert.map_err(|error| {
                    ProviderError::Database(format!(
                        "invalid PostgreSQL CA certificate PEM: {error}"
                    ))
                })?;
                roots.add(cert).map_err(|error| {
                    ProviderError::Database(format!("invalid PostgreSQL CA certificate: {error}"))
                })?;
                added += 1;
            }
            if added == 0 {
                return Err(ProviderError::Database(
                    "VerifyFull requires at least one PEM root certificate".into(),
                ));
            }
            let config = rustls::ClientConfig::builder_with_provider(Arc::new(
                rustls::crypto::ring::default_provider(),
            ))
            .with_safe_default_protocol_versions()
            .map_err(|error| {
                ProviderError::Database(format!("TLS protocol configuration failed: {error}"))
            })?
            .with_root_certificates(roots)
            .with_no_client_auth();
            Ok(Some(tokio_postgres_rustls::MakeRustlsConnect::new(config)))
        }
    }
}

#[cfg(feature = "postgres")]
fn open_prepared_postgres_client(
    config: &postgres::Config,
    tls_connector: Option<&tokio_postgres_rustls::MakeRustlsConnect>,
) -> ProviderResult<Client> {
    let config = config.clone();
    match tls_connector {
        None => config.connect(NoTls).map_err(db_error),
        Some(tls) => config.connect(tls.clone()).map_err(db_error),
    }
}

#[cfg(feature = "postgres")]
struct ConnectionPool {
    state: Mutex<PoolState>,
    available: Condvar,
    // `None` for a caller-supplied client, which cannot be re-established.
    parsed_config: Option<postgres::Config>,
    tls_connector: Option<tokio_postgres_rustls::MakeRustlsConnect>,
    max_size: usize,
}

#[cfg(feature = "postgres")]
#[derive(Default)]
struct PoolState {
    idle: Vec<Client>,
    /// Connections that exist right now, idle plus checked out. Bounded by
    /// `max_size`.
    live: usize,
}

#[cfg(feature = "postgres")]
impl ConnectionPool {
    fn checkout(self: &Arc<Self>) -> ProviderResult<PooledConnection> {
        let mut state = self.state.lock().map_err(|_| ProviderError::LockPoisoned)?;
        loop {
            if let Some(client) = state.idle.pop() {
                return Ok(PooledConnection {
                    pool: Arc::clone(self),
                    client: Some(client),
                });
            }
            if state.live < self.max_size {
                let Some(config) = self.parsed_config.clone() else {
                    if state.live == 0 {
                        // Terminal state: this pool can never serve anyone
                        // again. Wake every other waiter so they observe it
                        // too instead of parking on a condvar nobody will
                        // signal.
                        drop(state);
                        self.available.notify_all();
                        return Err(ProviderError::Database(
                            "the caller-supplied PostgreSQL connection was closed and cannot be \
                             re-established"
                                .into(),
                        ));
                    }
                    // Another thread holds the only connection; wait for it.
                    state = self
                        .available
                        .wait(state)
                        .map_err(|_| ProviderError::LockPoisoned)?;
                    continue;
                };
                let tls_connector = self.tls_connector.clone();
                // Reserve the slot before releasing the lock so the bound
                // still holds while the (slow) connect runs unlocked.
                state.live += 1;
                drop(state);
                return match open_prepared_postgres_client(&config, tls_connector.as_ref()) {
                    Ok(client) => Ok(PooledConnection {
                        pool: Arc::clone(self),
                        client: Some(client),
                    }),
                    Err(error) => {
                        // Release the reserved slot; a failed connect must not
                        // leak capacity.
                        let poisoned = if let Ok(mut state) = self.state.lock() {
                            state.live -= 1;
                            false
                        } else {
                            // Mutex is poisoned; wake every waiter so none stay parked.
                            true
                        };
                        if poisoned {
                            self.available.notify_all();
                        } else {
                            self.available.notify_one();
                        }
                        Err(error)
                    }
                };
            }
            state = self
                .available
                .wait(state)
                .map_err(|_| ProviderError::LockPoisoned)?;
        }
    }

    fn checkin(&self, client: Client) {
        // A closed connection is dropped rather than returned, freeing its
        // slot so the next checkout re-establishes it.
        let closed = client.is_closed();
        let mut terminal_close = false;
        if let Ok(mut state) = self.state.lock() {
            if closed {
                state.live -= 1;
                if state.live == 0 && self.parsed_config.is_none() {
                    terminal_close = true;
                }
            } else {
                state.idle.push(client);
            }
        } else {
            // Mutex is poisoned; wake every waiter so none stay parked.
            terminal_close = true;
        }
        if terminal_close {
            // Dropping the last connection of a pool that cannot re-establish
            // (a `from_client` pool) is a TERMINAL transition. Every waiter must
            // wake to observe it, because no further checkin can ever occur and a
            // single notification would strand the rest forever.
            self.available.notify_all();
        } else {
            // Normal checkin returns or frees one slot; waking a single waiter
            // avoids a thundering herd across contending worker threads.
            self.available.notify_one();
        }
    }
}

/// RAII checkout: the connection returns to the pool on drop, including on an
/// early `return Err(..)` from any provider method.
#[cfg(feature = "postgres")]
struct PooledConnection {
    pool: Arc<ConnectionPool>,
    client: Option<Client>,
}

#[cfg(feature = "postgres")]
impl PooledConnection {
    fn client(&mut self) -> &mut Client {
        self.client
            .as_mut()
            .expect("pooled connection is taken only on drop")
    }
}

#[cfg(feature = "postgres")]
impl Drop for PooledConnection {
    fn drop(&mut self) {
        if let Some(client) = self.client.take() {
            self.pool.checkin(client);
        }
    }
}

#[cfg(feature = "postgres")]
#[derive(Clone)]
pub struct PostgresProvider {
    pool: Arc<ConnectionPool>,
    snapshot_retention: SnapshotRetention,
}

#[cfg(feature = "postgres")]
impl std::fmt::Debug for PostgresProvider {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("PostgresProvider")
            .field("snapshot_retention", &self.snapshot_retention)
            .finish()
    }
}

#[cfg(feature = "postgres")]
impl PostgresProvider {
    pub fn connect(database_url: &str) -> ProviderResult<Self> {
        Self::connect_with_pool_size(database_url, DEFAULT_POSTGRES_POOL_SIZE)
    }

    /// Connect with an explicit bound on concurrently open connections. The
    /// bound is clamped to at least one.
    pub fn connect_with_pool_size(database_url: &str, pool_size: usize) -> ProviderResult<Self> {
        let tls_mode = default_tls_mode_for_url(database_url)?;
        Self::connect_with_options(
            database_url,
            pool_size,
            tls_mode,
            SnapshotRetention::default(),
        )
    }

    pub fn connect_with_tls(database_url: &str, tls_mode: PostgresTlsMode) -> ProviderResult<Self> {
        Self::connect_with_options(
            database_url,
            DEFAULT_POSTGRES_POOL_SIZE,
            tls_mode,
            SnapshotRetention::default(),
        )
    }

    pub fn connect_with_options(
        database_url: &str,
        pool_size: usize,
        tls_mode: PostgresTlsMode,
        retention: SnapshotRetention,
    ) -> ProviderResult<Self> {
        let (mut parsed_config, _url_hint) = parse_postgres_config_and_tls_hint(database_url)?;
        match &tls_mode {
            PostgresTlsMode::Disable => {
                parsed_config.ssl_mode(postgres::config::SslMode::Disable);
            }
            PostgresTlsMode::Prefer => {
                parsed_config.ssl_mode(postgres::config::SslMode::Prefer);
            }
            PostgresTlsMode::Require | PostgresTlsMode::VerifyFull { .. } => {
                parsed_config.ssl_mode(postgres::config::SslMode::Require);
            }
        }
        let tls_connector = build_rustls_connector(&tls_mode)?;
        let client = open_prepared_postgres_client(&parsed_config, tls_connector.as_ref())?;
        Ok(Self {
            pool: Arc::new(ConnectionPool {
                state: Mutex::new(PoolState {
                    idle: vec![client],
                    live: 1,
                }),
                available: Condvar::new(),
                parsed_config: Some(parsed_config),
                tls_connector,
                max_size: pool_size.max(1),
            }),
            snapshot_retention: retention,
        })
    }

    #[must_use]
    pub fn with_snapshot_retention(mut self, retention: SnapshotRetention) -> Self {
        self.snapshot_retention = retention;
        self
    }

    pub fn snapshot_retention(&self) -> SnapshotRetention {
        self.snapshot_retention
    }

    /// Adopt a caller-supplied client as a single-connection pool. The pool
    /// cannot grow or re-establish this connection, which is the honest
    /// behavior for a connection this provider did not open.
    pub fn from_client(client: Client) -> Self {
        Self {
            pool: Arc::new(ConnectionPool {
                state: Mutex::new(PoolState {
                    idle: vec![client],
                    live: 1,
                }),
                available: Condvar::new(),
                parsed_config: None,
                tls_connector: None,
                max_size: 1,
            }),
            snapshot_retention: SnapshotRetention::default(),
        }
    }

    pub fn schema_sql() -> &'static str {
        POSTGRES_SCHEMA
    }

    pub fn install_schema(&self) -> ProviderResult<()> {
        let mut connection = self.pool.checkout()?;
        connection
            .client()
            .batch_execute(POSTGRES_SCHEMA)
            .map_err(db_error)
    }
}

#[cfg(feature = "postgres")]
impl PostgresProvider {
    fn append_decoded(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        decoded: BTreeMap<ChangeId, StoredChange>,
    ) -> ProviderResult<AppendReceipt> {
        let mut connection = self.pool.checkout()?;
        let client = connection.client();
        let mut transaction = client.transaction().map_err(db_error)?;
        // Acquire the transaction-scoped advisory lock in its own statement FIRST:
        // under PostgreSQL READ COMMITTED, each statement takes its MVCC snapshot
        // before execution, so reading seal + cursor in a subsequent statement
        // guarantees visibility of any concurrent seal or commit that held this lock.
        lock_postgres_scope(&mut transaction, document_id, scope_id)?;
        let (seal, mut next_cursor) =
            postgres_read_seal_and_max_cursor(&mut transaction, document_id, scope_id)?;
        if let Some(seal) = seal {
            return Err(ProviderError::ScopeSealed(Box::new(seal)));
        }

        // The batch inserts in chunked multi-row statements instead of one
        // round-trip per change. The untargeted ON CONFLICT DO NOTHING absorbs
        // a conflict on ANY unique constraint (change-id primary key or
        // actor-clock uniqueness) without aborting the transaction, and
        // RETURNING yields exactly the rows that were actually inserted.
        // Rows are emitted in ChangeId order, so BIGSERIAL assigns ascending
        // cursors in that order, matching the other two providers. Two rows of
        // one statement can never conflict with each other because
        // `admit_unique_record` already proved in-batch uniqueness on both
        // constraints before this function runs.
        let document_bytes = document_id.as_bytes().to_vec();
        let scope_bytes = scope_id.as_bytes().to_vec();
        let ordered = decoded.values().collect::<Vec<_>>();
        let mut inserted_ids = BTreeSet::new();
        for chunk in ordered.chunks(POSTGRES_INSERT_CHUNK_ROWS) {
            // Owned parameter storage kept alive for the whole statement; the
            // bind slice borrows from these.
            let change_id_bytes = chunk
                .iter()
                .map(|change| change.change_id.as_bytes().to_vec())
                .collect::<Vec<_>>();
            let actor_id_bytes = chunk
                .iter()
                .map(|change| change.actor_id.as_bytes().to_vec())
                .collect::<Vec<_>>();
            let sequence_bytes = chunk
                .iter()
                .map(|change| u64_to_be_vec(change.actor_sequence))
                .collect::<Vec<_>>();
            let canonical_bytes = chunk
                .iter()
                .map(|change| &*change.canonical_bytes)
                .collect::<Vec<&[u8]>>();

            let mut statement = String::from(
                "INSERT INTO arca_changes \
                 (document_id, scope_id, change_id, actor_id, actor_sequence, canonical_bytes) \
                 VALUES ",
            );
            let mut params: Vec<(&(dyn ToSql + Sync), Type)> =
                Vec::with_capacity(chunk.len() * 4 + 2);
            params.push((&document_bytes, Type::BYTEA));
            params.push((&scope_bytes, Type::BYTEA));
            for index in 0..chunk.len() {
                if index > 0 {
                    statement.push(',');
                }
                let base = index * 4 + 3;
                statement.push_str(&format!(
                    "($1,$2,${},${},${},${})",
                    base,
                    base + 1,
                    base + 2,
                    base + 3
                ));
                params.push((&change_id_bytes[index], Type::BYTEA));
                params.push((&actor_id_bytes[index], Type::BYTEA));
                params.push((&sequence_bytes[index], Type::BYTEA));
                params.push((&canonical_bytes[index], Type::BYTEA));
            }
            statement.push_str(" ON CONFLICT DO NOTHING RETURNING change_id, ingest_cursor");

            let rows = transaction
                .query_typed(statement.as_str(), &params)
                .map_err(db_error)?;
            for row in &rows {
                let change_id = ChangeId::from_bytes(fixed_32_from_db(row.get(0), "change_id")?);
                let cursor = i64_to_u64(row.get::<_, i64>(1), "ingest_cursor")?;
                next_cursor = next_cursor.max(cursor);
                inserted_ids.insert(change_id);
            }
        }

        // Classify per change in ChangeId order, exactly the precedence
        // MemoryProvider and FileSystemProvider implement in `preflight_append`:
        // change-id duplicate (idempotent existing vs ChangeIdCollision) first,
        // then ActorClockConflict. An error return drops the transaction, so a
        // conflicting batch rolls back atomically with nothing inserted, even
        // though later rows of the batch were already attempted. The one thing
        // that does not roll back is sequence consumption: BIGSERIAL values
        // drawn by the attempted rows stay drawn, so a rejected batch widens
        // the cursor gaps. SPEC-009 requires the cursor to be monotonic, not
        // dense, and every reader uses it only as a strict lower bound.
        let mut inserted = Vec::new();
        let mut existing = Vec::new();
        for change in decoded.values() {
            if inserted_ids.contains(&change.change_id) {
                inserted.push(change.change_id);
                continue;
            }
            if let Some(stored) =
                postgres_change_by_id(&mut transaction, document_id, scope_id, change.change_id)?
            {
                if stored.canonical_bytes != change.canonical_bytes {
                    return Err(ProviderError::ChangeIdCollision(change.change_id));
                }
                existing.push(change.change_id);
                continue;
            }
            let known = postgres_change_by_actor_clock(
                &mut transaction,
                document_id,
                scope_id,
                change.actor_id,
                change.actor_sequence,
            )?
            .ok_or_else(|| {
                ProviderError::CorruptStore(
                    "insert conflicted but neither change id nor actor clock is stored".into(),
                )
            })?;
            return Err(ProviderError::ActorClockConflict {
                known,
                attempted: change.change_id,
            });
        }
        transaction.commit().map_err(db_error)?;
        Ok(AppendReceipt {
            inserted_ids: inserted,
            existing_ids: existing,
            next_cursor,
        })
    }
}

#[cfg(feature = "postgres")]
impl DurableDocumentStore for PostgresProvider {
    fn append_batch(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        changes: &[Vec<u8>],
    ) -> ProviderResult<AppendReceipt> {
        let decoded = decode_unique_batch(document_id, scope_id, changes)?;
        self.append_decoded(document_id, scope_id, decoded)
    }

    fn append_validated_batch(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        changes: &[Arc<ChangeRecord>],
    ) -> ProviderResult<AppendReceipt> {
        let decoded = unique_stored_batch(document_id, scope_id, changes)?;
        self.append_decoded(document_id, scope_id, decoded)
    }

    fn load_actor_range(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        actor_id: ActorId,
        start_sequence: u64,
        end_sequence: u64,
    ) -> ProviderResult<ChangePage> {
        if end_sequence < start_sequence {
            return Ok(ChangePage {
                records: Vec::new(),
                next_cursor: None,
            });
        }
        let mut connection = self.pool.checkout()?;
        let client = connection.client();
        let rows = client
            .query_typed(
                "SELECT document_id, scope_id, change_id, actor_id, actor_sequence, \
                 canonical_bytes, ingest_cursor \
                 FROM arca_changes \
                 WHERE document_id = $1 AND scope_id = $2 AND actor_id = $3 \
                   AND actor_sequence >= $4 AND actor_sequence <= $5 \
                 ORDER BY actor_sequence ASC",
                &[
                    (&document_id.as_bytes().to_vec(), Type::BYTEA),
                    (&scope_id.as_bytes().to_vec(), Type::BYTEA),
                    (&actor_id.as_bytes().to_vec(), Type::BYTEA),
                    (&u64_to_be_vec(start_sequence), Type::BYTEA),
                    (&u64_to_be_vec(end_sequence), Type::BYTEA),
                ],
            )
            .map_err(db_error)?;
        let records = rows
            .iter()
            .map(postgres_row_to_change)
            .collect::<ProviderResult<Vec<_>>>()?;
        let next_cursor = records.last().map(|record| record.ingest_cursor);
        Ok(ChangePage {
            records,
            next_cursor,
        })
    }

    fn load_by_ids(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        change_ids: &[ChangeId],
    ) -> ProviderResult<Vec<StoredChange>> {
        if change_ids.is_empty() {
            return Ok(Vec::new());
        }
        // One statement instead of one round-trip per id. It also gives the
        // read a single point-in-time server snapshot, which the previous
        // per-id loop never had: under autocommit READ COMMITTED each of its
        // queries took its own snapshot, so a concurrent commit could be
        // straddled mid-loop.
        let requested = change_ids
            .iter()
            .map(|change_id| change_id.as_bytes().to_vec())
            .collect::<Vec<_>>();
        let mut connection = self.pool.checkout()?;
        let rows = connection
            .client()
            .query_typed(
                "SELECT document_id, scope_id, change_id, actor_id, actor_sequence, \
                 canonical_bytes, ingest_cursor \
                 FROM arca_changes \
                 WHERE document_id = $1 AND scope_id = $2 AND change_id = ANY($3)",
                &[
                    (&document_id.as_bytes().to_vec(), Type::BYTEA),
                    (&scope_id.as_bytes().to_vec(), Type::BYTEA),
                    (&requested, Type::BYTEA_ARRAY),
                ],
            )
            .map_err(db_error)?;
        let found = rows
            .iter()
            .map(|row| postgres_row_to_change(row).map(|record| (record.change_id, record)))
            .collect::<ProviderResult<BTreeMap<_, _>>>()?;
        // Emit in caller order, matching the historical per-id loop.
        Ok(change_ids
            .iter()
            .filter_map(|change_id| found.get(change_id).cloned())
            .collect())
    }

    fn load_after_cursor(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        cursor: Option<u64>,
        limit: usize,
    ) -> ProviderResult<ChangePage> {
        if limit == 0 {
            return Ok(ChangePage {
                records: Vec::new(),
                next_cursor: cursor,
            });
        }
        let limit = usize_to_i64(limit, "limit")?;
        let mut connection = self.pool.checkout()?;
        let client = connection.client();
        let rows = match cursor {
            Some(cursor) => {
                let document_bytes = document_id.as_bytes().to_vec();
                let scope_bytes = scope_id.as_bytes().to_vec();
                let cursor = u64_to_i64(cursor, "cursor")?;
                let params: &[(&(dyn ToSql + Sync), Type)] = &[
                    (&document_bytes, Type::BYTEA),
                    (&scope_bytes, Type::BYTEA),
                    (&cursor, Type::INT8),
                    (&limit, Type::INT8),
                ];
                client
                    .query_typed(
                        "SELECT document_id, scope_id, change_id, actor_id, actor_sequence, \
                     canonical_bytes, ingest_cursor \
                     FROM arca_changes \
                     WHERE document_id = $1 AND scope_id = $2 AND ingest_cursor > $3 \
                     ORDER BY ingest_cursor ASC \
                     LIMIT $4",
                        params,
                    )
                    .map_err(db_error)?
            }
            None => {
                let document_bytes = document_id.as_bytes().to_vec();
                let scope_bytes = scope_id.as_bytes().to_vec();
                let params: &[(&(dyn ToSql + Sync), Type)] = &[
                    (&document_bytes, Type::BYTEA),
                    (&scope_bytes, Type::BYTEA),
                    (&limit, Type::INT8),
                ];
                client
                    .query_typed(
                        "SELECT document_id, scope_id, change_id, actor_id, actor_sequence, \
                     canonical_bytes, ingest_cursor \
                     FROM arca_changes \
                     WHERE document_id = $1 AND scope_id = $2 \
                     ORDER BY ingest_cursor ASC \
                     LIMIT $3",
                        params,
                    )
                    .map_err(db_error)?
            }
        };
        let records = rows
            .iter()
            .map(postgres_row_to_change)
            .collect::<ProviderResult<Vec<_>>>()?;
        let next_cursor = records.last().map(|record| record.ingest_cursor).or(cursor);
        Ok(ChangePage {
            records,
            next_cursor,
        })
    }

    fn latest_ingest_cursor(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
    ) -> ProviderResult<Option<u64>> {
        let mut connection = self.pool.checkout()?;
        let client = connection.client();
        let document_bytes = document_id.as_bytes().to_vec();
        let scope_bytes = scope_id.as_bytes().to_vec();
        let row = client
            .query_typed_one(
                "SELECT COALESCE(MAX(ingest_cursor), 0) FROM arca_changes \
                 WHERE document_id = $1 AND scope_id = $2",
                &[(&document_bytes, Type::BYTEA), (&scope_bytes, Type::BYTEA)],
            )
            .map_err(db_error)?;
        Ok(Some(i64_to_u64(row.get::<_, i64>(0), "ingest_cursor")?))
    }

    fn read_latest_snapshot(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
    ) -> ProviderResult<Option<SnapshotRecord>> {
        let mut connection = self.pool.checkout()?;
        let client = connection.client();
        let Some(row) = client
            .query_typed_opt(
                "SELECT s.generation, s.actor_max, s.heads, s.format_version, \
                 s.canonical_state_epoch, s.canonical_bytes, s.checksum, s.ingest_cursor \
                 FROM arca_latest_snapshots latest \
                 JOIN arca_snapshots s \
                   ON s.document_id = latest.document_id \
                  AND s.scope_id = latest.scope_id \
                  AND s.generation = latest.generation \
                 WHERE latest.document_id = $1 AND latest.scope_id = $2",
                &[
                    (&document_id.as_bytes().to_vec(), Type::BYTEA),
                    (&scope_id.as_bytes().to_vec(), Type::BYTEA),
                ],
            )
            .map_err(db_error)?
        else {
            return Ok(None);
        };
        postgres_row_to_snapshot(&row).map(Some)
    }

    fn latest_snapshot_generation(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
    ) -> ProviderResult<Option<u64>> {
        let mut connection = self.pool.checkout()?;
        postgres_latest_generation(connection.client(), document_id, scope_id)
    }

    fn compare_and_swap_snapshot(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        expected_generation: u64,
        snapshot: SnapshotRecord,
    ) -> ProviderResult<bool> {
        validate_snapshot_record(&snapshot)?;
        let expected_next = expected_generation + 1;
        if snapshot.generation != expected_next {
            return Err(ProviderError::SnapshotGenerationMismatch {
                expected_next,
                actual: snapshot.generation,
            });
        }
        let mut connection = self.pool.checkout()?;
        let client = connection.client();
        let mut transaction = client.transaction().map_err(db_error)?;
        lock_postgres_scope(&mut transaction, document_id, scope_id)?;
        if let Some(seal) = postgres_read_seal(&mut transaction, document_id, scope_id)? {
            if snapshot.ingest_cursor > seal.sealed_ingest_cursor {
                return Err(ProviderError::ScopeSealed(Box::new(seal)));
            }
        }
        let current_generation =
            postgres_latest_generation(&mut transaction, document_id, scope_id)?.unwrap_or(0);
        if current_generation != expected_generation {
            return Ok(false);
        }

        let document_bytes = document_id.as_bytes().to_vec();
        let scope_bytes = scope_id.as_bytes().to_vec();
        let generation_bytes = u64_to_be_vec(snapshot.generation);
        let actor_max_bytes = encode_actor_max(&snapshot.actor_max);
        let heads_bytes = encode_heads(&snapshot.heads);
        let format_version = snapshot.snapshot_format_version as i32;
        let canonical_state_epoch = snapshot.canonical_state_epoch as i32;
        let checksum_bytes = snapshot.snapshot_blob_hash.as_bytes().to_vec();
        let ingest_cursor_bytes = u64_to_be_vec(snapshot.ingest_cursor);
        let snapshot_params: &[(&(dyn ToSql + Sync), Type)] = &[
            (&document_bytes, Type::BYTEA),
            (&scope_bytes, Type::BYTEA),
            (&generation_bytes, Type::BYTEA),
            (&actor_max_bytes, Type::BYTEA),
            (&heads_bytes, Type::BYTEA),
            (&format_version, Type::INT4),
            (&canonical_state_epoch, Type::INT4),
            (&snapshot.snapshot_bytes, Type::BYTEA),
            (&checksum_bytes, Type::BYTEA),
            (&ingest_cursor_bytes, Type::BYTEA),
        ];
        transaction
            .execute_typed(
                "INSERT INTO arca_snapshots \
                 (document_id, scope_id, generation, actor_max, heads, format_version, canonical_state_epoch, canonical_bytes, checksum, ingest_cursor) \
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)",
                snapshot_params,
            )
            .map_err(db_error)?;
        transaction
            .execute_typed(
                "INSERT INTO arca_latest_snapshots (document_id, scope_id, generation) \
                 VALUES ($1, $2, $3) \
                 ON CONFLICT (document_id, scope_id) DO UPDATE SET generation = EXCLUDED.generation",
                &[
                    (&document_id.as_bytes().to_vec(), Type::BYTEA),
                    (&scope_id.as_bytes().to_vec(), Type::BYTEA),
                    (&u64_to_be_vec(snapshot.generation), Type::BYTEA),
                ],
            )
            .map_err(db_error)?;
        if let SnapshotRetention::KeepLatest(keep) = self.snapshot_retention {
            let min_retained_gen = snapshot.generation.saturating_sub((keep.get() - 1) as u64);
            if min_retained_gen > 1 {
                transaction
                    .execute_typed(
                        "DELETE FROM arca_snapshots \
                         WHERE document_id = $1 AND scope_id = $2 AND generation < $3",
                        &[
                            (&document_bytes, Type::BYTEA),
                            (&scope_bytes, Type::BYTEA),
                            (&u64_to_be_vec(min_retained_gen), Type::BYTEA),
                        ],
                    )
                    .map_err(db_error)?;
            }
        }
        transaction.commit().map_err(db_error)?;
        Ok(true)
    }

    fn read_scope_lineage(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
    ) -> ProviderResult<ScopeLineage> {
        let mut connection = self.pool.checkout()?;
        let client = connection.client();
        let mut transaction = client.transaction().map_err(db_error)?;
        let predecessor = postgres_read_predecessor(&mut transaction, document_id, scope_id)?;
        let seal = postgres_read_seal(&mut transaction, document_id, scope_id)?;
        Ok(ScopeLineage { predecessor, seal })
    }

    fn record_scope_predecessor(&self, record: ScopePredecessorRecord) -> ProviderResult<()> {
        if (record.document_id, record.scope_id)
            == (record.predecessor_document_id, record.predecessor_scope_id)
        {
            return Err(ProviderError::InvalidLineageTarget);
        }
        let mut connection = self.pool.checkout()?;
        let client = connection.client();
        let mut transaction = client.transaction().map_err(db_error)?;
        lock_postgres_scope(&mut transaction, record.document_id, record.scope_id)?;
        if let Some(existing) =
            postgres_read_predecessor(&mut transaction, record.document_id, record.scope_id)?
        {
            if existing == record {
                return Ok(());
            }
            return Err(ProviderError::PredecessorAlreadyRecorded(Box::new(
                existing,
            )));
        }
        let (existing_seal, max_cursor) = postgres_read_seal_and_max_cursor(
            &mut transaction,
            record.document_id,
            record.scope_id,
        )?;
        let latest_gen =
            postgres_latest_generation(&mut transaction, record.document_id, record.scope_id)?;
        if max_cursor > 0 || latest_gen.is_some() || existing_seal.is_some() {
            return Err(ProviderError::NonEmptySuccessorScope);
        }
        transaction
            .execute_typed(
                "INSERT INTO arca_scope_predecessors \
                 (document_id, scope_id, predecessor_document_id, predecessor_scope_id, predecessor_state_hash, predecessor_heads) \
                 VALUES ($1, $2, $3, $4, $5, $6)",
                &[
                    (&record.document_id.as_bytes().to_vec(), Type::BYTEA),
                    (&record.scope_id.as_bytes().to_vec(), Type::BYTEA),
                    (
                        &record.predecessor_document_id.as_bytes().to_vec(),
                        Type::BYTEA,
                    ),
                    (
                        &record.predecessor_scope_id.as_bytes().to_vec(),
                        Type::BYTEA,
                    ),
                    (
                        &record.predecessor_state_hash.as_bytes().to_vec(),
                        Type::BYTEA,
                    ),
                    (&encode_heads(&record.predecessor_heads), Type::BYTEA),
                ],
            )
            .map_err(db_error)?;
        transaction.commit().map_err(db_error)?;
        Ok(())
    }

    fn seal_scope(&self, record: ScopeSealRecord) -> ProviderResult<()> {
        if (record.document_id, record.scope_id)
            == (record.successor_document_id, record.successor_scope_id)
        {
            return Err(ProviderError::InvalidLineageTarget);
        }
        let mut connection = self.pool.checkout()?;
        let client = connection.client();
        let mut transaction = client.transaction().map_err(db_error)?;
        lock_postgres_scope(&mut transaction, record.document_id, record.scope_id)?;
        let (existing_seal, current_cursor) = postgres_read_seal_and_max_cursor(
            &mut transaction,
            record.document_id,
            record.scope_id,
        )?;
        if let Some(existing) = existing_seal {
            if existing == record {
                return Ok(());
            }
            return Err(ProviderError::ScopeAlreadySealed(Box::new(existing)));
        }
        if current_cursor != record.sealed_ingest_cursor {
            return Err(ProviderError::SealCursorMismatch {
                expected: record.sealed_ingest_cursor,
                actual: current_cursor,
            });
        }
        transaction
            .execute_typed(
                "INSERT INTO arca_sealed_scopes \
                 (document_id, scope_id, sealed_state_hash, sealed_heads, sealed_ingest_cursor, successor_document_id, successor_scope_id) \
                 VALUES ($1, $2, $3, $4, $5, $6, $7)",
                &[
                    (&record.document_id.as_bytes().to_vec(), Type::BYTEA),
                    (&record.scope_id.as_bytes().to_vec(), Type::BYTEA),
                    (&record.sealed_state_hash.as_bytes().to_vec(), Type::BYTEA),
                    (&encode_heads(&record.sealed_heads), Type::BYTEA),
                    (&u64_to_be_vec(record.sealed_ingest_cursor), Type::BYTEA),
                    (
                        &record.successor_document_id.as_bytes().to_vec(),
                        Type::BYTEA,
                    ),
                    (
                        &record.successor_scope_id.as_bytes().to_vec(),
                        Type::BYTEA,
                    ),
                ],
            )
            .map_err(db_error)?;
        transaction.commit().map_err(db_error)?;
        Ok(())
    }

    fn list_scopes(&self, document_id: DocumentId) -> ProviderResult<Vec<ScopeId>> {
        let mut connection = self.pool.checkout()?;
        let client = connection.client();
        let rows = client
            .query_typed(
                "SELECT scope_id FROM ( \
                    SELECT scope_id FROM arca_changes WHERE document_id = $1 \
                    UNION \
                    SELECT scope_id FROM arca_latest_snapshots WHERE document_id = $1 \
                    UNION \
                    SELECT scope_id FROM arca_scope_predecessors WHERE document_id = $1 \
                    UNION \
                    SELECT scope_id FROM arca_sealed_scopes WHERE document_id = $1 \
                 ) scopes ORDER BY scope_id ASC",
                &[(&document_id.as_bytes().to_vec(), Type::BYTEA)],
            )
            .map_err(db_error)?;
        rows.iter()
            .map(|row| {
                ScopeId::try_from_slice(row.get::<_, Vec<u8>>(0).as_slice())
                    .map_err(ProviderError::from)
            })
            .collect()
    }

    fn health_check(&self) -> ProviderResult<ProviderHealth> {
        let mut connection = self.pool.checkout()?;
        let client = connection.client();
        client.query_typed_one("SELECT 1", &[]).map_err(db_error)?;
        Ok(ProviderHealth {
            healthy: true,
            detail: None,
        })
    }
}

#[derive(Debug, Clone)]
pub enum AnyProvider {
    Memory(MemoryProvider),
    FileSystem(FileSystemProvider),
    #[cfg(feature = "postgres")]
    Postgres(PostgresProvider),
}

impl DurableDocumentStore for AnyProvider {
    fn append_batch(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        changes: &[Vec<u8>],
    ) -> ProviderResult<AppendReceipt> {
        match self {
            Self::Memory(provider) => provider.append_batch(document_id, scope_id, changes),
            Self::FileSystem(provider) => provider.append_batch(document_id, scope_id, changes),
            #[cfg(feature = "postgres")]
            Self::Postgres(provider) => provider.append_batch(document_id, scope_id, changes),
        }
    }

    fn append_validated_batch(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        changes: &[Arc<ChangeRecord>],
    ) -> ProviderResult<AppendReceipt> {
        match self {
            Self::Memory(provider) => {
                provider.append_validated_batch(document_id, scope_id, changes)
            }
            Self::FileSystem(provider) => {
                provider.append_validated_batch(document_id, scope_id, changes)
            }
            #[cfg(feature = "postgres")]
            Self::Postgres(provider) => {
                provider.append_validated_batch(document_id, scope_id, changes)
            }
        }
    }

    fn load_actor_range(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        actor_id: ActorId,
        start_sequence: u64,
        end_sequence: u64,
    ) -> ProviderResult<ChangePage> {
        match self {
            Self::Memory(provider) => provider.load_actor_range(
                document_id,
                scope_id,
                actor_id,
                start_sequence,
                end_sequence,
            ),
            Self::FileSystem(provider) => provider.load_actor_range(
                document_id,
                scope_id,
                actor_id,
                start_sequence,
                end_sequence,
            ),
            #[cfg(feature = "postgres")]
            Self::Postgres(provider) => provider.load_actor_range(
                document_id,
                scope_id,
                actor_id,
                start_sequence,
                end_sequence,
            ),
        }
    }

    fn load_by_ids(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        change_ids: &[ChangeId],
    ) -> ProviderResult<Vec<StoredChange>> {
        match self {
            Self::Memory(provider) => provider.load_by_ids(document_id, scope_id, change_ids),
            Self::FileSystem(provider) => provider.load_by_ids(document_id, scope_id, change_ids),
            #[cfg(feature = "postgres")]
            Self::Postgres(provider) => provider.load_by_ids(document_id, scope_id, change_ids),
        }
    }

    fn load_after_cursor(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        cursor: Option<u64>,
        limit: usize,
    ) -> ProviderResult<ChangePage> {
        match self {
            Self::Memory(provider) => {
                provider.load_after_cursor(document_id, scope_id, cursor, limit)
            }
            Self::FileSystem(provider) => {
                provider.load_after_cursor(document_id, scope_id, cursor, limit)
            }
            #[cfg(feature = "postgres")]
            Self::Postgres(provider) => {
                provider.load_after_cursor(document_id, scope_id, cursor, limit)
            }
        }
    }

    fn latest_ingest_cursor(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
    ) -> ProviderResult<Option<u64>> {
        match self {
            Self::Memory(provider) => provider.latest_ingest_cursor(document_id, scope_id),
            Self::FileSystem(provider) => provider.latest_ingest_cursor(document_id, scope_id),
            #[cfg(feature = "postgres")]
            Self::Postgres(provider) => provider.latest_ingest_cursor(document_id, scope_id),
        }
    }

    fn read_latest_snapshot(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
    ) -> ProviderResult<Option<SnapshotRecord>> {
        match self {
            Self::Memory(provider) => provider.read_latest_snapshot(document_id, scope_id),
            Self::FileSystem(provider) => provider.read_latest_snapshot(document_id, scope_id),
            #[cfg(feature = "postgres")]
            Self::Postgres(provider) => provider.read_latest_snapshot(document_id, scope_id),
        }
    }

    fn latest_snapshot_generation(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
    ) -> ProviderResult<Option<u64>> {
        match self {
            Self::Memory(provider) => provider.latest_snapshot_generation(document_id, scope_id),
            Self::FileSystem(provider) => {
                provider.latest_snapshot_generation(document_id, scope_id)
            }
            #[cfg(feature = "postgres")]
            Self::Postgres(provider) => provider.latest_snapshot_generation(document_id, scope_id),
        }
    }

    fn compare_and_swap_snapshot(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        expected_generation: u64,
        snapshot: SnapshotRecord,
    ) -> ProviderResult<bool> {
        match self {
            Self::Memory(provider) => provider.compare_and_swap_snapshot(
                document_id,
                scope_id,
                expected_generation,
                snapshot,
            ),
            Self::FileSystem(provider) => provider.compare_and_swap_snapshot(
                document_id,
                scope_id,
                expected_generation,
                snapshot,
            ),
            #[cfg(feature = "postgres")]
            Self::Postgres(provider) => provider.compare_and_swap_snapshot(
                document_id,
                scope_id,
                expected_generation,
                snapshot,
            ),
        }
    }

    fn read_scope_lineage(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
    ) -> ProviderResult<ScopeLineage> {
        match self {
            Self::Memory(provider) => provider.read_scope_lineage(document_id, scope_id),
            Self::FileSystem(provider) => provider.read_scope_lineage(document_id, scope_id),
            #[cfg(feature = "postgres")]
            Self::Postgres(provider) => provider.read_scope_lineage(document_id, scope_id),
        }
    }

    fn record_scope_predecessor(&self, record: ScopePredecessorRecord) -> ProviderResult<()> {
        match self {
            Self::Memory(provider) => provider.record_scope_predecessor(record),
            Self::FileSystem(provider) => provider.record_scope_predecessor(record),
            #[cfg(feature = "postgres")]
            Self::Postgres(provider) => provider.record_scope_predecessor(record),
        }
    }

    fn seal_scope(&self, record: ScopeSealRecord) -> ProviderResult<()> {
        match self {
            Self::Memory(provider) => provider.seal_scope(record),
            Self::FileSystem(provider) => provider.seal_scope(record),
            #[cfg(feature = "postgres")]
            Self::Postgres(provider) => provider.seal_scope(record),
        }
    }

    fn list_scopes(&self, document_id: DocumentId) -> ProviderResult<Vec<ScopeId>> {
        match self {
            Self::Memory(provider) => provider.list_scopes(document_id),
            Self::FileSystem(provider) => provider.list_scopes(document_id),
            #[cfg(feature = "postgres")]
            Self::Postgres(provider) => provider.list_scopes(document_id),
        }
    }

    fn health_check(&self) -> ProviderResult<ProviderHealth> {
        match self {
            Self::Memory(provider) => provider.health_check(),
            Self::FileSystem(provider) => provider.health_check(),
            #[cfg(feature = "postgres")]
            Self::Postgres(provider) => provider.health_check(),
        }
    }
}

#[cfg(feature = "postgres")]
fn lock_postgres_scope(
    client: &mut impl postgres::GenericClient,
    document_id: DocumentId,
    scope_id: ScopeId,
) -> ProviderResult<()> {
    let key = format!("{}:{}", document_id.to_hex(), scope_id.to_hex());
    client
        .query_typed_one(
            "SELECT pg_advisory_xact_lock(hashtextextended($1, 0))",
            &[(&key, Type::TEXT)],
        )
        .map_err(db_error)?;
    Ok(())
}

/// Reads the scope's seal record (if any) and current `MAX(ingest_cursor)` in a
/// single unnamed extended-protocol round-trip. Must run in its own statement
/// AFTER `lock_postgres_scope` so PostgreSQL `READ COMMITTED` takes a fresh
/// MVCC snapshot that observes any commit that just released the advisory lock.
#[cfg(feature = "postgres")]
fn postgres_read_seal_and_max_cursor(
    client: &mut impl postgres::GenericClient,
    document_id: DocumentId,
    scope_id: ScopeId,
) -> ProviderResult<(Option<ScopeSealRecord>, u64)> {
    let document_bytes = document_id.as_bytes().to_vec();
    let scope_bytes = scope_id.as_bytes().to_vec();
    let row = client
        .query_typed_one(
            "SELECT \
                COALESCE( \
                    (SELECT MAX(ingest_cursor) FROM arca_changes \
                     WHERE document_id = $1 AND scope_id = $2), \
                    0 \
                ), \
                s.sealed_state_hash, \
                s.sealed_heads, \
                s.sealed_ingest_cursor, \
                s.successor_document_id, \
                s.successor_scope_id \
             FROM (SELECT 1) AS _scope_probe \
             LEFT JOIN arca_sealed_scopes s \
               ON s.document_id = $1 AND s.scope_id = $2",
            &[(&document_bytes, Type::BYTEA), (&scope_bytes, Type::BYTEA)],
        )
        .map_err(db_error)?;
    let max_cursor = i64_to_u64(row.get::<_, i64>(0), "ingest_cursor")?;
    let Some(sealed_state_hash_raw) = row.get::<_, Option<Vec<u8>>>(1) else {
        return Ok((None, max_cursor));
    };
    let sealed_heads_raw = row.get::<_, Option<Vec<u8>>>(2).ok_or_else(|| {
        ProviderError::CorruptStore("PostgreSQL scope seal missing sealed_heads".into())
    })?;
    let sealed_ingest_cursor_raw = row.get::<_, Option<Vec<u8>>>(3).ok_or_else(|| {
        ProviderError::CorruptStore("PostgreSQL scope seal missing sealed_ingest_cursor".into())
    })?;
    let successor_document_raw = row.get::<_, Option<Vec<u8>>>(4).ok_or_else(|| {
        ProviderError::CorruptStore("PostgreSQL scope seal missing successor_document_id".into())
    })?;
    let successor_scope_raw = row.get::<_, Option<Vec<u8>>>(5).ok_or_else(|| {
        ProviderError::CorruptStore("PostgreSQL scope seal missing successor_scope_id".into())
    })?;
    let sealed_state_hash = KernelStateHash::from_bytes(fixed_32_from_db(
        sealed_state_hash_raw,
        "sealed_state_hash",
    )?);
    let sealed_heads = decode_heads(sealed_heads_raw.as_slice())?;
    let sealed_ingest_cursor =
        u64_from_be_slice(sealed_ingest_cursor_raw.as_slice(), "sealed_ingest_cursor")?;
    let successor_document_id = DocumentId::from_bytes(fixed_16_from_db(
        successor_document_raw,
        "successor_document_id",
    )?);
    let successor_scope_id =
        ScopeId::from_bytes(fixed_16_from_db(successor_scope_raw, "successor_scope_id")?);
    if (document_id, scope_id) == (successor_document_id, successor_scope_id) {
        return Err(ProviderError::CorruptStore(
            "PostgreSQL scope seal self-links".into(),
        ));
    }
    Ok((
        Some(ScopeSealRecord {
            document_id,
            scope_id,
            sealed_state_hash,
            sealed_heads,
            sealed_ingest_cursor,
            successor_document_id,
            successor_scope_id,
        }),
        max_cursor,
    ))
}

#[cfg(feature = "postgres")]
fn postgres_change_by_id(
    client: &mut impl postgres::GenericClient,
    document_id: DocumentId,
    scope_id: ScopeId,
    change_id: ChangeId,
) -> ProviderResult<Option<StoredChange>> {
    client
        .query_typed_opt(
            "SELECT document_id, scope_id, change_id, actor_id, actor_sequence, \
             canonical_bytes, ingest_cursor \
             FROM arca_changes \
             WHERE document_id = $1 AND scope_id = $2 AND change_id = $3",
            &[
                (&document_id.as_bytes().to_vec(), Type::BYTEA),
                (&scope_id.as_bytes().to_vec(), Type::BYTEA),
                (&change_id.as_bytes().to_vec(), Type::BYTEA),
            ],
        )
        .map_err(db_error)?
        .map(|row| postgres_row_to_change(&row))
        .transpose()
}

#[cfg(feature = "postgres")]
fn postgres_change_by_actor_clock(
    client: &mut impl postgres::GenericClient,
    document_id: DocumentId,
    scope_id: ScopeId,
    actor_id: ActorId,
    actor_sequence: u64,
) -> ProviderResult<Option<ChangeId>> {
    client
        .query_typed_opt(
            "SELECT change_id FROM arca_changes \
             WHERE document_id = $1 AND scope_id = $2 AND actor_id = $3 AND actor_sequence = $4",
            &[
                (&document_id.as_bytes().to_vec(), Type::BYTEA),
                (&scope_id.as_bytes().to_vec(), Type::BYTEA),
                (&actor_id.as_bytes().to_vec(), Type::BYTEA),
                (&u64_to_be_vec(actor_sequence), Type::BYTEA),
            ],
        )
        .map_err(db_error)?
        .map(|row| fixed_32_from_db(row.get(0), "change_id").map(ChangeId::from_bytes))
        .transpose()
}

#[cfg(feature = "postgres")]
fn postgres_latest_generation(
    client: &mut impl postgres::GenericClient,
    document_id: DocumentId,
    scope_id: ScopeId,
) -> ProviderResult<Option<u64>> {
    client
        .query_typed_opt(
            "SELECT generation FROM arca_latest_snapshots \
             WHERE document_id = $1 AND scope_id = $2",
            &[
                (&document_id.as_bytes().to_vec(), Type::BYTEA),
                (&scope_id.as_bytes().to_vec(), Type::BYTEA),
            ],
        )
        .map_err(db_error)?
        .map(|row| u64_from_be_slice(row.get::<_, Vec<u8>>(0).as_slice(), "generation"))
        .transpose()
}

#[cfg(feature = "postgres")]
fn postgres_read_predecessor(
    client: &mut impl postgres::GenericClient,
    document_id: DocumentId,
    scope_id: ScopeId,
) -> ProviderResult<Option<ScopePredecessorRecord>> {
    let Some(row) = client
        .query_typed_opt(
            "SELECT predecessor_document_id, predecessor_scope_id, predecessor_state_hash, predecessor_heads \
             FROM arca_scope_predecessors \
             WHERE document_id = $1 AND scope_id = $2",
            &[
                (&document_id.as_bytes().to_vec(), Type::BYTEA),
                (&scope_id.as_bytes().to_vec(), Type::BYTEA),
            ],
        )
        .map_err(db_error)?
    else {
        return Ok(None);
    };
    let predecessor_document_id =
        DocumentId::from_bytes(fixed_16_from_db(row.get(0), "predecessor_document_id")?);
    let predecessor_scope_id =
        ScopeId::from_bytes(fixed_16_from_db(row.get(1), "predecessor_scope_id")?);
    if (document_id, scope_id) == (predecessor_document_id, predecessor_scope_id) {
        return Err(ProviderError::CorruptStore(
            "PostgreSQL scope predecessor self-links".into(),
        ));
    }
    let predecessor_state_hash =
        KernelStateHash::from_bytes(fixed_32_from_db(row.get(2), "predecessor_state_hash")?);
    let predecessor_heads = decode_heads(row.get::<_, Vec<u8>>(3).as_slice())?;
    Ok(Some(ScopePredecessorRecord {
        document_id,
        scope_id,
        predecessor_document_id,
        predecessor_scope_id,
        predecessor_state_hash,
        predecessor_heads,
    }))
}

#[cfg(feature = "postgres")]
fn postgres_read_seal(
    client: &mut impl postgres::GenericClient,
    document_id: DocumentId,
    scope_id: ScopeId,
) -> ProviderResult<Option<ScopeSealRecord>> {
    let Some(row) = client
        .query_typed_opt(
            "SELECT sealed_state_hash, sealed_heads, sealed_ingest_cursor, successor_document_id, successor_scope_id \
             FROM arca_sealed_scopes \
             WHERE document_id = $1 AND scope_id = $2",
            &[
                (&document_id.as_bytes().to_vec(), Type::BYTEA),
                (&scope_id.as_bytes().to_vec(), Type::BYTEA),
            ],
        )
        .map_err(db_error)?
    else {
        return Ok(None);
    };
    let sealed_state_hash =
        KernelStateHash::from_bytes(fixed_32_from_db(row.get(0), "sealed_state_hash")?);
    let sealed_heads = decode_heads(row.get::<_, Vec<u8>>(1).as_slice())?;
    let sealed_ingest_cursor =
        u64_from_be_slice(row.get::<_, Vec<u8>>(2).as_slice(), "sealed_ingest_cursor")?;
    let successor_document_id =
        DocumentId::from_bytes(fixed_16_from_db(row.get(3), "successor_document_id")?);
    let successor_scope_id =
        ScopeId::from_bytes(fixed_16_from_db(row.get(4), "successor_scope_id")?);
    if (document_id, scope_id) == (successor_document_id, successor_scope_id) {
        return Err(ProviderError::CorruptStore(
            "PostgreSQL scope seal self-links".into(),
        ));
    }
    Ok(Some(ScopeSealRecord {
        document_id,
        scope_id,
        sealed_state_hash,
        sealed_heads,
        sealed_ingest_cursor,
        successor_document_id,
        successor_scope_id,
    }))
}

#[cfg(feature = "postgres")]
fn postgres_row_to_change(row: &postgres::Row) -> ProviderResult<StoredChange> {
    Ok(StoredChange {
        document_id: DocumentId::from_bytes(fixed_16_from_db(row.get(0), "document_id")?),
        scope_id: ScopeId::from_bytes(fixed_16_from_db(row.get(1), "scope_id")?),
        change_id: ChangeId::from_bytes(fixed_32_from_db(row.get(2), "change_id")?),
        actor_id: ActorId::from_bytes(fixed_16_from_db(row.get(3), "actor_id")?),
        actor_sequence: u64_from_be_slice(row.get::<_, Vec<u8>>(4).as_slice(), "actor_sequence")?,
        canonical_bytes: Arc::from(row.get::<_, Vec<u8>>(5)),
        ingest_cursor: i64_to_u64(row.get::<_, i64>(6), "ingest_cursor")?,
    })
}

#[cfg(feature = "postgres")]
fn postgres_row_to_snapshot(row: &postgres::Row) -> ProviderResult<SnapshotRecord> {
    let generation = u64_from_be_slice(row.get::<_, Vec<u8>>(0).as_slice(), "generation")?;
    let actor_max = decode_actor_max(row.get::<_, Vec<u8>>(1).as_slice())?;
    let heads = decode_heads(row.get::<_, Vec<u8>>(2).as_slice())?;
    let format_version = i32_to_u16(row.get::<_, i32>(3), "format_version")?;
    let canonical_state_epoch = i32_to_u16(row.get::<_, i32>(4), "canonical_state_epoch")?;
    let canonical_bytes = row.get::<_, Vec<u8>>(5);
    let checksum = SnapshotBlobHash::from_bytes(fixed_32_from_db(row.get(6), "checksum")?);
    let ingest_cursor = u64_from_be_slice(row.get::<_, Vec<u8>>(7).as_slice(), "ingest_cursor")?;
    let record = SnapshotRecord {
        generation,
        actor_max,
        heads,
        snapshot_format_version: format_version,
        canonical_state_epoch,
        snapshot_bytes: canonical_bytes,
        snapshot_blob_hash: checksum,
        ingest_cursor,
    };
    validate_snapshot_record(&record)?;
    Ok(record)
}

#[cfg(feature = "postgres")]
fn encode_actor_max(actor_max: &BTreeMap<ActorId, u64>) -> Vec<u8> {
    let mut out = Vec::new();
    for (actor_id, sequence) in actor_max {
        out.extend_from_slice(actor_id.to_hex().as_bytes());
        out.push(b'\t');
        out.extend_from_slice(sequence.to_string().as_bytes());
        out.push(b'\n');
    }
    out
}

#[cfg(feature = "postgres")]
fn decode_actor_max(bytes: &[u8]) -> ProviderResult<BTreeMap<ActorId, u64>> {
    let text = std::str::from_utf8(bytes).map_err(|_| {
        ProviderError::CorruptStore("PostgreSQL snapshot actor index is not UTF-8".into())
    })?;
    let mut actor_max = BTreeMap::new();
    for (line_index, line) in text.lines().enumerate() {
        if line.is_empty() {
            continue;
        }
        let mut fields = line.split('\t');
        let actor_hex = fields.next().ok_or_else(|| {
            ProviderError::CorruptStore(format!(
                "PostgreSQL snapshot actor line {} is missing actor id",
                line_index + 1
            ))
        })?;
        let sequence = fields.next().ok_or_else(|| {
            ProviderError::CorruptStore(format!(
                "PostgreSQL snapshot actor line {} is missing sequence",
                line_index + 1
            ))
        })?;
        if fields.next().is_some() {
            return Err(ProviderError::CorruptStore(format!(
                "PostgreSQL snapshot actor line {} has too many fields",
                line_index + 1
            )));
        }
        let actor_id = ActorId::from_hex(actor_hex)?;
        let sequence = sequence.parse::<u64>().map_err(|_| {
            ProviderError::CorruptStore(format!(
                "PostgreSQL snapshot actor line {} has invalid sequence",
                line_index + 1
            ))
        })?;
        if actor_max.insert(actor_id, sequence).is_some() {
            return Err(ProviderError::CorruptStore(format!(
                "PostgreSQL snapshot actor line {} duplicates actor id",
                line_index + 1
            )));
        }
    }
    Ok(actor_max)
}

#[cfg(feature = "postgres")]
fn encode_heads(heads: &BTreeSet<ChangeId>) -> Vec<u8> {
    let mut out = Vec::new();
    for head in heads {
        out.extend_from_slice(head.to_hex().as_bytes());
        out.push(b'\n');
    }
    out
}

#[cfg(feature = "postgres")]
fn decode_heads(bytes: &[u8]) -> ProviderResult<BTreeSet<ChangeId>> {
    let text = std::str::from_utf8(bytes).map_err(|_| {
        ProviderError::CorruptStore("PostgreSQL snapshot heads index is not UTF-8".into())
    })?;
    let mut heads = BTreeSet::new();
    for (line_index, line) in text.lines().enumerate() {
        if line.is_empty() {
            continue;
        }
        let head = ChangeId::from_hex(line)?;
        if !heads.insert(head) {
            return Err(ProviderError::CorruptStore(format!(
                "PostgreSQL snapshot head line {} duplicates change id",
                line_index + 1
            )));
        }
    }
    Ok(heads)
}

#[cfg(feature = "postgres")]
fn fixed_16_from_db(bytes: Vec<u8>, field: &str) -> ProviderResult<[u8; 16]> {
    bytes.try_into().map_err(|bytes: Vec<u8>| {
        ProviderError::CorruptStore(format!(
            "PostgreSQL field {field} expected 16 bytes, got {}",
            bytes.len()
        ))
    })
}

#[cfg(feature = "postgres")]
fn fixed_32_from_db(bytes: Vec<u8>, field: &str) -> ProviderResult<[u8; 32]> {
    bytes.try_into().map_err(|bytes: Vec<u8>| {
        ProviderError::CorruptStore(format!(
            "PostgreSQL field {field} expected 32 bytes, got {}",
            bytes.len()
        ))
    })
}

#[cfg(feature = "postgres")]
fn u64_to_be_vec(value: u64) -> Vec<u8> {
    value.to_be_bytes().to_vec()
}

#[cfg(feature = "postgres")]
fn u64_from_be_slice(bytes: &[u8], field: &str) -> ProviderResult<u64> {
    let bytes: [u8; 8] = bytes.try_into().map_err(|_| {
        ProviderError::CorruptStore(format!(
            "PostgreSQL field {field} expected 8 bytes, got {}",
            bytes.len()
        ))
    })?;
    Ok(u64::from_be_bytes(bytes))
}

#[cfg(feature = "postgres")]
fn u64_to_i64(value: u64, field: &str) -> ProviderResult<i64> {
    i64::try_from(value)
        .map_err(|_| ProviderError::Database(format!("{field} exceeds PostgreSQL BIGINT range")))
}

#[cfg(feature = "postgres")]
fn i64_to_u64(value: i64, field: &str) -> ProviderResult<u64> {
    u64::try_from(value)
        .map_err(|_| ProviderError::CorruptStore(format!("PostgreSQL field {field} is negative")))
}

#[cfg(feature = "postgres")]
fn usize_to_i64(value: usize, field: &str) -> ProviderResult<i64> {
    i64::try_from(value)
        .map_err(|_| ProviderError::Database(format!("{field} exceeds PostgreSQL BIGINT range")))
}

#[cfg(feature = "postgres")]
fn i32_to_u16(value: i32, field: &str) -> ProviderResult<u16> {
    u16::try_from(value).map_err(|_| {
        ProviderError::CorruptStore(format!("PostgreSQL field {field} is outside u16 range"))
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct StoredChangeMeta {
    actor_id: ActorId,
    actor_sequence: u64,
    ingest_cursor: u64,
}

#[derive(Debug, Default)]
struct FileScopeState {
    by_id: BTreeMap<ChangeId, StoredChangeMeta>,
    actor_clock: BTreeMap<(ActorId, u64), ChangeId>,
    by_cursor: BTreeMap<u64, ChangeId>,
    next_cursor: u64,
    predecessor: Option<ScopePredecessorRecord>,
    seal: Option<ScopeSealRecord>,
    // A scope entry may exist in the map (created for lock ownership) before it
    // has been hydrated from disk. Hydration is deferred until a caller that
    // needs the in-memory index touches the scope, so pure snapshot/serialize
    // operations never pay the change-log read.
    hydrated: bool,
}

/// Classify a decoded batch against already-stored scope state before any
/// mutation, so a rejected batch leaves the store untouched. Precedence:
/// per change, in ChangeId order, `ChangeIdCollision` strictly before
/// `ActorClockConflict`.
fn preflight_append(
    by_id: &BTreeMap<ChangeId, StoredChange>,
    actor_clock: &BTreeMap<(ActorId, u64), ChangeId>,
    decoded: &BTreeMap<ChangeId, StoredChange>,
) -> ProviderResult<()> {
    for change in decoded.values() {
        if let Some(existing) = by_id.get(&change.change_id) {
            if existing.canonical_bytes != change.canonical_bytes {
                return Err(ProviderError::ChangeIdCollision(change.change_id));
            }
            continue;
        }
        if let Some(known) = actor_clock
            .get(&(change.actor_id, change.actor_sequence))
            .copied()
        {
            if known != change.change_id {
                return Err(ProviderError::ActorClockConflict {
                    known,
                    attempted: change.change_id,
                });
            }
        }
    }
    Ok(())
}

fn preflight_append_fs(
    scope_dir: &Path,
    by_id: &BTreeMap<ChangeId, StoredChangeMeta>,
    actor_clock: &BTreeMap<(ActorId, u64), ChangeId>,
    decoded: &BTreeMap<ChangeId, StoredChange>,
) -> ProviderResult<()> {
    for change in decoded.values() {
        if by_id.contains_key(&change.change_id) {
            let existing_bytes =
                fs::read(change_file_path(scope_dir, change.change_id)).map_err(io_error)?;
            if existing_bytes[..] != change.canonical_bytes[..] {
                return Err(ProviderError::ChangeIdCollision(change.change_id));
            }
            continue;
        }
        if let Some(&known) = actor_clock.get(&(change.actor_id, change.actor_sequence)) {
            if known != change.change_id {
                return Err(ProviderError::ActorClockConflict {
                    known,
                    attempted: change.change_id,
                });
            }
        }
    }
    Ok(())
}

fn read_stored_change(
    document_id: DocumentId,
    scope_id: ScopeId,
    scope_dir: &Path,
    change_id: ChangeId,
    meta: StoredChangeMeta,
) -> ProviderResult<StoredChange> {
    #[cfg(test)]
    FS_CHANGE_FILE_READS.with(|reads| reads.set(reads.get() + 1));
    let bytes = fs::read(change_file_path(scope_dir, change_id)).map_err(io_error)?;
    let record = ChangeRecord::decode(&bytes).map_err(|error| {
        ProviderError::CorruptStore(format!(
            "stored change {} failed canonical decode: {error}",
            change_id.to_hex()
        ))
    })?;
    if record.id() != change_id {
        return Err(ProviderError::CorruptStore(format!(
            "stored change {} id does not match bytes",
            change_id.to_hex()
        )));
    }
    let body = record.body();
    if body.document_id() != document_id || body.scope_id() != scope_id {
        return Err(ProviderError::CorruptStore(format!(
            "stored change {} targets another document or scope",
            change_id.to_hex()
        )));
    }
    if body.actor_id() != meta.actor_id || body.actor_sequence() != meta.actor_sequence {
        return Err(ProviderError::CorruptStore(format!(
            "stored change {} actor clock does not match index",
            change_id.to_hex()
        )));
    }
    Ok(StoredChange {
        document_id,
        scope_id,
        change_id,
        actor_id: meta.actor_id,
        actor_sequence: meta.actor_sequence,
        canonical_bytes: Arc::from(bytes),
        ingest_cursor: meta.ingest_cursor,
    })
}

const BATCH_BEGIN_PREFIX: &str = "BATCH_BEGIN\t";
const BATCH_COMMIT_PREFIX: &str = "BATCH_COMMIT\t";

struct PendingLogBatch {
    start_offset: usize,
    expected_count: usize,
    records: Vec<(usize, (u64, ChangeId, ActorId, u64))>,
}

fn parse_log_record_line(
    line: &str,
    line_index: usize,
) -> ProviderResult<(u64, ChangeId, ActorId, u64)> {
    let mut fields = line.split('\t');
    let cursor = fields
        .next()
        .ok_or_else(|| corrupt_log(line_index, "missing cursor"))?
        .parse::<u64>()
        .map_err(|_| corrupt_log(line_index, "invalid cursor"))?;
    let change_hex = fields
        .next()
        .ok_or_else(|| corrupt_log(line_index, "missing change id"))?;
    let actor_hex = fields
        .next()
        .ok_or_else(|| corrupt_log(line_index, "missing actor id"))?;
    let actor_sequence = fields
        .next()
        .ok_or_else(|| corrupt_log(line_index, "missing actor sequence"))?
        .parse::<u64>()
        .map_err(|_| corrupt_log(line_index, "invalid actor sequence"))?;
    if fields.next().is_some() {
        return Err(corrupt_log(line_index, "too many fields"));
    }
    let change_id =
        ChangeId::from_hex(change_hex).map_err(|_| corrupt_log(line_index, "invalid change id"))?;
    let actor_id =
        ActorId::from_hex(actor_hex).map_err(|_| corrupt_log(line_index, "invalid actor id"))?;
    Ok((cursor, change_id, actor_id, actor_sequence))
}

fn commit_log_record(
    state: &mut FileScopeState,
    (cursor, change_id, actor_id, actor_sequence): (u64, ChangeId, ActorId, u64),
    line_index: usize,
) -> ProviderResult<()> {
    if state.by_cursor.insert(cursor, change_id).is_some() {
        return Err(corrupt_log(line_index, "duplicate cursor"));
    }
    if state
        .actor_clock
        .insert((actor_id, actor_sequence), change_id)
        .is_some()
    {
        return Err(corrupt_log(line_index, "duplicate actor clock"));
    }
    if state
        .by_id
        .insert(
            change_id,
            StoredChangeMeta {
                actor_id,
                actor_sequence,
                ingest_cursor: cursor,
            },
        )
        .is_some()
    {
        return Err(corrupt_log(line_index, "duplicate change id"));
    }
    state.next_cursor = state.next_cursor.max(cursor);
    Ok(())
}

fn read_filesystem_scope(
    document_id: DocumentId,
    scope_id: ScopeId,
    scope_dir: &Path,
) -> ProviderResult<FileScopeState> {
    let mut state = FileScopeState::default();
    let log_path = scope_log_path(scope_dir);
    if log_path.exists() {
        let log_bytes = fs::read(&log_path).map_err(io_error)?;
        // Torn-tail and uncommitted-batch recovery:
        // - Single-change batches (and legacy logs) commit on a single
        //   newline-terminated record line.
        // - Multi-change batches are framed by `BATCH_BEGIN\t<count>\n` ...
        //   `BATCH_COMMIT\t<count>\n` and become visible atomically only once
        //   their closing `BATCH_COMMIT` line and trailing newline are durable.
        // Any unterminated tail or open batch at EOF is an unacknowledged crash
        // artifact: roll it back and truncate `accepted.log` to the last clean
        // committed boundary. Any malformation in complete newline-terminated
        // lines stays a hard `CorruptStore`.
        let committed_nl_len = match log_bytes.iter().rposition(|byte| *byte == b'\n') {
            Some(last_newline) => last_newline + 1,
            None => 0,
        };
        let log = std::str::from_utf8(&log_bytes[..committed_nl_len])
            .map_err(|_| corrupt_log(0, "log is not valid utf-8"))?;
        let mut offset = 0usize;
        let mut pending_batch: Option<PendingLogBatch> = None;
        for (line_index, raw_line) in log.split_inclusive('\n').enumerate() {
            let line_start = offset;
            offset += raw_line.len();
            let line = raw_line.strip_suffix('\n').unwrap_or(raw_line);
            if let Some(count_str) = line.strip_prefix(BATCH_BEGIN_PREFIX) {
                if pending_batch.is_some() {
                    return Err(corrupt_log(line_index, "nested batch begin"));
                }
                let expected_count = count_str
                    .parse::<usize>()
                    .map_err(|_| corrupt_log(line_index, "invalid batch begin count"))?;
                if expected_count == 0 {
                    return Err(corrupt_log(line_index, "empty batch begin"));
                }
                pending_batch = Some(PendingLogBatch {
                    start_offset: line_start,
                    expected_count,
                    records: Vec::new(),
                });
                continue;
            }
            if let Some(count_str) = line.strip_prefix(BATCH_COMMIT_PREFIX) {
                let commit_count = count_str
                    .parse::<usize>()
                    .map_err(|_| corrupt_log(line_index, "invalid batch commit count"))?;
                let batch = pending_batch
                    .take()
                    .ok_or_else(|| corrupt_log(line_index, "batch commit without begin"))?;
                if commit_count != batch.expected_count
                    || batch.records.len() != batch.expected_count
                {
                    return Err(corrupt_log(line_index, "batch record count mismatch"));
                }
                for (rec_line_index, record) in batch.records {
                    commit_log_record(&mut state, record, rec_line_index)?;
                }
                continue;
            }
            if let Some(batch) = pending_batch.as_mut() {
                if batch.records.len() >= batch.expected_count {
                    return Err(corrupt_log(
                        line_index,
                        "batch exceeds declared record count before commit",
                    ));
                }
                let record = parse_log_record_line(line, line_index)?;
                batch.records.push((line_index, record));
                continue;
            }
            if line.trim().is_empty() {
                continue;
            }
            let record = parse_log_record_line(line, line_index)?;
            commit_log_record(&mut state, record, line_index)?;
        }
        let committed_len = match pending_batch {
            Some(uncommitted) => uncommitted.start_offset,
            None => committed_nl_len,
        };
        if committed_len < log_bytes.len() {
            truncate_scope_log(&log_path, committed_len, scope_dir)?;
        }
    }
    state.predecessor = read_filesystem_predecessor(document_id, scope_id, scope_dir)?;
    state.seal = read_filesystem_seal(document_id, scope_id, scope_dir)?;
    if let Some(seal) = &state.seal {
        if state.next_cursor != seal.sealed_ingest_cursor {
            return Err(ProviderError::CorruptStore(format!(
                "sealed scope cursor mismatch on disk: accepted.log cursor {} != seal.meta cursor {}",
                state.next_cursor, seal.sealed_ingest_cursor
            )));
        }
    }
    Ok(state)
}

/// Write one change file durably. The directory sync that makes the rename
/// durable is NOT issued here: every temp file and every rename target of a
/// batch lives in the same `changes/` directory, so the caller issues one sync
/// per batch instead of one per change. The caller must sync before writing
/// any log line for this change, including when an identical file already
/// existed and this call renamed nothing - a previous batch may have left that
/// file un-synced.
fn write_change_file(scope_dir: &Path, change: &StoredChange) -> ProviderResult<()> {
    let final_path = change_file_path(scope_dir, change.change_id);
    if final_path.exists() {
        let existing = fs::read(&final_path).map_err(io_error)?;
        if existing[..] == change.canonical_bytes[..] {
            return Ok(());
        }
        return Err(ProviderError::ChangeIdCollision(change.change_id));
    }
    let tmp_path = write_temp_file_sync(&final_path, &change.canonical_bytes)?;
    if let Err(error) = fs::rename(&tmp_path, &final_path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(io_error(error));
    }
    Ok(())
}

/// Append newline-terminated log lines in one fsynced write. Single-change
/// batches commit on one newline-terminated line; multi-change batches are
/// wrapped in `BATCH_BEGIN\t<count>\n` ... `BATCH_COMMIT\t<count>\n` so
/// recovery rolls back any truncated or uncommitted multi-change batch
/// atomically.
fn append_scope_log_lines(
    scope_dir: &Path,
    entries: &[(u64, ChangeId, ActorId, u64)],
) -> ProviderResult<()> {
    let mut lines = String::new();
    let framed = entries.len() > 1;
    if framed {
        lines.push_str(BATCH_BEGIN_PREFIX);
        lines.push_str(&entries.len().to_string());
        lines.push('\n');
    }
    for (cursor, change_id, actor_id, actor_sequence) in entries {
        lines.push_str(&cursor.to_string());
        lines.push('\t');
        lines.push_str(&change_id.to_hex());
        lines.push('\t');
        lines.push_str(&actor_id.to_hex());
        lines.push('\t');
        lines.push_str(&actor_sequence.to_string());
        lines.push('\n');
    }
    if framed {
        lines.push_str(BATCH_COMMIT_PREFIX);
        lines.push_str(&entries.len().to_string());
        lines.push('\n');
    }
    let log_path = scope_log_path(scope_dir);
    let created = !log_path.exists();
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log_path)
        .map_err(io_error)?;
    file.write_all(lines.as_bytes()).map_err(io_error)?;
    file.sync_all().map_err(io_error)?;
    if created {
        sync_dir(scope_dir)?;
    }
    Ok(())
}

fn truncate_scope_log(log_path: &Path, len: usize, scope_dir: &Path) -> ProviderResult<()> {
    let file = fs::OpenOptions::new()
        .write(true)
        .open(log_path)
        .map_err(io_error)?;
    file.set_len(len as u64).map_err(io_error)?;
    file.sync_all().map_err(io_error)?;
    sync_dir(scope_dir)?;
    Ok(())
}

fn read_filesystem_latest_generation(scope_dir: &Path) -> ProviderResult<Option<u64>> {
    let meta_path = snapshot_meta_path(scope_dir);
    if !meta_path.exists() {
        return Ok(None);
    }
    let raw = fs::read(&meta_path).map_err(io_error)?;
    let meta =
        std::str::from_utf8(&raw).map_err(|_| corrupt_snapshot(0, "metadata is not utf-8"))?;
    let mut generation = None;
    for (line_index, line) in meta.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let mut fields = line.split('\t');
        if fields.next() == Some("generation") {
            let value = fields
                .next()
                .ok_or_else(|| corrupt_snapshot(line_index, "missing generation"))?;
            if fields.next().is_some() {
                return Err(corrupt_snapshot(line_index, "invalid generation"));
            }
            generation = Some(
                value
                    .parse::<u64>()
                    .map_err(|_| corrupt_snapshot(line_index, "invalid generation"))?,
            );
            break;
        }
    }
    let generation = generation.ok_or_else(|| corrupt_snapshot(0, "missing generation"))?;
    Ok(Some(generation))
}

fn read_filesystem_snapshot(scope_dir: &Path) -> ProviderResult<Option<SnapshotRecord>> {
    let meta_path = snapshot_meta_path(scope_dir);
    if !meta_path.exists() {
        return Ok(None);
    }
    let meta = fs::read_to_string(meta_path).map_err(io_error)?;
    let mut generation = None;
    let mut format_version = None;
    let mut canonical_state_epoch = None;
    let mut checksum = None;
    let mut ingest_cursor = None;
    let mut actor_max = BTreeMap::new();
    let mut heads = BTreeSet::new();
    for (line_index, line) in meta.lines().enumerate() {
        if line.trim().is_empty() {
            continue;
        }
        let fields = line.split('\t').collect::<Vec<_>>();
        match fields.as_slice() {
            ["generation", value] => {
                generation = Some(
                    value
                        .parse::<u64>()
                        .map_err(|_| corrupt_snapshot(line_index, "invalid generation"))?,
                );
            }
            ["format_version", value] => {
                format_version = Some(
                    value
                        .parse::<u16>()
                        .map_err(|_| corrupt_snapshot(line_index, "invalid format version"))?,
                );
            }
            ["canonical_state_epoch", value] => {
                canonical_state_epoch =
                    Some(value.parse::<u16>().map_err(|_| {
                        corrupt_snapshot(line_index, "invalid canonical state epoch")
                    })?);
            }
            ["checksum", value] => {
                checksum = Some(
                    SnapshotBlobHash::from_hex(value)
                        .map_err(|_| corrupt_snapshot(line_index, "invalid checksum"))?,
                );
            }
            ["ingest_cursor", value] => {
                ingest_cursor = Some(
                    value
                        .parse::<u64>()
                        .map_err(|_| corrupt_snapshot(line_index, "invalid ingest cursor"))?,
                );
            }
            ["actor", actor_hex, sequence] => {
                let actor_id = ActorId::from_hex(actor_hex)
                    .map_err(|_| corrupt_snapshot(line_index, "invalid actor id"))?;
                let sequence = sequence
                    .parse::<u64>()
                    .map_err(|_| corrupt_snapshot(line_index, "invalid actor sequence"))?;
                if actor_max.insert(actor_id, sequence).is_some() {
                    return Err(corrupt_snapshot(line_index, "duplicate actor entry"));
                }
            }
            ["head", change_hex] => {
                let change_id = ChangeId::from_hex(change_hex)
                    .map_err(|_| corrupt_snapshot(line_index, "invalid head"))?;
                if !heads.insert(change_id) {
                    return Err(corrupt_snapshot(line_index, "duplicate head"));
                }
            }
            _ => return Err(corrupt_snapshot(line_index, "unknown snapshot field")),
        }
    }
    let generation = generation.ok_or_else(|| corrupt_snapshot(0, "missing generation"))?;
    let format_version =
        format_version.ok_or_else(|| corrupt_snapshot(0, "missing format version"))?;
    let canonical_state_epoch = canonical_state_epoch
        .ok_or_else(|| corrupt_snapshot(0, "missing canonical state epoch"))?;
    let checksum = checksum.ok_or_else(|| corrupt_snapshot(0, "missing checksum"))?;
    let ingest_cursor =
        ingest_cursor.ok_or_else(|| corrupt_snapshot(0, "missing ingest cursor"))?;
    let canonical_bytes = fs::read(snapshot_blob_path(scope_dir, generation)).map_err(io_error)?;
    let record = SnapshotRecord {
        generation,
        actor_max,
        heads,
        snapshot_format_version: format_version,
        canonical_state_epoch,
        snapshot_bytes: canonical_bytes,
        snapshot_blob_hash: checksum,
        ingest_cursor,
    };
    validate_snapshot_record(&record)?;
    Ok(Some(record))
}

fn write_filesystem_snapshot(scope_dir: &Path, snapshot: &SnapshotRecord) -> ProviderResult<()> {
    let snapshot_dir = snapshots_dir(scope_dir);
    let created_snapshot_dir = !snapshot_dir.exists();
    fs::create_dir_all(&snapshot_dir).map_err(io_error)?;
    let blob_path = snapshot_blob_path(scope_dir, snapshot.generation);
    let blob_tmp = write_temp_file_sync(&blob_path, &snapshot.snapshot_bytes)?;
    #[cfg(test)]
    FS_SNAPSHOT_WRITE_EVENTS.with(|events| events.borrow_mut().push("blob_write_sync"));
    if let Err(error) = fs::rename(&blob_tmp, &blob_path) {
        let _ = fs::remove_file(&blob_tmp);
        return Err(io_error(error));
    }
    #[cfg(test)]
    FS_SNAPSHOT_WRITE_EVENTS.with(|events| events.borrow_mut().push("blob_rename"));
    sync_dir(&snapshot_dir)?;
    #[cfg(test)]
    FS_SNAPSHOT_WRITE_EVENTS.with(|events| events.borrow_mut().push("snapshot_dir_sync"));
    if created_snapshot_dir {
        sync_dir(scope_dir)?;
    }

    let mut meta = String::new();
    meta.push_str("generation\t");
    meta.push_str(&snapshot.generation.to_string());
    meta.push('\n');
    meta.push_str("format_version\t");
    meta.push_str(&snapshot.snapshot_format_version.to_string());
    meta.push('\n');
    meta.push_str("canonical_state_epoch\t");
    meta.push_str(&snapshot.canonical_state_epoch.to_string());
    meta.push('\n');
    meta.push_str("checksum\t");
    meta.push_str(&snapshot.snapshot_blob_hash.to_hex());
    meta.push('\n');
    meta.push_str("ingest_cursor\t");
    meta.push_str(&snapshot.ingest_cursor.to_string());
    meta.push('\n');
    for (actor_id, sequence) in &snapshot.actor_max {
        meta.push_str("actor\t");
        meta.push_str(&actor_id.to_hex());
        meta.push('\t');
        meta.push_str(&sequence.to_string());
        meta.push('\n');
    }
    for head in &snapshot.heads {
        meta.push_str("head\t");
        meta.push_str(&head.to_hex());
        meta.push('\n');
    }
    let meta_path = snapshot_meta_path(scope_dir);
    let meta_tmp = write_temp_file_sync(&meta_path, meta.as_bytes())?;
    #[cfg(test)]
    FS_SNAPSHOT_WRITE_EVENTS.with(|events| events.borrow_mut().push("meta_write_sync"));
    if let Err(error) = fs::rename(&meta_tmp, &meta_path) {
        let _ = fs::remove_file(&meta_tmp);
        return Err(io_error(error));
    }
    #[cfg(test)]
    FS_SNAPSHOT_WRITE_EVENTS.with(|events| events.borrow_mut().push("meta_rename"));
    sync_dir(&snapshot_dir)?;
    #[cfg(test)]
    FS_SNAPSHOT_WRITE_EVENTS.with(|events| events.borrow_mut().push("snapshot_dir_sync"));
    Ok(())
}

fn prune_filesystem_snapshots(scope_dir: &Path, min_retained_gen: u64) -> ProviderResult<()> {
    if min_retained_gen <= 1 {
        return Ok(());
    }
    let snapshot_dir = snapshots_dir(scope_dir);
    if !snapshot_dir.exists() {
        return Ok(());
    }
    let mut removed_any = false;
    for entry in fs::read_dir(&snapshot_dir).map_err(io_error)? {
        let entry = entry.map_err(io_error)?;
        let file_name = entry.file_name();
        let Some(name) = file_name.to_str() else {
            continue;
        };
        let Some(stem) = name.strip_suffix(".bin") else {
            continue;
        };
        let Ok(generation) = stem.parse::<u64>() else {
            continue;
        };
        if generation < min_retained_gen {
            match fs::remove_file(entry.path()) {
                Ok(()) => removed_any = true,
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(io_error(error)),
            }
        }
    }
    if removed_any {
        sync_dir(&snapshot_dir)?;
    }
    Ok(())
}

const SCOPE_PREDECESSOR_CHECKSUM_DOMAIN: &[u8] = b"collab-provider/scope-predecessor/v1";
const SCOPE_SEAL_CHECKSUM_DOMAIN: &[u8] = b"collab-provider/scope-seal/v1";

fn compute_scope_meta_checksum(
    domain: &[u8],
    document_id: DocumentId,
    scope_id: ScopeId,
    payload: &[u8],
) -> [u8; 32] {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(domain);
    hasher.update([0u8]);
    hasher.update(document_id.as_bytes());
    hasher.update(scope_id.as_bytes());
    hasher.update(payload);
    hasher.finalize().into()
}

fn write_file_atomically(final_path: &Path, bytes: &[u8], scope_dir: &Path) -> ProviderResult<()> {
    let created_scope_dir = !scope_dir.exists();
    fs::create_dir_all(scope_dir).map_err(io_error)?;
    let tmp = write_temp_file_sync(final_path, bytes)?;
    if let Err(error) = fs::rename(&tmp, final_path) {
        let _ = fs::remove_file(&tmp);
        return Err(io_error(error));
    }
    sync_dir(scope_dir)?;
    if created_scope_dir {
        if let Some(doc_dir) = scope_dir.parent() {
            sync_dir(doc_dir)?;
        }
    }
    Ok(())
}

fn write_filesystem_predecessor(
    scope_dir: &Path,
    record: &ScopePredecessorRecord,
) -> ProviderResult<()> {
    let cbor = encode_predecessor_link(&record.to_predecessor_link())?;
    let checksum = compute_scope_meta_checksum(
        SCOPE_PREDECESSOR_CHECKSUM_DOMAIN,
        record.document_id,
        record.scope_id,
        &cbor,
    );
    let mut bytes = Vec::with_capacity(32 + cbor.len());
    bytes.extend_from_slice(&checksum);
    bytes.extend_from_slice(&cbor);
    write_file_atomically(&predecessor_meta_path(scope_dir), &bytes, scope_dir)
}

fn read_filesystem_predecessor(
    document_id: DocumentId,
    scope_id: ScopeId,
    scope_dir: &Path,
) -> ProviderResult<Option<ScopePredecessorRecord>> {
    let path = predecessor_meta_path(scope_dir);
    if !path.exists() {
        return Ok(None);
    }
    let raw = fs::read(&path).map_err(io_error)?;
    if raw.len() < 32 {
        return Err(ProviderError::CorruptStore(
            "predecessor.meta is shorter than 32-byte checksum".into(),
        ));
    }
    let (stored_checksum, cbor) = raw.split_at(32);
    let expected = compute_scope_meta_checksum(
        SCOPE_PREDECESSOR_CHECKSUM_DOMAIN,
        document_id,
        scope_id,
        cbor,
    );
    if stored_checksum != expected {
        return Err(ProviderError::CorruptStore(
            "predecessor.meta checksum mismatch".into(),
        ));
    }
    let link = decode_predecessor_link(cbor).map_err(|error| {
        ProviderError::CorruptStore(format!("predecessor.meta failed canonical decode: {error}"))
    })?;
    if (document_id, scope_id) == (link.predecessor_document_id, link.predecessor_scope_id) {
        return Err(ProviderError::CorruptStore(
            "predecessor.meta self-links".into(),
        ));
    }
    Ok(Some(ScopePredecessorRecord {
        document_id,
        scope_id,
        predecessor_document_id: link.predecessor_document_id,
        predecessor_scope_id: link.predecessor_scope_id,
        predecessor_state_hash: link.predecessor_state_hash,
        predecessor_heads: link.predecessor_heads,
    }))
}

fn write_filesystem_seal(scope_dir: &Path, record: &ScopeSealRecord) -> ProviderResult<()> {
    let seal_cbor = encode_seal_link(&record.to_document_seal())?;
    let mut payload = Vec::with_capacity(8 + seal_cbor.len());
    payload.extend_from_slice(&record.sealed_ingest_cursor.to_be_bytes());
    payload.extend_from_slice(&seal_cbor);
    let checksum = compute_scope_meta_checksum(
        SCOPE_SEAL_CHECKSUM_DOMAIN,
        record.document_id,
        record.scope_id,
        &payload,
    );
    let mut bytes = Vec::with_capacity(32 + payload.len());
    bytes.extend_from_slice(&checksum);
    bytes.extend_from_slice(&payload);
    write_file_atomically(&seal_meta_path(scope_dir), &bytes, scope_dir)
}

fn read_filesystem_seal(
    document_id: DocumentId,
    scope_id: ScopeId,
    scope_dir: &Path,
) -> ProviderResult<Option<ScopeSealRecord>> {
    let path = seal_meta_path(scope_dir);
    if !path.exists() {
        return Ok(None);
    }
    let raw = fs::read(&path).map_err(io_error)?;
    if raw.len() < 40 {
        return Err(ProviderError::CorruptStore(
            "seal.meta is shorter than checksum + cursor header".into(),
        ));
    }
    let (stored_checksum, payload) = raw.split_at(32);
    let expected =
        compute_scope_meta_checksum(SCOPE_SEAL_CHECKSUM_DOMAIN, document_id, scope_id, payload);
    if stored_checksum != expected {
        return Err(ProviderError::CorruptStore(
            "seal.meta checksum mismatch".into(),
        ));
    }
    let cursor_bytes: [u8; 8] = payload[..8].try_into().expect("checked >= 40 bytes");
    let sealed_ingest_cursor = u64::from_be_bytes(cursor_bytes);
    let seal = decode_seal_link(&payload[8..]).map_err(|error| {
        ProviderError::CorruptStore(format!("seal.meta failed canonical decode: {error}"))
    })?;
    if (document_id, scope_id) == (seal.successor_document_id, seal.successor_scope_id) {
        return Err(ProviderError::CorruptStore("seal.meta self-links".into()));
    }
    Ok(Some(ScopeSealRecord {
        document_id,
        scope_id,
        sealed_state_hash: seal.sealed_state_hash,
        sealed_heads: seal.sealed_heads,
        sealed_ingest_cursor,
        successor_document_id: seal.successor_document_id,
        successor_scope_id: seal.successor_scope_id,
    }))
}

fn scope_dir_has_durable_state(scope_dir: &Path) -> bool {
    scope_log_path(scope_dir).exists()
        || snapshot_meta_path(scope_dir).exists()
        || predecessor_meta_path(scope_dir).exists()
        || seal_meta_path(scope_dir).exists()
}

fn changes_dir(scope_dir: &Path) -> PathBuf {
    scope_dir.join("changes")
}

fn snapshots_dir(scope_dir: &Path) -> PathBuf {
    scope_dir.join("snapshots")
}

fn scope_log_path(scope_dir: &Path) -> PathBuf {
    scope_dir.join("accepted.log")
}

fn predecessor_meta_path(scope_dir: &Path) -> PathBuf {
    scope_dir.join("predecessor.meta")
}

fn seal_meta_path(scope_dir: &Path) -> PathBuf {
    scope_dir.join("seal.meta")
}

fn change_file_path(scope_dir: &Path, change_id: ChangeId) -> PathBuf {
    changes_dir(scope_dir).join(format!("{}.bin", change_id.to_hex()))
}

fn snapshot_blob_path(scope_dir: &Path, generation: u64) -> PathBuf {
    snapshots_dir(scope_dir).join(format!("{generation}.bin"))
}

fn snapshot_meta_path(scope_dir: &Path) -> PathBuf {
    snapshots_dir(scope_dir).join("latest.meta")
}

static NEXT_TEMP_FILE_ID: AtomicU64 = AtomicU64::new(0);

fn temp_path(final_path: &Path) -> PathBuf {
    let file_name = final_path
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or("tmp");
    let seq = NEXT_TEMP_FILE_ID.fetch_add(1, Ordering::Relaxed);
    final_path.with_file_name(format!(".{file_name}.{}.{seq}.tmp", std::process::id()))
}

fn write_temp_file_sync(final_path: &Path, bytes: &[u8]) -> ProviderResult<PathBuf> {
    const MAX_ATTEMPTS: usize = 64;
    let mut last_err = None;
    for _ in 0..MAX_ATTEMPTS {
        let path = temp_path(final_path);
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(mut file) => {
                if let Err(error) = file.write_all(bytes).and_then(|()| file.sync_all()) {
                    drop(file);
                    let _ = fs::remove_file(&path);
                    return Err(io_error(error));
                }
                return Ok(path);
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                last_err = Some(error);
                continue;
            }
            Err(error) => return Err(io_error(error)),
        }
    }
    Err(io_error(last_err.unwrap_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            "exhausted unique temporary file attempts",
        )
    })))
}

fn sync_dir(path: &Path) -> ProviderResult<()> {
    fs::File::open(path)
        .and_then(|file| file.sync_all())
        .map_err(io_error)
}

fn io_error(error: std::io::Error) -> ProviderError {
    ProviderError::Io(error.to_string())
}

#[cfg(feature = "postgres")]
fn db_error(error: postgres::Error) -> ProviderError {
    ProviderError::Database(error.to_string())
}

fn corrupt_log(line_index: usize, message: &str) -> ProviderError {
    ProviderError::CorruptStore(format!("accepted log line {}: {message}", line_index + 1))
}

fn corrupt_snapshot(line_index: usize, message: &str) -> ProviderError {
    ProviderError::CorruptStore(format!(
        "snapshot metadata line {}: {message}",
        line_index + 1
    ))
}

/// Per-record admission shared by the byte and validated-record batch paths:
/// document/scope binding, in-batch dedup with ChangeIdCollision detection,
/// and in-batch ActorClockConflict detection, in exactly this precedence.
fn admit_unique_record(
    document_id: DocumentId,
    scope_id: ScopeId,
    record: &ChangeRecord,
    decoded: &mut BTreeMap<ChangeId, StoredChange>,
    actor_clock: &mut BTreeMap<(ActorId, u64), ChangeId>,
) -> ProviderResult<()> {
    let body = record.body();
    if body.document_id() != document_id || body.scope_id() != scope_id {
        return Err(ProviderError::DocumentScopeMismatch);
    }
    if let Some(existing) = decoded.get(&record.id()) {
        if &*existing.canonical_bytes != record.canonical_bytes() {
            return Err(ProviderError::ChangeIdCollision(record.id()));
        }
        return Ok(());
    }
    if let Some(known) = actor_clock
        .insert((body.actor_id(), body.actor_sequence()), record.id())
        .filter(|known| *known != record.id())
    {
        return Err(ProviderError::ActorClockConflict {
            known,
            attempted: record.id(),
        });
    }
    decoded.insert(
        record.id(),
        StoredChange {
            document_id,
            scope_id,
            change_id: record.id(),
            actor_id: body.actor_id(),
            actor_sequence: body.actor_sequence(),
            canonical_bytes: Arc::from(record.canonical_bytes()),
            ingest_cursor: 0,
        },
    );
    Ok(())
}

fn decode_unique_batch(
    document_id: DocumentId,
    scope_id: ScopeId,
    changes: &[Vec<u8>],
) -> ProviderResult<BTreeMap<ChangeId, StoredChange>> {
    let mut decoded: BTreeMap<ChangeId, StoredChange> = BTreeMap::new();
    let mut actor_clock = BTreeMap::new();
    // Decode and admit per item so a decode failure on a later item cannot
    // mask an admission failure on an earlier one (and vice versa), exactly
    // as the historical single-loop shape behaved.
    for bytes in changes {
        let record = ChangeRecord::decode(bytes)?;
        admit_unique_record(
            document_id,
            scope_id,
            &record,
            &mut decoded,
            &mut actor_clock,
        )?;
    }
    Ok(decoded)
}

fn unique_stored_batch(
    document_id: DocumentId,
    scope_id: ScopeId,
    changes: &[Arc<ChangeRecord>],
) -> ProviderResult<BTreeMap<ChangeId, StoredChange>> {
    let mut decoded: BTreeMap<ChangeId, StoredChange> = BTreeMap::new();
    let mut actor_clock = BTreeMap::new();
    for record in changes {
        admit_unique_record(
            document_id,
            scope_id,
            record,
            &mut decoded,
            &mut actor_clock,
        )?;
    }
    Ok(decoded)
}

#[cfg(test)]
thread_local! {
    static FS_CHANGE_FILE_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static FS_SNAPSHOT_WRITE_EVENTS: std::cell::RefCell<Vec<&'static str>> =
        const { std::cell::RefCell::new(Vec::new()) };
}

#[cfg(test)]
mod tests {
    use super::*;
    use collab_history::{ChangeBody, ChangeBodyInit};
    use collab_snapshot::{snapshot_blob_hash_for_bytes, Snapshot, SNAPSHOT_FORMAT_VERSION};
    use collab_types::{
        ChangeMetadata, MetadataValue, Operation, TransactionId, DEFAULT_SCOPE_BYTES,
    };
    use std::time::{SystemTime, UNIX_EPOCH};

    fn actor(byte: u8) -> ActorId {
        ActorId::from_bytes([byte; 16])
    }

    fn document(byte: u8) -> DocumentId {
        DocumentId::from_bytes([byte; 16])
    }

    fn scope(byte: u8) -> ScopeId {
        ScopeId::from_bytes([byte; 16])
    }

    #[cfg(feature = "postgres")]
    fn unique_document(byte: u8) -> DocumentId {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos() as u64;
        let mut bytes = [byte; 16];
        bytes[8..].copy_from_slice(&nanos.to_be_bytes());
        DocumentId::from_bytes(bytes)
    }

    fn change_bytes(
        document_id: DocumentId,
        scope_id: ScopeId,
        actor_id: ActorId,
        actor_sequence: u64,
        dependencies: Vec<ChangeId>,
        label: &str,
    ) -> Vec<u8> {
        ChangeBody::new(ChangeBodyInit {
            document_id,
            scope_id,
            actor_id,
            actor_sequence,
            dependencies,
            transaction_id: TransactionId::from_bytes([actor_sequence as u8; 16]),
            metadata: ChangeMetadata {
                intent_label: Some(label.into()),
                principal_id: Some(MetadataValue::Text("test".into())),
                ..ChangeMetadata::default()
            },
            operations: vec![Operation::MergeBarrier],
        })
        .unwrap()
        .canonical_bytes()
        .unwrap()
    }

    fn change_id(bytes: &[u8]) -> ChangeId {
        ChangeRecord::decode(bytes).unwrap().id()
    }

    #[test]
    fn append_validated_batch_matches_append_batch() {
        let document_id = document(60);
        let scope_id = scope(61);
        let first = change_bytes(document_id, scope_id, actor(62), 1, Vec::new(), "first");
        let second = change_bytes(
            document_id,
            scope_id,
            actor(62),
            2,
            vec![change_id(&first)],
            "second",
        );
        let batch = vec![first.clone(), second.clone()];
        let records = batch
            .iter()
            .map(|bytes| Arc::new(ChangeRecord::decode(bytes).unwrap()))
            .collect::<Vec<_>>();

        let byte_provider = MemoryProvider::default();
        let record_provider = MemoryProvider::default();
        let byte_receipt = byte_provider
            .append_batch(document_id, scope_id, &batch)
            .unwrap();
        let record_receipt = record_provider
            .append_validated_batch(document_id, scope_id, &records)
            .unwrap();
        assert_eq!(byte_receipt, record_receipt);

        // Idempotent re-append classifies as existing identically.
        let byte_again = byte_provider
            .append_batch(document_id, scope_id, &batch)
            .unwrap();
        let record_again = record_provider
            .append_validated_batch(document_id, scope_id, &records)
            .unwrap();
        assert_eq!(byte_again, record_again);
        assert_eq!(record_again.existing_ids.len(), 2);

        // Stored pages are identical byte for byte.
        assert_eq!(
            byte_provider
                .load_after_cursor(document_id, scope_id, None, 16)
                .unwrap(),
            record_provider
                .load_after_cursor(document_id, scope_id, None, 16)
                .unwrap(),
        );

        // In-batch actor-clock conflict classification is identical.
        let conflicting = change_bytes(document_id, scope_id, actor(62), 2, Vec::new(), "fork");
        let conflict_batch = vec![second.clone(), conflicting.clone()];
        let conflict_records = conflict_batch
            .iter()
            .map(|bytes| Arc::new(ChangeRecord::decode(bytes).unwrap()))
            .collect::<Vec<_>>();
        assert_eq!(
            byte_provider
                .append_batch(document_id, scope_id, &conflict_batch)
                .unwrap_err(),
            record_provider
                .append_validated_batch(document_id, scope_id, &conflict_records)
                .unwrap_err(),
        );

        // Document/scope binding is identical.
        let foreign = change_bytes(document(63), scope_id, actor(64), 1, Vec::new(), "foreign");
        let foreign_records = vec![Arc::new(ChangeRecord::decode(&foreign).unwrap())];
        assert_eq!(
            byte_provider
                .append_batch(document_id, scope_id, std::slice::from_ref(&foreign))
                .unwrap_err(),
            record_provider
                .append_validated_batch(document_id, scope_id, &foreign_records)
                .unwrap_err(),
        );
    }

    #[test]
    fn filesystem_snapshot_ingest_cursor_round_trips_and_defaults_to_zero() {
        let root = std::env::temp_dir().join(format!(
            "arcanine-provider-cursor-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let provider = FileSystemProvider::open(&root).unwrap();
        let document_id = document(120);
        let scope_id = scope(121);
        let mut record = snapshot_record(1, vec![1]);
        record.ingest_cursor = 42;
        assert!(provider
            .compare_and_swap_snapshot(document_id, scope_id, 0, record)
            .unwrap());
        let read_back = provider
            .read_latest_snapshot(document_id, scope_id)
            .unwrap()
            .unwrap();
        assert_eq!(read_back.ingest_cursor, 42);

        // Metadata without the ingest_cursor line is corrupt: every snapshot
        // record names the log position it covers.
        let scope_dir = provider.scope_dir(document_id, scope_id);
        let meta_path = snapshot_meta_path(&scope_dir);
        let meta = fs::read_to_string(&meta_path).unwrap();
        let stripped = meta
            .lines()
            .filter(|line| !line.starts_with("ingest_cursor\t"))
            .collect::<Vec<_>>()
            .join("\n");
        fs::write(&meta_path, stripped).unwrap();
        drop(provider);
        let reopened = FileSystemProvider::open(&root).unwrap();
        assert!(matches!(
            reopened.read_latest_snapshot(document_id, scope_id),
            Err(ProviderError::CorruptStore(_))
        ));
        drop(reopened);
        let _ = fs::remove_dir_all(&root);
    }

    fn snapshot_record(generation: u64, _label: Vec<u8>) -> SnapshotRecord {
        let texts = BTreeMap::new();
        let comments = BTreeMap::new();
        let snapshot = Snapshot::from_parts(
            DocumentId::default(),
            ScopeId::default(),
            &collab_history::ChangeGraph::default(),
            collab_snapshot::SnapshotMaterializedRefs {
                texts: &texts,
                comments: &comments,
            },
            collab_snapshot::kernel::ComponentKernelMetadata::default(),
        );
        let bytes = snapshot.snapshot_blob_bytes().unwrap();
        SnapshotRecord {
            generation,
            actor_max: BTreeMap::new(),
            heads: BTreeSet::new(),
            snapshot_format_version: SNAPSHOT_FORMAT_VERSION,
            canonical_state_epoch: collab_snapshot::CANONICAL_STATE_EPOCH,
            snapshot_blob_hash: snapshot_blob_hash_for_bytes(&bytes).unwrap(),
            snapshot_bytes: bytes,
            ingest_cursor: 0,
        }
    }

    fn temp_provider_dir(label: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!(
            "arcanine-provider-{label}-{}-{nanos}",
            std::process::id()
        ))
    }

    #[cfg(feature = "postgres")]
    fn postgres_provider_from_env() -> Option<PostgresProvider> {
        let database_url = std::env::var("ARCANINE_TEST_DATABASE_URL").ok()?;
        let provider = PostgresProvider::connect(&database_url).unwrap();
        provider.install_schema().unwrap();
        Some(provider)
    }

    #[cfg(feature = "postgres")]
    #[test]
    fn postgres_schema_declares_provider_contract_constraints() {
        let schema = PostgresProvider::schema_sql();
        assert!(schema.contains("PRIMARY KEY (document_id, scope_id, change_id)"));
        assert!(schema.contains("UNIQUE (document_id, scope_id, actor_id, actor_sequence)"));
        assert!(schema.contains("UNIQUE (document_id, scope_id, ingest_cursor)"));
        assert!(schema.contains("arca_latest_snapshots"));
        assert!(schema.contains("octet_length(checksum) = 32"));
    }

    #[test]
    fn append_and_load_change_paths() {
        let provider = MemoryProvider::default();
        let document_id = document(1);
        let scope_id = scope(2);
        let actor_id = actor(3);
        let first = change_bytes(document_id, scope_id, actor_id, 1, Vec::new(), "first");
        let first_id = change_id(&first);

        let receipt = provider
            .append_batch(document_id, scope_id, std::slice::from_ref(&first))
            .unwrap();
        assert_eq!(receipt.inserted_ids, vec![first_id]);
        assert!(receipt.existing_ids.is_empty());

        let by_id = provider
            .load_by_ids(document_id, scope_id, &[first_id])
            .unwrap();
        assert_eq!(by_id.len(), 1);
        assert_eq!(by_id[0].canonical_bytes[..], first[..]);

        let by_actor = provider
            .load_actor_range(document_id, scope_id, actor_id, 1, 1)
            .unwrap();
        assert_eq!(by_actor.records.len(), 1);
        assert_eq!(by_actor.records[0].change_id, first_id);

        let by_cursor = provider
            .load_after_cursor(document_id, scope_id, None, 10)
            .unwrap();
        assert_eq!(by_cursor.records.len(), 1);
        assert_eq!(by_cursor.records[0].change_id, first_id);
        assert_eq!(provider.list_scopes(document_id).unwrap(), vec![scope_id]);
    }

    #[test]
    fn duplicate_append_is_idempotent() {
        let provider = MemoryProvider::default();
        let document_id = document(4);
        let scope_id = scope(5);
        let first = change_bytes(document_id, scope_id, actor(6), 1, Vec::new(), "first");
        let first_id = change_id(&first);

        provider
            .append_batch(document_id, scope_id, std::slice::from_ref(&first))
            .unwrap();
        let duplicate = provider
            .append_batch(document_id, scope_id, &[first.clone(), first])
            .unwrap();

        assert!(duplicate.inserted_ids.is_empty());
        assert_eq!(duplicate.existing_ids, vec![first_id]);
        assert_eq!(
            provider
                .load_after_cursor(document_id, scope_id, None, 10)
                .unwrap()
                .records
                .len(),
            1
        );
    }

    #[test]
    fn memory_scopes_get_independent_dense_cursors_under_concurrent_appends() {
        // Per-scope sharding gives every scope its own cursor sequence. Under
        // the previous global counter the sequences interleaved, so a scope's
        // cursors were sparse and its receipt reported a neighbouring scope's
        // high-water mark. SPEC-009 scopes every cursor read by
        // (document_id, scope_id), so dense per-scope numbering is the
        // contract-faithful shape. This also exercises the sharded locks:
        // four scopes append concurrently through one shared provider.
        let document_id = document(70);
        let provider = MemoryProvider::default();
        let mut handles = Vec::new();
        for index in 0..4u8 {
            let provider = provider.clone();
            handles.push(std::thread::spawn(move || {
                let scope_id = scope(80 + index);
                let actor_id = actor(90 + index);
                let mut previous: Vec<ChangeId> = Vec::new();
                for sequence in 1..=5u64 {
                    let bytes = change_bytes(
                        document_id,
                        scope_id,
                        actor_id,
                        sequence,
                        previous.clone(),
                        "concurrent",
                    );
                    previous = vec![change_id(&bytes)];
                    let receipt = provider
                        .append_batch(document_id, scope_id, std::slice::from_ref(&bytes))
                        .unwrap();
                    assert_eq!(receipt.inserted_ids.len(), 1);
                    assert_eq!(receipt.next_cursor, sequence);
                }
                scope_id
            }));
        }
        let scopes = handles
            .into_iter()
            .map(|handle| handle.join().unwrap())
            .collect::<Vec<_>>();

        for scope_id in scopes {
            let page = provider
                .load_after_cursor(document_id, scope_id, None, 16)
                .unwrap();
            assert_eq!(page.records.len(), 5);
            for (index, record) in page.records.iter().enumerate() {
                assert_eq!(record.ingest_cursor, index as u64 + 1);
            }
            assert_eq!(page.next_cursor, Some(5));
        }
        assert_eq!(provider.list_scopes(document_id).unwrap().len(), 4);
    }

    #[test]
    fn memory_read_paths_do_not_materialize_unknown_scopes() {
        // `list_scopes` reports exactly the keys the map holds, so reads and
        // unwinnable snapshot CAS attempts must never create an entry.
        let document_id = document(71);
        let scope_id = scope(72);
        let provider = MemoryProvider::default();
        assert!(provider
            .load_after_cursor(document_id, scope_id, None, 8)
            .unwrap()
            .records
            .is_empty());
        assert!(provider
            .load_by_ids(document_id, scope_id, &[ChangeId::from_bytes([9u8; 32])])
            .unwrap()
            .is_empty());
        assert!(provider
            .load_actor_range(document_id, scope_id, actor(73), 1, 4)
            .unwrap()
            .records
            .is_empty());
        assert!(provider
            .read_latest_snapshot(document_id, scope_id)
            .unwrap()
            .is_none());
        assert!(!provider
            .compare_and_swap_snapshot(document_id, scope_id, 7, snapshot_record(8, Vec::new()))
            .unwrap());
        assert!(provider.list_scopes(document_id).unwrap().is_empty());
    }

    #[test]
    fn actor_clock_conflict_rejects_batch_atomically() {
        let provider = MemoryProvider::default();
        let document_id = document(7);
        let scope_id = scope(8);
        let actor_id = actor(9);
        let first = change_bytes(document_id, scope_id, actor_id, 1, Vec::new(), "first");
        let first_id = change_id(&first);
        let second = change_bytes(document_id, scope_id, actor_id, 2, vec![first_id], "second");
        let second_id = change_id(&second);
        let fork = change_bytes(document_id, scope_id, actor_id, 1, Vec::new(), "fork");
        let fork_id = change_id(&fork);

        provider
            .append_batch(document_id, scope_id, &[first])
            .unwrap();
        let error = provider
            .append_batch(document_id, scope_id, &[second, fork])
            .unwrap_err();

        assert_eq!(
            error,
            ProviderError::ActorClockConflict {
                known: first_id,
                attempted: fork_id,
            }
        );
        assert!(provider
            .load_by_ids(document_id, scope_id, &[second_id])
            .unwrap()
            .is_empty());
    }

    #[test]
    fn document_scope_mismatch_rejects_without_append() {
        let provider = MemoryProvider::default();
        let document_id = document(10);
        let scope_id = scope(11);
        let wrong_scope = ScopeId::from_bytes(DEFAULT_SCOPE_BYTES);
        let first = change_bytes(document_id, wrong_scope, actor(12), 1, Vec::new(), "first");

        assert_eq!(
            provider
                .append_batch(document_id, scope_id, &[first])
                .unwrap_err(),
            ProviderError::DocumentScopeMismatch
        );
        assert!(provider
            .load_after_cursor(document_id, scope_id, None, 10)
            .unwrap()
            .records
            .is_empty());
    }

    #[test]
    fn snapshot_compare_and_swap_checks_generation_and_checksum() {
        let provider = MemoryProvider::default();
        let document_id = document(13);
        let scope_id = scope(14);
        let first = snapshot_record(1, b"snapshot-one".to_vec());

        assert!(provider
            .compare_and_swap_snapshot(document_id, scope_id, 0, first.clone())
            .unwrap());
        assert_eq!(
            provider
                .read_latest_snapshot(document_id, scope_id)
                .unwrap()
                .unwrap(),
            first
        );

        let stale = snapshot_record(1, b"stale".to_vec());
        assert!(!provider
            .compare_and_swap_snapshot(document_id, scope_id, 0, stale)
            .unwrap());

        let bad_generation = snapshot_record(4, b"bad-generation".to_vec());
        assert!(matches!(
            provider.compare_and_swap_snapshot(document_id, scope_id, 1, bad_generation),
            Err(ProviderError::SnapshotGenerationMismatch { .. })
        ));

        let mut bad_checksum = snapshot_record(2, b"bad-checksum".to_vec());
        bad_checksum.snapshot_blob_hash = SnapshotBlobHash::from_bytes([0; 32]);
        assert_eq!(
            provider
                .compare_and_swap_snapshot(document_id, scope_id, 1, bad_checksum)
                .unwrap_err(),
            ProviderError::SnapshotChecksumMismatch
        );
    }

    #[test]
    fn snapshot_blob_hash_matches_collab_snapshot_for_current_format_version() {
        let record = snapshot_record(1, Vec::new());
        assert_eq!(
            compute_snapshot_blob_hash(SNAPSHOT_FORMAT_VERSION, &record.snapshot_bytes),
            snapshot_blob_hash_for_bytes(&record.snapshot_bytes).unwrap()
        );
        assert_eq!(
            compute_snapshot_blob_hash(SNAPSHOT_FORMAT_VERSION, b"arbitrary-bytes"),
            snapshot_blob_hash_for_bytes(b"arbitrary-bytes").unwrap()
        );
        assert_ne!(
            compute_snapshot_blob_hash(4, b"arbitrary-bytes"),
            compute_snapshot_blob_hash(5, b"arbitrary-bytes")
        );
    }

    #[test]
    fn opaque_non_cbor_snapshot_payloads_round_trip_and_track_latest_generation() {
        let document_id = document(15);
        let scope_id = scope(16);
        let opaque_bytes = b"opaque-non-cbor-payload-\xff\x00\xfe".to_vec();
        let opaque = SnapshotRecord {
            generation: 1,
            actor_max: BTreeMap::from([(actor(17), 3)]),
            heads: BTreeSet::from([ChangeId::from_bytes([0xab; 32])]),
            snapshot_format_version: 99,
            canonical_state_epoch: 77,
            snapshot_blob_hash: compute_snapshot_blob_hash(99, &opaque_bytes),
            snapshot_bytes: opaque_bytes,
            ingest_cursor: 17,
        };

        let memory = MemoryProvider::default();
        assert_eq!(
            memory
                .latest_snapshot_generation(document_id, scope_id)
                .unwrap(),
            None
        );
        assert!(memory
            .compare_and_swap_snapshot(document_id, scope_id, 0, opaque.clone())
            .unwrap());
        assert_eq!(
            memory
                .latest_snapshot_generation(document_id, scope_id)
                .unwrap(),
            Some(1)
        );
        assert_eq!(
            memory
                .read_latest_snapshot(document_id, scope_id)
                .unwrap()
                .unwrap(),
            opaque
        );

        let root = temp_provider_dir("opaque-snapshot");
        let filesystem = FileSystemProvider::open(&root).unwrap();
        assert_eq!(
            filesystem
                .latest_snapshot_generation(document_id, scope_id)
                .unwrap(),
            None
        );
        assert!(filesystem
            .compare_and_swap_snapshot(document_id, scope_id, 0, opaque.clone())
            .unwrap());
        assert_eq!(
            filesystem
                .latest_snapshot_generation(document_id, scope_id)
                .unwrap(),
            Some(1)
        );
        assert_eq!(
            filesystem
                .read_latest_snapshot(document_id, scope_id)
                .unwrap()
                .unwrap(),
            opaque
        );

        // Corrupting 1.bin makes read_latest_snapshot fail with SnapshotChecksumMismatch,
        // while latest_snapshot_generation still reads latest.meta and allows CAS at gen 2 to heal.
        let scope_dir = filesystem.scope_dir(document_id, scope_id);
        fs::write(snapshot_blob_path(&scope_dir, 1), b"corrupted-blob").unwrap();
        assert_eq!(
            filesystem
                .read_latest_snapshot(document_id, scope_id)
                .unwrap_err(),
            ProviderError::SnapshotChecksumMismatch
        );
        assert_eq!(
            filesystem
                .latest_snapshot_generation(document_id, scope_id)
                .unwrap(),
            Some(1)
        );
        let mut healed = opaque.clone();
        healed.generation = 2;
        assert!(filesystem
            .compare_and_swap_snapshot(document_id, scope_id, 1, healed.clone())
            .unwrap());
        assert_eq!(
            filesystem
                .read_latest_snapshot(document_id, scope_id)
                .unwrap()
                .unwrap(),
            healed
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn snapshot_checksum_corruption_is_rejected_on_cas_and_read() {
        let document_id = DocumentId::default();
        let scope_id = ScopeId::default();
        let fs_root = temp_provider_dir("checksum-cas-reject");
        let providers: Vec<Box<dyn DurableDocumentStore>> = vec![
            Box::new(MemoryProvider::default()),
            Box::new(FileSystemProvider::open(&fs_root).unwrap()),
        ];
        for provider in providers {
            let base = SnapshotRecord {
                generation: 1,
                actor_max: BTreeMap::new(),
                heads: BTreeSet::new(),
                snapshot_format_version: 99,
                canonical_state_epoch: 77,
                snapshot_blob_hash: compute_snapshot_blob_hash(99, b"opaque-payload"),
                snapshot_bytes: b"opaque-payload".to_vec(),
                ingest_cursor: 0,
            };

            let mut bad_bytes = base.clone();
            bad_bytes.snapshot_bytes.push(0x01);
            assert_eq!(
                provider
                    .compare_and_swap_snapshot(document_id, scope_id, 0, bad_bytes)
                    .unwrap_err(),
                ProviderError::SnapshotChecksumMismatch
            );

            let mut bad_hash = base.clone();
            bad_hash.snapshot_blob_hash = SnapshotBlobHash::from_bytes([0x55; 32]);
            assert_eq!(
                provider
                    .compare_and_swap_snapshot(document_id, scope_id, 0, bad_hash)
                    .unwrap_err(),
                ProviderError::SnapshotChecksumMismatch
            );

            let mut bad_version = base;
            bad_version.snapshot_format_version = 100;
            assert_eq!(
                provider
                    .compare_and_swap_snapshot(document_id, scope_id, 0, bad_version)
                    .unwrap_err(),
                ProviderError::SnapshotChecksumMismatch
            );

            assert!(provider
                .read_latest_snapshot(document_id, scope_id)
                .unwrap()
                .is_none());
        }
        let _ = fs::remove_dir_all(fs_root);

        // Memory corruption on read: bytes, hash, and format_version.
        for corrupt_kind in 0..3 {
            let memory = MemoryProvider::default();
            let valid = SnapshotRecord {
                generation: 1,
                actor_max: BTreeMap::new(),
                heads: BTreeSet::new(),
                snapshot_format_version: 99,
                canonical_state_epoch: 77,
                snapshot_blob_hash: compute_snapshot_blob_hash(99, b"opaque-payload"),
                snapshot_bytes: b"opaque-payload".to_vec(),
                ingest_cursor: 0,
            };
            assert!(memory
                .compare_and_swap_snapshot(document_id, scope_id, 0, valid)
                .unwrap());
            {
                let lock = memory
                    .existing_scope_state(document_id, scope_id)
                    .unwrap()
                    .unwrap();
                let mut state = lock.lock().unwrap();
                let snap = state.snapshot.as_mut().unwrap();
                match corrupt_kind {
                    0 => snap.snapshot_bytes[0] ^= 0xff,
                    1 => snap.snapshot_blob_hash = SnapshotBlobHash::from_bytes([0x11; 32]),
                    _ => snap.snapshot_format_version = 100,
                }
            }
            assert_eq!(
                memory
                    .read_latest_snapshot(document_id, scope_id)
                    .unwrap_err(),
                ProviderError::SnapshotChecksumMismatch
            );
        }

        // Filesystem corruption on read: format_version in latest.meta or checksum in latest.meta.
        let root = temp_provider_dir("checksum-mismatch-read");
        let filesystem = FileSystemProvider::open(&root).unwrap();
        let valid = SnapshotRecord {
            generation: 1,
            actor_max: BTreeMap::new(),
            heads: BTreeSet::new(),
            snapshot_format_version: 99,
            canonical_state_epoch: 77,
            snapshot_blob_hash: compute_snapshot_blob_hash(99, b"opaque-payload"),
            snapshot_bytes: b"opaque-payload".to_vec(),
            ingest_cursor: 0,
        };
        assert!(filesystem
            .compare_and_swap_snapshot(document_id, scope_id, 0, valid)
            .unwrap());
        let metadata_path = snapshot_meta_path(&filesystem.scope_dir(document_id, scope_id));
        let metadata = fs::read_to_string(&metadata_path).unwrap();
        fs::write(
            &metadata_path,
            metadata.replace("format_version\t99", "format_version\t100"),
        )
        .unwrap();
        assert_eq!(
            filesystem
                .read_latest_snapshot(document_id, scope_id)
                .unwrap_err(),
            ProviderError::SnapshotChecksumMismatch
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn filesystem_rejects_snapshot_metadata_missing_required_fields() {
        let document_id = DocumentId::default();
        let scope_id = ScopeId::default();
        for missing in ["format_version", "canonical_state_epoch", "checksum"] {
            let root = temp_provider_dir(&format!("missing-{missing}"));
            let provider = FileSystemProvider::open(&root).unwrap();
            assert!(provider
                .compare_and_swap_snapshot(document_id, scope_id, 0, snapshot_record(1, Vec::new()))
                .unwrap());
            let meta_path = snapshot_meta_path(&provider.scope_dir(document_id, scope_id));
            let meta = fs::read_to_string(&meta_path).unwrap();
            let prefix = format!("{missing}\t");
            let stripped = meta
                .lines()
                .filter(|line| !line.starts_with(&prefix))
                .collect::<Vec<_>>()
                .join("\n");
            fs::write(&meta_path, stripped).unwrap();
            drop(provider);
            assert!(
                matches!(
                    FileSystemProvider::open(&root)
                        .unwrap()
                        .read_latest_snapshot(document_id, scope_id),
                    Err(ProviderError::CorruptStore(_))
                ),
                "{missing}"
            );
            let _ = fs::remove_dir_all(root);
        }
    }

    #[test]
    fn filesystem_provider_survives_reopen_and_paginates_cursor_reads() {
        let root = temp_provider_dir("reopen");
        let document_id = document(30);
        let scope_id = scope(31);
        let actor_id = actor(32);
        let first = change_bytes(document_id, scope_id, actor_id, 1, Vec::new(), "first");
        let first_id = change_id(&first);
        let second = change_bytes(document_id, scope_id, actor_id, 2, vec![first_id], "second");
        let second_id = change_id(&second);

        {
            let provider = FileSystemProvider::open(&root).unwrap();
            let receipt = provider
                .append_batch(document_id, scope_id, &[first.clone(), second.clone()])
                .unwrap();
            assert_eq!(
                receipt
                    .inserted_ids
                    .iter()
                    .copied()
                    .collect::<BTreeSet<_>>(),
                [first_id, second_id].into_iter().collect()
            );
        }

        let reopened = FileSystemProvider::open(&root).unwrap();
        let first_page = reopened
            .load_after_cursor(document_id, scope_id, None, 1)
            .unwrap();
        assert_eq!(first_page.records.len(), 1);
        let second_page = reopened
            .load_after_cursor(document_id, scope_id, first_page.next_cursor, 10)
            .unwrap();
        assert_eq!(second_page.records.len(), 1);
        assert_ne!(
            first_page.records[0].change_id,
            second_page.records[0].change_id
        );
        assert_eq!(
            first_page
                .records
                .iter()
                .chain(second_page.records.iter())
                .map(|record| record.change_id)
                .collect::<BTreeSet<_>>(),
            [first_id, second_id].into_iter().collect()
        );
        assert_eq!(
            reopened
                .load_actor_range(document_id, scope_id, actor_id, 1, 2)
                .unwrap()
                .records
                .iter()
                .map(|record| record.change_id)
                .collect::<Vec<_>>(),
            vec![first_id, second_id]
        );
        assert_eq!(reopened.list_scopes(document_id).unwrap(), vec![scope_id]);

        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn filesystem_duplicate_and_actor_conflict_match_provider_contract() {
        let root = temp_provider_dir("conflict");
        let provider = FileSystemProvider::open(&root).unwrap();
        let document_id = document(33);
        let scope_id = scope(34);
        let actor_id = actor(35);
        let first = change_bytes(document_id, scope_id, actor_id, 1, Vec::new(), "first");
        let first_id = change_id(&first);
        let fork = change_bytes(document_id, scope_id, actor_id, 1, Vec::new(), "fork");
        let fork_id = change_id(&fork);

        provider
            .append_batch(document_id, scope_id, std::slice::from_ref(&first))
            .unwrap();
        let duplicate = provider
            .append_batch(document_id, scope_id, std::slice::from_ref(&first))
            .unwrap();
        assert!(duplicate.inserted_ids.is_empty());
        assert_eq!(duplicate.existing_ids, vec![first_id]);

        assert_eq!(
            provider
                .append_batch(document_id, scope_id, std::slice::from_ref(&fork))
                .unwrap_err(),
            ProviderError::ActorClockConflict {
                known: first_id,
                attempted: fork_id,
            }
        );
        assert!(provider
            .load_by_ids(document_id, scope_id, &[fork_id])
            .unwrap()
            .is_empty());

        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn filesystem_snapshot_cas_survives_reopen() {
        let root = temp_provider_dir("snapshot");
        let document_id = document(36);
        let scope_id = scope(37);
        let snapshot = snapshot_record(1, b"filesystem-snapshot".to_vec());

        {
            let provider = FileSystemProvider::open(&root).unwrap();
            assert!(provider
                .compare_and_swap_snapshot(document_id, scope_id, 0, snapshot.clone())
                .unwrap());
        }

        let reopened = FileSystemProvider::open(&root).unwrap();
        assert_eq!(
            reopened
                .read_latest_snapshot(document_id, scope_id)
                .unwrap()
                .unwrap(),
            snapshot
        );
        let stale = snapshot_record(1, b"stale".to_vec());
        assert!(!reopened
            .compare_and_swap_snapshot(document_id, scope_id, 0, stale)
            .unwrap());

        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn filesystem_recovers_from_torn_trailing_log_line() {
        use std::io::Write;
        let root = temp_provider_dir("torn-line");
        let document_id = document(40);
        let scope_id = scope(41);
        let actor_id = actor(42);
        let first = change_bytes(document_id, scope_id, actor_id, 1, Vec::new(), "first");
        let first_id = change_id(&first);
        let second = change_bytes(document_id, scope_id, actor_id, 2, vec![first_id], "second");
        let second_id = change_id(&second);

        let log_path = {
            let provider = FileSystemProvider::open(&root).unwrap();
            provider
                .append_batch(document_id, scope_id, &[first.clone(), second.clone()])
                .unwrap();
            provider
                .root()
                .join(document_id.to_hex())
                .join(scope_id.to_hex())
                .join("accepted.log")
        };

        // Crash injection: a torn write left an unterminated garbage tail.
        let intact_len = fs::metadata(&log_path).unwrap().len();
        let mut file = fs::OpenOptions::new().append(true).open(&log_path).unwrap();
        file.write_all(b"999\tdeadbeef").unwrap();
        drop(file);

        // Recovery on reopen: the torn tail is dropped and truncated away,
        // the committed lines survive, and appends continue cleanly.
        let reopened = FileSystemProvider::open(&root).unwrap();
        let page = reopened
            .load_after_cursor(document_id, scope_id, None, 10)
            .unwrap();
        // Cursors are assigned in change-id order within a batch
        // (decode_unique_batch iterates a BTreeMap), so derive the expectation.
        let mut batch_order = vec![first_id, second_id];
        batch_order.sort();
        assert_eq!(
            page.records
                .iter()
                .map(|record| record.change_id)
                .collect::<Vec<_>>(),
            batch_order
        );
        assert_eq!(fs::metadata(&log_path).unwrap().len(), intact_len);

        let third = change_bytes(document_id, scope_id, actor_id, 3, vec![second_id], "third");
        let third_id = change_id(&third);
        let receipt = reopened
            .append_batch(document_id, scope_id, std::slice::from_ref(&third))
            .unwrap();
        assert_eq!(receipt.inserted_ids, vec![third_id]);
        assert_eq!(receipt.next_cursor, 3);
        drop(reopened);

        // The healed log parses fully on a fresh instance, including the
        // idempotent duplicate path.
        let fresh = FileSystemProvider::open(&root).unwrap();
        let duplicate = fresh
            .append_batch(document_id, scope_id, std::slice::from_ref(&second))
            .unwrap();
        assert!(duplicate.inserted_ids.is_empty());
        assert_eq!(duplicate.existing_ids, vec![second_id]);
        assert_eq!(
            fresh
                .load_after_cursor(document_id, scope_id, None, 10)
                .unwrap()
                .records
                .len(),
            3
        );

        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn filesystem_ignores_orphan_change_file_and_heals_on_reappend() {
        let root = temp_provider_dir("orphan-change");
        let document_id = document(43);
        let scope_id = scope(44);
        let actor_id = actor(45);
        let first = change_bytes(document_id, scope_id, actor_id, 1, Vec::new(), "first");
        let first_id = change_id(&first);
        let second = change_bytes(document_id, scope_id, actor_id, 2, vec![first_id], "second");
        let second_id = change_id(&second);

        // Crash injection: `first` was committed in batch 1, and in batch 2 the
        // change file for `second` became durable before a crash dropped its log
        // line (append_batch writes change files first). Simulated by appending
        // each in its own batch and truncating the second committed line off the log.
        let log_path = {
            let provider = FileSystemProvider::open(&root).unwrap();
            provider
                .append_batch(document_id, scope_id, std::slice::from_ref(&first))
                .unwrap();
            provider
                .append_batch(document_id, scope_id, std::slice::from_ref(&second))
                .unwrap();
            provider
                .root()
                .join(document_id.to_hex())
                .join(scope_id.to_hex())
                .join("accepted.log")
        };
        let log = fs::read_to_string(&log_path).unwrap();
        let first_line_end = log.find('\n').unwrap() + 1;
        let file = fs::OpenOptions::new().write(true).open(&log_path).unwrap();
        file.set_len(first_line_end as u64).unwrap();
        drop(file);

        let (survivor_id, orphan_id, orphan_bytes) = (first_id, second_id, second.clone());

        // The log is the cursor authority: the orphan change file is ignored.
        let reopened = FileSystemProvider::open(&root).unwrap();
        let page = reopened
            .load_after_cursor(document_id, scope_id, None, 10)
            .unwrap();
        assert_eq!(
            page.records
                .iter()
                .map(|record| record.change_id)
                .collect::<Vec<_>>(),
            vec![survivor_id]
        );

        // Re-appending the same bytes heals: the write-once change file
        // tolerates the identical existing file and the change gets a fresh
        // cursor and log line.
        let receipt = reopened
            .append_batch(document_id, scope_id, std::slice::from_ref(&orphan_bytes))
            .unwrap();
        assert_eq!(receipt.inserted_ids, vec![orphan_id]);
        let page = reopened
            .load_after_cursor(document_id, scope_id, None, 10)
            .unwrap();
        assert_eq!(page.records.len(), 2);
        assert_eq!(page.records[1].change_id, orphan_id);

        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn filesystem_multi_change_batch_orphans_are_invisible_and_heal_together() {
        // The batch directory sync covers every rename of the batch at once,
        // so a crash before the log write must leave the WHOLE batch invisible
        // and a re-append must heal every file. The two-change orphan test
        // above cannot distinguish per-change from per-batch sync behavior.
        let root = temp_provider_dir("multi-orphan");
        let document_id = document(60);
        let scope_id = scope(61);
        let actor_id = actor(62);
        let mut batch = Vec::new();
        let mut previous: Vec<ChangeId> = Vec::new();
        for sequence in 1..=4u64 {
            let bytes = change_bytes(
                document_id,
                scope_id,
                actor_id,
                sequence,
                previous.clone(),
                "orphan",
            );
            previous = vec![change_id(&bytes)];
            batch.push(bytes);
        }
        let expected_ids = {
            let mut ids = batch
                .iter()
                .map(|bytes| change_id(bytes))
                .collect::<Vec<_>>();
            ids.sort();
            ids
        };

        // Crash injection: every change file of the batch is durable but the
        // log write never landed, so the log holds no line at all.
        let log_path = {
            let provider = FileSystemProvider::open(&root).unwrap();
            let receipt = provider
                .append_batch(document_id, scope_id, &batch)
                .unwrap();
            assert_eq!(receipt.inserted_ids.len(), 4);
            provider
                .root()
                .join(document_id.to_hex())
                .join(scope_id.to_hex())
                .join("accepted.log")
        };
        let file = fs::OpenOptions::new().write(true).open(&log_path).unwrap();
        file.set_len(0).unwrap();
        drop(file);

        // The log is the visibility authority: all four files are orphans.
        let reopened = FileSystemProvider::open(&root).unwrap();
        assert!(reopened
            .load_after_cursor(document_id, scope_id, None, 10)
            .unwrap()
            .records
            .is_empty());

        // Re-appending the identical bytes heals the whole batch. Every
        // change file already exists byte-identically, so nothing renames and
        // the batch directory sync is correctly skipped.
        let receipt = reopened
            .append_batch(document_id, scope_id, &batch)
            .unwrap();
        assert_eq!(receipt.inserted_ids, expected_ids);
        assert_eq!(receipt.next_cursor, 4);
        let page = reopened
            .load_after_cursor(document_id, scope_id, None, 10)
            .unwrap();
        assert_eq!(
            page.records
                .iter()
                .map(|record| record.change_id)
                .collect::<Vec<_>>(),
            expected_ids
        );
        for (index, record) in page.records.iter().enumerate() {
            assert_eq!(record.ingest_cursor, index as u64 + 1);
        }

        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn filesystem_heals_after_a_batch_that_failed_between_rename_and_log() {
        // Regression for the batch-directory-sync guard. A batch that renames
        // one change file and then fails on a later change mutates no
        // in-memory state, so the retry finds that file already present and
        // identical and renames nothing. The batch sync must still run, because
        // the retry is about to publish a log line for a change whose directory
        // entry the failed batch never made durable.
        let root = temp_provider_dir("heal-after-failed-batch");
        let document_id = document(74);
        let scope_id = scope(75);
        let actor_id = actor(76);
        let provider = FileSystemProvider::open(&root).unwrap();

        let good = change_bytes(document_id, scope_id, actor_id, 1, Vec::new(), "good");
        let good_id = change_id(&good);
        let poisoned = change_bytes(document_id, scope_id, actor(77), 1, Vec::new(), "poisoned");
        let poisoned_id = change_id(&poisoned);
        // Plant a differing file for the change that will fail, so the batch
        // aborts with ChangeIdCollision AFTER the other change was renamed.
        // Ordering within a batch follows ChangeId, so pick the pair that puts
        // the planted change second.
        let (first, first_id, second_bytes, second_id) = if good_id < poisoned_id {
            (good.clone(), good_id, poisoned.clone(), poisoned_id)
        } else {
            (poisoned.clone(), poisoned_id, good.clone(), good_id)
        };
        let changes_path = provider
            .root()
            .join(document_id.to_hex())
            .join(scope_id.to_hex())
            .join("changes");
        fs::create_dir_all(&changes_path).unwrap();
        fs::write(
            changes_path.join(format!("{}.bin", second_id.to_hex())),
            b"not-the-canonical-bytes",
        )
        .unwrap();

        assert_eq!(
            provider.append_batch(document_id, scope_id, &[first.clone(), second_bytes]),
            Err(ProviderError::ChangeIdCollision(second_id))
        );
        // The failed batch published nothing.
        assert!(provider
            .load_after_cursor(document_id, scope_id, None, 8)
            .unwrap()
            .records
            .is_empty());

        // The retry renames nothing (the file is already there and identical)
        // yet must still publish durably.
        let receipt = provider
            .append_batch(document_id, scope_id, std::slice::from_ref(&first))
            .unwrap();
        assert_eq!(receipt.inserted_ids, vec![first_id]);
        drop(provider);
        let reopened = FileSystemProvider::open(&root).unwrap();
        let page = reopened
            .load_after_cursor(document_id, scope_id, None, 8)
            .unwrap();
        assert_eq!(page.records.len(), 1);
        assert_eq!(page.records[0].change_id, first_id);
        assert_eq!(page.records[0].canonical_bytes[..], first[..]);

        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn filesystem_rejects_corruption_in_committed_log_region() {
        use std::io::Write;
        let root = temp_provider_dir("mid-corruption");
        let document_id = document(46);
        let scope_id = scope(47);
        let first = change_bytes(document_id, scope_id, actor(48), 1, Vec::new(), "first");

        let log_path = {
            let provider = FileSystemProvider::open(&root).unwrap();
            provider
                .append_batch(document_id, scope_id, std::slice::from_ref(&first))
                .unwrap();
            provider
                .root()
                .join(document_id.to_hex())
                .join(scope_id.to_hex())
                .join("accepted.log")
        };

        // A malformed NEWLINE-TERMINATED line is real corruption, not a torn
        // tail, and must stay a hard error.
        let mut file = fs::OpenOptions::new().append(true).open(&log_path).unwrap();
        file.write_all(b"not-a-cursor\tjunk\n").unwrap();
        drop(file);

        let reopened = FileSystemProvider::open(&root).unwrap();
        let error = reopened
            .load_after_cursor(document_id, scope_id, None, 10)
            .unwrap_err();
        assert!(matches!(error, ProviderError::CorruptStore(_)));

        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn filesystem_load_after_cursor_reads_only_post_cursor_change_files() {
        let root = temp_provider_dir("cursor-only-reads");
        let document_id = document(50);
        let scope_id = scope(51);
        let actor_id = actor(52);

        let mut changes = Vec::new();
        let mut ordered_ids = Vec::new();
        let mut deps = Vec::new();
        {
            let provider = FileSystemProvider::open(&root).unwrap();
            for seq in 1..=5u64 {
                let bytes = change_bytes(
                    document_id,
                    scope_id,
                    actor_id,
                    seq,
                    deps.clone(),
                    &format!("c{seq}"),
                );
                let id = change_id(&bytes);
                let receipt = provider
                    .append_batch(document_id, scope_id, std::slice::from_ref(&bytes))
                    .unwrap();
                assert_eq!(receipt.next_cursor, seq);
                deps = vec![id];
                changes.push(bytes);
                ordered_ids.push(id);
            }
        }

        let scope_dir = root.join(document_id.to_hex()).join(scope_id.to_hex());
        let log_contents = fs::read_to_string(scope_log_path(&scope_dir)).unwrap();
        let log_lines: Vec<&str> = log_contents.lines().collect();
        assert_eq!(log_lines.len(), 5);
        for (idx, line) in log_lines.iter().enumerate() {
            let cols: Vec<&str> = line.split('\t').collect();
            assert_eq!(
                cols.len(),
                4,
                "accepted.log must have 4 tab-separated columns"
            );
            assert_eq!(cols[0], (idx + 1).to_string());
            assert_eq!(cols[1], ordered_ids[idx].to_hex());
            assert_eq!(cols[2], actor_id.to_hex());
            assert_eq!(cols[3], (idx + 1).to_string());
        }

        // Delete pre-cursor change files c1, c2, c3 before reopening and hydrating.
        for id in &ordered_ids[..3] {
            fs::remove_file(change_file_path(&scope_dir, *id)).unwrap();
        }

        let reopened = FileSystemProvider::open(&root).unwrap();
        FS_CHANGE_FILE_READS.with(|reads| reads.set(0));
        let tail = reopened
            .load_after_cursor(document_id, scope_id, Some(3), 10)
            .unwrap();
        assert_eq!(
            tail.records.iter().map(|r| r.change_id).collect::<Vec<_>>(),
            vec![ordered_ids[3], ordered_ids[4]]
        );
        assert_eq!(tail.next_cursor, Some(5));
        assert_eq!(FS_CHANGE_FILE_READS.with(|reads| reads.get()), 2);

        // Missing pre-cursor .bin files fail closed with ProviderError::Io when requested.
        assert!(matches!(
            reopened.load_by_ids(document_id, scope_id, &[ordered_ids[0]]),
            Err(ProviderError::Io(_))
        ));
        assert!(matches!(
            reopened.load_after_cursor(document_id, scope_id, None, 10),
            Err(ProviderError::Io(_))
        ));

        // Actor-clock conflict detection uses in-memory metadata without reading missing c1.bin.
        let fork = change_bytes(document_id, scope_id, actor_id, 1, Vec::new(), "fork-c1");
        let fork_id = change_id(&fork);
        assert_eq!(
            reopened
                .append_batch(document_id, scope_id, std::slice::from_ref(&fork))
                .unwrap_err(),
            ProviderError::ActorClockConflict {
                known: ordered_ids[0],
                attempted: fork_id,
            }
        );

        // Corrupting c4.bin on disk AFTER hydration fails closed with CorruptStore on read,
        // proving FileScopeState retains zero canonical_bytes in memory.
        fs::write(
            change_file_path(&scope_dir, ordered_ids[3]),
            b"corrupt-non-cbor-change-bytes",
        )
        .unwrap();
        assert!(matches!(
            reopened.load_by_ids(document_id, scope_id, &[ordered_ids[3]]),
            Err(ProviderError::CorruptStore(_))
        ));
        assert!(matches!(
            reopened.load_after_cursor(document_id, scope_id, Some(3), 10),
            Err(ProviderError::CorruptStore(_))
        ));
        assert!(matches!(
            reopened.load_actor_range(document_id, scope_id, actor_id, 4, 4),
            Err(ProviderError::CorruptStore(_))
        ));

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn filesystem_snapshot_retention_prunes_older_generations_and_keep_all_retains_them() {
        use std::num::NonZeroUsize;

        fn list_snapshot_files(scope_dir: &Path) -> BTreeSet<String> {
            fs::read_dir(snapshots_dir(scope_dir))
                .unwrap()
                .map(|entry| entry.unwrap().file_name().into_string().unwrap())
                .collect()
        }

        let document_id = document(53);
        let scope_id = scope(54);

        // Default KeepLatest(2)
        let root_default = temp_provider_dir("retention-default");
        let default_provider = FileSystemProvider::open(&root_default).unwrap();
        assert_eq!(
            default_provider.snapshot_retention(),
            SnapshotRetention::KeepLatest(NonZeroUsize::new(2).unwrap())
        );
        for gen in 1..=5u64 {
            assert!(default_provider
                .compare_and_swap_snapshot(
                    document_id,
                    scope_id,
                    gen - 1,
                    snapshot_record(gen, Vec::new()),
                )
                .unwrap());
        }
        assert_eq!(
            list_snapshot_files(&default_provider.scope_dir(document_id, scope_id)),
            BTreeSet::from([
                "4.bin".to_string(),
                "5.bin".to_string(),
                "latest.meta".to_string(),
            ])
        );
        assert_eq!(
            default_provider
                .read_latest_snapshot(document_id, scope_id)
                .unwrap()
                .unwrap()
                .generation,
            5
        );
        let _ = fs::remove_dir_all(root_default);

        // KeepLatest(1)
        let root_one = temp_provider_dir("retention-one");
        let one_provider = FileSystemProvider::open(&root_one)
            .unwrap()
            .with_snapshot_retention(SnapshotRetention::KeepLatest(NonZeroUsize::new(1).unwrap()));
        for gen in 1..=3u64 {
            assert!(one_provider
                .compare_and_swap_snapshot(
                    document_id,
                    scope_id,
                    gen - 1,
                    snapshot_record(gen, Vec::new()),
                )
                .unwrap());
        }
        assert_eq!(
            list_snapshot_files(&one_provider.scope_dir(document_id, scope_id)),
            BTreeSet::from(["3.bin".to_string(), "latest.meta".to_string()])
        );
        let _ = fs::remove_dir_all(root_one);

        // KeepAll
        let root_all = temp_provider_dir("retention-all");
        let all_provider = FileSystemProvider::open(&root_all)
            .unwrap()
            .with_snapshot_retention(SnapshotRetention::KeepAll);
        for gen in 1..=4u64 {
            assert!(all_provider
                .compare_and_swap_snapshot(
                    document_id,
                    scope_id,
                    gen - 1,
                    snapshot_record(gen, Vec::new()),
                )
                .unwrap());
        }
        assert_eq!(
            list_snapshot_files(&all_provider.scope_dir(document_id, scope_id)),
            BTreeSet::from([
                "1.bin".to_string(),
                "2.bin".to_string(),
                "3.bin".to_string(),
                "4.bin".to_string(),
                "latest.meta".to_string(),
            ])
        );
        let _ = fs::remove_dir_all(root_all);
    }

    #[test]
    fn filesystem_rejected_or_empty_ops_and_reads_create_zero_scope_directories() {
        let root = temp_provider_dir("zero-phantom-dirs");
        let provider = FileSystemProvider::open(&root).unwrap();
        let document_id = document(55);
        let scope_id = scope(56);
        let actor_id = actor(57);
        let doc_dir = root.join(document_id.to_hex());

        // Empty batch on unknown scope creates zero directories and zero scope entries.
        let empty_receipt = provider.append_batch(document_id, scope_id, &[]).unwrap();
        assert_eq!(empty_receipt.next_cursor, 0);
        assert!(!doc_dir.exists());
        assert!(provider.scopes.lock().unwrap().is_empty());

        // Invalid CBOR, wrong document/scope, and in-batch actor clock conflict create zero dirs.
        assert!(matches!(
            provider.append_batch(document_id, scope_id, &[b"not-cbor".to_vec()]),
            Err(ProviderError::InvalidChange(_))
        ));
        let wrong_scope_change =
            change_bytes(document_id, scope(99), actor_id, 1, Vec::new(), "wrong-sc");
        assert_eq!(
            provider
                .append_batch(document_id, scope_id, &[wrong_scope_change])
                .unwrap_err(),
            ProviderError::DocumentScopeMismatch
        );
        let c1_a = change_bytes(document_id, scope_id, actor_id, 1, Vec::new(), "a");
        let c1_b = change_bytes(document_id, scope_id, actor_id, 1, Vec::new(), "b");
        assert!(matches!(
            provider.append_batch(document_id, scope_id, &[c1_a, c1_b]),
            Err(ProviderError::ActorClockConflict { .. })
        ));
        assert!(!doc_dir.exists());
        assert!(provider.scopes.lock().unwrap().is_empty());

        // Read paths and unwinnable snapshot CAS on unknown scope create zero dirs/entries.
        assert!(provider
            .load_after_cursor(document_id, scope_id, None, 8)
            .unwrap()
            .records
            .is_empty());
        assert!(provider
            .load_by_ids(document_id, scope_id, &[ChangeId::from_bytes([0x11; 32])])
            .unwrap()
            .is_empty());
        assert!(provider
            .load_actor_range(document_id, scope_id, actor_id, 1, 5)
            .unwrap()
            .records
            .is_empty());
        assert!(provider
            .read_latest_snapshot(document_id, scope_id)
            .unwrap()
            .is_none());
        assert_eq!(
            provider
                .latest_snapshot_generation(document_id, scope_id)
                .unwrap(),
            None
        );
        assert!(!provider
            .compare_and_swap_snapshot(document_id, scope_id, 5, snapshot_record(6, Vec::new()))
            .unwrap());
        assert!(!doc_dir.exists());
        assert!(provider.scopes.lock().unwrap().is_empty());
        assert!(provider.list_scopes(document_id).unwrap().is_empty());

        // On an existing scope, empty batch returns existing next_cursor without extra writes.
        let valid = change_bytes(document_id, scope_id, actor_id, 1, Vec::new(), "valid");
        assert_eq!(
            provider
                .append_batch(document_id, scope_id, &[valid])
                .unwrap()
                .next_cursor,
            1
        );
        drop(provider);
        let reopened = FileSystemProvider::open(&root).unwrap();
        assert_eq!(
            reopened
                .append_batch(document_id, scope_id, &[])
                .unwrap()
                .next_cursor,
            1
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn filesystem_snapshot_write_fsyncs_snapshot_dir_between_blob_and_meta_renames() {
        let root = temp_provider_dir("snapshot-fsync-order");
        let provider = FileSystemProvider::open(&root).unwrap();
        let document_id = document(58);
        let scope_id = scope(59);

        FS_SNAPSHOT_WRITE_EVENTS.with(|events| events.borrow_mut().clear());
        assert!(provider
            .compare_and_swap_snapshot(document_id, scope_id, 0, snapshot_record(1, Vec::new()))
            .unwrap());
        let recorded = FS_SNAPSHOT_WRITE_EVENTS.with(|events| events.borrow().clone());
        assert_eq!(
            recorded,
            vec![
                "blob_write_sync",
                "blob_rename",
                "snapshot_dir_sync",
                "meta_write_sync",
                "meta_rename",
                "snapshot_dir_sync",
            ]
        );
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn filesystem_multi_change_batch_truncation_rolls_back_entire_batch() {
        let root = temp_provider_dir("torn-multi-batch");
        let document_id = document(64);
        let scope_id = scope(65);
        let actor_id = actor(66);
        let base = change_bytes(document_id, scope_id, actor_id, 1, Vec::new(), "base");
        let base_id = change_id(&base);
        let c2 = change_bytes(document_id, scope_id, actor_id, 2, vec![base_id], "two");
        let c2_id = change_id(&c2);
        let c3 = change_bytes(document_id, scope_id, actor_id, 3, vec![c2_id], "three");
        let c3_id = change_id(&c3);
        let c4 = change_bytes(document_id, scope_id, actor_id, 4, vec![c3_id], "four");
        let c4_id = change_id(&c4);
        let batch = vec![c2.clone(), c3.clone(), c4.clone()];
        let mut expected_batch_ids = vec![c2_id, c3_id, c4_id];
        expected_batch_ids.sort();

        let (log_path, committed_len) = {
            let provider = FileSystemProvider::open(&root).unwrap();
            provider
                .append_batch(document_id, scope_id, std::slice::from_ref(&base))
                .unwrap();
            let log_path = provider
                .root()
                .join(document_id.to_hex())
                .join(scope_id.to_hex())
                .join("accepted.log");
            let committed_len = fs::metadata(&log_path).unwrap().len();
            provider
                .append_batch(document_id, scope_id, &batch)
                .unwrap();
            (log_path, committed_len)
        };

        // Crash injection: truncate accepted.log right after the first complete
        // change line of the 3-change batch (between two complete change lines).
        let full_log = fs::read_to_string(&log_path).unwrap();
        let batch_slice = &full_log[committed_len as usize..];
        let mut batch_offset = 0usize;
        let mut first_change_end = None;
        for raw_line in batch_slice.split_inclusive('\n') {
            batch_offset += raw_line.len();
            let trimmed = raw_line.trim_end_matches('\n');
            if expected_batch_ids
                .iter()
                .any(|id| trimmed.contains(&id.to_hex()))
            {
                first_change_end = Some(committed_len as usize + batch_offset);
                break;
            }
        }
        let truncate_at =
            first_change_end.expect("batch must contain change lines in accepted.log");
        assert!(truncate_at < full_log.len());
        let file = fs::OpenOptions::new().write(true).open(&log_path).unwrap();
        file.set_len(truncate_at as u64).unwrap();
        drop(file);

        // SPEC-009 atomic batch: ZERO changes of the torn multi-change batch may
        // be visible on recovery, while the earlier committed baseline survives.
        let reopened = FileSystemProvider::open(&root).unwrap();
        let page = reopened
            .load_after_cursor(document_id, scope_id, None, 10)
            .unwrap();
        assert_eq!(
            page.records
                .iter()
                .map(|record| record.change_id)
                .collect::<Vec<_>>(),
            vec![base_id]
        );
        assert_eq!(fs::metadata(&log_path).unwrap().len(), committed_len);

        // Re-appending the entire batch heals cleanly and assigns cursors 2..=4.
        let receipt = reopened
            .append_batch(document_id, scope_id, &batch)
            .unwrap();
        assert_eq!(receipt.inserted_ids, expected_batch_ids);
        assert_eq!(receipt.next_cursor, 4);
        let healed = reopened
            .load_after_cursor(document_id, scope_id, None, 10)
            .unwrap();
        let mut expected_all = vec![base_id];
        expected_all.extend(expected_batch_ids);
        assert_eq!(
            healed
                .records
                .iter()
                .map(|record| record.change_id)
                .collect::<Vec<_>>(),
            expected_all
        );

        drop(reopened);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn filesystem_batch_framing_handles_commit_cutpoints_corrupt_markers_and_unique_temps() {
        let root = temp_provider_dir("batch-framing-edges");
        let document_id = document(71);
        let scope_id = scope(72);
        let actor_id = actor(73);
        let base = change_bytes(document_id, scope_id, actor_id, 1, Vec::new(), "base");
        let base_id = change_id(&base);
        let c2 = change_bytes(document_id, scope_id, actor_id, 2, vec![base_id], "two");
        let c2_id = change_id(&c2);
        let c3 = change_bytes(document_id, scope_id, actor_id, 3, vec![c2_id], "three");
        let batch = vec![c2.clone(), c3.clone()];

        let (log_path, committed_len) = {
            let provider = FileSystemProvider::open(&root).unwrap();
            provider
                .append_batch(document_id, scope_id, std::slice::from_ref(&base))
                .unwrap();
            let log_path = provider
                .root()
                .join(document_id.to_hex())
                .join(scope_id.to_hex())
                .join("accepted.log");
            let committed_len = fs::metadata(&log_path).unwrap().len();
            provider
                .append_batch(document_id, scope_id, &batch)
                .unwrap();
            (log_path, committed_len)
        };
        let full_log = fs::read_to_string(&log_path).unwrap();

        // 1. Truncate right before `BATCH_COMMIT` (all change lines present, commit missing)
        //    and mid-`BATCH_COMMIT` (unterminated commit line): both roll back to `base`.
        let commit_pos = full_log
            .rfind(BATCH_COMMIT_PREFIX)
            .expect("multi-change batch must write BATCH_COMMIT");
        for cut in [commit_pos, commit_pos + 6] {
            fs::write(&log_path, &full_log.as_bytes()[..cut]).unwrap();
            let reopened = FileSystemProvider::open(&root).unwrap();
            let page = reopened
                .load_after_cursor(document_id, scope_id, None, 10)
                .unwrap();
            assert_eq!(
                page.records
                    .iter()
                    .map(|record| record.change_id)
                    .collect::<Vec<_>>(),
                vec![base_id],
                "cut at {cut} must roll back uncommitted batch"
            );
            assert_eq!(fs::metadata(&log_path).unwrap().len(), committed_len);
        }

        // 2. Corrupted framing markers in newline-terminated lines stay hard CorruptStore.
        let base_log = fs::read_to_string(&log_path).unwrap();
        let corrupt_payloads = [
            format!("{base_log}BATCH_COMMIT\t1\n"),
            format!("{base_log}BATCH_BEGIN\t0\n"),
            format!("{base_log}BATCH_BEGIN\t2\nBATCH_COMMIT\t2\n"),
            format!("{base_log}BATCH_BEGIN\t2\nBATCH_BEGIN\t2\n"),
        ];
        for (idx, payload) in corrupt_payloads.iter().enumerate() {
            fs::write(&log_path, payload).unwrap();
            let reopened = FileSystemProvider::open(&root).unwrap();
            assert!(
                matches!(
                    reopened.load_after_cursor(document_id, scope_id, None, 10),
                    Err(ProviderError::CorruptStore(_))
                ),
                "corrupt payload {idx} must return CorruptStore"
            );
        }

        // 3. `write_temp_file_sync` uses `create_new(true)` with unique pid+counter names
        //    and retries past a pre-existing colliding temp file without overwriting it.
        let target = root.join("probe.bin");
        let next_seq = NEXT_TEMP_FILE_ID.load(Ordering::Relaxed);
        let pre_existing = root.join(format!(".probe.bin.{}.{next_seq}.tmp", std::process::id()));
        fs::write(&pre_existing, b"sentinel").unwrap();
        let created = write_temp_file_sync(&target, b"fresh-bytes").unwrap();
        assert_ne!(created, pre_existing);
        assert_eq!(fs::read(&pre_existing).unwrap(), b"sentinel");
        assert_eq!(fs::read(&created).unwrap(), b"fresh-bytes");

        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn filesystem_root_lock_rejects_concurrent_open_until_dropped() {
        let root = temp_provider_dir("root-lock");
        let first = FileSystemProvider::open(&root).unwrap();
        assert!(matches!(
            FileSystemProvider::open(&root),
            Err(ProviderError::StoreInUse(_))
        ));

        // Clones share the same lockfile ownership until the last clone drops.
        let cloned = first.clone();
        drop(first);
        assert!(matches!(
            FileSystemProvider::open(&root),
            Err(ProviderError::StoreInUse(_))
        ));

        drop(cloned);
        let reopened = FileSystemProvider::open(&root).unwrap();
        assert!(reopened.health_check().unwrap().healthy);
        drop(reopened);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn load_actor_range_handles_u64_max_without_linear_scan() {
        let root = temp_provider_dir("actor-range-u64-max");
        let document_id = document(67);
        let scope_id = scope(68);
        let actor_a = actor(69);
        let actor_b = actor(70);
        let c1 = change_bytes(document_id, scope_id, actor_a, 1, Vec::new(), "one");
        let c1_id = change_id(&c1);
        let c2 = change_bytes(document_id, scope_id, actor_a, 2, vec![c1_id], "two");
        let c2_id = change_id(&c2);
        let other = change_bytes(document_id, scope_id, actor_b, 1, Vec::new(), "other");

        let providers: [AnyProvider; 2] = [
            AnyProvider::Memory(MemoryProvider::default()),
            AnyProvider::FileSystem(FileSystemProvider::open(&root).unwrap()),
        ];

        for provider in &providers {
            provider
                .append_batch(
                    document_id,
                    scope_id,
                    &[c1.clone(), c2.clone(), other.clone()],
                )
                .unwrap();

            let full = provider
                .load_actor_range(document_id, scope_id, actor_a, 1, u64::MAX)
                .unwrap();
            assert_eq!(
                full.records
                    .iter()
                    .map(|record| record.change_id)
                    .collect::<Vec<_>>(),
                vec![c1_id, c2_id]
            );
            assert_eq!(
                full.next_cursor,
                full.records.last().map(|record| record.ingest_cursor)
            );

            let suffix = provider
                .load_actor_range(document_id, scope_id, actor_a, 2, u64::MAX)
                .unwrap();
            assert_eq!(
                suffix
                    .records
                    .iter()
                    .map(|record| record.change_id)
                    .collect::<Vec<_>>(),
                vec![c2_id]
            );

            let high_empty = provider
                .load_actor_range(document_id, scope_id, actor_a, u64::MAX, u64::MAX)
                .unwrap();
            assert!(high_empty.records.is_empty());
            assert_eq!(high_empty.next_cursor, None);

            let inverted = provider
                .load_actor_range(document_id, scope_id, actor_a, 3, 2)
                .unwrap();
            assert!(inverted.records.is_empty());
            assert_eq!(inverted.next_cursor, None);
        }

        drop(providers);
        let _ = fs::remove_dir_all(root);
    }

    #[cfg(feature = "postgres")]
    #[test]
    fn postgres_provider_matches_core_contract_when_database_url_is_set() {
        let Some(provider) = postgres_provider_from_env() else {
            return;
        };
        let document_id = unique_document(80);
        let scope_id = scope(81);
        let actor_id = actor(82);
        let first = change_bytes(document_id, scope_id, actor_id, 1, Vec::new(), "first");
        let first_id = change_id(&first);
        let second = change_bytes(document_id, scope_id, actor_id, 2, vec![first_id], "second");
        let second_id = change_id(&second);

        let receipt = provider
            .append_batch(document_id, scope_id, &[first.clone(), second.clone()])
            .unwrap();
        assert_eq!(
            receipt
                .inserted_ids
                .iter()
                .copied()
                .collect::<BTreeSet<_>>(),
            [first_id, second_id].into_iter().collect()
        );
        assert!(receipt.existing_ids.is_empty());

        let duplicate = provider
            .append_batch(document_id, scope_id, std::slice::from_ref(&first))
            .unwrap();
        assert!(duplicate.inserted_ids.is_empty());
        assert_eq!(duplicate.existing_ids, vec![first_id]);

        let first_page = provider
            .load_after_cursor(document_id, scope_id, None, 1)
            .unwrap();
        assert_eq!(first_page.records.len(), 1);
        let second_page = provider
            .load_after_cursor(document_id, scope_id, first_page.next_cursor, 10)
            .unwrap();
        assert_eq!(second_page.records.len(), 1);
        assert_eq!(
            first_page
                .records
                .iter()
                .chain(second_page.records.iter())
                .map(|record| record.change_id)
                .collect::<BTreeSet<_>>(),
            [first_id, second_id].into_iter().collect()
        );
        assert_eq!(
            provider
                .load_actor_range(document_id, scope_id, actor_id, 1, 2)
                .unwrap()
                .records
                .iter()
                .map(|record| record.change_id)
                .collect::<Vec<_>>(),
            vec![first_id, second_id]
        );
        assert_eq!(
            provider
                .load_by_ids(document_id, scope_id, &[second_id])
                .unwrap()[0]
                .canonical_bytes[..],
            second[..]
        );
        assert_eq!(provider.list_scopes(document_id).unwrap(), vec![scope_id]);
        assert!(provider.health_check().unwrap().healthy);

        let fork = change_bytes(document_id, scope_id, actor_id, 1, Vec::new(), "fork");
        let fork_id = change_id(&fork);
        assert_eq!(
            provider
                .append_batch(document_id, scope_id, std::slice::from_ref(&fork))
                .unwrap_err(),
            ProviderError::ActorClockConflict {
                known: first_id,
                attempted: fork_id,
            }
        );
        assert!(provider
            .load_by_ids(document_id, scope_id, &[fork_id])
            .unwrap()
            .is_empty());

        // Mixed batch: a fresh change plus a duplicate classify in one pass
        // (single-round-trip inserts; the duplicate takes the conflict path).
        let third = change_bytes(document_id, scope_id, actor_id, 3, vec![second_id], "third");
        let third_id = change_id(&third);
        let mixed = provider
            .append_batch(document_id, scope_id, &[third.clone(), first.clone()])
            .unwrap();
        assert_eq!(mixed.inserted_ids, vec![third_id]);
        assert_eq!(mixed.existing_ids, vec![first_id]);

        // A batch holding a fresh change AND an actor-clock conflict rolls
        // back atomically: the fresh change must not be inserted.
        let fourth = change_bytes(document_id, scope_id, actor_id, 4, vec![third_id], "fourth");
        let fourth_id = change_id(&fourth);
        let second_fork = change_bytes(document_id, scope_id, actor_id, 2, vec![first_id], "2f");
        let second_fork_id = change_id(&second_fork);
        assert_eq!(
            provider
                .append_batch(document_id, scope_id, &[fourth.clone(), second_fork])
                .unwrap_err(),
            ProviderError::ActorClockConflict {
                known: second_id,
                attempted: second_fork_id,
            }
        );
        assert!(provider
            .load_by_ids(document_id, scope_id, &[fourth_id, second_fork_id])
            .unwrap()
            .is_empty());

        let mut rejected = SnapshotRecord {
            generation: 1,
            actor_max: BTreeMap::new(),
            heads: BTreeSet::new(),
            snapshot_format_version: 99,
            canonical_state_epoch: 77,
            snapshot_blob_hash: compute_snapshot_blob_hash(99, b"postgres-opaque"),
            snapshot_bytes: b"postgres-opaque".to_vec(),
            ingest_cursor: 3,
        };
        rejected.snapshot_format_version = 100;
        assert_eq!(
            provider
                .compare_and_swap_snapshot(document_id, scope_id, 0, rejected)
                .unwrap_err(),
            ProviderError::SnapshotChecksumMismatch
        );
        assert!(provider
            .read_latest_snapshot(document_id, scope_id)
            .unwrap()
            .is_none());
        assert_eq!(
            provider
                .latest_snapshot_generation(document_id, scope_id)
                .unwrap(),
            None
        );

        let snapshot = SnapshotRecord {
            generation: 1,
            actor_max: BTreeMap::from([(actor_id, 3)]),
            heads: BTreeSet::from([third_id]),
            snapshot_format_version: 99,
            canonical_state_epoch: 77,
            snapshot_blob_hash: compute_snapshot_blob_hash(99, b"postgres-opaque"),
            snapshot_bytes: b"postgres-opaque".to_vec(),
            ingest_cursor: 3,
        };
        assert!(provider
            .compare_and_swap_snapshot(document_id, scope_id, 0, snapshot.clone())
            .unwrap());
        assert_eq!(
            provider
                .latest_snapshot_generation(document_id, scope_id)
                .unwrap(),
            Some(1)
        );
        assert_eq!(
            provider
                .read_latest_snapshot(document_id, scope_id)
                .unwrap()
                .unwrap(),
            snapshot
        );
        let stale = snapshot_record(1, b"stale".to_vec());
        assert!(!provider
            .compare_and_swap_snapshot(document_id, scope_id, 0, stale)
            .unwrap());

        let mut connection = provider.pool.checkout().unwrap();
        connection
            .client()
            .execute(
                "UPDATE arca_snapshots SET format_version = 100 \
                 WHERE document_id = $1 AND scope_id = $2 AND generation = $3",
                &[
                    &document_id.as_bytes().to_vec(),
                    &scope_id.as_bytes().to_vec(),
                    &u64_to_be_vec(1),
                ],
            )
            .unwrap();
        drop(connection);
        assert_eq!(
            provider
                .read_latest_snapshot(document_id, scope_id)
                .unwrap_err(),
            ProviderError::SnapshotChecksumMismatch
        );
        assert_eq!(
            provider
                .latest_snapshot_generation(document_id, scope_id)
                .unwrap(),
            Some(1)
        );

        let retention_scope = scope(83);
        assert_eq!(
            provider.snapshot_retention(),
            SnapshotRetention::KeepLatest(std::num::NonZeroUsize::new(2).unwrap())
        );
        for gen in 1..=4u64 {
            assert!(provider
                .compare_and_swap_snapshot(
                    document_id,
                    retention_scope,
                    gen - 1,
                    snapshot_record(gen, Vec::new()),
                )
                .unwrap());
        }
        let mut connection = provider.pool.checkout().unwrap();
        let retained_count: i64 = connection
            .client()
            .query_one(
                "SELECT COUNT(*) FROM arca_snapshots WHERE document_id = $1 AND scope_id = $2",
                &[
                    &document_id.as_bytes().to_vec(),
                    &retention_scope.as_bytes().to_vec(),
                ],
            )
            .unwrap()
            .get(0);
        assert_eq!(retained_count, 2);
    }

    #[cfg(feature = "postgres")]
    #[test]
    fn postgres_change_id_collision_is_classified_when_database_url_is_set() {
        // The collision branch is defense in depth against a corrupt store:
        // ChangeId is a domain-separated hash of the canonical bytes, so the
        // only way to reach it is a stored row whose bytes no longer match its
        // id. Corrupt the row directly, exactly as the snapshot-epoch test
        // above does, and prove the classification is ChangeIdCollision rather
        // than an idempotent duplicate.
        let Some(provider) = postgres_provider_from_env() else {
            return;
        };
        let document_id = unique_document(80);
        let scope_id = scope(81);
        let actor_id = actor(82);
        let change = change_bytes(document_id, scope_id, actor_id, 1, Vec::new(), "collision");
        let stored_id = change_id(&change);
        assert_eq!(
            provider
                .append_batch(document_id, scope_id, std::slice::from_ref(&change))
                .unwrap()
                .inserted_ids,
            vec![stored_id]
        );

        let mut connection = provider.pool.checkout().unwrap();
        connection
            .client()
            .execute(
                "UPDATE arca_changes SET canonical_bytes = $4 \
                 WHERE document_id = $1 AND scope_id = $2 AND change_id = $3",
                &[
                    &document_id.as_bytes().to_vec(),
                    &scope_id.as_bytes().to_vec(),
                    &stored_id.as_bytes().to_vec(),
                    &b"not-the-canonical-bytes".to_vec(),
                ],
            )
            .unwrap();
        drop(connection);

        assert_eq!(
            provider.append_batch(document_id, scope_id, std::slice::from_ref(&change)),
            Err(ProviderError::ChangeIdCollision(stored_id))
        );
    }

    #[cfg(feature = "postgres")]
    #[test]
    fn postgres_pool_serves_distinct_scopes_concurrently_when_database_url_is_set() {
        // The single Arc<Mutex<Client>> serialized every scope on one
        // connection. With the pool, unrelated scopes proceed on separate
        // connections and their per-scope advisory locks never block one
        // another. Cursors stay ascending within each scope; they are NOT
        // dense, because BIGSERIAL is table-global and ON CONFLICT DO NOTHING
        // burns a value for every skipped row.
        let Some(provider) = postgres_provider_from_env() else {
            return;
        };
        let document_id = unique_document(83);
        let mut handles = Vec::new();
        for index in 0..4u8 {
            let provider = provider.clone();
            handles.push(std::thread::spawn(move || {
                let scope_id = scope(90 + index);
                let actor_id = actor(100 + index);
                let mut previous: Vec<ChangeId> = Vec::new();
                let mut batch = Vec::new();
                for sequence in 1..=4u64 {
                    let bytes = change_bytes(
                        document_id,
                        scope_id,
                        actor_id,
                        sequence,
                        previous.clone(),
                        "pooled",
                    );
                    previous = vec![change_id(&bytes)];
                    batch.push(bytes);
                }
                let receipt = provider
                    .append_batch(document_id, scope_id, &batch)
                    .unwrap();
                assert_eq!(receipt.inserted_ids.len(), 4);
                scope_id
            }));
        }
        let scopes = handles
            .into_iter()
            .map(|handle| handle.join().unwrap())
            .collect::<Vec<_>>();

        for scope_id in scopes {
            let page = provider
                .load_after_cursor(document_id, scope_id, None, 16)
                .unwrap();
            assert_eq!(page.records.len(), 4);
            // BIGSERIAL is table-global, so cursors are only guaranteed
            // ascending within the scope, not dense across scopes.
            let cursors = page
                .records
                .iter()
                .map(|record| record.ingest_cursor)
                .collect::<Vec<_>>();
            let mut sorted = cursors.clone();
            sorted.sort_unstable();
            assert_eq!(cursors, sorted);
        }
        assert_eq!(provider.list_scopes(document_id).unwrap().len(), 4);
    }

    #[cfg(feature = "postgres")]
    #[test]
    fn postgres_open_transaction_does_not_block_other_scopes_when_database_url_is_set() {
        // Proves the pool actually removed the single-connection
        // serialization: one scope holds a connection inside an open
        // transaction (and its advisory lock) while an unrelated scope
        // completes a full append. Under the previous single
        // Arc<Mutex<Client>> the second append could not even begin until the
        // first transaction ended, so this would deadlock until the timeout.
        let Some(provider) = postgres_provider_from_env() else {
            return;
        };
        let document_id = unique_document(87);
        let held_scope = scope(88);
        let free_scope = scope(89);

        let mut connection = provider.pool.checkout().unwrap();
        let mut transaction = connection.client().transaction().unwrap();
        lock_postgres_scope(&mut transaction, document_id, held_scope).unwrap();

        let (sender, receiver) = std::sync::mpsc::channel();
        let worker = {
            let provider = provider.clone();
            std::thread::spawn(move || {
                let bytes =
                    change_bytes(document_id, free_scope, actor(101), 1, Vec::new(), "free");
                let receipt = provider
                    .append_batch(document_id, free_scope, std::slice::from_ref(&bytes))
                    .unwrap();
                sender.send(receipt.inserted_ids.len()).unwrap();
            })
        };

        let inserted = receiver
            .recv_timeout(std::time::Duration::from_secs(10))
            .expect("an unrelated scope must not wait behind an open transaction");
        assert_eq!(inserted, 1);

        transaction.rollback().unwrap();
        drop(connection);
        worker.join().unwrap();
    }

    #[cfg(feature = "postgres")]
    #[test]
    fn postgres_same_scope_concurrent_appends_serialize_idempotently_when_database_url_is_set() {
        // pg_advisory_xact_lock is per (document, scope) and transaction
        // scoped, so concurrent writers to one scope serialize at the server.
        // Exactly one thread inserts; the rest classify the same bytes as an
        // idempotent duplicate, never as a collision or a clock conflict.
        let Some(provider) = postgres_provider_from_env() else {
            return;
        };
        let document_id = unique_document(84);
        let scope_id = scope(85);
        let actor_id = actor(86);
        let change = change_bytes(document_id, scope_id, actor_id, 1, Vec::new(), "contended");
        let stored_id = change_id(&change);

        let mut handles = Vec::new();
        for _ in 0..4 {
            let provider = provider.clone();
            let change = change.clone();
            handles.push(std::thread::spawn(move || {
                provider
                    .append_batch(document_id, scope_id, std::slice::from_ref(&change))
                    .unwrap()
            }));
        }
        let receipts = handles
            .into_iter()
            .map(|handle| handle.join().unwrap())
            .collect::<Vec<_>>();

        let inserted = receipts
            .iter()
            .filter(|receipt| receipt.inserted_ids == vec![stored_id])
            .count();
        let duplicates = receipts
            .iter()
            .filter(|receipt| receipt.existing_ids == vec![stored_id])
            .count();
        assert_eq!(inserted, 1);
        assert_eq!(duplicates, 3);
        assert_eq!(
            provider
                .load_after_cursor(document_id, scope_id, None, 8)
                .unwrap()
                .records
                .len(),
            1
        );
    }

    #[cfg(feature = "postgres")]
    #[test]
    fn postgres_tls_negotiates_verifies_roots_refuses_downgrade_and_skips_auto_ddl() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        const PG_SSL_REQUEST: [u8; 8] = [0, 0, 0, 8, 0x04, 0xd2, 0x16, 0x2f];

        fn generate_ca() -> (rcgen::Certificate, rcgen::KeyPair, Vec<u8>) {
            let mut params = rcgen::CertificateParams::default();
            params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
            params.key_usages = vec![
                rcgen::KeyUsagePurpose::KeyCertSign,
                rcgen::KeyUsagePurpose::CrlSign,
            ];
            let key = rcgen::KeyPair::generate().unwrap();
            let cert = params.self_signed(&key).unwrap();
            let pem = cert.pem().into_bytes();
            (cert, key, pem)
        }

        let (ca_a_cert, ca_a_key, ca_a_pem) = generate_ca();
        let (_ca_b_cert, _ca_b_key, ca_b_pem) = generate_ca();

        let mut leaf_params = rcgen::CertificateParams::new(vec!["localhost".to_owned()]).unwrap();
        leaf_params.is_ca = rcgen::IsCa::NoCa;
        let leaf_key = rcgen::KeyPair::generate().unwrap();
        let leaf_cert = leaf_params
            .signed_by(&leaf_key, &ca_a_cert, &ca_a_key)
            .unwrap();

        let server_tls_config = Arc::new(
            rustls::ServerConfig::builder_with_provider(Arc::new(
                rustls::crypto::ring::default_provider(),
            ))
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(
                vec![leaf_cert.der().clone()],
                rustls::pki_types::PrivateKeyDer::Pkcs8(
                    rustls::pki_types::PrivatePkcs8KeyDer::from(leaf_key.serialize_der()),
                ),
            )
            .unwrap(),
        );

        // Invalid or empty PEM root certificates must be rejected before connecting.
        assert!(matches!(
            PostgresProvider::connect_with_tls(
                "postgres://arca_user:secret_pw@localhost:1/arca_db",
                PostgresTlsMode::VerifyFull {
                    root_certs_pem: Vec::new(),
                },
            ),
            Err(ProviderError::Database(_))
        ));
        assert!(matches!(
            PostgresProvider::connect_with_tls(
                "postgres://arca_user:secret_pw@localhost:1/arca_db",
                PostgresTlsMode::VerifyFull {
                    root_certs_pem:
                        b"-----BEGIN CERTIFICATE-----\ninvalid\n-----END CERTIFICATE-----\n"
                            .to_vec(),
                },
            ),
            Err(ProviderError::Database(_))
        ));

        // 1. Downgrade refusal (`Require`): server replies 'N' to SSLRequest; client must abort
        //    immediately with zero startup or password bytes sent in cleartext.
        {
            let (addr_tx, addr_rx) = std::sync::mpsc::channel();
            let server_handle = std::thread::spawn(move || {
                let rt = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .unwrap();
                rt.block_on(async move {
                    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
                    addr_tx.send(listener.local_addr().unwrap()).unwrap();
                    let (mut stream, _) = listener.accept().await.unwrap();
                    let mut ssl_req = [0u8; 8];
                    stream.read_exact(&mut ssl_req).await.unwrap();
                    assert_eq!(ssl_req, PG_SSL_REQUEST);
                    stream.write_all(b"N").await.unwrap();
                    stream.flush().await.unwrap();
                    let mut extra = [0u8; 1];
                    stream.read(&mut extra).await.unwrap_or(0)
                })
            });
            let addr = addr_rx.recv().unwrap();
            let url = format!(
                "postgres://arca_user:secret_pw@localhost:{}/arca_db",
                addr.port()
            );
            let err = PostgresProvider::connect_with_tls(&url, PostgresTlsMode::Require)
                .expect_err("Require must refuse cleartext downgrade");
            assert!(matches!(err, ProviderError::Database(_)));
            let post_refusal_bytes = server_handle.join().unwrap();
            assert_eq!(
                post_refusal_bytes, 0,
                "zero startup/password bytes may be sent after TLS refusal"
            );
        }

        // 2. Untrusted certificate refusal (`VerifyFull` with ca_b).
        {
            let tls_cfg = Arc::clone(&server_tls_config);
            let (addr_tx, addr_rx) = std::sync::mpsc::channel();
            let server_handle = std::thread::spawn(move || {
                let rt = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .unwrap();
                rt.block_on(async move {
                    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
                    addr_tx.send(listener.local_addr().unwrap()).unwrap();
                    let (mut stream, _) = listener.accept().await.unwrap();
                    let mut ssl_req = [0u8; 8];
                    stream.read_exact(&mut ssl_req).await.unwrap();
                    assert_eq!(ssl_req, PG_SSL_REQUEST);
                    stream.write_all(b"S").await.unwrap();
                    stream.flush().await.unwrap();
                    let acceptor = tokio_rustls::TlsAcceptor::from(tls_cfg);
                    let _ = acceptor.accept(stream).await;
                });
            });
            let addr = addr_rx.recv().unwrap();
            let url = format!(
                "postgres://arca_user:secret_pw@localhost:{}/arca_db",
                addr.port()
            );
            let err = PostgresProvider::connect_with_tls(
                &url,
                PostgresTlsMode::VerifyFull {
                    root_certs_pem: ca_b_pem,
                },
            )
            .expect_err("VerifyFull must reject server cert signed by untrusted CA");
            assert!(matches!(err, ProviderError::Database(_)));
            server_handle.join().unwrap();
        }

        // 3. Trusted TLS handshake (`VerifyFull` with ca_a) + 0 DDL queries on `connect` +
        //    explicit `install_schema()` over TLS + pooled second TLS connection.
        {
            let tls_cfg = Arc::clone(&server_tls_config);
            let recorded_queries: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
            let queries_for_server = Arc::clone(&recorded_queries);
            let tls_handshakes = Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let handshakes_for_server = Arc::clone(&tls_handshakes);
            let (addr_tx, addr_rx) = std::sync::mpsc::channel();
            let (stop_tx, mut stop_rx) = tokio::sync::oneshot::channel::<()>();

            let server_handle = std::thread::spawn(move || {
                let rt = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .unwrap();
                rt.block_on(async move {
                    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
                    addr_tx.send(listener.local_addr().unwrap()).unwrap();
                    let acceptor = tokio_rustls::TlsAcceptor::from(tls_cfg);
                    let mut conn_tasks = Vec::new();
                    loop {
                        tokio::select! {
                            _ = &mut stop_rx => break,
                            accepted = listener.accept() => {
                                let Ok((mut stream, _)) = accepted else { break };
                                let acceptor = acceptor.clone();
                                let queries = Arc::clone(&queries_for_server);
                                let handshakes = Arc::clone(&handshakes_for_server);
                                conn_tasks.push(tokio::spawn(async move {
                                    let mut ssl_req = [0u8; 8];
                                    stream.read_exact(&mut ssl_req).await.unwrap();
                                    assert_eq!(ssl_req, PG_SSL_REQUEST);
                                    stream.write_all(b"S").await.unwrap();
                                    stream.flush().await.unwrap();

                                    let mut tls = acceptor.accept(stream).await.unwrap();
                                    handshakes.fetch_add(1, std::sync::atomic::Ordering::SeqCst);

                                    // Read PostgreSQL v3 StartupMessage
                                    let mut len_buf = [0u8; 4];
                                    tls.read_exact(&mut len_buf).await.unwrap();
                                    let startup_len = u32::from_be_bytes(len_buf) as usize;
                                    let mut startup_body = vec![0u8; startup_len - 4];
                                    tls.read_exact(&mut startup_body).await.unwrap();

                                    // AuthenticationOk + ReadyForQuery('I')
                                    tls.write_all(&[b'R', 0, 0, 0, 8, 0, 0, 0, 0]).await.unwrap();
                                    tls.write_all(&[b'Z', 0, 0, 0, 5, b'I']).await.unwrap();
                                    tls.flush().await.unwrap();

                                    loop {
                                        let mut tag = [0u8; 1];
                                        if tls.read_exact(&mut tag).await.is_err() {
                                            break;
                                        }
                                        let mut mlen_buf = [0u8; 4];
                                        tls.read_exact(&mut mlen_buf).await.unwrap();
                                        let mlen = u32::from_be_bytes(mlen_buf) as usize;
                                        let mut body = vec![0u8; mlen - 4];
                                        tls.read_exact(&mut body).await.unwrap();

                                        match tag[0] {
                                            b'Q' => {
                                                let sql = String::from_utf8_lossy(
                                                    body.strip_suffix(&[0]).unwrap_or(&body),
                                                )
                                                .into_owned();
                                                queries.lock().unwrap().push(sql);
                                                tls.write_all(b"C\x00\x00\x00\x07OK\x00")
                                                    .await
                                                    .unwrap();
                                                tls.write_all(&[b'Z', 0, 0, 0, 5, b'I'])
                                                    .await
                                                    .unwrap();
                                                tls.flush().await.unwrap();
                                            }
                                            b'X' => break,
                                            other => panic!("unexpected frontend tag: {other}"),
                                        }
                                    }
                                }));
                            }
                        }
                    }
                    for task in conn_tasks {
                        let _ = task.await;
                    }
                });
            });

            let addr = addr_rx.recv().unwrap();
            let url = format!(
                "postgres://arca_user:secret_pw@localhost:{}/arca_db",
                addr.port()
            );
            let provider = PostgresProvider::connect_with_options(
                &url,
                2,
                PostgresTlsMode::VerifyFull {
                    root_certs_pem: ca_a_pem,
                },
                SnapshotRetention::default(),
            )
            .unwrap();

            assert_eq!(tls_handshakes.load(std::sync::atomic::Ordering::SeqCst), 1);
            assert!(
                recorded_queries.lock().unwrap().is_empty(),
                "connect* must execute 0 SQL queries (no automatic DDL)"
            );

            // Hold one pooled connection and force ConnectionPool::checkout to open a second TLS connection.
            let held = provider.pool.checkout().unwrap();
            provider.install_schema().unwrap();
            drop(held);

            assert_eq!(
                tls_handshakes.load(std::sync::atomic::Ordering::SeqCst),
                2,
                "pooled connections must preserve TLS configuration"
            );
            let queries = recorded_queries.lock().unwrap().clone();
            assert_eq!(queries.len(), 1);
            assert!(queries[0].contains("CREATE TABLE IF NOT EXISTS arca_changes"));

            drop(provider);
            let _ = stop_tx.send(());
            server_handle.join().unwrap();
        }
    }

    #[cfg(feature = "postgres")]
    #[test]
    fn postgres_url_sslmode_verify_full_and_bare_url_default_require() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        const PG_SSL_REQUEST: [u8; 8] = [0, 0, 0, 8, 0x04, 0xd2, 0x16, 0x2f];

        let mut ca_params = rcgen::CertificateParams::default();
        ca_params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        ca_params.key_usages = vec![
            rcgen::KeyUsagePurpose::KeyCertSign,
            rcgen::KeyUsagePurpose::CrlSign,
        ];
        let ca_key = rcgen::KeyPair::generate().unwrap();
        let ca_cert = ca_params.self_signed(&ca_key).unwrap();
        let ca_pem = ca_cert.pem().into_bytes();

        let mut leaf_params = rcgen::CertificateParams::new(vec!["localhost".to_owned()]).unwrap();
        leaf_params.is_ca = rcgen::IsCa::NoCa;
        let leaf_key = rcgen::KeyPair::generate().unwrap();
        let leaf_cert = leaf_params.signed_by(&leaf_key, &ca_cert, &ca_key).unwrap();

        let server_tls_config = Arc::new(
            rustls::ServerConfig::builder_with_provider(Arc::new(
                rustls::crypto::ring::default_provider(),
            ))
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(
                vec![leaf_cert.der().clone()],
                rustls::pki_types::PrivateKeyDer::Pkcs8(
                    rustls::pki_types::PrivatePkcs8KeyDer::from(leaf_key.serialize_der()),
                ),
            )
            .unwrap(),
        );

        // 1. Bare URL without `sslmode` must default to `PostgresTlsMode::Require` (NOT `Prefer`),
        //    refusing cleartext downgrade with zero startup/password bytes sent after 'N'.
        {
            let (addr_tx, addr_rx) = std::sync::mpsc::channel();
            let server_handle = std::thread::spawn(move || {
                let rt = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .unwrap();
                rt.block_on(async move {
                    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
                    addr_tx.send(listener.local_addr().unwrap()).unwrap();
                    let (mut stream, _) = listener.accept().await.unwrap();
                    let mut ssl_req = [0u8; 8];
                    stream.read_exact(&mut ssl_req).await.unwrap();
                    assert_eq!(ssl_req, PG_SSL_REQUEST);
                    stream.write_all(b"N").await.unwrap();
                    stream.flush().await.unwrap();
                    let mut extra = [0u8; 1];
                    stream.read(&mut extra).await.unwrap_or(0)
                })
            });
            let addr = addr_rx.recv().unwrap();
            let bare_url = format!(
                "postgres://arca_user:secret_pw@localhost:{}/arca_db",
                addr.port()
            );
            let err = PostgresProvider::connect(&bare_url).expect_err(
                "bare URL without sslmode must default to Require and refuse downgrade",
            );
            assert!(matches!(err, ProviderError::Database(_)));
            let post_refusal_bytes = server_handle.join().unwrap();
            assert_eq!(
                post_refusal_bytes, 0,
                "bare URL must not fall back to cleartext Prefer after TLS refusal"
            );
        }

        // 2. Unsupported `sslmode` values (`allow`, `verify-ca`) must fail closed before connecting.
        for bad_url in [
            "postgres://arca_user:secret_pw@localhost:1/arca_db?sslmode=allow",
            "postgres://arca_user:secret_pw@localhost:1/arca_db?sslmode=verify-ca",
            "host=localhost port=1 user=arca_user dbname=arca_db sslmode=allow",
            "host=localhost port=1 user=arca_user dbname=arca_db sslmode=verify-ca",
        ] {
            assert!(
                matches!(
                    PostgresProvider::connect(bad_url),
                    Err(ProviderError::Database(_))
                ),
                "expected Database error for unsupported sslmode in {bad_url}"
            );
        }

        // 3. Both URI `?sslmode=verify-full` and libpq `sslmode=verify-full` must parse and negotiate TLS cleanly.
        {
            let tls_cfg = Arc::clone(&server_tls_config);
            let handshakes = Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let handshakes_srv = Arc::clone(&handshakes);
            let (addr_tx, addr_rx) = std::sync::mpsc::channel();
            let (stop_tx, mut stop_rx) = tokio::sync::oneshot::channel::<()>();

            let server_handle = std::thread::spawn(move || {
                let rt = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .unwrap();
                rt.block_on(async move {
                    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
                    addr_tx.send(listener.local_addr().unwrap()).unwrap();
                    let acceptor = tokio_rustls::TlsAcceptor::from(tls_cfg);
                    let mut tasks = Vec::new();
                    loop {
                        tokio::select! {
                            _ = &mut stop_rx => break,
                            accepted = listener.accept() => {
                                let Ok((mut stream, _)) = accepted else { break };
                                let acceptor = acceptor.clone();
                                let hs = Arc::clone(&handshakes_srv);
                                tasks.push(tokio::spawn(async move {
                                    let mut ssl_req = [0u8; 8];
                                    if stream.read_exact(&mut ssl_req).await.is_err() {
                                        return;
                                    }
                                    assert_eq!(ssl_req, PG_SSL_REQUEST);
                                    stream.write_all(b"S").await.unwrap();
                                    stream.flush().await.unwrap();
                                    hs.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                                    let Ok(mut tls) = acceptor.accept(stream).await else {
                                        return;
                                    };
                                    let mut len_buf = [0u8; 4];
                                    if tls.read_exact(&mut len_buf).await.is_err() {
                                        return;
                                    }
                                    let startup_len = u32::from_be_bytes(len_buf) as usize;
                                    let mut startup_body = vec![0u8; startup_len - 4];
                                    tls.read_exact(&mut startup_body).await.unwrap();
                                    tls.write_all(&[b'R', 0, 0, 0, 8, 0, 0, 0, 0]).await.unwrap();
                                    tls.write_all(&[b'Z', 0, 0, 0, 5, b'I']).await.unwrap();
                                    tls.flush().await.unwrap();
                                    let mut tag = [0u8; 1];
                                    let _ = tls.read_exact(&mut tag).await;
                                }));
                            }
                        }
                    }
                    for t in tasks {
                        let _ = t.await;
                    }
                });
            });

            let addr = addr_rx.recv().unwrap();
            let uri_vf = format!(
                "postgres://arca_user:secret_pw@localhost:{}/arca_db?sslmode=verify-full",
                addr.port()
            );
            let kv_vf = format!(
                "host=localhost port={} user=arca_user password='secret sslmode=disable pw' dbname=arca_db sslmode=verify-full",
                addr.port()
            );

            // `PostgresProvider::connect(&uri_vf)` must parse `sslmode=verify-full` and attempt a real TLS handshake
            // (failing certificate verification against OS/webpki roots for our ephemeral CA, rather than failing URL parse!).
            let connect_err =
                PostgresProvider::connect(&uri_vf).expect_err("untrusted ephemeral CA");
            assert!(matches!(connect_err, ProviderError::Database(_)));
            assert_eq!(
                handshakes.load(std::sync::atomic::Ordering::SeqCst),
                1,
                "URI ?sslmode=verify-full must reach TLS negotiation rather than failing URL parsing"
            );

            // Both URI and libpq `sslmode=verify-full` succeed when paired with `VerifyFull { root_certs_pem }`:
            let p_uri = PostgresProvider::connect_with_tls(
                &uri_vf,
                PostgresTlsMode::VerifyFull {
                    root_certs_pem: ca_pem.clone(),
                },
            )
            .unwrap();
            let p_kv = PostgresProvider::connect_with_tls(
                &kv_vf,
                PostgresTlsMode::VerifyFull {
                    root_certs_pem: ca_pem,
                },
            )
            .unwrap();
            assert_eq!(handshakes.load(std::sync::atomic::Ordering::SeqCst), 3);
            drop(p_uri);
            drop(p_kv);
            let _ = stop_tx.send(());
            server_handle.join().unwrap();
        }
    }

    #[test]
    fn any_provider_delegates_full_durable_store_contract() {
        let root = temp_provider_dir("any-provider");
        let variants = [
            AnyProvider::Memory(MemoryProvider::default()),
            AnyProvider::FileSystem(FileSystemProvider::open(&root).unwrap()),
        ];
        for (idx, provider) in variants.iter().enumerate() {
            let document_id = document(110 + idx as u8);
            let scope_id = scope(115 + idx as u8);
            let actor_id = actor(120 + idx as u8);
            let c1 = change_bytes(document_id, scope_id, actor_id, 1, Vec::new(), "c1");
            let c1_id = change_id(&c1);
            let c2 = change_bytes(document_id, scope_id, actor_id, 2, vec![c1_id], "c2");
            let c2_record = Arc::new(ChangeRecord::decode(&c2).unwrap());
            let c2_id = c2_record.id();

            assert!(provider.health_check().unwrap().healthy);
            let r1 = provider
                .append_batch(document_id, scope_id, std::slice::from_ref(&c1))
                .unwrap();
            assert_eq!(r1.inserted_ids, vec![c1_id]);
            let r2 = provider
                .append_validated_batch(document_id, scope_id, std::slice::from_ref(&c2_record))
                .unwrap();
            assert_eq!(r2.inserted_ids, vec![c2_id]);
            assert_eq!(
                provider
                    .load_actor_range(document_id, scope_id, actor_id, 1, 2)
                    .unwrap()
                    .records
                    .len(),
                2
            );
            assert_eq!(
                provider
                    .load_by_ids(document_id, scope_id, &[c1_id, c2_id])
                    .unwrap()
                    .len(),
                2
            );
            assert_eq!(
                provider
                    .load_after_cursor(document_id, scope_id, Some(1), 10)
                    .unwrap()
                    .records
                    .len(),
                1
            );
            assert_eq!(
                provider
                    .latest_snapshot_generation(document_id, scope_id)
                    .unwrap(),
                None
            );
            let snap = snapshot_record(1, Vec::new());
            assert!(provider
                .compare_and_swap_snapshot(document_id, scope_id, 0, snap.clone())
                .unwrap());
            assert_eq!(
                provider
                    .latest_snapshot_generation(document_id, scope_id)
                    .unwrap(),
                Some(1)
            );
            assert_eq!(
                provider
                    .read_latest_snapshot(document_id, scope_id)
                    .unwrap()
                    .unwrap(),
                snap
            );
            assert_eq!(provider.list_scopes(document_id).unwrap(), vec![scope_id]);
        }
        let _ = fs::remove_dir_all(root);
    }

    fn sample_predecessor_record(
        document_id: DocumentId,
        scope_id: ScopeId,
        pred_doc: DocumentId,
        pred_scope: ScopeId,
        hash_byte: u8,
    ) -> ScopePredecessorRecord {
        ScopePredecessorRecord {
            document_id,
            scope_id,
            predecessor_document_id: pred_doc,
            predecessor_scope_id: pred_scope,
            predecessor_state_hash: collab_types::KernelStateHash::from_bytes([hash_byte; 32]),
            predecessor_heads: BTreeSet::from([
                ChangeId::from_bytes([1; 32]),
                ChangeId::from_bytes([2; 32]),
            ]),
        }
    }

    fn sample_seal_record(
        document_id: DocumentId,
        scope_id: ScopeId,
        succ_doc: DocumentId,
        succ_scope: ScopeId,
        sealed_ingest_cursor: u64,
        hash_byte: u8,
    ) -> ScopeSealRecord {
        ScopeSealRecord {
            document_id,
            scope_id,
            sealed_state_hash: collab_types::KernelStateHash::from_bytes([hash_byte; 32]),
            sealed_heads: BTreeSet::from([
                ChangeId::from_bytes([3; 32]),
                ChangeId::from_bytes([4; 32]),
            ]),
            sealed_ingest_cursor,
            successor_document_id: succ_doc,
            successor_scope_id: succ_scope,
        }
    }

    fn assert_provider_lineage_and_sealing_contract<P: DurableDocumentStore>(
        provider: &P,
        tag: u8,
    ) {
        let doc_a = document(tag);
        let scope_a = scope(tag.wrapping_add(1));
        let doc_b = document(tag.wrapping_add(2));
        let scope_b = scope(tag.wrapping_add(3));
        let scope_c = scope(tag.wrapping_add(4));
        let scope_d = scope(tag.wrapping_add(5));
        let scope_e = scope(tag.wrapping_add(6));
        let actor_id = actor(tag.wrapping_add(7));

        // 1. Absent scope read returns empty ScopeLineage and creates zero phantom scopes.
        assert_eq!(
            provider.read_scope_lineage(doc_a, scope_a).unwrap(),
            ScopeLineage {
                predecessor: None,
                seal: None,
            }
        );
        assert!(provider.list_scopes(doc_a).unwrap().is_empty());

        // 2. Self-link rejected for both predecessor and seal without creating phantom scopes.
        assert_eq!(
            provider.record_scope_predecessor(sample_predecessor_record(
                doc_a, scope_a, doc_a, scope_a, 0x11
            )),
            Err(ProviderError::InvalidLineageTarget)
        );
        assert_eq!(
            provider.seal_scope(sample_seal_record(doc_a, scope_a, doc_a, scope_a, 0, 0x22)),
            Err(ProviderError::InvalidLineageTarget)
        );
        assert!(provider.list_scopes(doc_a).unwrap().is_empty());

        // 3. Mismatched cursor on absent scope fails with SealCursorMismatch and zero phantom scopes.
        assert_eq!(
            provider.seal_scope(sample_seal_record(doc_a, scope_a, doc_b, scope_b, 1, 0x22)),
            Err(ProviderError::SealCursorMismatch {
                expected: 1,
                actual: 0,
            })
        );
        assert!(provider.list_scopes(doc_a).unwrap().is_empty());

        // 4. Predecessor recording on empty successor scope + idempotent repeat + conflict refusal.
        let pred = sample_predecessor_record(doc_b, scope_b, doc_a, scope_a, 0x33);
        provider.record_scope_predecessor(pred.clone()).unwrap();
        provider.record_scope_predecessor(pred.clone()).unwrap();
        assert_eq!(
            pred.to_predecessor_link(),
            collab_types::PredecessorLink {
                predecessor_document_id: doc_a,
                predecessor_scope_id: scope_a,
                predecessor_state_hash: collab_types::KernelStateHash::from_bytes([0x33; 32]),
                predecessor_heads: pred.predecessor_heads.clone(),
            }
        );
        assert_eq!(
            provider.read_scope_lineage(doc_b, scope_b).unwrap(),
            ScopeLineage {
                predecessor: Some(pred.clone()),
                seal: None,
            }
        );
        assert_eq!(provider.list_scopes(doc_b).unwrap(), vec![scope_b]);

        let conflicting_pred = sample_predecessor_record(doc_b, scope_b, doc_a, scope_a, 0x44);
        assert_eq!(
            provider.record_scope_predecessor(conflicting_pred),
            Err(ProviderError::PredecessorAlreadyRecorded(Box::new(
                pred.clone()
            )))
        );

        // 5. NonEmptySuccessorScope when scope already has changes, snapshots, or a seal.
        let c1 = change_bytes(doc_a, scope_c, actor_id, 1, Vec::new(), "c1");
        provider
            .append_batch(doc_a, scope_c, std::slice::from_ref(&c1))
            .unwrap();
        assert_eq!(
            provider.record_scope_predecessor(sample_predecessor_record(
                doc_a, scope_c, doc_b, scope_b, 0x55
            )),
            Err(ProviderError::NonEmptySuccessorScope)
        );

        let snap0 = snapshot_record(1, Vec::new());
        assert!(provider
            .compare_and_swap_snapshot(doc_a, scope_d, 0, snap0)
            .unwrap());
        assert_eq!(
            provider.record_scope_predecessor(sample_predecessor_record(
                doc_a, scope_d, doc_b, scope_b, 0x55
            )),
            Err(ProviderError::NonEmptySuccessorScope)
        );

        provider
            .seal_scope(sample_seal_record(doc_a, scope_e, doc_b, scope_b, 0, 0x66))
            .unwrap();
        assert_eq!(
            provider.record_scope_predecessor(sample_predecessor_record(
                doc_a, scope_e, doc_b, scope_b, 0x55
            )),
            Err(ProviderError::NonEmptySuccessorScope)
        );

        // 6. Populate doc_a/scope_a with 2 changes, verify cursor mismatch, seal at cursor 2,
        //    idempotent repeat, conflicting seal refusal, append refusal, and snapshot CAS boundary.
        let a1 = change_bytes(doc_a, scope_a, actor_id, 1, Vec::new(), "a1");
        let a1_id = change_id(&a1);
        let a2 = change_bytes(doc_a, scope_a, actor_id, 2, vec![a1_id], "a2");
        let a2_rec = Arc::new(ChangeRecord::decode(&a2).unwrap());
        let a2_id = a2_rec.id();
        let r_a = provider
            .append_batch(doc_a, scope_a, &[a1.clone(), a2.clone()])
            .unwrap();
        assert_eq!(r_a.next_cursor, 2);

        assert_eq!(
            provider.seal_scope(sample_seal_record(doc_a, scope_a, doc_b, scope_b, 1, 0x77)),
            Err(ProviderError::SealCursorMismatch {
                expected: 1,
                actual: 2,
            })
        );

        let seal = sample_seal_record(doc_a, scope_a, doc_b, scope_b, 2, 0x77);
        provider.seal_scope(seal.clone()).unwrap();
        provider.seal_scope(seal.clone()).unwrap();
        assert_eq!(
            seal.to_document_seal(),
            collab_types::DocumentSeal {
                successor_document_id: doc_b,
                successor_scope_id: scope_b,
                sealed_state_hash: collab_types::KernelStateHash::from_bytes([0x77; 32]),
                sealed_heads: seal.sealed_heads.clone(),
            }
        );
        assert_eq!(
            provider.read_scope_lineage(doc_a, scope_a).unwrap(),
            ScopeLineage {
                predecessor: None,
                seal: Some(seal.clone()),
            }
        );

        let conflicting_seal = sample_seal_record(doc_a, scope_a, doc_b, scope_c, 2, 0x77);
        assert_eq!(
            provider.seal_scope(conflicting_seal),
            Err(ProviderError::ScopeAlreadySealed(Box::new(seal.clone())))
        );

        // Appends (new, duplicate, and empty) must all fail with ScopeSealed without advancing cursors.
        let a3 = change_bytes(doc_a, scope_a, actor_id, 3, vec![a2_id], "a3");
        let a3_rec = Arc::new(ChangeRecord::decode(&a3).unwrap());
        assert_eq!(
            provider.append_batch(doc_a, scope_a, std::slice::from_ref(&a3)),
            Err(ProviderError::ScopeSealed(Box::new(seal.clone())))
        );
        assert_eq!(
            provider.append_batch(doc_a, scope_a, std::slice::from_ref(&a1)),
            Err(ProviderError::ScopeSealed(Box::new(seal.clone())))
        );
        assert_eq!(
            provider.append_batch(doc_a, scope_a, &[]),
            Err(ProviderError::ScopeSealed(Box::new(seal.clone())))
        );
        assert_eq!(
            provider.append_validated_batch(doc_a, scope_a, std::slice::from_ref(&a3_rec)),
            Err(ProviderError::ScopeSealed(Box::new(seal.clone())))
        );
        assert_eq!(
            provider.append_validated_batch(doc_a, scope_a, std::slice::from_ref(&a2_rec)),
            Err(ProviderError::ScopeSealed(Box::new(seal.clone())))
        );
        assert_eq!(
            provider.append_validated_batch(doc_a, scope_a, &[]),
            Err(ProviderError::ScopeSealed(Box::new(seal.clone())))
        );
        assert_eq!(
            provider
                .load_after_cursor(doc_a, scope_a, None, 10)
                .unwrap()
                .records
                .len(),
            2
        );

        // Snapshot CAS at <= sealed_ingest_cursor succeeds; > sealed_ingest_cursor fails with ScopeSealed.
        let mut snap_at_1 = snapshot_record(1, Vec::new());
        snap_at_1.ingest_cursor = 1;
        assert!(provider
            .compare_and_swap_snapshot(doc_a, scope_a, 0, snap_at_1)
            .unwrap());

        let mut snap_at_2 = snapshot_record(2, Vec::new());
        snap_at_2.ingest_cursor = 2;
        assert!(provider
            .compare_and_swap_snapshot(doc_a, scope_a, 1, snap_at_2)
            .unwrap());

        let mut snap_at_3 = snapshot_record(3, Vec::new());
        snap_at_3.ingest_cursor = 3;
        assert_eq!(
            provider.compare_and_swap_snapshot(doc_a, scope_a, 2, snap_at_3),
            Err(ProviderError::ScopeSealed(Box::new(seal)))
        );
    }

    #[test]
    fn memory_and_any_provider_enforce_scope_lineage_and_sealing() {
        let mem = MemoryProvider::default();
        assert_provider_lineage_and_sealing_contract(&mem, 10);

        let any_mem = AnyProvider::Memory(MemoryProvider::default());
        assert_provider_lineage_and_sealing_contract(&any_mem, 30);
    }

    #[test]
    fn filesystem_provider_persists_checksummed_lineage_recovers_and_rejects_tampering() {
        let root = temp_provider_dir("fs-lineage-seal");
        let fs_provider = FileSystemProvider::open(&root).unwrap();

        // Zero phantom directory checks on absent read and failed seal.
        let phantom_doc = document(60);
        let phantom_scope = scope(61);
        let target_doc = document(62);
        let target_scope = scope(63);
        assert_eq!(
            fs_provider
                .read_scope_lineage(phantom_doc, phantom_scope)
                .unwrap(),
            ScopeLineage::default()
        );
        assert!(!root.join(phantom_doc.to_hex()).exists());
        assert_eq!(
            fs_provider.seal_scope(sample_seal_record(
                phantom_doc,
                phantom_scope,
                target_doc,
                target_scope,
                4,
                0x88,
            )),
            Err(ProviderError::SealCursorMismatch {
                expected: 4,
                actual: 0,
            })
        );
        assert!(!root.join(phantom_doc.to_hex()).exists());

        assert_provider_lineage_and_sealing_contract(&fs_provider, 70);

        // Reopen FileSystemProvider and verify recovery of both predecessor.meta and seal.meta,
        // including snapshot CAS enforcement BEFORE accepted.log hydration.
        drop(fs_provider);
        let doc_a = document(70);
        let scope_a = scope(71);
        let doc_b = document(72);
        let scope_b = scope(73);
        let reopened = FileSystemProvider::open(&root).unwrap();

        let mut over_cursor_snap = snapshot_record(3, Vec::new());
        over_cursor_snap.ingest_cursor = 3;
        assert!(matches!(
            reopened.compare_and_swap_snapshot(doc_a, scope_a, 2, over_cursor_snap),
            Err(ProviderError::ScopeSealed(_))
        ));

        let lineage_a = reopened.read_scope_lineage(doc_a, scope_a).unwrap();
        assert!(lineage_a.predecessor.is_none());
        assert_eq!(lineage_a.seal.as_ref().unwrap().sealed_ingest_cursor, 2);
        assert_eq!(
            lineage_a.seal.as_ref().unwrap().successor_document_id,
            doc_b
        );

        let lineage_b = reopened.read_scope_lineage(doc_b, scope_b).unwrap();
        assert_eq!(
            lineage_b
                .predecessor
                .as_ref()
                .unwrap()
                .predecessor_document_id,
            doc_a
        );
        assert!(lineage_b.seal.is_none());
        assert!(reopened.list_scopes(doc_b).unwrap().contains(&scope_b));
        drop(reopened);

        // Tamper seal.meta byte -> CorruptStore on reopen.
        let seal_meta = root
            .join(doc_a.to_hex())
            .join(scope_a.to_hex())
            .join("seal.meta");
        assert!(seal_meta.exists());
        let mut raw_seal = fs::read(&seal_meta).unwrap();
        let last = raw_seal.len() - 1;
        raw_seal[last] ^= 0x01;
        fs::write(&seal_meta, &raw_seal).unwrap();
        let tampered_seal = FileSystemProvider::open(&root).unwrap();
        assert!(matches!(
            tampered_seal.read_scope_lineage(doc_a, scope_a),
            Err(ProviderError::CorruptStore(_))
        ));
        drop(tampered_seal);

        // Tamper predecessor.meta checksum byte -> CorruptStore on reopen.
        let pred_meta = root
            .join(doc_b.to_hex())
            .join(scope_b.to_hex())
            .join("predecessor.meta");
        assert!(pred_meta.exists());
        let mut raw_pred = fs::read(&pred_meta).unwrap();
        raw_pred[0] ^= 0x80;
        fs::write(&pred_meta, &raw_pred).unwrap();
        let tampered_pred = FileSystemProvider::open(&root).unwrap();
        assert!(matches!(
            tampered_pred.read_scope_lineage(doc_b, scope_b),
            Err(ProviderError::CorruptStore(_))
        ));
        drop(tampered_pred);

        let _ = fs::remove_dir_all(root);
    }

    #[cfg(feature = "postgres")]
    #[test]
    fn postgres_schema_defines_lineage_and_seal_tables_and_optional_live_contract() {
        let ddl = PostgresProvider::schema_sql();
        assert!(ddl.contains("CREATE TABLE IF NOT EXISTS arca_scope_predecessors"));
        assert!(ddl.contains("CREATE TABLE IF NOT EXISTS arca_sealed_scopes"));
        assert!(ddl.contains(
            "sealed_ingest_cursor BYTEA NOT NULL CHECK (octet_length(sealed_ingest_cursor) = 8)"
        ));

        if let Ok(database_url) = std::env::var("ARCANINE_TEST_DATABASE_URL") {
            let provider = PostgresProvider::connect(&database_url).unwrap();
            provider.install_schema().unwrap();
            let base = (SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .subsec_nanos() as u8)
                .wrapping_add(140);
            assert_provider_lineage_and_sealing_contract(&provider, base);
        }
    }

    #[cfg(feature = "postgres")]
    mod postgres_mock_tests {
        use super::*;

        #[derive(Debug, Clone)]
        struct RecordedParse {
            name: String,
            sql: String,
        }

        #[derive(Debug, Default)]
        struct MockPgWireLog {
            simple_queries: Vec<String>,
            parses: Vec<RecordedParse>,
            close_count: usize,
            sync_count: usize,
        }

        type MockPgChangeRow = (Vec<u8>, Vec<u8>, Vec<u8>, Vec<u8>, Vec<u8>, Vec<u8>, i64);
        type MockPgSealRow = (Vec<u8>, Vec<u8>, Vec<u8>, Vec<u8>, Vec<u8>);

        #[derive(Debug, Default)]
        struct MockPgState {
            next_cursor: i64,
            changes: Vec<MockPgChangeRow>,
            sealed: Option<MockPgSealRow>,
            in_tx: bool,
            tx_snapshot_changes: Option<Vec<MockPgChangeRow>>,
            drop_next_on_query: bool,
        }

        fn pg_frame(tag: u8, payload: &[u8]) -> Vec<u8> {
            let len = (payload.len() + 4) as u32;
            let mut out = Vec::with_capacity(1 + 4 + payload.len());
            out.push(tag);
            out.extend_from_slice(&len.to_be_bytes());
            out.extend_from_slice(payload);
            out
        }

        fn pg_row_desc(cols: &[(&str, u32)]) -> Vec<u8> {
            let mut payload = Vec::new();
            payload.extend_from_slice(&(cols.len() as u16).to_be_bytes());
            for (name, oid) in cols {
                payload.extend_from_slice(name.as_bytes());
                payload.push(0);
                payload.extend_from_slice(&0u32.to_be_bytes()); // table oid
                payload.extend_from_slice(&0i16.to_be_bytes()); // column attr
                payload.extend_from_slice(&oid.to_be_bytes()); // type oid
                payload.extend_from_slice(&(-1i16).to_be_bytes()); // type size
                payload.extend_from_slice(&(-1i32).to_be_bytes()); // type mod
                payload.extend_from_slice(&1i16.to_be_bytes()); // binary format
            }
            pg_frame(b'T', &payload)
        }

        fn pg_param_desc(oids: &[u32]) -> Vec<u8> {
            let mut payload = Vec::new();
            payload.extend_from_slice(&(oids.len() as u16).to_be_bytes());
            for oid in oids {
                payload.extend_from_slice(&oid.to_be_bytes());
            }
            pg_frame(b't', &payload)
        }

        fn pg_data_row(cols: &[Option<Vec<u8>>]) -> Vec<u8> {
            let mut payload = Vec::new();
            payload.extend_from_slice(&(cols.len() as u16).to_be_bytes());
            for col in cols {
                match col {
                    None => payload.extend_from_slice(&(-1i32).to_be_bytes()),
                    Some(bytes) => {
                        payload.extend_from_slice(&(bytes.len() as i32).to_be_bytes());
                        payload.extend_from_slice(bytes);
                    }
                }
            }
            pg_frame(b'D', &payload)
        }

        fn pg_command_complete(tag: &str) -> Vec<u8> {
            let mut payload = tag.as_bytes().to_vec();
            payload.push(0);
            pg_frame(b'C', &payload)
        }

        fn pg_ready(status: u8) -> Vec<u8> {
            pg_frame(b'Z', &[status])
        }

        fn parse_cstr(buf: &[u8], pos: &mut usize) -> String {
            let start = *pos;
            while *pos < buf.len() && buf[*pos] != 0 {
                *pos += 1;
            }
            let s = String::from_utf8_lossy(&buf[start..*pos]).into_owned();
            if *pos < buf.len() {
                *pos += 1;
            }
            s
        }

        fn spawn_mock_pg_server(
            state: Arc<Mutex<MockPgState>>,
            log: Arc<Mutex<MockPgWireLog>>,
        ) -> (
            std::net::SocketAddr,
            tokio::sync::oneshot::Sender<()>,
            std::thread::JoinHandle<()>,
        ) {
            use tokio::io::{AsyncReadExt, AsyncWriteExt};

            const OID_BYTEA: u32 = 17;
            const OID_INT8: u32 = 20;
            const OID_INT4: u32 = 23;
            const OID_TEXT: u32 = 25;
            const OID_VOID: u32 = 2278;

            let (addr_tx, addr_rx) = std::sync::mpsc::channel();
            let (stop_tx, mut stop_rx) = tokio::sync::oneshot::channel::<()>();
            let handle = std::thread::spawn(move || {
                let rt = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .unwrap();
                rt.block_on(async move {
                let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
                addr_tx.send(listener.local_addr().unwrap()).unwrap();
                let mut tasks = Vec::new();
                loop {
                    tokio::select! {
                        _ = &mut stop_rx => break,
                        accepted = listener.accept() => {
                            let Ok((mut stream, _)) = accepted else { break };
                            let state = Arc::clone(&state);
                            let log = Arc::clone(&log);
                            tasks.push(tokio::spawn(async move {
                                let mut len_buf = [0u8; 4];
                                if stream.read_exact(&mut len_buf).await.is_err() {
                                    return;
                                }
                                let startup_len = u32::from_be_bytes(len_buf) as usize;
                                let mut startup_body = vec![0u8; startup_len - 4];
                                if stream.read_exact(&mut startup_body).await.is_err() {
                                    return;
                                }
                                let _ = stream.write_all(&[b'R', 0, 0, 0, 8, 0, 0, 0, 0]).await;
                                let _ = stream.write_all(&pg_ready(b'I')).await;
                                let _ = stream.flush().await;

                                let mut prepared: BTreeMap<String, (String, Vec<u32>)> =
                                    BTreeMap::new();
                                let mut last_bound_stmt = String::new();
                                let mut last_bound_params: Vec<Option<Vec<u8>>> = Vec::new();
                                let mut out_buf: Vec<u8> = Vec::new();

                                loop {
                                    let mut tag = [0u8; 1];
                                    if stream.read_exact(&mut tag).await.is_err() {
                                        break;
                                    }
                                    let mut mlen_buf = [0u8; 4];
                                    if stream.read_exact(&mut mlen_buf).await.is_err() {
                                        break;
                                    }
                                    let mlen = u32::from_be_bytes(mlen_buf) as usize;
                                    let mut body = vec![0u8; mlen - 4];
                                    if stream.read_exact(&mut body).await.is_err() {
                                        break;
                                    }

                                    if state.lock().unwrap().drop_next_on_query
                                        && matches!(tag[0], b'Q' | b'P')
                                    {
                                        // Simulate abrupt server disconnect.
                                        break;
                                    }

                                    match tag[0] {
                                        b'Q' => {
                                            let sql = String::from_utf8_lossy(
                                                body.strip_suffix(&[0]).unwrap_or(&body),
                                            )
                                            .into_owned();
                                            log.lock().unwrap().simple_queries.push(sql.clone());
                                            let (cmd_tag, ready_status) = {
                                                let mut st = state.lock().unwrap();
                                                let upper = sql.trim().to_ascii_uppercase();
                                                if upper.starts_with("START TRANSACTION")
                                                    || upper.starts_with("BEGIN")
                                                {
                                                    st.in_tx = true;
                                                    st.tx_snapshot_changes =
                                                        Some(st.changes.clone());
                                                    ("BEGIN", b'T')
                                                } else if upper.starts_with("COMMIT") {
                                                    st.in_tx = false;
                                                    st.tx_snapshot_changes = None;
                                                    ("COMMIT", b'I')
                                                } else if upper.starts_with("ROLLBACK") {
                                                    if let Some(snap) =
                                                        st.tx_snapshot_changes.take()
                                                    {
                                                        st.changes = snap;
                                                    }
                                                    st.in_tx = false;
                                                    ("ROLLBACK", b'I')
                                                } else {
                                                    let ready = if st.in_tx { b'T' } else { b'I' };
                                                    ("OK", ready)
                                                }
                                            };
                                            let _ = stream
                                                .write_all(&pg_command_complete(cmd_tag))
                                                .await;
                                            let _ = stream.write_all(&pg_ready(ready_status)).await;
                                            let _ = stream.flush().await;
                                        }
                                        b'P' => {
                                            let mut pos = 0usize;
                                            let name = parse_cstr(&body, &mut pos);
                                            let sql = parse_cstr(&body, &mut pos);
                                            let n_oids = u16::from_be_bytes([
                                                body[pos],
                                                body[pos + 1],
                                            ]) as usize;
                                            pos += 2;
                                            let mut oids = Vec::with_capacity(n_oids);
                                            for _ in 0..n_oids {
                                                oids.push(u32::from_be_bytes([
                                                    body[pos],
                                                    body[pos + 1],
                                                    body[pos + 2],
                                                    body[pos + 3],
                                                ]));
                                                pos += 4;
                                            }
                                            log.lock().unwrap().parses.push(RecordedParse {
                                                name: name.clone(),
                                                sql: sql.clone(),
                                            });
                                            prepared.insert(name, (sql, oids));
                                            out_buf.extend_from_slice(&pg_frame(b'1', &[]));
                                        }
                                        b'B' => {
                                            let mut pos = 0usize;
                                            let _portal = parse_cstr(&body, &mut pos);
                                            let stmt_name = parse_cstr(&body, &mut pos);
                                            let n_fmts = u16::from_be_bytes([
                                                body[pos],
                                                body[pos + 1],
                                            ]) as usize;
                                            pos += 2 + n_fmts * 2;
                                            let n_params = u16::from_be_bytes([
                                                body[pos],
                                                body[pos + 1],
                                            ]) as usize;
                                            pos += 2;
                                            let mut params = Vec::with_capacity(n_params);
                                            for _ in 0..n_params {
                                                let plen = i32::from_be_bytes([
                                                    body[pos],
                                                    body[pos + 1],
                                                    body[pos + 2],
                                                    body[pos + 3],
                                                ]);
                                                pos += 4;
                                                if plen < 0 {
                                                    params.push(None);
                                                } else {
                                                    let plen = plen as usize;
                                                    params.push(Some(
                                                        body[pos..pos + plen].to_vec(),
                                                    ));
                                                    pos += plen;
                                                }
                                            }
                                            last_bound_stmt = stmt_name;
                                            last_bound_params = params;
                                            out_buf.extend_from_slice(&pg_frame(b'2', &[]));
                                        }
                                        b'D' => {
                                            let mut pos = 1usize; // skip 'S'/'P'
                                            let name = parse_cstr(&body, &mut pos);
                                            let (sql, mut oids) = prepared
                                                .get(&name)
                                                .cloned()
                                                .unwrap_or_default();
                                            if oids.is_empty() {
                                                if sql.contains("pg_advisory_xact_lock") {
                                                    oids = vec![OID_TEXT];
                                                } else if sql.contains("arca_sealed_scopes")
                                                    || sql.contains("MAX(ingest_cursor)")
                                                {
                                                    oids = vec![OID_BYTEA, OID_BYTEA];
                                                } else if sql.starts_with("INSERT INTO arca_changes")
                                                {
                                                    let max_param = sql
                                                        .split('$')
                                                        .skip(1)
                                                        .filter_map(|s| {
                                                            let digits: String = s
                                                                .chars()
                                                                .take_while(|c| c.is_ascii_digit())
                                                                .collect();
                                                            digits.parse::<usize>().ok()
                                                        })
                                                        .max()
                                                        .unwrap_or(0);
                                                    oids = vec![OID_BYTEA; max_param];
                                                } else if sql.contains("WHERE document_id = $1 AND scope_id = $2 AND change_id = $3")
                                                {
                                                    oids = vec![OID_BYTEA, OID_BYTEA, OID_BYTEA];
                                                } else if sql.contains("actor_sequence = $4") {
                                                    oids = vec![
                                                        OID_BYTEA, OID_BYTEA, OID_BYTEA, OID_BYTEA,
                                                    ];
                                                }
                                            }
                                            out_buf.extend_from_slice(&pg_param_desc(&oids));
                                            if sql.trim() == "SELECT 1" {
                                                out_buf.extend_from_slice(&pg_row_desc(&[(
                                                    "?column?",
                                                    OID_INT4,
                                                )]));
                                            } else if sql.contains("pg_advisory_xact_lock") {
                                                out_buf.extend_from_slice(&pg_row_desc(&[(
                                                    "pg_advisory_xact_lock",
                                                    OID_VOID,
                                                )]));
                                            } else if sql.contains("MAX(ingest_cursor)")
                                                && sql.contains("arca_sealed_scopes")
                                            {
                                                out_buf.extend_from_slice(&pg_row_desc(&[
                                                    ("coalesce", OID_INT8),
                                                    ("sealed_state_hash", OID_BYTEA),
                                                    ("sealed_heads", OID_BYTEA),
                                                    ("sealed_ingest_cursor", OID_BYTEA),
                                                    ("successor_document_id", OID_BYTEA),
                                                    ("successor_scope_id", OID_BYTEA),
                                                ]));
                                            } else if sql.contains("arca_sealed_scopes") {
                                                out_buf.extend_from_slice(&pg_row_desc(&[
                                                    ("sealed_state_hash", OID_BYTEA),
                                                    ("sealed_heads", OID_BYTEA),
                                                    ("sealed_ingest_cursor", OID_BYTEA),
                                                    ("successor_document_id", OID_BYTEA),
                                                    ("successor_scope_id", OID_BYTEA),
                                                ]));
                                            } else if sql.contains("MAX(ingest_cursor)") {
                                                out_buf.extend_from_slice(&pg_row_desc(&[(
                                                    "coalesce",
                                                    OID_INT8,
                                                )]));
                                            } else if sql.starts_with("INSERT INTO arca_changes") {
                                                out_buf.extend_from_slice(&pg_row_desc(&[
                                                    ("change_id", OID_BYTEA),
                                                    ("ingest_cursor", OID_INT8),
                                                ]));
                                            } else if sql.contains(
                                                "SELECT document_id, scope_id, change_id, actor_id, actor_sequence, canonical_bytes, ingest_cursor",
                                            ) {
                                                out_buf.extend_from_slice(&pg_row_desc(&[
                                                    ("document_id", OID_BYTEA),
                                                    ("scope_id", OID_BYTEA),
                                                    ("change_id", OID_BYTEA),
                                                    ("actor_id", OID_BYTEA),
                                                    ("actor_sequence", OID_BYTEA),
                                                    ("canonical_bytes", OID_BYTEA),
                                                    ("ingest_cursor", OID_INT8),
                                                ]));
                                            } else if sql.contains("SELECT change_id FROM arca_changes") {
                                                out_buf.extend_from_slice(&pg_row_desc(&[(
                                                    "change_id",
                                                    OID_BYTEA,
                                                )]));
                                            } else {
                                                out_buf.extend_from_slice(&pg_frame(b'n', &[]));
                                            }
                                        }
                                        b'E' => {
                                            let (sql, _) = prepared
                                                .get(&last_bound_stmt)
                                                .cloned()
                                                .unwrap_or_default();
                                            let mut st = state.lock().unwrap();
                                            if sql.trim() == "SELECT 1" {
                                                out_buf.extend_from_slice(&pg_data_row(&[Some(
                                                    1i32.to_be_bytes().to_vec(),
                                                )]));
                                                out_buf.extend_from_slice(&pg_command_complete(
                                                    "SELECT 1",
                                                ));
                                            } else if sql.contains("pg_advisory_xact_lock") {
                                                out_buf.extend_from_slice(&pg_data_row(&[Some(
                                                    Vec::new(),
                                                )]));
                                                out_buf.extend_from_slice(&pg_command_complete(
                                                    "SELECT 1",
                                                ));
                                            } else if sql.contains("MAX(ingest_cursor)")
                                                && sql.contains("arca_sealed_scopes")
                                            {
                                                let doc = last_bound_params[0]
                                                    .clone()
                                                    .unwrap_or_default();
                                                let scp = last_bound_params[1]
                                                    .clone()
                                                    .unwrap_or_default();
                                                let max_c = st
                                                    .changes
                                                    .iter()
                                                    .filter(|r| r.0 == doc && r.1 == scp)
                                                    .map(|r| r.6)
                                                    .max()
                                                    .unwrap_or(0);
                                                let row = match &st.sealed {
                                                    Some((h, heads, cur, sdoc, sscp)) => {
                                                        pg_data_row(&[
                                                            Some(max_c.to_be_bytes().to_vec()),
                                                            Some(h.clone()),
                                                            Some(heads.clone()),
                                                            Some(cur.clone()),
                                                            Some(sdoc.clone()),
                                                            Some(sscp.clone()),
                                                        ])
                                                    }
                                                    None => pg_data_row(&[
                                                        Some(max_c.to_be_bytes().to_vec()),
                                                        None,
                                                        None,
                                                        None,
                                                        None,
                                                        None,
                                                    ]),
                                                };
                                                out_buf.extend_from_slice(&row);
                                                out_buf.extend_from_slice(&pg_command_complete(
                                                    "SELECT 1",
                                                ));
                                            } else if sql.contains("arca_sealed_scopes") {
                                                if let Some((h, heads, cur, sdoc, sscp)) =
                                                    &st.sealed
                                                {
                                                    out_buf.extend_from_slice(&pg_data_row(&[
                                                        Some(h.clone()),
                                                        Some(heads.clone()),
                                                        Some(cur.clone()),
                                                        Some(sdoc.clone()),
                                                        Some(sscp.clone()),
                                                    ]));
                                                    out_buf.extend_from_slice(
                                                        &pg_command_complete("SELECT 1"),
                                                    );
                                                } else {
                                                    out_buf.extend_from_slice(
                                                        &pg_command_complete("SELECT 0"),
                                                    );
                                                }
                                            } else if sql.contains("MAX(ingest_cursor)") {
                                                let doc = last_bound_params[0]
                                                    .clone()
                                                    .unwrap_or_default();
                                                let scp = last_bound_params[1]
                                                    .clone()
                                                    .unwrap_or_default();
                                                let max_c = st
                                                    .changes
                                                    .iter()
                                                    .filter(|r| r.0 == doc && r.1 == scp)
                                                    .map(|r| r.6)
                                                    .max()
                                                    .unwrap_or(0);
                                                out_buf.extend_from_slice(&pg_data_row(&[Some(
                                                    max_c.to_be_bytes().to_vec(),
                                                )]));
                                                out_buf.extend_from_slice(&pg_command_complete(
                                                    "SELECT 1",
                                                ));
                                            } else if sql.starts_with("INSERT INTO arca_changes") {
                                                let doc = last_bound_params[0]
                                                    .clone()
                                                    .unwrap_or_default();
                                                let scp = last_bound_params[1]
                                                    .clone()
                                                    .unwrap_or_default();
                                                let n_rows = (last_bound_params.len() - 2) / 4;
                                                let mut inserted_count = 0usize;
                                                for idx in 0..n_rows {
                                                    let base = 2 + idx * 4;
                                                    let cid = last_bound_params[base]
                                                        .clone()
                                                        .unwrap_or_default();
                                                    let aid = last_bound_params[base + 1]
                                                        .clone()
                                                        .unwrap_or_default();
                                                    let seq = last_bound_params[base + 2]
                                                        .clone()
                                                        .unwrap_or_default();
                                                    let bytes = last_bound_params[base + 3]
                                                        .clone()
                                                        .unwrap_or_default();
                                                    let conflict = st.changes.iter().any(|r| {
                                                        r.0 == doc
                                                            && r.1 == scp
                                                            && (r.2 == cid
                                                                || (r.3 == aid && r.4 == seq))
                                                    });
                                                    if !conflict {
                                                        st.next_cursor += 1;
                                                        let cursor = st.next_cursor;
                                                        st.changes.push((
                                                            doc.clone(),
                                                            scp.clone(),
                                                            cid.clone(),
                                                            aid,
                                                            seq,
                                                            bytes,
                                                            cursor,
                                                        ));
                                                        out_buf.extend_from_slice(&pg_data_row(&[
                                                            Some(cid),
                                                            Some(cursor.to_be_bytes().to_vec()),
                                                        ]));
                                                        inserted_count += 1;
                                                    }
                                                }
                                                out_buf.extend_from_slice(&pg_command_complete(
                                                    &format!("INSERT 0 {inserted_count}"),
                                                ));
                                            } else if sql.contains(
                                                "WHERE document_id = $1 AND scope_id = $2 AND change_id = $3",
                                            ) {
                                                let doc = last_bound_params[0]
                                                    .clone()
                                                    .unwrap_or_default();
                                                let scp = last_bound_params[1]
                                                    .clone()
                                                    .unwrap_or_default();
                                                let cid = last_bound_params[2]
                                                    .clone()
                                                    .unwrap_or_default();
                                                if let Some(r) = st.changes.iter().find(|r| {
                                                    r.0 == doc && r.1 == scp && r.2 == cid
                                                }) {
                                                    out_buf.extend_from_slice(&pg_data_row(&[
                                                        Some(r.0.clone()),
                                                        Some(r.1.clone()),
                                                        Some(r.2.clone()),
                                                        Some(r.3.clone()),
                                                        Some(r.4.clone()),
                                                        Some(r.5.clone()),
                                                        Some(r.6.to_be_bytes().to_vec()),
                                                    ]));
                                                    out_buf.extend_from_slice(
                                                        &pg_command_complete("SELECT 1"),
                                                    );
                                                } else {
                                                    out_buf.extend_from_slice(
                                                        &pg_command_complete("SELECT 0"),
                                                    );
                                                }
                                            } else if sql.contains("actor_sequence = $4") {
                                                let doc = last_bound_params[0]
                                                    .clone()
                                                    .unwrap_or_default();
                                                let scp = last_bound_params[1]
                                                    .clone()
                                                    .unwrap_or_default();
                                                let aid = last_bound_params[2]
                                                    .clone()
                                                    .unwrap_or_default();
                                                let seq = last_bound_params[3]
                                                    .clone()
                                                    .unwrap_or_default();
                                                if let Some(r) = st.changes.iter().find(|r| {
                                                    r.0 == doc
                                                        && r.1 == scp
                                                        && r.3 == aid
                                                        && r.4 == seq
                                                }) {
                                                    out_buf.extend_from_slice(&pg_data_row(&[
                                                        Some(r.2.clone()),
                                                    ]));
                                                    out_buf.extend_from_slice(
                                                        &pg_command_complete("SELECT 1"),
                                                    );
                                                } else {
                                                    out_buf.extend_from_slice(
                                                        &pg_command_complete("SELECT 0"),
                                                    );
                                                }
                                            } else {
                                                out_buf.extend_from_slice(&pg_command_complete(
                                                    "SELECT 0",
                                                ));
                                            }
                                        }
                                        b'C' => {
                                            log.lock().unwrap().close_count += 1;
                                            out_buf.extend_from_slice(&pg_frame(b'3', &[]));
                                        }
                                        b'S' => {
                                            log.lock().unwrap().sync_count += 1;
                                            let ready = if state.lock().unwrap().in_tx {
                                                b'T'
                                            } else {
                                                b'I'
                                            };
                                            out_buf.extend_from_slice(&pg_ready(ready));
                                            let _ = stream.write_all(&out_buf).await;
                                            let _ = stream.flush().await;
                                            out_buf.clear();
                                        }
                                        b'X' => break,
                                        other => panic!("unexpected mock pg frontend tag: {other}"),
                                    }
                                }
                            }));
                        }
                    }
                }
                for task in tasks {
                    let _ = task.await;
                }
            });
            });
            (addr_rx.recv().unwrap(), stop_tx, handle)
        }

        #[test]
        fn postgres_pool_normal_checkin_handoff_and_terminal_close_wakes_all_waiters() {
            let state = Arc::new(Mutex::new(MockPgState::default()));
            let log = Arc::new(Mutex::new(MockPgWireLog::default()));
            let (addr, stop_tx, server_handle) =
                spawn_mock_pg_server(Arc::clone(&state), Arc::clone(&log));
            let url = format!("postgres://user@127.0.0.1:{}/db", addr.port());

            // 1. Normal checkin handoff on a max_size=1 pool: 4 concurrent workers
            //    serialize cleanly through checkout -> health_check -> checkin (`notify_one`).
            let provider = PostgresProvider::connect_with_options(
                &url,
                1,
                PostgresTlsMode::Disable,
                SnapshotRetention::default(),
            )
            .unwrap();
            let barrier = Arc::new(std::sync::Barrier::new(4));
            let mut workers = Vec::new();
            for _ in 0..4 {
                let p = provider.clone();
                let b = Arc::clone(&barrier);
                workers.push(std::thread::spawn(move || {
                    b.wait();
                    for _ in 0..5 {
                        let health = p.health_check().unwrap();
                        assert!(health.healthy);
                    }
                }));
            }
            for w in workers {
                w.join().unwrap();
            }
            drop(provider);

            // 2. Terminal close of a `from_client` pool: while one thread holds the sole
            //    connection and 4 waiters park on `pool.available`, dropping the closed
            //    connection MUST wake ALL 4 waiters via `notify_all` so none are stranded.
            let client = postgres::Client::connect(&url, NoTls).unwrap();
            let from_client_provider = PostgresProvider::from_client(client);
            let mut held = from_client_provider.pool.checkout().unwrap();

            let (parked_tx, parked_rx) = std::sync::mpsc::channel();
            let (done_tx, done_rx) = std::sync::mpsc::channel();
            let mut waiters = Vec::new();
            for _ in 0..4 {
                let pool = Arc::clone(&from_client_provider.pool);
                let ptx = parked_tx.clone();
                let dtx = done_tx.clone();
                waiters.push(std::thread::spawn(move || {
                    let _ = ptx.send(());
                    let res = pool.checkout();
                    let _ = dtx.send(res.is_err());
                }));
            }
            for _ in 0..4 {
                parked_rx
                    .recv_timeout(std::time::Duration::from_secs(2))
                    .unwrap();
            }
            // Let the 4 waiter threads enter `Condvar::wait`.
            std::thread::sleep(std::time::Duration::from_millis(50));

            // Force server disconnect on the held connection so `client.is_closed()` is true.
            state.lock().unwrap().drop_next_on_query = true;
            assert!(held.client().batch_execute("SELECT 1").is_err());
            assert!(
                held.client().is_closed(),
                "client must report closed after server disconnect"
            );
            // Dropping `held` triggers `ConnectionPool::checkin` -> terminal `notify_all()`.
            drop(held);

            for idx in 0..4 {
                let is_err = done_rx
                    .recv_timeout(std::time::Duration::from_secs(2))
                    .unwrap_or_else(|_| panic!("waiter {idx} stranded on terminal pool close"));
                assert!(is_err, "waiter {idx} must observe terminal pool error");
            }
            for w in waiters {
                w.join().unwrap();
            }
            drop(from_client_provider);
            let _ = stop_tx.send(());
            server_handle.join().unwrap();
        }

        #[test]
        fn postgres_append_decoded_uses_unnamed_statements_and_collapsed_preflight_rtts() {
            let state = Arc::new(Mutex::new(MockPgState::default()));
            let log = Arc::new(Mutex::new(MockPgWireLog::default()));
            let (addr, stop_tx, server_handle) =
                spawn_mock_pg_server(Arc::clone(&state), Arc::clone(&log));
            let url = format!("postgres://user@127.0.0.1:{}/db", addr.port());

            let provider = PostgresProvider::connect_with_options(
                &url,
                2,
                PostgresTlsMode::Disable,
                SnapshotRetention::default(),
            )
            .unwrap();

            let doc = document(91);
            let scp = scope(91);
            let c1 = change_bytes(doc, scp, actor(1), 1, Vec::new(), "first");
            let c1_id = change_id(&c1);
            let c2 = change_bytes(doc, scp, actor(1), 2, vec![c1_id], "second");
            let c2_id = change_id(&c2);

            // 1. Clean append_batch: verify unnamed statements (zero named Parse / zero Close)
            //    and collapsed pre-insert SQL (lock + single combined seal/max_cursor + insert = 3 Parses).
            let receipt = provider
                .append_batch(doc, scp, &[c1.clone(), c2.clone()])
                .unwrap();
            assert_eq!(receipt.inserted_ids.len(), 2);
            assert!(receipt.existing_ids.is_empty());
            assert_eq!(receipt.next_cursor, 2);

            {
                let recorded = log.lock().unwrap();
                let named_parses: Vec<_> = recorded
                    .parses
                    .iter()
                    .filter(|p| !p.name.is_empty())
                    .collect();
                assert!(
                named_parses.is_empty(),
                "expected 0 named prepared statements (PgBouncer/Supavisor transaction-mode safe), got {named_parses:?}"
            );
                assert_eq!(
                    recorded.close_count, 0,
                    "unnamed statements must emit 0 Close messages"
                );
                assert_eq!(
                recorded.parses.len(),
                3,
                "append_decoded must execute 3 extended statements (lock, combined seal+max_cursor, insert), got {:?}",
                recorded.parses
            );
                assert!(
                    recorded.parses[1].sql.contains("arca_sealed_scopes")
                        && recorded.parses[1].sql.contains("MAX(ingest_cursor)"),
                    "preflight query must combine seal check and MAX(ingest_cursor): {}",
                    recorded.parses[1].sql
                );
                assert_eq!(
                    recorded.sync_count, 3,
                    "each unnamed query_typed statement must take 1 wire Sync round-trip"
                );
            }

            // 2. Idempotent re-append + ActorClockConflict mid-batch must roll back atomically!
            let c3_ok = change_bytes(doc, scp, actor(2), 1, Vec::new(), "ok-before-conflict");
            let c1_conflict =
                change_bytes(doc, scp, actor(1), 1, Vec::new(), "conflicting-clock-1");
            let err = provider
                .append_batch(doc, scp, &[c3_ok.clone(), c1_conflict.clone()])
                .expect_err("actor clock conflict must fail");
            assert!(matches!(
                err,
                ProviderError::ActorClockConflict { known, attempted }
                if known == c1_id && attempted == change_id(&c1_conflict)
            ));
            // Atomic rollback: c3_ok must NOT remain stored!
            assert_eq!(
                state.lock().unwrap().changes.len(),
                2,
                "mid-batch conflict must roll back earlier inserted rows atomically"
            );
            assert!(
                log.lock()
                    .unwrap()
                    .simple_queries
                    .iter()
                    .any(|q| q.eq_ignore_ascii_case("ROLLBACK")),
                "conflict rollback must issue ROLLBACK"
            );

            // 3. Sealed scope must reject append_batch BEFORE attempting INSERT!
            let parses_before_seal = log.lock().unwrap().parses.len();
            state.lock().unwrap().sealed = Some((
                [0xaa; 32].to_vec(),
                encode_heads(&BTreeSet::from([c2_id])),
                u64_to_be_vec(2),
                document(92).as_bytes().to_vec(),
                scope(92).as_bytes().to_vec(),
            ));
            let seal_err = provider
                .append_batch(doc, scp, &[c3_ok])
                .expect_err("sealed scope must reject appends");
            assert!(matches!(
                seal_err,
                ProviderError::ScopeSealed(ref seal)
                if seal.successor_document_id == document(92)
                    && seal.successor_scope_id == scope(92)
                    && seal.sealed_ingest_cursor == 2
            ));
            let parses_after_seal = &log.lock().unwrap().parses[parses_before_seal..];
            assert_eq!(
            parses_after_seal.len(),
            2,
            "sealed rejection must stop after lock + combined seal/max_cursor without running INSERT"
        );

            drop(provider);
            let _ = stop_tx.send(());
            server_handle.join().unwrap();
        }
    }
}
