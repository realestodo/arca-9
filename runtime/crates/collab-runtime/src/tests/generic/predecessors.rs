//! RM4.5 review fix F1, item 1: the causal predecessor rules O1 and O4 of ADR-0022 across changes.
//!
//! An operation that names a component (128 or 130), a strong_local reference target (129), or
//! the owned text of a component (34) requires the creating 129 in its causal past, or earlier in
//! the same change. The rule is decided by the causal context of the change, which is fixed by
//! the change, so every receiver reaches one answer in every delivery order. A predecessor that
//! the change declares is pending until it arrives (SPEC-002 section 5); a predecessor that the
//! change does not have in its past is a structural refusal whether the receiver holds it or not.

use super::*;
use collab_types::{BlockRef, ComponentPlacementOp, MarkBoundaryMode};

/// One author's history that the forged changes of a test build upon.
struct Scenario {
    definitions_change: ChangeId,
    definitions_bytes: Vec<u8>,
    create_bytes: Vec<u8>,
    component_id: ComponentId,
    body: TextId,
    notes: TextId,
    author: DocumentRuntime,
}

/// The author registers the card definition (131) in one change and creates one card (129) in a
/// second change that depends on it.
fn scenario(actor_byte: u8) -> Scenario {
    let mut author = runtime_with_card(actor_byte);
    let definitions_change = author.graph().accepted().keys().copied().next().unwrap();
    let definitions_bytes = author
        .graph()
        .record(&definitions_change)
        .unwrap()
        .canonical_bytes()
        .to_vec();
    let created = author
        .transact(TransactionMetadata::default(), &[create_card("Hello")])
        .unwrap();
    let component_id = created_component(&created);
    let created_by = author.generic_component(component_id).unwrap().created_by();
    Scenario {
        definitions_change,
        definitions_bytes,
        create_bytes: created.outbound_change,
        component_id,
        body: owned_text_id_for_create(created_by, "body").unwrap(),
        notes: owned_text_id_for_create(created_by, "notes").unwrap(),
        author,
    }
}

fn deliver(receiver: &mut DocumentRuntime, bytes: &[u8]) -> collab_types::Result<usize> {
    receiver
        .apply_change_deferred_hash(bytes)
        .map(|result| result.accepted_changes)
}

fn accepted_set(runtime: &DocumentRuntime) -> Vec<ChangeId> {
    runtime.graph().accepted().keys().copied().collect()
}

/// Delivers `first` and `second` in both orders to two fresh replicas that already hold the
/// definitions change, and checks that the forged change is refused on both paths and that the
/// replicas end with one accepted set, one state hash, and an unchanged component.
fn assert_refused_in_both_delivery_orders(scenario: &Scenario, forged: &[u8], what: &str) {
    let mut create_first = runtime(0x91);
    deliver(&mut create_first, &scenario.definitions_bytes).unwrap();
    deliver(&mut create_first, &scenario.create_bytes).unwrap();
    let forged_after_create = deliver(&mut create_first, forged);

    let mut forged_first = runtime(0x92);
    deliver(&mut forged_first, &scenario.definitions_bytes).unwrap();
    let forged_before_create = deliver(&mut forged_first, forged);
    deliver(&mut forged_first, &scenario.create_bytes).unwrap();

    assert!(
        forged_before_create.is_err(),
        "{what}: refused when the creation is missing"
    );
    assert!(
        forged_after_create.is_err(),
        "{what}: refused when the creation is known but concurrent"
    );
    assert_eq!(
        accepted_set(&create_first),
        accepted_set(&forged_first),
        "{what}: one accepted set in both delivery orders"
    );
    assert_eq!(
        create_first.state_hash().unwrap(),
        forged_first.state_hash().unwrap(),
        "{what}: one state hash in both delivery orders"
    );
    for replica in [&create_first, &forged_first] {
        assert_eq!(
            replica
                .generic_component(scenario.component_id)
                .unwrap()
                .visible_value("title"),
            Some(&t("Hello")),
            "{what}: the forged write left no trace"
        );
    }
}

