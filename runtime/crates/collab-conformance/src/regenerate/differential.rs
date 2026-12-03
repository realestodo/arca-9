//! The seeded RText differential (RM4.7 T3b, section 4).
//!
//! `rtext-differential-v1.json` holds 120 histories of one root text. Each history is authored by 3 to
//! 5 actors, each with its own `DocumentRuntime`: every operation is authored against that actor's own
//! replica view, and views are brought together only at seeded points, a full synchronization that
//! opens an epoch and a pairwise exchange of what one actor has seen, so operations are concurrent
//! inside an epoch and partly concurrent between exchanges. At the end every change is delivered to one
//! observer replica in a seeded shuffled order, and the observer's snapshot blob and the text
//! projections that the Rust reference gives for it are what the file stores. The oracle
//! (tools/oracle) rebuilds each text from the blob alone and compares.
//!
//! The generator is deterministic: xorshift64* seeded with the history index plus `SEED_BASE`, ordered
//! maps only, no clock and no thread. It records, for every change, the set of changes its author had
//! seen when it was authored (the generator's own record, neither the oracle's nor the Rust causal
//! code's), and the regenerator measures, from the final canonical text state of each history, how
//! many histories hold the shapes of SPEC-005 section 8.2 that no hand-written golden covers
//! (see `slot_coverage`).
//!
//! The file holds a second family since the RM4.7 review fix (X2): `distinct_actor_family`, 80
//! histories of 8 to 10 operations in which every operation is authored by its own actor, with a random
//! causal view (a random down-set of the earlier operations), and every origin is honest in the view of
//! its author, because each operation is one typed insert at a gap of the text that the author sees.
//! The family exists for the shapes that the first one cannot produce: right siblings of one slot
//! whose order by SPEC-005 section 8.2 differs from their order by ascending AtomId, which is what an
//! AtomId-ranked order gets wrong (the history H1 of the review is such a shape). The regenerator
//! counts the histories that hold such a slot from the final Rust state and refuses a file in which
//! fewer than 30 of the 80 do; the oracle counts them again in its own model (`tools/oracle`).

use std::collections::{BTreeMap, BTreeSet};

use collab_runtime::DocumentRuntime;
use collab_text::{decode_canonical_text, Side};
use collab_types::{
    ActorId, AnchorAssociation, AtomId, AtomRef, CanonicalValue, Command, CreatedIdentity,
    DocumentId, MarkBoundaryMode, OperationId, ScopeId, TextAnchor, TextId, TransactionMetadata,
};
use serde_json::Value;

use super::histories;

/// The seed of history `index` is `SEED_BASE + index` (recorded in the file). It stays below 2^53 so
/// that every reader parses it exactly.
pub const SEED_BASE: u64 = 0x0001_9E37_79B9_7F4A;
pub const HISTORIES: usize = 120;

/// The generator parameters. A change here changes the file; the final values are recorded in the
/// file and in the brief.
#[derive(Clone, Copy, Debug)]
pub struct Params {
    /// Actors per history, inclusive.
    pub actors: (u64, u64),
    /// Text operations per actor, inclusive (the two marks of a history are among them).
    pub ops_per_actor: (u64, u64),
    /// Characters of the initial text, inclusive (the text may start empty).
    pub initial: (u64, u64),
    /// After an operation: the probability (per mille) of a full synchronization (a new epoch).
    pub epoch_per_mille: u64,
    /// After an operation: the probability (per mille) of a pairwise exchange of views.
    pub pair_per_mille: u64,
    /// Of the pairwise exchanges: the share (per mille) that move changes in one direction only.
    pub one_way_per_mille: u64,
    /// An operation is a deletion, if the view holds text (per mille).
    pub delete_per_mille: u64,
    /// An insertion lands right after an insertion that the actor has seen in this epoch (per mille).
    pub tail_per_mille: u64,
    /// An insertion lands at the gap that the epoch chose (per mille).
    pub hot_per_mille: u64,
    /// A deletion covers the gap that the epoch chose (per mille).
    pub delete_covers_hot_per_mille: u64,
    /// An insertion is one scalar (per mille); otherwise 2 to `multi_scalar_max` scalars.
    pub single_scalar_per_mille: u64,
    pub multi_scalar_max: u64,
    /// Marks per history (core.color, from random actors at random operations).
    pub marks: usize,
    /// Outputs of the generator discarded after seeding.
    pub warmup: usize,
}

/// The parameters of the file.
pub const PARAMS: Params = Params {
    actors: (3, 5),
    ops_per_actor: (6, 12),
    initial: (0, 10),
    epoch_per_mille: 25,
    pair_per_mille: 330,
    one_way_per_mille: 800,
    delete_per_mille: 180,
    tail_per_mille: 550,
    hot_per_mille: 700,
    delete_covers_hot_per_mille: 500,
    single_scalar_per_mille: 400,
    multi_scalar_max: 6,
    marks: 2,
    warmup: 16,
};

const DOCUMENT: [u8; 16] = [0xd1; 16];
const SCOPE: [u8; 16] = [0xd2; 16];
const OBSERVER: [u8; 16] = [0xee; 16];

/// xorshift64* (Vigna 2016): `x ^= x >> 12; x ^= x << 25; x ^= x >> 27; x * 0x2545F4914F6CDD1D`.
struct Rng(u64);

impl Rng {
    fn new(seed: u64, warmup: usize) -> Self {
        let mut rng = Rng(seed);
        for _ in 0..warmup {
            rng.next();
        }
        rng
    }

