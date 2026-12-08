use core::fmt;
use core::str::FromStr;
use identifier_cbor::CborId;
use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

/// An ordered map shared by `Arc` with copy-on-write mutation. Reads borrow
/// the inner map through `Deref`; the first write after the map became shared
/// (for example, with a snapshot) clones it once via `Arc::make_mut`, and
/// every write while uniquely owned is a plain in-place mutation. Sharing a
/// document's materialized component maps between the live runtime and its
/// immutable snapshots this way removes the per-snapshot deep clone without
/// changing value semantics: holders always observe the content they captured.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SharedMap<K: Ord, V>(Arc<BTreeMap<K, V>>);

impl<K: Ord, V> Default for SharedMap<K, V> {
    fn default() -> Self {
        Self(Arc::new(BTreeMap::new()))
    }
}

impl<K: Ord, V> From<BTreeMap<K, V>> for SharedMap<K, V> {
    fn from(value: BTreeMap<K, V>) -> Self {
        Self(Arc::new(value))
    }
}

impl<K: Ord, V> From<Arc<BTreeMap<K, V>>> for SharedMap<K, V> {
    fn from(value: Arc<BTreeMap<K, V>>) -> Self {
        Self(value)
    }
}

impl<K: Ord, V> std::ops::Deref for SharedMap<K, V> {
    type Target = BTreeMap<K, V>;

    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl<K: Ord + Clone, V: Clone> std::ops::DerefMut for SharedMap<K, V> {
    fn deref_mut(&mut self) -> &mut Self::Target {
        self.make_mut()
    }
}

impl<K: Ord + Clone, V: Clone> SharedMap<K, V> {
    /// Returns a mutable reference to the inner map, cloning the shared map
    /// only when another owner still holds the current allocation.
    pub fn make_mut(&mut self) -> &mut BTreeMap<K, V> {
        Arc::make_mut(&mut self.0)
    }

    pub fn into_inner(self) -> BTreeMap<K, V> {
        Arc::unwrap_or_clone(self.0)
    }
}

impl<K: Ord, V> SharedMap<K, V> {
    /// Borrows the inner map without changing its sharing state.
    pub fn as_map(&self) -> &BTreeMap<K, V> {
        &self.0
    }

    /// Clones the shared handle without touching the inner map.
    pub fn share(&self) -> Arc<BTreeMap<K, V>> {
        Arc::clone(&self.0)
    }

    /// Whether another owner still holds the inner map, so that the next write copies it.
    pub fn is_shared(&self) -> bool {
        Arc::strong_count(&self.0) > 1
    }
}

impl<K: Ord, V> FromIterator<(K, V)> for SharedMap<K, V> {
    fn from_iter<I: IntoIterator<Item = (K, V)>>(iter: I) -> Self {
        Self(Arc::new(iter.into_iter().collect()))
    }
}

pub const CHANGE_FORMAT_VERSION: u16 = 2;
/// The single sync-protocol frame version (SPEC-007, ADR-0021).
pub const SYNC_PROTOCOL_FRAME_VERSION: u16 = 4;
/// The operation codes of change-body 2 (ADR-0022 decision 1; ADR-0027 op 132). Operations 96 and
/// 112 to 115 were removed without a reader (RM4.5 R3), so those tags decode as unknown operation
/// tags.
pub const CHANGE_BODY_OPERATION_TAGS: &[u64] =
    &[0, 32, 33, 34, 35, 36, 80, 81, 82, 128, 129, 130, 131, 132];
pub const DEFAULT_SCOPE_BYTES: [u8; 16] = [0; 16];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArtifactKind {
    ChangeBody,
    CanonicalState,
    SnapshotBlob,
    SyncProtocolFrame,
    PatchList,
    TextAnchor,
    NativeAbi,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SnapshotInvariant {
    ActorClock,
    Frontier,
    ChangeIdentityReuse,
    QuarantineOverlap,
    ComponentIdentity,
    ComponentKey,
    TextOwnership,
    ComponentReference,
    DatasetReference,
    ViewField,
    Anchor,
    OperationIdentity,
    CanonicalCache,
}

impl SnapshotInvariant {
    pub const fn registry_name(self) -> &'static str {
        match self {
            Self::ActorClock => "actor_clock",
            Self::Frontier => "frontier",
            Self::ChangeIdentityReuse => "change_identity_reuse",
            Self::QuarantineOverlap => "quarantine_overlap",
            Self::ComponentIdentity => "component_identity",
            Self::ComponentKey => "component_key",
            Self::TextOwnership => "text_ownership",
            Self::ComponentReference => "component_reference",
            Self::DatasetReference => "dataset_reference",
            Self::ViewField => "view_field",
            Self::Anchor => "anchor",
            Self::OperationIdentity => "operation_identity",
            Self::CanonicalCache => "canonical_cache",
        }
    }
}

impl ArtifactKind {
    pub const fn registry_name(self) -> &'static str {
        match self {
            Self::ChangeBody => "change-body",
            Self::CanonicalState => "canonical-state",
            Self::SnapshotBlob => "snapshot-blob",
            Self::SyncProtocolFrame => "sync-protocol-frame",
            Self::PatchList => "patch-list",
            Self::TextAnchor => "text-anchor",
            Self::NativeAbi => "native-abi",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LimitKind {
    CborInputBytes,
    CborNestingDepth,
    CborTotalValues,
    CborArrayEntries,
    CborMapEntries,
    CborByteStringBytes,
    CborTextStringBytes,
    CborTotalPayloadBytes,
    ChangeBytes,
    OperationsPerChange,
    DirectDependencies,
    MetadataBytes,
    InsertRunBytes,
    DeleteIntervals,
    PendingChanges,
    PendingBytes,
    DependencyFanout,
    FrontierHeads,
    SnapshotBytes,
    /// Components in state `Attached` or `Detached` (ADR-0022 decision 8.5).
    LiveComponents,
    /// Components in state `Tombstoned` (ADR-0022 decision 8.5).
    TombstonedComponents,
    /// Definitions of the effective component registry (ADR-0022 decision 8.5).
    ComponentDefinitions,
    /// Values of the canonical state of a snapshot (SPEC-002 decode profile, ADR-0022 decision 8.5).
    SnapshotValues,
}

impl LimitKind {
    pub const fn registry_name(self) -> &'static str {
        match self {
            Self::CborInputBytes => "cbor_input_bytes",
            Self::CborNestingDepth => "cbor_nesting_depth",
            Self::CborTotalValues => "cbor_total_values",
            Self::CborArrayEntries => "cbor_array_entries",
            Self::CborMapEntries => "cbor_map_entries",
            Self::CborByteStringBytes => "cbor_byte_string_bytes",
            Self::CborTextStringBytes => "cbor_text_string_bytes",
            Self::CborTotalPayloadBytes => "cbor_total_payload_bytes",
            Self::ChangeBytes => "max_change_bytes",
            Self::OperationsPerChange => "max_operations_per_change",
            Self::DirectDependencies => "max_direct_dependencies",
            Self::MetadataBytes => "max_metadata_bytes",
            Self::InsertRunBytes => "max_insert_run_bytes",
            Self::DeleteIntervals => "max_delete_intervals",
            Self::PendingChanges => "max_pending_changes",
            Self::PendingBytes => "max_pending_bytes",
            Self::DependencyFanout => "max_dependency_fanout",
            Self::FrontierHeads => "max_frontier_heads",
            Self::SnapshotBytes => "max_snapshot_bytes",
            Self::LiveComponents => "live-components",
            Self::TombstonedComponents => "tombstoned-components",
            Self::ComponentDefinitions => "component-definitions",
            Self::SnapshotValues => "snapshot-values",
        }
    }
}

/// Typed admission failures of the Block Kernel component model.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ComponentKernelError {
    ComponentDefinitionConflict,
    UnsupportedComponentVersion,
    UnsupportedStateProfile,
    InvalidDefinition,
    InvalidEnvelope,
    OwnershipConflict,
    InvalidComponentReference,
    InvalidPlacement,
    ComponentTombstoned,
    MigrationUnavailable,
    /// A persisted document pins a component registry other than the one
    /// the caller requires.
    RegistryMismatch,
    LimitExceeded {
        resource: &'static str,
        actual: usize,
        maximum: usize,
    },
}

impl ComponentKernelError {
    pub const fn code(&self) -> &'static str {
        match self {
            Self::ComponentDefinitionConflict => "ComponentDefinitionConflict",
            Self::UnsupportedComponentVersion => "UnsupportedComponentVersion",
            Self::UnsupportedStateProfile => "UnsupportedStateProfile",
            Self::InvalidDefinition => "InvalidComponentDefinition",
            Self::InvalidEnvelope => "InvalidComponentEnvelope",
            Self::OwnershipConflict => "OwnershipConflict",
            Self::InvalidComponentReference => "InvalidComponentReference",
            Self::InvalidPlacement => "InvalidComponentPlacement",
            Self::ComponentTombstoned => "ComponentTombstoned",
            Self::MigrationUnavailable => "MigrationUnavailable",
            Self::RegistryMismatch => "ComponentRegistryMismatch",
            Self::LimitExceeded { .. } => "ComponentLimitExceeded",
        }
    }
}

impl From<ComponentKernelError> for CollabError {
    fn from(error: ComponentKernelError) -> Self {
        Self::ComponentKernel(error)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CollabError {
    ComponentKernel(ComponentKernelError),
    InvalidIdLength {
        expected: usize,
        actual: usize,
    },
    InvalidHexLength {
        expected: usize,
        actual: usize,
    },
    InvalidHexCharacter {
        index: usize,
    },
    InvalidActorSequence,
    ActorSequenceExhausted,
    InvalidOperationIndex,
    InvalidUtf8,
    EmptyInsertRun,
    EmptyOperations,
    LimitExceeded {
        limit: LimitKind,
        actual: u64,
        maximum: u64,
    },
    AllocationFailed {
        resource: &'static str,
        requested: u64,
    },
    Codec(String),
    Structural(String),
    UnsupportedArtifactVersion {
        artifact: ArtifactKind,
        requested: u64,
        supported: &'static [u64],
    },
    InvalidSnapshot {
        invariant: SnapshotInvariant,
    },
    PendingDependencies,
    ActorFork {
        canonical: ChangeId,
        quarantined: ChangeId,
    },
    UnsupportedUndo(&'static str),
    UnknownTransaction,
    StaleTransaction,
    PreconditionFailed {
        reason: String,
    },
    StaleProjectionRevision {
        expected: u64,
        actual: u64,
    },
    ProjectionInstanceMismatch,
    RevisionExhausted,
    ResyncRequired {
        reason: ResyncReason,
    },
    UndoUnavailable {
        reason: UndoReason,
    },
    UnknownChange,
    UnknownAtom,
    InvalidAnchor,
    InvalidRange,
    DocumentSealed {
        successor_document_id: DocumentId,
        successor_scope_id: ScopeId,
    },
    PermissionDenied {
        reason: String,
    },
    UndoMarkEvicted,
    UndoMarkStale,
}

impl CollabError {
    pub const fn code(&self) -> &'static str {
        match self {
            Self::ComponentKernel(error) => error.code(),
            Self::InvalidIdLength { .. } => "InvalidIdLength",
            Self::InvalidHexLength { .. } => "InvalidHexLength",
            Self::InvalidHexCharacter { .. } => "InvalidHexCharacter",
            Self::InvalidActorSequence => "InvalidActorSequence",
            Self::ActorSequenceExhausted => "ActorSequenceExhausted",
            Self::InvalidOperationIndex => "InvalidOperationIndex",
            Self::InvalidUtf8 => "InvalidUtf8",
            Self::EmptyInsertRun => "EmptyInsertRun",
            Self::EmptyOperations => "EmptyOperations",
            Self::LimitExceeded { .. } => "LimitExceeded",
            Self::AllocationFailed { .. } => "AllocationFailed",
            Self::Codec(_) => "Codec",
            Self::Structural(_) => "Structural",
            Self::UnsupportedArtifactVersion { .. } => "UnsupportedArtifactVersion",
            Self::InvalidSnapshot { .. } => "InvalidSnapshot",
            Self::PendingDependencies => "PendingDependencies",
            Self::ActorFork { .. } => "ActorFork",
            Self::UnsupportedUndo(_) => "UnsupportedUndo",
            Self::UnknownTransaction => "UnknownTransaction",
            Self::StaleTransaction => "StaleTransaction",
            Self::PreconditionFailed { .. } => "PreconditionFailed",
            Self::StaleProjectionRevision { .. } => "StaleProjectionRevision",
            Self::ProjectionInstanceMismatch => "ProjectionInstanceMismatch",
            Self::RevisionExhausted => "RevisionExhausted",
            Self::ResyncRequired { .. } => "ResyncRequired",
            Self::UndoUnavailable { .. } => "UndoUnavailable",
            Self::UnknownChange => "UnknownChange",
            Self::UnknownAtom => "UnknownAtom",
            Self::InvalidAnchor => "InvalidAnchor",
            Self::InvalidRange => "InvalidRange",
            Self::DocumentSealed { .. } => "DocumentSealed",
            Self::PermissionDenied { .. } => "PermissionDenied",
            Self::UndoMarkEvicted => "UndoMarkEvicted",
            Self::UndoMarkStale => "UndoMarkStale",
        }
    }
}

impl fmt::Display for CollabError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::ComponentKernel(error) => write!(f, "component kernel: {error:?}"),
            Self::InvalidIdLength { expected, actual } => {
                write!(f, "invalid id length: expected {expected}, got {actual}")
            }
            Self::InvalidHexLength { expected, actual } => {
                write!(f, "invalid hex length: expected {expected}, got {actual}")
            }
            Self::InvalidHexCharacter { index } => {
                write!(f, "invalid hex character at byte {index}")
            }
            Self::InvalidActorSequence => write!(f, "actor sequence zero is reserved"),
            Self::ActorSequenceExhausted => {
                write!(f, "actor sequence exhausted; provision a new actor")
            }
            Self::InvalidOperationIndex => write!(f, "operation index is out of range"),
            Self::InvalidUtf8 => write!(f, "invalid UTF-8"),
            Self::EmptyInsertRun => write!(f, "insert run cannot be empty"),
            Self::EmptyOperations => write!(f, "change must contain at least one operation"),
            Self::LimitExceeded {
                limit,
                actual,
                maximum,
            } => write!(
                f,
                "limit exceeded: {}; actual {actual}, maximum {maximum}",
                limit.registry_name()
            ),
            Self::AllocationFailed {
                resource,
                requested,
            } => write!(
                f,
                "allocation failed for {resource} with requested capacity {requested}"
            ),
            Self::Codec(message) => write!(f, "codec error: {message}"),
            Self::Structural(message) => write!(f, "structural error: {message}"),
            Self::UnsupportedArtifactVersion {
                artifact,
                requested,
                supported,
            } => write!(
                f,
                "unsupported {} version {requested}; supported versions: {supported:?}",
                artifact.registry_name()
            ),
            Self::InvalidSnapshot { invariant } => write!(
                f,
                "invalid snapshot invariant: {}",
                invariant.registry_name()
            ),
            Self::PendingDependencies => write!(f, "change has unresolved dependencies"),
            Self::ActorFork {
                canonical,
                quarantined,
            } => {
                write!(
                    f,
                    "actor fork: canonical {canonical}, quarantined {quarantined}"
                )
            }
            Self::UnsupportedUndo(reason) => write!(f, "unsupported undo: {reason}"),
            Self::UnknownTransaction => write!(f, "unknown transaction handle"),
            Self::StaleTransaction => write!(f, "transaction base state is stale"),
            Self::PreconditionFailed { reason } => {
                write!(f, "transaction precondition failed: {reason}")
            }
            Self::StaleProjectionRevision { expected, actual } => write!(
                f,
                "stale projection revision: expected {expected}, actual {actual}"
            ),
            Self::ProjectionInstanceMismatch => {
                write!(f, "projection belongs to another runtime instance")
            }
            Self::RevisionExhausted => {
                write!(f, "runtime revision or transaction handle exhausted")
            }
            Self::ResyncRequired { reason } => {
                write!(f, "projection resynchronization required: {reason:?}")
            }
            Self::UndoUnavailable { reason } => write!(f, "undo unavailable: {reason:?}"),
            Self::UnknownChange => write!(f, "unknown change"),
            Self::UnknownAtom => write!(f, "unknown atom"),
            Self::InvalidAnchor => write!(f, "invalid anchor"),
            Self::InvalidRange => write!(f, "invalid range"),
            Self::DocumentSealed {
                successor_document_id,
                successor_scope_id,
            } => write!(
                f,
                "document is sealed; successor is {successor_document_id}/{successor_scope_id}"
            ),
            Self::PermissionDenied { reason } => write!(f, "permission denied: {reason}"),
            Self::UndoMarkEvicted => write!(f, "undo mark has been evicted from history"),
            Self::UndoMarkStale => write!(f, "undo mark is stale"),
        }
    }
}

