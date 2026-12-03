use std::time::Instant;

use collab_runtime::sugar::{self, TextBlockKind};
use collab_runtime::DocumentRuntime;
use collab_snapshot::Snapshot;
use collab_types::{
    ActorId, BlockRef, CollabError, Command, CommandResult, CommentId, ComponentId,
    CreatedIdentity, DatasetCellValue, DatasetField, DatasetFieldType, DocumentId, KernelStateHash,
    MetadataValue, PlacementTarget, ScopeId, TextId, TransactionMetadata,
};

type BenchResult<T> = std::result::Result<T, BenchError>;

const SETUP_TEXT: &str = "anchor target\n";
const COMMENT_ANCHOR_START: usize = 0;
const COMMENT_ANCHOR_END: usize = 6;
const REPLAY_PERMUTATIONS: usize = 3;

fn main() {
    let args = std::env::args().skip(1).collect::<Vec<_>>();
    if args.iter().any(|arg| arg == "--help" || arg == "-h") {
        println!("{}", contract_bench_usage());
        return;
    }

    match parse_contract_bench_args(args).and_then(run_contract_bench) {
        Ok(report) => println!("{}", report.summary()),
        Err(error) => {
            eprintln!("{error}");
            eprintln!("{}", contract_bench_usage());
            std::process::exit(1);
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum BenchError {
    Runtime(String),
    Assertion(String),
    InvalidArgs(String),
    InvalidConfig(String),
}

impl std::fmt::Display for BenchError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Runtime(message) => write!(formatter, "runtime error: {message}"),
            Self::Assertion(message) => write!(formatter, "contract assertion failed: {message}"),
            Self::InvalidArgs(message) => {
                write!(formatter, "invalid benchmark arguments: {message}")
            }
            Self::InvalidConfig(message) => {
                write!(formatter, "invalid benchmark config: {message}")
            }
        }
    }
}

impl std::error::Error for BenchError {}

