//! The pairwise FugueMax comparator of SPEC-005 section 8, shared by the two oracle models (RM4.7
//! review fix, X1).
//!
//! Both `RTextState` and `ReferenceTextState` store one logical atom per scalar, each with its
//! parent, its side, and its right origin (section 6). This module orders two atoms, or two
//! references, from those three fields alone, by the rules of the specification and by no other
//! structure: the ancestor rule (an ancestor precedes the atoms of its right subtree and follows
//! the atoms of its left subtree), left siblings by ascending `AtomId` (8.1), and right siblings by
//! the later right origin first and then the lower `AtomId` (8.2), the right origins being compared
//! by this same comparator. The recursion ends because a right origin is causally prior to its atom.
//!
//! Before the RM4.7 review fix `RTextState` ranked right origins by their position in a separate
//! AtomId-ordered traversal, which is not the order of 8.2: on the history H1 of the review it gave
//! `Z0XYPQWE` where the specification gives `Z0YXPQWE`. It now uses this comparator, which
//! `ReferenceTextState` already used. The production state does not use this code: its reference
//! is `spec_order` in `collab-text`, a separate implementation, so a mistake here cannot hide the
//! same mistake there.

use std::cmp::Ordering;

use collab_text::Side;
use collab_types::{AtomId, AtomRef};

/// The three fields of a logical atom that the comparator reads.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Placement {
    pub parent: AtomRef,
    pub side: Side,
    pub right_origin: AtomRef,
}

/// A store of logical atoms that the comparator reads.
pub(crate) trait AtomTree {
    /// The placement of the atom `id`. An atom on a path or a sibling is known to the model.
    fn placement(&self, id: AtomId) -> Placement;
}

/// Total order of two atom references in the complete logical traversal, computed pairwise
/// (SPEC-005 section 8) without a precomputed position array. START is the global minimum and END
/// the global maximum (section 3).
pub(crate) fn compare_refs<T: AtomTree + ?Sized>(tree: &T, a: AtomRef, b: AtomRef) -> Ordering {
    if a == b {
        return Ordering::Equal;
    }
    match (a, b) {
        (AtomRef::Start, _) => Ordering::Less,
        (_, AtomRef::Start) => Ordering::Greater,
        (AtomRef::End, _) => Ordering::Greater,
        (_, AtomRef::End) => Ordering::Less,
        (AtomRef::Atom(ia), AtomRef::Atom(ib)) => compare_atoms(tree, ia, ib),
    }
}

fn compare_atoms<T: AtomTree + ?Sized>(tree: &T, a: AtomId, b: AtomId) -> Ordering {
    let path_a = path_root_first(tree, a);
    let path_b = path_root_first(tree, b);
    // Atoms rooted under START precede atoms rooted under END.
    if path_a[0] != path_b[0] {
        return if path_a[0] == AtomRef::Start {
            Ordering::Less
        } else {
            Ordering::Greater
        };
    }
    let mut i = 1;
    loop {
        let a_more = i < path_a.len();
        let b_more = i < path_b.len();
        match (a_more, b_more) {
            // Identical paths would mean a == b, already handled.
            (false, false) => return Ordering::Equal,
            // `a` is an ancestor of `b`: `b` lies in one of `a`'s subtrees.
            (false, true) => {
                return if ref_side(tree, path_b[i]) == Side::Left {
                    Ordering::Greater
                } else {
                    Ordering::Less
                };
            }
            // `b` is an ancestor of `a`.
            (true, false) => {
                return if ref_side(tree, path_a[i]) == Side::Left {
                    Ordering::Less
                } else {
                    Ordering::Greater
                };
            }
            (true, true) => {
                if path_a[i] == path_b[i] {
                    i += 1;
                    continue;
                }
                // First divergence: the two nodes are siblings under the shared ancestor
                // path_a[i - 1].
                return compare_siblings(tree, path_a[i], path_b[i]);
            }
        }
    }
}

/// Path from the root sentinel down to `id`, e.g. `[START, .., Atom(id)]`.
fn path_root_first<T: AtomTree + ?Sized>(tree: &T, id: AtomId) -> Vec<AtomRef> {
    let mut path = vec![AtomRef::Atom(id)];
    let mut current = tree.placement(id).parent;
    loop {
        path.push(current);
        match current {
            AtomRef::Atom(parent) => current = tree.placement(parent).parent,
            AtomRef::Start | AtomRef::End => break,
        }
    }
    path.reverse();
    path
}

fn ref_side<T: AtomTree + ?Sized>(tree: &T, atom_ref: AtomRef) -> Side {
    match atom_ref {
        AtomRef::Atom(id) => tree.placement(id).side,
        AtomRef::Start | AtomRef::End => {
            unreachable!("interior path nodes are always atoms")
        }
    }
}

/// Sibling order for two child references of the same parent (SPEC-005 section 8.1/8.2). Left
/// children precede right children; the per-side rule then breaks the tie.
pub(crate) fn compare_siblings<T: AtomTree + ?Sized>(tree: &T, x: AtomRef, y: AtomRef) -> Ordering {
    let (x_id, y_id) = match (x, y) {
        (AtomRef::Atom(x_id), AtomRef::Atom(y_id)) => (x_id, y_id),
        _ => unreachable!("siblings are always atoms"),
    };
    let x_placement = tree.placement(x_id);
    let y_placement = tree.placement(y_id);
    if x_placement.side != y_placement.side {
        // Left children are emitted before the parent, right children after.
        return if x_placement.side == Side::Left {
            Ordering::Less
        } else {
            Ordering::Greater
        };
    }
    match x_placement.side {
        // SPEC-005 section 8.1.
        Side::Left => x_id.cmp(&y_id),
        // SPEC-005 section 8.2: the sibling whose right origin occurs LATER in the stable causal
        // order is traversed first; ties break by lower AtomId. Right origins are causally prior,
        // so the recursion ends.
        Side::Right => {
            match compare_refs(tree, x_placement.right_origin, y_placement.right_origin) {
                Ordering::Greater => Ordering::Less,
                Ordering::Less => Ordering::Greater,
                Ordering::Equal => x_id.cmp(&y_id),
            }
        }
    }
}
