//! RM4.7 review fix, X1: the order that a snapshot decode rebuilds is the order of a live replica,
//! and both are the order that SPEC-005 sections 6 and 8 define.
//!
//! The history H1 (the smallest honest counterexample that the RM4.7 review found) is checked at
//! the level of the text state in every admissible delivery order, and a seeded search generates
//! thousands of small honest histories whose operations are all by different actors, each with a
//! random causal view. In every one of them the order of the live index, the order of a decoded
//! snapshot, and the order of the pairwise comparator (`spec_order`, which reads no index) must be
//! the same. No expected value here comes from the code under test: the text of H1 is derived by
//! hand below, and the search compares three independent derivations.

use super::*;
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

/// The operation of the actor with this number: ordered by actor, as `AtomId` is.
fn operation(number: u32) -> OperationId {
    OperationId::new(actor(number), 1, 0).unwrap()
}

fn atom(number: u32) -> AtomRef {
    AtomRef::Atom(AtomId::new(operation(number), 0))
}

/// Explicit happens-before sets: the dependencies of an operation are exactly what its author had
/// seen.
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

/// The text of an order of atoms, read from the run payloads.
fn text_of(state: &RunCompressedTextState, order: &[AtomId]) -> String {
    order
        .iter()
        .map(|atom| {
            state.runs[&atom.run_id]
                .scalars_utf8(atom.scalar_offset, atom.scalar_offset + 1)
                .to_string()
        })
        .collect()
}

// ---------------------------------------------------------------------------------------------
// H1
// ---------------------------------------------------------------------------------------------

/// One operation of a history (H1 or H0): its author, its origins, its single letter, and the authors
/// whose operations it had seen.
struct HistoryOp {
    author: u32,
    left: AtomRef,
    right: AtomRef,
    text: &'static str,
    saw: &'static [u32],
}

const E: u32 = 10;
const Z: u32 = 11;
const W: u32 = 12;
const Q: u32 = 1;
const P0: u32 = 2;
const P: u32 = 3;
const X: u32 = 20;
const Y: u32 = 21;

/// H1: eight operations, each by its own actor (the numbers are the actor identities, in ascending
/// order), every origin honest in the view of its author (SPEC-005 section 7).
///
/// E has left START and right END. Z and W are concurrent; each saw E and inserted before it
/// (left START, right E). Q saw E, Z, and W and inserted between Z and W. P0 and P are concurrent;
/// each saw E and Z and inserted between Z and E. X saw E, Z, P0, and P and inserted between P0 and
/// P. Y saw E, Z, W, P0, and Q and inserted between P0 and Q. Every operation inserts its own
/// letter, except P0, which inserts "0".
fn h1() -> Vec<HistoryOp> {
    vec![
        HistoryOp {
            author: E,
            left: AtomRef::Start,
            right: AtomRef::End,
            text: "E",
            saw: &[],
        },
        HistoryOp {
            author: Z,
            left: AtomRef::Start,
            right: atom(E),
            text: "Z",
            saw: &[E],
        },
        HistoryOp {
            author: W,
            left: AtomRef::Start,
            right: atom(E),
            text: "W",
            saw: &[E],
        },
        HistoryOp {
            author: Q,
            left: atom(Z),
            right: atom(W),
            text: "Q",
            saw: &[E, Z, W],
        },
        HistoryOp {
            author: P0,
            left: atom(Z),
            right: atom(E),
            text: "0",
            saw: &[E, Z],
        },
        HistoryOp {
            author: P,
            left: atom(Z),
            right: atom(E),
            text: "P",
            saw: &[E, Z],
        },
        HistoryOp {
            author: X,
            left: atom(P0),
            right: atom(P),
            text: "X",
            saw: &[E, Z, P0, P],
        },
        HistoryOp {
            author: Y,
            left: atom(P0),
            right: atom(Q),
            text: "Y",
            saw: &[E, Z, W, P0, Q],
        },
    ]
}

