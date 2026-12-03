//! RM4.6 P5 (audit CO5): the change graph is staged through savepoints, so a remote apply and a batch
//! no longer clone it. The cost is proven by deterministic counters (graph clones and whole-graph
//! undo copies, never timings), and the atomicity is proven by comparing the graph field by field
//! before and after every refused change (`ChangeGraph::debug_state_equal`).

use super::p3_cost::{document, insert, measured, middle, remote_change, Document};
use super::p3_differential::{
    base_document, body_of, bytes_of, invalid_operation, owned_texts, template_change,
    INVALID_KINDS,
};
use super::*;
use crate::counters::{self, CostCounts};
use collab_history::{ChangeBodyInit, ChangeRecord};
use std::sync::Arc;

/// The three ways that a remote change reaches a runtime.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Path {
    Patch,
    Silent,
    Batch,
}

const PATHS: [Path; 3] = [Path::Patch, Path::Silent, Path::Batch];

/// Delivers `bytes` through `path`. A batch that refuses is dropped without a commit, which is how
/// the relay behaves.
fn deliver(runtime: &mut DocumentRuntime, path: Path, bytes: &[u8]) -> Result<()> {
    match path {
        Path::Patch => runtime.apply_change_deferred_hash(bytes).map(|_| ()),
        Path::Silent => runtime.apply_change_silent_deferred_hash(bytes).map(|_| ()),
        Path::Batch => {
            let record = Arc::new(ChangeRecord::decode(bytes)?);
            let mut batch = runtime.begin_silent_record_batch();
            let applied = batch.apply(record);
            if applied.is_ok() {
                batch.commit();
            }
            applied.map(|_| ())
        }
    }
}

/// A document of `blocks` blocks whose graph holds at least `changes` accepted changes.
fn history(blocks: usize, changes: usize) -> Document {
    let mut document = document(blocks);
    let text_id = middle(&document);
    while document.runtime.graph().accepted().len() < changes {
        document
            .runtime
            .transact_deferred_hash(TransactionMetadata::default(), &[insert(text_id, "k")])
            .unwrap();
    }
    document
}

/// The counters of one remote single-insert apply on each path.
fn remote_insert_costs(document: &mut Document) -> [(Path, CostCounts); 3] {
    let text_id = middle(document);
    let mut costs = Vec::new();
    for path in PATHS {
        let change = remote_change(document, text_id);
        let (_, counts) = measured(|| deliver(&mut document.runtime, path, &change).unwrap());
        assert!(
            !document.runtime.graph().is_staging(),
            "{path:?}: no journal outlives the apply"
        );
        costs.push((path, counts));
    }
    costs.try_into().unwrap()
}

/// Test 6a: a remote single insert clones no graph and copies no journal, at 100 and at 10,000
/// changes of history and at 10 and 1,000 blocks. Before P5 each of the three paths cloned the graph
/// once (the sandbox clone, a copy of about fifteen BTreeMap spines, O(history)).
#[test]
fn a_remote_insert_clones_no_graph_and_copies_no_journal_at_any_history_size() {
    for (blocks, changes) in [(10, 100), (1_000, 10_000)] {
        let mut document = history(blocks, changes);
        let accepted = document.runtime.graph().accepted().len();
        assert!(accepted >= changes, "{accepted} accepted changes");
        for (path, counts) in remote_insert_costs(&mut document) {
            println!(
                "{path:?} at {accepted} changes and {blocks} blocks: graph clones {}, full undo copies {}",
                counts.graph_clones, counts.graph_full_undo_copies
            );
            assert_eq!(
                counts.graph_clones, 0,
                "{path:?} at {changes} changes: graph clones"
            );
            assert_eq!(
                counts.graph_full_undo_copies, 0,
                "{path:?} at {changes} changes: whole-graph undo copies"
            );
            assert_eq!(counts.runtime_clones, 0);
        }
    }
}

