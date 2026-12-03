//! E0.2 cross-model differential harness.
//!
//! This integration test proves that the production run-compressed text model
//! (`RTextState`) and the deliberately naive, physically independent reference
//! model (`ReferenceTextState`) observe identical document behavior under
//! randomized causal edit traces delivered in every order.
//!
//! Per the Slice E brief, the current same-model oracle compares two instances
//! of the optimized model and therefore cannot catch an order-independent bug
//! that writes the same wrong canonical bytes on both sides. This harness closes
//! that gap: both models share only the audited canonical encoder (shielded by
//! the populated-v1 golden); their storage layout and order computation are
//! independent. A divergence here is a real bug in one of the two models.
//!
//! The harness defines a LOCAL test adapter trait `TraceDriver` (NOT the
//! production `TextState` trait introduced in E0.3) implemented by both models,
//! a seeded deterministic trace generator with causal validity, an exhaustive
//! and a sampled delivery-permutation enumerator, and an `assert_drivers_agree`
//! comparison that checks identical visible text, visible atoms, anchor
//! resolutions, mark projections, and canonical bytes on EVERY delivery
//! permutation, plus within-model convergence across permutations over the same
//! observable surface (visible text, visible atoms, canonical bytes, anchor
//! resolutions, and mark projections). A dedicated stale-anchor test captures
//! anchors on an early state and resolves them on the final state of both models
//! under every permutation.
//!
//! E1 extends the harness with the optimized run-compressed model
//! (`RunCompressedTextState`): every scenario now ALSO drives the optimized
//! model against the independent reference oracle with the same assertion
//! classes and the same permutation coverage. The original production-vs-
//! reference differential remains fully intact.
//!
//! E2 adds segment-index checks on top (nothing is weakened or removed): the
//! optimized model's incrementally maintained segment index is validated
//! against ground truth after every applied change across randomized sampled
//! permutations (`validate_segment_index`: order equality with the
//! independent FugueMax recompute, cached-count consistency, split/coalesce
//! invariants, atom-to-segment map bijection), and a local-editing scenario
//! proves the index is maintained incrementally (zero full rebuilds) through
//! typing, mid-segment insertion, multi-run deletion, and duplicate
//! redelivery.
//!
//! E3 extends the harness further (closing the E2 review findings): the
//! segment-index invariants now run after EVERY applied change in EVERY
//! scenario (randomized exhaustive and sampled permutations, all SPEC-005
//! section 19 hard cases, duplicate delivery, single-order typing) through the
//! `TraceDriver::validate_invariants` hook; the `ModelFingerprint` now
//! includes the full scalar/UTF-8/UTF-16 index-conversion surface (every
//! boundary offset plus out-of-range and mid-scalar offsets, successes and
//! rejections alike), so conversions are cross-model-diffed and checked for
//! order independence on every permutation; and a direct optimized-model test
//! asserts that mid-scalar UTF-8/UTF-16 offsets are rejected with
//! `InvalidRange`.
//!
//! E5 promotes the optimized model to production and adds coverage for the
//! inherent surface external call sites use beyond the `TextState` trait
//! (nothing weakened or removed): randomized traces driven exclusively through
//! `apply_operation` (including foreign-text-id operations and MergeBarrier
//! no-ops) with per-change outcome equality on all three models,
//! `anchors_for_mark_range` diffed structurally between the optimized model
//! and the reference plus resolution-diffed across all three models for every
//! visible range and boundary mode, `delete_intervals_for_visible_range`
//! diffed exactly (successes and rejections) across all three models, and
//! direct tests closing the E4 review findings: compacted-run redelivery
//! keeps live-replica error precedence for malformed redeliveries, and
//! `install_compaction_redirect` rejects live-run sources at any offset and
//! bounds sources to a contiguous prefix of the purged run.
//!
//! E4 strengthens round-trip and snapshot-decode coverage and exercises the
//! compaction-redirect groundwork (again adding, never weakening): a
//! decode-and-continue test encodes every model mid-history, decodes the
//! canonical CBOR back (including the optimized model decoding the REFERENCE
//! model's canonical value), resolves anchors captured before the round-trip
//! on the decoded states, then CONTINUES applying the rest of the trace on
//! live and decoded states alike with segment-index invariants validated
//! after every change and full final-fingerprint equality (SPEC-005 section
//! 19 case 12); and two direct optimized-model tests drive atom references
//! through installed compaction redirects (SPEC-005 section 11.1): anchors
//! and mark projection over purged endpoints (chains, sentinel targets,
//! dangling references, install-time rejection rules) and edits whose
//! origins or targets were purged (redirected-origin insert placement,
//! deletes over compacted runs, idempotent redelivery of a compacted run).

use std::collections::{BTreeMap, BTreeSet};

use collab_text::{CausalContext, RunCompressedTextState};
use collab_text_oracle::{RTextState, ReferenceTextState};
use collab_types::{
    ActorId, AnchorAssociation, AtomId, AtomInterval, AtomRef, CanonicalValue, CollabError,
    IndexUnit, MarkBoundaryMode, MarkValue, Operation, OperationId, Result, TextAnchor,
    TextDeleteAtoms, TextId, TextInsertRun, TextMarkSpan,
};

/// Mark key used by the randomized generator and the scenario builders. The mark
/// projection differential compares projected ranges for this key on every
/// delivery permutation.
const MARK_KEY: &str = "core.bold";

/// Unicode scalars used by randomized payloads, including a combining mark, to
/// exercise UTF-8 / UTF-16 width and index conversions per SPEC-005 section 19.
const UNICODE_PALETTE: [char; 8] = ['a', 'b', 'z', 'é', 'ñ', '😀', '汉', '\u{0301}'];

// ---------------------------------------------------------------------------
// Test adapter trait
// ---------------------------------------------------------------------------

/// Local test adapter implemented by both text models. This is a TEST adapter,
/// not the production `TextState` trait (which is introduced in E0.3). It only
/// exposes the observable surface the differential harness needs.
trait TraceDriver {
    fn new(text_id: TextId) -> Self;
    fn insert_run(
        &mut self,
        op: OperationId,
        insert: &TextInsertRun,
        causal: &TraceCausal,
    ) -> Result<()>;
    fn delete_atoms(
        &mut self,
        op: OperationId,
        delete: &TextDeleteAtoms,
        causal: &TraceCausal,
    ) -> Result<()>;
    fn mark_span(
        &mut self,
        op: OperationId,
        span: TextMarkSpan,
        causal: &TraceCausal,
    ) -> Result<()>;
    fn visible_text(&self) -> String;
    fn visible_atoms(&self) -> Vec<AtomId>;
    fn canonical_bytes(&self) -> Result<Vec<u8>>;
    /// Round-trips an anchor at a visible gap: creates the anchor with the given
    /// association and resolves it back to a scalar index. Exercises both the
    /// anchor construction and resolution paths of the model.
    fn anchor_scalar(&self, scalar_index: usize, association: AnchorAssociation) -> Result<usize>;
    /// Resolves an externally supplied anchor (possibly captured on an earlier
    /// state) to a scalar index on the current state. Used by the stale-anchor
    /// differential.
    fn resolve_anchor(&self, anchor: &TextAnchor) -> Result<usize>;
    /// Projected maximal mark ranges for `key` (SPEC-005 section 13.4). Exercises
    /// anchor resolution and LWW/boundary resolution that raw canonical bytes do
    /// not.
    fn projected_mark_ranges(
        &self,
        key: &str,
        causal: &TraceCausal,
    ) -> Vec<(usize, usize, CanonicalValue)>;
    /// Visible scalar index for an offset in the given unit (SPEC-005 section
    /// 12). Part of the cross-model conversion diff.
    fn scalar_index_from_offset(&self, unit: IndexUnit, offset: usize) -> Result<usize>;
    /// Offset in the given unit for a visible scalar index.
    fn offset_from_scalar_index(&self, unit: IndexUnit, scalar_index: usize) -> Result<usize>;
    /// Model-internal structural invariant check, run after every applied
    /// change in every scenario. Defaults to a no-op; the optimized model
    /// overrides it with `validate_segment_index`.
    fn validate_invariants(&self) {}
}

impl TraceDriver for RTextState {
    fn new(text_id: TextId) -> Self {
        RTextState::new(text_id)
    }

    fn insert_run(
        &mut self,
        op: OperationId,
        insert: &TextInsertRun,
        causal: &TraceCausal,
    ) -> Result<()> {
        self.apply_insert_run(op, insert, causal)
    }

    fn delete_atoms(
        &mut self,
        op: OperationId,
        delete: &TextDeleteAtoms,
        causal: &TraceCausal,
    ) -> Result<()> {
        self.apply_delete_atoms(op, delete, causal)
    }

    fn mark_span(
        &mut self,
        op: OperationId,
        span: TextMarkSpan,
        causal: &TraceCausal,
    ) -> Result<()> {
        self.apply_mark_span(op, span, causal)
    }

    fn visible_text(&self) -> String {
        RTextState::visible_text(self)
    }

    fn visible_atoms(&self) -> Vec<AtomId> {
        RTextState::visible_atoms(self)
    }

    fn canonical_bytes(&self) -> Result<Vec<u8>> {
        RTextState::canonical_bytes(self)
    }

    fn anchor_scalar(&self, scalar_index: usize, association: AnchorAssociation) -> Result<usize> {
        let anchor = self.anchor_at(scalar_index, association)?;
        self.resolve_anchor_scalar(&anchor)
    }

    fn resolve_anchor(&self, anchor: &TextAnchor) -> Result<usize> {
        self.resolve_anchor_scalar(anchor)
    }

    fn projected_mark_ranges(
        &self,
        key: &str,
        causal: &TraceCausal,
    ) -> Vec<(usize, usize, CanonicalValue)> {
        RTextState::projected_mark_ranges(self, key, causal)
    }

    fn scalar_index_from_offset(&self, unit: IndexUnit, offset: usize) -> Result<usize> {
        RTextState::scalar_index_from_offset(self, unit, offset)
    }

    fn offset_from_scalar_index(&self, unit: IndexUnit, scalar_index: usize) -> Result<usize> {
        RTextState::offset_from_scalar_index(self, unit, scalar_index)
    }
}

impl TraceDriver for ReferenceTextState {
    fn new(text_id: TextId) -> Self {
        ReferenceTextState::new(text_id)
    }

    fn insert_run(
        &mut self,
        op: OperationId,
        insert: &TextInsertRun,
        causal: &TraceCausal,
    ) -> Result<()> {
        self.apply_insert_run(op, insert, causal)
    }

    fn delete_atoms(
        &mut self,
        op: OperationId,
        delete: &TextDeleteAtoms,
        causal: &TraceCausal,
    ) -> Result<()> {
        self.apply_delete_atoms(op, delete, causal)
    }

    fn mark_span(
        &mut self,
        op: OperationId,
        span: TextMarkSpan,
        causal: &TraceCausal,
    ) -> Result<()> {
        self.apply_mark_span(op, span, causal)
    }

    fn visible_text(&self) -> String {
        ReferenceTextState::visible_text(self)
    }

    fn visible_atoms(&self) -> Vec<AtomId> {
        ReferenceTextState::visible_atoms(self)
    }

    fn canonical_bytes(&self) -> Result<Vec<u8>> {
        ReferenceTextState::canonical_bytes(self)
    }

    fn anchor_scalar(&self, scalar_index: usize, association: AnchorAssociation) -> Result<usize> {
        let anchor = self.anchor_at(scalar_index, association)?;
        self.resolve_anchor_scalar(&anchor)
    }

    fn resolve_anchor(&self, anchor: &TextAnchor) -> Result<usize> {
        self.resolve_anchor_scalar(anchor)
    }

    fn projected_mark_ranges(
        &self,
        key: &str,
        causal: &TraceCausal,
    ) -> Vec<(usize, usize, CanonicalValue)> {
        ReferenceTextState::projected_mark_ranges(self, key, causal)
    }

    fn scalar_index_from_offset(&self, unit: IndexUnit, offset: usize) -> Result<usize> {
        ReferenceTextState::scalar_index_from_offset(self, unit, offset)
    }

    fn offset_from_scalar_index(&self, unit: IndexUnit, scalar_index: usize) -> Result<usize> {
        ReferenceTextState::offset_from_scalar_index(self, unit, scalar_index)
    }
}

impl TraceDriver for RunCompressedTextState {
    fn new(text_id: TextId) -> Self {
        RunCompressedTextState::new(text_id)
    }

    fn insert_run(
        &mut self,
        op: OperationId,
        insert: &TextInsertRun,
        causal: &TraceCausal,
    ) -> Result<()> {
        self.apply_insert_run(op, insert, causal)
    }

    fn delete_atoms(
        &mut self,
        op: OperationId,
        delete: &TextDeleteAtoms,
        causal: &TraceCausal,
    ) -> Result<()> {
        self.apply_delete_atoms(op, delete, causal)
    }

    fn mark_span(
        &mut self,
        op: OperationId,
        span: TextMarkSpan,
        causal: &TraceCausal,
    ) -> Result<()> {
        self.apply_mark_span(op, span, causal)
    }

    fn visible_text(&self) -> String {
        RunCompressedTextState::visible_text(self)
    }

    fn visible_atoms(&self) -> Vec<AtomId> {
        RunCompressedTextState::visible_atoms(self)
    }

    fn canonical_bytes(&self) -> Result<Vec<u8>> {
        // Route through the mutation-invalidated cache so every randomized
        // trace, delivery permutation, and hard case diffs the CACHED bytes
        // against the reference model's uncached encoding: a stale cache
        // after any mutation kind diverges immediately.
        let cached = RunCompressedTextState::canonical_bytes_cached(self)?;
        let uncached = RunCompressedTextState::canonical_bytes(self)?;
        assert_eq!(
            cached, uncached,
            "cached canonical bytes must match a fresh encode"
        );
        Ok(cached)
    }

    fn anchor_scalar(&self, scalar_index: usize, association: AnchorAssociation) -> Result<usize> {
        let anchor = self.anchor_at(scalar_index, association)?;
        self.resolve_anchor_scalar(&anchor)
    }

    fn resolve_anchor(&self, anchor: &TextAnchor) -> Result<usize> {
        self.resolve_anchor_scalar(anchor)
    }

