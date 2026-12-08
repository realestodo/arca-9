# ADR-0019: Native C ABI v1 Contract, Ownership, Threading, Poisoning, and Versioning

Status: Accepted

Superseded in part by: ADR-0021 (the section 6 runtime-profile selectors, the
`ARCA_CAP_BLOCK_KERNEL_V1` and `ARCA_CAP_BLOCK_KERNEL_V2` flags and the
multi-version defaults and masks; the section 3 snapshot replay status codes
`5` and `6`; the section 7 retention of ABI `0.0` as a superseded registry
entry; component-kernel subcode `11` keeps its value and is renamed
`ARCA_SUBCODE_KERNEL_REGISTRY_MISMATCH`; Native C ABI v1 remains the single native
ABI line, evolving backward-compatibly through `1.0 -> 1.1 -> 1.2 -> 1.3` (`83` symbols,
`17` structs) as recorded below)

Amended in place by: ADR-0022 and the RM4.5 R4 slice of the pre-SwiftUI remediation
(ADR-0021 decision 5): the generic write surface of decision 8 and the
`created_cbor` field of `ArcaCommitResult` (size 120 to 144). RM4.5 review fix F2 adds the
layout record of decision 8 (`arca_abi_layout`) and removes the comment identifier of
`arca_runtime_create_text_comment` and of `ArcaCommand` kind 5 (`ArcaCommand` 128 to 112
bytes). RM6b promotes the contract to `native-abi` `1.1` (decision 9): shared `RwLock` read
concurrency on `const ArcaRuntime *`, honest capability flags (`ARCA_CAP_ALL == 0x000000E5u`,
removing unexposed `ARCA_CAP_DURABLE_AUTHORING_SESSIONS`), `ArcaByteSlice` and
`ArcaProjectionCursor`, 9 additive identity/batch/R0 projection entry points (`53` symbols,
`13` structs, `ArcaAbiLayout` unchanged at `{ 112, 144 }`), and deterministic header/loader
generation via `tools/generate_native_abi.py`. RM7a promotes the contract to `native-abi` `1.2`
(decision 10): 5 additive session undo/redo entry points (`58` symbols, `13` structs,
`ArcaAbiLayout` unchanged at `{ 112, 144 }`), and the SwiftUI connector links the static
`CArcaNineFFI.xcframework` instead of a generated `dlopen` loader. Amendment 1 (`2026-12-06`)
promotes the contract to `native-abi` `1.3` (decision 11): strictly additive over `1.2`
(`write: 1.3`, `read: [1.0, 1.1, 1.2, 1.3]`), adding capability bit `8`
(`ARCA_CAP_NATIVE_ABI_V1_3`, `ARCA_CAP_ALL == 0x000001E5u`), 2 stale-transaction subcodes
(`ARCA_SUBCODE_STALE_UNDO_MARK_EVICTED = 3`, `ARCA_SUBCODE_STALE_UNDO_MARK_STALE = 4`),
4 move-only result structs (`17` structs total), and 25 additive entry points (`83` symbols
total, preserving all `58` v1.0–1.2 symbols, all `28` status codes, and `ArcaAbiLayout`
`{ 112, 144 }` byte-for-byte).

Date: 2026-10-15

Decision maker: Repository owner

Supersedes in part: ADR-0011 (Sections 2, 4, and 5 C ABI representation shapes)

## Context

`runtime/crates/collab-ffi` currently exposes a minimal preview C ABI (`native-abi`
`0.0` in `schemas/contract-versions.json`). Pre-connector hardening audits identified
four soundness and portability defects in the `0.0` preview and the C-specific
representation shapes sketched in ADR-0011:

1. **Rust `enum` accepted by value from C (`arca_status_message(status: ArcaStatus)`)**:
   In Rust, an `extern "C"` function parameter typed as a `#[repr(C)] enum` has a
   validity invariant restricted to its declared discriminant set. If a C caller
   passes any integer outside that set, execution triggers immediate Undefined
   Behavior at the call boundary before Rust code can inspect the value.
2. **Architecture-dependent `usize` across the ABI boundary**:
   `ArcaByteBuffer`, `ArcaApplyResult`, `arca_runtime_from_snapshot`,
   `arca_runtime_insert_text`, and `arca_runtime_apply_change` use `usize` for byte
   lengths, scalar offsets, and change counts. This makes struct layouts and integer
   ceilings vary between 32-bit and 64-bit targets and diverges from the fixed-width
   `u64` / `u32` / `u16` types used by the canonical wire and snapshot contracts.
3. **`Copy` buffer owners exposing `Vec` capacity (`ArcaByteBuffer`)**:
   `ArcaByteBuffer { ptr, len, capacity }` derives `Copy` and `Clone` in Rust,
   exposes internal `Vec` allocator capacity to C, and is passed by value to
   `arca_buffer_free(ArcaByteBuffer)`. A C caller that modifies `len` or `capacity`
   causes `Vec::from_raw_parts` to pass corrupted layout parameters to the global
   allocator on free. Passing buffer-owning structs by value also prevents `*_free`
   from zeroing the caller's storage, inviting accidental double-free.
4. **Unsynchronized mutable and shared references from raw handle pointers**:
   `collab-ffi` dereferences `*mut ArcaRuntime` as `&mut DocumentRuntime` and
   `*const ArcaRuntime` as `&DocumentRuntime` without synchronization or panic
   poisoning. Concurrent calls on the same handle from two host threads cause
   immediate Undefined Behavior via aliased mutable references, and an unwinding
   panic leaves the handle usable in an indeterminate state.

In addition, ADR-0012 requires `native-abi` `1.0` to provide explicit ABI version
and capability queries, structured error details for `LimitExceeded`,
`UnsupportedArtifactVersion`, `InvalidSnapshot`, `RevisionMismatch`, and
`ComponentKernelError`, and a generated C header plus a machine-readable
symbol/layout manifest before `FFI0` and `W1.3–W1.8` expose the full semantic surface.

## Decision

### 1. Scope and relationship to ADR-0011 and ADR-0012

This ADR defines the normative **Native C ABI v1 (`1.0`)** contract (`ABI0`).

- It **supersedes** the C representation shapes in ADR-0011 Sections 2, 4, and 5
  (specifically: `ArcaStatus` as a Rust `enum` parameter, `usize` lengths/counts,
  `Copy` value-passed `ArcaByteBuffer` with `capacity`, and unsynchronized raw
  pointer dereferencing).
- It **preserves** ADR-0011's boundary encoding decisions:
  - Section 1: per-command entry points rather than a generic wire command codec;
  - Section 2: `patch-format-v1` deterministic CBOR array bytes;
  - Section 3: `text-anchor-v1` deterministic CBOR array bytes;
  - Section 4: `uint64_t` runtime-scoped transaction handle semantics;
  - Section 6: pull-model patch delivery embedded in mutation results.
- The live Rust exports in `runtime/crates/collab-ffi` remain `native-abi` `0.0`
  (`draft` / `preview`) until `FFI0` lands the implementation, checked-in header
  `runtime/crates/collab-ffi/include/arcanine_ffi.h`, machine-readable manifest
  `schemas/native-abi-v1.json`, and C consumer verification.

### 2. Exact-width scalar and fixed-byte types

`usize`, `isize`, `size_t`, `ptrdiff_t`, `c_int`, `c_long`, Rust `bool`, and Rust
`enum` types are **forbidden** as `extern "C"` parameter types, return types, or
`#[repr(C)]` struct fields in ABI v1 (except `*const c_char` for static
NUL-terminated ASCII diagnostic strings).

Every ABI v1 value uses an explicit fixed-width type:

| Concept | C type | Rust type | Width / Alignment |
|---|---|---|---|
| Status code | `arca_status_t` (`uint32_t`) | `ArcaStatusCode` (`u32`) | 4 bytes, align 4 |
| Boolean flag | `uint8_t` | `u8` (`0` = false, `1` = true) | 1 byte, align 1 |
| Artifact version / state epoch | `uint16_t` | `u16` | 2 bytes, align 2 |
| Enum / tag / subcode / bitmask | `uint32_t` | `u32` | 4 bytes, align 4 |
| Byte length, scalar index, UTF-16 offset, count, actor sequence, revision, transaction handle | `uint64_t` | `u64` | 8 bytes, align 8 |
| 16-byte opaque identifier (`DocumentId`, `ScopeId`, `ActorId`, `TransactionId`, `ComponentId`, `TextId`, `CommentId`, `ProjectionInstance`) | `ArcaId16` (`struct { uint8_t bytes[16]; }`) | `#[repr(C)] pub struct ArcaId16 { pub bytes: [u8; 16] }` | 16 bytes, align 1 |
| 32-byte digest (`ChangeId`, `KernelStateHash`, `SnapshotBlobHash`, `ComponentRegistryHash`) | `ArcaHash32` (`struct { uint8_t bytes[32]; }`) | `#[repr(C)] pub struct ArcaHash32 { pub bytes: [u8; 32] }` | 32 bytes, align 1 |

