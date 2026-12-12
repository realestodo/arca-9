//! Read surface (roadmap step 2, RM6): the closed grammar of the read queries that a binding
//! accepts as canonical CBOR, and the views that it returns.
//!
//! The `read-query` rule and view rules in `schemas/wire-protocol.cddl` define the grammar.
//!
//! A view is a pure function of the canonical state: two replicas with the same state hash return
//! the same bytes for the same query. Text indices count Unicode scalar values, as in the host
//! commands. The decoder is strict, like the host command decoder: it accepts one definite
//! canonical CBOR item, so a codec failure is `Codec` or `LimitExceeded`, and a grammar failure
//! afterwards is `Structural` (or the identifier and range class of the shared codec).
//! An empty slot name in a placement target is `InvalidRange`, the class of the shared placement
//! target decoder; the CDDL rule `placement-target` does not express that bound.

use super::*;
use collab_types::{
    ComponentLifecycleState, PlacementConflictReason, ReferenceResolutionState, SeedTextRunSpan,
    SuccessorIdMap,
};

/// Tags of the read queries: a component, the children of a target, a text, the comment
/// identities, a comment, the root texts, a reference resolution, the effective registry, the
/// document scope policy, a subtree read, a document read, a batched read, and placement
/// diagnostics, anchor capture and resolution (`ADR-0032`).
pub const READ_QUERY_TAGS: [u64; 15] = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15];

/// Maximum number of queries permitted inside a single `ReadQuery::ReadBatch` (`ADR-0029` Item 6).
pub const MAX_READ_BATCH_QUERIES: usize = 256;

/// Canonical wire format version of `budget-report-view` (`ADR-0029` Item 8).
pub const BUDGET_REPORT_VIEW_VERSION: u64 = 1;

/// Canonical wire format version of `successor-id-map` (`ADR-0029` Addition A).
pub const SUCCESSOR_ID_MAP_VERSION: u64 = 1;

const TAG_COMPONENT: u64 = 1;
const TAG_CHILDREN: u64 = 2;
const TAG_TEXT: u64 = 3;
const TAG_COMMENT_IDS: u64 = 4;
const TAG_COMMENT: u64 = 5;
const TAG_ROOT_TEXTS: u64 = 6;
const TAG_RESOLVE_REFERENCE: u64 = 7;
const TAG_EFFECTIVE_REGISTRY: u64 = 8;
const TAG_SCOPE_POLICY: u64 = 9;
const TAG_SUBTREE_READ: u64 = 10;
const TAG_DOCUMENT_READ: u64 = 11;
const TAG_READ_BATCH: u64 = 12;
const TAG_PLACEMENT_DIAGNOSTICS: u64 = 13;
const TAG_ANCHOR_AT: u64 = 14;
const TAG_RESOLVE_ANCHOR: u64 = 15;

/// One entry of the effective component registry (`[definition-hash, component-definition-v1]`).
pub type EffectiveRegistryEntry = ([u8; 32], CanonicalValue);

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
    /// The document scope policy state (`scope-policy-view = scope-policy-state / null`, ADR-0027).
    ScopePolicy,
    /// A single-request deterministic read of `component_id` and its attached subtree up to
    /// `max_depth` (`Some(0)` = root only, `None` = unlimited), optionally including owned texts
    /// and comments anchored on those owned texts (`ADR-0029` Item 6).
    SubtreeRead {
        component_id: ComponentId,
        include_texts: bool,
        include_comments: bool,
        max_depth: Option<u64>,
    },
    /// A single-request deterministic read of the whole document (`ADR-0029` Item 6).
    DocumentRead {
        include_texts: bool,
        include_comments: bool,
        include_detached: bool,
        include_registry: bool,
    },
    /// An atomic batch of `1..=256` non-nesting read queries evaluated against one consistent
    /// snapshot (`ADR-0029` Item 6).
    ReadBatch { queries: Vec<ReadQuery> },
    /// The canonical placement diagnostics recorded by the placement reducer (`ADR-0029` Item 10).
    PlacementDiagnostics,
    /// Capture a gap in Unicode scalars, returning a byte string containing text-anchor-v1.
    AnchorAt {
        text_id: TextId,
        scalar_index: u32,
        association: AnchorAssociation,
    },
    /// Resolve a gap to a scalar index, or null if its origins are not present in this state.
    ResolveAnchor(TextAnchor),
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

/// What a host reads for a `SubtreeRead` query (`subtree-view`, `ADR-0029` Item 6).
/// `components`, `texts`, and `comments` are strictly ascending by their identifier bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubtreeView {
    pub root: ComponentId,
    pub components: Vec<ComponentView>,
    pub texts: Vec<TextView>,
    pub comments: Vec<CommentView>,
}

/// What a host reads for a `DocumentRead` query (`document-view`, `ADR-0029` Item 6).
/// `root_children` is in placement order; `root_texts`, `components`, `texts`, `comments`, and
/// `registry` are strictly ascending by their identifier/hash bytes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DocumentView {
    pub root_children: Vec<ComponentId>,
    pub root_texts: Vec<TextId>,
    pub components: Vec<ComponentView>,
    pub texts: Vec<TextView>,
    pub comments: Vec<CommentView>,
    pub registry: Option<Vec<EffectiveRegistryEntry>>,
}

/// What a host reads for a `ReadBatch` query (`read-batch-view = [* bstr]`, `ADR-0029` Item 6).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReadBatchView(pub Vec<Vec<u8>>);

/// One placement conflict diagnostic projected on the read surface (`ADR-0029` Item 10).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlacementDiagnosticView {
    pub operation_id: OperationId,
    pub component_id: ComponentId,
    pub reason: PlacementConflictReason,
    pub target: Option<PlacementTarget>,
}

/// What a host reads for a `PlacementDiagnostics` query (`placement-diagnostics-view`,
/// `ADR-0029` Item 10).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlacementDiagnosticsView(pub Vec<PlacementDiagnosticView>);

/// Budget threshold tier (`budget-tier = 0 / 1 / 2 / 3`, `ADR-0029` Item 8).
#[repr(u8)]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum BudgetTier {
    Ok = 0,
    SoftWarning70 = 1,
    Critical90 = 2,
    HardLimit = 3,
}

impl BudgetTier {
    pub const fn as_u64(self) -> u64 {
        match self {
            Self::Ok => 0,
            Self::SoftWarning70 => 1,
            Self::Critical90 => 2,
            Self::HardLimit => 3,
        }
    }

    pub const fn from_u64(code: u64) -> Option<Self> {
        match code {
            0 => Some(Self::Ok),
            1 => Some(Self::SoftWarning70),
            2 => Some(Self::Critical90),
            3 => Some(Self::HardLimit),
            _ => None,
        }
    }
}

/// One dimension of `budget-report-view` (`ADR-0029` Item 8).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BudgetDimensionView {
    pub name: String,
    pub used: u64,
    pub hard_limit: u64,
    pub reserve_limit: u64,
    pub tier: BudgetTier,
}

