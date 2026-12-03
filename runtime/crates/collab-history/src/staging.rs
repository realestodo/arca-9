//! The staging journal of the change graph (RM4.6 P5, audit CO5).
//!
//! A remote apply or a batch must be atomic over the graph: a refusal leaves it exactly as it was.
//! Before P5 that atomicity came from a copy of the graph (about fifteen BTreeMap spines, O(history))
//! made for every apply. The graph now keeps an undo journal instead. `savepoint` opens a point,
//! every mutation made after it is journaled with its exact inverse, `rollback_to` undoes them in
//! reverse order, and `release` keeps them. Savepoints nest and close in LIFO order, and closing the
//! outermost one ends staging.
//!
//! What is journaled depends on how often the mutation happens:
//!
//! * the hot mutators (`accept_ready`, `insert_pending`, `remove_pending`) record a precise inverse
//!   that costs one small entry;
//! * the promotion candidates are restored whole from a copy taken when a savepoint opens (the set is
//!   empty or tiny at rest, bounded by the pending limit);
//! * the rare whole-graph mutators (a quarantine, a compaction, a rebuild of the indexes, a fork
//!   conflict) take one full copy of the graph before they run, and that copy covers every mutation
//!   they make, so their nested calls record nothing (`suspended`).
//!
//! A clone of a graph never carries a journal (`StagingSlot::clone`), so a copy is an ordinary graph.
//! When no savepoint is open nothing is recorded and a mutator pays one branch.

use crate::instrumentation::{self, Counter};
use crate::{ChangeGraph, ChangeRecord};
use collab_types::{ActorId, ChangeId};
use std::collections::BTreeSet;
use std::sync::Arc;

/// A rare whole-graph mutation in progress (see `ChangeGraph::rare`): the graph, borrowed for the
/// call, with the journal suspended when this scope took the full copy. Dropping the scope resumes
/// the journal, so no exit of the mutation (a normal return, an early return of an error, a panic
/// that unwinds) leaves it suspended.
pub(crate) struct RareScope<'graph> {
    graph: &'graph mut ChangeGraph,
    /// Whether this scope took the full copy and suspended the journal.
    owner: bool,
}

impl<'graph> RareScope<'graph> {
    pub(crate) fn begin(graph: &'graph mut ChangeGraph) -> Self {
        let owner = graph.begin_rare();
        Self { graph, owner }
    }
}

impl std::ops::Deref for RareScope<'_> {
    type Target = ChangeGraph;

    fn deref(&self) -> &ChangeGraph {
        self.graph
    }
}

impl std::ops::DerefMut for RareScope<'_> {
    fn deref_mut(&mut self) -> &mut ChangeGraph {
        self.graph
    }
}

impl Drop for RareScope<'_> {
    fn drop(&mut self) {
        if self.owner {
            if let Some(staging) = self.graph.staging.0.as_mut() {
                staging.suspended = false;
            }
        }
    }
}

/// A point of the staging journal to roll back to or release.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct GraphSavepoint {
    depth: usize,
    journal_len: usize,
}

/// The journal of a graph while at least one savepoint is open.
pub(crate) struct Staging {
    /// The number of open savepoints.
    depth: usize,
    undo: Vec<GraphUndo>,
    /// Set while a rare whole-graph mutator runs after its full copy, so that its nested calls record
    /// nothing: the copy already covers them.
    suspended: bool,
}

/// The inverse of one mutation of the graph.
#[derive(Clone)]
pub(crate) enum GraphUndo {
    /// The promotion candidate set as it was when a savepoint opened.
    Candidates(BTreeSet<ChangeId>),
    /// Inverse of `accept_ready`.
    Accept {
        id: ChangeId,
        actor: ActorId,
        sequence: u64,
        prior_actor_max: Option<u64>,
        prior_clock_index: Option<ChangeId>,
        new_actor_slot: bool,
        /// The dependencies that were heads and were removed.
        removed_heads: Vec<ChangeId>,
        /// The dependencies whose accepted-dependents set gained `id`.
        dependents_added: Vec<ChangeId>,
    },
    /// Inverse of `insert_pending`.
    PendingInsert {
        id: ChangeId,
        prior_pending_clock: Option<ChangeId>,
        prior_pending_bytes: usize,
    },
    /// Inverse of `remove_pending`.
    PendingRemove {
        record: Arc<ChangeRecord>,
        prior_pending_clock: Option<ChangeId>,
    },
    /// A full copy taken before a rare whole-graph mutation.
    Full(Box<ChangeGraph>),
}

/// The journal slot of a graph. A clone never carries a journal, so the slot clones to an empty one
/// (and counts the clone in instrumented builds: every clone of a graph passes through here).
#[derive(Default)]
pub(crate) struct StagingSlot(Option<Staging>);

impl Clone for StagingSlot {
    fn clone(&self) -> Self {
        instrumentation::count(Counter::GraphClones);
        StagingSlot(None)
    }
}

impl std::fmt::Debug for StagingSlot {
    /// The journal is not part of the state of a graph, so the debug form (which tests compare
    /// before and after an operation) only says whether one is open.
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("StagingSlot")
            .field("open", &self.0.is_some())
            .finish()
    }
}

