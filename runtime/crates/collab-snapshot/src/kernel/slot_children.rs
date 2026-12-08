//! Arena-backed order-statistic B+ tree for ordered slot children (Item 12).
//!
//! Stores the attached [`ComponentId`] children of a single placement slot in exact sibling order
//! while supporting O(1) `len`/`contains`, O(log n) `index_of`/`get`/`insert`/`remove_at`/`remove_id`,
//! and cache-friendly O(n) forward iteration across the doubly-linked leaf chain.
//!
//! With branching factor `B = 32` (`LEAF_CAP = 64`, `INTERNAL_CAP = 64`), tree height is at most
//! 3 for more than 200,000 siblings (well beyond `MAX_LIVE_COMPONENTS = 65,536`), and any slot
//! with `<= 64` children lives in a single leaf with zero internal nodes.
//!
//! Pure Rust `std` only; strictly derived state, never serialized directly into canonical CBOR.

use collab_types::ComponentId;
use std::collections::HashMap;
use std::fmt;
use std::iter::FusedIterator;
use std::sync::OnceLock;

const B: usize = 32;
const LEAF_MIN: usize = B;
const LEAF_CAP: usize = 2 * B;
const INTERNAL_MIN: usize = B;
const INTERNAL_CAP: usize = 2 * B;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NodeRef {
    Leaf(u32),
    Internal(u32),
}

#[derive(Debug, Clone)]
struct Leaf {
    parent: Option<u32>,
    prev: Option<u32>,
    next: Option<u32>,
    items: Vec<ComponentId>,
}

#[derive(Debug, Clone)]
struct Internal {
    parent: Option<u32>,
    children: Vec<NodeRef>,
    counts: Vec<usize>,
}

/// Ordered sequence of distinct [`ComponentId`]s with sublinear index and identity operations.
pub(crate) struct SlotChildren {
    root: Option<NodeRef>,
    first_leaf: Option<u32>,
    leaves: Vec<Leaf>,
    free_leaves: Vec<u32>,
    internals: Vec<Internal>,
    free_internals: Vec<u32>,
    /// O(1) mapping from `ComponentId` to `(leaf_id, slot_offset_within_leaf)`.
    /// Strictly derived and never iterated for canonical output.
    positions: HashMap<ComponentId, (u32, u16)>,
    len: usize,
    /// Lazily materialized flat slice for multi-leaf `&[ComponentId]` callers; invalidated in O(1)
    /// on every mutation. Single-leaf slots return their leaf slice directly without touching this.
    flat_cache: OnceLock<Vec<ComponentId>>,
}

impl Default for SlotChildren {
    fn default() -> Self {
        Self::new()
    }
}

impl Clone for SlotChildren {
    fn clone(&self) -> Self {
        Self {
            root: self.root,
            first_leaf: self.first_leaf,
            leaves: self.leaves.clone(),
            free_leaves: self.free_leaves.clone(),
            internals: self.internals.clone(),
            free_internals: self.free_internals.clone(),
            positions: self.positions.clone(),
            len: self.len,
            flat_cache: OnceLock::new(),
        }
    }
}

impl PartialEq for SlotChildren {
    fn eq(&self, other: &Self) -> bool {
        self.len == other.len && self.iter().eq(other.iter())
    }
}

impl Eq for SlotChildren {}

impl fmt::Debug for SlotChildren {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_list().entries(self.iter()).finish()
    }
}

/// Forward iterator over a [`SlotChildren`] sequence in exact sibling order.
#[derive(Clone)]
pub(crate) struct SlotChildrenIter<'a> {
    leaves: &'a [Leaf],
    leaf_id: Option<u32>,
    offset: usize,
    remaining: usize,
}

impl SlotChildrenIter<'_> {
    pub(crate) fn empty() -> Self {
        Self {
            leaves: &[],
            leaf_id: None,
            offset: 0,
            remaining: 0,
        }
    }
}

impl Iterator for SlotChildrenIter<'_> {
    type Item = ComponentId;

    fn next(&mut self) -> Option<Self::Item> {
        while let Some(leaf_id) = self.leaf_id {
            let leaf = &self.leaves[leaf_id as usize];
            if let Some(&item) = leaf.items.get(self.offset) {
                self.offset += 1;
                self.remaining -= 1;
                return Some(item);
            }
            self.leaf_id = leaf.next;
            self.offset = 0;
        }
        None
    }

    fn size_hint(&self) -> (usize, Option<usize>) {
        (self.remaining, Some(self.remaining))
    }
}

impl ExactSizeIterator for SlotChildrenIter<'_> {
    fn len(&self) -> usize {
        self.remaining
    }
}

impl FusedIterator for SlotChildrenIter<'_> {}

