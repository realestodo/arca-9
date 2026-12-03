//! The read surface (roadmap step 2, RM6): answers a read query against the materialized state.
//!
//! Every view is a function of the canonical state alone, so two replicas with the same state
//! hash give the same bytes. A read takes `&self` and changes nothing. A read never
//! walks the document: a component view reads one component, its definition, and its own slots.
//! Two costs are not constant per item returned: the index of an attached component is found by a
//! scan of its siblings, and the display order of the messages of a comment builds a sparse causal
//! frontier DAG (`O((V + A * V) log V)` across `V` messages and `A` distinct message authors).

use std::collections::{BTreeMap, BTreeSet};

use collab_history::{
    decode_read_query, encode_comment_ids, encode_comment_view, encode_component_children,
    encode_component_view, encode_effective_registry_view, encode_reference_resolution_view,
    encode_root_texts, encode_text_view, CommentView, ComponentView, FieldView, InlineView,
    MarkRangeView, ReadQuery, ReferenceResolutionView, TextView,
};
use collab_snapshot::kernel::{ComponentFieldKind, GenericFieldState};
use collab_types::{
    CanonicalValue, CollabError, CommentId, ComponentId, PinnedDefinitionKey, PlacementTarget,
    Result, TextId,
};

use crate::document::DocumentRuntime;

impl DocumentRuntime {
    /// Answers one read query, given as canonical CBOR (`read-query`, wire-protocol.cddl), with
    /// the canonical CBOR of the view that the query names.
    pub fn read(&self, query: &[u8]) -> Result<Vec<u8>> {
        self.read_query(&decode_read_query(query)?)
    }

    /// Answers one decoded read query with the canonical CBOR of its view.
    pub fn read_query(&self, query: &ReadQuery) -> Result<Vec<u8>> {
        match query {
            ReadQuery::Component(component_id) => {
                encode_component_view(&self.component_view(*component_id)?)
            }
            ReadQuery::Children(target) => encode_component_children(&self.children_view(target)?),
            ReadQuery::Text(text_id) => encode_text_view(&self.text_view(*text_id)?),
            ReadQuery::CommentIds => {
                let ids: Vec<CommentId> = self.comments.keys().copied().collect();
                encode_comment_ids(&ids)
            }
            ReadQuery::Comment(comment_id) => encode_comment_view(&self.comment_view(*comment_id)?),
            ReadQuery::RootTexts => {
                let mut ids: Vec<TextId> = self
                    .component_kernel
                    .root_texts()
                    .map(|(text_id, _)| text_id)
                    .collect();
                ids.sort();
                encode_root_texts(&ids)
            }
            ReadQuery::ResolveReference {
                component_id,
                field,
            } => encode_reference_resolution_view(
                &self.reference_resolution_view(*component_id, field)?,
            ),
            ReadQuery::EffectiveRegistry => {
                encode_effective_registry_view(&self.effective_registry_view()?)
            }
        }
    }

    /// The view of one component. An unknown component is `InvalidRange`, the class of the other
    /// read queries for an unknown identity.
    pub fn component_view(&self, component_id: ComponentId) -> Result<ComponentView> {
        let kernel = &self.component_kernel;
        let component = kernel
            .generic_component(component_id)
            .ok_or(CollabError::InvalidRange)?;
        let definition = kernel
            .registry()
            .definition_by_hash(&component.definition_hash())
            .ok_or(CollabError::InvalidRange)?;
        let lifecycle = kernel
            .placement_lifecycle(component_id)
            .ok_or(CollabError::InvalidRange)?;
        let mut fields = BTreeMap::new();
        for (name, spec) in definition.fields() {
            let view = match &spec.kind {
                ComponentFieldKind::ProfileState { .. } => {
                    FieldView::Value(component.visible_value(name).cloned())
                }
                ComponentFieldKind::ProfileMap { .. } => {
                    let mut entries = BTreeMap::new();
                    if let Some(GenericFieldState::Map(keys)) = component.fields().get(name) {
                        for key in keys.keys() {
                            if let Some(value) = component.visible_map_value(name, key) {
                                entries.insert(key.clone(), value.clone());
                            }
                        }
                    }
                    FieldView::Map(entries)
                }
                ComponentFieldKind::OwnedResource { .. } => {
                    match component.owned_resources().get(name) {
                        Some(text_id) => FieldView::OwnedText(*text_id),
                        None => continue,
                    }
                }
                ComponentFieldKind::Reference { .. } => match component.references().get(name) {
                    Some(reference) => FieldView::Reference(reference.clone()),
                    None => continue,
                },
                // A local field is never canonical state.
                ComponentFieldKind::Local => continue,
            };
            fields.insert(name.clone(), view);
        }
        let mut slots = Vec::new();
        for target in kernel.placement_slots_of(component_id).unwrap_or_default() {
            if let PlacementTarget::ComponentSlot { slot, .. } = &target {
                let children = kernel
                    .placement_children(&target)
                    .map(<[ComponentId]>::to_vec)
                    .unwrap_or_default();
                if !children.is_empty() {
                    slots.push((slot.clone(), children));
                }
            }
        }
        Ok(ComponentView {
            component_id,
            definition: PinnedDefinitionKey {
                type_id: component.definition().type_id.clone(),
                schema_version: component.definition().schema_version,
                definition_hash: component.definition_hash(),
            },
            lifecycle,
            fields,
            slots,
        })
    }

