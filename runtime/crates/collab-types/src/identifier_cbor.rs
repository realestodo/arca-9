//! Shared CBOR codec for the identifier shapes that more than one crate encodes
//! or decodes (RM4.2 item 3).
//!
//! The encoders are byte-identical to the HEAD encoders captured in the tests
//! below. The decoders follow the HEAD `collab-history` precedence and error
//! classes. `collab-text` and `collab-snapshot` keep thin site adapters where
//! their HEAD outcomes differ, and each site is pinned by its own outcome table.
//!
//! Fixed-width identifier decoders that remain hand-written in `collab-history`,
//! `collab-snapshot`, and `collab-ws` are not part of this codec. The
//! `try_from_slice` call sites are listed in the RM4.2 evidence entry, and
//! consolidating them is owned by RM4.5.

use collab_codec::{
    expect_array, expect_array_min, expect_bytes, expect_text, expect_u64, CborValue,
};

use crate::{
    ActorId, AnchorAssociation, AtomId, AtomRef, AuthoringSessionId, BlockRef, ChangeId,
    ChangeSetHash, CollabError, CommentId, ComponentId, ComponentRegistryHash, DocumentId,
    FrontierHash, KernelStateHash, OperationId, PlacementTarget, Result, ScopeId, SnapshotBlobHash,
    TextAnchor, TextId, TransactionId, ViewHash,
};

/// Canonical CBOR form of a fixed-width identifier: a byte string of exactly
/// `LENGTH` bytes. Decoding is strict. A byte string of any other length is
/// `InvalidIdLength`, and any other CBOR major type is a codec shape error that
/// names `SHAPE`.
pub trait CborId: Sized {
    /// Shape name reported by codec errors for this identifier.
    const SHAPE: &'static str;

    /// Encodes the identifier as a CBOR byte string.
    fn to_cbor(&self) -> CborValue;

    /// Decodes the identifier from a CBOR byte string.
    fn from_cbor(value: CborValue) -> Result<Self> {
        Self::from_cbor_as(value, Self::SHAPE)
    }

