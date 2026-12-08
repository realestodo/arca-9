//! Host commands (RM4.5 R4, ADR-0022 decision 5, remediation brief decision D1): the closed grammar
//! of the generic write commands that the native C ABI and the WASM binding accept as canonical
//! CBOR, and the created-identities list that every commit and step result carries.
//!
//! The grammar is the `host-command` and `created-identities` rules of
//! `schemas/wire-protocol.cddl`:
//!
//! ```text
//! host-step-command = [tag, payload]        ; tags 1 to 13 and 15 to 18, one per generic command
//! host-transaction  = [14, [+ host-step-command]]
//! created-identities = [* [kind, id16]]     ; 0 component, 1 owned text, 2 comment, 3 root text
//! ```
//!
//! A host command names existing identities only. A creating command reports the identities that
//! it creates in the commit or step result, and a later command of the same transaction names them
//! from that result (ADR-0022 rule I4). The decoder is strict: it accepts only one definite
//! canonical CBOR item under the change limits, so a codec failure is `Codec` or `LimitExceeded`
//! and any grammar failure afterwards is `Structural` (or the identifier and range class of the
//! shared codec), which the bindings report through their existing status codes.

use super::*;
use collab_types::{
    Command, CommentId, ComponentLifecycleKind, CreatedIdentity, KernelStateHash,
    TransactionPrecondition,
};

/// Tags of the step commands, in command order (ADR-0022 decisions 5 and 2.3, ADR-0024 decision 1,
/// ADR-0027): InsertText, DeleteText, SetMark, ClearMark, CreateComment, CreateComponent, SetField,
/// AppendRegistryDefinitions, AttachComponent, MoveComponent, DetachComponent,
/// TombstoneComponent, RestoreComponent, CreateRootText, InsertInline, AppendComment,
/// SetCommentStatus, and SetScopePolicy. Tag 14 is the transaction tag, so the root text command
/// took tag 15 and no existing tag moved, the inline command took tag 16, comment reply/status
/// took tags 17 and 18, and SetScopePolicy took tag 19.
pub const HOST_COMMAND_STEP_TAGS: [u64; 18] = [
    1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 15, 16, 17, 18, 19,
];

/// Tag of a host transaction: an atomic batch of step commands, applied as one change.
pub const HOST_COMMAND_TRANSACTION_TAG: u64 = 14;

/// Tag of a conditional host transaction (`ADR-0029` Item 4): `[20, [preconditions, commands]]`.
pub const HOST_COMMAND_CONDITIONAL_TRANSACTION_TAG: u64 = 20;

/// Maximum number of preconditions permitted on a single conditional host transaction or
/// `ConditionalChangeBatch` (`ADR-0029` Item 4).
pub const MAX_HOST_PRECONDITIONS: usize = 64;

const TAG_INSERT_TEXT: u64 = 1;
const TAG_DELETE_TEXT: u64 = 2;
const TAG_SET_MARK: u64 = 3;
const TAG_CLEAR_MARK: u64 = 4;
const TAG_CREATE_COMMENT: u64 = 5;
const TAG_CREATE_COMPONENT: u64 = 6;
const TAG_SET_FIELD: u64 = 7;
const TAG_APPEND_REGISTRY_DEFINITIONS: u64 = 8;
const TAG_ATTACH_COMPONENT: u64 = 9;
const TAG_MOVE_COMPONENT: u64 = 10;
const TAG_DETACH_COMPONENT: u64 = 11;
const TAG_TOMBSTONE_COMPONENT: u64 = 12;
const TAG_RESTORE_COMPONENT: u64 = 13;
const TAG_CREATE_ROOT_TEXT: u64 = 15;
const TAG_INSERT_INLINE: u64 = 16;
const TAG_APPEND_COMMENT: u64 = 17;
const TAG_SET_COMMENT_STATUS: u64 = 18;
const TAG_SET_SCOPE_POLICY: u64 = 19;

/// One decoded host command: a step command (one operation or more, applied inside an open
/// transaction or as a one-command transaction), an atomic transaction of step commands, or a
/// conditional transaction gated by `1..=64` preconditions (`ADR-0029` Item 4).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostCommand {
    Step(Command),
    Transaction(Vec<Command>),
    ConditionalTransaction {
        preconditions: Vec<TransactionPrecondition>,
        commands: Vec<Command>,
    },
}

impl HostCommand {
    /// Returns the inner step commands in execution order (used by `SPEC-013` comment-only and
    /// structural permission inspections so tag 20 is inspected identically to tag 14).
    pub fn step_commands(&self) -> &[Command] {
        match self {
            Self::Step(command) => std::slice::from_ref(command),
            Self::Transaction(commands) | Self::ConditionalTransaction { commands, .. } => {
                commands.as_slice()
            }
        }
    }

    /// Returns the transaction preconditions carried by this host command (empty for `Step` and
    /// unconditional `Transaction`).
    pub fn preconditions(&self) -> &[TransactionPrecondition] {
        match self {
            Self::Step(_) | Self::Transaction(_) => &[],
            Self::ConditionalTransaction { preconditions, .. } => preconditions.as_slice(),
        }
    }

    /// Consumes this host command into `(preconditions, commands)`.
    pub fn into_parts(self) -> (Vec<TransactionPrecondition>, Vec<Command>) {
        match self {
            Self::Step(command) => (Vec::new(), vec![command]),
            Self::Transaction(commands) => (Vec::new(), commands),
            Self::ConditionalTransaction {
                preconditions,
                commands,
            } => (preconditions, commands),
        }
    }
}