#[test]
fn forged_set_field_without_dependency_is_refused_in_both_delivery_orders() {
    // The reviewer forgery: a 130 whose change depends on the definitions change only, so the 129
    // that creates its component is concurrent with it.
    let scenario = scenario(0x51);
    let forged = foreign_change(
        &scenario.author,
        0x52,
        1,
        vec![scenario.definitions_change],
        vec![set_op(
            scenario.component_id,
            "title",
            None,
            MarkValue::Set(t("Forged")),
        )],
    );
    assert_refused_in_both_delivery_orders(&scenario, &forged, "SetField");
}

#[test]
fn forged_placement_without_dependency_is_refused_in_both_delivery_orders() {
    let scenario = scenario(0x53);
    let named = |action| {
        Operation::ComponentPlacement(ComponentPlacementOp {
            component_id: scenario.component_id,
            action,
        })
    };
    let attach = PlacementAction::Attach {
        target: PlacementTarget::ScopeRoot,
        before: BlockRef::Start,
        after: BlockRef::End,
    };
    let forged = foreign_change(
        &scenario.author,
        0x54,
        1,
        vec![scenario.definitions_change],
        vec![named(attach)],
    );
    assert_refused_in_both_delivery_orders(&scenario, &forged, "Attach");
    let forged_tombstone = foreign_change(
        &scenario.author,
        0x55,
        1,
        vec![scenario.definitions_change],
        vec![named(PlacementAction::Tombstone)],
    );
    assert_refused_in_both_delivery_orders(&scenario, &forged_tombstone, "Tombstone");
}

#[test]
fn forged_placement_anchor_and_parent_without_dependency_are_refused() {
    // The rule names every component that a placement mentions: the anchors and the parent of a
    // slot, not only the component that moves. The moving component is created in the forged
    // change itself (lower index), so only its anchor is a concurrent creation.
    let scenario = scenario(0x56);
    let (own, create_own) = create_op(0x57, 1, 0, "Own");
    let forged = foreign_change(
        &scenario.author,
        0x57,
        1,
        vec![scenario.definitions_change],
        vec![
            create_own,
            Operation::ComponentPlacement(ComponentPlacementOp {
                component_id: own,
                action: PlacementAction::Attach {
                    target: PlacementTarget::ScopeRoot,
                    before: BlockRef::Component(scenario.component_id),
                    after: BlockRef::End,
                },
            }),
        ],
    );
    let mut replica = runtime(0x93);
    deliver(&mut replica, &scenario.definitions_bytes).unwrap();
    deliver(&mut replica, &scenario.create_bytes).unwrap();
    let before = replica.state_hash().unwrap();
    assert!(
        deliver(&mut replica, &forged).is_err(),
        "an anchor whose 129 is concurrent is refused"
    );
    assert_eq!(replica.state_hash().unwrap(), before);
    assert!(replica.generic_component(own).is_none());
}

#[test]
fn forged_strong_local_reference_without_dependency_is_refused() {
    // Rule O4: the 129 of a strong_local target is a causal predecessor of the creating 129. The
    // forger depends on the change that registers the link definition (and through it the card
    // definition), but not on the change that creates the target card.
    let mut author = runtime_with_card(0x58);
    let scope = author.scope_id();
    let strong = reference_manifest(STRONG_LINK, "strong_local");
    let link_change = author
        .transact(
            TransactionMetadata::default(),
            &[Command::AppendRegistryDefinitions {
                definitions: vec![strong.clone()],
            }],
        )
        .unwrap();
    let target_change = author
        .transact(TransactionMetadata::default(), &[create_card("Target")])
        .unwrap();
    let target = created_component(&target_change);
    let forged = foreign_change(
        &author,
        0x59,
        1,
        vec![link_change.change_id],
        vec![Operation::ComponentCreate(ComponentCreate {
            definition: pinned_key_of(&strong, STRONG_LINK),
            initial_fields: BTreeMap::new(),
            references: BTreeMap::from([(
                "pointer".to_owned(),
                ComponentReference {
                    target_scope: scope,
                    target_component: target,
                },
            )]),
        })],
    );
    let history: Vec<Vec<u8>> = author
        .graph()
        .replay_order()
        .into_iter()
        .map(|id| {
            author
                .graph()
                .record(&id)
                .unwrap()
                .canonical_bytes()
                .to_vec()
        })
        .collect();
    // The author's own order: definitions, link definition, target card.
    let mut target_known = runtime(0x94);
    for bytes in &history {
        deliver(&mut target_known, bytes).unwrap();
    }
    // The forged change arrives before the target card.
    let mut target_missing = runtime(0x95);
    for bytes in &history[..2] {
        deliver(&mut target_missing, bytes).unwrap();
    }
    let missing = deliver(&mut target_missing, &forged);
    deliver(&mut target_missing, &history[2]).unwrap();
    let known = deliver(&mut target_known, &forged);
    assert!(missing.is_err(), "the target is missing: refused");
    assert!(
        known.is_err(),
        "the target is known but concurrent: refused"
    );
    assert_eq!(accepted_set(&target_known), accepted_set(&target_missing));
    assert_eq!(
        target_known.state_hash().unwrap(),
        target_missing.state_hash().unwrap()
    );
}

