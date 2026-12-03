//! Runtime tests: marks (RM4.7 T1, ADR-0024 decisions 3 and 4, SPEC-005 sections 13 and 18).
//!
//! The mark winner of a visible scalar and a key is the causally maximal span with the greatest
//! OperationId (CO2); `MarksChanged` is emitted only where a winner changes; the boundary modes of
//! SPEC-005 section 13.1 hold (CO8); and a mark outside the catalog is refused before any state
//! changes. Replicas are built with explicit actors so the OperationId order is controlled: the
//! actor `ff..ff` has the greatest identities and `00..01` the least.

use super::*;
use crate::causal::GraphCausalContext;
use crate::document::DocumentRuntime;
use crate::patches::{diff_materialized_to_patches, mark_patches};
use collab_text::CausalContext;
use collab_types::{AtomRef, CanonicalValue, TextRange};

const BOLD: &str = "core.bold";
const ITALIC: &str = "core.italic";
const COLOR: &str = "core.color";
const HIGH: &str = "ffffffffffffffffffffffffffffffff";
const LOW: &str = "00000000000000000000000000000002";

type Ranges = Vec<(usize, usize, CanonicalValue)>;

fn document_id() -> DocumentId {
    DocumentId::from_bytes([0x71; 16])
}

fn scope_id() -> ScopeId {
    ScopeId::from_bytes([0x72; 16])
}

/// A base replica (actor `00..01`) holding one root text with `text`.
fn base_with(text: &str) -> (DocumentRuntime, TextId) {
    let mut base = DocumentRuntime::new(
        document_id(),
        scope_id(),
        actor("00000000000000000000000000000001"),
    );
    let text_id = seed_root(&mut base, text);
    (base, text_id)
}

/// A replica of `base` that authors as `actor_hex`.
fn fork(base: &DocumentRuntime, actor_hex: &str) -> DocumentRuntime {
    let mut replica = base.clone();
    replica.set_actor(actor(actor_hex));
    replica
}

fn set_mark(
    text_id: TextId,
    start: usize,
    end: usize,
    key: &str,
    value: CanonicalValue,
    mode: MarkBoundaryMode,
) -> Command {
    Command::SetMark {
        text_id,
        start_scalar: start,
        end_scalar: end,
        key: key.into(),
        value,
        boundary_mode: mode,
    }
}

fn bold(text_id: TextId, start: usize, end: usize) -> Command {
    set_mark(
        text_id,
        start,
        end,
        BOLD,
        CanonicalValue::Bool(true),
        MarkBoundaryMode::Fixed,
    )
}

fn clear(text_id: TextId, start: usize, end: usize, key: &str) -> Command {
    Command::ClearMark {
        text_id,
        start_scalar: start,
        end_scalar: end,
        key: key.into(),
        boundary_mode: MarkBoundaryMode::Fixed,
    }
}

fn unbold(text_id: TextId, start: usize, end: usize) -> Command {
    clear(text_id, start, end, BOLD)
}

fn color(text_id: TextId, start: usize, end: usize, name: &str) -> Command {
    set_mark(
        text_id,
        start,
        end,
        COLOR,
        CanonicalValue::Text(name.into()),
        MarkBoundaryMode::Fixed,
    )
}

fn commit(runtime: &mut DocumentRuntime, command: Command) -> CommitResult {
    runtime
        .transact(TransactionMetadata::default(), &[command])
        .unwrap()
}

fn deliver(runtime: &mut DocumentRuntime, change: &[u8]) -> ApplyResult {
    runtime.apply_change(change).unwrap()
}

fn ranges(runtime: &DocumentRuntime, text_id: TextId, key: &str) -> Ranges {
    runtime.projected_mark_ranges(text_id, key).unwrap()
}

fn flag(start: usize, end: usize) -> (usize, usize, CanonicalValue) {
    (start, end, CanonicalValue::Bool(true))
}

fn named(start: usize, end: usize, name: &str) -> (usize, usize, CanonicalValue) {
    (start, end, CanonicalValue::Text(name.into()))
}

fn marks_changed(text_id: TextId, start: usize, len: usize) -> Patch {
    Patch::MarksChanged {
        text_id,
        range: Utf16Range::new(start, len),
    }
}

/// Delivers `changes` to a copy of `base` in the given order and returns the replica.
fn observer<T: AsRef<[u8]>>(base: &DocumentRuntime, changes: &[T]) -> DocumentRuntime {
    let mut replica = fork(base, "00000000000000000000000000000005");
    for change in changes {
        deliver(&mut replica, change.as_ref());
    }
    assert!(
        replica.graph().pending().is_empty(),
        "every change was delivered with its dependencies"
    );
    replica
}

/// Every order of `items` (Heap's algorithm over indexes, small inputs only).
fn permutations(count: usize) -> Vec<Vec<usize>> {
    fn heap(k: usize, items: &mut Vec<usize>, out: &mut Vec<Vec<usize>>) {
        if k <= 1 {
            out.push(items.clone());
            return;
        }
        heap(k - 1, items, out);
        for index in 0..k - 1 {
            if k.is_multiple_of(2) {
                items.swap(index, k - 1);
            } else {
                items.swap(0, k - 1);
            }
            heap(k - 1, items, out);
        }
    }
    let mut out = Vec::new();
    heap(count, &mut (0..count).collect(), &mut out);
    out
}

// ---------------------------------------------------------------------------------------------
// Section 3: causal winners (CO2)

