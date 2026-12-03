use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::Mutex,
    thread,
    time::Instant,
};

use collab_provider::{
    DurableDocumentStore, FileSystemProvider, MemoryProvider, PostgresProvider, ProviderError,
};
use collab_relay::{RelayError, RelayRoom, RelayRoomConfig};
use collab_runtime::sugar::{self, TextBlockKind};
use collab_runtime::DocumentRuntime;
use collab_snapshot::Snapshot;
use collab_types::{
    ActorId, ChangeId, ChartPoint, CollabError, Command, ComponentId, CreatedIdentity,
    DatasetCellValue, DatasetField, DatasetFieldType, DocumentId, KernelStateHash, MetadataValue,
    OperationId, ScopeId, TextId, TransactionMetadata,
};

pub type ReplayResult<T> = std::result::Result<T, ReplayError>;
pub type StressResult<T> = std::result::Result<T, StressError>;

pub const HACKATHON_DEMO_STEPS: [&str; 9] = [
    "Open from snapshot",
    "Local edit without network wait",
    "Second replica receives fan-out",
    "Offline same-position edits",
    "Reconnect convergence",
    "Comment anchor moves",
    "Dataset table chart update",
    "Provider recovery parity",
    "AI actor selective undo",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReplayError {
    Runtime(String),
    Relay(String),
    Provider(String),
    Assertion(String),
}

impl std::fmt::Display for ReplayError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Runtime(message) => write!(formatter, "runtime error: {message}"),
            Self::Relay(message) => write!(formatter, "relay error: {message}"),
            Self::Provider(message) => write!(formatter, "provider error: {message}"),
            Self::Assertion(message) => write!(formatter, "replay assertion failed: {message}"),
        }
    }
}

impl std::error::Error for ReplayError {}

impl From<CollabError> for ReplayError {
    fn from(error: CollabError) -> Self {
        Self::Runtime(error.to_string())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StressError {
    Runtime(String),
    Relay(String),
    Provider(String),
    Assertion(String),
    InvalidConfig(String),
    InvalidArgs(String),
}

impl std::fmt::Display for StressError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Runtime(message) => write!(formatter, "runtime error: {message}"),
            Self::Relay(message) => write!(formatter, "relay error: {message}"),
            Self::Provider(message) => write!(formatter, "provider error: {message}"),
            Self::Assertion(message) => write!(formatter, "stress assertion failed: {message}"),
            Self::InvalidConfig(message) => write!(formatter, "invalid stress config: {message}"),
            Self::InvalidArgs(message) => write!(formatter, "invalid stress arguments: {message}"),
        }
    }
}

impl std::error::Error for StressError {}

impl From<CollabError> for StressError {
    fn from(error: CollabError) -> Self {
        Self::Runtime(error.to_string())
    }
}

impl From<RelayError> for StressError {
    fn from(error: RelayError) -> Self {
        Self::Relay(format!("{error:?}"))
    }
}

impl From<ProviderError> for StressError {
    fn from(error: ProviderError) -> Self {
        Self::Provider(format!("{error:?}"))
    }
}

impl From<RelayError> for ReplayError {
    fn from(error: RelayError) -> Self {
        Self::Relay(format!("{error:?}"))
    }
}