/// Encodes a host command as canonical CBOR.
pub fn encode_host_command(command: &HostCommand) -> Result<Vec<u8>> {
    match command {
        HostCommand::Step(command) => encode_host_step(command),
        HostCommand::Transaction(commands) => encode_host_transaction(commands),
        HostCommand::ConditionalTransaction {
            preconditions,
            commands,
        } => encode_host_conditional_transaction(preconditions, commands),
    }
}

/// Encodes one step command as canonical CBOR. A command that is not a host command (the typed
/// block, dataset, and view commands and the anchored text commands) is `Structural`.
pub fn encode_host_step(command: &Command) -> Result<Vec<u8>> {
    encode(&host_step_to_cbor(command)?).map_err(codec_error)
}

/// Encodes a non-empty list of step commands as one host transaction.
pub fn encode_host_transaction(commands: &[Command]) -> Result<Vec<u8>> {
    if commands.is_empty() {
        return Err(CollabError::Structural(
            "a host transaction holds at least one command".into(),
        ));
    }
    let steps = commands
        .iter()
        .map(host_step_to_cbor)
        .collect::<Result<Vec<_>>>()?;
    encode(&CborValue::Array(vec![
        CborValue::Int(i128::from(HOST_COMMAND_TRANSACTION_TAG)),
        CborValue::Array(steps),
    ]))
    .map_err(codec_error)
}

/// Encodes a conditional host transaction (`[20, [preconditions, commands]]`, `ADR-0029` Item 4).
pub fn encode_host_conditional_transaction(
    preconditions: &[TransactionPrecondition],
    commands: &[Command],
) -> Result<Vec<u8>> {
    if preconditions.is_empty() || preconditions.len() > MAX_HOST_PRECONDITIONS {
        return Err(CollabError::Structural(format!(
            "a conditional host transaction holds 1..={MAX_HOST_PRECONDITIONS} preconditions"
        )));
    }
    if commands.is_empty() {
        return Err(CollabError::Structural(
            "a conditional host transaction holds at least one command".into(),
        ));
    }
    let encoded_preconditions = preconditions
        .iter()
        .map(host_precondition_to_cbor)
        .collect::<Result<Vec<_>>>()?;
    let steps = commands
        .iter()
        .map(host_step_to_cbor)
        .collect::<Result<Vec<_>>>()?;
    encode(&CborValue::Array(vec![
        CborValue::Int(i128::from(HOST_COMMAND_CONDITIONAL_TRANSACTION_TAG)),
        CborValue::Array(vec![
            CborValue::Array(encoded_preconditions),
            CborValue::Array(steps),
        ]),
    ]))
    .map_err(codec_error)
}

/// Encodes one `host-precondition` (tags `0..=7`, `ADR-0029` Item 4) as a canonical [`CborValue`].
pub fn host_precondition_to_cbor(precondition: &TransactionPrecondition) -> Result<CborValue> {
    Ok(match precondition {
        TransactionPrecondition::FrontierEquals(heads) => CborValue::Array(vec![
            CborValue::Int(0),
            CborValue::Array(heads.iter().map(CborId::to_cbor).collect()),
        ]),
        TransactionPrecondition::StateHashEquals(hash) => {
            CborValue::Array(vec![CborValue::Int(1), hash.to_cbor()])
        }
        TransactionPrecondition::TextEquals { text_id, expected } => CborValue::Array(vec![
            CborValue::Int(2),
            text_id.to_cbor(),
            CborValue::Text(expected.clone()),
        ]),
        TransactionPrecondition::TextHashEquals {
            text_id,
            expected_sha256,
        } => CborValue::Array(vec![
            CborValue::Int(3),
            text_id.to_cbor(),
            CborValue::Bytes(expected_sha256.to_vec()),
        ]),
        TransactionPrecondition::ComponentLifecycle {
            component_id,
            expected,
        } => {
            let Some(state) = expected else {
                return Err(CollabError::Structural(
                    "host-precondition component-lifecycle requires 0 (Attached), 1 (Detached), or 2 (Tombstoned)"
                        .into(),
                ));
            };
            CborValue::Array(vec![
                CborValue::Int(4),
                component_id.to_cbor(),
                CborValue::Int(i128::from(state.kind().as_code())),
            ])
        }
        TransactionPrecondition::ComponentLifecycleKind {
            component_id,
            expected,
        } => CborValue::Array(vec![
            CborValue::Int(4),
            component_id.to_cbor(),
            CborValue::Int(i128::from(expected.as_code())),
        ]),
        TransactionPrecondition::FieldValueEquals {
            component_id,
            field,
            key,
            expected,
        } => {
            validate_field_name(field)?;
            CborValue::Array(vec![
                CborValue::Int(5),
                component_id.to_cbor(),
                CborValue::Text(field.clone()),
                key.as_ref()
                    .map_or(CborValue::Null, |k| CborValue::Text(k.clone())),
                mark_value_to_cbor(expected)?,
            ])
        }
        TransactionPrecondition::SlotChildrenEquals {
            target,
            expected_children,
        } => CborValue::Array(vec![
            CborValue::Int(6),
            placement_target_to_cbor(target),
            CborValue::Array(expected_children.iter().map(CborId::to_cbor).collect()),
        ]),
        TransactionPrecondition::SubtreeHashEquals {
            component_id,
            include_texts,
            include_comments,
            max_depth,
            expected_subtree_sha256,
        } => CborValue::Array(vec![
            CborValue::Int(7),
            component_id.to_cbor(),
            CborValue::Bool(*include_texts),
            CborValue::Bool(*include_comments),
            max_depth.map_or(CborValue::Null, |depth| CborValue::Int(i128::from(depth))),
            CborValue::Bytes(expected_subtree_sha256.to_vec()),
        ]),
    })
}

