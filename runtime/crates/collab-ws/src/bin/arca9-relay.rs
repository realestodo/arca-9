use std::future::Future;
use std::io::{self, Read, Write};
use std::num::NonZeroUsize;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use base64::engine::general_purpose::{URL_SAFE, URL_SAFE_NO_PAD};
use base64::Engine as _;
use collab_provider::{
    schema_sql_for, AnyProvider, DurableDocumentStore, FileSystemProvider, MemoryProvider,
    PostgresProvider, PostgresProviderConfig, PostgresSchema, PostgresTlsMode, ProviderError,
    PruneChangesPolicy, PurgeMode, RoomLease, RoomLeaseOwnerId, SnapshotRetention,
    DEFAULT_POSTGRES_POOL_SIZE, DEFAULT_PRUNE_CHANGES_CHUNK_SIZE,
};
use collab_relay::{prune_scope_changes, RelayRoom, RelayRoomConfig, SealPolicy};
use collab_types::{ActorId, DocumentId, ScopeId};
use collab_ws::{
    run_http_healthcheck, MultiRoomRelayConfig, MultiRoomWebSocketRelay, OpsServerConfig,
    RoomTicketVerifier, VerificationKey, WebSocketRelay, DEFAULT_BLOCKING_PERMITS,
    DEFAULT_HEALTHCHECK_CLIENT_TIMEOUT_SECS, DEFAULT_MAX_LOADED_ROOMS,
    DEFAULT_PRUNE_CHANGES_MIN_AGE_SECS, DEFAULT_PRUNE_CHANGES_RETAIN_TAIL,
    DEFAULT_ROOM_LEASE_ACQUIRE_RETRY_BUDGET, DEFAULT_ROOM_LEASE_TTL_SECS,
    DEFAULT_SHUTDOWN_TIMEOUT_SECS, MAX_CLOCK_SKEW_SECS, MIN_CLI_ROOM_LEASE_TTL_SECS,
};
use tokio::net::TcpListener;
use tokio::sync::watch;

const MAX_KEYRING_FILE_BYTES: u64 = 256 * 1024;
const MAX_CLI_LEASE_TTL_SECS: u64 = 365 * 24 * 3600;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ProviderKind {
    Memory,
    FileSystem,
    Postgres,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CliPostgresTls {
    VerifyFull,
    Require,
    Prefer,
    Disable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CliPrunePolicy {
    Never,
    SnapshotAge,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum CliCommand {
    Serve(Box<CliConfig>),
    Healthcheck(HealthcheckArgs),
    PrintPostgresSchema(PrintPostgresSchemaArgs),
    ListScopes(ListScopesArgs),
    PurgeScope(PurgeScopeArgs),
    PurgeDocument(PurgeDocumentArgs),
    PruneChanges(PruneChangesArgs),
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct HealthcheckArgs {
    url: String,
    timeout_secs: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct PrintPostgresSchemaArgs {
    postgres_schema: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ProviderCliArgs {
    provider_kind: ProviderKind,
    data_dir: Option<PathBuf>,
    database_url: Option<String>,
    postgres_schema: Option<String>,
    postgres_tls: Option<CliPostgresTls>,
    postgres_ca_cert: Option<PathBuf>,
    postgres_install_schema: bool,
    postgres_pool_size: usize,
    snapshot_retention: SnapshotRetention,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ListScopesArgs {
    document_id: DocumentId,
    provider: ProviderCliArgs,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct PurgeScopeArgs {
    document_id: DocumentId,
    scope_id: ScopeId,
    mode: PurgeMode,
    force: bool,
    provider: ProviderCliArgs,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct PurgeDocumentArgs {
    document_id: DocumentId,
    mode: PurgeMode,
    force: bool,
    provider: ProviderCliArgs,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct PruneChangesArgs {
    document_id: Option<DocumentId>,
    scope_id: Option<ScopeId>,
    min_age_secs: u64,
    retain_tail: u64,
    chunk_size: usize,
    provider: ProviderCliArgs,
}

fn exit_arg_error(message: impl std::fmt::Display) -> ! {
    eprintln!("{message}");
    std::process::exit(2);
}

fn next_arg(args: &mut impl Iterator<Item = String>, flag: &str) -> Result<String, String> {
    args.next()
        .ok_or_else(|| format!("{flag} requires an argument"))
}

fn parse_positive_usize(raw: &str, flag: &str) -> Result<usize, String> {
    let parsed = raw
        .parse::<usize>()
        .map_err(|_| format!("{flag} must be a positive integer, got {raw:?}"))?;
    if parsed == 0 {
        return Err(format!("{flag} must be greater than zero"));
    }
    Ok(parsed)
}

fn parse_positive_u64(raw: &str, flag: &str) -> Result<u64, String> {
    let parsed = raw
        .parse::<u64>()
        .map_err(|_| format!("{flag} must be a positive integer, got {raw:?}"))?;
    if parsed == 0 {
        return Err(format!("{flag} must be greater than zero"));
    }
    Ok(parsed)
}

fn parse_non_negative_u64(raw: &str, flag: &str) -> Result<u64, String> {
    raw.parse::<u64>()
        .map_err(|_| format!("{flag} must be a non-negative integer, got {raw:?}"))
}

fn parse_provider_kind(raw: &str) -> Result<ProviderKind, String> {
    match raw {
        "memory" => Ok(ProviderKind::Memory),
        "filesystem" => Ok(ProviderKind::FileSystem),
        "postgres" => Ok(ProviderKind::Postgres),
        other => Err(format!(
            "unknown --provider {other:?}; expected memory, filesystem, or postgres"
        )),
    }
}

fn parse_postgres_tls(raw: &str) -> Result<CliPostgresTls, String> {
    match raw {
        "verify-full" => Ok(CliPostgresTls::VerifyFull),
        "require" => Ok(CliPostgresTls::Require),
        "prefer" => Ok(CliPostgresTls::Prefer),
        "disable" => Ok(CliPostgresTls::Disable),
        other => Err(format!(
            "unknown --postgres-tls {other:?}; expected verify-full, require, prefer, or disable"
        )),
    }
}

fn parse_purge_mode(raw: &str) -> Result<PurgeMode, String> {
    match raw {
        "tombstone" => Ok(PurgeMode::Tombstone),
        "hard-delete" => Ok(PurgeMode::HardDelete),
        other => Err(format!(
            "unknown --mode {other:?}; expected tombstone or hard-delete"
        )),
    }
}

fn parse_prune_policy(raw: &str) -> Result<CliPrunePolicy, String> {
    match raw {
        "never" => Ok(CliPrunePolicy::Never),
        "snapshot-age" => Ok(CliPrunePolicy::SnapshotAge),
        other => Err(format!(
            "unknown --prune-changes-policy {other:?}; expected never or snapshot-age"
        )),
    }
}

fn resolve_postgres_schema<F>(
    explicit: Option<&str>,
    env_lookup: F,
) -> Result<Option<PostgresSchema>, String>
where
    F: Fn(&str) -> Option<String>,
{
    let raw = match explicit {
        Some(value) => Some(value.to_owned()),
        None => env_lookup("ARCA9_POSTGRES_SCHEMA").filter(|v| !v.is_empty()),
    };
    match raw {
        Some(name) => PostgresSchema::new(&name)
            .map(Some)
            .map_err(|err| format!("invalid PostgreSQL schema {name:?}: {err}")),
        None => Ok(None),
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct CliConfig {
    bind_addr: String,
    ops_bind_addr: Option<String>,
    ops_bearer_token_env: Option<String>,
    allow_unauthenticated_metrics: bool,
    admin_token_env: Option<String>,
    doc_bytes: [u8; 16],
    scope_bytes: [u8; 16],
    multi_room: bool,
    max_rooms: Option<usize>,
    provider_kind: ProviderKind,
    data_dir: Option<PathBuf>,
    database_url: Option<String>,
    postgres_schema: Option<String>,
    postgres_tls: Option<CliPostgresTls>,
    postgres_ca_cert: Option<PathBuf>,
    postgres_install_schema: bool,
    postgres_pool_size: usize,
    blocking_permits: usize,
    room_config: RelayRoomConfig,
    snapshot_retention: SnapshotRetention,
    catch_up_threshold_bytes: Option<usize>,
    shutdown_timeout_secs: u64,
    shutdown_flush_snapshots: bool,
    room_lease_ttl_secs: u64,
    no_room_leases: bool,
    prune_changes_policy: CliPrunePolicy,
    prune_changes_min_age_secs: u64,
    prune_changes_retain_tail: u64,
    require_auth: bool,
    auth_hs256_secret_envs: Vec<String>,
    auth_ed25519_pubkeys: Vec<String>,
    auth_ed25519_pubkey_envs: Vec<String>,
    auth_keyring_file: Option<PathBuf>,
    auth_issuer: Option<String>,
    auth_audience: Option<String>,
    auth_clock_skew_secs: Option<u64>,
    /// Dev-only opt-out for missing `principal_id` on ticketed embedded writes; NEVER for production.
    allow_unattributed_embedded: bool,
}

fn parse_command<I, S>(raw_args: I) -> Result<CliCommand, String>
where
    I: IntoIterator<Item = S>,
    S: Into<String>,
{
    let args: Vec<String> = raw_args.into_iter().map(Into::into).collect();
    match args.first().map(String::as_str) {
        Some("healthcheck") => {
            parse_healthcheck_args(args.into_iter().skip(1)).map(CliCommand::Healthcheck)
        }
        Some("print-postgres-schema") => parse_print_postgres_schema_args(args.into_iter().skip(1))
            .map(CliCommand::PrintPostgresSchema),
        Some("list-scopes") => {
            parse_list_scopes_args(args.into_iter().skip(1)).map(CliCommand::ListScopes)
        }
        Some("purge-scope") => {
            parse_purge_scope_args(args.into_iter().skip(1)).map(CliCommand::PurgeScope)
        }
        Some("purge-document") => {
            parse_purge_document_args(args.into_iter().skip(1)).map(CliCommand::PurgeDocument)
        }
        Some("prune-changes") => {
            parse_prune_changes_args(args.into_iter().skip(1)).map(CliCommand::PruneChanges)
        }
        _ => parse_cli_args(args).map(|cfg| CliCommand::Serve(Box::new(cfg))),
    }
}

fn parse_healthcheck_args(
    mut args: impl Iterator<Item = String>,
) -> Result<HealthcheckArgs, String> {
    let mut url: Option<String> = None;
    let mut timeout_secs = DEFAULT_HEALTHCHECK_CLIENT_TIMEOUT_SECS;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--url" => {
                let val = next_arg(&mut args, "--url")?;
                if val.is_empty() {
                    return Err(String::from("--url must be non-empty"));
                }
                url = Some(val);
            }
            "--timeout-secs" => {
                let val = next_arg(&mut args, "--timeout-secs")?;
                timeout_secs = parse_positive_u64(&val, "--timeout-secs")?;
            }
            other => return Err(format!("unknown argument for healthcheck: {other}")),
        }
    }
    let url = url.ok_or_else(|| String::from("healthcheck requires --url <HTTP_URL>"))?;
    Ok(HealthcheckArgs { url, timeout_secs })
}

fn parse_print_postgres_schema_args(
    mut args: impl Iterator<Item = String>,
) -> Result<PrintPostgresSchemaArgs, String> {
    let mut postgres_schema: Option<String> = None;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--postgres-schema" => {
                let val = next_arg(&mut args, "--postgres-schema")?;
                postgres_schema = Some(val);
            }
            other => {
                return Err(format!(
                    "unknown argument for print-postgres-schema: {other}"
                ));
            }
        }
    }
    Ok(PrintPostgresSchemaArgs { postgres_schema })
}

struct RawProviderCliArgs {
    provider_kind: ProviderKind,
    data_dir: Option<PathBuf>,
    database_url: Option<String>,
    postgres_schema: Option<String>,
    postgres_tls: Option<CliPostgresTls>,
    postgres_ca_cert: Option<PathBuf>,
    postgres_install_schema: bool,
    postgres_pool_size: Option<usize>,
    snapshot_retention: SnapshotRetention,
}

fn validate_provider_cli_args(raw: RawProviderCliArgs) -> Result<ProviderCliArgs, String> {
    let RawProviderCliArgs {
        provider_kind,
        data_dir,
        database_url,
        postgres_schema,
        postgres_tls,
        postgres_ca_cert,
        postgres_install_schema,
        postgres_pool_size,
        snapshot_retention,
    } = raw;
    if provider_kind != ProviderKind::FileSystem && data_dir.is_some() {
        return Err(String::from(
            "--data-dir is only valid when --provider filesystem is set",
        ));
    }
    if provider_kind != ProviderKind::Postgres {
        if database_url.is_some() {
            return Err(String::from(
                "--database-url is only valid when --provider postgres is set",
            ));
        }
        if postgres_schema.is_some() {
            return Err(String::from(
                "--postgres-schema is only valid when --provider postgres is set",
            ));
        }
        if postgres_tls.is_some() {
            return Err(String::from(
                "--postgres-tls is only valid when --provider postgres is set",
            ));
        }
        if postgres_ca_cert.is_some() {
            return Err(String::from(
                "--postgres-ca-cert is only valid when --provider postgres is set",
            ));
        }
        if postgres_install_schema {
            return Err(String::from(
                "--postgres-install-schema is only valid when --provider postgres is set",
            ));
        }
        if postgres_pool_size.is_some() {
            return Err(String::from(
                "--postgres-pool-size is only valid when --provider postgres is set",
            ));
        }
    }
    Ok(ProviderCliArgs {
        provider_kind,
        data_dir,
        database_url,
        postgres_schema,
        postgres_tls,
        postgres_ca_cert,
        postgres_install_schema,
        postgres_pool_size: postgres_pool_size.unwrap_or(DEFAULT_POSTGRES_POOL_SIZE),
        snapshot_retention,
    })
}

fn parse_list_scopes_args(
    mut args: impl Iterator<Item = String>,
) -> Result<ListScopesArgs, String> {
    let mut doc_bytes: Option<[u8; 16]> = None;
    let mut provider_kind = ProviderKind::Memory;
    let mut data_dir: Option<PathBuf> = None;
    let mut database_url: Option<String> = None;
    let mut postgres_schema: Option<String> = None;
    let mut postgres_tls: Option<CliPostgresTls> = None;
    let mut postgres_ca_cert: Option<PathBuf> = None;
    let mut postgres_install_schema = false;
    let mut postgres_pool_size: Option<usize> = None;

    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--document-id" | "--document" => {
                let val = next_arg(&mut args, arg.as_str())?;
                doc_bytes = Some(parse_hex_16(&val, arg.as_str())?);
            }
            "--provider" => {
                let val = next_arg(&mut args, "--provider")?;
                provider_kind = parse_provider_kind(&val)?;
            }
            "--data-dir" => {
                data_dir = Some(PathBuf::from(next_arg(&mut args, "--data-dir")?));
            }
            "--database-url" => {
                database_url = Some(next_arg(&mut args, "--database-url")?);
            }
            "--postgres-schema" => {
                postgres_schema = Some(next_arg(&mut args, "--postgres-schema")?);
            }
            "--postgres-tls" => {
                let val = next_arg(&mut args, "--postgres-tls")?;
                postgres_tls = Some(parse_postgres_tls(&val)?);
            }
            "--postgres-ca-cert" => {
                postgres_ca_cert = Some(PathBuf::from(next_arg(&mut args, "--postgres-ca-cert")?));
            }
            "--postgres-install-schema" => {
                postgres_install_schema = true;
            }
            "--postgres-pool-size" => {
                let val = next_arg(&mut args, "--postgres-pool-size")?;
                postgres_pool_size = Some(parse_positive_usize(&val, "--postgres-pool-size")?);
            }
            other => return Err(format!("unknown argument for list-scopes: {other}")),
        }
    }

    let doc = doc_bytes.ok_or_else(|| String::from("list-scopes requires --document-id <HEX>"))?;
    let provider = validate_provider_cli_args(RawProviderCliArgs {
        provider_kind,
        data_dir,
        database_url,
        postgres_schema,
        postgres_tls,
        postgres_ca_cert,
        postgres_install_schema,
        postgres_pool_size,
        snapshot_retention: SnapshotRetention::default(),
    })?;

    Ok(ListScopesArgs {
        document_id: DocumentId::from_bytes(doc),
        provider,
    })
}

fn parse_purge_document_args(
    mut args: impl Iterator<Item = String>,
) -> Result<PurgeDocumentArgs, String> {
    let mut doc_bytes: Option<[u8; 16]> = None;
    let mut mode = PurgeMode::Tombstone;
    let mut force = false;
    let mut provider_kind = ProviderKind::Memory;
    let mut data_dir: Option<PathBuf> = None;
    let mut database_url: Option<String> = None;
    let mut postgres_schema: Option<String> = None;
    let mut postgres_tls: Option<CliPostgresTls> = None;
    let mut postgres_ca_cert: Option<PathBuf> = None;
    let mut postgres_install_schema = false;
    let mut postgres_pool_size: Option<usize> = None;

    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--document-id" | "--document" => {
                let val = next_arg(&mut args, arg.as_str())?;
                doc_bytes = Some(parse_hex_16(&val, arg.as_str())?);
            }
            "--mode" => {
                let val = next_arg(&mut args, "--mode")?;
                mode = parse_purge_mode(&val)?;
            }
            "--force" => {
                force = true;
            }
            "--provider" => {
                let val = next_arg(&mut args, "--provider")?;
                provider_kind = parse_provider_kind(&val)?;
            }
            "--data-dir" => {
                data_dir = Some(PathBuf::from(next_arg(&mut args, "--data-dir")?));
            }
            "--database-url" => {
                database_url = Some(next_arg(&mut args, "--database-url")?);
            }
            "--postgres-schema" => {
                postgres_schema = Some(next_arg(&mut args, "--postgres-schema")?);
            }
            "--postgres-tls" => {
                let val = next_arg(&mut args, "--postgres-tls")?;
                postgres_tls = Some(parse_postgres_tls(&val)?);
            }
            "--postgres-ca-cert" => {
                postgres_ca_cert = Some(PathBuf::from(next_arg(&mut args, "--postgres-ca-cert")?));
            }
            "--postgres-install-schema" => {
                postgres_install_schema = true;
            }
            "--postgres-pool-size" => {
                let val = next_arg(&mut args, "--postgres-pool-size")?;
                postgres_pool_size = Some(parse_positive_usize(&val, "--postgres-pool-size")?);
            }
            other => return Err(format!("unknown argument for purge-document: {other}")),
        }
    }

    let doc =
        doc_bytes.ok_or_else(|| String::from("purge-document requires --document-id <HEX>"))?;
    let provider = validate_provider_cli_args(RawProviderCliArgs {
        provider_kind,
        data_dir,
        database_url,
        postgres_schema,
        postgres_tls,
        postgres_ca_cert,
        postgres_install_schema,
        postgres_pool_size,
        snapshot_retention: SnapshotRetention::default(),
    })?;

    Ok(PurgeDocumentArgs {
        document_id: DocumentId::from_bytes(doc),
        mode,
        force,
        provider,
    })
}