/// The text of H1 by SPEC-005, derived by hand.
///
/// Placement (6.1). E is the right child of START. Z and W saw E under START, so each is a LEFT
/// child of E (its right origin), and they go by ascending AtomId: Z (11) before W (12). Q saw
/// Z, W, and E, and Z has no right child in its view: Q is the right child of Z (right origin W).
/// P0 and P saw Z but not Q: each is a right child of Z as well (right origin E). X saw P0 and P,
/// and P0 has no right child in its view: X is the right child of P0 (right origin P). Y saw P0
/// and Q but not X: Y is a right child of P0 as well (right origin Q).
///
/// Order (8.2). The right children of Z are P0 and P (right origin E) and Q (right origin W). E
/// follows W, so the right origin E is later: P0 and P come first, P0 before P by AtomId, then Q.
/// The right children of P0 are X (right origin P) and Y (right origin Q). P precedes Q (P is
/// the child of Z before Q), so Q is later and Y comes first: Y, then X. By AtomId alone X (20)
/// would come before Y (21), which is the error of the AtomId-ranked rebuild: it gave Z0XYPQWE.
///
/// In-order: the left children of E (Z, then W), with the subtree of Z being Z, P0 with its right
/// children Y and X, then P, then Q; then W; then E. That is Z 0 Y X P Q W E.
const H1_TEXT: &str = "Z0YXPQWE";

// H0: the smallest honest history that an AtomId-ranked rebuild orders differently from a live
// replica (seven inserts, each by its own actor; the numbers are the actor identities).
const H0_Q: u32 = 1;
const H0_U: u32 = 2;
const H0_P: u32 = 3;
const H0_V: u32 = 4;
const H0_W: u32 = 5;
const H0_X: u32 = 6;
const H0_Y: u32 = 7;

/// H0: seven operations, each one character by its own actor (the numbers are the actor identities,
/// in ascending order), every origin honest in the view of its author (SPEC-005 section 7). The text
/// exists before the first of them (an empty root text), so v and w, which saw nothing, insert at
/// START and END.
///
/// v and w are concurrent (left START, right END). u and p, each having seen v, insert after v (left
/// v, right END). q, having seen v and w, inserts between them (left v, right w). x, having seen v,
/// u, and p, inserts between u and p (left u, right p). y, having seen v, w, u, and q, inserts between
/// u and q (left u, right q).
///
/// Seven inserts is the minimum for such an inversion: it needs a parent (u) with two right children
/// (x and y), whose right origins (p and q) differ; the common ancestor (v) of those two origins,
/// different from START and from u; and a right origin (w) of one of the children of v that lies
/// outside the subtree of v, which makes the later of the two origins later by the order and earlier
/// by the AtomId order: seven distinct inserted nodes.
fn h0() -> Vec<HistoryOp> {
    vec![
        HistoryOp {
            author: H0_V,
            left: AtomRef::Start,
            right: AtomRef::End,
            text: "v",
            saw: &[],
        },
        HistoryOp {
            author: H0_W,
            left: AtomRef::Start,
            right: AtomRef::End,
            text: "w",
            saw: &[],
        },
        HistoryOp {
            author: H0_U,
            left: atom(H0_V),
            right: AtomRef::End,
            text: "u",
            saw: &[H0_V],
        },
        HistoryOp {
            author: H0_P,
            left: atom(H0_V),
            right: AtomRef::End,
            text: "p",
            saw: &[H0_V],
        },
        HistoryOp {
            author: H0_Q,
            left: atom(H0_V),
            right: atom(H0_W),
            text: "q",
            saw: &[H0_V, H0_W],
        },
        HistoryOp {
            author: H0_X,
            left: atom(H0_U),
            right: atom(H0_P),
            text: "x",
            saw: &[H0_V, H0_U, H0_P],
        },
        HistoryOp {
            author: H0_Y,
            left: atom(H0_U),
            right: atom(H0_Q),
            text: "y",
            saw: &[H0_V, H0_W, H0_U, H0_Q],
        },
    ]
}

/// The text of H0 by SPEC-005, derived by hand. v and w are right children of START with the same
/// right origin END: v (4) before w (5). u, p, and q are right children of v (none had seen a right
/// child of v) with the right origins END, END, and w: the later right origin first (END follows w),
/// u before p by AtomId, then q. x and y are right children of u (neither had seen a right child of
/// u) with the right origins p and q: p precedes q (u, p, q), so q is the later origin and y comes
/// first, then x, although the AtomId of x (6) is the lower. In order: v, then u with its right
/// children y and x, then p, then q, then w. That is v u y x p q w. An AtomId-ranked rebuild gives
/// `vuxypqw`.
const H0_TEXT: &str = "vuyxpqw";