    fn projected_mark_ranges(
        &self,
        key: &str,
        causal: &TraceCausal,
    ) -> Vec<(usize, usize, CanonicalValue)> {
        RunCompressedTextState::projected_mark_ranges(self, key, causal)
    }

    fn scalar_index_from_offset(&self, unit: IndexUnit, offset: usize) -> Result<usize> {
        RunCompressedTextState::scalar_index_from_offset(self, unit, offset)
    }

    fn offset_from_scalar_index(&self, unit: IndexUnit, scalar_index: usize) -> Result<usize> {
        RunCompressedTextState::offset_from_scalar_index(self, unit, scalar_index)
    }

    fn validate_invariants(&self) {
        self.validate_segment_index();
    }
}

// ---------------------------------------------------------------------------
// Causal context
// ---------------------------------------------------------------------------

/// Causal context derived from a trace's dependency DAG. `operation_happens_before`
/// is the transitive-ancestor relation over change operation ids.
struct TraceCausal {
    ancestors: BTreeMap<OperationId, BTreeSet<OperationId>>,
}

impl CausalContext for TraceCausal {
    fn operation_happens_before(&self, candidate: OperationId, current: OperationId) -> bool {
        if candidate.actor_id == current.actor_id
            && candidate.actor_sequence == current.actor_sequence
        {
            return candidate.operation_index < current.operation_index;
        }
        self.ancestors
            .get(&current)
            .is_some_and(|set| set.contains(&candidate))
    }
}

// ---------------------------------------------------------------------------
// Trace model
// ---------------------------------------------------------------------------

#[derive(Clone)]
enum GenOp {
    Insert(TextInsertRun),
    Delete(TextDeleteAtoms),
    Mark(TextMarkSpan),
}

/// One change in a trace: a single operation with an identity and the indices of
/// the changes it directly depends on (its minimal causal heads at creation).
#[derive(Clone)]
struct Change {
    id: OperationId,
    deps: Vec<usize>,
    op: GenOp,
}

struct Trace {
    text_id: TextId,
    changes: Vec<Change>,
}

impl Trace {
    fn causal(&self) -> TraceCausal {
        build_causal(&self.changes)
    }

    /// Whether a delivery order respects causality: every change appears after
    /// all of its direct dependencies (and therefore all transitive ancestors).
    fn is_causal_order(&self, order: &[usize]) -> bool {
        let mut position = vec![usize::MAX; self.changes.len()];
        for (slot, &idx) in order.iter().enumerate() {
            position[idx] = slot;
        }
        self.changes
            .iter()
            .enumerate()
            .all(|(idx, change)| change.deps.iter().all(|&dep| position[dep] < position[idx]))
    }

    /// All causally valid delivery permutations. Only safe for small traces.
    fn all_delivery_permutations(&self) -> Vec<Vec<usize>> {
        let count = self.changes.len();
        assert!(
            count <= 7,
            "exhaustive permutation enumeration is bounded to 7 changes; got {count}"
        );
        permutations((0..count).collect())
            .into_iter()
            .filter(|order| self.is_causal_order(order))
            .collect()
    }

    /// A deterministic sample of distinct causally valid topological orders for
    /// traces too large to enumerate exhaustively.
    fn sampled_delivery_permutations(&self, samples: usize, seed: u64) -> Vec<Vec<usize>> {
        let mut rng = SplitMix64::new(seed ^ 0x5eed_d1ff_0bad_f00d);
        let mut seen: BTreeSet<Vec<usize>> = BTreeSet::new();
        // Always include a deterministic canonical topological order.
        seen.insert(self.random_topological_order(&mut SplitMix64::new(0)));
        for _ in 0..(samples * 8) {
            if seen.len() >= samples {
                break;
            }
            seen.insert(self.random_topological_order(&mut rng));
        }
        seen.into_iter().collect()
    }

    /// Kahn's algorithm with randomized ready-set selection, producing one
    /// uniform-ish topological order of the dependency DAG.
    fn random_topological_order(&self, rng: &mut SplitMix64) -> Vec<usize> {
        let count = self.changes.len();
        let mut remaining: Vec<usize> = self.changes.iter().map(|c| c.deps.len()).collect();
        let mut dependents: Vec<Vec<usize>> = vec![Vec::new(); count];
        for (idx, change) in self.changes.iter().enumerate() {
            for &dep in &change.deps {
                dependents[dep].push(idx);
            }
        }
        let mut ready: Vec<usize> = (0..count).filter(|&i| remaining[i] == 0).collect();
        let mut order = Vec::with_capacity(count);
        while !ready.is_empty() {
            let pick = rng.below(ready.len());
            let idx = ready.swap_remove(pick);
            order.push(idx);
            for &dependent in &dependents[idx] {
                remaining[dependent] -= 1;
                if remaining[dependent] == 0 {
                    ready.push(dependent);
                }
            }
        }
        assert_eq!(order.len(), count, "dependency graph is not acyclic");
        order
    }
}

fn build_causal(changes: &[Change]) -> TraceCausal {
    let mut ancestors: BTreeMap<OperationId, BTreeSet<OperationId>> = BTreeMap::new();
    for change in changes {
        let mut set = BTreeSet::new();
        for &dep in &change.deps {
            let dep_id = changes[dep].id;
            set.insert(dep_id);
            if let Some(prev) = ancestors.get(&dep_id) {
                set.extend(prev.iter().copied());
            }
        }
        ancestors.insert(change.id, set);
    }
    TraceCausal { ancestors }
}

fn apply_change<D: TraceDriver>(
    driver: &mut D,
    change: &Change,
    causal: &TraceCausal,
) -> Result<()> {
    match &change.op {
        GenOp::Insert(insert) => driver.insert_run(change.id, insert, causal),
        GenOp::Delete(delete) => driver.delete_atoms(change.id, delete, causal),
        GenOp::Mark(span) => driver.mark_span(change.id, span.clone(), causal),
    }
}

// ---------------------------------------------------------------------------
// Differential assertion
// ---------------------------------------------------------------------------

/// Order-independent observable fingerprint of one model. Two delivery
/// permutations of the same trace MUST produce equal fingerprints (convergence),
/// and both models MUST produce equal fingerprints on every permutation.
#[derive(PartialEq)]
struct ModelFingerprint {
    visible_text: String,
    visible_atoms: Vec<AtomId>,
    canonical_bytes: Vec<u8>,
    anchors: Vec<Result<usize>>,
    mark_ranges: Vec<(usize, usize, CanonicalValue)>,
    conversions: Vec<Result<usize>>,
}

/// Resolves every gap/association anchor round-trip, in a stable order, so the
/// resolution vector can be compared across models and across permutations.
fn anchor_resolution_vector<D: TraceDriver>(model: &D) -> Vec<Result<usize>> {
    let len = model.visible_atoms().len();
    let mut out = Vec::with_capacity((len + 1) * 2);
    for gap in 0..=len {
        for association in [
            AnchorAssociation::BeforeConcurrent,
            AnchorAssociation::AfterConcurrent,
        ] {
            out.push(model.anchor_scalar(gap, association));
        }
    }
    out
}

/// Exercises the complete scalar/UTF-8/UTF-16 conversion surface, in a stable
/// order, so conversion outputs (successes AND rejections, including
/// out-of-range and mid-scalar offsets) can be compared across models and
/// across permutations. Closes E2 review finding 2.
fn conversion_vector<D: TraceDriver>(model: &D) -> Vec<Result<usize>> {
    let len = model.visible_atoms().len();
    let mut out = Vec::new();
    // Forward: every scalar boundary (plus one out-of-range index) to every unit.
    for unit in [
        IndexUnit::UnicodeScalar,
        IndexUnit::Utf8Byte,
        IndexUnit::Utf16CodeUnit,
    ] {
        for scalar_index in 0..=(len + 1) {
            out.push(model.offset_from_scalar_index(unit, scalar_index));
        }
    }
    // Backward: EVERY offset up to one past the total width, so mid-scalar
    // offsets (which must reject with InvalidRange) are diffed as well.
    let utf8_total = model
        .offset_from_scalar_index(IndexUnit::Utf8Byte, len)
        .expect("total UTF-8 width");
    let utf16_total = model
        .offset_from_scalar_index(IndexUnit::Utf16CodeUnit, len)
        .expect("total UTF-16 width");
    for scalar_index in 0..=(len + 1) {
        out.push(model.scalar_index_from_offset(IndexUnit::UnicodeScalar, scalar_index));
    }
    for offset in 0..=(utf8_total + 1) {
        out.push(model.scalar_index_from_offset(IndexUnit::Utf8Byte, offset));
    }
    for offset in 0..=(utf16_total + 1) {
        out.push(model.scalar_index_from_offset(IndexUnit::Utf16CodeUnit, offset));
    }
    out
}

fn fingerprint_of<D: TraceDriver>(
    model: &D,
    causal: &TraceCausal,
    label: &str,
    perm_index: usize,
) -> ModelFingerprint {
    let canonical_bytes = model.canonical_bytes().unwrap_or_else(|error| {
        panic!("{label} perm {perm_index}: canonical encoding failed: {error:?}")
    });
    ModelFingerprint {
        visible_text: model.visible_text(),
        visible_atoms: model.visible_atoms(),
        canonical_bytes,
        anchors: anchor_resolution_vector(model),
        mark_ranges: model.projected_mark_ranges(MARK_KEY, causal),
        conversions: conversion_vector(model),
    }
}

/// Drives both models through each delivery order and asserts identical visible
/// text, visible atoms, anchor resolutions, mark projections, and canonical
/// bytes on EVERY permutation, plus that each model is order-independent across
/// the full observable surface (visible text, visible atoms, canonical bytes,
/// anchor resolutions, and mark projections).
fn assert_drivers_agree<A: TraceDriver, B: TraceDriver>(
    trace: &Trace,
    orders: &[Vec<usize>],
    label: &str,
) {
    let causal = trace.causal();
    assert!(!orders.is_empty(), "{label}: no delivery orders to compare");

    let mut converged: Option<ModelFingerprint> = None;
    for (perm_index, order) in orders.iter().enumerate() {
        let mut left = A::new(trace.text_id);
        let mut right = B::new(trace.text_id);
        for &idx in order {
            let change = &trace.changes[idx];
            let left_result = apply_change(&mut left, change, &causal);
            let right_result = apply_change(&mut right, change, &causal);
            assert_eq!(
                left_result, right_result,
                "{label} perm {perm_index}: apply outcome disagreement for change {idx}\norder={order:?}"
            );
            left_result.unwrap_or_else(|error| {
                panic!("{label} perm {perm_index}: model A rejected change {idx}: {error:?}")
            });
            // Structural invariants after every applied change, in every
            // scenario (no-op for models without internal indexes). Closes
            // E2 review finding 1.
            left.validate_invariants();
            right.validate_invariants();
        }

        let left_fp = fingerprint_of(&left, &causal, label, perm_index);
        let right_fp = fingerprint_of(&right, &causal, label, perm_index);

        // Cross-model agreement on every observable, on every permutation.
        assert_eq!(
            left_fp.visible_text, right_fp.visible_text,
            "{label} perm {perm_index}: visible_text mismatch between models\norder={order:?}"
        );
        assert_eq!(
            left_fp.visible_atoms, right_fp.visible_atoms,
            "{label} perm {perm_index}: visible_atoms mismatch between models\norder={order:?}"
        );
        assert_eq!(
            left_fp.canonical_bytes, right_fp.canonical_bytes,
            "{label} perm {perm_index}: canonical bytes mismatch between models\norder={order:?}"
        );
        assert_eq!(
            left_fp.anchors, right_fp.anchors,
            "{label} perm {perm_index}: anchor resolution mismatch between models\norder={order:?}"
        );
        assert_eq!(
            left_fp.mark_ranges, right_fp.mark_ranges,
            "{label} perm {perm_index}: mark projection mismatch between models\norder={order:?}"
        );
        assert_eq!(
            left_fp.conversions, right_fp.conversions,
            "{label} perm {perm_index}: index-conversion mismatch between models\norder={order:?}"
        );

        // Within-model order independence (model A) across the full surface.
        match &converged {
            None => converged = Some(left_fp),
            Some(baseline) => {
                assert_eq!(
                    left_fp.visible_text, baseline.visible_text,
                    "{label} perm {perm_index}: visible_text is not order-independent\norder={order:?}"
                );
                assert_eq!(
                    left_fp.visible_atoms, baseline.visible_atoms,
                    "{label} perm {perm_index}: visible_atoms are not order-independent\norder={order:?}"
                );
                assert_eq!(
                    left_fp.canonical_bytes, baseline.canonical_bytes,
                    "{label} perm {perm_index}: canonical bytes are not order-independent\norder={order:?}"
                );
                assert_eq!(
                    left_fp.anchors, baseline.anchors,
                    "{label} perm {perm_index}: anchor resolutions are not order-independent\norder={order:?}"
                );
                assert_eq!(
                    left_fp.mark_ranges, baseline.mark_ranges,
                    "{label} perm {perm_index}: mark projections are not order-independent\norder={order:?}"
                );
                assert_eq!(
                    left_fp.conversions, baseline.conversions,
                    "{label} perm {perm_index}: index conversions are not order-independent\norder={order:?}"
                );
            }
        }
    }
}

/// Runs the differential over every model pair under gate: the production
/// `RTextState` against the independent reference (the E0 gate, kept fully
/// intact) and the optimized `RunCompressedTextState` against the same
/// reference oracle (the E1 gate), with identical assertion classes.
fn assert_all_model_pairs_agree(trace: &Trace, orders: &[Vec<usize>], label: &str) {
    assert_drivers_agree::<RTextState, ReferenceTextState>(
        trace,
        orders,
        &format!("{label}[production-vs-reference]"),
    );
    assert_drivers_agree::<RunCompressedTextState, ReferenceTextState>(
        trace,
        orders,
        &format!("{label}[optimized-vs-reference]"),
    );
}

fn assert_models_agree_exhaustive(trace: &Trace, label: &str) {
    let orders = trace.all_delivery_permutations();
    assert_all_model_pairs_agree(trace, &orders, label);
}

