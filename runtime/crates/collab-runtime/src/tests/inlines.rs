//! Runtime tests: inline atoms (RM4.7 T2, ADR-0024 decision 1, SPEC-005 sections 5.6, 12, 13.5, and
//! 14).
//!
//! An inline atom is one scalar of a text, U+FFFC, with an immutable typed payload. The command
//! `InsertInline` lowers to operation 35; an atom that becomes visible reports `TextInserted` then
//! `InlineChanged`, and one that becomes hidden reports `InlineChanged` then `TextDeleted`; the
//! text creator rule (T3) and the `plain` policy (I4) bind operation 35 like operations 32 and 34;
//! a mark may cover an atom (I8); and every replica converges on the atoms in every delivery order.

use super::generic::{
    create_card, created_component, foreign_change, runtime as generic_runtime, runtime_with_card,
};
use super::*;
use crate::document::DocumentRuntime;
use crate::patches::diff_materialized_to_patches;
use collab_codec::CborValue;
use collab_history::owned_text_id_for_create;
use collab_text::InlineAtomView;
use collab_types::inline_catalog::{InlineKind, INLINE_SCALAR};
use collab_types::{AtomRef, CanonicalValue, TextInsertInline, UndoReason};

const OBJECT: &str = "\u{FFFC}";

fn document_id() -> DocumentId {
    DocumentId::from_bytes([0x91; 16])
}

fn scope_id() -> ScopeId {
    ScopeId::from_bytes([0x92; 16])
}

fn text_value(value: &str) -> CanonicalValue {
    CanonicalValue::Text(value.into())
}

fn mention(reference: &str) -> CanonicalValue {
    CanonicalValue::Map(vec![(text_value("ref"), text_value(reference))])
}

fn date(value: &str) -> CanonicalValue {
    CanonicalValue::Map(vec![(text_value("value"), text_value(value))])
}

fn equation(tex: &str) -> CanonicalValue {
    CanonicalValue::Map(vec![(text_value("tex"), text_value(tex))])
}

fn footnote(identifier: &str) -> CanonicalValue {
    CanonicalValue::Map(vec![(text_value("identifier"), text_value(identifier))])
}

/// A base replica (actor `00..01`) holding one root text with `text`.
fn base_with(text: &str) -> (DocumentRuntime, TextId) {
    let mut base = DocumentRuntime::new(
        document_id(),
        scope_id(),
        actor("00000000000000000000000000000001"),
    );
    let text_id = seed_root(&mut base, text);
    (base, text_id)
}

fn fork(base: &DocumentRuntime, actor_hex: &str) -> DocumentRuntime {
    let mut replica = base.clone();
    replica.set_actor(actor(actor_hex));
    replica
}

fn insert_inline(
    text_id: TextId,
    scalar_index: usize,
    kind: InlineKind,
    value: CanonicalValue,
) -> Command {
    Command::InsertInline {
        text_id,
        scalar_index,
        kind,
        value,
    }
}

fn insert_mention(text_id: TextId, scalar_index: usize, reference: &str) -> Command {
    insert_inline(
        text_id,
        scalar_index,
        InlineKind::Mention,
        mention(reference),
    )
}

fn delete(text_id: TextId, start: usize, end: usize) -> Command {
    Command::DeleteText {
        text_id,
        start_scalar: start,
        end_scalar: end,
    }
}

fn commit(runtime: &mut DocumentRuntime, command: Command) -> CommitResult {
    runtime
        .transact(TransactionMetadata::default(), &[command])
        .unwrap()
}

fn deliver(runtime: &mut DocumentRuntime, change: &[u8]) -> ApplyResult {
    runtime.apply_change(change).unwrap()
}

fn text_inserted(text_id: TextId, start: usize, text: &str) -> Patch {
    Patch::TextInserted {
        text_id,
        range: Utf16Range::new(start, text.encode_utf16().count()),
        text: text.into(),
    }
}

fn text_deleted(text_id: TextId, start: usize, len: usize) -> Patch {
    Patch::TextDeleted {
        text_id,
        range: Utf16Range::new(start, len),
    }
}

fn inline_changed(text_id: TextId, start: usize) -> Patch {
    Patch::InlineChanged {
        text_id,
        range: Utf16Range::new(start, 1),
    }
}

fn atoms(runtime: &DocumentRuntime, text_id: TextId) -> Vec<InlineAtomView> {
    runtime.inline_atoms(text_id).unwrap()
}

/// The kind, the value, and the visible scalar index of each atom, in listing order.
type AtomSummary = Vec<(InlineKind, CanonicalValue, Option<usize>)>;

/// What a replica shows: its state hash, its visible text, its atoms, and its bold ranges.
type Observed = (
    KernelStateHash,
    String,
    AtomSummary,
    Vec<(usize, usize, CanonicalValue)>,
);

fn atom_summary(runtime: &DocumentRuntime, text_id: TextId) -> AtomSummary {
    atoms(runtime, text_id)
        .into_iter()
        .map(|atom| (atom.kind, atom.value, atom.visible_scalar_index))
        .collect()
}

// ---------------------------------------------------------------------------------------------
// Commands and patches (section 5)

#[test]
fn insert_inline_returns_text_inserted_then_inline_changed_and_the_atom_is_one_scalar() {
    let (mut runtime, text_id) = base_with("ab");
    let result = commit(&mut runtime, insert_mention(text_id, 1, "user:1"));
    assert_eq!(
        result.patches,
        vec![
            text_inserted(text_id, 1, OBJECT),
            inline_changed(text_id, 1)
        ]
    );
    assert_eq!(runtime.visible_text(text_id), "a\u{FFFC}b");
    let listed = atoms(&runtime, text_id);
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].kind, InlineKind::Mention);
    assert_eq!(listed[0].value, mention("user:1"));
    assert_eq!(listed[0].visible_scalar_index, Some(1));
    // The change holds exactly one operation 35, and the atom's identity is that operation's.
    let record = runtime.graph().record(&result.change_id).unwrap();
    let operations = record.body().operations();
    assert_eq!(operations.len(), 1);
    assert_eq!(operations[0].opcode(), 35);
    assert_eq!(
        listed[0].operation_id,
        OperationId::new(runtime.actor_id(), 2, 0).unwrap()
    );
    // Rule I2: one scalar and one UTF-16 unit, wherever the atom sits.
    let state = runtime.text(text_id).unwrap();
    assert_eq!(state.scalar_len(), 3);
    assert_eq!(state.visible_text().encode_utf16().count(), 3);
}

