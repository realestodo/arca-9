//! RM4.7 T2 section 3 (ADR-0024 decision 1, rules I1 to I9): the text state holds inline atoms. An
//! inline atom is a run of one scalar, U+FFFC, whose identity is recorded in `inlines` with its kind
//! and its immutable value. Identity, not the character, decides whether a U+FFFC is an inline atom.

use super::*;
use collab_types::inline_catalog::{InlineKind, INLINE_SCALAR, INLINE_UTF8};
use collab_types::{ActorId, AtomId, Operation, TextInsertInline};

/// A causal context built from explicit happens-before pairs, plus the order of the operations of
/// one change. Anything else is concurrent.
struct Pairs(Vec<(OperationId, OperationId)>);

impl CausalContext for Pairs {
    fn operation_happens_before(&self, candidate: OperationId, current: OperationId) -> bool {
        if candidate.actor_id == current.actor_id
            && candidate.actor_sequence == current.actor_sequence
        {
            return candidate.operation_index < current.operation_index;
        }
        self.0.contains(&(candidate, current))
    }
}

fn text_id() -> TextId {
    TextId::from_bytes([5; 16])
}

fn op(actor: u8, sequence: u64) -> OperationId {
    OperationId::new(ActorId::from_bytes([actor; 16]), sequence, 0).unwrap()
}

