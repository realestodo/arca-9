# Changelog

All notable changes to **Arca-9** are documented in this file.

The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/), and
Arca-9 adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html)
during pre-release (`0.1.0-alpha.*`).

## [0.1.0-alpha.11] - 2026-12-31

### Fixed

- Undoing the creation of a block no longer hides what another person wrote in
  it. A container stays when a block created with it holds text of another
  person, and a block stays when another person changed one of its fields.
- Undoing a field change keeps an equal value that another person wrote later.
- Undoing the creation of a group around an existing block also removes the
  group.
- Embedded TypeScript sessions keep their undo and redo history when they catch
  up from a snapshot or change their actor. The history is dropped only when the
  replacement lacks a change that the session authored.

### Known limits

- Native Swift sessions still start with an empty undo history after a catch-up
  from a snapshot.
- Undoing a text mark also reverts an identical mark that another person wrote
  over it.

### Upgrade

Update `@arca9/collab` and `@arca9/react` together. Thin clients undo on the
relay, so they get the new rules when `arca9-relay` is updated. The durable
formats, the wire protocol and native ABI 1.3 are unchanged, and clients on
alpha.10 and alpha.11 can share a room.

## [0.1.0-alpha.10] - 2026-12-31

### Added

- `ArcaCaretTarget.selection(location:length:)` selects a range in a native
  text editor without taking keyboard focus, so a find field can show each match
  and keep the keyboard.
- `typingDelivery` on the embedded TypeScript and Swift `ArcaRelaySyncSession`
  chooses when typed text reaches the relay. `"word"` (`.word`) sends each word
  when it ends, after a 400 ms pause, or 1 s after the first unsent edit.
  `"letter"` (`.letter`) sends every keystroke.

### Fixed

- An idle session no longer ends at its fourth ticket expiry. The TypeScript
  embedded, thin and multi-document feed clients and the Swift embedded and thin
  clients counted every routine renewal as a failed one. Losing a connection
  that lasted at least 10 seconds now starts a new `maxTokenRefreshAttempts`
  budget. Tickets refused right after connecting still end the session after
  that many attempts. Hosts that raised the limit to avoid this can remove it.

### Changed

- Embedded sessions now send typed text word by word by default. Local commits
  and rendering remain immediate, and any other edit is still sent at once. Set
  `typingDelivery` to `"letter"` (`.letter`) to keep the previous behavior. The
  wire protocol and the stored changes are the same in both modes.

### Upgrade

Update `@arca9/collab` and `@arca9/react` together. The relay, the durable
formats, the protocol frame version and the ABI are unchanged, so clients on
alpha.9 and alpha.10 can share a room and the relay does not need an update.

## [0.1.0-alpha.9] - 2026-12-12

### Added

- Opt-in collaborative presence for embedded and thin TypeScript and Swift
  clients. React and SwiftUI show remote selections, named carets, participant
  activity and follow controls. The web utility and both native studios
  let you try these features with two replicas.
- Read queries 14 and 15 capture and resolve text anchors, including batched
  reads. Unresolved origins return null independently. The relay still routes
  opaque, ephemeral presence on frame 10.
- A shared presence fixture and live Node/Swift integration test cover
  cross-language selections, Unicode edits and departure.

### Changed

- The macOS utility aligns its workspace tabs and action groups, keeps editor
  commands accessible in narrow panes and removes extra space above the first
  replica when its command menu is closed.

### Upgrade

Upgrade the relay before enabling thin presence. Rebuild the native and WASM
libraries for the new generic read queries. The durable formats, protocol
frame version and ABI layout are unchanged.

## [0.1.0-alpha.8] - 2026-12-08

### Security

- Updated `serde_json` to 1.0.157 to address RUSTSEC-2026-0649, RUSTSEC-2026-0650, and RUSTSEC-2026-0659.
- The relay limits pending connection handlers, retries transient accept errors, and shuts down on terminal listener failure. Operators can use the internal operations listener for health probes during admission pressure.
- Multi-document feed sessions stop delivering updates when their room ticket expires, including during replay or a blocked send. Initial, repeat, and live subscriptions share the relay's blocking-work limit.
- Embedded TypeScript and Swift clients enforce the 64 MiB snapshot ceiling before allocating buffers. An oversized announcement ends catch-up and preserves pending local changes.
- Swift table editing uses canonical column IDs when reading and updating cell attributes. Existing tables with case-distinct metadata keys remain editable.
- The Swift rich-text reader and editor apply the stored-link scheme policy before exposing a link for activation. HTTP and HTTPS links with a host and mail links with a recipient remain available.

### Fixed

- Native C and C++ consumer checks locate the matching Cargo library artifact across target and profile layouts.
- WASM packaging checks initialization of both Node and web outputs, with CI using a pinned Binaryen release.

## [0.1.0-alpha.7] - 2026-12-07

Improves column-group editing ergonomics in `@arca9/react/blocks` to match Notion/Plate layout normalization:

### Changed

- **`@arca9/react/blocks` (`deleteBlock`, `deleteColumn`, `moveBlock`, `ArcaBlockTextEditor`, `ArcaColumnBlock`):**
  - Added `planColumnCollapseAfterRemoval`: when deleting the last block in a `core.column` (such as a TOC beside
    text), calling `deleteColumn`, dragging the last block out of a column via `moveBlock`, or pressing Backspace
    on the sole empty paragraph of a column, Arca-9 now atomically removes the emptied column in the same
    transaction (and single undo step). When the parent `core.column-group` drops to `1` column, its surviving
    column's blocks are promoted into the group's parent slot in exact order and the `core.column-group` is
    unwrapped; when `0` columns remain, the `core.column-group` is removed; `3+`-column groups keep the remaining
    columns intact.
  - `ArcaColumnBlock` now provides an editable click-to-type `emptyFallback` (`data-arca-column-empty="true"`) so
    pre-existing empty columns remain selectable and deletable.

## [0.1.0-alpha.6] - 2026-12-07

Fixes a long-running multi-document projector reconnect failure:

### Fixed

- **`@arca9/collab` (`ArcaMultiFeedClient`):** On mid-session `Nack("TokenExpired")` from the relay,
  `ArcaMultiFeedClient` previously called `failSession()` terminally instead of invoking its dynamic
  `ticket` provider to mint a fresh JWT and re-subscribing from `lastCursor` (causing long-lived
  multi-document projector workers to stop projecting after their initial room-ticket TTL expired).
  `ArcaMultiFeedClient` now automatically refreshes tickets via function `ticket` providers, reconnects,
  and resumes from `(lastCursor, logIdHex)` with bounded `maxTokenRefreshAttempts` (default `3`, reset
  only after a `MultiFeedBatch` or `MultiFeedCursorExpired` proves the refreshed session succeeded);
  static string tickets still fail terminally; `SlowConsumer` and transient NACKs trigger reconnect
  when `autoReconnect: true`.

## [0.1.0-alpha.5] - 2026-12-07

Adds production integration capabilities and verification on top of the unchanged `0.1.0-alpha.4` canonical contract (`change-body@2`, `canonical-state@4`,
`snapshot-blob@4`, `sync-protocol-frame@4`, official registry `O' = 3f3afde04d930dfa24129a179327bced049ae96c8d6fc28372b5a03e9d1a9282`)
and additive `native-abi` `1.3` (`87` exports, `17` structs, `28` status codes; all prior symbols unchanged).

