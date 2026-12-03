//! Runtime tests: the undo and redo stacks (roadmap step 3, RM4.12), text edits.

use super::*;
use crate::document::DocumentRuntime;
use collab_types::inline_catalog::InlineKind;
use collab_types::CanonicalValue;

fn author() -> DocumentRuntime {
    DocumentRuntime::new(
        DocumentId::default(),
        ScopeId::default(),
        actor("000000000000000000000000000000a1"),
    )
}

fn other(hex: &str) -> DocumentRuntime {
    DocumentRuntime::new(DocumentId::default(), ScopeId::default(), actor(hex))
}

/// A document with its outbound changes, so that a replica can be compared at the end.
struct Doc {
    runtime: DocumentRuntime,
    changes: Vec<Vec<u8>>,
    text: TextId,
}

impl Doc {
    fn new() -> Self {
        let mut runtime = author();
        let created = runtime
            .transact(TransactionMetadata::default(), &[Command::CreateRootText])
            .unwrap();
        let text = match created.created.as_slice() {
            [CreatedIdentity::RootText(text)] => *text,
            other => panic!("the root text creation reports its text: {other:?}"),
        };
        Self {
            runtime,
            changes: vec![created.outbound_change],
            text,
        }
    }

    fn run(&mut self, metadata: TransactionMetadata, commands: &[Command]) {
        let result = self.runtime.transact(metadata, commands).unwrap();
        self.changes.push(result.outbound_change);
    }

    fn type_at(&mut self, index: usize, text: &str) {
        self.run(
            TransactionMetadata::default(),
            &[Command::InsertText {
                text_id: self.text,
                scalar_index: index,
                text: text.into(),
            }],
        );
    }