#[test]
fn the_patch_position_is_the_utf16_position_of_the_atom() {
    let (mut runtime, text_id) = base_with("\u{1F600}ab");
    let result = commit(
        &mut runtime,
        insert_inline(text_id, 1, InlineKind::Date, date("2026-11-13")),
    );
    // The emoji is two UTF-16 units: the atom starts at unit 2.
    assert_eq!(
        result.patches,
        vec![
            text_inserted(text_id, 2, OBJECT),
            inline_changed(text_id, 2)
        ]
    );
    assert_eq!(runtime.visible_text(text_id), "\u{1F600}\u{FFFC}ab");
    assert_eq!(atoms(&runtime, text_id)[0].visible_scalar_index, Some(1));
}

#[test]
fn deleting_an_inline_returns_inline_changed_then_text_deleted() {
    let (mut runtime, text_id) = base_with("ab");
    commit(&mut runtime, insert_mention(text_id, 1, "u1"));
    let result = commit(&mut runtime, delete(text_id, 1, 2));
    assert_eq!(
        result.patches,
        vec![inline_changed(text_id, 1), text_deleted(text_id, 1, 1)]
    );
    assert_eq!(runtime.visible_text(text_id), "ab");
    // The entry stays and reports no visible index (rule I7).
    assert_eq!(
        atom_summary(&runtime, text_id),
        vec![(InlineKind::Mention, mention("u1"), None)]
    );
}

#[test]
fn a_deletion_that_covers_several_atoms_reports_each_before_the_removal() {
    let (mut runtime, text_id) = base_with("\u{1F600}ab");
    commit(&mut runtime, insert_mention(text_id, 1, "u1"));
    // "\u{1F600}" "\u{FFFC}" "a" "b" -> append a second atom at the end.
    commit(
        &mut runtime,
        insert_inline(text_id, 4, InlineKind::InlineEquation, equation("x^2")),
    );
    assert_eq!(runtime.visible_text(text_id), "\u{1F600}\u{FFFC}ab\u{FFFC}");
    // Delete from the emoji to the end: both atoms, at UTF-16 positions 2 and 5, in the
    // coordinates before the removal, then the one deletion of the whole range.
    let result = commit(&mut runtime, delete(text_id, 0, 5));
    assert_eq!(
        result.patches,
        vec![
            inline_changed(text_id, 2),
            inline_changed(text_id, 5),
            text_deleted(text_id, 0, 6)
        ]
    );
    assert_eq!(runtime.visible_text(text_id), "");
    assert!(atoms(&runtime, text_id)
        .iter()
        .all(|atom| atom.visible_scalar_index.is_none()));
    // A deletion that covers text only reports the text deletion alone.
    let (mut plain, plain_text) = base_with("abcd");
    let result = commit(&mut plain, delete(plain_text, 1, 3));
    assert_eq!(result.patches, vec![text_deleted(plain_text, 1, 2)]);
}

#[test]
fn a_typed_object_replacement_character_is_ordinary_text_through_the_runtime() {
    let (mut runtime, text_id) = base_with("ab");
    let result = commit(
        &mut runtime,
        Command::InsertText {
            text_id,
            scalar_index: 1,
            text: OBJECT.into(),
        },
    );
    assert_eq!(result.patches, vec![text_inserted(text_id, 1, OBJECT)]);
    assert!(atoms(&runtime, text_id).is_empty());
    assert_eq!(runtime.visible_text(text_id), "a\u{FFFC}b");
    let record = runtime.graph().record(&result.change_id).unwrap();
    assert_eq!(record.body().operations()[0].opcode(), 32);
}

#[test]
fn an_invalid_inline_or_position_is_refused_before_any_state_changes() {
    let (mut runtime, text_id) = base_with("ab");
    let before = runtime.state_hash().unwrap();
    for value in [
        mention(""),
        date("2026-11-13"),
        CanonicalValue::Null,
        CanonicalValue::Map(Vec::new()),
    ] {
        let result = runtime.transact(
            TransactionMetadata::default(),
            &[insert_inline(
                text_id,
                1,
                InlineKind::Mention,
                value.clone(),
            )],
        );
        assert!(
            matches!(result, Err(CollabError::InvalidRange)),
            "{value:?}: {result:?}"
        );
    }
    // A position past the end of the text.
    assert!(matches!(
        runtime.transact(
            TransactionMetadata::default(),
            &[insert_mention(text_id, 3, "u1")]
        ),
        Err(CollabError::InvalidRange)
    ));
    // A text that does not exist.
    assert!(matches!(
        runtime.transact(
            TransactionMetadata::default(),
            &[insert_mention(TextId::from_bytes([0x66; 16]), 0, "u1")]
        ),
        Err(CollabError::InvalidRange)
    ));
    assert_eq!(runtime.state_hash().unwrap(), before);
    assert!(atoms(&runtime, text_id).is_empty());

    // A stepped transaction refuses at the step and stays usable.
    let handle = runtime
        .begin_transaction(TransactionMetadata::default())
        .unwrap();
    let step = runtime.execute(
        handle,
        insert_inline(text_id, 1, InlineKind::FootnoteReference, footnote("a b")),
    );
    assert!(matches!(step, Err(CollabError::InvalidRange)), "{step:?}");
    let good = runtime
        .execute(
            handle,
            insert_inline(text_id, 1, InlineKind::FootnoteReference, footnote("fn-1")),
        )
        .unwrap();
    assert_eq!(
        good.patches,
        vec![
            text_inserted(text_id, 1, OBJECT),
            inline_changed(text_id, 1)
        ]
    );
    runtime.commit(handle).unwrap();
    assert_eq!(atoms(&runtime, text_id).len(), 1);
}

#[test]
fn a_stepped_transaction_reports_the_patches_of_each_step_in_order() {
    let (mut runtime, text_id) = base_with("ab");
    let handle = runtime
        .begin_transaction(TransactionMetadata::default())
        .unwrap();
    let first = runtime
        .execute(handle, insert_mention(text_id, 1, "u1"))
        .unwrap();
    assert_eq!(
        first.patches,
        vec![
            text_inserted(text_id, 1, OBJECT),
            inline_changed(text_id, 1)
        ]
    );
    // The second step reads the overlay: the atom of the first step is in the text.
    let second = runtime.execute(handle, delete(text_id, 1, 2)).unwrap();
    assert_eq!(
        second.patches,
        vec![inline_changed(text_id, 1), text_deleted(text_id, 1, 1)]
    );
    let committed = runtime.commit(handle).unwrap();
    assert_eq!(runtime.visible_text(text_id), "ab");
    assert_eq!(
        committed.patches,
        [first.patches.clone(), second.patches.clone()].concat()
    );
    let record = runtime.graph().record(&committed.change_id).unwrap();
    assert_eq!(
        record
            .body()
            .operations()
            .iter()
            .map(Operation::opcode)
            .collect::<Vec<_>>(),
        vec![35, 33]
    );
}