### Added & Changed (Host-Facing Surface)

1. **Allowlisted third-party embed players (`Item 1`, Addendum F part 2):**
   - `@arca9/react/blocks`: Added `resolveArcaEmbedPlayer`, `DEFAULT_ARCA_EMBED_PROVIDERS`
     (`["youtube", "vimeo", "loom", "figma"]`), and `ArcaBlockActions.allowedEmbedProviders`.
     Under `mediaUrlPolicy: { default: "asset-ref-only", byDefinition: { "core.video": "allow-external", "core.media-embed": "allow-external" } }`,
     watch/share URLs for allowlisted providers render sandboxed no-autoplay `<iframe>` players with normalized embed URLs;
     other providers fall back to link cards; `asset_ref` videos play via `<video src={resolveAssetURL(...)}>`;
     images, audio, and files under `asset-ref-only` never emit external network requests.
   - `Arca9SwiftUI`: Added `ArcaEmbedProviderId`, `ArcaResolvedEmbedPlayer`, `resolveArcaEmbedPlayer`,
     `ArcaBlockActions.allowedEmbedProviders`, and `ArcaEmbedWebPlayerView` (`WKWebView`, user-action playback required).
2. **Retryable room-lease fencing after relay crash (`Item 2`):**
   - `collab-provider` / `collab-ws`: `ProviderError::LeaseHeld { retry_after_ms }` surfaces on wire as
     `BlockingCapacityExhausted` with `reason=room_lease_held; retry_after_ms=<ms>;`.
   - `@arca9/collab`, `@arca9/react`, and `Arca9Client`/`Arca9SwiftUI`: `parseRoomLeaseHeldDiagnostic` /
     `ArcaRelayNackError.retryAfterMs` / `ArcaWireNack.roomLeaseRetryAfterMs`, plus automatic bounded retry on
     `connect()` (`roomLeaseRetryDeadlineMs`, defaulting to `30_000` ms; pass `0` to fail immediately).
3. **Thin transactions > 4,096 steps auto-chunking (`Item 3`):**
   - **Intended behaviour:** `ArcaThinClient.executeTransaction`, `executeConditionalTransaction`, and oversized
     `executeHostCommandBytes` automatically route through `executeBulkCommand` (frames `33..=35`, up to 65,536 steps / 16 MiB)
     in TypeScript, React, and SwiftUI rather than failing with single-change `max_operations_per_change = 4096`.
     Single-frame non-bulk `CommandRequest` retains its 4,096-op ceiling.
4. **Tenant/multi-document change feed (`Item 4`, G1):**
   - Wire frames `45..=48` (`MultiFeedSubscribe`, `MultiFeedBatch`, `MultiFeedCursorExpired`, `MultiFeedUnsubscribe`).
   - Postgres schema gains 3 additive tables (`12` total): `arca_provider_meta`, `arca_feed_events`, `arca_client_operations`
     (run `arca9-relay print-postgres-schema --postgres-schema <schema>` to install/upgrade).
   - Room ticket claim `feed_scope` (`"*"` or array of 32-hex document IDs) authorizes multi-feed connections and is refused on single-room `ClientHello`/`ClientOpen`.
   - New WASM-free & Node-free `ArcaMultiFeedClient` exported from `@arca9/collab`, `@arca9/collab/client`, and `@arca9/react/client`.
5. **Read responses carrying feed position (`Item 5`, G2) & log identity (`Item 6`, G3):**
   - `ReadResponse` (tag 19) and `ReadStreamStart` (tag 31) carry additive trailing `[ingest_cursor, log_id, global_feed_cursor]`.
   - `ArcaThinClient.readDocumentWithCursor()` returns `{ document, stateHashHex, ingestCursor, logIdHex, globalFeedCursor }`.
   - `FeedSubscribe`/`MultiFeedSubscribe` accept `expectedLogIdHex` (16-byte `LogId`); mismatches fail with new Nack code `FeedLogMismatch`.
   - `FeedBatch` and `FeedCursorExpired` carry `logIdHex`.
6. **Thin & multi-feed liveness (`Item 7`, G7):**
   - Added `pingAndWait(timeoutMs?)`, `getLastInboundFrameAtMs()`, `heartbeatIntervalMs`, `silentTimeoutMs`, and `onConnectionSilent` on `ArcaThinClient`, `ArcaThinReactStore`, and `ArcaMultiFeedClient`.
7. **Idempotent embedded writes (`Item 8`, EG1):**
   - Optional `clientOperationId` (`1..=128` ASCII) on `ChangeBatch`, `ConditionalChangeBatch`, `ChangeGroupStart`,
     and `ArcaRelaySyncSession.{sendChanges,sendConditionalChanges,sendChangeGroup}`. Repeated IDs apply once and return
     the original `ChangeId`s in `Ack.existing_ids` (persisted in `arca_client_operations`).
8. **Structured embedded attribution (`Item 9`, EG2):**
   - `ChangeMetadata` supports `origin` and `acting_for` (extension key `arcanine.acting-for.v1`) via
     `setOrigin`/`origin`/`setActingFor`/`actingFor` on Rust, WASM, C ABI (`arca_runtime_{set_,}{origin,acting_for}`),
     TS/React, and SwiftUI.
   - Room tickets support `origin`, `acting_for`, and `allowed_origins` claims; embedded writes are validated against the ticket
     and surfaced in `FeedEntry.attribution` and `MultiFeedEvent.change.attribution`.
9. **Structured `PreconditionFailed` diagnostics (`Item 10`, EG3):**
   - `PreconditionFailed` Nacks emit `reason=precondition_failed; index=<i>; kind=<kind>; expected=<val>; actual=<val>; detail=<msg>;`
     (text values hashed with SHA-256, zero plaintext leak), parsed onto `ArcaRelayNackError.preconditionFailure`.
10. **Thin conditional create-and-attach (`Item 11`, EG4):**
    - **Explicitly deferred beyond `0.1.0-alpha.5`:** tag-21 symbolic references are not in `0.1.0-alpha.5`; server writers
      creating and attaching components conditionally continue to use embedded replicas (now with idempotent `clientOperationId`
      and `origin`/`acting_for` attribution from Items 8 and 9).
11. **Predecessor-lineage checkpoint preview & restore (`Item 12`, EG-V1) & CAS seal preconditions (`Item 13`, EG-V2):**
    - `readDocumentAsOfCheckpoint` and `sealFromCheckpoint` resolve checkpoints across predecessor scopes in the document's lineage
      (up to 1,024 hops; optional `sourceScopeIdHex` hint) with full composed `SuccessorIdMap`, custom registry, and scope policy carry-over.
    - `SealRequest` and `SealFromCheckpointRequest` accept optional `expectedStateHashHex` and `expectedCursor`; mismatches return `PreconditionFailed` without sealing.
12. **Operational & doc cleanups (`Items 14–16`):**
    - Fixed brief purge-mode text (`"offline|force"` -> `"tombstone|hard-delete"`).
    - Unified op-131 refusal diagnostic across thin and embedded paths: `"operation 131 requires structural permission"`.
    - `/metrics` on `--ops-bind` now **fails closed** (`403 {"error":"ops_disabled"}`) unless `--ops-bearer-token-env <ENV>` or
      explicit dev-only `--allow-unauthenticated-metrics` is set.

