//! Runtime tests: text blocks as generic components (RM4.5 R2b; ADR-0022 decisions 2 and 8.1, ADR-0023
//! decision 1). A paragraph or heading is a `core.paragraph@1` or `core.heading@1` component created by
//! operation 129 and attached by operation 128. The runtime derives its identity and owned text, and the
//! order of the scope root comes only from the placement reducer.

use super::*;
use crate::document::DocumentRuntime;
use collab_history::{ChangeBody, ChangeBodyInit};
use collab_types::{
    AtomInterval, AtomRef, CreatedIdentity, Operation, TextDeleteAtoms, TextInsertRun,
};

/// Commits one text block creation and returns its identities from the commit result.
fn create_block(
    runtime: &mut DocumentRuntime,
    kind: TextBlockKind,
    block_index: usize,
) -> (ComponentId, TextId, CommitResult) {
    let result =
        sugar::transact_text_block(runtime, TransactionMetadata::default(), kind, block_index)
            .unwrap();
    let (component, text) = match result.created.as_slice() {
        [CreatedIdentity::Component(component), CreatedIdentity::Text(text)] => (*component, *text),
        other => panic!("a text block creation reports component and text, got {other:?}"),
    };
    (component, text, result)
}

fn runtime_for(actor_hex: &str) -> DocumentRuntime {
    DocumentRuntime::new(DocumentId::default(), ScopeId::default(), actor(actor_hex))
}

#[test]
fn text_blocks_create_paragraph_and_heading_with_owned_text() {
    let mut runtime = runtime_for("00000000000000000000000000000001");

    let (heading_component, heading_text, created) =
        create_block(&mut runtime, TextBlockKind::Heading { level: 1 }, 0);
    assert_eq!(
        created.patches,
        vec![
            // Rule P-C: a heading starts with a visible level.
            Patch::ComponentChanged {
                component_id: heading_component,
                field_paths: vec![("level".into(), None)],
            },
            // Rule P-I: the creation attaches the block at the scope root.
            Patch::ComponentInserted {
                component_id: heading_component,
                parent: PlacementTarget::ScopeRoot,
                index: 0,
            },
        ]
    );
    let inserted = runtime
        .transact(
            TransactionMetadata::default(),
            &[Command::InsertText {
                text_id: heading_text,
                scalar_index: 0,
                text: "Title".into(),
            }],
        )
        .unwrap();
    assert_eq!(
        inserted.patches,
        vec![Patch::TextInserted {
            text_id: heading_text,
            range: Utf16Range::new(0, 5),
            text: "Title".into(),
        }]
    );

    let (paragraph_component, paragraph_text, _) =
        create_block(&mut runtime, TextBlockKind::Paragraph, 1);
    runtime
        .transact(
            TransactionMetadata::default(),
            &[Command::InsertText {
                text_id: paragraph_text,
                scalar_index: 0,
                text: "Body".into(),
            }],
        )
        .unwrap();

    assert_eq!(
        runtime.text_block_order().unwrap(),
        vec![heading_component, paragraph_component]
    );
    let heading = runtime.text_block(heading_component).unwrap();
    assert_eq!(heading.text_id, heading_text);
    assert_eq!(heading.level, Some(1));
    let paragraph = runtime.text_block(paragraph_component).unwrap();
    assert_eq!(paragraph.text_id, paragraph_text);
    assert_eq!(paragraph.level, None);
    assert_eq!(runtime.visible_text(heading_text), "Title");
    assert_eq!(runtime.visible_text(paragraph_text), "Body");

    let snapshot =
        Snapshot::decode_canonical(&runtime.current_snapshot().snapshot_blob_bytes().unwrap())
            .unwrap();
    let restored =
        DocumentRuntime::from_snapshot(snapshot, actor("00000000000000000000000000000002"))
            .unwrap();
    assert_eq!(
        restored.text_block_order().unwrap(),
        vec![heading_component, paragraph_component]
    );
    assert_eq!(restored.visible_text(heading_text), "Title");
    assert_eq!(restored.visible_text(paragraph_text), "Body");
    assert_eq!(
        restored.state_hash().unwrap(),
        runtime.state_hash().unwrap()
    );
}

