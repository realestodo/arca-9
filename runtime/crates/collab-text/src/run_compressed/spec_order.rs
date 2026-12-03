//! The reference order of the insertion tree (RM4.7 review fix, X1): the complete order of a text,
//! tombstones included, computed by a pairwise comparator written from SPEC-005 sections 6 and 8,
//! and nothing else.
//!
//! This module is the independent side of every order check of the text engine
//! (`validate_segment_index`, the test accessor `rebuilt_order`, the seeded searches). It must not
//! share a line of reasoning with the code that maintains or rebuilds the segment index
//! (`place_contended_run`, `rebuild_segment_index`, the slot, rank, and descent helpers), because a
//! reference that shares the placement logic it is meant to check can only agree with it. It reads
//! the run table (the origins and the stored head side of every run) and the compaction redirects,
//! and no index.
//!
//! The rules, as the comparator applies them:
//!
//! - Tree (section 6). The head of a run hangs from its left origin on the right side, or from its
//!   right origin on the left side, as the run's stored head side says (6.1). The scalars of a run
//!   after the first form an implicit right-child chain: atom `k` is the right child of atom
//!   `k - 1` (6.2).
//! - Order (section 8). The traversal visits the left children of a node, the node, then its right
//!   children. START roots the body subtree and END the tail subtree, and the whole of the START
//!   subtree precedes the whole of the END subtree. Left siblings go by ascending `AtomId` (8.1).
//!   Right siblings go by the later right origin first, and by the lower `AtomId` when the right
//!   origins are equal (8.2). The right origins are compared by this same order, so the comparison
//!   recurses; it is memoized, and it ends because an origin is causally prior to its run.
//!
//! The comparator works on runs, not on atoms: the atoms of a run are one chain, so two atoms of
//! one run compare by offset, and two atoms of different runs compare at the first step at which
//! the paths of their runs leave the common ancestor run. That keeps the cost of a comparison
//! proportional to the depth of the tree in runs, not in scalars.

use std::cell::RefCell;
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};

use super::*;

/// One step of the insertion tree at run granularity: the head of `run` hangs from `parent` on
/// `side`.
#[derive(Debug, Clone, Copy)]
struct Step {
    parent: AtomRef,
    side: Side,
    run: OperationId,
}

struct Comparator<'a> {
    state: &'a RunCompressedTextState,
    /// The step of each run, read from the run table once.
    steps: RefCell<HashMap<OperationId, Step>>,
    /// The depth of each run in the tree of runs (a run hanging from START or END has depth 1).
    depth: RefCell<HashMap<OperationId, usize>>,
    /// The memo of the comparisons of two right origins, the only recursive call.
    origins: RefCell<HashMap<(AtomRef, AtomRef), Ordering>>,
    /// The comparisons of two right origins that are being computed, to stop a cycle.
    in_progress: RefCell<HashSet<(AtomRef, AtomRef)>>,
}

impl<'a> Comparator<'a> {
    fn new(state: &'a RunCompressedTextState) -> Self {
        Self {
            state,
            steps: RefCell::new(HashMap::new()),
            depth: RefCell::new(HashMap::new()),
            origins: RefCell::new(HashMap::new()),
            in_progress: RefCell::new(HashSet::new()),
        }
    }

    /// The step of the head of `run` (6.1). The origins are resolved through the compaction
    /// redirects, as the admission of the run resolved them.
    fn step(&self, run: OperationId) -> Step {
        if let Some(step) = self.steps.borrow().get(&run) {
            return *step;
        }
        let entry = &self.state.runs[&run];
        let (parent, side) = match entry.head_side {
            Side::Left => (
                self.state
                    .resolve_right_boundary(entry.right_origin)
                    .expect("the right origin of an admitted run resolves"),
                Side::Left,
            ),
            Side::Right => (
                self.state
                    .resolve_left_boundary(entry.left_origin)
                    .expect("the left origin of an admitted run resolves"),
                Side::Right,
            ),
        };
        let step = Step { parent, side, run };
        self.steps.borrow_mut().insert(run, step);
        step
    }

    /// The right origin of every atom of `run` (6.2: the chain atoms share the origin of the head).
    fn right_origin(&self, run: OperationId) -> AtomRef {
        self.state
            .resolve_right_boundary(self.state.runs[&run].right_origin)
            .expect("the right origin of an admitted run resolves")
    }

