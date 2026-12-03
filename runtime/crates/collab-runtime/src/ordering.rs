//! Text block identity, order, and block references (RM4.5 R2b).
//!
//! A text block is a `core.paragraph@1` or `core.heading@1` generic component (ADR-0022 decisions 2
//! to 5, ADR-0023 decision 1). Its owned text is the `text` field, and a heading's level is its
//! `level` register. The order of text blocks is the placement order of the scope root: the placement
//! reducer is the only ordering rule (ADR-0022 decision 8.1, BK3). There is no creation-order rule.

use super::*;
use collab_snapshot::kernel::{ComponentKernelMetadata, ComponentState, GenericComponent};

/// The visible view of a text block that the patch diff compares: its owned text and, for a
/// heading, its visible level. A paragraph has no level.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextBlockView {
    pub text_id: TextId,
    pub level: Option<u8>,
}

/// Whether a generic component is a text block. The `core.` identifiers are admitted only with the
/// official hashes (rule R-f step 4), so the type identifier and the schema version name the
/// official definitions.
pub(crate) fn is_text_block(component: &GenericComponent) -> bool {
    let key = component.definition();
    key.schema_version == 1 && matches!(key.type_id.as_str(), "core.paragraph" | "core.heading")
}

/// The view of a component when it is a text block.
pub(crate) fn text_block_view(
    kernel: &ComponentKernelMetadata,
    component_id: ComponentId,
) -> Option<TextBlockView> {
    let component = kernel.generic_component(component_id)?;
    if !is_text_block(component) {
        return None;
    }
    let text_id = *component.owned_resources().get("text")?;
    let level = match component.visible_value("level") {
        Some(collab_types::CanonicalValue::Int(level)) => Some(u8::try_from(*level).ok()?),
        _ => None,
    };
    Some(TextBlockView { text_id, level })
}

/// The text blocks attached to the scope root, in placement order (the placement reducer's slot
/// children of the scope root).
pub(crate) fn text_block_order(
    kernel: &ComponentKernelMetadata,
    state: &ComponentState,
) -> Vec<ComponentId> {
    state
        .slot_children(&PlacementTarget::ScopeRoot)
        .iter()
        .copied()
        .filter(|id| text_block_view(kernel, *id).is_some())
        .collect()
}

pub(crate) fn block_ref_index(block_ref: BlockRef, order: &[ComponentId]) -> Result<usize> {
    match block_ref {
        BlockRef::Start => Ok(0),
        BlockRef::End => Ok(order.len() + 1),
        BlockRef::Component(component_id) => order
            .iter()
            .position(|item| *item == component_id)
            .map(|index| index + 1)
            .ok_or(CollabError::InvalidRange),
    }
}
