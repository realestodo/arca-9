//! RM4.6 P3 (BK5): the cost of a commit, an undo, and a remote apply is proven by deterministic
//! counters, never by timing. A document of ten blocks and one of a thousand must report the same
//! counts for the same edit, and the counts must show no runtime clone, no full snapshot
//! validation, no history-wide causal build, no whole-state derivation, and no state hash unless the
//! caller asks for one. Every counter is read through `crate::counters`.

use super::*;
use crate::counters::{self, CostCounts};
use collab_history::ChangeRecord;
use std::sync::Arc;

/// A document of `blocks` paragraphs, each holding one short text, plus one root text.
pub(super) struct Document {
    pub(super) runtime: DocumentRuntime,
    /// The component and the owned text of every block, in document order.
    pub(super) blocks: Vec<(ComponentId, TextId)>,
    pub(super) root: TextId,
}

pub(super) fn document(blocks: usize) -> Document {
    let mut runtime = DocumentRuntime::new(
        DocumentId::default(),
        ScopeId::default(),
        actor("0000000000000000000000000000000a"),
    );
    let mut placed: Vec<(ComponentId, TextId)> = Vec::new();
    let mut next = 0;
    while next < blocks {
        let chunk = (blocks - next).min(50);
        let spec: Vec<(TextBlockKind, usize)> = (0..chunk)
            .map(|offset| (TextBlockKind::Paragraph, next + offset))
            .collect();
        let result =
            sugar::transact_text_blocks(&mut runtime, TransactionMetadata::default(), &spec)
                .unwrap();
        for pair in result.created.chunks(2) {
            match pair {
                [CreatedIdentity::Component(component), CreatedIdentity::Text(text)] => {
                    placed.push((*component, *text));
                }
                other => panic!("a block reports its component and its text, got {other:?}"),
            }
        }
        next += chunk;
    }
    // Every block holds some text, written in a few large transactions.
    for chunk in placed.chunks(50) {
        let commands: Vec<Command> = chunk
            .iter()
            .map(|(_, text)| Command::InsertText {
                text_id: *text,
                scalar_index: 0,
                text: "hello".into(),
            })
            .collect();
        runtime
            .transact_deferred_hash(TransactionMetadata::default(), &commands)
            .unwrap();
    }
    let root = seed_root(&mut runtime, "root text");
    assert_eq!(placed.len(), blocks);
    Document {
        runtime,
        blocks: placed,
        root,
    }
}

pub(super) fn insert(text_id: TextId, text: &str) -> Command {
    Command::InsertText {
        text_id,
        scalar_index: 1,
        text: text.into(),
    }
}

/// Runs `step` with every counter reset and returns the counters that it accumulated.
pub(super) fn measured<T>(step: impl FnOnce() -> T) -> (T, CostCounts) {
    counters::reset();
    let value = step();
    (value, counters::read())
}

/// The block whose text every step edits: the middle one, so no step edits the first or the last.
pub(super) fn middle(document: &Document) -> TextId {
    document.blocks[document.blocks.len() / 2].1
}

/// A change that a second replica authored against the current state of `document`.
pub(super) fn remote_change(document: &Document, text_id: TextId) -> Vec<u8> {
    let mut replica = document.runtime.clone();
    replica.set_actor(actor("0000000000000000000000000000000b"));
    replica
        .transact_deferred_hash(TransactionMetadata::default(), &[insert(text_id, "R")])
        .unwrap()
        .outbound_change
}

/// The counters of each step at one document size.
struct Costs {
    keystroke: CostCounts,
    keystroke_transaction: CostCounts,
    keystroke_root_text: CostCounts,
    undo: CostCounts,
    remote_patch: CostCounts,
    remote_silent: CostCounts,
    remote_batch: CostCounts,
    keystroke_with_hash: CostCounts,
}