// ---------------------------------------------------------------------------------------------
// Undo (section 4)

#[test]
fn undo_of_an_inline_insertion_hides_the_atom_and_a_redo_is_a_new_insertion() {
    let (mut runtime, text_id) = base_with("ab");
    let inserted = commit(&mut runtime, insert_mention(text_id, 1, "u1"));
    let status = runtime.undo_status(inserted.change_id);
    assert_eq!(status.reason, UndoReason::Available);
    assert!(status.effective);

    let undone = runtime
        .undo_change(
            inserted.change_id,
            TransactionMetadata {
                origin: "undo".into(),
                ..TransactionMetadata::default()
            },
        )
        .unwrap();
    assert_eq!(
        undone.patches,
        vec![inline_changed(text_id, 1), text_deleted(text_id, 1, 1)]
    );
    assert_eq!(runtime.visible_text(text_id), "ab");
    assert_eq!(
        atom_summary(&runtime, text_id),
        vec![(InlineKind::Mention, mention("u1"), None)]
    );
    let record = runtime.graph().record(&undone.change_id).unwrap();
    let Operation::TextDeleteAtoms(delete) = &record.body().operations()[0] else {
        panic!("an undo of an insertion is a deletion of its atoms");
    };
    assert_eq!(delete.intervals.len(), 1);
    assert_eq!(delete.intervals[0].scalar_count, 1);

    // The atom is gone, so there is nothing left to undo, and the deletion itself has no
    // restore (durable deletion restore is not frozen, as for text).
    assert_eq!(
        runtime.undo_status(inserted.change_id).reason,
        UndoReason::NoVisibleEffect
    );
    assert!(matches!(
        runtime.undo_change(undone.change_id, TransactionMetadata::default()),
        Err(CollabError::UnsupportedUndo(_))
    ));
    // A redo is a new insertion of the same payload: a new atom, reported like any insertion.
    let redone = commit(&mut runtime, insert_mention(text_id, 1, "u1"));
    assert_eq!(
        redone.patches,
        vec![
            text_inserted(text_id, 1, OBJECT),
            inline_changed(text_id, 1)
        ]
    );
    let summary = atom_summary(&runtime, text_id);
    assert_eq!(summary.len(), 2);
    assert_eq!(summary[0], (InlineKind::Mention, mention("u1"), Some(1)));
    assert_eq!(summary[1], (InlineKind::Mention, mention("u1"), None));
}

#[test]
fn undo_of_a_change_with_text_and_an_inline_removes_both_and_reports_one_list() {
    let (mut runtime, text_id) = base_with("ab");
    let handle = runtime
        .begin_transaction(TransactionMetadata::default())
        .unwrap();
    runtime
        .execute(
            handle,
            Command::InsertText {
                text_id,
                scalar_index: 2,
                text: "cd".into(),
            },
        )
        .unwrap();
    runtime
        .execute(handle, insert_mention(text_id, 1, "u1"))
        .unwrap();
    let committed = runtime.commit(handle).unwrap();
    assert_eq!(runtime.visible_text(text_id), "a\u{FFFC}bcd");
    let undone = runtime
        .undo_change(committed.change_id, TransactionMetadata::default())
        .unwrap();
    assert_eq!(runtime.visible_text(text_id), "ab");
    // The atom and "cd" go; "a" and "b" stay. The visible text changed from "a\u{FFFC}bcd" to "ab",
    // which the diff of the visible strings reports as one replacement of "\u{FFFC}bcd" by "b";
    // the atom that became hidden is reported first, in the coordinates before the removal.
    assert_eq!(
        undone.patches,
        vec![
            inline_changed(text_id, 1),
            text_deleted(text_id, 1, 4),
            text_inserted(text_id, 1, "b")
        ]
    );
}

// ---------------------------------------------------------------------------------------------
// Marks (rule I8)

#[test]
fn a_mark_that_covers_an_inline_atom_projects_over_it() {
    let (mut runtime, text_id) = base_with("ab");
    commit(&mut runtime, insert_mention(text_id, 1, "u1"));
    assert_eq!(runtime.visible_text(text_id), "a\u{FFFC}b");
    let bold = |start, end| Command::SetMark {
        text_id,
        start_scalar: start,
        end_scalar: end,
        key: "core.bold".into(),
        value: CanonicalValue::Bool(true),
        boundary_mode: MarkBoundaryMode::Fixed,
    };
    let whole = commit(&mut runtime, bold(0, 3));
    assert_eq!(
        runtime.projected_mark_ranges(text_id, "core.bold").unwrap(),
        vec![(0, 3, CanonicalValue::Bool(true))]
    );
    assert_eq!(
        whole.patches,
        vec![Patch::MarksChanged {
            text_id,
            range: Utf16Range::new(0, 3)
        }]
    );
    // A mark over the atom alone.
    let (mut only, only_text) = base_with("ab");
    commit(&mut only, insert_mention(only_text, 1, "u1"));
    let mark = commit(
        &mut only,
        Command::SetMark {
            text_id: only_text,
            start_scalar: 1,
            end_scalar: 2,
            key: "core.bold".into(),
            value: CanonicalValue::Bool(true),
            boundary_mode: MarkBoundaryMode::Fixed,
        },
    );
    assert_eq!(
        only.projected_mark_ranges(only_text, "core.bold").unwrap(),
        vec![(1, 2, CanonicalValue::Bool(true))]
    );
    assert_eq!(
        mark.patches,
        vec![Patch::MarksChanged {
            text_id: only_text,
            range: Utf16Range::new(1, 1)
        }]
    );
    // The atom keeps its identity under the mark.
    assert_eq!(atoms(&only, only_text)[0].visible_scalar_index, Some(1));
}

// ---------------------------------------------------------------------------------------------
// Replication: patch, materialized, silent, and batch paths