fn world_of(operations: &[HistoryOp]) -> World {
    let mut world = World::default();
    for step in operations {
        world.deps.insert(
            operation(step.author),
            step.saw.iter().map(|author| operation(*author)).collect(),
        );
    }
    world
}

/// Every order of the operations that respects what each one had seen.
fn delivery_orders(operations: &[HistoryOp]) -> Vec<Vec<usize>> {
    fn extend(operations: &[HistoryOp], delivered: &mut Vec<usize>, out: &mut Vec<Vec<usize>>) {
        if delivered.len() == operations.len() {
            out.push(delivered.clone());
            return;
        }
        for index in 0..operations.len() {
            if delivered.contains(&index) {
                continue;
            }
            let ready = operations[index].saw.iter().all(|author| {
                delivered
                    .iter()
                    .any(|done| operations[*done].author == *author)
            });
            if ready {
                delivered.push(index);
                extend(operations, delivered, out);
                delivered.pop();
            }
        }
    }
    let mut out = Vec::new();
    extend(operations, &mut Vec::new(), &mut out);
    out
}

fn apply_op(state: &mut RunCompressedTextState, step: &HistoryOp, world: &World) {
    state
        .apply_insert_run(
            operation(step.author),
            &TextInsertRun::new(text_id(), step.left, step.right, step.text).unwrap(),
            world,
        )
        .expect("an honest insert is admitted");
}

/// Applies `operations` in every admissible delivery order, live, and checks for each: the visible
/// text is `expected_text`, no live insert rebuilt the index, the pairwise comparator and the index
/// agree, and a replica restored from the canonical bytes reads the same text and holds the same
/// index order and the same canonical bytes.
fn check_every_delivery_order(
    name: &str,
    operations: &[HistoryOp],
    expected_text: &str,
    expected_orders: usize,
) {
    let world = world_of(operations);
    let orders = delivery_orders(operations);
    // The number of orders was counted by an independent brute force (a memoized count of the
    // linear extensions of the "saw" relation, in Python), not by this generator.
    assert_eq!(
        orders.len(),
        expected_orders,
        "the delivery orders of {name}"
    );
    for (number, order) in orders.iter().enumerate() {
        let mut live = RunCompressedTextState::new(text_id());
        for index in order {
            apply_op(&mut live, &operations[*index], &world);
        }
        let label = format!("{name}, delivery order {number} of {}", orders.len());
        assert_eq!(live.visible_text(), expected_text, "{label}: the live text");
        assert_eq!(
            live.segment_index_rebuilds(),
            0,
            "{label}: a live insert rebuilt the index"
        );
        assert_eq!(
            text_of(&live, &live.spec_order()),
            expected_text,
            "{label}: the pairwise comparator"
        );
        assert_eq!(
            live.indexed_order(),
            live.spec_order(),
            "{label}: live index"
        );

        let decoded =
            RunCompressedTextState::from_canonical_cbor(live.canonical_cbor().unwrap()).unwrap();
        assert_eq!(
            decoded.visible_text(),
            expected_text,
            "{label}: the text after a snapshot decode"
        );
        assert_eq!(
            decoded.indexed_order(),
            live.indexed_order(),
            "{label}: the decoded index order differs from the live index order"
        );
        assert_eq!(
            decoded.canonical_bytes().unwrap(),
            live.canonical_bytes().unwrap(),
            "{label}: a decode changed the canonical bytes"
        );
        decoded.validate_segment_index();
    }
    eprintln!("{name}: {} delivery orders", orders.len());
}

#[test]
fn h1_has_the_hand_derived_order_in_every_delivery_order_live_and_after_a_snapshot_decode() {
    check_every_delivery_order("H1", &h1(), H1_TEXT, 51);
}

#[test]
fn h0_has_the_hand_derived_order_in_every_delivery_order_live_and_after_a_snapshot_decode() {
    check_every_delivery_order("H0", &h0(), H0_TEXT, 51);
}