fn parse_purge_scope_args(
    mut args: impl Iterator<Item = String>,
) -> Result<PurgeScopeArgs, String> {
    let mut doc_bytes: Option<[u8; 16]> = None;
    let mut scope_bytes: Option<[u8; 16]> = None;
    let mut mode = PurgeMode::Tombstone;
    let mut force = false;
    let mut provider_kind = ProviderKind::Memory;
    let mut data_dir: Option<PathBuf> = None;
    let mut database_url: Option<String> = None;
    let mut postgres_schema: Option<String> = None;
    let mut postgres_tls: Option<CliPostgresTls> = None;
    let mut postgres_ca_cert: Option<PathBuf> = None;
    let mut postgres_install_schema = false;
    let mut postgres_pool_size: Option<usize> = None;

    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--document-id" | "--document" => {
                let val = next_arg(&mut args, arg.as_str())?;
                doc_bytes = Some(parse_hex_16(&val, arg.as_str())?);
            }
            "--scope-id" | "--scope" => {
                let val = next_arg(&mut args, arg.as_str())?;
                scope_bytes = Some(parse_hex_16(&val, arg.as_str())?);
            }
            "--mode" => {
                let val = next_arg(&mut args, "--mode")?;
                mode = parse_purge_mode(&val)?;
            }
            "--force" => {
                force = true;
            }
            "--provider" => {
                let val = next_arg(&mut args, "--provider")?;
                provider_kind = parse_provider_kind(&val)?;
            }
            "--data-dir" => {
                data_dir = Some(PathBuf::from(next_arg(&mut args, "--data-dir")?));
            }
            "--database-url" => {
                database_url = Some(next_arg(&mut args, "--database-url")?);
            }
            "--postgres-schema" => {
                postgres_schema = Some(next_arg(&mut args, "--postgres-schema")?);
            }
            "--postgres-tls" => {
                let val = next_arg(&mut args, "--postgres-tls")?;
                postgres_tls = Some(parse_postgres_tls(&val)?);
            }
            "--postgres-ca-cert" => {
                postgres_ca_cert = Some(PathBuf::from(next_arg(&mut args, "--postgres-ca-cert")?));
            }
            "--postgres-install-schema" => {
                postgres_install_schema = true;
            }
            "--postgres-pool-size" => {
                let val = next_arg(&mut args, "--postgres-pool-size")?;
                postgres_pool_size = Some(parse_positive_usize(&val, "--postgres-pool-size")?);
            }
            other => return Err(format!("unknown argument for purge-scope: {other}")),
        }
    }

    let doc = doc_bytes.ok_or_else(|| String::from("purge-scope requires --document-id <HEX>"))?;
    let scope = scope_bytes.ok_or_else(|| String::from("purge-scope requires --scope-id <HEX>"))?;
    let provider = validate_provider_cli_args(RawProviderCliArgs {
        provider_kind,
        data_dir,
        database_url,
        postgres_schema,
        postgres_tls,
        postgres_ca_cert,
        postgres_install_schema,
        postgres_pool_size,
        snapshot_retention: SnapshotRetention::default(),
    })?;

    Ok(PurgeScopeArgs {
        document_id: DocumentId::from_bytes(doc),
        scope_id: ScopeId::from_bytes(scope),
        mode,
        force,
        provider,
    })
}

fn parse_prune_changes_args(
    mut args: impl Iterator<Item = String>,
) -> Result<PruneChangesArgs, String> {
    let mut doc_bytes: Option<[u8; 16]> = None;
    let mut scope_bytes: Option<[u8; 16]> = None;
    let mut min_age_secs = DEFAULT_PRUNE_CHANGES_MIN_AGE_SECS;
    let mut retain_tail = DEFAULT_PRUNE_CHANGES_RETAIN_TAIL;
    let mut chunk_size = DEFAULT_PRUNE_CHANGES_CHUNK_SIZE;
    let mut provider_kind = ProviderKind::Memory;
    let mut data_dir: Option<PathBuf> = None;
    let mut database_url: Option<String> = None;
    let mut postgres_schema: Option<String> = None;
    let mut postgres_tls: Option<CliPostgresTls> = None;
    let mut postgres_ca_cert: Option<PathBuf> = None;
    let mut postgres_install_schema = false;
    let mut postgres_pool_size: Option<usize> = None;

    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--document-id" | "--document" => {
                let val = next_arg(&mut args, arg.as_str())?;
                doc_bytes = Some(parse_hex_16(&val, arg.as_str())?);
            }
            "--scope-id" | "--scope" => {
                let val = next_arg(&mut args, arg.as_str())?;
                scope_bytes = Some(parse_hex_16(&val, arg.as_str())?);
            }
            "--min-age-secs" | "--prune-changes-min-age-secs" => {
                let val = next_arg(&mut args, arg.as_str())?;
                min_age_secs = parse_non_negative_u64(&val, arg.as_str())?;
            }
            "--retain-tail" | "--prune-changes-retain-tail" => {
                let val = next_arg(&mut args, arg.as_str())?;
                retain_tail = parse_non_negative_u64(&val, arg.as_str())?;
            }
            "--chunk-size" => {
                let val = next_arg(&mut args, "--chunk-size")?;
                chunk_size = parse_positive_usize(&val, "--chunk-size")?;
            }
            "--provider" => {
                let val = next_arg(&mut args, "--provider")?;
                provider_kind = parse_provider_kind(&val)?;
            }
            "--data-dir" => {
                data_dir = Some(PathBuf::from(next_arg(&mut args, "--data-dir")?));
            }
            "--database-url" => {
                database_url = Some(next_arg(&mut args, "--database-url")?);
            }
            "--postgres-schema" => {
                postgres_schema = Some(next_arg(&mut args, "--postgres-schema")?);
            }
            "--postgres-tls" => {
                let val = next_arg(&mut args, "--postgres-tls")?;
                postgres_tls = Some(parse_postgres_tls(&val)?);
            }
            "--postgres-ca-cert" => {
                postgres_ca_cert = Some(PathBuf::from(next_arg(&mut args, "--postgres-ca-cert")?));
            }
            "--postgres-install-schema" => {
                postgres_install_schema = true;
            }
            "--postgres-pool-size" => {
                let val = next_arg(&mut args, "--postgres-pool-size")?;
                postgres_pool_size = Some(parse_positive_usize(&val, "--postgres-pool-size")?);
            }
            other => return Err(format!("unknown argument for prune-changes: {other}")),
        }
    }

    if scope_bytes.is_some() && doc_bytes.is_none() {
        return Err(String::from(
            "--scope-id requires --document-id to be specified",
        ));
    }
    let provider = validate_provider_cli_args(RawProviderCliArgs {
        provider_kind,
        data_dir,
        database_url,
        postgres_schema,
        postgres_tls,
        postgres_ca_cert,
        postgres_install_schema,
        postgres_pool_size,
        snapshot_retention: SnapshotRetention::default(),
    })?;

    Ok(PruneChangesArgs {
        document_id: doc_bytes.map(DocumentId::from_bytes),
        scope_id: scope_bytes.map(ScopeId::from_bytes),
        min_age_secs,
        retain_tail,
        chunk_size,
        provider,
    })
}