    /// Decodes the identifier and names `shape` in the codec error of a value that is not a byte
    /// string. A site whose HEAD message names its own field (for example `dependency`) calls this
    /// form, so consolidating the site onto the shared codec does not change its message.
    fn from_cbor_as(value: CborValue, shape: &'static str) -> Result<Self>;
}

macro_rules! cbor_id {
    ($($name:ident => $shape:literal),* $(,)?) => {
        $(
            impl CborId for $name {
                const SHAPE: &'static str = $shape;

                fn to_cbor(&self) -> CborValue {
                    CborValue::bytes_inline(self.as_bytes())
                }

                fn from_cbor_as(value: CborValue, shape: &'static str) -> Result<Self> {
                    let bytes = expect_bytes(value, shape).map_err(CollabError::from)?;
                    $name::try_from_slice(&bytes)
                }
            }
        )*
    };
}

cbor_id! {
    DocumentId => "document-id",
    ScopeId => "scope-id",
    ActorId => "actor-id",
    AuthoringSessionId => "authoring-session-id",
    TransactionId => "transaction-id",
    TextId => "text-id",
    ComponentId => "component-id",
    CommentId => "comment-id",
    ChangeId => "change-id",
    KernelStateHash => "kernel-state-hash",
    ComponentRegistryHash => "registry-hash",
    ViewHash => "view-hash",
    FrontierHash => "frontier-hash",
    SnapshotBlobHash => "snapshot-blob-hash",
    ChangeSetHash => "change-set-hash",
}

/// Takes the next item of an array whose length the caller has already checked.
fn take(items: &mut std::vec::IntoIter<CborValue>) -> CborValue {
    items.next().expect("the caller checked the array length")
}

/// Encodes an operation identity as `[actor, sequence, operation_index]`.
pub fn operation_id_to_cbor(id: &OperationId) -> CborValue {
    CborValue::Array(vec![
        id.actor_id.to_cbor(),
        CborValue::Int(id.actor_sequence as i128),
        CborValue::Int(id.operation_index as i128),
    ])
}

/// Decodes an operation identity. Components are checked in order: the array
/// shape, the actor, the sequence, the index width, then the constructor rule
/// that rejects sequence zero.
pub fn operation_id_from_cbor(value: CborValue) -> Result<OperationId> {
    let mut items = expect_array(value, 3, "operation-id")
        .map_err(CollabError::from)?
        .into_iter();
    let actor_id = ActorId::from_cbor(take(&mut items))?;
    let sequence = expect_u64(take(&mut items), "actor-sequence").map_err(CollabError::from)?;
    let operation_index =
        expect_u64(take(&mut items), "operation-index").map_err(CollabError::from)?;
    OperationId::new(
        actor_id,
        sequence,
        u32::try_from(operation_index).map_err(|_| CollabError::InvalidOperationIndex)?,
    )
}

/// Encodes an atom identity as `[operation_id, scalar_offset]`.
pub fn atom_id_to_cbor(id: &AtomId) -> CborValue {
    CborValue::Array(vec![
        operation_id_to_cbor(&id.run_id),
        CborValue::Int(id.scalar_offset as i128),
    ])
}

/// Decodes an atom identity. The scalar offset is parsed before the run
/// identity, and the 32-bit range check runs last.
pub fn atom_id_from_cbor(value: CborValue) -> Result<AtomId> {
    let mut items = expect_array(value, 2, "atom-id")
        .map_err(CollabError::from)?
        .into_iter();
    let run_value = take(&mut items);
    let scalar_offset = expect_u64(take(&mut items), "scalar-offset").map_err(CollabError::from)?;
    let run_id = operation_id_from_cbor(run_value)?;
    Ok(AtomId {
        run_id,
        scalar_offset: u32::try_from(scalar_offset).map_err(|_| CollabError::InvalidRange)?,
    })
}

/// Encodes an atom reference: `[0]` start, `[1]` end, `[2, atom_id]` an atom.
pub fn atom_ref_to_cbor(atom_ref: &AtomRef) -> CborValue {
    match atom_ref {
        AtomRef::Start => CborValue::Array(vec![CborValue::Int(0)]),
        AtomRef::End => CborValue::Array(vec![CborValue::Int(1)]),
        AtomRef::Atom(atom_id) => {
            CborValue::Array(vec![CborValue::Int(2), atom_id_to_cbor(atom_id)])
        }
    }
}

/// Decodes an atom reference. Any array shape other than the three CDDL forms
/// is `Structural("invalid atom-ref")`, and an empty array is a codec shape error.
pub fn atom_ref_from_cbor(value: CborValue) -> Result<AtomRef> {
    let items = expect_array_min(value, 1, "atom-ref").map_err(CollabError::from)?;
    let len = items.len();
    let mut items = items.into_iter();
    let tag = expect_u64(take(&mut items), "atom-ref-tag").map_err(CollabError::from)?;
    match (tag, len) {
        (0, 1) => Ok(AtomRef::Start),
        (1, 1) => Ok(AtomRef::End),
        (2, 2) => Ok(AtomRef::Atom(atom_id_from_cbor(take(&mut items))?)),
        _ => Err(CollabError::Structural("invalid atom-ref".into())),
    }
}

/// Encodes a block reference: `[0]` start, `[1]` end, `[2, component_id]`.
pub fn block_ref_to_cbor(block_ref: BlockRef) -> CborValue {
    match block_ref {
        BlockRef::Start => CborValue::Array(vec![CborValue::Int(0)]),
        BlockRef::End => CborValue::Array(vec![CborValue::Int(1)]),
        BlockRef::Component(component_id) => {
            CborValue::Array(vec![CborValue::Int(2), component_id.to_cbor()])
        }
    }
}

/// Decodes a block reference with the same shape rules as `atom_ref_from_cbor`.
pub fn block_ref_from_cbor(value: CborValue) -> Result<BlockRef> {
    let items = expect_array_min(value, 1, "block-ref").map_err(CollabError::from)?;
    let len = items.len();
    let mut items = items.into_iter();
    let tag = expect_u64(take(&mut items), "block-ref-tag").map_err(CollabError::from)?;
    match (tag, len) {
        (0, 1) => Ok(BlockRef::Start),
        (1, 1) => Ok(BlockRef::End),
        (2, 2) => Ok(BlockRef::Component(ComponentId::from_cbor(take(
            &mut items,
        ))?)),
        _ => Err(CollabError::Structural("invalid block ref".into())),
    }
}

/// Encodes a placement target: `[0]` for the scope root, `[1, parent, slot]` for a slot.
pub fn placement_target_to_cbor(target: &PlacementTarget) -> CborValue {
    match target {
        PlacementTarget::ScopeRoot => CborValue::Array(vec![CborValue::Int(0)]),
        PlacementTarget::ComponentSlot { parent, slot } => CborValue::Array(vec![
            CborValue::Int(1),
            parent.to_cbor(),
            CborValue::Text(slot.clone()),
        ]),
    }
}

/// Decodes a placement target. The tag and the length decide the form, a slot name must not be
/// empty (`InvalidRange`), and any other shape is a structural refusal.
pub fn placement_target_from_cbor(value: CborValue) -> Result<PlacementTarget> {
    let items = expect_array_min(value, 1, "placement-target").map_err(CollabError::from)?;
    let len = items.len();
    let mut items = items.into_iter();
    let tag = expect_u64(take(&mut items), "placement-target-tag").map_err(CollabError::from)?;
    match (tag, len) {
        (0, 1) => Ok(PlacementTarget::ScopeRoot),
        (1, 3) => {
            let parent = ComponentId::from_cbor_as(take(&mut items), "placement-target-parent")?;
            let slot = expect_text(take(&mut items), "placement-target-slot")
                .map_err(CollabError::from)?;
            if slot.is_empty() {
                return Err(CollabError::InvalidRange);
            }
            Ok(PlacementTarget::ComponentSlot { parent, slot })
        }
        _ => Err(CollabError::Structural("invalid placement target".into())),
    }
}

/// Encodes a text anchor as `[text_id, left, right, association]`.
pub fn text_anchor_to_cbor(anchor: &TextAnchor) -> CborValue {
    CborValue::Array(vec![
        anchor.text_id.to_cbor(),
        atom_ref_to_cbor(&anchor.left),
        atom_ref_to_cbor(&anchor.right),
        CborValue::Int(anchor_association_to_u64(anchor.association) as i128),
    ])
}

/// Decodes a text anchor. The association tag outside 0 and 1 is `InvalidAnchor`.
pub fn text_anchor_from_cbor(value: CborValue) -> Result<TextAnchor> {
    let mut items = expect_array(value, 4, "text-anchor")
        .map_err(CollabError::from)?
        .into_iter();
    let text_id = TextId::from_cbor(take(&mut items))?;
    let left = atom_ref_from_cbor(take(&mut items))?;
    let right = atom_ref_from_cbor(take(&mut items))?;
    let association = anchor_association_from_u64(
        expect_u64(take(&mut items), "anchor-association").map_err(CollabError::from)?,
    )?;
    Ok(TextAnchor {
        text_id,
        left,
        right,
        association,
    })
}

/// Encodes an anchor association as its closed CBOR tag.
pub fn anchor_association_to_u64(value: AnchorAssociation) -> u64 {
    match value {
        AnchorAssociation::BeforeConcurrent => 0,
        AnchorAssociation::AfterConcurrent => 1,
    }
}

/// Decodes an anchor association tag; any value outside the closed set is `InvalidAnchor`.
pub fn anchor_association_from_u64(value: u64) -> Result<AnchorAssociation> {
    match value {
        0 => Ok(AnchorAssociation::BeforeConcurrent),
        1 => Ok(AnchorAssociation::AfterConcurrent),
        _ => Err(CollabError::InvalidAnchor),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use collab_codec::{encode, CborValue};

    include!("../tests/identifier_head_corpus.inc");

    fn rm42_enc_ops() -> (OperationId, OperationId) {
        (
            OperationId::new(ActorId::from_bytes([0x11; 16]), 1, 0).unwrap(),
            OperationId::new(ActorId::from_bytes([0x11; 16]), u64::MAX, u32::MAX).unwrap(),
        )
    }

    fn rm42_enc_atoms() -> (AtomId, AtomId) {
        let (one, max) = rm42_enc_ops();
        (
            AtomId {
                run_id: one,
                scalar_offset: 0,
            },
            AtomId {
                run_id: max,
                scalar_offset: u32::MAX,
            },
        )
    }

    fn rm42_enc_anchor(association: AnchorAssociation) -> TextAnchor {
        let (one, _) = rm42_enc_ops();
        TextAnchor {
            text_id: TextId::from_bytes([0x33; 16]),
            left: AtomRef::Atom(AtomId {
                run_id: one,
                scalar_offset: 0,
            }),
            right: AtomRef::End,
            association,
        }
    }

    fn hex(value: &CborValue) -> String {
        encode(value)
            .unwrap()
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect()
    }

    /// Outcomes captured from HEAD (ea5f80a) by the HL decoders for every corpus case.
    const HEAD_HL_OUTCOMES: &[(&str, &str, &str)] = &[
        (
            "op",
            "int",
            r#"Err(Codec("invalid CBOR shape: operation-id"))"#,
        ),
        (
            "atomid",
            "int",
            r#"Err(Codec("invalid CBOR shape: atom-id"))"#,
        ),
        (
            "atomref",
            "int",
            r#"Err(Codec("invalid CBOR shape: atom-ref"))"#,
        ),
        (
            "blockref",
            "int",
            r#"Err(Codec("invalid CBOR shape: block-ref"))"#,
        ),
        (
            "anchor",
            "int",
            r#"Err(Codec("invalid CBOR shape: text-anchor"))"#,
        ),
        ("assoc", "int", r#"Ok(AfterConcurrent)"#),
        (
            "op",
            "int-zero",
            r#"Err(Codec("invalid CBOR shape: operation-id"))"#,
        ),
        (
            "atomid",
            "int-zero",
            r#"Err(Codec("invalid CBOR shape: atom-id"))"#,
        ),
        (
            "atomref",
            "int-zero",
            r#"Err(Codec("invalid CBOR shape: atom-ref"))"#,
        ),
        (
            "blockref",
            "int-zero",
            r#"Err(Codec("invalid CBOR shape: block-ref"))"#,
        ),
        (
            "anchor",
            "int-zero",
            r#"Err(Codec("invalid CBOR shape: text-anchor"))"#,
        ),
        ("assoc", "int-zero", r#"Ok(BeforeConcurrent)"#),
        (
            "op",
            "int-two",
            r#"Err(Codec("invalid CBOR shape: operation-id"))"#,
        ),
        (
            "atomid",
            "int-two",
            r#"Err(Codec("invalid CBOR shape: atom-id"))"#,
        ),
        (
            "atomref",
            "int-two",
            r#"Err(Codec("invalid CBOR shape: atom-ref"))"#,
        ),
        (
            "blockref",
            "int-two",
            r#"Err(Codec("invalid CBOR shape: block-ref"))"#,
        ),
        (
            "anchor",
            "int-two",
            r#"Err(Codec("invalid CBOR shape: text-anchor"))"#,
        ),
        ("assoc", "int-two", r#"Err(InvalidAnchor)"#),
        (
            "op",
            "int-negative",
            r#"Err(Codec("invalid CBOR shape: operation-id"))"#,
        ),
        (
            "atomid",
            "int-negative",
            r#"Err(Codec("invalid CBOR shape: atom-id"))"#,
        ),
        (
            "atomref",
            "int-negative",
            r#"Err(Codec("invalid CBOR shape: atom-ref"))"#,
        ),
        (
            "blockref",
            "int-negative",
            r#"Err(Codec("invalid CBOR shape: block-ref"))"#,
        ),
        (
            "anchor",
            "int-negative",
            r#"Err(Codec("invalid CBOR shape: text-anchor"))"#,
        ),
        (
            "assoc",
            "int-negative",
            r#"Err(Codec("invalid CBOR shape: anchor-association"))"#,
        ),
        (
            "op",
            "int-u64-max",
            r#"Err(Codec("invalid CBOR shape: operation-id"))"#,
        ),
        (
            "atomid",
            "int-u64-max",
            r#"Err(Codec("invalid CBOR shape: atom-id"))"#,
        ),
        (
            "atomref",
            "int-u64-max",
            r#"Err(Codec("invalid CBOR shape: atom-ref"))"#,
        ),
        (
            "blockref",
            "int-u64-max",
            r#"Err(Codec("invalid CBOR shape: block-ref"))"#,
        ),
        (
            "anchor",
            "int-u64-max",
            r#"Err(Codec("invalid CBOR shape: text-anchor"))"#,
        ),
        ("assoc", "int-u64-max", r#"Err(InvalidAnchor)"#),
        (
            "op",
            "text",
            r#"Err(Codec("invalid CBOR shape: operation-id"))"#,
        ),
        (
            "atomid",
            "text",
            r#"Err(Codec("invalid CBOR shape: atom-id"))"#,
        ),
        (
            "atomref",
            "text",
            r#"Err(Codec("invalid CBOR shape: atom-ref"))"#,
        ),
        (
            "blockref",
            "text",
            r#"Err(Codec("invalid CBOR shape: block-ref"))"#,
        ),
        (
            "anchor",
            "text",
            r#"Err(Codec("invalid CBOR shape: text-anchor"))"#,
        ),
        (
            "assoc",
            "text",
            r#"Err(Codec("invalid CBOR shape: anchor-association"))"#,
        ),
        (
            "op",
            "empty",
            r#"Err(Codec("invalid CBOR shape: operation-id"))"#,
        ),
        (
            "atomid",
            "empty",
            r#"Err(Codec("invalid CBOR shape: atom-id"))"#,
        ),
        (
            "atomref",
            "empty",
            r#"Err(Codec("invalid CBOR shape: atom-ref"))"#,
        ),
        (
            "blockref",
            "empty",
            r#"Err(Codec("invalid CBOR shape: block-ref"))"#,
        ),
        (
            "anchor",
            "empty",
            r#"Err(Codec("invalid CBOR shape: text-anchor"))"#,
        ),
        (
            "assoc",
            "empty",
            r#"Err(Codec("invalid CBOR shape: anchor-association"))"#,
        ),
        (
            "op",
            "ref-start",
            r#"Err(Codec("invalid CBOR shape: operation-id"))"#,
        ),
        (
            "atomid",
            "ref-start",
            r#"Err(Codec("invalid CBOR shape: atom-id"))"#,
        ),
        ("atomref", "ref-start", r#"Ok(Start)"#),
        ("blockref", "ref-start", r#"Ok(Start)"#),
        (
            "anchor",
            "ref-start",
            r#"Err(Codec("invalid CBOR shape: text-anchor"))"#,
        ),
        (
            "assoc",
            "ref-start",
            r#"Err(Codec("invalid CBOR shape: anchor-association"))"#,
        ),
        (
            "op",
            "ref-end",
            r#"Err(Codec("invalid CBOR shape: operation-id"))"#,
        ),
        (
            "atomid",
            "ref-end",
            r#"Err(Codec("invalid CBOR shape: atom-id"))"#,
        ),
        ("atomref", "ref-end", r#"Ok(End)"#),
        ("blockref", "ref-end", r#"Ok(End)"#),
        (
            "anchor",
            "ref-end",
            r#"Err(Codec("invalid CBOR shape: text-anchor"))"#,
        ),
        (
            "assoc",
            "ref-end",
            r#"Err(Codec("invalid CBOR shape: anchor-association"))"#,
        ),
        (
            "op",
            "ref-start-extra",
            r#"Err(Codec("invalid CBOR shape: operation-id"))"#,
        ),
        (
            "atomid",
            "ref-start-extra",
            r#"Err(Codec("invalid CBOR shape: operation-id"))"#,
        ),
        (
            "atomref",
            "ref-start-extra",
            r#"Err(Structural("invalid atom-ref"))"#,
        ),
        (
            "blockref",
            "ref-start-extra",
            r#"Err(Structural("invalid block ref"))"#,
        ),
        (
            "anchor",
            "ref-start-extra",
            r#"Err(Codec("invalid CBOR shape: text-anchor"))"#,
        ),
        (
            "assoc",
            "ref-start-extra",
            r#"Err(Codec("invalid CBOR shape: anchor-association"))"#,
        ),
        (
            "op",
            "ref-tag2-only",
            r#"Err(Codec("invalid CBOR shape: operation-id"))"#,
        ),
        (
            "atomid",
            "ref-tag2-only",
            r#"Err(Codec("invalid CBOR shape: atom-id"))"#,
        ),
        (
            "atomref",
            "ref-tag2-only",
            r#"Err(Structural("invalid atom-ref"))"#,
        ),
        (
            "blockref",
            "ref-tag2-only",
            r#"Err(Structural("invalid block ref"))"#,
        ),
        (
            "anchor",
            "ref-tag2-only",
            r#"Err(Codec("invalid CBOR shape: text-anchor"))"#,
        ),
        (
            "assoc",
            "ref-tag2-only",
            r#"Err(Codec("invalid CBOR shape: anchor-association"))"#,
        ),
        (
            "op",
            "ref-tag2-valid",
            r#"Err(Codec("invalid CBOR shape: operation-id"))"#,
        ),
        (
            "atomid",
            "ref-tag2-valid",
            r#"Err(Codec("invalid CBOR shape: scalar-offset"))"#,
        ),
        (
            "atomref",
            "ref-tag2-valid",
            r#"Ok(Atom(AtomId { run_id: OperationId { actor_id: ActorId(11111111111111111111111111111111), actor_sequence: 3, operation_index: 1 }, scalar_offset: 4 }))"#,
        ),
        (
            "blockref",
            "ref-tag2-valid",
            r#"Err(Codec("invalid CBOR shape: component-id"))"#,
        ),
        (
            "anchor",
            "ref-tag2-valid",
            r#"Err(Codec("invalid CBOR shape: text-anchor"))"#,
        ),
        (
            "assoc",
            "ref-tag2-valid",
            r#"Err(Codec("invalid CBOR shape: anchor-association"))"#,
        ),
        (
            "op",
            "ref-tag2-three",
            r#"Err(Codec("invalid CBOR shape: actor-id"))"#,
        ),
        (
            "atomid",
            "ref-tag2-three",
            r#"Err(Codec("invalid CBOR shape: atom-id"))"#,
        ),
        (
            "atomref",
            "ref-tag2-three",
            r#"Err(Structural("invalid atom-ref"))"#,
        ),
        (
            "blockref",
            "ref-tag2-three",
            r#"Err(Structural("invalid block ref"))"#,
        ),
        (
            "anchor",
            "ref-tag2-three",
            r#"Err(Codec("invalid CBOR shape: text-anchor"))"#,
        ),
        (
            "assoc",
            "ref-tag2-three",
            r#"Err(Codec("invalid CBOR shape: anchor-association"))"#,
        ),
        (
            "op",
            "ref-tag2-four",
            r#"Err(Codec("invalid CBOR shape: operation-id"))"#,
        ),
        (
            "atomid",
            "ref-tag2-four",
            r#"Err(Codec("invalid CBOR shape: atom-id"))"#,
        ),
        (
            "atomref",
            "ref-tag2-four",
            r#"Err(Structural("invalid atom-ref"))"#,
        ),
        (
            "blockref",
            "ref-tag2-four",
            r#"Err(Structural("invalid block ref"))"#,
        ),
        (
            "anchor",
            "ref-tag2-four",
            r#"Err(Codec("invalid CBOR shape: text-id"))"#,
        ),
        (
            "assoc",
            "ref-tag2-four",
            r#"Err(Codec("invalid CBOR shape: anchor-association"))"#,
        ),
        (
            "op",
            "ref-unknown-tag",
            r#"Err(Codec("invalid CBOR shape: operation-id"))"#,
        ),
        (
            "atomid",
            "ref-unknown-tag",
            r#"Err(Codec("invalid CBOR shape: atom-id"))"#,
        ),
        (
            "atomref",
            "ref-unknown-tag",
            r#"Err(Structural("invalid atom-ref"))"#,
        ),
        (
            "blockref",
            "ref-unknown-tag",
            r#"Err(Structural("invalid block ref"))"#,
        ),
        (
            "anchor",
            "ref-unknown-tag",
            r#"Err(Codec("invalid CBOR shape: text-anchor"))"#,
        ),
        (
            "assoc",
            "ref-unknown-tag",
            r#"Err(Codec("invalid CBOR shape: anchor-association"))"#,
        ),
        (
            "op",
            "ref-text-tag",
            r#"Err(Codec("invalid CBOR shape: operation-id"))"#,
        ),
        (
            "atomid",
            "ref-text-tag",
            r#"Err(Codec("invalid CBOR shape: atom-id"))"#,
        ),
        (
            "atomref",
            "ref-text-tag",
            r#"Err(Codec("invalid CBOR shape: atom-ref-tag"))"#,
        ),
        (
            "blockref",
            "ref-text-tag",
            r#"Err(Codec("invalid CBOR shape: block-ref-tag"))"#,
        ),
        (
            "anchor",
            "ref-text-tag",
            r#"Err(Codec("invalid CBOR shape: text-anchor"))"#,
        ),
        (
            "assoc",
            "ref-text-tag",
            r#"Err(Codec("invalid CBOR shape: anchor-association"))"#,
        ),
        (
            "op",
            "ref-tag2-atom-int",
            r#"Err(Codec("invalid CBOR shape: operation-id"))"#,
        ),
        (
            "atomid",
            "ref-tag2-atom-int",
            r#"Err(Codec("invalid CBOR shape: operation-id"))"#,
        ),
        (
            "atomref",
            "ref-tag2-atom-int",
            r#"Err(Codec("invalid CBOR shape: atom-id"))"#,
        ),
        (
            "blockref",
            "ref-tag2-atom-int",
            r#"Err(Codec("invalid CBOR shape: component-id"))"#,
        ),
        (
            "anchor",
            "ref-tag2-atom-int",
            r#"Err(Codec("invalid CBOR shape: text-anchor"))"#,
        ),
        (
            "assoc",
            "ref-tag2-atom-int",
            r#"Err(Codec("invalid CBOR shape: anchor-association"))"#,
        ),
        (
            "op",
            "ref-tag2-atom-offset-overflow",
            r#"Err(Codec("invalid CBOR shape: operation-id"))"#,
        ),
        (
            "atomid",
            "ref-tag2-atom-offset-overflow",
            r#"Err(Codec("invalid CBOR shape: scalar-offset"))"#,
        ),
        (
            "atomref",
            "ref-tag2-atom-offset-overflow",
            r#"Err(InvalidRange)"#,
        ),
        (
            "blockref",
            "ref-tag2-atom-offset-overflow",
            r#"Err(Codec("invalid CBOR shape: component-id"))"#,
        ),
        (
            "anchor",
            "ref-tag2-atom-offset-overflow",
            r#"Err(Codec("invalid CBOR shape: text-anchor"))"#,
        ),
        (
            "assoc",
            "ref-tag2-atom-offset-overflow",
            r#"Err(Codec("invalid CBOR shape: anchor-association"))"#,
        ),
        (
            "op",
            "ref-tag2-atom-max",
            r#"Err(Codec("invalid CBOR shape: operation-id"))"#,
        ),
        (
            "atomid",
            "ref-tag2-atom-max",
            r#"Err(Codec("invalid CBOR shape: scalar-offset"))"#,
        ),
        (
            "atomref",
            "ref-tag2-atom-max",
            r#"Ok(Atom(AtomId { run_id: OperationId { actor_id: ActorId(11111111111111111111111111111111), actor_sequence: 3, operation_index: 1 }, scalar_offset: 4294967295 }))"#,
        ),
        (
            "blockref",
            "ref-tag2-atom-max",
            r#"Err(Codec("invalid CBOR shape: component-id"))"#,
        ),
        (
            "anchor",
            "ref-tag2-atom-max",
            r#"Err(Codec("invalid CBOR shape: text-anchor"))"#,
        ),
        (
            "assoc",
            "ref-tag2-atom-max",
            r#"Err(Codec("invalid CBOR shape: anchor-association"))"#,
        ),
        (
            "op",
            "ref-tag2-atom-both-bad",
            r#"Err(Codec("invalid CBOR shape: operation-id"))"#,
        ),
        (
            "atomid",
            "ref-tag2-atom-both-bad",
            r#"Err(Codec("invalid CBOR shape: scalar-offset"))"#,
        ),
        (
            "atomref",
            "ref-tag2-atom-both-bad",
            r#"Err(InvalidIdLength { expected: 16, actual: 15 })"#,
        ),
        (
            "blockref",
            "ref-tag2-atom-both-bad",
            r#"Err(Codec("invalid CBOR shape: component-id"))"#,
        ),
        (
            "anchor",
            "ref-tag2-atom-both-bad",
            r#"Err(Codec("invalid CBOR shape: text-anchor"))"#,
        ),
        (
            "assoc",
            "ref-tag2-atom-both-bad",
            r#"Err(Codec("invalid CBOR shape: anchor-association"))"#,
        ),
        (
            "op",
            "ref-tag2-atom-run-bad-len",
            r#"Err(Codec("invalid CBOR shape: operation-id"))"#,
        ),
        (
            "atomid",
            "ref-tag2-atom-run-bad-len",
            r#"Err(Codec("invalid CBOR shape: scalar-offset"))"#,
        ),
        (
            "atomref",
            "ref-tag2-atom-run-bad-len",
            r#"Err(Codec("invalid CBOR shape: atom-id"))"#,
        ),
        (
            "blockref",
            "ref-tag2-atom-run-bad-len",
            r#"Err(Codec("invalid CBOR shape: component-id"))"#,
        ),
        (
            "anchor",
            "ref-tag2-atom-run-bad-len",
            r#"Err(Codec("invalid CBOR shape: text-anchor"))"#,
        ),
        (
            "assoc",
            "ref-tag2-atom-run-bad-len",
            r#"Err(Codec("invalid CBOR shape: anchor-association"))"#,
        ),
        (
            "op",
            "atom-valid",
            r#"Err(Codec("invalid CBOR shape: operation-id"))"#,
        ),
        (
            "atomid",
            "atom-valid",
            r#"Ok(AtomId { run_id: OperationId { actor_id: ActorId(11111111111111111111111111111111), actor_sequence: 3, operation_index: 1 }, scalar_offset: 4 })"#,
        ),
        (
            "atomref",
            "atom-valid",
            r#"Err(Codec("invalid CBOR shape: atom-ref-tag"))"#,
        ),
        (
            "blockref",
            "atom-valid",
            r#"Err(Codec("invalid CBOR shape: block-ref-tag"))"#,
        ),
        (
            "anchor",
            "atom-valid",
            r#"Err(Codec("invalid CBOR shape: text-anchor"))"#,
        ),
        (
            "assoc",
            "atom-valid",
            r#"Err(Codec("invalid CBOR shape: anchor-association"))"#,
        ),
        (
            "op",
            "atom-scalar-max",
            r#"Err(Codec("invalid CBOR shape: operation-id"))"#,
        ),
        (
            "atomid",
            "atom-scalar-max",
            r#"Ok(AtomId { run_id: OperationId { actor_id: ActorId(11111111111111111111111111111111), actor_sequence: 3, operation_index: 1 }, scalar_offset: 4294967295 })"#,
        ),
        (
            "atomref",
            "atom-scalar-max",
            r#"Err(Codec("invalid CBOR shape: atom-ref-tag"))"#,
        ),
        (
            "blockref",
            "atom-scalar-max",
            r#"Err(Codec("invalid CBOR shape: block-ref-tag"))"#,
        ),
        (
            "anchor",
            "atom-scalar-max",
            r#"Err(Codec("invalid CBOR shape: text-anchor"))"#,
        ),
        (
            "assoc",
            "atom-scalar-max",
            r#"Err(Codec("invalid CBOR shape: anchor-association"))"#,
        ),
        (
            "op",
            "atom-empty",
            r#"Err(Codec("invalid CBOR shape: operation-id"))"#,
        ),
        (
            "atomid",
            "atom-empty",
            r#"Err(Codec("invalid CBOR shape: atom-id"))"#,
        ),
        (
            "atomref",
            "atom-empty",
            r#"Err(Codec("invalid CBOR shape: atom-ref"))"#,
        ),
        (
            "blockref",
            "atom-empty",
            r#"Err(Codec("invalid CBOR shape: block-ref"))"#,
        ),
        (
            "anchor",
            "atom-empty",
            r#"Err(Codec("invalid CBOR shape: text-anchor"))"#,
        ),
        (
            "assoc",
            "atom-empty",
            r#"Err(Codec("invalid CBOR shape: anchor-association"))"#,
        ),
        (
            "op",
            "atom-one",
            r#"Err(Codec("invalid CBOR shape: operation-id"))"#,
        ),
        (
            "atomid",
            "atom-one",
            r#"Err(Codec("invalid CBOR shape: atom-id"))"#,
        ),
        (
            "atomref",
            "atom-one",
            r#"Err(Codec("invalid CBOR shape: atom-ref-tag"))"#,
        ),
        (
            "blockref",
            "atom-one",
            r#"Err(Codec("invalid CBOR shape: block-ref-tag"))"#,
        ),
        (
            "anchor",
            "atom-one",
            r#"Err(Codec("invalid CBOR shape: text-anchor"))"#,
        ),
        (
            "assoc",
            "atom-one",
            r#"Err(Codec("invalid CBOR shape: anchor-association"))"#,
        ),
        (
            "op",
            "atom-three",
            r#"Err(Codec("invalid CBOR shape: actor-id"))"#,
        ),
        (
            "atomid",
            "atom-three",
            r#"Err(Codec("invalid CBOR shape: atom-id"))"#,
        ),
        (
            "atomref",
            "atom-three",
            r#"Err(Codec("invalid CBOR shape: atom-ref-tag"))"#,
        ),
        (
            "blockref",
            "atom-three",
            r#"Err(Codec("invalid CBOR shape: block-ref-tag"))"#,
        ),
        (
            "anchor",
            "atom-three",
            r#"Err(Codec("invalid CBOR shape: text-anchor"))"#,
        ),
        (
            "assoc",
            "atom-three",
            r#"Err(Codec("invalid CBOR shape: anchor-association"))"#,
        ),
        (
            "op",
            "atom-scalar-overflow",
            r#"Err(Codec("invalid CBOR shape: operation-id"))"#,
        ),
        ("atomid", "atom-scalar-overflow", r#"Err(InvalidRange)"#),
        (
            "atomref",
            "atom-scalar-overflow",
            r#"Err(Codec("invalid CBOR shape: atom-ref-tag"))"#,
        ),
        (
            "blockref",
            "atom-scalar-overflow",
            r#"Err(Codec("invalid CBOR shape: block-ref-tag"))"#,
        ),
        (
            "anchor",
            "atom-scalar-overflow",
            r#"Err(Codec("invalid CBOR shape: text-anchor"))"#,
        ),
        (
            "assoc",
            "atom-scalar-overflow",
            r#"Err(Codec("invalid CBOR shape: anchor-association"))"#,
        ),
        (
            "op",
            "atom-scalar-negative",
            r#"Err(Codec("invalid CBOR shape: operation-id"))"#,
        ),
        (
            "atomid",
            "atom-scalar-negative",
            r#"Err(Codec("invalid CBOR shape: scalar-offset"))"#,
        ),
        (
            "atomref",
            "atom-scalar-negative",
            r#"Err(Codec("invalid CBOR shape: atom-ref-tag"))"#,
        ),
        (
            "blockref",
            "atom-scalar-negative",
            r#"Err(Codec("invalid CBOR shape: block-ref-tag"))"#,
        ),
        (
            "anchor",
            "atom-scalar-negative",
            r#"Err(Codec("invalid CBOR shape: text-anchor"))"#,
        ),
        (
            "assoc",
            "atom-scalar-negative",
            r#"Err(Codec("invalid CBOR shape: anchor-association"))"#,
        ),
        (
            "op",
            "atom-run-int",
            r#"Err(Codec("invalid CBOR shape: operation-id"))"#,
        ),
        (
            "atomid",
            "atom-run-int",
            r#"Err(Codec("invalid CBOR shape: operation-id"))"#,
        ),
        (
            "atomref",
            "atom-run-int",
            r#"Err(Structural("invalid atom-ref"))"#,
        ),
        (
            "blockref",
            "atom-run-int",
            r#"Err(Structural("invalid block ref"))"#,
        ),
        (
            "anchor",
            "atom-run-int",
            r#"Err(Codec("invalid CBOR shape: text-anchor"))"#,
        ),
        (
            "assoc",
            "atom-run-int",
            r#"Err(Codec("invalid CBOR shape: anchor-association"))"#,
        ),
        (
            "op",
            "atom-run-short-actor",
            r#"Err(Codec("invalid CBOR shape: operation-id"))"#,
        ),
        (
            "atomid",
            "atom-run-short-actor",
            r#"Err(InvalidIdLength { expected: 16, actual: 15 })"#,
        ),
        (
            "atomref",
            "atom-run-short-actor",
            r#"Err(Codec("invalid CBOR shape: atom-ref-tag"))"#,
        ),
        (
            "blockref",
            "atom-run-short-actor",
            r#"Err(Codec("invalid CBOR shape: block-ref-tag"))"#,
        ),
        (
            "anchor",
            "atom-run-short-actor",
            r#"Err(Codec("invalid CBOR shape: text-anchor"))"#,
        ),
        (
            "assoc",
            "atom-run-short-actor",
            r#"Err(Codec("invalid CBOR shape: anchor-association"))"#,
        ),
        (
            "op",
            "atom-both-bad",
            r#"Err(Codec("invalid CBOR shape: operation-id"))"#,
        ),
        (
            "atomid",
            "atom-both-bad",
            r#"Err(InvalidIdLength { expected: 16, actual: 15 })"#,
        ),
        (
            "atomref",
            "atom-both-bad",
            r#"Err(Codec("invalid CBOR shape: atom-ref-tag"))"#,
        ),
        (
            "blockref",
            "atom-both-bad",
            r#"Err(Codec("invalid CBOR shape: block-ref-tag"))"#,
        ),
        (
            "anchor",
            "atom-both-bad",
            r#"Err(Codec("invalid CBOR shape: text-anchor"))"#,
        ),
        (
            "assoc",
            "atom-both-bad",
            r#"Err(Codec("invalid CBOR shape: anchor-association"))"#,
        ),
        (
            "op",
            "op-valid",
            r#"Ok(OperationId { actor_id: ActorId(11111111111111111111111111111111), actor_sequence: 3, operation_index: 1 })"#,
        ),
        (
            "atomid",
            "op-valid",
            r#"Err(Codec("invalid CBOR shape: atom-id"))"#,
        ),
        (
            "atomref",
            "op-valid",
            r#"Err(Codec("invalid CBOR shape: atom-ref-tag"))"#,
        ),
        (
            "blockref",
            "op-valid",
            r#"Err(Codec("invalid CBOR shape: block-ref-tag"))"#,
        ),
        (
            "anchor",
            "op-valid",
            r#"Err(Codec("invalid CBOR shape: text-anchor"))"#,
        ),
        (
            "assoc",
            "op-valid",
            r#"Err(Codec("invalid CBOR shape: anchor-association"))"#,
        ),
        (
            "op",
            "op-empty",
            r#"Err(Codec("invalid CBOR shape: operation-id"))"#,
        ),
        (
            "atomid",
            "op-empty",
            r#"Err(Codec("invalid CBOR shape: atom-id"))"#,
        ),
        (
            "atomref",
            "op-empty",
            r#"Err(Codec("invalid CBOR shape: atom-ref"))"#,
        ),
        (
            "blockref",
            "op-empty",
            r#"Err(Codec("invalid CBOR shape: block-ref"))"#,
        ),
        (
            "anchor",
            "op-empty",
            r#"Err(Codec("invalid CBOR shape: text-anchor"))"#,
        ),
        (
            "assoc",
            "op-empty",
            r#"Err(Codec("invalid CBOR shape: anchor-association"))"#,
        ),
        (
            "op",
            "op-two",
            r#"Err(Codec("invalid CBOR shape: operation-id"))"#,
        ),
        (
            "atomid",
            "op-two",
            r#"Err(Codec("invalid CBOR shape: operation-id"))"#,
        ),
        (
            "atomref",
            "op-two",
            r#"Err(Codec("invalid CBOR shape: atom-ref-tag"))"#,
        ),
        (
            "blockref",
            "op-two",
            r#"Err(Codec("invalid CBOR shape: block-ref-tag"))"#,
        ),
        (
            "anchor",
            "op-two",
            r#"Err(Codec("invalid CBOR shape: text-anchor"))"#,
        ),
        (
            "assoc",
            "op-two",
            r#"Err(Codec("invalid CBOR shape: anchor-association"))"#,
        ),
        (
            "op",
            "op-four",
            r#"Err(Codec("invalid CBOR shape: operation-id"))"#,
        ),
        (
            "atomid",
            "op-four",
            r#"Err(Codec("invalid CBOR shape: atom-id"))"#,
        ),
        (
            "atomref",
            "op-four",
            r#"Err(Codec("invalid CBOR shape: atom-ref-tag"))"#,
        ),
        (
            "blockref",
            "op-four",
            r#"Err(Codec("invalid CBOR shape: block-ref-tag"))"#,
        ),
        (
            "anchor",
            "op-four",
            r#"Err(Codec("invalid CBOR shape: atom-ref"))"#,
        ),
        (
            "assoc",
            "op-four",
            r#"Err(Codec("invalid CBOR shape: anchor-association"))"#,
        ),
        ("op", "op-seq-zero", r#"Err(InvalidActorSequence)"#),
        (
            "atomid",
            "op-seq-zero",
            r#"Err(Codec("invalid CBOR shape: atom-id"))"#,
        ),
        (
            "atomref",
            "op-seq-zero",
            r#"Err(Codec("invalid CBOR shape: atom-ref-tag"))"#,
        ),
        (
            "blockref",
            "op-seq-zero",
            r#"Err(Codec("invalid CBOR shape: block-ref-tag"))"#,
        ),
        (
            "anchor",
            "op-seq-zero",
            r#"Err(Codec("invalid CBOR shape: text-anchor"))"#,
        ),
        (
            "assoc",
            "op-seq-zero",
            r#"Err(Codec("invalid CBOR shape: anchor-association"))"#,
        ),
        ("op", "op-index-overflow", r#"Err(InvalidOperationIndex)"#),
        (
            "atomid",
            "op-index-overflow",
            r#"Err(Codec("invalid CBOR shape: atom-id"))"#,
        ),
        (
            "atomref",
            "op-index-overflow",
            r#"Err(Codec("invalid CBOR shape: atom-ref-tag"))"#,
        ),
        (
            "blockref",
            "op-index-overflow",
            r#"Err(Codec("invalid CBOR shape: block-ref-tag"))"#,
        ),
        (
            "anchor",
            "op-index-overflow",
            r#"Err(Codec("invalid CBOR shape: text-anchor"))"#,
        ),
        (
            "assoc",
            "op-index-overflow",
            r#"Err(Codec("invalid CBOR shape: anchor-association"))"#,
        ),
        (
            "op",
            "op-actor-15",
            r#"Err(InvalidIdLength { expected: 16, actual: 15 })"#,
        ),
        (
            "atomid",
            "op-actor-15",
            r#"Err(Codec("invalid CBOR shape: atom-id"))"#,
        ),
        (
            "atomref",
            "op-actor-15",
            r#"Err(Codec("invalid CBOR shape: atom-ref-tag"))"#,
        ),
        (
            "blockref",
            "op-actor-15",
            r#"Err(Codec("invalid CBOR shape: block-ref-tag"))"#,
        ),
        (
            "anchor",
            "op-actor-15",
            r#"Err(Codec("invalid CBOR shape: text-anchor"))"#,
        ),
        (
            "assoc",
            "op-actor-15",
            r#"Err(Codec("invalid CBOR shape: anchor-association"))"#,
        ),
        (
            "op",
            "op-actor-int",
            r#"Err(Codec("invalid CBOR shape: actor-id"))"#,
        ),
        (
            "atomid",
            "op-actor-int",
            r#"Err(Codec("invalid CBOR shape: atom-id"))"#,
        ),
        (
            "atomref",
            "op-actor-int",
            r#"Err(Structural("invalid atom-ref"))"#,
        ),
        (
            "blockref",
            "op-actor-int",
            r#"Err(Structural("invalid block ref"))"#,
        ),
        (
            "anchor",
            "op-actor-int",
            r#"Err(Codec("invalid CBOR shape: text-anchor"))"#,
        ),
        (
            "assoc",
            "op-actor-int",
            r#"Err(Codec("invalid CBOR shape: anchor-association"))"#,
        ),
        (
            "op",
            "op-seq-text",
            r#"Err(Codec("invalid CBOR shape: actor-sequence"))"#,
        ),
        (
            "atomid",
            "op-seq-text",
            r#"Err(Codec("invalid CBOR shape: atom-id"))"#,
        ),
        (
            "atomref",
            "op-seq-text",
            r#"Err(Codec("invalid CBOR shape: atom-ref-tag"))"#,
        ),
        (
            "blockref",
            "op-seq-text",
            r#"Err(Codec("invalid CBOR shape: block-ref-tag"))"#,
        ),
        (
            "anchor",
            "op-seq-text",
            r#"Err(Codec("invalid CBOR shape: text-anchor"))"#,
        ),
        (
            "assoc",
            "op-seq-text",
            r#"Err(Codec("invalid CBOR shape: anchor-association"))"#,
        ),
        (
            "op",
            "op-seq-negative",
            r#"Err(Codec("invalid CBOR shape: actor-sequence"))"#,
        ),
        (
            "atomid",
            "op-seq-negative",
            r#"Err(Codec("invalid CBOR shape: atom-id"))"#,
        ),
        (
            "atomref",
            "op-seq-negative",
            r#"Err(Codec("invalid CBOR shape: atom-ref-tag"))"#,
        ),
        (
            "blockref",
            "op-seq-negative",
            r#"Err(Codec("invalid CBOR shape: block-ref-tag"))"#,
        ),
        (
            "anchor",
            "op-seq-negative",
            r#"Err(Codec("invalid CBOR shape: text-anchor"))"#,
        ),
        (
            "assoc",
            "op-seq-negative",
            r#"Err(Codec("invalid CBOR shape: anchor-association"))"#,
        ),
        (
            "op",
            "op-seq-max",
            r#"Ok(OperationId { actor_id: ActorId(11111111111111111111111111111111), actor_sequence: 18446744073709551615, operation_index: 4294967295 })"#,
        ),
        (
            "atomid",
            "op-seq-max",
            r#"Err(Codec("invalid CBOR shape: atom-id"))"#,
        ),
        (
            "atomref",
            "op-seq-max",
            r#"Err(Codec("invalid CBOR shape: atom-ref-tag"))"#,
        ),
        (
            "blockref",
            "op-seq-max",
            r#"Err(Codec("invalid CBOR shape: block-ref-tag"))"#,
        ),
        (
            "anchor",
            "op-seq-max",
            r#"Err(Codec("invalid CBOR shape: text-anchor"))"#,
        ),
        (
            "assoc",
            "op-seq-max",
            r#"Err(Codec("invalid CBOR shape: anchor-association"))"#,
        ),
        (
            "op",
            "block-start",
            r#"Err(Codec("invalid CBOR shape: operation-id"))"#,
        ),
        (
            "atomid",
            "block-start",
            r#"Err(Codec("invalid CBOR shape: atom-id"))"#,
        ),
        ("atomref", "block-start", r#"Ok(Start)"#),
        ("blockref", "block-start", r#"Ok(Start)"#),
        (
            "anchor",
            "block-start",
            r#"Err(Codec("invalid CBOR shape: text-anchor"))"#,
        ),
        (
            "assoc",
            "block-start",
            r#"Err(Codec("invalid CBOR shape: anchor-association"))"#,
        ),
        (
            "op",
            "block-end",
            r#"Err(Codec("invalid CBOR shape: operation-id"))"#,
        ),
        (
            "atomid",
            "block-end",
            r#"Err(Codec("invalid CBOR shape: atom-id"))"#,
        ),
        ("atomref", "block-end", r#"Ok(End)"#),
        ("blockref", "block-end", r#"Ok(End)"#),
        (
            "anchor",
            "block-end",
            r#"Err(Codec("invalid CBOR shape: text-anchor"))"#,
        ),
        (
            "assoc",
            "block-end",
            r#"Err(Codec("invalid CBOR shape: anchor-association"))"#,
        ),
        (
            "op",
            "block-component",
            r#"Err(Codec("invalid CBOR shape: operation-id"))"#,
        ),
        (
            "atomid",
            "block-component",
            r#"Err(Codec("invalid CBOR shape: scalar-offset"))"#,
        ),
        (
            "atomref",
            "block-component",
            r#"Err(Codec("invalid CBOR shape: atom-id"))"#,
        ),
        (
            "blockref",
            "block-component",
            r#"Ok(Component(ComponentId(11111111111111111111111111111111)))"#,
        ),
        (
            "anchor",
            "block-component",
            r#"Err(Codec("invalid CBOR shape: text-anchor"))"#,
        ),
        (
            "assoc",
            "block-component",
            r#"Err(Codec("invalid CBOR shape: anchor-association"))"#,
        ),
        (
            "op",
            "block-component-15",
            r#"Err(Codec("invalid CBOR shape: operation-id"))"#,
        ),
        (
            "atomid",
            "block-component-15",
            r#"Err(Codec("invalid CBOR shape: scalar-offset"))"#,
        ),
        (
            "atomref",
            "block-component-15",
            r#"Err(Codec("invalid CBOR shape: atom-id"))"#,
        ),
        (
            "blockref",
            "block-component-15",
            r#"Err(InvalidIdLength { expected: 16, actual: 15 })"#,
        ),
        (
            "anchor",
            "block-component-15",
            r#"Err(Codec("invalid CBOR shape: text-anchor"))"#,
        ),
        (
            "assoc",
            "block-component-15",
            r#"Err(Codec("invalid CBOR shape: anchor-association"))"#,
        ),
        (
            "op",
            "block-component-int",
            r#"Err(Codec("invalid CBOR shape: operation-id"))"#,
        ),
        (
            "atomid",
            "block-component-int",
            r#"Err(Codec("invalid CBOR shape: operation-id"))"#,
        ),
        (
            "atomref",
            "block-component-int",
            r#"Err(Codec("invalid CBOR shape: atom-id"))"#,
        ),
        (
            "blockref",
            "block-component-int",
            r#"Err(Codec("invalid CBOR shape: component-id"))"#,
        ),
        (
            "anchor",
            "block-component-int",
            r#"Err(Codec("invalid CBOR shape: text-anchor"))"#,
        ),
        (
            "assoc",
            "block-component-int",
            r#"Err(Codec("invalid CBOR shape: anchor-association"))"#,
        ),
        (
            "op",
            "block-tag2-only",
            r#"Err(Codec("invalid CBOR shape: operation-id"))"#,
        ),
        (
            "atomid",
            "block-tag2-only",
            r#"Err(Codec("invalid CBOR shape: atom-id"))"#,
        ),
        (
            "atomref",
            "block-tag2-only",
            r#"Err(Structural("invalid atom-ref"))"#,
        ),
        (
            "blockref",
            "block-tag2-only",
            r#"Err(Structural("invalid block ref"))"#,
        ),
        (
            "anchor",
            "block-tag2-only",
            r#"Err(Codec("invalid CBOR shape: text-anchor"))"#,
        ),
        (
            "assoc",
            "block-tag2-only",
            r#"Err(Codec("invalid CBOR shape: anchor-association"))"#,
        ),
        (
            "op",
            "block-empty",
            r#"Err(Codec("invalid CBOR shape: operation-id"))"#,
        ),
        (
            "atomid",
            "block-empty",
            r#"Err(Codec("invalid CBOR shape: atom-id"))"#,
        ),
        (
            "atomref",
            "block-empty",
            r#"Err(Codec("invalid CBOR shape: atom-ref"))"#,
        ),
        (
            "blockref",
            "block-empty",
            r#"Err(Codec("invalid CBOR shape: block-ref"))"#,
        ),
        (
            "anchor",
            "block-empty",
            r#"Err(Codec("invalid CBOR shape: text-anchor"))"#,
        ),
        (
            "assoc",
            "block-empty",
            r#"Err(Codec("invalid CBOR shape: anchor-association"))"#,
        ),
        (
            "op",
            "block-three",
            r#"Err(Codec("invalid CBOR shape: actor-id"))"#,
        ),
        (
            "atomid",
            "block-three",
            r#"Err(Codec("invalid CBOR shape: atom-id"))"#,
        ),
        (
            "atomref",
            "block-three",
            r#"Err(Structural("invalid atom-ref"))"#,
        ),
        (
            "blockref",
            "block-three",
            r#"Err(Structural("invalid block ref"))"#,
        ),
        (
            "anchor",
            "block-three",
            r#"Err(Codec("invalid CBOR shape: text-anchor"))"#,
        ),
        (
            "assoc",
            "block-three",
            r#"Err(Codec("invalid CBOR shape: anchor-association"))"#,
        ),
        (
            "op",
            "block-unknown",
            r#"Err(Codec("invalid CBOR shape: operation-id"))"#,
        ),
        (
            "atomid",
            "block-unknown",
            r#"Err(Codec("invalid CBOR shape: atom-id"))"#,
        ),
        (
            "atomref",
            "block-unknown",
            r#"Err(Structural("invalid atom-ref"))"#,
        ),
        (
            "blockref",
            "block-unknown",
            r#"Err(Structural("invalid block ref"))"#,
        ),
        (
            "anchor",
            "block-unknown",
            r#"Err(Codec("invalid CBOR shape: text-anchor"))"#,
        ),
        (
            "assoc",
            "block-unknown",
            r#"Err(Codec("invalid CBOR shape: anchor-association"))"#,
        ),
        (
            "op",
            "anchor-valid",
            r#"Err(Codec("invalid CBOR shape: operation-id"))"#,
        ),
        (
            "atomid",
            "anchor-valid",
            r#"Err(Codec("invalid CBOR shape: atom-id"))"#,
        ),
        (
            "atomref",
            "anchor-valid",
            r#"Err(Codec("invalid CBOR shape: atom-ref-tag"))"#,
        ),
        (
            "blockref",
            "anchor-valid",
            r#"Err(Codec("invalid CBOR shape: block-ref-tag"))"#,
        ),
        (
            "anchor",
            "anchor-valid",
            r#"Ok(TextAnchor { text_id: TextId(11111111111111111111111111111111), left: Start, right: End, association: BeforeConcurrent })"#,
        ),
        (
            "assoc",
            "anchor-valid",
            r#"Err(Codec("invalid CBOR shape: anchor-association"))"#,
        ),
        (
            "op",
            "anchor-assoc-2",
            r#"Err(Codec("invalid CBOR shape: operation-id"))"#,
        ),
        (
            "atomid",
            "anchor-assoc-2",
            r#"Err(Codec("invalid CBOR shape: atom-id"))"#,
        ),
        (
            "atomref",
            "anchor-assoc-2",
            r#"Err(Codec("invalid CBOR shape: atom-ref-tag"))"#,
        ),
        (
            "blockref",
            "anchor-assoc-2",
            r#"Err(Codec("invalid CBOR shape: block-ref-tag"))"#,
        ),
        ("anchor", "anchor-assoc-2", r#"Err(InvalidAnchor)"#),
        (
            "assoc",
            "anchor-assoc-2",
            r#"Err(Codec("invalid CBOR shape: anchor-association"))"#,
        ),
        (
            "op",
            "anchor-text-15",
            r#"Err(Codec("invalid CBOR shape: operation-id"))"#,
        ),
        (
            "atomid",
            "anchor-text-15",
            r#"Err(Codec("invalid CBOR shape: atom-id"))"#,
        ),
        (
            "atomref",
            "anchor-text-15",
            r#"Err(Codec("invalid CBOR shape: atom-ref-tag"))"#,
        ),
        (
            "blockref",
            "anchor-text-15",
            r#"Err(Codec("invalid CBOR shape: block-ref-tag"))"#,
        ),
        (
            "anchor",
            "anchor-text-15",
            r#"Err(InvalidIdLength { expected: 16, actual: 15 })"#,
        ),
        (
            "assoc",
            "anchor-text-15",
            r#"Err(Codec("invalid CBOR shape: anchor-association"))"#,
        ),
        (
            "op",
            "anchor-three",
            r#"Err(Codec("invalid CBOR shape: actor-sequence"))"#,
        ),
        (
            "atomid",
            "anchor-three",
            r#"Err(Codec("invalid CBOR shape: atom-id"))"#,
        ),
        (
            "atomref",
            "anchor-three",
            r#"Err(Codec("invalid CBOR shape: atom-ref-tag"))"#,
        ),
        (
            "blockref",
            "anchor-three",
            r#"Err(Codec("invalid CBOR shape: block-ref-tag"))"#,
        ),
        (
            "anchor",
            "anchor-three",
            r#"Err(Codec("invalid CBOR shape: text-anchor"))"#,
        ),
        (
            "assoc",
            "anchor-three",
            r#"Err(Codec("invalid CBOR shape: anchor-association"))"#,
        ),
        (
            "op",
            "anchor-empty",
            r#"Err(Codec("invalid CBOR shape: operation-id"))"#,
        ),
        (
            "atomid",
            "anchor-empty",
            r#"Err(Codec("invalid CBOR shape: atom-id"))"#,
        ),
        (
            "atomref",
            "anchor-empty",
            r#"Err(Codec("invalid CBOR shape: atom-ref"))"#,
        ),
        (
            "blockref",
            "anchor-empty",
            r#"Err(Codec("invalid CBOR shape: block-ref"))"#,
        ),
        (
            "anchor",
            "anchor-empty",
            r#"Err(Codec("invalid CBOR shape: text-anchor"))"#,
        ),
        (
            "assoc",
            "anchor-empty",
            r#"Err(Codec("invalid CBOR shape: anchor-association"))"#,
        ),
        (
            "op",
            "anchor-left-int",
            r#"Err(Codec("invalid CBOR shape: operation-id"))"#,
        ),
        (
            "atomid",
            "anchor-left-int",
            r#"Err(Codec("invalid CBOR shape: atom-id"))"#,
        ),
        (
            "atomref",
            "anchor-left-int",
            r#"Err(Codec("invalid CBOR shape: atom-ref-tag"))"#,
        ),
        (
            "blockref",
            "anchor-left-int",
            r#"Err(Codec("invalid CBOR shape: block-ref-tag"))"#,
        ),
        (
            "anchor",
            "anchor-left-int",
            r#"Err(Codec("invalid CBOR shape: atom-ref"))"#,
        ),
        (
            "assoc",
            "anchor-left-int",
            r#"Err(Codec("invalid CBOR shape: anchor-association"))"#,
        ),
        (
            "op",
            "anchor-left-empty",
            r#"Err(Codec("invalid CBOR shape: operation-id"))"#,
        ),
        (
            "atomid",
            "anchor-left-empty",
            r#"Err(Codec("invalid CBOR shape: atom-id"))"#,
        ),
        (
            "atomref",
            "anchor-left-empty",
            r#"Err(Codec("invalid CBOR shape: atom-ref-tag"))"#,
        ),
        (
            "blockref",
            "anchor-left-empty",
            r#"Err(Codec("invalid CBOR shape: block-ref-tag"))"#,
        ),
        (
            "anchor",
            "anchor-left-empty",
            r#"Err(Codec("invalid CBOR shape: atom-ref"))"#,
        ),
        (
            "assoc",
            "anchor-left-empty",
            r#"Err(Codec("invalid CBOR shape: anchor-association"))"#,
        ),
        (
            "op",
            "anchor-right-empty",
            r#"Err(Codec("invalid CBOR shape: operation-id"))"#,
        ),
        (
            "atomid",
            "anchor-right-empty",
            r#"Err(Codec("invalid CBOR shape: atom-id"))"#,
        ),
        (
            "atomref",
            "anchor-right-empty",
            r#"Err(Codec("invalid CBOR shape: atom-ref-tag"))"#,
        ),
        (
            "blockref",
            "anchor-right-empty",
            r#"Err(Codec("invalid CBOR shape: block-ref-tag"))"#,
        ),
        (
            "anchor",
            "anchor-right-empty",
            r#"Err(Codec("invalid CBOR shape: atom-ref"))"#,
        ),
        (
            "assoc",
            "anchor-right-empty",
            r#"Err(Codec("invalid CBOR shape: anchor-association"))"#,
        ),
        (
            "op",
            "anchor-left-len3",
            r#"Err(Codec("invalid CBOR shape: operation-id"))"#,
        ),
        (
            "atomid",
            "anchor-left-len3",
            r#"Err(Codec("invalid CBOR shape: atom-id"))"#,
        ),
        (
            "atomref",
            "anchor-left-len3",
            r#"Err(Codec("invalid CBOR shape: atom-ref-tag"))"#,
        ),
        (
            "blockref",
            "anchor-left-len3",
            r#"Err(Codec("invalid CBOR shape: block-ref-tag"))"#,
        ),
        (
            "anchor",
            "anchor-left-len3",
            r#"Err(Structural("invalid atom-ref"))"#,
        ),
        (
            "assoc",
            "anchor-left-len3",
            r#"Err(Codec("invalid CBOR shape: anchor-association"))"#,
        ),
        (
            "op",
            "anchor-left-atom-both-bad",
            r#"Err(Codec("invalid CBOR shape: operation-id"))"#,
        ),
        (
            "atomid",
            "anchor-left-atom-both-bad",
            r#"Err(Codec("invalid CBOR shape: atom-id"))"#,
        ),
        (
            "atomref",
            "anchor-left-atom-both-bad",
            r#"Err(Codec("invalid CBOR shape: atom-ref-tag"))"#,
        ),
        (
            "blockref",
            "anchor-left-atom-both-bad",
            r#"Err(Codec("invalid CBOR shape: block-ref-tag"))"#,
        ),
        (
            "anchor",
            "anchor-left-atom-both-bad",
            r#"Err(InvalidIdLength { expected: 16, actual: 15 })"#,
        ),
        (
            "assoc",
            "anchor-left-atom-both-bad",
            r#"Err(Codec("invalid CBOR shape: anchor-association"))"#,
        ),
        (
            "op",
            "anchor-assoc-text",
            r#"Err(Codec("invalid CBOR shape: operation-id"))"#,
        ),
        (
            "atomid",
            "anchor-assoc-text",
            r#"Err(Codec("invalid CBOR shape: atom-id"))"#,
        ),
        (
            "atomref",
            "anchor-assoc-text",
            r#"Err(Codec("invalid CBOR shape: atom-ref-tag"))"#,
        ),
        (
            "blockref",
            "anchor-assoc-text",
            r#"Err(Codec("invalid CBOR shape: block-ref-tag"))"#,
        ),
        (
            "anchor",
            "anchor-assoc-text",
            r#"Err(Codec("invalid CBOR shape: anchor-association"))"#,
        ),
        (
            "assoc",
            "anchor-assoc-text",
            r#"Err(Codec("invalid CBOR shape: anchor-association"))"#,
        ),
    ];

    /// Canonical encodings captured from HEAD. Every HEAD encoder site (collab-history,
    /// collab-text, collab-types, collab-snapshot kernel) produced these exact bytes.
    const HEAD_ENCODINGS: &[(&str, &str)] = &[
        ("op-one", "8350111111111111111111111111111111110100"),
        ("op-max", "8350111111111111111111111111111111111bffffffffffffffff1affffffff"),
        ("atom-one", "82835011111111111111111111111111111111010000"),
        ("atom-max", "828350111111111111111111111111111111111bffffffffffffffff1affffffff1affffffff"),
        ("ref-start", "8100"),
        ("ref-end", "8101"),
        ("ref-atom", "820282835011111111111111111111111111111111010000"),
        ("ref-atom-max", "8202828350111111111111111111111111111111111bffffffffffffffff1affffffff1affffffff"),
        ("block-start", "8100"),
        ("block-end", "8101"),
        ("block-comp", "820250abababababababababababababababab"),
        ("anchor-before", "845033333333333333333333333333333333820282835011111111111111111111111111111111010000810100"),
        ("anchor-after", "845033333333333333333333333333333333820282835011111111111111111111111111111111010000810101"),
    ];

    /// Failure detected: a decoder accepts a shape HEAD rejects, rejects a shape
    /// HEAD accepts, changes the error class of a malformed input (for example an
    /// empty atom-ref becoming Structural instead of Codec), changes the
    /// precedence between two malformed components, or changes the message text
    /// that names the failing shape. The table is the HL (collab-history) HEAD
    /// behavior; the SL and TL sites are pinned by their own sibling tests.
    #[test]
    fn consolidated_decoders_match_head_outcomes() {
        assert_head_outcomes("HL", HEAD_HL_OUTCOMES, |value| {
            vec![
                ("op", outcome(operation_id_from_cbor(value.clone()))),
                ("atomid", outcome(atom_id_from_cbor(value.clone()))),
                ("atomref", outcome(atom_ref_from_cbor(value.clone()))),
                ("blockref", outcome(block_ref_from_cbor(value.clone()))),
                ("anchor", outcome(text_anchor_from_cbor(value.clone()))),
                ("assoc", outcome(rm42_assoc(value))),
            ]
        });
    }

    /// Failure detected: any encoder site (operation id, atom id, atom-ref,
    /// block-ref, text anchor) emits different bytes, including the 64-bit and
    /// 32-bit boundary values. Bytes are canonical and hashed, so any drift here
    /// changes every golden that contains an identifier.
    #[test]
    fn identifier_encoders_match_head_bytes() {
        let (one, max) = rm42_enc_ops();
        let (atom_one, atom_max) = rm42_enc_atoms();
        let produced = [
            ("op-one", hex(&operation_id_to_cbor(&one))),
            ("op-max", hex(&operation_id_to_cbor(&max))),
            ("atom-one", hex(&atom_id_to_cbor(&atom_one))),
            ("atom-max", hex(&atom_id_to_cbor(&atom_max))),
            ("ref-start", hex(&atom_ref_to_cbor(&AtomRef::Start))),
            ("ref-end", hex(&atom_ref_to_cbor(&AtomRef::End))),
            ("ref-atom", hex(&atom_ref_to_cbor(&AtomRef::Atom(atom_one)))),
            (
                "ref-atom-max",
                hex(&atom_ref_to_cbor(&AtomRef::Atom(atom_max))),
            ),
            ("block-start", hex(&block_ref_to_cbor(BlockRef::Start))),
            ("block-end", hex(&block_ref_to_cbor(BlockRef::End))),
            (
                "block-comp",
                hex(&block_ref_to_cbor(BlockRef::Component(
                    ComponentId::from_bytes([0xab; 16]),
                ))),
            ),
            (
                "anchor-before",
                hex(&text_anchor_to_cbor(&rm42_enc_anchor(
                    AnchorAssociation::BeforeConcurrent,
                ))),
            ),
            (
                "anchor-after",
                hex(&text_anchor_to_cbor(&rm42_enc_anchor(
                    AnchorAssociation::AfterConcurrent,
                ))),
            ),
        ];
        for (name, bytes) in produced {
            let expected = HEAD_ENCODINGS
                .iter()
                .find(|(n, _)| *n == name)
                .map(|(_, b)| *b)
                .expect("every encoding has a HEAD value");
            assert_eq!(bytes, expected, "encoding {name} changed");
        }
    }

    /// Failure detected: a fixed-width identifier accepts a byte string of the
    /// wrong length (no InvalidIdLength), accepts a non-byte value, or reports the
    /// wrong shape name. Each typed identifier uses the same decoder.
    #[test]
    fn fixed_identifiers_reject_wrong_length_and_shape() {
        assert_eq!(
            ActorId::from_cbor(CborValue::Bytes(vec![0x11; 15])),
            Err(CollabError::InvalidIdLength {
                expected: 16,
                actual: 15
            })
        );
        assert_eq!(
            ChangeId::from_cbor(CborValue::Bytes(vec![0x22; 31])),
            Err(CollabError::InvalidIdLength {
                expected: 32,
                actual: 31
            })
        );
        assert_eq!(
            format!("{:?}", ComponentId::from_cbor(CborValue::Int(4))),
            r#"Err(Codec("invalid CBOR shape: component-id"))"#
        );
        assert_eq!(
            ActorId::from_cbor(rm42_b16()).unwrap(),
            ActorId::from_bytes([0x11; 16])
        );
        assert_eq!(
            ChangeId::from_cbor(CborValue::Bytes(vec![0x22; 32])).unwrap(),
            ChangeId::from_bytes([0x22; 32])
        );
    }

    /// Failure detected: the anchor association mapping accepts a value other than
    /// 0 (BeforeConcurrent) or 1 (AfterConcurrent), or maps 0 or 1 to the wrong
    /// variant. Association tags are part of every text anchor encoding.
    #[test]
    fn anchor_association_tags_are_closed() {
        assert_eq!(
            anchor_association_from_u64(0).unwrap(),
            AnchorAssociation::BeforeConcurrent
        );
        assert_eq!(
            anchor_association_from_u64(1).unwrap(),
            AnchorAssociation::AfterConcurrent
        );
        assert_eq!(
            anchor_association_from_u64(2),
            Err(CollabError::InvalidAnchor)
        );
        assert_eq!(
            anchor_association_to_u64(AnchorAssociation::BeforeConcurrent),
            0
        );
        assert_eq!(
            anchor_association_to_u64(AnchorAssociation::AfterConcurrent),
            1
        );
    }
}