### Ported Verification Tests (`Item 17`)
- **Rust (`collab-ws/tests/room_ticket_auth.rs`):** `alpha5_e2e_multi_feed_log_id_idempotency_attribution_preconds_and_lineage_restore`
- **Rust (`collab-ws/tests/production_ops.rs`):** `alpha5_item2_postgres_sigkill_room_lease_retry_after_ms_and_recovery`, `addendum_e_postgres_sigterm_graceful_stop_close_1001_and_immediate_lease_handoff`, `item_15f_startup_security_warnings_to_stderr_leave_stdout_clean` (verifies `/metrics` 403 fail-closed & `--allow-unauthenticated-metrics` opt-in), `binary_subcommand_print_postgres_schema_validates_and_emits_9_qualified_tables` (verifies all 12 qualified Postgres tables)
- **TypeScript (`@arca9/collab` `src/irrumpe_acceptance.test.ts`):** `Item 3: ArcaThinClient.executeTransaction and executeConditionalTransaction auto-chunk >4096-step commits (12,000 steps) via BulkCommand`; `Items 4, 5, 6, 7, 8, 9, 10, 12, 13, 15: Multi-feed, read cursor/logId, pingAndWait, idempotent embedded ops, attribution, structured PreconditionFailed, predecessor checkpoint restore, CAS seal, unified op 131`; `Item 2 (Postgres SIGKILL): ArcaRelaySyncSession and ArcaThinClient auto-retry room_lease_held with retry_after_ms and connect on TTL expiry`
- **React (`@arca9/react` `src/blocks.renderers.test.tsx`):** `resolveArcaEmbedPlayer` & `ArcaDocumentView` media-policy allowlisted embed players (YouTube, Vimeo, Loom, Figma, non-allowlisted fallback, `asset_ref` video, zero external image/audio/file leaks)
- **SwiftUI (`Arca9SwiftUITests` `ArcaBlockLibraryAdversarialTests.swift`):** `testAddendumF_PerDefinitionMediaUrlPolicyAllowsExternalVideoAndEmbedWhileBlockingImagesAudioFiles` (Item 1 embed player matrix) & `testAlpha5OriginAndActingForPreservedAcrossActorRotation`

## [0.1.0-alpha.4] - 2026-12-06

Completes the pre-1.0 production engine and platform cutover (Waves 0–5: `ADR-0027`, `ADR-0028`,
`ADR-0023` Amendments 1 and 2, `ADR-0020` Amendment 1, `ADR-0031`, `ADR-0029`, `ADR-0030`, and `ADR-0019`
Amendment 1), completes production integration verification,
cuts the final pre-production official registry hash `O' = 3f3afde04d930dfa24129a179327bced049ae96c8d6fc28372b5a03e9d1a9282`,
reinstates post-release `ADR-0012` contract compatibility policy (`ADR-0021` §7), and ships
`native-abi` `1.3` (`83` exports, `17` structs, `28` status codes) plus coordinated `0.1.0-alpha.4`
version pins across Rust crates, `@arca9/collab` & `@arca9/react` (`"private": true`), docs,
Docker, and macOS utility metadata. Frozen wire/env tokens (`arcanine.v4`, `arcanine.ticket.`,
`arcanine+jwt`, `ARCANINE_DATABASE_URL`, `arcanine_ffi.h`) and all `58` Native C ABI v1.0–1.2
symbols / `28` status codes are preserved 100% unchanged.

### Added

#### Core Engine, Canonical Registry & Scope Policies (Wave 1 — `ADR-0027`, `ADR-0028`, `ADR-0023` Amd. 1)
- **Document scope policy (`change-body@2` op `132`, `host-command` tag `19`, `read-query` tag `9`):**
  Genesis-only `ScopePolicyV1` enforcing `scope_root` (`allowed_definitions` + `leading` entries
  with optional `field_equals` and `empty_texts` constraints), `protected_definitions` gated by
  `SPEC-013` `"structural"` permission (and `setAuthoringPrivileges` locally), sibling field
  uniqueness (`unique_among_siblings`, `PlacementConflictReason::DuplicateSiblingKey = 5`), and
  fine-grained owned-text `allowed_marks` / `allowed_inlines` overrides.
- **Capability-based FLOW slot admission & reserved `core.*` capability namespace (`ADR-0028`):** The 6 official FLOW container slots admit
  `"allowed_capabilities": ["core.flow-block"]`, letting custom app-defined `131` blocks nest
  inside official containers without Rust core changes. Undeclared `core.*` capability identifiers
  outside the closed 10-item official `O` set are reserved and rejected at Tier 1 manifest admission
  while custom definitions continue to declare official `core.*` capabilities (official registry `O`
  pinned at `3f3afde04d930dfa24129a179327bced049ae96c8d6fc28372b5a03e9d1a9282`).
- **Official media attributes (`ADR-0023` Amd. 1) & `core.toc@1` optional `color` (`ADR-0023` Amd. 2):** Adds optional `alt`, opaque `asset_ref`, and
  responsive `positive_decimal | decimal_percent` `width` across official media definitions, plus
  `resolveAssetURL` and accessibility hooks in `@arca9/react/blocks`; adds optional printable-ASCII
  `color` (`max_bytes: 64`, `format: "ascii"`) and `set_field` on `core.toc@1` with Plate bridge
  round-trip and sanitized `ArcaTocBlock` rendering.

#### Pure Performance, Release WASM & Connector Ergonomics (Wave 0 — `ADR-0020` Amd. 1)
- **Deferred `KernelStateHash` & sublinear engine internals:** Adds additive `*DeferredHash` WASM
  methods, `hashMode: "deferred" | "eager"` (default `"deferred"`) on `ArcaDocumentSession` /
  `ArcaReactStore`, arena-backed order-statistic B+ tree `SlotChildren`, zero-clone anchor checks,
  and O(k log n) `PlacementDelta` fast paths (28.5× faster 1,000-block seeding, bit-for-bit
  identical canonical bytes and hashes).
- **Size-optimized release WASM & verified tarballs:** `[profile.wasm-release]` + `wasm-opt -Oz`,
  single canonical `@arca9/collab/wasm` (`dist/collab_wasm_bg.wasm`), typed `dist/browser.bundle.d.ts`,
  `peerDependencies` packaging on `@arca9/react`, and `tools/pack_js_connectors.mjs` with pinned
  `SHA256SUMS.txt`.
- **React block ergonomics (`@arca9/react/blocks`):** Configurable `shortcuts` (`markdown`,
  `horizontalRule`, `slashTrigger`, `mentionTrigger`), mark/inline metadata on
  `ArcaBlockCommandIntent`, and WASM-free `ArcaInMemoryBlockDataSource` JSON/HTML/plain-text
  serialization (`in_memory_snapshot.ts`).

#### Relay & PostgreSQL Production Operations (Wave 2 — `ADR-0031`)
- **Schema isolation, health/metrics, leases, graceful drain & retention:** Adds `--postgres-schema`
  (statically qualified SQL, zero `SET search_path`/`CREATE SCHEMA`), `--ops-bind` (`/healthz`,
  `/readyz`, `/metrics`, bearer-authenticated `DELETE /admin/v1/scopes/...`), single-room Postgres
  leases (`arca_room_leases`), zero-PII scope purge (`arca_purged_scopes`), change-log pruning
  (`arca_scope_compaction`), graceful `SIGTERM`/`SIGINT` drain, and 4 `arca9-relay` operational
  subcommands (`healthcheck`, `print-postgres-schema`, `purge-scope`, `prune-changes`).

