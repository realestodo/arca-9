//! Canonical CBOR codec and validation for `successor-reapply-plan` v1, predecessor/seal lineage
//! links, `arcanine.successor-seed.v1` genesis metadata extension, and deterministic successor
//! seed actor derivation (`ADR-0026`, `RM10a`).

use std::collections::{BTreeMap, BTreeSet};

use collab_codec::{
    decode_canonical_with_limits, encode, expect_array, expect_array_min, expect_bytes,
    expect_text, expect_u64, CborValue, DecodeLimits,
};
use collab_types::identifier_cbor::CborId;
use collab_types::inline_catalog::{validate_inline, InlineKind};
use collab_types::mark_catalog::validate_mark;
use collab_types::{
    ActorId, CanonicalValue, ChangeId, CollabError, CommentId, CommentStatus, ComponentId,
    DocumentId, DocumentSeal, KernelStateHash, MarkBoundaryMode, MarkValue, MetadataValue,
    PinnedDefinitionKey, PredecessorLink, Result, ScopeId, TextId, MAX_SNAPSHOT_BYTES_V1,
};
use sha2::{Digest, Sha256};

use crate::{
    canonical_value_from_cbor, canonical_value_to_cbor, codec_error, comment_status_from_u64,
    comment_status_to_u64, decode_text_anchor, mark_boundary_mode_from_u64,
    mark_boundary_mode_to_u64, mark_value_from_cbor, mark_value_to_cbor, metadata_value_from_cbor,
    metadata_value_to_cbor, pinned_definition_key_from_cbor, pinned_definition_key_to_cbor, take,
    text_keyed_map_from_cbor, text_keyed_map_to_cbor, validate_field_name, validate_type_id,
    TEXT_ANCHOR_FORMAT_VERSION,
};

pub const SUCCESSOR_REAPPLY_PLAN_VERSION: u16 = 1;
const SUCCESSOR_SEED_ACTOR_DOMAIN: &[u8] = b"collab-runtime/successor-seed-actor/v1";
const LINEAGE_EXTENSION_KIND: &str = "arcanine.successor-seed.v1";
/// Advisory `ChangeMetadata.extension` (`key 255`) kind for multi-change chunked commits
/// (`ADR-0029` Item 7).
pub const ATOMIC_GROUP_EXTENSION_KIND: &str = "arcanine.atomic-group.v1";
/// Genesis `ChangeMetadata.extension` (`key 255`) kind for checkpoint-seeded restore scopes
/// (`ADR-0030` Item 9).
pub const CHECKPOINT_RESTORE_EXTENSION_KIND: &str = "arcanine.checkpoint-restore.v1";

/// Decoded `arcanine.checkpoint-restore.v1` payload recording the pinned checkpoint that seeded
/// a restored successor scope (`ADR-0030` Item 9).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CheckpointRestoreExtension {
    pub checkpoint_id: [u8; 16],
    pub restored_state_hash: KernelStateHash,
}

/// Encodes an `arcanine.checkpoint-restore.v1` `ChangeMetadata.extension` map in canonical CBOR
/// text-key order (`"kind"`, `"checkpoint_id"`, `"restored_state_hash"`).
pub fn encode_checkpoint_restore_extension(ext: &CheckpointRestoreExtension) -> CanonicalValue {
    CanonicalValue::Map(vec![
        (
            CanonicalValue::Text("kind".into()),
            CanonicalValue::Text(CHECKPOINT_RESTORE_EXTENSION_KIND.into()),
        ),
        (
            CanonicalValue::Text("checkpoint_id".into()),
            CanonicalValue::Bytes(ext.checkpoint_id.to_vec()),
        ),
        (
            CanonicalValue::Text("restored_state_hash".into()),
            CanonicalValue::Bytes(ext.restored_state_hash.as_bytes().to_vec()),
        ),
    ])
}

fn decode_standalone_checkpoint_restore_map(
    entries: &[(CanonicalValue, CanonicalValue)],
) -> Result<CheckpointRestoreExtension> {
    let mut fields: BTreeMap<&str, &CanonicalValue> = BTreeMap::new();
    for (k, v) in entries {
        let CanonicalValue::Text(name) = k else {
            return Err(CollabError::Structural(
                "checkpoint restore extension keys must be text".into(),
            ));
        };
        if fields.insert(name.as_str(), v).is_some() {
            return Err(CollabError::Structural(
                "duplicate key in checkpoint restore extension".into(),
            ));
        }
    }
    if fields.len() != 3 {
        return Err(CollabError::Structural(
            "checkpoint restore extension must have exactly three fields".into(),
        ));
    }
    let get = |name: &'static str| -> Result<&CanonicalValue> {
        fields.get(name).copied().ok_or_else(|| {
            CollabError::Structural(format!("missing {name} in checkpoint restore extension"))
        })
    };
    let CanonicalValue::Bytes(raw_checkpoint_id) = get("checkpoint_id")? else {
        return Err(CollabError::Structural(
            "checkpoint_id in checkpoint restore extension must be bytes".into(),
        ));
    };
    let checkpoint_id: [u8; 16] =
        raw_checkpoint_id
            .as_slice()
            .try_into()
            .map_err(|_| CollabError::InvalidIdLength {
                expected: 16,
                actual: raw_checkpoint_id.len(),
            })?;
    let restored_state_hash = KernelStateHash::from_cbor_as(
        canonical_value_to_cbor(get("restored_state_hash")?)?,
        "restored-state-hash",
    )?;
    Ok(CheckpointRestoreExtension {
        checkpoint_id,
        restored_state_hash,
    })
}

/// Decodes a `CheckpointRestoreExtension` from either a standalone
/// `arcanine.checkpoint-restore.v1` map or the nested `"checkpoint_restore"` field of an
/// `arcanine.successor-seed.v1` genesis lineage extension map (`ADR-0030` Item 9).
///
/// Returns `Ok(None)` for unrelated extension payloads and fails closed when the kind matches
/// (or `"checkpoint_restore"` is present on a lineage extension) but any field is malformed.
pub fn decode_checkpoint_restore_extension(
    value: &CanonicalValue,
) -> Result<Option<CheckpointRestoreExtension>> {
    let CanonicalValue::Map(entries) = value else {
        return Ok(None);
    };
    let kind = entries.iter().find_map(|(k, v)| match k {
        CanonicalValue::Text(name) if name == "kind" => Some(v),
        _ => None,
    });
    match kind {
        Some(CanonicalValue::Text(kind_str)) if kind_str == CHECKPOINT_RESTORE_EXTENSION_KIND => {
            decode_standalone_checkpoint_restore_map(entries).map(Some)
        }
        Some(CanonicalValue::Text(kind_str)) if kind_str == LINEAGE_EXTENSION_KIND => {
            let nested = entries.iter().find_map(|(k, v)| match k {
                CanonicalValue::Text(name) if name == "checkpoint_restore" => Some(v),
                _ => None,
            });
            let Some(nested_value) = nested else {
                return Ok(None);
            };
            let CanonicalValue::Map(nested_entries) = nested_value else {
                return Err(CollabError::Structural(
                    "checkpoint_restore in successor lineage extension must be a map".into(),
                ));
            };
            let nested_kind = nested_entries.iter().find_map(|(k, v)| match k {
                CanonicalValue::Text(name) if name == "kind" => Some(v),
                _ => None,
            });
            match nested_kind {
                Some(CanonicalValue::Text(s)) if s == CHECKPOINT_RESTORE_EXTENSION_KIND => {
                    decode_standalone_checkpoint_restore_map(nested_entries).map(Some)
                }
                _ => Err(CollabError::Structural(
                    "checkpoint_restore must have kind arcanine.checkpoint-restore.v1".into(),
                )),
            }
        }
        _ => Ok(None),
    }
}

/// Decoded advisory `arcanine.atomic-group.v1` payload carried in `ChangeMetadata.extension`
/// (`key 255`) on every chunk of a multi-change chunked commit (`ADR-0029` Item 7).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AtomicGroupExtension {
    pub group_id: [u8; 16],
    pub index: u64,
    pub count: u64,
}

/// Encodes an advisory `arcanine.atomic-group.v1` `ChangeMetadata.extension` map in canonical
/// CBOR text-key order (`"kind"`, `"count"`, `"index"`, `"group_id"`).
pub fn encode_atomic_group_extension(group_id: [u8; 16], index: u64, count: u64) -> CanonicalValue {
    CanonicalValue::Map(vec![
        (
            CanonicalValue::Text("kind".into()),
            CanonicalValue::Text(ATOMIC_GROUP_EXTENSION_KIND.into()),
        ),
        (
            CanonicalValue::Text("count".into()),
            CanonicalValue::Int(i128::from(count)),
        ),
        (
            CanonicalValue::Text("index".into()),
            CanonicalValue::Int(i128::from(index)),
        ),
        (
            CanonicalValue::Text("group_id".into()),
            CanonicalValue::Bytes(group_id.to_vec()),
        ),
    ])
}

/// Decodes an advisory `arcanine.atomic-group.v1` `ChangeMetadata.extension` value. Returns
/// `Ok(None)` when `value` is a map carrying a different `kind` (or no `kind`), and `Err` when
/// `kind == "arcanine.atomic-group.v1"` but its fields are malformed.
pub fn decode_atomic_group_extension(
    value: &CanonicalValue,
) -> Result<Option<AtomicGroupExtension>> {
    let CanonicalValue::Map(entries) = value else {
        return Ok(None);
    };
    let mut kind: Option<&str> = None;
    let mut group_id: Option<&[u8]> = None;
    let mut index: Option<u64> = None;
    let mut count: Option<u64> = None;
    for (k, v) in entries {
        let CanonicalValue::Text(key) = k else {
            continue;
        };
        match key.as_str() {
            "kind" => {
                if let CanonicalValue::Text(text) = v {
                    kind = Some(text.as_str());
                }
            }
            "group_id" => {
                if let CanonicalValue::Bytes(bytes) = v {
                    group_id = Some(bytes.as_slice());
                }
            }
            "index" => {
                if let CanonicalValue::Int(val) = v {
                    index = u64::try_from(*val).ok();
                }
            }
            "count" => {
                if let CanonicalValue::Int(val) = v {
                    count = u64::try_from(*val).ok();
                }
            }
            _ => {}
        }
    }
    if kind != Some(ATOMIC_GROUP_EXTENSION_KIND) {
        return Ok(None);
    }
    let Some(raw_group_id) = group_id else {
        return Err(CollabError::Structural(
            "atomic-group extension missing 16-byte group_id".into(),
        ));
    };
    let group_id: [u8; 16] = raw_group_id
        .try_into()
        .map_err(|_| CollabError::InvalidIdLength {
            expected: 16,
            actual: raw_group_id.len(),
        })?;
    let Some(count) = count.filter(|&c| c >= 2) else {
        return Err(CollabError::Structural(
            "atomic-group extension requires count >= 2".into(),
        ));
    };
    let Some(index) = index.filter(|&i| i < count) else {
        return Err(CollabError::Structural(
            "atomic-group extension requires index < count".into(),
        ));
    };
    Ok(Some(AtomicGroupExtension {
        group_id,
        index,
        count,
    }))
}

