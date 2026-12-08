/*
 * ArcaNine Native C ABI v1 Header (`native-abi` 1.3)
 *
 * GENERATED FILE - DO NOT EDIT MANUALLY.
 * Regenerate with: python3 tools/generate_native_abi.py
 *
 * Normative references:
 * - adrs/0019-native-c-abi-v1-contract.md
 * - adrs/0011-binding-boundary-encodings.md
 * - specs/012-native-rendering-sdk.md
 * - api/core.idl
 * - schemas/native-abi-v1.json
 *
 * Compatible with C11 (`-std=c11 -Wall -Wextra -Werror -Wpedantic`) and
 * C++17 (`-std=c++17 -Wall -Wextra -Werror -Wpedantic`).
 */

#ifndef ARCANINE_FFI_H
#define ARCANINE_FFI_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/* ==========================================================================
 * 1. ABI Version & Artifact Constants
 * ========================================================================== */

#define ARCA_ABI_VERSION_MAJOR ((uint16_t)1u)
#define ARCA_ABI_VERSION_MINOR ((uint16_t)3u)

#define ARCA_PATCH_FORMAT_VERSION_V1 ((uint16_t)1u)
#define ARCA_TEXT_ANCHOR_VERSION_V1  ((uint16_t)1u)
#define ARCA_PATCH_BATCH_VERSION_V1  ((uint16_t)1u)

/* ==========================================================================
 * 2. Status Codes (`arca_status_t`)
 * ========================================================================== */

typedef uint32_t arca_status_t;

#define ARCA_STATUS_OK                                ((arca_status_t)0u)
#define ARCA_STATUS_NULL_POINTER                      ((arca_status_t)1u)
#define ARCA_STATUS_INVALID_ID                        ((arca_status_t)2u)
#define ARCA_STATUS_INVALID_UTF8                      ((arca_status_t)3u)
#define ARCA_STATUS_RUNTIME_ERROR                     ((arca_status_t)4u)
#define ARCA_STATUS_INVALID_ARGUMENT                  ((arca_status_t)7u)
#define ARCA_STATUS_INVALID_RANGE                     ((arca_status_t)8u)
#define ARCA_STATUS_INVALID_ANCHOR                    ((arca_status_t)9u)
#define ARCA_STATUS_PENDING_DEPENDENCIES              ((arca_status_t)10u)
#define ARCA_STATUS_UNSUPPORTED_UNDO                  ((arca_status_t)11u)
#define ARCA_STATUS_STALE_TRANSACTION                 ((arca_status_t)12u)
#define ARCA_STATUS_UNKNOWN_TRANSACTION               ((arca_status_t)13u)
#define ARCA_STATUS_EMPTY_TRANSACTION                 ((arca_status_t)14u)
#define ARCA_STATUS_LIMIT_EXCEEDED                    ((arca_status_t)15u)
#define ARCA_STATUS_ALLOCATION_FAILED                 ((arca_status_t)16u)
#define ARCA_STATUS_UNSUPPORTED_ARTIFACT_VERSION      ((arca_status_t)17u)
#define ARCA_STATUS_INVALID_SNAPSHOT                  ((arca_status_t)18u)
#define ARCA_STATUS_CODEC_ERROR                       ((arca_status_t)19u)
#define ARCA_STATUS_STRUCTURAL_ERROR                  ((arca_status_t)20u)
#define ARCA_STATUS_REVISION_MISMATCH                 ((arca_status_t)21u)
#define ARCA_STATUS_ACTOR_EXHAUSTED                   ((arca_status_t)22u)
#define ARCA_STATUS_COMPONENT_KERNEL_ERROR            ((arca_status_t)23u)
#define ARCA_STATUS_INVALID_COMPONENT_PLACEMENT       ((arca_status_t)24u)
#define ARCA_STATUS_COMPONENT_TOMBSTONED              ((arca_status_t)25u)
#define ARCA_STATUS_AUTHORING_RECONCILIATION_REQUIRED ((arca_status_t)26u)
#define ARCA_STATUS_HANDLE_BUSY                       ((arca_status_t)27u)
#define ARCA_STATUS_HANDLE_POISONED                   ((arca_status_t)28u)
#define ARCA_STATUS_PANIC                             ((arca_status_t)255u)

/* ==========================================================================
 * 3. Capability Flags & Enumeration Constants
 * ========================================================================== */

#define ARCA_CAP_CAUSAL_DATASET_REGISTERS       ((uint32_t)(1u << 0))
#define ARCA_CAP_PROJECTION_REVISIONS_V1        ((uint32_t)(1u << 2))
#define ARCA_CAP_COMPONENT_REGISTRY_ATTESTATION ((uint32_t)(1u << 5))
#define ARCA_CAP_GENERIC_HOST_COMMANDS          ((uint32_t)(1u << 6))
#define ARCA_CAP_GENERIC_READS                  ((uint32_t)(1u << 7))
#define ARCA_CAP_NATIVE_ABI_V1_3                ((uint32_t)(1u << 8))
#define ARCA_CAP_ALL                            ((uint32_t)0x000001E5u)

#define ARCA_MARK_BOUNDARY_FIXED     ((uint32_t)0u)
#define ARCA_MARK_BOUNDARY_EXPANDING ((uint32_t)1u)
#define ARCA_MARK_BOUNDARY_EXPLICIT  ((uint32_t)2u)

#define ARCA_ANCHOR_ASSOC_BEFORE_CONCURRENT ((uint32_t)0u)
#define ARCA_ANCHOR_ASSOC_AFTER_CONCURRENT  ((uint32_t)1u)

#define ARCA_COMMAND_INSERT_TEXT         ((uint32_t)1u)
#define ARCA_COMMAND_DELETE_TEXT         ((uint32_t)2u)
#define ARCA_COMMAND_SET_MARK            ((uint32_t)3u)
#define ARCA_COMMAND_CLEAR_MARK          ((uint32_t)4u)
#define ARCA_COMMAND_CREATE_TEXT_COMMENT ((uint32_t)5u)

#define ARCA_BATCH_DISPOSITION_IGNORED_OLD ((uint8_t)0u)
#define ARCA_BATCH_DISPOSITION_APPLY       ((uint8_t)1u)

/* ==========================================================================
 * 4. Structured Error Subcodes (`ArcaErrorDetail.subcode`)
 * ========================================================================== */

#define ARCA_SUBCODE_NONE ((uint32_t)0u)

/* Subcodes for ARCA_STATUS_INVALID_ID (2) */
#define ARCA_SUBCODE_ID_INVALID_LENGTH        ((uint32_t)0u)
#define ARCA_SUBCODE_ID_INVALID_HEX_LENGTH    ((uint32_t)1u)
#define ARCA_SUBCODE_ID_INVALID_HEX_CHARACTER ((uint32_t)2u)

/* Subcodes for ARCA_STATUS_INVALID_RANGE (8) */
#define ARCA_SUBCODE_RANGE_INVALID_RANGE  ((uint32_t)0u)
#define ARCA_SUBCODE_RANGE_UNKNOWN_CHANGE ((uint32_t)1u)
#define ARCA_SUBCODE_RANGE_UNKNOWN_ATOM   ((uint32_t)2u)

