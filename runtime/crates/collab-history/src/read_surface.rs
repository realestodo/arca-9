//! Read surface (roadmap step 2, RM6): the closed grammar of the read queries that a binding
//! accepts as canonical CBOR, and the views that it returns.
//!
//! The grammar is the `read-query` rule and the view rules of `schemas/wire-protocol.cddl`:
//!
//! ```text
//! read-query = [1, component-id] / [2, placement-target] / [3, text-id]
//!            / [4] / [5, comment-id] / [6]
//!            / [7, component-id, field-name] / [8]
//! ```
//!
//! A view is a pure function of the canonical state: two replicas with the same state hash return
//! the same bytes for the same query. Text indices count Unicode scalar values, as in the host
//! commands. The decoder is strict, like the host command decoder: it accepts one definite
//! canonical CBOR item, so a codec failure is `Codec` or `LimitExceeded`, and a grammar failure
//! afterwards is `Structural` (or the identifier and range class of the shared codec).
//! An empty slot name in a placement target is `InvalidRange`, the class of the shared placement
//! target decoder; the CDDL rule `placement-target` does not express that bound.

use super::*;
use collab_types::{ComponentLifecycleState, ReferenceResolutionState};

/// Tags of the read queries: a component, the children of a target, a text, the comment
/// identities, a comment, the root texts, a reference resolution, and the effective registry.
pub const READ_QUERY_TAGS: [u64; 8] = [1, 2, 3, 4, 5, 6, 7, 8];

const TAG_COMPONENT: u64 = 1;
const TAG_CHILDREN: u64 = 2;
const TAG_TEXT: u64 = 3;
const TAG_COMMENT_IDS: u64 = 4;
const TAG_COMMENT: u64 = 5;
const TAG_ROOT_TEXTS: u64 = 6;
const TAG_RESOLVE_REFERENCE: u64 = 7;
const TAG_EFFECTIVE_REGISTRY: u64 = 8;

/// One read query.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReadQuery {
    /// The view of one component: its definition, lifecycle, fields, and slots.
    Component(ComponentId),
    /// The attached children of the scope root or of one slot, in order.
    Children(PlacementTarget),
    /// The view of one text: its visible text, mark ranges, and inline atoms.
    Text(TextId),
    /// The identities of every comment thread, ascending.
    CommentIds,
    /// The view of one comment thread.
    Comment(CommentId),
    /// The identities of the root texts, ascending.
    RootTexts,
    /// The derived resolution state and target of one declared reference field on a component.
    ResolveReference {
        component_id: ComponentId,
        field: String,
    },
    /// Every definition in the effective registry (`O` plus appended `131` definitions), ascending
    /// by `definition_hash`.
    EffectiveRegistry,
}

/// What a host reads of one field of a component.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FieldView {
    /// A register and its visible value. `None` when no write is visible, which is not the same
    /// as a visible null.
    Value(Option<CanonicalValue>),
    /// A map and its visible entries.
    Map(BTreeMap<String, CanonicalValue>),
    /// An owned text.
    OwnedText(TextId),
    /// A reference.
    Reference(ComponentReference),
}

/// What a host reads of one component.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComponentView {
    pub component_id: ComponentId,
    pub definition: PinnedDefinitionKey,
    pub lifecycle: ComponentLifecycleState,
    pub fields: BTreeMap<String, FieldView>,
    /// The slots that have children, by slot name: static slots and slot family members alike.
    pub slots: Vec<(String, Vec<ComponentId>)>,
}

/// One projected range of a mark, in Unicode scalar values.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MarkRangeView {
    pub key: String,
    pub start: usize,
    pub end: usize,
    pub value: CanonicalValue,
}

/// One visible inline atom, at its Unicode scalar index.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InlineView {
    pub index: usize,
    pub kind: String,
    pub value: CanonicalValue,
}

/// What a host reads of one text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextView {
    pub text_id: TextId,
    pub visible: String,
    /// By key, then by start.
    pub marks: Vec<MarkRangeView>,
    /// By index.
    pub inlines: Vec<InlineView>,
}