#[test]
fn the_patch_path_the_materialized_diff_and_the_stepped_command_report_one_list() {
    let (base, text_id) = base_with("\u{1F600}ab");
    let mut author = fork(&base, "0000000000000000000000000000000a");
    let inserted = commit(&mut author, insert_mention(text_id, 1, "u1"));
    let expected = vec![
        text_inserted(text_id, 2, OBJECT),
        inline_changed(text_id, 2),
    ];
    assert_eq!(inserted.patches, expected);

    // The stepped command reports the same list as the single command.
    let mut stepped = fork(&base, "0000000000000000000000000000000b");
    let handle = stepped
        .begin_transaction(TransactionMetadata::default())
        .unwrap();
    let step = stepped
        .execute(handle, insert_mention(text_id, 1, "u1"))
        .unwrap();
    assert_eq!(step.patches, expected);
    assert_eq!(stepped.commit(handle).unwrap().patches, expected);

    // The remote patch path.
    let mut remote = fork(&base, "00000000000000000000000000000012");
    let applied = deliver(&mut remote, &inserted.outbound_change);
    assert_eq!(applied.patches, expected);

    // The materialized diff (the rebuild path).
    let before = fork(&base, "00000000000000000000000000000014");
    assert_eq!(
        diff_materialized_to_patches(
            before.materialized_refs(),
            remote.materialized_refs(),
            None,
            (before.graph(), remote.graph()),
        )
        .unwrap(),
        expected
    );

    // The silent path and the silent batch report nothing and reach the same state.
    let mut silent = fork(&base, "00000000000000000000000000000013");
    let silent_result = silent
        .apply_change_silent_deferred_hash(&inserted.outbound_change)
        .unwrap();
    assert_eq!(silent_result.accepted_changes, 1);
    let mut batched = fork(&base, "00000000000000000000000000000015");
    {
        let mut batch = batched.begin_silent_record_batch();
        batch
            .apply(Arc::new(
                ChangeRecord::decode(&inserted.outbound_change).unwrap(),
            ))
            .unwrap();
        batch.commit();
    }
    for replica in [&remote, &silent, &batched] {
        assert_eq!(replica.state_hash().unwrap(), author.state_hash().unwrap());
        assert_eq!(
            atom_summary(replica, text_id),
            atom_summary(&author, text_id)
        );
        assert_eq!(replica.visible_text(text_id), author.visible_text(text_id));
    }

    // The same four paths for the deletion of the atom, with the atom inside a longer range.
    let deleted = commit(&mut author, delete(text_id, 0, 3));
    let expected = vec![inline_changed(text_id, 2), text_deleted(text_id, 0, 4)];
    assert_eq!(deleted.patches, expected);
    let before = remote.clone();
    let applied = deliver(&mut remote, &deleted.outbound_change);
    assert_eq!(applied.patches, expected);
    assert_eq!(
        diff_materialized_to_patches(
            before.materialized_refs(),
            remote.materialized_refs(),
            None,
            (before.graph(), remote.graph()),
        )
        .unwrap(),
        expected
    );
    silent
        .apply_change_silent_deferred_hash(&deleted.outbound_change)
        .unwrap();
    {
        let mut batch = batched.begin_silent_record_batch();
        batch
            .apply(Arc::new(
                ChangeRecord::decode(&deleted.outbound_change).unwrap(),
            ))
            .unwrap();
        batch.commit();
    }
    for replica in [&remote, &silent, &batched] {
        assert_eq!(replica.state_hash().unwrap(), author.state_hash().unwrap());
        assert_eq!(
            atom_summary(replica, text_id),
            atom_summary(&author, text_id)
        );
    }
}

/// A consumer of the patches that keeps the UTF-16 positions of the inline atoms of a text and, at each
/// `InlineChanged`, reads the atoms again from the replica at that position (the contract of the patch:
/// the atom at the range is to be read). `TextDeleted` and `TextInserted` move the positions that the
/// consumer holds. Applied in order, the patches must leave the consumer with the atoms of the replica.
fn apply_to_consumer(
    positions: &mut std::collections::BTreeSet<usize>,
    patches: &[Patch],
    replica: &DocumentRuntime,
    text_id: TextId,
) {
    // The BMP text of these tests: scalar index and UTF-16 position agree.
    let current: std::collections::BTreeSet<usize> = atoms(replica, text_id)
        .into_iter()
        .filter_map(|atom| atom.visible_scalar_index)
        .collect();
    for patch in patches {
        match patch {
            Patch::TextDeleted { range, .. } => {
                *positions = positions
                    .iter()
                    .filter(|position| !(range.start..range.start + range.len).contains(position))
                    .map(|position| {
                        if *position >= range.start + range.len {
                            position - range.len
                        } else {
                            *position
                        }
                    })
                    .collect();
            }
            Patch::TextInserted { range, .. } => {
                *positions = positions
                    .iter()
                    .map(|position| {
                        if *position >= range.start {
                            position + range.len
                        } else {
                            *position
                        }
                    })
                    .collect();
            }
            Patch::InlineChanged { range, .. } => {
                if current.contains(&range.start) {
                    positions.insert(range.start);
                } else {
                    positions.remove(&range.start);
                }
            }
            _ => {}
        }
    }
}

/// RM4.7 review fix, X4 (review finding C3): a remote change replaces a region of the text that holds
/// an inline atom which is visible before and after, so the diff path sees one deletion and one
/// insertion around it. The atom has to be reported at its old position before the deletion and at its
/// new position after the insertion, so a consumer that dropped it with the deleted text reads it again.
#[test]
fn a_remote_change_that_replaces_text_around_an_untouched_inline_atom_reports_the_atom() {
    let (base, text_id) = base_with("ab");
    let mut author = fork(&base, "0000000000000000000000000000000a");
    let with_atom = commit(&mut author, insert_mention(text_id, 1, "u1"));
    assert_eq!(author.visible_text(text_id), format!("a{OBJECT}b"));
    // A replica that holds the atom, and the author that edits around it.
    let mut remote = fork(&base, "00000000000000000000000000000012");
    deliver(&mut remote, &with_atom.outbound_change);
    let mut editor = fork(&author, "0000000000000000000000000000000b");

    // One change: X at the start and Y after the last scalar. The text diff replaces the whole text
    // `a<atom>b` (3 units) by `Xa<atom>bY` (5 units): the atom is at 1 before and at 2 after.
    let handle = editor
        .begin_transaction(TransactionMetadata::default())
        .unwrap();
    for (scalar_index, text) in [(0, "X"), (4, "Y")] {
        editor
            .execute(
                handle,
                Command::InsertText {
                    text_id,
                    scalar_index,
                    text: text.into(),
                },
            )
            .unwrap();
    }
    let bracketed = editor.commit(handle).unwrap();
    assert_eq!(editor.visible_text(text_id), format!("Xa{OBJECT}bY"));
    let expected = vec![
        inline_changed(text_id, 1),
        text_deleted(text_id, 0, 3),
        text_inserted(text_id, 0, &format!("Xa{OBJECT}bY")),
        inline_changed(text_id, 2),
    ];
    let before = remote.clone();
    let mut consumer: std::collections::BTreeSet<usize> = [1].into_iter().collect();
    let applied = deliver(&mut remote, &bracketed.outbound_change);
    assert_eq!(applied.patches, expected, "the remote path");
    assert_eq!(
        diff_materialized_to_patches(
            before.materialized_refs(),
            remote.materialized_refs(),
            None,
            (before.graph(), remote.graph()),
        )
        .unwrap(),
        expected,
        "the materialized diff"
    );
    apply_to_consumer(&mut consumer, &applied.patches, &remote, text_id);
    let held: std::collections::BTreeSet<usize> = atoms(&remote, text_id)
        .into_iter()
        .filter_map(|atom| atom.visible_scalar_index)
        .collect();
    assert_eq!(held, [2].into_iter().collect());
    assert_eq!(
        consumer, held,
        "the consumer ends with the atoms of the replica"
    );

    // A change that edits only before the atom, so that the diff does not replace it, reports no atom:
    // the atom is outside the replaced region.
    let mut outside = fork(&author, "0000000000000000000000000000000c");
    let change = commit(
        &mut outside,
        Command::InsertText {
            text_id,
            scalar_index: 0,
            text: "X".into(),
        },
    );
    let mut remote_outside = fork(&base, "00000000000000000000000000000013");
    deliver(&mut remote_outside, &with_atom.outbound_change);
    let applied = deliver(&mut remote_outside, &change.outbound_change);
    assert_eq!(applied.patches, vec![text_inserted(text_id, 0, "X")]);
}

