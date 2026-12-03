//! RM4.5 review fix F1, item 2: the quarantine of a promoted change that fails admission.
//!
//! A change that waits for its dependencies is promoted when they arrive, and a promoted change
//! that fails its semantic validation is quarantined with its branch while the changes that were
//! promoted with it stay accepted. The state is rebuilt from the graph, which already holds those
//! changes, so they must not be applied a second time (operations 129 and 80 are not idempotent).
//! A change that fails on arrival, when it is ready, is refused and forgotten; the canonical state
//! must not depend on which of the two paths an invalid change took.

use super::*;
use collab_types::{CommentId, MetadataValue};
use std::sync::Arc;

/// Every ordering of the three changes of a scenario: the base, the invalid change, the good one.
const PERMUTATIONS: [[usize; 3]; 6] = [
    [0, 1, 2],
    [0, 2, 1],
    [1, 0, 2],
    [1, 2, 0],
    [2, 0, 1],
    [2, 1, 0],
];

/// The actor pairs of the reviewer probe: the order of the two ChangeIds decides which of the
/// invalid and the good change is promoted first.
const ACTOR_PAIRS: [(u8, u8); 4] = [(0x22, 0x33), (0x33, 0x22), (0x44, 0x55), (0x55, 0x44)];

/// What the good change must leave in a replica that accepted it.
enum Expect {
    Component(ComponentId),
    Comment(CommentId),
}

struct Scenario {
    /// Creates a heading with level 1 and a paragraph whose text holds "hello".
    base: Vec<u8>,
    /// A level 99 write by a forger: the heading level schema refuses it (rule R4).
    bad: Vec<u8>,
    bad_change: ChangeId,
    good: Vec<u8>,
    expect: Expect,
    heading: ComponentId,
}

impl Scenario {
    fn changes(&self) -> [&Vec<u8>; 3] {
        [&self.base, &self.bad, &self.good]
    }

    fn assert_good_survived(&self, replica: &DocumentRuntime, what: &str) {
        match &self.expect {
            Expect::Component(id) => assert!(
                replica.generic_component(*id).is_some(),
                "{what}: the good component was created"
            ),
            Expect::Comment(id) => assert!(
                replica.comment(*id).is_some(),
                "{what}: the good comment thread was created"
            ),
        }
        assert_eq!(
            replica
                .generic_component(self.heading)
                .unwrap()
                .visible_value("level"),
            Some(&i(1)),
            "{what}: the invalid level write left no trace"
        );
        assert!(
            !replica.graph().accepted().contains_key(&self.bad_change),
            "{what}: the invalid change is not accepted"
        );
    }
}

fn change_id_of(bytes: &[u8]) -> ChangeId {
    ChangeRecord::decode(bytes).unwrap().id()
}

fn deliver(replica: &mut DocumentRuntime, bytes: &[u8]) -> collab_types::Result<usize> {
    replica
        .apply_change_deferred_hash(bytes)
        .map(|result| result.accepted_changes)
}

/// The base change, the forged invalid change by `bad_actor`, and the honest change that
/// `good_changes` builds on a replica of the author with actor `good_actor`.
fn scenario(
    bad_actor: u8,
    good_actor: u8,
    good_changes: impl FnOnce(&mut DocumentRuntime, TextId) -> (Vec<Command>, Option<usize>),
) -> Scenario {
    let mut author = runtime(0x11);
    let (paragraph, paragraph_text) = derived_block(0x11, 1, 1);
    let base = author
        .transact(
            TransactionMetadata::default(),
            &[
                create_official("core.heading", Some(1)),
                create_official("core.paragraph", None),
                Command::InsertText {
                    text_id: paragraph_text,
                    scalar_index: 0,
                    text: "hello".into(),
                },
            ],
        )
        .unwrap();
    let heading = created_component(&base);
    assert_eq!(
        author.generic_component(paragraph).unwrap().created_by(),
        OperationId::new(ActorId::from_bytes([0x11; 16]), 1, 1).unwrap()
    );
    let bad = foreign_change(
        &author,
        bad_actor,
        1,
        vec![base.change_id],
        vec![set_op(heading, "level", None, MarkValue::Set(i(99)))],
    );
    let mut good_author = author.clone();
    good_author.set_actor(ActorId::from_bytes([good_actor; 16]));
    let (commands, _) = good_changes(&mut good_author, paragraph_text);
    let good = good_author
        .transact(TransactionMetadata::default(), &commands)
        .unwrap();
    let expect = match good.created.first() {
        Some(CreatedIdentity::Component(id)) => Expect::Component(*id),
        Some(CreatedIdentity::Comment(id)) => Expect::Comment(*id),
        other => panic!("the good change creates an identity, got {other:?}"),
    };
    Scenario {
        base: base.outbound_change,
        bad_change: change_id_of(&bad),
        bad,
        good: good.outbound_change,
        expect,
        heading,
    }
}

fn with_component(bad_actor: u8, good_actor: u8) -> Scenario {
    scenario(bad_actor, good_actor, |_, _| {
        (vec![create_official("core.paragraph", None)], None)
    })
}