    fn delete(&mut self, start: usize, end: usize) {
        self.run(
            TransactionMetadata::default(),
            &[Command::DeleteText {
                text_id: self.text,
                start_scalar: start,
                end_scalar: end,
            }],
        );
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

    fn visible(&self) -> String {
        self.runtime.visible_text(self.text)
    }

    /// A replica that receives every change converges on the same state.
    fn assert_replicates(&self) {
        let mut replica = other("000000000000000000000000000000b2");
        for change in &self.changes {
            replica.apply_change(change).unwrap();
        }
        assert_eq!(
            replica.state_hash().unwrap(),
            self.runtime.state_hash().unwrap()
        );
        assert_eq!(replica.visible_text(self.text), self.visible());
    }
}

#[test]
fn typing_is_undone_and_redone_entry_by_entry() {
    let mut doc = Doc::new();
    assert!(!doc.runtime.can_undo());
    doc.type_at(0, "Hello");
    doc.type_at(5, " world");
    assert!(doc.runtime.can_undo());
    assert!(!doc.runtime.can_redo());
    assert!(doc.undo());
    assert_eq!(doc.visible(), "Hello");
    assert!(doc.runtime.can_redo());
    assert!(doc.undo());
    assert_eq!(doc.visible(), "");
    assert!(!doc.undo(), "an empty stack undoes nothing");
    assert!(doc.redo());
    assert_eq!(doc.visible(), "Hello");
    assert!(doc.redo());
    assert_eq!(doc.visible(), "Hello world");
    assert!(!doc.redo());
    assert!(doc.undo());
    assert_eq!(doc.visible(), "Hello");
    // A new edit ends what could be redone.
    doc.type_at(5, "!");
    assert!(!doc.runtime.can_redo());
    assert_eq!(doc.visible(), "Hello!");
    doc.assert_replicates();
}

#[test]
fn a_deletion_is_undone_by_inserting_the_text_again_where_it_was() {
    let mut doc = Doc::new();
    doc.type_at(0, "Hello brave world");
    doc.runtime.close_undo_group();
    doc.delete(5, 11);
    assert_eq!(doc.visible(), "Hello world");
    assert!(doc.undo());
    assert_eq!(doc.visible(), "Hello brave world");
    assert!(doc.redo());
    assert_eq!(doc.visible(), "Hello world");
    assert!(doc.undo());
    assert_eq!(doc.visible(), "Hello brave world");
    // The insertion below the restored deletion is still undone as a whole.
    assert!(doc.undo());
    assert_eq!(doc.visible(), "");
    assert!(doc.redo());
    assert_eq!(doc.visible(), "Hello brave world");
    doc.assert_replicates();
}

#[test]
fn consecutive_keystrokes_are_one_entry_until_the_group_is_closed() {
    let mut doc = Doc::new();
    for (index, letter) in ["h", "e", "l"].into_iter().enumerate() {
        doc.type_at(index, letter);
    }
    doc.runtime.close_undo_group();
    for (index, letter) in ["l", "o"].into_iter().enumerate() {
        doc.type_at(3 + index, letter);
    }
    assert_eq!(doc.visible(), "hello");
    assert!(doc.undo());
    assert_eq!(doc.visible(), "hel");
    assert!(doc.undo());
    assert_eq!(doc.visible(), "");
    assert!(!doc.undo());
    assert!(doc.redo());
    assert!(doc.redo());
    assert_eq!(doc.visible(), "hello");
    doc.assert_replicates();
}

#[test]
fn a_word_boundary_starts_a_new_entry_and_backspaces_are_one_entry() {
    let mut doc = Doc::new();
    for (index, letter) in ["a", "b", " ", "c", "d"].into_iter().enumerate() {
        doc.type_at(index, letter);
    }
    assert_eq!(doc.visible(), "ab cd");
    assert!(doc.undo());
    assert_eq!(doc.visible(), "ab ");
    assert!(doc.undo());
    assert_eq!(doc.visible(), "ab");
    assert!(doc.redo());
    assert!(doc.redo());
    assert_eq!(doc.visible(), "ab cd");
    doc.runtime.close_undo_group();
    // Three backspaces from the end.
    doc.delete(4, 5);
    doc.delete(3, 4);
    doc.delete(2, 3);
    assert_eq!(doc.visible(), "ab");
    assert!(doc.undo());
    assert_eq!(doc.visible(), "ab cd");
    assert!(doc.redo());
    assert_eq!(doc.visible(), "ab");
    doc.assert_replicates();
}

#[test]
fn one_transaction_that_inserts_and_deletes_is_undone_and_redone_whole() {
    let mut doc = Doc::new();
    let text_id = doc.text;
    doc.run(
        TransactionMetadata::default(),
        &[
            Command::InsertText {
                text_id,
                scalar_index: 0,
                text: "abcd".into(),
            },
            Command::DeleteText {
                text_id,
                start_scalar: 1,
                end_scalar: 3,
            },
        ],
    );
    assert_eq!(doc.visible(), "ad");
    assert!(doc.undo());
    assert_eq!(doc.visible(), "");
    assert!(doc.redo());
    assert_eq!(doc.visible(), "ad");
    assert!(doc.undo());
    assert_eq!(doc.visible(), "");
    doc.assert_replicates();
}

#[test]
fn text_restored_by_an_undo_goes_away_with_the_insertion_it_belonged_to() {
    let mut doc = Doc::new();
    doc.type_at(0, "abcd");
    doc.runtime.close_undo_group();
    doc.delete(1, 3);
    assert!(doc.undo());
    assert_eq!(doc.visible(), "abcd");
    assert!(doc.undo());
    assert_eq!(
        doc.visible(),
        "",
        "the restored bc belongs to the undone insertion"
    );
    assert!(doc.redo());
    assert_eq!(doc.visible(), "abcd");
    assert!(doc.redo());
    assert_eq!(doc.visible(), "ad");
    doc.assert_replicates();
}

#[test]
fn undo_keeps_the_text_of_another_actor() {
    let mut doc = Doc::new();
    doc.type_at(0, "abcd");
    // Another actor types inside the word.
    let mut remote = other("000000000000000000000000000000c3");
    for change in &doc.changes {
        remote.apply_change(change).unwrap();
    }
    let foreign = remote
        .transact(
            TransactionMetadata::default(),
            &[Command::InsertText {
                text_id: doc.text,
                scalar_index: 2,
                text: "XY".into(),
            }],
        )
        .unwrap();
    doc.runtime.apply_change(&foreign.outbound_change).unwrap();
    doc.changes.push(foreign.outbound_change);
    assert_eq!(doc.visible(), "abXYcd");
    assert!(doc.undo());
    assert_eq!(
        doc.visible(),
        "XY",
        "only the author's own insertion is undone"
    );
    assert!(doc.redo());
    assert_eq!(
        doc.visible(),
        "abXYcd",
        "the redo puts each part back where it was"
    );
    // The author deletes the foreign text and undoes that; then undoes its own insertion. The
    // restored foreign text is not part of the author's insertion and stays.
    doc.runtime.close_undo_group();
    let start = doc.visible().find("XY").unwrap();
    doc.delete(start, start + 2);
    assert!(doc.undo());
    assert!(doc.visible().contains("XY"));
    assert!(doc.undo());
    assert_eq!(doc.visible(), "XY");
    doc.assert_replicates();
}

#[test]
fn an_explicit_undo_group_joins_edits_that_are_not_adjacent() {
    let mut doc = Doc::new();
    doc.type_at(0, "one two");
    doc.runtime.close_undo_group();
    let grouped = || TransactionMetadata {
        undo_group: Some("rename".into()),
        ..TransactionMetadata::default()
    };
    let text_id = doc.text;
    doc.run(
        grouped(),
        &[Command::InsertText {
            text_id,
            scalar_index: 0,
            text: "A".into(),
        }],
    );
    doc.run(
        grouped(),
        &[Command::InsertText {
            text_id,
            scalar_index: 8,
            text: "B".into(),
        }],
    );
    assert_eq!(doc.visible(), "Aone twoB");
    assert!(doc.undo());
    assert_eq!(doc.visible(), "one two");
    assert!(doc.redo());
    assert_eq!(doc.visible(), "Aone twoB");
    doc.assert_replicates();
}

#[test]
fn a_deleted_inline_atom_comes_back_with_its_payload() {
    let mut doc = Doc::new();
    let text_id = doc.text;
    doc.type_at(0, "Hi there");
    doc.runtime.close_undo_group();
    let value = CanonicalValue::Map(vec![
        (
            CanonicalValue::Text("ref".into()),
            CanonicalValue::Text("user:1".into()),
        ),
        (
            CanonicalValue::Text("label".into()),
            CanonicalValue::Text("Ada".into()),
        ),
    ]);
    doc.run(
        TransactionMetadata::default(),
        &[Command::InsertInline {
            text_id,
            scalar_index: 2,
            kind: InlineKind::Mention,
            value: value.clone(),
        }],
    );
    doc.runtime.close_undo_group();
    assert_eq!(doc.visible().chars().count(), 9);
    // Delete "i", the atom, and the space after it.
    doc.delete(1, 4);
    assert_eq!(doc.visible(), "Hthere");
    assert!(doc.undo());
    assert_eq!(doc.visible().chars().count(), 9);
    let atoms = doc.runtime.inline_atoms(text_id).unwrap();
    let visible: Vec<_> = atoms
        .iter()
        .filter(|atom| atom.visible_scalar_index.is_some())
        .collect();
    assert_eq!(visible.len(), 1);
    assert_eq!(visible[0].visible_scalar_index, Some(2));
    assert_eq!(visible[0].value, value);
    assert!(doc.redo());
    assert_eq!(doc.visible(), "Hthere");
    assert!(doc.undo());
    // Undo of the atom's own insertion removes the restored atom too.
    assert!(doc.undo());
    assert_eq!(doc.visible(), "Hi there");
    doc.assert_replicates();
}

#[test]
fn a_transaction_marked_not_undoable_and_a_restored_runtime_have_no_entry() {
    let mut doc = Doc::new();
    let text_id = doc.text;
    doc.run(
        TransactionMetadata {
            undoable: false,
            ..TransactionMetadata::default()
        },
        &[Command::InsertText {
            text_id,
            scalar_index: 0,
            text: "fixed".into(),
        }],
    );
    assert!(!doc.runtime.can_undo());
    assert!(!doc.undo());
    assert_eq!(doc.visible(), "fixed");
    doc.type_at(5, "!");
    assert!(doc.runtime.can_undo());
    let snapshot = doc
        .runtime
        .current_snapshot()
        .snapshot_blob_bytes()
        .unwrap();
    let decoded = Snapshot::decode_canonical(&snapshot).unwrap();
    let restored =
        DocumentRuntime::from_snapshot(decoded, actor("000000000000000000000000000000d4")).unwrap();
    assert!(
        !restored.can_undo(),
        "the stacks belong to the session, not to the document"
    );
    assert!(!restored.can_redo());
}

fn bold(doc: &Doc) -> Vec<(usize, usize)> {
    doc.runtime
        .projected_mark_ranges(doc.text, "core.bold")
        .unwrap()
        .into_iter()
        .map(|(start, end, _)| (start, end))
        .collect()
}

fn set_bold(doc: &mut Doc, start: usize, end: usize) {
    let text_id = doc.text;
    doc.run(
        TransactionMetadata::default(),
        &[Command::SetMark {
            text_id,
            start_scalar: start,
            end_scalar: end,
            key: "core.bold".into(),
            value: CanonicalValue::Bool(true),
            boundary_mode: collab_types::MarkBoundaryMode::Fixed,
        }],
    );
}

fn clear_bold(doc: &mut Doc, start: usize, end: usize) {
    let text_id = doc.text;
    doc.run(
        TransactionMetadata::default(),
        &[Command::ClearMark {
            text_id,
            start_scalar: start,
            end_scalar: end,
            key: "core.bold".into(),
            boundary_mode: collab_types::MarkBoundaryMode::Fixed,
        }],
    );
}

#[test]
fn a_mark_is_undone_and_redone() {
    let mut doc = Doc::new();
    doc.type_at(0, "Hello world");
    set_bold(&mut doc, 0, 5);
    assert_eq!(bold(&doc), vec![(0, 5)]);
    assert!(doc.undo());
    assert_eq!(bold(&doc), vec![]);
    assert_eq!(
        doc.visible(),
        "Hello world",
        "the undo of the mark leaves the text"
    );
    assert!(doc.redo());
    assert_eq!(bold(&doc), vec![(0, 5)]);
    doc.assert_replicates();
}

#[test]
fn the_undo_of_a_clear_writes_back_what_each_part_showed() {
    let mut doc = Doc::new();
    doc.type_at(0, "Hello world");
    set_bold(&mut doc, 0, 5);
    // Clears a range that is half bold and half plain.
    clear_bold(&mut doc, 2, 8);
    assert_eq!(bold(&doc), vec![(0, 2)]);
    assert!(doc.undo());
    assert_eq!(bold(&doc), vec![(0, 5)]);
    assert!(doc.redo());
    assert_eq!(bold(&doc), vec![(0, 2)]);
    assert!(doc.undo());
    assert!(doc.undo());
    assert_eq!(bold(&doc), vec![]);
    doc.assert_replicates();
}

#[test]
fn deleted_text_comes_back_with_its_marks() {
    let mut doc = Doc::new();
    doc.type_at(0, "Hello world");
    set_bold(&mut doc, 6, 11);
    // The whole marked word is deleted: both ends of the mark sit on deleted atoms.
    doc.delete(6, 11);
    assert_eq!(doc.visible(), "Hello ");
    assert_eq!(bold(&doc), vec![]);
    assert!(doc.undo());
    assert_eq!(doc.visible(), "Hello world");
    assert_eq!(bold(&doc), vec![(6, 11)], "the restored word is bold again");
    assert!(doc.redo());
    assert_eq!(doc.visible(), "Hello ");
    assert!(doc.undo());
    assert_eq!(bold(&doc), vec![(6, 11)]);
    doc.assert_replicates();
}

#[test]
fn the_undo_of_a_mark_keeps_what_another_actor_wrote_over_it() {
    let mut doc = Doc::new();
    let text_id = doc.text;
    doc.run(
        TransactionMetadata {
            undoable: false,
            ..TransactionMetadata::default()
        },
        &[Command::InsertText {
            text_id,
            scalar_index: 0,
            text: "Hello world".into(),
        }],
    );
    set_bold(&mut doc, 0, 5);
    // Another actor, which saw the mark, clears part of it.
    let mut remote = other("000000000000000000000000000000c3");
    for change in &doc.changes {
        remote.apply_change(change).unwrap();
    }
    let foreign = remote
        .transact(
            TransactionMetadata::default(),
            &[Command::ClearMark {
                text_id,
                start_scalar: 0,
                end_scalar: 2,
                key: "core.bold".into(),
                boundary_mode: collab_types::MarkBoundaryMode::Fixed,
            }],
        )
        .unwrap();
    doc.runtime.apply_change(&foreign.outbound_change).unwrap();
    doc.changes.push(foreign.outbound_change);
    assert_eq!(bold(&doc), vec![(2, 5)]);
    // The undo removes the author's mark where it still shows, and writes nothing where the other
    // actor's clear stands.
    assert!(doc.undo());
    assert_eq!(bold(&doc), vec![]);
    assert!(doc.redo());
    assert_eq!(bold(&doc), vec![(2, 5)]);
    doc.assert_replicates();
}

#[test]
fn redone_text_goes_back_where_it_was_typed() {
    // Review finding F1: text typed inside earlier text, both undone and redone.
    let mut doc = Doc::new();
    doc.type_at(0, "t u");
    doc.runtime.close_undo_group();
    doc.type_at(2, "v");
    assert_eq!(doc.visible(), "t vu");
    assert!(doc.undo());
    assert!(doc.undo());
    assert_eq!(doc.visible(), "");
    assert!(doc.redo());
    assert_eq!(doc.visible(), "t u");
    assert!(doc.redo());
    assert_eq!(doc.visible(), "t vu");
    assert!(doc.undo());
    assert_eq!(doc.visible(), "t u");
    doc.assert_replicates();
}

#[test]
fn two_insertions_at_one_place_in_one_transaction_are_redone_in_order() {
    // Review finding F1, second reduction.
    let mut doc = Doc::new();
    let text_id = doc.text;
    doc.run(
        TransactionMetadata::default(),
        &[
            Command::InsertText {
                text_id,
                scalar_index: 0,
                text: "lm".into(),
            },
            Command::InsertText {
                text_id,
                scalar_index: 0,
                text: "rs".into(),
            },
        ],
    );
    assert_eq!(doc.visible(), "rslm");
    assert!(doc.undo());
    assert_eq!(doc.visible(), "");
    assert!(doc.redo());
    assert_eq!(doc.visible(), "rslm");
    doc.assert_replicates();
}

#[test]
fn a_mark_is_redone_when_text_around_it_was_restored() {
    // Review finding F2: an end of the mark sits next to an inline atom that was deleted.
    let mut doc = Doc::new();
    let text_id = doc.text;
    doc.type_at(0, "x");
    set_bold(&mut doc, 0, 1);
    doc.run(
        TransactionMetadata::default(),
        &[Command::InsertInline {
            text_id,
            scalar_index: 0,
            kind: InlineKind::Mention,
            value: CanonicalValue::Map(vec![
                (
                    CanonicalValue::Text("ref".into()),
                    CanonicalValue::Text("user:1".into()),
                ),
                (
                    CanonicalValue::Text("label".into()),
                    CanonicalValue::Text("Ada".into()),
                ),
            ]),
        }],
    );
    assert_eq!(bold(&doc), vec![(1, 2)]);
    assert!(doc.undo());
    assert!(doc.undo());
    assert!(doc.undo());
    assert_eq!(doc.visible(), "");
    assert!(doc.redo());
    assert_eq!(doc.visible(), "x");
    assert_eq!(bold(&doc), vec![]);
    assert!(doc.redo());
    assert_eq!(
        bold(&doc),
        vec![(0, 1)],
        "the mark is redone on the restored text"
    );
    assert!(doc.redo());
    assert_eq!(doc.visible().chars().count(), 2);
    assert_eq!(bold(&doc), vec![(1, 2)]);
    assert!(!doc.redo());
    doc.assert_replicates();
}

#[test]
fn an_undone_expanding_mark_does_not_come_back_on_restored_text() {
    // Review finding F9.
    let mut doc = Doc::new();
    let text_id = doc.text;
    doc.type_at(0, "v");
    doc.run(
        TransactionMetadata::default(),
        &[Command::SetMark {
            text_id,
            start_scalar: 0,
            end_scalar: 1,
            key: "core.bold".into(),
            value: CanonicalValue::Bool(true),
            boundary_mode: collab_types::MarkBoundaryMode::Expanding,
        }],
    );
    assert_eq!(bold(&doc), vec![(0, 1)]);
    assert!(doc.undo());
    assert!(doc.undo());
    assert!(doc.redo());
    assert_eq!(doc.visible(), "v");
    assert_eq!(bold(&doc), vec![], "the mark was undone before the text");
    doc.assert_replicates();
}

#[test]
fn typing_after_an_undo_starts_a_new_entry() {
    // Review finding F10.
    let mut doc = Doc::new();
    doc.type_at(0, "a");
    doc.runtime.close_undo_group();
    doc.type_at(1, "b");
    assert!(doc.undo());
    assert_eq!(doc.visible(), "a");
    doc.type_at(1, "k");
    assert_eq!(doc.visible(), "ak");
    assert!(doc.undo());
    assert_eq!(doc.visible(), "a");
    doc.assert_replicates();
}

#[test]
fn a_change_with_no_inverse_also_ends_what_could_be_redone() {
    // Review finding F12: a committed clear of a range that shows no mark.
    let mut doc = Doc::new();
    doc.type_at(0, "hello");
    doc.runtime.close_undo_group();
    doc.type_at(5, "a");
    assert!(doc.undo());
    assert!(doc.runtime.can_redo());
    clear_bold(&mut doc, 0, 2);
    assert!(!doc.runtime.can_redo());
    doc.assert_replicates();
}

#[test]
fn each_stack_keeps_its_newest_thousand_entries() {
    // Review finding F8: a long session does not grow the stacks without bound.
    let mut doc = Doc::new();
    for index in 0..1005 {
        doc.type_at(index, "x");
        doc.runtime.close_undo_group();
    }
    let mut undone = 0;
    while doc.undo() {
        undone += 1;
    }
    assert_eq!(undone, 1000);
    assert_eq!(doc.visible().chars().count(), 5);
    let mut redone = 0;
    while doc.redo() {
        redone += 1;
    }
    assert_eq!(redone, 1000);
    assert_eq!(doc.visible().chars().count(), 1005);
}

#[test]
fn restored_text_shows_the_marks_it_showed_when_it_was_deleted_and_no_other() {
    // Probe class A: a span that reaches over the place of the deletion also covers the atoms
    // that an undo inserts there. The restored text comes back as it was.
    let mut doc = Doc::new();
    let text_id = doc.text;
    doc.run(
        TransactionMetadata {
            undoable: false,
            ..TransactionMetadata::default()
        },
        &[Command::InsertText {
            text_id,
            scalar_index: 0,
            text: "abc".into(),
        }],
    );
    doc.delete(1, 2);
    assert_eq!(doc.visible(), "ac");
    // Another actor, which saw the deletion, marks the two letters around the gap.
    let mut remote = other("000000000000000000000000000000c3");
    for change in &doc.changes {
        remote.apply_change(change).unwrap();
    }
    let foreign = remote
        .transact(
            TransactionMetadata::default(),
            &[Command::SetMark {
                text_id,
                start_scalar: 0,
                end_scalar: 2,
                key: "core.bold".into(),
                value: CanonicalValue::Bool(true),
                boundary_mode: collab_types::MarkBoundaryMode::Fixed,
            }],
        )
        .unwrap();
    doc.runtime.apply_change(&foreign.outbound_change).unwrap();
    doc.changes.push(foreign.outbound_change);
    assert_eq!(bold(&doc), vec![(0, 2)]);
    assert!(doc.undo());
    assert_eq!(doc.visible(), "abc");
    assert_eq!(
        bold(&doc),
        vec![(0, 1), (2, 3)],
        "the restored letter was not bold when it was deleted"
    );
    assert!(doc.redo());
    assert_eq!(doc.visible(), "ac");
    assert_eq!(bold(&doc), vec![(0, 2)]);
    doc.assert_replicates();
}

#[test]
fn undo_gated_and_redo_gated_preserve_entry_when_pending_dependencies_block_commit() {
    use crate::budget::BudgetLimit;
    use crate::command::StagedCommitError;

    let mut doc = Doc::new();
    let text_id = doc.text;
    assert!(!doc.runtime.can_undo());

    doc.type_at(0, "Hello");
    assert!(doc.runtime.can_undo());
    assert_eq!(doc.visible(), "Hello");

    // Remote actor authors r1 and r2 (where r2 depends on r1); deliver r2 out of order so
    // `graph.pending()` is non-empty on `doc.runtime`.
    let mut remote = other("000000000000000000000000000000d4");
    remote.apply_change(&doc.changes[0]).unwrap();
    let r1 = remote
        .transact(
            TransactionMetadata::default(),
            &[Command::InsertText {
                text_id,
                scalar_index: 0,
                text: "!".into(),
            }],
        )
        .unwrap();
    let r2 = remote
        .transact(
            TransactionMetadata::default(),
            &[Command::InsertText {
                text_id,
                scalar_index: 1,
                text: "?".into(),
            }],
        )
        .unwrap();

    let staged_r2 = doc.runtime.apply_change(&r2.outbound_change).unwrap();
    assert_eq!(staged_r2.accepted_changes, 0);
    assert_eq!(staged_r2.pending_changes, 1);

    let blocked_undo = doc
        .runtime
        .undo_gated(BudgetLimit::Hard, false, |_| Ok::<(), ()>(()));
    assert_eq!(
        blocked_undo,
        Err(StagedCommitError::Runtime(CollabError::PendingDependencies))
    );
    assert!(
        doc.runtime.can_undo(),
        "transient PendingDependencies must preserve the undo entry"
    );

    // Deliver missing parent r1 so pending drains, then retry undo_gated.
    let drained_r1 = doc.runtime.apply_change(&r1.outbound_change).unwrap();
    assert_eq!(drained_r1.pending_changes, 0);

    let undone = doc
        .runtime
        .undo_gated(BudgetLimit::Hard, false, |_| Ok::<(), ()>(()))
        .expect("undo_gated succeeds once pending dependencies drain")
        .expect("preserved undo entry replays");
    doc.changes.push(r1.outbound_change);
    doc.changes.push(r2.outbound_change);
    doc.changes.push(undone.outbound_change);
    assert!(!doc.runtime.can_undo());
    assert!(doc.runtime.can_redo());
    assert_eq!(doc.visible(), "!?");

    // Symmetric check for redo_gated under PendingDependencies.
    let r3 = remote
        .transact(
            TransactionMetadata::default(),
            &[Command::InsertText {
                text_id,
                scalar_index: 2,
                text: "~".into(),
            }],
        )
        .unwrap();
    let r4 = remote
        .transact(
            TransactionMetadata::default(),
            &[Command::InsertText {
                text_id,
                scalar_index: 3,
                text: "+".into(),
            }],
        )
        .unwrap();

    let staged_r4 = doc.runtime.apply_change(&r4.outbound_change).unwrap();
    assert_eq!(staged_r4.pending_changes, 1);

    let blocked_redo = doc
        .runtime
        .redo_gated(BudgetLimit::Hard, false, |_| Ok::<(), ()>(()));
    assert_eq!(
        blocked_redo,
        Err(StagedCommitError::Runtime(CollabError::PendingDependencies))
    );
    assert!(
        doc.runtime.can_redo(),
        "transient PendingDependencies must preserve the redo entry"
    );

    let drained_r3 = doc.runtime.apply_change(&r3.outbound_change).unwrap();
    assert_eq!(drained_r3.pending_changes, 0);

    let redone = doc
        .runtime
        .redo_gated(BudgetLimit::Hard, false, |_| Ok::<(), ()>(()))
        .expect("redo_gated succeeds once pending dependencies drain")
        .expect("preserved redo entry replays");
    doc.changes.push(r3.outbound_change);
    doc.changes.push(r4.outbound_change);
    doc.changes.push(redone.outbound_change);
    assert!(doc.runtime.can_undo());
    assert!(!doc.runtime.can_redo());
    assert!(doc.visible().contains("Hello"));
    doc.assert_replicates();
}

#[test]
fn with_actor_session_restores_actor_and_undo_stack_across_panic() {
    let base_actor = actor("000000000000000000000000000000a1");
    let session_actor = actor("000000000000000000000000000000e5");
    let mut runtime = DocumentRuntime::new(DocumentId::default(), ScopeId::default(), base_actor);
    let created = runtime
        .transact(TransactionMetadata::default(), &[Command::CreateRootText])
        .unwrap();
    let text_id = match created.created.as_slice() {
        [CreatedIdentity::RootText(text)] => *text,
        other => panic!("unexpected created identities: {other:?}"),
    };
    assert!(!runtime.can_undo());

    let mut session_stack = crate::undo_stack::UndoStack::default();
    runtime.with_actor_session(session_actor, &mut session_stack, |rt| {
        rt.transact(
            TransactionMetadata::default(),
            &[Command::InsertText {
                text_id,
                scalar_index: 0,
                text: "session text".into(),
            }],
        )
        .unwrap();
    });
    assert_eq!(runtime.actor_id(), base_actor);
    assert!(!runtime.can_undo());
    assert!(session_stack.can_undo());

    let caught = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        runtime.with_actor_session(session_actor, &mut session_stack, |_rt| -> () {
            panic!("simulated panic inside with_actor_session");
        });
    }));
    assert!(caught.is_err());
    assert_eq!(
        runtime.actor_id(),
        base_actor,
        "with_actor_session must restore actor_id on unwind"
    );
    assert!(
        !runtime.can_undo(),
        "with_actor_session must restore runtime undo_stack on unwind"
    );
    assert!(
        session_stack.can_undo(),
        "with_actor_session must restore caller session_stack on unwind"
    );
}