/// An actor fork and a refused promotion, on a small document: each is a rare whole-graph mutation
/// that takes exactly one full copy on every path, whatever the history.
#[test]
fn a_quarantining_remote_apply_takes_exactly_the_full_copies_of_the_rare_mutators() {
    let base = base_document("0000000000000000000000000000000a");
    let document_id = base.document_id();
    let scope_id = base.scope_id();
    let heads: Vec<ChangeId> = base.graph().version().heads.iter().copied().collect();
    let forger = actor("00000000000000000000000000000f0f");
    let fork = |nonce: u8| {
        let bytes = bytes_of(ChangeBodyInit {
            document_id,
            scope_id,
            actor_id: forger,
            actor_sequence: 1,
            dependencies: heads.clone(),
            transaction_id: TransactionId::from_bytes([nonce; 16]),
            metadata: collab_types::ChangeMetadata::default(),
            operations: vec![Operation::MergeBarrier],
        });
        (ChangeRecord::decode(&bytes).unwrap().id(), bytes)
    };
    let mut forks = [fork(1), fork(2)];
    forks.sort_by_key(|candidate| candidate.0);
    let [low, high] = forks;

    // A change that waits for a dependency and is refused when the dependency promotes it.
    let mut donor = base.clone();
    donor.set_actor(actor("00000000000000000000000000000d0d"));
    let dependency = donor
        .transact(
            TransactionMetadata::default(),
            &[Command::InsertText {
                text_id: owned_texts(&base)[0],
                scalar_index: 0,
                text: "d".into(),
            }],
        )
        .unwrap();
    let (_, invalid) = invalid_operation(0, &base, actor("00000000000000000000000000000e0e"));
    let refused = bytes_of(ChangeBodyInit {
        document_id,
        scope_id,
        actor_id: actor("00000000000000000000000000000e0e"),
        actor_sequence: 1,
        dependencies: vec![dependency.change_id],
        transaction_id: TransactionId::default(),
        metadata: collab_types::ChangeMetadata::default(),
        operations: vec![invalid],
    });

    for path in PATHS {
        // The lower fork arrives after the higher one has been accepted: it replaces the winner.
        let mut runtime = base.clone();
        deliver(&mut runtime, path, &high.1).unwrap();
        let before = runtime.graph().clone();
        let (_, counts) = measured(|| deliver(&mut runtime, path, &low.1).unwrap());
        println!(
            "{path:?}: fork replacement: graph clones {}, full undo copies {}",
            counts.graph_clones, counts.graph_full_undo_copies
        );
        assert_eq!(
            counts.graph_full_undo_copies, 1,
            "{path:?}: a fork replacement takes one full copy"
        );
        assert!(
            !runtime.graph().debug_state_equal(&before),
            "{path:?}: the replacement changed the graph"
        );
        assert!(runtime.graph().accepted().contains_key(&low.0));
        assert!(runtime.graph().quarantined().contains(&high.0));
        assert!(!runtime.graph().is_staging());

        // The higher fork arrives after the lower one: it is quarantined.
        let mut runtime = base.clone();
        deliver(&mut runtime, path, &low.1).unwrap();
        let (_, counts) = measured(|| deliver(&mut runtime, path, &high.1).unwrap());
        println!(
            "{path:?}: fork loser: graph clones {}, full undo copies {}",
            counts.graph_clones, counts.graph_full_undo_copies
        );
        assert_eq!(
            counts.graph_full_undo_copies, 1,
            "{path:?}: a fork loser takes one full copy"
        );
        assert!(runtime.graph().quarantined().contains(&high.0));
        assert!(!runtime.graph().is_staging());

        // The refused change waits, then its dependency arrives and the promotion is refused.
        let mut runtime = base.clone();
        let (_, counts) = measured(|| deliver(&mut runtime, path, &refused).unwrap());
        assert_eq!(
            counts.graph_full_undo_copies, 0,
            "{path:?}: a waiting change takes no copy"
        );
        assert_eq!(runtime.graph().pending().len(), 1);
        let (_, counts) =
            measured(|| deliver(&mut runtime, path, &dependency.outbound_change).unwrap());
        println!(
            "{path:?}: refused promotion: graph clones {}, full undo copies {}",
            counts.graph_clones, counts.graph_full_undo_copies
        );
        assert_eq!(
            counts.graph_full_undo_copies, 1,
            "{path:?}: a refused promotion takes one full copy"
        );
        assert!(runtime.graph().pending().is_empty());
        assert_eq!(runtime.graph().quarantined().len(), 1);
        assert!(runtime
            .graph()
            .accepted()
            .contains_key(&dependency.change_id));
        assert!(!runtime.graph().is_staging());
    }
}