impl SlotChildren {
    /// Creates an empty sequence with zero heap allocations.
    pub(crate) fn new() -> Self {
        Self {
            root: None,
            first_leaf: None,
            leaves: Vec::new(),
            free_leaves: Vec::new(),
            internals: Vec::new(),
            free_internals: Vec::new(),
            positions: HashMap::new(),
            len: 0,
            flat_cache: OnceLock::new(),
        }
    }

    /// Number of children in this slot. O(1).
    pub(crate) fn len(&self) -> usize {
        self.len
    }

    /// Whether this slot holds zero children. O(1).
    pub(crate) fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Whether `id` is present in this slot. O(1).
    pub(crate) fn contains(&self, id: &ComponentId) -> bool {
        self.positions.contains_key(id)
    }

    /// The 0-based sibling index of `id`, or `None` if absent. O(log n) (O(1) when `len <= 64`).
    pub(crate) fn index_of(&self, id: &ComponentId) -> Option<usize> {
        let &(leaf_id, slot) = self.positions.get(id)?;
        Some(self.rank_of_leaf_slot(leaf_id, usize::from(slot)))
    }

    /// The child at 0-based `index`, or `None` if `index >= len`. O(log n).
    pub(crate) fn get(&self, index: usize) -> Option<ComponentId> {
        if index >= self.len {
            return None;
        }
        let (leaf_id, local_idx) = self.locate_for_read(index);
        self.leaves[leaf_id as usize].items.get(local_idx).copied()
    }

    /// Inserts `id` at 0-based `index` (`0 <= index <= self.len()`). O(log n).
    ///
    /// Panics if `index > self.len()` or if `id` is already present.
    pub(crate) fn insert(&mut self, index: usize, id: ComponentId) {
        assert!(
            index <= self.len,
            "SlotChildren::insert index {index} out of bounds for len {}",
            self.len
        );
        assert!(
            !self.positions.contains_key(&id),
            "SlotChildren::insert duplicate ComponentId"
        );
        self.flat_cache.take();

        if self.root.is_none() {
            let leaf_id = self.alloc_leaf(Leaf {
                parent: None,
                prev: None,
                next: None,
                items: vec![id],
            });
            self.root = Some(NodeRef::Leaf(leaf_id));
            self.first_leaf = Some(leaf_id);
            self.positions.insert(id, (leaf_id, 0));
            self.len = 1;
            return;
        }

        let (leaf_id, local_idx) = self.locate_for_insert(index);
        {
            let leaf = &mut self.leaves[leaf_id as usize];
            leaf.items.insert(local_idx, id);
            for (offset, &item) in leaf.items[local_idx..].iter().enumerate() {
                self.positions
                    .insert(item, (leaf_id, (local_idx + offset) as u16));
            }
        }
        self.len += 1;
        self.adjust_ancestors(NodeRef::Leaf(leaf_id), true);

        if self.leaves[leaf_id as usize].items.len() > LEAF_CAP {
            self.split_leaf(leaf_id);
        }
    }

    /// Removes and returns the child at 0-based `index` (`index < self.len()`). O(log n).
    ///
    /// Panics if `index >= self.len()`.
    pub(crate) fn remove_at(&mut self, index: usize) -> ComponentId {
        assert!(
            index < self.len,
            "SlotChildren::remove_at index {index} out of bounds for len {}",
            self.len
        );
        let (leaf_id, local_idx) = self.locate_for_read(index);
        self.remove_from_leaf(leaf_id, local_idx)
    }

    /// Removes `id` if present and returns its 0-based index before removal. O(log n).
    pub(crate) fn remove_id(&mut self, id: &ComponentId) -> Option<usize> {
        let &(leaf_id, slot) = self.positions.get(id)?;
        let index = self.rank_of_leaf_slot(leaf_id, usize::from(slot));
        let removed = self.remove_from_leaf(leaf_id, usize::from(slot));
        debug_assert_eq!(removed, *id);
        Some(index)
    }