/// Canonical wire view of a runtime budget report (`budget-report-view`, `ADR-0029` Item 8).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BudgetReportView {
    pub version: u64,
    pub highest_tier: BudgetTier,
    pub dimensions: Vec<BudgetDimensionView>,
}

fn expect_bool(value: CborValue, shape: &'static str) -> Result<bool> {
    match value {
        CborValue::Bool(flag) => Ok(flag),
        _ => Err(CollabError::Structural(format!("{shape} must be a bool"))),
    }
}

fn read_query_to_cbor(query: &ReadQuery, allow_batch: bool) -> Result<CborValue> {
    Ok(match query {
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
        ReadQuery::ScopePolicy => tagged(TAG_SCOPE_POLICY, None),
        ReadQuery::SubtreeRead {
            component_id,
            include_texts,
            include_comments,
            max_depth,
        } => CborValue::Array(vec![
            CborValue::Int(i128::from(TAG_SUBTREE_READ)),
            component_id.to_cbor(),
            CborValue::Bool(*include_texts),
            CborValue::Bool(*include_comments),
            max_depth.map_or(CborValue::Null, |depth| CborValue::Int(i128::from(depth))),
        ]),
        ReadQuery::DocumentRead {
            include_texts,
            include_comments,
            include_detached,
            include_registry,
        } => CborValue::Array(vec![
            CborValue::Int(i128::from(TAG_DOCUMENT_READ)),
            CborValue::Bool(*include_texts),
            CborValue::Bool(*include_comments),
            CborValue::Bool(*include_detached),
            CborValue::Bool(*include_registry),
        ]),
        ReadQuery::ReadBatch { queries } => {
            if !allow_batch {
                return Err(CollabError::Structural(
                    "read-batch queries cannot nest".into(),
                ));
            }
            if queries.is_empty() || queries.len() > MAX_READ_BATCH_QUERIES {
                return Err(CollabError::Structural(format!(
                    "read-batch must contain 1..={MAX_READ_BATCH_QUERIES} queries"
                )));
            }
            let encoded = queries
                .iter()
                .map(|sub| read_query_to_cbor(sub, false))
                .collect::<Result<Vec<_>>>()?;
            CborValue::Array(vec![
                CborValue::Int(i128::from(TAG_READ_BATCH)),
                CborValue::Array(encoded),
            ])
        }
        ReadQuery::PlacementDiagnostics => tagged(TAG_PLACEMENT_DIAGNOSTICS, None),
        ReadQuery::AnchorAt {
            text_id,
            scalar_index,
            association,
        } => CborValue::Array(vec![
            CborValue::Int(i128::from(TAG_ANCHOR_AT)),
            text_id.to_cbor(),
            CborValue::Int(i128::from(*scalar_index)),
            CborValue::Int(i128::from(anchor_association_to_u64(*association))),
        ]),
        ReadQuery::ResolveAnchor(anchor) => tagged(
            TAG_RESOLVE_ANCHOR,
            Some(CborValue::Bytes(encode_text_anchor_v1(anchor)?)),
        ),
    })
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
    let value = read_query_to_cbor(query, true)?;
    encode(&value).map_err(codec_error)
}

/// Decodes one read query. The tag and the length decide the form.
pub fn decode_read_query(bytes: &[u8]) -> Result<ReadQuery> {
    let value = decode_canonical_with_limits(bytes, DecodeLimits::change(collab_codec::MIB))
        .map_err(CollabError::from)?;
    read_query_from_cbor(value, true).map_err(|error| match error {
        // The bytes were canonical CBOR, so a later shape failure is a grammar failure.
        CollabError::Codec(message) => CollabError::Structural(message),
        other => other,
    })
}

fn read_query_from_cbor(value: CborValue, allow_batch: bool) -> Result<ReadQuery> {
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
        (TAG_SCOPE_POLICY, 1) => Ok(ReadQuery::ScopePolicy),
        (TAG_SUBTREE_READ, 5) => {
            let component_id =
                ComponentId::from_cbor_as(take(&mut items), "read-query-subtree-component")?;
            let include_texts = expect_bool(take(&mut items), "subtree-include-texts")?;
            let include_comments = expect_bool(take(&mut items), "subtree-include-comments")?;
            let max_depth = match take(&mut items) {
                CborValue::Null => None,
                other => Some(expect_u64(other, "subtree-max-depth").map_err(codec_error)?),
            };
            Ok(ReadQuery::SubtreeRead {
                component_id,
                include_texts,
                include_comments,
                max_depth,
            })
        }
        (TAG_DOCUMENT_READ, 5) => {
            let include_texts = expect_bool(take(&mut items), "document-include-texts")?;
            let include_comments = expect_bool(take(&mut items), "document-include-comments")?;
            let include_detached = expect_bool(take(&mut items), "document-include-detached")?;
            let include_registry = expect_bool(take(&mut items), "document-include-registry")?;
            Ok(ReadQuery::DocumentRead {
                include_texts,
                include_comments,
                include_detached,
                include_registry,
            })
        }
        (TAG_READ_BATCH, 2) => {
            if !allow_batch {
                return Err(CollabError::Structural(
                    "read-batch queries cannot nest".into(),
                ));
            }
            let raw_queries =
                expect_array_min(take(&mut items), 1, "read-batch-queries").map_err(codec_error)?;
            if raw_queries.len() > MAX_READ_BATCH_QUERIES {
                return Err(CollabError::Structural(format!(
                    "read-batch must contain 1..={MAX_READ_BATCH_QUERIES} queries"
                )));
            }
            let queries = raw_queries
                .into_iter()
                .map(|item| read_query_from_cbor(item, false))
                .collect::<Result<Vec<_>>>()?;
            Ok(ReadQuery::ReadBatch { queries })
        }
        (TAG_PLACEMENT_DIAGNOSTICS, 1) => Ok(ReadQuery::PlacementDiagnostics),
        (TAG_ANCHOR_AT, 4) => Ok(ReadQuery::AnchorAt {
            text_id: TextId::from_cbor_as(take(&mut items), "anchor-text-id")?,
            scalar_index: u32::try_from(
                expect_u64(take(&mut items), "scalar-index").map_err(codec_error)?,
            )
            .map_err(|_| CollabError::InvalidRange)?,
            association: anchor_association_from_u64(
                expect_u64(take(&mut items), "anchor-association").map_err(codec_error)?,
            )?,
        }),
        (TAG_RESOLVE_ANCHOR, 2) => {
            let bytes = expect_bytes(take(&mut items), "anchor-view").map_err(codec_error)?;
            if !(1..=256).contains(&bytes.len()) {
                return Err(CollabError::InvalidAnchor);
            }
            Ok(ReadQuery::ResolveAnchor(decode_text_anchor(
                u64::from(TEXT_ANCHOR_FORMAT_VERSION),
                &bytes,
            )?))
        }
        _ => Err(CollabError::Structural(
            "a read query is one of the thirteen tagged forms".into(),
        )),
    }
}