impl ChangeGraph {
    /// Opens a savepoint. Starts staging when none is open. Nestable.
    pub fn savepoint(&mut self) -> GraphSavepoint {
        let candidates = self.promotion_candidates.clone();
        let staging = self.staging.0.get_or_insert_with(|| Staging {
            depth: 0,
            undo: Vec::new(),
            suspended: false,
        });
        debug_assert!(
            !staging.suspended,
            "a savepoint cannot open inside a rare whole-graph mutation"
        );
        staging.undo.push(GraphUndo::Candidates(candidates));
        let savepoint = GraphSavepoint {
            depth: staging.depth,
            journal_len: staging.undo.len() - 1,
        };
        staging.depth += 1;
        savepoint
    }

    /// Undoes every mutation made since `savepoint`, in reverse order, and closes it. Savepoints
    /// close in LIFO order; one that was opened after `savepoint` and never closed (an unwinding
    /// caller) is closed with it. Closing the outermost savepoint ends staging.
    pub fn rollback_to(&mut self, savepoint: GraphSavepoint) {
        let Some(staging) = self.staging.0.as_mut() else {
            debug_assert!(false, "rollback_to without an open savepoint");
            return;
        };
        debug_assert!(
            savepoint.depth < staging.depth,
            "a savepoint is closed while it is open"
        );
        // A rare mutator that never returned (a panic unwound through it and was caught above this
        // call) leaves the journal suspended. Its full copy is the journal entry that restores the
        // graph, so the journal is released before the entries are undone.
        staging.suspended = false;
        loop {
            let entry = match self.staging.0.as_mut() {
                Some(staging) if staging.undo.len() > savepoint.journal_len => staging.undo.pop(),
                _ => None,
            };
            let Some(entry) = entry else { break };
            self.apply_undo(entry);
        }
        self.close_to(savepoint);
    }

    /// Keeps the mutations. Closing the outermost savepoint drops the journal; an inner release keeps
    /// its entries for the outer savepoint.
    pub fn release(&mut self, savepoint: GraphSavepoint) {
        let Some(staging) = self.staging.0.as_ref() else {
            debug_assert!(false, "release without an open savepoint");
            return;
        };
        debug_assert!(
            savepoint.depth < staging.depth,
            "a savepoint is closed while it is open"
        );
        self.close_to(savepoint);
    }

    /// Whether a savepoint is open.
    pub fn is_staging(&self) -> bool {
        self.staging.0.is_some()
    }

    /// A copy of the graph as it was when `savepoint` opened, for a reader that needs the graph
    /// before a staged change (a diff between the state before and after). The journal is left
    /// intact, so the savepoint can still be rolled back or released. O(history): it is meant for the
    /// rare paths only. The copy starts from the oldest whole-graph copy of the journal suffix when
    /// there is one (it holds the graph before the first rare mutation), else from a clone of the
    /// graph, and undoes the older entries.
    pub fn clone_as_of(&self, savepoint: GraphSavepoint) -> ChangeGraph {
        let Some(staging) = self.staging.0.as_ref() else {
            return self.clone();
        };
        debug_assert!(savepoint.depth < staging.depth);
        let suffix = &staging.undo[savepoint.journal_len.min(staging.undo.len())..];
        let first_full = suffix
            .iter()
            .position(|entry| matches!(entry, GraphUndo::Full(_)));
        let (mut copy, older) = match first_full {
            Some(index) => {
                let GraphUndo::Full(whole) = &suffix[index] else {
                    unreachable!("the position matched a full copy");
                };
                ((**whole).clone(), &suffix[..index])
            }
            None => (self.clone(), suffix),
        };
        for entry in older.iter().rev() {
            copy.apply_undo(entry.clone());
        }
        copy
    }

    /// Closes `savepoint` and every savepoint opened after it; the last one ends staging.
    fn close_to(&mut self, savepoint: GraphSavepoint) {
        if let Some(staging) = self.staging.0.as_mut() {
            staging.depth = savepoint.depth;
            if staging.depth == 0 {
                self.staging.0 = None;
            }
        }
    }

    /// Whether a mutation made now is journaled: a savepoint is open and no whole-graph copy covers
    /// the running mutator.
    #[inline]
    pub(crate) fn journaling(&self) -> bool {
        matches!(&self.staging.0, Some(staging) if !staging.suspended)
    }

    /// Journals the inverse of a mutation that was just made.
    pub(crate) fn record_undo(&mut self, undo: GraphUndo) {
        if let Some(staging) = self.staging.0.as_mut() {
            if !staging.suspended {
                staging.undo.push(undo);
            }
        }
    }

    /// Runs `body` as a rare whole-graph mutation: when a savepoint is open, one full copy of the
    /// graph is journaled first and the journal is suspended while `body` runs, so that the copy is
    /// the only entry and the calls nested in `body` (which may be rare mutators too) record nothing.
    /// Without a savepoint it just runs `body`.
    pub(crate) fn rare<T>(&mut self, body: impl FnOnce(&mut Self) -> T) -> T {
        // The scope resumes the journal when it is dropped, on every exit of `body`, unwinding
        // included.
        let mut scope = RareScope::begin(self);
        body(&mut scope)
    }

    fn begin_rare(&mut self) -> bool {
        if !self.journaling() {
            return false;
        }
        // The clone carries no journal, and is counted as a graph clone and as a full undo copy.
        let copy = Box::new(self.clone());
        instrumentation::count(Counter::FullUndoCopies);
        let staging = self
            .staging
            .0
            .as_mut()
            .expect("journaling implies an open savepoint");
        staging.undo.push(GraphUndo::Full(copy));
        staging.suspended = true;
        true
    }