/* Subcodes for ARCA_STATUS_UNSUPPORTED_UNDO (11) */
#define ARCA_SUBCODE_UNDO_GENERIC                ((uint32_t)0u)
#define ARCA_SUBCODE_UNDO_AVAILABLE              ((uint32_t)1u)
#define ARCA_SUBCODE_UNDO_DISABLED               ((uint32_t)2u)
#define ARCA_SUBCODE_UNDO_INVALID_METADATA       ((uint32_t)3u)
#define ARCA_SUBCODE_UNDO_UNSUPPORTED_OPERATIONS ((uint32_t)4u)
#define ARCA_SUBCODE_UNDO_HISTORY_COMPACTED      ((uint32_t)5u)
#define ARCA_SUBCODE_UNDO_UNKNOWN_CHANGE         ((uint32_t)6u)
#define ARCA_SUBCODE_UNDO_NO_VISIBLE_EFFECT      ((uint32_t)7u)

/* Subcodes for ARCA_STATUS_STALE_TRANSACTION (12) */
#define ARCA_SUBCODE_STALE_TRANSACTION         ((uint32_t)0u)
#define ARCA_SUBCODE_STALE_PRECONDITION_FAILED ((uint32_t)1u)
#define ARCA_SUBCODE_STALE_DOCUMENT_SEALED     ((uint32_t)2u)
#define ARCA_SUBCODE_STALE_UNDO_MARK_EVICTED   ((uint32_t)3u)
#define ARCA_SUBCODE_STALE_UNDO_MARK_STALE     ((uint32_t)4u)

/* Subcodes for ARCA_STATUS_EMPTY_TRANSACTION (14) */
#define ARCA_SUBCODE_EMPTY_OPERATIONS ((uint32_t)0u)
#define ARCA_SUBCODE_EMPTY_INSERT_RUN ((uint32_t)1u)

/* Subcodes for ARCA_STATUS_LIMIT_EXCEEDED (15) */
#define ARCA_SUBCODE_LIMIT_CBOR_INPUT_BYTES         ((uint32_t)1u)
#define ARCA_SUBCODE_LIMIT_CBOR_NESTING_DEPTH       ((uint32_t)2u)
#define ARCA_SUBCODE_LIMIT_CBOR_TOTAL_VALUES        ((uint32_t)3u)
#define ARCA_SUBCODE_LIMIT_CBOR_ARRAY_ENTRIES       ((uint32_t)4u)
#define ARCA_SUBCODE_LIMIT_CBOR_MAP_ENTRIES         ((uint32_t)5u)
#define ARCA_SUBCODE_LIMIT_CBOR_BYTE_STRING_BYTES   ((uint32_t)6u)
#define ARCA_SUBCODE_LIMIT_CBOR_TEXT_STRING_BYTES   ((uint32_t)7u)
#define ARCA_SUBCODE_LIMIT_CBOR_TOTAL_PAYLOAD_BYTES ((uint32_t)8u)
#define ARCA_SUBCODE_LIMIT_CHANGE_BYTES             ((uint32_t)9u)
#define ARCA_SUBCODE_LIMIT_OPERATIONS_PER_CHANGE    ((uint32_t)10u)
#define ARCA_SUBCODE_LIMIT_DIRECT_DEPENDENCIES      ((uint32_t)11u)
#define ARCA_SUBCODE_LIMIT_METADATA_BYTES           ((uint32_t)12u)
#define ARCA_SUBCODE_LIMIT_INSERT_RUN_BYTES         ((uint32_t)13u)
#define ARCA_SUBCODE_LIMIT_DELETE_INTERVALS         ((uint32_t)14u)
#define ARCA_SUBCODE_LIMIT_PENDING_CHANGES          ((uint32_t)15u)
#define ARCA_SUBCODE_LIMIT_PENDING_BYTES            ((uint32_t)16u)
#define ARCA_SUBCODE_LIMIT_DEPENDENCY_FANOUT        ((uint32_t)17u)
#define ARCA_SUBCODE_LIMIT_FRONTIER_HEADS           ((uint32_t)18u)
#define ARCA_SUBCODE_LIMIT_SNAPSHOT_BYTES           ((uint32_t)19u)
#define ARCA_SUBCODE_LIMIT_LIVE_COMPONENTS          ((uint32_t)20u)
#define ARCA_SUBCODE_LIMIT_TOMBSTONED_COMPONENTS    ((uint32_t)21u)
#define ARCA_SUBCODE_LIMIT_COMPONENT_DEFINITIONS    ((uint32_t)22u)
#define ARCA_SUBCODE_LIMIT_SNAPSHOT_VALUES          ((uint32_t)23u)

/* Subcodes for ARCA_STATUS_UNSUPPORTED_ARTIFACT_VERSION (17) */
#define ARCA_SUBCODE_ARTIFACT_CHANGE_BODY         ((uint32_t)1u)
#define ARCA_SUBCODE_ARTIFACT_CANONICAL_STATE     ((uint32_t)2u)
#define ARCA_SUBCODE_ARTIFACT_SNAPSHOT_BLOB       ((uint32_t)3u)
#define ARCA_SUBCODE_ARTIFACT_SYNC_PROTOCOL_FRAME ((uint32_t)4u)
#define ARCA_SUBCODE_ARTIFACT_PATCH_LIST          ((uint32_t)5u)
#define ARCA_SUBCODE_ARTIFACT_TEXT_ANCHOR         ((uint32_t)6u)
#define ARCA_SUBCODE_ARTIFACT_NATIVE_ABI          ((uint32_t)7u)

/* Subcodes for ARCA_STATUS_INVALID_SNAPSHOT (18) */
#define ARCA_SUBCODE_SNAPSHOT_ACTOR_CLOCK           ((uint32_t)1u)
#define ARCA_SUBCODE_SNAPSHOT_FRONTIER              ((uint32_t)2u)
#define ARCA_SUBCODE_SNAPSHOT_CHANGE_IDENTITY_REUSE ((uint32_t)3u)
#define ARCA_SUBCODE_SNAPSHOT_QUARANTINE_OVERLAP    ((uint32_t)4u)
#define ARCA_SUBCODE_SNAPSHOT_COMPONENT_IDENTITY    ((uint32_t)5u)
#define ARCA_SUBCODE_SNAPSHOT_COMPONENT_KEY         ((uint32_t)6u)
#define ARCA_SUBCODE_SNAPSHOT_TEXT_OWNERSHIP        ((uint32_t)7u)
#define ARCA_SUBCODE_SNAPSHOT_COMPONENT_REFERENCE   ((uint32_t)8u)
#define ARCA_SUBCODE_SNAPSHOT_DATASET_REFERENCE     ((uint32_t)9u)
#define ARCA_SUBCODE_SNAPSHOT_VIEW_FIELD            ((uint32_t)10u)
#define ARCA_SUBCODE_SNAPSHOT_ANCHOR                ((uint32_t)11u)
#define ARCA_SUBCODE_SNAPSHOT_OPERATION_IDENTITY    ((uint32_t)12u)
#define ARCA_SUBCODE_SNAPSHOT_CANONICAL_CACHE       ((uint32_t)13u)

/* Subcodes for ARCA_STATUS_STRUCTURAL_ERROR (20) */
#define ARCA_SUBCODE_STRUCTURAL_GENERIC                 ((uint32_t)0u)
#define ARCA_SUBCODE_STRUCTURAL_INVALID_ACTOR_SEQUENCE  ((uint32_t)1u)
#define ARCA_SUBCODE_STRUCTURAL_INVALID_OPERATION_INDEX ((uint32_t)2u)
#define ARCA_SUBCODE_STRUCTURAL_ACTOR_FORK              ((uint32_t)3u)

