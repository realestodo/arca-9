//! In-crate text oracle tests moved from `collab-text` (RM4.2 item 2). Each test
//! compares the production `RunCompressedTextState` with `RTextState` or
//! `ReferenceTextState`, so the oracle crate owns them. Test names are unchanged.

use collab_text::*;
use collab_text_oracle::{RTextState, ReferenceTextState};
use collab_types::{
    ActorId, AnchorAssociation, AtomId, AtomInterval, AtomRef, CanonicalValue, IndexUnit,
    MarkBoundaryMode, MarkValue, OperationId, Result, TextDeleteAtoms, TextId, TextInsertRun,
    TextMarkSpan,
};

fn op(actor_hex: &str, sequence: u64) -> OperationId {
    OperationId::new(ActorId::from_hex(actor_hex).unwrap(), sequence, 0).unwrap()
}

struct ExistingAtomsHappenBefore;

impl CausalContext for ExistingAtomsHappenBefore {
    fn operation_happens_before(&self, candidate: OperationId, current: OperationId) -> bool {
        if candidate.actor_id == current.actor_id
            && candidate.actor_sequence == current.actor_sequence
        {
            return candidate.operation_index < current.operation_index;
        }
        true
    }
}

struct OnlyBaseHappensBefore(OperationId);

impl CausalContext for OnlyBaseHappensBefore {
    fn operation_happens_before(&self, candidate: OperationId, current: OperationId) -> bool {
        if candidate.actor_id == current.actor_id
            && candidate.actor_sequence == current.actor_sequence
        {
            return candidate.operation_index < current.operation_index;
        }
        candidate == self.0
    }
}

#[test]
fn concurrent_runs_at_same_gap_are_not_interleaved() {
    let text_id = TextId::default();
    let mut text = RTextState::new(text_id);
    let base = op("00000000000000000000000000000001", 1);
    text.apply_insert_run(
        base,
        &TextInsertRun::new(text_id, AtomRef::Start, AtomRef::End, "milk").unwrap(),
        &NoCausalContext,
    )
    .unwrap();
    let at_end = text
        .anchor_at(4, AnchorAssociation::AfterConcurrent)
        .unwrap();
    let a = op("0000000000000000000000000000000a", 1);
    let b = op("0000000000000000000000000000000b", 1);
    text.apply_insert_run(
        b,
        &TextInsertRun::new(text_id, at_end.left, at_end.right, " oranges").unwrap(),
        &OnlyBaseHappensBefore(base),
    )
    .unwrap();
    text.apply_insert_run(
        a,
        &TextInsertRun::new(text_id, at_end.left, at_end.right, " apples").unwrap(),
        &OnlyBaseHappensBefore(base),
    )
    .unwrap();
    assert_eq!(text.visible_text(), "milk apples oranges");
}

#[test]
fn run_compressed_canonical_round_trips_with_concurrency_and_deletions() {
    let text_id = TextId::default();
    let mut text = RTextState::new(text_id);
    let base = op("00000000000000000000000000000001", 1);
    text.apply_insert_run(
        base,
        &TextInsertRun::new(text_id, AtomRef::Start, AtomRef::End, "milk").unwrap(),
        &NoCausalContext,
    )
    .unwrap();
    let at_end = text
        .anchor_at(4, AnchorAssociation::AfterConcurrent)
        .unwrap();
    let a = op("0000000000000000000000000000000a", 1);
    let b = op("0000000000000000000000000000000b", 1);
    text.apply_insert_run(
        b,
        &TextInsertRun::new(text_id, at_end.left, at_end.right, " oranges").unwrap(),
        &OnlyBaseHappensBefore(base),
    )
    .unwrap();
    text.apply_insert_run(
        a,
        &TextInsertRun::new(text_id, at_end.left, at_end.right, " apples").unwrap(),
        &OnlyBaseHappensBefore(base),
    )
    .unwrap();
    let intervals = text.delete_intervals_for_visible_range(0, 2).unwrap();
    text.apply_delete_atoms(
        op("0000000000000000000000000000000c", 1),
        &TextDeleteAtoms { text_id, intervals },
        &ExistingAtomsHappenBefore,
    )
    .unwrap();
    assert_eq!(text.visible_text(), "lk apples oranges");

    // Run-compressed canonical (ADR-0010): reconstruct atoms from runs +
    // head side + deletion intervals; the decoded state must be identical.
    let decoded = RTextState::from_canonical_cbor(text.canonical_cbor().unwrap()).unwrap();
    assert_eq!(decoded, text);
    assert_eq!(decoded.visible_text(), text.visible_text());
    assert_eq!(
        decoded.canonical_bytes().unwrap(),
        text.canonical_bytes().unwrap()
    );
}