    /// Replaces the state of the graph with `next` and keeps the journal slot of this graph: a
    /// whole-struct assignment would drop the journal.
    pub(crate) fn replace_state(&mut self, mut next: ChangeGraph) {
        std::mem::swap(&mut self.staging, &mut next.staging);
        *self = next;
    }

    /// Applies the inverse of one journaled mutation. The journal itself is not touched.
    fn apply_undo(&mut self, entry: GraphUndo) {
        match entry {
            GraphUndo::Candidates(candidates) => {
                self.promotion_candidates = candidates;
            }
            GraphUndo::Accept {
                id,
                actor,
                sequence,
                prior_actor_max,
                prior_clock_index,
                new_actor_slot,
                removed_heads,
                dependents_added,
            } => {
                self.accepted.remove(&id);
                self.vectors.remove(&id);
                self.positions.remove(&id);
                if new_actor_slot {
                    let slot = self.actor_slots.remove(&actor);
                    debug_assert_eq!(
                        slot.map(|slot| slot as usize),
                        Some(self.actor_slots.len()),
                        "a new actor slot is the last one assigned"
                    );
                }
                match prior_clock_index {
                    Some(prior) => {
                        self.actor_clock_index.insert((actor, sequence), prior);
                    }
                    None => {
                        self.actor_clock_index.remove(&(actor, sequence));
                    }
                }
                match prior_actor_max {
                    Some(prior) => {
                        self.actor_max.insert(actor, prior);
                    }
                    None => {
                        self.actor_max.remove(&actor);
                    }
                }
                self.heads.remove(&id);
                self.heads.extend(removed_heads);
                for dependency in dependents_added {
                    if let Some(dependents) = self.accepted_dependents.get_mut(&dependency) {
                        dependents.remove(&id);
                        if dependents.is_empty() {
                            self.accepted_dependents.remove(&dependency);
                        }
                    }
                }
            }
            GraphUndo::PendingInsert {
                id,
                prior_pending_clock,
                prior_pending_bytes,
            } => {
                let Some(record) = self.pending.remove(&id) else {
                    debug_assert!(false, "an inserted pending record is still pending");
                    return;
                };
                self.pending_bytes = prior_pending_bytes;
                let clock = (record.body().actor_id, record.body().actor_sequence);
                match prior_pending_clock {
                    Some(prior) => {
                        self.pending_clock_index.insert(clock, prior);
                    }
                    None => {
                        self.pending_clock_index.remove(&clock);
                    }
                }
                if let Some(ids) = self.pending_by_actor_clock.get_mut(&clock) {
                    ids.remove(&id);
                    if ids.is_empty() {
                        self.pending_by_actor_clock.remove(&clock);
                    }
                }
                for dependency in &record.body().dependencies {
                    if let Some(waiters) = self.pending_dependents.get_mut(dependency) {
                        waiters.remove(&id);
                        if waiters.is_empty() {
                            self.pending_dependents.remove(dependency);
                        }
                    }
                }
            }
            GraphUndo::PendingRemove {
                record,
                prior_pending_clock,
            } => {
                let id = record.id();
                let clock = (record.body().actor_id, record.body().actor_sequence);
                self.pending_bytes = self
                    .pending_bytes
                    .saturating_add(record.canonical_bytes().len());
                match prior_pending_clock {
                    Some(prior) => {
                        self.pending_clock_index.insert(clock, prior);
                    }
                    None => {
                        self.pending_clock_index.remove(&clock);
                    }
                }
                self.pending_by_actor_clock
                    .entry(clock)
                    .or_default()
                    .insert(id);
                for dependency in &record.body().dependencies {
                    self.pending_dependents
                        .entry(*dependency)
                        .or_default()
                        .insert(id);
                }
                self.pending.insert(id, record);
            }
            GraphUndo::Full(whole) => {
                self.replace_state(*whole);
            }
        }
    }
}

/// Test support: the comparison of two graphs field by field, for the tests of this crate and, with
/// the `test-support` feature, of collab-runtime (which proves that a refused change leaves the
/// graph as it was).
#[cfg(any(test, feature = "test-support"))]
impl ChangeGraph {
    /// Whether two graphs hold the same state in every field (the journal slot is not state).
    pub fn debug_state_equal(&self, other: &Self) -> bool {
        self.state_difference(other).is_none()
    }

