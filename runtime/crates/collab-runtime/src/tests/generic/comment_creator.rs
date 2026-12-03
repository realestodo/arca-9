//! RM4.6 review fix X1 (audit A3, ADR-0022 rule T3 by rule O4): operation 80 follows the causal
//! text-creator rule.
//!
//! A comment thread is anchored on texts, so the creator of the text of each anchor (the operation 36
//! of a root text, or the 129 that owns the text) must be in the causal past of the operation 80 or
//! earlier in the same change. Before the fix an operation 80 was judged by what the receiver held:
//! a replica that already had the creator accepted a forged thread on a predicted text, and a
//! replica that did not refused it with `InvalidRange`, so two replicas that received the same
//! changes in different orders diverged. Every test here delivers the changes in EVERY order to
//! fresh replicas and compares the accepted set, the canonical quarantine set, and the state hash.

use super::*;
use collab_history::root_text_id_for_create;
use collab_types::{
    AnchorAssociation, AtomRef, CollabError, CommentCreate, CommentMessage, CommentStatus,
    KernelStateHash, MetadataValue, TextAnchor, TextId, TextRange,
};

/// Every order of `count` items.
fn permutations(count: usize) -> Vec<Vec<usize>> {
    fn extend(prefix: Vec<usize>, rest: Vec<usize>, out: &mut Vec<Vec<usize>>) {
        if rest.is_empty() {
            out.push(prefix);
            return;
        }
        for position in 0..rest.len() {
            let mut next_prefix = prefix.clone();
            next_prefix.push(rest[position]);
            let mut next_rest = rest.clone();
            next_rest.remove(position);
            extend(next_prefix, next_rest, out);
        }
    }
    let mut out = Vec::new();
    extend(Vec::new(), (0..count).collect(), &mut out);
    out
}

/// What two replicas that took the same changes must agree on, whatever the delivery order.
#[derive(Debug, PartialEq, Eq)]
struct Fingerprint {
    accepted: Vec<ChangeId>,
    canonical_quarantined: Vec<ChangeId>,
    state_hash: KernelStateHash,
}

fn fingerprint(replica: &mut DocumentRuntime) -> Fingerprint {
    Fingerprint {
        accepted: replica.graph().accepted().keys().copied().collect(),
        canonical_quarantined: replica.graph().canonical_quarantined().collect(),
        state_hash: replica.state_hash().unwrap(),
    }
}

fn change_id_of(bytes: &[u8]) -> ChangeId {
    ChangeRecord::decode(bytes).unwrap().id()
}

fn change_bytes(runtime: &DocumentRuntime, change: ChangeId) -> Vec<u8> {
    runtime
        .graph()
        .record(&change)
        .unwrap()
        .canonical_bytes()
        .to_vec()
}

/// An operation 80 whose two anchors name `text_id`: the whole text, fixed boundaries.
fn comment_operation(text_id: TextId) -> Operation {
    let anchor = |association| TextAnchor {
        text_id,
        left: AtomRef::Start,
        right: AtomRef::End,
        association,
    };
    Operation::CommentCreate(CommentCreate {
        anchor: TextRange {
            start: anchor(AnchorAssociation::AfterConcurrent),
            end: anchor(AnchorAssociation::BeforeConcurrent),
        },
        status: CommentStatus::Open,
        message: CommentMessage {
            author: MetadataValue::Text("mallory".into()),
            body: "forged".into(),
        },
        quoted_context: None,
        created_by: MetadataValue::Text("mallory".into()),
    })
}

fn created_root(result: &CommitResult) -> TextId {
    match result.created.as_slice() {
        [CreatedIdentity::RootText(text_id)] => *text_id,
        other => panic!("a root text creation reports exactly one root text, got {other:?}"),
    }
}

/// One scenario: the changes that every replica receives, which of them is the operation 80 under
/// test, and how a fresh receiver is made.
struct Scenario {
    label: &'static str,
    changes: Vec<Vec<u8>>,
    comment: usize,
    fresh: fn() -> DocumentRuntime,
}

/// The outcome of delivering every change of a scenario in one order.
struct Delivered {
    order: Vec<usize>,
    comment_result: collab_types::Result<usize>,
    fingerprint: Fingerprint,
    comment_pending_or_quarantined: bool,
    comment_accepted: bool,
}