#[test]
fn delete_observed_atom_does_not_capture_concurrent_insert() {
    let text_id = TextId::default();
    let mut text = RTextState::new(text_id);
    let base = op("00000000000000000000000000000001", 1);
    text.apply_insert_run(
        base,
        &TextInsertRun::new(text_id, AtomRef::Start, AtomRef::End, "abc").unwrap(),
        &NoCausalContext,
    )
    .unwrap();
    let intervals = text.delete_intervals_for_visible_range(1, 2).unwrap();
    let anchor = text
        .anchor_at(2, AnchorAssociation::AfterConcurrent)
        .unwrap();
    text.apply_delete_atoms(
        op("0000000000000000000000000000000a", 1),
        &TextDeleteAtoms { text_id, intervals },
        &ExistingAtomsHappenBefore,
    )
    .unwrap();
    text.apply_insert_run(
        op("0000000000000000000000000000000b", 1),
        &TextInsertRun::new(text_id, anchor.left, anchor.right, "X").unwrap(),
        &ExistingAtomsHappenBefore,
    )
    .unwrap();
    assert_eq!(text.visible_text(), "aXc");
}

#[test]
fn index_conversion_rejects_split_utf_boundaries() {
    let text_id = TextId::default();
    let mut text = RTextState::new(text_id);
    let base = op("00000000000000000000000000000001", 1);
    text.apply_insert_run(
        base,
        &TextInsertRun::new(text_id, AtomRef::Start, AtomRef::End, "A😀é").unwrap(),
        &NoCausalContext,
    )
    .unwrap();

    assert_eq!(
        text.scalar_index_from_offset(IndexUnit::Utf8Byte, 5)
            .unwrap(),
        2
    );
    assert_eq!(
        text.scalar_index_from_offset(IndexUnit::Utf16CodeUnit, 3)
            .unwrap(),
        2
    );
    assert!(text
        .scalar_index_from_offset(IndexUnit::Utf8Byte, 2)
        .is_err());
    assert!(text
        .scalar_index_from_offset(IndexUnit::Utf16CodeUnit, 2)
        .is_err());
    assert_eq!(
        text.offset_from_scalar_index(IndexUnit::Utf16CodeUnit, 4)
            .unwrap(),
        5
    );
}

#[test]
fn long_single_run_canonicalizes_without_stack_growth() {
    let text_id = TextId::default();
    let mut text = RTextState::new(text_id);
    let base = op("00000000000000000000000000000001", 1);
    let body = "x".repeat(12_000);
    text.apply_insert_run(
        base,
        &TextInsertRun::new(text_id, AtomRef::Start, AtomRef::End, &body).unwrap(),
        &NoCausalContext,
    )
    .unwrap();

    assert_eq!(text.scalar_len(), 12_000);
    assert_eq!(text.visible_text(), body);
    assert!(!text.canonical_bytes().unwrap().is_empty());
}

// CB-3 differential oracle: a deterministic splitmix64 RNG drives randomized
// edits validated against an independent oracle.

struct OracleRng {
    state: u64,
}

impl OracleRng {
    fn new(seed: u64) -> Self {
        Self {
            state: seed.wrapping_add(0x9e37_79b9_7f4a_7c15),
        }
    }

    fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.state;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    fn below(&mut self, bound: usize) -> usize {
        if bound == 0 {
            0
        } else {
            (self.next_u64() % bound as u64) as usize
        }
    }
}

