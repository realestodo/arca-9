//! Independent naive reference text model (E0).
//!
//! This model is the differential oracle for the production `RTextState`. Its
//! whole reason to exist is to be ALGORITHMICALLY independent: it must not share
//! the order computation, anchor resolution, or mark-association logic with
//! `RTextState`, otherwise a shared bug would write identical wrong bytes on both
//! models and the differential harness would be blind to it.
//!
//! Independence strategy versus the production state (`RunCompressedTextState`):
//!
//! - The production state orders by an incrementally maintained segment index
//!   (and by incremental placement when a snapshot is decoded).
//! - This model instead computes the order with a recursive *pairwise* FugueMax
//!   comparator (`compare_refs`, in `crate::order`) implemented straight from
//!   SPEC-005 section 8, driving a recursive in-order tree traversal (section 8:
//!   traverse left children, visit node, traverse right children). The
//!   right-sibling rule (section 8.2) recurses on `right_origin`, which is
//!   causally prior, so the recursion is well-founded. No precomputed position
//!   array is used anywhere.
//! - Until the RM4.7 review fix, `RTextState` derived the order from a separate
//!   AtomId-only traversal, which is wrong for some honest histories. It now uses
//!   the same pairwise comparator as this model (one implementation, in
//!   `crate::order`), so the two oracle models agree with each other by
//!   construction and the production state is the one that is checked against
//!   them.
//! - Anchor resolution (section 11) counts visible atoms with the same pairwise
//!   comparator instead of indexing into a precomputed complete-order array.
//! - The mark boundary-mode association mapping (section 13.1) is written here
//!   directly from the spec table.
//!
//! The only thing shared with `super` is the canonical encoder/decoder (shielded
//! by the populated-v1 golden) and the canonical data types it requires, so the
//! differential isolates physical-model and ordering bugs rather than re-testing
//! the encoder. Interval validation and all order/anchor/mark logic are local.

use std::cmp::Ordering;
use std::collections::{BTreeMap, BTreeSet};

use collab_codec::{encode, CborValue};
use collab_types::inline_catalog::INLINE_UTF8;
use collab_types::{
    AnchorAssociation, AtomId, AtomInterval, AtomRef, CanonicalValue, CollabError, IndexUnit,
    MarkBoundaryMode, MarkValue, Operation, OperationId, Result, TextAnchor, TextDeleteAtoms,
    TextId, TextInsertInline, TextInsertRun, TextMarkSpan,
};

use collab_text::{
    decode_canonical_text, encode_canonical_text, CanonicalTextRun, CausalContext, InlineRecord,
    MarkRecord, RunRecord, Side, TextState,
};