impl From<CollabError> for BenchError {
    fn from(error: CollabError) -> Self {
        Self::Runtime(error.to_string())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ContractBenchConfig {
    actors: usize,
    rounds: usize,
    seed: u64,
    chunk_bytes: usize,
    rollback_every: usize,
    // When true, commit/apply latency is measured through the hash-inclusive
    // public APIs (transact / apply_change) that bindings actually call, so the
    // headline numbers include the frozen SPEC-006 state-hash cost. The default
    // (false) keeps the deferred-hash mutation baseline.
    hash_inclusive: bool,
    // Number of final canonical snapshot/hash samples to take for the snapshot
    // latency distribution. A single sample is noisy; multiple samples expose a
    // stable p50/p95/p99 of the snapshot cost.
    snapshot_samples: usize,
}

impl Default for ContractBenchConfig {
    fn default() -> Self {
        Self {
            actors: 4,
            rounds: 1_000,
            seed: 1,
            chunk_bytes: 32,
            rollback_every: 10,
            hash_inclusive: false,
            snapshot_samples: 1,
        }
    }
}

impl ContractBenchConfig {
    fn validate(&self) -> BenchResult<()> {
        if self.actors == 0 {
            return Err(BenchError::InvalidConfig(
                "actors must be greater than zero".into(),
            ));
        }
        if self.rounds == 0 {
            return Err(BenchError::InvalidConfig(
                "rounds must be greater than zero".into(),
            ));
        }
        if self.chunk_bytes == 0 {
            return Err(BenchError::InvalidConfig(
                "chunk bytes must be greater than zero".into(),
            ));
        }
        if self.rollback_every == 0 {
            return Err(BenchError::InvalidConfig(
                "rollback-every must be greater than zero".into(),
            ));
        }
        if self.snapshot_samples == 0 {
            return Err(BenchError::InvalidConfig(
                "snapshot-samples must be greater than zero".into(),
            ));
        }
        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq)]
struct ContractBenchReport {
    seed: u64,
    actors: usize,
    rounds: usize,
    hash_inclusive: bool,
    total_changes: usize,
    committed_semantic_ops: usize,
    remote_apply_deliveries: usize,
    accepted_changes: usize,
    pending_observations: usize,
    rollback_attempts: usize,
    rejected_transactions: usize,
    replay_permutations: usize,
    elapsed_ms: f64,
    ops_per_second: f64,
    commit_latency: LatencySummary,
    apply_latency: LatencySummary,
    rollback_latency: LatencySummary,
    replay_latency: LatencySummary,
    snapshot_latency: LatencySummary,
    snapshot_bytes: usize,
    visible_text_scalars: usize,
    table_rows: usize,
    chart_points: usize,
    comment_range: (usize, usize),
    final_state_hash: KernelStateHash,
}

impl ContractBenchReport {
    fn summary_lines(&self) -> Vec<String> {
        vec![
            "ArcaNine contract bench: mixed".into(),
            "valid: true".into(),
            format!("seed: {}", self.seed),
            format!("actors: {}", self.actors),
            format!("rounds: {}", self.rounds),
            format!("hash_inclusive: {}", self.hash_inclusive),
            format!("total_changes: {}", self.total_changes),
            format!("committed_semantic_ops: {}", self.committed_semantic_ops),
            format!("remote_apply_deliveries: {}", self.remote_apply_deliveries),
            format!("accepted_changes: {}", self.accepted_changes),
            format!("pending_observations: {}", self.pending_observations),
            format!("rollback_attempts: {}", self.rollback_attempts),
            format!("rejected_transactions: {}", self.rejected_transactions),
            format!("replay_permutations: {}", self.replay_permutations),
            format!("elapsed_ms: {:.3}", self.elapsed_ms),
            format!("ops_sec: {:.2}", self.ops_per_second),
            self.commit_latency.format("commit_latency_ms"),
            self.apply_latency.format("apply_latency_ms"),
            self.rollback_latency.format("rollback_latency_ms"),
            self.replay_latency.format("replay_latency_ms"),
            self.snapshot_latency.format("snapshot_latency_ms"),
            format!("snapshot_bytes: {}", self.snapshot_bytes),
            format!("visible_text_scalars: {}", self.visible_text_scalars),
            format!("table_rows: {}", self.table_rows),
            format!("chart_points: {}", self.chart_points),
            format!(
                "comment_range: {}..{}",
                self.comment_range.0, self.comment_range.1
            ),
            format!("final_state_hash: {}", self.final_state_hash),
        ]
    }

    fn summary(&self) -> String {
        self.summary_lines().join("\n")
    }
}

#[derive(Debug, Clone, PartialEq)]
struct LatencySummary {
    count: usize,
    p50_ms: Option<f64>,
    p95_ms: Option<f64>,
    p99_ms: Option<f64>,
}

impl LatencySummary {
    fn from_nanos(values: &[u128]) -> Self {
        let mut sorted = values.to_vec();
        sorted.sort_unstable();
        Self {
            count: sorted.len(),
            p50_ms: percentile_ms(&sorted, 50),
            p95_ms: percentile_ms(&sorted, 95),
            p99_ms: percentile_ms(&sorted, 99),
        }
    }

    fn format(&self, label: &str) -> String {
        match (self.p50_ms, self.p95_ms, self.p99_ms) {
            (Some(p50), Some(p95), Some(p99)) => format!(
                "{label}: count={} p50={p50:.3} p95={p95:.3} p99={p99:.3}",
                self.count
            ),
            _ => format!("{label}: count=0 p50=n/a p95=n/a p99=n/a"),
        }
    }
}

fn run_contract_bench(config: ContractBenchConfig) -> BenchResult<ContractBenchReport> {
    config.validate()?;
    let ids = BenchIds::new(config.seed, config.actors)?;
    let mut rng = DeterministicRng::new(config.seed ^ 0x434f_4e54_5241_4354);
    let mut author = DocumentRuntime::new(ids.document_id, ids.scope_id, ids.actors[0]);
    let mut verifier = DocumentRuntime::new(ids.document_id, ids.scope_id, ids.verifier_actor);
    let mut changes = Vec::with_capacity(config.rounds + 1);
    let mut expected_text = SETUP_TEXT.to_string();
    let mut inserted_prefix_scalars = 0usize;
    let mut committed_semantic_ops = 0usize;
    let mut remote_apply_deliveries = 0usize;
    let mut accepted_changes = 0usize;
    let mut pending_observations = 0usize;
    let mut rollback_attempts = 0usize;
    let mut rejected_transactions = 0usize;
    let mut commit_latencies = Vec::with_capacity(config.rounds + 1);
    let mut apply_latencies = Vec::with_capacity(config.rounds + 1);
    let mut rollback_latencies = Vec::new();
    let mut replay_latencies = Vec::with_capacity(REPLAY_PERMUTATIONS);
    let started = Instant::now();

    let setup_commands = setup_commands(&author, &ids)?;
    committed_semantic_ops += setup_commands.len();
    let commit_started = Instant::now();
    let setup_change = measured_commit(
        &mut author,
        config.hash_inclusive,
        metadata("contract-setup"),
        &setup_commands,
    )?;
    commit_latencies.push(commit_started.elapsed().as_nanos());
    let apply_started = Instant::now();
    let (accepted, pending) = measured_apply(&mut verifier, config.hash_inclusive, &setup_change)?;
    apply_latencies.push(apply_started.elapsed().as_nanos());
    remote_apply_deliveries += 1;
    accepted_changes += accepted;
    pending_observations += pending;
    changes.push(setup_change);

    for round in 0..config.rounds {
        let actor_index = rng.next_usize(config.actors);
        author.set_actor(ids.actors[actor_index]);
        let payload = bench_payload(&mut rng, "contract", actor_index, round, config.chunk_bytes);
        let payload_scalars = payload.chars().count();
        let row_id = format!("row-{:06}", round + 1);
        let score = (rng.next_u64() % 100_000) as i64;
        let commands = vec![
            Command::InsertText {
                text_id: ids.text_id,
                scalar_index: 0,
                text: payload.clone(),
            },
            sugar::set_dataset_cell_command(
                ids.dataset_id,
                &row_id,
                "name",
                &DatasetCellValue::Text(format!("Actor {actor_index} round {round}")),
            )?,
            sugar::set_dataset_cell_command(
                ids.dataset_id,
                &row_id,
                "score",
                &DatasetCellValue::Int(score),
            )?,
        ];
        committed_semantic_ops += commands.len();

        let commit_started = Instant::now();
        let committed_change = measured_commit(
            &mut author,
            config.hash_inclusive,
            metadata("contract-round"),
            &commands,
        )?;
        commit_latencies.push(commit_started.elapsed().as_nanos());
        expected_text.insert_str(0, &payload);
        inserted_prefix_scalars += payload_scalars;

        let apply_started = Instant::now();
        let (accepted, pending) =
            measured_apply(&mut verifier, config.hash_inclusive, &committed_change)?;
        apply_latencies.push(apply_started.elapsed().as_nanos());
        remote_apply_deliveries += 1;
        accepted_changes += accepted;
        pending_observations += pending;
        changes.push(committed_change);

        if (round + 1) % config.rollback_every == 0 {
            rollback_attempts += 1;
            let before_text = author.visible_text(ids.text_id);
            let before_hash = author.state_hash()?;
            let invalid_start = before_text.chars().count() + 10_000;
            let rollback_started = Instant::now();
            let failed = author.transact_deferred_hash(
                metadata("contract-rollback-probe"),
                &[
                    Command::InsertText {
                        text_id: ids.text_id,
                        scalar_index: 0,
                        text: "must-not-survive".into(),
                    },
                    Command::DeleteText {
                        text_id: ids.text_id,
                        start_scalar: invalid_start,
                        end_scalar: invalid_start + 1,
                    },
                ],
            );
            rollback_latencies.push(rollback_started.elapsed().as_nanos());
            ensure(
                failed.is_err(),
                "rollback probe must reject the invalid transaction",
            )?;
            rejected_transactions += 1;
            ensure(
                author.visible_text(ids.text_id) == before_text,
                "rollback probe must not alter visible text",
            )?;
            ensure(
                author.state_hash()? == before_hash,
                "rollback probe must preserve the canonical state hash",
            )?;
        }
    }

    let expected_rows = config.rounds + 1;
    let expected_comment_range = (
        inserted_prefix_scalars + COMMENT_ANCHOR_START,
        inserted_prefix_scalars + COMMENT_ANCHOR_END,
    );
    let final_state_hash = author.state_hash()?;
    validate_contract_state(
        "author",
        &author,
        &ids,
        &expected_text,
        expected_comment_range,
        expected_rows,
        Some(final_state_hash),
    )?;
    validate_contract_state(
        "verifier",
        &verifier,
        &ids,
        &expected_text,
        expected_comment_range,
        expected_rows,
        Some(final_state_hash),
    )?;

    for order in replay_orders(changes.len(), config.seed) {
        let replay_started = Instant::now();
        let replay = run_replay_order(
            &ids,
            &changes,
            &order,
            config.hash_inclusive,
            ReplayExpectation {
                text: &expected_text,
                comment_range: expected_comment_range,
                rows: expected_rows,
                hash: final_state_hash,
            },
        )?;
        replay_latencies.push(replay_started.elapsed().as_nanos());
        remote_apply_deliveries += replay.deliveries;
        accepted_changes += replay.accepted_changes;
        pending_observations += replay.pending_observations;
    }

    let mut snapshot_latencies = Vec::with_capacity(config.snapshot_samples);
    let mut snapshot_bytes = Vec::new();
    for _ in 0..config.snapshot_samples {
        let snapshot_started = Instant::now();
        snapshot_bytes = author.current_snapshot().snapshot_blob_bytes()?;
        snapshot_latencies.push(snapshot_started.elapsed().as_nanos());
    }
    let snapshot = Snapshot::decode_canonical(&snapshot_bytes)?;
    let restored = DocumentRuntime::from_snapshot(snapshot, ids.snapshot_actor)?;
    validate_contract_state(
        "restored",
        &restored,
        &ids,
        &expected_text,
        expected_comment_range,
        expected_rows,
        Some(final_state_hash),
    )?;

    let elapsed_nanos = started.elapsed().as_nanos();
    let elapsed_seconds = elapsed_nanos as f64 / 1_000_000_000.0;
    let total_ops =
        committed_semantic_ops + remote_apply_deliveries + rollback_attempts + REPLAY_PERMUTATIONS;
    let ops_per_second = if elapsed_seconds > 0.0 {
        total_ops as f64 / elapsed_seconds
    } else {
        0.0
    };

    Ok(ContractBenchReport {
        seed: config.seed,
        actors: config.actors,
        rounds: config.rounds,
        hash_inclusive: config.hash_inclusive,
        total_changes: changes.len(),
        committed_semantic_ops,
        remote_apply_deliveries,
        accepted_changes,
        pending_observations,
        rollback_attempts,
        rejected_transactions,
        replay_permutations: REPLAY_PERMUTATIONS,
        elapsed_ms: elapsed_nanos as f64 / 1_000_000.0,
        ops_per_second,
        commit_latency: LatencySummary::from_nanos(&commit_latencies),
        apply_latency: LatencySummary::from_nanos(&apply_latencies),
        rollback_latency: LatencySummary::from_nanos(&rollback_latencies),
        replay_latency: LatencySummary::from_nanos(&replay_latencies),
        snapshot_latency: LatencySummary::from_nanos(&snapshot_latencies),
        snapshot_bytes: snapshot_bytes.len(),
        visible_text_scalars: expected_text.chars().count(),
        table_rows: expected_rows,
        chart_points: expected_rows,
        comment_range: expected_comment_range,
        final_state_hash,
    })
}

/// Commit a transaction, measuring through the hash-inclusive public API when
/// requested so reported commit latency includes the SPEC-006 state-hash cost.
fn measured_commit(
    runtime: &mut DocumentRuntime,
    hash_inclusive: bool,
    metadata: TransactionMetadata,
    commands: &[Command],
) -> Result<Vec<u8>, CollabError> {
    Ok(if hash_inclusive {
        runtime.transact(metadata, commands)?.outbound_change
    } else {
        runtime
            .transact_deferred_hash(metadata, commands)?
            .outbound_change
    })
}

/// Apply a remote change, measuring through the hash-inclusive, patch-emitting
/// public API when requested. Returns (accepted_changes, pending_changes).
fn measured_apply(
    runtime: &mut DocumentRuntime,
    hash_inclusive: bool,
    change: &[u8],
) -> Result<(usize, usize), CollabError> {
    Ok(if hash_inclusive {
        let applied = runtime.apply_change(change)?;
        (applied.accepted_changes, applied.pending_changes)
    } else {
        let applied = runtime.apply_change_silent_deferred_hash(change)?;
        (applied.accepted_changes, applied.pending_changes)
    })
}

/// The commands of the setup change, as generic commands: a paragraph is `CreateComponent` of
/// `core.paragraph@1` and then `AttachComponent` of the component that the creation derived, and
/// the dataset, the views, and the cells are `CreateComponent` and `SetField` commands. The
/// commands that name a created identity take the derived identities of `ids` (ADR-0022 decision
/// 2.1), which the probe of [`derive_setup_ids`] reported for the same commands in the same order.
fn setup_commands(runtime: &DocumentRuntime, ids: &BenchIds) -> Result<Vec<Command>, CollabError> {
    Ok(vec![
        sugar::create_text_block_command(runtime, TextBlockKind::Paragraph)?,
        Command::AttachComponent {
            component_id: ids.block_id,
            target: PlacementTarget::ScopeRoot,
            before: BlockRef::Start,
            after: BlockRef::End,
        },
        Command::InsertText {
            text_id: ids.text_id,
            scalar_index: 0,
            text: SETUP_TEXT.into(),
        },
        setup_comment_command(ids.text_id),
        sugar::create_dataset_command(runtime, &dataset_fields())?,
        sugar::create_table_view_command(runtime, ids.dataset_id)?,
        sugar::create_chart_view_command(runtime, ids.dataset_id, "name", "score")?,
        sugar::set_dataset_cell_command(
            ids.dataset_id,
            "row-000000",
            "name",
            &DatasetCellValue::Text("Seed".into()),
        )?,
        sugar::set_dataset_cell_command(
            ids.dataset_id,
            "row-000000",
            "score",
            &DatasetCellValue::Int(1),
        )?,
    ])
}

fn setup_comment_command(text_id: TextId) -> Command {
    Command::CreateTextComment {
        text_id,
        start_scalar: COMMENT_ANCHOR_START,
        end_scalar: COMMENT_ANCHOR_END,
        body: "Contract benchmark anchor".into(),
        created_by: MetadataValue::Text("arcanine-contract-bench".into()),
        quoted_context: Some("anchor".into()),
    }
}

fn dataset_fields() -> Vec<DatasetField> {
    vec![
        DatasetField {
            field_id: "name".into(),
            field_type: DatasetFieldType::Text,
        },
        DatasetField {
            field_id: "score".into(),
            field_type: DatasetFieldType::Int,
        },
    ]
}

#[derive(Debug, Clone)]
struct ReplayResult {
    deliveries: usize,
    accepted_changes: usize,
    pending_observations: usize,
}

/// Expected converged document outcome shared by every replay order.
struct ReplayExpectation<'a> {
    text: &'a str,
    comment_range: (usize, usize),
    rows: usize,
    hash: KernelStateHash,
}

fn run_replay_order(
    ids: &BenchIds,
    changes: &[Vec<u8>],
    order: &[usize],
    hash_inclusive: bool,
    expected: ReplayExpectation<'_>,
) -> BenchResult<ReplayResult> {
    let mut runtime = DocumentRuntime::new(ids.document_id, ids.scope_id, ids.replay_actor);
    let mut accepted_changes = 0usize;
    let mut pending_observations = 0usize;
    for &index in order {
        let (accepted, pending) = measured_apply(&mut runtime, hash_inclusive, &changes[index])?;
        accepted_changes += accepted;
        pending_observations += pending;
    }
    validate_contract_state(
        "replay",
        &runtime,
        ids,
        expected.text,
        expected.comment_range,
        expected.rows,
        Some(expected.hash),
    )?;
    Ok(ReplayResult {
        deliveries: order.len(),
        accepted_changes,
        pending_observations,
    })
}

fn validate_contract_state(
    label: &str,
    runtime: &DocumentRuntime,
    ids: &BenchIds,
    expected_text: &str,
    expected_comment_range: (usize, usize),
    expected_rows: usize,
    expected_hash: Option<KernelStateHash>,
) -> BenchResult<()> {
    ensure(
        runtime.visible_text(ids.text_id) == expected_text,
        format!("{label} visible text must match deterministic operations"),
    )?;
    ensure(
        runtime.resolve_comment_range(ids.comment_id)? == expected_comment_range,
        format!("{label} comment anchor must move with prefix insertions"),
    )?;
    let table = runtime.table_projection(ids.table_id)?;
    ensure(
        table.rows.len() == expected_rows,
        format!("{label} table projection must expose every dataset row"),
    )?;
    let chart = runtime.chart_projection(ids.chart_id)?;
    ensure(
        chart.points.len() == expected_rows,
        format!("{label} chart projection must expose every numeric dataset row"),
    )?;
    if let Some(expected_hash) = expected_hash {
        ensure(
            runtime.state_hash()? == expected_hash,
            format!("{label} canonical state hash must converge"),
        )?;
    }
    Ok(())
}

fn replay_orders(change_count: usize, seed: u64) -> Vec<Vec<usize>> {
    let sequential = (0..change_count).collect::<Vec<_>>();
    let reverse = (0..change_count).rev().collect::<Vec<_>>();
    let mut shuffled = (0..change_count).collect::<Vec<_>>();
    let mut rng = DeterministicRng::new(seed ^ 0x5245_504c_4159_4f52);
    for index in (1..shuffled.len()).rev() {
        let swap_index = rng.next_usize(index + 1);
        shuffled.swap(index, swap_index);
    }
    vec![sequential, reverse, shuffled]
}

fn parse_contract_bench_args<I, S>(args: I) -> BenchResult<ContractBenchConfig>
where
    I: IntoIterator<Item = S>,
    S: Into<String>,
{
    let mut config = ContractBenchConfig::default();
    let mut args = args.into_iter().map(Into::into);
    while let Some(flag) = args.next() {
        if flag == "--hash-inclusive" {
            config.hash_inclusive = true;
            continue;
        }
        let value = args
            .next()
            .ok_or_else(|| BenchError::InvalidArgs(format!("missing value for option `{flag}`")))?;
        match flag.as_str() {
            "--actors" => config.actors = parse_usize_arg("--actors", &value)?,
            "--rounds" => config.rounds = parse_usize_arg("--rounds", &value)?,
            "--seed" => config.seed = parse_u64_arg("--seed", &value)?,
            "--chunk-bytes" => config.chunk_bytes = parse_usize_arg("--chunk-bytes", &value)?,
            "--rollback-every" => {
                config.rollback_every = parse_usize_arg("--rollback-every", &value)?
            }
            "--snapshot-samples" => {
                config.snapshot_samples = parse_usize_arg("--snapshot-samples", &value)?
            }
            other => return Err(BenchError::InvalidArgs(format!("unknown option `{other}`"))),
        }
    }
    config.validate()?;
    Ok(config)
}

fn contract_bench_usage() -> &'static str {
    "Usage: arcanine-contract-bench [--actors N] [--rounds N] [--seed N] [--chunk-bytes N] [--rollback-every N] [--hash-inclusive] [--snapshot-samples N]\n\
     --hash-inclusive measures commit/apply through the public state-hash-bearing APIs (real SPEC-006 contract cost).\n\
     For representative numbers, build with --release (cargo run --release -p collab-debugger --bin arcanine-contract-bench).\n\
     Example: arcanine-contract-bench --actors 8 --rounds 1000 --seed 42 --hash-inclusive --snapshot-samples 16"
}