    fn next(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    /// A value in `0..bound` (the high bits, which are the better ones of xorshift64*).
    fn below(&mut self, bound: u64) -> u64 {
        (self.next() >> 11) % bound
    }

    fn between(&mut self, low: u64, high: u64) -> u64 {
        low + self.below(high - low + 1)
    }

    fn per_mille(&mut self, probability: u64) -> bool {
        self.below(1000) < probability
    }
}

/// A character of a generated insertion: mostly ASCII, with a two-byte, a three-byte, and two
/// four-byte (non-BMP) scalars, so UTF-8 and UTF-16 positions differ from scalar positions.
fn scalar(rng: &mut Rng) -> char {
    const SPECIAL: [char; 5] = ['\u{e9}', '\u{3bb}', '\u{20ac}', '\u{1F600}', '\u{1F30D}'];
    if rng.per_mille(150) {
        SPECIAL[rng.below(SPECIAL.len() as u64) as usize]
    } else {
        (b'a' + rng.below(26) as u8) as char
    }
}

fn phrase(rng: &mut Rng, length: u64) -> String {
    (0..length).map(|_| scalar(rng)).collect()
}

/// One authored change: the generator's record of who authored it and what the author had seen.
struct Authored {
    actor: usize,
    sequence: u64,
    bytes: Vec<u8>,
    seen: BTreeSet<usize>,
    batch: usize,
}

/// A recorded insertion, for the tail anchors of an epoch.
struct Tail {
    change: usize,
    anchor: TextAnchor,
}

/// What a generated history shows about itself.
#[derive(Clone, Debug, Default)]
pub struct Stats {
    pub changes: usize,
    pub inserts: usize,
    pub deletes: usize,
    pub marks: usize,
    pub actors: usize,
    /// Inserts whose gap (left origin) another actor also inserts into inside the same epoch.
    pub shared_gap_inserts: usize,
    /// Inserts that split a run of another actor (the origins are two neighbours of one such run).
    pub split_inserts: usize,
    /// A slot holds right-side siblings whose right origins differ (SPEC-005 section 8.2).
    pub different_right_origins: bool,
    /// The most heads at one slot that are pairwise concurrent.
    pub concurrent_heads: usize,
}

/// One generated history.
pub struct Generated {
    pub seed: u64,
    pub observer: DocumentRuntime,
    pub text_id: TextId,
    pub stats: Stats,
}

fn runtime_for(actor: [u8; 16]) -> DocumentRuntime {
    DocumentRuntime::new(
        DocumentId::from_bytes(DOCUMENT),
        ScopeId::from_bytes(SCOPE),
        ActorId::from_bytes(actor),
    )
}

fn visible_len(runtime: &DocumentRuntime, text_id: TextId) -> usize {
    runtime.visible_text(text_id).chars().count()
}

/// The actor's view takes the changes of `seen` that it lacks, in authoring order (which is a causal
/// order, because an author applies only what it has seen).
fn deliver(
    replicas: &mut [DocumentRuntime],
    seen: &mut [BTreeSet<usize>],
    authored: &[Authored],
    to: usize,
    from_seen: &BTreeSet<usize>,
    case: &str,
) -> Result<(), String> {
    let missing: Vec<usize> = from_seen.difference(&seen[to]).copied().collect();
    for index in missing {
        let applied = replicas[to]
            .apply_change(&authored[index].bytes)
            .map_err(|error| format!("{case}: actor {to} applies change {index}: {error:?}"))?;
        if applied.accepted_changes != 1 || applied.pending_changes != 0 {
            return Err(format!(
                "{case}: a causal delivery of change {index} to actor {to} accepted {} and left {} pending",
                applied.accepted_changes, applied.pending_changes
            ));
        }
        seen[to].insert(index);
    }
    Ok(())
}

/// The history of `seed` (see the module description).
pub fn generate_seed(seed: u64) -> Result<Generated, String> {
    generate_with(seed, &PARAMS)
}

/// The history of `seed` under the parameters `p`.
pub fn generate_with(seed: u64, p: &Params) -> Result<Generated, String> {
    let case = format!("rtext-differential seed {seed}");
    let mut rng = Rng::new(seed, p.warmup);
    let actor_count = rng.between(p.actors.0, p.actors.1) as usize;
    let mut actor_ids: Vec<[u8; 16]> = Vec::new();
    while actor_ids.len() < actor_count {
        let id = [rng.between(1, 250) as u8; 16];
        // The observer authors nothing and appears in no clock, so no author may share its identity.
        if id != OBSERVER && !actor_ids.contains(&id) {
            actor_ids.push(id);
        }
    }
    let mut replicas: Vec<DocumentRuntime> = actor_ids.iter().map(|id| runtime_for(*id)).collect();
    let mut seen: Vec<BTreeSet<usize>> = vec![BTreeSet::new(); actor_count];
    let mut authored: Vec<Authored> = Vec::new();
    let mut next_sequence = vec![1u64; actor_count];

    // Actor 0 creates the root text and writes the initial text; everyone applies it.
    let creator = OperationId::new(ActorId::from_bytes(actor_ids[0]), 1, 0)
        .map_err(|error| format!("{case}: {error:?}"))?;
    let text_id = collab_history::root_text_id_for_create(creator)
        .map_err(|error| format!("{case}: {error:?}"))?;
    let initial_length = rng.between(p.initial.0, p.initial.1);
    let mut first = vec![Command::CreateRootText];
    if initial_length > 0 {
        first.push(Command::InsertText {
            text_id,
            scalar_index: 0,
            text: phrase(&mut rng, initial_length),
        });
    }
    let committed = replicas[0]
        .transact(TransactionMetadata::default(), &first)
        .map_err(|error| format!("{case}: creation: {error:?}"))?;
    if committed.created != vec![CreatedIdentity::RootText(text_id)] {
        return Err(format!("{case}: the creation names another root text"));
    }
    authored.push(Authored {
        actor: 0,
        sequence: 1,
        bytes: committed.outbound_change,
        seen: BTreeSet::new(),
        batch: 0,
    });
    next_sequence[0] = 2;
    seen[0].insert(0);
    for to in 1..actor_count {
        let from = seen[0].clone();
        deliver(&mut replicas, &mut seen, &authored, to, &from, &case)?;
    }

    // The quotas and the two marks.
    let quotas: Vec<u64> = (0..actor_count)
        .map(|_| rng.between(p.ops_per_actor.0, p.ops_per_actor.1))
        .collect();
    let total: u64 = quotas.iter().sum();
    let mut remaining = quotas.clone();
    let mut mark_steps: BTreeSet<u64> = BTreeSet::new();
    while mark_steps.len() < p.marks {
        mark_steps.insert(rng.below(total));
    }
    let mut marks_due = 0usize;

    // The epoch: a gap chosen when all views were equal, and the anchors of that gap.
    let mut epoch = 0usize;
    let new_epoch =
        |replicas: &[DocumentRuntime], rng: &mut Rng| -> Result<Vec<TextAnchor>, String> {
            let length = visible_len(&replicas[0], text_id);
            let hot = rng.below(length as u64 + 1) as usize;
            let mut anchors = Vec::new();
            for replica in replicas {
                anchors.push(
                    replica
                        .anchor_at(text_id, hot, AnchorAssociation::BeforeConcurrent)
                        .map_err(|error| format!("hot anchor: {error:?}"))?,
                );
            }
            Ok(anchors)
        };
    let mut hot_anchors = new_epoch(&replicas, &mut rng)?;
    let mut tails: Vec<Tail> = Vec::new();
    let mut stats = Stats {
        actors: actor_count,
        ..Stats::default()
    };

    let mut step = 0u64;
    while remaining.iter().any(|left| *left > 0) {
        // The actor of this operation.
        let eligible: Vec<usize> = (0..actor_count).filter(|a| remaining[*a] > 0).collect();
        let actor = eligible[rng.below(eligible.len() as u64) as usize];
        remaining[actor] -= 1;
        if mark_steps.contains(&step) {
            marks_due += 1;
        }
        step += 1;
        let length = visible_len(&replicas[actor], text_id);
        let before_seen = seen[actor].clone();
        let mut inserted: Option<(usize, usize)> = None; // (position, scalars)
        let command = if marks_due > 0 && length > 0 {
            marks_due -= 1;
            let start = rng.below(length as u64) as usize;
            let end = start + 1 + rng.below((length - start) as u64) as usize;
            const COLORS: [&str; 4] = ["red", "green", "blue", "amber"];
            stats.marks += 1;
            Command::SetMark {
                text_id,
                start_scalar: start,
                end_scalar: end,
                key: "core.color".into(),
                value: CanonicalValue::Text(COLORS[rng.below(4) as usize].into()),
                boundary_mode: if rng.per_mille(500) {
                    MarkBoundaryMode::Fixed
                } else {
                    MarkBoundaryMode::Expanding
                },
            }
        } else if length > 0 && rng.per_mille(p.delete_per_mille) {
            let (start, end) = if rng.per_mille(p.delete_covers_hot_per_mille) {
                let at = replicas[actor]
                    .resolve_anchor(&hot_anchors[actor])
                    .map_err(|error| format!("{case}: hot anchor: {error:?}"))?
                    .min(length);
                let start = at.saturating_sub(1 + rng.below(2) as usize);
                let end = (at + 1 + rng.below(2) as usize).min(length);
                (start, end.max(start + 1).min(length))
            } else {
                let start = rng.below(length as u64) as usize;
                let width = 1 + rng.below(4) as usize;
                (start, (start + width).min(length))
            };
            stats.deletes += 1;
            Command::DeleteText {
                text_id,
                start_scalar: start,
                end_scalar: end,
            }
        } else {
            let usable_tails: Vec<usize> = tails
                .iter()
                .enumerate()
                .filter(|(_, tail)| seen[actor].contains(&tail.change))
                .map(|(index, _)| index)
                .collect();
            let position = if !usable_tails.is_empty() && rng.per_mille(p.tail_per_mille) {
                let tail = &tails[usable_tails[rng.below(usable_tails.len() as u64) as usize]];
                replicas[actor]
                    .resolve_anchor(&tail.anchor)
                    .map_err(|error| format!("{case}: tail anchor: {error:?}"))?
                    .min(length)
            } else if rng.per_mille(p.hot_per_mille) {
                replicas[actor]
                    .resolve_anchor(&hot_anchors[actor])
                    .map_err(|error| format!("{case}: hot anchor: {error:?}"))?
                    .min(length)
            } else {
                rng.below(length as u64 + 1) as usize
            };
            let scalars = if rng.per_mille(p.single_scalar_per_mille) {
                1
            } else {
                rng.between(2, p.multi_scalar_max)
            };
            inserted = Some((position, scalars as usize));
            stats.inserts += 1;
            Command::InsertText {
                text_id,
                scalar_index: position,
                text: phrase(&mut rng, scalars),
            }
        };
        let committed = replicas[actor]
            .transact(TransactionMetadata::default(), &[command])
            .map_err(|error| format!("{case}: actor {actor} step {step}: {error:?}"))?;
        let index = authored.len();
        let decoded = collab_history::ValidatedChange::decode(&committed.outbound_change)
            .map_err(|error| format!("{case}: {error:?}"))?;
        if decoded.body().actor_sequence() != next_sequence[actor] {
            return Err(format!("{case}: change {index} has an unexpected sequence"));
        }
        authored.push(Authored {
            actor,
            sequence: next_sequence[actor],
            bytes: committed.outbound_change,
            seen: before_seen,
            batch: epoch,
        });
        next_sequence[actor] += 1;
        seen[actor].insert(index);
        if let Some((position, scalars)) = inserted {
            tails.push(Tail {
                change: index,
                anchor: replicas[actor]
                    .anchor_at(
                        text_id,
                        position + scalars,
                        AnchorAssociation::BeforeConcurrent,
                    )
                    .map_err(|error| format!("{case}: tail anchor: {error:?}"))?,
            });
        }

        // Synchronization points.
        if rng.per_mille(p.epoch_per_mille) {
            let everything: BTreeSet<usize> = (0..authored.len()).collect();
            for to in 0..actor_count {
                deliver(&mut replicas, &mut seen, &authored, to, &everything, &case)?;
            }
            let reference = replicas[0].visible_text(text_id);
            if replicas
                .iter()
                .any(|replica| replica.visible_text(text_id) != reference)
            {
                return Err(format!(
                    "{case}: the replicas differ after a full synchronization"
                ));
            }
            epoch += 1;
            tails.clear();
            hot_anchors = new_epoch(&replicas, &mut rng)?;
        } else if rng.per_mille(p.pair_per_mille) {
            let first = rng.below(actor_count as u64) as usize;
            let second = (first + 1 + rng.below(actor_count as u64 - 1) as usize) % actor_count;
            let from_second = seen[second].clone();
            deliver(
                &mut replicas,
                &mut seen,
                &authored,
                first,
                &from_second,
                &case,
            )?;
            if !rng.per_mille(p.one_way_per_mille) {
                let from_first = seen[first].clone();
                deliver(
                    &mut replicas,
                    &mut seen,
                    &authored,
                    second,
                    &from_first,
                    &case,
                )?;
            }
        }
    }

    // Every change reaches one observer in a seeded shuffled order.
    let mut order: Vec<usize> = (0..authored.len()).collect();
    for index in (1..order.len()).rev() {
        order.swap(index, rng.below(index as u64 + 1) as usize);
    }
    let mut observer = runtime_for(OBSERVER);
    for index in &order {
        observer
            .apply_change(&authored[*index].bytes)
            .map_err(|error| format!("{case}: the observer applies change {index}: {error:?}"))?;
    }
    // The observer holds the one converged state: a replica that has seen everything equals it.
    let everything: BTreeSet<usize> = (0..authored.len()).collect();
    deliver(&mut replicas, &mut seen, &authored, 0, &everything, &case)?;
    let converged = replicas[0]
        .current_snapshot()
        .canonical_state_bytes()
        .map_err(|error| format!("{case}: {error:?}"))?;
    let observed = observer
        .current_snapshot()
        .canonical_state_bytes()
        .map_err(|error| format!("{case}: {error:?}"))?;
    if converged != observed {
        return Err(format!(
            "{case}: the shuffled delivery reaches another canonical state than the authoring order"
        ));
    }

    // What the history shows about itself, from the final canonical text state.
    stats.changes = authored.len();
    let concurrent = |first: OperationId, second: OperationId| -> bool {
        let find = |id: OperationId| {
            authored
                .iter()
                .position(|change| {
                    actor_ids[change.actor] == *id.actor_id.as_bytes()
                        && change.sequence == id.actor_sequence
                })
                .expect("a run belongs to an authored change")
        };
        let (a, b) = (find(first), find(second));
        a != b && !authored[a].seen.contains(&b) && !authored[b].seen.contains(&a)
    };
    let coverage = slot_coverage(&observer, text_id, &concurrent)?;
    stats.different_right_origins = coverage.different_right_origins;
    stats.concurrent_heads = coverage.max_concurrent_heads;
    stats.split_inserts = coverage.split_inserts;
    stats.shared_gap_inserts = shared_gap_inserts(&observer, text_id, &authored, &actor_ids)?;
    Ok(Generated {
        seed,
        observer,
        text_id,
        stats,
    })
}

// ---------------------------------------------------------------------------------------------
// The second family: distinct actors, random down-set views (RM4.7 review fix, X2)
// ---------------------------------------------------------------------------------------------

/// Histories of the second family.
pub const DISTINCT_HISTORIES: usize = 80;
/// The seed of history `i` of the second family is `DISTINCT_SEED_BASE + i`. It stays below 2^53.
pub const DISTINCT_SEED_BASE: u64 = 0x0001_5A17_D157_0001;
/// The histories of the second family that must hold a right-side slot whose 8.2 order differs from
/// the ascending AtomId order, on the regenerator's inspection and on the oracle's.
pub const DISTINCT_MINIMUM_UNLIKE_ATOM_ID_ORDER: usize = 30;

/// The generator parameters of the second family. A change here changes the file; the final values
/// are recorded in the file and in the brief.
#[derive(Clone, Copy, Debug)]
pub struct DistinctParams {
    /// Operations per history, inclusive, the creation of the text among them (operation 0).
    pub operations: (u64, u64),
    /// Operations that follow the creation, authored concurrently with each other (each has seen
    /// the creation only) and inserted at the gap before the first scalar, inclusive.
    pub concurrent_prefix: (u64, u64),
    /// A later operation has seen a given prefix operation (it has always seen the creation and the
    /// hot scalar), per mille.
    pub prefix_view_per_mille: u64,
    /// A later operation has seen a given other later operation, per mille.
    pub later_view_per_mille: u64,
    /// A later operation inserts right after the hot scalar when it has seen it (per mille);
    /// otherwise, or when it has not, at a uniform gap. The hot scalar is the first scalar of the
    /// text, in the order of the complete state, among those of the concurrent prefix.
    pub hot_per_mille: u64,
    /// Outputs of the generator discarded after seeding.
    pub warmup: usize,
}

/// The parameters of the second family. A plain generator (every view a random down-set and every gap
/// uniform) gives a slot whose 8.2 order differs from the AtomId order in about 3 histories of 100,
/// because the shape needs two concurrent right children of one scalar whose right origins differ and
/// whose identities are in the unlucky order. The hot slot and the concurrent prefix make the shape
/// common; every origin is still honest in the view of its author.
pub const DISTINCT_PARAMS: DistinctParams = DistinctParams {
    operations: (8, 10),
    concurrent_prefix: (2, 3),
    prefix_view_per_mille: 500,
    later_view_per_mille: 167,
    hot_per_mille: 700,
    warmup: 16,
};

/// One generated history of the second family.
pub struct DistinctGenerated {
    pub seed: u64,
    pub observer: DocumentRuntime,
    pub text_id: TextId,
    pub operations: usize,
    /// A right-side slot holds right siblings whose 8.2 order differs from their AtomId order.
    pub right_slot_order_differs: bool,
}

/// The history of seed `seed` of the second family under `p`.
pub fn generate_distinct(seed: u64, p: &DistinctParams) -> Result<DistinctGenerated, String> {
    let case = format!("rtext-differential distinct-actor seed {seed}");
    let mut rng = Rng::new(seed, p.warmup);
    let operations = rng.between(p.operations.0, p.operations.1) as usize;
    let prefix = rng.between(p.concurrent_prefix.0, p.concurrent_prefix.1) as usize;
    let mut actor_ids: Vec<[u8; 16]> = Vec::new();
    while actor_ids.len() < operations {
        let id = [rng.between(1, 250) as u8; 16];
        if id != OBSERVER && !actor_ids.contains(&id) {
            actor_ids.push(id);
        }
    }
    // The creation, by the actor of operation 0: the root text and its first scalar.
    let mut global = runtime_for(actor_ids[0]);
    let creator = OperationId::new(ActorId::from_bytes(actor_ids[0]), 1, 0)
        .map_err(|error| format!("{case}: {error:?}"))?;
    let text_id = collab_history::root_text_id_for_create(creator)
        .map_err(|error| format!("{case}: {error:?}"))?;
    let committed = global
        .transact(
            TransactionMetadata::default(),
            &[
                Command::CreateRootText,
                Command::InsertText {
                    text_id,
                    scalar_index: 0,
                    text: phrase(&mut rng, 1),
                },
            ],
        )
        .map_err(|error| format!("{case}: creation: {error:?}"))?;
    if committed.created != vec![CreatedIdentity::RootText(text_id)] {
        return Err(format!("{case}: the creation names another root text"));
    }
    let mut authored: Vec<Authored> = vec![Authored {
        actor: 0,
        sequence: 1,
        bytes: committed.outbound_change,
        seen: BTreeSet::new(),
        batch: 0,
    }];
    // The first scalar of the text, in the complete state, among those that the concurrent prefix
    // inserted; known once the prefix is authored.
    let mut hot: Option<usize> = None;
    for index in 1..operations {
        // The view: a down-set of the earlier operations, the creation always in it.
        let mut seen: BTreeSet<usize> = BTreeSet::from([0]);
        if index > prefix {
            if let Some(hot_index) = hot {
                seen.insert(hot_index);
                seen.extend(authored[hot_index].seen.iter().copied());
            }
            for earlier in (1..index).rev() {
                if seen.contains(&earlier) {
                    continue;
                }
                let probability = if earlier <= prefix {
                    p.prefix_view_per_mille
                } else {
                    p.later_view_per_mille
                };
                if rng.per_mille(probability) {
                    seen.insert(earlier);
                    seen.extend(authored[earlier].seen.iter().copied());
                }
            }
        }
        let mut author = runtime_for(actor_ids[index]);
        for change in &seen {
            let applied = author
                .apply_change(&authored[*change].bytes)
                .map_err(|error| {
                    format!("{case}: operation {index} applies {change}: {error:?}")
                })?;
            if applied.accepted_changes != 1 || applied.pending_changes != 0 {
                return Err(format!(
                    "{case}: a causal delivery of change {change} to operation {index} accepted {} and left {} pending",
                    applied.accepted_changes, applied.pending_changes
                ));
            }
        }
        let visible = author
            .text(text_id)
            .ok_or_else(|| format!("{case}: the author holds no text"))?
            .visible_atoms();
        // The gap: before the first scalar for the concurrent prefix; then right after the hot
        // scalar when it is in the view, with the probability of the parameters; else uniform.
        let gap = if index <= prefix {
            0
        } else if rng.per_mille(p.hot_per_mille) {
            match hot.and_then(|hot_index| {
                visible
                    .iter()
                    .position(|atom| atom.run_id.actor_id.as_bytes() == &actor_ids[hot_index])
            }) {
                Some(position) => position + 1,
                None => rng.below(visible.len() as u64 + 1) as usize,
            }
        } else {
            rng.below(visible.len() as u64 + 1) as usize
        };
        let committed = author
            .transact(
                TransactionMetadata::default(),
                &[Command::InsertText {
                    text_id,
                    scalar_index: gap,
                    text: phrase(&mut rng, 1),
                }],
            )
            .map_err(|error| format!("{case}: operation {index}: {error:?}"))?;
        authored.push(Authored {
            actor: index,
            sequence: 1,
            bytes: committed.outbound_change,
            seen,
            batch: 0,
        });
        global
            .apply_change(&authored[index].bytes)
            .map_err(|error| format!("{case}: the full replica applies {index}: {error:?}"))?;
        if index == prefix {
            let order = global
                .text(text_id)
                .ok_or_else(|| format!("{case}: the full replica holds no text"))?
                .visible_atoms();
            hot = order.iter().find_map(|atom| {
                (1..=prefix)
                    .find(|candidate| atom.run_id.actor_id.as_bytes() == &actor_ids[*candidate])
            });
        }
    }

    // Every change reaches one observer in a seeded shuffled order, and the observer equals the full
    // replica that applied them in authoring order.
    let mut order: Vec<usize> = (0..authored.len()).collect();
    for index in (1..order.len()).rev() {
        order.swap(index, rng.below(index as u64 + 1) as usize);
    }
    let mut observer = runtime_for(OBSERVER);
    for index in &order {
        observer
            .apply_change(&authored[*index].bytes)
            .map_err(|error| format!("{case}: the observer applies change {index}: {error:?}"))?;
    }
    let converged = global
        .current_snapshot()
        .canonical_state_bytes()
        .map_err(|error| format!("{case}: {error:?}"))?;
    let observed = observer
        .current_snapshot()
        .canonical_state_bytes()
        .map_err(|error| format!("{case}: {error:?}"))?;
    if converged != observed {
        return Err(format!(
            "{case}: the shuffled delivery reaches another canonical state than the authoring order"
        ));
    }
    let right_slot_order_differs = right_slot_order_differs_from_atom_id_order(&observer, text_id)?;
    Ok(DistinctGenerated {
        seed,
        observer,
        text_id,
        operations,
        right_slot_order_differs,
    })
}

/// The history `index` of the second family.
pub fn generate_distinct_index(index: usize) -> Result<DistinctGenerated, String> {
    generate_distinct(DISTINCT_SEED_BASE + index as u64, &DISTINCT_PARAMS)
}

/// Whether some right-side slot of the final state of a text without deletions holds right siblings
/// whose order by SPEC-005 section 8.2 (the later right origin first, then the lower AtomId) differs
/// from their order by ascending AtomId. The siblings of a slot are the right-side heads that hang
/// from it and, for a scalar that is not the last of its run, the implicit chain child. The positions
/// of the right origins in the complete order are read from the state itself (a text without
/// deletions has no tombstones, so its visible order is its complete order), and the head side and
/// the origins of every run from its canonical state. The oracle counts the same property again from
/// the blob alone, in its own model.
pub fn right_slot_order_differs_from_atom_id_order(
    runtime: &DocumentRuntime,
    text_id: TextId,
) -> Result<bool, String> {
    let state = runtime
        .text(text_id)
        .ok_or_else(|| "the runtime holds no such text".to_string())?;
    let order = state.visible_atoms();
    let position: BTreeMap<AtomId, usize> = order
        .iter()
        .enumerate()
        .map(|(index, atom)| (*atom, index))
        .collect();
    let runs = canonical_runs(runtime, text_id)?;
    let total: usize = runs
        .iter()
        .map(|run| run.record.scalar_count as usize)
        .sum();
    if total != order.len() {
        return Err("the text has deletions: its visible order is not its complete order".into());
    }
    // The rank of a right origin: START first, END last, an atom by its position in the order.
    let rank = |origin: AtomRef| match origin {
        AtomRef::Start => 0,
        AtomRef::End => usize::MAX,
        AtomRef::Atom(atom) => position[&atom] + 1,
    };
    let mut slots: BTreeMap<AtomRef, Vec<(AtomId, AtomRef)>> = BTreeMap::new();
    for run in &runs {
        let record = &run.record;
        if run.head_side == Side::Right {
            slots
                .entry(record.left_origin)
                .or_default()
                .push((AtomId::new(record.run_id, 0), record.right_origin));
        }
        for offset in 1..record.scalar_count {
            slots
                .entry(AtomRef::Atom(AtomId::new(record.run_id, offset - 1)))
                .or_default()
                .push((AtomId::new(record.run_id, offset), record.right_origin));
        }
    }
    for siblings in slots.values() {
        if siblings.len() < 2 {
            continue;
        }
        let mut by_atom_id = siblings.clone();
        by_atom_id.sort_by_key(|(atom, _)| *atom);
        let mut by_rule = siblings.clone();
        by_rule.sort_by_key(|(atom, origin)| (usize::MAX - rank(*origin), *atom));
        if by_atom_id != by_rule {
            return Ok(true);
        }
    }
    Ok(false)
}

/// The parameters of the second family as the file records them.
fn distinct_parameters_json() -> Value {
    let p = DISTINCT_PARAMS;
    serde_json::json!({
        "operations": [p.operations.0, p.operations.1],
        "concurrent_prefix": [p.concurrent_prefix.0, p.concurrent_prefix.1],
        "prefix_view_per_mille": p.prefix_view_per_mille,
        "later_view_per_mille": p.later_view_per_mille,
        "hot_per_mille": p.hot_per_mille,
        "warmup": p.warmup,
    })
}

/// What the second family shows, for the coverage threshold and the record.
#[derive(Clone, Debug, Default)]
pub struct DistinctReport {
    pub histories: usize,
    pub with_right_slot_order_unlike_atom_id_order: usize,
    pub min_operations: usize,
    pub max_operations: usize,
}

/// The second family as the JSON object of the file, and what it shows. Fails when fewer than
/// `DISTINCT_MINIMUM_UNLIKE_ATOM_ID_ORDER` of the histories hold a right-side slot whose 8.2 order
/// differs from the ascending AtomId order, after the controls of the inspection have run.
pub fn distinct_family_output() -> Result<(Value, DistinctReport), String> {
    distinct_controls()?;
    let mut report = DistinctReport {
        min_operations: usize::MAX,
        ..DistinctReport::default()
    };
    let mut entries = Vec::new();
    for index in 0..DISTINCT_HISTORIES {
        let generated = generate_distinct_index(index)?;
        report.histories += 1;
        report.with_right_slot_order_unlike_atom_id_order +=
            usize::from(generated.right_slot_order_differs);
        report.min_operations = report.min_operations.min(generated.operations);
        report.max_operations = report.max_operations.max(generated.operations);
        let blob = generated
            .observer
            .current_snapshot()
            .snapshot_blob_bytes()
            .map_err(|error| format!("seed {}: blob: {error:?}", generated.seed))?;
        let projections = super::text_projections(&generated.observer)?;
        if super::blob_text_projections(&blob)? != projections {
            return Err(format!(
                "seed {}: the projections of the restored blob differ from the live ones",
                generated.seed
            ));
        }
        let kernel_state_hash = generated
            .observer
            .state_hash()
            .map_err(|error| format!("seed {}: state hash: {error:?}", generated.seed))?
            .to_hex();
        entries.push(serde_json::json!({
            "seed": generated.seed,
            "snapshot_blob_hex": super::hex_string(&blob),
            "kernel_state_hash": kernel_state_hash,
            "text_projections": projections,
        }));
    }
    if report.with_right_slot_order_unlike_atom_id_order < DISTINCT_MINIMUM_UNLIKE_ATOM_ID_ORDER {
        return Err(format!(
            "only {} of {DISTINCT_HISTORIES} histories of the distinct-actor family hold a right-side slot whose 8.2 order differs from the AtomId order (need {DISTINCT_MINIMUM_UNLIKE_ATOM_ID_ORDER}); change the generator parameters or the seed base, not the assertion: {report:?}",
            report.with_right_slot_order_unlike_atom_id_order
        ));
    }
    let family = serde_json::json!({
        "note": "80 seeded histories of one root text, each of 8 to 10 operations by that many different actors (RM4.7 review fix, X2). Every operation is one typed insert at a gap of the text that its actor sees, after the actor has applied a random down-set of the earlier operations, so every origin is honest (SPEC-005 section 7). The first operation creates the text. The histories exist for the right-side slots whose order by SPEC-005 8.2 differs from the order by ascending AtomId, which an AtomId-ranked order gets wrong; the regenerator and the oracle each count the histories that hold one, and each requires at least minimum_with_right_slot_order_unlike_atom_id_order. The seed of history i is seed_base + i, the generator is xorshift64*, and the parameters below are the final ones.",
        "generator": "xorshift64*",
        "seed_base": DISTINCT_SEED_BASE,
        "parameters": distinct_parameters_json(),
        "minimum_with_right_slot_order_unlike_atom_id_order": DISTINCT_MINIMUM_UNLIKE_ATOM_ID_ORDER,
        "with_right_slot_order_unlike_atom_id_order": report.with_right_slot_order_unlike_atom_id_order,
        "histories": entries,
    });
    Ok((family, report))
}

/// The controls of the inspection of the second family, run before the 80 histories are measured so
/// that an inspection that always passes, or always fails, stops the regeneration: the history H1 of
/// the review (`rtext-order-h1-v4`) holds a slot whose 8.2 order differs from the AtomId order (the
/// right siblings X and Y of one scalar, whose right origins are P and Q), and three actors that
/// append at the end of one text, whose right origins are all END, do not.
pub fn distinct_controls() -> Result<(), String> {
    // One delivery order (the order of authoring) is enough for a control of the inspection of a
    // final state: the final state does not depend on the order, which `build_rtext_order_h1_case`
    // proves for H1 over 5,040 orders.
    let describe = |history: &histories::History, label: &str| -> Result<bool, String> {
        let executed = histories::execute(history)?;
        let order: Vec<histories::Label> = history.steps.iter().map(|step| step.label).collect();
        let runtime = histories::replica(history, &executed, OBSERVER, &order)?;
        right_slot_order_differs_from_atom_id_order(&runtime, executed.text(label)?)
    };
    if !describe(&histories::rtext_order_h1(), "text")? {
        return Err(
            "the positive control rtext-order-h1-v4 shows no slot whose 8.2 order differs from the AtomId order; the inspection is vacuous"
                .into(),
        );
    }
    let appenders = histories::History {
        case: "coverage-control",
        document: [0x71; 16],
        scope: [0x72; 16],
        steps: {
            let mut steps = vec![histories::Step {
                label: "base",
                actor: [0x01; 16],
                observes: vec![],
                sequence: 1,
                depends_on: vec![],
                acts: vec![
                    histories::Act::RootText { label: "text" },
                    histories::Act::Insert {
                        component: "text",
                        scalar_index: 0,
                        text: "ab",
                    },
                ],
            }];
            for (label, actor) in [("x", [0x02; 16]), ("y", [0x03; 16]), ("z", [0x04; 16])] {
                steps.push(histories::Step {
                    label,
                    actor,
                    observes: vec!["base"],
                    sequence: 1,
                    depends_on: vec!["base"],
                    acts: vec![histories::Act::Insert {
                        component: "text",
                        scalar_index: 2,
                        text: label,
                    }],
                });
            }
            steps
        },
    };
    if describe(&appenders, "text")? {
        return Err(
            "the negative control of three appenders shows a slot whose 8.2 order differs from the AtomId order; the inspection always passes"
                .into(),
        );
    }
    Ok(())
}

/// The history of index `index`.
pub fn generate(index: usize) -> Result<Generated, String> {
    generate_seed(SEED_BASE + index as u64)
}

/// The runs of a text with their stored sides, from the canonical text state that the Rust reference
/// exposes (`collab_text::decode_canonical_text`).
fn canonical_runs(
    runtime: &DocumentRuntime,
    text_id: TextId,
) -> Result<Vec<collab_text::CanonicalTextRun>, String> {
    let state = runtime
        .text(text_id)
        .ok_or_else(|| "the runtime holds no such text".to_string())?;
    let cbor = state
        .canonical_cbor()
        .map_err(|error| format!("canonical text state: {error:?}"))?;
    Ok(decode_canonical_text(cbor)
        .map_err(|error| format!("canonical text decode: {error:?}"))?
        .runs)
}

/// What the final text state of a history shows about SPEC-005 section 8.2.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Coverage {
    /// A slot (a parent atom and a side) holds right-side siblings whose right origins differ.
    pub different_right_origins: bool,
    /// The most heads at one slot that are pairwise concurrent.
    pub max_concurrent_heads: usize,
    /// Heads whose two origins are neighbouring scalars of one run of another actor.
    pub split_inserts: usize,
}