/// Test 8: a remote change that is refused leaves the graph exactly as it was, field by field, at
/// every stage of its admission: semantically invalid at each operation index, a missing
/// predecessor, and the pending and frontier limits.
#[test]
fn a_refused_remote_change_leaves_the_graph_exactly_as_it_was() {
    let base = base_document("0000000000000000000000000000000a");
    let mut refused = 0usize;

    // Semantically invalid at operation index i (the change is admitted by the graph, then fails
    // while it is applied): 9 invalid kinds at the indexes 0 to 3, and appended at index 4, on a
    // template that places first and on one that places last.
    for placement_first in [false, true] {
        let template = template_change(&base, placement_first);
        let init = body_of(&template);
        let forger = init.actor_id;
        for index in 0..=4 {
            for kind in 0..INVALID_KINDS {
                let (name, invalid) = invalid_operation(kind, &base, forger);
                let mut forged = init.clone();
                forged.metadata = collab_types::ChangeMetadata::default();
                if index < 4 {
                    forged.operations[index] = invalid;
                } else {
                    forged.operations.push(invalid);
                }
                let bytes = bytes_of(forged);
                for path in PATHS {
                    let mut runtime = base.clone();
                    let before = runtime.graph().clone();
                    let hash = runtime.state_hash().unwrap();
                    let result = deliver(&mut runtime, path, &bytes);
                    assert!(result.is_err(), "{path:?}: {name} at index {index}");
                    refused += 1;
                    assert!(
                        runtime.graph().debug_state_equal(&before),
                        "{path:?}: {name} at index {index} changed the graph: {:?}",
                        runtime.graph().state_difference(&before)
                    );
                    assert!(!runtime.graph().is_staging());
                    assert_eq!(runtime.state_hash().unwrap(), hash);
                }
            }
        }
    }
    assert_eq!(refused, 2 * 5 * INVALID_KINDS * PATHS.len());

    // A missing predecessor: a change at sequence 2 that omits the dependency on the sequence 1 of
    // its actor, which the graph knows.
    let mut donor = base.clone();
    donor.set_actor(actor("00000000000000000000000000000d0d"));
    let text_id = owned_texts(&base)[0];
    let first = donor
        .transact(
            TransactionMetadata::default(),
            &[Command::InsertText {
                text_id,
                scalar_index: 0,
                text: "a".into(),
            }],
        )
        .unwrap();
    let second = donor
        .transact(
            TransactionMetadata::default(),
            &[Command::InsertText {
                text_id,
                scalar_index: 0,
                text: "b".into(),
            }],
        )
        .unwrap();
    let mut init = body_of(&second.outbound_change);
    init.dependencies = base.graph().version().heads.iter().copied().collect();
    let skipping = bytes_of(init);
    for path in PATHS {
        let mut runtime = base.clone();
        deliver(&mut runtime, path, &first.outbound_change).unwrap();
        let before = runtime.graph().clone();
        let result = deliver(&mut runtime, path, &skipping);
        assert!(
            matches!(result, Err(CollabError::Structural(_))),
            "{path:?}: {result:?}"
        );
        assert!(runtime.graph().debug_state_equal(&before));
        assert!(!runtime.graph().is_staging());
    }

    // The pending count: the second waiting change is over the limit.
    let waiting = |nonce: u8| {
        bytes_of(ChangeBodyInit {
            document_id: base.document_id(),
            scope_id: base.scope_id(),
            actor_id: actor("00000000000000000000000000000c0c"),
            actor_sequence: u64::from(nonce),
            dependencies: vec![ChangeId::from_bytes([nonce; 32])],
            transaction_id: TransactionId::from_bytes([nonce; 16]),
            metadata: collab_types::ChangeMetadata::default(),
            operations: vec![Operation::MergeBarrier],
        })
    };
    let other_waiting = bytes_of(ChangeBodyInit {
        actor_id: actor("00000000000000000000000000000c1c"),
        ..body_of(&waiting(2))
    });
    for path in PATHS {
        let mut runtime = base.clone().with_config(RuntimeConfig {
            max_pending_changes: 1,
            ..RuntimeConfig::default()
        });
        deliver(&mut runtime, path, &waiting(1)).unwrap();
        let before = runtime.graph().clone();
        let result = deliver(&mut runtime, path, &other_waiting);
        assert!(
            matches!(
                result,
                Err(CollabError::LimitExceeded {
                    limit: LimitKind::PendingChanges,
                    ..
                })
            ),
            "{path:?}: {result:?}"
        );
        assert!(runtime.graph().debug_state_equal(&before));
        assert_eq!(runtime.graph().pending().len(), 1);
        assert!(!runtime.graph().is_staging());
    }

    // A late pending promotion limit failure rolls back the accepted parent and keeps the pending child.
    let heads: Vec<ChangeId> = base.graph().version().heads.iter().copied().collect();
    let parent_bytes = bytes_of(ChangeBodyInit {
        document_id: base.document_id(),
        scope_id: base.scope_id(),
        actor_id: actor("00000000000000000000000000000b01"),
        actor_sequence: 1,
        dependencies: heads,
        transaction_id: TransactionId::from_bytes([7; 16]),
        metadata: collab_types::ChangeMetadata::default(),
        operations: vec![Operation::MergeBarrier],
    });
    let parent_id = ChangeRecord::decode(&parent_bytes).unwrap().id();
    let two_op_child = bytes_of(ChangeBodyInit {
        document_id: base.document_id(),
        scope_id: base.scope_id(),
        actor_id: actor("00000000000000000000000000000b02"),
        actor_sequence: 1,
        dependencies: vec![parent_id],
        transaction_id: TransactionId::from_bytes([8; 16]),
        metadata: collab_types::ChangeMetadata::default(),
        operations: vec![Operation::MergeBarrier, Operation::MergeBarrier],
    });
    for path in PATHS {
        let mut runtime = base.clone();
        deliver(&mut runtime, path, &two_op_child).unwrap();
        let mut runtime = runtime.with_config(RuntimeConfig {
            max_operations_per_change: 1,
            ..RuntimeConfig::default()
        });
        let before = runtime.graph().clone();
        let result = deliver(&mut runtime, path, &parent_bytes);
        assert!(
            matches!(
                result,
                Err(CollabError::LimitExceeded {
                    limit: LimitKind::OperationsPerChange,
                    actual: 2,
                    maximum: 1,
                })
            ),
            "{path:?}: {result:?}"
        );
        assert!(runtime.graph().debug_state_equal(&before));
        assert!(!runtime.graph().is_staging());
    }
}

