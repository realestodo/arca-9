//! Canonical state-hash benchmarks exercising the cached-component path.
//!
//! A document of several texts is hashed two ways:
//!   - `cold`: a snapshot whose per-component canonical-bytes caches were never
//!     warmed, so `state_hash` recomputes every text's canonical bytes.
//!   - `rehash_after_mutation`: a snapshot whose caches are warm; one text is
//!     mutated (invalidating only its cache) and the document is re-hashed, so
//!     every unchanged text serves cached bytes and only the mutated one is
//!     recomputed. This is the hot path bindings hit after each local edit.
//!   - `decode_validate`: canonical bytes are decoded through the complete
//!     untrusted snapshot admission path. This isolates cold restore cost from
//!     the broader H2/H3 benchmark scenarios.

use collab_history::{ChangeGraph, Version};
use collab_snapshot::{Snapshot, SnapshotMaterializedRefs};
use collab_text::{NoCausalContext, RunCompressedTextState};
use collab_types::{
    ActorId, AtomId, AtomRef, ChangeId, DocumentId, OperationId, ScopeId, TextId, TextInsertRun,
};
use criterion::{black_box, criterion_group, criterion_main, BatchSize, BenchmarkId, Criterion};

const ACTOR_BYTES: [u8; 16] = [0xC3; 16];
const SCALARS_PER_TEXT: usize = 2_000;
const TEXT_COUNTS: [usize; 2] = [8, 32];

fn actor() -> ActorId {
    ActorId::from_bytes(ACTOR_BYTES)
}

fn base_run_op() -> OperationId {
    OperationId::new(actor(), 1, 0).expect("valid op id")
}

fn mutation_op() -> OperationId {
    OperationId::new(actor(), 1, 1).expect("valid op id")
}

fn text_id(index: usize) -> TextId {
    let mut bytes = [0u8; 16];
    bytes[..8].copy_from_slice(&(index as u64 + 1).to_be_bytes());
    bytes[8] = 0x5E;
    TextId::from_bytes(bytes)
}

fn payload(index: usize) -> String {
    const ALPHABET: &[u8; 16] = b"abcdefghijklmnop";
    (0..SCALARS_PER_TEXT)
        .map(|scalar| ALPHABET[(scalar + index) % ALPHABET.len()] as char)
        .collect()
}

fn text_state(index: usize) -> RunCompressedTextState {
    let mut state = RunCompressedTextState::new(text_id(index));
    let insert = TextInsertRun::new(
        text_id(index),
        AtomRef::Start,
        AtomRef::End,
        &payload(index),
    )
    .expect("non-empty run");
    state
        .apply_insert_run(base_run_op(), &insert, &NoCausalContext)
        .expect("base run admitted");
    state
}

fn valid_text_state(index: usize) -> RunCompressedTextState {
    let mut state = RunCompressedTextState::new(text_id(index));
    let operation_id = OperationId::new(actor(), 1, index as u32).expect("valid op id");
    let insert = TextInsertRun::new(
        text_id(index),
        AtomRef::Start,
        AtomRef::End,
        &payload(index),
    )
    .expect("non-empty run");
    state
        .apply_insert_run(operation_id, &insert, &NoCausalContext)
        .expect("base run admitted");
    state
}

/// Builds a snapshot over `text_count` texts. The graph is empty (default); the
/// hash cost is dominated by the per-component canonical-bytes work under test.
fn build_snapshot(text_count: usize) -> Snapshot {
    let mut texts = std::collections::BTreeMap::new();
    for index in 0..text_count {
        texts.insert(text_id(index), text_state(index));
    }
    let graph = ChangeGraph::default();
    let empty_comments = std::collections::BTreeMap::new();
    Snapshot::from_parts(
        DocumentId::from_bytes([0x11; 16]),
        ScopeId::from_bytes([0x22; 16]),
        &graph,
        SnapshotMaterializedRefs {
            texts: &shared(&texts),
            comments: &empty_comments,
        },
        collab_snapshot::kernel::ComponentKernelMetadata::default(),
    )
}

