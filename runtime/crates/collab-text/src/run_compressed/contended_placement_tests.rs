//! RM4.7 T4 (audit CO6): a contended run head is placed in the segment index without a rebuild.
//!
//! Every comparison here is between the maintained segment index (`indexed_order`) and the order
//! of the pairwise comparator of SPEC-005 sections 6 and 8 (`rebuilt_order`, which is `spec_order`:
//! it reads the run table and no index), never between the index and itself. Since the RM4.7 review
//! fix (X1) the reference is that comparator, not the AtomId-ranked recompute that the first
//! version of this module used. The expected texts of the isolation tests are derived by hand from
//! SPEC-005 sections 6, 8.1, and 8.2, not from the code under test.

use super::*;
use crate::NoCausalContext;
use collab_types::ActorId;
use std::collections::HashSet;

fn text_id() -> TextId {
    TextId::from_bytes([4; 16])
}

fn actor(number: u32) -> ActorId {
    let mut bytes = [0u8; 16];
    bytes[12..].copy_from_slice(&number.to_be_bytes());
    ActorId::from_bytes(bytes)
}

/// The operation id of the first operation of actor `number`: ordered by actor, as `AtomId` is.
fn id(number: u32) -> OperationId {
    OperationId::new(actor(number), 1, 0).unwrap()
}

fn atom(run: OperationId, offset: u32) -> AtomRef {
    AtomRef::Atom(AtomId::new(run, offset))
}

fn check(state: &RunCompressedTextState, label: &str) {
    assert_eq!(
        state.indexed_order(),
        state.rebuilt_order(),
        "{label}: the placed order differs from the rebuilt order"
    );
    state.validate_segment_index();
}

// ---------------------------------------------------------------------------------------------
// Causal contexts
// ---------------------------------------------------------------------------------------------

/// Explicit happens-before sets: the dependencies of an operation are exactly what its author had
/// seen. Every operation that is not listed is concurrent.
#[derive(Default)]
struct World {
    deps: HashMap<OperationId, HashSet<OperationId>>,
    bodies: HashMap<OperationId, Body>,
    /// Write the inserts past the origin-order refusal of SPEC-005 section 5.1 (RM4.7 review fix,
    /// X3). The two tests of the sentinel regions use origins that no honest author composes (END
    /// as a left origin, START as a right origin), which the admission now refuses; the rebuild of
    /// a decoded snapshot still places such runs before the decoder refuses the snapshot, so the
    /// placement has to stay correct for them.
    past_the_origin_order_refusal: bool,
}

#[derive(Clone)]
enum Body {
    Insert {
        left: AtomRef,
        right: AtomRef,
        text: &'static str,
    },
    Delete {
        intervals: Vec<AtomInterval>,
    },
}

impl CausalContext for World {
    fn operation_happens_before(&self, candidate: OperationId, current: OperationId) -> bool {
        self.deps
            .get(&current)
            .is_some_and(|seen| seen.contains(&candidate))
    }
}

impl World {
    fn insert(
        &mut self,
        operation: OperationId,
        seen: &[OperationId],
        left: AtomRef,
        right: AtomRef,
        text: &'static str,
    ) {
        self.deps.insert(operation, seen.iter().copied().collect());
        self.bodies
            .insert(operation, Body::Insert { left, right, text });
    }

    fn delete(&mut self, operation: OperationId, seen: &[OperationId], target: AtomId) {
        self.deps.insert(operation, seen.iter().copied().collect());
        self.bodies.insert(
            operation,
            Body::Delete {
                intervals: vec![AtomInterval {
                    run_id: target.run_id,
                    start_scalar: target.scalar_offset,
                    scalar_count: 1,
                }],
            },
        );
    }

    /// Applies one operation and checks the placed order against the rebuilt order.
    fn deliver(&self, state: &mut RunCompressedTextState, operation: OperationId, label: &str) {
        match (&self.bodies[&operation], self.past_the_origin_order_refusal) {
            (Body::Insert { left, right, text }, true) => {
                let insert = TextInsertRun::new(text_id(), *left, *right, text).unwrap();
                // The origins are live atoms or sentinels, so they resolve to themselves.
                state.admit_run(operation, &insert, text, self, *left, *right);
            }
            (body, _) => apply_body(state, operation, body, self),
        }
        check(state, label);
    }

    /// Every delivery order of `operations` that respects the happens-before sets.
    fn delivery_orders(&self, operations: &[OperationId]) -> Vec<Vec<OperationId>> {
        fn extend(
            world: &World,
            operations: &[OperationId],
            delivered: &mut Vec<OperationId>,
            out: &mut Vec<Vec<OperationId>>,
        ) {
            if delivered.len() == operations.len() {
                out.push(delivered.clone());
                return;
            }
            for &candidate in operations {
                if delivered.contains(&candidate) {
                    continue;
                }
                let ready = world.deps[&candidate]
                    .iter()
                    .filter(|dependency| operations.contains(dependency))
                    .all(|dependency| delivered.contains(dependency));
                if ready {
                    delivered.push(candidate);
                    extend(world, operations, delivered, out);
                    delivered.pop();
                }
            }
        }
        let mut out = Vec::new();
        extend(self, operations, &mut Vec::new(), &mut out);
        out
    }

    /// Delivers `operations` in every admissible order to a fresh state each, expecting the same
    /// visible text from all of them, and no rebuild. Returns the number of orders.
    fn assert_every_order(&self, operations: &[OperationId], expected: &str, name: &str) -> usize {
        let orders = self.delivery_orders(operations);
        assert!(!orders.is_empty(), "{name}: no admissible delivery order");
        for (number, order) in orders.iter().enumerate() {
            let mut state = RunCompressedTextState::new(text_id());
            for &operation in order {
                self.deliver(&mut state, operation, &format!("{name} order {number}"));
            }
            assert_eq!(
                state.visible_text(),
                expected,
                "{name}: order {number} of {} converged to another text",
                orders.len()
            );
            assert_eq!(
                state.segment_index_rebuilds(),
                0,
                "{name}: order {number} rebuilt the segment index"
            );
        }
        orders.len()
    }
}

fn apply_body(
    state: &mut RunCompressedTextState,
    operation: OperationId,
    body: &Body,
    causal: &impl CausalContext,
) {
    match body {
        Body::Insert { left, right, text } => state
            .apply_insert_run(
                operation,
                &TextInsertRun::new(text_id(), *left, *right, text).unwrap(),
                causal,
            )
            .expect("insert is admitted"),
        Body::Delete { intervals } => state
            .apply_delete_atoms(
                operation,
                &TextDeleteAtoms {
                    text_id: text_id(),
                    intervals: intervals.clone(),
                },
                causal,
            )
            .expect("delete is admitted"),
    }
}

/// One seed run that precedes every other operation, all other operations being concurrent.
struct SeedBeforeAll(OperationId);

impl CausalContext for SeedBeforeAll {
    fn operation_happens_before(&self, candidate: OperationId, current: OperationId) -> bool {
        candidate == self.0 && current != self.0
    }
}