Validation rules at entry:

- Any `uint8_t` boolean parameter with value `> 1` MUST fail closed with
  `ARCA_STATUS_INVALID_ARGUMENT` (`7`).
- Any `uint64_t` byte length or count converted to host `usize` MUST use
  `usize::try_from`. Overflow on 32-bit targets MUST fail closed with
  `ARCA_STATUS_LIMIT_EXCEEDED` (`15`) for byte/count budgets or
  `ARCA_STATUS_INVALID_RANGE` (`8`) for document/text indices before constructing
  any Rust slice or reserving memory.
- For byte-slice inputs `(const uint8_t *ptr, uint64_t len)`: when `len == 0`,
  `ptr` MAY be `NULL` and maps to `&[]`; when `len > 0`, `ptr == NULL` MUST fail
  closed with `ARCA_STATUS_NULL_POINTER` (`1`).

### 3. Integer status codes and structured error diagnostics (`ArcaErrorDetail`)

> Superseded in part by ADR-0021: status codes `5` and `6` were removed with the
> snapshot replay.

All fallible ABI v1 functions return `arca_status_t` (`uint32_t`). Functions that
format status codes (`arca_status_message(uint32_t status)` and
`arca_status_code_name(uint32_t status)`) accept raw `uint32_t` and return a static,
immutable, NUL-terminated ASCII string (`*const c_char`). Any unrecognized
`uint32_t` value MUST return `"unknown status code"` / `"UnknownStatus"` and MUST
NEVER invoke Undefined Behavior.

Frozen ABI v1 status code table:

| Code | Constant | Meaning / Core mapping |
|---:|---|---|
| `0` | `ARCA_STATUS_OK` | Operation succeeded |
| `1` | `ARCA_STATUS_NULL_POINTER` | Required pointer argument was `NULL` |
| `2` | `ARCA_STATUS_INVALID_ID` | Fixed-width or hex ID failed validation (`CollabError::InvalidIdLength`, `InvalidHexLength`, `InvalidHexCharacter`) |
| `3` | `ARCA_STATUS_INVALID_UTF8` | Input byte slice is not valid UTF-8 (`CollabError::InvalidUtf8`) |
| `4` | `ARCA_STATUS_RUNTIME_ERROR` | Unclassified runtime failure |
| `5` | `ARCA_STATUS_SNAPSHOT_REPLAY_REQUIRED` | Legacy v1 dataset snapshot requires history replay (`CollabError::SnapshotReplayRequired`) |
| `6` | `ARCA_STATUS_SNAPSHOT_HISTORY_INCOMPLETE` | Replay history does not cover snapshot (`CollabError::SnapshotHistoryIncomplete`) |
| `7` | `ARCA_STATUS_INVALID_ARGUMENT` | Invalid ABI argument (boolean `> 1`, unknown profile/tag, or invalid enum selector) |
| `8` | `ARCA_STATUS_INVALID_RANGE` | Out-of-bounds scalar/UTF-16 range or unknown target (`CollabError::InvalidRange`, `UnknownChange`, `UnknownAtom`) |
| `9` | `ARCA_STATUS_INVALID_ANCHOR` | Malformed or unresolvable anchor (`CollabError::InvalidAnchor`) |
| `10` | `ARCA_STATUS_PENDING_DEPENDENCIES` | Operation requires unaccepted causal dependencies (`CollabError::PendingDependencies`) |
| `11` | `ARCA_STATUS_UNSUPPORTED_UNDO` | Change cannot be undone (`CollabError::UnsupportedUndo`, `UndoUnavailable`) |
| `12` | `ARCA_STATUS_STALE_TRANSACTION` | Transaction handle was invalidated by an intervening mutation (`CollabError::StaleTransaction`) |
| `13` | `ARCA_STATUS_UNKNOWN_TRANSACTION` | Transaction handle is unknown or already closed (`CollabError::UnknownTransaction`) |
| `14` | `ARCA_STATUS_EMPTY_TRANSACTION` | Transaction or insert run contains zero operations (`CollabError::EmptyOperations`, `EmptyInsertRun`) |
| `15` | `ARCA_STATUS_LIMIT_EXCEEDED` | Decode or runtime resource budget exceeded (`CollabError::LimitExceeded`) |
| `16` | `ARCA_STATUS_ALLOCATION_FAILED` | Fallible heap reservation failed (`CollabError::AllocationFailed`) |
| `17` | `ARCA_STATUS_UNSUPPORTED_ARTIFACT_VERSION` | Unsupported artifact or ABI version (`CollabError::UnsupportedArtifactVersion`) |
| `18` | `ARCA_STATUS_INVALID_SNAPSHOT` | Snapshot invariant violation (`CollabError::InvalidSnapshot`) |
| `19` | `ARCA_STATUS_CODEC_ERROR` | Non-canonical or malformed CBOR bytes (`CollabError::Codec`) |
| `20` | `ARCA_STATUS_STRUCTURAL_ERROR` | Structural graph, sequence, or schema violation (`CollabError::Structural`, `InvalidActorSequence`, `InvalidOperationIndex`, `ActorFork`) |
| `21` | `ARCA_STATUS_REVISION_MISMATCH` | Indexed projection revision, instance, or resync failure (`CollabError::StaleProjectionRevision`, `ProjectionInstanceMismatch`, `ResyncRequired`) |
| `22` | `ARCA_STATUS_ACTOR_EXHAUSTED` | Actor sequence or runtime revision counter reached `u64::MAX` (`CollabError::ActorSequenceExhausted`, `RevisionExhausted`) |
| `23` | `ARCA_STATUS_COMPONENT_KERNEL_ERROR` | Block kernel registry, envelope, reference, or profile error (`CollabError::ComponentKernel` except placement/tombstone) |
| `24` | `ARCA_STATUS_INVALID_COMPONENT_PLACEMENT` | BlockKernelV2 placement constraint rejected (`CollabError::ComponentKernel(ComponentKernelError::InvalidPlacement)`) |
| `25` | `ARCA_STATUS_COMPONENT_TOMBSTONED` | Mutation targeted a tombstoned component (`CollabError::ComponentKernel(ComponentKernelError::ComponentTombstoned)`) |
| `26` | `ARCA_STATUS_AUTHORING_RECONCILIATION_REQUIRED` | Authoring session requires store recovery before mutation |
| `27` | `ARCA_STATUS_HANDLE_BUSY` | Concurrent call on the same handle rejected by non-blocking executor lock |
| `28` | `ARCA_STATUS_HANDLE_POISONED` | Handle permanently poisoned by a prior panic or fatal invariant failure |
| `255` | `ARCA_STATUS_PANIC` | Unwinding panic caught at the FFI boundary |

To preserve structured error fields across the C boundary without heap allocation,
ABI v1 defines `ArcaErrorDetail` (size 32 bytes, alignment 8):

```c
typedef struct ArcaErrorDetail {
    uint32_t status;          /* arca_status_t */
    uint32_t subcode;         /* LimitKind, ArtifactKind, SnapshotInvariant, or ComponentKernelError tag */
    uint64_t primary_value;   /* actual value, requested version, or expected revision */
    uint64_t secondary_value; /* maximum value, supported version bitmask, or actual revision */
    uint64_t reserved;        /* 0 in ABI 1.0 */
} ArcaErrorDetail;
```

Subcode numbering rules:

- For `ARCA_STATUS_INVALID_RANGE`: `subcode` is `0` (`InvalidRange`), `1`
  (`UnknownChange`), or `2` (`UnknownAtom`).
- For `ARCA_STATUS_UNSUPPORTED_UNDO`: `subcode` is `0` for
  `CollabError::UnsupportedUndo` or `1..=7` for `CollabError::UndoUnavailable { reason }`
  matching `UndoReason` declaration order (`1` = `Available`, `2` = `Disabled`,
  `3` = `InvalidMetadata`, `4` = `UnsupportedOperations`, `5` = `HistoryCompacted`,
  `6` = `UnknownChange`, `7` = `NoVisibleEffect`).
- For `ARCA_STATUS_EMPTY_TRANSACTION`: `subcode` is `0` (`EmptyOperations`) or `1`
  (`EmptyInsertRun`).