/// Test 1 (CO2, red before the fix): a Clear authored by a replica that had already received the Set
/// follows it causally, so the Clear wins although its OperationId is smaller.
#[test]
fn a_clear_that_follows_a_greater_set_removes_the_mark() {
    let (base, text_id) = base_with("hello world");
    let mut high = fork(&base, HIGH);
    let mut low = fork(&base, LOW);
    let set = commit(&mut high, bold(text_id, 0, 5));
    assert_eq!(ranges(&high, text_id, BOLD), vec![flag(0, 5)]);
    deliver(&mut low, &set.outbound_change);
    assert_eq!(ranges(&low, text_id, BOLD), vec![flag(0, 5)]);
    let clear = commit(&mut low, unbold(text_id, 0, 5));
    assert_eq!(
        ranges(&low, text_id, BOLD),
        Vec::new(),
        "the sender of the Clear"
    );
    deliver(&mut high, &clear.outbound_change);
    assert_eq!(
        ranges(&high, text_id, BOLD),
        Vec::new(),
        "the sender of the Set"
    );

    // A receiver that has both, in the causal order, and one that gets the Clear first.
    let in_order = observer(&base, &[&set.outbound_change, &clear.outbound_change]);
    let reversed = observer(&base, &[&clear.outbound_change, &set.outbound_change]);
    for (label, replica) in [("in order", &in_order), ("clear first", &reversed)] {
        assert_eq!(ranges(replica, text_id, BOLD), Vec::new(), "{label}");
        assert_eq!(replica.state_hash().unwrap(), low.state_hash().unwrap());
    }
    // Control: the Set alone shows.
    let only_set = observer(&base, &[&set.outbound_change]);
    assert_eq!(ranges(&only_set, text_id, BOLD), vec![flag(0, 5)]);
}

/// Test 2: a Set and a Clear of the same range that neither saw: the greater OperationId wins.
#[test]
fn a_concurrent_set_and_clear_are_decided_by_the_greater_operation_id() {
    let (base, text_id) = base_with("hello world");
    // Sub-case a: the greater id is the Set.
    let mut high = fork(&base, HIGH);
    let mut low = fork(&base, LOW);
    let set = commit(&mut high, bold(text_id, 0, 5));
    let clear = commit(&mut low, unbold(text_id, 0, 5));
    for (label, order) in [
        (
            "set then clear",
            [&set.outbound_change, &clear.outbound_change],
        ),
        (
            "clear then set",
            [&clear.outbound_change, &set.outbound_change],
        ),
    ] {
        let replica = observer(&base, &order);
        assert_eq!(ranges(&replica, text_id, BOLD), vec![flag(0, 5)], "{label}");
    }
    deliver(&mut high, &clear.outbound_change);
    deliver(&mut low, &set.outbound_change);
    assert_eq!(ranges(&high, text_id, BOLD), vec![flag(0, 5)]);
    assert_eq!(ranges(&low, text_id, BOLD), vec![flag(0, 5)]);
    assert_eq!(high.state_hash().unwrap(), low.state_hash().unwrap());

    // Sub-case b: the greater id is the Clear.
    let mut high = fork(&base, HIGH);
    let mut low = fork(&base, LOW);
    let clear = commit(&mut high, unbold(text_id, 0, 5));
    let set = commit(&mut low, bold(text_id, 0, 5));
    for (label, order) in [
        (
            "set then clear",
            [&set.outbound_change, &clear.outbound_change],
        ),
        (
            "clear then set",
            [&clear.outbound_change, &set.outbound_change],
        ),
    ] {
        let replica = observer(&base, &order);
        assert_eq!(ranges(&replica, text_id, BOLD), Vec::new(), "{label}");
    }

    // Sub-case c: the greater Clear covers the middle of a Set only.
    let mut high = fork(&base, HIGH);
    let mut low = fork(&base, LOW);
    let clear = commit(&mut high, unbold(text_id, 3, 5));
    let set = commit(&mut low, bold(text_id, 0, 8));
    let replica = observer(&base, &[&set.outbound_change, &clear.outbound_change]);
    assert_eq!(
        ranges(&replica, text_id, BOLD),
        vec![flag(0, 3), flag(5, 8)]
    );
}

/// Test 3: A sets, B (after A) clears, C (after A, concurrent with B) sets. The maximal spans are B and
/// C, and the greater of the two decides. A has the greatest identity of all, so a rule that took the
/// greatest OperationId of every active span would always answer A's Set.
#[test]
fn the_winner_is_the_greatest_of_the_causally_maximal_spans() {
    let a_actor = "f0000000000000000000000000000000";
    // (b actor, c actor, expected ranges): B greater than C means B's Clear wins.
    let arrangements: [(&str, &str, Ranges); 2] = [
        (
            "30000000000000000000000000000000",
            "20000000000000000000000000000000",
            Vec::new(),
        ),
        (
            "20000000000000000000000000000000",
            "30000000000000000000000000000000",
            vec![flag(0, 5)],
        ),
    ];
    for (b_actor, c_actor, expected) in arrangements {
        let (base, text_id) = base_with("hello world");
        let mut a = fork(&base, a_actor);
        let mut b = fork(&base, b_actor);
        let mut c = fork(&base, c_actor);
        let set_a = commit(&mut a, bold(text_id, 0, 5));
        deliver(&mut b, &set_a.outbound_change);
        deliver(&mut c, &set_a.outbound_change);
        let clear_b = commit(&mut b, unbold(text_id, 0, 5));
        let set_c = commit(&mut c, bold(text_id, 0, 5));
        let changes = [
            set_a.outbound_change.clone(),
            clear_b.outbound_change.clone(),
            set_c.outbound_change.clone(),
        ];
        let mut hashes = BTreeSet::new();
        for order in permutations(3) {
            let ordered: Vec<&[u8]> = order.iter().map(|&i| changes[i].as_slice()).collect();
            let replica = observer(&base, &ordered);
            assert_eq!(
                ranges(&replica, text_id, BOLD),
                expected,
                "b {b_actor} c {c_actor} order {order:?}"
            );
            hashes.insert(replica.state_hash().unwrap());
        }
        assert_eq!(hashes.len(), 1, "one state in every delivery order");
        // The senders converge with the observers.
        deliver(&mut b, &set_c.outbound_change);
        deliver(&mut c, &clear_b.outbound_change);
        assert_eq!(ranges(&b, text_id, BOLD), expected);
        assert_eq!(ranges(&c, text_id, BOLD), expected);
    }
}

