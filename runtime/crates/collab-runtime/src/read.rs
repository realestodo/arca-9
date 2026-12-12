//! The read surface (roadmap step 2, RM6): answers a read query against the materialized state.
//!
//! Every view is a function of the canonical state alone, so two replicas with the same state
//! hash give the same bytes. A read takes `&self` and changes nothing. A read never
//! walks the document: a component view reads one component, its definition, and its own slots.
//! Two costs are not constant per item returned: the index of an attached component is `O(log n)`
//! in its siblings, and the display order of the messages of a comment builds a sparse causal
//! frontier DAG (`O((V + A * V) log V)` across `V` messages and `A` distinct message authors).

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use collab_codec::{encode, CborValue};
use collab_history::{
    decode_read_query, encode_comment_ids, encode_comment_view, encode_component_children,
    encode_component_view, encode_document_view, encode_effective_registry_view,
    encode_placement_diagnostics_view, encode_read_batch_view, encode_reference_resolution_view,
    encode_root_texts, encode_scope_policy_view, encode_subtree_view, encode_text_anchor_v1,
    encode_text_view, sha256_bytes, CommentView, ComponentView, DocumentView,
    EffectiveRegistryEntry, FieldView, InlineView, MarkRangeView, PlacementDiagnosticView,
    PlacementDiagnosticsView, ReadBatchView, ReadQuery, ReferenceResolutionView, SubtreeView,
    TextView, MAX_READ_BATCH_QUERIES,
};
use collab_snapshot::kernel::{ComponentFieldKind, GenericFieldState};
use collab_types::{
    CollabError, CommentId, ComponentId, ComponentLifecycleState, PinnedDefinitionKey,
    PlacementAction, PlacementTarget, Result, TextId,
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
            ReadQuery::ScopePolicy => encode_scope_policy_view(self.scope_policy_view()),
            ReadQuery::SubtreeRead {
                component_id,
                include_texts,
                include_comments,
                max_depth,
            } => self.read_subtree_view_cbor(
                *component_id,
                *include_texts,
                *include_comments,
                *max_depth,
            ),
            ReadQuery::DocumentRead {
                include_texts,
                include_comments,
                include_detached,
                include_registry,
            } => encode_document_view(&self.document_view(
                *include_texts,
                *include_comments,
                *include_detached,
                *include_registry,
            )?),
            ReadQuery::ReadBatch { queries } => {
                if queries.is_empty() || queries.len() > MAX_READ_BATCH_QUERIES {
                    return Err(CollabError::Structural(format!(
                        "read-batch must contain 1..={MAX_READ_BATCH_QUERIES} queries"
                    )));
                }
                let mut responses = Vec::with_capacity(queries.len());
                for sub in queries {
                    if matches!(sub, ReadQuery::ReadBatch { .. }) {
                        return Err(CollabError::Structural(
                            "read-batch queries cannot nest".into(),
                        ));
                    }
                    responses.push(self.read_query(sub)?);
                }
                encode_read_batch_view(&ReadBatchView(responses))
            }
            ReadQuery::PlacementDiagnostics => encode_placement_diagnostics_view(
                &PlacementDiagnosticsView(self.placement_diagnostics()),
            ),
            ReadQuery::AnchorAt {
                text_id,
                scalar_index,
                association,
            } => {
                let anchor = self.anchor_at(*text_id, *scalar_index as usize, *association)?;
                Ok(encode(&CborValue::Bytes(encode_text_anchor_v1(&anchor)?))?)
            }
            ReadQuery::ResolveAnchor(anchor) => {
                // Ephemeral cursors can arrive before their edits. Preserve the other
                // entries in an atomic ReadBatch while this peer awaits its origins.
                let value = match self.resolve_anchor(anchor) {
                    Ok(index) => CborValue::Int(index as i128),
                    Err(CollabError::InvalidAnchor) => CborValue::Null,
                    Err(error) => return Err(error),
                };
                Ok(encode(&value)?)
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
                let children = kernel.placement_children_vec(&target).unwrap_or_default();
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
        Ok(kernel.placement_children_vec(target).unwrap_or_default())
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
    pub fn effective_registry_view(&self) -> Result<Vec<EffectiveRegistryEntry>> {
        self.component_kernel
            .registry()
            .definitions()
            .map(|definition| Ok((definition.hash(), definition.manifest()?)))
            .collect()
    }

    /// The canonical scope-policy state view (`None` when no operation 132 has been admitted).
    pub fn scope_policy_view(&self) -> Option<&collab_types::ScopePolicyState> {
        let state = self.component_kernel.scope_policy();
        (!state.is_empty()).then_some(state)
    }

    /// Canonical SHA-256 digest of the canonical `text-view` CBOR for `text_id` (`ADR-0029`
    /// Item 4 `TextHashEquals`). Returns `CollabError::InvalidRange` when `text_id` is absent.
    pub fn text_hash(&self, text_id: TextId) -> Result<[u8; 32]> {
        let cbor = encode_text_view(&self.text_view(text_id)?)?;
        Ok(sha256_bytes(&cbor))
    }

    /// Reads the attached subtree rooted at `component_id` via iterative BFS respecting
    /// `max_depth` (`Some(0)` = root only, `None` = unlimited). Returns `CollabError::InvalidRange`
    /// when `component_id` does not exist. All output vectors (`components`, `texts`, `comments`)
    /// are sorted strictly ascending by identifier bytes.
    pub fn subtree_view(
        &self,
        component_id: ComponentId,
        include_texts: bool,
        include_comments: bool,
        max_depth: Option<u64>,
    ) -> Result<SubtreeView> {
        let kernel = &self.component_kernel;
        if kernel.generic_component(component_id).is_none() {
            return Err(CollabError::InvalidRange);
        }
        let mut visited: BTreeSet<ComponentId> = BTreeSet::new();
        let mut queue: VecDeque<(ComponentId, u64)> = VecDeque::new();
        visited.insert(component_id);
        queue.push_back((component_id, 0));

        while let Some((current, depth)) = queue.pop_front() {
            if max_depth.is_some_and(|limit| depth >= limit) {
                continue;
            }
            for target in kernel.placement_slots_of(current).unwrap_or_default() {
                for child in kernel.placement_children_vec(&target).unwrap_or_default() {
                    if visited.insert(child) {
                        queue.push_back((child, depth.saturating_add(1)));
                    }
                }
            }
        }

        let mut components = Vec::with_capacity(visited.len());
        let mut owned_text_ids: BTreeSet<TextId> = BTreeSet::new();
        for cid in visited {
            let view = self.component_view(cid)?;
            if include_texts || include_comments {
                for field in view.fields.values() {
                    if let FieldView::OwnedText(tid) = field {
                        owned_text_ids.insert(*tid);
                    }
                }
            }
            components.push(view);
        }

        let texts = if include_texts {
            let mut out = Vec::with_capacity(owned_text_ids.len());
            for tid in &owned_text_ids {
                out.push(self.text_view(*tid)?);
            }
            out
        } else {
            Vec::new()
        };

        let comments = if include_comments {
            let mut out = Vec::new();
            for (comment_id, thread) in self.comments.iter() {
                if owned_text_ids.contains(&thread.anchor().start.text_id) {
                    out.push(self.comment_view(*comment_id)?);
                }
            }
            out
        } else {
            Vec::new()
        };

        Ok(SubtreeView {
            root: component_id,
            components,
            texts,
            comments,
        })
    }

    /// Encodes the deterministic `subtree-view` CBOR for `component_id` (`ADR-0029` Item 6).
    pub fn read_subtree_view_cbor(
        &self,
        component_id: ComponentId,
        include_texts: bool,
        include_comments: bool,
        max_depth: Option<u64>,
    ) -> Result<Vec<u8>> {
        encode_subtree_view(&self.subtree_view(
            component_id,
            include_texts,
            include_comments,
            max_depth,
        )?)
    }

    /// Canonical SHA-256 digest of [`Self::read_subtree_view_cbor`] (`ADR-0029` Item 4
    /// `SubtreeHashEquals` & Item 6).
    pub fn subtree_hash(
        &self,
        component_id: ComponentId,
        include_texts: bool,
        include_comments: bool,
        max_depth: Option<u64>,
    ) -> Result<[u8; 32]> {
        let cbor =
            self.read_subtree_view_cbor(component_id, include_texts, include_comments, max_depth)?;
        Ok(sha256_bytes(&cbor))
    }

    /// Reads the whole document (`ADR-0029` Item 6 `DocumentRead`).
    ///
    /// - `components`: always includes `Attached` components, includes `Detached` components iff
    ///   `include_detached` is true, and excludes `Tombstoned` components. Sorted strictly
    ///   ascending by `ComponentId`.
    /// - `texts`: when `include_texts` is true, includes all root texts plus every owned text of
    ///   the included components, sorted strictly ascending by `TextId`.
    /// - `comments`: when `include_comments` is true, includes all comment threads anchored on
    ///   included texts (root texts plus owned texts of included components), sorted strictly
    ///   ascending by `CommentId`.
    /// - `registry`: when `include_registry` is true, includes the effective registry sorted
    ///   strictly ascending by `definition_hash`.
    pub fn document_view(
        &self,
        include_texts: bool,
        include_comments: bool,
        include_detached: bool,
        include_registry: bool,
    ) -> Result<DocumentView> {
        let root_children = self.children_view(&PlacementTarget::ScopeRoot)?;
        let mut root_texts: Vec<TextId> = self
            .component_kernel
            .root_texts()
            .map(|(text_id, _)| text_id)
            .collect();
        root_texts.sort();

        let collect_text_ids = include_texts || include_comments;
        let mut components = Vec::new();
        let mut text_ids: BTreeSet<TextId> = BTreeSet::new();
        if collect_text_ids {
            text_ids.extend(root_texts.iter().copied());
        }
        for generic in self.component_kernel.generic_components() {
            let cid = generic.component_id();
            let lifecycle = self
                .component_kernel
                .placement_lifecycle(cid)
                .ok_or(CollabError::InvalidRange)?;
            let include = match lifecycle {
                ComponentLifecycleState::Attached { .. } => true,
                ComponentLifecycleState::Detached => include_detached,
                ComponentLifecycleState::Tombstoned => false,
            };
            if !include {
                continue;
            }
            let view = self.component_view(cid)?;
            if collect_text_ids {
                for field in view.fields.values() {
                    if let FieldView::OwnedText(tid) = field {
                        text_ids.insert(*tid);
                    }
                }
            }
            components.push(view);
        }

        let texts = if include_texts {
            let mut out = Vec::with_capacity(text_ids.len());
            for tid in &text_ids {
                out.push(self.text_view(*tid)?);
            }
            out
        } else {
            Vec::new()
        };

        let comments = if include_comments {
            let mut out = Vec::new();
            for (comment_id, thread) in self.comments.iter() {
                if text_ids.contains(&thread.anchor().start.text_id) {
                    out.push(self.comment_view(*comment_id)?);
                }
            }
            out
        } else {
            Vec::new()
        };

        let registry = if include_registry {
            Some(self.effective_registry_view()?)
        } else {
            None
        };

        Ok(DocumentView {
            root_children,
            root_texts,
            components,
            texts,
            comments,
            registry,
        })
    }

    /// Returns the placement diagnostics recorded by the maintained placement reducer (`ADR-0029`
    /// Item 10), resolving each diagnostic's `target` from the explicit placement log in O(log L).
    pub fn placement_diagnostics(&self) -> Vec<PlacementDiagnosticView> {
        let log = self.component_kernel.explicit_placement_log();
        self.component_kernel
            .placement_diagnostics()
            .unwrap_or(&[])
            .iter()
            .map(|diag| {
                let target = log
                    .get(&diag.operation_id)
                    .and_then(|entry| match &entry.action {
                        PlacementAction::Attach { target, .. }
                        | PlacementAction::Move { target, .. }
                        | PlacementAction::Restore { target, .. } => Some(target.clone()),
                        PlacementAction::Detach | PlacementAction::Tombstone => None,
                    });
                PlacementDiagnosticView {
                    operation_id: diag.operation_id,
                    component_id: diag.component_id,
                    reason: diag.reason,
                    target,
                }
            })
            .collect()
    }
}