fn with_comment(bad_actor: u8, good_actor: u8) -> Scenario {
    scenario(bad_actor, good_actor, |_, text_id| {
        (
            vec![Command::CreateTextComment {
                text_id,
                start_scalar: 0,
                end_scalar: 3,
                body: "a comment".into(),
                created_by: MetadataValue::Text("reviewer".into()),
                quoted_context: None,
            }],
            None,
        )
    })
}

/// Delivers the changes of `scenario` in `order` to a fresh replica, on the patch path.
fn replica_after(scenario: &Scenario, order: [usize; 3]) -> DocumentRuntime {
    let mut replica = runtime(0x77);
    for index in order {
        // An invalid change that arrives ready is refused; a promoted one is quarantined.
        let _ = deliver(&mut replica, scenario.changes()[index]);
    }
    replica
}

#[test]
fn quarantine_rebuild_keeps_promoted_component_creation() {
    // The reviewer case: the invalid level write and the good paragraph both depend on the base.
    // When the base arrives last, both are promoted, the invalid one is quarantined, and the good
    // one must stay accepted instead of being applied a second time and refused as a duplicate
    // identity.
    for (bad_actor, good_actor) in ACTOR_PAIRS {
        let scenario = with_component(bad_actor, good_actor);
        for order in PERMUTATIONS {
            let replica = replica_after(&scenario, order);
            scenario.assert_good_survived(
                &replica,
                &format!("actors {bad_actor:#x}/{good_actor:#x} order {order:?}"),
            );
        }
    }
}

#[test]
fn quarantine_rebuild_keeps_promoted_comment_thread() {
    // The same for operation 80: a promoted thread that the rebuild already holds is not applied
    // again and refused as a duplicate thread.
    for (bad_actor, good_actor) in ACTOR_PAIRS {
        let scenario = with_comment(bad_actor, good_actor);
        for order in PERMUTATIONS {
            let replica = replica_after(&scenario, order);
            scenario.assert_good_survived(
                &replica,
                &format!("actors {bad_actor:#x}/{good_actor:#x} order {order:?}"),
            );
        }
    }
}

#[test]
fn quarantine_rebuild_is_the_same_on_the_silent_and_batch_paths() {
    // The promoted records are applied by three loops: the patch path, the silent single-change
    // path, and the relay batch. All three keep the good change and reach one state.
    for (bad_actor, good_actor) in ACTOR_PAIRS {
        for scenario in [
            with_component(bad_actor, good_actor),
            with_comment(bad_actor, good_actor),
        ] {
            let order = [1, 2, 0];
            let patch = replica_after(&scenario, order);
            let mut silent = runtime(0x78);
            for index in order {
                silent
                    .apply_change_silent_deferred_hash(scenario.changes()[index])
                    .unwrap();
            }
            let mut batched = runtime(0x79);
            {
                let mut batch = batched.begin_silent_record_batch();
                for index in order {
                    let record = ChangeRecord::decode(scenario.changes()[index]).unwrap();
                    batch.apply(Arc::new(record)).unwrap();
                }
                batch.commit();
            }
            for (replica, what) in [(&patch, "patch"), (&silent, "silent"), (&batched, "batch")] {
                scenario.assert_good_survived(replica, what);
            }
            assert_eq!(patch.state_hash().unwrap(), silent.state_hash().unwrap());
            assert_eq!(patch.state_hash().unwrap(), batched.state_hash().unwrap());
        }
    }
}

#[test]
fn semantic_failure_leaves_one_state_hash_on_every_arrival_path() {
    // An invalid change that arrives ready is refused and forgotten. The same change promoted
    // from pending is held as a semantic quarantine, which the canonical state does not carry
    // (the canonical quarantine list keeps the deterministic fork quarantines), so every arrival
    // order reaches one accepted set and one state hash. The graph still reports the promoted
    // change as quarantined.
    for (bad_actor, good_actor) in ACTOR_PAIRS {
        for scenario in [
            with_component(bad_actor, good_actor),
            with_comment(bad_actor, good_actor),
        ] {
            let reference = replica_after(&scenario, PERMUTATIONS[0]);
            let accepted: Vec<ChangeId> = reference.graph().accepted().keys().copied().collect();
            let mut promoted_paths = 0;
            for order in PERMUTATIONS {
                let replica = replica_after(&scenario, order);
                let what = format!("actors {bad_actor:#x}/{good_actor:#x} order {order:?}");
                assert_eq!(
                    replica
                        .graph()
                        .accepted()
                        .keys()
                        .copied()
                        .collect::<Vec<_>>(),
                    accepted,
                    "{what}: one accepted set"
                );
                assert_eq!(
                    replica.state_hash().unwrap(),
                    reference.state_hash().unwrap(),
                    "{what}: one state hash"
                );
                if replica.graph().quarantined().contains(&scenario.bad_change) {
                    promoted_paths += 1;
                }
            }
            assert!(
                promoted_paths > 0,
                "some arrival order promotes the invalid change from pending"
            );
        }
    }
}