/// A tiny deterministic generator (xorshift64*), so the seeded histories are reproducible.
struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        Self(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }

    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    fn below(&mut self, bound: usize) -> usize {
        (self.next() % bound as u64) as usize
    }
}

#[derive(Clone, Copy)]
enum Step {
    Mark,
    Insert,
    Delete,
}

/// A seeded history of three actors: 2 to 6 mark spans (sets and clears of three keys, overlapping
/// ranges), 1 to 3 text edits, and random synchronisation points, so some spans are causally ordered
/// and some concurrent. Returns the base, the text, and the canonical changes in production order.
fn seeded_history(seed: u64) -> (DocumentRuntime, TextId, Vec<Vec<u8>>) {
    let mut rng = Rng::new(seed);
    let (base, text_id) = base_with("abcdefghij");
    let actors = [
        "10000000000000000000000000000000",
        "80000000000000000000000000000000",
        "f0000000000000000000000000000000",
    ];
    let mut replicas: Vec<DocumentRuntime> = actors.iter().map(|hex| fork(&base, hex)).collect();
    let mut changes: Vec<Vec<u8>> = Vec::new();
    let mut seen = vec![Vec::<bool>::new(); 3];
    let mut plan = Vec::new();
    for _ in 0..2 + rng.below(5) {
        plan.push(Step::Mark);
    }
    for _ in 0..1 + rng.below(3) {
        plan.push(if rng.below(2) == 0 {
            Step::Insert
        } else {
            Step::Delete
        });
    }
    for index in (1..plan.len()).rev() {
        plan.swap(index, rng.below(index + 1));
    }
    for step in plan {
        let who = rng.below(3);
        if rng.below(2) == 0 {
            // Synchronise: apply every change this replica has not seen, in production order.
            for (index, change) in changes.iter().enumerate() {
                if !seen[who].get(index).copied().unwrap_or(false) {
                    deliver(&mut replicas[who], change);
                }
            }
            seen[who] = vec![true; changes.len()];
        }
        let length = replicas[who].visible_text(text_id).chars().count();
        let command = match step {
            Step::Mark if length > 0 => {
                let start = rng.below(length);
                let end = start + 1 + rng.below(length - start);
                match rng.below(3) {
                    0 if rng.below(10) < 7 => bold(text_id, start, end),
                    0 => unbold(text_id, start, end),
                    1 if rng.below(10) < 7 => set_mark(
                        text_id,
                        start,
                        end,
                        ITALIC,
                        CanonicalValue::Bool(true),
                        MarkBoundaryMode::Expanding,
                    ),
                    1 => clear(text_id, start, end, ITALIC),
                    _ if rng.below(10) < 7 => {
                        color(text_id, start, end, ["red", "blue", "green"][rng.below(3)])
                    }
                    _ => clear(text_id, start, end, COLOR),
                }
            }
            Step::Delete if length >= 2 => {
                let start = rng.below(length - 1);
                Command::DeleteText {
                    text_id,
                    start_scalar: start,
                    end_scalar: start + 1 + rng.below(length - start - 1),
                }
            }
            _ => Command::InsertText {
                text_id,
                scalar_index: rng.below(length + 1),
                text: "xy".into(),
            },
        };
        let produced = commit(&mut replicas[who], command);
        changes.push(produced.outbound_change);
        for flags in seen.iter_mut() {
            flags.resize(changes.len(), false);
        }
        seen[who][changes.len() - 1] = true;
    }
    (base, text_id, changes)
}

/// Test 4: 200 seeded histories; every delivery order (all of them up to four changes, 24 sampled
/// above that, always including the production order and its reverse) gives the same projection of
/// every catalog key that the history uses and the same state hash.
#[test]
fn seeded_histories_converge_in_every_sampled_delivery_order() {
    for seed in 0..200u64 {
        let (base, text_id, changes) = seeded_history(seed);
        let count = changes.len();
        let mut orders: Vec<Vec<usize>> = if count <= 4 {
            permutations(count)
        } else {
            let mut rng = Rng::new(seed + 10_000);
            let mut sampled = vec![(0..count).collect::<Vec<_>>(), (0..count).rev().collect()];
            while sampled.len() < 24 {
                let mut order: Vec<usize> = (0..count).collect();
                for index in (1..count).rev() {
                    order.swap(index, rng.below(index + 1));
                }
                sampled.push(order);
            }
            sampled
        };
        orders.dedup();
        let mut expected: Option<(Vec<Ranges>, KernelStateHash)> = None;
        for order in orders {
            let ordered: Vec<&[u8]> = order.iter().map(|&i| changes[i].as_slice()).collect();
            let replica = observer(&base, &ordered);
            let seen = (
                [BOLD, ITALIC, COLOR]
                    .iter()
                    .map(|key| ranges(&replica, text_id, key))
                    .collect::<Vec<_>>(),
                replica.state_hash().unwrap(),
            );
            match &expected {
                None => expected = Some(seen),
                Some(first) => assert_eq!(
                    first, &seen,
                    "seed {seed}: order {order:?} diverges from the first order"
                ),
            }
        }
    }
}