/// Asserts agreement on a single deterministic causal delivery order. Used for
/// fully linear traces (e.g. sequential typing) whose only valid permutation is
/// the chain itself and which can exceed the exhaustive enumeration bound.
fn assert_models_agree_single_order(trace: &Trace, label: &str) {
    let order = trace.random_topological_order(&mut SplitMix64::new(1));
    assert!(
        trace.is_causal_order(&order),
        "{label}: generated order is not causal"
    );
    assert_all_model_pairs_agree(trace, &[order], label);
}

// ---------------------------------------------------------------------------
// Deterministic RNG
// ---------------------------------------------------------------------------

struct SplitMix64 {
    state: u64,
}

impl SplitMix64 {
    fn new(seed: u64) -> Self {
        Self {
            state: seed.wrapping_add(0x9e37_79b9_7f4a_7c15),
        }
    }

    fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    fn below(&mut self, bound: usize) -> usize {
        if bound == 0 {
            0
        } else {
            (self.next_u64() % bound as u64) as usize
        }
    }
}

// ---------------------------------------------------------------------------
// Trace construction helpers
// ---------------------------------------------------------------------------

fn actor_id_for(index: usize) -> ActorId {
    ActorId::from_hex(&format!("{:032x}", index as u128 + 1)).expect("valid actor hex")
}

fn heads_of(observed: &BTreeSet<usize>, ancestor_idx: &[BTreeSet<usize>]) -> Vec<usize> {
    let mut covered: BTreeSet<usize> = BTreeSet::new();
    for &change in observed {
        covered.extend(ancestor_idx[change].iter().copied());
    }
    observed
        .iter()
        .copied()
        .filter(|change| !covered.contains(change))
        .collect()
}

fn insert_op(view: &RTextState, text_id: TextId, gap: usize, text: &str) -> GenOp {
    let anchor = view
        .anchor_at(gap, AnchorAssociation::AfterConcurrent)
        .expect("valid insert gap");
    GenOp::Insert(TextInsertRun::new(text_id, anchor.left, anchor.right, text).expect("non-empty"))
}

fn delete_op(view: &RTextState, text_id: TextId, start: usize, end: usize) -> GenOp {
    let intervals = view
        .delete_intervals_for_visible_range(start, end)
        .expect("valid delete range");
    GenOp::Delete(TextDeleteAtoms { text_id, intervals })
}

fn random_payload(rng: &mut SplitMix64, max: usize, use_unicode: bool) -> String {
    let count = 1 + rng.below(max);
    (0..count)
        .map(|_| {
            if use_unicode {
                UNICODE_PALETTE[rng.below(UNICODE_PALETTE.len())]
            } else {
                char::from(b'a' + rng.below(26) as u8)
            }
        })
        .collect()
}

fn permutations(items: Vec<usize>) -> Vec<Vec<usize>> {
    if items.len() <= 1 {
        return vec![items];
    }
    let mut out = Vec::new();
    for index in 0..items.len() {
        let mut rest = items.clone();
        let head = rest.remove(index);
        for mut tail in permutations(rest) {
            let mut item = vec![head];
            item.append(&mut tail);
            out.push(item);
        }
    }
    out
}

// ---------------------------------------------------------------------------
// Randomized trace generator
// ---------------------------------------------------------------------------

struct ActorGen {
    actor_id: ActorId,
    next_sequence: u64,
    view: RTextState,
    observed: BTreeSet<usize>,
}

struct TraceConfig {
    seed: u64,
    num_actors: usize,
    num_changes: usize,
    allow_marks: bool,
    use_unicode: bool,
    payload_max: usize,
}

fn generate_op(
    view: &RTextState,
    text_id: TextId,
    rng: &mut SplitMix64,
    allow_marks: bool,
    use_unicode: bool,
    payload_max: usize,
) -> GenOp {
    let len = view.scalar_len();
    let choice = if len == 0 { 0 } else { rng.below(10) };
    if choice < 5 {
        let gap = rng.below(len + 1);
        let payload = random_payload(rng, payload_max, use_unicode);
        insert_op(view, text_id, gap, &payload)
    } else if choice < 8 {
        let start = rng.below(len);
        let end = start + 1 + rng.below(len - start);
        delete_op(view, text_id, start, end)
    } else if allow_marks {
        let start = rng.below(len);
        let end = start + 1 + rng.below(len - start);
        let mode = if rng.below(2) == 0 {
            MarkBoundaryMode::Fixed
        } else {
            MarkBoundaryMode::Expanding
        };
        let (start_anchor, end_anchor) = view
            .anchors_for_mark_range(start, end, mode)
            .expect("valid mark range");
        let value = if rng.below(4) == 0 {
            MarkValue::Clear
        } else {
            MarkValue::Set(CanonicalValue::Bool(true))
        };
        GenOp::Mark(TextMarkSpan {
            text_id,
            start: start_anchor,
            end: end_anchor,
            key: "core.bold".to_string(),
            value,
            boundary_mode: mode,
            explicit_start_association: None,
            explicit_end_association: None,
        })
    } else {
        let gap = rng.below(len + 1);
        let payload = random_payload(rng, payload_max, use_unicode);
        insert_op(view, text_id, gap, &payload)
    }
}

fn generate_trace(config: TraceConfig) -> Trace {
    let text_id = TextId::default();
    let mut rng = SplitMix64::new(config.seed);
    let mut actors: Vec<ActorGen> = (0..config.num_actors)
        .map(|index| ActorGen {
            actor_id: actor_id_for(index),
            next_sequence: 1,
            view: RTextState::new(text_id),
            observed: BTreeSet::new(),
        })
        .collect();
    let mut changes: Vec<Change> = Vec::new();
    let mut ancestor_idx: Vec<BTreeSet<usize>> = Vec::new();

    while changes.len() < config.num_changes {
        let actor_index = rng.below(config.num_actors);

        // Receive phase: deliver a random subset of changes whose dependencies
        // are already observed, building genuine concurrency between actors.
        let rounds = rng.below(3);
        for _ in 0..rounds {
            let deliverable: Vec<usize> = (0..changes.len())
                .filter(|candidate| {
                    !actors[actor_index].observed.contains(candidate)
                        && changes[*candidate]
                            .deps
                            .iter()
                            .all(|dep| actors[actor_index].observed.contains(dep))
                })
                .collect();
            if deliverable.is_empty() {
                break;
            }
            let pick = deliverable[rng.below(deliverable.len())];
            let causal = build_causal(&changes);
            apply_change(&mut actors[actor_index].view, &changes[pick], &causal)
                .expect("generator receive apply");
            actors[actor_index].observed.insert(pick);
        }

        let op = generate_op(
            &actors[actor_index].view,
            text_id,
            &mut rng,
            config.allow_marks,
            config.use_unicode,
            config.payload_max,
        );

        let observed = actors[actor_index].observed.clone();
        let deps = heads_of(&observed, &ancestor_idx);
        let mut ancestors = BTreeSet::new();
        for &dep in &deps {
            ancestors.insert(dep);
            ancestors.extend(ancestor_idx[dep].iter().copied());
        }
        let sequence = actors[actor_index].next_sequence;
        actors[actor_index].next_sequence += 1;
        let id = OperationId::new(actors[actor_index].actor_id, sequence, 0).expect("valid op id");
        let new_index = changes.len();
        changes.push(Change { id, deps, op });
        ancestor_idx.push(ancestors);

        let causal = build_causal(&changes);
        apply_change(&mut actors[actor_index].view, &changes[new_index], &causal)
            .expect("generator creator apply");
        actors[actor_index].observed.insert(new_index);
    }

    Trace { text_id, changes }
}

// ---------------------------------------------------------------------------
// Scenario builder for the SPEC-005 section 19 hard cases
// ---------------------------------------------------------------------------

struct ScenarioBuilder {
    text_id: TextId,
    changes: Vec<Change>,
    ancestor_idx: Vec<BTreeSet<usize>>,
    next_sequence: BTreeMap<usize, u64>,
}

impl ScenarioBuilder {
    fn new() -> Self {
        Self {
            text_id: TextId::default(),
            changes: Vec::new(),
            ancestor_idx: Vec::new(),
            next_sequence: BTreeMap::new(),
        }
    }

    /// Materializes a view by replaying the given observed change set in a
    /// deterministic topological order (ascending ancestor count, then index).
    fn view_for(&self, observed: &[usize]) -> RTextState {
        let causal = build_causal(&self.changes);
        let mut order = observed.to_vec();
        order.sort_by_key(|&index| (self.ancestor_idx[index].len(), index));
        let mut view = RTextState::new(self.text_id);
        for &index in &order {
            apply_change(&mut view, &self.changes[index], &causal).expect("scenario view apply");
        }
        view
    }

    fn add(
        &mut self,
        actor_index: usize,
        observed: &[usize],
        make: impl FnOnce(&RTextState, TextId) -> GenOp,
    ) -> usize {
        let view = self.view_for(observed);
        let op = make(&view, self.text_id);
        let observed_set: BTreeSet<usize> = observed.iter().copied().collect();
        let deps = heads_of(&observed_set, &self.ancestor_idx);
        let mut ancestors = BTreeSet::new();
        for &dep in &deps {
            ancestors.insert(dep);
            ancestors.extend(self.ancestor_idx[dep].iter().copied());
        }
        let sequence = self.next_sequence.entry(actor_index).or_insert(1);
        let id = OperationId::new(actor_id_for(actor_index), *sequence, 0).expect("valid op id");
        *sequence += 1;
        let index = self.changes.len();
        self.changes.push(Change { id, deps, op });
        self.ancestor_idx.push(ancestors);
        index
    }

    fn into_trace(self) -> Trace {
        Trace {
            text_id: self.text_id,
            changes: self.changes,
        }
    }
}

// ---------------------------------------------------------------------------
// Randomized differential tests
// ---------------------------------------------------------------------------

#[test]
fn randomized_traces_agree_across_all_delivery_permutations() {
    for seed in 0..48u64 {
        let trace = generate_trace(TraceConfig {
            seed,
            num_actors: 2 + (seed % 2) as usize,
            num_changes: 3 + (seed % 4) as usize,
            allow_marks: seed % 3 == 0,
            use_unicode: seed % 2 == 0,
            payload_max: 4,
        });
        assert_models_agree_exhaustive(&trace, &format!("random-exhaustive-seed-{seed}"));
    }
}

#[test]
fn randomized_long_traces_agree_across_sampled_permutations() {
    for seed in 0..24u64 {
        let trace = generate_trace(TraceConfig {
            seed: seed ^ 0x00c0_ffee,
            num_actors: 3 + (seed % 2) as usize,
            num_changes: 10 + (seed % 5) as usize,
            allow_marks: seed % 2 == 0,
            use_unicode: seed % 3 == 0,
            payload_max: 2,
        });
        let orders = trace.sampled_delivery_permutations(24, seed);
        assert_all_model_pairs_agree(&trace, &orders, &format!("random-sampled-seed-{seed}"));
    }
}

// ---------------------------------------------------------------------------
// SPEC-005 section 19 hard cases
// ---------------------------------------------------------------------------

#[test]
fn hard_case_two_concurrent_multiscalar_runs_at_one_gap() {
    let mut builder = ScenarioBuilder::new();
    let base = builder.add(0, &[], |view, text_id| insert_op(view, text_id, 0, "milk"));
    builder.add(1, &[base], |view, text_id| {
        insert_op(view, text_id, view.scalar_len(), " apples")
    });
    builder.add(2, &[base], |view, text_id| {
        insert_op(view, text_id, view.scalar_len(), " oranges")
    });
    assert_models_agree_exhaustive(&builder.into_trace(), "two-concurrent-multiscalar-runs");
}

#[test]
fn hard_case_three_concurrent_runs_in_every_permutation() {
    let mut builder = ScenarioBuilder::new();
    let base = builder.add(0, &[], |view, text_id| insert_op(view, text_id, 0, "milk"));
    builder.add(1, &[base], |view, text_id| {
        insert_op(view, text_id, view.scalar_len(), " A")
    });
    builder.add(2, &[base], |view, text_id| {
        insert_op(view, text_id, view.scalar_len(), " B")
    });
    builder.add(3, &[base], |view, text_id| {
        insert_op(view, text_id, view.scalar_len(), " C")
    });
    assert_models_agree_exhaustive(&builder.into_trace(), "three-concurrent-runs");
}

#[test]
fn hard_case_forward_and_backward_typing() {
    // Forward typing: a single actor appends one scalar at a time.
    let mut forward = ScenarioBuilder::new();
    let mut observed: Vec<usize> = Vec::new();
    for scalar in "forward".chars() {
        let text = scalar.to_string();
        let index = forward.add(0, &observed, move |view, text_id| {
            insert_op(view, text_id, view.scalar_len(), &text)
        });
        observed.push(index);
    }
    assert_models_agree_single_order(&forward.into_trace(), "forward-typing");

    // Backward typing: a single actor prepends one scalar at a time.
    let mut backward = ScenarioBuilder::new();
    let mut observed: Vec<usize> = Vec::new();
    for scalar in "drawkcab".chars() {
        let text = scalar.to_string();
        let index = backward.add(0, &observed, move |view, text_id| {
            insert_op(view, text_id, 0, &text)
        });
        observed.push(index);
    }
    assert_models_agree_single_order(&backward.into_trace(), "backward-typing");
}

#[test]
fn hard_case_insert_concurrent_with_delete_at_left_boundary() {
    let mut builder = ScenarioBuilder::new();
    let base = builder.add(0, &[], |view, text_id| insert_op(view, text_id, 0, "abcd"));
    // Delete "ab" at the left boundary.
    builder.add(1, &[base], |view, text_id| delete_op(view, text_id, 0, 2));
    // Concurrent insert at the same left boundary.
    builder.add(2, &[base], |view, text_id| insert_op(view, text_id, 0, "X"));
    assert_models_agree_exhaustive(&builder.into_trace(), "insert-vs-delete-left-boundary");
}

#[test]
fn hard_case_insert_concurrent_with_delete_inside_selected_range() {
    let mut builder = ScenarioBuilder::new();
    let base = builder.add(0, &[], |view, text_id| {
        insert_op(view, text_id, 0, "abcdef")
    });
    // Delete "bcd".
    builder.add(1, &[base], |view, text_id| delete_op(view, text_id, 1, 4));
    // Concurrent insert inside the deleted range (between b and c).
    builder.add(2, &[base], |view, text_id| insert_op(view, text_id, 2, "X"));
    assert_models_agree_exhaustive(&builder.into_trace(), "insert-inside-deleted-range");
}