/// Decodes one `host-precondition` (tags `0..=7`, `ADR-0029` Item 4) from a canonical [`CborValue`].
pub fn host_precondition_from_cbor(value: CborValue) -> Result<TransactionPrecondition> {
    let items = expect_array_min(value, 2, "host-precondition").map_err(codec_error)?;
    let len = items.len();
    let mut iter = items.into_iter();
    let tag = expect_u64(take(&mut iter), "host-precondition-tag").map_err(codec_error)?;
    match (tag, len) {
        (0, 2) => {
            let CborValue::Array(raw_heads) = take(&mut iter) else {
                return Err(CollabError::Structural(
                    "frontier precondition heads must be an array".into(),
                ));
            };
            let mut heads = BTreeSet::new();
            let mut prev: Option<ChangeId> = None;
            for raw in raw_heads {
                let id = ChangeId::from_cbor_as(raw, "precondition-frontier-change-id")?;
                if prev.is_some_and(|p| p >= id) {
                    return Err(CollabError::Structural(
                        "frontier precondition heads must be strictly ascending".into(),
                    ));
                }
                prev = Some(id);
                heads.insert(id);
            }
            Ok(TransactionPrecondition::FrontierEquals(heads))
        }
        (1, 2) => Ok(TransactionPrecondition::StateHashEquals(
            KernelStateHash::from_cbor_as(take(&mut iter), "precondition-state-hash")?,
        )),
        (2, 3) => {
            let text_id = TextId::from_cbor_as(take(&mut iter), "precondition-text-id")?;
            let expected =
                expect_text(take(&mut iter), "precondition-text-expected").map_err(codec_error)?;
            Ok(TransactionPrecondition::TextEquals { text_id, expected })
        }
        (3, 3) => {
            let text_id = TextId::from_cbor_as(take(&mut iter), "precondition-text-hash-id")?;
            let raw_hash =
                expect_bytes(take(&mut iter), "precondition-text-sha256").map_err(codec_error)?;
            let expected_sha256: [u8; 32] =
                raw_hash
                    .as_slice()
                    .try_into()
                    .map_err(|_| CollabError::InvalidIdLength {
                        expected: 32,
                        actual: raw_hash.len(),
                    })?;
            Ok(TransactionPrecondition::TextHashEquals {
                text_id,
                expected_sha256,
            })
        }
        (4, 3) => {
            let component_id =
                ComponentId::from_cbor_as(take(&mut iter), "precondition-lifecycle-component")?;
            let raw_kind =
                expect_u64(take(&mut iter), "precondition-lifecycle-kind").map_err(codec_error)?;
            let expected = u8::try_from(raw_kind)
                .ok()
                .and_then(ComponentLifecycleKind::from_code)
                .ok_or_else(|| {
                    CollabError::Structural(
                        "precondition component-lifecycle must be 0, 1, or 2".into(),
                    )
                })?;
            Ok(TransactionPrecondition::ComponentLifecycleKind {
                component_id,
                expected,
            })
        }
        (5, 5) => {
            let component_id =
                ComponentId::from_cbor_as(take(&mut iter), "precondition-field-component")?;
            let field = field_name_from_cbor(take(&mut iter))?;
            let key = match take(&mut iter) {
                CborValue::Null => None,
                other => Some(expect_text(other, "precondition-field-key").map_err(codec_error)?),
            };
            let expected = mark_value_from_cbor(take(&mut iter))?;
            Ok(TransactionPrecondition::FieldValueEquals {
                component_id,
                field,
                key,
                expected,
            })
        }
        (6, 3) => {
            let target = placement_target_from_cbor(take(&mut iter))?;
            let CborValue::Array(raw_children) = take(&mut iter) else {
                return Err(CollabError::Structural(
                    "slot-children precondition expected list must be an array".into(),
                ));
            };
            let expected_children = raw_children
                .into_iter()
                .map(|item| ComponentId::from_cbor_as(item, "precondition-slot-child"))
                .collect::<Result<Vec<_>>>()?;
            Ok(TransactionPrecondition::SlotChildrenEquals {
                target,
                expected_children,
            })
        }
        (7, 6) => {
            let component_id =
                ComponentId::from_cbor_as(take(&mut iter), "precondition-subtree-component")?;
            let CborValue::Bool(include_texts) = take(&mut iter) else {
                return Err(CollabError::Structural(
                    "subtree precondition include-texts must be a bool".into(),
                ));
            };
            let CborValue::Bool(include_comments) = take(&mut iter) else {
                return Err(CollabError::Structural(
                    "subtree precondition include-comments must be a bool".into(),
                ));
            };
            let max_depth = match take(&mut iter) {
                CborValue::Null => None,
                other => {
                    Some(expect_u64(other, "precondition-subtree-max-depth").map_err(codec_error)?)
                }
            };
            let raw_hash = expect_bytes(take(&mut iter), "precondition-subtree-sha256")
                .map_err(codec_error)?;
            let expected_subtree_sha256: [u8; 32] =
                raw_hash
                    .as_slice()
                    .try_into()
                    .map_err(|_| CollabError::InvalidIdLength {
                        expected: 32,
                        actual: raw_hash.len(),
                    })?;
            Ok(TransactionPrecondition::SubtreeHashEquals {
                component_id,
                include_texts,
                include_comments,
                max_depth,
                expected_subtree_sha256,
            })
        }
        _ => Err(CollabError::Structural(
            "a host precondition is one of the eight tagged forms (0..=7)".into(),
        )),
    }
}