fn costs(blocks: usize) -> Costs {
    let mut document = document(blocks);
    let text_id = middle(&document);

    let (committed, keystroke) = measured(|| {
        document
            .runtime
            .transact_deferred_hash(TransactionMetadata::default(), &[insert(text_id, "k")])
            .unwrap()
    });

    let (_, undo) = measured(|| {
        document
            .runtime
            .undo_change_deferred_hash(committed.change_id, TransactionMetadata::default())
            .unwrap()
    });

    let (_, keystroke_transaction) = measured(|| {
        let handle = document
            .runtime
            .begin_transaction(TransactionMetadata::default())
            .unwrap();
        document
            .runtime
            .execute(handle, insert(text_id, "t"))
            .unwrap();
        document.runtime.commit_deferred_hash(handle).unwrap()
    });

    let root = document.root;
    let (_, keystroke_root_text) = measured(|| {
        document
            .runtime
            .transact_deferred_hash(TransactionMetadata::default(), &[insert(root, "r")])
            .unwrap()
    });

    let change = remote_change(&document, text_id);
    let (_, remote_patch) = measured(|| {
        document
            .runtime
            .apply_change_deferred_hash(&change)
            .unwrap()
    });

    let change = remote_change(&document, text_id);
    let (_, remote_silent) = measured(|| {
        document
            .runtime
            .apply_change_silent_deferred_hash(&change)
            .unwrap()
    });

    let change = remote_change(&document, text_id);
    let record = Arc::new(ChangeRecord::decode(&change).unwrap());
    let (_, remote_batch) = measured(|| {
        let mut batch = document.runtime.begin_silent_record_batch();
        batch.apply(record).unwrap();
        batch.commit();
    });

    let (_, keystroke_with_hash) = measured(|| {
        document
            .runtime
            .transact(TransactionMetadata::default(), &[insert(text_id, "h")])
            .unwrap()
    });

    Costs {
        keystroke,
        keystroke_transaction,
        keystroke_root_text,
        undo,
        remote_patch,
        remote_silent,
        remote_batch,
        keystroke_with_hash,
    }
}

/// The counters that no step may ever raise: a runtime clone, a full snapshot validation, a
/// history-wide causal build, a whole-state derivation, a state hash that the caller did not ask
/// for, and a deep clone of a kernel store.
fn assert_no_whole_state_work(name: &str, counts: &CostCounts) {
    assert_eq!(counts.runtime_clones, 0, "{name}: runtime clones");
    assert_eq!(
        counts.full_snapshot_validations, 0,
        "{name}: full snapshot validations"
    );
    assert_eq!(
        counts.causal_structure_builds, 0,
        "{name}: history-wide causal builds"
    );
    assert_eq!(
        counts.state_derivations, 0,
        "{name}: whole-state derivations"
    );
    assert_eq!(counts.state_hashes, 0, "{name}: state hashes");
    assert_eq!(counts.reducer_clones, 0, "{name}: reducer clones");
    assert_eq!(counts.component_clones, 0, "{name}: component clones");
    assert_eq!(
        counts.registry_entry_clones, 0,
        "{name}: registry entry clones"
    );
    assert_eq!(counts.spine_copies, 0, "{name}: outer-map copies");
}

#[test]
fn runtime_clones_are_zero_for_commit_undo_apply_and_batch() {
    let costs = costs(10);
    for (name, counts) in [
        ("keystroke", &costs.keystroke),
        ("keystroke transaction", &costs.keystroke_transaction),
        ("keystroke on a root text", &costs.keystroke_root_text),
        ("undo", &costs.undo),
        ("remote apply with patches", &costs.remote_patch),
        ("remote silent apply", &costs.remote_silent),
        ("remote silent batch", &costs.remote_batch),
    ] {
        assert_no_whole_state_work(name, counts);
    }
}

#[test]
fn the_plain_commit_hashes_exactly_once_and_the_deferred_commit_never() {
    let costs = costs(10);
    assert_eq!(costs.keystroke.state_hashes, 0);
    assert_eq!(
        costs.keystroke_with_hash.state_hashes, 1,
        "the commit that the caller asks to hash computes exactly one state hash"
    );
    assert_eq!(costs.keystroke_with_hash.runtime_clones, 0);
    assert_eq!(costs.keystroke_with_hash.full_snapshot_validations, 0);
}