- For `ARCA_STATUS_LIMIT_EXCEEDED`: `subcode` is the `LimitKind` tag (`1..=23` in
  declaration order: `1` = `CborInputBytes`, `2` = `CborNestingDepth`,
  `3` = `CborTotalValues`, `4` = `CborArrayEntries`, `5` = `CborMapEntries`,
  `6` = `CborByteStringBytes`, `7` = `CborTextStringBytes`,
  `8` = `CborTotalPayloadBytes`, `9` = `ChangeBytes`, `10` = `OperationsPerChange`,
  `11` = `DirectDependencies`, `12` = `MetadataBytes`, `13` = `InsertRunBytes`,
  `14` = `DeleteIntervals`, `15` = `PendingChanges`, `16` = `PendingBytes`,
  `17` = `DependencyFanout`, `18` = `FrontierHeads`, `19` = `SnapshotBytes`,
  `20` = `LiveComponents`, `21` = `TombstonedComponents`, `22` = `ComponentDefinitions`,
  `23` = `SnapshotValues`; tags `20..=23` are the budgets of ADR-0022 decision 8.5),
  `primary_value` is `actual`, and `secondary_value` is `maximum`.
- For `ARCA_STATUS_ALLOCATION_FAILED`: `subcode` is `0`, `primary_value` is
  `requested`, and `secondary_value` is `0`.
- For `ARCA_STATUS_UNSUPPORTED_ARTIFACT_VERSION`: `subcode` is the `ArtifactKind`
  tag (`1` = `ChangeBody`, `2` = `CanonicalState`, `3` = `SnapshotBlob`,
  `4` = `SyncProtocolFrame`, `5` = `PatchList`, `6` = `TextAnchor`,
  `7` = `NativeAbi`), `primary_value` is the requested version (or
  `(major << 16) | minor` for `NativeAbi`), and `secondary_value` is the bitmask of
  supported versions (where bit `v - 1` indicates version `v`, or
  `(supported_major << 16) | supported_minor` for `NativeAbi`).
- For `ARCA_STATUS_INVALID_SNAPSHOT`: `subcode` is the `SnapshotInvariant` ordinal
  (`1..=13` in declaration order: `1` = `ActorClock` .. `13` = `CanonicalCache`) and
  `primary_value` / `secondary_value` are `0`.
- For `ARCA_STATUS_STRUCTURAL_ERROR`: `subcode` is `0` (`Structural`), `1`
  (`InvalidActorSequence`), `2` (`InvalidOperationIndex`), or `3` (`ActorFork`).
- For `ARCA_STATUS_REVISION_MISMATCH`: `subcode` is `1` (`StaleProjectionRevision`,
  with `primary_value = expected` and `secondary_value = actual`), `2`
  (`ProjectionInstanceMismatch`), or `3..=6` for `CollabError::ResyncRequired { reason }`
  matching `ResyncReason` declaration order (`3` = `DifferentInstance`,
  `4` = `UnsupportedVersion`, `5` = `InvalidBatch`, `6` = `SequenceMismatch`).
- For `ARCA_STATUS_ACTOR_EXHAUSTED`: `subcode` is `1` (`ActorSequenceExhausted`) or
  `2` (`RevisionExhausted`).
- For `CollabError::ComponentKernel(err)`: `subcode` is the `ComponentKernelError`
  discriminant (`1..=12` in declaration order: `1` = `ComponentDefinitionConflict`,
  `2` = `UnsupportedComponentVersion`, `3` = `UnsupportedStateProfile`,
  `4` = `InvalidDefinition`, `5` = `InvalidEnvelope`, `6` = `OwnershipConflict`,
  `7` = `InvalidComponentReference`, `8` = `InvalidPlacement`,
  `9` = `ComponentTombstoned`, `10` = `MigrationUnavailable`,
  `11` = `ProfileMismatch`, `12` = `LimitExceeded`). Variants `8` and `9` return
  dedicated top-level status codes `ARCA_STATUS_INVALID_COMPONENT_PLACEMENT` (`24`,
  `subcode = 8`) and `ARCA_STATUS_COMPONENT_TOMBSTONED` (`25`, `subcode = 9`); all
  other `ComponentKernelError` variants return `ARCA_STATUS_COMPONENT_KERNEL_ERROR`
  (`23`, with `subcode = 12` populating `primary_value = actual` and
  `secondary_value = maximum`).