#[test]
fn two_invalid_promoted_changes_are_both_quarantined_and_the_state_matches_the_graph() {
    // A second invalid change among the promoted records must not leave the materialized state
    // ahead of the graph: the rebuild quarantines each failing record and restarts.
    let scenario = with_component(0x22, 0x33);
    let second_bad = {
        let replica = replica_after(&scenario, [0, 2, 1]);
        foreign_change(
            &replica,
            0x66,
            1,
            vec![change_id_of(&scenario.base)],
            vec![set_op(
                scenario.heading,
                "level",
                None,
                MarkValue::Set(i(98)),
            )],
        )
    };
    let second_change = change_id_of(&second_bad);
    let mut replica = runtime(0x7a);
    for bytes in [&scenario.bad, &second_bad, &scenario.good, &scenario.base] {
        deliver(&mut replica, bytes).expect("a pending change is stored, and the base is valid");
    }
    scenario.assert_good_survived(&replica, "two invalid promoted changes");
    assert!(replica.graph().quarantined().contains(&scenario.bad_change));
    assert!(replica.graph().quarantined().contains(&second_change));
    assert!(!replica.graph().accepted().contains_key(&second_change));
    // The state is the state of the graph: replaying the accepted changes on a fresh replica
    // gives the same hash.
    let mut fresh = runtime(0x7b);
    for id in replica.graph().replay_order() {
        let bytes = replica
            .graph()
            .record(&id)
            .unwrap()
            .canonical_bytes()
            .to_vec();
        deliver(&mut fresh, &bytes).unwrap();
    }
    assert_eq!(fresh.state_hash().unwrap(), replica.state_hash().unwrap());
    // And it equals the replica that never saw either invalid change.
    let clean = replica_after(&scenario, [0, 2, 1]);
    assert_eq!(clean.state_hash().unwrap(), replica.state_hash().unwrap());
}

#[test]
fn relay_hard_budget_enforces_frontier_heads_unless_merge_barrier_collapses_batch() {
    use crate::budget::BudgetLimit;
    use crate::command::StagedCommitError;

    let mut base = runtime(0x01).with_config(RuntimeConfig {
        max_frontier_heads: 2,
        ..RuntimeConfig::default()
    });
    let root_commit = base.seed_root_text("seed").unwrap();
    let root_text = match root_commit.created.as_slice() {
        [CreatedIdentity::RootText(id)] => *id,
        other => panic!("expected root text, got {other:?}"),
    };
    let seed_id = root_commit.change_id;

    let make_concurrent = |actor_byte: u8| {
        ChangeRecord::from_body(
            ChangeBody::new(ChangeBodyInit {
                document_id: base.document_id(),
                scope_id: base.scope_id(),
                actor_id: ActorId::from_bytes([actor_byte; 16]),
                actor_sequence: 1,
                dependencies: vec![seed_id],
                transaction_id: TransactionId::from_bytes([actor_byte; 16]),
                metadata: ChangeMetadata::default(),
                operations: vec![Operation::MergeBarrier],
            })
            .unwrap(),
        )
        .unwrap()
    };
    let c1 = Arc::new(make_concurrent(0x11));
    let c2 = Arc::new(make_concurrent(0x12));
    let c3 = Arc::new(make_concurrent(0x13));
    let (doc_id, scope_id) = (base.document_id(), base.scope_id());

    {
        let mut batch = base.begin_silent_record_batch();
        batch.apply(Arc::clone(&c1)).unwrap();
        batch.apply(Arc::clone(&c2)).unwrap();
        batch.apply(Arc::clone(&c3)).unwrap();
        batch.check_budget(BudgetLimit::LocalReserve).unwrap();
        assert_eq!(
            batch.check_budget(BudgetLimit::Hard),
            Err(CollabError::LimitExceeded {
                limit: LimitKind::FrontierHeads,
                actual: 3,
                maximum: 2,
            })
        );
        let collapse = Arc::new(
            ChangeRecord::from_body(
                ChangeBody::new(ChangeBodyInit {
                    document_id: doc_id,
                    scope_id,
                    actor_id: ActorId::from_bytes([0x14; 16]),
                    actor_sequence: 1,
                    dependencies: vec![c1.id(), c2.id(), c3.id()],
                    transaction_id: TransactionId::from_bytes([0x14; 16]),
                    metadata: ChangeMetadata::default(),
                    operations: vec![Operation::MergeBarrier],
                })
                .unwrap(),
            )
            .unwrap(),
        );
        batch.apply(collapse).unwrap();
        batch.check_budget(BudgetLimit::Hard).unwrap();
        batch.commit();
    }
    assert_eq!(base.graph().version().heads.len(), 1);

    // Also verify `commit_transaction_gated` with `BudgetLimit::Hard` rejects when post-commit
    // frontier heads still exceed `max_frontier_heads` (e.g., 4 replicated heads and `max_direct_dependencies: 1`).
    let mut gated_rt = base.clone().with_config(RuntimeConfig {
        max_frontier_heads: 2,
        max_direct_dependencies: 4,
        ..RuntimeConfig::default()
    });
    let base_head = *gated_rt.graph().version().heads.iter().next().unwrap();
    for actor_byte in [0x21u8, 0x22, 0x23, 0x24] {
        let rec = ChangeRecord::from_body(
            ChangeBody::new(ChangeBodyInit {
                document_id: gated_rt.document_id(),
                scope_id: gated_rt.scope_id(),
                actor_id: ActorId::from_bytes([actor_byte; 16]),
                actor_sequence: 1,
                dependencies: vec![base_head],
                transaction_id: TransactionId::from_bytes([actor_byte; 16]),
                metadata: ChangeMetadata::default(),
                operations: vec![Operation::MergeBarrier],
            })
            .unwrap(),
        )
        .unwrap();
        gated_rt.apply_change_record(rec).unwrap();
    }
    assert_eq!(gated_rt.graph().version().heads.len(), 4);

    // Manually open a Hard-budget transaction that only depends on 1 head (leaving 4 - 1 + 1 = 4 > 2 heads).
    gated_rt.set_actor(ActorId::from_bytes([0x30; 16]));
    let handle = gated_rt
        .begin_transaction_with_budget(TransactionMetadata::default(), BudgetLimit::Hard)
        .unwrap();
    let only_one_head = *gated_rt.graph().version().heads.iter().next().unwrap();
    gated_rt
        .open_transactions
        .get_mut(&handle)
        .unwrap()
        .dependencies = vec![only_one_head];
    gated_rt
        .execute(
            handle,
            Command::InsertText {
                text_id: root_text,
                scalar_index: 0,
                text: "x".into(),
            },
        )
        .unwrap();
    let mut persisted = false;
    let err = gated_rt
        .commit_transaction_gated(handle, false, |_| {
            persisted = true;
            Ok::<(), &'static str>(())
        })
        .unwrap_err();
    assert!(!persisted);
    assert_eq!(
        err,
        StagedCommitError::Runtime(CollabError::LimitExceeded {
            limit: LimitKind::FrontierHeads,
            actual: 4,
            maximum: 2,
        })
    );
    gated_rt.abort(handle).unwrap();
}