/// Encodes one `host-precondition` as canonical CBOR bytes.
pub fn encode_host_precondition(precondition: &TransactionPrecondition) -> Result<Vec<u8>> {
    encode(&host_precondition_to_cbor(precondition)?).map_err(codec_error)
}

/// Strictly decodes one `host-precondition` from canonical CBOR bytes.
pub fn decode_host_precondition(bytes: &[u8]) -> Result<TransactionPrecondition> {
    let value = decode_host_bytes(bytes)?;
    host_precondition_from_cbor(value).map_err(grammar_error)
}

/// Maximum CBOR byte length of a streamed bulk host-command upload (ADR-0029 Item 7).
pub const MAX_BULK_HOST_COMMAND_BYTES: usize = 16 * collab_codec::MIB;
/// Maximum step commands allowed in a streamed bulk host-command upload (ADR-0029 Item 7).
pub const MAX_BULK_HOST_COMMAND_OPS: usize = 65_536;

/// Decodes one host command: a step command, an unconditional transaction, or a conditional
/// transaction.
pub fn decode_host_command(bytes: &[u8]) -> Result<HostCommand> {
    decode_host_command_with_limits(bytes, DecodeLimits::change(collab_codec::MIB))
}

/// Decodes one host command under caller-supplied CBOR [`DecodeLimits`] (ADR-0029 Item 7 bulk
/// uploads up to 16 MiB / 65,536 operations without relaxing [`DecodeLimits::change`]).
pub fn decode_host_command_with_limits(bytes: &[u8], limits: DecodeLimits) -> Result<HostCommand> {
    let value = decode_canonical_with_limits(bytes, limits).map_err(CollabError::from)?;
    host_command_from_cbor(value).map_err(grammar_error)
}

/// Decodes one bulk host command up to [`MAX_BULK_HOST_COMMAND_BYTES`] (16 MiB) and
/// [`MAX_BULK_HOST_COMMAND_OPS`] (65,536 step commands) without changing [`DecodeLimits::change`].
pub fn decode_bulk_host_command(bytes: &[u8]) -> Result<HostCommand> {
    let limits = DecodeLimits {
        max_input_bytes: MAX_BULK_HOST_COMMAND_BYTES,
        max_depth: 64,
        max_total_values: 2_097_152,
        max_array_entries: MAX_BULK_HOST_COMMAND_OPS,
        max_map_entries: 16_384,
        max_byte_string_bytes: MAX_BULK_HOST_COMMAND_BYTES,
        max_text_string_bytes: MAX_BULK_HOST_COMMAND_BYTES,
        max_total_payload_bytes: MAX_BULK_HOST_COMMAND_BYTES,
    };
    let command = decode_host_command_with_limits(bytes, limits)?;
    let op_count = command.step_commands().len();
    if op_count > MAX_BULK_HOST_COMMAND_OPS {
        return Err(CollabError::LimitExceeded {
            limit: collab_types::LimitKind::CborArrayEntries,
            actual: op_count as u64,
            maximum: MAX_BULK_HOST_COMMAND_OPS as u64,
        });
    }
    Ok(command)
}

/// Decodes one step command. A transaction or conditional transaction is `Structural`: a batch is
/// one atomic change and cannot run as a step inside an open transaction.
pub fn decode_host_step(bytes: &[u8]) -> Result<Command> {
    match decode_host_command(bytes)? {
        HostCommand::Step(command) => Ok(command),
        HostCommand::Transaction(_) | HostCommand::ConditionalTransaction { .. } => Err(
            CollabError::Structural("a host transaction is not a step command".into()),
        ),
    }
}

/// Decodes one step command up to [`MAX_BULK_HOST_COMMAND_BYTES`] (16 MiB), matching
/// [`decode_bulk_host_command`] while rejecting tag-14 transactions and tag-20 conditional
/// transactions as `Structural`.
///
/// Used by embedded `execute_host_command` entrypoints so large single steps (such as a >1 MiB
/// `InsertText` committed via `commit_transaction_chunked`) work cleanly without relaxing
/// [`decode_host_step`] or single-change `MAX_CHANGE_BYTES_V1`.
pub fn decode_bulk_host_step(bytes: &[u8]) -> Result<Command> {
    match decode_bulk_host_command(bytes)? {
        HostCommand::Step(command) => Ok(command),
        HostCommand::Transaction(_) | HostCommand::ConditionalTransaction { .. } => Err(
            CollabError::Structural("a host transaction is not a step command".into()),
        ),
    }
}

