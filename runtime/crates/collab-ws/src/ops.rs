use std::fmt::Write as _;
use std::future::Future;
use std::io::{self, Read as _, Write as _};
use std::net::{TcpStream as StdTcpStream, ToSocketAddrs};
use std::pin::Pin;
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex as SyncMutex};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};

use collab_provider::{DurableDocumentStore, PurgeMode, PurgeScopeOutcome};
use collab_types::{DocumentId, ScopeId};
use ring::{hmac, rand as ring_rand};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{watch, Notify, OwnedSemaphorePermit, Semaphore};

use crate::{WsRelayError, WsResult};

/// Maximum HTTP/1.1 request head accepted by the `--bind` demux and `--ops-bind` server.
pub const MAX_HTTP_HEAD_BYTES: usize = 16 * 1024;
/// Maximum number of HTTP headers parsed from a single request head.
pub const MAX_HTTP_HEADERS: usize = 64;
/// Default TTL for single-flight coalesced `provider.health_check()` readiness caching.
pub const DEFAULT_HEALTH_CHECK_TTL: Duration = Duration::from_secs(1);
/// Default timeout for a single `provider.health_check()` execution.
pub const DEFAULT_HEALTH_CHECK_TIMEOUT: Duration = Duration::from_secs(2);
/// Default timeout in seconds for the built-in `arca9-relay healthcheck` CLI probe.
pub const DEFAULT_HEALTHCHECK_CLIENT_TIMEOUT_SECS: u64 = 2;
/// Default graceful shutdown drain timeout in seconds (`--shutdown-timeout-secs`).
pub const DEFAULT_SHUTDOWN_TIMEOUT_SECS: u64 = 15;
/// Default fenced room lease TTL in seconds (`--room-lease-ttl-secs`).
pub const DEFAULT_ROOM_LEASE_TTL_SECS: u64 = 15;
/// Minimum CLI value accepted for `--room-lease-ttl-secs`.
pub const MIN_CLI_ROOM_LEASE_TTL_SECS: u64 = 3;
/// Default maximum backoff budget when retrying `ProviderError::LeaseHeld` on rolling deploys.
pub const DEFAULT_ROOM_LEASE_ACQUIRE_RETRY_BUDGET: Duration = Duration::from_secs(2);
/// Default minimum age in seconds for `--prune-changes-min-age-secs`.
pub const DEFAULT_PRUNE_CHANGES_MIN_AGE_SECS: u64 = 3600;
/// Default trailing cursor retention for `--prune-changes-retain-tail`.
pub const DEFAULT_PRUNE_CHANGES_RETAIN_TAIL: u64 = 1024;

const MAX_HEALTHCHECK_RESPONSE_BYTES: usize = 4096;
pub(crate) const MAX_PENDING_DATA_CONNECTIONS: usize = 64;
pub(crate) const MAX_PENDING_OPS_CONNECTIONS: usize = 16;
const INITIAL_ACCEPT_BACKOFF: Duration = Duration::from_millis(10);
const MAX_ACCEPT_BACKOFF: Duration = Duration::from_secs(1);

/// Lock-free counter + `Notify` tracker for in-flight async tasks (connections, commits,
/// background snapshots, and post-snapshot change pruning).
#[derive(Debug, Default)]
pub(crate) struct InFlightTracker {
    count: AtomicUsize,
    idle: Notify,
}

impl InFlightTracker {
    pub(crate) fn acquire(self: &Arc<Self>) -> InFlightGuard {
        self.count.fetch_add(1, Ordering::AcqRel);
        InFlightGuard {
            tracker: Arc::clone(self),
        }
    }

    pub(crate) fn count(&self) -> usize {
        self.count.load(Ordering::Acquire)
    }

    pub(crate) async fn wait_until_zero(&self) {
        loop {
            let notified = self.idle.notified();
            tokio::pin!(notified);
            // Register interest BEFORE reading `count` so a concurrent decrement to 0
            // can never be missed.
            notified.as_mut().enable();
            if self.count.load(Ordering::Acquire) == 0 {
                return;
            }
            notified.await;
        }
    }
}

#[derive(Debug)]
pub(crate) struct InFlightGuard {
    tracker: Arc<InFlightTracker>,
}

impl Drop for InFlightGuard {
    fn drop(&mut self) {
        if self.tracker.count.fetch_sub(1, Ordering::AcqRel) == 1 {
            self.tracker.idle.notify_waiters();
        }
    }
}

/// Async stream adapter that replays an already-read HTTP/1.1 prefix buffer before reading
/// directly from the underlying transport stream (`ADR-0031` Item 14a).
#[derive(Debug)]
pub struct PrefixedStream<S> {
    prefix: Vec<u8>,
    offset: usize,
    inner: S,
}

impl<S> PrefixedStream<S> {
    pub fn new(prefix: Vec<u8>, inner: S) -> Self {
        Self {
            prefix,
            offset: 0,
            inner,
        }
    }
}

impl<S: AsyncRead + Unpin> AsyncRead for PrefixedStream<S> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<std::io::Result<()>> {
        if self.offset < self.prefix.len() {
            let remaining = self.prefix.len() - self.offset;
            let to_copy = remaining.min(buf.remaining());
            buf.put_slice(&self.prefix[self.offset..self.offset + to_copy]);
            self.offset += to_copy;
            if self.offset == self.prefix.len() {
                self.prefix = Vec::new();
                self.offset = 0;
            }
            return Poll::Ready(Ok(()));
        }
        Pin::new(&mut self.inner).poll_read(cx, buf)
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for PrefixedStream<S> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buf: &[u8],
    ) -> Poll<std::io::Result<usize>> {
        Pin::new(&mut self.inner).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<std::io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }

    fn is_write_vectored(&self) -> bool {
        self.inner.is_write_vectored()
    }

    fn poll_write_vectored(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bufs: &[std::io::IoSlice<'_>],
    ) -> Poll<std::io::Result<usize>> {
        Pin::new(&mut self.inner).poll_write_vectored(cx, bufs)
    }
}

#[derive(Debug)]
pub(crate) enum HttpHeadOutcome {
    WebSocketUpgrade {
        prefix: Vec<u8>,
    },
    HttpRequest {
        method: String,
        path: String,
        query: Option<String>,
        authorization: Option<String>,
        duplicate_authorization: bool,
    },
    HeadersTooLarge,
    Malformed,
    Closed,
    TimedOut,
}

fn find_header_end(buf: &[u8], search_from: usize) -> Option<usize> {
    if buf.len() < 4 {
        return None;
    }
    let start = search_from.min(buf.len().saturating_sub(4));
    buf[start..]
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .map(|rel| start + rel + 4)
}

fn header_contains_token_ci(value: &[u8], token: &str) -> bool {
    let Ok(s) = std::str::from_utf8(value) else {
        return false;
    };
    s.split(',')
        .any(|part| part.trim().eq_ignore_ascii_case(token))
}