/// RM4.7 review fix, X4: the same for a change that deletes text before the atom and inserts text after
/// it. The replaced region is the whole text again; the atom is at 1 before and at 0 after.
#[test]
fn a_remote_delete_and_insert_around_an_untouched_inline_atom_reports_the_atom() {
    let (base, text_id) = base_with("ab");
    let mut author = fork(&base, "0000000000000000000000000000000a");
    let with_atom = commit(&mut author, insert_mention(text_id, 1, "u1"));
    let mut remote = fork(&base, "00000000000000000000000000000012");
    deliver(&mut remote, &with_atom.outbound_change);
    let mut editor = fork(&author, "0000000000000000000000000000000b");
    let handle = editor
        .begin_transaction(TransactionMetadata::default())
        .unwrap();
    editor.execute(handle, delete(text_id, 0, 1)).unwrap();
    editor
        .execute(
            handle,
            Command::InsertText {
                text_id,
                scalar_index: 2,
                text: "Q".into(),
            },
        )
        .unwrap();
    let changed = editor.commit(handle).unwrap();
    assert_eq!(editor.visible_text(text_id), format!("{OBJECT}bQ"));
    let expected = vec![
        inline_changed(text_id, 1),
        text_deleted(text_id, 0, 3),
        text_inserted(text_id, 0, &format!("{OBJECT}bQ")),
        inline_changed(text_id, 0),
    ];
    let before = remote.clone();
    let mut consumer: std::collections::BTreeSet<usize> = [1].into_iter().collect();
    let applied = deliver(&mut remote, &changed.outbound_change);
    assert_eq!(applied.patches, expected, "the remote path");
    assert_eq!(
        diff_materialized_to_patches(
            before.materialized_refs(),
            remote.materialized_refs(),
            None,
            (before.graph(), remote.graph()),
        )
        .unwrap(),
        expected,
        "the materialized diff"
    );
    apply_to_consumer(&mut consumer, &applied.patches, &remote, text_id);
    assert_eq!(consumer, [0].into_iter().collect());
}

#[test]
fn the_patch_path_reports_an_undo_like_the_local_command() {
    let (base, text_id) = base_with("ab");
    let mut author = fork(&base, "0000000000000000000000000000000a");
    let inserted = commit(&mut author, insert_mention(text_id, 1, "u1"));
    let mut remote = fork(&base, "0000000000000000000000000000000b");
    deliver(&mut remote, &inserted.outbound_change);
    let undone = author
        .undo_change(inserted.change_id, TransactionMetadata::default())
        .unwrap();
    let applied = deliver(&mut remote, &undone.outbound_change);
    assert_eq!(applied.patches, undone.patches);
    assert_eq!(
        applied.patches,
        vec![inline_changed(text_id, 1), text_deleted(text_id, 1, 1)]
    );
}

// ---------------------------------------------------------------------------------------------
// Convergence over every delivery order

/// Every order of `count` items (Heap's algorithm over indexes, small inputs only).
fn permutations(count: usize) -> Vec<Vec<usize>> {
    fn heap(k: usize, items: &mut Vec<usize>, out: &mut Vec<Vec<usize>>) {
        if k <= 1 {
            out.push(items.clone());
            return;
        }
        heap(k - 1, items, out);
        for index in 0..k - 1 {
            if k.is_multiple_of(2) {
                items.swap(index, k - 1);
            } else {
                items.swap(0, k - 1);
            }
            heap(k - 1, items, out);
        }
    }
    let mut out = Vec::new();
    heap(count, &mut (0..count).collect(), &mut out);
    out
}

#[test]
fn a_history_mixing_32_33_34_and_35_converges_in_every_delivery_order() {
    let (base, text_id) = base_with("hello world");
    let mut a = fork(&base, "0000000000000000000000000000000a");
    let mut b = fork(&base, "0000000000000000000000000000000b");
    let mut c = fork(&base, "0000000000000000000000000000000c");
    let bold = |start, end| Command::SetMark {
        text_id,
        start_scalar: start,
        end_scalar: end,
        key: "core.bold".into(),
        value: CanonicalValue::Bool(true),
        boundary_mode: MarkBoundaryMode::Expanding,
    };
    // A: an inline at the gap after "hello", a deletion at the start, and a mark over the atom.
    let a1 = commit(&mut a, insert_mention(text_id, 5, "a"));
    let a2 = commit(&mut a, delete(text_id, 0, 2));
    let a3 = commit(&mut a, bold(0, 4));
    // B: an inline at the same gap as A's (concurrent), then it learns A's first change and
    // deletes one of the two atoms and types.
    let b1 = commit(
        &mut b,
        insert_inline(text_id, 5, InlineKind::Date, date("2026-11-13")),
    );
    deliver(&mut b, &a1.outbound_change);
    assert_eq!(b.visible_text(text_id).matches(INLINE_SCALAR).count(), 2);
    let first_atom = b.inline_atoms(text_id).unwrap()[0]
        .visible_scalar_index
        .unwrap();
    let b2 = commit(&mut b, delete(text_id, first_atom, first_atom + 1));
    let b3 = commit(
        &mut b,
        Command::InsertText {
            text_id,
            scalar_index: 0,
            text: ">".into(),
        },
    );
    // C: a third inline at the same gap, never seeing the others.
    let c1 = commit(
        &mut c,
        insert_inline(text_id, 5, InlineKind::FootnoteReference, footnote("fn-1")),
    );
    let changes = [
        a1.outbound_change,
        a2.outbound_change,
        a3.outbound_change,
        b1.outbound_change,
        b2.outbound_change,
        b3.outbound_change,
        c1.outbound_change,
    ];
    let mut reference: Option<Observed> = None;
    // 7! = 5,040 orders; a change that arrives before its dependency waits as pending.
    for order in permutations(changes.len()) {
        let mut replica = fork(&base, "00000000000000000000000000000005");
        for index in &order {
            replica
                .apply_change_deferred_hash(&changes[*index])
                .unwrap();
        }
        assert!(
            replica.graph().pending().is_empty(),
            "every change was delivered with its dependencies, order {order:?}"
        );
        let observed = (
            replica.state_hash().unwrap(),
            replica.visible_text(text_id),
            atom_summary(&replica, text_id),
            replica.projected_mark_ranges(text_id, "core.bold").unwrap(),
        );
        match &reference {
            None => reference = Some(observed),
            Some(expected) => assert_eq!(&observed, expected, "order {order:?}"),
        }
    }
    let (_, visible, listed, _) = reference.unwrap();
    // Three atoms were inserted at one gap and one was deleted.
    assert_eq!(listed.len(), 3);
    assert_eq!(listed.iter().filter(|atom| atom.2.is_some()).count(), 2);
    assert_eq!(visible.matches(INLINE_SCALAR).count(), 2);
    assert!(visible.starts_with('>'));
}