    /// The run that owns the parent atom of `step`, or `None` when the parent is START or END.
    fn parent_run(step: Step) -> Option<OperationId> {
        match step.parent {
            AtomRef::Atom(atom) => Some(atom.run_id),
            AtomRef::Start | AtomRef::End => None,
        }
    }

    fn depth_of(&self, run: Option<OperationId>) -> usize {
        let Some(start) = run else {
            return 0;
        };
        if let Some(depth) = self.depth.borrow().get(&start) {
            return *depth;
        }
        // Walk up to a known depth (or the root), then assign the depths on the way back down.
        let mut path = vec![start];
        let mut base = 0;
        let mut current = start;
        loop {
            match Self::parent_run(self.step(current)) {
                None => break,
                Some(parent) => {
                    if let Some(depth) = self.depth.borrow().get(&parent) {
                        base = *depth;
                        break;
                    }
                    assert!(
                        path.len() <= self.state.runs.len(),
                        "the parent runs of the insertion tree form a cycle"
                    );
                    path.push(parent);
                    current = parent;
                }
            }
        }
        let mut memo = self.depth.borrow_mut();
        for (distance, run) in path.iter().rev().enumerate() {
            memo.insert(*run, base + distance + 1);
        }
        memo[&start]
    }

    /// The two steps directly below the lowest common ancestor run of `a` and `b`, one on the path
    /// of each. `None` on one side means that run is itself the ancestor run of the other.
    fn divergence(&self, a: OperationId, b: OperationId) -> (Option<Step>, Option<Step>) {
        let (mut x, mut y) = (Some(a), Some(b));
        let (mut below_x, mut below_y) = (None, None);
        while self.depth_of(x) > self.depth_of(y) {
            let step = self.step(x.expect("a positive depth names a run"));
            below_x = Some(step);
            x = Self::parent_run(step);
        }
        while self.depth_of(y) > self.depth_of(x) {
            let step = self.step(y.expect("a positive depth names a run"));
            below_y = Some(step);
            y = Self::parent_run(step);
        }
        while x != y {
            let step_x = self.step(x.expect("two different runs at one depth are runs"));
            let step_y = self.step(y.expect("two different runs at one depth are runs"));
            below_x = Some(step_x);
            below_y = Some(step_y);
            x = Self::parent_run(step_x);
            y = Self::parent_run(step_y);
        }
        (below_x, below_y)
    }

    /// Order of two right siblings (8.2): the sibling whose right origin occurs later is traversed
    /// first; equal right origins go by the lower `AtomId`.
    fn right_siblings(&self, x: AtomId, y: AtomId) -> Ordering {
        match self.compare_refs(self.right_origin(x.run_id), self.right_origin(y.run_id)) {
            Ordering::Greater => Ordering::Less,
            Ordering::Less => Ordering::Greater,
            Ordering::Equal => x.cmp(&y),
        }
    }

    /// Order of two heads that hang from the same atom, or from the same side of one sentinel.
    fn siblings(&self, x: Step, y: Step) -> Ordering {
        if x.side != y.side {
            // Left children are traversed before the parent, right children after it.
            return if x.side == Side::Left {
                Ordering::Less
            } else {
                Ordering::Greater
            };
        }
        let (head_x, head_y) = (AtomId::new(x.run, 0), AtomId::new(y.run, 0));
        match x.side {
            // 8.1 for the left side.
            Side::Left => head_x.cmp(&head_y),
            // 8.2 for the right side.
            Side::Right => self.right_siblings(head_x, head_y),
        }
    }

    /// `a.cmp(b)` where `a` is the atom at `offset` of `run` and `b` is any atom in the subtree of
    /// the head `step`, whose parent is an atom of `run`.
    fn atom_against_subtree(&self, run: OperationId, offset: u32, step: Step) -> Ordering {
        let AtomRef::Atom(parent) = step.parent else {
            unreachable!("the parent of a step below an atom run is an atom");
        };
        debug_assert_eq!(parent.run_id, run);
        match offset.cmp(&parent.scalar_offset) {
            // `a` is an ancestor of the parent along the chain, so the subtree is in its right
            // subtree.
            Ordering::Less => Ordering::Less,
            // `a` is the parent.
            Ordering::Equal => match step.side {
                Side::Left => Ordering::Greater,
                Side::Right => Ordering::Less,
            },
            // `a` lies in the subtree of the chain child of the parent.
            Ordering::Greater => match step.side {
                Side::Left => Ordering::Greater,
                Side::Right => {
                    let head = AtomId::new(step.run, 0);
                    let chain = AtomId::new(run, parent.scalar_offset + 1);
                    if self.right_siblings(head, chain) == Ordering::Less {
                        Ordering::Greater
                    } else {
                        Ordering::Less
                    }
                }
            },
        }
    }