pub(crate) async fn read_http_head<S>(stream: &mut S, timeout: Duration) -> HttpHeadOutcome
where
    S: AsyncRead + Unpin,
{
    let read_fut = async {
        let mut buf = Vec::with_capacity(1024);
        let mut scratch = [0u8; 2048];
        let mut header_end = None;
        while header_end.is_none() {
            if buf.len() >= MAX_HTTP_HEAD_BYTES {
                return HttpHeadOutcome::HeadersTooLarge;
            }
            let max_read = (MAX_HTTP_HEAD_BYTES - buf.len()).min(scratch.len());
            let read_len = match stream.read(&mut scratch[..max_read]).await {
                Ok(0) => return HttpHeadOutcome::Closed,
                Ok(n) => n,
                Err(_) => return HttpHeadOutcome::Closed,
            };
            let prev_len = buf.len();
            buf.extend_from_slice(&scratch[..read_len]);
            header_end = find_header_end(&buf, prev_len.saturating_sub(3));
        }

        let end = header_end.expect("loop exits only when header terminator is found");
        let mut headers = [httparse::EMPTY_HEADER; MAX_HTTP_HEADERS];
        let mut req = httparse::Request::new(&mut headers);
        match req.parse(&buf[..end]) {
            Ok(httparse::Status::Complete(_)) => {
                let (Some(method), Some(raw_target)) = (req.method, req.path) else {
                    return HttpHeadOutcome::Malformed;
                };
                let mut has_upgrade_ws = false;
                let mut has_connection_upgrade = false;
                let mut authorization: Option<String> = None;
                let mut duplicate_authorization = false;
                for hdr in req.headers.iter() {
                    if hdr.name.eq_ignore_ascii_case("upgrade")
                        && header_contains_token_ci(hdr.value, "websocket")
                    {
                        has_upgrade_ws = true;
                    } else if hdr.name.eq_ignore_ascii_case("connection")
                        && header_contains_token_ci(hdr.value, "upgrade")
                    {
                        has_connection_upgrade = true;
                    } else if hdr.name.eq_ignore_ascii_case("authorization") {
                        if authorization.is_some() {
                            duplicate_authorization = true;
                        } else if let Ok(val) = std::str::from_utf8(hdr.value) {
                            authorization = Some(val.trim().to_owned());
                        } else {
                            duplicate_authorization = true;
                        }
                    }
                }
                if method.eq_ignore_ascii_case("GET") && has_upgrade_ws && has_connection_upgrade {
                    return HttpHeadOutcome::WebSocketUpgrade { prefix: buf };
                }
                let (path, query) = match raw_target.split_once('?') {
                    Some((p, q)) => (p.to_owned(), Some(q.to_owned())),
                    None => (raw_target.to_owned(), None),
                };
                HttpHeadOutcome::HttpRequest {
                    method: method.to_owned(),
                    path,
                    query,
                    authorization,
                    duplicate_authorization,
                }
            }
            Ok(httparse::Status::Partial) => HttpHeadOutcome::Malformed,
            Err(httparse::Error::TooManyHeaders) => HttpHeadOutcome::HeadersTooLarge,
            Err(_) => HttpHeadOutcome::Malformed,
        }
    };

    tokio::time::timeout(timeout, read_fut)
        .await
        .unwrap_or(HttpHeadOutcome::TimedOut)
}

pub(crate) async fn write_http_response<S>(
    stream: &mut S,
    status_code: u16,
    reason: &str,
    content_type: &str,
    extra_headers: &[(&str, &str)],
    body: &[u8],
    head_only: bool,
) -> std::io::Result<()>
where
    S: AsyncWrite + Unpin,
{
    let mut head = String::with_capacity(256);
    let _ = write!(
        head,
        "HTTP/1.1 {status_code} {reason}\r\n\
         Content-Type: {content_type}\r\n\
         Content-Length: {}\r\n\
         Cache-Control: no-store\r\n\
         Connection: close\r\n",
        body.len()
    );
    for (name, value) in extra_headers {
        let _ = write!(head, "{name}: {value}\r\n");
    }
    head.push_str("\r\n");
    stream.write_all(head.as_bytes()).await?;
    if !head_only && !body.is_empty() {
        stream.write_all(body).await?;
    }
    stream.flush().await?;
    let _ = stream.shutdown().await;
    Ok(())
}

pub(crate) async fn write_draining_503<S>(stream: &mut S, head_only: bool) -> std::io::Result<()>
where
    S: AsyncWrite + Unpin,
{
    write_http_response(
        stream,
        503,
        "Service Unavailable",
        "application/json",
        &[("Retry-After", "1")],
        br#"{"status":"draining"}"#,
        head_only,
    )
    .await
}

/// Constant-time `Authorization: Bearer <token>` verification using keyed HMAC-SHA256
/// verification (`ring::hmac::verify`), avoiding both timing and length side channels.
pub fn constant_time_bearer_matches(
    authorization_header: Option<&str>,
    duplicate_authorization: bool,
    expected_token: &str,
) -> bool {
    if duplicate_authorization || expected_token.is_empty() {
        return false;
    }
    let Some(raw) = authorization_header else {
        return false;
    };
    let bytes = raw.as_bytes();
    if bytes.len() <= 7 || !bytes[..7].eq_ignore_ascii_case(b"bearer ") {
        return false;
    }
    let presented = &raw[7..];
    if presented.is_empty() || presented.trim() != presented {
        return false;
    }
    static COMPARE_KEY: std::sync::OnceLock<hmac::Key> = std::sync::OnceLock::new();
    let key = COMPARE_KEY.get_or_init(|| {
        let mut raw_key = [0u8; 32];
        let rng = ring_rand::SystemRandom::new();
        let _ = ring_rand::SecureRandom::fill(&rng, &mut raw_key);
        hmac::Key::new(hmac::HMAC_SHA256, &raw_key)
    });
    let expected_tag = hmac::sign(key, expected_token.as_bytes());
    hmac::verify(key, presented.as_bytes(), expected_tag.as_ref()).is_ok()
}

/// Bounded single-flight coalesced `provider.health_check()` cache (`1 s` TTL, `2 s` timeout).
#[derive(Debug)]
struct HealthCacheInner {
    cached: Option<(Instant, bool)>,
    in_flight: Option<Arc<Notify>>,
}

struct InFlightHealthGuard<'a> {
    state: &'a SyncMutex<HealthCacheInner>,
    notify: Arc<Notify>,
    completed: bool,
}

impl Drop for InFlightHealthGuard<'_> {
    fn drop(&mut self) {
        if !self.completed {
            let mut guard = self
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if matches!(
                guard.in_flight.as_ref(),
                Some(current) if Arc::ptr_eq(current, &self.notify)
            ) {
                guard.in_flight = None;
            }
            drop(guard);
            self.notify.notify_waiters();
        }
    }
}

#[derive(Debug)]
pub struct CoalescedHealthCache {
    state: SyncMutex<HealthCacheInner>,
    ttl: Duration,
    timeout: Duration,
}

impl Default for CoalescedHealthCache {
    fn default() -> Self {
        Self::new(DEFAULT_HEALTH_CHECK_TTL, DEFAULT_HEALTH_CHECK_TIMEOUT)
    }
}

impl CoalescedHealthCache {
    pub fn new(ttl: Duration, timeout: Duration) -> Self {
        Self {
            state: SyncMutex::new(HealthCacheInner {
                cached: None,
                in_flight: None,
            }),
            ttl,
            timeout,
        }
    }

    pub async fn check<P>(&self, provider: &P) -> bool
    where
        P: DurableDocumentStore + Clone + Send + Sync + 'static,
    {
        loop {
            enum Step {
                Cached(bool),
                Wait(Arc<Notify>),
                Run(Arc<Notify>),
            }

            let step = {
                let mut guard = self
                    .state
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                if let Some((checked_at, ok)) = guard.cached {
                    if checked_at.elapsed() < self.ttl {
                        Step::Cached(ok)
                    } else if let Some(notify) = guard.in_flight.as_ref() {
                        Step::Wait(Arc::clone(notify))
                    } else {
                        let notify = Arc::new(Notify::new());
                        guard.in_flight = Some(Arc::clone(&notify));
                        Step::Run(notify)
                    }
                } else if let Some(notify) = guard.in_flight.as_ref() {
                    Step::Wait(Arc::clone(notify))
                } else {
                    let notify = Arc::new(Notify::new());
                    guard.in_flight = Some(Arc::clone(&notify));
                    Step::Run(notify)
                }
            };

            match step {
                Step::Cached(ok) => return ok,
                Step::Wait(notify) => {
                    let notified = notify.notified();
                    tokio::pin!(notified);
                    notified.as_mut().enable();
                    // Re-check once interest is registered to prevent lost wakeups.
                    let still_running = {
                        let guard = self
                            .state
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner());
                        matches!(
                            guard.in_flight.as_ref(),
                            Some(current) if Arc::ptr_eq(current, &notify)
                        )
                    };
                    if still_running {
                        notified.await;
                    }
                }
                Step::Run(notify) => {
                    let mut guard = InFlightHealthGuard {
                        state: &self.state,
                        notify: Arc::clone(&notify),
                        completed: false,
                    };
                    let provider_clone = provider.clone();
                    let ok = match tokio::time::timeout(
                        self.timeout,
                        tokio::task::spawn_blocking(move || provider_clone.health_check()),
                    )
                    .await
                    {
                        Ok(Ok(Ok(health))) => health.healthy,
                        _ => false,
                    };
                    {
                        let mut lock = self
                            .state
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner());
                        lock.cached = Some((Instant::now(), ok));
                        if matches!(
                            lock.in_flight.as_ref(),
                            Some(current) if Arc::ptr_eq(current, &notify)
                        ) {
                            lock.in_flight = None;
                        }
                    }
                    guard.completed = true;
                    notify.notify_waiters();
                    return ok;
                }
            }
        }
    }
}

/// Low-cardinality, tenant-free `ws_upgrades_total` outcome label.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WsUpgradeOutcome {
    Accepted,
    RejectedAuth,
    RejectedDraining,
    RejectedCapacity,
    Error,
}

