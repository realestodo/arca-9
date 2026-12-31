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

/// Two actors that exchange every change, so that both hold the same document.
struct Pair {
    author: DocumentRuntime,
    peer: DocumentRuntime,
}

impl Pair {
    fn new() -> Self {
        Self {
            author: runtime(0x51),
            peer: runtime(0x53),
        }
    }

    fn authors(&mut self, metadata: TransactionMetadata, commands: &[Command]) {
        let result = self.author.transact(metadata, commands).unwrap();
        self.peer.apply_change(&result.outbound_change).unwrap();
    }

    fn peer_writes(&mut self, command: Command) {
        let result = self
            .peer
            .transact(TransactionMetadata::default(), &[command])
            .unwrap();
        self.author.apply_change(&result.outbound_change).unwrap();
    }

    /// Creates `type_id` as the last child of `target`, as one step of the open transaction.
    fn create_in(
        &mut self,
        handle: collab_types::TransactionHandle,
        type_id: &str,
        target: &PlacementTarget,
    ) -> (ComponentId, Option<TextId>) {
        let created = self
            .author
            .execute(handle, create(type_id))
            .unwrap()
            .created;
        let (component_id, text) = match created.as_slice() {
            [CreatedIdentity::Component(id)] => (*id, None),
            [CreatedIdentity::Component(id), CreatedIdentity::Text(text), ..] => (*id, Some(*text)),
            other => panic!("the creation reports its component first: {other:?}"),
        };
        self.author
            .execute(handle, attach(component_id, target, BlockRef::Start))
            .unwrap();
        (component_id, text)
    }

    /// A quote that holds one paragraph, created by one transaction of the author.
    fn nested(&mut self) -> (ComponentId, ComponentId, TextId) {
        let handle = self
            .author
            .begin_transaction(TransactionMetadata::default())
            .unwrap();
        let (quote, _) = self.create_in(handle, "core.blockquote", &PlacementTarget::ScopeRoot);
        let (paragraph, text) = self.create_in(handle, "core.paragraph", &content(quote));
        let committed = self.author.commit(handle).unwrap();
        self.peer.apply_change(&committed.outbound_change).unwrap();
        (quote, paragraph, text.expect("a paragraph owns its text"))
    }

    fn undo(&mut self) -> bool {
        match self.author.undo().unwrap() {
            Some(result) => {
                self.peer.apply_change(&result.outbound_change).unwrap();
                true
            }
            None => false,
        }
    }

    fn redo(&mut self) -> bool {
        match self.author.redo().unwrap() {
            Some(result) => {
                self.peer.apply_change(&result.outbound_change).unwrap();
                true
            }
            None => false,
        }
    }

    fn lifecycle(&self, component_id: ComponentId) -> ComponentLifecycleState {
        self.peer.component_view(component_id).unwrap().lifecycle
    }

    fn is_attached(&self, component_id: ComponentId) -> bool {
        matches!(
            self.lifecycle(component_id),
            ComponentLifecycleState::Attached { .. }
        )
    }

    fn field(&self, component_id: ComponentId, field: &str) -> Option<CanonicalValue> {
        match self
            .peer
            .component_view(component_id)
            .unwrap()
            .fields
            .get(field)
        {
            Some(collab_history::FieldView::Value(value)) => value.clone(),
            other => panic!("{field} is a register: {other:?}"),
        }
    }

    fn assert_converged(&self) {
        assert_eq!(
            self.author.state_hash().unwrap(),
            self.peer.state_hash().unwrap()
        );
    }
}

#[test]
fn a_created_container_stays_when_a_block_created_with_it_holds_text_of_another_actor() {
    let mut pair = Pair::new();
    let (quote, paragraph, text) = pair.nested();
    pair.peer_writes(Command::InsertText {
        text_id: text,
        scalar_index: 0,
        text: "theirs".into(),
    });
    pair.undo();
    assert!(
        pair.is_attached(quote),
        "the container still shows the text"
    );
    assert!(pair.is_attached(paragraph));
    assert_eq!(pair.peer.visible_text(text), "theirs");
    pair.assert_converged();
}