    /// The name of the first field in which the graphs differ, if any. The pattern names every field
    /// of the struct and has no `..`, so a new field breaks this build until it is compared.
    pub fn state_difference(&self, other: &Self) -> Option<&'static str> {
        let ChangeGraph {
            accepted,
            pending,
            pending_bytes,
            quarantined,
            semantic_quarantined,
            compacted_actor_clock_index,
            compacted_dependencies,
            compacted_change_ids,
            compacted_heads,
            actor_clock_index,
            pending_clock_index,
            actor_max,
            heads,
            pending_dependents,
            pending_by_actor_clock,
            promotion_candidates,
            accepted_dependents,
            actor_slots,
            positions,
            vectors,
            staging: _,
        } = self;
        // Records are immutable and named by a content hash, so the identities stand for them.
        if !accepted.keys().eq(other.accepted.keys()) {
            return Some("accepted");
        }
        if !pending.keys().eq(other.pending.keys()) {
            return Some("pending");
        }
        if *pending_bytes != other.pending_bytes {
            return Some("pending_bytes");
        }
        if *quarantined != other.quarantined {
            return Some("quarantined");
        }
        if *semantic_quarantined != other.semantic_quarantined {
            return Some("semantic_quarantined");
        }
        if *compacted_actor_clock_index != other.compacted_actor_clock_index {
            return Some("compacted_actor_clock_index");
        }
        if *compacted_dependencies != other.compacted_dependencies {
            return Some("compacted_dependencies");
        }
        if *compacted_change_ids != other.compacted_change_ids {
            return Some("compacted_change_ids");
        }
        if *compacted_heads != other.compacted_heads {
            return Some("compacted_heads");
        }
        if *actor_clock_index != other.actor_clock_index {
            return Some("actor_clock_index");
        }
        if *pending_clock_index != other.pending_clock_index {
            return Some("pending_clock_index");
        }
        if *actor_max != other.actor_max {
            return Some("actor_max");
        }
        if *heads != other.heads {
            return Some("heads");
        }
        if *pending_dependents != other.pending_dependents {
            return Some("pending_dependents");
        }
        if *pending_by_actor_clock != other.pending_by_actor_clock {
            return Some("pending_by_actor_clock");
        }
        if *promotion_candidates != other.promotion_candidates {
            return Some("promotion_candidates");
        }
        if *accepted_dependents != other.accepted_dependents {
            return Some("accepted_dependents");
        }
        if *actor_slots != other.actor_slots {
            return Some("actor_slots");
        }
        if *positions != other.positions {
            return Some("positions");
        }
        if !vectors.keys().eq(other.vectors.keys())
            || !vectors
                .iter()
                .all(|(id, vector)| other.vectors.get(id).is_some_and(|o| vector.same_as(o)))
        {
            return Some("vectors");
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use crate::instrumentation::{self, Counter};
    use crate::{
        ChangeBody, ChangeBodyInit, ChangeGraph, ChangeRecord, GraphSavepoint, IngestStatus,
        Operation,
    };
    use collab_types::{
        ActorId, ChangeId, ChangeMetadata, DocumentId, RuntimeConfig, ScopeId, TransactionId,
    };
    use std::collections::BTreeMap;

    /// Compares every field of two graphs one by one (the comparison lives next to the journal, and
    /// destructures the struct without `..` so that a new field breaks the build until it is
    /// compared).
    fn assert_same_state(actual: &ChangeGraph, expected: &ChangeGraph, context: &str) {
        if let Some(field) = actual.state_difference(expected) {
            panic!(
                "{context}: the field `{field}` differs\nactual:   {actual:#?}\nexpected: {expected:#?}"
            );
        }
    }

    fn actor(index: u8) -> ActorId {
        ActorId::from_bytes([index; 16])
    }

    fn tag_id(tag: u32) -> TransactionId {
        let mut bytes = [0u8; 16];
        bytes[..4].copy_from_slice(&tag.to_be_bytes());
        TransactionId::from_bytes(bytes)
    }

    /// One change of `actor_index` at `sequence`; the `tag` makes records at the same clock differ
    /// (an actor fork), and the dependencies are sorted and deduplicated.
    fn record(actor_index: u8, sequence: u64, dependencies: &[ChangeId], tag: u32) -> ChangeRecord {
        let mut dependencies = dependencies.to_vec();
        dependencies.sort();
        dependencies.dedup();
        ChangeRecord::from_body(
            ChangeBody::new(ChangeBodyInit {
                document_id: DocumentId::default(),
                scope_id: ScopeId::default(),
                actor_id: actor(actor_index),
                actor_sequence: sequence,
                dependencies,
                transaction_id: tag_id(tag),
                metadata: ChangeMetadata::default(),
                operations: vec![Operation::MergeBarrier],
            })
            .unwrap(),
        )
        .unwrap()
    }

    /// Deterministic xorshift64* generator.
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

        fn chance(&mut self, numerator: u64, denominator: u64) -> bool {
            self.next() % denominator < numerator
        }
    }