// ---------------------------------------------------------------------------------------------
// Test 1: the rebuild counter
// ---------------------------------------------------------------------------------------------

#[derive(Clone, Copy, Debug)]
enum Arrival {
    Ascending,
    Descending,
    Shuffled,
}

/// A seed run, then `count` single-scalar heads from distinct actors that share both origins
/// (`left = seed, right = END`), so every head after the first meets the same slot.
fn concurrent_heads(count: usize, arrival: Arrival) -> RunCompressedTextState {
    let seed = id(0);
    let causal = SeedBeforeAll(seed);
    let mut state = RunCompressedTextState::new(text_id());
    state
        .apply_insert_run(
            seed,
            &TextInsertRun::new(text_id(), AtomRef::Start, AtomRef::End, "s").unwrap(),
            &causal,
        )
        .unwrap();
    let mut actors: Vec<u32> = (1..=count as u32).collect();
    match arrival {
        Arrival::Ascending => {}
        Arrival::Descending => actors.reverse(),
        Arrival::Shuffled => {
            let mut rng = Rng::new(count as u64);
            for index in (1..actors.len()).rev() {
                actors.swap(index, rng.below(index + 1));
            }
        }
    }
    reset_placement_probe();
    for number in actors {
        state
            .apply_insert_run(
                id(number),
                &TextInsertRun::new(text_id(), atom(seed, 0), AtomRef::End, "x").unwrap(),
                &causal,
            )
            .unwrap();
    }
    state
}

#[test]
fn n_concurrent_heads_at_one_gap_never_rebuild_the_segment_index() {
    for (count, arrival) in [
        (100, Arrival::Ascending),
        (100, Arrival::Descending),
        (100, Arrival::Shuffled),
        (5_000, Arrival::Shuffled),
    ] {
        let state = concurrent_heads(count, arrival);
        let probe = placement_probe();
        assert_eq!(
            state.segment_index_rebuilds(),
            0,
            "{count} concurrent heads ({arrival:?}) rebuilt the segment index"
        );
        assert_eq!(
            probe.contended,
            count as u64 - 1,
            "{count} concurrent heads ({arrival:?}): every head after the first is contended"
        );
        // Equal right origins: ascending AtomId (SPEC-005 8.2), derived by hand.
        let expected: Vec<AtomId> = std::iter::once(AtomId::new(id(0), 0))
            .chain((1..=count as u32).map(|number| AtomId::new(id(number), 0)))
            .collect();
        assert_eq!(
            state.indexed_order(),
            expected,
            "{count} heads ({arrival:?})"
        );
        assert_eq!(
            state.rebuilt_order(),
            expected,
            "{count} heads ({arrival:?})"
        );
        state.validate_segment_index();
        assert_eq!(state.segment_index_rebuilds(), 0);
    }
}

// ---------------------------------------------------------------------------------------------
// Test 3: each rule in isolation
// ---------------------------------------------------------------------------------------------

#[test]
fn left_siblings_are_ordered_by_ascending_atom_id_in_every_delivery_order() {
    // B is a right child of A0, so four concurrent runs between A0 and B0 are left children of B0.
    let (a, b) = (id(1), id(2));
    let mut world = World::default();
    world.insert(a, &[], AtomRef::Start, AtomRef::End, "a");
    world.insert(b, &[a], atom(a, 0), AtomRef::End, "b");
    let concurrent = [(5, "p"), (6, "q"), (7, "r"), (8, "s")];
    for (number, text) in concurrent {
        world.insert(id(number), &[a, b], atom(a, 0), atom(b, 0), text);
    }
    let mut all = vec![a, b];
    all.extend(concurrent.iter().map(|(number, _)| id(*number)));
    reset_placement_probe();
    let orders = world.assert_every_order(&all, "apqrsb", "left siblings");
    assert_eq!(orders, 24);
    let probe = placement_probe();
    assert!(probe.contended > 0 && probe.left_side == probe.contended);
    assert!(
        probe.before_next > 0 && probe.after_previous > 0,
        "the new head was placed first, in the middle, and last: {probe:?}"
    );
}

/// P is the right child of START; A and B are concurrent left children of P0 (A first); the two
/// authors of X1 and X2 saw different atoms after A0, so their right origins differ.
fn right_origin_world() -> (World, [OperationId; 5]) {
    let (p, a, b, x1, x2) = (id(1), id(2), id(3), id(5), id(6));
    let mut world = World::default();
    world.insert(p, &[], AtomRef::Start, AtomRef::End, "p");
    world.insert(a, &[p], AtomRef::Start, atom(p, 0), "a");
    world.insert(b, &[p], AtomRef::Start, atom(p, 0), "b");
    world.insert(x1, &[p, a], atom(a, 0), atom(p, 0), "x");
    world.insert(x2, &[p, a, b], atom(a, 0), atom(b, 0), "y");
    (world, [p, a, b, x1, x2])
}

#[test]
fn right_siblings_with_different_right_origins_put_the_later_origin_first() {
    // X1 has right origin P0 and X2 has right origin B0, which occurs earlier, so X1 is traversed
    // first (SPEC-005 8.2): a x y b p.
    let (world, all) = right_origin_world();
    reset_placement_probe();
    let orders = world.assert_every_order(&all, "axybp", "different right origins");
    assert_eq!(
        orders, 5,
        "the admissible delivery orders, counted independently"
    );
    let probe = placement_probe();
    assert!(
        probe.right_side > 0,
        "X1 and X2 are right children of A0: {probe:?}"
    );
    assert!(
        probe.different_origin_comparisons > 0,
        "a rank was compared: {probe:?}"
    );
}

#[test]
fn right_siblings_with_equal_right_origins_put_the_lower_atom_id_first() {
    let (p, a) = (id(1), id(2));
    let mut world = World::default();
    world.insert(p, &[], AtomRef::Start, AtomRef::End, "p");
    world.insert(a, &[p], AtomRef::Start, atom(p, 0), "a");
    let concurrent = [(5, "x"), (6, "y"), (7, "z")];
    for (number, text) in concurrent {
        world.insert(id(number), &[p, a], atom(a, 0), atom(p, 0), text);
    }
    let mut all = vec![p, a];
    all.extend(concurrent.iter().map(|(number, _)| id(*number)));
    reset_placement_probe();
    let orders = world.assert_every_order(&all, "axyzp", "equal right origins");
    assert_eq!(orders, 6);
    assert_eq!(placement_probe().different_origin_comparisons, 0);
}

#[test]
fn a_right_origin_that_is_a_tombstone_still_ranks_by_the_complete_order() {
    // B0 is deleted before the author of Q composes its insert, so Q's right origin is the
    // tombstone (SPEC-005 section 7 chooses the right origin including tombstones). R saw neither
    // B nor its deletion. R's right origin P0 occurs later, so R comes first: visible a r q p.
    let (p, a, b, d, q, r) = (id(1), id(2), id(3), id(4), id(5), id(6));
    let mut world = World::default();
    world.insert(p, &[], AtomRef::Start, AtomRef::End, "p");
    world.insert(a, &[p], AtomRef::Start, atom(p, 0), "a");
    world.insert(b, &[p], AtomRef::Start, atom(p, 0), "b");
    world.delete(d, &[p, a, b], AtomId::new(b, 0));
    world.insert(q, &[p, a, b, d], atom(a, 0), atom(b, 0), "q");
    world.insert(r, &[p, a], atom(a, 0), atom(p, 0), "r");
    let orders = world.assert_every_order(&[p, a, b, d, q, r], "arqp", "tombstone right origin");
    assert_eq!(
        orders, 7,
        "the admissible delivery orders, counted independently"
    );
}