/// Test 5: the winner is computed per interval, not per span.
#[test]
fn the_winner_is_computed_per_interval_of_overlapping_spans() {
    let (base, text_id) = base_with("0123456789");
    // Later (causally) and smaller id: the inner span wins its interval.
    let mut outer = fork(&base, "f0000000000000000000000000000000");
    let mut inner = fork(&base, "20000000000000000000000000000000");
    let red = commit(&mut outer, color(text_id, 0, 10, "red"));
    deliver(&mut inner, &red.outbound_change);
    let blue = commit(&mut inner, color(text_id, 3, 6, "blue"));
    let replica = observer(&base, &[&red.outbound_change, &blue.outbound_change]);
    assert_eq!(
        ranges(&replica, text_id, COLOR),
        vec![named(0, 3, "red"), named(3, 6, "blue"), named(6, 10, "red")]
    );
    // Concurrent, the outer span has the greater id: it wins everywhere, one range.
    let mut outer = fork(&base, "f0000000000000000000000000000000");
    let mut inner = fork(&base, "20000000000000000000000000000000");
    let red = commit(&mut outer, color(text_id, 0, 10, "red"));
    let blue = commit(&mut inner, color(text_id, 3, 6, "blue"));
    let replica = observer(&base, &[&blue.outbound_change, &red.outbound_change]);
    assert_eq!(ranges(&replica, text_id, COLOR), vec![named(0, 10, "red")]);
    // Concurrent, the inner span has the greater id: it wins its interval.
    let mut outer = fork(&base, "20000000000000000000000000000000");
    let mut inner = fork(&base, "f0000000000000000000000000000000");
    let red = commit(&mut outer, color(text_id, 0, 10, "red"));
    let blue = commit(&mut inner, color(text_id, 3, 6, "blue"));
    let replica = observer(&base, &[&red.outbound_change, &blue.outbound_change]);
    assert_eq!(
        ranges(&replica, text_id, COLOR),
        vec![named(0, 3, "red"), named(3, 6, "blue"), named(6, 10, "red")]
    );
}

/// Test 6: the projection survives a snapshot round trip, with the history compacted into the actor
/// clock (exact compacted causality), and a later concurrent span is judged against the compacted
/// spans as it is against the live ones.
#[test]
fn the_projection_survives_a_snapshot_round_trip_and_compaction() {
    let (base, text_id) = base_with("hello world");
    let mut a = fork(&base, "f0000000000000000000000000000000");
    let mut b = fork(&base, "20000000000000000000000000000000");
    let mut c = fork(&base, "30000000000000000000000000000000");
    let set_a = commit(&mut a, bold(text_id, 0, 5));
    deliver(&mut b, &set_a.outbound_change);
    let clear_b = commit(&mut b, unbold(text_id, 0, 5));
    // C never saw A or B and has the greater id than B: C's Set is maximal together with B's Clear.
    let set_c = commit(&mut c, bold(text_id, 0, 5));

    let live = observer(&base, &[&set_a.outbound_change, &clear_b.outbound_change]);
    assert_eq!(ranges(&live, text_id, BOLD), Vec::new());
    let mut compacted = live.clone();
    compacted.compact_proven_history().unwrap();
    assert_eq!(ranges(&compacted, text_id, BOLD), Vec::new());

    let bytes = live.current_snapshot().snapshot_blob_bytes().unwrap();
    let restored = |actor_hex: &str| {
        DocumentRuntime::from_snapshot(
            Snapshot::decode_canonical(&bytes).unwrap(),
            actor(actor_hex),
        )
        .unwrap()
    };
    let mut from_snapshot = restored("00000000000000000000000000000006");
    assert_eq!(ranges(&from_snapshot, text_id, BOLD), Vec::new());
    assert_eq!(
        from_snapshot.state_hash().unwrap(),
        live.state_hash().unwrap()
    );

    // The concurrent Set arrives after the restore, and after the compaction.
    let mut live = live;
    deliver(&mut live, &set_c.outbound_change);
    deliver(&mut compacted, &set_c.outbound_change);
    deliver(&mut from_snapshot, &set_c.outbound_change);
    for (label, replica) in [
        ("live", &live),
        ("compacted", &compacted),
        ("restored", &from_snapshot),
    ] {
        assert_eq!(ranges(replica, text_id, BOLD), vec![flag(0, 5)], "{label}");
    }
    assert_eq!(
        live.state_hash().unwrap(),
        from_snapshot.state_hash().unwrap()
    );
    assert_eq!(live.state_hash().unwrap(), compacted.state_hash().unwrap());

    // A change authored after the restore follows every compacted span.
    let mut author = restored("00000000000000000000000000000007");
    deliver(&mut author, &set_c.outbound_change);
    let late_clear = commit(&mut author, unbold(text_id, 0, 5));
    assert_eq!(ranges(&author, text_id, BOLD), Vec::new());
    deliver(&mut live, &late_clear.outbound_change);
    assert_eq!(ranges(&live, text_id, BOLD), Vec::new());
}

struct EveryAtomHappensBefore;

impl CausalContext for EveryAtomHappensBefore {
    fn operation_happens_before(&self, candidate: OperationId, current: OperationId) -> bool {
        if candidate.actor_id == current.actor_id
            && candidate.actor_sequence == current.actor_sequence
        {
            return candidate.operation_index < current.operation_index;
        }
        true
    }
}