impl Scenario {
    fn deliver_every_order(&self) -> Vec<Delivered> {
        let comment_id = change_id_of(&self.changes[self.comment]);
        permutations(self.changes.len())
            .into_iter()
            .map(|order| {
                let mut replica = (self.fresh)();
                let mut comment_result = Ok(0);
                for &index in &order {
                    let result = replica
                        .apply_change_deferred_hash(&self.changes[index])
                        .map(|applied| applied.accepted_changes);
                    if index == self.comment {
                        comment_result = result;
                    }
                }
                let comment_accepted = replica.graph().accepted().contains_key(&comment_id);
                let comment_pending_or_quarantined =
                    replica.graph().pending().contains_key(&comment_id)
                        || replica.graph().quarantined().contains(&comment_id);
                Delivered {
                    order,
                    comment_result,
                    fingerprint: fingerprint(&mut replica),
                    comment_pending_or_quarantined,
                    comment_accepted,
                }
            })
            .collect()
    }

    /// Every order holds one verdict: the honest changes accepted, the comment never.
    fn assert_forged_comment_refused_everywhere(&self) {
        let comment_id = change_id_of(&self.changes[self.comment]);
        let delivered = self.deliver_every_order();
        let first = &delivered[0];
        for run in &delivered {
            let what = format!("{} order {:?}", self.label, run.order);
            assert!(
                !run.comment_accepted,
                "{what}: the forged operation 80 must not be accepted"
            );
            assert!(
                !run.fingerprint.accepted.contains(&comment_id),
                "{what}: the forged change is not in the accepted set"
            );
            assert_eq!(
                run.fingerprint.accepted.len(),
                self.changes.len() - 1,
                "{what}: the creator and every honest change are accepted"
            );
            // A ready forged change is refused on arrival as a structural error. A forged change
            // that waited for a dependency was refused when it was promoted, and its record is not
            // canonical state.
            match &run.comment_result {
                Err(CollabError::Structural(_)) => {}
                Ok(0) => assert!(
                    run.comment_pending_or_quarantined,
                    "{what}: a change that waited is quarantined, never accepted"
                ),
                other => {
                    panic!("{what}: the forged operation 80 must be Structural, got {other:?}")
                }
            }
            assert_eq!(
                run.fingerprint, first.fingerprint,
                "{what}: replicas diverged from {:?}",
                first.order
            );
        }
    }

    /// Every order accepts every change, and the replicas agree.
    fn assert_comment_accepted_everywhere(&self) {
        let comment_id = change_id_of(&self.changes[self.comment]);
        let delivered = self.deliver_every_order();
        let first = &delivered[0];
        for run in &delivered {
            let what = format!("{} order {:?}", self.label, run.order);
            assert!(run.comment_accepted, "{what}: the comment is accepted");
            assert!(
                run.fingerprint.accepted.contains(&comment_id),
                "{what}: the comment is in the accepted set"
            );
            assert_eq!(
                run.fingerprint.accepted.len(),
                self.changes.len(),
                "{what}: every change is accepted"
            );
            assert_eq!(
                run.fingerprint, first.fingerprint,
                "{what}: replicas diverged from {:?}",
                first.order
            );
        }
    }
}

fn fresh_replica() -> DocumentRuntime {
    runtime(0x41)
}

/// A root text created by `author` in its own change, and that creator change.
fn root_text_world() -> (DocumentRuntime, CommitResult, TextId) {
    let mut author = runtime(0x31);
    let created = author
        .transact(TransactionMetadata::default(), &[Command::CreateRootText])
        .unwrap();
    let root = created_root(&created);
    (author, created, root)
}

/// A card created by `author` after its definition change: the definition change, the creating
/// change, the 129 change id, and the owned `body` text of the card.
fn owned_text_world() -> (DocumentRuntime, Vec<u8>, CommitResult, TextId) {
    let mut author = runtime_with_card(0x51);
    let definitions = author.graph().accepted().keys().copied().next().unwrap();
    let definitions_bytes = change_bytes(&author, definitions);
    let created = author
        .transact(TransactionMetadata::default(), &[create_card("Hello")])
        .unwrap();
    let component_id = created_component(&created);
    let created_by = author.generic_component(component_id).unwrap().created_by();
    let body = owned_text_id_for_create(created_by, "body").unwrap();
    (author, definitions_bytes, created, body)
}