#### Host Ergonomics, `SuccessorIdMap`, Actor Reuse & Large Writes (Wave 3 — `ADR-0029`)
- **Conditional writes & bulk reads:** `host-command` tag `20` (`host-conditional-transaction` with
  8 compare-and-swap preconditions), embedded `ConditionalChangeBatch` (tag `26`), single-request
  `SubtreeRead` / `DocumentRead` / `ReadBatch` / `PlacementDiagnostics` (`read-query` tags
  `10..=13`), and snapshot-anchored `ReadStreamStart` / `ReadStreamChunk` streaming (tags `31..=32`)
  for views exceeding `effective_peer_max`.
- **Large chunked writes, budget telemetry, `SuccessorIdMap` & undo marks:** Streamed thin
  `BulkCommand*` (`33..=35`) and embedded `ChangeGroup*` (`36..=38`) with automatic `InsertText`
  splitting and `arcanine.atomic-group.v1` grouping; `budgetReport` / `tombstoneSubtree`; durable
  canonical `SuccessorIdMap` on `ScopeLineage` (`23`) and offline `SuccessorIdMapRequest/Response`
  (`43..=44`); monotonic `UndoMark` / `undoToMark` (`CommandRequest` `[5]`/`[6]`, `UndoMarkResponse`
  tag `42`), `UndoMarkEvicted`/`UndoMarkStale`, and sanitized `key=value;` refusal diagnostics;
  device-level `ActorId` reuse across embedded (Web Locks / lockfile) and thin sessions (`ClientOpen`
  `device_id` / `service-writer` mode) with lifted `VersionSummary` decode ceilings (`262,144`
  actors).

#### Protocol Change Feed & Named Pinned Checkpoints (Wave 4 — `ADR-0030`)
- **Per-scope protocol change feed (`sync-protocol-frame@4` tags `27..=30`):** Cursor-indexed
  `FeedSubscribe` (`Changes` / `MetadataOnly`), `FeedBatch` with race-free replay-to-live handoff
  and atomic slow-consumer eviction, `FeedCursorExpired` coordinated with pruning, and ordered
  `FeedUnsubscribe` barrier.
- **Pinned checkpoints, as-of reads & restore sealing (`39..=41`, `ReadRequest [3]`):** Durable
  `arca_checkpoints` excluded from `KeepLatest(N)` pruning, off-room `AsOfRead` without mutating
  live room state, and `SealFromCheckpointRequest` (`41`) seeding a clean-genesis successor carrying
  `arcanine.checkpoint-restore.v1`, `SuccessorIdMap`, and `PolicyRefused` reapply protection,
  completing contiguous `sync-protocol-frame@4` tags `1..=44`.

#### Native C ABI v1.3, SwiftUI Parity & Post-Release Compatibility Freeze (Wave 5 & Wave D — `ADR-0019` Amd. 1, `ADR-0021` §7)
- **Additive `native-abi` `1.3` (`83` exports, `17` structs, `28` status codes, `ARCA_CAP_NATIVE_ABI_V1_3` bit `8`,
  `ARCA_CAP_ALL = 0x000001E5u`):** Adds 4 move-only exact-width structs
  (`ArcaDeferredCommitResult`, `ArcaDeferredApplyResult`, `ArcaChunkedCommitResult`,
  `ArcaUndoToMarkResult`), 2 stale-transaction subcodes (`ARCA_SUBCODE_STALE_UNDO_MARK_EVICTED = 3`,
  `ARCA_SUBCODE_STALE_UNDO_MARK_STALE = 4`), `ArcaErrorDetail.primary_value` placement-conflict
  enrichment, per-call `last_error_detail` clearing, and 25 additive C functions covering deferred-hash
  commit/apply/undo/redo/tombstone-subtree, >4,096-op chunked commits & chunked subtree tombstones
  (`arca_runtime_tombstone_subtree_chunked_deferred_hash`), `budget_report` & `arca_runtime_exact_budget_report`,
  `arca_runtime_set_principal_id` / `arca_runtime_principal_id`, `seed_successor_with_id_map`,
  monotonic `undo_mark`/`undo_to_mark_deferred_hash`/`undo_depth`/`redo_depth`, `last_error_message`,
  `set_authoring_privileges`/`has_structural_privilege`, and 4 idempotent `*_free` destructors —
  rebuilt into the 3-slice `CArca9FFI.xcframework` (`apple-a12` LSE) and verified under C11 & C++17
  ASan+UBSan consumers.
- **Native SwiftUI & `Arca9Client` parity (Wave D & Addendum F):** Adds `asset_ref` / `resolveAssetURL`,
  `ArcaMediaURLPolicy` (`.allowExternal`, `.resolvedOnly`, `.assetRefOnly`, and `.perDefinition(default:byDefinition:)`),
  WCAG `alt` accessibility, responsive `%`/`px` media widths (`ArcaProportionalWidthLayout`),
  `ArcaTocBlockView` optional `color`, `deriveServiceWriterActorId` / `writerActorId`, auto-stamped
  `principalId`, `onLineage`, conditional `ChangeGroup`, and relay-managed `deviceId` actor slots
  while preserving 100% FFI-free `Arca9Client` purity (`0` `arca_` symbols).
- **Post-release `ADR-0012` compatibility policy reinstated (`ADR-0021` §7):** Closes the pre-1.0
  in-place amendment window after the final `O'` cut (`3f3afde04d930dfa24129a179327bced049ae96c8d6fc28372b5a03e9d1a9282`)
  so all future contract changes follow ADR-0012 independent version axes and compatibility obligations.

#### Security Hardening, Attribution, Per-Definition Media Policy & Admin Operations (Waves B, C, E & Addenda E–F)
- **End-to-end `principal_id` attribution & fail-closed anti-spoofing:** Thin write/bulk/conditional/reapply/undo/redo/undo-to-mark
  paths stamp verified JWT `ticket.sub` into `ChangeMetadata.principal_id` + `origin`; embedded
  `DocumentRuntime` / WASM / C ABI / `ArcaDocumentSession` expose `setPrincipalId` (auto-stamped
  from JWT `sub` in `ArcaRelaySyncSession` & `Arca9SwiftUI`); relay enforces always-on
  `reason=principal_mismatch;` anti-spoofing and fail-closed `reason=principal_required;` on
  ticketed embedded writes (with dev-only opt-out `--allow-unattributed-embedded`). Exposes
  `deriveServiceWriterActorId` and `writerActorIdHex` on `ArcaThinClient.getSnapshot()`.
- **Hardened authorization & registry admission:** Enforces `protected_fields` on `CreateComponent` /
  `Operation::ComponentCreate` `initial_fields` locally and on relay; requires `"structural"` for
  op `131` (`RegistryAppend`) unconditionally at the relay durability point; defaults
  `refuse_conflicting_definitions = true` with opt-out CLI flag `--allow-conflicting-definitions`;
  requires `"seal"` for Checkpoint Create (`[0]`) and Delete (`[2]`) while keeping List/AsOfRead on
  `"read"`; emits explicit startup `WARNING` logs to `stderr` when authentication or
  `--ops-bearer-token-env` is unset.