/// A change by an actor that knows nothing of the scenario: it inserts text into the derived
/// owned text and marks it, in one change, so its own insert supplies the atoms of the mark. The
/// forger cannot author it locally (no text operation creates its text), so the change is built
/// by hand.
fn forged_text_change(runtime: &DocumentRuntime, text_id: TextId) -> Vec<u8> {
    let forger = ActorId::from_bytes([0x5a; 16]);
    let run = OperationId::new(forger, 1, 0).unwrap();
    let atom = |scalar_offset| {
        collab_types::AtomRef::Atom(collab_types::AtomId {
            run_id: run,
            scalar_offset,
        })
    };
    let anchor = |left, right, association| collab_types::TextAnchor {
        text_id,
        left,
        right,
        association,
    };
    let mark = Operation::TextMarkSpan(collab_types::TextMarkSpan {
        text_id,
        start: anchor(
            collab_types::AtomRef::Start,
            atom(0),
            collab_types::AnchorAssociation::AfterConcurrent,
        ),
        end: anchor(
            atom(2),
            collab_types::AtomRef::End,
            collab_types::AnchorAssociation::BeforeConcurrent,
        ),
        key: "core.bold".into(),
        value: MarkValue::Set(CanonicalValue::Bool(true)),
        boundary_mode: MarkBoundaryMode::Fixed,
        explicit_start_association: None,
        explicit_end_association: None,
    });
    let insert = Operation::TextInsertRun(
        collab_types::TextInsertRun::new(
            text_id,
            collab_types::AtomRef::Start,
            collab_types::AtomRef::End,
            "abc",
        )
        .unwrap(),
    );
    foreign_change(runtime, 0x5a, 1, Vec::new(), vec![insert, mark])
}

#[test]
fn forged_mark_on_an_owned_text_without_dependency_is_refused() {
    // Rule O4: the owner's 129 governs the policy of an operation 34 on its text. The forged change
    // has no dependency at all, so the owner is concurrent: the rich text refuses the mark for the
    // causal reason, and the plain text refuses it as before.
    let scenario = scenario(0x5b);
    for (text, label) in [(scenario.body, "rich"), (scenario.notes, "plain")] {
        let forged = forged_text_change(&scenario.author, text);
        let mut replica = runtime(0x96);
        deliver(&mut replica, &scenario.definitions_bytes).unwrap();
        deliver(&mut replica, &scenario.create_bytes).unwrap();
        let before = replica.state_hash().unwrap();
        assert!(
            deliver(&mut replica, &forged).is_err(),
            "{label} text: a mark whose owner is concurrent is refused"
        );
        assert_eq!(replica.state_hash().unwrap(), before, "{label} text");
        assert_eq!(
            replica.visible_text(text),
            "",
            "{label} text: no insert either"
        );
    }
}

