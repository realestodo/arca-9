//! Seeded differential corpus for happens-before (RM4.2 item 5, CO4).
//!
//! Replicas author changes on their own accepted state and deliver each other's changes
//! in seeded random orders, so the corpus contains linear chains, many actors, merges,
//! merge barriers (changes that depend on several heads), compacted prefixes, forks that
//! arrive in opposite orders at different replicas, and actors first seen through a
//! dependency. Every pair of change identities is answered by `ChangeGraph::happens_before`
//! and checked against a breadth-first search over the public dependency sets. A failure
//! reports the family and the seed, which reproduce the history exactly.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use collab_history::{ChangeBody, ChangeBodyInit, ChangeGraph, ChangeRecord};
use collab_types::{
    ActorId, ChangeId, ChangeMetadata, CollabError, DocumentId, Operation, RuntimeConfig, ScopeId,
    TransactionId,
};

/// Admission message for a remote change whose dependencies omit the identity that the
/// replica already accepted at the same actor clock (HL `validate_known_previous_actor_dependency`).
/// Such a change depends on a branch that the replica does not hold as canonical, so the
/// corpus counts it as rejected and continues: it is not part of any replica's graph.
const PREVIOUS_IDENTITY_REJECTION: &str = "actor change must depend on the previous actor sequence";

/// Delivers one remote change. The only admission error the corpus accepts is the
/// previous-identity rejection; every other error fails the test.
fn deliver(
    graph: &mut ChangeGraph,
    record: &ChangeRecord,
    config: &RuntimeConfig,
    rejected: &mut usize,
) {
    match graph.ingest_validated_record(record.clone(), config) {
        Ok(_) => {}
        Err(CollabError::Structural(message)) if message == PREVIOUS_IDENTITY_REJECTION => {
            *rejected += 1;
        }
        Err(error) => panic!("unexpected admission error: {error:?}"),
    }
}

/// Deterministic generator (xorshift64*). The seed fixes every choice.
struct Seeded(u64);

impl Seeded {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_f491_4f6c_dd1d)
    }

    fn below(&mut self, bound: usize) -> usize {
        (self.next() % bound as u64) as usize
    }

    fn percent(&mut self, chance: u64) -> bool {
        self.next() % 100 < chance
    }
}

#[derive(Clone, Copy)]
struct Family {
    name: &'static str,
    replicas: usize,
    steps: usize,
    /// Percent of steps that deliver a remote change instead of authoring one.
    deliver: u64,
    /// Percent of authored changes that also produce a fork at the same actor clock.
    fork: u64,
    /// Percent of steps that compact the replica's accepted history.
    compact: u64,
}

const FAMILIES: [Family; 6] = [
    Family {
        name: "linear-chain",
        replicas: 1,
        steps: 24,
        deliver: 0,
        fork: 0,
        compact: 0,
    },
    Family {
        name: "many-actors",
        replicas: 8,
        steps: 28,
        deliver: 40,
        fork: 0,
        compact: 0,
    },
    Family {
        name: "merges",
        replicas: 3,
        steps: 24,
        deliver: 55,
        fork: 0,
        compact: 0,
    },
    Family {
        name: "compacted-prefixes",
        replicas: 3,
        steps: 24,
        deliver: 40,
        fork: 0,
        compact: 18,
    },
    Family {
        name: "forks-opposite-arrival",
        replicas: 3,
        steps: 24,
        deliver: 45,
        fork: 30,
        compact: 0,
    },
    Family {
        name: "sparse-barriers",
        replicas: 6,
        steps: 26,
        deliver: 15,
        fork: 6,
        compact: 5,
    },
];

const SEEDS_PER_FAMILY: u64 = 340;

fn actor_for(index: usize) -> ActorId {
    let mut bytes = [0u8; 16];
    bytes[0] = 0xa0;
    bytes[15] = index as u8 + 1;
    ActorId::from_bytes(bytes)
}