/* Subcodes for ARCA_STATUS_REVISION_MISMATCH (21) */
#define ARCA_SUBCODE_REVISION_STALE_PROJECTION_REVISION    ((uint32_t)1u)
#define ARCA_SUBCODE_REVISION_PROJECTION_INSTANCE_MISMATCH ((uint32_t)2u)
#define ARCA_SUBCODE_REVISION_RESYNC_DIFFERENT_INSTANCE    ((uint32_t)3u)
#define ARCA_SUBCODE_REVISION_RESYNC_UNSUPPORTED_VERSION   ((uint32_t)4u)
#define ARCA_SUBCODE_REVISION_RESYNC_INVALID_BATCH         ((uint32_t)5u)
#define ARCA_SUBCODE_REVISION_RESYNC_SEQUENCE_MISMATCH     ((uint32_t)6u)

/* Subcodes for ARCA_STATUS_ACTOR_EXHAUSTED (22) */
#define ARCA_SUBCODE_EXHAUSTED_ACTOR_SEQUENCE ((uint32_t)1u)
#define ARCA_SUBCODE_EXHAUSTED_REVISION       ((uint32_t)2u)

/* Subcodes for ARCA_STATUS_COMPONENT_KERNEL_ERROR (23) .. (25) */
#define ARCA_SUBCODE_KERNEL_COMPONENT_DEFINITION_CONFLICT ((uint32_t)1u)
#define ARCA_SUBCODE_KERNEL_UNSUPPORTED_COMPONENT_VERSION ((uint32_t)2u)
#define ARCA_SUBCODE_KERNEL_UNSUPPORTED_STATE_PROFILE     ((uint32_t)3u)
#define ARCA_SUBCODE_KERNEL_INVALID_DEFINITION            ((uint32_t)4u)
#define ARCA_SUBCODE_KERNEL_INVALID_ENVELOPE              ((uint32_t)5u)
#define ARCA_SUBCODE_KERNEL_OWNERSHIP_CONFLICT            ((uint32_t)6u)
#define ARCA_SUBCODE_KERNEL_INVALID_COMPONENT_REFERENCE   ((uint32_t)7u)
#define ARCA_SUBCODE_KERNEL_INVALID_PLACEMENT             ((uint32_t)8u)
#define ARCA_SUBCODE_KERNEL_COMPONENT_TOMBSTONED          ((uint32_t)9u)
#define ARCA_SUBCODE_KERNEL_MIGRATION_UNAVAILABLE         ((uint32_t)10u)
#define ARCA_SUBCODE_KERNEL_REGISTRY_MISMATCH             ((uint32_t)11u)
#define ARCA_SUBCODE_KERNEL_LIMIT_EXCEEDED                ((uint32_t)12u)

/* ==========================================================================
 * 5. Opaque Handles & Exact-Layout Value Structs
 * ========================================================================== */

typedef struct ArcaRuntime ArcaRuntime;
typedef struct ArcaBufferOwner ArcaBufferOwner;

typedef struct ArcaId16 {
    uint8_t bytes[16];
} ArcaId16;

typedef struct ArcaByteSlice {
    const uint8_t *ptr;
    uint64_t len;
} ArcaByteSlice;

typedef struct ArcaHash32 {
    uint8_t bytes[32];
} ArcaHash32;

typedef struct ArcaAbiVersion {
    uint16_t major;
    uint16_t minor;
} ArcaAbiVersion;

typedef struct ArcaAbiCapabilities {
    ArcaAbiVersion abi_version;
    uint16_t default_change_body_version;
    uint16_t default_canonical_state_epoch;
    uint16_t default_snapshot_format_version;
    uint16_t default_protocol_version;
    uint16_t patch_format_version;
    uint16_t text_anchor_version;
    uint32_t supported_change_body_mask;
    uint32_t supported_state_epoch_mask;
    uint32_t supported_snapshot_version_mask;
    uint32_t supported_protocol_version_mask;
    uint32_t capability_flags;
    uint32_t reserved;
} ArcaAbiCapabilities;

typedef struct ArcaAbiLayout {
    uint32_t command_size;
    uint32_t commit_result_size;
} ArcaAbiLayout;

typedef struct ArcaErrorDetail {
    arca_status_t status;
    uint32_t subcode;
    uint64_t primary_value;
    uint64_t secondary_value;
    uint64_t reserved;
} ArcaErrorDetail;

typedef struct ArcaProjectionCursor {
    ArcaId16 instance_id;
    uint64_t revision;
} ArcaProjectionCursor;

typedef struct ArcaCommand {
    uint32_t kind;
    uint32_t tag_u32;
    uint32_t reserved_u32;
    ArcaId16 primary_id;
    uint64_t start_index;
    uint64_t end_index;
    const uint8_t *str1_ptr;
    uint64_t str1_len;
    const uint8_t *str2_ptr;
    uint64_t str2_len;
    const uint8_t *str3_ptr;
    uint64_t str3_len;
    const uint8_t *bytes_ptr;
    uint64_t bytes_len;
} ArcaCommand;

typedef struct ArcaByteBuffer {
    const uint8_t *ptr;
    uint64_t len;
    ArcaBufferOwner *owner;
} ArcaByteBuffer;

typedef struct ArcaCommitResult {
    ArcaHash32 change_id;
    ArcaHash32 state_hash;
    uint16_t patch_format_version;
    uint16_t reserved_u16[3];
    ArcaByteBuffer outbound_change;
    ArcaByteBuffer patch_list_cbor;
    ArcaByteBuffer created_cbor;
} ArcaCommitResult;

typedef struct ArcaApplyResult {
    uint64_t accepted_changes;
    uint64_t pending_changes;
    ArcaHash32 state_hash;
    uint16_t patch_format_version;
    uint16_t reserved_u16[3];
    ArcaByteBuffer patch_list_cbor;
} ArcaApplyResult;

typedef struct ArcaSnapshotArtifact {
    uint16_t snapshot_format_version;
    uint16_t canonical_state_epoch;
    uint32_t reserved_u32;
    ArcaByteBuffer snapshot_blob_bytes;
    ArcaHash32 snapshot_blob_hash;
    ArcaByteBuffer canonical_state_bytes;
    ArcaHash32 kernel_state_hash;
} ArcaSnapshotArtifact;

typedef struct ArcaDeferredCommitResult {
    ArcaHash32 change_id;
    uint16_t patch_format_version;
    uint16_t reserved_u16[3];
    ArcaByteBuffer outbound_change;
    ArcaByteBuffer patch_list_cbor;
    ArcaByteBuffer created_cbor;
} ArcaDeferredCommitResult;

typedef struct ArcaDeferredApplyResult {
    uint64_t accepted_changes;
    uint64_t pending_changes;
    uint16_t patch_format_version;
    uint16_t reserved_u16[3];
    ArcaByteBuffer patch_list_cbor;
} ArcaDeferredApplyResult;

typedef struct ArcaChunkedCommitResult {
    ArcaId16 group_id;
    ArcaByteBuffer change_ids_cbor;
    ArcaByteBuffer changes_cbor;
    ArcaByteBuffer created_cbor;
    ArcaByteBuffer patches_cbor;
    uint16_t patch_format_version;
    uint8_t has_state_hash;
    uint8_t _reserved[5];
    ArcaHash32 state_hash;
} ArcaChunkedCommitResult;