impl From<ProviderError> for ReplayError {
    fn from(error: ProviderError) -> Self {
        Self::Provider(format!("{error:?}"))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplayReport {
    pub steps: Vec<ReplayStepReport>,
    pub final_state_hash: KernelStateHash,
    pub memory_provider_hash: KernelStateHash,
    pub filesystem_provider_hash: KernelStateHash,
    pub postgres_provider_hash: Option<KernelStateHash>,
}

impl ReplayReport {
    pub fn assert_complete_hackathon_replay(&self) -> ReplayResult<()> {
        ensure(
            self.steps.len() == HACKATHON_DEMO_STEPS.len(),
            "replay did not emit every hackathon demo step",
        )?;
        for (index, expected_name) in HACKATHON_DEMO_STEPS.iter().enumerate() {
            let step = &self.steps[index];
            ensure(
                step.demo_step == index + 1,
                "replay emitted a demo step out of order",
            )?;
            ensure(
                step.name == *expected_name,
                "replay emitted an unexpected demo step name",
            )?;
            ensure(
                !step.assertions.is_empty(),
                "replay step has no backing assertions",
            )?;
        }
        ensure(
            self.memory_provider_hash == self.filesystem_provider_hash,
            "memory and filesystem providers diverged",
        )?;
        if let Some(postgres_hash) = self.postgres_provider_hash {
            ensure(
                self.memory_provider_hash == postgres_hash,
                "memory and PostgreSQL providers diverged",
            )?;
        }
        Ok(())
    }

    pub fn summary_lines(&self) -> Vec<String> {
        let mut lines = vec![format!(
            "ArcaNine deterministic replay: {} steps",
            self.steps.len()
        )];
        for step in &self.steps {
            let hash = step
                .state_hash
                .map(short_hash)
                .unwrap_or_else(|| "no-state".to_string());
            lines.push(format!(
                "{}. {}: ok, hash={}, durable={}, fanout={}",
                step.demo_step,
                step.name,
                hash,
                step.durable_ids.len(),
                step.fanout_count
            ));
        }
        lines.push(format!(
            "memory provider hash: {}",
            short_hash(self.memory_provider_hash)
        ));
        lines.push(format!(
            "filesystem provider hash: {}",
            short_hash(self.filesystem_provider_hash)
        ));
        if let Some(postgres_hash) = self.postgres_provider_hash {
            lines.push(format!(
                "postgres provider hash: {}",
                short_hash(postgres_hash)
            ));
        }
        lines.push(format!(
            "final state hash: {}",
            short_hash(self.final_state_hash)
        ));
        lines
    }

    pub fn summary(&self) -> String {
        self.summary_lines().join("\n")
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ReplayStepReport {
    pub demo_step: usize,
    pub name: String,
    pub assertions: Vec<String>,
    pub state_hash: Option<KernelStateHash>,
    pub durable_ids: Vec<ChangeId>,
    pub fanout_count: usize,
}

pub fn run_hackathon_replay(filesystem_root: impl AsRef<Path>) -> ReplayResult<ReplayReport> {
    let mut steps = Vec::new();

    replay_snapshot_open(&mut steps)?;
    replay_local_edit_and_fanout(&mut steps)?;
    replay_offline_reconnect_convergence(&mut steps)?;
    replay_comment_anchor(&mut steps)?;
    replay_dataset_views(&mut steps)?;
    let (memory_provider_hash, filesystem_provider_hash, postgres_provider_hash) =
        replay_provider_recovery(filesystem_root.as_ref(), &mut steps)?;
    let final_state_hash = replay_ai_selective_undo(&mut steps)?;

    let report = ReplayReport {
        steps,
        final_state_hash,
        memory_provider_hash,
        filesystem_provider_hash,
        postgres_provider_hash,
    };
    report.assert_complete_hackathon_replay()?;
    Ok(report)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StressScenario {
    Text,
    Snapshot,
    Relay,
    // The same deterministic edit trace as `text`, driven through a yrs
    // (Yjs-in-Rust) Doc/Text pair: the humility/marketing baseline for raw
    // insert throughput and serialized state size, deliberately separate from
    // the ArcaNine contract cost that `text --hash-inclusive` measures.
    YjsText,
    // rooms x producers x provider axes: independent relay rooms driven by
    // concurrent producer threads, submit-only measurement. Mutation stays
    // contractually serial per (DocumentId, ScopeId); this scenario measures
    // contention inside a room and scaling between rooms, never within one.
    RelayConcurrent,
    // Server cold start (RelayRoom::recover) and late-joiner bootstrap
    // latencies over a provider populated with a deterministic history.
    ColdStart,
}

impl StressScenario {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::Snapshot => "snapshot",
            Self::Relay => "relay",
            Self::YjsText => "yjs-text",
            Self::RelayConcurrent => "relay-concurrent",
            Self::ColdStart => "cold-start",
        }
    }

    pub fn parse(value: &str) -> StressResult<Self> {
        match value {
            "text" => Ok(Self::Text),
            "snapshot" => Ok(Self::Snapshot),
            "relay" => Ok(Self::Relay),
            "yjs-text" => Ok(Self::YjsText),
            "relay-concurrent" => Ok(Self::RelayConcurrent),
            "cold-start" => Ok(Self::ColdStart),
            other => Err(StressError::InvalidArgs(format!(
                "unknown scenario `{other}`; expected text, snapshot, relay, yjs-text, \
                 relay-concurrent, or cold-start"
            ))),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProviderBackend {
    Memory,
    Filesystem,
    Postgres,
}

impl ProviderBackend {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Memory => "memory",
            Self::Filesystem => "filesystem",
            Self::Postgres => "postgres",
        }
    }

    pub fn parse(value: &str) -> StressResult<Self> {
        match value {
            "memory" => Ok(Self::Memory),
            "filesystem" => Ok(Self::Filesystem),
            "postgres" => Ok(Self::Postgres),
            other => Err(StressError::InvalidArgs(format!(
                "unknown provider `{other}`; expected memory, filesystem, or postgres"
            ))),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StressConfig {
    pub scenario: StressScenario,
    pub actors: usize,
    pub changes: usize,
    pub seed: u64,
    pub chunk_bytes: usize,
    // When true, commit/apply latency is measured through the hash-inclusive
    // public APIs (transact / apply_change) that include the frozen SPEC-006
    // state-hash cost. The default (false) keeps the deferred-hash mutation
    // baseline, which is the fair comparison against raw text CRDTs.
    pub hash_inclusive: bool,
    // Number of final canonical snapshot/hash samples for the snapshot latency
    // distribution. A single sample is noisy; multiple samples expose a stable
    // p50/p95/p99.
    pub snapshot_samples: usize,
    // relay-concurrent: independent rooms driven simultaneously, each with its
    // own (DocumentId, ScopeId) pair and its own RelayRoom behind a mutex.
    pub rooms: usize,
    // relay-concurrent: concurrent producer threads per room; each producer
    // owns one actor and one text and submits its pre-generated change chain.
    // `changes` counts per producer for this scenario.
    pub producers: usize,
    // relay-concurrent / cold-start: durable provider backend behind the
    // room(s). Postgres requires ARCANINE_TEST_DATABASE_URL pointing at a
    // scratch database because the deterministic ids repeat across runs.
    pub provider: ProviderBackend,
    // relay-concurrent: all rooms share one provider instance (clone-shared
    // interior state) instead of one independent instance per room.
    pub shared_provider: bool,
    // cold-start: number of recover/joiner latency samples taken after the
    // one-time history build.
    pub cold_samples: usize,
    // cold-start: batch size for the history-build submits.
    pub build_batch: usize,
}

impl StressConfig {
    pub fn new(scenario: StressScenario) -> Self {
        Self {
            scenario,
            actors: 4,
            changes: 1_000,
            seed: 1,
            chunk_bytes: 32,
            hash_inclusive: false,
            snapshot_samples: 1,
            rooms: 1,
            producers: 1,
            provider: ProviderBackend::Memory,
            shared_provider: false,
            cold_samples: 3,
            build_batch: 256,
        }
    }

    pub fn validate(&self) -> StressResult<()> {
        if self.actors == 0 {
            return Err(StressError::InvalidConfig(
                "actors must be greater than zero".into(),
            ));
        }
        if self.changes == 0 {
            return Err(StressError::InvalidConfig(
                "changes must be greater than zero".into(),
            ));
        }
        if self.chunk_bytes == 0 {
            return Err(StressError::InvalidConfig(
                "chunk bytes must be greater than zero".into(),
            ));
        }
        if self.snapshot_samples == 0 {
            return Err(StressError::InvalidConfig(
                "snapshot samples must be greater than zero".into(),
            ));
        }
        if self.rooms == 0 || self.producers == 0 {
            return Err(StressError::InvalidConfig(
                "rooms and producers must be greater than zero".into(),
            ));
        }
        if self.rooms > MAX_ROOMS || self.producers > MAX_PRODUCERS_PER_ROOM {
            return Err(StressError::InvalidConfig(format!(
                "rooms are bounded at {MAX_ROOMS} and producers at {MAX_PRODUCERS_PER_ROOM}"
            )));
        }
        if self.rooms * self.producers > MAX_PRODUCER_THREADS {
            return Err(StressError::InvalidConfig(format!(
                "rooms x producers is bounded at {MAX_PRODUCER_THREADS} concurrent threads"
            )));
        }
        if self.cold_samples == 0 {
            return Err(StressError::InvalidConfig(
                "cold samples must be greater than zero".into(),
            ));
        }
        if self.build_batch == 0 {
            return Err(StressError::InvalidConfig(
                "build batch must be greater than zero".into(),
            ));
        }
        if self.hash_inclusive
            && matches!(
                self.scenario,
                StressScenario::RelayConcurrent | StressScenario::ColdStart
            )
        {
            return Err(StressError::InvalidConfig(
                "--hash-inclusive does not apply to relay-concurrent or cold-start".into(),
            ));
        }
        Ok(())
    }
}

// Producer identities are derived from (room, producer) through one flat
// index; the stride keeps every room's producer identities disjoint.
const PRODUCER_ID_STRIDE: usize = 4096;
const MAX_ROOMS: usize = 1024;
const MAX_PRODUCERS_PER_ROOM: usize = 1024;
// One OS thread exists per (room, producer) pair during the timed phase; the
// combined bound keeps a hostile flag combination from aborting on spawn.
const MAX_PRODUCER_THREADS: usize = 4096;

// The joiner and verifier read the change log with the same page shape the
// relay recovery path uses.
fn log_replay_page_limit() -> usize {
    RelayRoomConfig::default().recovery_page_limit
}

/// Commit a transaction, measuring through the hash-inclusive public API when
/// requested so reported commit latency includes the SPEC-006 state-hash cost.
fn stress_commit(
    runtime: &mut DocumentRuntime,
    hash_inclusive: bool,
    metadata: TransactionMetadata,
    commands: &[Command],
) -> StressResult<Vec<u8>> {
    Ok(if hash_inclusive {
        runtime.transact(metadata, commands)?.outbound_change
    } else {
        runtime
            .transact_deferred_hash(metadata, commands)?
            .outbound_change
    })
}

/// Apply a remote change, measuring through the hash-inclusive, patch-emitting
/// public API when requested. Returns accepted_changes.
fn stress_apply(
    runtime: &mut DocumentRuntime,
    hash_inclusive: bool,
    change: &[u8],
) -> StressResult<usize> {
    Ok(if hash_inclusive {
        runtime.apply_change(change)?.accepted_changes
    } else {
        runtime
            .apply_change_silent_deferred_hash(change)?
            .accepted_changes
    })
}

/// Take `samples` canonical snapshot measurements, returning the per-sample
/// latencies in nanoseconds and the final restorable snapshot blob.
fn sample_snapshot_latencies(
    runtime: &DocumentRuntime,
    samples: usize,
) -> StressResult<(Vec<u128>, Vec<u8>)> {
    let mut latencies = Vec::with_capacity(samples);
    let mut snapshot_bytes = Vec::new();
    for _ in 0..samples {
        let started = Instant::now();
        snapshot_bytes = runtime.current_snapshot().snapshot_blob_bytes()?;
        latencies.push(started.elapsed().as_nanos());
    }
    Ok((latencies, snapshot_bytes))
}

#[derive(Debug, Clone, PartialEq)]
pub struct StressReport {
    pub scenario: StressScenario,
    pub seed: u64,
    pub actors: usize,
    pub hash_inclusive: bool,
    pub total_changes: usize,
    pub total_ops: usize,
    pub apply_ops: usize,
    pub elapsed_ms: f64,
    pub ops_per_second: f64,
    pub commit_latency: LatencySummary,
    pub apply_latency: LatencySummary,
    pub relay_latency: LatencySummary,
    pub snapshot_latency: LatencySummary,
    pub snapshot_bytes: usize,
    pub visible_text_scalars: usize,
    pub final_state_hash: KernelStateHash,
    pub concurrent: Option<ConcurrentStressReport>,
    pub cold_start: Option<ColdStartStressReport>,
}

// Extra evidence for the relay-concurrent scenario. Every room's final hash
// is deterministic (the accepted change set per room does not depend on
// thread interleaving), so the per-room hashes are the invariant proof.
#[derive(Debug, Clone, PartialEq)]
pub struct ConcurrentStressReport {
    pub rooms: usize,
    pub producers_per_room: usize,
    pub changes_per_producer: usize,
    pub provider: ProviderBackend,
    pub shared_provider: bool,
    pub per_room_ops_sec_min: f64,
    pub per_room_ops_sec_median: f64,
    pub per_room_ops_sec_max: f64,
    pub room_state_hashes: Vec<KernelStateHash>,
}

// Extra evidence for the cold-start scenario. Recover samples measure
// RelayRoom::recover; joiner samples measure a client bootstrap from provider
// state alone (latest snapshot record plus uncovered log records, or full log
// replay when no snapshot record exists).
#[derive(Debug, Clone, PartialEq)]
pub struct ColdStartStressReport {
    pub provider: ProviderBackend,
    pub history_changes: usize,
    pub build_ms: f64,
    pub recover_latency: LatencySummary,
    pub joiner_latency: LatencySummary,
    pub joiner_replayed_changes: usize,
    pub joiner_used_snapshot: bool,
    pub latest_snapshot_generation: Option<u64>,
}

impl StressReport {
    pub fn summary_lines(&self) -> Vec<String> {
        let mut lines = vec![
            format!("ArcaNine stress: {}", self.scenario.as_str()),
            "valid: true".into(),
            format!("seed: {}", self.seed),
            format!("actors: {}", self.actors),
            format!("hash_inclusive: {}", self.hash_inclusive),
            format!("total_changes: {}", self.total_changes),
            format!("total_ops: {}", self.total_ops),
            format!("apply_ops: {}", self.apply_ops),
            format!("elapsed_ms: {:.3}", self.elapsed_ms),
            format!("ops_sec: {:.2}", self.ops_per_second),
            self.commit_latency.format("commit_latency_ms"),
            self.apply_latency.format("apply_latency_ms"),
            self.relay_latency.format("relay_latency_ms"),
            self.snapshot_latency.format("snapshot_latency_ms"),
            format!("snapshot_bytes: {}", self.snapshot_bytes),
            format!("visible_text_scalars: {}", self.visible_text_scalars),
            format!("final_state_hash: {}", self.final_state_hash),
        ];
        if let Some(concurrent) = &self.concurrent {
            lines.push(format!("rooms: {}", concurrent.rooms));
            lines.push(format!(
                "producers_per_room: {}",
                concurrent.producers_per_room
            ));
            lines.push(format!(
                "changes_per_producer: {}",
                concurrent.changes_per_producer
            ));
            lines.push(format!("provider: {}", concurrent.provider.as_str()));
            lines.push(format!("shared_provider: {}", concurrent.shared_provider));
            lines.push(format!(
                "per_room_ops_sec: min={:.2} median={:.2} max={:.2}",
                concurrent.per_room_ops_sec_min,
                concurrent.per_room_ops_sec_median,
                concurrent.per_room_ops_sec_max
            ));
            for (index, hash) in concurrent.room_state_hashes.iter().enumerate() {
                lines.push(format!("room_state_hash[{index}]: {hash}"));
            }
        }
        if let Some(cold) = &self.cold_start {
            lines.push(format!("provider: {}", cold.provider.as_str()));
            lines.push(format!("history_changes: {}", cold.history_changes));
            lines.push(format!("build_ms: {:.3}", cold.build_ms));
            lines.push(cold.recover_latency.format("recover_latency_ms"));
            lines.push(cold.joiner_latency.format("joiner_latency_ms"));
            lines.push(format!(
                "joiner_replayed_changes: {}",
                cold.joiner_replayed_changes
            ));
            lines.push(format!(
                "joiner_used_snapshot: {}",
                cold.joiner_used_snapshot
            ));
            lines.push(match cold.latest_snapshot_generation {
                Some(generation) => format!("latest_snapshot_generation: {generation}"),
                None => "latest_snapshot_generation: none".into(),
            });
        }
        lines
    }

    pub fn summary(&self) -> String {
        self.summary_lines().join("\n")
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct LatencySummary {
    pub count: usize,
    pub p50_ms: Option<f64>,
    pub p95_ms: Option<f64>,
    pub p99_ms: Option<f64>,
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

pub fn run_stress(config: StressConfig) -> StressResult<StressReport> {
    match config.scenario {
        StressScenario::Text => run_text_stress(config),
        StressScenario::Snapshot => run_snapshot_stress(config),
        StressScenario::Relay => run_relay_stress(config),
        StressScenario::YjsText => run_yjs_text_stress(config),
        StressScenario::RelayConcurrent => run_relay_concurrent_stress(config),
        StressScenario::ColdStart => run_cold_start_stress(config),
    }
}

pub fn stress_usage() -> &'static str {
    "Usage: arcanine-stress <text|snapshot|relay|yjs-text|relay-concurrent|cold-start> [--actors N] [--changes N] [--seed N] [--chunk-bytes N] [--hash-inclusive] [--snapshot-samples N]\n\
     --hash-inclusive measures commit/apply through the public state-hash-bearing APIs (real SPEC-006 contract cost).\n\
     yjs-text drives the identical text trace through a yrs (Yjs) document as the raw-CRDT comparison baseline; --hash-inclusive does not apply to it.\n\
     relay-concurrent options: [--rooms N] [--producers N] [--provider memory|filesystem|postgres] [--shared-provider]. --changes counts per producer; the measured operation is room submit only (lock-inclusive latency, fan-out application excluded); mutation stays serial per room by contract, so producers quantify in-room contention and rooms quantify between-room scaling.\n\
     cold-start options: [--provider memory|filesystem|postgres] [--cold-samples N] [--build-batch N]. --changes is the history length; after a one-time history build the scenario samples RelayRoom::recover and a late-joiner bootstrap from provider state.\n\
     --provider postgres requires ARCANINE_TEST_DATABASE_URL pointing at a scratch database (deterministic ids repeat across runs, so the scratch database must be reset between same-seed invocations).\n\
     Flags are scenario-scoped: options listed for one scenario are rejected by the others.\n\
     For representative numbers, build with --release (cargo run --release -p collab-debugger --bin arcanine-stress).\n\
     Example: arcanine-stress text --actors 8 --changes 50000 --seed 42 --hash-inclusive --snapshot-samples 16"
}

fn ensure_flag_applies(scenario: StressScenario, flag: &str) -> StressResult<()> {
    use StressScenario as S;
    let applies = match flag {
        "--changes" | "--seed" | "--chunk-bytes" | "--snapshot-samples" => true,
        "--actors" => !matches!(scenario, S::RelayConcurrent),
        // yjs-text keeps its dedicated run-time rejection with the baseline
        // explanation, so the flag still parses for it.
        "--hash-inclusive" => matches!(scenario, S::Text | S::Snapshot | S::Relay | S::YjsText),
        "--rooms" | "--producers" | "--shared-provider" => {
            matches!(scenario, S::RelayConcurrent)
        }
        "--provider" => matches!(scenario, S::RelayConcurrent | S::ColdStart),
        "--cold-samples" | "--build-batch" => matches!(scenario, S::ColdStart),
        other => {
            return Err(StressError::InvalidArgs(format!(
                "unknown option `{other}`"
            )))
        }
    };
    if applies {
        Ok(())
    } else {
        Err(StressError::InvalidArgs(format!(
            "option `{flag}` does not apply to scenario `{}`",
            scenario.as_str()
        )))
    }
}

pub fn parse_stress_args<I, S>(args: I) -> StressResult<StressConfig>
where
    I: IntoIterator<Item = S>,
    S: Into<String>,
{
    let mut args = args.into_iter().map(Into::into);
    let scenario_name = args
        .next()
        .ok_or_else(|| StressError::InvalidArgs("missing scenario".into()))?;
    let mut config = StressConfig::new(StressScenario::parse(&scenario_name)?);

    while let Some(flag) = args.next() {
        ensure_flag_applies(config.scenario, &flag)?;
        if flag == "--hash-inclusive" {
            config.hash_inclusive = true;
            continue;
        }
        if flag == "--shared-provider" {
            config.shared_provider = true;
            continue;
        }
        let value = args.next().ok_or_else(|| {
            StressError::InvalidArgs(format!("missing value for option `{flag}`"))
        })?;
        match flag.as_str() {
            "--actors" => config.actors = parse_usize_arg("--actors", &value)?,
            "--changes" => config.changes = parse_usize_arg("--changes", &value)?,
            "--seed" => config.seed = parse_u64_arg("--seed", &value)?,
            "--chunk-bytes" => config.chunk_bytes = parse_usize_arg("--chunk-bytes", &value)?,
            "--snapshot-samples" => {
                config.snapshot_samples = parse_usize_arg("--snapshot-samples", &value)?
            }
            "--rooms" => config.rooms = parse_usize_arg("--rooms", &value)?,
            "--producers" => config.producers = parse_usize_arg("--producers", &value)?,
            "--provider" => config.provider = ProviderBackend::parse(&value)?,
            "--cold-samples" => config.cold_samples = parse_usize_arg("--cold-samples", &value)?,
            "--build-batch" => config.build_batch = parse_usize_arg("--build-batch", &value)?,
            other => {
                return Err(StressError::InvalidArgs(format!(
                    "unknown option `{other}`"
                )))
            }
        }
    }

    config.validate()?;
    Ok(config)
}

fn run_text_stress(config: StressConfig) -> StressResult<StressReport> {
    config.validate()?;
    let ids = StressIds::new(config.seed, config.actors);
    let mut rng = DeterministicRng::new(config.seed ^ 0x5445_5854_5354_5253);
    let mut author = DocumentRuntime::new(ids.document_id, ids.scope_id, ids.actors[0]);
    let mut verifier = DocumentRuntime::new(ids.document_id, ids.scope_id, ids.verifier_actor);
    let mut expected = String::new();
    let mut scalar_index = 0usize;
    let mut commit_latencies = Vec::with_capacity(config.changes);
    let mut apply_latencies = Vec::with_capacity(config.changes);
    let started = Instant::now();

    for change_index in 0..config.changes {
        let actor_index = stress_actor_index(&mut rng, config.actors, change_index);
        author.set_actor(ids.actors[actor_index]);
        let text = stress_payload(
            &mut rng,
            "txt",
            actor_index,
            change_index,
            config.chunk_bytes,
        );
        let commit_started = Instant::now();
        let outbound = stress_commit(
            &mut author,
            config.hash_inclusive,
            metadata("stress-text"),
            &stress_insert(&ids, change_index, scalar_index, &text),
        )?;
        commit_latencies.push(commit_started.elapsed().as_nanos());
        expected.push_str(&text);
        scalar_index += text.chars().count();

        let apply_started = Instant::now();
        let accepted = stress_apply(&mut verifier, config.hash_inclusive, &outbound)?;
        apply_latencies.push(apply_started.elapsed().as_nanos());
        stress_ensure(
            accepted == 1,
            "text verifier must accept each committed change",
        )?;
    }

    stress_ensure(
        author.visible_text(ids.text_id) == expected,
        "author visible text must match the deterministic payload stream",
    )?;
    stress_ensure(
        verifier.visible_text(ids.text_id) == expected,
        "verifier visible text must match the deterministic payload stream",
    )?;
    let (snapshot_latencies, snapshot_bytes) =
        sample_snapshot_latencies(&author, config.snapshot_samples)?;
    let final_state_hash = author.state_hash()?;
    stress_ensure(
        verifier.state_hash()? == final_state_hash,
        "author and verifier hashes must converge",
    )?;
    Ok(build_stress_report(StressReportParts {
        config: &config,
        total_ops: config.changes,
        apply_ops: config.changes,
        elapsed_nanos: started.elapsed().as_nanos(),
        commit_latencies,
        apply_latencies,
        relay_latencies: Vec::new(),
        snapshot_latencies,
        snapshot_bytes: snapshot_bytes.len(),
        visible_text_scalars: scalar_index,
        final_state_hash,
    }))
}

/// The Yjs-style comparison baseline (SPEC-014 keeps it separate from the
/// contract cost): the byte-identical deterministic trace of
/// `run_text_stress` — same rng constant, same per-change rng draws, same
/// payloads — driven through a yrs author/verifier document pair. Commit
/// latency covers the insert plus producing the outbound v1 update; apply
/// latency covers decoding and applying it; snapshot samples measure a full
/// state encoding. `hash_inclusive` does not apply: yrs has no per-commit
/// state-hash contract, which is exactly the difference this baseline exists
/// to expose. The reported hash is a content fingerprint of the final encoded
/// state (computed outside every timed section), not a contract hash.
#[cfg(feature = "yjs-bench")]
fn run_yjs_text_stress(config: StressConfig) -> StressResult<StressReport> {
    use collab_snapshot::state_hash_for_bytes;
    use yrs::updates::decoder::Decode;
    use yrs::{Doc, GetString, ReadTxn, StateVector, Text, Transact, Update};

    config.validate()?;
    if config.hash_inclusive {
        return Err(StressError::InvalidConfig(
            "--hash-inclusive does not apply to the yjs-text baseline".into(),
        ));
    }
    let mut rng = DeterministicRng::new(config.seed ^ 0x5445_5854_5354_5253);
    let author = Doc::new();
    let author_text = author.get_or_insert_text("stress");
    let verifier = Doc::new();
    let verifier_text = verifier.get_or_insert_text("stress");
    let mut expected = String::new();
    let mut commit_latencies = Vec::with_capacity(config.changes);
    let mut apply_latencies = Vec::with_capacity(config.changes);
    let started = Instant::now();

    for change_index in 0..config.changes {
        // Identical rng draw sequence to run_text_stress so the payload
        // stream matches byte for byte (yrs has one author doc, so the
        // actor index only feeds the payload).
        let actor_index = stress_actor_index(&mut rng, config.actors, change_index);
        let text = stress_payload(
            &mut rng,
            "txt",
            actor_index,
            change_index,
            config.chunk_bytes,
        );

        let commit_started = Instant::now();
        let update = {
            let mut txn = author.transact_mut();
            let end = author_text.len(&txn);
            author_text.insert(&mut txn, end, &text);
            txn.encode_update_v1()
        };
        commit_latencies.push(commit_started.elapsed().as_nanos());
        expected.push_str(&text);

        let apply_started = Instant::now();
        {
            let decoded = Update::decode_v1(&update)
                .map_err(|error| StressError::InvalidConfig(format!("yrs decode: {error}")))?;
            let mut txn = verifier.transact_mut();
            txn.apply_update(decoded)
                .map_err(|error| StressError::InvalidConfig(format!("yrs apply: {error}")))?;
        }
        apply_latencies.push(apply_started.elapsed().as_nanos());
    }

    stress_ensure(
        author_text.get_string(&author.transact()) == expected,
        "yrs author text must match the deterministic payload stream",
    )?;
    stress_ensure(
        verifier_text.get_string(&verifier.transact()) == expected,
        "yrs verifier text must match the deterministic payload stream",
    )?;
    let mut snapshot_latencies = Vec::with_capacity(config.snapshot_samples);
    let mut snapshot_bytes = Vec::new();
    for _ in 0..config.snapshot_samples {
        let snapshot_started = Instant::now();
        snapshot_bytes = author
            .transact()
            .encode_state_as_update_v1(&StateVector::default());
        snapshot_latencies.push(snapshot_started.elapsed().as_nanos());
    }
    let final_state_hash = state_hash_for_bytes(&snapshot_bytes)?;
    Ok(build_stress_report(StressReportParts {
        config: &config,
        total_ops: config.changes,
        apply_ops: config.changes,
        elapsed_nanos: started.elapsed().as_nanos(),
        commit_latencies,
        apply_latencies,
        relay_latencies: Vec::new(),
        snapshot_latencies,
        snapshot_bytes: snapshot_bytes.len(),
        visible_text_scalars: expected.chars().count(),
        final_state_hash,
    }))
}

#[cfg(not(feature = "yjs-bench"))]
fn run_yjs_text_stress(config: StressConfig) -> StressResult<StressReport> {
    config.validate()?;
    Err(StressError::InvalidConfig(
        "the `yjs-text` scenario requires building `collab-debugger` with `--features yjs-bench`"
            .into(),
    ))
}

fn run_snapshot_stress(config: StressConfig) -> StressResult<StressReport> {
    config.validate()?;
    let ids = StressIds::new(config.seed, config.actors);
    let mut rng = DeterministicRng::new(config.seed ^ 0x534e_4150_5354_5253);
    let mut runtime = DocumentRuntime::new(ids.document_id, ids.scope_id, ids.actors[0]);
    let mut expected = String::new();
    let mut scalar_index = 0usize;
    let mut commit_latencies = Vec::with_capacity(config.changes);
    let started = Instant::now();

    for change_index in 0..config.changes {
        let actor_index = stress_actor_index(&mut rng, config.actors, change_index);
        runtime.set_actor(ids.actors[actor_index]);
        let text = stress_payload(
            &mut rng,
            "snap",
            actor_index,
            change_index,
            config.chunk_bytes,
        );
        let commit_started = Instant::now();
        stress_commit(
            &mut runtime,
            config.hash_inclusive,
            metadata("stress-snapshot"),
            &stress_insert(&ids, change_index, scalar_index, &text),
        )?;
        commit_latencies.push(commit_started.elapsed().as_nanos());
        expected.push_str(&text);
        scalar_index += text.chars().count();
    }

    let (snapshot_latencies, snapshot_bytes) =
        sample_snapshot_latencies(&runtime, config.snapshot_samples)?;
    let snapshot = Snapshot::decode_canonical(&snapshot_bytes)?;
    let decoded_hash = snapshot.state_hash()?;
    let restored = DocumentRuntime::from_snapshot(snapshot, ids.verifier_actor)?;
    let restored_hash = restored.state_hash()?;

    let final_state_hash = runtime.state_hash()?;
    stress_ensure(
        decoded_hash == final_state_hash,
        "decoded snapshot hash must match the runtime state hash",
    )?;
    stress_ensure(
        restored_hash == final_state_hash,
        "restored runtime hash must match the original runtime state hash",
    )?;
    stress_ensure(
        restored.visible_text(ids.text_id) == expected,
        "restored runtime visible text must match the deterministic payload stream",
    )?;

    Ok(build_stress_report(StressReportParts {
        config: &config,
        total_ops: config.changes,
        apply_ops: 0,
        elapsed_nanos: started.elapsed().as_nanos(),
        commit_latencies,
        apply_latencies: Vec::new(),
        relay_latencies: Vec::new(),
        snapshot_latencies,
        snapshot_bytes: snapshot_bytes.len(),
        visible_text_scalars: scalar_index,
        final_state_hash,
    }))
}

fn run_relay_stress(config: StressConfig) -> StressResult<StressReport> {
    config.validate()?;
    let ids = StressIds::new(config.seed, config.actors);
    let mut rng = DeterministicRng::new(config.seed ^ 0x5245_4c41_5354_5253);
    let mut author = DocumentRuntime::new(ids.document_id, ids.scope_id, ids.actors[0]);
    let mut verifier = DocumentRuntime::new(ids.document_id, ids.scope_id, ids.verifier_actor);
    let mut room = RelayRoom::recover(
        MemoryProvider::default(),
        ids.document_id,
        ids.scope_id,
        ids.relay_actor,
        RelayRoomConfig::default(),
    )?;
    let mut expected = String::new();
    let mut scalar_index = 0usize;
    let mut commit_latencies = Vec::with_capacity(config.changes);
    let mut apply_latencies = Vec::with_capacity(config.changes);
    let mut relay_latencies = Vec::with_capacity(config.changes);
    let started = Instant::now();

    for change_index in 0..config.changes {
        let actor_index = stress_actor_index(&mut rng, config.actors, change_index);
        author.set_actor(ids.actors[actor_index]);
        let text = stress_payload(
            &mut rng,
            "relay",
            actor_index,
            change_index,
            config.chunk_bytes,
        );
        let commit_started = Instant::now();
        let outbound = stress_commit(
            &mut author,
            config.hash_inclusive,
            metadata("stress-relay"),
            &stress_insert(&ids, change_index, scalar_index, &text),
        )?;
        commit_latencies.push(commit_started.elapsed().as_nanos());
        expected.push_str(&text);
        scalar_index += text.chars().count();

        let relay_started = Instant::now();
        let submitted = room.submit_changes(std::slice::from_ref(&outbound))?;
        relay_latencies.push(relay_started.elapsed().as_nanos());
        stress_ensure(
            submitted.durable_ids.len() == 1,
            "relay must durably acknowledge each new change",
        )?;
        stress_ensure(
            submitted.fanout_changes.len() == 1,
            "relay must fan out each newly durable change exactly once",
        )?;

        for change in &submitted.fanout_changes {
            let apply_started = Instant::now();
            let accepted = stress_apply(&mut verifier, config.hash_inclusive, change)?;
            apply_latencies.push(apply_started.elapsed().as_nanos());
            stress_ensure(
                accepted == 1,
                "relay verifier must accept each fan-out change",
            )?;
        }
    }

    stress_ensure(
        room.runtime().visible_text(ids.text_id) == expected,
        "relay room runtime must materialize the deterministic payload stream",
    )?;
    stress_ensure(
        verifier.visible_text(ids.text_id) == expected,
        "relay verifier visible text must match the deterministic payload stream",
    )?;
    let (snapshot_latencies, snapshot_bytes) =
        sample_snapshot_latencies(room.runtime(), config.snapshot_samples)?;
    let final_state_hash = room.runtime().state_hash()?;
    stress_ensure(
        author.state_hash()? == final_state_hash,
        "author and relay hashes must converge",
    )?;
    stress_ensure(
        verifier.state_hash()? == final_state_hash,
        "verifier and relay hashes must converge",
    )?;
    Ok(build_stress_report(StressReportParts {
        config: &config,
        total_ops: config.changes,
        apply_ops: apply_latencies.len(),
        elapsed_nanos: started.elapsed().as_nanos(),
        commit_latencies,
        apply_latencies,
        relay_latencies,
        snapshot_latencies,
        snapshot_bytes: snapshot_bytes.len(),
        visible_text_scalars: scalar_index,
        final_state_hash,
    }))
}

fn stress_temp_dir(label: &str, index: usize) -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("system clock must be after the unix epoch")
        .as_nanos();
    std::env::temp_dir().join(format!(
        "arcanine-stress-{label}-{}-{nanos}-{index}",
        std::process::id()
    ))
}

fn stress_database_url() -> StressResult<String> {
    std::env::var("ARCANINE_TEST_DATABASE_URL").map_err(|_| {
        StressError::InvalidConfig(
            "--provider postgres requires ARCANINE_TEST_DATABASE_URL pointing at a scratch \
             database"
                .into(),
        )
    })
}

fn median_f64(values: &[f64]) -> f64 {
    if values.is_empty() {
        return 0.0;
    }
    let mut sorted = values.to_vec();
    sorted.sort_by(|left, right| left.total_cmp(right));
    let middle = sorted.len() / 2;
    if sorted.len() % 2 == 1 {
        sorted[middle]
    } else {
        (sorted[middle - 1] + sorted[middle]) / 2.0
    }
}

fn concurrent_room_ids(seed: u64, room_index: usize) -> (DocumentId, ScopeId, ActorId) {
    (
        DocumentId::from_bytes(id_bytes(seed, 0x434f_4e43_444f_4355, room_index)),
        ScopeId::from_bytes(id_bytes(seed, 0x434f_4e43_5343_4f50, room_index)),
        ActorId::from_bytes(id_bytes(seed, 0x434f_4e43_5245_4c59, room_index)),
    )
}

struct ConcurrentProducer {
    text_id: TextId,
    changes: Vec<Vec<u8>>,
    expected: String,
}

struct ProducerRunResult {
    submit_latencies: Vec<u128>,
    elapsed_nanos: u128,
}

/// Pre-generate one producer's change chain outside the timed phase. Each
/// producer owns one actor and one text and never observes other producers,
/// so its chain depends only on (seed, room, producer): the accepted change
/// set per room is schedule-independent and the room's final canonical hash
/// is deterministic across runs and thread interleavings.
fn generate_concurrent_producer(
    config: &StressConfig,
    document_id: DocumentId,
    scope_id: ScopeId,
    room_index: usize,
    producer_index: usize,
) -> StressResult<ConcurrentProducer> {
    let global_index = room_index * PRODUCER_ID_STRIDE + producer_index;
    let actor_id = ActorId::from_bytes(id_bytes(config.seed, 0x434f_4e43_4143_544f, global_index));
    // The producer's first change creates its own root text, whose identity its first operation
    // derives (ADR-0022 decision 2.3, RT1).
    let text_id = first_root_text(actor_id);
    let mut rng = DeterministicRng::new(
        config.seed
            ^ 0x434f_4e43_5354_5253
            ^ (global_index as u64).wrapping_mul(0xd6e8_feb8_6659_fd93),
    );
    let mut author = DocumentRuntime::new(document_id, scope_id, actor_id);
    let mut expected = String::new();
    let mut scalar_index = 0usize;
    let mut changes = Vec::with_capacity(config.changes);
    for change_index in 0..config.changes {
        let text = stress_payload(
            &mut rng,
            "conc",
            producer_index,
            change_index,
            config.chunk_bytes,
        );
        let mut commands = Vec::with_capacity(2);
        if change_index == 0 {
            commands.push(Command::CreateRootText);
        }
        commands.push(Command::InsertText {
            text_id,
            scalar_index,
            text: text.clone(),
        });
        let outbound = author
            .transact_deferred_hash(metadata("stress-relay-concurrent"), &commands)?
            .outbound_change;
        changes.push(outbound);
        expected.push_str(&text);
        scalar_index += text.chars().count();
    }
    Ok(ConcurrentProducer {
        text_id,
        changes,
        expected,
    })
}

fn run_relay_concurrent_stress(config: StressConfig) -> StressResult<StressReport> {
    config.validate()?;
    match config.provider {
        ProviderBackend::Memory => {
            let shared = MemoryProvider::default();
            let providers = (0..config.rooms)
                .map(|_| {
                    if config.shared_provider {
                        shared.clone()
                    } else {
                        MemoryProvider::default()
                    }
                })
                .collect::<Vec<_>>();
            run_relay_concurrent_with_providers(&config, providers)
        }
        ProviderBackend::Filesystem => {
            let root_count = if config.shared_provider {
                1
            } else {
                config.rooms
            };
            let roots = (0..root_count)
                .map(|index| stress_temp_dir("relay-concurrent", index))
                .collect::<Vec<_>>();
            let result = (|| {
                let mut providers = Vec::with_capacity(config.rooms);
                if config.shared_provider {
                    let shared = FileSystemProvider::open(&roots[0])?;
                    providers.resize_with(config.rooms, || shared.clone());
                } else {
                    for root in &roots {
                        providers.push(FileSystemProvider::open(root)?);
                    }
                }
                run_relay_concurrent_with_providers(&config, providers)
            })();
            for root in &roots {
                let _ = std::fs::remove_dir_all(root);
            }
            result
        }
        ProviderBackend::Postgres => {
            let url = stress_database_url()?;
            let mut providers = Vec::with_capacity(config.rooms);
            if config.shared_provider {
                let shared = PostgresProvider::connect(&url)?;
                shared.install_schema()?;
                providers.resize_with(config.rooms, || shared.clone());
            } else {
                for index in 0..config.rooms {
                    let provider = PostgresProvider::connect(&url)?;
                    if index == 0 {
                        provider.install_schema()?;
                    }
                    providers.push(provider);
                }
            }
            run_relay_concurrent_with_providers(&config, providers)
        }
    }
}

fn run_relay_concurrent_with_providers<P>(
    config: &StressConfig,
    providers: Vec<P>,
) -> StressResult<StressReport>
where
    P: DurableDocumentStore + Clone + Send,
{
    // Recover one empty room per (document, scope) pair; ids derive from the
    // seed and the room index, so separate rooms never share identities.
    let mut room_ids = Vec::with_capacity(config.rooms);
    let mut rooms = Vec::with_capacity(config.rooms);
    for (room_index, provider) in providers.iter().enumerate() {
        let (document_id, scope_id, relay_actor) = concurrent_room_ids(config.seed, room_index);
        room_ids.push((document_id, scope_id));
        let room = RelayRoom::recover(
            provider.clone(),
            document_id,
            scope_id,
            relay_actor,
            RelayRoomConfig::default(),
        )?;
        rooms.push(Mutex::new(room));
    }

    let mut producers = Vec::with_capacity(config.rooms);
    for (room_index, &(document_id, scope_id)) in room_ids.iter().enumerate() {
        let mut room_producers = Vec::with_capacity(config.producers);
        for producer_index in 0..config.producers {
            room_producers.push(generate_concurrent_producer(
                config,
                document_id,
                scope_id,
                room_index,
                producer_index,
            )?);
        }
        producers.push(room_producers);
    }

    // Timed phase: every producer thread submits its chain in order, one
    // change per submit, contending on its room's mutex, mirroring the
    // one-writer-per-room serialization the WebSocket relay enforces today
    // (a tokio Mutex there, a std Mutex here; fairness may differ). Submit
    // latency is lock-inclusive (the end-to-end time a session would
    // observe); fan-out application is deliberately excluded from the timed
    // phase. A start barrier keeps thread spawning out of the aggregate
    // throughput window; the residual per-iteration harness cost (clock
    // reads, latency pushes, result drops) is constant and identical in the
    // frozen BEFORE and every AFTER binary.
    let barrier = std::sync::Barrier::new(config.rooms * config.producers + 1);
    let (elapsed_nanos, thread_results): (u128, Vec<StressResult<ProducerRunResult>>) =
        thread::scope(|scope| {
            let barrier = &barrier;
            let mut handles = Vec::with_capacity(config.rooms * config.producers);
            for (room_index, room_producers) in producers.iter().enumerate() {
                let room = &rooms[room_index];
                for producer in room_producers {
                    handles.push(scope.spawn(move || {
                        barrier.wait();
                        let mut submit_latencies = Vec::with_capacity(producer.changes.len());
                        let producer_started = Instant::now();
                        for change in &producer.changes {
                            let submit_started = Instant::now();
                            let submitted = {
                                let mut guard = room.lock().map_err(|_| {
                                    StressError::Assertion("room mutex poisoned".into())
                                })?;
                                guard.submit_changes(std::slice::from_ref(change))?
                            };
                            submit_latencies.push(submit_started.elapsed().as_nanos());
                            stress_ensure(
                                submitted.durable_ids.len() == 1,
                                "concurrent relay must durably acknowledge each new change",
                            )?;
                            stress_ensure(
                                submitted.fanout_changes.len() == 1,
                                "concurrent relay must fan out each newly durable change exactly \
                                 once",
                            )?;
                        }
                        Ok(ProducerRunResult {
                            submit_latencies,
                            elapsed_nanos: producer_started.elapsed().as_nanos(),
                        })
                    }));
                }
            }
            barrier.wait();
            let started = Instant::now();
            let results = handles
                .into_iter()
                .map(|handle| match handle.join() {
                    Ok(result) => result,
                    Err(_) => Err(StressError::Assertion("producer thread panicked".into())),
                })
                .collect();
            (started.elapsed().as_nanos(), results)
        });

    let mut producer_results = Vec::with_capacity(config.rooms * config.producers);
    for result in thread_results {
        producer_results.push(result?);
    }

    let mut relay_latencies = Vec::with_capacity(config.rooms * config.producers * config.changes);
    let mut per_room_ops_sec = Vec::with_capacity(config.rooms);
    for room_results in producer_results.chunks(config.producers) {
        let mut room_elapsed_nanos = 0u128;
        for result in room_results {
            relay_latencies.extend_from_slice(&result.submit_latencies);
            room_elapsed_nanos = room_elapsed_nanos.max(result.elapsed_nanos);
        }
        let room_ops = (config.producers * config.changes) as f64;
        let room_elapsed_seconds = room_elapsed_nanos as f64 / 1_000_000_000.0;
        per_room_ops_sec.push(if room_elapsed_seconds > 0.0 {
            room_ops / room_elapsed_seconds
        } else {
            0.0
        });
    }

    // Verification runs after the timed phase: per-producer expected text on
    // the room runtime, then a fresh verifier replay of the provider log to
    // prove the room's promoted order and the durable order converge.
    let mut room_state_hashes = Vec::with_capacity(config.rooms);
    let mut total_scalars = 0usize;
    let mut room_zero_snapshot: Option<(Vec<u128>, Vec<u8>)> = None;
    for (room_index, room) in rooms.into_iter().enumerate() {
        let room = room
            .into_inner()
            .map_err(|_| StressError::Assertion("room mutex poisoned".into()))?;
        let (document_id, scope_id) = room_ids[room_index];
        for producer in &producers[room_index] {
            stress_ensure(
                room.runtime().visible_text(producer.text_id) == producer.expected,
                "room runtime must materialize every producer's deterministic payload stream",
            )?;
            total_scalars += producer.expected.chars().count();
        }
        let verifier_actor =
            ActorId::from_bytes(id_bytes(config.seed, 0x434f_4e43_5645_5249, room_index));
        let mut verifier = DocumentRuntime::new(document_id, scope_id, verifier_actor);
        let mut applied = 0usize;
        let mut cursor = None;
        let page_limit = log_replay_page_limit();
        loop {
            let page = providers[room_index].load_after_cursor(
                document_id,
                scope_id,
                cursor,
                page_limit,
            )?;
            if page.records.is_empty() {
                break;
            }
            for record in &page.records {
                verifier.apply_change_silent_deferred_hash(&record.canonical_bytes)?;
            }
            applied += page.records.len();
            let page_len = page.records.len();
            cursor = page.next_cursor;
            if page_len < page_limit {
                break;
            }
        }
        stress_ensure(
            applied == config.producers * config.changes,
            "provider log must contain exactly the submitted changes",
        )?;
        let room_hash = room.state_hash()?;
        stress_ensure(
            verifier.state_hash()? == room_hash,
            "verifier replay of the provider log must converge with the room state",
        )?;
        if room_index == 0 {
            room_zero_snapshot = Some(sample_snapshot_latencies(
                room.runtime(),
                config.snapshot_samples,
            )?);
        }
        room_state_hashes.push(room_hash);
    }

    let (snapshot_latencies, snapshot_bytes) =
        room_zero_snapshot.expect("rooms are validated to be greater than zero");
    let total_ops = config.rooms * config.producers * config.changes;
    let final_state_hash = room_state_hashes[0];
    let mut report = build_stress_report(StressReportParts {
        config,
        total_ops,
        apply_ops: 0,
        elapsed_nanos,
        commit_latencies: Vec::new(),
        apply_latencies: Vec::new(),
        relay_latencies,
        snapshot_latencies,
        snapshot_bytes: snapshot_bytes.len(),
        visible_text_scalars: total_scalars,
        final_state_hash,
    });
    // One authoring actor exists per producer in every room; the config
    // default would misreport the workload shape.
    report.actors = config.producers;
    report.total_changes = total_ops;
    report.concurrent = Some(ConcurrentStressReport {
        rooms: config.rooms,
        producers_per_room: config.producers,
        changes_per_producer: config.changes,
        provider: config.provider,
        shared_provider: config.shared_provider,
        per_room_ops_sec_min: per_room_ops_sec
            .iter()
            .copied()
            .fold(f64::INFINITY, f64::min),
        per_room_ops_sec_median: median_f64(&per_room_ops_sec),
        per_room_ops_sec_max: per_room_ops_sec.iter().copied().fold(0.0, f64::max),
        room_state_hashes,
    });
    Ok(report)
}

/// Bootstrap a late-joiner runtime from provider state alone. When the
/// provider holds a snapshot record the joiner restores it and replays the
/// change log while skipping records the snapshot already covers (per its
/// actor_max metadata); with no snapshot record it replays the complete log.
/// SnapshotRecord.generation is a CAS sequence number without an ingest-cursor
/// binding, so the tail anchor that would let this read fewer pages is a
/// W2.3-owned decision. At the frozen BEFORE commit nothing writes snapshot
/// records, so BEFORE measurements exercise only the full-replay branch.
fn bootstrap_joiner<P: DurableDocumentStore>(
    provider: &P,
    document_id: DocumentId,
    scope_id: ScopeId,
    actor_id: ActorId,
) -> StressResult<(DocumentRuntime, bool, usize)> {
    let latest = provider.read_latest_snapshot(document_id, scope_id)?;
    let (mut runtime, actor_max, used_snapshot, start_cursor) = match latest {
        Some(record) => {
            let snapshot = Snapshot::decode_canonical(&record.snapshot_bytes)?;
            let runtime = DocumentRuntime::from_snapshot(snapshot, actor_id)?;
            // The record's ingest cursor bounds the tail read; the actor_max
            // coverage skip below stays as defense in depth.
            let start_cursor = Some(record.ingest_cursor);
            (runtime, record.actor_max, true, start_cursor)
        }
        None => (
            DocumentRuntime::new(document_id, scope_id, actor_id),
            BTreeMap::new(),
            false,
            None,
        ),
    };
    let mut replayed = 0usize;
    let mut cursor = start_cursor;
    let page_limit = log_replay_page_limit();
    loop {
        let page = provider.load_after_cursor(document_id, scope_id, cursor, page_limit)?;
        if page.records.is_empty() {
            break;
        }
        for record in &page.records {
            let covered = actor_max
                .get(&record.actor_id)
                .is_some_and(|max_sequence| record.actor_sequence <= *max_sequence);
            if covered {
                continue;
            }
            runtime.apply_change_silent_deferred_hash(&record.canonical_bytes)?;
            replayed += 1;
        }
        let page_len = page.records.len();
        cursor = page.next_cursor;
        if page_len < page_limit {
            break;
        }
    }
    Ok((runtime, used_snapshot, replayed))
}

fn run_cold_start_stress(config: StressConfig) -> StressResult<StressReport> {
    config.validate()?;
    match config.provider {
        ProviderBackend::Memory => {
            // Memory state lives inside the instance, so samples must share
            // it; there is no colder memory provider than a shared clone.
            let provider = MemoryProvider::default();
            let sample_provider = provider.clone();
            run_cold_start_with_provider(&config, provider, &move || Ok(sample_provider.clone()))
        }
        ProviderBackend::Filesystem => {
            let root = stress_temp_dir("cold-start", 0);
            let result = (|| {
                let provider = FileSystemProvider::open(&root)?;
                // A fresh instance per sample drops the per-instance scope
                // cache, so every sample re-hydrates from disk: samples are
                // process-cold (the OS page cache stays warm).
                let sample_root = root.clone();
                run_cold_start_with_provider(&config, provider, &move || {
                    FileSystemProvider::open(&sample_root).map_err(StressError::from)
                })
            })();
            let _ = std::fs::remove_dir_all(&root);
            result
        }
        ProviderBackend::Postgres => {
            let url = stress_database_url()?;
            let provider = PostgresProvider::connect(&url)?;
            provider.install_schema()?;
            // Samples reuse the established connection by design: the rows
            // measure recovery reads and replay, not TCP/auth setup.
            let sample_provider = provider.clone();
            run_cold_start_with_provider(&config, provider, &move || Ok(sample_provider.clone()))
        }
    }
}

fn run_cold_start_with_provider<P>(
    config: &StressConfig,
    provider: P,
    sample_provider: &dyn Fn() -> StressResult<P>,
) -> StressResult<StressReport>
where
    P: DurableDocumentStore + Clone,
{
    let ids = StressIds::new(config.seed, config.actors);
    let mut rng = DeterministicRng::new(config.seed ^ 0x434f_4c44_5354_5253);
    let mut author = DocumentRuntime::new(ids.document_id, ids.scope_id, ids.actors[0]);
    let mut expected = String::new();
    let mut scalar_index = 0usize;
    let mut outbound_changes = Vec::with_capacity(config.changes);
    for change_index in 0..config.changes {
        let actor_index = stress_actor_index(&mut rng, config.actors, change_index);
        author.set_actor(ids.actors[actor_index]);
        let text = stress_payload(
            &mut rng,
            "cold",
            actor_index,
            change_index,
            config.chunk_bytes,
        );
        let outbound = author
            .transact_deferred_hash(
                metadata("stress-cold-start"),
                &stress_insert(&ids, change_index, scalar_index, &text),
            )?
            .outbound_change;
        outbound_changes.push(outbound);
        expected.push_str(&text);
        scalar_index += text.chars().count();
    }
    let author_hash = author.state_hash()?;

    // One-time history build through a build room using batched submits; the
    // build cost is reported separately and never mixed into the samples.
    let started = Instant::now();
    let build_started = Instant::now();
    {
        let mut build_room = RelayRoom::recover(
            provider,
            ids.document_id,
            ids.scope_id,
            ids.relay_actor,
            RelayRoomConfig::default(),
        )?;
        for batch in outbound_changes.chunks(config.build_batch) {
            let submitted = build_room.submit_changes(batch)?;
            stress_ensure(
                submitted.durable_ids.len() == batch.len(),
                "cold-start build must durably append every history change",
            )?;
        }
        stress_ensure(
            build_room.state_hash()? == author_hash,
            "cold-start build room must converge with the author history",
        )?;
    }
    let build_ms = build_started.elapsed().as_nanos() as f64 / 1_000_000.0;

    // Server cold start: sample RelayRoom::recover over the populated
    // provider. Each sample recovers through a per-sample provider instance
    // so backends with per-instance caches (filesystem) stay cold, dropping the
    // previous handle before opening the next one so single-owner locks are
    // respected.
    let mut recover_latencies = Vec::with_capacity(config.cold_samples);
    let mut last_recovered = None;
    for _ in 0..config.cold_samples {
        drop(last_recovered.take());
        let instance = sample_provider()?;
        let recover_started = Instant::now();
        let room = RelayRoom::recover(
            instance,
            ids.document_id,
            ids.scope_id,
            ids.relay_actor,
            RelayRoomConfig::default(),
        )?;
        recover_latencies.push(recover_started.elapsed().as_nanos());
        stress_ensure(
            room.state_hash()? == author_hash,
            "recovered room must converge with the author history",
        )?;
        last_recovered = Some(room);
    }
    let recovered_room =
        last_recovered.expect("cold samples are validated to be greater than zero");
    stress_ensure(
        recovered_room.runtime().visible_text(ids.text_id) == expected,
        "recovered room visible text must match the deterministic payload stream",
    )?;
    let latest_snapshot_generation = recovered_room
        .provider()
        .read_latest_snapshot(ids.document_id, ids.scope_id)?
        .map(|record| record.generation);
    let (snapshot_latencies, snapshot_bytes) =
        sample_snapshot_latencies(recovered_room.runtime(), config.snapshot_samples)?;
    drop(recovered_room);

    // Late joiner: sample a client bootstrap from provider state alone.
    let mut joiner_latencies = Vec::with_capacity(config.cold_samples);
    let mut joiner_used_snapshot = false;
    let mut joiner_replayed_changes = 0usize;
    for _ in 0..config.cold_samples {
        let instance = sample_provider()?;
        let joiner_started = Instant::now();
        let (joiner, used_snapshot, replayed) =
            bootstrap_joiner(&instance, ids.document_id, ids.scope_id, ids.verifier_actor)?;
        joiner_latencies.push(joiner_started.elapsed().as_nanos());
        joiner_used_snapshot = used_snapshot;
        joiner_replayed_changes = replayed;
        stress_ensure(
            joiner.state_hash()? == author_hash,
            "joiner bootstrap must converge with the author history",
        )?;
        stress_ensure(
            joiner.visible_text(ids.text_id) == expected,
            "joiner visible text must match the deterministic payload stream",
        )?;
    }
    let elapsed_nanos = started.elapsed().as_nanos();
    let mut report = build_stress_report(StressReportParts {
        config,
        // The cold-start metrics live in the dedicated section; the shared
        // ops_sec field would only mix build and sample phases dishonestly.
        total_ops: 0,
        apply_ops: 0,
        elapsed_nanos,
        commit_latencies: Vec::new(),
        apply_latencies: Vec::new(),
        relay_latencies: Vec::new(),
        snapshot_latencies,
        snapshot_bytes: snapshot_bytes.len(),
        visible_text_scalars: scalar_index,
        final_state_hash: author_hash,
    });
    report.cold_start = Some(ColdStartStressReport {
        provider: config.provider,
        history_changes: config.changes,
        build_ms,
        recover_latency: LatencySummary::from_nanos(&recover_latencies),
        joiner_latency: LatencySummary::from_nanos(&joiner_latencies),
        joiner_replayed_changes,
        joiner_used_snapshot,
        latest_snapshot_generation,
    });
    Ok(report)
}

struct StressReportParts<'a> {
    config: &'a StressConfig,
    total_ops: usize,
    apply_ops: usize,
    elapsed_nanos: u128,
    commit_latencies: Vec<u128>,
    apply_latencies: Vec<u128>,
    relay_latencies: Vec<u128>,
    snapshot_latencies: Vec<u128>,
    snapshot_bytes: usize,
    visible_text_scalars: usize,
    final_state_hash: KernelStateHash,
}

fn build_stress_report(parts: StressReportParts<'_>) -> StressReport {
    let elapsed_ms = parts.elapsed_nanos as f64 / 1_000_000.0;
    let elapsed_seconds = parts.elapsed_nanos as f64 / 1_000_000_000.0;
    let ops_per_second = if elapsed_seconds > 0.0 {
        parts.total_ops as f64 / elapsed_seconds
    } else {
        0.0
    };
    StressReport {
        scenario: parts.config.scenario,
        seed: parts.config.seed,
        actors: parts.config.actors,
        hash_inclusive: parts.config.hash_inclusive,
        total_changes: parts.config.changes,
        total_ops: parts.total_ops,
        apply_ops: parts.apply_ops,
        elapsed_ms,
        ops_per_second,
        commit_latency: LatencySummary::from_nanos(&parts.commit_latencies),
        apply_latency: LatencySummary::from_nanos(&parts.apply_latencies),
        relay_latency: LatencySummary::from_nanos(&parts.relay_latencies),
        snapshot_latency: LatencySummary::from_nanos(&parts.snapshot_latencies),
        snapshot_bytes: parts.snapshot_bytes,
        visible_text_scalars: parts.visible_text_scalars,
        final_state_hash: parts.final_state_hash,
        concurrent: None,
        cold_start: None,
    }
}

fn parse_usize_arg(name: &str, value: &str) -> StressResult<usize> {
    value.parse::<usize>().map_err(|_| {
        StressError::InvalidArgs(format!("option `{name}` expects a positive integer"))
    })
}

fn parse_u64_arg(name: &str, value: &str) -> StressResult<u64> {
    value
        .parse::<u64>()
        .map_err(|_| StressError::InvalidArgs(format!("option `{name}` expects an integer seed")))
}

fn stress_ensure(condition: bool, message: &str) -> StressResult<()> {
    if condition {
        Ok(())
    } else {
        Err(StressError::Assertion(message.to_string()))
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
struct StressIds {
    document_id: DocumentId,
    scope_id: ScopeId,
    text_id: TextId,
    actors: Vec<ActorId>,
    verifier_actor: ActorId,
    relay_actor: ActorId,
}

impl StressIds {
    fn new(seed: u64, actor_count: usize) -> Self {
        Self {
            document_id: DocumentId::from_bytes(id_bytes(seed, 0x444f_4355_4d45_4e54, 0)),
            scope_id: ScopeId::from_bytes(id_bytes(seed, 0x5343_4f50_455f_4944, 0)),
            // The root text that the first change of the first actor creates (RT1).
            text_id: first_root_text(ActorId::from_bytes(id_bytes(
                seed,
                0x4143_544f_525f_4944,
                0,
            ))),
            actors: (0..actor_count)
                .map(|index| ActorId::from_bytes(id_bytes(seed, 0x4143_544f_525f_4944, index)))
                .collect(),
            verifier_actor: ActorId::from_bytes(id_bytes(seed, 0x5645_5249_4659_4944, 0)),
            relay_actor: ActorId::from_bytes(id_bytes(seed, 0x5245_4c41_595f_4944, 0)),
        }
    }
}

/// The actor of change `change_index` of a stress chain. The first change is authored by the first
/// actor, whose first operation derives the root text that every change of the chain names
/// (ADR-0022 decision 2.3, RT1), so the identity is known before the change exists.
fn stress_actor_index(rng: &mut DeterministicRng, actors: usize, change_index: usize) -> usize {
    let drawn = rng.next_usize(actors);
    if change_index == 0 {
        0
    } else {
        drawn
    }
}

/// The commands of change `change_index` of a stress chain: an insert of `text`, preceded in the
/// first change by the creation of the root text that the insert names (rule I4).
fn stress_insert(
    ids: &StressIds,
    change_index: usize,
    scalar_index: usize,
    text: &str,
) -> Vec<Command> {
    let mut commands = Vec::with_capacity(2);
    if change_index == 0 {
        commands.push(Command::CreateRootText);
    }
    commands.push(Command::InsertText {
        text_id: ids.text_id,
        scalar_index,
        text: text.to_owned(),
    });
    commands
}

/// The root text that the operation 36 at index 0 of the first change of `actor_id` derives.
fn first_root_text(actor_id: ActorId) -> TextId {
    let creating = OperationId::new(actor_id, 1, 0).expect("sequence 1 and index 0 are valid");
    collab_history::root_text_id_for_create(creating).expect("a root text identity derives")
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

fn stress_payload(
    rng: &mut DeterministicRng,
    prefix: &str,
    actor_index: usize,
    change_index: usize,
    minimum_bytes: usize,
) -> String {
    let mut payload = format!(
        "{prefix}:{actor_index:04}:{change_index:08}:{:016x};",
        rng.next_u64()
    );
    while payload.len() < minimum_bytes {
        payload.push_str(&format!("{:016x};", rng.next_u64()));
    }
    payload.push('\n');
    payload
}

fn replay_snapshot_open(steps: &mut Vec<ReplayStepReport>) -> ReplayResult<()> {
    let document_id = document(1);
    let scope_id = scope(1);
    let mut runtime = DocumentRuntime::new(document_id, scope_id, actor(1));
    let large_body = large_demo_body();

    // The runtime derives the identities of a created text block (ADR-0022 decision 2.1), so each
    // block is committed first and its created identities are read from the commit result.
    let heading = sugar::transact_text_block(
        &mut runtime,
        metadata("snapshot-seed"),
        TextBlockKind::Heading { level: 1 },
        0,
    )?;
    let (heading_component, heading_text) = created_block(&heading.created)?;
    runtime.transact(
        metadata("snapshot-seed"),
        &[Command::InsertText {
            text_id: heading_text,
            scalar_index: 0,
            text: "ArcaNine Hackathon Runtime".into(),
        }],
    )?;
    let body = sugar::transact_text_block(
        &mut runtime,
        metadata("snapshot-seed"),
        TextBlockKind::Paragraph,
        1,
    )?;
    let (body_component, body_text) = created_block(&body.created)?;
    runtime.transact(
        metadata("snapshot-seed"),
        &[Command::InsertText {
            text_id: body_text,
            scalar_index: 0,
            text: large_body.clone(),
        }],
    )?;

    let snapshot_bytes = runtime.current_snapshot().snapshot_blob_bytes()?;
    let snapshot = Snapshot::decode_canonical(&snapshot_bytes)?;
    let restored = DocumentRuntime::from_snapshot(snapshot, actor(2))?;
    ensure(
        restored.state_hash()? == runtime.state_hash()?,
        "snapshot restore must preserve the canonical state hash",
    )?;
    ensure(
        restored.visible_text(body_text) == large_body,
        "snapshot restore must preserve the full document body",
    )?;
    ensure(
        restored.text_block_order()? == vec![heading_component, body_component],
        "snapshot restore must preserve document block order",
    )?;

    push_step(
        steps,
        1,
        HACKATHON_DEMO_STEPS[0],
        vec![
            format!("snapshot_bytes={}", snapshot_bytes.len()),
            format!("body_scalars={}", large_body.chars().count()),
            "state_hash_preserved=true".into(),
        ],
        Some(restored.state_hash()?),
        Vec::new(),
        0,
    );
    Ok(())
}

fn replay_local_edit_and_fanout(steps: &mut Vec<ReplayStepReport>) -> ReplayResult<()> {
    let document_id = document(2);
    let scope_id = scope(2);
    let provider = MemoryProvider::default();
    let mut local = DocumentRuntime::new(document_id, scope_id, actor(10));
    let seed = local.seed_root_text("Hello")?;
    let text_id = created_root_text(&seed.created)?;
    let mut room = RelayRoom::recover(
        provider,
        document_id,
        scope_id,
        actor(240),
        RelayRoomConfig::default(),
    )?;
    let seed_submit = room.submit_changes(std::slice::from_ref(&seed.outbound_change))?;
    let mut replica = DocumentRuntime::new(document_id, scope_id, actor(11));
    for change in &seed_submit.fanout_changes {
        replica.apply_change(change)?;
    }

    let local_edit = local.transact(
        metadata("local-edit"),
        &[Command::InsertText {
            text_id,
            scalar_index: 5,
            text: " world".into(),
        }],
    )?;
    ensure(
        local.visible_text(text_id) == "Hello world",
        "local edit must be visible before relay submission",
    )?;
    ensure(
        room.runtime().visible_text(text_id) == "Hello",
        "relay must not observe the local edit before submission",
    )?;
    ensure(
        !local_edit.outbound_change.is_empty(),
        "local edit must produce canonical outbound bytes",
    )?;

    push_step(
        steps,
        2,
        HACKATHON_DEMO_STEPS[1],
        vec![
            "local_projection_updated_before_relay=true".into(),
            format!("outbound_bytes={}", local_edit.outbound_change.len()),
        ],
        Some(local.state_hash()?),
        Vec::new(),
        0,
    );

    let submitted = room.submit_changes(std::slice::from_ref(&local_edit.outbound_change))?;
    ensure(
        submitted.fanout_changes.len() == 1,
        "accepted relay edit must fan out exactly once",
    )?;
    for change in &submitted.fanout_changes {
        let applied = replica.apply_change(change)?;
        ensure(
            applied.accepted_changes == 1,
            "replica must accept the relay fan-out incrementally",
        )?;
    }
    ensure(
        replica.visible_text(text_id) == local.visible_text(text_id),
        "second replica must match the edited local projection",
    )?;
    ensure(
        replica.state_hash()? == local.state_hash()?,
        "second replica must match the local canonical state hash",
    )?;

    push_step(
        steps,
        3,
        HACKATHON_DEMO_STEPS[2],
        vec![
            "incremental_fanout_applied=true".into(),
            "replica_state_hash_matches=true".into(),
        ],
        Some(replica.state_hash()?),
        submitted.durable_ids,
        submitted.fanout_changes.len(),
    );
    Ok(())
}

fn replay_offline_reconnect_convergence(steps: &mut Vec<ReplayStepReport>) -> ReplayResult<()> {
    let document_id = document(3);
    let scope_id = scope(3);
    let mut base = DocumentRuntime::new(document_id, scope_id, actor(20));
    let seed = base.seed_root_text("milk")?;
    let text_id = created_root_text(&seed.created)?;
    let mut room = RelayRoom::recover(
        MemoryProvider::default(),
        document_id,
        scope_id,
        actor(241),
        RelayRoomConfig::default(),
    )?;
    room.submit_changes(std::slice::from_ref(&seed.outbound_change))?;

    let mut replica_a = base.clone();
    replica_a.set_actor(actor(21));
    let change_a = replica_a.transact(
        metadata("offline-a"),
        &[Command::InsertText {
            text_id,
            scalar_index: 4,
            text: " apples".into(),
        }],
    )?;

    let mut replica_b = base.clone();
    replica_b.set_actor(actor(22));
    let change_b = replica_b.transact(
        metadata("offline-b"),
        &[Command::InsertText {
            text_id,
            scalar_index: 4,
            text: " oranges".into(),
        }],
    )?;

    ensure(
        replica_a.visible_text(text_id) != replica_b.visible_text(text_id),
        "offline replicas must diverge before reconnection",
    )?;
    push_step(
        steps,
        4,
        HACKATHON_DEMO_STEPS[3],
        vec![
            format!("replica_a_text={}", replica_a.visible_text(text_id)),
            format!("replica_b_text={}", replica_b.visible_text(text_id)),
        ],
        None,
        Vec::new(),
        0,
    );

    let submit_a = room.submit_changes(std::slice::from_ref(&change_a.outbound_change))?;
    let submit_b = room.submit_changes(std::slice::from_ref(&change_b.outbound_change))?;
    let mut ordered_ab = base.clone();
    for change in submit_a
        .fanout_changes
        .iter()
        .chain(submit_b.fanout_changes.iter())
    {
        ordered_ab.apply_change(change)?;
    }
    let mut ordered_ba = base;
    for change in submit_b
        .fanout_changes
        .iter()
        .chain(submit_a.fanout_changes.iter())
    {
        ordered_ba.apply_change(change)?;
    }
    ensure(
        ordered_ab.visible_text(text_id) == "milk apples oranges",
        "same-gap insertions must remain word-oriented in one delivery order",
    )?;
    ensure(
        ordered_ba.visible_text(text_id) == "milk apples oranges",
        "same-gap insertions must remain word-oriented in the reverse delivery order",
    )?;
    ensure(
        ordered_ab.state_hash()? == ordered_ba.state_hash()?,
        "delivery orders must converge to the same canonical state hash",
    )?;

    let mut durable_ids = submit_a.durable_ids;
    durable_ids.extend(submit_b.durable_ids);
    let fanout_count = submit_a.fanout_changes.len() + submit_b.fanout_changes.len();
    push_step(
        steps,
        5,
        HACKATHON_DEMO_STEPS[4],
        vec![
            "delivery_order_ab_matches=true".into(),
            "delivery_order_ba_matches=true".into(),
            "state_hashes_match=true".into(),
        ],
        Some(ordered_ab.state_hash()?),
        durable_ids,
        fanout_count,
    );
    Ok(())
}

fn replay_comment_anchor(steps: &mut Vec<ReplayStepReport>) -> ReplayResult<()> {
    let document_id = document(4);
    let scope_id = scope(4);
    let mut runtime = DocumentRuntime::new(document_id, scope_id, actor(30));
    let text_id = created_root_text(&runtime.seed_root_text("abcd")?.created)?;
    let created = runtime.transact(
        metadata("comment"),
        &[Command::CreateTextComment {
            text_id,
            start_scalar: 1,
            end_scalar: 3,
            body: "Review this range".into(),
            created_by: MetadataValue::Text("reviewer".into()),
            quoted_context: Some("bc".into()),
        }],
    )?;
    // The thread identity is derived from the creating operation (ADR-0022 decision 2.1).
    let comment_id = created
        .created
        .iter()
        .find_map(|identity| match identity {
            collab_types::CreatedIdentity::Comment(id) => Some(*id),
            _ => None,
        })
        .ok_or_else(|| {
            ReplayError::Assertion("a comment creation must report its identity".into())
        })?;
    ensure(
        runtime.resolve_comment_range(comment_id)? == (1, 3),
        "comment range must resolve before the prefix edit",
    )?;
    runtime.transact(
        metadata("comment-prefix-edit"),
        &[Command::InsertText {
            text_id,
            scalar_index: 0,
            text: "X".into(),
        }],
    )?;
    ensure(
        runtime.visible_text(text_id) == "Xabcd",
        "prefix edit must update visible text",
    )?;
    ensure(
        runtime.resolve_comment_range(comment_id)? == (2, 4),
        "comment range must move after an edit before it",
    )?;

    push_step(
        steps,
        6,
        HACKATHON_DEMO_STEPS[5],
        vec![
            "initial_range=1..3".into(),
            "moved_range=2..4".into(),
            "quoted_context_preserved=true".into(),
        ],
        Some(runtime.state_hash()?),
        Vec::new(),
        0,
    );
    Ok(())
}

fn replay_dataset_views(steps: &mut Vec<ReplayStepReport>) -> ReplayResult<()> {
    let document_id = document(5);
    let scope_id = scope(5);
    let mut source = DocumentRuntime::new(document_id, scope_id, actor(40));
    // One transaction, executed step by step: the dataset and the views are created by it, so the
    // identities that later commands name are the derived ones that the step results report
    // (ADR-0022 decision 2.1).
    let handle = source.begin_transaction(metadata("dataset-setup"))?;
    let create = sugar::create_dataset_command(&source, &dataset_fields())?;
    let created = source.execute(handle, create)?;
    let dataset_id = created_component(created)?;
    let create = sugar::create_table_view_command(&source, dataset_id)?;
    let table_id = created_component(source.execute(handle, create)?)?;
    let create = sugar::create_chart_view_command(&source, dataset_id, "name", "score")?;
    let chart_id = created_component(source.execute(handle, create)?)?;
    for (field_id, value) in [
        ("name", DatasetCellValue::Text("Grace".into())),
        ("score", DatasetCellValue::Int(18)),
    ] {
        source.execute(
            handle,
            sugar::set_dataset_cell_command(dataset_id, "row-1", field_id, &value)?,
        )?;
    }
    let setup = source.commit(handle)?;
    let edit = source.transact(
        metadata("dataset-edit"),
        &[sugar::set_dataset_cell_command(
            dataset_id,
            "row-1",
            "score",
            &DatasetCellValue::Int(21),
        )?],
    )?;

    let mut target = DocumentRuntime::new(document_id, scope_id, actor(41));
    target.apply_change(&setup.outbound_change)?;
    let applied = target.apply_change(&edit.outbound_change)?;
    let table = target.table_projection(table_id)?;
    let chart = target.chart_projection(chart_id)?;
    ensure(
        applied.accepted_changes == 1,
        "remote dataset edit must be accepted incrementally",
    )?;
    ensure(
        table.rows.iter().any(|row| {
            row.row_id == "row-1"
                && row.cells.iter().any(|(field, value)| {
                    field == "score" && *value == Some(DatasetCellValue::Int(21))
                })
        }),
        "table projection must reflect the edited dataset score",
    )?;
    ensure(
        chart.points
            == vec![ChartPoint {
                row_id: "row-1".into(),
                label: "Grace".into(),
                value: 21,
            }],
        "chart projection must reflect the edited dataset score",
    )?;

    push_step(
        steps,
        7,
        HACKATHON_DEMO_STEPS[6],
        vec![
            "dataset_score=21".into(),
            "table_projection_updated=true".into(),
            "chart_projection_updated=true".into(),
        ],
        Some(target.state_hash()?),
        Vec::new(),
        0,
    );
    Ok(())
}

fn replay_provider_recovery(
    filesystem_root: &Path,
    steps: &mut Vec<ReplayStepReport>,
) -> ReplayResult<(KernelStateHash, KernelStateHash, Option<KernelStateHash>)> {
    let document_id = document(6);
    let scope_id = scope(6);
    let (memory_hash, memory_durable, memory_fanout) =
        drive_memory_provider(document_id, scope_id)?;
    let (filesystem_hash, filesystem_durable, filesystem_fanout) =
        drive_filesystem_provider(filesystem_root, document_id, scope_id)?;
    ensure(
        memory_hash == filesystem_hash,
        "memory and filesystem providers must recover the same runtime state",
    )?;
    let postgres = match std::env::var("ARCANINE_TEST_DATABASE_URL") {
        Ok(database_url) => {
            let postgres = drive_postgres_provider(&database_url, document_id, scope_id)?;
            ensure(
                memory_hash == postgres.0,
                "memory and PostgreSQL providers must recover the same runtime state",
            )?;
            Some(postgres)
        }
        Err(_) => None,
    };

    let mut durable_ids = memory_durable;
    durable_ids.extend(filesystem_durable);
    let mut fanout_count = memory_fanout + filesystem_fanout;
    let mut assertions = vec![
        "memory_provider_replay=true".into(),
        "filesystem_reopen_recovery=true".into(),
        "provider_state_hashes_match=true".into(),
    ];
    if let Some((_, postgres_durable, postgres_fanout)) = &postgres {
        durable_ids.extend(postgres_durable.iter().copied());
        fanout_count += postgres_fanout;
        assertions.push("postgres_reopen_recovery=true".into());
    } else {
        assertions.push("postgres_reopen_recovery=not_configured".into());
    }
    push_step(
        steps,
        8,
        HACKATHON_DEMO_STEPS[7],
        assertions,
        Some(memory_hash),
        durable_ids,
        fanout_count,
    );
    Ok((memory_hash, filesystem_hash, postgres.map(|value| value.0)))
}

fn drive_memory_provider(
    document_id: DocumentId,
    scope_id: ScopeId,
) -> ReplayResult<(KernelStateHash, Vec<ChangeId>, usize)> {
    let mut runtime = DocumentRuntime::new(document_id, scope_id, actor(50));
    let seed = runtime.seed_root_text("provider")?;
    let text_id = created_root_text(&seed.created)?;
    let edit = runtime.transact(
        metadata("provider-edit"),
        &[Command::InsertText {
            text_id,
            scalar_index: "provider".chars().count(),
            text: " parity".into(),
        }],
    )?;
    let mut room = RelayRoom::recover(
        MemoryProvider::default(),
        document_id,
        scope_id,
        actor(242),
        RelayRoomConfig::default(),
    )?;
    let seed_submit = room.submit_changes(std::slice::from_ref(&seed.outbound_change))?;
    let edit_submit = room.submit_changes(std::slice::from_ref(&edit.outbound_change))?;
    ensure(
        room.runtime().visible_text(text_id) == "provider parity",
        "memory provider relay replay must materialize the edited text",
    )?;

    let mut durable_ids = seed_submit.durable_ids;
    durable_ids.extend(edit_submit.durable_ids);
    let fanout_count = seed_submit.fanout_changes.len() + edit_submit.fanout_changes.len();
    Ok((room.state_hash()?, durable_ids, fanout_count))
}

fn drive_filesystem_provider(
    filesystem_root: &Path,
    document_id: DocumentId,
    scope_id: ScopeId,
) -> ReplayResult<(KernelStateHash, Vec<ChangeId>, usize)> {
    let mut runtime = DocumentRuntime::new(document_id, scope_id, actor(50));
    let seed = runtime.seed_root_text("provider")?;
    let text_id = created_root_text(&seed.created)?;
    let edit = runtime.transact(
        metadata("provider-edit"),
        &[Command::InsertText {
            text_id,
            scalar_index: "provider".chars().count(),
            text: " parity".into(),
        }],
    )?;
    let provider = FileSystemProvider::open(filesystem_root)?;
    let mut room = RelayRoom::recover(
        provider,
        document_id,
        scope_id,
        actor(242),
        RelayRoomConfig::default(),
    )?;
    let seed_submit = room.submit_changes(std::slice::from_ref(&seed.outbound_change))?;
    let edit_submit = room.submit_changes(std::slice::from_ref(&edit.outbound_change))?;
    let before_reopen_hash = room.state_hash()?;
    drop(room);

    let recovered_provider = FileSystemProvider::open(filesystem_root)?;
    let recovered = RelayRoom::recover(
        recovered_provider,
        document_id,
        scope_id,
        actor(242),
        RelayRoomConfig::default(),
    )?;
    ensure(
        recovered.state_hash()? == before_reopen_hash,
        "filesystem provider recovery must preserve the durable state hash",
    )?;
    ensure(
        recovered.runtime().visible_text(text_id) == "provider parity",
        "filesystem provider recovery must materialize the edited text",
    )?;

    let mut durable_ids = seed_submit.durable_ids;
    durable_ids.extend(edit_submit.durable_ids);
    let fanout_count = seed_submit.fanout_changes.len() + edit_submit.fanout_changes.len();
    Ok((before_reopen_hash, durable_ids, fanout_count))
}

fn drive_postgres_provider(
    database_url: &str,
    document_id: DocumentId,
    scope_id: ScopeId,
) -> ReplayResult<(KernelStateHash, Vec<ChangeId>, usize)> {
    let mut runtime = DocumentRuntime::new(document_id, scope_id, actor(50));
    let seed = runtime.seed_root_text("provider")?;
    let text_id = created_root_text(&seed.created)?;
    let edit = runtime.transact(
        metadata("provider-edit"),
        &[Command::InsertText {
            text_id,
            scalar_index: "provider".chars().count(),
            text: " parity".into(),
        }],
    )?;
    let provider = PostgresProvider::connect(database_url)?;
    provider.install_schema()?;
    let mut room = RelayRoom::recover(
        provider.clone(),
        document_id,
        scope_id,
        actor(242),
        RelayRoomConfig::default(),
    )?;
    let seed_submit = room.submit_changes(std::slice::from_ref(&seed.outbound_change))?;
    let edit_submit = room.submit_changes(std::slice::from_ref(&edit.outbound_change))?;
    let before_reopen_hash = room.state_hash()?;
    drop(room);

    let recovered = RelayRoom::recover(
        provider,
        document_id,
        scope_id,
        actor(242),
        RelayRoomConfig::default(),
    )?;
    ensure(
        recovered.state_hash()? == before_reopen_hash,
        "PostgreSQL provider recovery must preserve the durable state hash",
    )?;
    ensure(
        recovered.runtime().visible_text(text_id) == "provider parity",
        "PostgreSQL provider recovery must materialize the edited text",
    )?;

    let mut durable_ids = seed_submit.durable_ids;
    durable_ids.extend(edit_submit.durable_ids);
    let fanout_count = seed_submit.fanout_changes.len() + edit_submit.fanout_changes.len();
    Ok((before_reopen_hash, durable_ids, fanout_count))
}

fn replay_ai_selective_undo(steps: &mut Vec<ReplayStepReport>) -> ReplayResult<KernelStateHash> {
    let document_id = document(7);
    let scope_id = scope(7);
    let human = actor(60);
    let ai_actor = actor(61);
    let remote_actor = actor(62);
    let mut runtime = DocumentRuntime::new(document_id, scope_id, human);
    let text_id = created_root_text(&runtime.seed_root_text("Hello ")?.created)?;

    runtime.set_actor(ai_actor);
    let ai_edit = runtime.transact(
        TransactionMetadata {
            origin: "ai".into(),
            agent_run_id: Some("run-1".into()),
            intent_label: Some("draft block".into()),
            ..TransactionMetadata::default()
        },
        &[Command::InsertText {
            text_id,
            scalar_index: 6,
            text: "AI".into(),
        }],
    )?;

    runtime.set_actor(remote_actor);
    runtime.transact(
        metadata("remote-human-edit"),
        &[Command::InsertText {
            text_id,
            scalar_index: 8,
            text: "!".into(),
        }],
    )?;
    ensure(
        runtime.visible_text(text_id) == "Hello AI!",
        "AI and remote edits must both be visible before selective undo",
    )?;

    runtime.set_actor(human);
    let undo = runtime.undo_change(
        ai_edit.change_id,
        TransactionMetadata {
            origin: "undo".into(),
            undoable: false,
            intent_label: Some("undo AI edit".into()),
            ..TransactionMetadata::default()
        },
    )?;
    ensure(
        runtime.visible_text(text_id) == "Hello !",
        "selective undo must remove AI atoms and preserve remote work",
    )?;
    ensure(
        !undo.outbound_change.is_empty(),
        "selective undo must be represented as a durable outbound change",
    )?;

    let state_hash = runtime.state_hash()?;
    push_step(
        steps,
        9,
        HACKATHON_DEMO_STEPS[8],
        vec![
            "ai_text_removed=true".into(),
            "remote_text_preserved=true".into(),
            format!("undo_change_id={}", undo.change_id),
        ],
        Some(state_hash),
        vec![undo.change_id],
        0,
    );
    Ok(state_hash)
}

fn push_step(
    steps: &mut Vec<ReplayStepReport>,
    demo_step: usize,
    name: &str,
    assertions: Vec<String>,
    state_hash: Option<KernelStateHash>,
    durable_ids: Vec<ChangeId>,
    fanout_count: usize,
) {
    steps.push(ReplayStepReport {
        demo_step,
        name: name.to_string(),
        assertions,
        state_hash,
        durable_ids,
        fanout_count,
    });
}

/// The identity of the component that a command result reports first (ADR-0022 decision 2.1).
fn created_component(result: collab_types::CommandResult) -> ReplayResult<ComponentId> {
    match result.created.first() {
        Some(CreatedIdentity::Component(component_id)) => Ok(*component_id),
        _ => Err(ReplayError::Assertion(
            "a creating command must report its component".into(),
        )),
    }
}

fn ensure(condition: bool, message: &str) -> ReplayResult<()> {
    if condition {
        Ok(())
    } else {
        Err(ReplayError::Assertion(message.to_string()))
    }
}

fn metadata(origin: &str) -> TransactionMetadata {
    TransactionMetadata {
        origin: origin.to_string(),
        ..TransactionMetadata::default()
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

fn large_demo_body() -> String {
    (0..128)
        .map(|index| {
            format!(
                "Section {index}: deterministic collaboration stays native, provider-agnostic, and replayable.\n"
            )
        })
        .collect()
}

fn actor(byte: u8) -> ActorId {
    ActorId::from_bytes([byte; 16])
}

fn document(byte: u8) -> DocumentId {
    DocumentId::from_bytes([byte; 16])
}

fn scope(byte: u8) -> ScopeId {
    ScopeId::from_bytes([byte; 16])
}

/// The component and owned text that a committed text block creation reports (ADR-0022 decision 2.1).
fn created_block(created: &[CreatedIdentity]) -> ReplayResult<(ComponentId, TextId)> {
    match created {
        [CreatedIdentity::Component(component), CreatedIdentity::Text(text)] => {
            Ok((*component, *text))
        }
        other => Err(ReplayError::Assertion(format!(
            "a text block creation reports component and text, got {other:?}"
        ))),
    }
}

/// The root text that a committed root text creation reports (ADR-0022 decision 2.3, RT1): the
/// replay reads the identity that the operation 36 derived and never chooses one.
fn created_root_text(created: &[CreatedIdentity]) -> ReplayResult<TextId> {
    match created {
        [CreatedIdentity::RootText(text_id)] => Ok(*text_id),
        other => Err(ReplayError::Assertion(format!(
            "a root text creation reports one root text, got {other:?}"
        ))),
    }
}

fn short_hash(hash: KernelStateHash) -> String {
    hash.to_hex().chars().take(12).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hackathon_replay_executes_every_demo_step() {
        let root = temp_replay_root("full");
        let report = run_hackathon_replay(&root).unwrap();
        report.assert_complete_hackathon_replay().unwrap();
        assert_eq!(report.steps.len(), HACKATHON_DEMO_STEPS.len());
        assert_eq!(report.memory_provider_hash, report.filesystem_provider_hash);
        assert!(report.steps.iter().all(|step| !step.assertions.is_empty()));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn replay_summary_exposes_debugger_evidence() {
        let root = temp_replay_root("summary");
        let report = run_hackathon_replay(&root).unwrap();
        let summary = report.summary();
        assert!(summary.contains("ArcaNine deterministic replay: 9 steps"));
        assert!(summary.contains("Provider recovery parity"));
        assert!(summary.contains("AI actor selective undo"));
        assert!(summary.contains("filesystem provider hash"));
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn text_stress_converges_deterministically() {
        let config = StressConfig {
            actors: 3,
            changes: 8,
            seed: 42,
            chunk_bytes: 24,
            ..StressConfig::new(StressScenario::Text)
        };
        let first = run_stress(config.clone()).unwrap();
        let second = run_stress(config).unwrap();
        assert_eq!(first.final_state_hash, second.final_state_hash);
        assert_eq!(first.total_changes, 8);
        assert_eq!(first.apply_ops, 8);
        assert_eq!(first.commit_latency.count, 8);
        assert_eq!(first.apply_latency.count, 8);
        assert_eq!(first.snapshot_latency.count, 1);
        assert!(first.summary().contains("commit_latency_ms"));
        assert!(first.summary().contains("final_state_hash"));
    }

    #[test]
    fn text_stress_hash_inclusive_matches_deferred() {
        let deferred = run_stress(StressConfig {
            actors: 3,
            changes: 8,
            seed: 42,
            chunk_bytes: 24,
            snapshot_samples: 4,
            ..StressConfig::new(StressScenario::Text)
        })
        .unwrap();
        let hash_inclusive = run_stress(StressConfig {
            actors: 3,
            changes: 8,
            seed: 42,
            chunk_bytes: 24,
            hash_inclusive: true,
            snapshot_samples: 4,
            ..StressConfig::new(StressScenario::Text)
        })
        .unwrap();
        // Measurement mode must not change the canonical outcome.
        assert_eq!(deferred.final_state_hash, hash_inclusive.final_state_hash);
        assert_eq!(deferred.snapshot_bytes, hash_inclusive.snapshot_bytes);
        assert_eq!(hash_inclusive.snapshot_latency.count, 4);
        assert!(hash_inclusive.summary().contains("hash_inclusive: true"));
    }

    #[test]
    fn snapshot_stress_round_trips_canonical_state() {
        let report = run_stress(StressConfig {
            actors: 2,
            changes: 6,
            seed: 7,
            chunk_bytes: 64,
            ..StressConfig::new(StressScenario::Snapshot)
        })
        .unwrap();
        assert_eq!(report.total_changes, 6);
        assert_eq!(report.apply_ops, 0);
        assert_eq!(report.commit_latency.count, 6);
        assert_eq!(report.snapshot_latency.count, 1);
        assert!(report.snapshot_bytes > 0);
        assert!(report.visible_text_scalars >= 6 * 64);
    }

    #[test]
    fn relay_stress_converges_through_memory_provider() {
        let report = run_stress(StressConfig {
            actors: 4,
            changes: 7,
            seed: 99,
            chunk_bytes: 32,
            ..StressConfig::new(StressScenario::Relay)
        })
        .unwrap();
        assert_eq!(report.total_changes, 7);
        assert_eq!(report.apply_ops, 7);
        assert_eq!(report.commit_latency.count, 7);
        assert_eq!(report.apply_latency.count, 7);
        assert_eq!(report.relay_latency.count, 7);
        assert_eq!(report.snapshot_latency.count, 1);
        assert!(report.summary().contains("relay_latency_ms"));
    }

    #[test]
    fn stress_arg_parser_accepts_requested_shape() {
        let config = parse_stress_args([
            "text",
            "--actors",
            "8",
            "--changes",
            "50000",
            "--seed",
            "42",
        ])
        .unwrap();
        assert_eq!(config.scenario, StressScenario::Text);
        assert_eq!(config.actors, 8);
        assert_eq!(config.changes, 50_000);
        assert_eq!(config.seed, 42);
        assert!(!config.hash_inclusive);
        assert_eq!(config.snapshot_samples, 1);
    }

    #[test]
    fn stress_arg_parser_accepts_hash_inclusive_and_samples() {
        let config = parse_stress_args([
            "relay",
            "--hash-inclusive",
            "--snapshot-samples",
            "8",
            "--changes",
            "10",
        ])
        .unwrap();
        assert_eq!(config.scenario, StressScenario::Relay);
        assert!(config.hash_inclusive);
        assert_eq!(config.snapshot_samples, 8);
        assert_eq!(config.changes, 10);
    }

    #[test]
    fn stress_arg_parser_accepts_relay_concurrent_shape() {
        let config = parse_stress_args([
            "relay-concurrent",
            "--rooms",
            "4",
            "--producers",
            "2",
            "--changes",
            "50",
            "--provider",
            "filesystem",
            "--shared-provider",
            "--seed",
            "42",
        ])
        .unwrap();
        assert_eq!(config.scenario, StressScenario::RelayConcurrent);
        assert_eq!(config.rooms, 4);
        assert_eq!(config.producers, 2);
        assert_eq!(config.changes, 50);
        assert_eq!(config.provider, ProviderBackend::Filesystem);
        assert!(config.shared_provider);
    }

    #[test]
    fn stress_arg_parser_accepts_cold_start_shape() {
        let config = parse_stress_args([
            "cold-start",
            "--changes",
            "100",
            "--cold-samples",
            "5",
            "--build-batch",
            "32",
            "--provider",
            "memory",
        ])
        .unwrap();
        assert_eq!(config.scenario, StressScenario::ColdStart);
        assert_eq!(config.changes, 100);
        assert_eq!(config.cold_samples, 5);
        assert_eq!(config.build_batch, 32);
        assert_eq!(config.provider, ProviderBackend::Memory);
    }

    #[test]
    fn stress_arg_parser_rejects_scenario_mismatched_flags() {
        assert!(parse_stress_args(["text", "--rooms", "2"]).is_err());
        assert!(parse_stress_args(["text", "--provider", "memory"]).is_err());
        assert!(parse_stress_args(["relay-concurrent", "--actors", "2"]).is_err());
        assert!(parse_stress_args(["relay-concurrent", "--hash-inclusive"]).is_err());
        assert!(parse_stress_args(["relay-concurrent", "--cold-samples", "2"]).is_err());
        assert!(parse_stress_args(["cold-start", "--rooms", "2"]).is_err());
        assert!(parse_stress_args(["cold-start", "--shared-provider"]).is_err());
        assert!(parse_stress_args(["cold-start", "--hash-inclusive"]).is_err());
        assert!(parse_stress_args(["relay-concurrent", "--provider", "sqlite"]).is_err());
        // Individually legal room/producer counts still respect the combined
        // thread bound.
        assert!(
            parse_stress_args(["relay-concurrent", "--rooms", "1024", "--producers", "1024"])
                .is_err()
        );
    }

    #[test]
    fn relay_concurrent_room_hashes_are_deterministic_across_runs_and_sharing() {
        let config = StressConfig {
            rooms: 2,
            producers: 2,
            changes: 3,
            seed: 11,
            ..StressConfig::new(StressScenario::RelayConcurrent)
        };
        let first = run_stress(config.clone()).unwrap();
        let second = run_stress(config.clone()).unwrap();
        let shared = run_stress(StressConfig {
            shared_provider: true,
            ..config
        })
        .unwrap();

        let hashes = |report: &StressReport| {
            report
                .concurrent
                .as_ref()
                .expect("relay-concurrent must attach the concurrent section")
                .room_state_hashes
                .clone()
        };
        assert_eq!(hashes(&first), hashes(&second));
        assert_eq!(hashes(&first), hashes(&shared));
        assert_eq!(first.total_ops, 12);
        assert_eq!(first.total_changes, 12);
        assert_eq!(first.actors, 2);
        assert_eq!(first.relay_latency.count, 12);
        assert_eq!(first.apply_ops, 0);
        assert!(first.summary().contains("room_state_hash[1]:"));
        assert!(first.summary().contains("producers_per_room: 2"));
    }

    #[test]
    fn relay_concurrent_filesystem_backend_matches_memory_hashes() {
        let config = StressConfig {
            rooms: 2,
            producers: 2,
            changes: 3,
            seed: 11,
            ..StressConfig::new(StressScenario::RelayConcurrent)
        };
        let memory = run_stress(config.clone()).unwrap();
        let filesystem = run_stress(StressConfig {
            provider: ProviderBackend::Filesystem,
            ..config
        })
        .unwrap();
        assert_eq!(
            memory.concurrent.as_ref().unwrap().room_state_hashes,
            filesystem.concurrent.as_ref().unwrap().room_state_hashes,
        );
    }

    #[test]
    fn cold_start_measures_recover_and_joiner_without_snapshots() {
        let report = run_stress(StressConfig {
            changes: 8,
            seed: 9,
            cold_samples: 2,
            build_batch: 3,
            ..StressConfig::new(StressScenario::ColdStart)
        })
        .unwrap();
        let cold = report
            .cold_start
            .as_ref()
            .expect("cold-start must attach the cold section");
        assert!(!cold.joiner_used_snapshot);
        assert_eq!(cold.latest_snapshot_generation, None);
        assert_eq!(cold.recover_latency.count, 2);
        assert_eq!(cold.joiner_latency.count, 2);
        assert_eq!(cold.joiner_replayed_changes, 8);
        assert_eq!(cold.history_changes, 8);
        assert!(cold.build_ms > 0.0);
        assert!(report.summary().contains("joiner_used_snapshot: false"));
        assert!(report
            .summary()
            .contains("latest_snapshot_generation: none"));
    }

    #[test]
    fn cold_start_joiner_restores_snapshot_and_replays_only_uncovered_tail() {
        use collab_provider::SnapshotRecord;
        use collab_snapshot::snapshot_blob_hash_for_bytes;
        use std::collections::{BTreeMap, BTreeSet};

        let seed = 7;
        let ids = StressIds::new(seed, 2);
        let provider = MemoryProvider::default();
        let mut author = DocumentRuntime::new(ids.document_id, ids.scope_id, ids.actors[0]);
        let mut room = RelayRoom::recover(
            provider.clone(),
            ids.document_id,
            ids.scope_id,
            ids.relay_actor,
            RelayRoomConfig::default(),
        )
        .unwrap();

        let mut scalar_index = 0usize;
        for change_index in 0..6usize {
            let text = format!("cold-{change_index};");
            let outbound = author
                .transact_deferred_hash(
                    metadata("joiner-snapshot-test"),
                    &stress_insert(&ids, change_index, scalar_index, &text),
                )
                .unwrap()
                .outbound_change;
            scalar_index += text.chars().count();
            let submitted = room
                .submit_changes(std::slice::from_ref(&outbound))
                .unwrap();

            if change_index == 3 {
                // Capture the room state as the latest provider snapshot the
                // way a W2.3 cadence writer would; the joiner must then skip
                // the four covered changes and replay only the two-change
                // tail. The heads metadata is not consumed by the joiner.
                let snapshot = room.runtime().current_snapshot();
                let snapshot_bytes = snapshot.snapshot_blob_bytes().unwrap();
                let mut actor_max: BTreeMap<_, u64> = BTreeMap::new();
                for (actor_id, sequence) in snapshot.actor_clock().keys() {
                    let entry = actor_max.entry(*actor_id).or_default();
                    *entry = (*entry).max(*sequence);
                }
                let record = SnapshotRecord {
                    generation: 1,
                    actor_max,
                    heads: BTreeSet::new(),
                    snapshot_format_version: snapshot.format_version(),
                    canonical_state_epoch: snapshot.canonical_state_epoch(),
                    snapshot_blob_hash: snapshot_blob_hash_for_bytes(&snapshot_bytes).unwrap(),
                    snapshot_bytes,
                    ingest_cursor: submitted.receipt.next_cursor,
                };
                assert!(provider
                    .compare_and_swap_snapshot(ids.document_id, ids.scope_id, 0, record)
                    .unwrap());
            }
        }

        let (joiner, used_snapshot, replayed) =
            bootstrap_joiner(&provider, ids.document_id, ids.scope_id, ids.verifier_actor).unwrap();
        assert!(used_snapshot);
        assert_eq!(replayed, 2);
        // Defense-in-depth branch: a record whose cursor is unknown (zero)
        // forces a full-log read, and the actor_max coverage skip alone must
        // still replay only the uncovered tail.
        {
            let current = provider
                .read_latest_snapshot(ids.document_id, ids.scope_id)
                .unwrap()
                .unwrap();
            let mut cursorless = current.clone();
            cursorless.generation = current.generation + 1;
            cursorless.ingest_cursor = 0;
            assert!(provider
                .compare_and_swap_snapshot(
                    ids.document_id,
                    ids.scope_id,
                    current.generation,
                    cursorless
                )
                .unwrap());
            let (skip_joiner, skip_used, skip_replayed) =
                bootstrap_joiner(&provider, ids.document_id, ids.scope_id, ids.verifier_actor)
                    .unwrap();
            assert!(skip_used);
            assert_eq!(skip_replayed, 2);
            assert_eq!(
                skip_joiner.state_hash().unwrap(),
                author.state_hash().unwrap()
            );
        }
        assert_eq!(joiner.state_hash().unwrap(), author.state_hash().unwrap());
        assert_eq!(
            joiner.visible_text(ids.text_id),
            author.visible_text(ids.text_id)
        );
    }

    fn temp_replay_root(label: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!(
            "arcanine-collab-debugger-{label}-{}",
            std::process::id()
        ))
    }
}
