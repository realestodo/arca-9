//! Per-change version vectors: derived local state for happens-before (RM4.2 item 5,
//! CO4, ADR-0022 decision 8.6).
//!
//! A vector maps each actor, by a dense local index, to the highest sequence of that
//! actor's stream that is an ancestor of, or equal to, the change. SPEC-002 section 5
//! makes an accepted actor stream a chain, so `A happens-before B` holds iff `A != B` and
//! `A.sequence <= B.vector[A.actor]`. Vectors are never encoded or compared across
//! replicas, so interning order is free to differ.
//!
//! Storage is a persistent trie with fan-out 8 whose subtrees are shared through `Arc`.
//! A linear single-actor history therefore allocates one leaf per change, and merging
//! identical vectors allocates nothing. Lookup and update cost O(levels), where
//! `levels` is the number of trie levels needed for the largest slot.

use std::sync::Arc;

/// Trie fan-out. Eight children keep a path copy small: a leaf is 64 bytes of
/// entries, and an inner node is eight pointers.
const FANOUT: usize = 8;
const FANOUT_SHIFT: u32 = 3;

#[cfg(test)]
thread_local! {
    static NODE_ALLOCATIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Trie nodes allocated on this thread since the last reset (test builds only).
#[cfg(test)]
pub(crate) fn node_allocations() -> usize {
    NODE_ALLOCATIONS.with(|count| count.get())
}

/// Resets the node-allocation counter of this thread (test builds only).
#[cfg(test)]
pub(crate) fn reset_node_allocations() {
    NODE_ALLOCATIONS.with(|count| count.set(0));
}

fn count_node() {
    #[cfg(test)]
    NODE_ALLOCATIONS.with(|count| count.set(count.get() + 1));
}

#[derive(Debug)]
enum Node {
    /// Level-1 node: the sequences of the eight slots it covers.
    Leaf([u64; FANOUT]),
    /// Level greater than one: children covering eight consecutive sub-ranges.
    Inner([Option<Arc<Node>>; FANOUT]),
}

/// One change's version vector. `levels` trie levels cover slots below
/// `FANOUT^levels`; absent slots read as zero.
#[derive(Debug, Clone, Default)]
pub(crate) struct Vector {
    levels: u32,
    root: Option<Arc<Node>>,
    /// The causal depth of the change: one more than the deepest change it depends on, zero for
    /// the vector of no change. It grows strictly along causality, so ordering changes by it is a
    /// linear extension of happens-before (RM4.6 P2, the batch build of the placement reducer).
    depth: u64,
}

fn capacity(levels: u32) -> u64 {
    1u64 << (FANOUT_SHIFT * levels)
}

impl Vector {
    /// The highest sequence recorded for `slot`, or zero.
    pub(crate) fn get(&self, slot: u32) -> u64 {
        if self.levels == 0 || u64::from(slot) >= capacity(self.levels) {
            return 0;
        }
        let mut node = match self.root.as_deref() {
            Some(node) => node,
            None => return 0,
        };
        let mut level = self.levels;
        loop {
            match node {
                Node::Leaf(values) => return values[(slot as usize) & (FANOUT - 1)],
                Node::Inner(children) => {
                    let index = ((slot >> (FANOUT_SHIFT * (level - 1))) as usize) & (FANOUT - 1);
                    match children[index].as_deref() {
                        Some(child) => node = child,
                        None => return 0,
                    }
                    level -= 1;
                }
            }
        }
    }

    /// A copy of this vector with `slot` set to `sequence`. This vector is unchanged.
    pub(crate) fn with_entry(&self, slot: u32, sequence: u64) -> Vector {
        let mut levels = self.levels.max(1);
        let mut root = self.root.clone();
        while u64::from(slot) >= capacity(levels) {
            root = Some(wrap(root));
            levels += 1;
        }
        Vector {
            levels,
            root: Some(set_path(root.as_deref(), levels, slot, sequence)),
            depth: self.depth,
        }
    }

    /// Whether two vectors describe the same sequences and the same causal depth, whatever the shape
    /// of their tries (test support: the staging journal comparison).
    #[cfg(any(test, feature = "test-support"))]
    pub(crate) fn same_as(&self, other: &Vector) -> bool {
        if self.depth != other.depth {
            return false;
        }
        let slots = capacity(self.levels.max(other.levels));
        (0..slots).all(|slot| self.get(slot as u32) == other.get(slot as u32))
    }

    /// The causal depth of the change that this vector describes.
    pub(crate) fn depth(&self) -> u64 {
        self.depth
    }

    /// A copy one level deeper than the deepest dependency that the vector was merged from.
    pub(crate) fn one_deeper(&self) -> Vector {
        Vector {
            depth: self.depth + 1,
            ..self.clone()
        }
    }

    /// The pointwise maximum of two vectors. Identical or empty operands are reused.
    pub(crate) fn merged(&self, other: &Vector) -> Vector {
        if self.levels == 0 {
            return other.clone();
        }
        if other.levels == 0 {
            return self.clone();
        }
        let levels = self.levels.max(other.levels);
        let left = lift(self, levels);
        let right = lift(other, levels);
        Vector {
            levels,
            root: merge_node(left.root.as_ref(), right.root.as_ref()),
            depth: self.depth.max(other.depth),
        }
    }
}

/// Adds one level above `root`, with the old root as child zero.
fn wrap(root: Option<Arc<Node>>) -> Arc<Node> {
    let mut children: [Option<Arc<Node>>; FANOUT] = Default::default();
    children[0] = root;
    count_node();
    Arc::new(Node::Inner(children))
}

fn lift(vector: &Vector, levels: u32) -> Vector {
    let mut lifted = vector.clone();
    while lifted.levels < levels {
        lifted.root = Some(wrap(lifted.root.take()));
        lifted.levels += 1;
    }
    lifted
}

/// Copies the path to `slot` at `level`, sharing every sibling subtree.
fn set_path(node: Option<&Node>, level: u32, slot: u32, sequence: u64) -> Arc<Node> {
    if level == 1 {
        let mut values = match node {
            Some(Node::Leaf(values)) => *values,
            _ => [0u64; FANOUT],
        };
        values[(slot as usize) & (FANOUT - 1)] = sequence;
        count_node();
        return Arc::new(Node::Leaf(values));
    }
    let index = ((slot >> (FANOUT_SHIFT * (level - 1))) as usize) & (FANOUT - 1);
    let mut children = match node {
        Some(Node::Inner(children)) => children.clone(),
        _ => Default::default(),
    };
    let child = set_path(children[index].as_deref(), level - 1, slot, sequence);
    children[index] = Some(child);
    count_node();
    Arc::new(Node::Inner(children))
}

fn same(left: Option<&Arc<Node>>, right: Option<&Arc<Node>>) -> bool {
    match (left, right) {
        (None, None) => true,
        (Some(left), Some(right)) => Arc::ptr_eq(left, right),
        _ => false,
    }
}

/// Pointwise maximum of two subtrees of equal level. An operand is returned as-is when
/// the result equals it, so subsumed vectors cost no allocation.
fn merge_node(left: Option<&Arc<Node>>, right: Option<&Arc<Node>>) -> Option<Arc<Node>> {
    match (left, right) {
        (None, None) => None,
        (Some(only), None) | (None, Some(only)) => Some(only.clone()),
        (Some(left), Some(right)) if Arc::ptr_eq(left, right) => Some(left.clone()),
        (Some(left), Some(right)) => match (left.as_ref(), right.as_ref()) {
            (Node::Leaf(a), Node::Leaf(b)) => {
                let mut values = [0u64; FANOUT];
                for index in 0..FANOUT {
                    values[index] = a[index].max(b[index]);
                }
                if values == *a {
                    return Some(left.clone());
                }
                if values == *b {
                    return Some(right.clone());
                }
                count_node();
                Some(Arc::new(Node::Leaf(values)))
            }
            (Node::Inner(a), Node::Inner(b)) => {
                let mut children: [Option<Arc<Node>>; FANOUT] = Default::default();
                for index in 0..FANOUT {
                    children[index] = merge_node(a[index].as_ref(), b[index].as_ref());
                }
                if (0..FANOUT).all(|index| same(children[index].as_ref(), a[index].as_ref())) {
                    return Some(left.clone());
                }
                if (0..FANOUT).all(|index| same(children[index].as_ref(), b[index].as_ref())) {
                    return Some(right.clone());
                }
                count_node();
                Some(Arc::new(Node::Inner(children)))
            }
            _ => unreachable!("merged vectors have equal levels, so their nodes have equal shape"),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dense_model(entries: &[(u32, u64)], width: usize) -> Vec<u64> {
        let mut model = vec![0u64; width];
        for &(slot, sequence) in entries {
            model[slot as usize] = sequence;
        }
        model
    }

    fn build(entries: &[(u32, u64)]) -> Vector {
        entries
            .iter()
            .fold(Vector::default(), |vector, &(slot, sequence)| {
                vector.with_entry(slot, sequence)
            })
    }

    /// Failure detected: an entry is lost, misplaced, or read back from a neighboring
    /// slot when a slot sits on a fan-out boundary (0, 7, 8, 63, 64, 511, 512, 4095).
    /// Each boundary is checked after every earlier entry has been written, so a later
    /// update that overwrites a shared path also fails here.
    #[test]
    fn entries_round_trip_across_fan_out_boundaries() {
        let slots = [0u32, 1, 7, 8, 9, 63, 64, 65, 511, 512, 4095];
        let mut entries = Vec::new();
        let mut vector = Vector::default();
        for (round, &slot) in slots.iter().enumerate() {
            let sequence = round as u64 + 1;
            vector = vector.with_entry(slot, sequence);
            entries.push((slot, sequence));
            for &(earlier, expected) in &entries {
                assert_eq!(
                    vector.get(earlier),
                    expected,
                    "slot {earlier} after writing {slot}"
                );
            }
            for neighbour in [slot.saturating_sub(1), slot + 1] {
                if entries.iter().all(|&(s, _)| s != neighbour) {
                    assert_eq!(vector.get(neighbour), 0, "neighbour {neighbour} of {slot}");
                }
            }
        }
    }

    /// Failure detected: the merge takes a value other than the pointwise maximum, drops
    /// an entry present on one side only, or depends on argument order. Checked against a
    /// dense model over seeded random pairs, in both argument orders.
    #[test]
    fn merge_is_the_pointwise_maximum_against_a_dense_model() {
        let mut state = 0x9e37_79b9_7f4a_7c15u64;
        let mut next = move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            state
        };
        for _ in 0..200 {
            let left: Vec<(u32, u64)> = (0..(next() % 12))
                .map(|_| ((next() % 300) as u32, 1 + next() % 40))
                .collect();
            let right: Vec<(u32, u64)> = (0..(next() % 12))
                .map(|_| ((next() % 300) as u32, 1 + next() % 40))
                .collect();
            let (a, b) = (build(&left), build(&right));
            let width = 512;
            let (model_a, model_b) = (dense_model(&left, width), dense_model(&right, width));
            let expected: Vec<u64> = model_a
                .iter()
                .zip(&model_b)
                .map(|(x, y)| (*x).max(*y))
                .collect();
            let ab = a.merged(&b);
            let ba = b.merged(&a);
            for (slot, want) in expected.iter().enumerate() {
                assert_eq!(ab.get(slot as u32), *want, "slot {slot}, left-first");
                assert_eq!(ba.get(slot as u32), *want, "slot {slot}, right-first");
            }
        }
    }

    /// Failure detected: an update mutates a vector that an earlier change still holds,
    /// so the ancestor's vector would claim a later sequence and create a false
    /// happens-before edge.
    #[test]
    fn updates_leave_earlier_vectors_unchanged() {
        let base = build(&[(0, 1), (9, 4)]);
        let later = base.with_entry(0, 2).with_entry(9, 5).with_entry(200, 1);
        assert_eq!(base.get(0), 1);
        assert_eq!(base.get(9), 4);
        assert_eq!(base.get(200), 0);
        assert_eq!(later.get(0), 2);
        assert_eq!(later.get(9), 5);
    }

    /// Failure detected: a single-actor chain allocates more than one trie node per
    /// change while the actor count stays within one leaf, so memory grows faster than
    /// one leaf per change (the bound in ADR-0022 decision 8.6 and RM4.2 item 5).
    #[test]
    fn single_actor_chain_allocates_one_leaf_per_change() {
        reset_node_allocations();
        let mut vector = Vector::default();
        for sequence in 1..=200u64 {
            vector = vector.with_entry(0, sequence);
        }
        assert_eq!(node_allocations(), 200, "one leaf per change");
        assert_eq!(vector.get(0), 200);
    }

    /// Failure detected: merging two vectors that share subtrees copies the shared
    /// subtrees, so a merge of an identical or an empty vector allocates nodes. Shared
    /// nodes must be reused by pointer.
    #[test]
    fn merging_identical_or_empty_vectors_reuses_shared_nodes() {
        let vector = build(&[(0, 3), (9, 2), (300, 7)]);
        reset_node_allocations();
        let same = vector.merged(&vector.clone());
        let with_empty = vector.merged(&Vector::default());
        let empty_with = Vector::default().merged(&vector);
        assert_eq!(
            node_allocations(),
            0,
            "merges with shared or empty vectors allocated nodes"
        );
        for slot in [0u32, 9, 300] {
            assert_eq!(same.get(slot), vector.get(slot));
            assert_eq!(with_empty.get(slot), vector.get(slot));
            assert_eq!(empty_with.get(slot), vector.get(slot));
        }
    }
}