    /// The records of one seeded history, in an order that is not causal: a random DAG over two to
    /// eight actors, actor forks, records that omit their previous same-actor dependency, then
    /// shuffled, with duplicates added.
    fn corpus(seed: u64) -> Vec<ChangeRecord> {
        let mut rng = Rng::new(seed);
        let actors = 2 + rng.below(7);
        let total = 40 + rng.below(21);
        let mut next_sequence = vec![1u64; actors];
        let mut records: Vec<ChangeRecord> = Vec::new();
        // The first change created at each (actor index, sequence): the previous change of a chain
        // and the source of a fork.
        let mut at_clock: BTreeMap<(usize, u64), ChangeId> = BTreeMap::new();
        // Forks and omitted dependencies are rare, so that most changes are accepted; one seed in
        // five is hostile, so that the quarantine paths run often.
        let bad = if seed % 5 == 1 { 8 } else { 40 };
        for tag in 1..=total as u32 {
            let clock = if at_clock.is_empty() || !rng.chance(1, bad) {
                let who = rng.below(actors);
                let sequence = next_sequence[who];
                next_sequence[who] += 1;
                (who, sequence)
            } else {
                // A fork: a second change at a clock that an earlier change holds.
                *at_clock
                    .keys()
                    .nth(rng.below(at_clock.len()))
                    .expect("a clock exists")
            };
            let (who, sequence) = clock;
            let mut dependencies = Vec::new();
            // Rarely a change omits its previous same-actor dependency (it is quarantined).
            if sequence > 1 && !rng.chance(1, bad) {
                if let Some(previous) = at_clock.get(&(who, sequence - 1)) {
                    dependencies.push(*previous);
                }
            }
            // Up to three other changes of the recent past.
            for _ in 0..rng.below(4) {
                if !records.is_empty() {
                    let window = records.len().min(6);
                    dependencies.push(records[records.len() - 1 - rng.below(window)].id());
                }
            }
            let made = record((who + 1) as u8, sequence, &dependencies, tag);
            at_clock.entry(clock).or_insert_with(|| made.id());
            records.push(made);
        }
        // Delivery order: a full shuffle for one seed in three (almost everything waits for its
        // dependencies), else the creation order with local swaps (a mix of accepted, waiting, and
        // promoted changes). Then duplicates at random later positions.
        if seed.is_multiple_of(3) {
            for index in (1..records.len()).rev() {
                records.swap(index, rng.below(index + 1));
            }
        } else {
            for _ in 0..records.len() / 8 {
                let at = rng.below(records.len() - 1);
                let reach = (at + 1 + rng.below(3)).min(records.len() - 1);
                records.swap(at, reach);
            }
        }
        let mut delivery = records.clone();
        for _ in 0..records.len() / 8 {
            let copy = records[rng.below(records.len())].clone();
            let at = rng.below(delivery.len() + 1);
            delivery.insert(at, copy);
        }
        delivery
    }

    /// The limits of one seed: the default profile for half of the seeds, and for the others a small
    /// pending count, a small frontier (a late promotion can fail), a small dependency fan-out, and a
    /// small pending byte budget.
    fn config_for(seed: u64) -> RuntimeConfig {
        match seed % 8 {
            4 => RuntimeConfig {
                max_pending_changes: 4,
                ..RuntimeConfig::default()
            },
            5 => RuntimeConfig {
                max_frontier_heads: 4,
                ..RuntimeConfig::default()
            },
            6 => RuntimeConfig {
                max_dependency_fanout: 3,
                ..RuntimeConfig::default()
            },
            7 => RuntimeConfig {
                max_pending_bytes: 400,
                ..RuntimeConfig::default()
            },
            _ => RuntimeConfig::default(),
        }
    }

    #[derive(Default, Debug)]
    struct Tally {
        steps: usize,
        accepted: usize,
        promotions: usize,
        pending: usize,
        duplicates: usize,
        quarantined: usize,
        replacements: usize,
        errors: usize,
        full_copies: usize,
    }

    #[test]
    fn a_rollback_restores_every_field_and_a_release_equals_the_plain_ingest() {
        let mut tally = Tally::default();
        for seed in 0..40u64 {
            let config = config_for(seed);
            let delivery = corpus(seed);
            let mut graph = ChangeGraph::default();
            let compact_at = delivery.len() / 2;
            for (step, delivered) in delivery.into_iter().enumerate() {
                if seed % 5 == 4 && step == compact_at {
                    graph.compact_accepted_history();
                }
                let context = format!("seed {seed} step {step}");
                let before = graph.clone();

                // (a) any outcome, then a rollback: the graph is exactly what it was.
                let savepoint = graph.savepoint();
                assert!(graph.is_staging());
                let _ = graph.ingest_validated_record(delivered.clone(), &config);
                graph.rollback_to(savepoint);
                assert!(
                    !graph.is_staging(),
                    "{context}: staging ends with the last savepoint"
                );
                assert_same_state(&graph, &before, &context);

                // (b) the same ingest inside a savepoint that is released equals the plain ingest
                // on a clone, in outcome and in state.
                let mut reference = before.clone();
                let expected = reference.ingest_validated_record(delivered.clone(), &config);
                instrumentation::reset();
                let savepoint = graph.savepoint();
                let actual = graph.ingest_validated_record(delivered, &config);
                graph.release(savepoint);
                tally.full_copies += instrumentation::read(Counter::FullUndoCopies);
                assert!(!graph.is_staging());
                assert_eq!(
                    format!("{actual:?}"),
                    format!("{expected:?}"),
                    "{context}: the outcome"
                );
                assert_same_state(&graph, &reference, &context);

                tally.steps += 1;
                match &actual {
                    Ok(IngestStatus::Accepted {
                        promoted,
                        rebuild_required,
                    }) => {
                        tally.accepted += 1;
                        tally.promotions += promoted.len() - 1;
                        tally.replacements += usize::from(*rebuild_required);
                    }
                    Ok(IngestStatus::Pending) => tally.pending += 1,
                    Ok(IngestStatus::Duplicate) => tally.duplicates += 1,
                    Ok(IngestStatus::Quarantined { .. }) => tally.quarantined += 1,
                    Err(_) => tally.errors += 1,
                }
            }
        }
        println!("{tally:?}");
        assert!(tally.steps >= 2_000, "the corpus ran {} steps", tally.steps);
        // The corpus reaches every outcome and every rare path.
        assert!(tally.accepted > 0, "{tally:?}");
        assert!(tally.promotions > 0, "{tally:?}");
        assert!(tally.pending > 0, "{tally:?}");
        assert!(tally.duplicates > 0, "{tally:?}");
        assert!(tally.quarantined > 0, "{tally:?}");
        assert!(tally.replacements > 0, "{tally:?}");
        assert!(tally.errors > 0, "{tally:?}");
        assert!(tally.full_copies > 0, "{tally:?}");
    }