/// What a host reads of one comment thread.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommentView {
    pub comment_id: CommentId,
    pub text_id: TextId,
    pub start: usize,
    pub end: usize,
    pub status: CommentStatus,
    /// In display order (ADR-0024 rule K6).
    pub messages: Vec<(OperationId, CommentMessage)>,
    pub quoted_context: Option<String>,
    pub created_by: MetadataValue,
}

/// What a host reads for one declared reference field (`reference-resolution-view`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReferenceResolutionView {
    Unset,
    Set {
        state: ReferenceResolutionState,
        target_scope_id: ScopeId,
        target_component_id: ComponentId,
    },
}

fn tagged(tag: u64, argument: Option<CborValue>) -> CborValue {
    let mut items = vec![CborValue::Int(i128::from(tag))];
    items.extend(argument);
    CborValue::Array(items)
}

fn uint(value: usize) -> CborValue {
    CborValue::Int(value as i128)
}

fn identities<T: CborId>(ids: &[T]) -> CborValue {
    CborValue::Array(ids.iter().map(CborId::to_cbor).collect())
}

/// Encodes a read query as canonical CBOR.
pub fn encode_read_query(query: &ReadQuery) -> Result<Vec<u8>> {
    let value = match query {
        ReadQuery::Component(component_id) => tagged(TAG_COMPONENT, Some(component_id.to_cbor())),
        ReadQuery::Children(target) => tagged(TAG_CHILDREN, Some(placement_target_to_cbor(target))),
        ReadQuery::Text(text_id) => tagged(TAG_TEXT, Some(text_id.to_cbor())),
        ReadQuery::CommentIds => tagged(TAG_COMMENT_IDS, None),
        ReadQuery::Comment(comment_id) => tagged(TAG_COMMENT, Some(comment_id.to_cbor())),
        ReadQuery::RootTexts => tagged(TAG_ROOT_TEXTS, None),
        ReadQuery::ResolveReference {
            component_id,
            field,
        } => {
            if field.is_empty() || field.len() > 64 {
                return Err(CollabError::Structural(
                    "resolve-reference field-name must be 1..=64 UTF-8 bytes".into(),
                ));
            }
            CborValue::Array(vec![
                CborValue::Int(i128::from(TAG_RESOLVE_REFERENCE)),
                component_id.to_cbor(),
                CborValue::Text(field.clone()),
            ])
        }
        ReadQuery::EffectiveRegistry => tagged(TAG_EFFECTIVE_REGISTRY, None),
    };
    encode(&value).map_err(codec_error)
}

/// Decodes one read query. The tag and the length decide the form.
pub fn decode_read_query(bytes: &[u8]) -> Result<ReadQuery> {
    let value = decode_canonical_with_limits(bytes, DecodeLimits::change(collab_codec::MIB))
        .map_err(CollabError::from)?;
    read_query_from_cbor(value).map_err(|error| match error {
        // The bytes were canonical CBOR, so a later shape failure is a grammar failure.
        CollabError::Codec(message) => CollabError::Structural(message),
        other => other,
    })
}

