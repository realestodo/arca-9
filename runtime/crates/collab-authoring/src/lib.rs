use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use collab_codec::{CborValue, DecodeLimit, DecodeLimits};
use collab_history::ChangeRecord;
pub use collab_history::SuccessorReapplyPlan;
use collab_runtime::{
    plan_refused_changes_reapplication, BudgetLimit, CommitResult, DocumentRuntime,
    PreparedProjectionCommit, ProjectionCommand, ProjectionCommitResult, Snapshot,
    StagedCommitError,
};
use collab_types::identifier_cbor::CborId;
use collab_types::{
    ActorId, AuthoringSessionId, ChangeId, CollabError, Command, DocumentId, ScopeId,
    TransactionMetadata,
};
use sha2::{Digest, Sha256};

pub type Result<T> = std::result::Result<T, AuthoringError>;

const JOURNAL_FORMAT_VERSION: u64 = 2;
const JOURNAL_MAX_BYTES: usize = 64 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AuthoringError {
    Runtime(CollabError),
    Codec(String),
    Io(String),
    StoreInUse,
    LockPoisoned,
    IdentityMismatch,
    RuntimeIdentityMismatch,
    InvalidJournal(&'static str),
    SequenceConflict {
        expected: u64,
        actual: u64,
    },
    SequenceExhausted,
    CounterRollback {
        durable_next: u64,
        runtime_next: u64,
    },
    RuntimeFork {
        sequence: u64,
        durable: ChangeId,
        runtime: ChangeId,
    },
    MissingOutboxSequence(u64),
    RecoveryIncomplete {
        expected_next: u64,
        actual_next: u64,
    },
    StaleLocalCheckpoint {
        pruned_through: u64,
        runtime_max: u64,
    },
    JournalLimitExceeded {
        limit: DecodeLimit,
        actual: usize,
        maximum: usize,
    },
    StalePreparedChange,
    SessionNeedsRecovery,
    InjectedCrash(CrashPoint),
}

impl std::fmt::Display for AuthoringError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Runtime(error) => write!(f, "runtime error: {error}"),
            Self::Codec(error) => write!(f, "authoring journal codec error: {error}"),
            Self::Io(error) => write!(f, "authoring journal I/O error: {error}"),
            Self::StoreInUse => write!(
                f,
                "authoring store is already open by another writer"
            ),
            Self::LockPoisoned => write!(f, "authoring journal lock is poisoned"),
            Self::IdentityMismatch => {
                write!(f, "authoring session identity is immutable and does not match")
            }
            Self::RuntimeIdentityMismatch => write!(
                f,
                "runtime document, scope, or actor does not match the authoring session"
            ),
            Self::InvalidJournal(reason) => write!(f, "invalid authoring journal: {reason}"),
            Self::SequenceConflict { expected, actual } => write!(
                f,
                "actor counter changed concurrently: expected {expected}, actual {actual}"
            ),
            Self::SequenceExhausted => write!(f, "actor sequence is exhausted"),
            Self::CounterRollback {
                durable_next,
                runtime_next,
            } => write!(
                f,
                "durable actor counter {durable_next} is behind runtime counter {runtime_next}; allocate a new actor"
            ),
            Self::RuntimeFork {
                sequence,
                durable,
                runtime,
            } => write!(
                f,
                "actor sequence {sequence} resolves to durable change {durable} but runtime change {runtime}"
            ),
            Self::MissingOutboxSequence(sequence) => {
                write!(f, "durable actor sequence {sequence} is missing from the outbox")
            }
            Self::RecoveryIncomplete {
                expected_next,
                actual_next,
            } => write!(
                f,
                "authoring recovery ended at actor sequence {actual_next}, expected {expected_next}"
            ),
            Self::StaleLocalCheckpoint {
                pruned_through,
                runtime_max,
            } => write!(
                f,
                "local runtime actor counter {runtime_max} is behind pruned journal watermark {pruned_through}"
            ),
            Self::SessionNeedsRecovery => {
                write!(f, "authoring session must recover after an interrupted commit")
            }
            Self::JournalLimitExceeded { limit, actual, maximum } => write!(
                f,
                "authoring journal limit {} exceeded: {actual} > {maximum}",
                limit.registry_name()
            ),
            Self::StalePreparedChange => {
                write!(f, "prepared change belongs to another session instance or recovery epoch")
            }
            Self::InjectedCrash(point) => write!(f, "injected crash at {point:?}"),
        }
    }
}

impl std::error::Error for AuthoringError {}

impl From<CollabError> for AuthoringError {
    fn from(error: CollabError) -> Self {
        Self::Runtime(error)
    }
}