fn parse_cli_args<I, S>(raw_args: I) -> Result<CliConfig, String>
where
    I: IntoIterator<Item = S>,
    S: Into<String>,
{
    let mut bind_addr = String::from("127.0.0.1:0");
    let mut ops_bind_addr: Option<String> = None;
    let mut ops_bearer_token_env: Option<String> = None;
    let mut allow_unauthenticated_metrics = false;
    let mut admin_token_env: Option<String> = None;
    let mut doc_bytes = [0u8; 16];
    let mut scope_bytes = [0u8; 16];
    let mut has_explicit_doc_id = false;
    let mut has_explicit_scope_id = false;
    let mut multi_room = false;
    let mut max_rooms: Option<usize> = None;
    let mut provider_kind = ProviderKind::Memory;
    let mut data_dir: Option<PathBuf> = None;
    let mut database_url: Option<String> = None;
    let mut postgres_schema: Option<String> = None;
    let mut postgres_tls: Option<CliPostgresTls> = None;
    let mut postgres_ca_cert: Option<PathBuf> = None;
    let mut postgres_install_schema = false;
    let mut postgres_pool_size: Option<usize> = None;
    let mut blocking_permits: Option<usize> = None;
    let mut room_config = RelayRoomConfig::default();
    let mut snapshot_retention = SnapshotRetention::default();
    let mut catch_up_threshold_bytes: Option<usize> = None;
    let mut shutdown_timeout_secs = DEFAULT_SHUTDOWN_TIMEOUT_SECS;
    let mut shutdown_flush_snapshots = false;
    let mut room_lease_ttl_secs = DEFAULT_ROOM_LEASE_TTL_SECS;
    let mut no_room_leases = false;
    let mut prune_changes_policy = CliPrunePolicy::Never;
    let mut prune_changes_min_age_secs = DEFAULT_PRUNE_CHANGES_MIN_AGE_SECS;
    let mut prune_changes_retain_tail = DEFAULT_PRUNE_CHANGES_RETAIN_TAIL;
    let mut require_auth = false;
    let mut auth_hs256_secret_envs: Vec<String> = Vec::new();
    let mut auth_ed25519_pubkeys: Vec<String> = Vec::new();
    let mut auth_ed25519_pubkey_envs: Vec<String> = Vec::new();
    let mut auth_keyring_file: Option<PathBuf> = None;
    let mut auth_issuer: Option<String> = None;
    let mut auth_audience: Option<String> = None;
    let mut auth_clock_skew_secs: Option<u64> = None;
    let mut allow_unattributed_embedded = false;

    let mut args = raw_args.into_iter().map(Into::into);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--bind" => {
                bind_addr = next_arg(&mut args, "--bind")?;
            }
            "--ops-bind" => {
                let val = next_arg(&mut args, "--ops-bind")?;
                if val.is_empty() {
                    return Err(String::from("--ops-bind must be non-empty"));
                }
                ops_bind_addr = Some(val);
            }
            "--ops-bearer-token-env" => {
                if ops_bearer_token_env.is_some() {
                    return Err(String::from(
                        "--ops-bearer-token-env may only be specified once",
                    ));
                }
                let val = next_arg(&mut args, "--ops-bearer-token-env")?;
                if val.is_empty() {
                    return Err(String::from(
                        "--ops-bearer-token-env must be a non-empty environment variable name",
                    ));
                }
                ops_bearer_token_env = Some(val);
            }
            "--allow-unauthenticated-metrics" => {
                allow_unauthenticated_metrics = true;
            }
            "--admin-token-env" => {
                if admin_token_env.is_some() {
                    return Err(String::from("--admin-token-env may only be specified once"));
                }
                let val = next_arg(&mut args, "--admin-token-env")?;
                if val.is_empty() {
                    return Err(String::from(
                        "--admin-token-env must be a non-empty environment variable name",
                    ));
                }
                admin_token_env = Some(val);
            }
            "--document-id" => {
                let val = next_arg(&mut args, "--document-id")?;
                doc_bytes = parse_hex_16(&val, "--document-id")?;
                has_explicit_doc_id = true;
            }
            "--scope-id" => {
                let val = next_arg(&mut args, "--scope-id")?;
                scope_bytes = parse_hex_16(&val, "--scope-id")?;
                has_explicit_scope_id = true;
            }
            "--multi-room" => {
                multi_room = true;
            }
            "--max-rooms" => {
                let val = next_arg(&mut args, "--max-rooms")?;
                max_rooms = Some(parse_positive_usize(&val, "--max-rooms")?);
            }
            "--provider" => {
                let val = next_arg(&mut args, "--provider")?;
                provider_kind = parse_provider_kind(&val)?;
            }
            "--data-dir" => {
                let val = next_arg(&mut args, "--data-dir")?;
                data_dir = Some(PathBuf::from(val));
            }
            "--database-url" => {
                let val = next_arg(&mut args, "--database-url")?;
                database_url = Some(val);
            }
            "--postgres-schema" => {
                let val = next_arg(&mut args, "--postgres-schema")?;
                postgres_schema = Some(val);
            }
            "--postgres-tls" => {
                let val = next_arg(&mut args, "--postgres-tls")?;
                postgres_tls = Some(parse_postgres_tls(&val)?);
            }
            "--postgres-ca-cert" => {
                let val = next_arg(&mut args, "--postgres-ca-cert")?;
                postgres_ca_cert = Some(PathBuf::from(val));
            }
            "--postgres-install-schema" => {
                postgres_install_schema = true;
            }
            "--postgres-pool-size" => {
                let val = next_arg(&mut args, "--postgres-pool-size")?;
                postgres_pool_size = Some(parse_positive_usize(&val, "--postgres-pool-size")?);
            }
            "--blocking-permits" => {
                let val = next_arg(&mut args, "--blocking-permits")?;
                let permits = parse_positive_usize(&val, "--blocking-permits")?;
                if permits > tokio::sync::Semaphore::MAX_PERMITS {
                    return Err(format!(
                        "--blocking-permits must be at most {}, got {permits}",
                        tokio::sync::Semaphore::MAX_PERMITS
                    ));
                }
                blocking_permits = Some(permits);
            }
            "--snapshot-every" => {
                let val = next_arg(&mut args, "--snapshot-every")?;
                let every = val.parse::<usize>().map_err(|_| {
                    format!("--snapshot-every must be a non-negative integer, got {val:?}")
                })?;
                room_config.snapshot_every_changes = every;
            }
            "--snapshot-keep" => {
                let val = next_arg(&mut args, "--snapshot-keep")?;
                snapshot_retention = parse_snapshot_keep(&val)?;
            }
            "--seal-policy" => {
                let val = next_arg(&mut args, "--seal-policy")?;
                room_config.seal_policy = parse_seal_policy(&val)?;
            }
            "--catch-up-threshold-bytes" => {
                let val = next_arg(&mut args, "--catch-up-threshold-bytes")?;
                catch_up_threshold_bytes =
                    Some(parse_positive_usize(&val, "--catch-up-threshold-bytes")?);
            }
            "--shutdown-timeout-secs" => {
                let val = next_arg(&mut args, "--shutdown-timeout-secs")?;
                shutdown_timeout_secs = parse_positive_u64(&val, "--shutdown-timeout-secs")?;
            }
            "--shutdown-flush-snapshots" => {
                shutdown_flush_snapshots = true;
            }
            "--room-lease-ttl-secs" => {
                let val = next_arg(&mut args, "--room-lease-ttl-secs")?;
                let ttl = parse_positive_u64(&val, "--room-lease-ttl-secs")?;
                if !(MIN_CLI_ROOM_LEASE_TTL_SECS..=MAX_CLI_LEASE_TTL_SECS).contains(&ttl) {
                    return Err(format!(
                        "--room-lease-ttl-secs must be between {MIN_CLI_ROOM_LEASE_TTL_SECS} and {MAX_CLI_LEASE_TTL_SECS}, got {ttl}"
                    ));
                }
                room_lease_ttl_secs = ttl;
            }
            "--no-room-leases" => {
                no_room_leases = true;
            }
            "--prune-changes-policy" => {
                let val = next_arg(&mut args, "--prune-changes-policy")?;
                prune_changes_policy = parse_prune_policy(&val)?;
            }
            "--prune-changes-min-age-secs" => {
                let val = next_arg(&mut args, "--prune-changes-min-age-secs")?;
                prune_changes_min_age_secs =
                    parse_non_negative_u64(&val, "--prune-changes-min-age-secs")?;
            }
            "--prune-changes-retain-tail" => {
                let val = next_arg(&mut args, "--prune-changes-retain-tail")?;
                prune_changes_retain_tail =
                    parse_non_negative_u64(&val, "--prune-changes-retain-tail")?;
            }
            "--require-auth" => {
                require_auth = true;
            }
            "--auth-hs256-secret-env" => {
                let val = next_arg(&mut args, "--auth-hs256-secret-env")?;
                if val.is_empty() {
                    return Err(String::from(
                        "--auth-hs256-secret-env must be a non-empty environment variable name",
                    ));
                }
                auth_hs256_secret_envs.push(val);
            }
            "--auth-ed25519-pubkey" => {
                let val = next_arg(&mut args, "--auth-ed25519-pubkey")?;
                if val.is_empty() {
                    return Err(String::from("--auth-ed25519-pubkey must be non-empty"));
                }
                auth_ed25519_pubkeys.push(val);
            }
            "--auth-ed25519-pubkey-env" => {
                let val = next_arg(&mut args, "--auth-ed25519-pubkey-env")?;
                if val.is_empty() {
                    return Err(String::from(
                        "--auth-ed25519-pubkey-env must be a non-empty environment variable name",
                    ));
                }
                auth_ed25519_pubkey_envs.push(val);
            }
            "--auth-keyring-file" => {
                if auth_keyring_file.is_some() {
                    return Err(String::from(
                        "--auth-keyring-file may only be specified once",
                    ));
                }
                let val = next_arg(&mut args, "--auth-keyring-file")?;
                if val.is_empty() {
                    return Err(String::from("--auth-keyring-file must be non-empty"));
                }
                auth_keyring_file = Some(PathBuf::from(val));
            }
            "--auth-issuer" => {
                if auth_issuer.is_some() {
                    return Err(String::from("--auth-issuer may only be specified once"));
                }
                let val = next_arg(&mut args, "--auth-issuer")?;
                if val.is_empty() {
                    return Err(String::from("--auth-issuer must be non-empty"));
                }
                auth_issuer = Some(val);
            }
            "--auth-audience" => {
                if auth_audience.is_some() {
                    return Err(String::from("--auth-audience may only be specified once"));
                }
                let val = next_arg(&mut args, "--auth-audience")?;
                if val.is_empty() {
                    return Err(String::from("--auth-audience must be non-empty"));
                }
                auth_audience = Some(val);
            }
            "--auth-clock-skew-secs" => {
                if auth_clock_skew_secs.is_some() {
                    return Err(String::from(
                        "--auth-clock-skew-secs may only be specified once",
                    ));
                }
                let val = next_arg(&mut args, "--auth-clock-skew-secs")?;
                let secs = val.parse::<u64>().map_err(|_| {
                    format!("--auth-clock-skew-secs must be a non-negative integer, got {val:?}")
                })?;
                if secs > MAX_CLOCK_SKEW_SECS {
                    return Err(format!(
                        "--auth-clock-skew-secs must be at most {MAX_CLOCK_SKEW_SECS}, got {secs}"
                    ));
                }
                auth_clock_skew_secs = Some(secs);
            }
            "--allow-conflicting-definitions" => {
                room_config.refuse_conflicting_definitions = false;
            }
            "--allow-unattributed-embedded" => {
                allow_unattributed_embedded = true;
            }
            other => return Err(format!("unknown argument: {other}")),
        }
    }

    if multi_room && (has_explicit_doc_id || has_explicit_scope_id) {
        return Err(String::from(
            "--document-id and --scope-id cannot be combined with --multi-room",
        ));
    }
    if !multi_room && max_rooms.is_some() {
        return Err(String::from(
            "--max-rooms is only valid when --multi-room is set",
        ));
    }
    if ops_bind_addr.is_none() && (ops_bearer_token_env.is_some() || admin_token_env.is_some()) {
        return Err(String::from(
            "--ops-bearer-token-env and --admin-token-env require --ops-bind",
        ));
    }
    let validated_provider = validate_provider_cli_args(RawProviderCliArgs {
        provider_kind,
        data_dir,
        database_url,
        postgres_schema,
        postgres_tls,
        postgres_ca_cert,
        postgres_install_schema,
        postgres_pool_size,
        snapshot_retention,
    })?;

    let has_auth_key_source = !auth_hs256_secret_envs.is_empty()
        || !auth_ed25519_pubkeys.is_empty()
        || !auth_ed25519_pubkey_envs.is_empty()
        || auth_keyring_file.is_some();
    if require_auth && !has_auth_key_source {
        return Err(String::from(
            "--require-auth requires at least one verification key source (--auth-hs256-secret-env, --auth-ed25519-pubkey, --auth-ed25519-pubkey-env, or --auth-keyring-file)",
        ));
    }
    if !has_auth_key_source
        && (auth_issuer.is_some() || auth_audience.is_some() || auth_clock_skew_secs.is_some())
    {
        return Err(String::from(
            "--auth-issuer, --auth-audience, and --auth-clock-skew-secs require at least one auth key source",
        ));
    }

    Ok(CliConfig {
        bind_addr,
        ops_bind_addr,
        ops_bearer_token_env,
        allow_unauthenticated_metrics,
        admin_token_env,
        doc_bytes,
        scope_bytes,
        multi_room,
        max_rooms,
        provider_kind: validated_provider.provider_kind,
        data_dir: validated_provider.data_dir,
        database_url: validated_provider.database_url,
        postgres_schema: validated_provider.postgres_schema,
        postgres_tls: validated_provider.postgres_tls,
        postgres_ca_cert: validated_provider.postgres_ca_cert,
        postgres_install_schema: validated_provider.postgres_install_schema,
        postgres_pool_size: validated_provider.postgres_pool_size,
        blocking_permits: blocking_permits.unwrap_or(DEFAULT_BLOCKING_PERMITS),
        room_config,
        snapshot_retention: validated_provider.snapshot_retention,
        catch_up_threshold_bytes,
        shutdown_timeout_secs,
        shutdown_flush_snapshots,
        room_lease_ttl_secs,
        no_room_leases,
        prune_changes_policy,
        prune_changes_min_age_secs,
        prune_changes_retain_tail,
        require_auth,
        auth_hs256_secret_envs,
        auth_ed25519_pubkeys,
        auth_ed25519_pubkey_envs,
        auth_keyring_file,
        auth_issuer,
        auth_audience,
        auth_clock_skew_secs,
        allow_unattributed_embedded,
    })
}