#[test]
fn a_previous_sibling_with_right_descendants_is_passed_over_to_its_rightmost_atom() {
    // Left children of B0 in id order: D(4), C1(5) with the right descendant V, X(7). X goes after
    // the last atom of C1's subtree: through the implicit chain of "cc", then V.
    let (a, b, c1, v, x, d) = (id(1), id(2), id(5), id(6), id(7), id(4));
    let mut world = World::default();
    world.insert(a, &[], AtomRef::Start, AtomRef::End, "a");
    world.insert(b, &[a], atom(a, 0), AtomRef::End, "b");
    world.insert(c1, &[a, b], atom(a, 0), atom(b, 0), "cc");
    world.insert(v, &[a, b, c1], atom(c1, 1), atom(b, 0), "v");
    world.insert(x, &[a, b], atom(a, 0), atom(b, 0), "x");
    world.insert(d, &[a, b], atom(a, 0), atom(b, 0), "d");
    reset_placement_probe();
    let orders = world.assert_every_order(&[a, b, c1, v, x, d], "adccvxb", "previous subtree");
    assert_eq!(
        orders, 12,
        "the admissible delivery orders, counted independently"
    );
    let probe = placement_probe();
    assert!(
        probe.last_atom_moves > 0,
        "the descent to the last atom moved: {probe:?}"
    );
}

#[test]
fn a_next_sibling_with_left_descendants_is_preceded_at_its_leftmost_atom() {
    // Left children of B0: X(5) and Y(7); W is a left child of Y0, so the first atom of Y's
    // subtree is W0 and X goes before it: a x w yy b.
    let (a, b, y, w, x) = (id(1), id(2), id(7), id(8), id(5));
    let mut world = World::default();
    world.insert(a, &[], AtomRef::Start, AtomRef::End, "a");
    world.insert(b, &[a], atom(a, 0), AtomRef::End, "b");
    world.insert(y, &[a, b], atom(a, 0), atom(b, 0), "yy");
    world.insert(w, &[a, b, y], atom(a, 0), atom(y, 0), "w");
    world.insert(x, &[a, b], atom(a, 0), atom(b, 0), "x");
    reset_placement_probe();
    let orders = world.assert_every_order(&[a, b, y, w, x], "axwyyb", "next subtree");
    assert_eq!(
        orders, 3,
        "the admissible delivery orders, counted independently"
    );
    let probe = placement_probe();
    assert!(
        probe.first_atom_moves > 0,
        "the descent to the first atom moved: {probe:?}"
    );
}

#[test]
fn right_side_siblings_with_right_descendants_and_left_descendants_keep_their_blocks_whole() {
    // X1 (right origin P0) comes first and has the right descendant V; X2 (right origin B0) has
    // the left descendant W. Blocks: [x v] [w y]: a x v w y b p.
    let (p, a, b, x1, x2, v, w) = (id(1), id(2), id(3), id(5), id(6), id(7), id(8));
    let mut world = World::default();
    world.insert(p, &[], AtomRef::Start, AtomRef::End, "p");
    world.insert(a, &[p], AtomRef::Start, atom(p, 0), "a");
    world.insert(b, &[p], AtomRef::Start, atom(p, 0), "b");
    world.insert(x1, &[p, a], atom(a, 0), atom(p, 0), "x");
    world.insert(x2, &[p, a, b], atom(a, 0), atom(b, 0), "y");
    world.insert(v, &[p, a, x1], atom(x1, 0), atom(p, 0), "v");
    world.insert(w, &[p, a, b, x2], atom(a, 0), atom(x2, 0), "w");
    let orders = world.assert_every_order(&[p, a, b, x1, x2, v, w], "axvwybp", "right blocks");
    assert_eq!(
        orders, 16,
        "the admissible delivery orders, counted independently"
    );
}

#[test]
fn a_sole_child_of_end_with_the_right_slot_occupied_precedes_the_right_children() {
    // Origins that no honest author composes and that the admission refuses since the RM4.7 review
    // fix (X3), written past the refusal (see `World::past_the_origin_order_refusal`): Y has the
    // left origin END (a right child of END), Z and T have the right origin START with START
    // already holding a right child (left children of START), and X has the right origin END while
    // its left origin already has a right child (a left child of END). The in-order traversal puts
    // START's left children first, then START's subtree, then END's left children, then END's
    // right children: s t a b x y y2.
    let (a, b, y, y2, x, s, t) = (id(1), id(2), id(3), id(5), id(4), id(6), id(7));
    let mut world = World {
        past_the_origin_order_refusal: true,
        ..World::default()
    };
    world.insert(a, &[], AtomRef::Start, AtomRef::End, "a");
    world.insert(b, &[a], atom(a, 0), AtomRef::End, "b");
    world.insert(y, &[a], AtomRef::End, AtomRef::End, "y");
    world.insert(y2, &[a], AtomRef::End, AtomRef::End, "z");
    world.insert(x, &[a, b], atom(a, 0), AtomRef::End, "x");
    world.insert(s, &[a], AtomRef::Start, AtomRef::Start, "s");
    world.insert(t, &[a], AtomRef::Start, AtomRef::Start, "t");
    reset_placement_probe();
    let orders = world.assert_every_order(&[a, b, y, y2, x, s, t], "stabxyz", "sentinels");
    assert_eq!(
        orders, 360,
        "the admissible delivery orders, counted independently"
    );
    let probe = placement_probe();
    assert!(probe.at_end > 0, "a contended head under END: {probe:?}");
    assert!(
        probe.sole_child > 0,
        "a sole child of END with the right slot occupied: {probe:?}"
    );
}

#[test]
fn a_sole_right_child_of_start_with_the_left_slot_occupied_follows_the_left_children() {
    // The mirror of the previous test, written past the refusal of the origin order as well. A is a
    // right child of END and B a right child of A0. H has the left origin A0, which has the right
    // child B, and the right origin START, so it is a left child of START. X is then the first
    // right child of START while START already has a left child: START's left children come
    // first, then START's right children, then END's region: h x a b.
    let (a, b, h, x) = (id(1), id(2), id(3), id(4));
    let mut world = World {
        past_the_origin_order_refusal: true,
        ..World::default()
    };
    world.insert(a, &[], AtomRef::End, AtomRef::End, "a");
    world.insert(b, &[a], atom(a, 0), AtomRef::End, "b");
    world.insert(h, &[a, b], atom(a, 0), AtomRef::Start, "h");
    world.insert(x, &[], AtomRef::Start, AtomRef::End, "x");
    reset_placement_probe();
    let orders = world.assert_every_order(&[a, b, h, x], "hxab", "sole child of START");
    assert_eq!(
        orders, 4,
        "the admissible delivery orders, counted independently"
    );
    let probe = placement_probe();
    assert!(
        probe.sole_child > 0 && probe.at_start > 0,
        "a sole right child of START with the left slot occupied: {probe:?}"
    );
}

