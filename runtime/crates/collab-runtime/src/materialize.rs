//! Applying one operation to the materialized state (RM4.2 item 1 split).

use super::*;
use crate::overlay::{CowRead, MaterializedRefsMut};
use crate::validate::validate_comment_thread_against_texts;
use collab_snapshot::kernel::placement_named_components;
use collab_text::CausalContext;

pub(crate) fn apply_operation_to_materialized(
    mut materialized: MaterializedRefsMut<'_>,
    operation_id: OperationId,
    scope: ScopeId,
    operation: &Operation,
    causal: &impl CausalContext,
) -> Result<()> {
    // ADR-0022 decision 2.3 (RT1): operation 36 creates one root-owned rich RText under the
    // identity derived from this operation. The text is absent before it: a text that exists
    // without a creator would be an implicit creation, which no path allows. Every check runs
    // before the first mutation, so a refused creation leaves the kernel unchanged.
    if let Operation::RootTextCreate = operation {
        let text_id = collab_history::root_text_id_for_create(operation_id)?;
        if materialized.texts.contains_key(&text_id) {
            return Err(CollabError::ComponentKernel(
                ComponentKernelError::OwnershipConflict,
            ));
        }
        materialized
            .component_kernel
            .create_root_text(operation_id)?;
        materialized
            .texts
            .insert(text_id, ProductionTextState::new(text_id));
        return Ok(());
    }
    if let Operation::ComponentCreate(create) = operation {
        let created =
            materialized
                .component_kernel
                .create_generic(create, operation_id, scope, causal)?;
        for (_, text_id) in created.owned_texts {
            materialized
                .texts
                .get_or_insert_with(text_id, || ProductionTextState::new(text_id));
        }
        return Ok(());
    }
    if let Operation::ComponentSetField(set) = operation {
        materialized
            .component_kernel
            .set_generic_field(set, operation_id, causal)?;
        return Ok(());
    }
    if let Operation::RegistryAppend(append) = operation {
        materialized.component_kernel.append_registry_definitions(
            &append.definitions,
            operation_id,
            causal,
        )?;
        return Ok(());
    }
    if let Operation::ScopePolicySet(policy) = operation {
        materialized
            .component_kernel
            .set_scope_policy(operation_id, policy.clone(), causal)?;
        return Ok(());
    }
    if let Operation::ComponentPlacement(placement) = operation {
        // Rule O1 (ADR-0022 decision 2.2): the 129 of every component that the placement names, as
        // the component that it places, as a block reference, or as the parent of its slot, must be
        // in the causal past of this operation, or earlier in the same change. A component that
        // the receiver does not hold, one created at an equal or higher operation index of the
        // same change, and one created concurrently are all refused, in every delivery order.
        let mut named = placement_named_components(&placement.action);
        named.push(placement.component_id);
        for component in named {
            materialized.component_kernel.require_creation_before(
                component,
                operation_id,
                causal,
                ComponentKernelError::InvalidPlacement,
            )?;
        }
        // Rule B-1 (ADR-0022 decision 8.5): the placement log has no length cap, and no budget is a
        // validity rule of a change. The log is bounded by the snapshot budgets at admission.
        let kernel = &mut *materialized.component_kernel;
        // The entry joins the maintained reduction (ADR-0022 decision 8.6): its position follows
        // from the causal context, and every component it names has its 129 in that context (the
        // checks above), which is the premise of the incremental insertion.
        kernel.insert_placement(
            collab_snapshot::kernel::PlacementLogEntry {
                operation_id,
                component_id: placement.component_id,
                action: placement.action.clone(),
            },
            causal,
        )?;
        return Ok(());
    }
    if let Operation::CommentCreate(comment) = operation {
        // The thread identity is derived from this operation (ADR-0022 decision 2.1, rule I1).
        let comment_id = collab_history::comment_id_for_create(operation_id)?;
        if materialized.comments.contains_key(&comment_id) {
            return Err(CollabError::Structural("duplicate comment thread".into()));
        }
        // ADR-0022 decision 2.3 (rule T3 by rule O4): the creator of the text of each anchor, the
        // operation 36 of a root text or the 129 that owns it, must be in the causal past of this
        // operation or earlier in the same change. The verdict is a function of the causal past of
        // the change, so every replica gives it in every delivery order; the range validation below
        // judges what the receiver holds and is not delivery independent on its own.
        let kernel = &*materialized.component_kernel;
        kernel.require_text_creation_before(comment.anchor.start.text_id, operation_id, causal)?;
        kernel.require_text_creation_before(comment.anchor.end.text_id, operation_id, causal)?;
        let thread = comment.thread(comment_id, operation_id)?;
        validate_comment_thread_against_texts(materialized.texts.as_read(), &thread)?;
        materialized.comments.insert(comment_id, thread);
        return Ok(());
    }
    if let Operation::CommentAppendMessage(append) = operation {
        require_comment_creation_before(
            materialized.comments.as_read(),
            append.comment_id,
            operation_id,
            causal,
        )?;
        let thread = materialized
            .comments
            .get_mut(&append.comment_id)
            .ok_or_else(unknown_comment_thread)?;
        thread.append_message(operation_id, append.message.clone())?;
        return Ok(());
    }
    if let Operation::CommentSetStatus(set) = operation {
        require_comment_creation_before(
            materialized.comments.as_read(),
            set.comment_id,
            operation_id,
            causal,
        )?;
        let thread = materialized
            .comments
            .get_mut(&set.comment_id)
            .ok_or_else(unknown_comment_thread)?;
        thread.set_status(operation_id, set.status, |left, right| {
            causal.operation_happens_before(left, right)
        })?;
        return Ok(());
    }
    let text_id = match operation {
        Operation::TextInsertRun(insert) => Some(insert.text_id),
        // Rule T3 binds an operation 35 as it binds an operation 32: the creator of the text must
        // be in the causal past (ADR-0024 decision 1, rule I6).
        Operation::TextInsertInline(insert) => Some(insert.text_id),
        Operation::TextDeleteAtoms(delete) => Some(delete.text_id),
        Operation::TextMarkSpan(mark) => Some(mark.text_id),
        Operation::CommentCreate(_)
        | Operation::CommentAppendMessage(_)
        | Operation::CommentSetStatus(_)
        | Operation::ComponentPlacement(_)
        | Operation::ComponentCreate(_)
        | Operation::ComponentSetField(_)
        | Operation::RegistryAppend(_)
        | Operation::ScopePolicySet(_)
        | Operation::RootTextCreate
        | Operation::MergeBarrier => None,
    };
    let Some(text_id) = text_id else {
        return Ok(());
    };
    // ADR-0022 decision 2.3 (RT1): the creator of the text, the operation 36 of a root text or the
    // 129 that owns it, must be in the causal past of this operation or earlier in the same
    // change. A text that no creator made is refused: no text operation creates its text.
    let kernel = &*materialized.component_kernel;
    kernel.require_text_creation_before(text_id, operation_id, causal)?;
    // The text policy of an owned text governs marks and inline atoms (ADR-0022 decision 4,
    // ADR-0024 rule I4, ADR-0027 Tier 1); a root text is unrestricted rich.
    if let Some(policy) = kernel.owned_text_policy(text_id) {
        match operation {
            Operation::TextMarkSpan(mark) if !policy.allows_mark(&mark.key) => {
                let detail = crate::policy::text_policy_refusal_detail(
                    kernel,
                    "text_policy_violation",
                    text_id,
                    Some(mark.key.as_str()),
                    None,
                );
                return Err(CollabError::Structural(detail.message));
            }
            Operation::TextInsertInline(inline) if !policy.allows_inline(inline.kind) => {
                let detail = crate::policy::text_policy_refusal_detail(
                    kernel,
                    "text_policy_violation",
                    text_id,
                    None,
                    Some(inline.kind.id()),
                );
                return Err(CollabError::Structural(detail.message));
            }
            _ => {}
        }
    }
    let state = materialized.texts.get_mut(&text_id).ok_or_else(|| {
        CollabError::Structural("the text of a created identity has no state".into())
    })?;
    state.apply_operation(operation_id, operation, causal)
}