// ---------------------------------------------------------------------------------------------
// Snapshots

#[test]
fn a_snapshot_round_trip_keeps_the_inline_atoms_identical() {
    let (mut runtime, text_id) = base_with("ab");
    commit(&mut runtime, insert_mention(text_id, 1, "u1"));
    commit(
        &mut runtime,
        insert_inline(text_id, 3, InlineKind::InlineEquation, equation("x^2")),
    );
    commit(
        &mut runtime,
        insert_inline(text_id, 0, InlineKind::Date, date("2026-11-13")),
    );
    // Delete the middle atom: a deleted atom keeps its entry through a snapshot.
    commit(&mut runtime, delete(text_id, 2, 3));
    assert_eq!(runtime.inline_atoms(text_id).unwrap().len(), 3);
    let bytes = runtime.current_snapshot().snapshot_blob_bytes().unwrap();
    let snapshot = Snapshot::decode_canonical(&bytes).unwrap();
    let restored = DocumentRuntime::from_snapshot(snapshot, runtime.actor_id()).unwrap();
    assert_eq!(
        restored.inline_atoms(text_id).unwrap(),
        runtime.inline_atoms(text_id).unwrap()
    );
    assert_eq!(
        restored.visible_text(text_id),
        runtime.visible_text(text_id)
    );
    assert_eq!(
        restored.state_hash().unwrap(),
        runtime.state_hash().unwrap()
    );
    // A change after the restore reaches the same state on the restored replica and the original.
    let mut original = runtime;
    let mut restored = restored;
    let tail = commit(&mut original, insert_mention(text_id, 1, "u2"));
    deliver(&mut restored, &tail.outbound_change);
    assert_eq!(
        restored.inline_atoms(text_id).unwrap(),
        original.inline_atoms(text_id).unwrap()
    );
    assert_eq!(
        restored.state_hash().unwrap(),
        original.state_hash().unwrap()
    );
}

// ---------------------------------------------------------------------------------------------
// Admission: text creator (rule T3) and the plain policy (rule I4)

fn inline_op(text_id: TextId) -> Operation {
    Operation::TextInsertInline(TextInsertInline {
        text_id,
        left_origin: AtomRef::Start,
        right_origin: AtomRef::End,
        kind: InlineKind::Mention,
        value: mention("forged"),
    })
}

#[test]
fn a_forged_inline_on_a_predicted_owned_text_is_refused_in_every_delivery_order() {
    // The RM4.6 probe for operation 32, applied to operation 35: the owned TextId of a card is a
    // pure function of the OperationId of its 129, so a forger predicts it before the 129 exists.
    let mut author = runtime_with_card(0x31);
    let definitions = author.graph().accepted().keys().copied().next().unwrap();
    let definitions_bytes = author
        .graph()
        .record(&definitions)
        .unwrap()
        .canonical_bytes()
        .to_vec();
    let created = author
        .transact(TransactionMetadata::default(), &[create_card("Hello")])
        .unwrap();
    let component_id = created_component(&created);
    let created_by = author.generic_component(component_id).unwrap().created_by();
    let body = owned_text_id_for_create(created_by, "body").unwrap();
    let typed = author
        .transact(
            TransactionMetadata::default(),
            &[Command::InsertText {
                text_id: body,
                scalar_index: 0,
                text: "hello".into(),
            }],
        )
        .unwrap();
    let forged = foreign_change(&author, 0x32, 1, vec![definitions], vec![inline_op(body)]);
    let mut create_first = generic_runtime(0x41);
    let mut forged_first = generic_runtime(0x42);
    let mut forged_between = generic_runtime(0x43);
    for receiver in [&mut create_first, &mut forged_first, &mut forged_between] {
        receiver
            .apply_change_deferred_hash(&definitions_bytes)
            .unwrap();
    }
    create_first
        .apply_change_deferred_hash(&created.outbound_change)
        .unwrap();
    let after_create = create_first.apply_change_deferred_hash(&forged);
    create_first
        .apply_change_deferred_hash(&typed.outbound_change)
        .unwrap();
    let before_create = forged_first.apply_change_deferred_hash(&forged);
    forged_first
        .apply_change_deferred_hash(&created.outbound_change)
        .unwrap();
    forged_first
        .apply_change_deferred_hash(&typed.outbound_change)
        .unwrap();
    forged_between
        .apply_change_deferred_hash(&created.outbound_change)
        .unwrap();
    let between = forged_between.apply_change_deferred_hash(&forged);
    forged_between
        .apply_change_deferred_hash(&typed.outbound_change)
        .unwrap();
    for (when, result) in [
        ("after the creation", &after_create),
        ("before the creation", &before_create),
        ("between the creation and the first edit", &between),
    ] {
        assert!(
            matches!(result, Err(CollabError::Structural(_))),
            "{when}: {result:?}"
        );
    }
    for replica in [&create_first, &forged_first, &forged_between] {
        assert_eq!(
            replica.state_hash().unwrap(),
            author.state_hash().unwrap(),
            "one state hash in every order"
        );
        assert_eq!(replica.visible_text(body), "hello", "no trace");
        assert!(replica.inline_atoms(body).unwrap().is_empty());
        assert!(replica
            .component_state()
            .unwrap()
            .root_owned_resources()
            .is_empty());
    }
}

