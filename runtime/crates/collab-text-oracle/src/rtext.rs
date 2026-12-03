//! `RTextState`: the atom-per-scalar run-compressed model that was the
//! production text state before Slice E phase E5. It is retained only as a
//! differential-harness pair; no production crate consumes it.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};

use collab_codec::{encode, CborValue};
use collab_text::{
    decode_canonical_text, encode_canonical_text, CanonicalTextRun, CausalContext, InlineRecord,
    LogicalAtom, MarkRecord, RunRecord, Side, TextState,
};
use collab_types::inline_catalog::INLINE_UTF8;
use collab_types::{
    AnchorAssociation, AtomId, AtomInterval, AtomRef, CanonicalValue, CollabError, IndexUnit,
    MarkBoundaryMode, MarkValue, Operation, OperationId, Result, TextAnchor, TextDeleteAtoms,
    TextId, TextInsertInline, TextInsertRun, TextMarkSpan,
};

use crate::order;

/// The atom-per-scalar run-compressed text model. Production text state until
/// Slice E phase E5 promoted `RunCompressedTextState` (see
/// `ProductionTextState`); retained as a differential-harness pair so the
/// cross-model harness keeps diffing three physically independent
/// implementations against each other. Not consumed by any production crate.
#[derive(Debug, Clone)]
pub struct RTextState {
    pub text_id: TextId,
    atoms: BTreeMap<AtomId, LogicalAtom>,
    runs: BTreeMap<OperationId, RunRecord>,
    marks: Vec<MarkRecord>,
    inlines: BTreeMap<OperationId, InlineRecord>,
    child_index: BTreeMap<(AtomRef, Side), Vec<AtomId>>,
    visible_scalar_count: usize,
    visible_utf8_len: usize,
    visible_utf16_len: usize,
    visible_tail: Option<AtomId>,
    cache: RefCell<RTextCache>,
}

#[derive(Debug, Clone, Default)]
struct RTextCache {
    complete_atom_order: Option<Vec<AtomId>>,
    complete_order_with_sentinels: Option<Vec<AtomRef>>,
    visible_atoms: Option<Vec<AtomId>>,
    visible_text: Option<String>,
}

impl RTextCache {
    fn clear(&mut self) {
        self.complete_atom_order = None;
        self.complete_order_with_sentinels = None;
        self.visible_atoms = None;
        self.visible_text = None;
    }
}

impl PartialEq for RTextState {
    fn eq(&self, other: &Self) -> bool {
        self.text_id == other.text_id
            && self.atoms == other.atoms
            && self.runs == other.runs
            && self.marks == other.marks
            && self.inlines == other.inlines
    }
}

impl Eq for RTextState {}

#[derive(Debug, Clone, Copy)]
enum TraversalFrame {
    Visit(AtomRef),
    Emit(AtomId),
}

impl RTextState {
    pub fn new(text_id: TextId) -> Self {
        Self {
            text_id,
            atoms: BTreeMap::new(),
            runs: BTreeMap::new(),
            marks: Vec::new(),
            inlines: BTreeMap::new(),
            child_index: BTreeMap::new(),
            visible_scalar_count: 0,
            visible_utf8_len: 0,
            visible_utf16_len: 0,
            visible_tail: None,
            cache: RefCell::new(RTextCache::default()),
        }
    }

    pub fn atoms(&self) -> &BTreeMap<AtomId, LogicalAtom> {
        &self.atoms
    }

    pub fn runs(&self) -> &BTreeMap<OperationId, RunRecord> {
        &self.runs
    }

    pub fn marks(&self) -> &[MarkRecord] {
        &self.marks
    }

    pub fn visible_text(&self) -> String {
        if let Some(cached) = self.cache.borrow().visible_text.clone() {
            return cached;
        }
        let text: String = self
            .complete_atom_order()
            .into_iter()
            .filter_map(|id| {
                let atom = self.atoms.get(&id)?;
                (!atom.deleted).then_some(atom.scalar)
            })
            .collect();
        self.cache.borrow_mut().visible_text = Some(text.clone());
        text
    }

    pub fn visible_atoms(&self) -> Vec<AtomId> {
        if let Some(cached) = self.cache.borrow().visible_atoms.clone() {
            return cached;
        }
        let atoms: Vec<AtomId> = self
            .complete_atom_order()
            .into_iter()
            .filter(|id| {
                self.atoms
                    .get(id)
                    .map(|atom| !atom.deleted)
                    .unwrap_or(false)
            })
            .collect();
        self.cache.borrow_mut().visible_atoms = Some(atoms.clone());
        atoms
    }