// ---------------------------------------------------------------------------------------------
// Test 4: the operation count
// ---------------------------------------------------------------------------------------------

/// Actor 0 types `chunks` runs of 100 scalars forward; every other operation is concurrent with
/// the others and sees the whole chain. `extra` lists the dependencies of the non-chain operations.
struct ChainThenConcurrent {
    extra: HashMap<OperationId, Vec<OperationId>>,
}

impl CausalContext for ChainThenConcurrent {
    fn operation_happens_before(&self, candidate: OperationId, current: OperationId) -> bool {
        if candidate.actor_id == actor(0) {
            current.actor_id != actor(0) || candidate.actor_sequence < current.actor_sequence
        } else {
            self.extra
                .get(&current)
                .is_some_and(|seen| seen.contains(&candidate))
        }
    }
}

/// The chain, then `heads` concurrent single-scalar heads at the gap after the last chain scalar
/// (actors 10, 20, ...), the head of actor 50 with a left chain of two nested runs and the head of
/// actor 80 with a right chain of two nested runs. Returns the state, the context, and the left
/// origin of the contended slot.
fn contended_slot(
    chunks: u64,
    heads: u32,
) -> (RunCompressedTextState, ChainThenConcurrent, AtomRef) {
    let text: String = "abcdefghij".repeat(10);
    let mut state = RunCompressedTextState::new(text_id());
    let mut context = ChainThenConcurrent {
        extra: HashMap::new(),
    };
    let mut left = AtomRef::Start;
    for sequence in 1..=chunks {
        let run = OperationId::new(actor(0), sequence, 0).unwrap();
        state
            .apply_insert_run(
                run,
                &TextInsertRun::new(text_id(), left, AtomRef::End, &text).unwrap(),
                &context,
            )
            .unwrap();
        left = atom(run, 99);
    }
    for number in 1..=heads {
        state
            .apply_insert_run(
                id(10 * number),
                &TextInsertRun::new(text_id(), left, AtomRef::End, "x").unwrap(),
                &context,
            )
            .unwrap();
    }
    // Two nested left descendants of the head of actor 50: W1 before it, W2 before W1.
    let (w1, w2) = (id(51), id(52));
    context.extra.insert(w1, vec![id(50)]);
    context.extra.insert(w2, vec![id(50), w1]);
    state
        .apply_insert_run(
            w1,
            &TextInsertRun::new(text_id(), left, atom(id(50), 0), "w").unwrap(),
            &context,
        )
        .unwrap();
    state
        .apply_insert_run(
            w2,
            &TextInsertRun::new(text_id(), left, atom(w1, 0), "w").unwrap(),
            &context,
        )
        .unwrap();
    // Two nested right descendants of the final head (10 * heads): V1 after it, V2 after V1.
    let last_head = id(10 * heads);
    let (v1, v2) = (id(10 * heads + 1), id(10 * heads + 2));
    context.extra.insert(v1, vec![last_head]);
    context.extra.insert(v2, vec![last_head, v1]);
    state
        .apply_insert_run(
            v1,
            &TextInsertRun::new(text_id(), atom(last_head, 0), AtomRef::End, "v").unwrap(),
            &context,
        )
        .unwrap();
    state
        .apply_insert_run(
            v2,
            &TextInsertRun::new(text_id(), atom(v1, 0), AtomRef::End, "v").unwrap(),
            &context,
        )
        .unwrap();
    (state, context, left)
}

fn steps_of_one_more_insert(chunks: u64, heads: u32, actor_number: u32) -> u64 {
    let (mut state, context, left) = contended_slot(chunks, heads);
    assert_eq!(state.segment_index_rebuilds(), 0);
    reset_placement_probe();
    state
        .apply_insert_run(
            id(actor_number),
            &TextInsertRun::new(text_id(), left, AtomRef::End, "n").unwrap(),
            &context,
        )
        .unwrap();
    let probe = placement_probe();
    assert_eq!(probe.contended, 1, "the measured insert is contended");
    assert_eq!(state.segment_index_rebuilds(), 0);
    state.validate_segment_index();
    probe.steps
}

#[test]
fn a_contended_insert_costs_the_same_steps_at_one_thousand_and_one_hundred_thousand_scalars() {
    // Actor 45 sorts between the heads of 40 and 50: the next sibling has the left chain of two.
    // Actor (10 * heads + 15) sorts after every head: the previous sibling has the right chain of two.
    for (is_last, descent) in [(false, "first atom"), (true, "last atom")] {
        let actor_for_heads = |heads: u32| if is_last { 10 * heads + 15 } else { 45 };
        let small = steps_of_one_more_insert(10, 8, actor_for_heads(8));
        let large = steps_of_one_more_insert(1_000, 8, actor_for_heads(8));
        let more_heads = steps_of_one_more_insert(10, 16, actor_for_heads(16));
        eprintln!(
            "steps ({descent}): {small} at 1,000 scalars, {large} at 100,000 scalars, {more_heads} with 16 heads"
        );
        assert!(small > 0, "{descent}: the counter measures nothing");
        assert_eq!(
            small, large,
            "{descent}: the steps of a contended insert depend on the text size"
        );
        // Negative control: more concurrent heads cost more steps, so the counter measures work.
        assert!(
            more_heads > small,
            "{descent}: 16 heads cost {more_heads} steps, 8 heads cost {small}"
        );
    }
}

/// RM4.7 review fix, X6: a seed scalar S, then a previous sibling Z that is a run of `length`
/// scalars (a right child of S with the right origin END), then the head X that is concurrent with
/// Z at the same slot (also a right child of S, right origin END, and the greater identity, so it
/// follows Z). The placement of X goes after the last atom of the subtree of Z, which is the last
/// scalar of the run of Z. Returns the steps of that one contended insert.
fn steps_after_a_previous_sibling_run_of(length: u32) -> u64 {
    let (seed, z, x) = (id(1), id(5), id(9));
    let causal = SeedBeforeAll(seed);
    let mut state = RunCompressedTextState::new(text_id());
    state
        .apply_insert_run(
            seed,
            &TextInsertRun::new(text_id(), AtomRef::Start, AtomRef::End, "s").unwrap(),
            &causal,
        )
        .unwrap();
    state
        .apply_insert_run(
            z,
            &TextInsertRun::new(
                text_id(),
                atom(seed, 0),
                AtomRef::End,
                &"z".repeat(length as usize),
            )
            .unwrap(),
            &causal,
        )
        .unwrap();
    reset_placement_probe();
    state
        .apply_insert_run(
            x,
            &TextInsertRun::new(text_id(), atom(seed, 0), AtomRef::End, "x").unwrap(),
            &causal,
        )
        .unwrap();
    let probe = placement_probe();
    assert_eq!(probe.contended, 1, "the measured insert is contended");
    assert_eq!(probe.after_previous, 1, "X follows the previous sibling Z");
    assert_eq!(state.segment_index_rebuilds(), 0);
    assert_eq!(state.visible_text().chars().last(), Some('x'));
    assert_eq!(state.indexed_order(), state.spec_order());
    probe.steps
}

