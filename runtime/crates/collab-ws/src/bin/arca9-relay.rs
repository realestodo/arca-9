use std::io::{Read, Write};
use std::num::NonZeroUsize;
use std::path::PathBuf;
use std::sync::Arc;

use base64::engine::general_purpose::{URL_SAFE, URL_SAFE_NO_PAD};
use base64::Engine as _;
use collab_provider::{
    AnyProvider, FileSystemProvider, MemoryProvider, PostgresProvider, PostgresTlsMode,
    SnapshotRetention, DEFAULT_POSTGRES_POOL_SIZE,
};
use collab_relay::{RelayRoom, RelayRoomConfig, SealPolicy};
use collab_types::{ActorId, DocumentId, ScopeId};
use collab_ws::{
    MultiRoomRelayConfig, MultiRoomWebSocketRelay, RoomTicketVerifier, VerificationKey,
    WebSocketRelay, DEFAULT_BLOCKING_PERMITS, DEFAULT_MAX_LOADED_ROOMS, MAX_CLOCK_SKEW_SECS,
};
use tokio::net::TcpListener;

const MAX_KEYRING_FILE_BYTES: u64 = 256 * 1024;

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

#[derive(Debug, Clone, PartialEq, Eq)]
struct CliConfig {
    bind_addr: String,
    doc_bytes: [u8; 16],
    scope_bytes: [u8; 16],
    multi_room: bool,
    max_rooms: Option<usize>,
    provider_kind: ProviderKind,
    data_dir: Option<PathBuf>,
    database_url: Option<String>,
    postgres_tls: Option<CliPostgresTls>,
    postgres_ca_cert: Option<PathBuf>,
    postgres_install_schema: bool,
    postgres_pool_size: usize,
    blocking_permits: usize,
    room_config: RelayRoomConfig,
    snapshot_retention: SnapshotRetention,
    catch_up_threshold_bytes: Option<usize>,
    require_auth: bool,
    auth_hs256_secret_envs: Vec<String>,
    auth_ed25519_pubkeys: Vec<String>,
    auth_ed25519_pubkey_envs: Vec<String>,
    auth_keyring_file: Option<PathBuf>,
    auth_issuer: Option<String>,
    auth_audience: Option<String>,
    auth_clock_skew_secs: Option<u64>,
}