#[test]
fn randomized_single_actor_edits_match_string_oracle() {
    // For a single sequential actor there is no concurrency, so the visible
    // text is exactly a plain string with the same inserts/deletes applied.
    // That plain string is a fully independent oracle for the optimized
    // model's caches, child index, and run machinery.
    let text_id = TextId::default();
    let ctx = ExistingAtomsHappenBefore;
    for seed in 0..64u64 {
        let mut text = RTextState::new(text_id);
        let mut oracle: Vec<char> = Vec::new();
        let mut rng = OracleRng::new(seed);
        let mut sequence = 1u64;
        let mut log: Vec<String> = Vec::new();
        for _ in 0..40 {
            let len = oracle.len();
            let do_insert = len == 0 || rng.below(3) != 0;
            if do_insert {
                let pos = rng.below(len + 1);
                let count = 1 + rng.below(4);
                let payload: String = (0..count)
                    .map(|_| char::from(b'a' + rng.below(26) as u8))
                    .collect();
                // anchor_at resolves the gap at a visible index (the public
                // anchoring contract), so a single-actor insert lands at
                // exactly the oracle position even across interleaved
                // tombstones.
                let anchor = text
                    .anchor_at(pos, AnchorAssociation::AfterConcurrent)
                    .unwrap();
                let id = op("00000000000000000000000000000001", sequence);
                sequence += 1;
                text.apply_insert_run(
                    id,
                    &TextInsertRun::new(text_id, anchor.left, anchor.right, &payload).unwrap(),
                    &ctx,
                )
                .unwrap();
                for (offset, scalar) in payload.chars().enumerate() {
                    oracle.insert(pos + offset, scalar);
                }
                log.push(format!("insert {payload:?} at {pos}"));
            } else {
                let start = rng.below(len);
                let end = start + 1 + rng.below(len - start);
                let intervals = text.delete_intervals_for_visible_range(start, end).unwrap();
                let id = op("00000000000000000000000000000001", sequence);
                sequence += 1;
                text.apply_delete_atoms(id, &TextDeleteAtoms { text_id, intervals }, &ctx)
                    .unwrap();
                oracle.drain(start..end);
                log.push(format!("delete {start}..{end}"));
            }
            let expected: String = oracle.iter().collect();
            if text.visible_text() != expected || text.scalar_len() != oracle.len() {
                panic!(
                    "seed {seed} diverged: model={:?} oracle={expected:?}\nlog:\n{}",
                    text.visible_text(),
                    log.join("\n")
                );
            }
        }
        // Run-compressed canonical round-trip after a random history.
        let decoded = RTextState::from_canonical_cbor(text.canonical_cbor().unwrap()).unwrap();
        assert_eq!(decoded, text, "seed {seed} round-trip state");
        assert_eq!(
            decoded.canonical_bytes().unwrap(),
            text.canonical_bytes().unwrap(),
            "seed {seed} round-trip bytes"
        );
    }
}

#[test]
fn randomized_concurrent_inserts_converge_across_orders() {
    // Concurrent inserts off a shared base, delivered in different orders,
    // must converge to identical canonical bytes and visible text. The oracle
    // is order-independence itself (every delivery order must agree).
    let text_id = TextId::default();
    let base = op("00000000000000000000000000000001", 1);
    for seed in 0..48u64 {
        let mut rng = OracleRng::new(seed ^ 0x00c0_ffee);
        let mut base_state = RTextState::new(text_id);
        base_state
            .apply_insert_run(
                base,
                &TextInsertRun::new(text_id, AtomRef::Start, AtomRef::End, "base").unwrap(),
                &NoCausalContext,
            )
            .unwrap();
        let base_len = base_state.scalar_len();
        let count = 2 + rng.below(4);
        let mut inserts = Vec::new();
        for index in 0..count {
            let pos = rng.below(base_len + 1);
            let anchor = base_state
                .anchor_at(pos, AnchorAssociation::AfterConcurrent)
                .unwrap();
            let actor_hex = format!("000000000000000000000000000000{:02x}", 0x10 + index);
            let id = op(&actor_hex, 1);
            let payload = format!("{}", char::from(b'A' + index as u8));
            inserts.push((id, anchor, payload));
        }
        let forward: Vec<usize> = (0..count).collect();
        let reverse: Vec<usize> = (0..count).rev().collect();
        let mut shuffled = forward.clone();
        for i in (1..shuffled.len()).rev() {
            shuffled.swap(i, rng.below(i + 1));
        }
        let mut converged: Option<(Vec<u8>, String)> = None;
        for order in [forward, reverse, shuffled] {
            let mut replica = RTextState::new(text_id);
            replica
                .apply_insert_run(
                    base,
                    &TextInsertRun::new(text_id, AtomRef::Start, AtomRef::End, "base").unwrap(),
                    &NoCausalContext,
                )
                .unwrap();
            for &index in &order {
                let (id, anchor, payload) = &inserts[index];
                replica
                    .apply_insert_run(
                        *id,
                        &TextInsertRun::new(text_id, anchor.left, anchor.right, payload).unwrap(),
                        &OnlyBaseHappensBefore(base),
                    )
                    .unwrap();
            }
            let bytes = replica.canonical_bytes().unwrap();
            let visible = replica.visible_text();
            match &converged {
                None => converged = Some((bytes, visible)),
                Some((expected_bytes, expected_visible)) => {
                    assert_eq!(&bytes, expected_bytes, "seed {seed} canonical divergence");
                    assert_eq!(&visible, expected_visible, "seed {seed} visible divergence");
                }
            }
        }
    }
}