#[test]
fn a_forged_inline_on_a_predicted_root_text_is_refused_before_and_after_its_creation() {
    let mut author = generic_runtime(0x33);
    let created = author
        .transact(TransactionMetadata::default(), &[Command::CreateRootText])
        .unwrap();
    let root = created_root_text_of(&created);
    let typed = author
        .transact(
            TransactionMetadata::default(),
            &[Command::InsertText {
                text_id: root,
                scalar_index: 0,
                text: "hello".into(),
            }],
        )
        .unwrap();
    let forged = foreign_change(&author, 0x34, 1, Vec::new(), vec![inline_op(root)]);
    let mut create_first = generic_runtime(0x44);
    create_first
        .apply_change_deferred_hash(&created.outbound_change)
        .unwrap();
    let after = create_first.apply_change_deferred_hash(&forged);
    create_first
        .apply_change_deferred_hash(&typed.outbound_change)
        .unwrap();
    let mut forged_first = generic_runtime(0x45);
    let before = forged_first.apply_change_deferred_hash(&forged);
    forged_first
        .apply_change_deferred_hash(&created.outbound_change)
        .unwrap();
    forged_first
        .apply_change_deferred_hash(&typed.outbound_change)
        .unwrap();
    assert!(
        matches!(after, Err(CollabError::Structural(_))),
        "{after:?}"
    );
    assert!(
        matches!(before, Err(CollabError::Structural(_))),
        "{before:?}"
    );
    assert_eq!(
        create_first.state_hash().unwrap(),
        forged_first.state_hash().unwrap()
    );
    assert_eq!(
        forged_first.state_hash().unwrap(),
        author.state_hash().unwrap()
    );
    assert!(forged_first.inline_atoms(root).unwrap().is_empty());
}

#[test]
fn a_plain_owned_text_refuses_inline_atoms_like_formatting_marks() {
    let mut runtime = runtime_with_card(0xc1);
    let result = runtime
        .transact(TransactionMetadata::default(), &[create_card("Hi")])
        .unwrap();
    let created_by = runtime
        .generic_component(created_component(&result))
        .unwrap()
        .created_by();
    let notes = owned_text_id_for_create(created_by, "notes").unwrap();
    let body = owned_text_id_for_create(created_by, "body").unwrap();
    for text_id in [notes, body] {
        runtime
            .transact(
                TransactionMetadata::default(),
                &[Command::InsertText {
                    text_id,
                    scalar_index: 0,
                    text: "text".into(),
                }],
            )
            .unwrap();
    }
    let before = runtime.state_hash().unwrap();
    // The local command on the plain text is refused with the class of operation 34.
    let mark = runtime.transact(
        TransactionMetadata::default(),
        &[Command::SetMark {
            text_id: notes,
            start_scalar: 0,
            end_scalar: 2,
            key: "core.bold".into(),
            value: CanonicalValue::Bool(true),
            boundary_mode: MarkBoundaryMode::Fixed,
        }],
    );
    let inline = runtime.transact(
        TransactionMetadata::default(),
        &[insert_mention(notes, 1, "u1")],
    );
    assert!(matches!(mark, Err(CollabError::Structural(_))), "{mark:?}");
    assert!(
        matches!(inline, Err(CollabError::Structural(_))),
        "{inline:?}"
    );
    assert_eq!(
        std::mem::discriminant(&mark.unwrap_err()),
        std::mem::discriminant(&inline.unwrap_err()),
        "the same class as operation 34"
    );
    assert_eq!(runtime.state_hash().unwrap(), before);
    assert!(runtime.inline_atoms(notes).unwrap().is_empty());
    // A remote operation 35 on the plain text is refused, and the rich text of the same component
    // takes it.
    let component_change = result.change_id;
    let forged = foreign_change(
        &runtime,
        0xc2,
        1,
        vec![component_change],
        vec![inline_op(notes)],
    );
    let mut receiver = runtime.clone();
    receiver.set_actor(ActorId::from_bytes([0xc3; 16]));
    assert!(matches!(
        receiver.apply_change_deferred_hash(&forged),
        Err(CollabError::Structural(_))
    ));
    let accepted = commit(&mut runtime, insert_mention(body, 2, "u2"));
    assert_eq!(
        accepted.patches,
        vec![text_inserted(body, 2, OBJECT), inline_changed(body, 2)]
    );
    assert_eq!(runtime.inline_atoms(body).unwrap().len(), 1);
    assert_eq!(runtime.visible_text(notes), "text");
}

#[test]
fn the_inline_accessor_refuses_an_unknown_text() {
    let (runtime, _) = base_with("ab");
    assert!(matches!(
        runtime.inline_atoms(TextId::from_bytes([0x55; 16])),
        Err(CollabError::InvalidRange)
    ));
}

// ---------------------------------------------------------------------------------------------
// Snapshot admission: the plain policy and the actor clock

/// A snapshot of `runtime` whose text `text_id` is replaced by `state`.
fn snapshot_with_text(
    runtime: &DocumentRuntime,
    text_id: TextId,
    state: collab_text::ProductionTextState,
) -> Snapshot {
    let mut texts: BTreeMap<TextId, collab_snapshot::TextEntry> = runtime.texts.as_map().clone();
    texts.insert(text_id, Arc::new(state));
    let comments = runtime.comments.as_map().clone();
    Snapshot::from_parts(
        runtime.document_id(),
        runtime.scope_id(),
        runtime.graph(),
        SnapshotMaterializedRefs {
            texts: &texts,
            comments: &comments,
        },
        runtime.component_kernel.clone(),
    )
}

fn invalid_snapshot(invariant: collab_types::SnapshotInvariant) -> collab_types::Result<()> {
    Err(CollabError::InvalidSnapshot { invariant })
}

/// A causal context in which every operation of another change happens before the one applied.
struct AllBefore;

impl collab_text::CausalContext for AllBefore {
    fn operation_happens_before(&self, candidate: OperationId, current: OperationId) -> bool {
        if candidate.actor_id == current.actor_id
            && candidate.actor_sequence == current.actor_sequence
        {
            return candidate.operation_index < current.operation_index;
        }
        true
    }
}

