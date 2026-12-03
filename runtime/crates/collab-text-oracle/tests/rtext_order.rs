//! RM4.7 review fix, X1: the three text models order an honest concurrent history the same way,
//! the way SPEC-005 sections 6 and 8 define, live and after a canonical round trip.
//!
//! The RM4.7 review found that `RTextState` ranked right origins in an AtomId-ordered traversal, so
//! on the history H1 it gave `Z0XYPQWE` while `ReferenceTextState` gave the correct `Z0YXPQWE`. The
//! differential harness never saw it because no history of its generators has the shape. These
//! tests apply H1 in every delivery order, and a seeded set of small distinct-actor histories
//! (the reviewer's seeds included), to `RTextState`, `ReferenceTextState`, and the production
//! `RunCompressedTextState`, each live and each decoded from its own canonical bytes, and require
//! one order from all six.

use collab_text::{CausalContext, RunCompressedTextState};
use collab_text_oracle::{RTextState, ReferenceTextState};
use collab_types::{ActorId, AtomId, AtomRef, OperationId, TextId, TextInsertRun};
use std::collections::{HashMap, HashSet};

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

fn atom(number: u32) -> AtomRef {
    AtomRef::Atom(AtomId::new(operation(number), 0))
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

/// The three models, fed the same operations.
struct Models {
    production: RunCompressedTextState,
    rtext: RTextState,
    reference: ReferenceTextState,
}

impl Models {
    fn new() -> Self {
        Self {
            production: RunCompressedTextState::new(text_id()),
            rtext: RTextState::new(text_id()),
            reference: ReferenceTextState::new(text_id()),
        }
    }

    fn insert(&mut self, id: OperationId, run: &TextInsertRun, world: &World) {
        self.production
            .apply_insert_run(id, run, world)
            .expect("production admits an honest insert");
        self.rtext
            .apply_insert_run(id, run, world)
            .expect("RTextState admits an honest insert");
        self.reference
            .apply_insert_run(id, run, world)
            .expect("ReferenceTextState admits an honest insert");
    }

    /// The visible atoms of all six states (each model live and decoded from its own canonical
    /// bytes), which must be one list.
    fn orders(&self) -> Vec<(&'static str, Vec<AtomId>)> {
        let production_bytes = self.production.canonical_bytes().unwrap();
        let rtext_bytes = self.rtext.canonical_bytes().unwrap();
        let reference_bytes = self.reference.canonical_bytes().unwrap();
        assert_eq!(production_bytes, rtext_bytes, "canonical bytes");
        assert_eq!(production_bytes, reference_bytes, "canonical bytes");
        let decode = |bytes: &[u8]| collab_codec::decode(bytes).unwrap();
        vec![
            ("production live", self.production.visible_atoms()),
            ("rtext live", self.rtext.visible_atoms()),
            ("reference live", self.reference.visible_atoms()),
            (
                "production decoded",
                RunCompressedTextState::from_canonical_cbor(decode(&production_bytes))
                    .unwrap()
                    .visible_atoms(),
            ),
            (
                "rtext decoded",
                RTextState::from_canonical_cbor(decode(&rtext_bytes))
                    .unwrap()
                    .visible_atoms(),
            ),
            (
                "reference decoded",
                ReferenceTextState::from_canonical_cbor(decode(&reference_bytes))
                    .unwrap()
                    .visible_atoms(),
            ),
        ]
    }
}

// ---------------------------------------------------------------------------------------------
// H1
// ---------------------------------------------------------------------------------------------

struct H1Op {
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

/// H1 (see `collab-text`, `rebuild_order_tests`, for the placement and the hand derivation of its
/// text). Eight operations by eight actors, every origin honest in the view of its author.
fn h1() -> Vec<H1Op> {
    vec![
        H1Op {
            author: E,
            left: AtomRef::Start,
            right: AtomRef::End,
            text: "E",
            saw: &[],
        },
        H1Op {
            author: Z,
            left: AtomRef::Start,
            right: atom(E),
            text: "Z",
            saw: &[E],
        },
        H1Op {
            author: W,
            left: AtomRef::Start,
            right: atom(E),
            text: "W",
            saw: &[E],
        },
        H1Op {
            author: Q,
            left: atom(Z),
            right: atom(W),
            text: "Q",
            saw: &[E, Z, W],
        },
        H1Op {
            author: P0,
            left: atom(Z),
            right: atom(E),
            text: "0",
            saw: &[E, Z],
        },
        H1Op {
            author: P,
            left: atom(Z),
            right: atom(E),
            text: "P",
            saw: &[E, Z],
        },
        H1Op {
            author: X,
            left: atom(P0),
            right: atom(P),
            text: "X",
            saw: &[E, Z, P0, P],
        },
        H1Op {
            author: Y,
            left: atom(P0),
            right: atom(Q),
            text: "Y",
            saw: &[E, Z, W, P0, Q],
        },
    ]
}

/// The text of H1 by SPEC-005, derived by hand (see `collab-text`, `rebuild_order_tests`).
const H1_TEXT: &str = "Z0YXPQWE";

fn delivery_orders(operations: &[H1Op]) -> Vec<Vec<usize>> {
    fn extend(operations: &[H1Op], delivered: &mut Vec<usize>, out: &mut Vec<Vec<usize>>) {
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

fn text_of(letters: &HashMap<OperationId, &'static str>, order: &[AtomId]) -> String {
    order
        .iter()
        .map(|atom| letters[&atom.run_id])
        .collect::<String>()
}

fn check_three_models(name: &str, operations: &[H1Op], expected: &str, expected_orders: usize) {
    let mut world = World::default();
    let mut letters = HashMap::new();
    for step in operations {
        world.deps.insert(
            operation(step.author),
            step.saw.iter().map(|author| operation(*author)).collect(),
        );
        letters.insert(operation(step.author), step.text);
    }
    let orders = delivery_orders(operations);
    // Counted by an independent brute force (Python), as in `collab-text`.
    assert_eq!(orders.len(), expected_orders, "{name}");
    for (number, order) in orders.iter().enumerate() {
        let mut models = Models::new();
        for index in order {
            let step = &operations[*index];
            models.insert(
                operation(step.author),
                &TextInsertRun::new(text_id(), step.left, step.right, step.text).unwrap(),
                &world,
            );
        }
        for (model, atoms) in models.orders() {
            assert_eq!(
                text_of(&letters, &atoms),
                expected,
                "{name}, delivery order {number}: {model}"
            );
        }
    }
}

#[test]
fn the_three_models_order_h1_the_same_way_live_and_decoded_in_every_delivery_order() {
    check_three_models("H1", &h1(), H1_TEXT, 51);
}

/// H0 (see `collab-text`, `rebuild_order_tests`): seven inserts, each by its own actor; the text by
/// SPEC-005 is `vuyxpqw`, and an AtomId-ranked rebuild gives `vuxypqw`.
fn h0() -> Vec<H1Op> {
    const Q: u32 = 1;
    const U: u32 = 2;
    const P: u32 = 3;
    const V: u32 = 4;
    const W: u32 = 5;
    const X: u32 = 6;
    const Y: u32 = 7;
    vec![
        H1Op {
            author: V,
            left: AtomRef::Start,
            right: AtomRef::End,
            text: "v",
            saw: &[],
        },
        H1Op {
            author: W,
            left: AtomRef::Start,
            right: AtomRef::End,
            text: "w",
            saw: &[],
        },
        H1Op {
            author: U,
            left: atom(V),
            right: AtomRef::End,
            text: "u",
            saw: &[V],
        },
        H1Op {
            author: P,
            left: atom(V),
            right: AtomRef::End,
            text: "p",
            saw: &[V],
        },
        H1Op {
            author: Q,
            left: atom(V),
            right: atom(W),
            text: "q",
            saw: &[V, W],
        },
        H1Op {
            author: X,
            left: atom(U),
            right: atom(P),
            text: "x",
            saw: &[V, U, P],
        },
        H1Op {
            author: Y,
            left: atom(U),
            right: atom(Q),
            text: "y",
            saw: &[V, W, U, Q],
        },
    ]
}

#[test]
fn the_three_models_order_h0_the_same_way_live_and_decoded_in_every_delivery_order() {
    check_three_models("H0", &h0(), "vuyxpqw", 51);
}

// ---------------------------------------------------------------------------------------------
// The seeded search over the three models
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

struct GeneratedOp {
    author: u32,
    left: AtomRef,
    right: AtomRef,
    letter: char,
    saw: u128,
}

/// The generator of `collab-text`'s `rebuild_order_tests` (distinct actors, a random causal view per
/// operation, honest origins by SPEC-005 section 7), with the view order taken from a
/// `ReferenceTextState` that holds every earlier operation.
fn generate(seed: u64, operations: usize) -> (Vec<GeneratedOp>, World) {
    let mut rng = Rng::new(seed ^ 0x5151);
    let mut authors: Vec<u32> = (1..=operations as u32).collect();
    for index in (1..authors.len()).rev() {
        let other = rng.below(index + 1);
        authors.swap(index, other);
    }
    let letters: Vec<char> = "abcdefghijklmnopqrstuvwxyz".chars().collect();
    let mut ops: Vec<GeneratedOp> = Vec::new();
    let mut world = World::default();
    let mut global = ReferenceTextState::new(text_id());
    let mut order: Vec<AtomId> = Vec::new();
    let mut index_of: HashMap<OperationId, usize> = HashMap::new();
    for (index, author) in authors.iter().copied().enumerate() {
        let mut saw = 0u128;
        for earlier in (0..index).rev() {
            if (saw >> earlier) & 1 == 0 && rng.chance(1, 2) {
                saw |= (1u128 << earlier) | ops[earlier].saw;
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
        let id = operation(author);
        index_of.insert(id, index);
        world.deps.insert(
            id,
            (0..index)
                .filter(|earlier| (saw >> earlier) & 1 == 1)
                .map(|earlier| operation(ops[earlier].author))
                .collect(),
        );
        global
            .apply_insert_run(
                id,
                &TextInsertRun::new(text_id(), left, right, &letter.to_string()).unwrap(),
                &world,
            )
            .unwrap();
        ops.push(GeneratedOp {
            author,
            left,
            right,
            letter,
            saw,
        });
        order = global.visible_atoms();
    }
    (ops, world)
}

#[test]
fn the_three_models_agree_on_seeded_honest_histories_live_and_decoded() {
    // The reviewer's seeds 95,929 and 161,993 are the two histories of 300,000 (eight operations
    // each) in which the AtomId-ranked rebuild gave another order than a live replica.
    let seeds = (95_000..97_000).chain([161_993]);
    let mut histories = 0;
    for seed in seeds {
        let (ops, world) = generate(seed, 8);
        let mut models = Models::new();
        // Authoring order is an admissible delivery order.
        for (index, op) in ops.iter().enumerate() {
            let _ = index;
            models.insert(
                operation(op.author),
                &TextInsertRun::new(text_id(), op.left, op.right, &op.letter.to_string()).unwrap(),
                &world,
            );
        }
        let orders = models.orders();
        let expected = &orders[2].1; // the independent ReferenceTextState, live
        for (name, atoms) in &orders {
            assert_eq!(atoms, expected, "seed {seed}: {name}");
        }
        histories += 1;
    }
    assert_eq!(histories, 2_001);
}