fn parse_hex_16(raw: &str, label: &str) -> Result<[u8; 16], String> {
    let trimmed = raw.trim();
    if trimmed.len() != 32 {
        return Err(format!(
            "{label} must be 32 hex chars, got {}",
            trimmed.len()
        ));
    }
    let mut out = [0u8; 16];
    for (idx, chunk) in trimmed.as_bytes().as_chunks::<2>().0.iter().enumerate() {
        let hi = (chunk[0] as char)
            .to_digit(16)
            .ok_or_else(|| format!("invalid hex digit in {label}"))?;
        let lo = (chunk[1] as char)
            .to_digit(16)
            .ok_or_else(|| format!("invalid hex digit in {label}"))?;
        out[idx] = ((hi << 4) | lo) as u8;
    }
    Ok(out)
}

fn format_hex_16(bytes: &[u8; 16]) -> String {
    let mut out = String::with_capacity(32);
    for byte in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

fn parse_snapshot_keep(raw: &str) -> Result<SnapshotRetention, String> {
    if raw == "all" {
        return Ok(SnapshotRetention::KeepAll);
    }
    let parsed = raw
        .parse::<usize>()
        .map_err(|_| format!("--snapshot-keep must be a positive integer or 'all', got {raw:?}"))?;
    let keep = NonZeroUsize::new(parsed)
        .ok_or_else(|| String::from("--snapshot-keep must be greater than zero or 'all'"))?;
    Ok(SnapshotRetention::KeepLatest(keep))
}

fn parse_seal_policy(raw: &str) -> Result<SealPolicy, String> {
    match raw {
        "triggered" => Ok(SealPolicy::TriggeredByLimit),
        "anytime" => Ok(SealPolicy::Anytime),
        other => Err(format!(
            "unknown --seal-policy {other:?}; expected triggered or anytime"
        )),
    }
}

fn parse_ed25519_pubkey(raw: &str, label: &str) -> Result<Vec<u8>, String> {
    let trimmed = raw.trim();
    if trimmed.len() == 64 && trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
        let mut out = Vec::with_capacity(32);
        for chunk in trimmed.as_bytes().as_chunks::<2>().0 {
            let hi = (chunk[0] as char)
                .to_digit(16)
                .ok_or_else(|| format!("invalid hex digit in {label}"))?;
            let lo = (chunk[1] as char)
                .to_digit(16)
                .ok_or_else(|| format!("invalid hex digit in {label}"))?;
            out.push(((hi << 4) | lo) as u8);
        }
        return Ok(out);
    }
    let decoded = if trimmed.contains('=') {
        URL_SAFE.decode(trimmed.as_bytes())
    } else {
        URL_SAFE_NO_PAD.decode(trimmed.as_bytes())
    }
    .map_err(|_| {
        format!("{label} must be a 64-char hex or base64url 32-byte Ed25519 public key")
    })?;
    if decoded.len() != 32 {
        return Err(format!(
            "{label} must decode to exactly 32 bytes, got {}",
            decoded.len()
        ));
    }
    Ok(decoded)
}

fn decode_hs256_secret_env_value(raw: &str, var_name: &str) -> Result<Vec<u8>, String> {
    if let Some(encoded) = raw.strip_prefix("base64url:") {
        let trimmed = encoded.trim();
        let bytes = if trimmed.contains('=') {
            URL_SAFE.decode(trimmed.as_bytes())
        } else {
            URL_SAFE_NO_PAD.decode(trimmed.as_bytes())
        }
        .map_err(|_| {
            format!("invalid base64url HS256 secret in environment variable {var_name}")
        })?;
        Ok(bytes)
    } else {
        Ok(raw.as_bytes().to_vec())
    }
}

fn load_required_token_env<F>(
    var_name: Option<&str>,
    flag_name: &str,
    env_lookup: F,
) -> Result<Option<String>, String>
where
    F: Fn(&str) -> Option<String>,
{
    let Some(name) = var_name else {
        return Ok(None);
    };
    let val = env_lookup(name).filter(|v| !v.is_empty()).ok_or_else(|| {
        format!("environment variable {name} for {flag_name} is not set or empty")
    })?;
    if val.trim() != val {
        return Err(format!(
            "environment variable {name} for {flag_name} must not contain leading or trailing whitespace"
        ));
    }
    Ok(Some(val))
}

fn build_auth_verifier<F>(
    cli: &CliConfig,
    env_lookup: F,
) -> Result<Option<Arc<RoomTicketVerifier>>, String>
where
    F: Fn(&str) -> Option<String>,
{
    let has_any_key_source = !cli.auth_hs256_secret_envs.is_empty()
        || !cli.auth_ed25519_pubkeys.is_empty()
        || !cli.auth_ed25519_pubkey_envs.is_empty()
        || cli.auth_keyring_file.is_some();

    if !has_any_key_source {
        if cli.require_auth {
            return Err(String::from(
                "--require-auth requires at least one verification key source",
            ));
        }
        return Ok(None);
    }

    let mut base_verifier: Option<RoomTicketVerifier> = None;
    if let Some(ref keyring_path) = cli.auth_keyring_file {
        let file = std::fs::File::open(keyring_path).map_err(|err| {
            format!(
                "failed to read --auth-keyring-file {}: {err}",
                keyring_path.display()
            )
        })?;
        let mut raw_bytes = Vec::new();
        file.take(MAX_KEYRING_FILE_BYTES + 1)
            .read_to_end(&mut raw_bytes)
            .map_err(|err| {
                format!(
                    "failed to read --auth-keyring-file {}: {err}",
                    keyring_path.display()
                )
            })?;
        if raw_bytes.len() as u64 > MAX_KEYRING_FILE_BYTES {
            return Err(format!(
                "--auth-keyring-file {} exceeds maximum size of {MAX_KEYRING_FILE_BYTES} bytes",
                keyring_path.display()
            ));
        }
        let json = String::from_utf8(raw_bytes).map_err(|_| {
            format!(
                "invalid --auth-keyring-file {}: file is not valid UTF-8",
                keyring_path.display()
            )
        })?;
        let parsed = RoomTicketVerifier::from_keyring_json(&json).map_err(|err| {
            format!(
                "invalid --auth-keyring-file {}: {err}",
                keyring_path.display()
            )
        })?;
        base_verifier = Some(parsed);
    }

    let mut extra_keys: Vec<VerificationKey> = Vec::new();

    for var_name in &cli.auth_hs256_secret_envs {
        let raw_secret = env_lookup(var_name)
            .filter(|val| !val.is_empty())
            .ok_or_else(|| {
                format!(
                    "environment variable {var_name} for --auth-hs256-secret-env is not set or empty"
                )
            })?;
        let secret_bytes = decode_hs256_secret_env_value(&raw_secret, var_name)?;
        let key = VerificationKey::hs256(None, secret_bytes)
            .map_err(|err| format!("invalid HS256 secret in env {var_name}: {err}"))?;
        extra_keys.push(key);
    }

    for raw_pub in &cli.auth_ed25519_pubkeys {
        let bytes = parse_ed25519_pubkey(raw_pub, "--auth-ed25519-pubkey")?;
        let key = VerificationKey::ed25519(None, bytes)
            .map_err(|err| format!("invalid --auth-ed25519-pubkey: {err}"))?;
        extra_keys.push(key);
    }

    for var_name in &cli.auth_ed25519_pubkey_envs {
        let raw_pub = env_lookup(var_name)
            .filter(|val| !val.is_empty())
            .ok_or_else(|| {
                format!(
                    "environment variable {var_name} for --auth-ed25519-pubkey-env is not set or empty"
                )
            })?;
        let bytes = parse_ed25519_pubkey(&raw_pub, var_name)?;
        let key = VerificationKey::ed25519(None, bytes)
            .map_err(|err| format!("invalid Ed25519 public key in env {var_name}: {err}"))?;
        extra_keys.push(key);
    }

    let mut verifier = match base_verifier {
        Some(mut v) => {
            v.add_keys(extra_keys)
                .map_err(|err| format!("failed to add verification keys: {err}"))?;
            v
        }
        None => RoomTicketVerifier::new(extra_keys)
            .map_err(|err| format!("failed to initialize room ticket verifier: {err}"))?,
    };

    if let Some(ref issuer) = cli.auth_issuer {
        verifier = verifier.with_issuer(issuer.clone());
    }
    if let Some(ref audience) = cli.auth_audience {
        verifier = verifier.with_audience(audience.clone());
    }
    if let Some(clock_skew_secs) = cli.auth_clock_skew_secs {
        verifier = verifier
            .with_clock_skew_secs(clock_skew_secs)
            .map_err(|err| format!("invalid --auth-clock-skew-secs: {err}"))?;
    }

    Ok(Some(Arc::new(verifier)))
}

enum ValidatedBackend {
    Memory,
    FileSystem {
        root: PathBuf,
        retention: SnapshotRetention,
    },
    Postgres {
        url: String,
        schema: Option<PostgresSchema>,
        pool_size: usize,
        tls_mode: PostgresTlsMode,
        retention: SnapshotRetention,
        install_schema: bool,
    },
}

fn validate_backend(args: ProviderCliArgs) -> ValidatedBackend {
    match args.provider_kind {
        ProviderKind::Memory => ValidatedBackend::Memory,
        ProviderKind::FileSystem => {
            let root = args.data_dir.unwrap_or_else(|| {
                exit_arg_error("--data-dir is required when --provider filesystem is set")
            });
            ValidatedBackend::FileSystem {
                root,
                retention: args.snapshot_retention,
            }
        }
        ProviderKind::Postgres => {
            let schema = resolve_postgres_schema(args.postgres_schema.as_deref(), |name| {
                std::env::var(name).ok()
            })
            .unwrap_or_else(|err| exit_arg_error(err));
            let url = args
                .database_url
                .or_else(|| {
                    std::env::var("ARCANINE_DATABASE_URL")
                        .ok()
                        .filter(|value| !value.is_empty())
                })
                .unwrap_or_else(|| {
                    exit_arg_error(
                        "--database-url or ARCANINE_DATABASE_URL is required when --provider postgres is set",
                    )
                });
            let tls_mode = match (
                args.postgres_tls.unwrap_or(CliPostgresTls::Require),
                args.postgres_ca_cert,
            ) {
                (CliPostgresTls::Disable, Some(_)) => exit_arg_error(
                    "--postgres-ca-cert cannot be combined with --postgres-tls disable",
                ),
                (CliPostgresTls::Prefer, Some(_)) => exit_arg_error(
                    "--postgres-ca-cert cannot be combined with --postgres-tls prefer",
                ),
                (CliPostgresTls::VerifyFull | CliPostgresTls::Require, Some(ca_path)) => {
                    let root_certs_pem = std::fs::read(&ca_path).unwrap_or_else(|err| {
                        exit_arg_error(format!(
                            "failed to read --postgres-ca-cert {}: {err}",
                            ca_path.display()
                        ))
                    });
                    PostgresTlsMode::VerifyFull { root_certs_pem }
                }
                (CliPostgresTls::VerifyFull | CliPostgresTls::Require, None) => {
                    PostgresTlsMode::Require
                }
                (CliPostgresTls::Prefer, None) => PostgresTlsMode::Prefer,
                (CliPostgresTls::Disable, None) => PostgresTlsMode::Disable,
            };
            ValidatedBackend::Postgres {
                url,
                schema,
                pool_size: args.postgres_pool_size,
                tls_mode,
                retention: args.snapshot_retention,
                install_schema: args.postgres_install_schema,
            }
        }
    }
}