fn change(actor: ActorId, sequence: u64, dependencies: Vec<ChangeId>, nonce: u64) -> ChangeRecord {
    let mut transaction = [0u8; 16];
    transaction[..8].copy_from_slice(&nonce.to_le_bytes());
    ChangeRecord::from_body(
        ChangeBody::new(ChangeBodyInit {
            document_id: DocumentId::default(),
            scope_id: ScopeId::default(),
            actor_id: actor,
            actor_sequence: sequence,
            dependencies,
            transaction_id: TransactionId::from_bytes(transaction),
            metadata: ChangeMetadata::default(),
            operations: vec![Operation::MergeBarrier],
        })
        .unwrap(),
    )
    .unwrap()
}

/// Breadth-first search over the public dependency sets: the independent reference.
fn reference_happens_before(graph: &ChangeGraph, ancestor: ChangeId, descendant: ChangeId) -> bool {
    if ancestor == descendant {
        return false;
    }
    let mut queue = VecDeque::from([descendant]);
    let mut seen = BTreeSet::new();
    while let Some(id) = queue.pop_front() {
        for dependency in graph.direct_dependencies(id) {
            if *dependency == ancestor {
                return true;
            }
            if seen.insert(*dependency) {
                queue.push_back(*dependency);
            }
        }
    }
    false
}

/// Runs one seeded history and checks every replica's graph. Returns the number of
/// pairs answered, how many of them were `true`, the previous-identity rejections, and the
/// number of distinct actors that authored a change.
fn run_seed(family: Family, seed: u64) -> (usize, usize, usize, usize) {
    run_seed_with_stride(family, seed, 1)
}