/// Test 7: a span whose OperationId exists with identical content is a no-op, and with different
/// content it is structurally invalid, at the text-state level (ADR-0024 decision 4, Idempotence).
#[test]
fn a_repeated_span_is_a_no_op_and_a_different_span_under_one_id_is_refused() {
    let text_id = TextId::from_bytes([9; 16]);
    let run = OperationId::new(actor("0000000000000000000000000000000a"), 1, 0).unwrap();
    let mut text = collab_text::ProductionTextState::new(text_id);
    text.apply_insert_run(
        run,
        &TextInsertRun::new(text_id, AtomRef::Start, AtomRef::End, "abcd").unwrap(),
        &EveryAtomHappensBefore,
    )
    .unwrap();
    let (start, end) = text
        .anchors_for_mark_range(0, 2, MarkBoundaryMode::Fixed)
        .unwrap();
    let span = |value: MarkValue, end: TextAnchor| TextMarkSpan {
        text_id,
        start,
        end,
        key: BOLD.into(),
        value,
        boundary_mode: MarkBoundaryMode::Fixed,
        explicit_start_association: None,
        explicit_end_association: None,
    };
    let mark_id = OperationId::new(actor("0000000000000000000000000000000b"), 1, 0).unwrap();
    let original = span(MarkValue::Set(CanonicalValue::Bool(true)), end);
    text.apply_mark_span(mark_id, original.clone(), &EveryAtomHappensBefore)
        .unwrap();
    assert_eq!(text.marks().len(), 1);
    let bytes = text.canonical_bytes().unwrap();

    // The same id and the same content: Ok, and nothing is pushed.
    text.apply_mark_span(mark_id, original.clone(), &EveryAtomHappensBefore)
        .unwrap();
    assert_eq!(text.marks().len(), 1);
    assert_eq!(text.canonical_bytes().unwrap(), bytes);

    // The same id and a different value, and a different range: structurally invalid, no change.
    let (_, wider_end) = text
        .anchors_for_mark_range(0, 3, MarkBoundaryMode::Fixed)
        .unwrap();
    for different in [
        span(MarkValue::Clear, end),
        span(MarkValue::Set(CanonicalValue::Bool(true)), wider_end),
    ] {
        let error = text
            .apply_mark_span(mark_id, different, &EveryAtomHappensBefore)
            .unwrap_err();
        assert!(matches!(error, CollabError::Structural(_)), "{error:?}");
        assert_eq!(text.marks().len(), 1);
        assert_eq!(text.canonical_bytes().unwrap(), bytes);
    }
    // A different id with the same content is a second span.
    let other_id = OperationId::new(actor("0000000000000000000000000000000b"), 2, 0).unwrap();
    text.apply_mark_span(other_id, original, &EveryAtomHappensBefore)
        .unwrap();
    assert_eq!(text.marks().len(), 2);
}

// ---------------------------------------------------------------------------------------------
// Section 1: local admission (the catalog runs before any state changes)

#[test]
fn a_mark_command_outside_the_catalog_is_refused_before_any_state_changes() {
    let (mut runtime, text_id) = base_with("hello");
    let hash = runtime.state_hash().unwrap();
    let version = runtime.graph().version();
    for command in [
        set_mark(
            text_id,
            0,
            2,
            "bold",
            CanonicalValue::Bool(true),
            MarkBoundaryMode::Fixed,
        ),
        set_mark(
            text_id,
            0,
            2,
            BOLD,
            CanonicalValue::Bool(false),
            MarkBoundaryMode::Fixed,
        ),
        set_mark(
            text_id,
            0,
            2,
            "core.x",
            CanonicalValue::Bool(true),
            MarkBoundaryMode::Fixed,
        ),
        clear(text_id, 0, 2, "bold"),
        color(text_id, 0, 2, "caf\u{e9}"),
    ] {
        // The single-command path.
        assert_eq!(
            runtime.transact(
                TransactionMetadata::default(),
                std::slice::from_ref(&command)
            ),
            Err(CollabError::InvalidRange),
            "{command:?}"
        );
        // The stepped path refuses at the step, and the transaction stays usable.
        let handle = runtime
            .begin_transaction(TransactionMetadata::default())
            .unwrap();
        assert_eq!(
            runtime.execute(handle, command.clone()).map(|_| ()),
            Err(CollabError::InvalidRange),
            "{command:?}"
        );
        runtime
            .execute(handle, bold(text_id, 0, 2))
            .expect("the transaction is usable after the refused step");
        runtime.abort(handle).unwrap();
        assert_eq!(runtime.state_hash().unwrap(), hash);
        assert_eq!(runtime.graph().version(), version);
    }
    // The controls: the catalog key with its valid value commits.
    commit(&mut runtime, bold(text_id, 0, 2));
    assert_eq!(ranges(&runtime, text_id, BOLD), vec![flag(0, 2)]);
}

// ---------------------------------------------------------------------------------------------
// Section 4: MarksChanged only when a winner changes

/// The expected patches of one change on a text of `"a\u{1f600}bcd"` (UTF-16 units: a 1, the
/// emoji 2, b, c, d): scalars [1, 3) are UTF-16 [1, 4).
const WIDE: &str = "a\u{1f600}bcd";

#[test]
fn a_set_that_changes_the_winner_emits_one_exact_marks_changed() {
    let (base, text_id) = base_with(WIDE);
    let expected = vec![marks_changed(text_id, 1, 3)];

    // The single-command path, and the stepped path.
    let mut single = fork(&base, "00000000000000000000000000000011");
    let produced = commit(&mut single, bold(text_id, 1, 3));
    assert_eq!(produced.patches, expected);
    let mut stepped = fork(&base, "00000000000000000000000000000011");
    let handle = stepped
        .begin_transaction(TransactionMetadata::default())
        .unwrap();
    let step = stepped.execute(handle, bold(text_id, 1, 3)).unwrap();
    assert_eq!(step.patches, expected);
    let committed = stepped.commit(handle).unwrap();
    assert_eq!(committed.patches, expected);
    assert_eq!(committed.outbound_change, produced.outbound_change);

    // The remote patch path.
    let mut remote = fork(&base, "00000000000000000000000000000012");
    let applied = deliver(&mut remote, &produced.outbound_change);
    assert_eq!(applied.patches, expected);

    // The silent path reaches the same state and reports nothing.
    let mut silent = fork(&base, "00000000000000000000000000000013");
    let silent_result = silent
        .apply_change_silent_deferred_hash(&produced.outbound_change)
        .unwrap();
    assert_eq!(silent_result.accepted_changes, 1);
    assert_eq!(silent.state_hash().unwrap(), remote.state_hash().unwrap());

    // The materialized diff (the rebuild path) reports the same list.
    let before = fork(&base, "00000000000000000000000000000014");
    let full = diff_materialized_to_patches(
        before.materialized_refs(),
        remote.materialized_refs(),
        None,
        (before.graph(), remote.graph()),
    )
    .unwrap();
    assert_eq!(full, expected);
}