/// Drives a model through a mixed trace (concurrent inserts, a Unicode
/// insert, a deletion, and a mark) exclusively via `TextState` trait
/// methods, proving the trait surface is sufficient for the edit path.
fn drive_through_text_state_trait<T: TextState>(text_id: TextId) -> T {
    let mut state = T::new(text_id);
    let base = op("00000000000000000000000000000001", 1);
    state
        .apply_insert_run(
            base,
            &TextInsertRun::new(text_id, AtomRef::Start, AtomRef::End, "milk").unwrap(),
            &NoCausalContext,
        )
        .unwrap();
    let at_end = state
        .anchor_at(state.scalar_len(), AnchorAssociation::AfterConcurrent)
        .unwrap();
    let a = op("0000000000000000000000000000000a", 1);
    let b = op("0000000000000000000000000000000b", 1);
    state
        .apply_insert_run(
            b,
            &TextInsertRun::new(text_id, at_end.left, at_end.right, " oranges").unwrap(),
            &OnlyBaseHappensBefore(base),
        )
        .unwrap();
    state
        .apply_insert_run(
            a,
            &TextInsertRun::new(text_id, at_end.left, at_end.right, " apples").unwrap(),
            &OnlyBaseHappensBefore(base),
        )
        .unwrap();
    let at_start = state
        .anchor_at(0, AnchorAssociation::AfterConcurrent)
        .unwrap();
    state
        .apply_insert_run(
            op("0000000000000000000000000000000d", 1),
            &TextInsertRun::new(text_id, at_start.left, at_start.right, "é😀汉").unwrap(),
            &ExistingAtomsHappenBefore,
        )
        .unwrap();
    state
        .apply_delete_atoms(
            op("0000000000000000000000000000000e", 1),
            &TextDeleteAtoms {
                text_id,
                intervals: vec![AtomInterval {
                    run_id: base,
                    start_scalar: 0,
                    scalar_count: 2,
                }],
            },
            &ExistingAtomsHappenBefore,
        )
        .unwrap();
    let mark_start = state
        .anchor_at(0, AnchorAssociation::AfterConcurrent)
        .unwrap();
    let mark_end = state
        .anchor_at(3, AnchorAssociation::BeforeConcurrent)
        .unwrap();
    state
        .apply_mark_span(
            op("0000000000000000000000000000000f", 1),
            TextMarkSpan {
                text_id,
                start: mark_start,
                end: mark_end,
                key: "core.bold".to_string(),
                value: MarkValue::Set(CanonicalValue::Bool(true)),
                boundary_mode: MarkBoundaryMode::Fixed,
                explicit_start_association: None,
                explicit_end_association: None,
            },
            &ExistingAtomsHappenBefore,
        )
        .unwrap();
    state
}

/// Observable surface of a model captured exclusively through `TextState`
/// trait methods: visible text/atoms, anchor round-trips for every gap and
/// association, and index conversions for every unit and scalar index.

#[derive(Debug, PartialEq)]
struct TraitSurface {
    visible_text: String,
    visible_atoms: Vec<AtomId>,
    anchors: Vec<Result<usize>>,
    conversions: Vec<Result<usize>>,
}

fn text_state_trait_surface<T: TextState>(state: &T) -> TraitSurface {
    let len = state.scalar_len();
    let mut anchors = Vec::new();
    for gap in 0..=len {
        for association in [
            AnchorAssociation::BeforeConcurrent,
            AnchorAssociation::AfterConcurrent,
        ] {
            anchors.push(
                state
                    .anchor_at(gap, association)
                    .and_then(|anchor| state.resolve_anchor(&anchor)),
            );
        }
    }
    let mut conversions = Vec::new();
    for unit in [
        IndexUnit::UnicodeScalar,
        IndexUnit::Utf8Byte,
        IndexUnit::Utf16CodeUnit,
    ] {
        for scalar_index in 0..=len {
            let round_trip = state
                .offset_from_scalar_index(unit, scalar_index)
                .and_then(|offset| state.scalar_index_from_offset(unit, offset));
            assert_eq!(round_trip, Ok(scalar_index), "index conversion round trip");
            conversions.push(state.offset_from_scalar_index(unit, scalar_index));
        }
    }
    TraitSurface {
        visible_text: state.visible_text(),
        visible_atoms: state.visible_atoms(),
        anchors,
        conversions,
    }
}