#[test]
fn mark_with_the_owner_in_its_causal_past_is_accepted_on_the_rich_text() {
    // The control of the test above: the same mark by an author that has the owner in its causal
    // past is accepted on the rich text, so the refusal above is the causal rule and not a blanket
    // refusal.
    let mut scenario = scenario(0x5c);
    let mut replica = runtime(0x97);
    deliver(&mut replica, &scenario.definitions_bytes).unwrap();
    deliver(&mut replica, &scenario.create_bytes).unwrap();
    let written = scenario
        .author
        .transact(
            TransactionMetadata::default(),
            &[
                Command::InsertText {
                    text_id: scenario.body,
                    scalar_index: 0,
                    text: "abc".into(),
                },
                Command::SetMark {
                    text_id: scenario.body,
                    start_scalar: 0,
                    end_scalar: 3,
                    key: "core.bold".into(),
                    value: CanonicalValue::Bool(true),
                    boundary_mode: MarkBoundaryMode::Fixed,
                },
            ],
        )
        .unwrap();
    assert_eq!(deliver(&mut replica, &written.outbound_change), Ok(1));
    assert_eq!(replica.visible_text(scenario.body), "abc");
}

#[test]
fn accepted_replay_order_replays_on_a_fresh_replica() {
    // The causal rules are decided by the change, so the replay of an accepted graph in its replay
    // order must succeed on a fresh replica and reach the state that produced it. Two actors edit
    // concurrently: both write the title and the tag map, one places and edits the text.
    let mut left = runtime_with_card(0x61);
    let created = left
        .transact(TransactionMetadata::default(), &[create_card("Hello")])
        .unwrap();
    let component_id = created_component(&created);
    let created_by = left.generic_component(component_id).unwrap().created_by();
    let body = owned_text_id_for_create(created_by, "body").unwrap();
    left.transact(
        TransactionMetadata::default(),
        &[Command::AttachComponent {
            component_id,
            target: PlacementTarget::ScopeRoot,
            before: BlockRef::Start,
            after: BlockRef::End,
        }],
    )
    .unwrap();
    let mut right = left.clone();
    right.set_actor(ActorId::from_bytes([0x62; 16]));

    left.transact(
        TransactionMetadata::default(),
        &[
            set_field(component_id, "title", None, MarkValue::Set(t("Left"))),
            set_field(component_id, "tags", Some("a"), MarkValue::Set(i(1))),
            Command::InsertText {
                text_id: body,
                scalar_index: 0,
                text: "hello".into(),
            },
            Command::SetMark {
                text_id: body,
                start_scalar: 0,
                end_scalar: 3,
                key: "core.bold".into(),
                value: CanonicalValue::Bool(true),
                boundary_mode: MarkBoundaryMode::Fixed,
            },
        ],
    )
    .unwrap();
    right
        .transact(
            TransactionMetadata::default(),
            &[
                set_field(component_id, "title", None, MarkValue::Set(t("Right"))),
                set_field(component_id, "tags", Some("a"), MarkValue::Set(i(2))),
                set_field(component_id, "tags", Some("b"), MarkValue::Set(i(3))),
                Command::MoveComponent {
                    component_id,
                    target: PlacementTarget::ScopeRoot,
                    before: BlockRef::Start,
                    after: BlockRef::End,
                },
            ],
        )
        .unwrap();
    for id in right.graph().accepted().keys().copied().collect::<Vec<_>>() {
        let bytes = right
            .graph()
            .record(&id)
            .unwrap()
            .canonical_bytes()
            .to_vec();
        deliver(&mut left, &bytes).unwrap();
    }
    for id in left.graph().accepted().keys().copied().collect::<Vec<_>>() {
        let bytes = left.graph().record(&id).unwrap().canonical_bytes().to_vec();
        deliver(&mut right, &bytes).unwrap();
    }
    assert_eq!(left.state_hash().unwrap(), right.state_hash().unwrap());

    let mut fresh = runtime(0x63);
    let order = left.graph().replay_order();
    assert!(order.len() >= 5, "the history holds every kind of change");
    for id in &order {
        let bytes = left.graph().record(id).unwrap().canonical_bytes().to_vec();
        assert_eq!(
            deliver(&mut fresh, &bytes),
            Ok(1),
            "every change of the replay order is accepted on a fresh replica"
        );
    }
    assert_eq!(accepted_set(&fresh), accepted_set(&left));
    assert_eq!(fresh.state_hash().unwrap(), left.state_hash().unwrap());
}