fn component_view_to_cbor(view: &ComponentView) -> Result<CborValue> {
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
    Ok(CborValue::Array(vec![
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
}

fn component_view_from_cbor(value: CborValue) -> Result<ComponentView> {
    let mut items = expect_array(value, 5, "component-view")
        .map_err(codec_error)?
        .into_iter();
    let component_id = ComponentId::from_cbor_as(take(&mut items), "component-view-id")?;
    let definition = pinned_definition_key_from_cbor(take(&mut items))?;
    let lc_items =
        expect_array_min(take(&mut items), 1, "component-lifecycle-view").map_err(codec_error)?;
    let lc_len = lc_items.len();
    let mut lc_iter = lc_items.into_iter();
    let lc_tag = expect_u64(take(&mut lc_iter), "component-lifecycle-tag").map_err(codec_error)?;
    let lifecycle = match (lc_tag, lc_len) {
        (0, 3) => {
            let target = placement_target_from_cbor(take(&mut lc_iter))?;
            let index = u32::try_from(
                expect_u64(take(&mut lc_iter), "component-lifecycle-index").map_err(codec_error)?,
            )
            .map_err(|_| CollabError::InvalidRange)?;
            ComponentLifecycleState::Attached { target, index }
        }
        (1, 1) => ComponentLifecycleState::Detached,
        (2, 1) => ComponentLifecycleState::Tombstoned,
        _ => {
            return Err(CollabError::Structural(
                "invalid component-lifecycle-view".into(),
            ));
        }
    };
    let CborValue::Map(raw_fields) = take(&mut items) else {
        return Err(CollabError::Structural(
            "component-view fields must be a map".into(),
        ));
    };
    let mut fields = BTreeMap::new();
    for (k, v) in raw_fields {
        let name = expect_text(k, "component-view-field-name").map_err(codec_error)?;
        let f_items = expect_array_min(v, 1, "field-view").map_err(codec_error)?;
        let f_len = f_items.len();
        let mut f_iter = f_items.into_iter();
        let f_tag = expect_u64(take(&mut f_iter), "field-view-tag").map_err(codec_error)?;
        let field = match (f_tag, f_len) {
            (0, 1) => FieldView::Value(None),
            (0, 2) => FieldView::Value(Some(canonical_value_from_cbor(take(&mut f_iter))?)),
            (1, 2) => {
                let CborValue::Map(raw_map) = take(&mut f_iter) else {
                    return Err(CollabError::Structural(
                        "field-view map must be a map".into(),
                    ));
                };
                let mut entries = BTreeMap::new();
                for (mk, mv) in raw_map {
                    let key = expect_text(mk, "field-view-map-key").map_err(codec_error)?;
                    entries.insert(key, canonical_value_from_cbor(mv)?);
                }
                FieldView::Map(entries)
            }
            (2, 2) => FieldView::OwnedText(TextId::from_cbor_as(
                take(&mut f_iter),
                "field-view-owned-text",
            )?),
            (3, 2) => {
                let mut r_iter = expect_array(take(&mut f_iter), 2, "field-view-reference")
                    .map_err(codec_error)?
                    .into_iter();
                let target_scope =
                    ScopeId::from_cbor_as(take(&mut r_iter), "field-view-ref-scope")?;
                let target_component =
                    ComponentId::from_cbor_as(take(&mut r_iter), "field-view-ref-component")?;
                FieldView::Reference(ComponentReference {
                    target_scope,
                    target_component,
                })
            }
            _ => return Err(CollabError::Structural("invalid field-view".into())),
        };
        fields.insert(name, field);
    }
    let CborValue::Array(raw_slots) = take(&mut items) else {
        return Err(CollabError::Structural(
            "component-view slots must be an array".into(),
        ));
    };
    let mut slots = Vec::with_capacity(raw_slots.len());
    for raw_slot in raw_slots {
        let mut s_iter = expect_array(raw_slot, 2, "component-view-slot")
            .map_err(codec_error)?
            .into_iter();
        let slot_name =
            expect_text(take(&mut s_iter), "component-view-slot-name").map_err(codec_error)?;
        let raw_children = expect_array_min(take(&mut s_iter), 1, "component-view-slot-children")
            .map_err(codec_error)?;
        let children = raw_children
            .into_iter()
            .map(|c| ComponentId::from_cbor_as(c, "component-view-slot-child"))
            .collect::<Result<Vec<_>>>()?;
        slots.push((slot_name, children));
    }
    Ok(ComponentView {
        component_id,
        definition,
        lifecycle,
        fields,
        slots,
    })
}

/// Encodes a component view as canonical CBOR.
pub fn encode_component_view(view: &ComponentView) -> Result<Vec<u8>> {
    encode(&component_view_to_cbor(view)?).map_err(codec_error)
}

/// Decodes a canonical `component-view` payload.
pub fn decode_component_view(bytes: &[u8]) -> Result<ComponentView> {
    let value = decode_canonical_with_limits(
        bytes,
        DecodeLimits::snapshot(collab_types::MAX_SNAPSHOT_BYTES_V1),
    )
    .map_err(CollabError::from)?;
    component_view_from_cbor(value).map_err(read_grammar_error)
}

/// Encodes the ordered children of a target as canonical CBOR.
pub fn encode_component_children(children: &[ComponentId]) -> Result<Vec<u8>> {
    encode(&identities(children)).map_err(codec_error)
}

fn text_view_to_cbor(view: &TextView) -> Result<CborValue> {
    let mut marks = Vec::with_capacity(view.marks.len());
    for mark in &view.marks {
        marks.push(CborValue::Array(vec![
            CborValue::Text(mark.key.clone()),
            uint(mark.start),
            uint(mark.end),
            canonical_value_to_cbor(&mark.value)?,
        ]));
    }
    let mut inlines = Vec::with_capacity(view.inlines.len());
    for inline in &view.inlines {
        inlines.push(CborValue::Array(vec![
            uint(inline.index),
            CborValue::Text(inline.kind.clone()),
            canonical_value_to_cbor(&inline.value)?,
        ]));
    }
    Ok(CborValue::Array(vec![
        view.text_id.to_cbor(),
        CborValue::Text(view.visible.clone()),
        CborValue::Array(marks),
        CborValue::Array(inlines),
    ]))
}

fn text_view_from_cbor(value: CborValue) -> Result<TextView> {
    let mut items = expect_array(value, 4, "text-view")
        .map_err(codec_error)?
        .into_iter();
    let text_id = TextId::from_cbor_as(take(&mut items), "text-view-id")?;
    let visible = expect_text(take(&mut items), "text-view-visible").map_err(codec_error)?;
    let CborValue::Array(raw_marks) = take(&mut items) else {
        return Err(CollabError::Structural(
            "text-view marks must be an array".into(),
        ));
    };
    let mut marks = Vec::with_capacity(raw_marks.len());
    for raw_mark in raw_marks {
        let mut m_iter = expect_array(raw_mark, 4, "mark-range-view")
            .map_err(codec_error)?
            .into_iter();
        let key = expect_text(take(&mut m_iter), "mark-range-key").map_err(codec_error)?;
        let start = usize::try_from(
            expect_u64(take(&mut m_iter), "mark-range-start").map_err(codec_error)?,
        )
        .map_err(|_| CollabError::InvalidRange)?;
        let end =
            usize::try_from(expect_u64(take(&mut m_iter), "mark-range-end").map_err(codec_error)?)
                .map_err(|_| CollabError::InvalidRange)?;
        let value = canonical_value_from_cbor(take(&mut m_iter))?;
        marks.push(MarkRangeView {
            key,
            start,
            end,
            value,
        });
    }
    let CborValue::Array(raw_inlines) = take(&mut items) else {
        return Err(CollabError::Structural(
            "text-view inlines must be an array".into(),
        ));
    };
    let mut inlines = Vec::with_capacity(raw_inlines.len());
    for raw_inline in raw_inlines {
        let mut i_iter = expect_array(raw_inline, 3, "inline-view")
            .map_err(codec_error)?
            .into_iter();
        let index = usize::try_from(
            expect_u64(take(&mut i_iter), "inline-view-index").map_err(codec_error)?,
        )
        .map_err(|_| CollabError::InvalidRange)?;
        let kind = expect_text(take(&mut i_iter), "inline-view-kind").map_err(codec_error)?;
        let value = canonical_value_from_cbor(take(&mut i_iter))?;
        inlines.push(InlineView { index, kind, value });
    }
    Ok(TextView {
        text_id,
        visible,
        marks,
        inlines,
    })
}

/// Encodes a text view as canonical CBOR.
pub fn encode_text_view(view: &TextView) -> Result<Vec<u8>> {
    encode(&text_view_to_cbor(view)?).map_err(codec_error)
}

/// Decodes a canonical `text-view` payload.
pub fn decode_text_view(bytes: &[u8]) -> Result<TextView> {
    let value = decode_canonical_with_limits(
        bytes,
        DecodeLimits::snapshot(collab_types::MAX_SNAPSHOT_BYTES_V1),
    )
    .map_err(CollabError::from)?;
    text_view_from_cbor(value).map_err(read_grammar_error)
}

/// Encodes the comment identities as canonical CBOR.
pub fn encode_comment_ids(ids: &[CommentId]) -> Result<Vec<u8>> {
    encode(&identities(ids)).map_err(codec_error)
}

fn comment_view_to_cbor(view: &CommentView) -> CborValue {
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
    CborValue::Array(vec![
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
    ])
}

fn comment_view_from_cbor(value: CborValue) -> Result<CommentView> {
    let mut items = expect_array(value, 7, "comment-view")
        .map_err(codec_error)?
        .into_iter();
    let comment_id = CommentId::from_cbor_as(take(&mut items), "comment-view-id")?;
    let text_id = TextId::from_cbor_as(take(&mut items), "comment-view-text-id")?;
    let mut range_iter = expect_array(take(&mut items), 2, "comment-view-range")
        .map_err(codec_error)?
        .into_iter();
    let start = usize::try_from(
        expect_u64(take(&mut range_iter), "comment-view-start").map_err(codec_error)?,
    )
    .map_err(|_| CollabError::InvalidRange)?;
    let end = usize::try_from(
        expect_u64(take(&mut range_iter), "comment-view-end").map_err(codec_error)?,
    )
    .map_err(|_| CollabError::InvalidRange)?;
    let status = comment_status_from_u64(
        expect_u64(take(&mut items), "comment-view-status").map_err(codec_error)?,
    )?;
    let CborValue::Array(raw_messages) = take(&mut items) else {
        return Err(CollabError::Structural(
            "comment-view messages must be an array".into(),
        ));
    };
    let mut messages = Vec::with_capacity(raw_messages.len());
    for raw_msg in raw_messages {
        let mut msg_iter = expect_array(raw_msg, 3, "comment-view-message")
            .map_err(codec_error)?
            .into_iter();
        let operation_id = operation_id_from_cbor(take(&mut msg_iter))?;
        let author = metadata_value_from_cbor(take(&mut msg_iter))?;
        let body = expect_text(take(&mut msg_iter), "comment-view-body").map_err(codec_error)?;
        messages.push((operation_id, CommentMessage { author, body }));
    }
    let quoted_context = match take(&mut items) {
        CborValue::Null => None,
        other => Some(expect_text(other, "comment-view-quoted-context").map_err(codec_error)?),
    };
    let created_by = metadata_value_from_cbor(take(&mut items))?;
    Ok(CommentView {
        comment_id,
        text_id,
        start,
        end,
        status,
        messages,
        quoted_context,
        created_by,
    })
}

/// Encodes a comment view as canonical CBOR.
pub fn encode_comment_view(view: &CommentView) -> Result<Vec<u8>> {
    encode(&comment_view_to_cbor(view)).map_err(codec_error)
}

/// Decodes a canonical `comment-view` payload.
pub fn decode_comment_view(bytes: &[u8]) -> Result<CommentView> {
    let value = decode_canonical_with_limits(
        bytes,
        DecodeLimits::snapshot(collab_types::MAX_SNAPSHOT_BYTES_V1),
    )
    .map_err(CollabError::from)?;
    comment_view_from_cbor(value).map_err(read_grammar_error)
}

fn read_grammar_error(err: CollabError) -> CollabError {
    match err {
        CollabError::Codec(msg) => CollabError::Structural(msg),
        other => other,
    }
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

fn effective_registry_view_to_cbor(entries: &[EffectiveRegistryEntry]) -> Result<CborValue> {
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
    Ok(CborValue::Array(items))
}

fn effective_registry_view_from_cbor(value: CborValue) -> Result<Vec<EffectiveRegistryEntry>> {
    let CborValue::Array(raw_entries) = value else {
        return Err(CollabError::Structural(
            "effective-registry-view must be an array".into(),
        ));
    };
    let mut out = Vec::with_capacity(raw_entries.len());
    for entry in raw_entries {
        let mut pair = expect_array(entry, 2, "effective-registry-entry")
            .map_err(codec_error)
            .map_err(read_grammar_error)?
            .into_iter();
        let raw_hash = expect_bytes(take(&mut pair), "definition-hash")
            .map_err(codec_error)
            .map_err(read_grammar_error)?;
        let hash: [u8; 32] =
            raw_hash
                .as_slice()
                .try_into()
                .map_err(|_| CollabError::InvalidIdLength {
                    expected: 32,
                    actual: raw_hash.len(),
                })?;
        let manifest = canonical_value_from_cbor(take(&mut pair)).map_err(read_grammar_error)?;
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

/// Encodes the effective registry (`[* [definition-hash, component-definition-v1]]`) as canonical CBOR.
pub fn encode_effective_registry_view(entries: &[EffectiveRegistryEntry]) -> Result<Vec<u8>> {
    encode(&effective_registry_view_to_cbor(entries)?).map_err(codec_error)
}

const COMPONENT_DEFINITION_HASH_DOMAIN: &[u8] = b"collab-runtime/component-definition/v1\0";

/// Decodes a canonical `effective-registry-view` payload.
pub fn decode_effective_registry_view(bytes: &[u8]) -> Result<Vec<EffectiveRegistryEntry>> {
    let value = decode_canonical_with_limits(
        bytes,
        DecodeLimits::snapshot(collab_types::MAX_SNAPSHOT_BYTES_V1),
    )
    .map_err(CollabError::from)?;
    effective_registry_view_from_cbor(value)
}

/// Encodes a `scope-policy-view` (`scope-policy-state / null`, ADR-0027) as canonical CBOR.
/// Both `None` and an empty [`ScopePolicyState`] encode as CBOR `null`.
pub fn encode_scope_policy_view(state: Option<&ScopePolicyState>) -> Result<Vec<u8>> {
    let value = match state {
        Some(state) if !state.is_empty() => scope_policy_state_to_cbor(state)?,
        _ => CborValue::Null,
    };
    encode(&value).map_err(codec_error)
}

/// Strictly decodes a canonical `scope-policy-view` (`scope-policy-state / null`, ADR-0027).
pub fn decode_scope_policy_view(bytes: &[u8]) -> Result<Option<ScopePolicyState>> {
    let value = decode_canonical_with_limits(bytes, DecodeLimits::change(collab_codec::MIB))
        .map_err(CollabError::from)?;
    if value == CborValue::Null {
        return Ok(None);
    }
    scope_policy_state_from_cbor(value)
        .map(Some)
        .map_err(read_grammar_error)
}

/// Computes plain SHA-256 over canonical view CBOR bytes (used by `TextHashEquals` and
/// `SubtreeHashEquals`, `ADR-0029` Items 4 & 6).
pub fn sha256_bytes(bytes: &[u8]) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(bytes);
    hasher.finalize().into()
}

/// Encodes a `subtree-view` (`[root, components, texts, comments]`, `ADR-0029` Item 6) as canonical
/// CBOR. Every list must be strictly ascending by its identifier bytes.
pub fn encode_subtree_view(view: &SubtreeView) -> Result<Vec<u8>> {
    if view
        .components
        .windows(2)
        .any(|p| p[0].component_id >= p[1].component_id)
    {
        return Err(CollabError::Structural(
            "subtree-view components must be strictly ascending by component-id".into(),
        ));
    }
    if view.texts.windows(2).any(|p| p[0].text_id >= p[1].text_id) {
        return Err(CollabError::Structural(
            "subtree-view texts must be strictly ascending by text-id".into(),
        ));
    }
    if view
        .comments
        .windows(2)
        .any(|p| p[0].comment_id >= p[1].comment_id)
    {
        return Err(CollabError::Structural(
            "subtree-view comments must be strictly ascending by comment-id".into(),
        ));
    }
    let components = view
        .components
        .iter()
        .map(component_view_to_cbor)
        .collect::<Result<Vec<_>>>()?;
    let texts = view
        .texts
        .iter()
        .map(text_view_to_cbor)
        .collect::<Result<Vec<_>>>()?;
    let comments = view.comments.iter().map(comment_view_to_cbor).collect();
    encode(&CborValue::Array(vec![
        view.root.to_cbor(),
        CborValue::Array(components),
        CborValue::Array(texts),
        CborValue::Array(comments),
    ]))
    .map_err(codec_error)
}

/// Strictly decodes a canonical `subtree-view` payload (`ADR-0029` Item 6).
pub fn decode_subtree_view(bytes: &[u8]) -> Result<SubtreeView> {
    let value = decode_canonical_with_limits(
        bytes,
        DecodeLimits::snapshot(collab_types::MAX_SNAPSHOT_BYTES_V1),
    )
    .map_err(CollabError::from)?;
    let mut items = expect_array(value, 4, "subtree-view")
        .map_err(codec_error)
        .map_err(read_grammar_error)?
        .into_iter();
    let root = ComponentId::from_cbor_as(take(&mut items), "subtree-view-root")
        .map_err(read_grammar_error)?;
    let CborValue::Array(raw_components) = take(&mut items) else {
        return Err(CollabError::Structural(
            "subtree-view components must be an array".into(),
        ));
    };
    let components = raw_components
        .into_iter()
        .map(|item| component_view_from_cbor(item).map_err(read_grammar_error))
        .collect::<Result<Vec<_>>>()?;
    if components
        .windows(2)
        .any(|p| p[0].component_id >= p[1].component_id)
    {
        return Err(CollabError::Structural(
            "subtree-view components must be strictly ascending by component-id".into(),
        ));
    }
    let CborValue::Array(raw_texts) = take(&mut items) else {
        return Err(CollabError::Structural(
            "subtree-view texts must be an array".into(),
        ));
    };
    let texts = raw_texts
        .into_iter()
        .map(|item| text_view_from_cbor(item).map_err(read_grammar_error))
        .collect::<Result<Vec<_>>>()?;
    if texts.windows(2).any(|p| p[0].text_id >= p[1].text_id) {
        return Err(CollabError::Structural(
            "subtree-view texts must be strictly ascending by text-id".into(),
        ));
    }
    let CborValue::Array(raw_comments) = take(&mut items) else {
        return Err(CollabError::Structural(
            "subtree-view comments must be an array".into(),
        ));
    };
    let comments = raw_comments
        .into_iter()
        .map(|item| comment_view_from_cbor(item).map_err(read_grammar_error))
        .collect::<Result<Vec<_>>>()?;
    if comments
        .windows(2)
        .any(|p| p[0].comment_id >= p[1].comment_id)
    {
        return Err(CollabError::Structural(
            "subtree-view comments must be strictly ascending by comment-id".into(),
        ));
    }
    Ok(SubtreeView {
        root,
        components,
        texts,
        comments,
    })
}

/// Encodes a `document-view` (`[root-children, root-texts, components, texts, comments, registry]`,
/// `ADR-0029` Item 6) as canonical CBOR.
pub fn encode_document_view(view: &DocumentView) -> Result<Vec<u8>> {
    if view.root_texts.windows(2).any(|p| p[0] >= p[1]) {
        return Err(CollabError::Structural(
            "document-view root_texts must be strictly ascending by text-id".into(),
        ));
    }
    if view
        .components
        .windows(2)
        .any(|p| p[0].component_id >= p[1].component_id)
    {
        return Err(CollabError::Structural(
            "document-view components must be strictly ascending by component-id".into(),
        ));
    }
    if view.texts.windows(2).any(|p| p[0].text_id >= p[1].text_id) {
        return Err(CollabError::Structural(
            "document-view texts must be strictly ascending by text-id".into(),
        ));
    }
    if view
        .comments
        .windows(2)
        .any(|p| p[0].comment_id >= p[1].comment_id)
    {
        return Err(CollabError::Structural(
            "document-view comments must be strictly ascending by comment-id".into(),
        ));
    }
    let components = view
        .components
        .iter()
        .map(component_view_to_cbor)
        .collect::<Result<Vec<_>>>()?;
    let texts = view
        .texts
        .iter()
        .map(text_view_to_cbor)
        .collect::<Result<Vec<_>>>()?;
    let comments = view.comments.iter().map(comment_view_to_cbor).collect();
    let registry = match &view.registry {
        Some(entries) => effective_registry_view_to_cbor(entries)?,
        None => CborValue::Null,
    };
    encode(&CborValue::Array(vec![
        identities(&view.root_children),
        identities(&view.root_texts),
        CborValue::Array(components),
        CborValue::Array(texts),
        CborValue::Array(comments),
        registry,
    ]))
    .map_err(codec_error)
}

/// Strictly decodes a canonical `document-view` payload (`ADR-0029` Item 6).
pub fn decode_document_view(bytes: &[u8]) -> Result<DocumentView> {
    let value = decode_canonical_with_limits(
        bytes,
        DecodeLimits::snapshot(collab_types::MAX_SNAPSHOT_BYTES_V1),
    )
    .map_err(CollabError::from)?;
    let mut items = expect_array(value, 6, "document-view")
        .map_err(codec_error)
        .map_err(read_grammar_error)?
        .into_iter();
    let CborValue::Array(raw_root_children) = take(&mut items) else {
        return Err(CollabError::Structural(
            "document-view root-children must be an array".into(),
        ));
    };
    let root_children = raw_root_children
        .into_iter()
        .map(|item| {
            ComponentId::from_cbor_as(item, "document-view-root-child").map_err(read_grammar_error)
        })
        .collect::<Result<Vec<_>>>()?;
    let CborValue::Array(raw_root_texts) = take(&mut items) else {
        return Err(CollabError::Structural(
            "document-view root-texts must be an array".into(),
        ));
    };
    let root_texts = raw_root_texts
        .into_iter()
        .map(|item| {
            TextId::from_cbor_as(item, "document-view-root-text").map_err(read_grammar_error)
        })
        .collect::<Result<Vec<_>>>()?;
    if root_texts.windows(2).any(|p| p[0] >= p[1]) {
        return Err(CollabError::Structural(
            "document-view root_texts must be strictly ascending by text-id".into(),
        ));
    }
    let CborValue::Array(raw_components) = take(&mut items) else {
        return Err(CollabError::Structural(
            "document-view components must be an array".into(),
        ));
    };
    let components = raw_components
        .into_iter()
        .map(|item| component_view_from_cbor(item).map_err(read_grammar_error))
        .collect::<Result<Vec<_>>>()?;
    if components
        .windows(2)
        .any(|p| p[0].component_id >= p[1].component_id)
    {
        return Err(CollabError::Structural(
            "document-view components must be strictly ascending by component-id".into(),
        ));
    }
    let CborValue::Array(raw_texts) = take(&mut items) else {
        return Err(CollabError::Structural(
            "document-view texts must be an array".into(),
        ));
    };
    let texts = raw_texts
        .into_iter()
        .map(|item| text_view_from_cbor(item).map_err(read_grammar_error))
        .collect::<Result<Vec<_>>>()?;
    if texts.windows(2).any(|p| p[0].text_id >= p[1].text_id) {
        return Err(CollabError::Structural(
            "document-view texts must be strictly ascending by text-id".into(),
        ));
    }
    let CborValue::Array(raw_comments) = take(&mut items) else {
        return Err(CollabError::Structural(
            "document-view comments must be an array".into(),
        ));
    };
    let comments = raw_comments
        .into_iter()
        .map(|item| comment_view_from_cbor(item).map_err(read_grammar_error))
        .collect::<Result<Vec<_>>>()?;
    if comments
        .windows(2)
        .any(|p| p[0].comment_id >= p[1].comment_id)
    {
        return Err(CollabError::Structural(
            "document-view comments must be strictly ascending by comment-id".into(),
        ));
    }
    let registry = match take(&mut items) {
        CborValue::Null => None,
        other => Some(effective_registry_view_from_cbor(other)?),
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

/// Encodes a `read-batch-view` (`[* bstr]`, `ADR-0029` Item 6) as canonical CBOR.
pub fn encode_read_batch_view(view: &ReadBatchView) -> Result<Vec<u8>> {
    if view.0.len() > MAX_READ_BATCH_QUERIES {
        return Err(CollabError::Structural(format!(
            "read-batch-view must contain at most {MAX_READ_BATCH_QUERIES} entries"
        )));
    }
    let items = view
        .0
        .iter()
        .map(|bytes| CborValue::Bytes(bytes.clone()))
        .collect();
    encode(&CborValue::Array(items)).map_err(codec_error)
}

/// Strictly decodes a canonical `read-batch-view` payload (`ADR-0029` Item 6).
pub fn decode_read_batch_view(bytes: &[u8]) -> Result<ReadBatchView> {
    let value = decode_canonical_with_limits(
        bytes,
        DecodeLimits::snapshot(collab_types::MAX_SNAPSHOT_BYTES_V1),
    )
    .map_err(CollabError::from)?;
    let CborValue::Array(raw) = value else {
        return Err(CollabError::Structural(
            "read-batch-view must be an array".into(),
        ));
    };
    if raw.len() > MAX_READ_BATCH_QUERIES {
        return Err(CollabError::Structural(format!(
            "read-batch-view must contain at most {MAX_READ_BATCH_QUERIES} entries"
        )));
    }
    let entries = raw
        .into_iter()
        .map(|item| {
            expect_bytes(item, "read-batch-view-entry")
                .map_err(codec_error)
                .map_err(read_grammar_error)
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(ReadBatchView(entries))
}

/// Encodes a `placement-diagnostics-view` (`ADR-0029` Item 10) as canonical CBOR.
pub fn encode_placement_diagnostics_view(view: &PlacementDiagnosticsView) -> Result<Vec<u8>> {
    let items = view
        .0
        .iter()
        .map(|entry| {
            CborValue::Array(vec![
                operation_id_to_cbor(&entry.operation_id),
                entry.component_id.to_cbor(),
                CborValue::Int(i128::from(entry.reason.as_code())),
                entry
                    .target
                    .as_ref()
                    .map_or(CborValue::Null, placement_target_to_cbor),
            ])
        })
        .collect();
    encode(&CborValue::Array(items)).map_err(codec_error)
}

/// Strictly decodes a canonical `placement-diagnostics-view` payload (`ADR-0029` Item 10).
pub fn decode_placement_diagnostics_view(bytes: &[u8]) -> Result<PlacementDiagnosticsView> {
    let value = decode_canonical_with_limits(
        bytes,
        DecodeLimits::snapshot(collab_types::MAX_SNAPSHOT_BYTES_V1),
    )
    .map_err(CollabError::from)?;
    let CborValue::Array(raw) = value else {
        return Err(CollabError::Structural(
            "placement-diagnostics-view must be an array".into(),
        ));
    };
    let mut entries = Vec::with_capacity(raw.len());
    for item in raw {
        let mut fields = expect_array(item, 4, "placement-diagnostic-view")
            .map_err(codec_error)
            .map_err(read_grammar_error)?
            .into_iter();
        let operation_id = operation_id_from_cbor(take(&mut fields)).map_err(read_grammar_error)?;
        let component_id =
            ComponentId::from_cbor_as(take(&mut fields), "placement-diagnostic-component")
                .map_err(read_grammar_error)?;
        let raw_reason = expect_u64(take(&mut fields), "placement-diagnostic-reason")
            .map_err(codec_error)
            .map_err(read_grammar_error)?;
        let reason = u8::try_from(raw_reason)
            .ok()
            .and_then(PlacementConflictReason::from_code)
            .ok_or_else(|| {
                CollabError::Structural("placement-conflict-reason must be 0..=5".into())
            })?;
        let target = match take(&mut fields) {
            CborValue::Null => None,
            other => Some(placement_target_from_cbor(other).map_err(read_grammar_error)?),
        };
        entries.push(PlacementDiagnosticView {
            operation_id,
            component_id,
            reason,
            target,
        });
    }
    Ok(PlacementDiagnosticsView(entries))
}

/// Encodes a `budget-report-view` (`ADR-0029` Item 8) as canonical CBOR.
pub fn encode_budget_report_view(view: &BudgetReportView) -> Result<Vec<u8>> {
    if view.version != BUDGET_REPORT_VIEW_VERSION {
        return Err(CollabError::Structural(format!(
            "budget-report-view version must be {BUDGET_REPORT_VIEW_VERSION}"
        )));
    }
    if view.dimensions.is_empty() {
        return Err(CollabError::Structural(
            "budget-report-view dimensions must be non-empty".into(),
        ));
    }
    let dims = view
        .dimensions
        .iter()
        .map(|dim| {
            CborValue::Array(vec![
                CborValue::Text(dim.name.clone()),
                CborValue::Int(i128::from(dim.used)),
                CborValue::Int(i128::from(dim.hard_limit)),
                CborValue::Int(i128::from(dim.reserve_limit)),
                CborValue::Int(i128::from(dim.tier.as_u64())),
            ])
        })
        .collect();
    encode(&CborValue::Array(vec![
        CborValue::Int(i128::from(view.version)),
        CborValue::Int(i128::from(view.highest_tier.as_u64())),
        CborValue::Array(dims),
    ]))
    .map_err(codec_error)
}

/// Strictly decodes a canonical `budget-report-view` payload (`ADR-0029` Item 8).
pub fn decode_budget_report_view(bytes: &[u8]) -> Result<BudgetReportView> {
    let value = decode_canonical_with_limits(bytes, DecodeLimits::change(collab_codec::MIB))
        .map_err(CollabError::from)?;
    let mut items = expect_array(value, 3, "budget-report-view")
        .map_err(codec_error)
        .map_err(read_grammar_error)?
        .into_iter();
    let version = expect_u64(take(&mut items), "budget-report-version")
        .map_err(codec_error)
        .map_err(read_grammar_error)?;
    if version != BUDGET_REPORT_VIEW_VERSION {
        return Err(CollabError::Structural(format!(
            "budget-report-view version must be {BUDGET_REPORT_VIEW_VERSION}"
        )));
    }
    let highest_tier_raw = expect_u64(take(&mut items), "budget-report-highest-tier")
        .map_err(codec_error)
        .map_err(read_grammar_error)?;
    let highest_tier = BudgetTier::from_u64(highest_tier_raw)
        .ok_or_else(|| CollabError::Structural("budget-tier must be 0..=3".into()))?;
    let raw_dims = expect_array_min(take(&mut items), 1, "budget-report-dimensions")
        .map_err(codec_error)
        .map_err(read_grammar_error)?;
    let mut dimensions = Vec::with_capacity(raw_dims.len());
    for raw_dim in raw_dims {
        let mut d_iter = expect_array(raw_dim, 5, "budget-dimension-view")
            .map_err(codec_error)
            .map_err(read_grammar_error)?
            .into_iter();
        let name = expect_text(take(&mut d_iter), "budget-dimension-name")
            .map_err(codec_error)
            .map_err(read_grammar_error)?;
        let used = expect_u64(take(&mut d_iter), "budget-dimension-used")
            .map_err(codec_error)
            .map_err(read_grammar_error)?;
        let hard_limit = expect_u64(take(&mut d_iter), "budget-dimension-hard-limit")
            .map_err(codec_error)
            .map_err(read_grammar_error)?;
        let reserve_limit = expect_u64(take(&mut d_iter), "budget-dimension-reserve-limit")
            .map_err(codec_error)
            .map_err(read_grammar_error)?;
        let tier_raw = expect_u64(take(&mut d_iter), "budget-dimension-tier")
            .map_err(codec_error)
            .map_err(read_grammar_error)?;
        let tier = BudgetTier::from_u64(tier_raw)
            .ok_or_else(|| CollabError::Structural("budget-tier must be 0..=3".into()))?;
        dimensions.push(BudgetDimensionView {
            name,
            used,
            hard_limit,
            reserve_limit,
            tier,
        });
    }
    Ok(BudgetReportView {
        version,
        highest_tier,
        dimensions,
    })
}

/// Encodes a canonical `successor-id-map` (`ADR-0029` Addition A):
/// `[1, components, texts, comments, seed-text-runs]`.
pub fn encode_successor_id_map(map: &SuccessorIdMap) -> Result<Vec<u8>> {
    let components = map
        .components
        .iter()
        .map(|(old_id, new_id)| CborValue::Array(vec![old_id.to_cbor(), new_id.to_cbor()]))
        .collect();
    let texts = map
        .texts
        .iter()
        .map(|(old_id, new_id)| CborValue::Array(vec![old_id.to_cbor(), new_id.to_cbor()]))
        .collect();
    let comments = map
        .comments
        .iter()
        .map(|(old_id, new_id)| CborValue::Array(vec![old_id.to_cbor(), new_id.to_cbor()]))
        .collect();
    let seed_text_runs = map
        .seed_text_runs
        .iter()
        .map(|(text_id, spans)| {
            let encoded_spans = spans
                .iter()
                .map(|span| {
                    CborValue::Array(vec![
                        uint(span.start_scalar),
                        uint(span.scalar_len),
                        operation_id_to_cbor(&span.operation_id),
                    ])
                })
                .collect();
            CborValue::Array(vec![text_id.to_cbor(), CborValue::Array(encoded_spans)])
        })
        .collect();
    encode(&CborValue::Array(vec![
        CborValue::Int(i128::from(SUCCESSOR_ID_MAP_VERSION)),
        CborValue::Array(components),
        CborValue::Array(texts),
        CborValue::Array(comments),
        CborValue::Array(seed_text_runs),
    ]))
    .map_err(codec_error)
}

/// Strictly decodes a canonical `successor-id-map` (`ADR-0029` Addition A).
pub fn decode_successor_id_map(bytes: &[u8]) -> Result<SuccessorIdMap> {
    let value = decode_canonical_with_limits(
        bytes,
        DecodeLimits::snapshot(collab_types::MAX_SNAPSHOT_BYTES_V1),
    )
    .map_err(CollabError::from)?;
    let mut items = expect_array(value, 5, "successor-id-map")
        .map_err(codec_error)
        .map_err(read_grammar_error)?
        .into_iter();
    let version = expect_u64(take(&mut items), "successor-id-map-version")
        .map_err(codec_error)
        .map_err(read_grammar_error)?;
    if version != SUCCESSOR_ID_MAP_VERSION {
        return Err(CollabError::Structural(format!(
            "successor-id-map version must be {SUCCESSOR_ID_MAP_VERSION}"
        )));
    }

    let CborValue::Array(raw_components) = take(&mut items) else {
        return Err(CollabError::Structural(
            "successor-id-map components must be an array".into(),
        ));
    };
    let mut components = BTreeMap::new();
    let mut prev_comp: Option<ComponentId> = None;
    for entry in raw_components {
        let mut pair = expect_array(entry, 2, "successor-component-pair")
            .map_err(codec_error)
            .map_err(read_grammar_error)?
            .into_iter();
        let old_id = ComponentId::from_cbor_as(take(&mut pair), "successor-old-component")
            .map_err(read_grammar_error)?;
        let new_id = ComponentId::from_cbor_as(take(&mut pair), "successor-new-component")
            .map_err(read_grammar_error)?;
        if prev_comp.is_some_and(|prev| prev >= old_id) {
            return Err(CollabError::Structural(
                "successor-id-map components must be strictly ascending by old component-id".into(),
            ));
        }
        prev_comp = Some(old_id);
        components.insert(old_id, new_id);
    }

    let CborValue::Array(raw_texts) = take(&mut items) else {
        return Err(CollabError::Structural(
            "successor-id-map texts must be an array".into(),
        ));
    };
    let mut texts = BTreeMap::new();
    let mut prev_text: Option<TextId> = None;
    for entry in raw_texts {
        let mut pair = expect_array(entry, 2, "successor-text-pair")
            .map_err(codec_error)
            .map_err(read_grammar_error)?
            .into_iter();
        let old_id = TextId::from_cbor_as(take(&mut pair), "successor-old-text")
            .map_err(read_grammar_error)?;
        let new_id = TextId::from_cbor_as(take(&mut pair), "successor-new-text")
            .map_err(read_grammar_error)?;
        if prev_text.is_some_and(|prev| prev >= old_id) {
            return Err(CollabError::Structural(
                "successor-id-map texts must be strictly ascending by old text-id".into(),
            ));
        }
        prev_text = Some(old_id);
        texts.insert(old_id, new_id);
    }

    let CborValue::Array(raw_comments) = take(&mut items) else {
        return Err(CollabError::Structural(
            "successor-id-map comments must be an array".into(),
        ));
    };
    let mut comments = BTreeMap::new();
    let mut prev_comment: Option<CommentId> = None;
    for entry in raw_comments {
        let mut pair = expect_array(entry, 2, "successor-comment-pair")
            .map_err(codec_error)
            .map_err(read_grammar_error)?
            .into_iter();
        let old_id = CommentId::from_cbor_as(take(&mut pair), "successor-old-comment")
            .map_err(read_grammar_error)?;
        let new_id = CommentId::from_cbor_as(take(&mut pair), "successor-new-comment")
            .map_err(read_grammar_error)?;
        if prev_comment.is_some_and(|prev| prev >= old_id) {
            return Err(CollabError::Structural(
                "successor-id-map comments must be strictly ascending by old comment-id".into(),
            ));
        }
        prev_comment = Some(old_id);
        comments.insert(old_id, new_id);
    }

    let CborValue::Array(raw_runs) = take(&mut items) else {
        return Err(CollabError::Structural(
            "successor-id-map seed-text-runs must be an array".into(),
        ));
    };
    let mut seed_text_runs = BTreeMap::new();
    let mut prev_run_text: Option<TextId> = None;
    for entry in raw_runs {
        let mut pair = expect_array(entry, 2, "successor-seed-text-runs-entry")
            .map_err(codec_error)
            .map_err(read_grammar_error)?
            .into_iter();
        let text_id = TextId::from_cbor_as(take(&mut pair), "successor-seed-text-id")
            .map_err(read_grammar_error)?;
        if prev_run_text.is_some_and(|prev| prev >= text_id) {
            return Err(CollabError::Structural(
                "successor-id-map seed-text-runs must be strictly ascending by text-id".into(),
            ));
        }
        prev_run_text = Some(text_id);
        let CborValue::Array(raw_spans) = take(&mut pair) else {
            return Err(CollabError::Structural(
                "successor-id-map seed-text-runs spans must be an array".into(),
            ));
        };
        let mut spans = Vec::with_capacity(raw_spans.len());
        let mut prev_end: Option<usize> = None;
        for raw_span in raw_spans {
            let mut s_iter = expect_array(raw_span, 3, "seed-text-run-span")
                .map_err(codec_error)
                .map_err(read_grammar_error)?
                .into_iter();
            let start_scalar = usize::try_from(
                expect_u64(take(&mut s_iter), "seed-text-run-start")
                    .map_err(codec_error)
                    .map_err(read_grammar_error)?,
            )
            .map_err(|_| CollabError::InvalidRange)?;
            let scalar_len = usize::try_from(
                expect_u64(take(&mut s_iter), "seed-text-run-len")
                    .map_err(codec_error)
                    .map_err(read_grammar_error)?,
            )
            .map_err(|_| CollabError::InvalidRange)?;
            if scalar_len == 0 {
                return Err(CollabError::Structural(
                    "successor-id-map seed-text-run span scalar-len must be > 0".into(),
                ));
            }
            if prev_end.is_some_and(|prev| start_scalar < prev) {
                return Err(CollabError::Structural(
                    "successor-id-map seed-text-runs spans must be strictly ascending and non-overlapping"
                        .into(),
                ));
            }
            prev_end = Some(
                start_scalar
                    .checked_add(scalar_len)
                    .ok_or(CollabError::InvalidRange)?,
            );
            let operation_id =
                operation_id_from_cbor(take(&mut s_iter)).map_err(read_grammar_error)?;
            spans.push(SeedTextRunSpan {
                start_scalar,
                scalar_len,
                operation_id,
            });
        }
        seed_text_runs.insert(text_id, spans);
    }

    Ok(SuccessorIdMap {
        components,
        texts,
        comments,
        seed_text_runs,
    })
}