fn parse_cli_args<I, S>(raw_args: I) -> Result<CliConfig, String>
where
    I: IntoIterator<Item = S>,
    S: Into<String>,
{
    let mut bind_addr = String::from("127.0.0.1:0");
    let mut doc_bytes = [0u8; 16];
    let mut scope_bytes = [0u8; 16];
    let mut has_explicit_doc_id = false;
    let mut has_explicit_scope_id = false;
    let mut multi_room = false;
    let mut max_rooms: Option<usize> = None;
    let mut provider_kind = ProviderKind::Memory;
    let mut data_dir: Option<PathBuf> = None;
    let mut database_url: Option<String> = None;
    let mut postgres_tls: Option<CliPostgresTls> = None;
    let mut postgres_ca_cert: Option<PathBuf> = None;
    let mut postgres_install_schema = false;
    let mut postgres_pool_size: Option<usize> = None;
    let mut blocking_permits: Option<usize> = None;
    let mut room_config = RelayRoomConfig::default();
    let mut snapshot_retention = SnapshotRetention::default();
    let mut catch_up_threshold_bytes: Option<usize> = None;
    let mut require_auth = false;
    let mut auth_hs256_secret_envs: Vec<String> = Vec::new();
    let mut auth_ed25519_pubkeys: Vec<String> = Vec::new();
    let mut auth_ed25519_pubkey_envs: Vec<String> = Vec::new();
    let mut auth_keyring_file: Option<PathBuf> = None;
    let mut auth_issuer: Option<String> = None;
    let mut auth_audience: Option<String> = None;
    let mut auth_clock_skew_secs: Option<u64> = None;

    let mut args = raw_args.into_iter().map(Into::into);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--bind" => {
                bind_addr = next_arg(&mut args, "--bind")?;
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
                provider_kind = match val.as_str() {
                    "memory" => ProviderKind::Memory,
                    "filesystem" => ProviderKind::FileSystem,
                    "postgres" => ProviderKind::Postgres,
                    other => {
                        return Err(format!(
                            "unknown --provider {other:?}; expected memory, filesystem, or postgres"
                        ));
                    }
                };
            }
            "--data-dir" => {
                let val = next_arg(&mut args, "--data-dir")?;
                data_dir = Some(PathBuf::from(val));
            }
            "--database-url" => {
                let val = next_arg(&mut args, "--database-url")?;
                database_url = Some(val);
            }
            "--postgres-tls" => {
                let val = next_arg(&mut args, "--postgres-tls")?;
                postgres_tls = Some(match val.as_str() {
                    "verify-full" => CliPostgresTls::VerifyFull,
                    "require" => CliPostgresTls::Require,
                    "prefer" => CliPostgresTls::Prefer,
                    "disable" => CliPostgresTls::Disable,
                    other => {
                        return Err(format!(
                            "unknown --postgres-tls {other:?}; expected verify-full, require, prefer, or disable"
                        ));
                    }
                });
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
        doc_bytes,
        scope_bytes,
        multi_room,
        max_rooms,
        provider_kind,
        data_dir,
        database_url,
        postgres_tls,
        postgres_ca_cert,
        postgres_install_schema,
        postgres_pool_size: postgres_pool_size.unwrap_or(DEFAULT_POSTGRES_POOL_SIZE),
        blocking_permits: blocking_permits.unwrap_or(DEFAULT_BLOCKING_PERMITS),
        room_config,
        snapshot_retention,
        catch_up_threshold_bytes,
        require_auth,
        auth_hs256_secret_envs,
        auth_ed25519_pubkeys,
        auth_ed25519_pubkey_envs,
        auth_keyring_file,
        auth_issuer,
        auth_audience,
        auth_clock_skew_secs,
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

#[tokio::main]
async fn main() {
    let cli = parse_cli_args(std::env::args().skip(1)).unwrap_or_else(|err| exit_arg_error(err));
    let auth_verifier = build_auth_verifier(&cli, |name| std::env::var(name).ok())
        .unwrap_or_else(|err| exit_arg_error(err));
    let CliConfig {
        bind_addr,
        doc_bytes,
        scope_bytes,
        multi_room,
        max_rooms,
        provider_kind,
        data_dir,
        database_url,
        postgres_tls,
        postgres_ca_cert,
        postgres_install_schema,
        postgres_pool_size,
        blocking_permits,
        room_config,
        snapshot_retention,
        catch_up_threshold_bytes,
        ..
    } = cli;

    enum ValidatedBackend {
        Memory,
        FileSystem {
            root: PathBuf,
            retention: SnapshotRetention,
        },
        Postgres {
            url: String,
            pool_size: usize,
            tls_mode: PostgresTlsMode,
            retention: SnapshotRetention,
            install_schema: bool,
        },
    }

    let backend = match provider_kind {
        ProviderKind::Memory => ValidatedBackend::Memory,
        ProviderKind::FileSystem => {
            let root = data_dir.unwrap_or_else(|| {
                exit_arg_error("--data-dir is required when --provider filesystem is set")
            });
            ValidatedBackend::FileSystem {
                root,
                retention: snapshot_retention,
            }
        }
        ProviderKind::Postgres => {
            let url = database_url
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
                postgres_tls.unwrap_or(CliPostgresTls::Require),
                postgres_ca_cert,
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
                pool_size: postgres_pool_size,
                tls_mode,
                retention: snapshot_retention,
                install_schema: postgres_install_schema,
            }
        }
    };

    let relay_actor = ActorId::from_bytes([0xfe; 16]);
    let open_provider = |backend: ValidatedBackend| -> Result<AnyProvider, String> {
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
                pool_size,
                tls_mode,
                retention,
                install_schema,
            } => {
                let pg_provider =
                    PostgresProvider::connect_with_options(&url, pool_size, tls_mode, retention)
                        .map_err(|err| format!("failed to connect PostgreSQL provider: {err:?}"))?;
                if install_schema {
                    pg_provider
                        .install_schema()
                        .map_err(|err| format!("failed to install PostgreSQL schema: {err:?}"))?;
                }
                Ok(AnyProvider::Postgres(pg_provider))
            }
        }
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

        println!(
            "ARCANINE_RELAY_LISTENING ws://{local_addr} mode=multi-room max_rooms={max_loaded_rooms}"
        );
        let _ = std::io::stdout().flush();

        loop {
            let Ok((stream, _peer)) = listener.accept().await else {
                break;
            };
            let relay = relay.clone();
            tokio::spawn(async move {
                let _ = relay.accept_socket(stream).await;
            });
        }
        return;
    }

    let document_id = DocumentId::from_bytes(doc_bytes);
    let scope_id = ScopeId::from_bytes(scope_bytes);

    let room = tokio::task::spawn_blocking(move || -> Result<RelayRoom<AnyProvider>, String> {
        let provider = open_provider(backend)?;
        RelayRoom::recover(provider, document_id, scope_id, relay_actor, room_config)
            .map_err(|err| format!("failed to initialize RelayRoom: {err:?}"))
    })
    .await
    .unwrap_or_else(|err| {
        eprintln!("provider startup task panicked: {err}");
        std::process::exit(1);
    })
    .unwrap_or_else(|err| {
        eprintln!("{err}");
        std::process::exit(1);
    });

    let mut relay = WebSocketRelay::new(room).with_blocking_permits(blocking_permits);
    if let Some(threshold) = catch_up_threshold_bytes {
        relay = relay.with_catch_up_snapshot_threshold_bytes(threshold);
    }
    if let Some(verifier) = auth_verifier {
        relay = relay.with_auth_verifier(verifier);
    }
    let listener = TcpListener::bind(&bind_addr).await.unwrap_or_else(|err| {
        eprintln!("failed to bind {bind_addr}: {err}");
        std::process::exit(1);
    });
    let local_addr = listener.local_addr().unwrap_or_else(|err| {
        eprintln!("failed to query local_addr: {err}");
        std::process::exit(1);
    });

    println!(
        "ARCANINE_RELAY_LISTENING ws://{local_addr} document_id={} scope_id={}",
        format_hex_16(&doc_bytes),
        format_hex_16(&scope_bytes)
    );
    let _ = std::io::stdout().flush();

    loop {
        let Ok((stream, _peer)) = listener.accept().await else {
            break;
        };
        let relay = relay.clone();
        tokio::spawn(async move {
            let _ = relay.accept_socket(stream).await;
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use collab_relay::SealPolicy;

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
            vec!["--blocking-permits", "0"],
            vec!["--blocking-permits", "xyz"],
            vec!["--blocking-permits", "-1"],
            vec!["--blocking-permits"],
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
}