- **Per-definition `mediaUrlPolicy` (React & SwiftUI, Addendum F):** Extends `ArcaBlockActions.mediaUrlPolicy`
  to accept either a global `ArcaMediaUrlMode` (`"allow-external" | "resolved-only" | "asset-ref-only"`)
  or `{ default, byDefinition }` (`resolveArcaMediaUrlMode`, checking exact `${typeId}@${schemaVersion}`
  before bare `typeId`, prototype-key safe, fail-closed on malformed values) so images/audio/files stay
  locked to `asset_ref` while `core.video` and `core.media-embed` may allow external players.
- **Additive wire ergonomics & large-write APIs (strictly optional trailing fields on tags `1`, `2`, `36`):**
  Adds `holdOutboundFlush()` / `withOutboundFlushHeld()` and auto-`ChangeGroup` in `ArcaRelaySyncSession`,
  optional 4th element `preconditions` on `ChangeGroupStart` (tag `36`) with `sendConditionalChanges`
  auto-promotion above frame cap, optional 8th/9th relay-managed exclusive embedded actor slot lease
  fields on `ClientHello` (tag `1`) / `ServerHello` (tag `2`), `tombstoneSubtreeChunked` (>4,096 live
  components), `exactBudgetReport()` / `checkedBudgetReport({ exact: true })`, `16 MiB`
  `decode_bulk_host_step` for embedded `executeHostCommand`, unsolicited `ScopeLineage` after sealed
  feed subscribe (`onLineage`), and `FeedCursorExpired` when `afterCursor > tip`.
- **Per-document scope listing & purge (Admin HTTP & CLI):** Adds fail-closed
  `GET /admin/v1/documents/{doc}/scopes` and `DELETE /admin/v1/documents/{doc}[?mode=tombstone|hard-delete]`
  on `--ops-bind` (single- and multi-room relays) plus CLI `arca9-relay list-scopes` and
  `arca9-relay purge-document` (pre-checking active room leases across all scopes unless `--force`).
- **Structured refusal diagnostics:** Enriches invalid component manifests (`reason=<rule>; type_id=...; field=...; slot=...;`
  without echoing raw untrusted strings) and disallowed `allowed_marks` / `allowed_inlines` /
  `text_policy_overrides` (`component=...; field=...; mark=...;` / `inline=...;`) across Rust, C ABI,
  WASM, and relay Nacks.

#### `@arca9/react/blocks` (Editor Gaps & Acceptance Harness)
- **Document selection across blocks:** selection by mouse drag, Shift+click, Shift+arrows and a second Mod+A, painted
  with the CSS Custom Highlight API; type-over, delete and marks over the range as ONE undo step
  (`replaceDocumentRange`, `applyDocumentRangeMark`); `ArcaEditorController.getDocumentSelection()` and
  `onDocumentSelectionChange`.
- **Clipboard:** copy and cut write `text/plain`, semantic `text/html` and `application/x-arca9-blocks+json`; paste
  prefers the private payload, then HTML, then plain text; a multi-block or multi-line paste is one transaction. A cut
  removes only whole blocks the payload carries with their type (paragraph, heading, code block).
- **Command guard:** `createArcaGuardedBlockDataSource(inner, policy)` asks `policy.canExecute(intent)` before every
  mutating command and `policy.isBlockReadOnly(blockId)` for per-block read-only rendering; refusals are
  `ArcaBlockCommandRefusedError` and reach `actions.onCommandRefused`, never `onError`.
- **`duplicateBlock`, `createUndoCheckpoint` / `undoToCheckpoint`** on the embedded, thin and in-memory data sources.
  A checkpoint is valid only when the session undo stack is empty at creation; at most the newest 1,000 undo entries
  can be undone.
- **Menu keyboard contract:** `actions.onTriggerKeyDown`, sticky dismiss, `trigger.cancel()`, blur dismissal honouring
  `data-arca-trigger-surface`, and the `mentionTrigger` option (`boundaryChars`, `appendSpace`).
- **Drop and drag:** `actions.onDropFiles(files, placement)`, `actions.onDropRefused`, and the headless
  `controller.startBlockDrag(blockId)` session with `actions.onBlockDropIndicator`.
- **Table cell navigation** (Tab, Shift+Tab, ArrowUp, ArrowDown) and **container exit** (Enter on an empty last child
  of a blockquote, callout or details content).
- **`actions.renderInlineAtom`** and the **`linkSchemes`** option (default `http`, `https`, `mailto`, `tel`;
  `javascript:`, `data:` and `vbscript:` are always refused).

#### `@arca9/collab/browser`
- **`ArcaRelaySyncSession` automatic reconnection (opt-in):** `autoReconnect`, `reconnectPolicy` (backoff with
  jitter), snapshot fields `reconnectCount`, `isReconnecting`, `reconnectAttempt`, and `refreshAndReconnect()`. The
  local replica, its undo stack and its unacknowledged changes survive a reconnect.

### Fixed
- Text merged into a block (Backspace merge, range edits) no longer inherits a mark of text that ended or was deleted
  at that point.
- Backspace never deletes the sole child of a slot, never merges into a code block, equation or caption, and no
  longer navigates the page back when no editing host has focus.
- Deletion is per extended grapheme cluster; `insertReplacementText` (spellcheck) replaces its target range.
- A numbered list after a non-list block restarts at 1; Enter at offset 0 of a heading keeps the heading.
- Code block Tab indents and Shift+Tab dedents; a column group is clamped to the definition maximum (5).
- HTML paste honours `font-weight` and `font-style` overrides (Google Docs wrappers) and trailing interchange breaks.
- A reconnect answered `InvalidHello` while the relay still holds the previous socket is retried.
- **PostgreSQL `SIGTERM` graceful-shutdown panic (Addendum E):** Fixed `postgres::Client::drop`
  panicking inside the Tokio runtime (`Cannot start a runtime from within a runtime`) by offloading
  client/relay drops off-runtime with bounded close timeouts and a bounded lease-release floor;
  `SIGTERM` on Postgres-backed relays now delivers `Close/1001`, exits `0`, and immediately releases
  `arca_room_leases` for instant handoff.
- **>16,384 created-identity post-commit throw (Item 1):** Eliminated post-commit CBOR re-decode in
  `collab-wasm` and `runtime_core.ts`, and lifted `collab_history::decode_created_identities` to
  `DecodeLimits::snapshot(64 MiB)` so large chunked commits never drop `pendingOutbound` or diverge.
- **Successor custom registry carry-all & dependency ordering (Item 7):** Carried all custom
  predecessor definitions in `successor.rs` ordered via Tarjan SCC + Kahn topological sort
  (`definition_hash` tie-break, one `RegistryAppend` per SCC), preventing hash-order dependency
  failures and uninstantiated custom block drops.
- **StrictMode Web Locks race, quadratic budget overestimate & graceful shutdown (Items 9–11):**
  Awaited Web Locks release across instances via a module-level `WeakMap` barrier; fixed O(N²/2)
  `PlacementTouch::merge` overestimate via per-slot `.max()` deduplication; fixed `Close/1001` TCP
  RST loss under pipelined backlog (`sink.close()` + bounded read drain) and strictly bounded
  `--shutdown-timeout-secs`.