fn parse_usize_arg(name: &str, value: &str) -> BenchResult<usize> {
    value
        .parse::<usize>()
        .map_err(|_| BenchError::InvalidArgs(format!("option `{name}` expects a positive integer")))
}

fn parse_u64_arg(name: &str, value: &str) -> BenchResult<u64> {
    value
        .parse::<u64>()
        .map_err(|_| BenchError::InvalidArgs(format!("option `{name}` expects an integer seed")))
}

fn metadata(origin: &str) -> TransactionMetadata {
    TransactionMetadata {
        origin: origin.to_string(),
        ..TransactionMetadata::default()
    }
}

fn ensure(condition: bool, message: impl Into<String>) -> BenchResult<()> {
    if condition {
        Ok(())
    } else {
        Err(BenchError::Assertion(message.into()))
    }
}

fn percentile_ms(sorted_nanos: &[u128], percentile: usize) -> Option<f64> {
    if sorted_nanos.is_empty() {
        return None;
    }
    let index = ((sorted_nanos.len() * percentile).div_ceil(100)).saturating_sub(1);
    Some(sorted_nanos[index] as f64 / 1_000_000.0)
}

#[derive(Debug, Clone)]
struct BenchIds {
    document_id: DocumentId,
    scope_id: ScopeId,
    block_id: ComponentId,
    text_id: TextId,
    dataset_id: ComponentId,
    table_id: ComponentId,
    chart_id: ComponentId,
    comment_id: CommentId,
    actors: Vec<ActorId>,
    verifier_actor: ActorId,
    replay_actor: ActorId,
    snapshot_actor: ActorId,
}