#[test]
fn equivocating_actor_valid_and_invalid_changes_converge_across_all_permutations() {
    use collab_types::{AtomRef, TextInsertRun};

    // Base setup helper: returns a base change `D` creating a heading (`level = 1`) and a root text,
    // plus an equivocating actor `E` producing a semantically valid `V` and a semantically invalid `I`
    // at `(E, 1)`, chosen with `intent_label` so `want_invalid_lower` controls `I.id() < V.id()` vs `V.id() < I.id()`.
    fn build_equivocation_pair(
        doc_id: DocumentId,
        scope_id: ScopeId,
        heading: ComponentId,
        root_text: TextId,
        deps: Vec<ChangeId>,
        want_invalid_lower: bool,
    ) -> (Vec<u8>, Vec<u8>) {
        let equiv_actor = ActorId::from_bytes([0xee; 16]);
        let valid_op = Operation::TextInsertRun(
            TextInsertRun::new(root_text, AtomRef::Start, AtomRef::End, "!").unwrap(),
        );
        let invalid_op = set_op(heading, "level", None, MarkValue::Set(i(99)));

        let valid_rec = ChangeRecord::from_body(
            ChangeBody::new(ChangeBodyInit {
                document_id: doc_id,
                scope_id,
                actor_id: equiv_actor,
                actor_sequence: 1,
                dependencies: deps.clone(),
                transaction_id: TransactionId::from_bytes([0x01; 16]),
                metadata: ChangeMetadata {
                    intent_label: Some("valid-base".into()),
                    ..ChangeMetadata::default()
                },
                operations: vec![valid_op],
            })
            .unwrap(),
        )
        .unwrap();

        let invalid_rec = (0u32..4096)
            .map(|nonce| {
                ChangeRecord::from_body(
                    ChangeBody::new(ChangeBodyInit {
                        document_id: doc_id,
                        scope_id,
                        actor_id: equiv_actor,
                        actor_sequence: 1,
                        dependencies: deps.clone(),
                        transaction_id: TransactionId::from_bytes([0x02; 16]),
                        metadata: ChangeMetadata {
                            intent_label: Some(format!("invalid-{nonce}")),
                            ..ChangeMetadata::default()
                        },
                        operations: vec![invalid_op.clone()],
                    })
                    .unwrap(),
                )
                .unwrap()
            })
            .find(|cand| {
                if want_invalid_lower {
                    cand.id() < valid_rec.id()
                } else {
                    cand.id() > valid_rec.id()
                }
            })
            .expect("found deterministic ChangeId ordering");
        (
            invalid_rec.canonical_bytes().to_vec(),
            valid_rec.canonical_bytes().to_vec(),
        )
    }

    let mut author = runtime(0x11);
    let doc_id = author.document_id();
    let scope_id = author.scope_id();
    let d_commit = author
        .transact(
            TransactionMetadata::default(),
            &[
                create_official("core.heading", Some(1)),
                Command::CreateRootText,
            ],
        )
        .unwrap();
    let heading = match &d_commit.created[0] {
        CreatedIdentity::Component(id) => *id,
        other => panic!("expected heading component, got {other:?}"),
    };
    let root_text = d_commit
        .created
        .iter()
        .find_map(|item| match item {
            CreatedIdentity::RootText(id) => Some(*id),
            _ => None,
        })
        .expect("expected root text");

    for want_invalid_lower in [true, false] {
        let ord_label = if want_invalid_lower { "I < V" } else { "V < I" };
        let (invalid_bytes, valid_bytes) = build_equivocation_pair(
            doc_id,
            scope_id,
            heading,
            root_text,
            vec![d_commit.change_id],
            want_invalid_lower,
        );

        // Clean reference replica: only D and V applied (I never existed).
        let mut expected_replica = runtime(0x90);
        expected_replica
            .apply_change(&d_commit.outbound_change)
            .unwrap();
        expected_replica.apply_change(&valid_bytes).unwrap();
        let expected_hash = expected_replica.state_hash().unwrap();
        let expected_text = expected_replica.visible_text(root_text);
        assert_eq!(expected_text, "!");
        assert_eq!(
            expected_replica
                .graph()
                .canonical_quarantined()
                .collect::<Vec<_>>(),
            Vec::<ChangeId>::new()
        );

        // 1. Ready arrival (`2! = 2` orders: `[I, V]` and `[V, I]` on top of already-applied `D`).
        let ready_items = [&invalid_bytes, &valid_bytes];
        for order in [[0usize, 1], [1, 0]] {
            for mode in ["patch", "silent", "batch"] {
                let mut replica = runtime(0x91);
                replica.apply_change(&d_commit.outbound_change).unwrap();
                for idx in order {
                    match mode {
                        "patch" => {
                            let _ = replica.apply_change(ready_items[idx]);
                        }
                        "silent" => {
                            let _ = replica.apply_change_silent_deferred_hash(ready_items[idx]);
                        }
                        "batch" => {
                            let rec = Arc::new(ChangeRecord::decode(ready_items[idx]).unwrap());
                            let mut batch = replica.begin_silent_record_batch();
                            if batch.apply(rec).is_ok() {
                                batch.commit();
                            }
                        }
                        _ => unreachable!(),
                    }
                }
                let ctx = format!("ready {ord_label} order {order:?} mode {mode}");
                assert_eq!(replica.visible_text(root_text), expected_text, "{ctx}");
                assert_eq!(
                    replica.graph().canonical_quarantined().collect::<Vec<_>>(),
                    Vec::<ChangeId>::new(),
                    "{ctx}: canonical_quarantined"
                );
                assert_eq!(replica.state_hash().unwrap(), expected_hash, "{ctx}");
            }
        }

        // 2. Out-of-order dependency `D` (`3! = 6` orders of `[D, I, V]`).
        let three_items = [&d_commit.outbound_change, &invalid_bytes, &valid_bytes];
        for order in PERMUTATIONS {
            for mode in ["patch", "silent", "batch"] {
                let mut replica = runtime(0x92);
                for idx in order {
                    match mode {
                        "patch" => {
                            let _ = replica.apply_change(three_items[idx]);
                        }
                        "silent" => {
                            let _ = replica.apply_change_silent_deferred_hash(three_items[idx]);
                        }
                        "batch" => {
                            let rec = Arc::new(ChangeRecord::decode(three_items[idx]).unwrap());
                            let mut batch = replica.begin_silent_record_batch();
                            if batch.apply(rec).is_ok() {
                                batch.commit();
                            }
                        }
                        _ => unreachable!(),
                    }
                }
                let ctx = format!("3-way {ord_label} order {order:?} mode {mode}");
                assert_eq!(replica.visible_text(root_text), expected_text, "{ctx}");
                assert_eq!(
                    replica.graph().canonical_quarantined().collect::<Vec<_>>(),
                    Vec::<ChangeId>::new(),
                    "{ctx}: canonical_quarantined"
                );
                assert_eq!(replica.state_hash().unwrap(), expected_hash, "{ctx}");
            }
        }

        // Also test `[I, V, D]` and `[V, I, D]` inside a SINGLE multi-record `SilentRecordBatch`.
        for order in [[1usize, 2, 0], [2, 1, 0]] {
            let mut replica = runtime(0x93);
            {
                let mut batch = replica.begin_silent_record_batch();
                for idx in order {
                    let rec = Arc::new(ChangeRecord::decode(three_items[idx]).unwrap());
                    batch.apply(rec).unwrap();
                }
                batch.commit();
            }
            let ctx = format!("single-batch {ord_label} order {order:?}");
            assert_eq!(replica.visible_text(root_text), expected_text, "{ctx}");
            assert_eq!(
                replica.graph().canonical_quarantined().collect::<Vec<_>>(),
                Vec::<ChangeId>::new(),
                "{ctx}: canonical_quarantined"
            );
            assert_eq!(replica.state_hash().unwrap(), expected_hash, "{ctx}");
        }
    }

    // 3. Control check: two VALID fork candidates `V1` and `V2` behind `D` still quarantine `V_high` in `canonical_quarantined`.
    let equiv_actor = ActorId::from_bytes([0xef; 16]);
    let make_valid_fork = |label: &str, ch: &str| {
        ChangeRecord::from_body(
            ChangeBody::new(ChangeBodyInit {
                document_id: doc_id,
                scope_id,
                actor_id: equiv_actor,
                actor_sequence: 1,
                dependencies: vec![d_commit.change_id],
                transaction_id: TransactionId::from_bytes([0x05; 16]),
                metadata: ChangeMetadata {
                    intent_label: Some(label.into()),
                    ..ChangeMetadata::default()
                },
                operations: vec![Operation::TextInsertRun(
                    TextInsertRun::new(root_text, AtomRef::Start, AtomRef::End, ch).unwrap(),
                )],
            })
            .unwrap(),
        )
        .unwrap()
    };
    let v_a = make_valid_fork("fork-a", "A");
    let v_b = make_valid_fork("fork-b", "B");
    let (v_low, v_high) = if v_a.id() < v_b.id() {
        (v_a, v_b)
    } else {
        (v_b, v_a)
    };
    let valid_fork_items = [
        d_commit.outbound_change.as_slice(),
        v_low.canonical_bytes(),
        v_high.canonical_bytes(),
    ];
    let mut ref_valid = runtime(0x94);
    for item in valid_fork_items {
        ref_valid.apply_change(item).unwrap();
    }
    let ref_valid_hash = ref_valid.state_hash().unwrap();
    assert_eq!(
        ref_valid
            .graph()
            .canonical_quarantined()
            .collect::<Vec<_>>(),
        vec![v_high.id()]
    );
    for order in PERMUTATIONS {
        let mut replica = runtime(0x95);
        for idx in order {
            replica.apply_change(valid_fork_items[idx]).unwrap();
        }
        assert_eq!(
            replica.graph().canonical_quarantined().collect::<Vec<_>>(),
            vec![v_high.id()]
        );
        assert_eq!(replica.state_hash().unwrap(), ref_valid_hash);
    }
}