/// The silent path and the batch path report no patch, so what they must share with the patch path
/// is the state: the projection of every key and the state hash, on the causal scenario of CO2 and on
/// the concurrent one.
#[test]
fn the_silent_and_batch_paths_reach_the_projection_of_the_patch_path() {
    let (base, text_id) = base_with("hello world");
    let mut high = fork(&base, HIGH);
    let mut low = fork(&base, LOW);
    let mut other = fork(&base, "30000000000000000000000000000000");
    let set = commit(&mut high, bold(text_id, 0, 5));
    deliver(&mut low, &set.outbound_change);
    let clear = commit(&mut low, unbold(text_id, 0, 5));
    // A Set that neither saw, with an id between the two actors: concurrent with both.
    let concurrent = commit(&mut other, bold(text_id, 2, 8));
    let changes = [
        set.outbound_change.clone(),
        clear.outbound_change.clone(),
        concurrent.outbound_change.clone(),
    ];

    let by_patch = observer(&base, &changes);
    let mut by_silent = fork(&base, "00000000000000000000000000000005");
    for change in &changes {
        by_silent.apply_change_silent_deferred_hash(change).unwrap();
    }
    let mut by_batch = fork(&base, "00000000000000000000000000000005");
    {
        let mut batch = by_batch.begin_silent_record_batch();
        for change in &changes {
            batch
                .apply(Arc::new(ChangeRecord::decode(change).unwrap()))
                .unwrap();
        }
        batch.commit();
    }
    // The causal winners: the Clear follows the Set, and the concurrent Set wins [2, 8) over it.
    let expected = vec![flag(2, 8)];
    for (label, replica) in [
        ("patch", &by_patch),
        ("silent", &by_silent),
        ("batch", &by_batch),
    ] {
        assert_eq!(ranges(replica, text_id, BOLD), expected, "{label}");
        assert_eq!(
            replica.state_hash().unwrap(),
            by_patch.state_hash().unwrap(),
            "{label}"
        );
    }
}

#[test]
fn a_clear_dominated_by_a_concurrent_greater_set_emits_no_patch() {
    let (base, text_id) = base_with("hello world");
    let mut high = fork(&base, HIGH);
    let mut low = fork(&base, LOW);
    let set = commit(&mut high, bold(text_id, 0, 5));
    // The Clear, authored where nothing is bold yet, changes no winner locally either.
    let clear = commit(&mut low, unbold(text_id, 0, 5));
    assert_eq!(clear.patches, Vec::<Patch>::new());
    // A receiver that holds the Set: the lower Clear changes no winner.
    let mut receiver = fork(&base, "00000000000000000000000000000005");
    assert_eq!(
        deliver(&mut receiver, &set.outbound_change).patches,
        vec![marks_changed(text_id, 0, 5)]
    );
    assert_eq!(
        deliver(&mut receiver, &clear.outbound_change).patches,
        Vec::<Patch>::new()
    );
    assert_eq!(ranges(&receiver, text_id, BOLD), vec![flag(0, 5)]);
    // The other order: the Clear first changes nothing, then the greater Set shows.
    let mut other = fork(&base, "00000000000000000000000000000006");
    assert_eq!(
        deliver(&mut other, &clear.outbound_change).patches,
        Vec::<Patch>::new()
    );
    assert_eq!(
        deliver(&mut other, &set.outbound_change).patches,
        vec![marks_changed(text_id, 0, 5)]
    );
    // The materialized diff of the same step agrees.
    let before = fork(&base, "00000000000000000000000000000007");
    let mut after = before.clone();
    deliver(&mut after, &set.outbound_change);
    let mut after_both = after.clone();
    deliver(&mut after_both, &clear.outbound_change);
    assert_eq!(
        diff_materialized_to_patches(
            after.materialized_refs(),
            after_both.materialized_refs(),
            None,
            (after.graph(), after_both.graph())
        )
        .unwrap(),
        Vec::<Patch>::new()
    );
}

#[test]
fn a_set_equal_to_the_current_winner_emits_no_patch_and_a_wider_one_emits_the_difference() {
    let (base, text_id) = base_with("hello world");
    let mut author = fork(&base, "00000000000000000000000000000021");
    let first = commit(&mut author, bold(text_id, 0, 3));
    assert_eq!(first.patches, vec![marks_changed(text_id, 0, 3)]);
    // The same value over the same range: no winner changes (value equality, not span identity).
    let again = commit(&mut author, bold(text_id, 0, 3));
    assert_eq!(again.patches, Vec::<Patch>::new());
    let inside = commit(&mut author, bold(text_id, 1, 2));
    assert_eq!(inside.patches, Vec::<Patch>::new());
    // A wider range changes only the part that was not bold.
    let wider = commit(&mut author, bold(text_id, 0, 5));
    assert_eq!(wider.patches, vec![marks_changed(text_id, 3, 2)]);

    // A receiver reports the same.
    let mut receiver = fork(&base, "00000000000000000000000000000022");
    for (change, expected) in [
        (&first, vec![marks_changed(text_id, 0, 3)]),
        (&again, Vec::new()),
        (&inside, Vec::new()),
        (&wider, vec![marks_changed(text_id, 3, 2)]),
    ] {
        assert_eq!(
            deliver(&mut receiver, &change.outbound_change).patches,
            expected
        );
    }
}