#[test]
fn a_created_container_and_its_block_are_retired_together_when_nobody_else_wrote_in_them() {
    let mut pair = Pair::new();
    let (quote, paragraph, _) = pair.nested();
    assert!(pair.undo());
    assert_eq!(pair.lifecycle(quote), ComponentLifecycleState::Tombstoned);
    assert_eq!(
        pair.lifecycle(paragraph),
        ComponentLifecycleState::Tombstoned
    );
    assert!(pair.redo());
    assert!(pair.is_attached(quote) && pair.is_attached(paragraph));
    pair.assert_converged();
}

#[test]
fn a_container_created_after_its_block_stays_when_the_block_holds_text_of_another_actor() {
    // The undo reaches the container first here, before it decides about the block.
    let mut pair = Pair::new();
    let handle = pair
        .author
        .begin_transaction(TransactionMetadata::default())
        .unwrap();
    let paragraph = pair
        .author
        .execute(handle, create("core.paragraph"))
        .unwrap()
        .created;
    let (paragraph, text) = match paragraph.as_slice() {
        [CreatedIdentity::Component(block), CreatedIdentity::Text(text)] => (*block, *text),
        other => panic!("a paragraph reports its component and its text: {other:?}"),
    };
    let (quote, _) = pair.create_in(handle, "core.blockquote", &PlacementTarget::ScopeRoot);
    pair.author
        .execute(handle, attach(paragraph, &content(quote), BlockRef::Start))
        .unwrap();
    let committed = pair.author.commit(handle).unwrap();
    pair.peer.apply_change(&committed.outbound_change).unwrap();
    pair.peer_writes(Command::InsertText {
        text_id: text,
        scalar_index: 0,
        text: "theirs".into(),
    });
    pair.undo();
    assert!(pair.is_attached(quote) && pair.is_attached(paragraph));
    assert_eq!(pair.peer.visible_text(text), "theirs");
    pair.assert_converged();
}

#[test]
fn a_group_created_around_an_existing_block_goes_away_and_the_block_stays() {
    let mut pair = Pair::new();
    let (first, _, _) = pair.nested();
    pair.author.close_undo_group();
    let handle = pair
        .author
        .begin_transaction(TransactionMetadata::default())
        .unwrap();
    let created = pair
        .author
        .execute(handle, create("core.blockquote"))
        .unwrap()
        .created;
    let group = match created.first() {
        Some(CreatedIdentity::Component(group)) => *group,
        other => panic!("the creation reports its component first: {other:?}"),
    };
    for command in [
        attach(
            group,
            &PlacementTarget::ScopeRoot,
            BlockRef::Component(first),
        ),
        move_into(first, content(group)),
    ] {
        pair.author.execute(handle, command).unwrap();
    }
    let committed = pair.author.commit(handle).unwrap();
    pair.peer.apply_change(&committed.outbound_change).unwrap();
    assert!(pair.undo());
    assert_eq!(pair.lifecycle(group), ComponentLifecycleState::Tombstoned);
    assert_eq!(
        pair.peer
            .children_view(&PlacementTarget::ScopeRoot)
            .unwrap(),
        vec![first]
    );
    pair.assert_converged();
}

#[test]
fn a_created_block_with_a_field_of_another_actor_is_not_removed() {
    let mut pair = Pair::new();
    let (quote, paragraph, _) = pair.nested();
    pair.peer_writes(set_field(paragraph, "indent", None, MarkValue::Set(i(5))));
    pair.undo();
    assert!(pair.is_attached(quote) && pair.is_attached(paragraph));
    assert_eq!(pair.field(paragraph, "indent"), Some(i(5)));
    pair.assert_converged();
}

#[test]
fn the_undo_of_a_field_write_keeps_an_equal_later_write_of_another_actor() {
    let mut pair = Pair::new();
    let (_, paragraph, _) = pair.nested();
    pair.author.close_undo_group();
    pair.authors(
        TransactionMetadata::default(),
        &[set_field(paragraph, "indent", None, MarkValue::Set(i(2)))],
    );
    pair.peer_writes(set_field(paragraph, "indent", None, MarkValue::Set(i(2))));
    pair.undo();
    assert_eq!(pair.field(paragraph, "indent"), Some(i(2)));
    assert!(pair.is_attached(paragraph));
    pair.assert_converged();
}

