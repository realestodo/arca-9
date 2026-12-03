//! RM4.7 review fix, X3: admission enforces the origin order of SPEC-005 section 5.1.
//!
//! A run's left origin must occur before its right origin in the order that both origins have in the
//! causal prepare version of the run. The relative order of two existing atoms never changes, so the
//! verdict is the same on every replica and in every delivery order. START cannot be a right origin
//! and END cannot be a left origin, because nothing precedes START and nothing follows END. A run
//! whose origins are not ordered is refused before any mutation, and a snapshot that holds such a run
//! is refused by the decoder. Origins that are ordered but not adjacent are admitted: a receiver does
//! not check adjacency (the author chose the gap by section 7), and live and decoded replicas agree.
//!
//! The first test is the history TX1 of the RM4.7 T4 evidence, whose first run (left END, right START)
//! made the live order differ from the rebuilt order.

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

fn operation(number: u32) -> OperationId {
    OperationId::new(actor(number), 1, 0).unwrap()
}

fn atom(number: u32, offset: u32) -> AtomRef {
    AtomRef::Atom(AtomId::new(operation(number), offset))
}

#[derive(Default)]
struct World {
    deps: HashMap<OperationId, HashSet<OperationId>>,
}

impl CausalContext for World {
    fn operation_happens_before(&self, candidate: OperationId, current: OperationId) -> bool {
        self.deps
            .get(&current)
            .is_some_and(|seen| seen.contains(&candidate))
    }
}

fn insert(
    state: &mut RunCompressedTextState,
    number: u32,
    left: AtomRef,
    right: AtomRef,
    text: &str,
    world: &impl CausalContext,
) -> Result<()> {
    state.apply_insert_run(
        operation(number),
        &TextInsertRun::new(text_id(), left, right, text).unwrap(),
        world,
    )
}

fn refusal_message(result: Result<()>) -> String {
    match result {
        Err(CollabError::Structural(message)) => message,
        other => panic!("expected a structural refusal, got {other:?}"),
    }
}

const REFUSAL: &str = "left origin does not precede right origin";

/// The history TX1: A (left END, right START) and B (left END, right END) are concurrent; C saw A
/// and B (left START, right A0); D saw B (left START, right B0). Actors are 1 to 4 in the order
/// A, B, C, D.
#[test]
fn the_tx1_history_is_refused_at_its_first_run_on_every_replica_in_every_delivery_order() {
    let (a, b, c, d) = (1, 2, 3, 4);
    let mut world = World::default();
    world.deps.insert(operation(a), HashSet::new());
    world.deps.insert(operation(b), HashSet::new());
    world.deps.insert(
        operation(c),
        [operation(a), operation(b)].into_iter().collect(),
    );
    world
        .deps
        .insert(operation(d), [operation(b)].into_iter().collect());
    let operations: [(u32, AtomRef, AtomRef, &str); 4] = [
        (a, AtomRef::End, AtomRef::Start, "A"),
        (b, AtomRef::End, AtomRef::End, "B"),
        (c, AtomRef::Start, atom(a, 0), "C"),
        (d, AtomRef::Start, atom(b, 0), "D"),
    ];
    let mut permutations = 0;
    let mut indices = [0usize, 1, 2, 3];
    // Heap's algorithm over the four operations: every delivery order, causal or not.
    fn permute(count: usize, indices: &mut [usize; 4], visit: &mut dyn FnMut(&[usize; 4])) {
        if count == 1 {
            visit(indices);
            return;
        }
        for position in 0..count {
            permute(count - 1, indices, visit);
            let swap_with = if count.is_multiple_of(2) { position } else { 0 };
            indices.swap(swap_with, count - 1);
        }
    }
    permute(4, &mut indices, &mut |order| {
        permutations += 1;
        let mut state = RunCompressedTextState::new(text_id());
        let empty = state.clone();
        for index in order {
            let (number, left, right, text) = operations[*index];
            let result = insert(&mut state, number, left, right, text, &world);
            match number {
                // A has right origin START and B has left origin END: refused for its own origins,
                // whatever has been delivered before.
                n if n == a || n == b => assert_eq!(
                    refusal_message(result),
                    REFUSAL,
                    "order {order:?}: run {text} is admitted"
                ),
                // C and D name atoms of runs that were never admitted.
                _ => assert_eq!(
                    result,
                    Err(CollabError::UnknownAtom),
                    "order {order:?}: run {text}"
                ),
            }
            assert!(
                state.structurally_equal(&empty),
                "order {order:?}: a refused run changed the state"
            );
        }
        assert_eq!(state.visible_text(), "");
        assert_eq!(state.segment_index_rebuilds(), 0);
    });
    assert_eq!(permutations, 24);
}

