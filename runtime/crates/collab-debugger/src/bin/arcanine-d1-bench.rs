use std::time::Instant;

use collab_runtime::{sugar, DocumentRuntime};
use collab_snapshot::Snapshot;
use collab_types::{
    ActorId, Command, ComponentId, CreatedIdentity, DatasetCellValue, DatasetField,
    DatasetFieldType, DocumentId, ScopeId, TransactionMetadata,
};

type BenchResult<T> = Result<T, String>;

#[derive(Clone)]
struct Config {
    seed: u64,
    warmup: usize,
    samples: usize,
    candidate_widths: Vec<usize>,
    unique_cell_counts: Vec<usize>,
    snapshot_cell_counts: Vec<usize>,
}

fn main() {
    match parse_args(std::env::args().skip(1)).and_then(run) {
        Ok(()) => {}
        Err(error) => {
            eprintln!("{error}");
            eprintln!("{}", usage());
            std::process::exit(1);
        }
    }
}

fn parse_args(args: impl IntoIterator<Item = String>) -> BenchResult<Config> {
    let mut config = Config {
        seed: 42,
        warmup: 10,
        samples: 100,
        candidate_widths: vec![2, 8, 32],
        unique_cell_counts: vec![1_000, 10_000],
        snapshot_cell_counts: vec![1_000, 10_000],
    };
    let mut args = args.into_iter();
    while let Some(flag) = args.next() {
        if flag == "--help" || flag == "-h" {
            println!("{}", usage());
            std::process::exit(0);
        }
        let value = args
            .next()
            .ok_or_else(|| format!("missing value for {flag}"))?;
        match flag.as_str() {
            "--seed" => config.seed = parse_u64(&flag, &value)?,
            "--warmup" => config.warmup = parse_usize(&flag, &value)?,
            "--samples" => config.samples = parse_usize(&flag, &value)?,
            "--candidate-widths" => config.candidate_widths = parse_list(&flag, &value)?,
            "--unique-cell-counts" => config.unique_cell_counts = parse_list(&flag, &value)?,
            "--snapshot-cell-counts" => config.snapshot_cell_counts = parse_list(&flag, &value)?,
            _ => return Err(format!("unknown option {flag}")),
        }
    }
    if config.warmup == 0
        || config.samples == 0
        || config.candidate_widths.is_empty()
        || config.unique_cell_counts.is_empty()
        || config.snapshot_cell_counts.is_empty()
        || config.candidate_widths.contains(&0)
        || config.unique_cell_counts.contains(&0)
        || config.snapshot_cell_counts.contains(&0)
    {
        return Err("all benchmark counts must be positive".into());
    }
    Ok(config)
}

fn run(config: Config) -> BenchResult<()> {
    println!(
        "{{\"benchmark\":\"arcanine-d1-bench\",\"seed\":{},\"warmup\":{},\"samples\":{}}}",
        config.seed, config.warmup, config.samples
    );
    for width in config.candidate_widths {
        let (base, dataset_id, changes) = concurrent_changes(width, config.seed)?;
        measure(
            "concurrent-register-apply",
            Some(width),
            None,
            config.warmup,
            config.samples,
            || {
                let mut replica = base.clone();
                for change in &changes {
                    replica
                        .apply_change_silent_deferred_hash(change)
                        .map_err(|error| error.to_string())?;
                }
                replica.state_hash().map_err(|error| error.to_string())
            },
        )?;
        measure(
            "concurrent-register-apply-with-patches",
            Some(width),
            None,
            config.warmup,
            config.samples,
            || {
                let mut replica = base.clone();
                for change in &changes {
                    std::hint::black_box(
                        replica
                            .apply_change_deferred_hash(change)
                            .map_err(|error| error.to_string())?,
                    );
                }
                replica.state_hash().map_err(|error| error.to_string())
            },
        )?;

        let mut candidate_replica = base.clone();
        for change in &changes {
            candidate_replica
                .apply_change_silent_deferred_hash(change)
                .map_err(|error| error.to_string())?;
        }
        let mut pruner = candidate_replica.clone();
        pruner.set_actor(actor(config.seed, width as u64 + 10_000));
        let prune_change = pruner
            .transact_deferred_hash(
                TransactionMetadata::default(),
                &[score_cell_command(dataset_id, "shared", width as i64)?],
            )
            .map_err(|error| error.to_string())?
            .outbound_change;
        measure(
            "causal-pruning-apply",
            Some(width),
            None,
            config.warmup,
            config.samples,
            || {
                let mut replica = candidate_replica.clone();
                replica
                    .apply_change_silent_deferred_hash(&prune_change)
                    .map_err(|error| error.to_string())?;
                replica.state_hash().map_err(|error| error.to_string())
            },
        )?;
    }

    for count in config.unique_cell_counts {
        measure(
            "unique-cell-commit",
            None,
            Some(count),
            config.warmup,
            config.samples,
            || {
                build_cells(count, config.seed)
                    .and_then(|runtime| runtime.state_hash().map_err(|error| error.to_string()))
            },
        )?;
    }

    for count in config.snapshot_cell_counts {
        let runtime = build_cells(count, config.seed)?;
        measure(
            "snapshot-encode",
            None,
            Some(count),
            config.warmup,
            config.samples,
            || {
                let snapshot = runtime.current_snapshot();
                let bytes = snapshot
                    .snapshot_blob_bytes()
                    .map_err(|error| error.to_string())?;
                std::hint::black_box(bytes.len());
                snapshot
                    .snapshot_blob_hash()
                    .map_err(|error| error.to_string())?;
                runtime.state_hash().map_err(|error| error.to_string())
            },
        )?;
        let bytes = runtime
            .current_snapshot()
            .snapshot_blob_bytes()
            .map_err(|error| error.to_string())?;
        measure(
            "snapshot-decode-validate",
            None,
            Some(count),
            config.warmup,
            config.samples,
            || {
                Snapshot::decode_canonical(&bytes)
                    .and_then(|snapshot| snapshot.state_hash())
                    .map_err(|error| error.to_string())
            },
        )?;
    }
    Ok(())
}