/// Encodes the identities that a commit or step created, in creation order: `[* [kind, id16]]`
/// with kind 0 for a component, 1 for an owned text, 2 for a comment, and 3 for a root text.
pub fn encode_created_identities(created: &[CreatedIdentity]) -> Result<Vec<u8>> {
    let entries = created
        .iter()
        .map(|identity| {
            let (kind, bytes) = match identity {
                CreatedIdentity::Component(id) => (0, id.to_cbor()),
                CreatedIdentity::Text(id) => (1, id.to_cbor()),
                CreatedIdentity::Comment(id) => (2, id.to_cbor()),
                CreatedIdentity::RootText(id) => (3, id.to_cbor()),
            };
            CborValue::Array(vec![CborValue::Int(kind), bytes])
        })
        .collect();
    encode(&CborValue::Array(entries)).map_err(codec_error)
}

/// Decodes a created-identities list. The list is closed: four kinds, 16-byte identifiers, and
/// no other shape. Uses [`DecodeLimits::snapshot`] (`64 MiB` / `262,144` array entries /
/// `1,048,576` values, matching [`collab_types::Patch::decode_list_v1`]) so bulk and chunked
/// commits creating more than `16,384` identities decode cleanly without hitting the single-change
/// `DecodeLimits::change` array-entry cap.
pub fn decode_created_identities(bytes: &[u8]) -> Result<Vec<CreatedIdentity>> {
    let value = decode_canonical_with_limits(bytes, DecodeLimits::snapshot(64 * collab_codec::MIB))
        .map_err(CollabError::from)?;
    let CborValue::Array(entries) = value else {
        return Err(grammar_error(CollabError::Codec(
            "created-identities must be an array".into(),
        )));
    };
    entries
        .into_iter()
        .map(|entry| created_identity_from_cbor(entry).map_err(grammar_error))
        .collect()
}

fn decode_host_bytes(bytes: &[u8]) -> Result<CborValue> {
    decode_canonical_with_limits(bytes, DecodeLimits::change(collab_codec::MIB))
        .map_err(CollabError::from)
}

/// The decoded bytes were canonical CBOR, so a later codec shape failure is a grammar failure.
fn grammar_error(error: CollabError) -> CollabError {
    match error {
        CollabError::Codec(message) => CollabError::Structural(message),
        other => other,
    }
}

fn created_identity_from_cbor(value: CborValue) -> Result<CreatedIdentity> {
    let mut items = expect_array(value, 2, "created-identity")
        .map_err(codec_error)?
        .into_iter();
    let kind = expect_u64(take(&mut items), "created-kind").map_err(codec_error)?;
    let id = take(&mut items);
    match kind {
        0 => Ok(CreatedIdentity::Component(ComponentId::from_cbor_as(
            id,
            "created-component-id",
        )?)),
        1 => Ok(CreatedIdentity::Text(TextId::from_cbor_as(
            id,
            "created-text-id",
        )?)),
        2 => Ok(CreatedIdentity::Comment(CommentId::from_cbor_as(
            id,
            "created-comment-id",
        )?)),
        3 => Ok(CreatedIdentity::RootText(TextId::from_cbor_as(
            id,
            "created-root-text-id",
        )?)),
        _ => Err(CollabError::Structural(
            "created-kind must be 0, 1, 2, or 3".into(),
        )),
    }
}

/// An anchored text command names text atoms, not scalar indices, so it is an in-process
/// authoring command and not a host command (every other `Command` is one).
fn not_a_host_command() -> CollabError {
    CollabError::Structural("an anchored text command is not a host command".into())
}

fn step(tag: u64, payload: Vec<CborValue>) -> CborValue {
    CborValue::Array(vec![
        CborValue::Int(i128::from(tag)),
        CborValue::Array(payload),
    ])
}

fn index(value: usize) -> CborValue {
    CborValue::Int(value as i128)
}