/// A batch holds one savepoint for its whole life: a commit keeps every record, and a drop (or a
/// refused record followed by a drop) returns the graph to its state before the batch, field by
/// field.
#[test]
fn a_batch_commits_or_rolls_back_the_whole_graph() {
    let base = base_document("0000000000000000000000000000000a");
    let text_id = owned_texts(&base)[0];
    let mut donor = base.clone();
    donor.set_actor(actor("00000000000000000000000000000d0d"));
    let changes: Vec<Vec<u8>> = (0..4)
        .map(|index| {
            donor
                .transact(
                    TransactionMetadata::default(),
                    &[Command::InsertText {
                        text_id,
                        scalar_index: 0,
                        text: format!("{index}"),
                    }],
                )
                .unwrap()
                .outbound_change
        })
        .collect();
    let records: Vec<Arc<ChangeRecord>> = changes
        .iter()
        .map(|bytes| Arc::new(ChangeRecord::decode(bytes).unwrap()))
        .collect();

    // A dropped batch (out of order, so that some records wait and then promote) restores the graph.
    let mut runtime = base.clone();
    let before = runtime.graph().clone();
    {
        let mut batch = runtime.begin_silent_record_batch();
        for record in [&records[2], &records[3], &records[0], &records[1]] {
            batch.apply(Arc::clone(record)).unwrap();
        }
        assert!(batch.contains_change(&records[3].id()));
    }
    assert!(runtime.graph().debug_state_equal(&before));
    assert!(!runtime.graph().is_staging());
    assert_eq!(
        runtime.state_hash().unwrap(),
        base.clone().state_hash().unwrap()
    );

    // The same batch committed equals the changes applied one by one.
    let mut committed = base.clone();
    {
        let mut batch = committed.begin_silent_record_batch();
        for record in [&records[2], &records[3], &records[0], &records[1]] {
            batch.apply(Arc::clone(record)).unwrap();
        }
        batch.commit();
    }
    let mut sequential = base.clone();
    for change in &changes {
        sequential
            .apply_change_silent_deferred_hash(change)
            .unwrap();
    }
    assert!(committed
        .graph()
        .accepted()
        .keys()
        .eq(sequential.graph().accepted().keys()));
    assert!(committed.graph().pending().is_empty());
    assert!(!committed.graph().is_staging());
    assert_eq!(
        committed.state_hash().unwrap(),
        sequential.state_hash().unwrap()
    );

    // A refused record poisons the batch: after the drop the graph is as it was, even though the
    // records before it had been applied inside the batch.
    let (_, invalid) = invalid_operation(0, &base, actor("00000000000000000000000000000e0e"));
    let refused = Arc::new(
        ChangeRecord::decode(&bytes_of(ChangeBodyInit {
            document_id: base.document_id(),
            scope_id: base.scope_id(),
            actor_id: actor("00000000000000000000000000000e0e"),
            actor_sequence: 1,
            dependencies: base.graph().version().heads.iter().copied().collect(),
            transaction_id: TransactionId::default(),
            metadata: collab_types::ChangeMetadata::default(),
            operations: vec![invalid],
        }))
        .unwrap(),
    );
    let mut runtime = base.clone();
    let before = runtime.graph().clone();
    {
        let mut batch = runtime.begin_silent_record_batch();
        batch.apply(Arc::clone(&records[0])).unwrap();
        batch.apply(Arc::clone(&records[1])).unwrap();
        assert!(batch.apply(refused).is_err());
    }
    assert!(runtime.graph().debug_state_equal(&before));
    assert!(!runtime.graph().is_staging());

    // A batch of duplicates only changes nothing and does not stage past its life.
    let mut runtime = base.clone();
    runtime
        .apply_change_silent_deferred_hash(&changes[0])
        .unwrap();
    let before = runtime.graph().clone();
    {
        let mut batch = runtime.begin_silent_record_batch();
        batch.apply(Arc::clone(&records[0])).unwrap();
        batch.commit();
    }
    assert!(runtime.graph().debug_state_equal(&before));
    assert!(!runtime.graph().is_staging());
}

