//! The undo and redo stacks (roadmap step 3, RM4.12): fields, placements, and block creation.

use super::*;
use collab_types::{BlockRef, ComponentLifecycleState};

fn not_undoable() -> TransactionMetadata {
    TransactionMetadata {
        undoable: false,
        ..TransactionMetadata::default()
    }
}

fn create(type_id: &str) -> Command {
    Command::CreateComponent {
        definition: official_key(type_id),
        initial_fields: BTreeMap::new(),
        references: BTreeMap::new(),
    }
}

fn attach(component_id: ComponentId, target: &PlacementTarget, before: BlockRef) -> Command {
    Command::AttachComponent {
        component_id,
        target: target.clone(),
        before,
        after: BlockRef::End,
    }
}

/// An author with its outbound changes, so that a replica can be compared at the end.
struct Session {
    runtime: DocumentRuntime,
    changes: Vec<Vec<u8>>,
}

impl Session {
    fn new() -> Self {
        Self {
            runtime: runtime(0x51),
            changes: Vec::new(),
        }
    }

    fn run(&mut self, metadata: TransactionMetadata, commands: &[Command]) -> Vec<CreatedIdentity> {
        let result = self.runtime.transact(metadata, commands).unwrap();
        self.changes.push(result.outbound_change);
        result.created
    }

    /// Creates a component and attaches it as the last child of the root, in one transaction.
    fn block(&mut self, metadata: TransactionMetadata, type_id: &str) -> ComponentId {
        let last = self
            .children()
            .last()
            .map_or(BlockRef::Start, |last| BlockRef::Component(*last));
        let created = self.run(metadata.clone(), &[create(type_id)]);
        let component_id = match created.first() {
            Some(CreatedIdentity::Component(component_id)) => *component_id,
            other => panic!("the creation reports its component first: {other:?}"),
        };
        self.run(
            metadata,
            &[attach(component_id, &PlacementTarget::ScopeRoot, last)],
        );
        component_id
    }

    fn undo(&mut self) -> bool {
        match self.runtime.undo().unwrap() {
            Some(result) => {
                self.changes.push(result.outbound_change);
                true
            }
            None => false,
        }
    }

    fn redo(&mut self) -> bool {
        match self.runtime.redo().unwrap() {
            Some(result) => {
                self.changes.push(result.outbound_change);
                true
            }
            None => false,
        }
    }

    fn children(&self) -> Vec<ComponentId> {
        self.runtime
            .children_view(&PlacementTarget::ScopeRoot)
            .unwrap()
    }

    fn lifecycle(&self, component_id: ComponentId) -> ComponentLifecycleState {
        self.runtime.component_view(component_id).unwrap().lifecycle
    }

    fn indent(&self, component_id: ComponentId) -> Option<CanonicalValue> {
        match self
            .runtime
            .component_view(component_id)
            .unwrap()
            .fields
            .get("indent")
        {
            Some(collab_history::FieldView::Value(value)) => value.clone(),
            other => panic!("indent is a register: {other:?}"),
        }
    }

    fn assert_replicates(&self) {
        let mut replica = runtime(0x52);
        for change in &self.changes {
            replica.apply_change(change).unwrap();
        }
        assert_eq!(
            replica.state_hash().unwrap(),
            self.runtime.state_hash().unwrap()
        );
    }
}

#[test]
fn field_writes_are_undone_and_redone_one_by_one() {
    let mut session = Session::new();
    let paragraph = session.block(not_undoable(), "core.paragraph");
    session.run(
        TransactionMetadata::default(),
        &[set_field(paragraph, "indent", None, MarkValue::Set(i(2)))],
    );
    session.run(
        TransactionMetadata::default(),
        &[set_field(paragraph, "indent", None, MarkValue::Set(i(4)))],
    );
    assert_eq!(session.indent(paragraph), Some(i(4)));
    assert!(session.undo());
    assert_eq!(session.indent(paragraph), Some(i(2)));
    assert!(session.undo());
    assert_eq!(session.indent(paragraph), None);
    assert!(!session.undo());
    assert!(session.redo());
    assert_eq!(session.indent(paragraph), Some(i(2)));
    assert!(session.redo());
    assert_eq!(session.indent(paragraph), Some(i(4)));
    session.assert_replicates();
}