/// Low-cardinality, tenant-free `commits_total` kind label.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommitMetricKind {
    Batch,
    ThinCommand,
    Seal,
}

/// Low-cardinality, tenant-free `commits_total` outcome label.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommitMetricOutcome {
    Ok,
    Nack,
    Error,
}

const NACK_CODE_LABELS: &[&str] = &[
    "AllocationFailed",
    "BlockingCapacityExhausted",
    "DocumentScopeMismatch",
    "DocumentSealed",
    "Forbidden",
    "InvalidComponentDefinition",
    "LimitExceeded",
    "PendingDependencies",
    "PolicyRefused",
    "ProviderUnavailable",
    "Rejected",
    "SealNotAllowed",
    "SessionMismatch",
    "SlowConsumer",
    "TokenExpired",
    "UnexpectedFrame",
    "UnsupportedArtifactVersion",
    "Other",
];

fn nack_code_index(code: &str) -> usize {
    match code {
        "AllocationFailed" => 0,
        "BlockingCapacityExhausted" => 1,
        "DocumentScopeMismatch" => 2,
        "DocumentSealed" => 3,
        "Forbidden" => 4,
        "InvalidComponentDefinition" => 5,
        "LimitExceeded" => 6,
        "PendingDependencies" => 7,
        "PolicyRefused"
        | "DefinitionKeyConflict"
        | "ScopeRootPolicyViolation"
        | "DuplicateSiblingKey"
        | "TextPolicyViolation" => 8,
        "ProviderUnavailable" => 9,
        "Rejected" => 10,
        "SealNotAllowed" => 11,
        "SessionMismatch" => 12,
        "SlowConsumer" => 13,
        "TokenExpired" => 14,
        "UnexpectedFrame" => 15,
        "UnsupportedArtifactVersion" => 16,
        _ => 17,
    }
}

/// Strict low-cardinality, tenant-free Prometheus metrics contract (`ADR-0031` Item 14a).
#[derive(Debug)]
pub struct RelayMetrics {
    draining: AtomicBool,
    provider_health_ok: AtomicBool,
    sessions_embedded: AtomicUsize,
    sessions_thin: AtomicUsize,
    ws_upgrades_accepted: AtomicU64,
    ws_upgrades_rejected_auth: AtomicU64,
    ws_upgrades_rejected_draining: AtomicU64,
    ws_upgrades_rejected_capacity: AtomicU64,
    ws_upgrades_error: AtomicU64,
    commits_batch_ok: AtomicU64,
    commits_batch_nack: AtomicU64,
    commits_batch_error: AtomicU64,
    commits_thin_ok: AtomicU64,
    commits_thin_nack: AtomicU64,
    commits_thin_error: AtomicU64,
    commits_seal_ok: AtomicU64,
    commits_seal_nack: AtomicU64,
    commits_seal_error: AtomicU64,
    nacks_by_code: [AtomicU64; 18],
    snapshots_ok: AtomicU64,
    snapshots_error: AtomicU64,
    lease_renewals_ok: AtomicU64,
    lease_renewals_lost: AtomicU64,
    lease_renewals_error: AtomicU64,
}

impl Default for RelayMetrics {
    fn default() -> Self {
        Self::new()
    }
}

impl RelayMetrics {
    pub fn new() -> Self {
        Self {
            draining: AtomicBool::new(false),
            provider_health_ok: AtomicBool::new(true),
            sessions_embedded: AtomicUsize::new(0),
            sessions_thin: AtomicUsize::new(0),
            ws_upgrades_accepted: AtomicU64::new(0),
            ws_upgrades_rejected_auth: AtomicU64::new(0),
            ws_upgrades_rejected_draining: AtomicU64::new(0),
            ws_upgrades_rejected_capacity: AtomicU64::new(0),
            ws_upgrades_error: AtomicU64::new(0),
            commits_batch_ok: AtomicU64::new(0),
            commits_batch_nack: AtomicU64::new(0),
            commits_batch_error: AtomicU64::new(0),
            commits_thin_ok: AtomicU64::new(0),
            commits_thin_nack: AtomicU64::new(0),
            commits_thin_error: AtomicU64::new(0),
            commits_seal_ok: AtomicU64::new(0),
            commits_seal_nack: AtomicU64::new(0),
            commits_seal_error: AtomicU64::new(0),
            nacks_by_code: std::array::from_fn(|_| AtomicU64::new(0)),
            snapshots_ok: AtomicU64::new(0),
            snapshots_error: AtomicU64::new(0),
            lease_renewals_ok: AtomicU64::new(0),
            lease_renewals_lost: AtomicU64::new(0),
            lease_renewals_error: AtomicU64::new(0),
        }
    }

    pub fn set_draining(&self, draining: bool) {
        self.draining.store(draining, Ordering::Release);
    }

    pub fn set_provider_health_ok(&self, ok: bool) {
        self.provider_health_ok.store(ok, Ordering::Release);
    }

    pub(crate) fn inc_session(&self, is_thin: bool) {
        if is_thin {
            self.sessions_thin.fetch_add(1, Ordering::Relaxed);
        } else {
            self.sessions_embedded.fetch_add(1, Ordering::Relaxed);
        }
    }

    pub(crate) fn dec_session(&self, is_thin: bool) {
        if is_thin {
            self.sessions_thin.fetch_sub(1, Ordering::Relaxed);
        } else {
            self.sessions_embedded.fetch_sub(1, Ordering::Relaxed);
        }
    }

    pub fn record_ws_upgrade(&self, outcome: WsUpgradeOutcome) {
        let counter = match outcome {
            WsUpgradeOutcome::Accepted => &self.ws_upgrades_accepted,
            WsUpgradeOutcome::RejectedAuth => &self.ws_upgrades_rejected_auth,
            WsUpgradeOutcome::RejectedDraining => &self.ws_upgrades_rejected_draining,
            WsUpgradeOutcome::RejectedCapacity => &self.ws_upgrades_rejected_capacity,
            WsUpgradeOutcome::Error => &self.ws_upgrades_error,
        };
        counter.fetch_add(1, Ordering::Relaxed);
    }

    pub fn record_commit(&self, kind: CommitMetricKind, outcome: CommitMetricOutcome) {
        let counter = match (kind, outcome) {
            (CommitMetricKind::Batch, CommitMetricOutcome::Ok) => &self.commits_batch_ok,
            (CommitMetricKind::Batch, CommitMetricOutcome::Nack) => &self.commits_batch_nack,
            (CommitMetricKind::Batch, CommitMetricOutcome::Error) => &self.commits_batch_error,
            (CommitMetricKind::ThinCommand, CommitMetricOutcome::Ok) => &self.commits_thin_ok,
            (CommitMetricKind::ThinCommand, CommitMetricOutcome::Nack) => &self.commits_thin_nack,
            (CommitMetricKind::ThinCommand, CommitMetricOutcome::Error) => &self.commits_thin_error,
            (CommitMetricKind::Seal, CommitMetricOutcome::Ok) => &self.commits_seal_ok,
            (CommitMetricKind::Seal, CommitMetricOutcome::Nack) => &self.commits_seal_nack,
            (CommitMetricKind::Seal, CommitMetricOutcome::Error) => &self.commits_seal_error,
        };
        counter.fetch_add(1, Ordering::Relaxed);
    }

    pub fn record_nack(&self, code: &str) {
        let idx = nack_code_index(code);
        self.nacks_by_code[idx].fetch_add(1, Ordering::Relaxed);
    }

    pub fn record_snapshot(&self, ok: bool) {
        if ok {
            self.snapshots_ok.fetch_add(1, Ordering::Relaxed);
        } else {
            self.snapshots_error.fetch_add(1, Ordering::Relaxed);
        }
    }

    pub fn record_lease_renewal_ok(&self, count: u64) {
        self.lease_renewals_ok.fetch_add(count, Ordering::Relaxed);
    }

    pub fn record_lease_renewal_lost(&self, count: u64) {
        self.lease_renewals_lost.fetch_add(count, Ordering::Relaxed);
    }

    pub fn record_lease_renewal_error(&self, count: u64) {
        self.lease_renewals_error
            .fetch_add(count, Ordering::Relaxed);
    }