/// An honest insert between the atoms `first` and `second` of the finished history, which are adjacent
/// in `before`, is admitted by a replica that applied the history live and by a replica restored from
/// its snapshot, and both place it between them. Without the fix, the restored replica holds the two
/// atoms in the other order, so the gap that the live replica names does not exist there.
fn check_insert_between(
    operations: &[HistoryOp],
    first: u32,
    second: u32,
    before: &str,
    after: &str,
) {
    let world = world_of(operations);
    let mut live = RunCompressedTextState::new(text_id());
    for step in operations {
        // The authoring order is one admissible delivery order.
        apply_op(&mut live, step, &world);
    }
    assert_eq!(live.visible_text(), before);
    // The author sees the whole text: the two atoms are adjacent in it, so the gap between them
    // has the first as left origin and the second as right origin (SPEC-005 section 7).
    let late = 30;
    let mut late_world = world_of(operations);
    late_world.deps.insert(
        operation(late),
        operations
            .iter()
            .map(|step| operation(step.author))
            .collect(),
    );
    let insert = TextInsertRun::new(text_id(), atom(first), atom(second), "!").unwrap();

    let mut restored =
        RunCompressedTextState::from_canonical_cbor(live.canonical_cbor().unwrap()).unwrap();
    live.apply_insert_run(operation(late), &insert, &late_world)
        .unwrap();
    restored
        .apply_insert_run(operation(late), &insert, &late_world)
        .unwrap();
    assert_eq!(live.visible_text(), after);
    assert_eq!(restored.visible_text(), after);
    assert_eq!(restored.indexed_order(), live.indexed_order());
    assert_eq!(restored.canonical_bytes(), live.canonical_bytes());
    restored.validate_segment_index();
    live.validate_segment_index();
}

#[test]
fn an_honest_insert_between_y_and_x_is_placed_the_same_on_a_live_and_on_a_decoded_replica() {
    // Y and X are adjacent in `Z0YXPQWE`.
    check_insert_between(&h1(), Y, X, H1_TEXT, "Z0Y!XPQWE");
}

#[test]
fn an_honest_insert_between_h0_y_and_x_is_placed_the_same_on_a_live_and_on_a_decoded_replica() {
    // y and x are adjacent in `vuyxpqw`.
    check_insert_between(&h0(), H0_Y, H0_X, H0_TEXT, "vuy!xpqw");
}

// ---------------------------------------------------------------------------------------------
// The seeded search
// ---------------------------------------------------------------------------------------------

/// SplitMix64 variant (the generator of the reviewer's search, so that its seeds name the same
/// histories).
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

struct GeneratedOp {
    author: u32,
    left: AtomRef,
    right: AtomRef,
    letter: char,
    /// The operations that the author had seen, as a bit set over the indices of the history.
    saw: u128,
}

struct Generated {
    ops: Vec<GeneratedOp>,
    world: World,
}

impl Generated {
    fn id(&self, index: usize) -> OperationId {
        operation(self.ops[index].author)
    }

    fn insert(&self, index: usize) -> TextInsertRun {
        let op = &self.ops[index];
        TextInsertRun::new(text_id(), op.left, op.right, &op.letter.to_string()).unwrap()
    }

    fn apply(&self, state: &mut RunCompressedTextState, index: usize) {
        state
            .apply_insert_run(self.id(index), &self.insert(index), &self.world)
            .expect("an honest insert is admitted");
    }

    /// One admissible delivery order chosen by `rng`: every operation after those that it saw.
    fn random_delivery_order(&self, rng: &mut Rng) -> Vec<usize> {
        let count = self.ops.len();
        let mut delivered = 0u128;
        let mut order = Vec::with_capacity(count);
        while order.len() < count {
            let ready: Vec<usize> = (0..count)
                .filter(|index| {
                    (delivered >> index) & 1 == 0 && (self.ops[*index].saw & !delivered) == 0
                })
                .collect();
            let pick = ready[rng.below(ready.len())];
            order.push(pick);
            delivered |= 1 << pick;
        }
        order
    }
}