#[test]
fn a_forged_comment_on_a_predicted_root_text_is_refused_in_every_delivery_order() {
    // The creator (operation 36) and a forged operation 80 on the predicted RootTextId that does
    // not depend on it: the 36 is concurrent with the 80 on every receiver.
    let (author, created, root) = root_text_world();
    let forged = foreign_change(&author, 0x32, 1, Vec::new(), vec![comment_operation(root)]);
    let scenario = Scenario {
        label: "root text",
        changes: vec![created.outbound_change.clone(), forged],
        comment: 1,
        fresh: fresh_replica,
    };
    scenario.assert_forged_comment_refused_everywhere();
    // A ready forged change is refused on arrival in every order: it has no dependency.
    for run in scenario.deliver_every_order() {
        assert!(
            matches!(run.comment_result, Err(CollabError::Structural(_))),
            "root text order {:?}: {:?}",
            run.order,
            run.comment_result
        );
    }
}

#[test]
fn a_forged_comment_on_a_predicted_owned_text_is_refused_in_every_delivery_order() {
    // The 131 that carries the definition, the 129 that creates the card (and its owned `body`
    // text), and a forged operation 80 on the predicted OwnedTextId whose only dependency is the
    // 131 change: the 129 is concurrent with the 80 on every receiver, and the 80 waits for the 131
    // on a receiver that has not got it.
    let (author, definitions_bytes, created, body) = owned_text_world();
    let definitions = change_id_of(&definitions_bytes);
    let forged = foreign_change(
        &author,
        0x32,
        1,
        vec![definitions],
        vec![comment_operation(body)],
    );
    let scenario = Scenario {
        label: "owned text",
        changes: vec![definitions_bytes, created.outbound_change.clone(), forged],
        comment: 2,
        fresh: fresh_replica,
    };
    scenario.assert_forged_comment_refused_everywhere();
}

#[test]
fn a_comment_that_depends_on_the_text_creator_is_accepted_in_every_delivery_order() {
    // Control: the same operation 80 with the creator in its causal past is accepted everywhere,
    // whatever the order, and the replicas agree.
    let (author, created, root) = root_text_world();
    let honest = foreign_change(
        &author,
        0x32,
        1,
        vec![created.change_id],
        vec![comment_operation(root)],
    );
    Scenario {
        label: "root text, creator in the causal past",
        changes: vec![created.outbound_change.clone(), honest],
        comment: 1,
        fresh: fresh_replica,
    }
    .assert_comment_accepted_everywhere();

    let (author, definitions_bytes, created, body) = owned_text_world();
    let honest = foreign_change(
        &author,
        0x32,
        1,
        vec![created.change_id],
        vec![comment_operation(body)],
    );
    Scenario {
        label: "owned text, creator in the causal past",
        changes: vec![definitions_bytes, created.outbound_change.clone(), honest],
        comment: 2,
        fresh: fresh_replica,
    }
    .assert_comment_accepted_everywhere();
}

#[test]
fn a_comment_after_its_text_creator_in_the_same_change_is_accepted_in_every_delivery_order() {
    // Control: the creator earlier in the same change at a lower operation index satisfies the
    // rule. One local transaction creates the root text, types into it, and comments on it.
    let mut author = runtime(0x35);
    let created = author
        .transact(
            TransactionMetadata::default(),
            &[
                Command::CreateRootText,
                Command::InsertText {
                    text_id: root_text_id_for_create(
                        OperationId::new(author.actor_id(), 1, 0).unwrap(),
                    )
                    .unwrap(),
                    scalar_index: 0,
                    text: "hello".into(),
                },
                Command::CreateTextComment {
                    text_id: root_text_id_for_create(
                        OperationId::new(author.actor_id(), 1, 0).unwrap(),
                    )
                    .unwrap(),
                    start_scalar: 0,
                    end_scalar: 5,
                    body: "note".into(),
                    created_by: MetadataValue::Text("alice".into()),
                    quoted_context: None,
                },
            ],
        )
        .unwrap();
    let replica = &mut fresh_replica();
    replica
        .apply_change_deferred_hash(&created.outbound_change)
        .unwrap();
    assert_eq!(
        replica.graph().accepted().len(),
        1,
        "the change that creates and comments is accepted"
    );
    assert_eq!(
        replica.state_hash().unwrap(),
        author.state_hash().unwrap(),
        "the replica reaches the author's state"
    );
}
