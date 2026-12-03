//! HEAD outcome pins for the identifier decoders of collab-text (RM4.2 task 1).
//!
//! `HEAD_TL_OUTCOMES` was captured from HEAD ea5f80a by running the HEAD TL
//! decoders over the shared corpus in `collab-types/tests/identifier_head_corpus.inc`.
//! Each row pins the error class and the message, so a shared-codec change that
//! alters either at this site fails `text_identifier_decoders_match_head_outcomes`.

use super::*;
use collab_codec::CborValue;

include!("../../collab-types/tests/identifier_head_corpus.inc");

/// Outcomes captured from HEAD (ea5f80a) by the TL decoders for every corpus case.
const HEAD_TL_OUTCOMES: &[(&str, &str, &str)] = &[
    (
        "op",
        "int",
        r#"Err(Codec("invalid CBOR shape: operation-id"))"#,
    ),
    (
        "atomid",
        "int",
        r#"Err(Codec("invalid CBOR shape: atom-id"))"#,
    ),
    (
        "atomref",
        "int",
        r#"Err(Codec("invalid CBOR shape: atom-ref"))"#,
    ),
    (
        "anchor",
        "int",
        r#"Err(Codec("invalid CBOR shape: text-anchor"))"#,
    ),
    ("assoc", "int", r#"Ok(AfterConcurrent)"#),
    (
        "op",
        "int-zero",
        r#"Err(Codec("invalid CBOR shape: operation-id"))"#,
    ),
    (
        "atomid",
        "int-zero",
        r#"Err(Codec("invalid CBOR shape: atom-id"))"#,
    ),
    (
        "atomref",
        "int-zero",
        r#"Err(Codec("invalid CBOR shape: atom-ref"))"#,
    ),
    (
        "anchor",
        "int-zero",
        r#"Err(Codec("invalid CBOR shape: text-anchor"))"#,
    ),
    ("assoc", "int-zero", r#"Ok(BeforeConcurrent)"#),
    (
        "op",
        "int-two",
        r#"Err(Codec("invalid CBOR shape: operation-id"))"#,
    ),
    (
        "atomid",
        "int-two",
        r#"Err(Codec("invalid CBOR shape: atom-id"))"#,
    ),
    (
        "atomref",
        "int-two",
        r#"Err(Codec("invalid CBOR shape: atom-ref"))"#,
    ),
    (
        "anchor",
        "int-two",
        r#"Err(Codec("invalid CBOR shape: text-anchor"))"#,
    ),
    (
        "assoc",
        "int-two",
        r#"Err(Structural("invalid anchor association"))"#,
    ),
    (
        "op",
        "int-negative",
        r#"Err(Codec("invalid CBOR shape: operation-id"))"#,
    ),
    (
        "atomid",
        "int-negative",
        r#"Err(Codec("invalid CBOR shape: atom-id"))"#,
    ),
    (
        "atomref",
        "int-negative",
        r#"Err(Codec("invalid CBOR shape: atom-ref"))"#,
    ),
    (
        "anchor",
        "int-negative",
        r#"Err(Codec("invalid CBOR shape: text-anchor"))"#,
    ),
    (
        "assoc",
        "int-negative",
        r#"Err(Codec("invalid CBOR shape: anchor-association"))"#,
    ),
    (
        "op",
        "int-u64-max",
        r#"Err(Codec("invalid CBOR shape: operation-id"))"#,
    ),
    (
        "atomid",
        "int-u64-max",
        r#"Err(Codec("invalid CBOR shape: atom-id"))"#,
    ),
    (
        "atomref",
        "int-u64-max",
        r#"Err(Codec("invalid CBOR shape: atom-ref"))"#,
    ),
    (
        "anchor",
        "int-u64-max",
        r#"Err(Codec("invalid CBOR shape: text-anchor"))"#,
    ),
    (
        "assoc",
        "int-u64-max",
        r#"Err(Structural("invalid anchor association"))"#,
    ),
    (
        "op",
        "text",
        r#"Err(Codec("invalid CBOR shape: operation-id"))"#,
    ),
    (
        "atomid",
        "text",
        r#"Err(Codec("invalid CBOR shape: atom-id"))"#,
    ),
    (
        "atomref",
        "text",
        r#"Err(Codec("invalid CBOR shape: atom-ref"))"#,
    ),
    (
        "anchor",
        "text",
        r#"Err(Codec("invalid CBOR shape: text-anchor"))"#,
    ),
    (
        "assoc",
        "text",
        r#"Err(Codec("invalid CBOR shape: anchor-association"))"#,
    ),
    (
        "op",
        "empty",
        r#"Err(Codec("invalid CBOR shape: operation-id"))"#,
    ),
    (
        "atomid",
        "empty",
        r#"Err(Codec("invalid CBOR shape: atom-id"))"#,
    ),
    (
        "atomref",
        "empty",
        r#"Err(Codec("invalid CBOR shape: atom-ref"))"#,
    ),
    (
        "anchor",
        "empty",
        r#"Err(Codec("invalid CBOR shape: text-anchor"))"#,
    ),
    (
        "assoc",
        "empty",
        r#"Err(Codec("invalid CBOR shape: anchor-association"))"#,
    ),
    (
        "op",
        "ref-start",
        r#"Err(Codec("invalid CBOR shape: operation-id"))"#,
    ),
    (
        "atomid",
        "ref-start",
        r#"Err(Codec("invalid CBOR shape: atom-id"))"#,
    ),
    ("atomref", "ref-start", r#"Ok(Start)"#),
    (
        "anchor",
        "ref-start",
        r#"Err(Codec("invalid CBOR shape: text-anchor"))"#,
    ),
    (
        "assoc",
        "ref-start",
        r#"Err(Codec("invalid CBOR shape: anchor-association"))"#,
    ),
    (
        "op",
        "ref-end",
        r#"Err(Codec("invalid CBOR shape: operation-id"))"#,
    ),
    (
        "atomid",
        "ref-end",
        r#"Err(Codec("invalid CBOR shape: atom-id"))"#,
    ),
    ("atomref", "ref-end", r#"Ok(End)"#),
    (
        "anchor",
        "ref-end",
        r#"Err(Codec("invalid CBOR shape: text-anchor"))"#,
    ),
    (
        "assoc",
        "ref-end",
        r#"Err(Codec("invalid CBOR shape: anchor-association"))"#,
    ),
    (
        "op",
        "ref-start-extra",
        r#"Err(Codec("invalid CBOR shape: operation-id"))"#,
    ),
    (
        "atomid",
        "ref-start-extra",
        r#"Err(Codec("invalid CBOR shape: operation-id"))"#,
    ),
    (
        "atomref",
        "ref-start-extra",
        r#"Err(Structural("invalid atom ref"))"#,
    ),
    (
        "anchor",
        "ref-start-extra",
        r#"Err(Codec("invalid CBOR shape: text-anchor"))"#,
    ),
    (
        "assoc",
        "ref-start-extra",
        r#"Err(Codec("invalid CBOR shape: anchor-association"))"#,
    ),
    (
        "op",
        "ref-tag2-only",
        r#"Err(Codec("invalid CBOR shape: operation-id"))"#,
    ),
    (
        "atomid",
        "ref-tag2-only",
        r#"Err(Codec("invalid CBOR shape: atom-id"))"#,
    ),
    (
        "atomref",
        "ref-tag2-only",
        r#"Err(Structural("invalid atom ref"))"#,
    ),
    (
        "anchor",
        "ref-tag2-only",
        r#"Err(Codec("invalid CBOR shape: text-anchor"))"#,
    ),
    (
        "assoc",
        "ref-tag2-only",
        r#"Err(Codec("invalid CBOR shape: anchor-association"))"#,
    ),
    (
        "op",
        "ref-tag2-valid",
        r#"Err(Codec("invalid CBOR shape: operation-id"))"#,
    ),
    (
        "atomid",
        "ref-tag2-valid",
        r#"Err(Codec("invalid CBOR shape: operation-id"))"#,
    ),
    (
        "atomref",
        "ref-tag2-valid",
        r#"Ok(Atom(AtomId { run_id: OperationId { actor_id: ActorId(11111111111111111111111111111111), actor_sequence: 3, operation_index: 1 }, scalar_offset: 4 }))"#,
    ),
    (
        "anchor",
        "ref-tag2-valid",
        r#"Err(Codec("invalid CBOR shape: text-anchor"))"#,
    ),
    (
        "assoc",
        "ref-tag2-valid",
        r#"Err(Codec("invalid CBOR shape: anchor-association"))"#,
    ),
    (
        "op",
        "ref-tag2-three",
        r#"Err(Codec("invalid CBOR shape: operation-actor"))"#,
    ),
    (
        "atomid",
        "ref-tag2-three",
        r#"Err(Codec("invalid CBOR shape: atom-id"))"#,
    ),
    (
        "atomref",
        "ref-tag2-three",
        r#"Err(Codec("invalid CBOR shape: atom-ref"))"#,
    ),
    (
        "anchor",
        "ref-tag2-three",
        r#"Err(Codec("invalid CBOR shape: text-anchor"))"#,
    ),
    (
        "assoc",
        "ref-tag2-three",
        r#"Err(Codec("invalid CBOR shape: anchor-association"))"#,
    ),
    (
        "op",
        "ref-tag2-four",
        r#"Err(Codec("invalid CBOR shape: operation-id"))"#,
    ),
    (
        "atomid",
        "ref-tag2-four",
        r#"Err(Codec("invalid CBOR shape: atom-id"))"#,
    ),
    (
        "atomref",
        "ref-tag2-four",
        r#"Err(Codec("invalid CBOR shape: atom-ref"))"#,
    ),
    (
        "anchor",
        "ref-tag2-four",
        r#"Err(Codec("invalid CBOR shape: anchor-text-id"))"#,
    ),
    (
        "assoc",
        "ref-tag2-four",
        r#"Err(Codec("invalid CBOR shape: anchor-association"))"#,
    ),
    (
        "op",
        "ref-unknown-tag",
        r#"Err(Codec("invalid CBOR shape: operation-id"))"#,
    ),
    (
        "atomid",
        "ref-unknown-tag",
        r#"Err(Codec("invalid CBOR shape: atom-id"))"#,
    ),
    (
        "atomref",
        "ref-unknown-tag",
        r#"Err(Structural("invalid atom ref"))"#,
    ),
    (
        "anchor",
        "ref-unknown-tag",
        r#"Err(Codec("invalid CBOR shape: text-anchor"))"#,
    ),
    (
        "assoc",
        "ref-unknown-tag",
        r#"Err(Codec("invalid CBOR shape: anchor-association"))"#,
    ),
    (
        "op",
        "ref-text-tag",
        r#"Err(Codec("invalid CBOR shape: operation-id"))"#,
    ),
    (
        "atomid",
        "ref-text-tag",
        r#"Err(Codec("invalid CBOR shape: atom-id"))"#,
    ),
    (
        "atomref",
        "ref-text-tag",
        r#"Err(Codec("invalid CBOR shape: atom-ref-tag"))"#,
    ),
    (
        "anchor",
        "ref-text-tag",
        r#"Err(Codec("invalid CBOR shape: text-anchor"))"#,
    ),
    (
        "assoc",
        "ref-text-tag",
        r#"Err(Codec("invalid CBOR shape: anchor-association"))"#,
    ),
    (
        "op",
        "ref-tag2-atom-int",
        r#"Err(Codec("invalid CBOR shape: operation-id"))"#,
    ),
    (
        "atomid",
        "ref-tag2-atom-int",
        r#"Err(Codec("invalid CBOR shape: operation-id"))"#,
    ),
    (
        "atomref",
        "ref-tag2-atom-int",
        r#"Err(Codec("invalid CBOR shape: atom-id"))"#,
    ),
    (
        "anchor",
        "ref-tag2-atom-int",
        r#"Err(Codec("invalid CBOR shape: text-anchor"))"#,
    ),
    (
        "assoc",
        "ref-tag2-atom-int",
        r#"Err(Codec("invalid CBOR shape: anchor-association"))"#,
    ),
    (
        "op",
        "ref-tag2-atom-offset-overflow",
        r#"Err(Codec("invalid CBOR shape: operation-id"))"#,
    ),
    (
        "atomid",
        "ref-tag2-atom-offset-overflow",
        r#"Err(Codec("invalid CBOR shape: operation-id"))"#,
    ),
    (
        "atomref",
        "ref-tag2-atom-offset-overflow",
        r#"Err(InvalidRange)"#,
    ),
    (
        "anchor",
        "ref-tag2-atom-offset-overflow",
        r#"Err(Codec("invalid CBOR shape: text-anchor"))"#,
    ),
    (
        "assoc",
        "ref-tag2-atom-offset-overflow",
        r#"Err(Codec("invalid CBOR shape: anchor-association"))"#,
    ),
    (
        "op",
        "ref-tag2-atom-max",
        r#"Err(Codec("invalid CBOR shape: operation-id"))"#,
    ),
    (
        "atomid",
        "ref-tag2-atom-max",
        r#"Err(Codec("invalid CBOR shape: operation-id"))"#,
    ),
    (
        "atomref",
        "ref-tag2-atom-max",
        r#"Ok(Atom(AtomId { run_id: OperationId { actor_id: ActorId(11111111111111111111111111111111), actor_sequence: 3, operation_index: 1 }, scalar_offset: 4294967295 }))"#,
    ),
    (
        "anchor",
        "ref-tag2-atom-max",
        r#"Err(Codec("invalid CBOR shape: text-anchor"))"#,
    ),
    (
        "assoc",
        "ref-tag2-atom-max",
        r#"Err(Codec("invalid CBOR shape: anchor-association"))"#,
    ),
    (
        "op",
        "ref-tag2-atom-both-bad",
        r#"Err(Codec("invalid CBOR shape: operation-id"))"#,
    ),
    (
        "atomid",
        "ref-tag2-atom-both-bad",
        r#"Err(Codec("invalid CBOR shape: operation-id"))"#,
    ),
    (
        "atomref",
        "ref-tag2-atom-both-bad",
        r#"Err(InvalidIdLength { expected: 16, actual: 15 })"#,
    ),
    (
        "anchor",
        "ref-tag2-atom-both-bad",
        r#"Err(Codec("invalid CBOR shape: text-anchor"))"#,
    ),
    (
        "assoc",
        "ref-tag2-atom-both-bad",
        r#"Err(Codec("invalid CBOR shape: anchor-association"))"#,
    ),
    (
        "op",
        "ref-tag2-atom-run-bad-len",
        r#"Err(Codec("invalid CBOR shape: operation-id"))"#,
    ),
    (
        "atomid",
        "ref-tag2-atom-run-bad-len",
        r#"Err(Codec("invalid CBOR shape: operation-id"))"#,
    ),
    (
        "atomref",
        "ref-tag2-atom-run-bad-len",
        r#"Err(Codec("invalid CBOR shape: atom-id"))"#,
    ),
    (
        "anchor",
        "ref-tag2-atom-run-bad-len",
        r#"Err(Codec("invalid CBOR shape: text-anchor"))"#,
    ),
    (
        "assoc",
        "ref-tag2-atom-run-bad-len",
        r#"Err(Codec("invalid CBOR shape: anchor-association"))"#,
    ),
    (
        "op",
        "atom-valid",
        r#"Err(Codec("invalid CBOR shape: operation-id"))"#,
    ),
    (
        "atomid",
        "atom-valid",
        r#"Ok(AtomId { run_id: OperationId { actor_id: ActorId(11111111111111111111111111111111), actor_sequence: 3, operation_index: 1 }, scalar_offset: 4 })"#,
    ),
    (
        "atomref",
        "atom-valid",
        r#"Err(Codec("invalid CBOR shape: atom-ref-tag"))"#,
    ),
    (
        "anchor",
        "atom-valid",
        r#"Err(Codec("invalid CBOR shape: text-anchor"))"#,
    ),
    (
        "assoc",
        "atom-valid",
        r#"Err(Codec("invalid CBOR shape: anchor-association"))"#,
    ),
    (
        "op",
        "atom-scalar-max",
        r#"Err(Codec("invalid CBOR shape: operation-id"))"#,
    ),
    (
        "atomid",
        "atom-scalar-max",
        r#"Ok(AtomId { run_id: OperationId { actor_id: ActorId(11111111111111111111111111111111), actor_sequence: 3, operation_index: 1 }, scalar_offset: 4294967295 })"#,
    ),
    (
        "atomref",
        "atom-scalar-max",
        r#"Err(Codec("invalid CBOR shape: atom-ref-tag"))"#,
    ),
    (
        "anchor",
        "atom-scalar-max",
        r#"Err(Codec("invalid CBOR shape: text-anchor"))"#,
    ),
    (
        "assoc",
        "atom-scalar-max",
        r#"Err(Codec("invalid CBOR shape: anchor-association"))"#,
    ),
    (
        "op",
        "atom-empty",
        r#"Err(Codec("invalid CBOR shape: operation-id"))"#,
    ),
    (
        "atomid",
        "atom-empty",
        r#"Err(Codec("invalid CBOR shape: atom-id"))"#,
    ),
    (
        "atomref",
        "atom-empty",
        r#"Err(Codec("invalid CBOR shape: atom-ref"))"#,
    ),
    (
        "anchor",
        "atom-empty",
        r#"Err(Codec("invalid CBOR shape: text-anchor"))"#,
    ),
    (
        "assoc",
        "atom-empty",
        r#"Err(Codec("invalid CBOR shape: anchor-association"))"#,
    ),
    (
        "op",
        "atom-one",
        r#"Err(Codec("invalid CBOR shape: operation-id"))"#,
    ),
    (
        "atomid",
        "atom-one",
        r#"Err(Codec("invalid CBOR shape: atom-id"))"#,
    ),
    (
        "atomref",
        "atom-one",
        r#"Err(Codec("invalid CBOR shape: atom-ref-tag"))"#,
    ),
    (
        "anchor",
        "atom-one",
        r#"Err(Codec("invalid CBOR shape: text-anchor"))"#,
    ),
    (
        "assoc",
        "atom-one",
        r#"Err(Codec("invalid CBOR shape: anchor-association"))"#,
    ),
    (
        "op",
        "atom-three",
        r#"Err(Codec("invalid CBOR shape: operation-actor"))"#,
    ),
    (
        "atomid",
        "atom-three",
        r#"Err(Codec("invalid CBOR shape: atom-id"))"#,
    ),
    (
        "atomref",
        "atom-three",
        r#"Err(Codec("invalid CBOR shape: atom-ref"))"#,
    ),
    (
        "anchor",
        "atom-three",
        r#"Err(Codec("invalid CBOR shape: text-anchor"))"#,
    ),
    (
        "assoc",
        "atom-three",
        r#"Err(Codec("invalid CBOR shape: anchor-association"))"#,
    ),
    (
        "op",
        "atom-scalar-overflow",
        r#"Err(Codec("invalid CBOR shape: operation-id"))"#,
    ),
    ("atomid", "atom-scalar-overflow", r#"Err(InvalidRange)"#),
    (
        "atomref",
        "atom-scalar-overflow",
        r#"Err(Codec("invalid CBOR shape: atom-ref-tag"))"#,
    ),
    (
        "anchor",
        "atom-scalar-overflow",
        r#"Err(Codec("invalid CBOR shape: text-anchor"))"#,
    ),
    (
        "assoc",
        "atom-scalar-overflow",
        r#"Err(Codec("invalid CBOR shape: anchor-association"))"#,
    ),
    (
        "op",
        "atom-scalar-negative",
        r#"Err(Codec("invalid CBOR shape: operation-id"))"#,
    ),
    (
        "atomid",
        "atom-scalar-negative",
        r#"Err(Codec("invalid CBOR shape: atom-scalar-offset"))"#,
    ),
    (
        "atomref",
        "atom-scalar-negative",
        r#"Err(Codec("invalid CBOR shape: atom-ref-tag"))"#,
    ),
    (
        "anchor",
        "atom-scalar-negative",
        r#"Err(Codec("invalid CBOR shape: text-anchor"))"#,
    ),
    (
        "assoc",
        "atom-scalar-negative",
        r#"Err(Codec("invalid CBOR shape: anchor-association"))"#,
    ),
    (
        "op",
        "atom-run-int",
        r#"Err(Codec("invalid CBOR shape: operation-id"))"#,
    ),
    (
        "atomid",
        "atom-run-int",
        r#"Err(Codec("invalid CBOR shape: operation-id"))"#,
    ),
    (
        "atomref",
        "atom-run-int",
        r#"Err(Structural("invalid atom ref"))"#,
    ),
    (
        "anchor",
        "atom-run-int",
        r#"Err(Codec("invalid CBOR shape: text-anchor"))"#,
    ),
    (
        "assoc",
        "atom-run-int",
        r#"Err(Codec("invalid CBOR shape: anchor-association"))"#,
    ),
    (
        "op",
        "atom-run-short-actor",
        r#"Err(Codec("invalid CBOR shape: operation-id"))"#,
    ),
    (
        "atomid",
        "atom-run-short-actor",
        r#"Err(InvalidIdLength { expected: 16, actual: 15 })"#,
    ),
    (
        "atomref",
        "atom-run-short-actor",
        r#"Err(Codec("invalid CBOR shape: atom-ref-tag"))"#,
    ),
    (
        "anchor",
        "atom-run-short-actor",
        r#"Err(Codec("invalid CBOR shape: text-anchor"))"#,
    ),
    (
        "assoc",
        "atom-run-short-actor",
        r#"Err(Codec("invalid CBOR shape: anchor-association"))"#,
    ),
    (
        "op",
        "atom-both-bad",
        r#"Err(Codec("invalid CBOR shape: operation-id"))"#,
    ),
    (
        "atomid",
        "atom-both-bad",
        r#"Err(InvalidIdLength { expected: 16, actual: 15 })"#,
    ),
    (
        "atomref",
        "atom-both-bad",
        r#"Err(Codec("invalid CBOR shape: atom-ref-tag"))"#,
    ),
    (
        "anchor",
        "atom-both-bad",
        r#"Err(Codec("invalid CBOR shape: text-anchor"))"#,
    ),
    (
        "assoc",
        "atom-both-bad",
        r#"Err(Codec("invalid CBOR shape: anchor-association"))"#,
    ),
    (
        "op",
        "op-valid",
        r#"Ok(OperationId { actor_id: ActorId(11111111111111111111111111111111), actor_sequence: 3, operation_index: 1 })"#,
    ),
    (
        "atomid",
        "op-valid",
        r#"Err(Codec("invalid CBOR shape: atom-id"))"#,
    ),
    (
        "atomref",
        "op-valid",
        r#"Err(Codec("invalid CBOR shape: atom-ref"))"#,
    ),
    (
        "anchor",
        "op-valid",
        r#"Err(Codec("invalid CBOR shape: text-anchor"))"#,
    ),
    (
        "assoc",
        "op-valid",
        r#"Err(Codec("invalid CBOR shape: anchor-association"))"#,
    ),
    (
        "op",
        "op-empty",
        r#"Err(Codec("invalid CBOR shape: operation-id"))"#,
    ),
    (
        "atomid",
        "op-empty",
        r#"Err(Codec("invalid CBOR shape: atom-id"))"#,
    ),
    (
        "atomref",
        "op-empty",
        r#"Err(Codec("invalid CBOR shape: atom-ref"))"#,
    ),
    (
        "anchor",
        "op-empty",
        r#"Err(Codec("invalid CBOR shape: text-anchor"))"#,
    ),
    (
        "assoc",
        "op-empty",
        r#"Err(Codec("invalid CBOR shape: anchor-association"))"#,
    ),
    (
        "op",
        "op-two",
        r#"Err(Codec("invalid CBOR shape: operation-id"))"#,
    ),
    (
        "atomid",
        "op-two",
        r#"Err(Codec("invalid CBOR shape: operation-id"))"#,
    ),
    (
        "atomref",
        "op-two",
        r#"Err(Codec("invalid CBOR shape: atom-ref-tag"))"#,
    ),
    (
        "anchor",
        "op-two",
        r#"Err(Codec("invalid CBOR shape: text-anchor"))"#,
    ),
    (
        "assoc",
        "op-two",
        r#"Err(Codec("invalid CBOR shape: anchor-association"))"#,
    ),
    (
        "op",
        "op-four",
        r#"Err(Codec("invalid CBOR shape: operation-id"))"#,
    ),
    (
        "atomid",
        "op-four",
        r#"Err(Codec("invalid CBOR shape: atom-id"))"#,
    ),
    (
        "atomref",
        "op-four",
        r#"Err(Codec("invalid CBOR shape: atom-ref"))"#,
    ),
    (
        "anchor",
        "op-four",
        r#"Err(Codec("invalid CBOR shape: atom-ref"))"#,
    ),
    (
        "assoc",
        "op-four",
        r#"Err(Codec("invalid CBOR shape: anchor-association"))"#,
    ),
    ("op", "op-seq-zero", r#"Err(InvalidActorSequence)"#),
    (
        "atomid",
        "op-seq-zero",
        r#"Err(Codec("invalid CBOR shape: atom-id"))"#,
    ),
    (
        "atomref",
        "op-seq-zero",
        r#"Err(Codec("invalid CBOR shape: atom-ref"))"#,
    ),
    (
        "anchor",
        "op-seq-zero",
        r#"Err(Codec("invalid CBOR shape: text-anchor"))"#,
    ),
    (
        "assoc",
        "op-seq-zero",
        r#"Err(Codec("invalid CBOR shape: anchor-association"))"#,
    ),
    ("op", "op-index-overflow", r#"Err(InvalidOperationIndex)"#),
    (
        "atomid",
        "op-index-overflow",
        r#"Err(Codec("invalid CBOR shape: atom-id"))"#,
    ),
    (
        "atomref",
        "op-index-overflow",
        r#"Err(Codec("invalid CBOR shape: atom-ref"))"#,
    ),
    (
        "anchor",
        "op-index-overflow",
        r#"Err(Codec("invalid CBOR shape: text-anchor"))"#,
    ),
    (
        "assoc",
        "op-index-overflow",
        r#"Err(Codec("invalid CBOR shape: anchor-association"))"#,
    ),
    (
        "op",
        "op-actor-15",
        r#"Err(InvalidIdLength { expected: 16, actual: 15 })"#,
    ),
    (
        "atomid",
        "op-actor-15",
        r#"Err(Codec("invalid CBOR shape: atom-id"))"#,
    ),
    (
        "atomref",
        "op-actor-15",
        r#"Err(Codec("invalid CBOR shape: atom-ref"))"#,
    ),
    (
        "anchor",
        "op-actor-15",
        r#"Err(Codec("invalid CBOR shape: text-anchor"))"#,
    ),
    (
        "assoc",
        "op-actor-15",
        r#"Err(Codec("invalid CBOR shape: anchor-association"))"#,
    ),
    (
        "op",
        "op-actor-int",
        r#"Err(Codec("invalid CBOR shape: operation-actor"))"#,
    ),
    (
        "atomid",
        "op-actor-int",
        r#"Err(Codec("invalid CBOR shape: atom-id"))"#,
    ),
    (
        "atomref",
        "op-actor-int",
        r#"Err(Codec("invalid CBOR shape: atom-ref"))"#,
    ),
    (
        "anchor",
        "op-actor-int",
        r#"Err(Codec("invalid CBOR shape: text-anchor"))"#,
    ),
    (
        "assoc",
        "op-actor-int",
        r#"Err(Codec("invalid CBOR shape: anchor-association"))"#,
    ),
    (
        "op",
        "op-seq-text",
        r#"Err(Codec("invalid CBOR shape: operation-sequence"))"#,
    ),
    (
        "atomid",
        "op-seq-text",
        r#"Err(Codec("invalid CBOR shape: atom-id"))"#,
    ),
    (
        "atomref",
        "op-seq-text",
        r#"Err(Codec("invalid CBOR shape: atom-ref"))"#,
    ),
    (
        "anchor",
        "op-seq-text",
        r#"Err(Codec("invalid CBOR shape: text-anchor"))"#,
    ),
    (
        "assoc",
        "op-seq-text",
        r#"Err(Codec("invalid CBOR shape: anchor-association"))"#,
    ),
    (
        "op",
        "op-seq-negative",
        r#"Err(Codec("invalid CBOR shape: operation-sequence"))"#,
    ),
    (
        "atomid",
        "op-seq-negative",
        r#"Err(Codec("invalid CBOR shape: atom-id"))"#,
    ),
    (
        "atomref",
        "op-seq-negative",
        r#"Err(Codec("invalid CBOR shape: atom-ref"))"#,
    ),
    (
        "anchor",
        "op-seq-negative",
        r#"Err(Codec("invalid CBOR shape: text-anchor"))"#,
    ),
    (
        "assoc",
        "op-seq-negative",
        r#"Err(Codec("invalid CBOR shape: anchor-association"))"#,
    ),
    (
        "op",
        "op-seq-max",
        r#"Ok(OperationId { actor_id: ActorId(11111111111111111111111111111111), actor_sequence: 18446744073709551615, operation_index: 4294967295 })"#,
    ),
    (
        "atomid",
        "op-seq-max",
        r#"Err(Codec("invalid CBOR shape: atom-id"))"#,
    ),
    (
        "atomref",
        "op-seq-max",
        r#"Err(Codec("invalid CBOR shape: atom-ref"))"#,
    ),
    (
        "anchor",
        "op-seq-max",
        r#"Err(Codec("invalid CBOR shape: text-anchor"))"#,
    ),
    (
        "assoc",
        "op-seq-max",
        r#"Err(Codec("invalid CBOR shape: anchor-association"))"#,
    ),
    (
        "op",
        "block-start",
        r#"Err(Codec("invalid CBOR shape: operation-id"))"#,
    ),
    (
        "atomid",
        "block-start",
        r#"Err(Codec("invalid CBOR shape: atom-id"))"#,
    ),
    ("atomref", "block-start", r#"Ok(Start)"#),
    (
        "anchor",
        "block-start",
        r#"Err(Codec("invalid CBOR shape: text-anchor"))"#,
    ),
    (
        "assoc",
        "block-start",
        r#"Err(Codec("invalid CBOR shape: anchor-association"))"#,
    ),
    (
        "op",
        "block-end",
        r#"Err(Codec("invalid CBOR shape: operation-id"))"#,
    ),
    (
        "atomid",
        "block-end",
        r#"Err(Codec("invalid CBOR shape: atom-id"))"#,
    ),
    ("atomref", "block-end", r#"Ok(End)"#),
    (
        "anchor",
        "block-end",
        r#"Err(Codec("invalid CBOR shape: text-anchor"))"#,
    ),
    (
        "assoc",
        "block-end",
        r#"Err(Codec("invalid CBOR shape: anchor-association"))"#,
    ),
    (
        "op",
        "block-component",
        r#"Err(Codec("invalid CBOR shape: operation-id"))"#,
    ),
    (
        "atomid",
        "block-component",
        r#"Err(Codec("invalid CBOR shape: operation-id"))"#,
    ),
    (
        "atomref",
        "block-component",
        r#"Err(Codec("invalid CBOR shape: atom-id"))"#,
    ),
    (
        "anchor",
        "block-component",
        r#"Err(Codec("invalid CBOR shape: text-anchor"))"#,
    ),
    (
        "assoc",
        "block-component",
        r#"Err(Codec("invalid CBOR shape: anchor-association"))"#,
    ),
    (
        "op",
        "block-component-15",
        r#"Err(Codec("invalid CBOR shape: operation-id"))"#,
    ),
    (
        "atomid",
        "block-component-15",
        r#"Err(Codec("invalid CBOR shape: operation-id"))"#,
    ),
    (
        "atomref",
        "block-component-15",
        r#"Err(Codec("invalid CBOR shape: atom-id"))"#,
    ),
    (
        "anchor",
        "block-component-15",
        r#"Err(Codec("invalid CBOR shape: text-anchor"))"#,
    ),
    (
        "assoc",
        "block-component-15",
        r#"Err(Codec("invalid CBOR shape: anchor-association"))"#,
    ),
    (
        "op",
        "block-component-int",
        r#"Err(Codec("invalid CBOR shape: operation-id"))"#,
    ),
    (
        "atomid",
        "block-component-int",
        r#"Err(Codec("invalid CBOR shape: operation-id"))"#,
    ),
    (
        "atomref",
        "block-component-int",
        r#"Err(Codec("invalid CBOR shape: atom-id"))"#,
    ),
    (
        "anchor",
        "block-component-int",
        r#"Err(Codec("invalid CBOR shape: text-anchor"))"#,
    ),
    (
        "assoc",
        "block-component-int",
        r#"Err(Codec("invalid CBOR shape: anchor-association"))"#,
    ),
    (
        "op",
        "block-tag2-only",
        r#"Err(Codec("invalid CBOR shape: operation-id"))"#,
    ),
    (
        "atomid",
        "block-tag2-only",
        r#"Err(Codec("invalid CBOR shape: atom-id"))"#,
    ),
    (
        "atomref",
        "block-tag2-only",
        r#"Err(Structural("invalid atom ref"))"#,
    ),
    (
        "anchor",
        "block-tag2-only",
        r#"Err(Codec("invalid CBOR shape: text-anchor"))"#,
    ),
    (
        "assoc",
        "block-tag2-only",
        r#"Err(Codec("invalid CBOR shape: anchor-association"))"#,
    ),
    (
        "op",
        "block-empty",
        r#"Err(Codec("invalid CBOR shape: operation-id"))"#,
    ),
    (
        "atomid",
        "block-empty",
        r#"Err(Codec("invalid CBOR shape: atom-id"))"#,
    ),
    (
        "atomref",
        "block-empty",
        r#"Err(Codec("invalid CBOR shape: atom-ref"))"#,
    ),
    (
        "anchor",
        "block-empty",
        r#"Err(Codec("invalid CBOR shape: text-anchor"))"#,
    ),
    (
        "assoc",
        "block-empty",
        r#"Err(Codec("invalid CBOR shape: anchor-association"))"#,
    ),
    (
        "op",
        "block-three",
        r#"Err(Codec("invalid CBOR shape: operation-actor"))"#,
    ),
    (
        "atomid",
        "block-three",
        r#"Err(Codec("invalid CBOR shape: atom-id"))"#,
    ),
    (
        "atomref",
        "block-three",
        r#"Err(Codec("invalid CBOR shape: atom-ref"))"#,
    ),
    (
        "anchor",
        "block-three",
        r#"Err(Codec("invalid CBOR shape: text-anchor"))"#,
    ),
    (
        "assoc",
        "block-three",
        r#"Err(Codec("invalid CBOR shape: anchor-association"))"#,
    ),
    (
        "op",
        "block-unknown",
        r#"Err(Codec("invalid CBOR shape: operation-id"))"#,
    ),
    (
        "atomid",
        "block-unknown",
        r#"Err(Codec("invalid CBOR shape: atom-id"))"#,
    ),
    (
        "atomref",
        "block-unknown",
        r#"Err(Structural("invalid atom ref"))"#,
    ),
    (
        "anchor",
        "block-unknown",
        r#"Err(Codec("invalid CBOR shape: text-anchor"))"#,
    ),
    (
        "assoc",
        "block-unknown",
        r#"Err(Codec("invalid CBOR shape: anchor-association"))"#,
    ),
    (
        "op",
        "anchor-valid",
        r#"Err(Codec("invalid CBOR shape: operation-id"))"#,
    ),
    (
        "atomid",
        "anchor-valid",
        r#"Err(Codec("invalid CBOR shape: atom-id"))"#,
    ),
    (
        "atomref",
        "anchor-valid",
        r#"Err(Codec("invalid CBOR shape: atom-ref"))"#,
    ),
    (
        "anchor",
        "anchor-valid",
        r#"Ok(TextAnchor { text_id: TextId(11111111111111111111111111111111), left: Start, right: End, association: BeforeConcurrent })"#,
    ),
    (
        "assoc",
        "anchor-valid",
        r#"Err(Codec("invalid CBOR shape: anchor-association"))"#,
    ),
    (
        "op",
        "anchor-assoc-2",
        r#"Err(Codec("invalid CBOR shape: operation-id"))"#,
    ),
    (
        "atomid",
        "anchor-assoc-2",
        r#"Err(Codec("invalid CBOR shape: atom-id"))"#,
    ),
    (
        "atomref",
        "anchor-assoc-2",
        r#"Err(Codec("invalid CBOR shape: atom-ref"))"#,
    ),
    (
        "anchor",
        "anchor-assoc-2",
        r#"Err(Structural("invalid anchor association"))"#,
    ),
    (
        "assoc",
        "anchor-assoc-2",
        r#"Err(Codec("invalid CBOR shape: anchor-association"))"#,
    ),
    (
        "op",
        "anchor-text-15",
        r#"Err(Codec("invalid CBOR shape: operation-id"))"#,
    ),
    (
        "atomid",
        "anchor-text-15",
        r#"Err(Codec("invalid CBOR shape: atom-id"))"#,
    ),
    (
        "atomref",
        "anchor-text-15",
        r#"Err(Codec("invalid CBOR shape: atom-ref"))"#,
    ),
    (
        "anchor",
        "anchor-text-15",
        r#"Err(InvalidIdLength { expected: 16, actual: 15 })"#,
    ),
    (
        "assoc",
        "anchor-text-15",
        r#"Err(Codec("invalid CBOR shape: anchor-association"))"#,
    ),
    (
        "op",
        "anchor-three",
        r#"Err(Codec("invalid CBOR shape: operation-sequence"))"#,
    ),
    (
        "atomid",
        "anchor-three",
        r#"Err(Codec("invalid CBOR shape: atom-id"))"#,
    ),
    (
        "atomref",
        "anchor-three",
        r#"Err(Codec("invalid CBOR shape: atom-ref"))"#,
    ),
    (
        "anchor",
        "anchor-three",
        r#"Err(Codec("invalid CBOR shape: text-anchor"))"#,
    ),
    (
        "assoc",
        "anchor-three",
        r#"Err(Codec("invalid CBOR shape: anchor-association"))"#,
    ),
    (
        "op",
        "anchor-empty",
        r#"Err(Codec("invalid CBOR shape: operation-id"))"#,
    ),
    (
        "atomid",
        "anchor-empty",
        r#"Err(Codec("invalid CBOR shape: atom-id"))"#,
    ),
    (
        "atomref",
        "anchor-empty",
        r#"Err(Codec("invalid CBOR shape: atom-ref"))"#,
    ),
    (
        "anchor",
        "anchor-empty",
        r#"Err(Codec("invalid CBOR shape: text-anchor"))"#,
    ),
    (
        "assoc",
        "anchor-empty",
        r#"Err(Codec("invalid CBOR shape: anchor-association"))"#,
    ),
    (
        "op",
        "anchor-left-int",
        r#"Err(Codec("invalid CBOR shape: operation-id"))"#,
    ),
    (
        "atomid",
        "anchor-left-int",
        r#"Err(Codec("invalid CBOR shape: atom-id"))"#,
    ),
    (
        "atomref",
        "anchor-left-int",
        r#"Err(Codec("invalid CBOR shape: atom-ref"))"#,
    ),
    (
        "anchor",
        "anchor-left-int",
        r#"Err(Codec("invalid CBOR shape: atom-ref"))"#,
    ),
    (
        "assoc",
        "anchor-left-int",
        r#"Err(Codec("invalid CBOR shape: anchor-association"))"#,
    ),
    (
        "op",
        "anchor-left-empty",
        r#"Err(Codec("invalid CBOR shape: operation-id"))"#,
    ),
    (
        "atomid",
        "anchor-left-empty",
        r#"Err(Codec("invalid CBOR shape: atom-id"))"#,
    ),
    (
        "atomref",
        "anchor-left-empty",
        r#"Err(Codec("invalid CBOR shape: atom-ref"))"#,
    ),
    (
        "anchor",
        "anchor-left-empty",
        r#"Err(Codec("invalid CBOR shape: atom-ref"))"#,
    ),
    (
        "assoc",
        "anchor-left-empty",
        r#"Err(Codec("invalid CBOR shape: anchor-association"))"#,
    ),
    (
        "op",
        "anchor-right-empty",
        r#"Err(Codec("invalid CBOR shape: operation-id"))"#,
    ),
    (
        "atomid",
        "anchor-right-empty",
        r#"Err(Codec("invalid CBOR shape: atom-id"))"#,
    ),
    (
        "atomref",
        "anchor-right-empty",
        r#"Err(Codec("invalid CBOR shape: atom-ref"))"#,
    ),
    (
        "anchor",
        "anchor-right-empty",
        r#"Err(Codec("invalid CBOR shape: atom-ref"))"#,
    ),
    (
        "assoc",
        "anchor-right-empty",
        r#"Err(Codec("invalid CBOR shape: anchor-association"))"#,
    ),
    (
        "op",
        "anchor-left-len3",
        r#"Err(Codec("invalid CBOR shape: operation-id"))"#,
    ),
    (
        "atomid",
        "anchor-left-len3",
        r#"Err(Codec("invalid CBOR shape: atom-id"))"#,
    ),
    (
        "atomref",
        "anchor-left-len3",
        r#"Err(Codec("invalid CBOR shape: atom-ref"))"#,
    ),
    (
        "anchor",
        "anchor-left-len3",
        r#"Err(Codec("invalid CBOR shape: atom-ref"))"#,
    ),
    (
        "assoc",
        "anchor-left-len3",
        r#"Err(Codec("invalid CBOR shape: anchor-association"))"#,
    ),
    (
        "op",
        "anchor-left-atom-both-bad",
        r#"Err(Codec("invalid CBOR shape: operation-id"))"#,
    ),
    (
        "atomid",
        "anchor-left-atom-both-bad",
        r#"Err(Codec("invalid CBOR shape: atom-id"))"#,
    ),
    (
        "atomref",
        "anchor-left-atom-both-bad",
        r#"Err(Codec("invalid CBOR shape: atom-ref"))"#,
    ),
    (
        "anchor",
        "anchor-left-atom-both-bad",
        r#"Err(InvalidIdLength { expected: 16, actual: 15 })"#,
    ),
    (
        "assoc",
        "anchor-left-atom-both-bad",
        r#"Err(Codec("invalid CBOR shape: anchor-association"))"#,
    ),
    (
        "op",
        "anchor-assoc-text",
        r#"Err(Codec("invalid CBOR shape: operation-id"))"#,
    ),
    (
        "atomid",
        "anchor-assoc-text",
        r#"Err(Codec("invalid CBOR shape: atom-id"))"#,
    ),
    (
        "atomref",
        "anchor-assoc-text",
        r#"Err(Codec("invalid CBOR shape: atom-ref"))"#,
    ),
    (
        "anchor",
        "anchor-assoc-text",
        r#"Err(Codec("invalid CBOR shape: anchor-association"))"#,
    ),
    (
        "assoc",
        "anchor-assoc-text",
        r#"Err(Codec("invalid CBOR shape: anchor-association"))"#,
    ),
];

#[test]
fn text_identifier_decoders_match_head_outcomes() {
    assert_head_outcomes("TL", HEAD_TL_OUTCOMES, |value| {
        vec![
            ("op", outcome(operation_id_from_cbor(value.clone()))),
            ("atomid", outcome(atom_id_from_cbor(value.clone()))),
            ("atomref", outcome(atom_ref_from_cbor(value.clone()))),
            ("anchor", outcome(text_anchor_from_cbor(value.clone()))),
            ("assoc", outcome(rm42_assoc(value))),
        ]
    });
}