impl std::error::Error for CollabError {}

impl CollabError {
    pub fn limit_exceeded(limit: LimitKind, actual: usize, maximum: usize) -> Self {
        Self::LimitExceeded {
            limit,
            actual: u64::try_from(actual).unwrap_or(u64::MAX),
            maximum: u64::try_from(maximum).unwrap_or(u64::MAX),
        }
    }

    pub const fn is_retryable(&self) -> bool {
        matches!(
            self,
            Self::PendingDependencies | Self::AllocationFailed { .. }
        )
    }
}

impl From<collab_codec::CodecError> for CollabError {
    fn from(error: collab_codec::CodecError) -> Self {
        match error {
            collab_codec::CodecError::LimitExceeded {
                limit,
                actual,
                maximum,
            } => Self::limit_exceeded(codec_limit_kind(limit), actual, maximum),
            collab_codec::CodecError::AllocationFailed { kind, requested } => {
                Self::AllocationFailed {
                    resource: kind.registry_name(),
                    requested: u64::try_from(requested).unwrap_or(u64::MAX),
                }
            }
            other => Self::Codec(other.to_string()),
        }
    }
}

const fn codec_limit_kind(limit: collab_codec::DecodeLimit) -> LimitKind {
    match limit {
        collab_codec::DecodeLimit::InputBytes => LimitKind::CborInputBytes,
        collab_codec::DecodeLimit::NestingDepth => LimitKind::CborNestingDepth,
        collab_codec::DecodeLimit::TotalValues => LimitKind::CborTotalValues,
        collab_codec::DecodeLimit::ArrayEntries => LimitKind::CborArrayEntries,
        collab_codec::DecodeLimit::MapEntries => LimitKind::CborMapEntries,
        collab_codec::DecodeLimit::ByteStringBytes => LimitKind::CborByteStringBytes,
        collab_codec::DecodeLimit::TextStringBytes => LimitKind::CborTextStringBytes,
        collab_codec::DecodeLimit::TotalPayloadBytes => LimitKind::CborTotalPayloadBytes,
    }
}

pub mod identifier_cbor;
pub mod inline_catalog;
pub mod mark_catalog;
pub mod profile_register;
pub mod scope_policy;
pub use inline_catalog::InlineMask;
pub use mark_catalog::MarkMask;
pub use profile_register::{
    Candidate, ProfileCandidate, ProfileRegister, Register, RegisterApplied,
};
pub use scope_policy::{
    AuthoringPrivileges, ProtectedAction, ProtectedDefinitionRule, ScopePolicyEntry,
    ScopePolicyState, ScopePolicyV1, ScopeRootLeading, ScopeRootLeadingEntry, ScopeRootPolicy,
    TextPolicyOverride,
};

pub type Result<T> = std::result::Result<T, CollabError>;

macro_rules! fixed_id {
    ($name:ident, $len:literal) => {
        #[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
        pub struct $name(pub [u8; $len]);

        impl $name {
            pub const LENGTH: usize = $len;

            pub const fn from_bytes(bytes: [u8; $len]) -> Self {
                Self(bytes)
            }

            pub fn try_from_slice(bytes: &[u8]) -> Result<Self> {
                if bytes.len() != $len {
                    return Err(CollabError::InvalidIdLength {
                        expected: $len,
                        actual: bytes.len(),
                    });
                }
                let mut out = [0u8; $len];
                out.copy_from_slice(bytes);
                Ok(Self(out))
            }

            pub fn from_hex(hex: &str) -> Result<Self> {
                if hex.len() != $len * 2 {
                    return Err(CollabError::InvalidHexLength {
                        expected: $len * 2,
                        actual: hex.len(),
                    });
                }
                let mut out = [0u8; $len];
                let bytes = hex.as_bytes();
                for index in 0..$len {
                    let hi = decode_hex_nibble(bytes[index * 2], index * 2)?;
                    let lo = decode_hex_nibble(bytes[index * 2 + 1], index * 2 + 1)?;
                    out[index] = (hi << 4) | lo;
                }
                Ok(Self(out))
            }

            pub fn as_bytes(&self) -> &[u8; $len] {
                &self.0
            }

            pub fn to_hex(self) -> String {
                encode_hex(&self.0)
            }
        }

        impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, "{}({})", stringify!($name), self.to_hex())
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.to_hex())
            }
        }

        impl FromStr for $name {
            type Err = CollabError;

            fn from_str(value: &str) -> Result<Self> {
                Self::from_hex(value)
            }
        }
    };
}

fixed_id!(DocumentId, 16);
fixed_id!(ScopeId, 16);
fixed_id!(ActorId, 16);
fixed_id!(AuthoringSessionId, 16);
fixed_id!(TransactionId, 16);
fixed_id!(TextId, 16);
fixed_id!(ComponentId, 16);
fixed_id!(CommentId, 16);
fixed_id!(ChangeId, 32);
fixed_id!(KernelStateHash, 32);
fixed_id!(ComponentRegistryHash, 32);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
/// The official registry identity of a room or handshake: the SHA-256 of the
/// official definition set (ADR-0022 rule R-a and handshake H1).
pub struct ComponentRegistryIdentity {
    pub hash: ComponentRegistryHash,
}

fixed_id!(ViewHash, 32);
fixed_id!(FrontierHash, 32);
fixed_id!(SnapshotBlobHash, 32);
fixed_id!(ChangeSetHash, 32);

/// Immutable predecessor lineage carried by a clean-genesis successor scope (`ADR-0026`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PredecessorLink {
    pub predecessor_document_id: DocumentId,
    pub predecessor_scope_id: ScopeId,
    pub predecessor_state_hash: KernelStateHash,
    pub predecessor_heads: BTreeSet<ChangeId>,
}

/// Immutable seal record pointing an archived scope at its successor (`ADR-0026`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocumentSeal {
    pub successor_document_id: DocumentId,
    pub successor_scope_id: ScopeId,
    pub sealed_state_hash: KernelStateHash,
    pub sealed_heads: BTreeSet<ChangeId>,
}

pub fn encode_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0x0f) as usize] as char);
    }
    out
}