    /// Renders all ADR-0031 relay metrics in Prometheus text exposition format (`0.0.4`).
    pub fn render_prometheus(
        &self,
        rooms_loaded: usize,
        blocking_permits_available: usize,
    ) -> String {
        let mut out = String::with_capacity(2048);
        let draining = u8::from(self.draining.load(Ordering::Acquire));
        let health_ok = u8::from(self.provider_health_ok.load(Ordering::Acquire));

        let _ = writeln!(
            out,
            "# HELP arca9_relay_up Whether the arca9-relay process is up.\n\
             # TYPE arca9_relay_up gauge\n\
             arca9_relay_up 1\n\
             # HELP arca9_relay_draining Whether the relay is draining for graceful shutdown.\n\
             # TYPE arca9_relay_draining gauge\n\
             arca9_relay_draining {draining}\n\
             # HELP arca9_relay_rooms_loaded Number of rooms currently loaded in memory.\n\
             # TYPE arca9_relay_rooms_loaded gauge\n\
             arca9_relay_rooms_loaded {rooms_loaded}\n\
             # HELP arca9_relay_sessions_active Active WebSocket sessions by client mode.\n\
             # TYPE arca9_relay_sessions_active gauge\n\
             arca9_relay_sessions_active{{mode=\"embedded\"}} {}\n\
             arca9_relay_sessions_active{{mode=\"thin\"}} {}\n\
             # HELP arca9_relay_blocking_permits_available Available permits on the global blocking semaphore.\n\
             # TYPE arca9_relay_blocking_permits_available gauge\n\
             arca9_relay_blocking_permits_available {blocking_permits_available}\n\
             # HELP arca9_relay_provider_health_ok Result of the most recent provider readiness health check (1=ok, 0=unhealthy).\n\
             # TYPE arca9_relay_provider_health_ok gauge\n\
             arca9_relay_provider_health_ok {health_ok}\n\
             # HELP arca9_relay_ws_upgrades_total Total WebSocket upgrade outcomes.\n\
             # TYPE arca9_relay_ws_upgrades_total counter\n\
             arca9_relay_ws_upgrades_total{{outcome=\"accepted\"}} {}\n\
             arca9_relay_ws_upgrades_total{{outcome=\"rejected_auth\"}} {}\n\
             arca9_relay_ws_upgrades_total{{outcome=\"rejected_draining\"}} {}\n\
             arca9_relay_ws_upgrades_total{{outcome=\"rejected_capacity\"}} {}\n\
             arca9_relay_ws_upgrades_total{{outcome=\"error\"}} {}\n\
             # HELP arca9_relay_commits_total Total relay commit attempts by kind and outcome.\n\
             # TYPE arca9_relay_commits_total counter\n\
             arca9_relay_commits_total{{kind=\"batch\",outcome=\"ok\"}} {}\n\
             arca9_relay_commits_total{{kind=\"batch\",outcome=\"nack\"}} {}\n\
             arca9_relay_commits_total{{kind=\"batch\",outcome=\"error\"}} {}\n\
             arca9_relay_commits_total{{kind=\"thin_command\",outcome=\"ok\"}} {}\n\
             arca9_relay_commits_total{{kind=\"thin_command\",outcome=\"nack\"}} {}\n\
             arca9_relay_commits_total{{kind=\"thin_command\",outcome=\"error\"}} {}\n\
             arca9_relay_commits_total{{kind=\"seal\",outcome=\"ok\"}} {}\n\
             arca9_relay_commits_total{{kind=\"seal\",outcome=\"nack\"}} {}\n\
             arca9_relay_commits_total{{kind=\"seal\",outcome=\"error\"}} {}",
            self.sessions_embedded.load(Ordering::Relaxed),
            self.sessions_thin.load(Ordering::Relaxed),
            self.ws_upgrades_accepted.load(Ordering::Relaxed),
            self.ws_upgrades_rejected_auth.load(Ordering::Relaxed),
            self.ws_upgrades_rejected_draining.load(Ordering::Relaxed),
            self.ws_upgrades_rejected_capacity.load(Ordering::Relaxed),
            self.ws_upgrades_error.load(Ordering::Relaxed),
            self.commits_batch_ok.load(Ordering::Relaxed),
            self.commits_batch_nack.load(Ordering::Relaxed),
            self.commits_batch_error.load(Ordering::Relaxed),
            self.commits_thin_ok.load(Ordering::Relaxed),
            self.commits_thin_nack.load(Ordering::Relaxed),
            self.commits_thin_error.load(Ordering::Relaxed),
            self.commits_seal_ok.load(Ordering::Relaxed),
            self.commits_seal_nack.load(Ordering::Relaxed),
            self.commits_seal_error.load(Ordering::Relaxed),
        );

        let _ = writeln!(
            out,
            "# HELP arca9_relay_nacks_total Total Nack frames emitted by canonical error code.\n\
             # TYPE arca9_relay_nacks_total counter"
        );
        for (idx, label) in NACK_CODE_LABELS.iter().enumerate() {
            let val = self.nacks_by_code[idx].load(Ordering::Relaxed);
            let _ = writeln!(out, "arca9_relay_nacks_total{{code=\"{label}\"}} {val}");
        }

        let _ = writeln!(
            out,
            "# HELP arca9_relay_snapshots_total Total snapshot persist attempts by outcome.\n\
             # TYPE arca9_relay_snapshots_total counter\n\
             arca9_relay_snapshots_total{{outcome=\"ok\"}} {}\n\
             arca9_relay_snapshots_total{{outcome=\"error\"}} {}\n\
             # HELP arca9_relay_lease_renewals_total Total fenced room lease renewal outcomes.\n\
             # TYPE arca9_relay_lease_renewals_total counter\n\
             arca9_relay_lease_renewals_total{{outcome=\"ok\"}} {}\n\
             arca9_relay_lease_renewals_total{{outcome=\"lost\"}} {}\n\
             arca9_relay_lease_renewals_total{{outcome=\"error\"}} {}",
            self.snapshots_ok.load(Ordering::Relaxed),
            self.snapshots_error.load(Ordering::Relaxed),
            self.lease_renewals_ok.load(Ordering::Relaxed),
            self.lease_renewals_lost.load(Ordering::Relaxed),
            self.lease_renewals_error.load(Ordering::Relaxed),
        );

        out
    }
}

/// Shared operational state across a relay instance (health cache, metrics, draining flag,
/// background task tracking).
#[derive(Debug)]
pub(crate) struct RelayOpsState {
    pub(crate) metrics: Arc<RelayMetrics>,
    pub(crate) health_cache: Arc<CoalescedHealthCache>,
    pub(crate) draining: AtomicBool,
    pub(crate) unready: AtomicBool,
    pub(crate) drain_deadline: SyncMutex<Option<tokio::time::Instant>>,
    pub(crate) drain_tx: watch::Sender<bool>,
    pub(crate) active_connections: Arc<InFlightTracker>,
    pub(crate) in_flight_bg_tasks: Arc<InFlightTracker>,
}

impl Default for RelayOpsState {
    fn default() -> Self {
        Self::new(DEFAULT_HEALTH_CHECK_TTL, DEFAULT_HEALTH_CHECK_TIMEOUT)
    }
}

impl RelayOpsState {
    pub(crate) fn new(health_ttl: Duration, health_timeout: Duration) -> Self {
        let (drain_tx, _drain_rx) = watch::channel(false);
        Self {
            metrics: Arc::new(RelayMetrics::new()),
            health_cache: Arc::new(CoalescedHealthCache::new(health_ttl, health_timeout)),
            draining: AtomicBool::new(false),
            unready: AtomicBool::new(false),
            drain_deadline: SyncMutex::new(None),
            drain_tx,
            active_connections: Arc::new(InFlightTracker::default()),
            in_flight_bg_tasks: Arc::new(InFlightTracker::default()),
        }
    }

    pub(crate) fn is_draining(&self) -> bool {
        self.draining.load(Ordering::Acquire)
    }

    pub(crate) fn is_unready(&self) -> bool {
        self.unready.load(Ordering::Acquire)
    }

    pub(crate) fn mark_unready(&self) {
        self.unready.store(true, Ordering::Release);
    }

    pub(crate) fn begin_drain(&self) {
        self.draining.store(true, Ordering::Release);
        self.metrics.set_draining(true);
        let _ = self.drain_tx.send(true);
    }

    pub(crate) fn begin_drain_with_deadline(&self, deadline: tokio::time::Instant) {
        {
            let mut slot = match self.drain_deadline.lock() {
                Ok(guard) => guard,
                Err(poisoned) => poisoned.into_inner(),
            };
            *slot = Some(match *slot {
                Some(existing) => existing.min(deadline),
                None => deadline,
            });
        }
        self.begin_drain();
    }