fn read_query_from_cbor(value: CborValue) -> Result<ReadQuery> {
    let items = expect_array_min(value, 1, "read-query").map_err(codec_error)?;
    let len = items.len();
    let mut items = items.into_iter();
    let tag = expect_u64(take(&mut items), "read-query-tag").map_err(codec_error)?;
    match (tag, len) {
        (TAG_COMPONENT, 2) => Ok(ReadQuery::Component(ComponentId::from_cbor_as(
            take(&mut items),
            "read-query-component",
        )?)),
        (TAG_CHILDREN, 2) => Ok(ReadQuery::Children(placement_target_from_cbor(take(
            &mut items,
        ))?)),
        (TAG_TEXT, 2) => Ok(ReadQuery::Text(TextId::from_cbor_as(
            take(&mut items),
            "read-query-text",
        )?)),
        (TAG_COMMENT_IDS, 1) => Ok(ReadQuery::CommentIds),
        (TAG_COMMENT, 2) => Ok(ReadQuery::Comment(CommentId::from_cbor_as(
            take(&mut items),
            "read-query-comment",
        )?)),
        (TAG_ROOT_TEXTS, 1) => Ok(ReadQuery::RootTexts),
        (TAG_RESOLVE_REFERENCE, 3) => {
            let component_id = ComponentId::from_cbor_as(
                take(&mut items),
                "read-query-resolve-reference-component",
            )?;
            let field = expect_text(take(&mut items), "read-query-resolve-reference-field")
                .map_err(codec_error)?;
            if field.is_empty() || field.len() > 64 {
                return Err(CollabError::Structural(
                    "resolve-reference field-name must be 1..=64 UTF-8 bytes".into(),
                ));
            }
            Ok(ReadQuery::ResolveReference {
                component_id,
                field,
            })
        }
        (TAG_EFFECTIVE_REGISTRY, 1) => Ok(ReadQuery::EffectiveRegistry),
        _ => Err(CollabError::Structural(
            "a read query is one of the eight tagged forms".into(),
        )),
    }
}

/// Encodes a component view as canonical CBOR.
pub fn encode_component_view(view: &ComponentView) -> Result<Vec<u8>> {
    let lifecycle = match &view.lifecycle {
        ComponentLifecycleState::Attached { target, index } => CborValue::Array(vec![
            CborValue::Int(0),
            placement_target_to_cbor(target),
            CborValue::Int(i128::from(*index)),
        ]),
        ComponentLifecycleState::Detached => CborValue::Array(vec![CborValue::Int(1)]),
        ComponentLifecycleState::Tombstoned => CborValue::Array(vec![CborValue::Int(2)]),
    };
    let mut fields = Vec::new();
    for (name, field) in &view.fields {
        let encoded = match field {
            FieldView::Value(None) => CborValue::Array(vec![CborValue::Int(0)]),
            FieldView::Value(Some(value)) => {
                CborValue::Array(vec![CborValue::Int(0), canonical_value_to_cbor(value)?])
            }
            FieldView::Map(entries) => {
                let mut items = Vec::new();
                for (key, value) in entries {
                    items.push((
                        CborValue::Text(key.clone()),
                        canonical_value_to_cbor(value)?,
                    ));
                }
                CborValue::Array(vec![
                    CborValue::Int(1),
                    canonical_map(items).map_err(codec_error)?,
                ])
            }
            FieldView::OwnedText(text_id) => {
                CborValue::Array(vec![CborValue::Int(2), text_id.to_cbor()])
            }
            FieldView::Reference(reference) => CborValue::Array(vec![
                CborValue::Int(3),
                CborValue::Array(vec![
                    reference.target_scope.to_cbor(),
                    reference.target_component.to_cbor(),
                ]),
            ]),
        };
        fields.push((CborValue::Text(name.clone()), encoded));
    }
    let slots = view
        .slots
        .iter()
        .map(|(slot, children)| {
            CborValue::Array(vec![CborValue::Text(slot.clone()), identities(children)])
        })
        .collect();
    encode(&CborValue::Array(vec![
        view.component_id.to_cbor(),
        CborValue::Array(vec![
            CborValue::Text(view.definition.type_id.clone()),
            CborValue::Int(i128::from(view.definition.schema_version)),
            CborValue::Bytes(view.definition.definition_hash.to_vec()),
        ]),
        lifecycle,
        canonical_map(fields).map_err(codec_error)?,
        CborValue::Array(slots),
    ]))
    .map_err(codec_error)
}

/// Encodes the ordered children of a target as canonical CBOR.
pub fn encode_component_children(children: &[ComponentId]) -> Result<Vec<u8>> {
    encode(&identities(children)).map_err(codec_error)
}