/// Reads the slots of a text from its stored canonical state: the parent of a head is its right
/// origin when its side is Left and its left origin when it is Right; the scalar at offset k of a run
/// is a right child of the scalar at offset k - 1 and shares the run's right origin. `concurrent`
/// says whether two runs were authored without either having seen the other; it comes from the
/// generator's record, or from the description of a hand-written history, never from the text.
pub fn slot_coverage(
    runtime: &DocumentRuntime,
    text_id: TextId,
    concurrent: &dyn Fn(OperationId, OperationId) -> bool,
) -> Result<Coverage, String> {
    let runs = canonical_runs(runtime, text_id)?;
    let mut heads: BTreeMap<(AtomRef, Side), Vec<(OperationId, AtomRef)>> = BTreeMap::new();
    let mut chains: BTreeMap<AtomRef, AtomRef> = BTreeMap::new();
    let mut counts: BTreeMap<OperationId, u32> = BTreeMap::new();
    for run in &runs {
        let record = &run.record;
        let parent = match run.head_side {
            Side::Left => record.right_origin,
            Side::Right => record.left_origin,
        };
        heads
            .entry((parent, run.head_side))
            .or_default()
            .push((record.run_id, record.right_origin));
        counts.insert(record.run_id, record.scalar_count);
        for offset in 1..record.scalar_count {
            chains.insert(
                AtomRef::Atom(AtomId::new(record.run_id, offset - 1)),
                record.right_origin,
            );
        }
    }
    let mut coverage = Coverage::default();
    for ((parent, side), members) in &heads {
        // The right-side siblings of the slot: the right-side heads and the implicit chain child.
        if *side == Side::Right {
            let mut origins: BTreeSet<AtomRef> =
                members.iter().map(|(_, origin)| *origin).collect();
            let mut siblings = members.len();
            if let Some(origin) = chains.get(parent) {
                origins.insert(*origin);
                siblings += 1;
            }
            if siblings >= 2 && origins.len() >= 2 {
                coverage.different_right_origins = true;
            }
        }
        // The most heads of the slot that are pairwise concurrent.
        let ids: Vec<OperationId> = members.iter().map(|(id, _)| *id).collect();
        if ids.len() > 16 {
            return Err(format!("a slot holds {} heads", ids.len()));
        }
        for mask in 1u32..(1u32 << ids.len()) {
            let chosen: Vec<OperationId> = (0..ids.len())
                .filter(|bit| mask & (1 << bit) != 0)
                .map(|bit| ids[bit])
                .collect();
            if chosen.len() <= coverage.max_concurrent_heads {
                continue;
            }
            let all = chosen.iter().enumerate().all(|(position, first)| {
                chosen[position + 1..]
                    .iter()
                    .all(|second| concurrent(*first, *second))
            });
            if all {
                coverage.max_concurrent_heads = chosen.len();
            }
        }
    }
    for run in &runs {
        let record = &run.record;
        if let (AtomRef::Atom(left), AtomRef::Atom(right)) =
            (record.left_origin, record.right_origin)
        {
            if left.run_id == right.run_id
                && right.scalar_offset == left.scalar_offset + 1
                && left.run_id.actor_id != record.run_id.actor_id
            {
                coverage.split_inserts += 1;
            }
        }
    }
    Ok(coverage)
}