    /// Three independent changes of three actors, a chain over one of them, and one change that
    /// waits on a missing dependency.
    struct Fixture {
        a1: ChangeRecord,
        a2: ChangeRecord,
        b1: ChangeRecord,
        c1: ChangeRecord,
        waiting: ChangeRecord,
        config: RuntimeConfig,
    }

    fn fixture() -> Fixture {
        let a1 = record(1, 1, &[], 1);
        let a2 = record(1, 2, &[a1.id()], 2);
        let b1 = record(2, 1, &[a1.id()], 3);
        let c1 = record(3, 1, &[], 4);
        let missing = ChangeId::from_bytes([0x5a; 32]);
        let waiting = record(4, 1, &[missing], 5);
        Fixture {
            a1,
            a2,
            b1,
            c1,
            waiting,
            config: RuntimeConfig::default(),
        }
    }

    fn ingest(graph: &mut ChangeGraph, record: &ChangeRecord, config: &RuntimeConfig) {
        graph
            .ingest_validated_record(record.clone(), config)
            .unwrap();
    }

    #[test]
    fn nested_savepoints_roll_back_and_release_independently() {
        let Fixture {
            a1, b1, c1, config, ..
        } = fixture();
        let empty = ChangeGraph::default();

        // outer, ingest A, inner, ingest B, inner rollback, outer release: only A remains.
        let mut graph = ChangeGraph::default();
        let outer = graph.savepoint();
        ingest(&mut graph, &a1, &config);
        let inner = graph.savepoint();
        ingest(&mut graph, &c1, &config);
        graph.rollback_to(inner);
        assert!(graph.is_staging(), "the outer savepoint is still open");
        graph.release(outer);
        assert!(!graph.is_staging());
        let mut only_a = ChangeGraph::default();
        ingest(&mut only_a, &a1, &config);
        assert_same_state(&graph, &only_a, "inner rollback then outer release");

        // outer, ingest A, inner, ingest B, inner release, outer rollback: the graph is untouched.
        let mut graph = ChangeGraph::default();
        let outer = graph.savepoint();
        ingest(&mut graph, &a1, &config);
        let inner = graph.savepoint();
        ingest(&mut graph, &c1, &config);
        graph.release(inner);
        graph.rollback_to(outer);
        assert!(!graph.is_staging());
        assert_same_state(&graph, &empty, "inner release then outer rollback");

        // Three levels, with a dependent change that promotes a pending one at the innermost.
        let mut graph = ChangeGraph::default();
        let first = graph.savepoint();
        ingest(&mut graph, &b1, &config); // pending: depends on a1
        let after_pending = graph.clone();
        let second = graph.savepoint();
        ingest(&mut graph, &a1, &config); // accepted, promotes b1
        assert_eq!(graph.accepted().len(), 2);
        let third = graph.savepoint();
        ingest(&mut graph, &c1, &config);
        graph.rollback_to(third);
        graph.rollback_to(second);
        assert_same_state(&graph, &after_pending, "three levels");
        graph.release(first);
        assert_same_state(&graph, &after_pending, "released with the pending change");
        assert_eq!(graph.pending().len(), 1);
    }

    /// RM4.6 review fix X5: a rare closure that returns an error is one of the exits that the flag
    /// must survive (the flag was already reset on a normal return, so this holds before the fix).
    #[test]
    fn a_rare_closure_that_returns_err_leaves_the_journal_running_and_a_rollback_restores() {
        let Fixture { a1, a2, config, .. } = fixture();
        let mut graph = ChangeGraph::default();
        ingest(&mut graph, &a1, &config);
        let before = graph.clone();
        let savepoint = graph.savepoint();
        let result: Result<(), &str> = graph.rare(|graph| {
            ingest(graph, &a2, &config);
            Err("the body gave up")
        });
        assert_eq!(result, Err("the body gave up"));
        assert!(
            !graph.staging.0.as_ref().expect("staging is open").suspended,
            "the journal is running again after the rare call"
        );
        assert!(graph.journaling());
        graph.rollback_to(savepoint);
        assert!(!graph.is_staging());
        assert_same_state(&graph, &before, "rollback after an Err");
    }