/// The local-acceptance probe (a local change that waits on remote pending dependencies) ingests the
/// record into the graph and always rolls it back.
#[test]
fn the_local_acceptance_probe_leaves_the_graph_as_it_was() {
    let base = base_document("0000000000000000000000000000000a");
    let mut runtime = base.clone();
    let missing = ChangeId::from_bytes([0x66; 32]);
    let waiting = bytes_of(ChangeBodyInit {
        document_id: base.document_id(),
        scope_id: base.scope_id(),
        actor_id: actor("00000000000000000000000000000c0c"),
        actor_sequence: 1,
        dependencies: vec![missing],
        transaction_id: TransactionId::default(),
        metadata: collab_types::ChangeMetadata::default(),
        operations: vec![Operation::MergeBarrier],
    });
    runtime.apply_change_silent_deferred_hash(&waiting).unwrap();
    assert_eq!(runtime.graph().pending().len(), 1);
    let before = runtime.graph().clone();
    // A local commit while a remote change is pending goes through the probe.
    let text_id = owned_texts(&base)[0];
    let text_before = runtime.visible_text(text_id);
    counters::reset();
    let committed = runtime
        .transact_deferred_hash(
            TransactionMetadata::default(),
            &[Command::InsertText {
                text_id,
                scalar_index: 0,
                text: "x".into(),
            }],
        )
        .unwrap();
    let counts = counters::read();
    // The probe left the record out of the graph, so the commit applied it for real: its text is in
    // the stores and its patches were reported (a probe that kept the record would turn the commit
    // into a duplicate that applies nothing).
    assert_eq!(runtime.visible_text(text_id), format!("x{text_before}"));
    assert!(!committed.patches.is_empty());
    assert!(runtime.graph().record(&committed.change_id).is_some());
    assert_eq!(counts.graph_clones, 0, "the probe copies no graph");
    assert_eq!(counts.graph_full_undo_copies, 0);
    assert!(!runtime.graph().is_staging());
    assert_eq!(runtime.graph().pending().len(), 1);
    assert_eq!(
        runtime.graph().accepted().len(),
        before.accepted().len() + 1,
        "the local change was accepted once, not twice"
    );
}

/// The patches that the rebuild arms of a remote apply report, recomputed outside the apply from
/// clones of the runtime: the state before the call has its placement derived under the graph before
/// the call, the state after under the graph after (the two-graph read that the old sandbox clone
/// made trivial, and that `ChangeGraph::clone_as_of` now serves).
fn rebuild_diff(before: &DocumentRuntime, after: &DocumentRuntime) -> Vec<Patch> {
    let placement = crate::apply::rebuild_placement(
        before.scope_id(),
        (before.graph(), before.materialized_refs()),
        (after.graph(), after.materialized_refs()),
    )
    .unwrap();
    crate::patches::diff_materialized_to_patches(
        before.materialized_refs(),
        after.materialized_refs(),
        placement.as_ref().map(|(left, right)| (left, right)),
        (before.graph(), after.graph()),
    )
    .unwrap()
}