#[test]
fn text_block_insert_at_index_updates_body_order() {
    let mut runtime = runtime_for("00000000000000000000000000000001");
    let (first_component, _, _) = create_block(&mut runtime, TextBlockKind::Paragraph, 0);
    let (second_component, _, _) =
        create_block(&mut runtime, TextBlockKind::Heading { level: 2 }, 0);

    assert_eq!(
        runtime.text_block_order().unwrap(),
        vec![second_component, first_component]
    );
}

#[test]
fn remote_apply_materializes_text_block_and_patch() {
    let document_id = DocumentId::default();
    let scope_id = ScopeId::default();
    let mut source = DocumentRuntime::new(
        document_id,
        scope_id,
        actor("0000000000000000000000000000000a"),
    );
    let (component_id, text_id, created) = create_block(&mut source, TextBlockKind::Paragraph, 0);

    let mut target = DocumentRuntime::new(
        document_id,
        scope_id,
        actor("0000000000000000000000000000000b"),
    );
    let applied = target.apply_change(&created.outbound_change).unwrap();

    assert_eq!(applied.accepted_changes, 1);
    assert_eq!(
        applied.patches,
        vec![Patch::ComponentInserted {
            component_id,
            parent: PlacementTarget::ScopeRoot,
            index: 0,
        }]
    );
    assert_eq!(target.text_block_order().unwrap(), vec![component_id]);
    assert_eq!(target.visible_text(text_id), "");
    assert_eq!(target.state_hash().unwrap(), source.state_hash().unwrap());
}

#[test]
fn text_block_creation_in_a_failing_transaction_leaves_no_mutation() {
    // The equivalent of the typed duplicate-owner refusal: a transaction whose second creation is
    // refused (its index is out of range) changes nothing, including the first creation.
    let mut runtime = runtime_for("00000000000000000000000000000001");
    let before = runtime.state_hash().unwrap();
    let paragraph = |block_index| (TextBlockKind::Paragraph, block_index);

    assert!(sugar::transact_text_blocks(
        &mut runtime,
        TransactionMetadata::default(),
        &[paragraph(0), paragraph(5)],
    )
    .is_err());
    assert_eq!(runtime.state_hash().unwrap(), before);
    assert!(runtime.text_block_order().unwrap().is_empty());

    let committed = sugar::transact_text_block(
        &mut runtime,
        TransactionMetadata::default(),
        TextBlockKind::Paragraph,
        0,
    )
    .unwrap();
    let body = ChangeBody::decode_canonical(&committed.outbound_change).unwrap();
    assert_eq!(body.actor_sequence(), 1);
    assert_eq!(runtime.text_block_order().unwrap().len(), 1);
}

#[test]
fn two_creations_in_one_transaction_are_distinct_components() {
    // The typed model refused a repeated component identity. The generic model derives one identity
    // per creating operation, so each creation is its own component and the second precedes the first.
    let mut runtime = runtime_for("00000000000000000000000000000001");
    let paragraph = |block_index| (TextBlockKind::Paragraph, block_index);
    let result = sugar::transact_text_blocks(
        &mut runtime,
        TransactionMetadata::default(),
        &[paragraph(0), paragraph(0)],
    )
    .unwrap();
    let components: Vec<ComponentId> = result
        .created
        .iter()
        .filter_map(|identity| match identity {
            CreatedIdentity::Component(component) => Some(*component),
            CreatedIdentity::Text(_)
            | CreatedIdentity::Comment(_)
            | CreatedIdentity::RootText(_) => None,
        })
        .collect();
    assert_eq!(components.len(), 2);
    assert_ne!(components[0], components[1]);
    assert_eq!(
        runtime.text_block_order().unwrap(),
        vec![components[1], components[0]]
    );
}