fn concurrent_changes(
    width: usize,
    seed: u64,
) -> BenchResult<(DocumentRuntime, ComponentId, Vec<Vec<u8>>)> {
    let (base, dataset_id) = empty_dataset(seed)?;
    let mut changes = Vec::with_capacity(width);
    for index in 0..width {
        let mut writer = base.clone();
        writer.set_actor(actor(seed, index as u64 + 2));
        changes.push(
            writer
                .transact_deferred_hash(
                    TransactionMetadata::default(),
                    &[score_cell_command(dataset_id, "shared", index as i64)?],
                )
                .map_err(|error| error.to_string())?
                .outbound_change,
        );
    }
    Ok((base, dataset_id, changes))
}

/// A runtime that holds one dataset with an int column `score`, and the derived identity of that
/// dataset (ADR-0022 decision 2.1), read from the commit result.
fn empty_dataset(seed: u64) -> BenchResult<(DocumentRuntime, ComponentId)> {
    let mut runtime = DocumentRuntime::new(
        DocumentId::from_bytes([0x31; 16]),
        ScopeId::from_bytes([0x32; 16]),
        actor(seed, 1),
    );
    let create_dataset = sugar::create_dataset_command(
        &runtime,
        &[DatasetField {
            field_id: "score".into(),
            field_type: DatasetFieldType::Int,
        }],
    )
    .map_err(|error| error.to_string())?;
    let created = runtime
        .transact_deferred_hash(TransactionMetadata::default(), &[create_dataset])
        .map_err(|error| error.to_string())?;
    let Some(CreatedIdentity::Component(dataset_id)) = created.created.first() else {
        return Err("a dataset creation reports its component first".into());
    };
    Ok((runtime, *dataset_id))
}

/// `SetField` of the `score` cell of `row_id`, as a generic command.
fn score_cell_command(dataset_id: ComponentId, row_id: &str, score: i64) -> BenchResult<Command> {
    sugar::set_dataset_cell_command(dataset_id, row_id, "score", &DatasetCellValue::Int(score))
        .map_err(|error| error.to_string())
}

fn build_cells(count: usize, seed: u64) -> BenchResult<DocumentRuntime> {
    let (mut runtime, dataset_id) = empty_dataset(seed)?;
    for index in 0..count {
        runtime
            .transact_deferred_hash(
                TransactionMetadata::default(),
                &[score_cell_command(
                    dataset_id,
                    &format!("row-{index:08}"),
                    index as i64,
                )?],
            )
            .map_err(|error| error.to_string())?;
    }
    Ok(runtime)
}

fn measure(
    row: &str,
    width: Option<usize>,
    cells: Option<usize>,
    warmup: usize,
    samples: usize,
    mut operation: impl FnMut() -> BenchResult<collab_types::KernelStateHash>,
) -> BenchResult<()> {
    for _ in 0..warmup {
        std::hint::black_box(operation()?);
    }
    let mut latencies = Vec::with_capacity(samples);
    let mut digest = None;
    for _ in 0..samples {
        let started = Instant::now();
        digest = Some(operation()?);
        latencies.push(started.elapsed().as_nanos() as u64);
    }
    let elapsed_total_ns = latencies.iter().copied().map(u128::from).sum::<u128>();
    let operations_per_second = samples as f64 * 1_000_000_000.0 / elapsed_total_ns as f64;
    latencies.sort_unstable();
    println!(
        "{{\"row\":\"{}\",\"width\":{},\"cells\":{},\"samples\":{},\"elapsed_total_ns\":{},\"operations_per_second\":{:.6},\"p50_ns\":{},\"p95_ns\":{},\"p99_ns\":{},\"semantic_digest\":\"{}\"}}",
        row,
        json_number(width),
        json_number(cells),
        samples,
        elapsed_total_ns,
        operations_per_second,
        percentile(&latencies, 50),
        percentile(&latencies, 95),
        percentile(&latencies, 99),
        digest.unwrap().to_hex(),
    );
    Ok(())
}

fn percentile(values: &[u64], percentile: usize) -> u64 {
    let index = ((values.len() - 1) * percentile).div_ceil(100);
    values[index]
}

fn actor(seed: u64, ordinal: u64) -> ActorId {
    let mut bytes = [0u8; 16];
    bytes[..8].copy_from_slice(&seed.to_be_bytes());
    bytes[8..].copy_from_slice(&ordinal.to_be_bytes());
    ActorId::from_bytes(bytes)
}

fn json_number(value: Option<usize>) -> String {
    value.map_or_else(|| "null".into(), |value| value.to_string())
}

fn parse_usize(name: &str, value: &str) -> BenchResult<usize> {
    value
        .parse()
        .map_err(|_| format!("{name} expects a positive integer"))
}

fn parse_u64(name: &str, value: &str) -> BenchResult<u64> {
    value
        .parse()
        .map_err(|_| format!("{name} expects an integer"))
}

fn parse_list(name: &str, value: &str) -> BenchResult<Vec<usize>> {
    value
        .split(',')
        .map(|item| parse_usize(name, item))
        .collect()
}

fn usage() -> &'static str {
    "Usage: arcanine-d1-bench --seed 42 --warmup 10 --samples 100 \\\n+     --candidate-widths 2,8,32 --unique-cell-counts 1000,10000 \\\n+     --snapshot-cell-counts 1000,10000"
}