typedef struct ArcaUndoToMarkResult {
    uint64_t mark_id;
    uint64_t undo_depth;
    uint64_t redo_depth;
    ArcaByteBuffer change_ids_cbor;
    ArcaByteBuffer changes_cbor;
    ArcaByteBuffer patches_cbor;
    uint16_t patch_format_version;
    uint8_t can_undo;
    uint8_t can_redo;
    uint8_t has_state_hash;
    uint8_t _reserved[3];
    ArcaHash32 state_hash;
} ArcaUndoToMarkResult;

/* ==========================================================================
 * 6. Compile-Time Layout Verification (64-bit Reference Targets)
 * ========================================================================== */

#ifdef __cplusplus
#define ARCA_STATIC_ASSERT(cond, msg) static_assert(cond, msg)
#define ARCA_ALIGNOF(T) alignof(T)
#else
#define ARCA_STATIC_ASSERT(cond, msg) _Static_assert(cond, msg)
#define ARCA_ALIGNOF(T) _Alignof(T)
#endif

ARCA_STATIC_ASSERT(sizeof(ArcaId16) == 16u, "ArcaId16 size must be 16");
ARCA_STATIC_ASSERT(ARCA_ALIGNOF(ArcaId16) == 1u, "ArcaId16 align must be 1");
ARCA_STATIC_ASSERT(offsetof(ArcaId16, bytes) == 0u, "ArcaId16.bytes offset");

ARCA_STATIC_ASSERT(sizeof(ArcaHash32) == 32u, "ArcaHash32 size must be 32");
ARCA_STATIC_ASSERT(ARCA_ALIGNOF(ArcaHash32) == 1u, "ArcaHash32 align must be 1");
ARCA_STATIC_ASSERT(offsetof(ArcaHash32, bytes) == 0u, "ArcaHash32.bytes offset");

ARCA_STATIC_ASSERT(sizeof(ArcaAbiVersion) == 4u, "ArcaAbiVersion size must be 4");
ARCA_STATIC_ASSERT(ARCA_ALIGNOF(ArcaAbiVersion) == 2u, "ArcaAbiVersion align must be 2");
ARCA_STATIC_ASSERT(offsetof(ArcaAbiVersion, major) == 0u, "ArcaAbiVersion.major offset");
ARCA_STATIC_ASSERT(offsetof(ArcaAbiVersion, minor) == 2u, "ArcaAbiVersion.minor offset");

ARCA_STATIC_ASSERT(sizeof(ArcaAbiCapabilities) == 40u, "ArcaAbiCapabilities size must be 40");
ARCA_STATIC_ASSERT(ARCA_ALIGNOF(ArcaAbiCapabilities) == 4u, "ArcaAbiCapabilities align must be 4");
ARCA_STATIC_ASSERT(offsetof(ArcaAbiCapabilities, abi_version) == 0u, "ArcaAbiCapabilities.abi_version offset");
ARCA_STATIC_ASSERT(offsetof(ArcaAbiCapabilities, default_change_body_version) == 4u, "ArcaAbiCapabilities.default_change_body_version offset");
ARCA_STATIC_ASSERT(offsetof(ArcaAbiCapabilities, default_canonical_state_epoch) == 6u, "ArcaAbiCapabilities.default_canonical_state_epoch offset");
ARCA_STATIC_ASSERT(offsetof(ArcaAbiCapabilities, default_snapshot_format_version) == 8u, "ArcaAbiCapabilities.default_snapshot_format_version offset");
ARCA_STATIC_ASSERT(offsetof(ArcaAbiCapabilities, default_protocol_version) == 10u, "ArcaAbiCapabilities.default_protocol_version offset");
ARCA_STATIC_ASSERT(offsetof(ArcaAbiCapabilities, patch_format_version) == 12u, "ArcaAbiCapabilities.patch_format_version offset");
ARCA_STATIC_ASSERT(offsetof(ArcaAbiCapabilities, text_anchor_version) == 14u, "ArcaAbiCapabilities.text_anchor_version offset");
ARCA_STATIC_ASSERT(offsetof(ArcaAbiCapabilities, supported_change_body_mask) == 16u, "ArcaAbiCapabilities.supported_change_body_mask offset");
ARCA_STATIC_ASSERT(offsetof(ArcaAbiCapabilities, supported_state_epoch_mask) == 20u, "ArcaAbiCapabilities.supported_state_epoch_mask offset");
ARCA_STATIC_ASSERT(offsetof(ArcaAbiCapabilities, supported_snapshot_version_mask) == 24u, "ArcaAbiCapabilities.supported_snapshot_version_mask offset");
ARCA_STATIC_ASSERT(offsetof(ArcaAbiCapabilities, supported_protocol_version_mask) == 28u, "ArcaAbiCapabilities.supported_protocol_version_mask offset");
ARCA_STATIC_ASSERT(offsetof(ArcaAbiCapabilities, capability_flags) == 32u, "ArcaAbiCapabilities.capability_flags offset");
ARCA_STATIC_ASSERT(offsetof(ArcaAbiCapabilities, reserved) == 36u, "ArcaAbiCapabilities.reserved offset");

ARCA_STATIC_ASSERT(sizeof(ArcaAbiLayout) == 8u, "ArcaAbiLayout size must be 8");
ARCA_STATIC_ASSERT(ARCA_ALIGNOF(ArcaAbiLayout) == 4u, "ArcaAbiLayout align must be 4");
ARCA_STATIC_ASSERT(offsetof(ArcaAbiLayout, command_size) == 0u, "ArcaAbiLayout.command_size offset");
ARCA_STATIC_ASSERT(offsetof(ArcaAbiLayout, commit_result_size) == 4u, "ArcaAbiLayout.commit_result_size offset");

ARCA_STATIC_ASSERT(sizeof(ArcaErrorDetail) == 32u, "ArcaErrorDetail size must be 32");
ARCA_STATIC_ASSERT(ARCA_ALIGNOF(ArcaErrorDetail) == 8u, "ArcaErrorDetail align must be 8");
ARCA_STATIC_ASSERT(offsetof(ArcaErrorDetail, status) == 0u, "ArcaErrorDetail.status offset");
ARCA_STATIC_ASSERT(offsetof(ArcaErrorDetail, subcode) == 4u, "ArcaErrorDetail.subcode offset");
ARCA_STATIC_ASSERT(offsetof(ArcaErrorDetail, primary_value) == 8u, "ArcaErrorDetail.primary_value offset");
ARCA_STATIC_ASSERT(offsetof(ArcaErrorDetail, secondary_value) == 16u, "ArcaErrorDetail.secondary_value offset");
ARCA_STATIC_ASSERT(offsetof(ArcaErrorDetail, reserved) == 24u, "ArcaErrorDetail.reserved offset");

ARCA_STATIC_ASSERT(sizeof(ArcaProjectionCursor) == 24u, "ArcaProjectionCursor size must be 24");
ARCA_STATIC_ASSERT(ARCA_ALIGNOF(ArcaProjectionCursor) == 8u, "ArcaProjectionCursor align must be 8");
ARCA_STATIC_ASSERT(offsetof(ArcaProjectionCursor, instance_id) == 0u, "ArcaProjectionCursor.instance_id offset");
ARCA_STATIC_ASSERT(offsetof(ArcaProjectionCursor, revision) == 16u, "ArcaProjectionCursor.revision offset");