    /// Order of two heads below one common ancestor run, or below the root.
    fn compare_steps(&self, a: Step, b: Step) -> Ordering {
        match (a.parent, b.parent) {
            (AtomRef::Atom(parent_a), AtomRef::Atom(parent_b)) => {
                debug_assert_eq!(parent_a.run_id, parent_b.run_id);
                match parent_a.scalar_offset.cmp(&parent_b.scalar_offset) {
                    Ordering::Equal => self.siblings(a, b),
                    // `b` lies in the subtree of the chain child of the parent of `a`.
                    Ordering::Less => match a.side {
                        Side::Left => Ordering::Less,
                        Side::Right => {
                            let head = AtomId::new(a.run, 0);
                            let chain = AtomId::new(parent_a.run_id, parent_a.scalar_offset + 1);
                            if self.right_siblings(head, chain) == Ordering::Less {
                                Ordering::Less
                            } else {
                                Ordering::Greater
                            }
                        }
                    },
                    Ordering::Greater => self.compare_steps(b, a).reverse(),
                }
            }
            (sentinel_a, sentinel_b) => {
                // The slots under the sentinels, in traversal order: the left children of START,
                // its right children, the left children of END, its right children.
                let rank = |parent: AtomRef, side: Side| match (parent, side) {
                    (AtomRef::Start, Side::Left) => 0,
                    (AtomRef::Start, Side::Right) => 1,
                    (AtomRef::End, Side::Left) => 2,
                    (AtomRef::End, Side::Right) => 3,
                    (AtomRef::Atom(_), _) => unreachable!("an atom under the root level"),
                };
                match rank(sentinel_a, a.side).cmp(&rank(sentinel_b, b.side)) {
                    Ordering::Equal => self.siblings(a, b),
                    other => other,
                }
            }
        }
    }

    fn compare_atoms(&self, a: AtomId, b: AtomId) -> Ordering {
        if a == b {
            return Ordering::Equal;
        }
        if a.run_id == b.run_id {
            // One chain: an earlier scalar is the ancestor of a later one.
            return a.scalar_offset.cmp(&b.scalar_offset);
        }
        match self.divergence(a.run_id, b.run_id) {
            (None, Some(step)) => self.atom_against_subtree(a.run_id, a.scalar_offset, step),
            (Some(step), None) => self
                .atom_against_subtree(b.run_id, b.scalar_offset, step)
                .reverse(),
            (Some(step_a), Some(step_b)) => self.compare_steps(step_a, step_b),
            (None, None) => unreachable!("different runs have different paths"),
        }
    }

    /// The in-order traversal of the insertion tree (section 8): the left children of a node, the
    /// node, then its right children. START roots the body subtree and END the tail subtree, and
    /// START is visited first. Iterative, so a run of any length is one chain, not a recursion.
    fn traverse(&self) -> Vec<AtomId> {
        let mut left: HashMap<AtomRef, Vec<OperationId>> = HashMap::new();
        let mut right: HashMap<AtomRef, Vec<OperationId>> = HashMap::new();
        for run in self.state.runs.keys() {
            let step = self.step(*run);
            match step.side {
                Side::Left => left.entry(step.parent).or_default().push(*run),
                Side::Right => right.entry(step.parent).or_default().push(*run),
            }
        }
        // 8.1: left siblings go by ascending AtomId, which for run heads is the run id.
        for heads in left.values_mut() {
            heads.sort();
        }
        enum Frame {
            Visit(AtomRef),
            Emit(AtomId),
        }
        let mut out = Vec::new();
        let mut stack = vec![Frame::Visit(AtomRef::End), Frame::Visit(AtomRef::Start)];
        while let Some(frame) = stack.pop() {
            match frame {
                Frame::Emit(atom) => out.push(atom),
                Frame::Visit(node) => {
                    let mut children: Vec<AtomId> = right
                        .get(&node)
                        .map(|heads| heads.iter().map(|run| AtomId::new(*run, 0)).collect())
                        .unwrap_or_default();
                    if let AtomRef::Atom(atom) = node {
                        // 6.2: the next scalar of the run is a right child.
                        if atom.scalar_offset + 1 < self.state.runs[&atom.run_id].scalar_count {
                            children.push(AtomId::new(atom.run_id, atom.scalar_offset + 1));
                        }
                    }
                    // 8.2 among the right siblings.
                    children.sort_by(|x, y| self.right_siblings(*x, *y));
                    for child in children.into_iter().rev() {
                        stack.push(Frame::Visit(AtomRef::Atom(child)));
                    }
                    if let AtomRef::Atom(atom) = node {
                        stack.push(Frame::Emit(atom));
                    }
                    for run in left.get(&node).into_iter().flatten().rev() {
                        stack.push(Frame::Visit(AtomRef::Atom(AtomId::new(*run, 0))));
                    }
                }
            }
        }
        out
    }