fn build_valid_snapshot(text_count: usize) -> Snapshot {
    let mut texts = std::collections::BTreeMap::new();
    for index in 0..text_count {
        texts.insert(text_id(index), valid_text_state(index));
    }
    let change_id = ChangeId::from_bytes([0xA5; 32]);
    let graph = ChangeGraph::from_snapshot_coverage_with_dependencies(
        Version {
            actor_max: [(actor(), 1)].into_iter().collect(),
            heads: [change_id].into_iter().collect(),
        },
        [((actor(), 1), change_id)].into_iter().collect(),
        [(change_id, Default::default())].into_iter().collect(),
        std::iter::empty(),
    )
    .expect("valid benchmark coverage");
    let empty_comments = std::collections::BTreeMap::new();
    Snapshot::from_parts(
        DocumentId::from_bytes([0x11; 16]),
        ScopeId::from_bytes([0x22; 16]),
        &graph,
        SnapshotMaterializedRefs {
            texts: &shared(&texts),
            comments: &empty_comments,
        },
        collab_snapshot::kernel::ComponentKernelMetadata::default(),
    )
}

/// Appends three scalars to the first text of `snapshot`, invalidating only
/// that text's canonical-bytes cache.
/// The materialized text store holds `Arc` entries (RM4.6 P3); the bench builds its plain maps and
/// hands the snapshot the shared form.
fn shared(
    texts: &std::collections::BTreeMap<TextId, RunCompressedTextState>,
) -> std::collections::BTreeMap<TextId, std::sync::Arc<RunCompressedTextState>> {
    texts
        .iter()
        .map(|(id, text)| (*id, std::sync::Arc::new(text.clone())))
        .collect()
}

fn mutate_one_text(texts: &mut std::collections::BTreeMap<TextId, RunCompressedTextState>) {
    let target = text_id(0);
    let last_atom = AtomRef::Atom(AtomId::new(base_run_op(), (SCALARS_PER_TEXT - 1) as u32));
    let insert = TextInsertRun::new(target, last_atom, AtomRef::End, "xyz").expect("non-empty run");
    let text = texts.get_mut(&target).expect("target text present");
    text.apply_insert_run(mutation_op(), &insert, &NoCausalContext)
        .expect("mutation admitted");
}

fn bench_state_hash(c: &mut Criterion) {
    let mut group = c.benchmark_group("snapshot/state_hash");
    for &text_count in &TEXT_COUNTS {
        // Cold: fresh snapshot each iteration, no warm caches to reuse.
        let cold_template = build_snapshot(text_count);
        group.bench_with_input(
            BenchmarkId::new("cold", text_count),
            &cold_template,
            |b, template| {
                b.iter_batched(
                    || template.clone(),
                    |snapshot| black_box(snapshot.state_hash().unwrap()),
                    BatchSize::SmallInput,
                );
            },
        );

        // Warm: caches primed once, then one text mutated and re-hashed.
        let mut warm_texts = std::collections::BTreeMap::new();
        for index in 0..text_count {
            let text = text_state(index);
            text.canonical_fragment_cached().unwrap();
            warm_texts.insert(text_id(index), text);
        }
        group.bench_with_input(
            BenchmarkId::new("rehash_after_mutation", text_count),
            &warm_texts,
            |b, texts| {
                b.iter_batched(
                    || texts.clone(),
                    |mut texts| {
                        mutate_one_text(&mut texts);
                        let graph = ChangeGraph::default();
                        let comments = std::collections::BTreeMap::new();
                        let snapshot = Snapshot::from_parts(
                            DocumentId::from_bytes([0x11; 16]),
                            ScopeId::from_bytes([0x22; 16]),
                            &graph,
                            SnapshotMaterializedRefs {
                                texts: &shared(&texts),
                                comments: &comments,
                            },
                            collab_snapshot::kernel::ComponentKernelMetadata::default(),
                        );
                        black_box(snapshot.state_hash().unwrap())
                    },
                    BatchSize::SmallInput,
                );
            },
        );

        let snapshot_blob = build_valid_snapshot(text_count)
            .snapshot_blob_bytes()
            .expect("benchmark snapshot encodes");
        group.bench_with_input(
            BenchmarkId::new("decode_validate", text_count),
            &snapshot_blob,
            |b, bytes| {
                b.iter(|| Snapshot::decode_canonical(black_box(bytes)).unwrap());
            },
        );
    }
    group.finish();
}

criterion_group!(benches, bench_state_hash);
criterion_main!(benches);