#if UINTPTR_MAX == UINT64_MAX
ARCA_STATIC_ASSERT(sizeof(ArcaByteSlice) == 16u, "ArcaByteSlice size must be 16");
ARCA_STATIC_ASSERT(ARCA_ALIGNOF(ArcaByteSlice) == 8u, "ArcaByteSlice align must be 8");
ARCA_STATIC_ASSERT(offsetof(ArcaByteSlice, ptr) == 0u, "ArcaByteSlice.ptr offset");
ARCA_STATIC_ASSERT(offsetof(ArcaByteSlice, len) == 8u, "ArcaByteSlice.len offset");

ARCA_STATIC_ASSERT(sizeof(ArcaCommand) == 112u, "ArcaCommand size must be 112");
ARCA_STATIC_ASSERT(ARCA_ALIGNOF(ArcaCommand) == 8u, "ArcaCommand align must be 8");
ARCA_STATIC_ASSERT(offsetof(ArcaCommand, kind) == 0u, "ArcaCommand.kind offset");
ARCA_STATIC_ASSERT(offsetof(ArcaCommand, tag_u32) == 4u, "ArcaCommand.tag_u32 offset");
ARCA_STATIC_ASSERT(offsetof(ArcaCommand, reserved_u32) == 8u, "ArcaCommand.reserved_u32 offset");
ARCA_STATIC_ASSERT(offsetof(ArcaCommand, primary_id) == 12u, "ArcaCommand.primary_id offset");
ARCA_STATIC_ASSERT(offsetof(ArcaCommand, start_index) == 32u, "ArcaCommand.start_index offset");
ARCA_STATIC_ASSERT(offsetof(ArcaCommand, end_index) == 40u, "ArcaCommand.end_index offset");
ARCA_STATIC_ASSERT(offsetof(ArcaCommand, str1_ptr) == 48u, "ArcaCommand.str1_ptr offset");
ARCA_STATIC_ASSERT(offsetof(ArcaCommand, str1_len) == 56u, "ArcaCommand.str1_len offset");
ARCA_STATIC_ASSERT(offsetof(ArcaCommand, str2_ptr) == 64u, "ArcaCommand.str2_ptr offset");
ARCA_STATIC_ASSERT(offsetof(ArcaCommand, str2_len) == 72u, "ArcaCommand.str2_len offset");
ARCA_STATIC_ASSERT(offsetof(ArcaCommand, str3_ptr) == 80u, "ArcaCommand.str3_ptr offset");
ARCA_STATIC_ASSERT(offsetof(ArcaCommand, str3_len) == 88u, "ArcaCommand.str3_len offset");
ARCA_STATIC_ASSERT(offsetof(ArcaCommand, bytes_ptr) == 96u, "ArcaCommand.bytes_ptr offset");
ARCA_STATIC_ASSERT(offsetof(ArcaCommand, bytes_len) == 104u, "ArcaCommand.bytes_len offset");

ARCA_STATIC_ASSERT(sizeof(ArcaByteBuffer) == 24u, "ArcaByteBuffer size must be 24");
ARCA_STATIC_ASSERT(ARCA_ALIGNOF(ArcaByteBuffer) == 8u, "ArcaByteBuffer align must be 8");
ARCA_STATIC_ASSERT(offsetof(ArcaByteBuffer, ptr) == 0u, "ArcaByteBuffer.ptr offset");
ARCA_STATIC_ASSERT(offsetof(ArcaByteBuffer, len) == 8u, "ArcaByteBuffer.len offset");
ARCA_STATIC_ASSERT(offsetof(ArcaByteBuffer, owner) == 16u, "ArcaByteBuffer.owner offset");

ARCA_STATIC_ASSERT(sizeof(ArcaCommitResult) == 144u, "ArcaCommitResult size must be 144");
ARCA_STATIC_ASSERT(ARCA_ALIGNOF(ArcaCommitResult) == 8u, "ArcaCommitResult align must be 8");
ARCA_STATIC_ASSERT(offsetof(ArcaCommitResult, change_id) == 0u, "ArcaCommitResult.change_id offset");
ARCA_STATIC_ASSERT(offsetof(ArcaCommitResult, state_hash) == 32u, "ArcaCommitResult.state_hash offset");
ARCA_STATIC_ASSERT(offsetof(ArcaCommitResult, patch_format_version) == 64u, "ArcaCommitResult.patch_format_version offset");
ARCA_STATIC_ASSERT(offsetof(ArcaCommitResult, reserved_u16) == 66u, "ArcaCommitResult.reserved_u16 offset");
ARCA_STATIC_ASSERT(offsetof(ArcaCommitResult, outbound_change) == 72u, "ArcaCommitResult.outbound_change offset");
ARCA_STATIC_ASSERT(offsetof(ArcaCommitResult, patch_list_cbor) == 96u, "ArcaCommitResult.patch_list_cbor offset");
ARCA_STATIC_ASSERT(offsetof(ArcaCommitResult, created_cbor) == 120u, "ArcaCommitResult.created_cbor offset");

ARCA_STATIC_ASSERT(sizeof(ArcaApplyResult) == 80u, "ArcaApplyResult size must be 80");
ARCA_STATIC_ASSERT(ARCA_ALIGNOF(ArcaApplyResult) == 8u, "ArcaApplyResult align must be 8");
ARCA_STATIC_ASSERT(offsetof(ArcaApplyResult, accepted_changes) == 0u, "ArcaApplyResult.accepted_changes offset");
ARCA_STATIC_ASSERT(offsetof(ArcaApplyResult, pending_changes) == 8u, "ArcaApplyResult.pending_changes offset");
ARCA_STATIC_ASSERT(offsetof(ArcaApplyResult, state_hash) == 16u, "ArcaApplyResult.state_hash offset");
ARCA_STATIC_ASSERT(offsetof(ArcaApplyResult, patch_format_version) == 48u, "ArcaApplyResult.patch_format_version offset");
ARCA_STATIC_ASSERT(offsetof(ArcaApplyResult, reserved_u16) == 50u, "ArcaApplyResult.reserved_u16 offset");
ARCA_STATIC_ASSERT(offsetof(ArcaApplyResult, patch_list_cbor) == 56u, "ArcaApplyResult.patch_list_cbor offset");

ARCA_STATIC_ASSERT(sizeof(ArcaSnapshotArtifact) == 120u, "ArcaSnapshotArtifact size must be 120");
ARCA_STATIC_ASSERT(ARCA_ALIGNOF(ArcaSnapshotArtifact) == 8u, "ArcaSnapshotArtifact align must be 8");
ARCA_STATIC_ASSERT(offsetof(ArcaSnapshotArtifact, snapshot_format_version) == 0u, "ArcaSnapshotArtifact.snapshot_format_version offset");
ARCA_STATIC_ASSERT(offsetof(ArcaSnapshotArtifact, canonical_state_epoch) == 2u, "ArcaSnapshotArtifact.canonical_state_epoch offset");
ARCA_STATIC_ASSERT(offsetof(ArcaSnapshotArtifact, reserved_u32) == 4u, "ArcaSnapshotArtifact.reserved_u32 offset");
ARCA_STATIC_ASSERT(offsetof(ArcaSnapshotArtifact, snapshot_blob_bytes) == 8u, "ArcaSnapshotArtifact.snapshot_blob_bytes offset");
ARCA_STATIC_ASSERT(offsetof(ArcaSnapshotArtifact, snapshot_blob_hash) == 32u, "ArcaSnapshotArtifact.snapshot_blob_hash offset");
ARCA_STATIC_ASSERT(offsetof(ArcaSnapshotArtifact, canonical_state_bytes) == 64u, "ArcaSnapshotArtifact.canonical_state_bytes offset");
ARCA_STATIC_ASSERT(offsetof(ArcaSnapshotArtifact, kernel_state_hash) == 88u, "ArcaSnapshotArtifact.kernel_state_hash offset");