#[test]
fn two_writes_of_one_group_are_undone_to_the_value_before_both() {
    let mut session = Session::new();
    let paragraph = session.block(not_undoable(), "core.paragraph");
    let grouped = || TransactionMetadata {
        undo_group: Some("drag".into()),
        ..TransactionMetadata::default()
    };
    session.run(
        grouped(),
        &[set_field(paragraph, "indent", None, MarkValue::Set(i(1)))],
    );
    session.run(
        grouped(),
        &[set_field(paragraph, "indent", None, MarkValue::Set(i(3)))],
    );
    assert!(session.undo());
    assert_eq!(session.indent(paragraph), None);
    assert!(session.redo());
    assert_eq!(session.indent(paragraph), Some(i(3)));
    session.assert_replicates();
}

#[test]
fn the_undo_of_a_field_write_keeps_a_later_write_of_another_actor() {
    let mut session = Session::new();
    let paragraph = session.block(not_undoable(), "core.paragraph");
    session.run(
        TransactionMetadata::default(),
        &[set_field(paragraph, "indent", None, MarkValue::Set(i(2)))],
    );
    let mut remote = runtime(0x53);
    for change in &session.changes {
        remote.apply_change(change).unwrap();
    }
    let foreign = remote
        .transact(
            TransactionMetadata::default(),
            &[set_field(paragraph, "indent", None, MarkValue::Set(i(5)))],
        )
        .unwrap();
    session
        .runtime
        .apply_change(&foreign.outbound_change)
        .unwrap();
    session.changes.push(foreign.outbound_change);
    assert!(!session.undo(), "the author's value no longer stands");
    assert_eq!(session.indent(paragraph), Some(i(5)));
    session.assert_replicates();
}

#[test]
fn a_created_block_is_tombstoned_by_undo_and_restored_by_redo() {
    let mut session = Session::new();
    let first = session.block(not_undoable(), "core.paragraph");
    // Created and attached in one transaction, then written.
    let created = session.run(TransactionMetadata::default(), &[create("core.paragraph")]);
    let (block, text) = match created.as_slice() {
        [CreatedIdentity::Component(block), CreatedIdentity::Text(text)] => (*block, *text),
        other => panic!("a paragraph reports its component and its text: {other:?}"),
    };
    session.run(
        TransactionMetadata {
            undo_group: Some("new block".into()),
            ..TransactionMetadata::default()
        },
        &[attach(
            block,
            &PlacementTarget::ScopeRoot,
            BlockRef::Component(first),
        )],
    );
    session.runtime.close_undo_group();
    session.run(
        TransactionMetadata::default(),
        &[Command::InsertText {
            text_id: text,
            scalar_index: 0,
            text: "hi".into(),
        }],
    );
    assert_eq!(session.children(), vec![first, block]);
    assert!(session.undo());
    assert_eq!(session.runtime.visible_text(text), "");
    assert!(session.undo(), "the attach is undone");
    assert_eq!(session.children(), vec![first]);
    assert!(session.redo());
    assert_eq!(
        session.children(),
        vec![first, block],
        "the same identity is back"
    );
    assert!(session.redo());
    assert_eq!(session.runtime.visible_text(text), "hi");
    session.assert_replicates();
}

#[test]
fn one_transaction_that_creates_and_attaches_is_retired_and_restored() {
    let mut session = Session::new();
    let first = session.block(not_undoable(), "core.paragraph");
    // A host that knows the identity before the commit does both in one transaction through the
    // handle interface.
    let handle = session
        .runtime
        .begin_transaction(TransactionMetadata::default())
        .unwrap();
    let created = session
        .runtime
        .execute(handle, create("core.paragraph"))
        .unwrap()
        .created;
    let block = match created.first() {
        Some(CreatedIdentity::Component(block)) => *block,
        other => panic!("the creation reports its component first: {other:?}"),
    };
    session
        .runtime
        .execute(
            handle,
            attach(
                block,
                &PlacementTarget::ScopeRoot,
                BlockRef::Component(first),
            ),
        )
        .unwrap();
    let committed = session.runtime.commit(handle).unwrap();
    session.changes.push(committed.outbound_change);
    assert_eq!(session.children(), vec![first, block]);
    assert!(session.undo());
    assert_eq!(session.children(), vec![first]);
    assert_eq!(
        session.lifecycle(block),
        ComponentLifecycleState::Tombstoned
    );
    assert!(session.redo());
    assert_eq!(session.children(), vec![first, block]);
    assert!(session.undo());
    assert_eq!(
        session.lifecycle(block),
        ComponentLifecycleState::Tombstoned
    );
    session.assert_replicates();
}