    /// RM4.6 review fix X5: a rare mutator that was interrupted, as by a panic that unwound through
    /// it, leaves the journal suspended. The rollback of the savepoint must still restore the graph
    /// (the full copy is the journal entry) and must not trust the flag.
    #[test]
    fn a_rollback_after_an_interrupted_rare_mutation_restores_the_graph() {
        let Fixture { a1, a2, config, .. } = fixture();
        let mut graph = ChangeGraph::default();
        ingest(&mut graph, &a1, &config);
        let before = graph.clone();
        let savepoint = graph.savepoint();
        assert!(graph.begin_rare(), "this call owns the whole-graph copy");
        ingest(&mut graph, &a2, &config);
        assert_eq!(graph.accepted().len(), 2);
        // The body never returns: nothing resets the flag.
        assert!(graph.staging.0.as_ref().expect("staging is open").suspended);
        graph.rollback_to(savepoint);
        assert!(!graph.is_staging());
        assert_same_state(
            &graph,
            &before,
            "rollback after an interrupted rare mutation",
        );
        // The graph journals again under a fresh savepoint.
        let again = graph.savepoint();
        assert!(graph.journaling());
        ingest(&mut graph, &a2, &config);
        graph.rollback_to(again);
        assert_same_state(&graph, &before, "a later savepoint");
    }

    /// RM4.6 review fix X5: the scope of a rare mutation resumes the journal when it is dropped,
    /// whatever the exit; a scope that did not take the copy (nested under another) leaves the flag
    /// to its owner.
    #[test]
    fn a_rare_scope_resumes_the_journal_when_it_is_dropped_and_only_for_its_owner() {
        use super::RareScope;
        let Fixture { a1, config, .. } = fixture();
        let mut graph = ChangeGraph::default();
        ingest(&mut graph, &a1, &config);
        let savepoint = graph.savepoint();
        {
            let mut outer = RareScope::begin(&mut graph);
            assert!(outer.owner);
            assert!(!outer.journaling(), "the journal is suspended in the scope");
            {
                // A nested rare call takes no copy and does not own the flag.
                let inner = RareScope::begin(&mut outer);
                assert!(!inner.owner);
            }
            assert!(
                !outer.journaling(),
                "a nested scope leaves the journal to its owner"
            );
        }
        assert!(graph.journaling(), "the owner resumed the journal");
        graph.rollback_to(savepoint);
        assert!(!graph.is_staging());
        // Without a savepoint nothing is journaled and a scope owns nothing.
        let scope = RareScope::begin(&mut graph);
        assert!(!scope.owner);
    }