ARCA_STATIC_ASSERT(sizeof(ArcaDeferredCommitResult) == 112u, "ArcaDeferredCommitResult size must be 112");
ARCA_STATIC_ASSERT(ARCA_ALIGNOF(ArcaDeferredCommitResult) == 8u, "ArcaDeferredCommitResult align must be 8");
ARCA_STATIC_ASSERT(offsetof(ArcaDeferredCommitResult, change_id) == 0u, "ArcaDeferredCommitResult.change_id offset");
ARCA_STATIC_ASSERT(offsetof(ArcaDeferredCommitResult, patch_format_version) == 32u, "ArcaDeferredCommitResult.patch_format_version offset");
ARCA_STATIC_ASSERT(offsetof(ArcaDeferredCommitResult, reserved_u16) == 34u, "ArcaDeferredCommitResult.reserved_u16 offset");
ARCA_STATIC_ASSERT(offsetof(ArcaDeferredCommitResult, outbound_change) == 40u, "ArcaDeferredCommitResult.outbound_change offset");
ARCA_STATIC_ASSERT(offsetof(ArcaDeferredCommitResult, patch_list_cbor) == 64u, "ArcaDeferredCommitResult.patch_list_cbor offset");
ARCA_STATIC_ASSERT(offsetof(ArcaDeferredCommitResult, created_cbor) == 88u, "ArcaDeferredCommitResult.created_cbor offset");

ARCA_STATIC_ASSERT(sizeof(ArcaDeferredApplyResult) == 48u, "ArcaDeferredApplyResult size must be 48");
ARCA_STATIC_ASSERT(ARCA_ALIGNOF(ArcaDeferredApplyResult) == 8u, "ArcaDeferredApplyResult align must be 8");
ARCA_STATIC_ASSERT(offsetof(ArcaDeferredApplyResult, accepted_changes) == 0u, "ArcaDeferredApplyResult.accepted_changes offset");
ARCA_STATIC_ASSERT(offsetof(ArcaDeferredApplyResult, pending_changes) == 8u, "ArcaDeferredApplyResult.pending_changes offset");
ARCA_STATIC_ASSERT(offsetof(ArcaDeferredApplyResult, patch_format_version) == 16u, "ArcaDeferredApplyResult.patch_format_version offset");
ARCA_STATIC_ASSERT(offsetof(ArcaDeferredApplyResult, reserved_u16) == 18u, "ArcaDeferredApplyResult.reserved_u16 offset");
ARCA_STATIC_ASSERT(offsetof(ArcaDeferredApplyResult, patch_list_cbor) == 24u, "ArcaDeferredApplyResult.patch_list_cbor offset");

ARCA_STATIC_ASSERT(sizeof(ArcaChunkedCommitResult) == 152u, "ArcaChunkedCommitResult size must be 152");
ARCA_STATIC_ASSERT(ARCA_ALIGNOF(ArcaChunkedCommitResult) == 8u, "ArcaChunkedCommitResult align must be 8");
ARCA_STATIC_ASSERT(offsetof(ArcaChunkedCommitResult, group_id) == 0u, "ArcaChunkedCommitResult.group_id offset");
ARCA_STATIC_ASSERT(offsetof(ArcaChunkedCommitResult, change_ids_cbor) == 16u, "ArcaChunkedCommitResult.change_ids_cbor offset");
ARCA_STATIC_ASSERT(offsetof(ArcaChunkedCommitResult, changes_cbor) == 40u, "ArcaChunkedCommitResult.changes_cbor offset");
ARCA_STATIC_ASSERT(offsetof(ArcaChunkedCommitResult, created_cbor) == 64u, "ArcaChunkedCommitResult.created_cbor offset");
ARCA_STATIC_ASSERT(offsetof(ArcaChunkedCommitResult, patches_cbor) == 88u, "ArcaChunkedCommitResult.patches_cbor offset");
ARCA_STATIC_ASSERT(offsetof(ArcaChunkedCommitResult, patch_format_version) == 112u, "ArcaChunkedCommitResult.patch_format_version offset");
ARCA_STATIC_ASSERT(offsetof(ArcaChunkedCommitResult, has_state_hash) == 114u, "ArcaChunkedCommitResult.has_state_hash offset");
ARCA_STATIC_ASSERT(offsetof(ArcaChunkedCommitResult, _reserved) == 115u, "ArcaChunkedCommitResult._reserved offset");
ARCA_STATIC_ASSERT(offsetof(ArcaChunkedCommitResult, state_hash) == 120u, "ArcaChunkedCommitResult.state_hash offset");

ARCA_STATIC_ASSERT(sizeof(ArcaUndoToMarkResult) == 136u, "ArcaUndoToMarkResult size must be 136");
ARCA_STATIC_ASSERT(ARCA_ALIGNOF(ArcaUndoToMarkResult) == 8u, "ArcaUndoToMarkResult align must be 8");
ARCA_STATIC_ASSERT(offsetof(ArcaUndoToMarkResult, mark_id) == 0u, "ArcaUndoToMarkResult.mark_id offset");
ARCA_STATIC_ASSERT(offsetof(ArcaUndoToMarkResult, undo_depth) == 8u, "ArcaUndoToMarkResult.undo_depth offset");
ARCA_STATIC_ASSERT(offsetof(ArcaUndoToMarkResult, redo_depth) == 16u, "ArcaUndoToMarkResult.redo_depth offset");
ARCA_STATIC_ASSERT(offsetof(ArcaUndoToMarkResult, change_ids_cbor) == 24u, "ArcaUndoToMarkResult.change_ids_cbor offset");
ARCA_STATIC_ASSERT(offsetof(ArcaUndoToMarkResult, changes_cbor) == 48u, "ArcaUndoToMarkResult.changes_cbor offset");
ARCA_STATIC_ASSERT(offsetof(ArcaUndoToMarkResult, patches_cbor) == 72u, "ArcaUndoToMarkResult.patches_cbor offset");
ARCA_STATIC_ASSERT(offsetof(ArcaUndoToMarkResult, patch_format_version) == 96u, "ArcaUndoToMarkResult.patch_format_version offset");
ARCA_STATIC_ASSERT(offsetof(ArcaUndoToMarkResult, can_undo) == 98u, "ArcaUndoToMarkResult.can_undo offset");
ARCA_STATIC_ASSERT(offsetof(ArcaUndoToMarkResult, can_redo) == 99u, "ArcaUndoToMarkResult.can_redo offset");
ARCA_STATIC_ASSERT(offsetof(ArcaUndoToMarkResult, has_state_hash) == 100u, "ArcaUndoToMarkResult.has_state_hash offset");
ARCA_STATIC_ASSERT(offsetof(ArcaUndoToMarkResult, _reserved) == 101u, "ArcaUndoToMarkResult._reserved offset");
ARCA_STATIC_ASSERT(offsetof(ArcaUndoToMarkResult, state_hash) == 104u, "ArcaUndoToMarkResult.state_hash offset");
#endif

/* ==========================================================================
 * 7. Exported C ABI v1 Functions
 * ========================================================================== */

ArcaAbiVersion arca_abi_version(void);

arca_status_t arca_abi_check_version(
    uint16_t expected_major,
    uint16_t minimum_minor,
    ArcaAbiVersion *out_actual
);