    pub(crate) fn remaining_drain_budget(&self) -> Option<Duration> {
        let slot = match self.drain_deadline.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        slot.map(|deadline| deadline.saturating_duration_since(tokio::time::Instant::now()))
    }

    pub(crate) fn subscribe_drain(&self) -> watch::Receiver<bool> {
        self.drain_tx.subscribe()
    }

    pub(crate) async fn check_readiness<P>(&self, provider: &P) -> bool
    where
        P: DurableDocumentStore + Clone + Send + Sync + 'static,
    {
        let ok = self.health_cache.check(provider).await;
        self.metrics.set_provider_health_ok(ok);
        ok
    }
}

/// Configuration for the isolated `--ops-bind` HTTP server (`ADR-0031` Items 14a & 14c).
#[derive(Debug, Clone)]
pub struct OpsServerConfig {
    /// Bearer token protecting `GET`/`HEAD /metrics`.
    /// When `None` and `allow_unauthenticated_metrics` is `false` (default, fail-closed),
    /// `/metrics` returns `403 Forbidden` (`{"error":"ops_disabled"}`).
    pub ops_bearer_token: Option<String>,
    /// Explicit opt-out allowing unauthenticated `GET`/`HEAD /metrics` when `ops_bearer_token` is
    /// `None` (`--allow-unauthenticated-metrics`). Default `false` (fail-closed).
    pub allow_unauthenticated_metrics: bool,
    /// Optional Bearer token enabling `DELETE /admin/v1/scopes/{doc_hex}/{scope_hex}`.
    /// When `None`, all `/admin/*` endpoints fail closed with `403 Forbidden`.
    pub admin_bearer_token: Option<String>,
    /// Maximum duration allowed to receive HTTP request headers on the ops listener.
    pub request_timeout: Duration,
}

impl Default for OpsServerConfig {
    fn default() -> Self {
        Self {
            ops_bearer_token: None,
            allow_unauthenticated_metrics: false,
            admin_bearer_token: None,
            request_timeout: Duration::from_secs(10),
        }
    }
}

/// Summary returned by graceful shutdown (`ADR-0031` Item 14b).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ShutdownReport {
    /// `true` when every drain step finished within the configured shutdown timeout.
    pub clean: bool,
    /// Number of idle rooms evicted at the start of drain.
    pub idle_rooms_evicted: usize,
    /// Number of dirty rooms flushed when `--shutdown-flush-snapshots` was enabled.
    pub snapshots_flushed: usize,
    /// Number of active room leases released during drain.
    pub leases_released: usize,
}

/// Aggregate outcome returned by per-document purge (`DELETE /admin/v1/documents/{doc_hex}` and
/// `arca9-relay purge-document`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PurgeDocumentOutcome {
    pub document_id: DocumentId,
    pub purged_scopes: Vec<ScopeId>,
    pub deleted_changes: u64,
    pub deleted_snapshots: u64,
    pub tombstoned: bool,
}

/// Parses a 32-character ASCII hexadecimal ID into 16 raw bytes.
pub(crate) fn parse_hex_id_16(raw: &str) -> Option<[u8; 16]> {
    if raw.len() != 32 {
        return None;
    }
    let mut out = [0u8; 16];
    let bytes = raw.as_bytes();
    for (i, slot) in out.iter_mut().enumerate() {
        let hi = (bytes[i * 2] as char).to_digit(16)?;
        let lo = (bytes[i * 2 + 1] as char).to_digit(16)?;
        *slot = ((hi << 4) | lo) as u8;
    }
    Some(out)
}

fn parse_purge_mode_query(query: Option<&str>) -> Result<PurgeMode, ()> {
    let mut mode = PurgeMode::Tombstone;
    if let Some(q) = query.filter(|s| !s.is_empty()) {
        for pair in q.split('&') {
            let (k, v) = pair.split_once('=').ok_or(())?;
            if k != "mode" {
                return Err(());
            }
            mode = match v {
                "tombstone" => PurgeMode::Tombstone,
                "hard-delete" => PurgeMode::HardDelete,
                _ => return Err(()),
            };
        }
    }
    Ok(mode)
}

fn parse_admin_purge_route(
    path: &str,
    query: Option<&str>,
) -> Result<(DocumentId, ScopeId, PurgeMode), ()> {
    let rest = path.strip_prefix("/admin/v1/scopes/").ok_or(())?;
    let mut parts = rest.split('/');
    let doc_hex = parts.next().ok_or(())?;
    let scope_hex = parts.next().ok_or(())?;
    if parts.next().is_some() {
        return Err(());
    }
    let doc_bytes = parse_hex_id_16(doc_hex).ok_or(())?;
    let scope_bytes = parse_hex_id_16(scope_hex).ok_or(())?;
    let mode = parse_purge_mode_query(query)?;
    Ok((
        DocumentId::from_bytes(doc_bytes),
        ScopeId::from_bytes(scope_bytes),
        mode,
    ))
}

/// Handles one non-WebSocket HTTP request on the public `--bind` listener.
/// Serves ONLY `/healthz` and `/readyz`; `/metrics` and `/admin/*` ALWAYS return `404`.
pub(crate) async fn handle_public_http_request<S, P>(
    stream: &mut S,
    method: &str,
    path: &str,
    ops: &RelayOpsState,
    provider: &P,
) -> WsResult<()>
where
    S: AsyncWrite + Unpin,
    P: DurableDocumentStore + Clone + Send + Sync + 'static,
{
    let is_get = method.eq_ignore_ascii_case("GET");
    let is_head = method.eq_ignore_ascii_case("HEAD");
    match path {
        "/healthz" => {
            if !is_get && !is_head {
                let _ = write_http_response(
                    stream,
                    405,
                    "Method Not Allowed",
                    "application/json",
                    &[("Allow", "GET, HEAD")],
                    br#"{"error":"method_not_allowed"}"#,
                    false,
                )
                .await;
                return Ok(());
            }
            // `/healthz` MUST remain 200 OK even while draining so orchestrators do not SIGKILL early.
            let _ = write_http_response(
                stream,
                200,
                "OK",
                "application/json",
                &[],
                br#"{"status":"ok"}"#,
                is_head,
            )
            .await;
        }
        "/readyz" => {
            if !is_get && !is_head {
                let _ = write_http_response(
                    stream,
                    405,
                    "Method Not Allowed",
                    "application/json",
                    &[("Allow", "GET, HEAD")],
                    br#"{"error":"method_not_allowed"}"#,
                    false,
                )
                .await;
                return Ok(());
            }
            if ops.is_draining() {
                let _ = write_draining_503(stream, is_head).await;
            } else if !ops.is_unready() && ops.check_readiness(provider).await {
                let _ = write_http_response(
                    stream,
                    200,
                    "OK",
                    "application/json",
                    &[],
                    br#"{"status":"ok"}"#,
                    is_head,
                )
                .await;
            } else {
                let _ = write_http_response(
                    stream,
                    503,
                    "Service Unavailable",
                    "application/json",
                    &[],
                    br#"{"status":"unhealthy"}"#,
                    is_head,
                )
                .await;
            }
        }
        _ => {
            // Never expose `/metrics`, `/admin/*`, or any other route on `--bind`.
            let _ = write_http_response(
                stream,
                404,
                "Not Found",
                "application/json",
                &[],
                br#"{"error":"not_found"}"#,
                is_head,
            )
            .await;
        }
    }
    Ok(())
}

/// Handles one HTTP/1.1 connection on the isolated `--ops-bind` listener.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn handle_ops_stream<
    S,
    P,
    FMetrics,
    FPurge,
    FPurgeFut,
    FListScopes,
    FListScopesFut,
    FPurgeDoc,
    FPurgeDocFut,
