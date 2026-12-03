//! Codec hot-path benchmarks: encode / decode of a representative canonical
//! CBOR document plus the `encode` vs `encode_into` (reused buffer) comparison.
//!
//! The input mirrors the shape of a canonical snapshot as produced by
//! `collab-snapshot`: a top-level map whose values include arrays of per-run
//! records (a byte-string run id, a UTF-8 payload, and small integers) and an
//! array of 32-byte head/hash byte strings. `collab-codec` sits below
//! `collab-snapshot` in the crate graph, so the tree is built here directly
//! rather than by depending on the snapshot crate; it exercises the same encode
//! paths (canonical map key sort, byte strings, text, nested arrays, integer
//! width selection) that the real snapshot encode walks.

use collab_codec::{
    decode, decode_canonical_with_limits, decode_with_limits, encode, encode_into, CborValue,
    DecodeLimits,
};
use criterion::{black_box, criterion_group, criterion_main, BenchmarkId, Criterion, Throughput};

/// Builds a representative canonical document with `runs` per-run records.
fn representative_document(runs: usize) -> CborValue {
    let run_array = CborValue::Array(
        (0..runs)
            .map(|index| {
                let mut id = [0u8; 32];
                id[..8].copy_from_slice(&(index as u64).to_be_bytes());
                id[24..].copy_from_slice(&(index as u64 * 2654435761).to_be_bytes());
                CborValue::Array(vec![
                    // Run id as a 32-byte inline byte string (as ids encode).
                    CborValue::bytes_inline(&id),
                    // A short UTF-8 run payload, as text runs carry.
                    CborValue::Text(format!("run:{index:08}:the quick brown fox\n")),
                    // Left/right origin offsets and a scalar count.
                    CborValue::Int(index as i128),
                    CborValue::Int((index as i128) * 7 + 3),
                    CborValue::Int(19),
                ])
            })
            .collect(),
    );

    let heads = CborValue::Array(
        (0..8)
            .map(|h| {
                let mut id = [0u8; 32];
                id[0] = h as u8;
                id[31] = (h as u8).wrapping_mul(31);
                CborValue::bytes_inline(&id)
            })
            .collect(),
    );

    // A canonical map: integer keys force the shared encode path to sort by
    // encoded key bytes, exactly as the snapshot map encode does.
    CborValue::Map(vec![
        (CborValue::Int(1), CborValue::Int(1)),
        (CborValue::Int(2), heads),
        (CborValue::Int(3), run_array),
        (CborValue::Int(4), CborValue::Text("document scope".into())),
    ])
}

fn bench_codec(c: &mut Criterion) {
    let mut encode_group = c.benchmark_group("codec/encode");
    for &runs in &[64usize, 1_024, 8_192] {
        let document = representative_document(runs);
        let encoded_len = encode(&document).unwrap().len() as u64;
        encode_group.throughput(Throughput::Bytes(encoded_len));

        // Fresh allocation per encode (the current `encode` contract).
        encode_group.bench_with_input(
            BenchmarkId::new("fresh_vec", runs),
            &document,
            |b, document| {
                b.iter(|| encode(black_box(document)).unwrap());
            },
        );

        // Reused buffer via `encode_into`: clears and re-fills one Vec, so the
        // per-call allocation is amortized away. Byte-identical output.
        encode_group.bench_with_input(
            BenchmarkId::new("reused_buffer", runs),
            &document,
            |b, document| {
                let mut buffer = Vec::new();
                b.iter(|| {
                    buffer.clear();
                    encode_into(black_box(document), &mut buffer).unwrap();
                    black_box(buffer.len())
                });
            },
        );
    }
    encode_group.finish();

    let mut decode_group = c.benchmark_group("codec/decode");
    for &runs in &[64usize, 1_024, 8_192] {
        let document = representative_document(runs);
        let bytes = encode(&document).unwrap();
        decode_group.throughput(Throughput::Bytes(bytes.len() as u64));
        decode_group.bench_with_input(BenchmarkId::from_parameter(runs), &bytes, |b, bytes| {
            b.iter(|| decode(black_box(bytes)).unwrap());
        });
    }
    decode_group.finish();

    // Additive C2 rows. The historical `codec/decode/*` IDs above stay
    // unchanged for direct before/after attribution.
    let mut bounded_group = c.benchmark_group("codec/decode_bounded");
    for &runs in &[64usize, 1_024, 8_192] {
        let document = representative_document(runs);
        let bytes = encode(&document).unwrap();
        let limits = DecodeLimits::snapshot(bytes.len());
        bounded_group.throughput(Throughput::Bytes(bytes.len() as u64));
        bounded_group.bench_with_input(BenchmarkId::new("explicit", runs), &bytes, |b, bytes| {
            b.iter(|| decode_with_limits(black_box(bytes), limits).unwrap());
        });
        bounded_group.bench_with_input(BenchmarkId::new("canonical", runs), &bytes, |b, bytes| {
            b.iter(|| decode_canonical_with_limits(black_box(bytes), limits).unwrap());
        });
    }
    bounded_group.finish();
}

criterion_group!(benches, bench_codec);
criterion_main!(benches);