#[test]
fn hard_case_duplicate_insert_and_delete_delivery() {
    let mut builder = ScenarioBuilder::new();
    let base = builder.add(0, &[], |view, text_id| insert_op(view, text_id, 0, "abc"));
    let insert = builder.add(1, &[base], |view, text_id| insert_op(view, text_id, 1, "Z"));
    let delete = builder.add(2, &[base, insert], |view, text_id| {
        delete_op(view, text_id, 0, 1)
    });
    let trace = builder.into_trace();
    // Delivery sequences that repeat InsertRun and DeleteAtoms (and the base run)
    // must remain idempotent and converge in both models.
    let orders = vec![
        vec![base, insert, delete],
        vec![base, insert, insert, delete, delete],
        vec![base, base, insert, delete, insert, delete],
    ];
    assert_all_model_pairs_agree(&trace, &orders, "duplicate-delivery");
}

#[test]
fn hard_case_insertion_relative_to_tombstoned_origin() {
    let mut builder = ScenarioBuilder::new();
    let base = builder.add(0, &[], |view, text_id| insert_op(view, text_id, 0, "abc"));
    let delete = builder.add(1, &[base], |view, text_id| delete_op(view, text_id, 1, 2));
    // Capture an anchor whose left origin is the 'b' atom while it is still
    // visible, then insert relative to it after it has been tombstoned.
    let base_view = builder.view_for(&[base]);
    let tombstoned_anchor = base_view
        .anchor_at(2, AnchorAssociation::AfterConcurrent)
        .expect("anchor after b");
    builder.add(2, &[base, delete], move |_view, text_id| {
        GenOp::Insert(
            TextInsertRun::new(
                text_id,
                tombstoned_anchor.left,
                tombstoned_anchor.right,
                "X",
            )
            .expect("non-empty"),
        )
    });
    assert_models_agree_exhaustive(&builder.into_trace(), "insert-relative-to-tombstone");
}

#[test]
fn hard_case_delete_all_then_reinsert_at_zero() {
    // The a930fa2 latent bug class: deleting the whole document and reinserting
    // at position 0 exercises ordering relative to fully tombstoned content.
    let mut sequential = ScenarioBuilder::new();
    let base = sequential.add(0, &[], |view, text_id| insert_op(view, text_id, 0, "abc"));
    let delete = sequential.add(1, &[base], |view, text_id| delete_op(view, text_id, 0, 3));
    sequential.add(2, &[base, delete], |view, text_id| {
        insert_op(view, text_id, 0, "XY")
    });
    assert_models_agree_exhaustive(&sequential.into_trace(), "delete-all-reinsert-sequential");

    // Concurrent variant: two reinserts at position 0 after delete-all, delivered
    // in every order, stress the ordering of reinserted atoms against each other.
    let mut concurrent = ScenarioBuilder::new();
    let base = concurrent.add(0, &[], |view, text_id| insert_op(view, text_id, 0, "abc"));
    let delete = concurrent.add(1, &[base], |view, text_id| delete_op(view, text_id, 0, 3));
    concurrent.add(2, &[base, delete], |view, text_id| {
        insert_op(view, text_id, 0, "X")
    });
    concurrent.add(3, &[base, delete], |view, text_id| {
        insert_op(view, text_id, 0, "Y")
    });
    assert_models_agree_exhaustive(&concurrent.into_trace(), "delete-all-reinsert-concurrent");
}

#[test]
fn hard_case_anchor_association_behavior() {
    // BeforeConcurrent versus AfterConcurrent at a gap with concurrent inserts.
    let mut builder = ScenarioBuilder::new();
    let base = builder.add(0, &[], |view, text_id| insert_op(view, text_id, 0, "ab"));
    builder.add(1, &[base], |view, text_id| {
        // Insert at the gap between a and b using a Before-associated anchor.
        let anchor = view
            .anchor_at(1, AnchorAssociation::BeforeConcurrent)
            .expect("before anchor");
        GenOp::Insert(
            TextInsertRun::new(text_id, anchor.left, anchor.right, "P").expect("non-empty"),
        )
    });
    builder.add(2, &[base], |view, text_id| {
        let anchor = view
            .anchor_at(1, AnchorAssociation::AfterConcurrent)
            .expect("after anchor");
        GenOp::Insert(
            TextInsertRun::new(text_id, anchor.left, anchor.right, "Q").expect("non-empty"),
        )
    });
    assert_models_agree_exhaustive(&builder.into_trace(), "anchor-association");
}

#[test]
fn regression_stale_visible_tail_after_tombstone_anchored_insert() {
    // E0.2b: the independent reference exposed a real RTextState bug. The
    // production model cached a `visible_tail` and trusted it in `anchor_at` for
    // the end gap, but a non-End-anchored insert can still become the new visible
    // tail: when its left origin is the current tail and its right origin is a
    // tombstone that lies after the tail, the new atoms are appended past the
    // cached tail. The cache was only invalidated for End-anchored inserts, so it
    // went stale and `anchor_at(end, Before)` resolved to the wrong index.
    //
    // Construction (two concurrent branches):
    //   c_l   actor0: insert "l" at 0 on empty            (left=START, right=END)
    //   c_y   actor1: insert "Y" at 0 on empty            (left=START, right=END)
    //   c_del actor1: delete "Y"                          (Y becomes a tombstone)
    //   c_u   actor1: insert "U" after "l", right=Y       (right is a tombstone)
    //
    // In the delivery order [c_y, c_del, c_l, c_u], "l" is a clean End-append that
    // sets visible_tail = l, then c_u (right = tombstone Y) appends past l. The
    // pre-fix model left visible_tail = l (stale); the reference always recomputes
    // the order and resolves the end anchor to the full visible length.
    let mut builder = ScenarioBuilder::new();
    let c_l = builder.add(0, &[], |view, text_id| insert_op(view, text_id, 0, "l"));
    let c_y = builder.add(1, &[], |view, text_id| insert_op(view, text_id, 0, "Y"));
    let c_del = builder.add(1, &[c_y], |view, text_id| delete_op(view, text_id, 0, 1));
    let _c_u = builder.add(1, &[c_l, c_y, c_del], |view, text_id| {
        // Authoring view is "l" (Y deleted); the end gap selects left = l and
        // right = the Y tombstone, i.e. a non-END right origin.
        insert_op(view, text_id, view.scalar_len(), "U")
    });
    assert_models_agree_exhaustive(&builder.into_trace(), "stale-visible-tail-tombstone-anchor");
}

#[test]
fn cross_model_stale_anchor_resolution_after_concurrent_edits() {
    // Capture anchors on an EARLY state (base only), then apply concurrent
    // inserts and deletes, and resolve the stale anchors on the FINAL state of
    // both models under every delivery permutation. A stale BeforeConcurrent
    // anchor must stay just after its left atom (before later inserts into the
    // gap), while a stale AfterConcurrent anchor must move past later inserts to
    // sit just before its right atom; deletes of adjacent atoms must not break
    // resolution (tombstones remain in the logical order). The two independent
    // models must agree on every captured anchor.
    let mut builder = ScenarioBuilder::new();
    let base = builder.add(0, &[], |view, text_id| {
        insert_op(view, text_id, 0, "abcdef")
    });

    // Stale anchors captured on the base-only view, both associations, all gaps.
    let base_view = builder.view_for(&[base]);
    let mut stale_anchors: Vec<TextAnchor> = Vec::new();
    for gap in 0..=base_view.scalar_len() {
        for association in [
            AnchorAssociation::BeforeConcurrent,
            AnchorAssociation::AfterConcurrent,
        ] {
            stale_anchors.push(
                base_view
                    .anchor_at(gap, association)
                    .expect("stale anchor on base view"),
            );
        }
    }

    // Concurrent edits that change positions around the captured gaps.
    let insert = builder.add(1, &[base], |view, text_id| {
        insert_op(view, text_id, 3, "XY")
    });
    builder.add(2, &[base], |view, text_id| delete_op(view, text_id, 1, 4));
    builder.add(1, &[base, insert], |view, text_id| {
        insert_op(view, text_id, 0, "Z")
    });

    let trace = builder.into_trace();
    let causal = trace.causal();
    let orders = trace.all_delivery_permutations();
    assert!(!orders.is_empty(), "stale-anchor: no delivery orders");

    for (perm_index, order) in orders.iter().enumerate() {
        let mut production = RTextState::new(trace.text_id);
        let mut reference = ReferenceTextState::new(trace.text_id);
        let mut optimized = <RunCompressedTextState as TraceDriver>::new(trace.text_id);
        for &idx in order {
            apply_change(&mut production, &trace.changes[idx], &causal)
                .expect("stale-anchor: production apply");
            apply_change(&mut reference, &trace.changes[idx], &causal)
                .expect("stale-anchor: reference apply");
            apply_change(&mut optimized, &trace.changes[idx], &causal)
                .expect("stale-anchor: optimized apply");
        }
        for (anchor_index, anchor) in stale_anchors.iter().enumerate() {
            let production_resolved = production.resolve_anchor(anchor);
            let reference_resolved = reference.resolve_anchor(anchor);
            let optimized_resolved = optimized.resolve_anchor_scalar(anchor);
            assert_eq!(
                production_resolved, reference_resolved,
                "stale-anchor perm {perm_index}: resolution mismatch for stale anchor {anchor_index} ({anchor:?})\norder={order:?}"
            );
            assert_eq!(
                optimized_resolved, reference_resolved,
                "stale-anchor perm {perm_index}: optimized resolution mismatch for stale anchor {anchor_index} ({anchor:?})\norder={order:?}"
            );
        }
    }
}

#[test]
fn hard_case_overlapping_mark_and_clear_spans() {
    let mut builder = ScenarioBuilder::new();
    let base = builder.add(0, &[], |view, text_id| {
        insert_op(view, text_id, 0, "abcdef")
    });
    let mark_set = builder.add(1, &[base], |view, text_id| {
        let (start, end) = view
            .anchors_for_mark_range(0, 5, MarkBoundaryMode::Expanding)
            .expect("mark range");
        GenOp::Mark(TextMarkSpan {
            text_id,
            start,
            end,
            key: "core.bold".to_string(),
            value: MarkValue::Set(CanonicalValue::Bool(true)),
            boundary_mode: MarkBoundaryMode::Expanding,
            explicit_start_association: None,
            explicit_end_association: None,
        })
    });
    // Overlapping clear span, concurrent with the set span.
    builder.add(2, &[base, mark_set], |view, text_id| {
        let (start, end) = view
            .anchors_for_mark_range(2, 4, MarkBoundaryMode::Fixed)
            .expect("mark range");
        GenOp::Mark(TextMarkSpan {
            text_id,
            start,
            end,
            key: "core.bold".to_string(),
            value: MarkValue::Clear,
            boundary_mode: MarkBoundaryMode::Fixed,
            explicit_start_association: None,
            explicit_end_association: None,
        })
    });
    assert_models_agree_exhaustive(&builder.into_trace(), "overlapping-mark-and-clear");
}

#[test]
fn optimized_segment_index_invariants_hold_across_randomized_traces() {
    // E2: after EVERY applied change, the optimized model's segment index must
    // agree with the independently recomputed FugueMax order and keep all of
    // its structural invariants (cached subtree counts, split/coalesce
    // maximality, atom-to-segment map bijection, deletion-flag agreement with
    // the per-run deletion state). The final state must also agree with the
    // independent reference oracle on the full observable fingerprint.
    for seed in 0..24u64 {
        let trace = generate_trace(TraceConfig {
            seed: seed ^ 0x05e6_3e27,
            num_actors: 2 + (seed % 3) as usize,
            num_changes: 6 + (seed % 5) as usize,
            allow_marks: seed % 2 == 0,
            use_unicode: seed % 2 == 1,
            payload_max: 3,
        });
        let causal = trace.causal();
        let orders = trace.sampled_delivery_permutations(8, seed);
        let label = format!("segment-invariants-seed-{seed}");
        for (perm_index, order) in orders.iter().enumerate() {
            let mut optimized = <RunCompressedTextState as TraceDriver>::new(trace.text_id);
            let mut reference = <ReferenceTextState as TraceDriver>::new(trace.text_id);
            for &idx in order {
                apply_change(&mut optimized, &trace.changes[idx], &causal)
                    .expect("segment-invariants: optimized apply");
                apply_change(&mut reference, &trace.changes[idx], &causal)
                    .expect("segment-invariants: reference apply");
                optimized.validate_segment_index();
            }
            assert!(
                fingerprint_of(&optimized, &causal, &label, perm_index)
                    == fingerprint_of(&reference, &causal, &label, perm_index),
                "{label} perm {perm_index}: optimized/reference fingerprint mismatch\norder={order:?}"
            );
        }
    }
}