fn open_provider(backend: ValidatedBackend) -> Result<AnyProvider, String> {
    match backend {
        ValidatedBackend::Memory => Ok(AnyProvider::Memory(MemoryProvider::default())),
        ValidatedBackend::FileSystem { root, retention } => {
            let fs_provider = FileSystemProvider::open(root)
                .map_err(|err| format!("failed to open filesystem provider: {err:?}"))?
                .with_snapshot_retention(retention);
            Ok(AnyProvider::FileSystem(fs_provider))
        }
        ValidatedBackend::Postgres {
            url,
            schema,
            pool_size,
            tls_mode,
            retention,
            install_schema,
        } => {
            let pg_config = PostgresProviderConfig::new(&url)
                .with_pool_size(pool_size)
                .with_tls_mode(tls_mode)
                .with_snapshot_retention(retention)
                .with_schema(schema);
            let pg_provider = PostgresProvider::connect_with_config(pg_config)
                .map_err(|err| format!("failed to connect PostgreSQL provider: {err:?}"))?;
            if install_schema {
                pg_provider
                    .install_schema()
                    .map_err(|err| format!("failed to install PostgreSQL schema: {err:?}"))?;
            }
            Ok(AnyProvider::Postgres(pg_provider))
        }
    }
}

fn run_list_scopes_subcommand(args: ListScopesArgs) {
    let backend = validate_backend(args.provider);
    let provider = open_provider(backend).unwrap_or_else(|err| {
        eprintln!("{err}");
        std::process::exit(1);
    });
    let mut scopes = provider
        .list_scopes(args.document_id)
        .unwrap_or_else(|err| {
            eprintln!(
                "failed to list scopes for document {}: {err:?}",
                args.document_id.to_hex()
            );
            std::process::exit(1);
        });
    scopes.sort();
    scopes.dedup();
    let scope_hexes: Vec<String> = scopes.iter().copied().map(ScopeId::to_hex).collect();
    let payload = serde_json::json!({
        "document_id": args.document_id.to_hex(),
        "scopes": scope_hexes,
    });
    println!("{payload}");
}

fn run_purge_document_subcommand(args: PurgeDocumentArgs) {
    let backend = validate_backend(args.provider);
    let provider = open_provider(backend).unwrap_or_else(|err| {
        eprintln!("{err}");
        std::process::exit(1);
    });
    let mut scopes = provider
        .list_scopes(args.document_id)
        .unwrap_or_else(|err| {
            eprintln!(
                "failed to list scopes for document {}: {err:?}",
                args.document_id.to_hex()
            );
            std::process::exit(1);
        });
    scopes.sort();
    scopes.dedup();
    // Check active room leases across ALL scopes BEFORE purging any scope so a busy document
    // never suffers a partial purge unless `--force` is passed.
    if !args.force {
        for &scope_id in &scopes {
            match provider.has_active_room_lease(args.document_id, scope_id) {
                Ok(true) => {
                    eprintln!(
                        "refusing to purge document {}: scope {} has an active room ownership lease (stop the owning relay or pass --force)",
                        args.document_id.to_hex(),
                        scope_id.to_hex()
                    );
                    std::process::exit(1);
                }
                Ok(false) => {}
                Err(err) => {
                    eprintln!(
                        "failed to check active room lease for document {} scope {}: {err:?}",
                        args.document_id.to_hex(),
                        scope_id.to_hex()
                    );
                    std::process::exit(1);
                }
            }
        }
    }
    let mut purged_scopes = Vec::with_capacity(scopes.len());
    let mut deleted_changes: u64 = 0;
    let mut deleted_snapshots: u64 = 0;
    let mut tombstoned = false;
    for scope_id in scopes {
        let outcome = provider
            .purge_scope(args.document_id, scope_id, args.mode)
            .unwrap_or_else(|err| {
                eprintln!(
                    "failed to purge document {} scope {}: {err:?}",
                    args.document_id.to_hex(),
                    scope_id.to_hex()
                );
                std::process::exit(1);
            });
        purged_scopes.push(scope_id.to_hex());
        deleted_changes = deleted_changes.saturating_add(outcome.deleted_changes);
        deleted_snapshots = deleted_snapshots.saturating_add(outcome.deleted_snapshots);
        tombstoned |= outcome.tombstoned;
    }
    let payload = serde_json::json!({
        "document_id": args.document_id.to_hex(),
        "purged_scopes": purged_scopes,
        "deleted_changes": deleted_changes,
        "deleted_snapshots": deleted_snapshots,
        "tombstoned": tombstoned,
    });
    println!("{payload}");
}

fn run_purge_scope_subcommand(args: PurgeScopeArgs) {
    let backend = validate_backend(args.provider);
    let provider = open_provider(backend).unwrap_or_else(|err| {
        eprintln!("{err}");
        std::process::exit(1);
    });
    if !args.force {
        match provider.has_active_room_lease(args.document_id, args.scope_id) {
            Ok(true) => {
                eprintln!(
                    "refusing to purge document {} scope {}: active room ownership lease exists (stop the owning relay or pass --force)",
                    args.document_id.to_hex(),
                    args.scope_id.to_hex()
                );
                std::process::exit(1);
            }
            Ok(false) => {}
            Err(err) => {
                eprintln!("failed to check active room lease: {err:?}");
                std::process::exit(1);
            }
        }
    }
    let outcome = provider
        .purge_scope(args.document_id, args.scope_id, args.mode)
        .unwrap_or_else(|err| {
            eprintln!("failed to purge scope: {err:?}");
            std::process::exit(1);
        });
    let payload = serde_json::json!({
        "document_id": args.document_id.to_hex(),
        "scope_id": args.scope_id.to_hex(),
        "deleted_changes": outcome.deleted_changes,
        "deleted_snapshots": outcome.deleted_snapshots,
        "tombstoned": outcome.tombstoned,
        "already_purged": outcome.already_purged,
    });
    println!("{payload}");
}

fn enumerate_filesystem_documents(root: &std::path::Path) -> Result<Vec<DocumentId>, String> {
    let mut docs = Vec::new();
    let entries = std::fs::read_dir(root).map_err(|err| {
        format!(
            "failed to read filesystem data dir {}: {err}",
            root.display()
        )
    })?;
    for entry in entries {
        let entry = entry.map_err(|err| format!("failed to iterate data dir: {err}"))?;
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if !file_type.is_dir() {
            continue;
        }
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        if let Ok(bytes) = parse_hex_16(&name, "document directory") {
            docs.push(DocumentId::from_bytes(bytes));
        }
    }
    docs.sort();
    Ok(docs)
}

fn run_prune_changes_subcommand(args: PruneChangesArgs) {
    let policy = PruneChangesPolicy::SnapshotAge {
        min_age_secs: args.min_age_secs,
        retain_tail: args.retain_tail,
    };
    let backend = validate_backend(args.provider);
    if args.document_id.is_none() && matches!(backend, ValidatedBackend::Postgres { .. }) {
        exit_arg_error(
            "prune-changes requires --document-id <HEX> when --provider postgres is set",
        );
    }
    let provider = open_provider(backend).unwrap_or_else(|err| {
        eprintln!("{err}");
        std::process::exit(1);
    });

    if let (Some(doc_id), Some(scope_id)) = (args.document_id, args.scope_id) {
        let report = prune_scope_changes(&provider, doc_id, scope_id, policy, args.chunk_size)
            .unwrap_or_else(|err| {
                eprintln!("failed to prune changes: {err:?}");
                std::process::exit(1);
            });
        let payload = serde_json::json!({
            "document_id": doc_id.to_hex(),
            "scope_id": scope_id.to_hex(),
            "pruned_rows": report.pruned_rows,
            "pruned_through_cursor": report.pruned_through_cursor,
            "high_water_cursor": report.high_water_cursor,
            "remaining_rows": report.remaining_rows,
        });
        println!("{payload}");
        return;
    }

    let doc_ids: Vec<DocumentId> = match args.document_id {
        Some(doc_id) => vec![doc_id],
        None => match &provider {
            AnyProvider::FileSystem(fs) => enumerate_filesystem_documents(fs.root())
                .unwrap_or_else(|err| {
                    eprintln!("{err}");
                    std::process::exit(1);
                }),
            AnyProvider::Memory(_) => Vec::new(),
            AnyProvider::Postgres(_) => unreachable!("validated above"),
        },
    };

    let mut scope_reports = Vec::new();
    let mut total_pruned: u64 = 0;
    let mut total_remaining: u64 = 0;
    for doc_id in doc_ids {
        let scopes = provider.list_scopes(doc_id).unwrap_or_else(|err| {
            eprintln!(
                "failed to list scopes for document {}: {err:?}",
                doc_id.to_hex()
            );
            std::process::exit(1);
        });
        for scope_id in scopes {
            let report = prune_scope_changes(&provider, doc_id, scope_id, policy, args.chunk_size)
                .unwrap_or_else(|err| {
                    eprintln!(
                        "failed to prune changes for document {} scope {}: {err:?}",
                        doc_id.to_hex(),
                        scope_id.to_hex()
                    );
                    std::process::exit(1);
                });
            total_pruned = total_pruned.saturating_add(report.pruned_rows);
            total_remaining = total_remaining.saturating_add(report.remaining_rows);
            scope_reports.push(serde_json::json!({
                "document_id": doc_id.to_hex(),
                "scope_id": scope_id.to_hex(),
                "pruned_rows": report.pruned_rows,
                "pruned_through_cursor": report.pruned_through_cursor,
                "high_water_cursor": report.high_water_cursor,
                "remaining_rows": report.remaining_rows,
            }));
        }
    }
    let payload = serde_json::json!({
        "scopes_pruned": scope_reports.len(),
        "pruned_rows": total_pruned,
        "remaining_rows": total_remaining,
        "scopes": scope_reports,
    });
    println!("{payload}");
}

async fn wait_for_shutdown_signal() {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};
        let mut sigterm = signal(SignalKind::terminate()).ok();
        let ctrl_c = tokio::signal::ctrl_c();
        tokio::select! {
            _ = ctrl_c => {}
            _ = async {
                match sigterm.as_mut() {
                    Some(stream) => {
                        let _ = stream.recv().await;
                    }
                    None => std::future::pending::<()>().await,
                }
            } => {}
        }
    }
    #[cfg(not(unix))]
    {
        let _ = tokio::signal::ctrl_c().await;
    }
}

struct ListenerTask {
    name: &'static str,
    stop: watch::Sender<bool>,
    handle: Option<tokio::task::JoinHandle<io::Result<()>>>,
}