/// The inserts whose gap (the left origin) another actor also inserts into in the same epoch: the
/// share of the operation mix that targets contended gaps. Counted from the stored origins and the
/// generator's record of the epoch of each change.
fn shared_gap_inserts(
    runtime: &DocumentRuntime,
    text_id: TextId,
    authored: &[Authored],
    actor_ids: &[[u8; 16]],
) -> Result<usize, String> {
    let runs = canonical_runs(runtime, text_id)?;
    let mut heads: Vec<(usize, usize, AtomRef)> = Vec::new(); // (epoch, actor, left origin)
    for run in &runs {
        let id = run.record.run_id;
        let change = authored
            .iter()
            .find(|change| {
                actor_ids[change.actor] == *id.actor_id.as_bytes()
                    && change.sequence == id.actor_sequence
            })
            .ok_or_else(|| "a run belongs to no authored change".to_string())?;
        if change.batch == 0
            && id.actor_sequence == 1
            && change.actor == 0
            && id.operation_index <= 1
        {
            continue; // the initial text is not one of the operations of the mix
        }
        heads.push((change.batch, change.actor, record_left(run)));
    }
    Ok(heads
        .iter()
        .filter(|(epoch, actor, left)| {
            heads.iter().any(|(other_epoch, other_actor, other_left)| {
                other_epoch == epoch && other_actor != actor && other_left == left
            })
        })
        .count())
}