Every `ArcaRuntime` handle records the `ArcaErrorDetail` of its most recent failed call or
exclusive (`ArcaRuntime *`) operation inside the handle's `last_error` slot (cleared to
`ARCA_STATUS_OK` on every successful exclusive call on that handle, preserved unchanged on
successful shared `const ArcaRuntime *` reader calls, and updated on any lock-holding failure)
and exposes it via
`arca_runtime_last_error(const ArcaRuntime *runtime, ArcaErrorDetail *out_detail)`.
Thread-local storage records the exact `ArcaErrorDetail` of the current thread's most recent
ABI call — including handle-free entry points (`arca_runtime_new`,
`arca_runtime_from_snapshot`, `arca_abi_check_version`, `arca_validate_patch_batch`),
pre-lock rejections (`ARCA_STATUS_NULL_POINTER`, `ARCA_STATUS_HANDLE_BUSY`), and both shared
and exclusive handle operations (reset to `ARCA_STATUS_OK` when that thread's call succeeds)
— queried via `arca_last_thread_error(ArcaErrorDetail *out_detail)`. Hosts that share a
`const ArcaRuntime *` across concurrent reader threads MUST query `arca_last_thread_error`
first after a non-`OK` return so each thread observes its own isolated error detail without
racing on `handle.last_error`.

### 4. Opaque move-only ownership for buffers, results, and handles

#### 4.1 `ArcaByteBuffer`

`ArcaByteBuffer` exposes a read-only byte view `(ptr, len)` paired with an opaque
allocation owner pointer:

```c
typedef struct ArcaBufferOwner ArcaBufferOwner;

typedef struct ArcaByteBuffer {
    const uint8_t *ptr;
    uint64_t len;
    ArcaBufferOwner *owner;
} ArcaByteBuffer;
```

Ownership and safety invariants:

1. **No exposed allocator capacity**: `ArcaBufferOwner` is an opaque heap handle
   owning an exact-sized `Box<[u8]>`. `arca_buffer_free(ArcaByteBuffer *buffer)`
   reclaims memory exclusively through `buffer->owner` and NEVER passes
   caller-modifiable `ptr` or `len` values to `Vec::from_raw_parts` or the global
   allocator.
2. **Move-only in Rust**: `ArcaByteBuffer` and all ABI structs containing an
   `ArcaByteBuffer` (`ArcaCommitResult`, `ArcaSnapshotArtifact`, and future
   patch-carrying result structs) MUST NOT derive `Copy` or `Clone` in Rust.
3. **Pointer-based idempotent teardown**:
   - `void arca_buffer_free(ArcaByteBuffer *buffer)` accepts a nullable mutable
     pointer. If `buffer == NULL`, it is a no-op. If `buffer->owner != NULL`, it
     drops the `ArcaBufferOwner` allocation. In all non-null cases, it zeroes
     `buffer->ptr = NULL`, `buffer->len = 0`, and `buffer->owner = NULL` in place.
     Calling `arca_buffer_free(&buf)` multiple times on the same struct is a
     guaranteed no-op.
   - Compound result destructors (`void arca_commit_result_free(ArcaCommitResult *result)`
     and `void arca_snapshot_artifact_free(ArcaSnapshotArtifact *artifact)`) likewise
     take nullable mutable pointers, free every contained `ArcaByteBuffer`, and zero
     the entire struct in place.
4. **Zero-initialization on failure**:
   Every fallible ABI function that accepts an output struct pointer (`out_result`,
   `out_artifact`, `out_buffer`, `out_runtime`) MUST zero-initialize the pointed-to
   output storage on entry (after verifying the pointer is non-null) before
   executing fallible work. On any non-`OK` return, output pointers are guaranteed to
   contain `NULL` handles and zeroed buffers safe to pass to `*_free`.

#### 4.2 Fixed-width result and artifact structs

```c
typedef struct ArcaCommitResult {
    ArcaHash32 change_id;
    ArcaHash32 state_hash;
    uint16_t patch_format_version; /* 1 for patch-format-v1 */
    uint16_t reserved_u16[3];      /* 0 */
    ArcaByteBuffer outbound_change;
    ArcaByteBuffer patch_list_cbor;
} ArcaCommitResult;

typedef struct ArcaApplyResult {
    uint64_t accepted_changes;
    uint64_t pending_changes;
    ArcaHash32 state_hash;
    uint16_t patch_format_version; /* 1 for patch-format-v1 */
    uint16_t reserved_u16[3];      /* 0 */
    ArcaByteBuffer patch_list_cbor;
} ArcaApplyResult;

typedef struct ArcaSnapshotArtifact {
    uint16_t snapshot_format_version;
    uint16_t canonical_state_epoch;
    uint32_t reserved_u32;         /* 0 */
    ArcaByteBuffer snapshot_blob_bytes;
    ArcaHash32 snapshot_blob_hash;
    ArcaByteBuffer canonical_state_bytes;
    ArcaHash32 kernel_state_hash;
} ArcaSnapshotArtifact;
```

`ArcaApplyResult` gains `void arca_apply_result_free(ArcaApplyResult *result)` to
free `patch_list_cbor` idempotently.

#### 4.3 Opaque runtime handles and teardown

`ArcaRuntime` is an opaque type (`typedef struct ArcaRuntime ArcaRuntime;`).

- Creation writes a fresh heap-allocated handle to `*out_runtime`.
- `arca_status_t arca_runtime_destroy(ArcaRuntime **inout_runtime)` validates that
  `inout_runtime != NULL`. If `*inout_runtime == NULL`, it returns `ARCA_STATUS_OK`.
  If another thread is currently executing a call on `*inout_runtime` (the
  non-blocking executor lock is held), `arca_runtime_destroy` MUST NOT free or
  alias the handle; it returns `ARCA_STATUS_HANDLE_BUSY` (`27`) and leaves
  `*inout_runtime` intact. When exclusive access is acquired, it drops the
  handle and writes `*inout_runtime = NULL`.
- Destruction requires caller quiescence (amended in place under ADR-0021,
  RM2): when calling `arca_runtime_destroy` or `arca_runtime_free`, the caller
  MUST guarantee that no other thread is executing, or will start, any call
  on that handle. No lock stored inside the handle can make concurrent
  destruction safe, because a thread that already holds the pointer may
  dereference it after it is freed. `ARCA_STATUS_HANDLE_BUSY` from
  `arca_runtime_destroy` is a best-effort report of a call observed in
  flight, not an exclusion guarantee.
- `void arca_runtime_free(ArcaRuntime *runtime)` is retained as a convenience
  wrapper for single-threaded teardown when the caller has already ended all
  concurrent borrows.

### 5. Executor serialization, threading, and poisoning

1. **Cross-handle concurrency**:
   Distinct `ArcaRuntime *` handles are completely independent (`Send + Sync` at the
   handle wrapper boundary) and MAY be used concurrently on arbitrary OS threads.
2. **Single-handle executor concurrency (`RwLock` shared reads, exclusive writes, `ARCA_STATUS_HANDLE_BUSY`)**:
   Each `ArcaRuntime` handle owns a non-blocking `RwLock<DocumentRuntime>` paired with
   an `AtomicBool` (`poisoned`) and a `Mutex<ArcaErrorDetail>` (`last_error`). ABI v1.1
   never creates unsynchronized `&DocumentRuntime` or `&mut DocumentRuntime` references
   from a raw pointer:
   - Read-only `const ArcaRuntime *` entry points (`arca_runtime_read`,
     `arca_runtime_visible_text`, `arca_runtime_snapshot`,
     `arca_runtime_projection_cursor`, `arca_runtime_projection_snapshot`,
     `arca_runtime_document_id`, `arca_runtime_scope_id`, `arca_runtime_actor_id`,
     `arca_runtime_state_hash`, `arca_runtime_anchor_at`, `arca_runtime_resolve_anchor`,
     `arca_runtime_resolve_comment_range`, `arca_runtime_text_block_order`,
     `arca_runtime_table_projection`, `arca_runtime_chart_projection`,
     `arca_runtime_official_registry_sha256`, `arca_runtime_state_profiles`,
     `arca_runtime_registry_keys`, and `arca_runtime_last_error`) acquire `try_read()` so
     concurrent readers on the same handle execute in parallel without returning
     `ARCA_STATUS_HANDLE_BUSY`. Successful shared reads reset the calling thread's
     `arca_last_thread_error` to `ARCA_STATUS_OK` while preserving `handle.last_error`
     unchanged; failed shared reads record the `ArcaErrorDetail` in both
     `handle.last_error` and the calling thread's `arca_last_thread_error` so concurrent
     readers remain isolated from one another's outcomes.
   - Mutating `ArcaRuntime *` entry points and `arca_runtime_destroy` acquire
     `try_write()`. Any read-vs-write, write-vs-write, or destroy-vs-in-flight contention
     fails closed immediately with `ARCA_STATUS_HANDLE_BUSY` (`27`) without blocking,
     deadlocking, freeing an active handle, or mutating the busy handle's `last_error`
     slot; the contending thread records `ARCA_STATUS_HANDLE_BUSY` only in its own
     thread-local `arca_last_thread_error` slot.
3. **Unwind safety and handle poisoning (`ARCA_STATUS_HANDLE_POISONED`)**:
   - Every `extern "C"` function catches Rust panics via `std::panic::catch_unwind`.
     Unwinding across the C ABI boundary is forbidden.
   - Each handle stores its `poisoned` flag in an `AtomicBool` (`Ordering::Release` on
     write, `Ordering::Acquire` on read) alongside the executor lock. If a panic is
     caught while holding an `ArcaRuntime` execution guard, the handle sets
     `poisoned = true`, records `ARCA_STATUS_PANIC` (`255`) in the handle's
     `last_error` slot before releasing the guard, and returns `ARCA_STATUS_PANIC`
     (`255`).
   - Once poisoned, any subsequent operational call on that handle (`insert_text`,
     `apply_change`, `snapshot`, `visible_text`, transaction calls, etc.) MUST fail
     closed immediately with `ARCA_STATUS_HANDLE_POISONED` (`28`) without accessing
     the inner `DocumentRuntime`.
   - `arca_runtime_is_poisoned(const ArcaRuntime *runtime, uint8_t *out_poisoned)`
     reads the `AtomicBool` directly without acquiring the executor lock (so it never
     contends), and `arca_runtime_last_error`, `arca_runtime_destroy`, and
     `arca_runtime_free` remain valid on a poisoned handle so the host can inspect
     the failure and reclaim memory cleanly.
   - Ordinary semantic, validation, limit, or allocation errors roll back cleanly
     inside `DocumentRuntime` and MUST NOT poison the handle.

### 6. ABI versioning, runtime profiles, and capability discovery

> Superseded in part by ADR-0021: the runtime-profile selectors and block-kernel
> flags were removed; defaults and masks name only the single current versions.

ABI v1 provides compile-time constants and runtime query functions for version and
capability negotiation:

```c
#define ARCA_ABI_VERSION_MAJOR 1u
#define ARCA_ABI_VERSION_MINOR 0u

typedef struct ArcaAbiVersion {
    uint16_t major;
    uint16_t minor;
} ArcaAbiVersion;

typedef struct ArcaAbiCapabilities {
    ArcaAbiVersion abi_version;               /* { 1, 0 } */
    uint16_t default_change_body_version;     /* 1 */
    uint16_t default_canonical_state_epoch;   /* 2 */
    uint16_t default_snapshot_format_version; /* 2 */
    uint16_t default_protocol_version;        /* 2 */
    uint16_t patch_format_version;            /* 1 */
    uint16_t text_anchor_version;             /* 1 */
    uint32_t supported_change_body_mask;      /* bit (v - 1): 0x03 for v1..=v2 */
    uint32_t supported_state_epoch_mask;      /* bit (v - 1): 0x0f for epochs 1..=4 */
    uint32_t supported_snapshot_version_mask; /* bit (v - 1): 0x0f for v1..=v4 */
    uint32_t supported_protocol_version_mask; /* bit (v - 1): 0x0f for v1..=v4 */
    uint32_t capability_flags;                /* ARCA_CAP_* bitmask */
    uint32_t reserved;                        /* 0 */
} ArcaAbiCapabilities;
```

Frozen capability bitmask flags (`capability_flags`):

- `ARCA_CAP_CAUSAL_DATASET_REGISTERS = (1u << 0)` (`0x00000001`)
- `ARCA_CAP_DURABLE_AUTHORING_SESSIONS = (1u << 1)` (`0x00000002`)
- `ARCA_CAP_PROJECTION_REVISIONS_V1 = (1u << 2)` (`0x00000004`)
- `ARCA_CAP_BLOCK_KERNEL_V1 = (1u << 3)` (`0x00000008`)
- `ARCA_CAP_BLOCK_KERNEL_V2 = (1u << 4)` (`0x00000010`)
- `ARCA_CAP_COMPONENT_REGISTRY_ATTESTATION = (1u << 5)` (`0x00000020`)
- `ARCA_CAP_GENERIC_HOST_COMMANDS = (1u << 6)` (`0x00000040`): the library executes generic host
  commands (`arca_runtime_transact_host_command`, `arca_runtime_execute_host_command`) and
  reads the registry keys (`arca_runtime_registry_keys`) and the executed state profiles
  (`arca_runtime_state_profiles`)
- `ARCA_CAP_GENERIC_READS = (1u << 7)` (`0x00000080`): the library answers read queries (`arca_runtime_read`); `ARCA_CAP_ALL` is `0x000000E7`

Frozen runtime profile selectors (`uint32_t runtime_profile`):

- `ARCA_RUNTIME_PROFILE_LEGACY_DEFAULT = 1` (`change-body@1`, `canonical-state@2`, `snapshot-blob@2`)
- `ARCA_RUNTIME_PROFILE_BLOCK_KERNEL_V1 = 2` (`change-body@1`, `canonical-state@3`, `snapshot-blob@3`)
- `ARCA_RUNTIME_PROFILE_BLOCK_KERNEL_V2 = 3` (`change-body@2`, `canonical-state@4`, `snapshot-blob@4`)

Version and capability functions:

- `ArcaAbiVersion arca_abi_version(void)`: returns `{ 1, 0 }`.
- `arca_status_t arca_abi_check_version(uint16_t expected_major, uint16_t minimum_minor, ArcaAbiVersion *out_actual)`:
  writes `{ 1, 0 }` to `*out_actual` (if non-null) and returns `ARCA_STATUS_OK` iff
  `expected_major == 1 && 0 >= minimum_minor`; otherwise records an
  `UnsupportedArtifactVersion` (`ArtifactKind::NativeAbi`) thread error and returns
  `ARCA_STATUS_UNSUPPORTED_ARTIFACT_VERSION` (`17`).
- `arca_status_t arca_abi_capabilities(ArcaAbiCapabilities *out_capabilities)`:
  populates `*out_capabilities` with the library's supported artifact masks and
  `ARCA_CAP_*` flags.
- `arca_status_t arca_abi_layout(ArcaAbiLayout *out_layout)` (RM4.5 review fix F2): writes
  `{ command_size, commit_result_size }` (two `uint32_t`, 8 bytes), the `sizeof` of `ArcaCommand`
  and `ArcaCommitResult` as the library built them, and returns `ARCA_STATUS_NULL_POINTER` for a
  null pointer. These are the two host-allocated structs whose layout changed in RM4.5
  (`ArcaCommand` 152 to 128 to 112 bytes, `ArcaCommitResult` 120 to 144 bytes; `ArcaDatasetField`
  was removed). Layout changes before the first release are amended in place (ADR-0021
  decision 5), and this record is the guard: a host verifies both sizes against the structs of the
  header that it compiled before its first call and fails with a typed version or layout error
  that names both sizes when they differ, instead of reading a struct with a stale stride (the
  stale Clang module cache of RM4.5 R5). A library that lacks the symbol is a stale library and is
  named as one by the loader.

### 7. Generated C header and symbol/layout manifest gates (`FFI0` handoff)

> Superseded in part by ADR-0021: the superseded ABI `0.0` registry entry was
> removed.

`FFI0` (`Safe C FFI Foundation & C Consumer`) MUST implement this contract and
enforce two mechanical drift gates in CI and conformance tests:

1. **Checked-in C header** (`runtime/crates/collab-ffi/include/arcanine_ffi.h`):
   valid under both `-std=c11 -Wall -Wextra -Werror -Wpedantic` and `-std=c++17`,
   verified against the live Rust exports by compiling and running a real C consumer
   test target.
2. **Machine-readable symbol and layout manifest** (`schemas/native-abi-v1.json`):
   asserted by Rust layout tests (`size_of`, `align_of`, `offset_of!`) and C
   `_Static_assert` checks for every ABI v1 struct, field offset, constant, and
   exported symbol.

With `FFI0` landing these artifacts and C11/C++17 consumer checks,
`schemas/contract-versions.json` promotes `native-abi` version `"1.0"` to the active
`write`/`read` version with `"lifecycle": "accepted"` and `"exposure": "stable"`,
while marking `"0.0"` as `"lifecycle": "superseded"` and `"exposure": "historical"`.

### 8. Generic write surface, created identities, state profiles, and registry keys (RM4.5 R4 and R5)

Amended in place under ADR-0021 decision 5. RM4.5 R5 removed the typed entry points and
`ArcaCommand` kinds for a block, a dataset, a cell, and a view
(`arca_runtime_create_text_block`, `arca_runtime_create_dataset`,
`arca_runtime_set_dataset_cell`, `arca_runtime_create_table_view`,
`arca_runtime_create_chart_view`, and kinds 6 to 10); `ArcaCommand` is 128 bytes and carries
the five text commands (kinds 1 to 5) only, and `ArcaDatasetField` is gone. ABI `1.0` carries
the generic write surface of ADR-0022 decision 5:

- **Host commands.** A write is canonical CBOR in the closed `host-command` grammar of
  `schemas/wire-protocol.cddl`. Tags 1 to 13 are the step commands (InsertText, DeleteText,
  SetMark, ClearMark, CreateComment, CreateComponent, SetField, AppendRegistryDefinitions,
  AttachComponent, MoveComponent, DetachComponent, TombstoneComponent, RestoreComponent), tag 15
  is the step command CreateRootText (operation 36, ADR-0022 decision 2.3; tag 14 keeps the
  batch, so no existing tag moved), tag 16 is the step command InsertInline (operation 35,
  ADR-0024 decision 1), tags 17 and 18 are the step commands AppendComment and SetCommentStatus
  (operations 81 and 82, ADR-0024 decision 5), and tag 14 is an atomic batch of step commands
  (never nested, never a step). A host command
  names existing identities only. The grammar and its tag table are registered under
  `native-abi` `1.0` in `schemas/contract-versions.json` (`host_command`), and the golden
  vectors are `tests/conformance/vectors/host-command-goldens.json`, produced by the
  regeneration command and verified by the independent oracle.
- **`arca_runtime_transact_host_command(runtime, undoable, command_cbor_ptr,
  command_cbor_len, out_result)`** runs one host command as one atomic transaction: a step
  as a one-command change, a batch as one change. It follows the executor rules of
  section 5 and the zero-initialization rule of section 4.
- **`arca_runtime_execute_host_command(runtime, tx_handle, command_cbor_ptr,
  command_cbor_len, out_patch_list_cbor, out_created_cbor)`** runs one step command inside
  the open transaction `tx_handle` and returns the provisional patch list and the identities
  that the step created. A host names an identity that its own transaction created from this
  result (ADR-0022 rule I4), so the step form exists beside the one-shot form. A batch is
  refused.
- **Created identities.** `ArcaCommitResult` gains `created_cbor` (an `ArcaByteBuffer` at
  offset 120, size 144): a canonical `created-identities` list, `[* [kind, id16]]` in
  creation order with kind 0 for a component, 1 for an owned text, 2 for a comment thread, and
  3 for a root text (ADR-0022 decision 2.3). It is always present (the empty list is the single byte `0x80`), every
  commit-returning entry point fills it, and `arca_commit_result_free` releases it.
- **State profiles.** `arca_runtime_state_profiles(runtime, out_profiles_cbor)` returns the
  state profiles that this build executes as a canonical `state-profile-id-set` (a sorted
  array of text identifiers), the set that the sync Hello frames advertise (ADR-0022
  decision 7, rule H1).
- **Reads.** `arca_runtime_read(runtime, query_ptr, query_len, out_view_cbor)` answers one canonical
  CBOR read query (`read-query`, wire-protocol.cddl) with the canonical CBOR of the view that it
  names: a component view (definition, lifecycle and placement, fields, slots), the ordered
  children of a target, a text view (visible text, mark ranges, inline atoms, in Unicode scalar
  values), the comment identities, a comment view (range, status, messages in display order),
  the root texts, a reference-resolution view (`resolve-reference`, query tag 7), or the full
  effective component registry (`effective-registry`, query tag 8). A view is a function of the
  canonical state, so two runtimes with the same state hash return the same bytes, and a read
  changes nothing. A query outside the grammar and a query for an identity that the state does not
  hold are refused with the status of their class, and the output stays empty. A query for an
  identity that the state does not hold is `ARCA_STATUS_INVALID_RANGE`, and a query outside the
  grammar is `ARCA_STATUS_STRUCTURAL_ERROR`. The entry acquires a shared `try_read()` guard on the
  handle lock (section 5.2), so concurrent read-only calls on the same handle execute in parallel
  without contention while any concurrent write or destroy returns `ARCA_STATUS_HANDLE_BUSY`, and a
  read made while a transaction is open on the handle returns the committed state, without the
  uncommitted steps. `ARCA_CAP_GENERIC_READS` advertises the entry.
- **Status mapping.** Input above the 1 MiB change limit is `ARCA_STATUS_LIMIT_EXCEEDED`
  with subcode `ARCA_SUBCODE_LIMIT_CBOR_INPUT_BYTES`; bytes that are not one definite
  canonical CBOR item are `ARCA_STATUS_CODEC_ERROR`; a violation of the grammar (an unknown
  tag, a wrong arity, a value outside its rule, a batch given as a step) is
  `ARCA_STATUS_STRUCTURAL_ERROR`; a runtime refusal keeps the status of the typed entry point
  for the same refusal (for example `ARCA_STATUS_INVALID_RANGE`). A null command pointer with
  a length above zero is `ARCA_STATUS_NULL_POINTER`.
- **Registry keys.** `arca_runtime_registry_keys(runtime, out_keys_cbor)` returns the keys of
  the registry of the runtime as a canonical `registry-keys` list,
  `[* [definition-hash, type_id, schema_version]]` sorted by hash. `CreateComponent` pins a
  definition by hash (ADR-0022 rule R-c), so a host library resolves `type_id@schema_version`
  to a hash from this list. A key that names more than one hash is a conflict (rule R-e): the
  library raises a typed `DefinitionKeyConflict` and never pins a hash from a key alone, and
  the runtime never pins a hash from a key. For the full manifest payloads sorted by hash, read
  query 8 of `arca_runtime_read` returns `effective-registry-view`.
- **Comment creation.** The host passes no comment identifier, because the runtime derives the
  thread identity (ADR-0022 decision 2.1) and reports it in `created_cbor`. The signature is
  `arca_runtime_create_text_comment(runtime, text_id, start_scalar, end_scalar, body_utf8_ptr,
  body_utf8_len, created_by_utf8_ptr, created_by_utf8_len, quoted_context_utf8_ptr,
  quoted_context_utf8_len, out_result)`. `ArcaCommand` kind 5 carries the same fields and names its
  text in `primary_id` like kinds 1 to 4, so no kind reads a second identifier and `ArcaCommand`
  has no `secondary_id` (112 bytes: `kind` 0, `tag_u32` 4, `reserved_u32` 8, `primary_id` 12,
  `start_index` 32, `end_index` 40, `str1` 48, `str2` 64, `str3` 80, `bytes` 96, each pointer
  followed by its length).
- **Capability.** `ARCA_CAP_GENERIC_HOST_COMMANDS` (section 6) is set when the host command
  entry points, the registry keys, and the state profiles are present, so a connector detects
  the generic surface from `arca_abi_capabilities` instead of probing symbols.

### 9. Native C ABI v1.1: honest capabilities, identity accessors, batch apply, R0 projection surface, and deterministic generator (RM6b)

`RM6b` promotes `native-abi` to `1.1` (`ARCA_ABI_VERSION_MAJOR == 1`,
`ARCA_ABI_VERSION_MINOR == 1` in `schemas/contract-versions.json` and
`schemas/native-abi-v1.json`) with strictly additive C ABI extensions while keeping
`ArcaAbiLayout` at `{ command_size: 112, commit_result_size: 144 }`:

- **Minor-version negotiation:** `arca_abi_version()` returns `{ 1, 1 }`.
  `arca_abi_check_version(expected_major, minimum_minor, out_actual)` writes `{ 1, 1 }` to
  `*out_actual` and returns `ARCA_STATUS_OK` when `expected_major == 1 && minimum_minor <= 1`
  (accepting both `1.0` and `1.1` callers), and fails closed with
  `ARCA_STATUS_UNSUPPORTED_ARTIFACT_VERSION` (`subcode = ARCA_SUBCODE_ARTIFACT_NATIVE_ABI`,
  `primary_value = (expected_major << 16) | minimum_minor`,
  `secondary_value = (1 << 16) | 1`) otherwise.
- **Honest capability flags (`AB5`):** `ARCA_CAP_DURABLE_AUTHORING_SESSIONS` (`1u << 1`) is
  removed because durable authoring candidate handles are Rust-only. Every advertised flag in
  `ARCA_CAP_ALL` (`0x000000E5u` = `ARCA_CAP_CAUSAL_DATASET_REGISTERS |
  ARCA_CAP_PROJECTION_REVISIONS_V1 | ARCA_CAP_COMPONENT_REGISTRY_ATTESTATION |
  ARCA_CAP_GENERIC_HOST_COMMANDS | ARCA_CAP_GENERIC_READS`) is backed by live exported C ABI
  symbols.
- **Exact-width structs & constants (`13` structs total):**
  - `ArcaByteSlice` (`size = 16`, `align = 8` on 64-bit, copyable `true`):
    `{ const uint8_t *ptr; uint64_t len; }`. Follows the section 2 slice rule (`len == 0`
    allows `ptr == NULL`; `len > 0 && ptr == NULL` fails closed with
    `ARCA_STATUS_NULL_POINTER` before reading memory or mutating state).
  - `ArcaProjectionCursor` (`size = 24`, `align = 8`, copyable `true`):
    `{ ArcaId16 instance_id; uint64_t revision; }`.
  - Constants: `ARCA_PATCH_BATCH_VERSION_V1 = 1u` (`uint16_t`),
    `ARCA_BATCH_DISPOSITION_IGNORED_OLD = 0u` (`uint8_t`), and
    `ARCA_BATCH_DISPOSITION_APPLY = 1u` (`uint8_t`).
- **9 new exported symbols (`44 + 9 = 53` symbols total):**
  1. `arca_runtime_document_id(const ArcaRuntime *runtime, ArcaId16 *out_document_id)` (shared lock).
  2. `arca_runtime_scope_id(const ArcaRuntime *runtime, ArcaId16 *out_scope_id)` (shared lock).
  3. `arca_runtime_actor_id(const ArcaRuntime *runtime, ArcaId16 *out_actor_id)` (shared lock).
  4. `arca_runtime_apply_changes(ArcaRuntime *runtime, const ArcaByteSlice *changes_ptr, uint64_t changes_len, ArcaApplyResult *out_result)` (exclusive lock; atomic batch apply via `DocumentRuntime::apply_changes`).
  5. `arca_runtime_projection_cursor(const ArcaRuntime *runtime, ArcaProjectionCursor *out_cursor)` (shared lock).
  6. `arca_runtime_projection_snapshot(const ArcaRuntime *runtime, ArcaProjectionCursor *out_cursor, ArcaSnapshotArtifact *out_artifact)` (shared lock; atomically reads cursor + snapshot under one read guard for ADR-0015 resynchronization).
  7. `arca_runtime_transact_projected_host_command(ArcaRuntime *runtime, ArcaProjectionCursor expected_cursor, uint8_t undoable, const uint8_t *command_cbor_ptr, uint64_t command_cbor_len, ArcaCommitResult *out_result, ArcaByteBuffer *out_patch_batch_cbor)` (exclusive lock; verifies `expected_cursor` returning `ARCA_STATUS_REVISION_MISMATCH` with `ARCA_SUBCODE_REVISION_PROJECTION_INSTANCE_MISMATCH` or `ARCA_SUBCODE_REVISION_STALE_PROJECTION_REVISION`, commits atomically, and emits both `ArcaCommitResult` and canonical `projection-patch-batch` v1 CBOR).
  8. `arca_runtime_apply_changes_projected(ArcaRuntime *runtime, const ArcaByteSlice *changes_ptr, uint64_t changes_len, ArcaApplyResult *out_result, ArcaByteBuffer *out_patch_batch_cbor)` (exclusive lock; atomic batch apply advancing `projection.revision` at most once and emitting both `ArcaApplyResult` and canonical `projection-patch-batch` v1 CBOR).
  9. `arca_validate_patch_batch(ArcaProjectionCursor current_cursor, const uint8_t *patch_batch_cbor_ptr, uint64_t patch_batch_cbor_len, ArcaProjectionCursor *out_next_cursor, uint8_t *out_disposition)` (handle-free classifier delegating to `ProjectionCursor::classify_cbor`).
- **Single-source deterministic generator (`AB8`, `RP0`):**
  `schemas/native-abi-v1.json` carries machine-readable `constants` and `subcodes` verified
  1-to-1 against Rust `const` values in `collab-ffi`. `tools/generate_native_abi.py`
  deterministically emits `runtime/crates/collab-ffi/include/arcanine_ffi.h` and its
  byte-identical connector copy, and `tools/validate_repo.py` enforces `--check` so hand-edited
  drift fails immediately. (RM7a moved the connector copy to
  `connectors/swiftui/include/arcanine_ffi.h` and removed the generated Swift loader; see
  decision 10.)

### 10. Native C ABI v1.2: session undo/redo and the static Apple library (RM7a)

`RM7a` promotes `native-abi` to `1.2` (`ARCA_ABI_VERSION_MINOR == 2`) with strictly additive
entry points; every struct layout, status code, subcode, and capability flag of `1.1` is
unchanged (`ARCA_CAP_ALL == 0x000000E5u`, `ArcaAbiLayout` `{ 112, 144 }`, `13` structs).

- **Minor-version negotiation:** `arca_abi_version()` returns `{ 1, 2 }`.
  `arca_abi_check_version(1, m, out_actual)` returns `ARCA_STATUS_OK` for `m` in `0..=2`
  (hosts built against `1.0`, `1.1`, and `1.2`) and fails closed with
  `ARCA_STATUS_UNSUPPORTED_ARTIFACT_VERSION` (`subcode = ARCA_SUBCODE_ARTIFACT_NATIVE_ABI`,
  `primary_value = (expected_major << 16) | minimum_minor`, `secondary_value = (1 << 16) | 2`)
  for `m >= 3` or any other major. `schemas/contract-versions.json` registers `write` `1.2`,
  `read` `1.0`, `1.1`, and `1.2`, and the `session-undo-redo` capability.
- **5 new exported symbols (`53 + 5 = 58` symbols total)** exposing the `DocumentRuntime` session
  undo stack (RM4.12):
  1. `arca_runtime_can_undo(const ArcaRuntime *runtime, uint8_t *out_can_undo)` (shared lock;
     writes `0` or `1`).
  2. `arca_runtime_can_redo(const ArcaRuntime *runtime, uint8_t *out_can_redo)` (shared lock;
     writes `0` or `1`).
  3. `arca_runtime_close_undo_group(ArcaRuntime *runtime)` (exclusive lock): the next local
     undoable transaction starts a new undo entry; hosts call it after a typing pause or before
     a non-typing command.
  4. `arca_runtime_undo(ArcaRuntime *runtime, uint8_t *out_performed, ArcaCommitResult *out_result)`
     (exclusive lock): both output pointers are checked (`ARCA_STATUS_NULL_POINTER`) and
     zero-initialized before the lock is taken, so an invalid call never pops an entry. On an
     empty stack `*out_performed = 0` and `*out_result` stays zeroed (null buffer owners).
     Otherwise the newest entry is replayed as one local change, `*out_performed = 1`, and
     `*out_result` is filled exactly as by `arca_runtime_transact`.
  5. `arca_runtime_redo(ArcaRuntime *runtime, uint8_t *out_performed, ArcaCommitResult *out_result)`
     with the same contract for the redo stack.
- **WASM parity:** `collab-wasm` reports `AbiLayout.minor == 2`, accepts
  `checkAbiVersion(1, 0..=2)`, and exposes `canUndo()`, `canRedo()`, `closeUndoGroup()`,
  `undo()`, and `redo()` (the last two return `undefined` when the stack is empty).
- **Static Apple library:** `tools/build_apple_xcframework.py` builds `libcollab_ffi.a` for
  `aarch64-apple-darwin` (`MACOSX_DEPLOYMENT_TARGET=26.0`), `aarch64-apple-ios`, and
  `aarch64-apple-ios-sim` (`IPHONEOS_DEPLOYMENT_TARGET=26.0`) and packages them with
  `connectors/swiftui/include/{arcanine_ffi.h,module.modulemap}` into the ignored
  `connectors/swiftui/build/CArcaNineFFI.xcframework`, which the Swift package consumes as a
  `.binaryTarget`. The generated `dlopen` loader (`loader.c`, `arca_loader_generated.inc`) and
  the `ARCANINE_FFI_LIB_PATH` lookup are removed; the connector verifies
  `arca_abi_check_version(1, 2)` and `arca_abi_layout` on first use.

### 11. Amendment 1 — Native C ABI v1.3: deferred hashing, chunked commits, undo marks, budget telemetry, `SuccessorIdMap`, sanitized diagnostics, and structural privileges (`2026-12-06`)

Amendment 1 promotes `native-abi` to `1.3` (`ARCA_ABI_VERSION_MAJOR == 1`,
`ARCA_ABI_VERSION_MINOR == 3`) as a strictly additive minor extension over `1.2`
(`write: { major: 1, minor: 3 }`, `read: [1.0, 1.1, 1.2, 1.3]` in
`schemas/contract-versions.json`). Every v1.0–1.2 symbol (`58` functions), every status code
(`28` codes), and every existing struct layout (`13` structs, `ArcaAbiLayout { 112, 144 }`)
remains 100% binary-compatible and unchanged byte-for-byte.

- **Minor-version negotiation:** `arca_abi_version()` returns `{ 1, 3 }`.
  `arca_abi_check_version(1, m, out_actual)` writes `{ 1, 3 }` to `*out_actual` and returns
  `ARCA_STATUS_OK` for `m` in `0..=3` (accepting `1.0`, `1.1`, `1.2`, and `1.3` hosts) and fails
  closed with `ARCA_STATUS_UNSUPPORTED_ARTIFACT_VERSION` (`subcode = ARCA_SUBCODE_ARTIFACT_NATIVE_ABI`,
  `primary_value = (expected_major << 16) | minimum_minor`,
  `secondary_value = (1 << 16) | 3`) for `m >= 4` or any other major.
- **Capability flag (`6` flags total, `ARCA_CAP_ALL == 0x000001E5u`):**
  - `ARCA_CAP_NATIVE_ABI_V1_3 = (1u << 8)` (`mask = 256`, `0x00000100`): signals the presence of
    all 25 v1.3 additive entry points below (deferred-hash commit/apply/undo/redo, chunked
    commits, atomic single and chunked subtree tombstoning, budget telemetry and exact budget
    measurement, session `principal_id` attribution, `SuccessorIdMap` seeding, monotonic
    `UndoMark`/stack depths, sanitized `last_error_message`, and structural authoring privileges).
- **Structured error subcodes & refusal diagnostics (`ADR-0029` Item 10):**
  - Two additive subcodes under `ARCA_STATUS_STALE_TRANSACTION (12)`:
    - `ARCA_SUBCODE_STALE_UNDO_MARK_EVICTED = 3` (`CollabError::UndoMarkEvicted`: target mark was
      evicted by the 1,000-entry undo ring buffer cap);
    - `ARCA_SUBCODE_STALE_UNDO_MARK_STALE = 4` (`CollabError::UndoMarkStale`: target `mark_id > 0`
      is no longer present on the undo stack).
  - Every exclusive `ArcaRuntime *` entry point clears `DocumentRuntime::last_error_detail` on
    entry (before argument validation or CBOR decoding) so a subsequent failure never leaks a
    stale refusal message or `primary_value` from an earlier failure.
  - On `CollabError::ComponentKernel(ComponentKernelError::InvalidPlacement)` (and other
    runtime-enriched refusals), `ArcaErrorDetail.primary_value` is populated with the 1-based
    `PlacementConflictReason` (`1..=6`, where `6 = DuplicateSiblingKey`) when otherwise zero,
    matching `collab-wasm`.
- **4 new move-only exact-width structs (`13 + 4 = 17` structs total, 64-bit reference layout):**
  1. `ArcaDeferredCommitResult` (`size = 112`, `align = 8`, `copyable = false`): identical to
     `ArcaCommitResult` except it omits `ArcaHash32 state_hash` (zero canonical hashing):
     `change_id` (`0`, 32 B), `patch_format_version` (`32`, 2 B), `reserved_u16[3]` (`34`, 6 B),
     `outbound_change` (`40`, 24 B), `patch_list_cbor` (`64`, 24 B), `created_cbor` (`88`, 24 B).
  2. `ArcaDeferredApplyResult` (`size = 48`, `align = 8`, `copyable = false`): identical to
     `ArcaApplyResult` except it omits `ArcaHash32 state_hash` (zero canonical hashing):
     `accepted_changes` (`0`, 8 B), `pending_changes` (`8`, 8 B), `patch_format_version`
     (`16`, 2 B), `reserved_u16[3]` (`18`, 6 B), `patch_list_cbor` (`24`, 24 B).
  3. `ArcaChunkedCommitResult` (`size = 152`, `align = 8`, `copyable = false`):
     `group_id` (`ArcaId16`, `0`, 16 B), `change_ids_cbor` (`ArcaByteBuffer`, `16`, 24 B,
     canonical CBOR `[* bstr .size 32]`), `changes_cbor` (`ArcaByteBuffer`, `40`, 24 B,
     canonical CBOR `[* bstr]`), `created_cbor` (`ArcaByteBuffer`, `64`, 24 B, canonical
     `created-identities`), `patches_cbor` (`ArcaByteBuffer`, `88`, 24 B, canonical
     `patch-list` v1), `patch_format_version` (`uint16_t`, `112`, 2 B), `has_state_hash`
     (`uint8_t`, `114`, 1 B; `0` on deferred-hash paths), `_reserved[5]` (`uint8_t[5]`, `115`,
     5 B; zeroed), `state_hash` (`ArcaHash32`, `120`, 32 B; zeroed when `has_state_hash == 0`).
  4. `ArcaUndoToMarkResult` (`size = 136`, `align = 8`, `copyable = false`):
     `mark_id` (`uint64_t`, `0`, 8 B), `undo_depth` (`uint64_t`, `8`, 8 B), `redo_depth`
     (`uint64_t`, `16`, 8 B), `change_ids_cbor` (`ArcaByteBuffer`, `24`, 24 B, canonical CBOR
     `[* bstr .size 32]`), `changes_cbor` (`ArcaByteBuffer`, `48`, 24 B, canonical CBOR
     `[* bstr]`), `patches_cbor` (`ArcaByteBuffer`, `72`, 24 B, canonical `patch-list` v1),
     `patch_format_version` (`uint16_t`, `96`, 2 B), `can_undo` (`uint8_t`, `98`, 1 B),
     `can_redo` (`uint8_t`, `99`, 1 B), `has_state_hash` (`uint8_t`, `100`, 1 B; `0` on
     deferred-hash paths), `_reserved[3]` (`uint8_t[3]`, `101`, 3 B; zeroed), `state_hash`
     (`ArcaHash32`, `104`, 32 B; zeroed when `has_state_hash == 0`).
- **25 new exported symbols (`58 + 25 = 83` symbols total):**
  1. `arca_runtime_set_authoring_privileges(ArcaRuntime *runtime, uint8_t structural)` (exclusive
     lock; validates boolean `0`/`1`, sets session structural privilege per ADR-0027).
  2. `arca_runtime_has_structural_privilege(const ArcaRuntime *runtime, uint8_t *out_structural)`
     (shared lock; writes `0` or `1`).
  3. `arca_runtime_last_error_message(const ArcaRuntime *runtime, ArcaByteBuffer *out_utf8)`
     (shared lock; copies the sanitized `key=value;` UTF-8 refusal message of the most recent
     failed local mutation, or writes an empty zeroed buffer when none is set).
  4. `arca_runtime_budget_report(const ArcaRuntime *runtime, ArcaByteBuffer *out_report_cbor)`
     (shared lock; exports canonical `budget-report-view` CBOR per ADR-0029 Item 8).
  5. `arca_runtime_tombstone_subtree_deferred_hash(ArcaRuntime *runtime, ArcaId16 component_id, uint8_t undoable, ArcaDeferredCommitResult *out_result)`
     (exclusive lock; atomically tombstones `component_id` and all attached descendants without
     computing `KernelStateHash`).
  6. `arca_runtime_undo_depth(const ArcaRuntime *runtime, uint64_t *out_depth)` (shared lock).
  7. `arca_runtime_redo_depth(const ArcaRuntime *runtime, uint64_t *out_depth)` (shared lock).
  8. `arca_runtime_undo_mark(ArcaRuntime *runtime, uint64_t *out_mark_id)` (exclusive lock;
     closes the current undo group boundary and returns the monotonic mark ID, `0` when empty).
  9. `arca_runtime_undo_to_mark_deferred_hash(ArcaRuntime *runtime, uint64_t mark_id, ArcaUndoToMarkResult *out_result)`
     (exclusive lock; replays all undo entries strictly above `mark_id` without hashing,
     returning `(12, 3)` on eviction or `(12, 4)` on a stale mark).
  10. `arca_runtime_commit_transaction_deferred_hash(ArcaRuntime *runtime, uint64_t tx_handle, ArcaDeferredCommitResult *out_result)`
      (exclusive lock; commits `tx_handle` without computing `KernelStateHash`).
  11. `arca_runtime_transact_host_command_deferred_hash(ArcaRuntime *runtime, uint8_t undoable, const uint8_t *command_ptr, uint64_t command_len, ArcaDeferredCommitResult *out_result)`
      (exclusive lock; executes one canonical `host-command` step, tag-14 batch, or tag-20
      conditional transaction without computing `KernelStateHash`).
  12. `arca_runtime_apply_changes_deferred_hash(ArcaRuntime *runtime, const ArcaByteSlice *changes_ptr, uint64_t changes_len, ArcaDeferredApplyResult *out_result)`
      (exclusive lock; atomically applies remote `ChangeBody` wire slices without hashing).
  13. `arca_runtime_undo_deferred_hash(ArcaRuntime *runtime, uint8_t *out_performed, ArcaDeferredCommitResult *out_result)`
      (exclusive lock; mirrors `arca_runtime_undo` without computing `KernelStateHash`, writing
      `*out_performed = 0` and leaving `*out_result` zeroed on an empty stack).
  14. `arca_runtime_redo_deferred_hash(ArcaRuntime *runtime, uint8_t *out_performed, ArcaDeferredCommitResult *out_result)`
      (exclusive lock; mirrors `arca_runtime_redo` without computing `KernelStateHash`).
  15. `arca_runtime_commit_transaction_chunked_deferred_hash(ArcaRuntime *runtime, uint64_t tx_handle, ArcaChunkedCommitResult *out_result)`
      (exclusive lock; commits `tx_handle`, automatically splitting large transactions exceeding
      single-change limits into chained `arcanine.atomic-group.v1` changes without hashing).
  16. `arca_runtime_transact_host_command_chunked_deferred_hash(ArcaRuntime *runtime, uint8_t undoable, const uint8_t *command_ptr, uint64_t command_len, ArcaChunkedCommitResult *out_result)`
      (exclusive lock; decodes a bulk `host-command` up to `16 MiB` / `65,536` steps — including
      `InsertText > 256 KiB` auto-splitting — and commits atomically into one or more chunks
      without hashing).
  17. `arca_runtime_seed_successor_with_id_map(const ArcaRuntime *runtime, ArcaId16 successor_document_id, ArcaId16 successor_scope_id, ArcaId16 seed_actor_id, ArcaByteBuffer *out_seed_changes_cbor, ArcaByteBuffer *out_successor_id_map_cbor)`
      (shared lock; deterministically seeds a clean-genesis successor scope per ADR-0026 and
      writes `seed_changes` as canonical CBOR `[* bstr]` and `successor_id_map` as canonical
      `successor-id-map` CBOR per ADR-0029 Addition A).
  18. `arca_deferred_commit_result_free(ArcaDeferredCommitResult *result)` (null-safe,
      idempotent teardown freeing all owned buffers and zeroing the struct).
  19. `arca_deferred_apply_result_free(ArcaDeferredApplyResult *result)` (null-safe, idempotent).
  20. `arca_chunked_commit_result_free(ArcaChunkedCommitResult *result)` (null-safe, idempotent).
  21. `arca_undo_to_mark_result_free(ArcaUndoToMarkResult *result)` (null-safe, idempotent).
  22. `arca_runtime_set_principal_id(ArcaRuntime *runtime, const uint8_t *principal_utf8_ptr, uint64_t principal_utf8_len)`
      (exclusive lock; sets the session-scoped default `ChangeMetadata.principal_id` inherited by
      locally authored changes, clearing to `None` when `(NULL, 0)` or empty UTF-8 is passed).
  23. `arca_runtime_principal_id(const ArcaRuntime *runtime, ArcaByteBuffer *out_principal_utf8)`
      (shared lock; copies the configured default `principal_id` UTF-8 bytes into
      `*out_principal_utf8`, or writes an empty zeroed buffer when `None`).
  24. `arca_runtime_tombstone_subtree_chunked_deferred_hash(ArcaRuntime *runtime, ArcaId16 component_id, uint8_t undoable, ArcaChunkedCommitResult *out_result)`
      (exclusive lock; atomically tombstones `component_id` and every attached descendant,
      splitting subtrees exceeding single-change limits into chained `arcanine.atomic-group.v1`
      changes without computing `KernelStateHash`).
  25. `arca_runtime_exact_budget_report(ArcaRuntime *runtime, ArcaByteBuffer *out_report_cbor)`
      (exclusive lock; unconditionally measures exact canonical `SnapshotValues` and
      `SnapshotBytes` and writes the exact canonical `budget-report-view` CBOR into
      `*out_report_cbor`).

## Consequences

- Passing arbitrary `uint32_t` status values or invalid boolean bytes from C is
  total and free of Rust discriminant/validity Undefined Behavior.
- All integer fields and parameters across the C ABI have identical widths on 32-bit
  and 64-bit targets.
- `ArcaByteBuffer` never exposes `Vec` capacity, cannot be implicitly copied in
  Rust, never trusts C-writable fields for allocator deallocation, and zeroes caller
  structs idempotently on free.
- Concurrent read-only calls on the same `const ArcaRuntime *` handle execute safely
  under shared `try_read()` guards with thread-local error isolation, while any
  read-vs-write, write-vs-write, or destroy-vs-in-flight contention is
  deterministically rejected with `ARCA_STATUS_HANDLE_BUSY` instead of causing
  data-race Undefined Behavior, and caught panics permanently poison the handle with
  `ARCA_STATUS_HANDLE_POISONED`.
- `FFI0` and `W1.3–W1.8` have a frozen, unambiguous ABI v1 target.

## References

- ADR-0001: Rust core with C ABI and WASM.
- ADR-0011: Binding boundary encodings for patches, anchors, transactions, and status codes.
- ADR-0012: Version contract artifacts independently and define their authorities.
- ADR-0015: Projection revisions and authoring policy.
- ADR-0017: Block kernel state and snapshot v3.
- ADR-0018: Block kernel v2 placement and lifecycle.
- SPEC-012: Native rendering and SDK contract.
- `schemas/contract-versions.json`.