/// The rare arms of the patch path read the graph as it was before the call (R1, R2, and R4 of the
/// failure list): a fork replacing an accepted winner that had placed a block, a waiting fork that
/// has already replaced the winner, and a promoted change that is refused after a placement. Each
/// reports the patches of the diff between the state before and after, with the placement of the
/// state before derived under the graph before.
#[test]
fn the_rare_arms_derive_the_state_before_under_the_graph_before() {
    let base = base_document("0000000000000000000000000000000a");
    let forger = actor("00000000000000000000000000000f0f");
    let blocks = base.text_block_order().unwrap();
    let text_id = owned_texts(&base)[0];
    let placing = |origin: &str| {
        let mut donor = base.clone();
        donor.set_actor(forger);
        donor
            .transact(
                TransactionMetadata {
                    origin: origin.into(),
                    ..TransactionMetadata::default()
                },
                &[Command::MoveComponent {
                    component_id: blocks[2],
                    target: PlacementTarget::ScopeRoot,
                    before: BlockRef::Start,
                    after: BlockRef::Component(blocks[0]),
                }],
            )
            .unwrap()
            .outbound_change
    };
    let editing = |origin: &str| {
        let mut donor = base.clone();
        donor.set_actor(forger);
        donor
            .transact(
                TransactionMetadata {
                    origin: origin.into(),
                    ..TransactionMetadata::default()
                },
                &[Command::InsertText {
                    text_id,
                    scalar_index: 0,
                    text: "L".into(),
                }],
            )
            .unwrap()
            .outbound_change
    };
    let id_of = |bytes: &[u8]| ChangeRecord::decode(bytes).unwrap().id();
    // The placing change is the higher fork (it is accepted first and then replaced): the lowest of
    // 16 editing variants against the highest of 16 placing variants.
    let low = (0..16)
        .map(|nonce| editing(&format!("low-{nonce}")))
        .min_by_key(|candidate| id_of(candidate))
        .unwrap();
    let high = (0..16)
        .map(|nonce| placing(&format!("high-{nonce}")))
        .max_by_key(|candidate| id_of(candidate))
        .unwrap();
    assert!(id_of(&low) < id_of(&high));
    assert_eq!(body_of(&low).actor_sequence, body_of(&high).actor_sequence);

    // A dependency that the waiting fork names; when it arrives, `settle_ready_pending_forks`
    // replaces the accepted placing winner under `graph_before`.
    let missing_change = bytes_of(ChangeBodyInit {
        document_id: base.document_id(),
        scope_id: base.scope_id(),
        actor_id: actor("00000000000000000000000000000606"),
        actor_sequence: 1,
        dependencies: base.graph().version().heads.iter().copied().collect(),
        transaction_id: TransactionId::from_bytes([0x66; 16]),
        metadata: collab_types::ChangeMetadata::default(),
        operations: vec![Operation::MergeBarrier],
    });
    let missing = id_of(&missing_change);
    let waiting_low = (0..16)
        .map(|nonce| {
            let mut init = body_of(&editing(&format!("waiting-{nonce}")));
            init.dependencies.push(missing);
            init.dependencies.sort();
            bytes_of(init)
        })
        .min_by_key(|candidate| id_of(candidate))
        .unwrap();
    assert!(
        id_of(&waiting_low) < id_of(&high),
        "the waiting fork is the lower one"
    );

    // 1. A ready lower fork replaces the accepted placing winner (the Accepted rebuild arm).
    let mut runtime = base.clone();
    runtime.apply_change_deferred_hash(&high).unwrap();
    let before = runtime.clone();
    let order_before = runtime.text_block_order().unwrap();
    let result = runtime.apply_change_deferred_hash(&low).unwrap();
    assert_ne!(
        order_before,
        runtime.text_block_order().unwrap(),
        "the move was undone"
    );
    assert!(!result.patches.is_empty());
    assert_eq!(result.patches, rebuild_diff(&before, &runtime));
    assert!(!runtime.graph().is_staging());

    // 2. A waiting lower fork defers replacement while unready, then replaces the winner on
    // dependency arrival (the `settle_ready_pending_forks` rebuild arm).
    let mut runtime = base.clone();
    runtime.apply_change_deferred_hash(&high).unwrap();
    let before_pending = runtime.clone();
    let pending_result = runtime.apply_change_deferred_hash(&waiting_low).unwrap();
    assert_eq!(pending_result.pending_changes, 1);
    assert!(pending_result.patches.is_empty());
    assert_eq!(
        before_pending.text_block_order().unwrap(),
        runtime.text_block_order().unwrap(),
        "unready lower fork keeps the winner's placement until dependencies arrive"
    );
    assert!(!runtime.graph().is_staging());
    let before = runtime.clone();
    let result = runtime.apply_change_deferred_hash(&missing_change).unwrap();
    assert_eq!(result.pending_changes, 0);
    assert_ne!(
        before.text_block_order().unwrap(),
        runtime.text_block_order().unwrap(),
        "the winner's placement is gone once the waiting fork settles"
    );
    assert_eq!(result.patches, rebuild_diff(&before, &runtime));
    assert!(!runtime.graph().is_staging());

    // 3. A promoted change is refused after a placement (the Quarantined promotion arm): the donor's
    // move applies, then the forged change that waited for it fails and is quarantined.
    let mut donor = base.clone();
    donor.set_actor(actor("00000000000000000000000000000d0d"));
    let moved = donor
        .transact(
            TransactionMetadata::default(),
            &[Command::MoveComponent {
                component_id: blocks[2],
                target: PlacementTarget::ScopeRoot,
                before: BlockRef::Start,
                after: BlockRef::Component(blocks[0]),
            }],
        )
        .unwrap();
    let (_, invalid) = invalid_operation(0, &base, actor("00000000000000000000000000000e0e"));
    let refused = bytes_of(ChangeBodyInit {
        document_id: base.document_id(),
        scope_id: base.scope_id(),
        actor_id: actor("00000000000000000000000000000e0e"),
        actor_sequence: 1,
        dependencies: vec![moved.change_id],
        transaction_id: TransactionId::default(),
        metadata: collab_types::ChangeMetadata::default(),
        operations: vec![invalid],
    });
    let mut runtime = base.clone();
    runtime.apply_change_deferred_hash(&refused).unwrap();
    let before = runtime.clone();
    let result = runtime
        .apply_change_deferred_hash(&moved.outbound_change)
        .unwrap();
    assert_eq!(
        runtime.graph().quarantined().len(),
        1,
        "the forged change is quarantined"
    );
    assert!(!result.patches.is_empty());
    assert_eq!(result.patches, rebuild_diff(&before, &runtime));
    assert!(!runtime.graph().is_staging());
}