/// The runtime that a session continues with after it caught up from its own snapshot.
fn replaced(previous: &mut DocumentRuntime, actor: ActorId) -> DocumentRuntime {
    let bytes = previous.current_snapshot().snapshot_blob_bytes().unwrap();
    let snapshot = Snapshot::decode_canonical(&bytes).unwrap();
    let mut next = DocumentRuntime::from_snapshot(snapshot, actor).unwrap();
    assert!(next.adopt_undo_history(previous));
    next
}

/// Edits of every kind that the stacks can revert, each one its own entry.
fn edit_everything(session: &mut Session) -> (ComponentId, ComponentId, TextId) {
    let quote = session.block(TransactionMetadata::default(), "core.blockquote");
    let created = session.run(TransactionMetadata::default(), &[create("core.paragraph")]);
    let (paragraph, text) = match created.as_slice() {
        [CreatedIdentity::Component(block), CreatedIdentity::Text(text)] => (*block, *text),
        other => panic!("a paragraph reports its component and its text: {other:?}"),
    };
    let steps = [
        attach(
            paragraph,
            &PlacementTarget::ScopeRoot,
            BlockRef::Component(quote),
        ),
        Command::InsertText {
            text_id: text,
            scalar_index: 0,
            text: "one two".into(),
        },
        Command::SetMark {
            text_id: text,
            start_scalar: 0,
            end_scalar: 3,
            key: "core.bold".into(),
            value: b(true),
            boundary_mode: collab_types::MarkBoundaryMode::Expanding,
        },
        Command::DeleteText {
            text_id: text,
            start_scalar: 2,
            end_scalar: 5,
        },
        set_field(paragraph, "indent", None, MarkValue::Set(i(2))),
        set_field(paragraph, "indent", None, MarkValue::Set(i(3))),
        move_into(paragraph, content(quote)),
        Command::TombstoneComponent {
            component_id: quote,
        },
    ];
    for step in steps {
        session.runtime.close_undo_group();
        session.run(TransactionMetadata::default(), &[step]);
    }
    (quote, paragraph, text)
}

type Shown = (
    Vec<ComponentId>,
    Vec<ComponentId>,
    ComponentLifecycleState,
    Option<CanonicalValue>,
    String,
);

fn shown(session: &Session, ids: (ComponentId, ComponentId, TextId)) -> Shown {
    let (quote, paragraph, text) = ids;
    (
        session.children(),
        session.runtime.children_view(&content(quote)).unwrap(),
        session.lifecycle(paragraph),
        session.indent(paragraph),
        session.runtime.visible_text(text).to_string(),
    )
}

#[test]
fn a_session_that_caught_up_from_a_snapshot_undoes_and_redoes_the_same_changes() {
    let mut kept = Session::new();
    edit_everything(&mut kept);
    let mut caught_up = Session::new();
    edit_everything(&mut caught_up);
    assert!(kept.undo() && caught_up.undo(), "both stacks hold an entry");
    let actor = caught_up.runtime.actor_id();
    caught_up.runtime = replaced(&mut caught_up.runtime, actor);
    while kept.undo() {}
    while caught_up.undo() {}
    while kept.redo() {}
    while caught_up.redo() {}
    assert_eq!(kept.changes, caught_up.changes);
    caught_up.assert_replicates();
}

#[test]
fn a_session_that_changes_its_actor_undoes_and_redoes_to_the_same_document() {
    let mut kept = Session::new();
    let ids = edit_everything(&mut kept);
    let mut rotated = Session::new();
    assert_eq!(edit_everything(&mut rotated), ids);
    let mut actor = 0x60;
    let mut steps = 0;
    // A new actor before every step, so that each entry was recorded by an earlier actor.
    for undo in [true, false, true] {
        loop {
            actor += 1;
            rotated.runtime = replaced(&mut rotated.runtime, ActorId::from_bytes([actor; 16]));
            let (one, other) = if undo {
                (kept.undo(), rotated.undo())
            } else {
                (kept.redo(), rotated.redo())
            };
            assert_eq!(one, other);
            assert_eq!(shown(&kept, ids), shown(&rotated, ids));
            if !one {
                break;
            }
            steps += 1;
        }
    }
    assert!(steps >= 27, "every entry was replayed: {steps}");
    rotated.assert_replicates();
}