#[test]
fn optimized_local_editing_maintains_segment_index_without_rebuilds() {
    // E2: single-actor local editing must never fall back to a full segment
    // index rebuild. The scenario covers: a multi-scalar seed run, an interval
    // delete inside it (deletion-boundary splits), an insert into the middle
    // of an existing segment (edit-boundary split via a left-side head),
    // forward typing after the new run, backward typing at the front, a
    // delete spanning several runs, and a delete adjacent to existing
    // tombstones (coalescing). Every step is invariant-checked, the rebuild
    // counter must stay at zero, and the result must match the independent
    // reference model.
    fn push(
        builder: &mut ScenarioBuilder,
        observed: &mut Vec<usize>,
        make: impl FnOnce(&RTextState, TextId) -> GenOp,
    ) {
        let index = builder.add(0, observed, make);
        observed.push(index);
    }

    let mut builder = ScenarioBuilder::new();
    let mut observed: Vec<usize> = Vec::new();

    // Seed run "hello world" as ONE multi-scalar run.
    push(&mut builder, &mut observed, |view, text_id| {
        insert_op(view, text_id, 0, "hello world")
    });
    // Delete "llo" inside the run: splits at deletion boundaries.
    push(&mut builder, &mut observed, |view, text_id| {
        delete_op(view, text_id, 2, 5)
    });
    // Insert into the middle of the surviving segment ("he world", gap 3):
    // the head parent is a mid-segment atom, forcing an edit-boundary split.
    push(&mut builder, &mut observed, |view, text_id| {
        insert_op(view, text_id, 3, "XYZ")
    });
    // Forward typing right after the new run.
    for scalar in ["a", "b"] {
        push(&mut builder, &mut observed, move |view, text_id| {
            let gap = view
                .visible_text()
                .chars()
                .position(|c| c == 'Z')
                .expect("Z visible")
                + 1;
            insert_op(view, text_id, gap, scalar)
        });
    }
    // Backward typing at the front.
    for scalar in ["c", "d"] {
        push(&mut builder, &mut observed, move |view, text_id| {
            insert_op(view, text_id, 0, scalar)
        });
    }
    // Delete a range spanning several runs.
    push(&mut builder, &mut observed, |view, text_id| {
        delete_op(view, text_id, 1, 5)
    });
    // Delete adjacent to the freshly tombstoned range to force coalescing.
    push(&mut builder, &mut observed, |view, text_id| {
        delete_op(view, text_id, 1, 2)
    });

    let trace = builder.into_trace();
    let causal = trace.causal();
    let mut optimized = <RunCompressedTextState as TraceDriver>::new(trace.text_id);
    let mut reference = <ReferenceTextState as TraceDriver>::new(trace.text_id);
    for change in &trace.changes {
        apply_change(&mut optimized, change, &causal).expect("local-editing: optimized apply");
        apply_change(&mut reference, change, &causal).expect("local-editing: reference apply");
        optimized.validate_segment_index();
    }
    // Duplicate redelivery of an insert and a delete must stay idempotent and
    // must not disturb the maintained index either.
    apply_change(&mut optimized, &trace.changes[0], &causal)
        .expect("local-editing: duplicate insert redelivery");
    apply_change(&mut optimized, &trace.changes[1], &causal)
        .expect("local-editing: duplicate delete redelivery");
    optimized.validate_segment_index();

    assert_eq!(
        optimized.segment_index_rebuilds(),
        0,
        "local editing must maintain the segment index incrementally"
    );
    let label = "local-editing-no-rebuilds";
    assert!(
        fingerprint_of(&optimized, &causal, label, 0)
            == fingerprint_of(&reference, &causal, label, 0),
        "{label}: optimized/reference fingerprint mismatch"
    );
}

#[test]
fn optimized_canonical_round_trip_and_cross_model_decode() {
    // E1: after randomized causal histories, the optimized model must decode
    // its own canonical CBOR back to the same observable fingerprint, and the
    // optimized and reference models must decode EACH OTHER'S canonical values
    // into agreeing states. Fingerprints (not structural equality) are compared
    // because decode rebuilds marks in canonical byte order while live states
    // keep application order.
    for seed in 0..16u64 {
        let trace = generate_trace(TraceConfig {
            seed: seed ^ 0x0dd_b17e5,
            num_actors: 2 + (seed % 2) as usize,
            num_changes: 6 + (seed % 4) as usize,
            allow_marks: true,
            use_unicode: seed % 2 == 0,
            payload_max: 3,
        });
        let causal = trace.causal();
        let order = trace.random_topological_order(&mut SplitMix64::new(seed));
        assert!(
            trace.is_causal_order(&order),
            "round-trip seed {seed}: generated order is not causal"
        );
        let mut optimized = <RunCompressedTextState as TraceDriver>::new(trace.text_id);
        let mut reference = <ReferenceTextState as TraceDriver>::new(trace.text_id);
        for &idx in &order {
            apply_change(&mut optimized, &trace.changes[idx], &causal)
                .expect("round-trip: optimized apply");
            apply_change(&mut reference, &trace.changes[idx], &causal)
                .expect("round-trip: reference apply");
        }
        let label = format!("round-trip-seed-{seed}");
        let live_fp = fingerprint_of(&optimized, &causal, &label, 0);

        // Self round-trip of the optimized model.
        let decoded =
            RunCompressedTextState::from_canonical_cbor(optimized.canonical_cbor().unwrap())
                .unwrap_or_else(|error| panic!("{label}: optimized self-decode failed: {error:?}"));
        assert!(
            fingerprint_of(&decoded, &causal, &label, 1) == live_fp,
            "{label}: optimized round-trip fingerprint mismatch"
        );

        // Cross-model decode in both directions.
        let optimized_from_reference =
            RunCompressedTextState::from_canonical_cbor(reference.canonical_cbor().unwrap())
                .unwrap_or_else(|error| {
                    panic!("{label}: optimized decode of reference cbor failed: {error:?}")
                });
        assert!(
            fingerprint_of(&optimized_from_reference, &causal, &label, 2) == live_fp,
            "{label}: optimized decode of reference canonical value diverged"
        );
        let reference_from_optimized =
            ReferenceTextState::from_canonical_cbor(optimized.canonical_cbor().unwrap())
                .unwrap_or_else(|error| {
                    panic!("{label}: reference decode of optimized cbor failed: {error:?}")
                });
        assert!(
            fingerprint_of(&reference_from_optimized, &causal, &label, 3) == live_fp,
            "{label}: reference decode of optimized canonical value diverged"
        );
    }
}

#[test]
fn optimized_rejects_mid_scalar_width_offsets_with_invalid_range() {
    // E2 review finding 3: a UTF-8/UTF-16 offset that lands inside a scalar
    // must be rejected with InvalidRange by the optimized model directly.
    // Document "é😀a": 'é' is 2 UTF-8 bytes / 1 UTF-16 unit and '😀' is
    // 4 UTF-8 bytes / one UTF-16 surrogate pair, so the document STARTS with
    // a multi-byte scalar.
    let mut builder = ScenarioBuilder::new();
    builder.add(0, &[], |view, text_id| insert_op(view, text_id, 0, "é😀a"));
    let trace = builder.into_trace();
    let causal = trace.causal();
    let mut optimized = <RunCompressedTextState as TraceDriver>::new(trace.text_id);
    for change in &trace.changes {
        apply_change(&mut optimized, change, &causal).expect("mid-scalar: apply");
    }
    assert_eq!(optimized.visible_text(), "é😀a");
    // UTF-8 offset 1 lands inside the leading 'é'.
    assert_eq!(
        optimized.scalar_index_from_utf8_offset(1),
        Err(CollabError::InvalidRange)
    );
    // UTF-8 offsets 3..6 land inside '😀'.
    for offset in [3usize, 4, 5] {
        assert_eq!(
            optimized.scalar_index_from_utf8_offset(offset),
            Err(CollabError::InvalidRange),
            "UTF-8 offset {offset} must land inside the emoji scalar"
        );
    }
    // UTF-16 offset 2 splits the '😀' surrogate pair.
    assert_eq!(
        optimized.scalar_index_from_utf16_offset(2),
        Err(CollabError::InvalidRange)
    );
    // Scalar boundaries still convert on both units.
    assert_eq!(optimized.scalar_index_from_utf8_offset(0), Ok(0));
    assert_eq!(optimized.scalar_index_from_utf8_offset(2), Ok(1));
    assert_eq!(optimized.scalar_index_from_utf8_offset(6), Ok(2));
    assert_eq!(optimized.scalar_index_from_utf8_offset(7), Ok(3));
    assert_eq!(optimized.scalar_index_from_utf16_offset(1), Ok(1));
    assert_eq!(optimized.scalar_index_from_utf16_offset(3), Ok(2));
    assert_eq!(optimized.scalar_index_from_utf16_offset(4), Ok(3));
    // Past-the-end offsets reject as out of range.
    assert_eq!(
        optimized.scalar_index_from_utf8_offset(8),
        Err(CollabError::InvalidRange)
    );
    assert_eq!(
        optimized.scalar_index_from_utf16_offset(5),
        Err(CollabError::InvalidRange)
    );
}

// ---------------------------------------------------------------------------
// E4: snapshot decode-and-continue plus compaction-redirect groundwork
// ---------------------------------------------------------------------------

/// Causal context standing in for a snapshot-backed prepare version in the
/// direct E4 redirect tests: everything already admitted (or compacted) is
/// causally prior to every new operation.
struct PermissiveCausal;

impl CausalContext for PermissiveCausal {
    fn operation_happens_before(&self, _candidate: OperationId, _current: OperationId) -> bool {
        true
    }
}

#[test]
fn snapshot_decode_supports_continued_editing_and_anchoring_across_models() {
    // E4 round-trip strengthening (SPEC-005 section 19 case 12: snapshot
    // round-trip preserves atom ids, ordering, and anchor resolution).
    // Mid-history, every model encodes its canonical CBOR and decodes it back
    // — including the optimized model decoding the REFERENCE model's
    // canonical value — then the decoded states CONTINUE applying the rest of
    // the trace and resolving anchors captured before the round-trip. Live
    // and decoded states must agree on every apply outcome, every captured
    // anchor (right after decode and again after the continued edits), and
    // the full final fingerprint, with segment-index invariants validated
    // after decode and after every continued change.
    for seed in 0..12u64 {
        let trace = generate_trace(TraceConfig {
            seed: seed ^ 0x00e4_5eed,
            num_actors: 2 + (seed % 2) as usize,
            num_changes: 8 + (seed % 4) as usize,
            allow_marks: true,
            use_unicode: seed % 2 == 0,
            payload_max: 3,
        });
        let causal = trace.causal();
        let order = trace.random_topological_order(&mut SplitMix64::new(seed ^ 0xe4));
        assert!(
            trace.is_causal_order(&order),
            "decode-continue seed {seed}: generated order is not causal"
        );
        let split = order.len() / 2;
        let label = format!("decode-continue-seed-{seed}");

        let mut production = <RTextState as TraceDriver>::new(trace.text_id);
        let mut reference = <ReferenceTextState as TraceDriver>::new(trace.text_id);
        let mut optimized = <RunCompressedTextState as TraceDriver>::new(trace.text_id);
        for &idx in &order[..split] {
            apply_change(&mut production, &trace.changes[idx], &causal)
                .expect("decode-continue: production prefix apply");
            apply_change(&mut reference, &trace.changes[idx], &causal)
                .expect("decode-continue: reference prefix apply");
            apply_change(&mut optimized, &trace.changes[idx], &causal)
                .expect("decode-continue: optimized prefix apply");
        }

        // Anchors captured BEFORE the round-trip, on every gap and both
        // associations of the prefix state.
        let mut captured: Vec<TextAnchor> = Vec::new();
        for gap in 0..=TraceDriver::visible_atoms(&production).len() {
            for association in [
                AnchorAssociation::BeforeConcurrent,
                AnchorAssociation::AfterConcurrent,
            ] {
                captured.push(
                    production
                        .anchor_at(gap, association)
                        .expect("decode-continue: captured anchor"),
                );
            }
        }

        // Decode each model from canonical CBOR, plus the cross decode.
        let mut decoded_production = RTextState::from_canonical_cbor(
            production
                .canonical_cbor()
                .expect("decode-continue: production cbor"),
        )
        .expect("decode-continue: production decode");
        let mut decoded_reference = ReferenceTextState::from_canonical_cbor(
            reference
                .canonical_cbor()
                .expect("decode-continue: reference cbor"),
        )
        .expect("decode-continue: reference decode");
        let mut decoded_optimized = RunCompressedTextState::from_canonical_cbor(
            optimized
                .canonical_cbor()
                .expect("decode-continue: optimized cbor"),
        )
        .expect("decode-continue: optimized decode");
        let mut cross_decoded = RunCompressedTextState::from_canonical_cbor(
            reference
                .canonical_cbor()
                .expect("decode-continue: reference cbor for cross decode"),
        )
        .expect("decode-continue: optimized decode of reference cbor");
        decoded_optimized.validate_segment_index();
        cross_decoded.validate_segment_index();

        // Captured anchors resolve identically on live and decoded states.
        for (anchor_index, anchor) in captured.iter().enumerate() {
            let expected = TraceDriver::resolve_anchor(&reference, anchor);
            for (name, resolved) in [
                (
                    "production",
                    TraceDriver::resolve_anchor(&production, anchor),
                ),
                ("optimized", TraceDriver::resolve_anchor(&optimized, anchor)),
                (
                    "decoded-production",
                    TraceDriver::resolve_anchor(&decoded_production, anchor),
                ),
                (
                    "decoded-reference",
                    TraceDriver::resolve_anchor(&decoded_reference, anchor),
                ),
                (
                    "decoded-optimized",
                    TraceDriver::resolve_anchor(&decoded_optimized, anchor),
                ),
                (
                    "cross-decoded",
                    TraceDriver::resolve_anchor(&cross_decoded, anchor),
                ),
            ] {
                assert_eq!(
                    resolved, expected,
                    "{label}: anchor {anchor_index} diverges on {name} after decode"
                );
            }
        }

        // Continue editing on live AND decoded states alike.
        for &idx in &order[split..] {
            let change = &trace.changes[idx];
            let expected = apply_change(&mut reference, change, &causal);
            for (name, outcome) in [
                ("production", apply_change(&mut production, change, &causal)),
                ("optimized", apply_change(&mut optimized, change, &causal)),
                (
                    "decoded-production",
                    apply_change(&mut decoded_production, change, &causal),
                ),
                (
                    "decoded-reference",
                    apply_change(&mut decoded_reference, change, &causal),
                ),
                (
                    "decoded-optimized",
                    apply_change(&mut decoded_optimized, change, &causal),
                ),
                (
                    "cross-decoded",
                    apply_change(&mut cross_decoded, change, &causal),
                ),
            ] {
                assert_eq!(
                    outcome, expected,
                    "{label}: apply outcome for change {idx} diverges on {name} after decode"
                );
            }
            expected.unwrap_or_else(|error| {
                panic!("{label}: reference rejected continued change {idx}: {error:?}")
            });
            optimized.validate_segment_index();
            decoded_optimized.validate_segment_index();
            cross_decoded.validate_segment_index();
        }

        // Full final-fingerprint equality across every live and decoded state.
        let baseline = fingerprint_of(&reference, &causal, &label, 0);
        assert!(
            fingerprint_of(&production, &causal, &label, 1) == baseline,
            "{label}: production fingerprint diverged after continued edits"
        );
        assert!(
            fingerprint_of(&optimized, &causal, &label, 2) == baseline,
            "{label}: optimized fingerprint diverged after continued edits"
        );
        assert!(
            fingerprint_of(&decoded_production, &causal, &label, 3) == baseline,
            "{label}: decoded production fingerprint diverged after continued edits"
        );
        assert!(
            fingerprint_of(&decoded_reference, &causal, &label, 4) == baseline,
            "{label}: decoded reference fingerprint diverged after continued edits"
        );
        assert!(
            fingerprint_of(&decoded_optimized, &causal, &label, 5) == baseline,
            "{label}: decoded optimized fingerprint diverged after continued edits"
        );
        assert!(
            fingerprint_of(&cross_decoded, &causal, &label, 6) == baseline,
            "{label}: cross-decoded fingerprint diverged after continued edits"
        );

        // The captured (now stale) anchors still agree everywhere after the
        // continued edits.
        for (anchor_index, anchor) in captured.iter().enumerate() {
            let expected = TraceDriver::resolve_anchor(&reference, anchor);
            for (name, resolved) in [
                (
                    "production",
                    TraceDriver::resolve_anchor(&production, anchor),
                ),
                ("optimized", TraceDriver::resolve_anchor(&optimized, anchor)),
                (
                    "decoded-production",
                    TraceDriver::resolve_anchor(&decoded_production, anchor),
                ),
                (
                    "decoded-reference",
                    TraceDriver::resolve_anchor(&decoded_reference, anchor),
                ),
                (
                    "decoded-optimized",
                    TraceDriver::resolve_anchor(&decoded_optimized, anchor),
                ),
                (
                    "cross-decoded",
                    TraceDriver::resolve_anchor(&cross_decoded, anchor),
                ),
            ] {
                assert_eq!(
                    resolved, expected,
                    "{label}: stale anchor {anchor_index} diverges on {name} after continued edits"
                );
            }
        }
    }
}