- **Pipelined `executeBulkCommand` Nack storm, `blockOrderMirror`, `VersionSummary` error masking & docs (Items 13, 15c, 15f):**
  Tracked settled multi-frame `executeBulkCommand` request IDs in TypeScript and Swift thin clients
  so trailing Nacks never tear down sessions or corrupt subsequent `undoMark` errors; switched
  `blockOrderMirror` from `textBlockOrder()` to `rootChildren()` in TS & Swift; preserved `VersionSummary`
  (tag `3`) decode errors instead of masking them behind the 1 MiB generic decode error; aligned
  `--snapshot-every` default (`1024`), 9 Postgres tables (`arca_checkpoints`), `"structural"` docs,
  and plain SHA-256 `readSubtreeWithHash` JSDoc.

## [0.1.0-alpha.3] - 2026-12-04

Brings `Arca9Client`, `Arca9SwiftUI` (macOS 26 AppKit & iOS 26 UIKit), and
`apps/Arca9Utility` to full 1:1 editing, headless host-hook, and thin-client
resilience parity with `@arca9/collab` and `@arca9/react` (`v0.1.0-alpha.2`),
with zero changes to frozen wire, snapshot, C ABI, `CArca9FFI.xcframework`, or
golden-vector contracts.

### Added

#### Thin-Client Reconnection & JWT Refresh (`Arca9Client`, Foundation-only)
- **Automatic backoff reconnection (`ArcaThinReconnectPolicy`, `ArcaThinClient`):**
  Adds pure-Foundation `ArcaThinReconnectPolicy` (overflow-safe exponential
  backoff, `.default` / `.disabled`, injectable `sleep`, `maxAttempts`,
  `maxTokenRefreshAttempts`), automatic reconnection on unexpected drops when
  enabled, mid-session `TokenExpired` JWT refresh-reconnect using async
  `ticketProvider`, proactive `refreshAndReconnect(ticket:)`, terminal stop on
  `Forbidden` / `DocumentSealed` / static expired tickets, clean reconnect task
  cancellation on `disconnect()` / `deinit`, and `reconnectCount` /
  `isReconnecting` / `reconnectAttempt` state on `ArcaThinClient.Snapshot` and
  `ArcaThinDocumentStore`.
- **Coalesced store re-hydration (`ArcaThinDocumentStore`):** Automatically
  re-fetches canonical tree state (`refreshTree()`) after transparent reconnects
  using monotonic task-token ownership and reference-counted suppression across
  overlapping explicit `refreshAndReconnect(ticket:)` calls.
- **Zero-FFI purity preserved:** `Arca9Client` remains 100% free of `SwiftUI`,
  `AppKit`, `UIKit`, `CArca9FFI`, `arca_*` symbols, and `try?`.

#### Atomic Block Commands & Native Rich-Text Editor Parity (`Arca9SwiftUI`, macOS 26 + iOS 26)
- **Single-`ChangeBody` atomic host transactions (`ArcaDocumentActor`, `ArcaObservableDocument`, `ArcaRuntimeHandle`):**
  Exposes `runAtomicHostTransaction` wrapping frozen C ABI 1.2
  `beginTransaction` / `executeHostCommand` / `commitTransaction` so multi-step
  block edits commit as one canonical `ChangeBody` and revert in a single
  `UndoManager` step.
- **Full atomic block, rich-text, table & column commands (`ArcaBlockDataSource`, `ArcaEditorCommands`):**
  Adds `setTextMark`, `clearTextMark`, `toggleTextMark`, `insertTextInline`,
  `createBlock`, `splitBlock` (preserving tail marks and inline atoms),
  `mergeWithPreviousBlock`, `convertBlock`, `moveBlock` / `moveBlockByDelta`,
  `deleteBlock`, `indentBlock`, and table/column primitives (`addTableRow`,
  `deleteTableRow`, `addTableColumn`, `deleteTableColumn`,
  `toggleTableHeaderRow`, `addColumn`, `deleteColumn`) across both
  `ArcaEmbeddedBlockDataSource` (single `ChangeBody`) and
  `ArcaThinBlockDataSource` (shared `undoGroup`).
- **Plate/Notion keyboard ergonomics & headless host hooks across AppKit + UIKit (`ArcaNativeTextEditor`, `ArcaUIKitTextEditor`, `ArcaEditorController`, `ArcaDocumentView`):**
  Adds `Return` block split, `Shift+Return` soft newline (`core.code-block`
  aware), `Backspace` at offset `0` (outdent / clear list / convert heading /
  merge with previous block), `Tab` / `Shift+Tab` indent/outdent,
  `Option+ArrowUp/Down` block reorder, cross-block Arrow navigation,
  `Cmd+B/I/U/E/Shift+S` formatting shortcuts with collapsed-caret
  `pendingMarks`, Markdown shortcuts (`# `..`###### `, `- `, `1. `, `[] `,
  `> `, `---`), rich HTML paste + URL-over-selection auto-link + file paste,
  and headless hooks (`onSelectionChange`, `onSlashTrigger`, `onMentionTrigger`,
  `onPasteFiles`, `onPasteUrl`, `onBeforeBlockDelete`), while keeping
  standalone single-text editors backward-compatible.
- **Upgraded `Arca-9 Utility.app` Studio & Cross-Platform Verification:** Wires
  the live formatting bar, `/` slash popover, `@` mention popover, block lock /
  move / delete, and table/column controls in `apps/Arca9Utility`
  (`BlockLibraryStore`, `BlockLibraryStudioView`), verified on macOS 26
  (`Arca9SwiftUITests`, `Arca9ClientTests`, `Arca9UtilityTests`, live
  `Arca-9 Utility.app`) and live iOS 26 Simulator (`iPhone 18 Pro` UIKit
  `xcodebuild test`).

### Changed
- Bumped workspace crates, npm packages (`@arca9/collab`, `@arca9/react`), and
  macOS utility metadata from `0.1.0-alpha.2` to `0.1.0-alpha.3`.

## [0.1.0-alpha.2] - 2026-12-04

Adds a headless Plate/Notion-class `contenteditable` rich-text editor in
`@arca9/react/blocks` (replacing `<textarea>` editing), atomic single-transaction
block editing commands, and automatic reconnection with JWT Room Ticket refresh
in `ArcaThinClient` / `ArcaThinReactStore`, with zero changes to frozen wire,
snapshot, C ABI, or golden-vector contracts.

### Added

#### Headless Rich-Text Editor (`@arca9/react/blocks`)
- **True `contenteditable` rich-text editing (`ArcaRichTextEditor`, `rich_text_dom.ts`):**
  Replaces `<textarea>` inside `ArcaBlockTextEditor` with a canonical
  `contenteditable="true"` surface preserving all 14 official marks, 4 inline
  void atoms (`core.mention`, `core.date`, `core.inline-equation`,
  `core.footnote-reference` as atomic `contentEditable="false"` 1-scalar tokens),
  surrogate-pair/emoji scalar mapping, IME composition safety (Spanish dead keys
  and CJK), and concurrent remote caret remapping.