    /// Iterates over all children in exact sibling order.
    pub(crate) fn iter(&self) -> SlotChildrenIter<'_> {
        SlotChildrenIter {
            leaves: &self.leaves,
            leaf_id: self.first_leaf,
            offset: 0,
            remaining: self.len,
        }
    }

    /// Collects all children into a fresh `Vec<ComponentId>` in exact sibling order.
    pub(crate) fn to_vec(&self) -> Vec<ComponentId> {
        let mut out = Vec::with_capacity(self.len);
        let mut cursor = self.first_leaf;
        while let Some(leaf_id) = cursor {
            let leaf = &self.leaves[leaf_id as usize];
            out.extend_from_slice(&leaf.items);
            cursor = leaf.next;
        }
        debug_assert_eq!(out.len(), self.len);
        out
    }

    /// Bulk-builds a balanced `SlotChildren` from `items` in O(n) time.
    ///
    /// Panics if `items` contains duplicate [`ComponentId`]s.
    pub(crate) fn from_vec(items: Vec<ComponentId>) -> Self {
        let total = items.len();
        if total == 0 {
            return Self::new();
        }
        let mut positions = HashMap::with_capacity(total);
        if total <= LEAF_CAP {
            for (slot, &id) in items.iter().enumerate() {
                let prior = positions.insert(id, (0, slot as u16));
                assert!(
                    prior.is_none(),
                    "SlotChildren::from_vec duplicate ComponentId"
                );
            }
            return Self {
                root: Some(NodeRef::Leaf(0)),
                first_leaf: Some(0),
                leaves: vec![Leaf {
                    parent: None,
                    prev: None,
                    next: None,
                    items,
                }],
                free_leaves: Vec::new(),
                internals: Vec::new(),
                free_internals: Vec::new(),
                positions,
                len: total,
                flat_cache: OnceLock::new(),
            };
        }

        let num_leaves = total.div_ceil(LEAF_CAP);
        let base = total / num_leaves;
        let extra = total % num_leaves;
        let mut iter = items.into_iter();
        let mut leaves = Vec::with_capacity(num_leaves);
        let mut level: Vec<(NodeRef, usize)> = Vec::with_capacity(num_leaves);

        for leaf_idx in 0..num_leaves {
            let chunk_len = base + usize::from(leaf_idx < extra);
            let mut chunk = Vec::with_capacity(LEAF_CAP);
            for slot in 0..chunk_len {
                let id = iter.next().expect("chunk sizes sum to total");
                let prior = positions.insert(id, (leaf_idx as u32, slot as u16));
                assert!(
                    prior.is_none(),
                    "SlotChildren::from_vec duplicate ComponentId"
                );
                chunk.push(id);
            }
            let prev = leaf_idx.checked_sub(1).map(|p| p as u32);
            let next = (leaf_idx + 1 < num_leaves).then_some((leaf_idx + 1) as u32);
            leaves.push(Leaf {
                parent: None,
                prev,
                next,
                items: chunk,
            });
            level.push((NodeRef::Leaf(leaf_idx as u32), chunk_len));
        }

        let mut internals: Vec<Internal> = Vec::new();
        while level.len() > 1 {
            let count = level.len();
            let num_parents = count.div_ceil(INTERNAL_CAP);
            let p_base = count / num_parents;
            let p_extra = count % num_parents;
            let mut next_level = Vec::with_capacity(num_parents);
            let mut level_iter = level.into_iter();

            for p_offset in 0..num_parents {
                let width = p_base + usize::from(p_offset < p_extra);
                let parent_id = internals.len() as u32;
                let mut children = Vec::with_capacity(width);
                let mut counts = Vec::with_capacity(width);
                let mut sum = 0usize;
                for _ in 0..width {
                    let (child, c_len) = level_iter.next().expect("parent widths sum to level");
                    match child {
                        NodeRef::Leaf(id) => leaves[id as usize].parent = Some(parent_id),
                        NodeRef::Internal(id) => internals[id as usize].parent = Some(parent_id),
                    }
                    children.push(child);
                    counts.push(c_len);
                    sum += c_len;
                }
                internals.push(Internal {
                    parent: None,
                    children,
                    counts,
                });
                next_level.push((NodeRef::Internal(parent_id), sum));
            }
            level = next_level;
        }

        Self {
            root: Some(level[0].0),
            first_leaf: Some(0),
            leaves,
            free_leaves: Vec::new(),
            internals,
            free_internals: Vec::new(),
            positions,
            len: total,
            flat_cache: OnceLock::new(),
        }
    }

    /// Returns a contiguous slice of all children in sibling order.
    ///
    /// O(1) zero-allocation for empty and single-leaf (`<= 64` children) slots; lazily caches a
    /// flattened `Vec` for multi-leaf slots until the next mutation.
    pub(crate) fn as_slice(&self) -> &[ComponentId] {
        match self.root {
            None => &[],
            Some(NodeRef::Leaf(leaf_id)) => self.leaves[leaf_id as usize].items.as_slice(),
            Some(NodeRef::Internal(_)) => self.flat_cache.get_or_init(|| self.to_vec()).as_slice(),
        }
    }

    // ---- internal B+ tree primitives --------------------------------------------------------

    fn alloc_leaf(&mut self, leaf: Leaf) -> u32 {
        if let Some(id) = self.free_leaves.pop() {
            self.leaves[id as usize] = leaf;
            id
        } else {
            let id = self.leaves.len() as u32;
            self.leaves.push(leaf);
            id
        }
    }

    fn alloc_internal(&mut self, internal: Internal) -> u32 {
        if let Some(id) = self.free_internals.pop() {
            self.internals[id as usize] = internal;
            id
        } else {
            let id = self.internals.len() as u32;
            self.internals.push(internal);
            id
        }
    }

    fn node_parent(&self, node: NodeRef) -> Option<u32> {
        match node {
            NodeRef::Leaf(id) => self.leaves[id as usize].parent,
            NodeRef::Internal(id) => self.internals[id as usize].parent,
        }
    }

    fn set_parent(&mut self, node: NodeRef, parent: Option<u32>) {
        match node {
            NodeRef::Leaf(id) => self.leaves[id as usize].parent = parent,
            NodeRef::Internal(id) => self.internals[id as usize].parent = parent,
        }
    }

    fn rank_of_leaf_slot(&self, leaf_id: u32, slot: usize) -> usize {
        let mut rank = slot;
        let mut current = NodeRef::Leaf(leaf_id);
        let mut parent = self.leaves[leaf_id as usize].parent;
        while let Some(parent_id) = parent {
            let node = &self.internals[parent_id as usize];
            for (&child, &count) in node.children.iter().zip(node.counts.iter()) {
                if child == current {
                    break;
                }
                rank += count;
            }
            current = NodeRef::Internal(parent_id);
            parent = node.parent;
        }
        rank
    }

    fn locate_for_read(&self, index: usize) -> (u32, usize) {
        let mut node = self.root.expect("non-empty tree has a root");
        let mut rem = index;
        loop {
            match node {
                NodeRef::Leaf(leaf_id) => return (leaf_id, rem),
                NodeRef::Internal(int_id) => {
                    let internal = &self.internals[int_id as usize];
                    let mut descended = false;
                    for (&child, &count) in internal.children.iter().zip(internal.counts.iter()) {
                        if rem < count {
                            node = child;
                            descended = true;
                            break;
                        }
                        rem -= count;
                    }
                    debug_assert!(descended, "index within tree length must descend");
                }
            }
        }
    }

    fn locate_for_insert(&self, index: usize) -> (u32, usize) {
        let mut node = self.root.expect("non-empty tree has a root");
        let mut rem = index;
        loop {
            match node {
                NodeRef::Leaf(leaf_id) => return (leaf_id, rem),
                NodeRef::Internal(int_id) => {
                    let internal = &self.internals[int_id as usize];
                    let mut descended = false;
                    for (&child, &count) in internal.children.iter().zip(internal.counts.iter()) {
                        if rem <= count {
                            node = child;
                            descended = true;
                            break;
                        }
                        rem -= count;
                    }
                    debug_assert!(descended, "insert index <= len must descend");
                }
            }
        }
    }

    fn adjust_ancestors(&mut self, mut child: NodeRef, add: bool) {
        while let Some(parent_id) = self.node_parent(child) {
            let parent = &mut self.internals[parent_id as usize];
            let pos = parent
                .children
                .iter()
                .position(|&c| c == child)
                .expect("child must exist in its parent");
            if add {
                parent.counts[pos] += 1;
            } else {
                parent.counts[pos] -= 1;
            }
            child = NodeRef::Internal(parent_id);
        }
    }

    fn split_leaf(&mut self, leaf_id: u32) {
        let (right_items, left_len, parent, old_next) = {
            let leaf = &mut self.leaves[leaf_id as usize];
            let mid = leaf.items.len() / 2;
            let right_items = leaf.items.split_off(mid);
            (right_items, leaf.items.len(), leaf.parent, leaf.next)
        };
        let right_len = right_items.len();
        let right_id = self.alloc_leaf(Leaf {
            parent,
            prev: Some(leaf_id),
            next: old_next,
            items: right_items,
        });
        for (slot, &item) in self.leaves[right_id as usize].items.iter().enumerate() {
            self.positions.insert(item, (right_id, slot as u16));
        }
        self.leaves[leaf_id as usize].next = Some(right_id);
        if let Some(next_id) = old_next {
            self.leaves[next_id as usize].prev = Some(right_id);
        }
        self.insert_split_child(
            parent,
            NodeRef::Leaf(leaf_id),
            left_len,
            NodeRef::Leaf(right_id),
            right_len,
        );
    }

    fn insert_split_child(
        &mut self,
        mut parent: Option<u32>,
        mut left: NodeRef,
        mut left_len: usize,
        mut right: NodeRef,
        mut right_len: usize,
    ) {
        loop {
            let Some(parent_id) = parent else {
                let new_root_id = self.alloc_internal(Internal {
                    parent: None,
                    children: vec![left, right],
                    counts: vec![left_len, right_len],
                });
                self.set_parent(left, Some(new_root_id));
                self.set_parent(right, Some(new_root_id));
                self.root = Some(NodeRef::Internal(new_root_id));
                return;
            };

            let overflow = {
                let node = &mut self.internals[parent_id as usize];
                let pos = node
                    .children
                    .iter()
                    .position(|&c| c == left)
                    .expect("split left child must exist in its parent");
                node.counts[pos] = left_len;
                node.children.insert(pos + 1, right);
                node.counts.insert(pos + 1, right_len);
                node.children.len() > INTERNAL_CAP
            };
            if !overflow {
                return;
            }

            let (right_children, right_counts, left_total, right_total, grandparent) = {
                let node = &mut self.internals[parent_id as usize];
                let mid = node.children.len() / 2;
                let right_children = node.children.split_off(mid);
                let right_counts = node.counts.split_off(mid);
                let left_total: usize = node.counts.iter().sum();
                let right_total: usize = right_counts.iter().sum();
                (
                    right_children,
                    right_counts,
                    left_total,
                    right_total,
                    node.parent,
                )
            };
            let new_right_id = self.alloc_internal(Internal {
                parent: grandparent,
                children: right_children,
                counts: right_counts,
            });
            let moved_count = self.internals[new_right_id as usize].children.len();
            for idx in 0..moved_count {
                let child = self.internals[new_right_id as usize].children[idx];
                self.set_parent(child, Some(new_right_id));
            }
            parent = grandparent;
            left = NodeRef::Internal(parent_id);
            left_len = left_total;
            right = NodeRef::Internal(new_right_id);
            right_len = right_total;
        }
    }

    fn unlink_and_free_leaf(&mut self, leaf_id: u32) {
        let (prev, next) = {
            let leaf = &mut self.leaves[leaf_id as usize];
            leaf.items.clear();
            leaf.parent = None;
            (leaf.prev.take(), leaf.next.take())
        };
        match prev {
            Some(prev_id) => self.leaves[prev_id as usize].next = next,
            None => self.first_leaf = next,
        }
        if let Some(next_id) = next {
            self.leaves[next_id as usize].prev = prev;
        }
        self.free_leaves.push(leaf_id);
    }

    fn remove_from_leaf(&mut self, leaf_id: u32, local_idx: usize) -> ComponentId {
        self.flat_cache.take();
        let (removed, remaining_len, parent) = {
            let leaf = &mut self.leaves[leaf_id as usize];
            let removed = leaf.items.remove(local_idx);
            let old_pos = self.positions.remove(&removed);
            debug_assert_eq!(old_pos, Some((leaf_id, local_idx as u16)));
            for (offset, &item) in leaf.items[local_idx..].iter().enumerate() {
                self.positions
                    .insert(item, (leaf_id, (local_idx + offset) as u16));
            }
            (removed, leaf.items.len(), leaf.parent)
        };
        self.len -= 1;
        self.adjust_ancestors(NodeRef::Leaf(leaf_id), false);

        let Some(parent_id) = parent else {
            if remaining_len == 0 {
                self.root = None;
                self.first_leaf = None;
                self.leaves.clear();
                self.free_leaves.clear();
                self.internals.clear();
                self.free_internals.clear();
                debug_assert_eq!(self.len, 0);
                debug_assert!(self.positions.is_empty());
            }
            return removed;
        };

        if remaining_len >= LEAF_MIN {
            return removed;
        }

        let (pos, left_leaf, right_leaf) = {
            let p = &self.internals[parent_id as usize];
            let pos = p
                .children
                .iter()
                .position(|&c| c == NodeRef::Leaf(leaf_id))
                .expect("leaf must exist in its parent");
            let left_leaf = pos.checked_sub(1).map(|i| match p.children[i] {
                NodeRef::Leaf(id) => id,
                NodeRef::Internal(_) => unreachable!("leaf sibling must be a leaf"),
            });
            let right_leaf = (pos + 1 < p.children.len()).then(|| match p.children[pos + 1] {
                NodeRef::Leaf(id) => id,
                NodeRef::Internal(_) => unreachable!("leaf sibling must be a leaf"),
            });
            (pos, left_leaf, right_leaf)
        };

        // Try borrowing one item from left sibling.
        if let Some(left_id) = left_leaf {
            if self.leaves[left_id as usize].items.len() > LEAF_MIN {
                let borrowed = self.leaves[left_id as usize]
                    .items
                    .pop()
                    .expect("left sibling has > LEAF_MIN items");
                let target = &mut self.leaves[leaf_id as usize];
                target.items.insert(0, borrowed);
                for (slot, &item) in target.items.iter().enumerate() {
                    self.positions.insert(item, (leaf_id, slot as u16));
                }
                let p = &mut self.internals[parent_id as usize];
                p.counts[pos - 1] -= 1;
                p.counts[pos] += 1;
                return removed;
            }
        }

        // Try borrowing one item from right sibling.
        if let Some(right_id) = right_leaf {
            if self.leaves[right_id as usize].items.len() > LEAF_MIN {
                let borrowed = self.leaves[right_id as usize].items.remove(0);
                for (slot, &item) in self.leaves[right_id as usize].items.iter().enumerate() {
                    self.positions.insert(item, (right_id, slot as u16));
                }
                let new_slot = self.leaves[leaf_id as usize].items.len();
                self.leaves[leaf_id as usize].items.push(borrowed);
                self.positions.insert(borrowed, (leaf_id, new_slot as u16));
                let p = &mut self.internals[parent_id as usize];
                p.counts[pos] += 1;
                p.counts[pos + 1] -= 1;
                return removed;
            }
        }

        // Merge with an adjacent sibling.
        let (keep_id, drop_id, keep_pos, drop_pos) = if let Some(left_id) = left_leaf {
            (left_id, leaf_id, pos - 1, pos)
        } else {
            let right_id = right_leaf.expect("non-root leaf must have a sibling");
            (leaf_id, right_id, pos, pos + 1)
        };
        let drop_items = std::mem::take(&mut self.leaves[drop_id as usize].items);
        {
            let keep = &mut self.leaves[keep_id as usize];
            let base = keep.items.len();
            keep.items.reserve(drop_items.len());
            for (offset, item) in drop_items.into_iter().enumerate() {
                keep.items.push(item);
                self.positions
                    .insert(item, (keep_id, (base + offset) as u16));
            }
        }
        self.unlink_and_free_leaf(drop_id);
        {
            let p = &mut self.internals[parent_id as usize];
            let dropped_count = p.counts.remove(drop_pos);
            p.children.remove(drop_pos);
            p.counts[keep_pos] += dropped_count;
        }
        self.rebalance_internal(parent_id);
        removed
    }

    fn rebalance_internal(&mut self, mut node_id: u32) {
        loop {
            let (parent, child_count) = {
                let node = &self.internals[node_id as usize];
                (node.parent, node.children.len())
            };
            let Some(parent_id) = parent else {
                if child_count == 1 {
                    let sole_child = {
                        let node = &mut self.internals[node_id as usize];
                        node.counts.clear();
                        node.children.pop().expect("root has one child")
                    };
                    self.set_parent(sole_child, None);
                    self.root = Some(sole_child);
                    self.free_internals.push(node_id);
                }
                return;
            };

            if child_count >= INTERNAL_MIN {
                return;
            }

            let (pos, left_int, right_int) = {
                let p = &self.internals[parent_id as usize];
                let pos = p
                    .children
                    .iter()
                    .position(|&c| c == NodeRef::Internal(node_id))
                    .expect("internal node must exist in its parent");
                let left_int = pos.checked_sub(1).map(|i| match p.children[i] {
                    NodeRef::Internal(id) => id,
                    NodeRef::Leaf(_) => unreachable!("internal sibling must be internal"),
                });
                let right_int = (pos + 1 < p.children.len()).then(|| match p.children[pos + 1] {
                    NodeRef::Internal(id) => id,
                    NodeRef::Leaf(_) => unreachable!("internal sibling must be internal"),
                });
                (pos, left_int, right_int)
            };

            // Try borrowing one child from left sibling.
            if let Some(left_id) = left_int {
                if self.internals[left_id as usize].children.len() > INTERNAL_MIN {
                    let (borrowed_child, borrowed_count) = {
                        let left = &mut self.internals[left_id as usize];
                        (
                            left.children.pop().expect("left has > INTERNAL_MIN"),
                            left.counts.pop().expect("left has > INTERNAL_MIN"),
                        )
                    };
                    {
                        let target = &mut self.internals[node_id as usize];
                        target.children.insert(0, borrowed_child);
                        target.counts.insert(0, borrowed_count);
                    }
                    self.set_parent(borrowed_child, Some(node_id));
                    let p = &mut self.internals[parent_id as usize];
                    p.counts[pos - 1] -= borrowed_count;
                    p.counts[pos] += borrowed_count;
                    return;
                }
            }

            // Try borrowing one child from right sibling.
            if let Some(right_id) = right_int {
                if self.internals[right_id as usize].children.len() > INTERNAL_MIN {
                    let (borrowed_child, borrowed_count) = {
                        let right = &mut self.internals[right_id as usize];
                        (right.children.remove(0), right.counts.remove(0))
                    };
                    {
                        let target = &mut self.internals[node_id as usize];
                        target.children.push(borrowed_child);
                        target.counts.push(borrowed_count);
                    }
                    self.set_parent(borrowed_child, Some(node_id));
                    let p = &mut self.internals[parent_id as usize];
                    p.counts[pos] += borrowed_count;
                    p.counts[pos + 1] -= borrowed_count;
                    return;
                }
            }

            // Merge with an adjacent sibling.
            let (keep_id, drop_id, keep_pos, drop_pos) = if let Some(left_id) = left_int {
                (left_id, node_id, pos - 1, pos)
            } else {
                let right_id = right_int.expect("non-root internal must have a sibling");
                (node_id, right_id, pos, pos + 1)
            };
            let (drop_children, drop_counts) = {
                let drop = &mut self.internals[drop_id as usize];
                drop.parent = None;
                (
                    std::mem::take(&mut drop.children),
                    std::mem::take(&mut drop.counts),
                )
            };
            for &child in &drop_children {
                self.set_parent(child, Some(keep_id));
            }
            {
                let keep = &mut self.internals[keep_id as usize];
                keep.children.extend(drop_children);
                keep.counts.extend(drop_counts);
            }
            self.free_internals.push(drop_id);
            {
                let p = &mut self.internals[parent_id as usize];
                let dropped_count = p.counts.remove(drop_pos);
                p.children.remove(drop_pos);
                p.counts[keep_pos] += dropped_count;
            }
            node_id = parent_id;
        }
    }

    #[cfg(test)]
    fn check_invariants(&self) {
        assert_eq!(self.positions.len(), self.len);
        let Some(root) = self.root else {
            assert_eq!(self.len, 0);
            assert!(self.first_leaf.is_none());
            return;
        };

        let mut dfs_leaves = Vec::new();
        let total = self.verify_subtree(root, None, true, &mut dfs_leaves);
        assert_eq!(total, self.len);

        // Verify doubly-linked leaf chain matches DFS leaf order.
        let mut chain = Vec::new();
        let mut prev = None;
        let mut cursor = self.first_leaf;
        while let Some(leaf_id) = cursor {
            let leaf = &self.leaves[leaf_id as usize];
            assert_eq!(leaf.prev, prev);
            chain.push(leaf_id);
            prev = Some(leaf_id);
            cursor = leaf.next;
        }
        assert_eq!(chain, dfs_leaves);

        // Verify every item's position map entry, index_of, and get.
        let mut flat_idx = 0usize;
        for &leaf_id in &dfs_leaves {
            let leaf = &self.leaves[leaf_id as usize];
            for (slot, &id) in leaf.items.iter().enumerate() {
                assert_eq!(self.positions.get(&id), Some(&(leaf_id, slot as u16)));
                assert_eq!(self.index_of(&id), Some(flat_idx));
                assert_eq!(self.get(flat_idx), Some(id));
                assert!(self.contains(&id));
                flat_idx += 1;
            }
        }
        assert_eq!(flat_idx, self.len);
        assert_eq!(self.get(self.len), None);
    }

    #[cfg(test)]
    fn verify_subtree(
        &self,
        node: NodeRef,
        expected_parent: Option<u32>,
        is_root: bool,
        dfs_leaves: &mut Vec<u32>,
    ) -> usize {
        match node {
            NodeRef::Leaf(id) => {
                let leaf = &self.leaves[id as usize];
                assert_eq!(leaf.parent, expected_parent);
                assert!(leaf.items.len() <= LEAF_CAP);
                if is_root {
                    assert!(!leaf.items.is_empty());
                } else {
                    assert!(leaf.items.len() >= LEAF_MIN);
                }
                dfs_leaves.push(id);
                leaf.items.len()
            }
            NodeRef::Internal(id) => {
                let internal = &self.internals[id as usize];
                assert_eq!(internal.parent, expected_parent);
                assert_eq!(internal.children.len(), internal.counts.len());
                assert!(internal.children.len() <= INTERNAL_CAP);
                if is_root {
                    assert!(internal.children.len() >= 2);
                } else {
                    assert!(internal.children.len() >= INTERNAL_MIN);
                }
                let mut sum = 0usize;
                for (&child, &recorded_count) in
                    internal.children.iter().zip(internal.counts.iter())
                {
                    let actual = self.verify_subtree(child, Some(id), false, dfs_leaves);
                    assert_eq!(actual, recorded_count);
                    sum += actual;
                }
                sum
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cid(n: u32) -> ComponentId {
        let mut bytes = [0u8; 16];
        bytes[..4].copy_from_slice(&n.to_be_bytes());
        ComponentId::from_bytes(bytes)
    }

    struct Lcg(u64);

    impl Lcg {
        fn new(seed: u64) -> Self {
            Self(seed)
        }

        fn next_u64(&mut self) -> u64 {
            self.0 = self
                .0
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            self.0
        }

        fn gen_range(&mut self, bound: usize) -> usize {
            (self.next_u64() as usize) % bound
        }
    }

    fn assert_matches_vec(tree: &SlotChildren, model: &[ComponentId]) {
        assert_eq!(tree.len(), model.len());
        assert_eq!(tree.is_empty(), model.is_empty());
        assert_eq!(tree.to_vec(), model);
        assert_eq!(tree.as_slice(), model);
        assert_eq!(tree.iter().collect::<Vec<_>>(), model);
        assert_eq!(tree.iter().len(), model.len());
    }

    #[test]
    fn empty_and_single_leaf_basics() {
        let mut tree = SlotChildren::new();
        assert!(tree.is_empty());
        assert_eq!(tree.len(), 0);
        assert_eq!(tree.as_slice(), &[]);
        assert_eq!(tree.get(0), None);
        assert_eq!(tree.index_of(&cid(1)), None);
        assert_eq!(tree.remove_id(&cid(1)), None);
        tree.check_invariants();

        tree.insert(0, cid(10));
        tree.insert(0, cid(5));
        tree.insert(2, cid(20));
        tree.insert(1, cid(7));
        assert_matches_vec(&tree, &[cid(5), cid(7), cid(10), cid(20)]);
        tree.check_invariants();

        assert_eq!(tree.remove_id(&cid(7)), Some(1));
        assert_eq!(tree.remove_at(0), cid(5));
        assert_eq!(tree.remove_at(1), cid(20));
        assert_eq!(tree.remove_id(&cid(10)), Some(0));
        assert!(tree.is_empty());
        tree.check_invariants();
    }

    #[test]
    fn sequential_end_start_and_middle_inserts_exercise_height_three() {
        // 5,000 items exceed LEAF_CAP * INTERNAL_CAP = 4,096, exercising height-3 internal splits
        // and merges back down to empty.
        let count = 5_000u32;
        let mut tree = SlotChildren::new();
        let mut model = Vec::with_capacity(count as usize);

        for i in 0..count {
            let idx = match i % 3 {
                0 => model.len(),
                1 => 0,
                _ => model.len() / 2,
            };
            tree.insert(idx, cid(i));
            model.insert(idx, cid(i));
            if i.is_multiple_of(500) || i + 1 == count {
                assert_matches_vec(&tree, &model);
                tree.check_invariants();
            }
        }

        // Remove all elements in mixed order to force borrows, leaf merges, internal merges,
        // and root collapses all the way back to empty.
        let mut rng = Lcg::new(0x5eed_cafe);
        let mut step = 0usize;
        while !model.is_empty() {
            let idx = rng.gen_range(model.len());
            if step.is_multiple_of(2) {
                let id = model.remove(idx);
                assert_eq!(tree.remove_id(&id), Some(idx));
            } else {
                let expected = model.remove(idx);
                assert_eq!(tree.remove_at(idx), expected);
            }
            step += 1;
            if step.is_multiple_of(500) || model.is_empty() {
                assert_matches_vec(&tree, &model);
                tree.check_invariants();
            }
        }
    }

    #[test]
    fn from_vec_matches_every_boundary_size_and_supports_mutations() {
        for size in [
            0usize, 1, 31, 32, 63, 64, 65, 127, 128, 129, 256, 4096, 4097, 4500,
        ] {
            let mut model: Vec<ComponentId> = (0..size as u32).map(cid).collect();
            let mut tree = SlotChildren::from_vec(model.clone());
            assert_matches_vec(&tree, &model);
            tree.check_invariants();

            // Mutate after bulk-load to verify cached slices invalidate and splits/merges stay valid.
            let extra = cid(100_000);
            tree.insert(size / 2, extra);
            model.insert(size / 2, extra);
            assert_matches_vec(&tree, &model);
            tree.check_invariants();

            assert_eq!(tree.remove_id(&extra), Some(size / 2));
            model.remove(size / 2);
            assert_matches_vec(&tree, &model);
            tree.check_invariants();
        }
    }

    #[test]
    fn differential_randomized_stress_against_vec() {
        let mut tree = SlotChildren::new();
        let mut model: Vec<ComponentId> = Vec::new();
        let mut rng = Lcg::new(0x1234_5678_9abc_def0);
        let mut next_id = 1u32;

        for step in 0..8_000usize {
            let op = rng.gen_range(100);
            // Grow to ~600, oscillate heavily across split/borrow/merge thresholds, then drain.
            let insert_bias = if step < 2_000 {
                70
            } else if step < 6_000 {
                50
            } else {
                20
            };

            if model.is_empty() || op < insert_bias {
                let id = cid(next_id);
                next_id += 1;
                let idx = match rng.gen_range(4) {
                    0 => 0,
                    1 => model.len(),
                    2 => model.len() / 2,
                    _ => rng.gen_range(model.len() + 1),
                };
                tree.insert(idx, id);
                model.insert(idx, id);
            } else {
                let idx = rng.gen_range(model.len());
                if rng.gen_range(2) == 0 {
                    let expected = model.remove(idx);
                    assert_eq!(tree.remove_at(idx), expected);
                } else {
                    let id = model.remove(idx);
                    assert_eq!(tree.remove_id(&id), Some(idx));
                }
            }

            // Spot-check random lookups on every step.
            if !model.is_empty() {
                let probe = rng.gen_range(model.len());
                let expected = model[probe];
                assert_eq!(tree.get(probe), Some(expected));
                assert_eq!(tree.index_of(&expected), Some(probe));
                assert!(tree.contains(&expected));
            }
            assert_eq!(tree.index_of(&cid(u32::MAX)), None);

            if step.is_multiple_of(100) {
                assert_matches_vec(&tree, &model);
                tree.check_invariants();
            }
        }

        // Also test Clone & PartialEq independence (flat_cache reset on clone).
        let _ = tree.as_slice();
        let mut cloned = tree.clone();
        assert_eq!(cloned, tree);
        cloned.insert(0, cid(u32::MAX - 1));
        assert_ne!(cloned, tree);
        assert_matches_vec(&tree, &model);
        tree.check_invariants();
        cloned.check_invariants();
    }
}