#[test]
fn optimized_redirected_anchors_and_marks_resolve_to_surviving_boundaries() {
    // E4 redirect consumption (SPEC-005 section 11.1; SPEC-011 "Anchor
    // redirects"): anchors whose endpoints reference atoms purged by
    // compaction resolve through the redirect table to their surviving
    // boundaries — observably identical to the equivalent anchors built on
    // the survivors — including chained redirects, sentinel targets,
    // tombstoned survivors, and mark projection over redirected span
    // endpoints. Dangling references (no redirect) stay InvalidAnchor, and
    // the install-time rules reject unsound tables.
    let text_id = TextId::default();
    let causal = PermissiveCausal;
    let run_a = OperationId::new(actor_id_for(0), 1, 0).expect("valid op id");
    let mut optimized = RunCompressedTextState::new(text_id);
    optimized
        .apply_insert_run(
            run_a,
            &TextInsertRun::new(text_id, AtomRef::Start, AtomRef::End, "abcdef")
                .expect("non-empty"),
            &causal,
        )
        .expect("seed insert");
    assert_eq!(optimized.visible_text(), "abcdef");

    // A purged run P conceptually sat between 'b' (a#1) and 'c' (a#2); its two
    // atoms redirect to those surviving boundaries.
    let purged = OperationId::new(actor_id_for(7), 1, 0).expect("valid op id");
    let survivor_left = AtomRef::Atom(AtomId::new(run_a, 1));
    let survivor_right = AtomRef::Atom(AtomId::new(run_a, 2));
    for offset in 0..2u32 {
        optimized
            .install_compaction_redirect(AtomId::new(purged, offset), survivor_left, survivor_right)
            .expect("install redirect");
    }
    optimized.validate_segment_index();

    // Redirected endpoints resolve exactly like the equivalent anchors on the
    // surviving atoms: BeforeConcurrent consumes the LEFT endpoint through
    // `as_left`, AfterConcurrent the RIGHT endpoint through `as_right`.
    let redirected = |association| TextAnchor {
        text_id,
        left: AtomRef::Atom(AtomId::new(purged, 0)),
        right: AtomRef::Atom(AtomId::new(purged, 1)),
        association,
    };
    let equivalent = |association| TextAnchor {
        text_id,
        left: survivor_left,
        right: survivor_right,
        association,
    };
    for association in [
        AnchorAssociation::BeforeConcurrent,
        AnchorAssociation::AfterConcurrent,
    ] {
        assert_eq!(
            optimized.resolve_anchor_scalar(&redirected(association)),
            optimized.resolve_anchor_scalar(&equivalent(association)),
            "redirected anchor must match its surviving-boundary equivalent"
        );
    }
    assert_eq!(
        optimized.resolve_anchor_scalar(&redirected(AnchorAssociation::BeforeConcurrent)),
        Ok(2),
        "after 'b'"
    );
    assert_eq!(
        optimized.resolve_anchor_scalar(&redirected(AnchorAssociation::AfterConcurrent)),
        Ok(2),
        "before 'c'"
    );

    // Chained redirects: a second purged run redirects INTO the first purged
    // run; resolution follows each side's chain to the survivors.
    let purged_chain = OperationId::new(actor_id_for(8), 1, 0).expect("valid op id");
    optimized
        .install_compaction_redirect(
            AtomId::new(purged_chain, 0),
            AtomRef::Atom(AtomId::new(purged, 1)),
            AtomRef::Atom(AtomId::new(purged, 0)),
        )
        .expect("install chained redirect");
    optimized.validate_segment_index();
    let chained_atom = AtomRef::Atom(AtomId::new(purged_chain, 0));
    assert_eq!(
        optimized.resolve_anchor_scalar(&TextAnchor {
            text_id,
            left: chained_atom,
            right: AtomRef::End,
            association: AnchorAssociation::BeforeConcurrent,
        }),
        Ok(2),
        "chained as_left resolves through the intermediate purged atom"
    );
    assert_eq!(
        optimized.resolve_anchor_scalar(&TextAnchor {
            text_id,
            left: AtomRef::Start,
            right: chained_atom,
            association: AnchorAssociation::AfterConcurrent,
        }),
        Ok(2),
        "chained as_right resolves through the intermediate purged atom"
    );

    // Sentinel targets: a purged run whose whole neighborhood is gone
    // redirects to START / END.
    let purged_edges = OperationId::new(actor_id_for(9), 1, 0).expect("valid op id");
    optimized
        .install_compaction_redirect(AtomId::new(purged_edges, 0), AtomRef::Start, AtomRef::End)
        .expect("install sentinel redirect");
    optimized.validate_segment_index();
    let edge_atom = AtomRef::Atom(AtomId::new(purged_edges, 0));
    assert_eq!(
        optimized.resolve_anchor_scalar(&TextAnchor {
            text_id,
            left: edge_atom,
            right: AtomRef::End,
            association: AnchorAssociation::BeforeConcurrent,
        }),
        Ok(0)
    );
    assert_eq!(
        optimized.resolve_anchor_scalar(&TextAnchor {
            text_id,
            left: AtomRef::Start,
            right: edge_atom,
            association: AnchorAssociation::AfterConcurrent,
        }),
        Ok(6)
    );

    // A dangling reference (purged past the retention promise, no redirect)
    // stays InvalidAnchor on both endpoint uses.
    let dangling = AtomRef::Atom(AtomId::new(
        OperationId::new(actor_id_for(10), 1, 0).expect("valid op id"),
        0,
    ));
    assert_eq!(
        optimized.resolve_anchor_scalar(&TextAnchor {
            text_id,
            left: dangling,
            right: AtomRef::End,
            association: AnchorAssociation::BeforeConcurrent,
        }),
        Err(CollabError::InvalidAnchor)
    );
    assert_eq!(
        optimized.resolve_anchor_scalar(&TextAnchor {
            text_id,
            left: AtomRef::Start,
            right: dangling,
            association: AnchorAssociation::AfterConcurrent,
        }),
        Err(CollabError::InvalidAnchor)
    );

    // Marks whose span endpoints reference purged atoms are accepted and
    // project through redirected resolution.
    let mark_op = OperationId::new(actor_id_for(2), 1, 0).expect("valid op id");
    let mark_end = optimized
        .anchor_at(5, AnchorAssociation::BeforeConcurrent)
        .expect("live end anchor");
    optimized
        .apply_mark_span(
            mark_op,
            TextMarkSpan {
                text_id,
                start: redirected(AnchorAssociation::BeforeConcurrent),
                end: mark_end,
                key: MARK_KEY.to_string(),
                value: MarkValue::Set(CanonicalValue::Bool(true)),
                boundary_mode: MarkBoundaryMode::Fixed,
                explicit_start_association: None,
                explicit_end_association: None,
            },
            &causal,
        )
        .expect("mark span over a redirected endpoint");
    assert_eq!(
        optimized.projected_mark_ranges(MARK_KEY, &causal),
        vec![(2, 5, CanonicalValue::Bool(true))]
    );

    // Tombstoning a surviving redirect target keeps resolution equivalent:
    // tombstones remain in the logical order (SPEC-005 section 11).
    let delete_op = OperationId::new(actor_id_for(0), 2, 0).expect("valid op id");
    optimized
        .apply_delete_atoms(
            delete_op,
            &TextDeleteAtoms {
                text_id,
                intervals: vec![AtomInterval {
                    run_id: run_a,
                    start_scalar: 1,
                    scalar_count: 1,
                }],
            },
            &causal,
        )
        .expect("delete 'b'");
    optimized.validate_segment_index();
    assert_eq!(optimized.visible_text(), "acdef");
    for association in [
        AnchorAssociation::BeforeConcurrent,
        AnchorAssociation::AfterConcurrent,
    ] {
        assert_eq!(
            optimized.resolve_anchor_scalar(&redirected(association)),
            optimized.resolve_anchor_scalar(&equivalent(association)),
            "redirected anchor must match its equivalent over a tombstoned survivor"
        );
    }
    assert_eq!(
        optimized.resolve_anchor_scalar(&redirected(AnchorAssociation::BeforeConcurrent)),
        Ok(1)
    );
    assert_eq!(
        optimized.projected_mark_ranges(MARK_KEY, &causal),
        vec![(1, 4, CanonicalValue::Bool(true))]
    );

    // Install-time rejection rules.
    assert!(
        matches!(
            optimized.install_compaction_redirect(
                AtomId::new(run_a, 0),
                survivor_left,
                survivor_right
            ),
            Err(CollabError::Structural(_))
        ),
        "a live atom must not be a redirect source"
    );
    assert!(
        matches!(
            optimized.install_compaction_redirect(
                AtomId::new(purged, 0),
                survivor_left,
                survivor_right
            ),
            Err(CollabError::Structural(_))
        ),
        "a duplicate redirect source must be rejected"
    );
    let fresh = OperationId::new(actor_id_for(11), 1, 0).expect("valid op id");
    assert!(
        matches!(
            optimized.install_compaction_redirect(
                AtomId::new(fresh, 0),
                AtomRef::End,
                AtomRef::End
            ),
            Err(CollabError::Structural(_))
        ),
        "as_left must not be END"
    );
    assert!(
        matches!(
            optimized.install_compaction_redirect(
                AtomId::new(fresh, 0),
                AtomRef::Start,
                AtomRef::Start
            ),
            Err(CollabError::Structural(_))
        ),
        "as_right must not be START"
    );
    let unresolved = AtomRef::Atom(AtomId::new(
        OperationId::new(actor_id_for(12), 1, 0).expect("valid op id"),
        0,
    ));
    assert_eq!(
        optimized.install_compaction_redirect(AtomId::new(fresh, 0), unresolved, AtomRef::End),
        Err(CollabError::UnknownAtom),
        "a target chain must already resolve, which also makes cycles unrepresentable"
    );
    optimized.validate_segment_index();
}

#[test]
fn optimized_edits_resolve_redirected_origins_and_skip_compacted_runs() {
    // E4 redirect consumption on the WRITE paths: an insert whose origins
    // were purged by compaction places relative to the surviving boundaries
    // (through the known-correct rebuild), a delete whose interval is fully
    // covered by redirects is an idempotent no-op, partially covered or
    // unknown intervals still reject, and redelivery of a compacted run id
    // does not resurrect purged content. Canonical bytes keep the ORIGINAL
    // origins; because redirect metadata is not serialized yet (the SPEC-011
    // producer ships post-E5), such a state deliberately does not decode.
    let text_id = TextId::default();
    let causal = PermissiveCausal;
    let run_a = OperationId::new(actor_id_for(0), 1, 0).expect("valid op id");
    let mut optimized = RunCompressedTextState::new(text_id);
    optimized
        .apply_insert_run(
            run_a,
            &TextInsertRun::new(text_id, AtomRef::Start, AtomRef::End, "abc").expect("non-empty"),
            &causal,
        )
        .expect("seed insert");

    // Purged run P sat between 'b' (a#1) and 'c' (a#2).
    let purged = OperationId::new(actor_id_for(7), 1, 0).expect("valid op id");
    for offset in 0..2u32 {
        optimized
            .install_compaction_redirect(
                AtomId::new(purged, offset),
                AtomRef::Atom(AtomId::new(run_a, 1)),
                AtomRef::Atom(AtomId::new(run_a, 2)),
            )
            .expect("install redirect");
    }
    optimized.validate_segment_index();
    assert_eq!(optimized.segment_index_rebuilds(), 0);

    // Insert INTO the purged gap: both origins are purged atoms. The head
    // places against the surviving boundaries, so the run lands between 'b'
    // and 'c'; the redirected-origin path takes the rebuild fallback.
    let insert_op = OperationId::new(actor_id_for(1), 1, 0).expect("valid op id");
    optimized
        .apply_insert_run(
            insert_op,
            &TextInsertRun::new(
                text_id,
                AtomRef::Atom(AtomId::new(purged, 0)),
                AtomRef::Atom(AtomId::new(purged, 1)),
                "XY",
            )
            .expect("non-empty"),
            &causal,
        )
        .expect("insert through redirected origins");
    optimized.validate_segment_index();
    assert_eq!(optimized.visible_text(), "abXYc");
    assert_eq!(
        optimized.segment_index_rebuilds(),
        1,
        "redirected-origin placement takes the known-correct rebuild path"
    );

    // Anchoring keeps working over the redirect-placed run.
    let anchor = optimized
        .anchor_at(3, AnchorAssociation::AfterConcurrent)
        .expect("anchor inside the redirect-placed run");
    assert_eq!(optimized.resolve_anchor_scalar(&anchor), Ok(3));

    // A delete fully covered by redirects is an idempotent no-op: purged
    // atoms are tombstones by definition.
    let delete_compacted = OperationId::new(actor_id_for(1), 2, 0).expect("valid op id");
    optimized
        .apply_delete_atoms(
            delete_compacted,
            &TextDeleteAtoms {
                text_id,
                intervals: vec![AtomInterval {
                    run_id: purged,
                    start_scalar: 0,
                    scalar_count: 2,
                }],
            },
            &causal,
        )
        .expect("delete over a fully compacted interval");
    optimized.validate_segment_index();
    assert_eq!(optimized.visible_text(), "abXYc");

    // A partially covered interval still rejects: atom P#2 was never
    // admitted and never redirected.
    let delete_partial = OperationId::new(actor_id_for(1), 3, 0).expect("valid op id");
    assert_eq!(
        optimized.apply_delete_atoms(
            delete_partial,
            &TextDeleteAtoms {
                text_id,
                intervals: vec![AtomInterval {
                    run_id: purged,
                    start_scalar: 0,
                    scalar_count: 3,
                }],
            },
            &causal,
        ),
        Err(CollabError::UnknownAtom)
    );

    // A completely unknown run still rejects.
    let unknown_run = OperationId::new(actor_id_for(13), 1, 0).expect("valid op id");
    let delete_unknown = OperationId::new(actor_id_for(1), 4, 0).expect("valid op id");
    assert_eq!(
        optimized.apply_delete_atoms(
            delete_unknown,
            &TextDeleteAtoms {
                text_id,
                intervals: vec![AtomInterval {
                    run_id: unknown_run,
                    start_scalar: 0,
                    scalar_count: 1,
                }],
            },
            &causal,
        ),
        Err(CollabError::UnknownAtom)
    );

    // Redelivery of the compacted run itself must not resurrect purged
    // content: idempotent no-op, mirroring duplicate delivery.
    optimized
        .apply_insert_run(
            purged,
            &TextInsertRun::new(text_id, AtomRef::Start, AtomRef::End, "ZZ").expect("non-empty"),
            &causal,
        )
        .expect("redelivery of a compacted run");
    optimized.validate_segment_index();
    assert_eq!(optimized.visible_text(), "abXYc");

    // The stored run record keeps the ORIGINAL purged origins, and redirect
    // metadata is deliberately not serialized yet (it ships with the
    // SPEC-011 snapshot producer), so this state's canonical value does not
    // decode into a redirect-free state.
    let cbor = optimized
        .canonical_cbor()
        .expect("canonical encoding keeps original origins");
    assert!(
        matches!(
            RunCompressedTextState::from_canonical_cbor(cbor),
            Err(CollabError::Structural(_))
        ),
        "decode without redirect metadata must reject purged origins"
    );
}

