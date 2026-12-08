//! Lowering of commands to canonical operations (RM4.2 item 1 split).

use super::*;
use crate::overlay::MaterializedCowReads;
use crate::placement::validate_local_placement_command;
use crate::validate::{ensure_component_not_tombstoned, ensure_text_owner_not_tombstoned};
use collab_types::inline_catalog::validate_inline;
use collab_types::mark_catalog::validate_mark;
use collab_types::ComponentCreate;

/// Splits a UTF-8 string into non-empty slices, each at most `max_bytes` UTF-8 bytes long,
/// always breaking on valid UTF-8 scalar boundaries (`ADR-0029` Item 7).
pub(crate) fn split_utf8_chunks(text: &str, max_bytes: usize) -> Vec<&str> {
    let mut chunks = Vec::new();
    let mut rest = text;
    while !rest.is_empty() {
        if rest.len() <= max_bytes {
            chunks.push(rest);
            break;
        }
        let mut split_at = max_bytes;
        while split_at > 0 && !rest.is_char_boundary(split_at) {
            split_at -= 1;
        }
        debug_assert!(split_at > 0, "max_bytes must be >= 4 for UTF-8");
        let (head, tail) = rest.split_at(split_at);
        chunks.push(head);
        rest = tail;
    }
    chunks
}

/// Lowers one command to the operations of its change. Every command lowers to one operation,
/// except `Command::InsertText` (and anchored `Insert`) larger than `MAX_INSERT_RUN_BYTES_V1`
/// (`256 KiB`), which splits along valid UTF-8 scalar boundaries into chained `TextInsertRun`
/// operations (`ADR-0029` Item 7).
pub(crate) fn lower_command_ops(
    command: &Command,
    reads: MaterializedCowReads<'_>,
    creating: OperationId,
) -> Result<Vec<Operation>> {
    // Auto-split large InsertText (> 256 KiB) into chained TextInsertRun operations.
    let resolved_insert = match command {
        Command::InsertText {
            text_id,
            scalar_index,
            text,
        } if text.len() > collab_types::MAX_INSERT_RUN_BYTES_V1 => {
            Some((*text_id, *scalar_index, text.clone()))
        }
        Command::AnchoredText(anchored)
            if matches!(
                anchored.as_ref(),
                collab_types::AnchoredTextCommand::Insert { text, .. }
                    if text.len() > collab_types::MAX_INSERT_RUN_BYTES_V1
            ) =>
        {
            match resolve_anchored_command(anchored, reads)? {
                Command::InsertText {
                    text_id,
                    scalar_index,
                    text,
                } => Some((text_id, scalar_index, text)),
                _ => None,
            }
        }
        _ => None,
    };
    if let Some((text_id, scalar_index, text)) = resolved_insert {
        ensure_text_owner_not_tombstoned(reads, text_id)?;
        let anchor = reads
            .texts
            .get(&text_id)
            .ok_or(CollabError::InvalidRange)?
            .anchor_at(scalar_index, AnchorAssociation::AfterConcurrent)?;
        let chunks = split_utf8_chunks(&text, collab_types::MAX_INSERT_RUN_BYTES_V1);
        let mut ops = Vec::with_capacity(chunks.len());
        let mut left_origin = anchor.left;
        let base_index = creating.operation_index;
        for (i, chunk) in chunks.iter().enumerate() {
            ops.push(Operation::TextInsertRun(TextInsertRun::new(
                text_id,
                left_origin,
                anchor.right,
                chunk,
            )?));
            let op_index = base_index
                .checked_add(u32::try_from(i).map_err(|_| CollabError::InvalidOperationIndex)?)
                .ok_or(CollabError::InvalidOperationIndex)?;
            let run_id = OperationId::new(creating.actor_id, creating.actor_sequence, op_index)?;
            let scalars =
                u32::try_from(chunk.chars().count()).map_err(|_| CollabError::InvalidRange)?;
            left_origin =
                collab_types::AtomRef::Atom(collab_types::AtomId::new(run_id, scalars - 1));
        }
        return Ok(ops);
    }

    let operation = lower_command(command, reads)?;
    // The admission of a mark is a property of the change alone (ADR-0024 decision 3, rules M1 and
    // M2) and the change admission refuses it as a whole when the change is built. A stepped
    // transaction builds its change only at the commit, so the same check runs here, before the
    // step touches any overlay: an invalid mark is refused at the step, with the class of every
    // mark admission failure, and the transaction stays usable.
    if let Operation::TextMarkSpan(span) = &operation {
        validate_mark(&span.key, &span.value)?;
        if let Some(policy) = reads.component_kernel.owned_text_policy(span.text_id) {
            if !policy.allows_mark(&span.key) {
                let detail = crate::policy::text_policy_refusal_detail(
                    reads.component_kernel,
                    "text_policy_violation",
                    span.text_id,
                    Some(span.key.as_str()),
                    None,
                );
                return Err(CollabError::Structural(detail.message));
            }
        }
    }
    // The same holds for an inline atom (ADR-0024 decision 1, rule I5): the kind is closed by its
    // type, and the value is checked against the schema of the kind with the one class of the text
    // catalogs.
    if let Operation::TextInsertInline(inline) = &operation {
        validate_inline(inline.kind, &inline.value)?;
        if let Some(policy) = reads.component_kernel.owned_text_policy(inline.text_id) {
            if !policy.allows_inline(inline.kind) {
                let detail = crate::policy::text_policy_refusal_detail(
                    reads.component_kernel,
                    "text_policy_violation",
                    inline.text_id,
                    None,
                    Some(inline.kind.id()),
                );
                return Err(CollabError::Structural(detail.message));
            }
        }
    }
    Ok(vec![operation])
}