fn record_left(run: &collab_text::CanonicalTextRun) -> AtomRef {
    run.record.left_origin
}

/// The positive and negative controls of the coverage inspection, run before the 120 histories are
/// measured so that an inspection that always passes, or always fails, stops the regeneration:
/// `rtext-order-v4` must show right siblings of different right origins and three concurrent heads
/// at one slot; three actors that append at the end of one text show three concurrent heads whose
/// right origins are all END; two such actors show neither.
pub fn coverage_controls() -> Result<(), String> {
    let describe = |history: &histories::History, label: &str| -> Result<Coverage, String> {
        let executed = histories::execute(history)?;
        let runtime = histories::merged(history, &executed, OBSERVER)?;
        let text_id = executed.text(label)?;
        let concurrent = |first: OperationId, second: OperationId| -> bool {
            let step = |id: OperationId| {
                history
                    .steps
                    .iter()
                    .find(|step| step.actor == *id.actor_id.as_bytes())
                    .ok_or_else(|| "a run of no step".to_string())
            };
            match (step(first), step(second)) {
                (Ok(a), Ok(b)) => {
                    a.label != b.label
                        && !histories::causally_before(history, a, b)
                        && !histories::causally_before(history, b, a)
                }
                _ => false,
            }
        };
        slot_coverage(&runtime, text_id, &concurrent)
    };
    let appenders = |count: usize| -> histories::History {
        let actors = [[0x02; 16], [0x03; 16], [0x04; 16]];
        let labels = ["x", "y", "z"];
        let mut steps = vec![histories::Step {
            label: "base",
            actor: [0x01; 16],
            observes: vec![],
            sequence: 1,
            depends_on: vec![],
            acts: vec![
                histories::Act::RootText { label: "text" },
                histories::Act::Insert {
                    component: "text",
                    scalar_index: 0,
                    text: "ab",
                },
            ],
        }];
        for index in 0..count {
            steps.push(histories::Step {
                label: labels[index],
                actor: actors[index],
                observes: vec!["base"],
                sequence: 1,
                depends_on: vec!["base"],
                acts: vec![histories::Act::Insert {
                    component: "text",
                    scalar_index: 2,
                    text: labels[index],
                }],
            });
        }
        histories::History {
            case: "coverage-control",
            document: [0x71; 16],
            scope: [0x72; 16],
            steps,
        }
    };
    let positive = describe(&histories::rtext_order(), "order")?;
    if !positive.different_right_origins || positive.max_concurrent_heads < 3 {
        return Err(format!(
            "the positive control rtext-order-v4 shows {positive:?}; the inspection is vacuous"
        ));
    }
    let three = describe(&appenders(3), "text")?;
    if three.different_right_origins || three.max_concurrent_heads != 3 {
        return Err(format!(
            "the control of three appenders shows {three:?}; expected equal right origins and three concurrent heads"
        ));
    }
    let two = describe(&appenders(2), "text")?;
    if two.different_right_origins || two.max_concurrent_heads != 2 {
        return Err(format!(
            "the control of two appenders shows {two:?}; expected equal right origins and two concurrent heads"
        ));
    }
    Ok(())
}