impl ListenerTask {
    fn spawn<F>(name: &'static str, run: impl FnOnce(watch::Receiver<bool>) -> F) -> Self
    where
        F: Future<Output = io::Result<()>> + Send + 'static,
    {
        let (stop, receiver) = watch::channel(false);
        Self {
            name,
            stop,
            handle: Some(tokio::spawn(run(receiver))),
        }
    }

    async fn wait_for_exit(&mut self) -> bool {
        let Some(handle) = self.handle.as_mut() else {
            return true;
        };
        let result = handle.await;
        self.handle = None;
        match result {
            Ok(Ok(())) => true,
            Ok(Err(error)) => {
                eprintln!("{} listener failed: {error}", self.name);
                false
            }
            Err(error) => {
                eprintln!("{} listener task failed: {error}", self.name);
                false
            }
        }
    }

    async fn stop(mut self) -> bool {
        let _ = self.stop.send(true);
        if let Ok(clean) =
            tokio::time::timeout(Duration::from_millis(150), self.wait_for_exit()).await
        {
            return clean;
        }
        if let Some(handle) = self.handle {
            handle.abort();
        }
        eprintln!("{} listener did not stop in time", self.name);
        false
    }
}

async fn wait_for_signal_or_listener_exit(
    data: &mut ListenerTask,
    ops: &mut Option<ListenerTask>,
    shutdown_signal: impl Future<Output = ()>,
) -> bool {
    tokio::select! {
        biased;
        clean = data.wait_for_exit() => {
            if clean {
                eprintln!("--bind listener stopped unexpectedly");
            }
            false
        }
        clean = async {
            match ops.as_mut() {
                Some(ops) => ops.wait_for_exit().await,
                None => std::future::pending().await,
            }
        } => {
            if clean {
                eprintln!("--ops-bind listener stopped unexpectedly");
            }
            false
        }
        () = shutdown_signal => true,
    }
}

async fn stop_listeners(data: ListenerTask, ops: Option<ListenerTask>) -> bool {
    let (data_clean, ops_clean) = tokio::join!(data.stop(), async {
        match ops {
            Some(ops) => ops.stop().await,
            None => true,
        }
    });
    data_clean && ops_clean
}

fn main() {
    let command = parse_command(std::env::args().skip(1)).unwrap_or_else(|err| exit_arg_error(err));
    match command {
        CliCommand::Healthcheck(hc) => {
            match run_http_healthcheck(&hc.url, Duration::from_secs(hc.timeout_secs)) {
                Ok(_) => std::process::exit(0),
                Err(err) => {
                    eprintln!("{err}");
                    std::process::exit(1);
                }
            }
        }
        CliCommand::PrintPostgresSchema(args) => {
            let schema = resolve_postgres_schema(args.postgres_schema.as_deref(), |name| {
                std::env::var(name).ok()
            })
            .unwrap_or_else(|err| exit_arg_error(err));
            print!("{}", schema_sql_for(schema.as_ref()));
            let _ = std::io::stdout().flush();
        }
        CliCommand::ListScopes(args) => {
            run_list_scopes_subcommand(args);
        }
        CliCommand::PurgeScope(args) => {
            run_purge_scope_subcommand(args);
        }
        CliCommand::PurgeDocument(args) => {
            run_purge_document_subcommand(args);
        }
        CliCommand::PruneChanges(args) => {
            run_prune_changes_subcommand(args);
        }
        CliCommand::Serve(cli) => {
            let rt = tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()
                .unwrap_or_else(|err| {
                    eprintln!("failed to initialize Tokio runtime: {err}");
                    std::process::exit(1);
                });
            let exit_code = rt.block_on(run_serve(*cli));
            let _ = std::io::stdout().flush();
            let _ = std::io::stderr().flush();
            rt.shutdown_timeout(Duration::from_millis(250));
            std::process::exit(exit_code);
        }
    }
}

async fn run_serve(cli: CliConfig) -> i32 {
    let auth_verifier = build_auth_verifier(&cli, |name| std::env::var(name).ok())
        .unwrap_or_else(|err| exit_arg_error(err));
    if auth_verifier.is_none() {
        eprintln!(
            "WARNING: authentication is DISABLED (no Room Ticket keys configured). \
             Unauthenticated mode grants `structural` permissions to EVERY connected peer \
             and MUST NOT be used in production; configure `--require-auth` with a keyring \
             (`--auth-keyring-file`, `--auth-ed25519-pubkey-env`, or `--auth-hs256-secret-env`)."
        );
    }
    if cli.allow_unattributed_embedded && (cli.require_auth || auth_verifier.is_some()) {
        eprintln!(
            "WARNING: --allow-unattributed-embedded is enabled with authentication; \
             this flag is dev-only and MUST NEVER be used in production \
             (ticketed embedded changes without principal_id will be accepted; \
             spoofed principal_id mismatches remain refused)."
        );
    }
    let ops_bearer_token = load_required_token_env(
        cli.ops_bearer_token_env.as_deref(),
        "--ops-bearer-token-env",
        |name| std::env::var(name).ok(),
    )
    .unwrap_or_else(|err| exit_arg_error(err));
    let admin_bearer_token = load_required_token_env(
        cli.admin_token_env.as_deref(),
        "--admin-token-env",
        |name| std::env::var(name).ok(),
    )
    .unwrap_or_else(|err| exit_arg_error(err));

    let prune_policy = match cli.prune_changes_policy {
        CliPrunePolicy::Never => PruneChangesPolicy::Never,
        CliPrunePolicy::SnapshotAge => PruneChangesPolicy::SnapshotAge {
            min_age_secs: cli.prune_changes_min_age_secs,
            retain_tail: cli.prune_changes_retain_tail,
        },
    };
    let room_leases_enabled = cli.provider_kind == ProviderKind::Postgres && !cli.no_room_leases;
    let ops_config = OpsServerConfig {
        ops_bearer_token,
        allow_unauthenticated_metrics: cli.allow_unauthenticated_metrics,
        admin_bearer_token,
        ..OpsServerConfig::default()
    };
    if cli.ops_bind_addr.is_some()
        && ops_config.ops_bearer_token.is_none()
        && ops_config.allow_unauthenticated_metrics
    {
        eprintln!(
            "WARNING: `--ops-bind` is enabled with `--allow-unauthenticated-metrics` and WITHOUT \
             `--ops-bearer-token-env`; `/metrics` is unauthenticated on the ops listener."
        );
    }

    let CliConfig {
        bind_addr,
        ops_bind_addr,
        doc_bytes,
        scope_bytes,
        multi_room,
        max_rooms,
        provider_kind,
        data_dir,
        database_url,
        postgres_schema,
        postgres_tls,
        postgres_ca_cert,
        postgres_install_schema,
        postgres_pool_size,
        blocking_permits,
        room_config,
        snapshot_retention,
        catch_up_threshold_bytes,
        shutdown_timeout_secs,
        shutdown_flush_snapshots,
        room_lease_ttl_secs,
        allow_unattributed_embedded,
        ..
    } = cli;

    let backend = validate_backend(ProviderCliArgs {
        provider_kind,
        data_dir,
        database_url,
        postgres_schema,
        postgres_tls,
        postgres_ca_cert,
        postgres_install_schema,
        postgres_pool_size,
        snapshot_retention,
    });

    let relay_actor = ActorId::from_bytes([0xfe; 16]);

    let ops_listener = match ops_bind_addr {
        Some(ref addr) => {
            let listener = TcpListener::bind(addr).await.unwrap_or_else(|err| {
                eprintln!("failed to bind --ops-bind {addr}: {err}");
                std::process::exit(1);
            });
            Some(listener)
        }
        None => None,
    };

    if multi_room {
        let provider = tokio::task::spawn_blocking(move || open_provider(backend))
            .await
            .unwrap_or_else(|err| {
                eprintln!("provider startup task panicked: {err}");
                std::process::exit(1);
            })
            .unwrap_or_else(|err| {
                eprintln!("{err}");
                std::process::exit(1);
            });

        let max_loaded_rooms = max_rooms.unwrap_or(DEFAULT_MAX_LOADED_ROOMS);
        let mut multi_config = MultiRoomRelayConfig {
            room_config,
            relay_actor_id: relay_actor,
            max_loaded_rooms,
            blocking_permits,
            auth_verifier,
            allow_unattributed_embedded,
            room_leases_enabled,
            room_lease_ttl_secs,
            prune_changes_policy: prune_policy,
            ..MultiRoomRelayConfig::default()
        };
        if let Some(threshold) = catch_up_threshold_bytes {
            multi_config.catch_up_snapshot_threshold_bytes = threshold;
        }
        let relay = MultiRoomWebSocketRelay::new(provider, multi_config);

        let listener = TcpListener::bind(&bind_addr).await.unwrap_or_else(|err| {
            eprintln!("failed to bind {bind_addr}: {err}");
            std::process::exit(1);
        });
        let local_addr = listener.local_addr().unwrap_or_else(|err| {
            eprintln!("failed to query local_addr: {err}");
            std::process::exit(1);
        });

        let mut ops_server = ops_listener.map(|ops_tcp| {
            let ops_addr = ops_tcp.local_addr().unwrap_or_else(|err| {
                eprintln!("failed to query --ops-bind local_addr: {err}");
                std::process::exit(1);
            });
            println!("ARCA9_OPS_LISTENING http://{ops_addr}");
            ListenerTask::spawn("--ops-bind", |stop| {
                relay.run_ops_listener(ops_tcp, ops_config, stop)
            })
        });

        println!(
            "ARCANINE_RELAY_LISTENING ws://{local_addr} mode=multi-room max_rooms={max_loaded_rooms}"
        );
        let _ = std::io::stdout().flush();

        let mut data_listener =
            ListenerTask::spawn("--bind", |stop| relay.run_data_listener(listener, stop));
        let signal_shutdown = wait_for_signal_or_listener_exit(
            &mut data_listener,
            &mut ops_server,
            wait_for_shutdown_signal(),
        )
        .await;

        // Keep `--bind` responding to `/healthz` (200), `/readyz` (503 draining), and
        // new WS upgrades (503 Retry-After: 1) while draining active connections & snapshots.
        let report = relay
            .shutdown(
                Duration::from_secs(shutdown_timeout_secs),
                shutdown_flush_snapshots,
            )
            .await;

        let listeners_clean = stop_listeners(data_listener, ops_server).await;
        let _ = tokio::time::timeout(
            Duration::from_millis(500),
            tokio::task::spawn_blocking(move || drop(relay)),
        )
        .await;
        return if signal_shutdown && report.clean && listeners_clean {
            0
        } else {
            1
        };
    }

    let document_id = DocumentId::from_bytes(doc_bytes);
    let scope_id = ScopeId::from_bytes(scope_bytes);
    let single_owner_id = RoomLeaseOwnerId::random();

    let provider = tokio::task::spawn_blocking(move || open_provider(backend))
        .await
        .unwrap_or_else(|err| {
            eprintln!("provider startup task panicked: {err}");
            std::process::exit(1);
        })
        .unwrap_or_else(|err| {
            eprintln!("{err}");
            std::process::exit(1);
        });

    let lease = if room_leases_enabled {
        match acquire_single_room_lease_with_retry(
            &provider,
            document_id,
            scope_id,
            single_owner_id,
            room_lease_ttl_secs,
            DEFAULT_ROOM_LEASE_ACQUIRE_RETRY_BUDGET,
        )
        .await
        {
            Ok(acquired) => Some(acquired),
            Err(err) => {
                eprintln!("failed to acquire room lease: {err:?}");
                return 1;
            }
        }
    } else {
        None
    };

    let room_provider = provider.clone();
    let room =
        match tokio::task::spawn_blocking(move || -> Result<RelayRoom<AnyProvider>, String> {
            let res = RelayRoom::recover_with_lease(
                room_provider.clone(),
                document_id,
                scope_id,
                relay_actor,
                room_config,
                lease,
            )
            .map_err(|err| format!("failed to initialize RelayRoom: {err:?}"));
            if res.is_err() {
                if let Some(l) = lease {
                    let _ = room_provider.release_room_lease(
                        document_id,
                        scope_id,
                        l.owner_id,
                        l.fencing_generation,
                    );
                }
            }
            res
        })
        .await
        {
            Ok(Ok(room)) => room,
            Ok(Err(err)) => {
                eprintln!("{err}");
                return 1;
            }
            Err(err) => {
                eprintln!("provider startup task panicked: {err}");
                if let Some(l) = lease {
                    let _ = tokio::task::spawn_blocking(move || {
                        provider.release_room_lease(
                            document_id,
                            scope_id,
                            l.owner_id,
                            l.fencing_generation,
                        )
                    })
                    .await;
                }
                return 1;
            }
        };

    let mut relay = WebSocketRelay::new(room)
        .with_blocking_permits(blocking_permits)
        .with_prune_changes_policy(prune_policy)
        .with_allow_unattributed_embedded(allow_unattributed_embedded);
    if let Some(threshold) = catch_up_threshold_bytes {
        relay = relay.with_catch_up_snapshot_threshold_bytes(threshold);
    }
    if let Some(verifier) = auth_verifier {
        relay = relay.with_auth_verifier(verifier);
    }

    let listener = match bind_single_room_listener_or_release(&relay, &bind_addr).await {
        Ok(listener) => listener,
        Err(err) => {
            eprintln!("failed to bind {bind_addr}: {err}");
            return 1;
        }
    };
    let local_addr = match listener.local_addr() {
        Ok(addr) => addr,
        Err(err) => {
            eprintln!("failed to query local_addr: {err}");
            let _ = relay.shutdown(Duration::from_secs(2), false).await;
            return 1;
        }
    };

    let mut ops_server = match ops_listener {
        Some(ops_tcp) => match ops_tcp.local_addr() {
            Ok(ops_addr) => {
                println!("ARCA9_OPS_LISTENING http://{ops_addr}");
                Some(ListenerTask::spawn("--ops-bind", |stop| {
                    relay.run_ops_listener(ops_tcp, ops_config, stop)
                }))
            }
            Err(err) => {
                eprintln!("failed to query --ops-bind local_addr: {err}");
                let _ = relay.shutdown(Duration::from_secs(2), false).await;
                return 1;
            }
        },
        None => None,
    };

    if room_leases_enabled {
        relay.start_single_room_lease_renewal(None);
    }

    println!(
        "ARCANINE_RELAY_LISTENING ws://{local_addr} document_id={} scope_id={}",
        format_hex_16(&doc_bytes),
        format_hex_16(&scope_bytes)
    );
    let _ = std::io::stdout().flush();

    let mut data_listener =
        ListenerTask::spawn("--bind", |stop| relay.run_data_listener(listener, stop));
    let signal_shutdown = wait_for_signal_or_listener_exit(
        &mut data_listener,
        &mut ops_server,
        wait_for_shutdown_signal(),
    )
    .await;

    let report = relay
        .shutdown(
            Duration::from_secs(shutdown_timeout_secs),
            shutdown_flush_snapshots,
        )
        .await;

    let listeners_clean = stop_listeners(data_listener, ops_server).await;
    let _ = tokio::time::timeout(
        Duration::from_millis(500),
        tokio::task::spawn_blocking(move || drop(relay)),
    )
    .await;
    if signal_shutdown && report.clean && listeners_clean {
        0
    } else {
        1
    }
}

async fn acquire_single_room_lease_with_retry<P>(
    provider: &P,
    document_id: DocumentId,
    scope_id: ScopeId,
    owner_id: RoomLeaseOwnerId,
    ttl_secs: u64,
    retry_budget: Duration,
) -> Result<RoomLease, ProviderError>
where
    P: DurableDocumentStore + Clone + Send + Sync + 'static,
{
    let retry_deadline = std::time::Instant::now() + retry_budget;
    let mut backoff = Duration::from_millis(50);
    loop {
        let p = provider.clone();
        let res = tokio::task::spawn_blocking(move || {
            p.acquire_room_lease(document_id, scope_id, owner_id, ttl_secs)
        })
        .await
        .map_err(|join_err| {
            ProviderError::Io(format!("room lease acquire task panicked: {join_err}"))
        })?;
        match res {
            Ok(lease) => return Ok(lease),
            Err(err @ ProviderError::LeaseHeld { .. }) => {
                let now = std::time::Instant::now();
                if now >= retry_deadline {
                    return Err(err);
                }
                let sleep_dur = backoff.min(retry_deadline.saturating_duration_since(now));
                tokio::time::sleep(sleep_dur).await;
                backoff = (backoff + Duration::from_millis(50)).min(Duration::from_millis(250));
            }
            Err(err) => return Err(err),
        }
    }
}

async fn bind_single_room_listener_or_release<P>(
    relay: &WebSocketRelay<P>,
    bind_addr: &str,
) -> Result<TcpListener, std::io::Error>
where
    P: DurableDocumentStore + Clone + Send + Sync + 'static,
{
    match TcpListener::bind(bind_addr).await {
        Ok(listener) => Ok(listener),
        Err(err) => {
            let _ = relay.shutdown(Duration::from_secs(2), false).await;
            Err(err)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use collab_relay::SealPolicy;

    #[tokio::test]
    async fn supervisor_observes_failure_of_either_listener() {
        async fn wait_for_stop(mut stop: watch::Receiver<bool>) -> io::Result<()> {
            let _ = stop.wait_for(|stopped| *stopped).await;
            Ok(())
        }

        for failing_listener in ["--bind", "--ops-bind"] {
            let start_listener = |name| {
                ListenerTask::spawn(name, |stop| async move {
                    if name == failing_listener {
                        return Err(io::ErrorKind::PermissionDenied.into());
                    }
                    wait_for_stop(stop).await
                })
            };
            let mut data = start_listener("--bind");
            let mut ops = Some(start_listener("--ops-bind"));
            let signal_shutdown = tokio::time::timeout(
                Duration::from_secs(2),
                wait_for_signal_or_listener_exit(&mut data, &mut ops, std::future::pending()),
            )
            .await
            .expect("the supervisor should observe either failed listener without a signal");
            assert!(!signal_shutdown);
            assert!(stop_listeners(data, ops).await);
        }

        let mut data = ListenerTask::spawn("--bind", wait_for_stop);
        let mut ops = None;
        assert!(wait_for_signal_or_listener_exit(&mut data, &mut ops, async {}).await);
        assert!(stop_listeners(data, ops).await);
    }

    #[test]
    fn parse_seal_policy_accepts_triggered_and_anytime_and_rejects_invalid() {
        assert_eq!(
            parse_seal_policy("triggered").unwrap(),
            SealPolicy::TriggeredByLimit
        );
        assert_eq!(parse_seal_policy("anytime").unwrap(), SealPolicy::Anytime);
        assert!(parse_seal_policy("always").is_err());
    }

    #[test]
    fn parse_cli_args_defaults_pool_size_and_blocking_permits() {
        let cli = parse_cli_args(std::iter::empty::<&str>()).unwrap();
        assert_eq!(cli.provider_kind, ProviderKind::Memory);
        assert_eq!(cli.postgres_pool_size, DEFAULT_POSTGRES_POOL_SIZE);
        assert_eq!(cli.blocking_permits, DEFAULT_BLOCKING_PERMITS);
        assert_eq!(cli.shutdown_timeout_secs, DEFAULT_SHUTDOWN_TIMEOUT_SECS);
        assert!(!cli.shutdown_flush_snapshots);
        assert_eq!(cli.room_lease_ttl_secs, DEFAULT_ROOM_LEASE_TTL_SECS);
        assert!(!cli.no_room_leases);
        assert_eq!(cli.prune_changes_policy, CliPrunePolicy::Never);
        assert_eq!(
            cli.prune_changes_min_age_secs,
            DEFAULT_PRUNE_CHANGES_MIN_AGE_SECS
        );
        assert_eq!(
            cli.prune_changes_retain_tail,
            DEFAULT_PRUNE_CHANGES_RETAIN_TAIL
        );
    }

    #[test]
    fn parse_cli_args_accepts_valid_pool_size_and_blocking_permits_overrides() {
        let cli = parse_cli_args([
            "--multi-room",
            "--provider",
            "postgres",
            "--database-url",
            "postgres://user:pass@localhost:5432/arca",
            "--postgres-pool-size",
            "32",
            "--blocking-permits",
            "128",
        ])
        .unwrap();
        assert!(cli.multi_room);
        assert_eq!(cli.provider_kind, ProviderKind::Postgres);
        assert_eq!(cli.postgres_pool_size, 32);
        assert_eq!(cli.blocking_permits, 128);

        let mem_cli = parse_cli_args(["--blocking-permits", "16"]).unwrap();
        assert_eq!(mem_cli.provider_kind, ProviderKind::Memory);
        assert_eq!(mem_cli.blocking_permits, 16);
    }

    #[test]
    fn parse_cli_args_rejects_zero_invalid_and_misplaced_pool_and_permit_flags() {
        for bad in [
            vec!["--provider", "postgres", "--postgres-pool-size", "0"],
            vec!["--provider", "postgres", "--postgres-pool-size", "abc"],
            vec!["--provider", "postgres", "--postgres-pool-size", "-4"],
            vec!["--provider", "postgres", "--postgres-pool-size"],
            vec!["--postgres-pool-size", "16"], // invalid without --provider postgres
            vec!["--postgres-schema", "arca9"], // invalid without --provider postgres
            vec!["--blocking-permits", "0"],
            vec!["--blocking-permits", "xyz"],
            vec!["--blocking-permits", "-1"],
            vec!["--blocking-permits"],
            vec!["--ops-bearer-token-env", "OPS_TOK"], // requires --ops-bind
            vec!["--admin-token-env", "ADM_TOK"],      // requires --ops-bind
            vec!["--shutdown-timeout-secs", "0"],
            vec!["--room-lease-ttl-secs", "2"], // below MIN_CLI_ROOM_LEASE_TTL_SECS=3
            vec!["--prune-changes-policy", "invalid"],
        ] {
            let err =
                parse_cli_args(bad.clone()).expect_err(&format!("expected error for {bad:?}"));
            assert!(
                !err.is_empty(),
                "error message for {bad:?} must be descriptive"
            );
        }
    }

    #[test]
    fn parse_cli_args_parses_all_adr0031_production_ops_flags() {
        let cli = parse_cli_args([
            "--bind",
            "0.0.0.0:8080",
            "--ops-bind",
            "127.0.0.1:9090",
            "--ops-bearer-token-env",
            "OPS_TOKEN",
            "--admin-token-env",
            "ADMIN_TOKEN",
            "--multi-room",
            "--provider",
            "postgres",
            "--postgres-schema",
            "arca9",
            "--shutdown-timeout-secs",
            "20",
            "--shutdown-flush-snapshots",
            "--room-lease-ttl-secs",
            "30",
            "--no-room-leases",
            "--prune-changes-policy",
            "snapshot-age",
            "--prune-changes-min-age-secs",
            "120",
            "--prune-changes-retain-tail",
            "64",
        ])
        .unwrap();
        assert_eq!(cli.ops_bind_addr.as_deref(), Some("127.0.0.1:9090"));
        assert_eq!(cli.ops_bearer_token_env.as_deref(), Some("OPS_TOKEN"));
        assert_eq!(cli.admin_token_env.as_deref(), Some("ADMIN_TOKEN"));
        assert_eq!(cli.postgres_schema.as_deref(), Some("arca9"));
        assert_eq!(cli.shutdown_timeout_secs, 20);
        assert!(cli.shutdown_flush_snapshots);
        assert_eq!(cli.room_lease_ttl_secs, 30);
        assert!(cli.no_room_leases);
        assert_eq!(cli.prune_changes_policy, CliPrunePolicy::SnapshotAge);
        assert_eq!(cli.prune_changes_min_age_secs, 120);
        assert_eq!(cli.prune_changes_retain_tail, 64);
    }

    #[test]
    fn parse_subcommands_healthcheck_schema_purge_and_prune() {
        match parse_command([
            "healthcheck",
            "--url",
            "http://127.0.0.1:8080/readyz",
            "--timeout-secs",
            "5",
        ])
        .unwrap()
        {
            CliCommand::Healthcheck(hc) => {
                assert_eq!(hc.url, "http://127.0.0.1:8080/readyz");
                assert_eq!(hc.timeout_secs, 5);
            }
            other => panic!("expected Healthcheck, got {other:?}"),
        }

        match parse_command(["print-postgres-schema", "--postgres-schema", "arca9"]).unwrap() {
            CliCommand::PrintPostgresSchema(args) => {
                assert_eq!(args.postgres_schema.as_deref(), Some("arca9"));
            }
            other => panic!("expected PrintPostgresSchema, got {other:?}"),
        }

        let doc_hex = "11".repeat(16);
        let scope_hex = "22".repeat(16);
        match parse_command([
            "purge-scope",
            "--document",
            &doc_hex,
            "--scope",
            &scope_hex,
            "--mode",
            "hard-delete",
            "--force",
            "--provider",
            "filesystem",
            "--data-dir",
            "/tmp/arca9",
        ])
        .unwrap()
        {
            CliCommand::PurgeScope(args) => {
                assert_eq!(args.document_id.to_hex(), doc_hex);
                assert_eq!(args.scope_id.to_hex(), scope_hex);
                assert_eq!(args.mode, PurgeMode::HardDelete);
                assert!(args.force);
                assert_eq!(args.provider.provider_kind, ProviderKind::FileSystem);
            }
            other => panic!("expected PurgeScope, got {other:?}"),
        }

        match parse_command([
            "prune-changes",
            "--document-id",
            &doc_hex,
            "--scope-id",
            &scope_hex,
            "--min-age-secs",
            "0",
            "--retain-tail",
            "4",
            "--chunk-size",
            "50",
            "--provider",
            "filesystem",
            "--data-dir",
            "/tmp/arca9",
        ])
        .unwrap()
        {
            CliCommand::PruneChanges(args) => {
                assert_eq!(args.document_id.unwrap().to_hex(), doc_hex);
                assert_eq!(args.scope_id.unwrap().to_hex(), scope_hex);
                assert_eq!(args.min_age_secs, 0);
                assert_eq!(args.retain_tail, 4);
                assert_eq!(args.chunk_size, 50);
            }
            other => panic!("expected PruneChanges, got {other:?}"),
        }

        // resolve_postgres_schema precedence & validation
        let schema = resolve_postgres_schema(Some("arca9"), |_| Some("other".into()))
            .unwrap()
            .unwrap();
        assert_eq!(schema.as_str(), "arca9");
        let env_schema = resolve_postgres_schema(None, |k| {
            (k == "ARCA9_POSTGRES_SCHEMA").then(|| String::from("arca9_prod"))
        })
        .unwrap()
        .unwrap();
        assert_eq!(env_schema.as_str(), "arca9_prod");
        assert!(resolve_postgres_schema(Some("pg_catalog"), |_| None).is_err());
        assert!(resolve_postgres_schema(Some("Bad-Name"), |_| None).is_err());
    }

    #[test]
    fn parse_cli_args_rejects_blocking_permits_exceeding_semaphore_max() {
        let max_permits = tokio::sync::Semaphore::MAX_PERMITS;
        let max_str = max_permits.to_string();
        let cli = parse_cli_args(["--blocking-permits", max_str.as_str()]).unwrap();
        assert_eq!(cli.blocking_permits, max_permits);

        for too_large in [max_permits + 1, usize::MAX] {
            let val = too_large.to_string();
            let err = parse_cli_args(["--blocking-permits", val.as_str()])
                .expect_err("permits above Semaphore::MAX_PERMITS must be rejected");
            assert!(
                err.contains("--blocking-permits"),
                "unexpected error message: {err}"
            );
        }
    }

    #[test]
    fn parse_cli_args_enforces_fail_closed_require_auth_and_parses_all_auth_flags() {
        // --require-auth without any key source must fail closed!
        let err = parse_cli_args(["--require-auth"]).unwrap_err();
        assert!(err.contains("--require-auth"));

        // Auth options without any key source must fail closed!
        assert!(parse_cli_args(["--auth-issuer", "https://auth.example"]).is_err());
        assert!(parse_cli_args(["--auth-audience", "arcanine"]).is_err());
        assert!(parse_cli_args(["--auth-clock-skew-secs", "10"]).is_err());

        // Invalid clock skew rejected
        assert!(parse_cli_args([
            "--auth-hs256-secret-env",
            "MY_SECRET",
            "--auth-clock-skew-secs",
            "-1",
        ])
        .is_err());

        // All auth flags together parse cleanly
        let ed_hex = "00".repeat(32);
        let cli = parse_cli_args([
            "--require-auth",
            "--auth-hs256-secret-env",
            "HS_ENV",
            "--auth-ed25519-pubkey",
            &ed_hex,
            "--auth-ed25519-pubkey-env",
            "ED_ENV",
            "--auth-keyring-file",
            "/tmp/keyring.json",
            "--auth-issuer",
            "https://issuer.example",
            "--auth-audience",
            "arcanine-relay",
            "--auth-clock-skew-secs",
            "0",
        ])
        .unwrap();
        assert!(cli.require_auth);
        assert_eq!(cli.auth_hs256_secret_envs, vec!["HS_ENV"]);
        assert_eq!(cli.auth_ed25519_pubkeys, vec![ed_hex]);
        assert_eq!(cli.auth_ed25519_pubkey_envs, vec!["ED_ENV"]);
        assert_eq!(
            cli.auth_keyring_file,
            Some(PathBuf::from("/tmp/keyring.json"))
        );
        assert_eq!(cli.auth_issuer.as_deref(), Some("https://issuer.example"));
        assert_eq!(cli.auth_audience.as_deref(), Some("arcanine-relay"));
        assert_eq!(cli.auth_clock_skew_secs, Some(0));
    }

    #[test]
    fn build_auth_verifier_loads_env_keys_and_never_leaks_secret_values_in_errors() {
        // Missing env var fails closed
        let cli = parse_cli_args(["--auth-hs256-secret-env", "MISSING_SECRET"]).unwrap();
        let err = build_auth_verifier(&cli, |_| None).unwrap_err();
        assert!(err.contains("MISSING_SECRET"));

        // Weak secret fails closed without printing secret value
        let weak_secret = "too-short-secret-value";
        let err = build_auth_verifier(&cli, |_| Some(weak_secret.to_owned())).unwrap_err();
        assert!(!err.contains(weak_secret));

        // Valid raw UTF-8 HS256 secret + base64url Ed25519 pubkey build verifier
        let strong_secret = "0123456789abcdef0123456789abcdef-strong";
        let ed_b64 = URL_SAFE_NO_PAD.encode([0x42u8; 32]);
        let cli = parse_cli_args([
            "--require-auth",
            "--auth-hs256-secret-env",
            "HS_KEY",
            "--auth-ed25519-pubkey-env",
            "ED_KEY",
            "--auth-issuer",
            "https://iss.test",
            "--auth-audience",
            "aud.test",
            "--auth-clock-skew-secs",
            "12",
        ])
        .unwrap();
        let verifier = build_auth_verifier(&cli, |k| match k {
            "HS_KEY" => Some(strong_secret.to_owned()),
            "ED_KEY" => Some(ed_b64.clone()),
            _ => None,
        })
        .unwrap()
        .expect("verifier must be enabled when keys are configured");
        assert_eq!(verifier.key_count(), 2);
        assert_eq!(verifier.issuer(), Some("https://iss.test"));
        assert_eq!(verifier.audience(), Some("aud.test"));
        assert_eq!(verifier.clock_skew_secs(), 12);

        // base64url:-prefixed HS256 secret also works
        let raw_32 = [0x99u8; 32];
        let prefixed = format!("base64url:{}", URL_SAFE_NO_PAD.encode(raw_32));
        let cli_b64 = parse_cli_args(["--auth-hs256-secret-env", "B64_KEY"]).unwrap();
        let v_b64 = build_auth_verifier(&cli_b64, |_| Some(prefixed.clone()))
            .unwrap()
            .unwrap();
        assert_eq!(v_b64.key_count(), 1);
    }

    #[test]
    fn parse_cli_args_rejects_duplicate_single_value_auth_flags_and_excessive_clock_skew() {
        // m6: duplicate single-value auth flags must fail closed
        for bad in [
            vec![
                "--auth-keyring-file",
                "/tmp/a.json",
                "--auth-keyring-file",
                "/tmp/b.json",
            ],
            vec![
                "--auth-hs256-secret-env",
                "S",
                "--auth-issuer",
                "https://a",
                "--auth-issuer",
                "https://b",
            ],
            vec![
                "--auth-hs256-secret-env",
                "S",
                "--auth-audience",
                "aud-a",
                "--auth-audience",
                "aud-b",
            ],
            vec![
                "--auth-hs256-secret-env",
                "S",
                "--auth-clock-skew-secs",
                "10",
                "--auth-clock-skew-secs",
                "20",
            ],
        ] {
            let err =
                parse_cli_args(bad.clone()).expect_err(&format!("expected error for {bad:?}"));
            assert!(!err.is_empty());
        }

        // m2: clock skew ceiling (<= 3600)
        let ok = parse_cli_args([
            "--auth-hs256-secret-env",
            "S",
            "--auth-clock-skew-secs",
            "3600",
        ])
        .unwrap();
        assert_eq!(ok.auth_clock_skew_secs, Some(3600));

        for bad_skew in ["3601", "18446744073709551615"] {
            let err = parse_cli_args([
                "--auth-hs256-secret-env",
                "S",
                "--auth-clock-skew-secs",
                bad_skew,
            ])
            .expect_err(&format!("expected error for skew {bad_skew}"));
            assert!(err.contains("--auth-clock-skew-secs"));
        }
    }

    #[test]
    fn build_auth_verifier_caps_keyring_file_size_at_256_kib() {
        let mut path = std::env::temp_dir();
        let unique = format!(
            "arcanine-oversized-keyring-{}-{}.json",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        );
        path.push(unique);

        let oversized = vec![b' '; 256 * 1024 + 1];
        std::fs::write(&path, &oversized).unwrap();
        let cli = parse_cli_args(["--auth-keyring-file", path.to_str().unwrap()]).unwrap();
        let res = build_auth_verifier(&cli, |_| None);
        let _ = std::fs::remove_file(&path);

        let err = res.expect_err("keyring file > 256 KiB must fail closed");
        assert!(
            err.contains("exceeds maximum size"),
            "expected size-cap error, got: {err}"
        );
    }

    #[tokio::test]
    async fn single_room_lease_acquire_retries_lease_held_within_budget_and_releases_on_bind_failure(
    ) {
        let provider = MemoryProvider::default();
        let doc = DocumentId::from_bytes([0xb1; 16]);
        let scope = ScopeId::from_bytes([0xb1; 16]);
        let owner1 = RoomLeaseOwnerId::from_bytes([0x11; 16]);
        let owner2 = RoomLeaseOwnerId::from_bytes([0x22; 16]);

        // Hold lease with owner1, then release after 120ms while owner2 retries within <= 2s budget.
        let lease1 = provider.acquire_room_lease(doc, scope, owner1, 15).unwrap();
        let p_rel = provider.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(120)).await;
            p_rel
                .release_room_lease(doc, scope, owner1, lease1.fencing_generation)
                .unwrap();
        });

        let lease2 = acquire_single_room_lease_with_retry(
            &provider,
            doc,
            scope,
            owner2,
            15,
            DEFAULT_ROOM_LEASE_ACQUIRE_RETRY_BUDGET,
        )
        .await
        .expect("single-room retry must absorb rolling-deploy LeaseHeld release");
        assert_eq!(lease2.fencing_generation, 2);
        assert!(provider.has_active_room_lease(doc, scope).unwrap());

        // Occupying bind_addr forces TcpListener::bind failure; helper MUST release lease2!
        let room = RelayRoom::recover_with_lease(
            provider.clone(),
            doc,
            scope,
            ActorId::from_bytes([0xfe; 16]),
            RelayRoomConfig::default(),
            Some(lease2),
        )
        .unwrap();
        let relay = WebSocketRelay::new(room);

        let occupied = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let occupied_addr = occupied.local_addr().unwrap().to_string();
        let bind_err = bind_single_room_listener_or_release(&relay, &occupied_addr)
            .await
            .expect_err("bind to already-occupied address must fail");
        assert_eq!(bind_err.kind(), std::io::ErrorKind::AddrInUse);
        assert!(
            !provider.has_active_room_lease(doc, scope).unwrap(),
            "acquired single-room lease must be released on TcpListener::bind failure"
        );
        drop(occupied);
    }