impl BenchIds {
    fn new(seed: u64, actor_count: usize) -> Result<Self, CollabError> {
        let document_id = DocumentId::from_bytes(id_bytes(seed, 0x444f_4355_4d45_4e54, 0));
        let scope_id = ScopeId::from_bytes(id_bytes(seed, 0x5343_4f50_455f_4944, 0));
        let actors: Vec<ActorId> = (0..actor_count)
            .map(|index| ActorId::from_bytes(id_bytes(seed, 0x4143_544f_525f_4944, index)))
            .collect();
        let derived = derive_setup_ids(document_id, scope_id, actors[0])?;
        Ok(Self {
            document_id,
            scope_id,
            block_id: derived.block_id,
            text_id: derived.text_id,
            dataset_id: derived.dataset_id,
            table_id: derived.table_id,
            chart_id: derived.chart_id,
            comment_id: derived.comment_id,
            actors,
            verifier_actor: ActorId::from_bytes(id_bytes(seed, 0x5645_5249_4659_4944, 0)),
            replay_actor: ActorId::from_bytes(id_bytes(seed, 0x5245_504c_4159_4944, 0)),
            snapshot_actor: ActorId::from_bytes(id_bytes(seed, 0x534e_4150_4143_544f, 0)),
        })
    }
}

/// The identities that the setup change creates.
struct DerivedSetupIds {
    block_id: ComponentId,
    text_id: TextId,
    comment_id: CommentId,
    dataset_id: ComponentId,
    table_id: ComponentId,
    chart_id: ComponentId,
}