#[test]
fn equivocating_actor_unready_fork_24_permutations_converge_without_canonical_quarantine() {
    use collab_types::{AtomRef, TextInsertRun};

    const PERMS_4: [[usize; 4]; 24] = [
        [0, 1, 2, 3],
        [0, 1, 3, 2],
        [0, 2, 1, 3],
        [0, 2, 3, 1],
        [0, 3, 1, 2],
        [0, 3, 2, 1],
        [1, 0, 2, 3],
        [1, 0, 3, 2],
        [1, 2, 0, 3],
        [1, 2, 3, 0],
        [1, 3, 0, 2],
        [1, 3, 2, 0],
        [2, 0, 1, 3],
        [2, 0, 3, 1],
        [2, 1, 0, 3],
        [2, 1, 3, 0],
        [2, 3, 0, 1],
        [2, 3, 1, 0],
        [3, 0, 1, 2],
        [3, 0, 2, 1],
        [3, 1, 0, 2],
        [3, 1, 2, 0],
        [3, 2, 0, 1],
        [3, 2, 1, 0],
    ];

    let mut author = runtime(0x11);
    let doc_id = author.document_id();
    let scope_id = author.scope_id();
    let d_base = author
        .transact(
            TransactionMetadata::default(),
            &[
                create_official("core.heading", Some(1)),
                Command::CreateRootText,
            ],
        )
        .unwrap();
    let heading = match &d_base.created[0] {
        CreatedIdentity::Component(id) => *id,
        other => panic!("expected heading component, got {other:?}"),
    };
    let root_text = d_base
        .created
        .iter()
        .find_map(|item| match item {
            CreatedIdentity::RootText(id) => Some(*id),
            _ => None,
        })
        .expect("expected root text");

    let d_extra_rec = ChangeRecord::from_body(
        ChangeBody::new(ChangeBodyInit {
            document_id: doc_id,
            scope_id,
            actor_id: ActorId::from_bytes([0x12; 16]),
            actor_sequence: 1,
            dependencies: Vec::new(),
            transaction_id: TransactionId::from_bytes([0x12; 16]),
            metadata: ChangeMetadata::default(),
            operations: vec![Operation::MergeBarrier],
        })
        .unwrap(),
    )
    .unwrap();
    let d_extra_bytes = d_extra_rec.canonical_bytes().to_vec();

    let equiv_actor = ActorId::from_bytes([0xee; 16]);
    let valid_rec = ChangeRecord::from_body(
        ChangeBody::new(ChangeBodyInit {
            document_id: doc_id,
            scope_id,
            actor_id: equiv_actor,
            actor_sequence: 1,
            dependencies: vec![d_base.change_id],
            transaction_id: TransactionId::from_bytes([0x01; 16]),
            metadata: ChangeMetadata {
                intent_label: Some("valid-v".into()),
                ..ChangeMetadata::default()
            },
            operations: vec![Operation::TextInsertRun(
                TextInsertRun::new(root_text, AtomRef::Start, AtomRef::End, "!").unwrap(),
            )],
        })
        .unwrap(),
    )
    .unwrap();
    let valid_bytes = valid_rec.canonical_bytes().to_vec();

    let mut clean_ref = runtime(0x80);
    clean_ref.apply_change(&d_base.outbound_change).unwrap();
    clean_ref.apply_change(&d_extra_bytes).unwrap();
    clean_ref.apply_change(&valid_bytes).unwrap();
    let expected_hash = clean_ref.state_hash().unwrap();
    assert_eq!(clean_ref.visible_text(root_text), "!");
    assert_eq!(
        clean_ref
            .graph()
            .canonical_quarantined()
            .collect::<Vec<_>>(),
        Vec::<ChangeId>::new()
    );

    for want_invalid_lower in [true, false] {
        let ord_label = if want_invalid_lower { "I < V" } else { "V < I" };
        let invalid_rec = (0u32..4096)
            .map(|nonce| {
                ChangeRecord::from_body(
                    ChangeBody::new(ChangeBodyInit {
                        document_id: doc_id,
                        scope_id,
                        actor_id: equiv_actor,
                        actor_sequence: 1,
                        dependencies: vec![d_base.change_id, d_extra_rec.id()],
                        transaction_id: TransactionId::from_bytes([0x02; 16]),
                        metadata: ChangeMetadata {
                            intent_label: Some(format!("invalid-unready-{nonce}")),
                            ..ChangeMetadata::default()
                        },
                        operations: vec![set_op(heading, "level", None, MarkValue::Set(i(99)))],
                    })
                    .unwrap(),
                )
                .unwrap()
            })
            .find(|cand| {
                if want_invalid_lower {
                    cand.id() < valid_rec.id()
                } else {
                    cand.id() > valid_rec.id()
                }
            })
            .expect("found deterministic ChangeId ordering");
        let invalid_bytes = invalid_rec.canonical_bytes().to_vec();

        let items = [
            d_base.outbound_change.as_slice(),
            d_extra_bytes.as_slice(),
            invalid_bytes.as_slice(),
            valid_bytes.as_slice(),
        ];

        for order in PERMS_4 {
            for mode in ["patch", "silent", "batch"] {
                let mut replica = runtime(0x81);
                for idx in order {
                    match mode {
                        "patch" => {
                            let _ = replica.apply_change(items[idx]);
                        }
                        "silent" => {
                            let _ = replica.apply_change_silent_deferred_hash(items[idx]);
                        }
                        "batch" => {
                            let rec = Arc::new(ChangeRecord::decode(items[idx]).unwrap());
                            let mut batch = replica.begin_silent_record_batch();
                            if batch.apply(rec).is_ok() {
                                batch.commit();
                            }
                        }
                        _ => unreachable!(),
                    }
                }
                let ctx = format!("24-perm {ord_label} order {order:?} mode {mode}");
                assert_eq!(replica.visible_text(root_text), "!", "{ctx}: visible text");
                assert_eq!(
                    replica.graph().canonical_quarantined().collect::<Vec<_>>(),
                    Vec::<ChangeId>::new(),
                    "{ctx}: canonical_quarantined must be empty"
                );
                assert_eq!(
                    replica.state_hash().unwrap(),
                    expected_hash,
                    "{ctx}: state_hash"
                );
            }
        }
    }
}