fn host_step_to_cbor(command: &Command) -> Result<CborValue> {
    Ok(match command {
        Command::InsertText {
            text_id,
            scalar_index,
            text,
        } => step(
            TAG_INSERT_TEXT,
            vec![
                text_id.to_cbor(),
                index(*scalar_index),
                CborValue::Text(text.clone()),
            ],
        ),
        // The payload of InsertText with the text replaced by the kind and the value (ADR-0024
        // decision 1): the position fields are the same.
        Command::InsertInline {
            text_id,
            scalar_index,
            kind,
            value,
        } => step(
            TAG_INSERT_INLINE,
            vec![
                text_id.to_cbor(),
                index(*scalar_index),
                CborValue::Text(kind.id().to_owned()),
                canonical_value_to_cbor(value)?,
            ],
        ),
        Command::DeleteText {
            text_id,
            start_scalar,
            end_scalar,
        } => step(
            TAG_DELETE_TEXT,
            vec![text_id.to_cbor(), index(*start_scalar), index(*end_scalar)],
        ),
        Command::SetMark {
            text_id,
            start_scalar,
            end_scalar,
            key,
            value,
            boundary_mode,
        } => step(
            TAG_SET_MARK,
            vec![
                text_id.to_cbor(),
                index(*start_scalar),
                index(*end_scalar),
                CborValue::Text(key.clone()),
                canonical_value_to_cbor(value)?,
                CborValue::Int(i128::from(mark_boundary_mode_to_u64(*boundary_mode))),
            ],
        ),
        Command::ClearMark {
            text_id,
            start_scalar,
            end_scalar,
            key,
            boundary_mode,
        } => step(
            TAG_CLEAR_MARK,
            vec![
                text_id.to_cbor(),
                index(*start_scalar),
                index(*end_scalar),
                CborValue::Text(key.clone()),
                CborValue::Int(i128::from(mark_boundary_mode_to_u64(*boundary_mode))),
            ],
        ),
        Command::CreateTextComment {
            text_id,
            start_scalar,
            end_scalar,
            body,
            created_by,
            quoted_context,
        } => step(
            TAG_CREATE_COMMENT,
            vec![
                text_id.to_cbor(),
                index(*start_scalar),
                index(*end_scalar),
                CborValue::Text(body.clone()),
                metadata_value_to_cbor(created_by),
                quoted_context
                    .as_ref()
                    .map_or(CborValue::Null, |context| CborValue::Text(context.clone())),
            ],
        ),
        Command::AppendComment {
            comment_id,
            body,
            author,
        } => step(
            TAG_APPEND_COMMENT,
            vec![
                comment_id.to_cbor(),
                CborValue::Text(body.clone()),
                metadata_value_to_cbor(author),
            ],
        ),
        Command::SetCommentStatus { comment_id, status } => step(
            TAG_SET_COMMENT_STATUS,
            vec![
                comment_id.to_cbor(),
                CborValue::Int(i128::from(crate::comment_status_to_u64(*status))),
            ],
        ),
        Command::CreateComponent {
            definition,
            initial_fields,
            references,
        } => {
            // The payload is the payload of operation 129 (ADR-0022 decision 2), byte for byte.
            let operation = operation_to_cbor(&Operation::ComponentCreate(ComponentCreate {
                definition: definition.clone(),
                initial_fields: initial_fields.clone(),
                references: references.clone(),
            }))?;
            step(TAG_CREATE_COMPONENT, operation_payload_items(operation)?)
        }
        Command::SetField {
            component_id,
            field,
            key,
            value,
        } => {
            // The payload is the payload of operation 130 (ADR-0022 decision 3), byte for byte.
            let operation = operation_to_cbor(&Operation::ComponentSetField(ComponentSetField {
                component_id: *component_id,
                field: field.clone(),
                key: key.clone(),
                value: value.clone(),
            }))?;
            step(TAG_SET_FIELD, operation_payload_items(operation)?)
        }
        Command::AppendRegistryDefinitions { definitions } => step(
            TAG_APPEND_REGISTRY_DEFINITIONS,
            vec![CborValue::Array(
                definitions
                    .iter()
                    .map(canonical_value_to_cbor)
                    .collect::<Result<Vec<_>>>()?,
            )],
        ),
        Command::AttachComponent {
            component_id,
            target,
            before,
            after,
        } => placement_step(TAG_ATTACH_COMPONENT, *component_id, target, *before, *after),
        Command::MoveComponent {
            component_id,
            target,
            before,
            after,
        } => placement_step(TAG_MOVE_COMPONENT, *component_id, target, *before, *after),
        Command::DetachComponent { component_id } => {
            step(TAG_DETACH_COMPONENT, vec![component_id.to_cbor()])
        }
        Command::TombstoneComponent { component_id } => {
            step(TAG_TOMBSTONE_COMPONENT, vec![component_id.to_cbor()])
        }
        Command::RestoreComponent {
            component_id,
            target,
            before,
            after,
        } => placement_step(
            TAG_RESTORE_COMPONENT,
            *component_id,
            target,
            *before,
            *after,
        ),
        // The payload is empty: the host names no identity (ADR-0022 decision 2.3).
        Command::CreateRootText => step(TAG_CREATE_ROOT_TEXT, Vec::new()),
        Command::SetScopePolicy(policy) => step(
            TAG_SET_SCOPE_POLICY,
            vec![scope_policy_v1_to_cbor(&policy.clone().normalized()?)?],
        ),
        Command::AnchoredText(_) => return Err(not_a_host_command()),
    })
}

fn placement_step(
    tag: u64,
    component_id: ComponentId,
    target: &PlacementTarget,
    before: collab_types::BlockRef,
    after: collab_types::BlockRef,
) -> CborValue {
    step(
        tag,
        vec![
            component_id.to_cbor(),
            placement_target_to_cbor(target),
            block_ref_to_cbor(before),
            block_ref_to_cbor(after),
        ],
    )
}

/// The elements of the payload of an operation `[opcode, [payload...]]`.
fn operation_payload_items(operation: CborValue) -> Result<Vec<CborValue>> {
    let mut items = expect_array(operation, 2, "operation").map_err(codec_error)?;
    let payload = pop(&mut items);
    match payload {
        CborValue::Array(payload) => Ok(payload),
        _ => Err(CollabError::Structural("operation payload".into())),
    }
}

fn host_command_from_cbor(value: CborValue) -> Result<HostCommand> {
    let mut items = expect_array(value, 2, "host-command")
        .map_err(codec_error)?
        .into_iter();
    let tag = expect_u64(take(&mut items), "host-command-tag").map_err(codec_error)?;
    let payload = take(&mut items);
    if tag == HOST_COMMAND_TRANSACTION_TAG {
        let commands = match payload {
            CborValue::Array(commands) if !commands.is_empty() => commands,
            _ => {
                return Err(CollabError::Structural(
                    "a host transaction holds a non-empty array of commands".into(),
                ))
            }
        };
        return commands
            .into_iter()
            .map(host_step_from_cbor_value)
            .collect::<Result<Vec<_>>>()
            .map(HostCommand::Transaction);
    }
    if tag == HOST_COMMAND_CONDITIONAL_TRANSACTION_TAG {
        let mut pair = expect_array(payload, 2, "host-conditional-transaction")
            .map_err(codec_error)?
            .into_iter();
        let raw_preconditions = match take(&mut pair) {
            CborValue::Array(list) if !list.is_empty() && list.len() <= MAX_HOST_PRECONDITIONS => {
                list
            }
            _ => {
                return Err(CollabError::Structural(format!(
                "a conditional host transaction holds 1..={MAX_HOST_PRECONDITIONS} preconditions"
            )))
            }
        };
        let raw_commands = match take(&mut pair) {
            CborValue::Array(commands) if !commands.is_empty() => commands,
            _ => {
                return Err(CollabError::Structural(
                    "a conditional host transaction holds a non-empty array of commands".into(),
                ))
            }
        };
        let preconditions = raw_preconditions
            .into_iter()
            .map(host_precondition_from_cbor)
            .collect::<Result<Vec<_>>>()?;
        let commands = raw_commands
            .into_iter()
            .map(host_step_from_cbor_value)
            .collect::<Result<Vec<_>>>()?;
        return Ok(HostCommand::ConditionalTransaction {
            preconditions,
            commands,
        });
    }
    host_step_from_payload(tag, payload).map(HostCommand::Step)
}