#[test]
fn unknown_run_delete_with_overflowing_interval_is_unknown_atom_on_all_models() {
    // Error-precedence corner: for a delete interval whose run was never
    // admitted anywhere, the run lookup decides the error BEFORE any interval
    // arithmetic on every model, so an interval whose `start + count`
    // overflows `u32` must report `UnknownAtom` (not `InvalidRange`) on the
    // production, reference, and optimized models alike. `validate_intervals`
    // admits such an interval (it never computes the end), so this input is
    // reachable through the public API.
    let text_id = TextId::default();
    let causal = PermissiveCausal;
    let unknown_run = OperationId::new(actor_id_for(21), 1, 0).expect("valid op id");
    let operation = OperationId::new(actor_id_for(0), 1, 0).expect("valid op id");
    let delete = TextDeleteAtoms {
        text_id,
        intervals: vec![AtomInterval {
            run_id: unknown_run,
            start_scalar: u32::MAX,
            scalar_count: 1,
        }],
    };

    let mut production = RTextState::new(text_id);
    assert_eq!(
        production.apply_delete_atoms(operation, &delete, &causal),
        Err(CollabError::UnknownAtom)
    );
    let mut reference = ReferenceTextState::new(text_id);
    assert_eq!(
        reference.apply_delete_atoms(operation, &delete, &causal),
        Err(CollabError::UnknownAtom)
    );
    let mut optimized = RunCompressedTextState::new(text_id);
    assert_eq!(
        optimized.apply_delete_atoms(operation, &delete, &causal),
        Err(CollabError::UnknownAtom)
    );
    optimized.validate_segment_index();
}

// ---------------------------------------------------------------------------
// E5: inherent consumer surface parity (promotion coverage)
// ---------------------------------------------------------------------------

/// The wire operation carried by a generated change, for driving the models
/// through the inherent `apply_operation` entry point external consumers use.
fn operation_of(change: &Change) -> Operation {
    match &change.op {
        GenOp::Insert(insert) => Operation::TextInsertRun(insert.clone()),
        GenOp::Delete(delete) => Operation::TextDeleteAtoms(delete.clone()),
        GenOp::Mark(span) => Operation::TextMarkSpan(span.clone()),
    }
}

#[test]
fn promoted_inherent_surface_agrees_across_models() {
    // E5: external call sites (collab-runtime, collab-conformance,
    // collab-snapshot) consume the production model through inherent members
    // beyond the `TextState` trait: `apply_operation`,
    // `anchors_for_mark_range`, and `delete_intervals_for_visible_range`.
    // This differential drives randomized causal traces through
    // `apply_operation` on all three models (including operations addressed
    // to a DIFFERENT text id and MergeBarrier, which must be accepted
    // no-ops), asserts per-change outcome equality and final fingerprint
    // equality, then diffs the whole `anchors_for_mark_range` and
    // `delete_intervals_for_visible_range` surfaces: every visible range,
    // every boundary mode, successes and rejections alike.
    let foreign_text_id = TextId::from_bytes([0x77; 16]);
    for seed in 0..16u64 {
        let trace = generate_trace(TraceConfig {
            seed: seed ^ 0x0000_0e55,
            num_actors: 2 + (seed % 2) as usize,
            num_changes: 6 + (seed % 4) as usize,
            allow_marks: seed % 2 == 0,
            use_unicode: seed % 3 == 0,
            payload_max: 3,
        });
        let causal = trace.causal();
        let order = trace.random_topological_order(&mut SplitMix64::new(seed ^ 0xe5));
        assert!(
            trace.is_causal_order(&order),
            "inherent-surface seed {seed}: generated order is not causal"
        );
        let label = format!("inherent-surface-seed-{seed}");

        let mut production = RunCompressedTextState::new(trace.text_id);
        let mut former = RTextState::new(trace.text_id);
        let mut reference = ReferenceTextState::new(trace.text_id);
        for (step, &idx) in order.iter().enumerate() {
            let change = &trace.changes[idx];
            let operation = operation_of(change);
            let expected = reference.apply_operation(change.id, &operation, &causal);
            assert_eq!(
                production.apply_operation(change.id, &operation, &causal),
                expected,
                "{label}: apply_operation outcome diverged on the production model at step {step}"
            );
            assert_eq!(
                former.apply_operation(change.id, &operation, &causal),
                expected,
                "{label}: apply_operation outcome diverged on RTextState at step {step}"
            );
            expected.unwrap_or_else(|error| {
                panic!("{label}: reference rejected change {idx}: {error:?}")
            });
            production.validate_segment_index();

            // Operations addressed to another text object and MergeBarrier
            // are accepted no-ops on every model.
            let foreign = TextInsertRun::new(foreign_text_id, AtomRef::Start, AtomRef::End, "zz")
                .expect("non-empty");
            for no_op in [Operation::TextInsertRun(foreign), Operation::MergeBarrier] {
                assert_eq!(
                    production.apply_operation(change.id, &no_op, &causal),
                    Ok(()),
                    "{label}: foreign/no-op operation rejected by the production model"
                );
                assert_eq!(former.apply_operation(change.id, &no_op, &causal), Ok(()));
                assert_eq!(
                    reference.apply_operation(change.id, &no_op, &causal),
                    Ok(())
                );
            }
            production.validate_segment_index();
        }

        let baseline = fingerprint_of(&reference, &causal, &label, 0);
        assert!(
            fingerprint_of(&production, &causal, &label, 1) == baseline,
            "{label}: production fingerprint diverged after apply_operation trace"
        );
        assert!(
            fingerprint_of(&former, &causal, &label, 2) == baseline,
            "{label}: RTextState fingerprint diverged after apply_operation trace"
        );

        // anchors_for_mark_range: the production model and the independent
        // reference agree STRUCTURALLY (both derive the gap from the complete
        // order per SPEC-005 section 7), and every returned anchor — from all
        // three models — resolves to the same index on all three models.
        // RTextState anchors may differ structurally at the end gap (its
        // visible_tail fast path can pick END where the order-based gap picks
        // a trailing tombstone), which is exactly why resolution equality is
        // the cross-model contract.
        let len = reference.scalar_len();
        for mode in [
            MarkBoundaryMode::Fixed,
            MarkBoundaryMode::Expanding,
            MarkBoundaryMode::Explicit,
        ] {
            for start in 0..=len {
                for end in start..=len {
                    let production_pair = production
                        .anchors_for_mark_range(start, end, mode)
                        .expect("valid range on the production model");
                    let reference_pair = reference
                        .anchors_for_mark_range(start, end, mode)
                        .expect("valid range on the reference model");
                    let former_pair = former
                        .anchors_for_mark_range(start, end, mode)
                        .expect("valid range on RTextState");
                    assert_eq!(
                        production_pair, reference_pair,
                        "{label}: anchors_for_mark_range({start}, {end}, {mode:?}) structure \
                         diverged between production and reference"
                    );
                    for anchor in [
                        &production_pair.0,
                        &production_pair.1,
                        &former_pair.0,
                        &former_pair.1,
                    ] {
                        let expected = reference.resolve_anchor_scalar(anchor);
                        assert_eq!(
                            production.resolve_anchor_scalar(anchor),
                            expected,
                            "{label}: mark-range anchor resolution diverged on production"
                        );
                        assert_eq!(
                            former.resolve_anchor_scalar(anchor),
                            expected,
                            "{label}: mark-range anchor resolution diverged on RTextState"
                        );
                    }
                }
            }
            // Rejections: inverted and out-of-range boundaries.
            for (start, end) in [(len + 1, len + 1), (0, len + 1), (len, len + 2)] {
                let expected = reference.anchors_for_mark_range(start, end, mode);
                assert_eq!(
                    production.anchors_for_mark_range(start, end, mode),
                    expected
                );
                assert_eq!(former.anchors_for_mark_range(start, end, mode), expected);
                assert!(
                    expected.is_err(),
                    "{label}: expected InvalidRange rejection"
                );
            }
            if len > 0 {
                assert_eq!(
                    production.anchors_for_mark_range(len, 0, mode),
                    Err(CollabError::InvalidRange)
                );
            }
        }

        // delete_intervals_for_visible_range: exact interval equality across
        // all three models for every visible range, and identical rejections
        // for empty and out-of-range inputs.
        for start in 0..=len {
            for end in start..=(len + 1) {
                let expected = reference.delete_intervals_for_visible_range(start, end);
                assert_eq!(
                    production.delete_intervals_for_visible_range(start, end),
                    expected,
                    "{label}: delete_intervals_for_visible_range({start}, {end}) diverged \
                     between production and reference"
                );
                assert_eq!(
                    former.delete_intervals_for_visible_range(start, end),
                    expected,
                    "{label}: delete_intervals_for_visible_range({start}, {end}) diverged \
                     between RTextState and reference"
                );
                assert_eq!(expected.is_err(), start >= end || end > len);
            }
        }
    }
}

#[test]
fn compacted_run_redelivery_keeps_live_replica_error_precedence() {
    // E4 review finding 2 (closed in E5): the compacted-run redelivery no-op
    // must not short-circuit ahead of the validation a live replica performs
    // on redelivery of an admitted run: empty payloads, invalid UTF-8, and
    // dangling origins keep their oracle error precedence; only a WELL-FORMED
    // redelivery of a compacted run is the idempotent no-op.
    let text_id = TextId::default();
    let causal = PermissiveCausal;
    let run_a = OperationId::new(actor_id_for(0), 1, 0).expect("valid op id");
    let seed = TextInsertRun::new(text_id, AtomRef::Start, AtomRef::End, "abc").expect("non-empty");

    // Live replicas: run_a is admitted, then redelivered malformed.
    let mut live = RTextState::new(text_id);
    live.apply_insert_run(run_a, &seed, &causal).expect("seed");
    let mut live_reference = ReferenceTextState::new(text_id);
    live_reference
        .apply_insert_run(run_a, &seed, &causal)
        .expect("seed");

    // Compacted replica: run_p was purged before this state admitted it; its
    // atoms redirect to the seed run's survivors.
    let run_p = OperationId::new(actor_id_for(7), 1, 0).expect("valid op id");
    let mut compacted = RunCompressedTextState::new(text_id);
    compacted
        .apply_insert_run(run_a, &seed, &causal)
        .expect("seed");
    for offset in 0..2u32 {
        compacted
            .install_compaction_redirect(
                AtomId::new(run_p, offset),
                AtomRef::Atom(AtomId::new(run_a, 1)),
                AtomRef::Atom(AtomId::new(run_a, 2)),
            )
            .expect("install redirect");
    }
    compacted.validate_segment_index();

    let dangling = AtomRef::Atom(AtomId::new(
        OperationId::new(actor_id_for(9), 1, 0).expect("valid op id"),
        0,
    ));
    let malformed_origin =
        TextInsertRun::new(text_id, dangling, AtomRef::End, "xy").expect("non-empty");
    let empty_payload = TextInsertRun {
        text_id,
        left_origin: AtomRef::Start,
        right_origin: AtomRef::End,
        utf8: Vec::new(),
    };
    let invalid_utf8 = TextInsertRun {
        text_id,
        left_origin: AtomRef::Start,
        right_origin: AtomRef::End,
        utf8: vec![0xFF],
    };

    // The same malformed redeliveries error identically on the live replicas
    // (redelivering admitted run_a) and on the compacted replica
    // (redelivering compacted run_p).
    for (case, insert, expected) in [
        (
            "dangling origin",
            &malformed_origin,
            CollabError::UnknownAtom,
        ),
        ("empty payload", &empty_payload, CollabError::EmptyInsertRun),
        ("invalid utf8", &invalid_utf8, CollabError::InvalidUtf8),
    ] {
        assert_eq!(
            live.apply_insert_run(run_a, insert, &causal),
            Err(expected.clone()),
            "live production replica precedence for {case}"
        );
        assert_eq!(
            live_reference.apply_insert_run(run_a, insert, &causal),
            Err(expected.clone()),
            "live reference replica precedence for {case}"
        );
        assert_eq!(
            compacted.apply_insert_run(run_p, insert, &causal),
            Err(expected),
            "compacted replica precedence for {case}"
        );
    }
    compacted.validate_segment_index();

    // A well-formed redelivery of the compacted run stays an idempotent no-op
    // (origins from compacted history validate through redirect coverage).
    compacted
        .apply_insert_run(
            run_p,
            &TextInsertRun::new(
                text_id,
                AtomRef::Atom(AtomId::new(run_p, 0)),
                AtomRef::End,
                "zz",
            )
            .expect("non-empty"),
            &causal,
        )
        .expect("well-formed compacted redelivery is a no-op");
    assert_eq!(compacted.visible_text(), "abc");
    compacted.validate_segment_index();
}