#[test]
fn a_contended_insert_after_a_previous_sibling_run_costs_the_same_steps_for_any_run_length() {
    let short = steps_after_a_previous_sibling_run_of(100);
    let long = steps_after_a_previous_sibling_run_of(200_000);
    eprintln!("steps after a previous sibling run: {short} for 100 scalars, {long} for 200,000");
    assert!(short > 0, "the counter measures nothing");
    assert_eq!(
        short, long,
        "the steps of a contended insert depend on the length of the previous sibling run"
    );
}

struct BaseAndTailBeforeConcurrent {
    b0: OperationId,
    b1: OperationId,
    tail_actor: ActorId,
}

impl CausalContext for BaseAndTailBeforeConcurrent {
    fn operation_happens_before(&self, candidate: OperationId, current: OperationId) -> bool {
        if current == self.b0 || current == self.b1 {
            return false;
        }
        if current.actor_id == self.tail_actor {
            return candidate == self.b1
                || (candidate.actor_id == self.tail_actor
                    && candidate.actor_sequence < current.actor_sequence);
        }
        candidate == self.b0 || candidate == self.b1 || candidate.actor_id == self.tail_actor
    }
}

#[test]
fn a_contended_right_insert_and_decode_scale_logarithmically_in_concurrent_heads() {
    const HEADS: usize = 1_024;
    let b0 = id(1);
    let b1 = id(2);
    let tail_actor = actor(3);
    let causal = BaseAndTailBeforeConcurrent { b0, b1, tail_actor };

    let mut state = RunCompressedTextState::new(text_id());
    state
        .apply_insert_run(
            b0,
            &TextInsertRun::new(text_id(), AtomRef::Start, AtomRef::End, "0").unwrap(),
            &causal,
        )
        .unwrap();
    state
        .apply_insert_run(
            b1,
            &TextInsertRun::new(text_id(), AtomRef::Start, AtomRef::End, "1").unwrap(),
            &causal,
        )
        .unwrap();

    reset_placement_probe();
    let mut right_origins = Vec::with_capacity(HEADS);
    let mut prev_tail = atom(b1, 0);
    for seq in 1..=HEADS as u64 {
        let r_op = OperationId::new(tail_actor, seq, 0).unwrap();
        state
            .apply_insert_run(
                r_op,
                &TextInsertRun::new(text_id(), prev_tail, AtomRef::End, "r").unwrap(),
                &causal,
            )
            .unwrap();
        prev_tail = atom(r_op, 0);
        right_origins.push(r_op);
    }
    let uncontended_probe = placement_probe();
    assert_eq!(
        (
            uncontended_probe.contended,
            uncontended_probe.steps,
            uncontended_probe.different_origin_comparisons,
        ),
        (0, 0, 0),
        "uncontended right-side inserts must perform zero sibling comparisons or rank lookups"
    );

    // Assign actor IDs in ascending index order (actor(10_000 + i)), while right origins r_0..r_1023
    // are ordered left-to-right, so SPEC-005 8.2 order (r_1023 first -> actor(11_023) .. actor(10_000))
    // is the exact reverse of ascending AtomId order; then deliver in deterministic shuffled order.
    let mut order: Vec<usize> = (0..HEADS).collect();
    let mut rng = Rng::new(0x411a_1024);
    for index in (1..order.len()).rev() {
        order.swap(index, rng.below(index + 1));
    }

    for &i in &order[..HEADS - 1] {
        let head_op = id(10_000 + i as u32);
        state
            .apply_insert_run(
                head_op,
                &TextInsertRun::new(text_id(), atom(b0, 0), atom(right_origins[i], 0), "h")
                    .unwrap(),
                &causal,
            )
            .unwrap();
    }

    reset_placement_probe();
    let final_idx = order[HEADS - 1];
    let final_op = id(10_000 + final_idx as u32);
    state
        .apply_insert_run(
            final_op,
            &TextInsertRun::new(
                text_id(),
                atom(b0, 0),
                atom(right_origins[final_idx], 0),
                "h",
            )
            .unwrap(),
            &causal,
        )
        .unwrap();
    let last_probe = placement_probe();
    assert_eq!(last_probe.contended, 1);
    assert_eq!(last_probe.right_side, 1);
    assert_eq!(state.segment_index_rebuilds(), 0);
    assert!(
        state.has_right_slot_whose_order_differs_from_atom_id_order(),
        "contended slot must order right siblings differently from AtomId order"
    );
    assert_eq!(state.complete_atom_order(), state.spec_order());

    let encoded_bytes = state.canonical_bytes().unwrap();
    let cbor = collab_codec::decode_canonical(&encoded_bytes).unwrap();
    reset_placement_probe();
    let decoded = RunCompressedTextState::from_canonical_cbor(cbor).unwrap();
    let decode_probe = placement_probe();
    assert_eq!(decoded.segment_index_rebuilds(), 1);
    assert_eq!(decoded.complete_atom_order(), state.complete_atom_order());
    assert_eq!(decoded.complete_atom_order(), decoded.spec_order());
    decoded.validate_segment_index();

    eprintln!(
        "1024-head contended right slot: 1024th insert steps = {}, full decode steps = {}",
        last_probe.steps, decode_probe.steps
    );
    assert!(
        last_probe.steps <= 32 && decode_probe.steps <= 20_000,
        "expected O(log k) contended right placement (1024th insert steps <= 32, decode steps <= 20000), \
         observed 1024th insert steps = {}, decode steps = {}",
        last_probe.steps,
        decode_probe.steps
    );
}

// ---------------------------------------------------------------------------------------------
// Test 2: the seeded differential
// ---------------------------------------------------------------------------------------------

struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        Rng(seed.wrapping_mul(0x2545_f491_4f6c_dd1d) ^ 0x9e37_79b9_7f4a_7c15)
    }

    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut mixed = self.0;
        mixed = (mixed ^ (mixed >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        mixed = (mixed ^ (mixed >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        mixed ^ (mixed >> 31)
    }

    fn below(&mut self, bound: usize) -> usize {
        (self.next() % bound as u64) as usize
    }

    fn chance(&mut self, numerator: u64, denominator: u64) -> bool {
        self.next() % denominator < numerator
    }
}

#[derive(Default)]
struct History {
    ops: Vec<(OperationId, Body)>,
    deps: HashMap<OperationId, HashSet<OperationId>>,
    index: HashMap<OperationId, usize>,
    scalars: HashMap<OperationId, u32>,
}

impl CausalContext for History {
    fn operation_happens_before(&self, candidate: OperationId, current: OperationId) -> bool {
        self.deps
            .get(&current)
            .is_some_and(|seen| seen.contains(&candidate))
    }
}

struct Replica {
    state: RunCompressedTextState,
    seen: HashSet<OperationId>,
}

#[derive(Default, Debug)]
struct Coverage {
    histories: u64,
    inserts: u64,
    deletes: u64,
    /// Operations whose author had not seen every earlier operation of the history.
    behind_authors: u64,
    multi_scalar_runs: u64,
    gaps_inside_a_run: u64,
    gaps_at_start: u64,
    right_origin_end: u64,
    right_origin_tombstone: u64,
    applications: u64,
    /// Histories in which two right siblings with different right origins were ranked.
    histories_with_different_origins: u64,
}

const TEXTS: [&str; 8] = ["a", "bc", "d\u{e9}", "\u{1f600}x", "fgh", "ijkl", "m", "no"];

/// Applies the operation at `op_index` to a replica that has seen all of its dependencies, and
/// checks the placed order against the rebuilt order.
fn deliver(history: &History, replica: &mut Replica, op_index: usize, label: &str) {
    let (operation, body) = &history.ops[op_index];
    assert!(
        history.deps[operation]
            .iter()
            .all(|dependency| replica.seen.contains(dependency)),
        "{label}: an operation was delivered before its dependencies"
    );
    apply_body(&mut replica.state, *operation, body, history);
    replica.seen.insert(*operation);
    check(&replica.state, label);
    assert_eq!(
        replica.state.segment_index_rebuilds(),
        0,
        "{label}: a local or remote insert rebuilt the segment index"
    );
}

/// Brings `replica` up to operation `target` and everything it depends on, in a random order that
/// respects causality.
fn catch_up(history: &History, replica: &mut Replica, target: usize, rng: &mut Rng, label: &str) {
    let (operation, _) = &history.ops[target];
    let mut pending: Vec<usize> = history.deps[operation]
        .iter()
        .chain(std::iter::once(operation))
        .filter(|candidate| !replica.seen.contains(candidate))
        .map(|candidate| history.index[candidate])
        .collect();
    // The hash set has no order: sort, so that the seeded choice below is reproducible.
    pending.sort_unstable();
    while !pending.is_empty() {
        let ready: Vec<usize> = pending
            .iter()
            .copied()
            .filter(|&candidate| {
                history.deps[&history.ops[candidate].0]
                    .iter()
                    .all(|dependency| replica.seen.contains(dependency))
            })
            .collect();
        let pick = ready[rng.below(ready.len())];
        deliver(history, replica, pick, label);
        pending.retain(|&candidate| candidate != pick);
    }
}

fn run_history(seed: u64, coverage: &mut Coverage) {
    let mut rng = Rng::new(seed);
    let actors = 3 + rng.below(5);
    let operations = 30 + rng.below(31);
    let mut history = History::default();
    let mut replicas: Vec<Replica> = (0..actors)
        .map(|_| Replica {
            state: RunCompressedTextState::new(text_id()),
            seen: HashSet::new(),
        })
        .collect();
    let mut sequences = vec![0u64; actors];
    let mut hot: Vec<AtomRef> = Vec::new();
    // How often an author synchronizes before it writes differs by history, from almost always
    // (a few concurrent operations) to almost never (long concurrent batches).
    let sync_denominator = [2u64, 3, 4, 8, 16][rng.below(5)];

    for step in 0..operations {
        let author = rng.below(actors);
        // Partial synchronization: one operation and its dependencies, never everything.
        if rng.chance(1, sync_denominator) && !history.ops.is_empty() {
            let target = rng.below(history.ops.len());
            catch_up(
                &history,
                &mut replicas[author],
                target,
                &mut rng,
                &format!("seed {seed} step {step} sync"),
            );
        }
        if replicas[author].seen.len() < history.ops.len() {
            coverage.behind_authors += 1;
        }
        // The author derives its origins from the order of the pairwise SPEC-005 comparator
        // (`spec_order`, which reads the run table only), not from the tree under test.
        let order = replicas[author].state.rebuilt_order();
        let visible = replicas[author].state.visible_atoms();
        let visible_set: HashSet<AtomId> = visible.iter().copied().collect();
        let position: HashMap<AtomId, usize> = order
            .iter()
            .enumerate()
            .map(|(index, atom)| (*atom, index))
            .collect();

        sequences[author] += 1;
        let operation = OperationId::new(actor_for(author), sequences[author], 0).unwrap();
        let deletion = !visible.is_empty() && rng.chance(1, 5);
        let body = if deletion {
            let first = rng.below(visible.len());
            let wanted = 1 + rng.below(3);
            let mut count = 1u32;
            while (count as usize) < wanted {
                match visible.get(first + count as usize) {
                    Some(next)
                        if next.run_id == visible[first].run_id
                            && next.scalar_offset == visible[first].scalar_offset + count =>
                    {
                        count += 1
                    }
                    _ => break,
                }
            }
            coverage.deletes += 1;
            Body::Delete {
                intervals: vec![AtomInterval {
                    run_id: visible[first].run_id,
                    start_scalar: visible[first].scalar_offset,
                    scalar_count: count,
                }],
            }
        } else {
            // A gap between visible atoms: the left origin is the visible atom to its left (or
            // START) and the right origin is the first atom after it in the complete order,
            // tombstones included (SPEC-005 section 7).
            let gap = {
                let hot_gap = hot.iter().filter_map(|candidate| match candidate {
                    AtomRef::Start => Some(0),
                    AtomRef::Atom(atom) => visible
                        .iter()
                        .position(|visible_atom| visible_atom == atom)
                        .map(|index| index + 1),
                    AtomRef::End => None,
                });
                let hot_gaps: Vec<usize> = hot_gap.collect();
                if rng.chance(1, 16) {
                    0
                } else if rng.chance(1, 16) {
                    visible.len()
                } else if !hot_gaps.is_empty() && rng.chance(1, 2) {
                    hot_gaps[rng.below(hot_gaps.len())]
                } else {
                    rng.below(visible.len() + 1)
                }
            };
            let left = if gap == 0 {
                AtomRef::Start
            } else {
                AtomRef::Atom(visible[gap - 1])
            };
            let after_left = match left {
                AtomRef::Atom(atom) => position[&atom] + 1,
                _ => 0,
            };
            let right = order
                .get(after_left)
                .map(|atom| AtomRef::Atom(*atom))
                .unwrap_or(AtomRef::End);
            let text = TEXTS[rng.below(TEXTS.len())];
            // Later authors continue typing at the gap of this insert (its left origin) and after
            // the run it creates (its last scalar), the two places where concurrent runs meet.
            hot.push(left);
            hot.push(AtomRef::Atom(AtomId::new(
                operation,
                text.chars().count() as u32 - 1,
            )));
            while hot.len() > 8 {
                hot.remove(0);
            }
            coverage.inserts += 1;
            if text.chars().count() > 1 {
                coverage.multi_scalar_runs += 1;
            }
            if left == AtomRef::Start {
                coverage.gaps_at_start += 1;
            }
            if let AtomRef::Atom(atom) = left {
                if atom.scalar_offset + 1 < history.scalars[&atom.run_id] {
                    coverage.gaps_inside_a_run += 1;
                }
            }
            match right {
                AtomRef::End => coverage.right_origin_end += 1,
                AtomRef::Atom(atom) if !visible_set.contains(&atom) => {
                    coverage.right_origin_tombstone += 1
                }
                _ => {}
            }
            history
                .scalars
                .insert(operation, text.chars().count() as u32);
            Body::Insert { left, right, text }
        };

        let seen = replicas[author].seen.clone();
        history.deps.insert(operation, seen);
        history.index.insert(operation, history.ops.len());
        history.ops.push((operation, body));
        let op_index = history.ops.len() - 1;
        deliver(
            &history,
            &mut replicas[author],
            op_index,
            &format!("seed {seed} step {step} author {author}"),
        );
        coverage.applications += 1;
    }

    // Everybody receives everything, each in its own random causal order, and all converge.
    let last = history.ops.len() - 1;
    for (number, replica) in replicas.iter_mut().enumerate() {
        for target in 0..=last {
            if !replica.seen.contains(&history.ops[target].0) {
                catch_up(
                    &history,
                    replica,
                    target,
                    &mut rng,
                    &format!("seed {seed} final sync of replica {number}"),
                );
                coverage.applications += 1;
            }
        }
    }
    let reference = replicas[0].state.canonical_bytes().unwrap();
    for (number, replica) in replicas.iter().enumerate() {
        assert_eq!(
            replica.state.canonical_bytes().unwrap(),
            reference,
            "seed {seed}: replica {number} did not converge"
        );
        assert_eq!(
            replica.state.visible_text(),
            replicas[0].state.visible_text()
        );
        assert_eq!(replica.state.segment_index_rebuilds(), 0);
        // A decode of the converged state rebuilds the order of the live replica (RM4.7 review
        // fix, X1), and the rebuilt index is the order of the pairwise comparator.
        let decoded =
            RunCompressedTextState::from_canonical_cbor(replica.state.canonical_cbor().unwrap())
                .unwrap();
        assert_eq!(
            decoded.indexed_order(),
            replica.state.indexed_order(),
            "seed {seed}: the decode of replica {number} orders the text differently"
        );
        assert_eq!(decoded.indexed_order(), decoded.rebuilt_order());
        decoded.validate_segment_index();
    }
    coverage.histories += 1;
}

fn actor_for(author: usize) -> ActorId {
    actor(author as u32 + 1)
}

#[test]
fn three_hundred_seeded_histories_place_every_head_where_the_rebuild_puts_it() {
    reset_placement_probe();
    let mut coverage = Coverage::default();
    for seed in 0..300 {
        let before = placement_probe().different_origin_comparisons;
        run_history(seed, &mut coverage);
        if placement_probe().different_origin_comparisons > before {
            coverage.histories_with_different_origins += 1;
        }
    }
    let probe = placement_probe();
    eprintln!("coverage: {coverage:?}\nprobe: {probe:?}");
    // The differential is not vacuous: contention on both sides, at START, with a next and with a
    // previous sibling, descents that moved, rank comparisons, and every kind of gap.
    assert_eq!(coverage.histories, 300);
    assert!(coverage.inserts >= 3_000, "{coverage:?}");
    assert!(coverage.deletes >= 500, "{coverage:?}");
    assert!(
        coverage.behind_authors * 2 >= coverage.inserts + coverage.deletes,
        "{coverage:?}"
    );
    assert!(coverage.multi_scalar_runs >= 1_000, "{coverage:?}");
    assert!(coverage.gaps_inside_a_run >= 200, "{coverage:?}");
    assert!(coverage.gaps_at_start >= 300, "{coverage:?}");
    assert!(coverage.right_origin_end >= 300, "{coverage:?}");
    assert!(coverage.right_origin_tombstone >= 100, "{coverage:?}");
    assert!(probe.contended >= 1_500, "{probe:?}");
    assert!(probe.left_side >= 500, "{probe:?}");
    assert!(probe.right_side >= 500, "{probe:?}");
    assert!(probe.at_start >= 100, "{probe:?}");
    assert!(probe.before_next >= 500, "{probe:?}");
    assert!(probe.after_previous >= 300, "{probe:?}");
    assert!(probe.first_atom_moves >= 100, "{probe:?}");
    assert!(probe.last_atom_moves >= 100, "{probe:?}");
    assert!(probe.different_origin_comparisons >= 500, "{probe:?}");
    // Exactly 57 of seeds 0..300 contain a right-side slot with two distinct right origins once
    // `right_child_at_end` reads the ordered head index in O(1) without a cold `known == None`
    // increment on equal-origin slots.
    assert!(
        coverage.histories_with_different_origins >= 50,
        "{coverage:?}"
    );
    assert_eq!(
        probe.splits, 0,
        "a contended placement never splits a segment: the first atom of a subtree is a run head \
         and its last atom is the final scalar of a run, so both sit on a segment edge"
    );
}

// ---------------------------------------------------------------------------------------------
// Test 3, helper level: the rules that no admitted history reaches or that need the internals
// ---------------------------------------------------------------------------------------------

/// The segments of the index as `(run, start, count)`, in order.
fn segments_of(state: &RunCompressedTextState) -> Vec<(OperationId, u32, u32)> {
    state
        .segments
        .iter_in_order()
        .map(|node| {
            let node = state.segments.node(node);
            (node.run_id, node.start_scalar, node.scalar_count)
        })
        .collect()
}

/// A head at `(parent, Right)` whose parent is not the last scalar of its run: no admitted history
/// produces it (a left origin with a chain successor always makes the head a left child), but a
/// decoded snapshot is not checked for it, so the descents must give the same answer as the
/// rebuild for it.
fn craft_right_head(
    state: &mut RunCompressedTextState,
    run: OperationId,
    parent: AtomId,
    right_origin: AtomRef,
    text: &str,
) {
    let entry = RunEntry::new(
        run,
        AtomRef::Atom(parent),
        right_origin,
        Box::from(text),
        Side::Right,
    );
    let scalar_count = entry.scalar_count;
    state.run_segments.insert(
        run,
        smallvec![RunSegment {
            start_scalar: 0,
            scalar_count,
            deleted: false,
        }],
    );
    state.runs.insert(run, entry);
    state.rebuild_segment_index().unwrap();
}

#[test]
fn the_chain_child_is_a_right_sibling_of_a_head_at_the_same_atom() {
    // S = "ab" has the chain child S1 as the right child of S0; T is a head at (S0, Right) as
    // well. Both have the right origin END: the lower AtomId is traversed first (8.2).
    let state_with = |t: OperationId, right_origin: AtomRef| {
        let s = id(5);
        let mut state = RunCompressedTextState::new(text_id());
        state
            .apply_insert_run(
                s,
                &TextInsertRun::new(text_id(), AtomRef::Start, AtomRef::End, "ab").unwrap(),
                &NoCausalContext,
            )
            .unwrap();
        craft_right_head(&mut state, t, AtomId::new(s, 0), right_origin, "t");
        (state, s)
    };

    // T sorts after S: S0 S1 T0, so the last right child of S0 is T0 and the last atom is T0.
    let (state, s) = state_with(id(9), AtomRef::End);
    let t = id(9);
    assert_eq!(
        state.rebuilt_order(),
        vec![AtomId::new(s, 0), AtomId::new(s, 1), AtomId::new(t, 0)]
    );
    assert_eq!(
        state.right_child_at_end(atom(s, 0), true),
        Some(AtomId::new(t, 0))
    );
    assert_eq!(
        state.right_child_at_end(atom(s, 0), false),
        Some(AtomId::new(s, 1))
    );
    assert_eq!(
        state.last_atom_of_subtree(AtomId::new(s, 0)),
        AtomId::new(t, 0)
    );

    // T sorts before S: S0 T0 S1, so the last right child of S0 is the chain child S1.
    let (state, s) = state_with(id(1), AtomRef::End);
    let t = id(1);
    assert_eq!(
        state.rebuilt_order(),
        vec![AtomId::new(s, 0), AtomId::new(t, 0), AtomId::new(s, 1)]
    );
    assert_eq!(
        state.right_child_at_end(atom(s, 0), true),
        Some(AtomId::new(s, 1))
    );
    assert_eq!(
        state.last_atom_of_subtree(AtomId::new(s, 0)),
        AtomId::new(s, 1)
    );

    // T has the earlier right origin S1, the chain child has END: the later origin first, so the
    // chain child precedes T whatever the identifiers: S0 S1 T0.
    let (state, s) = state_with(id(1), atom(id(5), 1));
    let t = id(1);
    assert_eq!(
        state.rebuilt_order(),
        vec![AtomId::new(s, 0), AtomId::new(s, 1), AtomId::new(t, 0)]
    );
    assert_eq!(
        state.right_child_at_end(atom(s, 0), true),
        Some(AtomId::new(t, 0))
    );
    assert_eq!(
        state.last_atom_of_subtree(AtomId::new(s, 0)),
        AtomId::new(t, 0)
    );
}

#[test]
fn the_rank_of_an_atom_counts_the_tombstones_before_it() {
    let mut state = RunCompressedTextState::new(text_id());
    let run = id(3);
    state
        .apply_insert_run(
            run,
            &TextInsertRun::new(text_id(), AtomRef::Start, AtomRef::End, "abc").unwrap(),
            &NoCausalContext,
        )
        .unwrap();
    let deleter = OperationId::new(actor(3), 1, 1).unwrap();
    state
        .apply_delete_atoms(
            deleter,
            &TextDeleteAtoms {
                text_id: text_id(),
                intervals: vec![AtomInterval {
                    run_id: run,
                    start_scalar: 1,
                    scalar_count: 1,
                }],
            },
            &NoCausalContext,
        )
        .unwrap();
    assert_eq!(state.visible_text(), "ac");
    assert_eq!(state.complete_rank(AtomRef::Start), 0);
    assert_eq!(state.complete_rank(atom(run, 0)), 1);
    assert_eq!(
        state.complete_rank(atom(run, 1)),
        2,
        "a tombstone has a rank"
    );
    assert_eq!(state.complete_rank(atom(run, 2)), 3, "after the tombstone");
    assert_eq!(state.complete_rank(AtomRef::End), usize::MAX);
}

#[test]
fn the_slot_neighbours_of_a_head_follow_the_sibling_order() {
    let (world, all) = right_origin_world();
    let mut state = RunCompressedTextState::new(text_id());
    for operation in all {
        world.deliver(&mut state, operation, "neighbours");
    }
    let (a, x1, x2) = (id(2), id(5), id(6));
    // Slot (A0, Right): X1 (right origin P0, later) then X2 (right origin B0).
    assert_eq!(
        state.slot_neighbours(x1, atom(a, 0), Side::Right),
        (None, Some(AtomId::new(x2, 0)))
    );
    assert_eq!(
        state.slot_neighbours(x2, atom(a, 0), Side::Right),
        (Some(AtomId::new(x1, 0)), None)
    );
    // Slot (P0, Left): A then B, by AtomId.
    let (p, b) = (id(1), id(3));
    assert_eq!(
        state.slot_neighbours(a, atom(p, 0), Side::Left),
        (None, Some(AtomId::new(b, 0)))
    );
    assert_eq!(
        state.slot_neighbours(b, atom(p, 0), Side::Left),
        (Some(AtomId::new(a, 0)), None)
    );
}

#[test]
fn a_segment_boundary_inside_a_segment_splits_it_and_keeps_widths_and_order() {
    let text = "a\u{e9}\u{1f600}bcdef";
    let run = id(7);
    let fresh = || {
        let mut state = RunCompressedTextState::new(text_id());
        state
            .apply_insert_run(
                run,
                &TextInsertRun::new(text_id(), AtomRef::Start, AtomRef::End, text).unwrap(),
                &NoCausalContext,
            )
            .unwrap();
        state
    };
    let widths = |state: &RunCompressedTextState, from: u32, to: u32| {
        let node = state.segments.node_containing(run, from).unwrap();
        let node = state.segments.node(node);
        assert_eq!((node.start_scalar, node.end_scalar()), (from, to));
        let entry = &state.runs[&run];
        assert_eq!(node.utf8_len, entry.utf8_between(from, to));
        assert_eq!(node.utf16_len, entry.utf16_between(from, to));
    };

    // Already on an edge: nothing splits.
    let mut state = fresh();
    state.segment_starting_at(AtomId::new(run, 0));
    state.segment_ending_at(AtomId::new(run, 7));
    assert_eq!(segments_of(&state), vec![(run, 0, 8)]);

    // In the middle: `a e-acute astral | b c d e f`, starting at scalar 3.
    let mut state = fresh();
    let node = state.segment_starting_at(AtomId::new(run, 3));
    assert_eq!(state.segments.node(node).start_scalar, 3);
    assert_eq!(segments_of(&state), vec![(run, 0, 3), (run, 3, 5)]);
    widths(&state, 0, 3);
    widths(&state, 3, 8);
    assert_eq!(state.indexed_order(), state.rebuilt_order());

    // Ending at scalar 4: the original node keeps the left piece.
    let mut state = fresh();
    let node = state.segment_ending_at(AtomId::new(run, 4));
    assert_eq!(state.segments.node(node).end_scalar(), 5);
    assert_eq!(segments_of(&state), vec![(run, 0, 5), (run, 5, 3)]);
    widths(&state, 0, 5);
    widths(&state, 5, 8);

    // At the first scalar and at the last scalar.
    let mut state = fresh();
    state.segment_ending_at(AtomId::new(run, 0));
    assert_eq!(segments_of(&state), vec![(run, 0, 1), (run, 1, 7)]);
    widths(&state, 0, 1);
    widths(&state, 1, 8);
    let mut state = fresh();
    state.segment_starting_at(AtomId::new(run, 7));
    assert_eq!(segments_of(&state), vec![(run, 0, 7), (run, 7, 1)]);
    widths(&state, 0, 7);
    widths(&state, 7, 8);
    assert_eq!(state.indexed_order(), state.rebuilt_order());
}