/// One member of a transaction: a step command, never a nested transaction or conditional
/// transaction.
fn host_step_from_cbor_value(value: CborValue) -> Result<Command> {
    match host_command_from_cbor(value)? {
        HostCommand::Step(command) => Ok(command),
        HostCommand::Transaction(_) | HostCommand::ConditionalTransaction { .. } => Err(
            CollabError::Structural("a host transaction does not nest".into()),
        ),
    }
}

fn scalar(value: CborValue, what: &'static str) -> Result<usize> {
    let value = expect_u64(value, what).map_err(codec_error)?;
    usize::try_from(value).map_err(|_| CollabError::InvalidRange)
}

fn payload_items(
    payload: CborValue,
    len: usize,
    what: &'static str,
) -> Result<std::vec::IntoIter<CborValue>> {
    Ok(expect_array(payload, len, what)
        .map_err(codec_error)?
        .into_iter())
}

/// A boundary mode is 0 (Fixed), 1 (Expanding), or 2 (Explicit); anything else is a grammar failure.
fn boundary_mode(value: CborValue) -> Result<MarkBoundaryMode> {
    match expect_u64(value, "mark-boundary-mode").map_err(codec_error)? {
        0 => Ok(MarkBoundaryMode::Fixed),
        1 => Ok(MarkBoundaryMode::Expanding),
        2 => Ok(MarkBoundaryMode::Explicit),
        _ => Err(CollabError::Structural(
            "mark-boundary-mode must be 0, 1, or 2".into(),
        )),
    }
}

