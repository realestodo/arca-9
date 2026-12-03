//! E1 run table / identity layer, the E2 segment index, the E3 anchor and
//! mark machinery, the E4 compaction-redirect groundwork, and the E5 inherent
//! consumer surface of the optimized run-compressed text model.
//!
//! `RunCompressedTextState` is the Slice E PRODUCTION physical model behind
//! the `TextState` trait: since phase E5 it is the text state used by
//! `collab-snapshot`, `collab-runtime`, and `collab-conformance` (via the
//! `ProductionTextState` alias in the crate root). The former production
//! model `RTextState` lives in the dev-only crate `collab-text-oracle` as a
//! differential-harness pair, and `ReferenceTextState` is the independent
//! oracle there.
//!
//! Phase E1 built the identity layer:
//!
//! - an IMMUTABLE run table keyed by `OperationId` (`runs`): one `RunEntry`
//!   per insertion run, holding the wire `RunRecord`, the head atom's FugueMax
//!   side fixed at admission, the decoded scalar payload, and UTF-8/UTF-16
//!   prefix arrays computed once at admission. Run entries are never mutated
//!   after admission (SPEC-005 section 9: a committed run is immutable);
//!   deletions and marks live in separate structures.
//! - origin-child indexes (`head_children`): run HEAD atoms indexed by
//!   `(parent gap, side)` for FugueMax sibling ordering. Non-head atoms of a
//!   run form an implicit right-child chain (`parent = previous atom`), so
//!   they need no index entry; the chain successor is derived arithmetically
//!   from the run table.
//! - the per-run deletion identity layer (`run_segments`): per run, a
//!   coalesced list of `RunSegment` spans partitioned by deletion state. The
//!   canonical deletion intervals fall out of the deleted spans directly, so
//!   canonical bytes never depend on the derived index below.
//!
//! Phase E2 adds the GLOBAL segment index (`segments`): a balanced tree
//! (arena-backed treap with deterministic priorities and parent pointers) of
//! visible AND tombstoned segments laid out in complete FugueMax order. Every
//! node caches subtree counts — total atoms (tombstones included), visible
//! atoms (equivalently visible Unicode scalars, one scalar per atom), visible
//! UTF-8 bytes, and visible UTF-16 code units — and an atom-to-segment map
//! (`(run_id, start_scalar) -> node`) locates any atom's segment by range
//! lookup. The index is maintained INCREMENTALLY:
//!
//! - an insert whose head gap slot is uncontended (no other indexed head child
//!   at the same `(parent, side)` slot) is spliced next to its parent's
//!   segment in `O(log segments)`, splitting that segment only when the edit
//!   lands inside it;
//! - an insert whose head gap slot is contended (RM4.7 T4, audit CO6) is placed
//!   among its siblings by the SPEC-005 section 8 rule and spliced next to the
//!   neighbouring sibling's subtree, with no rebuild and no walk over the
//!   document: `place_contended_run`;
//! - deletions split segments only at deletion-interval boundaries, flip the
//!   covered segments, update the cached counts along the tree path, and
//!   coalesce adjacent same-run, offset-contiguous, same-state segments;
//! - `scalar_len` and the visible UTF-8/UTF-16 totals are O(1) root reads,
//!   and scalar <-> UTF-8/UTF-16 index conversions descend the subtree caches
//!   plus a binary search of the run prefix arrays instead of materializing
//!   `visible_text`.
//!
//! Phase E3 runs anchors and mark projection over the segment index (SPEC-005
//! section 17: visible index <-> anchor in `O(log n)`):
//!
//! - `anchor_at` descends the cached visible counts to the gap's left atom and
//!   takes the same-segment next scalar or the tree successor's head as the
//!   right origin: `O(log segments)`, no order materialization;
//! - `resolve_anchor_scalar` locates the anchor atom's segment through the
//!   atom-to-segment map and accumulates the visible prefix while climbing to
//!   the root: `O(log segments)` per anchor, tombstoned endpoints included;
//! - `projected_mark_ranges` resolves each span boundary in `O(log segments)`
//!   and sweeps the boundaries with an active-span map ordered by operation
//!   id, so projection costs `O(spans * (log segments + log spans))` plus the
//!   winner selection of ADR-0024 decision 4 at each boundary (causal
//!   maximality over the active spans), and never walks the visible scalars.
//!
//! Phase E4 completes the identity-layer coalescing and lays the compaction
//! groundwork (SPEC-005 section 11.1, SPEC-011 "Anchor redirects"):
//!
//! - the per-run canonical deletion lists (`run_segments`) are maintained
//!   INCREMENTALLY: a deletion interval splices into the coalesced span list
//!   in `O(log spans + touched spans)` (plus the backing vector's tail move)
//!   instead of the earlier `O(run scalars)` rebuild, and span maximality
//!   holds by construction;
//! - a redirect table (`redirects`) maps atom boundaries purged by future
//!   compaction to equivalent surviving boundaries, one target per use side
//!   (`as_left` for LEFT anchor/origin endpoints, `as_right` for RIGHT ones).
//!   Every atom-reference read path resolves purged references through
//!   bounded redirect chains: anchor resolution (and therefore mark
//!   projection), insert-origin existence, side computation and placement,
//!   and deletion targeting. The stored run records always keep the ORIGINAL
//!   origins and canonical bytes never contain redirects: the canonical
//!   contract (ADR-0010) is frozen and compaction that would alter canonical
//!   bytes is out of scope by definition. The redirect PRODUCER is the
//!   SPEC-011 snapshot/compaction pipeline (post-E5);
//!   `install_compaction_redirect` is its seam.
//!
//! What deliberately stays linear after E5 (recorded for closeout Phase 5):
//!
//! - inserts whose origins resolve through redirects (a cold post-compaction
//!   path) take a full index rebuild, as does the canonical decode. The rebuild
//!   places every run one by one with the routines of the live path (RM4.7
//!   review fix, X1), so a rebuilt index is the order of a live replica by
//!   construction;
//! - `visible_text` / `visible_atoms` remain `O(document)` materializations of
//!   an inherently linear-sized result.
//!
//! Canonical bytes route through the shared golden-shielded encoder/decoder
//! (`encode_canonical_text` / `decode_canonical_text`), so the canonical
//! contract (ADR-0010) is byte-identical to the production `RTextState` and
//! the independent `ReferenceTextState`.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::num::NonZeroU32;

use smallvec::{smallvec, SmallVec};

use collab_codec::{encode, CanonicalFragment, CborValue};
use collab_types::inline_catalog::{InlineKind, INLINE_UTF8};
use collab_types::mark_catalog::validate_mark;
use collab_types::{
    AnchorAssociation, AtomId, AtomInterval, AtomRef, CanonicalValue, CollabError, IndexUnit,
    MarkBoundaryMode, MarkValue, Operation, OperationId, Result, TextAnchor, TextDeleteAtoms,
    TextId, TextInsertInline, TextInsertRun, TextMarkSpan,
};

use super::{
    decode_canonical_text, encode_canonical_text, validate_intervals, CanonicalTextRun,
    CausalContext, InlineAtomView, InlineRecord, MarkRecord, RunRecord, Side, TextState,
};

#[cfg(test)]
mod contended_placement_tests;

#[cfg(test)]
mod rebuild_order_tests;

#[cfg(test)]
mod origin_order_tests;

/// The independent reference order of the insertion tree (RM4.7 review fix, X1): a pairwise
/// comparator written from SPEC-005 sections 6 and 8 that reads no index. Compiled for this crate's
/// tests and for the tests of the crates that enable the `reference-order` feature, never for a
/// normal or a release build.
#[cfg(any(test, feature = "reference-order"))]
mod spec_order;

/// Counts one occurrence of a contended-placement event in the test probe (RM4.7 T4). Release and
/// non-test builds expand to nothing, so the probe has no cost, no field, and no effect on the
/// state's `Clone`, equality, or canonical bytes.
#[cfg(test)]
macro_rules! probe {
    ($field:ident) => {
        PLACEMENT_PROBE.with(|probe| {
            let mut value = probe.get();
            value.$field += 1;
            probe.set(value);
        })
    };
}

#[cfg(not(test))]
macro_rules! probe {
    ($field:ident) => {{}};
}

/// Test probe of the contended placement (RM4.7 T4): how many sibling comparisons and descent steps
/// the placement took, and which branches the placements covered. A thread-local, so parallel tests
/// do not mix their counts.
#[cfg(test)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct PlacementProbe {
    /// One per sibling comparison and one per descent step (the operation count of the spec).
    steps: u64,
    contended: u64,
    left_side: u64,
    right_side: u64,
    at_start: u64,
    at_end: u64,
    /// Contended placements whose slot holds no other child (a sentinel with the opposite slot
    /// occupied).
    sole_child: u64,
    before_next: u64,
    after_previous: u64,
    first_atom_moves: u64,
    last_atom_moves: u64,
    /// Sibling comparisons whose two right origins differ (a rank was computed).
    different_origin_comparisons: u64,
    splits: u64,
}

#[cfg(test)]
impl PlacementProbe {
    const ZERO: PlacementProbe = PlacementProbe {
        steps: 0,
        contended: 0,
        left_side: 0,
        right_side: 0,
        at_start: 0,
        at_end: 0,
        sole_child: 0,
        before_next: 0,
        after_previous: 0,
        first_atom_moves: 0,
        last_atom_moves: 0,
        different_origin_comparisons: 0,
        splits: 0,
    };
}

#[cfg(test)]
thread_local! {
    static PLACEMENT_PROBE: std::cell::Cell<PlacementProbe> =
        const { std::cell::Cell::new(PlacementProbe::ZERO) };
}

/// The probe counts of this thread since the last reset.
#[cfg(test)]
fn placement_probe() -> PlacementProbe {
    PLACEMENT_PROBE.with(|probe| probe.get())
}

/// Resets the probe of this thread.
#[cfg(test)]
fn reset_placement_probe() {
    PLACEMENT_PROBE.with(|probe| probe.set(PlacementProbe::ZERO));
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct RunWidths {
    scalar_count: u32,
    utf8_len: usize,
    utf16_len: usize,
}

/// Precomputed scalar-to-UTF-8 and scalar-to-UTF-16 prefix sums for a run
/// containing at least one non-ASCII scalar (`scalar_count + 1` entries each).
/// Boxed inside `RunIndex::Unicode` so pure-ASCII runs carry only an 8-byte
/// pointer niche inline and allocate zero prefix tables.
#[derive(Debug, Clone, PartialEq, Eq)]
struct UnicodePrefixTables {
    utf8_prefix: Vec<u32>,
    utf16_prefix: Vec<u32>,
}

/// Scalar-width index of a [`RunEntry`].
#[derive(Debug, Clone, PartialEq, Eq)]
enum RunIndex {
    /// Every scalar in the run is 7-bit ASCII (1 UTF-8 byte, 1 UTF-16 code
    /// unit): scalar index, UTF-8 byte offset, and UTF-16 code-unit offset are
    /// identical, avoiding prefix-table allocations and binary searches.
    Ascii,
    /// Run contains at least one non-ASCII scalar: prefix sums give O(1)
    /// segment width subtraction and O(log run_len) offset conversion.
    Unicode(Box<UnicodePrefixTables>),
}

/// One admitted insertion run. Immutable after admission: deletion state lives
/// in `RunCompressedTextState::run_segments` and marks in `marks`, never here.
#[derive(Debug, Clone, PartialEq, Eq)]
struct RunEntry {
    run_id: OperationId,
    left_origin: AtomRef,
    right_origin: AtomRef,
    /// Validated UTF-8 payload stored as `Box<str>` so `scalars_utf8` slices
    /// directly in 100% safe Rust without re-running `std::str::from_utf8`.
    utf8: Box<str>,
    scalar_count: u32,
    /// FugueMax side of the run's head atom, fixed at admission (ADR-0010:
    /// it depends on the concurrent state at insertion time and cannot be
    /// re-derived from the origins alone).
    head_side: Side,
    index: RunIndex,
}

impl RunEntry {
    fn new(
        run_id: OperationId,
        left_origin: AtomRef,
        right_origin: AtomRef,
        utf8: Box<str>,
        head_side: Side,
    ) -> Self {
        let (scalar_count, index) = if utf8.is_ascii() {
            (utf8.len() as u32, RunIndex::Ascii)
        } else {
            // A run is capped at `RuntimeConfig::max_insert_run_bytes` (256 KiB),
            // so every cumulative width fits `u32`; document-wide totals stay `usize`.
            let estimated_scalars = (utf8.len() / 2).max(4) + 1;
            let mut utf8_prefix = Vec::with_capacity(estimated_scalars);
            let mut utf16_prefix = Vec::with_capacity(estimated_scalars);
            let mut utf8_acc = 0u32;
            let mut utf16_acc = 0u32;
            utf8_prefix.push(0);
            utf16_prefix.push(0);
            for scalar in utf8.chars() {
                utf8_acc += scalar.len_utf8() as u32;
                utf16_acc += scalar.len_utf16() as u32;
                utf8_prefix.push(utf8_acc);
                utf16_prefix.push(utf16_acc);
            }
            let scalar_count = (utf8_prefix.len() - 1) as u32;
            (
                scalar_count,
                RunIndex::Unicode(Box::new(UnicodePrefixTables {
                    utf8_prefix,
                    utf16_prefix,
                })),
            )
        };
        Self {
            run_id,
            left_origin,
            right_origin,
            utf8,
            scalar_count,
            head_side,
            index,
        }
    }

    fn to_run_record(&self) -> RunRecord {
        RunRecord {
            run_id: self.run_id,
            left_origin: self.left_origin,
            right_origin: self.right_origin,
            utf8: self.utf8.as_bytes().to_vec(),
            scalar_count: self.scalar_count,
        }
    }

    /// Parent of the head atom, derived from the stored head side exactly as
    /// `apply_insert_run` placement defines it.
    fn head_parent(&self) -> AtomRef {
        match self.head_side {
            Side::Left => self.right_origin,
            Side::Right => self.left_origin,
        }
    }

    /// UTF-8 byte offset of scalar `scalar` within this run.
    #[inline]
    fn utf8_offset(&self, scalar: u32) -> usize {
        debug_assert!(scalar <= self.scalar_count);
        match &self.index {
            RunIndex::Ascii => scalar as usize,
            RunIndex::Unicode(tables) => tables.utf8_prefix[scalar as usize] as usize,
        }
    }

    /// UTF-16 code-unit offset of scalar `scalar` within this run.
    #[inline]
    fn utf16_offset(&self, scalar: u32) -> usize {
        debug_assert!(scalar <= self.scalar_count);
        match &self.index {
            RunIndex::Ascii => scalar as usize,
            RunIndex::Unicode(tables) => tables.utf16_prefix[scalar as usize] as usize,
        }
    }

    /// UTF-8 byte width of scalars `start..end` of this run.
    #[inline]
    fn utf8_between(&self, start: u32, end: u32) -> usize {
        debug_assert!(start <= end && end <= self.scalar_count);
        self.utf8_offset(end) - self.utf8_offset(start)
    }

    /// UTF-16 code-unit width of scalars `start..end` of this run.
    #[inline]
    fn utf16_between(&self, start: u32, end: u32) -> usize {
        debug_assert!(start <= end && end <= self.scalar_count);
        self.utf16_offset(end) - self.utf16_offset(start)
    }

    /// Scalar offset within `start_scalar..=end_scalar` matching `remaining`
    /// width units from `start_scalar`, or `CollabError::InvalidRange` when
    /// `remaining` exceeds the segment width or falls mid-scalar / mid-surrogate.
    fn scalar_within_segment(
        &self,
        start_scalar: u32,
        end_scalar: u32,
        remaining: usize,
        unit: WidthUnit,
    ) -> Result<usize> {
        debug_assert!(start_scalar <= end_scalar && end_scalar <= self.scalar_count);
        match &self.index {
            RunIndex::Ascii => {
                if remaining <= (end_scalar - start_scalar) as usize {
                    Ok(remaining)
                } else {
                    Err(CollabError::InvalidRange)
                }
            }
            RunIndex::Unicode(tables) => {
                let prefix: &[u32] = match unit {
                    WidthUnit::Utf8 => &tables.utf8_prefix,
                    WidthUnit::Utf16 => &tables.utf16_prefix,
                };
                let window = &prefix[start_scalar as usize..=end_scalar as usize];
                let target = (window[0] as usize)
                    .checked_add(remaining)
                    .ok_or(CollabError::InvalidRange)?;
                let within = window.partition_point(|&width| (width as usize) < target);
                if within < window.len() && window[within] as usize == target {
                    Ok(within)
                } else {
                    Err(CollabError::InvalidRange)
                }
            }
        }
    }

    #[cfg(test)]
    fn scalar_from_utf8(&self, byte_offset: usize) -> Option<u32> {
        self.scalar_within_segment(0, self.scalar_count, byte_offset, WidthUnit::Utf8)
            .ok()
            .map(|scalar| scalar as u32)
    }

    #[cfg(test)]
    fn scalar_from_utf16(&self, utf16_offset: usize) -> Option<u32> {
        self.scalar_within_segment(0, self.scalar_count, utf16_offset, WidthUnit::Utf16)
            .ok()
            .map(|scalar| scalar as u32)
    }

    #[cfg(test)]
    fn is_ascii_fast_path(&self) -> bool {
        matches!(self.index, RunIndex::Ascii)
    }

    /// The UTF-8 payload of scalars `start..end`, sliced directly from the
    /// validated `Box<str>` at admission-time scalar boundaries without
    /// re-running `std::str::from_utf8`.
    #[inline]
    fn scalars_utf8(&self, start: u32, end: u32) -> &str {
        let byte_start = self.utf8_offset(start);
        let byte_end = self.utf8_offset(end);
        &self.utf8[byte_start..byte_end]
    }
}

/// A maximal contiguous span of scalars inside one run sharing a deletion
/// state. The per-run segment lists are the deletion identity layer; canonical
/// deletion intervals are exactly their deleted spans, independent of the
/// derived global segment index.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct RunSegment {
    start_scalar: u32,
    scalar_count: u32,
    deleted: bool,
}

impl RunSegment {
    fn end_scalar(&self) -> u32 {
        self.start_scalar + self.scalar_count
    }
}

/// An atom-boundary compaction redirect (SPEC-005 section 11.1; SPEC-011
/// "Anchor redirects"): the equivalent surviving boundaries of an atom purged
/// from physical storage by compaction. A single substitute atom cannot serve
/// both endpoint uses (when the nearest survivor is visible, the resolved
/// index would be off by one on the other side), so each side carries its own
/// target: `as_left` stands in when the purged atom is used as a LEFT
/// anchor/origin endpoint (the nearest surviving atom at or before it, or
/// START), and `as_right` when it is used as a RIGHT endpoint (the nearest
/// surviving atom at or after it, or END).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct AtomRedirect {
    as_left: AtomRef,
    as_right: AtomRef,
}