impl From<collab_codec::CodecError> for AuthoringError {
    fn from(error: collab_codec::CodecError) -> Self {
        match error {
            collab_codec::CodecError::LimitExceeded {
                limit,
                actual,
                maximum,
            } => Self::JournalLimitExceeded {
                limit,
                actual,
                maximum,
            },
            error => Self::Codec(error.to_string()),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AuthoringSessionIdentity {
    pub session_id: AuthoringSessionId,
    pub document_id: DocumentId,
    pub scope_id: ScopeId,
    pub actor_id: ActorId,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum DurabilityState {
    Local,
    LocallyDurable,
    RemotelyDurable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CrashPoint {
    BeforeCounterReservation,
    AfterCounterReservationBeforeLocalCommit,
    AfterLocalCommitBeforeReturn,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OutboxEntry {
    actor_sequence: u64,
    change_id: ChangeId,
    canonical_change: Vec<u8>,
    durability: DurabilityState,
}

impl OutboxEntry {
    pub fn actor_sequence(&self) -> u64 {
        self.actor_sequence
    }

    pub fn change_id(&self) -> ChangeId {
        self.change_id
    }

    pub fn canonical_change(&self) -> &[u8] {
        &self.canonical_change
    }

    pub fn durability(&self) -> DurabilityState {
        self.durability
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthoringJournal {
    identity: AuthoringSessionIdentity,
    pruned_through: u64,
    next_sequence: u64,
    outbox: BTreeMap<u64, OutboxEntry>,
    /// Derived from `outbox`: the actor sequence of each retained change. An
    /// acknowledgement finds its entry through this index instead of a scan.
    sequence_by_change: BTreeMap<ChangeId, u64>,
}

impl AuthoringJournal {
    fn new(identity: AuthoringSessionIdentity) -> Self {
        Self {
            identity,
            pruned_through: 0,
            next_sequence: 1,
            outbox: BTreeMap::new(),
            sequence_by_change: BTreeMap::new(),
        }
    }

    pub fn identity(&self) -> AuthoringSessionIdentity {
        self.identity
    }

    pub fn pruned_through(&self) -> u64 {
        self.pruned_through
    }

    pub fn next_sequence(&self) -> u64 {
        self.next_sequence
    }

    pub fn outbox(&self) -> &BTreeMap<u64, OutboxEntry> {
        &self.outbox
    }

    /// Validates every retained entry. It decodes each change, so it runs on load
    /// and recovery only; a commit or an acknowledgement never calls it.
    fn validate(&self) -> Result<()> {
        if self.next_sequence == 0 {
            return Err(AuthoringError::InvalidJournal(
                "next actor sequence must not be zero",
            ));
        }
        if self.pruned_through >= self.next_sequence {
            return Err(AuthoringError::InvalidJournal(
                "pruned watermark must precede next actor sequence",
            ));
        }
        if self.outbox.len() as u64 != self.next_sequence - 1 - self.pruned_through {
            return Err(AuthoringError::InvalidJournal(
                "outbox must retain every unpruned actor sequence",
            ));
        }
        if self.sequence_by_change.len() != self.outbox.len() {
            return Err(AuthoringError::InvalidJournal(
                "change index must cover every outbox entry",
            ));
        }
        for sequence in (self.pruned_through + 1)..self.next_sequence {
            let entry = self
                .outbox
                .get(&sequence)
                .ok_or(AuthoringError::MissingOutboxSequence(sequence))?;
            if entry.actor_sequence != sequence {
                return Err(AuthoringError::InvalidJournal(
                    "outbox key and actor sequence differ",
                ));
            }
            if self.sequence_by_change.get(&entry.change_id) != Some(&sequence) {
                return Err(AuthoringError::InvalidJournal(
                    "change index does not match the outbox",
                ));
            }
            if entry.durability == DurabilityState::Local {
                return Err(AuthoringError::InvalidJournal(
                    "a local-only change must never be persisted",
                ));
            }
            validate_outbox_entry(self.identity, entry)?;
        }
        Ok(())
    }

    /// Checks a new reservation before it is written. Only `entry` is decoded.
    fn check_reservation(&self, expected_sequence: u64, entry: &OutboxEntry) -> Result<()> {
        if self.next_sequence != expected_sequence {
            return Err(AuthoringError::SequenceConflict {
                expected: expected_sequence,
                actual: self.next_sequence,
            });
        }
        if expected_sequence == u64::MAX {
            return Err(AuthoringError::SequenceExhausted);
        }
        if entry.actor_sequence != expected_sequence
            || entry.durability != DurabilityState::LocallyDurable
        {
            return Err(AuthoringError::InvalidJournal(
                "reservation entry has the wrong sequence or durability",
            ));
        }
        validate_outbox_entry(self.identity, entry)?;
        if self.sequence_by_change.contains_key(&entry.change_id) {
            return Err(AuthoringError::InvalidJournal(
                "change id is already reserved",
            ));
        }
        Ok(())
    }

    /// Installs a reservation after it is durable. It decodes nothing and copies
    /// nothing beyond the entry itself.
    fn apply_reservation(&mut self, entry: OutboxEntry) -> Result<()> {
        let sequence = entry.actor_sequence;
        if sequence != self.next_sequence || self.sequence_by_change.contains_key(&entry.change_id)
        {
            return Err(AuthoringError::InvalidJournal(
                "reservation does not extend the journal",
            ));
        }
        let next = sequence
            .checked_add(1)
            .ok_or(AuthoringError::SequenceExhausted)?;
        self.sequence_by_change.insert(entry.change_id, sequence);
        self.outbox.insert(sequence, entry);
        self.next_sequence = next;
        Ok(())
    }

    fn sequence_of(&self, change_id: ChangeId) -> Result<u64> {
        self.sequence_by_change
            .get(&change_id)
            .copied()
            .ok_or(AuthoringError::InvalidJournal(
                "remote mark names no outbox entry",
            ))
    }

    fn is_remotely_durable(&self, change_id: ChangeId) -> Result<bool> {
        let sequence = self.sequence_of(change_id)?;
        Ok(self
            .outbox
            .get(&sequence)
            .is_some_and(|entry| entry.durability == DurabilityState::RemotelyDurable))
    }

    /// The acknowledgement decision before any write: `None` when the entry is
    /// already remotely durable, otherwise the actor sequence of the changed entry,
    /// which is validated by decoding it once.
    fn remote_mark_target(&self, change_id: ChangeId) -> Result<Option<u64>> {
        let sequence = self.sequence_of(change_id)?;
        let entry = self
            .outbox
            .get(&sequence)
            .ok_or(AuthoringError::InvalidJournal(
                "change index names no outbox entry",
            ))?;
        match entry.durability {
            DurabilityState::RemotelyDurable => Ok(None),
            DurabilityState::LocallyDurable => {
                validate_outbox_entry(self.identity, entry)?;
                Ok(Some(sequence))
            }
            DurabilityState::Local => Err(AuthoringError::InvalidJournal(
                "a local-only change must never be persisted",
            )),
        }
    }

    /// Marks a retained entry remotely durable. Marking an entry twice is a no-op.
    fn mark_remote(&mut self, change_id: ChangeId) -> Result<()> {
        let sequence = self.sequence_of(change_id)?;
        if let Some(entry) = self.outbox.get_mut(&sequence) {
            entry.durability = DurabilityState::RemotelyDurable;
        }
        Ok(())
    }

    fn check_prune_through(&self, target: u64) -> Result<()> {
        if target <= self.pruned_through || target >= self.next_sequence {
            return Err(AuthoringError::InvalidJournal(
                "prune target must advance within reserved outbox range",
            ));
        }
        for sequence in (self.pruned_through + 1)..=target {
            let entry = self
                .outbox
                .get(&sequence)
                .ok_or(AuthoringError::MissingOutboxSequence(sequence))?;
            if entry.durability != DurabilityState::RemotelyDurable {
                return Err(AuthoringError::InvalidJournal(
                    "cannot prune outbox entry before remote durability",
                ));
            }
        }
        Ok(())
    }

    fn apply_prune_through(&mut self, target: u64) -> Result<()> {
        self.check_prune_through(target)?;
        for sequence in (self.pruned_through + 1)..=target {
            if let Some(entry) = self.outbox.remove(&sequence) {
                self.sequence_by_change.remove(&entry.change_id);
            }
        }
        self.pruned_through = target;
        Ok(())
    }
}

fn validate_outbox_entry(identity: AuthoringSessionIdentity, entry: &OutboxEntry) -> Result<()> {
    let record = decode_change_record(&entry.canonical_change)?;
    if record.id() != entry.change_id
        || record.body().document_id() != identity.document_id
        || record.body().scope_id() != identity.scope_id
        || record.body().actor_id() != identity.actor_id
        || record.body().actor_sequence() != entry.actor_sequence
    {
        return Err(AuthoringError::InvalidJournal(
            "outbox change identity does not match its session or counter",
        ));
    }
    Ok(())
}

/// The durable journal behind an authoring session. A successful call means the
/// operation is durable; the session then applies the same validated transition to
/// its own copy. Neither call returns a copy of the journal.
pub trait AuthoringStore: Send + Sync {
    fn load_or_create(&self, identity: AuthoringSessionIdentity) -> Result<AuthoringJournal>;

    fn reserve_and_enqueue(
        &self,
        identity: AuthoringSessionIdentity,
        expected_sequence: u64,
        entry: OutboxEntry,
    ) -> Result<()>;

    fn mark_remotely_durable(
        &self,
        identity: AuthoringSessionIdentity,
        change_id: ChangeId,
    ) -> Result<()>;

    fn prune_remotely_durable_through(
        &self,
        identity: AuthoringSessionIdentity,
        pruned_through: u64,
    ) -> Result<()>;
}

#[derive(Debug, Clone, Default)]
pub struct MemoryAuthoringStore {
    journals: Arc<Mutex<BTreeMap<AuthoringSessionId, AuthoringJournal>>>,
}

impl MemoryAuthoringStore {
    fn with_journal<T>(
        &self,
        identity: AuthoringSessionIdentity,
        operation: impl FnOnce(&mut AuthoringJournal) -> Result<T>,
    ) -> Result<T> {
        let mut journals = self
            .journals
            .lock()
            .map_err(|_| AuthoringError::LockPoisoned)?;
        let journal = journals
            .entry(identity.session_id)
            .or_insert_with(|| AuthoringJournal::new(identity));
        if journal.identity != identity {
            return Err(AuthoringError::IdentityMismatch);
        }
        operation(journal)
    }
}

impl AuthoringStore for MemoryAuthoringStore {
    fn load_or_create(&self, identity: AuthoringSessionIdentity) -> Result<AuthoringJournal> {
        self.with_journal(identity, |journal| {
            journal.validate()?;
            Ok(journal.clone())
        })
    }

    fn reserve_and_enqueue(
        &self,
        identity: AuthoringSessionIdentity,
        expected_sequence: u64,
        entry: OutboxEntry,
    ) -> Result<()> {
        self.with_journal(identity, |journal| {
            journal.check_reservation(expected_sequence, &entry)?;
            journal.apply_reservation(entry)
        })
    }

    fn mark_remotely_durable(
        &self,
        identity: AuthoringSessionIdentity,
        change_id: ChangeId,
    ) -> Result<()> {
        self.with_journal(identity, |journal| {
            if journal.remote_mark_target(change_id)?.is_some() {
                journal.mark_remote(change_id)?;
            }
            Ok(())
        })
    }

    fn prune_remotely_durable_through(
        &self,
        identity: AuthoringSessionIdentity,
        pruned_through: u64,
    ) -> Result<()> {
        self.with_journal(identity, |journal| {
            journal.apply_prune_through(pruned_through)
        })
    }
}

/// Segment framing (SPEC-016 section 6): a big-endian u32 payload length, the
/// canonical CBOR payload, and a 32-byte SHA-256 digest over the domain, a zero
/// separator, the length, and the payload.
const JOURNAL_SEGMENT_DOMAIN: &[u8] = b"collab-authoring/journal-segment/v1";
const JOURNAL_SEGMENT_LENGTH_BYTES: usize = 4;
const JOURNAL_SEGMENT_DIGEST_BYTES: usize = 32;
const JOURNAL_SEGMENT_MAX_PAYLOAD_BYTES: usize = 16 * 1024 * 1024;
/// Superseded remote-durability mark bytes trigger a compaction rewrite once they
/// reach this floor (SPEC-016 section 6). A mark is smaller than the reservation it
/// supersedes, so the floor is absolute: the rewrite is the only O(journal) commit.
const JOURNAL_COMPACTION_FLOOR_BYTES: u64 = 64 * 1024;

#[cfg(test)]
mod journal_io {
    use std::cell::Cell;

    /// Injected I/O faults for the journal store tests. A fault is consumed by the
    /// first matching write point after it is armed.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub(super) enum Fault {
        /// The segment is durable, then the operation reports an I/O error.
        AfterDurableAppend,
        /// The segment is half written and the rollback that would remove it fails.
        PartialAppendRollbackFails,
    }

    thread_local! {
        pub(super) static APPENDED_BYTES: Cell<u64> = const { Cell::new(0) };
        pub(super) static SYNCS: Cell<u64> = const { Cell::new(0) };
        pub(super) static COMPACTIONS: Cell<u64> = const { Cell::new(0) };
        pub(super) static CHANGE_DECODES: Cell<u64> = const { Cell::new(0) };
        pub(super) static FAULT: Cell<Option<Fault>> = const { Cell::new(None) };
    }

    pub(super) fn take(fault: Fault) -> bool {
        FAULT.with(|slot| {
            if slot.get() == Some(fault) {
                slot.set(None);
                true
            } else {
                false
            }
        })
    }
}

/// Decodes one canonical change record for the journal. Every decode on the journal
/// path goes through here so that tests can count them (SPEC-016 section 6).
fn decode_change_record(bytes: &[u8]) -> Result<ChangeRecord> {
    #[cfg(test)]
    journal_io::CHANGE_DECODES.with(|count| count.set(count.get() + 1));
    Ok(ChangeRecord::decode(bytes)?)
}

#[derive(Debug, Clone)]
pub struct FileAuthoringStore {
    root: Arc<PathBuf>,
    state: Arc<Mutex<BTreeMap<AuthoringSessionId, SegmentedJournal>>>,
    _process_lock: Arc<File>,
    journal_limits: DecodeLimits,
    compaction_floor: u64,
}

/// The replayed journal plus the file bookkeeping that commits need. The byte and
/// value totals are kept so that admission never rereads the whole file.
#[derive(Debug)]
struct SegmentedJournal {
    journal: AuthoringJournal,
    file_len: u64,
    superseded_bytes: u64,
    total_values: u64,
}

#[derive(Debug)]
struct JournalReplay {
    journal: AuthoringJournal,
    valid_len: u64,
    superseded_bytes: u64,
    total_values: u64,
}

enum JournalOperation {
    Reserve {
        expected_sequence: u64,
        entry: OutboxEntry,
    },
    RemoteMark(ChangeId),
    PruneThrough(u64),
}

impl FileAuthoringStore {
    pub fn open(root: impl Into<PathBuf>) -> Result<Self> {
        Self::open_with_limits(root, DecodeLimits::snapshot(JOURNAL_MAX_BYTES))
    }

    fn open_with_limits(root: impl Into<PathBuf>, limits: DecodeLimits) -> Result<Self> {
        let root = root.into();
        fs::create_dir_all(&root).map_err(io_error)?;
        sync_dir(&root)?;
        let process_lock = OpenOptions::new()
            .create(true)
            .truncate(false)
            .read(true)
            .write(true)
            .open(root.join(".writer.lock"))
            .map_err(io_error)?;
        match process_lock.try_lock() {
            Ok(()) => {}
            Err(TryLockError::WouldBlock) => {
                return Err(AuthoringError::StoreInUse);
            }
            Err(TryLockError::Error(error)) => return Err(io_error(error)),
        }
        Ok(Self {
            root: Arc::new(root),
            state: Arc::new(Mutex::new(BTreeMap::new())),
            _process_lock: Arc::new(process_lock),
            journal_limits: limits.tighten_with(DecodeLimits::snapshot(JOURNAL_MAX_BYTES)),
            compaction_floor: JOURNAL_COMPACTION_FLOOR_BYTES,
        })
    }

    #[cfg(test)]
    fn with_compaction_floor(mut self, bytes: u64) -> Self {
        self.compaction_floor = bytes;
        self
    }

    fn journal_path(&self, session_id: AuthoringSessionId) -> PathBuf {
        self.root.join(format!("{}.cbor", session_id.to_hex()))
    }

    /// Loads a session once per store. The process lock makes this store the only
    /// writer of its root, so the cached state is the durable state.
    fn ensure_loaded(
        &self,
        states: &mut BTreeMap<AuthoringSessionId, SegmentedJournal>,
        identity: AuthoringSessionIdentity,
    ) -> Result<()> {
        if let Some(loaded) = states.get(&identity.session_id) {
            return if loaded.journal.identity == identity {
                Ok(())
            } else {
                Err(AuthoringError::IdentityMismatch)
            };
        }
        let path = self.journal_path(identity.session_id);
        let loaded = if path.exists() {
            self.read_journal(&path, identity)?
        } else {
            self.create_journal(&path, identity)?
        };
        states.insert(identity.session_id, loaded);
        Ok(())
    }

    fn create_journal(
        &self,
        path: &Path,
        identity: AuthoringSessionIdentity,
    ) -> Result<SegmentedJournal> {
        let journal = AuthoringJournal::new(identity);
        let (bytes, total_values) = encode_journal_file(&journal)?;
        self.admit_size(bytes.len() as u64, total_values)?;
        write_file_atomically(&self.root, path, &bytes)?;
        Ok(SegmentedJournal {
            journal,
            file_len: bytes.len() as u64,
            superseded_bytes: 0,
            total_values,
        })
    }

    fn read_journal(
        &self,
        path: &Path,
        identity: AuthoringSessionIdentity,
    ) -> Result<SegmentedJournal> {
        let mut bytes = Vec::new();
        File::open(path)
            .map_err(io_error)?
            .take(self.journal_limits.max_input_bytes as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(io_error)?;
        if bytes.len() > self.journal_limits.max_input_bytes {
            return Err(AuthoringError::JournalLimitExceeded {
                limit: DecodeLimit::InputBytes,
                actual: bytes.len(),
                maximum: self.journal_limits.max_input_bytes,
            });
        }
        let replay = replay_journal_file(&bytes, self.journal_limits)?;
        if replay.journal.identity != identity {
            return Err(AuthoringError::IdentityMismatch);
        }
        if replay.valid_len < bytes.len() as u64 {
            // The unacknowledged tail of an interrupted append is discarded, so the
            // next commit appends after the last committed segment.
            let file = OpenOptions::new()
                .write(true)
                .open(path)
                .map_err(io_error)?;
            file.set_len(replay.valid_len).map_err(io_error)?;
            sync_file(&file)?;
        }
        Ok(SegmentedJournal {
            journal: replay.journal,
            file_len: replay.valid_len,
            superseded_bytes: replay.superseded_bytes,
            total_values: replay.total_values,
        })
    }

    fn admit_size(&self, file_len: u64, total_values: u64) -> Result<()> {
        let maximum_bytes = self.journal_limits.max_input_bytes;
        if file_len > maximum_bytes as u64 {
            return Err(AuthoringError::JournalLimitExceeded {
                limit: DecodeLimit::InputBytes,
                actual: usize::try_from(file_len).unwrap_or(usize::MAX),
                maximum: maximum_bytes,
            });
        }
        let maximum_values = self.journal_limits.max_total_values;
        if total_values > maximum_values as u64 {
            return Err(AuthoringError::JournalLimitExceeded {
                limit: DecodeLimit::TotalValues,
                actual: usize::try_from(total_values).unwrap_or(usize::MAX),
                maximum: maximum_values,
            });
        }
        Ok(())
    }

    /// Applies one operation to the cached journal and the file (SPEC-016 section 6).
    /// The operation is validated against the cache first, without touching the file
    /// or the cache. Any error after that point drops the cache, so the next operation
    /// reloads the durable bytes and never extends an unverified state.
    fn apply_operation(
        &self,
        identity: AuthoringSessionIdentity,
        operation: JournalOperation,
    ) -> Result<()> {
        let mut states = self
            .state
            .lock()
            .map_err(|_| AuthoringError::LockPoisoned)?;
        self.ensure_loaded(&mut states, identity)?;
        let session_id = identity.session_id;
        let path = self.journal_path(session_id);
        let outcome = {
            let loaded = states.get_mut(&session_id).expect("session loaded above");
            self.write_operation(loaded, &path, operation)
        };
        if outcome.is_err() {
            states.remove(&session_id);
        }
        outcome
    }

    /// Admits, writes, and only then installs one operation. The size admission runs
    /// after the compaction decision, so a rewrite is judged by the bytes it writes.
    fn write_operation(
        &self,
        loaded: &mut SegmentedJournal,
        path: &Path,
        operation: JournalOperation,
    ) -> Result<()> {
        match operation {
            JournalOperation::Reserve {
                expected_sequence,
                entry,
            } => {
                loaded
                    .journal
                    .check_reservation(expected_sequence, &entry)?;
                let (segment, segment_values) = frame_payload(&reserve_payload(&entry)?)?;
                let file_len = loaded.file_len + segment.len() as u64;
                let total_values = loaded.total_values + segment_values;
                self.admit_size(file_len, total_values)?;
                append_segment(path, &segment, loaded.file_len)?;
                injected_after_durable_append()?;
                loaded.journal.apply_reservation(entry)?;
                loaded.file_len = file_len;
                loaded.total_values = total_values;
                Ok(())
            }
            JournalOperation::RemoteMark(change_id) => {
                if loaded.journal.remote_mark_target(change_id)?.is_none() {
                    return Ok(());
                }
                let (segment, segment_values) = frame_payload(&remote_mark_payload(change_id))?;
                let superseded_bytes = loaded.superseded_bytes + segment.len() as u64;
                if superseded_bytes >= self.compaction_floor {
                    // The rewrite carries the mark, so the mark is applied in memory
                    // first and the file is encoded from the result.
                    loaded.journal.mark_remote(change_id)?;
                    let (bytes, total_values) = encode_journal_file(&loaded.journal)?;
                    self.admit_size(bytes.len() as u64, total_values)?;
                    write_file_atomically(&self.root, path, &bytes)?;
                    #[cfg(test)]
                    journal_io::COMPACTIONS.with(|count| count.set(count.get() + 1));
                    loaded.file_len = bytes.len() as u64;
                    loaded.superseded_bytes = 0;
                    loaded.total_values = total_values;
                } else {
                    let file_len = loaded.file_len + segment.len() as u64;
                    let total_values = loaded.total_values + segment_values;
                    self.admit_size(file_len, total_values)?;
                    append_segment(path, &segment, loaded.file_len)?;
                    injected_after_durable_append()?;
                    loaded.journal.mark_remote(change_id)?;
                    loaded.file_len = file_len;
                    loaded.total_values = total_values;
                    loaded.superseded_bytes = superseded_bytes;
                }
                Ok(())
            }
            JournalOperation::PruneThrough(pruned_through) => {
                loaded.journal.check_prune_through(pruned_through)?;
                let mut compacted = loaded.journal.clone();
                compacted.apply_prune_through(pruned_through)?;
                let (bytes, total_values) = encode_journal_file(&compacted)?;
                self.admit_size(bytes.len() as u64, total_values)?;
                write_file_atomically(&self.root, path, &bytes)?;
                injected_after_durable_append()?;
                #[cfg(test)]
                journal_io::COMPACTIONS.with(|count| count.set(count.get() + 1));
                loaded.journal = compacted;
                loaded.file_len = bytes.len() as u64;
                loaded.superseded_bytes = 0;
                loaded.total_values = total_values;
                Ok(())
            }
        }
    }
}

#[cfg(test)]
fn injected_after_durable_append() -> Result<()> {
    if journal_io::take(journal_io::Fault::AfterDurableAppend) {
        return Err(AuthoringError::Io(
            "injected error after the durable append".into(),
        ));
    }
    Ok(())
}

#[cfg(not(test))]
fn injected_after_durable_append() -> Result<()> {
    Ok(())
}

impl AuthoringStore for FileAuthoringStore {
    fn load_or_create(&self, identity: AuthoringSessionIdentity) -> Result<AuthoringJournal> {
        let mut states = self
            .state
            .lock()
            .map_err(|_| AuthoringError::LockPoisoned)?;
        // Loads are authoritative: they replay the file again, so recovery observes
        // the durable bytes. Commits trust the cache that a successful load left.
        states.remove(&identity.session_id);
        self.ensure_loaded(&mut states, identity)?;
        Ok(states
            .get(&identity.session_id)
            .expect("session loaded above")
            .journal
            .clone())
    }

    fn reserve_and_enqueue(
        &self,
        identity: AuthoringSessionIdentity,
        expected_sequence: u64,
        entry: OutboxEntry,
    ) -> Result<()> {
        self.apply_operation(
            identity,
            JournalOperation::Reserve {
                expected_sequence,
                entry,
            },
        )
    }

    fn mark_remotely_durable(
        &self,
        identity: AuthoringSessionIdentity,
        change_id: ChangeId,
    ) -> Result<()> {
        self.apply_operation(identity, JournalOperation::RemoteMark(change_id))
    }

    fn prune_remotely_durable_through(
        &self,
        identity: AuthoringSessionIdentity,
        pruned_through: u64,
    ) -> Result<()> {
        self.apply_operation(identity, JournalOperation::PruneThrough(pruned_through))
    }
}

fn io_error(error: std::io::Error) -> AuthoringError {
    AuthoringError::Io(error.to_string())
}

fn sync_dir(path: &Path) -> Result<()> {
    File::open(path)
        .and_then(|file| file.sync_all())
        .map_err(io_error)
}

fn sync_file(file: &File) -> Result<()> {
    #[cfg(test)]
    journal_io::SYNCS.with(|count| count.set(count.get() + 1));
    file.sync_all().map_err(io_error)
}

/// Writes a complete journal file through a temporary file, then renames it over
/// the committed journal and synchronizes the directory.
fn write_file_atomically(root: &Path, path: &Path, bytes: &[u8]) -> Result<()> {
    let temp_path = path.with_extension("cbor.tmp");
    let mut file = OpenOptions::new()
        .create(true)
        .truncate(true)
        .write(true)
        .open(&temp_path)
        .map_err(io_error)?;
    file.write_all(bytes).map_err(io_error)?;
    sync_file(&file)?;
    drop(file);
    fs::rename(&temp_path, path).map_err(io_error)?;
    sync_dir(root)
}

fn append_segment(path: &Path, segment: &[u8], expected_len: u64) -> Result<()> {
    let mut file = OpenOptions::new()
        .append(true)
        .open(path)
        .map_err(io_error)?;
    #[cfg(test)]
    journal_io::APPENDED_BYTES.with(|count| count.set(count.get() + segment.len() as u64));
    // The fault for the rollback test tears the write in half and makes the removal of
    // those bytes fail as well, which leaves a torn tail in the file.
    #[cfg(test)]
    let rollback_fails = journal_io::take(journal_io::Fault::PartialAppendRollbackFails);
    #[cfg(test)]
    let segment = if rollback_fails {
        &segment[..segment.len() / 2]
    } else {
        segment
    };
    let written = file.write_all(segment).map_err(io_error).and_then(|()| {
        #[cfg(test)]
        {
            if rollback_fails {
                return Err(AuthoringError::Io("injected torn append".into()));
            }
        }
        sync_file(&file)
    });
    if let Err(error) = written {
        // Remove the partial bytes so that the next commit appends after the last
        // committed segment. A failed removal is reported with the write error: the
        // caller drops its cached state, and the next load truncates the torn tail.
        #[cfg(test)]
        let rollback = if rollback_fails {
            Err(std::io::Error::other("injected rollback failure"))
        } else {
            file.set_len(expected_len).and_then(|()| file.sync_all())
        };
        #[cfg(not(test))]
        let rollback = file.set_len(expected_len).and_then(|()| file.sync_all());
        return Err(match rollback {
            Ok(()) => error,
            Err(rollback) => AuthoringError::Io(format!("{error}; rollback failed: {rollback}")),
        });
    }
    Ok(())
}

fn segment_digest(length: u32, payload: &[u8]) -> [u8; JOURNAL_SEGMENT_DIGEST_BYTES] {
    let mut hasher = Sha256::new();
    hasher.update(JOURNAL_SEGMENT_DOMAIN);
    hasher.update([0]);
    hasher.update(length.to_be_bytes());
    hasher.update(payload);
    hasher.finalize().into()
}

/// Frames one canonical payload and returns the framed bytes with the number of
/// CBOR values the segment adds to the journal total.
fn frame_payload(value: &CborValue) -> Result<(Vec<u8>, u64)> {
    let payload = collab_codec::encode(value)?;
    if payload.len() > JOURNAL_SEGMENT_MAX_PAYLOAD_BYTES {
        return Err(AuthoringError::JournalLimitExceeded {
            limit: DecodeLimit::InputBytes,
            actual: payload.len(),
            maximum: JOURNAL_SEGMENT_MAX_PAYLOAD_BYTES,
        });
    }
    let length = payload.len() as u32;
    let mut framed = Vec::with_capacity(
        JOURNAL_SEGMENT_LENGTH_BYTES + payload.len() + JOURNAL_SEGMENT_DIGEST_BYTES,
    );
    framed.extend_from_slice(&length.to_be_bytes());
    framed.extend_from_slice(&payload);
    framed.extend_from_slice(&segment_digest(length, &payload));
    Ok((framed, count_values(value)))
}

fn count_values(value: &CborValue) -> u64 {
    match value {
        CborValue::Array(items) => 1 + items.iter().map(count_values).sum::<u64>(),
        _ => 1,
    }
}

fn header_payload(identity: AuthoringSessionIdentity) -> CborValue {
    CborValue::Array(vec![
        CborValue::Int(0),
        CborValue::Int(i128::from(JOURNAL_FORMAT_VERSION)),
        identity.session_id.to_cbor(),
        identity.document_id.to_cbor(),
        identity.scope_id.to_cbor(),
        identity.actor_id.to_cbor(),
    ])
}

fn reserve_payload(entry: &OutboxEntry) -> Result<CborValue> {
    let durability = match entry.durability {
        DurabilityState::LocallyDurable => 1,
        DurabilityState::RemotelyDurable => 2,
        DurabilityState::Local => {
            return Err(AuthoringError::InvalidJournal(
                "outbox entries must be locally or remotely durable",
            ))
        }
    };
    Ok(CborValue::Array(vec![
        CborValue::Int(1),
        CborValue::Int(i128::from(entry.actor_sequence)),
        entry.change_id.to_cbor(),
        CborValue::Int(durability),
        CborValue::Bytes(entry.canonical_change.clone()),
    ]))
}

fn remote_mark_payload(change_id: ChangeId) -> CborValue {
    CborValue::Array(vec![CborValue::Int(2), change_id.to_cbor()])
}

fn prune_through_payload(pruned_through: u64) -> CborValue {
    CborValue::Array(vec![
        CborValue::Int(3),
        CborValue::Int(i128::from(pruned_through)),
    ])
}

/// The complete journal as segments: one header, an optional pruned-prefix
/// watermark when `pruned_through > 0`, and one reservation per retained outbox
/// entry with each entry's current durability. Replaying it yields `journal`.
fn encode_journal_file(journal: &AuthoringJournal) -> Result<(Vec<u8>, u64)> {
    let mut bytes = Vec::new();
    let (header, mut values) = frame_payload(&header_payload(journal.identity))?;
    bytes.extend_from_slice(&header);
    if journal.pruned_through > 0 {
        let (segment, segment_values) =
            frame_payload(&prune_through_payload(journal.pruned_through))?;
        bytes.extend_from_slice(&segment);
        values += segment_values;
    }
    for entry in journal.outbox.values() {
        let (segment, segment_values) = frame_payload(&reserve_payload(entry)?)?;
        bytes.extend_from_slice(&segment);
        values += segment_values;
    }
    Ok((bytes, values))
}

/// Replays every complete, verified segment. An incomplete or unverifiable final
/// segment is a torn tail and is reported through `valid_len`; a failure anywhere
/// before the tail fails closed.
fn replay_journal_file(bytes: &[u8], limits: DecodeLimits) -> Result<JournalReplay> {
    let mut journal: Option<AuthoringJournal> = None;
    let mut offset = 0usize;
    let mut superseded_bytes = 0u64;
    let mut total_values = 0u64;
    while offset < bytes.len() {
        let rest = &bytes[offset..];
        if rest.len() < JOURNAL_SEGMENT_LENGTH_BYTES {
            break;
        }
        let length = u32::from_be_bytes(
            rest[..JOURNAL_SEGMENT_LENGTH_BYTES]
                .try_into()
                .expect("four bytes"),
        ) as usize;
        if length == 0 && rest.iter().all(|byte| *byte == 0) {
            break;
        }
        if length > JOURNAL_SEGMENT_MAX_PAYLOAD_BYTES {
            return Err(AuthoringError::InvalidJournal(
                "journal segment length exceeds the admission ceiling",
            ));
        }
        let frame_len = JOURNAL_SEGMENT_LENGTH_BYTES + length + JOURNAL_SEGMENT_DIGEST_BYTES;
        if rest.len() < frame_len {
            break;
        }
        let payload = &rest[JOURNAL_SEGMENT_LENGTH_BYTES..JOURNAL_SEGMENT_LENGTH_BYTES + length];
        let digest = &rest[JOURNAL_SEGMENT_LENGTH_BYTES + length..frame_len];
        if segment_digest(length as u32, payload).as_slice() != digest {
            if frame_len == rest.len() {
                break;
            }
            return Err(AuthoringError::InvalidJournal(
                "journal segment checksum mismatch before the tail",
            ));
        }
        let value = collab_codec::decode_canonical_with_limits(payload, limits)?;
        total_values += count_values(&value);
        if total_values > limits.max_total_values as u64 {
            return Err(AuthoringError::JournalLimitExceeded {
                limit: DecodeLimit::TotalValues,
                actual: usize::try_from(total_values).unwrap_or(usize::MAX),
                maximum: limits.max_total_values,
            });
        }
        apply_segment(&mut journal, value, frame_len, &mut superseded_bytes)?;
        offset += frame_len;
    }
    let journal = journal.ok_or(AuthoringError::InvalidJournal(
        "journal header segment is missing",
    ))?;
    journal.validate()?;
    Ok(JournalReplay {
        journal,
        valid_len: offset as u64,
        superseded_bytes,
        total_values,
    })
}

fn apply_segment(
    journal: &mut Option<AuthoringJournal>,
    value: CborValue,
    frame_len: usize,
    superseded_bytes: &mut u64,
) -> Result<()> {
    let CborValue::Array(fields) = value else {
        return Err(AuthoringError::InvalidJournal(
            "journal segment must be an array",
        ));
    };
    let mut fields = fields.into_iter();
    let kind = take_u64(
        fields
            .next()
            .ok_or(AuthoringError::InvalidJournal("journal segment is empty"))?,
        "segment kind",
    )?;
    let rest: Vec<CborValue> = fields.collect();
    match kind {
        0 => {
            if journal.is_some() {
                return Err(AuthoringError::InvalidJournal(
                    "journal header segment repeats",
                ));
            }
            let [version, session, document, scope, actor] = <[CborValue; 5]>::try_from(rest)
                .map_err(|_| {
                    AuthoringError::InvalidJournal("journal header must contain five fields")
                })?;
            if take_u64(version, "format version")? != JOURNAL_FORMAT_VERSION {
                return Err(AuthoringError::InvalidJournal(
                    "unsupported journal format version",
                ));
            }
            let identity = AuthoringSessionIdentity {
                session_id: AuthoringSessionId::try_from_slice(&take_bytes(
                    session,
                    "session id",
                )?)?,
                document_id: DocumentId::try_from_slice(&take_bytes(document, "document id")?)?,
                scope_id: ScopeId::try_from_slice(&take_bytes(scope, "scope id")?)?,
                actor_id: ActorId::try_from_slice(&take_bytes(actor, "actor id")?)?,
            };
            *journal = Some(AuthoringJournal::new(identity));
        }
        1 => {
            let journal = journal.as_mut().ok_or(AuthoringError::InvalidJournal(
                "journal header segment must come first",
            ))?;
            let [sequence, change, durability, change_bytes] = <[CborValue; 4]>::try_from(rest)
                .map_err(|_| {
                    AuthoringError::InvalidJournal("reservation segment must contain four fields")
                })?;
            let actor_sequence = take_u64(sequence, "actor sequence")?;
            if actor_sequence != journal.next_sequence {
                return Err(AuthoringError::InvalidJournal(
                    "journal segment reserves a non-contiguous actor sequence",
                ));
            }
            let durability = match take_u64(durability, "durability")? {
                1 => DurabilityState::LocallyDurable,
                2 => DurabilityState::RemotelyDurable,
                _ => {
                    return Err(AuthoringError::InvalidJournal(
                        "persisted outbox durability must be local or remote durable",
                    ))
                }
            };
            let entry = OutboxEntry {
                actor_sequence,
                change_id: ChangeId::try_from_slice(&take_bytes(change, "change id")?)?,
                canonical_change: take_bytes(change_bytes, "change")?,
                durability,
            };
            validate_outbox_entry(journal.identity, &entry)?;
            journal.apply_reservation(entry)?;
        }
        2 => {
            let journal = journal.as_mut().ok_or(AuthoringError::InvalidJournal(
                "journal header segment must come first",
            ))?;
            let [change] = <[CborValue; 1]>::try_from(rest).map_err(|_| {
                AuthoringError::InvalidJournal("remote mark segment must contain one field")
            })?;
            let change_id = ChangeId::try_from_slice(&take_bytes(change, "change id")?)?;
            let sequence = journal.sequence_of(change_id)?;
            let durability = journal.outbox.get(&sequence).map(|entry| entry.durability);
            if durability != Some(DurabilityState::LocallyDurable) {
                return Err(AuthoringError::InvalidJournal(
                    "remote mark must follow a locally durable reservation",
                ));
            }
            journal.mark_remote(change_id)?;
            *superseded_bytes += frame_len as u64;
        }
        3 => {
            let journal = journal.as_mut().ok_or(AuthoringError::InvalidJournal(
                "journal header segment must come first",
            ))?;
            let [pruned] = <[CborValue; 1]>::try_from(rest).map_err(|_| {
                AuthoringError::InvalidJournal("prune segment must contain one field")
            })?;
            let target = take_u64(pruned, "pruned through")?;
            if journal.pruned_through == 0
                && journal.next_sequence == 1
                && journal.outbox.is_empty()
            {
                if target == 0 {
                    return Err(AuthoringError::InvalidJournal(
                        "prune watermark must be positive",
                    ));
                }
                let next = target.checked_add(1).ok_or(AuthoringError::InvalidJournal(
                    "pruned watermark overflows actor sequence",
                ))?;
                journal.pruned_through = target;
                journal.next_sequence = next;
            } else {
                journal.apply_prune_through(target)?;
                *superseded_bytes += frame_len as u64;
            }
        }
        _ => {
            return Err(AuthoringError::InvalidJournal(
                "unknown journal segment kind",
            ))
        }
    }
    Ok(())
}

fn take_bytes(value: CborValue, field: &'static str) -> Result<Vec<u8>> {
    match value {
        CborValue::Bytes(bytes) => Ok(bytes),
        _ => Err(AuthoringError::InvalidJournal(field)),
    }
}

fn take_u64(value: CborValue, field: &'static str) -> Result<u64> {
    match value {
        CborValue::Int(value) => {
            u64::try_from(value).map_err(|_| AuthoringError::InvalidJournal(field))
        }
        _ => Err(AuthoringError::InvalidJournal(field)),
    }
}

#[derive(Debug, Clone)]
pub struct PreparedProjectionAuthoringChange {
    preparation_epoch: Arc<()>,
    identity: AuthoringSessionIdentity,
    actor_sequence: u64,
    prepared: PreparedProjectionCommit,
}
impl PreparedProjectionAuthoringChange {
    pub fn actor_sequence(&self) -> u64 {
        self.actor_sequence
    }
    pub fn change_id(&self) -> ChangeId {
        self.prepared.change_id()
    }
    pub fn durability(&self) -> DurabilityState {
        DurabilityState::Local
    }
    pub fn preview(&self) -> collab_runtime::PreviewPatchSet {
        self.prepared.preview()
    }
    pub fn outbound_change(&self) -> &[u8] {
        self.prepared.outbound_change()
    }
}

#[derive(Debug, Clone)]
pub struct PreparedAuthoringChange {
    inner: PreparedProjectionAuthoringChange,
    result: CommitResult,
}
impl PreparedAuthoringChange {
    pub fn actor_sequence(&self) -> u64 {
        self.inner.actor_sequence
    }
    pub fn change_id(&self) -> ChangeId {
        self.result.change_id
    }
    pub fn durability(&self) -> DurabilityState {
        DurabilityState::Local
    }
    pub fn result(&self) -> &CommitResult {
        &self.result
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectionAuthoringCommit {
    pub result: ProjectionCommitResult,
    pub durability: DurabilityState,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthoringCommit {
    pub result: CommitResult,
    pub durability: DurabilityState,
}

#[derive(Debug)]
pub struct AuthoringSession<S: AuthoringStore> {
    preparation_epoch: Arc<()>,
    store: S,
    identity: AuthoringSessionIdentity,
    journal: AuthoringJournal,
    runtime: DocumentRuntime,
    needs_recovery: bool,
}

impl<S: AuthoringStore> AuthoringSession<S> {
    pub fn open(
        store: S,
        identity: AuthoringSessionIdentity,
        runtime: DocumentRuntime,
    ) -> Result<Self> {
        validate_runtime_identity(identity, &runtime)?;
        let journal = store.load_or_create(identity)?;
        let mut session = Self {
            preparation_epoch: Arc::new(()),
            store,
            identity,
            journal,
            runtime,
            needs_recovery: false,
        };
        session.recover_runtime()?;
        session.runtime = session.runtime.into_fresh_projection();
        Ok(session)
    }

    pub fn identity(&self) -> AuthoringSessionIdentity {
        self.identity
    }

    pub fn runtime(&self) -> &DocumentRuntime {
        &self.runtime
    }

    pub fn journal(&self) -> &AuthoringJournal {
        &self.journal
    }

    pub fn prepare(
        &self,
        metadata: TransactionMetadata,
        commands: &[Command],
    ) -> Result<PreparedAuthoringChange> {
        let cursor = self.runtime.projection_cursor();
        let checked: Vec<_> = commands
            .iter()
            .cloned()
            .map(|command| ProjectionCommand::AtRevision {
                cursor: cursor.clone(),
                command,
            })
            .collect();
        let inner = self.prepare_projected(metadata, &checked)?;
        let result = CommitResult {
            change_id: inner.prepared.change_id(),
            outbound_change: inner.prepared.outbound_change().to_vec(),
            patches: inner.prepared.preview().patches,
            state_hash: inner.prepared.candidate_state_hash()?,
            created: inner.prepared.created_identities()?,
        };
        Ok(PreparedAuthoringChange { inner, result })
    }

    pub fn prepare_projected(
        &self,
        metadata: TransactionMetadata,
        commands: &[ProjectionCommand],
    ) -> Result<PreparedProjectionAuthoringChange> {
        if self.needs_recovery {
            return Err(AuthoringError::SessionNeedsRecovery);
        }
        let prepared = self.runtime.prepare_projected(metadata, commands)?;
        let record = decode_change_record(prepared.outbound_change())?;
        let actor_sequence = record.body().actor_sequence();
        if record.body().document_id() != self.identity.document_id
            || record.body().scope_id() != self.identity.scope_id
            || record.body().actor_id() != self.identity.actor_id
            || actor_sequence != self.journal.next_sequence
        {
            return Err(AuthoringError::RuntimeIdentityMismatch);
        }
        Ok(PreparedProjectionAuthoringChange {
            preparation_epoch: Arc::clone(&self.preparation_epoch),
            identity: self.identity,
            actor_sequence,
            prepared,
        })
    }

    pub fn commit_projected(
        &mut self,
        metadata: TransactionMetadata,
        commands: &[ProjectionCommand],
    ) -> Result<ProjectionAuthoringCommit> {
        let prepared = self.prepare_projected(metadata, commands)?;
        self.commit_prepared_projected(prepared)
    }

    pub fn commit_prepared_projected(
        &mut self,
        prepared: PreparedProjectionAuthoringChange,
    ) -> Result<ProjectionAuthoringCommit> {
        self.commit_projected_with_crash(prepared, None)
    }

    pub fn commit(
        &mut self,
        metadata: TransactionMetadata,
        commands: &[Command],
    ) -> Result<AuthoringCommit> {
        let prepared = self.prepare(metadata, commands)?;
        self.commit_prepared_with_crash(prepared, None)
    }

    pub fn commit_prepared(
        &mut self,
        prepared: PreparedAuthoringChange,
    ) -> Result<AuthoringCommit> {
        self.commit_prepared_with_crash(prepared, None)
    }

    pub fn commit_with_crash(
        &mut self,
        metadata: TransactionMetadata,
        commands: &[Command],
        crash_point: CrashPoint,
    ) -> Result<AuthoringCommit> {
        let prepared = self.prepare(metadata, commands)?;
        self.commit_prepared_with_crash(prepared, Some(crash_point))
    }

    fn commit_prepared_with_crash(
        &mut self,
        prepared: PreparedAuthoringChange,
        crash_point: Option<CrashPoint>,
    ) -> Result<AuthoringCommit> {
        let result = prepared.result;
        let committed = self.commit_projected_with_crash(prepared.inner, crash_point)?;
        Ok(AuthoringCommit {
            result,
            durability: committed.durability,
        })
    }

    fn commit_projected_with_crash(
        &mut self,
        prepared: PreparedProjectionAuthoringChange,
        crash_point: Option<CrashPoint>,
    ) -> Result<ProjectionAuthoringCommit> {
        if self.needs_recovery {
            return Err(AuthoringError::SessionNeedsRecovery);
        }
        if !Arc::ptr_eq(&prepared.preparation_epoch, &self.preparation_epoch) {
            return Err(AuthoringError::StalePreparedChange);
        }
        if prepared.identity != self.identity
            || prepared.actor_sequence != self.journal.next_sequence
        {
            return Err(AuthoringError::SequenceConflict {
                expected: prepared.actor_sequence,
                actual: self.journal.next_sequence,
            });
        }
        self.runtime
            .validate_prepared_projection(&prepared.prepared)?;
        if crash_point == Some(CrashPoint::BeforeCounterReservation) {
            return Err(AuthoringError::InjectedCrash(
                CrashPoint::BeforeCounterReservation,
            ));
        }
        let entry = OutboxEntry {
            actor_sequence: prepared.actor_sequence,
            change_id: prepared.prepared.change_id(),
            canonical_change: prepared.prepared.outbound_change().to_vec(),
            durability: DurabilityState::LocallyDurable,
        };
        let mirror = entry.clone();
        if let Err(error) =
            self.store
                .reserve_and_enqueue(self.identity, prepared.actor_sequence, entry)
        {
            // A store failure can occur before or after durable replacement.
            // Fail closed until the journal is reloaded and reconciled.
            self.needs_recovery = true;
            return Err(error);
        }
        // The store accepted the reservation, and the session mirrors it. A mismatch
        // means this copy is stale, so the session fails closed until it is reloaded.
        if let Err(error) = self.journal.apply_reservation(mirror) {
            self.needs_recovery = true;
            return Err(error);
        }
        if crash_point == Some(CrashPoint::AfterCounterReservationBeforeLocalCommit) {
            self.needs_recovery = true;
            return Err(AuthoringError::InjectedCrash(
                CrashPoint::AfterCounterReservationBeforeLocalCommit,
            ));
        }
        // The store may already be durable: any installation failure must
        // block further work until exact journal replay reconciles it.
        self.needs_recovery = true;
        let result = self
            .runtime
            .install_prepared_projection(prepared.prepared)?;
        self.needs_recovery = false;
        let commit = ProjectionAuthoringCommit {
            result,
            durability: DurabilityState::LocallyDurable,
        };
        if crash_point == Some(CrashPoint::AfterLocalCommitBeforeReturn) {
            self.needs_recovery = true;
            return Err(AuthoringError::InjectedCrash(
                CrashPoint::AfterLocalCommitBeforeReturn,
            ));
        }
        Ok(commit)
    }

    pub fn recover_in_place(&mut self) -> Result<()> {
        self.needs_recovery = true;
        self.preparation_epoch = Arc::new(());
        self.journal = self.store.load_or_create(self.identity)?;
        self.recover_runtime()?;
        self.needs_recovery = false;
        Ok(())
    }

    pub fn acknowledge_remote(&mut self, change_id: ChangeId) -> Result<DurabilityState> {
        if self.needs_recovery {
            return Err(AuthoringError::SessionNeedsRecovery);
        }
        if self.journal.is_remotely_durable(change_id)? {
            return Ok(DurabilityState::RemotelyDurable);
        }
        if let Err(error) = self.store.mark_remotely_durable(self.identity, change_id) {
            // The acknowledgement write may have become durable before an
            // I/O error was reported, so reload before accepting more work.
            self.needs_recovery = true;
            return Err(error);
        }
        if let Err(error) = self.journal.mark_remote(change_id) {
            self.needs_recovery = true;
            return Err(error);
        }
        Ok(DurabilityState::RemotelyDurable)
    }

    pub fn prune_through_local_snapshot(&mut self, snapshot: &Snapshot) -> Result<usize> {
        if self.needs_recovery {
            return Err(AuthoringError::SessionNeedsRecovery);
        }
        if snapshot.document_id() != self.identity.document_id
            || snapshot.scope_id() != self.identity.scope_id
        {
            return Err(AuthoringError::RuntimeIdentityMismatch);
        }
        let covered = snapshot
            .version()
            .actor_max
            .get(&self.identity.actor_id)
            .copied()
            .unwrap_or(0);
        let old_pruned_through = self.journal.pruned_through;
        let max_sequence = covered.min(self.journal.next_sequence.saturating_sub(1));
        let mut target = old_pruned_through;
        let mut advancing = true;
        for sequence in (old_pruned_through + 1)..=max_sequence {
            let entry = self
                .journal
                .outbox
                .get(&sequence)
                .ok_or(AuthoringError::MissingOutboxSequence(sequence))?;
            match snapshot
                .actor_clock()
                .get(&(self.identity.actor_id, sequence))
            {
                Some(&snapshot_change_id) if snapshot_change_id != entry.change_id => {
                    return Err(AuthoringError::RuntimeFork {
                        sequence,
                        durable: entry.change_id,
                        runtime: snapshot_change_id,
                    });
                }
                Some(_) if advancing && entry.durability == DurabilityState::RemotelyDurable => {
                    target = sequence;
                }
                _ => {
                    advancing = false;
                }
            }
        }
        if target <= old_pruned_through {
            return Ok(0);
        }
        if let Err(error) = self
            .store
            .prune_remotely_durable_through(self.identity, target)
        {
            self.needs_recovery = true;
            return Err(error);
        }
        if let Err(error) = self.journal.apply_prune_through(target) {
            self.needs_recovery = true;
            return Err(error);
        }
        Ok((target - old_pruned_through) as usize)
    }

    /// Returns the canonical `ChangeRecord` bytes of all unacknowledged (`LocallyDurable`) outbox
    /// entries in ascending `actor_sequence` order (`SPEC-016` / `ADR-0026`).
    pub fn unacknowledged_outbox_changes(&self) -> Vec<Vec<u8>> {
        self.journal
            .outbox
            .values()
            .filter(|entry| entry.durability == DurabilityState::LocallyDurable)
            .map(|entry| entry.canonical_change.clone())
            .collect()
    }

    /// Compiles this session's unacknowledged (`LocallyDurable`) outbox entries against
    /// `sealed_snapshot` into a deterministic `SuccessorReapplyPlan` targeting
    /// `(successor_document_id, successor_scope_id)`.
    pub fn plan_successor_reapplication(
        &self,
        sealed_snapshot: &Snapshot,
        successor_document_id: DocumentId,
        successor_scope_id: ScopeId,
    ) -> Result<SuccessorReapplyPlan> {
        if self.needs_recovery {
            return Err(AuthoringError::SessionNeedsRecovery);
        }
        if sealed_snapshot.document_id() != self.identity.document_id
            || sealed_snapshot.scope_id() != self.identity.scope_id
        {
            return Err(AuthoringError::RuntimeIdentityMismatch);
        }
        let unacked = self.unacknowledged_outbox_changes();
        Ok(plan_refused_changes_reapplication(
            sealed_snapshot,
            successor_document_id,
            successor_scope_id,
            &unacked,
        )?)
    }

    /// Durably reserves, enqueues, and installs `plan` onto this successor `AuthoringSession`
    /// using the session's persist-before-install journal discipline (`SPEC-016` / `ADR-0026`).
    pub fn apply_reapply_plan(
        &mut self,
        plan: &SuccessorReapplyPlan,
        metadata: TransactionMetadata,
    ) -> Result<Vec<AuthoringCommit>> {
        if self.needs_recovery {
            return Err(AuthoringError::SessionNeedsRecovery);
        }
        validate_runtime_identity(self.identity, &self.runtime)?;

        // Pre-validate the entire plan (including multi-chunk > 512 steps) on an O(1) runtime
        // clone before reserving any journal sequence or mutating `self.runtime`.
        {
            let mut probe = self.runtime.clone();
            probe.apply_reapply_plan_deferred_hash(plan, metadata.clone())?;
        }

        let Self {
            preparation_epoch,
            store,
            identity,
            journal,
            runtime,
            needs_recovery,
        } = self;

        let outcome = runtime.apply_reapply_plan_gated_deferred_hash::<AuthoringError>(
            plan,
            metadata,
            BudgetLimit::LocalReserve,
            false,
            |records| {
                for record in records {
                    let expected_seq = journal.next_sequence;
                    if record.body().document_id() != identity.document_id
                        || record.body().scope_id() != identity.scope_id
                        || record.body().actor_id() != identity.actor_id
                        || record.body().actor_sequence() != expected_seq
                    {
                        return Err(AuthoringError::RuntimeIdentityMismatch);
                    }
                    let entry = OutboxEntry {
                        actor_sequence: expected_seq,
                        change_id: record.id(),
                        canonical_change: record.canonical_bytes().to_vec(),
                        durability: DurabilityState::LocallyDurable,
                    };
                    let mirror = entry.clone();
                    if let Err(err) = store.reserve_and_enqueue(*identity, expected_seq, entry) {
                        *needs_recovery = true;
                        return Err(err);
                    }
                    if let Err(err) = journal.apply_reservation(mirror) {
                        *needs_recovery = true;
                        return Err(err);
                    }
                    *preparation_epoch = Arc::new(());
                }
                Ok(())
            },
        );

        let deferred = match outcome {
            Ok(items) => items,
            Err(StagedCommitError::Runtime(err)) => return Err(AuthoringError::Runtime(err)),
            Err(StagedCommitError::ConflictingDefinitions) => {
                return Err(AuthoringError::Runtime(CollabError::ComponentKernel(
                    collab_types::ComponentKernelError::ComponentDefinitionConflict,
                )))
            }
            Err(StagedCommitError::Persist(err)) => return Err(err),
        };
        if deferred.is_empty() {
            return Ok(Vec::new());
        }
        let state_hash = self.runtime.state_hash()?;
        Ok(deferred
            .into_iter()
            .map(|item| AuthoringCommit {
                result: CommitResult {
                    change_id: item.change_id,
                    outbound_change: item.outbound_change,
                    patches: item.patches,
                    state_hash,
                    created: item.created,
                },
                durability: DurabilityState::LocallyDurable,
            })
            .collect())
    }

    pub fn into_runtime(self) -> DocumentRuntime {
        self.runtime
    }

    fn recover_runtime(&mut self) -> Result<()> {
        validate_runtime_identity(self.identity, &self.runtime)?;
        self.journal.validate()?;
        let runtime_max = self
            .runtime
            .graph()
            .version()
            .actor_max
            .get(&self.identity.actor_id)
            .copied()
            .unwrap_or(0);
        if runtime_max < self.journal.pruned_through {
            return Err(AuthoringError::StaleLocalCheckpoint {
                pruned_through: self.journal.pruned_through,
                runtime_max,
            });
        }
        let runtime_next = runtime_next_sequence(&self.runtime, self.identity.actor_id)?;
        if self.journal.next_sequence < runtime_next {
            return Err(AuthoringError::CounterRollback {
                durable_next: self.journal.next_sequence,
                runtime_next,
            });
        }
        for (sequence, entry) in &self.journal.outbox {
            match self
                .runtime
                .graph()
                .change_id_for_actor_clock(self.identity.actor_id, *sequence)
            {
                Some(change_id) if change_id == entry.change_id => continue,
                Some(change_id) => {
                    return Err(AuthoringError::RuntimeFork {
                        sequence: *sequence,
                        durable: entry.change_id,
                        runtime: change_id,
                    })
                }
                None => {
                    self.runtime
                        .apply_change_deferred_hash(&entry.canonical_change)?;
                    // Other actors may legitimately have unresolved changes.
                    // Recovery depends only on this journal entry being accepted.
                    if self
                        .runtime
                        .graph()
                        .change_id_for_actor_clock(self.identity.actor_id, *sequence)
                        != Some(entry.change_id)
                    {
                        return Err(AuthoringError::RecoveryIncomplete {
                            expected_next: self.journal.next_sequence,
                            actual_next: runtime_next_sequence(
                                &self.runtime,
                                self.identity.actor_id,
                            )?,
                        });
                    }
                }
            }
        }
        let actual_next = runtime_next_sequence(&self.runtime, self.identity.actor_id)?;
        if actual_next != self.journal.next_sequence {
            return Err(AuthoringError::RecoveryIncomplete {
                expected_next: self.journal.next_sequence,
                actual_next,
            });
        }
        Ok(())
    }
}

fn validate_runtime_identity(
    identity: AuthoringSessionIdentity,
    runtime: &DocumentRuntime,
) -> Result<()> {
    if runtime.document_id() != identity.document_id
        || runtime.scope_id() != identity.scope_id
        || runtime.actor_id() != identity.actor_id
    {
        return Err(AuthoringError::RuntimeIdentityMismatch);
    }
    Ok(())
}

fn runtime_next_sequence(runtime: &DocumentRuntime, actor_id: ActorId) -> Result<u64> {
    runtime
        .graph()
        .version()
        .actor_max
        .get(&actor_id)
        .copied()
        .unwrap_or(0)
        .checked_add(1)
        .ok_or(AuthoringError::SequenceExhausted)
}

#[cfg(test)]
mod journal_segment_tests {
    use std::cell::Cell;
    use std::sync::atomic::{AtomicU64, Ordering};

    use collab_types::{TextId, TransactionMetadata};

    use super::*;

    fn identity(byte: u8) -> AuthoringSessionIdentity {
        AuthoringSessionIdentity {
            session_id: AuthoringSessionId::from_bytes([byte; 16]),
            document_id: DocumentId::from_bytes([1; 16]),
            scope_id: ScopeId::from_bytes([2; 16]),
            actor_id: ActorId::from_bytes([3; 16]),
        }
    }

    fn runtime(identity: AuthoringSessionIdentity) -> DocumentRuntime {
        DocumentRuntime::new(identity.document_id, identity.scope_id, identity.actor_id)
    }

    /// The root text that the first change of `actor_id` creates (ADR-0022 decision 2.3, RT1): its
    /// identity is derived from the first operation of the first change, so a host that puts
    /// `CreateRootText` first in that change names it in the same change (rule I4).
    fn first_root(actor_id: ActorId) -> TextId {
        collab_history::root_text_id_for_create(
            collab_types::OperationId::new(actor_id, 1, 0).unwrap(),
        )
        .unwrap()
    }

    fn insert(index: usize, text: &str) -> Command {
        insert_by(ActorId::from_bytes([3; 16]), index, text)
    }

    /// An insert into the root text that the first change of `actor_id` creates.
    fn insert_by(actor_id: ActorId, index: usize, text: &str) -> Command {
        Command::InsertText {
            text_id: first_root(actor_id),
            scalar_index: index,
            text: text.into(),
        }
    }

    /// The commands of the insert at `index` of a chain that starts at scalar 0: the first insert
    /// creates the root text that every later insert names.
    fn insert_chain(index: usize, text: &str) -> Vec<Command> {
        insert_chain_by(ActorId::from_bytes([3; 16]), index, text)
    }

    fn insert_chain_by(actor_id: ActorId, index: usize, text: &str) -> Vec<Command> {
        let mut commands = Vec::with_capacity(2);
        if index == 0 {
            commands.push(Command::CreateRootText);
        }
        commands.push(insert_by(actor_id, index, text));
        commands
    }

    fn temp_dir(label: &str) -> PathBuf {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        std::env::temp_dir().join(format!(
            "arcanine-journal-segments-{label}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ))
    }

    fn journal_file(root: &Path, identity: AuthoringSessionIdentity) -> PathBuf {
        root.join(format!("{}.cbor", identity.session_id.to_hex()))
    }

    fn reset_counters() {
        journal_io::APPENDED_BYTES.with(|count| count.set(0));
        journal_io::SYNCS.with(|count| count.set(0));
        journal_io::COMPACTIONS.with(|count| count.set(0));
        journal_io::CHANGE_DECODES.with(|count| count.set(0));
    }

    fn frame_len_at(bytes: &[u8], offset: usize) -> usize {
        let length = u32::from_be_bytes(bytes[offset..offset + 4].try_into().unwrap()) as usize;
        offset + 4 + length + JOURNAL_SEGMENT_DIGEST_BYTES
    }

    #[test]
    fn torn_tail_at_every_offset_of_the_last_segment_recovers_the_previous_state() {
        let identity = identity(31);
        let root = temp_dir("torn-tail");
        let (before_bytes, before_journal, after_bytes, after_journal) = {
            let store = FileAuthoringStore::open(&root).unwrap();
            let path = journal_file(&root, identity);
            let mut session =
                AuthoringSession::open(store.clone(), identity, runtime(identity)).unwrap();
            session
                .commit(TransactionMetadata::default(), &insert_chain(0, "a"))
                .unwrap();
            session
                .commit(TransactionMetadata::default(), &[insert(1, "b")])
                .unwrap();
            let before_bytes = fs::read(&path).unwrap();
            let before_journal = session.journal().clone();
            session
                .commit(TransactionMetadata::default(), &[insert(2, "c")])
                .unwrap();
            let after_bytes = fs::read(&path).unwrap();
            (
                before_bytes,
                before_journal,
                after_bytes,
                session.journal().clone(),
            )
        };
        let path = journal_file(&root, identity);
        let last_segment = after_bytes[before_bytes.len()..].to_vec();
        assert!(!last_segment.is_empty());
        for offset in 0..last_segment.len() {
            let mut torn = before_bytes.clone();
            torn.extend_from_slice(&last_segment[..offset]);
            fs::write(&path, &torn).unwrap();
            let store = FileAuthoringStore::open(&root).unwrap();
            assert_eq!(
                store.load_or_create(identity).unwrap(),
                before_journal,
                "torn tail at offset {offset} must recover the previous commit"
            );
            drop(store);
            assert_eq!(
                fs::read(&path).unwrap(),
                before_bytes,
                "torn tail at offset {offset} must be truncated"
            );
        }
        fs::write(&path, &after_bytes).unwrap();
        let store = FileAuthoringStore::open(&root).unwrap();
        assert_eq!(store.load_or_create(identity).unwrap(), after_journal);
        drop(store);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn commit_appends_one_segment_with_one_sync_whatever_the_journal_size() {
        let identity = identity(32);
        let root = temp_dir("write-cost");
        let store = FileAuthoringStore::open(&root).unwrap();
        let path = journal_file(&root, identity);
        let mut session =
            AuthoringSession::open(store.clone(), identity, runtime(identity)).unwrap();
        for index in 0..1000 {
            reset_counters();
            session
                .commit(TransactionMetadata::default(), &insert_chain(index, "x"))
                .unwrap();
            let appended = journal_io::APPENDED_BYTES.with(Cell::get);
            let syncs = journal_io::SYNCS.with(Cell::get);
            let change_len = session
                .journal()
                .outbox()
                .values()
                .next_back()
                .unwrap()
                .canonical_change()
                .len() as u64;
            assert_eq!(syncs, 1, "commit {index} syncs exactly once");
            assert_eq!(journal_io::COMPACTIONS.with(Cell::get), 0);
            assert!(
                appended <= change_len + 256,
                "commit {index} appended {appended} bytes for a {change_len}-byte change"
            );
        }
        assert!(fs::metadata(&path).unwrap().len() > 1000 * 100);
        drop(session);
        drop(store);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn checksum_failure_before_the_tail_fails_closed() {
        let identity = identity(33);
        let root = temp_dir("mid-checksum");
        let store = FileAuthoringStore::open(&root).unwrap();
        let path = journal_file(&root, identity);
        let mut session =
            AuthoringSession::open(store.clone(), identity, runtime(identity)).unwrap();
        session
            .commit(TransactionMetadata::default(), &insert_chain(0, "a"))
            .unwrap();
        session
            .commit(TransactionMetadata::default(), &[insert(1, "b")])
            .unwrap();
        drop(session);
        drop(store);
        let mut bytes = fs::read(&path).unwrap();
        bytes[5] ^= 0x01;
        fs::write(&path, &bytes).unwrap();
        let store = FileAuthoringStore::open(&root).unwrap();
        let error = store.load_or_create(identity).unwrap_err();
        assert!(
            matches!(error, AuthoringError::InvalidJournal(_)),
            "{error:?}"
        );
        drop(store);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn segment_length_above_the_ceiling_is_refused_before_allocation() {
        let identity = identity(34);
        let root = temp_dir("length-ceiling");
        let store = FileAuthoringStore::open(&root).unwrap();
        fs::write(
            journal_file(&root, identity),
            [0xFF, 0xFF, 0xFF, 0xFF, 1, 2, 3, 4],
        )
        .unwrap();
        let error = store.load_or_create(identity).unwrap_err();
        assert!(
            matches!(error, AuthoringError::InvalidJournal(_)),
            "{error:?}"
        );
        drop(store);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn version_one_whole_journal_layout_is_refused() {
        let identity = identity(35);
        let root = temp_dir("v1-layout");
        let store = FileAuthoringStore::open(&root).unwrap();
        let v1 = collab_codec::encode(&CborValue::Array(vec![CborValue::Int(1); 7])).unwrap();
        fs::write(journal_file(&root, identity), v1).unwrap();
        assert!(store.load_or_create(identity).is_err());
        drop(store);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn remote_durability_keeps_every_outbox_entry_across_restart() {
        let identity = identity(36);
        let root = temp_dir("remote-keeps");
        let store = FileAuthoringStore::open(&root).unwrap();
        let mut session =
            AuthoringSession::open(store.clone(), identity, runtime(identity)).unwrap();
        session
            .commit(TransactionMetadata::default(), &insert_chain(0, "a"))
            .unwrap();
        let change_id = session
            .journal()
            .outbox()
            .values()
            .next()
            .unwrap()
            .change_id();
        assert_eq!(
            session.acknowledge_remote(change_id).unwrap(),
            DurabilityState::RemotelyDurable
        );
        let before = session.journal().clone();
        assert_eq!(before.outbox().len(), 1);
        drop(session);
        drop(store);
        let reopened = FileAuthoringStore::open(&root).unwrap();
        assert_eq!(reopened.load_or_create(identity).unwrap(), before);
        drop(reopened);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn compaction_rewrites_superseded_marks_and_keeps_every_entry() {
        let identity = identity(37);
        let root = temp_dir("compaction");
        let store = FileAuthoringStore::open(&root)
            .unwrap()
            .with_compaction_floor(1);
        let mut session =
            AuthoringSession::open(store.clone(), identity, runtime(identity)).unwrap();
        let mut ids = Vec::new();
        for index in 0..8 {
            session
                .commit(TransactionMetadata::default(), &insert_chain(index, "x"))
                .unwrap();
            ids.push(
                session
                    .journal()
                    .outbox()
                    .values()
                    .next_back()
                    .unwrap()
                    .change_id(),
            );
        }
        reset_counters();
        for id in &ids[..6] {
            session.acknowledge_remote(*id).unwrap();
        }
        assert!(journal_io::COMPACTIONS.with(Cell::get) >= 1);
        let journal = session.journal().clone();
        assert_eq!(journal.outbox().len(), 8);
        drop(session);
        drop(store);
        let reopened = FileAuthoringStore::open(&root).unwrap();
        assert_eq!(reopened.load_or_create(identity).unwrap(), journal);
        drop(reopened);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn segment_that_skips_an_actor_sequence_is_refused() {
        let identity = identity(38);
        let root = temp_dir("skipped-sequence");
        let store = FileAuthoringStore::open(&root).unwrap();
        let mut session =
            AuthoringSession::open(store.clone(), identity, runtime(identity)).unwrap();
        session
            .commit(TransactionMetadata::default(), &insert_chain(0, "a"))
            .unwrap();
        session
            .commit(TransactionMetadata::default(), &[insert(1, "b")])
            .unwrap();
        drop(session);
        drop(store);
        let path = journal_file(&root, identity);
        let bytes = fs::read(&path).unwrap();
        let header_end = frame_len_at(&bytes, 0);
        let first_reserve_end = frame_len_at(&bytes, header_end);
        let mut skipped = bytes[..header_end].to_vec();
        skipped.extend_from_slice(&bytes[first_reserve_end..]);
        fs::write(&path, skipped).unwrap();
        let store = FileAuthoringStore::open(&root).unwrap();
        assert!(matches!(
            store.load_or_create(identity).unwrap_err(),
            AuthoringError::InvalidJournal(_)
        ));
        drop(store);
        fs::remove_dir_all(root).unwrap();
    }

    fn decodes() -> u64 {
        journal_io::CHANGE_DECODES.with(Cell::get)
    }

    fn reservation(prepared: &PreparedAuthoringChange) -> OutboxEntry {
        OutboxEntry {
            actor_sequence: prepared.actor_sequence(),
            change_id: prepared.change_id(),
            canonical_change: prepared.result().outbound_change.clone(),
            durability: DurabilityState::LocallyDurable,
        }
    }

    #[test]
    fn commit_decodes_are_constant_across_journal_sizes() {
        let identity = identity(45);
        let root = temp_dir("decode-cost");
        let store = FileAuthoringStore::open(&root).unwrap();
        let mut session =
            AuthoringSession::open(store.clone(), identity, runtime(identity)).unwrap();
        for index in 0..1000 {
            reset_counters();
            session
                .commit(TransactionMetadata::default(), &insert_chain(index, "x"))
                .unwrap();
            assert_eq!(
                decodes(),
                2,
                "commit {index} at journal size {} decodes only the new change: once in prepare and once in the reservation",
                index + 1
            );
        }
        drop(session);
        drop(store);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn acknowledgement_decodes_are_constant_and_indexed() {
        let identity = identity(46);
        let root = temp_dir("ack-cost");
        let store = FileAuthoringStore::open(&root).unwrap();
        let mut session =
            AuthoringSession::open(store.clone(), identity, runtime(identity)).unwrap();
        let mut ids = Vec::new();
        let mut decodes_at_ten = 0;
        for index in 0..1000 {
            session
                .commit(TransactionMetadata::default(), &insert_chain(index, "x"))
                .unwrap();
            ids.push(
                session
                    .journal()
                    .outbox()
                    .values()
                    .next_back()
                    .unwrap()
                    .change_id(),
            );
            if index == 9 {
                reset_counters();
                session.acknowledge_remote(ids[0]).unwrap();
                decodes_at_ten = decodes();
            }
        }
        assert_eq!(
            decodes_at_ten, 1,
            "an acknowledgement at ten entries decodes only the changed entry"
        );
        for id in ids[1..999].iter().rev() {
            reset_counters();
            session.acknowledge_remote(*id).unwrap();
            assert_eq!(
                decodes(),
                1,
                "an acknowledgement at a large journal decodes only the changed entry"
            );
        }
        reset_counters();
        session.acknowledge_remote(ids[999]).unwrap();
        assert_eq!(decodes(), 1);
        assert!(session
            .journal()
            .outbox()
            .values()
            .all(|entry| entry.durability() == DurabilityState::RemotelyDurable));
        let journal = session.journal().clone();
        drop(session);
        drop(store);
        let reopened = FileAuthoringStore::open(&root).unwrap();
        assert_eq!(reopened.load_or_create(identity).unwrap(), journal);
        drop(reopened);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn failed_append_drops_the_cached_state_and_the_next_operation_reloads() {
        let identity = identity(41);
        let root = temp_dir("failed-append");
        let store = FileAuthoringStore::open(&root).unwrap();
        let mut session =
            AuthoringSession::open(store.clone(), identity, runtime(identity)).unwrap();
        session
            .commit(TransactionMetadata::default(), &insert_chain(0, "a"))
            .unwrap();
        let second = session
            .prepare(TransactionMetadata::default(), &[insert(1, "b")])
            .unwrap();
        let entry = reservation(&second);
        journal_io::FAULT.with(|fault| fault.set(Some(journal_io::Fault::AfterDurableAppend)));
        let error = store
            .reserve_and_enqueue(identity, 2, entry.clone())
            .unwrap_err();
        assert!(matches!(error, AuthoringError::Io(_)), "{error:?}");
        assert!(
            !store
                .state
                .lock()
                .unwrap()
                .contains_key(&identity.session_id),
            "a failed append must drop the cached journal"
        );
        let durable = store.load_or_create(identity).unwrap();
        assert_eq!(durable.next_sequence(), 3);
        assert_eq!(durable.outbox()[&2], entry);
        drop(session);
        drop(store);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn rollback_failure_is_propagated_and_the_next_operation_recovers_the_tail() {
        let identity = identity(42);
        let root = temp_dir("rollback-failure");
        let store = FileAuthoringStore::open(&root).unwrap();
        let path = journal_file(&root, identity);
        let mut session =
            AuthoringSession::open(store.clone(), identity, runtime(identity)).unwrap();
        session
            .commit(TransactionMetadata::default(), &insert_chain(0, "a"))
            .unwrap();
        let clean = fs::read(&path).unwrap();
        let second = session
            .prepare(TransactionMetadata::default(), &[insert(1, "b")])
            .unwrap();
        let entry = reservation(&second);
        journal_io::FAULT
            .with(|fault| fault.set(Some(journal_io::Fault::PartialAppendRollbackFails)));
        let error = store
            .reserve_and_enqueue(identity, 2, entry.clone())
            .unwrap_err();
        assert!(
            matches!(&error, AuthoringError::Io(message) if message.contains("rollback failed")),
            "the rollback failure must be propagated: {error:?}"
        );
        assert!(
            fs::read(&path).unwrap().len() > clean.len(),
            "the injected partial append must leave torn bytes behind"
        );
        store
            .reserve_and_enqueue(identity, 2, entry.clone())
            .expect("the retry reloads the journal and truncates the torn tail before it appends");
        drop(session);
        drop(store);
        let reopened = FileAuthoringStore::open(&root).unwrap();
        let journal = reopened.load_or_create(identity).unwrap();
        assert_eq!(journal.next_sequence(), 3);
        assert_eq!(journal.outbox()[&2], entry);
        drop(reopened);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn compaction_is_admitted_when_it_makes_the_mark_admissible() {
        let identity = identity(43);
        let root = temp_dir("compaction-admission");
        let path = journal_file(&root, identity);
        let mut ids = Vec::new();
        let limit = {
            let store = FileAuthoringStore::open(&root).unwrap();
            let mut session =
                AuthoringSession::open(store.clone(), identity, runtime(identity)).unwrap();
            for index in 0..3 {
                session
                    .commit(TransactionMetadata::default(), &insert_chain(index, "x"))
                    .unwrap();
                ids.push(
                    session
                        .journal()
                        .outbox()
                        .values()
                        .next_back()
                        .unwrap()
                        .change_id(),
                );
            }
            fs::metadata(&path).unwrap().len() as usize
        };
        let store = FileAuthoringStore::open_with_limits(&root, DecodeLimits::snapshot(limit))
            .unwrap()
            .with_compaction_floor(1);
        let mut session =
            AuthoringSession::open(store.clone(), identity, runtime(identity)).unwrap();
        reset_counters();
        session.acknowledge_remote(ids[0]).expect(
            "a mark that compaction makes admissible must not be refused by its appended size",
        );
        assert_eq!(journal_io::COMPACTIONS.with(Cell::get), 1);
        assert_eq!(fs::metadata(&path).unwrap().len() as usize, limit);
        drop(session);
        drop(store);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn unknown_remote_mark_is_an_invalid_journal() {
        let identity = identity(47);
        let root = temp_dir("unknown-mark");
        let store = FileAuthoringStore::open(&root).unwrap();
        let mut session =
            AuthoringSession::open(store.clone(), identity, runtime(identity)).unwrap();
        session
            .commit(TransactionMetadata::default(), &insert_chain(0, "a"))
            .unwrap();
        let path = journal_file(&root, identity);
        let before = fs::read(&path).unwrap();
        let unknown = ChangeId::from_bytes([9; 32]);
        assert!(matches!(
            session.acknowledge_remote(unknown),
            Err(AuthoringError::InvalidJournal(_))
        ));
        assert_eq!(
            fs::read(&path).unwrap(),
            before,
            "a rejected acknowledgement writes nothing"
        );
        let (mark, _) = frame_payload(&remote_mark_payload(unknown)).unwrap();
        let mut replayed = before;
        replayed.extend_from_slice(&mark);
        fs::write(&path, &replayed).unwrap();
        drop(session);
        drop(store);
        let reopened = FileAuthoringStore::open(&root).unwrap();
        assert!(matches!(
            reopened.load_or_create(identity).unwrap_err(),
            AuthoringError::InvalidJournal(_)
        ));
        drop(reopened);
        fs::remove_dir_all(root).unwrap();
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU64, Ordering};

    use collab_types::{TextId, TransactionMetadata};

    use super::*;

    fn identity(byte: u8) -> AuthoringSessionIdentity {
        AuthoringSessionIdentity {
            session_id: AuthoringSessionId::from_bytes([byte; 16]),
            document_id: DocumentId::from_bytes([1; 16]),
            scope_id: ScopeId::from_bytes([2; 16]),
            actor_id: ActorId::from_bytes([3; 16]),
        }
    }

    fn runtime(identity: AuthoringSessionIdentity) -> DocumentRuntime {
        DocumentRuntime::new(identity.document_id, identity.scope_id, identity.actor_id)
    }

    /// The root text that the first change of `actor_id` creates (ADR-0022 decision 2.3, RT1): its
    /// identity is derived from the first operation of the first change, so a host that puts
    /// `CreateRootText` first in that change names it in the same change (rule I4).
    fn first_root(actor_id: ActorId) -> TextId {
        collab_history::root_text_id_for_create(
            collab_types::OperationId::new(actor_id, 1, 0).unwrap(),
        )
        .unwrap()
    }

    /// The text of the sessions of this module: the root text that the actor of `identity` creates.
    fn root_text() -> TextId {
        first_root(ActorId::from_bytes([3; 16]))
    }

    fn insert(index: usize, text: &str) -> Command {
        insert_by(ActorId::from_bytes([3; 16]), index, text)
    }

    /// An insert into the root text that the first change of `actor_id` creates.
    fn insert_by(actor_id: ActorId, index: usize, text: &str) -> Command {
        Command::InsertText {
            text_id: first_root(actor_id),
            scalar_index: index,
            text: text.into(),
        }
    }

    /// The commands of the insert at `index` of a chain that starts at scalar 0: the first insert
    /// creates the root text that every later insert names.
    fn insert_chain(index: usize, text: &str) -> Vec<Command> {
        insert_chain_by(ActorId::from_bytes([3; 16]), index, text)
    }

    fn insert_chain_by(actor_id: ActorId, index: usize, text: &str) -> Vec<Command> {
        let mut commands = Vec::with_capacity(2);
        if index == 0 {
            commands.push(Command::CreateRootText);
        }
        commands.push(insert_by(actor_id, index, text));
        commands
    }

    /// The projected commands of the insert at `index` of a chain that starts at scalar 0.
    fn projected_chain(
        cursor: &collab_runtime::ProjectionCursor,
        index: usize,
        text: &str,
    ) -> Vec<ProjectionCommand> {
        insert_chain(index, text)
            .into_iter()
            .map(|command| ProjectionCommand::AtRevision {
                cursor: cursor.clone(),
                command,
            })
            .collect()
    }

    fn temp_dir(label: &str) -> PathBuf {
        static NEXT: AtomicU64 = AtomicU64::new(1);
        std::env::temp_dir().join(format!(
            "arcanine-authoring-{label}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ))
    }

    #[test]
    fn prepared_change_is_local_and_does_not_advance_state() {
        let identity = identity(10);
        let store = MemoryAuthoringStore::default();
        let session = AuthoringSession::open(store, identity, runtime(identity)).unwrap();
        let prepared = session
            .prepare(TransactionMetadata::default(), &insert_chain(0, "a"))
            .unwrap();

        assert_eq!(prepared.durability(), DurabilityState::Local);
        assert_eq!(prepared.actor_sequence(), 1);
        assert_eq!(session.journal().next_sequence(), 1);
        assert_eq!(session.runtime().visible_text(root_text()), "");
    }

    #[test]
    fn local_commit_is_durable_before_becoming_visible() {
        let identity = identity(11);
        let store = MemoryAuthoringStore::default();
        let mut session = AuthoringSession::open(store, identity, runtime(identity)).unwrap();
        let commit = session
            .commit(TransactionMetadata::default(), &insert_chain(0, "a"))
            .unwrap();

        assert_eq!(commit.durability, DurabilityState::LocallyDurable);
        assert_eq!(session.journal().next_sequence(), 2);
        assert_eq!(
            session.journal().outbox()[&1].durability(),
            DurabilityState::LocallyDurable
        );
        assert_eq!(session.runtime().visible_text(root_text()), "a");
    }

    #[test]
    fn crash_before_reservation_mutates_nothing() {
        let identity = identity(12);
        let store = MemoryAuthoringStore::default();
        let mut session =
            AuthoringSession::open(store.clone(), identity, runtime(identity)).unwrap();
        let error = session
            .commit_with_crash(
                TransactionMetadata::default(),
                &insert_chain(0, "a"),
                CrashPoint::BeforeCounterReservation,
            )
            .unwrap_err();
        assert_eq!(
            error,
            AuthoringError::InjectedCrash(CrashPoint::BeforeCounterReservation)
        );
        let recovered = AuthoringSession::open(store, identity, runtime(identity)).unwrap();
        assert_eq!(recovered.journal().next_sequence(), 1);
    }

    #[test]
    fn crash_after_reservation_recovers_the_exact_change_without_a_gap() {
        let identity = identity(13);
        let store = MemoryAuthoringStore::default();
        let mut session =
            AuthoringSession::open(store.clone(), identity, runtime(identity)).unwrap();
        session
            .commit_with_crash(
                TransactionMetadata::default(),
                &insert_chain(0, "a"),
                CrashPoint::AfterCounterReservationBeforeLocalCommit,
            )
            .unwrap_err();

        let mut recovered = AuthoringSession::open(store, identity, runtime(identity)).unwrap();
        assert_eq!(recovered.runtime().visible_text(root_text()), "a");
        let second = recovered
            .commit(TransactionMetadata::default(), &[insert(1, "b")])
            .unwrap();
        assert_eq!(
            ChangeRecord::decode(&second.result.outbound_change)
                .unwrap()
                .body()
                .actor_sequence(),
            2
        );
    }

    #[test]
    fn crash_after_local_commit_replays_idempotently() {
        let identity = identity(14);
        let store = MemoryAuthoringStore::default();
        let mut session =
            AuthoringSession::open(store.clone(), identity, runtime(identity)).unwrap();
        session
            .commit_with_crash(
                TransactionMetadata::default(),
                &insert_chain(0, "a"),
                CrashPoint::AfterLocalCommitBeforeReturn,
            )
            .unwrap_err();

        let recovered = AuthoringSession::open(store, identity, runtime(identity)).unwrap();
        assert_eq!(recovered.journal().next_sequence(), 2);
        assert_eq!(recovered.runtime().visible_text(root_text()), "a");
    }

    #[test]
    fn remote_acknowledgement_is_durable_across_restart() {
        let identity = identity(15);
        let store = MemoryAuthoringStore::default();
        let mut session =
            AuthoringSession::open(store.clone(), identity, runtime(identity)).unwrap();
        let commit = session
            .commit(TransactionMetadata::default(), &insert_chain(0, "a"))
            .unwrap();
        assert_eq!(
            session.acknowledge_remote(commit.result.change_id).unwrap(),
            DurabilityState::RemotelyDurable
        );

        let recovered = AuthoringSession::open(store, identity, runtime(identity)).unwrap();
        assert_eq!(
            recovered.journal().outbox()[&1].durability(),
            DurabilityState::RemotelyDurable
        );
    }

    #[test]
    fn competing_sessions_cannot_reuse_one_actor_sequence() {
        let identity = identity(16);
        let store = MemoryAuthoringStore::default();
        let mut first = AuthoringSession::open(store.clone(), identity, runtime(identity)).unwrap();
        let mut second =
            AuthoringSession::open(store.clone(), identity, runtime(identity)).unwrap();
        first
            .commit(TransactionMetadata::default(), &insert_chain(0, "a"))
            .unwrap();
        let error = second
            .commit(TransactionMetadata::default(), &insert_chain(0, "b"))
            .unwrap_err();
        assert_eq!(
            error,
            AuthoringError::SequenceConflict {
                expected: 1,
                actual: 2
            }
        );
        assert_eq!(second.runtime().visible_text(root_text()), "");
        assert_eq!(
            second
                .commit(TransactionMetadata::default(), &insert_chain(0, "b"))
                .unwrap_err(),
            AuthoringError::SessionNeedsRecovery
        );
        second.recover_in_place().unwrap();
        assert_eq!(second.runtime().visible_text(root_text()), "a");
    }

    #[test]
    fn stale_counter_requires_a_new_actor() {
        let identity = identity(17);
        let store = MemoryAuthoringStore::default();
        store.load_or_create(identity).unwrap();
        let mut ahead = runtime(identity);
        ahead
            .transact(TransactionMetadata::default(), &insert_chain(0, "a"))
            .unwrap();
        let error = AuthoringSession::open(store, identity, ahead).unwrap_err();
        assert_eq!(
            error,
            AuthoringError::CounterRollback {
                durable_next: 1,
                runtime_next: 2
            }
        );
    }

    #[test]
    fn session_identity_is_immutable() {
        let original = identity(18);
        let store = MemoryAuthoringStore::default();
        store.load_or_create(original).unwrap();
        let mut changed = original;
        changed.actor_id = ActorId::from_bytes([9; 16]);
        assert_eq!(
            store.load_or_create(changed).unwrap_err(),
            AuthoringError::IdentityMismatch
        );
    }

    #[test]
    fn filesystem_store_recovers_after_restart_and_ignores_torn_temp_file() {
        let identity = identity(19);
        let root = temp_dir("restart");
        let store = FileAuthoringStore::open(&root).unwrap();
        let mut session =
            AuthoringSession::open(store.clone(), identity, runtime(identity)).unwrap();
        let commit = session
            .commit(TransactionMetadata::default(), &insert_chain(0, "a"))
            .unwrap();
        fs::write(
            store
                .journal_path(identity.session_id)
                .with_extension("cbor.tmp"),
            b"torn",
        )
        .unwrap();
        drop(session);
        drop(store);

        let reopened_store = FileAuthoringStore::open(&root).unwrap();
        let mut recovered =
            AuthoringSession::open(reopened_store, identity, runtime(identity)).unwrap();
        assert_eq!(recovered.runtime().visible_text(root_text()), "a");
        recovered
            .acknowledge_remote(commit.result.change_id)
            .unwrap();
        assert_eq!(
            recovered.journal().outbox()[&1].durability(),
            DurabilityState::RemotelyDurable
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn filesystem_store_rejects_a_second_live_writer() {
        let root = temp_dir("exclusive-writer");
        let first = FileAuthoringStore::open(&root).unwrap();
        assert_eq!(
            FileAuthoringStore::open(&root).unwrap_err(),
            AuthoringError::StoreInUse
        );
        drop(first);
        let reopened = FileAuthoringStore::open(&root).unwrap();
        drop(reopened);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn rejected_command_does_not_reserve_a_counter() {
        let identity = identity(20);
        let store = MemoryAuthoringStore::default();
        let mut session = AuthoringSession::open(store, identity, runtime(identity)).unwrap();
        let error = session
            .commit(TransactionMetadata::default(), &[insert(1, "invalid")])
            .unwrap_err();
        assert!(matches!(error, AuthoringError::Runtime(_)));
        assert_eq!(session.journal().next_sequence(), 1);
        assert!(session.journal().outbox().is_empty());
    }

    #[test]
    fn recovered_change_is_not_applied_twice() {
        let identity = identity(21);
        let store = MemoryAuthoringStore::default();
        let mut first = AuthoringSession::open(store.clone(), identity, runtime(identity)).unwrap();
        first
            .commit(TransactionMetadata::default(), &insert_chain(0, "a"))
            .unwrap();
        let restored_runtime = first.into_runtime();

        let recovered = AuthoringSession::open(store, identity, restored_runtime).unwrap();
        assert_eq!(recovered.runtime().visible_text(root_text()), "a");
        assert_eq!(recovered.journal().next_sequence(), 2);
    }

    #[test]
    fn journal_encoding_is_canonical_and_round_trips() {
        let identity = identity(22);
        let store = MemoryAuthoringStore::default();
        let mut session = AuthoringSession::open(store, identity, runtime(identity)).unwrap();
        session
            .commit(TransactionMetadata::default(), &insert_chain(0, "a"))
            .unwrap();
        let (bytes, _) = encode_journal_file(session.journal()).unwrap();
        let replay =
            replay_journal_file(&bytes, DecodeLimits::snapshot(JOURNAL_MAX_BYTES)).unwrap();
        assert_eq!(replay.journal, *session.journal());
        assert_eq!(replay.valid_len, bytes.len() as u64);
        assert_eq!(encode_journal_file(&replay.journal).unwrap().0, bytes);
    }

    #[test]
    fn recovery_accepts_own_entry_with_unrelated_remote_changes_pending() {
        let identity = identity(23);
        let store = MemoryAuthoringStore::default();
        let mut author =
            AuthoringSession::open(store.clone(), identity, runtime(identity)).unwrap();
        author
            .commit(TransactionMetadata::default(), &insert_chain(0, "a"))
            .unwrap();

        let mut remote_identity = identity;
        remote_identity.actor_id = ActorId::from_bytes([9; 16]);
        let mut remote = runtime(remote_identity);
        let remote_actor = remote_identity.actor_id;
        let first = remote
            .transact(
                TransactionMetadata::default(),
                &insert_chain_by(remote_actor, 0, "x"),
            )
            .unwrap();
        let second = remote
            .transact(
                TransactionMetadata::default(),
                &[insert_by(remote_actor, 1, "y")],
            )
            .unwrap();
        let mut base = runtime(identity);
        base.apply_change(&second.outbound_change).unwrap();
        assert_eq!(base.graph().pending().len(), 1);

        let recovered = AuthoringSession::open(store, identity, base).unwrap();
        assert_eq!(recovered.journal().next_sequence(), 2);
        assert_eq!(recovered.runtime().visible_text(root_text()), "a");
        assert_eq!(recovered.runtime().graph().pending().len(), 1);
        let mut joined = recovered.into_runtime();
        joined.apply_change(&first.outbound_change).unwrap();
        assert!(joined.graph().pending().is_empty());
        // The author's own text and the remote text hold three characters in all.
        assert_eq!(
            joined.visible_text(root_text()).chars().count()
                + joined
                    .visible_text(first_root(remote_actor))
                    .chars()
                    .count(),
            3
        );
    }

    #[test]
    fn recovery_rejects_a_journal_entry_with_its_own_dependency_missing() {
        let identity = identity(24);
        let store = MemoryAuthoringStore::default();
        let mut remote_identity = identity;
        remote_identity.actor_id = ActorId::from_bytes([9; 16]);
        let mut remote = runtime(remote_identity);
        let remote_actor = remote_identity.actor_id;
        let dependency = remote
            .transact(
                TransactionMetadata::default(),
                &insert_chain_by(remote_actor, 0, "x"),
            )
            .unwrap();
        let mut base = runtime(identity);
        base.apply_change(&dependency.outbound_change).unwrap();
        let mut author = AuthoringSession::open(store.clone(), identity, base).unwrap();
        // The author appends to the remote root text, the only text of its document.
        author
            .commit(
                TransactionMetadata::default(),
                &[insert_by(remote_actor, 1, "a")],
            )
            .unwrap();
        let journal = store.load_or_create(identity).unwrap();

        assert_eq!(
            AuthoringSession::open(store.clone(), identity, runtime(identity)).unwrap_err(),
            AuthoringError::RecoveryIncomplete {
                expected_next: 2,
                actual_next: 1
            }
        );
        assert_eq!(store.load_or_create(identity).unwrap(), journal);
    }

    #[test]
    fn prepared_change_cannot_replace_another_sessions_remote_history() {
        let identity = identity(25);
        let store = MemoryAuthoringStore::default();
        let mut first = AuthoringSession::open(store.clone(), identity, runtime(identity)).unwrap();
        let mut remote_identity = identity;
        remote_identity.actor_id = ActorId::from_bytes([9; 16]);
        let remote_actor = remote_identity.actor_id;
        let remote_change = runtime(remote_identity)
            .transact(
                TransactionMetadata::default(),
                &insert_chain_by(remote_actor, 0, "remote"),
            )
            .unwrap();
        let mut base = runtime(identity);
        base.apply_change(&remote_change.outbound_change).unwrap();
        let mut second = AuthoringSession::open(store.clone(), identity, base).unwrap();
        let original_hash = second.runtime().state_hash().unwrap();
        let prepared = first
            .prepare(TransactionMetadata::default(), &insert_chain(0, "a"))
            .unwrap();

        assert_eq!(
            second.commit_prepared(prepared.clone()).unwrap_err(),
            AuthoringError::StalePreparedChange
        );
        assert_eq!(second.runtime().state_hash().unwrap(), original_hash);
        assert_eq!(
            second.runtime().visible_text(first_root(remote_actor)),
            "remote"
        );
        assert_eq!(store.load_or_create(identity).unwrap().next_sequence(), 1);
        first.commit_prepared(prepared).unwrap();
    }

    #[test]
    fn recovery_invalidates_prepared_changes_even_without_a_counter_change() {
        let identity = identity(26);
        let mut session =
            AuthoringSession::open(MemoryAuthoringStore::default(), identity, runtime(identity))
                .unwrap();
        let prepared = session
            .prepare(TransactionMetadata::default(), &insert_chain(0, "a"))
            .unwrap();
        session.recover_in_place().unwrap();
        assert_eq!(
            session.commit_prepared(prepared).unwrap_err(),
            AuthoringError::StalePreparedChange
        );
        assert_eq!(session.journal().next_sequence(), 1);
        session
            .commit(TransactionMetadata::default(), &insert_chain(0, "b"))
            .unwrap();
    }

    #[test]
    fn filesystem_admission_rejection_preserves_the_last_recoverable_journal() {
        let identity = identity(27);
        let mut probe =
            AuthoringSession::open(MemoryAuthoringStore::default(), identity, runtime(identity))
                .unwrap();
        probe
            .commit(TransactionMetadata::default(), &insert_chain(0, "a"))
            .unwrap();
        let first_bytes = encode_journal_file(probe.journal()).unwrap().0;
        let limits = DecodeLimits::snapshot(JOURNAL_MAX_BYTES);
        for (expected_limit, profile) in [
            (
                DecodeLimit::InputBytes,
                DecodeLimits {
                    max_input_bytes: first_bytes.len(),
                    ..limits
                },
            ),
            // Header segment (seven values) plus one reservation (six values).
            (
                DecodeLimit::TotalValues,
                DecodeLimits {
                    max_total_values: 13,
                    ..limits
                },
            ),
        ] {
            let root = temp_dir("capacity");
            let store = FileAuthoringStore::open_with_limits(&root, profile).unwrap();
            let mut session =
                AuthoringSession::open(store.clone(), identity, runtime(identity)).unwrap();
            session
                .commit(TransactionMetadata::default(), &insert_chain(0, "a"))
                .unwrap();
            let path = store.journal_path(identity.session_id);
            let saved = fs::read(&path).unwrap();
            let original_hash = session.runtime().state_hash().unwrap();
            let temp = path.with_extension("cbor.tmp");
            fs::write(&temp, b"untouched").unwrap();

            let error = session
                .commit(TransactionMetadata::default(), &[insert(1, "b")])
                .unwrap_err();
            assert!(
                matches!(error, AuthoringError::JournalLimitExceeded { limit, .. } if limit == expected_limit)
            );
            assert_eq!(fs::read(&path).unwrap(), saved);
            assert_eq!(fs::read(&temp).unwrap(), b"untouched");
            assert_eq!(session.runtime().state_hash().unwrap(), original_hash);
            session.recover_in_place().unwrap();
            assert_eq!(session.journal().next_sequence(), 2);
            drop(session);
            drop(store);
            let reopened = AuthoringSession::open(
                FileAuthoringStore::open(&root).unwrap(),
                identity,
                runtime(identity),
            )
            .unwrap();
            assert_eq!(reopened.runtime().visible_text(root_text()), "a");
            assert_eq!(reopened.journal().next_sequence(), 2);
            drop(reopened);
            fs::remove_dir_all(root).unwrap();
        }
    }

    #[test]
    fn filesystem_read_stops_at_the_admission_boundary() {
        let identity = identity(28);
        let root = temp_dir("bounded-read");
        let store =
            FileAuthoringStore::open_with_limits(&root, DecodeLimits::snapshot(128)).unwrap();
        let path = store.journal_path(identity.session_id);
        fs::write(path, [0; 1024]).unwrap();
        assert_eq!(
            store.load_or_create(identity).unwrap_err(),
            AuthoringError::JournalLimitExceeded {
                limit: DecodeLimit::InputBytes,
                actual: 129,
                maximum: 128
            }
        );
        drop(store);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn recovery_respects_tightened_runtime_limits_without_changing_the_journal() {
        let identity = identity(29);
        let store = MemoryAuthoringStore::default();
        let mut session =
            AuthoringSession::open(store.clone(), identity, runtime(identity)).unwrap();
        session
            .commit(TransactionMetadata::default(), &insert_chain(0, "abc"))
            .unwrap();
        let saved = store.load_or_create(identity).unwrap();
        let strict = runtime(identity).with_config(collab_types::RuntimeConfig {
            max_insert_run_bytes: 1,
            ..Default::default()
        });
        assert!(matches!(
            AuthoringSession::open(store.clone(), identity, strict),
            Err(AuthoringError::Runtime(CollabError::LimitExceeded { .. }))
        ));
        assert_eq!(store.load_or_create(identity).unwrap(), saved);
        let recovered = AuthoringSession::open(store, identity, runtime(identity)).unwrap();
        assert_eq!(recovered.runtime().visible_text(root_text()), "abc");
    }

    #[test]
    fn recovery_rejects_an_actor_fork_without_rewriting_the_journal() {
        let identity = identity(30);
        let store = MemoryAuthoringStore::default();
        let mut session =
            AuthoringSession::open(store.clone(), identity, runtime(identity)).unwrap();
        let durable = session
            .commit(TransactionMetadata::default(), &insert_chain(0, "a"))
            .unwrap();
        let mut forked = runtime(identity);
        let fork = forked
            .transact(TransactionMetadata::default(), &insert_chain(0, "b"))
            .unwrap();
        let saved = store.load_or_create(identity).unwrap();
        assert_eq!(
            AuthoringSession::open(store.clone(), identity, forked).unwrap_err(),
            AuthoringError::RuntimeFork {
                sequence: 1,
                durable: durable.result.change_id,
                runtime: fork.change_id
            }
        );
        assert_eq!(store.load_or_create(identity).unwrap(), saved);
    }

    #[test]
    fn ambiguous_store_errors_reconcile_durable_changes_and_acknowledgements() {
        use std::sync::atomic::AtomicBool;

        #[derive(Clone)]
        struct FailAfterWrite {
            inner: MemoryAuthoringStore,
            fail_next_write: Arc<AtomicBool>,
        }
        impl FailAfterWrite {
            fn after_write(&self) -> Result<()> {
                if self.fail_next_write.swap(false, Ordering::SeqCst) {
                    Err(AuthoringError::Io(
                        "injected error after durable replacement".into(),
                    ))
                } else {
                    Ok(())
                }
            }
        }
        impl AuthoringStore for FailAfterWrite {
            fn load_or_create(
                &self,
                identity: AuthoringSessionIdentity,
            ) -> Result<AuthoringJournal> {
                self.inner.load_or_create(identity)
            }
            fn reserve_and_enqueue(
                &self,
                identity: AuthoringSessionIdentity,
                expected_sequence: u64,
                entry: OutboxEntry,
            ) -> Result<()> {
                self.inner
                    .reserve_and_enqueue(identity, expected_sequence, entry)?;
                self.after_write()
            }
            fn mark_remotely_durable(
                &self,
                identity: AuthoringSessionIdentity,
                change_id: ChangeId,
            ) -> Result<()> {
                self.inner.mark_remotely_durable(identity, change_id)?;
                self.after_write()
            }
            fn prune_remotely_durable_through(
                &self,
                identity: AuthoringSessionIdentity,
                pruned_through: u64,
            ) -> Result<()> {
                self.inner
                    .prune_remotely_durable_through(identity, pruned_through)?;
                self.after_write()
            }
        }

        let identity = identity(31);
        let store = FailAfterWrite {
            inner: MemoryAuthoringStore::default(),
            fail_next_write: Arc::new(AtomicBool::new(true)),
        };
        let mut session =
            AuthoringSession::open(store.clone(), identity, runtime(identity)).unwrap();
        assert!(matches!(
            session.commit(TransactionMetadata::default(), &insert_chain(0, "a")),
            Err(AuthoringError::Io(_))
        ));
        assert_eq!(session.runtime().visible_text(root_text()), "");
        assert_eq!(
            session
                .prepare(TransactionMetadata::default(), &insert_chain(0, "b"))
                .unwrap_err(),
            AuthoringError::SessionNeedsRecovery
        );
        let durable = store.load_or_create(identity).unwrap();
        let change_id = durable.outbox()[&1].change_id();
        session.recover_in_place().unwrap();
        assert_eq!(session.journal(), &durable);
        assert_eq!(session.runtime().visible_text(root_text()), "a");

        store.fail_next_write.store(true, Ordering::SeqCst);
        assert!(matches!(
            session.acknowledge_remote(change_id),
            Err(AuthoringError::Io(_))
        ));
        assert_eq!(
            session
                .prepare(TransactionMetadata::default(), &[insert(1, "b")])
                .unwrap_err(),
            AuthoringError::SessionNeedsRecovery
        );
        session.recover_in_place().unwrap();
        assert_eq!(
            session.journal().outbox()[&1].durability(),
            DurabilityState::RemotelyDurable
        );
        session
            .commit(TransactionMetadata::default(), &[insert(1, "b")])
            .unwrap();
        assert_eq!(session.journal().next_sequence(), 3);
        assert_eq!(session.runtime().visible_text(root_text()), "ab");
    }

    #[test]
    fn failed_recovery_blocks_authoring_until_the_journal_is_restored() {
        let identity = identity(32);
        let root = temp_dir("failed-recovery");
        let store = FileAuthoringStore::open(&root).unwrap();
        let path = store.journal_path(identity.session_id);
        let mut session = AuthoringSession::open(store, identity, runtime(identity)).unwrap();
        let saved = fs::read(&path).unwrap();
        let prepared = session
            .prepare(TransactionMetadata::default(), &insert_chain(0, "a"))
            .unwrap();
        fs::write(&path, b"invalid").unwrap();
        assert!(session.recover_in_place().is_err());
        assert_eq!(
            session.commit_prepared(prepared.clone()).unwrap_err(),
            AuthoringError::SessionNeedsRecovery
        );
        fs::write(&path, saved).unwrap();
        session.recover_in_place().unwrap();
        assert_eq!(
            session.commit_prepared(prepared).unwrap_err(),
            AuthoringError::StalePreparedChange
        );
        session
            .commit(TransactionMetadata::default(), &insert_chain(0, "b"))
            .unwrap();
        drop(session);
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn projected_and_direct_authoring_share_one_instance_and_durable_sequence() {
        let identity = identity(33);
        let store = MemoryAuthoringStore::default();
        let mut session =
            AuthoringSession::open(store.clone(), identity, runtime(identity)).unwrap();
        let initial = session.runtime().projection_cursor();
        let result = session
            .commit_projected(
                TransactionMetadata::default(),
                &projected_chain(&initial, 0, "a"),
            )
            .unwrap();
        assert_eq!(result.durability, DurabilityState::LocallyDurable);
        assert_eq!(result.result.batch.instance, *initial.instance());
        assert_eq!(result.result.batch.revision.0, 1);
        let direct = session
            .commit(TransactionMetadata::default(), &[insert(1, "b")])
            .unwrap();
        assert_eq!(
            session.runtime().projection_cursor().instance(),
            initial.instance()
        );
        assert_eq!(session.runtime().projection_cursor().revision().0, 2);
        assert_eq!(
            direct.result.state_hash,
            session.runtime().attest_state().unwrap().hash
        );
        assert_eq!(store.load_or_create(identity).unwrap().next_sequence(), 3);
        let recovered = AuthoringSession::open(store, identity, runtime(identity)).unwrap();
        assert_ne!(
            recovered.runtime().projection_cursor().instance(),
            initial.instance()
        );
        assert_eq!(recovered.runtime().projection_cursor().revision().0, 0);
        assert_eq!(recovered.runtime().visible_text(root_text()), "ab");
    }

    #[test]
    fn projected_preparation_cannot_cross_sessions_or_reserve_stale_indexes() {
        let identity = identity(34);
        let store = MemoryAuthoringStore::default();
        let mut first = AuthoringSession::open(store.clone(), identity, runtime(identity)).unwrap();
        let mut second =
            AuthoringSession::open(store.clone(), identity, runtime(identity)).unwrap();
        let cursor = first.runtime().projection_cursor();
        let prepared = first
            .prepare_projected(
                TransactionMetadata::default(),
                &projected_chain(&cursor, 0, "a"),
            )
            .unwrap();
        assert_eq!(
            second
                .commit_prepared_projected(prepared.clone())
                .unwrap_err(),
            AuthoringError::StalePreparedChange
        );
        assert_eq!(store.load_or_create(identity).unwrap().next_sequence(), 1);
        first.commit_prepared_projected(prepared).unwrap();
        assert!(matches!(
            first.commit_projected(
                TransactionMetadata::default(),
                &[ProjectionCommand::AtRevision {
                    cursor,
                    command: insert(1, "b")
                }]
            ),
            Err(AuthoringError::Runtime(
                CollabError::StaleProjectionRevision { .. }
            ))
        ));
        assert_eq!(store.load_or_create(identity).unwrap().next_sequence(), 2);
    }

    #[test]
    fn projected_reservation_recovery_creates_a_detectable_patch_gap() {
        let identity = identity(35);
        let store = MemoryAuthoringStore::default();
        let mut session = AuthoringSession::open(store, identity, runtime(identity)).unwrap();
        let mut cursor = session.runtime().projection_cursor();
        let prepared = session
            .prepare_projected(
                TransactionMetadata::default(),
                &projected_chain(&cursor, 0, "a"),
            )
            .unwrap();
        let change = prepared.change_id();
        assert!(matches!(
            session.commit_projected_with_crash(
                prepared,
                Some(CrashPoint::AfterCounterReservationBeforeLocalCommit)
            ),
            Err(AuthoringError::InjectedCrash(_))
        ));
        session.recover_in_place().unwrap();
        assert_eq!(session.journal().outbox()[&1].change_id(), change);
        let next = session
            .commit_projected(
                TransactionMetadata::default(),
                &[ProjectionCommand::AtRevision {
                    cursor: session.runtime().projection_cursor(),
                    command: insert(1, "b"),
                }],
            )
            .unwrap();
        assert!(matches!(
            cursor.advance(&next.result.batch),
            Err(CollabError::ResyncRequired {
                reason: collab_types::ResyncReason::SequenceMismatch
            })
        ));
        cursor = session.runtime().projection_snapshot().cursor;
        assert_eq!(cursor, session.runtime().projection_cursor());
        assert_eq!(session.runtime().visible_text(root_text()), "ab");
    }

    #[test]
    fn authoring_restart_and_prepared_session_binding_are_preserved() {
        let identity = identity(61);
        let store = MemoryAuthoringStore::default();
        let mut first = AuthoringSession::open(store.clone(), identity, runtime(identity)).unwrap();
        let mut other = AuthoringSession::open(store.clone(), identity, runtime(identity)).unwrap();
        let prepared = first
            .prepare(TransactionMetadata::default(), &insert_chain(0, "a"))
            .unwrap();
        assert_eq!(
            other.commit_prepared(prepared).unwrap_err(),
            AuthoringError::StalePreparedChange
        );
        assert_eq!(store.load_or_create(identity).unwrap().next_sequence(), 1);
        first
            .commit_with_crash(
                TransactionMetadata::default(),
                &insert_chain(0, "a"),
                CrashPoint::AfterCounterReservationBeforeLocalCommit,
            )
            .unwrap_err();
        assert_eq!(first.runtime().visible_text(root_text()), "");
        let mut restored =
            AuthoringSession::open(store.clone(), identity, runtime(identity)).unwrap();
        assert_eq!(restored.runtime().visible_text(root_text()), "a");
        assert_eq!(restored.journal().next_sequence(), 2);
        let cursor = restored.runtime().projection_cursor();
        let commit = restored
            .commit_projected(
                TransactionMetadata::default(),
                &[ProjectionCommand::AtRevision {
                    cursor: cursor.clone(),
                    command: insert(1, "b"),
                }],
            )
            .unwrap();
        assert_eq!(commit.result.batch.instance, *cursor.instance());
        assert_eq!(restored.runtime().visible_text(root_text()), "ab");
    }

    #[test]
    fn reference_rejection_leaves_journal_counter_and_runtime_unchanged() {
        let vectors: serde_json::Value = serde_json::from_str(include_str!(
            "../../../../tests/conformance/vectors/block-kernel-v4-goldens.json"
        ))
        .unwrap();
        let case = vectors["cases"]
            .as_array()
            .unwrap()
            .iter()
            .find(|case| case["id"] == "supported-profile-aliases-v4")
            .unwrap();
        let bytes: Vec<_> = case["snapshot_blob_hex"]
            .as_str()
            .unwrap()
            .as_bytes()
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap())
            .collect();
        let snapshot = collab_snapshot::Snapshot::decode_canonical(&bytes).unwrap();
        // RM4.5 R2c restores the alias-typed dataset: the golden holds a component created by
        // operation 129 from the appended alias definition example.dataset@1, so a table view over
        // it reaches the reference class after lowering (the official source field targets
        // core.dataset@1 only).
        let dataset_id = snapshot
            .component_kernel()
            .generic_components()
            .find(|component| component.definition().type_id == "example.dataset")
            .map(|component| component.component_id())
            .expect("the alias golden holds a dataset of the alias definition");
        let identity = AuthoringSessionIdentity {
            session_id: AuthoringSessionId::from_bytes([62; 16]),
            document_id: snapshot.document_id(),
            scope_id: snapshot.scope_id(),
            actor_id: ActorId::from_bytes([62; 16]),
        };
        let runtime = DocumentRuntime::from_snapshot(snapshot, identity.actor_id).unwrap();
        let store = MemoryAuthoringStore::default();
        let mut session = AuthoringSession::open(store.clone(), identity, runtime).unwrap();
        let cursor = session.runtime().projection_cursor();
        let journal = session.journal().clone();
        let before = session
            .runtime()
            .current_snapshot()
            .snapshot_blob_bytes()
            .unwrap();
        let table_view =
            collab_runtime::sugar::create_table_view_command(session.runtime(), dataset_id)
                .unwrap();
        let error = session
            .commit(TransactionMetadata::default(), &[table_view])
            .unwrap_err();
        assert_eq!(
            error,
            AuthoringError::Runtime(CollabError::ComponentKernel(
                collab_types::ComponentKernelError::InvalidComponentReference
            ))
        );
        assert_eq!(session.journal(), &journal);
        assert_eq!(store.load_or_create(identity).unwrap(), journal);
        assert_eq!(session.runtime().projection_cursor(), cursor);
        assert_eq!(
            session
                .runtime()
                .current_snapshot()
                .snapshot_blob_bytes()
                .unwrap(),
            before
        );
    }

    #[test]
    fn local_checkpoint_prunes_acknowledged_prefix_and_reclaims_journal_bytes() {
        let id = identity(70);

        // 1. MemoryAuthoringStore end-to-end pruning + full-empty outbox prune + recovery.
        let mem_store = MemoryAuthoringStore::default();
        let mut mem_session = AuthoringSession::open(mem_store.clone(), id, runtime(id)).unwrap();
        assert_eq!(mem_session.journal().pruned_through(), 0);
        let c1 = mem_session
            .commit(TransactionMetadata::default(), &insert_chain(0, "aaaa"))
            .unwrap();
        let c2 = mem_session
            .commit(TransactionMetadata::default(), &[insert(4, "bbbb")])
            .unwrap();
        let snap_2 = mem_session.runtime().current_snapshot();
        let c3 = mem_session
            .commit(TransactionMetadata::default(), &[insert(8, "cccc")])
            .unwrap();
        let snap_3 = mem_session.runtime().current_snapshot();
        let c4 = mem_session
            .commit(TransactionMetadata::default(), &[insert(12, "dddd")])
            .unwrap();
        let snap_4 = mem_session.runtime().current_snapshot();

        // None remotely durable yet -> prunes 0.
        assert_eq!(
            mem_session.prune_through_local_snapshot(&snap_4).unwrap(),
            0
        );
        assert_eq!(mem_session.journal().pruned_through(), 0);

        mem_session.acknowledge_remote(c1.result.change_id).unwrap();
        mem_session.acknowledge_remote(c2.result.change_id).unwrap();
        mem_session.acknowledge_remote(c3.result.change_id).unwrap();

        // snap_2 only covers up to seq 2 even though seq 3 is also RemotelyDurable.
        assert_eq!(
            mem_session.prune_through_local_snapshot(&snap_2).unwrap(),
            2
        );
        assert_eq!(mem_session.journal().pruned_through(), 2);
        assert_eq!(
            mem_session
                .journal()
                .outbox()
                .keys()
                .copied()
                .collect::<Vec<_>>(),
            vec![3, 4]
        );
        // Repeating with same snapshot is a no-op.
        assert_eq!(
            mem_session.prune_through_local_snapshot(&snap_2).unwrap(),
            0
        );

        // snap_4 covers 1..=4, advancing pruned_through to 3 while retaining locally-durable 4.
        assert_eq!(
            mem_session.prune_through_local_snapshot(&snap_4).unwrap(),
            1
        );
        assert_eq!(mem_session.journal().pruned_through(), 3);
        assert_eq!(mem_session.journal().next_sequence(), 5);
        assert_eq!(
            mem_session
                .journal()
                .outbox()
                .keys()
                .copied()
                .collect::<Vec<_>>(),
            vec![4]
        );

        // Recover over snap_3 (which covers 1..=3): replays retained seq 4 and continues at seq 5.
        let rt_from_3 = DocumentRuntime::from_snapshot(
            collab_snapshot::Snapshot::decode_canonical(&snap_3.snapshot_blob_bytes().unwrap())
                .unwrap(),
            id.actor_id,
        )
        .unwrap();
        let mut recovered_mem = AuthoringSession::open(mem_store.clone(), id, rt_from_3).unwrap();
        assert_eq!(recovered_mem.journal().pruned_through(), 3);
        assert_eq!(
            recovered_mem.runtime().visible_text(root_text()),
            "aaaabbbbccccdddd"
        );
        let c5 = recovered_mem
            .commit(TransactionMetadata::default(), &[insert(16, "eeee")])
            .unwrap();
        recovered_mem
            .acknowledge_remote(c4.result.change_id)
            .unwrap();
        recovered_mem
            .acknowledge_remote(c5.result.change_id)
            .unwrap();
        let snap_5 = recovered_mem.runtime().current_snapshot();
        assert_eq!(
            recovered_mem.prune_through_local_snapshot(&snap_5).unwrap(),
            2
        );
        assert_eq!(recovered_mem.journal().pruned_through(), 5);
        assert!(recovered_mem.journal().outbox().is_empty());
        assert_eq!(recovered_mem.journal().next_sequence(), 6);

        // 2. FileAuthoringStore atomic compaction rewrite + immediate byte reclamation + restart.
        let root = temp_dir("prune-checkpoint");
        let file_store = FileAuthoringStore::open(&root).unwrap();
        let path = file_store.journal_path(id.session_id);
        let mut file_session = AuthoringSession::open(file_store.clone(), id, runtime(id)).unwrap();
        let payload = "x".repeat(2048);
        let f1 = file_session
            .commit(TransactionMetadata::default(), &insert_chain(0, &payload))
            .unwrap();
        let f2 = file_session
            .commit(TransactionMetadata::default(), &[insert(2048, &payload)])
            .unwrap();
        let f3 = file_session
            .commit(TransactionMetadata::default(), &[insert(4096, &payload)])
            .unwrap();
        let f_snap_3 = file_session.runtime().current_snapshot();
        let _f4 = file_session
            .commit(TransactionMetadata::default(), &[insert(6144, "tail")])
            .unwrap();
        let f_snap_4 = file_session.runtime().current_snapshot();

        // Unpruned journal encoding has no kind-3 segment.
        let (unpruned_encoded, _) = encode_journal_file(file_session.journal()).unwrap();
        let unpruned_replay =
            replay_journal_file(&unpruned_encoded, DecodeLimits::snapshot(JOURNAL_MAX_BYTES))
                .unwrap();
        assert_eq!(unpruned_replay.journal.pruned_through(), 0);

        file_session
            .acknowledge_remote(f1.result.change_id)
            .unwrap();
        file_session
            .acknowledge_remote(f2.result.change_id)
            .unwrap();
        file_session
            .acknowledge_remote(f3.result.change_id)
            .unwrap();
        let size_before_prune = fs::metadata(&path).unwrap().len();
        assert!(size_before_prune > 6000);

        assert_eq!(
            file_session
                .prune_through_local_snapshot(&f_snap_4)
                .unwrap(),
            3
        );
        let size_after_prune = fs::metadata(&path).unwrap().len();
        assert!(
            size_after_prune < 1000,
            "atomic prune rewrite must immediately reclaim pruned change bytes: before={size_before_prune}, after={size_after_prune}"
        );
        // Second call with same snapshot touches no disk.
        let compactions_before = journal_io::COMPACTIONS.with(std::cell::Cell::get);
        assert_eq!(
            file_session
                .prune_through_local_snapshot(&f_snap_4)
                .unwrap(),
            0
        );
        assert_eq!(
            journal_io::COMPACTIONS.with(std::cell::Cell::get),
            compactions_before
        );

        drop(file_session);
        drop(file_store);

        let reopened_store = FileAuthoringStore::open(&root).unwrap();
        let rt_from_f3 = DocumentRuntime::from_snapshot(
            collab_snapshot::Snapshot::decode_canonical(&f_snap_3.snapshot_blob_bytes().unwrap())
                .unwrap(),
            id.actor_id,
        )
        .unwrap();
        let mut reopened_session = AuthoringSession::open(reopened_store, id, rt_from_f3).unwrap();
        assert_eq!(reopened_session.journal().pruned_through(), 3);
        assert_eq!(reopened_session.journal().next_sequence(), 5);
        assert_eq!(
            reopened_session.runtime().visible_text(root_text()).len(),
            2048 * 3 + 4
        );
        reopened_session
            .commit(TransactionMetadata::default(), &[insert(6148, "!")])
            .unwrap();
        assert_eq!(reopened_session.journal().next_sequence(), 6);
        drop(reopened_session);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn prune_and_recovery_fail_closed_on_stale_checkpoint_fork_or_invalid_prune_segment() {
        let id = identity(71);
        let store = MemoryAuthoringStore::default();
        let mut session = AuthoringSession::open(store.clone(), id, runtime(id)).unwrap();
        let c1 = session
            .commit(TransactionMetadata::default(), &insert_chain(0, "a"))
            .unwrap();
        let c2 = session
            .commit(TransactionMetadata::default(), &[insert(1, "b")])
            .unwrap();
        let snap_2 = session.runtime().current_snapshot();
        let c3 = session
            .commit(TransactionMetadata::default(), &[insert(2, "c")])
            .unwrap();
        let snap_3 = session.runtime().current_snapshot();
        session.acknowledge_remote(c1.result.change_id).unwrap();
        session.acknowledge_remote(c2.result.change_id).unwrap();
        session.acknowledge_remote(c3.result.change_id).unwrap();

        // Wrong snapshot identity fails closed with RuntimeIdentityMismatch.
        let wrong_rt =
            DocumentRuntime::new(DocumentId::from_bytes([99; 16]), id.scope_id, id.actor_id);
        assert_eq!(
            session
                .prune_through_local_snapshot(&wrong_rt.current_snapshot())
                .unwrap_err(),
            AuthoringError::RuntimeIdentityMismatch
        );

        // Forked snapshot at (actor, 1) fails closed with RuntimeFork and leaves journal unpruned.
        let mut forked_rt = runtime(id);
        let fork_commit = forked_rt
            .transact(TransactionMetadata::default(), &insert_chain(0, "z"))
            .unwrap();
        assert_eq!(
            session
                .prune_through_local_snapshot(&forked_rt.current_snapshot())
                .unwrap_err(),
            AuthoringError::RuntimeFork {
                sequence: 1,
                durable: c1.result.change_id,
                runtime: fork_commit.change_id,
            }
        );
        assert_eq!(session.journal().pruned_through(), 0);

        // Prune through 3, then verify stale local checkpoints (runtime_max 0 and 2) fail closed.
        assert_eq!(session.prune_through_local_snapshot(&snap_3).unwrap(), 3);
        assert_eq!(
            AuthoringSession::open(store.clone(), id, runtime(id)).unwrap_err(),
            AuthoringError::StaleLocalCheckpoint {
                pruned_through: 3,
                runtime_max: 0,
            }
        );
        let stale_rt_2 = DocumentRuntime::from_snapshot(
            collab_snapshot::Snapshot::decode_canonical(&snap_2.snapshot_blob_bytes().unwrap())
                .unwrap(),
            id.actor_id,
        )
        .unwrap();
        assert_eq!(
            AuthoringSession::open(store, id, stale_rt_2).unwrap_err(),
            AuthoringError::StaleLocalCheckpoint {
                pruned_through: 3,
                runtime_max: 2,
            }
        );

        // Segment kind 3 validation on replay_journal_file.
        let seg_id = identity(72);
        let seg_store = MemoryAuthoringStore::default();
        let mut seg_session = AuthoringSession::open(seg_store, seg_id, runtime(seg_id)).unwrap();
        let s1 = seg_session
            .commit(TransactionMetadata::default(), &insert_chain(0, "1"))
            .unwrap();
        let _s2 = seg_session
            .commit(TransactionMetadata::default(), &[insert(1, "2")])
            .unwrap();
        seg_session.acknowledge_remote(s1.result.change_id).unwrap();
        let (base_bytes, _) = encode_journal_file(seg_session.journal()).unwrap();

        // Appended [3, 1] on RemotelyDurable seq 1 succeeds.
        let (valid_prune_seg, _) = frame_payload(&prune_through_payload(1)).unwrap();
        let mut with_valid_prune = base_bytes.clone();
        with_valid_prune.extend_from_slice(&valid_prune_seg);
        let replayed =
            replay_journal_file(&with_valid_prune, DecodeLimits::snapshot(JOURNAL_MAX_BYTES))
                .unwrap();
        assert_eq!(replayed.journal.pruned_through(), 1);
        assert_eq!(
            replayed
                .journal
                .outbox()
                .keys()
                .copied()
                .collect::<Vec<_>>(),
            vec![2]
        );

        // Appended [3, 2] covering LocallyDurable seq 2 fails closed.
        let (unacked_prune_seg, _) = frame_payload(&prune_through_payload(2)).unwrap();
        let mut with_unacked_prune = base_bytes.clone();
        with_unacked_prune.extend_from_slice(&unacked_prune_seg);
        assert!(matches!(
            replay_journal_file(
                &with_unacked_prune,
                DecodeLimits::snapshot(JOURNAL_MAX_BYTES),
            )
            .unwrap_err(),
            AuthoringError::InvalidJournal(_)
        ));

        // Appended [3, 0] and [3, 3] (out of range) fail closed.
        for bad_target in [0u64, 3u64] {
            let (bad_seg, _) = frame_payload(&prune_through_payload(bad_target)).unwrap();
            let mut bad_bytes = base_bytes.clone();
            bad_bytes.extend_from_slice(&bad_seg);
            assert!(matches!(
                replay_journal_file(&bad_bytes, DecodeLimits::snapshot(JOURNAL_MAX_BYTES))
                    .unwrap_err(),
                AuthoringError::InvalidJournal(_)
            ));
        }
    }

    #[test]
    fn memory_and_file_authoring_sessions_plan_and_durably_apply_successor_reapplication() {
        use collab_history::{
            decode_successor_reapply_plan, encode_successor_reapply_plan, ReapplySkipReason,
        };
        use collab_runtime::seed_successor_from_snapshot;

        let pred_id = AuthoringSessionIdentity {
            session_id: AuthoringSessionId::from_bytes([0x81; 16]),
            document_id: DocumentId::from_bytes([0x11; 16]),
            scope_id: ScopeId::from_bytes([0x12; 16]),
            actor_id: ActorId::from_bytes([0x13; 16]),
        };
        let succ_id = AuthoringSessionIdentity {
            session_id: AuthoringSessionId::from_bytes([0x82; 16]),
            document_id: DocumentId::from_bytes([0x21; 16]),
            scope_id: ScopeId::from_bytes([0x22; 16]),
            actor_id: ActorId::from_bytes([0x23; 16]),
        };
        let peer_actor = ActorId::from_bytes([0x44; 16]);
        let pred_root = first_root(pred_id.actor_id);

        // 1. MemoryAuthoringStore end-to-end:
        {
            let pred_store = MemoryAuthoringStore::default();
            let mut pred_session =
                AuthoringSession::open(pred_store, pred_id, runtime(pred_id)).unwrap();

            // `c1`: acknowledged (`RemotelyDurable`), creates root text "Hello"
            let c1 = pred_session
                .commit(
                    TransactionMetadata::default(),
                    &insert_chain_by(pred_id.actor_id, 0, "Hello"),
                )
                .unwrap();
            pred_session
                .acknowledge_remote(c1.result.change_id)
                .unwrap();

            // `c2`: reached relay before seal (`S_sealed` includes `c2`), NOT yet acknowledged locally!
            let c2 = pred_session
                .commit(
                    TransactionMetadata::default(),
                    &[insert_by(pred_id.actor_id, 5, " world")],
                )
                .unwrap();

            // Build `relay_pred` at `[c1, c2]`, apply a concurrent peer prefix `"PEER: "`, and seal!
            let mut relay_pred =
                DocumentRuntime::new(pred_id.document_id, pred_id.scope_id, peer_actor);
            relay_pred.apply_change(&c1.result.outbound_change).unwrap();
            relay_pred.apply_change(&c2.result.outbound_change).unwrap();
            relay_pred
                .transact(
                    TransactionMetadata::default(),
                    &[Command::InsertText {
                        text_id: pred_root,
                        scalar_index: 0,
                        text: "PEER: ".into(),
                    }],
                )
                .unwrap();
            relay_pred
                .seal(succ_id.document_id, succ_id.scope_id)
                .unwrap();
            let sealed_snapshot = relay_pred.current_snapshot();

            // Offline local edits `c3`, `c4`, `c5` (type "a", "b", "!", backspace "b" -> "a!")
            let c3 = pred_session
                .commit(
                    TransactionMetadata::default(),
                    &[insert_by(pred_id.actor_id, 11, "ab!")],
                )
                .unwrap();
            let c4 = pred_session
                .commit(
                    TransactionMetadata::default(),
                    &[Command::DeleteText {
                        text_id: pred_root,
                        start_scalar: 12,
                        end_scalar: 13,
                    }],
                )
                .unwrap();

            // `unacknowledged_outbox_changes` skips `RemotelyDurable` `c1` and returns `[c2, c3, c4]` in seq order!
            let unacked = pred_session.unacknowledged_outbox_changes();
            assert_eq!(
                unacked,
                vec![
                    c2.result.outbound_change.clone(),
                    c3.result.outbound_change.clone(),
                    c4.result.outbound_change.clone(),
                ]
            );

            // Wrong sealed_snapshot identity fails closed with RuntimeIdentityMismatch.
            let wrong_snap = DocumentRuntime::new(
                DocumentId::from_bytes([0x99; 16]),
                pred_id.scope_id,
                peer_actor,
            )
            .current_snapshot();
            assert_eq!(
                pred_session
                    .plan_successor_reapplication(
                        &wrong_snap,
                        succ_id.document_id,
                        succ_id.scope_id
                    )
                    .unwrap_err(),
                AuthoringError::RuntimeIdentityMismatch
            );

            let plan = pred_session
                .plan_successor_reapplication(
                    &sealed_snapshot,
                    succ_id.document_id,
                    succ_id.scope_id,
                )
                .unwrap();
            assert!(plan
                .skipped
                .iter()
                .any(|s| s.source_index == 0 && s.reason == ReapplySkipReason::NoOp));
            assert_eq!(
                plan.source_change_ids,
                vec![c3.result.change_id, c4.result.change_id]
            );

            let plan_bytes = encode_successor_reapply_plan(&plan).unwrap();
            let decoded_plan = decode_successor_reapply_plan(&plan_bytes).unwrap();

            // Seed successor and open a fresh durable `AuthoringSession` for `succ_id`!
            let seeded = seed_successor_from_snapshot(
                &sealed_snapshot,
                succ_id.document_id,
                succ_id.scope_id,
                succ_id.actor_id,
            )
            .unwrap();
            let succ_root = seeded.id_map.texts[&pred_root];
            let succ_store = MemoryAuthoringStore::default();
            let mut succ_session =
                AuthoringSession::open(succ_store, succ_id, seeded.runtime).unwrap();

            let commits = succ_session
                .apply_reapply_plan(&decoded_plan, TransactionMetadata::default())
                .unwrap();
            assert_eq!(commits.len(), 1);
            assert_eq!(commits[0].durability, DurabilityState::LocallyDurable);
            assert_eq!(succ_session.journal().next_sequence(), 2);
            assert_eq!(
                succ_session.runtime().visible_text(succ_root),
                "PEER: Hello worlda!"
            );
        }

        // 2. FileAuthoringStore end-to-end + journal reopen recovery across disk!
        {
            let dir = temp_dir("successor-reapply-file");
            let pred_store = FileAuthoringStore::open(&dir).unwrap();
            let mut pred_session =
                AuthoringSession::open(pred_store, pred_id, runtime(pred_id)).unwrap();

            let c1 = pred_session
                .commit(
                    TransactionMetadata::default(),
                    &insert_chain_by(pred_id.actor_id, 0, "Base"),
                )
                .unwrap();
            pred_session
                .acknowledge_remote(c1.result.change_id)
                .unwrap();
            let _c2 = pred_session
                .commit(
                    TransactionMetadata::default(),
                    &[insert_by(pred_id.actor_id, 4, " offline")],
                )
                .unwrap();

            let mut relay_pred =
                DocumentRuntime::new(pred_id.document_id, pred_id.scope_id, peer_actor);
            relay_pred.apply_change(&c1.result.outbound_change).unwrap();
            relay_pred
                .seal(succ_id.document_id, succ_id.scope_id)
                .unwrap();
            let sealed_snapshot = relay_pred.current_snapshot();

            let plan = pred_session
                .plan_successor_reapplication(
                    &sealed_snapshot,
                    succ_id.document_id,
                    succ_id.scope_id,
                )
                .unwrap();
            drop(pred_session);

            let seeded = seed_successor_from_snapshot(
                &sealed_snapshot,
                succ_id.document_id,
                succ_id.scope_id,
                succ_id.actor_id,
            )
            .unwrap();
            let succ_root = seeded.id_map.texts[&pred_root];
            let seeded_snap_bytes = seeded
                .runtime
                .current_snapshot()
                .snapshot_blob_fragment()
                .unwrap()
                .as_bytes()
                .to_vec();

            let succ_store = FileAuthoringStore::open(&dir).unwrap();
            let mut succ_session =
                AuthoringSession::open(succ_store, succ_id, seeded.runtime).unwrap();
            let commits = succ_session
                .apply_reapply_plan(&plan, TransactionMetadata::default())
                .unwrap();
            assert_eq!(commits.len(), 1);
            assert_eq!(
                succ_session.runtime().visible_text(succ_root),
                "Base offline"
            );

            // B2: Failing 513-step plan on AuthoringSession reserves 0 journal sequences, persists 0
            // outbox entries, does not set needs_recovery, and leaves state_hash/root_texts intact!
            let seq_before_b2 = succ_session.journal().next_sequence();
            let outbox_before_b2 = succ_session.unacknowledged_outbox_changes();
            let hash_before_b2 = succ_session.runtime().state_hash().unwrap();
            let roots_before_b2 = succ_session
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
            let b2_plan = SuccessorReapplyPlan {
                plan_format_version: collab_history::SUCCESSOR_REAPPLY_PLAN_VERSION,
                predecessor_document_id: pred_id.document_id,
                predecessor_scope_id: pred_id.scope_id,
                predecessor_state_hash: sealed_snapshot.state_hash().unwrap(),
                successor_document_id: succ_id.document_id,
                successor_scope_id: succ_id.scope_id,
                source_change_ids: Vec::new(),
                steps: b2_steps,
                skipped: Vec::new(),
            };
            let b2_err = succ_session
                .apply_reapply_plan(&b2_plan, TransactionMetadata::default())
                .unwrap_err();
            assert!(matches!(
                b2_err,
                AuthoringError::Runtime(CollabError::InvalidRange)
            ));
            assert!(!succ_session.needs_recovery);
            assert_eq!(succ_session.journal().next_sequence(), seq_before_b2);
            assert_eq!(
                succ_session.unacknowledged_outbox_changes(),
                outbox_before_b2
            );
            assert_eq!(succ_session.runtime().state_hash().unwrap(), hash_before_b2);
            assert_eq!(
                succ_session
                    .runtime()
                    .current_snapshot()
                    .component_kernel()
                    .root_texts()
                    .count(),
                roots_before_b2
            );
            drop(succ_session);

            // Reopen `FileAuthoringStore` from disk over a runtime holding ONLY `seeded_snap_bytes`
            // (pre-reapply!) — `AuthoringSession::open` must replay the durable journal entry!
            let reopened_store = FileAuthoringStore::open(&dir).unwrap();
            let cold_succ_rt = DocumentRuntime::from_snapshot(
                collab_snapshot::Snapshot::decode_canonical(&seeded_snap_bytes).unwrap(),
                succ_id.actor_id,
            )
            .unwrap();
            let reopened_succ =
                AuthoringSession::open(reopened_store, succ_id, cold_succ_rt).unwrap();
            assert_eq!(reopened_succ.journal().next_sequence(), 2);
            assert_eq!(
                reopened_succ.runtime().visible_text(succ_root),
                "Base offline"
            );
            assert_eq!(
                reopened_succ.unacknowledged_outbox_changes(),
                vec![commits[0].result.outbound_change.clone()]
            );
            drop(reopened_succ);
            fs::remove_dir_all(dir).unwrap();
        }
    }
}