/// A history of `operations` operations, every one by its own actor (the actor numbers are a random
/// permutation, so the identities are unrelated to the order of authoring). The author of each
/// operation saw a random causal prefix of the earlier operations (a random down-set), and composes
/// its origins as SPEC-005 section 7 says: the left origin is the atom before a gap of its view, or
/// START, and the right origin is the next atom of its view in the complete order, or END. The view
/// order comes from `spec_order` of a state that holds every earlier operation, so it is never the
/// order of the index or of the rebuild under test.
fn generate(seed: u64, operations: usize) -> Generated {
    let mut rng = Rng::new(seed ^ 0x5151);
    let mut authors: Vec<u32> = (1..=operations as u32).collect();
    for index in (1..authors.len()).rev() {
        let other = rng.below(index + 1);
        authors.swap(index, other);
    }
    let letters: Vec<char> = "abcdefghijklmnopqrstuvwxyz".chars().collect();
    let mut generated = Generated {
        ops: Vec::new(),
        world: World::default(),
    };
    let mut global = RunCompressedTextState::new(text_id());
    let mut order: Vec<AtomId> = Vec::new();
    let mut index_of: HashMap<OperationId, usize> = HashMap::new();
    for (index, author) in authors.iter().copied().enumerate() {
        // A random down-set of the earlier operations.
        let mut saw = 0u128;
        for earlier in (0..index).rev() {
            if (saw >> earlier) & 1 == 0 && rng.chance(1, 2) {
                saw |= (1u128 << earlier) | generated.ops[earlier].saw;
            }
        }
        let view: Vec<AtomId> = order
            .iter()
            .copied()
            .filter(|atom| (saw >> index_of[&atom.run_id]) & 1 == 1)
            .collect();
        let gap = rng.below(view.len() + 1);
        let left = if gap == 0 {
            AtomRef::Start
        } else {
            AtomRef::Atom(view[gap - 1])
        };
        let right = view
            .get(gap)
            .map(|atom| AtomRef::Atom(*atom))
            .unwrap_or(AtomRef::End);
        let letter = letters[rng.below(letters.len())];
        generated.ops.push(GeneratedOp {
            author,
            left,
            right,
            letter,
            saw,
        });
        let id = operation(author);
        index_of.insert(id, index);
        generated.world.deps.insert(
            id,
            (0..index)
                .filter(|earlier| (saw >> earlier) & 1 == 1)
                .map(|earlier| operation(generated.ops[earlier].author))
                .collect(),
        );
        generated.apply(&mut global, index);
        order = global.spec_order();
    }
    generated
}

/// The seeds of the search: 20,000 consecutive seeds, which include 95,929 (the first seed of the
/// reviewer's search that made a decoded snapshot disagree with a live replica).
const SEARCH: std::ops::Range<u64> = 90_000..110_000;
/// Seeds whose histories made a decoded snapshot disagree with a live replica in the reviewer's
/// search of 300,000 histories of eight operations, tested in addition to the range.
const REVIEWER_SEEDS: [u64; 2] = [95_929, 161_993];

#[derive(Default, Debug)]
struct SearchCoverage {
    histories: u64,
    /// Histories with a right slot whose 8.2 order differs from the ascending AtomId order.
    with_slot_order_unlike_atom_id_order: u64,
    /// Histories in which two delivery orders were applied.
    delivery_orders_compared: u64,
}

fn check_history(seed: u64, coverage: &mut SearchCoverage) {
    let generated = generate(seed, 8);
    let count = generated.ops.len();
    let authoring: Vec<usize> = (0..count).collect();
    let mut rng = Rng::new(seed ^ 0xabcdef);
    let random = generated.random_delivery_order(&mut rng);
    let mut states = Vec::new();
    for order in [&authoring, &random] {
        let mut state = RunCompressedTextState::new(text_id());
        for index in order {
            generated.apply(&mut state, *index);
        }
        states.push(state);
    }
    let reference = states[0].spec_order();
    assert_eq!(
        states[1].spec_order(),
        reference,
        "seed {seed}: the pairwise order depends on the delivery order"
    );
    for (which, live) in states.iter().enumerate() {
        assert_eq!(
            live.indexed_order(),
            reference,
            "seed {seed}: the live order of delivery {which} differs from the pairwise order"
        );
        assert_eq!(live.segment_index_rebuilds(), 0, "seed {seed}");
        let decoded =
            RunCompressedTextState::from_canonical_cbor(live.canonical_cbor().unwrap()).unwrap();
        assert_eq!(
            decoded.indexed_order(),
            reference,
            "seed {seed}: the order of a snapshot decode of delivery {which} differs from the \
             pairwise order (live: {}, decoded: {})",
            live.visible_text(),
            decoded.visible_text()
        );
        assert_eq!(decoded.visible_text(), live.visible_text(), "seed {seed}");
        assert_eq!(
            decoded.canonical_bytes().unwrap(),
            live.canonical_bytes().unwrap(),
            "seed {seed}"
        );
    }
    coverage.histories += 1;
    coverage.delivery_orders_compared += 2;
    if states[0].has_right_slot_whose_order_differs_from_atom_id_order() {
        coverage.with_slot_order_unlike_atom_id_order += 1;
    }
}