#[test]
fn text_state_trait_generic_surface_agrees_across_models() {
    let text_id = TextId::default();
    let production: RTextState = drive_through_text_state_trait(text_id);
    let reference: ReferenceTextState = drive_through_text_state_trait(text_id);
    let optimized: RunCompressedTextState = drive_through_text_state_trait(text_id);
    // Pin the expected document so trait delegation cannot silently change
    // behavior: "mi" of "milk" is deleted and "é😀汉" is prepended.
    assert_eq!(
        TextState::visible_text(&production),
        "é😀汉lk apples oranges"
    );
    assert_eq!(
        text_state_trait_surface(&production),
        text_state_trait_surface(&reference)
    );
    assert_eq!(
        text_state_trait_surface(&optimized),
        text_state_trait_surface(&reference)
    );
    assert_eq!(
        TextState::canonical_bytes(&production).unwrap(),
        TextState::canonical_bytes(&reference).unwrap()
    );
    assert_eq!(
        TextState::canonical_bytes(&optimized).unwrap(),
        TextState::canonical_bytes(&reference).unwrap()
    );
    // UTF-8/UTF-16 conversions through the trait see the multi-byte and
    // surrogate-pair scalars ("é" = 2/1, "😀" = 4/2, "汉" = 3/1).
    assert_eq!(
        TextState::offset_from_scalar_index(&production, IndexUnit::Utf8Byte, 3),
        Ok(9)
    );
    assert_eq!(
        TextState::offset_from_scalar_index(&production, IndexUnit::Utf16CodeUnit, 3),
        Ok(4)
    );
    assert_eq!(
        TextState::scalar_index_from_utf8_offset(&production, 9),
        Ok(3)
    );
    assert_eq!(
        TextState::scalar_index_from_utf16_offset(&production, 4),
        Ok(3)
    );
}

/// Round-trips a state through the canonical model using only the trait's
/// associated decode function, generically over the implementation.
fn round_trip_through_trait<T: TextState>(state: &T) -> T {
    T::from_canonical_cbor(state.canonical_cbor().unwrap()).unwrap()
}

#[test]
fn text_state_trait_generic_canonical_round_trip() {
    let text_id = TextId::default();
    let production: RTextState = drive_through_text_state_trait(text_id);
    let reference: ReferenceTextState = drive_through_text_state_trait(text_id);

    let production_decoded = round_trip_through_trait(&production);
    assert_eq!(production_decoded, production);
    assert_eq!(
        TextState::canonical_bytes(&production_decoded).unwrap(),
        TextState::canonical_bytes(&production).unwrap()
    );

    // The reference stores atoms and runs in application order, while the
    // decoded state rebuilds them in canonical run order, so structural
    // equality does not apply; the observable surface must round-trip.
    let reference_decoded = round_trip_through_trait(&reference);
    assert_eq!(
        text_state_trait_surface(&reference_decoded),
        text_state_trait_surface(&reference)
    );
    assert_eq!(
        TextState::canonical_bytes(&reference_decoded).unwrap(),
        TextState::canonical_bytes(&reference).unwrap()
    );

    // The optimized model round-trips structurally (its storage rebuilds
    // in canonical run order, matching the live BTreeMap order) and by
    // canonical bytes.
    let optimized: RunCompressedTextState = drive_through_text_state_trait(text_id);
    let optimized_decoded = round_trip_through_trait(&optimized);
    assert_eq!(
        text_state_trait_surface(&optimized_decoded),
        text_state_trait_surface(&optimized)
    );
    assert_eq!(
        TextState::canonical_bytes(&optimized_decoded).unwrap(),
        TextState::canonical_bytes(&optimized).unwrap()
    );

    // All models decode from the SAME canonical value into agreeing states.
    let cross: ReferenceTextState =
        ReferenceTextState::from_canonical_cbor(production.canonical_cbor().unwrap()).unwrap();
    assert_eq!(
        TextState::visible_text(&cross),
        TextState::visible_text(&production)
    );
    assert_eq!(
        TextState::canonical_bytes(&cross).unwrap(),
        TextState::canonical_bytes(&production).unwrap()
    );
    let cross_optimized: RunCompressedTextState =
        RunCompressedTextState::from_canonical_cbor(production.canonical_cbor().unwrap()).unwrap();
    assert_eq!(
        TextState::visible_text(&cross_optimized),
        TextState::visible_text(&production)
    );
    assert_eq!(
        TextState::canonical_bytes(&cross_optimized).unwrap(),
        TextState::canonical_bytes(&production).unwrap()
    );
}