fn host_step_from_payload(tag: u64, payload: CborValue) -> Result<Command> {
    match tag {
        TAG_INSERT_TEXT => {
            let mut payload = payload_items(payload, 3, "host-insert-text")?;
            Ok(Command::InsertText {
                text_id: TextId::from_cbor_as(take(&mut payload), "text-id")?,
                scalar_index: scalar(take(&mut payload), "scalar-index")?,
                text: expect_text(take(&mut payload), "insert-text").map_err(codec_error)?,
            })
        }
        TAG_INSERT_INLINE => {
            let mut payload = payload_items(payload, 4, "host-insert-inline")?;
            let text_id = TextId::from_cbor_as(take(&mut payload), "text-id")?;
            let scalar_index = scalar(take(&mut payload), "scalar-index")?;
            let kind_id = expect_text(take(&mut payload), "inline-kind").map_err(codec_error)?;
            let value = canonical_value_from_cbor(take(&mut payload))?;
            // The kind is a member of a closed set and the value is checked against the schema of
            // the kind (ADR-0024 decision 1, rule I5), with the one class of the text catalogs.
            let kind = InlineKind::from_id(&kind_id).ok_or(CollabError::InvalidRange)?;
            validate_inline(kind, &value)?;
            Ok(Command::InsertInline {
                text_id,
                scalar_index,
                kind,
                value,
            })
        }
        TAG_DELETE_TEXT => {
            let mut payload = payload_items(payload, 3, "host-delete-text")?;
            Ok(Command::DeleteText {
                text_id: TextId::from_cbor_as(take(&mut payload), "text-id")?,
                start_scalar: scalar(take(&mut payload), "start-scalar")?,
                end_scalar: scalar(take(&mut payload), "end-scalar")?,
            })
        }
        TAG_SET_MARK => {
            let mut payload = payload_items(payload, 6, "host-set-mark")?;
            Ok(Command::SetMark {
                text_id: TextId::from_cbor_as(take(&mut payload), "text-id")?,
                start_scalar: scalar(take(&mut payload), "start-scalar")?,
                end_scalar: scalar(take(&mut payload), "end-scalar")?,
                key: expect_text(take(&mut payload), "mark-key").map_err(codec_error)?,
                value: canonical_value_from_cbor(take(&mut payload))?,
                boundary_mode: boundary_mode(take(&mut payload))?,
            })
        }
        TAG_CLEAR_MARK => {
            let mut payload = payload_items(payload, 5, "host-clear-mark")?;
            Ok(Command::ClearMark {
                text_id: TextId::from_cbor_as(take(&mut payload), "text-id")?,
                start_scalar: scalar(take(&mut payload), "start-scalar")?,
                end_scalar: scalar(take(&mut payload), "end-scalar")?,
                key: expect_text(take(&mut payload), "mark-key").map_err(codec_error)?,
                boundary_mode: boundary_mode(take(&mut payload))?,
            })
        }
        TAG_CREATE_COMMENT => {
            let mut payload = payload_items(payload, 6, "host-create-comment")?;
            Ok(Command::CreateTextComment {
                text_id: TextId::from_cbor_as(take(&mut payload), "text-id")?,
                start_scalar: scalar(take(&mut payload), "start-scalar")?,
                end_scalar: scalar(take(&mut payload), "end-scalar")?,
                body: expect_text(take(&mut payload), "comment-body").map_err(codec_error)?,
                created_by: metadata_value_from_cbor(take(&mut payload))?,
                quoted_context: match take(&mut payload) {
                    CborValue::Null => None,
                    value => Some(expect_text(value, "quoted-context").map_err(codec_error)?),
                },
            })
        }
        TAG_APPEND_COMMENT => {
            let mut payload = payload_items(payload, 3, "host-append-comment")?;
            let comment_id = CommentId::from_cbor_as(take(&mut payload), "comment-id")?;
            let body = expect_text(take(&mut payload), "comment-body").map_err(codec_error)?;
            let author = metadata_value_from_cbor(take(&mut payload))?;
            // An empty reply is refused with the class of an empty initial message.
            if body.is_empty() {
                return Err(CollabError::InvalidRange);
            }
            Ok(Command::AppendComment {
                comment_id,
                body,
                author,
            })
        }
        TAG_SET_COMMENT_STATUS => {
            let mut payload = payload_items(payload, 2, "host-set-comment-status")?;
            Ok(Command::SetCommentStatus {
                comment_id: CommentId::from_cbor_as(take(&mut payload), "comment-id")?,
                status: crate::comment_status_from_u64(
                    expect_u64(take(&mut payload), "comment-status").map_err(codec_error)?,
                )?,
            })
        }
        TAG_CREATE_COMPONENT => {
            // The payload is the payload of operation 129, decoded by its own rules.
            let payload = expect_array(payload, 3, "host-create-component").map_err(codec_error)?;
            let operation = CborValue::Array(vec![CborValue::Int(129), CborValue::Array(payload)]);
            match operation_from_cbor(operation)? {
                Operation::ComponentCreate(create) => Ok(Command::CreateComponent {
                    definition: create.definition,
                    initial_fields: create.initial_fields,
                    references: create.references,
                }),
                _ => Err(CollabError::Structural("host-create-component".into())),
            }
        }
        TAG_SET_FIELD => {
            // The payload is the payload of operation 130, decoded by its own rules.
            let payload = expect_array(payload, 4, "host-set-field").map_err(codec_error)?;
            let operation = CborValue::Array(vec![CborValue::Int(130), CborValue::Array(payload)]);
            match operation_from_cbor(operation)? {
                Operation::ComponentSetField(set) => Ok(Command::SetField {
                    component_id: set.component_id,
                    field: set.field,
                    key: set.key,
                    value: set.value,
                }),
                _ => Err(CollabError::Structural("host-set-field".into())),
            }
        }
        TAG_APPEND_REGISTRY_DEFINITIONS => {
            let mut payload = payload_items(payload, 1, "host-append-registry-definitions")?;
            let definitions = expect_array_min(take(&mut payload), 1, "registry-definitions")
                .map_err(codec_error)?;
            Ok(Command::AppendRegistryDefinitions {
                definitions: definitions
                    .into_iter()
                    .map(canonical_value_from_cbor)
                    .collect::<Result<Vec<_>>>()?,
            })
        }
        TAG_ATTACH_COMPONENT | TAG_MOVE_COMPONENT | TAG_RESTORE_COMPONENT => {
            let mut payload = payload_items(payload, 4, "host-placement")?;
            let component_id = ComponentId::from_cbor_as(take(&mut payload), "component-id")?;
            let target = placement_target_from_cbor(take(&mut payload))?;
            let before = block_ref_from_cbor(take(&mut payload))?;
            let after = block_ref_from_cbor(take(&mut payload))?;
            // The same block on both sides is refused, as in the placement action of operation 128.
            if before == after {
                return Err(CollabError::InvalidRange);
            }
            Ok(match tag {
                TAG_ATTACH_COMPONENT => Command::AttachComponent {
                    component_id,
                    target,
                    before,
                    after,
                },
                TAG_MOVE_COMPONENT => Command::MoveComponent {
                    component_id,
                    target,
                    before,
                    after,
                },
                _ => Command::RestoreComponent {
                    component_id,
                    target,
                    before,
                    after,
                },
            })
        }
        TAG_DETACH_COMPONENT | TAG_TOMBSTONE_COMPONENT => {
            let mut payload = payload_items(payload, 1, "host-placement")?;
            let component_id = ComponentId::from_cbor_as(take(&mut payload), "component-id")?;
            Ok(if tag == TAG_DETACH_COMPONENT {
                Command::DetachComponent { component_id }
            } else {
                Command::TombstoneComponent { component_id }
            })
        }
        TAG_CREATE_ROOT_TEXT => {
            payload_items(payload, 0, "host-create-root-text")?;
            Ok(Command::CreateRootText)
        }
        TAG_SET_SCOPE_POLICY => {
            let mut payload = payload_items(payload, 1, "host-set-scope-policy")?;
            Ok(Command::SetScopePolicy(scope_policy_v1_from_cbor(take(
                &mut payload,
            ))?))
        }
        _ => Err(CollabError::Structural("unknown host command tag".into())),
    }
}
