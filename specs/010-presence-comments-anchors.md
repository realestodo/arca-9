# SPEC-010: Presence, Comments and Anchors

Status: Accepted
Depends on: SPEC-003, SPEC-005

## General anchor envelope

```text
Anchor {
  anchor_type
  target_scope
  target_component?
  payload
}
```

Supported initial anchor kinds:

- `text_point` (single `TextAnchor`);
- `text_range` (pair of `TextAnchor`s in one text).

Component, dataset cell, dataset record, dataset field, and chart datum anchors are deferred (ADR-0016, ADR-0023).

RText point payloads MUST use the exact `TextAnchor` form from SPEC-005:

```text
TextAnchor {
  text_id
  left
  right
  association: BeforeConcurrent | AfterConcurrent
}
```

A text range contains two text anchors and MAY retain selection direction separately for UI purposes.

## Anchor resolution states

- resolved;
- collapsed;
- orphaned;
- target not loaded;
- target inaccessible;
- invalid schema.

Resolution MUST be a deterministic function of accepted durable state plus access/loading context. Presence and wall-clock time MUST NOT alter the durable target.

## Comments

```text
CommentThread {
  comment_id
  anchor
  status          ; a register of candidates: OperationId -> Open | Resolved
  messages        ; OperationId -> { author, body }, at least one
  quoted_context?
  created_by
}
```

Comments are durable and replicated. Presence is not. ADR-0024 decision 5 is the
contract; this section states it for the runtime.

Three operations write a thread:

- `comment-create` (opcode `80`, ADR-0022 decision 1) carries the anchor, the initial
  status, exactly one initial message, the quoted context, and the creator, and no
  identity. The `comment_id` is derived from the `OperationId` of the creating
  operation (ADR-0022 decision 2.1): the first 16 bytes of
  `SHA-256(UTF8("collab-runtime/comment-id/v1") || 0x00 || canonical_cbor(operation-id))`.
  That `OperationId` also identifies the initial message and is the initial candidate
  of the status register (rule K1).
- `comment-append-message` (opcode `81`) adds one reply, identified by the
  `OperationId` of the operation. A reply is valid on an open and on a resolved thread
  (rule K2).
- `comment-set-status` (opcode `82`) writes the status register. Resolve and reopen are
  both writes of this register (rule K3).

No author chooses an identity, a replica that applies the operation derives the same
value, and the runtime reports the identity of a created thread in the commit result
and in its `CommentChanged` patch. A derived value that equals an existing thread
identity is structurally invalid.

The status is a causal register (ADR-0022 rules R1 to R3): its candidates are pairwise
concurrent, a write removes the candidates that it follows, and the visible status is
the value of the candidate with the greatest `OperationId`. Concurrent resolve and
reopen therefore converge on every replica in every delivery order. The messages are
kept by `OperationId`. Their display order is derived: a linear extension of the
happens-before relation of the operations that wrote them, computed by Kahn's algorithm
with the least `OperationId` first among the ready messages (rule K6, ADR-0018 section 3
step 2). The anchor is immutable (rule K4).

ADR-0022 rule T3 (SPEC-005 section 5.5) requires the creator of the text of an
operation 32, 33, 34, or 35 in the causal past of the operation or earlier in the same change.
By rule O4, operation 80 follows the same rule for the texts of both anchors, and
operations 81 and 82 require the operation 80 of their thread in the causal past of
the operation or earlier in the same change (rule K5). A change that breaks one of
these rules is never applied, whether or not the replica holds the thread: a replica that
receives it after its dependencies refuses it as structurally invalid, and a replica that held it
pending until its dependencies arrived quarantines it. The resulting state is the same on every
replica.

A snapshot holds each thread as
`[comment-id, anchor, status, messages, quoted-context, created-by]`, with `status` a
list of `[operation-id, status]` pairs and `messages` a list of
`[operation-id, [author, body]]` pairs, both ascending by `OperationId` and unique, and
with the threads sorted by `comment_id`. A snapshot is refused (rule K7) when the
identity of a thread is not the derivation of the operation that wrote one of its
messages; when an operation of a thread is not covered by the actor clock or is
recorded twice in the snapshot; when a reply or a status candidate does not follow the
creating operation; when two status candidates are causally comparable; or when the
creating operation does not follow the creator of the anchored text.

Text comments SHOULD use fixed range boundaries unless the user explicitly requests expanding behavior.

The runtime commands are `CreateTextComment` (an open thread with one initial message
on a text range), `AppendComment` (a reply), and `SetCommentStatus` (resolve or
reopen). The last two name the thread by its derived identity. They are refused with
an invalid range when the replica does not hold the thread, and a reply with an empty
body is refused the same way. Each of the three reports one `CommentChanged` patch for
the thread. The runtime resolves the thread through the current RText anchors and
persists it in canonical snapshots. Reattaching a thread, access-aware resolution
states, undo of comment operations, and presence transport remain separate commands
or subsystems. All bindings and thin clients read comment identities (`read-query` `[4]`)
and complete comment views (`read-query` `[5, comment-id]`, returning the
`comment-view` tuple `[comment_id, text_id, [start, end], status, messages, quoted_context, created_by]`:
comment identity, anchored `text_id`, resolved scalar range `[start, end]`, visible
status, Kahn-ordered messages, quoted context, and creator) via
`DocumentRuntime::read`, `arca_runtime_read`, WASM `read`, and relay `ReadRequest` /
`ReadResponse`.

When anchored content is deleted, the thread MUST remain addressable and become collapsed or orphaned according to the target anchor rules. A thread created on a collapsed range stays addressable when text is later inserted at its position, locally or concurrently, and resolves as collapsed per SPEC-005 section 11. A thread MAY be reattached by an explicit command.

`quoted_context` is recovery and display context; it is not the source of anchor truth.

## Presence

```text
PresenceState {
  session_id
  principal
  active_scope?
  selection?
  viewport?
  typing?
  custom?
  expires_at
}
```

Presence updates are replaceable by session ID, rate-limited and excluded from snapshots and change history.

## Selection mapping

A host selection is converted to durable anchors before asynchronous merge work. After local or remote changes, the runtime resolves those anchors and emits a mapped selection.

IME composition MAY remain local ephemeral state until committed. Remote patches touching an active composition range MUST be mediated by the native adapter rather than directly mutating platform composition state.