#[test]
fn keystroke_and_remote_insert_cost_is_independent_of_document_size() {
    let small = costs(10);
    let large = costs(1_000);
    for (name, small, large) in [
        ("keystroke", &small.keystroke, &large.keystroke),
        (
            "keystroke transaction",
            &small.keystroke_transaction,
            &large.keystroke_transaction,
        ),
        (
            "keystroke on a root text",
            &small.keystroke_root_text,
            &large.keystroke_root_text,
        ),
        ("undo", &small.undo, &large.undo),
        (
            "remote apply with patches",
            &small.remote_patch,
            &large.remote_patch,
        ),
        (
            "remote silent apply",
            &small.remote_silent,
            &large.remote_silent,
        ),
        (
            "remote silent batch",
            &small.remote_batch,
            &large.remote_batch,
        ),
    ] {
        println!("{name} at 10 blocks:    {small:?}");
        println!("{name} at 1,000 blocks: {large:?}");
        assert_eq!(
            small, large,
            "{name}: the counters of a ten-block and a thousand-block document must be equal"
        );
        assert_no_whole_state_work(name, large);
    }
    // The counts themselves: one entry is cloned (the touched text), one entry is validated.
    for (name, counts) in [
        ("keystroke", &large.keystroke),
        ("keystroke transaction", &large.keystroke_transaction),
        ("keystroke on a root text", &large.keystroke_root_text),
        ("undo", &large.undo),
        ("remote apply with patches", &large.remote_patch),
        ("remote silent apply", &large.remote_silent),
        ("remote silent batch", &large.remote_batch),
    ] {
        assert_eq!(
            counts.text_state_clones, 1,
            "{name}: one text state is cloned, the touched one"
        );
        assert_eq!(
            counts.entry_clones(),
            1,
            "{name}: one entry of any store is cloned in all"
        );
        assert_eq!(
            counts.entry_validations, 1,
            "{name}: one entry is validated, the touched one"
        );
    }
    // The sandbox clone of the graph was the one residual of the remote path (R3 of the P3 failure
    // list): a remote apply and a batch made one each. P5 stages the graph through a journal, so no
    // step clones it or copies a journal (the counters are equal at both sizes, asserted above).
    for (name, counts) in [
        ("keystroke", &large.keystroke),
        ("remote apply with patches", &large.remote_patch),
        ("remote silent apply", &large.remote_silent),
        ("remote silent batch", &large.remote_batch),
    ] {
        assert_eq!(counts.graph_clones, 0, "{name}: graph clones");
        assert_eq!(
            counts.graph_full_undo_copies, 0,
            "{name}: whole-graph undo copies"
        );
    }
}

/// ADR-0015 says that projection operations omit full-state hashing, and BK5 found that this was
/// tested only for the legacy profile. On the Block Kernel the projection operations (a one-shot
/// transaction, a stepped transaction, a remote apply, and an undo) compute no state hash, validate no
/// snapshot, clone no runtime, and derive no state. `prepare_projected` clones the runtime by design
/// (a prepared candidate, ADR-0014) and is not one of them.
#[test]
fn projection_operations_never_hash_or_validate_the_whole_snapshot() {
    let mut document = document(10);
    let text_id = middle(&document);
    let at_revision = |runtime: &DocumentRuntime, command: Command| ProjectionCommand::AtRevision {
        cursor: runtime.projection_cursor(),
        command,
    };

    let command = at_revision(&document.runtime, insert(text_id, "p"));
    let (committed, transact) = measured(|| {
        document
            .runtime
            .transact_projected(TransactionMetadata::default(), &[command])
            .unwrap()
    });

    let (_, stepped) = measured(|| {
        let handle = document
            .runtime
            .begin_transaction(TransactionMetadata::default())
            .unwrap();
        let command = at_revision(&document.runtime, insert(text_id, "s"));
        document
            .runtime
            .execute_projected(handle, &command)
            .unwrap();
        document.runtime.commit_projected(handle).unwrap()
    });

    let change = remote_change(&document, text_id);
    let (_, applied) = measured(|| document.runtime.apply_projected(&change).unwrap());

    let (_, undone) = measured(|| {
        document
            .runtime
            .undo_projected(committed.change_id, TransactionMetadata::default())
            .unwrap()
    });

    for (name, counts) in [
        ("transact_projected", &transact),
        ("execute_projected and commit_projected", &stepped),
        ("apply_projected", &applied),
        ("undo_projected", &undone),
    ] {
        assert_no_whole_state_work(name, counts);
    }
}