#[test]
fn a_replacement_that_lacks_a_change_of_the_session_starts_with_empty_stacks() {
    let mut session = Session::new();
    let paragraph = session.block(TransactionMetadata::default(), "core.paragraph");
    let bytes = session
        .runtime
        .current_snapshot()
        .snapshot_blob_bytes()
        .unwrap();
    session.run(
        TransactionMetadata::default(),
        &[set_field(paragraph, "indent", None, MarkValue::Set(i(2)))],
    );
    let older = Snapshot::decode_canonical(&bytes).unwrap();
    let mut next = DocumentRuntime::from_snapshot(older, session.runtime.actor_id()).unwrap();
    assert!(!next.adopt_undo_history(&mut session.runtime));
    assert!(!next.can_undo());
    assert!(session.undo(), "the session keeps its history");
}

#[test]
fn a_container_that_gets_its_block_back_stays_when_the_block_holds_text_of_another_actor() {
    // The block was created in the first container and moved to the second one, so the first one
    // holds it again only while the undo runs.
    let mut pair = Pair::new();
    let handle = pair
        .author
        .begin_transaction(TransactionMetadata::default())
        .unwrap();
    let (first, _) = pair.create_in(handle, "core.blockquote", &PlacementTarget::ScopeRoot);
    let (paragraph, text) = pair.create_in(handle, "core.paragraph", &content(first));
    let created = pair
        .author
        .execute(handle, create("core.blockquote"))
        .unwrap()
        .created;
    let second = match created.first() {
        Some(CreatedIdentity::Component(second)) => *second,
        other => panic!("the creation reports its component first: {other:?}"),
    };
    for command in [
        attach(
            second,
            &PlacementTarget::ScopeRoot,
            BlockRef::Component(first),
        ),
        move_into(paragraph, content(second)),
    ] {
        pair.author.execute(handle, command).unwrap();
    }
    let committed = pair.author.commit(handle).unwrap();
    pair.peer.apply_change(&committed.outbound_change).unwrap();
    pair.peer_writes(Command::InsertText {
        text_id: text.unwrap(),
        scalar_index: 0,
        text: "theirs".into(),
    });
    pair.undo();
    assert!(
        pair.is_attached(paragraph),
        "the text of the peer is visible"
    );
    assert!(pair.is_attached(first), "its container holds that text");
    pair.assert_converged();
}

/// A paragraph of the author whose indent the peer set to `theirs` and the author then to 7.
fn overwritten(pair: &mut Pair, mine: Option<i128>, theirs: i128) -> ComponentId {
    let (_, paragraph, _) = pair.nested();
    let indent = |value| set_field(paragraph, "indent", None, MarkValue::Set(i(value)));
    if let Some(mine) = mine {
        pair.author.close_undo_group();
        pair.authors(TransactionMetadata::default(), &[indent(mine)]);
    }
    pair.peer_writes(indent(theirs));
    pair.author.close_undo_group();
    pair.authors(TransactionMetadata::default(), &[indent(7)]);
    paragraph
}

#[test]
fn a_value_of_another_actor_that_an_undo_brought_back_keeps_its_block() {
    let mut pair = Pair::new();
    let paragraph = overwritten(&mut pair, None, 5);
    assert!(pair.undo());
    assert_eq!(pair.field(paragraph, "indent"), Some(i(5)));
    pair.undo();
    assert!(pair.is_attached(paragraph));
    assert_eq!(pair.field(paragraph, "indent"), Some(i(5)));
    pair.assert_converged();
}

#[test]
fn a_value_of_another_actor_that_an_undo_brought_back_is_not_reverted_as_an_equal_own_value() {
    let mut pair = Pair::new();
    let paragraph = overwritten(&mut pair, Some(5), 5);
    assert!(pair.undo());
    pair.undo();
    assert_eq!(pair.field(paragraph, "indent"), Some(i(5)));
    pair.assert_converged();
}

#[test]
fn what_another_session_writes_with_an_actor_that_this_session_gave_back_is_not_its_own() {
    // Two sessions of one device take turns with one leased actor.
    let leased = ActorId::from_bytes([0x71; 16]);
    let private = ActorId::from_bytes([0x72; 16]);
    for lease_again in [false, true] {
        let mut pair = Pair::new();
        pair.author = replaced(&mut pair.author, leased);
        let (quote, paragraph, text) = pair.nested();
        pair.author = replaced(&mut pair.author, private);
        pair.peer = replaced(&mut pair.peer, leased);
        pair.peer_writes(Command::InsertText {
            text_id: text,
            scalar_index: 0,
            text: "theirs".into(),
        });
        if lease_again {
            pair.author = replaced(&mut pair.author, leased);
        }
        pair.undo();
        assert!(pair.is_attached(quote) && pair.is_attached(paragraph));
        assert_eq!(pair.peer.visible_text(text), "theirs");
        pair.assert_converged();
    }
}