#[test]
fn install_compaction_redirect_rejects_live_runs_and_non_prefix_sources() {
    // E4 review findings 3 and 4 (closed in E5): a redirect source must never
    // reference a LIVE admitted run — at ANY offset, since an out-of-range
    // offset would flip run_is_compacted() for that live run — and the
    // sources of a genuinely purged run must form a contiguous offset prefix
    // from 0, bounding redirect coverage to the purged run's original scalar
    // range as an enforced structural invariant.
    let text_id = TextId::default();
    let causal = PermissiveCausal;
    let run_a = OperationId::new(actor_id_for(0), 1, 0).expect("valid op id");
    let mut optimized = RunCompressedTextState::new(text_id);
    optimized
        .apply_insert_run(
            run_a,
            &TextInsertRun::new(text_id, AtomRef::Start, AtomRef::End, "abc").expect("non-empty"),
            &causal,
        )
        .expect("seed insert");
    let survivor_left = AtomRef::Atom(AtomId::new(run_a, 0));
    let survivor_right = AtomRef::Atom(AtomId::new(run_a, 1));

    // Finding 4: live-run sources are rejected at every offset, including
    // offsets past the run's scalar count (which are not live atoms).
    for offset in [0u32, 2, 3, 99, u32::MAX] {
        assert!(
            matches!(
                optimized.install_compaction_redirect(
                    AtomId::new(run_a, offset),
                    survivor_left,
                    survivor_right,
                ),
                Err(CollabError::Structural(_))
            ),
            "live-run source at offset {offset} must be rejected"
        );
    }
    assert_eq!(optimized.visible_text(), "abc");

    // Finding 3: purged-run sources must extend a contiguous prefix from 0.
    let purged = OperationId::new(actor_id_for(7), 1, 0).expect("valid op id");
    assert!(
        matches!(
            optimized.install_compaction_redirect(
                AtomId::new(purged, 1),
                survivor_left,
                survivor_right,
            ),
            Err(CollabError::Structural(_))
        ),
        "a first source at offset 1 must be rejected"
    );
    optimized
        .install_compaction_redirect(AtomId::new(purged, 0), survivor_left, survivor_right)
        .expect("prefix start installs");
    assert!(
        matches!(
            optimized.install_compaction_redirect(
                AtomId::new(purged, 2),
                survivor_left,
                survivor_right,
            ),
            Err(CollabError::Structural(_))
        ),
        "a gap in the source prefix must be rejected"
    );
    optimized
        .install_compaction_redirect(AtomId::new(purged, 1), survivor_left, survivor_right)
        .expect("contiguous extension installs");
    optimized
        .install_compaction_redirect(AtomId::new(purged, 2), survivor_left, survivor_right)
        .expect("further contiguous extension installs");
    optimized.validate_segment_index();

    // The enforced prefix is exactly what the delete-coverage check relies
    // on: a fully covered interval no-ops, a partially covered one rejects.
    let delete_covered = OperationId::new(actor_id_for(1), 1, 0).expect("valid op id");
    optimized
        .apply_delete_atoms(
            delete_covered,
            &TextDeleteAtoms {
                text_id,
                intervals: vec![AtomInterval {
                    run_id: purged,
                    start_scalar: 0,
                    scalar_count: 3,
                }],
            },
            &causal,
        )
        .expect("fully covered compacted delete no-ops");
    let delete_past = OperationId::new(actor_id_for(1), 2, 0).expect("valid op id");
    assert_eq!(
        optimized.apply_delete_atoms(
            delete_past,
            &TextDeleteAtoms {
                text_id,
                intervals: vec![AtomInterval {
                    run_id: purged,
                    start_scalar: 0,
                    scalar_count: 4,
                }],
            },
            &causal,
        ),
        Err(CollabError::UnknownAtom)
    );
    optimized.validate_segment_index();
}

#[test]
fn pinned_end_gap_anchor_with_trailing_tombstone_across_decode() {
    // E5 review finding 1 follow-up: a PINNED, fully deterministic (no
    // randomized seeds, one fixed delivery order) cross-model regression for
    // end-gap anchor creation when the complete order ends in a tombstone.
    //
    // SPEC-005 section 11: at anchor creation, `left` and `right` MUST be
    // adjacent in the complete logical order INCLUDING tombstones. At the end
    // gap of a text whose complete order ends with a tombstone, the conforming
    // pair is therefore (left = last visible atom, right = trailing tombstone)
    // and NOT (left = last visible atom, right = END).
    //
    // Trace (three changes, delivered in the fixed order [c_c, c_del, c_ab]):
    //   c_ab  actor0 on empty: insert "ab" (left=START, right=END)
    //   c_c   actor1 on empty: insert "c"  (left=START, right=END), concurrent
    //   c_del actor1 after c_c: delete "c"
    //
    // Both runs target the same (START, END) gap, so FugueMax breaks the tie
    // by ascending run id: actor0's "ab" orders before actor1's "c". The
    // complete order is [a, b, c(tombstone)] — visible text "ab" with exactly
    // one trailing tombstone. The delivery order is chosen to leave
    // RTextState's `visible_tail` cache WARM at the end of the trace: the
    // delete of "c" clears the cache, and "ab" then arrives as a clean
    // empty-document (START, END) append that re-warms it to `b`, while the
    // complete order still ends with the c tombstone behind the cached tail.
    //
    // PINNED DIVERGENCE (bug-for-bug, per the accepted E5 review finding):
    // RTextState's warm-cache `anchor_at` fast path returns the
    // NON-CONFORMING pair (left = cached tail, right = END), skipping the
    // trailing tombstone that sits between them in the complete order. The
    // promoted production model (RunCompressedTextState) and the independent
    // reference both derive the order-based, SPEC-005 section 11-conforming
    // pair (right = the trailing tombstone). RTextState's actual current
    // behavior is asserted exactly so that any future change to it is visible
    // here. Resolution equality across every produced anchor is the
    // cross-model contract and is asserted for all models, live and decoded.
    //
    // DECODE BEHAVIOR (also pinned): `RTextState::from_canonical_cbor`
    // re-warms `visible_tail` via `rebuild_visible_summary`, so a DECODED
    // RTextState takes the same fast path and returns the same non-conforming
    // (tail, END) pair — decode does NOT make RTextState converge
    // structurally with the other two models at this gap. The decoded
    // reference and decoded production models agree on the conforming pair.
    let mut builder = ScenarioBuilder::new();
    let c_ab = builder.add(0, &[], |view, text_id| insert_op(view, text_id, 0, "ab"));
    let c_c = builder.add(1, &[], |view, text_id| insert_op(view, text_id, 0, "c"));
    let c_del = builder.add(1, &[c_c], |view, text_id| delete_op(view, text_id, 0, 1));
    let trace = builder.into_trace();
    let causal = trace.causal();
    let order = [c_c, c_del, c_ab];
    assert!(
        trace.is_causal_order(&order),
        "pinned-end-gap: fixed delivery order must be causal"
    );

    let mut production = <RTextState as TraceDriver>::new(trace.text_id);
    let mut reference = <ReferenceTextState as TraceDriver>::new(trace.text_id);
    let mut optimized = <RunCompressedTextState as TraceDriver>::new(trace.text_id);
    for &idx in &order {
        apply_change(&mut production, &trace.changes[idx], &causal)
            .expect("pinned-end-gap: production apply");
        apply_change(&mut reference, &trace.changes[idx], &causal)
            .expect("pinned-end-gap: reference apply");
        apply_change(&mut optimized, &trace.changes[idx], &causal)
            .expect("pinned-end-gap: optimized apply");
        optimized.validate_segment_index();
    }

    // Ground the scenario: visible "ab", last visible atom is `b`, and the
    // three models agree byte-for-byte, so every decode below starts from the
    // same canonical bytes.
    let tail_atom = AtomId::new(trace.changes[c_ab].id, 1);
    let tombstone_atom = AtomId::new(trace.changes[c_c].id, 0);
    let end_gap = 2usize;
    assert_eq!(production.visible_text(), "ab");
    assert_eq!(reference.visible_text(), "ab");
    assert_eq!(optimized.visible_text(), "ab");
    assert_eq!(production.visible_atoms().last(), Some(&tail_atom));
    let live_bytes = production
        .canonical_bytes()
        .expect("pinned-end-gap: production canonical bytes");
    assert_eq!(
        reference
            .canonical_bytes()
            .expect("pinned-end-gap: reference canonical bytes"),
        live_bytes,
        "pinned-end-gap: reference canonical bytes diverge"
    );
    assert_eq!(
        optimized
            .canonical_bytes()
            .expect("pinned-end-gap: optimized canonical bytes"),
        live_bytes,
        "pinned-end-gap: optimized canonical bytes diverge"
    );

    // Round-trip every model through canonical BYTES (encode then decode).
    let decoded_production = RTextState::from_canonical_cbor(
        collab_codec::decode_canonical(&live_bytes).expect("pinned-end-gap: decode bytes"),
    )
    .expect("pinned-end-gap: production decode");
    let decoded_reference = ReferenceTextState::from_canonical_cbor(
        collab_codec::decode_canonical(&live_bytes).expect("pinned-end-gap: decode bytes"),
    )
    .expect("pinned-end-gap: reference decode");
    let decoded_optimized = RunCompressedTextState::from_canonical_cbor(
        collab_codec::decode_canonical(&live_bytes).expect("pinned-end-gap: decode bytes"),
    )
    .expect("pinned-end-gap: optimized decode");
    decoded_optimized.validate_segment_index();
    assert_eq!(decoded_production.visible_text(), "ab");
    assert_eq!(decoded_reference.visible_text(), "ab");
    assert_eq!(decoded_optimized.visible_text(), "ab");

    let mut produced_anchors: Vec<(&'static str, TextAnchor)> = Vec::new();
    for association in [
        AnchorAssociation::BeforeConcurrent,
        AnchorAssociation::AfterConcurrent,
    ] {
        // The SPEC-005 section 11-conforming adjacent pair at the end gap:
        // right = the trailing tombstone, not END.
        let conforming = TextAnchor {
            text_id: trace.text_id,
            left: AtomRef::Atom(tail_atom),
            right: AtomRef::Atom(tombstone_atom),
            association,
        };
        // RTextState's warm-cache fast-path pair: right = END, skipping the
        // trailing tombstone (the pinned SPEC-005 section 11 violation).
        let warm_fast_path = TextAnchor {
            text_id: trace.text_id,
            left: AtomRef::Atom(tail_atom),
            right: AtomRef::End,
            association,
        };

        // Live states: the production model and the reference return the
        // conforming pair.
        assert_eq!(
            optimized.anchor_at(end_gap, association),
            Ok(conforming),
            "pinned-end-gap: live production (RunCompressedTextState) end-gap anchor ({association:?})"
        );
        assert_eq!(
            reference.anchor_at(end_gap, association),
            Ok(conforming),
            "pinned-end-gap: live reference end-gap anchor ({association:?})"
        );
        // Live RTextState: pinned non-conforming warm-cache behavior.
        assert_eq!(
            production.anchor_at(end_gap, association),
            Ok(warm_fast_path),
            "pinned-end-gap: live RTextState warm-cache end-gap anchor ({association:?}) — \
             if this changed, the pinned fast-path divergence moved"
        );

        // Decoded states: production and reference models still conforming;
        // decoded RTextState is re-warmed by rebuild_visible_summary and
        // stays on the non-conforming fast path (pinned).
        assert_eq!(
            decoded_optimized.anchor_at(end_gap, association),
            Ok(conforming),
            "pinned-end-gap: decoded production (RunCompressedTextState) end-gap anchor ({association:?})"
        );
        assert_eq!(
            decoded_reference.anchor_at(end_gap, association),
            Ok(conforming),
            "pinned-end-gap: decoded reference end-gap anchor ({association:?})"
        );
        assert_eq!(
            decoded_production.anchor_at(end_gap, association),
            Ok(warm_fast_path),
            "pinned-end-gap: decoded RTextState end-gap anchor ({association:?}) — \
             decode re-warms visible_tail, so the pinned fast path persists"
        );

        produced_anchors.push(("conforming", conforming));
        produced_anchors.push(("warm-fast-path", warm_fast_path));
    }

    // Resolution equality is the cross-model contract: EVERY produced anchor
    // (conforming and pinned non-conforming, both associations) resolves to
    // the end gap on all three models, live and decoded.
    for (anchor_name, anchor) in &produced_anchors {
        for (state_name, resolved) in [
            ("live-production", production.resolve_anchor_scalar(anchor)),
            ("live-reference", reference.resolve_anchor_scalar(anchor)),
            ("live-optimized", optimized.resolve_anchor_scalar(anchor)),
            (
                "decoded-production",
                decoded_production.resolve_anchor_scalar(anchor),
            ),
            (
                "decoded-reference",
                decoded_reference.resolve_anchor_scalar(anchor),
            ),
            (
                "decoded-optimized",
                decoded_optimized.resolve_anchor_scalar(anchor),
            ),
        ] {
            assert_eq!(
                resolved,
                Ok(end_gap),
                "pinned-end-gap: {anchor_name} anchor ({:?}) must resolve to the end gap on {state_name}",
                anchor.association
            );
        }
    }
}
