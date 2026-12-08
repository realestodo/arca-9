use std::cell::Cell;
use std::ffi::c_char;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::ptr;
use std::slice;
use std::str;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, RwLock, TryLockError};

use collab_codec::{decode_canonical_with_limits, DecodeLimits, MIB};
use collab_history::{
    canonical_value_from_cbor, decode_bulk_host_command, decode_bulk_host_step,
    decode_host_command, decode_text_anchor, encode_created_identities, encode_successor_id_map,
    encode_text_anchor_v1, TEXT_ANCHOR_FORMAT_VERSION,
};
use collab_runtime::{
    ApplyResult, BudgetLimit, CommitResult, DeferredApplyResult, DeferredChunkedCommitResult,
    DeferredCommitResult, DeferredUndoToMarkResult, DocumentRuntime, StagedCommitError,
};
use collab_snapshot::Snapshot;
use collab_types::{
    ActorId, AnchorAssociation, ArtifactKind, AuthoringPrivileges, BatchDisposition,
    CanonicalValue, ChangeId, CollabError, Command, CommentId, ComponentId, ComponentKernelError,
    DocumentId, KernelStateHash, LimitKind, MarkBoundaryMode, MetadataValue, Patch, PatchBatchV1,
    ProjectionCursor, ProjectionDiagnostic, ProjectionInstance, ProjectionRevision, ResyncReason,
    ScopeId, SnapshotBlobHash, SnapshotInvariant, TextId, TransactionHandle, TransactionMetadata,
    UndoReason, PATCH_FORMAT_VERSION_V1, PROJECTION_PATCH_BATCH_VERSION,
};

pub type ArcaStatusCode = u32;

pub const ARCA_ABI_VERSION_MAJOR: u16 = 1;
pub const ARCA_ABI_VERSION_MINOR: u16 = 3;

pub const ARCA_PATCH_FORMAT_VERSION_V1: u16 = PATCH_FORMAT_VERSION_V1;
pub const ARCA_TEXT_ANCHOR_VERSION_V1: u16 = TEXT_ANCHOR_FORMAT_VERSION;
pub const ARCA_PATCH_BATCH_VERSION_V1: u16 = PROJECTION_PATCH_BATCH_VERSION;
const ARCA_SYNC_PROTOCOL_VERSION: u16 = collab_types::SYNC_PROTOCOL_FRAME_VERSION;

/// ADR-0019 version mask: bit `v - 1` advertises artifact version `v`.
const fn version_mask(version: u16) -> u32 {
    1 << (version - 1)
}

pub const ARCA_STATUS_OK: ArcaStatusCode = 0;
pub const ARCA_STATUS_NULL_POINTER: ArcaStatusCode = 1;
pub const ARCA_STATUS_INVALID_ID: ArcaStatusCode = 2;
pub const ARCA_STATUS_INVALID_UTF8: ArcaStatusCode = 3;
pub const ARCA_STATUS_RUNTIME_ERROR: ArcaStatusCode = 4;
pub const ARCA_STATUS_INVALID_ARGUMENT: ArcaStatusCode = 7;
pub const ARCA_STATUS_INVALID_RANGE: ArcaStatusCode = 8;
pub const ARCA_STATUS_INVALID_ANCHOR: ArcaStatusCode = 9;
pub const ARCA_STATUS_PENDING_DEPENDENCIES: ArcaStatusCode = 10;
pub const ARCA_STATUS_UNSUPPORTED_UNDO: ArcaStatusCode = 11;
pub const ARCA_STATUS_STALE_TRANSACTION: ArcaStatusCode = 12;
pub const ARCA_STATUS_UNKNOWN_TRANSACTION: ArcaStatusCode = 13;
pub const ARCA_STATUS_EMPTY_TRANSACTION: ArcaStatusCode = 14;
pub const ARCA_STATUS_LIMIT_EXCEEDED: ArcaStatusCode = 15;
pub const ARCA_STATUS_ALLOCATION_FAILED: ArcaStatusCode = 16;
pub const ARCA_STATUS_UNSUPPORTED_ARTIFACT_VERSION: ArcaStatusCode = 17;
pub const ARCA_STATUS_INVALID_SNAPSHOT: ArcaStatusCode = 18;
pub const ARCA_STATUS_CODEC_ERROR: ArcaStatusCode = 19;
pub const ARCA_STATUS_STRUCTURAL_ERROR: ArcaStatusCode = 20;
pub const ARCA_STATUS_REVISION_MISMATCH: ArcaStatusCode = 21;
pub const ARCA_STATUS_ACTOR_EXHAUSTED: ArcaStatusCode = 22;
pub const ARCA_STATUS_COMPONENT_KERNEL_ERROR: ArcaStatusCode = 23;
pub const ARCA_STATUS_INVALID_COMPONENT_PLACEMENT: ArcaStatusCode = 24;
pub const ARCA_STATUS_COMPONENT_TOMBSTONED: ArcaStatusCode = 25;
pub const ARCA_STATUS_AUTHORING_RECONCILIATION_REQUIRED: ArcaStatusCode = 26;
pub const ARCA_STATUS_HANDLE_BUSY: ArcaStatusCode = 27;
pub const ARCA_STATUS_HANDLE_POISONED: ArcaStatusCode = 28;
pub const ARCA_STATUS_PANIC: ArcaStatusCode = 255;

pub const ARCA_CAP_CAUSAL_DATASET_REGISTERS: u32 = 1 << 0;
pub const ARCA_CAP_PROJECTION_REVISIONS_V1: u32 = 1 << 2;
pub const ARCA_CAP_COMPONENT_REGISTRY_ATTESTATION: u32 = 1 << 5;
/// The generic host-command write surface (RM4.5 R4): `arca_runtime_transact_host_command`,
/// `arca_runtime_execute_host_command`, and the accessors `arca_runtime_state_profiles` and
/// `arca_runtime_registry_keys` exist and follow ADR-0022 decision 5.
pub const ARCA_CAP_GENERIC_HOST_COMMANDS: u32 = 1 << 6;
/// The generic read surface (roadmap step 2, RM6): `arca_runtime_read` answers one canonical
/// CBOR read query (`read-query`, wire-protocol.cddl) with the canonical CBOR of its view.
pub const ARCA_CAP_GENERIC_READS: u32 = 1 << 7;
/// Native C ABI v1.3 surface (ADR-0019 Amendment 1): deferred-hash commit/apply/undo/redo,
/// chunked multi-change commits, atomic subtree tombstoning, budget telemetry, `SuccessorIdMap`
/// seeding, monotonic `UndoMark`/depths, sanitized `last_error_message`, and structural authoring
/// privileges.
pub const ARCA_CAP_NATIVE_ABI_V1_3: u32 = 1 << 8;
pub const ARCA_CAP_ALL: u32 = ARCA_CAP_CAUSAL_DATASET_REGISTERS
    | ARCA_CAP_PROJECTION_REVISIONS_V1
    | ARCA_CAP_COMPONENT_REGISTRY_ATTESTATION
    | ARCA_CAP_GENERIC_HOST_COMMANDS
    | ARCA_CAP_GENERIC_READS
    | ARCA_CAP_NATIVE_ABI_V1_3;

pub const ARCA_MARK_BOUNDARY_FIXED: u32 = 0;
pub const ARCA_MARK_BOUNDARY_EXPANDING: u32 = 1;
pub const ARCA_MARK_BOUNDARY_EXPLICIT: u32 = 2;

pub const ARCA_ANCHOR_ASSOC_BEFORE_CONCURRENT: u32 = 0;
pub const ARCA_ANCHOR_ASSOC_AFTER_CONCURRENT: u32 = 1;

pub const ARCA_COMMAND_INSERT_TEXT: u32 = 1;
pub const ARCA_COMMAND_DELETE_TEXT: u32 = 2;
pub const ARCA_COMMAND_SET_MARK: u32 = 3;
pub const ARCA_COMMAND_CLEAR_MARK: u32 = 4;
pub const ARCA_COMMAND_CREATE_TEXT_COMMENT: u32 = 5;

pub const ARCA_BATCH_DISPOSITION_IGNORED_OLD: u8 = 0;
pub const ARCA_BATCH_DISPOSITION_APPLY: u8 = 1;

pub const ARCA_SUBCODE_NONE: u32 = 0;

pub const ARCA_SUBCODE_ID_INVALID_LENGTH: u32 = 0;
pub const ARCA_SUBCODE_ID_INVALID_HEX_LENGTH: u32 = 1;
pub const ARCA_SUBCODE_ID_INVALID_HEX_CHARACTER: u32 = 2;

pub const ARCA_SUBCODE_RANGE_INVALID_RANGE: u32 = 0;
pub const ARCA_SUBCODE_RANGE_UNKNOWN_CHANGE: u32 = 1;
pub const ARCA_SUBCODE_RANGE_UNKNOWN_ATOM: u32 = 2;

pub const ARCA_SUBCODE_UNDO_GENERIC: u32 = 0;
pub const ARCA_SUBCODE_UNDO_AVAILABLE: u32 = 1;
pub const ARCA_SUBCODE_UNDO_DISABLED: u32 = 2;
pub const ARCA_SUBCODE_UNDO_INVALID_METADATA: u32 = 3;
pub const ARCA_SUBCODE_UNDO_UNSUPPORTED_OPERATIONS: u32 = 4;
pub const ARCA_SUBCODE_UNDO_HISTORY_COMPACTED: u32 = 5;
pub const ARCA_SUBCODE_UNDO_UNKNOWN_CHANGE: u32 = 6;
pub const ARCA_SUBCODE_UNDO_NO_VISIBLE_EFFECT: u32 = 7;

pub const ARCA_SUBCODE_STALE_TRANSACTION: u32 = 0;
pub const ARCA_SUBCODE_STALE_PRECONDITION_FAILED: u32 = 1;
pub const ARCA_SUBCODE_STALE_DOCUMENT_SEALED: u32 = 2;
pub const ARCA_SUBCODE_STALE_UNDO_MARK_EVICTED: u32 = 3;
pub const ARCA_SUBCODE_STALE_UNDO_MARK_STALE: u32 = 4;

pub const ARCA_SUBCODE_EMPTY_OPERATIONS: u32 = 0;
pub const ARCA_SUBCODE_EMPTY_INSERT_RUN: u32 = 1;

pub const ARCA_SUBCODE_LIMIT_CBOR_INPUT_BYTES: u32 = 1;
pub const ARCA_SUBCODE_LIMIT_CBOR_NESTING_DEPTH: u32 = 2;
pub const ARCA_SUBCODE_LIMIT_CBOR_TOTAL_VALUES: u32 = 3;
pub const ARCA_SUBCODE_LIMIT_CBOR_ARRAY_ENTRIES: u32 = 4;
pub const ARCA_SUBCODE_LIMIT_CBOR_MAP_ENTRIES: u32 = 5;
pub const ARCA_SUBCODE_LIMIT_CBOR_BYTE_STRING_BYTES: u32 = 6;
pub const ARCA_SUBCODE_LIMIT_CBOR_TEXT_STRING_BYTES: u32 = 7;
pub const ARCA_SUBCODE_LIMIT_CBOR_TOTAL_PAYLOAD_BYTES: u32 = 8;
pub const ARCA_SUBCODE_LIMIT_CHANGE_BYTES: u32 = 9;
pub const ARCA_SUBCODE_LIMIT_OPERATIONS_PER_CHANGE: u32 = 10;
pub const ARCA_SUBCODE_LIMIT_DIRECT_DEPENDENCIES: u32 = 11;
pub const ARCA_SUBCODE_LIMIT_METADATA_BYTES: u32 = 12;
pub const ARCA_SUBCODE_LIMIT_INSERT_RUN_BYTES: u32 = 13;
pub const ARCA_SUBCODE_LIMIT_DELETE_INTERVALS: u32 = 14;
pub const ARCA_SUBCODE_LIMIT_PENDING_CHANGES: u32 = 15;
pub const ARCA_SUBCODE_LIMIT_PENDING_BYTES: u32 = 16;
pub const ARCA_SUBCODE_LIMIT_DEPENDENCY_FANOUT: u32 = 17;
pub const ARCA_SUBCODE_LIMIT_FRONTIER_HEADS: u32 = 18;
pub const ARCA_SUBCODE_LIMIT_SNAPSHOT_BYTES: u32 = 19;
pub const ARCA_SUBCODE_LIMIT_LIVE_COMPONENTS: u32 = 20;
pub const ARCA_SUBCODE_LIMIT_TOMBSTONED_COMPONENTS: u32 = 21;
pub const ARCA_SUBCODE_LIMIT_COMPONENT_DEFINITIONS: u32 = 22;
pub const ARCA_SUBCODE_LIMIT_SNAPSHOT_VALUES: u32 = 23;

pub const ARCA_SUBCODE_ARTIFACT_CHANGE_BODY: u32 = 1;
pub const ARCA_SUBCODE_ARTIFACT_CANONICAL_STATE: u32 = 2;
pub const ARCA_SUBCODE_ARTIFACT_SNAPSHOT_BLOB: u32 = 3;
pub const ARCA_SUBCODE_ARTIFACT_SYNC_PROTOCOL_FRAME: u32 = 4;
pub const ARCA_SUBCODE_ARTIFACT_PATCH_LIST: u32 = 5;
pub const ARCA_SUBCODE_ARTIFACT_TEXT_ANCHOR: u32 = 6;
pub const ARCA_SUBCODE_ARTIFACT_NATIVE_ABI: u32 = 7;

pub const ARCA_SUBCODE_SNAPSHOT_ACTOR_CLOCK: u32 = 1;
pub const ARCA_SUBCODE_SNAPSHOT_FRONTIER: u32 = 2;
pub const ARCA_SUBCODE_SNAPSHOT_CHANGE_IDENTITY_REUSE: u32 = 3;
pub const ARCA_SUBCODE_SNAPSHOT_QUARANTINE_OVERLAP: u32 = 4;
pub const ARCA_SUBCODE_SNAPSHOT_COMPONENT_IDENTITY: u32 = 5;
pub const ARCA_SUBCODE_SNAPSHOT_COMPONENT_KEY: u32 = 6;
pub const ARCA_SUBCODE_SNAPSHOT_TEXT_OWNERSHIP: u32 = 7;
pub const ARCA_SUBCODE_SNAPSHOT_COMPONENT_REFERENCE: u32 = 8;
pub const ARCA_SUBCODE_SNAPSHOT_DATASET_REFERENCE: u32 = 9;
pub const ARCA_SUBCODE_SNAPSHOT_VIEW_FIELD: u32 = 10;
pub const ARCA_SUBCODE_SNAPSHOT_ANCHOR: u32 = 11;
pub const ARCA_SUBCODE_SNAPSHOT_OPERATION_IDENTITY: u32 = 12;
pub const ARCA_SUBCODE_SNAPSHOT_CANONICAL_CACHE: u32 = 13;

pub const ARCA_SUBCODE_STRUCTURAL_GENERIC: u32 = 0;
pub const ARCA_SUBCODE_STRUCTURAL_INVALID_ACTOR_SEQUENCE: u32 = 1;
pub const ARCA_SUBCODE_STRUCTURAL_INVALID_OPERATION_INDEX: u32 = 2;
pub const ARCA_SUBCODE_STRUCTURAL_ACTOR_FORK: u32 = 3;

pub const ARCA_SUBCODE_REVISION_STALE_PROJECTION_REVISION: u32 = 1;
pub const ARCA_SUBCODE_REVISION_PROJECTION_INSTANCE_MISMATCH: u32 = 2;
pub const ARCA_SUBCODE_REVISION_RESYNC_DIFFERENT_INSTANCE: u32 = 3;
pub const ARCA_SUBCODE_REVISION_RESYNC_UNSUPPORTED_VERSION: u32 = 4;
pub const ARCA_SUBCODE_REVISION_RESYNC_INVALID_BATCH: u32 = 5;
pub const ARCA_SUBCODE_REVISION_RESYNC_SEQUENCE_MISMATCH: u32 = 6;

pub const ARCA_SUBCODE_EXHAUSTED_ACTOR_SEQUENCE: u32 = 1;
pub const ARCA_SUBCODE_EXHAUSTED_REVISION: u32 = 2;

pub const ARCA_SUBCODE_KERNEL_COMPONENT_DEFINITION_CONFLICT: u32 = 1;
pub const ARCA_SUBCODE_KERNEL_UNSUPPORTED_COMPONENT_VERSION: u32 = 2;
pub const ARCA_SUBCODE_KERNEL_UNSUPPORTED_STATE_PROFILE: u32 = 3;
pub const ARCA_SUBCODE_KERNEL_INVALID_DEFINITION: u32 = 4;
pub const ARCA_SUBCODE_KERNEL_INVALID_ENVELOPE: u32 = 5;
pub const ARCA_SUBCODE_KERNEL_OWNERSHIP_CONFLICT: u32 = 6;
pub const ARCA_SUBCODE_KERNEL_INVALID_COMPONENT_REFERENCE: u32 = 7;
pub const ARCA_SUBCODE_KERNEL_INVALID_PLACEMENT: u32 = 8;
pub const ARCA_SUBCODE_KERNEL_COMPONENT_TOMBSTONED: u32 = 9;
pub const ARCA_SUBCODE_KERNEL_MIGRATION_UNAVAILABLE: u32 = 10;
pub const ARCA_SUBCODE_KERNEL_REGISTRY_MISMATCH: u32 = 11;
pub const ARCA_SUBCODE_KERNEL_LIMIT_EXCEEDED: u32 = 12;

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ArcaId16 {
    pub bytes: [u8; 16],
}

/// Borrowed read-only byte slice passed into batch C ABI v1.1 entry points.
///
/// Follows ADR-0019 section 2: when `len == 0`, `ptr` may be null; when
/// `len > 0` and `ptr` is null, the entry point fails closed with
/// [`ARCA_STATUS_NULL_POINTER`].
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ArcaByteSlice {
    pub ptr: *const u8,
    pub len: u64,
}

impl Default for ArcaByteSlice {
    fn default() -> Self {
        Self::empty()
    }
}

impl ArcaByteSlice {
    pub const fn empty() -> Self {
        Self {
            ptr: ptr::null(),
            len: 0,
        }
    }

    pub const fn from_slice(bytes: &[u8]) -> Self {
        Self {
            ptr: bytes.as_ptr(),
            len: bytes.len() as u64,
        }
    }
}

/// Instance-scoped R0 projection cursor (`ADR-0015`) across the C ABI v1.1 boundary.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ArcaProjectionCursor {
    pub instance_id: ArcaId16,
    pub revision: u64,
}

impl ArcaProjectionCursor {
    fn from_core(cursor: &ProjectionCursor) -> Self {
        Self {
            instance_id: ArcaId16 {
                bytes: *cursor.instance().as_bytes(),
            },
            revision: cursor.revision().0,
        }
    }
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ArcaCommand {
    pub kind: u32,
    pub tag_u32: u32,
    pub reserved_u32: u32,
    pub primary_id: ArcaId16,
    pub start_index: u64,
    pub end_index: u64,
    pub str1_ptr: *const u8,
    pub str1_len: u64,
    pub str2_ptr: *const u8,
    pub str2_len: u64,
    pub str3_ptr: *const u8,
    pub str3_len: u64,
    pub bytes_ptr: *const u8,
    pub bytes_len: u64,
}

impl Default for ArcaCommand {
    fn default() -> Self {
        Self {
            kind: 0,
            tag_u32: 0,
            reserved_u32: 0,
            primary_id: ArcaId16::default(),
            start_index: 0,
            end_index: 0,
            str1_ptr: ptr::null(),
            str1_len: 0,
            str2_ptr: ptr::null(),
            str2_len: 0,
            str3_ptr: ptr::null(),
            str3_len: 0,
            bytes_ptr: ptr::null(),
            bytes_len: 0,
        }
    }
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ArcaHash32 {
    pub bytes: [u8; 32],
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ArcaAbiVersion {
    pub major: u16,
    pub minor: u16,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ArcaAbiCapabilities {
    pub abi_version: ArcaAbiVersion,
    pub default_change_body_version: u16,
    pub default_canonical_state_epoch: u16,
    pub default_snapshot_format_version: u16,
    pub default_protocol_version: u16,
    pub patch_format_version: u16,
    pub text_anchor_version: u16,
    pub supported_change_body_mask: u32,
    pub supported_state_epoch_mask: u32,
    pub supported_snapshot_version_mask: u32,
    pub supported_protocol_version_mask: u32,
    pub capability_flags: u32,
    pub reserved: u32,
}

/// The sizes of the host-allocated structs whose layout changed in RM4.5 (RM4.5 review fix F2): a
/// host compares them with the structs of its own header on first use, so a library and a header
/// of two layout generations fail with a clear error instead of corrupting memory. The layout of
/// a struct before the first release is amended in place (ADR-0019 decision 8), and this record is
/// the guard.
#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ArcaAbiLayout {
    pub command_size: u32,
    pub commit_result_size: u32,
}

#[repr(C)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct ArcaErrorDetail {
    pub status: ArcaStatusCode,
    pub subcode: u32,
    pub primary_value: u64,
    pub secondary_value: u64,
    pub reserved: u64,
}

impl ArcaErrorDetail {
    pub const fn ok() -> Self {
        Self {
            status: ARCA_STATUS_OK,
            subcode: ARCA_SUBCODE_NONE,
            primary_value: 0,
            secondary_value: 0,
            reserved: 0,
        }
    }

    pub const fn status_only(status: ArcaStatusCode) -> Self {
        Self {
            status,
            subcode: ARCA_SUBCODE_NONE,
            primary_value: 0,
            secondary_value: 0,
            reserved: 0,
        }
    }

    pub const fn with_subcode(
        status: ArcaStatusCode,
        subcode: u32,
        primary_value: u64,
        secondary_value: u64,
    ) -> Self {
        Self {
            status,
            subcode,
            primary_value,
            secondary_value,
            reserved: 0,
        }
    }
}

/// Opaque heap allocation owner for [`ArcaByteBuffer`].
///
/// The buffer owner stores an exact-sized `Box<[u8]>` so deallocation in
/// [`arca_buffer_free`] never depends on caller-mutable pointer or length
/// fields.
pub struct ArcaBufferOwner {
    bytes: Box<[u8]>,
}

/// Move-only owned byte buffer returned across the C ABI v1 boundary.
///
/// Intentionally does not implement `Copy` or `Clone`.
#[repr(C)]
#[derive(Debug)]
pub struct ArcaByteBuffer {
    pub ptr: *const u8,
    pub len: u64,
    pub owner: *mut ArcaBufferOwner,
}

impl Default for ArcaByteBuffer {
    fn default() -> Self {
        Self::empty()
    }
}

impl ArcaByteBuffer {
    pub const fn empty() -> Self {
        Self {
            ptr: ptr::null(),
            len: 0,
            owner: ptr::null_mut(),
        }
    }

    pub fn from_vec(bytes: Vec<u8>) -> Self {
        if bytes.is_empty() {
            return Self::empty();
        }
        let owner = Box::new(ArcaBufferOwner {
            bytes: bytes.into_boxed_slice(),
        });
        let owner_ptr = Box::into_raw(owner);
        // Derive `ptr` and `len` from the heap-allocated `ArcaBufferOwner`
        // after `Box::into_raw` so no move of `Box<[u8]>` can invalidate
        // the slice pointer under Stacked Borrows / Miri.
        // SAFETY: `owner_ptr` was just allocated by `Box::into_raw` and is
        // uniquely owned by the returned `ArcaByteBuffer`.
        let (ptr, len) = unsafe {
            let slice: &[u8] = &(*owner_ptr).bytes;
            (slice.as_ptr(), slice.len() as u64)
        };
        Self {
            ptr,
            len,
            owner: owner_ptr,
        }
    }
}

/// Move-only result of a local document mutation.
///
/// Intentionally does not implement `Copy` or `Clone`.
#[repr(C)]
#[derive(Debug, Default)]
pub struct ArcaCommitResult {
    pub change_id: ArcaHash32,
    pub state_hash: ArcaHash32,
    pub patch_format_version: u16,
    pub reserved_u16: [u16; 3],
    pub outbound_change: ArcaByteBuffer,
    pub patch_list_cbor: ArcaByteBuffer,
    /// The identities that the change created, in creation order: a canonical
    /// `created-identities` list (`[* [kind, id16]]`, wire-protocol.cddl). Always a definite
    /// array, empty (`0x80`) when the change created nothing (ADR-0022 decision 2.1).
    pub created_cbor: ArcaByteBuffer,
}

/// Move-only result of applying a remote change.
///
/// Intentionally does not implement `Copy` or `Clone`.
#[repr(C)]
#[derive(Debug, Default)]
pub struct ArcaApplyResult {
    pub accepted_changes: u64,
    pub pending_changes: u64,
    pub state_hash: ArcaHash32,
    pub patch_format_version: u16,
    pub reserved_u16: [u16; 3],
    pub patch_list_cbor: ArcaByteBuffer,
}

/// Move-only snapshot artifact emitted across the C ABI v1 boundary.
///
/// Intentionally does not implement `Copy` or `Clone`.
#[repr(C)]
#[derive(Debug, Default)]
pub struct ArcaSnapshotArtifact {
    pub snapshot_format_version: u16,
    pub canonical_state_epoch: u16,
    pub reserved_u32: u32,
    pub snapshot_blob_bytes: ArcaByteBuffer,
    pub snapshot_blob_hash: ArcaHash32,
    pub canonical_state_bytes: ArcaByteBuffer,
    pub kernel_state_hash: ArcaHash32,
}

/// Move-only deferred-hash result of a local document mutation (`native-abi` 1.3,
/// ADR-0019 Amendment 1). Omits `state_hash` to avoid eager canonical hashing on hot paths.
///
/// Intentionally does not implement `Copy` or `Clone`.
#[repr(C)]
#[derive(Debug, Default)]
pub struct ArcaDeferredCommitResult {
    pub change_id: ArcaHash32,
    pub patch_format_version: u16,
    pub reserved_u16: [u16; 3],
    pub outbound_change: ArcaByteBuffer,
    pub patch_list_cbor: ArcaByteBuffer,
    pub created_cbor: ArcaByteBuffer,
}

/// Move-only deferred-hash result of applying remote changes (`native-abi` 1.3,
/// ADR-0019 Amendment 1). Omits `state_hash` to avoid eager canonical hashing on hot paths.
///
/// Intentionally does not implement `Copy` or `Clone`.
#[repr(C)]
#[derive(Debug, Default)]
pub struct ArcaDeferredApplyResult {
    pub accepted_changes: u64,
    pub pending_changes: u64,
    pub patch_format_version: u16,
    pub reserved_u16: [u16; 3],
    pub patch_list_cbor: ArcaByteBuffer,
}

/// Move-only result of a chunked multi-change commit (`native-abi` 1.3, ADR-0019 Amendment 1).
///
/// Intentionally does not implement `Copy` or `Clone`.
#[repr(C)]
#[derive(Debug, Default)]
pub struct ArcaChunkedCommitResult {
    pub group_id: ArcaId16,
    pub change_ids_cbor: ArcaByteBuffer,
    pub changes_cbor: ArcaByteBuffer,
    pub created_cbor: ArcaByteBuffer,
    pub patches_cbor: ArcaByteBuffer,
    pub patch_format_version: u16,
    pub has_state_hash: u8,
    pub _reserved: [u8; 5],
    pub state_hash: ArcaHash32,
}

/// Move-only result of `arca_runtime_undo_to_mark_deferred_hash` (`native-abi` 1.3,
/// ADR-0019 Amendment 1).
///
/// Intentionally does not implement `Copy` or `Clone`.
#[repr(C)]
#[derive(Debug, Default)]
pub struct ArcaUndoToMarkResult {
    pub mark_id: u64,
    pub undo_depth: u64,
    pub redo_depth: u64,
    pub change_ids_cbor: ArcaByteBuffer,
    pub changes_cbor: ArcaByteBuffer,
    pub patches_cbor: ArcaByteBuffer,
    pub patch_format_version: u16,
    pub can_undo: u8,
    pub can_redo: u8,
    pub has_state_hash: u8,
    pub _reserved: [u8; 3],
    pub state_hash: ArcaHash32,
}

#[derive(Debug, Clone, Default)]
struct ArcaErrorState {
    detail: ArcaErrorDetail,
    message: Option<String>,
}

/// Opaque runtime handle with non-blocking shared-read / exclusive-write
/// synchronization and panic poisoning.
pub struct ArcaRuntime {
    poisoned: AtomicBool,
    runtime: RwLock<DocumentRuntime>,
    last_error: Mutex<ArcaErrorState>,
}

const _: fn() = || {
    fn assert_send_sync<T: Send + Sync>() {}
    assert_send_sync::<ArcaRuntime>();
};

impl ArcaRuntime {
    fn new(runtime: DocumentRuntime) -> Self {
        Self {
            poisoned: AtomicBool::new(false),
            runtime: RwLock::new(runtime),
            last_error: Mutex::new(ArcaErrorState {
                detail: ArcaErrorDetail::ok(),
                message: None,
            }),
        }
    }

    fn record_handle_error(&self, detail: ArcaErrorDetail, message: Option<String>) {
        let mut state = self.last_error.lock().unwrap_or_else(|e| e.into_inner());
        state.detail = detail;
        state.message = message;
    }

    fn clear_handle_error_message(&self) {
        let mut state = self.last_error.lock().unwrap_or_else(|e| e.into_inner());
        state.message = None;
    }
}

thread_local! {
    static LAST_THREAD_ERROR: Cell<ArcaErrorDetail> = const { Cell::new(ArcaErrorDetail::ok()) };
}

fn set_thread_error(detail: ArcaErrorDetail) {
    LAST_THREAD_ERROR.with(|slot| slot.set(detail));
}

fn get_thread_error() -> ArcaErrorDetail {
    LAST_THREAD_ERROR.with(Cell::get)
}

pub fn limit_kind_subcode(kind: LimitKind) -> u32 {
    match kind {
        LimitKind::CborInputBytes => ARCA_SUBCODE_LIMIT_CBOR_INPUT_BYTES,
        LimitKind::CborNestingDepth => ARCA_SUBCODE_LIMIT_CBOR_NESTING_DEPTH,
        LimitKind::CborTotalValues => ARCA_SUBCODE_LIMIT_CBOR_TOTAL_VALUES,
        LimitKind::CborArrayEntries => ARCA_SUBCODE_LIMIT_CBOR_ARRAY_ENTRIES,
        LimitKind::CborMapEntries => ARCA_SUBCODE_LIMIT_CBOR_MAP_ENTRIES,
        LimitKind::CborByteStringBytes => ARCA_SUBCODE_LIMIT_CBOR_BYTE_STRING_BYTES,
        LimitKind::CborTextStringBytes => ARCA_SUBCODE_LIMIT_CBOR_TEXT_STRING_BYTES,
        LimitKind::CborTotalPayloadBytes => ARCA_SUBCODE_LIMIT_CBOR_TOTAL_PAYLOAD_BYTES,
        LimitKind::ChangeBytes => ARCA_SUBCODE_LIMIT_CHANGE_BYTES,
        LimitKind::OperationsPerChange => ARCA_SUBCODE_LIMIT_OPERATIONS_PER_CHANGE,
        LimitKind::DirectDependencies => ARCA_SUBCODE_LIMIT_DIRECT_DEPENDENCIES,
        LimitKind::MetadataBytes => ARCA_SUBCODE_LIMIT_METADATA_BYTES,
        LimitKind::InsertRunBytes => ARCA_SUBCODE_LIMIT_INSERT_RUN_BYTES,
        LimitKind::DeleteIntervals => ARCA_SUBCODE_LIMIT_DELETE_INTERVALS,
        LimitKind::PendingChanges => ARCA_SUBCODE_LIMIT_PENDING_CHANGES,
        LimitKind::PendingBytes => ARCA_SUBCODE_LIMIT_PENDING_BYTES,
        LimitKind::DependencyFanout => ARCA_SUBCODE_LIMIT_DEPENDENCY_FANOUT,
        LimitKind::FrontierHeads => ARCA_SUBCODE_LIMIT_FRONTIER_HEADS,
        LimitKind::SnapshotBytes => ARCA_SUBCODE_LIMIT_SNAPSHOT_BYTES,
        LimitKind::LiveComponents => ARCA_SUBCODE_LIMIT_LIVE_COMPONENTS,
        LimitKind::TombstonedComponents => ARCA_SUBCODE_LIMIT_TOMBSTONED_COMPONENTS,
        LimitKind::ComponentDefinitions => ARCA_SUBCODE_LIMIT_COMPONENT_DEFINITIONS,
        LimitKind::SnapshotValues => ARCA_SUBCODE_LIMIT_SNAPSHOT_VALUES,
    }
}

pub fn artifact_kind_subcode(kind: ArtifactKind) -> u32 {
    match kind {
        ArtifactKind::ChangeBody => ARCA_SUBCODE_ARTIFACT_CHANGE_BODY,
        ArtifactKind::CanonicalState => ARCA_SUBCODE_ARTIFACT_CANONICAL_STATE,
        ArtifactKind::SnapshotBlob => ARCA_SUBCODE_ARTIFACT_SNAPSHOT_BLOB,
        ArtifactKind::SyncProtocolFrame => ARCA_SUBCODE_ARTIFACT_SYNC_PROTOCOL_FRAME,
        ArtifactKind::PatchList => ARCA_SUBCODE_ARTIFACT_PATCH_LIST,
        ArtifactKind::TextAnchor => ARCA_SUBCODE_ARTIFACT_TEXT_ANCHOR,
        ArtifactKind::NativeAbi => ARCA_SUBCODE_ARTIFACT_NATIVE_ABI,
    }
}

pub fn snapshot_invariant_subcode(invariant: SnapshotInvariant) -> u32 {
    match invariant {
        SnapshotInvariant::ActorClock => ARCA_SUBCODE_SNAPSHOT_ACTOR_CLOCK,
        SnapshotInvariant::Frontier => ARCA_SUBCODE_SNAPSHOT_FRONTIER,
        SnapshotInvariant::ChangeIdentityReuse => ARCA_SUBCODE_SNAPSHOT_CHANGE_IDENTITY_REUSE,
        SnapshotInvariant::QuarantineOverlap => ARCA_SUBCODE_SNAPSHOT_QUARANTINE_OVERLAP,
        SnapshotInvariant::ComponentIdentity => ARCA_SUBCODE_SNAPSHOT_COMPONENT_IDENTITY,
        SnapshotInvariant::ComponentKey => ARCA_SUBCODE_SNAPSHOT_COMPONENT_KEY,
        SnapshotInvariant::TextOwnership => ARCA_SUBCODE_SNAPSHOT_TEXT_OWNERSHIP,
        SnapshotInvariant::ComponentReference => ARCA_SUBCODE_SNAPSHOT_COMPONENT_REFERENCE,
        SnapshotInvariant::DatasetReference => ARCA_SUBCODE_SNAPSHOT_DATASET_REFERENCE,
        SnapshotInvariant::ViewField => ARCA_SUBCODE_SNAPSHOT_VIEW_FIELD,
        SnapshotInvariant::Anchor => ARCA_SUBCODE_SNAPSHOT_ANCHOR,
        SnapshotInvariant::OperationIdentity => ARCA_SUBCODE_SNAPSHOT_OPERATION_IDENTITY,
        SnapshotInvariant::CanonicalCache => ARCA_SUBCODE_SNAPSHOT_CANONICAL_CACHE,
    }
}

pub fn undo_reason_subcode(reason: UndoReason) -> u32 {
    match reason {
        UndoReason::Available => ARCA_SUBCODE_UNDO_AVAILABLE,
        UndoReason::Disabled => ARCA_SUBCODE_UNDO_DISABLED,
        UndoReason::InvalidMetadata => ARCA_SUBCODE_UNDO_INVALID_METADATA,
        UndoReason::UnsupportedOperations => ARCA_SUBCODE_UNDO_UNSUPPORTED_OPERATIONS,
        UndoReason::HistoryCompacted => ARCA_SUBCODE_UNDO_HISTORY_COMPACTED,
        UndoReason::UnknownChange => ARCA_SUBCODE_UNDO_UNKNOWN_CHANGE,
        UndoReason::NoVisibleEffect => ARCA_SUBCODE_UNDO_NO_VISIBLE_EFFECT,
    }
}

pub fn resync_reason_subcode(reason: ResyncReason) -> u32 {
    match reason {
        ResyncReason::DifferentInstance => ARCA_SUBCODE_REVISION_RESYNC_DIFFERENT_INSTANCE,
        ResyncReason::UnsupportedVersion => ARCA_SUBCODE_REVISION_RESYNC_UNSUPPORTED_VERSION,
        ResyncReason::InvalidBatch => ARCA_SUBCODE_REVISION_RESYNC_INVALID_BATCH,
        ResyncReason::SequenceMismatch => ARCA_SUBCODE_REVISION_RESYNC_SEQUENCE_MISMATCH,
    }
}

pub fn component_kernel_error_to_detail(error: &ComponentKernelError) -> ArcaErrorDetail {
    match error {
        ComponentKernelError::ComponentDefinitionConflict => ArcaErrorDetail::with_subcode(
            ARCA_STATUS_COMPONENT_KERNEL_ERROR,
            ARCA_SUBCODE_KERNEL_COMPONENT_DEFINITION_CONFLICT,
            0,
            0,
        ),
        ComponentKernelError::UnsupportedComponentVersion => ArcaErrorDetail::with_subcode(
            ARCA_STATUS_COMPONENT_KERNEL_ERROR,
            ARCA_SUBCODE_KERNEL_UNSUPPORTED_COMPONENT_VERSION,
            0,
            0,
        ),
        ComponentKernelError::UnsupportedStateProfile => ArcaErrorDetail::with_subcode(
            ARCA_STATUS_COMPONENT_KERNEL_ERROR,
            ARCA_SUBCODE_KERNEL_UNSUPPORTED_STATE_PROFILE,
            0,
            0,
        ),
        ComponentKernelError::InvalidDefinition => ArcaErrorDetail::with_subcode(
            ARCA_STATUS_COMPONENT_KERNEL_ERROR,
            ARCA_SUBCODE_KERNEL_INVALID_DEFINITION,
            0,
            0,
        ),
        ComponentKernelError::InvalidEnvelope => ArcaErrorDetail::with_subcode(
            ARCA_STATUS_COMPONENT_KERNEL_ERROR,
            ARCA_SUBCODE_KERNEL_INVALID_ENVELOPE,
            0,
            0,
        ),
        ComponentKernelError::OwnershipConflict => ArcaErrorDetail::with_subcode(
            ARCA_STATUS_COMPONENT_KERNEL_ERROR,
            ARCA_SUBCODE_KERNEL_OWNERSHIP_CONFLICT,
            0,
            0,
        ),
        ComponentKernelError::InvalidComponentReference => ArcaErrorDetail::with_subcode(
            ARCA_STATUS_COMPONENT_KERNEL_ERROR,
            ARCA_SUBCODE_KERNEL_INVALID_COMPONENT_REFERENCE,
            0,
            0,
        ),
        ComponentKernelError::InvalidPlacement => ArcaErrorDetail::with_subcode(
            ARCA_STATUS_INVALID_COMPONENT_PLACEMENT,
            ARCA_SUBCODE_KERNEL_INVALID_PLACEMENT,
            0,
            0,
        ),
        ComponentKernelError::ComponentTombstoned => ArcaErrorDetail::with_subcode(
            ARCA_STATUS_COMPONENT_TOMBSTONED,
            ARCA_SUBCODE_KERNEL_COMPONENT_TOMBSTONED,
            0,
            0,
        ),
        ComponentKernelError::MigrationUnavailable => ArcaErrorDetail::with_subcode(
            ARCA_STATUS_COMPONENT_KERNEL_ERROR,
            ARCA_SUBCODE_KERNEL_MIGRATION_UNAVAILABLE,
            0,
            0,
        ),
        ComponentKernelError::RegistryMismatch => ArcaErrorDetail::with_subcode(
            ARCA_STATUS_COMPONENT_KERNEL_ERROR,
            ARCA_SUBCODE_KERNEL_REGISTRY_MISMATCH,
            0,
            0,
        ),
        ComponentKernelError::LimitExceeded {
            actual, maximum, ..
        } => ArcaErrorDetail::with_subcode(
            ARCA_STATUS_COMPONENT_KERNEL_ERROR,
            ARCA_SUBCODE_KERNEL_LIMIT_EXCEEDED,
            *actual as u64,
            *maximum as u64,
        ),
    }
}

fn supported_versions_bitmask(supported: &[u64]) -> u64 {
    let mut mask = 0u64;
    for &version in supported {
        if (1..=64).contains(&version) {
            mask |= 1u64 << (version - 1);
        }
    }
    mask
}

pub fn error_to_detail(error: &CollabError) -> ArcaErrorDetail {
    match error {
        CollabError::InvalidIdLength {
            expected, actual, ..
        } => ArcaErrorDetail::with_subcode(
            ARCA_STATUS_INVALID_ID,
            ARCA_SUBCODE_ID_INVALID_LENGTH,
            *actual as u64,
            *expected as u64,
        ),
        CollabError::InvalidHexLength { expected, actual } => ArcaErrorDetail::with_subcode(
            ARCA_STATUS_INVALID_ID,
            ARCA_SUBCODE_ID_INVALID_HEX_LENGTH,
            *actual as u64,
            *expected as u64,
        ),
        CollabError::InvalidHexCharacter { index } => ArcaErrorDetail::with_subcode(
            ARCA_STATUS_INVALID_ID,
            ARCA_SUBCODE_ID_INVALID_HEX_CHARACTER,
            *index as u64,
            0,
        ),
        CollabError::InvalidUtf8 => ArcaErrorDetail::status_only(ARCA_STATUS_INVALID_UTF8),
        CollabError::InvalidRange => ArcaErrorDetail::with_subcode(
            ARCA_STATUS_INVALID_RANGE,
            ARCA_SUBCODE_RANGE_INVALID_RANGE,
            0,
            0,
        ),
        CollabError::UnknownChange => ArcaErrorDetail::with_subcode(
            ARCA_STATUS_INVALID_RANGE,
            ARCA_SUBCODE_RANGE_UNKNOWN_CHANGE,
            0,
            0,
        ),
        CollabError::UnknownAtom => ArcaErrorDetail::with_subcode(
            ARCA_STATUS_INVALID_RANGE,
            ARCA_SUBCODE_RANGE_UNKNOWN_ATOM,
            0,
            0,
        ),
        CollabError::InvalidAnchor => ArcaErrorDetail::status_only(ARCA_STATUS_INVALID_ANCHOR),
        CollabError::PendingDependencies => {
            ArcaErrorDetail::status_only(ARCA_STATUS_PENDING_DEPENDENCIES)
        }
        CollabError::UnsupportedUndo(_) => ArcaErrorDetail::with_subcode(
            ARCA_STATUS_UNSUPPORTED_UNDO,
            ARCA_SUBCODE_UNDO_GENERIC,
            0,
            0,
        ),
        CollabError::UndoUnavailable { reason } => ArcaErrorDetail::with_subcode(
            ARCA_STATUS_UNSUPPORTED_UNDO,
            undo_reason_subcode(*reason),
            0,
            0,
        ),
        CollabError::StaleTransaction => ArcaErrorDetail::with_subcode(
            ARCA_STATUS_STALE_TRANSACTION,
            ARCA_SUBCODE_STALE_TRANSACTION,
            0,
            0,
        ),
        CollabError::PreconditionFailed { .. } => ArcaErrorDetail::with_subcode(
            ARCA_STATUS_STALE_TRANSACTION,
            ARCA_SUBCODE_STALE_PRECONDITION_FAILED,
            0,
            0,
        ),
        CollabError::DocumentSealed { .. } => ArcaErrorDetail::with_subcode(
            ARCA_STATUS_STALE_TRANSACTION,
            ARCA_SUBCODE_STALE_DOCUMENT_SEALED,
            0,
            0,
        ),
        CollabError::UndoMarkEvicted => ArcaErrorDetail::with_subcode(
            ARCA_STATUS_STALE_TRANSACTION,
            ARCA_SUBCODE_STALE_UNDO_MARK_EVICTED,
            0,
            0,
        ),
        CollabError::UndoMarkStale => ArcaErrorDetail::with_subcode(
            ARCA_STATUS_STALE_TRANSACTION,
            ARCA_SUBCODE_STALE_UNDO_MARK_STALE,
            0,
            0,
        ),
        CollabError::UnknownTransaction => {
            ArcaErrorDetail::status_only(ARCA_STATUS_UNKNOWN_TRANSACTION)
        }
        CollabError::EmptyOperations => ArcaErrorDetail::with_subcode(
            ARCA_STATUS_EMPTY_TRANSACTION,
            ARCA_SUBCODE_EMPTY_OPERATIONS,
            0,
            0,
        ),
        CollabError::EmptyInsertRun => ArcaErrorDetail::with_subcode(
            ARCA_STATUS_EMPTY_TRANSACTION,
            ARCA_SUBCODE_EMPTY_INSERT_RUN,
            0,
            0,
        ),
        CollabError::LimitExceeded {
            limit,
            actual,
            maximum,
        } => ArcaErrorDetail::with_subcode(
            ARCA_STATUS_LIMIT_EXCEEDED,
            limit_kind_subcode(*limit),
            *actual,
            *maximum,
        ),
        CollabError::AllocationFailed { requested, .. } => ArcaErrorDetail::with_subcode(
            ARCA_STATUS_ALLOCATION_FAILED,
            ARCA_SUBCODE_NONE,
            *requested,
            0,
        ),
        CollabError::UnsupportedArtifactVersion {
            artifact,
            requested,
            supported,
        } => ArcaErrorDetail::with_subcode(
            ARCA_STATUS_UNSUPPORTED_ARTIFACT_VERSION,
            artifact_kind_subcode(*artifact),
            *requested,
            supported_versions_bitmask(supported),
        ),
        CollabError::InvalidSnapshot { invariant } => ArcaErrorDetail::with_subcode(
            ARCA_STATUS_INVALID_SNAPSHOT,
            snapshot_invariant_subcode(*invariant),
            0,
            0,
        ),
        CollabError::Codec(_) => ArcaErrorDetail::status_only(ARCA_STATUS_CODEC_ERROR),
        CollabError::Structural(_) => ArcaErrorDetail::with_subcode(
            ARCA_STATUS_STRUCTURAL_ERROR,
            ARCA_SUBCODE_STRUCTURAL_GENERIC,
            0,
            0,
        ),
        CollabError::InvalidActorSequence => ArcaErrorDetail::with_subcode(
            ARCA_STATUS_STRUCTURAL_ERROR,
            ARCA_SUBCODE_STRUCTURAL_INVALID_ACTOR_SEQUENCE,
            0,
            0,
        ),
        CollabError::InvalidOperationIndex => ArcaErrorDetail::with_subcode(
            ARCA_STATUS_STRUCTURAL_ERROR,
            ARCA_SUBCODE_STRUCTURAL_INVALID_OPERATION_INDEX,
            0,
            0,
        ),
        CollabError::ActorFork { .. } => ArcaErrorDetail::with_subcode(
            ARCA_STATUS_STRUCTURAL_ERROR,
            ARCA_SUBCODE_STRUCTURAL_ACTOR_FORK,
            0,
            0,
        ),
        CollabError::StaleProjectionRevision { expected, actual } => ArcaErrorDetail::with_subcode(
            ARCA_STATUS_REVISION_MISMATCH,
            ARCA_SUBCODE_REVISION_STALE_PROJECTION_REVISION,
            *expected,
            *actual,
        ),
        CollabError::ProjectionInstanceMismatch => ArcaErrorDetail::with_subcode(
            ARCA_STATUS_REVISION_MISMATCH,
            ARCA_SUBCODE_REVISION_PROJECTION_INSTANCE_MISMATCH,
            0,
            0,
        ),
        CollabError::ResyncRequired { reason } => ArcaErrorDetail::with_subcode(
            ARCA_STATUS_REVISION_MISMATCH,
            resync_reason_subcode(*reason),
            0,
            0,
        ),
        CollabError::ActorSequenceExhausted => ArcaErrorDetail::with_subcode(
            ARCA_STATUS_ACTOR_EXHAUSTED,
            ARCA_SUBCODE_EXHAUSTED_ACTOR_SEQUENCE,
            0,
            0,
        ),
        CollabError::RevisionExhausted => ArcaErrorDetail::with_subcode(
            ARCA_STATUS_ACTOR_EXHAUSTED,
            ARCA_SUBCODE_EXHAUSTED_REVISION,
            0,
            0,
        ),
        CollabError::ComponentKernel(kernel_err) => component_kernel_error_to_detail(kernel_err),
        // Native C ABI v1 preserves its 28 status codes unchanged across 1.0..=1.3; map
        // `CollabError::PermissionDenied` to `ARCA_STATUS_RUNTIME_ERROR (4)` with
        // `ARCA_SUBCODE_NONE (0)` while exposing the sanitized diagnostic via
        // `arca_runtime_last_error_message`.
        CollabError::PermissionDenied { .. } => {
            ArcaErrorDetail::status_only(ARCA_STATUS_RUNTIME_ERROR)
        }
    }
}

/// Maps `error` to an [`ArcaErrorDetail`], enriching `primary_value` from
/// `runtime.last_error_primary_value()` (e.g., `1..=6` `PlacementConflictReason` on
/// `InvalidPlacement`, matching `collab-wasm` and ADR-0029 Item 10).
fn runtime_error_to_detail(runtime: &DocumentRuntime, error: &CollabError) -> ArcaErrorDetail {
    let mut detail = error_to_detail(error);
    let should_enrich = matches!(
        error,
        CollabError::ComponentKernel(_)
            | CollabError::InvalidRange
            | CollabError::InvalidAnchor
            | CollabError::UnknownAtom
            | CollabError::UnknownChange
    );
    if should_enrich && detail.primary_value == 0 {
        let primary = runtime.last_error_primary_value();
        if primary != 0 {
            detail.primary_value = u64::from(primary);
        }
    }
    detail
}

pub fn decode_boolean_u8(flag: u8) -> Result<bool, ArcaErrorDetail> {
    match flag {
        0 => Ok(false),
        1 => Ok(true),
        other => Err(ArcaErrorDetail::with_subcode(
            ARCA_STATUS_INVALID_ARGUMENT,
            ARCA_SUBCODE_NONE,
            u64::from(other),
            1,
        )),
    }
}

fn checked_byte_len(len: u64, limit_kind: LimitKind) -> Result<usize, ArcaErrorDetail> {
    usize::try_from(len).map_err(|_| {
        ArcaErrorDetail::with_subcode(
            ARCA_STATUS_LIMIT_EXCEEDED,
            limit_kind_subcode(limit_kind),
            len,
            usize::MAX as u64,
        )
    })
}

fn checked_scalar_index(index: u64) -> Result<usize, ArcaErrorDetail> {
    usize::try_from(index).map_err(|_| {
        ArcaErrorDetail::with_subcode(
            ARCA_STATUS_INVALID_RANGE,
            ARCA_SUBCODE_RANGE_INVALID_RANGE,
            index,
            usize::MAX as u64,
        )
    })
}

unsafe fn read_bytes<'a>(
    ptr: *const u8,
    len: u64,
    limit_kind: LimitKind,
) -> Result<&'a [u8], ArcaErrorDetail> {
    let checked_len = checked_byte_len(len, limit_kind)?;
    if checked_len == 0 {
        return Ok(&[]);
    }
    if ptr.is_null() {
        return Err(ArcaErrorDetail::status_only(ARCA_STATUS_NULL_POINTER));
    }
    // SAFETY: Caller guarantees `ptr` is valid for `checked_len` bytes when
    // `checked_len > 0` and non-null.
    Ok(unsafe { slice::from_raw_parts(ptr, checked_len) })
}

unsafe fn read_byte_slices<'a>(
    slices_ptr: *const ArcaByteSlice,
    slices_len: u64,
) -> Result<Vec<&'a [u8]>, ArcaErrorDetail> {
    let checked_count = checked_byte_len(slices_len, LimitKind::PendingChanges)?;
    if checked_count == 0 {
        return Ok(Vec::new());
    }
    if slices_ptr.is_null() {
        return Err(ArcaErrorDetail::status_only(ARCA_STATUS_NULL_POINTER));
    }
    // SAFETY: Caller guarantees `slices_ptr` is valid for `checked_count` elements when non-null.
    let raw_slices = unsafe { slice::from_raw_parts(slices_ptr, checked_count) };
    let mut out = Vec::with_capacity(checked_count);
    for entry in raw_slices {
        // SAFETY: Caller upholds slice validity for each element; `read_bytes` validates
        // `(null, 0)` -> `&[]`, `(null, > 0)` -> `ARCA_STATUS_NULL_POINTER`, and `usize` bounds.
        let bytes = unsafe { read_bytes(entry.ptr, entry.len, LimitKind::ChangeBytes)? };
        out.push(bytes);
    }
    Ok(out)
}

unsafe fn read_utf8<'a>(
    ptr: *const u8,
    len: u64,
    limit_kind: LimitKind,
) -> Result<&'a str, ArcaErrorDetail> {
    // SAFETY: Delegated to `read_bytes`.
    let bytes = unsafe { read_bytes(ptr, len, limit_kind)? };
    str::from_utf8(bytes).map_err(|_| ArcaErrorDetail::status_only(ARCA_STATUS_INVALID_UTF8))
}

unsafe fn read_optional_utf8(
    ptr: *const u8,
    len: u64,
    limit_kind: LimitKind,
) -> Result<Option<String>, ArcaErrorDetail> {
    if ptr.is_null() && len == 0 {
        return Ok(None);
    }
    // SAFETY: Delegated to `read_utf8`.
    let s = unsafe { read_utf8(ptr, len, limit_kind)? };
    Ok(Some(s.to_string()))
}

fn decode_mark_boundary_mode(mode: u32) -> Result<MarkBoundaryMode, ArcaErrorDetail> {
    match mode {
        ARCA_MARK_BOUNDARY_FIXED => Ok(MarkBoundaryMode::Fixed),
        ARCA_MARK_BOUNDARY_EXPANDING => Ok(MarkBoundaryMode::Expanding),
        ARCA_MARK_BOUNDARY_EXPLICIT => Ok(MarkBoundaryMode::Explicit),
        other => Err(ArcaErrorDetail::with_subcode(
            ARCA_STATUS_INVALID_ARGUMENT,
            ARCA_SUBCODE_NONE,
            u64::from(other),
            2,
        )),
    }
}

fn decode_anchor_association(assoc: u32) -> Result<AnchorAssociation, ArcaErrorDetail> {
    match assoc {
        ARCA_ANCHOR_ASSOC_BEFORE_CONCURRENT => Ok(AnchorAssociation::BeforeConcurrent),
        ARCA_ANCHOR_ASSOC_AFTER_CONCURRENT => Ok(AnchorAssociation::AfterConcurrent),
        other => Err(ArcaErrorDetail::with_subcode(
            ARCA_STATUS_INVALID_ARGUMENT,
            ARCA_SUBCODE_NONE,
            u64::from(other),
            1,
        )),
    }
}

fn decode_canonical_value_bytes(bytes: &[u8]) -> Result<CanonicalValue, ArcaErrorDetail> {
    let cbor = decode_canonical_with_limits(bytes, DecodeLimits::change(MIB))
        .map_err(|err| error_to_detail(&CollabError::from(err)))?;
    canonical_value_from_cbor(cbor).map_err(|err| error_to_detail(&err))
}

/// The bytes of one host command (`host-command`, wire-protocol.cddl): a null pointer is accepted
/// only with a zero length, and the length is checked against the change limits by the decoder.
unsafe fn read_host_command_bytes<'a>(
    command_ptr: *const u8,
    command_len: u64,
) -> Result<&'a [u8], ArcaErrorDetail> {
    // SAFETY: Delegated to `read_bytes`; the caller upholds slice validity.
    unsafe { read_bytes(command_ptr, command_len, LimitKind::CborInputBytes) }
}

unsafe fn read_arca_command(raw: &ArcaCommand) -> Result<Command, ArcaErrorDetail> {
    if raw.reserved_u32 != 0 {
        return Err(ArcaErrorDetail::with_subcode(
            ARCA_STATUS_INVALID_ARGUMENT,
            ARCA_SUBCODE_NONE,
            u64::from(raw.reserved_u32),
            0,
        ));
    }
    match raw.kind {
        ARCA_COMMAND_INSERT_TEXT => {
            let scalar_index = checked_scalar_index(raw.start_index)?;
            let text = unsafe { read_utf8(raw.str1_ptr, raw.str1_len, LimitKind::InsertRunBytes)? };
            Ok(Command::InsertText {
                text_id: TextId::from_bytes(raw.primary_id.bytes),
                scalar_index,
                text: text.to_string(),
            })
        }
        ARCA_COMMAND_DELETE_TEXT => {
            let start_scalar = checked_scalar_index(raw.start_index)?;
            let end_scalar = checked_scalar_index(raw.end_index)?;
            Ok(Command::DeleteText {
                text_id: TextId::from_bytes(raw.primary_id.bytes),
                start_scalar,
                end_scalar,
            })
        }
        ARCA_COMMAND_SET_MARK => {
            let start_scalar = checked_scalar_index(raw.start_index)?;
            let end_scalar = checked_scalar_index(raw.end_index)?;
            let key =
                unsafe { read_utf8(raw.str1_ptr, raw.str1_len, LimitKind::CborTextStringBytes)? };
            let value_bytes =
                unsafe { read_bytes(raw.bytes_ptr, raw.bytes_len, LimitKind::CborInputBytes)? };
            let value = decode_canonical_value_bytes(value_bytes)?;
            let boundary_mode = decode_mark_boundary_mode(raw.tag_u32)?;
            Ok(Command::SetMark {
                text_id: TextId::from_bytes(raw.primary_id.bytes),
                start_scalar,
                end_scalar,
                key: key.to_string(),
                value,
                boundary_mode,
            })
        }
        ARCA_COMMAND_CLEAR_MARK => {
            let start_scalar = checked_scalar_index(raw.start_index)?;
            let end_scalar = checked_scalar_index(raw.end_index)?;
            let key =
                unsafe { read_utf8(raw.str1_ptr, raw.str1_len, LimitKind::CborTextStringBytes)? };
            let boundary_mode = decode_mark_boundary_mode(raw.tag_u32)?;
            Ok(Command::ClearMark {
                text_id: TextId::from_bytes(raw.primary_id.bytes),
                start_scalar,
                end_scalar,
                key: key.to_string(),
                boundary_mode,
            })
        }
        ARCA_COMMAND_CREATE_TEXT_COMMENT => {
            let start_scalar = checked_scalar_index(raw.start_index)?;
            let end_scalar = checked_scalar_index(raw.end_index)?;
            let body =
                unsafe { read_utf8(raw.str1_ptr, raw.str1_len, LimitKind::CborTextStringBytes)? };
            let created_by =
                unsafe { read_utf8(raw.str2_ptr, raw.str2_len, LimitKind::CborTextStringBytes)? };
            let quoted_context = unsafe {
                read_optional_utf8(raw.str3_ptr, raw.str3_len, LimitKind::CborTextStringBytes)?
            };
            // The command carries no comment identifier: the runtime derives the thread identity
            // (ADR-0022 decision 2.1), and the host reads it from the created list of the commit
            // result. The text identifier is `primary_id`, as for kinds 1 to 4.
            Ok(Command::CreateTextComment {
                text_id: TextId::from_bytes(raw.primary_id.bytes),
                start_scalar,
                end_scalar,
                body: body.to_string(),
                created_by: MetadataValue::Text(created_by.to_string()),
                quoted_context,
            })
        }
        other => Err(ArcaErrorDetail::with_subcode(
            ARCA_STATUS_INVALID_ARGUMENT,
            ARCA_SUBCODE_NONE,
            u64::from(other),
            u64::from(ARCA_COMMAND_CREATE_TEXT_COMMENT),
        )),
    }
}

fn anchor_error_to_detail(error: CollabError) -> ArcaErrorDetail {
    match error {
        CollabError::LimitExceeded { .. }
        | CollabError::AllocationFailed { .. }
        | CollabError::UnsupportedArtifactVersion { .. } => error_to_detail(&error),
        _ => ArcaErrorDetail::status_only(ARCA_STATUS_INVALID_ANCHOR),
    }
}

fn encode_change_ids_cbor(ids: &[ChangeId]) -> Result<Vec<u8>, ArcaErrorDetail> {
    let array = collab_codec::CborValue::Array(
        ids.iter()
            .map(|id| collab_codec::CborValue::Bytes(id.as_bytes().to_vec()))
            .collect(),
    );
    collab_codec::encode(&array).map_err(|err| error_to_detail(&CollabError::from(err)))
}

fn encode_byte_slices_cbor<'a>(
    items: impl IntoIterator<Item = &'a [u8]>,
) -> Result<Vec<u8>, ArcaErrorDetail> {
    let array = collab_codec::CborValue::Array(
        items
            .into_iter()
            .map(|bytes| collab_codec::CborValue::Bytes(bytes.to_vec()))
            .collect(),
    );
    collab_codec::encode(&array).map_err(|err| error_to_detail(&CollabError::from(err)))
}

fn deferred_commit_result_to_abi(
    result: DeferredCommitResult,
) -> Result<ArcaDeferredCommitResult, ArcaErrorDetail> {
    let mut change_id = [0u8; ChangeId::LENGTH];
    change_id.copy_from_slice(result.change_id.as_bytes());
    let patch_bytes =
        Patch::encode_list_v1(&result.patches).map_err(|err| error_to_detail(&err))?;
    let created_bytes =
        encode_created_identities(&result.created).map_err(|err| error_to_detail(&err))?;
    Ok(ArcaDeferredCommitResult {
        change_id: ArcaHash32 { bytes: change_id },
        patch_format_version: ARCA_PATCH_FORMAT_VERSION_V1,
        reserved_u16: [0; 3],
        outbound_change: ArcaByteBuffer::from_vec(result.outbound_change),
        patch_list_cbor: ArcaByteBuffer::from_vec(patch_bytes),
        created_cbor: ArcaByteBuffer::from_vec(created_bytes),
    })
}

fn deferred_apply_result_to_abi(
    result: DeferredApplyResult,
) -> Result<ArcaDeferredApplyResult, ArcaErrorDetail> {
    let patch_bytes =
        Patch::encode_list_v1(&result.patches).map_err(|err| error_to_detail(&err))?;
    Ok(ArcaDeferredApplyResult {
        accepted_changes: result.accepted_changes as u64,
        pending_changes: result.pending_changes as u64,
        patch_format_version: ARCA_PATCH_FORMAT_VERSION_V1,
        reserved_u16: [0; 3],
        patch_list_cbor: ArcaByteBuffer::from_vec(patch_bytes),
    })
}

fn deferred_chunked_commit_result_to_abi(
    result: DeferredChunkedCommitResult,
) -> Result<ArcaChunkedCommitResult, ArcaErrorDetail> {
    let change_ids: Vec<ChangeId> = result.changes.iter().map(|rec| rec.id()).collect();
    let change_ids_bytes = encode_change_ids_cbor(&change_ids)?;
    let changes_bytes =
        encode_byte_slices_cbor(result.changes.iter().map(|rec| rec.canonical_bytes()))?;
    let created_bytes =
        encode_created_identities(&result.created).map_err(|err| error_to_detail(&err))?;
    let patch_bytes =
        Patch::encode_list_v1(&result.patches).map_err(|err| error_to_detail(&err))?;
    Ok(ArcaChunkedCommitResult {
        group_id: ArcaId16 {
            bytes: result.group_id,
        },
        change_ids_cbor: ArcaByteBuffer::from_vec(change_ids_bytes),
        changes_cbor: ArcaByteBuffer::from_vec(changes_bytes),
        created_cbor: ArcaByteBuffer::from_vec(created_bytes),
        patches_cbor: ArcaByteBuffer::from_vec(patch_bytes),
        patch_format_version: ARCA_PATCH_FORMAT_VERSION_V1,
        has_state_hash: 0,
        _reserved: [0; 5],
        state_hash: ArcaHash32::default(),
    })
}

fn deferred_undo_to_mark_result_to_abi(
    result: DeferredUndoToMarkResult,
) -> Result<ArcaUndoToMarkResult, ArcaErrorDetail> {
    let change_ids_bytes = encode_change_ids_cbor(&result.change_ids)?;
    let changes_bytes = encode_byte_slices_cbor(result.changes.iter().map(Vec::as_slice))?;
    let patch_bytes =
        Patch::encode_list_v1(&result.patches).map_err(|err| error_to_detail(&err))?;
    Ok(ArcaUndoToMarkResult {
        mark_id: result.mark_id,
        undo_depth: result.undo_depth as u64,
        redo_depth: result.redo_depth as u64,
        change_ids_cbor: ArcaByteBuffer::from_vec(change_ids_bytes),
        changes_cbor: ArcaByteBuffer::from_vec(changes_bytes),
        patches_cbor: ArcaByteBuffer::from_vec(patch_bytes),
        patch_format_version: ARCA_PATCH_FORMAT_VERSION_V1,
        can_undo: u8::from(result.can_undo),
        can_redo: u8::from(result.can_redo),
        has_state_hash: 0,
        _reserved: [0; 3],
        state_hash: ArcaHash32::default(),
    })
}

fn commit_result_to_abi(result: CommitResult) -> Result<ArcaCommitResult, ArcaErrorDetail> {
    let mut change_id = [0u8; ChangeId::LENGTH];
    change_id.copy_from_slice(result.change_id.as_bytes());
    let mut state_hash = [0u8; KernelStateHash::LENGTH];
    state_hash.copy_from_slice(result.state_hash.as_bytes());
    let patch_bytes =
        Patch::encode_list_v1(&result.patches).map_err(|err| error_to_detail(&err))?;
    let created_bytes =
        encode_created_identities(&result.created).map_err(|err| error_to_detail(&err))?;
    Ok(ArcaCommitResult {
        change_id: ArcaHash32 { bytes: change_id },
        state_hash: ArcaHash32 { bytes: state_hash },
        patch_format_version: ARCA_PATCH_FORMAT_VERSION_V1,
        reserved_u16: [0; 3],
        outbound_change: ArcaByteBuffer::from_vec(result.outbound_change),
        patch_list_cbor: ArcaByteBuffer::from_vec(patch_bytes),
        created_cbor: ArcaByteBuffer::from_vec(created_bytes),
    })
}

fn apply_result_to_abi(result: ApplyResult) -> Result<ArcaApplyResult, ArcaErrorDetail> {
    let mut state_hash = [0u8; KernelStateHash::LENGTH];
    state_hash.copy_from_slice(result.state_hash.as_bytes());
    let patch_bytes =
        Patch::encode_list_v1(&result.patches).map_err(|err| error_to_detail(&err))?;
    Ok(ArcaApplyResult {
        accepted_changes: result.accepted_changes as u64,
        pending_changes: result.pending_changes as u64,
        state_hash: ArcaHash32 { bytes: state_hash },
        patch_format_version: ARCA_PATCH_FORMAT_VERSION_V1,
        reserved_u16: [0; 3],
        patch_list_cbor: ArcaByteBuffer::from_vec(patch_bytes),
    })
}

fn snapshot_to_abi(snapshot: &Snapshot) -> Result<ArcaSnapshotArtifact, ArcaErrorDetail> {
    let snapshot_blob_bytes = snapshot
        .snapshot_blob_bytes()
        .map_err(|err| error_to_detail(&err))?;
    let snapshot_blob_hash = snapshot
        .snapshot_blob_hash()
        .map_err(|err| error_to_detail(&err))?;
    let canonical_state_bytes = snapshot
        .canonical_state_bytes()
        .map_err(|err| error_to_detail(&err))?;
    let kernel_state_hash = snapshot.state_hash().map_err(|err| error_to_detail(&err))?;

    let mut blob_hash = [0u8; SnapshotBlobHash::LENGTH];
    blob_hash.copy_from_slice(snapshot_blob_hash.as_bytes());
    let mut state_hash = [0u8; KernelStateHash::LENGTH];
    state_hash.copy_from_slice(kernel_state_hash.as_bytes());

    Ok(ArcaSnapshotArtifact {
        snapshot_format_version: snapshot.format_version(),
        canonical_state_epoch: snapshot.canonical_state_epoch(),
        reserved_u32: 0,
        snapshot_blob_bytes: ArcaByteBuffer::from_vec(snapshot_blob_bytes),
        snapshot_blob_hash: ArcaHash32 { bytes: blob_hash },
        canonical_state_bytes: ArcaByteBuffer::from_vec(canonical_state_bytes),
        kernel_state_hash: ArcaHash32 { bytes: state_hash },
    })
}

fn catch_unwind_thread<F>(op: F) -> ArcaStatusCode
where
    F: FnOnce() -> Result<(), ArcaErrorDetail>,
{
    match catch_unwind(AssertUnwindSafe(op)) {
        Ok(Ok(())) => {
            set_thread_error(ArcaErrorDetail::ok());
            ARCA_STATUS_OK
        }
        Ok(Err(detail)) => {
            set_thread_error(detail);
            detail.status
        }
        Err(_) => {
            let detail = ArcaErrorDetail::status_only(ARCA_STATUS_PANIC);
            set_thread_error(detail);
            ARCA_STATUS_PANIC
        }
    }
}

fn with_runtime_exclusive<F>(runtime: *const ArcaRuntime, op: F) -> ArcaStatusCode
where
    F: FnOnce(&mut DocumentRuntime) -> Result<(), ArcaErrorDetail>,
{
    if runtime.is_null() {
        let detail = ArcaErrorDetail::status_only(ARCA_STATUS_NULL_POINTER);
        set_thread_error(detail);
        return ARCA_STATUS_NULL_POINTER;
    }
    // SAFETY: `runtime` was checked non-null above. We only ever form a shared
    // `&ArcaRuntime` reference and synchronize mutable access to `DocumentRuntime`
    // through `runtime.try_write()`, preventing aliased `&mut` references across
    // concurrent host threads.
    let handle = unsafe { &*runtime };
    let mut guard = match handle.runtime.try_write() {
        Ok(guard) => guard,
        Err(TryLockError::WouldBlock) => {
            let detail = ArcaErrorDetail::status_only(ARCA_STATUS_HANDLE_BUSY);
            handle.clear_handle_error_message();
            set_thread_error(detail);
            return ARCA_STATUS_HANDLE_BUSY;
        }
        Err(TryLockError::Poisoned(poisoned)) => {
            handle.poisoned.store(true, Ordering::Release);
            let _guard = poisoned.into_inner();
            let detail = ArcaErrorDetail::status_only(ARCA_STATUS_HANDLE_POISONED);
            handle.record_handle_error(detail, None);
            set_thread_error(detail);
            return ARCA_STATUS_HANDLE_POISONED;
        }
    };

    if handle.poisoned.load(Ordering::Acquire) {
        let detail = ArcaErrorDetail::status_only(ARCA_STATUS_HANDLE_POISONED);
        handle.record_handle_error(detail, None);
        set_thread_error(detail);
        return ARCA_STATUS_HANDLE_POISONED;
    }

    // Clear any prior per-runtime refusal detail on entry to every exclusive call so a subsequent
    // failure (including pre-runtime argument or CBOR decode errors) never leaks a stale message
    // or primary_value from an earlier failure (ADR-0029 Item 10 / Wave 3 M2).
    guard.clear_last_error();

    match catch_unwind(AssertUnwindSafe(|| op(&mut guard))) {
        Ok(Ok(())) => {
            let ok = ArcaErrorDetail::ok();
            handle.record_handle_error(ok, None);
            set_thread_error(ok);
            ARCA_STATUS_OK
        }
        Ok(Err(detail)) => {
            let message = guard
                .last_error_message()
                .filter(|msg| !msg.is_empty())
                .map(str::to_owned);
            handle.record_handle_error(detail, message);
            set_thread_error(detail);
            detail.status
        }
        Err(_) => {
            handle.poisoned.store(true, Ordering::Release);
            let detail = ArcaErrorDetail::status_only(ARCA_STATUS_PANIC);
            handle.record_handle_error(detail, None);
            set_thread_error(detail);
            ARCA_STATUS_PANIC
        }
    }
}

fn with_runtime_shared<F>(runtime: *const ArcaRuntime, op: F) -> ArcaStatusCode
where
    F: FnOnce(&DocumentRuntime) -> Result<(), ArcaErrorDetail>,
{
    if runtime.is_null() {
        let detail = ArcaErrorDetail::status_only(ARCA_STATUS_NULL_POINTER);
        set_thread_error(detail);
        return ARCA_STATUS_NULL_POINTER;
    }
    // SAFETY: `runtime` was checked non-null above. Shared access to
    // `DocumentRuntime` is synchronized via `runtime.try_read()`, allowing
    // multiple concurrent readers while failing closed with `HANDLE_BUSY` when
    // an exclusive writer holds the lock.
    let handle = unsafe { &*runtime };
    let guard = match handle.runtime.try_read() {
        Ok(guard) => guard,
        Err(TryLockError::WouldBlock) => {
            let detail = ArcaErrorDetail::status_only(ARCA_STATUS_HANDLE_BUSY);
            handle.clear_handle_error_message();
            set_thread_error(detail);
            return ARCA_STATUS_HANDLE_BUSY;
        }
        Err(TryLockError::Poisoned(poisoned)) => {
            handle.poisoned.store(true, Ordering::Release);
            let _guard = poisoned.into_inner();
            let detail = ArcaErrorDetail::status_only(ARCA_STATUS_HANDLE_POISONED);
            handle.record_handle_error(detail, None);
            set_thread_error(detail);
            return ARCA_STATUS_HANDLE_POISONED;
        }
    };

    if handle.poisoned.load(Ordering::Acquire) {
        let detail = ArcaErrorDetail::status_only(ARCA_STATUS_HANDLE_POISONED);
        handle.record_handle_error(detail, None);
        set_thread_error(detail);
        return ARCA_STATUS_HANDLE_POISONED;
    }

    match catch_unwind(AssertUnwindSafe(|| op(&guard))) {
        Ok(Ok(())) => {
            set_thread_error(ArcaErrorDetail::ok());
            ARCA_STATUS_OK
        }
        Ok(Err(detail)) => {
            handle.record_handle_error(detail, None);
            set_thread_error(detail);
            detail.status
        }
        Err(_) => {
            handle.poisoned.store(true, Ordering::Release);
            let detail = ArcaErrorDetail::status_only(ARCA_STATUS_PANIC);
            handle.record_handle_error(detail, None);
            set_thread_error(detail);
            ARCA_STATUS_PANIC
        }
    }
}

#[cfg(test)]
fn with_test_shared_guard<F>(runtime: *const ArcaRuntime, op: F) -> ArcaStatusCode
where
    F: FnOnce(&DocumentRuntime) -> Result<(), ArcaErrorDetail>,
{
    with_runtime_shared(runtime, op)
}

fn restore_runtime_from_snapshot(
    snapshot_bytes: &[u8],
    actor_id: ArcaId16,
) -> Result<DocumentRuntime, ArcaErrorDetail> {
    let snapshot =
        Snapshot::decode_canonical(snapshot_bytes).map_err(|err| error_to_detail(&err))?;
    DocumentRuntime::from_snapshot(snapshot, ActorId::from_bytes(actor_id.bytes))
        .map_err(|err| error_to_detail(&err))
}

#[no_mangle]
pub extern "C" fn arca_abi_version() -> ArcaAbiVersion {
    ArcaAbiVersion {
        major: ARCA_ABI_VERSION_MAJOR,
        minor: ARCA_ABI_VERSION_MINOR,
    }
}

/// Checks whether the loaded library is compatible with `expected_major` and
/// `minimum_minor`.
///
/// # Safety
/// `out_actual` may be null; if non-null, it must be a valid writable pointer
/// to an [`ArcaAbiVersion`].
#[no_mangle]
pub unsafe extern "C" fn arca_abi_check_version(
    expected_major: u16,
    minimum_minor: u16,
    out_actual: *mut ArcaAbiVersion,
) -> ArcaStatusCode {
    catch_unwind_thread(|| {
        let actual = arca_abi_version();
        if !out_actual.is_null() {
            // SAFETY: Caller provided a non-null writable pointer.
            unsafe {
                *out_actual = actual;
            }
        }
        if expected_major == actual.major && actual.minor >= minimum_minor {
            Ok(())
        } else {
            let requested = (u64::from(expected_major) << 16) | u64::from(minimum_minor);
            let supported = (u64::from(actual.major) << 16) | u64::from(actual.minor);
            Err(ArcaErrorDetail::with_subcode(
                ARCA_STATUS_UNSUPPORTED_ARTIFACT_VERSION,
                ARCA_SUBCODE_ARTIFACT_NATIVE_ABI,
                requested,
                supported,
            ))
        }
    })
}

/// Queries the library's ABI version, default artifact versions, supported
/// version bitmasks, and capability flags.
///
/// # Safety
/// `out_capabilities` must be a valid writable pointer to an
/// [`ArcaAbiCapabilities`].
#[no_mangle]
pub unsafe extern "C" fn arca_abi_capabilities(
    out_capabilities: *mut ArcaAbiCapabilities,
) -> ArcaStatusCode {
    catch_unwind_thread(|| {
        if out_capabilities.is_null() {
            return Err(ArcaErrorDetail::status_only(ARCA_STATUS_NULL_POINTER));
        }
        let caps = ArcaAbiCapabilities {
            abi_version: arca_abi_version(),
            default_change_body_version: collab_types::CHANGE_FORMAT_VERSION,
            default_canonical_state_epoch: collab_snapshot::CANONICAL_STATE_EPOCH,
            default_snapshot_format_version: collab_snapshot::SNAPSHOT_FORMAT_VERSION,
            default_protocol_version: ARCA_SYNC_PROTOCOL_VERSION,
            patch_format_version: ARCA_PATCH_FORMAT_VERSION_V1,
            text_anchor_version: ARCA_TEXT_ANCHOR_VERSION_V1,
            supported_change_body_mask: version_mask(collab_types::CHANGE_FORMAT_VERSION),
            supported_state_epoch_mask: version_mask(collab_snapshot::CANONICAL_STATE_EPOCH),
            supported_snapshot_version_mask: version_mask(collab_snapshot::SNAPSHOT_FORMAT_VERSION),
            supported_protocol_version_mask: version_mask(ARCA_SYNC_PROTOCOL_VERSION),
            capability_flags: ARCA_CAP_ALL,
            reserved: 0,
        };
        // SAFETY: `out_capabilities` was checked non-null above.
        unsafe {
            *out_capabilities = caps;
        }
        Ok(())
    })
}

/// Reports the sizes of `ArcaCommand` and `ArcaCommitResult` as this library built them, so a host
/// can verify them against the structs of the header that it compiled (RM4.5 review fix F2).
///
/// # Safety
/// `out_layout` must be a valid writable pointer to an [`ArcaAbiLayout`].
#[no_mangle]
pub unsafe extern "C" fn arca_abi_layout(out_layout: *mut ArcaAbiLayout) -> ArcaStatusCode {
    catch_unwind_thread(|| {
        if out_layout.is_null() {
            return Err(ArcaErrorDetail::status_only(ARCA_STATUS_NULL_POINTER));
        }
        let layout = ArcaAbiLayout {
            command_size: size_of::<ArcaCommand>() as u32,
            commit_result_size: size_of::<ArcaCommitResult>() as u32,
        };
        // SAFETY: `out_layout` was checked non-null above.
        unsafe {
            *out_layout = layout;
        }
        Ok(())
    })
}

/// Returns a static, immutable, NUL-terminated ASCII human-readable message for
/// any `uint32_t` status code. Unrecognized codes return `"unknown status code"`.
#[no_mangle]
pub extern "C" fn arca_status_message(status: ArcaStatusCode) -> *const c_char {
    let bytes: &'static [u8] = match status {
        ARCA_STATUS_OK => b"ok\0",
        ARCA_STATUS_NULL_POINTER => b"null pointer\0",
        ARCA_STATUS_INVALID_ID => b"invalid id\0",
        ARCA_STATUS_INVALID_UTF8 => b"invalid utf-8\0",
        ARCA_STATUS_RUNTIME_ERROR => b"runtime error\0",
        ARCA_STATUS_INVALID_ARGUMENT => b"invalid argument\0",
        ARCA_STATUS_INVALID_RANGE => b"invalid range or unknown target\0",
        ARCA_STATUS_INVALID_ANCHOR => b"invalid anchor\0",
        ARCA_STATUS_PENDING_DEPENDENCIES => b"pending dependencies\0",
        ARCA_STATUS_UNSUPPORTED_UNDO => b"unsupported undo\0",
        ARCA_STATUS_STALE_TRANSACTION => b"stale transaction\0",
        ARCA_STATUS_UNKNOWN_TRANSACTION => b"unknown transaction\0",
        ARCA_STATUS_EMPTY_TRANSACTION => b"empty transaction\0",
        ARCA_STATUS_LIMIT_EXCEEDED => b"limit exceeded\0",
        ARCA_STATUS_ALLOCATION_FAILED => b"allocation failed\0",
        ARCA_STATUS_UNSUPPORTED_ARTIFACT_VERSION => b"unsupported artifact version\0",
        ARCA_STATUS_INVALID_SNAPSHOT => b"invalid snapshot\0",
        ARCA_STATUS_CODEC_ERROR => b"codec error\0",
        ARCA_STATUS_STRUCTURAL_ERROR => b"structural error\0",
        ARCA_STATUS_REVISION_MISMATCH => b"revision mismatch\0",
        ARCA_STATUS_ACTOR_EXHAUSTED => b"actor sequence or revision exhausted\0",
        ARCA_STATUS_COMPONENT_KERNEL_ERROR => b"component kernel error\0",
        ARCA_STATUS_INVALID_COMPONENT_PLACEMENT => b"invalid component placement\0",
        ARCA_STATUS_COMPONENT_TOMBSTONED => b"component tombstoned\0",
        ARCA_STATUS_AUTHORING_RECONCILIATION_REQUIRED => b"authoring reconciliation required\0",
        ARCA_STATUS_HANDLE_BUSY => b"runtime handle is busy\0",
        ARCA_STATUS_HANDLE_POISONED => b"runtime handle is poisoned\0",
        ARCA_STATUS_PANIC => b"panic across ffi boundary\0",
        _ => b"unknown status code\0",
    };
    bytes.as_ptr().cast::<c_char>()
}

/// Returns a static, immutable, NUL-terminated ASCII identifier for any
/// `uint32_t` status code. Unrecognized codes return `"UnknownStatus"`.
#[no_mangle]
pub extern "C" fn arca_status_code_name(status: ArcaStatusCode) -> *const c_char {
    let bytes: &'static [u8] = match status {
        ARCA_STATUS_OK => b"Ok\0",
        ARCA_STATUS_NULL_POINTER => b"NullPointer\0",
        ARCA_STATUS_INVALID_ID => b"InvalidId\0",
        ARCA_STATUS_INVALID_UTF8 => b"InvalidUtf8\0",
        ARCA_STATUS_RUNTIME_ERROR => b"RuntimeError\0",
        ARCA_STATUS_INVALID_ARGUMENT => b"InvalidArgument\0",
        ARCA_STATUS_INVALID_RANGE => b"InvalidRange\0",
        ARCA_STATUS_INVALID_ANCHOR => b"InvalidAnchor\0",
        ARCA_STATUS_PENDING_DEPENDENCIES => b"PendingDependencies\0",
        ARCA_STATUS_UNSUPPORTED_UNDO => b"UnsupportedUndo\0",
        ARCA_STATUS_STALE_TRANSACTION => b"StaleTransaction\0",
        ARCA_STATUS_UNKNOWN_TRANSACTION => b"UnknownTransaction\0",
        ARCA_STATUS_EMPTY_TRANSACTION => b"EmptyTransaction\0",
        ARCA_STATUS_LIMIT_EXCEEDED => b"LimitExceeded\0",
        ARCA_STATUS_ALLOCATION_FAILED => b"AllocationFailed\0",
        ARCA_STATUS_UNSUPPORTED_ARTIFACT_VERSION => b"UnsupportedArtifactVersion\0",
        ARCA_STATUS_INVALID_SNAPSHOT => b"InvalidSnapshot\0",
        ARCA_STATUS_CODEC_ERROR => b"CodecError\0",
        ARCA_STATUS_STRUCTURAL_ERROR => b"StructuralError\0",
        ARCA_STATUS_REVISION_MISMATCH => b"RevisionMismatch\0",
        ARCA_STATUS_ACTOR_EXHAUSTED => b"ActorExhausted\0",
        ARCA_STATUS_COMPONENT_KERNEL_ERROR => b"ComponentKernelError\0",
        ARCA_STATUS_INVALID_COMPONENT_PLACEMENT => b"InvalidComponentPlacement\0",
        ARCA_STATUS_COMPONENT_TOMBSTONED => b"ComponentTombstoned\0",
        ARCA_STATUS_AUTHORING_RECONCILIATION_REQUIRED => b"AuthoringReconciliationRequired\0",
        ARCA_STATUS_HANDLE_BUSY => b"HandleBusy\0",
        ARCA_STATUS_HANDLE_POISONED => b"HandlePoisoned\0",
        ARCA_STATUS_PANIC => b"Panic\0",
        _ => b"UnknownStatus\0",
    };
    bytes.as_ptr().cast::<c_char>()
}

/// Copies the calling thread's most recent [`ArcaErrorDetail`] into
/// `*out_detail`.
///
/// # Safety
/// `out_detail` must be a valid writable pointer to an [`ArcaErrorDetail`].
#[no_mangle]
pub unsafe extern "C" fn arca_last_thread_error(
    out_detail: *mut ArcaErrorDetail,
) -> ArcaStatusCode {
    if out_detail.is_null() {
        let detail = ArcaErrorDetail::status_only(ARCA_STATUS_NULL_POINTER);
        set_thread_error(detail);
        return ARCA_STATUS_NULL_POINTER;
    }
    let detail = get_thread_error();
    // SAFETY: `out_detail` was checked non-null above.
    unsafe {
        *out_detail = detail;
    }
    ARCA_STATUS_OK
}

/// Copies the handle's most recent lock-holding [`ArcaErrorDetail`] into
/// `*out_detail`. Valid on poisoned handles. If another thread currently holds
/// the handle's executor lock, returns `ARCA_STATUS_HANDLE_BUSY` and records it
/// in thread-local error storage without mutating the handle's `last_error`.
///
/// # Safety
/// `runtime` must be a valid pointer to an [`ArcaRuntime`], and `out_detail`
/// must be a valid writable pointer to an [`ArcaErrorDetail`].
#[no_mangle]
pub unsafe extern "C" fn arca_runtime_last_error(
    runtime: *const ArcaRuntime,
    out_detail: *mut ArcaErrorDetail,
) -> ArcaStatusCode {
    if out_detail.is_null() {
        let detail = ArcaErrorDetail::status_only(ARCA_STATUS_NULL_POINTER);
        set_thread_error(detail);
        return ARCA_STATUS_NULL_POINTER;
    }
    // SAFETY: `out_detail` was checked non-null above; zero-initialize on entry.
    unsafe {
        *out_detail = ArcaErrorDetail::ok();
    }
    if runtime.is_null() {
        let detail = ArcaErrorDetail::status_only(ARCA_STATUS_NULL_POINTER);
        set_thread_error(detail);
        return ARCA_STATUS_NULL_POINTER;
    }
    // SAFETY: `runtime` was checked non-null above.
    let handle = unsafe { &*runtime };
    let _guard = match handle.runtime.try_read() {
        Ok(guard) => guard,
        Err(TryLockError::WouldBlock) => {
            let detail = ArcaErrorDetail::status_only(ARCA_STATUS_HANDLE_BUSY);
            set_thread_error(detail);
            return ARCA_STATUS_HANDLE_BUSY;
        }
        Err(TryLockError::Poisoned(poisoned)) => poisoned.into_inner(),
    };
    let last_err = handle
        .last_error
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .detail;
    // SAFETY: `out_detail` was checked non-null above.
    unsafe {
        *out_detail = last_err;
    }
    set_thread_error(ArcaErrorDetail::ok());
    ARCA_STATUS_OK
}

/// Queries whether `runtime` has been permanently poisoned by a caught panic.
/// Reads the atomic poison flag directly without acquiring the executor lock.
///
/// # Safety
/// `runtime` must be a valid pointer to an [`ArcaRuntime`], and `out_poisoned`
/// must be a valid writable pointer to a `u8`.
#[no_mangle]
pub unsafe extern "C" fn arca_runtime_is_poisoned(
    runtime: *const ArcaRuntime,
    out_poisoned: *mut u8,
) -> ArcaStatusCode {
    if out_poisoned.is_null() {
        let detail = ArcaErrorDetail::status_only(ARCA_STATUS_NULL_POINTER);
        set_thread_error(detail);
        return ARCA_STATUS_NULL_POINTER;
    }
    // SAFETY: `out_poisoned` was checked non-null above; zero-initialize on entry.
    unsafe {
        *out_poisoned = 0;
    }
    if runtime.is_null() {
        let detail = ArcaErrorDetail::status_only(ARCA_STATUS_NULL_POINTER);
        set_thread_error(detail);
        return ARCA_STATUS_NULL_POINTER;
    }
    // SAFETY: `runtime` was checked non-null above, and `poisoned` is an
    // `AtomicBool` safe to read without acquiring `inner`.
    let poisoned = unsafe { (*runtime).poisoned.load(Ordering::Acquire) };
    unsafe {
        *out_poisoned = u8::from(poisoned);
    }
    set_thread_error(ArcaErrorDetail::ok());
    ARCA_STATUS_OK
}

/// Creates a new [`ArcaRuntime`] over the official component registry.
///
/// # Safety
/// `out_runtime` must be a valid writable pointer to `*mut ArcaRuntime`.
#[no_mangle]
pub unsafe extern "C" fn arca_runtime_new(
    document_id: ArcaId16,
    scope_id: ArcaId16,
    actor_id: ArcaId16,
    out_runtime: *mut *mut ArcaRuntime,
) -> ArcaStatusCode {
    catch_unwind_thread(|| {
        if out_runtime.is_null() {
            return Err(ArcaErrorDetail::status_only(ARCA_STATUS_NULL_POINTER));
        }
        // SAFETY: `out_runtime` was checked non-null above; zero-initialize on entry.
        unsafe {
            *out_runtime = ptr::null_mut();
        }
        let runtime = DocumentRuntime::new(
            DocumentId::from_bytes(document_id.bytes),
            ScopeId::from_bytes(scope_id.bytes),
            ActorId::from_bytes(actor_id.bytes),
        );
        let handle = Box::new(ArcaRuntime::new(runtime));
        // SAFETY: `out_runtime` was checked non-null above.
        unsafe {
            *out_runtime = Box::into_raw(handle);
        }
        Ok(())
    })
}

/// Restores an [`ArcaRuntime`] from canonical snapshot bytes.
///
/// # Safety
/// `snapshot_ptr` must be valid for `snapshot_len` bytes when
/// `snapshot_len > 0`. `out_runtime` must be a valid writable pointer to
/// `*mut ArcaRuntime`.
#[no_mangle]
pub unsafe extern "C" fn arca_runtime_from_snapshot(
    snapshot_ptr: *const u8,
    snapshot_len: u64,
    actor_id: ArcaId16,
    out_runtime: *mut *mut ArcaRuntime,
) -> ArcaStatusCode {
    catch_unwind_thread(|| {
        if out_runtime.is_null() {
            return Err(ArcaErrorDetail::status_only(ARCA_STATUS_NULL_POINTER));
        }
        // SAFETY: `out_runtime` was checked non-null above; zero-initialize on entry.
        unsafe {
            *out_runtime = ptr::null_mut();
        }
        // SAFETY: Caller upholds slice validity for `snapshot_ptr` and `snapshot_len`.
        let snapshot_bytes =
            unsafe { read_bytes(snapshot_ptr, snapshot_len, LimitKind::SnapshotBytes)? };
        let runtime = restore_runtime_from_snapshot(snapshot_bytes, actor_id)?;
        let handle = Box::new(ArcaRuntime::new(runtime));
        // SAFETY: `out_runtime` was checked non-null above.
        unsafe {
            *out_runtime = Box::into_raw(handle);
        }
        Ok(())
    })
}

/// Destroys an [`ArcaRuntime`] handle and zeroes `*inout_runtime = NULL`.
///
/// If `*inout_runtime == NULL`, returns `ARCA_STATUS_OK`. If a call on
/// `*inout_runtime` is observed in flight on another thread, returns
/// `ARCA_STATUS_HANDLE_BUSY` and leaves `*inout_runtime` intact; this is a
/// best-effort report, not an exclusion guarantee.
///
/// # Safety
/// `inout_runtime` must be a valid writable pointer to a nullable
/// `*mut ArcaRuntime` allocated by this library, and the caller must
/// guarantee quiescence: no other thread is executing, or will start, any
/// call on that handle (ADR-0019 section 4).
#[no_mangle]
pub unsafe extern "C" fn arca_runtime_destroy(
    inout_runtime: *mut *mut ArcaRuntime,
) -> ArcaStatusCode {
    catch_unwind_thread(|| {
        if inout_runtime.is_null() {
            return Err(ArcaErrorDetail::status_only(ARCA_STATUS_NULL_POINTER));
        }
        // SAFETY: `inout_runtime` was checked non-null above.
        let runtime_ptr = unsafe { *inout_runtime };
        if runtime_ptr.is_null() {
            return Ok(());
        }
        // Best-effort detection of a call in flight on another thread
        // (ADR-0019 section 4). It cannot exclude concurrent use: the guard
        // is released before the free, and a thread that already holds the
        // pointer could dereference it afterwards. Callers guarantee
        // quiescence, which is what makes the free below sound.
        // SAFETY: `runtime_ptr` is non-null and was allocated by this library.
        let is_busy = unsafe {
            let handle_ref = &*runtime_ptr;
            matches!(
                handle_ref.runtime.try_write(),
                Err(TryLockError::WouldBlock)
            )
        };
        if is_busy {
            return Err(ArcaErrorDetail::status_only(ARCA_STATUS_HANDLE_BUSY));
        }
        // SAFETY: the caller guarantees quiescence (ADR-0019 section 4), so
        // no other thread holds or will create a reference to `*runtime_ptr`.
        unsafe {
            *inout_runtime = ptr::null_mut();
            drop(Box::from_raw(runtime_ptr));
        }
        Ok(())
    })
}

/// Single-threaded convenience wrapper for [`arca_runtime_destroy`].
///
/// # Safety
/// `runtime` must be null or a pointer returned by `arca_runtime_new*` or
/// `arca_runtime_from_snapshot*` with no concurrent borrows.
#[no_mangle]
pub unsafe extern "C" fn arca_runtime_free(runtime: *mut ArcaRuntime) {
    let mut slot = runtime;
    // SAFETY: `slot` is a valid local pointer to `runtime`.
    let _ = unsafe { arca_runtime_destroy(&mut slot) };
}

fn transact_single_command(
    runtime: *mut ArcaRuntime,
    out_result: *mut ArcaCommitResult,
    build_command: impl FnOnce() -> Result<Command, ArcaErrorDetail>,
) -> ArcaStatusCode {
    if out_result.is_null() {
        let detail = ArcaErrorDetail::status_only(ARCA_STATUS_NULL_POINTER);
        set_thread_error(detail);
        return ARCA_STATUS_NULL_POINTER;
    }
    // SAFETY: `out_result` was checked non-null above; zero-initialize on entry
    // before any fallible check so error paths always leave safe zeroed buffers.
    unsafe {
        *out_result = ArcaCommitResult::default();
    }
    with_runtime_exclusive(runtime, |runtime| {
        let cmd = build_command()?;
        let result = runtime
            .transact(TransactionMetadata::default(), &[cmd])
            .map_err(|err| runtime_error_to_detail(runtime, &err))?;
        let abi_result = commit_result_to_abi(result)?;
        // SAFETY: `out_result` was checked non-null above.
        unsafe {
            *out_result = abi_result;
        }
        Ok(())
    })
}

/// Inserts UTF-8 text at `index` (Unicode scalar offset) into `text_id`.
///
/// # Safety
/// `runtime` and `out_result` must be valid pointers, and `utf8_ptr` must be
/// valid for `utf8_len` bytes when `utf8_len > 0`.
#[no_mangle]
pub unsafe extern "C" fn arca_runtime_insert_text(
    runtime: *mut ArcaRuntime,
    text_id: ArcaId16,
    index: u64,
    utf8_ptr: *const u8,
    utf8_len: u64,
    out_result: *mut ArcaCommitResult,
) -> ArcaStatusCode {
    transact_single_command(runtime, out_result, || {
        let scalar_index = checked_scalar_index(index)?;
        // SAFETY: Caller upholds slice validity for `utf8_ptr` and `utf8_len`.
        let text = unsafe { read_utf8(utf8_ptr, utf8_len, LimitKind::InsertRunBytes)? };
        Ok(Command::InsertText {
            text_id: TextId::from_bytes(text_id.bytes),
            scalar_index,
            text: text.to_string(),
        })
    })
}

/// Deletes the Unicode scalar range `[start_scalar, end_scalar)` in `text_id`.
///
/// # Safety
/// `runtime` and `out_result` must be valid pointers.
#[no_mangle]
pub unsafe extern "C" fn arca_runtime_delete_text(
    runtime: *mut ArcaRuntime,
    text_id: ArcaId16,
    start_scalar: u64,
    end_scalar: u64,
    out_result: *mut ArcaCommitResult,
) -> ArcaStatusCode {
    transact_single_command(runtime, out_result, || {
        let start = checked_scalar_index(start_scalar)?;
        let end = checked_scalar_index(end_scalar)?;
        Ok(Command::DeleteText {
            text_id: TextId::from_bytes(text_id.bytes),
            start_scalar: start,
            end_scalar: end,
        })
    })
}

/// Sets a mark with canonical CBOR `value_cbor` on `[start_scalar, end_scalar)`
/// in `text_id`.
///
/// # Safety
/// `runtime` and `out_result` must be valid pointers, and `key_utf8_ptr` /
/// `value_cbor_ptr` must be valid for their respective lengths when `> 0`.
#[no_mangle]
pub unsafe extern "C" fn arca_runtime_set_mark(
    runtime: *mut ArcaRuntime,
    text_id: ArcaId16,
    start_scalar: u64,
    end_scalar: u64,
    key_utf8_ptr: *const u8,
    key_utf8_len: u64,
    value_cbor_ptr: *const u8,
    value_cbor_len: u64,
    boundary_mode: u32,
    out_result: *mut ArcaCommitResult,
) -> ArcaStatusCode {
    transact_single_command(runtime, out_result, || {
        let start = checked_scalar_index(start_scalar)?;
        let end = checked_scalar_index(end_scalar)?;
        // SAFETY: Caller upholds slice validity for `key_utf8_ptr` and `value_cbor_ptr`.
        let key = unsafe { read_utf8(key_utf8_ptr, key_utf8_len, LimitKind::CborTextStringBytes)? };
        let value_bytes =
            unsafe { read_bytes(value_cbor_ptr, value_cbor_len, LimitKind::CborInputBytes)? };
        let value = decode_canonical_value_bytes(value_bytes)?;
        let mode = decode_mark_boundary_mode(boundary_mode)?;
        Ok(Command::SetMark {
            text_id: TextId::from_bytes(text_id.bytes),
            start_scalar: start,
            end_scalar: end,
            key: key.to_string(),
            value,
            boundary_mode: mode,
        })
    })
}

/// Clears a mark `key` on `[start_scalar, end_scalar)` in `text_id`.
///
/// # Safety
/// `runtime` and `out_result` must be valid pointers, and `key_utf8_ptr` must
/// be valid for `key_utf8_len` bytes when `key_utf8_len > 0`.
#[no_mangle]
pub unsafe extern "C" fn arca_runtime_clear_mark(
    runtime: *mut ArcaRuntime,
    text_id: ArcaId16,
    start_scalar: u64,
    end_scalar: u64,
    key_utf8_ptr: *const u8,
    key_utf8_len: u64,
    boundary_mode: u32,
    out_result: *mut ArcaCommitResult,
) -> ArcaStatusCode {
    transact_single_command(runtime, out_result, || {
        let start = checked_scalar_index(start_scalar)?;
        let end = checked_scalar_index(end_scalar)?;
        // SAFETY: Caller upholds slice validity for `key_utf8_ptr`.
        let key = unsafe { read_utf8(key_utf8_ptr, key_utf8_len, LimitKind::CborTextStringBytes)? };
        let mode = decode_mark_boundary_mode(boundary_mode)?;
        Ok(Command::ClearMark {
            text_id: TextId::from_bytes(text_id.bytes),
            start_scalar: start,
            end_scalar: end,
            key: key.to_string(),
            boundary_mode: mode,
        })
    })
}

/// Creates a text comment anchored to `[start_scalar, end_scalar)` in `text_id`. The thread
/// identity is derived from the creating operation and reported in `created_cbor`.
/// When `quoted_context_utf8_ptr == NULL && quoted_context_utf8_len == 0`,
/// `quoted_context` is `None`.
///
/// # Safety
/// `runtime` and `out_result` must be valid pointers, and all UTF-8 pointers
/// must be valid for their byte lengths when `> 0`.
#[no_mangle]
pub unsafe extern "C" fn arca_runtime_create_text_comment(
    runtime: *mut ArcaRuntime,
    text_id: ArcaId16,
    start_scalar: u64,
    end_scalar: u64,
    body_utf8_ptr: *const u8,
    body_utf8_len: u64,
    created_by_utf8_ptr: *const u8,
    created_by_utf8_len: u64,
    quoted_context_utf8_ptr: *const u8,
    quoted_context_utf8_len: u64,
    out_result: *mut ArcaCommitResult,
) -> ArcaStatusCode {
    // The host passes no comment identifier: the runtime derives the thread identity (ADR-0022
    // decision 2.1), and the host reads it from `created_cbor` of the commit result.
    transact_single_command(runtime, out_result, || {
        let start = checked_scalar_index(start_scalar)?;
        let end = checked_scalar_index(end_scalar)?;
        // SAFETY: Caller upholds slice validity for UTF-8 pointers.
        let body =
            unsafe { read_utf8(body_utf8_ptr, body_utf8_len, LimitKind::CborTextStringBytes)? };
        let created_by = unsafe {
            read_utf8(
                created_by_utf8_ptr,
                created_by_utf8_len,
                LimitKind::CborTextStringBytes,
            )?
        };
        let quoted_context = unsafe {
            read_optional_utf8(
                quoted_context_utf8_ptr,
                quoted_context_utf8_len,
                LimitKind::CborTextStringBytes,
            )?
        };
        Ok(Command::CreateTextComment {
            text_id: TextId::from_bytes(text_id.bytes),
            start_scalar: start,
            end_scalar: end,
            body: body.to_string(),
            created_by: MetadataValue::Text(created_by.to_string()),
            quoted_context,
        })
    })
}

/// Opens a new runtime-scoped transaction handle.
///
/// # Safety
/// `runtime` and `out_tx_handle` must be valid non-null pointers.
#[no_mangle]
pub unsafe extern "C" fn arca_runtime_begin_transaction(
    runtime: *mut ArcaRuntime,
    undoable: u8,
    out_tx_handle: *mut u64,
) -> ArcaStatusCode {
    if out_tx_handle.is_null() {
        let detail = ArcaErrorDetail::status_only(ARCA_STATUS_NULL_POINTER);
        set_thread_error(detail);
        return ARCA_STATUS_NULL_POINTER;
    }
    // SAFETY: `out_tx_handle` was checked non-null above; zero-initialize on entry.
    unsafe {
        *out_tx_handle = 0;
    }
    with_runtime_exclusive(runtime, |runtime| {
        let undoable_bool = decode_boolean_u8(undoable)?;
        let metadata = TransactionMetadata {
            undoable: undoable_bool,
            ..TransactionMetadata::default()
        };
        let handle = runtime
            .begin_transaction(metadata)
            .map_err(|err| runtime_error_to_detail(runtime, &err))?;
        // SAFETY: `out_tx_handle` was checked non-null above.
        unsafe {
            *out_tx_handle = handle.value();
        }
        Ok(())
    })
}

/// Executes a single [`ArcaCommand`] within `tx_handle` and writes provisional
/// `patch-format-v1` CBOR bytes into `*out_patch_list_cbor`.
///
/// # Safety
/// `runtime`, `command`, and `out_patch_list_cbor` must be valid non-null
/// pointers, and any slices referenced by `*command` must be valid.
#[no_mangle]
pub unsafe extern "C" fn arca_runtime_execute_command(
    runtime: *mut ArcaRuntime,
    tx_handle: u64,
    command: *const ArcaCommand,
    out_patch_list_cbor: *mut ArcaByteBuffer,
) -> ArcaStatusCode {
    if out_patch_list_cbor.is_null() {
        let detail = ArcaErrorDetail::status_only(ARCA_STATUS_NULL_POINTER);
        set_thread_error(detail);
        return ARCA_STATUS_NULL_POINTER;
    }
    // SAFETY: `out_patch_list_cbor` was checked non-null above; zero-initialize on entry.
    unsafe {
        *out_patch_list_cbor = ArcaByteBuffer::empty();
    }
    with_runtime_exclusive(runtime, |runtime| {
        if command.is_null() {
            return Err(ArcaErrorDetail::status_only(ARCA_STATUS_NULL_POINTER));
        }
        // SAFETY: `command` was checked non-null above.
        let cmd = unsafe { read_arca_command(&*command)? };
        let cmd_result = runtime
            .execute(TransactionHandle(tx_handle), cmd)
            .map_err(|err| runtime_error_to_detail(runtime, &err))?;
        let patch_bytes =
            Patch::encode_list_v1(&cmd_result.patches).map_err(|err| error_to_detail(&err))?;
        // SAFETY: `out_patch_list_cbor` was checked non-null above.
        unsafe {
            *out_patch_list_cbor = ArcaByteBuffer::from_vec(patch_bytes);
        }
        Ok(())
    })
}

/// Executes one host command (`host-step-command`, wire-protocol.cddl) within `tx_handle` and
/// writes the provisional patch list and the identities that the command created into
/// `*out_patch_list_cbor` and `*out_created_cbor` (RM4.5 R4). A transaction batch is not a step
/// and is refused with `ARCA_STATUS_STRUCTURAL_ERROR`. A host names an identity that the same
/// transaction created from the created list of the step that created it (ADR-0022 rule I4).
///
/// # Safety
/// `runtime`, `out_patch_list_cbor`, and `out_created_cbor` must be valid non-null pointers, and
/// `command_ptr` must be valid for `command_len` bytes when `command_len > 0`.
#[no_mangle]
pub unsafe extern "C" fn arca_runtime_execute_host_command(
    runtime: *mut ArcaRuntime,
    tx_handle: u64,
    command_ptr: *const u8,
    command_len: u64,
    out_patch_list_cbor: *mut ArcaByteBuffer,
    out_created_cbor: *mut ArcaByteBuffer,
) -> ArcaStatusCode {
    if out_patch_list_cbor.is_null() || out_created_cbor.is_null() {
        let detail = ArcaErrorDetail::status_only(ARCA_STATUS_NULL_POINTER);
        set_thread_error(detail);
        return ARCA_STATUS_NULL_POINTER;
    }
    // SAFETY: both outputs were checked non-null above; zero-initialize on entry.
    unsafe {
        *out_patch_list_cbor = ArcaByteBuffer::empty();
        *out_created_cbor = ArcaByteBuffer::empty();
    }
    with_runtime_exclusive(runtime, |runtime| {
        // SAFETY: Caller upholds slice validity for `command_ptr` and `command_len`.
        let bytes = unsafe { read_host_command_bytes(command_ptr, command_len)? };
        let command = decode_bulk_host_step(bytes).map_err(|err| error_to_detail(&err))?;
        let result = runtime
            .execute(TransactionHandle(tx_handle), command)
            .map_err(|err| runtime_error_to_detail(runtime, &err))?;
        let patch_bytes =
            Patch::encode_list_v1(&result.patches).map_err(|err| error_to_detail(&err))?;
        let created_bytes =
            encode_created_identities(&result.created).map_err(|err| error_to_detail(&err))?;
        // SAFETY: both outputs were checked non-null above.
        unsafe {
            *out_patch_list_cbor = ArcaByteBuffer::from_vec(patch_bytes);
            *out_created_cbor = ArcaByteBuffer::from_vec(created_bytes);
        }
        Ok(())
    })
}

/// Commits `tx_handle` and writes the resulting [`ArcaCommitResult`] into
/// `*out_result`.
///
/// # Safety
/// `runtime` and `out_result` must be valid non-null pointers.
#[no_mangle]
pub unsafe extern "C" fn arca_runtime_commit_transaction(
    runtime: *mut ArcaRuntime,
    tx_handle: u64,
    out_result: *mut ArcaCommitResult,
) -> ArcaStatusCode {
    if out_result.is_null() {
        let detail = ArcaErrorDetail::status_only(ARCA_STATUS_NULL_POINTER);
        set_thread_error(detail);
        return ARCA_STATUS_NULL_POINTER;
    }
    // SAFETY: `out_result` was checked non-null above; zero-initialize on entry.
    unsafe {
        *out_result = ArcaCommitResult::default();
    }
    with_runtime_exclusive(runtime, |runtime| {
        let result = runtime
            .commit(TransactionHandle(tx_handle))
            .map_err(|err| runtime_error_to_detail(runtime, &err))?;
        let abi_result = commit_result_to_abi(result)?;
        // SAFETY: `out_result` was checked non-null above.
        unsafe {
            *out_result = abi_result;
        }
        Ok(())
    })
}

/// Aborts `tx_handle`, rolling back any provisional mutations made inside that
/// transaction.
///
/// # Safety
/// `runtime` must be a valid pointer to an [`ArcaRuntime`].
#[no_mangle]
pub unsafe extern "C" fn arca_runtime_abort_transaction(
    runtime: *mut ArcaRuntime,
    tx_handle: u64,
) -> ArcaStatusCode {
    with_runtime_exclusive(runtime, |runtime| {
        runtime
            .abort(TransactionHandle(tx_handle))
            .map_err(|err| runtime_error_to_detail(runtime, &err))
    })
}

/// Executes `commands_len` [`ArcaCommand`] entries atomically in a single
/// transaction. If any command fails validation or execution, no state mutation,
/// outbound change, or patch list is emitted.
///
/// # Safety
/// `runtime` and `out_result` must be valid non-null pointers, and
/// `commands_ptr` must be valid for `commands_len` [`ArcaCommand`] elements when
/// `commands_len > 0`.
#[no_mangle]
pub unsafe extern "C" fn arca_runtime_transact(
    runtime: *mut ArcaRuntime,
    undoable: u8,
    commands_ptr: *const ArcaCommand,
    commands_len: u64,
    out_result: *mut ArcaCommitResult,
) -> ArcaStatusCode {
    if out_result.is_null() {
        let detail = ArcaErrorDetail::status_only(ARCA_STATUS_NULL_POINTER);
        set_thread_error(detail);
        return ARCA_STATUS_NULL_POINTER;
    }
    // SAFETY: `out_result` was checked non-null above; zero-initialize on entry.
    unsafe {
        *out_result = ArcaCommitResult::default();
    }
    with_runtime_exclusive(runtime, |runtime| {
        let undoable_bool = decode_boolean_u8(undoable)?;
        let count = checked_byte_len(commands_len, LimitKind::OperationsPerChange)?;
        if count > 0 && commands_ptr.is_null() {
            return Err(ArcaErrorDetail::status_only(ARCA_STATUS_NULL_POINTER));
        }
        let mut commands = Vec::with_capacity(count);
        if count > 0 {
            // SAFETY: `commands_ptr` was checked non-null for `count > 0`.
            let raw_slice = unsafe { slice::from_raw_parts(commands_ptr, count) };
            for raw_cmd in raw_slice {
                let cmd = unsafe { read_arca_command(raw_cmd)? };
                commands.push(cmd);
            }
        }
        let metadata = TransactionMetadata {
            undoable: undoable_bool,
            ..TransactionMetadata::default()
        };
        let result = runtime
            .transact(metadata, &commands)
            .map_err(|err| runtime_error_to_detail(runtime, &err))?;
        let abi_result = commit_result_to_abi(result)?;
        // SAFETY: `out_result` was checked non-null above.
        unsafe {
            *out_result = abi_result;
        }
        Ok(())
    })
}

/// Executes one host command (`host-command`, wire-protocol.cddl) as one atomic transaction and
/// writes the commit result, including the created identities, into `*out_result` (RM4.5 R4). The
/// bytes are a step command, committed as a one-command change, or a transaction batch (tag 14),
/// committed as one change; if any command fails, no state mutation, outbound change, or patch
/// list is emitted.
///
/// # Safety
/// `runtime` and `out_result` must be valid non-null pointers, and `command_ptr` must be valid for
/// `command_len` bytes when `command_len > 0`.
#[no_mangle]
pub unsafe extern "C" fn arca_runtime_transact_host_command(
    runtime: *mut ArcaRuntime,
    undoable: u8,
    command_ptr: *const u8,
    command_len: u64,
    out_result: *mut ArcaCommitResult,
) -> ArcaStatusCode {
    if out_result.is_null() {
        let detail = ArcaErrorDetail::status_only(ARCA_STATUS_NULL_POINTER);
        set_thread_error(detail);
        return ARCA_STATUS_NULL_POINTER;
    }
    // SAFETY: `out_result` was checked non-null above; zero-initialize on entry.
    unsafe {
        *out_result = ArcaCommitResult::default();
    }
    with_runtime_exclusive(runtime, |runtime| {
        let undoable_bool = decode_boolean_u8(undoable)?;
        // SAFETY: Caller upholds slice validity for `command_ptr` and `command_len`.
        let bytes = unsafe { read_host_command_bytes(command_ptr, command_len)? };
        let (preconditions, commands) = decode_host_command(bytes)
            .map_err(|err| error_to_detail(&err))?
            .into_parts();
        let metadata = TransactionMetadata {
            undoable: undoable_bool,
            ..TransactionMetadata::default()
        };
        let result = runtime
            .transact_with_preconditions(metadata, &preconditions, &commands)
            .map_err(|err| runtime_error_to_detail(runtime, &err))?;
        let abi_result = commit_result_to_abi(result)?;
        // SAFETY: `out_result` was checked non-null above.
        unsafe {
            *out_result = abi_result;
        }
        Ok(())
    })
}

/// Selective insertion-only undo of `target_change_id`.
///
/// # Safety
/// `runtime` and `out_result` must be valid non-null pointers.
#[no_mangle]
pub unsafe extern "C" fn arca_runtime_undo_change(
    runtime: *mut ArcaRuntime,
    target_change_id: ArcaHash32,
    out_result: *mut ArcaCommitResult,
) -> ArcaStatusCode {
    if out_result.is_null() {
        let detail = ArcaErrorDetail::status_only(ARCA_STATUS_NULL_POINTER);
        set_thread_error(detail);
        return ARCA_STATUS_NULL_POINTER;
    }
    // SAFETY: `out_result` was checked non-null above; zero-initialize on entry.
    unsafe {
        *out_result = ArcaCommitResult::default();
    }
    with_runtime_exclusive(runtime, |runtime| {
        let result = runtime
            .undo_change(
                ChangeId::from_bytes(target_change_id.bytes),
                TransactionMetadata::default(),
            )
            .map_err(|err| runtime_error_to_detail(runtime, &err))?;
        let abi_result = commit_result_to_abi(result)?;
        // SAFETY: `out_result` was checked non-null above.
        unsafe {
            *out_result = abi_result;
        }
        Ok(())
    })
}

/// Writes `1` to `*out_flag` when `query(runtime)` holds and `0` otherwise, under the shared read
/// lock of the handle (native-abi 1.2 session undo/redo, RM7a).
fn read_session_flag(
    runtime: *const ArcaRuntime,
    out_flag: *mut u8,
    query: impl FnOnce(&DocumentRuntime) -> bool,
) -> ArcaStatusCode {
    if out_flag.is_null() {
        let detail = ArcaErrorDetail::status_only(ARCA_STATUS_NULL_POINTER);
        set_thread_error(detail);
        return ARCA_STATUS_NULL_POINTER;
    }
    // SAFETY: `out_flag` was checked non-null above; zero-initialize on entry.
    unsafe {
        *out_flag = 0;
    }
    with_runtime_shared(runtime, |runtime| {
        let flag = u8::from(query(runtime));
        // SAFETY: `out_flag` was checked non-null above.
        unsafe {
            *out_flag = flag;
        }
        Ok(())
    })
}

/// Replays the newest entry of the session undo or redo stack (native-abi 1.2, RM7a). Both output
/// pointers are validated and zero-initialized before the handle lock is taken, so an invalid
/// call never pops an entry. When the stack is empty, `*out_performed` is `0` and `*out_result`
/// stays zeroed; otherwise `*out_performed` is `1` and `*out_result` holds the commit result of
/// the replay, exactly as `arca_runtime_transact` reports a commit.
fn replay_session_entry(
    runtime: *mut ArcaRuntime,
    out_performed: *mut u8,
    out_result: *mut ArcaCommitResult,
    replay: impl FnOnce(&mut DocumentRuntime) -> collab_types::Result<Option<CommitResult>>,
) -> ArcaStatusCode {
    if out_performed.is_null() || out_result.is_null() {
        let detail = ArcaErrorDetail::status_only(ARCA_STATUS_NULL_POINTER);
        set_thread_error(detail);
        return ARCA_STATUS_NULL_POINTER;
    }
    // SAFETY: both output pointers were checked non-null above; zero-initialize on entry.
    unsafe {
        *out_performed = 0;
        *out_result = ArcaCommitResult::default();
    }
    with_runtime_exclusive(runtime, |runtime| {
        let Some(result) = replay(runtime).map_err(|err| runtime_error_to_detail(runtime, &err))?
        else {
            return Ok(());
        };
        let abi_result = commit_result_to_abi(result)?;
        // SAFETY: both output pointers were checked non-null above.
        unsafe {
            *out_result = abi_result;
            *out_performed = 1;
        }
        Ok(())
    })
}

/// Writes whether the session undo stack holds an entry (`0` or `1`) into `*out_can_undo`.
///
/// # Safety
/// `runtime` and `out_can_undo` must be valid non-null pointers.
#[no_mangle]
pub unsafe extern "C" fn arca_runtime_can_undo(
    runtime: *const ArcaRuntime,
    out_can_undo: *mut u8,
) -> ArcaStatusCode {
    read_session_flag(runtime, out_can_undo, DocumentRuntime::can_undo)
}

/// Writes whether the session redo stack holds an entry (`0` or `1`) into `*out_can_redo`.
///
/// # Safety
/// `runtime` and `out_can_redo` must be valid non-null pointers.
#[no_mangle]
pub unsafe extern "C" fn arca_runtime_can_redo(
    runtime: *const ArcaRuntime,
    out_can_redo: *mut u8,
) -> ArcaStatusCode {
    read_session_flag(runtime, out_can_redo, DocumentRuntime::can_redo)
}

/// Ends the current session undo entry: the next local undoable transaction starts a new one.
///
/// # Safety
/// `runtime` must be a valid non-null pointer.
#[no_mangle]
pub unsafe extern "C" fn arca_runtime_close_undo_group(
    runtime: *mut ArcaRuntime,
) -> ArcaStatusCode {
    with_runtime_exclusive(runtime, |runtime| {
        runtime.close_undo_group();
        Ok(())
    })
}

/// Undoes the newest session undo entry as one local change (see [`replay_session_entry`]).
///
/// # Safety
/// `runtime`, `out_performed`, and `out_result` must be valid non-null pointers.
#[no_mangle]
pub unsafe extern "C" fn arca_runtime_undo(
    runtime: *mut ArcaRuntime,
    out_performed: *mut u8,
    out_result: *mut ArcaCommitResult,
) -> ArcaStatusCode {
    replay_session_entry(runtime, out_performed, out_result, DocumentRuntime::undo)
}

/// Redoes the newest session redo entry as one local change (see [`replay_session_entry`]).
///
/// # Safety
/// `runtime`, `out_performed`, and `out_result` must be valid non-null pointers.
#[no_mangle]
pub unsafe extern "C" fn arca_runtime_redo(
    runtime: *mut ArcaRuntime,
    out_performed: *mut u8,
    out_result: *mut ArcaCommitResult,
) -> ArcaStatusCode {
    replay_session_entry(runtime, out_performed, out_result, DocumentRuntime::redo)
}

/// Creates a canonical `text-anchor-v1` CBOR blob at `scalar_index` in `text_id`.
///
/// # Safety
/// `runtime` and `out_anchor_cbor` must be valid non-null pointers.
#[no_mangle]
pub unsafe extern "C" fn arca_runtime_anchor_at(
    runtime: *const ArcaRuntime,
    text_id: ArcaId16,
    scalar_index: u64,
    association: u32,
    out_anchor_cbor: *mut ArcaByteBuffer,
) -> ArcaStatusCode {
    if out_anchor_cbor.is_null() {
        let detail = ArcaErrorDetail::status_only(ARCA_STATUS_NULL_POINTER);
        set_thread_error(detail);
        return ARCA_STATUS_NULL_POINTER;
    }
    // SAFETY: `out_anchor_cbor` was checked non-null above; zero-initialize on entry.
    unsafe {
        *out_anchor_cbor = ArcaByteBuffer::empty();
    }
    with_runtime_shared(runtime, |runtime| {
        let idx = checked_scalar_index(scalar_index)?;
        let assoc = decode_anchor_association(association)?;
        let anchor = runtime
            .anchor_at(TextId::from_bytes(text_id.bytes), idx, assoc)
            .map_err(|err| error_to_detail(&err))?;
        let bytes = encode_text_anchor_v1(&anchor).map_err(|err| error_to_detail(&err))?;
        // SAFETY: `out_anchor_cbor` was checked non-null above.
        unsafe {
            *out_anchor_cbor = ArcaByteBuffer::from_vec(bytes);
        }
        Ok(())
    })
}

/// Resolves an opaque `text-anchor-v1` CBOR blob to a Unicode scalar offset.
///
/// # Safety
/// `runtime` and `out_scalar_index` must be valid non-null pointers, and
/// `anchor_cbor_ptr` must be valid for `anchor_cbor_len` bytes when `> 0`.
#[no_mangle]
pub unsafe extern "C" fn arca_runtime_resolve_anchor(
    runtime: *const ArcaRuntime,
    anchor_cbor_ptr: *const u8,
    anchor_cbor_len: u64,
    out_scalar_index: *mut u64,
) -> ArcaStatusCode {
    if out_scalar_index.is_null() {
        let detail = ArcaErrorDetail::status_only(ARCA_STATUS_NULL_POINTER);
        set_thread_error(detail);
        return ARCA_STATUS_NULL_POINTER;
    }
    // SAFETY: `out_scalar_index` was checked non-null above; zero-initialize on entry.
    unsafe {
        *out_scalar_index = 0;
    }
    with_runtime_shared(runtime, |runtime| {
        // SAFETY: Caller upholds slice validity for `anchor_cbor_ptr`.
        let anchor_bytes =
            unsafe { read_bytes(anchor_cbor_ptr, anchor_cbor_len, LimitKind::CborInputBytes)? };
        let anchor = decode_text_anchor(u64::from(ARCA_TEXT_ANCHOR_VERSION_V1), anchor_bytes)
            .map_err(anchor_error_to_detail)?;
        let resolved = runtime
            .resolve_anchor(&anchor)
            .map_err(|err| error_to_detail(&err))?;
        // SAFETY: `out_scalar_index` was checked non-null above.
        unsafe {
            *out_scalar_index = resolved as u64;
        }
        Ok(())
    })
}

/// Resolves `comment_id` to its current `[start_scalar, end_scalar)` span.
///
/// # Safety
/// `runtime`, `out_start_scalar`, and `out_end_scalar` must be valid non-null
/// pointers.
#[no_mangle]
pub unsafe extern "C" fn arca_runtime_resolve_comment_range(
    runtime: *const ArcaRuntime,
    comment_id: ArcaId16,
    out_start_scalar: *mut u64,
    out_end_scalar: *mut u64,
) -> ArcaStatusCode {
    if out_start_scalar.is_null() || out_end_scalar.is_null() {
        if !out_start_scalar.is_null() {
            unsafe {
                *out_start_scalar = 0;
            }
        }
        if !out_end_scalar.is_null() {
            unsafe {
                *out_end_scalar = 0;
            }
        }
        let detail = ArcaErrorDetail::status_only(ARCA_STATUS_NULL_POINTER);
        set_thread_error(detail);
        return ARCA_STATUS_NULL_POINTER;
    }
    // SAFETY: Both output pointers were checked non-null above; zero-initialize on entry.
    unsafe {
        *out_start_scalar = 0;
        *out_end_scalar = 0;
    }
    with_runtime_shared(runtime, |runtime| {
        let (start, end) = runtime
            .resolve_comment_range(CommentId::from_bytes(comment_id.bytes))
            .map_err(|err| error_to_detail(&err))?;
        // SAFETY: Both output pointers were checked non-null above.
        unsafe {
            *out_start_scalar = start as u64;
            *out_end_scalar = end as u64;
        }
        Ok(())
    })
}

/// Returns the ordered list of text block `ComponentId` values as packed 16-byte
/// IDs (`16 * count` bytes) inside `*out_component_ids`.
///
/// # Safety
/// `runtime` and `out_component_ids` must be valid non-null pointers.
#[no_mangle]
pub unsafe extern "C" fn arca_runtime_text_block_order(
    runtime: *const ArcaRuntime,
    out_component_ids: *mut ArcaByteBuffer,
) -> ArcaStatusCode {
    if out_component_ids.is_null() {
        let detail = ArcaErrorDetail::status_only(ARCA_STATUS_NULL_POINTER);
        set_thread_error(detail);
        return ARCA_STATUS_NULL_POINTER;
    }
    // SAFETY: `out_component_ids` was checked non-null above; zero-initialize on entry.
    unsafe {
        *out_component_ids = ArcaByteBuffer::empty();
    }
    with_runtime_shared(runtime, |runtime| {
        let order = runtime
            .text_block_order()
            .map_err(|error| error_to_detail(&error))?;
        let mut bytes = Vec::with_capacity(order.len() * ComponentId::LENGTH);
        for id in order {
            bytes.extend_from_slice(id.as_bytes());
        }
        // SAFETY: `out_component_ids` was checked non-null above.
        unsafe {
            *out_component_ids = ArcaByteBuffer::from_vec(bytes);
        }
        Ok(())
    })
}

/// Encodes the [`TableProjection`] for `view_id` as deterministic CBOR v1 bytes
/// into `*out_projection_cbor`.
///
/// # Safety
/// `runtime` and `out_projection_cbor` must be valid non-null pointers.
#[no_mangle]
pub unsafe extern "C" fn arca_runtime_table_projection(
    runtime: *const ArcaRuntime,
    view_id: ArcaId16,
    out_projection_cbor: *mut ArcaByteBuffer,
) -> ArcaStatusCode {
    if out_projection_cbor.is_null() {
        let detail = ArcaErrorDetail::status_only(ARCA_STATUS_NULL_POINTER);
        set_thread_error(detail);
        return ARCA_STATUS_NULL_POINTER;
    }
    // SAFETY: `out_projection_cbor` was checked non-null above; zero-initialize on entry.
    unsafe {
        *out_projection_cbor = ArcaByteBuffer::empty();
    }
    with_runtime_shared(runtime, |runtime| {
        let proj = runtime
            .table_projection(ComponentId::from_bytes(view_id.bytes))
            .map_err(|err| error_to_detail(&err))?;
        let bytes = proj.encode_v1().map_err(|err| error_to_detail(&err))?;
        // SAFETY: `out_projection_cbor` was checked non-null above.
        unsafe {
            *out_projection_cbor = ArcaByteBuffer::from_vec(bytes);
        }
        Ok(())
    })
}

/// Encodes the [`ChartProjection`] for `view_id` as deterministic CBOR v1 bytes
/// into `*out_projection_cbor`.
///
/// # Safety
/// `runtime` and `out_projection_cbor` must be valid non-null pointers.
#[no_mangle]
pub unsafe extern "C" fn arca_runtime_chart_projection(
    runtime: *const ArcaRuntime,
    view_id: ArcaId16,
    out_projection_cbor: *mut ArcaByteBuffer,
) -> ArcaStatusCode {
    if out_projection_cbor.is_null() {
        let detail = ArcaErrorDetail::status_only(ARCA_STATUS_NULL_POINTER);
        set_thread_error(detail);
        return ARCA_STATUS_NULL_POINTER;
    }
    // SAFETY: `out_projection_cbor` was checked non-null above; zero-initialize on entry.
    unsafe {
        *out_projection_cbor = ArcaByteBuffer::empty();
    }
    with_runtime_shared(runtime, |runtime| {
        let proj = runtime
            .chart_projection(ComponentId::from_bytes(view_id.bytes))
            .map_err(|err| error_to_detail(&err))?;
        let bytes = proj.encode_v1().map_err(|err| error_to_detail(&err))?;
        // SAFETY: `out_projection_cbor` was checked non-null above.
        unsafe {
            *out_projection_cbor = ArcaByteBuffer::from_vec(bytes);
        }
        Ok(())
    })
}

/// Applies canonical `ChangeBody` wire bytes to `runtime`.
///
/// # Safety
/// `runtime` and `out_result` must be valid pointers, and `change_ptr` must be
/// valid for `change_len` bytes when `change_len > 0`.
#[no_mangle]
pub unsafe extern "C" fn arca_runtime_apply_change(
    runtime: *mut ArcaRuntime,
    change_ptr: *const u8,
    change_len: u64,
    out_result: *mut ArcaApplyResult,
) -> ArcaStatusCode {
    if out_result.is_null() {
        let detail = ArcaErrorDetail::status_only(ARCA_STATUS_NULL_POINTER);
        set_thread_error(detail);
        return ARCA_STATUS_NULL_POINTER;
    }
    // SAFETY: `out_result` was checked non-null above; zero-initialize on entry.
    unsafe {
        *out_result = ArcaApplyResult::default();
    }
    with_runtime_exclusive(runtime, |runtime| {
        // SAFETY: Caller upholds slice validity for `change_ptr` and `change_len`.
        let change_bytes = unsafe { read_bytes(change_ptr, change_len, LimitKind::ChangeBytes)? };
        let result = runtime
            .apply_change(change_bytes)
            .map_err(|err| runtime_error_to_detail(runtime, &err))?;
        let abi_result = apply_result_to_abi(result)?;
        // SAFETY: `out_result` was checked non-null above.
        unsafe {
            *out_result = abi_result;
        }
        Ok(())
    })
}

/// Reads the 16-byte `DocumentId` of `runtime` under a shared read guard.
///
/// # Safety
/// `runtime` and `out_document_id` must be valid non-null pointers.
#[no_mangle]
pub unsafe extern "C" fn arca_runtime_document_id(
    runtime: *const ArcaRuntime,
    out_document_id: *mut ArcaId16,
) -> ArcaStatusCode {
    if out_document_id.is_null() {
        let detail = ArcaErrorDetail::status_only(ARCA_STATUS_NULL_POINTER);
        set_thread_error(detail);
        return ARCA_STATUS_NULL_POINTER;
    }
    // SAFETY: `out_document_id` was checked non-null above; zero-initialize on entry.
    unsafe {
        *out_document_id = ArcaId16::default();
    }
    with_runtime_shared(runtime, |runtime| {
        let bytes = *runtime.document_id().as_bytes();
        // SAFETY: `out_document_id` was checked non-null above.
        unsafe {
            *out_document_id = ArcaId16 { bytes };
        }
        Ok(())
    })
}

/// Reads the 16-byte `ScopeId` of `runtime` under a shared read guard.
///
/// # Safety
/// `runtime` and `out_scope_id` must be valid non-null pointers.
#[no_mangle]
pub unsafe extern "C" fn arca_runtime_scope_id(
    runtime: *const ArcaRuntime,
    out_scope_id: *mut ArcaId16,
) -> ArcaStatusCode {
    if out_scope_id.is_null() {
        let detail = ArcaErrorDetail::status_only(ARCA_STATUS_NULL_POINTER);
        set_thread_error(detail);
        return ARCA_STATUS_NULL_POINTER;
    }
    // SAFETY: `out_scope_id` was checked non-null above; zero-initialize on entry.
    unsafe {
        *out_scope_id = ArcaId16::default();
    }
    with_runtime_shared(runtime, |runtime| {
        let bytes = *runtime.scope_id().as_bytes();
        // SAFETY: `out_scope_id` was checked non-null above.
        unsafe {
            *out_scope_id = ArcaId16 { bytes };
        }
        Ok(())
    })
}

/// Reads the 16-byte `ActorId` of `runtime` under a shared read guard.
///
/// # Safety
/// `runtime` and `out_actor_id` must be valid non-null pointers.
#[no_mangle]
pub unsafe extern "C" fn arca_runtime_actor_id(
    runtime: *const ArcaRuntime,
    out_actor_id: *mut ArcaId16,
) -> ArcaStatusCode {
    if out_actor_id.is_null() {
        let detail = ArcaErrorDetail::status_only(ARCA_STATUS_NULL_POINTER);
        set_thread_error(detail);
        return ARCA_STATUS_NULL_POINTER;
    }
    // SAFETY: `out_actor_id` was checked non-null above; zero-initialize on entry.
    unsafe {
        *out_actor_id = ArcaId16::default();
    }
    with_runtime_shared(runtime, |runtime| {
        let bytes = *runtime.actor_id().as_bytes();
        // SAFETY: `out_actor_id` was checked non-null above.
        unsafe {
            *out_actor_id = ArcaId16 { bytes };
        }
        Ok(())
    })
}

/// Applies a slice of canonical `ChangeBody` wire payloads atomically to `runtime`.
///
/// When `changes_len == 0`, `changes_ptr` may be null. Every element's `(ptr, len)`
/// is validated before mutating runtime state, and `DocumentRuntime::apply_changes`
/// rolls back the batch atomically on any decode, structural, or budget error.
///
/// # Safety
/// `runtime` and `out_result` must be valid non-null pointers; when `changes_len > 0`,
/// `changes_ptr` must point to `changes_len` valid [`ArcaByteSlice`] entries whose
/// byte ranges remain valid for the call duration.
#[no_mangle]
pub unsafe extern "C" fn arca_runtime_apply_changes(
    runtime: *mut ArcaRuntime,
    changes_ptr: *const ArcaByteSlice,
    changes_len: u64,
    out_result: *mut ArcaApplyResult,
) -> ArcaStatusCode {
    if out_result.is_null() {
        let detail = ArcaErrorDetail::status_only(ARCA_STATUS_NULL_POINTER);
        set_thread_error(detail);
        return ARCA_STATUS_NULL_POINTER;
    }
    // SAFETY: `out_result` was checked non-null above; zero-initialize on entry.
    unsafe {
        *out_result = ArcaApplyResult::default();
    }
    with_runtime_exclusive(runtime, |runtime| {
        // SAFETY: Caller upholds slice validity for `changes_ptr` and each `ArcaByteSlice`.
        let slices = unsafe { read_byte_slices(changes_ptr, changes_len)? };
        let result = runtime
            .apply_changes(slices)
            .map_err(|err| runtime_error_to_detail(runtime, &err))?;
        let abi_result = apply_result_to_abi(result)?;
        // SAFETY: `out_result` was checked non-null above.
        unsafe {
            *out_result = abi_result;
        }
        Ok(())
    })
}

/// Applies a slice of canonical `ChangeBody` wire payloads atomically to `runtime`
/// and emits both [`ArcaApplyResult`] and a canonical `projection-patch-batch` v1
/// CBOR buffer (`ADR-0015`).
///
/// # Safety
/// `runtime`, `out_result`, and `out_patch_batch_cbor` must be valid non-null pointers;
/// when `changes_len > 0`, `changes_ptr` must point to `changes_len` valid [`ArcaByteSlice`]
/// entries whose byte ranges remain valid for the call duration.
#[no_mangle]
pub unsafe extern "C" fn arca_runtime_apply_changes_projected(
    runtime: *mut ArcaRuntime,
    changes_ptr: *const ArcaByteSlice,
    changes_len: u64,
    out_result: *mut ArcaApplyResult,
    out_patch_batch_cbor: *mut ArcaByteBuffer,
) -> ArcaStatusCode {
    // SAFETY: Zero-initialize every non-null output struct on entry before any fallible check.
    unsafe {
        if !out_result.is_null() {
            *out_result = ArcaApplyResult::default();
        }
        if !out_patch_batch_cbor.is_null() {
            *out_patch_batch_cbor = ArcaByteBuffer::empty();
        }
    }
    if out_result.is_null() || out_patch_batch_cbor.is_null() {
        let detail = ArcaErrorDetail::status_only(ARCA_STATUS_NULL_POINTER);
        set_thread_error(detail);
        return ARCA_STATUS_NULL_POINTER;
    }
    with_runtime_exclusive(runtime, |runtime| {
        // SAFETY: Caller upholds slice validity for `changes_ptr` and each `ArcaByteSlice`.
        let slices = unsafe { read_byte_slices(changes_ptr, changes_len)? };
        let projected = runtime
            .apply_changes_projected(slices)
            .map_err(|err| runtime_error_to_detail(runtime, &err))?;
        let state_hash = runtime.state_hash().map_err(|err| error_to_detail(&err))?;
        let batch_bytes = projected
            .batch
            .encode_cbor_v1()
            .map_err(|err| error_to_detail(&err))?;
        let patch_bytes =
            Patch::encode_list_v1(&projected.batch.patches).map_err(|err| error_to_detail(&err))?;
        let mut hash_bytes = [0u8; KernelStateHash::LENGTH];
        hash_bytes.copy_from_slice(state_hash.as_bytes());
        let abi_result = ArcaApplyResult {
            accepted_changes: projected.accepted_changes as u64,
            pending_changes: projected.pending_changes as u64,
            state_hash: ArcaHash32 { bytes: hash_bytes },
            patch_format_version: ARCA_PATCH_FORMAT_VERSION_V1,
            reserved_u16: [0; 3],
            patch_list_cbor: ArcaByteBuffer::from_vec(patch_bytes),
        };
        // SAFETY: `out_result` and `out_patch_batch_cbor` were checked non-null above.
        unsafe {
            *out_result = abi_result;
            *out_patch_batch_cbor = ArcaByteBuffer::from_vec(batch_bytes);
        }
        Ok(())
    })
}

/// Reads the current instance-scoped R0 [`ArcaProjectionCursor`] of `runtime`
/// under a shared read guard.
///
/// # Safety
/// `runtime` and `out_cursor` must be valid non-null pointers.
#[no_mangle]
pub unsafe extern "C" fn arca_runtime_projection_cursor(
    runtime: *const ArcaRuntime,
    out_cursor: *mut ArcaProjectionCursor,
) -> ArcaStatusCode {
    if out_cursor.is_null() {
        let detail = ArcaErrorDetail::status_only(ARCA_STATUS_NULL_POINTER);
        set_thread_error(detail);
        return ARCA_STATUS_NULL_POINTER;
    }
    // SAFETY: `out_cursor` was checked non-null above; zero-initialize on entry.
    unsafe {
        *out_cursor = ArcaProjectionCursor::default();
    }
    with_runtime_shared(runtime, |runtime| {
        let cursor = runtime.projection_cursor();
        // SAFETY: `out_cursor` was checked non-null above.
        unsafe {
            *out_cursor = ArcaProjectionCursor::from_core(&cursor);
        }
        Ok(())
    })
}

/// Atomically exports both the current [`ArcaProjectionCursor`] and [`ArcaSnapshotArtifact`]
/// under one shared read guard for `ADR-0015` projection resynchronization.
///
/// # Safety
/// `runtime`, `out_cursor`, and `out_artifact` must be valid non-null pointers.
#[no_mangle]
pub unsafe extern "C" fn arca_runtime_projection_snapshot(
    runtime: *const ArcaRuntime,
    out_cursor: *mut ArcaProjectionCursor,
    out_artifact: *mut ArcaSnapshotArtifact,
) -> ArcaStatusCode {
    // SAFETY: Zero-initialize every non-null output struct on entry before any fallible check.
    unsafe {
        if !out_cursor.is_null() {
            *out_cursor = ArcaProjectionCursor::default();
        }
        if !out_artifact.is_null() {
            *out_artifact = ArcaSnapshotArtifact::default();
        }
    }
    if out_cursor.is_null() || out_artifact.is_null() {
        let detail = ArcaErrorDetail::status_only(ARCA_STATUS_NULL_POINTER);
        set_thread_error(detail);
        return ARCA_STATUS_NULL_POINTER;
    }
    with_runtime_shared(runtime, |runtime| {
        let proj_snapshot = runtime.projection_snapshot();
        let artifact = snapshot_to_abi(&proj_snapshot.snapshot)?;
        let abi_cursor = ArcaProjectionCursor::from_core(&proj_snapshot.cursor);
        // SAFETY: `out_cursor` and `out_artifact` were checked non-null above.
        unsafe {
            *out_cursor = abi_cursor;
            *out_artifact = artifact;
        }
        Ok(())
    })
}

/// Verifies `expected_cursor` against `runtime`, executes a canonical CBOR `host-command`
/// (step or batch tag `14`) atomically, and writes both [`ArcaCommitResult`] and a canonical
/// `projection-patch-batch` v1 CBOR buffer (`ADR-0015`).
///
/// # Safety
/// `runtime`, `out_result`, and `out_patch_batch_cbor` must be valid non-null pointers,
/// and `command_cbor_ptr` must be valid for `command_cbor_len` bytes when `command_cbor_len > 0`.
#[no_mangle]
pub unsafe extern "C" fn arca_runtime_transact_projected_host_command(
    runtime: *mut ArcaRuntime,
    expected_cursor: ArcaProjectionCursor,
    undoable: u8,
    command_cbor_ptr: *const u8,
    command_cbor_len: u64,
    out_result: *mut ArcaCommitResult,
    out_patch_batch_cbor: *mut ArcaByteBuffer,
) -> ArcaStatusCode {
    // SAFETY: Zero-initialize every non-null output struct on entry before any fallible check.
    unsafe {
        if !out_result.is_null() {
            *out_result = ArcaCommitResult::default();
        }
        if !out_patch_batch_cbor.is_null() {
            *out_patch_batch_cbor = ArcaByteBuffer::empty();
        }
    }
    if out_result.is_null() || out_patch_batch_cbor.is_null() {
        let detail = ArcaErrorDetail::status_only(ARCA_STATUS_NULL_POINTER);
        set_thread_error(detail);
        return ARCA_STATUS_NULL_POINTER;
    }
    with_runtime_exclusive(runtime, |runtime| {
        let undoable_bool = decode_boolean_u8(undoable)?;
        let expected_instance =
            ProjectionInstance::from_bytes(expected_cursor.instance_id.bytes)
                .map_err(|_| error_to_detail(&CollabError::ProjectionInstanceMismatch))?;
        let current_cursor = runtime.projection_cursor();
        if &expected_instance != current_cursor.instance() {
            return Err(error_to_detail(&CollabError::ProjectionInstanceMismatch));
        }
        if expected_cursor.revision != current_cursor.revision().0 {
            return Err(error_to_detail(&CollabError::StaleProjectionRevision {
                expected: expected_cursor.revision,
                actual: current_cursor.revision().0,
            }));
        }
        // SAFETY: Caller upholds slice validity for `command_cbor_ptr` and `command_cbor_len`.
        let bytes = unsafe { read_host_command_bytes(command_cbor_ptr, command_cbor_len)? };
        let (preconditions, commands) = decode_host_command(bytes)
            .map_err(|err| error_to_detail(&err))?
            .into_parts();
        let base_revision = current_cursor.revision();
        let previous_quarantined = runtime.graph().quarantined().clone();
        let metadata = TransactionMetadata {
            undoable: undoable_bool,
            ..TransactionMetadata::default()
        };
        let commit = runtime
            .transact_with_preconditions(metadata, &preconditions, &commands)
            .map_err(|err| runtime_error_to_detail(runtime, &err))?;
        let mut diagnostics = Vec::new();
        let pending_count = runtime.graph().pending().len() + runtime.queued_remote_change_count();
        if pending_count != 0 {
            diagnostics.push(ProjectionDiagnostic::PendingDependencies {
                count: pending_count,
            });
        }
        let newly_quarantined: Vec<_> = runtime
            .graph()
            .quarantined()
            .difference(&previous_quarantined)
            .copied()
            .collect();
        if !newly_quarantined.is_empty() {
            diagnostics.push(ProjectionDiagnostic::Quarantined {
                changes: newly_quarantined,
            });
        }
        let after_cursor = runtime.projection_cursor();
        let batch = PatchBatchV1 {
            batch_version: ARCA_PATCH_BATCH_VERSION_V1,
            patch_format_version: ARCA_PATCH_FORMAT_VERSION_V1,
            instance: after_cursor.instance().clone(),
            base_revision,
            revision: after_cursor.revision(),
            patches: commit.patches.clone(),
            diagnostics,
        };
        let batch_bytes = batch
            .encode_cbor_v1()
            .map_err(|err| error_to_detail(&err))?;
        let abi_result = commit_result_to_abi(commit)?;
        // SAFETY: `out_result` and `out_patch_batch_cbor` were checked non-null above.
        unsafe {
            *out_result = abi_result;
            *out_patch_batch_cbor = ArcaByteBuffer::from_vec(batch_bytes);
        }
        Ok(())
    })
}

/// Classifies a canonical `projection-patch-batch` v1 CBOR payload against `current_cursor`
/// (`ADR-0015`) without touching any runtime handle.
///
/// Writes the resulting cursor (`current_cursor` on [`ARCA_BATCH_DISPOSITION_IGNORED_OLD`],
/// `{ instance_id, batch.revision }` on [`ARCA_BATCH_DISPOSITION_APPLY`]) to `*out_next_cursor`
/// and the disposition (`0` or `1`) to `*out_disposition`.
///
/// # Safety
/// `out_next_cursor` and `out_disposition` must be valid non-null pointers, and
/// `patch_batch_cbor_ptr` must be valid for `patch_batch_cbor_len` bytes when
/// `patch_batch_cbor_len > 0`.
#[no_mangle]
pub unsafe extern "C" fn arca_validate_patch_batch(
    current_cursor: ArcaProjectionCursor,
    patch_batch_cbor_ptr: *const u8,
    patch_batch_cbor_len: u64,
    out_next_cursor: *mut ArcaProjectionCursor,
    out_disposition: *mut u8,
) -> ArcaStatusCode {
    // SAFETY: Zero-initialize every non-null output pointer on entry before any fallible check.
    unsafe {
        if !out_next_cursor.is_null() {
            *out_next_cursor = ArcaProjectionCursor::default();
        }
        if !out_disposition.is_null() {
            *out_disposition = 0;
        }
    }
    if out_next_cursor.is_null() || out_disposition.is_null() {
        let detail = ArcaErrorDetail::status_only(ARCA_STATUS_NULL_POINTER);
        set_thread_error(detail);
        return ARCA_STATUS_NULL_POINTER;
    }
    catch_unwind_thread(|| {
        let instance = ProjectionInstance::from_bytes(current_cursor.instance_id.bytes)
            .map_err(|err| error_to_detail(&err))?;
        let cursor = ProjectionCursor::new(instance, ProjectionRevision(current_cursor.revision));
        // SAFETY: Caller upholds slice validity for `patch_batch_cbor_ptr` and `patch_batch_cbor_len`.
        let batch_bytes = unsafe {
            read_bytes(
                patch_batch_cbor_ptr,
                patch_batch_cbor_len,
                LimitKind::CborInputBytes,
            )?
        };
        let (next_cursor, disposition) = cursor
            .classify_cbor(batch_bytes)
            .map_err(|err| error_to_detail(&err))?;
        let disposition_u8 = match disposition {
            BatchDisposition::IgnoredOld => ARCA_BATCH_DISPOSITION_IGNORED_OLD,
            BatchDisposition::Apply => ARCA_BATCH_DISPOSITION_APPLY,
        };
        // SAFETY: `out_next_cursor` and `out_disposition` were checked non-null above.
        unsafe {
            *out_next_cursor = ArcaProjectionCursor::from_core(&next_cursor);
            *out_disposition = disposition_u8;
        }
        Ok(())
    })
}

/// Copies the visible UTF-8 text of `text_id` into an owned [`ArcaByteBuffer`].
///
/// # Safety
/// `runtime` and `out_buffer` must be valid non-null pointers.
#[no_mangle]
pub unsafe extern "C" fn arca_runtime_visible_text(
    runtime: *const ArcaRuntime,
    text_id: ArcaId16,
    out_buffer: *mut ArcaByteBuffer,
) -> ArcaStatusCode {
    if out_buffer.is_null() {
        let detail = ArcaErrorDetail::status_only(ARCA_STATUS_NULL_POINTER);
        set_thread_error(detail);
        return ARCA_STATUS_NULL_POINTER;
    }
    // SAFETY: `out_buffer` was checked non-null above; zero-initialize on entry.
    unsafe {
        *out_buffer = ArcaByteBuffer::empty();
    }
    with_runtime_shared(runtime, |runtime| {
        let text = runtime
            .visible_text(TextId::from_bytes(text_id.bytes))
            .into_bytes();
        // SAFETY: `out_buffer` was checked non-null above.
        unsafe {
            *out_buffer = ArcaByteBuffer::from_vec(text);
        }
        Ok(())
    })
}

/// Computes the canonical `KernelStateHash` of `runtime`.
///
/// # Safety
/// `runtime` and `out_state_hash` must be valid non-null pointers.
#[no_mangle]
pub unsafe extern "C" fn arca_runtime_state_hash(
    runtime: *const ArcaRuntime,
    out_state_hash: *mut ArcaHash32,
) -> ArcaStatusCode {
    if out_state_hash.is_null() {
        let detail = ArcaErrorDetail::status_only(ARCA_STATUS_NULL_POINTER);
        set_thread_error(detail);
        return ARCA_STATUS_NULL_POINTER;
    }
    // SAFETY: `out_state_hash` was checked non-null above; zero-initialize on entry.
    unsafe {
        *out_state_hash = ArcaHash32::default();
    }
    with_runtime_shared(runtime, |runtime| {
        let hash = runtime.state_hash().map_err(|err| error_to_detail(&err))?;
        let mut bytes = [0u8; KernelStateHash::LENGTH];
        bytes.copy_from_slice(hash.as_bytes());
        // SAFETY: `out_state_hash` was checked non-null above.
        unsafe {
            *out_state_hash = ArcaHash32 { bytes };
        }
        Ok(())
    })
}

/// Writes the SHA-256 of the official registry file (ADR-0022 rule R-a), the
/// registry identity of handshake H1 and H5.
///
/// # Safety
/// `runtime` and `out_hash` must be valid non-null pointers.
#[no_mangle]
pub unsafe extern "C" fn arca_runtime_official_registry_sha256(
    runtime: *const ArcaRuntime,
    out_hash: *mut ArcaHash32,
) -> ArcaStatusCode {
    if out_hash.is_null() {
        let detail = ArcaErrorDetail::status_only(ARCA_STATUS_NULL_POINTER);
        set_thread_error(detail);
        return ARCA_STATUS_NULL_POINTER;
    }
    // SAFETY: the output pointer was checked non-null above; zero-initialize on entry.
    unsafe {
        *out_hash = ArcaHash32::default();
    }
    with_runtime_shared(runtime, |_runtime| {
        // SAFETY: the output pointer was checked non-null above.
        unsafe {
            *out_hash = ArcaHash32 {
                bytes: collab_snapshot::kernel::official_registry_sha256(),
            };
        }
        Ok(())
    })
}

/// Writes the state profiles that this build executes into `*out_profiles_cbor` as a canonical
/// `state-profile-id-set` (a definite array of text identifiers, sorted and unique), the set that
/// the sync Hello frames advertise (ADR-0022 decision 7, rule H1). It is the accessor that replaces
/// a connector's own copy of the set (RM4.4 final analysis, ruling a).
///
/// # Safety
/// `runtime` and `out_profiles_cbor` must be valid non-null pointers.
#[no_mangle]
pub unsafe extern "C" fn arca_runtime_state_profiles(
    runtime: *const ArcaRuntime,
    out_profiles_cbor: *mut ArcaByteBuffer,
) -> ArcaStatusCode {
    if out_profiles_cbor.is_null() {
        let detail = ArcaErrorDetail::status_only(ARCA_STATUS_NULL_POINTER);
        set_thread_error(detail);
        return ARCA_STATUS_NULL_POINTER;
    }
    // SAFETY: the output pointer was checked non-null above; zero-initialize on entry.
    unsafe {
        *out_profiles_cbor = ArcaByteBuffer::empty();
    }
    with_runtime_shared(runtime, |_runtime| {
        let profiles = collab_codec::CborValue::Array(
            collab_snapshot::kernel::STATE_PROFILE_IDS
                .iter()
                .map(|id| collab_codec::CborValue::Text((*id).to_owned()))
                .collect(),
        );
        let bytes = collab_codec::encode(&profiles)
            .map_err(|err| error_to_detail(&CollabError::from(err)))?;
        // SAFETY: the output pointer was checked non-null above.
        unsafe {
            *out_profiles_cbor = ArcaByteBuffer::from_vec(bytes);
        }
        Ok(())
    })
}

/// Writes the keys of the effective registry of `runtime` into `*out_keys_cbor` as a canonical
/// `registry-keys` list (wire-protocol.cddl): one `[definition-hash, type_id, schema_version]` per
/// entry, the official definitions and every appended one, sorted by definition hash (RM4.5 R5).
/// A host resolves a definition key to the hash that a `CreateComponent` pins through it (ADR-0022
/// rule R-c), and a key that two entries share is a conflict that the host reports (rule R-e); the
/// full registry read belongs to RM6.
///
/// # Safety
/// `runtime` and `out_keys_cbor` must be valid non-null pointers.
#[no_mangle]
pub unsafe extern "C" fn arca_runtime_registry_keys(
    runtime: *const ArcaRuntime,
    out_keys_cbor: *mut ArcaByteBuffer,
) -> ArcaStatusCode {
    if out_keys_cbor.is_null() {
        let detail = ArcaErrorDetail::status_only(ARCA_STATUS_NULL_POINTER);
        set_thread_error(detail);
        return ARCA_STATUS_NULL_POINTER;
    }
    // SAFETY: the output pointer was checked non-null above; zero-initialize on entry.
    unsafe {
        *out_keys_cbor = ArcaByteBuffer::empty();
    }
    with_runtime_shared(runtime, |runtime| {
        let bytes = runtime
            .component_registry()
            .keys_cbor()
            .map_err(|err| error_to_detail(&err))?;
        // SAFETY: the output pointer was checked non-null above.
        unsafe {
            *out_keys_cbor = ArcaByteBuffer::from_vec(bytes);
        }
        Ok(())
    })
}

/// Answers one read query (`read-query`, wire-protocol.cddl) with the canonical CBOR of the view
/// that it names (roadmap step 2, RM6): a component, the children of a target, a text, the comment
/// identities, a comment, or the root texts. A view is a function of the canonical state, and a
/// read changes nothing. A query outside the grammar and a query for an identity that the state
/// does not hold are refused with the status of their error class, and `*out_view_cbor` stays
/// empty.
///
/// # Safety
/// `runtime` and `out_view_cbor` must be valid non-null pointers, and `query_ptr` must be valid for
/// `query_len` bytes.
#[no_mangle]
pub unsafe extern "C" fn arca_runtime_read(
    runtime: *const ArcaRuntime,
    query_ptr: *const u8,
    query_len: u64,
    out_view_cbor: *mut ArcaByteBuffer,
) -> ArcaStatusCode {
    if out_view_cbor.is_null() {
        let detail = ArcaErrorDetail::status_only(ARCA_STATUS_NULL_POINTER);
        set_thread_error(detail);
        return ARCA_STATUS_NULL_POINTER;
    }
    // SAFETY: the output pointer was checked non-null above; zero-initialize on entry.
    unsafe {
        *out_view_cbor = ArcaByteBuffer::empty();
    }
    with_runtime_shared(runtime, |runtime| {
        // SAFETY: Caller upholds slice validity for `query_ptr` and `query_len`.
        let query = unsafe { read_host_command_bytes(query_ptr, query_len)? };
        let bytes = runtime.read(query).map_err(|err| error_to_detail(&err))?;
        // SAFETY: the output pointer was checked non-null above.
        unsafe {
            *out_view_cbor = ArcaByteBuffer::from_vec(bytes);
        }
        Ok(())
    })
}

/// Exports the canonical snapshot artifact for `runtime`.
///
/// # Safety
/// `runtime` and `out_artifact` must be valid non-null pointers.
#[no_mangle]
pub unsafe extern "C" fn arca_runtime_snapshot(
    runtime: *const ArcaRuntime,
    out_artifact: *mut ArcaSnapshotArtifact,
) -> ArcaStatusCode {
    if out_artifact.is_null() {
        let detail = ArcaErrorDetail::status_only(ARCA_STATUS_NULL_POINTER);
        set_thread_error(detail);
        return ARCA_STATUS_NULL_POINTER;
    }
    // SAFETY: `out_artifact` was checked non-null above; zero-initialize on entry.
    unsafe {
        *out_artifact = ArcaSnapshotArtifact::default();
    }
    with_runtime_shared(runtime, |runtime| {
        let snapshot = runtime.current_snapshot();
        let artifact = snapshot_to_abi(&snapshot)?;
        // SAFETY: `out_artifact` was checked non-null above.
        unsafe {
            *out_artifact = artifact;
        }
        Ok(())
    })
}

/// Frees an [`ArcaByteBuffer`] through its opaque [`ArcaBufferOwner`] and
/// zeroes the caller's struct in place. Idempotent on repeated calls or null.
///
/// # Safety
/// `buffer` must be null or point to a valid [`ArcaByteBuffer`] whose `owner`
/// was either zero-initialized or allocated by this library.
#[no_mangle]
pub unsafe extern "C" fn arca_buffer_free(buffer: *mut ArcaByteBuffer) {
    if buffer.is_null() {
        return;
    }
    let _ = catch_unwind(AssertUnwindSafe(|| {
        // SAFETY: `buffer` is non-null. We take `owner` and zero all fields
        // before dropping the `ArcaBufferOwner` allocation, ignoring caller-
        // modifiable `ptr` and `len` fields.
        unsafe {
            let owner = (*buffer).owner;
            (*buffer).ptr = ptr::null();
            (*buffer).len = 0;
            (*buffer).owner = ptr::null_mut();
            if !owner.is_null() {
                drop(Box::from_raw(owner));
            }
        }
    }));
}

/// Frees all buffers inside an [`ArcaCommitResult`] and zeroes the struct in
/// place. Idempotent on repeated calls or null.
///
/// # Safety
/// `result` must be null or point to a valid [`ArcaCommitResult`].
#[no_mangle]
pub unsafe extern "C" fn arca_commit_result_free(result: *mut ArcaCommitResult) {
    if result.is_null() {
        return;
    }
    // SAFETY: `result` is non-null; free both owned buffers and zero the struct.
    unsafe {
        arca_buffer_free(ptr::addr_of_mut!((*result).outbound_change));
        arca_buffer_free(ptr::addr_of_mut!((*result).patch_list_cbor));
        arca_buffer_free(ptr::addr_of_mut!((*result).created_cbor));
        *result = ArcaCommitResult::default();
    }
}

/// Frees all buffers inside an [`ArcaApplyResult`] and zeroes the struct in
/// place. Idempotent on repeated calls or null.
///
/// # Safety
/// `result` must be null or point to a valid [`ArcaApplyResult`].
#[no_mangle]
pub unsafe extern "C" fn arca_apply_result_free(result: *mut ArcaApplyResult) {
    if result.is_null() {
        return;
    }
    // SAFETY: `result` is non-null; free `patch_list_cbor` and zero the struct.
    unsafe {
        arca_buffer_free(ptr::addr_of_mut!((*result).patch_list_cbor));
        *result = ArcaApplyResult::default();
    }
}

/// Frees all buffers inside an [`ArcaSnapshotArtifact`] and zeroes the struct
/// in place. Idempotent on repeated calls or null.
///
/// # Safety
/// `artifact` must be null or point to a valid [`ArcaSnapshotArtifact`].
#[no_mangle]
pub unsafe extern "C" fn arca_snapshot_artifact_free(artifact: *mut ArcaSnapshotArtifact) {
    if artifact.is_null() {
        return;
    }
    // SAFETY: `artifact` is non-null; free both owned buffers and zero the struct.
    unsafe {
        arca_buffer_free(ptr::addr_of_mut!((*artifact).snapshot_blob_bytes));
        arca_buffer_free(ptr::addr_of_mut!((*artifact).canonical_state_bytes));
        *artifact = ArcaSnapshotArtifact::default();
    }
}

/* ==========================================================================
 * Native C ABI v1.3 Additive Entry Points (ADR-0019 Amendment 1)
 * ========================================================================== */

/// Sets the session-scoped structural authoring privilege (`ADR-0027`, `native-abi` 1.3).
///
/// `structural` must be `0` (false) or `1` (true); any value `> 1` fails closed with
/// `ARCA_STATUS_INVALID_ARGUMENT`.
///
/// # Safety
/// `runtime` must be a valid non-null pointer to an [`ArcaRuntime`].
#[no_mangle]
pub unsafe extern "C" fn arca_runtime_set_authoring_privileges(
    runtime: *mut ArcaRuntime,
    structural: u8,
) -> ArcaStatusCode {
    with_runtime_exclusive(runtime, |runtime| {
        let structural_bool = decode_boolean_u8(structural)?;
        runtime.set_authoring_privileges(AuthoringPrivileges {
            structural: structural_bool,
        });
        Ok(())
    })
}

/// Writes `1` to `*out_structural` if this session currently holds structural authoring privilege,
/// or `0` otherwise, under the shared read lock (`ADR-0027`, `native-abi` 1.3).
///
/// # Safety
/// `runtime` and `out_structural` must be valid non-null pointers.
#[no_mangle]
pub unsafe extern "C" fn arca_runtime_has_structural_privilege(
    runtime: *const ArcaRuntime,
    out_structural: *mut u8,
) -> ArcaStatusCode {
    read_session_flag(runtime, out_structural, |runtime| {
        runtime.authoring_privileges().structural
    })
}

/// Copies the sanitized `key=value;` UTF-8 refusal diagnostic recorded by the most recent failed
/// local mutation into `*out_utf8` under a shared read lock (`ADR-0029` Item 10, `native-abi` 1.3).
///
/// When no diagnostic message is present (initial state or after a successful/cleared exclusive
/// call), writes an empty [`ArcaByteBuffer`] (`ptr == NULL`, `len == 0`, `owner == NULL`) and
/// returns `ARCA_STATUS_OK`. Never contains document text content or user field values.
///
/// # Safety
/// `runtime` and `out_utf8` must be valid non-null pointers.
#[no_mangle]
pub unsafe extern "C" fn arca_runtime_last_error_message(
    runtime: *const ArcaRuntime,
    out_utf8: *mut ArcaByteBuffer,
) -> ArcaStatusCode {
    if out_utf8.is_null() {
        let detail = ArcaErrorDetail::status_only(ARCA_STATUS_NULL_POINTER);
        set_thread_error(detail);
        return ARCA_STATUS_NULL_POINTER;
    }
    // SAFETY: `out_utf8` was checked non-null above; zero-initialize on entry.
    unsafe {
        *out_utf8 = ArcaByteBuffer::empty();
    }
    if runtime.is_null() {
        let detail = ArcaErrorDetail::status_only(ARCA_STATUS_NULL_POINTER);
        set_thread_error(detail);
        return ARCA_STATUS_NULL_POINTER;
    }
    // SAFETY: `runtime` was checked non-null above.
    let handle = unsafe { &*runtime };
    let _guard = match handle.runtime.try_read() {
        Ok(guard) => guard,
        Err(TryLockError::WouldBlock) => {
            let detail = ArcaErrorDetail::status_only(ARCA_STATUS_HANDLE_BUSY);
            set_thread_error(detail);
            return ARCA_STATUS_HANDLE_BUSY;
        }
        Err(TryLockError::Poisoned(poisoned)) => {
            handle.poisoned.store(true, Ordering::Release);
            let _guard = poisoned.into_inner();
            let detail = ArcaErrorDetail::status_only(ARCA_STATUS_HANDLE_POISONED);
            handle.record_handle_error(detail, None);
            set_thread_error(detail);
            return ARCA_STATUS_HANDLE_POISONED;
        }
    };
    if handle.poisoned.load(Ordering::Acquire) {
        let detail = ArcaErrorDetail::status_only(ARCA_STATUS_HANDLE_POISONED);
        handle.record_handle_error(detail, None);
        set_thread_error(detail);
        return ARCA_STATUS_HANDLE_POISONED;
    }
    match catch_unwind(AssertUnwindSafe(|| {
        let message = handle
            .last_error
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .message
            .clone();
        if let Some(message) = message.filter(|msg| !msg.is_empty()) {
            // SAFETY: `out_utf8` was checked non-null above.
            unsafe {
                *out_utf8 = ArcaByteBuffer::from_vec(message.into_bytes());
            }
        }
    })) {
        Ok(()) => {
            set_thread_error(ArcaErrorDetail::ok());
            ARCA_STATUS_OK
        }
        Err(_) => {
            handle.poisoned.store(true, Ordering::Release);
            let detail = ArcaErrorDetail::status_only(ARCA_STATUS_PANIC);
            handle.record_handle_error(detail, None);
            set_thread_error(detail);
            ARCA_STATUS_PANIC
        }
    }
}

/// Exports the canonical `budget-report-view` CBOR bytes of `runtime` into `*out_report_cbor`
/// under a shared read lock (`ADR-0029` Item 8, `native-abi` 1.3).
///
/// # Safety
/// `runtime` and `out_report_cbor` must be valid non-null pointers.
#[no_mangle]
pub unsafe extern "C" fn arca_runtime_budget_report(
    runtime: *const ArcaRuntime,
    out_report_cbor: *mut ArcaByteBuffer,
) -> ArcaStatusCode {
    if out_report_cbor.is_null() {
        let detail = ArcaErrorDetail::status_only(ARCA_STATUS_NULL_POINTER);
        set_thread_error(detail);
        return ARCA_STATUS_NULL_POINTER;
    }
    // SAFETY: `out_report_cbor` was checked non-null above; zero-initialize on entry.
    unsafe {
        *out_report_cbor = ArcaByteBuffer::empty();
    }
    with_runtime_shared(runtime, |runtime| {
        let bytes = runtime.budget_report_cbor();
        // SAFETY: `out_report_cbor` was checked non-null above.
        unsafe {
            *out_report_cbor = ArcaByteBuffer::from_vec(bytes);
        }
        Ok(())
    })
}

/// Atomically tombstones `component_id` and every attached descendant in one transaction without
/// computing a canonical `KernelStateHash` (`ADR-0029` Item 8, `native-abi` 1.3).
///
/// # Safety
/// `runtime` and `out_result` must be valid non-null pointers.
#[no_mangle]
pub unsafe extern "C" fn arca_runtime_tombstone_subtree_deferred_hash(
    runtime: *mut ArcaRuntime,
    component_id: ArcaId16,
    undoable: u8,
    out_result: *mut ArcaDeferredCommitResult,
) -> ArcaStatusCode {
    if out_result.is_null() {
        let detail = ArcaErrorDetail::status_only(ARCA_STATUS_NULL_POINTER);
        set_thread_error(detail);
        return ARCA_STATUS_NULL_POINTER;
    }
    // SAFETY: `out_result` was checked non-null above; zero-initialize on entry.
    unsafe {
        *out_result = ArcaDeferredCommitResult::default();
    }
    with_runtime_exclusive(runtime, |runtime| {
        let undoable_bool = decode_boolean_u8(undoable)?;
        let result = runtime
            .tombstone_subtree_deferred_hash(
                ComponentId::from_bytes(component_id.bytes),
                undoable_bool,
            )
            .map_err(|err| runtime_error_to_detail(runtime, &err))?;
        let abi_result = deferred_commit_result_to_abi(result)?;
        // SAFETY: `out_result` was checked non-null above.
        unsafe {
            *out_result = abi_result;
        }
        Ok(())
    })
}

/// Writes the current number of entries on the session undo stack into `*out_depth` under a shared
/// read lock (`ADR-0029` Item 10, `native-abi` 1.3).
///
/// # Safety
/// `runtime` and `out_depth` must be valid non-null pointers.
#[no_mangle]
pub unsafe extern "C" fn arca_runtime_undo_depth(
    runtime: *const ArcaRuntime,
    out_depth: *mut u64,
) -> ArcaStatusCode {
    if out_depth.is_null() {
        let detail = ArcaErrorDetail::status_only(ARCA_STATUS_NULL_POINTER);
        set_thread_error(detail);
        return ARCA_STATUS_NULL_POINTER;
    }
    // SAFETY: `out_depth` was checked non-null above; zero-initialize on entry.
    unsafe {
        *out_depth = 0;
    }
    with_runtime_shared(runtime, |runtime| {
        let depth = runtime.undo_depth() as u64;
        // SAFETY: `out_depth` was checked non-null above.
        unsafe {
            *out_depth = depth;
        }
        Ok(())
    })
}

/// Writes the current number of entries on the session redo stack into `*out_depth` under a shared
/// read lock (`ADR-0029` Item 10, `native-abi` 1.3).
///
/// # Safety
/// `runtime` and `out_depth` must be valid non-null pointers.
#[no_mangle]
pub unsafe extern "C" fn arca_runtime_redo_depth(
    runtime: *const ArcaRuntime,
    out_depth: *mut u64,
) -> ArcaStatusCode {
    if out_depth.is_null() {
        let detail = ArcaErrorDetail::status_only(ARCA_STATUS_NULL_POINTER);
        set_thread_error(detail);
        return ARCA_STATUS_NULL_POINTER;
    }
    // SAFETY: `out_depth` was checked non-null above; zero-initialize on entry.
    unsafe {
        *out_depth = 0;
    }
    with_runtime_shared(runtime, |runtime| {
        let depth = runtime.redo_depth() as u64;
        // SAFETY: `out_depth` was checked non-null above.
        unsafe {
            *out_depth = depth;
        }
        Ok(())
    })
}

/// Closes the current undo group boundary and writes the top undo entry's monotonic mark ID
/// (`0` if the undo stack is empty) into `*out_mark_id` under the exclusive write lock
/// (`ADR-0029` Item 10, `native-abi` 1.3).
///
/// # Safety
/// `runtime` and `out_mark_id` must be valid non-null pointers.
#[no_mangle]
pub unsafe extern "C" fn arca_runtime_undo_mark(
    runtime: *mut ArcaRuntime,
    out_mark_id: *mut u64,
) -> ArcaStatusCode {
    if out_mark_id.is_null() {
        let detail = ArcaErrorDetail::status_only(ARCA_STATUS_NULL_POINTER);
        set_thread_error(detail);
        return ARCA_STATUS_NULL_POINTER;
    }
    // SAFETY: `out_mark_id` was checked non-null above; zero-initialize on entry.
    unsafe {
        *out_mark_id = 0;
    }
    with_runtime_exclusive(runtime, |runtime| {
        let mark_id = runtime.undo_mark();
        // SAFETY: `out_mark_id` was checked non-null above.
        unsafe {
            *out_mark_id = mark_id;
        }
        Ok(())
    })
}

/// Replays every session undo entry strictly above `mark_id` without computing a canonical
/// `KernelStateHash` (`ADR-0029` Item 10, `native-abi` 1.3).
///
/// Returns `ARCA_STATUS_STALE_TRANSACTION (12)` with subcode
/// `ARCA_SUBCODE_STALE_UNDO_MARK_EVICTED (3)` if `mark_id` was evicted by the 1,000-entry ring
/// buffer cap, or `ARCA_SUBCODE_STALE_UNDO_MARK_STALE (4)` if `mark_id > 0` is no longer present
/// on the undo stack.
///
/// # Safety
/// `runtime` and `out_result` must be valid non-null pointers.
#[no_mangle]
pub unsafe extern "C" fn arca_runtime_undo_to_mark_deferred_hash(
    runtime: *mut ArcaRuntime,
    mark_id: u64,
    out_result: *mut ArcaUndoToMarkResult,
) -> ArcaStatusCode {
    if out_result.is_null() {
        let detail = ArcaErrorDetail::status_only(ARCA_STATUS_NULL_POINTER);
        set_thread_error(detail);
        return ARCA_STATUS_NULL_POINTER;
    }
    // SAFETY: `out_result` was checked non-null above; zero-initialize on entry.
    unsafe {
        *out_result = ArcaUndoToMarkResult::default();
    }
    with_runtime_exclusive(runtime, |runtime| {
        let result = runtime
            .undo_to_mark_deferred_hash(mark_id)
            .map_err(|err| runtime_error_to_detail(runtime, &err))?;
        let abi_result = deferred_undo_to_mark_result_to_abi(result)?;
        // SAFETY: `out_result` was checked non-null above.
        unsafe {
            *out_result = abi_result;
        }
        Ok(())
    })
}

/// Commits `tx_handle` without computing a canonical `KernelStateHash` (`native-abi` 1.3,
/// ADR-0019 Amendment 1).
///
/// # Safety
/// `runtime` and `out_result` must be valid non-null pointers.
#[no_mangle]
pub unsafe extern "C" fn arca_runtime_commit_transaction_deferred_hash(
    runtime: *mut ArcaRuntime,
    tx_handle: u64,
    out_result: *mut ArcaDeferredCommitResult,
) -> ArcaStatusCode {
    if out_result.is_null() {
        let detail = ArcaErrorDetail::status_only(ARCA_STATUS_NULL_POINTER);
        set_thread_error(detail);
        return ARCA_STATUS_NULL_POINTER;
    }
    // SAFETY: `out_result` was checked non-null above; zero-initialize on entry.
    unsafe {
        *out_result = ArcaDeferredCommitResult::default();
    }
    with_runtime_exclusive(runtime, |runtime| {
        let result = runtime
            .commit_deferred_hash(TransactionHandle(tx_handle))
            .map_err(|err| runtime_error_to_detail(runtime, &err))?;
        let abi_result = deferred_commit_result_to_abi(result)?;
        // SAFETY: `out_result` was checked non-null above.
        unsafe {
            *out_result = abi_result;
        }
        Ok(())
    })
}

/// Executes one canonical CBOR `host-command` (step, tag-14 batch, or tag-20 conditional
/// transaction) as one atomic transaction without computing a canonical `KernelStateHash`
/// (`native-abi` 1.3, ADR-0019 Amendment 1).
///
/// # Safety
/// `runtime` and `out_result` must be valid non-null pointers, and `command_ptr` must be valid for
/// `command_len` bytes when `command_len > 0`.
#[no_mangle]
pub unsafe extern "C" fn arca_runtime_transact_host_command_deferred_hash(
    runtime: *mut ArcaRuntime,
    undoable: u8,
    command_ptr: *const u8,
    command_len: u64,
    out_result: *mut ArcaDeferredCommitResult,
) -> ArcaStatusCode {
    if out_result.is_null() {
        let detail = ArcaErrorDetail::status_only(ARCA_STATUS_NULL_POINTER);
        set_thread_error(detail);
        return ARCA_STATUS_NULL_POINTER;
    }
    // SAFETY: `out_result` was checked non-null above; zero-initialize on entry.
    unsafe {
        *out_result = ArcaDeferredCommitResult::default();
    }
    with_runtime_exclusive(runtime, |runtime| {
        let undoable_bool = decode_boolean_u8(undoable)?;
        // SAFETY: Caller upholds slice validity for `command_ptr` and `command_len`.
        let bytes = unsafe { read_host_command_bytes(command_ptr, command_len)? };
        let (preconditions, commands) = decode_host_command(bytes)
            .map_err(|err| error_to_detail(&err))?
            .into_parts();
        let metadata = TransactionMetadata {
            undoable: undoable_bool,
            ..TransactionMetadata::default()
        };
        let result = runtime
            .transact_with_preconditions_deferred_hash(metadata, &preconditions, &commands)
            .map_err(|err| runtime_error_to_detail(runtime, &err))?;
        let abi_result = deferred_commit_result_to_abi(result)?;
        // SAFETY: `out_result` was checked non-null above.
        unsafe {
            *out_result = abi_result;
        }
        Ok(())
    })
}

/// Applies a slice of canonical `ChangeBody` wire payloads atomically to `runtime` without
/// computing a canonical `KernelStateHash` (`native-abi` 1.3, ADR-0019 Amendment 1).
///
/// # Safety
/// `runtime` and `out_result` must be valid non-null pointers; when `changes_len > 0`,
/// `changes_ptr` must point to `changes_len` valid [`ArcaByteSlice`] entries whose byte ranges
/// remain valid for the call duration.
#[no_mangle]
pub unsafe extern "C" fn arca_runtime_apply_changes_deferred_hash(
    runtime: *mut ArcaRuntime,
    changes_ptr: *const ArcaByteSlice,
    changes_len: u64,
    out_result: *mut ArcaDeferredApplyResult,
) -> ArcaStatusCode {
    if out_result.is_null() {
        let detail = ArcaErrorDetail::status_only(ARCA_STATUS_NULL_POINTER);
        set_thread_error(detail);
        return ARCA_STATUS_NULL_POINTER;
    }
    // SAFETY: `out_result` was checked non-null above; zero-initialize on entry.
    unsafe {
        *out_result = ArcaDeferredApplyResult::default();
    }
    with_runtime_exclusive(runtime, |runtime| {
        // SAFETY: Caller upholds slice validity for `changes_ptr` and each `ArcaByteSlice`.
        let slices = unsafe { read_byte_slices(changes_ptr, changes_len)? };
        let result = runtime
            .apply_changes_deferred_hash(slices)
            .map_err(|err| runtime_error_to_detail(runtime, &err))?;
        let abi_result = deferred_apply_result_to_abi(result)?;
        // SAFETY: `out_result` was checked non-null above.
        unsafe {
            *out_result = abi_result;
        }
        Ok(())
    })
}

fn replay_session_entry_deferred_hash(
    runtime: *mut ArcaRuntime,
    out_performed: *mut u8,
    out_result: *mut ArcaDeferredCommitResult,
    replay: impl FnOnce(&mut DocumentRuntime) -> collab_types::Result<Option<DeferredCommitResult>>,
) -> ArcaStatusCode {
    // SAFETY: Zero-initialize every non-null output pointer on entry before any fallible check.
    unsafe {
        if !out_performed.is_null() {
            *out_performed = 0;
        }
        if !out_result.is_null() {
            *out_result = ArcaDeferredCommitResult::default();
        }
    }
    if out_performed.is_null() || out_result.is_null() {
        let detail = ArcaErrorDetail::status_only(ARCA_STATUS_NULL_POINTER);
        set_thread_error(detail);
        return ARCA_STATUS_NULL_POINTER;
    }
    with_runtime_exclusive(runtime, |runtime| {
        let Some(result) = replay(runtime).map_err(|err| runtime_error_to_detail(runtime, &err))?
        else {
            return Ok(());
        };
        let abi_result = deferred_commit_result_to_abi(result)?;
        // SAFETY: both output pointers were checked non-null above.
        unsafe {
            *out_result = abi_result;
            *out_performed = 1;
        }
        Ok(())
    })
}

/// Undoes the newest session undo entry without computing a canonical `KernelStateHash`
/// (`native-abi` 1.3, ADR-0019 Amendment 1). Mirrors `arca_runtime_undo`: on an empty stack,
/// sets `*out_performed = 0` and leaves `*out_result` zeroed.
///
/// # Safety
/// `runtime`, `out_performed`, and `out_result` must be valid non-null pointers.
#[no_mangle]
pub unsafe extern "C" fn arca_runtime_undo_deferred_hash(
    runtime: *mut ArcaRuntime,
    out_performed: *mut u8,
    out_result: *mut ArcaDeferredCommitResult,
) -> ArcaStatusCode {
    replay_session_entry_deferred_hash(
        runtime,
        out_performed,
        out_result,
        DocumentRuntime::undo_deferred_hash,
    )
}

/// Redoes the newest session redo entry without computing a canonical `KernelStateHash`
/// (`native-abi` 1.3, ADR-0019 Amendment 1). Mirrors `arca_runtime_redo`: on an empty stack,
/// sets `*out_performed = 0` and leaves `*out_result` zeroed.
///
/// # Safety
/// `runtime`, `out_performed`, and `out_result` must be valid non-null pointers.
#[no_mangle]
pub unsafe extern "C" fn arca_runtime_redo_deferred_hash(
    runtime: *mut ArcaRuntime,
    out_performed: *mut u8,
    out_result: *mut ArcaDeferredCommitResult,
) -> ArcaStatusCode {
    replay_session_entry_deferred_hash(
        runtime,
        out_performed,
        out_result,
        DocumentRuntime::redo_deferred_hash,
    )
}

/// Commits `tx_handle` atomically into one or more chained `ChangeRecord`s (splitting large
/// transactions exceeding single-change limits under `arcanine.atomic-group.v1`) without computing
/// a canonical `KernelStateHash` (`ADR-0029` Item 7, `native-abi` 1.3).
///
/// # Safety
/// `runtime` and `out_result` must be valid non-null pointers.
#[no_mangle]
pub unsafe extern "C" fn arca_runtime_commit_transaction_chunked_deferred_hash(
    runtime: *mut ArcaRuntime,
    tx_handle: u64,
    out_result: *mut ArcaChunkedCommitResult,
) -> ArcaStatusCode {
    if out_result.is_null() {
        let detail = ArcaErrorDetail::status_only(ARCA_STATUS_NULL_POINTER);
        set_thread_error(detail);
        return ARCA_STATUS_NULL_POINTER;
    }
    // SAFETY: `out_result` was checked non-null above; zero-initialize on entry.
    unsafe {
        *out_result = ArcaChunkedCommitResult::default();
    }
    with_runtime_exclusive(runtime, |runtime| {
        let result = runtime
            .commit_transaction_chunked_deferred_hash(TransactionHandle(tx_handle))
            .map_err(|err| runtime_error_to_detail(runtime, &err))?;
        let abi_result = deferred_chunked_commit_result_to_abi(result)?;
        // SAFETY: `out_result` was checked non-null above.
        unsafe {
            *out_result = abi_result;
        }
        Ok(())
    })
}

/// Decodes a bulk canonical CBOR `host-command` (up to `16 MiB` / `65,536` steps, including tag-14
/// batches, tag-20 conditional transactions, and `InsertText > 256 KiB` auto-splitting) and
/// commits it atomically into one or more chained `ChangeRecord`s without computing a canonical
/// `KernelStateHash` (`ADR-0029` Item 7, `native-abi` 1.3).
///
/// # Safety
/// `runtime` and `out_result` must be valid non-null pointers, and `command_ptr` must be valid for
/// `command_len` bytes when `command_len > 0`.
#[no_mangle]
pub unsafe extern "C" fn arca_runtime_transact_host_command_chunked_deferred_hash(
    runtime: *mut ArcaRuntime,
    undoable: u8,
    command_ptr: *const u8,
    command_len: u64,
    out_result: *mut ArcaChunkedCommitResult,
) -> ArcaStatusCode {
    if out_result.is_null() {
        let detail = ArcaErrorDetail::status_only(ARCA_STATUS_NULL_POINTER);
        set_thread_error(detail);
        return ARCA_STATUS_NULL_POINTER;
    }
    // SAFETY: `out_result` was checked non-null above; zero-initialize on entry.
    unsafe {
        *out_result = ArcaChunkedCommitResult::default();
    }
    with_runtime_exclusive(runtime, |runtime| {
        let undoable_bool = decode_boolean_u8(undoable)?;
        // SAFETY: Caller upholds slice validity for `command_ptr` and `command_len`.
        let bytes = unsafe { read_host_command_bytes(command_ptr, command_len)? };
        let (preconditions, commands) = decode_bulk_host_command(bytes)
            .map_err(|err| error_to_detail(&err))?
            .into_parts();
        let metadata = TransactionMetadata {
            undoable: undoable_bool,
            ..TransactionMetadata::default()
        };
        let result = runtime
            .transact_chunked_with_preconditions_gated_deferred_hash(
                metadata,
                &preconditions,
                &commands,
                BudgetLimit::LocalReserve,
                false,
                |_| Ok::<(), std::convert::Infallible>(()),
            )
            .map_err(|err| match err {
                StagedCommitError::Runtime(error) => runtime_error_to_detail(runtime, &error),
                StagedCommitError::ConflictingDefinitions => {
                    unreachable!("refuse_conflicting_definitions is false")
                }
                StagedCommitError::Persist(never) => match never {},
            })?;
        let abi_result = deferred_chunked_commit_result_to_abi(result)?;
        // SAFETY: `out_result` was checked non-null above.
        unsafe {
            *out_result = abi_result;
        }
        Ok(())
    })
}

/// Deterministically seeds a clean-genesis successor scope from `runtime` under a shared read lock
/// and exports both:
/// - `*out_seed_changes_cbor`: canonical CBOR array `[* bstr]` of genesis `ChangeBody` wire bytes;
/// - `*out_successor_id_map_cbor`: canonical `successor-id-map` CBOR (`ADR-0029` Addition A)
///   mapping every seeded component, text, comment, and `seed_text_run`.
///
/// The genesis change actor is derived deterministically per `ADR-0026`; `seed_actor_id` is passed
/// as the local actor ID of the seeded successor runtime.
///
/// # Safety
/// `runtime`, `out_seed_changes_cbor`, and `out_successor_id_map_cbor` must be valid non-null
/// pointers.
#[no_mangle]
pub unsafe extern "C" fn arca_runtime_seed_successor_with_id_map(
    runtime: *const ArcaRuntime,
    successor_document_id: ArcaId16,
    successor_scope_id: ArcaId16,
    seed_actor_id: ArcaId16,
    out_seed_changes_cbor: *mut ArcaByteBuffer,
    out_successor_id_map_cbor: *mut ArcaByteBuffer,
) -> ArcaStatusCode {
    // SAFETY: Zero-initialize every non-null output buffer on entry before any fallible check.
    unsafe {
        if !out_seed_changes_cbor.is_null() {
            *out_seed_changes_cbor = ArcaByteBuffer::empty();
        }
        if !out_successor_id_map_cbor.is_null() {
            *out_successor_id_map_cbor = ArcaByteBuffer::empty();
        }
    }
    if out_seed_changes_cbor.is_null() || out_successor_id_map_cbor.is_null() {
        let detail = ArcaErrorDetail::status_only(ARCA_STATUS_NULL_POINTER);
        set_thread_error(detail);
        return ARCA_STATUS_NULL_POINTER;
    }
    with_runtime_shared(runtime, |runtime| {
        let seeded = runtime
            .seed_successor(
                DocumentId::from_bytes(successor_document_id.bytes),
                ScopeId::from_bytes(successor_scope_id.bytes),
                ActorId::from_bytes(seed_actor_id.bytes),
            )
            .map_err(|err| error_to_detail(&err))?;
        let seed_changes_bytes =
            encode_byte_slices_cbor(seeded.seed_changes.iter().map(|rec| rec.canonical_bytes()))?;
        let id_map_bytes =
            encode_successor_id_map(&seeded.id_map).map_err(|err| error_to_detail(&err))?;
        // SAFETY: Both output pointers were checked non-null above.
        unsafe {
            *out_seed_changes_cbor = ArcaByteBuffer::from_vec(seed_changes_bytes);
            *out_successor_id_map_cbor = ArcaByteBuffer::from_vec(id_map_bytes);
        }
        Ok(())
    })
}

/// Sets the session-scoped default `ChangeMetadata.principal_id` inherited by locally authored
/// changes (transactions, chunked commits, undo, redo, and undo-to-mark) whenever the transaction
/// metadata does not specify one explicitly (`SPEC-013`, `ADR-0029` §5.2, `native-abi` 1.3).
///
/// Passing `principal_utf8_ptr == NULL && principal_utf8_len == 0` (or an empty UTF-8 slice)
/// clears the default principal to `None`. Passing `principal_utf8_ptr == NULL &&
/// principal_utf8_len > 0` fails closed with `ARCA_STATUS_NULL_POINTER`; invalid UTF-8 fails
/// closed with `ARCA_STATUS_INVALID_UTF8`.
///
/// # Safety
/// `runtime` must be a valid non-null pointer to an [`ArcaRuntime`], and when
/// `principal_utf8_len > 0`, `principal_utf8_ptr` must be valid for `principal_utf8_len` bytes.
#[no_mangle]
pub unsafe extern "C" fn arca_runtime_set_principal_id(
    runtime: *mut ArcaRuntime,
    principal_utf8_ptr: *const u8,
    principal_utf8_len: u64,
) -> ArcaStatusCode {
    with_runtime_exclusive(runtime, |runtime| {
        // SAFETY: Caller upholds slice validity for `principal_utf8_ptr` and `principal_utf8_len`.
        let principal = unsafe {
            read_optional_utf8(
                principal_utf8_ptr,
                principal_utf8_len,
                LimitKind::MetadataBytes,
            )?
        };
        runtime.set_principal_id(principal);
        Ok(())
    })
}

/// Copies the session-scoped default `ChangeMetadata.principal_id` UTF-8 bytes of `runtime` into
/// `*out_principal_utf8` under a shared read lock (`SPEC-013`, `ADR-0029` §5.2, `native-abi` 1.3).
///
/// When no default principal is configured (`None`), writes an empty [`ArcaByteBuffer`]
/// (`ptr == NULL`, `len == 0`, `owner == NULL`) and returns `ARCA_STATUS_OK`.
///
/// # Safety
/// `runtime` and `out_principal_utf8` must be valid non-null pointers.
#[no_mangle]
pub unsafe extern "C" fn arca_runtime_principal_id(
    runtime: *const ArcaRuntime,
    out_principal_utf8: *mut ArcaByteBuffer,
) -> ArcaStatusCode {
    if out_principal_utf8.is_null() {
        let detail = ArcaErrorDetail::status_only(ARCA_STATUS_NULL_POINTER);
        set_thread_error(detail);
        return ARCA_STATUS_NULL_POINTER;
    }
    // SAFETY: `out_principal_utf8` was checked non-null above; zero-initialize on entry.
    unsafe {
        *out_principal_utf8 = ArcaByteBuffer::empty();
    }
    with_runtime_shared(runtime, |runtime| {
        if let Some(principal) = runtime.principal_id().filter(|p| !p.is_empty()) {
            // SAFETY: `out_principal_utf8` was checked non-null above.
            unsafe {
                *out_principal_utf8 = ArcaByteBuffer::from_vec(principal.as_bytes().to_vec());
            }
        }
        Ok(())
    })
}

/// Sets the session-scoped default `ChangeMetadata.origin` inherited by locally authored changes
/// (`ADR-0031` Item 9, `native-abi` 1.3).
///
/// # Safety
/// `runtime` must be a valid non-null pointer to an [`ArcaRuntime`], and when
/// `origin_utf8_len > 0`, `origin_utf8_ptr` must be valid for `origin_utf8_len` bytes.
#[no_mangle]
pub unsafe extern "C" fn arca_runtime_set_origin(
    runtime: *mut ArcaRuntime,
    origin_utf8_ptr: *const u8,
    origin_utf8_len: u64,
) -> ArcaStatusCode {
    with_runtime_exclusive(runtime, |runtime| {
        // SAFETY: Caller upholds slice validity for `origin_utf8_ptr` and `origin_utf8_len`.
        let origin = unsafe {
            read_optional_utf8(origin_utf8_ptr, origin_utf8_len, LimitKind::MetadataBytes)?
        };
        runtime.set_origin(origin);
        Ok(())
    })
}

/// Copies the session-scoped default `ChangeMetadata.origin` UTF-8 bytes of `runtime` into
/// `*out_origin_utf8` under a shared read lock (`ADR-0031` Item 9, `native-abi` 1.3).
///
/// # Safety
/// `runtime` and `out_origin_utf8` must be valid non-null pointers.
#[no_mangle]
pub unsafe extern "C" fn arca_runtime_origin(
    runtime: *const ArcaRuntime,
    out_origin_utf8: *mut ArcaByteBuffer,
) -> ArcaStatusCode {
    if out_origin_utf8.is_null() {
        let detail = ArcaErrorDetail::status_only(ARCA_STATUS_NULL_POINTER);
        set_thread_error(detail);
        return ARCA_STATUS_NULL_POINTER;
    }
    // SAFETY: `out_origin_utf8` was checked non-null above; zero-initialize on entry.
    unsafe {
        *out_origin_utf8 = ArcaByteBuffer::empty();
    }
    with_runtime_shared(runtime, |runtime| {
        if let Some(origin) = runtime.origin().filter(|p| !p.is_empty()) {
            // SAFETY: `out_origin_utf8` was checked non-null above.
            unsafe {
                *out_origin_utf8 = ArcaByteBuffer::from_vec(origin.as_bytes().to_vec());
            }
        }
        Ok(())
    })
}

/// Sets the session-scoped default `arcanine.acting_for` attribution inherited by locally authored
/// changes (`ADR-0031` Item 9, `native-abi` 1.3).
///
/// # Safety
/// `runtime` must be a valid non-null pointer to an [`ArcaRuntime`], and when
/// `acting_for_utf8_len > 0`, `acting_for_utf8_ptr` must be valid for `acting_for_utf8_len` bytes.
#[no_mangle]
pub unsafe extern "C" fn arca_runtime_set_acting_for(
    runtime: *mut ArcaRuntime,
    acting_for_utf8_ptr: *const u8,
    acting_for_utf8_len: u64,
) -> ArcaStatusCode {
    with_runtime_exclusive(runtime, |runtime| {
        // SAFETY: Caller upholds slice validity for `acting_for_utf8_ptr` and `acting_for_utf8_len`.
        let acting_for = unsafe {
            read_optional_utf8(
                acting_for_utf8_ptr,
                acting_for_utf8_len,
                LimitKind::MetadataBytes,
            )?
        };
        runtime.set_acting_for(acting_for);
        Ok(())
    })
}

/// Copies the session-scoped default `arcanine.acting_for` UTF-8 bytes of `runtime` into
/// `*out_acting_for_utf8` under a shared read lock (`ADR-0031` Item 9, `native-abi` 1.3).
///
/// # Safety
/// `runtime` and `out_acting_for_utf8` must be valid non-null pointers.
#[no_mangle]
pub unsafe extern "C" fn arca_runtime_acting_for(
    runtime: *const ArcaRuntime,
    out_acting_for_utf8: *mut ArcaByteBuffer,
) -> ArcaStatusCode {
    if out_acting_for_utf8.is_null() {
        let detail = ArcaErrorDetail::status_only(ARCA_STATUS_NULL_POINTER);
        set_thread_error(detail);
        return ARCA_STATUS_NULL_POINTER;
    }
    // SAFETY: `out_acting_for_utf8` was checked non-null above; zero-initialize on entry.
    unsafe {
        *out_acting_for_utf8 = ArcaByteBuffer::empty();
    }
    with_runtime_shared(runtime, |runtime| {
        if let Some(acting_for) = runtime.acting_for().filter(|p| !p.is_empty()) {
            // SAFETY: `out_acting_for_utf8` was checked non-null above.
            unsafe {
                *out_acting_for_utf8 = ArcaByteBuffer::from_vec(acting_for.as_bytes().to_vec());
            }
        }
        Ok(())
    })
}

/// Atomically tombstones `component_id` and every currently attached descendant, splitting cleanly
/// across atomic chained `ChangeRecord`s (`arcanine.atomic-group.v1`) when the subtree exceeds
/// single-change limits (`> 4,096` live components / `> 512 KiB`), without computing a canonical
/// `KernelStateHash` (`ADR-0029` Item 10, `native-abi` 1.3).
///
/// # Safety
/// `runtime` and `out_result` must be valid non-null pointers.
#[no_mangle]
pub unsafe extern "C" fn arca_runtime_tombstone_subtree_chunked_deferred_hash(
    runtime: *mut ArcaRuntime,
    component_id: ArcaId16,
    undoable: u8,
    out_result: *mut ArcaChunkedCommitResult,
) -> ArcaStatusCode {
    if out_result.is_null() {
        let detail = ArcaErrorDetail::status_only(ARCA_STATUS_NULL_POINTER);
        set_thread_error(detail);
        return ARCA_STATUS_NULL_POINTER;
    }
    // SAFETY: `out_result` was checked non-null above; zero-initialize on entry.
    unsafe {
        *out_result = ArcaChunkedCommitResult::default();
    }
    with_runtime_exclusive(runtime, |runtime| {
        let undoable_bool = decode_boolean_u8(undoable)?;
        let metadata = TransactionMetadata {
            undoable: undoable_bool,
            ..TransactionMetadata::default()
        };
        let result = runtime
            .tombstone_subtree_chunked_deferred_hash(
                metadata,
                ComponentId::from_bytes(component_id.bytes),
            )
            .map_err(|err| runtime_error_to_detail(runtime, &err))?;
        let abi_result = deferred_chunked_commit_result_to_abi(result)?;
        // SAFETY: `out_result` was checked non-null above.
        unsafe {
            *out_result = abi_result;
        }
        Ok(())
    })
}

/// Unconditionally measures exact canonical `SnapshotValues` and `SnapshotBytes` under the
/// exclusive write lock and exports the exact canonical `budget-report-view` CBOR bytes into
/// `*out_report_cbor` (`ADR-0029` Item 10, `native-abi` 1.3).
///
/// # Safety
/// `runtime` and `out_report_cbor` must be valid non-null pointers.
#[no_mangle]
pub unsafe extern "C" fn arca_runtime_exact_budget_report(
    runtime: *mut ArcaRuntime,
    out_report_cbor: *mut ArcaByteBuffer,
) -> ArcaStatusCode {
    if out_report_cbor.is_null() {
        let detail = ArcaErrorDetail::status_only(ARCA_STATUS_NULL_POINTER);
        set_thread_error(detail);
        return ARCA_STATUS_NULL_POINTER;
    }
    // SAFETY: `out_report_cbor` was checked non-null above; zero-initialize on entry.
    unsafe {
        *out_report_cbor = ArcaByteBuffer::empty();
    }
    with_runtime_exclusive(runtime, |runtime| {
        let _ = runtime
            .exact_budget_report()
            .map_err(|err| runtime_error_to_detail(runtime, &err))?;
        let bytes = runtime.budget_report_cbor();
        // SAFETY: `out_report_cbor` was checked non-null above.
        unsafe {
            *out_report_cbor = ArcaByteBuffer::from_vec(bytes);
        }
        Ok(())
    })
}

/// Frees all buffers inside an [`ArcaDeferredCommitResult`] and zeroes the struct in place.
/// Idempotent on repeated calls or null.
///
/// # Safety
/// `result` must be null or point to a valid [`ArcaDeferredCommitResult`].
#[no_mangle]
pub unsafe extern "C" fn arca_deferred_commit_result_free(result: *mut ArcaDeferredCommitResult) {
    if result.is_null() {
        return;
    }
    // SAFETY: `result` is non-null; free all owned buffers and zero the struct.
    unsafe {
        arca_buffer_free(ptr::addr_of_mut!((*result).outbound_change));
        arca_buffer_free(ptr::addr_of_mut!((*result).patch_list_cbor));
        arca_buffer_free(ptr::addr_of_mut!((*result).created_cbor));
        *result = ArcaDeferredCommitResult::default();
    }
}

/// Frees all buffers inside an [`ArcaDeferredApplyResult`] and zeroes the struct in place.
/// Idempotent on repeated calls or null.
///
/// # Safety
/// `result` must be null or point to a valid [`ArcaDeferredApplyResult`].
#[no_mangle]
pub unsafe extern "C" fn arca_deferred_apply_result_free(result: *mut ArcaDeferredApplyResult) {
    if result.is_null() {
        return;
    }
    // SAFETY: `result` is non-null; free `patch_list_cbor` and zero the struct.
    unsafe {
        arca_buffer_free(ptr::addr_of_mut!((*result).patch_list_cbor));
        *result = ArcaDeferredApplyResult::default();
    }
}

/// Frees all buffers inside an [`ArcaChunkedCommitResult`] and zeroes the struct in place.
/// Idempotent on repeated calls or null.
///
/// # Safety
/// `result` must be null or point to a valid [`ArcaChunkedCommitResult`].
#[no_mangle]
pub unsafe extern "C" fn arca_chunked_commit_result_free(result: *mut ArcaChunkedCommitResult) {
    if result.is_null() {
        return;
    }
    // SAFETY: `result` is non-null; free all four owned buffers and zero the struct.
    unsafe {
        arca_buffer_free(ptr::addr_of_mut!((*result).change_ids_cbor));
        arca_buffer_free(ptr::addr_of_mut!((*result).changes_cbor));
        arca_buffer_free(ptr::addr_of_mut!((*result).created_cbor));
        arca_buffer_free(ptr::addr_of_mut!((*result).patches_cbor));
        *result = ArcaChunkedCommitResult::default();
    }
}

/// Frees all buffers inside an [`ArcaUndoToMarkResult`] and zeroes the struct in place.
/// Idempotent on repeated calls or null.
///
/// # Safety
/// `result` must be null or point to a valid [`ArcaUndoToMarkResult`].
#[no_mangle]
pub unsafe extern "C" fn arca_undo_to_mark_result_free(result: *mut ArcaUndoToMarkResult) {
    if result.is_null() {
        return;
    }
    // SAFETY: `result` is non-null; free all three owned buffers and zero the struct.
    unsafe {
        arca_buffer_free(ptr::addr_of_mut!((*result).change_ids_cbor));
        arca_buffer_free(ptr::addr_of_mut!((*result).changes_cbor));
        arca_buffer_free(ptr::addr_of_mut!((*result).patches_cbor));
        *result = ArcaUndoToMarkResult::default();
    }
}

#[cfg(test)]
mod tests {
    use std::ffi::CStr;
    use std::mem::{align_of, offset_of, size_of};
    use std::sync::{Arc, Barrier};
    use std::thread;
    use std::time::Duration;

    use std::collections::BTreeSet;

    use collab_codec::{decode_canonical, CborValue};
    use collab_conformance::{
        actor, build_populated_golden_document, hex_to_bytes, populated_text_id, snapshot_golden,
    };
    use collab_snapshot::kernel::ComponentRegistry;
    use collab_types::Utf16Range;
    use serde_json::Value;

    use super::*;

    const NATIVE_ABI_MANIFEST: &str = include_str!("../../../../schemas/native-abi-v1.json");
    const CONTRACT_VERSIONS: &str = include_str!("../../../../schemas/contract-versions.json");
    const CONTRACT_REJECTIONS: &str =
        include_str!("../../../../tests/conformance/vectors/contract-rejections.json");
    const BLOCK_KERNEL_GOLDENS: &str =
        include_str!("../../../../tests/conformance/vectors/block-kernel-v4-goldens.json");

    fn id_from_slice(bytes: &[u8]) -> ArcaId16 {
        let mut out = [0u8; 16];
        out.copy_from_slice(bytes);
        ArcaId16 { bytes: out }
    }

    /// The root text that the first operation of the first change of `actor` derives (ADR-0022
    /// decision 2.3): a host that puts `CreateRootText` first in that change may name it in the same
    /// change (rule I4).
    fn first_root_text_of(actor: ArcaId16) -> ArcaId16 {
        id_from_slice(
            collab_history::root_text_id_for_create(
                collab_types::OperationId::new(
                    collab_types::ActorId::from_bytes(actor.bytes),
                    1,
                    0,
                )
                .unwrap(),
            )
            .unwrap()
            .as_bytes(),
        )
    }

    /// Commits `[CreateRootText, InsertText { text_id, 0, text }]` as one change through the host
    /// command entry (the insert is left out when `text` is empty).
    unsafe fn transact_root_text(
        rt: *mut ArcaRuntime,
        text_id: ArcaId16,
        text: &str,
        out: &mut ArcaCommitResult,
    ) -> ArcaStatusCode {
        let mut commands = vec![Command::CreateRootText];
        if !text.is_empty() {
            commands.push(Command::InsertText {
                text_id: TextId::from_bytes(text_id.bytes),
                scalar_index: 0,
                text: text.to_string(),
            });
        }
        let bytes = match commands.as_slice() {
            [single] => collab_history::encode_host_step(single).unwrap(),
            many => collab_history::encode_host_transaction(many).unwrap(),
        };
        unsafe {
            arca_runtime_transact_host_command(rt, 1, bytes.as_ptr(), bytes.len() as u64, out)
        }
    }

    /// Creates one root text through the host command entry point (ADR-0022 decision 2.3, RT1) and
    /// returns the identity that the created list reports: a host never chooses a text identity.
    unsafe fn create_root_text(runtime: *mut ArcaRuntime) -> ArcaId16 {
        let command = collab_history::encode_host_step(&Command::CreateRootText).unwrap();
        let mut result = ArcaCommitResult::default();
        assert_eq!(
            arca_runtime_transact_host_command(
                runtime,
                1,
                command.as_ptr(),
                command.len() as u64,
                &mut result
            ),
            ARCA_STATUS_OK
        );
        let created =
            collab_history::decode_created_identities(buffer_as_slice(&result.created_cbor))
                .unwrap();
        arca_commit_result_free(&mut result);
        match created.as_slice() {
            [collab_types::CreatedIdentity::RootText(text_id)] => id_from_slice(text_id.as_bytes()),
            other => panic!("a root text creation reports one root text, got {other:?}"),
        }
    }

    fn parse_json(text: &str) -> Value {
        serde_json::from_str(text).expect("repository JSON fixtures must parse")
    }

    /// Finds the entry of `root[list]` whose `id` is `id`.
    fn json_case<'a>(root: &'a Value, list: &str, id: &str) -> &'a Value {
        root[list]
            .as_array()
            .unwrap_or_else(|| panic!("{list} must be an array"))
            .iter()
            .find(|case| case["id"].as_str() == Some(id))
            .unwrap_or_else(|| panic!("missing {list} entry {id}"))
    }

    /// ADR-0019 version mask over every version listed in `versions`.
    fn json_version_mask(versions: &Value) -> u32 {
        versions
            .as_array()
            .expect("version list")
            .iter()
            .map(|version| {
                let version = u16::try_from(version.as_u64().expect("numeric version")).unwrap();
                version_mask(version)
            })
            .fold(0, |mask, bit| mask | bit)
    }

    /// Names of the `arca_*` functions declared in the C header, i.e. every
    /// lowercase `arca_` identifier immediately followed by `(`.
    fn header_function_names(header: &str) -> BTreeSet<String> {
        let bytes = header.as_bytes();
        let mut names = BTreeSet::new();
        let mut index = 0;
        while let Some(offset) = header[index..].find("arca_") {
            let start = index + offset;
            let preceded_by_ident =
                start > 0 && (bytes[start - 1].is_ascii_alphanumeric() || bytes[start - 1] == b'_');
            let mut end = start;
            while end < bytes.len()
                && (bytes[end].is_ascii_lowercase()
                    || bytes[end].is_ascii_digit()
                    || bytes[end] == b'_')
            {
                end += 1;
            }
            if !preceded_by_ident && bytes.get(end) == Some(&b'(') {
                names.insert(header[start..end].to_string());
            }
            index = end.max(start + 1);
        }
        names
    }

    unsafe fn cstr_to_str<'a>(ptr: *const c_char) -> &'a str {
        assert!(!ptr.is_null());
        unsafe { CStr::from_ptr(ptr) }.to_str().unwrap()
    }

    #[test]
    fn abi_v1_struct_sizes_alignments_and_offsets_are_exact() {
        assert_eq!(size_of::<ArcaId16>(), 16);
        assert_eq!(align_of::<ArcaId16>(), 1);
        assert_eq!(offset_of!(ArcaId16, bytes), 0);

        assert_eq!(size_of::<ArcaHash32>(), 32);
        assert_eq!(align_of::<ArcaHash32>(), 1);
        assert_eq!(offset_of!(ArcaHash32, bytes), 0);

        assert_eq!(size_of::<ArcaAbiVersion>(), 4);
        assert_eq!(align_of::<ArcaAbiVersion>(), 2);
        assert_eq!(offset_of!(ArcaAbiVersion, major), 0);
        assert_eq!(offset_of!(ArcaAbiVersion, minor), 2);

        assert_eq!(size_of::<ArcaAbiCapabilities>(), 40);
        assert_eq!(align_of::<ArcaAbiCapabilities>(), 4);
        assert_eq!(offset_of!(ArcaAbiCapabilities, abi_version), 0);
        assert_eq!(
            offset_of!(ArcaAbiCapabilities, default_change_body_version),
            4
        );
        assert_eq!(
            offset_of!(ArcaAbiCapabilities, default_canonical_state_epoch),
            6
        );
        assert_eq!(
            offset_of!(ArcaAbiCapabilities, default_snapshot_format_version),
            8
        );
        assert_eq!(
            offset_of!(ArcaAbiCapabilities, default_protocol_version),
            10
        );
        assert_eq!(offset_of!(ArcaAbiCapabilities, patch_format_version), 12);
        assert_eq!(offset_of!(ArcaAbiCapabilities, text_anchor_version), 14);
        assert_eq!(
            offset_of!(ArcaAbiCapabilities, supported_change_body_mask),
            16
        );
        assert_eq!(
            offset_of!(ArcaAbiCapabilities, supported_state_epoch_mask),
            20
        );
        assert_eq!(
            offset_of!(ArcaAbiCapabilities, supported_snapshot_version_mask),
            24
        );
        assert_eq!(
            offset_of!(ArcaAbiCapabilities, supported_protocol_version_mask),
            28
        );
        assert_eq!(offset_of!(ArcaAbiCapabilities, capability_flags), 32);
        assert_eq!(offset_of!(ArcaAbiCapabilities, reserved), 36);

        assert_eq!(size_of::<ArcaErrorDetail>(), 32);
        assert_eq!(align_of::<ArcaErrorDetail>(), 8);
        assert_eq!(offset_of!(ArcaErrorDetail, status), 0);
        assert_eq!(offset_of!(ArcaErrorDetail, subcode), 4);
        assert_eq!(offset_of!(ArcaErrorDetail, primary_value), 8);
        assert_eq!(offset_of!(ArcaErrorDetail, secondary_value), 16);
        assert_eq!(offset_of!(ArcaErrorDetail, reserved), 24);

        // RM4.5 R5: the fields that only the removed component kinds read (subtag_u32, int_value,
        // fields_ptr, fields_len) and the ArcaDatasetField struct are gone. RM4.5 F2: the comment
        // identifier that kind 5 carried and the runtime ignored is gone too, so kind 5 reads its
        // text identifier from primary_id like kinds 1 to 4 and secondary_id has no reader; the
        // struct is 112 bytes (four bytes of padding follow primary_id).
        assert_eq!(size_of::<ArcaCommand>(), 112);
        assert_eq!(align_of::<ArcaCommand>(), 8);
        assert_eq!(offset_of!(ArcaCommand, kind), 0);
        assert_eq!(offset_of!(ArcaCommand, tag_u32), 4);
        assert_eq!(offset_of!(ArcaCommand, reserved_u32), 8);
        assert_eq!(offset_of!(ArcaCommand, primary_id), 12);
        assert_eq!(offset_of!(ArcaCommand, start_index), 32);
        assert_eq!(offset_of!(ArcaCommand, end_index), 40);
        assert_eq!(offset_of!(ArcaCommand, str1_ptr), 48);
        assert_eq!(offset_of!(ArcaCommand, str1_len), 56);
        assert_eq!(offset_of!(ArcaCommand, str2_ptr), 64);
        assert_eq!(offset_of!(ArcaCommand, str2_len), 72);
        assert_eq!(offset_of!(ArcaCommand, str3_ptr), 80);
        assert_eq!(offset_of!(ArcaCommand, str3_len), 88);
        assert_eq!(offset_of!(ArcaCommand, bytes_ptr), 96);
        assert_eq!(offset_of!(ArcaCommand, bytes_len), 104);

        // RM4.5 F2: the layout record that a host verifies on first use.
        assert_eq!(size_of::<ArcaAbiLayout>(), 8);
        assert_eq!(align_of::<ArcaAbiLayout>(), 4);
        assert_eq!(offset_of!(ArcaAbiLayout, command_size), 0);
        assert_eq!(offset_of!(ArcaAbiLayout, commit_result_size), 4);

        assert_eq!(size_of::<ArcaByteBuffer>(), 24);
        assert_eq!(align_of::<ArcaByteBuffer>(), 8);
        assert_eq!(offset_of!(ArcaByteBuffer, ptr), 0);
        assert_eq!(offset_of!(ArcaByteBuffer, len), 8);
        assert_eq!(offset_of!(ArcaByteBuffer, owner), 16);

        assert_eq!(size_of::<ArcaCommitResult>(), 144);
        assert_eq!(align_of::<ArcaCommitResult>(), 8);
        assert_eq!(offset_of!(ArcaCommitResult, change_id), 0);
        assert_eq!(offset_of!(ArcaCommitResult, state_hash), 32);
        assert_eq!(offset_of!(ArcaCommitResult, patch_format_version), 64);
        assert_eq!(offset_of!(ArcaCommitResult, reserved_u16), 66);
        assert_eq!(offset_of!(ArcaCommitResult, outbound_change), 72);
        assert_eq!(offset_of!(ArcaCommitResult, patch_list_cbor), 96);
        assert_eq!(offset_of!(ArcaCommitResult, created_cbor), 120);

        assert_eq!(size_of::<ArcaApplyResult>(), 80);
        assert_eq!(align_of::<ArcaApplyResult>(), 8);
        assert_eq!(offset_of!(ArcaApplyResult, accepted_changes), 0);
        assert_eq!(offset_of!(ArcaApplyResult, pending_changes), 8);
        assert_eq!(offset_of!(ArcaApplyResult, state_hash), 16);
        assert_eq!(offset_of!(ArcaApplyResult, patch_format_version), 48);
        assert_eq!(offset_of!(ArcaApplyResult, reserved_u16), 50);
        assert_eq!(offset_of!(ArcaApplyResult, patch_list_cbor), 56);

        assert_eq!(size_of::<ArcaSnapshotArtifact>(), 120);
        assert_eq!(align_of::<ArcaSnapshotArtifact>(), 8);
        assert_eq!(offset_of!(ArcaSnapshotArtifact, snapshot_format_version), 0);
        assert_eq!(offset_of!(ArcaSnapshotArtifact, canonical_state_epoch), 2);
        assert_eq!(offset_of!(ArcaSnapshotArtifact, reserved_u32), 4);
        assert_eq!(offset_of!(ArcaSnapshotArtifact, snapshot_blob_bytes), 8);
        assert_eq!(offset_of!(ArcaSnapshotArtifact, snapshot_blob_hash), 32);
        assert_eq!(offset_of!(ArcaSnapshotArtifact, canonical_state_bytes), 64);
        assert_eq!(offset_of!(ArcaSnapshotArtifact, kernel_state_hash), 88);

        assert_eq!(size_of::<ArcaByteSlice>(), 16);
        assert_eq!(align_of::<ArcaByteSlice>(), 8);
        assert_eq!(offset_of!(ArcaByteSlice, ptr), 0);
        assert_eq!(offset_of!(ArcaByteSlice, len), 8);

        assert_eq!(size_of::<ArcaProjectionCursor>(), 24);
        assert_eq!(align_of::<ArcaProjectionCursor>(), 8);
        assert_eq!(offset_of!(ArcaProjectionCursor, instance_id), 0);
        assert_eq!(offset_of!(ArcaProjectionCursor, revision), 16);

        assert_eq!(size_of::<ArcaDeferredCommitResult>(), 112);
        assert_eq!(align_of::<ArcaDeferredCommitResult>(), 8);
        assert_eq!(offset_of!(ArcaDeferredCommitResult, change_id), 0);
        assert_eq!(
            offset_of!(ArcaDeferredCommitResult, patch_format_version),
            32
        );
        assert_eq!(offset_of!(ArcaDeferredCommitResult, reserved_u16), 34);
        assert_eq!(offset_of!(ArcaDeferredCommitResult, outbound_change), 40);
        assert_eq!(offset_of!(ArcaDeferredCommitResult, patch_list_cbor), 64);
        assert_eq!(offset_of!(ArcaDeferredCommitResult, created_cbor), 88);

        assert_eq!(size_of::<ArcaDeferredApplyResult>(), 48);
        assert_eq!(align_of::<ArcaDeferredApplyResult>(), 8);
        assert_eq!(offset_of!(ArcaDeferredApplyResult, accepted_changes), 0);
        assert_eq!(offset_of!(ArcaDeferredApplyResult, pending_changes), 8);
        assert_eq!(
            offset_of!(ArcaDeferredApplyResult, patch_format_version),
            16
        );
        assert_eq!(offset_of!(ArcaDeferredApplyResult, reserved_u16), 18);
        assert_eq!(offset_of!(ArcaDeferredApplyResult, patch_list_cbor), 24);

        assert_eq!(size_of::<ArcaChunkedCommitResult>(), 152);
        assert_eq!(align_of::<ArcaChunkedCommitResult>(), 8);
        assert_eq!(offset_of!(ArcaChunkedCommitResult, group_id), 0);
        assert_eq!(offset_of!(ArcaChunkedCommitResult, change_ids_cbor), 16);
        assert_eq!(offset_of!(ArcaChunkedCommitResult, changes_cbor), 40);
        assert_eq!(offset_of!(ArcaChunkedCommitResult, created_cbor), 64);
        assert_eq!(offset_of!(ArcaChunkedCommitResult, patches_cbor), 88);
        assert_eq!(
            offset_of!(ArcaChunkedCommitResult, patch_format_version),
            112
        );
        assert_eq!(offset_of!(ArcaChunkedCommitResult, has_state_hash), 114);
        assert_eq!(offset_of!(ArcaChunkedCommitResult, _reserved), 115);
        assert_eq!(offset_of!(ArcaChunkedCommitResult, state_hash), 120);

        assert_eq!(size_of::<ArcaUndoToMarkResult>(), 136);
        assert_eq!(align_of::<ArcaUndoToMarkResult>(), 8);
        assert_eq!(offset_of!(ArcaUndoToMarkResult, mark_id), 0);
        assert_eq!(offset_of!(ArcaUndoToMarkResult, undo_depth), 8);
        assert_eq!(offset_of!(ArcaUndoToMarkResult, redo_depth), 16);
        assert_eq!(offset_of!(ArcaUndoToMarkResult, change_ids_cbor), 24);
        assert_eq!(offset_of!(ArcaUndoToMarkResult, changes_cbor), 48);
        assert_eq!(offset_of!(ArcaUndoToMarkResult, patches_cbor), 72);
        assert_eq!(offset_of!(ArcaUndoToMarkResult, patch_format_version), 96);
        assert_eq!(offset_of!(ArcaUndoToMarkResult, can_undo), 98);
        assert_eq!(offset_of!(ArcaUndoToMarkResult, can_redo), 99);
        assert_eq!(offset_of!(ArcaUndoToMarkResult, has_state_hash), 100);
        assert_eq!(offset_of!(ArcaUndoToMarkResult, _reserved), 101);
        assert_eq!(offset_of!(ArcaUndoToMarkResult, state_hash), 104);

        assert_eq!(ARCA_PATCH_BATCH_VERSION_V1, 1);
        assert_eq!(ARCA_BATCH_DISPOSITION_IGNORED_OLD, 0);
        assert_eq!(ARCA_BATCH_DISPOSITION_APPLY, 1);
    }

    #[test]
    fn status_message_and_name_are_total_over_arbitrary_u32() {
        let known = [
            (ARCA_STATUS_OK, "Ok", "ok"),
            (ARCA_STATUS_NULL_POINTER, "NullPointer", "null pointer"),
            (ARCA_STATUS_INVALID_ID, "InvalidId", "invalid id"),
            (ARCA_STATUS_INVALID_UTF8, "InvalidUtf8", "invalid utf-8"),
            (ARCA_STATUS_RUNTIME_ERROR, "RuntimeError", "runtime error"),
            (
                ARCA_STATUS_INVALID_ARGUMENT,
                "InvalidArgument",
                "invalid argument",
            ),
            (
                ARCA_STATUS_INVALID_RANGE,
                "InvalidRange",
                "invalid range or unknown target",
            ),
            (
                ARCA_STATUS_INVALID_ANCHOR,
                "InvalidAnchor",
                "invalid anchor",
            ),
            (
                ARCA_STATUS_PENDING_DEPENDENCIES,
                "PendingDependencies",
                "pending dependencies",
            ),
            (
                ARCA_STATUS_UNSUPPORTED_UNDO,
                "UnsupportedUndo",
                "unsupported undo",
            ),
            (
                ARCA_STATUS_STALE_TRANSACTION,
                "StaleTransaction",
                "stale transaction",
            ),
            (
                ARCA_STATUS_UNKNOWN_TRANSACTION,
                "UnknownTransaction",
                "unknown transaction",
            ),
            (
                ARCA_STATUS_EMPTY_TRANSACTION,
                "EmptyTransaction",
                "empty transaction",
            ),
            (
                ARCA_STATUS_LIMIT_EXCEEDED,
                "LimitExceeded",
                "limit exceeded",
            ),
            (
                ARCA_STATUS_ALLOCATION_FAILED,
                "AllocationFailed",
                "allocation failed",
            ),
            (
                ARCA_STATUS_UNSUPPORTED_ARTIFACT_VERSION,
                "UnsupportedArtifactVersion",
                "unsupported artifact version",
            ),
            (
                ARCA_STATUS_INVALID_SNAPSHOT,
                "InvalidSnapshot",
                "invalid snapshot",
            ),
            (ARCA_STATUS_CODEC_ERROR, "CodecError", "codec error"),
            (
                ARCA_STATUS_STRUCTURAL_ERROR,
                "StructuralError",
                "structural error",
            ),
            (
                ARCA_STATUS_REVISION_MISMATCH,
                "RevisionMismatch",
                "revision mismatch",
            ),
            (
                ARCA_STATUS_ACTOR_EXHAUSTED,
                "ActorExhausted",
                "actor sequence or revision exhausted",
            ),
            (
                ARCA_STATUS_COMPONENT_KERNEL_ERROR,
                "ComponentKernelError",
                "component kernel error",
            ),
            (
                ARCA_STATUS_INVALID_COMPONENT_PLACEMENT,
                "InvalidComponentPlacement",
                "invalid component placement",
            ),
            (
                ARCA_STATUS_COMPONENT_TOMBSTONED,
                "ComponentTombstoned",
                "component tombstoned",
            ),
            (
                ARCA_STATUS_AUTHORING_RECONCILIATION_REQUIRED,
                "AuthoringReconciliationRequired",
                "authoring reconciliation required",
            ),
            (
                ARCA_STATUS_HANDLE_BUSY,
                "HandleBusy",
                "runtime handle is busy",
            ),
            (
                ARCA_STATUS_HANDLE_POISONED,
                "HandlePoisoned",
                "runtime handle is poisoned",
            ),
            (ARCA_STATUS_PANIC, "Panic", "panic across ffi boundary"),
        ];
        for (code, expected_name, expected_msg) in known {
            unsafe {
                assert_eq!(cstr_to_str(arca_status_code_name(code)), expected_name);
                assert_eq!(cstr_to_str(arca_status_message(code)), expected_msg);
            }
        }

        // The manifest's status table is exactly the Rust table.
        let manifest = parse_json(NATIVE_ABI_MANIFEST);
        let manifest_codes: Vec<(u32, String, String)> = manifest["status_codes"]
            .as_array()
            .expect("manifest status_codes")
            .iter()
            .map(|entry| {
                (
                    u32::try_from(entry["code"].as_u64().unwrap()).unwrap(),
                    entry["name"].as_str().unwrap().to_string(),
                    entry["message"].as_str().unwrap().to_string(),
                )
            })
            .collect();
        let rust_codes: Vec<(u32, String, String)> = known
            .iter()
            .map(|(code, name, msg)| (*code, name.to_string(), msg.to_string()))
            .collect();
        assert_eq!(manifest_codes, rust_codes);
        assert_eq!(
            manifest["unknown_status_fallbacks"]["name"].as_str(),
            Some("UnknownStatus")
        );
        assert_eq!(
            manifest["unknown_status_fallbacks"]["message"].as_str(),
            Some("unknown status code")
        );

        // Every unassigned code, including gaps inside the assigned range,
        // falls back to the unknown name and message.
        let assigned: BTreeSet<u32> = known.iter().map(|(code, _, _)| *code).collect();
        let unassigned = (0u32..=1024)
            .filter(|code| !assigned.contains(code))
            .chain([0x7fff_ffff, u32::MAX]);
        for unknown in unassigned {
            unsafe {
                assert_eq!(cstr_to_str(arca_status_code_name(unknown)), "UnknownStatus");
                assert_eq!(
                    cstr_to_str(arca_status_message(unknown)),
                    "unknown status code"
                );
            }
        }
    }

    /// RM7a: native-abi 1.2 exposes the `DocumentRuntime` session undo stack (RM4.12). Text
    /// insertion, deletion, and mark entries undo and redo through `arca_runtime_undo` and
    /// `arca_runtime_redo` to exactly the state hashes and outbound changes of a reference runtime
    /// that runs the same session; invalid output pointers fail before the stack moves; an empty
    /// stack reports `performed == 0` with a zeroed result; and `arca_runtime_close_undo_group`
    /// separates typing that would otherwise coalesce into one entry.
    #[test]
    fn session_undo_redo_replays_the_runtime_undo_stack_over_the_c_abi() {
        fn flags(rt: *const ArcaRuntime) -> (u8, u8) {
            let mut can_undo = 7u8;
            let mut can_redo = 7u8;
            assert_eq!(
                unsafe { arca_runtime_can_undo(rt, &mut can_undo) },
                ARCA_STATUS_OK
            );
            assert_eq!(
                unsafe { arca_runtime_can_redo(rt, &mut can_redo) },
                ARCA_STATUS_OK
            );
            (can_undo, can_redo)
        }
        fn visible(rt: *const ArcaRuntime, text: ArcaId16) -> String {
            let mut buf = ArcaByteBuffer::default();
            assert_eq!(
                unsafe { arca_runtime_visible_text(rt, text, &mut buf) },
                ARCA_STATUS_OK
            );
            let out = String::from_utf8(unsafe { buffer_as_slice(&buf) }.to_vec()).unwrap();
            unsafe { arca_buffer_free(&mut buf) };
            out
        }
        fn assert_matches_reference(result: &ArcaCommitResult, expected: &CommitResult) {
            assert_eq!(result.change_id.bytes, *expected.change_id.as_bytes());
            assert_eq!(result.state_hash.bytes, *expected.state_hash.as_bytes());
            assert_eq!(result.patch_format_version, ARCA_PATCH_FORMAT_VERSION_V1);
            assert_eq!(
                unsafe { buffer_as_slice(&result.outbound_change) },
                expected.outbound_change.as_slice()
            );
            assert_eq!(
                unsafe { buffer_as_slice(&result.patch_list_cbor) },
                Patch::encode_list_v1(&expected.patches).unwrap().as_slice()
            );
        }
        type Step = unsafe extern "C" fn(*mut ArcaRuntime, *mut u8, *mut ArcaCommitResult) -> u32;
        fn replay(
            rt: *mut ArcaRuntime,
            step: Step,
            reference: &mut DocumentRuntime,
            redo: bool,
        ) -> bool {
            let mut performed = 9u8;
            let mut result = ArcaCommitResult::default();
            assert_eq!(
                unsafe { step(rt, &mut performed, &mut result) },
                ARCA_STATUS_OK
            );
            let expected = if redo {
                reference.redo().unwrap()
            } else {
                reference.undo().unwrap()
            };
            match expected {
                Some(expected) => {
                    assert_eq!(performed, 1);
                    assert_matches_reference(&result, &expected);
                }
                None => {
                    assert_eq!(performed, 0);
                    assert_eq!(result.change_id.bytes, [0u8; 32]);
                    assert_eq!(result.state_hash.bytes, [0u8; 32]);
                    assert_eq!(result.patch_format_version, 0);
                    assert!(result.outbound_change.ptr.is_null());
                    assert!(result.outbound_change.owner.is_null());
                    assert!(result.patch_list_cbor.owner.is_null());
                    assert!(result.created_cbor.owner.is_null());
                }
            }
            unsafe { arca_commit_result_free(&mut result) };
            performed == 1
        }

        let document_core = DocumentId::default();
        let scope_core = ScopeId::default();
        let actor_core = actor("0000000000000000000000000000000a");
        let text_core = collab_history::root_text_id_for_create(
            collab_types::OperationId::new(actor_core, 1, 0).unwrap(),
        )
        .unwrap();
        let text = id_from_slice(text_core.as_bytes());
        let mut reference = DocumentRuntime::new(document_core, scope_core, actor_core);
        let mut rt = ptr::null_mut();
        assert_eq!(
            unsafe {
                arca_runtime_new(
                    id_from_slice(document_core.as_bytes()),
                    id_from_slice(scope_core.as_bytes()),
                    id_from_slice(actor_core.as_bytes()),
                    &mut rt,
                )
            },
            ARCA_STATUS_OK
        );

        // A fresh runtime has nothing to undo or redo, and an empty undo reports performed 0.
        assert_eq!(flags(rt), (0, 0));
        assert!(!replay(rt, arca_runtime_undo, &mut reference, false));
        assert!(!replay(rt, arca_runtime_redo, &mut reference, true));

        // Forward session: create + "hello", " world", delete "hello ", bold "world".
        let mut commit = ArcaCommitResult::default();
        assert_eq!(
            unsafe { transact_root_text(rt, text, "hello", &mut commit) },
            ARCA_STATUS_OK
        );
        unsafe { arca_commit_result_free(&mut commit) };
        reference
            .transact(
                TransactionMetadata::default(),
                &[
                    Command::CreateRootText,
                    Command::InsertText {
                        text_id: text_core,
                        scalar_index: 0,
                        text: "hello".into(),
                    },
                ],
            )
            .unwrap();
        assert_eq!(unsafe { arca_runtime_close_undo_group(rt) }, ARCA_STATUS_OK);
        reference.close_undo_group();

        let world = " world";
        assert_eq!(
            unsafe {
                arca_runtime_insert_text(
                    rt,
                    text,
                    5,
                    world.as_ptr(),
                    world.len() as u64,
                    &mut commit,
                )
            },
            ARCA_STATUS_OK
        );
        unsafe { arca_commit_result_free(&mut commit) };
        reference
            .transact(
                TransactionMetadata::default(),
                &[Command::InsertText {
                    text_id: text_core,
                    scalar_index: 5,
                    text: world.into(),
                }],
            )
            .unwrap();
        assert_eq!(unsafe { arca_runtime_close_undo_group(rt) }, ARCA_STATUS_OK);
        reference.close_undo_group();

        assert_eq!(
            unsafe { arca_runtime_delete_text(rt, text, 0, 6, &mut commit) },
            ARCA_STATUS_OK
        );
        unsafe { arca_commit_result_free(&mut commit) };
        reference
            .transact(
                TransactionMetadata::default(),
                &[Command::DeleteText {
                    text_id: text_core,
                    start_scalar: 0,
                    end_scalar: 6,
                }],
            )
            .unwrap();
        assert_eq!(unsafe { arca_runtime_close_undo_group(rt) }, ARCA_STATUS_OK);
        reference.close_undo_group();

        let key = "core.bold";
        let value = [0xf5u8];
        assert_eq!(
            unsafe {
                arca_runtime_set_mark(
                    rt,
                    text,
                    0,
                    5,
                    key.as_ptr(),
                    key.len() as u64,
                    value.as_ptr(),
                    value.len() as u64,
                    ARCA_MARK_BOUNDARY_EXPANDING,
                    &mut commit,
                )
            },
            ARCA_STATUS_OK
        );
        unsafe { arca_commit_result_free(&mut commit) };
        reference
            .transact(
                TransactionMetadata::default(),
                &[Command::SetMark {
                    text_id: text_core,
                    start_scalar: 0,
                    end_scalar: 5,
                    key: key.into(),
                    value: CanonicalValue::Bool(true),
                    boundary_mode: MarkBoundaryMode::Expanding,
                }],
            )
            .unwrap();
        assert_eq!(visible(rt, text), "world");
        assert_eq!(flags(rt), (1, 0));

        // Invalid output pointers fail before the undo stack moves.
        let mut performed = 0u8;
        let mut result = ArcaCommitResult::default();
        assert_eq!(
            unsafe { arca_runtime_undo(rt, ptr::null_mut(), &mut result) },
            ARCA_STATUS_NULL_POINTER
        );
        assert_eq!(
            unsafe { arca_runtime_undo(rt, &mut performed, ptr::null_mut()) },
            ARCA_STATUS_NULL_POINTER
        );
        assert_eq!(
            unsafe { arca_runtime_redo(rt, ptr::null_mut(), &mut result) },
            ARCA_STATUS_NULL_POINTER
        );
        assert_eq!(
            unsafe { arca_runtime_undo(ptr::null_mut(), &mut performed, &mut result) },
            ARCA_STATUS_NULL_POINTER
        );
        let mut null_flag = 0u8;
        assert_eq!(
            unsafe { arca_runtime_can_undo(rt, ptr::null_mut()) },
            ARCA_STATUS_NULL_POINTER
        );
        assert_eq!(
            unsafe { arca_runtime_can_redo(ptr::null(), &mut null_flag) },
            ARCA_STATUS_NULL_POINTER
        );
        assert_eq!(
            unsafe { arca_runtime_close_undo_group(ptr::null_mut()) },
            ARCA_STATUS_NULL_POINTER
        );
        assert_eq!(flags(rt), (1, 0));
        assert_eq!(visible(rt, text), "world");

        // Undo the mark, the deletion, the insertion, and the creation; then redo all four.
        assert!(replay(rt, arca_runtime_undo, &mut reference, false));
        assert_eq!(visible(rt, text), "world");
        assert_eq!(flags(rt), (1, 1));
        assert!(replay(rt, arca_runtime_undo, &mut reference, false));
        assert_eq!(visible(rt, text), "hello world");
        assert!(replay(rt, arca_runtime_undo, &mut reference, false));
        assert_eq!(visible(rt, text), "hello");
        assert!(replay(rt, arca_runtime_undo, &mut reference, false));
        assert_eq!(flags(rt), (0, 1));
        assert!(!replay(rt, arca_runtime_undo, &mut reference, false));
        for expected in ["hello", "hello world", "world", "world"] {
            assert!(replay(rt, arca_runtime_redo, &mut reference, true));
            assert_eq!(visible(rt, text), expected);
        }
        assert_eq!(flags(rt), (1, 0));
        assert!(!replay(rt, arca_runtime_redo, &mut reference, true));

        // Without a boundary, consecutive typing coalesces into one entry; the boundary splits it.
        for (index, word) in [(5u64, "a"), (6, "b")] {
            assert_eq!(
                unsafe {
                    arca_runtime_insert_text(
                        rt,
                        text,
                        index,
                        word.as_ptr(),
                        word.len() as u64,
                        &mut commit,
                    )
                },
                ARCA_STATUS_OK
            );
            unsafe { arca_commit_result_free(&mut commit) };
            reference
                .transact(
                    TransactionMetadata::default(),
                    &[Command::InsertText {
                        text_id: text_core,
                        scalar_index: index as usize,
                        text: word.into(),
                    }],
                )
                .unwrap();
        }
        assert_eq!(unsafe { arca_runtime_close_undo_group(rt) }, ARCA_STATUS_OK);
        reference.close_undo_group();
        let c = "c";
        assert_eq!(
            unsafe { arca_runtime_insert_text(rt, text, 7, c.as_ptr(), 1, &mut commit) },
            ARCA_STATUS_OK
        );
        unsafe { arca_commit_result_free(&mut commit) };
        reference
            .transact(
                TransactionMetadata::default(),
                &[Command::InsertText {
                    text_id: text_core,
                    scalar_index: 7,
                    text: c.into(),
                }],
            )
            .unwrap();
        assert_eq!(visible(rt, text), "worldabc");
        assert!(replay(rt, arca_runtime_undo, &mut reference, false));
        assert_eq!(visible(rt, text), "worldab");
        assert!(replay(rt, arca_runtime_undo, &mut reference, false));
        assert_eq!(visible(rt, text), "world");

        let mut hash = ArcaHash32::default();
        assert_eq!(
            unsafe { arca_runtime_state_hash(rt, &mut hash) },
            ARCA_STATUS_OK
        );
        assert_eq!(hash.bytes, *reference.state_hash().unwrap().as_bytes());
        assert_eq!(unsafe { arca_runtime_destroy(&mut rt) }, ARCA_STATUS_OK);
    }

    #[test]
    fn precondition_failed_maps_to_stale_transaction_status() {
        let detail = error_to_detail(&CollabError::PreconditionFailed {
            reason: "frontier changed".into(),
        });
        assert_eq!(detail.status, ARCA_STATUS_STALE_TRANSACTION);
        assert_eq!(detail.subcode, ARCA_SUBCODE_STALE_PRECONDITION_FAILED);

        let sealed = error_to_detail(&CollabError::DocumentSealed {
            successor_document_id: DocumentId::from_bytes([0xAA; 16]),
            successor_scope_id: ScopeId::from_bytes([0xBB; 16]),
        });
        assert_eq!(sealed.status, ARCA_STATUS_STALE_TRANSACTION);
        assert_eq!(sealed.subcode, ARCA_SUBCODE_STALE_DOCUMENT_SEALED);

        let stale = error_to_detail(&CollabError::StaleTransaction);
        assert_eq!(stale.status, ARCA_STATUS_STALE_TRANSACTION);
        assert_eq!(stale.subcode, ARCA_SUBCODE_STALE_TRANSACTION);

        let mark_evicted = error_to_detail(&CollabError::UndoMarkEvicted);
        assert_eq!(mark_evicted.status, ARCA_STATUS_STALE_TRANSACTION);
        assert_eq!(mark_evicted.subcode, ARCA_SUBCODE_STALE_UNDO_MARK_EVICTED);

        let mark_stale = error_to_detail(&CollabError::UndoMarkStale);
        assert_eq!(mark_stale.status, ARCA_STATUS_STALE_TRANSACTION);
        assert_eq!(mark_stale.subcode, ARCA_SUBCODE_STALE_UNDO_MARK_STALE);

        let id_len = error_to_detail(&CollabError::InvalidIdLength {
            expected: 16,
            actual: 8,
        });
        assert_eq!(id_len.status, ARCA_STATUS_INVALID_ID);
        assert_eq!(id_len.subcode, ARCA_SUBCODE_ID_INVALID_LENGTH);
        assert_eq!(id_len.primary_value, 8);
        assert_eq!(id_len.secondary_value, 16);

        let hex_len = error_to_detail(&CollabError::InvalidHexLength {
            expected: 32,
            actual: 10,
        });
        assert_eq!(hex_len.status, ARCA_STATUS_INVALID_ID);
        assert_eq!(hex_len.subcode, ARCA_SUBCODE_ID_INVALID_HEX_LENGTH);
        assert_eq!(hex_len.primary_value, 10);
        assert_eq!(hex_len.secondary_value, 32);

        let hex_char = error_to_detail(&CollabError::InvalidHexCharacter { index: 5 });
        assert_eq!(hex_char.status, ARCA_STATUS_INVALID_ID);
        assert_eq!(hex_char.subcode, ARCA_SUBCODE_ID_INVALID_HEX_CHARACTER);
        assert_eq!(hex_char.primary_value, 5);

        let denied = error_to_detail(&CollabError::PermissionDenied {
            reason: "setting scope policy requires structural authoring privilege".into(),
        });
        assert_eq!(denied.status, ARCA_STATUS_RUNTIME_ERROR);
        assert_eq!(denied.subcode, ARCA_SUBCODE_NONE);
        assert_eq!(denied.primary_value, 0);
        assert_eq!(denied.secondary_value, 0);
    }

    #[test]
    fn ffi_sealed_runtime_and_failed_precondition_report_distinct_subcodes() {
        let mut rt: *mut ArcaRuntime = ptr::null_mut();
        assert_eq!(
            unsafe {
                arca_runtime_new(
                    ArcaId16 { bytes: [0x61; 16] },
                    ArcaId16 { bytes: [0x62; 16] },
                    ArcaId16 { bytes: [0x63; 16] },
                    &mut rt,
                )
            },
            ARCA_STATUS_OK
        );
        let root_text = unsafe { create_root_text(rt) };

        // 1. PreconditionFailed across C ABI commit_transaction -> (12, 1)
        let mut tx_handle: u64 = 0;
        assert_eq!(
            unsafe { arca_runtime_begin_transaction(rt, 1, &mut tx_handle) },
            ARCA_STATUS_OK
        );
        {
            let handle = unsafe { &*rt };
            let mut inner = handle.runtime.write().unwrap();
            inner
                .add_precondition(
                    collab_types::TransactionHandle(tx_handle),
                    collab_types::TransactionPrecondition::TextEquals {
                        text_id: TextId::from_bytes(root_text.bytes),
                        expected: "never-matches".into(),
                    },
                )
                .unwrap();
        }
        let payload = b"hello";
        let cmd = ArcaCommand {
            kind: ARCA_COMMAND_INSERT_TEXT,
            primary_id: root_text,
            start_index: 0,
            str1_ptr: payload.as_ptr(),
            str1_len: payload.len() as u64,
            ..Default::default()
        };
        let mut patch_buf = ArcaByteBuffer::default();
        assert_eq!(
            unsafe { arca_runtime_execute_command(rt, tx_handle, &cmd, &mut patch_buf) },
            ARCA_STATUS_OK
        );
        unsafe { arca_buffer_free(&mut patch_buf) };
        let mut commit_res = ArcaCommitResult::default();
        let status = unsafe { arca_runtime_commit_transaction(rt, tx_handle, &mut commit_res) };
        assert_eq!(status, ARCA_STATUS_STALE_TRANSACTION);
        let mut detail = ArcaErrorDetail::default();
        assert_eq!(
            unsafe { arca_runtime_last_error(rt, &mut detail) },
            ARCA_STATUS_OK
        );
        assert_eq!(detail.status, ARCA_STATUS_STALE_TRANSACTION);
        assert_eq!(detail.subcode, ARCA_SUBCODE_STALE_PRECONDITION_FAILED);

        // 2. DocumentSealed across C ABI insert_text -> (12, 2)
        {
            let handle = unsafe { &*rt };
            let mut inner = handle.runtime.write().unwrap();
            inner
                .seal(
                    DocumentId::from_bytes([0xD1; 16]),
                    ScopeId::from_bytes([0xD2; 16]),
                )
                .unwrap();
        }
        let mut sealed_res = ArcaCommitResult::default();
        let sealed_status = unsafe {
            arca_runtime_insert_text(
                rt,
                root_text,
                0,
                payload.as_ptr(),
                payload.len() as u64,
                &mut sealed_res,
            )
        };
        assert_eq!(sealed_status, ARCA_STATUS_STALE_TRANSACTION);
        let mut sealed_detail = ArcaErrorDetail::default();
        assert_eq!(
            unsafe { arca_runtime_last_error(rt, &mut sealed_detail) },
            ARCA_STATUS_OK
        );
        assert_eq!(sealed_detail.status, ARCA_STATUS_STALE_TRANSACTION);
        assert_eq!(sealed_detail.subcode, ARCA_SUBCODE_STALE_DOCUMENT_SEALED);

        assert_eq!(unsafe { arca_runtime_destroy(&mut rt) }, ARCA_STATUS_OK);
    }

    #[test]
    fn abi_version_and_capability_negotiation() {
        let v = arca_abi_version();
        assert_eq!(v, ArcaAbiVersion { major: 1, minor: 3 });
        assert_eq!(ARCA_ABI_VERSION_MAJOR, 1);
        assert_eq!(ARCA_ABI_VERSION_MINOR, 3);

        // ADR-0019 Amendment 1: native-abi 1.3 accepts callers built against 1.0..=1.3.
        for minimum_minor in 0..=3u16 {
            let mut actual = ArcaAbiVersion::default();
            assert_eq!(
                unsafe { arca_abi_check_version(1, minimum_minor, &mut actual) },
                ARCA_STATUS_OK,
                "minimum minor {minimum_minor}"
            );
            assert_eq!(actual, ArcaAbiVersion { major: 1, minor: 3 });
            assert_eq!(
                unsafe { arca_abi_check_version(1, minimum_minor, ptr::null_mut()) },
                ARCA_STATUS_OK
            );
        }

        let mut minor_mismatch = ArcaAbiVersion::default();
        assert_eq!(
            unsafe { arca_abi_check_version(1, 4, &mut minor_mismatch) },
            ARCA_STATUS_UNSUPPORTED_ARTIFACT_VERSION
        );
        assert_eq!(minor_mismatch, ArcaAbiVersion { major: 1, minor: 3 });
        let mut detail = ArcaErrorDetail::default();
        assert_eq!(
            unsafe { arca_last_thread_error(&mut detail) },
            ARCA_STATUS_OK
        );
        assert_eq!(detail.status, ARCA_STATUS_UNSUPPORTED_ARTIFACT_VERSION);
        assert_eq!(detail.subcode, ARCA_SUBCODE_ARTIFACT_NATIVE_ABI);
        assert_eq!(detail.primary_value, (1u64 << 16) | 4);
        assert_eq!(detail.secondary_value, (1u64 << 16) | 3);

        let mut mismatch_actual = ArcaAbiVersion::default();
        assert_eq!(
            unsafe { arca_abi_check_version(2, 0, &mut mismatch_actual) },
            ARCA_STATUS_UNSUPPORTED_ARTIFACT_VERSION
        );
        assert_eq!(mismatch_actual, ArcaAbiVersion { major: 1, minor: 3 });
        assert_eq!(
            unsafe { arca_last_thread_error(&mut detail) },
            ARCA_STATUS_OK
        );
        assert_eq!(detail.status, ARCA_STATUS_UNSUPPORTED_ARTIFACT_VERSION);
        assert_eq!(detail.subcode, ARCA_SUBCODE_ARTIFACT_NATIVE_ABI);
        assert_eq!(detail.primary_value, 2u64 << 16);
        assert_eq!(detail.secondary_value, (1u64 << 16) | 3);

        assert_eq!(
            unsafe { arca_abi_capabilities(ptr::null_mut()) },
            ARCA_STATUS_NULL_POINTER
        );
        let mut caps = ArcaAbiCapabilities::default();
        assert_eq!(unsafe { arca_abi_capabilities(&mut caps) }, ARCA_STATUS_OK);
        // ADR-0021: one current version per artifact,
        // (change-body 2, canonical-state 4, snapshot-blob 4, sync frame 4).
        assert_eq!(caps.abi_version, ArcaAbiVersion { major: 1, minor: 3 });
        assert_eq!(caps.default_change_body_version, 2);
        assert_eq!(caps.default_canonical_state_epoch, 4);
        assert_eq!(caps.default_snapshot_format_version, 4);
        assert_eq!(caps.default_protocol_version, 4);
        assert_eq!(caps.patch_format_version, 1);
        assert_eq!(caps.text_anchor_version, 1);
        assert_eq!(caps.supported_change_body_mask, 1 << 1);
        assert_eq!(caps.supported_state_epoch_mask, 1 << 3);
        assert_eq!(caps.supported_snapshot_version_mask, 1 << 3);
        assert_eq!(caps.supported_protocol_version_mask, 1 << 3);
        assert_eq!(ARCA_CAP_NATIVE_ABI_V1_3, 1 << 8);
        assert_eq!(ARCA_CAP_ALL, 0x0000_01E5);
        assert_eq!(caps.capability_flags, 0x0000_01E5);
        assert_eq!(
            caps.capability_flags & (1 << 1),
            0,
            "unexposed durable authoring bit 1 must be cleared"
        );
        assert_eq!(caps.reserved, 0);
        assert!(!include_str!("../include/arcanine_ffi.h")
            .contains("ARCA_CAP_DURABLE_AUTHORING_SESSIONS"));
        assert!(!NATIVE_ABI_MANIFEST.contains("ARCA_CAP_DURABLE_AUTHORING_SESSIONS"));

        // The advertised tuple is the implementation's tuple ...
        assert_eq!(
            caps.default_change_body_version,
            collab_types::CHANGE_FORMAT_VERSION
        );
        assert_eq!(
            caps.default_canonical_state_epoch,
            collab_snapshot::CANONICAL_STATE_EPOCH
        );
        assert_eq!(
            caps.default_snapshot_format_version,
            collab_snapshot::SNAPSHOT_FORMAT_VERSION
        );
        assert_eq!(
            caps.default_protocol_version,
            collab_types::SYNC_PROTOCOL_FRAME_VERSION
        );

        // ... and the contract registry's write version and read set.
        let registry = parse_json(CONTRACT_VERSIONS);
        let artifacts = &registry["artifacts"];
        for (artifact, default, mask) in [
            (
                "change-body",
                caps.default_change_body_version,
                caps.supported_change_body_mask,
            ),
            (
                "canonical-state",
                caps.default_canonical_state_epoch,
                caps.supported_state_epoch_mask,
            ),
            (
                "snapshot-blob",
                caps.default_snapshot_format_version,
                caps.supported_snapshot_version_mask,
            ),
            (
                "sync-protocol-frame",
                caps.default_protocol_version,
                caps.supported_protocol_version_mask,
            ),
        ] {
            assert_eq!(
                artifacts[artifact]["write"].as_u64(),
                Some(u64::from(default)),
                "{artifact} write version"
            );
            assert_eq!(
                json_version_mask(&artifacts[artifact]["read"]),
                mask,
                "{artifact} read mask"
            );
        }
        assert_eq!(
            artifacts["text-anchor"]["write"].as_u64(),
            Some(u64::from(caps.text_anchor_version))
        );
        assert!(artifacts["patch-list"]["versions"]
            .get(caps.patch_format_version.to_string())
            .is_some());
        assert_eq!(
            artifacts["native-abi"]["write"]["major"].as_u64(),
            Some(u64::from(caps.abi_version.major))
        );
        assert_eq!(
            artifacts["native-abi"]["write"]["minor"].as_u64(),
            Some(u64::from(caps.abi_version.minor))
        );
    }

    #[test]
    fn subcode_mappings_cover_all_adr_0019_tables() {
        let all_limits = [
            (LimitKind::CborInputBytes, 1),
            (LimitKind::CborNestingDepth, 2),
            (LimitKind::CborTotalValues, 3),
            (LimitKind::CborArrayEntries, 4),
            (LimitKind::CborMapEntries, 5),
            (LimitKind::CborByteStringBytes, 6),
            (LimitKind::CborTextStringBytes, 7),
            (LimitKind::CborTotalPayloadBytes, 8),
            (LimitKind::ChangeBytes, 9),
            (LimitKind::OperationsPerChange, 10),
            (LimitKind::DirectDependencies, 11),
            (LimitKind::MetadataBytes, 12),
            (LimitKind::InsertRunBytes, 13),
            (LimitKind::DeleteIntervals, 14),
            (LimitKind::PendingChanges, 15),
            (LimitKind::PendingBytes, 16),
            (LimitKind::DependencyFanout, 17),
            (LimitKind::FrontierHeads, 18),
            (LimitKind::SnapshotBytes, 19),
            (LimitKind::LiveComponents, 20),
            (LimitKind::TombstonedComponents, 21),
            (LimitKind::ComponentDefinitions, 22),
            (LimitKind::SnapshotValues, 23),
        ];
        for (limit, expected_subcode) in all_limits {
            let err = CollabError::LimitExceeded {
                limit,
                actual: 101,
                maximum: 100,
            };
            let detail = error_to_detail(&err);
            assert_eq!(detail.status, ARCA_STATUS_LIMIT_EXCEEDED);
            assert_eq!(detail.subcode, expected_subcode);
            assert_eq!(detail.primary_value, 101);
            assert_eq!(detail.secondary_value, 100);
        }

        let all_artifacts = [
            (ArtifactKind::ChangeBody, 1),
            (ArtifactKind::CanonicalState, 2),
            (ArtifactKind::SnapshotBlob, 3),
            (ArtifactKind::SyncProtocolFrame, 4),
            (ArtifactKind::PatchList, 5),
            (ArtifactKind::TextAnchor, 6),
            (ArtifactKind::NativeAbi, 7),
        ];
        for (artifact, expected_subcode) in all_artifacts {
            let err = CollabError::UnsupportedArtifactVersion {
                artifact,
                requested: 9,
                supported: &[1, 2, 3, 4],
            };
            let detail = error_to_detail(&err);
            assert_eq!(detail.status, ARCA_STATUS_UNSUPPORTED_ARTIFACT_VERSION);
            assert_eq!(detail.subcode, expected_subcode);
            assert_eq!(detail.primary_value, 9);
            assert_eq!(detail.secondary_value, 0x0f);
        }

        let all_invariants = [
            (SnapshotInvariant::ActorClock, 1),
            (SnapshotInvariant::Frontier, 2),
            (SnapshotInvariant::ChangeIdentityReuse, 3),
            (SnapshotInvariant::QuarantineOverlap, 4),
            (SnapshotInvariant::ComponentIdentity, 5),
            (SnapshotInvariant::ComponentKey, 6),
            (SnapshotInvariant::TextOwnership, 7),
            (SnapshotInvariant::ComponentReference, 8),
            (SnapshotInvariant::DatasetReference, 9),
            (SnapshotInvariant::ViewField, 10),
            (SnapshotInvariant::Anchor, 11),
            (SnapshotInvariant::OperationIdentity, 12),
            (SnapshotInvariant::CanonicalCache, 13),
        ];
        for (invariant, expected_subcode) in all_invariants {
            let detail = error_to_detail(&CollabError::InvalidSnapshot { invariant });
            assert_eq!(detail.status, ARCA_STATUS_INVALID_SNAPSHOT);
            assert_eq!(detail.subcode, expected_subcode);
        }

        let all_undo_reasons = [
            (UndoReason::Available, 1),
            (UndoReason::Disabled, 2),
            (UndoReason::InvalidMetadata, 3),
            (UndoReason::UnsupportedOperations, 4),
            (UndoReason::HistoryCompacted, 5),
            (UndoReason::UnknownChange, 6),
            (UndoReason::NoVisibleEffect, 7),
        ];
        for (reason, expected_subcode) in all_undo_reasons {
            let detail = error_to_detail(&CollabError::UndoUnavailable { reason });
            assert_eq!(detail.status, ARCA_STATUS_UNSUPPORTED_UNDO);
            assert_eq!(detail.subcode, expected_subcode);
        }

        let all_resync = [
            (ResyncReason::DifferentInstance, 3),
            (ResyncReason::UnsupportedVersion, 4),
            (ResyncReason::InvalidBatch, 5),
            (ResyncReason::SequenceMismatch, 6),
        ];
        for (reason, expected_subcode) in all_resync {
            let detail = error_to_detail(&CollabError::ResyncRequired { reason });
            assert_eq!(detail.status, ARCA_STATUS_REVISION_MISMATCH);
            assert_eq!(detail.subcode, expected_subcode);
        }

        assert_eq!(decode_boolean_u8(0), Ok(false));
        assert_eq!(decode_boolean_u8(1), Ok(true));
        let bad_bool = decode_boolean_u8(2).unwrap_err();
        assert_eq!(bad_bool.status, ARCA_STATUS_INVALID_ARGUMENT);
        assert_eq!(bad_bool.primary_value, 2);
    }

    #[test]
    fn move_only_buffer_free_ignores_corrupted_ptr_and_len_and_is_idempotent() {
        let mut buf = ArcaByteBuffer::from_vec(vec![10, 20, 30, 40]);
        assert!(!buf.ptr.is_null());
        assert_eq!(buf.len, 4);
        assert!(!buf.owner.is_null());

        // Simulate a buggy C caller overwriting `ptr` and `len`. `arca_buffer_free`
        // must reclaim exclusively via `owner` without passing `ptr` or `len`
        // to the allocator, then zero all fields in place.
        buf.ptr = 0xdead_beefusize as *const u8;
        buf.len = 999_999;

        unsafe {
            arca_buffer_free(&mut buf);
            assert!(buf.ptr.is_null());
            assert_eq!(buf.len, 0);
            assert!(buf.owner.is_null());

            // Second free is a guaranteed no-op.
            arca_buffer_free(&mut buf);
            arca_buffer_free(ptr::null_mut());
        }
    }

    #[test]
    fn entry_zero_initialization_clears_garbage_output_slots_on_error() {
        unsafe {
            let mut garbage_commit = ArcaCommitResult {
                change_id: ArcaHash32 { bytes: [0xa5; 32] },
                state_hash: ArcaHash32 { bytes: [0xa5; 32] },
                patch_format_version: 0xa5a5,
                reserved_u16: [0xa5a5; 3],
                outbound_change: ArcaByteBuffer {
                    ptr: 0xdead_beefusize as *const u8,
                    len: 12345,
                    owner: 0xdead_beefusize as *mut ArcaBufferOwner,
                },
                patch_list_cbor: ArcaByteBuffer {
                    ptr: 0xdead_beefusize as *const u8,
                    len: 67890,
                    owner: 0xdead_beefusize as *mut ArcaBufferOwner,
                },
                created_cbor: ArcaByteBuffer {
                    ptr: 0xdead_beefusize as *const u8,
                    len: 24680,
                    owner: 0xdead_beefusize as *mut ArcaBufferOwner,
                },
            };
            let status = arca_runtime_insert_text(
                ptr::null_mut(),
                ArcaId16::default(),
                0,
                b"hi".as_ptr(),
                2,
                &mut garbage_commit,
            );
            assert_eq!(status, ARCA_STATUS_NULL_POINTER);
            assert!(garbage_commit.outbound_change.ptr.is_null());
            assert_eq!(garbage_commit.outbound_change.len, 0);
            assert!(garbage_commit.outbound_change.owner.is_null());
            assert!(garbage_commit.patch_list_cbor.ptr.is_null());
            assert_eq!(garbage_commit.patch_list_cbor.len, 0);
            assert!(garbage_commit.patch_list_cbor.owner.is_null());
            assert!(garbage_commit.created_cbor.ptr.is_null());
            assert_eq!(garbage_commit.created_cbor.len, 0);
            assert!(garbage_commit.created_cbor.owner.is_null());
            // Safe to pass to `arca_commit_result_free` after failure.
            arca_commit_result_free(&mut garbage_commit);

            // The generic entry points clear garbage output slots on entry as well (RM4.5 R4).
            let garbage_buffer = || ArcaByteBuffer {
                ptr: 0xdead_beefusize as *const u8,
                len: 99,
                owner: 0xdead_beefusize as *mut ArcaBufferOwner,
            };
            let mut host_commit = ArcaCommitResult {
                created_cbor: garbage_buffer(),
                outbound_change: garbage_buffer(),
                patch_list_cbor: garbage_buffer(),
                ..ArcaCommitResult::default()
            };
            let status = arca_runtime_transact_host_command(
                ptr::null_mut(),
                1,
                [0x80u8].as_ptr(),
                1,
                &mut host_commit,
            );
            assert_eq!(status, ARCA_STATUS_NULL_POINTER);
            assert!(host_commit.created_cbor.ptr.is_null());
            assert!(host_commit.outbound_change.ptr.is_null());
            assert!(host_commit.patch_list_cbor.ptr.is_null());
            let (mut step_patches, mut step_created) = (garbage_buffer(), garbage_buffer());
            let status = arca_runtime_execute_host_command(
                ptr::null_mut(),
                1,
                [0x80u8].as_ptr(),
                1,
                &mut step_patches,
                &mut step_created,
            );
            assert_eq!(status, ARCA_STATUS_NULL_POINTER);
            assert!(step_patches.ptr.is_null() && step_created.ptr.is_null());
            let mut garbage_profiles = garbage_buffer();
            let status = arca_runtime_state_profiles(ptr::null(), &mut garbage_profiles);
            assert_eq!(status, ARCA_STATUS_NULL_POINTER);
            assert!(garbage_profiles.ptr.is_null());

            // A rejected restore clears a garbage output handle on entry.
            let truncated = snapshot_golden("empty").snapshot_blob_bytes;
            let truncated = &truncated[..truncated.len() - 1];
            let mut garbage_runtime: *mut ArcaRuntime = 0x1234usize as *mut ArcaRuntime;
            let status = arca_runtime_from_snapshot(
                truncated.as_ptr(),
                truncated.len() as u64,
                ArcaId16::default(),
                &mut garbage_runtime,
            );
            assert_eq!(status, ARCA_STATUS_CODEC_ERROR);
            assert!(garbage_runtime.is_null());

            let mut garbage_hash = ArcaHash32 { bytes: [0xa5; 32] };
            let status = arca_runtime_official_registry_sha256(ptr::null(), &mut garbage_hash);
            assert_eq!(status, ARCA_STATUS_NULL_POINTER);
            assert_eq!(garbage_hash, ArcaHash32::default());
        }
    }

    #[test]
    fn ffi_round_trips_text_patches_state_hash_and_snapshot_artifacts() {
        let document_id_core = DocumentId::default();
        let scope_id_core = ScopeId::default();
        let actor_a_core = actor("0000000000000000000000000000000a");
        let actor_b_core = actor("0000000000000000000000000000000b");
        // The first change creates the root text and fills it (ADR-0022 decision 2.3, rule I4):
        // the identity derives from the first operation of that change.
        let text_id_core = collab_history::root_text_id_for_create(
            collab_types::OperationId::new(actor_a_core, 1, 0).unwrap(),
        )
        .unwrap();
        let first_change = [
            Command::CreateRootText,
            Command::InsertText {
                text_id: text_id_core,
                scalar_index: 0,
                text: "hello".to_string(),
            },
        ];

        let mut expected_runtime =
            DocumentRuntime::new(document_id_core, scope_id_core, actor_a_core);
        let expected_commit = expected_runtime
            .transact(TransactionMetadata::default(), &first_change)
            .unwrap();
        let expected_snap = expected_runtime.current_snapshot();
        let expected_blob = expected_snap.snapshot_blob_bytes().unwrap();
        let expected_state = expected_snap.canonical_state_bytes().unwrap();
        let expected_blob_hash = *expected_snap.snapshot_blob_hash().unwrap().as_bytes();
        let expected_state_hash = *expected_commit.state_hash.as_bytes();

        let document_id = id_from_slice(document_id_core.as_bytes());
        let scope_id = id_from_slice(scope_id_core.as_bytes());
        let text_id = id_from_slice(text_id_core.as_bytes());
        let actor_a = id_from_slice(actor_a_core.as_bytes());
        let actor_b = id_from_slice(actor_b_core.as_bytes());

        let mut runtime_a = ptr::null_mut();
        let mut runtime_b = ptr::null_mut();
        assert_eq!(
            unsafe { arca_runtime_new(document_id, scope_id, actor_a, &mut runtime_a) },
            ARCA_STATUS_OK
        );
        assert_eq!(
            unsafe { arca_runtime_new(document_id, scope_id, actor_b, &mut runtime_b) },
            ARCA_STATUS_OK
        );

        let mut commit = ArcaCommitResult::default();
        let host_change = collab_history::encode_host_transaction(&first_change).unwrap();
        assert_eq!(
            unsafe {
                arca_runtime_transact_host_command(
                    runtime_a,
                    1,
                    host_change.as_ptr(),
                    host_change.len() as u64,
                    &mut commit,
                )
            },
            ARCA_STATUS_OK
        );
        assert_eq!(commit.state_hash.bytes, expected_state_hash);
        assert_eq!(
            collab_history::decode_created_identities(unsafe {
                buffer_as_slice(&commit.created_cbor)
            })
            .unwrap(),
            vec![collab_types::CreatedIdentity::RootText(text_id_core)]
        );
        assert_eq!(commit.patch_format_version, ARCA_PATCH_FORMAT_VERSION_V1);

        let commit_patches = unsafe {
            let bytes = slice::from_raw_parts(
                commit.patch_list_cbor.ptr,
                commit.patch_list_cbor.len as usize,
            );
            Patch::decode_list_v1(bytes).unwrap()
        };
        assert_eq!(
            commit_patches,
            vec![Patch::TextInserted {
                text_id: text_id_core,
                range: Utf16Range::new(0, 5),
                text: "hello".to_string(),
            }]
        );

        let mut hash_a = ArcaHash32::default();
        assert_eq!(
            unsafe { arca_runtime_state_hash(runtime_a, &mut hash_a) },
            ARCA_STATUS_OK
        );
        assert_eq!(hash_a.bytes, expected_state_hash);

        let mut apply = ArcaApplyResult::default();
        assert_eq!(
            unsafe {
                arca_runtime_apply_change(
                    runtime_b,
                    commit.outbound_change.ptr,
                    commit.outbound_change.len,
                    &mut apply,
                )
            },
            ARCA_STATUS_OK
        );
        assert_eq!(apply.accepted_changes, 1);
        assert_eq!(apply.pending_changes, 0);
        assert_eq!(apply.state_hash.bytes, expected_state_hash);
        assert_eq!(apply.patch_format_version, ARCA_PATCH_FORMAT_VERSION_V1);

        let apply_patches = unsafe {
            let bytes = slice::from_raw_parts(
                apply.patch_list_cbor.ptr,
                apply.patch_list_cbor.len as usize,
            );
            Patch::decode_list_v1(bytes).unwrap()
        };
        assert_eq!(apply_patches, commit_patches);

        let mut text_buffer = ArcaByteBuffer::empty();
        assert_eq!(
            unsafe { arca_runtime_visible_text(runtime_b, text_id, &mut text_buffer) },
            ARCA_STATUS_OK
        );
        let visible = unsafe { slice::from_raw_parts(text_buffer.ptr, text_buffer.len as usize) };
        assert_eq!(visible, b"hello");

        let mut artifact = ArcaSnapshotArtifact::default();
        assert_eq!(
            unsafe { arca_runtime_snapshot(runtime_b, &mut artifact) },
            ARCA_STATUS_OK
        );
        assert_eq!(
            artifact.snapshot_format_version,
            collab_snapshot::SNAPSHOT_FORMAT_VERSION
        );
        assert_eq!(
            artifact.canonical_state_epoch,
            collab_snapshot::CANONICAL_STATE_EPOCH
        );
        let snapshot_blob = unsafe {
            slice::from_raw_parts(
                artifact.snapshot_blob_bytes.ptr,
                artifact.snapshot_blob_bytes.len as usize,
            )
        };
        let canonical_state = unsafe {
            slice::from_raw_parts(
                artifact.canonical_state_bytes.ptr,
                artifact.canonical_state_bytes.len as usize,
            )
        };
        assert_eq!(snapshot_blob, expected_blob);
        assert_eq!(canonical_state, expected_state);
        assert_eq!(artifact.snapshot_blob_hash.bytes, expected_blob_hash);
        assert_eq!(artifact.kernel_state_hash.bytes, expected_state_hash);

        let mut restored = ptr::null_mut();
        assert_eq!(
            unsafe {
                arca_runtime_from_snapshot(
                    artifact.snapshot_blob_bytes.ptr,
                    artifact.snapshot_blob_bytes.len,
                    actor_b,
                    &mut restored,
                )
            },
            ARCA_STATUS_OK
        );
        let mut restored_hash = ArcaHash32::default();
        assert_eq!(
            unsafe { arca_runtime_state_hash(restored, &mut restored_hash) },
            ARCA_STATUS_OK
        );
        assert_eq!(restored_hash.bytes, expected_state_hash);
        let mut restored_text = ArcaByteBuffer::empty();
        assert_eq!(
            unsafe { arca_runtime_visible_text(restored, text_id, &mut restored_text) },
            ARCA_STATUS_OK
        );
        assert_eq!(unsafe { buffer_as_slice(&restored_text) }, b"hello");
        let mut restored_artifact = ArcaSnapshotArtifact::default();
        assert_eq!(
            unsafe { arca_runtime_snapshot(restored, &mut restored_artifact) },
            ARCA_STATUS_OK
        );
        assert_eq!(
            unsafe { buffer_as_slice(&restored_artifact.snapshot_blob_bytes) },
            expected_blob.as_slice()
        );
        assert_eq!(
            restored_artifact.snapshot_blob_hash.bytes,
            expected_blob_hash
        );

        unsafe {
            arca_buffer_free(&mut restored_text);
            arca_snapshot_artifact_free(&mut restored_artifact);
            arca_commit_result_free(&mut commit);
            arca_commit_result_free(&mut commit);
            arca_apply_result_free(&mut apply);
            arca_apply_result_free(&mut apply);
            arca_buffer_free(&mut text_buffer);
            arca_snapshot_artifact_free(&mut artifact);
            arca_snapshot_artifact_free(&mut artifact);
            assert_eq!(arca_runtime_destroy(&mut restored), ARCA_STATUS_OK);
            assert!(restored.is_null());
            assert_eq!(arca_runtime_destroy(&mut restored), ARCA_STATUS_OK);
            assert_eq!(arca_runtime_destroy(&mut runtime_b), ARCA_STATUS_OK);
            assert_eq!(arca_runtime_destroy(&mut runtime_a), ARCA_STATUS_OK);
        }
    }

    #[test]
    fn snapshot_export_and_restore_match_binary_snapshot_goldens() {
        let zero = ArcaId16::default();
        let author = id_from_slice(actor("00000000000000000000000000000001").as_bytes());
        let restorer = id_from_slice(actor("00000000000000000000000000000002").as_bytes());
        let populated_document = build_populated_golden_document();
        let text_id = id_from_slice(populated_text_id(&populated_document).as_bytes());

        let mut empty_runtime = ptr::null_mut();
        assert_eq!(
            unsafe { arca_runtime_new(zero, zero, author, &mut empty_runtime) },
            ARCA_STATUS_OK
        );
        let populated_runtime = Box::into_raw(Box::new(ArcaRuntime::new(populated_document)));

        for (golden_id, mut source) in [("empty", empty_runtime), ("populated", populated_runtime)]
        {
            let golden = snapshot_golden(golden_id);
            unsafe {
                // Export: the artifact is the golden blob of the current contract.
                let mut artifact = ArcaSnapshotArtifact::default();
                assert_eq!(arca_runtime_snapshot(source, &mut artifact), ARCA_STATUS_OK);
                assert_eq!(artifact.snapshot_format_version, 4, "{golden_id}");
                assert_eq!(artifact.canonical_state_epoch, 4, "{golden_id}");
                assert_eq!(artifact.reserved_u32, 0);
                assert_eq!(
                    buffer_as_slice(&artifact.snapshot_blob_bytes),
                    golden.snapshot_blob_bytes.as_slice(),
                    "{golden_id} snapshot blob"
                );
                assert_eq!(
                    SnapshotBlobHash::from_bytes(artifact.snapshot_blob_hash.bytes).to_hex(),
                    golden.snapshot_blob_hash,
                    "{golden_id} snapshot blob hash"
                );
                assert_eq!(
                    KernelStateHash::from_bytes(artifact.kernel_state_hash.bytes).to_hex(),
                    golden.kernel_state_hash,
                    "{golden_id} kernel state hash"
                );
                let mut source_text = ArcaByteBuffer::empty();
                assert_eq!(
                    arca_runtime_visible_text(source, text_id, &mut source_text),
                    ARCA_STATUS_OK
                );

                // Restore: the golden blob opens directly, and re-exports byte-identically.
                let mut restored = ptr::null_mut();
                assert_eq!(
                    arca_runtime_from_snapshot(
                        golden.snapshot_blob_bytes.as_ptr(),
                        golden.snapshot_blob_bytes.len() as u64,
                        restorer,
                        &mut restored,
                    ),
                    ARCA_STATUS_OK,
                    "{golden_id} restore"
                );
                let mut restored_hash = ArcaHash32::default();
                assert_eq!(
                    arca_runtime_state_hash(restored, &mut restored_hash),
                    ARCA_STATUS_OK
                );
                assert_eq!(
                    KernelStateHash::from_bytes(restored_hash.bytes).to_hex(),
                    golden.kernel_state_hash,
                    "{golden_id} restored kernel state hash"
                );
                let mut restored_text = ArcaByteBuffer::empty();
                assert_eq!(
                    arca_runtime_visible_text(restored, text_id, &mut restored_text),
                    ARCA_STATUS_OK
                );
                assert_eq!(
                    buffer_as_slice(&restored_text),
                    buffer_as_slice(&source_text),
                    "{golden_id} restored visible text"
                );
                let mut restored_artifact = ArcaSnapshotArtifact::default();
                assert_eq!(
                    arca_runtime_snapshot(restored, &mut restored_artifact),
                    ARCA_STATUS_OK
                );
                assert_eq!(
                    buffer_as_slice(&restored_artifact.snapshot_blob_bytes),
                    golden.snapshot_blob_bytes.as_slice(),
                    "{golden_id} re-exported snapshot blob"
                );
                assert_eq!(
                    restored_artifact.snapshot_blob_hash,
                    artifact.snapshot_blob_hash
                );
                assert_eq!(
                    buffer_as_slice(&restored_artifact.canonical_state_bytes),
                    buffer_as_slice(&artifact.canonical_state_bytes),
                    "{golden_id} canonical state bytes"
                );
                if golden_id == "empty" {
                    let kernel_goldens = parse_json(BLOCK_KERNEL_GOLDENS);
                    let empty_kernel = json_case(&kernel_goldens, "cases", "empty-v4");
                    assert_eq!(
                        buffer_as_slice(&artifact.canonical_state_bytes),
                        hex_to_bytes(empty_kernel["canonical_state_hex"].as_str().unwrap())
                            .as_slice()
                    );
                }

                arca_buffer_free(&mut source_text);
                arca_buffer_free(&mut restored_text);
                arca_snapshot_artifact_free(&mut artifact);
                arca_snapshot_artifact_free(&mut restored_artifact);
                assert_eq!(arca_runtime_destroy(&mut restored), ARCA_STATUS_OK);
                assert_eq!(arca_runtime_destroy(&mut source), ARCA_STATUS_OK);
            }
        }
    }

    #[test]
    fn contract_rejection_vectors_fail_closed_at_the_c_abi_boundary() {
        let vectors = parse_json(CONTRACT_REJECTIONS);
        let actor_id = id_from_slice(actor("00000000000000000000000000000001").as_bytes());

        // `snapshot-unknown-version`: the restore entry point reports the exact
        // artifact, requested version and supported mask, and leaves no handle.
        let unknown = json_case(&vectors, "cases", "snapshot-unknown-version");
        assert_eq!(unknown["rule"].as_str(), Some("snapshot"));
        assert_eq!(unknown["expected_layer"].as_str(), Some("version"));
        let unknown_bytes = hex_to_bytes(unknown["cbor_hex"].as_str().unwrap());
        let CborValue::Map(fields) = decode_canonical(&unknown_bytes).unwrap() else {
            panic!("snapshot blob must be a map");
        };
        let requested_version = fields
            .iter()
            .find_map(|(key, value)| match (key, value) {
                (CborValue::Text(key), CborValue::Int(version))
                    if key == "snapshot_format_version" =>
                {
                    Some(u64::try_from(*version).unwrap())
                }
                _ => None,
            })
            .expect("snapshot_format_version field");
        assert_ne!(
            requested_version,
            u64::from(collab_snapshot::SNAPSHOT_FORMAT_VERSION)
        );
        let mut rejected: *mut ArcaRuntime = 0x1234usize as *mut ArcaRuntime;
        assert_eq!(
            unsafe {
                arca_runtime_from_snapshot(
                    unknown_bytes.as_ptr(),
                    unknown_bytes.len() as u64,
                    actor_id,
                    &mut rejected,
                )
            },
            ARCA_STATUS_UNSUPPORTED_ARTIFACT_VERSION
        );
        assert!(rejected.is_null());
        let mut detail = ArcaErrorDetail::default();
        assert_eq!(
            unsafe { arca_last_thread_error(&mut detail) },
            ARCA_STATUS_OK
        );
        assert_eq!(detail.status, ARCA_STATUS_UNSUPPORTED_ARTIFACT_VERSION);
        assert_eq!(detail.subcode, ARCA_SUBCODE_ARTIFACT_SNAPSHOT_BLOB);
        assert_eq!(detail.primary_value, requested_version);
        assert_eq!(
            detail.secondary_value,
            u64::from(version_mask(collab_snapshot::SNAPSHOT_FORMAT_VERSION))
        );

        // Every snapshot rejection vector is refused by the restore entry point.
        let mut snapshot_cases = 0;
        for case in vectors["cases"].as_array().unwrap() {
            if case["rule"].as_str() != Some("snapshot") {
                continue;
            }
            snapshot_cases += 1;
            let id = case["id"].as_str().unwrap();
            let bytes = hex_to_bytes(case["cbor_hex"].as_str().unwrap());
            let mut restored: *mut ArcaRuntime = 0x1234usize as *mut ArcaRuntime;
            let status = unsafe {
                arca_runtime_from_snapshot(
                    bytes.as_ptr(),
                    bytes.len() as u64,
                    actor_id,
                    &mut restored,
                )
            };
            assert_ne!(status, ARCA_STATUS_OK, "{id}");
            assert!(restored.is_null(), "{id}");
            let mut detail = ArcaErrorDetail::default();
            assert_eq!(
                unsafe { arca_last_thread_error(&mut detail) },
                ARCA_STATUS_OK
            );
            assert_eq!(detail.status, status, "{id}");
            // Layers that declare a typed error map to its status; the
            // canonical, schema and malformed layers only declare rejection.
            match (
                case["expected_layer"].as_str().unwrap(),
                case["expected_error"].as_str(),
            ) {
                ("version", _) => {
                    assert_eq!(status, ARCA_STATUS_UNSUPPORTED_ARTIFACT_VERSION, "{id}");
                    assert_eq!(detail.subcode, ARCA_SUBCODE_ARTIFACT_SNAPSHOT_BLOB, "{id}");
                }
                ("semantic", Some("Codec")) => {
                    assert_eq!(status, ARCA_STATUS_CODEC_ERROR, "{id}");
                }
                // RM4.5 R2c: the oversized dataset cell is refused by the generic envelope admission.
                ("semantic", Some("InvalidComponentEnvelope")) => {
                    assert_eq!(status, ARCA_STATUS_COMPONENT_KERNEL_ERROR, "{id}");
                    assert_eq!(detail.subcode, ARCA_SUBCODE_KERNEL_INVALID_ENVELOPE, "{id}");
                }
                ("canonical" | "schema" | "malformed", _) => {}
                (layer, error) => panic!("unhandled snapshot rejection {id}: {layer} {error:?}"),
            }
        }
        assert!(snapshot_cases > 1);

        // `change-unknown-version`: a change body of an unknown version is
        // refused by the apply entry point without touching the replica.
        let unknown_change = json_case(&vectors, "cases", "change-unknown-version");
        assert_eq!(unknown_change["rule"].as_str(), Some("change-body"));
        let change_bytes = hex_to_bytes(unknown_change["cbor_hex"].as_str().unwrap());
        let CborValue::Array(body) = decode_canonical(&change_bytes).unwrap() else {
            panic!("change body must be an array");
        };
        let CborValue::Int(requested_change_version) = body[0] else {
            panic!("change body version must be an integer");
        };
        let mut replica = ptr::null_mut();
        assert_eq!(
            unsafe {
                arca_runtime_new(
                    ArcaId16::default(),
                    ArcaId16::default(),
                    actor_id,
                    &mut replica,
                )
            },
            ARCA_STATUS_OK
        );
        let mut before = ArcaHash32::default();
        assert_eq!(
            unsafe { arca_runtime_state_hash(replica, &mut before) },
            ARCA_STATUS_OK
        );
        let mut apply = ArcaApplyResult {
            accepted_changes: 7,
            pending_changes: 7,
            ..ArcaApplyResult::default()
        };
        assert_eq!(
            unsafe {
                arca_runtime_apply_change(
                    replica,
                    change_bytes.as_ptr(),
                    change_bytes.len() as u64,
                    &mut apply,
                )
            },
            ARCA_STATUS_UNSUPPORTED_ARTIFACT_VERSION
        );
        assert_eq!(apply.accepted_changes, 0);
        assert_eq!(apply.pending_changes, 0);
        assert!(apply.patch_list_cbor.owner.is_null());
        let mut detail = ArcaErrorDetail::default();
        assert_eq!(
            unsafe { arca_runtime_last_error(replica, &mut detail) },
            ARCA_STATUS_OK
        );
        assert_eq!(detail.status, ARCA_STATUS_UNSUPPORTED_ARTIFACT_VERSION);
        assert_eq!(detail.subcode, ARCA_SUBCODE_ARTIFACT_CHANGE_BODY);
        assert_eq!(
            detail.primary_value,
            u64::try_from(requested_change_version).unwrap()
        );
        assert_eq!(
            detail.secondary_value,
            u64::from(version_mask(collab_types::CHANGE_FORMAT_VERSION))
        );
        let mut after = ArcaHash32::default();
        assert_eq!(
            unsafe { arca_runtime_state_hash(replica, &mut after) },
            ARCA_STATUS_OK
        );
        assert_eq!(after, before);
        assert_eq!(
            unsafe { arca_runtime_destroy(&mut replica) },
            ARCA_STATUS_OK
        );
    }

    /// One case of block-kernel-v4-goldens.json. The file holds an array of cases keyed by `id`
    /// (RM4.4 run 6: the reader indexed an object, which the file has never been).
    fn block_kernel_case(id: &str) -> serde_json::Value {
        parse_json(BLOCK_KERNEL_GOLDENS)["cases"]
            .as_array()
            .unwrap()
            .iter()
            .find(|case| case["id"] == id)
            .unwrap_or_else(|| panic!("block-kernel case {id}"))
            .clone()
    }

    #[test]
    fn component_registry_identity_reports_the_official_registry() {
        let official = ComponentRegistry::official();
        // The official hash is compared by value with the golden registry hash and with the pin of
        // the official file, never with itself (RM4.4 run 8, R5a).
        let official_hash = collab_snapshot::kernel::official_registry_sha256();
        assert_eq!(
            official_hash.to_vec(),
            hex_to_bytes(
                block_kernel_case("empty-v4")["registry_hash"]
                    .as_str()
                    .unwrap()
            )
        );
        assert_eq!(
            official_hash.to_vec(),
            hex_to_bytes(
                parse_json(CONTRACT_VERSIONS)["supporting_profiles"]["component-registry-official"]
                    ["sha256"]
                    .as_str()
                    .unwrap()
            )
        );
        assert_eq!(
            official.canonical_bytes().unwrap(),
            hex_to_bytes(
                block_kernel_case("empty-v4")["registry_hex"]
                    .as_str()
                    .unwrap()
            )
        );

        let zero = ArcaId16::default();
        let actor_id = id_from_slice(actor("00000000000000000000000000000001").as_bytes());
        let mut created = ptr::null_mut();
        assert_eq!(
            unsafe { arca_runtime_new(zero, zero, actor_id, &mut created) },
            ARCA_STATUS_OK
        );
        let populated = snapshot_golden("populated");
        let mut restored = ptr::null_mut();
        assert_eq!(
            unsafe {
                arca_runtime_from_snapshot(
                    populated.snapshot_blob_bytes.as_ptr(),
                    populated.snapshot_blob_bytes.len() as u64,
                    actor_id,
                    &mut restored,
                )
            },
            ARCA_STATUS_OK
        );

        for mut runtime in [created, restored] {
            let mut hash = ArcaHash32 { bytes: [0xa5; 32] };
            assert_eq!(
                unsafe { arca_runtime_official_registry_sha256(runtime, &mut hash) },
                ARCA_STATUS_OK
            );
            assert_eq!(
                hash.bytes,
                collab_snapshot::kernel::official_registry_sha256()
            );
            assert_eq!(
                unsafe { arca_runtime_official_registry_sha256(runtime, ptr::null_mut()) },
                ARCA_STATUS_NULL_POINTER
            );
            let mut detail = ArcaErrorDetail::default();
            assert_eq!(
                unsafe { arca_last_thread_error(&mut detail) },
                ARCA_STATUS_OK
            );
            assert_eq!(detail.status, ARCA_STATUS_NULL_POINTER);
            assert_eq!(
                unsafe { arca_runtime_destroy(&mut runtime) },
                ARCA_STATUS_OK
            );
        }
    }

    #[test]
    fn concurrent_same_handle_access_returns_handle_busy_without_clobbering_owner_error() {
        let mut runtime = ptr::null_mut();
        assert_eq!(
            unsafe {
                arca_runtime_new(
                    ArcaId16::default(),
                    ArcaId16::default(),
                    ArcaId16 { bytes: [1; 16] },
                    &mut runtime,
                )
            },
            ARCA_STATUS_OK
        );

        let enter_barrier = Arc::new(Barrier::new(2));
        let release_barrier = Arc::new(Barrier::new(2));
        let runtime_addr = runtime as usize;

        let enter_clone = Arc::clone(&enter_barrier);
        let release_clone = Arc::clone(&release_barrier);
        let holder = thread::spawn(move || {
            let rt = runtime_addr as *mut ArcaRuntime;
            let status = with_runtime_exclusive(rt, |_doc| {
                enter_clone.wait();
                release_clone.wait();
                Err(ArcaErrorDetail::with_subcode(
                    ARCA_STATUS_INVALID_RANGE,
                    ARCA_SUBCODE_RANGE_INVALID_RANGE,
                    42,
                    10,
                ))
            });
            assert_eq!(status, ARCA_STATUS_INVALID_RANGE);
        });

        enter_barrier.wait();

        // While `holder` holds the executor lock, every lock-acquiring call on
        // the same handle must fail immediately with `ARCA_STATUS_HANDLE_BUSY`
        // and record it in the contending thread's thread-local error slot.
        let mut text_buf = ArcaByteBuffer::empty();
        assert_eq!(
            unsafe { arca_runtime_visible_text(runtime, ArcaId16::default(), &mut text_buf) },
            ARCA_STATUS_HANDLE_BUSY
        );
        let mut thread_err = ArcaErrorDetail::default();
        assert_eq!(
            unsafe { arca_last_thread_error(&mut thread_err) },
            ARCA_STATUS_OK
        );
        assert_eq!(thread_err.status, ARCA_STATUS_HANDLE_BUSY);

        let mut busy_detail = ArcaErrorDetail::default();
        assert_eq!(
            unsafe { arca_runtime_last_error(runtime, &mut busy_detail) },
            ARCA_STATUS_HANDLE_BUSY
        );

        // `arca_runtime_destroy` must also refuse to free a busy handle.
        let mut attempt_destroy = runtime;
        assert_eq!(
            unsafe { arca_runtime_destroy(&mut attempt_destroy) },
            ARCA_STATUS_HANDLE_BUSY
        );
        assert_eq!(attempt_destroy, runtime);

        // `arca_runtime_is_poisoned` does not contend on the lock.
        let mut poisoned_flag = 99u8;
        assert_eq!(
            unsafe { arca_runtime_is_poisoned(runtime, &mut poisoned_flag) },
            ARCA_STATUS_OK
        );
        assert_eq!(poisoned_flag, 0);

        release_barrier.wait();
        holder.join().unwrap();

        // The holder's `last_error` (`ARCA_STATUS_INVALID_RANGE`, primary 42)
        // was never clobbered by the contending thread's `HANDLE_BUSY`.
        let mut holder_detail = ArcaErrorDetail::default();
        assert_eq!(
            unsafe { arca_runtime_last_error(runtime, &mut holder_detail) },
            ARCA_STATUS_OK
        );
        assert_eq!(holder_detail.status, ARCA_STATUS_INVALID_RANGE);
        assert_eq!(holder_detail.primary_value, 42);
        assert_eq!(holder_detail.secondary_value, 10);

        assert_eq!(
            unsafe { arca_runtime_destroy(&mut runtime) },
            ARCA_STATUS_OK
        );
        assert!(runtime.is_null());
    }

    #[test]
    fn concurrent_readers_share_same_handle_without_handle_busy_while_blocking_writers_and_destroy()
    {
        let mut runtime = ptr::null_mut();
        let actor_id = ArcaId16 { bytes: [0x22; 16] };
        assert_eq!(
            unsafe {
                arca_runtime_new(
                    ArcaId16 { bytes: [0x10; 16] },
                    ArcaId16 { bytes: [0x20; 16] },
                    actor_id,
                    &mut runtime,
                )
            },
            ARCA_STATUS_OK
        );
        let text_id = unsafe { create_root_text(runtime) };
        let payload = b"concurrent-shared-readers";
        let mut seed_commit = ArcaCommitResult::default();
        assert_eq!(
            unsafe {
                arca_runtime_insert_text(
                    runtime,
                    text_id,
                    0,
                    payload.as_ptr(),
                    payload.len() as u64,
                    &mut seed_commit,
                )
            },
            ARCA_STATUS_OK
        );
        let expected_hash = seed_commit.state_hash;
        unsafe { arca_commit_result_free(&mut seed_commit) };

        // 1. Four concurrent reader threads hammer the SAME `*const ArcaRuntime` handle
        // simultaneously across `snapshot`, `read`, `visible_text`, and `state_hash`
        // with zero `ARCA_STATUS_HANDLE_BUSY` errors.
        let start_barrier = Arc::new(Barrier::new(4));
        let runtime_addr = runtime as usize;
        let mut readers = Vec::new();
        for _ in 0..4 {
            let barrier = Arc::clone(&start_barrier);
            readers.push(thread::spawn(move || unsafe {
                let rt = runtime_addr as *const ArcaRuntime;
                let root_texts_query = [0x81u8, 0x06];
                barrier.wait();
                for _ in 0..32 {
                    let mut snap = ArcaSnapshotArtifact::default();
                    assert_eq!(
                        arca_runtime_snapshot(rt, &mut snap),
                        ARCA_STATUS_OK,
                        "concurrent arca_runtime_snapshot must not return HANDLE_BUSY"
                    );
                    assert_eq!(snap.kernel_state_hash, expected_hash);
                    arca_snapshot_artifact_free(&mut snap);

                    let mut view = ArcaByteBuffer::empty();
                    assert_eq!(
                        arca_runtime_read(
                            rt,
                            root_texts_query.as_ptr(),
                            root_texts_query.len() as u64,
                            &mut view,
                        ),
                        ARCA_STATUS_OK,
                        "concurrent arca_runtime_read must not return HANDLE_BUSY"
                    );
                    assert_eq!(view.len, 18);
                    arca_buffer_free(&mut view);

                    let mut vis = ArcaByteBuffer::empty();
                    assert_eq!(
                        arca_runtime_visible_text(rt, text_id, &mut vis),
                        ARCA_STATUS_OK,
                        "concurrent arca_runtime_visible_text must not return HANDLE_BUSY"
                    );
                    assert_eq!(buffer_as_slice(&vis), payload);
                    arca_buffer_free(&mut vis);

                    let mut hash = ArcaHash32::default();
                    assert_eq!(
                        arca_runtime_state_hash(rt, &mut hash),
                        ARCA_STATUS_OK,
                        "concurrent arca_runtime_state_hash must not return HANDLE_BUSY"
                    );
                    assert_eq!(hash, expected_hash);
                }
            }));
        }
        for reader in readers {
            reader.join().unwrap();
        }

        // 2. Deterministic overlap check: while one reader holds a shared read guard,
        // another thread's read calls (`visible_text`, `read`, `last_error`) succeed,
        // whereas `insert_text` and `destroy` immediately fail closed with `HANDLE_BUSY`
        // without freeing the handle or clobbering `handle.last_error`.
        // Record a known handle error first so we can verify contending writer/destroy
        // calls do not clobber `handle.last_error` while a reader finishes cleanly or errors.
        let enter_read = Arc::new(Barrier::new(2));
        let release_read = Arc::new(Barrier::new(2));
        let enter_clone = Arc::clone(&enter_read);
        let release_clone = Arc::clone(&release_read);
        let reader_holder = thread::spawn(move || {
            let rt = runtime_addr as *const ArcaRuntime;
            let status = with_test_shared_guard(rt, |doc| {
                assert_eq!(
                    doc.visible_text(TextId::from_bytes(text_id.bytes)),
                    "concurrent-shared-readers"
                );
                enter_clone.wait();
                release_clone.wait();
                Err(ArcaErrorDetail::with_subcode(
                    ARCA_STATUS_INVALID_RANGE,
                    ARCA_SUBCODE_RANGE_UNKNOWN_ATOM,
                    77,
                    88,
                ))
            });
            assert_eq!(status, ARCA_STATUS_INVALID_RANGE);
        });

        enter_read.wait();

        // Concurrent read while `reader_holder` holds the read guard -> OK!
        let mut concurrent_vis = ArcaByteBuffer::empty();
        assert_eq!(
            unsafe { arca_runtime_visible_text(runtime, text_id, &mut concurrent_vis) },
            ARCA_STATUS_OK
        );
        assert_eq!(unsafe { buffer_as_slice(&concurrent_vis) }, payload);
        unsafe { arca_buffer_free(&mut concurrent_vis) };

        let root_texts_query = [0x81u8, 0x06];
        let mut concurrent_view = ArcaByteBuffer::empty();
        assert_eq!(
            unsafe {
                arca_runtime_read(
                    runtime,
                    root_texts_query.as_ptr(),
                    root_texts_query.len() as u64,
                    &mut concurrent_view,
                )
            },
            ARCA_STATUS_OK
        );
        unsafe { arca_buffer_free(&mut concurrent_view) };

        let mut concurrent_err = ArcaErrorDetail::default();
        assert_eq!(
            unsafe { arca_runtime_last_error(runtime, &mut concurrent_err) },
            ARCA_STATUS_OK
        );

        // Concurrent write while `reader_holder` holds a read guard -> HANDLE_BUSY!
        let mut blocked_commit = ArcaCommitResult::default();
        assert_eq!(
            unsafe {
                arca_runtime_insert_text(runtime, text_id, 0, b"x".as_ptr(), 1, &mut blocked_commit)
            },
            ARCA_STATUS_HANDLE_BUSY
        );
        let mut thread_err = ArcaErrorDetail::default();
        assert_eq!(
            unsafe { arca_last_thread_error(&mut thread_err) },
            ARCA_STATUS_OK
        );
        assert_eq!(thread_err.status, ARCA_STATUS_HANDLE_BUSY);

        // Concurrent destroy while `reader_holder` holds a read guard -> HANDLE_BUSY!
        let mut attempt_destroy = runtime;
        assert_eq!(
            unsafe { arca_runtime_destroy(&mut attempt_destroy) },
            ARCA_STATUS_HANDLE_BUSY
        );
        assert_eq!(attempt_destroy, runtime);

        release_read.wait();
        reader_holder.join().unwrap();

        // `reader_holder`'s error was recorded cleanly without interference from the
        // contending writer/destroy `HANDLE_BUSY` calls.
        let mut after_err = ArcaErrorDetail::default();
        assert_eq!(
            unsafe { arca_runtime_last_error(runtime, &mut after_err) },
            ARCA_STATUS_OK
        );
        assert_eq!(after_err.status, ARCA_STATUS_INVALID_RANGE);
        assert_eq!(after_err.subcode, ARCA_SUBCODE_RANGE_UNKNOWN_ATOM);
        assert_eq!(after_err.primary_value, 77);
        assert_eq!(after_err.secondary_value, 88);

        assert_eq!(
            unsafe { arca_runtime_destroy(&mut runtime) },
            ARCA_STATUS_OK
        );
        assert!(runtime.is_null());
    }

    #[test]
    fn caught_panic_poisons_handle_and_blocks_subsequent_operations() {
        let mut runtime = ptr::null_mut();
        assert_eq!(
            unsafe {
                arca_runtime_new(
                    ArcaId16::default(),
                    ArcaId16::default(),
                    ArcaId16 { bytes: [7; 16] },
                    &mut runtime,
                )
            },
            ARCA_STATUS_OK
        );

        let mut poisoned = 99u8;
        assert_eq!(
            unsafe { arca_runtime_is_poisoned(runtime, &mut poisoned) },
            ARCA_STATUS_OK
        );
        assert_eq!(poisoned, 0);

        let panic_status = with_runtime_exclusive(runtime, |_doc| {
            panic!("synthetic panic inside executor guard");
        });
        assert_eq!(panic_status, ARCA_STATUS_PANIC);

        assert_eq!(
            unsafe { arca_runtime_is_poisoned(runtime, &mut poisoned) },
            ARCA_STATUS_OK
        );
        assert_eq!(poisoned, 1);

        let mut last_err = ArcaErrorDetail::default();
        assert_eq!(
            unsafe { arca_runtime_last_error(runtime, &mut last_err) },
            ARCA_STATUS_OK
        );
        assert_eq!(last_err.status, ARCA_STATUS_PANIC);

        // Subsequent operations fail closed with `ARCA_STATUS_HANDLE_POISONED`.
        let mut commit = ArcaCommitResult::default();
        assert_eq!(
            unsafe {
                arca_runtime_insert_text(
                    runtime,
                    ArcaId16::default(),
                    0,
                    b"after-panic".as_ptr(),
                    11,
                    &mut commit,
                )
            },
            ARCA_STATUS_HANDLE_POISONED
        );
        let mut snap = ArcaSnapshotArtifact::default();
        assert_eq!(
            unsafe { arca_runtime_snapshot(runtime, &mut snap) },
            ARCA_STATUS_HANDLE_POISONED
        );

        // Teardown still succeeds cleanly on a poisoned handle.
        assert_eq!(
            unsafe { arca_runtime_destroy(&mut runtime) },
            ARCA_STATUS_OK
        );
        assert!(runtime.is_null());
    }

    #[test]
    fn host_entry_points_share_the_executor_rules_of_the_typed_entry_points() {
        unsafe {
            let mut runtime = ptr::null_mut();
            assert_eq!(
                arca_runtime_new(
                    ArcaId16::default(),
                    ArcaId16::default(),
                    ArcaId16 { bytes: [3; 16] },
                    &mut runtime
                ),
                ARCA_STATUS_OK
            );
            // CreateRootText as a host command: it names no identity, so the same bytes run on
            // every handle.
            let command = collab_history::encode_host_step(&Command::CreateRootText).unwrap();
            let calls = |runtime: *mut ArcaRuntime| -> [ArcaStatusCode; 3] {
                let mut result = ArcaCommitResult::default();
                let first = arca_runtime_transact_host_command(
                    runtime,
                    1,
                    command.as_ptr(),
                    command.len() as u64,
                    &mut result,
                );
                arca_commit_result_free(&mut result);
                let (mut patches, mut created) = (ArcaByteBuffer::empty(), ArcaByteBuffer::empty());
                let second = arca_runtime_execute_host_command(
                    runtime,
                    1,
                    command.as_ptr(),
                    command.len() as u64,
                    &mut patches,
                    &mut created,
                );
                let mut profiles = ArcaByteBuffer::empty();
                let third = arca_runtime_state_profiles(runtime, &mut profiles);
                arca_buffer_free(&mut profiles);
                [first, second, third]
            };

            // A call observed in flight reports HANDLE_BUSY without touching the state.
            {
                let guard = (*runtime).runtime.write().unwrap();
                assert_eq!(calls(runtime), [ARCA_STATUS_HANDLE_BUSY; 3]);
                drop(guard);
            }
            assert_eq!(
                calls(runtime),
                [
                    ARCA_STATUS_OK,
                    ARCA_STATUS_UNKNOWN_TRANSACTION,
                    ARCA_STATUS_OK
                ]
            );

            // A poisoned handle fails closed on every generic entry point.
            (*runtime).poisoned.store(true, Ordering::Release);
            assert_eq!(calls(runtime), [ARCA_STATUS_HANDLE_POISONED; 3]);
            assert_eq!(arca_runtime_destroy(&mut runtime), ARCA_STATUS_OK);
        }
    }

    #[test]
    fn distinct_handles_execute_concurrently_across_threads() {
        let mut handles = Vec::new();
        for thread_idx in 0u8..4 {
            handles.push(thread::spawn(move || unsafe {
                let mut rt = ptr::null_mut();
                let actor = ArcaId16 {
                    bytes: [thread_idx + 1; 16],
                };
                assert_eq!(
                    arca_runtime_new(ArcaId16::default(), ArcaId16::default(), actor, &mut rt),
                    ARCA_STATUS_OK
                );
                // Each handle creates its own root text and reads the identity that it reports.
                let text_id = create_root_text(rt);
                let mut commit = ArcaCommitResult::default();
                assert_eq!(
                    arca_runtime_insert_text(rt, text_id, 0, b"parallel".as_ptr(), 8, &mut commit,),
                    ARCA_STATUS_OK
                );
                thread::sleep(Duration::from_millis(1));
                let mut visible = ArcaByteBuffer::empty();
                assert_eq!(
                    arca_runtime_visible_text(rt, text_id, &mut visible),
                    ARCA_STATUS_OK
                );
                let slice = slice::from_raw_parts(visible.ptr, visible.len as usize);
                assert_eq!(slice, b"parallel");
                arca_buffer_free(&mut visible);
                arca_commit_result_free(&mut commit);
                assert_eq!(arca_runtime_destroy(&mut rt), ARCA_STATUS_OK);
            }));
        }
        for handle in handles {
            handle.join().unwrap();
        }
    }

    /// RM4.5 R5: the typed entry points and command kinds for a block, a dataset, a cell, and a
    /// view are gone from every artifact that names the ABI: the header and its Swift copy, the
    /// manifest, and the IDL. Each artifact is checked on its own, so a name that survives in one
    /// of them (a stale header copy, an IDL case) fails here.
    #[test]
    fn removed_typed_component_surface_is_named_by_no_abi_artifact() {
        let removed = [
            "arca_runtime_create_text_block",
            "arca_runtime_create_dataset",
            "arca_runtime_set_dataset_cell",
            "arca_runtime_create_table_view",
            "arca_runtime_create_chart_view",
            "ARCA_COMMAND_CREATE_TEXT_BLOCK",
            "ARCA_COMMAND_CREATE_DATASET",
            "ARCA_COMMAND_SET_DATASET_CELL",
            "ARCA_COMMAND_CREATE_TABLE_VIEW",
            "ARCA_COMMAND_CREATE_CHART_VIEW",
            "ArcaDatasetField",
            "fields_ptr",
            "fields_len",
            "CreateTextBlock",
            "CreateDataset",
            "SetDatasetCell",
            "CreateTableView",
            "CreateChartView",
        ];
        let artifacts = [
            ("the C header", include_str!("../include/arcanine_ffi.h")),
            (
                "the Swift copy of the C header",
                include_str!("../../../../connectors/swiftui/include/arcanine_ffi.h"),
            ),
            ("the native ABI manifest", NATIVE_ABI_MANIFEST),
            ("the core IDL", include_str!("../../../../api/core.idl")),
        ];
        for (artifact, text) in artifacts {
            for name in removed {
                assert!(
                    !text.contains(name),
                    "{artifact} must not name the removed typed symbol {name}"
                );
            }
        }
        assert_eq!(
            include_str!("../include/arcanine_ffi.h"),
            include_str!("../../../../connectors/swiftui/include/arcanine_ffi.h"),
            "the two copies of the C header must stay byte-identical"
        );
    }

    /// RM4.5 F2 item 2: the runtime derives the identity of a comment thread, so the host passes
    /// none. The function, the command kind 5, and every artifact that declares them name no comment
    /// identifier, and kind 5 carries its text identifier in `primary_id` like kinds 1 to 4.
    #[test]
    fn create_text_comment_declares_no_comment_identifier_in_any_abi_artifact() {
        /// The text between the first `name(` and the next `)`.
        fn parameters<'a>(text: &'a str, name: &str) -> &'a str {
            let start = text
                .find(&format!("{name}("))
                .unwrap_or_else(|| panic!("{name} must be declared"));
            let rest = &text[start + name.len()..];
            &rest[..rest.find(')').expect("a parameter list ends")]
        }
        for (artifact, text) in [
            ("the C header", include_str!("../include/arcanine_ffi.h")),
            (
                "the Swift copy of the C header",
                include_str!("../../../../connectors/swiftui/include/arcanine_ffi.h"),
            ),
        ] {
            let function = parameters(text, "arca_runtime_create_text_comment");
            assert!(
                !function.contains("comment_id") && function.matches("ArcaId16").count() == 1,
                "{artifact} declares arca_runtime_create_text_comment with the text identifier only"
            );
        }

        let manifest = parse_json(NATIVE_ABI_MANIFEST);
        let function = manifest["symbols"]
            .as_array()
            .unwrap()
            .iter()
            .find(|symbol| symbol["name"] == "arca_runtime_create_text_comment")
            .expect("the manifest lists the function");
        let names: Vec<&str> = function["params"]
            .as_array()
            .unwrap()
            .iter()
            .map(|param| param["name"].as_str().unwrap())
            .collect();
        assert_eq!(names[..3], ["runtime", "text_id", "start_scalar"]);
        assert!(!names.contains(&"comment_id"));
        let command = manifest["structs"]
            .as_array()
            .unwrap()
            .iter()
            .find(|entry| entry["name"] == "ArcaCommand")
            .expect("the manifest lists ArcaCommand");
        let fields: Vec<&str> = command["fields"]
            .as_array()
            .unwrap()
            .iter()
            .map(|field| field["name"].as_str().unwrap())
            .collect();
        assert!(
            !fields.contains(&"secondary_id"),
            "no command kind reads secondary_id, so ArcaCommand does not carry it"
        );

        let idl = include_str!("../../../../api/core.idl");
        let case = &idl[idl.find("CreateTextComment {").expect("the IDL case")..];
        let case = &case[..case.find("};").unwrap()];
        assert!(!case.contains("CommentId") && !case.contains("comment_id"));
    }

    /// RM4.5 F2 item 3: the layout record that a host verifies on first use equals the structs of
    /// this build and the manifest, and a bad pointer is reported like every other entry point.
    #[test]
    fn abi_layout_reports_the_struct_sizes_that_changed_in_rm4_5() {
        assert_eq!(
            unsafe { arca_abi_layout(ptr::null_mut()) },
            ARCA_STATUS_NULL_POINTER
        );
        let mut layout = ArcaAbiLayout {
            command_size: 7,
            commit_result_size: 7,
        };
        assert_eq!(unsafe { arca_abi_layout(&mut layout) }, ARCA_STATUS_OK);
        assert_eq!(layout.command_size as usize, size_of::<ArcaCommand>());
        assert_eq!(
            layout.commit_result_size as usize,
            size_of::<ArcaCommitResult>()
        );
        let manifest = parse_json(NATIVE_ABI_MANIFEST);
        let manifest_size = |name: &str| -> u64 {
            manifest["structs"]
                .as_array()
                .unwrap()
                .iter()
                .find(|entry| entry["name"] == name)
                .unwrap_or_else(|| panic!("the manifest lists {name}"))["size"]
                .as_u64()
                .unwrap()
        };
        assert_eq!(u64::from(layout.command_size), manifest_size("ArcaCommand"));
        assert_eq!(
            u64::from(layout.commit_result_size),
            manifest_size("ArcaCommitResult")
        );
        assert_eq!(manifest_size("ArcaAbiLayout"), 8);
        // The header carries the same two sizes as static asserts, and declares the entry point.
        let header = include_str!("../include/arcanine_ffi.h");
        assert!(header.contains("arca_status_t arca_abi_layout("));
        assert!(header.contains("sizeof(ArcaAbiLayout) == 8u"));
        assert!(header.contains("sizeof(ArcaCommand) == 112u"));
        assert!(header.contains("sizeof(ArcaCommitResult) == 144u"));
    }

    /// RM7a (SW3): the SwiftUI connector links the static `CArca9FFI.xcframework`, so the
    /// dynamic loader (`loader.c`), its generated symbol table, and the C source target are gone;
    /// the generator emits only the two byte-identical header copies; and the Swift module map
    /// staged into the XCFramework exposes exactly that header.
    #[test]
    fn swift_connector_links_the_static_library_without_a_dynamic_loader() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
        for removed_target in [
            "connectors/swiftui/Sources/CArcaNineFFI",
            "connectors/swiftui/Sources/CArca9FFI",
        ] {
            assert!(
                !root.join(removed_target).exists(),
                "{removed_target} must not exist"
            );
        }
        let generator = std::fs::read_to_string(root.join("tools/generate_native_abi.py"))
            .expect("tools/generate_native_abi.py");
        for removed in [
            "SWIFT_LOADER_INC_REL",
            "render_swift_loader_inc",
            "resolve_sym",
            "dlopen",
        ] {
            assert!(
                !generator.contains(removed),
                "the generator must not emit the dynamic loader ({removed})"
            );
        }
        let module_map = include_str!("../../../../connectors/swiftui/include/module.modulemap");
        assert!(module_map.contains("module CArca9FFI"));
        assert!(module_map.contains("header \"arcanine_ffi.h\""));
        assert_eq!(
            parse_json(NATIVE_ABI_MANIFEST)["symbols"]
                .as_array()
                .unwrap()
                .len(),
            87
        );
    }

    #[test]
    fn header_and_manifest_match_rust_abi_v1_surface() {
        let header = include_str!("../include/arcanine_ffi.h");
        let manifest = NATIVE_ABI_MANIFEST;

        let symbols = [
            "arca_abi_version",
            "arca_abi_check_version",
            "arca_abi_capabilities",
            "arca_abi_layout",
            "arca_status_message",
            "arca_status_code_name",
            "arca_last_thread_error",
            "arca_runtime_last_error",
            "arca_runtime_is_poisoned",
            "arca_runtime_new",
            "arca_runtime_from_snapshot",
            "arca_runtime_destroy",
            "arca_runtime_free",
            "arca_runtime_document_id",
            "arca_runtime_scope_id",
            "arca_runtime_actor_id",
            "arca_runtime_insert_text",
            "arca_runtime_delete_text",
            "arca_runtime_set_mark",
            "arca_runtime_clear_mark",
            "arca_runtime_create_text_comment",
            "arca_runtime_begin_transaction",
            "arca_runtime_execute_command",
            "arca_runtime_execute_host_command",
            "arca_runtime_commit_transaction",
            "arca_runtime_abort_transaction",
            "arca_runtime_transact",
            "arca_runtime_transact_host_command",
            "arca_runtime_transact_projected_host_command",
            "arca_runtime_undo_change",
            "arca_runtime_can_undo",
            "arca_runtime_can_redo",
            "arca_runtime_close_undo_group",
            "arca_runtime_undo",
            "arca_runtime_redo",
            "arca_runtime_anchor_at",
            "arca_runtime_resolve_anchor",
            "arca_runtime_resolve_comment_range",
            "arca_runtime_text_block_order",
            "arca_runtime_table_projection",
            "arca_runtime_chart_projection",
            "arca_runtime_apply_change",
            "arca_runtime_apply_changes",
            "arca_runtime_apply_changes_projected",
            "arca_runtime_projection_cursor",
            "arca_runtime_projection_snapshot",
            "arca_validate_patch_batch",
            "arca_runtime_visible_text",
            "arca_runtime_state_hash",
            "arca_runtime_official_registry_sha256",
            "arca_runtime_state_profiles",
            "arca_runtime_registry_keys",
            "arca_runtime_read",
            "arca_runtime_snapshot",
            "arca_buffer_free",
            "arca_commit_result_free",
            "arca_apply_result_free",
            "arca_snapshot_artifact_free",
            "arca_runtime_set_authoring_privileges",
            "arca_runtime_has_structural_privilege",
            "arca_runtime_last_error_message",
            "arca_runtime_budget_report",
            "arca_runtime_tombstone_subtree_deferred_hash",
            "arca_runtime_undo_depth",
            "arca_runtime_redo_depth",
            "arca_runtime_undo_mark",
            "arca_runtime_undo_to_mark_deferred_hash",
            "arca_runtime_commit_transaction_deferred_hash",
            "arca_runtime_transact_host_command_deferred_hash",
            "arca_runtime_apply_changes_deferred_hash",
            "arca_runtime_undo_deferred_hash",
            "arca_runtime_redo_deferred_hash",
            "arca_runtime_commit_transaction_chunked_deferred_hash",
            "arca_runtime_transact_host_command_chunked_deferred_hash",
            "arca_runtime_seed_successor_with_id_map",
            "arca_deferred_commit_result_free",
            "arca_deferred_apply_result_free",
            "arca_chunked_commit_result_free",
            "arca_undo_to_mark_result_free",
            "arca_runtime_set_principal_id",
            "arca_runtime_principal_id",
            "arca_runtime_tombstone_subtree_chunked_deferred_hash",
            "arca_runtime_exact_budget_report",
            "arca_runtime_set_origin",
            "arca_runtime_origin",
            "arca_runtime_set_acting_for",
            "arca_runtime_acting_for",
        ];
        assert_eq!(symbols.len(), 87);
        // The header, the manifest and this list declare exactly the same
        // function set: nothing missing and nothing left over.
        let expected: BTreeSet<String> = symbols.iter().map(|sym| sym.to_string()).collect();
        assert_eq!(expected.len(), symbols.len());
        assert_eq!(header_function_names(header), expected);
        let manifest_json = parse_json(manifest);
        let manifest_symbols: Vec<&str> = manifest_json["symbols"]
            .as_array()
            .expect("manifest symbols")
            .iter()
            .map(|symbol| symbol["name"].as_str().unwrap())
            .collect();
        assert_eq!(manifest_symbols, symbols);

        let structs = [
            ("ArcaId16", size_of::<ArcaId16>(), align_of::<ArcaId16>()),
            (
                "ArcaByteSlice",
                size_of::<ArcaByteSlice>(),
                align_of::<ArcaByteSlice>(),
            ),
            (
                "ArcaHash32",
                size_of::<ArcaHash32>(),
                align_of::<ArcaHash32>(),
            ),
            (
                "ArcaAbiVersion",
                size_of::<ArcaAbiVersion>(),
                align_of::<ArcaAbiVersion>(),
            ),
            (
                "ArcaAbiCapabilities",
                size_of::<ArcaAbiCapabilities>(),
                align_of::<ArcaAbiCapabilities>(),
            ),
            (
                "ArcaAbiLayout",
                size_of::<ArcaAbiLayout>(),
                align_of::<ArcaAbiLayout>(),
            ),
            (
                "ArcaErrorDetail",
                size_of::<ArcaErrorDetail>(),
                align_of::<ArcaErrorDetail>(),
            ),
            (
                "ArcaProjectionCursor",
                size_of::<ArcaProjectionCursor>(),
                align_of::<ArcaProjectionCursor>(),
            ),
            (
                "ArcaCommand",
                size_of::<ArcaCommand>(),
                align_of::<ArcaCommand>(),
            ),
            (
                "ArcaByteBuffer",
                size_of::<ArcaByteBuffer>(),
                align_of::<ArcaByteBuffer>(),
            ),
            (
                "ArcaCommitResult",
                size_of::<ArcaCommitResult>(),
                align_of::<ArcaCommitResult>(),
            ),
            (
                "ArcaApplyResult",
                size_of::<ArcaApplyResult>(),
                align_of::<ArcaApplyResult>(),
            ),
            (
                "ArcaSnapshotArtifact",
                size_of::<ArcaSnapshotArtifact>(),
                align_of::<ArcaSnapshotArtifact>(),
            ),
            (
                "ArcaDeferredCommitResult",
                size_of::<ArcaDeferredCommitResult>(),
                align_of::<ArcaDeferredCommitResult>(),
            ),
            (
                "ArcaDeferredApplyResult",
                size_of::<ArcaDeferredApplyResult>(),
                align_of::<ArcaDeferredApplyResult>(),
            ),
            (
                "ArcaChunkedCommitResult",
                size_of::<ArcaChunkedCommitResult>(),
                align_of::<ArcaChunkedCommitResult>(),
            ),
            (
                "ArcaUndoToMarkResult",
                size_of::<ArcaUndoToMarkResult>(),
                align_of::<ArcaUndoToMarkResult>(),
            ),
        ];
        assert_eq!(structs.len(), 17);
        for (name, size, align) in structs {
            assert!(
                header.contains(&format!("typedef struct {name}")),
                "header missing struct {name}"
            );
            assert!(
                header.contains(&format!("sizeof({name}) == {size}u")),
                "header missing sizeof check for {name}"
            );
            assert!(
                header.contains(&format!("ARCA_ALIGNOF({name}) == {align}u")),
                "header missing alignof check for {name}"
            );
            assert!(
                manifest.contains(&format!("\"name\": \"{name}\"")),
                "manifest missing struct {name}"
            );
        }

        // Verify 1-to-1 parity between schemas/native-abi-v1.json["constants"] and Rust consts.
        let rust_constants: &[(&str, u64)] = &[
            (
                "ARCA_PATCH_FORMAT_VERSION_V1",
                u64::from(ARCA_PATCH_FORMAT_VERSION_V1),
            ),
            (
                "ARCA_TEXT_ANCHOR_VERSION_V1",
                u64::from(ARCA_TEXT_ANCHOR_VERSION_V1),
            ),
            (
                "ARCA_PATCH_BATCH_VERSION_V1",
                u64::from(ARCA_PATCH_BATCH_VERSION_V1),
            ),
            (
                "ARCA_MARK_BOUNDARY_FIXED",
                u64::from(ARCA_MARK_BOUNDARY_FIXED),
            ),
            (
                "ARCA_MARK_BOUNDARY_EXPANDING",
                u64::from(ARCA_MARK_BOUNDARY_EXPANDING),
            ),
            (
                "ARCA_MARK_BOUNDARY_EXPLICIT",
                u64::from(ARCA_MARK_BOUNDARY_EXPLICIT),
            ),
            (
                "ARCA_ANCHOR_ASSOC_BEFORE_CONCURRENT",
                u64::from(ARCA_ANCHOR_ASSOC_BEFORE_CONCURRENT),
            ),
            (
                "ARCA_ANCHOR_ASSOC_AFTER_CONCURRENT",
                u64::from(ARCA_ANCHOR_ASSOC_AFTER_CONCURRENT),
            ),
            (
                "ARCA_COMMAND_INSERT_TEXT",
                u64::from(ARCA_COMMAND_INSERT_TEXT),
            ),
            (
                "ARCA_COMMAND_DELETE_TEXT",
                u64::from(ARCA_COMMAND_DELETE_TEXT),
            ),
            ("ARCA_COMMAND_SET_MARK", u64::from(ARCA_COMMAND_SET_MARK)),
            (
                "ARCA_COMMAND_CLEAR_MARK",
                u64::from(ARCA_COMMAND_CLEAR_MARK),
            ),
            (
                "ARCA_COMMAND_CREATE_TEXT_COMMENT",
                u64::from(ARCA_COMMAND_CREATE_TEXT_COMMENT),
            ),
            (
                "ARCA_BATCH_DISPOSITION_IGNORED_OLD",
                u64::from(ARCA_BATCH_DISPOSITION_IGNORED_OLD),
            ),
            (
                "ARCA_BATCH_DISPOSITION_APPLY",
                u64::from(ARCA_BATCH_DISPOSITION_APPLY),
            ),
        ];
        let mut manifest_constants: Vec<(&str, u64)> = Vec::new();
        for section in [
            "artifact_versions",
            "mark_boundary_modes",
            "anchor_associations",
            "command_kinds",
            "batch_dispositions",
        ] {
            for item in manifest_json["constants"][section]
                .as_array()
                .unwrap_or_else(|| panic!("constants.{section} must be an array"))
            {
                manifest_constants.push((
                    item["c_macro"].as_str().unwrap(),
                    item["value"].as_u64().unwrap(),
                ));
            }
        }
        assert_eq!(manifest_constants.as_slice(), rust_constants);

        // Verify 1-to-1 parity between schemas/native-abi-v1.json["subcodes"] and Rust consts.
        let rust_subcodes: &[(&str, u64)] = &[
            ("ARCA_SUBCODE_NONE", u64::from(ARCA_SUBCODE_NONE)),
            (
                "ARCA_SUBCODE_ID_INVALID_LENGTH",
                u64::from(ARCA_SUBCODE_ID_INVALID_LENGTH),
            ),
            (
                "ARCA_SUBCODE_ID_INVALID_HEX_LENGTH",
                u64::from(ARCA_SUBCODE_ID_INVALID_HEX_LENGTH),
            ),
            (
                "ARCA_SUBCODE_ID_INVALID_HEX_CHARACTER",
                u64::from(ARCA_SUBCODE_ID_INVALID_HEX_CHARACTER),
            ),
            (
                "ARCA_SUBCODE_RANGE_INVALID_RANGE",
                u64::from(ARCA_SUBCODE_RANGE_INVALID_RANGE),
            ),
            (
                "ARCA_SUBCODE_RANGE_UNKNOWN_CHANGE",
                u64::from(ARCA_SUBCODE_RANGE_UNKNOWN_CHANGE),
            ),
            (
                "ARCA_SUBCODE_RANGE_UNKNOWN_ATOM",
                u64::from(ARCA_SUBCODE_RANGE_UNKNOWN_ATOM),
            ),
            (
                "ARCA_SUBCODE_UNDO_GENERIC",
                u64::from(ARCA_SUBCODE_UNDO_GENERIC),
            ),
            (
                "ARCA_SUBCODE_UNDO_AVAILABLE",
                u64::from(ARCA_SUBCODE_UNDO_AVAILABLE),
            ),
            (
                "ARCA_SUBCODE_UNDO_DISABLED",
                u64::from(ARCA_SUBCODE_UNDO_DISABLED),
            ),
            (
                "ARCA_SUBCODE_UNDO_INVALID_METADATA",
                u64::from(ARCA_SUBCODE_UNDO_INVALID_METADATA),
            ),
            (
                "ARCA_SUBCODE_UNDO_UNSUPPORTED_OPERATIONS",
                u64::from(ARCA_SUBCODE_UNDO_UNSUPPORTED_OPERATIONS),
            ),
            (
                "ARCA_SUBCODE_UNDO_HISTORY_COMPACTED",
                u64::from(ARCA_SUBCODE_UNDO_HISTORY_COMPACTED),
            ),
            (
                "ARCA_SUBCODE_UNDO_UNKNOWN_CHANGE",
                u64::from(ARCA_SUBCODE_UNDO_UNKNOWN_CHANGE),
            ),
            (
                "ARCA_SUBCODE_UNDO_NO_VISIBLE_EFFECT",
                u64::from(ARCA_SUBCODE_UNDO_NO_VISIBLE_EFFECT),
            ),
            (
                "ARCA_SUBCODE_STALE_TRANSACTION",
                u64::from(ARCA_SUBCODE_STALE_TRANSACTION),
            ),
            (
                "ARCA_SUBCODE_STALE_PRECONDITION_FAILED",
                u64::from(ARCA_SUBCODE_STALE_PRECONDITION_FAILED),
            ),
            (
                "ARCA_SUBCODE_STALE_DOCUMENT_SEALED",
                u64::from(ARCA_SUBCODE_STALE_DOCUMENT_SEALED),
            ),
            (
                "ARCA_SUBCODE_STALE_UNDO_MARK_EVICTED",
                u64::from(ARCA_SUBCODE_STALE_UNDO_MARK_EVICTED),
            ),
            (
                "ARCA_SUBCODE_STALE_UNDO_MARK_STALE",
                u64::from(ARCA_SUBCODE_STALE_UNDO_MARK_STALE),
            ),
            (
                "ARCA_SUBCODE_EMPTY_OPERATIONS",
                u64::from(ARCA_SUBCODE_EMPTY_OPERATIONS),
            ),
            (
                "ARCA_SUBCODE_EMPTY_INSERT_RUN",
                u64::from(ARCA_SUBCODE_EMPTY_INSERT_RUN),
            ),
            (
                "ARCA_SUBCODE_LIMIT_CBOR_INPUT_BYTES",
                u64::from(ARCA_SUBCODE_LIMIT_CBOR_INPUT_BYTES),
            ),
            (
                "ARCA_SUBCODE_LIMIT_CBOR_NESTING_DEPTH",
                u64::from(ARCA_SUBCODE_LIMIT_CBOR_NESTING_DEPTH),
            ),
            (
                "ARCA_SUBCODE_LIMIT_CBOR_TOTAL_VALUES",
                u64::from(ARCA_SUBCODE_LIMIT_CBOR_TOTAL_VALUES),
            ),
            (
                "ARCA_SUBCODE_LIMIT_CBOR_ARRAY_ENTRIES",
                u64::from(ARCA_SUBCODE_LIMIT_CBOR_ARRAY_ENTRIES),
            ),
            (
                "ARCA_SUBCODE_LIMIT_CBOR_MAP_ENTRIES",
                u64::from(ARCA_SUBCODE_LIMIT_CBOR_MAP_ENTRIES),
            ),
            (
                "ARCA_SUBCODE_LIMIT_CBOR_BYTE_STRING_BYTES",
                u64::from(ARCA_SUBCODE_LIMIT_CBOR_BYTE_STRING_BYTES),
            ),
            (
                "ARCA_SUBCODE_LIMIT_CBOR_TEXT_STRING_BYTES",
                u64::from(ARCA_SUBCODE_LIMIT_CBOR_TEXT_STRING_BYTES),
            ),
            (
                "ARCA_SUBCODE_LIMIT_CBOR_TOTAL_PAYLOAD_BYTES",
                u64::from(ARCA_SUBCODE_LIMIT_CBOR_TOTAL_PAYLOAD_BYTES),
            ),
            (
                "ARCA_SUBCODE_LIMIT_CHANGE_BYTES",
                u64::from(ARCA_SUBCODE_LIMIT_CHANGE_BYTES),
            ),
            (
                "ARCA_SUBCODE_LIMIT_OPERATIONS_PER_CHANGE",
                u64::from(ARCA_SUBCODE_LIMIT_OPERATIONS_PER_CHANGE),
            ),
            (
                "ARCA_SUBCODE_LIMIT_DIRECT_DEPENDENCIES",
                u64::from(ARCA_SUBCODE_LIMIT_DIRECT_DEPENDENCIES),
            ),
            (
                "ARCA_SUBCODE_LIMIT_METADATA_BYTES",
                u64::from(ARCA_SUBCODE_LIMIT_METADATA_BYTES),
            ),
            (
                "ARCA_SUBCODE_LIMIT_INSERT_RUN_BYTES",
                u64::from(ARCA_SUBCODE_LIMIT_INSERT_RUN_BYTES),
            ),
            (
                "ARCA_SUBCODE_LIMIT_DELETE_INTERVALS",
                u64::from(ARCA_SUBCODE_LIMIT_DELETE_INTERVALS),
            ),
            (
                "ARCA_SUBCODE_LIMIT_PENDING_CHANGES",
                u64::from(ARCA_SUBCODE_LIMIT_PENDING_CHANGES),
            ),
            (
                "ARCA_SUBCODE_LIMIT_PENDING_BYTES",
                u64::from(ARCA_SUBCODE_LIMIT_PENDING_BYTES),
            ),
            (
                "ARCA_SUBCODE_LIMIT_DEPENDENCY_FANOUT",
                u64::from(ARCA_SUBCODE_LIMIT_DEPENDENCY_FANOUT),
            ),
            (
                "ARCA_SUBCODE_LIMIT_FRONTIER_HEADS",
                u64::from(ARCA_SUBCODE_LIMIT_FRONTIER_HEADS),
            ),
            (
                "ARCA_SUBCODE_LIMIT_SNAPSHOT_BYTES",
                u64::from(ARCA_SUBCODE_LIMIT_SNAPSHOT_BYTES),
            ),
            (
                "ARCA_SUBCODE_LIMIT_LIVE_COMPONENTS",
                u64::from(ARCA_SUBCODE_LIMIT_LIVE_COMPONENTS),
            ),
            (
                "ARCA_SUBCODE_LIMIT_TOMBSTONED_COMPONENTS",
                u64::from(ARCA_SUBCODE_LIMIT_TOMBSTONED_COMPONENTS),
            ),
            (
                "ARCA_SUBCODE_LIMIT_COMPONENT_DEFINITIONS",
                u64::from(ARCA_SUBCODE_LIMIT_COMPONENT_DEFINITIONS),
            ),
            (
                "ARCA_SUBCODE_LIMIT_SNAPSHOT_VALUES",
                u64::from(ARCA_SUBCODE_LIMIT_SNAPSHOT_VALUES),
            ),
            (
                "ARCA_SUBCODE_ARTIFACT_CHANGE_BODY",
                u64::from(ARCA_SUBCODE_ARTIFACT_CHANGE_BODY),
            ),
            (
                "ARCA_SUBCODE_ARTIFACT_CANONICAL_STATE",
                u64::from(ARCA_SUBCODE_ARTIFACT_CANONICAL_STATE),
            ),
            (
                "ARCA_SUBCODE_ARTIFACT_SNAPSHOT_BLOB",
                u64::from(ARCA_SUBCODE_ARTIFACT_SNAPSHOT_BLOB),
            ),
            (
                "ARCA_SUBCODE_ARTIFACT_SYNC_PROTOCOL_FRAME",
                u64::from(ARCA_SUBCODE_ARTIFACT_SYNC_PROTOCOL_FRAME),
            ),
            (
                "ARCA_SUBCODE_ARTIFACT_PATCH_LIST",
                u64::from(ARCA_SUBCODE_ARTIFACT_PATCH_LIST),
            ),
            (
                "ARCA_SUBCODE_ARTIFACT_TEXT_ANCHOR",
                u64::from(ARCA_SUBCODE_ARTIFACT_TEXT_ANCHOR),
            ),
            (
                "ARCA_SUBCODE_ARTIFACT_NATIVE_ABI",
                u64::from(ARCA_SUBCODE_ARTIFACT_NATIVE_ABI),
            ),
            (
                "ARCA_SUBCODE_SNAPSHOT_ACTOR_CLOCK",
                u64::from(ARCA_SUBCODE_SNAPSHOT_ACTOR_CLOCK),
            ),
            (
                "ARCA_SUBCODE_SNAPSHOT_FRONTIER",
                u64::from(ARCA_SUBCODE_SNAPSHOT_FRONTIER),
            ),
            (
                "ARCA_SUBCODE_SNAPSHOT_CHANGE_IDENTITY_REUSE",
                u64::from(ARCA_SUBCODE_SNAPSHOT_CHANGE_IDENTITY_REUSE),
            ),
            (
                "ARCA_SUBCODE_SNAPSHOT_QUARANTINE_OVERLAP",
                u64::from(ARCA_SUBCODE_SNAPSHOT_QUARANTINE_OVERLAP),
            ),
            (
                "ARCA_SUBCODE_SNAPSHOT_COMPONENT_IDENTITY",
                u64::from(ARCA_SUBCODE_SNAPSHOT_COMPONENT_IDENTITY),
            ),
            (
                "ARCA_SUBCODE_SNAPSHOT_COMPONENT_KEY",
                u64::from(ARCA_SUBCODE_SNAPSHOT_COMPONENT_KEY),
            ),
            (
                "ARCA_SUBCODE_SNAPSHOT_TEXT_OWNERSHIP",
                u64::from(ARCA_SUBCODE_SNAPSHOT_TEXT_OWNERSHIP),
            ),
            (
                "ARCA_SUBCODE_SNAPSHOT_COMPONENT_REFERENCE",
                u64::from(ARCA_SUBCODE_SNAPSHOT_COMPONENT_REFERENCE),
            ),
            (
                "ARCA_SUBCODE_SNAPSHOT_DATASET_REFERENCE",
                u64::from(ARCA_SUBCODE_SNAPSHOT_DATASET_REFERENCE),
            ),
            (
                "ARCA_SUBCODE_SNAPSHOT_VIEW_FIELD",
                u64::from(ARCA_SUBCODE_SNAPSHOT_VIEW_FIELD),
            ),
            (
                "ARCA_SUBCODE_SNAPSHOT_ANCHOR",
                u64::from(ARCA_SUBCODE_SNAPSHOT_ANCHOR),
            ),
            (
                "ARCA_SUBCODE_SNAPSHOT_OPERATION_IDENTITY",
                u64::from(ARCA_SUBCODE_SNAPSHOT_OPERATION_IDENTITY),
            ),
            (
                "ARCA_SUBCODE_SNAPSHOT_CANONICAL_CACHE",
                u64::from(ARCA_SUBCODE_SNAPSHOT_CANONICAL_CACHE),
            ),
            (
                "ARCA_SUBCODE_STRUCTURAL_GENERIC",
                u64::from(ARCA_SUBCODE_STRUCTURAL_GENERIC),
            ),
            (
                "ARCA_SUBCODE_STRUCTURAL_INVALID_ACTOR_SEQUENCE",
                u64::from(ARCA_SUBCODE_STRUCTURAL_INVALID_ACTOR_SEQUENCE),
            ),
            (
                "ARCA_SUBCODE_STRUCTURAL_INVALID_OPERATION_INDEX",
                u64::from(ARCA_SUBCODE_STRUCTURAL_INVALID_OPERATION_INDEX),
            ),
            (
                "ARCA_SUBCODE_STRUCTURAL_ACTOR_FORK",
                u64::from(ARCA_SUBCODE_STRUCTURAL_ACTOR_FORK),
            ),
            (
                "ARCA_SUBCODE_REVISION_STALE_PROJECTION_REVISION",
                u64::from(ARCA_SUBCODE_REVISION_STALE_PROJECTION_REVISION),
            ),
            (
                "ARCA_SUBCODE_REVISION_PROJECTION_INSTANCE_MISMATCH",
                u64::from(ARCA_SUBCODE_REVISION_PROJECTION_INSTANCE_MISMATCH),
            ),
            (
                "ARCA_SUBCODE_REVISION_RESYNC_DIFFERENT_INSTANCE",
                u64::from(ARCA_SUBCODE_REVISION_RESYNC_DIFFERENT_INSTANCE),
            ),
            (
                "ARCA_SUBCODE_REVISION_RESYNC_UNSUPPORTED_VERSION",
                u64::from(ARCA_SUBCODE_REVISION_RESYNC_UNSUPPORTED_VERSION),
            ),
            (
                "ARCA_SUBCODE_REVISION_RESYNC_INVALID_BATCH",
                u64::from(ARCA_SUBCODE_REVISION_RESYNC_INVALID_BATCH),
            ),
            (
                "ARCA_SUBCODE_REVISION_RESYNC_SEQUENCE_MISMATCH",
                u64::from(ARCA_SUBCODE_REVISION_RESYNC_SEQUENCE_MISMATCH),
            ),
            (
                "ARCA_SUBCODE_EXHAUSTED_ACTOR_SEQUENCE",
                u64::from(ARCA_SUBCODE_EXHAUSTED_ACTOR_SEQUENCE),
            ),
            (
                "ARCA_SUBCODE_EXHAUSTED_REVISION",
                u64::from(ARCA_SUBCODE_EXHAUSTED_REVISION),
            ),
            (
                "ARCA_SUBCODE_KERNEL_COMPONENT_DEFINITION_CONFLICT",
                u64::from(ARCA_SUBCODE_KERNEL_COMPONENT_DEFINITION_CONFLICT),
            ),
            (
                "ARCA_SUBCODE_KERNEL_UNSUPPORTED_COMPONENT_VERSION",
                u64::from(ARCA_SUBCODE_KERNEL_UNSUPPORTED_COMPONENT_VERSION),
            ),
            (
                "ARCA_SUBCODE_KERNEL_UNSUPPORTED_STATE_PROFILE",
                u64::from(ARCA_SUBCODE_KERNEL_UNSUPPORTED_STATE_PROFILE),
            ),
            (
                "ARCA_SUBCODE_KERNEL_INVALID_DEFINITION",
                u64::from(ARCA_SUBCODE_KERNEL_INVALID_DEFINITION),
            ),
            (
                "ARCA_SUBCODE_KERNEL_INVALID_ENVELOPE",
                u64::from(ARCA_SUBCODE_KERNEL_INVALID_ENVELOPE),
            ),
            (
                "ARCA_SUBCODE_KERNEL_OWNERSHIP_CONFLICT",
                u64::from(ARCA_SUBCODE_KERNEL_OWNERSHIP_CONFLICT),
            ),
            (
                "ARCA_SUBCODE_KERNEL_INVALID_COMPONENT_REFERENCE",
                u64::from(ARCA_SUBCODE_KERNEL_INVALID_COMPONENT_REFERENCE),
            ),
            (
                "ARCA_SUBCODE_KERNEL_INVALID_PLACEMENT",
                u64::from(ARCA_SUBCODE_KERNEL_INVALID_PLACEMENT),
            ),
            (
                "ARCA_SUBCODE_KERNEL_COMPONENT_TOMBSTONED",
                u64::from(ARCA_SUBCODE_KERNEL_COMPONENT_TOMBSTONED),
            ),
            (
                "ARCA_SUBCODE_KERNEL_MIGRATION_UNAVAILABLE",
                u64::from(ARCA_SUBCODE_KERNEL_MIGRATION_UNAVAILABLE),
            ),
            (
                "ARCA_SUBCODE_KERNEL_REGISTRY_MISMATCH",
                u64::from(ARCA_SUBCODE_KERNEL_REGISTRY_MISMATCH),
            ),
            (
                "ARCA_SUBCODE_KERNEL_LIMIT_EXCEEDED",
                u64::from(ARCA_SUBCODE_KERNEL_LIMIT_EXCEEDED),
            ),
        ];
        let mut manifest_subcodes: Vec<(&str, u64)> = vec![(
            manifest_json["subcodes"]["none"]["c_macro"]
                .as_str()
                .unwrap(),
            manifest_json["subcodes"]["none"]["value"].as_u64().unwrap(),
        )];
        for group in manifest_json["subcodes"]["groups"]
            .as_array()
            .expect("subcodes.groups must be an array")
        {
            for entry in group["entries"].as_array().unwrap() {
                manifest_subcodes.push((
                    entry["c_macro"].as_str().unwrap(),
                    entry["value"].as_u64().unwrap(),
                ));
            }
        }
        assert_eq!(manifest_subcodes.as_slice(), rust_subcodes);
    }

    /// One step of the open transaction `tx` through the host-command entry (RM4.5 R5): the
    /// patches of the step and the identities that it created, decoded from the result buffers.
    unsafe fn host_step(
        rt: *mut ArcaRuntime,
        tx: u64,
        command: &collab_types::Command,
    ) -> (Vec<Patch>, Vec<collab_types::CreatedIdentity>) {
        let bytes = collab_history::encode_host_step(command).unwrap();
        let mut patches = ArcaByteBuffer::empty();
        let mut created = ArcaByteBuffer::empty();
        assert_eq!(
            unsafe {
                arca_runtime_execute_host_command(
                    rt,
                    tx,
                    bytes.as_ptr(),
                    bytes.len() as u64,
                    &mut patches,
                    &mut created,
                )
            },
            ARCA_STATUS_OK
        );
        let out = unsafe {
            (
                Patch::decode_list_v1(buffer_as_slice(&patches)).unwrap(),
                collab_history::decode_created_identities(buffer_as_slice(&created)).unwrap(),
            )
        };
        unsafe {
            arca_buffer_free(&mut patches);
            arca_buffer_free(&mut created);
        }
        out
    }

    /// Commits a vector command through the C ABI host-command entries and fills `out` (the commit
    /// result of the entry that committed). A block is two steps of one transaction: its creation,
    /// then its placement from the identity that the creation reported (ADR-0022 rule I4); every
    /// other command is one host command through the one-shot entry.
    unsafe fn host_vector_commit(
        rt: *mut ArcaRuntime,
        command: &collab_conformance::VectorCommand,
        out: &mut ArcaCommitResult,
    ) -> ArcaStatusCode {
        use collab_conformance::VectorCommand;
        let one_shot = |command: &collab_types::Command, out: &mut ArcaCommitResult| unsafe {
            let bytes = collab_history::encode_host_step(command).unwrap();
            arca_runtime_transact_host_command(rt, 1, bytes.as_ptr(), bytes.len() as u64, out)
        };
        match command {
            VectorCommand::Host(command) => one_shot(command, out),
            VectorCommand::TextBlock { kind, block_index } => unsafe {
                let mut order_buf = ArcaByteBuffer::empty();
                assert_eq!(
                    arca_runtime_text_block_order(rt, &mut order_buf),
                    ARCA_STATUS_OK
                );
                let order: Vec<ComponentId> = buffer_as_slice(&order_buf)
                    .chunks(16)
                    .map(|chunk| ComponentId::from_bytes(chunk.try_into().unwrap()))
                    .collect();
                arca_buffer_free(&mut order_buf);
                let mut tx = 0u64;
                assert_eq!(
                    arca_runtime_begin_transaction(rt, 1, &mut tx),
                    ARCA_STATUS_OK
                );
                let create = collab_conformance::block_create_command(*kind).unwrap();
                let (_, created) = host_step(rt, tx, &create);
                let Some(collab_types::CreatedIdentity::Component(component_id)) = created.first()
                else {
                    panic!("a creating step reports its component first")
                };
                let before = match block_index.checked_sub(1) {
                    None => collab_types::BlockRef::Start,
                    Some(previous) => collab_types::BlockRef::Component(order[previous]),
                };
                let after = order.get(*block_index).copied().map_or(
                    collab_types::BlockRef::End,
                    collab_types::BlockRef::Component,
                );
                host_step(
                    rt,
                    tx,
                    &collab_types::Command::AttachComponent {
                        component_id: *component_id,
                        target: collab_types::PlacementTarget::ScopeRoot,
                        before,
                        after,
                    },
                );
                arca_runtime_commit_transaction(rt, tx, out)
            },
            other => {
                let step = collab_conformance::single_step_command(
                    other,
                    collab_types::ScopeId::default(),
                )
                .unwrap()
                .expect("a component command that is one step");
                one_shot(&step, out)
            }
        }
    }

    unsafe fn buffer_as_slice(buf: &ArcaByteBuffer) -> &[u8] {
        if buf.len == 0 {
            &[]
        } else {
            unsafe { slice::from_raw_parts(buf.ptr, buf.len as usize) }
        }
    }

    unsafe fn assert_commit_matches_case(
        commit: &ArcaCommitResult,
        expected: &collab_conformance::CommandGoldenCase,
    ) {
        let change_id = ChangeId::from_bytes(commit.change_id.bytes);
        let state_hash = KernelStateHash::from_bytes(commit.state_hash.bytes);
        assert_eq!(
            change_id.to_hex(),
            expected.change_id,
            "case {}",
            expected.id
        );
        assert_eq!(
            state_hash.to_hex(),
            expected.post_kernel_state_hash,
            "case {}",
            expected.id
        );
        assert_eq!(commit.patch_format_version, ARCA_PATCH_FORMAT_VERSION_V1);
        assert_eq!(
            unsafe { buffer_as_slice(&commit.outbound_change) },
            expected.outbound_change_bytes.as_slice(),
            "case {}",
            expected.id
        );
        assert_eq!(
            unsafe { buffer_as_slice(&commit.patch_list_cbor) },
            expected.patches_bytes.as_slice(),
            "case {}",
            expected.id
        );
    }

    fn run_ffi_command_vectors_and_projections_digests(
    ) -> Vec<collab_conformance::ConnectorVectorDigest> {
        use collab_conformance::{
            command_vectors_golden, snapshot_golden, transaction_lifecycle_golden,
            ConnectorVectorDigest,
        };
        use collab_types::{ChartPoint, ChartProjection, DatasetCellValue, TableProjection};

        let mut digests = Vec::new();
        let suite = command_vectors_golden();
        assert_eq!(suite.cases.len(), 10);

        let document_id = ArcaId16 { bytes: [0; 16] };
        let scope_id = ArcaId16 { bytes: [0; 16] };
        let base_actor = id_from_slice(actor("00000000000000000000000000000001").as_bytes());
        let actor_id = id_from_slice(actor(&suite.actor_id).as_bytes());
        let peer_actor = id_from_slice(actor("00000000000000000000000000000003").as_bytes());
        // The command vectors name the root text that their base document creates.
        let text_id = id_from_slice(TextId::from_hex(&suite.text_id).unwrap().as_bytes());

        let fresh_from_base = || -> *mut ArcaRuntime {
            let mut rt = ptr::null_mut();
            assert_eq!(
                unsafe {
                    arca_runtime_from_snapshot(
                        suite.base_snapshot_blob_bytes.as_ptr(),
                        suite.base_snapshot_blob_bytes.len() as u64,
                        actor_id,
                        &mut rt,
                    )
                },
                ARCA_STATUS_OK
            );
            let mut hash = ArcaHash32::default();
            assert_eq!(
                unsafe { arca_runtime_state_hash(rt, &mut hash) },
                ARCA_STATUS_OK
            );
            assert_eq!(
                KernelStateHash::from_bytes(hash.bytes).to_hex(),
                suite.base_kernel_state_hash
            );
            rt
        };

        unsafe {
            // `empty-runtime` digest and direct restore of the snapshot goldens
            let tx_golden =
                transaction_lifecycle_golden("multi-command-with-failed-step-and-abort-v1");
            let mut empty_rt = ptr::null_mut();
            assert_eq!(
                arca_runtime_new(document_id, scope_id, base_actor, &mut empty_rt),
                ARCA_STATUS_OK
            );
            let mut empty_vis = ArcaByteBuffer::empty();
            assert_eq!(
                arca_runtime_visible_text(empty_rt, text_id, &mut empty_vis),
                ARCA_STATUS_OK
            );
            let empty_vis_str = std::str::from_utf8(buffer_as_slice(&empty_vis))
                .unwrap()
                .to_string();
            arca_buffer_free(&mut empty_vis);
            let mut empty_hash = ArcaHash32::default();
            assert_eq!(
                arca_runtime_state_hash(empty_rt, &mut empty_hash),
                ARCA_STATUS_OK
            );
            let empty_hash_hex = KernelStateHash::from_bytes(empty_hash.bytes).to_hex();
            assert_eq!(empty_hash_hex, tx_golden.initial_kernel_state_hash);
            assert_eq!(arca_runtime_destroy(&mut empty_rt), ARCA_STATUS_OK);
            assert_eq!(empty_hash_hex, snapshot_golden("empty").kernel_state_hash);
            digests.push(ConnectorVectorDigest {
                id: "empty-runtime".to_string(),
                kind: "binary-v1-snapshot".to_string(),
                visible_text: empty_vis_str,
                state_hash_hex: empty_hash_hex,
            });

            for snap_id in ["empty", "populated"] {
                let snap_golden = snapshot_golden(snap_id);
                let mut restored_rt = ptr::null_mut();
                assert_eq!(
                    arca_runtime_from_snapshot(
                        snap_golden.snapshot_blob_bytes.as_ptr(),
                        snap_golden.snapshot_blob_bytes.len() as u64,
                        base_actor,
                        &mut restored_rt,
                    ),
                    ARCA_STATUS_OK
                );
                let mut restored_hash = ArcaHash32::default();
                assert_eq!(
                    arca_runtime_state_hash(restored_rt, &mut restored_hash),
                    ARCA_STATUS_OK
                );
                assert_eq!(
                    KernelStateHash::from_bytes(restored_hash.bytes).to_hex(),
                    snap_golden.kernel_state_hash
                );
                assert_eq!(arca_runtime_destroy(&mut restored_rt), ARCA_STATUS_OK);
            }

            // `populated-authoring` authored from scratch via C ABI `arca_runtime_transact`
            let mut pop_rt = ptr::null_mut();
            assert_eq!(
                arca_runtime_new(document_id, scope_id, base_actor, &mut pop_rt),
                ARCA_STATUS_OK
            );
            let cbor_true = [0xf5u8];
            // RM4.5 R2c and R5: the dataset that the views and the cells name is created by this
            // same transaction, so its derived identity (ADR-0022 decision 2.1) is read from the
            // created list of its step, and the transaction is executed step by step through the
            // host-command entry.
            let mut tx_handle = 0u64;
            assert_eq!(
                arca_runtime_begin_transaction(pop_rt, 1, &mut tx_handle),
                ARCA_STATUS_OK
            );
            let step = |command: ArcaCommand| -> Vec<collab_types::Patch> {
                let mut patch_buffer = ArcaByteBuffer::empty();
                assert_eq!(
                    arca_runtime_execute_command(pop_rt, tx_handle, &command, &mut patch_buffer),
                    ARCA_STATUS_OK
                );
                let patches =
                    collab_types::Patch::decode_list_v1(buffer_as_slice(&patch_buffer)).unwrap();
                arca_buffer_free(&mut patch_buffer);
                patches
            };
            let pop_block = collab_conformance::block_create_command(
                collab_runtime::sugar::TextBlockKind::Paragraph,
            )
            .unwrap();
            let (_, pop_block_created) = host_step(pop_rt, tx_handle, &pop_block);
            let Some(collab_types::CreatedIdentity::Component(pop_block_id)) =
                pop_block_created.first()
            else {
                panic!("a creating step reports its component first")
            };
            host_step(
                pop_rt,
                tx_handle,
                &collab_types::Command::AttachComponent {
                    component_id: *pop_block_id,
                    target: collab_types::PlacementTarget::ScopeRoot,
                    before: collab_types::BlockRef::Start,
                    after: collab_types::BlockRef::End,
                },
            );
            // The text is one root text that the transaction creates (ADR-0022 decision 2.3): the
            // created list reports its identity. The populated document is another document than
            // the base of the command vectors, so it has its own root text.
            let (_, pop_root) =
                host_step(pop_rt, tx_handle, &collab_types::Command::CreateRootText);
            let [collab_types::CreatedIdentity::RootText(pop_root)] = pop_root.as_slice() else {
                panic!("a root text creation reports one root text")
            };
            let pop_text = id_from_slice(pop_root.as_bytes());
            step(ArcaCommand {
                kind: ARCA_COMMAND_INSERT_TEXT,
                primary_id: pop_text,
                start_index: 0,
                str1_ptr: b"abcd".as_ptr(),
                str1_len: 4,
                ..ArcaCommand::default()
            });
            step(ArcaCommand {
                kind: ARCA_COMMAND_CREATE_TEXT_COMMENT,
                primary_id: pop_text,
                start_index: 0,
                end_index: 2,
                str1_ptr: b"note".as_ptr(),
                str1_len: 4,
                str2_ptr: b"tester".as_ptr(),
                str2_len: 6,
                str3_ptr: b"ab".as_ptr(),
                str3_len: 2,
                ..ArcaCommand::default()
            });
            let pop_fields = vec![
                collab_types::DatasetField {
                    field_id: "name".into(),
                    field_type: collab_types::DatasetFieldType::Text,
                },
                collab_types::DatasetField {
                    field_id: "score".into(),
                    field_type: collab_types::DatasetFieldType::Int,
                },
            ];
            let pop_scope = collab_types::ScopeId::default();
            let component_step = |command: collab_conformance::VectorCommand| {
                let step_command = collab_conformance::single_step_command(&command, pop_scope)
                    .unwrap()
                    .expect("a component command that is one step");
                host_step(pop_rt, tx_handle, &step_command)
            };
            let (_, created_dataset) =
                component_step(collab_conformance::VectorCommand::Dataset { fields: pop_fields });
            let [collab_types::CreatedIdentity::Component(pop_dataset)] =
                created_dataset.as_slice()
            else {
                panic!("a dataset creation reports its component and no owned text")
            };
            let pop_dataset = *pop_dataset;
            component_step(collab_conformance::VectorCommand::TableView {
                dataset_id: pop_dataset,
            });
            component_step(collab_conformance::VectorCommand::ChartView {
                dataset_id: pop_dataset,
                label_field_id: "name".into(),
                value_field_id: "score".into(),
            });
            component_step(collab_conformance::VectorCommand::DatasetCell {
                dataset_id: pop_dataset,
                row_id: "row-1".into(),
                field_id: "name".into(),
                value: collab_types::DatasetCellValue::Text("Ada".into()),
            });
            component_step(collab_conformance::VectorCommand::DatasetCell {
                dataset_id: pop_dataset,
                row_id: "row-1".into(),
                field_id: "score".into(),
                value: collab_types::DatasetCellValue::Int(9),
            });
            let mut pop_commit_1 = ArcaCommitResult::default();
            assert_eq!(
                arca_runtime_commit_transaction(pop_rt, tx_handle, &mut pop_commit_1),
                ARCA_STATUS_OK
            );
            arca_commit_result_free(&mut pop_commit_1);
            let mut pop_commit_2 = ArcaCommitResult::default();
            assert_eq!(
                arca_runtime_insert_text(pop_rt, pop_text, 0, b"XY".as_ptr(), 2, &mut pop_commit_2),
                ARCA_STATUS_OK
            );
            arca_commit_result_free(&mut pop_commit_2);
            let mut pop_commit_3 = ArcaCommitResult::default();
            assert_eq!(
                arca_runtime_delete_text(pop_rt, pop_text, 2, 4, &mut pop_commit_3),
                ARCA_STATUS_OK
            );
            arca_commit_result_free(&mut pop_commit_3);
            let mut pop_vis = ArcaByteBuffer::empty();
            assert_eq!(
                arca_runtime_visible_text(pop_rt, pop_text, &mut pop_vis),
                ARCA_STATUS_OK
            );
            let pop_vis_str = std::str::from_utf8(buffer_as_slice(&pop_vis))
                .unwrap()
                .to_string();
            assert_eq!(pop_vis_str, "XYcd");
            arca_buffer_free(&mut pop_vis);
            let mut pop_hash = ArcaHash32::default();
            assert_eq!(
                arca_runtime_state_hash(pop_rt, &mut pop_hash),
                ARCA_STATUS_OK
            );
            let pop_hash_hex = KernelStateHash::from_bytes(pop_hash.bytes).to_hex();
            assert_eq!(pop_hash_hex, snapshot_golden("populated").kernel_state_hash);
            assert_eq!(arca_runtime_destroy(&mut pop_rt), ARCA_STATUS_OK);
            digests.push(ConnectorVectorDigest {
                id: "populated-authoring".to_string(),
                kind: "binary-v1-snapshot".to_string(),
                visible_text: pop_vis_str,
                state_hash_hex: pop_hash_hex,
            });

            // The dataset of the base document: its identity is derived, so it is read from the
            // document that the base snapshot restores.
            let base_reference = {
                let base =
                    collab_snapshot::Snapshot::decode_canonical(&suite.base_snapshot_blob_bytes)
                        .unwrap();
                collab_runtime::DocumentRuntime::from_snapshot(base, actor(&suite.actor_id))
                    .unwrap()
            };
            let (base_table_id, base_chart_id) = (
                ArcaId16 {
                    bytes: *collab_conformance::populated_table_view_id(&base_reference).as_bytes(),
                },
                ArcaId16 {
                    bytes: *collab_conformance::populated_chart_view_id(&base_reference).as_bytes(),
                },
            );
            for case in &suite.cases {
                let mut rt = fresh_from_base();
                let mut commit = ArcaCommitResult::default();

                let status = match case.id.as_str() {
                    "insert-text" => arca_runtime_insert_text(
                        rt,
                        text_id,
                        6,
                        "✨".as_bytes().as_ptr(),
                        "✨".len() as u64,
                        &mut commit,
                    ),
                    "delete-text" => arca_runtime_delete_text(rt, text_id, 5, 7, &mut commit),
                    "set-mark" => arca_runtime_set_mark(
                        rt,
                        text_id,
                        6,
                        10,
                        b"core.italic".as_ptr(),
                        11,
                        cbor_true.as_ptr(),
                        1,
                        ARCA_MARK_BOUNDARY_EXPANDING,
                        &mut commit,
                    ),
                    "clear-mark" => arca_runtime_clear_mark(
                        rt,
                        text_id,
                        0,
                        5,
                        b"core.bold".as_ptr(),
                        9,
                        ARCA_MARK_BOUNDARY_FIXED,
                        &mut commit,
                    ),
                    "create-text-comment" => arca_runtime_create_text_comment(
                        rt,
                        text_id,
                        6,
                        10,
                        b"check suffix".as_ptr(),
                        12,
                        b"reviewer".as_ptr(),
                        8,
                        b"beta".as_ptr(),
                        4,
                        &mut commit,
                    ),
                    "create-text-block" | "create-dataset" | "set-dataset-cell"
                    | "create-table-view" | "create-chart-view" => host_vector_commit(
                        rt,
                        &collab_conformance::command_for_golden_id(&case.id, &base_reference),
                        &mut commit,
                    ),
                    other => panic!("unexpected case id {other}"),
                };
                assert_eq!(status, ARCA_STATUS_OK, "case {}", case.id);
                assert_commit_matches_case(&commit, case);

                if case.id == "create-text-comment" {
                    // RM4.5 R3: the runtime derives the thread identity (ADR-0022 decision 2.1), and
                    // the identity is read back from the CommentChanged patch of the commit result
                    // (the typed comment command reports it in the created list as well).
                    let patches =
                        Patch::decode_list_v1(buffer_as_slice(&commit.patch_list_cbor)).unwrap();
                    let [Patch::CommentChanged {
                        comment_id: derived,
                    }] = patches.as_slice()
                    else {
                        panic!(
                            "a comment creation reports its identity in one CommentChanged patch"
                        )
                    };
                    let derived = ArcaId16 {
                        bytes: *derived.as_bytes(),
                    };
                    let mut start = 999u64;
                    let mut end = 999u64;
                    assert_eq!(
                        arca_runtime_resolve_comment_range(rt, derived, &mut start, &mut end),
                        ARCA_STATUS_OK
                    );
                    assert_eq!((start, end), (6, 10));
                }
                if case.id == "create-text-block" {
                    let mut order_buf = ArcaByteBuffer::empty();
                    assert_eq!(
                        arca_runtime_text_block_order(rt, &mut order_buf),
                        ARCA_STATUS_OK
                    );
                    // RM4.5 R2b (J8, R5): the runtime derives the identities of a created text
                    // block (ADR-0022 decision 2.1), and the commit result lists the component and
                    // its owned text. The text block order that the placement read holds two
                    // entries, the created component second, and equals the order that the
                    // reference runtime reports for the same command on the same base.
                    let order = buffer_as_slice(&order_buf);
                    assert_eq!(
                        order.len(),
                        32,
                        "the base paragraph and the created heading"
                    );
                    let created = collab_history::decode_created_identities(buffer_as_slice(
                        &commit.created_cbor,
                    ))
                    .unwrap();
                    assert!(matches!(
                        created.as_slice(),
                        [
                            collab_types::CreatedIdentity::Component(component),
                            collab_types::CreatedIdentity::Text(_)
                        ] if component.as_bytes() == &order[16..]
                    ));
                    let reference_order = {
                        let base = collab_snapshot::Snapshot::decode_canonical(
                            &suite.base_snapshot_blob_bytes,
                        )
                        .unwrap();
                        let mut reference = collab_runtime::DocumentRuntime::from_snapshot(
                            base,
                            actor(&suite.actor_id),
                        )
                        .unwrap();
                        let command = collab_conformance::command_for_golden_id(
                            "create-text-block",
                            &reference,
                        );
                        collab_conformance::transact_vectors(
                            &mut reference,
                            collab_types::TransactionMetadata::default(),
                            &[command],
                        )
                        .unwrap();
                        reference.text_block_order().unwrap()
                    };
                    let expected_order: Vec<u8> = reference_order
                        .iter()
                        .flat_map(|component| component.as_bytes().iter().copied())
                        .collect();
                    assert_eq!(order, expected_order.as_slice());
                    arca_buffer_free(&mut order_buf);
                }

                // Read visible_text and state_hash directly from the C ABI runtime handle
                let mut vis_buf = ArcaByteBuffer::empty();
                assert_eq!(
                    arca_runtime_visible_text(rt, text_id, &mut vis_buf),
                    ARCA_STATUS_OK
                );
                let vis_str = std::str::from_utf8(buffer_as_slice(&vis_buf))
                    .unwrap()
                    .to_string();
                arca_buffer_free(&mut vis_buf);
                let mut rt_hash = ArcaHash32::default();
                assert_eq!(arca_runtime_state_hash(rt, &mut rt_hash), ARCA_STATUS_OK);
                let rt_hash_hex = KernelStateHash::from_bytes(rt_hash.bytes).to_hex();
                assert_eq!(rt_hash_hex, case.post_kernel_state_hash);
                digests.push(ConnectorVectorDigest {
                    id: case.id.clone(),
                    kind: "binary-v1-command".to_string(),
                    visible_text: vis_str,
                    state_hash_hex: rt_hash_hex,
                });

                // Verify peer replica converges on `outbound_change` via `arca_runtime_apply_change`.
                let mut peer = ptr::null_mut();
                assert_eq!(
                    arca_runtime_from_snapshot(
                        suite.base_snapshot_blob_bytes.as_ptr(),
                        suite.base_snapshot_blob_bytes.len() as u64,
                        peer_actor,
                        &mut peer,
                    ),
                    ARCA_STATUS_OK
                );
                let mut apply = ArcaApplyResult::default();
                assert_eq!(
                    arca_runtime_apply_change(
                        peer,
                        commit.outbound_change.ptr,
                        commit.outbound_change.len,
                        &mut apply,
                    ),
                    ARCA_STATUS_OK
                );
                assert_eq!(
                    KernelStateHash::from_bytes(apply.state_hash.bytes).to_hex(),
                    case.post_kernel_state_hash,
                    "case {}",
                    case.id
                );
                arca_apply_result_free(&mut apply);
                assert_eq!(arca_runtime_destroy(&mut peer), ARCA_STATUS_OK);

                arca_commit_result_free(&mut commit);
                assert_eq!(arca_runtime_destroy(&mut rt), ARCA_STATUS_OK);
            }

            // Projections (`W1.6`) on the base populated snapshot
            let mut rt_proj = fresh_from_base();
            let mut table_buf = ArcaByteBuffer::empty();
            assert_eq!(
                arca_runtime_table_projection(rt_proj, base_table_id, &mut table_buf),
                ARCA_STATUS_OK
            );
            let decoded_table = TableProjection::decode_v1(buffer_as_slice(&table_buf)).unwrap();
            assert_eq!(
                decoded_table.component_id,
                ComponentId::from_bytes(base_table_id.bytes)
            );
            assert_eq!(
                decoded_table.dataset_id,
                collab_conformance::populated_dataset_id(&base_reference)
            );
            assert_eq!(decoded_table.rows.len(), 1);
            assert_eq!(decoded_table.rows[0].row_id, "row-1");
            assert_eq!(
                decoded_table.rows[0].cells,
                vec![
                    (
                        "name".to_string(),
                        Some(DatasetCellValue::Text("Ada".to_string())),
                    ),
                    ("score".to_string(), Some(DatasetCellValue::Int(9))),
                ]
            );
            arca_buffer_free(&mut table_buf);

            let mut chart_buf = ArcaByteBuffer::empty();
            assert_eq!(
                arca_runtime_chart_projection(rt_proj, base_chart_id, &mut chart_buf),
                ARCA_STATUS_OK
            );
            let decoded_chart = ChartProjection::decode_v1(buffer_as_slice(&chart_buf)).unwrap();
            assert_eq!(
                decoded_chart,
                ChartProjection {
                    component_id: ComponentId::from_bytes(base_chart_id.bytes),
                    dataset_id: collab_conformance::populated_dataset_id(&base_reference),
                    label_field_id: "name".to_string(),
                    value_field_id: "score".to_string(),
                    points: vec![ChartPoint {
                        row_id: "row-1".to_string(),
                        label: "Ada".to_string(),
                        value: 9,
                    }],
                }
            );
            arca_buffer_free(&mut chart_buf);
            assert_eq!(arca_runtime_destroy(&mut rt_proj), ARCA_STATUS_OK);
        }

        digests
    }

    #[test]
    fn w1_8_ffi_command_vectors_and_projections_match_binary_v1_goldens() {
        let digests = run_ffi_command_vectors_and_projections_digests();
        assert_eq!(digests.len(), 12);
    }

    fn run_ffi_transaction_lifecycle_anchor_and_undo_digests(
    ) -> Vec<collab_conformance::ConnectorVectorDigest> {
        use collab_conformance::{
            anchor_vector_golden, transaction_lifecycle_golden, undo_vector_golden,
            ConnectorVectorDigest,
        };

        let mut digests = Vec::new();
        let document_id = id_from_slice(DocumentId::default().as_bytes());
        let scope_id = id_from_slice(ScopeId::default().as_bytes());

        unsafe {
            // 1. Transaction lifecycle golden (`W1.5` & `W1.8`)
            let tx_golden =
                transaction_lifecycle_golden("multi-command-with-failed-step-and-abort-v1");
            let tx_actor = id_from_slice(actor(&tx_golden.actor_id).as_bytes());
            // The vector pins the root text that its step 0 creates (ADR-0022 decision 2.3).
            let text_id = id_from_slice(TextId::from_hex(&tx_golden.text_id).unwrap().as_bytes());

            let mut rt_tx = ptr::null_mut();
            assert_eq!(
                arca_runtime_new(document_id, scope_id, tx_actor, &mut rt_tx),
                ARCA_STATUS_OK
            );
            let mut init_hash = ArcaHash32::default();
            assert_eq!(
                arca_runtime_state_hash(rt_tx, &mut init_hash),
                ARCA_STATUS_OK
            );
            assert_eq!(
                KernelStateHash::from_bytes(init_hash.bytes).to_hex(),
                tx_golden.initial_kernel_state_hash
            );

            let mut tx1 = 0u64;
            assert_eq!(
                arca_runtime_begin_transaction(rt_tx, 1, &mut tx1),
                ARCA_STATUS_OK
            );

            // Step 0: the root text is created by a host step that names no identity; the created
            // list reports the identity that the vector pins, and the empty text shows no patch.
            let (step0_patches, step0_created) =
                host_step(rt_tx, tx1, &collab_types::Command::CreateRootText);
            assert!(step0_patches.is_empty());
            assert_eq!(
                step0_created,
                vec![collab_types::CreatedIdentity::RootText(TextId::from_bytes(
                    text_id.bytes
                ))]
            );

            // Step 1 (R5): a heading is two host steps, its creation and its placement from the
            // identity that the creation reported; the merged patches are the golden of step 1.
            let step1_create = collab_conformance::block_create_command(
                collab_runtime::sugar::TextBlockKind::Heading { level: 1 },
            )
            .unwrap();
            let (mut step1_patches, step1_created) = host_step(rt_tx, tx1, &step1_create);
            let Some(collab_types::CreatedIdentity::Component(step1_component)) =
                step1_created.first()
            else {
                panic!("a creating step reports its component first")
            };
            let (step1_placed, _) = host_step(
                rt_tx,
                tx1,
                &collab_types::Command::AttachComponent {
                    component_id: *step1_component,
                    target: collab_types::PlacementTarget::ScopeRoot,
                    before: collab_types::BlockRef::Start,
                    after: collab_types::BlockRef::End,
                },
            );
            step1_patches.extend(step1_placed);
            assert_eq!(
                Patch::encode_list_v1(&step1_patches).unwrap(),
                tx_golden.step_1_patches_bytes
            );

            let hi_globe = "Hi🌍!";
            let cmd_step2 = ArcaCommand {
                kind: ARCA_COMMAND_INSERT_TEXT,
                tag_u32: 0,
                reserved_u32: 0,
                primary_id: text_id,
                start_index: 0,
                end_index: 0,
                str1_ptr: hi_globe.as_bytes().as_ptr(),
                str1_len: hi_globe.len() as u64,
                str2_ptr: ptr::null(),
                str2_len: 0,
                str3_ptr: ptr::null(),
                str3_len: 0,
                bytes_ptr: ptr::null(),
                bytes_len: 0,
            };
            let mut step2_patches = ArcaByteBuffer::empty();
            assert_eq!(
                arca_runtime_execute_command(rt_tx, tx1, &cmd_step2, &mut step2_patches),
                ARCA_STATUS_OK
            );
            assert_eq!(
                buffer_as_slice(&step2_patches),
                tx_golden.step_2_patches_bytes.as_slice()
            );
            arca_buffer_free(&mut step2_patches);

            // Step 3: invalid delete range [2, 99) fails with `ARCA_STATUS_INVALID_RANGE`
            // while keeping `tx1` open and prior steps intact.
            let bad_delete = ArcaCommand {
                kind: ARCA_COMMAND_DELETE_TEXT,
                tag_u32: 0,
                reserved_u32: 0,
                primary_id: text_id,
                start_index: 2,
                end_index: 99,
                str1_ptr: ptr::null(),
                str1_len: 0,
                str2_ptr: ptr::null(),
                str2_len: 0,
                str3_ptr: ptr::null(),
                str3_len: 0,
                bytes_ptr: ptr::null(),
                bytes_len: 0,
            };
            let mut failed_patches = ArcaByteBuffer::empty();
            assert_eq!(
                arca_runtime_execute_command(rt_tx, tx1, &bad_delete, &mut failed_patches),
                ARCA_STATUS_INVALID_RANGE
            );
            assert!(failed_patches.ptr.is_null());

            // Step 4: SetMark "core.bold" = true on [0, 3) Fixed
            let cbor_true = [0xf5u8];
            let cmd_step4 = ArcaCommand {
                kind: ARCA_COMMAND_SET_MARK,
                tag_u32: ARCA_MARK_BOUNDARY_FIXED,
                reserved_u32: 0,
                primary_id: text_id,
                start_index: 0,
                end_index: 3,
                str1_ptr: b"core.bold".as_ptr(),
                str1_len: 9,
                str2_ptr: ptr::null(),
                str2_len: 0,
                str3_ptr: ptr::null(),
                str3_len: 0,
                bytes_ptr: cbor_true.as_ptr(),
                bytes_len: 1,
            };
            let mut step4_patches = ArcaByteBuffer::empty();
            assert_eq!(
                arca_runtime_execute_command(rt_tx, tx1, &cmd_step4, &mut step4_patches),
                ARCA_STATUS_OK
            );
            assert_eq!(
                buffer_as_slice(&step4_patches),
                tx_golden.step_4_patches_bytes.as_slice()
            );
            arca_buffer_free(&mut step4_patches);

            // Start a second transaction before committing tx1 so `stale_tx` becomes stale after commit.
            let mut stale_tx = 0u64;
            assert_eq!(
                arca_runtime_begin_transaction(rt_tx, 1, &mut stale_tx),
                ARCA_STATUS_OK
            );

            let mut committed = ArcaCommitResult::default();
            assert_eq!(
                arca_runtime_commit_transaction(rt_tx, tx1, &mut committed),
                ARCA_STATUS_OK
            );
            assert_eq!(
                ChangeId::from_bytes(committed.change_id.bytes).to_hex(),
                tx_golden.committed_change_id
            );
            assert_eq!(
                KernelStateHash::from_bytes(committed.state_hash.bytes).to_hex(),
                tx_golden.post_commit_kernel_state_hash
            );
            assert_eq!(
                buffer_as_slice(&committed.outbound_change),
                tx_golden.committed_outbound_change_bytes.as_slice()
            );
            assert_eq!(
                buffer_as_slice(&committed.patch_list_cbor),
                tx_golden.committed_patches_bytes.as_slice()
            );
            arca_commit_result_free(&mut committed);

            // Executing on `stale_tx` after `tx1` committed fails with `ARCA_STATUS_STALE_TRANSACTION`,
            // and committing an empty transaction fails with `ARCA_STATUS_EMPTY_TRANSACTION`.
            assert_eq!(
                arca_runtime_execute_command(rt_tx, stale_tx, &cmd_step2, &mut failed_patches),
                ARCA_STATUS_STALE_TRANSACTION
            );
            assert_eq!(
                arca_runtime_commit_transaction(rt_tx, stale_tx, &mut committed),
                ARCA_STATUS_EMPTY_TRANSACTION
            );

            // Aborted transaction and failed atomic `arca_runtime_transact` do not advance actor sequence.
            let mut aborted_tx = 0u64;
            assert_eq!(
                arca_runtime_begin_transaction(rt_tx, 1, &mut aborted_tx),
                ARCA_STATUS_OK
            );
            let cmd_temp = ArcaCommand {
                kind: ARCA_COMMAND_INSERT_TEXT,
                tag_u32: 0,
                reserved_u32: 0,
                primary_id: text_id,
                start_index: 4,
                end_index: 0,
                str1_ptr: b" NO".as_ptr(),
                str1_len: 3,
                str2_ptr: ptr::null(),
                str2_len: 0,
                str3_ptr: ptr::null(),
                str3_len: 0,
                bytes_ptr: ptr::null(),
                bytes_len: 0,
            };
            let mut abort_patches = ArcaByteBuffer::empty();
            assert_eq!(
                arca_runtime_execute_command(rt_tx, aborted_tx, &cmd_temp, &mut abort_patches),
                ARCA_STATUS_OK
            );
            arca_buffer_free(&mut abort_patches);
            assert_eq!(
                arca_runtime_abort_transaction(rt_tx, aborted_tx),
                ARCA_STATUS_OK
            );

            let batch_fail = [cmd_temp, bad_delete];
            assert_eq!(
                arca_runtime_transact(rt_tx, 1, batch_fail.as_ptr(), 2, &mut committed),
                ARCA_STATUS_INVALID_RANGE
            );

            // Follow-up transaction matches `followup_change_id` (proving actor sequence did not advance).
            let mut followup = ArcaCommitResult::default();
            assert_eq!(
                arca_runtime_insert_text(rt_tx, text_id, 4, b"?".as_ptr(), 1, &mut followup),
                ARCA_STATUS_OK
            );
            assert_eq!(
                ChangeId::from_bytes(followup.change_id.bytes).to_hex(),
                tx_golden.followup_change_id
            );
            assert_eq!(
                KernelStateHash::from_bytes(followup.state_hash.bytes).to_hex(),
                tx_golden.post_followup_kernel_state_hash
            );
            assert_eq!(
                buffer_as_slice(&followup.outbound_change),
                tx_golden.followup_outbound_change_bytes.as_slice()
            );
            assert_eq!(
                buffer_as_slice(&followup.patch_list_cbor),
                tx_golden.followup_patches_bytes.as_slice()
            );
            arca_commit_result_free(&mut followup);

            let mut final_text = ArcaByteBuffer::empty();
            assert_eq!(
                arca_runtime_visible_text(rt_tx, text_id, &mut final_text),
                ARCA_STATUS_OK
            );
            let tx_vis_str = std::str::from_utf8(buffer_as_slice(&final_text))
                .unwrap()
                .to_string();
            assert_eq!(tx_vis_str, tx_golden.post_followup_visible_text);
            arca_buffer_free(&mut final_text);
            let mut tx_final_hash = ArcaHash32::default();
            assert_eq!(
                arca_runtime_state_hash(rt_tx, &mut tx_final_hash),
                ARCA_STATUS_OK
            );
            let tx_hash_hex = KernelStateHash::from_bytes(tx_final_hash.bytes).to_hex();
            assert_eq!(tx_hash_hex, tx_golden.post_followup_kernel_state_hash);
            assert_eq!(arca_runtime_destroy(&mut rt_tx), ARCA_STATUS_OK);
            digests.push(ConnectorVectorDigest {
                id: tx_golden.id.clone(),
                kind: "binary-v1-transaction".to_string(),
                visible_text: tx_vis_str,
                state_hash_hex: tx_hash_hex,
            });

            // 2. Anchor golden (`W1.4` & `W1.8`)
            let anchor_vec = anchor_vector_golden("text-anchor-v1-concurrent-edits");
            let a_text_id =
                id_from_slice(TextId::from_hex(&anchor_vec.text_id).unwrap().as_bytes());
            let actor_1 = id_from_slice(actor(&anchor_vec.actor_1_id).as_bytes());
            let actor_2 = id_from_slice(actor(&anchor_vec.actor_2_id).as_bytes());

            let mut rt_a1 = ptr::null_mut();
            let mut rt_a2 = ptr::null_mut();
            assert_eq!(
                arca_runtime_new(document_id, scope_id, actor_1, &mut rt_a1),
                ARCA_STATUS_OK
            );
            assert_eq!(
                arca_runtime_new(document_id, scope_id, actor_2, &mut rt_a2),
                ARCA_STATUS_OK
            );

            let base_str = "ab👋cd";
            let mut base_commit = ArcaCommitResult::default();
            // The base change creates the root text and fills it (ADR-0022 decision 2.3).
            assert_eq!(
                transact_root_text(rt_a1, a_text_id, base_str, &mut base_commit),
                ARCA_STATUS_OK
            );
            assert_eq!(
                ChangeId::from_bytes(base_commit.change_id.bytes).to_hex(),
                anchor_vec.base_change_id
            );
            assert_eq!(
                buffer_as_slice(&base_commit.outbound_change),
                anchor_vec.base_change_bytes.as_slice()
            );
            arca_commit_result_free(&mut base_commit);

            let mut apply = ArcaApplyResult::default();
            assert_eq!(
                arca_runtime_apply_change(
                    rt_a2,
                    anchor_vec.base_change_bytes.as_ptr(),
                    anchor_vec.base_change_bytes.len() as u64,
                    &mut apply,
                ),
                ARCA_STATUS_OK
            );
            arca_apply_result_free(&mut apply);

            let anchor_specs = [
                (
                    0u64,
                    ARCA_ANCHOR_ASSOC_AFTER_CONCURRENT,
                    &anchor_vec.start_anchor_bytes,
                ),
                (
                    3u64,
                    ARCA_ANCHOR_ASSOC_BEFORE_CONCURRENT,
                    &anchor_vec.gap_before_anchor_bytes,
                ),
                (
                    3u64,
                    ARCA_ANCHOR_ASSOC_AFTER_CONCURRENT,
                    &anchor_vec.gap_after_anchor_bytes,
                ),
                (
                    5u64,
                    ARCA_ANCHOR_ASSOC_BEFORE_CONCURRENT,
                    &anchor_vec.end_anchor_bytes,
                ),
            ];
            for (i, (idx, assoc, expected_bytes)) in anchor_specs.iter().enumerate() {
                let mut anchor_buf = ArcaByteBuffer::empty();
                assert_eq!(
                    arca_runtime_anchor_at(rt_a1, a_text_id, *idx, *assoc, &mut anchor_buf),
                    ARCA_STATUS_OK
                );
                assert_eq!(buffer_as_slice(&anchor_buf), expected_bytes.as_slice());
                let mut resolved = 999u64;
                assert_eq!(
                    arca_runtime_resolve_anchor(
                        rt_a1,
                        anchor_buf.ptr,
                        anchor_buf.len,
                        &mut resolved,
                    ),
                    ARCA_STATUS_OK
                );
                assert_eq!(resolved as usize, anchor_vec.initial_resolved[i]);
                arca_buffer_free(&mut anchor_buf);
            }

            assert_eq!(
                arca_runtime_apply_change(
                    rt_a1,
                    anchor_vec.concurrent_insert_change_bytes.as_ptr(),
                    anchor_vec.concurrent_insert_change_bytes.len() as u64,
                    &mut apply,
                ),
                ARCA_STATUS_OK
            );
            assert_eq!(
                buffer_as_slice(&apply.patch_list_cbor),
                anchor_vec.concurrent_insert_apply_patches_bytes.as_slice()
            );
            arca_apply_result_free(&mut apply);

            for (i, (_, _, expected_bytes)) in anchor_specs.iter().enumerate() {
                let mut resolved = 999u64;
                assert_eq!(
                    arca_runtime_resolve_anchor(
                        rt_a1,
                        expected_bytes.as_ptr(),
                        expected_bytes.len() as u64,
                        &mut resolved,
                    ),
                    ARCA_STATUS_OK
                );
                assert_eq!(resolved as usize, anchor_vec.post_insert_resolved[i]);
            }

            assert_eq!(
                arca_runtime_apply_change(
                    rt_a1,
                    anchor_vec.concurrent_delete_change_bytes.as_ptr(),
                    anchor_vec.concurrent_delete_change_bytes.len() as u64,
                    &mut apply,
                ),
                ARCA_STATUS_OK
            );
            assert_eq!(
                buffer_as_slice(&apply.patch_list_cbor),
                anchor_vec.concurrent_delete_apply_patches_bytes.as_slice()
            );
            arca_apply_result_free(&mut apply);

            for (i, (_, _, expected_bytes)) in anchor_specs.iter().enumerate() {
                let mut resolved = 999u64;
                assert_eq!(
                    arca_runtime_resolve_anchor(
                        rt_a1,
                        expected_bytes.as_ptr(),
                        expected_bytes.len() as u64,
                        &mut resolved,
                    ),
                    ARCA_STATUS_OK
                );
                assert_eq!(resolved as usize, anchor_vec.post_delete_resolved[i]);
            }

            let mut bad_resolved = 999u64;
            assert_eq!(
                arca_runtime_resolve_anchor(rt_a1, b"\xff".as_ptr(), 1, &mut bad_resolved),
                ARCA_STATUS_INVALID_ANCHOR
            );

            let mut a_vis_buf = ArcaByteBuffer::empty();
            assert_eq!(
                arca_runtime_visible_text(rt_a1, a_text_id, &mut a_vis_buf),
                ARCA_STATUS_OK
            );
            let a_vis_str = std::str::from_utf8(buffer_as_slice(&a_vis_buf))
                .unwrap()
                .to_string();
            assert_eq!(a_vis_str, anchor_vec.post_delete_visible_text);
            arca_buffer_free(&mut a_vis_buf);
            let mut a_hash = ArcaHash32::default();
            assert_eq!(arca_runtime_state_hash(rt_a1, &mut a_hash), ARCA_STATUS_OK);
            let a_hash_hex = KernelStateHash::from_bytes(a_hash.bytes).to_hex();
            assert_eq!(a_hash_hex, anchor_vec.post_delete_kernel_state_hash);
            assert_eq!(arca_runtime_destroy(&mut rt_a1), ARCA_STATUS_OK);
            assert_eq!(arca_runtime_destroy(&mut rt_a2), ARCA_STATUS_OK);
            digests.push(ConnectorVectorDigest {
                id: anchor_vec.id.clone(),
                kind: "binary-v1-anchor".to_string(),
                visible_text: a_vis_str,
                state_hash_hex: a_hash_hex,
            });

            // 3. Selective undo golden (`W1.5` & `W1.8`)
            let undo_vec = undo_vector_golden("selective-insertion-undo-and-rejections-v1");
            let u_text_id = id_from_slice(TextId::from_hex(&undo_vec.text_id).unwrap().as_bytes());
            let u_actor = id_from_slice(actor(&undo_vec.actor_id).as_bytes());
            let mut rt_undo = ptr::null_mut();
            assert_eq!(
                arca_runtime_new(document_id, scope_id, u_actor, &mut rt_undo),
                ARCA_STATUS_OK
            );

            let mut u1 = ArcaCommitResult::default();
            assert_eq!(
                transact_root_text(rt_undo, u_text_id, "Hello ", &mut u1),
                ARCA_STATUS_OK
            );
            assert_eq!(
                ChangeId::from_bytes(u1.change_id.bytes).to_hex(),
                undo_vec.setup_insert.change_id
            );

            let mut u2 = ArcaCommitResult::default();
            assert_eq!(
                arca_runtime_insert_text(rt_undo, u_text_id, 6, b"brave ".as_ptr(), 6, &mut u2),
                ARCA_STATUS_OK
            );
            assert_eq!(
                ChangeId::from_bytes(u2.change_id.bytes).to_hex(),
                undo_vec.target_insert.change_id
            );

            let mut u3 = ArcaCommitResult::default();
            assert_eq!(
                arca_runtime_insert_text(rt_undo, u_text_id, 12, b"world".as_ptr(), 5, &mut u3),
                ARCA_STATUS_OK
            );
            assert_eq!(
                ChangeId::from_bytes(u3.change_id.bytes).to_hex(),
                undo_vec.later_insert.change_id
            );

            // Selective undo of `u2` ("brave ") while preserving "Hello world".
            let mut undo_res = ArcaCommitResult::default();
            assert_eq!(
                arca_runtime_undo_change(rt_undo, u2.change_id, &mut undo_res),
                ARCA_STATUS_OK
            );
            assert_eq!(
                ChangeId::from_bytes(undo_res.change_id.bytes).to_hex(),
                undo_vec.undo_change_id
            );
            assert_eq!(
                KernelStateHash::from_bytes(undo_res.state_hash.bytes).to_hex(),
                undo_vec.undo_post_kernel_state_hash
            );
            assert_eq!(
                buffer_as_slice(&undo_res.outbound_change),
                undo_vec.undo_outbound_change_bytes.as_slice()
            );
            assert_eq!(
                buffer_as_slice(&undo_res.patch_list_cbor),
                undo_vec.undo_patches_bytes.as_slice()
            );

            let mut u_vis_buf = ArcaByteBuffer::empty();
            assert_eq!(
                arca_runtime_visible_text(rt_undo, u_text_id, &mut u_vis_buf),
                ARCA_STATUS_OK
            );
            let u_vis_str = std::str::from_utf8(buffer_as_slice(&u_vis_buf))
                .unwrap()
                .to_string();
            assert_eq!(u_vis_str, undo_vec.undo_post_visible_text);
            arca_buffer_free(&mut u_vis_buf);

            let mut u_del = ArcaCommitResult::default();
            assert_eq!(
                arca_runtime_delete_text(rt_undo, u_text_id, 5, 11, &mut u_del),
                ARCA_STATUS_OK
            );
            assert_eq!(
                ChangeId::from_bytes(u_del.change_id.bytes).to_hex(),
                undo_vec.unsupported_delete_target.change_id
            );

            let mut rejected_undo = ArcaCommitResult::default();
            assert_eq!(
                arca_runtime_undo_change(rt_undo, u_del.change_id, &mut rejected_undo),
                ARCA_STATUS_UNSUPPORTED_UNDO
            );

            let mut u_hash = ArcaHash32::default();
            assert_eq!(
                arca_runtime_state_hash(rt_undo, &mut u_hash),
                ARCA_STATUS_OK
            );
            let u_hash_hex = KernelStateHash::from_bytes(u_hash.bytes).to_hex();
            assert_eq!(
                u_hash_hex,
                undo_vec.unsupported_delete_target.post_kernel_state_hash
            );
            // RM4.7 review fix, X7: the digest pins one state, the state after the later delete, so
            // the visible text is sampled there too (the text after the undo was asserted above).
            let mut u_vis_after_delete_buf = ArcaByteBuffer::empty();
            assert_eq!(
                arca_runtime_visible_text(rt_undo, u_text_id, &mut u_vis_after_delete_buf),
                ARCA_STATUS_OK
            );
            let u_vis_after_delete = std::str::from_utf8(buffer_as_slice(&u_vis_after_delete_buf))
                .unwrap()
                .to_string();
            arca_buffer_free(&mut u_vis_after_delete_buf);
            digests.push(ConnectorVectorDigest {
                id: undo_vec.id.clone(),
                kind: "binary-v1-undo".to_string(),
                visible_text: u_vis_after_delete,
                state_hash_hex: u_hash_hex,
            });

            arca_commit_result_free(&mut u1);
            arca_commit_result_free(&mut u2);
            arca_commit_result_free(&mut u3);
            arca_commit_result_free(&mut undo_res);
            arca_commit_result_free(&mut u_del);
            assert_eq!(arca_runtime_destroy(&mut rt_undo), ARCA_STATUS_OK);
        }

        digests
    }

    #[test]
    fn w1_8_ffi_transaction_lifecycle_anchor_and_undo_match_binary_v1_goldens() {
        let digests = run_ffi_transaction_lifecycle_anchor_and_undo_digests();
        assert_eq!(digests.len(), 3);
    }

    #[test]
    fn f1_c_abi_drives_abstract_text_and_replication_vectors_with_identical_hashes() {
        use collab_conformance::{
            abstract_text_vectors, actor, connector_apply_text_patches, connector_permutations,
            run_connector_conformance_suite, AbstractTextVectorCommand, ConnectorVectorDigest,
        };
        use std::collections::BTreeMap;

        let expected_digests = run_connector_conformance_suite();
        let mut c_abi_digests: Vec<ConnectorVectorDigest> = Vec::new();
        let document_id = ArcaId16 { bytes: [0; 16] };
        let scope_id = ArcaId16 { bytes: [0; 16] };
        let base_actor = id_from_slice(actor("00000000000000000000000000000001").as_bytes());
        let observer_actor = id_from_slice(actor("00000000000000000000000000000009").as_bytes());
        // The text of every abstract vector is one root text that the first change of the base
        // runtime creates (ADR-0022 decision 2.3, RT1), so its identity is the same for every
        // vector.
        let text_id = first_root_text_of(base_actor);

        unsafe {
            // 1. Abstract text vectors (`text-v1-cases.json`)
            for case in abstract_text_vectors() {
                if case.id == "unicode-index-conversion" {
                    let mut rt = ptr::null_mut();
                    assert_eq!(
                        arca_runtime_new(document_id, scope_id, base_actor, &mut rt),
                        ARCA_STATUS_OK
                    );
                    let mut commit = ArcaCommitResult::default();
                    assert_eq!(
                        transact_root_text(rt, text_id, &case.initial, &mut commit),
                        ARCA_STATUS_OK
                    );
                    arca_commit_result_free(&mut commit);
                    for (scalar_idx, _, _) in collab_conformance::scalar_boundaries(&case.initial) {
                        let mut anchor_buf = ArcaByteBuffer::empty();
                        assert_eq!(
                            arca_runtime_anchor_at(
                                rt,
                                text_id,
                                scalar_idx as u64,
                                ARCA_ANCHOR_ASSOC_BEFORE_CONCURRENT,
                                &mut anchor_buf,
                            ),
                            ARCA_STATUS_OK
                        );
                        let mut resolved = 0u64;
                        assert_eq!(
                            arca_runtime_resolve_anchor(
                                rt,
                                anchor_buf.ptr,
                                anchor_buf.len,
                                &mut resolved,
                            ),
                            ARCA_STATUS_OK
                        );
                        assert_eq!(resolved as usize, scalar_idx);
                        arca_buffer_free(&mut anchor_buf);
                    }
                    let mut vis_buf = ArcaByteBuffer::empty();
                    assert_eq!(
                        arca_runtime_visible_text(rt, text_id, &mut vis_buf),
                        ARCA_STATUS_OK
                    );
                    let vis_str = std::str::from_utf8(buffer_as_slice(&vis_buf))
                        .unwrap()
                        .to_string();
                    assert_eq!(vis_str, case.expected_visible_text);
                    arca_buffer_free(&mut vis_buf);
                    let mut hash = ArcaHash32::default();
                    assert_eq!(arca_runtime_state_hash(rt, &mut hash), ARCA_STATUS_OK);
                    let state_hash_hex = KernelStateHash::from_bytes(hash.bytes).to_hex();
                    assert_eq!(state_hash_hex, case.expected_state_hash_hex);
                    assert_eq!(arca_runtime_destroy(&mut rt), ARCA_STATUS_OK);
                    c_abi_digests.push(ConnectorVectorDigest {
                        id: case.id,
                        kind: "text-v1".to_string(),
                        visible_text: vis_str,
                        state_hash_hex,
                    });
                    continue;
                }

                let mut base = ptr::null_mut();
                assert_eq!(
                    arca_runtime_new(document_id, scope_id, base_actor, &mut base),
                    ARCA_STATUS_OK
                );
                {
                    let mut commit = ArcaCommitResult::default();
                    assert_eq!(
                        transact_root_text(base, text_id, &case.initial, &mut commit),
                        ARCA_STATUS_OK
                    );
                    arca_commit_result_free(&mut commit);
                }
                for mark in &case.setup_marks {
                    let mode = match mark.boundary_mode.as_str() {
                        "Fixed" => ARCA_MARK_BOUNDARY_FIXED,
                        "Expanding" => ARCA_MARK_BOUNDARY_EXPANDING,
                        other => panic!("unsupported boundary mode {other}"),
                    };
                    let cbor_bool: [u8; 1] = [if mark.value { 0xf5 } else { 0xf4 }];
                    let mut commit = ArcaCommitResult::default();
                    assert_eq!(
                        arca_runtime_set_mark(
                            base,
                            text_id,
                            mark.start_scalar as u64,
                            mark.end_scalar as u64,
                            mark.key.as_ptr(),
                            mark.key.len() as u64,
                            cbor_bool.as_ptr(),
                            cbor_bool.len() as u64,
                            mode,
                            &mut commit,
                        ),
                        ARCA_STATUS_OK
                    );
                    arca_commit_result_free(&mut commit);
                }

                let mut anchor_blobs: BTreeMap<String, Vec<u8>> = BTreeMap::new();
                for spec in &case.anchors {
                    let assoc = match spec.association.as_str() {
                        "BeforeConcurrent" => ARCA_ANCHOR_ASSOC_BEFORE_CONCURRENT,
                        "AfterConcurrent" => ARCA_ANCHOR_ASSOC_AFTER_CONCURRENT,
                        other => panic!("unsupported association {other}"),
                    };
                    let mut buf = ArcaByteBuffer::empty();
                    assert_eq!(
                        arca_runtime_anchor_at(
                            base,
                            text_id,
                            spec.scalar_index as u64,
                            assoc,
                            &mut buf,
                        ),
                        ARCA_STATUS_OK
                    );
                    anchor_blobs.insert(spec.name.clone(), buffer_as_slice(&buf).to_vec());
                    arca_buffer_free(&mut buf);
                }

                let mut base_snap = ArcaSnapshotArtifact::default();
                assert_eq!(arca_runtime_snapshot(base, &mut base_snap), ARCA_STATUS_OK);
                let base_snap_bytes = buffer_as_slice(&base_snap.snapshot_blob_bytes).to_vec();
                arca_snapshot_artifact_free(&mut base_snap);

                let mut base_text_buf = ArcaByteBuffer::empty();
                assert_eq!(
                    arca_runtime_visible_text(base, text_id, &mut base_text_buf),
                    ARCA_STATUS_OK
                );
                let base_visible = std::str::from_utf8(buffer_as_slice(&base_text_buf))
                    .unwrap()
                    .to_string();
                arca_buffer_free(&mut base_text_buf);
                assert_eq!(arca_runtime_destroy(&mut base), ARCA_STATUS_OK);

                let mut branch_changes: Vec<Vec<u8>> = Vec::new();
                for branch in &case.branches {
                    let branch_actor = id_from_slice(actor(&branch.actor_id_hex).as_bytes());
                    let mut br_rt = ptr::null_mut();
                    assert_eq!(
                        arca_runtime_from_snapshot(
                            base_snap_bytes.as_ptr(),
                            base_snap_bytes.len() as u64,
                            branch_actor,
                            &mut br_rt,
                        ),
                        ARCA_STATUS_OK
                    );
                    let mut abi_cmds: Vec<ArcaCommand> = Vec::new();
                    for cmd in &branch.commands {
                        match cmd {
                            AbstractTextVectorCommand::Insert { scalar_index, text } => {
                                abi_cmds.push(ArcaCommand {
                                    kind: ARCA_COMMAND_INSERT_TEXT,
                                    primary_id: text_id,
                                    start_index: *scalar_index as u64,
                                    str1_ptr: text.as_ptr(),
                                    str1_len: text.len() as u64,
                                    ..ArcaCommand::default()
                                });
                            }
                            AbstractTextVectorCommand::Delete {
                                start_scalar,
                                end_scalar,
                            } => {
                                abi_cmds.push(ArcaCommand {
                                    kind: ARCA_COMMAND_DELETE_TEXT,
                                    primary_id: text_id,
                                    start_index: *start_scalar as u64,
                                    end_index: *end_scalar as u64,
                                    ..ArcaCommand::default()
                                });
                            }
                        }
                    }
                    let mut commit = ArcaCommitResult::default();
                    assert_eq!(
                        arca_runtime_transact(
                            br_rt,
                            1,
                            abi_cmds.as_ptr(),
                            abi_cmds.len() as u64,
                            &mut commit,
                        ),
                        ARCA_STATUS_OK
                    );
                    branch_changes.push(buffer_as_slice(&commit.outbound_change).to_vec());
                    arca_commit_result_free(&mut commit);
                    assert_eq!(arca_runtime_destroy(&mut br_rt), ARCA_STATUS_OK);
                }

                let mut canonical_visible: Option<String> = None;
                let mut canonical_hash: Option<String> = None;
                for delivery in &case.deliveries {
                    let mut replica = ptr::null_mut();
                    assert_eq!(
                        arca_runtime_from_snapshot(
                            base_snap_bytes.as_ptr(),
                            base_snap_bytes.len() as u64,
                            base_actor,
                            &mut replica,
                        ),
                        ARCA_STATUS_OK
                    );
                    let mut projection = base_visible.clone();
                    let mut accepted_total = 0u64;
                    for &idx in delivery {
                        let ch = &branch_changes[idx];
                        let mut applied = ArcaApplyResult::default();
                        assert_eq!(
                            arca_runtime_apply_change(
                                replica,
                                ch.as_ptr(),
                                ch.len() as u64,
                                &mut applied,
                            ),
                            ARCA_STATUS_OK
                        );
                        accepted_total += applied.accepted_changes;
                        let patches =
                            Patch::decode_list_v1(buffer_as_slice(&applied.patch_list_cbor))
                                .unwrap();
                        projection = connector_apply_text_patches(projection, &patches);
                        arca_apply_result_free(&mut applied);
                    }
                    let mut vis_buf = ArcaByteBuffer::empty();
                    assert_eq!(
                        arca_runtime_visible_text(replica, text_id, &mut vis_buf),
                        ARCA_STATUS_OK
                    );
                    let vis_str = std::str::from_utf8(buffer_as_slice(&vis_buf))
                        .unwrap()
                        .to_string();
                    assert_eq!(projection, vis_str);
                    assert_eq!(vis_str, case.expected_visible_text, "case {}", case.id);
                    for forbidden in &case.forbidden_substrings {
                        assert!(!vis_str.contains(forbidden));
                    }
                    for run in &case.contiguous_runs {
                        assert!(vis_str.contains(run));
                    }
                    arca_buffer_free(&mut vis_buf);

                    for (name, exp_idx) in &case.resolved_scalar_indexes {
                        let blob = anchor_blobs.get(name).unwrap();
                        let mut resolved = 0u64;
                        assert_eq!(
                            arca_runtime_resolve_anchor(
                                replica,
                                blob.as_ptr(),
                                blob.len() as u64,
                                &mut resolved,
                            ),
                            ARCA_STATUS_OK
                        );
                        assert_eq!(resolved as usize, *exp_idx);
                    }
                    if let Some(exp_applied) = case.expected_change_applied_count {
                        assert_eq!(accepted_total as usize, exp_applied);
                    }
                    let mut hash = ArcaHash32::default();
                    assert_eq!(arca_runtime_state_hash(replica, &mut hash), ARCA_STATUS_OK);
                    let state_hash_hex = KernelStateHash::from_bytes(hash.bytes).to_hex();
                    assert_eq!(
                        state_hash_hex, case.expected_state_hash_hex,
                        "case {} hash mismatch",
                        case.id
                    );
                    if let Some(ref prev_hash) = canonical_hash {
                        assert_eq!(&state_hash_hex, prev_hash);
                    } else {
                        canonical_hash = Some(state_hash_hex);
                        canonical_visible = Some(vis_str);
                    }
                    assert_eq!(arca_runtime_destroy(&mut replica), ARCA_STATUS_OK);
                }
                c_abi_digests.push(ConnectorVectorDigest {
                    id: case.id,
                    kind: "text-v1".to_string(),
                    visible_text: canonical_visible.unwrap(),
                    state_hash_hex: canonical_hash.unwrap(),
                });
            }

            // 2. Abstract replication vectors (`replication-v1-cases.json`)
            // 2a. child-before-parent
            {
                let mut author = ptr::null_mut();
                assert_eq!(
                    arca_runtime_new(document_id, scope_id, base_actor, &mut author),
                    ARCA_STATUS_OK
                );
                let mut a1 = ArcaCommitResult::default();
                let mut a2 = ArcaCommitResult::default();
                assert_eq!(
                    transact_root_text(author, text_id, "a1", &mut a1),
                    ARCA_STATUS_OK
                );
                assert_eq!(
                    arca_runtime_insert_text(author, text_id, 2, b"a2".as_ptr(), 2, &mut a2),
                    ARCA_STATUS_OK
                );
                let mut replica = ptr::null_mut();
                assert_eq!(
                    arca_runtime_new(document_id, scope_id, observer_actor, &mut replica),
                    ARCA_STATUS_OK
                );
                let mut r1 = ArcaApplyResult::default();
                assert_eq!(
                    arca_runtime_apply_change(
                        replica,
                        a2.outbound_change.ptr,
                        a2.outbound_change.len,
                        &mut r1,
                    ),
                    ARCA_STATUS_OK
                );
                assert_eq!(r1.accepted_changes, 0);
                assert_eq!(r1.pending_changes, 1);
                let r1_patches =
                    Patch::decode_list_v1(buffer_as_slice(&r1.patch_list_cbor)).unwrap();
                assert!(r1_patches.is_empty());
                let mut r2 = ArcaApplyResult::default();
                assert_eq!(
                    arca_runtime_apply_change(
                        replica,
                        a1.outbound_change.ptr,
                        a1.outbound_change.len,
                        &mut r2,
                    ),
                    ARCA_STATUS_OK
                );
                assert_eq!(r2.accepted_changes, 2);
                assert_eq!(r2.pending_changes, 0);
                let r2_patches =
                    Patch::decode_list_v1(buffer_as_slice(&r2.patch_list_cbor)).unwrap();
                let proj = connector_apply_text_patches(String::new(), &r2_patches);
                assert_eq!(proj, "a1a2");
                let mut vis_buf = ArcaByteBuffer::empty();
                assert_eq!(
                    arca_runtime_visible_text(replica, text_id, &mut vis_buf),
                    ARCA_STATUS_OK
                );
                let vis_str = std::str::from_utf8(buffer_as_slice(&vis_buf))
                    .unwrap()
                    .to_string();
                assert_eq!(vis_str, "a1a2");
                arca_buffer_free(&mut vis_buf);
                let mut hash = ArcaHash32::default();
                assert_eq!(arca_runtime_state_hash(replica, &mut hash), ARCA_STATUS_OK);
                let state_hash_hex = KernelStateHash::from_bytes(hash.bytes).to_hex();
                c_abi_digests.push(ConnectorVectorDigest {
                    id: "child-before-parent".to_string(),
                    kind: "replication-v1".to_string(),
                    visible_text: vis_str,
                    state_hash_hex,
                });
                arca_commit_result_free(&mut a1);
                arca_commit_result_free(&mut a2);
                arca_apply_result_free(&mut r1);
                arca_apply_result_free(&mut r2);
                assert_eq!(arca_runtime_destroy(&mut author), ARCA_STATUS_OK);
                assert_eq!(arca_runtime_destroy(&mut replica), ARCA_STATUS_OK);
            }

            // 2b. duplicate-change
            {
                let mut author = ptr::null_mut();
                assert_eq!(
                    arca_runtime_new(document_id, scope_id, base_actor, &mut author),
                    ARCA_STATUS_OK
                );
                let mut a1 = ArcaCommitResult::default();
                assert_eq!(
                    transact_root_text(author, text_id, "a1", &mut a1),
                    ARCA_STATUS_OK
                );
                let mut replica = ptr::null_mut();
                assert_eq!(
                    arca_runtime_new(document_id, scope_id, observer_actor, &mut replica),
                    ARCA_STATUS_OK
                );
                let mut proj = String::new();
                for i in 0..3 {
                    let mut app = ArcaApplyResult::default();
                    assert_eq!(
                        arca_runtime_apply_change(
                            replica,
                            a1.outbound_change.ptr,
                            a1.outbound_change.len,
                            &mut app,
                        ),
                        ARCA_STATUS_OK
                    );
                    assert_eq!(app.accepted_changes, if i == 0 { 1 } else { 0 });
                    assert_eq!(app.pending_changes, 0);
                    let patches =
                        Patch::decode_list_v1(buffer_as_slice(&app.patch_list_cbor)).unwrap();
                    if i > 0 {
                        assert!(patches.is_empty());
                    }
                    proj = connector_apply_text_patches(proj, &patches);
                    arca_apply_result_free(&mut app);
                }
                assert_eq!(proj, "a1");
                let mut vis_buf = ArcaByteBuffer::empty();
                assert_eq!(
                    arca_runtime_visible_text(replica, text_id, &mut vis_buf),
                    ARCA_STATUS_OK
                );
                let vis_str = std::str::from_utf8(buffer_as_slice(&vis_buf))
                    .unwrap()
                    .to_string();
                assert_eq!(vis_str, "a1");
                arca_buffer_free(&mut vis_buf);
                let mut hash = ArcaHash32::default();
                assert_eq!(arca_runtime_state_hash(replica, &mut hash), ARCA_STATUS_OK);
                let state_hash_hex = KernelStateHash::from_bytes(hash.bytes).to_hex();
                c_abi_digests.push(ConnectorVectorDigest {
                    id: "duplicate-change".to_string(),
                    kind: "replication-v1".to_string(),
                    visible_text: vis_str,
                    state_hash_hex,
                });
                arca_commit_result_free(&mut a1);
                assert_eq!(arca_runtime_destroy(&mut author), ARCA_STATUS_OK);
                assert_eq!(arca_runtime_destroy(&mut replica), ARCA_STATUS_OK);
            }

            // 2c. actor-fork-deterministic-winner
            {
                let mut author_a = ptr::null_mut();
                let mut author_b = ptr::null_mut();
                assert_eq!(
                    arca_runtime_new(document_id, scope_id, base_actor, &mut author_a),
                    ARCA_STATUS_OK
                );
                assert_eq!(
                    arca_runtime_new(document_id, scope_id, base_actor, &mut author_b),
                    ARCA_STATUS_OK
                );
                let mut fa = ArcaCommitResult::default();
                let mut fb = ArcaCommitResult::default();
                // Two replicas of one actor create the same root text and fill it differently.
                assert_eq!(
                    transact_root_text(author_a, text_id, "fork-alpha", &mut fa),
                    ARCA_STATUS_OK
                );
                assert_eq!(
                    transact_root_text(author_b, text_id, "fork-beta", &mut fb),
                    ARCA_STATUS_OK
                );
                let (low_bytes, high_bytes, low_text) = if fa.change_id.bytes < fb.change_id.bytes {
                    (
                        buffer_as_slice(&fa.outbound_change).to_vec(),
                        buffer_as_slice(&fb.outbound_change).to_vec(),
                        "fork-alpha",
                    )
                } else {
                    (
                        buffer_as_slice(&fb.outbound_change).to_vec(),
                        buffer_as_slice(&fa.outbound_change).to_vec(),
                        "fork-beta",
                    )
                };
                let mut canonical_vis: Option<String> = None;
                let mut canonical_hash: Option<String> = None;
                for order in [[&low_bytes, &high_bytes], [&high_bytes, &low_bytes]] {
                    let mut replica = ptr::null_mut();
                    assert_eq!(
                        arca_runtime_new(document_id, scope_id, observer_actor, &mut replica),
                        ARCA_STATUS_OK
                    );
                    for ch in order {
                        let mut app = ArcaApplyResult::default();
                        assert_eq!(
                            arca_runtime_apply_change(
                                replica,
                                ch.as_ptr(),
                                ch.len() as u64,
                                &mut app,
                            ),
                            ARCA_STATUS_OK
                        );
                        arca_apply_result_free(&mut app);
                    }
                    let mut vis_buf = ArcaByteBuffer::empty();
                    assert_eq!(
                        arca_runtime_visible_text(replica, text_id, &mut vis_buf),
                        ARCA_STATUS_OK
                    );
                    let vis_str = std::str::from_utf8(buffer_as_slice(&vis_buf))
                        .unwrap()
                        .to_string();
                    assert_eq!(vis_str, low_text);
                    arca_buffer_free(&mut vis_buf);
                    let mut hash = ArcaHash32::default();
                    assert_eq!(arca_runtime_state_hash(replica, &mut hash), ARCA_STATUS_OK);
                    let state_hash_hex = KernelStateHash::from_bytes(hash.bytes).to_hex();
                    if let Some(ref prev_hash) = canonical_hash {
                        assert_eq!(&state_hash_hex, prev_hash);
                    } else {
                        canonical_hash = Some(state_hash_hex);
                        canonical_vis = Some(vis_str);
                    }
                    assert_eq!(arca_runtime_destroy(&mut replica), ARCA_STATUS_OK);
                }
                c_abi_digests.push(ConnectorVectorDigest {
                    id: "actor-fork-deterministic-winner".to_string(),
                    kind: "replication-v1".to_string(),
                    visible_text: canonical_vis.unwrap(),
                    state_hash_hex: canonical_hash.unwrap(),
                });
                arca_commit_result_free(&mut fa);
                arca_commit_result_free(&mut fb);
                assert_eq!(arca_runtime_destroy(&mut author_a), ARCA_STATUS_OK);
                assert_eq!(arca_runtime_destroy(&mut author_b), ARCA_STATUS_OK);
            }

            // 2d & 2e. three-concurrent-change-permutations and merge-barrier-collapses-frontier
            {
                let actors = [
                    id_from_slice(actor("00000000000000000000000000000001").as_bytes()),
                    id_from_slice(actor("00000000000000000000000000000002").as_bytes()),
                    id_from_slice(actor("00000000000000000000000000000003").as_bytes()),
                ];
                let payloads: [&[u8]; 3] = [b"a1", b"b1", b"c1"];
                // A base document creates the shared text, and each author restores its snapshot,
                // so the three changes stay concurrent edits of the same text.
                let mut vector_base = ptr::null_mut();
                assert_eq!(
                    arca_runtime_new(document_id, scope_id, base_actor, &mut vector_base),
                    ARCA_STATUS_OK
                );
                let mut base_commit = ArcaCommitResult::default();
                assert_eq!(
                    transact_root_text(vector_base, text_id, "", &mut base_commit),
                    ARCA_STATUS_OK
                );
                arca_commit_result_free(&mut base_commit);
                let mut vector_snapshot = ArcaSnapshotArtifact::default();
                assert_eq!(
                    arca_runtime_snapshot(vector_base, &mut vector_snapshot),
                    ARCA_STATUS_OK
                );
                let vector_blob = buffer_as_slice(&vector_snapshot.snapshot_blob_bytes).to_vec();
                arca_snapshot_artifact_free(&mut vector_snapshot);
                assert_eq!(arca_runtime_destroy(&mut vector_base), ARCA_STATUS_OK);
                let restore_from_base = |actor_id: ArcaId16| -> *mut ArcaRuntime {
                    let mut restored = ptr::null_mut();
                    assert_eq!(
                        arca_runtime_from_snapshot(
                            vector_blob.as_ptr(),
                            vector_blob.len() as u64,
                            actor_id,
                            &mut restored,
                        ),
                        ARCA_STATUS_OK
                    );
                    restored
                };
                let mut changes: Vec<Vec<u8>> = Vec::new();
                for i in 0..3 {
                    let mut rt = restore_from_base(actors[i]);
                    let mut commit = ArcaCommitResult::default();
                    assert_eq!(
                        arca_runtime_insert_text(
                            rt,
                            text_id,
                            0,
                            payloads[i].as_ptr(),
                            2,
                            &mut commit,
                        ),
                        ARCA_STATUS_OK
                    );
                    changes.push(buffer_as_slice(&commit.outbound_change).to_vec());
                    arca_commit_result_free(&mut commit);
                    assert_eq!(arca_runtime_destroy(&mut rt), ARCA_STATUS_OK);
                }
                let mut perm_vis: Option<String> = None;
                let mut perm_hash: Option<String> = None;
                for order in connector_permutations(vec![0, 1, 2]) {
                    let mut replica = restore_from_base(observer_actor);
                    let mut proj = String::new();
                    for idx in order {
                        let mut app = ArcaApplyResult::default();
                        assert_eq!(
                            arca_runtime_apply_change(
                                replica,
                                changes[idx].as_ptr(),
                                changes[idx].len() as u64,
                                &mut app,
                            ),
                            ARCA_STATUS_OK
                        );
                        let patches =
                            Patch::decode_list_v1(buffer_as_slice(&app.patch_list_cbor)).unwrap();
                        proj = connector_apply_text_patches(proj, &patches);
                        arca_apply_result_free(&mut app);
                    }
                    assert_eq!(proj, "a1b1c1");
                    let mut vis_buf = ArcaByteBuffer::empty();
                    assert_eq!(
                        arca_runtime_visible_text(replica, text_id, &mut vis_buf),
                        ARCA_STATUS_OK
                    );
                    let vis_str = std::str::from_utf8(buffer_as_slice(&vis_buf))
                        .unwrap()
                        .to_string();
                    assert_eq!(vis_str, "a1b1c1");
                    arca_buffer_free(&mut vis_buf);
                    let mut hash = ArcaHash32::default();
                    assert_eq!(arca_runtime_state_hash(replica, &mut hash), ARCA_STATUS_OK);
                    let state_hash_hex = KernelStateHash::from_bytes(hash.bytes).to_hex();
                    if let Some(ref prev_hash) = perm_hash {
                        assert_eq!(&state_hash_hex, prev_hash);
                    } else {
                        perm_hash = Some(state_hash_hex);
                        perm_vis = Some(vis_str);
                    }
                    assert_eq!(arca_runtime_destroy(&mut replica), ARCA_STATUS_OK);
                }
                c_abi_digests.push(ConnectorVectorDigest {
                    id: "three-concurrent-change-permutations".to_string(),
                    kind: "replication-v1".to_string(),
                    visible_text: perm_vis.unwrap(),
                    state_hash_hex: perm_hash.unwrap(),
                });

                let actor_4 = id_from_slice(actor("00000000000000000000000000000004").as_bytes());
                let mut barrier_rt = restore_from_base(actor_4);
                for ch in &changes {
                    let mut app = ArcaApplyResult::default();
                    assert_eq!(
                        arca_runtime_apply_change(
                            barrier_rt,
                            ch.as_ptr(),
                            ch.len() as u64,
                            &mut app,
                        ),
                        ARCA_STATUS_OK
                    );
                    arca_apply_result_free(&mut app);
                }
                let mut barrier_commit = ArcaCommitResult::default();
                assert_eq!(
                    arca_runtime_insert_text(
                        barrier_rt,
                        text_id,
                        6,
                        b"!".as_ptr(),
                        1,
                        &mut barrier_commit,
                    ),
                    ARCA_STATUS_OK
                );
                let barrier_bytes = buffer_as_slice(&barrier_commit.outbound_change).to_vec();
                let barrier_hash_hex =
                    KernelStateHash::from_bytes(barrier_commit.state_hash.bytes).to_hex();
                arca_commit_result_free(&mut barrier_commit);
                assert_eq!(arca_runtime_destroy(&mut barrier_rt), ARCA_STATUS_OK);

                let mut barrier_vis: Option<String> = None;
                let mut barrier_perm_hash: Option<String> = None;
                for order in connector_permutations(vec![0, 1, 2]) {
                    let mut replica = restore_from_base(observer_actor);
                    for idx in order {
                        let mut app = ArcaApplyResult::default();
                        assert_eq!(
                            arca_runtime_apply_change(
                                replica,
                                changes[idx].as_ptr(),
                                changes[idx].len() as u64,
                                &mut app,
                            ),
                            ARCA_STATUS_OK
                        );
                        arca_apply_result_free(&mut app);
                    }
                    let mut app_barrier = ArcaApplyResult::default();
                    assert_eq!(
                        arca_runtime_apply_change(
                            replica,
                            barrier_bytes.as_ptr(),
                            barrier_bytes.len() as u64,
                            &mut app_barrier,
                        ),
                        ARCA_STATUS_OK
                    );
                    arca_apply_result_free(&mut app_barrier);
                    let mut vis_buf = ArcaByteBuffer::empty();
                    assert_eq!(
                        arca_runtime_visible_text(replica, text_id, &mut vis_buf),
                        ARCA_STATUS_OK
                    );
                    let vis_str = std::str::from_utf8(buffer_as_slice(&vis_buf))
                        .unwrap()
                        .to_string();
                    assert_eq!(vis_str, "a1b1c1!");
                    arca_buffer_free(&mut vis_buf);
                    let mut hash = ArcaHash32::default();
                    assert_eq!(arca_runtime_state_hash(replica, &mut hash), ARCA_STATUS_OK);
                    let state_hash_hex = KernelStateHash::from_bytes(hash.bytes).to_hex();
                    assert_eq!(state_hash_hex, barrier_hash_hex);
                    barrier_vis = Some(vis_str);
                    barrier_perm_hash = Some(state_hash_hex);
                    assert_eq!(arca_runtime_destroy(&mut replica), ARCA_STATUS_OK);
                }
                c_abi_digests.push(ConnectorVectorDigest {
                    id: "merge-barrier-collapses-frontier".to_string(),
                    kind: "replication-v1".to_string(),
                    visible_text: barrier_vis.unwrap(),
                    state_hash_hex: barrier_perm_hash.unwrap(),
                });
            }
        }

        // 3. Binary goldens across C ABI (`empty-runtime`, `populated-authoring`,
        // 10 `command_vectors`, `transaction_lifecycle`, `anchor_vectors`, `undo_vectors`):
        c_abi_digests.extend(run_ffi_command_vectors_and_projections_digests());
        c_abi_digests.extend(run_ffi_transaction_lifecycle_anchor_and_undo_digests());

        assert_eq!(c_abi_digests.len(), 29);
        assert_eq!(c_abi_digests, expected_digests);
        assert_eq!(
            c_abi_digests,
            collab_conformance::pinned_connector_digests(),
            "C ABI digests must equal the frozen connector-digests-v1.json pin by value"
        );

        if std::env::var_os("ARCANINE_PRINT_CONNECTOR_DIGESTS").is_some() {
            println!(
                "ARCANINE_CONNECTOR_DIGESTS_JSON={}",
                collab_conformance::format_connector_digests_json(&c_abi_digests)
            );
        }
    }

    #[test]
    fn v1_1_identity_batch_and_projection_entry_points_round_trip_and_fail_closed() {
        unsafe {
            let doc_id = ArcaId16 { bytes: [0x11; 16] };
            let scope_id = ArcaId16 { bytes: [0x22; 16] };
            let actor_a = ArcaId16 { bytes: [0x33; 16] };
            let actor_b = ArcaId16 { bytes: [0x44; 16] };

            let mut rt_a = ptr::null_mut();
            let mut rt_b = ptr::null_mut();
            assert_eq!(
                arca_runtime_new(doc_id, scope_id, actor_a, &mut rt_a),
                ARCA_STATUS_OK
            );
            assert_eq!(
                arca_runtime_new(doc_id, scope_id, actor_b, &mut rt_b),
                ARCA_STATUS_OK
            );

            // 1. Identity accessors + garbage output zero-initialization + snapshot restore
            let mut out_doc = ArcaId16 { bytes: [0xa5; 16] };
            let mut out_scope = ArcaId16 { bytes: [0xa5; 16] };
            let mut out_actor = ArcaId16 { bytes: [0xa5; 16] };
            assert_eq!(
                arca_runtime_document_id(ptr::null(), &mut out_doc),
                ARCA_STATUS_NULL_POINTER
            );
            assert_eq!(out_doc, ArcaId16::default());
            assert_eq!(
                arca_runtime_scope_id(ptr::null(), &mut out_scope),
                ARCA_STATUS_NULL_POINTER
            );
            assert_eq!(out_scope, ArcaId16::default());
            assert_eq!(
                arca_runtime_actor_id(ptr::null(), &mut out_actor),
                ARCA_STATUS_NULL_POINTER
            );
            assert_eq!(out_actor, ArcaId16::default());
            assert_eq!(
                arca_runtime_document_id(rt_a, ptr::null_mut()),
                ARCA_STATUS_NULL_POINTER
            );
            assert_eq!(
                arca_runtime_scope_id(rt_a, ptr::null_mut()),
                ARCA_STATUS_NULL_POINTER
            );
            assert_eq!(
                arca_runtime_actor_id(rt_a, ptr::null_mut()),
                ARCA_STATUS_NULL_POINTER
            );

            assert_eq!(arca_runtime_document_id(rt_a, &mut out_doc), ARCA_STATUS_OK);
            assert_eq!(arca_runtime_scope_id(rt_a, &mut out_scope), ARCA_STATUS_OK);
            assert_eq!(arca_runtime_actor_id(rt_a, &mut out_actor), ARCA_STATUS_OK);
            assert_eq!(out_doc, doc_id);
            assert_eq!(out_scope, scope_id);
            assert_eq!(out_actor, actor_a);

            // 2. Projection cursor + projected host command + cursor mismatch subcodes
            let mut cursor_a = ArcaProjectionCursor {
                instance_id: ArcaId16 { bytes: [0xa5; 16] },
                revision: 999,
            };
            assert_eq!(
                arca_runtime_projection_cursor(ptr::null(), &mut cursor_a),
                ARCA_STATUS_NULL_POINTER
            );
            assert_eq!(cursor_a, ArcaProjectionCursor::default());
            assert_eq!(
                arca_runtime_projection_cursor(rt_a, ptr::null_mut()),
                ARCA_STATUS_NULL_POINTER
            );
            assert_eq!(
                arca_runtime_projection_cursor(rt_a, &mut cursor_a),
                ARCA_STATUS_OK
            );
            assert_ne!(cursor_a.instance_id, ArcaId16::default());
            assert_eq!(cursor_a.revision, 0);

            let mut cursor_b = ArcaProjectionCursor::default();
            assert_eq!(
                arca_runtime_projection_cursor(rt_b, &mut cursor_b),
                ARCA_STATUS_OK
            );
            assert_ne!(cursor_a.instance_id, cursor_b.instance_id);

            let create_root_cmd =
                collab_history::encode_host_step(&Command::CreateRootText).unwrap();

            // Zero instance_id -> ARCA_STATUS_REVISION_MISMATCH (ProjectionInstanceMismatch = 2)
            let mut commit = ArcaCommitResult::default();
            let mut batch_cbor = ArcaByteBuffer::empty();
            assert_eq!(
                arca_runtime_transact_projected_host_command(
                    rt_a,
                    ArcaProjectionCursor::default(),
                    1,
                    create_root_cmd.as_ptr(),
                    create_root_cmd.len() as u64,
                    &mut commit,
                    &mut batch_cbor,
                ),
                ARCA_STATUS_REVISION_MISMATCH
            );
            let mut err_detail = ArcaErrorDetail::default();
            assert_eq!(
                arca_runtime_last_error(rt_a, &mut err_detail),
                ARCA_STATUS_OK
            );
            assert_eq!(
                err_detail.subcode,
                ARCA_SUBCODE_REVISION_PROJECTION_INSTANCE_MISMATCH
            );

            // Foreign instance_id -> ARCA_STATUS_REVISION_MISMATCH (subcode = 2)
            assert_eq!(
                arca_runtime_transact_projected_host_command(
                    rt_a,
                    cursor_b,
                    1,
                    create_root_cmd.as_ptr(),
                    create_root_cmd.len() as u64,
                    &mut commit,
                    &mut batch_cbor,
                ),
                ARCA_STATUS_REVISION_MISMATCH
            );
            assert_eq!(
                arca_runtime_last_error(rt_a, &mut err_detail),
                ARCA_STATUS_OK
            );
            assert_eq!(
                err_detail.subcode,
                ARCA_SUBCODE_REVISION_PROJECTION_INSTANCE_MISMATCH
            );

            // Stale/future revision -> ARCA_STATUS_REVISION_MISMATCH (subcode = 1, primary=expected, secondary=actual)
            let wrong_rev_cursor = ArcaProjectionCursor {
                instance_id: cursor_a.instance_id,
                revision: 5,
            };
            assert_eq!(
                arca_runtime_transact_projected_host_command(
                    rt_a,
                    wrong_rev_cursor,
                    1,
                    create_root_cmd.as_ptr(),
                    create_root_cmd.len() as u64,
                    &mut commit,
                    &mut batch_cbor,
                ),
                ARCA_STATUS_REVISION_MISMATCH
            );
            assert_eq!(
                arca_runtime_last_error(rt_a, &mut err_detail),
                ARCA_STATUS_OK
            );
            assert_eq!(
                err_detail.subcode,
                ARCA_SUBCODE_REVISION_STALE_PROJECTION_REVISION
            );
            assert_eq!(err_detail.primary_value, 5);
            assert_eq!(err_detail.secondary_value, 0);

            // undoable > 1 -> ARCA_STATUS_INVALID_ARGUMENT
            assert_eq!(
                arca_runtime_transact_projected_host_command(
                    rt_a,
                    cursor_a,
                    2,
                    create_root_cmd.as_ptr(),
                    create_root_cmd.len() as u64,
                    &mut commit,
                    &mut batch_cbor,
                ),
                ARCA_STATUS_INVALID_ARGUMENT
            );

            // Valid projected host command #1: CreateRootText (0 -> 1)
            assert_eq!(
                arca_runtime_transact_projected_host_command(
                    rt_a,
                    cursor_a,
                    1,
                    create_root_cmd.as_ptr(),
                    create_root_cmd.len() as u64,
                    &mut commit,
                    &mut batch_cbor,
                ),
                ARCA_STATUS_OK
            );
            let created =
                collab_history::decode_created_identities(buffer_as_slice(&commit.created_cbor))
                    .unwrap();
            let [collab_types::CreatedIdentity::RootText(root_text_core)] = created.as_slice()
            else {
                panic!("expected one created root text, got {created:?}");
            };
            let change_1 = buffer_as_slice(&commit.outbound_change).to_vec();
            let batch_1 = buffer_as_slice(&batch_cbor).to_vec();
            arca_commit_result_free(&mut commit);
            arca_buffer_free(&mut batch_cbor);

            // Validate batch_1 against consumer cursor_a (0 -> 1, Apply)
            let mut next_cursor = ArcaProjectionCursor::default();
            let mut disposition = 99u8;
            assert_eq!(
                arca_validate_patch_batch(
                    cursor_a,
                    batch_1.as_ptr(),
                    batch_1.len() as u64,
                    &mut next_cursor,
                    &mut disposition,
                ),
                ARCA_STATUS_OK
            );
            assert_eq!(disposition, ARCA_BATCH_DISPOSITION_APPLY);
            assert_eq!(next_cursor.instance_id, cursor_a.instance_id);
            assert_eq!(next_cursor.revision, 1);

            // Re-validating batch_1 at cursor revision 1 -> IgnoredOld, cursor stays 1
            let mut same_cursor = ArcaProjectionCursor::default();
            assert_eq!(
                arca_validate_patch_batch(
                    next_cursor,
                    batch_1.as_ptr(),
                    batch_1.len() as u64,
                    &mut same_cursor,
                    &mut disposition,
                ),
                ARCA_STATUS_OK
            );
            assert_eq!(disposition, ARCA_BATCH_DISPOSITION_IGNORED_OLD);
            assert_eq!(same_cursor, next_cursor);

            // Valid projected host command #2 (batch tag 14: InsertText + SetMark, 1 -> 2)
            let host_tx = collab_history::encode_host_transaction(&[
                Command::InsertText {
                    text_id: *root_text_core,
                    scalar_index: 0,
                    text: "hello v1.1".into(),
                },
                Command::SetMark {
                    text_id: *root_text_core,
                    start_scalar: 0,
                    end_scalar: 5,
                    key: "core.bold".into(),
                    value: CanonicalValue::Bool(true),
                    boundary_mode: MarkBoundaryMode::Fixed,
                },
            ])
            .unwrap();
            assert_eq!(
                arca_runtime_transact_projected_host_command(
                    rt_a,
                    next_cursor,
                    1,
                    host_tx.as_ptr(),
                    host_tx.len() as u64,
                    &mut commit,
                    &mut batch_cbor,
                ),
                ARCA_STATUS_OK
            );
            let change_2 = buffer_as_slice(&commit.outbound_change).to_vec();
            let batch_2 = buffer_as_slice(&batch_cbor).to_vec();
            let state_hash_a = commit.state_hash;
            arca_commit_result_free(&mut commit);
            arca_buffer_free(&mut batch_cbor);

            // Sequence gap: validating batch_2 (1 -> 2) against stale cursor_a (0) -> subcode 6
            assert_eq!(
                arca_validate_patch_batch(
                    cursor_a,
                    batch_2.as_ptr(),
                    batch_2.len() as u64,
                    &mut same_cursor,
                    &mut disposition,
                ),
                ARCA_STATUS_REVISION_MISMATCH
            );
            assert_eq!(arca_last_thread_error(&mut err_detail), ARCA_STATUS_OK);
            assert_eq!(
                err_detail.subcode,
                ARCA_SUBCODE_REVISION_RESYNC_SEQUENCE_MISMATCH
            );

            // Foreign instance on arca_validate_patch_batch -> subcode 3
            assert_eq!(
                arca_validate_patch_batch(
                    cursor_b,
                    batch_1.as_ptr(),
                    batch_1.len() as u64,
                    &mut same_cursor,
                    &mut disposition,
                ),
                ARCA_STATUS_REVISION_MISMATCH
            );
            assert_eq!(arca_last_thread_error(&mut err_detail), ARCA_STATUS_OK);
            assert_eq!(
                err_detail.subcode,
                ARCA_SUBCODE_REVISION_RESYNC_DIFFERENT_INSTANCE
            );

            // Resync recovery via arca_runtime_projection_snapshot
            let mut snap_cursor = ArcaProjectionCursor::default();
            let mut snap_artifact = ArcaSnapshotArtifact::default();
            assert_eq!(
                arca_runtime_projection_snapshot(rt_a, &mut snap_cursor, &mut snap_artifact),
                ARCA_STATUS_OK
            );
            assert_eq!(snap_cursor.instance_id, cursor_a.instance_id);
            assert_eq!(snap_cursor.revision, 2);
            assert_eq!(snap_artifact.kernel_state_hash, state_hash_a);

            // Restored runtime preserves document_id and scope_id, adopts new actor_id, and mints fresh cursor
            let actor_c = ArcaId16 { bytes: [0x55; 16] };
            let mut rt_restored = ptr::null_mut();
            assert_eq!(
                arca_runtime_from_snapshot(
                    snap_artifact.snapshot_blob_bytes.ptr,
                    snap_artifact.snapshot_blob_bytes.len,
                    actor_c,
                    &mut rt_restored,
                ),
                ARCA_STATUS_OK
            );
            arca_snapshot_artifact_free(&mut snap_artifact);
            assert_eq!(
                arca_runtime_document_id(rt_restored, &mut out_doc),
                ARCA_STATUS_OK
            );
            assert_eq!(
                arca_runtime_scope_id(rt_restored, &mut out_scope),
                ARCA_STATUS_OK
            );
            assert_eq!(
                arca_runtime_actor_id(rt_restored, &mut out_actor),
                ARCA_STATUS_OK
            );
            assert_eq!(out_doc, doc_id);
            assert_eq!(out_scope, scope_id);
            assert_eq!(out_actor, actor_c);
            let mut restored_cursor = ArcaProjectionCursor::default();
            assert_eq!(
                arca_runtime_projection_cursor(rt_restored, &mut restored_cursor),
                ARCA_STATUS_OK
            );
            assert_ne!(restored_cursor.instance_id, snap_cursor.instance_id);
            assert_eq!(restored_cursor.revision, 0);
            assert_eq!(arca_runtime_destroy(&mut rt_restored), ARCA_STATUS_OK);

            // 3. Batch apply (`arca_runtime_apply_changes` & `arca_runtime_apply_changes_projected`):
            // pointer validation, atomic rollback, and single-revision bump on out-of-order batch!
            let mut apply_res = ArcaApplyResult::default();
            // Empty batch with NULL changes_ptr is OK and does not bump cursor
            assert_eq!(
                arca_runtime_apply_changes(rt_b, ptr::null(), 0, &mut apply_res),
                ARCA_STATUS_OK
            );
            assert_eq!(apply_res.accepted_changes, 0);
            arca_apply_result_free(&mut apply_res);
            let mut check_cursor_b = ArcaProjectionCursor::default();
            assert_eq!(
                arca_runtime_projection_cursor(rt_b, &mut check_cursor_b),
                ARCA_STATUS_OK
            );
            assert_eq!(check_cursor_b, cursor_b);

            // Non-empty batch with NULL changes_ptr fails closed
            assert_eq!(
                arca_runtime_apply_changes(rt_b, ptr::null(), 1, &mut apply_res),
                ARCA_STATUS_NULL_POINTER
            );

            // Second element with ptr=NULL, len=5 fails closed BEFORE mutating rt_b!
            let before_hash_b = {
                let mut h = ArcaHash32::default();
                assert_eq!(arca_runtime_state_hash(rt_b, &mut h), ARCA_STATUS_OK);
                h
            };
            let null_second = [
                ArcaByteSlice::from_slice(&change_1),
                ArcaByteSlice {
                    ptr: ptr::null(),
                    len: 5,
                },
            ];
            assert_eq!(
                arca_runtime_apply_changes(
                    rt_b,
                    null_second.as_ptr(),
                    null_second.len() as u64,
                    &mut apply_res,
                ),
                ARCA_STATUS_NULL_POINTER
            );
            let mut after_null_hash_b = ArcaHash32::default();
            assert_eq!(
                arca_runtime_state_hash(rt_b, &mut after_null_hash_b),
                ARCA_STATUS_OK
            );
            assert_eq!(after_null_hash_b, before_hash_b);

            // Second element with malformed CBOR rolls back change_1 atomically!
            let bad_cbor = [0xffu8];
            let bad_second = [
                ArcaByteSlice::from_slice(&change_1),
                ArcaByteSlice::from_slice(&bad_cbor),
            ];
            assert_eq!(
                arca_runtime_apply_changes_projected(
                    rt_b,
                    bad_second.as_ptr(),
                    bad_second.len() as u64,
                    &mut apply_res,
                    &mut batch_cbor,
                ),
                ARCA_STATUS_CODEC_ERROR
            );
            assert_eq!(
                arca_runtime_state_hash(rt_b, &mut after_null_hash_b),
                ARCA_STATUS_OK
            );
            assert_eq!(after_null_hash_b, before_hash_b);
            assert_eq!(
                arca_runtime_projection_cursor(rt_b, &mut check_cursor_b),
                ARCA_STATUS_OK
            );
            assert_eq!(check_cursor_b, cursor_b);

            // Out-of-order batch `[change_2, change_1]` via `arca_runtime_apply_changes_projected`
            // accepts both changes atomically and advances projection revision ONCE (0 -> 1)!
            let out_of_order = [
                ArcaByteSlice::from_slice(&change_2),
                ArcaByteSlice::from_slice(&change_1),
            ];
            assert_eq!(
                arca_runtime_apply_changes_projected(
                    rt_b,
                    out_of_order.as_ptr(),
                    out_of_order.len() as u64,
                    &mut apply_res,
                    &mut batch_cbor,
                ),
                ARCA_STATUS_OK
            );
            assert_eq!(apply_res.accepted_changes, 2);
            assert_eq!(apply_res.pending_changes, 0);
            assert_eq!(apply_res.state_hash, state_hash_a);
            let mut next_cursor_b = ArcaProjectionCursor::default();
            assert_eq!(
                arca_validate_patch_batch(
                    cursor_b,
                    batch_cbor.ptr,
                    batch_cbor.len,
                    &mut next_cursor_b,
                    &mut disposition,
                ),
                ARCA_STATUS_OK
            );
            assert_eq!(disposition, ARCA_BATCH_DISPOSITION_APPLY);
            assert_eq!(next_cursor_b.instance_id, cursor_b.instance_id);
            assert_eq!(next_cursor_b.revision, 1);

            arca_apply_result_free(&mut apply_res);
            arca_buffer_free(&mut batch_cbor);
            assert_eq!(arca_runtime_destroy(&mut rt_b), ARCA_STATUS_OK);
            assert_eq!(arca_runtime_destroy(&mut rt_a), ARCA_STATUS_OK);
        }
    }

    #[test]
    fn block_kernel_v4_goldens_c_abi_verifies_all_54_items() {
        fn bytes_to_hex_lower(bytes: &[u8]) -> String {
            let mut out = String::with_capacity(bytes.len() * 2);
            for byte in bytes {
                use std::fmt::Write as _;
                let _ = write!(&mut out, "{byte:02x}");
            }
            out
        }

        fn cbor_to_golden_json(value: &CborValue) -> Value {
            match value {
                CborValue::Bool(flag) => serde_json::json!({ "bool": flag }),
                CborValue::Int(n) => serde_json::json!({ "int": n }),
                CborValue::Text(s) => serde_json::json!({ "text": s }),
                CborValue::Bytes(b) => serde_json::json!({ "bytes": bytes_to_hex_lower(b) }),
                CborValue::Array(items) => serde_json::json!({
                    "array": items.iter().map(cbor_to_golden_json).collect::<Vec<_>>(),
                }),
                CborValue::Map(entries) => {
                    let mut map = serde_json::Map::new();
                    for (k, v) in entries {
                        let CborValue::Text(key) = k else {
                            panic!("expected text map key in mark value");
                        };
                        map.insert(key.clone(), cbor_to_golden_json(v));
                    }
                    serde_json::json!({ "map": map })
                }
                CborValue::Null => serde_json::json!("null"),
                _ => panic!("unexpected encode-only CborValue variant"),
            }
        }

        fn scalar_to_utf16_offsets(text: &str) -> Vec<usize> {
            let mut offsets = Vec::with_capacity(text.chars().count() + 1);
            let mut utf16 = 0usize;
            offsets.push(0);
            for ch in text.chars() {
                utf16 += ch.len_utf16();
                offsets.push(utf16);
            }
            offsets
        }

        let root: Value = serde_json::from_str(BLOCK_KERNEL_GOLDENS).unwrap();
        let cases = root["cases"].as_array().unwrap();
        let rejections = root["rejections"].as_array().unwrap();
        let changes = root["changes"].as_array().unwrap();
        let frames = root["frames"].as_array().unwrap();
        assert_eq!(cases.len(), 16);
        assert_eq!(rejections.len(), 22);
        assert_eq!(changes.len(), 7);
        assert_eq!(frames.len(), 9);
        assert_eq!(
            cases.len() + rejections.len() + changes.len() + frames.len(),
            54
        );

        let actor_restore = ArcaId16 { bytes: [0x79; 16] };

        // 1. All 16 canonical snapshot cases
        for entry in cases {
            let id = entry["id"].as_str().unwrap();
            let blob_bytes = hex_to_bytes(entry["snapshot_blob_hex"].as_str().unwrap());
            let expected_blob_hash = hex_to_bytes(entry["snapshot_blob_hash"].as_str().unwrap());
            let expected_canonical_bytes =
                hex_to_bytes(entry["canonical_state_hex"].as_str().unwrap());
            let expected_state_hash = hex_to_bytes(entry["kernel_state_hash"].as_str().unwrap());
            let expected_registry_hash = hex_to_bytes(entry["registry_hash"].as_str().unwrap());
            let registry_bytes = hex_to_bytes(entry["registry_hex"].as_str().unwrap());
            let CborValue::Array(reg_arr) = decode_canonical(&registry_bytes).unwrap() else {
                panic!("case {id}: registry_hex must be array");
            };
            let CborValue::Array(carried_entries) = &reg_arr[1] else {
                panic!("case {id}: registry entries must be array");
            };

            unsafe {
                let mut rt: *mut ArcaRuntime = ptr::null_mut();
                assert_eq!(
                    arca_runtime_from_snapshot(
                        blob_bytes.as_ptr(),
                        blob_bytes.len() as u64,
                        actor_restore,
                        &mut rt,
                    ),
                    ARCA_STATUS_OK,
                    "case {id} failed snapshot restore"
                );

                let mut state_hash = ArcaHash32::default();
                assert_eq!(arca_runtime_state_hash(rt, &mut state_hash), ARCA_STATUS_OK);
                assert_eq!(
                    state_hash.bytes.as_slice(),
                    expected_state_hash.as_slice(),
                    "case {id}"
                );

                let mut reg_hash = ArcaHash32::default();
                assert_eq!(
                    arca_runtime_official_registry_sha256(rt, &mut reg_hash),
                    ARCA_STATUS_OK
                );
                assert_eq!(
                    reg_hash.bytes.as_slice(),
                    expected_registry_hash.as_slice(),
                    "case {id}"
                );

                let mut snap = ArcaSnapshotArtifact::default();
                assert_eq!(arca_runtime_snapshot(rt, &mut snap), ARCA_STATUS_OK);
                let out_blob = slice::from_raw_parts(
                    snap.snapshot_blob_bytes.ptr,
                    snap.snapshot_blob_bytes.len as usize,
                );
                let out_state = slice::from_raw_parts(
                    snap.canonical_state_bytes.ptr,
                    snap.canonical_state_bytes.len as usize,
                );
                assert_eq!(out_blob, blob_bytes.as_slice(), "case {id} blob");
                assert_eq!(
                    snap.snapshot_blob_hash.bytes.as_slice(),
                    expected_blob_hash.as_slice(),
                    "case {id} blob hash"
                );
                assert_eq!(
                    out_state,
                    expected_canonical_bytes.as_slice(),
                    "case {id} state"
                );
                assert_eq!(
                    snap.kernel_state_hash.bytes.as_slice(),
                    expected_state_hash.as_slice(),
                    "case {id} state hash"
                );
                arca_snapshot_artifact_free(&mut snap);

                // Read query [8] (effective registry) & [2, [0]] (root children)
                let eff_query = collab_history::encode_read_query(
                    &collab_history::ReadQuery::EffectiveRegistry,
                )
                .unwrap();
                let mut eff_buf = ArcaByteBuffer::empty();
                assert_eq!(
                    arca_runtime_read(rt, eff_query.as_ptr(), eff_query.len() as u64, &mut eff_buf),
                    ARCA_STATUS_OK
                );
                let eff_bytes = slice::from_raw_parts(eff_buf.ptr, eff_buf.len as usize);
                let eff_entries =
                    collab_history::decode_effective_registry_view(eff_bytes).unwrap();
                arca_buffer_free(&mut eff_buf);
                assert_eq!(
                    eff_entries.len(),
                    24 + carried_entries.len(),
                    "case {id} effective registry count"
                );
                for carried in carried_entries {
                    let CborValue::Array(pair) = carried else {
                        panic!("case {id}: carried entry must be array");
                    };
                    let CborValue::Bytes(expected_hash) = &pair[0] else {
                        panic!("case {id}: carried hash must be bytes");
                    };
                    let expected_manifest = canonical_value_from_cbor(pair[1].clone()).unwrap();
                    let found = eff_entries
                        .iter()
                        .find(|(h, _)| h.as_slice() == expected_hash.as_slice())
                        .unwrap_or_else(|| panic!("case {id} missing carried definition"));
                    assert_eq!(found.1, expected_manifest, "case {id} carried manifest");
                }

                let root_children_query = [0x82u8, 0x02, 0x81, 0x00];
                let mut root_buf = ArcaByteBuffer::empty();
                assert_eq!(
                    arca_runtime_read(
                        rt,
                        root_children_query.as_ptr(),
                        root_children_query.len() as u64,
                        &mut root_buf,
                    ),
                    ARCA_STATUS_OK
                );
                arca_buffer_free(&mut root_buf);

                // Verify every text_projections entry via read query [3, text_id]
                for proj in entry["text_projections"].as_array().unwrap() {
                    let text_id = TextId::from_hex(proj["text_id"].as_str().unwrap()).unwrap();
                    let expected_visible = proj["visible_text"].as_str().unwrap();
                    let text_query = collab_history::encode_read_query(
                        &collab_history::ReadQuery::Text(text_id),
                    )
                    .unwrap();
                    let mut text_buf = ArcaByteBuffer::empty();
                    assert_eq!(
                        arca_runtime_read(
                            rt,
                            text_query.as_ptr(),
                            text_query.len() as u64,
                            &mut text_buf,
                        ),
                        ARCA_STATUS_OK
                    );
                    let text_view_cbor = decode_canonical(slice::from_raw_parts(
                        text_buf.ptr,
                        text_buf.len as usize,
                    ))
                    .unwrap();
                    arca_buffer_free(&mut text_buf);

                    let CborValue::Array(items) = text_view_cbor else {
                        panic!("case {id}: text-view must be array");
                    };
                    assert_eq!(items.len(), 4);
                    let CborValue::Bytes(view_tid) = &items[0] else {
                        panic!("case {id}: text_id must be bytes");
                    };
                    assert_eq!(view_tid.as_slice(), text_id.as_bytes().as_slice());
                    let CborValue::Text(actual_visible) = &items[1] else {
                        panic!("case {id}: visible_text must be text");
                    };
                    assert_eq!(actual_visible, expected_visible, "case {id} visible_text");

                    let offsets = scalar_to_utf16_offsets(actual_visible);
                    let CborValue::Array(mark_items) = &items[2] else {
                        panic!("case {id}: marks must be array");
                    };
                    let mut actual_marks = serde_json::Map::new();
                    for mark_item in mark_items {
                        let CborValue::Array(m) = mark_item else {
                            panic!("case {id}: mark tuple");
                        };
                        let CborValue::Text(k) = &m[0] else {
                            panic!("mark key")
                        };
                        let CborValue::Int(s) = m[1] else {
                            panic!("mark start")
                        };
                        let CborValue::Int(e) = m[2] else {
                            panic!("mark end")
                        };
                        let entry_arr = actual_marks
                            .entry(k.clone())
                            .or_insert_with(|| Value::Array(Vec::new()));
                        entry_arr.as_array_mut().unwrap().push(serde_json::json!([
                            offsets[s as usize],
                            offsets[e as usize],
                            cbor_to_golden_json(&m[3]),
                        ]));
                    }
                    let mut expected_marks = serde_json::Map::new();
                    for (k, v) in proj["marks"].as_object().unwrap() {
                        if !v.as_array().unwrap().is_empty() {
                            expected_marks.insert(k.clone(), v.clone());
                        }
                    }
                    assert_eq!(actual_marks, expected_marks, "case {id} marks");

                    let CborValue::Array(inline_items) = &items[3] else {
                        panic!("case {id}: inlines must be array");
                    };
                    let actual_inlines: Vec<(usize, String)> = inline_items
                        .iter()
                        .map(|inl| {
                            let CborValue::Array(tuple) = inl else {
                                panic!("inline tuple")
                            };
                            let CborValue::Int(idx) = tuple[0] else {
                                panic!("inline idx")
                            };
                            let CborValue::Text(kind) = &tuple[1] else {
                                panic!("inline kind")
                            };
                            (offsets[idx as usize], kind.clone())
                        })
                        .collect();
                    let mut expected_inlines: Vec<(usize, String)> = proj["inline_atoms"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .filter_map(|atom| {
                            atom["visible_utf16_index"]
                                .as_u64()
                                .map(|u| (u as usize, atom["kind"].as_str().unwrap().to_string()))
                        })
                        .collect();
                    expected_inlines.sort_by_key(|(idx, _)| *idx);
                    assert_eq!(actual_inlines, expected_inlines, "case {id} inlines");
                }

                assert_eq!(arca_runtime_destroy(&mut rt), ARCA_STATUS_OK);
            }
        }

        // 2. All 22 invalid v4 snapshot rejections
        for rej in rejections {
            let id = rej["id"].as_str().unwrap();
            let expected_err = rej["error"].as_str().unwrap();
            let blob_bytes = hex_to_bytes(rej["snapshot_blob_hex"].as_str().unwrap());
            unsafe {
                let mut rt: *mut ArcaRuntime = ptr::null_mut();
                let status = arca_runtime_from_snapshot(
                    blob_bytes.as_ptr(),
                    blob_bytes.len() as u64,
                    actor_restore,
                    &mut rt,
                );
                assert_ne!(
                    status, ARCA_STATUS_OK,
                    "rejection {id} must not be admitted"
                );
                assert!(rt.is_null(), "rejection {id} must leave handle null");
                let mut detail = ArcaErrorDetail::default();
                assert_eq!(arca_last_thread_error(&mut detail), ARCA_STATUS_OK);
                assert_eq!(detail.status, status, "rejection {id} thread detail status");
                match expected_err {
                    "InvalidComponentPlacement" => assert_eq!(
                        (status, detail.subcode),
                        (
                            ARCA_STATUS_INVALID_COMPONENT_PLACEMENT,
                            ARCA_SUBCODE_KERNEL_INVALID_PLACEMENT
                        ),
                        "rejection {id}"
                    ),
                    "OwnershipConflict" => assert_eq!(
                        (status, detail.subcode),
                        (
                            ARCA_STATUS_COMPONENT_KERNEL_ERROR,
                            ARCA_SUBCODE_KERNEL_OWNERSHIP_CONFLICT
                        ),
                        "rejection {id}"
                    ),
                    "UnsupportedComponentVersion" => assert_eq!(
                        (status, detail.subcode),
                        (
                            ARCA_STATUS_COMPONENT_KERNEL_ERROR,
                            ARCA_SUBCODE_KERNEL_UNSUPPORTED_COMPONENT_VERSION
                        ),
                        "rejection {id}"
                    ),
                    "UnsupportedStateProfile" => assert_eq!(
                        (status, detail.subcode),
                        (
                            ARCA_STATUS_COMPONENT_KERNEL_ERROR,
                            ARCA_SUBCODE_KERNEL_UNSUPPORTED_STATE_PROFILE
                        ),
                        "rejection {id}"
                    ),
                    "InvalidComponentDefinition" => assert_eq!(
                        (status, detail.subcode),
                        (
                            ARCA_STATUS_COMPONENT_KERNEL_ERROR,
                            ARCA_SUBCODE_KERNEL_INVALID_DEFINITION
                        ),
                        "rejection {id}"
                    ),
                    "InvalidSnapshot" => {
                        assert_eq!(status, ARCA_STATUS_INVALID_SNAPSHOT, "rejection {id}");
                        assert!(
                            (1..=13).contains(&detail.subcode),
                            "rejection {id} expected snapshot invariant subcode 1..=13, got {}",
                            detail.subcode
                        );
                    }
                    "Structural" => assert_eq!(
                        (status, detail.subcode),
                        (ARCA_STATUS_STRUCTURAL_ERROR, 0),
                        "rejection {id}"
                    ),
                    "InvalidRange" => assert_eq!(
                        (status, detail.subcode),
                        (ARCA_STATUS_INVALID_RANGE, 0),
                        "rejection {id}"
                    ),
                    other => panic!("unexpected rejection error class {other} for {id}"),
                }
            }
        }

        // 3. All 7 v2 changes verify change_id and cleanly decode & admit onto a fresh runtime
        let change_doc = ArcaId16 { bytes: [0x01; 16] };
        let change_scope = ArcaId16 { bytes: [0x02; 16] };
        let change_actor = ArcaId16 { bytes: [0x09; 16] };
        for ch in changes {
            let id = ch["id"].as_str().unwrap();
            let expected_change_id = ch["change_id"].as_str().unwrap();
            let cbor = hex_to_bytes(ch["canonical_cbor_hex"].as_str().unwrap());
            assert_eq!(
                collab_conformance::compute_change_id_hex(&cbor),
                expected_change_id,
                "change {id} change_id"
            );
            unsafe {
                let mut rt: *mut ArcaRuntime = ptr::null_mut();
                assert_eq!(
                    arca_runtime_new(change_doc, change_scope, change_actor, &mut rt),
                    ARCA_STATUS_OK
                );
                let slice = [ArcaByteSlice::from_slice(&cbor)];
                let mut apply_res = ArcaApplyResult::default();
                assert_eq!(
                    arca_runtime_apply_changes(rt, slice.as_ptr(), 1, &mut apply_res),
                    ARCA_STATUS_OK,
                    "change {id} must decode and admit cleanly"
                );
                assert!(
                    apply_res.accepted_changes + apply_res.pending_changes >= 1,
                    "change {id} must be accepted or buffered pending"
                );
                arca_apply_result_free(&mut apply_res);
                assert_eq!(arca_runtime_destroy(&mut rt), ARCA_STATUS_OK);
            }
        }

        // 4. All 9 v4 sync frames decode & re-encode byte-for-byte with expected frame tags
        for frame in frames {
            let id = frame["id"].as_str().unwrap();
            let raw = hex_to_bytes(frame["canonical_cbor_hex"].as_str().unwrap());
            let expected_tag = match id {
                "client-hello-v4" => 1,
                "server-hello-v4" => 2,
                "change-batch-v4" => 5,
                "ack-v4" => 8,
                "registry-mismatch-v4" => 9,
                "presence-v4" => 10,
                "ping-v4" => 11,
                "pong-v4" => 12,
                "close-v4" => 13,
                other => panic!("unexpected golden frame id {other}"),
            };
            let actual_tag = collab_conformance::verify_wire_frame_round_trip(&raw)
                .unwrap_or_else(|err| panic!("frame {id} failed round-trip: {err}"));
            assert_eq!(actual_tag, expected_tag, "frame {id} tag");
        }
    }

    #[test]
    fn m1_concurrent_shared_readers_isolate_thread_errors_and_preserve_handle_last_error() {
        let doc = ArcaId16 { bytes: [0x91; 16] };
        let scope = ArcaId16 { bytes: [0x92; 16] };
        let actor = ArcaId16 { bytes: [0x93; 16] };

        unsafe {
            let mut rt: *mut ArcaRuntime = ptr::null_mut();
            assert_eq!(arca_runtime_new(doc, scope, actor, &mut rt), ARCA_STATUS_OK);

            // Create a root text via host command tag 15 (`[15, []]`).
            let create_root_cmd = [0x82u8, 0x0f, 0x80];
            let mut root_res = ArcaCommitResult::default();
            assert_eq!(
                arca_runtime_transact_host_command(
                    rt,
                    1,
                    create_root_cmd.as_ptr(),
                    create_root_cmd.len() as u64,
                    &mut root_res,
                ),
                ARCA_STATUS_OK
            );
            let created_slice = slice::from_raw_parts(
                root_res.created_cbor.ptr,
                root_res.created_cbor.len as usize,
            );
            let CborValue::Array(created_items) = decode_canonical(created_slice).unwrap() else {
                panic!("created_cbor must be array");
            };
            let CborValue::Array(first_created) = &created_items[0] else {
                panic!("created tuple");
            };
            let CborValue::Bytes(root_text_bytes) = &first_created[1] else {
                panic!("root text id bytes");
            };
            let mut root_text_arr = [0u8; 16];
            root_text_arr.copy_from_slice(root_text_bytes);
            let root_text_id = ArcaId16 {
                bytes: root_text_arr,
            };
            arca_commit_result_free(&mut root_res);

            // Seed a non-OK error on `handle.last_error` via an out-of-range exclusive delete.
            let mut failed_commit = ArcaCommitResult::default();
            assert_eq!(
                arca_runtime_delete_text(rt, root_text_id, 0, 99, &mut failed_commit),
                ARCA_STATUS_INVALID_RANGE
            );
            arca_commit_result_free(&mut failed_commit);

            // A successful shared read (`arca_runtime_visible_text`) must clear thread-local error
            // to OK WITHOUT overwriting `handle.last_error` with `ARCA_STATUS_OK`!
            let mut vis_buf = ArcaByteBuffer::empty();
            assert_eq!(
                arca_runtime_visible_text(rt, root_text_id, &mut vis_buf),
                ARCA_STATUS_OK
            );
            arca_buffer_free(&mut vis_buf);
            let mut thread_after_ok = ArcaErrorDetail::default();
            assert_eq!(arca_last_thread_error(&mut thread_after_ok), ARCA_STATUS_OK);
            assert_eq!(thread_after_ok.status, ARCA_STATUS_OK);

            let mut handle_after_ok = ArcaErrorDetail::default();
            assert_eq!(
                arca_runtime_last_error(rt, &mut handle_after_ok),
                ARCA_STATUS_OK
            );
            assert_eq!(
                handle_after_ok.status, ARCA_STATUS_INVALID_RANGE,
                "successful shared read must NOT overwrite handle.last_error with ARCA_STATUS_OK"
            );

            // Barrier-synchronize 3 concurrent reader threads on `rt`:
            // - Thread 1: malformed `arca_runtime_read` (`[0x81, 0x07]`) -> `ARCA_STATUS_STRUCTURAL_ERROR` (`subcode = 0`)
            // - Thread 2: `arca_runtime_visible_text` -> `ARCA_STATUS_OK` (executes after T1 & T3 errors)
            // - Thread 3: oversized `arca_runtime_read` (`MIB + 1` bytes) -> `ARCA_STATUS_LIMIT_EXCEEDED` (`subcode = 1`)
            let shared_addr = rt as usize;
            let start_barrier = std::sync::Barrier::new(3);
            let errors_done_barrier = std::sync::Barrier::new(3);
            let all_done_barrier = std::sync::Barrier::new(3);
            let oversized_query = vec![0u8; MIB + 1];

            std::thread::scope(|s| {
                let b_start = &start_barrier;
                let b_err = &errors_done_barrier;
                let b_done = &all_done_barrier;
                let oversized_ref = &oversized_query;

                let t1 = s.spawn(move || {
                    let handle_ptr = shared_addr as *const ArcaRuntime;
                    let bad_query = [0x81u8, 0x07];
                    b_start.wait();
                    let mut out = ArcaByteBuffer::empty();
                    let st = arca_runtime_read(
                        handle_ptr,
                        bad_query.as_ptr(),
                        bad_query.len() as u64,
                        &mut out,
                    );
                    arca_buffer_free(&mut out);
                    assert_eq!(st, ARCA_STATUS_STRUCTURAL_ERROR);
                    b_err.wait();
                    b_done.wait();
                    let mut detail = ArcaErrorDetail::default();
                    assert_eq!(arca_last_thread_error(&mut detail), ARCA_STATUS_OK);
                    assert_eq!(detail.status, ARCA_STATUS_STRUCTURAL_ERROR);
                    assert_eq!(detail.subcode, 0);
                });

                let t2 = s.spawn(move || {
                    let handle_ptr = shared_addr as *const ArcaRuntime;
                    b_start.wait();
                    b_err.wait();
                    let mut out = ArcaByteBuffer::empty();
                    let st = arca_runtime_visible_text(handle_ptr, root_text_id, &mut out);
                    arca_buffer_free(&mut out);
                    assert_eq!(st, ARCA_STATUS_OK);
                    b_done.wait();
                    let mut detail = ArcaErrorDetail::default();
                    assert_eq!(arca_last_thread_error(&mut detail), ARCA_STATUS_OK);
                    assert_eq!(detail.status, ARCA_STATUS_OK);
                    assert_eq!(detail.subcode, 0);
                });

                let t3 = s.spawn(move || {
                    let handle_ptr = shared_addr as *const ArcaRuntime;
                    b_start.wait();
                    let mut out = ArcaByteBuffer::empty();
                    let st = arca_runtime_read(
                        handle_ptr,
                        oversized_ref.as_ptr(),
                        oversized_ref.len() as u64,
                        &mut out,
                    );
                    arca_buffer_free(&mut out);
                    assert_eq!(st, ARCA_STATUS_LIMIT_EXCEEDED);
                    b_err.wait();
                    b_done.wait();
                    let mut detail = ArcaErrorDetail::default();
                    assert_eq!(arca_last_thread_error(&mut detail), ARCA_STATUS_OK);
                    assert_eq!(detail.status, ARCA_STATUS_LIMIT_EXCEEDED);
                    assert_eq!(detail.subcode, ARCA_SUBCODE_LIMIT_CBOR_INPUT_BYTES);
                    assert_eq!(detail.primary_value, (MIB + 1) as u64);
                    assert_eq!(detail.secondary_value, MIB as u64);
                });

                t1.join().unwrap();
                t2.join().unwrap();
                t3.join().unwrap();
            });

            let mut final_handle_err = ArcaErrorDetail::default();
            assert_eq!(
                arca_runtime_last_error(rt, &mut final_handle_err),
                ARCA_STATUS_OK
            );
            assert_ne!(
                final_handle_err.status, ARCA_STATUS_OK,
                "concurrent Ok reader must not clear handle.last_error to ARCA_STATUS_OK"
            );

            assert_eq!(arca_runtime_destroy(&mut rt), ARCA_STATUS_OK);
        }
    }

    #[test]
    fn catalog_parity_v1_goldens_c_abi_converges_all_49_families() {
        unsafe fn buffer_as_slice(buf: &ArcaByteBuffer) -> &[u8] {
            if buf.len == 0 {
                &[]
            } else {
                unsafe { slice::from_raw_parts(buf.ptr, buf.len as usize) }
            }
        }

        let file = collab_conformance::catalog_parity_v1_goldens();
        assert_eq!(file.format_version, 1, "format_version must be 1");
        assert_eq!(file.families.len(), 51, "expected exactly 51 families");
        assert!(
            file.families.windows(2).all(|w| w[0].id < w[1].id),
            "families must be strictly sorted by id"
        );

        let observer = ArcaId16 { bytes: [0xee; 16] };
        let mut total_permutations = 0usize;

        let verify_runtime = |rt: *const ArcaRuntime,
                              family: &collab_conformance::CatalogParityFamily,
                              expected_state_hash: &[u8],
                              expected_blob_hash: &[u8],
                              ctx: &str| {
            unsafe {
                let mut state_hash = ArcaHash32::default();
                assert_eq!(
                    arca_runtime_state_hash(rt, &mut state_hash),
                    ARCA_STATUS_OK,
                    "{} ({ctx}): arca_runtime_state_hash",
                    family.id
                );
                assert_eq!(
                    state_hash.bytes.as_slice(),
                    expected_state_hash,
                    "{} ({ctx}): kernel_state_hash mismatch",
                    family.id
                );

                let mut snap = ArcaSnapshotArtifact::default();
                assert_eq!(
                    arca_runtime_snapshot(rt, &mut snap),
                    ARCA_STATUS_OK,
                    "{} ({ctx}): arca_runtime_snapshot",
                    family.id
                );
                assert_eq!(
                    buffer_as_slice(&snap.canonical_state_bytes),
                    family.canonical_state_bytes.as_slice(),
                    "{} ({ctx}): canonical_state_bytes mismatch",
                    family.id
                );
                assert_eq!(
                    buffer_as_slice(&snap.snapshot_blob_bytes),
                    family.snapshot_blob_bytes.as_slice(),
                    "{} ({ctx}): snapshot_blob_bytes mismatch",
                    family.id
                );
                assert_eq!(
                    snap.snapshot_blob_hash.bytes.as_slice(),
                    expected_blob_hash,
                    "{} ({ctx}): snapshot_blob_hash mismatch",
                    family.id
                );
                assert_eq!(
                    snap.kernel_state_hash.bytes.as_slice(),
                    expected_state_hash,
                    "{} ({ctx}): snapshot kernel_state_hash mismatch",
                    family.id
                );
                arca_snapshot_artifact_free(&mut snap);

                for rd in &family.reads {
                    let mut out_buf = ArcaByteBuffer::empty();
                    assert_eq!(
                        arca_runtime_read(
                            rt,
                            rd.query_cbor_bytes.as_ptr(),
                            rd.query_cbor_bytes.len() as u64,
                            &mut out_buf,
                        ),
                        ARCA_STATUS_OK,
                        "{} ({ctx}) read {}",
                        family.id,
                        rd.id
                    );
                    assert_eq!(
                        buffer_as_slice(&out_buf),
                        rd.view_cbor_bytes.as_slice(),
                        "{} ({ctx}) read {} bytes mismatch",
                        family.id,
                        rd.id
                    );
                    arca_buffer_free(&mut out_buf);
                }

                for tp in &family.table_projections {
                    let comp_id = id_from_slice(tp.component_id.as_bytes());
                    let mut out_buf = ArcaByteBuffer::empty();
                    assert_eq!(
                        arca_runtime_table_projection(rt, comp_id, &mut out_buf),
                        ARCA_STATUS_OK,
                        "{} ({ctx}) table_projection",
                        family.id
                    );
                    assert_eq!(
                        buffer_as_slice(&out_buf),
                        tp.projection_cbor_bytes.as_slice(),
                        "{} ({ctx}) table_projection bytes mismatch",
                        family.id
                    );
                    arca_buffer_free(&mut out_buf);
                }

                for cp in &family.chart_projections {
                    let comp_id = id_from_slice(cp.component_id.as_bytes());
                    let mut out_buf = ArcaByteBuffer::empty();
                    assert_eq!(
                        arca_runtime_chart_projection(rt, comp_id, &mut out_buf),
                        ARCA_STATUS_OK,
                        "{} ({ctx}) chart_projection",
                        family.id
                    );
                    assert_eq!(
                        buffer_as_slice(&out_buf),
                        cp.projection_cbor_bytes.as_slice(),
                        "{} ({ctx}) chart_projection bytes mismatch",
                        family.id
                    );
                    arca_buffer_free(&mut out_buf);
                }

                for cpe in &family.chart_projection_errors {
                    let comp_id = id_from_slice(cpe.component_id.as_bytes());
                    let mut out_buf = ArcaByteBuffer::empty();
                    let status = arca_runtime_chart_projection(rt, comp_id, &mut out_buf);
                    assert_eq!(
                        cpe.expected_error, "InvalidRange",
                        "{} ({ctx}) unexpected chart_projection_error code {}",
                        family.id, cpe.expected_error
                    );
                    assert_eq!(
                        status, ARCA_STATUS_INVALID_RANGE,
                        "{} ({ctx}) chart_projection_error status mismatch",
                        family.id
                    );
                    assert!(
                        out_buf.ptr.is_null() && out_buf.len == 0 && out_buf.owner.is_null(),
                        "{} ({ctx}) chart_projection_error must zero out_buf",
                        family.id
                    );
                    let mut detail = ArcaErrorDetail::default();
                    assert_eq!(arca_last_thread_error(&mut detail), ARCA_STATUS_OK);
                    assert_eq!(detail.status, ARCA_STATUS_INVALID_RANGE);
                    assert_eq!(detail.subcode, ARCA_SUBCODE_NONE);
                    arca_buffer_free(&mut out_buf);
                }
            }
        };

        for family in &file.families {
            assert!(
                matches!(family.changes.len(), 3 | 4),
                "{}: expected 3 or 4 changes, got {}",
                family.id,
                family.changes.len()
            );
            assert!(
                !family.reads.is_empty(),
                "{}: reads must not be empty",
                family.id
            );
            for ch in &family.changes {
                assert_eq!(
                    collab_conformance::compute_change_id_hex(&ch.canonical_cbor_bytes),
                    ch.change_id,
                    "{}/{}: change_id mismatch",
                    family.id,
                    ch.id
                );
            }

            let doc_id = id_from_slice(family.document_id.as_bytes());
            let scope_id = id_from_slice(family.scope_id.as_bytes());
            let expected_state_hash = hex_to_bytes(&family.kernel_state_hash);
            let expected_blob_hash = hex_to_bytes(&family.snapshot_blob_hash);

            let perms = collab_conformance::permutations_of_indices(family.changes.len());
            let mut saw_pending = false;

            for (perm_idx, order) in perms.iter().enumerate() {
                unsafe {
                    let mut rt: *mut ArcaRuntime = ptr::null_mut();
                    assert_eq!(
                        arca_runtime_new(doc_id, scope_id, observer, &mut rt),
                        ARCA_STATUS_OK,
                        "{} perm {perm_idx}: arca_runtime_new",
                        family.id
                    );
                    let mut last_pending = u64::MAX;
                    for &idx in order {
                        let ch = &family.changes[idx];
                        let mut apply_res = ArcaApplyResult::default();
                        assert_eq!(
                            arca_runtime_apply_change(
                                rt,
                                ch.canonical_cbor_bytes.as_ptr(),
                                ch.canonical_cbor_bytes.len() as u64,
                                &mut apply_res,
                            ),
                            ARCA_STATUS_OK,
                            "{} perm {perm_idx} change {}",
                            family.id,
                            ch.id
                        );
                        if apply_res.pending_changes > 0 {
                            saw_pending = true;
                        }
                        last_pending = apply_res.pending_changes;
                        arca_apply_result_free(&mut apply_res);
                    }
                    assert_eq!(
                        last_pending, 0,
                        "{} perm {perm_idx}: pending_changes != 0",
                        family.id
                    );
                    verify_runtime(
                        rt,
                        family,
                        &expected_state_hash,
                        &expected_blob_hash,
                        &format!("perm-{perm_idx}"),
                    );
                    assert_eq!(
                        arca_runtime_destroy(&mut rt),
                        ARCA_STATUS_OK,
                        "{} perm {perm_idx}: arca_runtime_destroy",
                        family.id
                    );
                }
                total_permutations += 1;
            }
            assert!(
                saw_pending,
                "{}: expected at least one permutation to buffer pending changes",
                family.id
            );

            // Batched apply_changes (forward and reversed) via ArcaByteSlice
            for (label, reversed) in [("batch-fwd", false), ("batch-rev", true)] {
                let slices: Vec<ArcaByteSlice> = if reversed {
                    family
                        .changes
                        .iter()
                        .rev()
                        .map(|c| ArcaByteSlice::from_slice(&c.canonical_cbor_bytes))
                        .collect()
                } else {
                    family
                        .changes
                        .iter()
                        .map(|c| ArcaByteSlice::from_slice(&c.canonical_cbor_bytes))
                        .collect()
                };
                unsafe {
                    let mut rt: *mut ArcaRuntime = ptr::null_mut();
                    assert_eq!(
                        arca_runtime_new(doc_id, scope_id, observer, &mut rt),
                        ARCA_STATUS_OK,
                        "{} ({label}): arca_runtime_new",
                        family.id
                    );
                    let mut apply_res = ArcaApplyResult::default();
                    assert_eq!(
                        arca_runtime_apply_changes(
                            rt,
                            slices.as_ptr(),
                            slices.len() as u64,
                            &mut apply_res,
                        ),
                        ARCA_STATUS_OK,
                        "{} ({label}): arca_runtime_apply_changes",
                        family.id
                    );
                    assert_eq!(
                        apply_res.pending_changes, 0,
                        "{} ({label}): pending_changes != 0",
                        family.id
                    );
                    assert_eq!(
                        apply_res.state_hash.bytes.as_slice(),
                        expected_state_hash.as_slice(),
                        "{} ({label}): apply_changes state_hash mismatch",
                        family.id
                    );
                    arca_apply_result_free(&mut apply_res);
                    verify_runtime(rt, family, &expected_state_hash, &expected_blob_hash, label);
                    assert_eq!(
                        arca_runtime_destroy(&mut rt),
                        ARCA_STATUS_OK,
                        "{} ({label}): arca_runtime_destroy",
                        family.id
                    );
                }
            }

            // Snapshot restore check
            unsafe {
                let mut restored: *mut ArcaRuntime = ptr::null_mut();
                assert_eq!(
                    arca_runtime_from_snapshot(
                        family.snapshot_blob_bytes.as_ptr(),
                        family.snapshot_blob_bytes.len() as u64,
                        observer,
                        &mut restored,
                    ),
                    ARCA_STATUS_OK,
                    "{}: arca_runtime_from_snapshot",
                    family.id
                );
                verify_runtime(
                    restored,
                    family,
                    &expected_state_hash,
                    &expected_blob_hash,
                    "from_snapshot",
                );
                assert_eq!(
                    arca_runtime_destroy(&mut restored),
                    ARCA_STATUS_OK,
                    "{}: destroy restored",
                    family.id
                );
            }
        }

        assert_eq!(
            total_permutations, 648,
            "expected exactly 648 permutations across all 51 families"
        );
    }

    /// ADR-0019 Amendment 1 (`native-abi` 1.3): exercises all 21 additive v1.3 exports, 4 new
    /// move-only structs, subcodes `(12, 3)`/`(12, 4)`, `primary_value` enrichment on placement
    /// refusals, per-call `last_error_detail` clearing, chunked commits (>4,096 ops), budget
    /// report CBOR, `SuccessorIdMap` seeding, and idempotent `*_free` destructors.
    #[test]
    fn native_abi_v1_3_full_surface_and_error_contracts() {
        use collab_history::{
            decode_budget_report_view, decode_created_identities, decode_successor_id_map,
            encode_host_command, encode_host_step, HostCommand,
        };
        use collab_types::{
            BlockRef, CreatedIdentity, DefinitionKey, PinnedDefinitionKey, PlacementTarget,
            ProtectedAction, ProtectedDefinitionRule, ScopePolicyV1, ScopeRootPolicy,
        };
        use std::collections::BTreeSet;

        let doc = ArcaId16 { bytes: [0x31; 16] };
        let scope = ArcaId16 { bytes: [0x32; 16] };
        let actor_a = ArcaId16 { bytes: [0x33; 16] };
        let actor_b = ArcaId16 { bytes: [0x34; 16] };

        let mut rt_a: *mut ArcaRuntime = ptr::null_mut();
        let mut rt_b: *mut ArcaRuntime = ptr::null_mut();
        unsafe {
            assert_eq!(
                arca_runtime_new(doc, scope, actor_a, &mut rt_a),
                ARCA_STATUS_OK
            );
            assert_eq!(
                arca_runtime_new(doc, scope, actor_b, &mut rt_b),
                ARCA_STATUS_OK
            );
        }

        let buf_bytes = |buf: &ArcaByteBuffer| -> Vec<u8> {
            if buf.len == 0 {
                Vec::new()
            } else {
                unsafe { slice::from_raw_parts(buf.ptr, buf.len as usize) }.to_vec()
            }
        };

        // Resolve official definition hashes for core.paragraph@1, core.blockquote@1, core.heading@1,
        // and core.table-row@1 (used to trigger SlotConstraintViolation primary_value = 3).
        let official_registry = ComponentRegistry::official();
        let hash_of = |type_id: &str| -> PinnedDefinitionKey {
            let def = official_registry
                .entries()
                .find(|entry| entry.definition().key().type_id == type_id)
                .unwrap_or_else(|| panic!("official definition {type_id}"))
                .definition();
            PinnedDefinitionKey {
                type_id: def.key().type_id.clone(),
                schema_version: def.key().schema_version,
                definition_hash: def.hash(),
            }
        };
        let para_key = hash_of("core.paragraph");
        let quote_key = hash_of("core.blockquote");
        let table_row_key = hash_of("core.table-row");

        // 1. Authoring privileges + ScopePolicy gating + last_error_message / clearing
        unsafe {
            let mut has_struct = 9u8;
            assert_eq!(
                arca_runtime_has_structural_privilege(rt_a, &mut has_struct),
                ARCA_STATUS_OK
            );
            assert_eq!(has_struct, 0);
            assert_eq!(
                arca_runtime_set_authoring_privileges(rt_a, 2),
                ARCA_STATUS_INVALID_ARGUMENT
            );
            assert_eq!(
                arca_runtime_has_structural_privilege(rt_a, ptr::null_mut()),
                ARCA_STATUS_NULL_POINTER
            );

            // Attempt SetScopePolicy (tag 19) without structural privilege -> PermissionDenied.
            let policy = ScopePolicyV1 {
                scope_root: Some(ScopeRootPolicy {
                    allowed_definitions: vec![
                        DefinitionKey::new("core.paragraph", 1),
                        DefinitionKey::new("core.blockquote", 1),
                    ],
                    allowed_capabilities: Vec::new(),
                    max: None,
                    leading: None,
                }),
                protected_definitions: vec![ProtectedDefinitionRule {
                    definition: DefinitionKey::new("core.blockquote", 1),
                    protected_actions: BTreeSet::from([ProtectedAction::Tombstone]),
                    protected_fields: BTreeSet::new(),
                }],
                text_policy_overrides: Vec::new(),
            };
            let set_policy_cmd =
                encode_host_command(&HostCommand::Step(Command::SetScopePolicy(policy.clone())))
                    .unwrap();
            let mut def_res = ArcaDeferredCommitResult::default();
            assert_eq!(
                arca_runtime_transact_host_command_deferred_hash(
                    rt_a,
                    1,
                    set_policy_cmd.as_ptr(),
                    set_policy_cmd.len() as u64,
                    &mut def_res,
                ),
                ARCA_STATUS_RUNTIME_ERROR
            );
            assert!(
                def_res.outbound_change.ptr.is_null() && def_res.outbound_change.owner.is_null()
            );
            let mut err_msg = ArcaByteBuffer::empty();
            assert_eq!(
                arca_runtime_last_error_message(rt_a, &mut err_msg),
                ARCA_STATUS_OK
            );
            let msg_str = String::from_utf8(buf_bytes(&err_msg)).unwrap();
            assert!(
                !msg_str.is_empty(),
                "PermissionDenied must populate sanitized last_error_message"
            );
            arca_buffer_free(&mut err_msg);

            // Grant structural privilege and commit SetScopePolicy via deferred-hash path.
            assert_eq!(
                arca_runtime_set_authoring_privileges(rt_a, 1),
                ARCA_STATUS_OK
            );
            assert_eq!(
                arca_runtime_has_structural_privilege(rt_a, &mut has_struct),
                ARCA_STATUS_OK
            );
            assert_eq!(has_struct, 1);

            // Successful exclusive call cleared last_error_message.
            assert_eq!(
                arca_runtime_last_error_message(rt_a, &mut err_msg),
                ARCA_STATUS_OK
            );
            assert_eq!(err_msg.len, 0);
            assert!(err_msg.owner.is_null());

            assert_eq!(
                arca_runtime_transact_host_command_deferred_hash(
                    rt_a,
                    0,
                    set_policy_cmd.as_ptr(),
                    set_policy_cmd.len() as u64,
                    &mut def_res,
                ),
                ARCA_STATUS_OK
            );
            assert_eq!(def_res.patch_format_version, ARCA_PATCH_FORMAT_VERSION_V1);
            assert!(def_res.outbound_change.len > 0);
            let policy_change_bytes = buf_bytes(&def_res.outbound_change);
            arca_deferred_commit_result_free(&mut def_res);
            // Idempotent double-free & null-free.
            arca_deferred_commit_result_free(&mut def_res);
            arca_deferred_commit_result_free(ptr::null_mut());

            // Apply to rt_b via arca_runtime_apply_changes_deferred_hash.
            let slice_entry = ArcaByteSlice::from_slice(&policy_change_bytes);
            let mut apply_def = ArcaDeferredApplyResult::default();
            assert_eq!(
                arca_runtime_apply_changes_deferred_hash(rt_b, &slice_entry, 1, &mut apply_def),
                ARCA_STATUS_OK
            );
            assert_eq!(apply_def.accepted_changes, 1);
            assert_eq!(apply_def.pending_changes, 0);
            assert_eq!(apply_def.patch_format_version, ARCA_PATCH_FORMAT_VERSION_V1);
            arca_deferred_apply_result_free(&mut apply_def);
            arca_deferred_apply_result_free(&mut apply_def);
            arca_deferred_apply_result_free(ptr::null_mut());

            // 2. Placement refusal -> primary_value in 1..=6 + sanitized last_error_message,
            // then cleared on next fallible call (decode error).
            let mut tx_bad = 0u64;
            assert_eq!(
                arca_runtime_begin_transaction(rt_a, 1, &mut tx_bad),
                ARCA_STATUS_OK
            );
            let create_row = encode_host_step(&Command::CreateComponent {
                definition: table_row_key.clone(),
                initial_fields: Default::default(),
                references: Default::default(),
            })
            .unwrap();
            let mut p_buf = ArcaByteBuffer::empty();
            let mut c_buf = ArcaByteBuffer::empty();
            assert_eq!(
                arca_runtime_execute_host_command(
                    rt_a,
                    tx_bad,
                    create_row.as_ptr(),
                    create_row.len() as u64,
                    &mut p_buf,
                    &mut c_buf,
                ),
                ARCA_STATUS_OK
            );
            let created_row = decode_created_identities(&buf_bytes(&c_buf)).unwrap();
            let row_id = match &created_row[0] {
                CreatedIdentity::Component(id) => *id,
                other => panic!("expected Component, got {other:?}"),
            };
            arca_buffer_free(&mut p_buf);
            arca_buffer_free(&mut c_buf);

            // Attaching core.table-row at ScopeRoot violates slot/root constraints -> InvalidPlacement.
            let attach_row = encode_host_step(&Command::AttachComponent {
                component_id: row_id,
                target: PlacementTarget::ScopeRoot,
                before: BlockRef::Start,
                after: BlockRef::End,
            })
            .unwrap();
            let place_status = arca_runtime_execute_host_command(
                rt_a,
                tx_bad,
                attach_row.as_ptr(),
                attach_row.len() as u64,
                &mut p_buf,
                &mut c_buf,
            );
            assert_eq!(place_status, ARCA_STATUS_INVALID_COMPONENT_PLACEMENT);
            let mut place_detail = ArcaErrorDetail::default();
            assert_eq!(
                arca_runtime_last_error(rt_a, &mut place_detail),
                ARCA_STATUS_OK
            );
            assert_eq!(place_detail.status, ARCA_STATUS_INVALID_COMPONENT_PLACEMENT);
            assert_eq!(place_detail.subcode, ARCA_SUBCODE_KERNEL_INVALID_PLACEMENT);
            assert!(
                (1..=6).contains(&place_detail.primary_value),
                "expected PlacementConflictReason primary_value in 1..=6, got {}",
                place_detail.primary_value
            );
            assert_eq!(
                arca_runtime_last_error_message(rt_a, &mut err_msg),
                ARCA_STATUS_OK
            );
            let place_msg = String::from_utf8(buf_bytes(&err_msg)).unwrap();
            assert!(place_msg.contains("reason="), "got {place_msg:?}");
            arca_buffer_free(&mut err_msg);

            // Next fallible call failing BEFORE DocumentRuntime (malformed CBOR) MUST clear
            // the prior last_error_message so nothing leaks across calls.
            let garbage = [0xFFu8];
            assert_eq!(
                arca_runtime_execute_host_command(
                    rt_a,
                    tx_bad,
                    garbage.as_ptr(),
                    garbage.len() as u64,
                    &mut p_buf,
                    &mut c_buf,
                ),
                ARCA_STATUS_CODEC_ERROR
            );
            assert_eq!(
                arca_runtime_last_error_message(rt_a, &mut err_msg),
                ARCA_STATUS_OK
            );
            assert_eq!(
                err_msg.len, 0,
                "stale last_error_message must be cleared per fallible call"
            );
            assert_eq!(arca_runtime_abort_transaction(rt_a, tx_bad), ARCA_STATUS_OK);

            // 3. Build a blockquote -> child paragraph + text + comment via
            //    arca_runtime_commit_transaction_deferred_hash.
            let mut tx_tree = 0u64;
            assert_eq!(
                arca_runtime_begin_transaction(rt_a, 1, &mut tx_tree),
                ARCA_STATUS_OK
            );
            let create_quote = encode_host_step(&Command::CreateComponent {
                definition: quote_key.clone(),
                initial_fields: Default::default(),
                references: Default::default(),
            })
            .unwrap();
            assert_eq!(
                arca_runtime_execute_host_command(
                    rt_a,
                    tx_tree,
                    create_quote.as_ptr(),
                    create_quote.len() as u64,
                    &mut p_buf,
                    &mut c_buf,
                ),
                ARCA_STATUS_OK
            );
            let quote_id = match &decode_created_identities(&buf_bytes(&c_buf)).unwrap()[0] {
                CreatedIdentity::Component(id) => *id,
                other => panic!("expected quote Component, got {other:?}"),
            };
            arca_buffer_free(&mut p_buf);
            arca_buffer_free(&mut c_buf);

            let attach_quote = encode_host_step(&Command::AttachComponent {
                component_id: quote_id,
                target: PlacementTarget::ScopeRoot,
                before: BlockRef::Start,
                after: BlockRef::End,
            })
            .unwrap();
            assert_eq!(
                arca_runtime_execute_host_command(
                    rt_a,
                    tx_tree,
                    attach_quote.as_ptr(),
                    attach_quote.len() as u64,
                    &mut p_buf,
                    &mut c_buf,
                ),
                ARCA_STATUS_OK
            );
            arca_buffer_free(&mut p_buf);
            arca_buffer_free(&mut c_buf);

            let create_para = encode_host_step(&Command::CreateComponent {
                definition: para_key.clone(),
                initial_fields: Default::default(),
                references: Default::default(),
            })
            .unwrap();
            assert_eq!(
                arca_runtime_execute_host_command(
                    rt_a,
                    tx_tree,
                    create_para.as_ptr(),
                    create_para.len() as u64,
                    &mut p_buf,
                    &mut c_buf,
                ),
                ARCA_STATUS_OK
            );
            let para_created = decode_created_identities(&buf_bytes(&c_buf)).unwrap();
            let para_id = match &para_created[0] {
                CreatedIdentity::Component(id) => *id,
                other => panic!("expected para Component, got {other:?}"),
            };
            let para_text_id = match &para_created[1] {
                CreatedIdentity::Text(id) => *id,
                other => panic!("expected para Text, got {other:?}"),
            };
            arca_buffer_free(&mut p_buf);
            arca_buffer_free(&mut c_buf);

            let attach_para = encode_host_step(&Command::AttachComponent {
                component_id: para_id,
                target: PlacementTarget::ComponentSlot {
                    parent: quote_id,
                    slot: "content".into(),
                },
                before: BlockRef::Start,
                after: BlockRef::End,
            })
            .unwrap();
            assert_eq!(
                arca_runtime_execute_host_command(
                    rt_a,
                    tx_tree,
                    attach_para.as_ptr(),
                    attach_para.len() as u64,
                    &mut p_buf,
                    &mut c_buf,
                ),
                ARCA_STATUS_OK
            );
            arca_buffer_free(&mut p_buf);
            arca_buffer_free(&mut c_buf);

            let insert_para = encode_host_step(&Command::InsertText {
                text_id: para_text_id,
                scalar_index: 0,
                text: "hello v1.3".into(),
            })
            .unwrap();
            assert_eq!(
                arca_runtime_execute_host_command(
                    rt_a,
                    tx_tree,
                    insert_para.as_ptr(),
                    insert_para.len() as u64,
                    &mut p_buf,
                    &mut c_buf,
                ),
                ARCA_STATUS_OK
            );
            arca_buffer_free(&mut p_buf);
            arca_buffer_free(&mut c_buf);

            let create_comment = encode_host_step(&Command::CreateTextComment {
                text_id: para_text_id,
                start_scalar: 0,
                end_scalar: 5,
                body: "comment body".into(),
                created_by: MetadataValue::Text("author-1".into()),
                quoted_context: Some("hello".into()),
            })
            .unwrap();
            assert_eq!(
                arca_runtime_execute_host_command(
                    rt_a,
                    tx_tree,
                    create_comment.as_ptr(),
                    create_comment.len() as u64,
                    &mut p_buf,
                    &mut c_buf,
                ),
                ARCA_STATUS_OK
            );
            let comment_id = match &decode_created_identities(&buf_bytes(&c_buf)).unwrap()[0] {
                CreatedIdentity::Comment(id) => *id,
                other => panic!("expected Comment, got {other:?}"),
            };
            arca_buffer_free(&mut p_buf);
            arca_buffer_free(&mut c_buf);

            let mut tree_commit = ArcaDeferredCommitResult::default();
            assert_eq!(
                arca_runtime_commit_transaction_deferred_hash(rt_a, tx_tree, &mut tree_commit),
                ARCA_STATUS_OK
            );
            assert_eq!(
                tree_commit.patch_format_version,
                ARCA_PATCH_FORMAT_VERSION_V1
            );
            let tree_change = buf_bytes(&tree_commit.outbound_change);
            arca_deferred_commit_result_free(&mut tree_commit);

            // Sync rt_b via apply_changes_deferred_hash and confirm identical on-demand state_hash.
            let tree_slice = ArcaByteSlice::from_slice(&tree_change);
            let mut apply_def = ArcaDeferredApplyResult::default();
            assert_eq!(
                arca_runtime_apply_changes_deferred_hash(rt_b, &tree_slice, 1, &mut apply_def),
                ARCA_STATUS_OK
            );
            assert_eq!(apply_def.accepted_changes, 1);
            arca_deferred_apply_result_free(&mut apply_def);

            let mut hash_a = ArcaHash32::default();
            let mut hash_b = ArcaHash32::default();
            assert_eq!(arca_runtime_state_hash(rt_a, &mut hash_a), ARCA_STATUS_OK);
            assert_eq!(arca_runtime_state_hash(rt_b, &mut hash_b), ARCA_STATUS_OK);
            assert_eq!(hash_a, hash_b);

            // 4. Budget report CBOR (decode_budget_report_view verifies canonical budget-report-view).
            let mut report_buf = ArcaByteBuffer::empty();
            assert_eq!(
                arca_runtime_budget_report(rt_a, &mut report_buf),
                ARCA_STATUS_OK
            );
            let report = decode_budget_report_view(&buf_bytes(&report_buf)).unwrap();
            assert_eq!(report.version, 1);
            assert_eq!(report.dimensions.len(), 5);
            assert!(report.dimensions[0].used >= 2);
            assert!(report.dimensions[4].hard_limit > 0);
            arca_buffer_free(&mut report_buf);

            // 5. Seed successor with SuccessorIdMap (Addition A): decode seed_changes + id_map.
            let succ_doc = ArcaId16 { bytes: [0x41; 16] };
            let succ_scope = ArcaId16 { bytes: [0x42; 16] };
            let seed_actor = ArcaId16 { bytes: [0x43; 16] };
            let mut seed_changes_buf = ArcaByteBuffer::empty();
            let mut id_map_buf = ArcaByteBuffer::empty();
            assert_eq!(
                arca_runtime_seed_successor_with_id_map(
                    rt_a,
                    succ_doc,
                    succ_scope,
                    seed_actor,
                    &mut seed_changes_buf,
                    &mut id_map_buf,
                ),
                ARCA_STATUS_OK
            );
            let seed_changes_cbor = decode_canonical(&buf_bytes(&seed_changes_buf)).unwrap();
            let CborValue::Array(seed_items) = seed_changes_cbor else {
                panic!("seed_changes_cbor must be CBOR array");
            };
            assert!(!seed_items.is_empty());
            let decoded_id_map = decode_successor_id_map(&buf_bytes(&id_map_buf)).unwrap();
            assert!(decoded_id_map.components.contains_key(&quote_id));
            assert!(decoded_id_map.components.contains_key(&para_id));
            assert!(decoded_id_map.texts.contains_key(&para_text_id));
            assert!(decoded_id_map.comments.contains_key(&comment_id));
            let new_para_text_id = decoded_id_map.texts[&para_text_id];
            assert!(decoded_id_map
                .seed_text_runs
                .contains_key(&new_para_text_id));
            // Replay seed_changes into a fresh successor runtime via apply_changes_deferred_hash.
            let seed_raw: Vec<Vec<u8>> = seed_items
                .into_iter()
                .map(|v| match v {
                    CborValue::Bytes(b) => b,
                    other => panic!("expected bstr in seed_changes, got {other:?}"),
                })
                .collect();
            let seed_slices: Vec<ArcaByteSlice> = seed_raw
                .iter()
                .map(|b| ArcaByteSlice::from_slice(b))
                .collect();
            let mut succ_rt: *mut ArcaRuntime = ptr::null_mut();
            assert_eq!(
                arca_runtime_new(succ_doc, succ_scope, seed_actor, &mut succ_rt),
                ARCA_STATUS_OK
            );
            let mut succ_apply = ArcaDeferredApplyResult::default();
            assert_eq!(
                arca_runtime_apply_changes_deferred_hash(
                    succ_rt,
                    seed_slices.as_ptr(),
                    seed_slices.len() as u64,
                    &mut succ_apply,
                ),
                ARCA_STATUS_OK
            );
            assert_eq!(succ_apply.accepted_changes, seed_raw.len() as u64);
            arca_deferred_apply_result_free(&mut succ_apply);
            let new_para_text = id_from_slice(decoded_id_map.texts[&para_text_id].as_bytes());
            let mut vis_buf = ArcaByteBuffer::empty();
            assert_eq!(
                arca_runtime_visible_text(succ_rt, new_para_text, &mut vis_buf),
                ARCA_STATUS_OK
            );
            assert_eq!(buf_bytes(&vis_buf), b"hello v1.3");
            arca_buffer_free(&mut vis_buf);
            assert_eq!(arca_runtime_destroy(&mut succ_rt), ARCA_STATUS_OK);
            arca_buffer_free(&mut seed_changes_buf);
            arca_buffer_free(&mut id_map_buf);

            // 6. Tombstone subtree deferred hash (protected blockquote refused when structural=0,
            //    allowed when structural=1, and reverts cleanly via undo_deferred_hash / redo_deferred_hash).
            assert_eq!(
                arca_runtime_set_authoring_privileges(rt_a, 0),
                ARCA_STATUS_OK
            );
            let mut tomb_res = ArcaDeferredCommitResult::default();
            assert_eq!(
                arca_runtime_tombstone_subtree_deferred_hash(
                    rt_a,
                    id_from_slice(quote_id.as_bytes()),
                    1,
                    &mut tomb_res,
                ),
                ARCA_STATUS_RUNTIME_ERROR
            );
            assert_eq!(
                arca_runtime_set_authoring_privileges(rt_a, 1),
                ARCA_STATUS_OK
            );
            assert_eq!(arca_runtime_close_undo_group(rt_a), ARCA_STATUS_OK);
            let mut mark_before_tomb = 0u64;
            assert_eq!(
                arca_runtime_undo_mark(rt_a, &mut mark_before_tomb),
                ARCA_STATUS_OK
            );
            assert!(mark_before_tomb >= 1);
            assert_eq!(
                arca_runtime_tombstone_subtree_deferred_hash(
                    rt_a,
                    id_from_slice(quote_id.as_bytes()),
                    1,
                    &mut tomb_res,
                ),
                ARCA_STATUS_OK
            );
            assert!(tomb_res.outbound_change.len > 0);
            arca_deferred_commit_result_free(&mut tomb_res);

            // Check undo_depth / redo_depth + undo_deferred_hash / redo_deferred_hash.
            let mut u_depth = 0u64;
            let mut r_depth = 0u64;
            assert_eq!(arca_runtime_undo_depth(rt_a, &mut u_depth), ARCA_STATUS_OK);
            assert_eq!(arca_runtime_redo_depth(rt_a, &mut r_depth), ARCA_STATUS_OK);
            assert_eq!(u_depth, 2);
            assert_eq!(r_depth, 0);

            let mut performed = 9u8;
            let mut undo_res = ArcaDeferredCommitResult::default();
            assert_eq!(
                arca_runtime_undo_deferred_hash(rt_a, &mut performed, &mut undo_res),
                ARCA_STATUS_OK
            );
            assert_eq!(performed, 1);
            assert!(undo_res.outbound_change.len > 0);
            arca_deferred_commit_result_free(&mut undo_res);

            assert_eq!(arca_runtime_undo_depth(rt_a, &mut u_depth), ARCA_STATUS_OK);
            assert_eq!(arca_runtime_redo_depth(rt_a, &mut r_depth), ARCA_STATUS_OK);
            assert_eq!(u_depth, 1);
            assert_eq!(r_depth, 1);

            let mut redo_res = ArcaDeferredCommitResult::default();
            assert_eq!(
                arca_runtime_redo_deferred_hash(rt_a, &mut performed, &mut redo_res),
                ARCA_STATUS_OK
            );
            assert_eq!(performed, 1);
            assert!(redo_res.outbound_change.len > 0);
            arca_deferred_commit_result_free(&mut redo_res);

            // Empty redo stack -> performed = 0 and zeroed result.
            assert_eq!(
                arca_runtime_redo_deferred_hash(rt_a, &mut performed, &mut redo_res),
                ARCA_STATUS_OK
            );
            assert_eq!(performed, 0);
            assert!(redo_res.outbound_change.owner.is_null() && redo_res.patch_format_version == 0);

            // 7. undo_to_mark_deferred_hash back to mark_before_tomb + UndoMarkStale (12, 4).
            let mut mark_res = ArcaUndoToMarkResult::default();
            assert_eq!(
                arca_runtime_undo_to_mark_deferred_hash(rt_a, mark_before_tomb, &mut mark_res),
                ARCA_STATUS_OK
            );
            assert_eq!(mark_res.mark_id, mark_before_tomb);
            assert_eq!(mark_res.undo_depth, 1);
            assert_eq!(mark_res.redo_depth, 1);
            assert_eq!(mark_res.can_undo, 1);
            assert_eq!(mark_res.can_redo, 1);
            assert_eq!(mark_res.has_state_hash, 0);
            assert_eq!(mark_res.patch_format_version, ARCA_PATCH_FORMAT_VERSION_V1);
            assert!(matches!(
                decode_canonical(&buf_bytes(&mark_res.change_ids_cbor)).unwrap(),
                CborValue::Array(ref v) if v.len() == 1
            ));
            assert!(matches!(
                decode_canonical(&buf_bytes(&mark_res.changes_cbor)).unwrap(),
                CborValue::Array(ref v) if v.len() == 1
            ));
            arca_undo_to_mark_result_free(&mut mark_res);
            arca_undo_to_mark_result_free(&mut mark_res);
            arca_undo_to_mark_result_free(ptr::null_mut());

            // Stale mark (999999 never existed) -> (12, 4).
            assert_eq!(
                arca_runtime_undo_to_mark_deferred_hash(rt_a, 999_999, &mut mark_res),
                ARCA_STATUS_STALE_TRANSACTION
            );
            let mut stale_detail = ArcaErrorDetail::default();
            assert_eq!(
                arca_runtime_last_error(rt_a, &mut stale_detail),
                ARCA_STATUS_OK
            );
            assert_eq!(stale_detail.status, ARCA_STATUS_STALE_TRANSACTION);
            assert_eq!(stale_detail.subcode, ARCA_SUBCODE_STALE_UNDO_MARK_STALE);

            // 8. UndoMarkEvicted (12, 3): push >1,000 undo entries on a fresh runtime.
            let mut rt_evict: *mut ArcaRuntime = ptr::null_mut();
            assert_eq!(
                arca_runtime_new(
                    ArcaId16 { bytes: [0x51; 16] },
                    ArcaId16 { bytes: [0x52; 16] },
                    ArcaId16 { bytes: [0x53; 16] },
                    &mut rt_evict,
                ),
                ARCA_STATUS_OK
            );
            let evict_text = create_root_text(rt_evict);
            let mut evicted_mark = 0u64;
            assert_eq!(
                arca_runtime_undo_mark(rt_evict, &mut evicted_mark),
                ARCA_STATUS_OK
            );
            let step_a = encode_host_command(&HostCommand::Step(Command::InsertText {
                text_id: TextId::from_bytes(evict_text.bytes),
                scalar_index: 0,
                text: "x".into(),
            }))
            .unwrap();
            for _ in 0..1_005 {
                assert_eq!(arca_runtime_close_undo_group(rt_evict), ARCA_STATUS_OK);
                let mut r = ArcaDeferredCommitResult::default();
                assert_eq!(
                    arca_runtime_transact_host_command_deferred_hash(
                        rt_evict,
                        1,
                        step_a.as_ptr(),
                        step_a.len() as u64,
                        &mut r,
                    ),
                    ARCA_STATUS_OK
                );
                arca_deferred_commit_result_free(&mut r);
            }
            let mut evict_res = ArcaUndoToMarkResult::default();
            assert_eq!(
                arca_runtime_undo_to_mark_deferred_hash(rt_evict, evicted_mark, &mut evict_res),
                ARCA_STATUS_STALE_TRANSACTION
            );
            let mut evict_detail = ArcaErrorDetail::default();
            assert_eq!(
                arca_runtime_last_error(rt_evict, &mut evict_detail),
                ARCA_STATUS_OK
            );
            assert_eq!(evict_detail.status, ARCA_STATUS_STALE_TRANSACTION);
            assert_eq!(evict_detail.subcode, ARCA_SUBCODE_STALE_UNDO_MARK_EVICTED);
            assert_eq!(arca_runtime_destroy(&mut rt_evict), ARCA_STATUS_OK);

            // 9. Chunked commits (>4,096 ops) via BOTH:
            //    (a) arca_runtime_commit_transaction_chunked_deferred_hash
            //    (b) arca_runtime_transact_host_command_chunked_deferred_hash
            let mut rt_chunk: *mut ArcaRuntime = ptr::null_mut();
            let mut rt_chunk_peer: *mut ArcaRuntime = ptr::null_mut();
            let c_doc = ArcaId16 { bytes: [0x61; 16] };
            let c_scope = ArcaId16 { bytes: [0x62; 16] };
            assert_eq!(
                arca_runtime_new(
                    c_doc,
                    c_scope,
                    ArcaId16 { bytes: [0x63; 16] },
                    &mut rt_chunk
                ),
                ARCA_STATUS_OK
            );
            assert_eq!(
                arca_runtime_new(
                    c_doc,
                    c_scope,
                    ArcaId16 { bytes: [0x64; 16] },
                    &mut rt_chunk_peer,
                ),
                ARCA_STATUS_OK
            );
            let chunk_text = create_root_text(rt_chunk);
            let chunk_text_id = TextId::from_bytes(chunk_text.bytes);
            // Sync root text creation to peer via snapshot so peer starts at identical genesis.
            let mut init_snap = ArcaSnapshotArtifact::default();
            assert_eq!(
                arca_runtime_snapshot(rt_chunk, &mut init_snap),
                ARCA_STATUS_OK
            );
            assert_eq!(arca_runtime_destroy(&mut rt_chunk_peer), ARCA_STATUS_OK);
            assert_eq!(
                arca_runtime_from_snapshot(
                    init_snap.snapshot_blob_bytes.ptr,
                    init_snap.snapshot_blob_bytes.len,
                    ArcaId16 { bytes: [0x64; 16] },
                    &mut rt_chunk_peer,
                ),
                ARCA_STATUS_OK
            );
            arca_snapshot_artifact_free(&mut init_snap);

            // (a) Stage 4,200 InsertText steps in one transaction and commit chunked.
            let mut tx_chunk = 0u64;
            assert_eq!(
                arca_runtime_begin_transaction(rt_chunk, 1, &mut tx_chunk),
                ARCA_STATUS_OK
            );
            let one_char_step = encode_host_step(&Command::InsertText {
                text_id: chunk_text_id,
                scalar_index: 0,
                text: "a".into(),
            })
            .unwrap();
            for _ in 0..4_200 {
                let mut lp = ArcaByteBuffer::empty();
                let mut lc = ArcaByteBuffer::empty();
                assert_eq!(
                    arca_runtime_execute_host_command(
                        rt_chunk,
                        tx_chunk,
                        one_char_step.as_ptr(),
                        one_char_step.len() as u64,
                        &mut lp,
                        &mut lc,
                    ),
                    ARCA_STATUS_OK
                );
                arca_buffer_free(&mut lp);
                arca_buffer_free(&mut lc);
            }
            let mut chunked_res = ArcaChunkedCommitResult::default();
            assert_eq!(
                arca_runtime_commit_transaction_chunked_deferred_hash(
                    rt_chunk,
                    tx_chunk,
                    &mut chunked_res,
                ),
                ARCA_STATUS_OK
            );
            assert_eq!(
                chunked_res.patch_format_version,
                ARCA_PATCH_FORMAT_VERSION_V1
            );
            assert_eq!(chunked_res.has_state_hash, 0);
            assert_eq!(chunked_res.state_hash, ArcaHash32::default());
            let CborValue::Array(chunk_ids) =
                decode_canonical(&buf_bytes(&chunked_res.change_ids_cbor)).unwrap()
            else {
                panic!("change_ids_cbor must be array");
            };
            let CborValue::Array(chunk_changes) =
                decode_canonical(&buf_bytes(&chunked_res.changes_cbor)).unwrap()
            else {
                panic!("changes_cbor must be array");
            };
            assert!(
                chunk_ids.len() >= 3 && chunk_ids.len() == chunk_changes.len(),
                "4,200 ops must split into >= 3 chunks (got {})",
                chunk_ids.len()
            );
            let chunk_raw: Vec<Vec<u8>> = chunk_changes
                .into_iter()
                .map(|v| match v {
                    CborValue::Bytes(b) => b,
                    other => panic!("expected bstr, got {other:?}"),
                })
                .collect();
            let chunk_slices: Vec<ArcaByteSlice> = chunk_raw
                .iter()
                .map(|b| ArcaByteSlice::from_slice(b))
                .collect();
            let mut peer_apply = ArcaDeferredApplyResult::default();
            assert_eq!(
                arca_runtime_apply_changes_deferred_hash(
                    rt_chunk_peer,
                    chunk_slices.as_ptr(),
                    chunk_slices.len() as u64,
                    &mut peer_apply,
                ),
                ARCA_STATUS_OK
            );
            assert_eq!(peer_apply.accepted_changes, chunk_raw.len() as u64);
            arca_deferred_apply_result_free(&mut peer_apply);
            arca_chunked_commit_result_free(&mut chunked_res);
            arca_chunked_commit_result_free(&mut chunked_res);
            arca_chunked_commit_result_free(ptr::null_mut());

            // (b) Bulk host-command batch with 4,200 steps via
            //     arca_runtime_transact_host_command_chunked_deferred_hash.
            let bulk_steps: Vec<Command> = (0..4_200)
                .map(|_| Command::InsertText {
                    text_id: chunk_text_id,
                    scalar_index: 0,
                    text: "b".into(),
                })
                .collect();
            let bulk_bytes = encode_host_command(&HostCommand::Transaction(bulk_steps)).unwrap();
            let mut bulk_res = ArcaChunkedCommitResult::default();
            assert_eq!(
                arca_runtime_transact_host_command_chunked_deferred_hash(
                    rt_chunk,
                    1,
                    bulk_bytes.as_ptr(),
                    bulk_bytes.len() as u64,
                    &mut bulk_res,
                ),
                ARCA_STATUS_OK
            );
            let CborValue::Array(bulk_changes) =
                decode_canonical(&buf_bytes(&bulk_res.changes_cbor)).unwrap()
            else {
                panic!("changes_cbor must be array");
            };
            assert!(bulk_changes.len() >= 3);
            let bulk_raw: Vec<Vec<u8>> = bulk_changes
                .into_iter()
                .map(|v| match v {
                    CborValue::Bytes(b) => b,
                    other => panic!("expected bstr, got {other:?}"),
                })
                .collect();
            let bulk_slices: Vec<ArcaByteSlice> = bulk_raw
                .iter()
                .map(|b| ArcaByteSlice::from_slice(b))
                .collect();
            assert_eq!(
                arca_runtime_apply_changes_deferred_hash(
                    rt_chunk_peer,
                    bulk_slices.as_ptr(),
                    bulk_slices.len() as u64,
                    &mut peer_apply,
                ),
                ARCA_STATUS_OK
            );
            assert_eq!(peer_apply.accepted_changes, bulk_raw.len() as u64);
            arca_deferred_apply_result_free(&mut peer_apply);
            arca_chunked_commit_result_free(&mut bulk_res);

            let mut h_chunk_a = ArcaHash32::default();
            let mut h_chunk_b = ArcaHash32::default();
            assert_eq!(
                arca_runtime_state_hash(rt_chunk, &mut h_chunk_a),
                ARCA_STATUS_OK
            );
            assert_eq!(
                arca_runtime_state_hash(rt_chunk_peer, &mut h_chunk_b),
                ARCA_STATUS_OK
            );
            assert_eq!(h_chunk_a, h_chunk_b);

            assert_eq!(arca_runtime_destroy(&mut rt_chunk_peer), ARCA_STATUS_OK);
            assert_eq!(arca_runtime_destroy(&mut rt_chunk), ARCA_STATUS_OK);
            assert_eq!(arca_runtime_destroy(&mut rt_b), ARCA_STATUS_OK);
            assert_eq!(arca_runtime_destroy(&mut rt_a), ARCA_STATUS_OK);
        }
    }

    #[test]
    fn last_error_message_does_not_leak_across_failed_shared_read_or_handle_busy() {
        use collab_history::{decode_created_identities, encode_host_step};
        use collab_types::{BlockRef, CreatedIdentity, PinnedDefinitionKey, PlacementTarget};
        use std::sync::{Arc, Barrier};

        let doc = ArcaId16 { bytes: [0x61; 16] };
        let scope = ArcaId16 { bytes: [0x62; 16] };
        let actor_id = ArcaId16 { bytes: [0x63; 16] };

        let mut rt: *mut ArcaRuntime = ptr::null_mut();
        unsafe {
            assert_eq!(
                arca_runtime_new(doc, scope, actor_id, &mut rt),
                ARCA_STATUS_OK
            );
        }

        let official_registry = ComponentRegistry::official();
        let table_row_def = official_registry
            .entries()
            .find(|entry| entry.definition().key().type_id == "core.table-row")
            .expect("core.table-row definition")
            .definition();
        let table_row_key = PinnedDefinitionKey {
            type_id: table_row_def.key().type_id.clone(),
            schema_version: table_row_def.key().schema_version,
            definition_hash: table_row_def.hash(),
        };

        let trigger_placement_refusal = |rt: *mut ArcaRuntime| -> String {
            unsafe {
                let mut tx = 0u64;
                assert_eq!(
                    arca_runtime_begin_transaction(rt, 1, &mut tx),
                    ARCA_STATUS_OK
                );
                let create_row = encode_host_step(&Command::CreateComponent {
                    definition: table_row_key.clone(),
                    initial_fields: Default::default(),
                    references: Default::default(),
                })
                .unwrap();
                let mut p_buf = ArcaByteBuffer::empty();
                let mut c_buf = ArcaByteBuffer::empty();
                assert_eq!(
                    arca_runtime_execute_host_command(
                        rt,
                        tx,
                        create_row.as_ptr(),
                        create_row.len() as u64,
                        &mut p_buf,
                        &mut c_buf,
                    ),
                    ARCA_STATUS_OK
                );
                let created_bytes = slice::from_raw_parts(c_buf.ptr, c_buf.len as usize).to_vec();
                let created = decode_created_identities(&created_bytes).unwrap();
                let row_id = match &created[0] {
                    CreatedIdentity::Component(id) => *id,
                    other => panic!("expected Component, got {other:?}"),
                };
                arca_buffer_free(&mut p_buf);
                arca_buffer_free(&mut c_buf);

                let attach_row = encode_host_step(&Command::AttachComponent {
                    component_id: row_id,
                    target: PlacementTarget::ScopeRoot,
                    before: BlockRef::Start,
                    after: BlockRef::End,
                })
                .unwrap();
                assert_eq!(
                    arca_runtime_execute_host_command(
                        rt,
                        tx,
                        attach_row.as_ptr(),
                        attach_row.len() as u64,
                        &mut p_buf,
                        &mut c_buf,
                    ),
                    ARCA_STATUS_INVALID_COMPONENT_PLACEMENT
                );
                let mut err_msg = ArcaByteBuffer::empty();
                assert_eq!(
                    arca_runtime_last_error_message(rt, &mut err_msg),
                    ARCA_STATUS_OK
                );
                let msg = String::from_utf8(
                    slice::from_raw_parts(err_msg.ptr, err_msg.len as usize).to_vec(),
                )
                .unwrap();
                arca_buffer_free(&mut err_msg);
                assert!(
                    msg.contains("reason="),
                    "expected placement reason, got {msg:?}"
                );
                // Keep transaction open? Abort clears via exclusive call, so abort AFTER checks below
                // if needed; wait: aborting would clear last_error_message, so leave tx aborted
                // only when starting fresh or abort first before next test.
                // Actually let's abort only after each phase!
                msg
            }
        };

        unsafe {
            // Phase 1: Failed placement mutation populates last_error_message, then a failed
            // shared read (`arca_runtime_read` with malformed CBOR) MUST clear last_error_message!
            let _ = trigger_placement_refusal(rt);
            let garbage = [0xFFu8];
            let mut out_view = ArcaByteBuffer::empty();
            assert_eq!(
                arca_runtime_read(rt, garbage.as_ptr(), garbage.len() as u64, &mut out_view),
                ARCA_STATUS_CODEC_ERROR
            );
            let mut err_msg = ArcaByteBuffer::empty();
            assert_eq!(
                arca_runtime_last_error_message(rt, &mut err_msg),
                ARCA_STATUS_OK
            );
            let leaked = if err_msg.len == 0 {
                String::new()
            } else {
                String::from_utf8(slice::from_raw_parts(err_msg.ptr, err_msg.len as usize).to_vec())
                    .unwrap()
            };
            arca_buffer_free(&mut err_msg);
            assert_eq!(
                leaked, "",
                "failed shared read must not inherit stale last_error_message from earlier mutation"
            );

            // Abort the transaction left open by Phase 1.
            assert_eq!(arca_runtime_abort_transaction(rt, 1), ARCA_STATUS_OK);

            // Phase 2: Failed placement mutation populates last_error_message, then an exclusive
            // call contending against a shared reader gets HANDLE_BUSY and MUST NOT leak the
            // earlier mutation's last_error_message!
            let _ = trigger_placement_refusal(rt);
            let enter = Arc::new(Barrier::new(2));
            let release = Arc::new(Barrier::new(2));
            let enter_bg = Arc::clone(&enter);
            let release_bg = Arc::clone(&release);
            let rt_addr = rt as usize;
            let reader = std::thread::spawn(move || {
                let rt_ptr = rt_addr as *const ArcaRuntime;
                let status = with_test_shared_guard(rt_ptr, |_| {
                    enter_bg.wait();
                    release_bg.wait();
                    Ok(())
                });
                assert_eq!(status, ARCA_STATUS_OK);
            });
            enter.wait();
            assert_eq!(
                arca_runtime_set_authoring_privileges(rt, 1),
                ARCA_STATUS_HANDLE_BUSY
            );
            let mut busy_msg = ArcaByteBuffer::empty();
            assert_eq!(
                arca_runtime_last_error_message(rt, &mut busy_msg),
                ARCA_STATUS_OK
            );
            let leaked_busy = if busy_msg.len == 0 {
                String::new()
            } else {
                String::from_utf8(
                    slice::from_raw_parts(busy_msg.ptr, busy_msg.len as usize).to_vec(),
                )
                .unwrap()
            };
            arca_buffer_free(&mut busy_msg);
            release.wait();
            reader.join().unwrap();
            assert_eq!(
                leaked_busy, "",
                "HANDLE_BUSY must not leave stale last_error_message from earlier mutation"
            );

            assert_eq!(arca_runtime_abort_transaction(rt, 2), ARCA_STATUS_OK);
            assert_eq!(arca_runtime_destroy(&mut rt), ARCA_STATUS_OK);
        }
    }

    #[test]
    fn native_abi_v1_3_principal_id_chunked_tombstone_and_exact_budget_report() {
        let doc = ArcaId16 { bytes: [0x61; 16] };
        let scope = ArcaId16 { bytes: [0x62; 16] };
        let actor = ArcaId16 { bytes: [0x63; 16] };
        let mut rt: *mut ArcaRuntime = ptr::null_mut();

        // SAFETY: All pointers are valid stack locals and freed before exit.
        unsafe {
            assert_eq!(arca_runtime_new(doc, scope, actor, &mut rt), ARCA_STATUS_OK);

            // 1. Default principal_id is None (empty ArcaByteBuffer).
            let mut principal_buf = ArcaByteBuffer::empty();
            assert_eq!(
                arca_runtime_principal_id(rt, &mut principal_buf),
                ARCA_STATUS_OK
            );
            assert!(principal_buf.ptr.is_null());
            assert_eq!(principal_buf.len, 0);
            assert!(principal_buf.owner.is_null());

            // Null / invalid UTF-8 argument validation fails closed.
            assert_eq!(
                arca_runtime_principal_id(rt, ptr::null_mut()),
                ARCA_STATUS_NULL_POINTER
            );
            assert_eq!(
                arca_runtime_set_principal_id(rt, ptr::null(), 3),
                ARCA_STATUS_NULL_POINTER
            );
            let bad_utf8 = [0xffu8, 0xfeu8];
            assert_eq!(
                arca_runtime_set_principal_id(rt, bad_utf8.as_ptr(), bad_utf8.len() as u64),
                ARCA_STATUS_INVALID_UTF8
            );

            // Set valid UTF-8 principal and verify getter + ChangeMetadata propagation.
            let alice = b"user:alice-ffi";
            assert_eq!(
                arca_runtime_set_principal_id(rt, alice.as_ptr(), alice.len() as u64),
                ARCA_STATUS_OK
            );
            assert_eq!(
                arca_runtime_principal_id(rt, &mut principal_buf),
                ARCA_STATUS_OK
            );
            assert_eq!(
                slice::from_raw_parts(principal_buf.ptr, principal_buf.len as usize),
                alice
            );
            arca_buffer_free(&mut principal_buf);

            // Author a change and verify decoded ChangeBody carries principal_id == "user:alice-ffi".
            let official = ComponentRegistry::official();
            let pin = |type_id: &str| {
                let def = official
                    .entries()
                    .find(|entry| entry.definition().key().type_id == type_id)
                    .unwrap()
                    .definition();
                collab_types::PinnedDefinitionKey {
                    type_id: type_id.into(),
                    schema_version: 1,
                    definition_hash: def.hash(),
                }
            };
            let quote_pin = pin("core.blockquote");
            let para_pin = pin("core.paragraph");
            let create_quote = collab_history::encode_host_step(&Command::CreateComponent {
                definition: quote_pin,
                initial_fields: std::collections::BTreeMap::new(),
                references: std::collections::BTreeMap::new(),
            })
            .unwrap();
            let mut commit_res = ArcaDeferredCommitResult::default();
            assert_eq!(
                arca_runtime_transact_host_command_deferred_hash(
                    rt,
                    1,
                    create_quote.as_ptr(),
                    create_quote.len() as u64,
                    &mut commit_res,
                ),
                ARCA_STATUS_OK
            );
            let change_bytes = slice::from_raw_parts(
                commit_res.outbound_change.ptr,
                commit_res.outbound_change.len as usize,
            );
            let record = collab_history::ChangeRecord::decode(change_bytes).unwrap();
            assert_eq!(
                record.body().metadata().principal_id,
                Some(MetadataValue::Text("user:alice-ffi".into()))
            );
            let created = collab_history::decode_created_identities(slice::from_raw_parts(
                commit_res.created_cbor.ptr,
                commit_res.created_cbor.len as usize,
            ))
            .unwrap();
            let quote_id = match &created[0] {
                collab_types::CreatedIdentity::Component(cid) => *cid,
                other => panic!("expected Component identity, got {other:?}"),
            };
            arca_deferred_commit_result_free(&mut commit_res);

            // Clear principal_id with (NULL, 0) and confirm None.
            assert_eq!(
                arca_runtime_set_principal_id(rt, ptr::null(), 0),
                ARCA_STATUS_OK
            );
            assert_eq!(
                arca_runtime_principal_id(rt, &mut principal_buf),
                ARCA_STATUS_OK
            );
            assert!(principal_buf.ptr.is_null());
            assert_eq!(principal_buf.len, 0);

            // 2. Attach quote and 4,100 child paragraphs (> 4,096 single-change limit) to exercise
            // arca_runtime_tombstone_subtree_chunked_deferred_hash and arca_runtime_exact_budget_report.
            let attach_quote = collab_history::encode_host_step(&Command::AttachComponent {
                component_id: quote_id,
                target: collab_types::PlacementTarget::ScopeRoot,
                before: collab_types::BlockRef::Start,
                after: collab_types::BlockRef::End,
            })
            .unwrap();
            assert_eq!(
                arca_runtime_transact_host_command_deferred_hash(
                    rt,
                    0,
                    attach_quote.as_ptr(),
                    attach_quote.len() as u64,
                    &mut commit_res,
                ),
                ARCA_STATUS_OK
            );
            arca_deferred_commit_result_free(&mut commit_res);

            let create_para = collab_history::encode_host_step(&Command::CreateComponent {
                definition: para_pin,
                initial_fields: std::collections::BTreeMap::new(),
                references: std::collections::BTreeMap::new(),
            })
            .unwrap();
            let mut tx_h: u64 = 0;
            assert_eq!(
                arca_runtime_begin_transaction(rt, 0, &mut tx_h),
                ARCA_STATUS_OK
            );
            let mut prev_child: Option<ComponentId> = None;
            for _ in 0..4_100usize {
                let mut p_buf = ArcaByteBuffer::empty();
                let mut c_buf = ArcaByteBuffer::empty();
                assert_eq!(
                    arca_runtime_execute_host_command(
                        rt,
                        tx_h,
                        create_para.as_ptr(),
                        create_para.len() as u64,
                        &mut p_buf,
                        &mut c_buf,
                    ),
                    ARCA_STATUS_OK
                );
                let created_child = collab_history::decode_created_identities(
                    slice::from_raw_parts(c_buf.ptr, c_buf.len as usize),
                )
                .unwrap();
                let cid = match &created_child[0] {
                    collab_types::CreatedIdentity::Component(id) => *id,
                    other => panic!("expected Component identity, got {other:?}"),
                };
                arca_buffer_free(&mut p_buf);
                arca_buffer_free(&mut c_buf);

                let attach_child = collab_history::encode_host_step(&Command::AttachComponent {
                    component_id: cid,
                    target: collab_types::PlacementTarget::ComponentSlot {
                        parent: quote_id,
                        slot: "content".into(),
                    },
                    before: prev_child.map_or(
                        collab_types::BlockRef::Start,
                        collab_types::BlockRef::Component,
                    ),
                    after: collab_types::BlockRef::End,
                })
                .unwrap();
                assert_eq!(
                    arca_runtime_execute_host_command(
                        rt,
                        tx_h,
                        attach_child.as_ptr(),
                        attach_child.len() as u64,
                        &mut p_buf,
                        &mut c_buf,
                    ),
                    ARCA_STATUS_OK
                );
                arca_buffer_free(&mut p_buf);
                arca_buffer_free(&mut c_buf);
                prev_child = Some(cid);
            }
            let mut chunked_seed = ArcaChunkedCommitResult::default();
            assert_eq!(
                arca_runtime_commit_transaction_chunked_deferred_hash(rt, tx_h, &mut chunked_seed),
                ARCA_STATUS_OK
            );
            arca_chunked_commit_result_free(&mut chunked_seed);

            // 3. Exact budget report matches actual snapshot blob length byte-for-byte.
            assert_eq!(
                arca_runtime_exact_budget_report(rt, ptr::null_mut()),
                ARCA_STATUS_NULL_POINTER
            );
            let mut exact_cbor = ArcaByteBuffer::empty();
            assert_eq!(
                arca_runtime_exact_budget_report(rt, &mut exact_cbor),
                ARCA_STATUS_OK
            );
            let exact_view = collab_history::decode_budget_report_view(slice::from_raw_parts(
                exact_cbor.ptr,
                exact_cbor.len as usize,
            ))
            .unwrap();
            arca_buffer_free(&mut exact_cbor);
            let mut snap = ArcaSnapshotArtifact::default();
            assert_eq!(arca_runtime_snapshot(rt, &mut snap), ARCA_STATUS_OK);
            let snap_bytes_dim = exact_view
                .dimensions
                .iter()
                .find(|d| d.name == LimitKind::SnapshotBytes.registry_name())
                .unwrap();
            assert_eq!(snap_bytes_dim.used, snap.snapshot_blob_bytes.len);
            let live_dim = exact_view
                .dimensions
                .iter()
                .find(|d| d.name == LimitKind::LiveComponents.registry_name())
                .unwrap();
            assert_eq!(live_dim.used, 4_101);
            arca_snapshot_artifact_free(&mut snap);

            // 4. Tombstone the 4,101-component subtree (> 4,096 single-change limit) in chunks!
            let quote_id_abi = ArcaId16 {
                bytes: *quote_id.as_bytes(),
            };
            assert_eq!(
                arca_runtime_tombstone_subtree_chunked_deferred_hash(
                    rt,
                    quote_id_abi,
                    1,
                    ptr::null_mut(),
                ),
                ARCA_STATUS_NULL_POINTER
            );
            assert_eq!(
                arca_runtime_tombstone_subtree_chunked_deferred_hash(
                    rt,
                    quote_id_abi,
                    2,
                    &mut chunked_seed,
                ),
                ARCA_STATUS_INVALID_ARGUMENT
            );
            let mut tomb_res = ArcaChunkedCommitResult::default();
            assert_eq!(
                arca_runtime_tombstone_subtree_chunked_deferred_hash(
                    rt,
                    quote_id_abi,
                    1,
                    &mut tomb_res,
                ),
                ARCA_STATUS_OK
            );
            assert_eq!(tomb_res.has_state_hash, 0);
            let tomb_changes_cbor = decode_canonical_with_limits(
                slice::from_raw_parts(
                    tomb_res.changes_cbor.ptr,
                    tomb_res.changes_cbor.len as usize,
                ),
                DecodeLimits::snapshot(64 * MIB),
            )
            .unwrap();
            let collab_codec::CborValue::Array(chunks) = tomb_changes_cbor else {
                panic!("expected CBOR array of chunk changes");
            };
            assert!(
                chunks.len() >= 2,
                "4,101-component subtree tombstone must split across >= 2 chunks, got {}",
                chunks.len()
            );
            arca_chunked_commit_result_free(&mut tomb_res);

            // Confirm 0 live components and 4,101 tombstoned components via exact budget report.
            assert_eq!(
                arca_runtime_exact_budget_report(rt, &mut exact_cbor),
                ARCA_STATUS_OK
            );
            let after_tomb = collab_history::decode_budget_report_view(slice::from_raw_parts(
                exact_cbor.ptr,
                exact_cbor.len as usize,
            ))
            .unwrap();
            arca_buffer_free(&mut exact_cbor);
            assert_eq!(
                after_tomb
                    .dimensions
                    .iter()
                    .find(|d| d.name == LimitKind::LiveComponents.registry_name())
                    .unwrap()
                    .used,
                0
            );
            assert_eq!(
                after_tomb
                    .dimensions
                    .iter()
                    .find(|d| d.name == LimitKind::TombstonedComponents.registry_name())
                    .unwrap()
                    .used,
                4_101
            );

            assert_eq!(arca_runtime_destroy(&mut rt), ARCA_STATUS_OK);
        }
    }
}