#[test]
fn the_marks_of_one_change_coalesce_where_they_overlap_and_stay_apart_elsewhere() {
    let (base, text_id) = base_with("0123456789");
    let mut author = fork(&base, "00000000000000000000000000000031");
    let handle = author
        .begin_transaction(TransactionMetadata::default())
        .unwrap();
    for (start, end) in [(0, 3), (2, 5), (7, 9)] {
        author.execute(handle, bold(text_id, start, end)).unwrap();
    }
    let committed = author.commit(handle).unwrap();
    let remote = {
        let mut receiver = fork(&base, "00000000000000000000000000000032");
        deliver(&mut receiver, &committed.outbound_change).patches
    };
    // The remote path sees the whole change at once: the overlapping spans coalesce.
    assert_eq!(
        remote,
        vec![marks_changed(text_id, 0, 5), marks_changed(text_id, 7, 2)]
    );
    // The stepped path reports each step as it applied: [0,3), then the new [3,5), then [7,9).
    assert_eq!(
        committed.patches,
        vec![
            marks_changed(text_id, 0, 3),
            marks_changed(text_id, 3, 2),
            marks_changed(text_id, 7, 2)
        ]
    );
}

/// RM4.7 review fix, X5 (this replaces the first version of the test, which asserted that a remote
/// change that edits the text reports the text patches only: the first T1 spec was wrong). A mark that
/// the change adds is reported even when the same change edits the text, in the coordinates of the
/// text after the edit.
#[test]
fn a_remote_change_that_also_changes_the_visible_text_reports_the_marks_it_adds() {
    let (base, text_id) = base_with("abcd");
    let mut author = fork(&base, "00000000000000000000000000000041");
    let handle = author
        .begin_transaction(TransactionMetadata::default())
        .unwrap();
    author
        .execute(
            handle,
            Command::InsertText {
                text_id,
                scalar_index: 4,
                text: "ef".into(),
            },
        )
        .unwrap();
    author.execute(handle, bold(text_id, 0, 2)).unwrap();
    let committed = author.commit(handle).unwrap();
    let mut receiver = fork(&base, "00000000000000000000000000000042");
    let before = receiver.clone();
    let applied = deliver(&mut receiver, &committed.outbound_change);
    let expected = vec![
        Patch::TextInserted {
            text_id,
            range: Utf16Range::new(4, 2),
            text: "ef".into(),
        },
        marks_changed(text_id, 0, 2),
    ];
    assert_eq!(applied.patches, expected);
    // The local commit reports the same list, and so does the materialized diff.
    assert_eq!(committed.patches, expected);
    assert_eq!(
        diff_materialized_to_patches(
            before.materialized_refs(),
            receiver.materialized_refs(),
            None,
            (before.graph(), receiver.graph())
        )
        .unwrap(),
        expected
    );
    assert_eq!(ranges(&receiver, text_id, BOLD), vec![flag(0, 2)]);
}

/// RM4.7 review fix, X5: one transaction that inserts "XY" and bolds it. The remote path emits the text
/// insertion and then the marks, with the range that the local commit reports.
#[test]
fn a_transaction_that_inserts_text_and_marks_it_reports_the_same_marks_range_remotely() {
    let (base, text_id) = base_with("ab");
    let mut author = fork(&base, "00000000000000000000000000000043");
    let handle = author
        .begin_transaction(TransactionMetadata::default())
        .unwrap();
    author
        .execute(
            handle,
            Command::InsertText {
                text_id,
                scalar_index: 1,
                text: "XY".into(),
            },
        )
        .unwrap();
    author.execute(handle, bold(text_id, 1, 3)).unwrap();
    let committed = author.commit(handle).unwrap();
    assert_eq!(author.visible_text(text_id), "aXYb");
    let expected = vec![
        Patch::TextInserted {
            text_id,
            range: Utf16Range::new(1, 2),
            text: "XY".into(),
        },
        marks_changed(text_id, 1, 2),
    ];
    assert_eq!(committed.patches, expected, "the local commit");
    let mut receiver = fork(&base, "00000000000000000000000000000044");
    let before = receiver.clone();
    let applied = deliver(&mut receiver, &committed.outbound_change);
    assert_eq!(applied.patches, expected, "the remote path");
    assert_eq!(
        diff_materialized_to_patches(
            before.materialized_refs(),
            receiver.materialized_refs(),
            None,
            (before.graph(), receiver.graph())
        )
        .unwrap(),
        expected,
        "the materialized diff"
    );
    // The silent path reaches the same state.
    let mut silent = fork(&base, "00000000000000000000000000000045");
    silent
        .apply_change_silent_deferred_hash(&committed.outbound_change)
        .unwrap();
    assert_eq!(silent.state_hash().unwrap(), receiver.state_hash().unwrap());
    assert_eq!(ranges(&silent, text_id, BOLD), vec![flag(1, 3)]);
}