/// Cached per-subtree counts of the segment index (SPEC-005 section 9). One
/// atom carries exactly one Unicode scalar, so `visible_atoms` doubles as the
/// visible scalar count.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct SubtreeCounts {
    /// Total atoms in the subtree, tombstones included.
    atoms: usize,
    /// Visible (non-tombstoned) atoms in the subtree.
    visible_atoms: usize,
    /// UTF-8 bytes of the subtree's visible scalars.
    visible_utf8: usize,
    /// UTF-16 code units of the subtree's visible scalars.
    visible_utf16: usize,
}

impl SubtreeCounts {
    fn add(&mut self, other: SubtreeCounts) {
        self.atoms += other.atoms;
        self.visible_atoms += other.visible_atoms;
        self.visible_utf8 += other.visible_utf8;
        self.visible_utf16 += other.visible_utf16;
    }
}

/// Compact arena link: an `Option<usize>` node id packed into 4 bytes through a
/// `NonZeroU32` niche (the stored value is `index + 1`, so `None` is the zero
/// bit pattern). The arena never holds more than `u32::MAX` nodes, so every
/// index round-trips. Purely derived tree topology: excluded from `SegmentNode`
/// equality (it has none) and never encoded into canonical bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct Link(Option<NonZeroU32>);

impl Link {
    const NONE: Link = Link(None);

    /// Encodes an arena index as a link (`index + 1`).
    #[inline]
    fn some(index: usize) -> Link {
        Link(Some(
            NonZeroU32::new(index as u32 + 1).expect("arena index + 1 is non-zero"),
        ))
    }

    /// Decodes the link back to an arena index, if any.
    #[inline]
    fn get(self) -> Option<usize> {
        self.0.map(|value| (value.get() - 1) as usize)
    }

    #[inline]
    fn is_none(self) -> bool {
        self.0.is_none()
    }
}

impl From<Option<usize>> for Link {
    #[inline]
    fn from(value: Option<usize>) -> Self {
        match value {
            Some(index) => Link::some(index),
            None => Link::NONE,
        }
    }
}

/// One segment of the global index: a maximal contiguous span of one run's
/// scalars that is contiguous in the complete FugueMax order and shares a
/// deletion state, plus its treap links and cached subtree counts.
#[derive(Debug, Clone)]
#[cfg_attr(test, derive(PartialEq))]
struct SegmentNode {
    run_id: OperationId,
    start_scalar: u32,
    scalar_count: u32,
    deleted: bool,
    /// Full UTF-8 byte width of this segment's scalars (independent of the
    /// deletion flag; the visible contribution zeroes out when deleted).
    utf8_len: usize,
    /// Full UTF-16 code-unit width of this segment's scalars.
    utf16_len: usize,
    priority: u64,
    parent: Link,
    left: Link,
    right: Link,
    /// Cached counts of the whole subtree rooted at this node.
    counts: SubtreeCounts,
}

impl SegmentNode {
    fn end_scalar(&self) -> u32 {
        self.start_scalar + self.scalar_count
    }

    fn own_counts(&self) -> SubtreeCounts {
        SubtreeCounts {
            atoms: self.scalar_count as usize,
            visible_atoms: if self.deleted {
                0
            } else {
                self.scalar_count as usize
            },
            visible_utf8: if self.deleted { 0 } else { self.utf8_len },
            visible_utf16: if self.deleted { 0 } else { self.utf16_len },
        }
    }
}

/// The E2 global segment index: an arena-backed treap whose in-order traversal
/// is the complete FugueMax order of all segments (visible and tombstoned).
/// Priorities come from a deterministic SplitMix64 stream, so the structure is
/// reproducible for a given operation sequence; the tree shape is derived
/// state and is excluded from state equality and canonical bytes.
#[derive(Debug, Clone)]
#[cfg_attr(test, derive(PartialEq))]
struct SegmentTree {
    nodes: Vec<SegmentNode>,
    free: Vec<usize>,
    root: Option<usize>,
    priority_state: u64,
    /// Atom-to-segment lookup: `(run_id, segment start offset) -> node id`.
    /// The segment containing `(run, offset)` is the entry with the greatest
    /// start `<= offset` whose span covers `offset`.
    run_index: BTreeMap<(OperationId, u32), usize>,
}

impl SegmentTree {
    fn new() -> Self {
        Self {
            nodes: Vec::new(),
            free: Vec::new(),
            root: None,
            priority_state: 0x5e6e_571d_ea5e_ed01,
            run_index: BTreeMap::new(),
        }
    }

    fn node(&self, id: usize) -> &SegmentNode {
        &self.nodes[id]
    }

    fn counts(&self) -> SubtreeCounts {
        self.root
            .map(|root| self.nodes[root].counts)
            .unwrap_or_default()
    }

    fn subtree_counts(&self, id: Link) -> SubtreeCounts {
        id.get().map(|id| self.nodes[id].counts).unwrap_or_default()
    }

    fn next_priority(&mut self) -> u64 {
        self.priority_state = self.priority_state.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut mixed = self.priority_state;
        mixed = (mixed ^ (mixed >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        mixed ^ (mixed >> 31)
    }

    fn allocate(
        &mut self,
        run_id: OperationId,
        start_scalar: u32,
        scalar_count: u32,
        deleted: bool,
        utf8_len: usize,
        utf16_len: usize,
    ) -> usize {
        let priority = self.next_priority();
        let mut node = SegmentNode {
            run_id,
            start_scalar,
            scalar_count,
            deleted,
            utf8_len,
            utf16_len,
            priority,
            parent: Link::NONE,
            left: Link::NONE,
            right: Link::NONE,
            counts: SubtreeCounts::default(),
        };
        node.counts = node.own_counts();
        let id = if let Some(id) = self.free.pop() {
            self.nodes[id] = node;
            id
        } else {
            self.nodes.push(node);
            self.nodes.len() - 1
        };
        let previous = self.run_index.insert((run_id, start_scalar), id);
        debug_assert!(previous.is_none(), "duplicate segment start in run index");
        id
    }

    fn release(&mut self, id: usize) {
        let key = (self.nodes[id].run_id, self.nodes[id].start_scalar);
        let removed = self.run_index.remove(&key);
        debug_assert_eq!(removed, Some(id), "run index out of sync on release");
        self.nodes[id].parent = Link::NONE;
        self.nodes[id].left = Link::NONE;
        self.nodes[id].right = Link::NONE;
        self.free.push(id);
    }

    fn recompute_counts(&mut self, id: usize) {
        let mut counts = self.nodes[id].own_counts();
        counts.add(self.subtree_counts(self.nodes[id].left));
        counts.add(self.subtree_counts(self.nodes[id].right));
        self.nodes[id].counts = counts;
    }

    /// Recomputes cached counts from `id` up to the root.
    fn update_to_root(&mut self, mut id: usize) {
        loop {
            self.recompute_counts(id);
            match self.nodes[id].parent.get() {
                Some(parent) => id = parent,
                None => break,
            }
        }
    }

    /// Rotates `id` above its parent, preserving in-order sequence and
    /// refreshing the two participants' cached counts.
    fn rotate_up(&mut self, id: usize) {
        let parent = self.nodes[id]
            .parent
            .get()
            .expect("rotated node has a parent");
        let grandparent = self.nodes[parent].parent;
        if self.nodes[parent].left == Link::some(id) {
            let moved = self.nodes[id].right;
            self.nodes[parent].left = moved;
            if let Some(moved) = moved.get() {
                self.nodes[moved].parent = Link::some(parent);
            }
            self.nodes[id].right = Link::some(parent);
        } else {
            let moved = self.nodes[id].left;
            self.nodes[parent].right = moved;
            if let Some(moved) = moved.get() {
                self.nodes[moved].parent = Link::some(parent);
            }
            self.nodes[id].left = Link::some(parent);
        }
        self.nodes[parent].parent = Link::some(id);
        self.nodes[id].parent = grandparent;
        match grandparent.get() {
            None => self.root = Some(id),
            Some(grandparent) => {
                if self.nodes[grandparent].left == Link::some(parent) {
                    self.nodes[grandparent].left = Link::some(id);
                } else {
                    self.nodes[grandparent].right = Link::some(id);
                }
            }
        }
        self.recompute_counts(parent);
        self.recompute_counts(id);
    }

    /// Restores the treap heap property after attaching `id` as a leaf, then
    /// refreshes cached counts along the path to the root.
    fn bubble_up(&mut self, id: usize) {
        while let Some(parent) = self.nodes[id].parent.get() {
            if self.nodes[parent].priority < self.nodes[id].priority {
                self.rotate_up(id);
            } else {
                break;
            }
        }
        self.update_to_root(id);
    }

    fn attach(&mut self, id: usize, parent: Option<usize>, as_left: bool) {
        self.nodes[id].parent = parent.into();
        match parent {
            None => {
                debug_assert!(self.root.is_none(), "attach to occupied root");
                self.root = Some(id);
            }
            Some(parent) => {
                if as_left {
                    debug_assert!(self.nodes[parent].left.is_none(), "attach to occupied slot");
                    self.nodes[parent].left = Link::some(id);
                } else {
                    debug_assert!(
                        self.nodes[parent].right.is_none(),
                        "attach to occupied slot"
                    );
                    self.nodes[parent].right = Link::some(id);
                }
            }
        }
        self.bubble_up(id);
    }

    fn leftmost(&self, mut id: usize) -> usize {
        while let Some(left) = self.nodes[id].left.get() {
            id = left;
        }
        id
    }

    fn rightmost(&self, mut id: usize) -> usize {
        while let Some(right) = self.nodes[id].right.get() {
            id = right;
        }
        id
    }

    /// Inserts `id` immediately after `anchor` in the in-order sequence.
    fn insert_after(&mut self, anchor: usize, id: usize) {
        match self.nodes[anchor].right.get() {
            None => self.attach(id, Some(anchor), false),
            Some(right) => {
                let successor = self.leftmost(right);
                self.attach(id, Some(successor), true);
            }
        }
    }

    /// Inserts `id` immediately before `anchor` in the in-order sequence.
    fn insert_before(&mut self, anchor: usize, id: usize) {
        match self.nodes[anchor].left.get() {
            None => self.attach(id, Some(anchor), true),
            Some(left) => {
                let predecessor = self.rightmost(left);
                self.attach(id, Some(predecessor), false);
            }
        }
    }

    fn insert_leftmost(&mut self, id: usize) {
        match self.root {
            None => self.attach(id, None, false),
            Some(root) => {
                let leftmost = self.leftmost(root);
                self.attach(id, Some(leftmost), true);
            }
        }
    }

    fn insert_rightmost(&mut self, id: usize) {
        match self.root {
            None => self.attach(id, None, false),
            Some(root) => {
                let rightmost = self.rightmost(root);
                self.attach(id, Some(rightmost), false);
            }
        }
    }

    fn predecessor(&self, id: usize) -> Option<usize> {
        if let Some(left) = self.nodes[id].left.get() {
            return Some(self.rightmost(left));
        }
        let mut current = id;
        while let Some(parent) = self.nodes[current].parent.get() {
            if self.nodes[parent].right == Link::some(current) {
                return Some(parent);
            }
            current = parent;
        }
        None
    }

    /// In-order successor of `id`, or `None` when `id` is the last segment.
    /// `O(log segments)` expected (one descent or one climb).
    fn successor(&self, id: usize) -> Option<usize> {
        if let Some(right) = self.nodes[id].right.get() {
            return Some(self.leftmost(right));
        }
        let mut current = id;
        while let Some(parent) = self.nodes[current].parent.get() {
            if self.nodes[parent].left == Link::some(current) {
                return Some(parent);
            }
            current = parent;
        }
        None
    }

    /// Removes `id` from the tree by rotating it to a leaf, then releases it.
    fn detach(&mut self, id: usize) {
        loop {
            let child = match (self.nodes[id].left.get(), self.nodes[id].right.get()) {
                (None, None) => break,
                (Some(child), None) | (None, Some(child)) => child,
                (Some(left), Some(right)) => {
                    if self.nodes[left].priority >= self.nodes[right].priority {
                        left
                    } else {
                        right
                    }
                }
            };
            self.rotate_up(child);
        }
        match self.nodes[id].parent.get() {
            None => self.root = None,
            Some(parent) => {
                if self.nodes[parent].left == Link::some(id) {
                    self.nodes[parent].left = Link::NONE;
                } else {
                    self.nodes[parent].right = Link::NONE;
                }
                self.update_to_root(parent);
            }
        }
        self.release(id);
    }

    /// Splits `id` at the relative scalar offset `at` (`0 < at < count`). The
    /// original node keeps the left piece; the returned node holds the right
    /// piece and is inserted immediately after it. `left_utf8` / `left_utf16`
    /// are the widths of the left piece (from the run's prefix arrays).
    fn split(&mut self, id: usize, at: u32, left_utf8: usize, left_utf16: usize) -> usize {
        debug_assert!(at > 0 && at < self.nodes[id].scalar_count, "split boundary");
        let run_id = self.nodes[id].run_id;
        let start_scalar = self.nodes[id].start_scalar;
        let scalar_count = self.nodes[id].scalar_count;
        let deleted = self.nodes[id].deleted;
        let right_utf8 = self.nodes[id].utf8_len - left_utf8;
        let right_utf16 = self.nodes[id].utf16_len - left_utf16;
        self.nodes[id].scalar_count = at;
        self.nodes[id].utf8_len = left_utf8;
        self.nodes[id].utf16_len = left_utf16;
        self.update_to_root(id);
        let right = self.allocate(
            run_id,
            start_scalar + at,
            scalar_count - at,
            deleted,
            right_utf8,
            right_utf16,
        );
        self.insert_after(id, right);
        right
    }

    fn set_deleted(&mut self, id: usize, deleted: bool) {
        self.nodes[id].deleted = deleted;
        self.update_to_root(id);
    }

    /// Merges `id` into its in-order predecessor when both cover contiguous
    /// scalars of the same run with the same deletion state. Returns the
    /// surviving node.
    fn try_coalesce_with_prev(&mut self, id: usize) -> usize {
        let Some(prev) = self.predecessor(id) else {
            return id;
        };
        let mergeable = {
            let a = &self.nodes[prev];
            let b = &self.nodes[id];
            a.run_id == b.run_id && a.deleted == b.deleted && a.end_scalar() == b.start_scalar
        };
        if !mergeable {
            return id;
        }
        let (count, utf8_len, utf16_len) = {
            let b = &self.nodes[id];
            (b.scalar_count, b.utf8_len, b.utf16_len)
        };
        self.nodes[prev].scalar_count += count;
        self.nodes[prev].utf8_len += utf8_len;
        self.nodes[prev].utf16_len += utf16_len;
        self.detach(id);
        self.update_to_root(prev);
        prev
    }

    /// The segment containing atom `(run_id, offset)`, if any.
    fn node_containing(&self, run_id: OperationId, offset: u32) -> Option<usize> {
        self.run_index
            .range((run_id, 0)..=(run_id, offset))
            .next_back()
            .map(|(_, &id)| id)
            .filter(|&id| self.nodes[id].end_scalar() > offset)
    }

    /// Streaming in-order (complete FugueMax order) traversal that yields node
    /// ids one at a time. The only heap the walk needs is the descent stack
    /// (bounded by the tree height, `O(log segments)` in expectation for the
    /// treap), so consumers avoid the `O(segments)` intermediate id vector.
    fn iter_in_order(&self) -> InOrderIter<'_> {
        InOrderIter {
            tree: self,
            stack: SmallVec::new(),
            current: self.root,
        }
    }

    /// Node ids in in-order (complete FugueMax order) sequence, materialized.
    /// Retained for the validator, which needs random access, `len`, and
    /// `windows`; hot linear passes use `iter_in_order` instead.
    #[cfg(any(test, feature = "reference-order"))]
    fn in_order(&self) -> Vec<usize> {
        self.iter_in_order().collect()
    }
}

/// In-order iterator over a `SegmentTree` (see `SegmentTree::iter_in_order`).
/// The descent stack lives inline for the common shallow tree and only spills
/// to the heap for tall ones.
struct InOrderIter<'a> {
    tree: &'a SegmentTree,
    stack: SmallVec<[usize; 32]>,
    current: Option<usize>,
}

impl Iterator for InOrderIter<'_> {
    type Item = usize;

    fn next(&mut self) -> Option<usize> {
        while let Some(id) = self.current {
            self.stack.push(id);
            self.current = self.tree.nodes[id].left.get();
        }
        let id = self.stack.pop()?;
        self.current = self.tree.nodes[id].right.get();
        Some(id)
    }
}

/// Optimized run-compressed text model (Slice E): run table, identity layer,
/// the incrementally maintained global segment index, logarithmic anchor
/// resolution / mark projection over it, compaction-redirect groundwork, and
/// the inherent consumer surface (`apply_operation`, `anchors_for_mark_range`,
/// `delete_intervals_for_visible_range`) that external call sites use beyond
/// the `TextState` trait.
/// Implements the full `TextState` behavioral surface with canonical bytes
/// identical to `RTextState` and `ReferenceTextState`. Since phase E5 this is
/// the PRODUCTION text state (see the `ProductionTextState` alias).
#[derive(Debug)]
pub struct RunCompressedTextState {
    text_id: TextId,
    /// Immutable run table keyed by run id (= the InsertRun operation id).
    runs: BTreeMap<OperationId, RunEntry>,
    /// Sum of `scalar_count` across all admitted runs in `runs`. Derived O(1)
    /// counter used to bound `snapshot-text.actors` uvarint index shifts.
    total_scalars: u64,
    /// External mark spans in application order (canonical encoding re-sorts
    /// by encoded bytes).
    marks: Vec<MarkRecord>,
    /// The inline atoms by the OperationId of their run (ADR-0024 decision 1, rule I1). Each key
    /// names a run of `runs` whose payload is exactly U+FFFC and whose scalar count is 1; a run with
    /// that payload and no entry is ordinary text. Deleting an atom keeps its entry (rule I7).
    inlines: BTreeMap<OperationId, InlineRecord>,
    /// Position in `marks` of each span by its OperationId, for the idempotence check of
    /// `apply_mark_span` (ADR-0024 decision 4). Derived state: excluded from equality and from
    /// canonical bytes.
    mark_positions: HashMap<OperationId, usize>,
    /// Origin-child index: run head atoms keyed by `(parent gap, side)`.
    /// Left-side entries are sorted by ascending `OperationId` (SPEC-005 8.1:
    /// head atoms have scalar offset 0, so run-id order is `AtomId` order);
    /// right-side entries are sorted in SPEC-005 8.2 traversal order (later
    /// resolved right origin first, then ascending `AtomId`). Chain atoms are
    /// implicit and never indexed.
    head_children: BTreeMap<(AtomRef, Side), SmallVec<[OperationId; 1]>>,
    /// Per-run coalesced deletion-state segments: the deletion identity layer
    /// and the canonical `deletions` authority. Every admitted run has an
    /// entry covering all its scalars.
    run_segments: BTreeMap<OperationId, SmallVec<[RunSegment; 2]>>,
    /// E2 global segment index over the complete FugueMax order. Derived
    /// state: fully determined by `runs` + `run_segments`, excluded from
    /// equality and canonical bytes.
    segments: SegmentTree,
    /// E4 compaction-redirect groundwork: atom boundaries purged by
    /// compaction mapped to their equivalent surviving boundaries (SPEC-005
    /// section 11.1; SPEC-011). In-memory only: canonical bytes never include
    /// redirects (the canonical contract is frozen), and their persistence
    /// contract ships with the SPEC-011 snapshot producer.
    redirects: BTreeMap<AtomId, AtomRedirect>,
    /// Number of full segment-index rebuilds (inserts through redirected origins
    /// and canonical decodes). Test support for proving that local and remote
    /// edits, contended or not, stay incremental.
    segment_index_rebuilds: u64,
    /// Canonical-bytes cache invalidated by every canonical-content mutation
    /// (insert, delete, mark, compaction redirect). Derived state: excluded
    /// from equality; the state hash reuses it so unchanged texts skip the
    /// CBOR tree build and run-payload clones on every hash. Shared by `Arc`
    /// so every cache hit is a handle clone, never a buffer copy.
    canonical_cache: std::sync::OnceLock<std::sync::Arc<CanonicalFragment>>,
}