#[test]
fn a_mark_of_another_actor_that_an_undo_brought_back_keeps_its_block() {
    let mut pair = Pair::new();
    let handle = pair
        .author
        .begin_transaction(TransactionMetadata::default())
        .unwrap();
    let (paragraph, text) = pair.create_in(handle, "core.paragraph", &PlacementTarget::ScopeRoot);
    let text_id = text.unwrap();
    pair.author
        .execute(
            handle,
            Command::InsertText {
                text_id,
                scalar_index: 0,
                text: "word".into(),
            },
        )
        .unwrap();
    let committed = pair.author.commit(handle).unwrap();
    pair.peer.apply_change(&committed.outbound_change).unwrap();
    let boundary_mode = collab_types::MarkBoundaryMode::Expanding;
    pair.peer_writes(Command::SetMark {
        text_id,
        start_scalar: 0,
        end_scalar: 4,
        key: "core.bold".into(),
        value: b(true),
        boundary_mode,
    });
    pair.author.close_undo_group();
    pair.authors(
        TransactionMetadata::default(),
        &[Command::ClearMark {
            text_id,
            start_scalar: 0,
            end_scalar: 4,
            key: "core.bold".into(),
            boundary_mode,
        }],
    );
    assert!(pair.undo());
    pair.undo();
    assert!(pair.is_attached(paragraph));
    pair.assert_converged();
}

#[test]
fn a_write_over_a_value_that_an_undo_brought_back_is_redone_and_undone() {
    let mut pair = Pair::new();
    let paragraph = overwritten(&mut pair, None, 5);
    for _ in 0..2 {
        assert!(pair.undo());
        assert_eq!(pair.field(paragraph, "indent"), Some(i(5)));
        assert!(pair.redo());
        assert_eq!(pair.field(paragraph, "indent"), Some(i(7)));
    }
    // The author now writes the value of the peer: that write is the author's own.
    pair.author.close_undo_group();
    pair.authors(
        TransactionMetadata::default(),
        &[set_field(paragraph, "indent", None, MarkValue::Set(i(5)))],
    );
    assert!(pair.undo());
    assert_eq!(pair.field(paragraph, "indent"), Some(i(7)));
    pair.assert_converged();
}

#[test]
fn one_entry_that_wrote_over_a_value_of_another_actor_brings_that_value_back() {
    let grouped = || TransactionMetadata {
        undo_group: Some("one step".into()),
        ..TransactionMetadata::default()
    };
    let indent = |id, value| set_field(id, "indent", None, MarkValue::Set(i(value)));
    // The entry also created the block, or wrote the value of the peer first.
    for (creates, first) in [
        (true, None),
        (true, Some(5)),
        (false, None),
        (false, Some(5)),
    ] {
        let mut pair = Pair::new();
        let metadata = if creates { grouped() } else { not_undoable() };
        let handle = pair.author.begin_transaction(metadata).unwrap();
        let (block, _) = pair.create_in(handle, "core.paragraph", &PlacementTarget::ScopeRoot);
        let committed = pair.author.commit(handle).unwrap();
        pair.peer.apply_change(&committed.outbound_change).unwrap();
        if let Some(value) = first {
            pair.authors(grouped(), &[indent(block, value)]);
        }
        pair.peer_writes(indent(block, 5));
        pair.authors(grouped(), &[indent(block, 7)]);
        pair.authors(grouped(), &[indent(block, 9)]);
        assert_eq!(pair.author.undo_depth(), 1);
        assert!(pair.undo());
        assert!(
            pair.is_attached(block),
            "creates: {creates}, first: {first:?}"
        );
        assert_eq!(pair.field(block, "indent"), Some(i(5)));
        assert!(pair.redo());
        assert_eq!(pair.field(block, "indent"), Some(i(9)));
        pair.assert_converged();
    }
}