    #[test]
    fn rare_whole_graph_mutators_roll_back_and_take_one_full_copy_each() {
        let Fixture {
            a1,
            a2,
            b1,
            c1,
            waiting,
            config,
        } = fixture();
        let mut base = ChangeGraph::default();
        for change in [&a1, &a2, &b1, &c1, &waiting] {
            ingest(&mut base, change, &config);
        }
        assert_eq!(base.accepted().len(), 4);
        assert_eq!(base.pending().len(), 1);

        type Rare = (&'static str, Box<dyn Fn(&mut ChangeGraph)>);
        let rare: Vec<Rare> = vec![
            (
                "quarantine_semantic_failure",
                Box::new({
                    let root = a2.id();
                    move |graph| graph.quarantine_semantic_failure(root).unwrap()
                }),
            ),
            (
                "quarantine_change_branch",
                Box::new({
                    let root = a1.id();
                    move |graph| graph.quarantine_change_branch(root).unwrap()
                }),
            ),
            (
                "compact_accepted_history",
                Box::new(|graph| {
                    graph.compact_accepted_history();
                }),
            ),
        ];
        for (name, mutate) in rare {
            let mut graph = base.clone();
            let before = graph.clone();
            instrumentation::reset();
            let savepoint = graph.savepoint();
            mutate(&mut graph);
            assert_eq!(
                instrumentation::read(Counter::FullUndoCopies),
                1,
                "{name}: one full copy for one rare call, nested calls included"
            );
            graph.rollback_to(savepoint);
            assert_same_state(&graph, &before, name);
        }

        // The plain accept and pending paths take none.
        let mut graph = ChangeGraph::default();
        instrumentation::reset();
        let savepoint = graph.savepoint();
        ingest(&mut graph, &a1, &config);
        ingest(&mut graph, &a2, &config);
        ingest(&mut graph, &waiting, &config);
        ingest(&mut graph, &a2, &config); // a duplicate
        assert_eq!(instrumentation::read(Counter::FullUndoCopies), 0);
        assert_eq!(instrumentation::read(Counter::GraphClones), 0);
        graph.rollback_to(savepoint);
        assert_same_state(&graph, &ChangeGraph::default(), "plain paths");

        // A ready record over a non-empty pending set promotes the chain on the journal: no copy.
        let mut graph = ChangeGraph::default();
        ingest(&mut graph, &b1, &config);
        let before = graph.clone();
        instrumentation::reset();
        let savepoint = graph.savepoint();
        ingest(&mut graph, &a1, &config);
        assert_eq!(graph.accepted().len(), 2);
        assert_eq!(instrumentation::read(Counter::FullUndoCopies), 0);
        assert_eq!(instrumentation::read(Counter::GraphClones), 0);
        graph.rollback_to(savepoint);
        assert_same_state(&graph, &before, "promotion");

        // A lower fork replacing an accepted winner is one rare call (the conflict block).
        let mut forks = [record(7, 1, &[], 70), record(7, 1, &[], 71)];
        forks.sort_by_key(ChangeRecord::id);
        let [lower, higher] = forks;
        let mut graph = ChangeGraph::default();
        ingest(&mut graph, &higher, &config);
        let before = graph.clone();
        instrumentation::reset();
        let savepoint = graph.savepoint();
        let status = graph
            .ingest_validated_record(lower.clone(), &config)
            .unwrap();
        assert!(matches!(
            status,
            IngestStatus::Accepted {
                rebuild_required: true,
                ..
            }
        ));
        assert_eq!(instrumentation::read(Counter::FullUndoCopies), 1);
        graph.rollback_to(savepoint);
        assert_same_state(&graph, &before, "fork replacement");
        // The fork loser is a rare call too.
        let mut graph = ChangeGraph::default();
        ingest(&mut graph, &lower, &config);
        let before = graph.clone();
        instrumentation::reset();
        let savepoint = graph.savepoint();
        let status = graph
            .ingest_validated_record(higher.clone(), &config)
            .unwrap();
        assert!(matches!(status, IngestStatus::Quarantined { .. }));
        assert_eq!(instrumentation::read(Counter::FullUndoCopies), 1);
        graph.rollback_to(savepoint);
        assert_same_state(&graph, &before, "fork loser");

        // A fork against a compacted clock is quarantined without a replacement (one rare call).
        let mut graph = ChangeGraph::default();
        ingest(&mut graph, &a1, &config);
        graph.compact_accepted_history();
        let rival = record(1, 1, &[], 99);
        let before = graph.clone();
        instrumentation::reset();
        let savepoint = graph.savepoint();
        let status = graph.ingest_validated_record(rival, &config).unwrap();
        assert!(matches!(status, IngestStatus::Quarantined { .. }));
        assert_eq!(instrumentation::read(Counter::FullUndoCopies), 1);
        graph.rollback_to(savepoint);
        assert_same_state(&graph, &before, "fork against a compacted clock");
    }

    #[test]
    fn a_clone_taken_while_staging_has_no_journal() {
        let Fixture { a1, c1, config, .. } = fixture();
        let mut graph = ChangeGraph::default();
        let savepoint = graph.savepoint();
        ingest(&mut graph, &a1, &config);
        let copy = graph.clone();
        assert!(!copy.is_staging(), "a clone never carries a journal");
        assert!(graph.is_staging());
        // Rolling back the original does not affect the clone, and the clone is an ordinary graph
        // that stages on its own.
        graph.rollback_to(savepoint);
        assert!(graph.accepted().is_empty());
        assert_eq!(copy.accepted().len(), 1);
        let mut staged_copy = copy.clone();
        let inner = staged_copy.savepoint();
        ingest(&mut staged_copy, &c1, &config);
        staged_copy.rollback_to(inner);
        assert_same_state(&staged_copy, &copy, "the clone stages independently");
    }

    #[test]
    fn a_graph_as_of_a_savepoint_is_the_graph_before_it_and_leaves_the_journal_intact() {
        let Fixture {
            a1,
            a2,
            b1,
            c1,
            waiting,
            config,
        } = fixture();
        let mut graph = ChangeGraph::default();
        ingest(&mut graph, &a1, &config);
        ingest(&mut graph, &waiting, &config);
        let at_outer = graph.clone();
        let outer: GraphSavepoint = graph.savepoint();
        ingest(&mut graph, &a2, &config);
        ingest(&mut graph, &b1, &config);
        let at_inner = graph.clone();
        let inner = graph.savepoint();
        // A rare mutation inside the scope: the journal holds a whole-graph copy.
        graph.quarantine_semantic_failure(a2.id()).unwrap();
        ingest(&mut graph, &c1, &config);
        let live = graph.clone();

        assert_same_state(
            &graph.clone_as_of(inner),
            &at_inner,
            "as of the inner savepoint",
        );
        assert_same_state(
            &graph.clone_as_of(outer),
            &at_outer,
            "as of the outer savepoint",
        );
        assert_same_state(&graph, &live, "reading the past does not change the graph");
        assert!(graph.is_staging());
        graph.rollback_to(inner);
        assert_same_state(
            &graph,
            &at_inner,
            "the journal still rolls back after the read",
        );
        graph.rollback_to(outer);
        assert_same_state(&graph, &at_outer, "and again");
        assert!(!graph.is_staging());

        // A graph that is not staging is its own past.
        let plain = ChangeGraph::default();
        let marker = ChangeGraph::default().savepoint();
        assert_same_state(&plain.clone_as_of(marker), &plain, "no journal");
    }

    #[test]
    fn the_state_comparison_sees_a_difference_in_every_kind_of_field() {
        let Fixture {
            a1,
            b1,
            waiting,
            config,
            ..
        } = fixture();
        let mut base = ChangeGraph::default();
        ingest(&mut base, &a1, &config);
        let mut tests: Vec<(&str, ChangeGraph)> = Vec::new();

        let mut accepted = base.clone();
        ingest(&mut accepted, &b1, &config);
        tests.push(("accepted change", accepted));

        let mut pending = base.clone();
        ingest(&mut pending, &waiting, &config);
        tests.push(("pending change", pending));

        let mut quarantined = base.clone();
        quarantined.quarantine_change_branch(a1.id()).unwrap();
        tests.push(("quarantine", quarantined));

        let mut compacted = base.clone();
        compacted.compact_accepted_history();
        tests.push(("compaction", compacted));

        for (name, other) in tests {
            assert!(!base.debug_state_equal(&other), "{name} must differ");
            assert!(!other.debug_state_equal(&base), "{name} must differ");
            assert!(other.debug_state_equal(&other.clone()));
        }
        assert!(base.debug_state_equal(&base.clone()));
    }
}