/// The component created first by a creating step (ADR-0022 decision 2.1).
fn created_component(result: &CommandResult) -> Result<ComponentId, CollabError> {
    match result.created.first() {
        Some(CreatedIdentity::Component(component_id)) => Ok(*component_id),
        _ => Err(CollabError::Structural(
            "a creating step reports its component first".into(),
        )),
    }
}

/// The owned text that a creating step reports after its component.
fn created_text(result: &CommandResult) -> Result<TextId, CollabError> {
    result
        .created
        .iter()
        .find_map(|identity| match identity {
            CreatedIdentity::Text(text_id) => Some(*text_id),
            _ => None,
        })
        .ok_or_else(|| {
            CollabError::Structural("a paragraph creation reports its owned text".into())
        })
}

/// The derived identities of the setup change (ADR-0022 decision 2.1). They are functions of the
/// creating operations, so a probe transaction on a scratch runtime of the same actor, which
/// executes the same creating commands in the same order as `setup_commands`, reports the
/// identities that the setup change will derive; the probe is aborted.
fn derive_setup_ids(
    document_id: DocumentId,
    scope_id: ScopeId,
    actor: ActorId,
) -> Result<DerivedSetupIds, CollabError> {
    let mut probe = DocumentRuntime::new(document_id, scope_id, actor);
    let handle = probe.begin_transaction(TransactionMetadata::default())?;
    let create_block = sugar::create_text_block_command(&probe, TextBlockKind::Paragraph)?;
    let created = probe.execute(handle, create_block)?;
    let block_id = created_component(&created)?;
    let text_id = created_text(&created)?;
    probe.execute(
        handle,
        Command::AttachComponent {
            component_id: block_id,
            target: PlacementTarget::ScopeRoot,
            before: BlockRef::Start,
            after: BlockRef::End,
        },
    )?;
    probe.execute(
        handle,
        Command::InsertText {
            text_id,
            scalar_index: 0,
            text: SETUP_TEXT.into(),
        },
    )?;
    let comment_id = match probe
        .execute(handle, setup_comment_command(text_id))?
        .created
        .first()
    {
        Some(CreatedIdentity::Comment(comment_id)) => *comment_id,
        _ => {
            return Err(CollabError::Structural(
                "a comment creation reports its identity".into(),
            ))
        }
    };
    let create_dataset = sugar::create_dataset_command(&probe, &dataset_fields())?;
    let dataset_id = created_component(&probe.execute(handle, create_dataset)?)?;
    let create_table = sugar::create_table_view_command(&probe, dataset_id)?;
    let table_id = created_component(&probe.execute(handle, create_table)?)?;
    let create_chart = sugar::create_chart_view_command(&probe, dataset_id, "name", "score")?;
    let chart_id = created_component(&probe.execute(handle, create_chart)?)?;
    probe.abort(handle)?;
    Ok(DerivedSetupIds {
        block_id,
        text_id,
        comment_id,
        dataset_id,
        table_id,
        chart_id,
    })
}