#[test]
fn second_text_block_owner_is_rejected_atomically() {
    let mut runtime = runtime_for("00000000000000000000000000000001");
    let (first, _, _) = create_block(&mut runtime, TextBlockKind::Paragraph, 0);
    let before = runtime.state_hash().unwrap();
    // The order holds one block, so index 2 is outside it.
    assert!(sugar::transact_text_block(
        &mut runtime,
        TransactionMetadata::default(),
        TextBlockKind::Paragraph,
        2,
    )
    .is_err());
    assert_eq!(runtime.state_hash().unwrap(), before);
    assert_eq!(runtime.text_block_order().unwrap(), vec![first]);
}

#[test]
fn cross_actor_block_references_survive_snapshot_validation() {
    let mut runtime = runtime_for("ffffffffffffffffffffffffffffffff");
    let (parent, _, _) = create_block(&mut runtime, TextBlockKind::Paragraph, 0);
    runtime.set_actor(actor("00000000000000000000000000000001"));
    let (child, _, _) = create_block(&mut runtime, TextBlockKind::Paragraph, 1);

    assert_eq!(runtime.text_block_order().unwrap(), vec![parent, child]);
    let bytes = runtime.current_snapshot().snapshot_blob_bytes().unwrap();
    let validated = Snapshot::decode_canonical(&bytes).unwrap();
    let restored =
        DocumentRuntime::from_snapshot(validated, actor("00000000000000000000000000000002"))
            .unwrap();
    assert_eq!(restored.text_block_order().unwrap(), vec![parent, child]);
}

#[test]
fn invalid_pending_child_does_not_block_valid_parent() {
    let parent_actor = actor("0000000000000000000000000000000a");
    // The parent creates its root text (operation 36 at index 0) and inserts into it.
    let text_id = root_text_of(parent_actor, 1, 0);
    let parent_body = ChangeBody::new(ChangeBodyInit {
        document_id: DocumentId::default(),
        scope_id: ScopeId::default(),
        actor_id: parent_actor,
        actor_sequence: 1,
        dependencies: Vec::new(),
        transaction_id: TransactionId::default(),
        metadata: ChangeMetadata::default(),
        operations: vec![
            Operation::RootTextCreate,
            Operation::TextInsertRun(
                TextInsertRun::new(text_id, AtomRef::Start, AtomRef::End, "x").unwrap(),
            ),
        ],
    })
    .unwrap();
    let parent_id = parent_body.change_id().unwrap();
    let parent_bytes = parent_body.canonical_bytes().unwrap();
    let child_body = ChangeBody::new(ChangeBodyInit {
        document_id: DocumentId::default(),
        scope_id: ScopeId::default(),
        actor_id: actor("0000000000000000000000000000000b"),
        actor_sequence: 1,
        dependencies: vec![parent_id],
        transaction_id: TransactionId::default(),
        metadata: ChangeMetadata::default(),
        operations: vec![Operation::TextDeleteAtoms(TextDeleteAtoms {
            text_id,
            intervals: vec![AtomInterval {
                run_id: OperationId::new(parent_actor, 1, 1).unwrap(),
                start_scalar: 1,
                scalar_count: 1,
            }],
        })],
    })
    .unwrap();
    let child_id = child_body.change_id().unwrap();
    let child_bytes = child_body.canonical_bytes().unwrap();
    let mut runtime = DocumentRuntime::new(
        DocumentId::default(),
        ScopeId::default(),
        actor("0000000000000000000000000000000c"),
    );

    let pending = runtime.apply_change(&child_bytes).unwrap();
    assert_eq!(pending.accepted_changes, 0);
    assert_eq!(pending.pending_changes, 1);

    let accepted = runtime.apply_change(&parent_bytes).unwrap();
    assert_eq!(accepted.accepted_changes, 1);
    assert_eq!(accepted.pending_changes, 0);
    assert_eq!(runtime.visible_text(text_id), "x");
    assert!(runtime.graph().accepted().contains_key(&parent_id));
    assert!(runtime.graph().quarantined().contains(&child_id));
}