/// A fork replacing a placing winner that was concurrent with another accepted placement of the same
/// block: the state before the call holds whichever move the tie-break chose, and its placement can
/// be derived correctly only under the graph that still holds the replaced winner (a graph without
/// it treats the winner's operations as following every accepted change, which can reverse the
/// tie-break). Both orders of the two actor identities are covered, so one of them makes the other
/// side win.
#[test]
fn a_replaced_placing_winner_concurrent_with_another_move_derives_under_the_graph_before() {
    let base = base_document("0000000000000000000000000000000a");
    let blocks = base.text_block_order().unwrap();
    let text_id = owned_texts(&base)[0];
    let id_of = |bytes: &[u8]| ChangeRecord::decode(bytes).unwrap().id();
    for (concurrent_hex, forger_hex) in [
        (
            "00000000000000000000000000000001",
            "000000000000000000000000000000ff",
        ),
        (
            "000000000000000000000000000000ff",
            "00000000000000000000000000000001",
        ),
    ] {
        let concurrent_actor = actor(concurrent_hex);
        let forger = actor(forger_hex);
        let author = |actor_id: ActorId, origin: &str, command: Command| {
            let mut donor = base.clone();
            donor.set_actor(actor_id);
            donor
                .transact(
                    TransactionMetadata {
                        origin: origin.into(),
                        ..TransactionMetadata::default()
                    },
                    &[command],
                )
                .unwrap()
                .outbound_change
        };
        // The concurrent move puts the block first; the winner's move puts it after the first block.
        let concurrent = author(
            concurrent_actor,
            "concurrent",
            Command::MoveComponent {
                component_id: blocks[2],
                target: PlacementTarget::ScopeRoot,
                before: BlockRef::Component(blocks[0]),
                after: BlockRef::Start,
            },
        );
        // The lowest of 16 editing variants and the highest of 16 placing variants: the placing
        // change is the higher fork whatever the identities hash to.
        let low = (0..16)
            .map(|nonce| {
                author(
                    forger,
                    &format!("low-{nonce}"),
                    Command::InsertText {
                        text_id,
                        scalar_index: 0,
                        text: "L".into(),
                    },
                )
            })
            .min_by_key(|candidate| id_of(candidate))
            .unwrap();
        let high = (0..16)
            .map(|nonce| {
                author(
                    forger,
                    &format!("high-{nonce}"),
                    Command::MoveComponent {
                        component_id: blocks[2],
                        target: PlacementTarget::ScopeRoot,
                        before: BlockRef::Start,
                        after: BlockRef::Component(blocks[0]),
                    },
                )
            })
            .max_by_key(|candidate| id_of(candidate))
            .unwrap();
        assert!(id_of(&low) < id_of(&high));

        let mut hashes = Vec::new();
        for path in PATHS {
            let mut runtime = base.clone();
            deliver(&mut runtime, path, &concurrent).unwrap();
            deliver(&mut runtime, path, &high).unwrap();
            let before = runtime.clone();
            // Only the patch path reports patches; the other two must reach the same final state.
            if path == Path::Patch {
                let result = runtime.apply_change_deferred_hash(&low).unwrap();
                assert_eq!(
                    result.patches,
                    rebuild_diff(&before, &runtime),
                    "{path:?}: concurrent {concurrent_hex}, forger {forger_hex}"
                );
            } else {
                deliver(&mut runtime, path, &low).unwrap();
            }
            // The replaced winner leaves no effect: the placement is the one of the concurrent move
            // alone, as on a replica that never saw the winner.
            let mut without = base.clone();
            deliver(&mut without, Path::Silent, &concurrent).unwrap();
            deliver(&mut without, Path::Silent, &low).unwrap();
            assert_eq!(
                runtime.text_block_order().unwrap(),
                without.text_block_order().unwrap(),
                "{path:?}: the replaced winner leaves no placement"
            );
            assert!(runtime.graph().quarantined().contains(&id_of(&high)));
            assert!(!runtime.graph().is_staging());
            hashes.push(runtime.state_hash().unwrap());
        }
        assert!(
            hashes.windows(2).all(|pair| pair[0] == pair[1]),
            "the three paths reach the same state: {hashes:?}"
        );
    }
}