/// RM4.7 T2 section 3 (ADR-0024 decision 1): the three physical models agree on inline atoms. The
/// same operations 32, 33, and 35, concurrent and sequential, give the same canonical bytes, the same
/// visible text, and the same decoded state in each model, and a canonical text written by one model
/// decodes in the others.
#[test]
fn inline_atoms_agree_across_the_three_models() {
    use collab_types::inline_catalog::InlineKind;
    use collab_types::TextInsertInline;

    let text_id = TextId::default();
    let mention = |reference: &str| {
        CanonicalValue::Map(vec![(
            CanonicalValue::Text("ref".into()),
            CanonicalValue::Text(reference.into()),
        )])
    };
    let base = op("00000000000000000000000000000001", 1);
    let a = op("0000000000000000000000000000000a", 1);
    let b = op("0000000000000000000000000000000b", 1);
    let c = op("0000000000000000000000000000000c", 1);
    let gap = {
        let mut text = RunCompressedTextState::new(text_id);
        text.apply_insert_run(
            base,
            &TextInsertRun::new(text_id, AtomRef::Start, AtomRef::End, "milk").unwrap(),
            &NoCausalContext,
        )
        .unwrap();
        text.anchor_at(2, AnchorAssociation::AfterConcurrent)
            .unwrap()
    };
    let inline = |kind, value| TextInsertInline {
        text_id,
        left_origin: gap.left,
        right_origin: gap.right,
        kind,
        value,
    };
    let operations = [
        (a, inline(InlineKind::Mention, mention("a"))),
        (b, inline(InlineKind::Mention, mention("b"))),
        (c, inline(InlineKind::Mention, mention("c"))),
    ];
    let delete = TextDeleteAtoms {
        text_id,
        intervals: vec![AtomInterval {
            run_id: b,
            start_scalar: 0,
            scalar_count: 1,
        }],
    };
    let after_base = OnlyBaseHappensBefore(base);
    let run = TextInsertRun::new(text_id, AtomRef::Start, AtomRef::End, "milk").unwrap();
    for order in [[0usize, 1, 2], [2, 1, 0], [1, 0, 2]] {
        let mut production = RunCompressedTextState::new(text_id);
        let mut rtext = RTextState::new(text_id);
        let mut reference = ReferenceTextState::new(text_id);
        production
            .apply_insert_run(base, &run, &NoCausalContext)
            .unwrap();
        rtext
            .apply_insert_run(base, &run, &NoCausalContext)
            .unwrap();
        reference
            .apply_insert_run(base, &run, &NoCausalContext)
            .unwrap();
        for index in order {
            let (id, insert) = &operations[index];
            production
                .apply_insert_inline(*id, insert, &after_base)
                .unwrap();
            rtext.apply_insert_inline(*id, insert, &after_base).unwrap();
            reference
                .apply_insert_inline(*id, insert, &after_base)
                .unwrap();
        }
        // An identical redelivery is a no-op in every model, and a differing payload is refused.
        let (id, insert) = &operations[0];
        production
            .apply_insert_inline(*id, insert, &after_base)
            .unwrap();
        rtext.apply_insert_inline(*id, insert, &after_base).unwrap();
        reference
            .apply_insert_inline(*id, insert, &after_base)
            .unwrap();
        let different = inline(InlineKind::Mention, mention("other"));
        assert!(production
            .apply_insert_inline(*id, &different, &after_base)
            .is_err());
        assert!(rtext
            .apply_insert_inline(*id, &different, &after_base)
            .is_err());
        assert!(reference
            .apply_insert_inline(*id, &different, &after_base)
            .is_err());
        // Deleting one atom keeps its entry in every model.
        let after_all = ExistingAtomsHappenBefore;
        production
            .apply_delete_atoms(
                op("0000000000000000000000000000000d", 1),
                &delete,
                &after_all,
            )
            .unwrap();
        rtext
            .apply_delete_atoms(
                op("0000000000000000000000000000000d", 1),
                &delete,
                &after_all,
            )
            .unwrap();
        reference
            .apply_delete_atoms(
                op("0000000000000000000000000000000d", 1),
                &delete,
                &after_all,
            )
            .unwrap();

        let bytes = production.canonical_bytes().unwrap();
        assert_eq!(rtext.canonical_bytes().unwrap(), bytes, "order {order:?}");
        assert_eq!(
            reference.canonical_bytes().unwrap(),
            bytes,
            "order {order:?}"
        );
        assert_eq!(production.visible_text(), rtext.visible_text());
        assert_eq!(production.visible_text(), reference.visible_text());
        assert_eq!(production.visible_text().matches('\u{FFFC}').count(), 2);

        // Each model decodes the canonical form of the others.
        let value = production.canonical_cbor().unwrap();
        let from_production = RunCompressedTextState::from_canonical_cbor(value.clone()).unwrap();
        assert_eq!(from_production, production);
        assert_eq!(
            RTextState::from_canonical_cbor(value.clone())
                .unwrap()
                .canonical_bytes()
                .unwrap(),
            bytes
        );
        assert_eq!(
            ReferenceTextState::from_canonical_cbor(value)
                .unwrap()
                .canonical_bytes()
                .unwrap(),
            bytes
        );
        assert_eq!(production.inline_atoms().len(), 3);
        assert_eq!(
            production
                .inline_atoms()
                .iter()
                .filter(|atom| atom.visible_scalar_index.is_none())
                .count(),
            1
        );
    }
}

