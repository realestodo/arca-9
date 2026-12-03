//! Validation of command and dataset preconditions (RM4.2 item 1 split).

use super::*;
use crate::overlay::{CowRead, MaterializedCowReads};

/// Refuses a write to the owned text of a tombstoned component (ADR-0018 section 2, the local
/// lifecycle rule). The owner is the component that created the text, read from the owned-text
/// binding of the kernel (rule I1 derives it from the creating operation), so no store is scanned.
pub(crate) fn ensure_text_owner_not_tombstoned(
    reads: MaterializedCowReads<'_>,
    text_id: TextId,
) -> Result<()> {
    if let Some(owner) = reads.component_kernel.owned_text_owner(text_id) {
        ensure_component_not_tombstoned(reads, owner)?;
    }
    Ok(())
}

/// Refuses a write to a tombstoned component. The lifecycle of one component comes from the
/// maintained placement reduction of the kernel (ADR-0022 decision 8.6), so no whole state is
/// derived (RM4.6 P3).
pub(crate) fn ensure_component_not_tombstoned(
    reads: MaterializedCowReads<'_>,
    component_id: ComponentId,
) -> Result<()> {
    let lifecycle = reads
        .component_kernel
        .placement_lifecycle(component_id)
        .ok_or_else(|| {
            CollabError::Structural(
                "the kernel of a runtime holds the reduction of its placement log".into(),
            )
        })?;
    if matches!(lifecycle, ComponentLifecycleState::Tombstoned) {
        return Err(CollabError::ComponentKernel(
            ComponentKernelError::ComponentTombstoned,
        ));
    }
    Ok(())
}

pub(crate) fn validate_comment_thread_against_texts(
    texts: CowRead<'_, TextId, ProductionTextState>,
    thread: &CommentThread,
) -> Result<()> {
    if thread.anchor().start.text_id != thread.anchor().end.text_id {
        return Err(CollabError::InvalidAnchor);
    }
    if thread.messages().is_empty()
        || thread
            .messages()
            .iter()
            .any(|(_, message)| message.body.is_empty())
    {
        return Err(CollabError::InvalidRange);
    }
    let text = texts
        .get(&thread.anchor().start.text_id)
        .ok_or(CollabError::InvalidRange)?;
    text.resolve_range_scalars(&thread.anchor().start, &thread.anchor().end)?;
    Ok(())
}