/// What the generated set shows, for the coverage thresholds and the record.
#[derive(Clone, Debug, Default)]
pub struct Report {
    pub histories: usize,
    pub with_different_right_origins: usize,
    pub with_three_concurrent_heads: usize,
    pub inserts: usize,
    pub shared_gap_inserts: usize,
    pub split_inserts: usize,
    pub deletes: usize,
    pub marks: usize,
    pub changes: usize,
    pub min_changes: usize,
    pub max_changes: usize,
}

/// The parameters of the generator as the file records them.
fn parameters_json() -> Value {
    let p = PARAMS;
    serde_json::json!({
        "actors": [p.actors.0, p.actors.1],
        "ops_per_actor": [p.ops_per_actor.0, p.ops_per_actor.1],
        "initial_scalars": [p.initial.0, p.initial.1],
        "epoch_per_mille": p.epoch_per_mille,
        "pair_per_mille": p.pair_per_mille,
        "one_way_per_mille": p.one_way_per_mille,
        "delete_per_mille": p.delete_per_mille,
        "tail_per_mille": p.tail_per_mille,
        "hot_per_mille": p.hot_per_mille,
        "delete_covers_hot_per_mille": p.delete_covers_hot_per_mille,
        "single_scalar_per_mille": p.single_scalar_per_mille,
        "multi_scalar_max": p.multi_scalar_max,
        "marks_per_history": p.marks,
        "warmup": p.warmup,
    })
}