    /// Order of two references. START precedes every atom and END follows every atom (section 3).
    /// The comparison of two atoms is memoized: it is the call that the right-sibling rule recurses
    /// into.
    fn compare_refs(&self, a: AtomRef, b: AtomRef) -> Ordering {
        match (a, b) {
            _ if a == b => Ordering::Equal,
            (AtomRef::Start, _) | (_, AtomRef::End) => Ordering::Less,
            (_, AtomRef::Start) | (AtomRef::End, _) => Ordering::Greater,
            (AtomRef::Atom(x), AtomRef::Atom(y)) => {
                if let Some(known) = self.origins.borrow().get(&(a, b)) {
                    return *known;
                }
                assert!(
                    self.in_progress.borrow_mut().insert((a, b)),
                    "the right origins of the insertion tree form a cycle"
                );
                let order = self.compare_atoms(x, y);
                self.in_progress.borrow_mut().remove(&(a, b));
                self.origins.borrow_mut().insert((a, b), order);
                self.origins.borrow_mut().insert((b, a), order.reverse());
                order
            }
        }
    }
}

impl RunCompressedTextState {
    /// The complete order of the text, tombstones included, by SPEC-005 sections 6 and 8: the
    /// in-order traversal of the insertion tree, whose right siblings are ordered by the pairwise
    /// comparator. It then checks every consecutive pair of the result against that same
    /// comparator, so the traversal and the comparator, two derivations from the specification,
    /// must agree. It reads the run table and the redirects only, never the segment index and never
    /// the head index, so it is the independent side of every order check.
    pub(crate) fn spec_order(&self) -> Vec<AtomId> {
        let comparator = Comparator::new(self);
        let order = comparator.traverse();
        assert_eq!(
            order.len(),
            self.runs
                .values()
                .map(|entry| entry.scalar_count as usize)
                .sum::<usize>(),
            "the traversal of the insertion tree misses atoms"
        );
        for pair in order.windows(2) {
            assert_eq!(
                comparator.compare_atoms(pair[0], pair[1]),
                Ordering::Less,
                "the pairwise comparator disagrees with the traversal at {:?} and {:?}",
                pair[0],
                pair[1]
            );
        }
        order
    }

    /// Whether some right-side slot holds right siblings whose order by SPEC-005 8.2 differs from
    /// their order by ascending `AtomId`: the shape the AtomId-ranked shortcut gets wrong. The
    /// siblings of a slot are the heads hanging from it on the right and, for a scalar that is not
    /// the last of its run, the implicit chain child. Read from the run table alone.
    #[cfg(test)]
    pub(crate) fn has_right_slot_whose_order_differs_from_atom_id_order(&self) -> bool {
        let comparator = Comparator::new(self);
        let mut slots: BTreeMap<AtomRef, Vec<AtomId>> = BTreeMap::new();
        for entry in self.runs.values() {
            let step = comparator.step(entry.run_id);
            if step.side == Side::Right {
                slots
                    .entry(step.parent)
                    .or_default()
                    .push(AtomId::new(entry.run_id, 0));
            }
        }
        for (parent, heads) in slots {
            let mut siblings = heads;
            if let AtomRef::Atom(atom) = parent {
                if let Some(chain) = self.chain_next(atom) {
                    siblings.push(chain);
                }
            }
            if siblings.len() < 2 {
                continue;
            }
            let mut by_atom_id = siblings.clone();
            by_atom_id.sort();
            let mut by_rule = siblings;
            by_rule.sort_by(|x, y| comparator.right_siblings(*x, *y));
            if by_atom_id != by_rule {
                return true;
            }
        }
        false
    }
}