fn text_value(value: &str) -> CanonicalValue {
    CanonicalValue::Text(value.to_owned())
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

fn inline_at(
    state: &RunCompressedTextState,
    scalar_index: usize,
    kind: InlineKind,
    value: CanonicalValue,
) -> TextInsertInline {
    let gap = state
        .anchor_at(scalar_index, AnchorAssociation::AfterConcurrent)
        .unwrap();
    TextInsertInline {
        text_id: text_id(),
        left_origin: gap.left,
        right_origin: gap.right,
        kind,
        value,
    }
}

fn insert_text(state: &mut RunCompressedTextState, id: OperationId, at: usize, text: &str) {
    let gap = state
        .anchor_at(at, AnchorAssociation::AfterConcurrent)
        .unwrap();
    state
        .apply_insert_run(
            id,
            &TextInsertRun::new(text_id(), gap.left, gap.right, text).unwrap(),
            &ChainEverything,
        )
        .unwrap();
}

/// Every other operation happens before the one being applied: the history is a single chain in the
/// order of application.
struct ChainEverything;

impl CausalContext for ChainEverything {
    fn operation_happens_before(&self, candidate: OperationId, current: OperationId) -> bool {
        if candidate.actor_id == current.actor_id
            && candidate.actor_sequence == current.actor_sequence
        {
            return candidate.operation_index < current.operation_index;
        }
        true
    }
}

fn base_text(visible: &str) -> (RunCompressedTextState, OperationId) {
    let mut state = RunCompressedTextState::new(text_id());
    let base = op(0x0a, 1);
    insert_text(&mut state, base, 0, visible);
    (state, base)
}

/// What a replica shows: its canonical bytes, its visible text, and the atoms in listing order.
type Observed = (
    Vec<u8>,
    String,
    Vec<(OperationId, InlineKind, Option<usize>)>,
);

fn views(state: &RunCompressedTextState) -> Vec<(OperationId, InlineKind, Option<usize>)> {
    state
        .inline_atoms()
        .into_iter()
        .map(|atom| (atom.operation_id, atom.kind, atom.visible_scalar_index))
        .collect()
}

#[test]
fn an_inline_inserts_at_the_start_in_the_middle_and_at_the_end() {
    let (mut state, _) = base_text("ab");
    let start = op(0x0b, 1);
    let middle = op(0x0c, 1);
    let end = op(0x0d, 1);
    let insert = inline_at(&state, 0, InlineKind::Mention, mention("u1"));
    state
        .apply_insert_inline(start, &insert, &ChainEverything)
        .unwrap();
    assert_eq!(state.visible_text(), "\u{FFFC}ab");
    let insert = inline_at(&state, 2, InlineKind::Date, date("2026-11-13"));
    state
        .apply_insert_inline(middle, &insert, &ChainEverything)
        .unwrap();
    assert_eq!(state.visible_text(), "\u{FFFC}a\u{FFFC}b");
    let insert = inline_at(&state, 4, InlineKind::InlineEquation, equation("x^2"));
    state
        .apply_insert_inline(end, &insert, &ChainEverything)
        .unwrap();
    assert_eq!(state.visible_text(), "\u{FFFC}a\u{FFFC}b\u{FFFC}");
    assert_eq!(state.scalar_len(), 5);
    // The atoms are listed in document order, each with its visible scalar index.
    assert_eq!(
        views(&state),
        vec![
            (start, InlineKind::Mention, Some(0)),
            (middle, InlineKind::Date, Some(2)),
            (end, InlineKind::InlineEquation, Some(4)),
        ]
    );
    let atoms = state.inline_atoms();
    assert_eq!(atoms[0].value, mention("u1"));
    assert_eq!(atoms[1].value, date("2026-11-13"));
    assert_eq!(atoms[2].value, equation("x^2"));
    // Rule I1: the atom is a run of one scalar whose payload is the three bytes of U+FFFC, and the
    // operation 32 of the same text is unchanged.
    let decoded = decode_canonical_text(state.canonical_cbor().unwrap()).unwrap();
    assert_eq!(decoded.runs.len(), 4);
    let inline_runs = decoded
        .runs
        .iter()
        .filter(|run| run.record.utf8 == INLINE_UTF8 && run.record.scalar_count == 1)
        .count();
    assert_eq!(inline_runs, 3);
}

#[test]
fn an_inline_applies_through_apply_operation_and_ignores_another_text() {
    let (mut state, _) = base_text("ab");
    let insert = inline_at(&state, 1, InlineKind::Mention, mention("u1"));
    let id = op(0x0b, 1);
    state
        .apply_operation(
            id,
            &Operation::TextInsertInline(insert.clone()),
            &ChainEverything,
        )
        .unwrap();
    assert_eq!(state.visible_text(), "a\u{FFFC}b");
    let before = state.clone();
    let mut other = insert;
    other.text_id = TextId::from_bytes([6; 16]);
    state
        .apply_operation(
            op(0x0c, 1),
            &Operation::TextInsertInline(other),
            &ChainEverything,
        )
        .unwrap();
    assert!(state.structurally_equal(&before));
}

#[test]
fn concurrent_inline_inserts_at_one_gap_converge_in_every_delivery_order() {
    let (base_state, base) = base_text("ab");
    let a = op(0x01, 1);
    let b = op(0x02, 1);
    let c = op(0x03, 1);
    let inserts = [
        (
            a,
            inline_at(&base_state, 1, InlineKind::Mention, mention("a")),
        ),
        (b, inline_at(&base_state, 1, InlineKind::Date, date("b"))),
        (
            c,
            inline_at(&base_state, 1, InlineKind::InlineEquation, equation("c")),
        ),
    ];
    // Every inline follows the base run and none follows another: they are concurrent.
    let causal = Pairs(vec![(base, a), (base, b), (base, c)]);
    let permutations: [[usize; 3]; 6] = [
        [0, 1, 2],
        [0, 2, 1],
        [1, 0, 2],
        [1, 2, 0],
        [2, 0, 1],
        [2, 1, 0],
    ];
    let mut reference: Option<Observed> = None;
    for order in permutations {
        let mut state = base_state.clone();
        for index in order {
            let (id, insert) = &inserts[index];
            state.apply_insert_inline(*id, insert, &causal).unwrap();
        }
        let observed = (
            state.canonical_bytes().unwrap(),
            state.visible_text(),
            views(&state),
        );
        match &reference {
            None => reference = Some(observed),
            Some(expected) => assert_eq!(&observed, expected, "order {order:?}"),
        }
    }
    let (_, visible, atoms) = reference.unwrap();
    assert_eq!(visible.chars().filter(|c| *c == INLINE_SCALAR).count(), 3);
    assert_eq!(atoms.len(), 3);
    assert!(atoms.iter().all(|(_, _, index)| index.is_some()));
}

#[test]
fn a_deleted_inline_keeps_its_entry_and_reports_no_visible_index() {
    let (mut state, _) = base_text("ab");
    let id = op(0x0b, 1);
    let insert = inline_at(&state, 1, InlineKind::Mention, mention("u1"));
    state
        .apply_insert_inline(id, &insert, &ChainEverything)
        .unwrap();
    assert_eq!(views(&state), vec![(id, InlineKind::Mention, Some(1))]);
    state
        .apply_delete_atoms(
            op(0x0c, 1),
            &TextDeleteAtoms {
                text_id: text_id(),
                intervals: vec![AtomInterval {
                    run_id: id,
                    start_scalar: 0,
                    scalar_count: 1,
                }],
            },
            &ChainEverything,
        )
        .unwrap();
    assert_eq!(state.visible_text(), "ab");
    // Rule I7: the deletion is recorded like any other scalar's, and `inlines` keeps the entry.
    assert_eq!(views(&state), vec![(id, InlineKind::Mention, None)]);
    assert_eq!(state.inline_atoms()[0].value, mention("u1"));
    let restored =
        RunCompressedTextState::from_canonical_cbor(state.canonical_cbor().unwrap()).unwrap();
    assert_eq!(views(&restored), vec![(id, InlineKind::Mention, None)]);
}

#[test]
fn the_atoms_are_listed_in_document_order_and_the_deleted_ones_last_by_operation_id() {
    let (mut state, _) = base_text("abc");
    // Inserted in an order that is neither the document order nor the identifier order.
    let ids = [op(0x30, 1), op(0x10, 1), op(0x20, 1), op(0x05, 1)];
    for (id, at) in [(ids[0], 3), (ids[1], 0), (ids[2], 2), (ids[3], 1)] {
        let insert = inline_at(&state, at, InlineKind::Mention, mention("u"));
        state
            .apply_insert_inline(id, &insert, &ChainEverything)
            .unwrap();
    }
    assert_eq!(state.visible_text(), "\u{FFFC}\u{FFFC}a\u{FFFC}bc\u{FFFC}");
    let order: Vec<OperationId> = state
        .inline_atoms()
        .iter()
        .map(|atom| atom.operation_id)
        .collect();
    assert_eq!(order, vec![ids[1], ids[3], ids[2], ids[0]]);
    // Delete the first and the third: they leave the document order and are listed last, by
    // OperationId.
    for (n, id) in [ids[1], ids[2]].into_iter().enumerate() {
        state
            .apply_delete_atoms(
                op(0x40, 1 + n as u64),
                &TextDeleteAtoms {
                    text_id: text_id(),
                    intervals: vec![AtomInterval {
                        run_id: id,
                        start_scalar: 0,
                        scalar_count: 1,
                    }],
                },
                &ChainEverything,
            )
            .unwrap();
    }
    let listed = views(&state);
    assert_eq!(
        listed.iter().map(|(id, _, _)| *id).collect::<Vec<_>>(),
        vec![ids[3], ids[0], ids[1], ids[2]]
    );
    assert_eq!(listed[0].2, Some(0));
    assert_eq!(listed[1].2, Some(4));
    assert_eq!(listed[2].2, None);
    assert_eq!(listed[3].2, None);
}

#[test]
fn a_typed_object_replacement_character_is_not_an_inline() {
    let mut state = RunCompressedTextState::new(text_id());
    insert_text(&mut state, op(0x0a, 1), 0, "a\u{FFFC}b");
    assert_eq!(state.visible_text(), "a\u{FFFC}b");
    assert_eq!(state.scalar_len(), 3);
    // Rule I2: the identity decides. An operation 32 holding exactly U+FFFC is ordinary text too.
    insert_text(&mut state, op(0x0b, 1), 1, "\u{FFFC}");
    assert!(state.inline_atoms().is_empty());
    let restored =
        RunCompressedTextState::from_canonical_cbor(state.canonical_cbor().unwrap()).unwrap();
    assert!(restored.inline_atoms().is_empty());
    assert_eq!(restored, state);
    let CborValue::Map(fields) = state.canonical_cbor().unwrap() else {
        panic!("a canonical text is a map");
    };
    let (_, CborValue::Array(inlines)) = fields
        .iter()
        .find(|(key, _)| key == &CborValue::Text("inlines".into()))
        .unwrap()
    else {
        panic!("inlines are an array");
    };
    assert!(inlines.is_empty());
}

#[test]
fn reapplying_an_inline_is_a_no_op_and_a_differing_payload_is_structural() {
    let (mut state, _) = base_text("ab");
    let id = op(0x0b, 1);
    let insert = inline_at(&state, 1, InlineKind::Mention, mention("u1"));
    state
        .apply_insert_inline(id, &insert, &ChainEverything)
        .unwrap();
    let applied = state.clone();
    state
        .apply_insert_inline(id, &insert, &ChainEverything)
        .unwrap();
    assert!(
        state.structurally_equal(&applied),
        "an identical redelivery is a no-op"
    );

    for different in [
        TextInsertInline {
            value: mention("u2"),
            ..insert.clone()
        },
        TextInsertInline {
            kind: InlineKind::Date,
            value: date("2026-11-13"),
            ..insert.clone()
        },
    ] {
        let result = state.apply_insert_inline(id, &different, &ChainEverything);
        assert!(
            matches!(result, Err(CollabError::Structural(_))),
            "{result:?}"
        );
        assert!(
            state.structurally_equal(&applied),
            "a refusal writes nothing"
        );
    }

    // An OperationId that already names an ordinary run cannot become an inline atom.
    let base = op(0x0a, 1);
    let result = state.apply_insert_inline(base, &insert, &ChainEverything);
    assert!(
        matches!(result, Err(CollabError::Structural(_))),
        "{result:?}"
    );
    assert!(state.structurally_equal(&applied));
}

#[test]
fn a_refused_inline_leaves_the_state_unchanged() {
    let (mut state, _) = base_text("ab");
    let before = state.clone();
    let unknown = AtomRef::Atom(AtomId::new(op(0x77, 9), 0));
    let insert = TextInsertInline {
        text_id: text_id(),
        left_origin: unknown,
        right_origin: AtomRef::End,
        kind: InlineKind::Mention,
        value: mention("u1"),
    };
    assert_eq!(
        state.apply_insert_inline(op(0x0b, 1), &insert, &ChainEverything),
        Err(CollabError::UnknownAtom)
    );
    assert!(state.structurally_equal(&before));
    assert!(state.inline_atoms().is_empty());

    // The origins of an inline must be in the prepare version of the operation (rule I6): a
    // causal context that does not know the base run refuses it, and writes nothing.
    let insert = inline_at(&state, 1, InlineKind::Mention, mention("u1"));
    assert_eq!(
        state.apply_insert_inline(op(0x0b, 1), &insert, &Pairs(Vec::new())),
        Err(CollabError::UnknownAtom)
    );
    assert!(state.structurally_equal(&before));
}

#[test]
fn the_compacted_run_no_op_records_no_inline() {
    let (mut state, _) = base_text("ab");
    let purged = op(0x0e, 3);
    state
        .install_compaction_redirect(AtomId::new(purged, 0), AtomRef::Start, AtomRef::End)
        .unwrap();
    let before = state.clone();
    let insert = inline_at(&state, 1, InlineKind::Mention, mention("u1"));
    state
        .apply_insert_inline(purged, &insert, &ChainEverything)
        .unwrap();
    assert!(
        state.inline_atoms().is_empty(),
        "no run, so no inline entry"
    );
    assert!(state.structurally_equal(&before));
}

#[test]
fn the_canonical_form_round_trips_and_sorts_the_entries_by_operation_id() {
    let (mut state, _) = base_text("abc");
    for (id, at, kind, value) in [
        (op(0x30, 1), 3, InlineKind::FootnoteReference, {
            CanonicalValue::Map(vec![(text_value("identifier"), text_value("fn-1"))])
        }),
        (op(0x10, 1), 0, InlineKind::Mention, mention("u1")),
        (op(0x20, 1), 2, InlineKind::Date, date("2026-11-13")),
    ] {
        let insert = inline_at(&state, at, kind, value);
        state
            .apply_insert_inline(id, &insert, &ChainEverything)
            .unwrap();
    }
    let canonical = state.canonical_cbor().unwrap();
    let CborValue::Map(fields) = &canonical else {
        panic!("a canonical text is a map");
    };
    let names: Vec<&CborValue> = fields.iter().map(|(key, _)| key).collect();
    assert!(names.contains(&&CborValue::Text("inlines".into())));
    let (_, CborValue::Array(entries)) = fields
        .iter()
        .find(|(key, _)| key == &CborValue::Text("inlines".into()))
        .unwrap()
    else {
        panic!("inlines are an array");
    };
    assert_eq!(entries.len(), 3);
    let ids: Vec<OperationId> = entries
        .iter()
        .map(|entry| {
            let CborValue::Array(entry) = entry else {
                panic!("an entry is an array")
            };
            assert_eq!(entry.len(), 3);
            operation_id_from_cbor(entry[0].clone()).unwrap()
        })
        .collect();
    assert_eq!(ids, vec![op(0x10, 1), op(0x20, 1), op(0x30, 1)]);
    let CborValue::Array(first) = &entries[0] else {
        unreachable!()
    };
    assert_eq!(first[1], CborValue::Text("core.mention".into()));

    let restored = RunCompressedTextState::from_canonical_cbor(canonical.clone()).unwrap();
    assert_eq!(restored, state);
    assert_eq!(restored.canonical_cbor().unwrap(), canonical);
    assert_eq!(views(&restored), views(&state));
    assert_eq!(
        restored.canonical_bytes().unwrap(),
        state.canonical_bytes().unwrap()
    );
    // The cache is invalidated by an inline insert: the bytes after it differ from the bytes before.
    let cached = state.canonical_bytes_cached().unwrap();
    let insert = inline_at(&state, 1, InlineKind::Mention, mention("u9"));
    state
        .apply_insert_inline(op(0x40, 1), &insert, &ChainEverything)
        .unwrap();
    assert_ne!(state.canonical_bytes_cached().unwrap(), cached);
    assert_eq!(
        state.canonical_bytes_cached().unwrap(),
        state.canonical_bytes().unwrap()
    );
}

fn inlines_mut(value: &mut CborValue) -> &mut Vec<CborValue> {
    let CborValue::Map(fields) = value else {
        panic!("a canonical text is a map");
    };
    let (_, CborValue::Array(entries)) = fields
        .iter_mut()
        .find(|(key, _)| key == &CborValue::Text("inlines".into()))
        .unwrap()
    else {
        panic!("inlines are an array");
    };
    entries
}

fn mutate_runs(value: &CborValue, mutate: impl FnOnce(&mut [CanonicalTextRun])) -> CborValue {
    let mut decoded = decode_canonical_text(value.clone()).unwrap();
    mutate(&mut decoded.runs);
    encode_canonical_text(
        decoded.text_id,
        decoded.runs,
        decoded.deletions,
        &decoded.marks,
        &decoded.inlines,
    )
    .unwrap()
}

fn entry(id: OperationId, kind: &str, value: CanonicalValue) -> CborValue {
    CborValue::Array(vec![
        operation_id_to_cbor(&id),
        CborValue::Text(kind.to_owned()),
        canonical_value_to_cbor(&value).unwrap(),
    ])
}

/// A canonical text with two inlines and the ordinary runs "ab" and "cd".
fn canonical_with_two_inlines() -> (CborValue, [OperationId; 2]) {
    let (mut state, _) = base_text("ab");
    let first = op(0x10, 1);
    let second = op(0x20, 1);
    for (id, at) in [(first, 0), (second, 3)] {
        let insert = inline_at(&state, at, InlineKind::Mention, mention("u1"));
        state
            .apply_insert_inline(id, &insert, &ChainEverything)
            .unwrap();
    }
    (state.canonical_cbor().unwrap(), [first, second])
}

fn structural(result: Result<CanonicalTextParts>) -> bool {
    matches!(result, Err(CollabError::Structural(message)) if message.contains("inline"))
}

#[test]
fn the_decoder_refuses_entries_that_are_not_strictly_ascending() {
    let (canonical, [first, second]) = canonical_with_two_inlines();
    assert!(decode_canonical_text(canonical.clone()).is_ok());
    // Swapped.
    let mut swapped = canonical.clone();
    inlines_mut(&mut swapped).swap(0, 1);
    assert!(structural(decode_canonical_text(swapped.clone())));
    assert!(RunCompressedTextState::from_canonical_cbor(swapped).is_err());
    // A repeated operation id.
    let mut repeated = canonical;
    inlines_mut(&mut repeated)[1] = entry(first, "core.mention", mention("u1"));
    assert!(structural(decode_canonical_text(repeated)));
    let _ = second;
}

#[test]
fn the_decoder_refuses_an_entry_whose_run_is_missing() {
    let (canonical, _) = canonical_with_two_inlines();
    let mut missing = canonical;
    // An operation id that names no run, sorted after the others.
    inlines_mut(&mut missing).push(entry(op(0x99, 1), "core.mention", mention("u1")));
    assert!(structural(decode_canonical_text(missing.clone())));
    assert!(RunCompressedTextState::from_canonical_cbor(missing).is_err());
}

#[test]
fn the_decoder_refuses_an_entry_whose_run_is_ordinary_text() {
    let (canonical, _) = canonical_with_two_inlines();
    // The base run "ab" is an ordinary run: its payload is not U+FFFC.
    let mut ordinary = canonical;
    let base = op(0x0a, 1);
    let entries = inlines_mut(&mut ordinary);
    entries.insert(0, entry(base, "core.mention", mention("u1")));
    entries.sort_by_key(|entry| {
        let CborValue::Array(entry) = entry else {
            unreachable!()
        };
        operation_id_from_cbor(entry[0].clone()).unwrap()
    });
    assert!(structural(decode_canonical_text(ordinary.clone())));
    assert!(RunCompressedTextState::from_canonical_cbor(ordinary).is_err());
}

#[test]
fn the_decoder_refuses_an_entry_whose_run_holds_two_scalars() {
    let (canonical, [first, _]) = canonical_with_two_inlines();
    // The run of the first inline, rewritten to a payload of two U+FFFC scalars.
    let two = mutate_runs(&canonical, |runs| {
        for run in runs.iter_mut() {
            if run.record.run_id == first {
                run.record.utf8 = [INLINE_UTF8, INLINE_UTF8].concat();
                run.record.scalar_count = 2;
            }
        }
    });
    assert!(structural(decode_canonical_text(two.clone())));
    assert!(RunCompressedTextState::from_canonical_cbor(two).is_err());
    // The payload of one U+FFFC with a scalar count of two.
    let counted = mutate_runs(&canonical, |runs| {
        for run in runs.iter_mut() {
            if run.record.run_id == first {
                run.record.scalar_count = 2;
            }
        }
    });
    assert!(structural(decode_canonical_text(counted.clone())));
    assert!(RunCompressedTextState::from_canonical_cbor(counted).is_err());
    // The same run without an entry is ordinary text, so a two-scalar run alone decodes.
    let mut ordinary = mutate_runs(&canonical, |runs| {
        for run in runs.iter_mut() {
            if run.record.run_id == first {
                run.record.utf8 = [INLINE_UTF8, INLINE_UTF8].concat();
                run.record.scalar_count = 2;
            }
        }
    });
    inlines_mut(&mut ordinary).remove(0);
    assert!(RunCompressedTextState::from_canonical_cbor(ordinary).is_ok());
}

#[test]
fn the_decoder_refuses_an_unknown_kind_and_an_invalid_value_with_the_catalog_class() {
    let (canonical, [first, _]) = canonical_with_two_inlines();
    let refused = |kind: &str, value: CanonicalValue| {
        let mut changed = canonical.clone();
        inlines_mut(&mut changed)[0] = entry(first, kind, value);
        matches!(
            decode_canonical_text(changed.clone()),
            Err(CollabError::InvalidRange)
        ) && matches!(
            RunCompressedTextState::from_canonical_cbor(changed),
            Err(CollabError::InvalidRange)
        )
    };
    assert!(refused("core.link", mention("u1")));
    assert!(refused("mention", mention("u1")));
    assert!(refused("", mention("u1")));
    assert!(refused("core.mention", mention("")));
    assert!(refused("core.mention", date("2026-11-13")));
    assert!(refused("core.mention", CanonicalValue::Null));
    assert!(refused(
        "core.footnote-reference",
        CanonicalValue::Map(vec![(text_value("identifier"), text_value("a b"))])
    ));
    // The controls: a valid value of another kind is admitted.
    let mut changed = canonical;
    inlines_mut(&mut changed)[0] = entry(first, "core.date", date("2026-11-13"));
    assert!(RunCompressedTextState::from_canonical_cbor(changed).is_ok());
}

#[test]
fn the_decoder_refuses_a_malformed_inlines_field() {
    let (canonical, _) = canonical_with_two_inlines();
    // The key is required.
    let CborValue::Map(fields) = &canonical else {
        unreachable!()
    };
    let without: Vec<_> = fields
        .iter()
        .filter(|(key, _)| key != &CborValue::Text("inlines".into()))
        .cloned()
        .collect();
    assert_eq!(
        decode_canonical_text(CborValue::Map(without)).unwrap_err(),
        CollabError::Structural("missing field inlines".into())
    );
    // The field is an array of three-element entries.
    let mut not_array = canonical.clone();
    let CborValue::Map(fields) = &mut not_array else {
        unreachable!()
    };
    for (key, value) in fields.iter_mut() {
        if key == &CborValue::Text("inlines".into()) {
            *value = CborValue::Int(0);
        }
    }
    assert!(matches!(
        decode_canonical_text(not_array),
        Err(CollabError::Codec(_))
    ));
    for bad in [
        CborValue::Array(vec![operation_id_to_cbor(&op(0x10, 1))]),
        CborValue::Array(vec![
            operation_id_to_cbor(&op(0x10, 1)),
            CborValue::Text("core.mention".into()),
        ]),
        CborValue::Array(vec![
            operation_id_to_cbor(&op(0x10, 1)),
            CborValue::Int(1),
            CborValue::Null,
        ]),
        CborValue::Int(3),
    ] {
        let mut changed = canonical.clone();
        inlines_mut(&mut changed)[0] = bad;
        assert!(
            matches!(decode_canonical_text(changed), Err(CollabError::Codec(_))),
            "a malformed entry is a shape failure"
        );
    }
}

#[test]
fn the_index_conversions_count_the_atom_as_one_scalar_and_one_utf16_unit() {
    let (mut state, _) = base_text("a\u{1F600}b");
    let insert = inline_at(&state, 2, InlineKind::Mention, mention("u1"));
    state
        .apply_insert_inline(op(0x0b, 1), &insert, &ChainEverything)
        .unwrap();
    assert_eq!(state.visible_text(), "a\u{1F600}\u{FFFC}b");
    assert_eq!(state.scalar_len(), 4);
    // Scalar index -> UTF-16 offset: a is 1, the emoji is 2, the atom is 1.
    for (scalar, utf16, utf8) in [(0, 0, 0), (1, 1, 1), (2, 3, 5), (3, 4, 8), (4, 5, 9)] {
        assert_eq!(
            state
                .offset_from_scalar_index(IndexUnit::Utf16CodeUnit, scalar)
                .unwrap(),
            utf16,
            "scalar {scalar} in UTF-16"
        );
        assert_eq!(
            state
                .offset_from_scalar_index(IndexUnit::Utf8Byte, scalar)
                .unwrap(),
            utf8,
            "scalar {scalar} in UTF-8"
        );
        assert_eq!(
            state
                .scalar_index_from_offset(IndexUnit::Utf16CodeUnit, utf16)
                .unwrap(),
            scalar
        );
        assert_eq!(
            state
                .scalar_index_from_offset(IndexUnit::Utf8Byte, utf8)
                .unwrap(),
            scalar
        );
    }
    // A UTF-16 offset in the middle of the emoji is not a scalar boundary.
    assert!(state
        .scalar_index_from_offset(IndexUnit::Utf16CodeUnit, 2)
        .is_err());
    // The atom is one visible atom, between the emoji and b.
    assert_eq!(state.visible_atoms().len(), 4);
    assert_eq!(state.inline_atoms()[0].visible_scalar_index, Some(2));
}