pub(crate) fn change_metadata_from_transaction_with_acting_for(
    metadata: TransactionMetadata,
    acting_for: Option<String>,
) -> ChangeMetadata {
    // Deterministic CBOR length-first key order: "arcanine.undo" (13 bytes) sorts strictly before
    // "arcanine.acting_for" (19 bytes). When `acting_for` is None, the extension map is byte-for-byte
    // identical to prior releases.
    let mut ext_entries = vec![(
        collab_types::CanonicalValue::Text("arcanine.undo".into()),
        collab_types::CanonicalValue::Array(vec![
            collab_types::CanonicalValue::Int(1),
            collab_types::CanonicalValue::Bool(metadata.undoable),
        ]),
    )];
    if let Some(af) = acting_for.filter(|s| !s.is_empty()) {
        ext_entries.push((
            collab_types::CanonicalValue::Text(collab_types::ACTING_FOR_EXTENSION_KEY.into()),
            collab_types::CanonicalValue::Text(af),
        ));
    }
    ChangeMetadata {
        principal_id: metadata.principal_id.map(MetadataValue::Text),
        origin: Some(metadata.origin),
        agent_run_id: metadata.agent_run_id.map(MetadataValue::Text),
        undo_group: metadata.undo_group.map(MetadataValue::Text),
        intent_label: metadata.intent_label,
        timestamp_hint_ms: None,
        extension: Some(collab_types::CanonicalValue::Map(ext_entries)),
    }
}

pub(crate) fn next_reservation_sequence(accepted_max: u64) -> u64 {
    accepted_max.saturating_add(1)
}

pub(crate) fn transaction_id_for(actor_id: collab_types::ActorId, sequence: u64) -> TransactionId {
    collab_history::transaction_id_for_actor(actor_id, sequence)
}

fn unknown_comment_thread() -> CollabError {
    CollabError::Structural(
        "a comment operation names a thread that no operation 80 created in its causal past \
         (ADR-0024 rule K5)"
            .into(),
    )
}

/// ADR-0024 rules K2, K3, and K5 by rule O4 of ADR-0022: a reply or a status write names a thread
/// whose operation 80 is in the causal past of the operation or earlier in the same change. The
/// verdict is a function of the causal past of the change, so every replica gives it in every
/// delivery order.
fn require_comment_creation_before(
    comments: CowRead<'_, CommentId, CommentThread>,
    comment_id: CommentId,
    operation_id: OperationId,
    causal: &impl CausalContext,
) -> Result<()> {
    let thread = comments
        .get(&comment_id)
        .ok_or_else(unknown_comment_thread)?;
    if causal.operation_happens_before(thread.creating_operation(), operation_id) {
        Ok(())
    } else {
        Err(CollabError::Structural(
            "a comment operation requires the operation 80 of its thread in its causal past \
             (ADR-0024 rule K5)"
                .into(),
        ))
    }
}