/// The rendered `rtext-differential-v1.json` and what the 120 histories show. Fails when the
/// thresholds of the spec are not met: at least 20 histories with right-side siblings of different
/// right origins, at least 20 with three concurrent heads at one slot, and at least 40 percent of
/// the inserts at a gap that another actor also inserts into in the same epoch.
pub fn differential_output() -> Result<(String, Report), String> {
    coverage_controls()?;
    let mut report = Report {
        min_changes: usize::MAX,
        ..Report::default()
    };
    let mut entries = Vec::new();
    for index in 0..HISTORIES {
        let generated = generate(index)?;
        let stats = &generated.stats;
        report.histories += 1;
        report.with_different_right_origins += usize::from(stats.different_right_origins);
        report.with_three_concurrent_heads += usize::from(stats.concurrent_heads >= 3);
        report.inserts += stats.inserts;
        report.shared_gap_inserts += stats.shared_gap_inserts;
        report.split_inserts += stats.split_inserts;
        report.deletes += stats.deletes;
        report.marks += stats.marks;
        report.changes += stats.changes;
        report.min_changes = report.min_changes.min(stats.changes);
        report.max_changes = report.max_changes.max(stats.changes);
        let blob = generated
            .observer
            .current_snapshot()
            .snapshot_blob_bytes()
            .map_err(|error| format!("seed {}: blob: {error:?}", generated.seed))?;
        let projections = super::text_projections(&generated.observer)?;
        if super::blob_text_projections(&blob)? != projections {
            return Err(format!(
                "seed {}: the projections of the restored blob differ from the live ones",
                generated.seed
            ));
        }
        let kernel_state_hash = generated
            .observer
            .state_hash()
            .map_err(|error| format!("seed {}: state hash: {error:?}", generated.seed))?
            .to_hex();
        entries.push(serde_json::json!({
            "seed": generated.seed,
            "snapshot_blob_hex": super::hex_string(&blob),
            "kernel_state_hash": kernel_state_hash,
            "text_projections": projections,
        }));
    }
    if report.with_different_right_origins < 20 {
        return Err(format!(
            "only {} of {HISTORIES} histories hold right-side siblings of different right origins (need 20); change the generator parameters, not the assertion: {report:?}",
            report.with_different_right_origins
        ));
    }
    if report.with_three_concurrent_heads < 20 {
        return Err(format!(
            "only {} of {HISTORIES} histories hold three concurrent heads at one slot (need 20); change the generator parameters, not the assertion: {report:?}",
            report.with_three_concurrent_heads
        ));
    }
    if report.shared_gap_inserts * 100 < report.inserts * 40 {
        return Err(format!(
            "only {} of {} inserts target a gap that another actor also inserts into in the same epoch (need 40 percent): {report:?}",
            report.shared_gap_inserts, report.inserts
        ));
    }
    let (distinct_family, distinct_report) = distinct_family_output()?;
    println!("rtext differential, distinct-actor family: {distinct_report:?}");
    let root = serde_json::json!({
        "format_version": 1,
        "kind": "rtext-differential-vectors",
        "note": "120 seeded histories of one root text (RM4.7 T3b), then a second family of 80 histories by distinct actors under distinct_actor_family (RM4.7 review fix, X2). Each history is authored by 3 to 5 actors, one DocumentRuntime each, with views synchronized only at seeded points, and all of its changes are delivered to one observer in a seeded shuffled order; the file stores the observer's snapshot blob and the text projections that the Rust reference gives for it. The seed of history i is seed_base + i, the generator is xorshift64*, and the parameters below are the final ones. tools/oracle rebuilds every text from the blob alone (visible text, mark ranges in UTF-16, inline atoms, and the head side of every run derived from causality) and compares. Tests never write this file; only the regenerator does.",
        "generator": "xorshift64*",
        "seed_base": SEED_BASE,
        "parameters": parameters_json(),
        "histories": entries,
        "distinct_actor_family": distinct_family,
    });
    Ok((super::pretty(&root)?, report))
}