#[test]
fn a_created_block_with_text_of_another_actor_is_not_removed() {
    let mut session = Session::new();
    let handle = session
        .runtime
        .begin_transaction(TransactionMetadata::default())
        .unwrap();
    let created = session
        .runtime
        .execute(handle, create("core.paragraph"))
        .unwrap()
        .created;
    let (block, text) = match created.as_slice() {
        [CreatedIdentity::Component(block), CreatedIdentity::Text(text)] => (*block, *text),
        other => panic!("a paragraph reports its component and its text: {other:?}"),
    };
    session
        .runtime
        .execute(
            handle,
            attach(block, &PlacementTarget::ScopeRoot, BlockRef::Start),
        )
        .unwrap();
    let committed = session.runtime.commit(handle).unwrap();
    session.changes.push(committed.outbound_change);
    let mut remote = runtime(0x53);
    for change in &session.changes {
        remote.apply_change(change).unwrap();
    }
    let foreign = remote
        .transact(
            TransactionMetadata::default(),
            &[Command::InsertText {
                text_id: text,
                scalar_index: 0,
                text: "theirs".into(),
            }],
        )
        .unwrap();
    session
        .runtime
        .apply_change(&foreign.outbound_change)
        .unwrap();
    session.changes.push(foreign.outbound_change);
    assert!(!session.undo(), "nothing of the author is left to revert");
    assert_eq!(session.children(), vec![block]);
    assert_eq!(session.runtime.visible_text(text), "theirs");
    session.assert_replicates();
}

#[test]
fn a_move_a_detach_and_a_tombstone_are_undone_to_the_same_place() {
    let mut session = Session::new();
    let a = session.block(not_undoable(), "core.paragraph");
    let b = session.block(not_undoable(), "core.paragraph");
    let c = session.block(not_undoable(), "core.paragraph");
    assert_eq!(session.children(), vec![a, b, c]);
    // Move the last block to the front.
    session.run(
        TransactionMetadata::default(),
        &[Command::MoveComponent {
            component_id: c,
            target: PlacementTarget::ScopeRoot,
            before: BlockRef::Start,
            after: BlockRef::Component(a),
        }],
    );
    assert_eq!(session.children(), vec![c, a, b]);
    assert!(session.undo());
    assert_eq!(session.children(), vec![a, b, c]);
    assert!(session.redo());
    assert_eq!(session.children(), vec![c, a, b]);
    assert!(session.undo());
    // Detach the middle block.
    session.run(
        TransactionMetadata::default(),
        &[Command::DetachComponent { component_id: b }],
    );
    assert_eq!(session.children(), vec![a, c]);
    assert!(session.undo());
    assert_eq!(session.children(), vec![a, b, c]);
    assert!(session.redo());
    assert_eq!(session.children(), vec![a, c]);
    assert!(session.undo());
    // Tombstone the first block.
    session.run(
        TransactionMetadata::default(),
        &[Command::TombstoneComponent { component_id: a }],
    );
    assert_eq!(session.children(), vec![b, c]);
    assert!(session.undo());
    assert_eq!(session.children(), vec![a, b, c]);
    assert!(session.redo());
    assert_eq!(session.lifecycle(a), ComponentLifecycleState::Tombstoned);
    assert!(session.undo());
    assert_eq!(session.children(), vec![a, b, c]);
    session.assert_replicates();
}

fn content(parent: ComponentId) -> PlacementTarget {
    PlacementTarget::ComponentSlot {
        parent,
        slot: "content".into(),
    }
}

/// Three paragraphs and a quote at the root, none of them undoable.
fn page(session: &mut Session) -> (ComponentId, ComponentId, ComponentId, ComponentId) {
    let p1 = session.block(not_undoable(), "core.paragraph");
    let p2 = session.block(not_undoable(), "core.paragraph");
    let p3 = session.block(not_undoable(), "core.paragraph");
    let quote = session.block(not_undoable(), "core.blockquote");
    (p1, p2, p3, quote)
}

fn move_into(component_id: ComponentId, target: PlacementTarget) -> Command {
    Command::MoveComponent {
        component_id,
        target,
        before: BlockRef::Start,
        after: BlockRef::End,
    }
}