/// The one deep copy that remains in the dry run (R2c of the failure list): a transaction that
/// places forks the placement reducer once, at its first operation 128, because reads outside the
/// transaction must not see its entries; a second placement of the same transaction forks nothing,
/// the commit installs the fork (the reducer moves, nothing is cloned), and the next keystroke clones
/// nothing. A remote placement writes the reducer in place and removes nothing on success, so it
/// forks nothing. The counts are the same at ten and at a thousand blocks.
#[test]
fn a_transaction_that_places_forks_the_reducer_once_and_a_remote_placement_forks_none() {
    let mut observed = Vec::new();
    for blocks in [10, 1_000] {
        let mut document = document(blocks);
        let text_id = middle(&document);

        // The host's block placer reads the committed block order, which derives the whole state
        // (host-side sugar, not the commit path), so it is built before the counters start.
        let mut placer = sugar::BlockPlacer::new(&document.runtime).unwrap();
        let (_, one_placement) = measured(|| {
            let handle = document
                .runtime
                .begin_transaction(TransactionMetadata::default())
                .unwrap();
            placer
                .place_text_block(&mut document.runtime, handle, TextBlockKind::Paragraph, 0)
                .unwrap();
            document.runtime.commit_deferred_hash(handle).unwrap()
        });
        let mut placer = sugar::BlockPlacer::new(&document.runtime).unwrap();
        let (_, two_placements) = measured(|| {
            let handle = document
                .runtime
                .begin_transaction(TransactionMetadata::default())
                .unwrap();
            for index in 0..2 {
                placer
                    .place_text_block(
                        &mut document.runtime,
                        handle,
                        TextBlockKind::Paragraph,
                        index,
                    )
                    .unwrap();
            }
            document.runtime.commit_deferred_hash(handle).unwrap()
        });
        let (_, keystroke_after) = measured(|| {
            document
                .runtime
                .transact_deferred_hash(TransactionMetadata::default(), &[insert(text_id, "k")])
                .unwrap()
        });
        let mut replica = document.runtime.clone();
        replica.set_actor(actor("0000000000000000000000000000000b"));
        let remote = replica
            .transact_block_deferred(TextBlockKind::Paragraph, 0)
            .unwrap()
            .outbound_change;
        let (_, remote_placement) = measured(|| {
            document
                .runtime
                .apply_change_deferred_hash(&remote)
                .unwrap()
        });

        for (name, counts, forks) in [
            ("a transaction with one placement", &one_placement, 1),
            ("a transaction with two placements", &two_placements, 1),
            ("a keystroke after a placement commit", &keystroke_after, 0),
            ("a remote placement", &remote_placement, 0),
        ] {
            assert_eq!(counts.reducer_clones, forks, "{name}: reducer forks");
            assert_eq!(counts.runtime_clones, 0, "{name}: runtime clones");
            assert_eq!(
                counts.full_snapshot_validations, 0,
                "{name}: full snapshot validations"
            );
            assert_eq!(
                counts.state_derivations, 0,
                "{name}: whole-state derivations"
            );
            assert_eq!(counts.causal_structure_builds, 0, "{name}: causal builds");
            assert_eq!(counts.state_hashes, 0, "{name}: state hashes");
        }
        observed.push((
            one_placement,
            two_placements,
            keystroke_after,
            remote_placement,
        ));
    }
    assert_eq!(
        observed[0], observed[1],
        "every counter is the same at ten and at a thousand blocks"
    );
}