arca_status_t arca_abi_capabilities(
    ArcaAbiCapabilities *out_capabilities
);

arca_status_t arca_abi_layout(
    ArcaAbiLayout *out_layout
);

const char *arca_status_message(
    arca_status_t status
);

const char *arca_status_code_name(
    arca_status_t status
);

arca_status_t arca_last_thread_error(
    ArcaErrorDetail *out_detail
);

arca_status_t arca_runtime_last_error(
    const ArcaRuntime *runtime,
    ArcaErrorDetail *out_detail
);

arca_status_t arca_runtime_is_poisoned(
    const ArcaRuntime *runtime,
    uint8_t *out_poisoned
);

arca_status_t arca_runtime_new(
    ArcaId16 document_id,
    ArcaId16 scope_id,
    ArcaId16 actor_id,
    ArcaRuntime **out_runtime
);

arca_status_t arca_runtime_from_snapshot(
    const uint8_t *snapshot_ptr,
    uint64_t snapshot_len,
    ArcaId16 actor_id,
    ArcaRuntime **out_runtime
);

arca_status_t arca_runtime_destroy(
    ArcaRuntime **inout_runtime
);

void arca_runtime_free(
    ArcaRuntime *runtime
);

arca_status_t arca_runtime_document_id(
    const ArcaRuntime *runtime,
    ArcaId16 *out_document_id
);

arca_status_t arca_runtime_scope_id(
    const ArcaRuntime *runtime,
    ArcaId16 *out_scope_id
);

arca_status_t arca_runtime_actor_id(
    const ArcaRuntime *runtime,
    ArcaId16 *out_actor_id
);

arca_status_t arca_runtime_insert_text(
    ArcaRuntime *runtime,
    ArcaId16 text_id,
    uint64_t index,
    const uint8_t *utf8_ptr,
    uint64_t utf8_len,
    ArcaCommitResult *out_result
);

arca_status_t arca_runtime_delete_text(
    ArcaRuntime *runtime,
    ArcaId16 text_id,
    uint64_t start_scalar,
    uint64_t end_scalar,
    ArcaCommitResult *out_result
);

arca_status_t arca_runtime_set_mark(
    ArcaRuntime *runtime,
    ArcaId16 text_id,
    uint64_t start_scalar,
    uint64_t end_scalar,
    const uint8_t *key_utf8_ptr,
    uint64_t key_utf8_len,
    const uint8_t *value_cbor_ptr,
    uint64_t value_cbor_len,
    uint32_t boundary_mode,
    ArcaCommitResult *out_result
);

arca_status_t arca_runtime_clear_mark(
    ArcaRuntime *runtime,
    ArcaId16 text_id,
    uint64_t start_scalar,
    uint64_t end_scalar,
    const uint8_t *key_utf8_ptr,
    uint64_t key_utf8_len,
    uint32_t boundary_mode,
    ArcaCommitResult *out_result
);

arca_status_t arca_runtime_create_text_comment(
    ArcaRuntime *runtime,
    ArcaId16 text_id,
    uint64_t start_scalar,
    uint64_t end_scalar,
    const uint8_t *body_utf8_ptr,
    uint64_t body_utf8_len,
    const uint8_t *created_by_utf8_ptr,
    uint64_t created_by_utf8_len,
    const uint8_t *quoted_context_utf8_ptr,
    uint64_t quoted_context_utf8_len,
    ArcaCommitResult *out_result
);

arca_status_t arca_runtime_begin_transaction(
    ArcaRuntime *runtime,
    uint8_t undoable,
    uint64_t *out_tx_handle
);

arca_status_t arca_runtime_execute_command(
    ArcaRuntime *runtime,
    uint64_t tx_handle,
    const ArcaCommand *command,
    ArcaByteBuffer *out_patch_list_cbor
);

arca_status_t arca_runtime_execute_host_command(
    ArcaRuntime *runtime,
    uint64_t tx_handle,
    const uint8_t *command_cbor_ptr,
    uint64_t command_cbor_len,
    ArcaByteBuffer *out_patch_list_cbor,
    ArcaByteBuffer *out_created_cbor
);

arca_status_t arca_runtime_commit_transaction(
    ArcaRuntime *runtime,
    uint64_t tx_handle,
    ArcaCommitResult *out_result
);

arca_status_t arca_runtime_abort_transaction(
    ArcaRuntime *runtime,
    uint64_t tx_handle
);

arca_status_t arca_runtime_transact(
    ArcaRuntime *runtime,
    uint8_t undoable,
    const ArcaCommand *commands_ptr,
    uint64_t commands_len,
    ArcaCommitResult *out_result
);

arca_status_t arca_runtime_transact_host_command(
    ArcaRuntime *runtime,
    uint8_t undoable,
    const uint8_t *command_cbor_ptr,
    uint64_t command_cbor_len,
    ArcaCommitResult *out_result
);

arca_status_t arca_runtime_transact_projected_host_command(
    ArcaRuntime *runtime,
    ArcaProjectionCursor expected_cursor,
    uint8_t undoable,
    const uint8_t *command_cbor_ptr,
    uint64_t command_cbor_len,
    ArcaCommitResult *out_result,
    ArcaByteBuffer *out_patch_batch_cbor
);

arca_status_t arca_runtime_undo_change(
    ArcaRuntime *runtime,
    ArcaHash32 target_change_id,
    ArcaCommitResult *out_result
);

arca_status_t arca_runtime_can_undo(
    const ArcaRuntime *runtime,
    uint8_t *out_can_undo
);

arca_status_t arca_runtime_can_redo(
    const ArcaRuntime *runtime,
    uint8_t *out_can_redo
);

arca_status_t arca_runtime_close_undo_group(
    ArcaRuntime *runtime
);

arca_status_t arca_runtime_undo(
    ArcaRuntime *runtime,
    uint8_t *out_performed,
    ArcaCommitResult *out_result
);

arca_status_t arca_runtime_redo(
    ArcaRuntime *runtime,
    uint8_t *out_performed,
    ArcaCommitResult *out_result
);

arca_status_t arca_runtime_anchor_at(
    const ArcaRuntime *runtime,
    ArcaId16 text_id,
    uint64_t scalar_index,
    uint32_t association,
    ArcaByteBuffer *out_anchor_cbor
);

arca_status_t arca_runtime_resolve_anchor(
    const ArcaRuntime *runtime,
    const uint8_t *anchor_cbor_ptr,
    uint64_t anchor_cbor_len,
    uint64_t *out_scalar_index
);

arca_status_t arca_runtime_resolve_comment_range(
    const ArcaRuntime *runtime,
    ArcaId16 comment_id,
    uint64_t *out_start_scalar,
    uint64_t *out_end_scalar
);

arca_status_t arca_runtime_text_block_order(
    const ArcaRuntime *runtime,
    ArcaByteBuffer *out_component_ids
);

arca_status_t arca_runtime_table_projection(
    const ArcaRuntime *runtime,
    ArcaId16 view_id,
    ArcaByteBuffer *out_projection_cbor
);

arca_status_t arca_runtime_chart_projection(
    const ArcaRuntime *runtime,
    ArcaId16 view_id,
    ArcaByteBuffer *out_projection_cbor
);

arca_status_t arca_runtime_apply_change(
    ArcaRuntime *runtime,
    const uint8_t *change_ptr,
    uint64_t change_len,
    ArcaApplyResult *out_result
);