- **Formatting shortcuts & collapsed-caret pending marks:** `Cmd/Ctrl+B` (bold),
  `I` (italic), `U` (underline), `E`/`` ` `` (code), `Shift+S`/`Shift+X`
  (strikethrough), `Z` / `Shift+Z` (undo/redo), plus `pendingMarks` applied on
  subsequent typing when the caret is collapsed.
- **Atomic block editing primitives on `ArcaBlockDataSource` (`data_source_ops.ts`, `editor_commands.ts`):**
  `setTextMark`, `clearTextMark`, `toggleTextMark`, `insertTextInline`,
  `createBlock`, `splitBlock` (`Enter`, preserving tail marks & inline atoms),
  `mergeWithPreviousBlock` (`Backspace` at offset `0`, outdenting/clearing
  lists/converting headings/merging blocks), `convertBlock`, `moveBlock` /
  `moveBlockByDelta` (`Alt+ArrowUp/Down`), `deleteBlock`, `indentBlock`
  (`Tab` / `Shift+Tab`), Markdown shortcuts (`# `..`###### `, `- `, `1. `,
  `[] `, `> `, `---`), cross-block Arrow navigation, and table/column editing
  (`addTableRow`, `deleteTableRow`, `addTableColumn`, `deleteTableColumn`,
  `toggleTableHeaderRow`, `addColumn`, `deleteColumn`). Executes as a single
  canonical `ChangeBody` and single undo step on embedded `ArcaReactStore` via
  `executeHostCommand(txHandle, command)` and via shared `undoGroup` on
  `ArcaThinReactStore`.
- **Headless host UI hooks (`editor_controller.ts`):** `onSelectionChange`
  (active marks, link href, `boundingRect`), `onSlashTrigger` (`/`),
  `onMentionTrigger` (`@`), `onPasteFiles`, `onPasteUrl`, rich HTML + URL-on-selection
  auto-link paste handling, and `onBeforeBlockDelete` block-locking guard.
- **Upgraded `Arca-9 Web Utility` & Playwright E2E suite:** Reference floating
  toolbar, `/` slash menu, `@` mention picker, and block/table controls in
  `apps/Arca9WebUtility/app.mjs`, verified by 10 live headless Chromium
  Playwright E2E flows in `apps/Arca9WebUtility/editor.playwright.mjs` with
  bit-for-bit two-replica WASM `stateHash` convergence.

#### Thin-Client Reconnection & Embedded Host Transactions (`@arca9/collab`, `@arca9/react`)
- **Automatic backoff reconnection & JWT ticket refresh (`ArcaThinClient`, `ArcaThinReactStore`):**
  Adds `autoReconnect`, `reconnectBaseDelayMs`, `reconnectMaxDelayMs`,
  `maxReconnectAttempts`, `maxTokenRefreshAttempts`, injectable `retryScheduler`,
  `reconnectCount` / `isReconnecting` / `reconnectAttempt` snapshot state,
  automatic mid-session `TokenExpired` refresh-reconnect with function ticket
  providers, proactive `refreshAndReconnect()`, clean timer cancellation on
  `disconnect()`/`dispose()`, and automatic `ArcaThinBlockDataSource` re-hydration
  on reconnect.
- **Embedded multi-step host transactions:** Exposes `executeHostCommand(txHandle, command)`
  on `ArcaDocumentSession` and `ArcaReactStore` wrapping the existing frozen
  WASM runtime entrypoint.
- **Thin-client & blocks purity preserved:** `@arca9/collab/client`,
  `@arca9/react/client`, and `@arca9/react/blocks` remain 100% free of WASM and
  `node:*` imports.

### Changed
- Bumped workspace crates, npm packages (`@arca9/collab`, `@arca9/react`), and
  macOS utility metadata from `0.1.0-alpha.1` to `0.1.0-alpha.2`.

## [0.1.0-alpha.1] - 2026-12-01

First public alpha release of **Arca-9**: a deterministic, provider-agnostic,
native-first collaborative backoffice engine with official Rust, Swift (macOS 26
/ iOS 26), TypeScript, and React integrators for human, multi-user, and AI agent
collaboration.

### Added

#### Core Rust Runtime & Canonical Contracts (`0.1.0-alpha.1`)
- **Deterministic replication kernel (`runtime/`):** 15 workspace crates at
  `0.1.0-alpha.1` implementing strict deterministic CBOR (`collab-codec`),
  domain-separated SHA-256 `ChangeId` / `KernelStateHash` / `SnapshotBlobHash`
  (`collab-types`), causal change DAGs and version summaries (`collab-history`),
  run-compressed FugueMax-equivalent `RText` with 14 inline marks, 4 inline atom
  kinds (`core.mention`, `core.date`, `core.inline-equation`,
  `core.footnote-reference`), durable gap anchors, and first-class replicated
  comment threads (`collab-text`, `collab-runtime`).
- **24-definition Plate-parity component kernel & manifest-only extensibility:**
  Content-addressed official component registry
  (`schemas/component-registry-official.json`, `ADR-0023`) covering 24 official
  block definitions across `core.generic.v1`, `core.dataset.v3`, and
  `core.derived-view.v1`, plus dynamic app-defined custom block registration via
  operation `131` (`AppendRegistryDefinitions`, `ADR-0022`) with zero Rust core
  or schema changes.
- **Sealed scopes, clean-genesis lineage & anchor-safe reapplication (`ADR-0026`):**
  Scope sealing (`SealRequest`), predecessor/successor lineage inspection
  (`LineageRequest` / `ScopeLineage`), and deterministic
  `successor-reapply-plan` compilation and execution (`PlanReapplyRequest` /
  `PlanReapplyResponse`).
- **Per-session undo/redo & R0 projection patch batches:** Isolated per-session
  undo/redo stacks (`undo`, `redo`, `closeUndoGroup`) and revisioned projection
  patch batches across Native C ABI v1.2 (`58` exports, `13` structs, `5`
  capability flags) and WebAssembly (`collab-wasm`).
- **Durable storage providers (`collab-provider`):** `MemoryProvider`,
  `FileSystemProvider` (with single-owner `.arca9-provider.lock` advisory
  locking and atomic `BATCH_BEGIN`/`BATCH_COMMIT` framing in `accepted.log`),
  and feature-gated `PostgresProvider` (default-on `postgres` feature, with
  `rustls` TLS `verify-full` / `require` / `prefer` / `disable` modes and
  configurable snapshot retention).
- **Primary server and replay binaries:** `arca9-relay` (`collab-ws`) and
  `arca9-replay` (`collab-debugger`).

#### ARM64 Hardware Acceleration & Multicore Relay Scaling
- **Hardware SHA-256 (`sha2 0.11`):** Runtime-dispatched ARMv8 SHA-256
  (`aarch64_sha2` via `cpufeatures`) with bit-for-bit cross-architecture hash
  identity across `x86_64` Linux, `aarch64` Linux, `aarch64` macOS/iOS,
  `wasm32-unknown-unknown`, and the independent Python golden oracle
  (`1,656/1,656` checks).
- **Apple `apple-a12` LSE codegen (`CArca9FFI.xcframework`):** 3-slice static
  XCFramework (`macos-arm64`, `ios-arm64`, `ios-arm64-simulator` at `minos 26.0`)
  targeting `apple-a12` on `aarch64-apple-ios`, verified via
  `tools/build_apple_xcframework.py --check --check-lse` (`162` LSE atomics, `0`
  LL/SC retry loops in workspace `collab_*` objects).
- **Codec and text fast paths:** Optimized deterministic CBOR encoding/decoding
  and `RText` UTF-8/UTF-16/scalar indexing while preserving frozen canonical
  hashes.
- **Multicore `arca9-relay` & PostgreSQL pooler compatibility:** Single-process
  `--multi-room` hosting (`MultiRoomWebSocketRelay`) with configurable
  `--max-rooms` (default `256`), `--blocking-permits` (default `64`), and
  `--postgres-pool-size` (default `8`). `PostgresProvider` executes all
  parameterized SQL via unnamed extended-protocol `query_typed*` /
  `execute_typed` calls and transaction-scoped `pg_advisory_xact_lock`, making
  it compatible out of the box with direct PostgreSQL, PgBouncer, and
  transaction-mode connection poolers such as Supavisor (port `6543`).