/// A replaced winner that created a component, and a dependent change of the same actor that wrote
/// into it: both leave the accepted set with the replacement, and the state before the call (which
/// holds both) is derived under the graph before the call. Under the graph after the call, whose
/// accepted set holds neither, the creation of the component would not precede its use, so the
/// derivation would be refused: this is the case that `ChangeGraph::clone_as_of` exists for.
#[test]
fn a_replaced_winner_with_a_dependent_that_uses_its_creation_derives_under_the_graph_before() {
    let base = base_document("0000000000000000000000000000000a");
    let forger = actor("00000000000000000000000000000f0f");
    let text_id = owned_texts(&base)[0];
    let id_of = |bytes: &[u8]| ChangeRecord::decode(bytes).unwrap().id();
    let creating = |origin: &str| {
        let mut donor = base.clone();
        donor.set_actor(forger);
        let created = sugar::transact_text_block(
            &mut donor,
            TransactionMetadata {
                origin: origin.into(),
                ..TransactionMetadata::default()
            },
            TextBlockKind::Paragraph,
            3,
        )
        .unwrap();
        let new_text = match created.created.as_slice() {
            [CreatedIdentity::Component(_), CreatedIdentity::Text(text)] => *text,
            other => panic!("a block reports its component and its text, got {other:?}"),
        };
        let using = donor
            .transact(
                TransactionMetadata::default(),
                &[Command::InsertText {
                    text_id: new_text,
                    scalar_index: 0,
                    text: "uses the block".into(),
                }],
            )
            .unwrap();
        (created.outbound_change, using.outbound_change)
    };
    let editing = |origin: &str| {
        let mut donor = base.clone();
        donor.set_actor(forger);
        donor
            .transact(
                TransactionMetadata {
                    origin: origin.into(),
                    ..TransactionMetadata::default()
                },
                &[Command::InsertText {
                    text_id,
                    scalar_index: 0,
                    text: "L".into(),
                }],
            )
            .unwrap()
            .outbound_change
    };
    let low = (0..16)
        .map(|nonce| editing(&format!("low-{nonce}")))
        .min_by_key(|candidate| id_of(candidate))
        .unwrap();
    let (high, high_user) = (0..16)
        .map(|nonce| creating(&format!("high-{nonce}")))
        .max_by_key(|candidate| id_of(&candidate.0))
        .unwrap();
    assert!(id_of(&low) < id_of(&high));

    let mut runtime = base.clone();
    runtime.apply_change_deferred_hash(&high).unwrap();
    runtime.apply_change_deferred_hash(&high_user).unwrap();
    let blocks_before = runtime.text_block_order().unwrap();
    assert_eq!(blocks_before.len(), 4, "the winner's block is placed");
    let before = runtime.clone();
    let result = runtime.apply_change_deferred_hash(&low).unwrap();
    assert_eq!(
        runtime.text_block_order().unwrap().len(),
        3,
        "the block is gone"
    );
    assert_eq!(
        runtime.graph().quarantined().len(),
        2,
        "the winner and its dependent"
    );
    assert!(!result.patches.is_empty());
    assert_eq!(result.patches, rebuild_diff(&before, &runtime));
    assert!(!runtime.graph().is_staging());
}