#[test]
fn two_detaches_of_one_transaction_are_undone_in_their_order() {
    // Review finding F3.
    let mut session = Session::new();
    let (p1, p2, p3, quote) = page(&mut session);
    session.run(
        TransactionMetadata::default(),
        &[
            Command::DetachComponent { component_id: p2 },
            Command::DetachComponent { component_id: p3 },
        ],
    );
    assert_eq!(session.children(), vec![p1, quote]);
    assert!(session.undo());
    assert_eq!(session.children(), vec![p1, p2, p3, quote]);
    assert!(session.redo());
    assert_eq!(session.children(), vec![p1, quote]);
    assert!(session.undo());
    assert_eq!(session.children(), vec![p1, p2, p3, quote]);
    session.assert_replicates();
}

#[test]
fn the_undo_of_the_detach_of_a_container_brings_back_its_children() {
    // Review finding F4.
    let mut session = Session::new();
    let (p1, p2, p3, quote) = page(&mut session);
    session.run(
        TransactionMetadata::default(),
        &[move_into(p1, content(quote))],
    );
    session.run(
        TransactionMetadata::default(),
        &[Command::DetachComponent {
            component_id: quote,
        }],
    );
    assert_eq!(session.children(), vec![p2, p3]);
    assert!(session.undo());
    assert_eq!(session.children(), vec![p2, p3, quote]);
    assert_eq!(
        session.runtime.children_view(&content(quote)).unwrap(),
        vec![p1],
        "the child is back in its slot"
    );
    assert!(session.undo());
    assert_eq!(session.children(), vec![p1, p2, p3, quote]);
    assert!(session.redo());
    assert!(session.redo());
    assert_eq!(session.children(), vec![p2, p3]);
    assert!(session.undo());
    assert_eq!(
        session.runtime.children_view(&content(quote)).unwrap(),
        vec![p1]
    );
    session.assert_replicates();
}

#[test]
fn the_tombstone_of_a_container_with_children_is_redone() {
    // Review finding F5.
    let mut session = Session::new();
    let (p1, p2, p3, quote) = page(&mut session);
    session.run(not_undoable(), &[move_into(p1, content(quote))]);
    session.run(
        TransactionMetadata::default(),
        &[Command::TombstoneComponent {
            component_id: quote,
        }],
    );
    assert_eq!(session.children(), vec![p2, p3]);
    assert!(session.undo());
    assert_eq!(session.children(), vec![p2, p3, quote]);
    assert_eq!(
        session.runtime.children_view(&content(quote)).unwrap(),
        vec![p1]
    );
    assert!(session.redo(), "the author's own tombstone is redone");
    assert_eq!(
        session.lifecycle(quote),
        ComponentLifecycleState::Tombstoned
    );
    assert!(!session.runtime.can_redo());
    assert!(session.undo());
    assert_eq!(session.children(), vec![p2, p3, quote]);
    session.assert_replicates();
}

#[test]
fn the_undo_of_a_move_keeps_a_later_move_of_another_actor() {
    // Review finding F6.
    let mut session = Session::new();
    let (p1, p2, p3, quote) = page(&mut session);
    session.run(
        TransactionMetadata::default(),
        &[Command::MoveComponent {
            component_id: p3,
            target: PlacementTarget::ScopeRoot,
            before: BlockRef::Start,
            after: BlockRef::Component(p1),
        }],
    );
    assert_eq!(session.children(), vec![p3, p1, p2, quote]);
    let mut remote = runtime(0x53);
    for change in &session.changes {
        remote.apply_change(change).unwrap();
    }
    let foreign = remote
        .transact(
            TransactionMetadata::default(),
            &[Command::MoveComponent {
                component_id: p3,
                target: PlacementTarget::ScopeRoot,
                before: BlockRef::Component(p1),
                after: BlockRef::Component(p2),
            }],
        )
        .unwrap();
    session
        .runtime
        .apply_change(&foreign.outbound_change)
        .unwrap();
    session.changes.push(foreign.outbound_change);
    assert_eq!(session.children(), vec![p1, p3, p2, quote]);
    assert!(
        !session.undo(),
        "the other actor placed the block after the author"
    );
    assert_eq!(session.children(), vec![p1, p3, p2, quote]);
    session.assert_replicates();
}