const STEP_INSERT_TEXT: u64 = 1;
const STEP_DELETE_TEXT: u64 = 2;
const STEP_SET_MARK: u64 = 3;
const STEP_CLEAR_MARK: u64 = 4;
const STEP_CREATE_COMMENT: u64 = 5;
const STEP_CREATE_COMPONENT: u64 = 6;
const STEP_SET_FIELD: u64 = 7;
const STEP_APPEND_REGISTRY_DEFINITIONS: u64 = 8;
const STEP_ATTACH_COMPONENT: u64 = 9;
const STEP_MOVE_COMPONENT: u64 = 10;
const STEP_DETACH_COMPONENT: u64 = 11;
const STEP_TOMBSTONE_COMPONENT: u64 = 12;
const STEP_RESTORE_COMPONENT: u64 = 13;
const STEP_CREATE_ROOT_TEXT: u64 = 15;
const STEP_INSERT_INLINE: u64 = 16;
const STEP_APPEND_COMMENT: u64 = 17;
const STEP_SET_COMMENT_STATUS: u64 = 18;

/// Deterministically derives the seed `ActorId` for a clean-genesis successor scope (`ADR-0026`).
pub fn derive_successor_seed_actor(
    pred_doc: DocumentId,
    pred_scope: ScopeId,
    pred_state_hash: KernelStateHash,
    succ_doc: DocumentId,
    succ_scope: ScopeId,
) -> ActorId {
    let mut hash = Sha256::new();
    hash.update(SUCCESSOR_SEED_ACTOR_DOMAIN);
    hash.update([0]);
    hash.update(pred_doc.as_bytes());
    hash.update(pred_scope.as_bytes());
    hash.update(pred_state_hash.as_bytes());
    hash.update(succ_doc.as_bytes());
    hash.update(succ_scope.as_bytes());
    let digest = hash.finalize();
    let mut bytes = [0u8; 16];
    bytes.copy_from_slice(&digest[..16]);
    if bytes == [0u8; 16] {
        bytes[15] = 1;
    }
    ActorId::from_bytes(bytes)
}

/// Encodes `PredecessorLink` as the genesis `ChangeMetadata.extension` (`key 255`) map (`ADR-0026`).
pub fn encode_lineage_extension(link: &PredecessorLink) -> CanonicalValue {
    encode_lineage_extension_with_checkpoint_restore(link, None)
}

/// Encodes `PredecessorLink` with optional `arcanine.checkpoint-restore.v1` restore metadata as
/// the genesis `ChangeMetadata.extension` (`key 255`) map (`ADR-0026`, `ADR-0030` Item 9).
///
/// When `restore` is `None`, the encoded map is bit-for-bit identical to
/// [`encode_lineage_extension`]. When `restore` is `Some`, `"checkpoint_restore"` is inserted in
/// canonical CBOR text-key order alongside the five predecessor lineage fields so both
/// [`decode_lineage_extension`] and [`decode_checkpoint_restore_extension`] succeed cleanly.
pub fn encode_lineage_extension_with_checkpoint_restore(
    link: &PredecessorLink,
    restore: Option<&CheckpointRestoreExtension>,
) -> CanonicalValue {
    let heads = link
        .predecessor_heads
        .iter()
        .map(|id| CanonicalValue::Bytes(id.as_bytes().to_vec()))
        .collect();
    // Canonical CBOR text-key order: shorter byte lengths first, then lexicographic UTF-8 bytes:
    // "kind" (4), "predecessor_heads" (17), "checkpoint_restore" (18, optional),
    // "predecessor_scope_id" (20), "predecessor_state_hash" (22),
    // "predecessor_document_id" (23).
    let mut entries = Vec::with_capacity(if restore.is_some() { 6 } else { 5 });
    entries.push((
        CanonicalValue::Text("kind".into()),
        CanonicalValue::Text(LINEAGE_EXTENSION_KIND.into()),
    ));
    entries.push((
        CanonicalValue::Text("predecessor_heads".into()),
        CanonicalValue::Array(heads),
    ));
    if let Some(restore_ext) = restore {
        entries.push((
            CanonicalValue::Text("checkpoint_restore".into()),
            encode_checkpoint_restore_extension(restore_ext),
        ));
    }
    entries.push((
        CanonicalValue::Text("predecessor_scope_id".into()),
        CanonicalValue::Bytes(link.predecessor_scope_id.as_bytes().to_vec()),
    ));
    entries.push((
        CanonicalValue::Text("predecessor_state_hash".into()),
        CanonicalValue::Bytes(link.predecessor_state_hash.as_bytes().to_vec()),
    ));
    entries.push((
        CanonicalValue::Text("predecessor_document_id".into()),
        CanonicalValue::Bytes(link.predecessor_document_id.as_bytes().to_vec()),
    ));
    CanonicalValue::Map(entries)
}

/// Decodes a `PredecessorLink` from a `ChangeMetadata.extension` value when its `"kind"` equals
/// `"arcanine.successor-seed.v1"`, returning `Ok(None)` for unrelated extension payloads.
pub fn decode_lineage_extension(value: &CanonicalValue) -> Result<Option<PredecessorLink>> {
    let CanonicalValue::Map(entries) = value else {
        return Ok(None);
    };
    let kind = entries.iter().find_map(|(k, v)| match k {
        CanonicalValue::Text(name) if name == "kind" => Some(v),
        _ => None,
    });
    let Some(kind_value) = kind else {
        return Ok(None);
    };
    match kind_value {
        CanonicalValue::Text(kind_str) if kind_str == LINEAGE_EXTENSION_KIND => {}
        _ => return Ok(None),
    }

    let mut fields: BTreeMap<&str, &CanonicalValue> = BTreeMap::new();
    for (k, v) in entries {
        let CanonicalValue::Text(name) = k else {
            return Err(CollabError::Structural(
                "successor lineage extension keys must be text".into(),
            ));
        };
        if fields.insert(name.as_str(), v).is_some() {
            return Err(CollabError::Structural(
                "duplicate key in successor lineage extension".into(),
            ));
        }
    }
    let has_checkpoint_restore = fields.contains_key("checkpoint_restore");
    let expected_len = if has_checkpoint_restore { 6 } else { 5 };
    if fields.len() != expected_len {
        return Err(CollabError::Structural(
            "successor lineage extension must have exactly five fields (plus optional checkpoint_restore)"
                .into(),
        ));
    }
    if has_checkpoint_restore {
        // Validate the embedded arcanine.checkpoint-restore.v1 map strictly.
        if decode_checkpoint_restore_extension(value)?.is_none() {
            return Err(CollabError::Structural(
                "checkpoint_restore in successor lineage extension is malformed".into(),
            ));
        }
    }
    let get = |name: &'static str| -> Result<&CanonicalValue> {
        fields.get(name).copied().ok_or_else(|| {
            CollabError::Structural(format!("missing {name} in successor lineage extension"))
        })
    };
    let predecessor_document_id = DocumentId::from_cbor_as(
        canonical_value_to_cbor(get("predecessor_document_id")?)?,
        "predecessor-document-id",
    )?;
    let predecessor_scope_id = ScopeId::from_cbor_as(
        canonical_value_to_cbor(get("predecessor_scope_id")?)?,
        "predecessor-scope-id",
    )?;
    let predecessor_state_hash = KernelStateHash::from_cbor_as(
        canonical_value_to_cbor(get("predecessor_state_hash")?)?,
        "predecessor-state-hash",
    )?;
    let CanonicalValue::Array(raw_heads) = get("predecessor_heads")? else {
        return Err(CollabError::Structural(
            "predecessor_heads must be an array".into(),
        ));
    };
    let mut predecessor_heads = BTreeSet::new();
    let mut previous: Option<ChangeId> = None;
    for item in raw_heads {
        let head = ChangeId::from_cbor_as(canonical_value_to_cbor(item)?, "predecessor-head")?;
        if previous.is_some_and(|prev| prev >= head) {
            return Err(CollabError::Structural(
                "predecessor_heads must be strictly ascending".into(),
            ));
        }
        previous = Some(head);
        predecessor_heads.insert(head);
    }
    Ok(Some(PredecessorLink {
        predecessor_document_id,
        predecessor_scope_id,
        predecessor_state_hash,
        predecessor_heads,
    }))
}

/// Encodes `PredecessorLink` under CDDL rule `predecessor-link`.
pub fn encode_predecessor_link(link: &PredecessorLink) -> Result<Vec<u8>> {
    encode(&CborValue::Array(vec![
        link.predecessor_document_id.to_cbor(),
        link.predecessor_scope_id.to_cbor(),
        link.predecessor_state_hash.to_cbor(),
        CborValue::Array(link.predecessor_heads.iter().map(CborId::to_cbor).collect()),
    ]))
    .map_err(codec_error)
}

/// Decodes `PredecessorLink` under CDDL rule `predecessor-link`.
pub fn decode_predecessor_link(bytes: &[u8]) -> Result<PredecessorLink> {
    let value = decode_canonical_with_limits(bytes, DecodeLimits::change(collab_codec::MIB))
        .map_err(codec_error)?;
    let mut items = expect_array(value, 4, "predecessor-link")
        .map_err(grammar_error)?
        .into_iter();
    let predecessor_document_id =
        DocumentId::from_cbor_as(take(&mut items), "predecessor-document-id")?;
    let predecessor_scope_id = ScopeId::from_cbor_as(take(&mut items), "predecessor-scope-id")?;
    let predecessor_state_hash =
        KernelStateHash::from_cbor_as(take(&mut items), "predecessor-state-hash")?;
    let predecessor_heads = decode_ascending_change_id_set(take(&mut items), "predecessor-heads")?;
    Ok(PredecessorLink {
        predecessor_document_id,
        predecessor_scope_id,
        predecessor_state_hash,
        predecessor_heads,
    })
}

/// Encodes `DocumentSeal` under CDDL rule `seal-link`.
pub fn encode_seal_link(seal: &DocumentSeal) -> Result<Vec<u8>> {
    encode(&CborValue::Array(vec![
        seal.successor_document_id.to_cbor(),
        seal.successor_scope_id.to_cbor(),
        seal.sealed_state_hash.to_cbor(),
        CborValue::Array(seal.sealed_heads.iter().map(CborId::to_cbor).collect()),
    ]))
    .map_err(codec_error)
}

/// Decodes `DocumentSeal` under CDDL rule `seal-link`.
pub fn decode_seal_link(bytes: &[u8]) -> Result<DocumentSeal> {
    let value = decode_canonical_with_limits(bytes, DecodeLimits::change(collab_codec::MIB))
        .map_err(codec_error)?;
    let mut items = expect_array(value, 4, "seal-link")
        .map_err(grammar_error)?
        .into_iter();
    let successor_document_id =
        DocumentId::from_cbor_as(take(&mut items), "successor-document-id")?;
    let successor_scope_id = ScopeId::from_cbor_as(take(&mut items), "successor-scope-id")?;
    let sealed_state_hash = KernelStateHash::from_cbor_as(take(&mut items), "sealed-state-hash")?;
    let sealed_heads = decode_ascending_change_id_set(take(&mut items), "sealed-heads")?;
    Ok(DocumentSeal {
        successor_document_id,
        successor_scope_id,
        sealed_state_hash,
        sealed_heads,
    })
}