/// Encodes a text view as canonical CBOR.
pub fn encode_text_view(view: &TextView) -> Result<Vec<u8>> {
    let mut marks = Vec::new();
    for mark in &view.marks {
        marks.push(CborValue::Array(vec![
            CborValue::Text(mark.key.clone()),
            uint(mark.start),
            uint(mark.end),
            canonical_value_to_cbor(&mark.value)?,
        ]));
    }
    let mut inlines = Vec::new();
    for inline in &view.inlines {
        inlines.push(CborValue::Array(vec![
            uint(inline.index),
            CborValue::Text(inline.kind.clone()),
            canonical_value_to_cbor(&inline.value)?,
        ]));
    }
    encode(&CborValue::Array(vec![
        view.text_id.to_cbor(),
        CborValue::Text(view.visible.clone()),
        CborValue::Array(marks),
        CborValue::Array(inlines),
    ]))
    .map_err(codec_error)
}

/// Encodes the comment identities as canonical CBOR.
pub fn encode_comment_ids(ids: &[CommentId]) -> Result<Vec<u8>> {
    encode(&identities(ids)).map_err(codec_error)
}

/// Encodes a comment view as canonical CBOR.
pub fn encode_comment_view(view: &CommentView) -> Result<Vec<u8>> {
    let messages = view
        .messages
        .iter()
        .map(|(operation_id, message)| {
            CborValue::Array(vec![
                operation_id_to_cbor(operation_id),
                metadata_value_to_cbor(&message.author),
                CborValue::Text(message.body.clone()),
            ])
        })
        .collect();
    encode(&CborValue::Array(vec![
        view.comment_id.to_cbor(),
        view.text_id.to_cbor(),
        CborValue::Array(vec![uint(view.start), uint(view.end)]),
        CborValue::Int(match view.status {
            CommentStatus::Open => 0,
            CommentStatus::Resolved => 1,
        }),
        CborValue::Array(messages),
        view.quoted_context
            .as_ref()
            .map_or(CborValue::Null, |text| CborValue::Text(text.clone())),
        metadata_value_to_cbor(&view.created_by),
    ]))
    .map_err(codec_error)
}

/// Encodes the root text identities as canonical CBOR.
pub fn encode_root_texts(ids: &[TextId]) -> Result<Vec<u8>> {
    encode(&identities(ids)).map_err(codec_error)
}

/// Encodes a reference resolution view (`reference-resolution-view`) as canonical CBOR.
pub fn encode_reference_resolution_view(view: &ReferenceResolutionView) -> Result<Vec<u8>> {
    let value = match view {
        ReferenceResolutionView::Unset => CborValue::Null,
        ReferenceResolutionView::Set {
            state,
            target_scope_id,
            target_component_id,
        } => {
            let state_tag = match state {
                ReferenceResolutionState::Resolved => 0,
                ReferenceResolutionState::MissingLoadable => 1,
                ReferenceResolutionState::Tombstoned => 2,
                ReferenceResolutionState::Inaccessible => 3,
                ReferenceResolutionState::InvalidType => 4,
            };
            CborValue::Array(vec![
                CborValue::Int(state_tag),
                CborValue::Array(vec![
                    target_scope_id.to_cbor(),
                    target_component_id.to_cbor(),
                ]),
            ])
        }
    };
    encode(&value).map_err(codec_error)
}

/// Decodes a canonical `reference-resolution-view` payload.
pub fn decode_reference_resolution_view(bytes: &[u8]) -> Result<ReferenceResolutionView> {
    let grammar = |err: CollabError| match err {
        CollabError::Codec(msg) => CollabError::Structural(msg),
        other => other,
    };
    let value = decode_canonical_with_limits(bytes, DecodeLimits::change(collab_codec::MIB))
        .map_err(CollabError::from)?;
    if value == CborValue::Null {
        return Ok(ReferenceResolutionView::Unset);
    }
    let mut items = expect_array(value, 2, "reference-resolution-view")
        .map_err(codec_error)
        .map_err(grammar)?
        .into_iter();
    let state_tag = expect_u64(take(&mut items), "reference-resolution-state")
        .map_err(codec_error)
        .map_err(grammar)?;
    let state = match state_tag {
        0 => ReferenceResolutionState::Resolved,
        1 => ReferenceResolutionState::MissingLoadable,
        2 => ReferenceResolutionState::Tombstoned,
        3 => ReferenceResolutionState::Inaccessible,
        4 => ReferenceResolutionState::InvalidType,
        _ => {
            return Err(CollabError::Structural(
                "reference-resolution-state must be 0..=4".into(),
            ));
        }
    };
    let mut target = expect_array(take(&mut items), 2, "component-reference")
        .map_err(codec_error)
        .map_err(grammar)?
        .into_iter();
    let target_scope_id =
        ScopeId::from_cbor_as(take(&mut target), "target-scope").map_err(grammar)?;
    let target_component_id =
        ComponentId::from_cbor_as(take(&mut target), "target-component").map_err(grammar)?;
    Ok(ReferenceResolutionView::Set {
        state,
        target_scope_id,
        target_component_id,
    })
}