pub(crate) fn lower_command(
    command: &Command,
    reads: MaterializedCowReads<'_>,
) -> Result<Operation> {
    if let Command::AnchoredText(anchored) = command {
        let resolved = resolve_anchored_command(anchored, reads)?;
        let mut operation = lower_command(&resolved, reads)?;
        if let Operation::TextMarkSpan(span) = &mut operation {
            if span.boundary_mode == MarkBoundaryMode::Explicit {
                let range = match anchored.as_ref() {
                    collab_types::AnchoredTextCommand::SetMark { range, .. }
                    | collab_types::AnchoredTextCommand::ClearMark { range, .. } => range,
                    _ => unreachable!("resolved mark command"),
                };
                span.start.association = range.start.association;
                span.end.association = range.end.association;
                span.explicit_start_association = Some(range.start.association);
                span.explicit_end_association = Some(range.end.association);
            }
        }
        return Ok(operation);
    }
    if let Command::ClearMark {
        text_id,
        start_scalar,
        end_scalar,
        key,
        boundary_mode,
    } = command
    {
        let set = Command::SetMark {
            text_id: *text_id,
            start_scalar: *start_scalar,
            end_scalar: *end_scalar,
            key: key.clone(),
            value: collab_types::CanonicalValue::Null,
            boundary_mode: *boundary_mode,
        };
        let Operation::TextMarkSpan(mut span) = lower_command(&set, reads)? else {
            unreachable!("mark lowering")
        };
        span.value = MarkValue::Clear;
        return Ok(Operation::TextMarkSpan(span));
    }
    let texts = reads.texts;
    match command {
        Command::AnchoredText(_) | Command::ClearMark { .. } => unreachable!("resolved above"),
        Command::CreateRootText => Ok(Operation::RootTextCreate),
        // The local reserve of rule B-2 is a check of the staged state (`budget.rs`), not of the
        // command, so lowering appends the definitions as given.
        Command::AppendRegistryDefinitions { definitions } => {
            Ok(Operation::RegistryAppend(RegistryAppend {
                definitions: definitions.clone(),
            }))
        }
        Command::SetScopePolicy(policy) => {
            Ok(Operation::ScopePolicySet(policy.clone().normalized()?))
        }
        Command::CreateComponent {
            definition,
            initial_fields,
            references,
        } => {
            // The local lifecycle rule (ADR-0018 section 2, for every definition): a component is
            // not built over a tombstoned component. A reference whose target does not exist is
            // refused by the kernel when the operation applies (rule C5).
            for reference in references.values() {
                ensure_component_not_tombstoned(reads, reference.target_component)?;
            }
            Ok(Operation::ComponentCreate(ComponentCreate {
                definition: definition.clone(),
                initial_fields: initial_fields.clone(),
                references: references.clone(),
            }))
        }
        Command::SetField {
            component_id,
            field,
            key,
            value,
        } => {
            // The local lifecycle rule (ADR-0018 section 2): a tombstoned component takes no write.
            ensure_component_not_tombstoned(reads, *component_id)?;
            Ok(Operation::ComponentSetField(ComponentSetField {
                component_id: *component_id,
                field: field.clone(),
                key: key.clone(),
                value: value.clone(),
            }))
        }
        Command::InsertText {
            text_id,
            scalar_index,
            text,
        } => {
            ensure_text_owner_not_tombstoned(reads, *text_id)?;
            // ADR-0022 decision 2.3: an insert never creates its text. A text that no operation 36
            // or 129 made is refused here, as a delete and a mark are.
            let anchor = texts
                .get(text_id)
                .ok_or(CollabError::InvalidRange)?
                .anchor_at(*scalar_index, AnchorAssociation::AfterConcurrent)?;
            Ok(Operation::TextInsertRun(TextInsertRun::new(
                *text_id,
                anchor.left,
                anchor.right,
                text,
            )?))
        }
        // The position semantics are those of `InsertText`: one gap, resolved to its origins exactly
        // as the insertion of a single scalar resolves them (rule I6).
        Command::InsertInline {
            text_id,
            scalar_index,
            kind,
            value,
        } => {
            ensure_text_owner_not_tombstoned(reads, *text_id)?;
            let anchor = texts
                .get(text_id)
                .ok_or(CollabError::InvalidRange)?
                .anchor_at(*scalar_index, AnchorAssociation::AfterConcurrent)?;
            Ok(Operation::TextInsertInline(TextInsertInline {
                text_id: *text_id,
                left_origin: anchor.left,
                right_origin: anchor.right,
                kind: *kind,
                value: value.clone(),
            }))
        }
        Command::DeleteText {
            text_id,
            start_scalar,
            end_scalar,
        } => {
            ensure_text_owner_not_tombstoned(reads, *text_id)?;
            let state = texts.get(text_id).ok_or(CollabError::InvalidRange)?;
            let intervals = state.delete_intervals_for_visible_range(*start_scalar, *end_scalar)?;
            Ok(Operation::TextDeleteAtoms(TextDeleteAtoms {
                text_id: *text_id,
                intervals,
            }))
        }
        Command::SetMark {
            text_id,
            start_scalar,
            end_scalar,
            key,
            value,
            boundary_mode,
        } => {
            ensure_text_owner_not_tombstoned(reads, *text_id)?;
            let state = texts.get(text_id).ok_or(CollabError::InvalidRange)?;
            let (start, end) =
                state.anchors_for_mark_range(*start_scalar, *end_scalar, *boundary_mode)?;
            Ok(Operation::TextMarkSpan(TextMarkSpan {
                text_id: *text_id,
                start,
                end,
                key: key.clone(),
                value: MarkValue::Set(value.clone()),
                boundary_mode: *boundary_mode,
                explicit_start_association: (*boundary_mode == MarkBoundaryMode::Explicit)
                    .then_some(start.association),
                explicit_end_association: (*boundary_mode == MarkBoundaryMode::Explicit)
                    .then_some(end.association),
            }))
        }
        Command::CreateTextComment {
            text_id,
            start_scalar,
            end_scalar,
            body,
            created_by,
            quoted_context,
        } => {
            ensure_text_owner_not_tombstoned(reads, *text_id)?;
            let state = texts.get(text_id).ok_or(CollabError::InvalidRange)?;
            let (start, end) = state.anchors_for_mark_range(
                *start_scalar,
                *end_scalar,
                MarkBoundaryMode::Fixed,
            )?;
            if body.is_empty() {
                return Err(CollabError::InvalidRange);
            }
            // The thread holds one non-empty message on one text.
            let comment = collab_types::CommentCreate {
                anchor: TextRange { start, end },
                status: CommentStatus::Open,
                message: CommentMessage {
                    author: created_by.clone(),
                    body: body.clone(),
                },
                quoted_context: quoted_context.clone(),
                created_by: created_by.clone(),
            };
            Ok(Operation::CommentCreate(comment))
        }
        Command::AppendComment {
            comment_id,
            body,
            author,
        } => {
            // A reply names a thread that this replica holds and carries a non-empty body. Both
            // refusals have the class of an unknown comment in the read surface.
            if !reads.comments.contains_key(comment_id) || body.is_empty() {
                return Err(CollabError::InvalidRange);
            }
            Ok(Operation::CommentAppendMessage(
                collab_types::CommentAppendMessage {
                    comment_id: *comment_id,
                    message: CommentMessage {
                        author: author.clone(),
                        body: body.clone(),
                    },
                },
            ))
        }
        Command::SetCommentStatus { comment_id, status } => {
            if !reads.comments.contains_key(comment_id) {
                return Err(CollabError::InvalidRange);
            }
            Ok(Operation::CommentSetStatus(
                collab_types::CommentSetStatus {
                    comment_id: *comment_id,
                    status: *status,
                },
            ))
        }
        Command::AttachComponent {
            component_id,
            target,
            before,
            after,
        } => {
            let action = PlacementAction::Attach {
                target: target.clone(),
                before: *before,
                after: *after,
            };
            validate_local_placement_command(reads, *component_id, &action)?;
            Ok(Operation::ComponentPlacement(ComponentPlacementOp {
                component_id: *component_id,
                action,
            }))
        }
        Command::MoveComponent {
            component_id,
            target,
            before,
            after,
        } => {
            let action = PlacementAction::Move {
                target: target.clone(),
                before: *before,
                after: *after,
            };
            validate_local_placement_command(reads, *component_id, &action)?;
            Ok(Operation::ComponentPlacement(ComponentPlacementOp {
                component_id: *component_id,
                action,
            }))
        }
        Command::DetachComponent { component_id } => {
            let action = PlacementAction::Detach;
            validate_local_placement_command(reads, *component_id, &action)?;
            Ok(Operation::ComponentPlacement(ComponentPlacementOp {
                component_id: *component_id,
                action,
            }))
        }
        Command::TombstoneComponent { component_id } => {
            let action = PlacementAction::Tombstone;
            validate_local_placement_command(reads, *component_id, &action)?;
            Ok(Operation::ComponentPlacement(ComponentPlacementOp {
                component_id: *component_id,
                action,
            }))
        }
        Command::RestoreComponent {
            component_id,
            target,
            before,
            after,
        } => {
            let action = PlacementAction::Restore {
                target: target.clone(),
                before: *before,
                after: *after,
            };
            validate_local_placement_command(reads, *component_id, &action)?;
            Ok(Operation::ComponentPlacement(ComponentPlacementOp {
                component_id: *component_id,
                action,
            }))
        }
    }
}