#[test]
fn twenty_thousand_honest_distinct_actor_histories_agree_live_decoded_and_by_the_specification() {
    let mut coverage = SearchCoverage::default();
    for seed in SEARCH.chain(
        REVIEWER_SEEDS
            .into_iter()
            .filter(|seed| !SEARCH.contains(seed)),
    ) {
        check_history(seed, &mut coverage);
    }
    eprintln!("search coverage: {coverage:?}");
    assert!(SEARCH.contains(&95_929));
    assert_eq!(coverage.histories, 20_001);
    // The search is not vacuous: histories in which the order of right siblings by SPEC-005 8.2
    // differs from the order by ascending AtomId exist, and they are the ones an AtomId-ranked
    // rebuild gets wrong.
    assert!(
        coverage.with_slot_order_unlike_atom_id_order > 0,
        "{coverage:?}"
    );
}

/// A decode places every run with the routines of the live path, so it costs what the live placement
/// cost, and not the quadratic cost of a recompute per run: 5,000 concurrent heads at one gap, authored
/// in a shuffled order, decode into the order that the live replica has, with one rebuild.
#[test]
fn a_decode_of_five_thousand_concurrent_heads_reads_the_order_of_the_live_replica() {
    let seed = operation(0);
    let causal = SeedOnly(seed);
    let mut live = RunCompressedTextState::new(text_id());
    live.apply_insert_run(
        seed,
        &TextInsertRun::new(text_id(), AtomRef::Start, AtomRef::End, "s").unwrap(),
        &causal,
    )
    .unwrap();
    let mut numbers: Vec<u32> = (1..=5_000).collect();
    let mut rng = Rng::new(5_000);
    for index in (1..numbers.len()).rev() {
        numbers.swap(index, rng.below(index + 1));
    }
    for number in numbers {
        live.apply_insert_run(
            operation(number),
            &TextInsertRun::new(
                text_id(),
                AtomRef::Atom(AtomId::new(seed, 0)),
                AtomRef::End,
                "x",
            )
            .unwrap(),
            &causal,
        )
        .unwrap();
    }
    assert_eq!(live.segment_index_rebuilds(), 0);
    let started = std::time::Instant::now();
    let decoded =
        RunCompressedTextState::from_canonical_cbor(live.canonical_cbor().unwrap()).unwrap();
    eprintln!("decode of 5,000 concurrent heads: {:?}", started.elapsed());
    assert_eq!(
        decoded.segment_index_rebuilds(),
        1,
        "one rebuild, by the decode"
    );
    assert_eq!(decoded.indexed_order(), live.indexed_order());
    // Equal right origins: ascending AtomId (SPEC-005 8.2), derived by hand.
    let expected: Vec<AtomId> = std::iter::once(AtomId::new(seed, 0))
        .chain((1..=5_000).map(|number| AtomId::new(operation(number), 0)))
        .collect();
    assert_eq!(decoded.indexed_order(), expected);
    decoded.validate_segment_index();
}

/// One seed run that precedes every other operation; all the others are concurrent.
struct SeedOnly(OperationId);

impl CausalContext for SeedOnly {
    fn operation_happens_before(&self, candidate: OperationId, current: OperationId) -> bool {
        candidate == self.0 && current != self.0
    }
}