#[derive(Debug, Clone)]
struct DeterministicRng {
    state: u64,
}

impl DeterministicRng {
    fn new(seed: u64) -> Self {
        Self { state: seed }
    }

    fn next_u64(&mut self) -> u64 {
        self.state = self.state.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut value = self.state;
        value = (value ^ (value >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        value = (value ^ (value >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        value ^ (value >> 31)
    }

    fn next_usize(&mut self, upper_bound: usize) -> usize {
        debug_assert!(upper_bound > 0);
        (self.next_u64() % upper_bound as u64) as usize
    }
}

fn id_bytes(seed: u64, tag: u64, index: usize) -> [u8; 16] {
    let mut rng =
        DeterministicRng::new(seed ^ tag ^ (index as u64).wrapping_mul(0xd6e8_feb8_6659_fd93));
    let mut bytes = [0u8; 16];
    bytes[..8].copy_from_slice(&rng.next_u64().to_be_bytes());
    bytes[8..].copy_from_slice(&rng.next_u64().to_be_bytes());
    bytes
}

fn bench_payload(
    rng: &mut DeterministicRng,
    prefix: &str,
    actor_index: usize,
    round: usize,
    minimum_bytes: usize,
) -> String {
    let mut payload = format!(
        "{prefix}:{actor_index:04}:{round:08}:{:016x};",
        rng.next_u64()
    );
    while payload.len() < minimum_bytes {
        payload.push_str(&format!("{:016x};", rng.next_u64()));
    }
    payload.push('\n');
    payload
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn contract_bench_validates_small_mixed_document() {
        let report = run_contract_bench(ContractBenchConfig {
            actors: 2,
            rounds: 4,
            seed: 42,
            chunk_bytes: 24,
            rollback_every: 2,
            hash_inclusive: false,
            snapshot_samples: 1,
        })
        .unwrap();
        assert_eq!(report.total_changes, 5);
        assert_eq!(report.rollback_attempts, 2);
        assert_eq!(report.rejected_transactions, 2);
        assert_eq!(report.replay_permutations, 3);
        assert_eq!(report.table_rows, 5);
        assert_eq!(report.chart_points, 5);
        assert!(report.pending_observations > 0);
        assert!(report.summary().contains("ArcaNine contract bench: mixed"));
        assert!(report.summary().contains("hash_inclusive: false"));
        assert!(report.summary().contains("final_state_hash"));
    }

    #[test]
    fn contract_bench_hash_inclusive_matches_deferred_state() {
        let base = ContractBenchConfig {
            actors: 2,
            rounds: 4,
            seed: 42,
            chunk_bytes: 24,
            rollback_every: 2,
            hash_inclusive: false,
            snapshot_samples: 3,
        };
        let deferred = run_contract_bench(base.clone()).unwrap();
        let hash_inclusive = run_contract_bench(ContractBenchConfig {
            hash_inclusive: true,
            ..base
        })
        .unwrap();
        // Switching measurement mode must not change the canonical contract.
        assert_eq!(deferred.final_state_hash, hash_inclusive.final_state_hash);
        assert_eq!(deferred.total_changes, hash_inclusive.total_changes);
        assert_eq!(deferred.accepted_changes, hash_inclusive.accepted_changes);
        assert_eq!(deferred.snapshot_bytes, hash_inclusive.snapshot_bytes);
        assert_eq!(hash_inclusive.snapshot_latency.count, 3);
        assert!(hash_inclusive.summary().contains("hash_inclusive: true"));
    }

    #[test]
    fn contract_bench_arg_parser_accepts_requested_shape() {
        let config = parse_contract_bench_args([
            "--actors",
            "8",
            "--rounds",
            "1000",
            "--seed",
            "42",
            "--rollback-every",
            "25",
        ])
        .unwrap();
        assert_eq!(config.actors, 8);
        assert_eq!(config.rounds, 1_000);
        assert_eq!(config.seed, 42);
        assert_eq!(config.rollback_every, 25);
        assert!(!config.hash_inclusive);
        assert_eq!(config.snapshot_samples, 1);
    }

    #[test]
    fn contract_bench_arg_parser_accepts_hash_inclusive_and_samples() {
        let config = parse_contract_bench_args([
            "--hash-inclusive",
            "--snapshot-samples",
            "16",
            "--rounds",
            "10",
        ])
        .unwrap();
        assert!(config.hash_inclusive);
        assert_eq!(config.snapshot_samples, 16);
        assert_eq!(config.rounds, 10);
    }
}
