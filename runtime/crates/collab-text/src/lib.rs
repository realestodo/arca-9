#[cfg(test)]
mod identifier_head_outcomes;
#[cfg(test)]
mod inline_tests;

use std::collections::BTreeMap;

use collab_codec::{
    canonical_map, decode_uvarint, decode_uvarint_u32, encode, encode_uvarint, expect_array,
    expect_bytes, expect_text, expect_u64, CborValue, CodecError,
};
use collab_types::identifier_cbor::{self, operation_id_to_cbor, text_anchor_to_cbor, CborId};
use collab_types::inline_catalog::{validate_inline, InlineKind, INLINE_UTF8};
use collab_types::mark_catalog::validate_mark;
use collab_types::{
    ActorId, AnchorAssociation, AtomId, AtomInterval, AtomRef, CanonicalValue, CollabError,
    IndexUnit, MarkBoundaryMode, MarkValue, OperationId, Result, TextAnchor, TextDeleteAtoms,
    TextId, TextInsertRun, TextMarkSpan,
};

mod run_compressed;

pub use run_compressed::RunCompressedTextState;
#[cfg(feature = "clone-instrumentation")]
pub use run_compressed::{reset_text_state_clones, text_state_clones};

/// The production text state (Slice E, phase E5): the optimized run-compressed
/// physical model. `collab-snapshot`, `collab-runtime`, and
/// `collab-conformance` consume text exclusively through this alias, so the
/// production model is swapped in one place. Canonical bytes, the
/// `KernelStateHash` input, and every observable behavior are proven identical
/// to the former production `RTextState` and to the independent
/// `ReferenceTextState` by the cross-model differential harness, which lives in
/// the dev-only crate `collab-text-oracle`; neither oracle is a dependency of
/// this crate.
pub type ProductionTextState = RunCompressedTextState;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Side {
    Left,
    Right,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogicalAtom {
    pub id: AtomId,
    pub left_origin: AtomRef,
    pub right_origin: AtomRef,
    pub parent: AtomRef,
    pub side: Side,
    pub scalar: char,
    pub deleted: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunRecord {
    pub run_id: OperationId,
    pub left_origin: AtomRef,
    pub right_origin: AtomRef,
    pub utf8: Vec<u8>,
    pub scalar_count: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MarkRecord {
    pub operation_id: OperationId,
    pub span: TextMarkSpan,
}

/// The identity of an inline atom (ADR-0024 decision 1, rule I1): the kind and the immutable value of
/// the run, named by its OperationId in `inlines`. The run itself is an ordinary run of one scalar,
/// U+FFFC.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InlineRecord {
    pub kind: InlineKind,
    pub value: CanonicalValue,
}

/// One inline atom of a text, as `inline_atoms` reports it. `visible_scalar_index` is the position
/// of the atom among the visible scalars, `None` when the atom is deleted (rule I7).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InlineAtomView {
    pub operation_id: OperationId,
    pub kind: InlineKind,
    pub value: CanonicalValue,
    pub visible_scalar_index: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[doc(hidden)]
pub struct CanonicalTextRun {
    pub record: RunRecord,
    pub head_side: Side,
}

#[derive(Debug, Clone, PartialEq, Eq)]
#[doc(hidden)]
pub struct CanonicalTextParts {
    pub text_id: TextId,
    pub runs: Vec<CanonicalTextRun>,
    pub deletions: Vec<AtomInterval>,
    pub marks: Vec<MarkRecord>,
    /// The inline atoms, strictly ascending by OperationId, each naming a run of `runs` whose
    /// payload is exactly U+FFFC (ADR-0024 decision 1, admission rules).
    pub inlines: BTreeMap<OperationId, InlineRecord>,
}

pub trait CausalContext {
    fn operation_happens_before(&self, candidate: OperationId, current: OperationId) -> bool;
}

#[derive(Debug, Clone, Copy)]
pub struct NoCausalContext;

impl CausalContext for NoCausalContext {
    fn operation_happens_before(&self, candidate: OperationId, current: OperationId) -> bool {
        candidate.actor_id == current.actor_id
            && candidate.actor_sequence == current.actor_sequence
            && candidate.operation_index < current.operation_index
    }
}

/// Behavioral seam over a replicated text model (Slice E, phase E0.3).
///
/// The production `RunCompressedTextState` and the dev-only oracles in
/// `collab-text-oracle` (`RTextState`, `ReferenceTextState`) implement this
/// trait by delegating to their existing
/// inherent methods, so introducing the seam changes no behavior and no
/// canonical bytes. Every method maps one-to-one onto an inherent method of
/// both models; the only rename is `resolve_anchor`, which delegates to the
/// inherent `resolve_anchor_scalar`. The optimized physical model (E1+) will
/// implement the same trait, and E5 swaps the production implementation
/// behind it.
///
/// The trait is deliberately not object-safe: causal parameters are generic
/// (`&impl CausalContext`, matching the inherent signatures) and construction
/// plus canonical decode are `Self`-returning associated functions bounded by
/// `Sized`. Consumers are expected to be generic over `T: TextState`, not to
/// use `dyn TextState`.
pub trait TextState {
    /// Creates an empty text state for `text_id`.
    fn new(text_id: TextId) -> Self
    where
        Self: Sized;

    /// Applies an insert-run operation; idempotent on duplicate delivery.
    fn apply_insert_run(
        &mut self,
        operation_id: OperationId,
        insert: &TextInsertRun,
        causal: &impl CausalContext,
    ) -> Result<()>;

    /// Applies a delete-atoms operation over validated intervals; idempotent
    /// on duplicate delivery.
    fn apply_delete_atoms(
        &mut self,
        operation_id: OperationId,
        delete: &TextDeleteAtoms,
        causal: &impl CausalContext,
    ) -> Result<()>;

    /// Applies a mark-span operation after validating both anchors against the
    /// prepare version.
    fn apply_mark_span(
        &mut self,
        operation_id: OperationId,
        span: TextMarkSpan,
        causal: &impl CausalContext,
    ) -> Result<()>;

    /// Builds an anchor at a visible gap with the given association.
    fn anchor_at(&self, scalar_index: usize, association: AnchorAssociation) -> Result<TextAnchor>;

    /// Resolves an anchor to a visible scalar index on the current state.
    /// Delegates to the inherent `resolve_anchor_scalar` on both models.
    fn resolve_anchor(&self, anchor: &TextAnchor) -> Result<usize>;

    /// The visible document text (tombstones excluded).
    fn visible_text(&self) -> String;

    /// The visible atoms in complete logical order (tombstones excluded).
    fn visible_atoms(&self) -> Vec<AtomId>;

    /// The visible document length in Unicode scalars.
    fn scalar_len(&self) -> usize;

    /// Converts an offset in `unit` to a visible scalar index.
    fn scalar_index_from_offset(&self, unit: IndexUnit, offset: usize) -> Result<usize>;

    /// Converts a visible scalar index to an offset in `unit`.
    fn offset_from_scalar_index(&self, unit: IndexUnit, scalar_index: usize) -> Result<usize>;

    /// Converts a UTF-8 byte offset to a visible scalar index.
    fn scalar_index_from_utf8_offset(&self, offset: usize) -> Result<usize>;

    /// Converts a UTF-16 code-unit offset to a visible scalar index.
    fn scalar_index_from_utf16_offset(&self, offset: usize) -> Result<usize>;

    /// The canonical model as a deterministic CBOR value (ADR-0010).
    fn canonical_cbor(&self) -> Result<CborValue>;

    /// The canonical model as encoded deterministic CBOR bytes (ADR-0010).
    fn canonical_bytes(&self) -> Result<Vec<u8>>;

    /// Reconstructs a state from its canonical CBOR value (ADR-0010).
    fn from_canonical_cbor(value: CborValue) -> Result<Self>
    where
        Self: Sized;
}

#[doc(hidden)]
pub fn encode_canonical_text(
    text_id: TextId,
    mut runs: Vec<CanonicalTextRun>,
    mut deletions: Vec<AtomInterval>,
    marks: &[MarkRecord],
    inlines: &BTreeMap<OperationId, InlineRecord>,
) -> Result<CborValue> {
    // Self-contained columnar canonical text state (ADR-0025): runs and
    // deletion intervals pack into per-text actor-indexed uvarint byte strings
    // so CBOR value count is O(1) independent of run or deletion count while
    // keeping each text's CanonicalFragment cache self-contained.
    runs.sort_by_key(|run| run.record.run_id);
    deletions.sort_by_key(|interval| (interval.run_id, interval.start_scalar));

    let mut actors: Vec<ActorId> = Vec::new();
    for run in &runs {
        actors.push(run.record.run_id.actor_id);
        if let AtomRef::Atom(atom) = run.record.left_origin {
            actors.push(atom.run_id.actor_id);
        }
        if let AtomRef::Atom(atom) = run.record.right_origin {
            actors.push(atom.run_id.actor_id);
        }
    }
    for interval in &deletions {
        actors.push(interval.run_id.actor_id);
    }
    actors.sort_unstable();
    actors.dedup();

    let actor_idx = |actor: ActorId| -> Result<u32> {
        let idx = actors
            .binary_search(&actor)
            .map_err(|_| CollabError::Structural("unindexed snapshot text actor".into()))?;
        u32::try_from(idx).map_err(|_| CollabError::InvalidRange)
    };

    let run_count = u32::try_from(runs.len()).map_err(|_| CollabError::InvalidRange)?;
    let total_utf8 = runs
        .iter()
        .try_fold(0usize, |acc, run| acc.checked_add(run.record.utf8.len()))
        .ok_or(CollabError::InvalidRange)?;
    let mut meta = Vec::with_capacity(runs.len().saturating_mul(16));
    let mut utf8 = Vec::with_capacity(total_utf8);
    for run in &runs {
        let utf8_len =
            u32::try_from(run.record.utf8.len()).map_err(|_| CollabError::InvalidRange)?;
        encode_packed_operation_id(run.record.run_id, &actor_idx, &mut meta)?;
        let head_bit = match run.head_side {
            Side::Left => 0u8,
            Side::Right => 1u8,
        };
        let left_tag = atom_ref_tag(run.record.left_origin);
        let right_tag = atom_ref_tag(run.record.right_origin);
        meta.push(head_bit | (left_tag << 1) | (right_tag << 3));
        if let AtomRef::Atom(atom) = run.record.left_origin {
            encode_packed_atom_id(atom, &actor_idx, &mut meta)?;
        }
        if let AtomRef::Atom(atom) = run.record.right_origin {
            encode_packed_atom_id(atom, &actor_idx, &mut meta)?;
        }
        encode_uvarint(u64::from(utf8_len), &mut meta);
        encode_uvarint(u64::from(run.record.scalar_count), &mut meta);
        utf8.extend_from_slice(&run.record.utf8);
    }

    let del_count = u32::try_from(deletions.len()).map_err(|_| CollabError::InvalidRange)?;
    let mut intervals = Vec::with_capacity(deletions.len().saturating_mul(6));
    for interval in &deletions {
        encode_packed_operation_id(interval.run_id, &actor_idx, &mut intervals)?;
        encode_uvarint(u64::from(interval.start_scalar), &mut intervals);
        encode_uvarint(u64::from(interval.scalar_count), &mut intervals);
    }

    let actors_cbor = actors.into_iter().map(|actor| actor.to_cbor()).collect();

    let mut marks = marks
        .iter()
        .map(|mark| {
            Ok(CborValue::Array(vec![
                operation_id_to_cbor(&mark.operation_id),
                CborValue::Text(mark.span.key.clone()),
                text_anchor_to_cbor(&mark.span.start),
                text_anchor_to_cbor(&mark.span.end),
                mark_value_to_cbor(&mark.span.value)?,
                CborValue::Int(match mark.span.boundary_mode {
                    MarkBoundaryMode::Fixed => 0,
                    MarkBoundaryMode::Expanding => 1,
                    MarkBoundaryMode::Explicit => 2,
                }),
                optional_anchor_association_to_cbor(mark.span.explicit_start_association),
                optional_anchor_association_to_cbor(mark.span.explicit_end_association),
            ]))
        })
        .collect::<Result<Vec<_>>>()?;
    // Cached key: encode each mark once instead of once per comparison.
    marks.sort_by_cached_key(|mark| encode(mark).unwrap_or_default());

    // ADR-0024 decision 1: `[* [operation-id, inline-kind, value]]`, sorted by OperationId (the
    // iteration order of the map, the order of the runs).
    let inlines = inlines
        .iter()
        .map(|(operation_id, record)| {
            Ok(CborValue::Array(vec![
                operation_id_to_cbor(operation_id),
                CborValue::Text(record.kind.id().to_owned()),
                canonical_value_to_cbor(&record.value)?,
            ]))
        })
        .collect::<Result<Vec<_>>>()?;

    canonical_map(vec![
        (CborValue::Text("text_id".into()), text_id.to_cbor()),
        (
            CborValue::Text("actors".into()),
            CborValue::Array(actors_cbor),
        ),
        (
            CborValue::Text("runs".into()),
            CborValue::Array(vec![
                CborValue::Int(i128::from(run_count)),
                CborValue::Bytes(meta),
                CborValue::Bytes(utf8),
            ]),
        ),
        (
            CborValue::Text("deletions".into()),
            CborValue::Array(vec![
                CborValue::Int(i128::from(del_count)),
                CborValue::Bytes(intervals),
            ]),
        ),
        (CborValue::Text("marks".into()), CborValue::Array(marks)),
        (CborValue::Text("inlines".into()), CborValue::Array(inlines)),
    ])
    .map_err(|error| CollabError::Codec(error.to_string()))
}

#[doc(hidden)]
pub fn decode_canonical_text(value: CborValue) -> Result<CanonicalTextParts> {
    let mut fields = map_fields(value, "rtext-state")?;
    let text_id = TextId::from_cbor_as(take_field(&mut fields, "text_id")?, "text-id")?;
    let raw_runs = take_field(&mut fields, "runs")?;
    let raw_deletions = take_field(&mut fields, "deletions")?;
    let raw_actors = take_field(&mut fields, "actors")?;
    let raw_marks = take_field(&mut fields, "marks")?;
    let raw_inlines = take_field(&mut fields, "inlines")?;
    if !fields.is_empty() {
        return Err(CollabError::Structural(
            "snapshot text state contains unknown fields".into(),
        ));
    }

    let actor_items = expect_array_field(raw_actors, "text-actors")?;
    let mut actors = Vec::with_capacity(actor_items.len());
    let mut prev_actor: Option<ActorId> = None;
    for item in actor_items {
        let actor = ActorId::from_cbor(item)?;
        if prev_actor.is_some_and(|prev| prev >= actor) {
            return Err(CollabError::Structural(
                "snapshot text actors must be strictly ascending and unique".into(),
            ));
        }
        prev_actor = Some(actor);
        actors.push(actor);
    }
    let mut used_actors = vec![false; actors.len()];

    let [raw_run_count, raw_meta, raw_utf8]: [CborValue; 3] = expect_array(raw_runs, 3, "runs")
        .map_err(codec_error)?
        .try_into()
        .expect("checked array length 3");
    let raw_run_count_u64 = expect_u64(raw_run_count, "run-count").map_err(codec_error)?;
    let meta = expect_bytes(raw_meta, "runs-meta").map_err(codec_error)?;
    let utf8 = expect_bytes(raw_utf8, "runs-utf8").map_err(codec_error)?;
    let run_count =
        usize::try_from(u32::try_from(raw_run_count_u64).map_err(|_| CollabError::InvalidRange)?)
            .map_err(|_| CollabError::InvalidRange)?;
    let mut runs = Vec::with_capacity(run_count.min(meta.len() / 6));
    let mut meta_offset = 0usize;
    let mut utf8_offset = 0usize;
    for _ in 0..run_count {
        let run_id =
            decode_packed_operation_id(&actors, &mut used_actors, &meta, &mut meta_offset)?;
        let flags = *meta
            .get(meta_offset)
            .ok_or_else(|| codec_error(CodecError::UnexpectedEof))?;
        meta_offset += 1;
        if (flags & 0b1110_0000) != 0 {
            return Err(CollabError::Structural(
                "invalid reserved bits in snapshot text run flags".into(),
            ));
        }
        let head_side = if (flags & 0b0000_0001) == 0 {
            Side::Left
        } else {
            Side::Right
        };
        let left_tag = (flags >> 1) & 0b11;
        let right_tag = (flags >> 3) & 0b11;
        if left_tag == 3 || right_tag == 3 {
            return Err(CollabError::Structural(
                "invalid origin tag in snapshot text run flags".into(),
            ));
        }
        let left_origin =
            decode_packed_atom_ref(left_tag, &actors, &mut used_actors, &meta, &mut meta_offset)?;
        let right_origin = decode_packed_atom_ref(
            right_tag,
            &actors,
            &mut used_actors,
            &meta,
            &mut meta_offset,
        )?;
        let utf8_len =
            usize::try_from(decode_uvarint_u32(&meta, &mut meta_offset).map_err(codec_error)?)
                .map_err(|_| CollabError::InvalidRange)?;
        let scalar_count = decode_uvarint_u32(&meta, &mut meta_offset).map_err(codec_error)?;
        let next_utf8 = utf8_offset.checked_add(utf8_len).ok_or_else(|| {
            CollabError::Structural("snapshot text runs utf8 length overflow".into())
        })?;
        let run_utf8 = utf8
            .get(utf8_offset..next_utf8)
            .ok_or_else(|| {
                CollabError::Structural("snapshot text runs utf8 length mismatch".into())
            })?
            .to_vec();
        utf8_offset = next_utf8;
        runs.push(CanonicalTextRun {
            record: RunRecord {
                run_id,
                left_origin,
                right_origin,
                utf8: run_utf8,
                scalar_count,
            },
            head_side,
        });
    }
    if meta_offset != meta.len() {
        return Err(codec_error(CodecError::TrailingBytes));
    }
    if utf8_offset != utf8.len() {
        return Err(CollabError::Structural(
            "snapshot text runs utf8 length mismatch".into(),
        ));
    }

    let [raw_del_count, raw_intervals]: [CborValue; 2] =
        expect_array(raw_deletions, 2, "deletions")
            .map_err(codec_error)?
            .try_into()
            .expect("checked array length 2");
    let raw_del_count_u64 = expect_u64(raw_del_count, "deletion-count").map_err(codec_error)?;
    let intervals = expect_bytes(raw_intervals, "deletions-intervals").map_err(codec_error)?;
    let del_count =
        usize::try_from(u32::try_from(raw_del_count_u64).map_err(|_| CollabError::InvalidRange)?)
            .map_err(|_| CollabError::InvalidRange)?;
    let mut deletions = Vec::with_capacity(del_count.min(intervals.len() / 5));
    let mut del_offset = 0usize;
    for _ in 0..del_count {
        let run_id =
            decode_packed_operation_id(&actors, &mut used_actors, &intervals, &mut del_offset)?;
        let start_scalar = decode_uvarint_u32(&intervals, &mut del_offset).map_err(codec_error)?;
        let scalar_count = decode_uvarint_u32(&intervals, &mut del_offset).map_err(codec_error)?;
        if scalar_count == 0 {
            return Err(CollabError::InvalidRange);
        }
        deletions.push(AtomInterval {
            run_id,
            start_scalar,
            scalar_count,
        });
    }
    if del_offset != intervals.len() {
        return Err(codec_error(CodecError::TrailingBytes));
    }
    if !used_actors.iter().all(|used| *used) {
        return Err(CollabError::Structural(
            "snapshot text actors contains unreferenced actor".into(),
        ));
    }

    let marks = expect_array_field(raw_marks, "marks")?
        .into_iter()
        .map(|value| mark_record_from_cbor(value, text_id))
        .collect::<Result<Vec<_>>>()?;
    let inline_entries = expect_array_field(raw_inlines, "inlines")?
        .into_iter()
        .map(inline_record_from_cbor)
        .collect::<Result<Vec<_>>>()?;
    let inlines = admit_inline_entries(inline_entries, &runs)?;
    Ok(CanonicalTextParts {
        text_id,
        runs,
        deletions,
        marks,
        inlines,
    })
}

/// The admission rules of `inlines` that need the runs of the same text (ADR-0024 decision 1): the
/// entries are strictly ascending by OperationId, and each names a run whose payload is exactly
/// U+FFFC and whose scalar count is 1. A run with that payload and no entry is ordinary text. The
/// value and the kind of each entry were checked against the catalog as the entry was decoded.
fn admit_inline_entries(
    entries: Vec<(OperationId, InlineRecord)>,
    runs: &[CanonicalTextRun],
) -> Result<BTreeMap<OperationId, InlineRecord>> {
    let mut inlines = BTreeMap::new();
    let mut previous: Option<OperationId> = None;
    for (operation_id, record) in entries {
        if previous.is_some_and(|previous| previous >= operation_id) {
            return Err(CollabError::Structural(
                "snapshot text inline entries are not strictly ascending by operation id".into(),
            ));
        }
        previous = Some(operation_id);
        inlines.insert(operation_id, record);
    }
    if inlines.is_empty() {
        return Ok(inlines);
    }
    let mut bound = 0usize;
    for run in runs {
        if inlines.contains_key(&run.record.run_id) {
            if run.record.utf8 != INLINE_UTF8 || run.record.scalar_count != 1 {
                return Err(CollabError::Structural(
                    "snapshot text inline entry names a run that is not exactly one U+FFFC scalar"
                        .into(),
                ));
            }
            bound += 1;
        }
    }
    // A run identity is unique in a valid text, so an entry that found no run names none.
    if bound < inlines.len() {
        return Err(CollabError::Structural(
            "snapshot text inline entry names no run of the text".into(),
        ));
    }
    Ok(inlines)
}

fn validate_intervals(intervals: &[AtomInterval]) -> Result<()> {
    if intervals.is_empty() {
        return Err(CollabError::InvalidRange);
    }
    for interval in intervals {
        if interval.scalar_count == 0 {
            return Err(CollabError::InvalidRange);
        }
    }
    for pair in intervals.windows(2) {
        let a = pair[0];
        let b = pair[1];
        if a.run_id > b.run_id {
            return Err(CollabError::InvalidRange);
        }
        if a.run_id == b.run_id && a.start_scalar + a.scalar_count > b.start_scalar {
            return Err(CollabError::InvalidRange);
        }
    }
    Ok(())
}

fn mark_value_to_cbor(value: &MarkValue) -> Result<CborValue> {
    Ok(match value {
        MarkValue::Clear => CborValue::Array(vec![CborValue::Int(0)]),
        MarkValue::Set(value) => {
            CborValue::Array(vec![CborValue::Int(1), canonical_value_to_cbor(value)?])
        }
    })
}

fn canonical_value_to_cbor(value: &CanonicalValue) -> Result<CborValue> {
    Ok(match value {
        CanonicalValue::Null => CborValue::Null,
        CanonicalValue::Bool(value) => CborValue::Bool(*value),
        CanonicalValue::Int(value) => CborValue::Int(*value),
        CanonicalValue::Bytes(bytes) => CborValue::Bytes(bytes.clone()),
        CanonicalValue::Text(text) => CborValue::Text(text.clone()),
        CanonicalValue::Array(items) => CborValue::Array(
            items
                .iter()
                .map(canonical_value_to_cbor)
                .collect::<Result<Vec<_>>>()?,
        ),
        CanonicalValue::Map(items) => canonical_map(
            items
                .iter()
                .map(|(key, value)| {
                    Ok((
                        canonical_value_to_cbor(key)?,
                        canonical_value_to_cbor(value)?,
                    ))
                })
                .collect::<Result<Vec<_>>>()?,
        )
        .map_err(|error| CollabError::Codec(error.to_string()))?,
    })
}

fn optional_anchor_association_to_cbor(value: Option<AnchorAssociation>) -> CborValue {
    match value {
        Some(AnchorAssociation::BeforeConcurrent) => CborValue::Int(0),
        Some(AnchorAssociation::AfterConcurrent) => CborValue::Int(1),
        None => CborValue::Null,
    }
}

fn atom_ref_tag(atom_ref: AtomRef) -> u8 {
    match atom_ref {
        AtomRef::Start => 0,
        AtomRef::End => 1,
        AtomRef::Atom(_) => 2,
    }
}

fn encode_packed_operation_id(
    op_id: OperationId,
    actor_idx: &impl Fn(ActorId) -> Result<u32>,
    out: &mut Vec<u8>,
) -> Result<()> {
    encode_uvarint(u64::from(actor_idx(op_id.actor_id)?), out);
    encode_uvarint(op_id.actor_sequence, out);
    encode_uvarint(u64::from(op_id.operation_index), out);
    Ok(())
}

fn encode_packed_atom_id(
    atom_id: AtomId,
    actor_idx: &impl Fn(ActorId) -> Result<u32>,
    out: &mut Vec<u8>,
) -> Result<()> {
    encode_packed_operation_id(atom_id.run_id, actor_idx, out)?;
    encode_uvarint(u64::from(atom_id.scalar_offset), out);
    Ok(())
}

fn decode_packed_operation_id(
    actors: &[ActorId],
    used_actors: &mut [bool],
    bytes: &[u8],
    offset: &mut usize,
) -> Result<OperationId> {
    let actor_idx = usize::try_from(decode_uvarint_u32(bytes, offset).map_err(codec_error)?)
        .map_err(|_| CollabError::Structural("snapshot text actor index out of bounds".into()))?;
    let actor = *actors
        .get(actor_idx)
        .ok_or_else(|| CollabError::Structural("snapshot text actor index out of bounds".into()))?;
    used_actors[actor_idx] = true;
    let actor_seq = decode_uvarint(bytes, offset).map_err(codec_error)?;
    if actor_seq == 0 {
        return Err(CollabError::Structural(
            "snapshot text packed actor sequence must be non-zero".into(),
        ));
    }
    let op_index = decode_uvarint_u32(bytes, offset).map_err(codec_error)?;
    OperationId::new(actor, actor_seq, op_index)
}

fn decode_packed_atom_ref(
    tag: u8,
    actors: &[ActorId],
    used_actors: &mut [bool],
    bytes: &[u8],
    offset: &mut usize,
) -> Result<AtomRef> {
    match tag {
        0 => Ok(AtomRef::Start),
        1 => Ok(AtomRef::End),
        2 => {
            let run_id = decode_packed_operation_id(actors, used_actors, bytes, offset)?;
            let scalar_offset = decode_uvarint_u32(bytes, offset).map_err(codec_error)?;
            Ok(AtomRef::Atom(AtomId {
                run_id,
                scalar_offset,
            }))
        }
        _ => Err(CollabError::Structural(
            "invalid origin tag in snapshot text run flags".into(),
        )),
    }
}

fn mark_record_from_cbor(value: CborValue, text_id: TextId) -> Result<MarkRecord> {
    let items = expect_array(value, 8, "mark-record").map_err(codec_error)?;
    let operation_id = operation_id_from_cbor(items[0].clone())?;
    let key = expect_text(items[1].clone(), "mark-key").map_err(codec_error)?;
    let start = text_anchor_from_cbor(items[2].clone())?;
    let end = text_anchor_from_cbor(items[3].clone())?;
    let value = mark_value_from_cbor(items[4].clone())?;
    let boundary_mode = mark_boundary_mode_from_u64(
        expect_u64(items[5].clone(), "mark-boundary-mode").map_err(codec_error)?,
    )?;
    let explicit_start_association = optional_anchor_association_from_cbor(items[6].clone())?;
    let explicit_end_association = optional_anchor_association_from_cbor(items[7].clone())?;
    if start.text_id != text_id || end.text_id != text_id {
        return Err(CollabError::InvalidRange);
    }
    // ADR-0024 decision 3, rule M2: a snapshot admits a mark exactly as a change does. The empty key
    // is outside the catalog, so it keeps the class it always had.
    validate_mark(&key, &value)?;
    Ok(MarkRecord {
        operation_id,
        span: TextMarkSpan {
            text_id,
            start,
            end,
            key,
            value,
            boundary_mode,
            explicit_start_association,
            explicit_end_association,
        },
    })
}

fn inline_record_from_cbor(value: CborValue) -> Result<(OperationId, InlineRecord)> {
    let items = expect_array(value, 3, "inline-record").map_err(codec_error)?;
    let operation_id = operation_id_from_cbor(items[0].clone())?;
    let kind_id = expect_text(items[1].clone(), "inline-kind").map_err(codec_error)?;
    let value = canonical_value_from_cbor(items[2].clone())?;
    // ADR-0024 decision 1, rule I5: a snapshot admits an inline exactly as a change does, with the
    // one class of the text catalogs.
    let kind = InlineKind::from_id(&kind_id).ok_or(CollabError::InvalidRange)?;
    validate_inline(kind, &value)?;
    Ok((operation_id, InlineRecord { kind, value }))
}

fn mark_value_from_cbor(value: CborValue) -> Result<MarkValue> {
    let items = expect_array(value.clone(), 1, "mark-value")
        .or_else(|_| expect_array(value.clone(), 2, "mark-value"))
        .map_err(codec_error)?;
    match expect_u64(items[0].clone(), "mark-value-tag").map_err(codec_error)? {
        0 if items.len() == 1 => Ok(MarkValue::Clear),
        1 if items.len() == 2 => Ok(MarkValue::Set(canonical_value_from_cbor(items[1].clone())?)),
        _ => Err(CollabError::Structural("invalid mark value".into())),
    }
}

fn canonical_value_from_cbor(value: CborValue) -> Result<CanonicalValue> {
    Ok(match value {
        CborValue::Null => CanonicalValue::Null,
        CborValue::Bool(value) => CanonicalValue::Bool(value),
        CborValue::Int(value) => CanonicalValue::Int(value),
        CborValue::Bytes(value) => CanonicalValue::Bytes(value),
        // Same payload as `Bytes`; identical on re-encode.
        CborValue::BytesInline { buf, len } => CanonicalValue::Bytes(
            buf.get(..len)
                .ok_or_else(|| CollabError::Structural("invalid inline byte length".into()))?
                .to_vec(),
        ),
        CborValue::Text(value) => CanonicalValue::Text(value),
        CborValue::Array(items) => CanonicalValue::Array(
            items
                .into_iter()
                .map(canonical_value_from_cbor)
                .collect::<Result<Vec<_>>>()?,
        ),
        CborValue::Map(items) => CanonicalValue::Map(
            items
                .into_iter()
                .map(|(key, value)| {
                    Ok((
                        canonical_value_from_cbor(key)?,
                        canonical_value_from_cbor(value)?,
                    ))
                })
                .collect::<Result<Vec<_>>>()?,
        ),
        // Decode never produces the encode-side splice variants.
        CborValue::Preencoded(_) | CborValue::BytesShared(_) => {
            return Err(CollabError::Structural(
                "pre-encoded CBOR is not a decodable canonical value".into(),
            ));
        }
    })
}

fn optional_anchor_association_from_cbor(value: CborValue) -> Result<Option<AnchorAssociation>> {
    match value {
        CborValue::Null => Ok(None),
        value => Ok(Some(anchor_association_from_u64(
            expect_u64(value, "anchor-association").map_err(codec_error)?,
        )?)),
    }
}

fn mark_boundary_mode_from_u64(value: u64) -> Result<MarkBoundaryMode> {
    match value {
        0 => Ok(MarkBoundaryMode::Fixed),
        1 => Ok(MarkBoundaryMode::Expanding),
        2 => Ok(MarkBoundaryMode::Explicit),
        _ => Err(CollabError::Structural("invalid mark boundary mode".into())),
    }
}

fn map_fields(value: CborValue, shape: &'static str) -> Result<BTreeMap<String, CborValue>> {
    let CborValue::Map(items) = value else {
        return Err(CollabError::Codec(format!("invalid CBOR shape: {shape}")));
    };
    let mut out = BTreeMap::new();
    for (key, value) in items {
        let key = expect_text(key, shape).map_err(codec_error)?;
        if out.insert(key, value).is_some() {
            return Err(CollabError::Codec("duplicate map field".into()));
        }
    }
    Ok(out)
}

fn take_field(fields: &mut BTreeMap<String, CborValue>, key: &str) -> Result<CborValue> {
    fields
        .remove(key)
        .ok_or_else(|| CollabError::Structural(format!("missing field {key}")))
}

fn expect_array_field(value: CborValue, shape: &'static str) -> Result<Vec<CborValue>> {
    match value {
        CborValue::Array(items) => Ok(items),
        _ => Err(CollabError::Codec(format!("invalid CBOR shape: {shape}"))),
    }
}

fn codec_error(error: collab_codec::CodecError) -> CollabError {
    error.into()
}

/// Replaces the shape name of a codec error when it matches `from` exactly.
/// Every other error passes through unchanged.
fn rename_shape(error: CollabError, from: &str, to: &str) -> CollabError {
    match error {
        CollabError::Codec(message) if message == format!("invalid CBOR shape: {from}") => {
            CollabError::Codec(format!("invalid CBOR shape: {to}"))
        }
        other => other,
    }
}

/// Decodes an operation identity at the TL site. The shared codec names the
/// actor and sequence components `actor-id` and `actor-sequence`; HEAD TL names
/// them `operation-actor` and `operation-sequence`. The order and classes match.
fn operation_id_from_cbor(value: CborValue) -> Result<OperationId> {
    identifier_cbor::operation_id_from_cbor(value).map_err(|error| {
        rename_shape(
            rename_shape(error, "actor-id", "operation-actor"),
            "actor-sequence",
            "operation-sequence",
        )
    })
}

/// Decodes an atom identity at the TL site in HEAD order: the run identity is
/// decoded before the scalar offset, so an atom with two malformed components
/// reports the run error.
fn atom_id_from_cbor(value: CborValue) -> Result<AtomId> {
    let items = expect_array(value, 2, "atom-id")?;
    let run_id = operation_id_from_cbor(items[0].clone())?;
    let scalar_offset = expect_u64(items[1].clone(), "atom-scalar-offset")?;
    Ok(AtomId {
        run_id,
        scalar_offset: u32::try_from(scalar_offset).map_err(|_| CollabError::InvalidRange)?,
    })
}

/// Decodes an atom reference at the TL site. HEAD TL accepts only one- and
/// two-element arrays before it reads the tag, so other lengths are a shape
/// error, and an unknown tag or a tag with the wrong length is `Structural`
/// with the message `invalid atom ref`.
fn atom_ref_from_cbor(value: CborValue) -> Result<AtomRef> {
    let items = match value {
        CborValue::Array(items) if matches!(items.len(), 1 | 2) => items,
        _ => return Err(CollabError::Codec("invalid CBOR shape: atom-ref".into())),
    };
    let len = items.len();
    let tag = expect_u64(items[0].clone(), "atom-ref-tag")?;
    match (tag, len) {
        (0, 1) => Ok(AtomRef::Start),
        (1, 1) => Ok(AtomRef::End),
        (2, 2) => Ok(AtomRef::Atom(atom_id_from_cbor(items[1].clone())?)),
        _ => Err(CollabError::Structural("invalid atom ref".into())),
    }
}

/// Decodes a text anchor at the TL site. The anchor text identity is named
/// `anchor-text-id`, the references use the TL rules above, and the association
/// is decoded last.
fn text_anchor_from_cbor(value: CborValue) -> Result<TextAnchor> {
    let items = expect_array(value, 4, "text-anchor")?;
    Ok(TextAnchor {
        text_id: TextId::from_cbor(items[0].clone())
            .map_err(|error| rename_shape(error, "text-id", "anchor-text-id"))?,
        left: atom_ref_from_cbor(items[1].clone())?,
        right: atom_ref_from_cbor(items[2].clone())?,
        association: anchor_association_from_u64(expect_u64(
            items[3].clone(),
            "anchor-association",
        )?)?,
    })
}

/// Decodes an anchor association at the TL site. HEAD TL reports a tag outside
/// the closed set as `Structural`, where the shared codec reports `InvalidAnchor`.
fn anchor_association_from_u64(value: u64) -> Result<AnchorAssociation> {
    identifier_cbor::anchor_association_from_u64(value)
        .map_err(|_| CollabError::Structural("invalid anchor association".into()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use collab_types::ActorId;

    /// RM4.5 R3 item 4: `decode_canonical_text` reads its text identity through the shared
    /// codec. This pins the pre-consolidation outcome of the site: a value that is not a byte
    /// string is a codec error that names `text-id`, and a byte string of the wrong width is
    /// `InvalidIdLength`.
    #[test]
    fn canonical_text_id_decoder_keeps_its_head_outcomes() {
        let state =
            |text_id: CborValue| CborValue::Map(vec![(CborValue::Text("text_id".into()), text_id)]);
        let shape = CollabError::Codec("invalid CBOR shape: text-id".into());
        for malformed in [
            CborValue::Text("x".into()),
            CborValue::Int(7),
            CborValue::Null,
        ] {
            assert_eq!(decode_canonical_text(state(malformed)).unwrap_err(), shape);
        }
        for width in [0usize, 15, 17, 32] {
            assert_eq!(
                decode_canonical_text(state(CborValue::Bytes(vec![1; width]))).unwrap_err(),
                CollabError::InvalidIdLength {
                    expected: 16,
                    actual: width
                }
            );
        }
        // A well-formed identifier passes the site and the decoder moves on to the next field.
        assert_eq!(
            decode_canonical_text(state(CborValue::Bytes(vec![1; 16]))).unwrap_err(),
            CollabError::Structural("missing field runs".into()),
        );
    }

    struct ExistingAtomsHappenBefore;
    impl CausalContext for ExistingAtomsHappenBefore {
        fn operation_happens_before(&self, candidate: OperationId, current: OperationId) -> bool {
            if candidate.actor_id == current.actor_id
                && candidate.actor_sequence == current.actor_sequence
            {
                return candidate.operation_index < current.operation_index;
            }
            true
        }
    }

    fn op(actor_hex: &str, sequence: u64) -> OperationId {
        OperationId::new(ActorId::from_hex(actor_hex).unwrap(), sequence, 0).unwrap()
    }

    /// Rewrites run `index` of a canonical text value: its left origin and
    /// head side, so the run's head parent becomes `left_origin`.
    fn with_run_parent(value: &CborValue, index: usize, left_origin: AtomRef) -> CborValue {
        let mut decoded = decode_canonical_text(value.clone()).unwrap();
        decoded.runs[index].record.left_origin = left_origin;
        decoded.runs[index].head_side = Side::Right;
        encode_canonical_text(
            decoded.text_id,
            decoded.runs,
            decoded.deletions,
            &decoded.marks,
            &decoded.inlines,
        )
        .unwrap()
    }

    #[test]
    fn production_decode_rejects_runs_whose_parent_chain_misses_the_root() {
        let text_id = TextId::from_bytes([5; 16]);
        let a = op("0000000000000000000000000000000a", 1);
        let b = op("0000000000000000000000000000000b", 1);
        let mut text = RunCompressedTextState::new(text_id);
        text.apply_insert_run(
            a,
            &TextInsertRun::new(text_id, AtomRef::Start, AtomRef::End, "ab").unwrap(),
            &ExistingAtomsHappenBefore,
        )
        .unwrap();
        let tail = text
            .anchor_at(2, AnchorAssociation::BeforeConcurrent)
            .unwrap();
        text.apply_insert_run(
            b,
            &TextInsertRun::new(text_id, tail.left, tail.right, "c").unwrap(),
            &ExistingAtomsHappenBefore,
        )
        .unwrap();
        assert_eq!(text.visible_text(), "abc");
        let valid = text.canonical_cbor().unwrap();
        RunCompressedTextState::from_canonical_cbor(valid.clone()).unwrap();

        // Run b (index 1) hangs from its own head: a self cycle.
        let own_head = with_run_parent(&valid, 1, AtomRef::Atom(AtomId::new(b, 0)));
        // Run a (index 0) hangs from run b, which hangs from run a.
        let two_cycle = with_run_parent(&valid, 0, AtomRef::Atom(AtomId::new(b, 0)));
        for (label, value) in [("own head", own_head), ("two-run cycle", two_cycle)] {
            let decoded = std::panic::catch_unwind(|| {
                RunCompressedTextState::from_canonical_cbor(value.clone())
            });
            assert!(
                matches!(decoded, Ok(Err(CollabError::Structural(_)))),
                "{label}: a run unreachable from the root must be rejected, got {decoded:?}"
            );
        }
    }

    /// Causal context that refuses exactly one run, to inject a causal failure at one
    /// delete interval.
    struct RefuseRun(OperationId);

    impl CausalContext for RefuseRun {
        fn operation_happens_before(&self, candidate: OperationId, _current: OperationId) -> bool {
            candidate != self.0
        }
    }

    /// Failure detected (RM4.2 item 4): a multi-interval `DeleteAtoms` applied an earlier
    /// interval before a later interval failed, so the text kept a partial delete. Each
    /// failure kind is injected at every interval index in turn: a causal refusal, an
    /// unknown run, and a range past the run's scalars. Every failing call must return the
    /// expected error class and leave the whole state (runs, deletions, marks, visible
    /// text, canonical bytes) equal to the state captured before the call.
    #[test]
    fn delete_atoms_is_all_or_nothing_at_every_interval() {
        let text_id = TextId::from_bytes([3; 16]);
        let actors = [
            "0000000000000000000000000000000a",
            "0000000000000000000000000000000b",
            "0000000000000000000000000000000c",
            "0000000000000000000000000000000d",
        ];
        let mut text = RunCompressedTextState::new(text_id);
        let mut runs = Vec::new();
        let mut left = AtomRef::Start;
        for hex in actors {
            let run = op(hex, 1);
            let insert = TextInsertRun::new(text_id, left, AtomRef::End, "ab").unwrap();
            text.apply_insert_run(run, &insert, &ExistingAtomsHappenBefore)
                .unwrap();
            runs.push(run);
            left = AtomRef::Atom(AtomId::new(run, 1));
        }
        let whole_run = |run: OperationId| AtomInterval {
            run_id: run,
            start_scalar: 0,
            scalar_count: 2,
        };
        let valid: Vec<AtomInterval> = runs.iter().copied().map(whole_run).collect();
        let delete_id = op("000000000000000000000000000000ff", 2);
        let before = text.clone();
        let before_bytes = text.canonical_bytes().unwrap();
        let before_text = text.visible_text();

        // Positive control: the same intervals apply in full.
        let mut applied = text.clone();
        applied
            .apply_delete_atoms(
                delete_id,
                &TextDeleteAtoms {
                    text_id,
                    intervals: valid.clone(),
                },
                &ExistingAtomsHappenBefore,
            )
            .unwrap();
        assert_eq!(applied.visible_text(), "");

        for index in 0..valid.len() {
            // An unknown run that sorts exactly where the original run sorts, so the
            // interval order check still passes and the run lookup is what fails.
            let unknown = OperationId::new(runs[index].actor_id, 1, 7).unwrap();
            let cases: [(&str, Vec<AtomInterval>, CollabError); 3] = [
                ("causal refusal", valid.clone(), CollabError::UnknownAtom),
                (
                    "unknown run",
                    {
                        let mut intervals = valid.clone();
                        intervals[index] = AtomInterval {
                            run_id: unknown,
                            start_scalar: 0,
                            scalar_count: 1,
                        };
                        intervals
                    },
                    CollabError::UnknownAtom,
                ),
                (
                    "range past run",
                    {
                        let mut intervals = valid.clone();
                        intervals[index] = AtomInterval {
                            run_id: runs[index],
                            start_scalar: 1,
                            scalar_count: 5,
                        };
                        intervals
                    },
                    CollabError::InvalidRange,
                ),
            ];
            for (label, intervals, expected) in cases {
                let mut state = before.clone();
                let delete = TextDeleteAtoms { text_id, intervals };
                let error = if label == "causal refusal" {
                    state
                        .apply_delete_atoms(delete_id, &delete, &RefuseRun(runs[index]))
                        .unwrap_err()
                } else {
                    state
                        .apply_delete_atoms(delete_id, &delete, &ExistingAtomsHappenBefore)
                        .unwrap_err()
                };
                assert_eq!(error, expected, "{label} at interval {index}");
                assert!(
                    state.structurally_equal(&before),
                    "{label} at interval {index} left a partial delete"
                );
                assert_eq!(
                    state.canonical_bytes().unwrap(),
                    before_bytes,
                    "{label} at interval {index}"
                );
                assert_eq!(
                    state.visible_text(),
                    before_text,
                    "{label} at interval {index}"
                );
            }
        }
    }

    /// Failure detected (RM4.2 item 4): an insert that is refused after a run or a head
    /// index was written leaves a half-inserted run in the text. Every refusal (an unknown
    /// left or right origin, a causal refusal of the left origin, and an empty payload)
    /// must return its error with the whole state unchanged, and a valid insert over the
    /// same state must still apply.
    #[test]
    fn insert_run_is_all_or_nothing_for_every_refusal() {
        let text_id = TextId::from_bytes([4; 16]);
        let base_actor = op("0000000000000000000000000000000a", 1);
        let mut text = RunCompressedTextState::new(text_id);
        text.apply_insert_run(
            base_actor,
            &TextInsertRun::new(text_id, AtomRef::Start, AtomRef::End, "ab").unwrap(),
            &ExistingAtomsHappenBefore,
        )
        .unwrap();
        let unknown = AtomRef::Atom(AtomId::new(op("0000000000000000000000000000000b", 1), 0));
        let insert_id = op("0000000000000000000000000000000c", 2);
        let before = text.clone();
        let before_bytes = text.canonical_bytes().unwrap();
        let before_text = text.visible_text();
        let cases: [(&str, TextInsertRun, CollabError, bool); 4] = [
            (
                "unknown left origin",
                TextInsertRun {
                    text_id,
                    left_origin: unknown,
                    right_origin: AtomRef::End,
                    utf8: b"x".to_vec(),
                },
                CollabError::UnknownAtom,
                false,
            ),
            (
                "unknown right origin",
                TextInsertRun {
                    text_id,
                    left_origin: AtomRef::Start,
                    right_origin: unknown,
                    utf8: b"x".to_vec(),
                },
                CollabError::UnknownAtom,
                false,
            ),
            (
                "causal refusal of the left origin",
                TextInsertRun {
                    text_id,
                    left_origin: AtomRef::Atom(AtomId::new(base_actor, 0)),
                    right_origin: AtomRef::End,
                    utf8: b"x".to_vec(),
                },
                CollabError::UnknownAtom,
                true,
            ),
            (
                "empty payload",
                TextInsertRun {
                    text_id,
                    left_origin: AtomRef::Start,
                    right_origin: AtomRef::End,
                    utf8: Vec::new(),
                },
                CollabError::EmptyInsertRun,
                false,
            ),
        ];
        for (label, insert, expected, refuse_left_run) in cases {
            let mut state = before.clone();
            let error = if refuse_left_run {
                state
                    .apply_insert_run(insert_id, &insert, &RefuseRun(base_actor))
                    .unwrap_err()
            } else {
                state
                    .apply_insert_run(insert_id, &insert, &ExistingAtomsHappenBefore)
                    .unwrap_err()
            };
            assert_eq!(error, expected, "{label}");
            assert!(
                state.structurally_equal(&before),
                "{label} changed the text before refusing"
            );
            assert_eq!(state.canonical_bytes().unwrap(), before_bytes, "{label}");
            assert_eq!(state.visible_text(), before_text, "{label}");
        }
        let mut applied = before.clone();
        applied
            .apply_insert_run(
                insert_id,
                &TextInsertRun::new(text_id, AtomRef::Start, AtomRef::End, "z").unwrap(),
                &ExistingAtomsHappenBefore,
            )
            .unwrap();
        assert_eq!(applied.visible_text(), "abz");
    }

    /// Failure detected (RM4.2 item 4): a mark whose key is empty, whose start or end
    /// anchor names an unknown run, or whose anchor is causally refused is recorded before
    /// the rejection, so the text would carry a mark that the rejection should have
    /// prevented. Each refusal must return its error with the whole state unchanged.
    #[test]
    fn mark_span_is_all_or_nothing_for_every_refusal() {
        let text_id = TextId::from_bytes([5; 16]);
        let base_actor = op("0000000000000000000000000000000a", 1);
        let mut text = RunCompressedTextState::new(text_id);
        text.apply_insert_run(
            base_actor,
            &TextInsertRun::new(text_id, AtomRef::Start, AtomRef::End, "abc").unwrap(),
            &ExistingAtomsHappenBefore,
        )
        .unwrap();
        let start = text
            .anchor_at(0, AnchorAssociation::BeforeConcurrent)
            .unwrap();
        let end = text
            .anchor_at(3, AnchorAssociation::AfterConcurrent)
            .unwrap();
        let mark_id = op("0000000000000000000000000000000d", 2);
        let span = |key: &str, start: TextAnchor, end: TextAnchor| TextMarkSpan {
            text_id,
            start,
            end,
            key: key.to_owned(),
            value: MarkValue::Set(CanonicalValue::Bool(true)),
            boundary_mode: MarkBoundaryMode::Fixed,
            explicit_start_association: None,
            explicit_end_association: None,
        };
        let unknown_anchor = TextAnchor {
            text_id,
            left: AtomRef::Atom(AtomId::new(op("0000000000000000000000000000000e", 1), 0)),
            right: AtomRef::End,
            association: AnchorAssociation::BeforeConcurrent,
        };
        let before = text.clone();
        let before_bytes = text.canonical_bytes().unwrap();
        let before_text = text.visible_text();

        let mut state = before.clone();
        let error = state
            .apply_mark_span(mark_id, span("", start, end), &ExistingAtomsHappenBefore)
            .unwrap_err();
        assert_eq!(error, CollabError::InvalidRange, "empty key");
        assert!(
            state.structurally_equal(&before),
            "empty key changed the text before refusing"
        );

        let mut state = before.clone();
        let error = state
            .apply_mark_span(
                mark_id,
                span("core.bold", unknown_anchor, end),
                &ExistingAtomsHappenBefore,
            )
            .unwrap_err();
        assert_eq!(error, CollabError::InvalidAnchor, "unknown start anchor");
        assert!(
            state.structurally_equal(&before),
            "unknown start anchor changed the text before refusing"
        );

        let mut state = before.clone();
        let error = state
            .apply_mark_span(
                mark_id,
                span("core.bold", start, end),
                &RefuseRun(base_actor),
            )
            .unwrap_err();
        assert_eq!(
            error,
            CollabError::InvalidAnchor,
            "causal refusal of the anchor"
        );
        assert!(
            state.structurally_equal(&before),
            "causal refusal changed the text before refusing"
        );
        assert_eq!(state.canonical_bytes().unwrap(), before_bytes);
        assert_eq!(state.visible_text(), before_text);

        let mut applied = before.clone();
        applied
            .apply_mark_span(
                mark_id,
                span("core.bold", start, end),
                &ExistingAtomsHappenBefore,
            )
            .unwrap();
        assert_eq!(applied.marks().len(), 1);
    }

    /// Failure detected (RM4.2 failure 4.3): a rejected operation must leave the canonical
    /// cache the same allocation, with the same bytes and digest, and the cached bytes must
    /// still decode to the same canonical state. The cache is invalidated only after
    /// validation, so a rejection keeps it; the positive control shows that an applied
    /// operation replaces it. The digest is an in-process content hash (collab-text has no
    /// SHA-256 dependency), so it compares equal bytes only within one run.
    #[test]
    fn rejected_text_operations_keep_the_canonical_cache() {
        use std::hash::{Hash, Hasher};
        use std::sync::Arc;

        fn digest(bytes: &[u8]) -> u64 {
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            bytes.hash(&mut hasher);
            hasher.finish()
        }

        let text_id = TextId::from_bytes([8; 16]);
        let first = op("0000000000000000000000000000000a", 1);
        let second = op("0000000000000000000000000000000b", 1);
        let mut text = RunCompressedTextState::new(text_id);
        text.apply_insert_run(
            first,
            &TextInsertRun::new(text_id, AtomRef::Start, AtomRef::End, "ab").unwrap(),
            &ExistingAtomsHappenBefore,
        )
        .unwrap();
        text.apply_insert_run(
            second,
            &TextInsertRun::new(
                text_id,
                AtomRef::Atom(AtomId::new(first, 1)),
                AtomRef::End,
                "c",
            )
            .unwrap(),
            &ExistingAtomsHappenBefore,
        )
        .unwrap();
        let fragment = text.canonical_fragment_cached().unwrap();
        let before = text.clone();
        assert!(
            Arc::ptr_eq(&before.canonical_fragment_cached().unwrap(), &fragment),
            "a clone must share the cached fragment"
        );

        let mark_id = op("000000000000000000000000000000ff", 2);
        let insert_id = op("000000000000000000000000000000fe", 2);
        let unknown_run = op("0000000000000000000000000000000e", 1);
        let valid_interval = AtomInterval {
            run_id: first,
            start_scalar: 0,
            scalar_count: 1,
        };
        let refusal = RefuseRun(first);
        let base_span = TextMarkSpan {
            text_id,
            start: text
                .anchor_at(0, AnchorAssociation::BeforeConcurrent)
                .unwrap(),
            end: text
                .anchor_at(3, AnchorAssociation::AfterConcurrent)
                .unwrap(),
            key: "core.bold".into(),
            value: MarkValue::Set(CanonicalValue::Bool(true)),
            boundary_mode: MarkBoundaryMode::Fixed,
            explicit_start_association: None,
            explicit_end_association: None,
        };
        let unknown_anchor = TextAnchor {
            text_id,
            left: AtomRef::Atom(AtomId::new(unknown_run, 0)),
            right: AtomRef::End,
            association: AnchorAssociation::BeforeConcurrent,
        };
        let rejected_delete = |state: &mut RunCompressedTextState, intervals: Vec<AtomInterval>| {
            state.apply_delete_atoms(
                mark_id,
                &TextDeleteAtoms { text_id, intervals },
                &ExistingAtomsHappenBefore,
            )
        };
        let rejections: [(&str, Result<()>, CollabError); 6] = [
            (
                "delete of an unknown run",
                rejected_delete(
                    &mut before.clone(),
                    vec![AtomInterval {
                        run_id: unknown_run,
                        start_scalar: 0,
                        scalar_count: 1,
                    }],
                ),
                CollabError::UnknownAtom,
            ),
            (
                "delete with a later interval out of range",
                rejected_delete(
                    &mut before.clone(),
                    vec![
                        valid_interval,
                        AtomInterval {
                            run_id: second,
                            start_scalar: 0,
                            scalar_count: 5,
                        },
                    ],
                ),
                CollabError::InvalidRange,
            ),
            (
                "insert with an unknown left origin",
                before.clone().apply_insert_run(
                    insert_id,
                    &TextInsertRun::new(
                        text_id,
                        AtomRef::Atom(AtomId::new(unknown_run, 0)),
                        AtomRef::End,
                        "x",
                    )
                    .unwrap(),
                    &ExistingAtomsHappenBefore,
                ),
                CollabError::UnknownAtom,
            ),
            (
                "insert refused on its right origin",
                before.clone().apply_insert_run(
                    insert_id,
                    &TextInsertRun::new(
                        text_id,
                        AtomRef::Start,
                        AtomRef::Atom(AtomId::new(first, 0)),
                        "x",
                    )
                    .unwrap(),
                    &refusal,
                ),
                CollabError::UnknownAtom,
            ),
            (
                "mark with an empty key",
                before.clone().apply_mark_span(
                    mark_id,
                    TextMarkSpan {
                        key: String::new(),
                        ..base_span.clone()
                    },
                    &ExistingAtomsHappenBefore,
                ),
                CollabError::InvalidRange,
            ),
            (
                "mark with an unknown start anchor",
                before.clone().apply_mark_span(
                    mark_id,
                    TextMarkSpan {
                        start: unknown_anchor,
                        ..base_span.clone()
                    },
                    &ExistingAtomsHappenBefore,
                ),
                CollabError::InvalidAnchor,
            ),
        ];
        for (label, result, expected) in rejections {
            assert_eq!(result.unwrap_err(), expected, "{label}");
        }
        // Each rejection is checked on its own state: the cache must be the same allocation.
        let mut state = before.clone();
        assert!(rejected_delete(
            &mut state,
            vec![AtomInterval {
                run_id: unknown_run,
                start_scalar: 0,
                scalar_count: 1,
            }],
        )
        .is_err());
        let mut state_insert = before.clone();
        assert!(state_insert
            .apply_insert_run(
                insert_id,
                &TextInsertRun::new(
                    text_id,
                    AtomRef::Start,
                    AtomRef::Atom(AtomId::new(first, 0)),
                    "x",
                )
                .unwrap(),
                &refusal,
            )
            .is_err());
        let mut state_mark = before.clone();
        assert!(state_mark
            .apply_mark_span(
                mark_id,
                TextMarkSpan {
                    key: String::new(),
                    ..base_span.clone()
                },
                &ExistingAtomsHappenBefore,
            )
            .is_err());
        for (label, state) in [
            ("delete", &state),
            ("insert", &state_insert),
            ("mark", &state_mark),
        ] {
            let after = state.canonical_fragment_cached().unwrap();
            assert!(
                Arc::ptr_eq(&after, &fragment),
                "{label}: the rejected operation dropped the canonical cache"
            );
            assert_eq!(after.as_bytes(), fragment.as_bytes(), "{label}");
            assert_eq!(
                digest(after.as_bytes()),
                digest(fragment.as_bytes()),
                "{label}"
            );
            let decoded = RunCompressedTextState::from_canonical_cbor(
                collab_codec::decode_canonical(after.as_bytes()).unwrap(),
            )
            .unwrap();
            assert_eq!(
                decoded.canonical_bytes().unwrap(),
                after.as_bytes(),
                "{label}: the cached bytes no longer decode to the same state"
            );
            assert_eq!(decoded.visible_text(), "abc", "{label}");
        }

        // Positive control: an applied delete replaces the cache.
        let mut applied = before.clone();
        rejected_delete(&mut applied, vec![valid_interval]).unwrap();
        let replaced = applied.canonical_fragment_cached().unwrap();
        assert!(!Arc::ptr_eq(&replaced, &fragment));
        assert_ne!(replaced.as_bytes(), fragment.as_bytes());
    }

    /// Failure detected (RM4.2 item 4, failure 4.5): an insert refused for a causal refusal
    /// of its right origin must leave the text unchanged with the HEAD class. The left origin
    /// was the only causal refusal covered before.
    #[test]
    fn insert_refused_on_its_right_origin_leaves_the_text_unchanged() {
        let text_id = TextId::from_bytes([9; 16]);
        let base_actor = op("0000000000000000000000000000000a", 1);
        let mut text = RunCompressedTextState::new(text_id);
        text.apply_insert_run(
            base_actor,
            &TextInsertRun::new(text_id, AtomRef::Start, AtomRef::End, "ab").unwrap(),
            &ExistingAtomsHappenBefore,
        )
        .unwrap();
        let insert_id = op("0000000000000000000000000000000c", 2);
        let insert = TextInsertRun::new(
            text_id,
            AtomRef::Start,
            AtomRef::Atom(AtomId::new(base_actor, 0)),
            "x",
        )
        .unwrap();
        let before = text.clone();
        let before_bytes = before.canonical_bytes().unwrap();

        let mut state = before.clone();
        let error = state
            .apply_insert_run(insert_id, &insert, &RefuseRun(base_actor))
            .unwrap_err();
        assert_eq!(error, CollabError::UnknownAtom, "right origin refusal");
        assert!(
            state.structurally_equal(&before),
            "right origin refusal changed the text before refusing"
        );
        assert_eq!(state.canonical_bytes().unwrap(), before_bytes);
        assert_eq!(state.visible_text(), "ab");

        let mut applied = before.clone();
        applied
            .apply_insert_run(insert_id, &insert, &ExistingAtomsHappenBefore)
            .unwrap();
        assert_eq!(applied.visible_text(), "xab");
    }

    /// Failure detected (RM4.2 failure 4.5): fault injection covered DeleteAtoms and InsertRun
    /// but not MarkSpan, so a failure at the start or the end anchor was never exercised. The
    /// start anchor names the first run and the end anchor names the second run, so refusing
    /// one run fails exactly one anchor. Every failure must return its class and leave the
    /// text unchanged, whichever anchor fails.
    #[test]
    fn mark_span_is_all_or_nothing_at_each_anchor() {
        let text_id = TextId::from_bytes([10; 16]);
        let first = op("0000000000000000000000000000000a", 1);
        let second = op("0000000000000000000000000000000b", 1);
        let mut text = RunCompressedTextState::new(text_id);
        text.apply_insert_run(
            first,
            &TextInsertRun::new(text_id, AtomRef::Start, AtomRef::End, "ab").unwrap(),
            &ExistingAtomsHappenBefore,
        )
        .unwrap();
        text.apply_insert_run(
            second,
            &TextInsertRun::new(
                text_id,
                AtomRef::Atom(AtomId::new(first, 1)),
                AtomRef::End,
                "c",
            )
            .unwrap(),
            &ExistingAtomsHappenBefore,
        )
        .unwrap();
        assert_eq!(text.visible_text(), "abc");
        let start = text
            .anchor_at(0, AnchorAssociation::BeforeConcurrent)
            .unwrap();
        let end = text
            .anchor_at(3, AnchorAssociation::AfterConcurrent)
            .unwrap();
        assert_eq!(start.right, AtomRef::Atom(AtomId::new(first, 0)));
        assert_eq!(end.left, AtomRef::Atom(AtomId::new(second, 0)));
        let unknown = op("0000000000000000000000000000000e", 1);
        let unknown_start = TextAnchor {
            text_id,
            left: AtomRef::Atom(AtomId::new(unknown, 0)),
            right: AtomRef::End,
            association: AnchorAssociation::BeforeConcurrent,
        };
        let unknown_end = TextAnchor {
            text_id,
            left: AtomRef::Atom(AtomId::new(unknown, 0)),
            right: AtomRef::End,
            association: AnchorAssociation::AfterConcurrent,
        };
        let mark_id = op("0000000000000000000000000000000d", 2);
        let span = |key: &str, start: TextAnchor, end: TextAnchor| TextMarkSpan {
            text_id,
            start,
            end,
            key: key.to_owned(),
            value: MarkValue::Set(CanonicalValue::Bool(true)),
            boundary_mode: MarkBoundaryMode::Fixed,
            explicit_start_association: None,
            explicit_end_association: None,
        };
        let before = text.clone();
        let before_bytes = before.canonical_bytes().unwrap();
        let before_text = before.visible_text();

        fn refused_unchanged(
            label: &str,
            before: &RunCompressedTextState,
            mark_id: OperationId,
            span: TextMarkSpan,
            causal: &impl CausalContext,
            expected: CollabError,
        ) {
            let mut state = before.clone();
            let error = state.apply_mark_span(mark_id, span, causal).unwrap_err();
            assert_eq!(error, expected, "{label}");
            assert!(
                state.structurally_equal(before),
                "{label} changed the text before refusing"
            );
            assert_eq!(
                state.canonical_bytes().unwrap(),
                before.canonical_bytes().unwrap(),
                "{label}"
            );
            assert_eq!(state.visible_text(), before.visible_text(), "{label}");
        }
        let accept = ExistingAtomsHappenBefore;
        refused_unchanged(
            "unknown start anchor",
            &before,
            mark_id,
            span("core.bold", unknown_start, end),
            &accept,
            CollabError::InvalidAnchor,
        );
        refused_unchanged(
            "unknown end anchor",
            &before,
            mark_id,
            span("core.bold", start, unknown_end),
            &accept,
            CollabError::InvalidAnchor,
        );
        refused_unchanged(
            "causal refusal of the start anchor",
            &before,
            mark_id,
            span("core.bold", start, end),
            &RefuseRun(first),
            CollabError::InvalidAnchor,
        );
        refused_unchanged(
            "causal refusal of the end anchor",
            &before,
            mark_id,
            span("core.bold", start, end),
            &RefuseRun(second),
            CollabError::InvalidAnchor,
        );
        refused_unchanged(
            "empty key",
            &before,
            mark_id,
            span("", start, end),
            &accept,
            CollabError::InvalidRange,
        );
        assert_eq!(before.visible_text(), before_text);
        assert_eq!(before.canonical_bytes().unwrap(), before_bytes);

        // Positive controls: the mark applies when nothing is refused, and a refusal of a run
        // that no anchor names does not fail the mark.
        let mut applied = before.clone();
        applied
            .apply_mark_span(mark_id, span("core.bold", start, end), &accept)
            .unwrap();
        assert_eq!(applied.marks().len(), 1);
        let mut unrelated = before.clone();
        unrelated
            .apply_mark_span(mark_id, span("core.bold", start, end), &RefuseRun(unknown))
            .unwrap();
        assert_eq!(unrelated.marks().len(), 1);
    }

    /// RM4.7 T1 section 1 (ADR-0024 decision 3, rule M2): a snapshot holding a mark outside the
    /// catalog is refused by the canonical text decoder, with the class that the decoder uses for an
    /// invalid mark field (`InvalidRange`), exactly as a change holding it is refused at decode.
    #[test]
    fn snapshot_decode_refuses_a_mark_outside_the_catalog() {
        let text_id = TextId::from_bytes([5; 16]);
        let base = op("0000000000000000000000000000000a", 1);
        let mut text = RunCompressedTextState::new(text_id);
        text.apply_insert_run(
            base,
            &TextInsertRun::new(text_id, AtomRef::Start, AtomRef::End, "abc").unwrap(),
            &ExistingAtomsHappenBefore,
        )
        .unwrap();
        let (start, end) = text
            .anchors_for_mark_range(0, 3, MarkBoundaryMode::Fixed)
            .unwrap();
        let span = |key: &str, value: MarkValue| TextMarkSpan {
            text_id,
            start,
            end,
            key: key.to_owned(),
            value,
            boundary_mode: MarkBoundaryMode::Fixed,
            explicit_start_association: None,
            explicit_end_association: None,
        };
        let mark_id = op("0000000000000000000000000000000d", 2);
        let decode_with = |key: &str, value: MarkValue| {
            // The text state refuses an invalid mark only upstream (the change admission), so the
            // canonical value is built from a valid mark and its fields are rewritten.
            let mut valid = text.clone();
            valid
                .apply_mark_span(
                    mark_id,
                    span("core.bold", MarkValue::Set(CanonicalValue::Bool(true))),
                    &ExistingAtomsHappenBefore,
                )
                .unwrap();
            let CborValue::Map(mut fields) = valid.canonical_cbor().unwrap() else {
                panic!("canonical text must be a map");
            };
            let (_, CborValue::Array(marks)) = fields
                .iter_mut()
                .find(|(name, _)| name == &CborValue::Text("marks".into()))
                .unwrap()
            else {
                panic!("marks must be an array");
            };
            let CborValue::Array(mark) = &mut marks[0] else {
                panic!("a mark must be an array");
            };
            mark[1] = CborValue::Text(key.to_owned());
            mark[4] = mark_value_to_cbor(&value).unwrap();
            RunCompressedTextState::from_canonical_cbor(CborValue::Map(fields))
        };

        // Controls: catalog marks decode, a Clear included.
        let decoded = decode_with("core.bold", MarkValue::Set(CanonicalValue::Bool(true)))
            .expect("a catalog mark decodes");
        assert_eq!(decoded.marks().len(), 1);
        assert!(decode_with("core.bold", MarkValue::Clear).is_ok());
        assert!(decode_with(
            "core.link",
            MarkValue::Set(CanonicalValue::Map(vec![(
                CanonicalValue::Text("url".into()),
                CanonicalValue::Text("https://a.test".into())
            )]))
        )
        .is_ok());

        let hex = "0123456789abcdef0123456789abcdef";
        let refused: Vec<(String, MarkValue)> = vec![
            // A key outside the catalog.
            ("bold".into(), MarkValue::Set(CanonicalValue::Bool(true))),
            ("core.x".into(), MarkValue::Set(CanonicalValue::Bool(true))),
            ("".into(), MarkValue::Clear),
            ("core.".to_string() + &"a".repeat(124), MarkValue::Clear),
            // A value outside the schema of a catalog key.
            (
                "core.bold".into(),
                MarkValue::Set(CanonicalValue::Bool(false)),
            ),
            ("core.bold".into(), MarkValue::Set(CanonicalValue::Int(1))),
            (
                "core.color".into(),
                MarkValue::Set(CanonicalValue::Text("caf\u{e9}".into())),
            ),
            (
                "core.link".into(),
                MarkValue::Set(CanonicalValue::Map(Vec::new())),
            ),
            // The suggestion families are recognized and refused (suggestions are deferred).
            (
                format!("core.suggestion:{hex}"),
                MarkValue::Set(CanonicalValue::Int(0)),
            ),
            (format!("core.suggestion-format:{hex}"), MarkValue::Clear),
        ];
        for (key, value) in refused {
            let decoded = decode_with(&key, value.clone());
            assert!(
                matches!(decoded, Err(CollabError::InvalidRange)),
                "{key} {value:?}: {:?}",
                decoded.map(|_| ())
            );
        }
    }

    #[test]
    fn columnar_snapshot_text_round_trips_multi_actor_runs_deletions_marks_and_inlines_with_constant_cbor_values(
    ) {
        let tid = TextId::from_bytes([0x11; 16]);
        let actor_a = ActorId::from_bytes([0x0a; 16]);
        let actor_b = ActorId::from_bytes([0x0b; 16]);
        let actor_c = ActorId::from_bytes([0x0c; 16]);
        let mut text = RunCompressedTextState::new(tid);

        let r1 = OperationId::new(actor_b, 1, 0).unwrap();
        text.apply_insert_run(
            r1,
            &TextInsertRun::new(tid, AtomRef::Start, AtomRef::End, "hello ").unwrap(),
            &ExistingAtomsHappenBefore,
        )
        .unwrap();
        let r2 = OperationId::new(actor_a, 2, 1).unwrap();
        text.apply_insert_run(
            r2,
            &TextInsertRun::new(
                tid,
                AtomRef::Start,
                AtomRef::Atom(AtomId::new(r1, 0)),
                "pre-",
            )
            .unwrap(),
            &ExistingAtomsHappenBefore,
        )
        .unwrap();
        let inline_gap = text
            .anchor_at(text.scalar_len(), AnchorAssociation::AfterConcurrent)
            .unwrap();
        let r3 = OperationId::new(actor_c, 1, 0).unwrap();
        text.apply_insert_inline(
            r3,
            &collab_types::TextInsertInline {
                text_id: tid,
                left_origin: inline_gap.left,
                right_origin: inline_gap.right,
                kind: InlineKind::Mention,
                value: CanonicalValue::Map(vec![(
                    CanonicalValue::Text("ref".into()),
                    CanonicalValue::Text("u1".into()),
                )]),
            },
            &ExistingAtomsHappenBefore,
        )
        .unwrap();
        text.apply_delete_atoms(
            OperationId::new(actor_c, 2, 0).unwrap(),
            &TextDeleteAtoms {
                text_id: tid,
                intervals: vec![AtomInterval {
                    run_id: r1,
                    start_scalar: 4,
                    scalar_count: 2,
                }],
            },
            &ExistingAtomsHappenBefore,
        )
        .unwrap();
        let (m_start, m_end) = text
            .anchors_for_mark_range(0, 4, MarkBoundaryMode::Fixed)
            .unwrap();
        text.apply_mark_span(
            OperationId::new(actor_a, 3, 0).unwrap(),
            TextMarkSpan {
                text_id: tid,
                start: m_start,
                end: m_end,
                key: "core.bold".into(),
                value: MarkValue::Set(CanonicalValue::Bool(true)),
                boundary_mode: MarkBoundaryMode::Fixed,
                explicit_start_association: None,
                explicit_end_association: None,
            },
            &ExistingAtomsHappenBefore,
        )
        .unwrap();

        let cbor = text.canonical_cbor().unwrap();
        let CborValue::Map(fields) = &cbor else {
            panic!("expected canonical text map");
        };
        let keys: Vec<&str> = fields
            .iter()
            .map(|(k, _)| match k {
                CborValue::Text(s) => s.as_str(),
                _ => panic!("non-text map key"),
            })
            .collect();
        assert_eq!(
            keys,
            vec!["runs", "marks", "actors", "inlines", "text_id", "deletions"]
        );
        let field = |name: &str| -> &CborValue {
            &fields
                .iter()
                .find(|(k, _)| k == &CborValue::Text(name.into()))
                .unwrap()
                .1
        };
        assert_eq!(
            field("actors"),
            &CborValue::Array(vec![
                actor_a.to_cbor(),
                actor_b.to_cbor(),
                actor_c.to_cbor()
            ])
        );
        let CborValue::Array(runs_arr) = field("runs") else {
            panic!("runs must be 3-element array");
        };
        assert_eq!(runs_arr.len(), 3);
        assert_eq!(runs_arr[0], CborValue::Int(3));
        assert!(matches!(runs_arr[1], CborValue::Bytes(_)));
        assert!(matches!(runs_arr[2], CborValue::Bytes(_)));

        let CborValue::Array(del_arr) = field("deletions") else {
            panic!("deletions must be 2-element array");
        };
        assert_eq!(del_arr.len(), 2);
        assert_eq!(del_arr[0], CborValue::Int(1));
        assert!(matches!(del_arr[1], CborValue::Bytes(_)));

        let restored = RunCompressedTextState::from_canonical_cbor(cbor.clone()).unwrap();
        assert_eq!(restored, text);
        assert_eq!(restored.visible_text(), text.visible_text());
        assert_eq!(
            restored.canonical_bytes().unwrap(),
            text.canonical_bytes().unwrap()
        );

        // 500 single-keystroke runs encode in O(1) constant CBOR values and <= 500 * 20 bytes.
        let mut typed = RunCompressedTextState::new(tid);
        let mut left = AtomRef::Start;
        let mut one_run_values = 0usize;
        for seq in 1..=500u64 {
            let run_id = OperationId::new(actor_a, seq, 0).unwrap();
            typed
                .apply_insert_run(
                    run_id,
                    &TextInsertRun::new(tid, left, AtomRef::End, "x").unwrap(),
                    &ExistingAtomsHappenBefore,
                )
                .unwrap();
            left = AtomRef::Atom(AtomId::new(run_id, 0));
            if seq == 1 {
                one_run_values =
                    collab_codec::cbor_value_count(&typed.canonical_bytes().unwrap()).unwrap();
            }
        }
        let bytes_500 = typed.canonical_bytes().unwrap();
        let values_500 = collab_codec::cbor_value_count(&bytes_500).unwrap();
        assert_eq!(values_500, one_run_values);
        assert!(
            values_500 <= 20,
            "expected constant O(1) CBOR values (19), got {values_500}"
        );
        assert!(
            bytes_500.len() <= 500 * 20,
            "expected <= 10,000 bytes for 500 runs, got {}",
            bytes_500.len()
        );
    }

    #[test]
    fn columnar_snapshot_text_rejects_malformed_packed_runs_deletions_and_actors() {
        use collab_codec::encode_uvarint;

        let tid = TextId::from_bytes([0x22; 16]);
        let actor_a = ActorId::from_bytes([0x0a; 16]);
        let actor_b = ActorId::from_bytes([0x0b; 16]);

        let build_map =
            |actors: Vec<CborValue>, runs: CborValue, deletions: CborValue| -> CborValue {
                canonical_map(vec![
                    (CborValue::Text("text_id".into()), tid.to_cbor()),
                    (CborValue::Text("actors".into()), CborValue::Array(actors)),
                    (CborValue::Text("runs".into()), runs),
                    (CborValue::Text("deletions".into()), deletions),
                    (CborValue::Text("marks".into()), CborValue::Array(vec![])),
                    (CborValue::Text("inlines".into()), CborValue::Array(vec![])),
                ])
                .unwrap()
            };

        let mut valid_meta = Vec::new();
        // run 0: actor_idx=0, seq=1, op=0, flags=0 (Left, Start, Start? No: Start=0, End=1 -> left=0, right=1 => (0 << 1) | (1 << 3) = 8), utf8_len=2, scalar_count=2
        encode_uvarint(0, &mut valid_meta);
        encode_uvarint(1, &mut valid_meta);
        encode_uvarint(0, &mut valid_meta);
        valid_meta.push(0b0000_1000);
        encode_uvarint(2, &mut valid_meta);
        encode_uvarint(2, &mut valid_meta);
        let valid_runs = CborValue::Array(vec![
            CborValue::Int(1),
            CborValue::Bytes(valid_meta.clone()),
            CborValue::Bytes(b"hi".to_vec()),
        ]);
        let empty_del = CborValue::Array(vec![CborValue::Int(0), CborValue::Bytes(vec![])]);

        // Positive control
        assert!(RunCompressedTextState::from_canonical_cbor(build_map(
            vec![actor_a.to_cbor()],
            valid_runs.clone(),
            empty_del.clone()
        ))
        .is_ok());

        // 1. Non-shortest uvarint ([0x81, 0x00]) in runs.meta or deletions.intervals -> Codec
        let mut non_shortest_meta = vec![0x81, 0x00];
        non_shortest_meta.extend_from_slice(&valid_meta[1..]);
        assert!(matches!(
            decode_canonical_text(build_map(
                vec![actor_a.to_cbor(), actor_b.to_cbor()],
                CborValue::Array(vec![
                    CborValue::Int(1),
                    CborValue::Bytes(non_shortest_meta),
                    CborValue::Bytes(b"hi".to_vec()),
                ]),
                empty_del.clone()
            )),
            Err(CollabError::Codec(_))
        ));
        let non_shortest_del = CborValue::Array(vec![
            CborValue::Int(1),
            CborValue::Bytes(vec![0x81, 0x00, 1, 0, 0, 1]),
        ]);
        assert!(matches!(
            decode_canonical_text(build_map(
                vec![actor_a.to_cbor(), actor_b.to_cbor()],
                valid_runs.clone(),
                non_shortest_del
            )),
            Err(CollabError::Codec(_))
        ));

        // 2. Trailing unread byte at end of runs.meta or deletions.intervals -> Codec
        let mut trailing_meta = valid_meta.clone();
        trailing_meta.push(0x00);
        assert!(matches!(
            decode_canonical_text(build_map(
                vec![actor_a.to_cbor()],
                CborValue::Array(vec![
                    CborValue::Int(1),
                    CborValue::Bytes(trailing_meta),
                    CborValue::Bytes(b"hi".to_vec()),
                ]),
                empty_del.clone()
            )),
            Err(CollabError::Codec(_))
        ));
        assert!(matches!(
            decode_canonical_text(build_map(
                vec![actor_a.to_cbor()],
                valid_runs.clone(),
                CborValue::Array(vec![CborValue::Int(0), CborValue::Bytes(vec![0x00])]),
            )),
            Err(CollabError::Codec(_))
        ));

        // 3. Forged huge count = u32::MAX with empty meta / intervals -> Codec without OOM
        assert!(matches!(
            decode_canonical_text(build_map(
                vec![],
                CborValue::Array(vec![
                    CborValue::Int(i128::from(u32::MAX)),
                    CborValue::Bytes(vec![]),
                    CborValue::Bytes(vec![]),
                ]),
                empty_del.clone()
            )),
            Err(CollabError::Codec(_))
        ));
        assert!(matches!(
            decode_canonical_text(build_map(
                vec![actor_a.to_cbor()],
                valid_runs.clone(),
                CborValue::Array(vec![
                    CborValue::Int(i128::from(u32::MAX)),
                    CborValue::Bytes(vec![]),
                ]),
            )),
            Err(CollabError::Codec(_))
        ));

        // 4. utf8 length mismatch (both shorter and longer than sum(utf8_len)) -> Structural
        for bad_utf8 in [b"h".as_slice(), b"hii".as_slice()] {
            assert!(matches!(
                decode_canonical_text(build_map(
                    vec![actor_a.to_cbor()],
                    CborValue::Array(vec![
                        CborValue::Int(1),
                        CborValue::Bytes(valid_meta.clone()),
                        CborValue::Bytes(bad_utf8.to_vec()),
                    ]),
                    empty_del.clone()
                )),
                Err(CollabError::Structural(_))
            ));
        }

        // 5. Unused, duplicate, unsorted actors, or actor_idx >= actors.len() -> Structural
        for bad_actors in [
            vec![actor_a.to_cbor(), actor_b.to_cbor()], // actor_b unused
            vec![actor_a.to_cbor(), actor_a.to_cbor()], // duplicate
            vec![actor_b.to_cbor(), actor_a.to_cbor()], // unsorted
            vec![],                                     // actor_idx 0 >= 0
        ] {
            assert!(matches!(
                decode_canonical_text(build_map(bad_actors, valid_runs.clone(), empty_del.clone())),
                Err(CollabError::Structural(_))
            ));
        }

        // 6. actor_seq == 0 in run_id, left_origin, right_origin, or deletion -> Structural
        // run_id seq == 0:
        assert!(matches!(
            decode_canonical_text(build_map(
                vec![actor_a.to_cbor()],
                CborValue::Array(vec![
                    CborValue::Int(1),
                    CborValue::Bytes(vec![0, 0, 0, 0b0000_1000, 2, 2]),
                    CborValue::Bytes(b"hi".to_vec()),
                ]),
                empty_del.clone()
            )),
            Err(CollabError::Structural(_))
        ));
        // left_origin Atom seq == 0 (flags: head=1, left=2(Atom), right=1(End) -> 1 | (2<<1) | (1<<3) = 13):
        assert!(matches!(
            decode_canonical_text(build_map(
                vec![actor_a.to_cbor()],
                CborValue::Array(vec![
                    CborValue::Int(1),
                    CborValue::Bytes(vec![0, 1, 0, 13, 0, 0, 0, 0, 2, 2]),
                    CborValue::Bytes(b"hi".to_vec()),
                ]),
                empty_del.clone()
            )),
            Err(CollabError::Structural(_))
        ));
        // right_origin Atom seq == 0 (flags: head=0, left=0(Start), right=2(Atom) -> 0 | 0 | (2<<3) = 16):
        assert!(matches!(
            decode_canonical_text(build_map(
                vec![actor_a.to_cbor()],
                CborValue::Array(vec![
                    CborValue::Int(1),
                    CborValue::Bytes(vec![0, 1, 0, 16, 0, 0, 0, 0, 2, 2]),
                    CborValue::Bytes(b"hi".to_vec()),
                ]),
                empty_del.clone()
            )),
            Err(CollabError::Structural(_))
        ));
        // deletion seq == 0:
        assert!(matches!(
            decode_canonical_text(build_map(
                vec![actor_a.to_cbor()],
                valid_runs.clone(),
                CborValue::Array(vec![
                    CborValue::Int(1),
                    CborValue::Bytes(vec![0, 0, 0, 0, 1]),
                ]),
            )),
            Err(CollabError::Structural(_))
        ));

        // 7. Invalid flags byte (reserved high bits, left_tag == 3, right_tag == 3) -> Structural
        for bad_flags in [0b0010_0000u8, 0b0000_0110, 0b0001_1000] {
            let mut bad_meta = valid_meta.clone();
            bad_meta[3] = bad_flags;
            assert!(matches!(
                decode_canonical_text(build_map(
                    vec![actor_a.to_cbor()],
                    CborValue::Array(vec![
                        CborValue::Int(1),
                        CborValue::Bytes(bad_meta),
                        CborValue::Bytes(b"hi".to_vec()),
                    ]),
                    empty_del.clone()
                )),
                Err(CollabError::Structural(_))
            ));
        }

        // 8. deletion.scalar_count == 0 -> InvalidRange
        assert_eq!(
            decode_canonical_text(build_map(
                vec![actor_a.to_cbor()],
                valid_runs.clone(),
                CborValue::Array(vec![
                    CborValue::Int(1),
                    CborValue::Bytes(vec![0, 1, 0, 0, 0]),
                ]),
            ))
            .unwrap_err(),
            CollabError::InvalidRange
        );

        // 9. B2/B3: CBOR element shapes take precedence over u32 count overflow, and stream-order
        // decoding checks entry 0 before short-byte UnexpectedEof.
        let over_u32 = i128::from(u32::MAX) + 1;
        assert!(matches!(
            decode_canonical_text(build_map(
                vec![actor_a.to_cbor()],
                CborValue::Array(vec![
                    CborValue::Int(over_u32),
                    CborValue::Text("not-bytes".into()),
                    CborValue::Bytes(Vec::new()),
                ]),
                empty_del.clone(),
            )),
            Err(CollabError::Codec(_))
        ));
        assert!(matches!(
            decode_canonical_text(build_map(
                vec![actor_a.to_cbor()],
                valid_runs.clone(),
                CborValue::Array(vec![
                    CborValue::Int(over_u32),
                    CborValue::Text("not-bytes".into()),
                ]),
            )),
            Err(CollabError::Codec(_))
        ));
        assert!(matches!(
            decode_canonical_text(build_map(
                vec![actor_a.to_cbor()],
                CborValue::Array(vec![
                    CborValue::Int(2),
                    CborValue::Bytes(vec![0, 0, 0, 9, 2, 2]),
                    CborValue::Bytes(b"hi".to_vec()),
                ]),
                empty_del,
            )),
            Err(CollabError::Structural(_))
        ));
        assert!(matches!(
            decode_canonical_text(build_map(
                vec![actor_a.to_cbor()],
                valid_runs,
                CborValue::Array(vec![
                    CborValue::Int(2),
                    CborValue::Bytes(vec![0, 0, 0, 0, 1]),
                ]),
            )),
            Err(CollabError::Structural(_))
        ));
    }
}