use crate::order;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReferenceTextState {
    pub text_id: TextId,
    atoms: Vec<ReferenceAtom>,
    runs: Vec<RunRecord>,
    marks: Vec<MarkRecord>,
    inlines: BTreeMap<OperationId, InlineRecord>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ReferenceAtom {
    id: AtomId,
    left_origin: AtomRef,
    right_origin: AtomRef,
    parent: AtomRef,
    side: Side,
    scalar: char,
    deleted: bool,
}

impl ReferenceTextState {
    pub fn new(text_id: TextId) -> Self {
        Self {
            text_id,
            atoms: Vec::new(),
            runs: Vec::new(),
            marks: Vec::new(),
            inlines: BTreeMap::new(),
        }
    }

    pub fn marks(&self) -> &[MarkRecord] {
        &self.marks
    }

    pub fn visible_text(&self) -> String {
        self.complete_atom_order()
            .into_iter()
            .filter_map(|id| {
                let atom = self.atom_by_id(id)?;
                (!atom.deleted).then_some(atom.scalar)
            })
            .collect()
    }

    pub fn visible_atoms(&self) -> Vec<AtomId> {
        self.complete_atom_order()
            .into_iter()
            .filter(|id| self.atom_by_id(*id).is_some_and(|atom| !atom.deleted))
            .collect()
    }

    pub fn scalar_len(&self) -> usize {
        self.visible_atoms().len()
    }

    pub fn scalar_index_from_offset(&self, unit: IndexUnit, offset: usize) -> Result<usize> {
        match unit {
            IndexUnit::UnicodeScalar => {
                if offset <= self.scalar_len() {
                    Ok(offset)
                } else {
                    Err(CollabError::InvalidRange)
                }
            }
            IndexUnit::Utf8Byte => self.scalar_index_from_utf8_offset(offset),
            IndexUnit::Utf16CodeUnit => self.scalar_index_from_utf16_offset(offset),
        }
    }

    pub fn offset_from_scalar_index(&self, unit: IndexUnit, scalar_index: usize) -> Result<usize> {
        let scalar_len = self.scalar_len();
        if scalar_index > scalar_len {
            return Err(CollabError::InvalidRange);
        }
        match unit {
            IndexUnit::UnicodeScalar => Ok(scalar_index),
            IndexUnit::Utf8Byte if scalar_index == scalar_len => Ok(self.visible_text().len()),
            IndexUnit::Utf8Byte => Ok(self
                .visible_text()
                .chars()
                .take(scalar_index)
                .map(char::len_utf8)
                .sum()),
            IndexUnit::Utf16CodeUnit if scalar_index == scalar_len => {
                Ok(self.visible_text().encode_utf16().count())
            }
            IndexUnit::Utf16CodeUnit => Ok(self
                .visible_text()
                .chars()
                .take(scalar_index)
                .map(char::len_utf16)
                .sum()),
        }
    }

    pub fn scalar_index_from_utf8_offset(&self, offset: usize) -> Result<usize> {
        let text = self.visible_text();
        if offset > text.len() || !text.is_char_boundary(offset) {
            return Err(CollabError::InvalidRange);
        }
        Ok(text[..offset].chars().count())
    }

    pub fn scalar_index_from_utf16_offset(&self, offset: usize) -> Result<usize> {
        let mut cursor = 0usize;
        for (scalar_index, scalar) in self.visible_text().chars().enumerate() {
            if cursor == offset {
                return Ok(scalar_index);
            }
            let next = cursor + scalar.len_utf16();
            if offset > cursor && offset < next {
                return Err(CollabError::InvalidRange);
            }
            cursor = next;
        }
        if cursor == offset {
            Ok(self.scalar_len())
        } else {
            Err(CollabError::InvalidRange)
        }
    }

    pub fn apply_operation(
        &mut self,
        operation_id: OperationId,
        operation: &Operation,
        causal: &impl CausalContext,
    ) -> Result<()> {
        match operation {
            Operation::MergeBarrier => Ok(()),
            Operation::TextInsertRun(insert) if insert.text_id == self.text_id => {
                self.apply_insert_run(operation_id, insert, causal)
            }
            Operation::TextInsertInline(insert) if insert.text_id == self.text_id => {
                self.apply_insert_inline(operation_id, insert, causal)
            }
            Operation::TextDeleteAtoms(delete) if delete.text_id == self.text_id => {
                self.apply_delete_atoms(operation_id, delete, causal)
            }
            Operation::TextMarkSpan(mark) if mark.text_id == self.text_id => {
                self.apply_mark_span(operation_id, mark.clone(), causal)
            }
            _ => Ok(()),
        }
    }

    /// Operation 35 (ADR-0024 decision 1): one run of the scalar U+FFFC recorded in `inlines`.
    pub fn apply_insert_inline(
        &mut self,
        operation_id: OperationId,
        insert: &TextInsertInline,
        causal: &impl CausalContext,
    ) -> Result<()> {
        if let Some(existing) = self.inlines.get(&operation_id) {
            return if existing.kind == insert.kind && existing.value == insert.value {
                Ok(())
            } else {
                Err(CollabError::Structural(
                    "an inline atom under an existing operation id has a different payload".into(),
                ))
            };
        }
        if self.runs.iter().any(|run| run.run_id == operation_id) {
            return Err(CollabError::Structural(
                "an inline atom under the operation id of an ordinary run".into(),
            ));
        }
        let run = TextInsertRun {
            text_id: insert.text_id,
            left_origin: insert.left_origin,
            right_origin: insert.right_origin,
            utf8: INLINE_UTF8.to_vec(),
        };
        self.apply_insert_run(operation_id, &run, causal)?;
        if self.runs.iter().any(|run| run.run_id == operation_id) {
            self.inlines.insert(
                operation_id,
                InlineRecord {
                    kind: insert.kind,
                    value: insert.value.clone(),
                },
            );
        }
        Ok(())
    }

    pub fn apply_insert_run(
        &mut self,
        operation_id: OperationId,
        insert: &TextInsertRun,
        causal: &impl CausalContext,
    ) -> Result<()> {
        if insert.utf8.is_empty() {
            return Err(CollabError::EmptyInsertRun);
        }
        let text = std::str::from_utf8(&insert.utf8).map_err(|_| CollabError::InvalidUtf8)?;
        if !self.atom_ref_exists_in_prepare(insert.left_origin, operation_id, causal)
            || !self.atom_ref_exists_in_prepare(insert.right_origin, operation_id, causal)
        {
            return Err(CollabError::UnknownAtom);
        }
        if self.runs.iter().any(|run| run.run_id == operation_id) {
            return Ok(());
        }

        let mut scalars = text.chars().peekable();
        let Some(first_scalar) = scalars.next() else {
            return Err(CollabError::EmptyInsertRun);
        };

        // SPEC-005 section 6.1: the first atom is a right child of L unless L
        // already has an ordinary right-side child in the prepare version, in
        // which case it is a left child of R.
        let first_parent_side =
            if self.has_prepare_right_child(insert.left_origin, operation_id, causal) {
                (insert.right_origin, Side::Left)
            } else {
                (insert.left_origin, Side::Right)
            };

        let first_id = AtomId::new(operation_id, 0);
        self.atoms.push(ReferenceAtom {
            id: first_id,
            left_origin: insert.left_origin,
            right_origin: insert.right_origin,
            parent: first_parent_side.0,
            side: first_parent_side.1,
            scalar: first_scalar,
            deleted: false,
        });

        // SPEC-005 section 6.2: the rest of the run is an implicit right-child
        // chain in scalar order.
        let mut previous = first_id;
        let mut scalar_count = 1u32;
        for scalar in scalars {
            let id = AtomId::new(operation_id, scalar_count);
            self.atoms.push(ReferenceAtom {
                id,
                left_origin: AtomRef::Atom(previous),
                right_origin: insert.right_origin,
                parent: AtomRef::Atom(previous),
                side: Side::Right,
                scalar,
                deleted: false,
            });
            previous = id;
            scalar_count += 1;
        }

        self.runs.push(RunRecord {
            run_id: operation_id,
            left_origin: insert.left_origin,
            right_origin: insert.right_origin,
            utf8: insert.utf8.clone(),
            scalar_count,
        });
        Ok(())
    }

    pub fn apply_delete_atoms(
        &mut self,
        operation_id: OperationId,
        delete: &TextDeleteAtoms,
        causal: &impl CausalContext,
    ) -> Result<()> {
        validate_intervals(&delete.intervals)?;
        for interval in &delete.intervals {
            let run = self
                .run_by_id(interval.run_id)
                .ok_or(CollabError::UnknownAtom)?;
            let end = interval
                .start_scalar
                .checked_add(interval.scalar_count)
                .ok_or(CollabError::InvalidRange)?;
            if end > run.scalar_count {
                return Err(CollabError::InvalidRange);
            }
            for offset in interval.start_scalar..end {
                let atom_id = AtomId::new(interval.run_id, offset);
                if !causal.operation_happens_before(atom_id.run_id, operation_id) {
                    return Err(CollabError::UnknownAtom);
                }
                let atom = self
                    .atom_by_id_mut(atom_id)
                    .ok_or(CollabError::UnknownAtom)?;
                atom.deleted = true;
            }
        }
        Ok(())
    }

    pub fn apply_mark_span(
        &mut self,
        operation_id: OperationId,
        span: TextMarkSpan,
        causal: &impl CausalContext,
    ) -> Result<()> {
        if span.key.is_empty() {
            return Err(CollabError::InvalidRange);
        }
        if !self.anchor_exists_in_prepare(&span.start, operation_id, causal)
            || !self.anchor_exists_in_prepare(&span.end, operation_id, causal)
        {
            return Err(CollabError::InvalidAnchor);
        }
        self.marks.push(MarkRecord { operation_id, span });
        Ok(())
    }

    pub fn anchor_at(
        &self,
        scalar_index: usize,
        association: AnchorAssociation,
    ) -> Result<TextAnchor> {
        // SPEC-005 section 7: the left origin is the visible atom immediately to
        // the left (or START); the right origin is the first atom after it in the
        // complete logical order INCLUDING tombstones (or END).
        let visible = self.visible_atoms();
        if scalar_index > visible.len() {
            return Err(CollabError::InvalidRange);
        }
        let left = if scalar_index == 0 {
            AtomRef::Start
        } else {
            AtomRef::Atom(visible[scalar_index - 1])
        };
        let complete = self.complete_atom_order();
        let right = match left {
            AtomRef::Start => complete
                .first()
                .copied()
                .map(AtomRef::Atom)
                .unwrap_or(AtomRef::End),
            AtomRef::Atom(left_id) => {
                let position = complete
                    .iter()
                    .position(|id| *id == left_id)
                    .ok_or(CollabError::InvalidAnchor)?;
                complete
                    .get(position + 1)
                    .copied()
                    .map(AtomRef::Atom)
                    .unwrap_or(AtomRef::End)
            }
            AtomRef::End => AtomRef::End,
        };
        Ok(TextAnchor {
            text_id: self.text_id,
            left,
            right,
            association,
        })
    }

    pub fn anchors_for_mark_range(
        &self,
        start_scalar: usize,
        end_scalar: usize,
        boundary_mode: MarkBoundaryMode,
    ) -> Result<(TextAnchor, TextAnchor)> {
        if start_scalar > end_scalar || end_scalar > self.scalar_len() {
            return Err(CollabError::InvalidRange);
        }
        // SPEC-005 section 13.1 boundary-mode -> association mapping for a
        // half-open range [start, end).
        let (start_association, end_association) = match boundary_mode {
            MarkBoundaryMode::Fixed => (
                AnchorAssociation::AfterConcurrent,
                AnchorAssociation::BeforeConcurrent,
            ),
            MarkBoundaryMode::Expanding => (
                AnchorAssociation::BeforeConcurrent,
                AnchorAssociation::AfterConcurrent,
            ),
            // The Explicit mode carries its own associations on the wire; when a
            // range is lowered without them this helper falls back to Fixed-style
            // edges, matching the production model.
            MarkBoundaryMode::Explicit => (
                AnchorAssociation::AfterConcurrent,
                AnchorAssociation::BeforeConcurrent,
            ),
        };
        Ok((
            self.anchor_at(start_scalar, start_association)?,
            self.anchor_at(end_scalar, end_association)?,
        ))
    }

    pub fn resolve_anchor_scalar(&self, anchor: &TextAnchor) -> Result<usize> {
        if anchor.text_id != self.text_id {
            return Err(CollabError::InvalidAnchor);
        }
        self.require_ref_resolvable(anchor.left)?;
        self.require_ref_resolvable(anchor.right)?;
        let visible = self.visible_atoms();
        // SPEC-005 section 11. Resolution counts visible atoms relative to the
        // anchor boundary using the same independent FugueMax comparator that
        // produces the complete order, so it stays consistent with the order
        // without reusing a precomputed position array.
        match anchor.association {
            // Resolves immediately AFTER `left`, before atoms later inserted into
            // the gap: the index is the number of visible atoms at or before
            // `left` in the complete logical order.
            AnchorAssociation::BeforeConcurrent => Ok(visible
                .iter()
                .filter(|id| {
                    self.compare_refs(AtomRef::Atom(**id), anchor.left) != Ordering::Greater
                })
                .count()),
            // Resolves immediately BEFORE `right`, after atoms later inserted into
            // the gap: the index is the number of visible atoms strictly before
            // `right`.
            AnchorAssociation::AfterConcurrent => Ok(visible
                .iter()
                .filter(|id| self.compare_refs(AtomRef::Atom(**id), anchor.right) == Ordering::Less)
                .count()),
        }
    }

    pub fn delete_intervals_for_visible_range(
        &self,
        start_scalar: usize,
        end_scalar: usize,
    ) -> Result<Vec<AtomInterval>> {
        let visible = self.visible_atoms();
        if start_scalar >= end_scalar || end_scalar > visible.len() {
            return Err(CollabError::InvalidRange);
        }
        let mut atoms = visible[start_scalar..end_scalar].to_vec();
        atoms.sort();
        let mut intervals: Vec<AtomInterval> = Vec::new();
        for atom in atoms {
            if let Some(last) = intervals.last_mut() {
                if last.run_id == atom.run_id
                    && last.start_scalar + last.scalar_count == atom.scalar_offset
                {
                    last.scalar_count += 1;
                    continue;
                }
            }
            intervals.push(AtomInterval {
                run_id: atom.run_id,
                start_scalar: atom.scalar_offset,
                scalar_count: 1,
            });
        }
        Ok(intervals)
    }

    pub fn projected_mark_ranges(
        &self,
        key: &str,
        causal: &impl CausalContext,
    ) -> Vec<(usize, usize, CanonicalValue)> {
        // SPEC-005 sections 13.2 and 13.4 with the winner rule of ADR-0024 decision 4, written per
        // visible scalar and without the interval sweep of the production model: among the spans
        // of `key` that cover the scalar, the causally maximal ones (no other covering span
        // follows them under `causal`) are the candidates, and the greatest operation id of those
        // wins; a winning `Clear` leaves the scalar without a value. If no covering span is
        // maximal (a context that is not a strict partial order), the greatest operation id of all
        // decides, as in the production model. The resolution of every span's start and end runs
        // through the independent anchor resolver of this model, so the differential exercises
        // ordering and anchor logic, not just raw canonical bytes.
        let len = self.scalar_len();
        let mut spans: Vec<(usize, usize, &MarkRecord)> = Vec::new();
        for mark in &self.marks {
            if mark.span.key != key {
                continue;
            }
            let Ok(start) = self.resolve_anchor_scalar(&mark.span.start) else {
                continue;
            };
            let Ok(end) = self.resolve_anchor_scalar(&mark.span.end) else {
                continue;
            };
            spans.push((start.min(len), end.min(len), mark));
        }
        let mut values: Vec<Option<CanonicalValue>> = vec![None; len];
        for (index, slot) in values.iter_mut().enumerate() {
            let covering: Vec<&MarkRecord> = spans
                .iter()
                .filter(|(start, end, _)| *start <= index && index < *end)
                .map(|(_, _, mark)| *mark)
                .collect();
            let winner = covering
                .iter()
                .filter(|candidate| {
                    !covering.iter().any(|other| {
                        other.operation_id != candidate.operation_id
                            && causal.operation_happens_before(
                                candidate.operation_id,
                                other.operation_id,
                            )
                    })
                })
                .max_by_key(|mark| mark.operation_id)
                .or_else(|| covering.iter().max_by_key(|mark| mark.operation_id));
            *slot = winner.and_then(|mark| match &mark.span.value {
                MarkValue::Clear => None,
                MarkValue::Set(value) => Some(value.clone()),
            });
        }

        let mut ranges = Vec::new();
        let mut index = 0;
        while index < len {
            let Some(value) = values[index].clone() else {
                index += 1;
                continue;
            };
            let start = index;
            index += 1;
            while index < len && values[index].as_ref() == Some(&value) {
                index += 1;
            }
            ranges.push((start, index, value));
        }
        ranges
    }

    pub fn canonical_cbor(&self) -> Result<CborValue> {
        encode_canonical_text(
            self.text_id,
            self.canonical_runs(),
            self.deletion_intervals(),
            &self.marks,
            &self.inlines,
        )
    }

    pub fn canonical_bytes(&self) -> Result<Vec<u8>> {
        encode(&self.canonical_cbor()?).map_err(|error| CollabError::Codec(error.to_string()))
    }

    pub fn from_canonical_cbor(value: CborValue) -> Result<Self> {
        let decoded = decode_canonical_text(value)?;
        let mut state = Self::new(decoded.text_id);
        let mut seen_runs = BTreeSet::new();
        for CanonicalTextRun {
            record: run,
            head_side,
        } in decoded.runs
        {
            let scalars: Vec<char> = std::str::from_utf8(&run.utf8)
                .map_err(|_| CollabError::InvalidUtf8)?
                .chars()
                .collect();
            if scalars.len() != run.scalar_count as usize {
                return Err(CollabError::Structural(
                    "run scalar count does not match UTF-8 payload".into(),
                ));
            }
            if scalars.is_empty() {
                return Err(CollabError::EmptyInsertRun);
            }
            let run_id = run.run_id;
            let left_origin = run.left_origin;
            let right_origin = run.right_origin;
            if !seen_runs.insert(run_id) {
                return Err(CollabError::Structural(
                    "snapshot text state contains duplicate run ids".into(),
                ));
            }
            let head_parent = match head_side {
                Side::Left => right_origin,
                Side::Right => left_origin,
            };
            let head_id = AtomId::new(run_id, 0);
            if state.atom_by_id(head_id).is_some() {
                return Err(CollabError::Structural(
                    "snapshot text state contains duplicate atom ids".into(),
                ));
            }
            state.atoms.push(ReferenceAtom {
                id: head_id,
                left_origin,
                right_origin,
                parent: head_parent,
                side: head_side,
                scalar: scalars[0],
                deleted: false,
            });
            let mut previous = head_id;
            for (offset, scalar) in scalars.iter().enumerate().skip(1) {
                let id = AtomId::new(run_id, offset as u32);
                state.atoms.push(ReferenceAtom {
                    id,
                    left_origin: AtomRef::Atom(previous),
                    right_origin,
                    parent: AtomRef::Atom(previous),
                    side: Side::Right,
                    scalar: *scalar,
                    deleted: false,
                });
                previous = id;
            }
            state.runs.push(run);
        }
        for interval in decoded.deletions {
            let end = interval
                .start_scalar
                .checked_add(interval.scalar_count)
                .ok_or(CollabError::InvalidRange)?;
            for offset in interval.start_scalar..end {
                let atom = state
                    .atom_by_id_mut(AtomId::new(interval.run_id, offset))
                    .ok_or_else(|| {
                        CollabError::Structural("snapshot deletion references unknown atom".into())
                    })?;
                atom.deleted = true;
            }
        }
        state.marks = decoded.marks;
        state.inlines = decoded.inlines;
        state.validate_decoded_state()?;
        Ok(state)
    }

    fn canonical_runs(&self) -> Vec<CanonicalTextRun> {
        self.runs
            .iter()
            .map(|run| {
                let head_side = self
                    .atom_by_id(AtomId::new(run.run_id, 0))
                    .map(|atom| atom.side)
                    .expect("run head atom exists");
                CanonicalTextRun {
                    record: run.clone(),
                    head_side,
                }
            })
            .collect()
    }

    fn deletion_intervals(&self) -> Vec<AtomInterval> {
        let mut deleted: Vec<AtomId> = self
            .atoms
            .iter()
            .filter(|atom| atom.deleted)
            .map(|atom| atom.id)
            .collect();
        deleted.sort();
        let mut intervals: Vec<AtomInterval> = Vec::new();
        for id in deleted {
            if let Some(last) = intervals.last_mut() {
                if last.run_id == id.run_id
                    && last.start_scalar + last.scalar_count == id.scalar_offset
                {
                    last.scalar_count += 1;
                    continue;
                }
            }
            intervals.push(AtomInterval {
                run_id: id.run_id,
                start_scalar: id.scalar_offset,
                scalar_count: 1,
            });
        }
        intervals
    }

    fn validate_decoded_state(&self) -> Result<()> {
        for atom in &self.atoms {
            let run = self.run_by_id(atom.id.run_id).ok_or_else(|| {
                CollabError::Structural("snapshot atom references unknown run".into())
            })?;
            let scalar = std::str::from_utf8(&run.utf8)
                .map_err(|_| CollabError::InvalidUtf8)?
                .chars()
                .nth(atom.id.scalar_offset as usize)
                .ok_or_else(|| {
                    CollabError::Structural("snapshot atom offset exceeds run length".into())
                })?;
            if scalar != atom.scalar {
                return Err(CollabError::Structural(
                    "snapshot atom scalar does not match run payload".into(),
                ));
            }
            if !self.decoded_atom_ref_exists(atom.left_origin)
                || !self.decoded_atom_ref_exists(atom.right_origin)
                || !self.decoded_atom_ref_exists(atom.parent)
            {
                return Err(CollabError::Structural(
                    "snapshot atom references unknown origin or parent".into(),
                ));
            }
        }
        for mark in &self.marks {
            if !self.decoded_atom_ref_exists(mark.span.start.left)
                || !self.decoded_atom_ref_exists(mark.span.start.right)
                || !self.decoded_atom_ref_exists(mark.span.end.left)
                || !self.decoded_atom_ref_exists(mark.span.end.right)
            {
                return Err(CollabError::Structural(
                    "snapshot mark references unknown anchor atom".into(),
                ));
            }
        }
        Ok(())
    }

    fn decoded_atom_ref_exists(&self, atom_ref: AtomRef) -> bool {
        match atom_ref {
            AtomRef::Start | AtomRef::End => true,
            AtomRef::Atom(id) => self.atom_by_id(id).is_some(),
        }
    }

    fn has_prepare_right_child(
        &self,
        parent: AtomRef,
        current: OperationId,
        causal: &impl CausalContext,
    ) -> bool {
        self.atoms.iter().any(|atom| {
            atom.parent == parent
                && atom.side == Side::Right
                && causal.operation_happens_before(atom.id.run_id, current)
        })
    }

    fn atom_ref_exists_in_prepare(
        &self,
        atom_ref: AtomRef,
        operation_id: OperationId,
        causal: &impl CausalContext,
    ) -> bool {
        match atom_ref {
            AtomRef::Start | AtomRef::End => true,
            AtomRef::Atom(id) => {
                self.atom_by_id(id).is_some()
                    && causal.operation_happens_before(id.run_id, operation_id)
            }
        }
    }

    fn anchor_exists_in_prepare(
        &self,
        anchor: &TextAnchor,
        operation_id: OperationId,
        causal: &impl CausalContext,
    ) -> bool {
        anchor.text_id == self.text_id
            && self.atom_ref_exists_in_prepare(anchor.left, operation_id, causal)
            && self.atom_ref_exists_in_prepare(anchor.right, operation_id, causal)
    }

    fn require_ref_resolvable(&self, atom_ref: AtomRef) -> Result<()> {
        match atom_ref {
            AtomRef::Start | AtomRef::End => Ok(()),
            AtomRef::Atom(id) => {
                if self.atom_by_id(id).is_some() {
                    Ok(())
                } else {
                    Err(CollabError::InvalidAnchor)
                }
            }
        }
    }

    // -- Independent FugueMax order (SPEC-005 section 8) --------------------
    //
    // The complete logical order is a recursive in-order traversal of the
    // insertion tree: traverse left children, visit the node, traverse right
    // children. START roots the body subtree and END roots the tail subtree
    // (left children of END), and START precedes every atom while END follows
    // every atom (section 3). Left-side siblings sort by ascending AtomId
    // (8.1); right-side siblings sort by the reverse-right-origin rule (8.2),
    // resolved with the recursive pairwise comparator below.

    fn complete_atom_order(&self) -> Vec<AtomId> {
        let mut out = Vec::with_capacity(self.atoms.len());
        self.traverse_in_order(AtomRef::Start, &mut out);
        self.traverse_in_order(AtomRef::End, &mut out);
        out
    }

    fn traverse_in_order(&self, parent: AtomRef, out: &mut Vec<AtomId>) {
        let mut left = self.children(parent, Side::Left);
        left.sort(); // SPEC-005 section 8.1: ascending AtomId.
        for child in left {
            self.traverse_in_order(AtomRef::Atom(child), out);
        }
        if let AtomRef::Atom(id) = parent {
            out.push(id);
        }
        let mut right = self.children(parent, Side::Right);
        right.sort_by(|a, b| self.compare_siblings(AtomRef::Atom(*a), AtomRef::Atom(*b)));
        for child in right {
            self.traverse_in_order(AtomRef::Atom(child), out);
        }
    }

    fn children(&self, parent: AtomRef, side: Side) -> Vec<AtomId> {
        self.atoms
            .iter()
            .filter(|atom| atom.parent == parent && atom.side == side)
            .map(|atom| atom.id)
            .collect()
    }

    /// Total order of two atom references in the complete logical traversal, computed pairwise
    /// (SPEC-005 section 8) by the comparator that the two oracle models share
    /// (`crate::order`). START is the global minimum and END the global maximum (section 3).
    fn compare_refs(&self, a: AtomRef, b: AtomRef) -> Ordering {
        order::compare_refs(self, a, b)
    }

    /// Sibling order for two child references of the same parent (SPEC-005 section 8.1/8.2).
    fn compare_siblings(&self, x: AtomRef, y: AtomRef) -> Ordering {
        order::compare_siblings(self, x, y)
    }

    fn run_by_id(&self, run_id: OperationId) -> Option<&RunRecord> {
        self.runs.iter().find(|run| run.run_id == run_id)
    }

    fn atom_by_id(&self, id: AtomId) -> Option<&ReferenceAtom> {
        self.atoms.iter().find(|atom| atom.id == id)
    }

    fn atom_by_id_mut(&mut self, id: AtomId) -> Option<&mut ReferenceAtom> {
        self.atoms.iter_mut().find(|atom| atom.id == id)
    }
}

impl order::AtomTree for ReferenceTextState {
    fn placement(&self, id: AtomId) -> order::Placement {
        let atom = self.atom_by_id(id).expect("atom on a path exists");
        order::Placement {
            parent: atom.parent,
            side: atom.side,
            right_origin: atom.right_origin,
        }
    }
}

/// Oracle implementation of the `TextState` seam: every method delegates to
/// the corresponding inherent method of the naive model, so the reference stays
/// physically independent of `RTextState` while exposing the same behavioral
/// surface to generic consumers and to the differential harness.
impl TextState for ReferenceTextState {
    fn new(text_id: TextId) -> Self {
        ReferenceTextState::new(text_id)
    }

    fn apply_insert_run(
        &mut self,
        operation_id: OperationId,
        insert: &TextInsertRun,
        causal: &impl CausalContext,
    ) -> Result<()> {
        ReferenceTextState::apply_insert_run(self, operation_id, insert, causal)
    }

    fn apply_delete_atoms(
        &mut self,
        operation_id: OperationId,
        delete: &TextDeleteAtoms,
        causal: &impl CausalContext,
    ) -> Result<()> {
        ReferenceTextState::apply_delete_atoms(self, operation_id, delete, causal)
    }

    fn apply_mark_span(
        &mut self,
        operation_id: OperationId,
        span: TextMarkSpan,
        causal: &impl CausalContext,
    ) -> Result<()> {
        ReferenceTextState::apply_mark_span(self, operation_id, span, causal)
    }

    fn anchor_at(&self, scalar_index: usize, association: AnchorAssociation) -> Result<TextAnchor> {
        ReferenceTextState::anchor_at(self, scalar_index, association)
    }

    fn resolve_anchor(&self, anchor: &TextAnchor) -> Result<usize> {
        ReferenceTextState::resolve_anchor_scalar(self, anchor)
    }

    fn visible_text(&self) -> String {
        ReferenceTextState::visible_text(self)
    }

    fn visible_atoms(&self) -> Vec<AtomId> {
        ReferenceTextState::visible_atoms(self)
    }

    fn scalar_len(&self) -> usize {
        ReferenceTextState::scalar_len(self)
    }

    fn scalar_index_from_offset(&self, unit: IndexUnit, offset: usize) -> Result<usize> {
        ReferenceTextState::scalar_index_from_offset(self, unit, offset)
    }

    fn offset_from_scalar_index(&self, unit: IndexUnit, scalar_index: usize) -> Result<usize> {
        ReferenceTextState::offset_from_scalar_index(self, unit, scalar_index)
    }

    fn scalar_index_from_utf8_offset(&self, offset: usize) -> Result<usize> {
        ReferenceTextState::scalar_index_from_utf8_offset(self, offset)
    }

    fn scalar_index_from_utf16_offset(&self, offset: usize) -> Result<usize> {
        ReferenceTextState::scalar_index_from_utf16_offset(self, offset)
    }

    fn canonical_cbor(&self) -> Result<CborValue> {
        ReferenceTextState::canonical_cbor(self)
    }

    fn canonical_bytes(&self) -> Result<Vec<u8>> {
        ReferenceTextState::canonical_bytes(self)
    }

    fn from_canonical_cbor(value: CborValue) -> Result<Self> {
        ReferenceTextState::from_canonical_cbor(value)
    }
}

/// Local copy of the DeleteAtoms interval validation (SPEC-005 section 5.2): a
/// non-empty, sorted-by-(run_id, start_scalar), non-overlapping interval list.
/// Re-implemented here so the reference shares no order/anchor/mark logic with
/// the production model.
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