#[test]
fn a_restored_rule_and_a_detached_paragraph_are_undone_without_a_refusal() {
    // A sequence of the review probe that returned InvalidPlacement from an undo.
    let mut session = Session::new();
    let p1 = session.block(not_undoable(), "core.paragraph");
    let p2 = session.block(not_undoable(), "core.paragraph");
    let p3 = session.block(not_undoable(), "core.paragraph");
    let handle = session
        .runtime
        .begin_transaction(TransactionMetadata::default())
        .unwrap();
    let created = session
        .runtime
        .execute(handle, create("core.horizontal-rule"))
        .unwrap()
        .created;
    let rule = match created.first() {
        Some(CreatedIdentity::Component(rule)) => *rule,
        other => panic!("the creation reports its component first: {other:?}"),
    };
    session
        .runtime
        .execute(
            handle,
            attach(rule, &PlacementTarget::ScopeRoot, BlockRef::Component(p3)),
        )
        .unwrap();
    let committed = session.runtime.commit(handle).unwrap();
    session.changes.push(committed.outbound_change);
    assert!(session.undo());
    assert_eq!(session.lifecycle(rule), ComponentLifecycleState::Tombstoned);
    session.run(
        TransactionMetadata::default(),
        &[Command::DetachComponent { component_id: p2 }],
    );
    session.run(
        TransactionMetadata::default(),
        &[Command::RestoreComponent {
            component_id: rule,
            target: PlacementTarget::ScopeRoot,
            before: BlockRef::Component(p3),
            after: BlockRef::End,
        }],
    );
    assert_eq!(session.children(), vec![p1, p3, rule]);
    while session.undo() {}
    assert_eq!(session.children(), vec![p1, p2, p3]);
    assert_eq!(session.lifecycle(rule), ComponentLifecycleState::Tombstoned);
    session.assert_replicates();
}

#[test]
fn the_undo_of_a_tombstone_brings_back_a_child_that_was_placed_again_since() {
    // Probe class B.
    let mut session = Session::new();
    let (p1, p2, p3, quote) = page(&mut session);
    session.run(
        TransactionMetadata::default(),
        &[move_into(p1, content(quote))],
    );
    session.run(
        TransactionMetadata::default(),
        &[Command::TombstoneComponent {
            component_id: quote,
        }],
    );
    // The tombstone detached the child; the author attaches it at the root.
    session.run(
        TransactionMetadata::default(),
        &[attach(
            p1,
            &PlacementTarget::ScopeRoot,
            BlockRef::Component(p3),
        )],
    );
    assert_eq!(session.children(), vec![p2, p3, p1]);
    assert!(session.undo());
    assert_eq!(session.children(), vec![p2, p3]);
    assert!(session.undo());
    assert_eq!(session.children(), vec![p2, p3, quote]);
    assert_eq!(
        session.runtime.children_view(&content(quote)).unwrap(),
        vec![p1],
        "the child is back in the restored container"
    );
    assert!(session.undo());
    assert_eq!(session.children(), vec![p1, p2, p3, quote]);
    assert!(session.redo());
    assert!(session.redo());
    assert!(session.redo());
    assert_eq!(session.children(), vec![p2, p3, p1]);
    assert_eq!(
        session.lifecycle(quote),
        ComponentLifecycleState::Tombstoned
    );
    session.assert_replicates();
}

#[test]
fn a_container_restored_by_hand_is_undone_and_redone_without_a_refusal() {
    // Probe, seed 1425: the kernel attaches a descendant again by the latest tombstone of the
    // container, so the replay must decide by that tombstone too.
    let mut session = Session::new();
    let (p1, p2, p3, quote) = page(&mut session);
    session.run(
        TransactionMetadata::default(),
        &[move_into(p1, content(quote))],
    );
    session.run(
        TransactionMetadata::default(),
        &[Command::TombstoneComponent {
            component_id: quote,
        }],
    );
    session.run(
        TransactionMetadata::default(),
        &[Command::RestoreComponent {
            component_id: quote,
            target: PlacementTarget::ScopeRoot,
            before: BlockRef::Component(p3),
            after: BlockRef::End,
        }],
    );
    assert_eq!(session.children(), vec![p2, p3, quote]);
    assert_eq!(
        session.runtime.children_view(&content(quote)).unwrap(),
        vec![p1]
    );
    while session.undo() {}
    assert_eq!(session.children(), vec![p1, p2, p3, quote]);
    while session.redo() {}
    assert_eq!(session.children(), vec![p2, p3, quote]);
    assert_eq!(
        session.runtime.children_view(&content(quote)).unwrap(),
        vec![p1]
    );
    session.assert_replicates();
}