fn decode_ascending_change_id_set(
    value: CborValue,
    what: &'static str,
) -> Result<BTreeSet<ChangeId>> {
    let CborValue::Array(items) = value else {
        return Err(CollabError::Structural(format!("{what} must be an array")));
    };
    let mut out = BTreeSet::new();
    let mut previous: Option<ChangeId> = None;
    for item in items {
        let id = ChangeId::from_cbor_as(item, what)?;
        if previous.is_some_and(|prev| prev >= id) {
            return Err(CollabError::Structural(format!(
                "{what} must be strictly ascending"
            )));
        }
        previous = Some(id);
        out.insert(id);
    }
    Ok(out)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ReapplyIdRef {
    Concrete([u8; 16]),
    Created { step_index: u32, slot: u32 },
}

impl ReapplyIdRef {
    pub const fn from_component(id: ComponentId) -> Self {
        Self::Concrete(id.0)
    }

    pub const fn from_text(id: TextId) -> Self {
        Self::Concrete(id.0)
    }

    pub const fn from_comment(id: CommentId) -> Self {
        Self::Concrete(id.0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReapplyBlockRef {
    Start,
    End,
    Component(ReapplyIdRef),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReapplyPlacementTarget {
    ScopeRoot,
    ComponentSlot {
        parent: ReapplyIdRef,
        slot: String,
    },
    CellSlot {
        parent: ReapplyIdRef,
        key: ReapplyIdRef,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReapplyReference {
    pub target_scope: ScopeId,
    pub target_component: ReapplyIdRef,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReapplyFieldKey {
    None,
    Literal(String),
    Column(ReapplyIdRef),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReapplyTextPos {
    Scalar(usize),
    SeedAnchor {
        intra_gap_offset: usize,
        anchor_cbor: Vec<u8>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReapplyTextSpan {
    pub start: ReapplyTextPos,
    pub end: ReapplyTextPos,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReapplyStep {
    InsertText {
        text: ReapplyIdRef,
        pos: ReapplyTextPos,
        content: String,
    },
    DeleteText {
        text: ReapplyIdRef,
        span: ReapplyTextSpan,
    },
    SetMark {
        text: ReapplyIdRef,
        span: ReapplyTextSpan,
        key: String,
        value: CanonicalValue,
        boundary_mode: MarkBoundaryMode,
    },
    ClearMark {
        text: ReapplyIdRef,
        span: ReapplyTextSpan,
        key: String,
        boundary_mode: MarkBoundaryMode,
    },
    CreateComment {
        text: ReapplyIdRef,
        span: ReapplyTextSpan,
        body: String,
        created_by: MetadataValue,
        quoted_context: Option<String>,
    },
    CreateComponent {
        definition: PinnedDefinitionKey,
        initial_fields: BTreeMap<String, CanonicalValue>,
        references: BTreeMap<String, ReapplyReference>,
    },
    SetField {
        component: ReapplyIdRef,
        field: String,
        key: ReapplyFieldKey,
        value: MarkValue,
    },
    AppendRegistryDefinitions {
        definitions: Vec<CanonicalValue>,
    },
    AttachComponent {
        component: ReapplyIdRef,
        target: ReapplyPlacementTarget,
        before: ReapplyBlockRef,
        after: ReapplyBlockRef,
    },
    MoveComponent {
        component: ReapplyIdRef,
        target: ReapplyPlacementTarget,
        before: ReapplyBlockRef,
        after: ReapplyBlockRef,
    },
    DetachComponent {
        component: ReapplyIdRef,
    },
    TombstoneComponent {
        component: ReapplyIdRef,
    },
    RestoreComponent {
        component: ReapplyIdRef,
        target: ReapplyPlacementTarget,
        before: ReapplyBlockRef,
        after: ReapplyBlockRef,
    },
    CreateRootText,
    InsertInline {
        text: ReapplyIdRef,
        pos: ReapplyTextPos,
        kind: InlineKind,
        value: CanonicalValue,
    },
    AppendComment {
        comment: ReapplyIdRef,
        body: String,
        author: MetadataValue,
    },
    SetCommentStatus {
        comment: ReapplyIdRef,
        status: CommentStatus,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReapplySkipReason {
    NoOp = 0,
    TargetTombstoned = 1,
    TargetMissing = 2,
    UnresolvedDependencies = 3,
    QuarantinedFork = 4,
    InvalidInput = 5,
}

impl ReapplySkipReason {
    pub const fn to_u64(self) -> u64 {
        self as u64
    }

    pub fn from_u64(value: u64) -> Result<Self> {
        match value {
            0 => Ok(Self::NoOp),
            1 => Ok(Self::TargetTombstoned),
            2 => Ok(Self::TargetMissing),
            3 => Ok(Self::UnresolvedDependencies),
            4 => Ok(Self::QuarantinedFork),
            5 => Ok(Self::InvalidInput),
            _ => Err(CollabError::Structural(
                "invalid reapply-skip-reason".into(),
            )),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReapplySkippedItem {
    pub source_index: u32,
    pub operation_index: Option<u32>,
    pub reason: ReapplySkipReason,
    pub detail: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SuccessorReapplyPlan {
    pub plan_format_version: u16,
    pub predecessor_document_id: DocumentId,
    pub predecessor_scope_id: ScopeId,
    pub predecessor_state_hash: KernelStateHash,
    pub successor_document_id: DocumentId,
    pub successor_scope_id: ScopeId,
    pub source_change_ids: Vec<ChangeId>,
    pub steps: Vec<ReapplyStep>,
    pub skipped: Vec<ReapplySkippedItem>,
}

/// Encodes `SuccessorReapplyPlan` as canonical CBOR (`wire-protocol.cddl#successor-reapply-plan`).
pub fn encode_successor_reapply_plan(plan: &SuccessorReapplyPlan) -> Result<Vec<u8>> {
    validate_plan_semantics(plan)?;
    let steps = plan
        .steps
        .iter()
        .map(reapply_step_to_cbor)
        .collect::<Result<Vec<_>>>()?;
    let skipped = plan
        .skipped
        .iter()
        .map(skipped_item_to_cbor)
        .collect::<Vec<_>>();
    let cbor = CborValue::Array(vec![
        CborValue::Int(i128::from(plan.plan_format_version)),
        plan.predecessor_document_id.to_cbor(),
        plan.predecessor_scope_id.to_cbor(),
        plan.predecessor_state_hash.to_cbor(),
        plan.successor_document_id.to_cbor(),
        plan.successor_scope_id.to_cbor(),
        CborValue::Array(plan.source_change_ids.iter().map(CborId::to_cbor).collect()),
        CborValue::Array(steps),
        CborValue::Array(skipped),
    ]);
    encode(&cbor).map_err(codec_error)
}

/// Decodes and validates a canonical `SuccessorReapplyPlan` (`wire-protocol.cddl#successor-reapply-plan`).
pub fn decode_successor_reapply_plan(bytes: &[u8]) -> Result<SuccessorReapplyPlan> {
    let value = decode_canonical_with_limits(bytes, DecodeLimits::snapshot(MAX_SNAPSHOT_BYTES_V1))
        .map_err(codec_error)?;
    let mut items = expect_array(value, 9, "successor-reapply-plan")
        .map_err(grammar_error)?
        .into_iter();
    let raw_version = expect_u64(take(&mut items), "plan-format-version").map_err(grammar_error)?;
    if raw_version != u64::from(SUCCESSOR_REAPPLY_PLAN_VERSION) {
        return Err(CollabError::Structural(format!(
            "unsupported successor-reapply-plan version {raw_version}"
        )));
    }
    let predecessor_document_id =
        schema_id::<DocumentId>(take(&mut items), "predecessor-document-id")?;
    let predecessor_scope_id = schema_id::<ScopeId>(take(&mut items), "predecessor-scope-id")?;
    let predecessor_state_hash =
        schema_id::<KernelStateHash>(take(&mut items), "predecessor-state-hash")?;
    let successor_document_id = schema_id::<DocumentId>(take(&mut items), "successor-document-id")?;
    let successor_scope_id = schema_id::<ScopeId>(take(&mut items), "successor-scope-id")?;
    let source_change_ids = match take(&mut items) {
        CborValue::Array(entries) => entries
            .into_iter()
            .map(|entry| schema_id::<ChangeId>(entry, "source-change-id"))
            .collect::<Result<Vec<_>>>()?,
        _ => {
            return Err(CollabError::Structural(
                "source-change-ids must be an array".into(),
            ))
        }
    };
    let steps = match take(&mut items) {
        CborValue::Array(entries) => entries
            .into_iter()
            .map(reapply_step_from_cbor)
            .collect::<Result<Vec<_>>>()?,
        _ => return Err(CollabError::Structural("steps must be an array".into())),
    };
    let skipped = match take(&mut items) {
        CborValue::Array(entries) => entries
            .into_iter()
            .map(skipped_item_from_cbor)
            .collect::<Result<Vec<_>>>()?,
        _ => return Err(CollabError::Structural("skipped must be an array".into())),
    };
    let plan = SuccessorReapplyPlan {
        plan_format_version: SUCCESSOR_REAPPLY_PLAN_VERSION,
        predecessor_document_id,
        predecessor_scope_id,
        predecessor_state_hash,
        successor_document_id,
        successor_scope_id,
        source_change_ids,
        steps,
        skipped,
    };
    validate_plan_semantics(&plan)?;
    Ok(plan)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ExpectedIdKind {
    Component,
    Text,
    Comment,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum StepCreation {
    None,
    ComponentAndOwnedTexts,
    RootText,
    Comment,
}

fn validate_plan_semantics(plan: &SuccessorReapplyPlan) -> Result<()> {
    if plan.plan_format_version != SUCCESSOR_REAPPLY_PLAN_VERSION {
        return Err(CollabError::Structural(format!(
            "unsupported successor-reapply-plan version {}",
            plan.plan_format_version
        )));
    }
    if (plan.predecessor_document_id, plan.predecessor_scope_id)
        == (plan.successor_document_id, plan.successor_scope_id)
    {
        return Err(CollabError::InvalidRange);
    }

    let mut creations: Vec<StepCreation> = Vec::with_capacity(plan.steps.len());
    for (current_idx, step) in plan.steps.iter().enumerate() {
        let check_id = |id_ref: ReapplyIdRef, expected: ExpectedIdKind| -> Result<()> {
            match id_ref {
                ReapplyIdRef::Concrete(_) => Ok(()),
                ReapplyIdRef::Created { step_index, slot } => {
                    let target_idx =
                        usize::try_from(step_index).map_err(|_| CollabError::InvalidRange)?;
                    if target_idx >= current_idx {
                        return Err(CollabError::InvalidRange);
                    }
                    let actual = match creations[target_idx] {
                        StepCreation::None => {
                            return Err(CollabError::Structural(
                                "symbolic reapply-id-ref points to a non-creating step".into(),
                            ))
                        }
                        StepCreation::ComponentAndOwnedTexts => {
                            if slot == 0 {
                                ExpectedIdKind::Component
                            } else {
                                ExpectedIdKind::Text
                            }
                        }
                        StepCreation::RootText => {
                            if slot == 0 {
                                ExpectedIdKind::Text
                            } else {
                                return Err(CollabError::Structural(
                                    "CreateRootText symbolic slot must be 0".into(),
                                ));
                            }
                        }
                        StepCreation::Comment => {
                            if slot == 0 {
                                ExpectedIdKind::Comment
                            } else {
                                return Err(CollabError::Structural(
                                    "CreateComment symbolic slot must be 0".into(),
                                ));
                            }
                        }
                    };
                    if actual != expected {
                        return Err(CollabError::Structural(
                            "symbolic reapply-id-ref kind mismatch".into(),
                        ));
                    }
                    Ok(())
                }
            }
        };

        let check_text_pos = |text: ReapplyIdRef, pos: &ReapplyTextPos| -> Result<()> {
            match pos {
                ReapplyTextPos::Scalar(_) => Ok(()),
                ReapplyTextPos::SeedAnchor { anchor_cbor, .. } => {
                    let ReapplyIdRef::Concrete(raw_text_id) = text else {
                        return Err(CollabError::InvalidAnchor);
                    };
                    let decoded =
                        decode_text_anchor(u64::from(TEXT_ANCHOR_FORMAT_VERSION), anchor_cbor)?;
                    if decoded.text_id != TextId::from_bytes(raw_text_id) {
                        return Err(CollabError::InvalidAnchor);
                    }
                    Ok(())
                }
            }
        };

        let check_text_span =
            |text: ReapplyIdRef, span: &ReapplyTextSpan, non_empty: bool| -> Result<()> {
                check_text_pos(text, &span.start)?;
                check_text_pos(text, &span.end)?;
                if let (ReapplyTextPos::Scalar(s), ReapplyTextPos::Scalar(e)) =
                    (&span.start, &span.end)
                {
                    if (non_empty && s >= e) || (!non_empty && s > e) {
                        return Err(CollabError::InvalidRange);
                    }
                }
                Ok(())
            };

        let check_placement = |component: ReapplyIdRef,
                               target: &ReapplyPlacementTarget,
                               before: ReapplyBlockRef,
                               after: ReapplyBlockRef|
         -> Result<()> {
            check_id(component, ExpectedIdKind::Component)?;
            match target {
                ReapplyPlacementTarget::ScopeRoot => {}
                ReapplyPlacementTarget::ComponentSlot { parent, slot } => {
                    check_id(*parent, ExpectedIdKind::Component)?;
                    if slot.is_empty() {
                        return Err(CollabError::InvalidRange);
                    }
                }
                ReapplyPlacementTarget::CellSlot { parent, key } => {
                    check_id(*parent, ExpectedIdKind::Component)?;
                    check_id(*key, ExpectedIdKind::Component)?;
                }
            }
            if let ReapplyBlockRef::Component(id) = before {
                check_id(id, ExpectedIdKind::Component)?;
            }
            if let ReapplyBlockRef::Component(id) = after {
                check_id(id, ExpectedIdKind::Component)?;
            }
            if before == after {
                return Err(CollabError::InvalidRange);
            }
            Ok(())
        };

        let creation = match step {
            ReapplyStep::InsertText { text, pos, content } => {
                check_id(*text, ExpectedIdKind::Text)?;
                check_text_pos(*text, pos)?;
                if content.is_empty() {
                    return Err(CollabError::EmptyInsertRun);
                }
                StepCreation::None
            }
            ReapplyStep::DeleteText { text, span } => {
                check_id(*text, ExpectedIdKind::Text)?;
                check_text_span(*text, span, true)?;
                StepCreation::None
            }
            ReapplyStep::SetMark {
                text,
                span,
                key,
                value,
                ..
            } => {
                check_id(*text, ExpectedIdKind::Text)?;
                check_text_span(*text, span, false)?;
                validate_mark(key, &MarkValue::Set(value.clone()))?;
                StepCreation::None
            }
            ReapplyStep::ClearMark {
                text, span, key, ..
            } => {
                check_id(*text, ExpectedIdKind::Text)?;
                check_text_span(*text, span, false)?;
                validate_mark(key, &MarkValue::Clear)?;
                StepCreation::None
            }
            ReapplyStep::CreateComment {
                text, span, body, ..
            } => {
                check_id(*text, ExpectedIdKind::Text)?;
                check_text_span(*text, span, false)?;
                if body.is_empty() {
                    return Err(CollabError::InvalidRange);
                }
                StepCreation::Comment
            }
            ReapplyStep::CreateComponent {
                definition,
                initial_fields,
                references,
            } => {
                validate_type_id(&definition.type_id)?;
                if definition.schema_version == 0 {
                    return Err(CollabError::Structural(
                        "component-schema-version must be 1 to 4294967295".into(),
                    ));
                }
                for name in initial_fields.keys().chain(references.keys()) {
                    validate_field_name(name)?;
                }
                for reference in references.values() {
                    check_id(reference.target_component, ExpectedIdKind::Component)?;
                }
                StepCreation::ComponentAndOwnedTexts
            }
            ReapplyStep::SetField {
                component,
                field,
                key,
                ..
            } => {
                check_id(*component, ExpectedIdKind::Component)?;
                validate_field_name(field)?;
                if let ReapplyFieldKey::Column(col) = key {
                    check_id(*col, ExpectedIdKind::Component)?;
                }
                StepCreation::None
            }
            ReapplyStep::AppendRegistryDefinitions { definitions } => {
                if definitions.is_empty() {
                    return Err(CollabError::Structural(
                        "reapply registry-append requires at least one definition".into(),
                    ));
                }
                for def in definitions {
                    validate_component_definition_v1_shape(def)?;
                }
                StepCreation::None
            }
            ReapplyStep::AttachComponent {
                component,
                target,
                before,
                after,
            }
            | ReapplyStep::MoveComponent {
                component,
                target,
                before,
                after,
            }
            | ReapplyStep::RestoreComponent {
                component,
                target,
                before,
                after,
            } => {
                check_placement(*component, target, *before, *after)?;
                StepCreation::None
            }
            ReapplyStep::DetachComponent { component }
            | ReapplyStep::TombstoneComponent { component } => {
                check_id(*component, ExpectedIdKind::Component)?;
                StepCreation::None
            }
            ReapplyStep::CreateRootText => StepCreation::RootText,
            ReapplyStep::InsertInline {
                text,
                pos,
                kind,
                value,
            } => {
                check_id(*text, ExpectedIdKind::Text)?;
                check_text_pos(*text, pos)?;
                validate_inline(*kind, value)?;
                StepCreation::None
            }
            ReapplyStep::AppendComment { comment, body, .. } => {
                check_id(*comment, ExpectedIdKind::Comment)?;
                if body.is_empty() {
                    return Err(CollabError::InvalidRange);
                }
                StepCreation::None
            }
            ReapplyStep::SetCommentStatus { comment, .. } => {
                check_id(*comment, ExpectedIdKind::Comment)?;
                StepCreation::None
            }
        };
        creations.push(creation);
    }
    Ok(())
}

const MAX_MANIFEST_VALUE_SCHEMA_DEPTH: usize = 32;
const MAX_MANIFEST_VALUE_BOUND: i128 = 65_536;
const MAX_MANIFEST_KEY_BOUND: i128 = 512;
const MANIFEST_REQUIRED_KEYS: [&str; 10] = [
    "anchors",
    "capabilities",
    "commands",
    "fields",
    "manifest_format",
    "migration_policy",
    "schema_version",
    "slots",
    "state_profile",
    "type_id",
];
const MANIFEST_TEXT_FORMATS: [&str; 6] = [
    "decimal",
    "positive_decimal",
    "signed_decimal",
    "decimal_percent",
    "ascii",
    "ascii_token",
];

fn structural(msg: impl Into<String>) -> CollabError {
    CollabError::Structural(msg.into())
}

fn canonical_text_map<'a>(
    value: &'a CanonicalValue,
    what: &str,
) -> Result<BTreeMap<&'a str, &'a CanonicalValue>> {
    let CanonicalValue::Map(entries) = value else {
        return Err(structural(format!("{what} must be a map")));
    };
    let mut out = BTreeMap::new();
    for (k, v) in entries {
        let CanonicalValue::Text(name) = k else {
            return Err(structural(format!("{what} keys must be text")));
        };
        if out.insert(name.as_str(), v).is_some() {
            return Err(structural(format!("{what} repeats key {name}")));
        }
    }
    Ok(out)
}

fn expect_exact_keys<'a>(
    map: &BTreeMap<&'a str, &'a CanonicalValue>,
    expected: &[&str],
    what: &str,
) -> Result<()> {
    if map.len() != expected.len() || expected.iter().any(|k| !map.contains_key(k)) {
        return Err(structural(format!("{what} has invalid key set")));
    }
    Ok(())
}

fn validate_definition_key_shape(value: &CanonicalValue, what: &str) -> Result<()> {
    let map = canonical_text_map(value, what)?;
    expect_exact_keys(&map, &["schema_version", "type_id"], what)?;
    let Some(CanonicalValue::Text(type_id)) = map.get("type_id") else {
        return Err(structural(format!("{what}.type_id must be text")));
    };
    validate_type_id(type_id)?;
    let Some(CanonicalValue::Int(ver)) = map.get("schema_version") else {
        return Err(structural(format!("{what}.schema_version must be uint")));
    };
    if !(1..=i128::from(u32::MAX)).contains(ver) {
        return Err(structural(format!(
            "{what}.schema_version must be 1..4294967295"
        )));
    }
    Ok(())
}

fn validate_value_schema_shape(value: &CanonicalValue, depth: usize, what: &str) -> Result<()> {
    if depth > MAX_MANIFEST_VALUE_SCHEMA_DEPTH {
        return Err(structural(format!("{what} exceeds maximum schema depth")));
    }
    let map = canonical_text_map(value, what)?;
    let Some(CanonicalValue::Text(kind)) = map.get("type") else {
        return Err(structural(format!("{what}.type must be text")));
    };
    let (required, optional): (&[&str], &[&str]) = match kind.as_str() {
        "null" | "bool" | "any" => (&[], &[]),
        "int" => (&[], &["min", "max"]),
        "text" => (&[], &["max_bytes", "enum", "format"]),
        "bytes" => (&[], &["exact_size", "max_bytes"]),
        "array" => (&["items"], &["max_items"]),
        "record" => (&["fields"], &["open"]),
        "one_of" => (&["options"], &[]),
        _ => return Err(structural(format!("{what} has unknown schema type {kind}"))),
    };
    if map
        .keys()
        .any(|k| *k != "type" && !required.contains(k) && !optional.contains(k))
        || required.iter().any(|k| !map.contains_key(k))
    {
        return Err(structural(format!("{what} has invalid value-schema keys")));
    }
    let check_bound = |key: &str| -> Result<()> {
        if let Some(raw) = map.get(key) {
            let CanonicalValue::Int(v) = raw else {
                return Err(structural(format!("{what}.{key} must be uint")));
            };
            if !(0..=MAX_MANIFEST_VALUE_BOUND).contains(v) {
                return Err(structural(format!("{what}.{key} exceeds 65536")));
            }
        }
        Ok(())
    };
    match kind.as_str() {
        "int" => {
            for k in ["min", "max"] {
                if let Some(raw) = map.get(k) {
                    let CanonicalValue::Int(v) = raw else {
                        return Err(structural(format!("{what}.{k} must be int")));
                    };
                    if i64::try_from(*v).is_err() {
                        return Err(structural(format!("{what}.{k} overflows i64")));
                    }
                }
            }
        }
        "text" => {
            check_bound("max_bytes")?;
            if let Some(raw_enum) = map.get("enum") {
                let CanonicalValue::Array(items) = raw_enum else {
                    return Err(structural(format!("{what}.enum must be an array")));
                };
                if items.is_empty()
                    || items
                        .iter()
                        .any(|item| !matches!(item, CanonicalValue::Text(_)))
                {
                    return Err(structural(format!("{what}.enum must be [+ tstr]")));
                }
            }
            if let Some(raw_fmt) = map.get("format") {
                let CanonicalValue::Text(fmt) = raw_fmt else {
                    return Err(structural(format!("{what}.format must be text")));
                };
                if !MANIFEST_TEXT_FORMATS.contains(&fmt.as_str()) {
                    return Err(structural(format!("{what}.format is unknown")));
                }
            }
        }
        "bytes" => {
            if let Some(raw_exact) = map.get("exact_size") {
                let CanonicalValue::Int(v) = raw_exact else {
                    return Err(structural(format!("{what}.exact_size must be uint")));
                };
                if u64::try_from(*v).is_err() {
                    return Err(structural(format!("{what}.exact_size must be uint")));
                }
            }
            check_bound("max_bytes")?;
        }
        "array" => {
            validate_value_schema_shape(map["items"], depth + 1, &format!("{what}.items"))?;
            check_bound("max_items")?;
        }
        "record" => {
            let fields_map = canonical_text_map(map["fields"], &format!("{what}.fields"))?;
            for (fk, fv) in fields_map {
                let fmap = canonical_text_map(fv, &format!("{what}.fields.{fk}"))?;
                expect_exact_keys(
                    &fmap,
                    &["optional", "schema"],
                    &format!("{what}.fields.{fk}"),
                )?;
                if !matches!(fmap["optional"], CanonicalValue::Bool(_)) {
                    return Err(structural(format!(
                        "{what}.fields.{fk}.optional must be bool"
                    )));
                }
                validate_value_schema_shape(
                    fmap["schema"],
                    depth + 1,
                    &format!("{what}.fields.{fk}.schema"),
                )?;
            }
            if let Some(open) = map.get("open") {
                if open != &&CanonicalValue::Bool(true) {
                    return Err(structural(format!("{what}.open must be true when present")));
                }
            }
        }
        "one_of" => {
            let CanonicalValue::Array(options) = map["options"] else {
                return Err(structural(format!("{what}.options must be an array")));
            };
            if options.len() < 2 {
                return Err(structural(format!(
                    "{what}.options requires at least 2 schemas"
                )));
            }
            for (i, opt) in options.iter().enumerate() {
                validate_value_schema_shape(opt, depth + 1, &format!("{what}.options[{i}]"))?;
            }
        }
        _ => {}
    }
    Ok(())
}

fn validate_key_schema_shape(value: &CanonicalValue, what: &str) -> Result<()> {
    let map = canonical_text_map(value, what)?;
    expect_exact_keys(&map, &["max_bytes", "type"], what)?;
    if map["type"] != &CanonicalValue::Text("text".into()) {
        return Err(structural(format!("{what}.type must equal \"text\"")));
    }
    let CanonicalValue::Int(max_bytes) = map["max_bytes"] else {
        return Err(structural(format!("{what}.max_bytes must be uint")));
    };
    if !(0..=MAX_MANIFEST_KEY_BOUND).contains(max_bytes) {
        return Err(structural(format!("{what}.max_bytes must be <= 512")));
    }
    Ok(())
}

fn validate_component_field_shape(value: &CanonicalValue, what: &str) -> Result<()> {
    let map = canonical_text_map(value, what)?;
    let Some(CanonicalValue::Text(kind)) = map.get("kind") else {
        return Err(structural(format!("{what}.kind must be text")));
    };
    match kind.as_str() {
        "owned_resource" => {
            let required_keys = [
                "kind",
                "primitive",
                "required",
                "state_class",
                "text_policy",
            ];
            for req in required_keys {
                if !map.contains_key(req) {
                    return Err(structural(format!("{what} missing required key {req}")));
                }
            }
            for &key in map.keys() {
                if !required_keys.contains(&key)
                    && key != "allowed_marks"
                    && key != "allowed_inlines"
                {
                    return Err(structural(format!("{what} has unknown key {key}")));
                }
            }
            if map["state_class"] != &CanonicalValue::Text("replicated".into())
                || map["primitive"] != &CanonicalValue::Text("RText".into())
                || !matches!(map["required"], CanonicalValue::Bool(_))
            {
                return Err(structural(format!(
                    "{what} has invalid owned_resource shape"
                )));
            }
            let is_plain = match map["text_policy"] {
                CanonicalValue::Text(p) if p == "rich" => false,
                CanonicalValue::Text(p) if p == "plain" => true,
                _ => {
                    return Err(structural(format!(
                        "{what}.text_policy must be rich or plain"
                    )))
                }
            };
            if let Some(marks_val) = map.get("allowed_marks") {
                if is_plain {
                    return Err(structural(format!(
                        "{what}.allowed_marks is forbidden on text_policy plain"
                    )));
                }
                let CanonicalValue::Array(marks) = marks_val else {
                    return Err(structural(format!("{what}.allowed_marks must be an array")));
                };
                let mut keys = Vec::with_capacity(marks.len());
                for item in marks {
                    let CanonicalValue::Text(k) = item else {
                        return Err(structural(format!(
                            "{what}.allowed_marks entries must be text"
                        )));
                    };
                    keys.push(k.as_str());
                }
                collab_types::MarkMask::from_mark_keys(keys).map_err(|_| {
                    structural(format!(
                        "{what}.allowed_marks has invalid or duplicate mark key"
                    ))
                })?;
            }
            if let Some(inlines_val) = map.get("allowed_inlines") {
                if is_plain {
                    return Err(structural(format!(
                        "{what}.allowed_inlines is forbidden on text_policy plain"
                    )));
                }
                let CanonicalValue::Array(inlines) = inlines_val else {
                    return Err(structural(format!(
                        "{what}.allowed_inlines must be an array"
                    )));
                };
                let mut kinds = Vec::with_capacity(inlines.len());
                for item in inlines {
                    let CanonicalValue::Text(k) = item else {
                        return Err(structural(format!(
                            "{what}.allowed_inlines entries must be text"
                        )));
                    };
                    kinds.push(k.as_str());
                }
                collab_types::InlineMask::from_inline_kinds(kinds).map_err(|_| {
                    structural(format!(
                        "{what}.allowed_inlines has invalid or duplicate inline kind"
                    ))
                })?;
            }
            Ok(())
        }
        "profile_state" => {
            let required_keys = [
                "immutable",
                "kind",
                "required",
                "state_class",
                "value_schema",
            ];
            for req in required_keys {
                if !map.contains_key(req) {
                    return Err(structural(format!("{what} missing required key {req}")));
                }
            }
            for &key in map.keys() {
                if !required_keys.contains(&key) && key != "unique_among_siblings" {
                    return Err(structural(format!("{what} has unknown key {key}")));
                }
            }
            let (CanonicalValue::Bool(required), CanonicalValue::Bool(immutable)) =
                (map["required"], map["immutable"])
            else {
                return Err(structural(format!(
                    "{what} has invalid profile_state shape"
                )));
            };
            if map["state_class"] != &CanonicalValue::Text("replicated".into()) {
                return Err(structural(format!(
                    "{what} has invalid profile_state shape"
                )));
            }
            if let Some(unique_val) = map.get("unique_among_siblings") {
                let CanonicalValue::Bool(unique) = unique_val else {
                    return Err(structural(format!(
                        "{what}.unique_among_siblings must be bool"
                    )));
                };
                if *unique && !(*required && *immutable) {
                    return Err(structural(format!(
                        "{what}.unique_among_siblings requires required=true and immutable=true"
                    )));
                }
            }
            validate_value_schema_shape(map["value_schema"], 1, &format!("{what}.value_schema"))
        }
        "profile_map" => {
            expect_exact_keys(
                &map,
                &[
                    "key_schema",
                    "kind",
                    "required",
                    "state_class",
                    "value_schema",
                ],
                what,
            )?;
            if map["state_class"] != &CanonicalValue::Text("replicated".into())
                || map["required"] != &CanonicalValue::Bool(false)
            {
                return Err(structural(format!("{what} has invalid profile_map shape")));
            }
            validate_key_schema_shape(map["key_schema"], &format!("{what}.key_schema"))?;
            validate_value_schema_shape(map["value_schema"], 1, &format!("{what}.value_schema"))
        }
        "reference" => {
            expect_exact_keys(
                &map,
                &[
                    "immutable",
                    "integrity",
                    "kind",
                    "required",
                    "scope_policy",
                    "state_class",
                    "target_definitions",
                ],
                what,
            )?;
            if map["state_class"] != &CanonicalValue::Text("replicated".into())
                || !matches!(map["required"], CanonicalValue::Bool(_))
                || !matches!(map["immutable"], CanonicalValue::Bool(_))
            {
                return Err(structural(format!("{what} has invalid reference shape")));
            }
            match map["integrity"] {
                CanonicalValue::Text(s) if s == "strong_local" || s == "soft_loadable" => {}
                _ => return Err(structural(format!("{what}.integrity is invalid"))),
            }
            match map["scope_policy"] {
                CanonicalValue::Text(s) if s == "same_scope" || s == "same_document" => {}
                _ => return Err(structural(format!("{what}.scope_policy is invalid"))),
            }
            let CanonicalValue::Array(targets) = map["target_definitions"] else {
                return Err(structural(format!(
                    "{what}.target_definitions must be an array"
                )));
            };
            if targets.is_empty() {
                return Err(structural(format!(
                    "{what}.target_definitions must be non-empty"
                )));
            }
            for (i, target) in targets.iter().enumerate() {
                validate_definition_key_shape(target, &format!("{what}.target_definitions[{i}]"))?;
            }
            Ok(())
        }
        "local" => {
            expect_exact_keys(&map, &["kind", "required", "state_class"], what)?;
            if !matches!(map["required"], CanonicalValue::Bool(_)) {
                return Err(structural(format!("{what}.required must be bool")));
            }
            match map["state_class"] {
                CanonicalValue::Text(s)
                    if s == "derived" || s == "user_scoped" || s == "presence" =>
                {
                    Ok(())
                }
                _ => Err(structural(format!("{what}.state_class is invalid"))),
            }
        }
        _ => Err(structural(format!("{what}.kind is unknown"))),
    }
}

pub(crate) fn validate_component_definition_v1_shape(value: &CanonicalValue) -> Result<()> {
    let map = canonical_text_map(value, "component-definition-v1")?;
    for req in MANIFEST_REQUIRED_KEYS {
        if !map.contains_key(req) {
            return Err(structural(format!(
                "component-definition-v1 missing required key {req}"
            )));
        }
    }
    for &key in map.keys() {
        if key != "root_placeable" && !MANIFEST_REQUIRED_KEYS.contains(&key) {
            return Err(structural(format!(
                "component-definition-v1 has unknown key {key}"
            )));
        }
    }
    if map["manifest_format"] != &CanonicalValue::Int(1) {
        return Err(structural(
            "component-definition-v1.manifest_format must equal 1",
        ));
    }
    let CanonicalValue::Text(type_id) = map["type_id"] else {
        return Err(structural("component-definition-v1.type_id must be text"));
    };
    validate_type_id(type_id)?;
    let CanonicalValue::Int(schema_version) = map["schema_version"] else {
        return Err(structural(
            "component-definition-v1.schema_version must be uint",
        ));
    };
    if !(1..=i128::from(u32::MAX)).contains(schema_version) {
        return Err(structural(
            "component-definition-v1.schema_version must be 1..4294967295",
        ));
    }
    let CanonicalValue::Text(state_profile) = map["state_profile"] else {
        return Err(structural(
            "component-definition-v1.state_profile must be text",
        ));
    };
    validate_type_id(state_profile)?;

    let fields_map = canonical_text_map(map["fields"], "component-definition-v1.fields")?;
    for (fname, fval) in fields_map {
        validate_field_name(fname)?;
        validate_component_field_shape(fval, &format!("component-definition-v1.fields.{fname}"))?;
    }

    let slots_map = canonical_text_map(map["slots"], "component-definition-v1.slots")?;
    for (sname, sval) in slots_map {
        validate_field_name(sname)?;
        let smap = canonical_text_map(sval, &format!("component-definition-v1.slots.{sname}"))?;
        let has_family = smap.contains_key("slot_family");
        let has_caps = smap.contains_key("allowed_capabilities");
        for req in ["allowed_definitions", "max", "min"] {
            if !smap.contains_key(req) {
                return Err(structural(format!(
                    "component-definition-v1.slots.{sname} missing required key {req}"
                )));
            }
        }
        for &k in smap.keys() {
            if !matches!(
                k,
                "allowed_definitions" | "allowed_capabilities" | "max" | "min" | "slot_family"
            ) {
                return Err(structural(format!(
                    "component-definition-v1.slots.{sname} has unknown key {k}"
                )));
            }
        }
        let CanonicalValue::Array(allowed) = smap["allowed_definitions"] else {
            return Err(structural(
                "component-definition-v1 slot allowed_definitions must be an array",
            ));
        };
        if allowed.len() > 64 {
            return Err(structural(
                "component-definition-v1 slot allowed_definitions exceeds 64 entries",
            ));
        }
        for (i, adef) in allowed.iter().enumerate() {
            validate_definition_key_shape(
                adef,
                &format!("component-definition-v1.slots.{sname}.allowed_definitions[{i}]"),
            )?;
        }
        let mut cap_count = 0usize;
        if has_caps {
            let CanonicalValue::Array(caps) = smap["allowed_capabilities"] else {
                return Err(structural(
                    "component-definition-v1 slot allowed_capabilities must be an array",
                ));
            };
            if caps.is_empty() || caps.len() > 64 {
                return Err(structural(
                    "component-definition-v1 slot allowed_capabilities must contain 1 to 64 entries",
                ));
            }
            let mut seen_caps = BTreeSet::new();
            for cap in caps {
                let CanonicalValue::Text(c) = cap else {
                    return Err(structural(
                        "component-definition-v1 slot allowed_capabilities entries must be text",
                    ));
                };
                validate_type_id(c)?;
                if !seen_caps.insert(c.as_str()) {
                    return Err(structural(
                        "component-definition-v1 slot allowed_capabilities entries must be unique",
                    ));
                }
            }
            cap_count = caps.len();
        }
        if allowed.is_empty() && cap_count == 0 {
            return Err(structural(
                "component-definition-v1 slot requires non-empty allowed_definitions or allowed_capabilities",
            ));
        }
        match smap["min"] {
            CanonicalValue::Int(v) if u64::try_from(*v).is_ok() => {}
            _ => return Err(structural("component-definition-v1 slot min must be uint")),
        }
        match smap["max"] {
            CanonicalValue::Null => {}
            CanonicalValue::Int(v) if u64::try_from(*v).is_ok() => {}
            _ => {
                return Err(structural(
                    "component-definition-v1 slot max must be uint or null",
                ))
            }
        }
        if has_family {
            let fmap = canonical_text_map(
                smap["slot_family"],
                &format!("component-definition-v1.slots.{sname}.slot_family"),
            )?;
            expect_exact_keys(
                &fmap,
                &["key_definition", "key_slot", "prefix"],
                &format!("component-definition-v1.slots.{sname}.slot_family"),
            )?;
            if fmap["prefix"] != &CanonicalValue::Text("cell".into()) {
                return Err(structural(
                    "component-definition-v1 slot_family.prefix must equal \"cell\"",
                ));
            }
            let CanonicalValue::Text(key_slot) = fmap["key_slot"] else {
                return Err(structural(
                    "component-definition-v1 slot_family.key_slot must be text",
                ));
            };
            validate_field_name(key_slot)?;
            validate_definition_key_shape(
                fmap["key_definition"],
                &format!("component-definition-v1.slots.{sname}.slot_family.key_definition"),
            )?;
        }
    }

    let CanonicalValue::Array(commands) = map["commands"] else {
        return Err(structural(
            "component-definition-v1.commands must be an array",
        ));
    };
    for (i, cmd) in commands.iter().enumerate() {
        let cmap = canonical_text_map(cmd, &format!("component-definition-v1.commands[{i}]"))?;
        expect_exact_keys(
            &cmap,
            &["atomic", "name", "runtime_command"],
            &format!("component-definition-v1.commands[{i}]"),
        )?;
        let CanonicalValue::Text(name) = cmap["name"] else {
            return Err(structural(
                "component-definition-v1 command name must be text",
            ));
        };
        validate_field_name(name)?;
        if !matches!(cmap["runtime_command"], CanonicalValue::Text(_)) {
            return Err(structural(
                "component-definition-v1 command runtime_command must be text",
            ));
        }
        if cmap["atomic"] != &CanonicalValue::Bool(true) {
            return Err(structural(
                "component-definition-v1 command atomic must equal true",
            ));
        }
    }

    let CanonicalValue::Array(anchors) = map["anchors"] else {
        return Err(structural(
            "component-definition-v1.anchors must be an array",
        ));
    };
    for anchor in anchors {
        match anchor {
            CanonicalValue::Text(a) if a == "text_point" || a == "text_range" => {}
            _ => {
                return Err(structural(
                    "component-definition-v1 anchor must be text_point or text_range",
                ))
            }
        }
    }

    let CanonicalValue::Array(caps) = map["capabilities"] else {
        return Err(structural(
            "component-definition-v1.capabilities must be an array",
        ));
    };
    if caps.len() > 64 {
        return Err(structural(
            "component-definition-v1.capabilities exceeds 64 entries",
        ));
    }
    let mut seen_def_caps = BTreeSet::new();
    for cap in caps {
        let CanonicalValue::Text(c) = cap else {
            return Err(structural(
                "component-definition-v1 capabilities entries must be text",
            ));
        };
        validate_type_id(c)?;
        if !seen_def_caps.insert(c.as_str()) {
            return Err(structural(
                "component-definition-v1 capabilities entries must be unique",
            ));
        }
    }

    if map["migration_policy"] != &CanonicalValue::Text("explicit_only".into()) {
        return Err(structural(
            "component-definition-v1.migration_policy must equal \"explicit_only\"",
        ));
    }
    if let Some(rp) = map.get("root_placeable") {
        if !matches!(rp, CanonicalValue::Bool(_)) {
            return Err(structural(
                "component-definition-v1.root_placeable must be bool",
            ));
        }
    }
    Ok(())
}

fn coerce_structural<T>(result: Result<T>) -> Result<T> {
    result.map_err(|err| match err {
        CollabError::Codec(message) => CollabError::Structural(message),
        other => other,
    })
}

fn schema_id<T: CborId>(value: CborValue, what: &'static str) -> Result<T> {
    T::from_cbor_as(value, what).map_err(|err| match err {
        CollabError::Codec(message) => CollabError::Structural(message),
        CollabError::InvalidIdLength { expected, actual } => {
            CollabError::Structural(format!("{what} must be {expected} bytes, got {actual}"))
        }
        other => other,
    })
}

fn grammar_error(error: collab_codec::CodecError) -> CollabError {
    match CollabError::from(error) {
        CollabError::Codec(message) => CollabError::Structural(message),
        other => other,
    }
}

fn u32_from_cbor(value: CborValue, what: &'static str) -> Result<u32> {
    let raw = expect_u64(value, what).map_err(grammar_error)?;
    u32::try_from(raw).map_err(|_| CollabError::InvalidRange)
}

fn usize_from_cbor(value: CborValue, what: &'static str) -> Result<usize> {
    let raw = expect_u64(value, what).map_err(grammar_error)?;
    usize::try_from(raw).map_err(|_| CollabError::InvalidRange)
}

fn id_ref_to_cbor(id: ReapplyIdRef) -> CborValue {
    match id {
        ReapplyIdRef::Concrete(bytes) => {
            CborValue::Array(vec![CborValue::Int(0), CborValue::bytes_inline(&bytes)])
        }
        ReapplyIdRef::Created { step_index, slot } => CborValue::Array(vec![
            CborValue::Int(1),
            CborValue::Int(i128::from(step_index)),
            CborValue::Int(i128::from(slot)),
        ]),
    }
}

fn id_ref_from_cbor(value: CborValue) -> Result<ReapplyIdRef> {
    let items = expect_array_min(value, 1, "reapply-id-ref").map_err(grammar_error)?;
    let len = items.len();
    let mut items = items.into_iter();
    let tag = expect_u64(take(&mut items), "reapply-id-ref-tag").map_err(grammar_error)?;
    match (tag, len) {
        (0, 2) => {
            let id = schema_id::<ComponentId>(take(&mut items), "reapply-id16")?;
            Ok(ReapplyIdRef::Concrete(id.0))
        }
        (1, 3) => Ok(ReapplyIdRef::Created {
            step_index: u32_from_cbor(take(&mut items), "reapply-step-index")?,
            slot: u32_from_cbor(take(&mut items), "reapply-slot")?,
        }),
        _ => Err(CollabError::Structural("invalid reapply-id-ref".into())),
    }
}

fn block_ref_to_cbor(block: ReapplyBlockRef) -> CborValue {
    match block {
        ReapplyBlockRef::Start => CborValue::Array(vec![CborValue::Int(0)]),
        ReapplyBlockRef::End => CborValue::Array(vec![CborValue::Int(1)]),
        ReapplyBlockRef::Component(id) => {
            CborValue::Array(vec![CborValue::Int(2), id_ref_to_cbor(id)])
        }
    }
}

fn block_ref_from_cbor(value: CborValue) -> Result<ReapplyBlockRef> {
    let items = expect_array_min(value, 1, "reapply-block-ref").map_err(grammar_error)?;
    let len = items.len();
    let mut items = items.into_iter();
    let tag = expect_u64(take(&mut items), "reapply-block-ref-tag").map_err(grammar_error)?;
    match (tag, len) {
        (0, 1) => Ok(ReapplyBlockRef::Start),
        (1, 1) => Ok(ReapplyBlockRef::End),
        (2, 2) => Ok(ReapplyBlockRef::Component(id_ref_from_cbor(take(
            &mut items,
        ))?)),
        _ => Err(CollabError::Structural("invalid reapply-block-ref".into())),
    }
}

fn placement_target_to_cbor(target: &ReapplyPlacementTarget) -> CborValue {
    match target {
        ReapplyPlacementTarget::ScopeRoot => CborValue::Array(vec![CborValue::Int(0)]),
        ReapplyPlacementTarget::ComponentSlot { parent, slot } => CborValue::Array(vec![
            CborValue::Int(1),
            id_ref_to_cbor(*parent),
            CborValue::Text(slot.clone()),
        ]),
        ReapplyPlacementTarget::CellSlot { parent, key } => CborValue::Array(vec![
            CborValue::Int(2),
            id_ref_to_cbor(*parent),
            CborValue::Text("cell".into()),
            id_ref_to_cbor(*key),
        ]),
    }
}

fn placement_target_from_cbor(value: CborValue) -> Result<ReapplyPlacementTarget> {
    let items = expect_array_min(value, 1, "reapply-placement-target").map_err(grammar_error)?;
    let len = items.len();
    let mut items = items.into_iter();
    let tag =
        expect_u64(take(&mut items), "reapply-placement-target-tag").map_err(grammar_error)?;
    match (tag, len) {
        (0, 1) => Ok(ReapplyPlacementTarget::ScopeRoot),
        (1, 3) => {
            let parent = id_ref_from_cbor(take(&mut items))?;
            let slot = expect_text(take(&mut items), "reapply-slot-name").map_err(grammar_error)?;
            if slot.is_empty() {
                return Err(CollabError::InvalidRange);
            }
            Ok(ReapplyPlacementTarget::ComponentSlot { parent, slot })
        }
        (2, 4) => {
            let parent = id_ref_from_cbor(take(&mut items))?;
            let prefix =
                expect_text(take(&mut items), "reapply-cell-prefix").map_err(grammar_error)?;
            if prefix != "cell" {
                return Err(CollabError::Structural(
                    "reapply cell slot prefix must equal \"cell\"".into(),
                ));
            }
            let key = id_ref_from_cbor(take(&mut items))?;
            Ok(ReapplyPlacementTarget::CellSlot { parent, key })
        }
        _ => Err(CollabError::Structural(
            "invalid reapply-placement-target".into(),
        )),
    }
}

fn field_key_to_cbor(key: &ReapplyFieldKey) -> CborValue {
    match key {
        ReapplyFieldKey::None => CborValue::Array(vec![CborValue::Int(0)]),
        ReapplyFieldKey::Literal(text) => {
            CborValue::Array(vec![CborValue::Int(1), CborValue::Text(text.clone())])
        }
        ReapplyFieldKey::Column(col) => {
            CborValue::Array(vec![CborValue::Int(2), id_ref_to_cbor(*col)])
        }
    }
}

fn field_key_from_cbor(value: CborValue) -> Result<ReapplyFieldKey> {
    let items = expect_array_min(value, 1, "reapply-field-key").map_err(grammar_error)?;
    let len = items.len();
    let mut items = items.into_iter();
    let tag = expect_u64(take(&mut items), "reapply-field-key-tag").map_err(grammar_error)?;
    match (tag, len) {
        (0, 1) => Ok(ReapplyFieldKey::None),
        (1, 2) => Ok(ReapplyFieldKey::Literal(
            expect_text(take(&mut items), "reapply-field-key-text").map_err(grammar_error)?,
        )),
        (2, 2) => Ok(ReapplyFieldKey::Column(id_ref_from_cbor(take(&mut items))?)),
        _ => Err(CollabError::Structural("invalid reapply-field-key".into())),
    }
}

fn text_pos_to_cbor(pos: &ReapplyTextPos) -> CborValue {
    match pos {
        ReapplyTextPos::Scalar(index) => {
            CborValue::Array(vec![CborValue::Int(0), CborValue::Int(*index as i128)])
        }
        ReapplyTextPos::SeedAnchor {
            intra_gap_offset,
            anchor_cbor,
        } => CborValue::Array(vec![
            CborValue::Int(1),
            CborValue::Int(*intra_gap_offset as i128),
            CborValue::Bytes(anchor_cbor.clone()),
        ]),
    }
}

fn text_pos_from_cbor(value: CborValue) -> Result<ReapplyTextPos> {
    let items = expect_array_min(value, 1, "reapply-text-pos").map_err(grammar_error)?;
    let len = items.len();
    let mut items = items.into_iter();
    let tag = expect_u64(take(&mut items), "reapply-text-pos-tag").map_err(grammar_error)?;
    match (tag, len) {
        (0, 2) => Ok(ReapplyTextPos::Scalar(usize_from_cbor(
            take(&mut items),
            "scalar-index",
        )?)),
        (1, 3) => Ok(ReapplyTextPos::SeedAnchor {
            intra_gap_offset: usize_from_cbor(take(&mut items), "intra-gap-offset")?,
            anchor_cbor: expect_bytes(take(&mut items), "anchor-cbor").map_err(grammar_error)?,
        }),
        _ => Err(CollabError::Structural("invalid reapply-text-pos".into())),
    }
}

fn text_span_to_cbor(span: &ReapplyTextSpan) -> CborValue {
    CborValue::Array(vec![
        text_pos_to_cbor(&span.start),
        text_pos_to_cbor(&span.end),
    ])
}

fn text_span_from_cbor(value: CborValue) -> Result<ReapplyTextSpan> {
    let mut items = expect_array(value, 2, "reapply-text-span")
        .map_err(grammar_error)?
        .into_iter();
    Ok(ReapplyTextSpan {
        start: text_pos_from_cbor(take(&mut items))?,
        end: text_pos_from_cbor(take(&mut items))?,
    })
}

fn step_envelope(tag: u64, payload: Vec<CborValue>) -> CborValue {
    CborValue::Array(vec![
        CborValue::Int(i128::from(tag)),
        CborValue::Array(payload),
    ])
}

fn reapply_step_to_cbor(step: &ReapplyStep) -> Result<CborValue> {
    Ok(match step {
        ReapplyStep::InsertText { text, pos, content } => step_envelope(
            STEP_INSERT_TEXT,
            vec![
                id_ref_to_cbor(*text),
                text_pos_to_cbor(pos),
                CborValue::Text(content.clone()),
            ],
        ),
        ReapplyStep::DeleteText { text, span } => step_envelope(
            STEP_DELETE_TEXT,
            vec![id_ref_to_cbor(*text), text_span_to_cbor(span)],
        ),
        ReapplyStep::SetMark {
            text,
            span,
            key,
            value,
            boundary_mode,
        } => step_envelope(
            STEP_SET_MARK,
            vec![
                id_ref_to_cbor(*text),
                text_span_to_cbor(span),
                CborValue::Text(key.clone()),
                canonical_value_to_cbor(value)?,
                CborValue::Int(i128::from(mark_boundary_mode_to_u64(*boundary_mode))),
            ],
        ),
        ReapplyStep::ClearMark {
            text,
            span,
            key,
            boundary_mode,
        } => step_envelope(
            STEP_CLEAR_MARK,
            vec![
                id_ref_to_cbor(*text),
                text_span_to_cbor(span),
                CborValue::Text(key.clone()),
                CborValue::Int(i128::from(mark_boundary_mode_to_u64(*boundary_mode))),
            ],
        ),
        ReapplyStep::CreateComment {
            text,
            span,
            body,
            created_by,
            quoted_context,
        } => step_envelope(
            STEP_CREATE_COMMENT,
            vec![
                id_ref_to_cbor(*text),
                text_span_to_cbor(span),
                CborValue::Text(body.clone()),
                metadata_value_to_cbor(created_by),
                quoted_context
                    .as_ref()
                    .map_or(CborValue::Null, |ctx| CborValue::Text(ctx.clone())),
            ],
        ),
        ReapplyStep::CreateComponent {
            definition,
            initial_fields,
            references,
        } => step_envelope(
            STEP_CREATE_COMPONENT,
            vec![
                pinned_definition_key_to_cbor(definition),
                text_keyed_map_to_cbor(
                    initial_fields
                        .iter()
                        .map(|(name, value)| Ok((name, canonical_value_to_cbor(value)?)))
                        .collect::<Result<Vec<_>>>()?,
                )?,
                text_keyed_map_to_cbor(
                    references
                        .iter()
                        .map(|(name, reference)| {
                            Ok((
                                name,
                                CborValue::Array(vec![
                                    reference.target_scope.to_cbor(),
                                    id_ref_to_cbor(reference.target_component),
                                ]),
                            ))
                        })
                        .collect::<Result<Vec<_>>>()?,
                )?,
            ],
        ),
        ReapplyStep::SetField {
            component,
            field,
            key,
            value,
        } => step_envelope(
            STEP_SET_FIELD,
            vec![
                id_ref_to_cbor(*component),
                CborValue::Text(field.clone()),
                field_key_to_cbor(key),
                mark_value_to_cbor(value)?,
            ],
        ),
        ReapplyStep::AppendRegistryDefinitions { definitions } => step_envelope(
            STEP_APPEND_REGISTRY_DEFINITIONS,
            vec![CborValue::Array(
                definitions
                    .iter()
                    .map(canonical_value_to_cbor)
                    .collect::<Result<Vec<_>>>()?,
            )],
        ),
        ReapplyStep::AttachComponent {
            component,
            target,
            before,
            after,
        } => step_envelope(
            STEP_ATTACH_COMPONENT,
            vec![
                id_ref_to_cbor(*component),
                placement_target_to_cbor(target),
                block_ref_to_cbor(*before),
                block_ref_to_cbor(*after),
            ],
        ),
        ReapplyStep::MoveComponent {
            component,
            target,
            before,
            after,
        } => step_envelope(
            STEP_MOVE_COMPONENT,
            vec![
                id_ref_to_cbor(*component),
                placement_target_to_cbor(target),
                block_ref_to_cbor(*before),
                block_ref_to_cbor(*after),
            ],
        ),
        ReapplyStep::DetachComponent { component } => {
            step_envelope(STEP_DETACH_COMPONENT, vec![id_ref_to_cbor(*component)])
        }
        ReapplyStep::TombstoneComponent { component } => {
            step_envelope(STEP_TOMBSTONE_COMPONENT, vec![id_ref_to_cbor(*component)])
        }
        ReapplyStep::RestoreComponent {
            component,
            target,
            before,
            after,
        } => step_envelope(
            STEP_RESTORE_COMPONENT,
            vec![
                id_ref_to_cbor(*component),
                placement_target_to_cbor(target),
                block_ref_to_cbor(*before),
                block_ref_to_cbor(*after),
            ],
        ),
        ReapplyStep::CreateRootText => step_envelope(STEP_CREATE_ROOT_TEXT, Vec::new()),
        ReapplyStep::InsertInline {
            text,
            pos,
            kind,
            value,
        } => step_envelope(
            STEP_INSERT_INLINE,
            vec![
                id_ref_to_cbor(*text),
                text_pos_to_cbor(pos),
                CborValue::Text(kind.id().to_owned()),
                canonical_value_to_cbor(value)?,
            ],
        ),
        ReapplyStep::AppendComment {
            comment,
            body,
            author,
        } => step_envelope(
            STEP_APPEND_COMMENT,
            vec![
                id_ref_to_cbor(*comment),
                CborValue::Text(body.clone()),
                metadata_value_to_cbor(author),
            ],
        ),
        ReapplyStep::SetCommentStatus { comment, status } => step_envelope(
            STEP_SET_COMMENT_STATUS,
            vec![
                id_ref_to_cbor(*comment),
                CborValue::Int(i128::from(comment_status_to_u64(*status))),
            ],
        ),
    })
}

fn payload_items(
    payload: CborValue,
    len: usize,
    what: &'static str,
) -> Result<std::vec::IntoIter<CborValue>> {
    Ok(expect_array(payload, len, what)
        .map_err(grammar_error)?
        .into_iter())
}

fn reapply_step_from_cbor(value: CborValue) -> Result<ReapplyStep> {
    let mut items = expect_array(value, 2, "reapply-step")
        .map_err(grammar_error)?
        .into_iter();
    let tag = expect_u64(take(&mut items), "reapply-step-tag").map_err(grammar_error)?;
    let payload = take(&mut items);
    match tag {
        STEP_INSERT_TEXT => {
            let mut p = payload_items(payload, 3, "reapply-insert-text")?;
            Ok(ReapplyStep::InsertText {
                text: id_ref_from_cbor(take(&mut p))?,
                pos: text_pos_from_cbor(take(&mut p))?,
                content: expect_text(take(&mut p), "insert-content").map_err(grammar_error)?,
            })
        }
        STEP_DELETE_TEXT => {
            let mut p = payload_items(payload, 2, "reapply-delete-text")?;
            Ok(ReapplyStep::DeleteText {
                text: id_ref_from_cbor(take(&mut p))?,
                span: text_span_from_cbor(take(&mut p))?,
            })
        }
        STEP_SET_MARK => {
            let mut p = payload_items(payload, 5, "reapply-set-mark")?;
            let text = id_ref_from_cbor(take(&mut p))?;
            let span = text_span_from_cbor(take(&mut p))?;
            let key = expect_text(take(&mut p), "mark-key").map_err(grammar_error)?;
            let value = coerce_structural(canonical_value_from_cbor(take(&mut p)))?;
            let boundary_mode = mark_boundary_mode_from_u64(
                expect_u64(take(&mut p), "mark-boundary-mode").map_err(grammar_error)?,
            )
            .map_err(|_| structural("mark-boundary-mode must be 0, 1, or 2"))?;
            Ok(ReapplyStep::SetMark {
                text,
                span,
                key,
                value,
                boundary_mode,
            })
        }
        STEP_CLEAR_MARK => {
            let mut p = payload_items(payload, 4, "reapply-clear-mark")?;
            let text = id_ref_from_cbor(take(&mut p))?;
            let span = text_span_from_cbor(take(&mut p))?;
            let key = expect_text(take(&mut p), "mark-key").map_err(grammar_error)?;
            let boundary_mode = mark_boundary_mode_from_u64(
                expect_u64(take(&mut p), "mark-boundary-mode").map_err(grammar_error)?,
            )
            .map_err(|_| structural("mark-boundary-mode must be 0, 1, or 2"))?;
            Ok(ReapplyStep::ClearMark {
                text,
                span,
                key,
                boundary_mode,
            })
        }
        STEP_CREATE_COMMENT => {
            let mut p = payload_items(payload, 5, "reapply-create-comment")?;
            Ok(ReapplyStep::CreateComment {
                text: id_ref_from_cbor(take(&mut p))?,
                span: text_span_from_cbor(take(&mut p))?,
                body: expect_text(take(&mut p), "comment-body").map_err(grammar_error)?,
                created_by: coerce_structural(metadata_value_from_cbor(take(&mut p)))?,
                quoted_context: match take(&mut p) {
                    CborValue::Null => None,
                    other => Some(expect_text(other, "quoted-context").map_err(grammar_error)?),
                },
            })
        }
        STEP_CREATE_COMPONENT => {
            let mut p = payload_items(payload, 3, "reapply-create-component")?;
            let definition = coerce_structural(pinned_definition_key_from_cbor(take(&mut p)))?;
            let initial_fields =
                coerce_structural(text_keyed_map_from_cbor(take(&mut p), "initial-fields"))?
                    .into_iter()
                    .map(|(name, v)| Ok((name, coerce_structural(canonical_value_from_cbor(v))?)))
                    .collect::<Result<BTreeMap<_, _>>>()?;
            let references =
                coerce_structural(text_keyed_map_from_cbor(take(&mut p), "references"))?
                    .into_iter()
                    .map(|(name, v)| {
                        let mut r = expect_array(v, 2, "reapply-reference")
                            .map_err(grammar_error)?
                            .into_iter();
                        Ok((
                            name,
                            ReapplyReference {
                                target_scope: schema_id::<ScopeId>(take(&mut r), "target-scope")?,
                                target_component: id_ref_from_cbor(take(&mut r))?,
                            },
                        ))
                    })
                    .collect::<Result<BTreeMap<_, _>>>()?;
            Ok(ReapplyStep::CreateComponent {
                definition,
                initial_fields,
                references,
            })
        }
        STEP_SET_FIELD => {
            let mut p = payload_items(payload, 4, "reapply-set-field")?;
            Ok(ReapplyStep::SetField {
                component: id_ref_from_cbor(take(&mut p))?,
                field: expect_text(take(&mut p), "field-name").map_err(grammar_error)?,
                key: field_key_from_cbor(take(&mut p))?,
                value: coerce_structural(mark_value_from_cbor(take(&mut p)))?,
            })
        }
        STEP_APPEND_REGISTRY_DEFINITIONS => {
            let mut p = payload_items(payload, 1, "reapply-append-registry-definitions")?;
            let defs =
                expect_array_min(take(&mut p), 1, "registry-definitions").map_err(grammar_error)?;
            let definitions = defs
                .into_iter()
                .map(|d| coerce_structural(canonical_value_from_cbor(d)))
                .collect::<Result<Vec<_>>>()?;
            for def in &definitions {
                validate_component_definition_v1_shape(def)?;
            }
            Ok(ReapplyStep::AppendRegistryDefinitions { definitions })
        }
        STEP_ATTACH_COMPONENT | STEP_MOVE_COMPONENT | STEP_RESTORE_COMPONENT => {
            let mut p = payload_items(payload, 4, "reapply-placement")?;
            let component = id_ref_from_cbor(take(&mut p))?;
            let target = placement_target_from_cbor(take(&mut p))?;
            let before = block_ref_from_cbor(take(&mut p))?;
            let after = block_ref_from_cbor(take(&mut p))?;
            Ok(match tag {
                STEP_ATTACH_COMPONENT => ReapplyStep::AttachComponent {
                    component,
                    target,
                    before,
                    after,
                },
                STEP_MOVE_COMPONENT => ReapplyStep::MoveComponent {
                    component,
                    target,
                    before,
                    after,
                },
                _ => ReapplyStep::RestoreComponent {
                    component,
                    target,
                    before,
                    after,
                },
            })
        }
        STEP_DETACH_COMPONENT | STEP_TOMBSTONE_COMPONENT => {
            let mut p = payload_items(payload, 1, "reapply-placement")?;
            let component = id_ref_from_cbor(take(&mut p))?;
            Ok(if tag == STEP_DETACH_COMPONENT {
                ReapplyStep::DetachComponent { component }
            } else {
                ReapplyStep::TombstoneComponent { component }
            })
        }
        STEP_CREATE_ROOT_TEXT => {
            payload_items(payload, 0, "reapply-create-root-text")?;
            Ok(ReapplyStep::CreateRootText)
        }
        STEP_INSERT_INLINE => {
            let mut p = payload_items(payload, 4, "reapply-insert-inline")?;
            let text = id_ref_from_cbor(take(&mut p))?;
            let pos = text_pos_from_cbor(take(&mut p))?;
            let kind_id = expect_text(take(&mut p), "inline-kind").map_err(grammar_error)?;
            let value = canonical_value_from_cbor(take(&mut p))?;
            let kind = InlineKind::from_id(&kind_id).ok_or(CollabError::InvalidRange)?;
            Ok(ReapplyStep::InsertInline {
                text,
                pos,
                kind,
                value,
            })
        }
        STEP_APPEND_COMMENT => {
            let mut p = payload_items(payload, 3, "reapply-append-comment")?;
            Ok(ReapplyStep::AppendComment {
                comment: id_ref_from_cbor(take(&mut p))?,
                body: expect_text(take(&mut p), "comment-body").map_err(grammar_error)?,
                author: metadata_value_from_cbor(take(&mut p))?,
            })
        }
        STEP_SET_COMMENT_STATUS => {
            let mut p = payload_items(payload, 2, "reapply-set-comment-status")?;
            Ok(ReapplyStep::SetCommentStatus {
                comment: id_ref_from_cbor(take(&mut p))?,
                status: comment_status_from_u64(
                    expect_u64(take(&mut p), "comment-status").map_err(grammar_error)?,
                )?,
            })
        }
        _ => Err(CollabError::Structural(format!(
            "unknown reapply-step tag {tag}"
        ))),
    }
}

fn skipped_item_to_cbor(item: &ReapplySkippedItem) -> CborValue {
    CborValue::Array(vec![
        CborValue::Int(i128::from(item.source_index)),
        item.operation_index
            .map_or(CborValue::Null, |op| CborValue::Int(i128::from(op))),
        CborValue::Int(i128::from(item.reason.to_u64())),
        CborValue::Text(item.detail.clone()),
    ])
}

fn skipped_item_from_cbor(value: CborValue) -> Result<ReapplySkippedItem> {
    let mut items = expect_array(value, 4, "reapply-skipped-item")
        .map_err(grammar_error)?
        .into_iter();
    let source_index = u32_from_cbor(take(&mut items), "source-index")?;
    let operation_index = match take(&mut items) {
        CborValue::Null => None,
        other => Some(u32_from_cbor(other, "operation-index")?),
    };
    let reason = ReapplySkipReason::from_u64(
        expect_u64(take(&mut items), "reapply-skip-reason").map_err(grammar_error)?,
    )?;
    let detail = expect_text(take(&mut items), "reapply-skip-detail").map_err(grammar_error)?;
    Ok(ReapplySkippedItem {
        source_index,
        operation_index,
        reason,
        detail,
    })
}

#[cfg(test)]
mod checkpoint_restore_tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn checkpoint_restore_extension_and_lineage_coexistence_round_trip_and_fail_closed() {
        let pred = PredecessorLink {
            predecessor_document_id: DocumentId::from_bytes([1; 16]),
            predecessor_scope_id: ScopeId::from_bytes([2; 16]),
            predecessor_state_hash: KernelStateHash::from_bytes([3; 32]),
            predecessor_heads: BTreeSet::from([ChangeId::from_bytes([4; 32])]),
        };
        let restore = CheckpointRestoreExtension {
            checkpoint_id: [0x9a; 16],
            restored_state_hash: KernelStateHash::from_bytes([3; 32]),
        };

        // 1. Standard ADR-0026 lineage extension (`None`) is byte-identical to `encode_lineage_extension`.
        let plain = encode_lineage_extension(&pred);
        let with_none = encode_lineage_extension_with_checkpoint_restore(&pred, None);
        assert_eq!(plain, with_none);
        assert_eq!(
            decode_lineage_extension(&plain).unwrap(),
            Some(pred.clone())
        );
        assert_eq!(decode_checkpoint_restore_extension(&plain).unwrap(), None);

        // 2. Standalone checkpoint-restore extension encodes/decodes canonically.
        let standalone = encode_checkpoint_restore_extension(&restore);
        assert_eq!(
            decode_checkpoint_restore_extension(&standalone).unwrap(),
            Some(restore)
        );

        // 3. Combined successor-seed lineage + nested checkpoint_restore preserves BOTH!
        let combined = encode_lineage_extension_with_checkpoint_restore(&pred, Some(&restore));
        assert_eq!(decode_lineage_extension(&combined).unwrap(), Some(pred));
        assert_eq!(
            decode_checkpoint_restore_extension(&combined).unwrap(),
            Some(restore)
        );

        // 4. Fail closed on wrong kind, missing fields, or wrong byte lengths.
        let bad_len = CanonicalValue::Map(vec![
            (
                CanonicalValue::Text("kind".into()),
                CanonicalValue::Text(CHECKPOINT_RESTORE_EXTENSION_KIND.into()),
            ),
            (
                CanonicalValue::Text("checkpoint_id".into()),
                CanonicalValue::Bytes(vec![0x9a; 15]),
            ),
            (
                CanonicalValue::Text("restored_state_hash".into()),
                CanonicalValue::Bytes(vec![3; 32]),
            ),
        ]);
        assert!(decode_checkpoint_restore_extension(&bad_len).is_err());

        let bad_kind = CanonicalValue::Map(vec![
            (
                CanonicalValue::Text("kind".into()),
                CanonicalValue::Text("arcanine.other.v1".into()),
            ),
            (
                CanonicalValue::Text("checkpoint_id".into()),
                CanonicalValue::Bytes(vec![0x9a; 16]),
            ),
            (
                CanonicalValue::Text("restored_state_hash".into()),
                CanonicalValue::Bytes(vec![3; 32]),
            ),
        ]);
        assert_eq!(
            decode_checkpoint_restore_extension(&bad_kind).unwrap(),
            None
        );

        // Nested invalid checkpoint_restore inside successor-seed fails BOTH decoders!
        let mut forged = match combined {
            CanonicalValue::Map(entries) => entries,
            _ => panic!("expected map"),
        };
        for (k, v) in &mut forged {
            if k == &CanonicalValue::Text("checkpoint_restore".into()) {
                *v = bad_len.clone();
            }
        }
        let forged_val = CanonicalValue::Map(forged);
        assert!(decode_lineage_extension(&forged_val).is_err());
        assert!(decode_checkpoint_restore_extension(&forged_val).is_err());
    }
}