#[cfg(test)]
mod tests {
    //! RM4.7 review fix, X2: the second family of the differential (distinct actors, random down-set
    //! views) holds enough right-side slots whose 8.2 order differs from the AtomId order for an
    //! AtomId-ranked order to be caught, and the file holds it.

    use super::*;

    #[test]
    fn the_controls_of_the_slot_inspection_pass_and_fail_where_they_should() {
        distinct_controls().unwrap();
    }

    /// The count of the histories of the family with a slot whose 8.2 order differs from the AtomId
    /// order, for the parameters `p`, together with the checks every history has to pass.
    fn count_unlike_atom_id_order(p: &DistinctParams) -> usize {
        let mut count = 0;
        for index in 0..DISTINCT_HISTORIES {
            let generated = generate_distinct(DISTINCT_SEED_BASE + index as u64, p).unwrap();
            assert!(
                (p.operations.0 as usize..=p.operations.1 as usize).contains(&generated.operations),
                "seed {}: {} operations",
                generated.seed,
                generated.operations
            );
            // One operation by each of its own actors: the observer's text holds one scalar per
            // operation, and the canonical state lists as many changes as there are operations.
            assert_eq!(
                generated
                    .observer
                    .visible_text(generated.text_id)
                    .chars()
                    .count(),
                generated.operations,
                "seed {}",
                generated.seed
            );
            count += usize::from(generated.right_slot_order_differs);
        }
        count
    }

    /// A plain generator (no concurrent prefix, no hot slot) reaches the shape in only a few
    /// histories of a hundred, far below the threshold: the parameters of the family are what make
    /// the shape common, and the threshold is not met by accident.
    #[test]
    fn a_plain_distinct_actor_generator_stays_far_below_the_threshold() {
        let plain = DistinctParams {
            concurrent_prefix: (0, 0),
            prefix_view_per_mille: 500,
            later_view_per_mille: 500,
            hot_per_mille: 0,
            ..DISTINCT_PARAMS
        };
        let count = count_unlike_atom_id_order(&plain);
        eprintln!("plain generator: {count} of {DISTINCT_HISTORIES}");
        assert!(count < DISTINCT_MINIMUM_UNLIKE_ATOM_ID_ORDER / 2, "{count}");
    }

    #[test]
    fn the_distinct_actor_family_holds_enough_slots_whose_order_differs_from_the_atom_id_order() {
        let count = count_unlike_atom_id_order(&DISTINCT_PARAMS);
        eprintln!("distinct-actor family: {count} of {DISTINCT_HISTORIES}");
        assert!(count >= DISTINCT_MINIMUM_UNLIKE_ATOM_ID_ORDER, "{count}");
    }

    #[test]
    fn the_file_holds_the_distinct_actor_family() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../tests/conformance/vectors/rtext-differential-v1.json");
        let root: Value = serde_json::from_str(&std::fs::read_to_string(path).unwrap()).unwrap();
        let family = &root["distinct_actor_family"];
        assert!(family.is_object(), "the file has no distinct_actor_family");
        let histories = family["histories"].as_array().unwrap();
        assert_eq!(histories.len(), DISTINCT_HISTORIES);
        for (index, entry) in histories.iter().enumerate() {
            assert_eq!(
                entry["seed"].as_u64().unwrap(),
                DISTINCT_SEED_BASE + index as u64
            );
        }
        assert_eq!(
            family["minimum_with_right_slot_order_unlike_atom_id_order"],
            DISTINCT_MINIMUM_UNLIKE_ATOM_ID_ORDER
        );
        assert!(
            family["with_right_slot_order_unlike_atom_id_order"]
                .as_u64()
                .unwrap()
                >= DISTINCT_MINIMUM_UNLIKE_ATOM_ID_ORDER as u64
        );
    }
}