    #[test]
    fn wave_b_cli_defaults_are_fail_closed_and_opt_out_flags_parse() {
        let default_cfg = parse_cli_args(std::iter::empty::<&str>()).unwrap();
        assert!(
            default_cfg.room_config.refuse_conflicting_definitions,
            "refuse_conflicting_definitions must default to true (fail-closed)"
        );
        assert!(
            !default_cfg.allow_unattributed_embedded,
            "allow_unattributed_embedded must default to false (fail-closed)"
        );

        let opt_out = parse_cli_args([
            "--allow-conflicting-definitions",
            "--allow-unattributed-embedded",
        ])
        .unwrap();
        assert!(!opt_out.room_config.refuse_conflicting_definitions);
        assert!(opt_out.allow_unattributed_embedded);
    }

    #[test]
    fn parse_subcommands_list_scopes_and_purge_document() {
        let doc_hex = "33".repeat(16);
        match parse_command([
            "list-scopes",
            "--document-id",
            &doc_hex,
            "--provider",
            "filesystem",
            "--data-dir",
            "/tmp/arca9-list",
        ])
        .unwrap()
        {
            CliCommand::ListScopes(args) => {
                assert_eq!(args.document_id.to_hex(), doc_hex);
                assert_eq!(args.provider.provider_kind, ProviderKind::FileSystem);
                assert_eq!(
                    args.provider.data_dir,
                    Some(PathBuf::from("/tmp/arca9-list"))
                );
            }
            other => panic!("expected ListScopes, got {other:?}"),
        }

        // Default purge-document mode is Tombstone and force is false.
        match parse_command([
            "purge-document",
            "--document",
            &doc_hex,
            "--provider",
            "filesystem",
            "--data-dir",
            "/tmp/arca9-purge",
        ])
        .unwrap()
        {
            CliCommand::PurgeDocument(args) => {
                assert_eq!(args.document_id.to_hex(), doc_hex);
                assert_eq!(args.mode, PurgeMode::Tombstone);
                assert!(!args.force);
                assert_eq!(args.provider.provider_kind, ProviderKind::FileSystem);
            }
            other => panic!("expected PurgeDocument, got {other:?}"),
        }

        // Explicit --mode hard-delete and --force parse cleanly.
        match parse_command([
            "purge-document",
            "--document-id",
            &doc_hex,
            "--mode",
            "hard-delete",
            "--force",
            "--provider",
            "postgres",
            "--postgres-schema",
            "arca9",
        ])
        .unwrap()
        {
            CliCommand::PurgeDocument(args) => {
                assert_eq!(args.document_id.to_hex(), doc_hex);
                assert_eq!(args.mode, PurgeMode::HardDelete);
                assert!(args.force);
                assert_eq!(args.provider.provider_kind, ProviderKind::Postgres);
                assert_eq!(args.provider.postgres_schema.as_deref(), Some("arca9"));
            }
            other => panic!("expected PurgeDocument, got {other:?}"),
        }

        // Missing --document-id or bad args fail closed.
        assert!(parse_command(["list-scopes", "--provider", "memory"]).is_err());
        assert!(parse_command(["list-scopes", "--document-id", "not-hex"]).is_err());
        assert!(parse_command(["purge-document", "--provider", "memory"]).is_err());
        assert!(
            parse_command(["purge-document", "--document-id", &doc_hex, "--mode", "bad"]).is_err()
        );
    }
}