    /// The attached children of the scope root or of one slot, in order. A slot of an unknown
    /// component is `InvalidRange`.
    pub fn children_view(&self, target: &PlacementTarget) -> Result<Vec<ComponentId>> {
        let kernel = &self.component_kernel;
        if let PlacementTarget::ComponentSlot { parent, .. } = target {
            if kernel.generic_component(*parent).is_none() {
                return Err(CollabError::InvalidRange);
            }
        }
        Ok(kernel
            .placement_children(target)
            .map(<[ComponentId]>::to_vec)
            .unwrap_or_default())
    }

    /// The view of one text: its visible text, the projected ranges of every mark key, and the
    /// visible inline atoms, with indices in Unicode scalar values.
    pub fn text_view(&self, text_id: TextId) -> Result<TextView> {
        let state = self.text(text_id).ok_or(CollabError::InvalidRange)?;
        let keys: BTreeSet<String> = state
            .marks()
            .iter()
            .map(|record| record.span.key.clone())
            .collect();
        let mut marks = Vec::new();
        for key in keys {
            let mut ranges = self.projected_mark_ranges(text_id, &key)?;
            ranges.sort_by_key(|(start, end, _)| (*start, *end));
            for (start, end, value) in ranges {
                marks.push(MarkRangeView {
                    key: key.clone(),
                    start,
                    end,
                    value,
                });
            }
        }
        let mut inlines: Vec<InlineView> = self
            .inline_atoms(text_id)?
            .into_iter()
            .filter_map(|atom| {
                atom.visible_scalar_index.map(|index| InlineView {
                    index,
                    kind: atom.kind.id().to_owned(),
                    value: atom.value,
                })
            })
            .collect();
        inlines.sort_by_key(|inline| inline.index);
        Ok(TextView {
            text_id,
            visible: self.visible_text(text_id),
            marks,
            inlines,
        })
    }

    /// The view of one comment thread: its anchor text and resolved range, its status, and its
    /// messages in display order.
    pub fn comment_view(&self, comment_id: CommentId) -> Result<CommentView> {
        let thread = self.comment(comment_id).ok_or(CollabError::InvalidRange)?;
        let (start, end) = self.resolve_comment_range(comment_id)?;
        Ok(CommentView {
            comment_id,
            text_id: thread.anchor().start.text_id,
            start,
            end,
            status: thread.status(),
            messages: self.comment_messages(comment_id)?,
            quoted_context: thread.quoted_context().map(str::to_owned),
            created_by: thread.created_by().clone(),
        })
    }

    /// The resolution view of one declared reference field on `component_id`. Unknown components
    /// and unknown or non-reference fields return `CollabError::InvalidRange`.
    pub fn reference_resolution_view(
        &self,
        component_id: ComponentId,
        field: &str,
    ) -> Result<ReferenceResolutionView> {
        let kernel = &self.component_kernel;
        let component = kernel
            .generic_component(component_id)
            .ok_or(CollabError::InvalidRange)?;
        let definition = kernel
            .registry()
            .definition_by_hash(&component.definition_hash())
            .ok_or(CollabError::InvalidRange)?;
        let spec = definition
            .fields()
            .get(field)
            .ok_or(CollabError::InvalidRange)?;
        if !matches!(spec.kind, ComponentFieldKind::Reference { .. }) {
            return Err(CollabError::InvalidRange);
        }
        let Some(reference) = component.references().get(field) else {
            return Ok(ReferenceResolutionView::Unset);
        };
        let state = kernel
            .resolve_reference(self.scope_id, component_id, field)
            .ok_or(CollabError::InvalidRange)?;
        Ok(ReferenceResolutionView::Set {
            state,
            target_scope_id: reference.target_scope,
            target_component_id: reference.target_component,
        })
    }

    /// Every definition in the effective registry (`O` plus appended `131` definitions), ordered
    /// strictly ascending by `definition_hash`.
    pub fn effective_registry_view(&self) -> Result<Vec<([u8; 32], CanonicalValue)>> {
        self.component_kernel
            .registry()
            .definitions()
            .map(|definition| Ok((definition.hash(), definition.manifest()?)))
            .collect()
    }
}