arca_status_t arca_runtime_apply_changes(
    ArcaRuntime *runtime,
    const ArcaByteSlice *changes_ptr,
    uint64_t changes_len,
    ArcaApplyResult *out_result
);

arca_status_t arca_runtime_apply_changes_projected(
    ArcaRuntime *runtime,
    const ArcaByteSlice *changes_ptr,
    uint64_t changes_len,
    ArcaApplyResult *out_result,
    ArcaByteBuffer *out_patch_batch_cbor
);

arca_status_t arca_runtime_projection_cursor(
    const ArcaRuntime *runtime,
    ArcaProjectionCursor *out_cursor
);

arca_status_t arca_runtime_projection_snapshot(
    const ArcaRuntime *runtime,
    ArcaProjectionCursor *out_cursor,
    ArcaSnapshotArtifact *out_artifact
);

arca_status_t arca_validate_patch_batch(
    ArcaProjectionCursor current_cursor,
    const uint8_t *patch_batch_cbor_ptr,
    uint64_t patch_batch_cbor_len,
    ArcaProjectionCursor *out_next_cursor,
    uint8_t *out_disposition
);

arca_status_t arca_runtime_visible_text(
    const ArcaRuntime *runtime,
    ArcaId16 text_id,
    ArcaByteBuffer *out_buffer
);

arca_status_t arca_runtime_state_hash(
    const ArcaRuntime *runtime,
    ArcaHash32 *out_state_hash
);

arca_status_t arca_runtime_official_registry_sha256(
    const ArcaRuntime *runtime,
    ArcaHash32 *out_hash
);

arca_status_t arca_runtime_state_profiles(
    const ArcaRuntime *runtime,
    ArcaByteBuffer *out_profiles_cbor
);

arca_status_t arca_runtime_registry_keys(
    const ArcaRuntime *runtime,
    ArcaByteBuffer *out_keys_cbor
);

arca_status_t arca_runtime_read(
    const ArcaRuntime *runtime,
    const uint8_t *query_ptr,
    uint64_t query_len,
    ArcaByteBuffer *out_view_cbor
);

arca_status_t arca_runtime_snapshot(
    const ArcaRuntime *runtime,
    ArcaSnapshotArtifact *out_artifact
);

void arca_buffer_free(
    ArcaByteBuffer *buffer
);

void arca_commit_result_free(
    ArcaCommitResult *result
);

void arca_apply_result_free(
    ArcaApplyResult *result
);

void arca_snapshot_artifact_free(
    ArcaSnapshotArtifact *artifact
);

arca_status_t arca_runtime_set_authoring_privileges(
    ArcaRuntime *runtime,
    uint8_t structural
);

arca_status_t arca_runtime_has_structural_privilege(
    const ArcaRuntime *runtime,
    uint8_t *out_structural
);

arca_status_t arca_runtime_last_error_message(
    const ArcaRuntime *runtime,
    ArcaByteBuffer *out_utf8
);

arca_status_t arca_runtime_budget_report(
    const ArcaRuntime *runtime,
    ArcaByteBuffer *out_report_cbor
);

arca_status_t arca_runtime_tombstone_subtree_deferred_hash(
    ArcaRuntime *runtime,
    ArcaId16 component_id,
    uint8_t undoable,
    ArcaDeferredCommitResult *out_result
);

arca_status_t arca_runtime_undo_depth(
    const ArcaRuntime *runtime,
    uint64_t *out_depth
);

arca_status_t arca_runtime_redo_depth(
    const ArcaRuntime *runtime,
    uint64_t *out_depth
);

arca_status_t arca_runtime_undo_mark(
    ArcaRuntime *runtime,
    uint64_t *out_mark_id
);

arca_status_t arca_runtime_undo_to_mark_deferred_hash(
    ArcaRuntime *runtime,
    uint64_t mark_id,
    ArcaUndoToMarkResult *out_result
);

arca_status_t arca_runtime_commit_transaction_deferred_hash(
    ArcaRuntime *runtime,
    uint64_t tx_handle,
    ArcaDeferredCommitResult *out_result
);

arca_status_t arca_runtime_transact_host_command_deferred_hash(
    ArcaRuntime *runtime,
    uint8_t undoable,
    const uint8_t *command_ptr,
    uint64_t command_len,
    ArcaDeferredCommitResult *out_result
);

arca_status_t arca_runtime_apply_changes_deferred_hash(
    ArcaRuntime *runtime,
    const ArcaByteSlice *changes_ptr,
    uint64_t changes_len,
    ArcaDeferredApplyResult *out_result
);

arca_status_t arca_runtime_undo_deferred_hash(
    ArcaRuntime *runtime,
    uint8_t *out_performed,
    ArcaDeferredCommitResult *out_result
);

arca_status_t arca_runtime_redo_deferred_hash(
    ArcaRuntime *runtime,
    uint8_t *out_performed,
    ArcaDeferredCommitResult *out_result
);

arca_status_t arca_runtime_commit_transaction_chunked_deferred_hash(
    ArcaRuntime *runtime,
    uint64_t tx_handle,
    ArcaChunkedCommitResult *out_result
);

arca_status_t arca_runtime_transact_host_command_chunked_deferred_hash(
    ArcaRuntime *runtime,
    uint8_t undoable,
    const uint8_t *command_ptr,
    uint64_t command_len,
    ArcaChunkedCommitResult *out_result
);

arca_status_t arca_runtime_seed_successor_with_id_map(
    const ArcaRuntime *runtime,
    ArcaId16 successor_document_id,
    ArcaId16 successor_scope_id,
    ArcaId16 seed_actor_id,
    ArcaByteBuffer *out_seed_changes_cbor,
    ArcaByteBuffer *out_successor_id_map_cbor
);

void arca_deferred_commit_result_free(
    ArcaDeferredCommitResult *result
);

void arca_deferred_apply_result_free(
    ArcaDeferredApplyResult *result
);

void arca_chunked_commit_result_free(
    ArcaChunkedCommitResult *result
);

void arca_undo_to_mark_result_free(
    ArcaUndoToMarkResult *result
);

arca_status_t arca_runtime_set_principal_id(
    ArcaRuntime *runtime,
    const uint8_t *principal_utf8_ptr,
    uint64_t principal_utf8_len
);

arca_status_t arca_runtime_principal_id(
    const ArcaRuntime *runtime,
    ArcaByteBuffer *out_principal_utf8
);

arca_status_t arca_runtime_tombstone_subtree_chunked_deferred_hash(
    ArcaRuntime *runtime,
    ArcaId16 component_id,
    uint8_t undoable,
    ArcaChunkedCommitResult *out_result
);

arca_status_t arca_runtime_exact_budget_report(
    ArcaRuntime *runtime,
    ArcaByteBuffer *out_report_cbor
);

arca_status_t arca_runtime_set_origin(
    ArcaRuntime *runtime,
    const uint8_t *origin_utf8_ptr,
    uint64_t origin_utf8_len
);

arca_status_t arca_runtime_origin(
    const ArcaRuntime *runtime,
    ArcaByteBuffer *out_origin_utf8
);

arca_status_t arca_runtime_set_acting_for(
    ArcaRuntime *runtime,
    const uint8_t *acting_for_utf8_ptr,
    uint64_t acting_for_utf8_len
);

arca_status_t arca_runtime_acting_for(
    const ArcaRuntime *runtime,
    ArcaByteBuffer *out_acting_for_utf8
);

#ifdef __cplusplus
}
#endif

#endif /* ARCANINE_FFI_H */