#[test]
fn a_snapshot_refuses_inline_atoms_and_marks_on_a_plain_owned_text() {
    let mut runtime = runtime_with_card(0xc1);
    let result = runtime
        .transact(TransactionMetadata::default(), &[create_card("Hi")])
        .unwrap();
    let created_by = runtime
        .generic_component(created_component(&result))
        .unwrap()
        .created_by();
    let notes = owned_text_id_for_create(created_by, "notes").unwrap();
    let body = owned_text_id_for_create(created_by, "body").unwrap();
    for text_id in [notes, body] {
        runtime
            .transact(
                TransactionMetadata::default(),
                &[Command::InsertText {
                    text_id,
                    scalar_index: 0,
                    text: "text".into(),
                }],
            )
            .unwrap();
    }
    // The control: the snapshot of the runtime is admitted, in memory and from its bytes.
    let control = runtime.current_snapshot();
    control.clone().validate().expect("the control validates");
    Snapshot::decode_canonical(&control.snapshot_blob_bytes().unwrap())
        .expect("the control decodes");

    // An identity that the actor clock covers (the last change of the runtime author) and that
    // follows the creation of the card, so the only thing wrong with the text is its content.
    let covered = OperationId::new(runtime.actor_id(), 4, 9).unwrap();
    let inline = |text_id: TextId| TextInsertInline {
        text_id,
        left_origin: AtomRef::Start,
        right_origin: AtomRef::End,
        kind: InlineKind::Mention,
        value: mention("u1"),
    };
    let with_inline = |text_id: TextId| {
        let mut state = (**runtime.texts.get(&text_id).unwrap()).clone();
        state
            .apply_insert_inline(covered, &inline(text_id), &AllBefore)
            .unwrap();
        state
    };
    let with_mark = |text_id: TextId| {
        let mut state = (**runtime.texts.get(&text_id).unwrap()).clone();
        let (start, end) = state
            .anchors_for_mark_range(0, 2, MarkBoundaryMode::Fixed)
            .unwrap();
        state
            .apply_mark_span(
                covered,
                collab_types::TextMarkSpan {
                    text_id,
                    start,
                    end,
                    key: "core.bold".into(),
                    value: MarkValue::Set(CanonicalValue::Bool(true)),
                    boundary_mode: MarkBoundaryMode::Fixed,
                    explicit_start_association: None,
                    explicit_end_association: None,
                },
                &AllBefore,
            )
            .unwrap();
        state
    };
    // The rich text of the same component takes both.
    for state in [with_inline(body), with_mark(body)] {
        let snapshot = snapshot_with_text(&runtime, body, state);
        snapshot.clone().validate().expect("a rich text validates");
        Snapshot::decode_canonical(&snapshot.snapshot_blob_bytes().unwrap())
            .expect("a rich text decodes");
    }
    // The plain text takes neither, in memory and from the bytes, with one invariant.
    for (name, state) in [
        ("an inline atom", with_inline(notes)),
        ("a formatting mark", with_mark(notes)),
    ] {
        let snapshot = snapshot_with_text(&runtime, notes, state);
        let expected = invalid_snapshot(collab_types::SnapshotInvariant::TextOwnership);
        assert_eq!(
            snapshot.clone().validate().map(|_| ()),
            expected,
            "{name} in memory"
        );
        assert_eq!(
            Snapshot::decode_canonical(&snapshot.snapshot_blob_bytes().unwrap()).map(|_| ()),
            expected,
            "{name} from the bytes"
        );
    }
}

#[test]
fn an_inline_entry_whose_run_identity_is_not_covered_by_the_actor_clock_is_refused() {
    let (runtime, text_id) = base_with("ab");
    runtime
        .current_snapshot()
        .validate()
        .expect("the control validates");
    // The run of the atom follows the creator of the text, but its change is not in the clock: the
    // author's sequence 50 does not exist.
    let outsider = OperationId::new(runtime.actor_id(), 50, 0).unwrap();
    let mut state = (**runtime.texts.get(&text_id).unwrap()).clone();
    state
        .apply_insert_inline(
            outsider,
            &TextInsertInline {
                text_id,
                left_origin: AtomRef::Start,
                right_origin: AtomRef::End,
                kind: InlineKind::Mention,
                value: mention("u1"),
            },
            &AllBefore,
        )
        .unwrap();
    let snapshot = snapshot_with_text(&runtime, text_id, state);
    let expected = invalid_snapshot(collab_types::SnapshotInvariant::OperationIdentity);
    assert_eq!(snapshot.clone().validate().map(|_| ()), expected);
    assert_eq!(
        Snapshot::decode_canonical(&snapshot.snapshot_blob_bytes().unwrap()).map(|_| ()),
        expected
    );
}

#[test]
fn an_inline_entry_that_names_an_ordinary_run_is_refused_when_a_snapshot_is_decoded() {
    let (mut runtime, text_id) = base_with("ab");
    commit(&mut runtime, insert_mention(text_id, 1, "u1"));
    let bytes = runtime.current_snapshot().snapshot_blob_bytes().unwrap();
    Snapshot::decode_canonical(&bytes).expect("the control decodes");
    // Rewrite the entry so that it names the ordinary run "ab" instead of its own run: the entry
    // list is still sorted and unique, but the run it names is not exactly one U+FFFC scalar.
    let base_run = OperationId::new(runtime.actor_id(), 1, 1).unwrap();
    let rebuilt = rebuild_blob_with_mutated_state(&bytes, |state| {
        let CborValue::Map(fields) = state else {
            panic!("the state is a map")
        };
        let (_, texts) = fields
            .iter_mut()
            .find(|(key, _)| key == &CborValue::Text("texts".into()))
            .expect("texts");
        let CborValue::Array(texts) = texts else {
            panic!("texts are an array")
        };
        let CborValue::Map(text) = &mut texts[0] else {
            panic!("a text is a map")
        };
        let (_, inlines) = text
            .iter_mut()
            .find(|(key, _)| key == &CborValue::Text("inlines".into()))
            .expect("inlines");
        let CborValue::Array(entries) = inlines else {
            panic!("inlines are an array")
        };
        let CborValue::Array(entry) = &mut entries[0] else {
            panic!("an entry is an array")
        };
        entry[0] = collab_types::identifier_cbor::operation_id_to_cbor(&base_run);
    });
    assert!(Snapshot::decode_canonical(&rebuilt).is_err());
}

/// The snapshot blob with its canonical state edited, re-wrapped (the blob is a map holding the
/// state as a byte string).
fn rebuild_blob_with_mutated_state(
    blob: &[u8],
    mutate_state: impl FnOnce(&mut collab_codec::CborValue),
) -> Vec<u8> {
    use collab_codec::{decode_canonical, encode};
    let collab_codec::CborValue::Map(mut fields) = decode_canonical(blob).unwrap() else {
        panic!("the snapshot is a map");
    };
    let entry = fields
        .iter_mut()
        .find(|(key, _)| key == &collab_codec::CborValue::Text("canonical_state".into()))
        .expect("canonical_state field");
    let collab_codec::CborValue::Bytes(state_bytes) = &entry.1 else {
        panic!("canonical_state is a byte string");
    };
    let mut state = decode_canonical(state_bytes).unwrap();
    mutate_state(&mut state);
    entry.1 = collab_codec::CborValue::Bytes(encode(&state).unwrap());
    encode(&collab_codec::CborValue::Map(fields)).unwrap()
}
