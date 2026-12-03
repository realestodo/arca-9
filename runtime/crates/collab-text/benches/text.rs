//! `RunCompressedTextState` hot-path benchmarks: applying an insert run and a
//! delete-atoms operation against documents of 10^3, 10^4, and 10^5 scalars,
//! plus `visible_text` materialization.
//!
//! Each document is a single admitted run of `N` scalars (the cheapest way to
//! stand up an `N`-scalar state). Origins for the measured operations are hand
//! built to be valid under `NoCausalContext`: the measured op shares the base
//! run's `(actor, sequence)` with a higher operation index, so the base run's
//! atoms satisfy `operation_happens_before`. The insert appends a small run at
//! the document end (the incremental, uncontended segment-splice path the
//! optimization batches tightened); the delete removes a 16-scalar interval
//! from the document middle.

use collab_text::{NoCausalContext, RunCompressedTextState};
use collab_types::{
    ActorId, AtomId, AtomInterval, AtomRef, OperationId, TextDeleteAtoms, TextId, TextInsertRun,
};
use criterion::{
    black_box, criterion_group, criterion_main, BatchSize, BenchmarkId, Criterion, Throughput,
};

const ACTOR_BYTES: [u8; 16] = [0xA1; 16];
const TEXT_BYTES: [u8; 16] = [0x7E; 16];
const SIZES: [usize; 3] = [1_000, 10_000, 100_000];

fn actor() -> ActorId {
    ActorId::from_bytes(ACTOR_BYTES)
}

fn text_id() -> TextId {
    TextId::from_bytes(TEXT_BYTES)
}

/// The base run's operation id: actor A, sequence 1, operation index 0.
fn base_run_op() -> OperationId {
    OperationId::new(actor(), 1, 0).expect("valid op id")
}

/// The measured operation id: same actor and sequence, index 1, so the base
/// run happens-before it under `NoCausalContext`.
fn measured_op() -> OperationId {
    OperationId::new(actor(), 1, 1).expect("valid op id")
}

/// A cycling-ASCII payload of exactly `scalars` Unicode scalars.
fn payload(scalars: usize) -> String {
    const ALPHABET: &[u8; 16] = b"abcdefghijklmnop";
    (0..scalars)
        .map(|index| ALPHABET[index % ALPHABET.len()] as char)
        .collect()
}

/// A state holding a single admitted run of `scalars` scalars.
fn state_with_scalars(scalars: usize) -> RunCompressedTextState {
    let mut state = RunCompressedTextState::new(text_id());
    let insert = TextInsertRun::new(text_id(), AtomRef::Start, AtomRef::End, &payload(scalars))
        .expect("non-empty run");
    state
        .apply_insert_run(base_run_op(), &insert, &NoCausalContext)
        .expect("base run admitted");
    state
}

fn bench_apply_insert_run(c: &mut Criterion) {
    let mut group = c.benchmark_group("text/apply_insert_run");
    for &scalars in &SIZES {
        let base = state_with_scalars(scalars);
        // Append a short run after the last atom of the base run (right origin
        // is the document end sentinel): the uncontended incremental path.
        let last_atom = AtomRef::Atom(AtomId::new(base_run_op(), (scalars - 1) as u32));
        let insert =
            TextInsertRun::new(text_id(), last_atom, AtomRef::End, "xyz").expect("non-empty run");
        group.throughput(Throughput::Elements(1));
        group.bench_with_input(BenchmarkId::from_parameter(scalars), &base, |b, base| {
            b.iter_batched(
                || base.clone(),
                |mut state| {
                    state
                        .apply_insert_run(measured_op(), black_box(&insert), &NoCausalContext)
                        .expect("insert admitted");
                    state
                },
                BatchSize::SmallInput,
            );
        });
    }
    group.finish();
}

fn bench_apply_delete_atoms(c: &mut Criterion) {
    let mut group = c.benchmark_group("text/apply_delete_atoms");
    for &scalars in &SIZES {
        let base = state_with_scalars(scalars);
        // Delete a 16-scalar interval from the document middle.
        let delete = TextDeleteAtoms {
            text_id: text_id(),
            intervals: vec![AtomInterval {
                run_id: base_run_op(),
                start_scalar: (scalars / 2) as u32,
                scalar_count: 16,
            }],
        };
        group.throughput(Throughput::Elements(16));
        group.bench_with_input(BenchmarkId::from_parameter(scalars), &base, |b, base| {
            b.iter_batched(
                || base.clone(),
                |mut state| {
                    state
                        .apply_delete_atoms(measured_op(), black_box(&delete), &NoCausalContext)
                        .expect("delete applied");
                    state
                },
                BatchSize::SmallInput,
            );
        });
    }
    group.finish();
}

fn bench_visible_text(c: &mut Criterion) {
    let mut group = c.benchmark_group("text/visible_text");
    for &scalars in &SIZES {
        let state = state_with_scalars(scalars);
        group.throughput(Throughput::Elements(scalars as u64));
        group.bench_with_input(BenchmarkId::from_parameter(scalars), &state, |b, state| {
            b.iter(|| black_box(state.visible_text()));
        });
    }
    group.finish();
}

criterion_group!(
    benches,
    bench_apply_insert_run,
    bench_apply_delete_atoms,
    bench_visible_text
);
criterion_main!(benches);
