use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::Write;
use std::num::NonZeroUsize;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
#[cfg(feature = "postgres")]
use std::sync::Condvar;
use std::sync::{Arc, Mutex};
#[cfg(feature = "postgres")]
use std::time::{Duration, Instant};
use std::time::{SystemTime, UNIX_EPOCH};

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

/// Maximum UTF-8 byte length of a named checkpoint label (`ADR-0030` Item 9).
pub const MAX_CHECKPOINT_LABEL_BYTES: usize = 256;

/// Unique 128-bit identifier of a host-named pinned checkpoint (`ADR-0030` Item 9).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct CheckpointId([u8; 16]);

static NEXT_CHECKPOINT_ID_NONCE: AtomicU64 = AtomicU64::new(1);

impl CheckpointId {
    /// Generates a fresh 128-bit random checkpoint identifier.
    pub fn random() -> Self {
        use sha2::{Digest, Sha256};
        use std::collections::hash_map::RandomState;
        use std::hash::BuildHasher;
        use std::io::Read;

        let mut hasher = Sha256::new();
        hasher.update(b"arca9/checkpoint-id/v1\0");
        if let Ok(mut file) = File::open("/dev/urandom") {
            let mut os_entropy = [0u8; 32];
            if file.read_exact(&mut os_entropy).is_ok() {
                hasher.update(os_entropy);
            }
        }
        let nonce = NEXT_CHECKPOINT_ID_NONCE.fetch_add(1, Ordering::Relaxed);
        let now_nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        hasher.update(std::process::id().to_be_bytes());
        hasher.update(nonce.to_be_bytes());
        hasher.update(now_nanos.to_be_bytes());
        for i in 0u64..4 {
            let h = RandomState::new().hash_one((nonce, now_nanos, i));
            hasher.update(h.to_be_bytes());
        }
        let digest: [u8; 32] = hasher.finalize().into();
        let mut bytes = [0u8; 16];
        bytes.copy_from_slice(&digest[..16]);
        if bytes == [0u8; 16] {
            bytes[15] = 1;
        }
        Self(bytes)
    }

    pub const fn from_bytes(bytes: [u8; 16]) -> Self {
        Self(bytes)
    }

    pub const fn as_bytes(&self) -> &[u8; 16] {
        &self.0
    }

    pub fn try_from_slice(slice: &[u8]) -> ProviderResult<Self> {
        let bytes: [u8; 16] = slice.try_into().map_err(|_| {
            ProviderError::CorruptStore(format!(
                "checkpoint_id expected 16 bytes, got {}",
                slice.len()
            ))
        })?;
        Ok(Self(bytes))
    }

    pub fn to_hex(&self) -> String {
        const HEX: &[u8; 16] = b"0123456789abcdef";
        let mut out = String::with_capacity(32);
        for &byte in &self.0 {
            out.push(HEX[(byte >> 4) as usize] as char);
            out.push(HEX[(byte & 0x0f) as usize] as char);
        }
        out
    }

    pub fn from_hex(hex: &str) -> ProviderResult<Self> {
        if hex.len() != 32 {
            return Err(ProviderError::CorruptStore(format!(
                "checkpoint_id hex expected 32 chars, got {}",
                hex.len()
            )));
        }
        let mut bytes = [0u8; 16];
        let raw = hex.as_bytes();
        for i in 0..16 {
            let hi = decode_hex_nibble(raw[i * 2]).ok_or_else(|| {
                ProviderError::CorruptStore("invalid hex in checkpoint_id".into())
            })?;
            let lo = decode_hex_nibble(raw[i * 2 + 1]).ok_or_else(|| {
                ProviderError::CorruptStore("invalid hex in checkpoint_id".into())
            })?;
            bytes[i] = (hi << 4) | lo;
        }
        Ok(Self(bytes))
    }
}

impl std::fmt::Display for CheckpointId {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.to_hex())
    }
}

/// Durable metadata record for a host-named pinned snapshot checkpoint (`ADR-0030` Item 9).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CheckpointRecord {
    pub document_id: DocumentId,
    pub scope_id: ScopeId,
    pub checkpoint_id: CheckpointId,
    pub snapshot_generation: u64,
    pub state_hash: KernelStateHash,
    pub ingest_cursor: u64,
    pub label: String,
    pub created_by: Option<String>,
    pub created_at_unix_secs: u64,
}

/// Reason a scope was sealed (`ADR-0026`, `ADR-0030` Item 9).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum SealReason {
    /// Sealed for budget limits, compaction, or normal successor rotation (`ADR-0026`).
    #[default]
    LimitOrCompaction,
    /// Sealed by a checkpoint-seeded restore (`ADR-0030` Item 9); blocks silent reapply of
    /// pre-restore offline changes.
    CheckpointRestore {
        checkpoint_id: CheckpointId,
        restored_state_hash: KernelStateHash,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScopeSealRecord {
    pub document_id: DocumentId,
    pub scope_id: ScopeId,
    pub sealed_state_hash: KernelStateHash,
    pub sealed_heads: BTreeSet<ChangeId>,
    pub sealed_ingest_cursor: u64,
    pub successor_document_id: DocumentId,
    pub successor_scope_id: ScopeId,
    /// Optional canonical `successor-id-map` CBOR bytes (`ADR-0029` Addition A).
    pub successor_id_map: Option<Vec<u8>>,
    /// Reason this scope was sealed (`ADR-0030` Item 9).
    pub seal_reason: SealReason,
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

    #[must_use]
    pub fn with_successor_id_map(mut self, map_bytes: Vec<u8>) -> Self {
        self.successor_id_map = Some(map_bytes);
        self
    }

    #[must_use]
    pub fn with_seal_reason(mut self, reason: SealReason) -> Self {
        self.seal_reason = reason;
        self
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
    /// Another active relay instance holds a non-expired room ownership lease for this scope.
    /// `retry_after_ms` estimates the remaining lease lifetime in milliseconds (at least 1).
    LeaseHeld {
        document_id: DocumentId,
        scope_id: ScopeId,
        retry_after_ms: u64,
    },
    /// The caller's room ownership lease was absent, expired, released, or superseded by a higher
    /// fencing generation when attempting a fenced write.
    LeaseLost {
        document_id: DocumentId,
        scope_id: ScopeId,
        expected_generation: u64,
    },
    /// The scope has been durably purged with a tombstone and cannot be opened or mutated again.
    ScopePurged {
        document_id: DocumentId,
        scope_id: ScopeId,
    },
    /// The requested `load_after_cursor` position falls strictly below the scope's durable
    /// `pruned_through_cursor` watermark.
    CursorPruned {
        requested_cursor: u64,
        pruned_through_cursor: u64,
    },
    /// The referenced checkpoint does not exist in `(document_id, scope_id)` (`ADR-0030` Item 9).
    CheckpointNotFound {
        document_id: DocumentId,
        scope_id: ScopeId,
        checkpoint_id: CheckpointId,
    },
    /// The referenced snapshot generation does not exist in `(document_id, scope_id)`.
    SnapshotNotFound {
        document_id: DocumentId,
        scope_id: ScopeId,
        generation: u64,
    },
}

/// Error returned when parsing or validating a [`PostgresSchema`] identifier fails.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InvalidPostgresSchema(pub String);

impl std::fmt::Display for InvalidPostgresSchema {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl std::error::Error for InvalidPostgresSchema {}

impl From<InvalidPostgresSchema> for ProviderError {
    fn from(error: InvalidPostgresSchema) -> Self {
        Self::Database(error.0)
    }
}

/// Validated PostgreSQL schema identifier (`^[a-z_][a-z0-9_]{0,62}$`, excluding reserved `pg_*`
/// prefixes and `information_schema`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PostgresSchema(String);

impl PostgresSchema {
    pub fn new(name: impl AsRef<str>) -> std::result::Result<Self, InvalidPostgresSchema> {
        let name = name.as_ref();
        if name.is_empty() || name.len() > 63 {
            return Err(InvalidPostgresSchema(format!(
                "invalid PostgreSQL schema {name:?}: length must be between 1 and 63 bytes"
            )));
        }
        let bytes = name.as_bytes();
        let first = bytes[0];
        if !(first.is_ascii_lowercase() || first == b'_') {
            return Err(InvalidPostgresSchema(format!(
                "invalid PostgreSQL schema {name:?}: must start with lowercase ASCII letter or '_'"
            )));
        }
        if !bytes[1..]
            .iter()
            .all(|&b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
        {
            return Err(InvalidPostgresSchema(format!(
                "invalid PostgreSQL schema {name:?}: must match ^[a-z_][a-z0-9_]{{0,62}}$"
            )));
        }
        if name.starts_with("pg_") || name == "information_schema" {
            return Err(InvalidPostgresSchema(format!(
                "invalid PostgreSQL schema {name:?}: reserved PostgreSQL system schema"
            )));
        }
        Ok(Self(name.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl AsRef<str> for PostgresSchema {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Display for PostgresSchema {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl std::str::FromStr for PostgresSchema {
    type Err = InvalidPostgresSchema;

    fn from_str(s: &str) -> std::result::Result<Self, Self::Err> {
        Self::new(s)
    }
}

impl TryFrom<&str> for PostgresSchema {
    type Error = InvalidPostgresSchema;

    fn try_from(value: &str) -> std::result::Result<Self, Self::Error> {
        Self::new(value)
    }
}

impl TryFrom<String> for PostgresSchema {
    type Error = InvalidPostgresSchema;

    fn try_from(value: String) -> std::result::Result<Self, Self::Error> {
        Self::new(value)
    }
}

/// Renders the PostgreSQL DDL for all 12 Arca-9 provider tables with optional explicit schema
/// qualification. Never emits `CREATE SCHEMA` or `SET search_path` so migrations work cleanly
/// under least-privilege roles and Supavisor transaction pooling.
pub fn schema_sql_for(schema: Option<&PostgresSchema>) -> String {
    let q = |table: &str| match schema {
        Some(schema) => format!("\"{}\".\"{table}\"", schema.as_str()),
        None => table.to_owned(),
    };
    let t_changes = q("arca_changes");
    let t_snapshots = q("arca_snapshots");
    let t_latest_snapshots = q("arca_latest_snapshots");
    let t_checkpoints = q("arca_checkpoints");
    let t_scope_predecessors = q("arca_scope_predecessors");
    let t_sealed_scopes = q("arca_sealed_scopes");
    let t_purged_scopes = q("arca_purged_scopes");
    let t_scope_compaction = q("arca_scope_compaction");
    let t_room_leases = q("arca_room_leases");
    let t_provider_meta = q("arca_provider_meta");
    let t_feed_events = q("arca_feed_events");
    let t_client_operations = q("arca_client_operations");

    format!(
        r#"
CREATE TABLE IF NOT EXISTS {t_changes} (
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
    ON {t_changes} (document_id, scope_id, actor_id, actor_sequence);

CREATE INDEX IF NOT EXISTS arca_changes_cursor_idx
    ON {t_changes} (document_id, scope_id, ingest_cursor);

CREATE TABLE IF NOT EXISTS {t_snapshots} (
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

CREATE TABLE IF NOT EXISTS {t_latest_snapshots} (
    document_id BYTEA NOT NULL CHECK (octet_length(document_id) = 16),
    scope_id BYTEA NOT NULL CHECK (octet_length(scope_id) = 16),
    generation BYTEA NOT NULL CHECK (octet_length(generation) = 8),
    PRIMARY KEY (document_id, scope_id),
    FOREIGN KEY (document_id, scope_id, generation)
        REFERENCES {t_snapshots} (document_id, scope_id, generation)
        ON DELETE CASCADE
);

CREATE TABLE IF NOT EXISTS {t_checkpoints} (
    document_id BYTEA NOT NULL CHECK (octet_length(document_id) = 16),
    scope_id BYTEA NOT NULL CHECK (octet_length(scope_id) = 16),
    checkpoint_id BYTEA NOT NULL CHECK (octet_length(checkpoint_id) = 16),
    snapshot_generation BYTEA NOT NULL CHECK (octet_length(snapshot_generation) = 8),
    state_hash BYTEA NOT NULL CHECK (octet_length(state_hash) = 32),
    ingest_cursor BIGINT NOT NULL CHECK (ingest_cursor >= 0),
    label TEXT NOT NULL,
    created_by TEXT,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (document_id, scope_id, checkpoint_id),
    FOREIGN KEY (document_id, scope_id, snapshot_generation)
        REFERENCES {t_snapshots} (document_id, scope_id, generation)
        ON DELETE RESTRICT
);

CREATE INDEX IF NOT EXISTS arca_checkpoints_snapshot_idx
    ON {t_checkpoints} (document_id, scope_id, snapshot_generation);

CREATE TABLE IF NOT EXISTS {t_scope_predecessors} (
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

CREATE TABLE IF NOT EXISTS {t_sealed_scopes} (
    document_id BYTEA NOT NULL CHECK (octet_length(document_id) = 16),
    scope_id BYTEA NOT NULL CHECK (octet_length(scope_id) = 16),
    sealed_state_hash BYTEA NOT NULL CHECK (octet_length(sealed_state_hash) = 32),
    sealed_heads BYTEA NOT NULL,
    sealed_ingest_cursor BYTEA NOT NULL CHECK (octet_length(sealed_ingest_cursor) = 8),
    successor_document_id BYTEA NOT NULL CHECK (octet_length(successor_document_id) = 16),
    successor_scope_id BYTEA NOT NULL CHECK (octet_length(successor_scope_id) = 16),
    successor_id_map BYTEA,
    restored_checkpoint_id BYTEA CHECK (restored_checkpoint_id IS NULL OR octet_length(restored_checkpoint_id) = 16),
    restored_state_hash BYTEA CHECK (restored_state_hash IS NULL OR octet_length(restored_state_hash) = 32),
    sealed_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (document_id, scope_id),
    CHECK (document_id <> successor_document_id OR scope_id <> successor_scope_id),
    CHECK ((restored_checkpoint_id IS NULL) = (restored_state_hash IS NULL))
);

ALTER TABLE {t_sealed_scopes}
    ADD COLUMN IF NOT EXISTS successor_id_map BYTEA;
ALTER TABLE {t_sealed_scopes}
    ADD COLUMN IF NOT EXISTS restored_checkpoint_id BYTEA;
ALTER TABLE {t_sealed_scopes}
    ADD COLUMN IF NOT EXISTS restored_state_hash BYTEA;

CREATE TABLE IF NOT EXISTS {t_purged_scopes} (
    document_id BYTEA NOT NULL CHECK (octet_length(document_id) = 16),
    scope_id BYTEA NOT NULL CHECK (octet_length(scope_id) = 16),
    purged_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (document_id, scope_id)
);

CREATE TABLE IF NOT EXISTS {t_scope_compaction} (
    document_id BYTEA NOT NULL CHECK (octet_length(document_id) = 16),
    scope_id BYTEA NOT NULL CHECK (octet_length(scope_id) = 16),
    pruned_through_cursor BIGINT NOT NULL DEFAULT 0 CHECK (pruned_through_cursor >= 0),
    high_water_cursor BIGINT NOT NULL DEFAULT 0 CHECK (high_water_cursor >= 0),
    pruned_actor_max BYTEA NOT NULL,
    pruned_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (document_id, scope_id)
);

CREATE TABLE IF NOT EXISTS {t_room_leases} (
    document_id BYTEA NOT NULL CHECK (octet_length(document_id) = 16),
    scope_id BYTEA NOT NULL CHECK (octet_length(scope_id) = 16),
    owner_id BYTEA NOT NULL CHECK (octet_length(owner_id) = 16),
    fencing_generation BIGINT NOT NULL CHECK (fencing_generation >= 1),
    leased_until TIMESTAMPTZ NOT NULL,
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (document_id, scope_id)
);

CREATE TABLE IF NOT EXISTS {t_provider_meta} (
    singleton SMALLINT PRIMARY KEY CHECK (singleton = 1),
    provider_log_id BYTEA NOT NULL CHECK (octet_length(provider_log_id) = 16),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE TABLE IF NOT EXISTS {t_feed_events} (
    global_cursor BIGSERIAL PRIMARY KEY,
    event_kind SMALLINT NOT NULL CHECK (event_kind IN (0, 1, 2)),
    document_id BYTEA NOT NULL CHECK (octet_length(document_id) = 16),
    scope_id BYTEA NOT NULL CHECK (octet_length(scope_id) = 16),
    ingest_cursor BIGINT NOT NULL DEFAULT 0 CHECK (ingest_cursor >= 0),
    change_id BYTEA CHECK (change_id IS NULL OR octet_length(change_id) = 32),
    successor_document_id BYTEA CHECK (successor_document_id IS NULL OR octet_length(successor_document_id) = 16),
    successor_scope_id BYTEA CHECK (successor_scope_id IS NULL OR octet_length(successor_scope_id) = 16),
    sealed_state_hash BYTEA CHECK (sealed_state_hash IS NULL OR octet_length(sealed_state_hash) = 32),
    is_checkpoint_restore BOOLEAN NOT NULL DEFAULT FALSE,
    purge_mode SMALLINT CHECK (purge_mode IS NULL OR purge_mode IN (0, 1)),
    recorded_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX IF NOT EXISTS arca_feed_events_doc_cursor_idx
    ON {t_feed_events} (document_id, global_cursor);

CREATE INDEX IF NOT EXISTS arca_feed_events_scope_kind_idx
    ON {t_feed_events} (document_id, scope_id, event_kind, global_cursor);

CREATE TABLE IF NOT EXISTS {t_client_operations} (
    document_id BYTEA NOT NULL CHECK (octet_length(document_id) = 16),
    scope_id BYTEA NOT NULL CHECK (octet_length(scope_id) = 16),
    client_operation_id TEXT NOT NULL CHECK (octet_length(client_operation_id) >= 1 AND octet_length(client_operation_id) <= 128),
    accepted_change_ids BYTEA NOT NULL,
    resulting_ingest_cursor BIGINT NOT NULL CHECK (resulting_ingest_cursor >= 0),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (document_id, scope_id, client_operation_id)
);
"#
    )
}

/// Maximum UTF-8 byte length of a client operation idempotency key (`ADR-0031` EG1).
pub const MAX_CLIENT_OPERATION_ID_BYTES: usize = 128;

/// Validates a non-empty `client_operation_id` within [`MAX_CLIENT_OPERATION_ID_BYTES`].
pub fn validate_client_operation_id(op_id: &str) -> ProviderResult<&str> {
    if op_id.is_empty() || op_id.len() > MAX_CLIENT_OPERATION_ID_BYTES {
        return Err(ProviderError::InvalidChange(CollabError::InvalidRange));
    }
    Ok(op_id)
}

/// Durable 128-bit log identity (`ADR-0031` G3).
///
/// Identifies a provider's global feed stream or a scope's cursor epoch (reset on fresh DB,
/// database restore, or scope `HardDelete` purge).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct LogId([u8; 16]);

static NEXT_LOG_ID_NONCE: AtomicU64 = AtomicU64::new(1);

impl LogId {
    /// Generates a fresh 128-bit random log identifier.
    pub fn random() -> Self {
        use sha2::{Digest, Sha256};
        use std::collections::hash_map::RandomState;
        use std::hash::BuildHasher;
        use std::io::Read;

        let mut hasher = Sha256::new();
        hasher.update(b"arca9/log-id/v1\0");
        if let Ok(mut file) = File::open("/dev/urandom") {
            let mut os_entropy = [0u8; 32];
            if file.read_exact(&mut os_entropy).is_ok() {
                hasher.update(os_entropy);
            }
        }
        let nonce = NEXT_LOG_ID_NONCE.fetch_add(1, Ordering::Relaxed);
        let now_nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        hasher.update(std::process::id().to_be_bytes());
        hasher.update(nonce.to_be_bytes());
        hasher.update(now_nanos.to_be_bytes());
        for i in 0u64..4 {
            let h = RandomState::new().hash_one((nonce, now_nanos, i));
            hasher.update(h.to_be_bytes());
        }
        let digest: [u8; 32] = hasher.finalize().into();
        let mut bytes = [0u8; 16];
        bytes.copy_from_slice(&digest[..16]);
        if bytes == [0u8; 16] {
            bytes[15] = 1;
        }
        Self(bytes)
    }

    pub const fn from_bytes(bytes: [u8; 16]) -> Self {
        Self(bytes)
    }

    pub const fn as_bytes(&self) -> &[u8; 16] {
        &self.0
    }

    pub fn try_from_slice(slice: &[u8]) -> ProviderResult<Self> {
        let bytes: [u8; 16] = slice.try_into().map_err(|_| {
            ProviderError::CorruptStore(format!("log_id expected 16 bytes, got {}", slice.len()))
        })?;
        Ok(Self(bytes))
    }

    pub fn to_hex(&self) -> String {
        const HEX: &[u8; 16] = b"0123456789abcdef";
        let mut out = String::with_capacity(32);
        for &byte in &self.0 {
            out.push(HEX[(byte >> 4) as usize] as char);
            out.push(HEX[(byte & 0x0f) as usize] as char);
        }
        out
    }

    pub fn from_hex(hex: &str) -> ProviderResult<Self> {
        if hex.len() != 32 {
            return Err(ProviderError::CorruptStore(format!(
                "log_id hex expected 32 chars, got {}",
                hex.len()
            )));
        }
        let mut bytes = [0u8; 16];
        let raw = hex.as_bytes();
        for i in 0..16 {
            let hi = decode_hex_nibble(raw[i * 2])
                .ok_or_else(|| ProviderError::CorruptStore("invalid hex in log_id".into()))?;
            let lo = decode_hex_nibble(raw[i * 2 + 1])
                .ok_or_else(|| ProviderError::CorruptStore("invalid hex in log_id".into()))?;
            bytes[i] = (hi << 4) | lo;
        }
        Ok(Self(bytes))
    }
}

impl std::fmt::Display for LogId {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.to_hex())
    }
}

/// Derives a deterministic 128-bit per-scope log identity from the durable `provider_log_id`,
/// `(document_id, scope_id)`, and the scope's latest purge watermark (`0` if never purged).
pub fn derive_scope_log_id(
    provider_log_id: LogId,
    document_id: DocumentId,
    scope_id: ScopeId,
    last_purge_global_cursor: u64,
) -> LogId {
    use sha2::{Digest, Sha256};
    let mut hasher = Sha256::new();
    hasher.update(b"arca9/scope-log-id/v1\0");
    hasher.update(provider_log_id.as_bytes());
    hasher.update(document_id.as_bytes());
    hasher.update(scope_id.as_bytes());
    hasher.update(last_purge_global_cursor.to_be_bytes());
    let digest: [u8; 32] = hasher.finalize().into();
    let mut bytes = [0u8; 16];
    bytes.copy_from_slice(&digest[..16]);
    if bytes == [0u8; 16] {
        bytes[15] = 1;
    }
    LogId::from_bytes(bytes)
}

/// Durable deduplication record for an idempotent client write (`ADR-0031` EG1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientOperationRecord {
    pub client_operation_id: String,
    pub accepted_change_ids: Vec<ChangeId>,
    pub resulting_ingest_cursor: u64,
}

/// Result of [`DurableDocumentStore::append_validated_batch_fenced_with_op_id`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientOperationAppendResult {
    pub receipt: AppendReceipt,
    /// When `Some`, `client_operation_id` was already committed earlier and no new changes were
    /// inserted; callers MUST return the original `Ack` without re-applying.
    pub deduplicated: Option<ClientOperationRecord>,
}

/// Payload variant of an event in the tenant-wide ordered multi-document feed (`ADR-0031` G1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GlobalFeedEventKind {
    Change {
        ingest_cursor: u64,
        change_id: ChangeId,
        canonical_bytes: Arc<[u8]>,
    },
    ScopeSealed {
        sealed_ingest_cursor: u64,
        successor_document_id: DocumentId,
        successor_scope_id: ScopeId,
        sealed_state_hash: Option<KernelStateHash>,
        is_checkpoint_restore: bool,
    },
    ScopePurged {
        mode: PurgeMode,
    },
}

/// A single ordered event in the provider-wide change/lineage feed (`ADR-0031` G1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GlobalFeedEvent {
    pub global_cursor: u64,
    pub document_id: DocumentId,
    pub scope_id: ScopeId,
    pub kind: GlobalFeedEventKind,
}

/// One paginated slice returned by [`DurableDocumentStore::load_global_feed_after_cursor`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GlobalFeedPage {
    pub events: Vec<GlobalFeedEvent>,
    pub next_cursor: Option<u64>,
    pub provider_log_id: LogId,
}

fn encode_change_id_list(ids: &[ChangeId]) -> ProviderResult<Vec<u8>> {
    let count = u32::try_from(ids.len()).map_err(|_| {
        ProviderError::CorruptStore("client operation change_id list exceeds u32".into())
    })?;
    let mut out = Vec::with_capacity(4 + ids.len() * 32);
    out.extend_from_slice(&count.to_be_bytes());
    for id in ids {
        out.extend_from_slice(id.as_bytes());
    }
    Ok(out)
}

fn decode_change_id_list(bytes: &[u8]) -> ProviderResult<Vec<ChangeId>> {
    if bytes.len() < 4 {
        return Err(ProviderError::CorruptStore(
            "client operation accepted_change_ids shorter than 4 bytes".into(),
        ));
    }
    let count = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as usize;
    let expected = 4usize
        .checked_add(count.checked_mul(32).ok_or_else(|| {
            ProviderError::CorruptStore("client operation change_id count overflow".into())
        })?)
        .ok_or_else(|| {
            ProviderError::CorruptStore("client operation change_id count overflow".into())
        })?;
    if bytes.len() != expected {
        return Err(ProviderError::CorruptStore(format!(
            "client operation accepted_change_ids length {} != expected {}",
            bytes.len(),
            expected
        )));
    }
    let mut out = Vec::with_capacity(count);
    for i in 0..count {
        let base = 4 + i * 32;
        let arr: [u8; 32] = bytes[base..base + 32].try_into().expect("validated len");
        out.push(ChangeId::from_bytes(arr));
    }
    Ok(out)
}

/// Unique 128-bit identity of a relay process owning room leases (`ADR-0031` Item 14f).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RoomLeaseOwnerId([u8; 16]);

static NEXT_LEASE_OWNER_NONCE: AtomicU64 = AtomicU64::new(1);

impl RoomLeaseOwnerId {
    /// Generates a fresh 128-bit random owner identifier for this relay process boot.
    pub fn random() -> Self {
        use sha2::{Digest, Sha256};
        use std::collections::hash_map::RandomState;
        use std::hash::BuildHasher;
        use std::io::Read;

        let mut hasher = Sha256::new();
        hasher.update(b"arca9/room-lease-owner/v1\0");
        if let Ok(mut file) = File::open("/dev/urandom") {
            let mut os_entropy = [0u8; 32];
            if file.read_exact(&mut os_entropy).is_ok() {
                hasher.update(os_entropy);
            }
        }
        let nonce = NEXT_LEASE_OWNER_NONCE.fetch_add(1, Ordering::Relaxed);
        let now_nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        hasher.update(std::process::id().to_be_bytes());
        hasher.update(nonce.to_be_bytes());
        hasher.update(now_nanos.to_be_bytes());
        for i in 0u64..4 {
            let h = RandomState::new().hash_one((nonce, now_nanos, i));
            hasher.update(h.to_be_bytes());
        }
        let digest: [u8; 32] = hasher.finalize().into();
        let mut bytes = [0u8; 16];
        bytes.copy_from_slice(&digest[..16]);
        if bytes == [0u8; 16] {
            bytes[15] = 1;
        }
        Self(bytes)
    }

    pub const fn from_bytes(bytes: [u8; 16]) -> Self {
        Self(bytes)
    }

    pub const fn as_bytes(&self) -> &[u8; 16] {
        &self.0
    }

    pub fn try_from_slice(slice: &[u8]) -> ProviderResult<Self> {
        let bytes: [u8; 16] = slice.try_into().map_err(|_| {
            ProviderError::CorruptStore(format!(
                "room lease owner_id expected 16 bytes, got {}",
                slice.len()
            ))
        })?;
        Ok(Self(bytes))
    }

    pub fn to_hex(&self) -> String {
        const HEX: &[u8; 16] = b"0123456789abcdef";
        let mut out = String::with_capacity(32);
        for &byte in &self.0 {
            out.push(HEX[(byte >> 4) as usize] as char);
            out.push(HEX[(byte & 0x0f) as usize] as char);
        }
        out
    }

    pub fn from_hex(hex: &str) -> ProviderResult<Self> {
        if hex.len() != 32 {
            return Err(ProviderError::CorruptStore(format!(
                "room lease owner_id hex expected 32 chars, got {}",
                hex.len()
            )));
        }
        let mut bytes = [0u8; 16];
        let raw = hex.as_bytes();
        for i in 0..16 {
            let hi = decode_hex_nibble(raw[i * 2]).ok_or_else(|| {
                ProviderError::CorruptStore("invalid hex in room lease owner_id".into())
            })?;
            let lo = decode_hex_nibble(raw[i * 2 + 1]).ok_or_else(|| {
                ProviderError::CorruptStore("invalid hex in room lease owner_id".into())
            })?;
            bytes[i] = (hi << 4) | lo;
        }
        Ok(Self(bytes))
    }
}

impl std::fmt::Display for RoomLeaseOwnerId {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.to_hex())
    }
}

fn decode_hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// Active fenced ownership lease for a single `(document_id, scope_id)` room (`ADR-0031` Item 14f).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RoomLease {
    pub owner_id: RoomLeaseOwnerId,
    pub fencing_generation: u64,
    pub ttl_secs: u64,
}

/// Purge behavior for [`DurableDocumentStore::purge_scope`] (`ADR-0031` Item 14c).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PurgeMode {
    /// Delete all scope data and record a zero-PII tombstone preventing resurrection.
    Tombstone,
    /// Delete all scope data and remove any purge tombstone (for tests or ID reuse).
    HardDelete,
}

/// Outcome returned by [`DurableDocumentStore::purge_scope`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PurgeScopeOutcome {
    pub deleted_changes: u64,
    pub deleted_snapshots: u64,
    pub tombstoned: bool,
    pub already_purged: bool,
}

/// Default batch size for chunked change-log pruning (`ADR-0031` Item 14e).
pub const DEFAULT_PRUNE_CHANGES_CHUNK_SIZE: usize = 1000;

/// Retention policy for snapshot-bounded change pruning (`ADR-0031` Item 14e).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum PruneChangesPolicy {
    /// Never prune change rows (default).
    #[default]
    Never,
    /// Prune rows strictly covered by a verified snapshot, at least `min_age_secs` old, and at
    /// least `retain_tail` cursors behind `high_water_cursor`.
    SnapshotAge { min_age_secs: u64, retain_tail: u64 },
}

/// Durable per-scope compaction watermark and pruned-actor horizon (`ADR-0031` Item 14e).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ScopeCompactionState {
    pub pruned_through_cursor: u64,
    pub high_water_cursor: u64,
    pub pruned_actor_max: BTreeMap<ActorId, u64>,
    pub pruned_at_unix_secs: u64,
}

/// Summary report returned by [`DurableDocumentStore::prune_changes`] and
/// [`DurableDocumentStore::prune_changes_with_verifier`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PruneChangesReport {
    pub pruned_rows: u64,
    pub pruned_through_cursor: u64,
    pub high_water_cursor: u64,
    pub remaining_rows: u64,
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
    /// Exact `(change_id, ingest_cursor)` pairs assigned to every newly inserted change in this
    /// batch, sorted strictly ascending by `ingest_cursor` (`ADR-0030` Item 5).
    pub inserted_cursors: Vec<(ChangeId, u64)>,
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

    /// Reads a persisted snapshot for `(document_id, scope_id)` by exact `generation`
    /// (`ADR-0030` Item 9). Read-only; never materializes phantom scopes.
    fn read_snapshot_by_generation(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        generation: u64,
    ) -> ProviderResult<Option<SnapshotRecord>> {
        Ok(self
            .read_latest_snapshot(document_id, scope_id)?
            .filter(|snap| snap.generation == generation))
    }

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

    /// Reads the durable seal record for `(document_id, scope_id)` if sealed (`ADR-0029` Addition A).
    /// Read-only; never materializes phantom scopes.
    fn read_seal_record(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
    ) -> ProviderResult<Option<ScopeSealRecord>> {
        Ok(self.read_scope_lineage(document_id, scope_id)?.seal)
    }

    /// Reads the optional canonical `successor-id-map` CBOR bytes persisted when
    /// `(document_id, scope_id)` was sealed (`ADR-0029` Addition A). Read-only; never
    /// materializes phantom scopes.
    fn read_successor_id_map(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
    ) -> ProviderResult<Option<Vec<u8>>> {
        Ok(self
            .read_seal_record(document_id, scope_id)?
            .and_then(|seal| seal.successor_id_map))
    }

    fn record_scope_predecessor(&self, record: ScopePredecessorRecord) -> ProviderResult<()>;

    fn seal_scope(&self, record: ScopeSealRecord) -> ProviderResult<()>;

    fn list_scopes(&self, document_id: DocumentId) -> ProviderResult<Vec<ScopeId>>;

    fn health_check(&self) -> ProviderResult<ProviderHealth>;

    // ---- Item 14f: Fenced room ownership leases ----

    /// Atomically acquires or takes over a fenced ownership lease for `(document_id, scope_id)`.
    /// Rejects with [`ProviderError::ScopePurged`] on a tombstoned scope or
    /// [`ProviderError::LeaseHeld`] when another owner holds an active non-expired lease.
    fn acquire_room_lease(
        &self,
        _document_id: DocumentId,
        _scope_id: ScopeId,
        owner_id: RoomLeaseOwnerId,
        ttl_secs: u64,
    ) -> ProviderResult<RoomLease> {
        validate_lease_ttl_secs(ttl_secs)?;
        Ok(RoomLease {
            owner_id,
            fencing_generation: 1,
            ttl_secs,
        })
    }

    /// Renews a batch of leases owned by `owner_id`, returning the `(document_id, scope_id)` pairs
    /// whose leases were still active and matched `(owner_id, fencing_generation)`.
    fn renew_room_leases(
        &self,
        _owner_id: RoomLeaseOwnerId,
        leases: &[(DocumentId, ScopeId, u64)],
        ttl_secs: u64,
    ) -> ProviderResult<Vec<(DocumentId, ScopeId)>> {
        if leases.is_empty() {
            return Ok(Vec::new());
        }
        validate_lease_ttl_secs(ttl_secs)?;
        Ok(leases
            .iter()
            .map(|(doc, scope, _)| (*doc, *scope))
            .collect())
    }

    /// Releases an active lease without resetting monotonic `fencing_generation`, returning `true`
    /// if a matching active lease was released.
    fn release_room_lease(
        &self,
        _document_id: DocumentId,
        _scope_id: ScopeId,
        _owner_id: RoomLeaseOwnerId,
        _generation: u64,
    ) -> ProviderResult<bool> {
        Ok(false)
    }

    /// Reports whether any non-expired room ownership lease is currently held for
    /// `(document_id, scope_id)`. Read-only; never materializes phantom scopes.
    fn has_active_room_lease(
        &self,
        _document_id: DocumentId,
        _scope_id: ScopeId,
    ) -> ProviderResult<bool> {
        Ok(false)
    }

    /// Verifies that `lease` is currently active and matches the stored lease for
    /// `(document_id, scope_id)`, returning `Err(ScopePurged)` or `Err(LeaseLost)` otherwise.
    fn verify_room_lease(
        &self,
        _document_id: DocumentId,
        _scope_id: ScopeId,
        _lease: &RoomLease,
    ) -> ProviderResult<()> {
        Ok(())
    }

    /// Fenced variant of [`DurableDocumentStore::append_batch`]. When `lease` is `Some`, fails
    /// atomically with [`ProviderError::LeaseLost`] if the lease is absent, expired, or superseded.
    fn append_batch_fenced(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        changes: &[Vec<u8>],
        _lease: Option<&RoomLease>,
    ) -> ProviderResult<AppendReceipt> {
        self.append_batch(document_id, scope_id, changes)
    }

    /// Fenced variant of [`DurableDocumentStore::append_validated_batch`].
    fn append_validated_batch_fenced(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        changes: &[Arc<ChangeRecord>],
        _lease: Option<&RoomLease>,
    ) -> ProviderResult<AppendReceipt> {
        self.append_validated_batch(document_id, scope_id, changes)
    }

    /// Fenced variant of [`DurableDocumentStore::compare_and_swap_snapshot`].
    fn compare_and_swap_snapshot_fenced(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        expected_generation: u64,
        snapshot: SnapshotRecord,
        _lease: Option<&RoomLease>,
    ) -> ProviderResult<bool> {
        self.compare_and_swap_snapshot(document_id, scope_id, expected_generation, snapshot)
    }

    /// Fenced variant of [`DurableDocumentStore::record_scope_predecessor`].
    fn record_scope_predecessor_fenced(
        &self,
        record: ScopePredecessorRecord,
        _lease: Option<&RoomLease>,
    ) -> ProviderResult<()> {
        self.record_scope_predecessor(record)
    }

    /// Fenced variant of [`DurableDocumentStore::seal_scope`].
    fn seal_scope_fenced(
        &self,
        record: ScopeSealRecord,
        _lease: Option<&RoomLease>,
    ) -> ProviderResult<()> {
        self.seal_scope(record)
    }

    // ---- Item 14c: Supported scope purge ----

    /// Reports whether `(document_id, scope_id)` carries a durable purge tombstone. Read-only;
    /// never materializes phantom scopes.
    fn is_scope_purged(
        &self,
        _document_id: DocumentId,
        _scope_id: ScopeId,
    ) -> ProviderResult<bool> {
        Ok(false)
    }

    /// Atomically purges all stored records belonging solely to `(document_id, scope_id)` without
    /// touching sealed successor scopes.
    fn purge_scope(
        &self,
        _document_id: DocumentId,
        _scope_id: ScopeId,
        _mode: PurgeMode,
    ) -> ProviderResult<PurgeScopeOutcome> {
        Err(ProviderError::Database(
            "purge_scope is not implemented by this provider wrapper".into(),
        ))
    }

    // ---- Item 14e: Snapshot-bounded change pruning ----

    /// Reads the durable compaction watermark and pruned-actor horizon for
    /// `(document_id, scope_id)`. Read-only; never materializes phantom scopes.
    fn compaction_state(
        &self,
        _document_id: DocumentId,
        _scope_id: ScopeId,
    ) -> ProviderResult<ScopeCompactionState> {
        Ok(ScopeCompactionState::default())
    }

    /// Convenience accessor returning the scope's durable `pruned_through_cursor` watermark
    /// (`ADR-0030` Item 5 / `ADR-0031` Item 14e).
    fn pruned_through_cursor(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
    ) -> ProviderResult<u64> {
        Ok(self
            .compaction_state(document_id, scope_id)?
            .pruned_through_cursor)
    }

    // ---- ADR-0030 Item 9: Named pinned checkpoints ----

    /// Persists a named checkpoint pinning `record.snapshot_generation` against snapshot retention
    /// pruning (`ADR-0030` Item 9). Unfenced convenience delegate to
    /// [`DurableDocumentStore::create_checkpoint_fenced`].
    fn create_checkpoint(&self, record: CheckpointRecord) -> ProviderResult<CheckpointRecord> {
        self.create_checkpoint_fenced(record, None)
    }

    /// Fenced variant of [`DurableDocumentStore::create_checkpoint`]. Rejects `ScopePurged`,
    /// `LeaseLost`, invalid label length (`> 256` UTF-8 bytes), or missing `snapshot_generation`
    /// (`SnapshotNotFound`).
    fn create_checkpoint_fenced(
        &self,
        _record: CheckpointRecord,
        _lease: Option<&RoomLease>,
    ) -> ProviderResult<CheckpointRecord> {
        Err(ProviderError::Database(
            "checkpoints are not implemented by this provider wrapper".into(),
        ))
    }

    /// Lists all checkpoints for `(document_id, scope_id)` ordered by `snapshot_generation`
    /// ascending, then `checkpoint_id` ascending. Read-only; never materializes phantom scopes.
    fn list_checkpoints(
        &self,
        _document_id: DocumentId,
        _scope_id: ScopeId,
    ) -> ProviderResult<Vec<CheckpointRecord>> {
        Ok(Vec::new())
    }

    /// Reads a single checkpoint by `(document_id, scope_id, checkpoint_id)`. Read-only; never
    /// materializes phantom scopes.
    fn read_checkpoint(
        &self,
        _document_id: DocumentId,
        _scope_id: ScopeId,
        _checkpoint_id: CheckpointId,
    ) -> ProviderResult<Option<CheckpointRecord>> {
        Ok(None)
    }

    /// Deletes a named checkpoint (`ADR-0030` Item 9), returning `true` if the checkpoint existed.
    /// Unfenced convenience delegate to [`DurableDocumentStore::delete_checkpoint_fenced`].
    fn delete_checkpoint(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        checkpoint_id: CheckpointId,
    ) -> ProviderResult<bool> {
        self.delete_checkpoint_fenced(document_id, scope_id, checkpoint_id, None)
    }

    /// Fenced variant of [`DurableDocumentStore::delete_checkpoint`]. Rejects `ScopePurged` and
    /// `LeaseLost`.
    fn delete_checkpoint_fenced(
        &self,
        _document_id: DocumentId,
        _scope_id: ScopeId,
        _checkpoint_id: CheckpointId,
        _lease: Option<&RoomLease>,
    ) -> ProviderResult<bool> {
        Err(ProviderError::Database(
            "checkpoints are not implemented by this provider wrapper".into(),
        ))
    }

    /// Prunes changes covered by a verified snapshot according to `policy` in chunks of
    /// `chunk_size` (defaulting to [`DEFAULT_PRUNE_CHANGES_CHUNK_SIZE`] when `0`).
    fn prune_changes(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        policy: PruneChangesPolicy,
        chunk_size: usize,
    ) -> ProviderResult<PruneChangesReport> {
        self.prune_changes_with_verifier(
            document_id,
            scope_id,
            policy,
            chunk_size,
            &validate_snapshot_record,
        )
    }

    /// Like [`DurableDocumentStore::prune_changes`], additionally invoking `verify_snapshot` on
    /// the covering snapshot (for example `Snapshot::decode_canonical` + `state_hash` verification
    /// from `collab-relay`) before deleting any change rows or advancing `pruned_through_cursor`.
    fn prune_changes_with_verifier(
        &self,
        _document_id: DocumentId,
        _scope_id: ScopeId,
        policy: PruneChangesPolicy,
        _chunk_size: usize,
        _verify_snapshot: &(dyn Fn(&SnapshotRecord) -> ProviderResult<()> + Sync),
    ) -> ProviderResult<PruneChangesReport> {
        match policy {
            PruneChangesPolicy::Never => Ok(PruneChangesReport::default()),
            PruneChangesPolicy::SnapshotAge { .. } => Err(ProviderError::Database(
                "prune_changes is not implemented by this provider wrapper".into(),
            )),
        }
    }

    // ---- ADR-0031 G1/G3/EG1: Log identity, global multi-doc feed, and client op idempotency ----

    /// Returns the durable 128-bit identity of this provider instance's global log (`ADR-0031` G3).
    fn provider_log_id(&self) -> ProviderResult<LogId> {
        Ok(LogId::from_bytes([0u8; 16]))
    }

    /// Returns the durable 128-bit log identity for `(document_id, scope_id)`, derived from
    /// [`Self::provider_log_id`] and reset whenever the scope undergoes a purge. Read-only; never
    /// materializes phantom scopes.
    fn scope_log_id(&self, document_id: DocumentId, scope_id: ScopeId) -> ProviderResult<LogId> {
        let provider_id = self.provider_log_id()?;
        Ok(derive_scope_log_id(provider_id, document_id, scope_id, 0))
    }

    /// Returns the highest global feed cursor durable across all scopes (`0` when empty).
    fn latest_global_feed_cursor(&self) -> ProviderResult<u64> {
        Ok(0)
    }

    /// Loads up to `limit` ordered global feed events strictly after `cursor` (`0` when `None`).
    /// When `document_filter` is `Some`, only events matching one of those document IDs are
    /// returned. Fails with [`ProviderError::CursorPruned`] if an unpurged change event's bytes
    /// were already pruned by snapshot-bounded change pruning.
    fn load_global_feed_after_cursor(
        &self,
        cursor: Option<u64>,
        document_filter: Option<&BTreeSet<DocumentId>>,
        limit: usize,
    ) -> ProviderResult<GlobalFeedPage> {
        let _ = (document_filter, limit);
        Ok(GlobalFeedPage {
            events: Vec::new(),
            next_cursor: cursor,
            provider_log_id: self.provider_log_id()?,
        })
    }

    /// Looks up a previously committed `client_operation_id` for `(document_id, scope_id)`.
    /// Read-only; never materializes phantom scopes.
    fn lookup_client_operation(
        &self,
        _document_id: DocumentId,
        _scope_id: ScopeId,
        _client_operation_id: &str,
    ) -> ProviderResult<Option<ClientOperationRecord>> {
        Ok(None)
    }

    /// Fenced change append that atomically deduplicates and persists `client_operation_id` in the
    /// same durable transaction as the appended changes (`ADR-0031` EG1).
    fn append_validated_batch_fenced_with_op_id(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        changes: &[Arc<ChangeRecord>],
        lease: Option<&RoomLease>,
        client_operation_id: Option<&str>,
    ) -> ProviderResult<ClientOperationAppendResult> {
        if let Some(op_id) = client_operation_id {
            validate_client_operation_id(op_id)?;
        }
        let receipt = self.append_validated_batch_fenced(document_id, scope_id, changes, lease)?;
        Ok(ClientOperationAppendResult {
            receipt,
            deduplicated: None,
        })
    }
}

const MAX_LEASE_TTL_SECS: u64 = 365 * 24 * 3600;

fn validate_lease_ttl_secs(ttl_secs: u64) -> ProviderResult<u64> {
    if ttl_secs == 0 || ttl_secs > MAX_LEASE_TTL_SECS {
        return Err(ProviderError::InvalidChange(CollabError::InvalidRange));
    }
    Ok(ttl_secs)
}

fn system_now_nanos() -> i128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_nanos() as i128)
        .unwrap_or(0)
}

fn now_nanos_with_offset(clock_offset_secs: &AtomicU64) -> i128 {
    let offset = i128::from(clock_offset_secs.load(Ordering::Relaxed)) * 1_000_000_000;
    system_now_nanos().saturating_add(offset)
}

fn now_secs_with_offset(clock_offset_secs: &AtomicU64) -> u64 {
    let nanos = now_nanos_with_offset(clock_offset_secs);
    u64::try_from(nanos / 1_000_000_000).unwrap_or(0)
}

fn lease_deadline_nanos(now_nanos: i128, ttl_secs: u64) -> i128 {
    now_nanos.saturating_add(i128::from(ttl_secs) * 1_000_000_000)
}

fn remaining_lease_retry_after_ms(leased_until_nanos: i128, now_nanos: i128) -> u64 {
    let remaining_nanos = leased_until_nanos.saturating_sub(now_nanos).max(0);
    let ms = remaining_nanos.saturating_add(999_999) / 1_000_000;
    u64::try_from(ms).unwrap_or(u64::MAX).max(1)
}

#[derive(Debug, Clone)]
enum StoredGlobalFeedKind {
    Change {
        ingest_cursor: u64,
        change_id: ChangeId,
    },
    ScopeSealed {
        sealed_ingest_cursor: u64,
        successor_document_id: DocumentId,
        successor_scope_id: ScopeId,
        sealed_state_hash: Option<KernelStateHash>,
        is_checkpoint_restore: bool,
    },
    ScopePurged {
        mode: PurgeMode,
    },
}

#[derive(Debug, Clone)]
struct StoredGlobalFeedEntry {
    global_cursor: u64,
    document_id: DocumentId,
    scope_id: ScopeId,
    kind: StoredGlobalFeedKind,
}

#[derive(Debug, Default)]
struct GlobalFeedLog {
    next_cursor: u64,
    entries: Vec<StoredGlobalFeedEntry>,
    last_purge_cursor: BTreeMap<ScopeKey, u64>,
}

impl GlobalFeedLog {
    fn push_changes(
        &mut self,
        document_id: DocumentId,
        scope_id: ScopeId,
        inserted_cursors: &[(ChangeId, u64)],
    ) -> Vec<StoredGlobalFeedEntry> {
        let mut added = Vec::with_capacity(inserted_cursors.len());
        for &(change_id, ingest_cursor) in inserted_cursors {
            self.next_cursor = self.next_cursor.saturating_add(1);
            let entry = StoredGlobalFeedEntry {
                global_cursor: self.next_cursor,
                document_id,
                scope_id,
                kind: StoredGlobalFeedKind::Change {
                    ingest_cursor,
                    change_id,
                },
            };
            added.push(entry.clone());
            self.entries.push(entry);
        }
        added
    }

    fn push_seal(&mut self, record: &ScopeSealRecord) -> StoredGlobalFeedEntry {
        self.next_cursor = self.next_cursor.saturating_add(1);
        let entry = StoredGlobalFeedEntry {
            global_cursor: self.next_cursor,
            document_id: record.document_id,
            scope_id: record.scope_id,
            kind: StoredGlobalFeedKind::ScopeSealed {
                sealed_ingest_cursor: record.sealed_ingest_cursor,
                successor_document_id: record.successor_document_id,
                successor_scope_id: record.successor_scope_id,
                sealed_state_hash: Some(record.sealed_state_hash),
                is_checkpoint_restore: matches!(
                    record.seal_reason,
                    SealReason::CheckpointRestore { .. }
                ),
            },
        };
        self.entries.push(entry.clone());
        entry
    }

    fn push_purge(
        &mut self,
        document_id: DocumentId,
        scope_id: ScopeId,
        mode: PurgeMode,
    ) -> StoredGlobalFeedEntry {
        // Remove prior Change entries for the purged scope so no dangling change references
        // survive GDPR purge while keeping the ScopePurged tombstone/event in global order.
        self.entries.retain(|e| {
            !(e.document_id == document_id
                && e.scope_id == scope_id
                && matches!(e.kind, StoredGlobalFeedKind::Change { .. }))
        });
        self.next_cursor = self.next_cursor.saturating_add(1);
        let cursor = self.next_cursor;
        let entry = StoredGlobalFeedEntry {
            global_cursor: cursor,
            document_id,
            scope_id,
            kind: StoredGlobalFeedKind::ScopePurged { mode },
        };
        self.entries.push(entry.clone());
        self.last_purge_cursor.insert(
            ScopeKey {
                document_id,
                scope_id,
            },
            cursor,
        );
        entry
    }

    fn last_purge_cursor_for(&self, document_id: DocumentId, scope_id: ScopeId) -> u64 {
        self.last_purge_cursor
            .get(&ScopeKey {
                document_id,
                scope_id,
            })
            .copied()
            .unwrap_or(0)
    }

    fn slice_after(
        &self,
        cursor: Option<u64>,
        document_filter: Option<&BTreeSet<DocumentId>>,
        limit: usize,
    ) -> (Vec<StoredGlobalFeedEntry>, u64) {
        let after = cursor.unwrap_or(0);
        let head = self.next_cursor;
        if limit == 0 {
            return (Vec::new(), after);
        }
        let mut out = Vec::new();
        let start = self
            .entries
            .partition_point(|entry| entry.global_cursor <= after);
        for entry in &self.entries[start..] {
            if let Some(filter) = document_filter {
                if !filter.contains(&entry.document_id) {
                    continue;
                }
            }
            out.push(entry.clone());
            if out.len() >= limit {
                break;
            }
        }
        let next = if out.len() >= limit {
            out.last().map(|e| e.global_cursor).unwrap_or(after)
        } else {
            head.max(after)
        };
        (out, next)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct StoredRoomLease {
    owner_id: RoomLeaseOwnerId,
    fencing_generation: u64,
    leased_until_nanos: i128,
}

impl StoredRoomLease {
    fn is_active_at(&self, now_nanos: i128) -> bool {
        self.leased_until_nanos > now_nanos
    }

    fn matches_active(&self, lease: &RoomLease, now_nanos: i128) -> bool {
        self.owner_id == lease.owner_id
            && self.fencing_generation == lease.fencing_generation
            && self.is_active_at(now_nanos)
    }
}

fn check_lease_or_err(
    document_id: DocumentId,
    scope_id: ScopeId,
    stored: Option<&StoredRoomLease>,
    required: Option<&RoomLease>,
    now_nanos: i128,
) -> ProviderResult<()> {
    if let Some(lease) = required {
        if !stored.is_some_and(|existing| existing.matches_active(lease, now_nanos)) {
            return Err(ProviderError::LeaseLost {
                document_id,
                scope_id,
                expected_generation: lease.fencing_generation,
            });
        }
    }
    Ok(())
}

/// Deterministic sorted binary encoding for `pruned_actor_max`:
/// `[count: u32 BE] ([actor_id: 16 bytes][max_seq: u64 BE])*`
fn encode_pruned_actor_max(map: &BTreeMap<ActorId, u64>) -> ProviderResult<Vec<u8>> {
    let count = u32::try_from(map.len()).map_err(|_| {
        ProviderError::CorruptStore("pruned_actor_max entry count exceeds u32".into())
    })?;
    let mut out = Vec::with_capacity(4 + map.len() * 24);
    out.extend_from_slice(&count.to_be_bytes());
    for (actor_id, &max_seq) in map {
        out.extend_from_slice(actor_id.as_bytes());
        out.extend_from_slice(&max_seq.to_be_bytes());
    }
    Ok(out)
}

fn decode_pruned_actor_max(bytes: &[u8]) -> ProviderResult<BTreeMap<ActorId, u64>> {
    if bytes.is_empty() {
        return Ok(BTreeMap::new());
    }
    if bytes.len() < 4 {
        return Err(ProviderError::CorruptStore(
            "pruned_actor_max buffer shorter than 4-byte count header".into(),
        ));
    }
    let count = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as usize;
    let expected_len = 4usize
        .checked_add(count.checked_mul(24).ok_or_else(|| {
            ProviderError::CorruptStore("pruned_actor_max count overflows length".into())
        })?)
        .ok_or_else(|| {
            ProviderError::CorruptStore("pruned_actor_max count overflows length".into())
        })?;
    if bytes.len() != expected_len {
        return Err(ProviderError::CorruptStore(format!(
            "pruned_actor_max byte length {} does not match header count {} (expected {})",
            bytes.len(),
            count,
            expected_len
        )));
    }
    let mut map = BTreeMap::new();
    let mut prev: Option<ActorId> = None;
    for i in 0..count {
        let base = 4 + i * 24;
        let actor_bytes: [u8; 16] = bytes[base..base + 16]
            .try_into()
            .expect("length validated above");
        let seq_bytes: [u8; 8] = bytes[base + 16..base + 24]
            .try_into()
            .expect("length validated above");
        let actor_id = ActorId::from_bytes(actor_bytes);
        if let Some(previous) = prev {
            if actor_id <= previous {
                return Err(ProviderError::CorruptStore(
                    "pruned_actor_max entries are not strictly ascending by ActorId".into(),
                ));
            }
        }
        prev = Some(actor_id);
        map.insert(actor_id, u64::from_be_bytes(seq_bytes));
    }
    Ok(map)
}

fn compute_prune_cutoff_cursor(
    snapshot_cursor: u64,
    high_water_cursor: u64,
    retain_tail: u64,
    min_age_secs: u64,
    now_secs: u64,
    first_unexpired_cursor: Option<u64>,
) -> u64 {
    let tail_bound = high_water_cursor.saturating_sub(retain_tail);
    let max_candidate = snapshot_cursor.min(tail_bound);
    let _ = now_secs;
    if min_age_secs == 0 {
        return max_candidate;
    }
    match first_unexpired_cursor {
        Some(cursor) => max_candidate.min(cursor.saturating_sub(1)),
        None => max_candidate,
    }
}

fn effective_prune_chunk_size(chunk_size: usize) -> usize {
    if chunk_size == 0 {
        DEFAULT_PRUNE_CHANGES_CHUNK_SIZE
    } else {
        chunk_size
    }
}

fn validate_checkpoint_input(record: &CheckpointRecord) -> ProviderResult<()> {
    if record.snapshot_generation == 0 || record.label.len() > MAX_CHECKPOINT_LABEL_BYTES {
        return Err(ProviderError::InvalidChange(CollabError::InvalidRange));
    }
    Ok(())
}

#[derive(Debug, Clone)]
pub struct MemoryProvider {
    // The OUTER lock guards only map lookup (insert-or-get the per-scope
    // `Arc<Mutex<ScopeState>>`); the per-scope lock guards the append/read
    // critical section, so unrelated scopes no longer serialize on one
    // another. This mirrors the FileSystemProvider layout below.
    scopes: Arc<Mutex<BTreeMap<ScopeKey, Arc<Mutex<ScopeState>>>>>,
    snapshot_retention: SnapshotRetention,
    clock_offset_secs: Arc<AtomicU64>,
    provider_log_id: LogId,
    global_feed: Arc<Mutex<GlobalFeedLog>>,
}

impl Default for MemoryProvider {
    fn default() -> Self {
        Self {
            scopes: Arc::new(Mutex::new(BTreeMap::new())),
            snapshot_retention: SnapshotRetention::default(),
            clock_offset_secs: Arc::new(AtomicU64::new(0)),
            provider_log_id: LogId::random(),
            global_feed: Arc::new(Mutex::new(GlobalFeedLog::default())),
        }
    }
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
    accepted_at_secs: BTreeMap<u64, u64>,
    // Per-scope pagination cursor. SPEC-009 makes `ingest_cursor` a
    // pagination-only value that must not participate in collaboration
    // semantics, and every cursor read is scoped by (document_id, scope_id),
    // so the sequence is per scope exactly like FileSystemProvider and the
    // per-scope MAX that Postgres reads.
    next_cursor: u64,
    snapshots: BTreeMap<u64, SnapshotRecord>,
    checkpoints: BTreeMap<CheckpointId, CheckpointRecord>,
    predecessor: Option<ScopePredecessorRecord>,
    seal: Option<ScopeSealRecord>,
    lease: Option<StoredRoomLease>,
    purged: bool,
    compaction: ScopeCompactionState,
    client_ops: BTreeMap<String, ClientOperationRecord>,
}

impl ScopeState {
    fn latest_snapshot(&self) -> Option<&SnapshotRecord> {
        self.snapshots.values().next_back()
    }

    fn effective_high_water(&self) -> u64 {
        self.next_cursor.max(self.compaction.high_water_cursor)
    }

    fn has_durable_state(&self) -> bool {
        !self.purged
            && (!self.by_id.is_empty()
                || !self.snapshots.is_empty()
                || !self.checkpoints.is_empty()
                || self.predecessor.is_some()
                || self.seal.is_some()
                || self.compaction.high_water_cursor > 0)
    }

    fn is_completely_empty(&self) -> bool {
        !self.has_durable_state() && !self.purged && self.lease.is_none()
    }
}

impl MemoryProvider {
    #[must_use]
    pub fn with_snapshot_retention(mut self, retention: SnapshotRetention) -> Self {
        self.snapshot_retention = retention;
        self
    }

    pub fn snapshot_retention(&self) -> SnapshotRetention {
        self.snapshot_retention
    }

    #[cfg(test)]
    pub(crate) fn advance_clock_secs(&self, secs: u64) {
        self.clock_offset_secs.fetch_add(secs, Ordering::Relaxed);
    }

    fn now_nanos(&self) -> i128 {
        now_nanos_with_offset(&self.clock_offset_secs)
    }

    fn now_secs(&self) -> u64 {
        now_secs_with_offset(&self.clock_offset_secs)
    }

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
    /// writes must not create entries, because `list_scopes` reports only
    /// scopes with durable state.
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

    fn remove_scope_if_completely_empty(&self, document_id: DocumentId, scope_id: ScopeId) {
        if let Ok(mut map) = self.scopes.lock() {
            let key = ScopeKey {
                document_id,
                scope_id,
            };
            let should_remove = map
                .get(&key)
                .and_then(|lock| lock.lock().ok())
                .is_some_and(|state| state.is_completely_empty());
            if should_remove {
                map.remove(&key);
            }
        }
    }
}

impl MemoryProvider {
    fn append_decoded(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        decoded: BTreeMap<ChangeId, StoredChange>,
        lease: Option<&RoomLease>,
    ) -> ProviderResult<AppendReceipt> {
        Ok(self
            .append_decoded_with_op_id(document_id, scope_id, decoded, lease, None)?
            .receipt)
    }

    fn append_decoded_with_op_id(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        decoded: BTreeMap<ChangeId, StoredChange>,
        lease: Option<&RoomLease>,
        client_operation_id: Option<&str>,
    ) -> ProviderResult<ClientOperationAppendResult> {
        if let Some(op_id) = client_operation_id {
            validate_client_operation_id(op_id)?;
        }
        let now_nanos = self.now_nanos();
        if decoded.is_empty() {
            // An empty batch must not materialize a scope entry.
            let next_cursor = match self.existing_scope_state(document_id, scope_id)? {
                Some(scope_lock) => {
                    let state = scope_lock.lock().map_err(|_| ProviderError::LockPoisoned)?;
                    if let Some(op_id) = client_operation_id {
                        if let Some(existing_op) = state.client_ops.get(op_id).cloned() {
                            return Ok(ClientOperationAppendResult {
                                receipt: AppendReceipt {
                                    inserted_ids: Vec::new(),
                                    existing_ids: existing_op.accepted_change_ids.clone(),
                                    next_cursor: existing_op.resulting_ingest_cursor,
                                    inserted_cursors: Vec::new(),
                                },
                                deduplicated: Some(existing_op),
                            });
                        }
                    }
                    if state.purged {
                        return Err(ProviderError::ScopePurged {
                            document_id,
                            scope_id,
                        });
                    }
                    check_lease_or_err(
                        document_id,
                        scope_id,
                        state.lease.as_ref(),
                        lease,
                        now_nanos,
                    )?;
                    if let Some(seal) = &state.seal {
                        return Err(ProviderError::ScopeSealed(Box::new(seal.clone())));
                    }
                    state.effective_high_water()
                }
                None => {
                    check_lease_or_err(document_id, scope_id, None, lease, now_nanos)?;
                    0
                }
            };
            return Ok(ClientOperationAppendResult {
                receipt: AppendReceipt {
                    inserted_ids: Vec::new(),
                    existing_ids: Vec::new(),
                    next_cursor,
                    inserted_cursors: Vec::new(),
                },
                deduplicated: None,
            });
        }
        let had_entry = self.existing_scope_state(document_id, scope_id)?.is_some();
        if !had_entry {
            check_lease_or_err(document_id, scope_id, None, lease, now_nanos)?;
        }
        let scope_lock = self.scope_state(document_id, scope_id)?;
        let mut state = scope_lock.lock().map_err(|_| ProviderError::LockPoisoned)?;
        if let Some(op_id) = client_operation_id {
            if let Some(existing_op) = state.client_ops.get(op_id).cloned() {
                return Ok(ClientOperationAppendResult {
                    receipt: AppendReceipt {
                        inserted_ids: Vec::new(),
                        existing_ids: existing_op.accepted_change_ids.clone(),
                        next_cursor: existing_op.resulting_ingest_cursor,
                        inserted_cursors: Vec::new(),
                    },
                    deduplicated: Some(existing_op),
                });
            }
        }
        if state.purged {
            drop(state);
            return Err(ProviderError::ScopePurged {
                document_id,
                scope_id,
            });
        }
        if let Err(error) = check_lease_or_err(
            document_id,
            scope_id,
            state.lease.as_ref(),
            lease,
            now_nanos,
        ) {
            drop(state);
            if !had_entry {
                self.remove_scope_if_completely_empty(document_id, scope_id);
            }
            return Err(error);
        }
        if let Some(seal) = state.seal.clone() {
            drop(state);
            if !had_entry {
                self.remove_scope_if_completely_empty(document_id, scope_id);
            }
            return Err(ProviderError::ScopeSealed(Box::new(seal)));
        }
        if let Err(error) = preflight_append(&state.by_id, &state.actor_clock, &decoded) {
            drop(state);
            if !had_entry {
                self.remove_scope_if_completely_empty(document_id, scope_id);
            }
            return Err(error);
        }

        let state = &mut *state;
        let now_secs = self.now_secs();
        let mut inserted_ids = Vec::new();
        let mut inserted_cursors = Vec::new();
        let mut existing_ids = Vec::new();
        let mut all_accepted_ids = Vec::with_capacity(decoded.len());
        for mut stored in decoded.into_values() {
            all_accepted_ids.push(stored.change_id);
            if state.by_id.contains_key(&stored.change_id) {
                existing_ids.push(stored.change_id);
                continue;
            }
            if state
                .compaction
                .pruned_actor_max
                .get(&stored.actor_id)
                .is_some_and(|&max_seq| stored.actor_sequence <= max_seq)
            {
                // Change falls within the already-pruned actor horizon: do not re-insert a
                // duplicate row or advance ingest_cursor.
                existing_ids.push(stored.change_id);
                continue;
            }
            let next = state.effective_high_water() + 1;
            state.next_cursor = next;
            stored.ingest_cursor = next;
            let id = stored.change_id;
            state
                .actor_clock
                .insert((stored.actor_id, stored.actor_sequence), id);
            state.by_cursor.insert(stored.ingest_cursor, id);
            state
                .accepted_at_secs
                .insert(stored.ingest_cursor, now_secs);
            state.by_id.insert(id, stored);
            inserted_ids.push(id);
            inserted_cursors.push((id, next));
        }
        let next_cursor = state.effective_high_water();
        if let Some(op_id) = client_operation_id {
            state.client_ops.insert(
                op_id.to_owned(),
                ClientOperationRecord {
                    client_operation_id: op_id.to_owned(),
                    accepted_change_ids: all_accepted_ids,
                    resulting_ingest_cursor: next_cursor,
                },
            );
        }
        if !inserted_cursors.is_empty() {
            let mut feed = self
                .global_feed
                .lock()
                .map_err(|_| ProviderError::LockPoisoned)?;
            feed.push_changes(document_id, scope_id, &inserted_cursors);
        }
        Ok(ClientOperationAppendResult {
            receipt: AppendReceipt {
                inserted_ids,
                existing_ids,
                next_cursor,
                inserted_cursors,
            },
            deduplicated: None,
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
        self.append_batch_fenced(document_id, scope_id, changes, None)
    }

    fn append_batch_fenced(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        changes: &[Vec<u8>],
        lease: Option<&RoomLease>,
    ) -> ProviderResult<AppendReceipt> {
        let decoded = decode_unique_batch(document_id, scope_id, changes)?;
        self.append_decoded(document_id, scope_id, decoded, lease)
    }

    fn append_validated_batch(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        changes: &[Arc<ChangeRecord>],
    ) -> ProviderResult<AppendReceipt> {
        self.append_validated_batch_fenced(document_id, scope_id, changes, None)
    }

    fn append_validated_batch_fenced(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        changes: &[Arc<ChangeRecord>],
        lease: Option<&RoomLease>,
    ) -> ProviderResult<AppendReceipt> {
        let decoded = unique_stored_batch(document_id, scope_id, changes)?;
        self.append_decoded(document_id, scope_id, decoded, lease)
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
        let requested_cursor = cursor.unwrap_or(0);
        if state.compaction.pruned_through_cursor > 0
            && requested_cursor < state.compaction.pruned_through_cursor
        {
            return Err(ProviderError::CursorPruned {
                requested_cursor,
                pruned_through_cursor: state.compaction.pruned_through_cursor,
            });
        }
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
        Ok(Some(state.effective_high_water()))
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
                .latest_snapshot()
                .cloned(),
            None => None,
        };
        if let Some(snapshot) = &snapshot {
            validate_snapshot_record(snapshot)?;
        }
        Ok(snapshot)
    }

    fn read_snapshot_by_generation(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        generation: u64,
    ) -> ProviderResult<Option<SnapshotRecord>> {
        let snapshot = match self.existing_scope_state(document_id, scope_id)? {
            Some(scope_lock) => scope_lock
                .lock()
                .map_err(|_| ProviderError::LockPoisoned)?
                .snapshots
                .get(&generation)
                .cloned(),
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
        Ok(state.latest_snapshot().map(|r| r.generation))
    }

    fn compare_and_swap_snapshot(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        expected_generation: u64,
        snapshot: SnapshotRecord,
    ) -> ProviderResult<bool> {
        self.compare_and_swap_snapshot_fenced(
            document_id,
            scope_id,
            expected_generation,
            snapshot,
            None,
        )
    }

    fn compare_and_swap_snapshot_fenced(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        expected_generation: u64,
        snapshot: SnapshotRecord,
        lease: Option<&RoomLease>,
    ) -> ProviderResult<bool> {
        validate_snapshot_record(&snapshot)?;
        let expected_next = expected_generation + 1;
        if snapshot.generation != expected_next {
            return Err(ProviderError::SnapshotGenerationMismatch {
                expected_next,
                actual: snapshot.generation,
            });
        }
        let now_nanos = self.now_nanos();
        // An absent scope has generation 0 (and no lease), so an unwinnable CAS
        // or missing fenced lease returns without materializing an entry.
        let had_entry = self.existing_scope_state(document_id, scope_id)?.is_some();
        let scope_lock = match self.existing_scope_state(document_id, scope_id)? {
            Some(scope_lock) => scope_lock,
            None => {
                check_lease_or_err(document_id, scope_id, None, lease, now_nanos)?;
                if expected_generation != 0 {
                    return Ok(false);
                }
                self.scope_state(document_id, scope_id)?
            }
        };
        let mut state = scope_lock.lock().map_err(|_| ProviderError::LockPoisoned)?;
        if state.purged {
            drop(state);
            return Err(ProviderError::ScopePurged {
                document_id,
                scope_id,
            });
        }
        if let Err(error) = check_lease_or_err(
            document_id,
            scope_id,
            state.lease.as_ref(),
            lease,
            now_nanos,
        ) {
            drop(state);
            if !had_entry {
                self.remove_scope_if_completely_empty(document_id, scope_id);
            }
            return Err(error);
        }
        if let Some(seal) = &state.seal {
            if snapshot.ingest_cursor > seal.sealed_ingest_cursor {
                let seal = seal.clone();
                drop(state);
                return Err(ProviderError::ScopeSealed(Box::new(seal)));
            }
        }
        let current_generation = state
            .latest_snapshot()
            .map(|snapshot| snapshot.generation)
            .unwrap_or(0);
        if current_generation != expected_generation {
            drop(state);
            if !had_entry {
                self.remove_scope_if_completely_empty(document_id, scope_id);
            }
            return Ok(false);
        }
        let new_generation = snapshot.generation;
        state.snapshots.insert(new_generation, snapshot);
        if let SnapshotRetention::KeepLatest(keep) = self.snapshot_retention {
            let min_retained_gen = new_generation.saturating_sub((keep.get() - 1) as u64);
            if min_retained_gen > 1 {
                let pinned: BTreeSet<u64> = state
                    .checkpoints
                    .values()
                    .map(|c| c.snapshot_generation)
                    .collect();
                state
                    .snapshots
                    .retain(|&gen, _| gen >= min_retained_gen || pinned.contains(&gen));
            }
        }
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

    fn read_seal_record(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
    ) -> ProviderResult<Option<ScopeSealRecord>> {
        let Some(scope_lock) = self.existing_scope_state(document_id, scope_id)? else {
            return Ok(None);
        };
        let state = scope_lock.lock().map_err(|_| ProviderError::LockPoisoned)?;
        Ok(state.seal.clone())
    }

    fn read_successor_id_map(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
    ) -> ProviderResult<Option<Vec<u8>>> {
        let Some(scope_lock) = self.existing_scope_state(document_id, scope_id)? else {
            return Ok(None);
        };
        let state = scope_lock.lock().map_err(|_| ProviderError::LockPoisoned)?;
        Ok(state
            .seal
            .as_ref()
            .and_then(|seal| seal.successor_id_map.clone()))
    }

    fn record_scope_predecessor(&self, record: ScopePredecessorRecord) -> ProviderResult<()> {
        self.record_scope_predecessor_fenced(record, None)
    }

    fn record_scope_predecessor_fenced(
        &self,
        record: ScopePredecessorRecord,
        lease: Option<&RoomLease>,
    ) -> ProviderResult<()> {
        if (record.document_id, record.scope_id)
            == (record.predecessor_document_id, record.predecessor_scope_id)
        {
            return Err(ProviderError::InvalidLineageTarget);
        }
        let now_nanos = self.now_nanos();
        let had_entry = self
            .existing_scope_state(record.document_id, record.scope_id)?
            .is_some();
        if !had_entry {
            check_lease_or_err(record.document_id, record.scope_id, None, lease, now_nanos)?;
        }
        let scope_lock = self.scope_state(record.document_id, record.scope_id)?;
        let mut state = scope_lock.lock().map_err(|_| ProviderError::LockPoisoned)?;
        if state.purged {
            drop(state);
            return Err(ProviderError::ScopePurged {
                document_id: record.document_id,
                scope_id: record.scope_id,
            });
        }
        if let Err(error) = check_lease_or_err(
            record.document_id,
            record.scope_id,
            state.lease.as_ref(),
            lease,
            now_nanos,
        ) {
            drop(state);
            if !had_entry {
                self.remove_scope_if_completely_empty(record.document_id, record.scope_id);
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
        if state.effective_high_water() > 0 || !state.snapshots.is_empty() || state.seal.is_some() {
            return Err(ProviderError::NonEmptySuccessorScope);
        }
        state.predecessor = Some(record);
        Ok(())
    }

    fn seal_scope(&self, record: ScopeSealRecord) -> ProviderResult<()> {
        self.seal_scope_fenced(record, None)
    }

    fn seal_scope_fenced(
        &self,
        record: ScopeSealRecord,
        lease: Option<&RoomLease>,
    ) -> ProviderResult<()> {
        if (record.document_id, record.scope_id)
            == (record.successor_document_id, record.successor_scope_id)
        {
            return Err(ProviderError::InvalidLineageTarget);
        }
        let now_nanos = self.now_nanos();
        let had_entry = self
            .existing_scope_state(record.document_id, record.scope_id)?
            .is_some();
        if !had_entry {
            check_lease_or_err(record.document_id, record.scope_id, None, lease, now_nanos)?;
            if record.sealed_ingest_cursor != 0 {
                return Err(ProviderError::SealCursorMismatch {
                    expected: record.sealed_ingest_cursor,
                    actual: 0,
                });
            }
        }
        let scope_lock = self.scope_state(record.document_id, record.scope_id)?;
        let mut state = scope_lock.lock().map_err(|_| ProviderError::LockPoisoned)?;
        if state.purged {
            drop(state);
            return Err(ProviderError::ScopePurged {
                document_id: record.document_id,
                scope_id: record.scope_id,
            });
        }
        if let Err(error) = check_lease_or_err(
            record.document_id,
            record.scope_id,
            state.lease.as_ref(),
            lease,
            now_nanos,
        ) {
            drop(state);
            if !had_entry {
                self.remove_scope_if_completely_empty(record.document_id, record.scope_id);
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
        let actual = state.effective_high_water();
        if actual != record.sealed_ingest_cursor {
            drop(state);
            if !had_entry {
                self.remove_scope_if_completely_empty(record.document_id, record.scope_id);
            }
            return Err(ProviderError::SealCursorMismatch {
                expected: record.sealed_ingest_cursor,
                actual,
            });
        }
        state.seal = Some(record.clone());
        {
            let mut feed = self
                .global_feed
                .lock()
                .map_err(|_| ProviderError::LockPoisoned)?;
            feed.push_seal(&record);
        }
        Ok(())
    }

    fn list_scopes(&self, document_id: DocumentId) -> ProviderResult<Vec<ScopeId>> {
        let map = self
            .scopes
            .lock()
            .map_err(|_| ProviderError::LockPoisoned)?;
        let mut scopes = Vec::new();
        for (key, scope_lock) in map.iter() {
            if key.document_id != document_id {
                continue;
            }
            let state = scope_lock.lock().map_err(|_| ProviderError::LockPoisoned)?;
            if state.has_durable_state() {
                scopes.push(key.scope_id);
            }
        }
        Ok(scopes)
    }

    fn health_check(&self) -> ProviderResult<ProviderHealth> {
        Ok(ProviderHealth {
            healthy: true,
            detail: None,
        })
    }

    fn acquire_room_lease(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        owner_id: RoomLeaseOwnerId,
        ttl_secs: u64,
    ) -> ProviderResult<RoomLease> {
        validate_lease_ttl_secs(ttl_secs)?;
        let now_nanos = self.now_nanos();
        let scope_lock = self.scope_state(document_id, scope_id)?;
        let mut state = scope_lock.lock().map_err(|_| ProviderError::LockPoisoned)?;
        if state.purged {
            return Err(ProviderError::ScopePurged {
                document_id,
                scope_id,
            });
        }
        let next_generation = match state.lease {
            None => 1,
            Some(existing) => {
                if existing.is_active_at(now_nanos) && existing.owner_id != owner_id {
                    return Err(ProviderError::LeaseHeld {
                        document_id,
                        scope_id,
                        retry_after_ms: remaining_lease_retry_after_ms(
                            existing.leased_until_nanos,
                            now_nanos,
                        ),
                    });
                }
                existing.fencing_generation.checked_add(1).ok_or_else(|| {
                    ProviderError::CorruptStore("room lease fencing_generation overflowed".into())
                })?
            }
        };
        state.lease = Some(StoredRoomLease {
            owner_id,
            fencing_generation: next_generation,
            leased_until_nanos: lease_deadline_nanos(now_nanos, ttl_secs),
        });
        Ok(RoomLease {
            owner_id,
            fencing_generation: next_generation,
            ttl_secs,
        })
    }

    fn renew_room_leases(
        &self,
        owner_id: RoomLeaseOwnerId,
        leases: &[(DocumentId, ScopeId, u64)],
        ttl_secs: u64,
    ) -> ProviderResult<Vec<(DocumentId, ScopeId)>> {
        if leases.is_empty() {
            return Ok(Vec::new());
        }
        validate_lease_ttl_secs(ttl_secs)?;
        let now_nanos = self.now_nanos();
        let new_deadline = lease_deadline_nanos(now_nanos, ttl_secs);
        let mut renewed = Vec::new();
        for &(document_id, scope_id, generation) in leases {
            let Some(scope_lock) = self.existing_scope_state(document_id, scope_id)? else {
                continue;
            };
            let mut state = scope_lock.lock().map_err(|_| ProviderError::LockPoisoned)?;
            if state.purged {
                continue;
            }
            if let Some(existing) = state.lease.as_mut() {
                if existing.owner_id == owner_id
                    && existing.fencing_generation == generation
                    && existing.is_active_at(now_nanos)
                {
                    existing.leased_until_nanos = new_deadline;
                    renewed.push((document_id, scope_id));
                }
            }
        }
        Ok(renewed)
    }

    fn release_room_lease(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        owner_id: RoomLeaseOwnerId,
        generation: u64,
    ) -> ProviderResult<bool> {
        let now_nanos = self.now_nanos();
        let Some(scope_lock) = self.existing_scope_state(document_id, scope_id)? else {
            return Ok(false);
        };
        let mut state = scope_lock.lock().map_err(|_| ProviderError::LockPoisoned)?;
        if let Some(existing) = state.lease.as_mut() {
            if existing.owner_id == owner_id
                && existing.fencing_generation == generation
                && existing.is_active_at(now_nanos)
            {
                existing.leased_until_nanos = i128::MIN;
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn has_active_room_lease(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
    ) -> ProviderResult<bool> {
        let now_nanos = self.now_nanos();
        let Some(scope_lock) = self.existing_scope_state(document_id, scope_id)? else {
            return Ok(false);
        };
        let state = scope_lock.lock().map_err(|_| ProviderError::LockPoisoned)?;
        Ok(!state.purged && state.lease.is_some_and(|l| l.is_active_at(now_nanos)))
    }

    fn verify_room_lease(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        lease: &RoomLease,
    ) -> ProviderResult<()> {
        let now_nanos = self.now_nanos();
        let Some(scope_lock) = self.existing_scope_state(document_id, scope_id)? else {
            return Err(ProviderError::LeaseLost {
                document_id,
                scope_id,
                expected_generation: lease.fencing_generation,
            });
        };
        let state = scope_lock.lock().map_err(|_| ProviderError::LockPoisoned)?;
        if state.purged {
            return Err(ProviderError::ScopePurged {
                document_id,
                scope_id,
            });
        }
        check_lease_or_err(
            document_id,
            scope_id,
            state.lease.as_ref(),
            Some(lease),
            now_nanos,
        )
    }

    fn is_scope_purged(&self, document_id: DocumentId, scope_id: ScopeId) -> ProviderResult<bool> {
        let Some(scope_lock) = self.existing_scope_state(document_id, scope_id)? else {
            return Ok(false);
        };
        let state = scope_lock.lock().map_err(|_| ProviderError::LockPoisoned)?;
        Ok(state.purged)
    }

    fn purge_scope(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        mode: PurgeMode,
    ) -> ProviderResult<PurgeScopeOutcome> {
        match mode {
            PurgeMode::Tombstone => {
                let scope_lock = self.scope_state(document_id, scope_id)?;
                let mut state = scope_lock.lock().map_err(|_| ProviderError::LockPoisoned)?;
                let was_purged = state.purged;
                let deleted_changes = state.by_id.len() as u64;
                let deleted_snapshots = state.snapshots.len() as u64;
                state.by_id.clear();
                state.actor_clock.clear();
                state.by_cursor.clear();
                state.accepted_at_secs.clear();
                state.next_cursor = 0;
                state.checkpoints.clear();
                state.snapshots.clear();
                state.predecessor = None;
                state.seal = None;
                state.lease = None;
                state.compaction = ScopeCompactionState::default();
                state.client_ops.clear();
                state.purged = true;
                let already_purged = was_purged && deleted_changes == 0 && deleted_snapshots == 0;
                if !already_purged {
                    let mut feed = self
                        .global_feed
                        .lock()
                        .map_err(|_| ProviderError::LockPoisoned)?;
                    feed.push_purge(document_id, scope_id, PurgeMode::Tombstone);
                }
                Ok(PurgeScopeOutcome {
                    deleted_changes,
                    deleted_snapshots,
                    tombstoned: true,
                    already_purged,
                })
            }
            PurgeMode::HardDelete => {
                let Some(scope_lock) = self.existing_scope_state(document_id, scope_id)? else {
                    return Ok(PurgeScopeOutcome {
                        deleted_changes: 0,
                        deleted_snapshots: 0,
                        tombstoned: false,
                        already_purged: false,
                    });
                };
                let (was_purged, deleted_changes, deleted_snapshots) = {
                    let mut state = scope_lock.lock().map_err(|_| ProviderError::LockPoisoned)?;
                    let was_purged = state.purged;
                    let deleted_changes = state.by_id.len() as u64;
                    let deleted_snapshots = state.snapshots.len() as u64;
                    let had_any = state.has_durable_state() || state.purged;
                    state.by_id.clear();
                    state.actor_clock.clear();
                    state.by_cursor.clear();
                    state.accepted_at_secs.clear();
                    state.next_cursor = 0;
                    state.checkpoints.clear();
                    state.snapshots.clear();
                    state.predecessor = None;
                    state.seal = None;
                    state.lease = None;
                    state.compaction = ScopeCompactionState::default();
                    state.client_ops.clear();
                    state.purged = false;
                    if had_any {
                        let mut feed = self
                            .global_feed
                            .lock()
                            .map_err(|_| ProviderError::LockPoisoned)?;
                        feed.push_purge(document_id, scope_id, PurgeMode::HardDelete);
                    }
                    (was_purged, deleted_changes, deleted_snapshots)
                };
                self.remove_scope_if_completely_empty(document_id, scope_id);
                Ok(PurgeScopeOutcome {
                    deleted_changes,
                    deleted_snapshots,
                    tombstoned: false,
                    already_purged: was_purged && deleted_changes == 0 && deleted_snapshots == 0,
                })
            }
        }
    }

    fn compaction_state(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
    ) -> ProviderResult<ScopeCompactionState> {
        let Some(scope_lock) = self.existing_scope_state(document_id, scope_id)? else {
            return Ok(ScopeCompactionState::default());
        };
        let state = scope_lock.lock().map_err(|_| ProviderError::LockPoisoned)?;
        Ok(state.compaction.clone())
    }

    fn prune_changes_with_verifier(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        policy: PruneChangesPolicy,
        chunk_size: usize,
        verify_snapshot: &(dyn Fn(&SnapshotRecord) -> ProviderResult<()> + Sync),
    ) -> ProviderResult<PruneChangesReport> {
        let Some(scope_lock) = self.existing_scope_state(document_id, scope_id)? else {
            return Ok(PruneChangesReport::default());
        };
        let mut state = scope_lock.lock().map_err(|_| ProviderError::LockPoisoned)?;
        if state.purged {
            return Err(ProviderError::ScopePurged {
                document_id,
                scope_id,
            });
        }
        let current_high_water = state.effective_high_water();
        let PruneChangesPolicy::SnapshotAge {
            min_age_secs,
            retain_tail,
        } = policy
        else {
            return Ok(PruneChangesReport {
                pruned_rows: 0,
                pruned_through_cursor: state.compaction.pruned_through_cursor,
                high_water_cursor: current_high_water,
                remaining_rows: state.by_id.len() as u64,
            });
        };
        let Some(snapshot) = state.latest_snapshot() else {
            return Ok(PruneChangesReport {
                pruned_rows: 0,
                pruned_through_cursor: state.compaction.pruned_through_cursor,
                high_water_cursor: current_high_water,
                remaining_rows: state.by_id.len() as u64,
            });
        };
        validate_snapshot_record(snapshot)?;
        verify_snapshot(snapshot)?;
        let snapshot_cursor = snapshot.ingest_cursor;
        if snapshot_cursor == 0 {
            return Ok(PruneChangesReport {
                pruned_rows: 0,
                pruned_through_cursor: state.compaction.pruned_through_cursor,
                high_water_cursor: current_high_water,
                remaining_rows: state.by_id.len() as u64,
            });
        }
        if snapshot_cursor > current_high_water {
            return Err(ProviderError::CorruptStore(format!(
                "covering snapshot ingest_cursor {snapshot_cursor} exceeds provider high_water_cursor {current_high_water}"
            )));
        }

        let now_secs = self.now_secs();
        let age_cutoff_secs = now_secs.saturating_sub(min_age_secs);
        let max_candidate = snapshot_cursor.min(current_high_water.saturating_sub(retain_tail));
        let first_unexpired = if min_age_secs == 0 {
            None
        } else {
            state
                .by_cursor
                .range(..=max_candidate)
                .find_map(|(&cursor, _)| {
                    let accepted_at = state
                        .accepted_at_secs
                        .get(&cursor)
                        .copied()
                        .unwrap_or(now_secs);
                    (accepted_at > age_cutoff_secs).then_some(cursor)
                })
        };
        let cutoff_cursor = compute_prune_cutoff_cursor(
            snapshot_cursor,
            current_high_water,
            retain_tail,
            min_age_secs,
            now_secs,
            first_unexpired,
        );
        let eligible_cursors: Vec<u64> = state
            .by_cursor
            .range(..=cutoff_cursor)
            .map(|(&cursor, _)| cursor)
            .collect();
        if cutoff_cursor <= state.compaction.pruned_through_cursor && eligible_cursors.is_empty() {
            return Ok(PruneChangesReport {
                pruned_rows: 0,
                pruned_through_cursor: state.compaction.pruned_through_cursor,
                high_water_cursor: current_high_water,
                remaining_rows: state.by_id.len() as u64,
            });
        }

        let chunk = effective_prune_chunk_size(chunk_size);
        let mut pruned_rows = 0u64;
        for batch in eligible_cursors.chunks(chunk) {
            for &cursor in batch {
                if let Some(change_id) = state.by_cursor.remove(&cursor) {
                    state.accepted_at_secs.remove(&cursor);
                    if let Some(stored) = state.by_id.remove(&change_id) {
                        state
                            .actor_clock
                            .remove(&(stored.actor_id, stored.actor_sequence));
                        let entry = state
                            .compaction
                            .pruned_actor_max
                            .entry(stored.actor_id)
                            .or_insert(0);
                        *entry = (*entry).max(stored.actor_sequence);
                        pruned_rows += 1;
                    }
                }
            }
            if let Some(&last_cursor) = batch.last() {
                state.compaction.pruned_through_cursor =
                    state.compaction.pruned_through_cursor.max(last_cursor);
            }
            state.compaction.high_water_cursor =
                state.compaction.high_water_cursor.max(current_high_water);
            state.compaction.pruned_at_unix_secs = now_secs;
        }
        state.compaction.pruned_through_cursor =
            state.compaction.pruned_through_cursor.max(cutoff_cursor);
        state.compaction.high_water_cursor =
            state.compaction.high_water_cursor.max(current_high_water);
        state.compaction.pruned_at_unix_secs = now_secs;
        Ok(PruneChangesReport {
            pruned_rows,
            pruned_through_cursor: state.compaction.pruned_through_cursor,
            high_water_cursor: state.compaction.high_water_cursor,
            remaining_rows: state.by_id.len() as u64,
        })
    }

    fn create_checkpoint_fenced(
        &self,
        mut record: CheckpointRecord,
        lease: Option<&RoomLease>,
    ) -> ProviderResult<CheckpointRecord> {
        validate_checkpoint_input(&record)?;
        let now_nanos = self.now_nanos();
        let Some(scope_lock) = self.existing_scope_state(record.document_id, record.scope_id)?
        else {
            check_lease_or_err(record.document_id, record.scope_id, None, lease, now_nanos)?;
            return Err(ProviderError::SnapshotNotFound {
                document_id: record.document_id,
                scope_id: record.scope_id,
                generation: record.snapshot_generation,
            });
        };
        let mut state = scope_lock.lock().map_err(|_| ProviderError::LockPoisoned)?;
        if state.purged {
            return Err(ProviderError::ScopePurged {
                document_id: record.document_id,
                scope_id: record.scope_id,
            });
        }
        check_lease_or_err(
            record.document_id,
            record.scope_id,
            state.lease.as_ref(),
            lease,
            now_nanos,
        )?;
        if !state.snapshots.contains_key(&record.snapshot_generation) {
            return Err(ProviderError::SnapshotNotFound {
                document_id: record.document_id,
                scope_id: record.scope_id,
                generation: record.snapshot_generation,
            });
        }
        if state.checkpoints.contains_key(&record.checkpoint_id) {
            return Err(ProviderError::Database(format!(
                "checkpoint {} already exists",
                record.checkpoint_id
            )));
        }
        if record.created_at_unix_secs == 0 {
            record.created_at_unix_secs = self.now_secs();
        }
        state
            .checkpoints
            .insert(record.checkpoint_id, record.clone());
        Ok(record)
    }

    fn list_checkpoints(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
    ) -> ProviderResult<Vec<CheckpointRecord>> {
        let Some(scope_lock) = self.existing_scope_state(document_id, scope_id)? else {
            return Ok(Vec::new());
        };
        let state = scope_lock.lock().map_err(|_| ProviderError::LockPoisoned)?;
        let mut list: Vec<CheckpointRecord> = state.checkpoints.values().cloned().collect();
        list.sort_by(|a, b| {
            a.snapshot_generation
                .cmp(&b.snapshot_generation)
                .then_with(|| a.checkpoint_id.cmp(&b.checkpoint_id))
        });
        Ok(list)
    }

    fn read_checkpoint(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        checkpoint_id: CheckpointId,
    ) -> ProviderResult<Option<CheckpointRecord>> {
        let Some(scope_lock) = self.existing_scope_state(document_id, scope_id)? else {
            return Ok(None);
        };
        let state = scope_lock.lock().map_err(|_| ProviderError::LockPoisoned)?;
        Ok(state.checkpoints.get(&checkpoint_id).cloned())
    }

    fn delete_checkpoint_fenced(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        checkpoint_id: CheckpointId,
        lease: Option<&RoomLease>,
    ) -> ProviderResult<bool> {
        let now_nanos = self.now_nanos();
        let Some(scope_lock) = self.existing_scope_state(document_id, scope_id)? else {
            check_lease_or_err(document_id, scope_id, None, lease, now_nanos)?;
            return Ok(false);
        };
        let mut state = scope_lock.lock().map_err(|_| ProviderError::LockPoisoned)?;
        if state.purged {
            return Err(ProviderError::ScopePurged {
                document_id,
                scope_id,
            });
        }
        check_lease_or_err(
            document_id,
            scope_id,
            state.lease.as_ref(),
            lease,
            now_nanos,
        )?;
        Ok(state.checkpoints.remove(&checkpoint_id).is_some())
    }

    fn provider_log_id(&self) -> ProviderResult<LogId> {
        Ok(self.provider_log_id)
    }

    fn scope_log_id(&self, document_id: DocumentId, scope_id: ScopeId) -> ProviderResult<LogId> {
        let last_purge = self
            .global_feed
            .lock()
            .map_err(|_| ProviderError::LockPoisoned)?
            .last_purge_cursor_for(document_id, scope_id);
        Ok(derive_scope_log_id(
            self.provider_log_id,
            document_id,
            scope_id,
            last_purge,
        ))
    }

    fn latest_global_feed_cursor(&self) -> ProviderResult<u64> {
        Ok(self
            .global_feed
            .lock()
            .map_err(|_| ProviderError::LockPoisoned)?
            .next_cursor)
    }

    fn load_global_feed_after_cursor(
        &self,
        cursor: Option<u64>,
        document_filter: Option<&BTreeSet<DocumentId>>,
        limit: usize,
    ) -> ProviderResult<GlobalFeedPage> {
        let requested_cursor = cursor.unwrap_or(0);
        let (raw_entries, next_cursor) = {
            let feed = self
                .global_feed
                .lock()
                .map_err(|_| ProviderError::LockPoisoned)?;
            feed.slice_after(cursor, document_filter, limit)
        };
        let mut events = Vec::with_capacity(raw_entries.len());
        for entry in raw_entries {
            let kind = match entry.kind {
                StoredGlobalFeedKind::Change {
                    ingest_cursor,
                    change_id,
                } => {
                    let bytes =
                        match self.existing_scope_state(entry.document_id, entry.scope_id)? {
                            Some(scope_lock) => {
                                let state =
                                    scope_lock.lock().map_err(|_| ProviderError::LockPoisoned)?;
                                state
                                    .by_id
                                    .get(&change_id)
                                    .map(|c| Arc::clone(&c.canonical_bytes))
                            }
                            None => None,
                        };
                    let Some(canonical_bytes) = bytes else {
                        return Err(ProviderError::CursorPruned {
                            requested_cursor,
                            pruned_through_cursor: entry.global_cursor,
                        });
                    };
                    GlobalFeedEventKind::Change {
                        ingest_cursor,
                        change_id,
                        canonical_bytes,
                    }
                }
                StoredGlobalFeedKind::ScopeSealed {
                    sealed_ingest_cursor,
                    successor_document_id,
                    successor_scope_id,
                    sealed_state_hash,
                    is_checkpoint_restore,
                } => GlobalFeedEventKind::ScopeSealed {
                    sealed_ingest_cursor,
                    successor_document_id,
                    successor_scope_id,
                    sealed_state_hash,
                    is_checkpoint_restore,
                },
                StoredGlobalFeedKind::ScopePurged { mode } => {
                    GlobalFeedEventKind::ScopePurged { mode }
                }
            };
            events.push(GlobalFeedEvent {
                global_cursor: entry.global_cursor,
                document_id: entry.document_id,
                scope_id: entry.scope_id,
                kind,
            });
        }
        Ok(GlobalFeedPage {
            events,
            next_cursor: Some(next_cursor),
            provider_log_id: self.provider_log_id,
        })
    }

    fn lookup_client_operation(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        client_operation_id: &str,
    ) -> ProviderResult<Option<ClientOperationRecord>> {
        validate_client_operation_id(client_operation_id)?;
        let Some(scope_lock) = self.existing_scope_state(document_id, scope_id)? else {
            return Ok(None);
        };
        let state = scope_lock.lock().map_err(|_| ProviderError::LockPoisoned)?;
        Ok(state.client_ops.get(client_operation_id).cloned())
    }

    fn append_validated_batch_fenced_with_op_id(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        changes: &[Arc<ChangeRecord>],
        lease: Option<&RoomLease>,
        client_operation_id: Option<&str>,
    ) -> ProviderResult<ClientOperationAppendResult> {
        let decoded = unique_stored_batch(document_id, scope_id, changes)?;
        self.append_decoded_with_op_id(document_id, scope_id, decoded, lease, client_operation_id)
    }
}

const ROOT_LOCK_FILE_NAME: &str = ".arca9-provider.lock";
const ROOT_LOG_ID_FILE_NAME: &str = ".arca9-provider-log-id";
const ROOT_GLOBAL_FEED_FILE_NAME: &str = ".arca9-feed.log";
const SCOPE_CLIENT_OPS_FILE_NAME: &str = "client-ops.log";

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
    clock_offset_secs: Arc<AtomicU64>,
    provider_log_id: Arc<Mutex<(LogId, bool)>>,
    global_feed: Arc<Mutex<GlobalFeedLog>>,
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
        let provider_log_id = load_fs_provider_log_id_lazy(&root)?;
        let global_feed = read_fs_global_feed(&root)?;
        Ok(Self {
            root: Arc::new(root),
            scopes: Arc::new(Mutex::new(BTreeMap::new())),
            _root_lock: Arc::new(root_lock),
            snapshot_retention: SnapshotRetention::default(),
            clock_offset_secs: Arc::new(AtomicU64::new(0)),
            provider_log_id: Arc::new(Mutex::new(provider_log_id)),
            global_feed: Arc::new(Mutex::new(global_feed)),
        })
    }

    fn ensure_provider_log_id_persisted(&self) -> ProviderResult<LogId> {
        let mut guard = self
            .provider_log_id
            .lock()
            .map_err(|_| ProviderError::LockPoisoned)?;
        if !guard.1 {
            let path = self.root.join(ROOT_LOG_ID_FILE_NAME);
            write_file_atomically(&path, guard.0.as_bytes(), self.root.as_path())?;
            guard.1 = true;
        }
        Ok(guard.0)
    }

    #[cfg(test)]
    pub(crate) fn advance_clock_secs(&self, secs: u64) {
        self.clock_offset_secs.fetch_add(secs, Ordering::Relaxed);
    }

    fn now_nanos(&self) -> i128 {
        now_nanos_with_offset(&self.clock_offset_secs)
    }

    fn now_secs(&self) -> u64 {
        now_secs_with_offset(&self.clock_offset_secs)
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
        let mut map = self
            .scopes
            .lock()
            .map_err(|_| ProviderError::LockPoisoned)?;
        let key = ScopeKey {
            document_id,
            scope_id,
        };
        if let Some(scope_lock) = map.get(&key).cloned() {
            return Ok(Some((scope_dir, scope_lock)));
        }
        if !scope_dir.exists() {
            return Ok(None);
        }
        let scope_lock = Arc::new(Mutex::new(FileScopeState::default()));
        map.insert(key, Arc::clone(&scope_lock));
        Ok(Some((scope_dir, scope_lock)))
    }

    fn remove_scope_entry_if_absent_on_disk(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        scope_dir: &Path,
        scope_lock: Arc<Mutex<FileScopeState>>,
    ) {
        let key = ScopeKey {
            document_id,
            scope_id,
        };
        if let Ok(mut map) = self.scopes.lock() {
            let can_remove = map.get(&key).is_some_and(|entry| {
                Arc::ptr_eq(entry, &scope_lock) && Arc::strong_count(entry) == 2
            });
            if can_remove && !scope_dir.exists() {
                map.remove(&key);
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
        lease: Option<&RoomLease>,
    ) -> ProviderResult<AppendReceipt> {
        Ok(self
            .append_decoded_with_op_id(document_id, scope_id, decoded, lease, None)?
            .receipt)
    }

    fn append_decoded_with_op_id(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        decoded: BTreeMap<ChangeId, StoredChange>,
        lease: Option<&RoomLease>,
        client_operation_id: Option<&str>,
    ) -> ProviderResult<ClientOperationAppendResult> {
        if let Some(op_id) = client_operation_id {
            validate_client_operation_id(op_id)?;
        }
        let now_nanos = self.now_nanos();
        if decoded.is_empty() {
            let next_cursor = match self.scope_state_if_exists(document_id, scope_id)? {
                Some((scope_dir, scope_lock)) => {
                    let mut state = scope_lock.lock().map_err(|_| ProviderError::LockPoisoned)?;
                    Self::ensure_hydrated(&mut state, document_id, scope_id, &scope_dir)?;
                    if let Some(op_id) = client_operation_id {
                        if let Some(existing_op) = state.client_ops.get(op_id).cloned() {
                            return Ok(ClientOperationAppendResult {
                                receipt: AppendReceipt {
                                    inserted_ids: Vec::new(),
                                    existing_ids: existing_op.accepted_change_ids.clone(),
                                    next_cursor: existing_op.resulting_ingest_cursor,
                                    inserted_cursors: Vec::new(),
                                },
                                deduplicated: Some(existing_op),
                            });
                        }
                    }
                    if state.purged {
                        return Err(ProviderError::ScopePurged {
                            document_id,
                            scope_id,
                        });
                    }
                    check_lease_or_err(
                        document_id,
                        scope_id,
                        state.lease.as_ref(),
                        lease,
                        now_nanos,
                    )?;
                    if let Some(seal) = &state.seal {
                        return Err(ProviderError::ScopeSealed(Box::new(seal.clone())));
                    }
                    state.effective_high_water()
                }
                None => {
                    check_lease_or_err(document_id, scope_id, None, lease, now_nanos)?;
                    0
                }
            };
            return Ok(ClientOperationAppendResult {
                receipt: AppendReceipt {
                    inserted_ids: Vec::new(),
                    existing_ids: Vec::new(),
                    next_cursor,
                    inserted_cursors: Vec::new(),
                },
                deduplicated: None,
            });
        }

        let scope_dir = self.scope_dir(document_id, scope_id);
        let had_entry = self.existing_scope_state(document_id, scope_id)?.is_some();
        if !had_entry && !scope_dir.exists() {
            check_lease_or_err(document_id, scope_id, None, lease, now_nanos)?;
        }
        let scope_lock = self.scope_state(document_id, scope_id)?;
        let mut state = scope_lock.lock().map_err(|_| ProviderError::LockPoisoned)?;
        if let Err(error) = Self::ensure_hydrated(&mut state, document_id, scope_id, &scope_dir) {
            drop(state);
            if !had_entry {
                self.remove_scope_entry_if_absent_on_disk(
                    document_id,
                    scope_id,
                    &scope_dir,
                    scope_lock,
                );
            }
            return Err(error);
        }
        if let Some(op_id) = client_operation_id {
            if let Some(existing_op) = state.client_ops.get(op_id).cloned() {
                return Ok(ClientOperationAppendResult {
                    receipt: AppendReceipt {
                        inserted_ids: Vec::new(),
                        existing_ids: existing_op.accepted_change_ids.clone(),
                        next_cursor: existing_op.resulting_ingest_cursor,
                        inserted_cursors: Vec::new(),
                    },
                    deduplicated: Some(existing_op),
                });
            }
        }
        if state.purged {
            drop(state);
            return Err(ProviderError::ScopePurged {
                document_id,
                scope_id,
            });
        }
        if let Err(error) = check_lease_or_err(
            document_id,
            scope_id,
            state.lease.as_ref(),
            lease,
            now_nanos,
        ) {
            drop(state);
            if !had_entry {
                self.remove_scope_entry_if_absent_on_disk(
                    document_id,
                    scope_id,
                    &scope_dir,
                    scope_lock,
                );
            }
            return Err(error);
        }
        if let Some(seal) = state.seal.clone() {
            drop(state);
            if !had_entry {
                self.remove_scope_entry_if_absent_on_disk(
                    document_id,
                    scope_id,
                    &scope_dir,
                    scope_lock,
                );
            }
            return Err(ProviderError::ScopeSealed(Box::new(seal)));
        }
        if let Err(error) =
            preflight_append_fs(&scope_dir, &state.by_id, &state.actor_clock, &decoded)
        {
            drop(state);
            if !had_entry {
                self.remove_scope_entry_if_absent_on_disk(
                    document_id,
                    scope_id,
                    &scope_dir,
                    scope_lock,
                );
            }
            return Err(error);
        }
        let state = &mut *state;
        let mut candidates = Vec::new();
        let mut existing = Vec::new();
        let mut all_accepted_ids = Vec::with_capacity(decoded.len());
        for change in decoded.values() {
            all_accepted_ids.push(change.change_id);
            if state.by_id.contains_key(&change.change_id) {
                existing.push(change.change_id);
                continue;
            }
            if state
                .compaction
                .pruned_actor_max
                .get(&change.actor_id)
                .is_some_and(|&max_seq| change.actor_sequence <= max_seq)
            {
                // Change falls within the already-pruned actor horizon: do not re-insert.
                existing.push(change.change_id);
                continue;
            }
            candidates.push(change);
        }
        if !candidates.is_empty() {
            fs::create_dir_all(changes_dir(&scope_dir)).map_err(io_error)?;
        }

        // Phase 1: persist every new change file before touching the cached
        // index, so an error here leaves cache and disk consistent. Change
        // files land (fsynced) before their log lines; a crash in between
        // leaves an orphan change file that rehydration ignores (the log is
        // the cursor authority) and a later re-append heals idempotently.
        for change in &candidates {
            write_change_file(&scope_dir, change)?;
        }
        if !candidates.is_empty() {
            sync_dir(changes_dir(&scope_dir).as_path())?;
        }

        // Phase 2: assign cursors in memory (infallible).
        let now_secs = self.now_secs();
        let mut inserted = Vec::new();
        let mut inserted_cursors = Vec::new();
        let mut new_log_lines = Vec::new();
        for change in candidates {
            let cursor = state.effective_high_water() + 1;
            state.next_cursor = cursor;
            state
                .actor_clock
                .insert((change.actor_id, change.actor_sequence), change.change_id);
            state.by_cursor.insert(cursor, change.change_id);
            state.accepted_at_secs.insert(cursor, now_secs);
            new_log_lines.push((
                cursor,
                change.change_id,
                change.actor_id,
                change.actor_sequence,
            ));
            inserted.push(change.change_id);
            inserted_cursors.push((change.change_id, cursor));
            state.by_id.insert(
                change.change_id,
                StoredChangeMeta {
                    actor_id: change.actor_id,
                    actor_sequence: change.actor_sequence,
                    ingest_cursor: cursor,
                },
            );
        }
        let next_cursor = state.effective_high_water();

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
        if let Some(op_id) = client_operation_id {
            let op_record = ClientOperationRecord {
                client_operation_id: op_id.to_owned(),
                accepted_change_ids: all_accepted_ids,
                resulting_ingest_cursor: next_cursor,
            };
            fs::create_dir_all(&scope_dir).map_err(io_error)?;
            append_fs_client_op(&scope_dir, &op_record)?;
            state.client_ops.insert(op_id.to_owned(), op_record);
        }
        if !inserted_cursors.is_empty() {
            let _ = self.ensure_provider_log_id_persisted()?;
            let mut feed = self
                .global_feed
                .lock()
                .map_err(|_| ProviderError::LockPoisoned)?;
            let added = feed.push_changes(document_id, scope_id, &inserted_cursors);
            append_fs_global_feed_entries(self.root.as_path(), &added)?;
        }

        Ok(ClientOperationAppendResult {
            receipt: AppendReceipt {
                inserted_ids: inserted,
                existing_ids: existing,
                next_cursor,
                inserted_cursors,
            },
            deduplicated: None,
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
        self.append_batch_fenced(document_id, scope_id, changes, None)
    }

    fn append_batch_fenced(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        changes: &[Vec<u8>],
        lease: Option<&RoomLease>,
    ) -> ProviderResult<AppendReceipt> {
        let decoded = decode_unique_batch(document_id, scope_id, changes)?;
        self.append_decoded(document_id, scope_id, decoded, lease)
    }

    fn append_validated_batch(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        changes: &[Arc<ChangeRecord>],
    ) -> ProviderResult<AppendReceipt> {
        self.append_validated_batch_fenced(document_id, scope_id, changes, None)
    }

    fn append_validated_batch_fenced(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        changes: &[Arc<ChangeRecord>],
        lease: Option<&RoomLease>,
    ) -> ProviderResult<AppendReceipt> {
        let decoded = unique_stored_batch(document_id, scope_id, changes)?;
        self.append_decoded(document_id, scope_id, decoded, lease)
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
        let requested_cursor = cursor.unwrap_or(0);
        if state.compaction.pruned_through_cursor > 0
            && requested_cursor < state.compaction.pruned_through_cursor
        {
            return Err(ProviderError::CursorPruned {
                requested_cursor,
                pruned_through_cursor: state.compaction.pruned_through_cursor,
            });
        }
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
        Ok(Some(state.effective_high_water()))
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

    fn read_snapshot_by_generation(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        generation: u64,
    ) -> ProviderResult<Option<SnapshotRecord>> {
        if generation == 0 {
            return Ok(None);
        }
        let Some((scope_dir, scope_lock)) = self.scope_state_if_exists(document_id, scope_id)?
        else {
            return Ok(None);
        };
        let _guard = scope_lock.lock().map_err(|_| ProviderError::LockPoisoned)?;
        read_filesystem_snapshot_by_generation(&scope_dir, generation)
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
        self.compare_and_swap_snapshot_fenced(
            document_id,
            scope_id,
            expected_generation,
            snapshot,
            None,
        )
    }

    fn compare_and_swap_snapshot_fenced(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        expected_generation: u64,
        snapshot: SnapshotRecord,
        lease: Option<&RoomLease>,
    ) -> ProviderResult<bool> {
        validate_snapshot_record(&snapshot)?;
        let expected_next = expected_generation + 1;
        if snapshot.generation != expected_next {
            return Err(ProviderError::SnapshotGenerationMismatch {
                expected_next,
                actual: snapshot.generation,
            });
        }
        let now_nanos = self.now_nanos();
        let had_entry = self.existing_scope_state(document_id, scope_id)?.is_some();
        let (scope_dir, scope_lock) = if expected_generation != 0 {
            let Some(found) = self.scope_state_if_exists(document_id, scope_id)? else {
                check_lease_or_err(document_id, scope_id, None, lease, now_nanos)?;
                return Ok(false);
            };
            found
        } else {
            let scope_dir = self.scope_dir(document_id, scope_id);
            if !had_entry && !scope_dir.exists() {
                check_lease_or_err(document_id, scope_id, None, lease, now_nanos)?;
            }
            (scope_dir, self.scope_state(document_id, scope_id)?)
        };
        let state = scope_lock.lock().map_err(|_| ProviderError::LockPoisoned)?;
        let is_purged = if state.hydrated {
            state.purged
        } else {
            match read_filesystem_purged(document_id, scope_id, &scope_dir) {
                Ok(purged) => purged,
                Err(error) => {
                    drop(state);
                    if !had_entry {
                        self.remove_scope_entry_if_absent_on_disk(
                            document_id,
                            scope_id,
                            &scope_dir,
                            scope_lock,
                        );
                    }
                    return Err(error);
                }
            }
        };
        if is_purged {
            drop(state);
            return Err(ProviderError::ScopePurged {
                document_id,
                scope_id,
            });
        }
        if lease.is_some() {
            let stored_lease = if state.hydrated {
                state.lease
            } else {
                match read_filesystem_lease(document_id, scope_id, &scope_dir) {
                    Ok(stored) => stored,
                    Err(error) => {
                        drop(state);
                        if !had_entry {
                            self.remove_scope_entry_if_absent_on_disk(
                                document_id,
                                scope_id,
                                &scope_dir,
                                scope_lock,
                            );
                        }
                        return Err(error);
                    }
                }
            };
            if let Err(error) = check_lease_or_err(
                document_id,
                scope_id,
                stored_lease.as_ref(),
                lease,
                now_nanos,
            ) {
                drop(state);
                if !had_entry {
                    self.remove_scope_entry_if_absent_on_disk(
                        document_id,
                        scope_id,
                        &scope_dir,
                        scope_lock,
                    );
                }
                return Err(error);
            }
        }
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
                            scope_lock,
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
            let pinned = read_filesystem_pinned_generations(document_id, scope_id, &scope_dir)?;
            prune_filesystem_snapshots(&scope_dir, min_retained_gen, &pinned)?;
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
                self.remove_scope_entry_if_absent_on_disk(
                    document_id,
                    scope_id,
                    &scope_dir,
                    scope_lock,
                );
            }
            return Err(error);
        }
        Ok(ScopeLineage {
            predecessor: state.predecessor.clone(),
            seal: state.seal.clone(),
        })
    }

    fn read_seal_record(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
    ) -> ProviderResult<Option<ScopeSealRecord>> {
        let Some((scope_dir, scope_lock)) = self.scope_state_if_exists(document_id, scope_id)?
        else {
            return Ok(None);
        };
        let state = scope_lock.lock().map_err(|_| ProviderError::LockPoisoned)?;
        if state.hydrated {
            Ok(state.seal.clone())
        } else {
            read_filesystem_seal(document_id, scope_id, &scope_dir)
        }
    }

    fn read_successor_id_map(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
    ) -> ProviderResult<Option<Vec<u8>>> {
        let Some((scope_dir, scope_lock)) = self.scope_state_if_exists(document_id, scope_id)?
        else {
            return Ok(None);
        };
        let state = scope_lock.lock().map_err(|_| ProviderError::LockPoisoned)?;
        if state.hydrated {
            Ok(state
                .seal
                .as_ref()
                .and_then(|seal| seal.successor_id_map.clone()))
        } else if !seal_meta_path(&scope_dir).exists() {
            Ok(None)
        } else {
            read_filesystem_seal_id_map(document_id, scope_id, &scope_dir)
        }
    }

    fn record_scope_predecessor(&self, record: ScopePredecessorRecord) -> ProviderResult<()> {
        self.record_scope_predecessor_fenced(record, None)
    }

    fn record_scope_predecessor_fenced(
        &self,
        record: ScopePredecessorRecord,
        lease: Option<&RoomLease>,
    ) -> ProviderResult<()> {
        if (record.document_id, record.scope_id)
            == (record.predecessor_document_id, record.predecessor_scope_id)
        {
            return Err(ProviderError::InvalidLineageTarget);
        }
        let now_nanos = self.now_nanos();
        let scope_dir = self.scope_dir(record.document_id, record.scope_id);
        let had_entry = self
            .existing_scope_state(record.document_id, record.scope_id)?
            .is_some();
        if !had_entry && !scope_dir.exists() {
            check_lease_or_err(record.document_id, record.scope_id, None, lease, now_nanos)?;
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
                    scope_lock,
                );
            }
            return Err(error);
        }
        if state.purged {
            drop(state);
            return Err(ProviderError::ScopePurged {
                document_id: record.document_id,
                scope_id: record.scope_id,
            });
        }
        if let Err(error) = check_lease_or_err(
            record.document_id,
            record.scope_id,
            state.lease.as_ref(),
            lease,
            now_nanos,
        ) {
            drop(state);
            if !had_entry {
                self.remove_scope_entry_if_absent_on_disk(
                    record.document_id,
                    record.scope_id,
                    &scope_dir,
                    scope_lock,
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
        if state.effective_high_water() > 0 || has_snapshot || state.seal.is_some() {
            drop(state);
            if !had_entry {
                self.remove_scope_entry_if_absent_on_disk(
                    record.document_id,
                    record.scope_id,
                    &scope_dir,
                    scope_lock,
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
                    scope_lock,
                );
            }
            return Err(error);
        }
        state.predecessor = Some(record);
        Ok(())
    }

    fn seal_scope(&self, record: ScopeSealRecord) -> ProviderResult<()> {
        self.seal_scope_fenced(record, None)
    }

    fn seal_scope_fenced(
        &self,
        record: ScopeSealRecord,
        lease: Option<&RoomLease>,
    ) -> ProviderResult<()> {
        if (record.document_id, record.scope_id)
            == (record.successor_document_id, record.successor_scope_id)
        {
            return Err(ProviderError::InvalidLineageTarget);
        }
        let now_nanos = self.now_nanos();
        let scope_dir = self.scope_dir(record.document_id, record.scope_id);
        let had_entry = self
            .existing_scope_state(record.document_id, record.scope_id)?
            .is_some();
        if !had_entry && !scope_dir.exists() {
            check_lease_or_err(record.document_id, record.scope_id, None, lease, now_nanos)?;
            if record.sealed_ingest_cursor != 0 {
                return Err(ProviderError::SealCursorMismatch {
                    expected: record.sealed_ingest_cursor,
                    actual: 0,
                });
            }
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
                    scope_lock,
                );
            }
            return Err(error);
        }
        if state.purged {
            drop(state);
            return Err(ProviderError::ScopePurged {
                document_id: record.document_id,
                scope_id: record.scope_id,
            });
        }
        if let Err(error) = check_lease_or_err(
            record.document_id,
            record.scope_id,
            state.lease.as_ref(),
            lease,
            now_nanos,
        ) {
            drop(state);
            if !had_entry {
                self.remove_scope_entry_if_absent_on_disk(
                    record.document_id,
                    record.scope_id,
                    &scope_dir,
                    scope_lock,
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
        let actual = state.effective_high_water();
        if actual != record.sealed_ingest_cursor {
            drop(state);
            if !had_entry {
                self.remove_scope_entry_if_absent_on_disk(
                    record.document_id,
                    record.scope_id,
                    &scope_dir,
                    scope_lock,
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
                    scope_lock,
                );
            }
            return Err(error);
        }
        state.seal = Some(record.clone());
        {
            let _ = self.ensure_provider_log_id_persisted()?;
            let mut feed = self
                .global_feed
                .lock()
                .map_err(|_| ProviderError::LockPoisoned)?;
            let entry = feed.push_seal(&record);
            append_fs_global_feed_entries(self.root.as_path(), &[entry])?;
        }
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

    fn acquire_room_lease(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        owner_id: RoomLeaseOwnerId,
        ttl_secs: u64,
    ) -> ProviderResult<RoomLease> {
        validate_lease_ttl_secs(ttl_secs)?;
        let now_nanos = self.now_nanos();
        let scope_dir = self.scope_dir(document_id, scope_id);
        let had_entry = self.existing_scope_state(document_id, scope_id)?.is_some();
        let scope_lock = self.scope_state(document_id, scope_id)?;
        let mut state = scope_lock.lock().map_err(|_| ProviderError::LockPoisoned)?;
        if let Err(error) = Self::ensure_hydrated(&mut state, document_id, scope_id, &scope_dir) {
            drop(state);
            if !had_entry {
                self.remove_scope_entry_if_absent_on_disk(
                    document_id,
                    scope_id,
                    &scope_dir,
                    scope_lock,
                );
            }
            return Err(error);
        }
        if state.purged {
            return Err(ProviderError::ScopePurged {
                document_id,
                scope_id,
            });
        }
        let next_generation = match state.lease {
            None => 1,
            Some(existing) => {
                if existing.is_active_at(now_nanos) && existing.owner_id != owner_id {
                    return Err(ProviderError::LeaseHeld {
                        document_id,
                        scope_id,
                        retry_after_ms: remaining_lease_retry_after_ms(
                            existing.leased_until_nanos,
                            now_nanos,
                        ),
                    });
                }
                existing.fencing_generation.checked_add(1).ok_or_else(|| {
                    ProviderError::CorruptStore("room lease fencing_generation overflowed".into())
                })?
            }
        };
        let stored = StoredRoomLease {
            owner_id,
            fencing_generation: next_generation,
            leased_until_nanos: lease_deadline_nanos(now_nanos, ttl_secs),
        };
        write_filesystem_lease(&scope_dir, document_id, scope_id, &stored)?;
        state.lease = Some(stored);
        Ok(RoomLease {
            owner_id,
            fencing_generation: next_generation,
            ttl_secs,
        })
    }

    fn renew_room_leases(
        &self,
        owner_id: RoomLeaseOwnerId,
        leases: &[(DocumentId, ScopeId, u64)],
        ttl_secs: u64,
    ) -> ProviderResult<Vec<(DocumentId, ScopeId)>> {
        if leases.is_empty() {
            return Ok(Vec::new());
        }
        validate_lease_ttl_secs(ttl_secs)?;
        let now_nanos = self.now_nanos();
        let new_deadline = lease_deadline_nanos(now_nanos, ttl_secs);
        let mut renewed = Vec::new();
        for &(document_id, scope_id, generation) in leases {
            let Some((scope_dir, scope_lock)) =
                self.scope_state_if_exists(document_id, scope_id)?
            else {
                continue;
            };
            let mut state = scope_lock.lock().map_err(|_| ProviderError::LockPoisoned)?;
            Self::ensure_hydrated(&mut state, document_id, scope_id, &scope_dir)?;
            if state.purged {
                continue;
            }
            if let Some(mut existing) = state.lease {
                if existing.owner_id == owner_id
                    && existing.fencing_generation == generation
                    && existing.is_active_at(now_nanos)
                {
                    existing.leased_until_nanos = new_deadline;
                    write_filesystem_lease(&scope_dir, document_id, scope_id, &existing)?;
                    state.lease = Some(existing);
                    renewed.push((document_id, scope_id));
                }
            }
        }
        Ok(renewed)
    }

    fn release_room_lease(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        owner_id: RoomLeaseOwnerId,
        generation: u64,
    ) -> ProviderResult<bool> {
        let now_nanos = self.now_nanos();
        let Some((scope_dir, scope_lock)) = self.scope_state_if_exists(document_id, scope_id)?
        else {
            return Ok(false);
        };
        let mut state = scope_lock.lock().map_err(|_| ProviderError::LockPoisoned)?;
        Self::ensure_hydrated(&mut state, document_id, scope_id, &scope_dir)?;
        if let Some(mut existing) = state.lease {
            if existing.owner_id == owner_id
                && existing.fencing_generation == generation
                && existing.is_active_at(now_nanos)
            {
                existing.leased_until_nanos = i128::MIN;
                write_filesystem_lease(&scope_dir, document_id, scope_id, &existing)?;
                state.lease = Some(existing);
                return Ok(true);
            }
        }
        Ok(false)
    }

    fn has_active_room_lease(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
    ) -> ProviderResult<bool> {
        let now_nanos = self.now_nanos();
        let Some((scope_dir, scope_lock)) = self.scope_state_if_exists(document_id, scope_id)?
        else {
            return Ok(false);
        };
        let state = scope_lock.lock().map_err(|_| ProviderError::LockPoisoned)?;
        let purged = if state.hydrated {
            state.purged
        } else {
            read_filesystem_purged(document_id, scope_id, &scope_dir)?
        };
        if purged {
            return Ok(false);
        }
        let lease = if state.hydrated {
            state.lease
        } else {
            read_filesystem_lease(document_id, scope_id, &scope_dir)?
        };
        Ok(lease.is_some_and(|l| l.is_active_at(now_nanos)))
    }

    fn verify_room_lease(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        lease: &RoomLease,
    ) -> ProviderResult<()> {
        let now_nanos = self.now_nanos();
        let Some((scope_dir, scope_lock)) = self.scope_state_if_exists(document_id, scope_id)?
        else {
            return Err(ProviderError::LeaseLost {
                document_id,
                scope_id,
                expected_generation: lease.fencing_generation,
            });
        };
        let state = scope_lock.lock().map_err(|_| ProviderError::LockPoisoned)?;
        let purged = if state.hydrated {
            state.purged
        } else {
            read_filesystem_purged(document_id, scope_id, &scope_dir)?
        };
        if purged {
            return Err(ProviderError::ScopePurged {
                document_id,
                scope_id,
            });
        }
        let stored_lease = if state.hydrated {
            state.lease
        } else {
            read_filesystem_lease(document_id, scope_id, &scope_dir)?
        };
        check_lease_or_err(
            document_id,
            scope_id,
            stored_lease.as_ref(),
            Some(lease),
            now_nanos,
        )
    }

    fn is_scope_purged(&self, document_id: DocumentId, scope_id: ScopeId) -> ProviderResult<bool> {
        let Some((scope_dir, scope_lock)) = self.scope_state_if_exists(document_id, scope_id)?
        else {
            return Ok(false);
        };
        let state = scope_lock.lock().map_err(|_| ProviderError::LockPoisoned)?;
        if state.hydrated {
            Ok(state.purged)
        } else {
            read_filesystem_purged(document_id, scope_id, &scope_dir)
        }
    }

    fn purge_scope(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        mode: PurgeMode,
    ) -> ProviderResult<PurgeScopeOutcome> {
        let scope_dir = self.scope_dir(document_id, scope_id);
        let scope_lock = match mode {
            PurgeMode::Tombstone => self.scope_state(document_id, scope_id)?,
            PurgeMode::HardDelete => {
                let Some((_, lock)) = self.scope_state_if_exists(document_id, scope_id)? else {
                    return Ok(PurgeScopeOutcome {
                        deleted_changes: 0,
                        deleted_snapshots: 0,
                        tombstoned: false,
                        already_purged: false,
                    });
                };
                lock
            }
        };
        let mut state = scope_lock.lock().map_err(|_| ProviderError::LockPoisoned)?;
        let was_purged = if state.hydrated {
            state.purged
        } else {
            purged_meta_path(&scope_dir).exists()
        };
        let deleted_changes = if state.hydrated {
            state.by_id.len() as u64
        } else {
            count_bin_files(&changes_dir(&scope_dir))?
        };
        let deleted_snapshots = count_bin_files(&snapshots_dir(&scope_dir))?;

        remove_dir_if_exists(&changes_dir(&scope_dir))?;
        remove_dir_if_exists(&checkpoints_dir(&scope_dir))?;
        remove_dir_if_exists(&snapshots_dir(&scope_dir))?;
        remove_dir_if_exists(&snapshot_gen_meta_dir(&scope_dir))?;
        remove_file_if_exists(&scope_log_path(&scope_dir))?;
        remove_file_if_exists(&predecessor_meta_path(&scope_dir))?;
        remove_file_if_exists(&seal_meta_path(&scope_dir))?;
        remove_file_if_exists(&seal_id_map_path(&scope_dir))?;
        remove_file_if_exists(&seal_reason_path(&scope_dir))?;
        remove_file_if_exists(&compaction_meta_path(&scope_dir))?;
        remove_file_if_exists(&lease_meta_path(&scope_dir))?;
        remove_file_if_exists(&scope_dir.join(SCOPE_CLIENT_OPS_FILE_NAME))?;

        state.by_id.clear();
        state.actor_clock.clear();
        state.by_cursor.clear();
        state.accepted_at_secs.clear();
        state.next_cursor = 0;
        state.predecessor = None;
        state.seal = None;
        state.lease = None;
        state.compaction = ScopeCompactionState::default();
        state.client_ops.clear();

        match mode {
            PurgeMode::Tombstone => {
                write_filesystem_purged(&scope_dir, document_id, scope_id)?;
                state.purged = true;
                state.hydrated = true;
                let already_purged = was_purged && deleted_changes == 0 && deleted_snapshots == 0;
                if !already_purged {
                    let _ = self.ensure_provider_log_id_persisted()?;
                    let mut feed = self
                        .global_feed
                        .lock()
                        .map_err(|_| ProviderError::LockPoisoned)?;
                    let entry = feed.push_purge(document_id, scope_id, PurgeMode::Tombstone);
                    append_fs_global_feed_entries(self.root.as_path(), &[entry])?;
                }
                Ok(PurgeScopeOutcome {
                    deleted_changes,
                    deleted_snapshots,
                    tombstoned: true,
                    already_purged,
                })
            }
            PurgeMode::HardDelete => {
                remove_file_if_exists(&purged_meta_path(&scope_dir))?;
                remove_dir_if_exists(&scope_dir)?;
                if let Some(doc_dir) = scope_dir.parent() {
                    if doc_dir.exists() {
                        let _ = sync_dir(doc_dir);
                        if fs::read_dir(doc_dir)
                            .ok()
                            .is_some_and(|mut it| it.next().is_none())
                        {
                            let _ = fs::remove_dir(doc_dir);
                            let _ = sync_dir(self.root.as_path());
                        }
                    }
                }
                state.purged = false;
                state.hydrated = false;
                {
                    let _ = self.ensure_provider_log_id_persisted()?;
                    let mut feed = self
                        .global_feed
                        .lock()
                        .map_err(|_| ProviderError::LockPoisoned)?;
                    let entry = feed.push_purge(document_id, scope_id, PurgeMode::HardDelete);
                    append_fs_global_feed_entries(self.root.as_path(), &[entry])?;
                }
                drop(state);
                self.remove_scope_entry_if_absent_on_disk(
                    document_id,
                    scope_id,
                    &scope_dir,
                    scope_lock,
                );
                Ok(PurgeScopeOutcome {
                    deleted_changes,
                    deleted_snapshots,
                    tombstoned: false,
                    already_purged: was_purged && deleted_changes == 0 && deleted_snapshots == 0,
                })
            }
        }
    }

    fn compaction_state(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
    ) -> ProviderResult<ScopeCompactionState> {
        let Some((scope_dir, scope_lock)) = self.scope_state_if_exists(document_id, scope_id)?
        else {
            return Ok(ScopeCompactionState::default());
        };
        let state = scope_lock.lock().map_err(|_| ProviderError::LockPoisoned)?;
        if state.hydrated {
            Ok(state.compaction.clone())
        } else {
            read_filesystem_compaction(document_id, scope_id, &scope_dir)
        }
    }

    fn prune_changes_with_verifier(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        policy: PruneChangesPolicy,
        chunk_size: usize,
        verify_snapshot: &(dyn Fn(&SnapshotRecord) -> ProviderResult<()> + Sync),
    ) -> ProviderResult<PruneChangesReport> {
        let Some((scope_dir, scope_lock)) = self.scope_state_if_exists(document_id, scope_id)?
        else {
            return Ok(PruneChangesReport::default());
        };
        let mut state = scope_lock.lock().map_err(|_| ProviderError::LockPoisoned)?;
        Self::ensure_hydrated(&mut state, document_id, scope_id, &scope_dir)?;
        if state.purged {
            return Err(ProviderError::ScopePurged {
                document_id,
                scope_id,
            });
        }
        let current_high_water = state.effective_high_water();
        let PruneChangesPolicy::SnapshotAge {
            min_age_secs,
            retain_tail,
        } = policy
        else {
            return Ok(PruneChangesReport {
                pruned_rows: 0,
                pruned_through_cursor: state.compaction.pruned_through_cursor,
                high_water_cursor: current_high_water,
                remaining_rows: state.by_id.len() as u64,
            });
        };
        let Some(snapshot) = read_filesystem_snapshot(&scope_dir)? else {
            return Ok(PruneChangesReport {
                pruned_rows: 0,
                pruned_through_cursor: state.compaction.pruned_through_cursor,
                high_water_cursor: current_high_water,
                remaining_rows: state.by_id.len() as u64,
            });
        };
        validate_snapshot_record(&snapshot)?;
        verify_snapshot(&snapshot)?;
        let snapshot_cursor = snapshot.ingest_cursor;
        if snapshot_cursor == 0 {
            return Ok(PruneChangesReport {
                pruned_rows: 0,
                pruned_through_cursor: state.compaction.pruned_through_cursor,
                high_water_cursor: current_high_water,
                remaining_rows: state.by_id.len() as u64,
            });
        }
        if snapshot_cursor > current_high_water {
            return Err(ProviderError::CorruptStore(format!(
                "covering snapshot ingest_cursor {snapshot_cursor} exceeds provider high_water_cursor {current_high_water}"
            )));
        }

        let now_secs = self.now_secs();
        let age_cutoff_secs = now_secs.saturating_sub(min_age_secs);
        let max_candidate = snapshot_cursor.min(current_high_water.saturating_sub(retain_tail));
        let first_unexpired = if min_age_secs == 0 {
            None
        } else {
            let mut found = None;
            let candidate_pairs: Vec<(u64, ChangeId)> = state
                .by_cursor
                .range(..=max_candidate)
                .map(|(&c, &id)| (c, id))
                .collect();
            for (cursor, change_id) in candidate_pairs {
                let accepted_at = match state.accepted_at_secs.get(&cursor).copied() {
                    Some(ts) => ts,
                    None => {
                        let ts = file_mtime_unix_secs(&change_file_path(&scope_dir, change_id))
                            .unwrap_or(now_secs);
                        state.accepted_at_secs.insert(cursor, ts);
                        ts
                    }
                };
                if accepted_at > age_cutoff_secs {
                    found = Some(cursor);
                    break;
                }
            }
            found
        };
        let cutoff_cursor = compute_prune_cutoff_cursor(
            snapshot_cursor,
            current_high_water,
            retain_tail,
            min_age_secs,
            now_secs,
            first_unexpired,
        );
        let eligible_cursors: Vec<u64> = state
            .by_cursor
            .range(..=cutoff_cursor)
            .map(|(&cursor, _)| cursor)
            .collect();
        if cutoff_cursor <= state.compaction.pruned_through_cursor && eligible_cursors.is_empty() {
            return Ok(PruneChangesReport {
                pruned_rows: 0,
                pruned_through_cursor: state.compaction.pruned_through_cursor,
                high_water_cursor: current_high_water,
                remaining_rows: state.by_id.len() as u64,
            });
        }

        let chunk = effective_prune_chunk_size(chunk_size);
        let mut pruned_rows = 0u64;
        let mut pending_compaction = state.compaction.clone();
        for batch in eligible_cursors.chunks(chunk) {
            let mut batch_change_ids = Vec::with_capacity(batch.len());
            let mut max_batch_cursor = pending_compaction.pruned_through_cursor;
            for &cursor in batch {
                if let Some(&change_id) = state.by_cursor.get(&cursor) {
                    if let Some(&meta) = state.by_id.get(&change_id) {
                        let entry = pending_compaction
                            .pruned_actor_max
                            .entry(meta.actor_id)
                            .or_insert(0);
                        *entry = (*entry).max(meta.actor_sequence);
                    }
                    batch_change_ids.push((cursor, change_id));
                    max_batch_cursor = max_batch_cursor.max(cursor);
                }
            }
            pending_compaction.pruned_through_cursor = max_batch_cursor;
            pending_compaction.high_water_cursor =
                pending_compaction.high_water_cursor.max(current_high_water);
            pending_compaction.pruned_at_unix_secs = now_secs;

            // 1. Persist compaction watermark atomically BEFORE touching accepted.log or .bin files.
            write_filesystem_compaction(&scope_dir, document_id, scope_id, &pending_compaction)?;

            // 2. Rewrite accepted.log atomically keeping only entries > max_batch_cursor.
            let surviving_lines: Vec<(u64, ChangeId, ActorId, u64)> = state
                .by_cursor
                .range((max_batch_cursor.saturating_add(1))..)
                .filter_map(|(&cursor, &change_id)| {
                    state
                        .by_id
                        .get(&change_id)
                        .map(|meta| (cursor, change_id, meta.actor_id, meta.actor_sequence))
                })
                .collect();
            if let Err(error) = rewrite_filesystem_scope_log(&scope_dir, &surviving_lines) {
                state.hydrated = false;
                return Err(error);
            }

            // 3. Remove pruned change files and sync changes/.
            let mut removed_any_file = false;
            for &(cursor, change_id) in &batch_change_ids {
                match fs::remove_file(change_file_path(&scope_dir, change_id)) {
                    Ok(()) => removed_any_file = true,
                    Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                    Err(error) => {
                        state.hydrated = false;
                        return Err(io_error(error));
                    }
                }
                state.by_cursor.remove(&cursor);
                state.accepted_at_secs.remove(&cursor);
                if let Some(meta) = state.by_id.remove(&change_id) {
                    state
                        .actor_clock
                        .remove(&(meta.actor_id, meta.actor_sequence));
                    pruned_rows += 1;
                }
            }
            if removed_any_file && changes_dir(&scope_dir).exists() {
                if let Err(error) = sync_dir(&changes_dir(&scope_dir)) {
                    state.hydrated = false;
                    return Err(error);
                }
            }
            state.compaction = pending_compaction.clone();
            state.next_cursor = state.effective_high_water();
        }

        if cutoff_cursor > state.compaction.pruned_through_cursor {
            pending_compaction.pruned_through_cursor = cutoff_cursor;
            pending_compaction.high_water_cursor =
                pending_compaction.high_water_cursor.max(current_high_water);
            pending_compaction.pruned_at_unix_secs = now_secs;
            write_filesystem_compaction(&scope_dir, document_id, scope_id, &pending_compaction)?;
            state.compaction = pending_compaction;
            state.next_cursor = state.effective_high_water();
        }

        Ok(PruneChangesReport {
            pruned_rows,
            pruned_through_cursor: state.compaction.pruned_through_cursor,
            high_water_cursor: state.compaction.high_water_cursor,
            remaining_rows: state.by_id.len() as u64,
        })
    }

    fn create_checkpoint_fenced(
        &self,
        mut record: CheckpointRecord,
        lease: Option<&RoomLease>,
    ) -> ProviderResult<CheckpointRecord> {
        validate_checkpoint_input(&record)?;
        let now_nanos = self.now_nanos();
        let Some((scope_dir, scope_lock)) =
            self.scope_state_if_exists(record.document_id, record.scope_id)?
        else {
            check_lease_or_err(record.document_id, record.scope_id, None, lease, now_nanos)?;
            return Err(ProviderError::SnapshotNotFound {
                document_id: record.document_id,
                scope_id: record.scope_id,
                generation: record.snapshot_generation,
            });
        };
        let state = scope_lock.lock().map_err(|_| ProviderError::LockPoisoned)?;
        let is_purged = if state.hydrated {
            state.purged
        } else {
            read_filesystem_purged(record.document_id, record.scope_id, &scope_dir)?
        };
        if is_purged {
            return Err(ProviderError::ScopePurged {
                document_id: record.document_id,
                scope_id: record.scope_id,
            });
        }
        if lease.is_some() {
            let stored_lease = if state.hydrated {
                state.lease
            } else {
                read_filesystem_lease(record.document_id, record.scope_id, &scope_dir)?
            };
            check_lease_or_err(
                record.document_id,
                record.scope_id,
                stored_lease.as_ref(),
                lease,
                now_nanos,
            )?;
        }
        if read_filesystem_snapshot_by_generation(&scope_dir, record.snapshot_generation)?.is_none()
        {
            return Err(ProviderError::SnapshotNotFound {
                document_id: record.document_id,
                scope_id: record.scope_id,
                generation: record.snapshot_generation,
            });
        }
        if checkpoint_meta_path(&scope_dir, record.checkpoint_id).exists() {
            return Err(ProviderError::Database(format!(
                "checkpoint {} already exists",
                record.checkpoint_id
            )));
        }
        if record.created_at_unix_secs == 0 {
            record.created_at_unix_secs = self.now_secs();
        }
        write_filesystem_checkpoint(&scope_dir, &record)?;
        Ok(record)
    }

    fn list_checkpoints(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
    ) -> ProviderResult<Vec<CheckpointRecord>> {
        let Some((scope_dir, scope_lock)) = self.scope_state_if_exists(document_id, scope_id)?
        else {
            return Ok(Vec::new());
        };
        let _guard = scope_lock.lock().map_err(|_| ProviderError::LockPoisoned)?;
        read_filesystem_checkpoints(document_id, scope_id, &scope_dir)
    }

    fn read_checkpoint(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        checkpoint_id: CheckpointId,
    ) -> ProviderResult<Option<CheckpointRecord>> {
        let Some((scope_dir, scope_lock)) = self.scope_state_if_exists(document_id, scope_id)?
        else {
            return Ok(None);
        };
        let _guard = scope_lock.lock().map_err(|_| ProviderError::LockPoisoned)?;
        read_filesystem_checkpoint(document_id, scope_id, &scope_dir, checkpoint_id)
    }

    fn delete_checkpoint_fenced(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        checkpoint_id: CheckpointId,
        lease: Option<&RoomLease>,
    ) -> ProviderResult<bool> {
        let now_nanos = self.now_nanos();
        let Some((scope_dir, scope_lock)) = self.scope_state_if_exists(document_id, scope_id)?
        else {
            check_lease_or_err(document_id, scope_id, None, lease, now_nanos)?;
            return Ok(false);
        };
        let state = scope_lock.lock().map_err(|_| ProviderError::LockPoisoned)?;
        let is_purged = if state.hydrated {
            state.purged
        } else {
            read_filesystem_purged(document_id, scope_id, &scope_dir)?
        };
        if is_purged {
            return Err(ProviderError::ScopePurged {
                document_id,
                scope_id,
            });
        }
        if lease.is_some() {
            let stored_lease = if state.hydrated {
                state.lease
            } else {
                read_filesystem_lease(document_id, scope_id, &scope_dir)?
            };
            check_lease_or_err(
                document_id,
                scope_id,
                stored_lease.as_ref(),
                lease,
                now_nanos,
            )?;
        }
        let path = checkpoint_meta_path(&scope_dir, checkpoint_id);
        if !path.exists() {
            return Ok(false);
        }
        remove_file_if_exists(&path)?;
        let ckpt_dir = checkpoints_dir(&scope_dir);
        if ckpt_dir.exists() {
            sync_dir(&ckpt_dir)?;
        }
        Ok(true)
    }

    fn provider_log_id(&self) -> ProviderResult<LogId> {
        self.ensure_provider_log_id_persisted()
    }

    fn scope_log_id(&self, document_id: DocumentId, scope_id: ScopeId) -> ProviderResult<LogId> {
        let provider_log_id = self.ensure_provider_log_id_persisted()?;
        let last_purge = self
            .global_feed
            .lock()
            .map_err(|_| ProviderError::LockPoisoned)?
            .last_purge_cursor_for(document_id, scope_id);
        Ok(derive_scope_log_id(
            provider_log_id,
            document_id,
            scope_id,
            last_purge,
        ))
    }

    fn latest_global_feed_cursor(&self) -> ProviderResult<u64> {
        Ok(self
            .global_feed
            .lock()
            .map_err(|_| ProviderError::LockPoisoned)?
            .next_cursor)
    }

    fn load_global_feed_after_cursor(
        &self,
        cursor: Option<u64>,
        document_filter: Option<&BTreeSet<DocumentId>>,
        limit: usize,
    ) -> ProviderResult<GlobalFeedPage> {
        let requested_cursor = cursor.unwrap_or(0);
        let (raw_entries, next_cursor) = {
            let feed = self
                .global_feed
                .lock()
                .map_err(|_| ProviderError::LockPoisoned)?;
            feed.slice_after(cursor, document_filter, limit)
        };
        let mut events = Vec::with_capacity(raw_entries.len());
        for entry in raw_entries {
            let kind = match entry.kind {
                StoredGlobalFeedKind::Change {
                    ingest_cursor,
                    change_id,
                } => {
                    let scope_dir = self.scope_dir(entry.document_id, entry.scope_id);
                    let path = change_file_path(&scope_dir, change_id);
                    let bytes = match fs::read(&path) {
                        Ok(raw) => Arc::from(raw),
                        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                            return Err(ProviderError::CursorPruned {
                                requested_cursor,
                                pruned_through_cursor: entry.global_cursor,
                            });
                        }
                        Err(err) => return Err(io_error(err)),
                    };
                    GlobalFeedEventKind::Change {
                        ingest_cursor,
                        change_id,
                        canonical_bytes: bytes,
                    }
                }
                StoredGlobalFeedKind::ScopeSealed {
                    sealed_ingest_cursor,
                    successor_document_id,
                    successor_scope_id,
                    sealed_state_hash,
                    is_checkpoint_restore,
                } => GlobalFeedEventKind::ScopeSealed {
                    sealed_ingest_cursor,
                    successor_document_id,
                    successor_scope_id,
                    sealed_state_hash,
                    is_checkpoint_restore,
                },
                StoredGlobalFeedKind::ScopePurged { mode } => {
                    GlobalFeedEventKind::ScopePurged { mode }
                }
            };
            events.push(GlobalFeedEvent {
                global_cursor: entry.global_cursor,
                document_id: entry.document_id,
                scope_id: entry.scope_id,
                kind,
            });
        }
        Ok(GlobalFeedPage {
            events,
            next_cursor: Some(next_cursor),
            provider_log_id: self.ensure_provider_log_id_persisted()?,
        })
    }

    fn lookup_client_operation(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        client_operation_id: &str,
    ) -> ProviderResult<Option<ClientOperationRecord>> {
        validate_client_operation_id(client_operation_id)?;
        let Some((scope_dir, scope_lock)) = self.scope_state_if_exists(document_id, scope_id)?
        else {
            return Ok(None);
        };
        let mut state = scope_lock.lock().map_err(|_| ProviderError::LockPoisoned)?;
        Self::ensure_hydrated(&mut state, document_id, scope_id, &scope_dir)?;
        Ok(state.client_ops.get(client_operation_id).cloned())
    }

    fn append_validated_batch_fenced_with_op_id(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        changes: &[Arc<ChangeRecord>],
        lease: Option<&RoomLease>,
        client_operation_id: Option<&str>,
    ) -> ProviderResult<ClientOperationAppendResult> {
        let decoded = unique_stored_batch(document_id, scope_id, changes)?;
        self.append_decoded_with_op_id(document_id, scope_id, decoded, lease, client_operation_id)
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

CREATE TABLE IF NOT EXISTS arca_checkpoints (
    document_id BYTEA NOT NULL CHECK (octet_length(document_id) = 16),
    scope_id BYTEA NOT NULL CHECK (octet_length(scope_id) = 16),
    checkpoint_id BYTEA NOT NULL CHECK (octet_length(checkpoint_id) = 16),
    snapshot_generation BYTEA NOT NULL CHECK (octet_length(snapshot_generation) = 8),
    state_hash BYTEA NOT NULL CHECK (octet_length(state_hash) = 32),
    ingest_cursor BIGINT NOT NULL CHECK (ingest_cursor >= 0),
    label TEXT NOT NULL,
    created_by TEXT,
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (document_id, scope_id, checkpoint_id),
    FOREIGN KEY (document_id, scope_id, snapshot_generation)
        REFERENCES arca_snapshots (document_id, scope_id, generation)
        ON DELETE RESTRICT
);

CREATE INDEX IF NOT EXISTS arca_checkpoints_snapshot_idx
    ON arca_checkpoints (document_id, scope_id, snapshot_generation);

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
    successor_id_map BYTEA,
    restored_checkpoint_id BYTEA CHECK (restored_checkpoint_id IS NULL OR octet_length(restored_checkpoint_id) = 16),
    restored_state_hash BYTEA CHECK (restored_state_hash IS NULL OR octet_length(restored_state_hash) = 32),
    sealed_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (document_id, scope_id),
    CHECK (document_id <> successor_document_id OR scope_id <> successor_scope_id),
    CHECK ((restored_checkpoint_id IS NULL) = (restored_state_hash IS NULL))
);

ALTER TABLE arca_sealed_scopes
    ADD COLUMN IF NOT EXISTS successor_id_map BYTEA;
ALTER TABLE arca_sealed_scopes
    ADD COLUMN IF NOT EXISTS restored_checkpoint_id BYTEA;
ALTER TABLE arca_sealed_scopes
    ADD COLUMN IF NOT EXISTS restored_state_hash BYTEA;

CREATE TABLE IF NOT EXISTS arca_purged_scopes (
    document_id BYTEA NOT NULL CHECK (octet_length(document_id) = 16),
    scope_id BYTEA NOT NULL CHECK (octet_length(scope_id) = 16),
    purged_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (document_id, scope_id)
);

CREATE TABLE IF NOT EXISTS arca_scope_compaction (
    document_id BYTEA NOT NULL CHECK (octet_length(document_id) = 16),
    scope_id BYTEA NOT NULL CHECK (octet_length(scope_id) = 16),
    pruned_through_cursor BIGINT NOT NULL DEFAULT 0 CHECK (pruned_through_cursor >= 0),
    high_water_cursor BIGINT NOT NULL DEFAULT 0 CHECK (high_water_cursor >= 0),
    pruned_actor_max BYTEA NOT NULL,
    pruned_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (document_id, scope_id)
);

CREATE TABLE IF NOT EXISTS arca_room_leases (
    document_id BYTEA NOT NULL CHECK (octet_length(document_id) = 16),
    scope_id BYTEA NOT NULL CHECK (octet_length(scope_id) = 16),
    owner_id BYTEA NOT NULL CHECK (octet_length(owner_id) = 16),
    fencing_generation BIGINT NOT NULL CHECK (fencing_generation >= 1),
    leased_until TIMESTAMPTZ NOT NULL,
    updated_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (document_id, scope_id)
);

CREATE TABLE IF NOT EXISTS arca_provider_meta (
    singleton SMALLINT PRIMARY KEY CHECK (singleton = 1),
    provider_log_id BYTEA NOT NULL CHECK (octet_length(provider_log_id) = 16),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE TABLE IF NOT EXISTS arca_feed_events (
    global_cursor BIGSERIAL PRIMARY KEY,
    event_kind SMALLINT NOT NULL CHECK (event_kind IN (0, 1, 2)),
    document_id BYTEA NOT NULL CHECK (octet_length(document_id) = 16),
    scope_id BYTEA NOT NULL CHECK (octet_length(scope_id) = 16),
    ingest_cursor BIGINT NOT NULL DEFAULT 0 CHECK (ingest_cursor >= 0),
    change_id BYTEA CHECK (change_id IS NULL OR octet_length(change_id) = 32),
    successor_document_id BYTEA CHECK (successor_document_id IS NULL OR octet_length(successor_document_id) = 16),
    successor_scope_id BYTEA CHECK (successor_scope_id IS NULL OR octet_length(successor_scope_id) = 16),
    sealed_state_hash BYTEA CHECK (sealed_state_hash IS NULL OR octet_length(sealed_state_hash) = 32),
    is_checkpoint_restore BOOLEAN NOT NULL DEFAULT FALSE,
    purge_mode SMALLINT CHECK (purge_mode IS NULL OR purge_mode IN (0, 1)),
    recorded_at TIMESTAMPTZ NOT NULL DEFAULT now()
);

CREATE INDEX IF NOT EXISTS arca_feed_events_doc_cursor_idx
    ON arca_feed_events (document_id, global_cursor);

CREATE INDEX IF NOT EXISTS arca_feed_events_scope_kind_idx
    ON arca_feed_events (document_id, scope_id, event_kind, global_cursor);

CREATE TABLE IF NOT EXISTS arca_client_operations (
    document_id BYTEA NOT NULL CHECK (octet_length(document_id) = 16),
    scope_id BYTEA NOT NULL CHECK (octet_length(scope_id) = 16),
    client_operation_id TEXT NOT NULL CHECK (octet_length(client_operation_id) >= 1 AND octet_length(client_operation_id) <= 128),
    accepted_change_ids BYTEA NOT NULL,
    resulting_ingest_cursor BIGINT NOT NULL CHECK (resulting_ingest_cursor >= 0),
    created_at TIMESTAMPTZ NOT NULL DEFAULT now(),
    PRIMARY KEY (document_id, scope_id, client_operation_id)
);
"#;

/// Default bound on concurrently open PostgreSQL connections per provider.
#[cfg(feature = "postgres")]
pub const DEFAULT_POSTGRES_POOL_SIZE: usize = 8;

/// Default TCP/TLS connect timeout in seconds for PostgreSQL connections.
#[cfg(feature = "postgres")]
pub const DEFAULT_POSTGRES_CONNECT_TIMEOUT_SECS: u64 = 10;

/// Default bounded wait timeout in seconds when checking out a pooled PostgreSQL connection.
#[cfg(feature = "postgres")]
pub const DEFAULT_POSTGRES_CHECKOUT_TIMEOUT_SECS: u64 = 10;

/// Configuration for [`PostgresProvider::connect_with_config`] (`ADR-0031` Item 14d).
#[cfg(feature = "postgres")]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PostgresProviderConfig {
    pub database_url: String,
    pub pool_size: usize,
    pub tls_mode: Option<PostgresTlsMode>,
    pub snapshot_retention: SnapshotRetention,
    pub schema: Option<PostgresSchema>,
    pub connect_timeout_secs: u64,
    pub checkout_timeout_secs: u64,
}

#[cfg(feature = "postgres")]
impl PostgresProviderConfig {
    pub fn new(database_url: impl Into<String>) -> Self {
        Self {
            database_url: database_url.into(),
            pool_size: DEFAULT_POSTGRES_POOL_SIZE,
            tls_mode: None,
            snapshot_retention: SnapshotRetention::default(),
            schema: None,
            connect_timeout_secs: DEFAULT_POSTGRES_CONNECT_TIMEOUT_SECS,
            checkout_timeout_secs: DEFAULT_POSTGRES_CHECKOUT_TIMEOUT_SECS,
        }
    }

    #[must_use]
    pub fn with_pool_size(mut self, pool_size: usize) -> Self {
        self.pool_size = pool_size;
        self
    }

    #[must_use]
    pub fn with_tls_mode(mut self, tls_mode: PostgresTlsMode) -> Self {
        self.tls_mode = Some(tls_mode);
        self
    }

    #[must_use]
    pub fn with_snapshot_retention(mut self, retention: SnapshotRetention) -> Self {
        self.snapshot_retention = retention;
        self
    }

    #[must_use]
    pub fn with_schema(mut self, schema: Option<PostgresSchema>) -> Self {
        self.schema = schema;
        self
    }

    #[must_use]
    pub fn with_connect_timeout_secs(mut self, secs: u64) -> Self {
        self.connect_timeout_secs = secs;
        self
    }

    #[must_use]
    pub fn with_checkout_timeout_secs(mut self, secs: u64) -> Self {
        self.checkout_timeout_secs = secs;
        self
    }
}

/// Static pre-rendered PostgreSQL DDL and DML statements qualified once at provider init.
/// Zero `SET search_path` and zero `CREATE SCHEMA` are ever issued.
#[cfg(feature = "postgres")]
#[derive(Debug, Clone)]
struct PostgresSql {
    schema: Option<PostgresSchema>,
    schema_ddl: String,
    lock_scope: &'static str,
    read_write_state_unfenced: String,
    read_write_state_fenced: String,
    read_snapshot_cas_state_unfenced: String,
    read_snapshot_cas_state_fenced: String,
    insert_changes_prefix: String,
    change_by_id: String,
    change_by_actor_clock: String,
    load_actor_range: String,
    load_by_ids: String,
    load_after_cursor: String,
    latest_ingest_cursor: String,
    read_latest_snapshot: String,
    read_snapshot_by_generation: String,
    snapshot_exists_by_generation: String,
    latest_generation: String,
    insert_snapshot: String,
    upsert_latest_snapshot: String,
    prune_old_snapshots: String,
    insert_checkpoint: String,
    list_checkpoints: String,
    read_checkpoint: String,
    delete_checkpoint: String,
    read_predecessor: String,
    read_seal: String,
    read_successor_id_map: String,
    insert_predecessor: String,
    insert_seal: String,
    list_scopes: String,
    acquire_room_lease: String,
    renew_room_leases: String,
    release_room_lease: String,
    has_active_room_lease: String,
    verify_room_lease: String,
    is_scope_purged: String,
    delete_changes_for_scope: String,
    delete_checkpoints_for_scope: String,
    delete_latest_snapshot_for_scope: String,
    delete_snapshots_for_scope: String,
    delete_predecessor_for_scope: String,
    delete_seal_for_scope: String,
    delete_compaction_for_scope: String,
    delete_lease_for_scope: String,
    upsert_purged_scope: String,
    delete_purged_scope: String,
    read_compaction_state: String,
    first_unexpired_cursor: String,
    delete_changes_chunk: String,
    upsert_compaction_state: String,
    count_remaining_changes: String,
    read_room_lease_retry_after_ms: String,
    read_provider_log_id: String,
    init_provider_log_id: String,
    read_scope_last_purge_cursor: String,
    latest_global_feed_cursor: String,
    load_global_feed_after_cursor: String,
    load_global_feed_filtered_after_cursor: String,
    insert_feed_change_prefix: String,
    insert_feed_seal: String,
    insert_feed_purge: String,
    delete_feed_changes_for_scope: String,
    delete_client_ops_for_scope: String,
    lookup_client_operation: String,
    insert_client_operation: String,
}

#[cfg(feature = "postgres")]
impl PostgresSql {
    fn new(schema: Option<PostgresSchema>) -> Self {
        let q = |table: &str| match &schema {
            Some(schema) => format!("\"{}\".\"{table}\"", schema.as_str()),
            None => table.to_owned(),
        };
        let t_changes = q("arca_changes");
        let t_snapshots = q("arca_snapshots");
        let t_latest_snapshots = q("arca_latest_snapshots");
        let t_checkpoints = q("arca_checkpoints");
        let t_scope_predecessors = q("arca_scope_predecessors");
        let t_sealed_scopes = q("arca_sealed_scopes");
        let t_purged_scopes = q("arca_purged_scopes");
        let t_scope_compaction = q("arca_scope_compaction");
        let t_room_leases = q("arca_room_leases");
        let t_provider_meta = q("arca_provider_meta");
        let t_feed_events = q("arca_feed_events");
        let t_client_operations = q("arca_client_operations");

        let schema_ddl = schema_sql_for(schema.as_ref());

        let read_write_state_unfenced = format!(
            "SELECT \
                GREATEST( \
                    COALESCE((SELECT MAX(ingest_cursor) FROM {t_changes} WHERE document_id = $1 AND scope_id = $2), 0), \
                    COALESCE(c.high_water_cursor, 0) \
                ), \
                s.sealed_state_hash, \
                s.sealed_heads, \
                s.sealed_ingest_cursor, \
                s.successor_document_id, \
                s.successor_scope_id, \
                s.successor_id_map, \
                s.restored_checkpoint_id, \
                s.restored_state_hash, \
                (p.document_id IS NOT NULL) AS is_purged, \
                c.pruned_actor_max, \
                TRUE AS lease_valid \
             FROM (SELECT 1) AS _scope_probe \
             LEFT JOIN {t_sealed_scopes} s \
               ON s.document_id = $1 AND s.scope_id = $2 \
             LEFT JOIN {t_purged_scopes} p \
               ON p.document_id = $1 AND p.scope_id = $2 \
             LEFT JOIN {t_scope_compaction} c \
               ON c.document_id = $1 AND c.scope_id = $2"
        );

        let read_write_state_fenced = format!(
            "SELECT \
                GREATEST( \
                    COALESCE((SELECT MAX(ingest_cursor) FROM {t_changes} WHERE document_id = $1 AND scope_id = $2), 0), \
                    COALESCE(c.high_water_cursor, 0) \
                ), \
                s.sealed_state_hash, \
                s.sealed_heads, \
                s.sealed_ingest_cursor, \
                s.successor_document_id, \
                s.successor_scope_id, \
                s.successor_id_map, \
                s.restored_checkpoint_id, \
                s.restored_state_hash, \
                (p.document_id IS NOT NULL) AS is_purged, \
                c.pruned_actor_max, \
                (l.document_id IS NOT NULL) AS lease_valid \
             FROM (SELECT 1) AS _scope_probe \
             LEFT JOIN {t_sealed_scopes} s \
               ON s.document_id = $1 AND s.scope_id = $2 \
             LEFT JOIN {t_purged_scopes} p \
               ON p.document_id = $1 AND p.scope_id = $2 \
             LEFT JOIN {t_scope_compaction} c \
               ON c.document_id = $1 AND c.scope_id = $2 \
             LEFT JOIN {t_room_leases} l \
               ON l.document_id = $1 AND l.scope_id = $2 \
              AND l.owner_id = $3 \
              AND l.fencing_generation = $4 \
              AND l.leased_until > pg_catalog.now()"
        );

        let read_snapshot_cas_state_unfenced = format!(
            "SELECT \
                ls.generation, \
                s.sealed_state_hash, \
                s.sealed_heads, \
                s.sealed_ingest_cursor, \
                s.successor_document_id, \
                s.successor_scope_id, \
                s.successor_id_map, \
                s.restored_checkpoint_id, \
                s.restored_state_hash, \
                (p.document_id IS NOT NULL) AS is_purged, \
                TRUE AS lease_valid \
             FROM (SELECT 1) AS _scope_probe \
             LEFT JOIN {t_latest_snapshots} ls \
               ON ls.document_id = $1 AND ls.scope_id = $2 \
             LEFT JOIN {t_sealed_scopes} s \
               ON s.document_id = $1 AND s.scope_id = $2 \
             LEFT JOIN {t_purged_scopes} p \
               ON p.document_id = $1 AND p.scope_id = $2"
        );

        let read_snapshot_cas_state_fenced = format!(
            "SELECT \
                ls.generation, \
                s.sealed_state_hash, \
                s.sealed_heads, \
                s.sealed_ingest_cursor, \
                s.successor_document_id, \
                s.successor_scope_id, \
                s.successor_id_map, \
                s.restored_checkpoint_id, \
                s.restored_state_hash, \
                (p.document_id IS NOT NULL) AS is_purged, \
                (l.document_id IS NOT NULL) AS lease_valid \
             FROM (SELECT 1) AS _scope_probe \
             LEFT JOIN {t_latest_snapshots} ls \
               ON ls.document_id = $1 AND ls.scope_id = $2 \
             LEFT JOIN {t_sealed_scopes} s \
               ON s.document_id = $1 AND s.scope_id = $2 \
             LEFT JOIN {t_purged_scopes} p \
               ON p.document_id = $1 AND p.scope_id = $2 \
             LEFT JOIN {t_room_leases} l \
               ON l.document_id = $1 AND l.scope_id = $2 \
              AND l.owner_id = $3 \
              AND l.fencing_generation = $4 \
              AND l.leased_until > pg_catalog.now()"
        );

        let insert_changes_prefix = format!(
            "WITH ins AS (INSERT INTO {t_changes} \
             (document_id, scope_id, change_id, actor_id, actor_sequence, canonical_bytes) \
             VALUES "
        );

        let change_by_id = format!(
            "SELECT document_id, scope_id, change_id, actor_id, actor_sequence, \
             canonical_bytes, ingest_cursor \
             FROM {t_changes} \
             WHERE document_id = $1 AND scope_id = $2 AND change_id = $3"
        );

        let change_by_actor_clock = format!(
            "SELECT change_id FROM {t_changes} \
             WHERE document_id = $1 AND scope_id = $2 AND actor_id = $3 AND actor_sequence = $4"
        );

        let load_actor_range = format!(
            "SELECT document_id, scope_id, change_id, actor_id, actor_sequence, \
             canonical_bytes, ingest_cursor \
             FROM {t_changes} \
             WHERE document_id = $1 AND scope_id = $2 AND actor_id = $3 \
               AND actor_sequence >= $4 AND actor_sequence <= $5 \
             ORDER BY actor_sequence ASC"
        );

        let load_by_ids = format!(
            "SELECT document_id, scope_id, change_id, actor_id, actor_sequence, \
             canonical_bytes, ingest_cursor \
             FROM {t_changes} \
             WHERE document_id = $1 AND scope_id = $2 AND change_id = ANY($3)"
        );

        let load_after_cursor = format!(
            "WITH comp AS ( \
                SELECT COALESCE( \
                    (SELECT pruned_through_cursor FROM {t_scope_compaction} \
                     WHERE document_id = $1 AND scope_id = $2), \
                    0::bigint \
                ) AS pruned_through_cursor \
             ) \
             SELECT \
                comp.pruned_through_cursor, \
                c.document_id, \
                c.scope_id, \
                c.change_id, \
                c.actor_id, \
                c.actor_sequence, \
                c.canonical_bytes, \
                c.ingest_cursor \
             FROM comp \
             LEFT JOIN LATERAL ( \
                SELECT document_id, scope_id, change_id, actor_id, actor_sequence, \
                       canonical_bytes, ingest_cursor \
                FROM {t_changes} \
                WHERE document_id = $1 AND scope_id = $2 AND ingest_cursor > $3 \
                ORDER BY ingest_cursor ASC \
                LIMIT $4 \
             ) c ON comp.pruned_through_cursor <= $3 \
             ORDER BY c.ingest_cursor ASC"
        );

        let latest_ingest_cursor = format!(
            "SELECT GREATEST( \
                COALESCE((SELECT MAX(ingest_cursor) FROM {t_changes} WHERE document_id = $1 AND scope_id = $2), 0), \
                COALESCE((SELECT high_water_cursor FROM {t_scope_compaction} WHERE document_id = $1 AND scope_id = $2), 0) \
             )"
        );

        let read_latest_snapshot = format!(
            "SELECT s.generation, s.actor_max, s.heads, s.format_version, \
             s.canonical_state_epoch, s.canonical_bytes, s.checksum, s.ingest_cursor \
             FROM {t_latest_snapshots} latest \
             JOIN {t_snapshots} s \
               ON s.document_id = latest.document_id \
              AND s.scope_id = latest.scope_id \
              AND s.generation = latest.generation \
             WHERE latest.document_id = $1 AND latest.scope_id = $2"
        );

        let read_snapshot_by_generation = format!(
            "SELECT generation, actor_max, heads, format_version, \
             canonical_state_epoch, canonical_bytes, checksum, ingest_cursor \
             FROM {t_snapshots} \
             WHERE document_id = $1 AND scope_id = $2 AND generation = $3"
        );

        let snapshot_exists_by_generation = format!(
            "SELECT EXISTS( \
                SELECT 1 FROM {t_snapshots} \
                WHERE document_id = $1 AND scope_id = $2 AND generation = $3 \
             )"
        );

        let latest_generation = format!(
            "SELECT generation FROM {t_latest_snapshots} \
             WHERE document_id = $1 AND scope_id = $2"
        );

        let insert_snapshot = format!(
            "INSERT INTO {t_snapshots} \
             (document_id, scope_id, generation, actor_max, heads, format_version, canonical_state_epoch, canonical_bytes, checksum, ingest_cursor) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)"
        );

        let upsert_latest_snapshot = format!(
            "INSERT INTO {t_latest_snapshots} (document_id, scope_id, generation) \
             VALUES ($1, $2, $3) \
             ON CONFLICT (document_id, scope_id) DO UPDATE SET generation = EXCLUDED.generation"
        );

        let prune_old_snapshots = format!(
            "DELETE FROM {t_snapshots} s \
             WHERE s.document_id = $1 AND s.scope_id = $2 AND s.generation < $3 \
               AND NOT EXISTS ( \
                   SELECT 1 FROM {t_checkpoints} c \
                   WHERE c.document_id = s.document_id \
                     AND c.scope_id = s.scope_id \
                     AND c.snapshot_generation = s.generation \
               )"
        );

        let insert_checkpoint = format!(
            "INSERT INTO {t_checkpoints} \
             (document_id, scope_id, checkpoint_id, snapshot_generation, state_hash, ingest_cursor, label, created_by, created_at) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, CASE WHEN $9::bigint > 0 THEN pg_catalog.to_timestamp(CAST($9 AS DOUBLE PRECISION)) ELSE pg_catalog.now() END) \
             RETURNING CAST(EXTRACT(EPOCH FROM created_at) AS BIGINT)"
        );

        let list_checkpoints = format!(
            "SELECT checkpoint_id, snapshot_generation, state_hash, ingest_cursor, label, created_by, \
                    CAST(EXTRACT(EPOCH FROM created_at) AS BIGINT) \
             FROM {t_checkpoints} \
             WHERE document_id = $1 AND scope_id = $2 \
             ORDER BY snapshot_generation ASC, checkpoint_id ASC"
        );

        let read_checkpoint = format!(
            "SELECT checkpoint_id, snapshot_generation, state_hash, ingest_cursor, label, created_by, \
                    CAST(EXTRACT(EPOCH FROM created_at) AS BIGINT) \
             FROM {t_checkpoints} \
             WHERE document_id = $1 AND scope_id = $2 AND checkpoint_id = $3"
        );

        let delete_checkpoint = format!(
            "DELETE FROM {t_checkpoints} \
             WHERE document_id = $1 AND scope_id = $2 AND checkpoint_id = $3"
        );

        let read_predecessor = format!(
            "SELECT predecessor_document_id, predecessor_scope_id, predecessor_state_hash, predecessor_heads \
             FROM {t_scope_predecessors} \
             WHERE document_id = $1 AND scope_id = $2"
        );

        let read_seal = format!(
            "SELECT sealed_state_hash, sealed_heads, sealed_ingest_cursor, successor_document_id, successor_scope_id, successor_id_map, restored_checkpoint_id, restored_state_hash \
             FROM {t_sealed_scopes} \
             WHERE document_id = $1 AND scope_id = $2"
        );

        let read_successor_id_map = format!(
            "SELECT successor_id_map \
             FROM {t_sealed_scopes} \
             WHERE document_id = $1 AND scope_id = $2"
        );

        let insert_predecessor = format!(
            "INSERT INTO {t_scope_predecessors} \
             (document_id, scope_id, predecessor_document_id, predecessor_scope_id, predecessor_state_hash, predecessor_heads) \
             VALUES ($1, $2, $3, $4, $5, $6)"
        );

        let insert_seal = format!(
            "INSERT INTO {t_sealed_scopes} \
             (document_id, scope_id, sealed_state_hash, sealed_heads, sealed_ingest_cursor, successor_document_id, successor_scope_id, successor_id_map, restored_checkpoint_id, restored_state_hash) \
             VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10)"
        );

        let list_scopes = format!(
            "SELECT scope_id FROM ( \
                SELECT scope_id FROM {t_changes} WHERE document_id = $1 \
                UNION \
                SELECT scope_id FROM {t_latest_snapshots} WHERE document_id = $1 \
                UNION \
                SELECT scope_id FROM {t_scope_predecessors} WHERE document_id = $1 \
                UNION \
                SELECT scope_id FROM {t_sealed_scopes} WHERE document_id = $1 \
             ) scopes ORDER BY scope_id ASC"
        );

        let acquire_room_lease = format!(
            "INSERT INTO {t_room_leases} AS t \
             (document_id, scope_id, owner_id, fencing_generation, leased_until, updated_at) \
             VALUES ($1, $2, $3, 1, pg_catalog.now() + ($4::bigint * INTERVAL '1 second'), pg_catalog.now()) \
             ON CONFLICT (document_id, scope_id) DO UPDATE \
             SET owner_id = EXCLUDED.owner_id, \
                 fencing_generation = t.fencing_generation + 1, \
                 leased_until = EXCLUDED.leased_until, \
                 updated_at = pg_catalog.now() \
             WHERE t.leased_until <= pg_catalog.now() \
                OR t.owner_id = EXCLUDED.owner_id \
             RETURNING t.fencing_generation"
        );

        let renew_room_leases = format!(
            "UPDATE {t_room_leases} AS t \
             SET leased_until = pg_catalog.now() + ($5::bigint * INTERVAL '1 second'), \
                 updated_at = pg_catalog.now() \
             FROM ROWS FROM (pg_catalog.unnest($1::bytea[]), pg_catalog.unnest($2::bytea[]), pg_catalog.unnest($3::bigint[])) \
                 AS v(document_id, scope_id, fencing_generation) \
             WHERE t.document_id = v.document_id \
               AND t.scope_id = v.scope_id \
               AND t.owner_id = $4 \
               AND t.fencing_generation = v.fencing_generation \
               AND t.leased_until > pg_catalog.now() \
             RETURNING t.document_id, t.scope_id"
        );

        let release_room_lease = format!(
            "UPDATE {t_room_leases} \
             SET leased_until = '-infinity'::timestamptz, \
                 updated_at = pg_catalog.now() \
             WHERE document_id = $1 \
               AND scope_id = $2 \
               AND owner_id = $3 \
               AND fencing_generation = $4 \
               AND leased_until > pg_catalog.now()"
        );

        let has_active_room_lease = format!(
            "SELECT EXISTS( \
                SELECT 1 FROM {t_room_leases} \
                WHERE document_id = $1 AND scope_id = $2 AND leased_until > pg_catalog.now() \
             )"
        );

        let verify_room_lease = format!(
            "SELECT \
                (p.document_id IS NOT NULL) AS is_purged, \
                (l.document_id IS NOT NULL) AS lease_valid \
             FROM (SELECT 1) AS _scope_probe \
             LEFT JOIN {t_purged_scopes} p \
               ON p.document_id = $1 AND p.scope_id = $2 \
             LEFT JOIN {t_room_leases} l \
               ON l.document_id = $1 AND l.scope_id = $2 \
              AND l.owner_id = $3 \
              AND l.fencing_generation = $4 \
              AND l.leased_until > pg_catalog.now()"
        );

        let is_scope_purged = format!(
            "SELECT EXISTS( \
                SELECT 1 FROM {t_purged_scopes} WHERE document_id = $1 AND scope_id = $2 \
             )"
        );

        let delete_changes_for_scope =
            format!("DELETE FROM {t_changes} WHERE document_id = $1 AND scope_id = $2");
        let delete_checkpoints_for_scope =
            format!("DELETE FROM {t_checkpoints} WHERE document_id = $1 AND scope_id = $2");
        let delete_latest_snapshot_for_scope =
            format!("DELETE FROM {t_latest_snapshots} WHERE document_id = $1 AND scope_id = $2");
        let delete_snapshots_for_scope =
            format!("DELETE FROM {t_snapshots} WHERE document_id = $1 AND scope_id = $2");
        let delete_predecessor_for_scope =
            format!("DELETE FROM {t_scope_predecessors} WHERE document_id = $1 AND scope_id = $2");
        let delete_seal_for_scope =
            format!("DELETE FROM {t_sealed_scopes} WHERE document_id = $1 AND scope_id = $2");
        let delete_compaction_for_scope =
            format!("DELETE FROM {t_scope_compaction} WHERE document_id = $1 AND scope_id = $2");
        let delete_lease_for_scope =
            format!("DELETE FROM {t_room_leases} WHERE document_id = $1 AND scope_id = $2");
        let upsert_purged_scope = format!(
            "INSERT INTO {t_purged_scopes} (document_id, scope_id) \
             VALUES ($1, $2) \
             ON CONFLICT (document_id, scope_id) DO NOTHING"
        );
        let delete_purged_scope =
            format!("DELETE FROM {t_purged_scopes} WHERE document_id = $1 AND scope_id = $2");

        let read_compaction_state = format!(
            "SELECT pruned_through_cursor, high_water_cursor, pruned_actor_max, \
                    CAST(EXTRACT(EPOCH FROM pruned_at) AS BIGINT) \
             FROM {t_scope_compaction} \
             WHERE document_id = $1 AND scope_id = $2"
        );

        let first_unexpired_cursor = format!(
            "SELECT MIN(ingest_cursor) \
             FROM {t_changes} \
             WHERE document_id = $1 \
               AND scope_id = $2 \
               AND ingest_cursor <= $3 \
               AND accepted_at > (pg_catalog.now() - ($4::bigint * INTERVAL '1 second'))"
        );

        let delete_changes_chunk = format!(
            "WITH victims AS ( \
                SELECT change_id, actor_id, actor_sequence, ingest_cursor \
                FROM {t_changes} \
                WHERE document_id = $1 AND scope_id = $2 AND ingest_cursor <= $3 \
                ORDER BY ingest_cursor ASC \
                LIMIT $4 \
             ) \
             DELETE FROM {t_changes} AS c \
             USING victims v \
             WHERE c.document_id = $1 AND c.scope_id = $2 AND c.change_id = v.change_id \
             RETURNING v.actor_id, v.actor_sequence, v.ingest_cursor"
        );

        let upsert_compaction_state = format!(
            "INSERT INTO {t_scope_compaction} AS t \
             (document_id, scope_id, pruned_through_cursor, high_water_cursor, pruned_actor_max, pruned_at) \
             VALUES ($1, $2, $3, $4, $5, pg_catalog.now()) \
             ON CONFLICT (document_id, scope_id) DO UPDATE \
             SET pruned_through_cursor = GREATEST(t.pruned_through_cursor, EXCLUDED.pruned_through_cursor), \
                 high_water_cursor = GREATEST(t.high_water_cursor, EXCLUDED.high_water_cursor), \
                 pruned_actor_max = EXCLUDED.pruned_actor_max, \
                 pruned_at = pg_catalog.now()"
        );

        let count_remaining_changes =
            format!("SELECT COUNT(*) FROM {t_changes} WHERE document_id = $1 AND scope_id = $2");

        let read_room_lease_retry_after_ms = format!(
            "SELECT GREATEST( \
                1::bigint, \
                CAST(CEIL(EXTRACT(EPOCH FROM (leased_until - pg_catalog.now())) * 1000.0) AS BIGINT) \
             ) FROM {t_room_leases} WHERE document_id = $1 AND scope_id = $2"
        );

        let read_provider_log_id =
            format!("SELECT provider_log_id FROM {t_provider_meta} WHERE singleton = 1");

        let init_provider_log_id = format!(
            "INSERT INTO {t_provider_meta} (singleton, provider_log_id) \
             VALUES (1, $1) ON CONFLICT (singleton) DO NOTHING"
        );

        let read_scope_last_purge_cursor = format!(
            "SELECT COALESCE(MAX(global_cursor), 0)::bigint \
             FROM {t_feed_events} \
             WHERE document_id = $1 AND scope_id = $2 AND event_kind = 2"
        );

        let latest_global_feed_cursor =
            format!("SELECT COALESCE(MAX(global_cursor), 0)::bigint FROM {t_feed_events}");

        let load_global_feed_after_cursor = format!(
            "WITH head_c AS ( \
                SELECT COALESCE(MAX(global_cursor), 0)::bigint AS head_cursor FROM {t_feed_events} \
             ), \
             matched AS ( \
                SELECT e.global_cursor, e.event_kind, e.document_id, e.scope_id, e.ingest_cursor, \
                       e.change_id, c.canonical_bytes, e.successor_document_id, e.successor_scope_id, \
                       e.sealed_state_hash, e.is_checkpoint_restore, e.purge_mode \
                FROM {t_feed_events} e \
                LEFT JOIN {t_changes} c \
                  ON e.event_kind = 0 \
                 AND c.document_id = e.document_id \
                 AND c.scope_id = e.scope_id \
                 AND c.change_id = e.change_id \
                WHERE e.global_cursor > $1 \
                ORDER BY e.global_cursor ASC \
                LIMIT $2 \
             ) \
             SELECT head_c.head_cursor, \
                    m.global_cursor, m.event_kind, m.document_id, m.scope_id, m.ingest_cursor, \
                    m.change_id, m.canonical_bytes, m.successor_document_id, m.successor_scope_id, \
                    m.sealed_state_hash, m.is_checkpoint_restore, m.purge_mode \
             FROM head_c \
             LEFT JOIN matched m ON TRUE \
             ORDER BY m.global_cursor ASC"
        );

        let load_global_feed_filtered_after_cursor = format!(
            "WITH head_c AS ( \
                SELECT COALESCE(MAX(global_cursor), 0)::bigint AS head_cursor FROM {t_feed_events} \
             ), \
             matched AS ( \
                SELECT e.global_cursor, e.event_kind, e.document_id, e.scope_id, e.ingest_cursor, \
                       e.change_id, c.canonical_bytes, e.successor_document_id, e.successor_scope_id, \
                       e.sealed_state_hash, e.is_checkpoint_restore, e.purge_mode \
                FROM {t_feed_events} e \
                LEFT JOIN {t_changes} c \
                  ON e.event_kind = 0 \
                 AND c.document_id = e.document_id \
                 AND c.scope_id = e.scope_id \
                 AND c.change_id = e.change_id \
                WHERE e.global_cursor > $1 AND e.document_id = ANY($2) \
                ORDER BY e.global_cursor ASC \
                LIMIT $3 \
             ) \
             SELECT head_c.head_cursor, \
                    m.global_cursor, m.event_kind, m.document_id, m.scope_id, m.ingest_cursor, \
                    m.change_id, m.canonical_bytes, m.successor_document_id, m.successor_scope_id, \
                    m.sealed_state_hash, m.is_checkpoint_restore, m.purge_mode \
             FROM head_c \
             LEFT JOIN matched m ON TRUE \
             ORDER BY m.global_cursor ASC"
        );

        let insert_feed_change_prefix = format!(
            "feed_ins AS (INSERT INTO {t_feed_events} \
             (event_kind, document_id, scope_id, ingest_cursor, change_id) \
             SELECT 0::smallint, $1, $2, ins.ingest_cursor, ins.change_id \
             FROM ins CROSS JOIN feed_lock ORDER BY ins.ingest_cursor ASC) \
             SELECT change_id, ingest_cursor FROM ins"
        );

        let insert_feed_seal = format!(
            "INSERT INTO {t_feed_events} \
             (event_kind, document_id, scope_id, ingest_cursor, successor_document_id, successor_scope_id, sealed_state_hash, is_checkpoint_restore) \
             VALUES (1, $1, $2, $3, $4, $5, $6, $7)"
        );

        let insert_feed_purge = format!(
            "INSERT INTO {t_feed_events} \
             (event_kind, document_id, scope_id, ingest_cursor, purge_mode) \
             VALUES (2, $1, $2, 0, $3)"
        );

        let delete_feed_changes_for_scope = format!(
            "DELETE FROM {t_feed_events} WHERE document_id = $1 AND scope_id = $2 AND event_kind = 0"
        );

        let delete_client_ops_for_scope =
            format!("DELETE FROM {t_client_operations} WHERE document_id = $1 AND scope_id = $2");

        let lookup_client_operation = format!(
            "SELECT accepted_change_ids, resulting_ingest_cursor \
             FROM {t_client_operations} \
             WHERE document_id = $1 AND scope_id = $2 AND client_operation_id = $3"
        );

        let insert_client_operation = format!(
            "INSERT INTO {t_client_operations} \
             (document_id, scope_id, client_operation_id, accepted_change_ids, resulting_ingest_cursor) \
             VALUES ($1, $2, $3, $4, $5)"
        );

        Self {
            schema,
            schema_ddl,
            lock_scope:
                "SELECT pg_catalog.pg_advisory_xact_lock(pg_catalog.hashtextextended($1, 0))",
            read_write_state_unfenced,
            read_write_state_fenced,
            read_snapshot_cas_state_unfenced,
            read_snapshot_cas_state_fenced,
            insert_changes_prefix,
            change_by_id,
            change_by_actor_clock,
            load_actor_range,
            load_by_ids,
            load_after_cursor,
            latest_ingest_cursor,
            read_latest_snapshot,
            read_snapshot_by_generation,
            snapshot_exists_by_generation,
            latest_generation,
            insert_snapshot,
            upsert_latest_snapshot,
            prune_old_snapshots,
            insert_checkpoint,
            list_checkpoints,
            read_checkpoint,
            delete_checkpoint,
            read_predecessor,
            read_seal,
            read_successor_id_map,
            insert_predecessor,
            insert_seal,
            list_scopes,
            acquire_room_lease,
            renew_room_leases,
            release_room_lease,
            has_active_room_lease,
            verify_room_lease,
            is_scope_purged,
            delete_changes_for_scope,
            delete_checkpoints_for_scope,
            delete_latest_snapshot_for_scope,
            delete_snapshots_for_scope,
            delete_predecessor_for_scope,
            delete_seal_for_scope,
            delete_compaction_for_scope,
            delete_lease_for_scope,
            upsert_purged_scope,
            delete_purged_scope,
            read_compaction_state,
            first_unexpired_cursor,
            delete_changes_chunk,
            upsert_compaction_state,
            count_remaining_changes,
            read_room_lease_retry_after_ms,
            read_provider_log_id,
            init_provider_log_id,
            read_scope_last_purge_cursor,
            latest_global_feed_cursor,
            load_global_feed_after_cursor,
            load_global_feed_filtered_after_cursor,
            insert_feed_change_prefix,
            insert_feed_seal,
            insert_feed_purge,
            delete_feed_changes_for_scope,
            delete_client_ops_for_scope,
            lookup_client_operation,
            insert_client_operation,
        }
    }

    fn lock_global_feed_key(&self) -> String {
        match &self.schema {
            Some(schema) => format!("{}:__arca9_global_feed__", schema.as_str()),
            None => "__arca9_global_feed__".to_owned(),
        }
    }

    fn lock_scope_key(&self, document_id: DocumentId, scope_id: ScopeId) -> String {
        match &self.schema {
            Some(schema) => format!(
                "{}:{}:{}",
                schema.as_str(),
                document_id.to_hex(),
                scope_id.to_hex()
            ),
            None => format!("{}:{}", document_id.to_hex(), scope_id.to_hex()),
        }
    }
}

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
    checkout_timeout: Duration,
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
fn drop_postgres_clients_safely(clients: Vec<Client>) {
    if clients.is_empty() {
        return;
    }
    // Dropping a synchronous `postgres::Client` calls `self.runtime.block_on(...)` on its own
    // internal Tokio runtime (`postgres::connection::Connection::poll_block_on`), which panics
    // with "Cannot start a runtime from within a runtime" if executed on any thread inside an
    // active Tokio runtime context (e.g. `rt.block_on` on main or async worker threads).
    // Always close clients on a clean, short-lived OS thread outside any async runtime, with a
    // bounded wait so healthy servers receive a clean Terminate ('X') frame while unreachable
    // peers cannot stall process shutdown.
    let (done_tx, done_rx) = std::sync::mpsc::sync_channel::<()>(1);
    let slot = Arc::new(Mutex::new(Some(std::mem::ManuallyDrop::new(clients))));
    let slot_for_thread = Arc::clone(&slot);
    match std::thread::Builder::new()
        .name("arca9-pg-close".into())
        .spawn(move || {
            let taken = match slot_for_thread.lock() {
                Ok(mut guard) => guard.take(),
                Err(poisoned) => poisoned.into_inner().take(),
            };
            if let Some(wrapped) = taken {
                drop(std::mem::ManuallyDrop::into_inner(wrapped));
            }
            let _ = done_tx.send(());
        }) {
        Ok(_) => {
            let _ = done_rx.recv_timeout(Duration::from_millis(500));
        }
        Err(_) => {
            // If OS thread spawning fails (e.g. RLIMIT_NPROC), leak via ManuallyDrop rather
            // than risking a nested-runtime double-panic inside Drop.
        }
    }
}

#[cfg(feature = "postgres")]
impl Drop for ConnectionPool {
    fn drop(&mut self) {
        let idle = match self.state.get_mut() {
            Ok(state) => std::mem::take(&mut state.idle),
            Err(poisoned) => std::mem::take(&mut poisoned.into_inner().idle),
        };
        drop_postgres_clients_safely(idle);
    }
}

#[cfg(feature = "postgres")]
impl ConnectionPool {
    fn can_reconnect(&self) -> bool {
        self.parsed_config.is_some()
    }

    fn checkout(self: &Arc<Self>) -> ProviderResult<PooledConnection> {
        let deadline = Instant::now() + self.checkout_timeout;
        let mut state = self.state.lock().map_err(|_| ProviderError::LockPoisoned)?;
        let mut closed_clients = Vec::new();
        loop {
            while let Some(client) = state.idle.pop() {
                if client.is_closed() {
                    closed_clients.push(client);
                    state.live = state.live.saturating_sub(1);
                    if state.live == 0 && self.parsed_config.is_none() {
                        drop(state);
                        drop_postgres_clients_safely(closed_clients);
                        self.available.notify_all();
                        return Err(ProviderError::Database(
                            "the caller-supplied PostgreSQL connection was closed and cannot be \
                             re-established"
                                .into(),
                        ));
                    }
                    continue;
                }
                drop(state);
                drop_postgres_clients_safely(closed_clients);
                return Ok(PooledConnection {
                    pool: Arc::clone(self),
                    client: Some(client),
                    reused: true,
                });
            }
            if !closed_clients.is_empty() {
                let to_drop = std::mem::take(&mut closed_clients);
                drop(state);
                drop_postgres_clients_safely(to_drop);
                state = self.state.lock().map_err(|_| ProviderError::LockPoisoned)?;
                continue;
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
                    // Another thread holds the only connection; wait for it up to checkout_timeout.
                    let now = Instant::now();
                    if now >= deadline {
                        return Err(ProviderError::Database(
                            "PostgreSQL connection pool checkout timed out".into(),
                        ));
                    }
                    let (next_state, wait_result) = self
                        .available
                        .wait_timeout(state, deadline - now)
                        .map_err(|_| ProviderError::LockPoisoned)?;
                    state = next_state;
                    if wait_result.timed_out() && state.idle.is_empty() && state.live > 0 {
                        return Err(ProviderError::Database(
                            "PostgreSQL connection pool checkout timed out".into(),
                        ));
                    }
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
                        reused: false,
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
            let now = Instant::now();
            if now >= deadline {
                return Err(ProviderError::Database(
                    "PostgreSQL connection pool checkout timed out".into(),
                ));
            }
            let (next_state, wait_result) = self
                .available
                .wait_timeout(state, deadline - now)
                .map_err(|_| ProviderError::LockPoisoned)?;
            state = next_state;
            if wait_result.timed_out() && state.idle.is_empty() && state.live >= self.max_size {
                return Err(ProviderError::Database(
                    "PostgreSQL connection pool checkout timed out".into(),
                ));
            }
        }
    }

    fn checkin(&self, client: Client) {
        // A closed connection is dropped rather than returned, freeing its
        // slot so the next checkout re-establishes it.
        let closed = client.is_closed();
        let mut terminal_close = false;
        let mut to_drop = None;
        if let Ok(mut state) = self.state.lock() {
            if closed {
                state.live -= 1;
                if state.live == 0 && self.parsed_config.is_none() {
                    terminal_close = true;
                }
                to_drop = Some(client);
            } else {
                state.idle.push(client);
            }
        } else {
            // Mutex is poisoned; wake every waiter so none stay parked.
            terminal_close = true;
            to_drop = Some(client);
        }
        if let Some(dropped) = to_drop {
            drop_postgres_clients_safely(vec![dropped]);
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
    reused: bool,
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
    sql: Arc<PostgresSql>,
}

#[cfg(feature = "postgres")]
impl std::fmt::Debug for PostgresProvider {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("PostgresProvider")
            .field("snapshot_retention", &self.snapshot_retention)
            .field("schema", &self.sql.schema)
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
        Self::connect_with_config(
            PostgresProviderConfig::new(database_url)
                .with_pool_size(pool_size)
                .with_tls_mode(tls_mode)
                .with_snapshot_retention(retention),
        )
    }

    /// Connects with full configuration including explicit optional [`PostgresSchema`]
    /// qualification and bounded connect/checkout timeouts (`ADR-0031` Item 14d).
    pub fn connect_with_config(config: PostgresProviderConfig) -> ProviderResult<Self> {
        let (mut parsed_config, url_hint) =
            parse_postgres_config_and_tls_hint(&config.database_url)?;
        let tls_mode = config
            .tls_mode
            .unwrap_or_else(|| url_hint.unwrap_or(PostgresTlsMode::Require));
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
        parsed_config.connect_timeout(Duration::from_secs(config.connect_timeout_secs.max(1)));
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
                max_size: config.pool_size.max(1),
                checkout_timeout: Duration::from_secs(config.checkout_timeout_secs.max(1)),
            }),
            snapshot_retention: config.snapshot_retention,
            sql: Arc::new(PostgresSql::new(config.schema)),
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

    pub fn schema(&self) -> Option<&PostgresSchema> {
        self.sql.schema.as_ref()
    }

    /// Adopt a caller-supplied client as a single-connection pool. The pool
    /// cannot grow or re-establish this connection, which is the honest
    /// behavior for a connection this provider did not open.
    pub fn from_client(client: Client) -> Self {
        Self::from_client_with_schema(client, None)
    }

    /// Adopt a caller-supplied client with explicit optional schema qualification.
    pub fn from_client_with_schema(client: Client, schema: Option<PostgresSchema>) -> Self {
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
                checkout_timeout: Duration::from_secs(DEFAULT_POSTGRES_CHECKOUT_TIMEOUT_SECS),
            }),
            snapshot_retention: SnapshotRetention::default(),
            sql: Arc::new(PostgresSql::new(schema)),
        }
    }

    /// Renders PostgreSQL DDL for all 8 provider tables with optional explicit schema
    /// qualification (zero `CREATE SCHEMA`, zero `SET search_path`).
    pub fn schema_sql(schema: Option<&PostgresSchema>) -> String {
        schema_sql_for(schema)
    }

    pub fn install_schema(&self) -> ProviderResult<()> {
        let mut connection = self.pool.checkout()?;
        connection
            .client()
            .batch_execute(&self.sql.schema_ddl)
            .map_err(db_error)
    }

    /// Checks out a connection and starts a transaction, performing ONE safe pre-tx reconnect retry
    /// if a reused idle connection was dropped by an upstream pooler (e.g. Supavisor) before
    /// `BEGIN` succeeded. Never retries after `BEGIN` succeeds.
    fn with_transaction<T>(
        &self,
        f: impl FnOnce(postgres::Transaction<'_>) -> ProviderResult<T>,
    ) -> ProviderResult<T> {
        let mut connection = self.pool.checkout()?;
        if connection.reused && self.pool.can_reconnect() {
            let err = match connection.client().transaction() {
                Ok(transaction) => return f(transaction),
                Err(error) => error,
            };
            if !connection.client().is_closed() {
                return Err(db_error(err));
            }
            drop(connection);
            connection = self.pool.checkout()?;
        }
        let transaction = connection.client().transaction().map_err(db_error)?;
        f(transaction)
    }

    /// Runs a single idempotent read-only query, retrying ONCE on a fresh connection if a reused
    /// idle connection was dropped before completing.
    fn with_readonly_client<T>(
        &self,
        mut f: impl FnMut(&mut Client) -> std::result::Result<T, postgres::Error>,
    ) -> ProviderResult<T> {
        let mut connection = self.pool.checkout()?;
        let can_retry = connection.reused && self.pool.can_reconnect();
        match f(connection.client()) {
            Ok(value) => Ok(value),
            Err(error) => {
                if can_retry && connection.client().is_closed() {
                    drop(connection);
                    connection = self.pool.checkout()?;
                    f(connection.client()).map_err(db_error)
                } else {
                    Err(db_error(error))
                }
            }
        }
    }
}

#[cfg(feature = "postgres")]
impl PostgresProvider {
    fn append_decoded(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        decoded: BTreeMap<ChangeId, StoredChange>,
        lease: Option<&RoomLease>,
    ) -> ProviderResult<AppendReceipt> {
        Ok(self
            .append_decoded_with_op_id(document_id, scope_id, decoded, lease, None)?
            .receipt)
    }

    fn append_decoded_with_op_id(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        decoded: BTreeMap<ChangeId, StoredChange>,
        lease: Option<&RoomLease>,
        client_operation_id: Option<&str>,
    ) -> ProviderResult<ClientOperationAppendResult> {
        if let Some(op_id) = client_operation_id {
            validate_client_operation_id(op_id)?;
        }
        self.with_transaction(|mut transaction| {
            // Acquire the transaction-scoped advisory lock in its own statement FIRST:
            // under PostgreSQL READ COMMITTED, each statement takes its MVCC snapshot
            // before execution, so reading state in a subsequent statement guarantees
            // visibility of any concurrent seal, purge, lease takeover, or commit.
            lock_postgres_scope(&mut transaction, &self.sql, document_id, scope_id)?;
            let document_bytes = document_id.as_bytes().to_vec();
            let scope_bytes = scope_id.as_bytes().to_vec();
            if let Some(op_id) = client_operation_id {
                let op_id_string = op_id.to_owned();
                if let Some(row) = transaction
                    .query_typed_opt(
                        &self.sql.lookup_client_operation,
                        &[
                            (&document_bytes, Type::BYTEA),
                            (&scope_bytes, Type::BYTEA),
                            (&op_id_string, Type::TEXT),
                        ],
                    )
                    .map_err(db_error)?
                {
                    let ids = decode_change_id_list(row.get::<_, Vec<u8>>(0).as_slice())?;
                    let cursor = i64_to_u64(row.get::<_, i64>(1), "resulting_ingest_cursor")?;
                    let record = ClientOperationRecord {
                        client_operation_id: op_id_string,
                        accepted_change_ids: ids.clone(),
                        resulting_ingest_cursor: cursor,
                    };
                    transaction.commit().map_err(db_error)?;
                    return Ok(ClientOperationAppendResult {
                        receipt: AppendReceipt {
                            inserted_ids: Vec::new(),
                            existing_ids: ids,
                            next_cursor: cursor,
                            inserted_cursors: Vec::new(),
                        },
                        deduplicated: Some(record),
                    });
                }
            }
            let scope_state = postgres_read_scope_write_state(
                &mut transaction,
                &self.sql,
                document_id,
                scope_id,
                lease,
            )?;
            if scope_state.is_purged {
                return Err(ProviderError::ScopePurged {
                    document_id,
                    scope_id,
                });
            }
            if let Some(expected_lease) = lease {
                if !scope_state.lease_valid {
                    return Err(ProviderError::LeaseLost {
                        document_id,
                        scope_id,
                        expected_generation: expected_lease.fencing_generation,
                    });
                }
            }
            if let Some(seal) = scope_state.seal {
                return Err(ProviderError::ScopeSealed(Box::new(seal)));
            }
            let mut next_cursor = scope_state.max_cursor;

            // Filter out changes whose actor sequence already falls within the scope's durable
            // `pruned_actor_max` horizon so resubmissions after pruning never re-insert duplicate
            // rows into `arca_changes` or consume new cursors.
            let mut pruned_existing = BTreeSet::new();
            let mut ordered = Vec::with_capacity(decoded.len());
            for change in decoded.values() {
                if scope_state
                    .pruned_actor_max
                    .get(&change.actor_id)
                    .is_some_and(|&max_seq| change.actor_sequence <= max_seq)
                {
                    pruned_existing.insert(change.change_id);
                } else {
                    ordered.push(change);
                }
            }

            let global_lock_key = self.sql.lock_global_feed_key();
            let mut inserted_ids = BTreeSet::new();
            let mut inserted_cursors = Vec::new();
            for chunk in ordered.chunks(POSTGRES_INSERT_CHUNK_ROWS) {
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

                let mut statement = self.sql.insert_changes_prefix.clone();
                let mut params: Vec<(&(dyn ToSql + Sync), Type)> =
                    Vec::with_capacity(chunk.len() * 4 + 3);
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
                let lock_param = chunk.len() * 4 + 3;
                params.push((&global_lock_key, Type::TEXT));
                statement.push_str(&format!(
                    " ON CONFLICT DO NOTHING RETURNING change_id, ingest_cursor), \
                     feed_lock AS MATERIALIZED (SELECT pg_catalog.pg_advisory_xact_lock(pg_catalog.hashtextextended(${lock_param}, 0)) WHERE EXISTS (SELECT 1 FROM ins)), {}",
                    self.sql.insert_feed_change_prefix
                ));

                let rows = transaction
                    .query_typed(statement.as_str(), &params)
                    .map_err(db_error)?;
                for row in &rows {
                    let change_id =
                        ChangeId::from_bytes(fixed_32_from_db(row.get(0), "change_id")?);
                    let cursor = i64_to_u64(row.get::<_, i64>(1), "ingest_cursor")?;
                    next_cursor = next_cursor.max(cursor);
                    inserted_ids.insert(change_id);
                    inserted_cursors.push((change_id, cursor));
                }
            }
            inserted_cursors.sort_by_key(|&(_, cursor)| cursor);

            let mut inserted = Vec::new();
            let mut existing = Vec::new();
            let mut all_accepted_ids = Vec::with_capacity(decoded.len());
            for change in decoded.values() {
                all_accepted_ids.push(change.change_id);
                if inserted_ids.contains(&change.change_id) {
                    inserted.push(change.change_id);
                    continue;
                }
                if pruned_existing.contains(&change.change_id) {
                    existing.push(change.change_id);
                    continue;
                }
                if let Some(stored) = postgres_change_by_id(
                    &mut transaction,
                    &self.sql,
                    document_id,
                    scope_id,
                    change.change_id,
                )? {
                    if stored.canonical_bytes != change.canonical_bytes {
                        return Err(ProviderError::ChangeIdCollision(change.change_id));
                    }
                    existing.push(change.change_id);
                    continue;
                }
                let known = postgres_change_by_actor_clock(
                    &mut transaction,
                    &self.sql,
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
            if let Some(op_id) = client_operation_id {
                let op_id_string = op_id.to_owned();
                let encoded_ids = encode_change_id_list(&all_accepted_ids)?;
                let cursor_i64 = u64_to_i64(next_cursor, "resulting_ingest_cursor")?;
                transaction
                    .execute_typed(
                        &self.sql.insert_client_operation,
                        &[
                            (&document_bytes, Type::BYTEA),
                            (&scope_bytes, Type::BYTEA),
                            (&op_id_string, Type::TEXT),
                            (&encoded_ids, Type::BYTEA),
                            (&cursor_i64, Type::INT8),
                        ],
                    )
                    .map_err(db_error)?;
            }
            transaction.commit().map_err(db_error)?;
            Ok(ClientOperationAppendResult {
                receipt: AppendReceipt {
                    inserted_ids: inserted,
                    existing_ids: existing,
                    next_cursor,
                    inserted_cursors,
                },
                deduplicated: None,
            })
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
        self.append_batch_fenced(document_id, scope_id, changes, None)
    }

    fn append_batch_fenced(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        changes: &[Vec<u8>],
        lease: Option<&RoomLease>,
    ) -> ProviderResult<AppendReceipt> {
        let decoded = decode_unique_batch(document_id, scope_id, changes)?;
        self.append_decoded(document_id, scope_id, decoded, lease)
    }

    fn append_validated_batch(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        changes: &[Arc<ChangeRecord>],
    ) -> ProviderResult<AppendReceipt> {
        self.append_validated_batch_fenced(document_id, scope_id, changes, None)
    }

    fn append_validated_batch_fenced(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        changes: &[Arc<ChangeRecord>],
        lease: Option<&RoomLease>,
    ) -> ProviderResult<AppendReceipt> {
        let decoded = unique_stored_batch(document_id, scope_id, changes)?;
        self.append_decoded(document_id, scope_id, decoded, lease)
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
        let doc_bytes = document_id.as_bytes().to_vec();
        let scope_bytes = scope_id.as_bytes().to_vec();
        let actor_bytes = actor_id.as_bytes().to_vec();
        let start_bytes = u64_to_be_vec(start_sequence);
        let end_bytes = u64_to_be_vec(end_sequence);
        let rows = self.with_readonly_client(|client| {
            client.query_typed(
                &self.sql.load_actor_range,
                &[
                    (&doc_bytes, Type::BYTEA),
                    (&scope_bytes, Type::BYTEA),
                    (&actor_bytes, Type::BYTEA),
                    (&start_bytes, Type::BYTEA),
                    (&end_bytes, Type::BYTEA),
                ],
            )
        })?;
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
        let doc_bytes = document_id.as_bytes().to_vec();
        let scope_bytes = scope_id.as_bytes().to_vec();
        let requested = change_ids
            .iter()
            .map(|change_id| change_id.as_bytes().to_vec())
            .collect::<Vec<_>>();
        let rows = self.with_readonly_client(|client| {
            client.query_typed(
                &self.sql.load_by_ids,
                &[
                    (&doc_bytes, Type::BYTEA),
                    (&scope_bytes, Type::BYTEA),
                    (&requested, Type::BYTEA_ARRAY),
                ],
            )
        })?;
        let found = rows
            .iter()
            .map(|row| postgres_row_to_change(row).map(|record| (record.change_id, record)))
            .collect::<ProviderResult<BTreeMap<_, _>>>()?;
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
        let requested_cursor_u64 = cursor.unwrap_or(0);
        let requested_cursor = u64_to_i64(requested_cursor_u64, "cursor")?;
        let limit = usize_to_i64(limit, "limit")?;
        let doc_bytes = document_id.as_bytes().to_vec();
        let scope_bytes = scope_id.as_bytes().to_vec();
        let rows = self.with_readonly_client(|client| {
            client.query_typed(
                &self.sql.load_after_cursor,
                &[
                    (&doc_bytes, Type::BYTEA),
                    (&scope_bytes, Type::BYTEA),
                    (&requested_cursor, Type::INT8),
                    (&limit, Type::INT8),
                ],
            )
        })?;
        if let Some(first) = rows.first() {
            let pruned_through = i64_to_u64(first.get::<_, i64>(0), "pruned_through_cursor")?;
            if pruned_through > 0 && requested_cursor_u64 < pruned_through {
                return Err(ProviderError::CursorPruned {
                    requested_cursor: requested_cursor_u64,
                    pruned_through_cursor: pruned_through,
                });
            }
        }
        let mut records = Vec::new();
        for row in &rows {
            if let Some(record) = postgres_compaction_row_to_change(row)? {
                records.push(record);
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
        let doc_bytes = document_id.as_bytes().to_vec();
        let scope_bytes = scope_id.as_bytes().to_vec();
        let row = self.with_readonly_client(|client| {
            client.query_typed_one(
                &self.sql.latest_ingest_cursor,
                &[(&doc_bytes, Type::BYTEA), (&scope_bytes, Type::BYTEA)],
            )
        })?;
        Ok(Some(i64_to_u64(row.get::<_, i64>(0), "ingest_cursor")?))
    }

    fn read_latest_snapshot(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
    ) -> ProviderResult<Option<SnapshotRecord>> {
        let doc_bytes = document_id.as_bytes().to_vec();
        let scope_bytes = scope_id.as_bytes().to_vec();
        let Some(row) = self.with_readonly_client(|client| {
            client.query_typed_opt(
                &self.sql.read_latest_snapshot,
                &[(&doc_bytes, Type::BYTEA), (&scope_bytes, Type::BYTEA)],
            )
        })?
        else {
            return Ok(None);
        };
        postgres_row_to_snapshot(&row).map(Some)
    }

    fn read_snapshot_by_generation(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        generation: u64,
    ) -> ProviderResult<Option<SnapshotRecord>> {
        if generation == 0 {
            return Ok(None);
        }
        let doc_bytes = document_id.as_bytes().to_vec();
        let scope_bytes = scope_id.as_bytes().to_vec();
        let gen_bytes = u64_to_be_vec(generation);
        let Some(row) = self.with_readonly_client(|client| {
            client.query_typed_opt(
                &self.sql.read_snapshot_by_generation,
                &[
                    (&doc_bytes, Type::BYTEA),
                    (&scope_bytes, Type::BYTEA),
                    (&gen_bytes, Type::BYTEA),
                ],
            )
        })?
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
        let doc_bytes = document_id.as_bytes().to_vec();
        let scope_bytes = scope_id.as_bytes().to_vec();
        let row = self.with_readonly_client(|client| {
            client.query_typed_opt(
                &self.sql.latest_generation,
                &[(&doc_bytes, Type::BYTEA), (&scope_bytes, Type::BYTEA)],
            )
        })?;
        row.map(|row| u64_from_be_slice(row.get::<_, Vec<u8>>(0).as_slice(), "generation"))
            .transpose()
    }

    fn compare_and_swap_snapshot(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        expected_generation: u64,
        snapshot: SnapshotRecord,
    ) -> ProviderResult<bool> {
        self.compare_and_swap_snapshot_fenced(
            document_id,
            scope_id,
            expected_generation,
            snapshot,
            None,
        )
    }

    fn compare_and_swap_snapshot_fenced(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        expected_generation: u64,
        snapshot: SnapshotRecord,
        lease: Option<&RoomLease>,
    ) -> ProviderResult<bool> {
        validate_snapshot_record(&snapshot)?;
        let expected_next = expected_generation + 1;
        if snapshot.generation != expected_next {
            return Err(ProviderError::SnapshotGenerationMismatch {
                expected_next,
                actual: snapshot.generation,
            });
        }
        self.with_transaction(|mut transaction| {
            lock_postgres_scope(&mut transaction, &self.sql, document_id, scope_id)?;
            let cas_state = postgres_read_snapshot_cas_state(
                &mut transaction,
                &self.sql,
                document_id,
                scope_id,
                lease,
            )?;
            if cas_state.is_purged {
                return Err(ProviderError::ScopePurged {
                    document_id,
                    scope_id,
                });
            }
            if let Some(expected_lease) = lease {
                if !cas_state.lease_valid {
                    return Err(ProviderError::LeaseLost {
                        document_id,
                        scope_id,
                        expected_generation: expected_lease.fencing_generation,
                    });
                }
            }
            if let Some(seal) = cas_state.seal {
                if snapshot.ingest_cursor > seal.sealed_ingest_cursor {
                    return Err(ProviderError::ScopeSealed(Box::new(seal)));
                }
            }
            let current_generation = cas_state.latest_generation.unwrap_or(0);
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
                .execute_typed(&self.sql.insert_snapshot, snapshot_params)
                .map_err(db_error)?;
            transaction
                .execute_typed(
                    &self.sql.upsert_latest_snapshot,
                    &[
                        (&document_bytes, Type::BYTEA),
                        (&scope_bytes, Type::BYTEA),
                        (&generation_bytes, Type::BYTEA),
                    ],
                )
                .map_err(db_error)?;
            if let SnapshotRetention::KeepLatest(keep) = self.snapshot_retention {
                let min_retained_gen = snapshot.generation.saturating_sub((keep.get() - 1) as u64);
                if min_retained_gen > 1 {
                    transaction
                        .execute_typed(
                            &self.sql.prune_old_snapshots,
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
        })
    }

    fn read_scope_lineage(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
    ) -> ProviderResult<ScopeLineage> {
        self.with_transaction(|mut transaction| {
            let predecessor =
                postgres_read_predecessor(&mut transaction, &self.sql, document_id, scope_id)?;
            let seal = postgres_read_seal(&mut transaction, &self.sql, document_id, scope_id)?;
            Ok(ScopeLineage { predecessor, seal })
        })
    }

    fn read_seal_record(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
    ) -> ProviderResult<Option<ScopeSealRecord>> {
        let doc_bytes = document_id.as_bytes().to_vec();
        let scope_bytes = scope_id.as_bytes().to_vec();
        let row = self.with_readonly_client(|client| {
            client.query_typed_opt(
                &self.sql.read_seal,
                &[(&doc_bytes, Type::BYTEA), (&scope_bytes, Type::BYTEA)],
            )
        })?;
        row.map(|row| decode_seal_row(&row, document_id, scope_id))
            .transpose()
    }

    fn read_successor_id_map(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
    ) -> ProviderResult<Option<Vec<u8>>> {
        let doc_bytes = document_id.as_bytes().to_vec();
        let scope_bytes = scope_id.as_bytes().to_vec();
        let row = self.with_readonly_client(|client| {
            client.query_typed_opt(
                &self.sql.read_successor_id_map,
                &[(&doc_bytes, Type::BYTEA), (&scope_bytes, Type::BYTEA)],
            )
        })?;
        Ok(row.and_then(|row| row.get::<_, Option<Vec<u8>>>(0)))
    }

    fn record_scope_predecessor(&self, record: ScopePredecessorRecord) -> ProviderResult<()> {
        self.record_scope_predecessor_fenced(record, None)
    }

    fn record_scope_predecessor_fenced(
        &self,
        record: ScopePredecessorRecord,
        lease: Option<&RoomLease>,
    ) -> ProviderResult<()> {
        if (record.document_id, record.scope_id)
            == (record.predecessor_document_id, record.predecessor_scope_id)
        {
            return Err(ProviderError::InvalidLineageTarget);
        }
        self.with_transaction(|mut transaction| {
            lock_postgres_scope(
                &mut transaction,
                &self.sql,
                record.document_id,
                record.scope_id,
            )?;
            let scope_state = postgres_read_scope_write_state(
                &mut transaction,
                &self.sql,
                record.document_id,
                record.scope_id,
                lease,
            )?;
            if scope_state.is_purged {
                return Err(ProviderError::ScopePurged {
                    document_id: record.document_id,
                    scope_id: record.scope_id,
                });
            }
            if let Some(expected_lease) = lease {
                if !scope_state.lease_valid {
                    return Err(ProviderError::LeaseLost {
                        document_id: record.document_id,
                        scope_id: record.scope_id,
                        expected_generation: expected_lease.fencing_generation,
                    });
                }
            }
            if let Some(existing) = postgres_read_predecessor(
                &mut transaction,
                &self.sql,
                record.document_id,
                record.scope_id,
            )? {
                if existing == record {
                    return Ok(());
                }
                return Err(ProviderError::PredecessorAlreadyRecorded(Box::new(
                    existing,
                )));
            }
            let latest_gen = postgres_latest_generation(
                &mut transaction,
                &self.sql,
                record.document_id,
                record.scope_id,
            )?;
            if scope_state.max_cursor > 0 || latest_gen.is_some() || scope_state.seal.is_some() {
                return Err(ProviderError::NonEmptySuccessorScope);
            }
            transaction
                .execute_typed(
                    &self.sql.insert_predecessor,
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
        })
    }

    fn seal_scope(&self, record: ScopeSealRecord) -> ProviderResult<()> {
        self.seal_scope_fenced(record, None)
    }

    fn seal_scope_fenced(
        &self,
        record: ScopeSealRecord,
        lease: Option<&RoomLease>,
    ) -> ProviderResult<()> {
        if (record.document_id, record.scope_id)
            == (record.successor_document_id, record.successor_scope_id)
        {
            return Err(ProviderError::InvalidLineageTarget);
        }
        self.with_transaction(|mut transaction| {
            lock_postgres_scope(
                &mut transaction,
                &self.sql,
                record.document_id,
                record.scope_id,
            )?;
            let scope_state = postgres_read_scope_write_state(
                &mut transaction,
                &self.sql,
                record.document_id,
                record.scope_id,
                lease,
            )?;
            if scope_state.is_purged {
                return Err(ProviderError::ScopePurged {
                    document_id: record.document_id,
                    scope_id: record.scope_id,
                });
            }
            if let Some(expected_lease) = lease {
                if !scope_state.lease_valid {
                    return Err(ProviderError::LeaseLost {
                        document_id: record.document_id,
                        scope_id: record.scope_id,
                        expected_generation: expected_lease.fencing_generation,
                    });
                }
            }
            if let Some(existing) = scope_state.seal {
                if existing == record {
                    return Ok(());
                }
                return Err(ProviderError::ScopeAlreadySealed(Box::new(existing)));
            }
            if scope_state.max_cursor != record.sealed_ingest_cursor {
                return Err(ProviderError::SealCursorMismatch {
                    expected: record.sealed_ingest_cursor,
                    actual: scope_state.max_cursor,
                });
            }
            let (restored_checkpoint_id, restored_state_hash) = match record.seal_reason {
                SealReason::LimitOrCompaction => (None, None),
                SealReason::CheckpointRestore {
                    checkpoint_id,
                    restored_state_hash,
                } => (
                    Some(checkpoint_id.as_bytes().to_vec()),
                    Some(restored_state_hash.as_bytes().to_vec()),
                ),
            };
            let is_restore = matches!(record.seal_reason, SealReason::CheckpointRestore { .. });
            transaction
                .execute_typed(
                    &self.sql.insert_seal,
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
                        (&record.successor_scope_id.as_bytes().to_vec(), Type::BYTEA),
                        (&record.successor_id_map, Type::BYTEA),
                        (&restored_checkpoint_id, Type::BYTEA),
                        (&restored_state_hash, Type::BYTEA),
                    ],
                )
                .map_err(db_error)?;
            lock_postgres_global_feed(&mut transaction, &self.sql)?;
            let sealed_cursor_i64 =
                u64_to_i64(record.sealed_ingest_cursor, "sealed_ingest_cursor")?;
            transaction
                .execute_typed(
                    &self.sql.insert_feed_seal,
                    &[
                        (&record.document_id.as_bytes().to_vec(), Type::BYTEA),
                        (&record.scope_id.as_bytes().to_vec(), Type::BYTEA),
                        (&sealed_cursor_i64, Type::INT8),
                        (
                            &record.successor_document_id.as_bytes().to_vec(),
                            Type::BYTEA,
                        ),
                        (&record.successor_scope_id.as_bytes().to_vec(), Type::BYTEA),
                        (&record.sealed_state_hash.as_bytes().to_vec(), Type::BYTEA),
                        (&is_restore, Type::BOOL),
                    ],
                )
                .map_err(db_error)?;
            transaction.commit().map_err(db_error)?;
            Ok(())
        })
    }

    fn list_scopes(&self, document_id: DocumentId) -> ProviderResult<Vec<ScopeId>> {
        let doc_bytes = document_id.as_bytes().to_vec();
        let rows = self.with_readonly_client(|client| {
            client.query_typed(&self.sql.list_scopes, &[(&doc_bytes, Type::BYTEA)])
        })?;
        rows.iter()
            .map(|row| {
                ScopeId::try_from_slice(row.get::<_, Vec<u8>>(0).as_slice())
                    .map_err(ProviderError::from)
            })
            .collect()
    }

    fn health_check(&self) -> ProviderResult<ProviderHealth> {
        self.with_readonly_client(|client| client.query_typed_one("SELECT 1", &[]))?;
        Ok(ProviderHealth {
            healthy: true,
            detail: None,
        })
    }

    fn acquire_room_lease(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        owner_id: RoomLeaseOwnerId,
        ttl_secs: u64,
    ) -> ProviderResult<RoomLease> {
        validate_lease_ttl_secs(ttl_secs)?;
        let ttl_i64 = u64_to_i64(ttl_secs, "ttl_secs")?;
        self.with_transaction(|mut transaction| {
            lock_postgres_scope(&mut transaction, &self.sql, document_id, scope_id)?;
            if postgres_is_scope_purged(&mut transaction, &self.sql, document_id, scope_id)? {
                return Err(ProviderError::ScopePurged {
                    document_id,
                    scope_id,
                });
            }
            let doc_bytes = document_id.as_bytes().to_vec();
            let scope_bytes = scope_id.as_bytes().to_vec();
            let owner_bytes = owner_id.as_bytes().to_vec();
            let row = transaction
                .query_typed_opt(
                    &self.sql.acquire_room_lease,
                    &[
                        (&doc_bytes, Type::BYTEA),
                        (&scope_bytes, Type::BYTEA),
                        (&owner_bytes, Type::BYTEA),
                        (&ttl_i64, Type::INT8),
                    ],
                )
                .map_err(db_error)?;
            let Some(row) = row else {
                let retry_after_ms = transaction
                    .query_typed_opt(
                        &self.sql.read_room_lease_retry_after_ms,
                        &[(&doc_bytes, Type::BYTEA), (&scope_bytes, Type::BYTEA)],
                    )
                    .map_err(db_error)?
                    .and_then(|r| u64::try_from(r.get::<_, i64>(0)).ok())
                    .unwrap_or(1_000)
                    .max(1);
                return Err(ProviderError::LeaseHeld {
                    document_id,
                    scope_id,
                    retry_after_ms,
                });
            };
            let fencing_generation = i64_to_u64(row.get::<_, i64>(0), "fencing_generation")?;
            transaction.commit().map_err(db_error)?;
            Ok(RoomLease {
                owner_id,
                fencing_generation,
                ttl_secs,
            })
        })
    }

    fn renew_room_leases(
        &self,
        owner_id: RoomLeaseOwnerId,
        leases: &[(DocumentId, ScopeId, u64)],
        ttl_secs: u64,
    ) -> ProviderResult<Vec<(DocumentId, ScopeId)>> {
        if leases.is_empty() {
            return Ok(Vec::new());
        }
        validate_lease_ttl_secs(ttl_secs)?;
        let ttl_i64 = u64_to_i64(ttl_secs, "ttl_secs")?;
        let mut docs = Vec::with_capacity(leases.len());
        let mut scopes = Vec::with_capacity(leases.len());
        let mut generations = Vec::with_capacity(leases.len());
        for &(doc, scope, generation) in leases {
            docs.push(doc.as_bytes().to_vec());
            scopes.push(scope.as_bytes().to_vec());
            generations.push(u64_to_i64(generation, "fencing_generation")?);
        }
        let owner_bytes = owner_id.as_bytes().to_vec();
        let rows = self.with_transaction(|mut transaction| {
            let rows = transaction
                .query_typed(
                    &self.sql.renew_room_leases,
                    &[
                        (&docs, Type::BYTEA_ARRAY),
                        (&scopes, Type::BYTEA_ARRAY),
                        (&generations, Type::INT8_ARRAY),
                        (&owner_bytes, Type::BYTEA),
                        (&ttl_i64, Type::INT8),
                    ],
                )
                .map_err(db_error)?;
            transaction.commit().map_err(db_error)?;
            Ok(rows)
        })?;
        rows.iter()
            .map(|row| {
                let doc = DocumentId::from_bytes(fixed_16_from_db(row.get(0), "document_id")?);
                let scope = ScopeId::from_bytes(fixed_16_from_db(row.get(1), "scope_id")?);
                Ok((doc, scope))
            })
            .collect()
    }

    fn release_room_lease(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        owner_id: RoomLeaseOwnerId,
        generation: u64,
    ) -> ProviderResult<bool> {
        let gen_i64 = u64_to_i64(generation, "fencing_generation")?;
        self.with_transaction(|mut transaction| {
            lock_postgres_scope(&mut transaction, &self.sql, document_id, scope_id)?;
            let doc_bytes = document_id.as_bytes().to_vec();
            let scope_bytes = scope_id.as_bytes().to_vec();
            let owner_bytes = owner_id.as_bytes().to_vec();
            let affected = transaction
                .execute_typed(
                    &self.sql.release_room_lease,
                    &[
                        (&doc_bytes, Type::BYTEA),
                        (&scope_bytes, Type::BYTEA),
                        (&owner_bytes, Type::BYTEA),
                        (&gen_i64, Type::INT8),
                    ],
                )
                .map_err(db_error)?;
            transaction.commit().map_err(db_error)?;
            Ok(affected > 0)
        })
    }

    fn has_active_room_lease(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
    ) -> ProviderResult<bool> {
        let doc_bytes = document_id.as_bytes().to_vec();
        let scope_bytes = scope_id.as_bytes().to_vec();
        let row = self.with_readonly_client(|client| {
            client.query_typed_one(
                &self.sql.has_active_room_lease,
                &[(&doc_bytes, Type::BYTEA), (&scope_bytes, Type::BYTEA)],
            )
        })?;
        Ok(row.get::<_, bool>(0))
    }

    fn verify_room_lease(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        lease: &RoomLease,
    ) -> ProviderResult<()> {
        let doc_bytes = document_id.as_bytes().to_vec();
        let scope_bytes = scope_id.as_bytes().to_vec();
        let owner_bytes = lease.owner_id.as_bytes().to_vec();
        let gen_i64 = u64_to_i64(lease.fencing_generation, "fencing_generation")?;
        let row = self.with_readonly_client(|client| {
            client.query_typed_one(
                &self.sql.verify_room_lease,
                &[
                    (&doc_bytes, Type::BYTEA),
                    (&scope_bytes, Type::BYTEA),
                    (&owner_bytes, Type::BYTEA),
                    (&gen_i64, Type::INT8),
                ],
            )
        })?;
        if row.get::<_, bool>(0) {
            return Err(ProviderError::ScopePurged {
                document_id,
                scope_id,
            });
        }
        if !row.get::<_, bool>(1) {
            return Err(ProviderError::LeaseLost {
                document_id,
                scope_id,
                expected_generation: lease.fencing_generation,
            });
        }
        Ok(())
    }

    fn is_scope_purged(&self, document_id: DocumentId, scope_id: ScopeId) -> ProviderResult<bool> {
        let doc_bytes = document_id.as_bytes().to_vec();
        let scope_bytes = scope_id.as_bytes().to_vec();
        let row = self.with_readonly_client(|client| {
            client.query_typed_one(
                &self.sql.is_scope_purged,
                &[(&doc_bytes, Type::BYTEA), (&scope_bytes, Type::BYTEA)],
            )
        })?;
        Ok(row.get::<_, bool>(0))
    }

    fn purge_scope(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        mode: PurgeMode,
    ) -> ProviderResult<PurgeScopeOutcome> {
        self.with_transaction(|mut transaction| {
            lock_postgres_scope(&mut transaction, &self.sql, document_id, scope_id)?;
            let was_purged =
                postgres_is_scope_purged(&mut transaction, &self.sql, document_id, scope_id)?;
            let doc_bytes = document_id.as_bytes().to_vec();
            let scope_bytes = scope_id.as_bytes().to_vec();
            let params: &[(&(dyn ToSql + Sync), Type)] =
                &[(&doc_bytes, Type::BYTEA), (&scope_bytes, Type::BYTEA)];
            let deleted_changes = transaction
                .execute_typed(&self.sql.delete_changes_for_scope, params)
                .map_err(db_error)?;
            // Delete pinned checkpoints BEFORE arca_snapshots so ON DELETE RESTRICT never blocks purge_scope.
            transaction
                .execute_typed(&self.sql.delete_checkpoints_for_scope, params)
                .map_err(db_error)?;
            transaction
                .execute_typed(&self.sql.delete_latest_snapshot_for_scope, params)
                .map_err(db_error)?;
            let deleted_snapshots = transaction
                .execute_typed(&self.sql.delete_snapshots_for_scope, params)
                .map_err(db_error)?;
            transaction
                .execute_typed(&self.sql.delete_predecessor_for_scope, params)
                .map_err(db_error)?;
            transaction
                .execute_typed(&self.sql.delete_seal_for_scope, params)
                .map_err(db_error)?;
            transaction
                .execute_typed(&self.sql.delete_compaction_for_scope, params)
                .map_err(db_error)?;
            transaction
                .execute_typed(&self.sql.delete_lease_for_scope, params)
                .map_err(db_error)?;
            let deleted_client_ops = transaction
                .execute_typed(&self.sql.delete_client_ops_for_scope, params)
                .map_err(db_error)?;
            transaction
                .execute_typed(&self.sql.delete_feed_changes_for_scope, params)
                .map_err(db_error)?;
            let tombstoned = match mode {
                PurgeMode::Tombstone => {
                    transaction
                        .execute_typed(&self.sql.upsert_purged_scope, params)
                        .map_err(db_error)?;
                    true
                }
                PurgeMode::HardDelete => {
                    transaction
                        .execute_typed(&self.sql.delete_purged_scope, params)
                        .map_err(db_error)?;
                    false
                }
            };
            let already_purged = was_purged && deleted_changes == 0 && deleted_snapshots == 0;
            let emit_purge = match mode {
                PurgeMode::Tombstone => !already_purged,
                PurgeMode::HardDelete => {
                    was_purged
                        || deleted_changes > 0
                        || deleted_snapshots > 0
                        || deleted_client_ops > 0
                }
            };
            if emit_purge {
                lock_postgres_global_feed(&mut transaction, &self.sql)?;
                let mode_i16: i16 = match mode {
                    PurgeMode::Tombstone => 0,
                    PurgeMode::HardDelete => 1,
                };
                transaction
                    .execute_typed(
                        &self.sql.insert_feed_purge,
                        &[
                            (&doc_bytes, Type::BYTEA),
                            (&scope_bytes, Type::BYTEA),
                            (&mode_i16, Type::INT2),
                        ],
                    )
                    .map_err(db_error)?;
            }
            transaction.commit().map_err(db_error)?;
            Ok(PurgeScopeOutcome {
                deleted_changes,
                deleted_snapshots,
                tombstoned,
                already_purged,
            })
        })
    }

    fn compaction_state(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
    ) -> ProviderResult<ScopeCompactionState> {
        let doc_bytes = document_id.as_bytes().to_vec();
        let scope_bytes = scope_id.as_bytes().to_vec();
        let row = self.with_readonly_client(|client| {
            client.query_typed_opt(
                &self.sql.read_compaction_state,
                &[(&doc_bytes, Type::BYTEA), (&scope_bytes, Type::BYTEA)],
            )
        })?;
        match row {
            Some(row) => postgres_row_to_compaction_state(&row),
            None => Ok(ScopeCompactionState::default()),
        }
    }

    fn prune_changes_with_verifier(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        policy: PruneChangesPolicy,
        chunk_size: usize,
        verify_snapshot: &(dyn Fn(&SnapshotRecord) -> ProviderResult<()> + Sync),
    ) -> ProviderResult<PruneChangesReport> {
        if self.is_scope_purged(document_id, scope_id)? {
            return Err(ProviderError::ScopePurged {
                document_id,
                scope_id,
            });
        }
        let PruneChangesPolicy::SnapshotAge {
            min_age_secs,
            retain_tail,
        } = policy
        else {
            let compaction = self.compaction_state(document_id, scope_id)?;
            let high_water = self
                .latest_ingest_cursor(document_id, scope_id)?
                .unwrap_or(compaction.high_water_cursor);
            let remaining = self.count_remaining_changes(document_id, scope_id)?;
            return Ok(PruneChangesReport {
                pruned_rows: 0,
                pruned_through_cursor: compaction.pruned_through_cursor,
                high_water_cursor: high_water.max(compaction.high_water_cursor),
                remaining_rows: remaining,
            });
        };

        let Some(snapshot) = self.read_latest_snapshot(document_id, scope_id)? else {
            let compaction = self.compaction_state(document_id, scope_id)?;
            let high_water = self
                .latest_ingest_cursor(document_id, scope_id)?
                .unwrap_or(compaction.high_water_cursor);
            let remaining = self.count_remaining_changes(document_id, scope_id)?;
            return Ok(PruneChangesReport {
                pruned_rows: 0,
                pruned_through_cursor: compaction.pruned_through_cursor,
                high_water_cursor: high_water.max(compaction.high_water_cursor),
                remaining_rows: remaining,
            });
        };
        validate_snapshot_record(&snapshot)?;
        verify_snapshot(&snapshot)?;
        let snapshot_cursor = snapshot.ingest_cursor;
        if snapshot_cursor == 0 {
            let compaction = self.compaction_state(document_id, scope_id)?;
            let high_water = self
                .latest_ingest_cursor(document_id, scope_id)?
                .unwrap_or(compaction.high_water_cursor);
            let remaining = self.count_remaining_changes(document_id, scope_id)?;
            return Ok(PruneChangesReport {
                pruned_rows: 0,
                pruned_through_cursor: compaction.pruned_through_cursor,
                high_water_cursor: high_water.max(compaction.high_water_cursor),
                remaining_rows: remaining,
            });
        }

        // Plan safe cutoff cursor under the per-scope advisory lock using PostgreSQL `now()`.
        let (cutoff_cursor, planned_high_water) = self.with_transaction(|mut transaction| {
            lock_postgres_scope(&mut transaction, &self.sql, document_id, scope_id)?;
            if postgres_is_scope_purged(&mut transaction, &self.sql, document_id, scope_id)? {
                return Err(ProviderError::ScopePurged {
                    document_id,
                    scope_id,
                });
            }
            let current_gen =
                postgres_latest_generation(&mut transaction, &self.sql, document_id, scope_id)?;
            if current_gen.is_none_or(|g| g < snapshot.generation) {
                return Err(ProviderError::CorruptStore(
                    "covering snapshot generation disappeared before pruning".into(),
                ));
            }
            let high_water =
                postgres_latest_ingest_cursor(&mut transaction, &self.sql, document_id, scope_id)?;
            if snapshot_cursor > high_water {
                return Err(ProviderError::CorruptStore(format!(
                    "covering snapshot ingest_cursor {snapshot_cursor} exceeds provider high_water_cursor {high_water}"
                )));
            }
            let max_candidate = snapshot_cursor.min(high_water.saturating_sub(retain_tail));
            let first_unexpired = if min_age_secs == 0 || max_candidate == 0 {
                None
            } else {
                let doc_bytes = document_id.as_bytes().to_vec();
                let scope_bytes = scope_id.as_bytes().to_vec();
                let max_cand_i64 = u64_to_i64(max_candidate, "max_candidate")?;
                let min_age_i64 = u64_to_i64(min_age_secs, "min_age_secs")?;
                let row = transaction
                    .query_typed_one(
                        &self.sql.first_unexpired_cursor,
                        &[
                            (&doc_bytes, Type::BYTEA),
                            (&scope_bytes, Type::BYTEA),
                            (&max_cand_i64, Type::INT8),
                            (&min_age_i64, Type::INT8),
                        ],
                    )
                    .map_err(db_error)?;
                row.get::<_, Option<i64>>(0)
                    .map(|val| i64_to_u64(val, "ingest_cursor"))
                    .transpose()?
            };
            let cutoff = compute_prune_cutoff_cursor(
                snapshot_cursor,
                high_water,
                retain_tail,
                min_age_secs,
                0,
                first_unexpired,
            );
            Ok((cutoff, high_water))
        })?;

        let chunk = effective_prune_chunk_size(chunk_size);
        let chunk_i64 = usize_to_i64(chunk, "chunk_size")?;
        let cutoff_i64 = u64_to_i64(cutoff_cursor, "cutoff_cursor")?;
        let mut total_pruned = 0u64;
        let (final_pruned_through, final_high_water, final_remaining) = loop {
            let (deleted_in_chunk, pruned_through, high_water, remaining) =
                self.with_transaction(|mut transaction| {
                    lock_postgres_scope(&mut transaction, &self.sql, document_id, scope_id)?;
                    if postgres_is_scope_purged(&mut transaction, &self.sql, document_id, scope_id)?
                    {
                        return Err(ProviderError::ScopePurged {
                            document_id,
                            scope_id,
                        });
                    }
                    let mut compaction = postgres_read_compaction_state(
                        &mut transaction,
                        &self.sql,
                        document_id,
                        scope_id,
                    )?;
                    let current_hw = postgres_latest_ingest_cursor(
                        &mut transaction,
                        &self.sql,
                        document_id,
                        scope_id,
                    )?
                    .max(compaction.high_water_cursor)
                    .max(planned_high_water);
                    let doc_bytes = document_id.as_bytes().to_vec();
                    let scope_bytes = scope_id.as_bytes().to_vec();
                    let deleted_rows = if cutoff_cursor > 0 {
                        transaction
                            .query_typed(
                                &self.sql.delete_changes_chunk,
                                &[
                                    (&doc_bytes, Type::BYTEA),
                                    (&scope_bytes, Type::BYTEA),
                                    (&cutoff_i64, Type::INT8),
                                    (&chunk_i64, Type::INT8),
                                ],
                            )
                            .map_err(db_error)?
                    } else {
                        Vec::new()
                    };
                    let deleted_count = deleted_rows.len();
                    let mut chunk_max_cursor = compaction.pruned_through_cursor;
                    for row in &deleted_rows {
                        let actor_id =
                            ActorId::from_bytes(fixed_16_from_db(row.get(0), "actor_id")?);
                        let seq = u64_from_be_slice(
                            row.get::<_, Vec<u8>>(1).as_slice(),
                            "actor_sequence",
                        )?;
                        let cursor = i64_to_u64(row.get::<_, i64>(2), "ingest_cursor")?;
                        chunk_max_cursor = chunk_max_cursor.max(cursor);
                        let entry = compaction.pruned_actor_max.entry(actor_id).or_insert(0);
                        *entry = (*entry).max(seq);
                    }
                    let is_final_chunk = deleted_count < chunk;
                    let new_pruned_through = if is_final_chunk {
                        chunk_max_cursor.max(cutoff_cursor)
                    } else {
                        chunk_max_cursor
                    };
                    if deleted_count > 0 || new_pruned_through > compaction.pruned_through_cursor {
                        let encoded_actor_max =
                            encode_pruned_actor_max(&compaction.pruned_actor_max)?;
                        let pt_i64 = u64_to_i64(new_pruned_through, "pruned_through_cursor")?;
                        let hw_i64 = u64_to_i64(current_hw, "high_water_cursor")?;
                        transaction
                            .execute_typed(
                                &self.sql.upsert_compaction_state,
                                &[
                                    (&doc_bytes, Type::BYTEA),
                                    (&scope_bytes, Type::BYTEA),
                                    (&pt_i64, Type::INT8),
                                    (&hw_i64, Type::INT8),
                                    (&encoded_actor_max, Type::BYTEA),
                                ],
                            )
                            .map_err(db_error)?;
                    }
                    let remaining = if is_final_chunk {
                        let count_row = transaction
                            .query_typed_one(
                                &self.sql.count_remaining_changes,
                                &[(&doc_bytes, Type::BYTEA), (&scope_bytes, Type::BYTEA)],
                            )
                            .map_err(db_error)?;
                        i64_to_u64(count_row.get::<_, i64>(0), "remaining_rows")?
                    } else {
                        0
                    };
                    transaction.commit().map_err(db_error)?;
                    Ok((deleted_count, new_pruned_through, current_hw, remaining))
                })?;

            total_pruned += deleted_in_chunk as u64;
            if deleted_in_chunk < chunk {
                break (pruned_through, high_water, remaining);
            }
        };

        Ok(PruneChangesReport {
            pruned_rows: total_pruned,
            pruned_through_cursor: final_pruned_through,
            high_water_cursor: final_high_water,
            remaining_rows: final_remaining,
        })
    }

    fn create_checkpoint_fenced(
        &self,
        mut record: CheckpointRecord,
        lease: Option<&RoomLease>,
    ) -> ProviderResult<CheckpointRecord> {
        validate_checkpoint_input(&record)?;
        self.with_transaction(|mut transaction| {
            lock_postgres_scope(
                &mut transaction,
                &self.sql,
                record.document_id,
                record.scope_id,
            )?;
            let scope_state = postgres_read_scope_write_state(
                &mut transaction,
                &self.sql,
                record.document_id,
                record.scope_id,
                lease,
            )?;
            if scope_state.is_purged {
                return Err(ProviderError::ScopePurged {
                    document_id: record.document_id,
                    scope_id: record.scope_id,
                });
            }
            if let Some(expected_lease) = lease {
                if !scope_state.lease_valid {
                    return Err(ProviderError::LeaseLost {
                        document_id: record.document_id,
                        scope_id: record.scope_id,
                        expected_generation: expected_lease.fencing_generation,
                    });
                }
            }
            let doc_bytes = record.document_id.as_bytes().to_vec();
            let scope_bytes = record.scope_id.as_bytes().to_vec();
            let gen_bytes = u64_to_be_vec(record.snapshot_generation);
            let exists_row = transaction
                .query_typed_one(
                    &self.sql.snapshot_exists_by_generation,
                    &[
                        (&doc_bytes, Type::BYTEA),
                        (&scope_bytes, Type::BYTEA),
                        (&gen_bytes, Type::BYTEA),
                    ],
                )
                .map_err(db_error)?;
            if !exists_row.get::<_, bool>(0) {
                return Err(ProviderError::SnapshotNotFound {
                    document_id: record.document_id,
                    scope_id: record.scope_id,
                    generation: record.snapshot_generation,
                });
            }
            let checkpoint_bytes = record.checkpoint_id.as_bytes().to_vec();
            let state_hash_bytes = record.state_hash.as_bytes().to_vec();
            let cursor_i64 = u64_to_i64(record.ingest_cursor, "ingest_cursor")?;
            let created_at_i64 = u64_to_i64(record.created_at_unix_secs, "created_at_unix_secs")?;
            let inserted = transaction
                .query_typed_one(
                    &self.sql.insert_checkpoint,
                    &[
                        (&doc_bytes, Type::BYTEA),
                        (&scope_bytes, Type::BYTEA),
                        (&checkpoint_bytes, Type::BYTEA),
                        (&gen_bytes, Type::BYTEA),
                        (&state_hash_bytes, Type::BYTEA),
                        (&cursor_i64, Type::INT8),
                        (&record.label, Type::TEXT),
                        (&record.created_by, Type::TEXT),
                        (&created_at_i64, Type::INT8),
                    ],
                )
                .map_err(db_error)?;
            record.created_at_unix_secs = u64::try_from(inserted.get::<_, i64>(0)).unwrap_or(0);
            transaction.commit().map_err(db_error)?;
            Ok(record)
        })
    }

    fn list_checkpoints(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
    ) -> ProviderResult<Vec<CheckpointRecord>> {
        let doc_bytes = document_id.as_bytes().to_vec();
        let scope_bytes = scope_id.as_bytes().to_vec();
        let rows = self.with_readonly_client(|client| {
            client.query_typed(
                &self.sql.list_checkpoints,
                &[(&doc_bytes, Type::BYTEA), (&scope_bytes, Type::BYTEA)],
            )
        })?;
        rows.iter()
            .map(|row| postgres_row_to_checkpoint(row, document_id, scope_id))
            .collect()
    }

    fn read_checkpoint(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        checkpoint_id: CheckpointId,
    ) -> ProviderResult<Option<CheckpointRecord>> {
        let doc_bytes = document_id.as_bytes().to_vec();
        let scope_bytes = scope_id.as_bytes().to_vec();
        let ckpt_bytes = checkpoint_id.as_bytes().to_vec();
        let row = self.with_readonly_client(|client| {
            client.query_typed_opt(
                &self.sql.read_checkpoint,
                &[
                    (&doc_bytes, Type::BYTEA),
                    (&scope_bytes, Type::BYTEA),
                    (&ckpt_bytes, Type::BYTEA),
                ],
            )
        })?;
        row.map(|row| postgres_row_to_checkpoint(&row, document_id, scope_id))
            .transpose()
    }

    fn delete_checkpoint_fenced(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        checkpoint_id: CheckpointId,
        lease: Option<&RoomLease>,
    ) -> ProviderResult<bool> {
        self.with_transaction(|mut transaction| {
            lock_postgres_scope(&mut transaction, &self.sql, document_id, scope_id)?;
            let scope_state = postgres_read_scope_write_state(
                &mut transaction,
                &self.sql,
                document_id,
                scope_id,
                lease,
            )?;
            if scope_state.is_purged {
                return Err(ProviderError::ScopePurged {
                    document_id,
                    scope_id,
                });
            }
            if let Some(expected_lease) = lease {
                if !scope_state.lease_valid {
                    return Err(ProviderError::LeaseLost {
                        document_id,
                        scope_id,
                        expected_generation: expected_lease.fencing_generation,
                    });
                }
            }
            let doc_bytes = document_id.as_bytes().to_vec();
            let scope_bytes = scope_id.as_bytes().to_vec();
            let ckpt_bytes = checkpoint_id.as_bytes().to_vec();
            let deleted = transaction
                .execute_typed(
                    &self.sql.delete_checkpoint,
                    &[
                        (&doc_bytes, Type::BYTEA),
                        (&scope_bytes, Type::BYTEA),
                        (&ckpt_bytes, Type::BYTEA),
                    ],
                )
                .map_err(db_error)?;
            transaction.commit().map_err(db_error)?;
            Ok(deleted > 0)
        })
    }

    fn provider_log_id(&self) -> ProviderResult<LogId> {
        if let Some(row) = self.with_readonly_client(|client| {
            client.query_typed_opt(&self.sql.read_provider_log_id, &[])
        })? {
            return LogId::try_from_slice(row.get::<_, Vec<u8>>(0).as_slice());
        }
        let candidate = LogId::random();
        let candidate_bytes = candidate.as_bytes().to_vec();
        self.with_transaction(|mut transaction| {
            transaction
                .execute_typed(
                    &self.sql.init_provider_log_id,
                    &[(&candidate_bytes, Type::BYTEA)],
                )
                .map_err(db_error)?;
            let row = transaction
                .query_typed_one(&self.sql.read_provider_log_id, &[])
                .map_err(db_error)?;
            transaction.commit().map_err(db_error)?;
            LogId::try_from_slice(row.get::<_, Vec<u8>>(0).as_slice())
        })
    }

    fn scope_log_id(&self, document_id: DocumentId, scope_id: ScopeId) -> ProviderResult<LogId> {
        let provider_id = self.provider_log_id()?;
        let doc_bytes = document_id.as_bytes().to_vec();
        let scope_bytes = scope_id.as_bytes().to_vec();
        let row = self.with_readonly_client(|client| {
            client.query_typed_one(
                &self.sql.read_scope_last_purge_cursor,
                &[(&doc_bytes, Type::BYTEA), (&scope_bytes, Type::BYTEA)],
            )
        })?;
        let last_purge = i64_to_u64(row.get::<_, i64>(0), "last_purge_global_cursor")?;
        Ok(derive_scope_log_id(
            provider_id,
            document_id,
            scope_id,
            last_purge,
        ))
    }

    fn latest_global_feed_cursor(&self) -> ProviderResult<u64> {
        let row = self.with_readonly_client(|client| {
            client.query_typed_one(&self.sql.latest_global_feed_cursor, &[])
        })?;
        i64_to_u64(row.get::<_, i64>(0), "global_cursor")
    }

    fn load_global_feed_after_cursor(
        &self,
        cursor: Option<u64>,
        document_filter: Option<&BTreeSet<DocumentId>>,
        limit: usize,
    ) -> ProviderResult<GlobalFeedPage> {
        let provider_log_id = self.provider_log_id()?;
        let requested_cursor = cursor.unwrap_or(0);
        if limit == 0 {
            return Ok(GlobalFeedPage {
                events: Vec::new(),
                next_cursor: Some(requested_cursor),
                provider_log_id,
            });
        }
        if let Some(filter) = document_filter {
            if filter.is_empty() {
                let head = self.latest_global_feed_cursor()?;
                return Ok(GlobalFeedPage {
                    events: Vec::new(),
                    next_cursor: Some(head.max(requested_cursor)),
                    provider_log_id,
                });
            }
        }
        let cursor_i64 = u64_to_i64(requested_cursor, "global_cursor")?;
        let limit_i64 = usize_to_i64(limit, "limit")?;
        let rows = match document_filter {
            None => self.with_readonly_client(|client| {
                client.query_typed(
                    &self.sql.load_global_feed_after_cursor,
                    &[(&cursor_i64, Type::INT8), (&limit_i64, Type::INT8)],
                )
            })?,
            Some(filter) => {
                let docs: Vec<Vec<u8>> = filter.iter().map(|d| d.as_bytes().to_vec()).collect();
                self.with_readonly_client(|client| {
                    client.query_typed(
                        &self.sql.load_global_feed_filtered_after_cursor,
                        &[
                            (&cursor_i64, Type::INT8),
                            (&docs, Type::BYTEA_ARRAY),
                            (&limit_i64, Type::INT8),
                        ],
                    )
                })?
            }
        };
        let mut head_cursor = requested_cursor;
        let mut events = Vec::new();
        for row in &rows {
            head_cursor = head_cursor.max(i64_to_u64(row.get::<_, i64>(0), "head_cursor")?);
            let Some(gc_i64) = row.get::<_, Option<i64>>(1) else {
                continue;
            };
            let global_cursor = i64_to_u64(gc_i64, "global_cursor")?;
            let event_kind = row.get::<_, i16>(2);
            let document_id =
                DocumentId::from_bytes(fixed_16_from_db(row.get::<_, Vec<u8>>(3), "document_id")?);
            let scope_id =
                ScopeId::from_bytes(fixed_16_from_db(row.get::<_, Vec<u8>>(4), "scope_id")?);
            let ingest_cursor = i64_to_u64(row.get::<_, i64>(5), "ingest_cursor")?;
            let kind = match event_kind {
                0 => {
                    let change_id_raw: Option<Vec<u8>> = row.get(6);
                    let change_id = ChangeId::from_bytes(fixed_32_from_db(
                        change_id_raw.ok_or_else(|| {
                            ProviderError::CorruptStore(
                                "arca_feed_events change row missing change_id".into(),
                            )
                        })?,
                        "change_id",
                    )?);
                    let Some(canonical_bytes): Option<Vec<u8>> = row.get(7) else {
                        return Err(ProviderError::CursorPruned {
                            requested_cursor,
                            pruned_through_cursor: global_cursor,
                        });
                    };
                    GlobalFeedEventKind::Change {
                        ingest_cursor,
                        change_id,
                        canonical_bytes: Arc::from(canonical_bytes),
                    }
                }
                1 => {
                    let succ_doc_raw: Option<Vec<u8>> = row.get(8);
                    let succ_scope_raw: Option<Vec<u8>> = row.get(9);
                    let sealed_hash_raw: Option<Vec<u8>> = row.get(10);
                    let is_checkpoint_restore: bool = row.get(11);
                    let successor_document_id = DocumentId::from_bytes(fixed_16_from_db(
                        succ_doc_raw.ok_or_else(|| {
                            ProviderError::CorruptStore(
                                "arca_feed_events seal row missing successor_document_id".into(),
                            )
                        })?,
                        "successor_document_id",
                    )?);
                    let successor_scope_id = ScopeId::from_bytes(fixed_16_from_db(
                        succ_scope_raw.ok_or_else(|| {
                            ProviderError::CorruptStore(
                                "arca_feed_events seal row missing successor_scope_id".into(),
                            )
                        })?,
                        "successor_scope_id",
                    )?);
                    let sealed_state_hash = match sealed_hash_raw {
                        Some(raw) => Some(KernelStateHash::from_bytes(fixed_32_from_db(
                            raw,
                            "sealed_state_hash",
                        )?)),
                        None => None,
                    };
                    GlobalFeedEventKind::ScopeSealed {
                        sealed_ingest_cursor: ingest_cursor,
                        successor_document_id,
                        successor_scope_id,
                        sealed_state_hash,
                        is_checkpoint_restore,
                    }
                }
                2 => {
                    let mode_raw: Option<i16> = row.get(12);
                    let mode = match mode_raw {
                        Some(0) => PurgeMode::Tombstone,
                        Some(1) => PurgeMode::HardDelete,
                        other => {
                            return Err(ProviderError::CorruptStore(format!(
                                "arca_feed_events purge row invalid purge_mode {other:?}"
                            )));
                        }
                    };
                    GlobalFeedEventKind::ScopePurged { mode }
                }
                other => {
                    return Err(ProviderError::CorruptStore(format!(
                        "arca_feed_events invalid event_kind {other}"
                    )));
                }
            };
            events.push(GlobalFeedEvent {
                global_cursor,
                document_id,
                scope_id,
                kind,
            });
        }
        let next_cursor = if events.len() >= limit {
            events
                .last()
                .map(|e| e.global_cursor)
                .unwrap_or(requested_cursor)
        } else {
            head_cursor.max(requested_cursor)
        };
        Ok(GlobalFeedPage {
            events,
            next_cursor: Some(next_cursor),
            provider_log_id,
        })
    }

    fn lookup_client_operation(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        client_operation_id: &str,
    ) -> ProviderResult<Option<ClientOperationRecord>> {
        validate_client_operation_id(client_operation_id)?;
        let doc_bytes = document_id.as_bytes().to_vec();
        let scope_bytes = scope_id.as_bytes().to_vec();
        let op_id_string = client_operation_id.to_owned();
        let row = self.with_readonly_client(|client| {
            client.query_typed_opt(
                &self.sql.lookup_client_operation,
                &[
                    (&doc_bytes, Type::BYTEA),
                    (&scope_bytes, Type::BYTEA),
                    (&op_id_string, Type::TEXT),
                ],
            )
        })?;
        match row {
            None => Ok(None),
            Some(row) => {
                let ids = decode_change_id_list(row.get::<_, Vec<u8>>(0).as_slice())?;
                let cursor = i64_to_u64(row.get::<_, i64>(1), "resulting_ingest_cursor")?;
                Ok(Some(ClientOperationRecord {
                    client_operation_id: op_id_string,
                    accepted_change_ids: ids,
                    resulting_ingest_cursor: cursor,
                }))
            }
        }
    }

    fn append_validated_batch_fenced_with_op_id(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        changes: &[Arc<ChangeRecord>],
        lease: Option<&RoomLease>,
        client_operation_id: Option<&str>,
    ) -> ProviderResult<ClientOperationAppendResult> {
        let decoded = unique_stored_batch(document_id, scope_id, changes)?;
        self.append_decoded_with_op_id(document_id, scope_id, decoded, lease, client_operation_id)
    }
}

#[cfg(feature = "postgres")]
impl PostgresProvider {
    fn count_remaining_changes(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
    ) -> ProviderResult<u64> {
        let doc_bytes = document_id.as_bytes().to_vec();
        let scope_bytes = scope_id.as_bytes().to_vec();
        let row = self.with_readonly_client(|client| {
            client.query_typed_one(
                &self.sql.count_remaining_changes,
                &[(&doc_bytes, Type::BYTEA), (&scope_bytes, Type::BYTEA)],
            )
        })?;
        i64_to_u64(row.get::<_, i64>(0), "remaining_rows")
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

    fn read_snapshot_by_generation(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        generation: u64,
    ) -> ProviderResult<Option<SnapshotRecord>> {
        match self {
            Self::Memory(provider) => {
                provider.read_snapshot_by_generation(document_id, scope_id, generation)
            }
            Self::FileSystem(provider) => {
                provider.read_snapshot_by_generation(document_id, scope_id, generation)
            }
            #[cfg(feature = "postgres")]
            Self::Postgres(provider) => {
                provider.read_snapshot_by_generation(document_id, scope_id, generation)
            }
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

    fn read_seal_record(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
    ) -> ProviderResult<Option<ScopeSealRecord>> {
        match self {
            Self::Memory(provider) => provider.read_seal_record(document_id, scope_id),
            Self::FileSystem(provider) => provider.read_seal_record(document_id, scope_id),
            #[cfg(feature = "postgres")]
            Self::Postgres(provider) => provider.read_seal_record(document_id, scope_id),
        }
    }

    fn read_successor_id_map(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
    ) -> ProviderResult<Option<Vec<u8>>> {
        match self {
            Self::Memory(provider) => provider.read_successor_id_map(document_id, scope_id),
            Self::FileSystem(provider) => provider.read_successor_id_map(document_id, scope_id),
            #[cfg(feature = "postgres")]
            Self::Postgres(provider) => provider.read_successor_id_map(document_id, scope_id),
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

    fn acquire_room_lease(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        owner_id: RoomLeaseOwnerId,
        ttl_secs: u64,
    ) -> ProviderResult<RoomLease> {
        match self {
            Self::Memory(provider) => {
                provider.acquire_room_lease(document_id, scope_id, owner_id, ttl_secs)
            }
            Self::FileSystem(provider) => {
                provider.acquire_room_lease(document_id, scope_id, owner_id, ttl_secs)
            }
            #[cfg(feature = "postgres")]
            Self::Postgres(provider) => {
                provider.acquire_room_lease(document_id, scope_id, owner_id, ttl_secs)
            }
        }
    }

    fn renew_room_leases(
        &self,
        owner_id: RoomLeaseOwnerId,
        leases: &[(DocumentId, ScopeId, u64)],
        ttl_secs: u64,
    ) -> ProviderResult<Vec<(DocumentId, ScopeId)>> {
        match self {
            Self::Memory(provider) => provider.renew_room_leases(owner_id, leases, ttl_secs),
            Self::FileSystem(provider) => provider.renew_room_leases(owner_id, leases, ttl_secs),
            #[cfg(feature = "postgres")]
            Self::Postgres(provider) => provider.renew_room_leases(owner_id, leases, ttl_secs),
        }
    }

    fn release_room_lease(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        owner_id: RoomLeaseOwnerId,
        generation: u64,
    ) -> ProviderResult<bool> {
        match self {
            Self::Memory(provider) => {
                provider.release_room_lease(document_id, scope_id, owner_id, generation)
            }
            Self::FileSystem(provider) => {
                provider.release_room_lease(document_id, scope_id, owner_id, generation)
            }
            #[cfg(feature = "postgres")]
            Self::Postgres(provider) => {
                provider.release_room_lease(document_id, scope_id, owner_id, generation)
            }
        }
    }

    fn has_active_room_lease(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
    ) -> ProviderResult<bool> {
        match self {
            Self::Memory(provider) => provider.has_active_room_lease(document_id, scope_id),
            Self::FileSystem(provider) => provider.has_active_room_lease(document_id, scope_id),
            #[cfg(feature = "postgres")]
            Self::Postgres(provider) => provider.has_active_room_lease(document_id, scope_id),
        }
    }

    fn verify_room_lease(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        lease: &RoomLease,
    ) -> ProviderResult<()> {
        match self {
            Self::Memory(provider) => provider.verify_room_lease(document_id, scope_id, lease),
            Self::FileSystem(provider) => provider.verify_room_lease(document_id, scope_id, lease),
            #[cfg(feature = "postgres")]
            Self::Postgres(provider) => provider.verify_room_lease(document_id, scope_id, lease),
        }
    }

    fn append_batch_fenced(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        changes: &[Vec<u8>],
        lease: Option<&RoomLease>,
    ) -> ProviderResult<AppendReceipt> {
        match self {
            Self::Memory(provider) => {
                provider.append_batch_fenced(document_id, scope_id, changes, lease)
            }
            Self::FileSystem(provider) => {
                provider.append_batch_fenced(document_id, scope_id, changes, lease)
            }
            #[cfg(feature = "postgres")]
            Self::Postgres(provider) => {
                provider.append_batch_fenced(document_id, scope_id, changes, lease)
            }
        }
    }

    fn append_validated_batch_fenced(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        changes: &[Arc<ChangeRecord>],
        lease: Option<&RoomLease>,
    ) -> ProviderResult<AppendReceipt> {
        match self {
            Self::Memory(provider) => {
                provider.append_validated_batch_fenced(document_id, scope_id, changes, lease)
            }
            Self::FileSystem(provider) => {
                provider.append_validated_batch_fenced(document_id, scope_id, changes, lease)
            }
            #[cfg(feature = "postgres")]
            Self::Postgres(provider) => {
                provider.append_validated_batch_fenced(document_id, scope_id, changes, lease)
            }
        }
    }

    fn compare_and_swap_snapshot_fenced(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        expected_generation: u64,
        snapshot: SnapshotRecord,
        lease: Option<&RoomLease>,
    ) -> ProviderResult<bool> {
        match self {
            Self::Memory(provider) => provider.compare_and_swap_snapshot_fenced(
                document_id,
                scope_id,
                expected_generation,
                snapshot,
                lease,
            ),
            Self::FileSystem(provider) => provider.compare_and_swap_snapshot_fenced(
                document_id,
                scope_id,
                expected_generation,
                snapshot,
                lease,
            ),
            #[cfg(feature = "postgres")]
            Self::Postgres(provider) => provider.compare_and_swap_snapshot_fenced(
                document_id,
                scope_id,
                expected_generation,
                snapshot,
                lease,
            ),
        }
    }

    fn record_scope_predecessor_fenced(
        &self,
        record: ScopePredecessorRecord,
        lease: Option<&RoomLease>,
    ) -> ProviderResult<()> {
        match self {
            Self::Memory(provider) => provider.record_scope_predecessor_fenced(record, lease),
            Self::FileSystem(provider) => provider.record_scope_predecessor_fenced(record, lease),
            #[cfg(feature = "postgres")]
            Self::Postgres(provider) => provider.record_scope_predecessor_fenced(record, lease),
        }
    }

    fn seal_scope_fenced(
        &self,
        record: ScopeSealRecord,
        lease: Option<&RoomLease>,
    ) -> ProviderResult<()> {
        match self {
            Self::Memory(provider) => provider.seal_scope_fenced(record, lease),
            Self::FileSystem(provider) => provider.seal_scope_fenced(record, lease),
            #[cfg(feature = "postgres")]
            Self::Postgres(provider) => provider.seal_scope_fenced(record, lease),
        }
    }

    fn is_scope_purged(&self, document_id: DocumentId, scope_id: ScopeId) -> ProviderResult<bool> {
        match self {
            Self::Memory(provider) => provider.is_scope_purged(document_id, scope_id),
            Self::FileSystem(provider) => provider.is_scope_purged(document_id, scope_id),
            #[cfg(feature = "postgres")]
            Self::Postgres(provider) => provider.is_scope_purged(document_id, scope_id),
        }
    }

    fn purge_scope(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        mode: PurgeMode,
    ) -> ProviderResult<PurgeScopeOutcome> {
        match self {
            Self::Memory(provider) => provider.purge_scope(document_id, scope_id, mode),
            Self::FileSystem(provider) => provider.purge_scope(document_id, scope_id, mode),
            #[cfg(feature = "postgres")]
            Self::Postgres(provider) => provider.purge_scope(document_id, scope_id, mode),
        }
    }

    fn compaction_state(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
    ) -> ProviderResult<ScopeCompactionState> {
        match self {
            Self::Memory(provider) => provider.compaction_state(document_id, scope_id),
            Self::FileSystem(provider) => provider.compaction_state(document_id, scope_id),
            #[cfg(feature = "postgres")]
            Self::Postgres(provider) => provider.compaction_state(document_id, scope_id),
        }
    }

    fn prune_changes_with_verifier(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        policy: PruneChangesPolicy,
        chunk_size: usize,
        verify_snapshot: &(dyn Fn(&SnapshotRecord) -> ProviderResult<()> + Sync),
    ) -> ProviderResult<PruneChangesReport> {
        match self {
            Self::Memory(provider) => provider.prune_changes_with_verifier(
                document_id,
                scope_id,
                policy,
                chunk_size,
                verify_snapshot,
            ),
            Self::FileSystem(provider) => provider.prune_changes_with_verifier(
                document_id,
                scope_id,
                policy,
                chunk_size,
                verify_snapshot,
            ),
            #[cfg(feature = "postgres")]
            Self::Postgres(provider) => provider.prune_changes_with_verifier(
                document_id,
                scope_id,
                policy,
                chunk_size,
                verify_snapshot,
            ),
        }
    }

    fn create_checkpoint_fenced(
        &self,
        record: CheckpointRecord,
        lease: Option<&RoomLease>,
    ) -> ProviderResult<CheckpointRecord> {
        match self {
            Self::Memory(provider) => provider.create_checkpoint_fenced(record, lease),
            Self::FileSystem(provider) => provider.create_checkpoint_fenced(record, lease),
            #[cfg(feature = "postgres")]
            Self::Postgres(provider) => provider.create_checkpoint_fenced(record, lease),
        }
    }

    fn list_checkpoints(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
    ) -> ProviderResult<Vec<CheckpointRecord>> {
        match self {
            Self::Memory(provider) => provider.list_checkpoints(document_id, scope_id),
            Self::FileSystem(provider) => provider.list_checkpoints(document_id, scope_id),
            #[cfg(feature = "postgres")]
            Self::Postgres(provider) => provider.list_checkpoints(document_id, scope_id),
        }
    }

    fn read_checkpoint(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        checkpoint_id: CheckpointId,
    ) -> ProviderResult<Option<CheckpointRecord>> {
        match self {
            Self::Memory(provider) => {
                provider.read_checkpoint(document_id, scope_id, checkpoint_id)
            }
            Self::FileSystem(provider) => {
                provider.read_checkpoint(document_id, scope_id, checkpoint_id)
            }
            #[cfg(feature = "postgres")]
            Self::Postgres(provider) => {
                provider.read_checkpoint(document_id, scope_id, checkpoint_id)
            }
        }
    }

    fn delete_checkpoint_fenced(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        checkpoint_id: CheckpointId,
        lease: Option<&RoomLease>,
    ) -> ProviderResult<bool> {
        match self {
            Self::Memory(provider) => {
                provider.delete_checkpoint_fenced(document_id, scope_id, checkpoint_id, lease)
            }
            Self::FileSystem(provider) => {
                provider.delete_checkpoint_fenced(document_id, scope_id, checkpoint_id, lease)
            }
            #[cfg(feature = "postgres")]
            Self::Postgres(provider) => {
                provider.delete_checkpoint_fenced(document_id, scope_id, checkpoint_id, lease)
            }
        }
    }

    fn provider_log_id(&self) -> ProviderResult<LogId> {
        match self {
            Self::Memory(provider) => provider.provider_log_id(),
            Self::FileSystem(provider) => provider.provider_log_id(),
            #[cfg(feature = "postgres")]
            Self::Postgres(provider) => provider.provider_log_id(),
        }
    }

    fn scope_log_id(&self, document_id: DocumentId, scope_id: ScopeId) -> ProviderResult<LogId> {
        match self {
            Self::Memory(provider) => provider.scope_log_id(document_id, scope_id),
            Self::FileSystem(provider) => provider.scope_log_id(document_id, scope_id),
            #[cfg(feature = "postgres")]
            Self::Postgres(provider) => provider.scope_log_id(document_id, scope_id),
        }
    }

    fn latest_global_feed_cursor(&self) -> ProviderResult<u64> {
        match self {
            Self::Memory(provider) => provider.latest_global_feed_cursor(),
            Self::FileSystem(provider) => provider.latest_global_feed_cursor(),
            #[cfg(feature = "postgres")]
            Self::Postgres(provider) => provider.latest_global_feed_cursor(),
        }
    }

    fn load_global_feed_after_cursor(
        &self,
        cursor: Option<u64>,
        document_filter: Option<&BTreeSet<DocumentId>>,
        limit: usize,
    ) -> ProviderResult<GlobalFeedPage> {
        match self {
            Self::Memory(provider) => {
                provider.load_global_feed_after_cursor(cursor, document_filter, limit)
            }
            Self::FileSystem(provider) => {
                provider.load_global_feed_after_cursor(cursor, document_filter, limit)
            }
            #[cfg(feature = "postgres")]
            Self::Postgres(provider) => {
                provider.load_global_feed_after_cursor(cursor, document_filter, limit)
            }
        }
    }

    fn lookup_client_operation(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        client_operation_id: &str,
    ) -> ProviderResult<Option<ClientOperationRecord>> {
        match self {
            Self::Memory(provider) => {
                provider.lookup_client_operation(document_id, scope_id, client_operation_id)
            }
            Self::FileSystem(provider) => {
                provider.lookup_client_operation(document_id, scope_id, client_operation_id)
            }
            #[cfg(feature = "postgres")]
            Self::Postgres(provider) => {
                provider.lookup_client_operation(document_id, scope_id, client_operation_id)
            }
        }
    }

    fn append_validated_batch_fenced_with_op_id(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        changes: &[Arc<ChangeRecord>],
        lease: Option<&RoomLease>,
        client_operation_id: Option<&str>,
    ) -> ProviderResult<ClientOperationAppendResult> {
        match self {
            Self::Memory(provider) => provider.append_validated_batch_fenced_with_op_id(
                document_id,
                scope_id,
                changes,
                lease,
                client_operation_id,
            ),
            Self::FileSystem(provider) => provider.append_validated_batch_fenced_with_op_id(
                document_id,
                scope_id,
                changes,
                lease,
                client_operation_id,
            ),
            #[cfg(feature = "postgres")]
            Self::Postgres(provider) => provider.append_validated_batch_fenced_with_op_id(
                document_id,
                scope_id,
                changes,
                lease,
                client_operation_id,
            ),
        }
    }
}

#[cfg(feature = "postgres")]
fn lock_postgres_scope(
    client: &mut impl postgres::GenericClient,
    sql: &PostgresSql,
    document_id: DocumentId,
    scope_id: ScopeId,
) -> ProviderResult<()> {
    let key = sql.lock_scope_key(document_id, scope_id);
    client
        .query_typed_one(sql.lock_scope, &[(&key, Type::TEXT)])
        .map_err(db_error)?;
    Ok(())
}

/// Acquires the global-feed advisory transaction lock strictly AFTER any per-scope lock so
/// `arca_feed_events.global_cursor` assignment order matches PostgreSQL commit visibility order
/// with zero `BIGSERIAL` visibility gaps and zero deadlock risk.
#[cfg(feature = "postgres")]
fn lock_postgres_global_feed(
    client: &mut impl postgres::GenericClient,
    sql: &PostgresSql,
) -> ProviderResult<()> {
    let key = sql.lock_global_feed_key();
    client
        .query_typed_one(sql.lock_scope, &[(&key, Type::TEXT)])
        .map_err(db_error)?;
    Ok(())
}

#[cfg(feature = "postgres")]
struct PostgresScopeWriteState {
    max_cursor: u64,
    seal: Option<ScopeSealRecord>,
    is_purged: bool,
    pruned_actor_max: BTreeMap<ActorId, u64>,
    lease_valid: bool,
}

#[cfg(feature = "postgres")]
struct PostgresSnapshotCasState {
    latest_generation: Option<u64>,
    seal: Option<ScopeSealRecord>,
    is_purged: bool,
    lease_valid: bool,
}

#[cfg(feature = "postgres")]
fn decode_optional_seal_columns(
    row: &postgres::Row,
    start_idx: usize,
    document_id: DocumentId,
    scope_id: ScopeId,
) -> ProviderResult<Option<ScopeSealRecord>> {
    let Some(sealed_state_hash_raw) = row.get::<_, Option<Vec<u8>>>(start_idx) else {
        return Ok(None);
    };
    let sealed_heads_raw = row
        .get::<_, Option<Vec<u8>>>(start_idx + 1)
        .ok_or_else(|| {
            ProviderError::CorruptStore("PostgreSQL scope seal missing sealed_heads".into())
        })?;
    let sealed_ingest_cursor_raw =
        row.get::<_, Option<Vec<u8>>>(start_idx + 2)
            .ok_or_else(|| {
                ProviderError::CorruptStore(
                    "PostgreSQL scope seal missing sealed_ingest_cursor".into(),
                )
            })?;
    let successor_document_raw = row
        .get::<_, Option<Vec<u8>>>(start_idx + 3)
        .ok_or_else(|| {
            ProviderError::CorruptStore(
                "PostgreSQL scope seal missing successor_document_id".into(),
            )
        })?;
    let successor_scope_raw = row
        .get::<_, Option<Vec<u8>>>(start_idx + 4)
        .ok_or_else(|| {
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
    let successor_id_map = row.get::<_, Option<Vec<u8>>>(start_idx + 5);
    let restored_checkpoint_id = row.get::<_, Option<Vec<u8>>>(start_idx + 6);
    let restored_state_hash = row.get::<_, Option<Vec<u8>>>(start_idx + 7);
    let seal_reason = decode_optional_seal_reason(restored_checkpoint_id, restored_state_hash)?;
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
        successor_id_map,
        seal_reason,
    }))
}

#[cfg(feature = "postgres")]
fn decode_optional_seal_reason(
    restored_checkpoint_id: Option<Vec<u8>>,
    restored_state_hash: Option<Vec<u8>>,
) -> ProviderResult<SealReason> {
    match (restored_checkpoint_id, restored_state_hash) {
        (None, None) => Ok(SealReason::LimitOrCompaction),
        (Some(ckpt_raw), Some(hash_raw)) => Ok(SealReason::CheckpointRestore {
            checkpoint_id: CheckpointId::from_bytes(fixed_16_from_db(
                ckpt_raw,
                "restored_checkpoint_id",
            )?),
            restored_state_hash: KernelStateHash::from_bytes(fixed_32_from_db(
                hash_raw,
                "restored_state_hash",
            )?),
        }),
        _ => Err(ProviderError::CorruptStore(
            "PostgreSQL scope seal has partial restored_checkpoint_id/restored_state_hash".into(),
        )),
    }
}

/// Reads the scope's high-water cursor, seal record, purge tombstone, `pruned_actor_max` horizon,
/// and optional fenced lease validity in ONE unnamed extended-protocol round-trip (zero extra
/// RTTs). Must run in its own statement AFTER `lock_postgres_scope` so PostgreSQL `READ COMMITTED`
/// takes a fresh MVCC snapshot observing any commit that just released the advisory lock.
#[cfg(feature = "postgres")]
fn postgres_read_scope_write_state(
    client: &mut impl postgres::GenericClient,
    sql: &PostgresSql,
    document_id: DocumentId,
    scope_id: ScopeId,
    lease: Option<&RoomLease>,
) -> ProviderResult<PostgresScopeWriteState> {
    let document_bytes = document_id.as_bytes().to_vec();
    let scope_bytes = scope_id.as_bytes().to_vec();
    let row = match lease {
        Some(lease) => {
            let owner_bytes = lease.owner_id.as_bytes().to_vec();
            let gen_i64 = u64_to_i64(lease.fencing_generation, "fencing_generation")?;
            client
                .query_typed_one(
                    &sql.read_write_state_fenced,
                    &[
                        (&document_bytes, Type::BYTEA),
                        (&scope_bytes, Type::BYTEA),
                        (&owner_bytes, Type::BYTEA),
                        (&gen_i64, Type::INT8),
                    ],
                )
                .map_err(db_error)?
        }
        None => client
            .query_typed_one(
                &sql.read_write_state_unfenced,
                &[(&document_bytes, Type::BYTEA), (&scope_bytes, Type::BYTEA)],
            )
            .map_err(db_error)?,
    };
    let max_cursor = i64_to_u64(row.get::<_, i64>(0), "ingest_cursor")?;
    let seal = decode_optional_seal_columns(&row, 1, document_id, scope_id)?;
    let is_purged = row.get::<_, bool>(9);
    let pruned_actor_max = match row.get::<_, Option<Vec<u8>>>(10) {
        Some(bytes) => decode_pruned_actor_max(bytes.as_slice())?,
        None => BTreeMap::new(),
    };
    let lease_valid = row.get::<_, bool>(11);
    Ok(PostgresScopeWriteState {
        max_cursor,
        seal,
        is_purged,
        pruned_actor_max,
        lease_valid,
    })
}

#[cfg(feature = "postgres")]
fn postgres_read_snapshot_cas_state(
    client: &mut impl postgres::GenericClient,
    sql: &PostgresSql,
    document_id: DocumentId,
    scope_id: ScopeId,
    lease: Option<&RoomLease>,
) -> ProviderResult<PostgresSnapshotCasState> {
    let document_bytes = document_id.as_bytes().to_vec();
    let scope_bytes = scope_id.as_bytes().to_vec();
    let row = match lease {
        Some(lease) => {
            let owner_bytes = lease.owner_id.as_bytes().to_vec();
            let gen_i64 = u64_to_i64(lease.fencing_generation, "fencing_generation")?;
            client
                .query_typed_one(
                    &sql.read_snapshot_cas_state_fenced,
                    &[
                        (&document_bytes, Type::BYTEA),
                        (&scope_bytes, Type::BYTEA),
                        (&owner_bytes, Type::BYTEA),
                        (&gen_i64, Type::INT8),
                    ],
                )
                .map_err(db_error)?
        }
        None => client
            .query_typed_one(
                &sql.read_snapshot_cas_state_unfenced,
                &[(&document_bytes, Type::BYTEA), (&scope_bytes, Type::BYTEA)],
            )
            .map_err(db_error)?,
    };
    let latest_generation = row
        .get::<_, Option<Vec<u8>>>(0)
        .map(|raw| u64_from_be_slice(raw.as_slice(), "generation"))
        .transpose()?;
    let seal = decode_optional_seal_columns(&row, 1, document_id, scope_id)?;
    let is_purged = row.get::<_, bool>(9);
    let lease_valid = row.get::<_, bool>(10);
    Ok(PostgresSnapshotCasState {
        latest_generation,
        seal,
        is_purged,
        lease_valid,
    })
}

#[cfg(feature = "postgres")]
fn postgres_is_scope_purged(
    client: &mut impl postgres::GenericClient,
    sql: &PostgresSql,
    document_id: DocumentId,
    scope_id: ScopeId,
) -> ProviderResult<bool> {
    let row = client
        .query_typed_one(
            &sql.is_scope_purged,
            &[
                (&document_id.as_bytes().to_vec(), Type::BYTEA),
                (&scope_id.as_bytes().to_vec(), Type::BYTEA),
            ],
        )
        .map_err(db_error)?;
    Ok(row.get::<_, bool>(0))
}

#[cfg(feature = "postgres")]
fn postgres_latest_ingest_cursor(
    client: &mut impl postgres::GenericClient,
    sql: &PostgresSql,
    document_id: DocumentId,
    scope_id: ScopeId,
) -> ProviderResult<u64> {
    let row = client
        .query_typed_one(
            &sql.latest_ingest_cursor,
            &[
                (&document_id.as_bytes().to_vec(), Type::BYTEA),
                (&scope_id.as_bytes().to_vec(), Type::BYTEA),
            ],
        )
        .map_err(db_error)?;
    i64_to_u64(row.get::<_, i64>(0), "ingest_cursor")
}

#[cfg(feature = "postgres")]
fn postgres_read_compaction_state(
    client: &mut impl postgres::GenericClient,
    sql: &PostgresSql,
    document_id: DocumentId,
    scope_id: ScopeId,
) -> ProviderResult<ScopeCompactionState> {
    let row = client
        .query_typed_opt(
            &sql.read_compaction_state,
            &[
                (&document_id.as_bytes().to_vec(), Type::BYTEA),
                (&scope_id.as_bytes().to_vec(), Type::BYTEA),
            ],
        )
        .map_err(db_error)?;
    match row {
        Some(row) => postgres_row_to_compaction_state(&row),
        None => Ok(ScopeCompactionState::default()),
    }
}

#[cfg(feature = "postgres")]
fn postgres_row_to_compaction_state(row: &postgres::Row) -> ProviderResult<ScopeCompactionState> {
    let pruned_through_cursor = i64_to_u64(row.get::<_, i64>(0), "pruned_through_cursor")?;
    let high_water_cursor = i64_to_u64(row.get::<_, i64>(1), "high_water_cursor")?;
    let pruned_actor_max = decode_pruned_actor_max(row.get::<_, Vec<u8>>(2).as_slice())?;
    let pruned_at_unix_secs = u64::try_from(row.get::<_, i64>(3)).unwrap_or(0);
    Ok(ScopeCompactionState {
        pruned_through_cursor,
        high_water_cursor,
        pruned_actor_max,
        pruned_at_unix_secs,
    })
}

#[cfg(feature = "postgres")]
fn postgres_change_by_id(
    client: &mut impl postgres::GenericClient,
    sql: &PostgresSql,
    document_id: DocumentId,
    scope_id: ScopeId,
    change_id: ChangeId,
) -> ProviderResult<Option<StoredChange>> {
    client
        .query_typed_opt(
            &sql.change_by_id,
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
    sql: &PostgresSql,
    document_id: DocumentId,
    scope_id: ScopeId,
    actor_id: ActorId,
    actor_sequence: u64,
) -> ProviderResult<Option<ChangeId>> {
    client
        .query_typed_opt(
            &sql.change_by_actor_clock,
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
    sql: &PostgresSql,
    document_id: DocumentId,
    scope_id: ScopeId,
) -> ProviderResult<Option<u64>> {
    client
        .query_typed_opt(
            &sql.latest_generation,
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
    sql: &PostgresSql,
    document_id: DocumentId,
    scope_id: ScopeId,
) -> ProviderResult<Option<ScopePredecessorRecord>> {
    let Some(row) = client
        .query_typed_opt(
            &sql.read_predecessor,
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
fn decode_seal_row(
    row: &postgres::Row,
    document_id: DocumentId,
    scope_id: ScopeId,
) -> ProviderResult<ScopeSealRecord> {
    let sealed_state_hash =
        KernelStateHash::from_bytes(fixed_32_from_db(row.get(0), "sealed_state_hash")?);
    let sealed_heads = decode_heads(row.get::<_, Vec<u8>>(1).as_slice())?;
    let sealed_ingest_cursor =
        u64_from_be_slice(row.get::<_, Vec<u8>>(2).as_slice(), "sealed_ingest_cursor")?;
    let successor_document_id =
        DocumentId::from_bytes(fixed_16_from_db(row.get(3), "successor_document_id")?);
    let successor_scope_id =
        ScopeId::from_bytes(fixed_16_from_db(row.get(4), "successor_scope_id")?);
    let successor_id_map = row.get::<_, Option<Vec<u8>>>(5);
    let seal_reason = decode_optional_seal_reason(
        row.get::<_, Option<Vec<u8>>>(6),
        row.get::<_, Option<Vec<u8>>>(7),
    )?;
    if (document_id, scope_id) == (successor_document_id, successor_scope_id) {
        return Err(ProviderError::CorruptStore(
            "PostgreSQL scope seal self-links".into(),
        ));
    }
    Ok(ScopeSealRecord {
        document_id,
        scope_id,
        sealed_state_hash,
        sealed_heads,
        sealed_ingest_cursor,
        successor_document_id,
        successor_scope_id,
        successor_id_map,
        seal_reason,
    })
}

#[cfg(feature = "postgres")]
fn postgres_row_to_checkpoint(
    row: &postgres::Row,
    document_id: DocumentId,
    scope_id: ScopeId,
) -> ProviderResult<CheckpointRecord> {
    let checkpoint_id = CheckpointId::from_bytes(fixed_16_from_db(row.get(0), "checkpoint_id")?);
    let snapshot_generation =
        u64_from_be_slice(row.get::<_, Vec<u8>>(1).as_slice(), "snapshot_generation")?;
    let state_hash = KernelStateHash::from_bytes(fixed_32_from_db(row.get(2), "state_hash")?);
    let ingest_cursor = i64_to_u64(row.get::<_, i64>(3), "ingest_cursor")?;
    let label: String = row.get(4);
    let created_by: Option<String> = row.get(5);
    let created_at_unix_secs = u64::try_from(row.get::<_, i64>(6)).unwrap_or(0);
    Ok(CheckpointRecord {
        document_id,
        scope_id,
        checkpoint_id,
        snapshot_generation,
        state_hash,
        ingest_cursor,
        label,
        created_by,
        created_at_unix_secs,
    })
}

#[cfg(feature = "postgres")]
fn postgres_read_seal(
    client: &mut impl postgres::GenericClient,
    sql: &PostgresSql,
    document_id: DocumentId,
    scope_id: ScopeId,
) -> ProviderResult<Option<ScopeSealRecord>> {
    let Some(row) = client
        .query_typed_opt(
            &sql.read_seal,
            &[
                (&document_id.as_bytes().to_vec(), Type::BYTEA),
                (&scope_id.as_bytes().to_vec(), Type::BYTEA),
            ],
        )
        .map_err(db_error)?
    else {
        return Ok(None);
    };
    Ok(Some(decode_seal_row(&row, document_id, scope_id)?))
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
fn postgres_compaction_row_to_change(row: &postgres::Row) -> ProviderResult<Option<StoredChange>> {
    let Some(doc_raw) = row.get::<_, Option<Vec<u8>>>(1) else {
        return Ok(None);
    };
    let scope_raw = row.get::<_, Option<Vec<u8>>>(2).ok_or_else(|| {
        ProviderError::CorruptStore("PostgreSQL change row missing scope_id".into())
    })?;
    let change_id_raw = row.get::<_, Option<Vec<u8>>>(3).ok_or_else(|| {
        ProviderError::CorruptStore("PostgreSQL change row missing change_id".into())
    })?;
    let actor_id_raw = row.get::<_, Option<Vec<u8>>>(4).ok_or_else(|| {
        ProviderError::CorruptStore("PostgreSQL change row missing actor_id".into())
    })?;
    let actor_seq_raw = row.get::<_, Option<Vec<u8>>>(5).ok_or_else(|| {
        ProviderError::CorruptStore("PostgreSQL change row missing actor_sequence".into())
    })?;
    let canonical_raw = row.get::<_, Option<Vec<u8>>>(6).ok_or_else(|| {
        ProviderError::CorruptStore("PostgreSQL change row missing canonical_bytes".into())
    })?;
    let cursor_raw = row.get::<_, Option<i64>>(7).ok_or_else(|| {
        ProviderError::CorruptStore("PostgreSQL change row missing ingest_cursor".into())
    })?;
    Ok(Some(StoredChange {
        document_id: DocumentId::from_bytes(fixed_16_from_db(doc_raw, "document_id")?),
        scope_id: ScopeId::from_bytes(fixed_16_from_db(scope_raw, "scope_id")?),
        change_id: ChangeId::from_bytes(fixed_32_from_db(change_id_raw, "change_id")?),
        actor_id: ActorId::from_bytes(fixed_16_from_db(actor_id_raw, "actor_id")?),
        actor_sequence: u64_from_be_slice(actor_seq_raw.as_slice(), "actor_sequence")?,
        canonical_bytes: Arc::from(canonical_raw),
        ingest_cursor: i64_to_u64(cursor_raw, "ingest_cursor")?,
    }))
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
    accepted_at_secs: BTreeMap<u64, u64>,
    next_cursor: u64,
    predecessor: Option<ScopePredecessorRecord>,
    seal: Option<ScopeSealRecord>,
    lease: Option<StoredRoomLease>,
    purged: bool,
    compaction: ScopeCompactionState,
    client_ops: BTreeMap<String, ClientOperationRecord>,
    // A scope entry may exist in the map (created for lock ownership) before it
    // has been hydrated from disk. Hydration is deferred until a caller that
    // needs the in-memory index touches the scope, so pure snapshot/serialize
    // operations never pay the change-log read.
    hydrated: bool,
}

impl FileScopeState {
    fn effective_high_water(&self) -> u64 {
        self.next_cursor.max(self.compaction.high_water_cursor)
    }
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
    if cursor <= state.compaction.pruned_through_cursor {
        // Crash recovery after `compaction.meta` was persisted before `accepted.log` rewrite:
        // ignore records strictly covered by the durable compaction watermark.
        state.next_cursor = state.next_cursor.max(cursor);
        return Ok(());
    }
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
    state.purged = read_filesystem_purged(document_id, scope_id, scope_dir)?;
    state.lease = read_filesystem_lease(document_id, scope_id, scope_dir)?;
    state.compaction = read_filesystem_compaction(document_id, scope_id, scope_dir)?;
    state.client_ops = read_fs_client_ops(scope_dir)?;
    state.next_cursor = state.compaction.high_water_cursor;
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
    state.next_cursor = state.next_cursor.max(state.compaction.high_water_cursor);
    state.predecessor = read_filesystem_predecessor(document_id, scope_id, scope_dir)?;
    state.seal = read_filesystem_seal(document_id, scope_id, scope_dir)?;
    if let Some(seal) = &state.seal {
        if state.effective_high_water() != seal.sealed_ingest_cursor {
            return Err(ProviderError::CorruptStore(format!(
                "sealed scope cursor mismatch on disk: accepted.log cursor {} != seal.meta cursor {}",
                state.effective_high_water(),
                seal.sealed_ingest_cursor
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

fn parse_filesystem_snapshot_meta(
    scope_dir: &Path,
    meta_path: &Path,
) -> ProviderResult<SnapshotRecord> {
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
    Ok(record)
}

fn read_filesystem_snapshot(scope_dir: &Path) -> ProviderResult<Option<SnapshotRecord>> {
    let meta_path = snapshot_meta_path(scope_dir);
    if !meta_path.exists() {
        return Ok(None);
    }
    parse_filesystem_snapshot_meta(scope_dir, &meta_path).map(Some)
}

fn read_filesystem_snapshot_by_generation(
    scope_dir: &Path,
    generation: u64,
) -> ProviderResult<Option<SnapshotRecord>> {
    let gen_meta_path = snapshot_gen_meta_path(scope_dir, generation);
    if gen_meta_path.exists() {
        let record = parse_filesystem_snapshot_meta(scope_dir, &gen_meta_path)?;
        if record.generation != generation {
            return Err(corrupt_snapshot(0, "generation meta mismatch"));
        }
        return Ok(Some(record));
    }
    // Backwards compatibility for pre-Item-9 snapshot directories containing only `latest.meta`.
    let latest_path = snapshot_meta_path(scope_dir);
    if latest_path.exists() {
        let record = parse_filesystem_snapshot_meta(scope_dir, &latest_path)?;
        if record.generation == generation {
            return Ok(Some(record));
        }
    }
    Ok(None)
}

fn format_filesystem_snapshot_meta(snapshot: &SnapshotRecord) -> String {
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
    meta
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
    let meta = format_filesystem_snapshot_meta(snapshot);
    let gen_meta_dir = snapshot_gen_meta_dir(scope_dir);
    let created_gen_meta_dir = !gen_meta_dir.exists();
    fs::create_dir_all(&gen_meta_dir).map_err(io_error)?;
    let gen_meta_path = snapshot_gen_meta_path(scope_dir, snapshot.generation);
    let gen_meta_tmp = write_temp_file_sync(&gen_meta_path, meta.as_bytes())?;
    if let Err(error) = fs::rename(&gen_meta_tmp, &gen_meta_path) {
        let _ = fs::remove_file(&gen_meta_tmp);
        return Err(io_error(error));
    }
    sync_dir(&gen_meta_dir)?;
    sync_dir(&snapshot_dir)?;
    #[cfg(test)]
    FS_SNAPSHOT_WRITE_EVENTS.with(|events| events.borrow_mut().push("snapshot_dir_sync"));
    if created_snapshot_dir || created_gen_meta_dir {
        sync_dir(scope_dir)?;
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

fn prune_filesystem_snapshots(
    scope_dir: &Path,
    min_retained_gen: u64,
    pinned_generations: &BTreeSet<u64>,
) -> ProviderResult<()> {
    if min_retained_gen <= 1 {
        return Ok(());
    }
    let snapshot_dir = snapshots_dir(scope_dir);
    if !snapshot_dir.exists() {
        return Ok(());
    }
    let mut to_remove = Vec::new();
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
        if generation < min_retained_gen && !pinned_generations.contains(&generation) {
            to_remove.push((generation, entry.path()));
        }
    }
    if to_remove.is_empty() {
        return Ok(());
    }
    // Unlink `snapshot_meta/<gen>.meta` strictly BEFORE `snapshots/<gen>.bin` (and sync the
    // metadata directory before unlinking blobs) so a mid-prune crash never leaves a dangling
    // `.meta` pointing to a deleted `.bin`.
    let mut removed_meta_any = false;
    for (generation, _) in &to_remove {
        match fs::remove_file(snapshot_gen_meta_path(scope_dir, *generation)) {
            Ok(()) => removed_meta_any = true,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(io_error(error)),
        }
    }
    if removed_meta_any {
        let gen_meta_dir = snapshot_gen_meta_dir(scope_dir);
        if gen_meta_dir.exists() {
            sync_dir(&gen_meta_dir)?;
        }
    }
    let mut removed_any = false;
    for (_, blob_path) in to_remove {
        match fs::remove_file(blob_path) {
            Ok(()) => removed_any = true,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(io_error(error)),
        }
    }
    if removed_any {
        sync_dir(&snapshot_dir)?;
    }
    Ok(())
}

const SCOPE_PREDECESSOR_CHECKSUM_DOMAIN: &[u8] = b"collab-provider/scope-predecessor/v1";
const SCOPE_SEAL_CHECKSUM_DOMAIN: &[u8] = b"collab-provider/scope-seal/v1";
const SCOPE_SEAL_ID_MAP_CHECKSUM_DOMAIN: &[u8] = b"collab-provider/scope-seal-id-map/v1";
const SCOPE_SEAL_REASON_CHECKSUM_DOMAIN: &[u8] = b"collab-provider/scope-seal-reason/v1";
const SCOPE_CHECKPOINT_CHECKSUM_DOMAIN: &[u8] = b"collab-provider/scope-checkpoint/v1";
const SCOPE_LEASE_CHECKSUM_DOMAIN: &[u8] = b"collab-provider/scope-lease/v1";
const SCOPE_PURGED_CHECKSUM_DOMAIN: &[u8] = b"collab-provider/scope-purged/v1";
const SCOPE_COMPACTION_CHECKSUM_DOMAIN: &[u8] = b"collab-provider/scope-compaction/v1";
const PURGED_MARKER_PAYLOAD: &[u8] = b"purged_v1";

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

fn write_filesystem_seal_id_map(
    scope_dir: &Path,
    document_id: DocumentId,
    scope_id: ScopeId,
    map_bytes: &[u8],
) -> ProviderResult<()> {
    let checksum = compute_scope_meta_checksum(
        SCOPE_SEAL_ID_MAP_CHECKSUM_DOMAIN,
        document_id,
        scope_id,
        map_bytes,
    );
    let mut bytes = Vec::with_capacity(32 + map_bytes.len());
    bytes.extend_from_slice(&checksum);
    bytes.extend_from_slice(map_bytes);
    write_file_atomically(&seal_id_map_path(scope_dir), &bytes, scope_dir)
}

fn read_filesystem_seal_id_map(
    document_id: DocumentId,
    scope_id: ScopeId,
    scope_dir: &Path,
) -> ProviderResult<Option<Vec<u8>>> {
    let path = seal_id_map_path(scope_dir);
    if !path.exists() {
        return Ok(None);
    }
    let raw = fs::read(&path).map_err(io_error)?;
    if raw.len() < 32 {
        return Err(ProviderError::CorruptStore(
            "seal_id_map.bin is shorter than 32-byte checksum".into(),
        ));
    }
    let (stored_checksum, payload) = raw.split_at(32);
    let expected = compute_scope_meta_checksum(
        SCOPE_SEAL_ID_MAP_CHECKSUM_DOMAIN,
        document_id,
        scope_id,
        payload,
    );
    if stored_checksum != expected {
        return Err(ProviderError::CorruptStore(
            "seal_id_map.bin checksum mismatch".into(),
        ));
    }
    Ok(Some(payload.to_vec()))
}

fn write_filesystem_seal_reason(
    scope_dir: &Path,
    document_id: DocumentId,
    scope_id: ScopeId,
    checkpoint_id: CheckpointId,
    restored_state_hash: KernelStateHash,
) -> ProviderResult<()> {
    let mut payload = Vec::with_capacity(48);
    payload.extend_from_slice(checkpoint_id.as_bytes());
    payload.extend_from_slice(restored_state_hash.as_bytes());
    let checksum = compute_scope_meta_checksum(
        SCOPE_SEAL_REASON_CHECKSUM_DOMAIN,
        document_id,
        scope_id,
        &payload,
    );
    let mut bytes = Vec::with_capacity(80);
    bytes.extend_from_slice(&checksum);
    bytes.extend_from_slice(&payload);
    write_file_atomically(&seal_reason_path(scope_dir), &bytes, scope_dir)
}

fn read_filesystem_seal_reason(
    document_id: DocumentId,
    scope_id: ScopeId,
    scope_dir: &Path,
) -> ProviderResult<SealReason> {
    let path = seal_reason_path(scope_dir);
    if !path.exists() {
        return Ok(SealReason::LimitOrCompaction);
    }
    let raw = fs::read(&path).map_err(io_error)?;
    if raw.len() != 80 {
        return Err(ProviderError::CorruptStore(format!(
            "seal_reason.bin expected 80 bytes, got {}",
            raw.len()
        )));
    }
    let (stored_checksum, payload) = raw.split_at(32);
    let expected = compute_scope_meta_checksum(
        SCOPE_SEAL_REASON_CHECKSUM_DOMAIN,
        document_id,
        scope_id,
        payload,
    );
    if stored_checksum != expected {
        return Err(ProviderError::CorruptStore(
            "seal_reason.bin checksum mismatch".into(),
        ));
    }
    let ckpt_bytes: [u8; 16] = payload[0..16].try_into().expect("checked 48 bytes");
    let hash_bytes: [u8; 32] = payload[16..48].try_into().expect("checked 48 bytes");
    Ok(SealReason::CheckpointRestore {
        checkpoint_id: CheckpointId::from_bytes(ckpt_bytes),
        restored_state_hash: KernelStateHash::from_bytes(hash_bytes),
    })
}

fn write_filesystem_seal(scope_dir: &Path, record: &ScopeSealRecord) -> ProviderResult<()> {
    // Persist the optional successor ID map and seal reason BEFORE writing `seal.meta`, which is
    // the crash-consistent commit point for a sealed scope.
    if let Some(map_bytes) = &record.successor_id_map {
        write_filesystem_seal_id_map(scope_dir, record.document_id, record.scope_id, map_bytes)?;
    } else {
        remove_file_if_exists(&seal_id_map_path(scope_dir))?;
    }
    match record.seal_reason {
        SealReason::LimitOrCompaction => {
            remove_file_if_exists(&seal_reason_path(scope_dir))?;
        }
        SealReason::CheckpointRestore {
            checkpoint_id,
            restored_state_hash,
        } => {
            write_filesystem_seal_reason(
                scope_dir,
                record.document_id,
                record.scope_id,
                checkpoint_id,
                restored_state_hash,
            )?;
        }
    }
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
    let successor_id_map = read_filesystem_seal_id_map(document_id, scope_id, scope_dir)?;
    let seal_reason = read_filesystem_seal_reason(document_id, scope_id, scope_dir)?;
    Ok(Some(ScopeSealRecord {
        document_id,
        scope_id,
        sealed_state_hash: seal.sealed_state_hash,
        sealed_heads: seal.sealed_heads,
        sealed_ingest_cursor,
        successor_document_id: seal.successor_document_id,
        successor_scope_id: seal.successor_scope_id,
        successor_id_map,
        seal_reason,
    }))
}

fn write_filesystem_checkpoint(scope_dir: &Path, record: &CheckpointRecord) -> ProviderResult<()> {
    let ckpt_dir = checkpoints_dir(scope_dir);
    let created_ckpt_dir = !ckpt_dir.exists();
    fs::create_dir_all(&ckpt_dir).map_err(io_error)?;
    let label_bytes = record.label.as_bytes();
    let label_len = u32::try_from(label_bytes.len())
        .map_err(|_| ProviderError::InvalidChange(CollabError::InvalidRange))?;
    let mut payload = Vec::with_capacity(
        16 + 8
            + 32
            + 8
            + 8
            + 4
            + label_bytes.len()
            + 1
            + record.created_by.as_ref().map_or(0, |s| 4 + s.len()),
    );
    payload.extend_from_slice(record.checkpoint_id.as_bytes());
    payload.extend_from_slice(&record.snapshot_generation.to_be_bytes());
    payload.extend_from_slice(record.state_hash.as_bytes());
    payload.extend_from_slice(&record.ingest_cursor.to_be_bytes());
    payload.extend_from_slice(&record.created_at_unix_secs.to_be_bytes());
    payload.extend_from_slice(&label_len.to_be_bytes());
    payload.extend_from_slice(label_bytes);
    match &record.created_by {
        Some(author) => {
            let author_bytes = author.as_bytes();
            let author_len = u32::try_from(author_bytes.len())
                .map_err(|_| ProviderError::InvalidChange(CollabError::InvalidRange))?;
            payload.push(1);
            payload.extend_from_slice(&author_len.to_be_bytes());
            payload.extend_from_slice(author_bytes);
        }
        None => payload.push(0),
    }
    let checksum = compute_scope_meta_checksum(
        SCOPE_CHECKPOINT_CHECKSUM_DOMAIN,
        record.document_id,
        record.scope_id,
        &payload,
    );
    let mut bytes = Vec::with_capacity(32 + payload.len());
    bytes.extend_from_slice(&checksum);
    bytes.extend_from_slice(&payload);
    let path = checkpoint_meta_path(scope_dir, record.checkpoint_id);
    let tmp = write_temp_file_sync(&path, &bytes)?;
    if let Err(error) = fs::rename(&tmp, &path) {
        let _ = fs::remove_file(&tmp);
        return Err(io_error(error));
    }
    sync_dir(&ckpt_dir)?;
    if created_ckpt_dir {
        sync_dir(scope_dir)?;
    }
    Ok(())
}

fn parse_filesystem_checkpoint_bytes(
    document_id: DocumentId,
    scope_id: ScopeId,
    raw: &[u8],
) -> ProviderResult<CheckpointRecord> {
    if raw.len() < 32 + 77 {
        return Err(ProviderError::CorruptStore(
            "checkpoint metadata file is truncated".into(),
        ));
    }
    let (stored_checksum, payload) = raw.split_at(32);
    let expected = compute_scope_meta_checksum(
        SCOPE_CHECKPOINT_CHECKSUM_DOMAIN,
        document_id,
        scope_id,
        payload,
    );
    if stored_checksum != expected {
        return Err(ProviderError::CorruptStore(
            "checkpoint metadata checksum mismatch".into(),
        ));
    }
    let checkpoint_id = CheckpointId::from_bytes(payload[0..16].try_into().expect("checked"));
    let snapshot_generation = u64::from_be_bytes(payload[16..24].try_into().expect("checked"));
    let state_hash = KernelStateHash::from_bytes(payload[24..56].try_into().expect("checked"));
    let ingest_cursor = u64::from_be_bytes(payload[56..64].try_into().expect("checked"));
    let created_at_unix_secs = u64::from_be_bytes(payload[64..72].try_into().expect("checked"));
    let label_len = u32::from_be_bytes(payload[72..76].try_into().expect("checked")) as usize;
    let mut pos = 76usize;
    if payload.len() < pos + label_len + 1 {
        return Err(ProviderError::CorruptStore(
            "checkpoint metadata label length out of bounds".into(),
        ));
    }
    let label = std::str::from_utf8(&payload[pos..pos + label_len])
        .map_err(|_| ProviderError::CorruptStore("checkpoint label is not valid utf-8".into()))?
        .to_owned();
    pos += label_len;
    let has_created_by = payload[pos];
    pos += 1;
    let created_by = match has_created_by {
        0 => {
            if pos != payload.len() {
                return Err(ProviderError::CorruptStore(
                    "checkpoint metadata has trailing bytes".into(),
                ));
            }
            None
        }
        1 => {
            if payload.len() < pos + 4 {
                return Err(ProviderError::CorruptStore(
                    "checkpoint metadata created_by length truncated".into(),
                ));
            }
            let author_len =
                u32::from_be_bytes(payload[pos..pos + 4].try_into().expect("checked")) as usize;
            pos += 4;
            if payload.len() != pos + author_len {
                return Err(ProviderError::CorruptStore(
                    "checkpoint metadata created_by length mismatch".into(),
                ));
            }
            let author = std::str::from_utf8(&payload[pos..pos + author_len])
                .map_err(|_| {
                    ProviderError::CorruptStore("checkpoint created_by is not valid utf-8".into())
                })?
                .to_owned();
            Some(author)
        }
        _ => {
            return Err(ProviderError::CorruptStore(
                "checkpoint metadata has invalid created_by tag".into(),
            ));
        }
    };
    Ok(CheckpointRecord {
        document_id,
        scope_id,
        checkpoint_id,
        snapshot_generation,
        state_hash,
        ingest_cursor,
        label,
        created_by,
        created_at_unix_secs,
    })
}

fn read_filesystem_checkpoint(
    document_id: DocumentId,
    scope_id: ScopeId,
    scope_dir: &Path,
    checkpoint_id: CheckpointId,
) -> ProviderResult<Option<CheckpointRecord>> {
    let path = checkpoint_meta_path(scope_dir, checkpoint_id);
    if !path.exists() {
        return Ok(None);
    }
    let raw = fs::read(&path).map_err(io_error)?;
    let record = parse_filesystem_checkpoint_bytes(document_id, scope_id, &raw)?;
    if record.checkpoint_id != checkpoint_id {
        return Err(ProviderError::CorruptStore(
            "checkpoint metadata file id mismatch".into(),
        ));
    }
    Ok(Some(record))
}

fn read_filesystem_checkpoints(
    document_id: DocumentId,
    scope_id: ScopeId,
    scope_dir: &Path,
) -> ProviderResult<Vec<CheckpointRecord>> {
    let dir = checkpoints_dir(scope_dir);
    if !dir.exists() {
        return Ok(Vec::new());
    }
    let mut records = Vec::new();
    for entry in fs::read_dir(&dir).map_err(io_error)? {
        let entry = entry.map_err(io_error)?;
        let file_name = entry.file_name();
        let Some(name) = file_name.to_str() else {
            continue;
        };
        let Some(stem) = name.strip_suffix(".meta") else {
            continue;
        };
        let Ok(expected_id) = CheckpointId::from_hex(stem) else {
            continue;
        };
        let raw = fs::read(entry.path()).map_err(io_error)?;
        let record = parse_filesystem_checkpoint_bytes(document_id, scope_id, &raw)?;
        if record.checkpoint_id != expected_id {
            return Err(ProviderError::CorruptStore(
                "checkpoint metadata file id mismatch".into(),
            ));
        }
        records.push(record);
    }
    records.sort_by(|a, b| {
        a.snapshot_generation
            .cmp(&b.snapshot_generation)
            .then_with(|| a.checkpoint_id.cmp(&b.checkpoint_id))
    });
    Ok(records)
}

fn read_filesystem_pinned_generations(
    document_id: DocumentId,
    scope_id: ScopeId,
    scope_dir: &Path,
) -> ProviderResult<BTreeSet<u64>> {
    Ok(
        read_filesystem_checkpoints(document_id, scope_id, scope_dir)?
            .into_iter()
            .map(|record| record.snapshot_generation)
            .collect(),
    )
}

fn write_filesystem_lease(
    scope_dir: &Path,
    document_id: DocumentId,
    scope_id: ScopeId,
    lease: &StoredRoomLease,
) -> ProviderResult<()> {
    let mut payload = Vec::with_capacity(40);
    payload.extend_from_slice(lease.owner_id.as_bytes());
    payload.extend_from_slice(&lease.fencing_generation.to_be_bytes());
    payload.extend_from_slice(&lease.leased_until_nanos.to_be_bytes());
    let checksum =
        compute_scope_meta_checksum(SCOPE_LEASE_CHECKSUM_DOMAIN, document_id, scope_id, &payload);
    let mut bytes = Vec::with_capacity(72);
    bytes.extend_from_slice(&checksum);
    bytes.extend_from_slice(&payload);
    write_file_atomically(&lease_meta_path(scope_dir), &bytes, scope_dir)
}

fn read_filesystem_lease(
    document_id: DocumentId,
    scope_id: ScopeId,
    scope_dir: &Path,
) -> ProviderResult<Option<StoredRoomLease>> {
    let path = lease_meta_path(scope_dir);
    if !path.exists() {
        return Ok(None);
    }
    let raw = fs::read(&path).map_err(io_error)?;
    if raw.len() != 72 {
        return Err(ProviderError::CorruptStore(format!(
            "lease.meta expected 72 bytes, got {}",
            raw.len()
        )));
    }
    let (stored_checksum, payload) = raw.split_at(32);
    let expected =
        compute_scope_meta_checksum(SCOPE_LEASE_CHECKSUM_DOMAIN, document_id, scope_id, payload);
    if stored_checksum != expected {
        return Err(ProviderError::CorruptStore(
            "lease.meta checksum mismatch".into(),
        ));
    }
    let owner_bytes: [u8; 16] = payload[0..16].try_into().expect("checked 40 bytes");
    let gen_bytes: [u8; 8] = payload[16..24].try_into().expect("checked 40 bytes");
    let until_bytes: [u8; 16] = payload[24..40].try_into().expect("checked 40 bytes");
    let fencing_generation = u64::from_be_bytes(gen_bytes);
    if fencing_generation == 0 {
        return Err(ProviderError::CorruptStore(
            "lease.meta has zero fencing_generation".into(),
        ));
    }
    Ok(Some(StoredRoomLease {
        owner_id: RoomLeaseOwnerId::from_bytes(owner_bytes),
        fencing_generation,
        leased_until_nanos: i128::from_be_bytes(until_bytes),
    }))
}

fn write_filesystem_purged(
    scope_dir: &Path,
    document_id: DocumentId,
    scope_id: ScopeId,
) -> ProviderResult<()> {
    let checksum = compute_scope_meta_checksum(
        SCOPE_PURGED_CHECKSUM_DOMAIN,
        document_id,
        scope_id,
        PURGED_MARKER_PAYLOAD,
    );
    let mut bytes = Vec::with_capacity(32 + PURGED_MARKER_PAYLOAD.len());
    bytes.extend_from_slice(&checksum);
    bytes.extend_from_slice(PURGED_MARKER_PAYLOAD);
    write_file_atomically(&purged_meta_path(scope_dir), &bytes, scope_dir)
}

fn read_filesystem_purged(
    document_id: DocumentId,
    scope_id: ScopeId,
    scope_dir: &Path,
) -> ProviderResult<bool> {
    let path = purged_meta_path(scope_dir);
    if !path.exists() {
        return Ok(false);
    }
    let raw = fs::read(&path).map_err(io_error)?;
    if raw.len() != 32 + PURGED_MARKER_PAYLOAD.len() {
        return Err(ProviderError::CorruptStore(
            "purged.meta has invalid length".into(),
        ));
    }
    let (stored_checksum, payload) = raw.split_at(32);
    if payload != PURGED_MARKER_PAYLOAD {
        return Err(ProviderError::CorruptStore(
            "purged.meta has invalid marker payload".into(),
        ));
    }
    let expected =
        compute_scope_meta_checksum(SCOPE_PURGED_CHECKSUM_DOMAIN, document_id, scope_id, payload);
    if stored_checksum != expected {
        return Err(ProviderError::CorruptStore(
            "purged.meta checksum mismatch".into(),
        ));
    }
    Ok(true)
}

fn write_filesystem_compaction(
    scope_dir: &Path,
    document_id: DocumentId,
    scope_id: ScopeId,
    compaction: &ScopeCompactionState,
) -> ProviderResult<()> {
    let actor_max_bytes = encode_pruned_actor_max(&compaction.pruned_actor_max)?;
    let mut payload = Vec::with_capacity(24 + actor_max_bytes.len());
    payload.extend_from_slice(&compaction.pruned_through_cursor.to_be_bytes());
    payload.extend_from_slice(&compaction.high_water_cursor.to_be_bytes());
    payload.extend_from_slice(&compaction.pruned_at_unix_secs.to_be_bytes());
    payload.extend_from_slice(&actor_max_bytes);
    let checksum = compute_scope_meta_checksum(
        SCOPE_COMPACTION_CHECKSUM_DOMAIN,
        document_id,
        scope_id,
        &payload,
    );
    let mut bytes = Vec::with_capacity(32 + payload.len());
    bytes.extend_from_slice(&checksum);
    bytes.extend_from_slice(&payload);
    write_file_atomically(&compaction_meta_path(scope_dir), &bytes, scope_dir)
}

fn read_filesystem_compaction(
    document_id: DocumentId,
    scope_id: ScopeId,
    scope_dir: &Path,
) -> ProviderResult<ScopeCompactionState> {
    let path = compaction_meta_path(scope_dir);
    if !path.exists() {
        return Ok(ScopeCompactionState::default());
    }
    let raw = fs::read(&path).map_err(io_error)?;
    if raw.len() < 32 + 24 {
        return Err(ProviderError::CorruptStore(
            "compaction.meta is shorter than header".into(),
        ));
    }
    let (stored_checksum, payload) = raw.split_at(32);
    let expected = compute_scope_meta_checksum(
        SCOPE_COMPACTION_CHECKSUM_DOMAIN,
        document_id,
        scope_id,
        payload,
    );
    if stored_checksum != expected {
        return Err(ProviderError::CorruptStore(
            "compaction.meta checksum mismatch".into(),
        ));
    }
    let pruned_through_cursor = u64::from_be_bytes(payload[0..8].try_into().expect("checked"));
    let high_water_cursor = u64::from_be_bytes(payload[8..16].try_into().expect("checked"));
    let pruned_at_unix_secs = u64::from_be_bytes(payload[16..24].try_into().expect("checked"));
    let pruned_actor_max = decode_pruned_actor_max(&payload[24..])?;
    Ok(ScopeCompactionState {
        pruned_through_cursor,
        high_water_cursor,
        pruned_actor_max,
        pruned_at_unix_secs,
    })
}

fn rewrite_filesystem_scope_log(
    scope_dir: &Path,
    entries: &[(u64, ChangeId, ActorId, u64)],
) -> ProviderResult<()> {
    let mut lines = String::new();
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
    write_file_atomically(&scope_log_path(scope_dir), lines.as_bytes(), scope_dir)
}

fn count_bin_files(dir: &Path) -> ProviderResult<u64> {
    if !dir.exists() {
        return Ok(0);
    }
    let mut count = 0u64;
    for entry in fs::read_dir(dir).map_err(io_error)? {
        let entry = entry.map_err(io_error)?;
        if entry
            .file_name()
            .to_str()
            .is_some_and(|name| name.ends_with(".bin"))
        {
            count += 1;
        }
    }
    Ok(count)
}

fn remove_file_if_exists(path: &Path) -> ProviderResult<()> {
    match fs::remove_file(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(io_error(error)),
    }
}

fn remove_dir_if_exists(path: &Path) -> ProviderResult<()> {
    match fs::remove_dir_all(path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(io_error(error)),
    }
}

fn load_fs_provider_log_id_lazy(root: &Path) -> ProviderResult<(LogId, bool)> {
    let path = root.join(ROOT_LOG_ID_FILE_NAME);
    if path.exists() {
        let bytes = fs::read(&path).map_err(io_error)?;
        return Ok((LogId::try_from_slice(&bytes)?, true));
    }
    Ok((LogId::random(), false))
}

fn encode_hex_str(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

fn decode_hex_bytes(hex: &str) -> ProviderResult<Vec<u8>> {
    if !hex.len().is_multiple_of(2) {
        return Err(ProviderError::CorruptStore("odd-length hex string".into()));
    }
    let raw = hex.as_bytes();
    let mut out = Vec::with_capacity(raw.len() / 2);
    for i in 0..raw.len() / 2 {
        let hi = decode_hex_nibble(raw[i * 2])
            .ok_or_else(|| ProviderError::CorruptStore("invalid hex nibble".into()))?;
        let lo = decode_hex_nibble(raw[i * 2 + 1])
            .ok_or_else(|| ProviderError::CorruptStore("invalid hex nibble".into()))?;
        out.push((hi << 4) | lo);
    }
    Ok(out)
}

fn append_fs_global_feed_entries(
    root: &Path,
    entries: &[StoredGlobalFeedEntry],
) -> ProviderResult<()> {
    if entries.is_empty() {
        return Ok(());
    }
    let mut lines = String::new();
    for entry in entries {
        match &entry.kind {
            StoredGlobalFeedKind::Change {
                ingest_cursor,
                change_id,
            } => {
                lines.push_str(&format!(
                    "C\t{}\t{}\t{}\t{}\t{}\n",
                    entry.global_cursor,
                    entry.document_id.to_hex(),
                    entry.scope_id.to_hex(),
                    ingest_cursor,
                    change_id.to_hex(),
                ));
            }
            StoredGlobalFeedKind::ScopeSealed {
                sealed_ingest_cursor,
                successor_document_id,
                successor_scope_id,
                sealed_state_hash,
                is_checkpoint_restore,
            } => {
                let hash_hex = sealed_state_hash
                    .map(|h| h.to_hex())
                    .unwrap_or_else(|| "-".to_owned());
                lines.push_str(&format!(
                    "S\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\n",
                    entry.global_cursor,
                    entry.document_id.to_hex(),
                    entry.scope_id.to_hex(),
                    sealed_ingest_cursor,
                    successor_document_id.to_hex(),
                    successor_scope_id.to_hex(),
                    hash_hex,
                    u8::from(*is_checkpoint_restore),
                ));
            }
            StoredGlobalFeedKind::ScopePurged { mode } => {
                let mode_code = match mode {
                    PurgeMode::Tombstone => 0u8,
                    PurgeMode::HardDelete => 1u8,
                };
                lines.push_str(&format!(
                    "P\t{}\t{}\t{}\t{}\n",
                    entry.global_cursor,
                    entry.document_id.to_hex(),
                    entry.scope_id.to_hex(),
                    mode_code,
                ));
            }
        }
    }
    let path = root.join(ROOT_GLOBAL_FEED_FILE_NAME);
    let created = !path.exists();
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .map_err(io_error)?;
    file.write_all(lines.as_bytes()).map_err(io_error)?;
    file.sync_all().map_err(io_error)?;
    if created {
        sync_dir(root)?;
    }
    Ok(())
}

fn read_fs_global_feed(root: &Path) -> ProviderResult<GlobalFeedLog> {
    let path = root.join(ROOT_GLOBAL_FEED_FILE_NAME);
    let mut log = GlobalFeedLog::default();
    if !path.exists() {
        return Ok(log);
    }
    let raw = fs::read(&path).map_err(io_error)?;
    let committed_len = match raw.iter().rposition(|&b| b == b'\n') {
        Some(pos) => pos + 1,
        None => 0,
    };
    let text = std::str::from_utf8(&raw[..committed_len])
        .map_err(|_| ProviderError::CorruptStore("global feed log invalid UTF-8".into()))?;
    for raw_line in text.lines() {
        if raw_line.is_empty() {
            continue;
        }
        let parts: Vec<&str> = raw_line.split('\t').collect();
        match parts.first().copied() {
            Some("C") if parts.len() == 6 => {
                let global_cursor = parts[1].parse::<u64>().map_err(|_| {
                    ProviderError::CorruptStore("invalid global feed cursor".into())
                })?;
                let document_id = DocumentId::from_hex(parts[2])?;
                let scope_id = ScopeId::from_hex(parts[3])?;
                let ingest_cursor = parts[4].parse::<u64>().map_err(|_| {
                    ProviderError::CorruptStore("invalid global feed ingest_cursor".into())
                })?;
                let change_id = ChangeId::from_hex(parts[5])?;
                log.next_cursor = log.next_cursor.max(global_cursor);
                log.entries.push(StoredGlobalFeedEntry {
                    global_cursor,
                    document_id,
                    scope_id,
                    kind: StoredGlobalFeedKind::Change {
                        ingest_cursor,
                        change_id,
                    },
                });
            }
            Some("S") if parts.len() == 9 => {
                let global_cursor = parts[1].parse::<u64>().map_err(|_| {
                    ProviderError::CorruptStore("invalid global feed cursor".into())
                })?;
                let document_id = DocumentId::from_hex(parts[2])?;
                let scope_id = ScopeId::from_hex(parts[3])?;
                let sealed_ingest_cursor = parts[4].parse::<u64>().map_err(|_| {
                    ProviderError::CorruptStore("invalid global feed seal cursor".into())
                })?;
                let successor_document_id = DocumentId::from_hex(parts[5])?;
                let successor_scope_id = ScopeId::from_hex(parts[6])?;
                let sealed_state_hash = if parts[7] == "-" {
                    None
                } else {
                    Some(KernelStateHash::from_hex(parts[7])?)
                };
                let is_checkpoint_restore = parts[8] == "1";
                log.next_cursor = log.next_cursor.max(global_cursor);
                log.entries.push(StoredGlobalFeedEntry {
                    global_cursor,
                    document_id,
                    scope_id,
                    kind: StoredGlobalFeedKind::ScopeSealed {
                        sealed_ingest_cursor,
                        successor_document_id,
                        successor_scope_id,
                        sealed_state_hash,
                        is_checkpoint_restore,
                    },
                });
            }
            Some("P") if parts.len() == 5 => {
                let global_cursor = parts[1].parse::<u64>().map_err(|_| {
                    ProviderError::CorruptStore("invalid global feed cursor".into())
                })?;
                let document_id = DocumentId::from_hex(parts[2])?;
                let scope_id = ScopeId::from_hex(parts[3])?;
                let mode = match parts[4] {
                    "0" => PurgeMode::Tombstone,
                    "1" => PurgeMode::HardDelete,
                    _ => {
                        return Err(ProviderError::CorruptStore(
                            "invalid global feed purge mode".into(),
                        ))
                    }
                };
                log.entries.retain(|e| {
                    !(e.document_id == document_id
                        && e.scope_id == scope_id
                        && matches!(e.kind, StoredGlobalFeedKind::Change { .. }))
                });
                log.next_cursor = log.next_cursor.max(global_cursor);
                log.last_purge_cursor.insert(
                    ScopeKey {
                        document_id,
                        scope_id,
                    },
                    global_cursor,
                );
                log.entries.push(StoredGlobalFeedEntry {
                    global_cursor,
                    document_id,
                    scope_id,
                    kind: StoredGlobalFeedKind::ScopePurged { mode },
                });
            }
            _ => {
                return Err(ProviderError::CorruptStore(
                    "malformed line in global feed log".into(),
                ));
            }
        }
    }
    if !log.entries.is_sorted_by_key(|entry| entry.global_cursor) {
        return Err(ProviderError::CorruptStore(
            "global feed cursors are out of order".into(),
        ));
    }
    Ok(log)
}

fn append_fs_client_op(scope_dir: &Path, record: &ClientOperationRecord) -> ProviderResult<()> {
    let op_hex = encode_hex_str(record.client_operation_id.as_bytes());
    let ids_hex = record
        .accepted_change_ids
        .iter()
        .map(|id| id.to_hex())
        .collect::<Vec<_>>()
        .join(",");
    let line = format!("{op_hex}\t{}\t{ids_hex}\n", record.resulting_ingest_cursor);
    let path = scope_dir.join(SCOPE_CLIENT_OPS_FILE_NAME);
    let created = !path.exists();
    let mut file = OpenOptions::new()
        .create(true)
        .append(true)
        .open(&path)
        .map_err(io_error)?;
    file.write_all(line.as_bytes()).map_err(io_error)?;
    file.sync_all().map_err(io_error)?;
    if created {
        sync_dir(scope_dir)?;
    }
    Ok(())
}

fn read_fs_client_ops(scope_dir: &Path) -> ProviderResult<BTreeMap<String, ClientOperationRecord>> {
    let path = scope_dir.join(SCOPE_CLIENT_OPS_FILE_NAME);
    let mut out = BTreeMap::new();
    if !path.exists() {
        return Ok(out);
    }
    let raw = fs::read(&path).map_err(io_error)?;
    let committed_len = match raw.iter().rposition(|&b| b == b'\n') {
        Some(pos) => pos + 1,
        None => 0,
    };
    let text = std::str::from_utf8(&raw[..committed_len])
        .map_err(|_| ProviderError::CorruptStore("client-ops.log invalid UTF-8".into()))?;
    for line in text.lines() {
        if line.is_empty() {
            continue;
        }
        let parts: Vec<&str> = line.split('\t').collect();
        if parts.len() != 3 {
            return Err(ProviderError::CorruptStore(
                "malformed line in client-ops.log".into(),
            ));
        }
        let op_bytes = decode_hex_bytes(parts[0])?;
        let client_operation_id = String::from_utf8(op_bytes)
            .map_err(|_| ProviderError::CorruptStore("client_operation_id invalid UTF-8".into()))?;
        let resulting_ingest_cursor = parts[1]
            .parse::<u64>()
            .map_err(|_| ProviderError::CorruptStore("client-ops.log invalid cursor".into()))?;
        let mut accepted_change_ids = Vec::new();
        if !parts[2].is_empty() {
            for hex in parts[2].split(',') {
                accepted_change_ids.push(ChangeId::from_hex(hex)?);
            }
        }
        out.insert(
            client_operation_id.clone(),
            ClientOperationRecord {
                client_operation_id,
                accepted_change_ids,
                resulting_ingest_cursor,
            },
        );
    }
    Ok(out)
}

fn file_mtime_unix_secs(path: &Path) -> Option<u64> {
    fs::metadata(path)
        .ok()?
        .modified()
        .ok()?
        .duration_since(UNIX_EPOCH)
        .ok()
        .map(|duration| duration.as_secs())
}

fn scope_dir_has_durable_state(scope_dir: &Path) -> bool {
    if purged_meta_path(scope_dir).exists() {
        return false;
    }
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

fn checkpoints_dir(scope_dir: &Path) -> PathBuf {
    scope_dir.join("checkpoints")
}

fn checkpoint_meta_path(scope_dir: &Path, checkpoint_id: CheckpointId) -> PathBuf {
    checkpoints_dir(scope_dir).join(format!("{}.meta", checkpoint_id.to_hex()))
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

fn seal_id_map_path(scope_dir: &Path) -> PathBuf {
    scope_dir.join("seal_id_map.bin")
}

fn seal_reason_path(scope_dir: &Path) -> PathBuf {
    scope_dir.join("seal_reason.bin")
}

fn lease_meta_path(scope_dir: &Path) -> PathBuf {
    scope_dir.join("lease.meta")
}

fn purged_meta_path(scope_dir: &Path) -> PathBuf {
    scope_dir.join("purged.meta")
}

fn compaction_meta_path(scope_dir: &Path) -> PathBuf {
    scope_dir.join("compaction.meta")
}

fn change_file_path(scope_dir: &Path, change_id: ChangeId) -> PathBuf {
    changes_dir(scope_dir).join(format!("{}.bin", change_id.to_hex()))
}

fn snapshot_gen_meta_dir(scope_dir: &Path) -> PathBuf {
    scope_dir.join("snapshot_meta")
}

fn snapshot_blob_path(scope_dir: &Path, generation: u64) -> PathBuf {
    snapshots_dir(scope_dir).join(format!("{generation}.bin"))
}

fn snapshot_gen_meta_path(scope_dir: &Path, generation: u64) -> PathBuf {
    snapshot_gen_meta_dir(scope_dir).join(format!("{generation}.meta"))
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
        let schema = PostgresProvider::schema_sql(None);
        assert_eq!(schema, POSTGRES_SCHEMA);
        assert!(schema.contains("PRIMARY KEY (document_id, scope_id, change_id)"));
        assert!(schema.contains("UNIQUE (document_id, scope_id, actor_id, actor_sequence)"));
        assert!(schema.contains("UNIQUE (document_id, scope_id, ingest_cursor)"));
        assert!(schema.contains("arca_latest_snapshots"));
        assert!(schema.contains("arca_purged_scopes"));
        assert!(schema.contains("arca_scope_compaction"));
        assert!(schema.contains("arca_room_leases"));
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
                let snap = state.snapshots.values_mut().next_back().unwrap();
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
        lock_postgres_scope(&mut transaction, &provider.sql, document_id, held_scope).unwrap();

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
            successor_id_map: None,
            seal_reason: SealReason::default(),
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
        let ddl = PostgresProvider::schema_sql(None);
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
        type MockPgSealRow = (
            Vec<u8>,
            Vec<u8>,
            Vec<u8>,
            Vec<u8>,
            Vec<u8>,
            Option<Vec<u8>>,
            Option<Vec<u8>>,
            Option<Vec<u8>>,
        );
        type MockPgScopeKey = (Vec<u8>, Vec<u8>);
        type MockPgCompactionRow = (i64, i64, Vec<u8>);

        #[derive(Debug, Clone)]
        struct MockPgLease {
            owner_id: Vec<u8>,
            fencing_generation: i64,
            active: bool,
        }

        #[derive(Debug, Default)]
        struct MockPgState {
            next_cursor: i64,
            changes: Vec<MockPgChangeRow>,
            sealed: Option<MockPgSealRow>,
            purged_scopes: BTreeSet<MockPgScopeKey>,
            leases: BTreeMap<MockPgScopeKey, MockPgLease>,
            compaction: BTreeMap<MockPgScopeKey, MockPgCompactionRow>,
            lock_keys: Vec<String>,
            in_tx: bool,
            tx_snapshot_changes: Option<Vec<MockPgChangeRow>>,
            drop_next_on_query: bool,
            drop_once_on_query: bool,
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

            const OID_BOOL: u32 = 16;
            const OID_BYTEA: u32 = 17;
            const OID_INT8: u32 = 20;
            const OID_INT4: u32 = 23;
            const OID_TEXT: u32 = 25;
            const OID_BYTEA_ARRAY: u32 = 1001;
            const OID_INT8_ARRAY: u32 = 1016;
            const OID_VOID: u32 = 2278;

            fn decode_pg_bytea_array(raw: &[u8]) -> Vec<Vec<u8>> {
                if raw.len() < 20 {
                    return Vec::new();
                }
                let count = u32::from_be_bytes([raw[12], raw[13], raw[14], raw[15]]) as usize;
                let mut pos = 20usize;
                let mut out = Vec::with_capacity(count);
                for _ in 0..count {
                    let len =
                        i32::from_be_bytes([raw[pos], raw[pos + 1], raw[pos + 2], raw[pos + 3]])
                            as usize;
                    pos += 4;
                    out.push(raw[pos..pos + len].to_vec());
                    pos += len;
                }
                out
            }

            fn decode_pg_int8_array(raw: &[u8]) -> Vec<i64> {
                if raw.len() < 20 {
                    return Vec::new();
                }
                let count = u32::from_be_bytes([raw[12], raw[13], raw[14], raw[15]]) as usize;
                let mut pos = 20usize;
                let mut out = Vec::with_capacity(count);
                for _ in 0..count {
                    let len =
                        i32::from_be_bytes([raw[pos], raw[pos + 1], raw[pos + 2], raw[pos + 3]])
                            as usize;
                    pos += 4;
                    assert_eq!(len, 8);
                    out.push(i64::from_be_bytes(raw[pos..pos + 8].try_into().unwrap()));
                    pos += 8;
                }
                out
            }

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

                                    {
                                        let mut st = state.lock().unwrap();
                                        if matches!(tag[0], b'Q' | b'P') {
                                            if st.drop_next_on_query {
                                                break;
                                            }
                                            if st.drop_once_on_query {
                                                st.drop_once_on_query = false;
                                                break;
                                            }
                                        }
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
                                                } else if sql.contains(
                                                    "ROWS FROM (pg_catalog.unnest($1::bytea[]), pg_catalog.unnest($2::bytea[]), pg_catalog.unnest($3::bigint[]))",
                                                ) {
                                                    oids = vec![
                                                        OID_BYTEA_ARRAY,
                                                        OID_BYTEA_ARRAY,
                                                        OID_INT8_ARRAY,
                                                        OID_BYTEA,
                                                        OID_INT8,
                                                    ];
                                                } else if sql.contains("INSERT INTO")
                                                    && sql.contains("arca_sealed_scopes")
                                                {
                                                    oids = vec![OID_BYTEA; 10];
                                                } else if sql.contains("arca_sealed_scopes")
                                                    && sql.contains("arca_room_leases")
                                                {
                                                    oids = vec![
                                                        OID_BYTEA, OID_BYTEA, OID_BYTEA, OID_INT8,
                                                    ];
                                                } else if sql.contains("arca_sealed_scopes")
                                                    || sql.contains("MAX(ingest_cursor)")
                                                    || sql.contains("arca_purged_scopes")
                                                {
                                                    oids = vec![OID_BYTEA, OID_BYTEA];
                                                } else if sql.contains("INSERT INTO")
                                                    && sql.contains("arca_changes")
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
                                            } else if sql.starts_with("SELECT pg_catalog.pg_advisory_xact_lock") {
                                                out_buf.extend_from_slice(&pg_row_desc(&[(
                                                    "pg_advisory_xact_lock",
                                                    OID_VOID,
                                                )]));
                                            } else if sql.contains("MAX(ingest_cursor)")
                                                && sql.contains("arca_sealed_scopes")
                                            {
                                                out_buf.extend_from_slice(&pg_row_desc(&[
                                                    ("greatest", OID_INT8),
                                                    ("sealed_state_hash", OID_BYTEA),
                                                    ("sealed_heads", OID_BYTEA),
                                                    ("sealed_ingest_cursor", OID_BYTEA),
                                                    ("successor_document_id", OID_BYTEA),
                                                    ("successor_scope_id", OID_BYTEA),
                                                    ("successor_id_map", OID_BYTEA),
                                                    ("restored_checkpoint_id", OID_BYTEA),
                                                    ("restored_state_hash", OID_BYTEA),
                                                    ("is_purged", OID_BOOL),
                                                    ("pruned_actor_max", OID_BYTEA),
                                                    ("lease_valid", OID_BOOL),
                                                ]));
                                            } else if sql.starts_with("SELECT successor_id_map")
                                                && sql.contains("arca_sealed_scopes")
                                            {
                                                out_buf.extend_from_slice(&pg_row_desc(&[(
                                                    "successor_id_map",
                                                    OID_BYTEA,
                                                )]));
                                            } else if sql.contains("arca_sealed_scopes")
                                                && sql.starts_with("SELECT ")
                                            {
                                                out_buf.extend_from_slice(&pg_row_desc(&[
                                                    ("sealed_state_hash", OID_BYTEA),
                                                    ("sealed_heads", OID_BYTEA),
                                                    ("sealed_ingest_cursor", OID_BYTEA),
                                                    ("successor_document_id", OID_BYTEA),
                                                    ("successor_scope_id", OID_BYTEA),
                                                    ("successor_id_map", OID_BYTEA),
                                                    ("restored_checkpoint_id", OID_BYTEA),
                                                    ("restored_state_hash", OID_BYTEA),
                                                ]));
                                            } else if sql.contains("MAX(ingest_cursor)") {
                                                out_buf.extend_from_slice(&pg_row_desc(&[(
                                                    "greatest",
                                                    OID_INT8,
                                                )]));
                                            } else if sql.contains("SELECT EXISTS(") {
                                                out_buf.extend_from_slice(&pg_row_desc(&[(
                                                    "exists",
                                                    OID_BOOL,
                                                )]));
                                            } else if sql.contains("RETURNING t.fencing_generation")
                || sql.contains("RETURNING fencing_generation")
            {
                                                out_buf.extend_from_slice(&pg_row_desc(&[(
                                                    "fencing_generation",
                                                    OID_INT8,
                                                )]));
                                            } else if sql.contains("RETURNING t.document_id, t.scope_id")
                                            {
                                                out_buf.extend_from_slice(&pg_row_desc(&[
                                                    ("document_id", OID_BYTEA),
                                                    ("scope_id", OID_BYTEA),
                                                ]));
                                            } else if sql.contains("INSERT INTO")
                                                && sql.contains("arca_changes")
                                            {
                                                out_buf.extend_from_slice(&pg_row_desc(&[
                                                    ("change_id", OID_BYTEA),
                                                    ("ingest_cursor", OID_INT8),
                                                ]));
                                            } else if sql.contains("WITH comp AS") {
                                                out_buf.extend_from_slice(&pg_row_desc(&[
                                                    ("pruned_through_cursor", OID_INT8),
                                                    ("document_id", OID_BYTEA),
                                                    ("scope_id", OID_BYTEA),
                                                    ("change_id", OID_BYTEA),
                                                    ("actor_id", OID_BYTEA),
                                                    ("actor_sequence", OID_BYTEA),
                                                    ("canonical_bytes", OID_BYTEA),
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
                                            } else if sql.contains("SELECT change_id FROM") {
                                                out_buf.extend_from_slice(&pg_row_desc(&[(
                                                    "change_id",
                                                    OID_BYTEA,
                                                )]));
                                            } else if sql.contains("leased_until - pg_catalog.now()") {
                                                out_buf.extend_from_slice(&pg_row_desc(&[(
                                                    "greatest",
                                                    OID_INT8,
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
                                            } else if sql.starts_with("SELECT pg_catalog.pg_advisory_xact_lock") {
                                                if let Some(Some(key_bytes)) =
                                                    last_bound_params.first()
                                                {
                                                    st.lock_keys.push(
                                                        String::from_utf8_lossy(key_bytes)
                                                            .into_owned(),
                                                    );
                                                }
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
                                                let key = (doc.clone(), scp.clone());
                                                let table_max = st
                                                    .changes
                                                    .iter()
                                                    .filter(|r| r.0 == doc && r.1 == scp)
                                                    .map(|r| r.6)
                                                    .max()
                                                    .unwrap_or(0);
                                                let (comp_hw, comp_actor_max) = st
                                                    .compaction
                                                    .get(&key)
                                                    .map(|(_, hw, bytes)| (*hw, Some(bytes.clone())))
                                                    .unwrap_or((0, None));
                                                let max_c = table_max.max(comp_hw);
                                                let is_purged = st.purged_scopes.contains(&key);
                                                let lease_valid = if sql.contains("arca_room_leases")
                                                {
                                                    let owner = last_bound_params[2]
                                                        .clone()
                                                        .unwrap_or_default();
                                                    let expected_gen = i64::from_be_bytes(
                                                        last_bound_params[3]
                                                            .clone()
                                                            .unwrap_or_default()
                                                            .try_into()
                                                            .unwrap(),
                                                    );
                                                    st.leases.get(&key).is_some_and(|l| {
                                                        l.active
                                                            && l.owner_id == owner
                                                            && l.fencing_generation == expected_gen
                                                    })
                                                } else {
                                                    true
                                                };
                                                let row = match &st.sealed {
                                                    Some((
                                                        h,
                                                        heads,
                                                        cur,
                                                        sdoc,
                                                        sscp,
                                                        id_map,
                                                        r_ckpt,
                                                        r_hash,
                                                    )) => pg_data_row(&[
                                                        Some(max_c.to_be_bytes().to_vec()),
                                                        Some(h.clone()),
                                                        Some(heads.clone()),
                                                        Some(cur.clone()),
                                                        Some(sdoc.clone()),
                                                        Some(sscp.clone()),
                                                        id_map.clone(),
                                                        r_ckpt.clone(),
                                                        r_hash.clone(),
                                                        Some(vec![u8::from(is_purged)]),
                                                        comp_actor_max,
                                                        Some(vec![u8::from(lease_valid)]),
                                                    ]),
                                                    None => pg_data_row(&[
                                                        Some(max_c.to_be_bytes().to_vec()),
                                                        None,
                                                        None,
                                                        None,
                                                        None,
                                                        None,
                                                        None,
                                                        None,
                                                        None,
                                                        Some(vec![u8::from(is_purged)]),
                                                        comp_actor_max,
                                                        Some(vec![u8::from(lease_valid)]),
                                                    ]),
                                                };
                                                out_buf.extend_from_slice(&row);
                                                out_buf.extend_from_slice(&pg_command_complete(
                                                    "SELECT 1",
                                                ));
                                            } else if sql.contains("SELECT EXISTS(")
                                                && sql.contains("arca_purged_scopes")
                                            {
                                                let doc = last_bound_params[0]
                                                    .clone()
                                                    .unwrap_or_default();
                                                let scp = last_bound_params[1]
                                                    .clone()
                                                    .unwrap_or_default();
                                                let exists =
                                                    st.purged_scopes.contains(&(doc, scp));
                                                out_buf.extend_from_slice(&pg_data_row(&[Some(
                                                    vec![u8::from(exists)],
                                                )]));
                                                out_buf.extend_from_slice(&pg_command_complete(
                                                    "SELECT 1",
                                                ));
                                            } else if sql.contains("SELECT EXISTS(")
                                                && sql.contains("arca_room_leases")
                                            {
                                                let doc = last_bound_params[0]
                                                    .clone()
                                                    .unwrap_or_default();
                                                let scp = last_bound_params[1]
                                                    .clone()
                                                    .unwrap_or_default();
                                                let active = st
                                                    .leases
                                                    .get(&(doc, scp))
                                                    .is_some_and(|l| l.active);
                                                out_buf.extend_from_slice(&pg_data_row(&[Some(
                                                    vec![u8::from(active)],
                                                )]));
                                                out_buf.extend_from_slice(&pg_command_complete(
                                                    "SELECT 1",
                                                ));
                                            } else if sql.contains("RETURNING t.fencing_generation")
                || sql.contains("RETURNING fencing_generation")
            {
                                                let doc = last_bound_params[0]
                                                    .clone()
                                                    .unwrap_or_default();
                                                let scp = last_bound_params[1]
                                                    .clone()
                                                    .unwrap_or_default();
                                                let owner = last_bound_params[2]
                                                    .clone()
                                                    .unwrap_or_default();
                                                let key = (doc, scp);
                                                let acquired = match st.leases.get_mut(&key) {
                                                    None => {
                                                        st.leases.insert(
                                                            key,
                                                            MockPgLease {
                                                                owner_id: owner,
                                                                fencing_generation: 1,
                                                                active: true,
                                                            },
                                                        );
                                                        Some(1i64)
                                                    }
                                                    Some(existing)
                                                        if !existing.active
                                                            || existing.owner_id == owner =>
                                                    {
                                                        existing.owner_id = owner;
                                                        existing.fencing_generation += 1;
                                                        existing.active = true;
                                                        Some(existing.fencing_generation)
                                                    }
                                                    Some(_) => None,
                                                };
                                                if let Some(gen) = acquired {
                                                    out_buf.extend_from_slice(&pg_data_row(&[Some(
                                                        gen.to_be_bytes().to_vec(),
                                                    )]));
                                                    out_buf.extend_from_slice(
                                                        &pg_command_complete("INSERT 0 1"),
                                                    );
                                                } else {
                                                    out_buf.extend_from_slice(
                                                        &pg_command_complete("INSERT 0 0"),
                                                    );
                                                }
                                            } else if sql.contains("RETURNING t.document_id, t.scope_id")
                                            {
                                                let docs = decode_pg_bytea_array(
                                                    last_bound_params[0]
                                                        .as_deref()
                                                        .unwrap_or(&[]),
                                                );
                                                let scps = decode_pg_bytea_array(
                                                    last_bound_params[1]
                                                        .as_deref()
                                                        .unwrap_or(&[]),
                                                );
                                                let gens = decode_pg_int8_array(
                                                    last_bound_params[2]
                                                        .as_deref()
                                                        .unwrap_or(&[]),
                                                );
                                                let owner = last_bound_params[3]
                                                    .clone()
                                                    .unwrap_or_default();
                                                let mut count = 0usize;
                                                for i in 0..docs.len() {
                                                    let key = (docs[i].clone(), scps[i].clone());
                                                    if st.leases.get(&key).is_some_and(|l| {
                                                        l.active
                                                            && l.owner_id == owner
                                                            && l.fencing_generation == gens[i]
                                                    }) {
                                                        out_buf.extend_from_slice(&pg_data_row(&[
                                                            Some(docs[i].clone()),
                                                            Some(scps[i].clone()),
                                                        ]));
                                                        count += 1;
                                                    }
                                                }
                                                out_buf.extend_from_slice(&pg_command_complete(
                                                    &format!("UPDATE {count}"),
                                                ));
                                            } else if sql.contains("leased_until = '-infinity'") {
                                                let doc = last_bound_params[0]
                                                    .clone()
                                                    .unwrap_or_default();
                                                let scp = last_bound_params[1]
                                                    .clone()
                                                    .unwrap_or_default();
                                                let owner = last_bound_params[2]
                                                    .clone()
                                                    .unwrap_or_default();
                                                let gen = i64::from_be_bytes(
                                                    last_bound_params[3]
                                                        .clone()
                                                        .unwrap_or_default()
                                                        .try_into()
                                                        .unwrap(),
                                                );
                                                let released = match st.leases.get_mut(&(doc, scp)) {
                                                    Some(l)
                                                        if l.active
                                                            && l.owner_id == owner
                                                            && l.fencing_generation == gen =>
                                                    {
                                                        l.active = false;
                                                        1
                                                    }
                                                    _ => 0,
                                                };
                                                out_buf.extend_from_slice(&pg_command_complete(
                                                    &format!("UPDATE {released}"),
                                                ));
                                            } else if sql.starts_with("DELETE FROM ")
                                                && sql.contains("arca_changes")
                                            {
                                                let doc = last_bound_params[0]
                                                    .clone()
                                                    .unwrap_or_default();
                                                let scp = last_bound_params[1]
                                                    .clone()
                                                    .unwrap_or_default();
                                                let before = st.changes.len();
                                                st.changes.retain(|r| !(r.0 == doc && r.1 == scp));
                                                let deleted = before - st.changes.len();
                                                out_buf.extend_from_slice(&pg_command_complete(
                                                    &format!("DELETE {deleted}"),
                                                ));
                                            } else if sql.starts_with("DELETE FROM ")
                                                && sql.contains("arca_room_leases")
                                            {
                                                let doc = last_bound_params[0]
                                                    .clone()
                                                    .unwrap_or_default();
                                                let scp = last_bound_params[1]
                                                    .clone()
                                                    .unwrap_or_default();
                                                let deleted =
                                                    usize::from(st.leases.remove(&(doc, scp)).is_some());
                                                out_buf.extend_from_slice(&pg_command_complete(
                                                    &format!("DELETE {deleted}"),
                                                ));
                                            } else if sql.starts_with("DELETE FROM ")
                                                && sql.contains("arca_purged_scopes")
                                            {
                                                let doc = last_bound_params[0]
                                                    .clone()
                                                    .unwrap_or_default();
                                                let scp = last_bound_params[1]
                                                    .clone()
                                                    .unwrap_or_default();
                                                let deleted = usize::from(
                                                    st.purged_scopes.remove(&(doc, scp)),
                                                );
                                                out_buf.extend_from_slice(&pg_command_complete(
                                                    &format!("DELETE {deleted}"),
                                                ));
                                            } else if sql.starts_with("DELETE FROM ") {
                                                out_buf.extend_from_slice(&pg_command_complete(
                                                    "DELETE 0",
                                                ));
                                            } else if sql.contains("leased_until - pg_catalog.now()") {
                                                out_buf.extend_from_slice(&pg_data_row(&[Some(
                                                    15_000i64.to_be_bytes().to_vec(),
                                                )]));
                                                out_buf.extend_from_slice(&pg_command_complete(
                                                    "SELECT 1",
                                                ));
                                            } else if sql.contains("INSERT INTO")
                                                && sql.contains("arca_feed_events")
                                                && !sql.contains("arca_changes")
                                            {
                                                out_buf.extend_from_slice(&pg_command_complete(
                                                    "INSERT 0 1",
                                                ));
                                            } else if sql.contains("INSERT INTO")
                                                && sql.contains("arca_purged_scopes")
                                            {
                                                let doc = last_bound_params[0]
                                                    .clone()
                                                    .unwrap_or_default();
                                                let scp = last_bound_params[1]
                                                    .clone()
                                                    .unwrap_or_default();
                                                let inserted =
                                                    usize::from(st.purged_scopes.insert((doc, scp)));
                                                out_buf.extend_from_slice(&pg_command_complete(
                                                    &format!("INSERT 0 {inserted}"),
                                                ));
                                            } else if sql.contains("WITH comp AS") {
                                                let doc = last_bound_params[0]
                                                    .clone()
                                                    .unwrap_or_default();
                                                let scp = last_bound_params[1]
                                                    .clone()
                                                    .unwrap_or_default();
                                                let req = i64::from_be_bytes(
                                                    last_bound_params[2]
                                                        .clone()
                                                        .unwrap_or_default()
                                                        .try_into()
                                                        .unwrap(),
                                                );
                                                let lim = i64::from_be_bytes(
                                                    last_bound_params[3]
                                                        .clone()
                                                        .unwrap_or_default()
                                                        .try_into()
                                                        .unwrap(),
                                                ) as usize;
                                                let pruned_through = st
                                                    .compaction
                                                    .get(&(doc.clone(), scp.clone()))
                                                    .map(|(pt, _, _)| *pt)
                                                    .unwrap_or(0);
                                                if pruned_through > req {
                                                    out_buf.extend_from_slice(&pg_data_row(&[
                                                        Some(pruned_through.to_be_bytes().to_vec()),
                                                        None,
                                                        None,
                                                        None,
                                                        None,
                                                        None,
                                                        None,
                                                        None,
                                                    ]));
                                                    out_buf.extend_from_slice(
                                                        &pg_command_complete("SELECT 1"),
                                                    );
                                                } else {
                                                    let mut matched: Vec<_> = st
                                                        .changes
                                                        .iter()
                                                        .filter(|r| {
                                                            r.0 == doc && r.1 == scp && r.6 > req
                                                        })
                                                        .cloned()
                                                        .collect();
                                                    matched.sort_by_key(|r| r.6);
                                                    matched.truncate(lim);
                                                    if matched.is_empty() {
                                                        out_buf.extend_from_slice(&pg_data_row(&[
                                                            Some(
                                                                pruned_through
                                                                    .to_be_bytes()
                                                                    .to_vec(),
                                                            ),
                                                            None,
                                                            None,
                                                            None,
                                                            None,
                                                            None,
                                                            None,
                                                            None,
                                                        ]));
                                                        out_buf.extend_from_slice(
                                                            &pg_command_complete("SELECT 1"),
                                                        );
                                                    } else {
                                                        for r in &matched {
                                                            out_buf.extend_from_slice(
                                                                &pg_data_row(&[
                                                                    Some(
                                                                        pruned_through
                                                                            .to_be_bytes()
                                                                            .to_vec(),
                                                                    ),
                                                                    Some(r.0.clone()),
                                                                    Some(r.1.clone()),
                                                                    Some(r.2.clone()),
                                                                    Some(r.3.clone()),
                                                                    Some(r.4.clone()),
                                                                    Some(r.5.clone()),
                                                                    Some(
                                                                        r.6.to_be_bytes().to_vec(),
                                                                    ),
                                                                ]),
                                                            );
                                                        }
                                                        out_buf.extend_from_slice(
                                                            &pg_command_complete(&format!(
                                                                "SELECT {}",
                                                                matched.len()
                                                            )),
                                                        );
                                                    }
                                                }
                                            } else if sql.contains("INSERT INTO")
                                                && sql.contains("arca_sealed_scopes")
                                            {
                                                st.sealed = Some((
                                                    last_bound_params[2]
                                                        .clone()
                                                        .unwrap_or_default(),
                                                    last_bound_params[3]
                                                        .clone()
                                                        .unwrap_or_default(),
                                                    last_bound_params[4]
                                                        .clone()
                                                        .unwrap_or_default(),
                                                    last_bound_params[5]
                                                        .clone()
                                                        .unwrap_or_default(),
                                                    last_bound_params[6]
                                                        .clone()
                                                        .unwrap_or_default(),
                                                    last_bound_params
                                                        .get(7)
                                                        .cloned()
                                                        .flatten(),
                                                    last_bound_params
                                                        .get(8)
                                                        .cloned()
                                                        .flatten(),
                                                    last_bound_params
                                                        .get(9)
                                                        .cloned()
                                                        .flatten(),
                                                ));
                                                out_buf.extend_from_slice(&pg_command_complete(
                                                    "INSERT 0 1",
                                                ));
                                            } else if sql.starts_with("SELECT successor_id_map")
                                                && sql.contains("arca_sealed_scopes")
                                            {
                                                if let Some((_, _, _, _, _, id_map, _, _)) =
                                                    &st.sealed
                                                {
                                                    out_buf.extend_from_slice(&pg_data_row(
                                                        std::slice::from_ref(id_map),
                                                    ));
                                                    out_buf.extend_from_slice(
                                                        &pg_command_complete("SELECT 1"),
                                                    );
                                                } else {
                                                    out_buf.extend_from_slice(
                                                        &pg_command_complete("SELECT 0"),
                                                    );
                                                }
                                            } else if sql.contains("arca_sealed_scopes") {
                                                if let Some((
                                                    h,
                                                    heads,
                                                    cur,
                                                    sdoc,
                                                    sscp,
                                                    id_map,
                                                    r_ckpt,
                                                    r_hash,
                                                )) = &st.sealed
                                                {
                                                    out_buf.extend_from_slice(&pg_data_row(&[
                                                        Some(h.clone()),
                                                        Some(heads.clone()),
                                                        Some(cur.clone()),
                                                        Some(sdoc.clone()),
                                                        Some(sscp.clone()),
                                                        id_map.clone(),
                                                        r_ckpt.clone(),
                                                        r_hash.clone(),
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
                                                let table_max = st
                                                    .changes
                                                    .iter()
                                                    .filter(|r| r.0 == doc && r.1 == scp)
                                                    .map(|r| r.6)
                                                    .max()
                                                    .unwrap_or(0);
                                                let comp_hw = st
                                                    .compaction
                                                    .get(&(doc, scp))
                                                    .map(|(_, hw, _)| *hw)
                                                    .unwrap_or(0);
                                                let max_c = table_max.max(comp_hw);
                                                out_buf.extend_from_slice(&pg_data_row(&[Some(
                                                    max_c.to_be_bytes().to_vec(),
                                                )]));
                                                out_buf.extend_from_slice(&pg_command_complete(
                                                    "SELECT 1",
                                                ));
                                            } else if sql.contains("INSERT INTO")
                                                && sql.contains("arca_changes")
                                            {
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
                None,
                None,
                None,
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

        #[test]
        fn postgres_schema_qualification_fenced_leases_purge_cursor_pruned_and_idle_reconnect() {
            let state = Arc::new(Mutex::new(MockPgState::default()));
            let log = Arc::new(Mutex::new(MockPgWireLog::default()));
            let (addr, stop_tx, server_handle) =
                spawn_mock_pg_server(Arc::clone(&state), Arc::clone(&log));
            let url = format!("postgres://user@127.0.0.1:{}/db", addr.port());

            let schema = PostgresSchema::new("arca9").unwrap();
            let provider = PostgresProvider::connect_with_config(
                PostgresProviderConfig::new(&url)
                    .with_pool_size(2)
                    .with_tls_mode(PostgresTlsMode::Disable)
                    .with_schema(Some(schema.clone()))
                    .with_connect_timeout_secs(5)
                    .with_checkout_timeout_secs(5),
            )
            .unwrap();
            assert_eq!(provider.schema(), Some(&schema));

            // 14d: install_schema emits qualified DDL with ZERO CREATE SCHEMA and ZERO search_path.
            provider.install_schema().unwrap();
            {
                let recorded = log.lock().unwrap();
                let ddl = recorded
                    .simple_queries
                    .iter()
                    .find(|q| q.contains("arca_changes"))
                    .expect("install_schema must send DDL");
                assert!(!ddl.to_ascii_uppercase().contains("CREATE SCHEMA"));
                assert!(!ddl.to_ascii_lowercase().contains("search_path"));
                for table in [
                    "arca_changes",
                    "arca_snapshots",
                    "arca_latest_snapshots",
                    "arca_scope_predecessors",
                    "arca_sealed_scopes",
                    "arca_purged_scopes",
                    "arca_scope_compaction",
                    "arca_room_leases",
                ] {
                    assert!(
                        ddl.contains(&format!("\"arca9\".\"{table}\"")),
                        "DDL missing qualified table {table}"
                    );
                }
            }

            let doc = document(95);
            let scp1 = scope(95);
            let scp2 = scope(96);
            let owner1 = RoomLeaseOwnerId::from_bytes([0x11; 16]);
            let owner2 = RoomLeaseOwnerId::from_bytes([0x22; 16]);

            // 14f: acquire leases, conflict with LeaseHeld, batched 1-RTT UNNEST renew, fenced 0-extra-RTT append.
            let lease1 = provider.acquire_room_lease(doc, scp1, owner1, 15).unwrap();
            assert_eq!(lease1.fencing_generation, 1);
            assert!(provider.has_active_room_lease(doc, scp1).unwrap());
            assert!(matches!(
                provider
                    .acquire_room_lease(doc, scp1, owner2, 15)
                    .unwrap_err(),
                ProviderError::LeaseHeld {
                    document_id,
                    scope_id,
                    retry_after_ms,
                } if document_id == doc && scope_id == scp1 && retry_after_ms >= 1
            ));
            let lease2 = provider.acquire_room_lease(doc, scp2, owner1, 15).unwrap();

            let parses_before_renew = log.lock().unwrap().parses.len();
            let renewed = provider
                .renew_room_leases(
                    owner1,
                    &[
                        (doc, scp1, lease1.fencing_generation),
                        (doc, scp2, lease2.fencing_generation),
                    ],
                    15,
                )
                .unwrap();
            assert_eq!(renewed, vec![(doc, scp1), (doc, scp2)]);
            {
                let recorded = log.lock().unwrap();
                let renew_parses = &recorded.parses[parses_before_renew..];
                assert_eq!(
                    renew_parses.len(),
                    1,
                    "batched renew_room_leases must use ONE SQL RTT across all rooms"
                );
                assert!(renew_parses[0].sql.contains(
                    "ROWS FROM (pg_catalog.unnest($1::bytea[]), pg_catalog.unnest($2::bytea[]), pg_catalog.unnest($3::bigint[]))"
                ));
                assert!(renew_parses[0]
                    .sql
                    .contains("\"arca9\".\"arca_room_leases\""));
            }

            // Zero-extra-RTT fenced append: STILL 3 extended Parses!
            let c1 = change_bytes(doc, scp1, actor(1), 1, Vec::new(), "fenced-1");
            let parses_before_append = log.lock().unwrap().parses.len();
            let receipt = provider
                .append_batch_fenced(doc, scp1, std::slice::from_ref(&c1), Some(&lease1))
                .unwrap();
            assert_eq!(receipt.inserted_ids.len(), 1);
            {
                let recorded = log.lock().unwrap();
                let append_parses = &recorded.parses[parses_before_append..];
                assert_eq!(
                    append_parses.len(),
                    3,
                    "fenced append_decoded must remain 3 Parses (0 extra RTTs)"
                );
                assert!(append_parses[0].sql.contains(
                    "pg_catalog.pg_advisory_xact_lock(pg_catalog.hashtextextended($1, 0))"
                ));
                assert!(append_parses[1]
                    .sql
                    .contains("\"arca9\".\"arca_room_leases\""));
                assert!(append_parses[2].sql.contains("\"arca9\".\"arca_changes\""));
                assert!(recorded.parses.iter().all(|p| p.name.is_empty()));
                assert_eq!(recorded.close_count, 0);
            }
            {
                let st = state.lock().unwrap();
                let expected_key = format!("arca9:{}:{}", doc.to_hex(), scp1.to_hex());
                assert!(
                    st.lock_keys.contains(&expected_key),
                    "lock key must include schema prefix: expected {expected_key}, got {:?}",
                    st.lock_keys
                );
            }

            // Release preserves monotonic generation; owner2 acquires gen 2; owner1's fenced write fails LeaseLost!
            assert!(provider
                .release_room_lease(doc, scp1, owner1, lease1.fencing_generation)
                .unwrap());
            assert!(!provider.has_active_room_lease(doc, scp1).unwrap());
            let lease1_takeover = provider.acquire_room_lease(doc, scp1, owner2, 15).unwrap();
            assert_eq!(lease1_takeover.fencing_generation, 2);

            let c2 = change_bytes(doc, scp1, actor(1), 2, vec![change_id(&c1)], "stale-owner");
            let lost_err = provider
                .append_batch_fenced(doc, scp1, std::slice::from_ref(&c2), Some(&lease1))
                .unwrap_err();
            assert_eq!(
                lost_err,
                ProviderError::LeaseLost {
                    document_id: doc,
                    scope_id: scp1,
                    expected_generation: 1,
                }
            );

            // Supavisor idle TCP drop pre-tx retry: drop once on next query -> automatic reconnect succeeds!
            state.lock().unwrap().drop_once_on_query = true;
            assert!(provider.health_check().unwrap().healthy);
            state.lock().unwrap().drop_once_on_query = true;
            let receipt2 = provider
                .append_batch_fenced(doc, scp1, std::slice::from_ref(&c2), Some(&lease1_takeover))
                .unwrap();
            assert_eq!(receipt2.inserted_ids.len(), 1);

            // 14e: CursorPruned + pruned_actor_max guard + latest_ingest_cursor high_water in Postgres!
            {
                let mut st = state.lock().unwrap();
                let encoded = encode_pruned_actor_max(&BTreeMap::from([(actor(1), 2u64)])).unwrap();
                st.changes
                    .retain(|r| !(r.0 == doc.as_bytes() && r.1 == scp1.as_bytes()));
                st.compaction.insert(
                    (doc.as_bytes().to_vec(), scp1.as_bytes().to_vec()),
                    (2, 2, encoded),
                );
            }
            assert_eq!(provider.latest_ingest_cursor(doc, scp1).unwrap(), Some(2));
            assert_eq!(
                provider.load_after_cursor(doc, scp1, None, 10).unwrap_err(),
                ProviderError::CursorPruned {
                    requested_cursor: 0,
                    pruned_through_cursor: 2,
                }
            );
            assert_eq!(
                provider
                    .load_after_cursor(doc, scp1, Some(1), 10)
                    .unwrap_err(),
                ProviderError::CursorPruned {
                    requested_cursor: 1,
                    pruned_through_cursor: 2,
                }
            );
            assert!(provider
                .load_after_cursor(doc, scp1, Some(2), 10)
                .unwrap()
                .records
                .is_empty());
            // Resubmitting pruned change c1 does NOT re-insert into arca_changes!
            let dup_pruned = provider
                .append_batch_fenced(doc, scp1, std::slice::from_ref(&c1), Some(&lease1_takeover))
                .unwrap();
            assert!(dup_pruned.inserted_ids.is_empty());
            assert_eq!(dup_pruned.existing_ids, vec![change_id(&c1)]);
            assert_eq!(dup_pruned.next_cursor, 2);
            assert!(state.lock().unwrap().changes.is_empty());

            // 14c: purge_scope(Tombstone) rejects resurrection with ScopePurged!
            let purge = provider
                .purge_scope(doc, scp1, PurgeMode::Tombstone)
                .unwrap();
            assert!(purge.tombstoned);
            assert!(!purge.already_purged);
            assert!(provider.is_scope_purged(doc, scp1).unwrap());
            assert_eq!(
                provider
                    .append_batch(doc, scp1, std::slice::from_ref(&c2))
                    .unwrap_err(),
                ProviderError::ScopePurged {
                    document_id: doc,
                    scope_id: scp1,
                }
            );
            assert_eq!(
                provider
                    .acquire_room_lease(doc, scp1, owner1, 15)
                    .unwrap_err(),
                ProviderError::ScopePurged {
                    document_id: doc,
                    scope_id: scp1,
                }
            );

            drop(provider);
            let _ = stop_tx.send(());
            server_handle.join().unwrap();
        }

        #[test]
        fn postgres_pool_checkout_respects_bounded_checkout_timeout() {
            let state = Arc::new(Mutex::new(MockPgState::default()));
            let log = Arc::new(Mutex::new(MockPgWireLog::default()));
            let (addr, stop_tx, server_handle) =
                spawn_mock_pg_server(Arc::clone(&state), Arc::clone(&log));
            let url = format!("postgres://user@127.0.0.1:{}/db", addr.port());

            let provider = PostgresProvider::connect_with_config(
                PostgresProviderConfig::new(&url)
                    .with_pool_size(1)
                    .with_tls_mode(PostgresTlsMode::Disable)
                    .with_checkout_timeout_secs(1),
            )
            .unwrap();
            let _held = provider.pool.checkout().unwrap();
            let started = Instant::now();
            let err = provider.health_check().unwrap_err();
            assert!(
                matches!(err, ProviderError::Database(ref msg) if msg.contains("timed out")),
                "expected bounded checkout timeout error, got {err:?}"
            );
            assert!(started.elapsed() < Duration::from_secs(5));
            drop(_held);
            drop(provider);
            let _ = stop_tx.send(());
            server_handle.join().unwrap();
        }

        #[test]
        fn postgres_ddl_and_mock_wire_persist_and_read_successor_id_map() {
            assert!(POSTGRES_SCHEMA.contains("successor_id_map BYTEA"));
            assert!(
                POSTGRES_SCHEMA.contains("ALTER TABLE arca_sealed_scopes")
                    && POSTGRES_SCHEMA.contains("ADD COLUMN IF NOT EXISTS successor_id_map BYTEA")
            );
            let qualified =
                PostgresProvider::schema_sql(Some(&PostgresSchema::new("arca9").unwrap()));
            assert!(qualified.contains("ALTER TABLE \"arca9\".\"arca_sealed_scopes\""));
            assert!(qualified.contains("ADD COLUMN IF NOT EXISTS successor_id_map BYTEA"));

            let state = Arc::new(Mutex::new(MockPgState::default()));
            let log = Arc::new(Mutex::new(MockPgWireLog::default()));
            let (addr, stop_tx, server_handle) =
                spawn_mock_pg_server(Arc::clone(&state), Arc::clone(&log));
            let url = format!("postgres://user@127.0.0.1:{}/db", addr.port());
            let provider = PostgresProvider::connect_with_config(
                PostgresProviderConfig::new(&url)
                    .with_pool_size(2)
                    .with_tls_mode(PostgresTlsMode::Disable)
                    .with_connect_timeout_secs(5)
                    .with_checkout_timeout_secs(5),
            )
            .unwrap();

            let doc = document(225);
            let scp = scope(225);
            let succ_doc = document(226);
            let succ_scp = scope(226);
            let map_bytes = vec![0x85, 0x01, 0x80, 0x80, 0x80, 0x80];
            let seal = sample_seal_record(doc, scp, succ_doc, succ_scp, 0, 0xcc)
                .with_successor_id_map(map_bytes.clone());

            assert_eq!(provider.read_seal_record(doc, scp).unwrap(), None);
            assert_eq!(provider.read_successor_id_map(doc, scp).unwrap(), None);
            provider.seal_scope(seal.clone()).unwrap();
            assert_eq!(
                provider.read_seal_record(doc, scp).unwrap(),
                Some(seal.clone())
            );
            assert_eq!(
                provider.read_successor_id_map(doc, scp).unwrap(),
                Some(map_bytes)
            );
            assert_eq!(
                provider.read_scope_lineage(doc, scp).unwrap().seal,
                Some(seal)
            );

            drop(provider);
            let _ = stop_tx.send(());
            server_handle.join().unwrap();
        }
    }

    // ---- Wave 2 Stage 2A tests: Items 14d, 14f, 14c, 14e ----

    #[test]
    fn postgres_schema_validation_and_static_ddl_qualification() {
        // Valid names
        for valid in [
            "arca9",
            "_private",
            "a",
            "a1_b2_c3",
            "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", // 63 chars
        ] {
            let parsed = PostgresSchema::new(valid)
                .unwrap_or_else(|e| panic!("expected valid schema {valid:?}, got {e}"));
            assert_eq!(parsed.as_str(), valid);
            assert_eq!(parsed.to_string(), valid);
            assert_eq!(valid.parse::<PostgresSchema>().unwrap(), parsed);
            assert_eq!(PostgresSchema::try_from(valid).unwrap(), parsed);
            assert_eq!(PostgresSchema::try_from(valid.to_owned()).unwrap(), parsed);
        }

        // Invalid names
        let too_long = "a".repeat(64);
        for invalid in [
            "",
            "Arca9",
            "ARCA9",
            "1arca9",
            "arca-9",
            "arca.9",
            "arca 9",
            "arca9;",
            "\"arca9\"",
            "pg_",
            "pg_catalog",
            "pg_temp_1",
            "pg_toast",
            "information_schema",
            too_long.as_str(),
        ] {
            assert!(
                PostgresSchema::new(invalid).is_err(),
                "expected invalid schema {invalid:?} to be rejected"
            );
            assert!(invalid.parse::<PostgresSchema>().is_err());
        }

        let arca9 = PostgresSchema::new("arca9").unwrap();
        let qualified = schema_sql_for(Some(&arca9));
        let unqualified = schema_sql_for(None);

        for ddl in [&qualified, &unqualified] {
            assert!(
                !ddl.to_ascii_uppercase().contains("CREATE SCHEMA"),
                "DDL must NEVER emit CREATE SCHEMA"
            );
            assert!(
                !ddl.to_ascii_lowercase().contains("search_path"),
                "DDL must NEVER emit SET search_path"
            );
        }

        let all_tables = [
            "arca_changes",
            "arca_snapshots",
            "arca_latest_snapshots",
            "arca_scope_predecessors",
            "arca_sealed_scopes",
            "arca_purged_scopes",
            "arca_scope_compaction",
            "arca_room_leases",
        ];
        for table in all_tables {
            assert!(
                qualified.contains(&format!("CREATE TABLE IF NOT EXISTS \"arca9\".\"{table}\"")),
                "qualified DDL missing table {table}"
            );
            assert!(
                unqualified.contains(&format!("CREATE TABLE IF NOT EXISTS {table}")),
                "unqualified DDL missing table {table}"
            );
            assert!(
                !qualified.contains(&format!("CREATE TABLE IF NOT EXISTS {table}")),
                "qualified DDL leaked bare table {table}"
            );
        }
        assert!(qualified.contains(
            "ON \"arca9\".\"arca_changes\" (document_id, scope_id, actor_id, actor_sequence)"
        ));
        assert!(qualified
            .contains("ON \"arca9\".\"arca_changes\" (document_id, scope_id, ingest_cursor)"));
        assert!(qualified.contains(
            "REFERENCES \"arca9\".\"arca_snapshots\" (document_id, scope_id, generation)"
        ));
        assert!(!qualified.contains("ON arca_changes"));
        assert!(!qualified.contains("REFERENCES arca_snapshots"));

        #[cfg(feature = "postgres")]
        {
            assert_eq!(PostgresProvider::schema_sql(None), POSTGRES_SCHEMA);
            assert_eq!(PostgresProvider::schema_sql(Some(&arca9)), qualified);
            let sql_qualified = PostgresSql::new(Some(arca9.clone()));
            assert_eq!(
                sql_qualified.lock_scope,
                "SELECT pg_catalog.pg_advisory_xact_lock(pg_catalog.hashtextextended($1, 0))"
            );
            let key = sql_qualified.lock_scope_key(document(1), scope(2));
            assert_eq!(
                key,
                format!("arca9:{}:{}", document(1).to_hex(), scope(2).to_hex())
            );
            let sql_unqualified = PostgresSql::new(None);
            assert_eq!(
                sql_unqualified.lock_scope_key(document(1), scope(2)),
                format!("{}:{}", document(1).to_hex(), scope(2).to_hex())
            );
        }
    }

    fn assert_room_lease_lifecycle_contract<P: DurableDocumentStore>(
        provider: &P,
        advance_clock: impl Fn(u64),
        base: u8,
    ) {
        let doc = document(base);
        let scp = scope(base);
        let scp2 = scope(base + 1);
        let owner1 = RoomLeaseOwnerId::random();
        let owner2 = RoomLeaseOwnerId::random();
        assert_ne!(owner1, owner2);
        assert_eq!(
            RoomLeaseOwnerId::from_hex(&owner1.to_hex()).unwrap(),
            owner1
        );

        // Zero TTL rejected cleanly.
        assert!(provider.acquire_room_lease(doc, scp, owner1, 0).is_err());

        // Acquire on empty scope must NOT create a phantom scope in list_scopes.
        assert!(!provider.has_active_room_lease(doc, scp).unwrap());
        let lease1 = provider.acquire_room_lease(doc, scp, owner1, 15).unwrap();
        assert_eq!(lease1.owner_id, owner1);
        assert_eq!(lease1.fencing_generation, 1);
        assert_eq!(lease1.ttl_secs, 15);
        assert!(provider.has_active_room_lease(doc, scp).unwrap());
        assert!(
            provider.list_scopes(doc).unwrap().is_empty(),
            "lease-only scope must not appear in list_scopes"
        );

        // Conflicting second owner rejected with LeaseHeld carrying retry_after_ms.
        assert!(matches!(
            provider
                .acquire_room_lease(doc, scp, owner2, 15)
                .unwrap_err(),
            ProviderError::LeaseHeld {
                document_id,
                scope_id,
                retry_after_ms,
            } if document_id == doc && scope_id == scp && (1..=15_000).contains(&retry_after_ms)
        ));

        // Fenced writes succeed while lease is held.
        let c1 = change_bytes(doc, scp, actor(1), 1, Vec::new(), "leased-1");
        let r1 = provider
            .append_batch_fenced(doc, scp, std::slice::from_ref(&c1), Some(&lease1))
            .unwrap();
        assert_eq!(r1.inserted_ids.len(), 1);
        let snap1 = SnapshotRecord {
            generation: 1,
            actor_max: BTreeMap::from([(actor(1), 1)]),
            heads: BTreeSet::from([change_id(&c1)]),
            snapshot_format_version: 4,
            canonical_state_epoch: 4,
            snapshot_blob_hash: compute_snapshot_blob_hash(4, b"snap1"),
            snapshot_bytes: b"snap1".to_vec(),
            ingest_cursor: 1,
        };
        assert!(provider
            .compare_and_swap_snapshot_fenced(doc, scp, 0, snap1, Some(&lease1))
            .unwrap());

        // Batched renew updates active matching leases and drops non-matching ones.
        let lease_scp2 = provider.acquire_room_lease(doc, scp2, owner1, 15).unwrap();
        advance_clock(10);
        let renewed = provider
            .renew_room_leases(
                owner1,
                &[
                    (doc, scp, lease1.fencing_generation),
                    (doc, scp2, lease_scp2.fencing_generation + 99), // wrong generation
                ],
                15,
            )
            .unwrap();
        assert_eq!(renewed, vec![(doc, scp)]);

        // Advance 10 more seconds: scp is still alive (renewed at t=10 -> expires at t=25),
        // scp2 expired at t=15!
        advance_clock(10);
        assert!(provider.has_active_room_lease(doc, scp).unwrap());
        assert!(!provider.has_active_room_lease(doc, scp2).unwrap());

        // Advance past scp expiry -> owner2 takes over with monotonically incremented generation!
        advance_clock(10);
        assert!(!provider.has_active_room_lease(doc, scp).unwrap());
        let lease2 = provider.acquire_room_lease(doc, scp, owner2, 15).unwrap();
        assert_eq!(lease2.owner_id, owner2);
        assert_eq!(lease2.fencing_generation, 2);

        // Old owner1's fenced writes ALL fail with LeaseLost without mutating state.
        let c2 = change_bytes(doc, scp, actor(1), 2, vec![change_id(&c1)], "stale-write");
        assert_eq!(
            provider
                .append_batch_fenced(doc, scp, std::slice::from_ref(&c2), Some(&lease1))
                .unwrap_err(),
            ProviderError::LeaseLost {
                document_id: doc,
                scope_id: scp,
                expected_generation: 1,
            }
        );
        let c2_rec = Arc::new(ChangeRecord::decode(&c2).unwrap());
        assert_eq!(
            provider
                .append_validated_batch_fenced(doc, scp, &[c2_rec], Some(&lease1))
                .unwrap_err(),
            ProviderError::LeaseLost {
                document_id: doc,
                scope_id: scp,
                expected_generation: 1,
            }
        );
        let snap2 = SnapshotRecord {
            generation: 2,
            actor_max: BTreeMap::from([(actor(1), 1)]),
            heads: BTreeSet::from([change_id(&c1)]),
            snapshot_format_version: 4,
            canonical_state_epoch: 4,
            snapshot_blob_hash: compute_snapshot_blob_hash(4, b"snap2"),
            snapshot_bytes: b"snap2".to_vec(),
            ingest_cursor: 1,
        };
        assert_eq!(
            provider
                .compare_and_swap_snapshot_fenced(doc, scp, 1, snap2, Some(&lease1))
                .unwrap_err(),
            ProviderError::LeaseLost {
                document_id: doc,
                scope_id: scp,
                expected_generation: 1,
            }
        );
        let seal = ScopeSealRecord {
            document_id: doc,
            scope_id: scp,
            sealed_state_hash: KernelStateHash::from_bytes([0xaa; 32]),
            sealed_heads: BTreeSet::from([change_id(&c1)]),
            sealed_ingest_cursor: 1,
            successor_document_id: doc,
            successor_scope_id: scp2,
            successor_id_map: None,
            seal_reason: SealReason::default(),
        };
        assert_eq!(
            provider
                .seal_scope_fenced(seal.clone(), Some(&lease1))
                .unwrap_err(),
            ProviderError::LeaseLost {
                document_id: doc,
                scope_id: scp,
                expected_generation: 1,
            }
        );
        let pred = ScopePredecessorRecord {
            document_id: doc,
            scope_id: scp2,
            predecessor_document_id: doc,
            predecessor_scope_id: scp,
            predecessor_state_hash: KernelStateHash::from_bytes([0xaa; 32]),
            predecessor_heads: BTreeSet::from([change_id(&c1)]),
        };
        assert_eq!(
            provider
                .record_scope_predecessor_fenced(pred, Some(&lease_scp2))
                .unwrap_err(),
            ProviderError::LeaseLost {
                document_id: doc,
                scope_id: scp2,
                expected_generation: 1,
            }
        );

        // Release lease2 preserves monotonic generation: re-acquire yields generation 3!
        assert!(provider
            .release_room_lease(doc, scp, owner2, lease2.fencing_generation)
            .unwrap());
        assert!(!provider.has_active_room_lease(doc, scp).unwrap());
        assert!(!provider
            .release_room_lease(doc, scp, owner2, lease2.fencing_generation)
            .unwrap());
        // Released lease2 is immediately fenced out.
        assert_eq!(
            provider
                .append_batch_fenced(doc, scp, std::slice::from_ref(&c2), Some(&lease2))
                .unwrap_err(),
            ProviderError::LeaseLost {
                document_id: doc,
                scope_id: scp,
                expected_generation: 2,
            }
        );
        let lease3 = provider.acquire_room_lease(doc, scp, owner1, 15).unwrap();
        assert_eq!(lease3.fencing_generation, 3);
        provider.seal_scope_fenced(seal, Some(&lease3)).unwrap();
    }

    #[test]
    fn room_leases_work_across_memory_and_filesystem_providers() {
        let mem = MemoryProvider::default();
        assert_room_lease_lifecycle_contract(&mem, |s| mem.advance_clock_secs(s), 160);

        let root = temp_provider_dir("room-leases");
        let fs_provider = FileSystemProvider::open(&root).unwrap();
        assert_room_lease_lifecycle_contract(
            &fs_provider,
            |s| fs_provider.advance_clock_secs(s),
            164,
        );

        // Verify lease.meta persists across FileSystemProvider reopen with monotonic generation.
        let doc = document(164);
        let scp = scope(164);
        let owner = RoomLeaseOwnerId::random();
        drop(fs_provider);
        let reopened = FileSystemProvider::open(&root).unwrap();
        // Existing lease3 is still active until expiry; releasing via another owner fails,
        // and advancing clock allows takeover at generation 4.
        assert!(reopened.has_active_room_lease(doc, scp).unwrap());
        assert!(matches!(
            reopened
                .acquire_room_lease(doc, scp, owner, 15)
                .unwrap_err(),
            ProviderError::LeaseHeld {
                document_id,
                scope_id,
                retry_after_ms,
            } if document_id == doc && scope_id == scp && retry_after_ms >= 1
        ));
        reopened.advance_clock_secs(60);
        let lease4 = reopened.acquire_room_lease(doc, scp, owner, 15).unwrap();
        assert_eq!(lease4.fencing_generation, 4);
    }

    fn assert_scope_purge_contract<P: DurableDocumentStore>(provider: &P, base: u8) {
        let doc = document(base);
        let s1 = scope(base);
        let s2 = scope(base + 1);
        let owner = RoomLeaseOwnerId::random();

        // Populate s1 (changes, snapshot, lease, seal -> s2) and s2 (predecessor, change, snapshot).
        let c1 = change_bytes(doc, s1, actor(1), 1, Vec::new(), "s1-change");
        let c1_id = change_id(&c1);
        provider
            .append_batch(doc, s1, std::slice::from_ref(&c1))
            .unwrap();
        let snap1 = SnapshotRecord {
            generation: 1,
            actor_max: BTreeMap::from([(actor(1), 1)]),
            heads: BTreeSet::from([c1_id]),
            snapshot_format_version: 4,
            canonical_state_epoch: 4,
            snapshot_blob_hash: compute_snapshot_blob_hash(4, b"s1-snap"),
            snapshot_bytes: b"s1-snap".to_vec(),
            ingest_cursor: 1,
        };
        assert!(provider
            .compare_and_swap_snapshot(doc, s1, 0, snap1)
            .unwrap());
        let _lease = provider.acquire_room_lease(doc, s1, owner, 15).unwrap();
        provider
            .record_scope_predecessor(ScopePredecessorRecord {
                document_id: doc,
                scope_id: s2,
                predecessor_document_id: doc,
                predecessor_scope_id: s1,
                predecessor_state_hash: KernelStateHash::from_bytes([0x12; 32]),
                predecessor_heads: BTreeSet::from([c1_id]),
            })
            .unwrap();
        let c2 = change_bytes(doc, s2, actor(2), 1, Vec::new(), "s2-change");
        provider
            .append_batch(doc, s2, std::slice::from_ref(&c2))
            .unwrap();
        provider
            .seal_scope(ScopeSealRecord {
                document_id: doc,
                scope_id: s1,
                sealed_state_hash: KernelStateHash::from_bytes([0x12; 32]),
                sealed_heads: BTreeSet::from([c1_id]),
                sealed_ingest_cursor: 1,
                successor_document_id: doc,
                successor_scope_id: s2,
                successor_id_map: None,
                seal_reason: SealReason::default(),
            })
            .unwrap();

        assert_eq!(provider.list_scopes(doc).unwrap(), vec![s1, s2]);

        // Purge s1 with Tombstone: must NOT touch sealed successor s2!
        let outcome = provider.purge_scope(doc, s1, PurgeMode::Tombstone).unwrap();
        assert_eq!(outcome.deleted_changes, 1);
        assert_eq!(outcome.deleted_snapshots, 1);
        assert!(outcome.tombstoned);
        assert!(!outcome.already_purged);
        assert!(provider.is_scope_purged(doc, s1).unwrap());
        assert!(!provider.is_scope_purged(doc, s2).unwrap());
        assert!(!provider.has_active_room_lease(doc, s1).unwrap());
        assert_eq!(provider.list_scopes(doc).unwrap(), vec![s2]);

        // Idempotent repeat Tombstone purge reports already_purged = true.
        let repeat = provider.purge_scope(doc, s1, PurgeMode::Tombstone).unwrap();
        assert!(repeat.already_purged);
        assert!(repeat.tombstoned);
        assert_eq!(repeat.deleted_changes, 0);

        // Sealed successor s2 is 100% untouched.
        assert_eq!(
            provider
                .load_after_cursor(doc, s2, None, 10)
                .unwrap()
                .records
                .len(),
            1
        );
        assert!(provider
            .read_scope_lineage(doc, s2)
            .unwrap()
            .predecessor
            .is_some());

        // Resurrection attempts on s1 ALL fail with ScopePurged!
        let purged_err = ProviderError::ScopePurged {
            document_id: doc,
            scope_id: s1,
        };
        assert_eq!(
            provider
                .append_batch(doc, s1, std::slice::from_ref(&c1))
                .unwrap_err(),
            purged_err
        );
        assert_eq!(provider.append_batch(doc, s1, &[]).unwrap_err(), purged_err);
        let c1_rec = Arc::new(ChangeRecord::decode(&c1).unwrap());
        assert_eq!(
            provider
                .append_validated_batch(doc, s1, &[c1_rec])
                .unwrap_err(),
            purged_err
        );
        let fresh_snap = SnapshotRecord {
            generation: 1,
            actor_max: BTreeMap::new(),
            heads: BTreeSet::new(),
            snapshot_format_version: 4,
            canonical_state_epoch: 4,
            snapshot_blob_hash: compute_snapshot_blob_hash(4, b"fresh"),
            snapshot_bytes: b"fresh".to_vec(),
            ingest_cursor: 0,
        };
        assert_eq!(
            provider
                .compare_and_swap_snapshot(doc, s1, 0, fresh_snap)
                .unwrap_err(),
            purged_err
        );
        assert_eq!(
            provider
                .record_scope_predecessor(ScopePredecessorRecord {
                    document_id: doc,
                    scope_id: s1,
                    predecessor_document_id: doc,
                    predecessor_scope_id: scope(base + 9),
                    predecessor_state_hash: KernelStateHash::from_bytes([0x33; 32]),
                    predecessor_heads: BTreeSet::new(),
                })
                .unwrap_err(),
            purged_err
        );
        assert_eq!(
            provider
                .seal_scope(ScopeSealRecord {
                    document_id: doc,
                    scope_id: s1,
                    sealed_state_hash: KernelStateHash::from_bytes([0x33; 32]),
                    sealed_heads: BTreeSet::new(),
                    sealed_ingest_cursor: 0,
                    successor_document_id: doc,
                    successor_scope_id: scope(base + 9),
                    successor_id_map: None,
                    seal_reason: SealReason::default(),
                })
                .unwrap_err(),
            purged_err
        );
        assert_eq!(
            provider.acquire_room_lease(doc, s1, owner, 15).unwrap_err(),
            purged_err
        );
        assert_eq!(
            provider
                .prune_changes(
                    doc,
                    s1,
                    PruneChangesPolicy::SnapshotAge {
                        min_age_secs: 0,
                        retain_tail: 0,
                    },
                    100
                )
                .unwrap_err(),
            purged_err
        );

        // HardDelete removes tombstone and permits ID reuse!
        let hard = provider
            .purge_scope(doc, s1, PurgeMode::HardDelete)
            .unwrap();
        assert!(!hard.tombstoned);
        assert!(hard.already_purged);
        assert!(!provider.is_scope_purged(doc, s1).unwrap());
        let reused = provider
            .append_batch(doc, s1, std::slice::from_ref(&c1))
            .unwrap();
        assert_eq!(reused.inserted_ids, vec![c1_id]);
        assert_eq!(provider.list_scopes(doc).unwrap(), vec![s1, s2]);
    }

    #[test]
    fn scope_purge_tombstone_and_hard_delete_work_across_memory_and_filesystem() {
        let mem = MemoryProvider::default();
        assert_scope_purge_contract(&mem, 170);

        let root = temp_provider_dir("scope-purge");
        let fs_provider = FileSystemProvider::open(&root).unwrap();
        assert_scope_purge_contract(&fs_provider, 174);

        // Verify Tombstone survives FileSystemProvider reopen!
        let doc = document(174);
        let s1 = scope(174);
        fs_provider
            .purge_scope(doc, s1, PurgeMode::Tombstone)
            .unwrap();
        drop(fs_provider);
        let reopened = FileSystemProvider::open(&root).unwrap();
        assert!(reopened.is_scope_purged(doc, s1).unwrap());
        assert_eq!(
            reopened
                .acquire_room_lease(doc, s1, RoomLeaseOwnerId::random(), 15)
                .unwrap_err(),
            ProviderError::ScopePurged {
                document_id: doc,
                scope_id: s1,
            }
        );
    }

    fn assert_snapshot_bounded_pruning_contract<P: DurableDocumentStore>(
        provider: &P,
        advance_clock: impl Fn(u64),
        base: u8,
    ) {
        let doc = document(base);
        let scp = scope(base);
        let a1 = actor(1);
        let a2 = actor(2);

        // Append 7 changes at t=0 across 2 actors (cursors 1..=7).
        let mut all_changes = Vec::new();
        let mut prev_a1 = Vec::new();
        for seq in 1..=5u64 {
            let bytes = change_bytes(doc, scp, a1, seq, prev_a1.clone(), &format!("a1-{seq}"));
            prev_a1 = vec![change_id(&bytes)];
            provider
                .append_batch(doc, scp, std::slice::from_ref(&bytes))
                .unwrap();
            all_changes.push(bytes);
        }
        let mut prev_a2 = Vec::new();
        for seq in 1..=2u64 {
            let bytes = change_bytes(doc, scp, a2, seq, prev_a2.clone(), &format!("a2-{seq}"));
            prev_a2 = vec![change_id(&bytes)];
            provider
                .append_batch(doc, scp, std::slice::from_ref(&bytes))
                .unwrap();
            all_changes.push(bytes);
        }

        // 1. PruneChangesPolicy::Never is a no-op.
        let never_report = provider
            .prune_changes(doc, scp, PruneChangesPolicy::Never, 0)
            .unwrap();
        assert_eq!(never_report.pruned_rows, 0);
        assert_eq!(never_report.remaining_rows, 7);

        // 2. Without a covering snapshot, SnapshotAge prunes 0 rows.
        let no_snap = provider
            .prune_changes(
                doc,
                scp,
                PruneChangesPolicy::SnapshotAge {
                    min_age_secs: 0,
                    retain_tail: 0,
                },
                2,
            )
            .unwrap();
        assert_eq!(no_snap.pruned_rows, 0);
        assert_eq!(no_snap.remaining_rows, 7);

        // Persist covering snapshot at cursor 7.
        let snap1 = SnapshotRecord {
            generation: 1,
            actor_max: BTreeMap::from([(a1, 5), (a2, 2)]),
            heads: BTreeSet::from([prev_a1[0], prev_a2[0]]),
            snapshot_format_version: 4,
            canonical_state_epoch: 4,
            snapshot_blob_hash: compute_snapshot_blob_hash(4, b"covering-7"),
            snapshot_bytes: b"covering-7".to_vec(),
            ingest_cursor: 7,
        };
        assert!(provider
            .compare_and_swap_snapshot(doc, scp, 0, snap1)
            .unwrap());

        // 3. Verifier failure (corrupt snapshot) MUST refuse to prune!
        let corrupt_err = provider
            .prune_changes_with_verifier(
                doc,
                scp,
                PruneChangesPolicy::SnapshotAge {
                    min_age_secs: 0,
                    retain_tail: 0,
                },
                2,
                &|_| Err(ProviderError::CorruptStore("bad canonical cbor".into())),
            )
            .unwrap_err();
        assert!(matches!(corrupt_err, ProviderError::CorruptStore(_)));
        assert_eq!(
            provider
                .compaction_state(doc, scp)
                .unwrap()
                .pruned_through_cursor,
            0
        );
        assert_eq!(
            provider
                .load_after_cursor(doc, scp, None, 100)
                .unwrap()
                .records
                .len(),
            7
        );

        // 4. min_age_secs prevents pruning fresh rows at t=0.
        let too_fresh = provider
            .prune_changes(
                doc,
                scp,
                PruneChangesPolicy::SnapshotAge {
                    min_age_secs: 60,
                    retain_tail: 0,
                },
                2,
            )
            .unwrap();
        assert_eq!(too_fresh.pruned_rows, 0);
        assert_eq!(too_fresh.remaining_rows, 7);

        // Advance clock by 60s and append 3 fresh changes (cursors 8, 9, 10) at t=60.
        advance_clock(60);
        for seq in 6..=8u64 {
            let bytes = change_bytes(doc, scp, a1, seq, prev_a1.clone(), &format!("a1-{seq}"));
            prev_a1 = vec![change_id(&bytes)];
            provider
                .append_batch(doc, scp, std::slice::from_ref(&bytes))
                .unwrap();
            all_changes.push(bytes);
        }

        // 5. cutoff = min(snapshot=7, age=7, high_water(10) - retain_tail(4) = 6) = 6, chunk_size = 2.
        let partial = provider
            .prune_changes(
                doc,
                scp,
                PruneChangesPolicy::SnapshotAge {
                    min_age_secs: 60,
                    retain_tail: 4,
                },
                2,
            )
            .unwrap();
        assert_eq!(partial.pruned_rows, 6);
        assert_eq!(partial.pruned_through_cursor, 6);
        assert_eq!(partial.high_water_cursor, 10);
        assert_eq!(partial.remaining_rows, 4);

        let comp = provider.compaction_state(doc, scp).unwrap();
        assert_eq!(comp.pruned_through_cursor, 6);
        assert_eq!(comp.high_water_cursor, 10);
        assert_eq!(comp.pruned_actor_max.get(&a1), Some(&5));
        assert_eq!(comp.pruned_actor_max.get(&a2), Some(&1));

        // 6. Hazard 3: load_after_cursor rejects < pruned_through_cursor with CursorPruned,
        //    and succeeds at >= pruned_through_cursor.
        assert_eq!(
            provider.load_after_cursor(doc, scp, None, 10).unwrap_err(),
            ProviderError::CursorPruned {
                requested_cursor: 0,
                pruned_through_cursor: 6,
            }
        );
        assert_eq!(
            provider
                .load_after_cursor(doc, scp, Some(5), 10)
                .unwrap_err(),
            ProviderError::CursorPruned {
                requested_cursor: 5,
                pruned_through_cursor: 6,
            }
        );
        let tail = provider.load_after_cursor(doc, scp, Some(6), 10).unwrap();
        assert_eq!(tail.records.len(), 4);
        assert_eq!(tail.records[0].ingest_cursor, 7);
        assert_eq!(tail.records[3].ingest_cursor, 10);

        // 7. Prune ALL 10 rows after snapshot at cursor 10 (retain_tail = 0, min_age_secs = 0).
        let snap2 = SnapshotRecord {
            generation: 2,
            actor_max: BTreeMap::from([(a1, 8), (a2, 2)]),
            heads: BTreeSet::from([prev_a1[0], prev_a2[0]]),
            snapshot_format_version: 4,
            canonical_state_epoch: 4,
            snapshot_blob_hash: compute_snapshot_blob_hash(4, b"covering-10"),
            snapshot_bytes: b"covering-10".to_vec(),
            ingest_cursor: 10,
        };
        assert!(provider
            .compare_and_swap_snapshot(doc, scp, 1, snap2)
            .unwrap());
        let full = provider
            .prune_changes(
                doc,
                scp,
                PruneChangesPolicy::SnapshotAge {
                    min_age_secs: 0,
                    retain_tail: 0,
                },
                2,
            )
            .unwrap();
        assert_eq!(full.pruned_rows, 4);
        assert_eq!(full.pruned_through_cursor, 10);
        assert_eq!(full.high_water_cursor, 10);
        assert_eq!(full.remaining_rows, 0);

        // 8. Hazard 2: latest_ingest_cursor NEVER regresses below high_water_cursor (10)!
        assert_eq!(provider.latest_ingest_cursor(doc, scp).unwrap(), Some(10));

        // 9. Hazard 1: Resubmitting an already-pruned change does NOT re-insert a duplicate row!
        let dup_receipt = provider
            .append_batch(doc, scp, std::slice::from_ref(&all_changes[0]))
            .unwrap();
        assert!(dup_receipt.inserted_ids.is_empty());
        assert_eq!(dup_receipt.existing_ids, vec![change_id(&all_changes[0])]);
        assert_eq!(dup_receipt.next_cursor, 10);
        assert!(provider
            .load_after_cursor(doc, scp, Some(10), 10)
            .unwrap()
            .records
            .is_empty());

        // 10. New change after full prune gets monotonic cursor 11!
        let c11 = change_bytes(doc, scp, a1, 9, prev_a1.clone(), "a1-9-post-prune");
        let r11 = provider
            .append_batch(doc, scp, std::slice::from_ref(&c11))
            .unwrap();
        assert_eq!(r11.inserted_ids, vec![change_id(&c11)]);
        assert_eq!(r11.next_cursor, 11);
        assert_eq!(provider.latest_ingest_cursor(doc, scp).unwrap(), Some(11));
        let post_page = provider.load_after_cursor(doc, scp, Some(10), 10).unwrap();
        assert_eq!(post_page.records.len(), 1);
        assert_eq!(post_page.records[0].ingest_cursor, 11);
    }

    #[test]
    fn snapshot_bounded_pruning_works_across_memory_and_filesystem() {
        let mem = MemoryProvider::default();
        assert_snapshot_bounded_pruning_contract(&mem, |s| mem.advance_clock_secs(s), 180);

        let root = temp_provider_dir("prune-changes");
        let fs_provider = FileSystemProvider::open(&root).unwrap();
        assert_snapshot_bounded_pruning_contract(
            &fs_provider,
            |s| fs_provider.advance_clock_secs(s),
            184,
        );

        // Reopen FileSystemProvider and verify compaction watermark, cursor monotonicity,
        // CursorPruned, pruned_actor_max guard, and sealed-scope cursor check all survive restart!
        let doc = document(184);
        let scp = scope(184);
        drop(fs_provider);
        let reopened = FileSystemProvider::open(&root).unwrap();
        assert_eq!(reopened.latest_ingest_cursor(doc, scp).unwrap(), Some(11));
        let comp = reopened.compaction_state(doc, scp).unwrap();
        assert_eq!(comp.pruned_through_cursor, 10);
        assert_eq!(comp.high_water_cursor, 10);
        assert_eq!(comp.pruned_actor_max.get(&actor(1)), Some(&8));
        assert_eq!(comp.pruned_actor_max.get(&actor(2)), Some(&2));
        assert_eq!(
            reopened
                .load_after_cursor(doc, scp, Some(9), 10)
                .unwrap_err(),
            ProviderError::CursorPruned {
                requested_cursor: 9,
                pruned_through_cursor: 10,
            }
        );
        let surviving = reopened.load_after_cursor(doc, scp, Some(10), 10).unwrap();
        assert_eq!(surviving.records.len(), 1);
        assert_eq!(surviving.records[0].ingest_cursor, 11);
        // Sealing at cursor 11 succeeds and survives another reopen!
        reopened
            .seal_scope(ScopeSealRecord {
                document_id: doc,
                scope_id: scp,
                sealed_state_hash: KernelStateHash::from_bytes([0xee; 32]),
                sealed_heads: BTreeSet::from([surviving.records[0].change_id]),
                sealed_ingest_cursor: 11,
                successor_document_id: doc,
                successor_scope_id: scope(185),
                successor_id_map: None,
                seal_reason: SealReason::default(),
            })
            .unwrap();
        drop(reopened);
        let reopened2 = FileSystemProvider::open(&root).unwrap();
        assert!(reopened2
            .read_scope_lineage(doc, scp)
            .unwrap()
            .seal
            .is_some());
    }

    #[test]
    fn pruned_actor_max_binary_codec_round_trip_and_strict_validation() {
        let map = BTreeMap::from([(actor(1), 42u64), (actor(7), 999u64), (actor(250), 1u64)]);
        let encoded = encode_pruned_actor_max(&map).unwrap();
        assert_eq!(encoded.len(), 4 + 3 * 24);
        assert_eq!(decode_pruned_actor_max(&encoded).unwrap(), map);
        assert_eq!(decode_pruned_actor_max(&[]).unwrap(), BTreeMap::new());
        assert_eq!(
            decode_pruned_actor_max(&encode_pruned_actor_max(&BTreeMap::new()).unwrap()).unwrap(),
            BTreeMap::new()
        );
        // Truncated header / body rejected.
        assert!(matches!(
            decode_pruned_actor_max(&[0, 0]),
            Err(ProviderError::CorruptStore(_))
        ));
        assert!(matches!(
            decode_pruned_actor_max(&encoded[..encoded.len() - 1]),
            Err(ProviderError::CorruptStore(_))
        ));
        // Unsorted / duplicate actor id rejected.
        let mut swapped = encoded.clone();
        let first = swapped[4..28].to_vec();
        let second = swapped[28..52].to_vec();
        swapped[4..28].copy_from_slice(&second);
        swapped[28..52].copy_from_slice(&first);
        assert!(matches!(
            decode_pruned_actor_max(&swapped),
            Err(ProviderError::CorruptStore(_))
        ));
    }

    #[test]
    fn any_provider_delegates_leases_purge_and_pruning() {
        let mem = MemoryProvider::default();
        let any_mem = AnyProvider::Memory(mem.clone());
        assert_room_lease_lifecycle_contract(&any_mem, |s| mem.advance_clock_secs(s), 190);
        assert_scope_purge_contract(&any_mem, 194);
        assert_snapshot_bounded_pruning_contract(&any_mem, |s| mem.advance_clock_secs(s), 198);

        let root = temp_provider_dir("any-provider-ops");
        let fs_inner = FileSystemProvider::open(&root).unwrap();
        let any_fs = AnyProvider::FileSystem(fs_inner.clone());
        assert_room_lease_lifecycle_contract(&any_fs, |s| fs_inner.advance_clock_secs(s), 202);
        assert_scope_purge_contract(&any_fs, 206);
        assert_snapshot_bounded_pruning_contract(&any_fs, |s| fs_inner.advance_clock_secs(s), 210);
    }

    #[cfg(feature = "postgres")]
    #[test]
    fn postgres_sql_never_calls_multi_arg_pg_catalog_unnest_and_uses_rows_from() {
        fn assert_no_multi_arg_qualified_unnest(label: &str, sql: &str) {
            let lower = sql.to_ascii_lowercase();
            let needle = "pg_catalog.unnest(";
            let mut search_from = 0usize;
            while let Some(rel) = lower[search_from..].find(needle) {
                let args_start = search_from + rel + needle.len();
                let mut depth = 1usize;
                let mut found_close = false;
                for (offset, ch) in lower[args_start..].char_indices() {
                    match ch {
                        '(' => depth += 1,
                        ')' => {
                            depth -= 1;
                            if depth == 0 {
                                let args = &sql[args_start..args_start + offset];
                                assert!(
                                    !args.contains(','),
                                    "PostgresSql::{label} must not call multi-argument pg_catalog.unnest(...): {sql}"
                                );
                                search_from = args_start + offset + 1;
                                found_close = true;
                                break;
                            }
                        }
                        _ => {}
                    }
                }
                assert!(
                    found_close,
                    "unbalanced parens in pg_catalog.unnest(...) inside PostgresSql::{label}: {sql}"
                );
            }
        }

        for schema in [None, Some(PostgresSchema::new("arca9").unwrap())] {
            let sql = PostgresSql::new(schema);
            assert!(
                sql.renew_room_leases.contains(
                    "FROM ROWS FROM (pg_catalog.unnest($1::bytea[]), pg_catalog.unnest($2::bytea[]), pg_catalog.unnest($3::bigint[]))"
                ),
                "renew_room_leases must use ROWS FROM with 1-arg pg_catalog.unnest calls: {}",
                sql.renew_room_leases
            );
            let PostgresSql {
                schema: _,
                schema_ddl,
                lock_scope,
                read_write_state_unfenced,
                read_write_state_fenced,
                read_snapshot_cas_state_unfenced,
                read_snapshot_cas_state_fenced,
                insert_changes_prefix,
                change_by_id,
                change_by_actor_clock,
                load_actor_range,
                load_by_ids,
                load_after_cursor,
                latest_ingest_cursor,
                read_latest_snapshot,
                read_snapshot_by_generation,
                snapshot_exists_by_generation,
                latest_generation,
                insert_snapshot,
                upsert_latest_snapshot,
                prune_old_snapshots,
                insert_checkpoint,
                list_checkpoints,
                read_checkpoint,
                delete_checkpoint,
                read_predecessor,
                read_seal,
                read_successor_id_map,
                insert_predecessor,
                insert_seal,
                list_scopes,
                acquire_room_lease,
                renew_room_leases,
                release_room_lease,
                has_active_room_lease,
                verify_room_lease,
                is_scope_purged,
                delete_changes_for_scope,
                delete_checkpoints_for_scope,
                delete_latest_snapshot_for_scope,
                delete_snapshots_for_scope,
                delete_predecessor_for_scope,
                delete_seal_for_scope,
                delete_compaction_for_scope,
                delete_lease_for_scope,
                upsert_purged_scope,
                delete_purged_scope,
                read_compaction_state,
                first_unexpired_cursor,
                delete_changes_chunk,
                upsert_compaction_state,
                count_remaining_changes,
                read_room_lease_retry_after_ms,
                read_provider_log_id,
                init_provider_log_id,
                read_scope_last_purge_cursor,
                latest_global_feed_cursor,
                load_global_feed_after_cursor,
                load_global_feed_filtered_after_cursor,
                insert_feed_change_prefix,
                insert_feed_seal,
                insert_feed_purge,
                delete_feed_changes_for_scope,
                delete_client_ops_for_scope,
                lookup_client_operation,
                insert_client_operation,
            } = &sql;

            let statements: [(&str, &str); 65] = [
                ("schema_ddl", schema_ddl),
                ("lock_scope", lock_scope),
                ("read_write_state_unfenced", read_write_state_unfenced),
                ("read_write_state_fenced", read_write_state_fenced),
                (
                    "read_snapshot_cas_state_unfenced",
                    read_snapshot_cas_state_unfenced,
                ),
                (
                    "read_snapshot_cas_state_fenced",
                    read_snapshot_cas_state_fenced,
                ),
                ("insert_changes_prefix", insert_changes_prefix),
                ("change_by_id", change_by_id),
                ("change_by_actor_clock", change_by_actor_clock),
                ("load_actor_range", load_actor_range),
                ("load_by_ids", load_by_ids),
                ("load_after_cursor", load_after_cursor),
                ("latest_ingest_cursor", latest_ingest_cursor),
                ("read_latest_snapshot", read_latest_snapshot),
                ("read_snapshot_by_generation", read_snapshot_by_generation),
                (
                    "snapshot_exists_by_generation",
                    snapshot_exists_by_generation,
                ),
                ("latest_generation", latest_generation),
                ("insert_snapshot", insert_snapshot),
                ("upsert_latest_snapshot", upsert_latest_snapshot),
                ("prune_old_snapshots", prune_old_snapshots),
                ("insert_checkpoint", insert_checkpoint),
                ("list_checkpoints", list_checkpoints),
                ("read_checkpoint", read_checkpoint),
                ("delete_checkpoint", delete_checkpoint),
                ("read_predecessor", read_predecessor),
                ("read_seal", read_seal),
                ("read_successor_id_map", read_successor_id_map),
                ("insert_predecessor", insert_predecessor),
                ("insert_seal", insert_seal),
                ("list_scopes", list_scopes),
                ("acquire_room_lease", acquire_room_lease),
                ("renew_room_leases", renew_room_leases),
                ("release_room_lease", release_room_lease),
                ("has_active_room_lease", has_active_room_lease),
                ("verify_room_lease", verify_room_lease),
                ("is_scope_purged", is_scope_purged),
                ("delete_changes_for_scope", delete_changes_for_scope),
                ("delete_checkpoints_for_scope", delete_checkpoints_for_scope),
                (
                    "delete_latest_snapshot_for_scope",
                    delete_latest_snapshot_for_scope,
                ),
                ("delete_snapshots_for_scope", delete_snapshots_for_scope),
                ("delete_predecessor_for_scope", delete_predecessor_for_scope),
                ("delete_seal_for_scope", delete_seal_for_scope),
                ("delete_compaction_for_scope", delete_compaction_for_scope),
                ("delete_lease_for_scope", delete_lease_for_scope),
                ("upsert_purged_scope", upsert_purged_scope),
                ("delete_purged_scope", delete_purged_scope),
                ("read_compaction_state", read_compaction_state),
                ("first_unexpired_cursor", first_unexpired_cursor),
                ("delete_changes_chunk", delete_changes_chunk),
                ("upsert_compaction_state", upsert_compaction_state),
                ("count_remaining_changes", count_remaining_changes),
                (
                    "read_room_lease_retry_after_ms",
                    read_room_lease_retry_after_ms,
                ),
                ("read_provider_log_id", read_provider_log_id),
                ("init_provider_log_id", init_provider_log_id),
                ("read_scope_last_purge_cursor", read_scope_last_purge_cursor),
                ("latest_global_feed_cursor", latest_global_feed_cursor),
                (
                    "load_global_feed_after_cursor",
                    load_global_feed_after_cursor,
                ),
                (
                    "load_global_feed_filtered_after_cursor",
                    load_global_feed_filtered_after_cursor,
                ),
                ("insert_feed_change_prefix", insert_feed_change_prefix),
                ("insert_feed_seal", insert_feed_seal),
                ("insert_feed_purge", insert_feed_purge),
                (
                    "delete_feed_changes_for_scope",
                    delete_feed_changes_for_scope,
                ),
                ("delete_client_ops_for_scope", delete_client_ops_for_scope),
                ("lookup_client_operation", lookup_client_operation),
                ("insert_client_operation", insert_client_operation),
            ];
            for (label, stmt) in statements {
                assert_no_multi_arg_qualified_unnest(label, stmt);
            }
        }
    }

    #[test]
    fn filesystem_prune_mid_batch_error_invalidates_hydrated_cache() {
        let root = temp_provider_dir("fs-prune-mid-batch-err");
        let provider = FileSystemProvider::open(&root).unwrap();
        let doc = document(214);
        let scp = scope(214);
        let a1 = actor(1);

        let c1 = change_bytes(doc, scp, a1, 1, Vec::new(), "c1");
        let c1_id = change_id(&c1);
        let c2 = change_bytes(doc, scp, a1, 2, vec![c1_id], "c2");
        let c2_id = change_id(&c2);
        let c3 = change_bytes(doc, scp, a1, 3, vec![c2_id], "c3");
        let c3_id = change_id(&c3);
        provider.append_batch(doc, scp, &[c1]).unwrap();
        provider.append_batch(doc, scp, &[c2]).unwrap();
        provider.append_batch(doc, scp, &[c3]).unwrap();

        assert!(provider
            .compare_and_swap_snapshot(
                doc,
                scp,
                0,
                SnapshotRecord {
                    generation: 1,
                    actor_max: BTreeMap::from([(a1, 3)]),
                    heads: BTreeSet::from([c3_id]),
                    snapshot_format_version: 4,
                    canonical_state_epoch: 4,
                    snapshot_blob_hash: compute_snapshot_blob_hash(4, b"covering-3"),
                    snapshot_bytes: b"covering-3".to_vec(),
                    ingest_cursor: 3,
                },
            )
            .unwrap());

        // Replace c2's .bin file with a directory so fs::remove_file fails mid-batch
        // AFTER compaction.cbor and accepted.log were mutated and c1 was removed.
        let scope_dir = provider.scope_dir(doc, scp);
        let c2_path = change_file_path(&scope_dir, c2_id);
        fs::remove_file(&c2_path).unwrap();
        fs::create_dir(&c2_path).unwrap();

        let err = provider
            .prune_changes_with_verifier(
                doc,
                scp,
                PruneChangesPolicy::SnapshotAge {
                    min_age_secs: 0,
                    retain_tail: 1,
                },
                10,
                &|_| Ok(()),
            )
            .unwrap_err();
        assert!(
            matches!(err, ProviderError::Io(_)),
            "expected Io error removing directory, got {err:?}"
        );

        // Cache must have been invalidated (`state.hydrated = false`), so subsequent reads
        // rehydrate from disk and observe the durable compaction watermark (`pruned_through = 2`).
        let comp = provider.compaction_state(doc, scp).unwrap();
        assert_eq!(comp.pruned_through_cursor, 2);
        assert_eq!(
            provider
                .load_after_cursor(doc, scp, Some(0), 10)
                .unwrap_err(),
            ProviderError::CursorPruned {
                requested_cursor: 0,
                pruned_through_cursor: 2,
            }
        );
        let surviving = provider.load_after_cursor(doc, scp, Some(2), 10).unwrap();
        assert_eq!(surviving.records.len(), 1);
        assert_eq!(surviving.records[0].change_id, c3_id);

        let _ = fs::remove_dir(&c2_path);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn filesystem_hard_delete_does_not_evict_scope_lock_while_concurrent_holder_exists() {
        let root = temp_provider_dir("fs-hard-delete-lock-race");
        let provider = FileSystemProvider::open(&root).unwrap();
        let doc = document(215);
        let scp = scope(215);
        let c1 = change_bytes(doc, scp, actor(1), 1, Vec::new(), "race");
        provider.append_batch(doc, scp, &[c1]).unwrap();

        // Simulate a concurrent writer that already fetched the scope's Arc<Mutex<FileScopeState>>.
        let held_lock = provider.scope_state(doc, scp).unwrap();

        // HardDelete removes the directory on disk, but MUST NOT evict the map entry while
        // `held_lock` is still referenced by another thread!
        provider
            .purge_scope(doc, scp, PurgeMode::HardDelete)
            .unwrap();

        let next_lock = provider.scope_state(doc, scp).unwrap();
        assert!(
            Arc::ptr_eq(&held_lock, &next_lock),
            "concurrent writer after HardDelete must share the same per-scope Mutex Arc"
        );

        // Once no other holder exists, HardDelete reclaims the map entry cleanly.
        drop(held_lock);
        drop(next_lock);
        provider
            .purge_scope(doc, scp, PurgeMode::HardDelete)
            .unwrap();
        assert!(
            provider.existing_scope_state(doc, scp).unwrap().is_none(),
            "idle map entry must be removed when no concurrent holder exists"
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn seal_successor_id_map_persists_across_memory_filesystem_and_any_provider() {
        let map_bytes = vec![0x85, 0x01, 0x80, 0x80, 0x80, 0x80];
        let doc = document(220);
        let scp = scope(220);
        let succ_doc = document(221);
        let succ_scp = scope(221);

        // 1. MemoryProvider + AnyProvider round-trip (with and without successor_id_map).
        let mem = AnyProvider::Memory(MemoryProvider::default());
        assert_eq!(mem.read_seal_record(doc, scp).unwrap(), None);
        assert_eq!(mem.read_successor_id_map(doc, scp).unwrap(), None);
        let seal_with_map = sample_seal_record(doc, scp, succ_doc, succ_scp, 0, 0xaa)
            .with_successor_id_map(map_bytes.clone());
        mem.seal_scope(seal_with_map.clone()).unwrap();
        assert_eq!(
            mem.read_seal_record(doc, scp).unwrap(),
            Some(seal_with_map.clone())
        );
        assert_eq!(
            mem.read_successor_id_map(doc, scp).unwrap(),
            Some(map_bytes.clone())
        );
        assert_eq!(
            mem.read_scope_lineage(doc, scp).unwrap().seal,
            Some(seal_with_map.clone())
        );

        // 2. FileSystemProvider round-trip across reopen, purge, corruption, and legacy seal without map.
        let root = temp_provider_dir("seal-id-map");
        {
            let fs_p = FileSystemProvider::open(&root).unwrap();
            fs_p.seal_scope(seal_with_map.clone()).unwrap();
            assert_eq!(
                fs_p.read_seal_record(doc, scp).unwrap(),
                Some(seal_with_map.clone())
            );
            assert_eq!(
                fs_p.read_successor_id_map(doc, scp).unwrap(),
                Some(map_bytes.clone())
            );

            // Also seal a second scope WITHOUT successor_id_map (legacy compatibility).
            let legacy_scp = scope(222);
            let legacy_seal = sample_seal_record(doc, legacy_scp, succ_doc, succ_scp, 0, 0xbb);
            fs_p.seal_scope(legacy_seal.clone()).unwrap();
            assert!(!seal_id_map_path(&fs_p.scope_dir(doc, legacy_scp)).exists());
            assert_eq!(fs_p.read_successor_id_map(doc, legacy_scp).unwrap(), None);
            assert_eq!(
                fs_p.read_seal_record(doc, legacy_scp).unwrap(),
                Some(legacy_seal)
            );
        }

        // Reopen fresh (unhydrated!) and read via direct unhydrated paths AND hydrated lineage path.
        let reopened = FileSystemProvider::open(&root).unwrap();
        assert_eq!(
            reopened.read_successor_id_map(doc, scp).unwrap(),
            Some(map_bytes.clone())
        );
        assert_eq!(
            reopened.read_seal_record(doc, scp).unwrap(),
            Some(seal_with_map.clone())
        );
        assert_eq!(
            reopened.read_scope_lineage(doc, scp).unwrap().seal,
            Some(seal_with_map)
        );
        assert_eq!(
            reopened.read_successor_id_map(doc, scope(222)).unwrap(),
            None
        );

        // Tampering with seal_id_map.bin is caught by checksum validation.
        let map_path = seal_id_map_path(&reopened.scope_dir(doc, scp));
        drop(reopened);
        let mut tampered = fs::read(&map_path).unwrap();
        let last = tampered.len() - 1;
        tampered[last] ^= 0xff;
        fs::write(&map_path, &tampered).unwrap();
        let reopened_tampered = FileSystemProvider::open(&root).unwrap();
        assert!(matches!(
            reopened_tampered.read_successor_id_map(doc, scp),
            Err(ProviderError::CorruptStore(_))
        ));
        assert!(matches!(
            reopened_tampered.read_seal_record(doc, scp),
            Err(ProviderError::CorruptStore(_))
        ));

        // Purge deletes seal_id_map.bin too.
        reopened_tampered
            .purge_scope(doc, scp, PurgeMode::Tombstone)
            .unwrap();
        assert!(!map_path.exists());
        assert_eq!(
            reopened_tampered.read_successor_id_map(doc, scp).unwrap(),
            None
        );

        // A crash-leftover seal_id_map.bin without seal.meta is never exposed as a sealed scope map.
        let orphan_scp = scope(223);
        let orphan_dir = reopened_tampered.scope_dir(doc, orphan_scp);
        write_filesystem_seal_id_map(&orphan_dir, doc, orphan_scp, &map_bytes).unwrap();
        assert_eq!(
            reopened_tampered
                .read_successor_id_map(doc, orphan_scp)
                .unwrap(),
            None
        );

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn adr0030_checkpoints_pinned_retention_seal_reason_and_purge_order() {
        // 1. Verify schema-qualified Postgres DDL & SQL statements for ADR-0030.
        let schema = PostgresSchema::new("arca9").unwrap();
        let ddl = schema_sql_for(Some(&schema));
        assert!(ddl.contains(r#"CREATE TABLE IF NOT EXISTS "arca9"."arca_checkpoints""#));
        assert!(ddl.contains(
            r#"REFERENCES "arca9"."arca_snapshots" (document_id, scope_id, generation)"#
        ));
        assert!(ddl.contains("ON DELETE RESTRICT"));
        assert!(ddl.contains(
            "ALTER TABLE \"arca9\".\"arca_sealed_scopes\"\n    ADD COLUMN IF NOT EXISTS restored_checkpoint_id BYTEA;"
        ));
        assert!(ddl.contains(
            "ALTER TABLE \"arca9\".\"arca_sealed_scopes\"\n    ADD COLUMN IF NOT EXISTS restored_state_hash BYTEA;"
        ));

        let sql = PostgresSql::new(Some(schema));
        assert!(sql
            .prune_old_snapshots
            .contains(r#"AND NOT EXISTS ( SELECT 1 FROM "arca9"."arca_checkpoints" c"#));
        // `purge_scope` executes `delete_checkpoints_for_scope` strictly BEFORE `delete_snapshots_for_scope`
        // so `ON DELETE RESTRICT` never blocks administrative scope purge.
        assert!(sql
            .delete_checkpoints_for_scope
            .contains(r#"DELETE FROM "arca9"."arca_checkpoints""#));
        assert!(sql
            .delete_snapshots_for_scope
            .contains(r#"DELETE FROM "arca9"."arca_snapshots""#));
        assert_eq!(schema_sql_for(None), POSTGRES_SCHEMA);

        // 2. Shared MemoryProvider + FileSystemProvider checkpoint/pinning/retention/purge contract.
        fn make_snap(gen: u64, cursor: u64) -> SnapshotRecord {
            let bytes = vec![gen as u8; 32];
            SnapshotRecord {
                generation: gen,
                actor_max: BTreeMap::from([(actor(1), cursor)]),
                heads: BTreeSet::from([ChangeId::from_bytes([gen as u8; 32])]),
                snapshot_format_version: 4,
                canonical_state_epoch: 4,
                snapshot_blob_hash: compute_snapshot_blob_hash(4, &bytes),
                snapshot_bytes: bytes,
                ingest_cursor: cursor,
            }
        }

        fn verify_checkpoint_provider<P: DurableDocumentStore>(
            provider: &P,
            doc: DocumentId,
            scp: ScopeId,
        ) {
            // Persist gen 1 and pin it with a checkpoint.
            let s1 = make_snap(1, 10);
            assert!(provider
                .compare_and_swap_snapshot(doc, scp, 0, s1.clone())
                .unwrap());
            let ckpt1_id = CheckpointId::from_bytes([0x11; 16]);
            let ckpt1 = CheckpointRecord {
                document_id: doc,
                scope_id: scp,
                checkpoint_id: ckpt1_id,
                snapshot_generation: 1,
                state_hash: KernelStateHash::from_bytes([0xa1; 32]),
                ingest_cursor: 10,
                label: "v1-pinned".into(),
                created_by: Some("user:alice".into()),
                created_at_unix_secs: 1_765_000_001,
            };
            assert_eq!(provider.create_checkpoint(ckpt1.clone()).unwrap(), ckpt1);

            // Creating a checkpoint referencing a missing generation fails with SnapshotNotFound.
            let missing_gen = CheckpointRecord {
                checkpoint_id: CheckpointId::from_bytes([0x99; 16]),
                snapshot_generation: 99,
                ..ckpt1.clone()
            };
            assert!(matches!(
                provider.create_checkpoint(missing_gen),
                Err(ProviderError::SnapshotNotFound { generation: 99, .. })
            ));

            // Advance through generations 2, 3, 4 under KeepLatest(2):
            // gen 2 MUST be pruned, gen 3 & 4 retained as latest 2, AND gen 1 MUST survive because pinned!
            let s2 = make_snap(2, 20);
            let s3 = make_snap(3, 30);
            let s4 = make_snap(4, 40);
            assert!(provider.compare_and_swap_snapshot(doc, scp, 1, s2).unwrap());
            assert!(provider
                .compare_and_swap_snapshot(doc, scp, 2, s3.clone())
                .unwrap());
            assert!(provider
                .compare_and_swap_snapshot(doc, scp, 3, s4.clone())
                .unwrap());

            assert_eq!(
                provider.read_snapshot_by_generation(doc, scp, 1).unwrap(),
                Some(s1.clone()),
                "pinned snapshot generation 1 must survive KeepLatest(2)"
            );
            assert_eq!(
                provider.read_snapshot_by_generation(doc, scp, 2).unwrap(),
                None,
                "unpinned snapshot generation 2 must be pruned by KeepLatest(2)"
            );
            assert_eq!(
                provider.read_snapshot_by_generation(doc, scp, 3).unwrap(),
                Some(s3)
            );
            assert_eq!(
                provider.read_snapshot_by_generation(doc, scp, 4).unwrap(),
                Some(s4)
            );

            // Second checkpoint on gen 4 -> list_checkpoints ordered ascending by (generation, checkpoint_id).
            let ckpt2_id = CheckpointId::from_bytes([0x22; 16]);
            let ckpt2 = CheckpointRecord {
                checkpoint_id: ckpt2_id,
                snapshot_generation: 4,
                state_hash: KernelStateHash::from_bytes([0xa4; 32]),
                ingest_cursor: 40,
                label: "v4".into(),
                created_by: None,
                created_at_unix_secs: 1_765_000_004,
                ..ckpt1.clone()
            };
            provider.create_checkpoint(ckpt2.clone()).unwrap();
            assert_eq!(
                provider.list_checkpoints(doc, scp).unwrap(),
                vec![ckpt1.clone(), ckpt2.clone()]
            );
            assert_eq!(
                provider.read_checkpoint(doc, scp, ckpt1_id).unwrap(),
                Some(ckpt1)
            );

            // Delete ckpt1 -> true first time, idempotent false second time; advancing to gen 5 now prunes gen 1!
            assert!(provider.delete_checkpoint(doc, scp, ckpt1_id).unwrap());
            assert!(!provider.delete_checkpoint(doc, scp, ckpt1_id).unwrap());
            assert!(provider
                .compare_and_swap_snapshot(doc, scp, 4, make_snap(5, 50))
                .unwrap());
            assert_eq!(
                provider.read_snapshot_by_generation(doc, scp, 1).unwrap(),
                None,
                "unpinned snapshot generation 1 must be reclaimed after checkpoint deletion"
            );
            assert_eq!(
                provider
                    .read_snapshot_by_generation(doc, scp, 4)
                    .unwrap()
                    .map(|s| s.generation),
                Some(4)
            );

            // Lease fencing rejects stale lease on create/delete checkpoint.
            let lease_a = provider
                .acquire_room_lease(doc, scp, RoomLeaseOwnerId::from_bytes([0xaa; 16]), 30)
                .unwrap();
            let stale_lease = RoomLease {
                fencing_generation: lease_a.fencing_generation + 99,
                ..lease_a
            };
            assert!(matches!(
                provider.delete_checkpoint_fenced(doc, scp, ckpt2_id, Some(&stale_lease)),
                Err(ProviderError::LeaseLost { .. })
            ));

            // Purge succeeds cleanly even while ckpt2 pins gen 4 (FK-safe order!).
            provider
                .purge_scope(doc, scp, PurgeMode::Tombstone)
                .unwrap();
            assert!(matches!(
                provider.create_checkpoint(ckpt2),
                Err(ProviderError::ScopePurged { .. })
            ));
        }

        let keep_2 = SnapshotRetention::KeepLatest(NonZeroUsize::new(2).unwrap());
        let mem = MemoryProvider::default().with_snapshot_retention(keep_2);
        verify_checkpoint_provider(&mem, document(230), scope(230));

        let root = temp_provider_dir("adr0030-checkpoints");
        let fs_p = FileSystemProvider::open(&root)
            .unwrap()
            .with_snapshot_retention(keep_2);
        verify_checkpoint_provider(&fs_p, document(231), scope(231));

        // Verify FileSystemProvider checkpoint + SealReason::CheckpointRestore survive reopen!
        let doc2 = document(232);
        let scp2 = scope(232);
        let s1 = make_snap(1, 5);
        fs_p.compare_and_swap_snapshot(doc2, scp2, 0, s1.clone())
            .unwrap();
        let ckpt_id = CheckpointId::from_bytes([0x55; 16]);
        let ckpt = CheckpointRecord {
            document_id: doc2,
            scope_id: scp2,
            checkpoint_id: ckpt_id,
            snapshot_generation: 1,
            state_hash: KernelStateHash::from_bytes([0x5a; 32]),
            ingest_cursor: 5,
            label: "before-restore".into(),
            created_by: Some("svc:restore".into()),
            created_at_unix_secs: 1_765_000_100,
        };
        fs_p.create_checkpoint(ckpt.clone()).unwrap();
        let seal = ScopeSealRecord {
            document_id: doc2,
            scope_id: scp2,
            successor_document_id: doc2,
            successor_scope_id: scope(233),
            sealed_state_hash: KernelStateHash::from_bytes([0x6a; 32]),
            sealed_heads: BTreeSet::from([ChangeId::from_bytes([0x6b; 32])]),
            sealed_ingest_cursor: 0,
            successor_id_map: None,
            seal_reason: SealReason::CheckpointRestore {
                checkpoint_id: ckpt_id,
                restored_state_hash: KernelStateHash::from_bytes([0x5a; 32]),
            },
        };
        fs_p.seal_scope(seal.clone()).unwrap();
        drop(fs_p);

        let reopened = FileSystemProvider::open(&root)
            .unwrap()
            .with_snapshot_retention(keep_2);
        assert_eq!(reopened.list_checkpoints(doc2, scp2).unwrap(), vec![ckpt]);
        assert_eq!(
            reopened.read_snapshot_by_generation(doc2, scp2, 1).unwrap(),
            Some(s1)
        );
        assert_eq!(reopened.read_seal_record(doc2, scp2).unwrap(), Some(seal));
        let _ = fs::remove_dir_all(&root);
    }

    fn assert_global_feed_log_id_and_client_op_contract<P: DurableDocumentStore>(
        provider: &P,
        base: u8,
    ) {
        let doc1 = document(base);
        let doc2 = document(base + 1);
        let s1 = scope(base);
        let s2 = scope(base + 1);
        let s_succ = scope(base + 2);

        let prov_log_id = provider.provider_log_id().unwrap();
        assert_ne!(prov_log_id, LogId::from_bytes([0u8; 16]));
        assert_eq!(provider.provider_log_id().unwrap(), prov_log_id);
        let scope1_log_before = provider.scope_log_id(doc1, s1).unwrap();
        assert_eq!(provider.scope_log_id(doc1, s1).unwrap(), scope1_log_before);
        // Must not materialize phantom scope on log_id read.
        assert!(provider.list_scopes(doc1).unwrap().is_empty());

        let c1_raw = change_bytes(doc1, s1, actor(1), 1, Vec::new(), "d1-c1");
        let c1 = Arc::new(ChangeRecord::decode(&c1_raw).unwrap());
        let c2_raw = change_bytes(doc2, s2, actor(2), 1, Vec::new(), "d2-c1");
        let c2 = Arc::new(ChangeRecord::decode(&c2_raw).unwrap());

        // Atomic client_operation_id persistence + deduplication.
        let r1 = provider
            .append_validated_batch_fenced_with_op_id(
                doc1,
                s1,
                &[Arc::clone(&c1)],
                None,
                Some("op-1"),
            )
            .unwrap();
        assert!(r1.deduplicated.is_none());
        assert_eq!(r1.receipt.inserted_ids, vec![c1.id()]);
        assert_eq!(
            provider.lookup_client_operation(doc1, s1, "op-1").unwrap(),
            Some(ClientOperationRecord {
                client_operation_id: "op-1".into(),
                accepted_change_ids: vec![c1.id()],
                resulting_ingest_cursor: r1.receipt.next_cursor,
            })
        );
        // Repeating op-1 returns original deduplicated Ack without inserting new changes.
        let r1_dup = provider
            .append_validated_batch_fenced_with_op_id(
                doc1,
                s1,
                &[Arc::clone(&c1)],
                None,
                Some("op-1"),
            )
            .unwrap();
        assert!(r1_dup.deduplicated.is_some());
        assert!(r1_dup.receipt.inserted_ids.is_empty());
        assert_eq!(r1_dup.receipt.existing_ids, vec![c1.id()]);

        // Scope log id unchanged across normal writes.
        assert_eq!(provider.scope_log_id(doc1, s1).unwrap(), scope1_log_before);

        // Append on doc2, seal doc1, purge doc2 -> all ordered in global feed.
        provider
            .append_validated_batch(doc2, s2, &[Arc::clone(&c2)])
            .unwrap();
        let seal = ScopeSealRecord {
            document_id: doc1,
            scope_id: s1,
            sealed_state_hash: KernelStateHash::from_bytes([0x33; 32]),
            sealed_heads: BTreeSet::from([c1.id()]),
            sealed_ingest_cursor: r1.receipt.next_cursor,
            successor_document_id: doc1,
            successor_scope_id: s_succ,
            successor_id_map: None,
            seal_reason: SealReason::LimitOrCompaction,
        };
        provider.seal_scope(seal).unwrap();
        let scope2_log_before = provider.scope_log_id(doc2, s2).unwrap();
        provider
            .purge_scope(doc2, s2, PurgeMode::HardDelete)
            .unwrap();
        let scope2_log_after = provider.scope_log_id(doc2, s2).unwrap();
        assert_ne!(
            scope2_log_before, scope2_log_after,
            "HardDelete purge must rotate scope_log_id so stale cursors mismatch"
        );

        let all = provider
            .load_global_feed_after_cursor(None, None, 100)
            .unwrap();
        assert_eq!(all.provider_log_id, prov_log_id);
        // doc2's Change was scrubbed by purge, leaving doc1 Change + doc1 Seal + doc2 ScopePurged.
        assert_eq!(all.events.len(), 3);
        assert!(
            matches!(all.events[0].kind, GlobalFeedEventKind::Change { change_id, .. } if change_id == c1.id())
        );
        assert!(matches!(
            all.events[1].kind,
            GlobalFeedEventKind::ScopeSealed { successor_scope_id, .. } if successor_scope_id == s_succ
        ));
        assert!(matches!(
            all.events[2].kind,
            GlobalFeedEventKind::ScopePurged {
                mode: PurgeMode::HardDelete
            }
        ));
        assert!(all.events[0].global_cursor < all.events[1].global_cursor);
        assert!(all.events[1].global_cursor < all.events[2].global_cursor);

        // An exclusive seek into the gap left by the purge resumes at the seal.
        let gap = all.events[1].global_cursor - 1;
        assert!(gap > all.events[0].global_cursor);
        let resumed = provider
            .load_global_feed_after_cursor(Some(gap), None, 1)
            .unwrap();
        assert_eq!(resumed.events, vec![all.events[1].clone()]);
        assert_eq!(resumed.next_cursor, Some(all.events[1].global_cursor));
        let head = all.events[2].global_cursor;
        let at_head = provider
            .load_global_feed_after_cursor(Some(head), None, 1)
            .unwrap();
        assert!(at_head.events.is_empty());
        assert_eq!(at_head.next_cursor, Some(head));

        // Document filter returns only doc1 events and advances cursor cleanly.
        let filter = BTreeSet::from([doc1]);
        let doc1_only = provider
            .load_global_feed_after_cursor(None, Some(&filter), 100)
            .unwrap();
        assert_eq!(doc1_only.events.len(), 2);
        assert!(doc1_only.events.iter().all(|e| e.document_id == doc1));
        assert_eq!(
            doc1_only.next_cursor,
            Some(provider.latest_global_feed_cursor().unwrap())
        );
    }

    #[test]
    fn memory_and_filesystem_global_feed_log_id_and_client_op_contract() {
        let mem = MemoryProvider::default();
        assert_global_feed_log_id_and_client_op_contract(&mem, 230);

        let root = temp_provider_dir("fs-global-feed-log-id-op");
        let fs_p = FileSystemProvider::open(&root).unwrap();
        let id_before = fs_p.provider_log_id().unwrap();
        assert_global_feed_log_id_and_client_op_contract(&fs_p, 235);
        let latest_cursor_before = fs_p.latest_global_feed_cursor().unwrap();
        drop(fs_p);

        // Reopen persists provider_log_id, global feed, and client_operation_id records.
        let reopened = FileSystemProvider::open(&root).unwrap();
        assert_eq!(reopened.provider_log_id().unwrap(), id_before);
        assert_eq!(
            reopened.latest_global_feed_cursor().unwrap(),
            latest_cursor_before
        );
        assert!(reopened
            .lookup_client_operation(document(235), scope(235), "op-1")
            .unwrap()
            .is_some());
        let page = reopened
            .load_global_feed_after_cursor(None, None, 100)
            .unwrap();
        assert_eq!(page.events.len(), 3);
        let _ = fs::remove_dir_all(&root);
    }
}