/// The visible string is unchanged but the atoms are not (the first character is deleted and typed
/// again): the span that covered the old atom no longer covers the new one, so a winner changed over
/// [0, 1) although no mark operation is in the change.
#[test]
fn a_retyped_character_reports_the_mark_range_that_it_lost() {
    let (base, text_id) = base_with("ab");
    let mut author = fork(&base, "00000000000000000000000000000051");
    let marked = commit(&mut author, bold(text_id, 0, 1));
    let mut receiver = fork(&base, "00000000000000000000000000000052");
    deliver(&mut receiver, &marked.outbound_change);
    assert_eq!(ranges(&receiver, text_id, BOLD), vec![flag(0, 1)]);

    let handle = author
        .begin_transaction(TransactionMetadata::default())
        .unwrap();
    author
        .execute(
            handle,
            Command::DeleteText {
                text_id,
                start_scalar: 0,
                end_scalar: 1,
            },
        )
        .unwrap();
    author
        .execute(
            handle,
            Command::InsertText {
                text_id,
                scalar_index: 0,
                text: "a".into(),
            },
        )
        .unwrap();
    let retyped = author.commit(handle).unwrap();
    assert_eq!(author.visible_text(text_id), "ab");
    let before = receiver.clone();
    let applied = deliver(&mut receiver, &retyped.outbound_change);
    assert_eq!(receiver.visible_text(text_id), "ab");
    assert_eq!(
        ranges(&receiver, text_id, BOLD),
        ranges(&author, text_id, BOLD)
    );
    assert_eq!(applied.patches, vec![marks_changed(text_id, 0, 1)]);
    // The materialized diff agrees.
    assert_eq!(
        diff_materialized_to_patches(
            before.materialized_refs(),
            receiver.materialized_refs(),
            None,
            (before.graph(), receiver.graph())
        )
        .unwrap(),
        applied.patches
    );
    // The helper itself, over the two states and no new mark, judges every key because the atoms moved.
    assert_eq!(
        mark_patches(
            before.text(text_id),
            receiver.text(text_id).unwrap(),
            &GraphCausalContext::new(receiver.graph()),
            &[],
        ),
        applied.patches
    );
}

// ---------------------------------------------------------------------------------------------
// Section 5: boundary modes (CO8, SPEC-005 section 13.1)

/// Inserts `text` at `index` in a copy of the runtime and returns the bold ranges.
fn bold_after_inserts(
    runtime: &DocumentRuntime,
    text_id: TextId,
    inserts: &[(usize, &str)],
) -> Ranges {
    let mut copy = runtime.clone();
    for (index, text) in inserts {
        commit(
            &mut copy,
            Command::InsertText {
                text_id,
                scalar_index: *index,
                text: (*text).into(),
            },
        );
    }
    ranges(&copy, text_id, BOLD)
}

#[test]
fn an_expanding_mark_includes_text_inserted_at_either_boundary() {
    let (mut runtime, text_id) = base_with("abcd");
    commit(
        &mut runtime,
        set_mark(
            text_id,
            1,
            3,
            BOLD,
            CanonicalValue::Bool(true),
            MarkBoundaryMode::Expanding,
        ),
    );
    assert_eq!(ranges(&runtime, text_id, BOLD), vec![flag(1, 3)]);
    // At the start boundary (before "b"), and at the end boundary (after "c").
    assert_eq!(
        bold_after_inserts(&runtime, text_id, &[(1, "S")]),
        vec![flag(1, 4)]
    );
    assert_eq!(
        bold_after_inserts(&runtime, text_id, &[(3, "E")]),
        vec![flag(1, 4)]
    );
    assert_eq!(
        bold_after_inserts(&runtime, text_id, &[(3, "E"), (1, "S")]),
        vec![flag(1, 5)]
    );
}

#[test]
fn a_fixed_mark_excludes_text_inserted_at_either_boundary() {
    let (mut runtime, text_id) = base_with("abcd");
    commit(&mut runtime, bold(text_id, 1, 3));
    assert_eq!(ranges(&runtime, text_id, BOLD), vec![flag(1, 3)]);
    assert_eq!(
        bold_after_inserts(&runtime, text_id, &[(1, "S")]),
        vec![flag(2, 4)]
    );
    assert_eq!(
        bold_after_inserts(&runtime, text_id, &[(3, "E")]),
        vec![flag(1, 3)]
    );
    assert_eq!(
        bold_after_inserts(&runtime, text_id, &[(3, "E"), (1, "S")]),
        vec![flag(2, 4)]
    );
    // Text inserted inside the range is inside under every mode.
    assert_eq!(
        bold_after_inserts(&runtime, text_id, &[(2, "M")]),
        vec![flag(1, 4)]
    );
}

#[test]
fn an_explicit_mark_follows_its_associations_at_each_boundary() {
    use collab_types::AnchoredTextCommand;
    let (runtime, text_id) = base_with("abcd");
    // [start association, end association] -> bold range after "S" at the start gap and "E" at the
    // end gap: BeforeConcurrent at the start and AfterConcurrent at the end expand, the other two
    // associations fix the edge.
    let cases = [
        (
            AnchorAssociation::BeforeConcurrent,
            AnchorAssociation::AfterConcurrent,
            vec![flag(1, 5)],
        ),
        (
            AnchorAssociation::AfterConcurrent,
            AnchorAssociation::BeforeConcurrent,
            vec![flag(2, 4)],
        ),
        (
            AnchorAssociation::BeforeConcurrent,
            AnchorAssociation::BeforeConcurrent,
            vec![flag(1, 4)],
        ),
        (
            AnchorAssociation::AfterConcurrent,
            AnchorAssociation::AfterConcurrent,
            vec![flag(2, 5)],
        ),
    ];
    for (start_association, end_association, expected) in cases {
        let mut marked = runtime.clone();
        let range = TextRange {
            start: marked.anchor_at(text_id, 1, start_association).unwrap(),
            end: marked.anchor_at(text_id, 3, end_association).unwrap(),
        };
        commit(
            &mut marked,
            Command::AnchoredText(Box::new(AnchoredTextCommand::SetMark {
                range,
                key: BOLD.into(),
                value: CanonicalValue::Bool(true),
                boundary_mode: MarkBoundaryMode::Explicit,
            })),
        );
        assert_eq!(ranges(&marked, text_id, BOLD), vec![flag(1, 3)]);
        assert_eq!(
            bold_after_inserts(&marked, text_id, &[(3, "E"), (1, "S")]),
            expected,
            "{start_association:?} {end_association:?}"
        );
    }
}