#[test]
fn a_run_whose_left_origin_follows_its_right_origin_is_refused_before_any_mutation() {
    let mut state = RunCompressedTextState::new(text_id());
    insert(
        &mut state,
        5,
        AtomRef::Start,
        AtomRef::End,
        "abc",
        &NoCausalContext,
    )
    .unwrap();
    let before = state.clone();
    let world = {
        let mut world = World::default();
        for number in [6, 7, 8, 9, 10, 11, 12, 13] {
            world
                .deps
                .insert(operation(number), [operation(5)].into_iter().collect());
        }
        world
    };
    let cases: [(&str, AtomRef, AtomRef); 7] = [
        ("left after right", atom(5, 2), atom(5, 0)),
        ("left after right, adjacent atoms", atom(5, 1), atom(5, 0)),
        ("left equal to right", atom(5, 1), atom(5, 1)),
        ("END as the left origin", AtomRef::End, atom(5, 1)),
        ("START as the right origin", atom(5, 1), AtomRef::Start),
        ("START before START", AtomRef::Start, AtomRef::Start),
        ("END before END", AtomRef::End, AtomRef::End),
    ];
    for (offset, (name, left, right)) in cases.into_iter().enumerate() {
        let number = 6 + offset as u32;
        assert_eq!(
            refusal_message(insert(&mut state, number, left, right, "x", &world)),
            REFUSAL,
            "{name}"
        );
        assert!(
            state.structurally_equal(&before),
            "{name}: a refused run changed the state"
        );
    }
    // The inline path goes through the same admission.
    let inline = TextInsertInline {
        text_id: text_id(),
        left_origin: atom(5, 2),
        right_origin: atom(5, 0),
        kind: collab_types::inline_catalog::InlineKind::Mention,
        value: CanonicalValue::Map(vec![(
            CanonicalValue::Text("ref".into()),
            CanonicalValue::Text("user:1".into()),
        )]),
    };
    assert_eq!(
        refusal_message(state.apply_insert_inline(operation(13), &inline, &world)),
        REFUSAL
    );
    assert!(state.structurally_equal(&before));
}

#[test]
fn origins_that_are_ordered_but_not_adjacent_are_admitted_and_a_decode_agrees() {
    // A receiver does not check adjacency: the author chose the gap by section 7. S is "abcd", a
    // chain of four atoms, so S0 already has a right child (S1) in every prepare version.
    //
    // X (actor 6) saw S: left a, right d, so X is a LEFT child of its right origin d (6.1: the
    // left origin has a right child). Y (actor 7) saw S, concurrently: left START, right d; START
    // has the right child S, so Y is a left child of d as well. The left children of d go by
    // ascending AtomId: X, then Y. The text is a b c X Y d (the origins of X and Y are ordered, and
    // neither pair is adjacent).
    let mut state = RunCompressedTextState::new(text_id());
    insert(
        &mut state,
        5,
        AtomRef::Start,
        AtomRef::End,
        "abcd",
        &NoCausalContext,
    )
    .unwrap();
    let mut world = World::default();
    world
        .deps
        .insert(operation(6), [operation(5)].into_iter().collect());
    world
        .deps
        .insert(operation(7), [operation(5)].into_iter().collect());
    insert(&mut state, 6, atom(5, 0), atom(5, 3), "X", &world).unwrap();
    insert(&mut state, 7, AtomRef::Start, atom(5, 3), "Y", &world).unwrap();
    assert_eq!(state.visible_text(), "abcXYd");
    state.validate_segment_index();
    assert_eq!(state.indexed_order(), state.spec_order());
    let decoded =
        RunCompressedTextState::from_canonical_cbor(state.canonical_cbor().unwrap()).unwrap();
    assert_eq!(decoded.visible_text(), "abcXYd");
    assert_eq!(decoded.indexed_order(), state.indexed_order());
    decoded.validate_segment_index();
}

/// A crafted run: stored in the table with the given origins and head side, as a snapshot that a
/// hostile or a faulty producer wrote would carry it. It is not placed, because the admission would
/// refuse it; only its canonical bytes are used.
fn state_with_crafted_run(left: AtomRef, right: AtomRef, side: Side) -> RunCompressedTextState {
    let mut state = RunCompressedTextState::new(text_id());
    insert(
        &mut state,
        5,
        AtomRef::Start,
        AtomRef::End,
        "abc",
        &NoCausalContext,
    )
    .unwrap();
    let run = operation(9);
    state
        .runs
        .insert(run, RunEntry::new(run, left, right, Box::from("x"), side));
    state.run_segments.insert(
        run,
        smallvec![RunSegment {
            start_scalar: 0,
            scalar_count: 1,
            deleted: false,
        }],
    );
    state
}

#[test]
fn a_snapshot_that_holds_a_run_whose_left_origin_follows_its_right_origin_is_refused() {
    for (name, left, right, side) in [
        ("left after right", atom(5, 2), atom(5, 0), Side::Left),
        (
            "left after right, right side",
            atom(5, 2),
            atom(5, 0),
            Side::Right,
        ),
        ("left equal to right", atom(5, 1), atom(5, 1), Side::Right),
        (
            "END as the left origin",
            AtomRef::End,
            atom(5, 1),
            Side::Left,
        ),
        (
            "START as the right origin",
            atom(5, 1),
            AtomRef::Start,
            Side::Right,
        ),
    ] {
        let crafted = state_with_crafted_run(left, right, side);
        let cbor = crafted.canonical_cbor().unwrap();
        match RunCompressedTextState::from_canonical_cbor(cbor) {
            Err(CollabError::Structural(message)) => {
                assert!(
                    message.contains("does not precede"),
                    "{name}: refused for another reason: {message}"
                );
            }
            Ok(_) => panic!("{name}: the decoder accepted the run"),
            Err(other) => panic!("{name}: refused with {other:?}"),
        }
    }
    // The same text with ordered origins decodes.
    let honest = state_with_crafted_run(atom(5, 0), atom(5, 2), Side::Left);
    RunCompressedTextState::from_canonical_cbor(honest.canonical_cbor().unwrap()).unwrap();
}
