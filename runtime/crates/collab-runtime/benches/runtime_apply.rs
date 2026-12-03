//! `DocumentRuntime::apply_change` hot-path benchmark: applying one remote
//! change against a change graph that already holds `N` accepted changes
//! (N = 10^2, 10^3, 10^4). This exercises the per-apply `ChangeGraph` handling
//! whose records are shared behind `Arc`, so accepting a new change clones
//! change-record handles rather than deep-copying history.
//!
//! Each change is a single-command `InsertText` transaction produced by an
//! author runtime. A verifier is primed with the first `N` changes, then cloned
//! per iteration (untimed setup); the measured routine applies change `N + 1`,
//! which is causally ready because it depends only on the primed head.

use collab_runtime::sugar::{BlockPlacer, TextBlockKind};
use collab_runtime::DocumentRuntime;
use collab_types::{ActorId, Command, DocumentId, ScopeId, TextId, TransactionMetadata};
use criterion::{black_box, criterion_group, criterion_main, BatchSize, BenchmarkId, Criterion};

const SIZES: [usize; 3] = [100, 1_000, 10_000];

fn document_id() -> DocumentId {
    DocumentId::from_bytes([0x01; 16])
}

fn scope_id() -> ScopeId {
    ScopeId::from_bytes([0x02; 16])
}

fn actor_id() -> ActorId {
    ActorId::from_bytes([0x03; 16])
}

fn text_id() -> TextId {
    TextId::from_bytes([0x05; 16])
}

fn metadata() -> TransactionMetadata {
    TransactionMetadata {
        origin: "runtime-apply-bench".to_string(),
        ..TransactionMetadata::default()
    }
}

/// Produces `count` round changes preceded by the setup change that creates the
/// text block. Returns `(setup_change, round_changes)`; every buffer is a
/// canonical outbound change ready to hand to `apply_change`.
fn author_changes(count: usize) -> (Vec<u8>, Vec<Vec<u8>>) {
    let mut author = DocumentRuntime::new(document_id(), scope_id(), actor_id());
    // The paragraph is two generic steps of one transaction: its creation, and its placement from
    // the identity that the creation reported.
    let mut placer = BlockPlacer::new(&author).expect("empty order");
    let handle = author.begin_transaction(metadata()).expect("setup opened");
    placer
        .place_text_block(&mut author, handle, TextBlockKind::Paragraph, 0)
        .expect("paragraph placed");
    let setup = author
        .commit_deferred_hash(handle)
        .expect("setup committed")
        .outbound_change;

    let mut rounds = Vec::with_capacity(count);
    for round in 0..count {
        let change = author
            .transact_deferred_hash(
                metadata(),
                &[Command::InsertText {
                    text_id: text_id(),
                    scalar_index: 0,
                    text: format!("edit {round:08}\n"),
                }],
            )
            .expect("round committed")
            .outbound_change;
        rounds.push(change);
    }
    (setup, rounds)
}

fn bench_apply_change(c: &mut Criterion) {
    let mut group = c.benchmark_group("runtime/apply_change");
    for &existing in &SIZES {
        // One extra change beyond the `existing` the verifier is primed with.
        let (setup, rounds) = author_changes(existing + 1);

        let mut primed = DocumentRuntime::new(document_id(), scope_id(), actor_id());
        primed.apply_change(&setup).expect("verifier setup applied");
        for change in rounds.iter().take(existing) {
            primed.apply_change(change).expect("verifier primed");
        }
        let next_change = rounds[existing].clone();

        group.bench_with_input(
            BenchmarkId::from_parameter(existing),
            &(primed, next_change),
            |b, (primed, next_change)| {
                b.iter_batched(
                    || primed.clone(),
                    |mut runtime| black_box(runtime.apply_change(black_box(next_change)).unwrap()),
                    BatchSize::SmallInput,
                );
            },
        );
    }
    group.finish();
}

criterion_group!(benches, bench_apply_change);
criterion_main!(benches);