    pub fn scalar_len(&self) -> usize {
        self.visible_scalar_count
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
        if scalar_index > self.scalar_len() {
            return Err(CollabError::InvalidRange);
        }
        match unit {
            IndexUnit::UnicodeScalar => Ok(scalar_index),
            IndexUnit::Utf8Byte if scalar_index == self.visible_scalar_count => {
                Ok(self.visible_utf8_len)
            }
            IndexUnit::Utf8Byte => Ok(self
                .visible_text()
                .chars()
                .take(scalar_index)
                .map(char::len_utf8)
                .sum()),
            IndexUnit::Utf16CodeUnit if scalar_index == self.visible_scalar_count => {
                Ok(self.visible_utf16_len)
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
        if self.runs.contains_key(&operation_id) {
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
        if self.runs.contains_key(&operation_id) {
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
        if self.runs.contains_key(&operation_id) {
            return Ok(());
        }

        let visible_tail_before = self.visible_tail;
        let visible_count_before = self.visible_scalar_count;
        let mut scalars = text.chars().peekable();
        let Some(first_scalar) = scalars.next() else {
            return Err(CollabError::EmptyInsertRun);
        };

        let first_parent_side =
            if self.has_prepare_right_child(insert.left_origin, operation_id, causal) {
                (insert.right_origin, Side::Left)
            } else {
                (insert.left_origin, Side::Right)
            };

        let first_id = AtomId::new(operation_id, 0);
        self.insert_atom(LogicalAtom {
            id: first_id,
            left_origin: insert.left_origin,
            right_origin: insert.right_origin,
            parent: first_parent_side.0,
            side: first_parent_side.1,
            scalar: first_scalar,
            deleted: false,
        });

        let mut new_atom_ids = vec![first_id];
        let mut previous = first_id;
        let mut scalar_count = 1u32;
        for scalar in scalars {
            let id = AtomId::new(operation_id, scalar_count);
            self.insert_atom(LogicalAtom {
                id,
                left_origin: AtomRef::Atom(previous),
                right_origin: insert.right_origin,
                parent: AtomRef::Atom(previous),
                side: Side::Right,
                scalar,
                deleted: false,
            });
            new_atom_ids.push(id);
            previous = id;
            scalar_count += 1;
        }

        self.runs.insert(
            operation_id,
            RunRecord {
                run_id: operation_id,
                left_origin: insert.left_origin,
                right_origin: insert.right_origin,
                utf8: insert.utf8.clone(),
                scalar_count,
            },
        );
        self.visible_scalar_count += scalar_count as usize;
        self.visible_utf8_len += insert.utf8.len();
        self.visible_utf16_len += text.encode_utf16().count();
        let appended_at_visible_tail = match (visible_count_before, visible_tail_before) {
            (0, None) => {
                insert.left_origin == AtomRef::Start && insert.right_origin == AtomRef::End
            }
            (_, Some(tail)) => {
                insert.left_origin == AtomRef::Atom(tail) && insert.right_origin == AtomRef::End
            }
            _ => false,
        };
        match insert.right_origin {
            AtomRef::End if appended_at_visible_tail => self.visible_tail = Some(previous),
            // A non-End-anchored insert can still become the new visible tail: if
            // its left origin is the current tail and its right origin is a
            // tombstone that lies after the tail, the new atoms are appended past
            // the cached tail, which would leave `visible_tail` stale. We cannot
            // prove in O(1) that the cached tail survives, so invalidate it and
            // let `anchor_at` fall back to the order-based path. This is the
            // E0.2b independent-reference regression: the cached tail must never
            // outlive an insert that could move the last visible atom.
            _ => self.visible_tail = None,
        }
        // Fast path: when the run is a clean append at the very end of the
        // complete order (attached as a right child of left_origin, and
        // left_origin is currently the last atom in the cached order), extend the
        // derived caches in place instead of discarding and rebuilding them.
        // Anything else (mid-document insert, End-anchored insert, or a cold
        // cache) falls back to full invalidation. Caches are excluded from
        // PartialEq and canonical bytes, so correctness is unaffected.
        let appends_at_complete_end = appended_at_visible_tail
            && first_parent_side.1 == Side::Right
            && first_parent_side.0 == insert.left_origin
            && {
                let cache = self.cache.borrow();
                match (insert.left_origin, cache.complete_atom_order.as_ref()) {
                    (AtomRef::Start, Some(order)) => order.is_empty(),
                    (AtomRef::Atom(tail), Some(order)) => order.last() == Some(&tail),
                    _ => false,
                }
            };
        if appends_at_complete_end {
            let cache = self.cache.get_mut();
            if let Some(order) = cache.complete_atom_order.as_mut() {
                order.extend(new_atom_ids.iter().copied());
            }
            if let Some(visible) = cache.visible_atoms.as_mut() {
                visible.extend(new_atom_ids.iter().copied());
            }
            if let Some(sentinels) = cache.complete_order_with_sentinels.as_mut() {
                let end = sentinels.pop();
                sentinels.extend(new_atom_ids.iter().map(|id| AtomRef::Atom(*id)));
                if let Some(end) = end {
                    sentinels.push(end);
                }
            }
            if let Some(text_cache) = cache.visible_text.as_mut() {
                text_cache.push_str(text);
            }
        } else {
            self.invalidate_cache();
        }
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
                .runs
                .get(&interval.run_id)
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
                    .atoms
                    .get_mut(&atom_id)
                    .ok_or(CollabError::UnknownAtom)?;
                if !atom.deleted {
                    self.visible_scalar_count -= 1;
                    self.visible_utf8_len -= atom.scalar.len_utf8();
                    self.visible_utf16_len -= atom.scalar.len_utf16();
                    if self.visible_tail == Some(atom_id) {
                        self.visible_tail = None;
                    }
                }
                atom.deleted = true;
            }
        }
        self.invalidate_cache();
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
        if scalar_index > self.visible_scalar_count {
            return Err(CollabError::InvalidRange);
        }
        if scalar_index == self.visible_scalar_count {
            let left = match (scalar_index, self.visible_tail) {
                (0, None) => AtomRef::Start,
                (_, Some(tail)) => AtomRef::Atom(tail),
                _ => return self.anchor_at_by_order(scalar_index, association),
            };
            return Ok(TextAnchor {
                text_id: self.text_id,
                left,
                right: AtomRef::End,
                association,
            });
        }
        self.anchor_at_by_order(scalar_index, association)
    }

    fn anchor_at_by_order(
        &self,
        scalar_index: usize,
        association: AnchorAssociation,
    ) -> Result<TextAnchor> {
        let visible = self.visible_atoms();
        let left = if scalar_index == 0 {
            AtomRef::Start
        } else {
            AtomRef::Atom(visible[scalar_index - 1])
        };
        let complete = self.complete_order_with_sentinels();
        let left_pos = complete
            .iter()
            .position(|item| *item == left)
            .ok_or(CollabError::InvalidAnchor)?;
        let right = complete
            .iter()
            .skip(left_pos + 1)
            .copied()
            .find(|item| *item != AtomRef::Start)
            .unwrap_or(AtomRef::End);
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
        let (start_association, end_association) = match boundary_mode {
            MarkBoundaryMode::Fixed => (
                AnchorAssociation::AfterConcurrent,
                AnchorAssociation::BeforeConcurrent,
            ),
            MarkBoundaryMode::Expanding => (
                AnchorAssociation::BeforeConcurrent,
                AnchorAssociation::AfterConcurrent,
            ),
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
        let complete = self.complete_order_with_sentinels();
        match anchor.association {
            AnchorAssociation::BeforeConcurrent => {
                let left_pos = complete
                    .iter()
                    .position(|item| *item == anchor.left)
                    .ok_or(CollabError::InvalidAnchor)?;
                Ok(self.visible_count_through_complete_position(left_pos, &complete))
            }
            AnchorAssociation::AfterConcurrent => {
                let right_pos = complete
                    .iter()
                    .position(|item| *item == anchor.right)
                    .ok_or(CollabError::InvalidAnchor)?;
                Ok(self.visible_count_before_complete_position(right_pos, &complete))
            }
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
        let runs = self
            .runs
            .values()
            .map(|run| {
                let head_side = self
                    .atoms
                    .get(&AtomId::new(run.run_id, 0))
                    .map(|atom| atom.side)
                    .expect("run head atom exists");
                CanonicalTextRun {
                    record: run.clone(),
                    head_side,
                }
            })
            .collect();
        encode_canonical_text(
            self.text_id,
            runs,
            self.deletion_intervals(),
            &self.marks,
            &self.inlines,
        )
    }

    /// Tombstoned scalars as coalesced `[run_id, start_scalar, count]` intervals,
    /// ordered by `(run_id, start_scalar)` via the atom map's key order.
    fn deletion_intervals(&self) -> Vec<AtomInterval> {
        let mut intervals: Vec<AtomInterval> = Vec::new();
        for (id, atom) in &self.atoms {
            if !atom.deleted {
                continue;
            }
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

    pub fn canonical_bytes(&self) -> Result<Vec<u8>> {
        encode(&self.canonical_cbor()?).map_err(|error| CollabError::Codec(error.to_string()))
    }

    pub fn from_canonical_cbor(value: CborValue) -> Result<Self> {
        let decoded = decode_canonical_text(value)?;
        let mut state = Self::new(decoded.text_id);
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
            if state.runs.insert(run_id, run).is_some() {
                return Err(CollabError::Structural(
                    "snapshot text state contains duplicate run ids".into(),
                ));
            }
            // Reconstruct atoms exactly as apply_insert_run placed them: the head
            // atom from its stored FugueMax side, the rest as a right-child chain.
            let head_parent = match head_side {
                Side::Left => right_origin,
                Side::Right => left_origin,
            };
            let head_id = AtomId::new(run_id, 0);
            if state.atoms.contains_key(&head_id) {
                return Err(CollabError::Structural(
                    "snapshot text state contains duplicate atom ids".into(),
                ));
            }
            state.insert_atom(LogicalAtom {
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
                state.insert_atom(LogicalAtom {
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
        }
        for interval in decoded.deletions {
            let end = interval
                .start_scalar
                .checked_add(interval.scalar_count)
                .ok_or(CollabError::InvalidRange)?;
            for offset in interval.start_scalar..end {
                let atom = state
                    .atoms
                    .get_mut(&AtomId::new(interval.run_id, offset))
                    .ok_or_else(|| {
                        CollabError::Structural("snapshot deletion references unknown atom".into())
                    })?;
                atom.deleted = true;
            }
        }
        state.marks = decoded.marks;
        state.inlines = decoded.inlines;
        state.validate_decoded_state()?;
        state.rebuild_visible_summary();
        Ok(state)
    }

    fn validate_decoded_state(&self) -> Result<()> {
        for atom in self.atoms.values() {
            let run = self.runs.get(&atom.id.run_id).ok_or_else(|| {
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
            AtomRef::Atom(id) => self.atoms.contains_key(&id),
        }
    }

    fn has_prepare_right_child(
        &self,
        parent: AtomRef,
        current: OperationId,
        causal: &impl CausalContext,
    ) -> bool {
        self.child_index
            .get(&(parent, Side::Right))
            .map(|children| {
                children
                    .iter()
                    .filter_map(|id| self.atoms.get(id))
                    .any(|atom| causal.operation_happens_before(atom.id.run_id, current))
            })
            .unwrap_or(false)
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
                self.atoms.contains_key(&id)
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

    fn complete_atom_order(&self) -> Vec<AtomId> {
        if let Some(cached) = self.cache.borrow().complete_atom_order.clone() {
            return cached;
        }
        let order = self.compute_complete_atom_order();
        self.cache.borrow_mut().complete_atom_order = Some(order.clone());
        order
    }

    /// The complete order by the in-order traversal of SPEC-005 section 8, with the right
    /// siblings of every node ordered by the pairwise comparator of `crate::order` (8.2: the later
    /// right origin first, then the lower AtomId; the right origins are compared by that same
    /// comparator, by their places in the insertion tree).
    fn compute_complete_atom_order(&self) -> Vec<AtomId> {
        let mut out = Vec::with_capacity(self.atoms.len());
        let mut emitted = BTreeSet::new();
        // Visit End after Start so atoms anchored as left-children of End are
        // emitted at the end of the order instead of being dropped. This happens
        // when an insertion's left origin already has a right child and its right
        // origin is End — e.g. re-inserting at the tail after deleting a trailing
        // run, or inserting after every visible atom has been deleted.
        let mut stack = vec![
            TraversalFrame::Visit(AtomRef::End),
            TraversalFrame::Visit(AtomRef::Start),
        ];
        while let Some(frame) = stack.pop() {
            match frame {
                TraversalFrame::Visit(parent) => {
                    let mut right = self.child_ids(parent, Side::Right);
                    right.sort_by(|a, b| {
                        order::compare_siblings(self, AtomRef::Atom(*a), AtomRef::Atom(*b))
                    });
                    for id in right.into_iter().rev() {
                        stack.push(TraversalFrame::Visit(AtomRef::Atom(id)));
                    }
                    if let AtomRef::Atom(id) = parent {
                        stack.push(TraversalFrame::Emit(id));
                    }
                    let left = self.child_ids(parent, Side::Left);
                    for id in left.into_iter().rev() {
                        stack.push(TraversalFrame::Visit(AtomRef::Atom(id)));
                    }
                }
                TraversalFrame::Emit(id) => {
                    if emitted.insert(id) {
                        out.push(id);
                    }
                }
            }
        }
        out
    }

    fn complete_order_with_sentinels(&self) -> Vec<AtomRef> {
        if let Some(cached) = self.cache.borrow().complete_order_with_sentinels.clone() {
            return cached;
        }
        let mut out = Vec::with_capacity(self.atoms.len() + 2);
        out.push(AtomRef::Start);
        out.extend(self.complete_atom_order().into_iter().map(AtomRef::Atom));
        out.push(AtomRef::End);
        self.cache.borrow_mut().complete_order_with_sentinels = Some(out.clone());
        out
    }

    fn invalidate_cache(&mut self) {
        self.cache.get_mut().clear();
    }

    fn rebuild_visible_summary(&mut self) {
        let visible_atoms = self.visible_atoms();
        let mut utf8_len = 0usize;
        let mut utf16_len = 0usize;
        for id in &visible_atoms {
            let atom = self.atoms.get(id).expect("visible atom exists");
            utf8_len += atom.scalar.len_utf8();
            utf16_len += atom.scalar.len_utf16();
        }
        self.visible_scalar_count = visible_atoms.len();
        self.visible_utf8_len = utf8_len;
        self.visible_utf16_len = utf16_len;
        self.visible_tail = visible_atoms.last().copied();
    }

    fn child_ids(&self, parent: AtomRef, side: Side) -> Vec<AtomId> {
        self.child_index
            .get(&(parent, side))
            .cloned()
            .unwrap_or_default()
    }

    fn insert_atom(&mut self, atom: LogicalAtom) {
        let id = atom.id;
        let parent = atom.parent;
        let side = atom.side;
        self.atoms.insert(id, atom);
        let children = self.child_index.entry((parent, side)).or_default();
        match children.binary_search(&id) {
            Ok(_) => {}
            Err(index) => children.insert(index, id),
        }
    }

    fn visible_count_through_complete_position(
        &self,
        position: usize,
        complete: &[AtomRef],
    ) -> usize {
        complete
            .iter()
            .take(position + 1)
            .filter(|item| match item {
                AtomRef::Atom(id) => self
                    .atoms
                    .get(id)
                    .map(|atom| !atom.deleted)
                    .unwrap_or(false),
                _ => false,
            })
            .count()
    }

    fn visible_count_before_complete_position(
        &self,
        position: usize,
        complete: &[AtomRef],
    ) -> usize {
        complete
            .iter()
            .take(position)
            .filter(|item| match item {
                AtomRef::Atom(id) => self
                    .atoms
                    .get(id)
                    .map(|atom| !atom.deleted)
                    .unwrap_or(false),
                _ => false,
            })
            .count()
    }
}

impl order::AtomTree for RTextState {
    fn placement(&self, id: AtomId) -> order::Placement {
        let atom = self.atoms.get(&id).expect("atom on a path exists");
        order::Placement {
            parent: atom.parent,
            side: atom.side,
            right_origin: atom.right_origin,
        }
    }
}

/// Production implementation of the `TextState` seam: every method delegates
/// to the corresponding inherent method, so no external call site or byte of
/// canonical output changes.
impl TextState for RTextState {
    fn new(text_id: TextId) -> Self {
        RTextState::new(text_id)
    }

    fn apply_insert_run(
        &mut self,
        operation_id: OperationId,
        insert: &TextInsertRun,
        causal: &impl CausalContext,
    ) -> Result<()> {
        RTextState::apply_insert_run(self, operation_id, insert, causal)
    }

    fn apply_delete_atoms(
        &mut self,
        operation_id: OperationId,
        delete: &TextDeleteAtoms,
        causal: &impl CausalContext,
    ) -> Result<()> {
        RTextState::apply_delete_atoms(self, operation_id, delete, causal)
    }

    fn apply_mark_span(
        &mut self,
        operation_id: OperationId,
        span: TextMarkSpan,
        causal: &impl CausalContext,
    ) -> Result<()> {
        RTextState::apply_mark_span(self, operation_id, span, causal)
    }

    fn anchor_at(&self, scalar_index: usize, association: AnchorAssociation) -> Result<TextAnchor> {
        RTextState::anchor_at(self, scalar_index, association)
    }

    fn resolve_anchor(&self, anchor: &TextAnchor) -> Result<usize> {
        RTextState::resolve_anchor_scalar(self, anchor)
    }

    fn visible_text(&self) -> String {
        RTextState::visible_text(self)
    }

    fn visible_atoms(&self) -> Vec<AtomId> {
        RTextState::visible_atoms(self)
    }

    fn scalar_len(&self) -> usize {
        RTextState::scalar_len(self)
    }

    fn scalar_index_from_offset(&self, unit: IndexUnit, offset: usize) -> Result<usize> {
        RTextState::scalar_index_from_offset(self, unit, offset)
    }

    fn offset_from_scalar_index(&self, unit: IndexUnit, scalar_index: usize) -> Result<usize> {
        RTextState::offset_from_scalar_index(self, unit, scalar_index)
    }

    fn scalar_index_from_utf8_offset(&self, offset: usize) -> Result<usize> {
        RTextState::scalar_index_from_utf8_offset(self, offset)
    }

    fn scalar_index_from_utf16_offset(&self, offset: usize) -> Result<usize> {
        RTextState::scalar_index_from_utf16_offset(self, offset)
    }

    fn canonical_cbor(&self) -> Result<CborValue> {
        RTextState::canonical_cbor(self)
    }

    fn canonical_bytes(&self) -> Result<Vec<u8>> {
        RTextState::canonical_bytes(self)
    }

    fn from_canonical_cbor(value: CborValue) -> Result<Self> {
        RTextState::from_canonical_cbor(value)
    }
}

/// Interval validation local to the oracle (verbatim copy of the production rule),
/// so the oracle does not share validation code with the production model.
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

#[cfg(test)]
mod tests {
    use super::*;
    use collab_types::ActorId;

    fn op(actor_hex: &str, sequence: u64) -> OperationId {
        OperationId::new(ActorId::from_hex(actor_hex).unwrap(), sequence, 0).unwrap()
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

    /// Failure detected: a tail append on a warm RTextState drops the derived
    /// order or visible-text cache instead of extending it in place, so the
    /// oracle would silently recompute on every append and stop testing the
    /// warm fast path.
    #[test]
    fn append_fast_path_extends_warm_cache() {
        let text_id = TextId::default();
        let mut text = RTextState::new(text_id);
        let ctx = ExistingAtomsHappenBefore;
        text.apply_insert_run(
            op("00000000000000000000000000000001", 1),
            &TextInsertRun::new(text_id, AtomRef::Start, AtomRef::End, "hello").unwrap(),
            &ctx,
        )
        .unwrap();
        // Warm the derived caches.
        assert_eq!(text.visible_text(), "hello");
        assert!(text.cache.borrow().complete_atom_order.is_some());

        // Append at the tail with a warm cache: the fast path must extend the
        // caches in place rather than invalidate them.
        let anchor = text
            .anchor_at(text.scalar_len(), AnchorAssociation::AfterConcurrent)
            .unwrap();
        text.apply_insert_run(
            op("00000000000000000000000000000001", 2),
            &TextInsertRun::new(text_id, anchor.left, anchor.right, " world").unwrap(),
            &ctx,
        )
        .unwrap();
        assert!(
            text.cache.borrow().complete_atom_order.is_some(),
            "tail append should keep the order cache warm"
        );
        assert!(text.cache.borrow().visible_text.is_some());
        assert_eq!(text.visible_text(), "hello world");

        // A mid-document insert is not a clean tail append, so it invalidates.
        let mid = text
            .anchor_at(2, AnchorAssociation::AfterConcurrent)
            .unwrap();
        text.apply_insert_run(
            op("00000000000000000000000000000001", 3),
            &TextInsertRun::new(text_id, mid.left, mid.right, "X").unwrap(),
            &ctx,
        )
        .unwrap();
        assert!(text.cache.borrow().complete_atom_order.is_none());
        assert_eq!(text.visible_text(), "heXllo world");
    }
}