/// `run_seed` that checks only every `stride`-th replica. The wide families use a stride so
/// that the breadth-first reference stays within the test budget.
fn run_seed_with_stride(family: Family, seed: u64, stride: usize) -> (usize, usize, usize, usize) {
    let mut rng = Seeded(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
    let config = RuntimeConfig::default();
    let actors: Vec<ActorId> = (0..family.replicas).map(actor_for).collect();
    let mut graphs: Vec<ChangeGraph> = (0..family.replicas)
        .map(|_| ChangeGraph::default())
        .collect();
    let mut authored: Vec<ChangeRecord> = Vec::new();
    let mut delivered: Vec<BTreeSet<usize>> = vec![BTreeSet::new(); family.replicas];
    let mut next_sequence = vec![1u64; family.replicas];
    let mut nonce = seed << 16;
    let mut rejected = 0usize;

    for _ in 0..family.steps {
        let replica = rng.below(family.replicas);
        nonce += 1;
        if rng.percent(family.compact) {
            graphs[replica].compact_accepted_history();
        }
        let remote: Vec<usize> = (0..authored.len())
            .filter(|index| !delivered[replica].contains(index))
            .collect();
        if !remote.is_empty() && rng.percent(family.deliver) {
            let pick = remote[rng.below(remote.len())];
            deliver(
                &mut graphs[replica],
                &authored[pick],
                &config,
                &mut rejected,
            );
            delivered[replica].insert(pick);
        } else {
            let dependencies = graphs[replica].canonical_dependencies_for_actor(actors[replica]);
            let sequence = next_sequence[replica];
            next_sequence[replica] += 1;
            let record = change(actors[replica], sequence, dependencies.clone(), nonce);
            graphs[replica]
                .ingest_local_record(record.clone(), &config)
                .unwrap();
            authored.push(record);
            delivered[replica].insert(authored.len() - 1);
            if rng.percent(family.fork) {
                nonce += 1;
                authored.push(change(actors[replica], sequence, dependencies, nonce));
            }
        }
    }

    // Every replica eventually receives every change, in its own seeded order.
    for replica in 0..family.replicas {
        let mut order: Vec<usize> = (0..authored.len())
            .filter(|index| !delivered[replica].contains(index))
            .collect();
        for i in (1..order.len()).rev() {
            order.swap(i, rng.below(i + 1));
        }
        for index in order {
            deliver(
                &mut graphs[replica],
                &authored[index],
                &config,
                &mut rejected,
            );
            delivered[replica].insert(index);
        }
    }

    let ids: Vec<ChangeId> = authored.iter().map(ChangeRecord::id).collect();
    let authoring_actors = authored
        .iter()
        .map(|record| record.body().actor_id())
        .collect::<BTreeSet<_>>()
        .len();
    let (mut pairs, mut positives) = (0usize, 0usize);
    for (replica, graph) in graphs.iter().enumerate() {
        if replica % stride != 0 {
            continue;
        }
        for &ancestor in &ids {
            for &descendant in &ids {
                let expected = reference_happens_before(graph, ancestor, descendant);
                let actual = graph.happens_before(ancestor, descendant);
                assert_eq!(
                    actual, expected,
                    "family {} seed {seed} replica {replica}: happens_before({ancestor:?}, {descendant:?})",
                    family.name
                );
                pairs += 1;
                positives += usize::from(expected);
            }
        }
    }
    (pairs, positives, rejected, authoring_actors)
}

/// Failure detected (RM4.2 item 5): a version vector answers a pair differently from the
/// dependency search, for any family: after a merge, a merge barrier, a compaction, a
/// fork arriving in either order, a pending change, or an actor first seen through a
/// dependency. The test prints the family and the seed of the first mismatch.
#[test]
fn version_vectors_match_breadth_first_search_on_seeded_corpus() {
    let mut graphs = 0usize;
    let mut pairs = 0usize;
    let mut positives = 0usize;
    let mut rejected = 0usize;
    for family in FAMILIES {
        for seed in 1..=SEEDS_PER_FAMILY {
            let (answered, true_answers, refused, _) = run_seed(family, seed);
            graphs += 1;
            pairs += answered;
            positives += true_answers;
            rejected += refused;
        }
    }
    assert_eq!(graphs, FAMILIES.len() * SEEDS_PER_FAMILY as usize);
    assert!(
        positives * 10 > pairs && positives < pairs,
        "the corpus must mix true and false answers: {positives} of {pairs} are true"
    );
    println!(
        "causal corpus: {graphs} replica graphs, {pairs} pairs, {positives} true, {rejected} previous-identity rejections"
    );
}

/// Wide shapes (RM4.2 item 6): (replicas, steps), from the reviewer's probe. Replica counts
/// run from 9 to 72, so trie depth above one leaf (more than 8 actors) is exercised.
const WIDE_SHAPES: [(usize, usize); 6] =
    [(9, 40), (10, 50), (17, 60), (40, 90), (65, 110), (72, 120)];

/// Failure detected (RM4.2 item 6): the vectors answer a pair differently from the search for
/// a history with more than 8 authoring actors, where the trie has more than one level and
/// merges combine subtrees. The test asserts that each wide run authored more than 8 actors.
#[test]
fn version_vectors_match_breadth_first_search_with_more_than_eight_actors() {
    let (mut graphs, mut pairs, mut positives) = (0usize, 0usize, 0usize);
    let mut widest = 0usize;
    for &(replicas, steps) in &WIDE_SHAPES {
        // Random replica choice can leave a replica silent, so the shape must author more than
        // 8 actors in at least one of its runs. The no-delivery set makes every replica author.
        let mut shape_widest = 0usize;
        for seed in 1..=3u64 {
            for &(deliver, fork, compact) in &[
                (0u64, 0u64, 0u64),
                (40, 0, 0),
                (45, 20, 0),
                (40, 0, 15),
                (30, 10, 8),
            ] {
                let family = Family {
                    name: "wide-actors",
                    replicas,
                    steps,
                    deliver,
                    fork,
                    compact,
                };
                let stride = if replicas > 12 { 9 } else { 1 };
                let (answered, true_answers, _, authoring) =
                    run_seed_with_stride(family, seed, stride);
                shape_widest = shape_widest.max(authoring);
                graphs += 1;
                pairs += answered;
                positives += true_answers;
            }
        }
        assert!(
            shape_widest > 8,
            "the {replicas}-replica shape authored at most {shape_widest} actors in any run"
        );
        widest = widest.max(shape_widest);
    }
    assert!(
        positives > 0 && positives < pairs,
        "{positives} of {pairs} are true"
    );
    println!(
        "wide-actor corpus: {graphs} runs, replica counts 9 to 72, widest authoring set {widest} actors, {pairs} pairs, {positives} true"
    );
}

/// Constructor family (RM4.2 item 6): a graph rebuilt from the exact clock and dependency sets
/// of a source history (the whole prefix becomes compacted coverage), then extended with
/// tail changes that are ingested as authored. Returns the pairs answered and the true answers.
fn run_constructor_seed(seed: u64) -> (usize, usize) {
    let config = RuntimeConfig::default();
    let replicas = 20 + (seed as usize % 25);
    let mut rng = Seeded(seed.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1);
    let actors: Vec<ActorId> = (0..replicas).map(actor_for).collect();
    let mut source = ChangeGraph::default();
    let mut sequences = vec![1u64; replicas];
    let mut ids = Vec::new();
    for step in 0..120usize {
        let replica = rng.below(replicas);
        let mut dependencies = source.canonical_dependencies_for_actor(actors[replica]);
        if rng.percent(40) && dependencies.len() > 2 {
            dependencies.truncate(2 + rng.below(dependencies.len() - 1));
            if let Some(previous) = source.previous_change_for_actor(actors[replica]) {
                if !dependencies.contains(&previous) {
                    dependencies.push(previous);
                }
            }
            dependencies.sort();
            dependencies.dedup();
        }
        let record = change(
            actors[replica],
            sequences[replica],
            dependencies,
            (seed << 20) + step as u64,
        );
        sequences[replica] += 1;
        ids.push(record.id());
        source.ingest_local_record(record, &config).unwrap();
    }
    let version = source.version();
    let clock: BTreeMap<(ActorId, u64), ChangeId> = source.actor_clock_index();
    let dependency_sets: BTreeMap<ChangeId, BTreeSet<ChangeId>> = clock
        .values()
        .map(|id| (*id, source.direct_dependencies(*id).copied().collect()))
        .collect();
    let mut constructed = ChangeGraph::from_snapshot_coverage_with_dependencies(
        version,
        clock,
        dependency_sets,
        std::iter::empty(),
    )
    .unwrap();
    let mut pairs = 0usize;
    let mut positives = 0usize;
    for &ancestor in &ids {
        for &descendant in &ids {
            let expected = reference_happens_before(&source, ancestor, descendant);
            assert_eq!(
                constructed.happens_before(ancestor, descendant),
                expected,
                "seed {seed}: constructed graph differs from the source search for ({ancestor:?}, {descendant:?})"
            );
            pairs += 1;
            positives += usize::from(expected);
        }
    }
    let mut tail = Vec::new();
    for step in 0..30usize {
        let replica = rng.below(replicas);
        let dependencies = constructed.canonical_dependencies_for_actor(actors[replica]);
        let record = change(
            actors[replica],
            sequences[replica],
            dependencies,
            (seed << 24) + step as u64 + 7,
        );
        sequences[replica] += 1;
        tail.push(record.id());
        constructed.ingest_local_record(record, &config).unwrap();
    }
    let all: Vec<ChangeId> = ids.iter().chain(tail.iter()).copied().collect();
    for &ancestor in &all {
        for &descendant in &all {
            let expected = reference_happens_before(&constructed, ancestor, descendant);
            assert_eq!(
                constructed.happens_before(ancestor, descendant),
                expected,
                "seed {seed}: tail on the constructed graph differs for ({ancestor:?}, {descendant:?})"
            );
            pairs += 1;
            positives += usize::from(expected);
        }
    }
    (pairs, positives)
}

/// Failure detected (RM4.2 item 6): the constructor path answers a pair differently from the
/// search, either on the rebuilt compacted prefix or after an ingested tail. The replica
/// counts run from 20 to 44 actors across the seeds.
#[test]
fn constructor_family_matches_breadth_first_search_with_ingested_tails() {
    let (mut pairs, mut positives) = (0usize, 0usize);
    for seed in 1..=30u64 {
        let (answered, true_answers) = run_constructor_seed(seed);
        pairs += answered;
        positives += true_answers;
    }
    assert!(
        positives > 0 && positives < pairs,
        "{positives} of {pairs} are true"
    );
    println!(
        "constructor corpus: 30 rebuilt prefixes over 20 to 44 actors with ingested tails, {pairs} pairs, {positives} true"
    );
}