>(
    mut stream: S,
    config: &OpsServerConfig,
    ops: &RelayOpsState,
    provider: &P,
    render_metrics: FMetrics,
    purge_scope: FPurge,
    list_document_scopes: FListScopes,
    purge_document: FPurgeDoc,
) -> WsResult<()>
where
    S: AsyncRead + AsyncWrite + Unpin,
    P: DurableDocumentStore + Clone + Send + Sync + 'static,
    FMetrics: FnOnce() -> String,
    FPurge: FnOnce(DocumentId, ScopeId, PurgeMode) -> FPurgeFut,
    FPurgeFut: Future<Output = WsResult<PurgeScopeOutcome>>,
    FListScopes: FnOnce(DocumentId) -> FListScopesFut,
    FListScopesFut: Future<Output = WsResult<Vec<ScopeId>>>,
    FPurgeDoc: FnOnce(DocumentId, PurgeMode) -> FPurgeDocFut,
    FPurgeDocFut: Future<Output = WsResult<PurgeDocumentOutcome>>,
{
    match read_http_head(&mut stream, config.request_timeout).await {
        HttpHeadOutcome::HttpRequest {
            method,
            path,
            query,
            authorization,
            duplicate_authorization,
        } => {
            let is_get = method.eq_ignore_ascii_case("GET");
            let is_head = method.eq_ignore_ascii_case("HEAD");
            let is_delete = method.eq_ignore_ascii_case("DELETE");
            if path == "/healthz" || path == "/readyz" {
                return handle_public_http_request(&mut stream, &method, &path, ops, provider)
                    .await;
            }
            if path == "/metrics" {
                if !is_get && !is_head {
                    let _ = write_http_response(
                        &mut stream,
                        405,
                        "Method Not Allowed",
                        "application/json",
                        &[("Allow", "GET, HEAD")],
                        br#"{"error":"method_not_allowed"}"#,
                        false,
                    )
                    .await;
                    return Ok(());
                }
                if let Some(expected) = config.ops_bearer_token.as_deref() {
                    if !constant_time_bearer_matches(
                        authorization.as_deref(),
                        duplicate_authorization,
                        expected,
                    ) {
                        let _ = write_http_response(
                            &mut stream,
                            401,
                            "Unauthorized",
                            "application/json",
                            &[("WWW-Authenticate", "Bearer")],
                            br#"{"error":"unauthorized"}"#,
                            is_head,
                        )
                        .await;
                        return Ok(());
                    }
                } else if !config.allow_unauthenticated_metrics {
                    let _ = write_http_response(
                        &mut stream,
                        403,
                        "Forbidden",
                        "application/json",
                        &[],
                        br#"{"error":"ops_disabled"}"#,
                        is_head,
                    )
                    .await;
                    return Ok(());
                }
                let body = render_metrics();
                let _ = write_http_response(
                    &mut stream,
                    200,
                    "OK",
                    "text/plain; version=0.0.4; charset=utf-8",
                    &[],
                    body.as_bytes(),
                    is_head,
                )
                .await;
                return Ok(());
            }
            if path.starts_with("/admin/v1/scopes/") {
                let Some(expected_admin) = config.admin_bearer_token.as_deref() else {
                    let _ = write_http_response(
                        &mut stream,
                        403,
                        "Forbidden",
                        "application/json",
                        &[],
                        br#"{"error":"admin_disabled"}"#,
                        is_head,
                    )
                    .await;
                    return Ok(());
                };
                if !constant_time_bearer_matches(
                    authorization.as_deref(),
                    duplicate_authorization,
                    expected_admin,
                ) {
                    let _ = write_http_response(
                        &mut stream,
                        401,
                        "Unauthorized",
                        "application/json",
                        &[("WWW-Authenticate", "Bearer")],
                        br#"{"error":"unauthorized"}"#,
                        is_head,
                    )
                    .await;
                    return Ok(());
                }
                if !is_delete {
                    let _ = write_http_response(
                        &mut stream,
                        405,
                        "Method Not Allowed",
                        "application/json",
                        &[("Allow", "DELETE")],
                        br#"{"error":"method_not_allowed"}"#,
                        is_head,
                    )
                    .await;
                    return Ok(());
                }
                let (doc_id, scope_id, mode) =
                    match parse_admin_purge_route(&path, query.as_deref()) {
                        Ok(parsed) => parsed,
                        Err(()) => {
                            let _ = write_http_response(
                                &mut stream,
                                400,
                                "Bad Request",
                                "application/json",
                                &[],
                                br#"{"error":"invalid_request"}"#,
                                false,
                            )
                            .await;
                            return Ok(());
                        }
                    };
                match purge_scope(doc_id, scope_id, mode).await {
                    Ok(outcome) => {
                        let json = serde_json::json!({
                            "deleted_changes": outcome.deleted_changes,
                            "deleted_snapshots": outcome.deleted_snapshots,
                            "tombstoned": outcome.tombstoned,
                            "already_purged": outcome.already_purged,
                        })
                        .to_string();
                        let _ = write_http_response(
                            &mut stream,
                            200,
                            "OK",
                            "application/json",
                            &[],
                            json.as_bytes(),
                            false,
                        )
                        .await;
                    }
                    Err(_) => {
                        let _ = write_http_response(
                            &mut stream,
                            500,
                            "Internal Server Error",
                            "application/json",
                            &[],
                            br#"{"error":"purge_failed"}"#,
                            false,
                        )
                        .await;
                    }
                }
                return Ok(());
            }
            if let Some(rest) = path.strip_prefix("/admin/v1/documents/") {
                let Some(expected_admin) = config.admin_bearer_token.as_deref() else {
                    let _ = write_http_response(
                        &mut stream,
                        403,
                        "Forbidden",
                        "application/json",
                        &[],
                        br#"{"error":"admin_disabled"}"#,
                        is_head,
                    )
                    .await;
                    return Ok(());
                };
                if !constant_time_bearer_matches(
                    authorization.as_deref(),
                    duplicate_authorization,
                    expected_admin,
                ) {
                    let _ = write_http_response(
                        &mut stream,
                        401,
                        "Unauthorized",
                        "application/json",
                        &[("WWW-Authenticate", "Bearer")],
                        br#"{"error":"unauthorized"}"#,
                        is_head,
                    )
                    .await;
                    return Ok(());
                }
                let parts: Vec<&str> = rest.split('/').collect();
                match parts.as_slice() {
                    [doc_hex, "scopes"] => {
                        if !is_get && !is_head {
                            let _ = write_http_response(
                                &mut stream,
                                405,
                                "Method Not Allowed",
                                "application/json",
                                &[("Allow", "GET, HEAD")],
                                br#"{"error":"method_not_allowed"}"#,
                                false,
                            )
                            .await;
                            return Ok(());
                        }
                        let Some(doc_bytes) = parse_hex_id_16(doc_hex) else {
                            let _ = write_http_response(
                                &mut stream,
                                400,
                                "Bad Request",
                                "application/json",
                                &[],
                                br#"{"error":"invalid_request"}"#,
                                is_head,
                            )
                            .await;
                            return Ok(());
                        };
                        if query.as_deref().is_some_and(|q| !q.is_empty()) {
                            let _ = write_http_response(
                                &mut stream,
                                400,
                                "Bad Request",
                                "application/json",
                                &[],
                                br#"{"error":"invalid_request"}"#,
                                is_head,
                            )
                            .await;
                            return Ok(());
                        }
                        let doc_id = DocumentId::from_bytes(doc_bytes);
                        match list_document_scopes(doc_id).await {
                            Ok(scopes) => {
                                let scope_hexes: Vec<String> =
                                    scopes.iter().copied().map(ScopeId::to_hex).collect();
                                let json = serde_json::json!({
                                    "document_id": doc_id.to_hex(),
                                    "scopes": scope_hexes,
                                })
                                .to_string();
                                let _ = write_http_response(
                                    &mut stream,
                                    200,
                                    "OK",
                                    "application/json",
                                    &[],
                                    json.as_bytes(),
                                    is_head,
                                )
                                .await;
                            }
                            Err(_) => {
                                let _ = write_http_response(
                                    &mut stream,
                                    500,
                                    "Internal Server Error",
                                    "application/json",
                                    &[],
                                    br#"{"error":"list_scopes_failed"}"#,
                                    is_head,
                                )
                                .await;
                            }
                        }
                    }
                    [doc_hex] if !doc_hex.is_empty() => {
                        if !is_delete {
                            let _ = write_http_response(
                                &mut stream,
                                405,
                                "Method Not Allowed",
                                "application/json",
                                &[("Allow", "DELETE")],
                                br#"{"error":"method_not_allowed"}"#,
                                is_head,
                            )
                            .await;
                            return Ok(());
                        }
                        let (Some(doc_bytes), Ok(mode)) = (
                            parse_hex_id_16(doc_hex),
                            parse_purge_mode_query(query.as_deref()),
                        ) else {
                            let _ = write_http_response(
                                &mut stream,
                                400,
                                "Bad Request",
                                "application/json",
                                &[],
                                br#"{"error":"invalid_request"}"#,
                                false,
                            )
                            .await;
                            return Ok(());
                        };
                        let doc_id = DocumentId::from_bytes(doc_bytes);
                        match purge_document(doc_id, mode).await {
                            Ok(outcome) => {
                                let scope_hexes: Vec<String> = outcome
                                    .purged_scopes
                                    .iter()
                                    .copied()
                                    .map(ScopeId::to_hex)
                                    .collect();
                                let json = serde_json::json!({
                                    "document_id": outcome.document_id.to_hex(),
                                    "purged_scopes": scope_hexes,
                                    "deleted_changes": outcome.deleted_changes,
                                    "deleted_snapshots": outcome.deleted_snapshots,
                                    "tombstoned": outcome.tombstoned,
                                })
                                .to_string();
                                let _ = write_http_response(
                                    &mut stream,
                                    200,
                                    "OK",
                                    "application/json",
                                    &[],
                                    json.as_bytes(),
                                    false,
                                )
                                .await;
                            }
                            Err(_) => {
                                let _ = write_http_response(
                                    &mut stream,
                                    500,
                                    "Internal Server Error",
                                    "application/json",
                                    &[],
                                    br#"{"error":"purge_failed"}"#,
                                    false,
                                )
                                .await;
                            }
                        }
                    }
                    _ => {
                        let _ = write_http_response(
                            &mut stream,
                            400,
                            "Bad Request",
                            "application/json",
                            &[],
                            br#"{"error":"invalid_request"}"#,
                            is_head,
                        )
                        .await;
                    }
                }
                return Ok(());
            }
            if path == "/admin" || path.starts_with("/admin/") {
                let status = if config.admin_bearer_token.is_none() {
                    (
                        403,
                        "Forbidden",
                        br#"{"error":"admin_disabled"}"#.as_slice(),
                    )
                } else {
                    (404, "Not Found", br#"{"error":"not_found"}"#.as_slice())
                };
                let _ = write_http_response(
                    &mut stream,
                    status.0,
                    status.1,
                    "application/json",
                    &[],
                    status.2,
                    is_head,
                )
                .await;
                return Ok(());
            }
            let _ = write_http_response(
                &mut stream,
                404,
                "Not Found",
                "application/json",
                &[],
                br#"{"error":"not_found"}"#,
                is_head,
            )
            .await;
            Ok(())
        }
        HttpHeadOutcome::WebSocketUpgrade { .. } => {
            let _ = write_http_response(
                &mut stream,
                404,
                "Not Found",
                "application/json",
                &[],
                br#"{"error":"not_found"}"#,
                false,
            )
            .await;
            Ok(())
        }
        HttpHeadOutcome::HeadersTooLarge => {
            let _ = write_http_response(
                &mut stream,
                431,
                "Request Header Fields Too Large",
                "application/json",
                &[],
                br#"{"error":"headers_too_large"}"#,
                false,
            )
            .await;
            Err(WsRelayError::Transport(
                "HTTP request headers exceeded 16 KiB limit".into(),
            ))
        }
        HttpHeadOutcome::Malformed => {
            let _ = write_http_response(
                &mut stream,
                400,
                "Bad Request",
                "application/json",
                &[],
                br#"{"error":"bad_request"}"#,
                false,
            )
            .await;
            Err(WsRelayError::Transport("malformed HTTP/1.1 request".into()))
        }
        HttpHeadOutcome::Closed => Err(WsRelayError::Transport(
            "connection closed before HTTP request headers completed".into(),
        )),
        HttpHeadOutcome::TimedOut => Err(WsRelayError::Transport(
            "HTTP request header read timed out".into(),
        )),
    }
}

pub(crate) async fn run_tcp_listener<FServe, FServeFut>(
    listener: TcpListener,
    stop_rx: watch::Receiver<bool>,
    pending_limit: usize,
    ops: Arc<RelayOpsState>,
    serve_stream: FServe,
) -> io::Result<()>
where
    FServe: Fn(TcpStream, OwnedSemaphorePermit) -> FServeFut,
    FServeFut: Future<Output = ()> + Send + 'static,
{
    run_accept_loop(
        || async { listener.accept().await.map(|(stream, _)| stream) },
        stop_rx,
        pending_limit,
        &ops,
        serve_stream,
    )
    .await
}

async fn run_accept_loop<S, FAccept, FAcceptFut, FServe, FServeFut>(
    mut accept: FAccept,
    mut stop_rx: watch::Receiver<bool>,
    pending_limit: usize,
    ops: &RelayOpsState,
    serve_stream: FServe,
) -> io::Result<()>
where
    FAccept: FnMut() -> FAcceptFut,
    FAcceptFut: Future<Output = io::Result<S>>,
    FServe: Fn(S, OwnedSemaphorePermit) -> FServeFut,
    FServeFut: Future<Output = ()> + Send + 'static,
{
    let pending = Arc::new(Semaphore::new(pending_limit));
    let mut backoff = INITIAL_ACCEPT_BACKOFF;
    loop {
        let accepted = tokio::select! {
            biased;
            _ = stop_rx.wait_for(|stop| *stop) => return Ok(()),
            accepted = async {
                // Leave excess connections in the kernel backlog. Each accepted
                // socket already owns a slot when its task is spawned.
                let slot = Arc::clone(&pending).acquire_owned().await.map_err(|_| {
                    io::Error::other("listener admission semaphore closed")
                })?;
                accept().await.map(|stream| (stream, slot))
            } => accepted,
        };
        match accepted {
            Ok((stream, slot)) => {
                backoff = INITIAL_ACCEPT_BACKOFF;
                tokio::spawn(serve_stream(stream, slot));
            }
            Err(error) if retryable_accept_error(&error) => {
                tokio::select! {
                    biased;
                    _ = stop_rx.wait_for(|stop| *stop) => return Ok(()),
                    () = tokio::time::sleep(backoff) => {}
                }
                backoff = (backoff * 2).min(MAX_ACCEPT_BACKOFF);
            }
            Err(error) => {
                ops.mark_unready();
                return Err(error);
            }
        }
    }
}

fn retryable_accept_error(error: &io::Error) -> bool {
    use io::ErrorKind;
    if matches!(
        error.kind(),
        ErrorKind::Interrupted
            | ErrorKind::WouldBlock
            | ErrorKind::ConnectionAborted
            | ErrorKind::ConnectionReset
            | ErrorKind::OutOfMemory
            | ErrorKind::NetworkDown
            | ErrorKind::NetworkUnreachable
            | ErrorKind::HostUnreachable
            | ErrorKind::TimedOut
    ) {
        return true;
    }
    #[cfg(unix)]
    if matches!(
        error.raw_os_error(),
        Some(libc::EMFILE | libc::ENFILE | libc::ENOBUFS)
    ) {
        return true;
    }
    #[cfg(target_os = "linux")]
    if matches!(
        error.raw_os_error(),
        Some(libc::EPROTO | libc::ENOPROTOOPT | libc::EHOSTDOWN | libc::ENONET | libc::EOPNOTSUPP)
    ) {
        // Linux may return an already pending network error from the incoming socket.
        return true;
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::Networking::WinSock::{WSAEMFILE, WSAENOBUFS};
        if matches!(error.raw_os_error(), Some(WSAEMFILE | WSAENOBUFS)) {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod listener_tests {
    use super::*;
    use std::future::{pending, ready};
    use tokio::sync::mpsc;

    #[tokio::test]
    async fn transient_error_recovers_and_admission_waits_for_a_free_slot() {
        let (stop, stop_rx) = watch::channel(false);
        let (attempted, mut attempts) = mpsc::unbounded_channel();
        let (served, mut handlers) = mpsc::unbounded_channel();
        let listener = tokio::spawn(async move {
            let ops = RelayOpsState::default();
            let mut attempt = 0;
            run_accept_loop(
                move || {
                    attempt += 1;
                    attempted.send(attempt).unwrap();
                    ready(if attempt == 1 {
                        Err(io::ErrorKind::ConnectionAborted.into())
                    } else {
                        Ok(attempt)
                    })
                },
                stop_rx,
                1,
                &ops,
                move |id, slot| {
                    let served = served.clone();
                    async move { served.send((id, slot)).unwrap() }
                },
            )
            .await
        });

        tokio::time::timeout(Duration::from_secs(2), async {
            assert_eq!(attempts.recv().await, Some(1));
            assert_eq!(attempts.recv().await, Some(2));
            let (id, first_slot) = handlers.recv().await.unwrap();
            assert_eq!(id, 2);
            assert!(matches!(
                attempts.try_recv(),
                Err(mpsc::error::TryRecvError::Empty)
            ));

            drop(first_slot);
            assert_eq!(attempts.recv().await, Some(3));
            let (id, second_slot) = handlers.recv().await.unwrap();
            assert_eq!(id, 3);
            stop.send(true).unwrap();
            listener.await.unwrap().unwrap();
            drop(second_slot);
        })
        .await
        .expect("listener should recover, admit one slot at a time, and stop while full");
    }

    #[tokio::test]
    async fn stop_interrupts_accept_backoff() {
        let (stop, stop_rx) = watch::channel(false);
        let ops = RelayOpsState::default();
        let listener = run_accept_loop(
            || ready(Err::<(), _>(io::ErrorKind::ConnectionAborted.into())),
            stop_rx,
            1,
            &ops,
            |(), _| pending(),
        );
        tokio::pin!(listener);
        assert!(futures_util::poll!(&mut listener).is_pending());

        stop.send(true).unwrap();
        assert!(matches!(
            futures_util::poll!(&mut listener),
            Poll::Ready(Ok(()))
        ));
        assert!(!ops.is_unready());
    }

    #[tokio::test]
    async fn terminal_listener_error_marks_surviving_readiness_unavailable() {
        let (_stop, stop_rx) = watch::channel(false);
        let ops = RelayOpsState::default();
        let failure = run_accept_loop(
            || ready(Err::<(), _>(io::ErrorKind::PermissionDenied.into())),
            stop_rx,
            1,
            &ops,
            |(), _| pending(),
        )
        .await
        .unwrap_err();
        assert_eq!(failure.kind(), io::ErrorKind::PermissionDenied);

        let (mut server, mut probe) = tokio::io::duplex(1024);
        let provider = collab_provider::MemoryProvider::default();
        handle_public_http_request(&mut server, "GET", "/readyz", &ops, &provider)
            .await
            .unwrap();
        drop(server);
        let mut response = String::new();
        probe.read_to_string(&mut response).await.unwrap();
        assert!(response.starts_with("HTTP/1.1 503 Service Unavailable\r\n"));
    }

    #[test]
    #[cfg(unix)]
    fn descriptor_and_buffer_pressure_are_retryable() {
        for errno in [libc::EMFILE, libc::ENFILE, libc::ENOBUFS] {
            assert!(retryable_accept_error(&io::Error::from_raw_os_error(errno)));
        }
    }
}

/// Parses an `http://host[:port][/path]` URL for the stdlib `healthcheck` CLI probe.
#[derive(Debug, Clone, PartialEq, Eq)]
struct ParsedHttpUrl {
    host: String,
    port: u16,
    host_header: String,
    target: String,
}

fn parse_http_url(raw: &str) -> Result<ParsedHttpUrl, String> {
    let rest = raw
        .strip_prefix("http://")
        .ok_or_else(|| format!("healthcheck URL must start with http://, got {raw:?}"))?;
    if rest.is_empty() {
        return Err(String::from("healthcheck URL is missing host"));
    }
    let (authority, target) = match rest.find('/') {
        Some(idx) => (&rest[..idx], &rest[idx..]),
        None => (rest, "/"),
    };
    if authority.is_empty() || authority.contains('@') {
        return Err(format!("invalid authority in healthcheck URL {raw:?}"));
    }
    if target.bytes().any(|b| b <= 0x20 || b == 0x7f) {
        return Err(String::from(
            "healthcheck URL path contains invalid whitespace or control characters",
        ));
    }
    let (host, port) = if let Some(bracket_rest) = authority.strip_prefix('[') {
        let close = bracket_rest
            .find(']')
            .ok_or_else(|| format!("unterminated IPv6 host in {raw:?}"))?;
        let ipv6 = &bracket_rest[..close];
        if ipv6.is_empty() {
            return Err(format!("empty IPv6 host in {raw:?}"));
        }
        let after = &bracket_rest[close + 1..];
        let port = if after.is_empty() {
            80
        } else if let Some(port_str) = after.strip_prefix(':') {
            port_str
                .parse::<u16>()
                .map_err(|_| format!("invalid port {port_str:?} in {raw:?}"))?
        } else {
            return Err(format!("unexpected trailing characters in host {raw:?}"));
        };
        (ipv6.to_owned(), port)
    } else if let Some((h, port_str)) = authority.rsplit_once(':') {
        if h.is_empty() {
            return Err(format!("empty host in {raw:?}"));
        }
        let port = port_str
            .parse::<u16>()
            .map_err(|_| format!("invalid port {port_str:?} in {raw:?}"))?;
        (h.to_owned(), port)
    } else {
        (authority.to_owned(), 80)
    };
    if host.bytes().any(|b| b <= 0x20 || b == 0x7f) {
        return Err(String::from(
            "healthcheck URL host contains invalid characters",
        ));
    }
    Ok(ParsedHttpUrl {
        host,
        port,
        host_header: authority.to_owned(),
        target: target.to_owned(),
    })
}

/// Pure standard-library HTTP/1.1 `GET` probe used by `arca9-relay healthcheck` and
/// `deploy/Dockerfile.relay` (`HEALTHCHECK` with zero `curl`/`wget` packages).
/// Returns `Ok(status_code)` iff HTTP status is `2xx`.
pub fn run_http_healthcheck(url: &str, timeout: Duration) -> Result<u16, String> {
    if timeout.is_zero() {
        return Err(String::from(
            "healthcheck timeout must be greater than zero",
        ));
    }
    let parsed = parse_http_url(url)?;
    let deadline = Instant::now() + timeout;

    let addrs: Vec<_> = (parsed.host.as_str(), parsed.port)
        .to_socket_addrs()
        .map_err(|err| format!("failed to resolve {}:{}: {err}", parsed.host, parsed.port))?
        .collect();
    if addrs.is_empty() {
        return Err(format!(
            "no socket addresses resolved for {}:{}",
            parsed.host, parsed.port
        ));
    }

    let mut last_err = None;
    let mut stream_opt = None;
    for addr in addrs {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(String::from("healthcheck timed out while connecting"));
        }
        match StdTcpStream::connect_timeout(&addr, remaining) {
            Ok(s) => {
                stream_opt = Some(s);
                break;
            }
            Err(err) => {
                last_err = Some(err);
            }
        }
    }
    let mut stream = stream_opt.ok_or_else(|| {
        format!(
            "failed to connect to {}:{}: {}",
            parsed.host,
            parsed.port,
            last_err
                .map(|e| e.to_string())
                .unwrap_or_else(|| String::from("connection failed"))
        )
    })?;

    let remaining = deadline.saturating_duration_since(Instant::now());
    if remaining.is_zero() {
        return Err(String::from("healthcheck timed out"));
    }
    let _ = stream.set_write_timeout(Some(remaining));
    let _ = stream.set_read_timeout(Some(remaining));

    let request = format!(
        "GET {} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\nUser-Agent: arca9-relay-healthcheck\r\n\r\n",
        parsed.target, parsed.host_header
    );
    stream
        .write_all(request.as_bytes())
        .map_err(|err| format!("failed to send healthcheck request: {err}"))?;
    let _ = stream.flush();

    let mut response = Vec::with_capacity(512);
    let mut chunk = [0u8; 512];
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err(String::from("healthcheck timed out reading response"));
        }
        let _ = stream.set_read_timeout(Some(remaining));
        let n = stream
            .read(&mut chunk)
            .map_err(|err| format!("failed to read healthcheck response: {err}"))?;
        if n == 0 {
            break;
        }
        let take = n.min(MAX_HEALTHCHECK_RESPONSE_BYTES.saturating_sub(response.len()));
        response.extend_from_slice(&chunk[..take]);
        if response.windows(2).any(|w| w == b"\r\n")
            || response.len() >= MAX_HEALTHCHECK_RESPONSE_BYTES
        {
            break;
        }
    }

    let first_line_end = response
        .windows(2)
        .position(|w| w == b"\r\n")
        .ok_or_else(|| String::from("malformed HTTP response: missing status line"))?;
    let status_line = std::str::from_utf8(&response[..first_line_end])
        .map_err(|_| String::from("malformed HTTP response: status line is not UTF-8"))?;
    let mut parts = status_line.split_whitespace();
    let http_version = parts
        .next()
        .ok_or_else(|| String::from("malformed HTTP response: empty status line"))?;
    if !http_version.starts_with("HTTP/1.") {
        return Err(format!("unsupported HTTP version {http_version:?}"));
    }
    let code_str = parts
        .next()
        .ok_or_else(|| String::from("malformed HTTP response: missing status code"))?;
    let status_code = code_str
        .parse::<u16>()
        .map_err(|_| format!("invalid HTTP status code {code_str:?}"))?;
    if (200..300).contains(&status_code) {
        Ok(status_code)
    } else {
        Err(format!("healthcheck returned HTTP {status_code}"))
    }
}