fn decode_hex_nibble(byte: u8, index: usize) -> Result<u8> {
    match byte {
        b'0'..=b'9' => Ok(byte - b'0'),
        b'a'..=b'f' => Ok(byte - b'a' + 10),
        b'A'..=b'F' => Ok(byte - b'A' + 10),
        _ => Err(CollabError::InvalidHexCharacter { index }),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ActorClock {
    pub actor_id: ActorId,
    pub sequence: u64,
}

impl ActorClock {
    pub fn new(actor_id: ActorId, sequence: u64) -> Result<Self> {
        if sequence == 0 {
            return Err(CollabError::InvalidActorSequence);
        }
        Ok(Self { actor_id, sequence })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct OperationId {
    pub actor_id: ActorId,
    pub actor_sequence: u64,
    pub operation_index: u32,
}

impl OperationId {
    pub fn new(actor_id: ActorId, actor_sequence: u64, operation_index: u32) -> Result<Self> {
        if actor_sequence == 0 {
            return Err(CollabError::InvalidActorSequence);
        }
        Ok(Self {
            actor_id,
            actor_sequence,
            operation_index,
        })
    }

    pub fn clock(self) -> ActorClock {
        ActorClock {
            actor_id: self.actor_id,
            sequence: self.actor_sequence,
        }
    }
}

/// Operation identity plus the accepted change that introduced it.
///
/// `source_change` is derived causal provenance. It is deliberately excluded
/// from equality so values materialized live, replayed, or restored from a
/// snapshot compare by their canonical logical identity alone.
#[derive(Debug, Clone, Copy)]
pub struct CausalOperationId {
    operation_id: OperationId,
    source_change: ChangeId,
}

impl CausalOperationId {
    pub const fn new(operation_id: OperationId, source_change: ChangeId) -> Self {
        Self {
            operation_id,
            source_change,
        }
    }

    pub const fn operation_id(self) -> OperationId {
        self.operation_id
    }

    pub const fn source_change(self) -> ChangeId {
        self.source_change
    }
}

impl PartialEq for CausalOperationId {
    fn eq(&self, other: &Self) -> bool {
        self.operation_id == other.operation_id
    }
}

impl Eq for CausalOperationId {}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct AtomId {
    pub run_id: OperationId,
    pub scalar_offset: u32,
}

impl AtomId {
    pub fn new(run_id: OperationId, scalar_offset: u32) -> Self {
        Self {
            run_id,
            scalar_offset,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum AtomRef {
    Start,
    End,
    Atom(AtomId),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AnchorAssociation {
    BeforeConcurrent,
    AfterConcurrent,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TextAnchor {
    pub text_id: TextId,
    pub left: AtomRef,
    pub right: AtomRef,
    pub association: AnchorAssociation,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TextRange {
    pub start: TextAnchor,
    pub end: TextAnchor,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Utf16Range {
    pub start: usize,
    pub len: usize,
}

impl Utf16Range {
    pub fn new(start: usize, len: usize) -> Self {
        Self { start, len }
    }

    pub fn end(self) -> usize {
        self.start + self.len
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IndexUnit {
    Utf8Byte,
    Utf16CodeUnit,
    UnicodeScalar,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CanonicalValue {
    Null,
    Bool(bool),
    Int(i128),
    Bytes(Vec<u8>),
    Text(String),
    Array(Vec<CanonicalValue>),
    Map(Vec<(CanonicalValue, CanonicalValue)>),
}

/// Canonical `ChangeMetadata.extension` map key carrying the optional `acting_for` principal
/// (the human user an agent or service writer acts on behalf of).
pub const ACTING_FOR_EXTENSION_KEY: &str = "arcanine.acting_for";

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ChangeMetadata {
    pub principal_id: Option<MetadataValue>,
    pub origin: Option<String>,
    pub agent_run_id: Option<MetadataValue>,
    pub undo_group: Option<MetadataValue>,
    pub intent_label: Option<String>,
    pub timestamp_hint_ms: Option<i64>,
    pub extension: Option<CanonicalValue>,
}

impl ChangeMetadata {
    /// Returns the UTF-8 `principal_id` if stored as text.
    pub fn principal_id_str(&self) -> Option<&str> {
        match self.principal_id.as_ref() {
            Some(MetadataValue::Text(text)) if !text.is_empty() => Some(text.as_str()),
            _ => None,
        }
    }

    /// Returns the optional `acting_for` principal stored under `extension["arcanine.acting_for"]`.
    pub fn acting_for(&self) -> Option<&str> {
        let Some(CanonicalValue::Map(entries)) = self.extension.as_ref() else {
            return None;
        };
        for (k, v) in entries {
            if let (CanonicalValue::Text(key), CanonicalValue::Text(val)) = (k, v) {
                if key == ACTING_FOR_EXTENSION_KEY && !val.is_empty() {
                    return Some(val.as_str());
                }
            }
        }
        None
    }
}

/// Verified attribution triple carried on a change (`principal_id`, `origin`, `acting_for`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ChangeAttribution {
    pub principal_id: Option<String>,
    pub origin: Option<String>,
    pub acting_for: Option<String>,
}

impl ChangeAttribution {
    pub fn from_metadata(meta: &ChangeMetadata) -> Self {
        Self {
            principal_id: meta.principal_id_str().map(str::to_owned),
            origin: meta.origin.clone(),
            acting_for: meta.acting_for().map(str::to_owned),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.principal_id.is_none() && self.origin.is_none() && self.acting_for.is_none()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MetadataValue {
    Bytes(Vec<u8>),
    Text(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Operation {
    MergeBarrier,
    /// Operation 36 (ADR-0022 decision 2.3, RT1): creates one root-owned rich RText. The payload is
    /// empty and carries no identity: the TextId is derived from the OperationId of this
    /// operation.
    RootTextCreate,
    TextInsertRun(TextInsertRun),
    /// Operation 35 (ADR-0024 decision 1): creates one inline atom, a scalar U+FFFC that carries an
    /// immutable typed payload.
    TextInsertInline(TextInsertInline),
    TextDeleteAtoms(TextDeleteAtoms),
    TextMarkSpan(TextMarkSpan),
    CommentCreate(CommentCreate),
    /// Operation 81 (ADR-0024 decision 5, rule K2): appends one reply to a comment thread.
    CommentAppendMessage(CommentAppendMessage),
    /// Operation 82 (ADR-0024 decision 5, rule K3): writes the status register of a comment thread.
    CommentSetStatus(CommentSetStatus),
    ComponentPlacement(ComponentPlacementOp),
    ComponentCreate(ComponentCreate),
    ComponentSetField(ComponentSetField),
    RegistryAppend(RegistryAppend),
    /// Operation 132 (ADR-0027): attaches the scope policy at document genesis.
    ScopePolicySet(ScopePolicyV1),
}

/// Unpinned component definition identity, `{ type_id, schema_version }`
/// (`component-definition-key` in `schemas/wire-protocol.cddl`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct DefinitionKey {
    pub type_id: String,
    pub schema_version: u32,
}

impl DefinitionKey {
    pub fn new(type_id: impl Into<String>, schema_version: u32) -> Self {
        Self {
            type_id: type_id.into(),
            schema_version,
        }
    }
}

/// The pinned identity of a definition, `[type_id, schema_version, definition_hash]`
/// (ADR-0022 rule R-c). Resolution compares the exact hash.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct PinnedDefinitionKey {
    pub type_id: String,
    pub schema_version: u32,
    pub definition_hash: [u8; 32],
}

impl PinnedDefinitionKey {
    /// Returns the unpinned `(type_id, schema_version)` definition key.
    pub fn definition_key(&self) -> DefinitionKey {
        DefinitionKey {
            type_id: self.type_id.clone(),
            schema_version: self.schema_version,
        }
    }
}

impl From<&PinnedDefinitionKey> for DefinitionKey {
    fn from(value: &PinnedDefinitionKey) -> Self {
        value.definition_key()
    }
}

impl From<PinnedDefinitionKey> for DefinitionKey {
    fn from(value: PinnedDefinitionKey) -> Self {
        Self {
            type_id: value.type_id,
            schema_version: value.schema_version,
        }
    }
}

/// A component reference, `[target-scope, target-component]` (ADR-0022 decision 2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComponentReference {
    pub target_scope: ScopeId,
    pub target_component: ComponentId,
}

/// Operation 129 (ADR-0022 decision 2): creates a component of a pinned definition. The payload
/// carries no identity: the ComponentId and every owned TextId are derived from the OperationId
/// of this operation (rules I1 to I3). Owned resources are never named or adopted here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComponentCreate {
    pub definition: PinnedDefinitionKey,
    pub initial_fields: BTreeMap<String, CanonicalValue>,
    pub references: BTreeMap<String, ComponentReference>,
}

/// Operation 130 (ADR-0022 decision 3): writes one register of a component. `key` is null for a
/// `profile_state` field and the map key for a `profile_map` field (rule P3). `value` is Clear or
/// Set, the mark-value grammar of the wire protocol.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComponentSetField {
    pub component_id: ComponentId,
    pub field: String,
    pub key: Option<String>,
    pub value: MarkValue,
}

/// Operation 131 (ADR-0022 decision 6): definitions introduced into the document registry.
/// Each element is a `component-definition-v1` manifest. Admission (rules R-f to R-h) runs
/// in the kernel that owns the manifest semantics, not in this value type.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegistryAppend {
    pub definitions: Vec<CanonicalValue>,
}

impl Operation {
    pub fn opcode(&self) -> u64 {
        match self {
            Self::MergeBarrier => 0,
            Self::RootTextCreate => 36,
            Self::TextInsertRun(_) => 32,
            Self::TextDeleteAtoms(_) => 33,
            Self::TextMarkSpan(_) => 34,
            Self::TextInsertInline(_) => 35,
            Self::CommentCreate(_) => 80,
            Self::CommentAppendMessage(_) => 81,
            Self::CommentSetStatus(_) => 82,
            Self::ComponentPlacement(_) => 128,
            Self::ComponentCreate(_) => 129,
            Self::ComponentSetField(_) => 130,
            Self::RegistryAppend(_) => 131,
            Self::ScopePolicySet(_) => 132,
        }
    }

    /// Alias for [`Self::opcode`]: returns the canonical `change-body@2` operation tag.
    pub fn operation_tag(&self) -> u64 {
        self.opcode()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum PlacementTarget {
    ScopeRoot,
    ComponentSlot { parent: ComponentId, slot: String },
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum PlacementAction {
    Attach {
        target: PlacementTarget,
        before: BlockRef,
        after: BlockRef,
    },
    Move {
        target: PlacementTarget,
        before: BlockRef,
        after: BlockRef,
    },
    Detach,
    Tombstone,
    Restore {
        target: PlacementTarget,
        before: BlockRef,
        after: BlockRef,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComponentPlacementOp {
    pub component_id: ComponentId,
    pub action: PlacementAction,
}

#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ComponentLifecycleKind {
    Attached = 0,
    Detached = 1,
    Tombstoned = 2,
}

impl ComponentLifecycleKind {
    pub const fn as_code(self) -> u8 {
        match self {
            Self::Attached => 0,
            Self::Detached => 1,
            Self::Tombstoned => 2,
        }
    }

    pub const fn from_code(code: u8) -> Option<Self> {
        match code {
            0 => Some(Self::Attached),
            1 => Some(Self::Detached),
            2 => Some(Self::Tombstoned),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub enum ComponentLifecycleState {
    Attached { target: PlacementTarget, index: u32 },
    Detached,
    Tombstoned,
}

impl ComponentLifecycleState {
    pub const fn kind(&self) -> ComponentLifecycleKind {
        match self {
            Self::Attached { .. } => ComponentLifecycleKind::Attached,
            Self::Detached => ComponentLifecycleKind::Detached,
            Self::Tombstoned => ComponentLifecycleKind::Tombstoned,
        }
    }
}

#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum PlacementConflictReason {
    CycleDetected = 0,
    TargetUnavailable = 1,
    SlotConstraintViolation = 2,
    InvalidAnchorOrder = 3,
    InvalidLifecycleTransition = 4,
    DuplicateSiblingKey = 5,
}

impl PlacementConflictReason {
    /// Canonical packed wire code (`0..=5`).
    pub const fn as_code(self) -> u8 {
        match self {
            Self::CycleDetected => 0,
            Self::TargetUnavailable => 1,
            Self::SlotConstraintViolation => 2,
            Self::InvalidAnchorOrder => 3,
            Self::InvalidLifecycleTransition => 4,
            Self::DuplicateSiblingKey => 5,
        }
    }

    /// Decodes a packed wire code into a [`PlacementConflictReason`].
    pub const fn from_code(code: u8) -> Option<Self> {
        match code {
            0 => Some(Self::CycleDetected),
            1 => Some(Self::TargetUnavailable),
            2 => Some(Self::SlotConstraintViolation),
            3 => Some(Self::InvalidAnchorOrder),
            4 => Some(Self::InvalidLifecycleTransition),
            5 => Some(Self::DuplicateSiblingKey),
            _ => None,
        }
    }

    /// Canonical snake_case diagnostic name for this conflict reason.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::CycleDetected => "cycle_detected",
            Self::TargetUnavailable => "target_unavailable",
            Self::SlotConstraintViolation => "slot_constraint_violation",
            Self::InvalidAnchorOrder => "invalid_anchor_order",
            Self::InvalidLifecycleTransition => "invalid_lifecycle_transition",
            Self::DuplicateSiblingKey => "duplicate_sibling_key",
        }
    }

    /// 1-based structured error primary value (`1..=6`, where `6 = DuplicateSiblingKey`) used in
    /// `StructuredRefusalDetail` / WASM / C ABI error details (`0` remains unset).
    pub const fn primary_value(self) -> u32 {
        (self.as_code() as u32) + 1
    }
}

/// Sanitized structured refusal detail captured on local authoring or kernel failures
/// (`ADR-0029` Item 10). Contains only bounded protocol identifiers, field/slot names, and reason
/// tokens — never document text content, comment bodies, or user field values.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StructuredRefusalDetail {
    pub code: &'static str,
    pub primary_value: u32,
    pub reason: Option<PlacementConflictReason>,
    pub component_id: Option<ComponentId>,
    pub parent_id: Option<ComponentId>,
    pub slot: Option<String>,
    pub child_type_id: Option<String>,
    pub field: Option<String>,
    pub map_key: Option<String>,
    pub message: String,
}

/// Sanitizes an identifier token for inclusion in a `key=value;` refusal message, stripping
/// delimiters and control characters and clamping to `max_bytes` on a UTF-8 scalar boundary.
pub fn sanitize_refusal_token(raw: &str, max_bytes: usize) -> String {
    let mut out = String::with_capacity(raw.len().min(max_bytes));
    for ch in raw.chars() {
        let safe = if ch.is_control() || matches!(ch, ';' | '=' | '\r' | '\n') {
            '_'
        } else {
            ch
        };
        if out.len() + safe.len_utf8() > max_bytes {
            break;
        }
        out.push(safe);
    }
    out
}

impl StructuredRefusalDetail {
    /// Builds a sanitized placement refusal detail (`primary_value = 1..=6` when `reason` is set).
    pub fn placement(
        code: &'static str,
        reason: Option<PlacementConflictReason>,
        reason_label: &str,
        component_id: ComponentId,
        target: Option<&PlacementTarget>,
        child_type_id: Option<String>,
    ) -> Self {
        let (parent_id, slot) = match target {
            Some(PlacementTarget::ScopeRoot) => (None, Some("$root".to_owned())),
            Some(PlacementTarget::ComponentSlot { parent, slot }) => {
                (Some(*parent), Some(sanitize_refusal_token(slot, 128)))
            }
            None => (None, None),
        };
        let child_type_id = child_type_id.map(|t| sanitize_refusal_token(&t, 128));
        let primary_value = reason.map_or(0, PlacementConflictReason::primary_value);
        let mut message = format!(
            "reason={}; component={component_id};",
            sanitize_refusal_token(reason_label, 64)
        );
        if let Some(parent) = parent_id {
            message.push_str(&format!(" parent={parent};"));
        }
        if let Some(slot_name) = &slot {
            message.push_str(&format!(" slot={slot_name};"));
        }
        if let Some(child_type) = &child_type_id {
            message.push_str(&format!(" child_type={child_type};"));
        }
        Self {
            code,
            primary_value,
            reason,
            component_id: Some(component_id),
            parent_id,
            slot,
            child_type_id,
            field: None,
            map_key: None,
            message,
        }
    }

    /// Builds a sanitized envelope / field / reference refusal detail (never includes field values).
    pub fn field_refusal(
        code: &'static str,
        reason_label: &str,
        component_id: Option<ComponentId>,
        field: Option<&str>,
        map_key: Option<&str>,
    ) -> Self {
        let field = field.map(|f| sanitize_refusal_token(f, 64));
        let map_key = map_key.map(|k| sanitize_refusal_token(k, 128));
        let mut message = format!("reason={};", sanitize_refusal_token(reason_label, 64));
        if let Some(component_id) = component_id {
            message.push_str(&format!(" component={component_id};"));
        }
        if let Some(field_name) = &field {
            message.push_str(&format!(" field={field_name};"));
        }
        if let Some(key_name) = &map_key {
            message.push_str(&format!(" map_key={key_name};"));
        }
        Self {
            code,
            primary_value: 0,
            reason: None,
            component_id,
            parent_id: None,
            slot: None,
            child_type_id: None,
            field,
            map_key,
            message,
        }
    }

    /// Builds a sanitized component manifest refusal detail (never includes raw untrusted values).
    pub fn manifest_refusal(
        code: &'static str,
        reason_label: &str,
        type_id: Option<&str>,
        field: Option<&str>,
        slot: Option<&str>,
    ) -> Self {
        let type_id = type_id.map(|t| sanitize_refusal_token(t, 128));
        let field = field.map(|f| sanitize_refusal_token(f, 64));
        let slot = slot.map(|s| sanitize_refusal_token(s, 64));
        let mut message = format!("reason={};", sanitize_refusal_token(reason_label, 64));
        if let Some(type_name) = &type_id {
            message.push_str(&format!(" type_id={type_name};"));
        }
        if let Some(field_name) = &field {
            message.push_str(&format!(" field={field_name};"));
        }
        if let Some(slot_name) = &slot {
            message.push_str(&format!(" slot={slot_name};"));
        }
        Self {
            code,
            primary_value: 0,
            reason: None,
            component_id: None,
            parent_id: None,
            slot,
            child_type_id: type_id,
            field,
            map_key: None,
            message,
        }
    }

    /// Builds a sanitized text policy refusal detail (`allowed_marks` / `allowed_inlines` or
    /// `scope_policy.text_policy_overrides`). Never includes document text content, mark values,
    /// or arbitrary unvalidated mark/inline strings.
    pub fn text_policy_refusal(
        code: &'static str,
        reason_label: &str,
        component_id: Option<ComponentId>,
        field: Option<&str>,
        mark: Option<&str>,
        inline: Option<&str>,
    ) -> Self {
        let field = field.map(|f| sanitize_refusal_token(f, 64));
        let mark = mark
            .filter(|m| MarkMask::bit_for_mark_key(m).is_some())
            .map(|m| sanitize_refusal_token(m, 64));
        let inline = inline
            .filter(|i| crate::inline_catalog::InlineKind::from_id(i).is_some())
            .map(|i| sanitize_refusal_token(i, 64));
        let mut message = format!("reason={};", sanitize_refusal_token(reason_label, 64));
        if let Some(component_id) = component_id {
            message.push_str(&format!(" component={component_id};"));
        }
        if let Some(field_name) = &field {
            message.push_str(&format!(" field={field_name};"));
        }
        if let Some(mark_key) = &mark {
            message.push_str(&format!(" mark={mark_key};"));
        }
        if let Some(inline_kind) = &inline {
            message.push_str(&format!(" inline={inline_kind};"));
        }
        Self {
            code,
            primary_value: 0,
            reason: None,
            component_id,
            parent_id: None,
            slot: None,
            child_type_id: None,
            field,
            map_key: None,
            message,
        }
    }

    /// Fallback sanitized detail constructed directly from any [`CollabError`]. Never leaks
    /// document text content or arbitrary user payloads.
    pub fn from_collab_error(error: &CollabError) -> Self {
        let code = error.code();
        let message = match error {
            CollabError::LimitExceeded {
                limit,
                actual,
                maximum,
            } => format!(
                "reason=limit_exceeded; limit={}; actual={actual}; maximum={maximum};",
                limit.registry_name()
            ),
            CollabError::ComponentKernel(ComponentKernelError::LimitExceeded {
                resource,
                actual,
                maximum,
            }) => format!(
                "reason=component_limit_exceeded; resource={}; actual={actual}; maximum={maximum};",
                sanitize_refusal_token(resource, 64)
            ),
            CollabError::PreconditionFailed { reason } => {
                if reason.starts_with("index=") {
                    format!("reason=precondition_failed; {reason}")
                } else {
                    format!(
                        "reason=precondition_failed; detail={};",
                        sanitize_refusal_token(reason, 160)
                    )
                }
            }
            CollabError::PermissionDenied { reason } => format!(
                "reason=permission_denied; detail={};",
                sanitize_refusal_token(reason, 160)
            ),
            CollabError::DocumentSealed {
                successor_document_id,
                successor_scope_id,
            } => format!(
                "reason=document_sealed; successor_document={successor_document_id}; successor_scope={successor_scope_id};"
            ),
            CollabError::UndoMarkEvicted => "reason=undo_mark_evicted;".to_owned(),
            CollabError::UndoMarkStale => "reason=undo_mark_stale;".to_owned(),
            CollabError::StaleProjectionRevision { expected, actual } => {
                format!("reason=stale_projection_revision; expected={expected}; actual={actual};")
            }
            CollabError::ActorFork {
                canonical,
                quarantined,
            } => format!("reason=actor_fork; canonical={canonical}; quarantined={quarantined};"),
            CollabError::InvalidSnapshot { invariant } => {
                format!("reason=invalid_snapshot; invariant={};", invariant.registry_name())
            }
            _ => format!("reason={};", sanitize_refusal_token(code, 64)),
        };
        Self {
            code,
            primary_value: 0,
            reason: None,
            component_id: None,
            parent_id: None,
            slot: None,
            child_type_id: None,
            field: None,
            map_key: None,
            message,
        }
    }
}

impl fmt::Display for PlacementConflictReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct PlacementDiagnostic {
    pub operation_id: OperationId,
    pub component_id: ComponentId,
    pub reason: PlacementConflictReason,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ReferenceResolutionState {
    Resolved,
    MissingLoadable,
    Tombstoned,
    Inaccessible,
    InvalidType,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextInsertRun {
    pub text_id: TextId,
    pub left_origin: AtomRef,
    pub right_origin: AtomRef,
    pub utf8: Vec<u8>,
}

impl TextInsertRun {
    pub fn new(
        text_id: TextId,
        left_origin: AtomRef,
        right_origin: AtomRef,
        text: &str,
    ) -> Result<Self> {
        if text.is_empty() {
            return Err(CollabError::EmptyInsertRun);
        }
        Ok(Self {
            text_id,
            left_origin,
            right_origin,
            utf8: text.as_bytes().to_vec(),
        })
    }

    pub fn text(&self) -> Result<&str> {
        core::str::from_utf8(&self.utf8).map_err(|_| CollabError::InvalidUtf8)
    }
}

/// Operation 35 (ADR-0024 decision 1, rules I1 to I6): one inline atom. The atom is a run of one
/// scalar, U+FFFC, under the OperationId of the operation, and its kind and value are immutable
/// (rule I3). Its origins follow the ordinary rules of operation 32 (rule I6).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextInsertInline {
    pub text_id: TextId,
    pub left_origin: AtomRef,
    pub right_origin: AtomRef,
    pub kind: inline_catalog::InlineKind,
    pub value: CanonicalValue,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextDeleteAtoms {
    pub text_id: TextId,
    pub intervals: Vec<AtomInterval>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct AtomInterval {
    pub run_id: OperationId,
    pub start_scalar: u32,
    pub scalar_count: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextMarkSpan {
    pub text_id: TextId,
    pub start: TextAnchor,
    pub end: TextAnchor,
    pub key: String,
    pub value: MarkValue,
    pub boundary_mode: MarkBoundaryMode,
    pub explicit_start_association: Option<AnchorAssociation>,
    pub explicit_end_association: Option<AnchorAssociation>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MarkValue {
    Clear,
    Set(CanonicalValue),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MarkBoundaryMode {
    Fixed,
    Expanding,
    Explicit,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommentMessage {
    pub author: MetadataValue,
    pub body: String,
}

/// Lazily-filled cache of a component's canonical CBOR bytes, invalidated by
/// every mutation of the owning component. This mirrors the run-compressed text
/// state's canonical-bytes cache: the first canonical encoding after a mutation
/// pays the encode, every later encode (for example, each state hash) is a
/// buffer copy.
///
/// The cache is derived state. It is excluded from equality (a populated and an
/// empty cache over the same observable content compare equal), and it is
/// carried across `Clone` because a clone has byte-identical canonical content.
#[derive(Debug, Default, Clone)]
pub struct CanonicalBytesCache {
    slot: std::sync::OnceLock<std::sync::Arc<collab_codec::CanonicalFragment>>,
}

impl CanonicalBytesCache {
    /// An empty cache.
    pub fn new() -> Self {
        Self {
            slot: std::sync::OnceLock::new(),
        }
    }

    /// Returns the cached canonical bytes, computing and storing them with
    /// `init` on the first call after construction or invalidation. Concurrent
    /// first calls race benignly: `init` is deterministic, so both produce the
    /// same bytes and the loser's buffer is dropped. The fragment is returned
    /// as a shared handle: every cache hit is an `Arc` clone, never a buffer
    /// copy, so splicing cached fragments into a larger encode costs one write
    /// of the bytes in the final pass instead of one copy per read.
    pub fn get_or_try_init<F>(&self, init: F) -> Result<Arc<collab_codec::CanonicalFragment>>
    where
        F: FnOnce() -> Result<collab_codec::CanonicalFragment>,
    {
        if let Some(bytes) = self.slot.get() {
            return Ok(Arc::clone(bytes));
        }
        let bytes = init()?;
        Ok(Arc::clone(self.slot.get_or_init(|| Arc::new(bytes))))
    }

    /// Drops the cached bytes. Must be called at the head of every mutation of
    /// the owning component, before validation, so a rejected mutation costs at
    /// most a spurious recompute and never leaves stale bytes.
    pub fn invalidate(&mut self) {
        self.slot = std::sync::OnceLock::new();
    }
}

/// Canonical bytes are derived state, so two caches are always equal: a
/// populated cache and an empty cache over the same component compare equal.
impl PartialEq for CanonicalBytesCache {
    fn eq(&self, _other: &Self) -> bool {
        true
    }
}

impl Eq for CanonicalBytesCache {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommentStatus {
    Open,
    Resolved,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommentThread {
    comment_id: CommentId,
    /// The operation 80 that created the thread: the OperationId of one of `messages`, and the one
    /// from which `comment_id` is derived (ADR-0024 rules K1 and K7). It is not a separate
    /// canonical field; a decoder recovers it from the messages.
    creating: OperationId,
    anchor: TextRange,
    /// The status register (ADR-0024 rule K3; ADR-0022 rules R1 to R3).
    status: Register<CommentStatus>,
    /// The messages, each identified by the OperationId of the operation that wrote it: sorted
    /// by OperationId, unique, and never empty (ADR-0024 decision 5). The message of the creating
    /// operation 80 is one of them.
    messages: Vec<(OperationId, CommentMessage)>,
    quoted_context: Option<String>,
    created_by: MetadataValue,
    /// Canonical-bytes cache; see [`CanonicalBytesCache`]. Every mutator invalidates it first.
    canonical_cache: CanonicalBytesCache,
}

impl CommentThread {
    /// Builds a thread from its canonical parts. `status` holds the candidates of the status
    /// register and `messages` the identified messages, both in canonical order: non-empty and
    /// strictly ascending by OperationId. The causal antichain of the status candidates needs the
    /// causal relation, so the admission of a snapshot checks it, not this constructor.
    pub fn new(
        comment_id: CommentId,
        creating: OperationId,
        anchor: TextRange,
        status: Vec<(OperationId, CommentStatus)>,
        messages: Vec<(OperationId, CommentMessage)>,
        quoted_context: Option<String>,
        created_by: MetadataValue,
    ) -> Result<Self> {
        if anchor.start.text_id != anchor.end.text_id
            || messages.is_empty()
            || messages.iter().any(|(_, message)| message.body.is_empty())
        {
            return Err(CollabError::InvalidRange);
        }
        if messages.windows(2).any(|pair| pair[0].0 >= pair[1].0) {
            return Err(CollabError::Structural(
                "comment messages must be strictly ascending by OperationId".into(),
            ));
        }
        if messages
            .binary_search_by(|(operation_id, _)| operation_id.cmp(&creating))
            .is_err()
        {
            return Err(CollabError::Structural(
                "comment thread creating operation is not one of its messages".into(),
            ));
        }
        let status = Register::from_sorted_candidates(status, |_, _| false)?;
        Ok(Self {
            comment_id,
            creating,
            anchor,
            status,
            messages,
            quoted_context,
            created_by,
            canonical_cache: CanonicalBytesCache::new(),
        })
    }

    pub fn comment_id(&self) -> CommentId {
        self.comment_id
    }
    /// The operation 80 that created the thread.
    pub fn creating_operation(&self) -> OperationId {
        self.creating
    }
    pub fn anchor(&self) -> &TextRange {
        &self.anchor
    }
    /// The visible status (rule K3): the value of the candidate with the greatest OperationId.
    pub fn status(&self) -> CommentStatus {
        *self.status.visible_candidate_value()
    }
    /// The status register with every surviving candidate.
    pub fn status_register(&self) -> &Register<CommentStatus> {
        &self.status
    }
    /// The messages in canonical order (ascending OperationId), each with its identity.
    pub fn messages(&self) -> &[(OperationId, CommentMessage)] {
        &self.messages
    }
    /// Every OperationId that the thread records, its status candidates and its messages, each
    /// once and ascending (ADR-0024 rule K7).
    pub fn operation_ids(&self) -> Vec<OperationId> {
        let mut ids: Vec<OperationId> = self
            .status
            .candidates()
            .iter()
            .map(|candidate| candidate.operation_id())
            .chain(self.messages.iter().map(|(operation_id, _)| *operation_id))
            .collect();
        ids.sort_unstable();
        ids.dedup();
        ids
    }
    /// Appends the reply written by `operation_id` (ADR-0024 rule K2). Returns `false` when the
    /// same operation already wrote the same message (redelivery). One operation with two
    /// different messages is structurally invalid. Nothing is changed when an error is returned.
    pub fn append_message(
        &mut self,
        operation_id: OperationId,
        message: CommentMessage,
    ) -> Result<bool> {
        if message.body.is_empty() {
            return Err(CollabError::InvalidRange);
        }
        match self
            .messages
            .binary_search_by(|(existing, _)| existing.cmp(&operation_id))
        {
            Ok(index) => {
                if self.messages[index].1 == message {
                    Ok(false)
                } else {
                    Err(CollabError::Structural(
                        "comment message operation identity has conflicting values".into(),
                    ))
                }
            }
            Err(index) => {
                self.canonical_cache.invalidate();
                self.messages.insert(index, (operation_id, message));
                Ok(true)
            }
        }
    }

    /// Writes the status register (ADR-0024 rule K3; ADR-0022 rule R2). `happens_before(a, b)` is
    /// the causal order over OperationIds.
    pub fn set_status(
        &mut self,
        operation_id: OperationId,
        status: CommentStatus,
        happens_before: impl Fn(OperationId, OperationId) -> bool,
    ) -> Result<RegisterApplied> {
        self.canonical_cache.invalidate();
        self.status.apply(operation_id, status, happens_before)
    }

    pub fn quoted_context(&self) -> Option<&str> {
        self.quoted_context.as_deref()
    }
    pub fn created_by(&self) -> &MetadataValue {
        &self.created_by
    }
    pub fn canonical_fragment(&self) -> Result<Arc<collab_codec::CanonicalFragment>> {
        self.canonical_cache
            .get_or_try_init(|| encode_component(&comment_thread_cbor(self)))
    }
}

/// Operation 80 (ADR-0022 decision 1, rule I1; ADR-0024 decision 5, rule K1): creates a comment
/// thread on a text range with exactly one initial message. The payload carries no identity. The
/// CommentId is derived from the OperationId of this operation (`CommentId` in ADR-0022 decision
/// 2.1), and that same OperationId identifies the initial message and the initial status candidate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommentCreate {
    pub anchor: TextRange,
    pub status: CommentStatus,
    pub message: CommentMessage,
    pub quoted_context: Option<String>,
    pub created_by: MetadataValue,
}

impl CommentCreate {
    /// The thread that the operation `creating` creates under the derived `comment_id`.
    pub fn thread(&self, comment_id: CommentId, creating: OperationId) -> Result<CommentThread> {
        CommentThread::new(
            comment_id,
            creating,
            self.anchor,
            vec![(creating, self.status)],
            vec![(creating, self.message.clone())],
            self.quoted_context.clone(),
            self.created_by.clone(),
        )
    }
}

/// Operation 81 (ADR-0024 decision 5, rule K2): one reply to the thread `comment_id`. The reply
/// is identified by the OperationId of this operation. It is valid on an open and on a resolved
/// thread.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommentAppendMessage {
    pub comment_id: CommentId,
    pub message: CommentMessage,
}

/// Operation 82 (ADR-0024 decision 5, rule K3): one write of the status register of the thread
/// `comment_id`. Resolve and reopen are both writes of this register.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommentSetStatus {
    pub comment_id: CommentId,
    pub status: CommentStatus,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum BlockRef {
    Start,
    End,
    Component(ComponentId),
}

// Text blocks are core.paragraph and core.heading generic components (RM4.5 R2b); operation 96 is
// removed (RM4.5 R3), and the typed block, dataset, and view commands are removed (RM4.5 R5). The
// dataset value types below remain: they are the vocabulary of the dataset projections.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum DatasetFieldType {
    Text,
    Int,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DatasetField {
    pub field_id: String,
    pub field_type: DatasetFieldType,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DatasetCellValue {
    Text(String),
    Int(i64),
}

fn encode_component(value: &collab_codec::CborValue) -> Result<collab_codec::CanonicalFragment> {
    collab_codec::CanonicalFragment::encode(value)
        .map_err(|error| CollabError::Codec(error.to_string()))
}

fn metadata_value_cbor(value: &MetadataValue) -> collab_codec::CborValue {
    match value {
        MetadataValue::Bytes(bytes) => collab_codec::CborValue::Bytes(bytes.clone()),
        MetadataValue::Text(text) => collab_codec::CborValue::Text(text.clone()),
    }
}

fn comment_thread_cbor(thread: &CommentThread) -> collab_codec::CborValue {
    collab_codec::CborValue::Array(vec![
        thread.comment_id.to_cbor(),
        collab_codec::CborValue::Array(vec![
            identifier_cbor::text_anchor_to_cbor(&thread.anchor.start),
            identifier_cbor::text_anchor_to_cbor(&thread.anchor.end),
        ]),
        collab_codec::CborValue::Array(
            thread
                .status
                .candidates()
                .iter()
                .map(|candidate| {
                    collab_codec::CborValue::Array(vec![
                        identifier_cbor::operation_id_to_cbor(&candidate.operation_id()),
                        collab_codec::CborValue::Int(match candidate.value() {
                            CommentStatus::Open => 0,
                            CommentStatus::Resolved => 1,
                        }),
                    ])
                })
                .collect(),
        ),
        collab_codec::CborValue::Array(
            thread
                .messages
                .iter()
                .map(|(operation_id, message)| {
                    collab_codec::CborValue::Array(vec![
                        identifier_cbor::operation_id_to_cbor(operation_id),
                        collab_codec::CborValue::Array(vec![
                            metadata_value_cbor(&message.author),
                            collab_codec::CborValue::Text(message.body.clone()),
                        ]),
                    ])
                })
                .collect(),
        ),
        thread
            .quoted_context
            .as_ref()
            .map_or(collab_codec::CborValue::Null, |value| {
                collab_codec::CborValue::Text(value.clone())
            }),
        metadata_value_cbor(&thread.created_by),
    ])
}

/// The wire form of one dataset cell value in the table projection: `[0, text]` or `[1, int]`.
fn dataset_value_cbor(value: &DatasetCellValue) -> collab_codec::CborValue {
    match value {
        DatasetCellValue::Text(value) => collab_codec::CborValue::Array(vec![
            collab_codec::CborValue::Int(0),
            collab_codec::CborValue::Text(value.clone()),
        ]),
        DatasetCellValue::Int(value) => collab_codec::CborValue::Array(vec![
            collab_codec::CborValue::Int(1),
            collab_codec::CborValue::Int(*value as i128),
        ]),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableProjection {
    pub component_id: ComponentId,
    pub dataset_id: ComponentId,
    pub fields: Vec<DatasetField>,
    pub rows: Vec<TableProjectionRow>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TableProjectionRow {
    pub row_id: String,
    pub cells: Vec<(String, Option<DatasetCellValue>)>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChartProjection {
    pub component_id: ComponentId,
    pub dataset_id: ComponentId,
    pub label_field_id: String,
    pub value_field_id: String,
    pub points: Vec<ChartPoint>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChartPoint {
    pub row_id: String,
    pub label: String,
    pub value: i64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RuntimeConfig {
    pub max_change_bytes: usize,
    pub max_operations_per_change: usize,
    pub max_direct_dependencies: usize,
    pub max_metadata_bytes: usize,
    pub max_insert_run_bytes: usize,
    pub max_delete_intervals: usize,
    pub max_pending_changes: usize,
    pub max_pending_bytes: usize,
    pub max_dependency_fanout: usize,
    pub max_frontier_heads: usize,
}

pub const MAX_CHANGE_BYTES_V1: usize = 1024 * 1024;
pub const MAX_OPERATIONS_PER_CHANGE_V1: usize = 4096;
pub const MAX_DIRECT_DEPENDENCIES_V1: usize = 256;
pub const MAX_METADATA_BYTES_V1: usize = 16 * 1024;
pub const MAX_INSERT_RUN_BYTES_V1: usize = 256 * 1024;
pub const MAX_DELETE_INTERVALS_V1: usize = 4096;
pub const MAX_PENDING_CHANGES_V1: usize = 4096;
pub const MAX_PENDING_BYTES_V1: usize = 64 * 1024 * 1024;
pub const MAX_DEPENDENCY_FANOUT_V1: usize = 4096;
pub const MAX_FRONTIER_HEADS_V1: usize = 256;
pub const MAX_SNAPSHOT_BYTES_V1: usize = 64 * 1024 * 1024;

impl RuntimeConfig {
    pub const fn effective_max_change_bytes(&self) -> usize {
        min_usize(self.max_change_bytes, MAX_CHANGE_BYTES_V1)
    }

    pub const fn effective_max_operations_per_change(&self) -> usize {
        min_usize(self.max_operations_per_change, MAX_OPERATIONS_PER_CHANGE_V1)
    }

    pub const fn effective_max_direct_dependencies(&self) -> usize {
        min_usize(self.max_direct_dependencies, MAX_DIRECT_DEPENDENCIES_V1)
    }

    pub const fn effective_max_metadata_bytes(&self) -> usize {
        min_usize(self.max_metadata_bytes, MAX_METADATA_BYTES_V1)
    }

    pub const fn effective_max_insert_run_bytes(&self) -> usize {
        min_usize(self.max_insert_run_bytes, MAX_INSERT_RUN_BYTES_V1)
    }

    pub const fn effective_max_delete_intervals(&self) -> usize {
        min_usize(self.max_delete_intervals, MAX_DELETE_INTERVALS_V1)
    }

    pub const fn effective_max_pending_changes(&self) -> usize {
        min_usize(self.max_pending_changes, MAX_PENDING_CHANGES_V1)
    }

    pub const fn effective_max_pending_bytes(&self) -> usize {
        min_usize(self.max_pending_bytes, MAX_PENDING_BYTES_V1)
    }

    pub const fn effective_max_dependency_fanout(&self) -> usize {
        min_usize(self.max_dependency_fanout, MAX_DEPENDENCY_FANOUT_V1)
    }

    pub const fn effective_max_frontier_heads(&self) -> usize {
        min_usize(self.max_frontier_heads, MAX_FRONTIER_HEADS_V1)
    }
}

const fn min_usize(left: usize, right: usize) -> usize {
    if left < right {
        left
    } else {
        right
    }
}

impl Default for RuntimeConfig {
    fn default() -> Self {
        Self {
            max_change_bytes: MAX_CHANGE_BYTES_V1,
            max_operations_per_change: MAX_OPERATIONS_PER_CHANGE_V1,
            max_direct_dependencies: MAX_DIRECT_DEPENDENCIES_V1,
            max_metadata_bytes: MAX_METADATA_BYTES_V1,
            max_insert_run_bytes: MAX_INSERT_RUN_BYTES_V1,
            max_delete_intervals: MAX_DELETE_INTERVALS_V1,
            max_pending_changes: MAX_PENDING_CHANGES_V1,
            max_pending_bytes: MAX_PENDING_BYTES_V1,
            max_dependency_fanout: MAX_DEPENDENCY_FANOUT_V1,
            max_frontier_heads: MAX_FRONTIER_HEADS_V1,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransactionMetadata {
    pub origin: String,
    pub principal_id: Option<String>,
    pub agent_run_id: Option<String>,
    pub undo_group: Option<String>,
    pub undoable: bool,
    pub intent_label: Option<String>,
}

impl Default for TransactionMetadata {
    fn default() -> Self {
        Self {
            origin: "local".to_string(),
            principal_id: None,
            agent_run_id: None,
            undo_group: None,
            undoable: true,
            intent_label: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct TransactionHandle(pub u64);

impl TransactionHandle {
    pub fn new(value: u64) -> Result<Self> {
        if value == 0 {
            return Err(CollabError::InvalidRange);
        }
        Ok(Self(value))
    }

    pub fn value(self) -> u64 {
        self.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TransactionPrecondition {
    FrontierEquals(BTreeSet<ChangeId>),
    StateHashEquals(KernelStateHash),
    TextEquals {
        text_id: TextId,
        expected: String,
    },
    TextHashEquals {
        text_id: TextId,
        expected_sha256: [u8; 32],
    },
    ComponentLifecycle {
        component_id: ComponentId,
        expected: Option<ComponentLifecycleState>,
    },
    ComponentLifecycleKind {
        component_id: ComponentId,
        expected: ComponentLifecycleKind,
    },
    FieldValueEquals {
        component_id: ComponentId,
        field: String,
        key: Option<String>,
        expected: MarkValue,
    },
    SlotChildrenEquals {
        target: PlacementTarget,
        expected_children: Vec<ComponentId>,
    },
    SubtreeHashEquals {
        component_id: ComponentId,
        include_texts: bool,
        include_comments: bool,
        max_depth: Option<u64>,
        expected_subtree_sha256: [u8; 32],
    },
}

/// One contiguous visible scalar run emitted by `seed_actor_id` into a seeded `RText`
/// (`ADR-0026`, `ADR-0029` Addition A).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SeedTextRunSpan {
    pub start_scalar: usize,
    pub scalar_len: usize,
    pub operation_id: OperationId,
}

/// Deterministic identity mapping from a sealed predecessor to its seeded successor
/// (`ADR-0026`, `ADR-0029` Addition A).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SuccessorIdMap {
    pub components: BTreeMap<ComponentId, ComponentId>,
    pub texts: BTreeMap<TextId, TextId>,
    pub comments: BTreeMap<CommentId, CommentId>,
    pub seed_text_runs: BTreeMap<TextId, Vec<SeedTextRunSpan>>,
}

impl SuccessorIdMap {
    /// Maps a scalar index `0 <= seed_scalar <= seed_len` on `new_text_id` directly to the exact
    /// `TextAnchor` referencing the atoms created by `seed_actor_id`.
    pub fn seed_anchor_at(
        &self,
        new_text_id: TextId,
        seed_scalar: usize,
        association: AnchorAssociation,
    ) -> Result<TextAnchor> {
        let runs = self
            .seed_text_runs
            .get(&new_text_id)
            .ok_or(CollabError::InvalidAnchor)?;
        let seed_len = runs.last().map_or(0, |r| r.start_scalar + r.scalar_len);
        if seed_scalar > seed_len {
            return Err(CollabError::InvalidRange);
        }
        let left = if seed_scalar == 0 {
            AtomRef::Start
        } else {
            AtomRef::Atom(atom_at_seed_scalar(runs, seed_scalar - 1)?)
        };
        let right = if seed_scalar == seed_len {
            AtomRef::End
        } else {
            AtomRef::Atom(atom_at_seed_scalar(runs, seed_scalar)?)
        };
        Ok(TextAnchor {
            text_id: new_text_id,
            left,
            right,
            association,
        })
    }
}

fn atom_at_seed_scalar(runs: &[SeedTextRunSpan], scalar: usize) -> Result<AtomId> {
    let idx = runs
        .binary_search_by(|span| {
            if scalar < span.start_scalar {
                std::cmp::Ordering::Greater
            } else if scalar >= span.start_scalar + span.scalar_len {
                std::cmp::Ordering::Less
            } else {
                std::cmp::Ordering::Equal
            }
        })
        .map_err(|_| CollabError::InvalidRange)?;
    let span = &runs[idx];
    let offset =
        u32::try_from(scalar - span.start_scalar).map_err(|_| CollabError::InvalidRange)?;
    Ok(AtomId::new(span.operation_id, offset))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResyncReason {
    DifferentInstance,
    UnsupportedVersion,
    InvalidBatch,
    SequenceMismatch,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UndoReason {
    Available,
    Disabled,
    InvalidMetadata,
    UnsupportedOperations,
    HistoryCompacted,
    UnknownChange,
    NoVisibleEffect,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UndoCapability {
    pub requested: Option<bool>,
    pub effective: bool,
    pub reason: UndoReason,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AnchoredTextCommand {
    Insert {
        anchor: TextAnchor,
        text: String,
    },
    Delete {
        range: TextRange,
    },
    SetMark {
        range: TextRange,
        key: String,
        value: CanonicalValue,
        boundary_mode: MarkBoundaryMode,
    },
    ClearMark {
        range: TextRange,
        key: String,
        boundary_mode: MarkBoundaryMode,
    },
    /// Creates a comment thread on `range`. The thread identity is derived from the creating
    /// operation (ADR-0022 decision 2.1) and reported in the commit result.
    Comment {
        range: TextRange,
        body: String,
        created_by: MetadataValue,
        quoted_context: Option<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    AnchoredText(Box<AnchoredTextCommand>),
    ClearMark {
        text_id: TextId,
        start_scalar: usize,
        end_scalar: usize,
        key: String,
        boundary_mode: MarkBoundaryMode,
    },
    InsertText {
        text_id: TextId,
        scalar_index: usize,
        text: String,
    },
    /// Inserts one inline atom at the visible gap `scalar_index` (operation 35, ADR-0024 decision
    /// 1). The position fields are those of `InsertText`. The kind is a member of the closed set and
    /// the value is checked against the schema of the kind before any state changes.
    InsertInline {
        text_id: TextId,
        scalar_index: usize,
        kind: inline_catalog::InlineKind,
        value: CanonicalValue,
    },
    DeleteText {
        text_id: TextId,
        start_scalar: usize,
        end_scalar: usize,
    },
    SetMark {
        text_id: TextId,
        start_scalar: usize,
        end_scalar: usize,
        key: String,
        value: CanonicalValue,
        boundary_mode: MarkBoundaryMode,
    },
    /// Creates a comment thread (operation 80). The thread identity is derived from the creating
    /// operation (ADR-0022 decision 2.1) and reported in the commit result
    /// (`CreatedIdentity::Comment`); the host never chooses it.
    CreateTextComment {
        text_id: TextId,
        start_scalar: usize,
        end_scalar: usize,
        body: String,
        created_by: MetadataValue,
        quoted_context: Option<String>,
    },
    /// Appends a reply to a comment thread (operation 81, ADR-0024 rule K2). The reply is
    /// identified by the creating operation. It is valid on an open and on a resolved thread.
    AppendComment {
        comment_id: CommentId,
        body: String,
        author: MetadataValue,
    },
    /// Writes the status of a comment thread (operation 82, ADR-0024 rule K3): resolve or reopen.
    SetCommentStatus {
        comment_id: CommentId,
        status: CommentStatus,
    },
    AttachComponent {
        component_id: ComponentId,
        target: PlacementTarget,
        before: BlockRef,
        after: BlockRef,
    },
    MoveComponent {
        component_id: ComponentId,
        target: PlacementTarget,
        before: BlockRef,
        after: BlockRef,
    },
    DetachComponent {
        component_id: ComponentId,
    },
    TombstoneComponent {
        component_id: ComponentId,
    },
    RestoreComponent {
        component_id: ComponentId,
        target: PlacementTarget,
        before: BlockRef,
        after: BlockRef,
    },
    /// Local authoring of operation 131 (ADR-0022 rule B-2 applies to it).
    AppendRegistryDefinitions {
        definitions: Vec<CanonicalValue>,
    },
    /// Operation 36 (ADR-0022 decision 2.3, RT1): creates one root-owned rich RText. The host
    /// chooses no identity: the derived TextId is reported in the commit or step result
    /// (`CreatedIdentity::RootText`), and later commands name it from that report (rule I4).
    CreateRootText,
    /// Operation 129 (ADR-0022 decision 2). The identities it creates are reported in the commit
    /// result (`CommitResult::created`), because they are derived from the operation.
    CreateComponent {
        definition: PinnedDefinitionKey,
        initial_fields: BTreeMap<String, CanonicalValue>,
        references: BTreeMap<String, ComponentReference>,
    },
    /// Operation 130 (ADR-0022 decision 3).
    SetField {
        component_id: ComponentId,
        field: String,
        key: Option<String>,
        value: MarkValue,
    },
    /// Operation 132 (ADR-0027): sets the genesis scope policy (`host-command` tag 19).
    SetScopePolicy(ScopePolicyV1),
}

impl Command {
    /// Returns the canonical `change-body@2` operation tag emitted by this command.
    pub fn operation_tag(&self) -> u64 {
        match self {
            Self::AnchoredText(anchored) => match anchored.as_ref() {
                AnchoredTextCommand::Insert { .. } => 32,
                AnchoredTextCommand::Delete { .. } => 33,
                AnchoredTextCommand::SetMark { .. } | AnchoredTextCommand::ClearMark { .. } => 34,
                AnchoredTextCommand::Comment { .. } => 80,
            },
            Self::InsertText { .. } => 32,
            Self::DeleteText { .. } => 33,
            Self::SetMark { .. } | Self::ClearMark { .. } => 34,
            Self::InsertInline { .. } => 35,
            Self::CreateRootText => 36,
            Self::CreateTextComment { .. } => 80,
            Self::AppendComment { .. } => 81,
            Self::SetCommentStatus { .. } => 82,
            Self::AttachComponent { .. }
            | Self::MoveComponent { .. }
            | Self::DetachComponent { .. }
            | Self::TombstoneComponent { .. }
            | Self::RestoreComponent { .. } => 128,
            Self::CreateComponent { .. } => 129,
            Self::SetField { .. } => 130,
            Self::AppendRegistryDefinitions { .. } => 131,
            Self::SetScopePolicy(_) => 132,
        }
    }
}

/// An identity created by a commit, in creation order (ADR-0022 decision 2.1): a created
/// component, then each owned text of it in field-name order, or a created comment thread.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CreatedIdentity {
    Component(ComponentId),
    /// An owned text of a created component (created-identity kind 1).
    Text(TextId),
    Comment(CommentId),
    /// A root text created by an operation 36 (created-identity kind 3, ADR-0022 decision 2.3).
    RootText(TextId),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandResult {
    pub patches: Vec<Patch>,
    /// The identities created by the command's creating operations, in creation order (ADR-0022
    /// decision 2.1). Empty for a command that creates nothing.
    pub created: Vec<CreatedIdentity>,
}

pub const PATCH_FORMAT_VERSION_V1: u16 = 1;

/// The state a component moves to when a patch removes it from its slot (`new-state` of kind 6,
/// ADR-0022 decision 9): 1 for `Detached` and 2 for `Tombstoned`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RemovedState {
    Detached,
    Tombstoned,
}

impl RemovedState {
    const fn code(self) -> i128 {
        match self {
            Self::Detached => 1,
            Self::Tombstoned => 2,
        }
    }
}

/// What a consumer resynchronizes when it cannot apply a patch (ADR-0022 rule P-U): the component
/// or text that the patch names, or the whole document.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PatchTarget {
    Identifier([u8; 16]),
    Document,
}

/// A projection patch (ADR-0022 decision 9, patch-list version 1). Patches are projection-local
/// and never durable. Each patch encodes as `[kind, payload]`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Patch {
    /// Kind 0.
    TextInserted {
        text_id: TextId,
        range: Utf16Range,
        text: String,
    },
    /// Kind 1.
    TextDeleted { text_id: TextId, range: Utf16Range },
    /// Kind 2.
    MarksChanged { text_id: TextId, range: Utf16Range },
    /// Kind 3.
    CommentChanged { comment_id: CommentId },
    /// Kind 4 (ADR-0024 decision 1, rule I9): an inline atom became visible or hidden. `range` is
    /// the UTF-16 range of the atom (`len` 1): after the `TextInserted` that shows it, and before
    /// the `TextDeleted` that removes it.
    InlineChanged { text_id: TextId, range: Utf16Range },
    /// Kind 5: a component became attached at `index` of `parent`. Siblings shift implicitly and
    /// get no patch of their own (rule P-I).
    ComponentInserted {
        component_id: ComponentId,
        parent: PlacementTarget,
        index: u32,
    },
    /// Kind 6: a component left its slot (or its detached state) for `new_state`. `old_target`
    /// and `old_index` are present together when the component was attached.
    ComponentRemoved {
        component_id: ComponentId,
        old_target: Option<PlacementTarget>,
        old_index: Option<u32>,
        new_state: RemovedState,
    },
    /// Kind 7: an attached component moved.
    ComponentMoved {
        component_id: ComponentId,
        old_target: PlacementTarget,
        old_index: u32,
        new_target: PlacementTarget,
        new_index: u32,
    },
    /// Kind 8: a visible change of named fields of a generic component (rule P-C). Each entry is
    /// a field name and, for a profile_map field, the changed key.
    ComponentChanged {
        component_id: ComponentId,
        field_paths: Vec<(String, Option<String>)>,
    },
    /// Kind 9: a projection derived from the component's state changed (rule P-D).
    DerivedChanged { component_id: ComponentId },
    /// Kind 11: definitions became visible in the document registry.
    RegistryChanged { definition_hashes: Vec<[u8; 32]> },
    /// A kind this build does not type (rule P-U): every kind above 11, and the kind 10
    /// (SuggestionChanged) of ADR-0024 decision 6, which is deferred beyond the first release and
    /// stays a reserved kind. `raw` holds the canonical bytes of the whole `[kind, payload]` item,
    /// so a relay keeps what it does not understand.
    Unrecognized {
        kind: u64,
        raw: Vec<u8>,
        target: PatchTarget,
    },
}

fn patch_u32(value: collab_codec::CborValue, shape: &'static str) -> Result<u32> {
    let raw = collab_codec::expect_u64(value, shape)?;
    u32::try_from(raw).map_err(|_| CollabError::Codec(format!("{shape} out of range")))
}

fn patch_usize(value: collab_codec::CborValue, shape: &'static str) -> Result<usize> {
    let raw = collab_codec::expect_u64(value, shape)?;
    usize::try_from(raw).map_err(|_| CollabError::Codec(format!("{shape} out of range")))
}

/// The 16-byte identifier that `value` holds, when it is a byte string of exactly 16 bytes.
fn patch_identifier(value: Option<&collab_codec::CborValue>) -> Option<[u8; 16]> {
    let bytes: &[u8] = match value? {
        collab_codec::CborValue::Bytes(bytes) => bytes,
        collab_codec::CborValue::BytesInline { buf, len } => buf.get(..*len)?,
        _ => return None,
    };
    <[u8; 16]>::try_from(bytes).ok()
}

fn patch_field_name(value: collab_codec::CborValue) -> Result<String> {
    let name = collab_codec::expect_text(value, "field-name")?;
    if name.is_empty() || name.len() > 64 {
        return Err(CollabError::Codec(
            "field-name must be 1 to 64 bytes".into(),
        ));
    }
    Ok(name)
}

impl Patch {
    /// The kind number of this patch in the table of ADR-0022 decision 9.
    pub fn kind(&self) -> u64 {
        match self {
            Self::TextInserted { .. } => 0,
            Self::TextDeleted { .. } => 1,
            Self::MarksChanged { .. } => 2,
            Self::CommentChanged { .. } => 3,
            Self::InlineChanged { .. } => 4,
            Self::ComponentInserted { .. } => 5,
            Self::ComponentRemoved { .. } => 6,
            Self::ComponentMoved { .. } => 7,
            Self::ComponentChanged { .. } => 8,
            Self::DerivedChanged { .. } => 9,
            Self::RegistryChanged { .. } => 11,
            Self::Unrecognized { kind, .. } => *kind,
        }
    }

    /// What a consumer resynchronizes for this patch (rule P-U names it for unknown kinds; for a
    /// typed kind it is the text, comment, or component that the patch names).
    pub fn target(&self) -> PatchTarget {
        match self {
            Self::TextInserted { text_id, .. }
            | Self::TextDeleted { text_id, .. }
            | Self::MarksChanged { text_id, .. }
            | Self::InlineChanged { text_id, .. } => PatchTarget::Identifier(*text_id.as_bytes()),
            Self::CommentChanged { comment_id } => PatchTarget::Identifier(*comment_id.as_bytes()),
            Self::ComponentInserted { component_id, .. }
            | Self::ComponentRemoved { component_id, .. }
            | Self::ComponentMoved { component_id, .. }
            | Self::ComponentChanged { component_id, .. }
            | Self::DerivedChanged { component_id } => {
                PatchTarget::Identifier(*component_id.as_bytes())
            }
            Self::RegistryChanged { .. } => PatchTarget::Document,
            Self::Unrecognized { target, .. } => *target,
        }
    }

    pub fn to_cbor_v1(&self) -> collab_codec::CborValue {
        use collab_codec::CborValue as V;
        let envelope = |kind: u64, payload: Vec<V>| {
            V::Array(vec![V::Int(i128::from(kind)), V::Array(payload)])
        };
        match self {
            Self::TextInserted {
                text_id,
                range,
                text,
            } => envelope(
                0,
                vec![
                    text_id.to_cbor(),
                    V::Int(range.start as i128),
                    V::Int(range.len as i128),
                    V::Text(text.clone()),
                ],
            ),
            Self::TextDeleted { text_id, range } => envelope(
                1,
                vec![
                    text_id.to_cbor(),
                    V::Int(range.start as i128),
                    V::Int(range.len as i128),
                ],
            ),
            Self::MarksChanged { text_id, range } => envelope(
                2,
                vec![
                    text_id.to_cbor(),
                    V::Int(range.start as i128),
                    V::Int(range.len as i128),
                ],
            ),
            Self::InlineChanged { text_id, range } => envelope(
                4,
                vec![
                    text_id.to_cbor(),
                    V::Int(range.start as i128),
                    V::Int(range.len as i128),
                ],
            ),
            Self::CommentChanged { comment_id } => envelope(3, vec![comment_id.to_cbor()]),
            Self::ComponentInserted {
                component_id,
                parent,
                index,
            } => envelope(
                5,
                vec![
                    component_id.to_cbor(),
                    identifier_cbor::placement_target_to_cbor(parent),
                    V::Int(i128::from(*index)),
                ],
            ),
            Self::ComponentRemoved {
                component_id,
                old_target,
                old_index,
                new_state,
            } => envelope(
                6,
                vec![
                    component_id.to_cbor(),
                    old_target
                        .as_ref()
                        .map_or(V::Null, identifier_cbor::placement_target_to_cbor),
                    old_index.map_or(V::Null, |index| V::Int(i128::from(index))),
                    V::Int(new_state.code()),
                ],
            ),
            Self::ComponentMoved {
                component_id,
                old_target,
                old_index,
                new_target,
                new_index,
            } => envelope(
                7,
                vec![
                    component_id.to_cbor(),
                    identifier_cbor::placement_target_to_cbor(old_target),
                    V::Int(i128::from(*old_index)),
                    identifier_cbor::placement_target_to_cbor(new_target),
                    V::Int(i128::from(*new_index)),
                ],
            ),
            Self::ComponentChanged {
                component_id,
                field_paths,
            } => envelope(
                8,
                vec![
                    component_id.to_cbor(),
                    V::Array(
                        field_paths
                            .iter()
                            .map(|(field, key)| {
                                V::Array(vec![
                                    V::Text(field.clone()),
                                    key.as_ref().map_or(V::Null, |key| V::Text(key.clone())),
                                ])
                            })
                            .collect(),
                    ),
                ],
            ),
            Self::DerivedChanged { component_id } => envelope(9, vec![component_id.to_cbor()]),
            Self::RegistryChanged { definition_hashes } => envelope(
                11,
                vec![V::Array(
                    definition_hashes
                        .iter()
                        .map(|hash| V::Bytes(hash.to_vec()))
                        .collect(),
                )],
            ),
            Self::Unrecognized { raw, .. } => V::Preencoded(Arc::new(
                collab_codec::CanonicalFragment::from_trusted_canonical_bytes(raw.clone()),
            )),
        }
    }

    pub fn from_cbor_v1(value: collab_codec::CborValue) -> Result<Self> {
        use collab_codec::CborValue as V;
        let mut items = collab_codec::expect_array(value, 2, "patch-v1")?.into_iter();
        let kind = collab_codec::expect_u64(
            items.next().expect("the array has two elements"),
            "patch-kind",
        )?;
        let payload = items.next().expect("the array has two elements");
        let expect_payload = |payload: V, len: usize| -> Result<std::vec::IntoIter<V>> {
            Ok(collab_codec::expect_array(payload, len, "patch-payload")?.into_iter())
        };
        let next = |items: &mut std::vec::IntoIter<V>| -> V {
            items.next().expect("the payload length was checked")
        };
        match kind {
            0 => {
                let mut p = expect_payload(payload, 4)?;
                Ok(Self::TextInserted {
                    text_id: TextId::from_cbor(next(&mut p))?,
                    range: {
                        let start = patch_usize(next(&mut p), "range-start")?;
                        let len = patch_usize(next(&mut p), "range-len")?;
                        Utf16Range::new(start, len)
                    },
                    text: collab_codec::expect_text(next(&mut p), "patch-text")?,
                })
            }
            1 | 2 | 4 => {
                let mut p = expect_payload(payload, 3)?;
                let text_id = TextId::from_cbor(next(&mut p))?;
                let start = patch_usize(next(&mut p), "range-start")?;
                let len = patch_usize(next(&mut p), "range-len")?;
                let range = Utf16Range::new(start, len);
                Ok(match kind {
                    1 => Self::TextDeleted { text_id, range },
                    2 => Self::MarksChanged { text_id, range },
                    _ => Self::InlineChanged { text_id, range },
                })
            }
            3 => {
                let mut p = expect_payload(payload, 1)?;
                Ok(Self::CommentChanged {
                    comment_id: CommentId::from_cbor(next(&mut p))?,
                })
            }
            5 => {
                let mut p = expect_payload(payload, 3)?;
                Ok(Self::ComponentInserted {
                    component_id: ComponentId::from_cbor(next(&mut p))?,
                    parent: identifier_cbor::placement_target_from_cbor(next(&mut p))?,
                    index: patch_u32(next(&mut p), "placement-index")?,
                })
            }
            6 => {
                let mut p = expect_payload(payload, 4)?;
                let component_id = ComponentId::from_cbor(next(&mut p))?;
                let old_target = match next(&mut p) {
                    V::Null => None,
                    value => Some(identifier_cbor::placement_target_from_cbor(value)?),
                };
                let old_index = match next(&mut p) {
                    V::Null => None,
                    value => Some(patch_u32(value, "placement-index")?),
                };
                if old_target.is_some() != old_index.is_some() {
                    return Err(CollabError::Codec(
                        "a removed patch names its old target and old index together".into(),
                    ));
                }
                let new_state = match collab_codec::expect_u64(next(&mut p), "new-state")? {
                    1 => RemovedState::Detached,
                    2 => RemovedState::Tombstoned,
                    other => {
                        return Err(CollabError::Codec(format!(
                            "new-state must be 1 or 2, not {other}"
                        )))
                    }
                };
                Ok(Self::ComponentRemoved {
                    component_id,
                    old_target,
                    old_index,
                    new_state,
                })
            }
            7 => {
                let mut p = expect_payload(payload, 5)?;
                Ok(Self::ComponentMoved {
                    component_id: ComponentId::from_cbor(next(&mut p))?,
                    old_target: identifier_cbor::placement_target_from_cbor(next(&mut p))?,
                    old_index: patch_u32(next(&mut p), "placement-index")?,
                    new_target: identifier_cbor::placement_target_from_cbor(next(&mut p))?,
                    new_index: patch_u32(next(&mut p), "placement-index")?,
                })
            }
            8 => {
                let mut p = expect_payload(payload, 2)?;
                let component_id = ComponentId::from_cbor(next(&mut p))?;
                let field_paths = collab_codec::expect_array_min(next(&mut p), 1, "field-paths")?
                    .into_iter()
                    .map(|path| {
                        let mut path =
                            collab_codec::expect_array(path, 2, "field-path")?.into_iter();
                        let field = patch_field_name(next(&mut path))?;
                        let key = match next(&mut path) {
                            V::Null => None,
                            value => Some(collab_codec::expect_text(value, "field-key")?),
                        };
                        Ok((field, key))
                    })
                    .collect::<Result<Vec<_>>>()?;
                Ok(Self::ComponentChanged {
                    component_id,
                    field_paths,
                })
            }
            9 => {
                let mut p = expect_payload(payload, 1)?;
                Ok(Self::DerivedChanged {
                    component_id: ComponentId::from_cbor(next(&mut p))?,
                })
            }
            11 => {
                let mut p = expect_payload(payload, 1)?;
                let definition_hashes =
                    collab_codec::expect_array_min(next(&mut p), 1, "definition-hashes")?
                        .into_iter()
                        .map(|hash| {
                            let bytes = collab_codec::expect_bytes(hash, "definition-hash")?;
                            <[u8; 32]>::try_from(bytes.as_slice()).map_err(|_| {
                                CollabError::Codec("definition-hash must be 32 bytes".into())
                            })
                        })
                        .collect::<Result<Vec<_>>>()?;
                Ok(Self::RegistryChanged { definition_hashes })
            }
            // The reserved kind 10 (ADR-0024 decision 6, deferred) and every kind above 11 (rule P-U).
            kind => {
                let target = match &payload {
                    V::Array(items) => patch_identifier(items.first())
                        .map_or(PatchTarget::Document, PatchTarget::Identifier),
                    _ => PatchTarget::Document,
                };
                let raw = collab_codec::encode(&V::Array(vec![V::Int(i128::from(kind)), payload]))?;
                Ok(Self::Unrecognized { kind, raw, target })
            }
        }
    }

    pub fn encode_list_v1(patches: &[Self]) -> Result<Vec<u8>> {
        let items = patches.iter().map(Self::to_cbor_v1).collect();
        collab_codec::encode(&collab_codec::CborValue::Array(items)).map_err(CollabError::from)
    }

    pub fn decode_list_v1(bytes: &[u8]) -> Result<Vec<Self>> {
        let root = collab_codec::decode_canonical(bytes)?;
        match root {
            collab_codec::CborValue::Array(items) => {
                items.into_iter().map(Self::from_cbor_v1).collect()
            }
            _ => Err(CollabError::Codec("expected patch list array".into())),
        }
    }
}

impl TableProjection {
    pub fn to_cbor_v1(&self) -> collab_codec::CborValue {
        collab_codec::CborValue::Array(vec![
            self.component_id.to_cbor(),
            self.dataset_id.to_cbor(),
            collab_codec::CborValue::Array(
                self.fields
                    .iter()
                    .map(|field| {
                        collab_codec::CborValue::Array(vec![
                            collab_codec::CborValue::Text(field.field_id.clone()),
                            collab_codec::CborValue::Int(match field.field_type {
                                DatasetFieldType::Text => 0,
                                DatasetFieldType::Int => 1,
                            }),
                        ])
                    })
                    .collect(),
            ),
            collab_codec::CborValue::Array(
                self.rows
                    .iter()
                    .map(|row| {
                        collab_codec::CborValue::Array(vec![
                            collab_codec::CborValue::Text(row.row_id.clone()),
                            collab_codec::CborValue::Array(
                                row.cells
                                    .iter()
                                    .map(|(field_id, cell)| {
                                        let cell_cbor = match cell {
                                            None => collab_codec::CborValue::Null,
                                            Some(value) => dataset_value_cbor(value),
                                        };
                                        collab_codec::CborValue::Array(vec![
                                            collab_codec::CborValue::Text(field_id.clone()),
                                            cell_cbor,
                                        ])
                                    })
                                    .collect(),
                            ),
                        ])
                    })
                    .collect(),
            ),
        ])
    }

    pub fn encode_v1(&self) -> Result<Vec<u8>> {
        collab_codec::encode(&self.to_cbor_v1()).map_err(CollabError::from)
    }

    pub fn decode_v1(bytes: &[u8]) -> Result<Self> {
        let root = collab_codec::decode_canonical(bytes)?;
        let collab_codec::CborValue::Array(items) = root else {
            return Err(CollabError::Codec("expected table projection array".into()));
        };
        if items.len() != 4 {
            return Err(CollabError::Codec("invalid table projection length".into()));
        }
        let mut iter = items.into_iter();
        let component_id = ComponentId::from_cbor_as(iter.next().unwrap(), "component-id")?;
        let dataset_id = ComponentId::from_cbor_as(iter.next().unwrap(), "dataset-id")?;
        let collab_codec::CborValue::Array(field_items) = iter.next().unwrap() else {
            return Err(CollabError::Codec("expected table fields array".into()));
        };
        let mut fields = Vec::with_capacity(field_items.len());
        for item in field_items {
            let collab_codec::CborValue::Array(pair) = item else {
                return Err(CollabError::Codec("expected table field pair".into()));
            };
            if pair.len() != 2 {
                return Err(CollabError::Codec("invalid table field pair".into()));
            }
            let mut pair_iter = pair.into_iter();
            let field_id = collab_codec::expect_text(pair_iter.next().unwrap(), "field-id")?;
            let field_type_tag = collab_codec::expect_u64(pair_iter.next().unwrap(), "field-type")?;
            let field_type = match field_type_tag {
                0 => DatasetFieldType::Text,
                1 => DatasetFieldType::Int,
                _ => return Err(CollabError::Codec("unknown dataset field type".into())),
            };
            fields.push(DatasetField {
                field_id,
                field_type,
            });
        }
        let collab_codec::CborValue::Array(row_items) = iter.next().unwrap() else {
            return Err(CollabError::Codec("expected table rows array".into()));
        };
        let mut rows = Vec::with_capacity(row_items.len());
        for row_item in row_items {
            let collab_codec::CborValue::Array(row_pair) = row_item else {
                return Err(CollabError::Codec("expected table row pair".into()));
            };
            if row_pair.len() != 2 {
                return Err(CollabError::Codec("invalid table row pair".into()));
            }
            let mut row_iter = row_pair.into_iter();
            let row_id = collab_codec::expect_text(row_iter.next().unwrap(), "row-id")?;
            let collab_codec::CborValue::Array(cell_items) = row_iter.next().unwrap() else {
                return Err(CollabError::Codec("expected table row cells".into()));
            };
            let mut cells = Vec::with_capacity(cell_items.len());
            for cell_item in cell_items {
                let collab_codec::CborValue::Array(cell_pair) = cell_item else {
                    return Err(CollabError::Codec("expected table cell pair".into()));
                };
                if cell_pair.len() != 2 {
                    return Err(CollabError::Codec("invalid table cell pair".into()));
                }
                let mut cell_iter = cell_pair.into_iter();
                let field_id =
                    collab_codec::expect_text(cell_iter.next().unwrap(), "cell-field-id")?;
                let val_cbor = cell_iter.next().unwrap();
                let cell_val = match val_cbor {
                    collab_codec::CborValue::Null => None,
                    collab_codec::CborValue::Array(val_arr) if val_arr.len() == 2 => {
                        let mut val_iter = val_arr.into_iter();
                        let tag = collab_codec::expect_u64(val_iter.next().unwrap(), "cell-tag")?;
                        let inner = val_iter.next().unwrap();
                        match tag {
                            0 => Some(DatasetCellValue::Text(collab_codec::expect_text(
                                inner,
                                "cell-text",
                            )?)),
                            1 => {
                                let collab_codec::CborValue::Int(i) = inner else {
                                    return Err(CollabError::Codec("expected cell int".into()));
                                };
                                let v = i64::try_from(i)
                                    .map_err(|_| CollabError::Codec("cell int overflow".into()))?;
                                Some(DatasetCellValue::Int(v))
                            }
                            _ => return Err(CollabError::Codec("unknown cell value tag".into())),
                        }
                    }
                    _ => return Err(CollabError::Codec("invalid cell value".into())),
                };
                cells.push((field_id, cell_val));
            }
            rows.push(TableProjectionRow { row_id, cells });
        }
        Ok(Self {
            component_id,
            dataset_id,
            fields,
            rows,
        })
    }
}

impl ChartProjection {
    pub fn to_cbor_v1(&self) -> collab_codec::CborValue {
        collab_codec::CborValue::Array(vec![
            self.component_id.to_cbor(),
            self.dataset_id.to_cbor(),
            collab_codec::CborValue::Text(self.label_field_id.clone()),
            collab_codec::CborValue::Text(self.value_field_id.clone()),
            collab_codec::CborValue::Array(
                self.points
                    .iter()
                    .map(|pt| {
                        collab_codec::CborValue::Array(vec![
                            collab_codec::CborValue::Text(pt.row_id.clone()),
                            collab_codec::CborValue::Text(pt.label.clone()),
                            collab_codec::CborValue::Int(pt.value as i128),
                        ])
                    })
                    .collect(),
            ),
        ])
    }

    pub fn encode_v1(&self) -> Result<Vec<u8>> {
        collab_codec::encode(&self.to_cbor_v1()).map_err(CollabError::from)
    }

    pub fn decode_v1(bytes: &[u8]) -> Result<Self> {
        let root = collab_codec::decode_canonical(bytes)?;
        let collab_codec::CborValue::Array(items) = root else {
            return Err(CollabError::Codec("expected chart projection array".into()));
        };
        if items.len() != 5 {
            return Err(CollabError::Codec("invalid chart projection length".into()));
        }
        let mut iter = items.into_iter();
        let component_id = ComponentId::from_cbor_as(iter.next().unwrap(), "component-id")?;
        let dataset_id = ComponentId::from_cbor_as(iter.next().unwrap(), "dataset-id")?;
        let label_field_id = collab_codec::expect_text(iter.next().unwrap(), "label-field-id")?;
        let value_field_id = collab_codec::expect_text(iter.next().unwrap(), "value-field-id")?;
        let collab_codec::CborValue::Array(point_items) = iter.next().unwrap() else {
            return Err(CollabError::Codec("expected chart points array".into()));
        };
        let mut points = Vec::with_capacity(point_items.len());
        for pt_item in point_items {
            let collab_codec::CborValue::Array(triple) = pt_item else {
                return Err(CollabError::Codec("expected chart point triple".into()));
            };
            if triple.len() != 3 {
                return Err(CollabError::Codec("invalid chart point triple".into()));
            }
            let mut pt_iter = triple.into_iter();
            let row_id = collab_codec::expect_text(pt_iter.next().unwrap(), "row-id")?;
            let label = collab_codec::expect_text(pt_iter.next().unwrap(), "label")?;
            let collab_codec::CborValue::Int(raw_val) = pt_iter.next().unwrap() else {
                return Err(CollabError::Codec("expected chart point int".into()));
            };
            let value = i64::try_from(raw_val)
                .map_err(|_| CollabError::Codec("chart point int overflow".into()))?;
            points.push(ChartPoint {
                row_id,
                label,
                value,
            });
        }
        Ok(Self {
            component_id,
            dataset_id,
            label_field_id,
            value_field_id,
            points,
        })
    }
}

pub const PROJECTION_PATCH_BATCH_VERSION: u16 = 1;
pub const PATCH_LIST_FORMAT_VERSION: u16 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ProjectionRevision(pub u64);

/// Ephemeral runtime-instance projection stream identifier (`ADR-0015`).
///
/// Every live instance mints a unique non-zero 16-byte token (`[8B process seed, 8B monotonic
/// counter]`). All-zero `[0u8; 16]` is reserved and rejected on decode so zero-initialized host
/// structs can never match a live runtime.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ProjectionInstance([u8; 16]);

static PROJECTION_AGENT_ENTROPY: std::sync::atomic::AtomicU64 =
    std::sync::atomic::AtomicU64::new(0);

const fn splitmix64(mut x: u64) -> u64 {
    x = x.wrapping_add(0x9e37_79b9_7f4a_7c15);
    x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    x ^ (x >> 31)
}

impl ProjectionInstance {
    /// Mixes caller/agent entropy (such as an actor ID in a WebAssembly worker) into the
    /// process-wide upper-half stream seed so independent WASM linear-memory instances do not
    /// collide on `counter = 1`.
    pub fn mix_agent_entropy(sample: u64) {
        use std::sync::atomic::Ordering;
        let mut state = PROJECTION_AGENT_ENTROPY.load(Ordering::Relaxed);
        loop {
            let next = splitmix64(
                state
                    .wrapping_add(sample)
                    .wrapping_add(0x9e37_79b9_7f4a_7c15),
            );
            match PROJECTION_AGENT_ENTROPY.compare_exchange_weak(
                state,
                next,
                Ordering::Relaxed,
                Ordering::Relaxed,
            ) {
                Ok(_) => break,
                Err(observed) => state = observed,
            }
        }
    }

    pub fn new() -> Self {
        use std::collections::hash_map::DefaultHasher;
        use std::hash::{Hash, Hasher};
        use std::sync::atomic::{AtomicU64, Ordering};
        use std::sync::OnceLock;

        static PROCESS_SEED: OnceLock<[u8; 8]> = OnceLock::new();
        static NEXT_COUNTER: AtomicU64 = AtomicU64::new(1);

        let base_seed = *PROCESS_SEED.get_or_init(|| {
            let mut hasher = DefaultHasher::new();
            #[cfg(not(target_arch = "wasm32"))]
            {
                use std::collections::hash_map::RandomState;
                use std::hash::BuildHasher;
                use std::time::{SystemTime, UNIX_EPOCH};

                if let Ok(now) = SystemTime::now().duration_since(UNIX_EPOCH) {
                    now.as_nanos().hash(&mut hasher);
                }
                std::process::id().hash(&mut hasher);
                RandomState::new()
                    .hash_one(0x4152_4341_5052_4f4a_u64)
                    .hash(&mut hasher);
            }
            #[cfg(target_arch = "wasm32")]
            {
                0x4152_4341_5741_534d_u64.hash(&mut hasher);
            }
            let stack_marker = 0_u8;
            (&PROCESS_SEED as *const _ as usize).hash(&mut hasher);
            (&stack_marker as *const u8 as usize).hash(&mut hasher);
            hasher.finish().to_be_bytes()
        });

        let extra = PROJECTION_AGENT_ENTROPY.load(Ordering::Relaxed);
        let seed = (u64::from_be_bytes(base_seed) ^ extra).to_be_bytes();

        let counter = loop {
            let next = NEXT_COUNTER.fetch_add(1, Ordering::Relaxed);
            if next != 0 {
                break next;
            }
        };

        let mut bytes = [0_u8; 16];
        bytes[..8].copy_from_slice(&seed);
        bytes[8..].copy_from_slice(&counter.to_be_bytes());
        Self(bytes)
    }

    pub fn from_bytes(bytes: [u8; 16]) -> Result<Self> {
        if bytes == [0_u8; 16] {
            return Err(CollabError::Structural(
                "projection instance id must be non-zero".into(),
            ));
        }
        Ok(Self(bytes))
    }

    pub fn as_bytes(&self) -> &[u8; 16] {
        &self.0
    }
}

impl Default for ProjectionInstance {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BatchDisposition {
    Apply,
    IgnoredOld,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProjectionDiagnostic {
    PendingDependencies {
        count: usize,
    },
    ActorFork {
        actor_id: ActorId,
        canonical: ChangeId,
        quarantined: ChangeId,
    },
    Quarantined {
        changes: Vec<ChangeId>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PatchBatchV1 {
    pub batch_version: u16,
    pub patch_format_version: u16,
    pub instance: ProjectionInstance,
    pub base_revision: ProjectionRevision,
    pub revision: ProjectionRevision,
    pub patches: Vec<Patch>,
    pub diagnostics: Vec<ProjectionDiagnostic>,
}

impl PatchBatchV1 {
    pub fn to_cbor_v1(&self) -> Result<collab_codec::CborValue> {
        use collab_codec::CborValue as V;

        if self.batch_version != PROJECTION_PATCH_BATCH_VERSION
            || self.patch_format_version != PATCH_LIST_FORMAT_VERSION
        {
            return Err(CollabError::ResyncRequired {
                reason: ResyncReason::UnsupportedVersion,
            });
        }
        if self.instance.as_bytes() == &[0_u8; 16] {
            return Err(CollabError::Structural(
                "projection instance id must be non-zero".into(),
            ));
        }
        let base = self.base_revision.0;
        let end = self.revision.0;
        if !((end == base && self.patches.is_empty()) || base.checked_add(1) == Some(end)) {
            return Err(CollabError::ResyncRequired {
                reason: ResyncReason::InvalidBatch,
            });
        }

        let mut encoded_diags = Vec::with_capacity(self.diagnostics.len());
        for diag in &self.diagnostics {
            match diag {
                ProjectionDiagnostic::PendingDependencies { count } => {
                    encoded_diags
                        .push(V::Array(vec![V::Int(0), V::Int(i128::from(*count as u64))]));
                }
                ProjectionDiagnostic::ActorFork {
                    actor_id,
                    canonical,
                    quarantined,
                } => {
                    if canonical == quarantined {
                        return Err(CollabError::Structural(
                            "actor fork canonical and quarantined change ids must differ".into(),
                        ));
                    }
                    encoded_diags.push(V::Array(vec![
                        V::Int(1),
                        actor_id.to_cbor(),
                        canonical.to_cbor(),
                        quarantined.to_cbor(),
                    ]));
                }
                ProjectionDiagnostic::Quarantined { changes } => {
                    if changes.is_empty() {
                        return Err(CollabError::Structural(
                            "quarantined diagnostic change-id list must be non-empty".into(),
                        ));
                    }
                    if changes.windows(2).any(|pair| pair[0] >= pair[1]) {
                        return Err(CollabError::Structural(
                            "quarantined diagnostic change-ids must be strictly ascending".into(),
                        ));
                    }
                    encoded_diags.push(V::Array(vec![
                        V::Int(2),
                        V::Array(changes.iter().map(CborId::to_cbor).collect()),
                    ]));
                }
            }
        }

        Ok(V::Array(vec![
            V::Int(i128::from(self.batch_version)),
            V::Int(i128::from(self.patch_format_version)),
            V::Bytes(self.instance.as_bytes().to_vec()),
            V::Int(i128::from(base)),
            V::Int(i128::from(end)),
            V::Array(self.patches.iter().map(Patch::to_cbor_v1).collect()),
            V::Array(encoded_diags),
        ]))
    }

    pub fn encode_cbor_v1(&self) -> Result<Vec<u8>> {
        collab_codec::encode(&self.to_cbor_v1()?).map_err(CollabError::from)
    }

    pub fn decode_cbor_v1(bytes: &[u8]) -> Result<Self> {
        use collab_codec::CborValue as V;

        let grammar = |err: CollabError| match err {
            CollabError::Codec(msg) => CollabError::Structural(msg),
            other => other,
        };

        let root = collab_codec::decode_canonical(bytes)?;
        let items = collab_codec::expect_array(root, 7, "projection-patch-batch")
            .map_err(CollabError::from)
            .map_err(grammar)?;
        let mut iter = items.into_iter();

        let batch_version_raw = collab_codec::expect_u64(iter.next().unwrap(), "batch-version")
            .map_err(CollabError::from)
            .map_err(grammar)?;
        let patch_version_raw =
            collab_codec::expect_u64(iter.next().unwrap(), "patch-format-version")
                .map_err(CollabError::from)
                .map_err(grammar)?;
        if batch_version_raw != u64::from(PROJECTION_PATCH_BATCH_VERSION)
            || patch_version_raw != u64::from(PATCH_LIST_FORMAT_VERSION)
        {
            return Err(CollabError::ResyncRequired {
                reason: ResyncReason::UnsupportedVersion,
            });
        }

        let raw_inst = collab_codec::expect_bytes(iter.next().unwrap(), "instance-id")
            .map_err(CollabError::from)
            .map_err(grammar)?;
        let inst_arr: [u8; 16] =
            raw_inst
                .as_slice()
                .try_into()
                .map_err(|_| CollabError::InvalidIdLength {
                    expected: 16,
                    actual: raw_inst.len(),
                })?;
        let instance = ProjectionInstance::from_bytes(inst_arr)?;

        let base_revision = collab_codec::expect_u64(iter.next().unwrap(), "base-revision")
            .map_err(CollabError::from)
            .map_err(grammar)?;
        let revision = collab_codec::expect_u64(iter.next().unwrap(), "revision")
            .map_err(CollabError::from)
            .map_err(grammar)?;

        let V::Array(patch_items) = iter.next().unwrap() else {
            return Err(CollabError::Structural(
                "projection-patch-batch patches must be an array".into(),
            ));
        };
        let patches = patch_items
            .into_iter()
            .map(|item| Patch::from_cbor_v1(item).map_err(grammar))
            .collect::<Result<Vec<_>>>()?;

        let V::Array(diag_items) = iter.next().unwrap() else {
            return Err(CollabError::Structural(
                "projection-patch-batch diagnostics must be an array".into(),
            ));
        };
        let mut diagnostics = Vec::with_capacity(diag_items.len());
        for diag_val in diag_items {
            let parts = collab_codec::expect_array_min(diag_val, 1, "projection-diagnostic")
                .map_err(CollabError::from)
                .map_err(grammar)?;
            let len = parts.len();
            let mut d_iter = parts.into_iter();
            let tag = collab_codec::expect_u64(d_iter.next().unwrap(), "diagnostic-tag")
                .map_err(CollabError::from)
                .map_err(grammar)?;
            match (tag, len) {
                (0, 2) => {
                    let count_u64 =
                        collab_codec::expect_u64(d_iter.next().unwrap(), "pending-count")
                            .map_err(CollabError::from)
                            .map_err(grammar)?;
                    let count = usize::try_from(count_u64).map_err(|_| {
                        CollabError::Structural("pending-count overflows usize".into())
                    })?;
                    diagnostics.push(ProjectionDiagnostic::PendingDependencies { count });
                }
                (1, 4) => {
                    let actor_id =
                        ActorId::from_cbor_as(d_iter.next().unwrap(), "diagnostic-actor-id")
                            .map_err(grammar)?;
                    let canonical =
                        ChangeId::from_cbor_as(d_iter.next().unwrap(), "diagnostic-canonical")
                            .map_err(grammar)?;
                    let quarantined =
                        ChangeId::from_cbor_as(d_iter.next().unwrap(), "diagnostic-quarantined")
                            .map_err(grammar)?;
                    if canonical == quarantined {
                        return Err(CollabError::Structural(
                            "actor fork canonical and quarantined change ids must differ".into(),
                        ));
                    }
                    diagnostics.push(ProjectionDiagnostic::ActorFork {
                        actor_id,
                        canonical,
                        quarantined,
                    });
                }
                (2, 2) => {
                    let V::Array(raw_changes) = d_iter.next().unwrap() else {
                        return Err(CollabError::Structural(
                            "quarantined diagnostic must carry a change-id array".into(),
                        ));
                    };
                    if raw_changes.is_empty() {
                        return Err(CollabError::Structural(
                            "quarantined diagnostic change-id list must be non-empty".into(),
                        ));
                    }
                    let mut changes = Vec::with_capacity(raw_changes.len());
                    for raw_cid in raw_changes {
                        changes.push(
                            ChangeId::from_cbor_as(raw_cid, "quarantined-change-id")
                                .map_err(grammar)?,
                        );
                    }
                    if changes.windows(2).any(|pair| pair[0] >= pair[1]) {
                        return Err(CollabError::Structural(
                            "quarantined diagnostic change-ids must be strictly ascending".into(),
                        ));
                    }
                    diagnostics.push(ProjectionDiagnostic::Quarantined { changes });
                }
                _ => {
                    return Err(CollabError::Structural(
                        "unknown projection-diagnostic tag or arity".into(),
                    ));
                }
            }
        }

        if !((revision == base_revision && patches.is_empty())
            || base_revision.checked_add(1) == Some(revision))
        {
            return Err(CollabError::ResyncRequired {
                reason: ResyncReason::InvalidBatch,
            });
        }

        Ok(Self {
            batch_version: PROJECTION_PATCH_BATCH_VERSION,
            patch_format_version: PATCH_LIST_FORMAT_VERSION,
            instance,
            base_revision: ProjectionRevision(base_revision),
            revision: ProjectionRevision(revision),
            patches,
            diagnostics,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectionCursor {
    instance: ProjectionInstance,
    revision: ProjectionRevision,
}

impl ProjectionCursor {
    pub fn new(instance: ProjectionInstance, revision: ProjectionRevision) -> Self {
        Self { instance, revision }
    }

    pub fn revision(&self) -> ProjectionRevision {
        self.revision
    }

    pub fn instance(&self) -> &ProjectionInstance {
        &self.instance
    }

    /// Validate before applying a batch. A rejected batch never advances this cursor.
    pub fn classify(&self, batch: &PatchBatchV1) -> Result<BatchDisposition> {
        let reject = |reason| CollabError::ResyncRequired { reason };
        if self.instance != batch.instance {
            return Err(reject(ResyncReason::DifferentInstance));
        }
        if batch.batch_version != PROJECTION_PATCH_BATCH_VERSION
            || batch.patch_format_version != PATCH_LIST_FORMAT_VERSION
        {
            return Err(reject(ResyncReason::UnsupportedVersion));
        }
        let base = batch.base_revision.0;
        let end = batch.revision.0;
        if !((end == base && batch.patches.is_empty()) || base.checked_add(1) == Some(end)) {
            return Err(reject(ResyncReason::InvalidBatch));
        }
        if end <= self.revision.0 {
            return Ok(BatchDisposition::IgnoredOld);
        }
        if base != self.revision.0 {
            return Err(reject(ResyncReason::SequenceMismatch));
        }
        Ok(BatchDisposition::Apply)
    }

    /// Call after the renderer has successfully applied a batch classified as Apply.
    pub fn advance(&mut self, batch: &PatchBatchV1) -> Result<BatchDisposition> {
        let disposition = self.classify(batch)?;
        if disposition == BatchDisposition::Apply {
            self.revision = batch.revision;
        }
        Ok(disposition)
    }

    /// Decodes a canonical `projection-patch-batch` v1 payload, classifies it against `self`,
    /// and returns `(next_cursor, disposition)` without mutating `self`.
    pub fn classify_cbor(&self, batch_cbor: &[u8]) -> Result<(ProjectionCursor, BatchDisposition)> {
        let batch = PatchBatchV1::decode_cbor_v1(batch_cbor)?;
        let disposition = self.classify(&batch)?;
        let next = if disposition == BatchDisposition::Apply {
            ProjectionCursor {
                instance: self.instance.clone(),
                revision: batch.revision,
            }
        } else {
            self.clone()
        };
        Ok((next, disposition))
    }

    /// Mutating convenience counterpart to [`Self::classify_cbor`].
    pub fn advance_cbor(&mut self, batch_cbor: &[u8]) -> Result<BatchDisposition> {
        let (next, disposition) = self.classify_cbor(batch_cbor)?;
        *self = next;
        Ok(disposition)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn id_hex_round_trips() {
        let id = ActorId::from_hex("0000000000000000000000000000000a").unwrap();
        assert_eq!(id.to_hex(), "0000000000000000000000000000000a");
    }

    #[test]
    fn shared_map_copy_on_write_isolates_captured_handles() {
        let mut live: SharedMap<u32, String> = BTreeMap::from([(1, "one".to_string())]).into();
        let captured = live.clone();
        live.insert(2, "two".to_string());
        assert_eq!(captured.len(), 1, "captured handle must keep its content");
        assert_eq!(captured.get(&1), Some(&"one".to_string()));
        assert_eq!(live.len(), 2);
        assert_eq!(
            live,
            BTreeMap::from([(1, "one".to_string()), (2, "two".to_string())]).into()
        );
        assert_ne!(live, captured);
        let taken = std::mem::take(&mut live);
        assert!(live.is_empty());
        assert_eq!(taken.into_inner().len(), 2);
        let collected: SharedMap<u32, String> =
            vec![(3u32, "three".to_string())].into_iter().collect();
        assert_eq!(collected.share().len(), 1);
    }

    #[test]
    fn actor_sequence_zero_is_rejected() {
        assert!(matches!(
            ActorClock::new(ActorId::default(), 0),
            Err(CollabError::InvalidActorSequence)
        ));
    }

    #[test]
    fn precondition_failed_error_code_display_and_retryability() {
        use std::collections::BTreeSet;

        let err = CollabError::PreconditionFailed {
            reason: "frontier changed".into(),
        };
        assert_eq!(err.code(), "PreconditionFailed");
        assert_eq!(
            err.to_string(),
            "transaction precondition failed: frontier changed"
        );
        assert!(!err.is_retryable());
        assert!(CollabError::PendingDependencies.is_retryable());
        assert!(CollabError::AllocationFailed {
            resource: "buf",
            requested: 64,
        }
        .is_retryable());
        assert!(!CollabError::limit_exceeded(LimitKind::FrontierHeads, 257, 256).is_retryable());
        assert!(!CollabError::limit_exceeded(LimitKind::SnapshotBytes, 100, 50).is_retryable());
        assert!(!CollabError::StaleTransaction.is_retryable());
        assert!(!CollabError::InvalidRange.is_retryable());

        let preconditions = [
            TransactionPrecondition::FrontierEquals(BTreeSet::from([ChangeId::default()])),
            TransactionPrecondition::TextEquals {
                text_id: TextId::default(),
                expected: "hello".into(),
            },
            TransactionPrecondition::ComponentLifecycle {
                component_id: ComponentId::default(),
                expected: Some(ComponentLifecycleState::Detached),
            },
            TransactionPrecondition::FieldValueEquals {
                component_id: ComponentId::default(),
                field: "level".into(),
                key: None,
                expected: MarkValue::Set(CanonicalValue::Int(1)),
            },
        ];
        assert_eq!(preconditions.len(), 4);
    }

    #[test]
    fn projection_instance_mix_agent_entropy_produces_distinct_non_zero_streams() {
        ProjectionInstance::mix_agent_entropy(0x0102_0304_0506_0708);
        let a = ProjectionInstance::new();
        ProjectionInstance::mix_agent_entropy(0x8877_6655_4433_2211);
        let b = ProjectionInstance::new();
        assert_ne!(a.as_bytes(), &[0_u8; 16]);
        assert_ne!(b.as_bytes(), &[0_u8; 16]);
        assert_ne!(a, b);
        assert_ne!(a.as_bytes()[..8], b.as_bytes()[..8]);
    }

    #[test]
    fn m3_mix_agent_entropy_repeated_identical_sample_does_not_self_cancel() {
        use std::sync::atomic::Ordering;

        let before = PROJECTION_AGENT_ENTROPY.load(Ordering::Relaxed);
        let sample = 0xdead_beef_cafe_babe_u64;
        ProjectionInstance::mix_agent_entropy(sample);
        let after_first = PROJECTION_AGENT_ENTROPY.load(Ordering::Relaxed);
        ProjectionInstance::mix_agent_entropy(sample);
        let after_second = PROJECTION_AGENT_ENTROPY.load(Ordering::Relaxed);

        assert_ne!(after_first, before, "first mix must advance entropy state");
        assert_ne!(
            after_second, before,
            "second identical mix must NOT XOR-cancel back to initial state"
        );
        assert_ne!(
            after_second, after_first,
            "second identical mix must advance entropy state distinctly"
        );
    }

    #[test]
    fn scope_policy_operation_command_tags_and_conflict_reason_codes() {
        assert!(CHANGE_BODY_OPERATION_TAGS.contains(&132));
        assert_eq!(CHANGE_BODY_OPERATION_TAGS.last(), Some(&132));

        let op = Operation::ScopePolicySet(ScopePolicyV1::default());
        assert_eq!(op.opcode(), 132);
        assert_eq!(op.operation_tag(), 132);

        let cmd = Command::SetScopePolicy(ScopePolicyV1::default());
        assert_eq!(cmd.operation_tag(), 132);

        let pinned = PinnedDefinitionKey {
            type_id: "com.irrumpe.section".into(),
            schema_version: 1,
            definition_hash: [0x55; 32],
        };
        assert_eq!(
            pinned.definition_key(),
            DefinitionKey::new("com.irrumpe.section", 1)
        );
        assert_eq!(DefinitionKey::from(&pinned), pinned.definition_key());
        assert_eq!(DefinitionKey::from(pinned.clone()), pinned.definition_key());

        let reasons = [
            (
                0u8,
                PlacementConflictReason::CycleDetected,
                "cycle_detected",
            ),
            (
                1u8,
                PlacementConflictReason::TargetUnavailable,
                "target_unavailable",
            ),
            (
                2u8,
                PlacementConflictReason::SlotConstraintViolation,
                "slot_constraint_violation",
            ),
            (
                3u8,
                PlacementConflictReason::InvalidAnchorOrder,
                "invalid_anchor_order",
            ),
            (
                4u8,
                PlacementConflictReason::InvalidLifecycleTransition,
                "invalid_lifecycle_transition",
            ),
            (
                5u8,
                PlacementConflictReason::DuplicateSiblingKey,
                "duplicate_sibling_key",
            ),
        ];
        for (code, reason, name) in reasons {
            assert_eq!(reason.as_code(), code);
            assert_eq!(PlacementConflictReason::from_code(code), Some(reason));
            assert_eq!(reason.as_str(), name);
            assert_eq!(reason.to_string(), name);
        }
        assert_eq!(PlacementConflictReason::from_code(6), None);
        assert_eq!(PlacementConflictReason::from_code(u8::MAX), None);
    }

    #[test]
    fn wave3_undo_mark_errors_primary_values_and_refusal_sanitization() {
        assert_eq!(CollabError::UndoMarkEvicted.code(), "UndoMarkEvicted");
        assert_eq!(CollabError::UndoMarkStale.code(), "UndoMarkStale");
        assert!(!CollabError::UndoMarkEvicted.to_string().is_empty());
        assert!(!CollabError::UndoMarkStale.to_string().is_empty());

        // Primary values 1..=6 (6 = DuplicateSiblingKey).
        assert_eq!(PlacementConflictReason::CycleDetected.primary_value(), 1);
        assert_eq!(
            PlacementConflictReason::TargetUnavailable.primary_value(),
            2
        );
        assert_eq!(
            PlacementConflictReason::SlotConstraintViolation.primary_value(),
            3
        );
        assert_eq!(
            PlacementConflictReason::InvalidAnchorOrder.primary_value(),
            4
        );
        assert_eq!(
            PlacementConflictReason::InvalidLifecycleTransition.primary_value(),
            5
        );
        assert_eq!(
            PlacementConflictReason::DuplicateSiblingKey.primary_value(),
            6
        );

        // ComponentLifecycleKind maps every lifecycle state cleanly.
        assert_eq!(
            ComponentLifecycleState::Attached {
                target: PlacementTarget::ScopeRoot,
                index: 3,
            }
            .kind(),
            ComponentLifecycleKind::Attached
        );
        assert_eq!(
            ComponentLifecycleState::Detached.kind(),
            ComponentLifecycleKind::Detached
        );
        assert_eq!(
            ComponentLifecycleState::Tombstoned.kind(),
            ComponentLifecycleKind::Tombstoned
        );

        // Sanitization strips ';', '=', and control characters and clamps length on UTF-8 boundary.
        let sanitized = sanitize_refusal_token("bad;key=val\n\x00ééé", 14);
        assert!(!sanitized.contains(';'));
        assert!(!sanitized.contains('='));
        assert!(!sanitized.contains('\n'));
        assert!(!sanitized.contains('\0'));
        assert!(sanitized.len() <= 14);

        let placement_target = PlacementTarget::ComponentSlot {
            parent: ComponentId::from_bytes([0x22; 16]),
            slot: "body;injected=1".into(),
        };
        let placement_detail = StructuredRefusalDetail::placement(
            "InvalidPlacement",
            Some(PlacementConflictReason::DuplicateSiblingKey),
            "duplicate_sibling_key",
            ComponentId::from_bytes([0x11; 16]),
            Some(&placement_target),
            Some("com.irrumpe.section".into()),
        );
        assert_eq!(placement_detail.primary_value, 6);
        assert!(placement_detail
            .message
            .contains("reason=duplicate_sibling_key;"));
        assert!(placement_detail.message.contains("slot=body_injected_1;"));
        assert!(placement_detail
            .message
            .contains("child_type=com.irrumpe.section;"));

        let field_detail = StructuredRefusalDetail::field_refusal(
            "InvalidEnvelope",
            "schema_mismatch",
            Some(ComponentId::from_bytes([0x33; 16])),
            Some("title"),
            Some("k=v;bad"),
        );
        assert!(field_detail.message.contains("reason=schema_mismatch;"));
        assert!(field_detail.message.contains("field=title;"));
        assert!(field_detail.message.contains("map_key=k_v_bad;"));

        // Wave E Major #1: text_policy_refusal only emits validated catalog mark/inline tokens
        // and never echoes arbitrary untrusted mark keys or dynamic suggestion IDs.
        let valid_text_policy = StructuredRefusalDetail::text_policy_refusal(
            "Structural",
            "text_policy_override_violation",
            Some(ComponentId::from_bytes([0x44; 16])),
            Some("caption"),
            Some("core.bold"),
            Some("core.mention"),
        );
        assert!(valid_text_policy.message.contains("mark=core.bold;"));
        assert!(valid_text_policy.message.contains("inline=core.mention;"));

        let untrusted_text_policy = StructuredRefusalDetail::text_policy_refusal(
            "Structural",
            "text_policy_override_violation",
            Some(ComponentId::from_bytes([0x44; 16])),
            Some("caption"),
            Some("SECRET_PAYLOAD <script>"),
            Some("evil.secret"),
        );
        assert!(!untrusted_text_policy.message.contains("SECRET_PAYLOAD"));
        assert!(!untrusted_text_policy.message.contains("mark="));
        assert!(!untrusted_text_policy.message.contains("evil.secret"));
        assert!(!untrusted_text_policy.message.contains("inline="));
        let dynamic_suggestion_policy = StructuredRefusalDetail::text_policy_refusal(
            "Structural",
            "text_policy_override_violation",
            Some(ComponentId::from_bytes([0x44; 16])),
            Some("caption"),
            Some("core.suggestion:0123456789abcdef0123456789abcdef"),
            None,
        );
        assert!(!dynamic_suggestion_policy
            .message
            .contains("0123456789abcdef"));
        assert!(!dynamic_suggestion_policy.message.contains("mark="));
    }
}