#[test]
fn self_referential_fork_and_invalid_pending_child_on_fork_winner_replacement() {
    use collab_types::{AtomRef, TextInsertRun};

    let mut author = runtime(0x11);
    let doc_id = author.document_id();
    let scope_id = author.scope_id();
    let d_base = author
        .transact(
            TransactionMetadata::default(),
            &[
                create_official("core.heading", Some(1)),
                Command::CreateRootText,
            ],
        )
        .unwrap();
    let heading = match &d_base.created[0] {
        CreatedIdentity::Component(id) => *id,
        other => panic!("expected heading component, got {other:?}"),
    };
    let root_text = d_base
        .created
        .iter()
        .find_map(|item| match item {
            CreatedIdentity::RootText(id) => Some(*id),
            _ => None,
        })
        .expect("expected root text");

    // 1. Self-referential fork candidate X at (E, 1) that lists V at (E, 1) in dependencies.
    let equiv_actor = ActorId::from_bytes([0xea; 16]);
    let v_rec = ChangeRecord::from_body(
        ChangeBody::new(ChangeBodyInit {
            document_id: doc_id,
            scope_id,
            actor_id: equiv_actor,
            actor_sequence: 1,
            dependencies: vec![d_base.change_id],
            transaction_id: TransactionId::from_bytes([0x01; 16]),
            metadata: ChangeMetadata {
                intent_label: Some("valid-v".into()),
                ..ChangeMetadata::default()
            },
            operations: vec![Operation::TextInsertRun(
                TextInsertRun::new(root_text, AtomRef::Start, AtomRef::End, "V").unwrap(),
            )],
        })
        .unwrap(),
    )
    .unwrap();
    let v_bytes = v_rec.canonical_bytes().to_vec();

    let mut expected_v = runtime(0x82);
    expected_v.apply_change(&d_base.outbound_change).unwrap();
    expected_v.apply_change(&v_bytes).unwrap();
    let expected_v_hash = expected_v.state_hash().unwrap();

    for want_x_lower in [true, false] {
        let x_rec = (0u32..4096)
            .map(|nonce| {
                ChangeRecord::from_body(
                    ChangeBody::new(ChangeBodyInit {
                        document_id: doc_id,
                        scope_id,
                        actor_id: equiv_actor,
                        actor_sequence: 1,
                        dependencies: vec![d_base.change_id, v_rec.id()],
                        transaction_id: TransactionId::from_bytes([0x02; 16]),
                        metadata: ChangeMetadata {
                            intent_label: Some(format!("self-dep-{nonce}")),
                            ..ChangeMetadata::default()
                        },
                        operations: vec![Operation::TextInsertRun(
                            TextInsertRun::new(root_text, AtomRef::Start, AtomRef::End, "X")
                                .unwrap(),
                        )],
                    })
                    .unwrap(),
                )
                .unwrap()
            })
            .find(|cand| {
                if want_x_lower {
                    cand.id() < v_rec.id()
                } else {
                    cand.id() > v_rec.id()
                }
            })
            .expect("found deterministic X ChangeId ordering");
        let x_bytes = x_rec.canonical_bytes().to_vec();
        let items = [
            d_base.outbound_change.as_slice(),
            v_bytes.as_slice(),
            x_bytes.as_slice(),
        ];

        for order in PERMUTATIONS {
            for mode in ["patch", "silent", "batch"] {
                let mut replica = runtime(0x83);
                for idx in order {
                    match mode {
                        "patch" => {
                            let _ = replica.apply_change(items[idx]);
                        }
                        "silent" => {
                            let _ = replica.apply_change_silent_deferred_hash(items[idx]);
                        }
                        "batch" => {
                            let rec = Arc::new(ChangeRecord::decode(items[idx]).unwrap());
                            let mut batch = replica.begin_silent_record_batch();
                            if batch.apply(rec).is_ok() {
                                batch.commit();
                            }
                        }
                        _ => unreachable!(),
                    }
                }
                let ctx = format!("self-dep x_lower={want_x_lower} order={order:?} mode={mode}");
                assert!(
                    replica.graph().accepted().contains_key(&v_rec.id()),
                    "{ctx}: V must remain accepted"
                );
                assert_eq!(
                    replica.graph().canonical_quarantined().collect::<Vec<_>>(),
                    Vec::<ChangeId>::new(),
                    "{ctx}: canonical_quarantined must be empty"
                );
                assert_eq!(replica.state_hash().unwrap(), expected_v_hash, "{ctx}");
            }
        }
    }

    // 2. Invalid pending child K_bad waiting on lower valid fork winner V_low replacing V_high.
    let fork_actor = ActorId::from_bytes([0xeb; 16]);
    let make_valid = |label: &str, ch: &str| {
        ChangeRecord::from_body(
            ChangeBody::new(ChangeBodyInit {
                document_id: doc_id,
                scope_id,
                actor_id: fork_actor,
                actor_sequence: 1,
                dependencies: vec![d_base.change_id],
                transaction_id: TransactionId::from_bytes([0x05; 16]),
                metadata: ChangeMetadata {
                    intent_label: Some(label.into()),
                    ..ChangeMetadata::default()
                },
                operations: vec![Operation::TextInsertRun(
                    TextInsertRun::new(root_text, AtomRef::Start, AtomRef::End, ch).unwrap(),
                )],
            })
            .unwrap(),
        )
        .unwrap()
    };
    let f1 = make_valid("fork-1", "L");
    let f2 = make_valid("fork-2", "H");
    let (v_low, v_high) = if f1.id() < f2.id() {
        (f1, f2)
    } else {
        (f2, f1)
    };

    let k_bad = ChangeRecord::from_body(
        ChangeBody::new(ChangeBodyInit {
            document_id: doc_id,
            scope_id,
            actor_id: ActorId::from_bytes([0x66; 16]),
            actor_sequence: 1,
            dependencies: vec![v_low.id()],
            transaction_id: TransactionId::from_bytes([0x66; 16]),
            metadata: ChangeMetadata::default(),
            operations: vec![set_op(heading, "level", None, MarkValue::Set(i(99)))],
        })
        .unwrap(),
    )
    .unwrap();

    let mut clean_fork_ref = runtime(0x84);
    clean_fork_ref
        .apply_change(&d_base.outbound_change)
        .unwrap();
    clean_fork_ref
        .apply_change(v_low.canonical_bytes())
        .unwrap();
    clean_fork_ref
        .apply_change(v_high.canonical_bytes())
        .unwrap();
    let expected_fork_hash = clean_fork_ref.state_hash().unwrap();

    for mode in ["patch", "silent", "batch"] {
        let mut replica = runtime(0x85);
        for bytes in [
            d_base.outbound_change.as_slice(),
            v_high.canonical_bytes(),
            k_bad.canonical_bytes(),
            v_low.canonical_bytes(),
        ] {
            match mode {
                "patch" => {
                    replica.apply_change(bytes).unwrap();
                }
                "silent" => {
                    replica.apply_change_silent_deferred_hash(bytes).unwrap();
                }
                "batch" => {
                    let rec = Arc::new(ChangeRecord::decode(bytes).unwrap());
                    let mut batch = replica.begin_silent_record_batch();
                    batch.apply(rec).unwrap();
                    batch.commit();
                }
                _ => unreachable!(),
            }
        }
        assert!(
            replica.graph().accepted().contains_key(&v_low.id()),
            "{mode}: V_low must replace V_high"
        );
        assert!(
            !replica.graph().accepted().contains_key(&v_high.id()),
            "{mode}: V_high must be evicted"
        );
        assert!(
            replica.graph().quarantined().contains(&k_bad.id()),
            "{mode}: K_bad must be semantically quarantined"
        );
        assert_eq!(
            replica.graph().canonical_quarantined().collect::<Vec<_>>(),
            vec![v_high.id()],
            "{mode}: only V_high belongs in canonical_quarantined"
        );
        assert_eq!(replica.state_hash().unwrap(), expected_fork_hash, "{mode}");
    }
}