/// Encodes the effective registry (`[* [definition-hash, component-definition-v1]]`) as canonical CBOR.
pub fn encode_effective_registry_view(entries: &[([u8; 32], CanonicalValue)]) -> Result<Vec<u8>> {
    if entries.windows(2).any(|pair| pair[0].0 >= pair[1].0) {
        return Err(CollabError::Structural(
            "effective-registry-view entries must be strictly ascending by definition-hash".into(),
        ));
    }
    let mut items = Vec::with_capacity(entries.len());
    for (hash, manifest) in entries {
        items.push(CborValue::Array(vec![
            CborValue::Bytes(hash.to_vec()),
            canonical_value_to_cbor(manifest)?,
        ]));
    }
    encode(&CborValue::Array(items)).map_err(codec_error)
}

const COMPONENT_DEFINITION_HASH_DOMAIN: &[u8] = b"collab-runtime/component-definition/v1\0";

/// Decodes a canonical `effective-registry-view` payload.
pub fn decode_effective_registry_view(bytes: &[u8]) -> Result<Vec<([u8; 32], CanonicalValue)>> {
    let grammar = |err: CollabError| match err {
        CollabError::Codec(msg) => CollabError::Structural(msg),
        other => other,
    };
    let value = decode_canonical_with_limits(
        bytes,
        DecodeLimits::snapshot(collab_types::MAX_SNAPSHOT_BYTES_V1),
    )
    .map_err(CollabError::from)?;
    let CborValue::Array(raw_entries) = value else {
        return Err(CollabError::Structural(
            "effective-registry-view must be an array".into(),
        ));
    };
    let mut out = Vec::with_capacity(raw_entries.len());
    for entry in raw_entries {
        let mut pair = expect_array(entry, 2, "effective-registry-entry")
            .map_err(codec_error)
            .map_err(grammar)?
            .into_iter();
        let raw_hash = expect_bytes(take(&mut pair), "definition-hash")
            .map_err(codec_error)
            .map_err(grammar)?;
        let hash: [u8; 32] =
            raw_hash
                .as_slice()
                .try_into()
                .map_err(|_| CollabError::InvalidIdLength {
                    expected: 32,
                    actual: raw_hash.len(),
                })?;
        let manifest = canonical_value_from_cbor(take(&mut pair)).map_err(grammar)?;
        crate::reapply_plan::validate_component_definition_v1_shape(&manifest)?;
        let manifest_bytes = encode(&canonical_value_to_cbor(&manifest)?).map_err(codec_error)?;
        let mut hasher = Sha256::new();
        hasher.update(COMPONENT_DEFINITION_HASH_DOMAIN);
        hasher.update(&manifest_bytes);
        if hasher.finalize().as_slice() != hash.as_slice() {
            return Err(CollabError::Structural(
                "effective-registry-view definition-hash does not match manifest SHA-256".into(),
            ));
        }
        out.push((hash, manifest));
    }
    if out.windows(2).any(|pair| pair[0].0 >= pair[1].0) {
        return Err(CollabError::Structural(
            "effective-registry-view entries must be strictly ascending by definition-hash".into(),
        ));
    }
    Ok(out)
}