- **ARM64 Linux container image:** Multi-stage `deploy/Dockerfile.relay` with
  non-root `arca9` runtime user, fail-closed `--multi-room --require-auth`
  default, and configurable `RUSTFLAGS` for portable ARM64 (`+outline-atomics`)
  and Graviton/Ampere server fleets.

#### SPEC-013 v1 Agnostic Room Ticket Authentication & Authorization
- **Provider-agnostic JWT Room Tickets:** Compact `EdDSA` (Ed25519) and `HS256`
  verification in `collab-ws` / `arca9-relay` with JSON keyring `kid` rotation
  (`--auth-keyring-file`), environment-variable key loading
  (`--auth-ed25519-pubkey-env`, `--auth-hs256-secret-env`), inline Ed25519
  public keys (`--auth-ed25519-pubkey`), `--auth-issuer`, `--auth-audience`,
  `--auth-clock-skew-secs`, and fail-closed `--require-auth`.
- **Dual WebSocket upgrade carriers:** `Authorization: Bearer <jwt>` +
  `Sec-WebSocket-Protocol: arcanine.v4` for native/server clients, and
  `Sec-WebSocket-Protocol: arcanine.v4, arcanine.ticket.<jwt>` for browsers
  (echoing only `arcanine.v4` on HTTP `101`).
- **Pre-room-materialization tenant isolation & per-frame authorization:**
  Verifies `(document_id, scope_id)` and `read` permission before loading any
  room; enforces `read`, `write`, comment-only `comment`, same-document `seal`,
  and `presence` permissions per frame; proactively evicts active sessions on
  mid-session ticket expiry (`Nack("TokenExpired")` + `Close`).

#### Swift Integrator (`macOS 26.0` / `iOS 26.0`, `swift-tools-version: 6.2`)
- **`Arca9Client` (FFI-free pure Swift):** Foundation + CryptoKit + Observation
  thin client (`ArcaThinClient`, `@Observable @MainActor ArcaThinDocumentStore`,
  `ArcaWireFrame`, `ArcaHostCommandCodec`, `ArcaReadCodec`,
  `ArcaReapplyPlanCodec`, `ArcaRoomTicket`) verified with zero `CArca9FFI` or
  `arca_*` C ABI symbol references.
- **`Arca9SwiftUI` (embedded local-first + 24-block SwiftUI library):** Links
  statically against `CArca9FFI.xcframework` with off-main-thread
  `ArcaEngineExecutor` / `ArcaDocumentActor`, `@MainActor @Observable`
  `ArcaObservableDocument` with per-block `ArcaBlockProjection` isolation,
  AppKit/UIKit `ArcaNativeTextEditor` (all 14 marks, 4 inline atom kinds,
  comment threads, native `UndoManager`), `ArcaRelaySyncSession` with automatic
  catch-up and async `ticketProvider` refresh, and `ArcaDocumentView` +
  extensible `ArcaBlockRendererRegistry` rendering all 24 official blocks plus
  custom `131` blocks.
- **`Arca-9 Utility` (`apps/Arca9Utility`):** Native macOS 26 utility app
  (`Arca-9 Utility.app`, bundle ID `dev.arca9.utility`) featuring the Liquid
  Glass `AppIcon.icon`, deterministic `arca9-replay` cockpit, and live
  two-replica collaborative editor studio built via `./script/build_and_run.sh`.

#### TypeScript & React Integrators (`@arca9/collab`, `@arca9/react`)
- **`@arca9/collab` (`0.1.0-alpha.1`):** Dual-topology TypeScript SDK offering
  embedded WASM local-first sync (`@arca9/collab`, `@arca9/collab/browser`, Web
  Worker clients) and WASM-free thin-client access (`@arca9/collab/client`,
  including `ArcaThinClient`, CBOR/wire/host-command codecs, and the Plate.js
  v53 JSON `<->` Arca-9 bridge).
- **`@arca9/react` (`0.1.0-alpha.1`):** `ArcaReactStore` + hooks (`@arca9/react`),
  WASM-free `ArcaThinReactStore` + hooks (`@arca9/react/client`), and the
  WASM-free 24-block React library (`@arca9/react/blocks`) with
  `<ArcaDocumentView />`, per-block `React.memo` / `useSyncExternalStore`
  isolation, `ArcaBlockRendererRegistry`, `--arca-*` CSS custom property
  theming, and zero-inline-style `unstyled` mode for Tailwind or custom design
  systems.
- **`Arca-9 Web Utility` (`apps/Arca9WebUtility`):** Zero-bundler Node ESM web
  utility showcasing all 24 official blocks, custom `131` blocks, light/dark
  theme switching, live relay sync, and derived PNG favicon (`node
  apps/Arca9WebUtility/server.mjs`).

#### Documentation & Verification
- Complete developer guide in [`docs/getting-started.md`](docs/getting-started.md),
  updated [`README.md`](README.md), [`VISION.md`](VISION.md),
  [`docs/auth-room-tickets.md`](docs/auth-room-tickets.md),
  [`docs/arm64-builds.md`](docs/arm64-builds.md), and [`docs/ci.md`](docs/ci.md).
- Verified across all 6 conformance surfaces (Rust, C ABI, Rust WASM,
  TypeScript, React, SwiftUI) against all 3 conformance suites (`29` F1 digests,
  `54` `block-kernel-v4` items, `49` `catalog-parity-v1` multi-actor families /
  `618` permutations), plus `1,656/1,656` independent Python oracle checks and
  live iOS Simulator execution.

### Known Alpha Limitations

- **WinUI 3 connector:** Planned as an off-critical-path official connector and
  not included in `0.1.0-alpha.1`.
- **React inline text editing:** `<ArcaDocumentView isEditable />` in
  `@arca9/react/blocks` currently edits inline text via `<textarea>` while read
  rendering (`ArcaRichTextView`) renders all 14 official inline marks and all 4
  inline atom kinds. Full native rich-text editing is implemented in
  `Arca9SwiftUI` (`ArcaNativeTextEditor`).
- **TLS termination:** `arca9-relay` speaks plain `ws://` and expects TLS
  (`wss://`) termination at a reverse proxy, load balancer, or ingress
  controller in production.
- **Single-node relay:** `arca9-relay` supports single-room and single-process
  `--multi-room` deployments; distributed multi-node writer leases remain future
  work.
- **Frozen wire & internal identifiers:** To preserve canonical wire and golden
  vector compatibility throughout the `0.1.0-alpha.*` series, the following
  internal tokens intentionally retain their v1/v4 identifiers: WebSocket
  subprotocol `arcanine.v4`, browser ticket subprotocol prefix
  `arcanine.ticket.`, optional JWT header `typ` `"arcanine+jwt"`, C ABI header
  filename `arcanine_ffi.h`, benchmark harnesses (`arcanine-stress`,
  `arcanine-contract-bench`), and relay environment variables
  (`ARCANINE_DATABASE_URL`, `ARCANINE_RELAY_BIN`, `ARCANINE_TEST_DATABASE_URL`,
  and stdout readiness prefix `ARCANINE_RELAY_LISTENING`).