#[cfg(feature = "clone-instrumentation")]
thread_local! {
    static TEXT_STATE_CLONES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Clones of text states made since the last reset (RM4.2 item 4). Counts every clone path,
/// because the count sits in the one `Clone` implementation. Test instrumentation only.
#[cfg(feature = "clone-instrumentation")]
pub fn text_state_clones() -> usize {
    TEXT_STATE_CLONES.with(|clones| clones.get())
}

/// Resets the clone counter read by `text_state_clones`.
#[cfg(feature = "clone-instrumentation")]
pub fn reset_text_state_clones() {
    TEXT_STATE_CLONES.with(|clones| clones.set(0));
}

impl Clone for RunCompressedTextState {
    fn clone(&self) -> Self {
        #[cfg(feature = "clone-instrumentation")]
        TEXT_STATE_CLONES.with(|clones| clones.set(clones.get() + 1));
        Self {
            text_id: self.text_id,
            runs: self.runs.clone(),
            total_scalars: self.total_scalars,
            marks: self.marks.clone(),
            inlines: self.inlines.clone(),
            mark_positions: self.mark_positions.clone(),
            head_children: self.head_children.clone(),
            run_segments: self.run_segments.clone(),
            segments: self.segments.clone(),
            redirects: self.redirects.clone(),
            segment_index_rebuilds: self.segment_index_rebuilds,
            canonical_cache: self.canonical_cache.clone(),
        }
    }
}

/// State equality mirrors `RTextState`: the derived segment index (whose treap
/// shape depends on operation order) and the rebuild counter are excluded;
/// `runs`, the per-run deletion state, `marks`, and `inlines` fully determine observable
/// behavior and canonical bytes. `head_children` is derived deterministically
/// from `runs` and therefore needs no separate comparison. The E4 redirect
/// table is excluded as well: equality is a canonical-byte-equivalence proxy
/// and canonical bytes never contain redirects; the redirect
/// persistence/identity contract ships with the SPEC-011 producer.
impl PartialEq for RunCompressedTextState {
    fn eq(&self, other: &Self) -> bool {
        self.text_id == other.text_id
            && self.runs == other.runs
            && self.run_segments == other.run_segments
            && self.marks == other.marks
            && self.inlines == other.inlines
    }
}

impl Eq for RunCompressedTextState {}

#[cfg(test)]
impl RunCompressedTextState {
    /// Structural equality for the RM4.2 item 4 atomicity tests. The derived `PartialEq`
    /// ignores the segment index, the origin-child index, the redirect table, and the
    /// rebuild counter, so a rejected operation that wrote only one of them would pass it.
    /// This compares the canonical encoding and every one of those fields. The canonical
    /// cache is excluded: the cache-survival test checks it directly.
    pub(crate) fn structurally_equal(&self, other: &Self) -> bool {
        self == other
            && self.total_scalars == other.total_scalars
            && self.head_children == other.head_children
            && self.segments == other.segments
            && self.redirects == other.redirects
            && self.segment_index_rebuilds == other.segment_index_rebuilds
            && self.canonical_bytes().ok() == other.canonical_bytes().ok()
    }
}

#[cfg(test)]
mod structural_equality_tests {
    use super::*;

    /// Negative control: the origin-child index is outside the derived equality, so a
    /// change that touches only that index must still be visible to the helper.
    #[test]
    fn structural_equality_sees_the_indexes_the_derived_equality_ignores() {
        let text_id = TextId::from_bytes([11; 16]);
        let other = RunCompressedTextState::new(text_id);
        let mut text = other.clone();
        assert!(text.structurally_equal(&other));
        let head = OperationId::new(collab_types::ActorId::from_bytes([1; 16]), 1, 0).unwrap();
        text.head_children
            .insert((AtomRef::Start, Side::Left), smallvec![head]);
        assert!(text == other, "the derived equality ignores head_children");
        assert!(!text.structurally_equal(&other));
    }
}

#[cfg(test)]
impl RunCompressedTextState {
    /// The complete order (tombstones included) by the pairwise comparator of SPEC-005 sections 6
    /// and 8 (`spec_order`). It reads neither the segment tree nor the head index, and shares no
    /// placement logic with the code under test, so it is the independent side of every comparison
    /// with the maintained index.
    fn rebuilt_order(&self) -> Vec<AtomId> {
        self.spec_order()
    }

    /// The complete order (tombstones included) read from the maintained segment index.
    fn indexed_order(&self) -> Vec<AtomId> {
        self.complete_atom_order()
    }
}

/// Where the block of a contended head goes, next to an atom that is already indexed.
#[derive(Debug, Clone, Copy)]
enum PlacementBoundary {
    /// Immediately before this atom.
    Before(AtomId),
    /// Immediately after this atom.
    After(AtomId),
}

/// Width unit selector for the cache-driven offset -> scalar conversions.
#[derive(Debug, Clone, Copy)]
enum WidthUnit {
    Utf8,
    Utf16,
}

impl RunCompressedTextState {
    pub fn new(text_id: TextId) -> Self {
        Self {
            text_id,
            runs: BTreeMap::new(),
            total_scalars: 0,
            marks: Vec::new(),
            inlines: BTreeMap::new(),
            mark_positions: HashMap::new(),
            head_children: BTreeMap::new(),
            run_segments: BTreeMap::new(),
            segments: SegmentTree::new(),
            redirects: BTreeMap::new(),
            segment_index_rebuilds: 0,
            canonical_cache: std::sync::OnceLock::new(),
        }
    }

    pub fn text_id(&self) -> TextId {
        self.text_id
    }

    /// Whether `actor_id` already owns at least one admitted run in this text (`O(log R)`, zero
    /// allocations). In `snapshot-text`, deletions and origin atoms only ever reference existing
    /// runs, so `actors` equals the distinct actors owning runs in `runs`.
    pub fn has_run_by_actor(&self, actor_id: collab_types::ActorId) -> bool {
        let (Ok(low), Ok(high)) = (
            OperationId::new(actor_id, 1, 0),
            OperationId::new(actor_id, u64::MAX, u32::MAX),
        ) else {
            return false;
        };
        self.runs.range(low..=high).next().is_some()
    }

    /// Upper bound on the canonical byte increase of this `snapshot-text` if a newly participating
    /// `ActorId` inserts at index 0 of `snapshot-text.actors` and shifts existing `actor_idx`
    /// uvarints across `runs` (`run_id`, `left_origin`, `right_origin`) and `deletions` (`<=
    /// total_scalars` coalesced intervals), plus the new 16-byte actor entry and length-prefix
    /// slack.
    pub fn actor_shift_byte_bound(&self) -> u64 {
        3u64.saturating_mul(self.runs.len() as u64)
            .saturating_add(self.total_scalars)
            .saturating_add(32)
    }

    pub fn operation_ids(&self) -> impl Iterator<Item = OperationId> + '_ {
        self.runs
            .keys()
            .copied()
            .chain(self.marks.iter().map(|mark| mark.operation_id))
    }

    pub fn validate_anchor(&self, anchor: &TextAnchor) -> Result<()> {
        if anchor.text_id != self.text_id {
            return Err(CollabError::InvalidAnchor);
        }
        let total_atoms = self.segments.counts().atoms;
        let position = |atom_ref: AtomRef| -> Option<usize> {
            match atom_ref {
                AtomRef::Start => Some(0),
                AtomRef::End => Some(total_atoms + 1),
                AtomRef::Atom(atom) => {
                    let node = self
                        .segments
                        .node_containing(atom.run_id, atom.scalar_offset)?;
                    Some(self.complete_count_before_atom(node, atom.scalar_offset) + 1)
                }
            }
        };
        let left_ref = self
            .resolve_left_boundary(anchor.left)
            .map_err(|_| CollabError::InvalidAnchor)?;
        let right_ref = self
            .resolve_right_boundary(anchor.right)
            .map_err(|_| CollabError::InvalidAnchor)?;
        let left = position(left_ref).ok_or(CollabError::InvalidAnchor)?;
        let right = position(right_ref).ok_or(CollabError::InvalidAnchor)?;
        // The endpoints were adjacent when authored, but later insertions may
        // legitimately occupy that durable gap. A snapshot can therefore
        // prove endpoint existence and stable order, not historical adjacency
        // without replaying the compacted prepare version.
        if left >= right {
            return Err(CollabError::InvalidAnchor);
        }
        Ok(())
    }

    /// Drops the canonical-bytes cache. Called at the head of every mutating
    /// entry point (before validation, so an error can only cost a spurious
    /// recompute, never leave a stale cache).
    fn invalidate_canonical_cache(&mut self) {
        self.canonical_cache = std::sync::OnceLock::new();
    }

    pub fn marks(&self) -> &[MarkRecord] {
        &self.marks
    }

    /// Number of inline atoms, deleted ones included (rule I7). Part of the mutation fingerprint of
    /// a text: an inline atom is added together with its run.
    pub fn inline_count(&self) -> usize {
        self.inlines.len()
    }

    /// The inline atoms of the text (ADR-0024 decision 1): the visible ones in document order with
    /// their visible scalar index, then the deleted ones by OperationId with no index. `O(m log s)`
    /// for `m` atoms and `s` segments, and `O(1)` for a text with no inline atom.
    pub fn inline_atoms(&self) -> Vec<InlineAtomView> {
        let mut visible: Vec<(usize, InlineAtomView)> = Vec::new();
        let mut deleted: Vec<InlineAtomView> = Vec::new();
        for (&operation_id, record) in &self.inlines {
            let view = |visible_scalar_index| InlineAtomView {
                operation_id,
                kind: record.kind,
                value: record.value.clone(),
                visible_scalar_index,
            };
            let atom = AtomId::new(operation_id, 0);
            let index = if self.is_deleted(atom) {
                None
            } else {
                self.segments
                    .node_containing(operation_id, 0)
                    .map(|node| self.visible_count_before_atom(node, 0))
            };
            match index {
                Some(index) => visible.push((index, view(Some(index)))),
                None => deleted.push(view(None)),
            }
        }
        visible.sort_by_key(|(index, _)| *index);
        visible
            .into_iter()
            .map(|(_, view)| view)
            .chain(deleted)
            .collect()
    }

    /// Number of admitted insertion runs. Operations only ever add runs,
    /// deletion coverage, and marks, so `(runs_len, scalar_len, marks.len())`
    /// changes iff the state changed; callers use that triple as a cheap
    /// mutation fingerprint instead of cloning the state for `Eq`.
    pub fn runs_len(&self) -> usize {
        self.runs.len()
    }

    pub fn visible_text(&self) -> String {
        let mut out = String::with_capacity(self.segments.counts().visible_utf8);
        for id in self.segments.iter_in_order() {
            let node = self.segments.node(id);
            if node.deleted {
                continue;
            }
            let entry = self.runs.get(&node.run_id).expect("run of indexed segment");
            out.push_str(entry.scalars_utf8(node.start_scalar, node.end_scalar()));
        }
        out
    }

    pub fn visible_atoms(&self) -> Vec<AtomId> {
        let mut out = Vec::with_capacity(self.segments.counts().visible_atoms);
        for id in self.segments.iter_in_order() {
            let node = self.segments.node(id);
            if node.deleted {
                continue;
            }
            out.extend(
                (node.start_scalar..node.end_scalar())
                    .map(|offset| AtomId::new(node.run_id, offset)),
            );
        }
        out
    }

    pub fn scalar_len(&self) -> usize {
        self.segments.counts().visible_atoms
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
            IndexUnit::Utf8Byte => Ok(self.visible_prefix_widths(scalar_index).0),
            IndexUnit::Utf16CodeUnit => Ok(self.visible_prefix_widths(scalar_index).1),
        }
    }

    pub fn scalar_index_from_utf8_offset(&self, offset: usize) -> Result<usize> {
        self.scalar_index_from_width_offset(offset, WidthUnit::Utf8)
    }

    pub fn scalar_index_from_utf16_offset(&self, offset: usize) -> Result<usize> {
        self.scalar_index_from_width_offset(offset, WidthUnit::Utf16)
    }

    /// UTF-8 and UTF-16 widths of the first `scalar_index` visible scalars,
    /// computed by descending the segment-index subtree caches and finishing
    /// with an O(1) run prefix subtraction: `O(log segments)`.
    fn visible_prefix_widths(&self, scalar_index: usize) -> (usize, usize) {
        let totals = self.segments.counts();
        debug_assert!(scalar_index <= totals.visible_atoms);
        if scalar_index == totals.visible_atoms {
            return (totals.visible_utf8, totals.visible_utf16);
        }
        let mut remaining = scalar_index;
        let mut utf8 = 0usize;
        let mut utf16 = 0usize;
        let mut current = self
            .segments
            .root
            .expect("scalar index below a positive total");
        loop {
            let node = self.segments.node(current);
            let left = self.segments.subtree_counts(node.left);
            if remaining < left.visible_atoms {
                current = node.left.get().expect("left subtree holds visible scalars");
                continue;
            }
            remaining -= left.visible_atoms;
            utf8 += left.visible_utf8;
            utf16 += left.visible_utf16;
            let own_visible = if node.deleted {
                0
            } else {
                node.scalar_count as usize
            };
            if remaining < own_visible {
                let entry = self.runs.get(&node.run_id).expect("run of indexed segment");
                let split = node.start_scalar + remaining as u32;
                utf8 += entry.utf8_between(node.start_scalar, split);
                utf16 += entry.utf16_between(node.start_scalar, split);
                return (utf8, utf16);
            }
            remaining -= own_visible;
            if !node.deleted {
                utf8 += node.utf8_len;
                utf16 += node.utf16_len;
            }
            current = node.right.get().expect("scalar index within subtree");
        }
    }

    /// Visible scalar index for a visible UTF-8/UTF-16 offset, by descending
    /// the segment-index subtree caches and binary-searching the run prefix
    /// array inside the final segment: `O(log segments + log run scalars)`.
    /// Errors when the offset exceeds the visible width or falls inside a
    /// scalar (mid-UTF-8-sequence or mid-surrogate-pair).
    fn scalar_index_from_width_offset(&self, offset: usize, unit: WidthUnit) -> Result<usize> {
        let totals = self.segments.counts();
        let total = match unit {
            WidthUnit::Utf8 => totals.visible_utf8,
            WidthUnit::Utf16 => totals.visible_utf16,
        };
        if offset > total {
            return Err(CollabError::InvalidRange);
        }
        if offset == total {
            return Ok(totals.visible_atoms);
        }
        let mut remaining = offset;
        let mut scalar_index = 0usize;
        let mut current = self
            .segments
            .root
            .expect("offset below a positive total width");
        loop {
            let node = self.segments.node(current);
            let left = self.segments.subtree_counts(node.left);
            let left_width = match unit {
                WidthUnit::Utf8 => left.visible_utf8,
                WidthUnit::Utf16 => left.visible_utf16,
            };
            if remaining < left_width {
                current = node.left.get().expect("left subtree holds visible width");
                continue;
            }
            remaining -= left_width;
            scalar_index += left.visible_atoms;
            let own_width = if node.deleted {
                0
            } else {
                match unit {
                    WidthUnit::Utf8 => node.utf8_len,
                    WidthUnit::Utf16 => node.utf16_len,
                }
            };
            if remaining < own_width {
                let entry = self.runs.get(&node.run_id).expect("run of indexed segment");
                let within = entry.scalar_within_segment(
                    node.start_scalar,
                    node.end_scalar(),
                    remaining,
                    unit,
                )?;
                return Ok(scalar_index + within);
            }
            remaining -= own_width;
            if !node.deleted {
                scalar_index += node.scalar_count as usize;
            }
            current = node.right.get().expect("offset within subtree width");
        }
    }

    /// Applies a text operation addressed to this text object; operations for
    /// other text ids and non-text operations are accepted as no-ops, exactly
    /// like `RTextState::apply_operation` (E5 inherent surface parity).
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

    /// Applies an inline insertion (operation 35, ADR-0024 decision 1): one run of the single
    /// scalar U+FFFC under `operation_id`, recorded in `inlines` with its kind and its immutable
    /// value (rules I1 and I3). The kind and the value were admitted upstream, as a mark is: the
    /// change admission, the snapshot decoder, and the command lowering all call `validate_inline`.
    ///
    /// Idempotence (rule I3): the same OperationId with the same kind and value is a no-op, and
    /// with a different payload, or when the identity already names an ordinary run, it is
    /// structurally invalid. Placement is that of an ordinary run (rule I6), so the run is placed by
    /// `apply_insert_run`, the only step that can fail after the idempotence check; the entry is
    /// written only when the run is now in the table, so the compacted-run and duplicate-run no-ops
    /// of `apply_insert_run` write no entry and the call is atomic.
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
        // An identity that already names a run, and no inline atom, names an ordinary insertion.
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
        // E5 (E4 review finding 2): origin validation runs BEFORE the
        // compacted-run redelivery no-op, so a MALFORMED redelivery (dangling
        // origins) keeps the same error precedence as a live replica
        // redelivering an admitted run. Origins that belong to compacted
        // history are covered by redirects, and `atom_ref_exists_in_prepare`
        // treats redirect coverage as existence without consulting the causal
        // callback (which cannot know purged runs), so a WELL-FORMED
        // redelivery of a compacted run still validates and no-ops below.
        if !self.atom_ref_exists_in_prepare(insert.left_origin, operation_id, causal)
            || !self.atom_ref_exists_in_prepare(insert.right_origin, operation_id, causal)
        {
            return Err(CollabError::UnknownAtom);
        }
        if self.run_is_compacted(operation_id) {
            // Redelivery of an insertion run whose atoms compaction already
            // purged (they are redirect sources): re-admitting the run would
            // resurrect purged tombstone detail, so this is an idempotent
            // no-op mirroring duplicate delivery of an admitted run.
            return Ok(());
        }
        if self.runs.contains_key(&operation_id) {
            return Ok(());
        }

        // E4: the physical side computation, child indexing, and placement
        // resolve origins through the redirect table to surviving boundaries
        // (SPEC-005 section 11.1). The stored run record keeps the ORIGINAL
        // origins, so canonical bytes are untouched; for live origins the
        // resolution is the identity and nothing changes.
        let resolved_left = self
            .resolve_left_boundary(insert.left_origin)
            .map_err(|_| CollabError::UnknownAtom)?;
        let resolved_right = self
            .resolve_right_boundary(insert.right_origin)
            .map_err(|_| CollabError::UnknownAtom)?;
        // SPEC-005 section 5.1 (RM4.7 review fix, X3): the left origin must occur before the right
        // origin. The test is on the resolved boundaries, whose ranks are read in the index, before
        // anything is written. The relative order of two existing atoms never changes, so the verdict
        // is the same on every replica and in every delivery order. START cannot be a right origin
        // (rank 0 is never greater than a left rank) and END cannot be a left origin (its rank is the
        // greatest), so both are refused here.
        if self.complete_rank(resolved_left) >= self.complete_rank(resolved_right) {
            return Err(CollabError::Structural(
                "left origin does not precede right origin".into(),
            ));
        }
        self.admit_run(
            operation_id,
            insert,
            text,
            causal,
            resolved_left,
            resolved_right,
        );
        Ok(())
    }

    /// Writes a validated run: derives its side, indexes its head, stores it, and places it in the
    /// segment index. Everything that can refuse an insert happened before the call, so this step
    /// cannot fail. `resolved_left` and `resolved_right` are the origins resolved through the
    /// redirect table (the identity for live origins).
    fn admit_run(
        &mut self,
        operation_id: OperationId,
        insert: &TextInsertRun,
        text: &str,
        causal: &impl CausalContext,
        resolved_left: AtomRef,
        resolved_right: AtomRef,
    ) {
        let redirected =
            resolved_left != insert.left_origin || resolved_right != insert.right_origin;
        // SPEC-005 section 6.1: the head atom is a right child of the left
        // origin unless that origin already has an ordinary right-side child
        // in the prepare version, in which case it is a left child of the
        // right origin. The check runs on the resolved boundary so a purged
        // left origin places relative to its surviving substitute.
        let head_side = if self.has_prepare_right_child(resolved_left, operation_id, causal) {
            Side::Left
        } else {
            Side::Right
        };

        let entry = RunEntry::new(
            operation_id,
            insert.left_origin,
            insert.right_origin,
            Box::from(text),
            head_side,
        );
        let scalar_count = entry.scalar_count;
        let head_parent = match head_side {
            Side::Left => resolved_right,
            Side::Right => resolved_left,
        };
        let widths = RunWidths {
            scalar_count,
            utf8_len: entry.utf8.len(),
            utf16_len: entry.utf16_between(0, scalar_count),
        };
        // The whole run lands as one contiguous block at its head's position
        // (chain atoms are children of their predecessors only). When the head
        // gap slot is uncontended the position is fully determined locally and
        // the segment index is spliced in O(log segments). A contended slot is
        // placed among its siblings by the SPEC-005 section 8 sibling rule
        // (`place_contended_run`), also without a rebuild. Only a redirected
        // origin, a cold post-compaction path, falls back to a rebuild, which
        // places every run again over the resolved boundaries.
        let uncontended = !redirected && self.head_slot_is_uncontended(head_parent, head_side);

        self.invalidate_canonical_cache();
        self.run_segments.insert(
            operation_id,
            smallvec![RunSegment {
                start_scalar: 0,
                scalar_count,
                deleted: false,
            }],
        );
        self.runs.insert(operation_id, entry);
        self.total_scalars = self.total_scalars.saturating_add(u64::from(scalar_count));

        if redirected {
            // The origins of every admitted run exist, so no run depends on a missing run, and the
            // origins are causally prior, so no dependency is cyclic: the rebuild cannot fail.
            self.rebuild_segment_index()
                .expect("the runs of an admitted text depend on admitted runs, acyclically");
        } else {
            let head_pos = self.index_head(head_parent, head_side, operation_id);
            if uncontended {
                self.place_uncontended_run(operation_id, head_parent, head_side, widths);
            } else {
                self.place_contended_run(
                    operation_id,
                    head_parent,
                    head_side,
                    Some(head_pos),
                    widths,
                );
            }
        }
    }

    /// Whether a new head at `(parent, side)` can be placed without the
    /// FugueMax sibling sort: no other run head is indexed at the same slot,
    /// and for sentinel parents the opposite slot is empty as well (a right
    /// child of START follows START's left children, and a left child of END
    /// precedes END's right children, so occupancy there would require the
    /// sibling regions' extents).
    fn head_slot_is_uncontended(&self, parent: AtomRef, side: Side) -> bool {
        if !self.heads_at(parent, side).is_empty() {
            return false;
        }
        match (side, parent) {
            (Side::Right, AtomRef::Start) => self.heads_at(AtomRef::Start, Side::Left).is_empty(),
            (Side::Left, AtomRef::End) => self.heads_at(AtomRef::End, Side::Right).is_empty(),
            // The chain successor of a scalar that is not the last of its run is a right child
            // of it. An admitted run never meets one here (a left origin with a chain successor
            // makes the head a left child), but a decoded snapshot is not checked for it, and its
            // rebuild places runs with this predicate.
            (Side::Right, AtomRef::Atom(atom)) => self.chain_next(atom).is_none(),
            _ => true,
        }
    }

    /// Splices an uncontended run into the segment index next to its head
    /// parent: `O(log segments)` plus at most one segment split.
    fn place_uncontended_run(
        &mut self,
        run_id: OperationId,
        head_parent: AtomRef,
        head_side: Side,
        widths: RunWidths,
    ) {
        let RunWidths {
            scalar_count,
            utf8_len,
            utf16_len,
        } = widths;
        match (head_side, head_parent) {
            // Sole child of START: the run precedes every existing atom.
            (_, AtomRef::Start) => {
                let id =
                    self.segments
                        .allocate(run_id, 0, scalar_count, false, utf8_len, utf16_len);
                self.segments.insert_leftmost(id);
            }
            // Sole child of END: the run follows every existing atom.
            (_, AtomRef::End) => {
                let id =
                    self.segments
                        .allocate(run_id, 0, scalar_count, false, utf8_len, utf16_len);
                self.segments.insert_rightmost(id);
            }
            // Sole right child of an atom: immediately after it. `Side::Right`
            // implies the parent has no chain successor (a chain successor in
            // the prepare version forces `Side::Left`), so the parent ends its
            // run and therefore its segment; no split is needed.
            (Side::Right, AtomRef::Atom(parent)) => {
                debug_assert!(
                    self.chain_next(parent).is_none(),
                    "right-side head parent must be its run's final atom"
                );
                let anchor = self
                    .segments
                    .node_containing(parent.run_id, parent.scalar_offset)
                    .expect("segment of admitted origin atom");
                debug_assert_eq!(
                    self.segments.node(anchor).end_scalar(),
                    parent.scalar_offset + 1,
                    "right-side head parent must end its segment"
                );
                let id =
                    self.segments
                        .allocate(run_id, 0, scalar_count, false, utf8_len, utf16_len);
                self.segments.insert_after(anchor, id);
            }
            // Sole left child of an atom: immediately before it, splitting the
            // containing segment at the edit boundary when the parent is not
            // its segment's first atom.
            (Side::Left, AtomRef::Atom(parent)) => {
                let mut anchor = self
                    .segments
                    .node_containing(parent.run_id, parent.scalar_offset)
                    .expect("segment of admitted origin atom");
                let anchor_start = self.segments.node(anchor).start_scalar;
                if parent.scalar_offset > anchor_start {
                    anchor = self.split_segment(anchor, parent.scalar_offset - anchor_start);
                }
                let id =
                    self.segments
                        .allocate(run_id, 0, scalar_count, false, utf8_len, utf16_len);
                self.segments.insert_before(anchor, id);
            }
        }
    }

    /// Splits a segment at a relative offset, deriving both pieces' widths
    /// from the run's admission-time prefix arrays.
    fn split_segment(&mut self, node: usize, at: u32) -> usize {
        let (run_id, start_scalar) = {
            let segment = self.segments.node(node);
            (segment.run_id, segment.start_scalar)
        };
        let entry = self.runs.get(&run_id).expect("run of indexed segment");
        let left_utf8 = entry.utf8_between(start_scalar, start_scalar + at);
        let left_utf16 = entry.utf16_between(start_scalar, start_scalar + at);
        self.segments.split(node, at, left_utf8, left_utf16)
    }

    /// Places the head of a run whose slot `(parent, side)` already holds another
    /// child, without recomputing the complete order (RM4.7 T4, audit CO6;
    /// SPEC-005 sections 6 and 8). The head is already indexed in `head_children`.
    ///
    /// The new run has no descendants yet, so its block is exactly its run. Its
    /// place among the children of the slot follows the sibling rule: ascending
    /// `AtomId` for left children (8.1), and for right children the later right
    /// origin first, then the lower `AtomId` (8.2). The block then goes
    /// immediately before the first atom of the next sibling's subtree or, when it
    /// is the last child, immediately after the last atom of the previous
    /// sibling's subtree. A slot with no other child is a sentinel whose opposite
    /// side is occupied; its block goes next to that region.
    ///
    /// Cost: `O(log k)` sibling comparisons in `index_head` (each ranking a
    /// distinct right origin in `O(log segments)`), `O(1)` neighbour lookup in
    /// `slot_neighbours_at`, one descent for the chosen subtree end, and one
    /// segment-tree insertion.
    fn place_contended_run(
        &mut self,
        run_id: OperationId,
        parent: AtomRef,
        side: Side,
        head_pos: Option<usize>,
        widths: RunWidths,
    ) {
        probe!(contended);
        match side {
            Side::Left => probe!(left_side),
            Side::Right => probe!(right_side),
        }
        match parent {
            AtomRef::Start => probe!(at_start),
            AtomRef::End => probe!(at_end),
            AtomRef::Atom(_) => {}
        }
        let boundary = match self.slot_neighbours_at(run_id, parent, side, head_pos) {
            (_, Some(next)) => {
                probe!(before_next);
                Some(PlacementBoundary::Before(self.first_atom_of_subtree(next)))
            }
            (Some(previous), None) => {
                probe!(after_previous);
                Some(PlacementBoundary::After(
                    self.last_atom_of_subtree(previous),
                ))
            }
            (None, None) => self.sole_child_boundary(parent, side),
        };
        let Some(boundary) = boundary else {
            // No other child in the slot and no occupied region next to it: the
            // slot is uncontended and its placement is the sole-child splice.
            self.place_uncontended_run(run_id, parent, side, widths);
            return;
        };
        let RunWidths {
            scalar_count,
            utf8_len,
            utf16_len,
        } = widths;
        match boundary {
            PlacementBoundary::Before(atom) => {
                let anchor = self.segment_starting_at(atom);
                let id =
                    self.segments
                        .allocate(run_id, 0, scalar_count, false, utf8_len, utf16_len);
                self.segments.insert_before(anchor, id);
            }
            PlacementBoundary::After(atom) => {
                let anchor = self.segment_ending_at(atom);
                let id =
                    self.segments
                        .allocate(run_id, 0, scalar_count, false, utf8_len, utf16_len);
                self.segments.insert_after(anchor, id);
            }
        }
    }

    /// The boundary of a head that is the only child of its slot while the
    /// sentinel's opposite side is occupied (the second clause of
    /// `head_slot_is_uncontended`). Traversal order is START's left children,
    /// START's right children, END's left children, END's right children, so a
    /// right child of START follows the last left child of START, and a left child
    /// of END precedes the first right child of END. `None` when that region is
    /// empty, which is the uncontended case.
    fn sole_child_boundary(&self, parent: AtomRef, side: Side) -> Option<PlacementBoundary> {
        match (parent, side) {
            (AtomRef::Start, Side::Right) => {
                let last = self.heads_at(AtomRef::Start, Side::Left).last()?;
                probe!(sole_child);
                Some(PlacementBoundary::After(
                    self.last_atom_of_subtree(AtomId::new(*last, 0)),
                ))
            }
            (AtomRef::End, Side::Left) => {
                let first = self.right_child_at_end(AtomRef::End, false)?;
                probe!(sole_child);
                Some(PlacementBoundary::Before(self.first_atom_of_subtree(first)))
            }
            _ => None,
        }
    }

    /// The siblings that surround the head of `run_id` in the order of the
    /// children of the slot `(parent, side)`: the one traversed just before it and
    /// the one traversed just after it. `run_id` is indexed in the slot already.
    /// Left children are stored in ascending `AtomId` order (8.1) and right
    /// children in SPEC-005 8.2 traversal order, so both sides locate `run_id` in
    /// `O(log k)` (or `O(1)` when `known_pos` was just returned by `index_head`),
    /// plus an `O(1)` comparison against the implicit chain child when `parent` is
    /// an internal run scalar.
    #[cfg(test)]
    fn slot_neighbours(
        &self,
        run_id: OperationId,
        parent: AtomRef,
        side: Side,
    ) -> (Option<AtomId>, Option<AtomId>) {
        self.slot_neighbours_at(run_id, parent, side, None)
    }

    fn slot_neighbours_at(
        &self,
        run_id: OperationId,
        parent: AtomRef,
        side: Side,
        known_pos: Option<usize>,
    ) -> (Option<AtomId>, Option<AtomId>) {
        match side {
            Side::Left => {
                let heads = self.heads_at(parent, Side::Left);
                let at = known_pos.unwrap_or_else(|| {
                    heads.partition_point(|head| {
                        if *head == run_id {
                            return false;
                        }
                        probe!(steps);
                        *head < run_id
                    })
                });
                debug_assert_eq!(heads.get(at), Some(&run_id), "placed head is indexed");
                let previous = at.checked_sub(1).map(|index| AtomId::new(heads[index], 0));
                let next = heads.get(at + 1).map(|head| AtomId::new(*head, 0));
                (previous, next)
            }
            Side::Right => {
                let heads = self.heads_at(parent, Side::Right);
                let placed = AtomId::new(run_id, 0);
                let mut cached_placed: Option<(AtomRef, usize, (usize, AtomId))> = None;
                let at = match known_pos {
                    Some(pos) => {
                        debug_assert_eq!(heads.get(pos), Some(&run_id), "placed head is indexed");
                        pos
                    }
                    None => {
                        let placed_origin = self.right_origin_record(placed);
                        let placed_rank = self.right_origin_rank(placed);
                        let placed_key = Self::right_traversal_key(placed_rank, placed);
                        cached_placed = Some((placed_origin, placed_rank, placed_key));
                        let pos = heads.partition_point(|&sib_run_id| {
                            if sib_run_id == run_id {
                                return false;
                            }
                            probe!(steps);
                            let sib = AtomId::new(sib_run_id, 0);
                            self.right_key_with_known(sib, placed_origin, placed_rank) < placed_key
                        });
                        debug_assert_eq!(heads.get(pos), Some(&run_id), "placed head is indexed");
                        pos
                    }
                };
                let mut previous = at.checked_sub(1).map(|index| AtomId::new(heads[index], 0));
                let mut next = heads.get(at + 1).map(|&head| AtomId::new(head, 0));
                if let AtomRef::Atom(p_atom) = parent {
                    if let Some(chain) = self.chain_next(p_atom) {
                        if chain != placed {
                            let (placed_origin, placed_rank, placed_key) = cached_placed
                                .unwrap_or_else(|| {
                                    let origin = self.right_origin_record(placed);
                                    let rank = self.right_origin_rank(placed);
                                    (origin, rank, Self::right_traversal_key(rank, placed))
                                });
                            probe!(steps);
                            let chain_key =
                                self.right_key_with_known(chain, placed_origin, placed_rank);
                            if chain_key < placed_key {
                                let replace_prev = match previous {
                                    None => true,
                                    Some(prev_atom) => {
                                        probe!(steps);
                                        let prev_key = self.right_key_with_known(
                                            prev_atom,
                                            placed_origin,
                                            placed_rank,
                                        );
                                        chain_key > prev_key
                                    }
                                };
                                if replace_prev {
                                    previous = Some(chain);
                                }
                            } else {
                                let replace_next = match next {
                                    None => true,
                                    Some(next_atom) => {
                                        probe!(steps);
                                        let next_key = self.right_key_with_known(
                                            next_atom,
                                            placed_origin,
                                            placed_rank,
                                        );
                                        chain_key < next_key
                                    }
                                };
                                if replace_next {
                                    next = Some(chain);
                                }
                            }
                        }
                    }
                }
                (previous, next)
            }
        }
    }

    fn right_key_with_known(
        &self,
        atom: AtomId,
        known_origin: AtomRef,
        known_rank: usize,
    ) -> (usize, AtomId) {
        let rank = if self.right_origin_record(atom) == known_origin {
            known_rank
        } else {
            probe!(different_origin_comparisons);
            self.right_origin_rank(atom)
        };
        Self::right_traversal_key(rank, atom)
    }

    /// The key that orders right-side siblings in the traversal (SPEC-005 8.2): the
    /// sibling whose right origin occurs later is traversed first, and equal right
    /// origins are ordered by the lower `AtomId`. A smaller key is traversed first.
    fn right_traversal_key(right_origin_rank: usize, sibling: AtomId) -> (usize, AtomId) {
        (usize::MAX - right_origin_rank, sibling)
    }

    /// The right origin recorded by the run of `atom`, before redirect resolution.
    /// Every atom of a run shares it.
    fn right_origin_record(&self, atom: AtomId) -> AtomRef {
        self.runs
            .get(&atom.run_id)
            .expect("run of a sibling atom")
            .right_origin
    }

    /// The position of the (resolved) right origin of `atom` in the complete order.
    fn right_origin_rank(&self, atom: AtomId) -> usize {
        self.complete_rank(self.resolved_right_origin_of(atom))
    }

    /// Position of a boundary in the complete order, tombstones included: START is
    /// 0, an atom is the number of atoms before it plus one, and END is the
    /// greatest value, so a sentinel never ties with an atom. Two atoms keep their
    /// relative order for as long as both exist, so comparing ranks in the current
    /// index equals comparing them in any later state. `O(log segments)`.
    fn complete_rank(&self, atom: AtomRef) -> usize {
        match atom {
            AtomRef::Start => 0,
            AtomRef::End => usize::MAX,
            AtomRef::Atom(atom) => {
                let node = self
                    .segments
                    .node_containing(atom.run_id, atom.scalar_offset)
                    .expect("segment of an indexed atom");
                self.complete_count_before_atom(node, atom.scalar_offset) + 1
            }
        }
    }

    /// The first (`last == false`) or the last (`last == true`) right child of
    /// `parent` in the 8.2 order, or `None` without right children. Because
    /// `head_children[&(parent, Side::Right)]` is maintained in 8.2 traversal
    /// order, only the first/last indexed head and the optional implicit chain
    /// child need to be inspected (`O(1)`).
    fn right_child_at_end(&self, parent: AtomRef, last: bool) -> Option<AtomId> {
        let heads = self.heads_at(parent, Side::Right);
        let head_candidate =
            if last { heads.last() } else { heads.first() }.map(|&run_id| AtomId::new(run_id, 0));
        let chain_candidate = match parent {
            AtomRef::Atom(atom) => self.chain_next(atom),
            AtomRef::Start | AtomRef::End => None,
        };
        match (head_candidate, chain_candidate) {
            (None, None) => None,
            (Some(head), None) => Some(head),
            (None, Some(chain)) => Some(chain),
            (Some(head), Some(chain)) => {
                probe!(steps);
                let head_origin = self.right_origin_record(head);
                let head_rank = self.right_origin_rank(head);
                let head_key = Self::right_traversal_key(head_rank, head);
                let chain_key = self.right_key_with_known(chain, head_origin, head_rank);
                if last {
                    Some(if chain_key > head_key { chain } else { head })
                } else {
                    Some(if chain_key < head_key { chain } else { head })
                }
            }
        }
    }

    /// The first atom of the subtree rooted at `root` in the in-order traversal:
    /// follow the first left child (8.1 order) while there is one.
    fn first_atom_of_subtree(&self, root: AtomId) -> AtomId {
        let mut current = root;
        while let Some(head) = self.heads_at(AtomRef::Atom(current), Side::Left).first() {
            probe!(steps);
            probe!(first_atom_moves);
            current = AtomId::new(*head, 0);
        }
        current
    }

    /// The last atom of the subtree rooted at `root` in the in-order traversal:
    /// follow the last right child (8.2 order, the implicit chain child included)
    /// while there is one.
    ///
    /// A scalar of a run that has no head hanging from it on the right has the chain
    /// successor as its only right child, so the descent from it is the descent from
    /// that successor. The descent therefore jumps along the chain (RM4.7 review fix,
    /// X6): from `(r, k)` to the first scalar `(r, j)`, `j >= k`, that has a head on
    /// its right side, found by a range lookup in the head index, or to the last
    /// scalar of the run when there is none. The cost depends on the nesting of the
    /// subtree, not on the length of the runs along the path.
    fn last_atom_of_subtree(&self, root: AtomId) -> AtomId {
        let mut current = root;
        loop {
            let last_scalar = self.runs[&current.run_id].scalar_count - 1;
            let stop = self
                .first_scalar_with_right_head(current.run_id, current.scalar_offset, last_scalar)
                .unwrap_or(last_scalar);
            if stop != current.scalar_offset {
                probe!(steps);
                probe!(last_atom_moves);
                current = AtomId::new(current.run_id, stop);
            }
            match self.right_child_at_end(AtomRef::Atom(current), true) {
                Some(child) => {
                    probe!(steps);
                    probe!(last_atom_moves);
                    current = child;
                }
                None => return current,
            }
        }
    }

    /// The smallest scalar offset in `from..=last` of `run_id` that has a run head
    /// indexed on its right side, by a range lookup of the head index over the parent
    /// atoms `(run_id, from)` to `(run_id, last)`. The keys of the index order by the
    /// parent atom and then by side, so the left-side entries of the range are
    /// skipped.
    fn first_scalar_with_right_head(
        &self,
        run_id: OperationId,
        from: u32,
        last: u32,
    ) -> Option<u32> {
        let low = (AtomRef::Atom(AtomId::new(run_id, from)), Side::Left);
        let high = (AtomRef::Atom(AtomId::new(run_id, last)), Side::Right);
        self.head_children
            .range(low..=high)
            .find_map(|((parent, side), heads)| match (parent, side) {
                (AtomRef::Atom(atom), Side::Right) if !heads.is_empty() => Some(atom.scalar_offset),
                _ => None,
            })
    }

    /// The segment that starts at `atom`, splitting the segment that contains it
    /// when `atom` is not its first scalar.
    fn segment_starting_at(&mut self, atom: AtomId) -> usize {
        let node = self
            .segments
            .node_containing(atom.run_id, atom.scalar_offset)
            .expect("segment of an indexed atom");
        let start = self.segments.node(node).start_scalar;
        if atom.scalar_offset > start {
            probe!(splits);
            self.split_segment(node, atom.scalar_offset - start)
        } else {
            node
        }
    }

    /// The segment that ends at `atom`, splitting the segment that contains it
    /// when `atom` is not its last scalar. The original node keeps the left piece.
    fn segment_ending_at(&mut self, atom: AtomId) -> usize {
        let node = self
            .segments
            .node_containing(atom.run_id, atom.scalar_offset)
            .expect("segment of an indexed atom");
        let segment = self.segments.node(node);
        let at = atom.scalar_offset + 1 - segment.start_scalar;
        if at < segment.scalar_count {
            probe!(splits);
            self.split_segment(node, at);
        }
        node
    }

    pub fn apply_delete_atoms(
        &mut self,
        operation_id: OperationId,
        delete: &TextDeleteAtoms,
        causal: &impl CausalContext,
    ) -> Result<()> {
        validate_intervals(&delete.intervals)?;
        // Phase 1 (RM4.2 item 4): validate every interval against the current state
        // and collect the deletions. Nothing is written in this phase. Interval checks
        // depend only on run existence, run length, causality, and compaction, never on
        // the deletion state, so validating before writing gives the same result as the
        // interval-by-interval order.
        let mut plan: SmallVec<[(OperationId, u32, u32); 4]> =
            SmallVec::with_capacity(delete.intervals.len());
        for interval in &delete.intervals {
            let Some(run_scalar_count) = self
                .runs
                .get(&interval.run_id)
                .map(|entry| entry.scalar_count)
            else {
                // Unknown run: both oracles report `UnknownAtom` from the run
                // lookup BEFORE any interval arithmetic, so an overflowing
                // `start + count` must not take precedence here. A fully
                // compacted interval cannot reach this overflow path either:
                // redirect coverage is an install-time-enforced contiguous
                // prefix of the purged run (E4 review finding 3), so an
                // overflowing interval is never fully covered.
                let Some(end) = interval.start_scalar.checked_add(interval.scalar_count) else {
                    return Err(CollabError::UnknownAtom);
                };
                if self.interval_fully_compacted(interval.run_id, interval.start_scalar, end) {
                    // E4: deleting atoms that compaction already purged.
                    // Purged atoms are tombstones by definition, so the
                    // delete is an idempotent no-op over them (SPEC-005
                    // section 10: overlapping deletes commute and are
                    // idempotent).
                    continue;
                }
                return Err(CollabError::UnknownAtom);
            };
            let end = interval
                .start_scalar
                .checked_add(interval.scalar_count)
                .ok_or(CollabError::InvalidRange)?;
            if end > run_scalar_count {
                return Err(CollabError::InvalidRange);
            }
            if !causal.operation_happens_before(interval.run_id, operation_id) {
                return Err(CollabError::UnknownAtom);
            }
            plan.push((interval.run_id, interval.start_scalar, end));
        }
        // Phase 2: apply the validated deletions. No step below can fail.
        if !plan.is_empty() {
            self.invalidate_canonical_cache();
        }
        for (run_id, start, end) in plan {
            // Segment index: split at the deletion boundaries, flip only the
            // still-visible coverage (duplicate delivery is idempotent), and
            // coalesce; the cached counts absorb the visibility change.
            self.mark_tree_range_deleted(run_id, start, end);
            // Deletion identity layer (canonical authority), kept in lockstep.
            self.mark_segment_range_deleted(run_id, start, end);
        }
        Ok(())
    }

    /// Applies a deletion interval to the global segment index: splits only at
    /// the interval boundaries, flips visible coverage, and coalesces the
    /// touched neighborhood. `O((log segments + touched segments) * log)` tree
    /// work; already-deleted coverage is skipped without splitting.
    fn mark_tree_range_deleted(&mut self, run_id: OperationId, start: u32, end: u32) {
        let mut cursor = start;
        while cursor < end {
            let node = self
                .segments
                .node_containing(run_id, cursor)
                .expect("segment of admitted atom");
            let (node_start, node_end, node_deleted) = {
                let segment = self.segments.node(node);
                (segment.start_scalar, segment.end_scalar(), segment.deleted)
            };
            if node_deleted {
                cursor = node_end;
                continue;
            }
            let target = if cursor > node_start {
                self.split_segment(node, cursor - node_start)
            } else {
                node
            };
            if self.segments.node(target).end_scalar() > end {
                self.split_segment(target, end - cursor);
            }
            self.segments.set_deleted(target, true);
            cursor = self.segments.node(target).end_scalar();
        }
        // Coalesce pass over the touched neighborhood, including the segment
        // just past `end` (a flip at `end` may join two tombstone segments).
        let mut cursor = start;
        while cursor < end {
            let node = self
                .segments
                .node_containing(run_id, cursor)
                .expect("segment of admitted atom");
            let node = self.segments.try_coalesce_with_prev(node);
            cursor = self.segments.node(node).end_scalar();
        }
        let run_scalar_count = self.runs.get(&run_id).expect("admitted run").scalar_count;
        if end < run_scalar_count {
            let node = self
                .segments
                .node_containing(run_id, end)
                .expect("segment of admitted atom");
            self.segments.try_coalesce_with_prev(node);
        }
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
        // The admission of the key and the value is upstream and a property of the change alone
        // (ADR-0024 decision 3): the change admission, the snapshot decoder, and the command
        // lowering all call `validate_mark`, so no caller reaches this point with an invalid mark.
        debug_assert!(
            validate_mark(&span.key, &span.value).is_ok(),
            "a mark reaches the text state only after the catalog admitted it"
        );
        // Idempotence (ADR-0024 decision 4): a span whose OperationId exists with identical content
        // is a no-op, and with different content it is structurally invalid (the rule of ADR-0013,
        // step 2). Neither writes anything.
        if let Some(&position) = self.mark_positions.get(&operation_id) {
            return if self.marks[position].span == span {
                Ok(())
            } else {
                Err(CollabError::Structural(
                    "a mark span under an existing operation id has different content".into(),
                ))
            };
        }
        if !self.anchor_exists_in_prepare(&span.start, operation_id, causal)
            || !self.anchor_exists_in_prepare(&span.end, operation_id, causal)
        {
            return Err(CollabError::InvalidAnchor);
        }
        self.invalidate_canonical_cache();
        self.mark_positions.insert(operation_id, self.marks.len());
        self.marks.push(MarkRecord { operation_id, span });
        Ok(())
    }

    pub fn anchor_at(
        &self,
        scalar_index: usize,
        association: AnchorAssociation,
    ) -> Result<TextAnchor> {
        // SPEC-005 section 7: left origin is the visible atom immediately to
        // the left (or START); right origin is the next atom after it in the
        // complete logical order INCLUDING tombstones (or END). E3: the left
        // atom is found by descending the cached visible counts and the right
        // atom is the next scalar of its segment or the tree successor's head:
        // `O(log segments)`, no order materialization.
        if scalar_index > self.scalar_len() {
            return Err(CollabError::InvalidRange);
        }
        let (left, right) = if scalar_index == 0 {
            (AtomRef::Start, self.first_complete_atom())
        } else {
            let (node, offset) = self
                .visible_scalar_position(scalar_index - 1)
                .expect("index below the visible total");
            let left_atom = AtomId::new(self.segments.node(node).run_id, offset);
            (
                AtomRef::Atom(left_atom),
                self.complete_atom_after(node, offset),
            )
        };
        Ok(TextAnchor {
            text_id: self.text_id,
            left,
            right,
            association,
        })
    }

    /// Anchor pair for a half-open visible mark range `[start, end)` under a
    /// boundary mode (SPEC-005 section 13.1). E5 inherent surface parity: the
    /// mode-to-association mapping and the range check are identical to
    /// `RTextState::anchors_for_mark_range`; `Explicit` falls back to
    /// Fixed-style edges when a range is lowered without explicit
    /// associations, matching both other models.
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
        match anchor.association {
            // Resolves immediately AFTER `left`, before atoms later inserted
            // into the gap: count visible atoms at or before `left`. E3: the
            // atom-to-segment map locates the segment and the visible prefix
            // is accumulated on the climb to the root: `O(log segments)`.
            // E4: a purged endpoint first resolves through the redirect table
            // to its surviving LEFT boundary (SPEC-005 section 11.1).
            AnchorAssociation::BeforeConcurrent => {
                let left = self
                    .resolve_left_boundary(anchor.left)
                    .map_err(|_| CollabError::InvalidAnchor)?;
                match left {
                    AtomRef::Start => Ok(0),
                    AtomRef::End => Ok(self.scalar_len()),
                    AtomRef::Atom(id) => {
                        let node = self
                            .segments
                            .node_containing(id.run_id, id.scalar_offset)
                            .ok_or(CollabError::InvalidAnchor)?;
                        let own = usize::from(!self.segments.node(node).deleted);
                        Ok(self.visible_count_before_atom(node, id.scalar_offset) + own)
                    }
                }
            }
            // Resolves immediately BEFORE `right`, after atoms later inserted
            // into the gap: count visible atoms strictly before `right`. E4:
            // a purged endpoint resolves through its surviving RIGHT boundary.
            AnchorAssociation::AfterConcurrent => {
                let right = self
                    .resolve_right_boundary(anchor.right)
                    .map_err(|_| CollabError::InvalidAnchor)?;
                match right {
                    AtomRef::Start => Ok(0),
                    AtomRef::End => Ok(self.scalar_len()),
                    AtomRef::Atom(id) => {
                        let node = self
                            .segments
                            .node_containing(id.run_id, id.scalar_offset)
                            .ok_or(CollabError::InvalidAnchor)?;
                        Ok(self.visible_count_before_atom(node, id.scalar_offset))
                    }
                }
            }
        }
    }

    /// Resolves a half-open range `[start, end)` to visible scalar offsets.
    /// Two endpoints anchored in one gap form a collapsed range. Under Fixed
    /// boundaries (SPEC-005 section 13.1) text later inserted into that gap
    /// resolves the start after it and the end before it; the range stays a
    /// valid collapsed reference (SPEC-005 section 11, SPEC-010) at the end
    /// position. Crossed endpoints anchored in different gaps are invalid:
    /// endpoints created in order can never cross from separate gaps.
    pub fn resolve_range_scalars(
        &self,
        start: &TextAnchor,
        end: &TextAnchor,
    ) -> Result<(usize, usize)> {
        let start_scalar = self.resolve_anchor_scalar(start)?;
        let end_scalar = self.resolve_anchor_scalar(end)?;
        if start_scalar <= end_scalar {
            return Ok((start_scalar, end_scalar));
        }
        if start.left == end.left && start.right == end.right {
            return Ok((end_scalar, end_scalar));
        }
        Err(CollabError::InvalidRange)
    }

    /// Exact atom intervals covering the visible scalars `[start, end)`,
    /// coalesced per run in `(run_id, start_scalar)` order — the lowering of a
    /// public `DeleteRange` command (SPEC-005 section 10). E5 inherent surface
    /// parity: the range check, the AtomId sort, and the coalescing are
    /// identical to `RTextState::delete_intervals_for_visible_range`; only the
    /// atom collection differs, descending the segment index to the range
    /// start and walking successor segments in `O(log segments + range)`
    /// instead of materializing the whole visible atom vector.
    pub fn delete_intervals_for_visible_range(
        &self,
        start_scalar: usize,
        end_scalar: usize,
    ) -> Result<Vec<AtomInterval>> {
        if start_scalar >= end_scalar || end_scalar > self.scalar_len() {
            return Err(CollabError::InvalidRange);
        }
        let mut atoms: Vec<AtomId> = Vec::with_capacity(end_scalar - start_scalar);
        let (mut node, mut offset) = self
            .visible_scalar_position(start_scalar)
            .expect("range start below the visible total");
        let mut remaining = end_scalar - start_scalar;
        loop {
            let segment = self.segments.node(node);
            if !segment.deleted {
                let available = (segment.end_scalar() - offset) as usize;
                let take = available.min(remaining) as u32;
                atoms.extend((offset..offset + take).map(|o| AtomId::new(segment.run_id, o)));
                remaining -= take as usize;
                if remaining == 0 {
                    break;
                }
            }
            node = self
                .segments
                .successor(node)
                .expect("range end within the visible total");
            offset = self.segments.node(node).start_scalar;
        }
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

    // -- E3 anchor machinery over the segment index ---------------------------

    /// First atom of the complete logical order (tombstones included), or END
    /// when the document holds no atoms: the leftmost segment's head scalar.
    fn first_complete_atom(&self) -> AtomRef {
        match self.segments.root {
            None => AtomRef::End,
            Some(root) => {
                let node = self.segments.node(self.segments.leftmost(root));
                AtomRef::Atom(AtomId::new(node.run_id, node.start_scalar))
            }
        }
    }

    /// The atom immediately after `(node, offset)` in the complete logical
    /// order (tombstones included), or END: the next scalar of the same
    /// segment, or the in-order successor segment's first scalar.
    fn complete_atom_after(&self, node_id: usize, offset: u32) -> AtomRef {
        let node = self.segments.node(node_id);
        if offset + 1 < node.end_scalar() {
            return AtomRef::Atom(AtomId::new(node.run_id, offset + 1));
        }
        match self.segments.successor(node_id) {
            Some(next) => {
                let next = self.segments.node(next);
                AtomRef::Atom(AtomId::new(next.run_id, next.start_scalar))
            }
            None => AtomRef::End,
        }
    }

    /// Segment node and absolute run offset of the visible scalar at `index`,
    /// found by descending the cached visible subtree counts: `O(log
    /// segments)`. `None` when `index` is not below the visible total.
    fn visible_scalar_position(&self, index: usize) -> Option<(usize, u32)> {
        if index >= self.segments.counts().visible_atoms {
            return None;
        }
        let mut remaining = index;
        let mut current = self.segments.root?;
        loop {
            let node = self.segments.node(current);
            let left = self.segments.subtree_counts(node.left);
            if remaining < left.visible_atoms {
                current = node.left.get().expect("left subtree holds visible scalars");
                continue;
            }
            remaining -= left.visible_atoms;
            let own_visible = if node.deleted {
                0
            } else {
                node.scalar_count as usize
            };
            if remaining < own_visible {
                return Some((current, node.start_scalar + remaining as u32));
            }
            remaining -= own_visible;
            current = node.right.get().expect("index within subtree");
        }
    }

    /// Number of visible atoms strictly before atom `(node_id, offset)` in the
    /// complete order: the segment's left subtree plus its own visible prefix,
    /// then every left-side contribution collected on the climb to the root.
    /// `O(log segments)` expected (one root path).
    fn visible_count_before_atom(&self, node_id: usize, offset: u32) -> usize {
        let node = self.segments.node(node_id);
        debug_assert!(
            offset >= node.start_scalar && offset < node.end_scalar(),
            "atom offset outside its segment"
        );
        let mut count = self.segments.subtree_counts(node.left).visible_atoms;
        if !node.deleted {
            count += (offset - node.start_scalar) as usize;
        }
        let mut current = node_id;
        while let Some(parent) = self.segments.node(current).parent.get() {
            if self.segments.node(parent).right == Link::some(current) {
                let parent_node = self.segments.node(parent);
                count += self.segments.subtree_counts(parent_node.left).visible_atoms;
                if !parent_node.deleted {
                    count += parent_node.scalar_count as usize;
                }
            }
            current = parent;
        }
        count
    }

    /// Number of atoms (visible and tombstoned) strictly before atom
    /// `(node_id, offset)` in the complete order: the segment's left subtree
    /// plus its own prefix, then every left-side contribution collected on the
    /// climb to the root. `O(log segments)` expected (one root path).
    fn complete_count_before_atom(&self, node_id: usize, offset: u32) -> usize {
        let node = self.segments.node(node_id);
        debug_assert!(
            offset >= node.start_scalar && offset < node.end_scalar(),
            "atom offset outside its segment"
        );
        let mut count = self.segments.subtree_counts(node.left).atoms;
        count += (offset - node.start_scalar) as usize;
        let mut current = node_id;
        while let Some(parent) = self.segments.node(current).parent.get() {
            if self.segments.node(parent).right == Link::some(current) {
                let parent_node = self.segments.node(parent);
                count += self.segments.subtree_counts(parent_node.left).atoms;
                count += parent_node.scalar_count as usize;
            }
            current = parent;
        }
        count
    }

    /// The ranges of the visible text that carry a value of the mark `key`, as `(start, end, value)`
    /// in scalar indexes, maximal for equal values (SPEC-005 sections 13.2 and 13.4).
    ///
    /// The winner of an interval follows ADR-0024 decision 4: among the spans of `key` that cover
    /// it, the causally maximal ones (no other covering span happens after them under `causal`) are
    /// considered, and the greatest OperationId of those wins. A Clear that wins leaves the
    /// interval without a value. A span whose anchors do not resolve, or resolve to an empty range,
    /// is ignored.
    ///
    /// E3: each span boundary resolves through the segment index in `O(log segments)` and a
    /// boundary sweep with an active-span map emits the maximal ranges, so the sweep never walks
    /// the visible scalars. The winner is chosen once per boundary, the only places where the
    /// active set changes: `O(m)` happens-before queries when the greatest span is maximal, and
    /// `O(m^2)` in the worst case, for `m` active spans.
    pub fn projected_mark_ranges(
        &self,
        key: &str,
        causal: &impl CausalContext,
    ) -> Vec<(usize, usize, CanonicalValue)> {
        let len = self.scalar_len();
        let mut covering: Vec<(usize, usize, OperationId, Option<&CanonicalValue>)> = Vec::new();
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
            let start = start.min(len);
            let end = end.min(len);
            if start >= end {
                continue;
            }
            let value = match &mark.span.value {
                MarkValue::Clear => None,
                MarkValue::Set(value) => Some(value),
            };
            covering.push((start, end, mark.operation_id, value));
        }

        let mut boundaries: Vec<usize> = covering
            .iter()
            .flat_map(|&(start, end, _, _)| [start, end])
            .collect();
        boundaries.sort_unstable();
        boundaries.dedup();
        let mut by_start: Vec<usize> = (0..covering.len()).collect();
        by_start.sort_unstable_by_key(|&span| covering[span].0);
        let mut by_end: Vec<usize> = (0..covering.len()).collect();
        by_end.sort_unstable_by_key(|&span| covering[span].1);

        let mut ranges: Vec<(usize, usize, CanonicalValue)> = Vec::new();
        let mut active: BTreeMap<OperationId, Option<&CanonicalValue>> = BTreeMap::new();
        let mut start_cursor = 0usize;
        let mut end_cursor = 0usize;
        for (index, &boundary) in boundaries.iter().enumerate() {
            while end_cursor < by_end.len() && covering[by_end[end_cursor]].1 == boundary {
                active.remove(&covering[by_end[end_cursor]].2);
                end_cursor += 1;
            }
            while start_cursor < by_start.len() && covering[by_start[start_cursor]].0 == boundary {
                let (_, _, operation_id, value) = covering[by_start[start_cursor]];
                active.insert(operation_id, value);
                start_cursor += 1;
            }
            let Some(&next) = boundaries.get(index + 1) else {
                break;
            };
            // Every boundary is the start or the end of a span, so the active set changed here and
            // the winner of [boundary, next) is chosen again.
            if let Some(value) = causal_winner(&active, causal) {
                match ranges.last_mut() {
                    Some((_, end, last)) if *end == boundary && *last == *value => *end = next,
                    _ => ranges.push((boundary, next, value.clone())),
                }
            }
        }
        ranges
    }

    /// Read-only projection of visible mark spans for `key` together with the effective left and
    /// right boundary `AnchorAssociation`s of each span (`ADR-0026` successor seeding). Does not
    /// alter canonical bytes or any existing projection path.
    #[allow(clippy::type_complexity)]
    pub fn projected_mark_spans_with_associations(
        &self,
        key: &str,
        causal: &impl CausalContext,
    ) -> Vec<(
        usize,
        usize,
        CanonicalValue,
        AnchorAssociation,
        AnchorAssociation,
    )> {
        let len = self.scalar_len();
        #[allow(clippy::type_complexity)]
        let mut covering: Vec<(
            usize,
            usize,
            OperationId,
            Option<&CanonicalValue>,
            AnchorAssociation,
            AnchorAssociation,
        )> = Vec::new();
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
            let start = start.min(len);
            let end = end.min(len);
            if start >= end {
                continue;
            }
            let value = match &mark.span.value {
                MarkValue::Clear => None,
                MarkValue::Set(value) => Some(value),
            };
            covering.push((
                start,
                end,
                mark.operation_id,
                value,
                mark.span.start.association,
                mark.span.end.association,
            ));
        }

        let winner_at_gap = |gap: usize| -> Option<&CanonicalValue> {
            let mut gap_active: BTreeMap<OperationId, Option<&CanonicalValue>> = BTreeMap::new();
            for &(s, e, op, val, s_assoc, e_assoc) in &covering {
                let covers_left =
                    s < gap || (s == gap && s_assoc == AnchorAssociation::BeforeConcurrent);
                let covers_right =
                    gap < e || (gap == e && e_assoc == AnchorAssociation::AfterConcurrent);
                if covers_left && covers_right {
                    gap_active.insert(op, val);
                }
            }
            causal_winner(&gap_active, causal)
        };

        let mut boundaries: Vec<usize> = covering
            .iter()
            .flat_map(|&(start, end, _, _, _, _)| [start, end])
            .collect();
        boundaries.sort_unstable();
        boundaries.dedup();
        let mut by_start: Vec<usize> = (0..covering.len()).collect();
        by_start.sort_unstable_by_key(|&span| covering[span].0);
        let mut by_end: Vec<usize> = (0..covering.len()).collect();
        by_end.sort_unstable_by_key(|&span| covering[span].1);

        let mut spans: Vec<(
            usize,
            usize,
            CanonicalValue,
            AnchorAssociation,
            AnchorAssociation,
        )> = Vec::new();
        let mut active: BTreeMap<OperationId, Option<&CanonicalValue>> = BTreeMap::new();
        let mut start_cursor = 0usize;
        let mut end_cursor = 0usize;
        for (index, &boundary) in boundaries.iter().enumerate() {
            while end_cursor < by_end.len() && covering[by_end[end_cursor]].1 == boundary {
                active.remove(&covering[by_end[end_cursor]].2);
                end_cursor += 1;
            }
            while start_cursor < by_start.len() && covering[by_start[start_cursor]].0 == boundary {
                let (_, _, operation_id, value, _, _) = covering[by_start[start_cursor]];
                active.insert(operation_id, value);
                start_cursor += 1;
            }
            let Some(&next) = boundaries.get(index + 1) else {
                break;
            };
            if let Some(value) = causal_winner(&active, causal) {
                let start_assoc = if winner_at_gap(boundary) == Some(value) {
                    AnchorAssociation::BeforeConcurrent
                } else {
                    AnchorAssociation::AfterConcurrent
                };
                let end_assoc = if winner_at_gap(next) == Some(value) {
                    AnchorAssociation::AfterConcurrent
                } else {
                    AnchorAssociation::BeforeConcurrent
                };
                match spans.last_mut() {
                    Some((_, end, last, _, last_end_assoc))
                        if *end == boundary
                            && *last == *value
                            && winner_at_gap(boundary) == Some(value) =>
                    {
                        *end = next;
                        *last_end_assoc = end_assoc;
                    }
                    _ => spans.push((boundary, next, value.clone(), start_assoc, end_assoc)),
                }
            }
        }
        spans
    }

    pub fn canonical_cbor(&self) -> Result<CborValue> {
        let runs = self
            .runs
            .values()
            .map(|entry| CanonicalTextRun {
                record: entry.to_run_record(),
                head_side: entry.head_side,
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

    pub fn canonical_bytes(&self) -> Result<Vec<u8>> {
        encode(&self.canonical_cbor()?).map_err(|error| CollabError::Codec(error.to_string()))
    }

    /// `canonical_bytes` through the mutation-invalidated cache. Returns a
    /// copy of the cached buffer; the first call after a mutation pays the
    /// encode, every later call is a memcpy. Concurrent first calls race
    /// benignly (both compute the same deterministic bytes).
    pub fn canonical_bytes_cached(&self) -> Result<Vec<u8>> {
        Ok(self.canonical_fragment_cached()?.as_bytes().to_vec())
    }

    /// The mutation-invalidated canonical fragment as a shared handle: a cache
    /// hit is an `Arc` clone, never a buffer copy, so splicing this text into
    /// a state encode writes its bytes exactly once in the final pass.
    pub fn canonical_fragment_cached(&self) -> Result<std::sync::Arc<CanonicalFragment>> {
        if let Some(fragment) = self.canonical_cache.get() {
            return Ok(std::sync::Arc::clone(fragment));
        }
        let fragment = CanonicalFragment::encode(&self.canonical_cbor()?)
            .map_err(|error| CollabError::Codec(error.to_string()))?;
        Ok(std::sync::Arc::clone(
            self.canonical_cache
                .get_or_init(|| std::sync::Arc::new(fragment)),
        ))
    }

    pub fn from_canonical_cbor(value: CborValue) -> Result<Self> {
        let decoded = decode_canonical_text(value)?;
        let mut state = Self::new(decoded.text_id);
        for CanonicalTextRun { record, head_side } in decoded.runs {
            let utf8 = String::from_utf8(record.utf8).map_err(|_| CollabError::InvalidUtf8)?;
            let run_id = record.run_id;
            let entry = RunEntry::new(
                run_id,
                record.left_origin,
                record.right_origin,
                utf8.into_boxed_str(),
                head_side,
            );
            if entry.scalar_count != record.scalar_count {
                return Err(CollabError::Structural(
                    "run scalar count does not match UTF-8 payload".into(),
                ));
            }
            if entry.scalar_count == 0 {
                return Err(CollabError::EmptyInsertRun);
            }
            if state.runs.contains_key(&run_id) {
                return Err(CollabError::Structural(
                    "snapshot text state contains duplicate run ids".into(),
                ));
            }
            let entry_scalars = u64::from(entry.scalar_count);
            state.run_segments.insert(
                run_id,
                smallvec![RunSegment {
                    start_scalar: 0,
                    scalar_count: entry.scalar_count,
                    deleted: false,
                }],
            );
            state.runs.insert(run_id, entry);
            state.total_scalars = state.total_scalars.saturating_add(entry_scalars);
        }
        for interval in decoded.deletions {
            let end = interval
                .start_scalar
                .checked_add(interval.scalar_count)
                .ok_or(CollabError::InvalidRange)?;
            let run_scalar_count = state
                .runs
                .get(&interval.run_id)
                .map(|entry| entry.scalar_count)
                .ok_or_else(|| {
                    CollabError::Structural("snapshot deletion references unknown atom".into())
                })?;
            if end > run_scalar_count {
                return Err(CollabError::Structural(
                    "snapshot deletion references unknown atom".into(),
                ));
            }
            state.mark_segment_range_deleted(interval.run_id, interval.start_scalar, end);
        }
        state.mark_positions = decoded
            .marks
            .iter()
            .enumerate()
            .map(|(position, mark)| (mark.operation_id, position))
            .collect();
        state.marks = decoded.marks;
        // The decoder proved that each entry names a run of exactly one U+FFFC scalar.
        state.inlines = decoded.inlines;
        state.validate_decoded_state()?;
        // Decode is inherently linear in the document: placing every run, in an order in which
        // each run follows the runs of its origins, seeds the segment index.
        state.rebuild_segment_index()?;
        state.validate_origin_order()?;
        Ok(state)
    }

    /// SPEC-005 section 5.1 for every run of a decoded snapshot (RM4.7 review fix, X3): the left
    /// origin occurs before the right origin in the rebuilt order, with the origins resolved as an
    /// admission resolves them. Needs the rebuilt index, so it runs after the rebuild.
    fn validate_origin_order(&self) -> Result<()> {
        for entry in self.runs.values() {
            let left = self
                .resolve_left_boundary(entry.left_origin)
                .map_err(|_| unknown_origin())?;
            let right = self
                .resolve_right_boundary(entry.right_origin)
                .map_err(|_| unknown_origin())?;
            if self.complete_rank(left) >= self.complete_rank(right) {
                return Err(CollabError::Structural(
                    "snapshot run has a left origin that does not precede its right origin".into(),
                ));
            }
        }
        Ok(())
    }

    fn validate_decoded_state(&self) -> Result<()> {
        for entry in self.runs.values() {
            if !self.atom_ref_exists(entry.left_origin) || !self.atom_ref_exists(entry.right_origin)
            {
                return Err(CollabError::Structural(
                    "snapshot atom references unknown origin or parent".into(),
                ));
            }
        }
        // Every run must hang from the text root through head parents. A run
        // whose parent chain cycles (including a run parented on its own
        // atoms) is unreachable by the order rebuild: it would be hashed but
        // never ordered or visible, and later lookups would panic.
        let mut rooted = BTreeSet::new();
        for &start in self.runs.keys() {
            let mut path = BTreeSet::new();
            let mut current = start;
            loop {
                if rooted.contains(&current) {
                    break;
                }
                if !path.insert(current) {
                    return Err(CollabError::Structural(
                        "snapshot run is not reachable from the text root".into(),
                    ));
                }
                match self.runs[&current].head_parent() {
                    AtomRef::Start | AtomRef::End => break,
                    AtomRef::Atom(parent) => current = parent.run_id,
                }
            }
            rooted.extend(path);
        }
        for mark in &self.marks {
            if !self.atom_ref_exists(mark.span.start.left)
                || !self.atom_ref_exists(mark.span.start.right)
                || !self.atom_ref_exists(mark.span.end.left)
                || !self.atom_ref_exists(mark.span.end.right)
            {
                return Err(CollabError::Structural(
                    "snapshot mark references unknown anchor atom".into(),
                ));
            }
        }
        Ok(())
    }

    // -- Run-table identity helpers ------------------------------------------

    fn atom_exists(&self, id: AtomId) -> bool {
        self.runs
            .get(&id.run_id)
            .is_some_and(|entry| id.scalar_offset < entry.scalar_count)
    }

    fn atom_ref_exists(&self, atom_ref: AtomRef) -> bool {
        match atom_ref {
            AtomRef::Start | AtomRef::End => true,
            AtomRef::Atom(id) => self.atom_exists(id),
        }
    }

    /// The implicit right-child chain successor of an atom inside its run.
    fn chain_next(&self, id: AtomId) -> Option<AtomId> {
        let entry = self.runs.get(&id.run_id)?;
        (id.scalar_offset + 1 < entry.scalar_count)
            .then(|| AtomId::new(id.run_id, id.scalar_offset + 1))
    }

    /// Every atom of a run shares the run's right origin (`apply_insert_run`
    /// assigns it to the head and to every chain atom), resolved through the
    /// redirect table when compaction purged the original (E4: the surviving
    /// boundary stands in for ordering, per the SPEC-011 equivalence
    /// promise). Identity for live origins.
    fn resolved_right_origin_of(&self, id: AtomId) -> AtomRef {
        let origin = self
            .runs
            .get(&id.run_id)
            .expect("run of ordered atom")
            .right_origin;
        self.resolve_right_boundary(origin)
            .expect("admitted origins resolve through the redirect table")
    }

    fn heads_at(&self, parent: AtomRef, side: Side) -> &[OperationId] {
        self.head_children
            .get(&(parent, side))
            .map(SmallVec::as_slice)
            .unwrap_or(&[])
    }

    fn index_head(&mut self, parent: AtomRef, side: Side, run_id: OperationId) -> usize {
        if self
            .head_children
            .get(&(parent, side))
            .is_none_or(SmallVec::is_empty)
        {
            self.head_children
                .entry((parent, side))
                .or_default()
                .push(run_id);
            return 0;
        }
        match side {
            Side::Left => {
                let at = self.heads_at(parent, Side::Left).partition_point(|&sib| {
                    if sib == run_id {
                        return false;
                    }
                    probe!(steps);
                    sib < run_id
                });
                let children = self
                    .head_children
                    .get_mut(&(parent, Side::Left))
                    .expect("checked non-empty");
                if children.get(at) != Some(&run_id) {
                    children.insert(at, run_id);
                }
                at
            }
            Side::Right => {
                let placed = AtomId::new(run_id, 0);
                let placed_origin = self.right_origin_record(placed);
                let placed_rank = self.right_origin_rank(placed);
                let placed_key = Self::right_traversal_key(placed_rank, placed);
                let at = self
                    .heads_at(parent, Side::Right)
                    .partition_point(|&sib_run_id| {
                        if sib_run_id == run_id {
                            return false;
                        }
                        probe!(steps);
                        let sib = AtomId::new(sib_run_id, 0);
                        self.right_key_with_known(sib, placed_origin, placed_rank) < placed_key
                    });
                let children = self
                    .head_children
                    .get_mut(&(parent, Side::Right))
                    .expect("checked non-empty");
                if children.get(at) != Some(&run_id) {
                    children.insert(at, run_id);
                }
                at
            }
        }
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
                if self.atom_exists(id) {
                    causal.operation_happens_before(id.run_id, operation_id)
                } else {
                    // E4: an atom covered by a compaction redirect belongs to
                    // compacted history, which precedes every post-snapshot
                    // operation (SPEC-011: readiness without replaying
                    // compacted ancestors), so the causal callback — which
                    // cannot know purged runs — is not consulted.
                    self.redirects.contains_key(&id)
                }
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

    /// Whether `parent` has any right-side child (indexed head or implicit
    /// chain successor) that exists in the prepare version of `current`.
    /// Callers pass the redirect-RESOLVED boundary (E4), so the check runs on
    /// the physically present parent; for live origins that is the identity.
    fn has_prepare_right_child(
        &self,
        parent: AtomRef,
        current: OperationId,
        causal: &impl CausalContext,
    ) -> bool {
        if self
            .heads_at(parent, Side::Right)
            .iter()
            .any(|run_id| causal.operation_happens_before(*run_id, current))
        {
            return true;
        }
        if let AtomRef::Atom(id) = parent {
            if self.chain_next(id).is_some() {
                return causal.operation_happens_before(id.run_id, current);
            }
        }
        false
    }

    // -- E4 compaction-redirect groundwork -------------------------------------

    /// Installs an atom-boundary compaction redirect (SPEC-005 section 11.1;
    /// SPEC-011 "Anchor redirects"): `source` is an atom purged from physical
    /// storage by compaction, `as_left` its equivalent surviving boundary when
    /// used as a LEFT anchor/origin endpoint, and `as_right` when used as a
    /// RIGHT endpoint.
    ///
    /// E4 groundwork: this is the producer seam. The real producer is the
    /// SPEC-011 snapshot/compaction pipeline (post-E5), which emits redirects
    /// while purging compacted tombstone detail; nothing inside `collab-text`
    /// produces redirects yet, and canonical bytes never include them (the
    /// canonical contract is frozen — a purged run is absent from the
    /// snapshot the redirect rides in, not from this state's run table).
    ///
    /// Rejected installs (E5 hardening of the E4 review findings 3 and 4): a
    /// `source` belonging to a LIVE admitted run at ANY offset (an in-range
    /// offset is a live atom, and an out-of-range offset would flip
    /// `run_is_compacted` to true for a live run), a duplicate `source`, a
    /// `source` whose offset does not extend the purged run's coverage as a
    /// contiguous prefix from scalar 0 (compaction purges whole runs, so the
    /// SPEC-011 producer emits one redirect per atom in ascending offset
    /// order; the enforced prefix bounds redirect coverage to the purged
    /// run's original scalar range and makes the delete-coverage check a
    /// structural invariant instead of producer discipline), a sentinel
    /// target on the wrong side (`as_left` must not be END, `as_right` must
    /// not be START), and targets whose redirect chains do not already
    /// terminate at a surviving boundary — which makes cycles unrepresentable
    /// and keeps every stored chain resolvable within the resolution bound.
    pub fn install_compaction_redirect(
        &mut self,
        source: AtomId,
        as_left: AtomRef,
        as_right: AtomRef,
    ) -> Result<()> {
        self.invalidate_canonical_cache();
        if self.runs.contains_key(&source.run_id) {
            return Err(CollabError::Structural(
                "compaction redirect source references a live admitted run".into(),
            ));
        }
        if self.redirects.contains_key(&source) {
            return Err(CollabError::Structural(
                "compaction redirect source is already redirected".into(),
            ));
        }
        let covered = self
            .redirects
            .range(AtomId::new(source.run_id, 0)..=AtomId::new(source.run_id, u32::MAX))
            .count() as u32;
        if source.scalar_offset != covered {
            return Err(CollabError::Structural(
                "compaction redirect sources must cover a purged run as a contiguous prefix".into(),
            ));
        }
        if as_left == AtomRef::End || as_right == AtomRef::Start {
            return Err(CollabError::Structural(
                "compaction redirect sentinel target points across the boundary".into(),
            ));
        }
        self.resolve_boundary(as_left, Side::Left)?;
        self.resolve_boundary(as_right, Side::Right)?;
        self.redirects
            .insert(source, AtomRedirect { as_left, as_right });
        Ok(())
    }

    /// Resolves an atom reference for use as a LEFT anchor/origin boundary:
    /// identity for sentinels and live atoms, a bounded redirect-chain walk
    /// for purged atoms. `UnknownAtom` when the reference is neither live nor
    /// redirected (a dangling reference past the retention promise).
    fn resolve_left_boundary(&self, atom_ref: AtomRef) -> Result<AtomRef> {
        self.resolve_boundary(atom_ref, Side::Left)
    }

    /// Resolves an atom reference for use as a RIGHT anchor/origin boundary.
    fn resolve_right_boundary(&self, atom_ref: AtomRef) -> Result<AtomRef> {
        self.resolve_boundary(atom_ref, Side::Right)
    }

    /// Bounded redirect-chain resolution (SPEC-011: chains MUST be bounded
    /// during resolution). Install-time validation makes cycles
    /// unrepresentable, so the bound is defensive.
    fn resolve_boundary(&self, atom_ref: AtomRef, side: Side) -> Result<AtomRef> {
        let mut current = atom_ref;
        let mut steps = 0usize;
        loop {
            match current {
                AtomRef::Start | AtomRef::End => return Ok(current),
                AtomRef::Atom(id) if self.atom_exists(id) => return Ok(current),
                AtomRef::Atom(id) => {
                    let redirect = self.redirects.get(&id).ok_or(CollabError::UnknownAtom)?;
                    current = match side {
                        Side::Left => redirect.as_left,
                        Side::Right => redirect.as_right,
                    };
                    steps += 1;
                    if steps > self.redirects.len() {
                        return Err(CollabError::Structural(
                            "compaction redirect chain exceeds the resolution bound".into(),
                        ));
                    }
                }
            }
        }
    }

    /// Whether compaction redirects cover any atom of `run_id`, i.e. the run
    /// was purged from physical storage before this state could admit it.
    fn run_is_compacted(&self, run_id: OperationId) -> bool {
        self.redirects
            .range(AtomId::new(run_id, 0)..=AtomId::new(run_id, u32::MAX))
            .next()
            .is_some()
    }

    /// Whether the redirect table covers EVERY atom of `run_id` in
    /// `start..end`, i.e. the whole deletion interval was purged.
    fn interval_fully_compacted(&self, run_id: OperationId, start: u32, end: u32) -> bool {
        let covered = self
            .redirects
            .range(AtomId::new(run_id, start)..AtomId::new(run_id, end))
            .count();
        covered == (end - start) as usize
    }

    // -- Deletion identity layer ---------------------------------------------

    fn is_deleted(&self, id: AtomId) -> bool {
        self.segment_for_atom(id)
            .is_some_and(|segment| segment.deleted)
    }

    /// Per-run deletion-state lookup: binary search of the run's coalesced
    /// span list.
    fn segment_for_atom(&self, id: AtomId) -> Option<&RunSegment> {
        let segments = self.run_segments.get(&id.run_id)?;
        let index = segments.partition_point(|segment| {
            segment.start_scalar + segment.scalar_count <= id.scalar_offset
        });
        segments
            .get(index)
            .filter(|segment| segment.start_scalar <= id.scalar_offset)
    }

    /// Marks `start..end` of a run deleted by splicing the deletion interval
    /// into the run's coalesced span list (E4, replacing the earlier
    /// `O(run scalars)` full rebuild): locating the touched window is a
    /// binary search, the replacement is at most three spans, and absorbing
    /// deleted window edges plus deleted untouched neighbors keeps span
    /// maximality by construction. `O(log spans + touched spans)` plus the
    /// backing vector's tail move; idempotent over already-deleted coverage.
    /// Run records themselves are never touched.
    fn mark_segment_range_deleted(&mut self, run_id: OperationId, start: u32, end: u32) {
        debug_assert!(start < end, "empty deletion range");
        let spans = self
            .run_segments
            .get_mut(&run_id)
            .expect("segments of admitted run");
        // Window of spans intersecting [start, end): the span list is a
        // contiguous partition of the run, so the window is one slice.
        let first = spans.partition_point(|span| span.end_scalar() <= start);
        let mut last = first;
        while last < spans.len() && spans[last].start_scalar < end {
            last += 1;
        }
        debug_assert!(first < last, "deletion range misses its run coverage");
        // The deleted middle piece: [start, end) widened over deleted window
        // edges, then over deleted untouched neighbors (coalescing).
        let mut splice_from = first;
        let mut splice_to = last;
        let mut middle_start = if spans[first].deleted {
            spans[first].start_scalar
        } else {
            start
        };
        let mut middle_end = if spans[last - 1].deleted {
            spans[last - 1].end_scalar()
        } else {
            end
        };
        if middle_start == spans[first].start_scalar && first > 0 && spans[first - 1].deleted {
            splice_from = first - 1;
            middle_start = spans[first - 1].start_scalar;
        }
        if middle_end == spans[last - 1].end_scalar() && last < spans.len() && spans[last].deleted {
            splice_to = last + 1;
            middle_end = spans[last].end_scalar();
        }
        // At most three replacement spans: a surviving visible prefix of the
        // first window span, the deleted middle, and a surviving visible
        // suffix of the last window span.
        let window_start = spans[splice_from].start_scalar;
        let window_end = spans[splice_to - 1].end_scalar();
        let prefix = (window_start < middle_start).then_some(RunSegment {
            start_scalar: window_start,
            scalar_count: middle_start - window_start,
            deleted: false,
        });
        let middle = RunSegment {
            start_scalar: middle_start,
            scalar_count: middle_end - middle_start,
            deleted: true,
        };
        let suffix = (middle_end < window_end).then_some(RunSegment {
            start_scalar: middle_end,
            scalar_count: window_end - middle_end,
            deleted: false,
        });
        // Equivalent to `Vec::splice(splice_from..splice_to, replacement)`;
        // `SmallVec` offers no `splice`, so the removal and the in-place
        // insertion are spelled out. `replacement` is fully materialized from
        // local values before the drain, so the two-step form is identical.
        let replacement: SmallVec<[RunSegment; 3]> = prefix
            .into_iter()
            .chain(Some(middle))
            .chain(suffix)
            .collect();
        spans.drain(splice_from..splice_to);
        spans.insert_many(splice_from, replacement);
    }

    /// Tombstoned scalars as coalesced `[run_id, start_scalar, count]`
    /// intervals ordered by `(run_id, start_scalar)`: exactly the deleted
    /// spans of the per-run deletion lists in run-table order. Canonical
    /// bytes never read the derived global segment index.
    fn deletion_intervals(&self) -> Vec<AtomInterval> {
        let mut intervals = Vec::new();
        for (run_id, segments) in &self.run_segments {
            for segment in segments.iter().filter(|segment| segment.deleted) {
                intervals.push(AtomInterval {
                    run_id: *run_id,
                    start_scalar: segment.start_scalar,
                    scalar_count: segment.scalar_count,
                });
            }
        }
        intervals
    }

    /// The visible scalars `[start_scalar, end_scalar)` as intervals of their runs, in document
    /// order (undo, roadmap step 3). Unlike `delete_intervals_for_visible_range`, the intervals
    /// are not sorted by identity: their concatenation is the visible text of the range.
    pub fn visible_pieces(
        &self,
        start_scalar: usize,
        end_scalar: usize,
    ) -> Result<Vec<AtomInterval>> {
        if start_scalar >= end_scalar || end_scalar > self.scalar_len() {
            return Err(CollabError::InvalidRange);
        }
        let mut intervals: Vec<AtomInterval> = Vec::new();
        let (mut node, mut offset) = self
            .visible_scalar_position(start_scalar)
            .expect("range start below the visible total");
        let mut remaining = end_scalar - start_scalar;
        loop {
            let segment = self.segments.node(node);
            if !segment.deleted {
                let available = (segment.end_scalar() - offset) as usize;
                let take = available.min(remaining) as u32;
                match intervals.last_mut() {
                    Some(last)
                        if last.run_id == segment.run_id
                            && last.start_scalar + last.scalar_count == offset =>
                    {
                        last.scalar_count += take;
                    }
                    _ => intervals.push(AtomInterval {
                        run_id: segment.run_id,
                        start_scalar: offset,
                        scalar_count: take,
                    }),
                }
                remaining -= take as usize;
                if remaining == 0 {
                    break;
                }
            }
            node = self
                .segments
                .successor(node)
                .expect("range end within the visible total");
            offset = self.segments.node(node).start_scalar;
        }
        Ok(intervals)
    }

    /// The scalars of one interval of a run, deleted or not: what an undo inserts again.
    pub fn interval_text(&self, interval: &AtomInterval) -> Option<String> {
        let entry = self.runs.get(&interval.run_id)?;
        let end = interval.start_scalar.checked_add(interval.scalar_count)?;
        if end > entry.scalar_count {
            return None;
        }
        Some(entry.scalars_utf8(interval.start_scalar, end).to_owned())
    }

    /// The payload of the inline atom that the run `run_id` is, or `None` for a run of text.
    pub fn inline_payload(&self, run_id: OperationId) -> Option<(InlineKind, CanonicalValue)> {
        self.inlines
            .get(&run_id)
            .map(|record| (record.kind, record.value.clone()))
    }

    /// The visible parts of one interval of a run as `(visible scalar index, scalar count)`, one
    /// per segment of the interval that is not deleted. Text that another run inserted between
    /// two scalars of the interval is never inside one of these parts.
    pub fn visible_ranges_of_interval(&self, interval: &AtomInterval) -> Vec<(usize, usize)> {
        let mut ranges = Vec::new();
        let end = interval.start_scalar.saturating_add(interval.scalar_count);
        let mut offset = interval.start_scalar;
        while offset < end {
            let Some(node_id) = self.segments.node_containing(interval.run_id, offset) else {
                break;
            };
            let node = self.segments.node(node_id);
            let stop = node.end_scalar().min(end);
            if !node.deleted {
                ranges.push((
                    self.visible_count_before_atom(node_id, offset),
                    (stop - offset) as usize,
                ));
            }
            offset = stop;
        }
        ranges
    }

    /// Surviving (non-deleted) scalar intervals of `run_id`, coalesced in
    /// ascending `start_scalar` order, read directly from the run's deletion
    /// span list in `O(log runs + spans_in_run)`.
    pub fn visible_intervals_for_run(&self, run_id: OperationId) -> Vec<AtomInterval> {
        let Some(segments) = self.run_segments.get(&run_id) else {
            return Vec::new();
        };
        segments
            .iter()
            .filter(|segment| !segment.deleted)
            .map(|segment| AtomInterval {
                run_id,
                start_scalar: segment.start_scalar,
                scalar_count: segment.scalar_count,
            })
            .collect()
    }

    // -- Complete order (tree-derived reads, incremental placement for rebuilds) --

    /// The complete logical order (tombstones included), read from the maintained
    /// segment index. Linear in atoms because the result is; no FugueMax
    /// computation happens here. Test support: the reference that it is compared
    /// with is `spec_order`.
    #[cfg(any(test, feature = "reference-order"))]
    fn complete_atom_order(&self) -> Vec<AtomId> {
        let mut out = Vec::with_capacity(self.segments.counts().atoms);
        for id in self.segments.iter_in_order() {
            let node = self.segments.node(id);
            out.extend(
                (node.start_scalar..node.end_scalar())
                    .map(|offset| AtomId::new(node.run_id, offset)),
            );
        }
        out
    }

    /// Rebuilds the segment index from the run table by placing the runs one at a
    /// time with the routines of the live path (RM4.7 review fix, X1): the
    /// placement of an insert whose origins resolve through compaction redirects,
    /// and the decode seed.
    ///
    /// The order of a rebuilt text is therefore the order of a replica that
    /// applied the same runs live, by construction, not by a second derivation of
    /// SPEC-005 section 8: the right-sibling rule ranks the right origins of the
    /// siblings by their positions in the complete order, and a rebuild has to
    /// have placed both origins before it ranks them. The runs are placed in an
    /// order in which every run follows the runs that own its resolved left and
    /// right origin atoms (Kahn's algorithm, ties by ascending run id); a missing
    /// origin run or a cycle among the origins is a structural error. Each run is
    /// indexed in the head index (rebuilt empty here, so a sibling is a run that
    /// has been placed already), placed uncontended or contended exactly as an
    /// insert places it, and left undeleted; the stored deletion intervals are
    /// applied last, with the routine of a live delete.
    fn rebuild_segment_index(&mut self) -> Result<()> {
        self.segment_index_rebuilds += 1;
        let order = self.placement_order()?;
        self.head_children.clear();
        self.segments = SegmentTree::new();
        for run_id in order {
            let (head_parent, head_side, widths) = {
                let entry = &self.runs[&run_id];
                let head_parent = match entry.head_side {
                    Side::Left => self.resolve_right_boundary(entry.right_origin),
                    Side::Right => self.resolve_left_boundary(entry.left_origin),
                }
                .map_err(|_| unknown_origin())?;
                (
                    head_parent,
                    entry.head_side,
                    RunWidths {
                        scalar_count: entry.scalar_count,
                        utf8_len: entry.utf8.len(),
                        utf16_len: entry.utf16_between(0, entry.scalar_count),
                    },
                )
            };
            let uncontended = self.head_slot_is_uncontended(head_parent, head_side);
            let head_pos = self.index_head(head_parent, head_side, run_id);
            if uncontended {
                self.place_uncontended_run(run_id, head_parent, head_side, widths);
            } else {
                self.place_contended_run(run_id, head_parent, head_side, Some(head_pos), widths);
            }
        }
        let deletions: Vec<(OperationId, u32, u32)> = self
            .run_segments
            .iter()
            .flat_map(|(run_id, spans)| {
                spans
                    .iter()
                    .filter(|span| span.deleted)
                    .map(|span| (*run_id, span.start_scalar, span.end_scalar()))
            })
            .collect();
        for (run_id, start, end) in deletions {
            self.mark_tree_range_deleted(run_id, start, end);
        }
        Ok(())
    }

    /// The order in which `rebuild_segment_index` places the runs: Kahn's algorithm
    /// over "a run depends on the run of each of its resolved origin atoms", with
    /// the ready runs taken by ascending run id. An origin whose run is absent, and
    /// a cycle among the dependencies, are the structural errors that a decode
    /// reports for an orphaned or a cyclic origin.
    fn placement_order(&self) -> Result<Vec<OperationId>> {
        let mut pending: BTreeMap<OperationId, usize> = BTreeMap::new();
        let mut dependents: BTreeMap<OperationId, Vec<OperationId>> = BTreeMap::new();
        for (run_id, entry) in &self.runs {
            let mut dependencies: BTreeSet<OperationId> = BTreeSet::new();
            for (origin, side) in [
                (entry.left_origin, Side::Left),
                (entry.right_origin, Side::Right),
            ] {
                let resolved = self
                    .resolve_boundary(origin, side)
                    .map_err(|_| unknown_origin())?;
                if let AtomRef::Atom(atom) = resolved {
                    if !self.runs.contains_key(&atom.run_id) {
                        return Err(unknown_origin());
                    }
                    dependencies.insert(atom.run_id);
                }
            }
            pending.insert(*run_id, dependencies.len());
            for dependency in dependencies {
                dependents.entry(dependency).or_default().push(*run_id);
            }
        }
        let mut ready: BTreeSet<OperationId> = pending
            .iter()
            .filter(|(_, count)| **count == 0)
            .map(|(run_id, _)| *run_id)
            .collect();
        let mut order = Vec::with_capacity(self.runs.len());
        while let Some(run_id) = ready.pop_first() {
            order.push(run_id);
            for dependent in dependents.remove(&run_id).unwrap_or_default() {
                let count = pending
                    .get_mut(&dependent)
                    .expect("a dependent is a pending run");
                *count -= 1;
                if *count == 0 {
                    ready.insert(dependent);
                }
            }
        }
        if order.len() != self.runs.len() {
            return Err(CollabError::Structural(
                "snapshot run is not reachable from the text root".into(),
            ));
        }
        Ok(order)
    }

    // -- Test support ----------------------------------------------------------

    /// Number of full segment-index rebuilds performed so far (inserts through
    /// redirected origins and canonical decodes). Test support: local and
    /// remote editing paths, contended or not, must keep this at zero.
    #[doc(hidden)]
    pub fn segment_index_rebuilds(&self) -> u64 {
        self.segment_index_rebuilds
    }

    /// Verifies every segment-index invariant against ground truth. Test
    /// support (compiled for tests and for the `reference-order` feature only);
    /// panics on the first violation.
    ///
    /// Checked invariants: the in-order segment sequence expands to exactly
    /// the order of the pairwise SPEC-005 comparator (`spec_order`, which reads
    /// no index); parent/child
    /// links and the treap heap property hold; every cached subtree count
    /// equals its own contribution plus its children's cached counts; cached
    /// segment widths match the run prefix arrays; the atom-to-segment map is
    /// in bijection with the live nodes; every segment's deletion flag agrees
    /// with the per-run deletion state for each covered atom; and no two
    /// adjacent segments are coalescible (splits exist only at edit/deletion
    /// boundaries and coalescing is maximal).
    ///
    /// E4 additions: the per-run deletion span lists are exact, maximally
    /// coalesced partitions of their runs (bijective with the run table,
    /// covering `0..scalar_count` contiguously with non-empty spans of
    /// alternating deletion state), and the redirect table is sound (sources
    /// are purged atoms, never live ones; sentinel targets sit on the correct
    /// side; both chains of every entry resolve to a surviving boundary
    /// within the resolution bound, so there are no dangling references and
    /// no cycles).
    #[doc(hidden)]
    #[cfg(any(test, feature = "reference-order"))]
    pub fn validate_segment_index(&self) {
        let tree_order = self.complete_atom_order();
        let reference = self.spec_order();
        assert_eq!(
            tree_order, reference,
            "segment index order diverged from the SPEC-005 pairwise order"
        );
        for ((_, side), heads) in &self.head_children {
            for pair in heads.windows(2) {
                match side {
                    Side::Left => assert!(
                        pair[0] < pair[1],
                        "left head_children must stay strictly sorted by OperationId"
                    ),
                    Side::Right => {
                        let a = AtomId::new(pair[0], 0);
                        let b = AtomId::new(pair[1], 0);
                        let key_a = Self::right_traversal_key(self.right_origin_rank(a), a);
                        let key_b = Self::right_traversal_key(self.right_origin_rank(b), b);
                        assert!(
                            key_a < key_b,
                            "right head_children must stay strictly sorted in SPEC-005 8.2 order"
                        );
                    }
                }
            }
        }

        let in_order = self.segments.in_order();
        assert_eq!(
            in_order.len(),
            self.segments.run_index.len(),
            "run index entry count does not match segment count"
        );
        if let Some(root) = self.segments.root {
            assert!(
                self.segments.node(root).parent.is_none(),
                "root node has a parent"
            );
        } else {
            assert!(in_order.is_empty(), "orphan segments without a root");
        }

        let mut expected_totals = SubtreeCounts::default();
        for &id in &in_order {
            let node = self.segments.node(id);
            assert!(node.scalar_count > 0, "empty segment in the index");
            let entry = self
                .runs
                .get(&node.run_id)
                .expect("segment references an admitted run");
            assert!(
                node.end_scalar() <= entry.scalar_count,
                "segment exceeds its run length"
            );
            assert_eq!(
                node.utf8_len,
                entry.utf8_between(node.start_scalar, node.end_scalar()),
                "cached segment UTF-8 width is stale"
            );
            assert_eq!(
                node.utf16_len,
                entry.utf16_between(node.start_scalar, node.end_scalar()),
                "cached segment UTF-16 width is stale"
            );
            assert_eq!(
                self.segments
                    .run_index
                    .get(&(node.run_id, node.start_scalar)),
                Some(&id),
                "atom-to-segment map does not point at the segment's node"
            );
            for child in [node.left.get(), node.right.get()].into_iter().flatten() {
                assert_eq!(
                    self.segments.node(child).parent,
                    Link::some(id),
                    "child/parent link mismatch"
                );
                assert!(
                    self.segments.node(child).priority <= node.priority,
                    "treap heap property violated"
                );
            }
            let mut counts = node.own_counts();
            counts.add(self.segments.subtree_counts(node.left));
            counts.add(self.segments.subtree_counts(node.right));
            assert_eq!(node.counts, counts, "stale cached subtree counts");
            for offset in node.start_scalar..node.end_scalar() {
                assert_eq!(
                    self.is_deleted(AtomId::new(node.run_id, offset)),
                    node.deleted,
                    "segment deletion flag disagrees with the per-run deletion state"
                );
            }
            expected_totals.add(node.own_counts());
        }
        assert_eq!(
            self.segments.counts(),
            expected_totals,
            "root counts diverge from the segment sum"
        );
        for pair in in_order.windows(2) {
            let a = self.segments.node(pair[0]);
            let b = self.segments.node(pair[1]);
            assert!(
                !(a.run_id == b.run_id
                    && a.deleted == b.deleted
                    && a.end_scalar() == b.start_scalar),
                "adjacent segments should have been coalesced"
            );
        }

        // E4: the per-run deletion span lists (the canonical deletion
        // authority) are exact partitions with maximal coalescing.
        assert_eq!(
            self.run_segments.len(),
            self.runs.len(),
            "every admitted run has exactly one deletion span list"
        );
        for (run_id, spans) in &self.run_segments {
            let entry = self.runs.get(run_id).expect("run of deletion span list");
            assert!(!spans.is_empty(), "empty deletion span list");
            assert_eq!(
                spans[0].start_scalar, 0,
                "deletion span list does not start at scalar 0"
            );
            for span in spans {
                assert!(span.scalar_count > 0, "empty deletion span");
            }
            for pair in spans.windows(2) {
                assert_eq!(
                    pair[0].end_scalar(),
                    pair[1].start_scalar,
                    "deletion span list has a gap or an overlap"
                );
                assert_ne!(
                    pair[0].deleted, pair[1].deleted,
                    "adjacent deletion spans should have been coalesced"
                );
            }
            assert_eq!(
                spans.last().expect("non-empty span list").end_scalar(),
                entry.scalar_count,
                "deletion span list does not cover the whole run"
            );
        }

        // E4: redirect-table soundness — sources are purged (never live)
        // atoms, sentinel targets sit on the correct side, and both chains of
        // every entry resolve to a surviving boundary within the bound (no
        // dangling references, no cycles). E5 (E4 review findings 3/4): no
        // redirect source references a live admitted run at any offset, and
        // per purged run the sources form a contiguous offset prefix from 0.
        let mut prefix_next: BTreeMap<OperationId, u32> = BTreeMap::new();
        for (source, redirect) in &self.redirects {
            assert!(
                !self.runs.contains_key(&source.run_id),
                "compaction redirect source references a live admitted run"
            );
            let next = prefix_next.entry(source.run_id).or_insert(0);
            assert_eq!(
                source.scalar_offset, *next,
                "compaction redirect sources do not form a contiguous prefix"
            );
            *next += 1;
            assert_ne!(
                redirect.as_left,
                AtomRef::End,
                "as_left redirect target must not be END"
            );
            assert_ne!(
                redirect.as_right,
                AtomRef::Start,
                "as_right redirect target must not be START"
            );
            let left = self
                .resolve_left_boundary(AtomRef::Atom(*source))
                .expect("as_left redirect chain resolves to a surviving boundary");
            assert_ne!(left, AtomRef::End, "as_left redirect chain ends at END");
            let right = self
                .resolve_right_boundary(AtomRef::Atom(*source))
                .expect("as_right redirect chain resolves to a surviving boundary");
            assert_ne!(
                right,
                AtomRef::Start,
                "as_right redirect chain ends at START"
            );
        }
    }
}

/// The error of a decode (or of a rebuild) for a run whose origin names an atom that no run owns.
fn unknown_origin() -> CollabError {
    CollabError::Structural("snapshot atom references unknown origin or parent".into())
}

/// `TextState` implementation of the optimized model: pure delegation to the
/// inherent methods above, mirroring the production and reference seams.
/// The value that wins an interval among its `active` spans (ADR-0024 decision 4): the span with the
/// greatest OperationId among the causally maximal ones, that is, the first span in descending
/// OperationId order that no other active span follows under `causal`. `None` when the interval has
/// no span, or when the winner is a Clear.
///
/// A causal context is a strict partial order, so a finite non-empty set has a maximal element. If a
/// context broke that (a cycle), the greatest OperationId decides, so the projection is total.
fn causal_winner<'a>(
    active: &BTreeMap<OperationId, Option<&'a CanonicalValue>>,
    causal: &impl CausalContext,
) -> Option<&'a CanonicalValue> {
    let maximal = active.iter().rev().find(|(&candidate, _)| {
        !active
            .keys()
            .any(|&other| other != candidate && causal.operation_happens_before(candidate, other))
    });
    maximal
        .or_else(|| active.iter().next_back())
        .and_then(|(_, value)| *value)
}

impl TextState for RunCompressedTextState {
    fn new(text_id: TextId) -> Self {
        RunCompressedTextState::new(text_id)
    }

    fn apply_insert_run(
        &mut self,
        operation_id: OperationId,
        insert: &TextInsertRun,
        causal: &impl CausalContext,
    ) -> Result<()> {
        RunCompressedTextState::apply_insert_run(self, operation_id, insert, causal)
    }

    fn apply_delete_atoms(
        &mut self,
        operation_id: OperationId,
        delete: &TextDeleteAtoms,
        causal: &impl CausalContext,
    ) -> Result<()> {
        RunCompressedTextState::apply_delete_atoms(self, operation_id, delete, causal)
    }

    fn apply_mark_span(
        &mut self,
        operation_id: OperationId,
        span: TextMarkSpan,
        causal: &impl CausalContext,
    ) -> Result<()> {
        RunCompressedTextState::apply_mark_span(self, operation_id, span, causal)
    }

    fn anchor_at(&self, scalar_index: usize, association: AnchorAssociation) -> Result<TextAnchor> {
        RunCompressedTextState::anchor_at(self, scalar_index, association)
    }

    fn resolve_anchor(&self, anchor: &TextAnchor) -> Result<usize> {
        RunCompressedTextState::resolve_anchor_scalar(self, anchor)
    }

    fn visible_text(&self) -> String {
        RunCompressedTextState::visible_text(self)
    }

    fn visible_atoms(&self) -> Vec<AtomId> {
        RunCompressedTextState::visible_atoms(self)
    }

    fn scalar_len(&self) -> usize {
        RunCompressedTextState::scalar_len(self)
    }

    fn scalar_index_from_offset(&self, unit: IndexUnit, offset: usize) -> Result<usize> {
        RunCompressedTextState::scalar_index_from_offset(self, unit, offset)
    }

    fn offset_from_scalar_index(&self, unit: IndexUnit, scalar_index: usize) -> Result<usize> {
        RunCompressedTextState::offset_from_scalar_index(self, unit, scalar_index)
    }

    fn scalar_index_from_utf8_offset(&self, offset: usize) -> Result<usize> {
        RunCompressedTextState::scalar_index_from_utf8_offset(self, offset)
    }

    fn scalar_index_from_utf16_offset(&self, offset: usize) -> Result<usize> {
        RunCompressedTextState::scalar_index_from_utf16_offset(self, offset)
    }

    fn canonical_cbor(&self) -> Result<CborValue> {
        RunCompressedTextState::canonical_cbor(self)
    }

    fn canonical_bytes(&self) -> Result<Vec<u8>> {
        RunCompressedTextState::canonical_bytes(self)
    }

    fn from_canonical_cbor(value: CborValue) -> Result<Self> {
        RunCompressedTextState::from_canonical_cbor(value)
    }
}

#[cfg(test)]
mod run_entry_fast_path_tests {
    use super::*;
    use collab_types::ActorId;

    fn sample_op(seq: u64) -> OperationId {
        OperationId {
            actor_id: ActorId::from_bytes([1; 16]),
            actor_sequence: seq,
            operation_index: 0,
        }
    }

    #[test]
    fn ascii_run_uses_fast_path_without_prefix_tables_and_converts_offsets_in_o1() {
        let text = "Hello, ArcaNine 2026!";
        let entry = RunEntry::new(
            sample_op(1),
            AtomRef::Start,
            AtomRef::End,
            Box::from(text),
            Side::Right,
        );
        assert!(entry.is_ascii_fast_path());
        assert_eq!(entry.scalar_count as usize, text.len());
        assert_eq!(entry.utf8.len(), text.len());
        for scalar in 0..=entry.scalar_count {
            assert_eq!(entry.utf8_offset(scalar), scalar as usize);
            assert_eq!(entry.utf16_offset(scalar), scalar as usize);
            assert_eq!(entry.scalar_from_utf8(scalar as usize), Some(scalar));
            assert_eq!(entry.scalar_from_utf16(scalar as usize), Some(scalar));
        }
        assert_eq!(entry.scalar_from_utf8(text.len() + 1), None);
        assert_eq!(entry.scalar_from_utf16(text.len() + 1), None);
        assert_eq!(entry.utf8_between(7, 15), 8);
        assert_eq!(entry.utf16_between(7, 15), 8);
        assert_eq!(entry.scalars_utf8(7, 15), "ArcaNine");
        assert_eq!(
            entry.scalar_within_segment(7, 15, 4, WidthUnit::Utf8),
            Ok(4)
        );
        assert_eq!(
            entry.scalar_within_segment(7, 15, 9, WidthUnit::Utf16),
            Err(CollabError::InvalidRange)
        );
    }

    #[test]
    fn unicode_and_mixed_runs_preserve_exact_boundaries_and_reject_mid_scalar_offsets() {
        // Mix of 1-byte ASCII, 2-byte accented BMP, 3-byte CJK BMP, 4-byte astral emoji,
        // and ZWJ sequence (👨‍👩‍👧‍👦 = 7 scalars: 4 astral + 3 ZWJ).
        let text = "aé中😀👨\u{200d}👩\u{200d}👧\u{200d}👦z";
        let entry = RunEntry::new(
            sample_op(2),
            AtomRef::Start,
            AtomRef::End,
            Box::from(text),
            Side::Right,
        );
        assert!(!entry.is_ascii_fast_path());

        let scalars: Vec<char> = text.chars().collect();
        assert_eq!(entry.scalar_count as usize, scalars.len());

        let mut expected_utf8 = Vec::with_capacity(scalars.len() + 1);
        let mut expected_utf16 = Vec::with_capacity(scalars.len() + 1);
        let mut u8_acc = 0usize;
        let mut u16_acc = 0usize;
        expected_utf8.push(0);
        expected_utf16.push(0);
        for ch in &scalars {
            u8_acc += ch.len_utf8();
            u16_acc += ch.len_utf16();
            expected_utf8.push(u8_acc);
            expected_utf16.push(u16_acc);
        }

        for (idx, (&u8_off, &u16_off)) in expected_utf8.iter().zip(&expected_utf16).enumerate() {
            let s = idx as u32;
            assert_eq!(entry.utf8_offset(s), u8_off);
            assert_eq!(entry.utf16_offset(s), u16_off);
            assert_eq!(entry.scalar_from_utf8(u8_off), Some(s));
            assert_eq!(entry.scalar_from_utf16(u16_off), Some(s));
        }

        // Every byte offset not on a scalar boundary must return None.
        for byte_off in 0..=text.len() + 2 {
            let expected = expected_utf8
                .iter()
                .position(|&off| off == byte_off)
                .map(|idx| idx as u32);
            assert_eq!(
                entry.scalar_from_utf8(byte_off),
                expected,
                "utf8 byte offset {byte_off}"
            );
        }

        // Every UTF-16 offset falling inside a surrogate pair must return None.
        for u16_off in 0..=u16_acc + 2 {
            let expected = expected_utf16
                .iter()
                .position(|&off| off == u16_off)
                .map(|idx| idx as u32);
            assert_eq!(
                entry.scalar_from_utf16(u16_off),
                expected,
                "utf16 offset {u16_off}"
            );
        }

        // Every sub-slice matches the exact scalar range without UTF-8 re-validation.
        for start in 0..=scalars.len() {
            for end in start..=scalars.len() {
                let expected: String = scalars[start..end].iter().collect();
                assert_eq!(entry.scalars_utf8(start as u32, end as u32), expected);
                assert_eq!(entry.utf8_between(start as u32, end as u32), expected.len());
                assert_eq!(
                    entry.utf16_between(start as u32, end as u32),
                    expected.encode_utf16().count()
                );
            }
        }
    }

    #[test]
    fn scalar_within_segment_handles_remaining_overflow_as_invalid_range() {
        let entry = RunEntry::new(
            sample_op(3),
            AtomRef::Start,
            AtomRef::End,
            Box::from("é😀a"),
            Side::Right,
        );
        assert!(!entry.is_ascii_fast_path());
        assert_eq!(
            entry.scalar_within_segment(1, entry.scalar_count, usize::MAX, WidthUnit::Utf8),
            Err(CollabError::InvalidRange)
        );
        assert_eq!(
            entry.scalar_within_segment(1, entry.scalar_count, usize::MAX, WidthUnit::Utf16),
            Err(CollabError::InvalidRange)
        );
    }
}