#[test]
fn ascii_fast_path_and_unicode_runs_match_oracles_for_all_offset_conversions() {
    let text_id = TextId::from_hex("00000000000000000000000000000077").unwrap();
    let op_ascii = op("00000000000000000000000000000001", 1);
    let op_bmp = op("00000000000000000000000000000002", 1);
    let op_astral = op("00000000000000000000000000000003", 1);
    let op_mixed = op("00000000000000000000000000000004", 1);
    let op_del = op("00000000000000000000000000000005", 1);

    let mut production = RunCompressedTextState::new(text_id);
    let mut rtext = RTextState::new(text_id);
    let mut reference = ReferenceTextState::new(text_id);
    let after_all = ExistingAtomsHappenBefore;

    // 1) Pure ASCII run
    let run1 = TextInsertRun::new(text_id, AtomRef::Start, AtomRef::End, "hello world").unwrap();
    production
        .apply_insert_run(op_ascii, &run1, &NoCausalContext)
        .unwrap();
    rtext
        .apply_insert_run(op_ascii, &run1, &NoCausalContext)
        .unwrap();
    reference
        .apply_insert_run(op_ascii, &run1, &NoCausalContext)
        .unwrap();

    // 2) BMP accented + CJK run inserted in the middle of the ASCII run (splits ASCII segment!)
    let run2 = TextInsertRun::new(
        text_id,
        AtomRef::Atom(AtomId::new(op_ascii, 4)),
        AtomRef::Atom(AtomId::new(op_ascii, 5)),
        " café東京",
    )
    .unwrap();
    production
        .apply_insert_run(op_bmp, &run2, &after_all)
        .unwrap();
    rtext.apply_insert_run(op_bmp, &run2, &after_all).unwrap();
    reference
        .apply_insert_run(op_bmp, &run2, &after_all)
        .unwrap();

    // 3) 4-byte astral emoji + ZWJ sequence inserted at the end
    let run3 = TextInsertRun::new(
        text_id,
        AtomRef::Atom(AtomId::new(op_ascii, 10)),
        AtomRef::End,
        " 🚀👨\u{200d}👩\u{200d}👧\u{200d}👦!",
    )
    .unwrap();
    production
        .apply_insert_run(op_astral, &run3, &after_all)
        .unwrap();
    rtext
        .apply_insert_run(op_astral, &run3, &after_all)
        .unwrap();
    reference
        .apply_insert_run(op_astral, &run3, &after_all)
        .unwrap();

    // 4) Mixed ASCII/BMP/astral run inserted at the beginning
    let run4 = TextInsertRun::new(
        text_id,
        AtomRef::Start,
        AtomRef::Atom(AtomId::new(op_ascii, 0)),
        "[é😀A]",
    )
    .unwrap();
    production
        .apply_insert_run(op_mixed, &run4, &after_all)
        .unwrap();
    rtext.apply_insert_run(op_mixed, &run4, &after_all).unwrap();
    reference
        .apply_insert_run(op_mixed, &run4, &after_all)
        .unwrap();

    // 5) Delete spans crossing both ASCII and Unicode runs to exercise split & tombstoned segments
    let del = TextDeleteAtoms {
        text_id,
        intervals: vec![
            AtomInterval {
                run_id: op_ascii,
                start_scalar: 2,
                scalar_count: 2,
            },
            AtomInterval {
                run_id: op_bmp,
                start_scalar: 2,
                scalar_count: 2,
            },
            AtomInterval {
                run_id: op_astral,
                start_scalar: 1,
                scalar_count: 1,
            },
        ],
    };
    production
        .apply_delete_atoms(op_del, &del, &after_all)
        .unwrap();
    rtext.apply_delete_atoms(op_del, &del, &after_all).unwrap();
    reference
        .apply_delete_atoms(op_del, &del, &after_all)
        .unwrap();

    // Verify canonical bytes & round-trip decode parity across all three models
    let canonical_bytes = production.canonical_bytes().unwrap();
    assert_eq!(rtext.canonical_bytes().unwrap(), canonical_bytes);
    assert_eq!(reference.canonical_bytes().unwrap(), canonical_bytes);
    let round_tripped =
        RunCompressedTextState::from_canonical_cbor(production.canonical_cbor().unwrap()).unwrap();
    assert_eq!(round_tripped, production);
    assert_eq!(round_tripped.visible_text(), production.visible_text());
    assert_eq!(production.visible_text(), rtext.visible_text());
    assert_eq!(production.visible_text(), reference.visible_text());

    // Exhaustively check every scalar, UTF-8 byte, and UTF-16 code-unit offset (including
    // every invalid mid-scalar, mid-surrogate, and out-of-bounds offset) against both oracles.
    let visible = production.visible_text();
    let scalar_len = production.scalar_len();
    assert_eq!(scalar_len, rtext.scalar_len());
    assert_eq!(scalar_len, reference.scalar_len());

    for s in 0..=scalar_len + 2 {
        for unit in [
            IndexUnit::UnicodeScalar,
            IndexUnit::Utf8Byte,
            IndexUnit::Utf16CodeUnit,
        ] {
            let p = production.offset_from_scalar_index(unit, s);
            let rt = rtext.offset_from_scalar_index(unit, s);
            let rf = reference.offset_from_scalar_index(unit, s);
            let rd = round_tripped.offset_from_scalar_index(unit, s);
            assert_eq!(p, rt, "offset_from_scalar_index({unit:?}, {s}) vs RText");
            assert_eq!(
                p, rf,
                "offset_from_scalar_index({unit:?}, {s}) vs Reference"
            );
            assert_eq!(p, rd, "offset_from_scalar_index({unit:?}, {s}) vs decoded");
        }
    }

    for byte_off in 0..=visible.len() + 2 {
        let p = production.scalar_index_from_utf8_offset(byte_off);
        let rt = rtext.scalar_index_from_utf8_offset(byte_off);
        let rf = reference.scalar_index_from_utf8_offset(byte_off);
        let rd = round_tripped.scalar_index_from_utf8_offset(byte_off);
        assert_eq!(p, rt, "utf8 offset {byte_off} vs RText");
        assert_eq!(p, rf, "utf8 offset {byte_off} vs Reference");
        assert_eq!(p, rd, "utf8 offset {byte_off} vs decoded");
    }

    let total_utf16 = visible.encode_utf16().count();
    for u16_off in 0..=total_utf16 + 2 {
        let p = production.scalar_index_from_utf16_offset(u16_off);
        let rt = rtext.scalar_index_from_utf16_offset(u16_off);
        let rf = reference.scalar_index_from_utf16_offset(u16_off);
        let rd = round_tripped.scalar_index_from_utf16_offset(u16_off);
        assert_eq!(p, rt, "utf16 offset {u16_off} vs RText");
        assert_eq!(p, rf, "utf16 offset {u16_off} vs Reference");
        assert_eq!(p, rd, "utf16 offset {u16_off} vs decoded");
    }
}
