use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use collab_provider::{
    DurableDocumentStore, FileSystemProvider, MemoryProvider, ProviderError, ProviderHealth,
    ProviderResult, PruneChangesPolicy, RoomLeaseOwnerId,
};
use collab_relay::{RelayRoom, RelayRoomConfig, SealPolicy};
use collab_runtime::DocumentRuntime;
use collab_snapshot::kernel::official_registry_sha256;
use collab_types::{
    ActorId, ComponentRegistryHash, ComponentRegistryIdentity, DocumentId, ScopeId, TextId,
    TransactionMetadata,
};
use collab_ws::{
    sign_room_ticket_hs256, CatchUpMode, FramePayload, FrameType, MultiRoomRelayConfig,
    MultiRoomWebSocketRelay, OpsServerConfig, RoomTicketClaims, RoomTicketVerifier,
    TicketPermissions, VerificationKey, WebSocketRelay, WireFrame,
    ARCANINE_TICKET_SUBPROTOCOL_PREFIX, ARCANINE_WS_SUBPROTOCOL, DEFAULT_MAX_FRAME_BYTES,
};
use futures_util::{SinkExt, StreamExt};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::header::{AUTHORIZATION, SEC_WEBSOCKET_PROTOCOL};
use tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::{connect_async, MaybeTlsStream, WebSocketStream};

type ClientWs = WebSocketStream<MaybeTlsStream<TcpStream>>;

fn doc_id(n: u8) -> DocumentId {
    DocumentId::from_bytes([n; 16])
}

fn scope_id(n: u8) -> ScopeId {
    ScopeId::from_bytes([n; 16])
}

fn actor_id(n: u8) -> ActorId {
    ActorId::from_bytes([n; 16])
}

fn official_registry() -> ComponentRegistryIdentity {
    ComponentRegistryIdentity {
        hash: ComponentRegistryHash::from_bytes(official_registry_sha256()),
    }
}

fn temp_dir(label: &str) -> PathBuf {
    let mut path = std::env::temp_dir();
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    path.push(format!(
        "arca9-ops-test-{label}-{}-{nanos}",
        std::process::id()
    ));
    std::fs::create_dir_all(&path).unwrap();
    path
}

async fn raw_http(addr: std::net::SocketAddr, request: &str) -> (u16, String, String) {
    let mut stream = TcpStream::connect(addr).await.unwrap();
    let _ = stream.write_all(request.as_bytes()).await;
    let _ = stream.flush().await;
    let mut buf = Vec::new();
    let mut chunk = [0u8; 4096];
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            match stream.read(&mut chunk).await {
                Ok(0) => break,
                Ok(n) => buf.extend_from_slice(&chunk[..n]),
                Err(err)
                    if err.kind() == std::io::ErrorKind::ConnectionReset && !buf.is_empty() =>
                {
                    break;
                }
                Err(err) => panic!("raw_http read failed: {err}"),
            }
        }
    })
    .await
    .expect("HTTP response timed out");
    let raw = String::from_utf8_lossy(&buf).into_owned();
    let (head, body) = raw.split_once("\r\n\r\n").unwrap_or((raw.as_str(), ""));
    let status = head
        .lines()
        .next()
        .and_then(|line| line.split_whitespace().nth(1))
        .and_then(|code| code.parse::<u16>().ok())
        .unwrap_or(0);
    (status, head.to_owned(), body.to_owned())
}

async fn write_frame(ws: &mut ClientWs, frame: &WireFrame) {
    ws.send(Message::Binary(frame.encode().unwrap()))
        .await
        .unwrap();
}

async fn read_frame(ws: &mut ClientWs) -> WireFrame {
    let msg = tokio::time::timeout(Duration::from_secs(3), ws.next())
        .await
        .expect("timed out waiting for wire frame")
        .expect("socket closed unexpectedly")
        .expect("websocket read error");
    let Message::Binary(bytes) = msg else {
        panic!("expected binary wire frame, got {msg:?}");
    };
    WireFrame::decode(&bytes).unwrap()
}

fn seed_text_change(runtime: &mut DocumentRuntime, initial: &str) -> (TextId, Vec<u8>) {
    let commit = runtime.seed_root_text(initial).unwrap();
    let text_id = match commit.created.as_slice() {
        [collab_types::CreatedIdentity::RootText(tid)] => *tid,
        other => panic!("expected single RootText created identity, got {other:?}"),
    };
    (text_id, commit.outbound_change)
}

fn make_text_insert_change(runtime: &mut DocumentRuntime, text_id: TextId, text: &str) -> Vec<u8> {
    let scalar_index = runtime
        .text_view(text_id)
        .map(|view| view.visible.chars().count())
        .unwrap_or(0);
    let commit = runtime
        .transact(
            TransactionMetadata::default(),
            &[collab_types::Command::InsertText {
                text_id,
                scalar_index,
                text: text.to_owned(),
            }],
        )
        .unwrap();
    commit.outbound_change
}

#[derive(Clone)]
struct ControlledHealthProvider {
    inner: MemoryProvider,
    healthy: Arc<AtomicBool>,
    health_calls: Arc<AtomicUsize>,
    health_delay: Duration,
}

impl ControlledHealthProvider {
    fn new(health_delay: Duration) -> Self {
        Self {
            inner: MemoryProvider::default(),
            healthy: Arc::new(AtomicBool::new(true)),
            health_calls: Arc::new(AtomicUsize::new(0)),
            health_delay,
        }
    }
}

impl DurableDocumentStore for ControlledHealthProvider {
    fn append_batch(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        changes: &[Vec<u8>],
    ) -> ProviderResult<collab_provider::AppendReceipt> {
        self.inner.append_batch(document_id, scope_id, changes)
    }

    fn append_validated_batch(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        changes: &[Arc<collab_history::ChangeRecord>],
    ) -> ProviderResult<collab_provider::AppendReceipt> {
        self.inner
            .append_validated_batch(document_id, scope_id, changes)
    }

    fn load_actor_range(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        actor_id: ActorId,
        start_sequence: u64,
        end_sequence: u64,
    ) -> ProviderResult<collab_provider::ChangePage> {
        self.inner.load_actor_range(
            document_id,
            scope_id,
            actor_id,
            start_sequence,
            end_sequence,
        )
    }

    fn load_by_ids(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        change_ids: &[collab_types::ChangeId],
    ) -> ProviderResult<Vec<collab_provider::StoredChange>> {
        self.inner.load_by_ids(document_id, scope_id, change_ids)
    }

    fn load_after_cursor(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        cursor: Option<u64>,
        limit: usize,
    ) -> ProviderResult<collab_provider::ChangePage> {
        self.inner
            .load_after_cursor(document_id, scope_id, cursor, limit)
    }

    fn latest_ingest_cursor(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
    ) -> ProviderResult<Option<u64>> {
        self.inner.latest_ingest_cursor(document_id, scope_id)
    }

    fn read_latest_snapshot(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
    ) -> ProviderResult<Option<collab_provider::SnapshotRecord>> {
        self.inner.read_latest_snapshot(document_id, scope_id)
    }

    fn compare_and_swap_snapshot(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        expected_generation: u64,
        snapshot: collab_provider::SnapshotRecord,
    ) -> ProviderResult<bool> {
        self.inner
            .compare_and_swap_snapshot(document_id, scope_id, expected_generation, snapshot)
    }

    fn read_scope_lineage(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
    ) -> ProviderResult<collab_provider::ScopeLineage> {
        self.inner.read_scope_lineage(document_id, scope_id)
    }

    fn record_scope_predecessor(
        &self,
        record: collab_provider::ScopePredecessorRecord,
    ) -> ProviderResult<()> {
        self.inner.record_scope_predecessor(record)
    }

    fn seal_scope(&self, record: collab_provider::ScopeSealRecord) -> ProviderResult<()> {
        self.inner.seal_scope(record)
    }

    fn list_scopes(&self, document_id: DocumentId) -> ProviderResult<Vec<ScopeId>> {
        self.inner.list_scopes(document_id)
    }

    fn health_check(&self) -> ProviderResult<ProviderHealth> {
        self.health_calls.fetch_add(1, Ordering::AcqRel);
        if !self.health_delay.is_zero() {
            std::thread::sleep(self.health_delay);
        }
        if self.healthy.load(Ordering::Acquire) {
            Ok(ProviderHealth {
                healthy: true,
                detail: None,
            })
        } else {
            Err(ProviderError::Database(
                "FATAL: password authentication failed for /secret/pgpass".into(),
            ))
        }
    }
}

#[tokio::test]
async fn item_14a_http_ws_demux_coalesced_readyz_ops_metrics_and_jwt_prefixed_stream() {
    let provider = ControlledHealthProvider::new(Duration::from_millis(60));
    let secret = b"0123456789abcdef0123456789abcdef-jwt-secret".to_vec();
    let verifier = Arc::new(
        RoomTicketVerifier::new(vec![VerificationKey::hs256(None, secret.clone()).unwrap()])
            .unwrap(),
    );
    let config = MultiRoomRelayConfig {
        auth_verifier: Some(verifier),
        ..MultiRoomRelayConfig::default()
    }
    .with_health_check_config(Duration::from_millis(250), Duration::from_secs(2));
    let relay = MultiRoomWebSocketRelay::new(provider.clone(), config);

    let ws_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let ws_addr = ws_listener.local_addr().unwrap();
    let relay_srv = relay.clone();
    let ws_task = tokio::spawn(async move {
        while let Ok((stream, _)) = ws_listener.accept().await {
            let r = relay_srv.clone();
            tokio::spawn(async move {
                let _ = r.accept_socket(stream).await;
            });
        }
    });

    let ops_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let ops_addr = ops_listener.local_addr().unwrap();
    let ops_token = "ops-secret-token-xyz";
    let (ops_stop, _ops_task) = relay.spawn_ops_server(
        ops_listener,
        OpsServerConfig {
            ops_bearer_token: Some(ops_token.to_owned()),
            admin_bearer_token: None,
            ..OpsServerConfig::default()
        },
    );

    // 1. `/healthz` GET and HEAD return 200 OK.
    let (status, _, body) =
        raw_http(ws_addr, "GET /healthz HTTP/1.1\r\nHost: localhost\r\n\r\n").await;
    assert_eq!(status, 200);
    assert_eq!(body, r#"{"status":"ok"}"#);
    let (status, head, body) =
        raw_http(ws_addr, "HEAD /healthz HTTP/1.1\r\nHost: localhost\r\n\r\n").await;
    assert_eq!(status, 200);
    assert!(head.contains("Content-Length: 15"));
    assert!(body.is_empty());

    // 2. `/readyz` single-flight coalescing: 8 concurrent requests trigger ONLY 1 provider.health_check().
    let mut futs = Vec::new();
    for _ in 0..8 {
        futs.push(raw_http(
            ws_addr,
            "GET /readyz HTTP/1.1\r\nHost: localhost\r\n\r\n",
        ));
    }
    let results = futures_util::future::join_all(futs).await;
    for (status, _, body) in results {
        assert_eq!(status, 200);
        assert_eq!(body, r#"{"status":"ok"}"#);
    }
    assert_eq!(
        provider.health_calls.load(Ordering::Acquire),
        1,
        "concurrent /readyz probes must coalesce into one single-flight health_check"
    );

    // Cached within TTL: 0 additional calls.
    let (status, _, _) = raw_http(ws_addr, "GET /readyz HTTP/1.1\r\nHost: localhost\r\n\r\n").await;
    assert_eq!(status, 200);
    assert_eq!(provider.health_calls.load(Ordering::Acquire), 1);

    // 3. Unhealthy provider returns 503 with zero raw SQL/file-path error leakage.
    tokio::time::sleep(Duration::from_millis(280)).await;
    provider.healthy.store(false, Ordering::Release);
    let (status, _, body) =
        raw_http(ws_addr, "GET /readyz HTTP/1.1\r\nHost: localhost\r\n\r\n").await;
    assert_eq!(status, 503);
    assert_eq!(body, r#"{"status":"unhealthy"}"#);
    assert!(!body.contains("pgpass"));
    assert!(!body.contains("FATAL"));

    // Restore healthy provider.
    tokio::time::sleep(Duration::from_millis(280)).await;
    provider.healthy.store(true, Ordering::Release);
    let (status, _, _) = raw_http(ws_addr, "GET /readyz HTTP/1.1\r\nHost: localhost\r\n\r\n").await;
    assert_eq!(status, 200);

    // 4. `/metrics` and `/admin/*` MUST NEVER be exposed on `--bind` (404).
    let (status, _, _) =
        raw_http(ws_addr, "GET /metrics HTTP/1.1\r\nHost: localhost\r\n\r\n").await;
    assert_eq!(status, 404);
    let (status, _, _) = raw_http(
        ws_addr,
        "DELETE /admin/v1/scopes/01010101010101010101010101010101/01010101010101010101010101010101 HTTP/1.1\r\nHost: localhost\r\n\r\n",
    )
    .await;
    assert_eq!(status, 404);

    // 5. Malformed and > 16 KiB headers return 400 and 431 cleanly.
    let (status, _, _) = raw_http(ws_addr, "GARBAGE NOT HTTP\r\n\r\n").await;
    assert_eq!(status, 400);
    let huge_hdr = format!(
        "GET /healthz HTTP/1.1\r\nHost: localhost\r\nX-Pad: {}\r\n\r\n",
        "a".repeat(17 * 1024)
    );
    let (status, _, _) = raw_http(ws_addr, &huge_hdr).await;
    assert_eq!(status, 431);

    // 6. Normal WebSocket upgrade with SPEC-013 JWT auth works cleanly through `PrefixedStream`!
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let doc = doc_id(10);
    let scope = scope_id(10);
    let claims = RoomTicketClaims {
        issuer: None,
        audience: None,
        subject: "alice".to_owned(),
        document_id: doc,
        scope_id: scope,
        permissions: TicketPermissions {
            read: true,
            write: true,
            comment: true,
            seal: false,
            presence: true,
            structural: true,
        },
        issued_at: Some(now.saturating_sub(5)),
        not_before: None,
        expires_at: now + 300,
        token_id: Some("jti-1".to_owned()),
        acting_for: None,
        origin: None,
        allowed_origins: None,
        feed_scope: None,
    };
    let jwt = sign_room_ticket_hs256(&claims, &secret, None).unwrap();

    // Test carrier 1: Authorization: Bearer
    let mut req = format!("ws://{ws_addr}").into_client_request().unwrap();
    req.headers_mut()
        .insert(AUTHORIZATION, format!("Bearer {jwt}").parse().unwrap());
    req.headers_mut().insert(
        SEC_WEBSOCKET_PROTOCOL,
        ARCANINE_WS_SUBPROTOCOL.parse().unwrap(),
    );
    let (mut ws1, resp1) = connect_async(req).await.unwrap();
    assert_eq!(
        resp1.headers().get(SEC_WEBSOCKET_PROTOCOL).unwrap(),
        ARCANINE_WS_SUBPROTOCOL
    );
    let hello = WireFrame::client_hello(
        actor_id(10),
        doc,
        scope,
        DEFAULT_MAX_FRAME_BYTES as u64,
        official_registry(),
    );
    write_frame(&mut ws1, &hello).await;
    let sh = read_frame(&mut ws1).await;
    assert_eq!(sh.frame_type, FrameType::ServerHello);

    // Test carrier 2: browser subprotocol `arcanine.ticket.<jwt>`
    let mut req2 = format!("ws://{ws_addr}").into_client_request().unwrap();
    req2.headers_mut().insert(
        SEC_WEBSOCKET_PROTOCOL,
        format!("{ARCANINE_WS_SUBPROTOCOL}, {ARCANINE_TICKET_SUBPROTOCOL_PREFIX}{jwt}")
            .parse()
            .unwrap(),
    );
    let (mut ws2, _) = connect_async(req2).await.unwrap();
    let open = WireFrame::client_open(doc, scope, 1, DEFAULT_MAX_FRAME_BYTES as u64, false);
    write_frame(&mut ws2, &open).await;
    let so = read_frame(&mut ws2).await;
    assert_eq!(so.frame_type, FrameType::ServerOpen);

    // 7. `--ops-bind` `/metrics` requires constant-time bearer auth, `/healthz` and `/readyz` stay probe-friendly.
    let (status, _, _) =
        raw_http(ops_addr, "GET /healthz HTTP/1.1\r\nHost: localhost\r\n\r\n").await;
    assert_eq!(status, 200);
    let (status, _, _) =
        raw_http(ops_addr, "GET /readyz HTTP/1.1\r\nHost: localhost\r\n\r\n").await;
    assert_eq!(status, 200);
    let (status, _, _) =
        raw_http(ops_addr, "GET /metrics HTTP/1.1\r\nHost: localhost\r\n\r\n").await;
    assert_eq!(status, 401);
    let (status, _, _) = raw_http(
        ops_addr,
        "GET /metrics HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer wrong\r\n\r\n",
    )
    .await;
    assert_eq!(status, 401);
    let (status, head, metrics_body) = raw_http(
        ops_addr,
        &format!(
            "GET /metrics HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {ops_token}\r\n\r\n"
        ),
    )
    .await;
    assert_eq!(status, 200);
    assert!(head.contains("text/plain; version=0.0.4; charset=utf-8"));
    for metric_name in [
        "arca9_relay_up 1",
        "arca9_relay_draining 0",
        "arca9_relay_rooms_loaded 1",
        "arca9_relay_sessions_active{mode=\"embedded\"} 1",
        "arca9_relay_sessions_active{mode=\"thin\"} 1",
        "arca9_relay_blocking_permits_available ",
        "arca9_relay_provider_health_ok 1",
        "arca9_relay_ws_upgrades_total{outcome=\"accepted\"} 2",
        "arca9_relay_commits_total{kind=\"batch\",outcome=\"ok\"}",
        "arca9_relay_nacks_total{code=\"Forbidden\"}",
        "arca9_relay_snapshots_total{outcome=\"ok\"}",
        "arca9_relay_lease_renewals_total{outcome=\"ok\"}",
    ] {
        assert!(
            metrics_body.contains(metric_name),
            "missing metric {metric_name:?} in:\n{metrics_body}"
        );
    }
    // Must never leak tenant identifiers in Prometheus labels!
    assert!(!metrics_body.contains(&doc.to_hex()));
    assert!(!metrics_body.contains("alice"));

    // 8. Draining state: `/healthz` stays 200, `/readyz` flips 503 draining, new WS upgrade gets 503 Retry-After: 1!
    relay.begin_drain();
    let (status, _, body) =
        raw_http(ws_addr, "GET /healthz HTTP/1.1\r\nHost: localhost\r\n\r\n").await;
    assert_eq!(status, 200);
    assert_eq!(body, r#"{"status":"ok"}"#);
    let (status, _, body) =
        raw_http(ws_addr, "GET /readyz HTTP/1.1\r\nHost: localhost\r\n\r\n").await;
    assert_eq!(status, 503);
    assert_eq!(body, r#"{"status":"draining"}"#);
    let (status, head, body) = raw_http(
        ws_addr,
        "GET / HTTP/1.1\r\nHost: localhost\r\nConnection: Upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n",
    )
    .await;
    assert_eq!(status, 503);
    assert!(head.contains("Retry-After: 1"));
    assert_eq!(body, r#"{"status":"draining"}"#);

    drop(ws1);
    drop(ws2);
    let _ = ops_stop.send(true);
    ws_task.abort();
}

#[tokio::test]
async fn item_14f_room_lease_contention_handoff_write_fencing_and_renewal_self_fencing() {
    let provider = MemoryProvider::default();
    let doc = doc_id(42);
    let scope = scope_id(42);

    // Instance 1 holds lease (gen 1, ttl 1s, long renew interval so we can later test expiry & write fencing).
    let relay1 = MultiRoomWebSocketRelay::new(
        provider.clone(),
        MultiRoomRelayConfig::default()
            .with_room_leases(true)
            .with_room_lease_ttl_secs(1)
            .with_room_lease_owner_id(RoomLeaseOwnerId::from_bytes([0x11; 16]))
            .with_room_lease_renew_interval(Duration::from_secs(60))
            .with_room_lease_acquire_retry_budget(Duration::from_millis(120)),
    );
    // Instance 2 uses same shared provider with distinct owner ID.
    let relay2 = MultiRoomWebSocketRelay::new(
        provider.clone(),
        MultiRoomRelayConfig::default()
            .with_room_leases(true)
            .with_room_lease_ttl_secs(15)
            .with_room_lease_owner_id(RoomLeaseOwnerId::from_bytes([0x22; 16]))
            .with_room_lease_renew_interval(Duration::from_secs(5))
            .with_room_lease_acquire_retry_budget(Duration::from_millis(150)),
    );

    let l1 = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url1 = format!("ws://{}", l1.local_addr().unwrap());
    let r1 = relay1.clone();
    let t1 = tokio::spawn(async move {
        while let Ok((s, _)) = l1.accept().await {
            let r = r1.clone();
            tokio::spawn(async move {
                let _ = r.accept_socket(s).await;
            });
        }
    });

    let l2 = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url2 = format!("ws://{}", l2.local_addr().unwrap());
    let r2 = relay2.clone();
    let t2 = tokio::spawn(async move {
        while let Ok((s, _)) = l2.accept().await {
            let r = r2.clone();
            tokio::spawn(async move {
                let _ = r.accept_socket(s).await;
            });
        }
    });

    // 1. Connect client to relay1 -> acquires lease gen 1.
    let (mut ws1, _) = connect_async(&url1).await.unwrap();
    write_frame(
        &mut ws1,
        &WireFrame::client_hello(
            actor_id(1),
            doc,
            scope,
            DEFAULT_MAX_FRAME_BYTES as u64,
            official_registry(),
        ),
    )
    .await;
    assert_eq!(
        read_frame(&mut ws1).await.frame_type,
        FrameType::ServerHello
    );
    let lease1 = relay1.room_lease_for(doc, scope).expect("lease acquired");
    assert_eq!(lease1.fencing_generation, 1);

    // 2. While relay1 holds active lease, relay2 rejects with transient BlockingCapacityExhausted.
    {
        let (mut ws2_fail, _) = connect_async(&url2).await.unwrap();
        write_frame(
            &mut ws2_fail,
            &WireFrame::client_hello(
                actor_id(2),
                doc,
                scope,
                DEFAULT_MAX_FRAME_BYTES as u64,
                official_registry(),
            ),
        )
        .await;
        let nack_frame = read_frame(&mut ws2_fail).await;
        let FramePayload::Nack(nack) = nack_frame.payload else {
            panic!("expected Nack on LeaseHeld, got {nack_frame:?}");
        };
        assert_eq!(nack.code, "BlockingCapacityExhausted");
        assert_eq!(read_frame(&mut ws2_fail).await.frame_type, FrameType::Close);
    }

    // 3. Wait for relay1's 1s lease to expire (renewal is paused at 60s), then relay2 takes over gen 2!
    tokio::time::sleep(Duration::from_millis(1150)).await;
    let (mut ws2, _) = connect_async(&url2).await.unwrap();
    write_frame(
        &mut ws2,
        &WireFrame::client_hello(
            actor_id(2),
            doc,
            scope,
            DEFAULT_MAX_FRAME_BYTES as u64,
            official_registry(),
        ),
    )
    .await;
    assert_eq!(
        read_frame(&mut ws2).await.frame_type,
        FrameType::ServerHello
    );
    let lease2 = relay2.room_lease_for(doc, scope).expect("takeover lease");
    assert_eq!(lease2.fencing_generation, 2);

    // 4. Stale relay1 attempts a ChangeBatch write -> DB/provider fences with LeaseLost!
    //    Relay1 must emit Nack("ProviderUnavailable") + Close + WS 1001 and evict the room!
    let mut rt = DocumentRuntime::new(doc, scope, actor_id(1));
    let (_, change_bytes) = seed_text_change(&mut rt, "stale");
    write_frame(
        &mut ws1,
        &WireFrame::change_batch(actor_id(1), doc, scope, 7, vec![change_bytes]),
    )
    .await;
    let nack_f = read_frame(&mut ws1).await;
    let FramePayload::Nack(nack) = nack_f.payload else {
        panic!("expected ProviderUnavailable Nack on LeaseLost, got {nack_f:?}");
    };
    assert_eq!(nack.code, "ProviderUnavailable");
    assert_eq!(read_frame(&mut ws1).await.frame_type, FrameType::Close);
    let close_msg = tokio::time::timeout(Duration::from_secs(2), ws1.next())
        .await
        .unwrap();
    assert!(matches!(
        close_msg,
        Some(Ok(Message::Close(Some(cf)))) if cf.code == CloseCode::Away
    ));
    assert_eq!(relay1.loaded_room_count().await, 0);

    // 5. Renewal-loss self-fencing: relay3 with fast 80ms renewal loses its lease externally
    //    and immediately evicts room + sends Close + WS 1001 to connected client.
    let doc3 = doc_id(43);
    let scope3 = scope_id(43);
    let relay3 = MultiRoomWebSocketRelay::new(
        provider.clone(),
        MultiRoomRelayConfig::default()
            .with_room_leases(true)
            .with_room_lease_ttl_secs(10)
            .with_room_lease_owner_id(RoomLeaseOwnerId::from_bytes([0x33; 16]))
            .with_room_lease_renew_interval(Duration::from_millis(80)),
    );
    let l3 = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url3 = format!("ws://{}", l3.local_addr().unwrap());
    let r3 = relay3.clone();
    let t3 = tokio::spawn(async move {
        while let Ok((s, _)) = l3.accept().await {
            let r = r3.clone();
            tokio::spawn(async move {
                let _ = r.accept_socket(s).await;
            });
        }
    });
    let (mut ws3, _) = connect_async(&url3).await.unwrap();
    write_frame(
        &mut ws3,
        &WireFrame::client_hello(
            actor_id(3),
            doc3,
            scope3,
            DEFAULT_MAX_FRAME_BYTES as u64,
            official_registry(),
        ),
    )
    .await;
    assert_eq!(
        read_frame(&mut ws3).await.frame_type,
        FrameType::ServerHello
    );
    let lease3 = relay3.room_lease_for(doc3, scope3).unwrap();
    // Externally release + take over with another owner so renewal misses `RETURNING`!
    provider
        .release_room_lease(doc3, scope3, lease3.owner_id, lease3.fencing_generation)
        .unwrap();
    let _stolen = provider
        .acquire_room_lease(doc3, scope3, RoomLeaseOwnerId::from_bytes([0x44; 16]), 10)
        .unwrap();

    // Background renewal loop must self-fence within ~200ms!
    let close_wire = read_frame(&mut ws3).await;
    assert_eq!(close_wire.frame_type, FrameType::Close);
    let close_ws = tokio::time::timeout(Duration::from_secs(2), ws3.next())
        .await
        .unwrap();
    assert!(matches!(
        close_ws,
        Some(Ok(Message::Close(Some(cf)))) if cf.code == CloseCode::Away
    ));
    assert_eq!(relay3.loaded_room_count().await, 0);

    // 6. Graceful shutdown releases relay2's lease so a new owner acquires gen 3 immediately!
    let shutdown_report = relay2.shutdown(Duration::from_secs(3), false).await;
    assert!(shutdown_report.clean);
    assert_eq!(shutdown_report.leases_released, 1);
    assert!(!provider.has_active_room_lease(doc, scope).unwrap());
    let lease3_after = provider
        .acquire_room_lease(doc, scope, RoomLeaseOwnerId::from_bytes([0x55; 16]), 10)
        .unwrap();
    assert_eq!(lease3_after.fencing_generation, 3);

    t1.abort();
    t2.abort();
    t3.abort();
}

#[tokio::test]
async fn item_14c_admin_http_purge_fail_closed_live_eviction_tombstone_and_successor_preserved() {
    let provider = MemoryProvider::default();
    let doc = doc_id(50);
    let pred_scope = scope_id(50);
    let succ_scope = scope_id(51);

    let config = MultiRoomRelayConfig {
        room_config: RelayRoomConfig {
            seal_policy: SealPolicy::Anytime,
            ..RelayRoomConfig::default()
        },
        ..MultiRoomRelayConfig::default()
    };
    let relay = MultiRoomWebSocketRelay::new(provider.clone(), config);

    let ws_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let ws_url = format!("ws://{}", ws_listener.local_addr().unwrap());
    let r_ws = relay.clone();
    let ws_task = tokio::spawn(async move {
        while let Ok((s, _)) = ws_listener.accept().await {
            let r = r_ws.clone();
            tokio::spawn(async move {
                let _ = r.accept_socket(s).await;
            });
        }
    });

    // Ops listener A: admin disabled (`admin_bearer_token = None`) -> MUST fail closed (403)!
    let ops_disabled_l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let ops_disabled_addr = ops_disabled_l.local_addr().unwrap();
    let (stop_disabled, _) = relay.spawn_ops_server(ops_disabled_l, OpsServerConfig::default());
    let purge_path = format!("/admin/v1/scopes/{}/{}", doc.to_hex(), pred_scope.to_hex());
    let (status, _, _) = raw_http(
        ops_disabled_addr,
        &format!("DELETE {purge_path} HTTP/1.1\r\nHost: localhost\r\n\r\n"),
    )
    .await;
    assert_eq!(status, 403);
    let _ = stop_disabled.send(true);

    // Ops listener B: admin enabled with Bearer token.
    let ops_l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let ops_addr = ops_l.local_addr().unwrap();
    let admin_tok = "super-secret-admin-token";
    let (stop_ops, _) = relay.spawn_ops_server(
        ops_l,
        OpsServerConfig {
            ops_bearer_token: None,
            admin_bearer_token: Some(admin_tok.to_owned()),
            ..OpsServerConfig::default()
        },
    );

    // Connect live client on `pred_scope`, write a change, and seal into `succ_scope`.
    let (mut ws, _) = connect_async(&ws_url).await.unwrap();
    write_frame(
        &mut ws,
        &WireFrame::client_hello(
            actor_id(50),
            doc,
            pred_scope,
            DEFAULT_MAX_FRAME_BYTES as u64,
            official_registry(),
        ),
    )
    .await;
    assert_eq!(read_frame(&mut ws).await.frame_type, FrameType::ServerHello);
    let mut rt = DocumentRuntime::new(doc, pred_scope, actor_id(50));
    let (_, c1) = seed_text_change(&mut rt, "hello");
    write_frame(
        &mut ws,
        &WireFrame::change_batch(actor_id(50), doc, pred_scope, 1, vec![c1]),
    )
    .await;
    assert_eq!(read_frame(&mut ws).await.frame_type, FrameType::Ack);
    write_frame(
        &mut ws,
        &WireFrame::seal_request(actor_id(50), doc, pred_scope, 2, doc, succ_scope),
    )
    .await;
    assert_eq!(
        read_frame(&mut ws).await.frame_type,
        FrameType::ScopeLineage
    );

    // Wrong token -> 401; wrong method WITHOUT valid token -> 401 BEFORE 405;
    // wrong method WITH valid token -> 405 Allow: DELETE; invalid hex -> 400; invalid mode -> 400.
    let (status, _, _) = raw_http(
        ops_addr,
        &format!("GET {purge_path} HTTP/1.1\r\nHost: localhost\r\n\r\n"),
    )
    .await;
    assert_eq!(
        status, 401,
        "unauthenticated non-DELETE on /admin/v1/scopes/... must return 401 before 405"
    );
    let (status, head, _) = raw_http(
        ops_addr,
        &format!(
            "GET {purge_path} HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {admin_tok}\r\n\r\n"
        ),
    )
    .await;
    assert_eq!(status, 405);
    assert!(head.contains("Allow: DELETE"));
    let (status, _, _) = raw_http(
        ops_addr,
        &format!(
            "DELETE {purge_path} HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer nope\r\n\r\n"
        ),
    )
    .await;
    assert_eq!(status, 401);
    let (status, _, _) = raw_http(
        ops_addr,
        &format!("DELETE /admin/v1/scopes/nothex/{} HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {admin_tok}\r\n\r\n", pred_scope.to_hex()),
    )
    .await;
    assert_eq!(status, 400);
    let (status, _, _) = raw_http(
        ops_addr,
        &format!("DELETE {purge_path}?mode=bogus HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {admin_tok}\r\n\r\n"),
    )
    .await;
    assert_eq!(status, 400);

    // Valid DELETE purges `pred_scope`, evicts live client with Nack("Forbidden") + Close + WS 1008!
    let (status, _, body) = raw_http(
        ops_addr,
        &format!("DELETE {purge_path} HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {admin_tok}\r\n\r\n"),
    )
    .await;
    assert_eq!(status, 200);
    let parsed: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert!(parsed["deleted_changes"].as_u64().unwrap() >= 1);
    assert_eq!(parsed["tombstoned"], true);
    assert_eq!(parsed["already_purged"], false);

    let nack_frame = read_frame(&mut ws).await;
    let FramePayload::Nack(nack) = nack_frame.payload else {
        panic!("expected terminal Forbidden Nack on live purge, got {nack_frame:?}");
    };
    assert_eq!(nack.code, "Forbidden");
    assert_eq!(nack.diagnostic, "scope has been purged");
    assert_eq!(read_frame(&mut ws).await.frame_type, FrameType::Close);
    let ws_close = tokio::time::timeout(Duration::from_secs(2), ws.next())
        .await
        .unwrap();
    assert!(matches!(
        ws_close,
        Some(Ok(Message::Close(Some(cf)))) if cf.code == CloseCode::Policy
    ));

    // Subsequent connect to tombstoned `pred_scope` is rejected with Forbidden!
    {
        let (mut ws_retry, _) = connect_async(&ws_url).await.unwrap();
        write_frame(
            &mut ws_retry,
            &WireFrame::client_hello(
                actor_id(55),
                doc,
                pred_scope,
                DEFAULT_MAX_FRAME_BYTES as u64,
                official_registry(),
            ),
        )
        .await;
        let retry_nack = read_frame(&mut ws_retry).await;
        let FramePayload::Nack(nack) = retry_nack.payload else {
            panic!("expected Forbidden Nack on tombstoned scope reconnect");
        };
        assert_eq!(nack.code, "Forbidden");
    }

    // Sealed successor `succ_scope` remains 100% untouched and accessible!
    {
        let (mut ws_succ, _) = connect_async(&ws_url).await.unwrap();
        write_frame(
            &mut ws_succ,
            &WireFrame::client_hello(
                actor_id(56),
                doc,
                succ_scope,
                DEFAULT_MAX_FRAME_BYTES as u64,
                official_registry(),
            ),
        )
        .await;
        assert_eq!(
            read_frame(&mut ws_succ).await.frame_type,
            FrameType::ServerHello
        );
    }

    let _ = stop_ops.send(true);
    ws_task.abort();
}

#[tokio::test]
async fn item_14e_post_prune_catch_up_falls_back_to_snapshot_plus_tail_and_converges() {
    let provider = MemoryProvider::default();
    let doc = doc_id(60);
    let scope = scope_id(60);

    // Write 5 changes, persist snapshot at cursor 5, prune through cursor 4, then write change 6.
    let mut author_rt = DocumentRuntime::new(doc, scope, actor_id(60));
    let (text, c1) = seed_text_change(&mut author_rt, "w1-");
    {
        let mut room = RelayRoom::recover(
            provider.clone(),
            doc,
            scope,
            actor_id(0xfe),
            RelayRoomConfig {
                snapshot_every_changes: 0,
                ..RelayRoomConfig::default()
            },
        )
        .unwrap();
        room.submit_changes(&[c1]).unwrap();
        for i in 2..=5 {
            let bytes = make_text_insert_change(&mut author_rt, text, &format!("w{i}-"));
            room.submit_changes(&[bytes]).unwrap();
        }
        let outcome = room.persist_snapshot();
        assert!(matches!(
            outcome,
            collab_relay::SnapshotWriteOutcome::Persisted { generation: 1 }
        ));
    }

    let prune_report = collab_relay::prune_scope_changes(
        &provider,
        doc,
        scope,
        PruneChangesPolicy::SnapshotAge {
            min_age_secs: 0,
            retain_tail: 1,
        },
        100,
    )
    .unwrap();
    assert_eq!(prune_report.pruned_rows, 4);
    assert_eq!(prune_report.pruned_through_cursor, 4);
    assert!(matches!(
        provider.load_after_cursor(doc, scope, Some(0), 10),
        Err(ProviderError::CursorPruned {
            requested_cursor: 0,
            pruned_through_cursor: 4
        })
    ));

    // Recover room after pruning and append a 6th post-snapshot tail change.
    let mut room = RelayRoom::recover(
        provider.clone(),
        doc,
        scope,
        actor_id(0xfe),
        RelayRoomConfig::default(),
    )
    .unwrap();
    let c6 = make_text_insert_change(&mut author_rt, text, "tail6");
    room.submit_changes(&[c6]).unwrap();
    let expected_hash = room.state_hash().unwrap();

    // Serve over WebSocketRelay and connect a lagging embedded client at cursor 0.
    let relay = WebSocketRelay::new(room);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let ws_url = format!("ws://{}", listener.local_addr().unwrap());
    let relay_srv = relay.clone();
    let srv = tokio::spawn(async move {
        let (stream, _) = listener.accept().await.unwrap();
        let _ = relay_srv.accept_socket(stream).await;
    });

    let (mut ws, _) = connect_async(&ws_url).await.unwrap();
    write_frame(
        &mut ws,
        &WireFrame::client_hello(
            actor_id(61),
            doc,
            scope,
            DEFAULT_MAX_FRAME_BYTES as u64,
            official_registry(),
        ),
    )
    .await;
    assert_eq!(read_frame(&mut ws).await.frame_type, FrameType::ServerHello);

    write_frame(
        &mut ws,
        &WireFrame::version_summary(
            actor_id(61),
            doc,
            scope,
            1,
            CatchUpMode::Auto,
            Vec::new(),
            Vec::new(),
        ),
    )
    .await;

    // Must cleanly receive SnapshotStart -> SnapshotChunk(s) -> final CatchUpBatch (NOT Nack/error)!
    let start_frame = read_frame(&mut ws).await;
    let FramePayload::SnapshotStart(start) = start_frame.payload else {
        panic!("expected SnapshotStart after pruned delta, got {start_frame:?}");
    };
    let mut snap_bytes = Vec::with_capacity(start.total_bytes as usize);
    let mut tail_changes = Vec::new();
    let final_hash = loop {
        let f = read_frame(&mut ws).await;
        match f.payload {
            FramePayload::SnapshotChunk(chunk) => {
                snap_bytes.extend_from_slice(&chunk.data);
            }
            FramePayload::CatchUpBatch(batch) => {
                tail_changes.extend(batch.changes);
                if batch.done {
                    break batch.state_hash;
                }
            }
            other => panic!("unexpected frame during post-prune catch-up: {other:?}"),
        }
    };
    assert_eq!(snap_bytes.len() as u64, start.total_bytes);
    assert_eq!(final_hash, expected_hash);

    // Hydrate a fresh DocumentRuntime from the transferred snapshot + tail and prove bit-for-bit convergence!
    let snap = collab_snapshot::Snapshot::decode_canonical(&snap_bytes).unwrap();
    let mut client_rt = DocumentRuntime::from_snapshot(snap, actor_id(61)).unwrap();
    for raw in &tail_changes {
        client_rt.apply_change(raw).unwrap();
    }
    assert_eq!(client_rt.state_hash().unwrap(), expected_hash);
    assert_eq!(
        client_rt.text_view(text).unwrap().visible,
        "w1-w2-w3-w4-w5-tail6"
    );

    drop(ws);
    let _ = srv.await;
}

#[test]
fn binary_subcommand_print_postgres_schema_validates_and_emits_9_qualified_tables() {
    let bin_owned = std::env::var("ARCA9_RELAY_BIN")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| env!("CARGO_BIN_EXE_arca9-relay").to_owned());
    let bin = bin_owned.as_str();
    let out = Command::new(bin)
        .args(["print-postgres-schema", "--postgres-schema", "arca9"])
        .env_remove("ARCANINE_DATABASE_URL")
        .env_remove("ARCA9_POSTGRES_SCHEMA")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let sql = String::from_utf8(out.stdout).unwrap();
    for table in [
        "\"arca9\".\"arca_changes\"",
        "\"arca9\".\"arca_snapshots\"",
        "\"arca9\".\"arca_latest_snapshots\"",
        "\"arca9\".\"arca_scope_predecessors\"",
        "\"arca9\".\"arca_sealed_scopes\"",
        "\"arca9\".\"arca_purged_scopes\"",
        "\"arca9\".\"arca_scope_compaction\"",
        "\"arca9\".\"arca_room_leases\"",
        "\"arca9\".\"arca_checkpoints\"",
        "\"arca9\".\"arca_provider_meta\"",
        "\"arca9\".\"arca_feed_events\"",
        "\"arca9\".\"arca_client_operations\"",
    ] {
        assert!(sql.contains(table), "missing qualified table {table}");
    }
    assert!(
        !sql.to_uppercase().contains("CREATE SCHEMA"),
        "DDL must never emit CREATE SCHEMA"
    );
    assert!(
        !sql.to_lowercase().contains("search_path"),
        "DDL must never touch search_path"
    );

    // Env fallback `ARCA9_POSTGRES_SCHEMA` works and CLI flag takes precedence.
    let env_out = Command::new(bin)
        .args(["print-postgres-schema"])
        .env("ARCA9_POSTGRES_SCHEMA", "arca9_env")
        .env_remove("ARCANINE_DATABASE_URL")
        .output()
        .unwrap();
    assert!(env_out.status.success());
    let env_sql = String::from_utf8(env_out.stdout).unwrap();
    assert!(env_sql.contains("\"arca9_env\".\"arca_changes\""));

    // Invalid schema name fails closed with exit code 2.
    let bad = Command::new(bin)
        .args(["print-postgres-schema", "--postgres-schema", "pg_catalog"])
        .output()
        .unwrap();
    assert_eq!(bad.status.code(), Some(2));

    // Missing `--ops-bearer-token-env` and `--admin-token-env` fail closed with exit code 2.
    let bad_ops = Command::new(bin)
        .args([
            "--ops-bind",
            "127.0.0.1:0",
            "--ops-bearer-token-env",
            "ARCA9_MISSING_OPS_TOKEN_FOR_TEST",
        ])
        .env_remove("ARCA9_MISSING_OPS_TOKEN_FOR_TEST")
        .output()
        .unwrap();
    assert_eq!(bad_ops.status.code(), Some(2));

    let bad_admin = Command::new(bin)
        .args([
            "--ops-bind",
            "127.0.0.1:0",
            "--admin-token-env",
            "ARCA9_MISSING_ADMIN_TOKEN_FOR_TEST",
        ])
        .env_remove("ARCA9_MISSING_ADMIN_TOKEN_FOR_TEST")
        .output()
        .unwrap();
    assert_eq!(bad_admin.status.code(), Some(2));
}

#[tokio::test]
async fn binary_healthcheck_sigterm_graceful_drain_and_offline_purge_and_prune_clis() {
    let bin_owned = std::env::var("ARCA9_RELAY_BIN")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| env!("CARGO_BIN_EXE_arca9-relay").to_owned());
    let bin = bin_owned.as_str();
    let data_dir = temp_dir("binary-e2e");
    let doc = doc_id(77);
    let scope = scope_id(77);

    // 1. Spawn real `arca9-relay` with filesystem provider, ops-bind, and shutdown snapshot flush.
    let mut child = Command::new(bin)
        .args([
            "--bind",
            "127.0.0.1:0",
            "--ops-bind",
            "127.0.0.1:0",
            "--multi-room",
            "--provider",
            "filesystem",
            "--data-dir",
            data_dir.to_str().unwrap(),
            "--snapshot-every",
            "0",
            "--shutdown-timeout-secs",
            "5",
            "--shutdown-flush-snapshots",
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();

    let stdout = child.stdout.take().unwrap();
    let mut reader = BufReader::new(stdout);
    let mut ws_url = String::new();
    let mut ops_url = String::new();
    for _ in 0..4 {
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("ARCA9_OPS_LISTENING ") {
            ops_url = rest.to_owned();
        } else if let Some(rest) = trimmed.strip_prefix("ARCANINE_RELAY_LISTENING ") {
            ws_url = rest.split_whitespace().next().unwrap().to_owned();
            break;
        }
    }
    assert!(ws_url.starts_with("ws://127.0.0.1:"));
    assert!(ops_url.starts_with("http://127.0.0.1:"));
    let http_base = ws_url.replacen("ws://", "http://", 1);

    // 2. Built-in `arca9-relay healthcheck` returns exit 0 on live `/readyz` and non-zero on 404.
    let hc_ok = Command::new(bin)
        .args(["healthcheck", "--url", &format!("{http_base}/readyz")])
        .output()
        .unwrap();
    assert!(
        hc_ok.status.success(),
        "healthcheck failed: {}",
        String::from_utf8_lossy(&hc_ok.stderr)
    );
    let hc_404 = Command::new(bin)
        .args(["healthcheck", "--url", &format!("{http_base}/metrics")])
        .output()
        .unwrap();
    assert!(!hc_404.status.success());

    // 3. Connect live WS client and write 4 durable changes (no cadence snapshot yet).
    let (mut ws, _) = connect_async(&ws_url).await.unwrap();
    write_frame(
        &mut ws,
        &WireFrame::client_hello(
            actor_id(77),
            doc,
            scope,
            DEFAULT_MAX_FRAME_BYTES as u64,
            official_registry(),
        ),
    )
    .await;
    assert_eq!(read_frame(&mut ws).await.frame_type, FrameType::ServerHello);
    let mut rt = DocumentRuntime::new(doc, scope, actor_id(77));
    let (text, first_bytes) = seed_text_change(&mut rt, "c1-");
    write_frame(
        &mut ws,
        &WireFrame::change_batch(actor_id(77), doc, scope, 1, vec![first_bytes]),
    )
    .await;
    assert_eq!(read_frame(&mut ws).await.frame_type, FrameType::Ack);
    for i in 2..=4 {
        let bytes = make_text_insert_change(&mut rt, text, &format!("c{i}-"));
        write_frame(
            &mut ws,
            &WireFrame::change_batch(actor_id(77), doc, scope, i, vec![bytes]),
        )
        .await;
        assert_eq!(read_frame(&mut ws).await.frame_type, FrameType::Ack);
    }

    // 4. Send SIGTERM to `arca9-relay` -> client receives Close + WS 1001, process exits 0 cleanly!
    #[cfg(unix)]
    {
        let pid = child.id().to_string();
        let kill_status = Command::new("kill").args(["-TERM", &pid]).status().unwrap();
        assert!(kill_status.success());
    }
    let close_wire = read_frame(&mut ws).await;
    assert_eq!(close_wire.frame_type, FrameType::Close);
    let close_ws = tokio::time::timeout(Duration::from_secs(3), ws.next())
        .await
        .unwrap();
    assert!(matches!(
        close_ws,
        Some(Ok(Message::Close(Some(cf)))) if cf.code == CloseCode::Away
    ));
    drop(ws);

    let exit_status = tokio::task::spawn_blocking(move || child.wait())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        exit_status.code(),
        Some(0),
        "graceful SIGTERM drain must exit 0"
    );

    // Healthcheck against stopped relay returns non-zero.
    let hc_stopped = Command::new(bin)
        .args([
            "healthcheck",
            "--url",
            &format!("{http_base}/readyz"),
            "--timeout-secs",
            "1",
        ])
        .output()
        .unwrap();
    assert!(!hc_stopped.status.success());

    // 5. Verify `--shutdown-flush-snapshots` persisted snapshot and released FS lock!
    {
        let fs = FileSystemProvider::open(&data_dir).unwrap();
        let snap = fs
            .read_latest_snapshot(doc, scope)
            .unwrap()
            .expect("shutdown snapshot flush must persist covering snapshot");
        assert_eq!(snap.ingest_cursor, 4);
    }

    // 6. Offline CLI `arca9-relay prune-changes` prunes changes <= cursor 3 (retain_tail=1).
    let prune_out = Command::new(bin)
        .args([
            "prune-changes",
            "--provider",
            "filesystem",
            "--data-dir",
            data_dir.to_str().unwrap(),
            "--document-id",
            &doc.to_hex(),
            "--scope-id",
            &scope.to_hex(),
            "--min-age-secs",
            "0",
            "--retain-tail",
            "1",
            "--chunk-size",
            "10",
        ])
        .output()
        .unwrap();
    assert!(
        prune_out.status.success(),
        "prune-changes failed: {}",
        String::from_utf8_lossy(&prune_out.stderr)
    );
    let prune_json: serde_json::Value = serde_json::from_slice(&prune_out.stdout).unwrap();
    assert_eq!(prune_json["pruned_rows"], 3);
    assert_eq!(prune_json["pruned_through_cursor"], 3);
    assert_eq!(prune_json["remaining_rows"], 1);

    // 7. Offline CLI `arca9-relay purge-scope` refuses while an active room lease exists unless `--force` is passed!
    {
        let fs = FileSystemProvider::open(&data_dir).unwrap();
        fs.acquire_room_lease(doc, scope, RoomLeaseOwnerId::from_bytes([0xaa; 16]), 30)
            .unwrap();
    }
    let purge_refused = Command::new(bin)
        .args([
            "purge-scope",
            "--provider",
            "filesystem",
            "--data-dir",
            data_dir.to_str().unwrap(),
            "--document-id",
            &doc.to_hex(),
            "--scope-id",
            &scope.to_hex(),
        ])
        .output()
        .unwrap();
    assert!(
        !purge_refused.status.success(),
        "purge-scope without --force must refuse when active lease exists"
    );
    assert!(String::from_utf8_lossy(&purge_refused.stderr).contains("active room ownership lease"));

    let purge_forced = Command::new(bin)
        .args([
            "purge-scope",
            "--provider",
            "filesystem",
            "--data-dir",
            data_dir.to_str().unwrap(),
            "--document-id",
            &doc.to_hex(),
            "--scope-id",
            &scope.to_hex(),
            "--mode",
            "tombstone",
            "--force",
        ])
        .output()
        .unwrap();
    assert!(
        purge_forced.status.success(),
        "purge-scope --force failed: {}",
        String::from_utf8_lossy(&purge_forced.stderr)
    );
    let purge_json: serde_json::Value = serde_json::from_slice(&purge_forced.stdout).unwrap();
    assert_eq!(purge_json["tombstoned"], true);
    assert_eq!(purge_json["already_purged"], false);
    {
        let fs = FileSystemProvider::open(&data_dir).unwrap();
        assert!(fs.is_scope_purged(doc, scope).unwrap());
    }

    let _ = std::fs::remove_dir_all(&data_dir);
}

#[tokio::test]
async fn item_14e_and_14b_live_post_snapshot_prune_hook_and_shutdown_awaits_background_tasks() {
    let provider = MemoryProvider::default();
    let doc = doc_id(88);
    let scope = scope_id(88);

    let config = MultiRoomRelayConfig {
        room_config: RelayRoomConfig {
            snapshot_every_changes: 3,
            ..RelayRoomConfig::default()
        },
        ..MultiRoomRelayConfig::default()
    }
    .with_prune_changes_policy(PruneChangesPolicy::SnapshotAge {
        min_age_secs: 0,
        retain_tail: 1,
    });
    let relay = MultiRoomWebSocketRelay::new(provider.clone(), config);

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let ws_url = format!("ws://{}", listener.local_addr().unwrap());
    let relay_srv = relay.clone();
    let srv = tokio::spawn(async move {
        while let Ok((s, _)) = listener.accept().await {
            let r = relay_srv.clone();
            tokio::spawn(async move {
                let _ = r.accept_socket(s).await;
            });
        }
    });

    let (mut ws, _) = connect_async(&ws_url).await.unwrap();
    write_frame(
        &mut ws,
        &WireFrame::client_hello(
            actor_id(88),
            doc,
            scope,
            DEFAULT_MAX_FRAME_BYTES as u64,
            official_registry(),
        ),
    )
    .await;
    assert_eq!(read_frame(&mut ws).await.frame_type, FrameType::ServerHello);

    let mut rt = DocumentRuntime::new(doc, scope, actor_id(88));
    let (text, first_bytes) = seed_text_change(&mut rt, "p1-");
    write_frame(
        &mut ws,
        &WireFrame::change_batch(actor_id(88), doc, scope, 1, vec![first_bytes]),
    )
    .await;
    assert_eq!(read_frame(&mut ws).await.frame_type, FrameType::Ack);
    for i in 2..=3 {
        let bytes = make_text_insert_change(&mut rt, text, &format!("p{i}-"));
        write_frame(
            &mut ws,
            &WireFrame::change_batch(actor_id(88), doc, scope, i, vec![bytes]),
        )
        .await;
        assert_eq!(read_frame(&mut ws).await.frame_type, FrameType::Ack);
    }

    // Call shutdown immediately — Step 5 MUST await the tracked background snapshot + prune task!
    let drain_fut = relay.shutdown(Duration::from_secs(5), false);
    let client_close_fut = async {
        let close_wire = read_frame(&mut ws).await;
        assert_eq!(close_wire.frame_type, FrameType::Close);
        let ws_close = tokio::time::timeout(Duration::from_secs(2), ws.next())
            .await
            .unwrap();
        assert!(matches!(
            ws_close,
            Some(Ok(Message::Close(Some(cf)))) if cf.code == CloseCode::Away
        ));
        drop(ws);
    };
    let (report, ()) = tokio::join!(drain_fut, client_close_fut);
    assert!(report.clean, "graceful drain must finish cleanly");

    // Background snapshot + post-snapshot prune hook MUST have completed before shutdown returned!
    let snap = provider
        .read_latest_snapshot(doc, scope)
        .unwrap()
        .expect("cadence snapshot must be durable");
    assert_eq!(snap.ingest_cursor, 3);
    let compaction = provider.compaction_state(doc, scope).unwrap();
    assert_eq!(
        compaction.pruned_through_cursor, 2,
        "post-snapshot prune hook must prune cursors <= high_water - retain_tail (3 - 1 = 2)"
    );
    assert!(matches!(
        provider.load_after_cursor(doc, scope, Some(0), 10),
        Err(ProviderError::CursorPruned {
            requested_cursor: 0,
            pruned_through_cursor: 2
        })
    ));

    srv.abort();
}

#[tokio::test]
async fn item_14f_rolling_deploy_lease_handoff_absorbs_drain_release_within_retry_budget() {
    let provider = MemoryProvider::default();
    let doc = doc_id(91);
    let scope = scope_id(91);

    let relay1 = MultiRoomWebSocketRelay::new(
        provider.clone(),
        MultiRoomRelayConfig::default()
            .with_room_leases(true)
            .with_room_lease_ttl_secs(15)
            .with_room_lease_owner_id(RoomLeaseOwnerId::from_bytes([0x91; 16])),
    );
    let relay2 = MultiRoomWebSocketRelay::new(
        provider.clone(),
        MultiRoomRelayConfig::default()
            .with_room_leases(true)
            .with_room_lease_ttl_secs(15)
            .with_room_lease_owner_id(RoomLeaseOwnerId::from_bytes([0x92; 16]))
            .with_room_lease_acquire_retry_budget(Duration::from_secs(2)),
    );

    let l1 = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url1 = format!("ws://{}", l1.local_addr().unwrap());
    let r1 = relay1.clone();
    let t1 = tokio::spawn(async move {
        while let Ok((s, _)) = l1.accept().await {
            let r = r1.clone();
            tokio::spawn(async move {
                let _ = r.accept_socket(s).await;
            });
        }
    });

    let l2 = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url2 = format!("ws://{}", l2.local_addr().unwrap());
    let r2 = relay2.clone();
    let t2 = tokio::spawn(async move {
        while let Ok((s, _)) = l2.accept().await {
            let r = r2.clone();
            tokio::spawn(async move {
                let _ = r.accept_socket(s).await;
            });
        }
    });

    // Instance 1 loads room (gen 1) and client disconnects leaving idle room holding lease.
    {
        let (mut ws1, _) = connect_async(&url1).await.unwrap();
        write_frame(
            &mut ws1,
            &WireFrame::client_hello(
                actor_id(91),
                doc,
                scope,
                DEFAULT_MAX_FRAME_BYTES as u64,
                official_registry(),
            ),
        )
        .await;
        assert_eq!(
            read_frame(&mut ws1).await.frame_type,
            FrameType::ServerHello
        );
        let _ = ws1.close(None).await;
    }
    assert_eq!(
        relay1
            .room_lease_for(doc, scope)
            .unwrap()
            .fencing_generation,
        1
    );

    // Start connecting to instance 2 while instance 1 still holds lease, then drain instance 1 150ms later!
    let drain_r1 = relay1.clone();
    let drain_task = tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(150)).await;
        drain_r1.shutdown(Duration::from_secs(3), false).await
    });

    let (mut ws2, _) = connect_async(&url2).await.unwrap();
    write_frame(
        &mut ws2,
        &WireFrame::client_hello(
            actor_id(92),
            doc,
            scope,
            DEFAULT_MAX_FRAME_BYTES as u64,
            official_registry(),
        ),
    )
    .await;
    // Instance 2's LeaseHeld backoff retry absorbs instance 1's drain release and hands over seamlessly!
    assert_eq!(
        read_frame(&mut ws2).await.frame_type,
        FrameType::ServerHello
    );
    assert_eq!(
        relay2
            .room_lease_for(doc, scope)
            .unwrap()
            .fencing_generation,
        2
    );

    let r1_report = drain_task.await.unwrap();
    assert!(r1_report.clean);
    assert_eq!(r1_report.idle_rooms_evicted, 1);
    assert_eq!(
        r1_report.leases_released, 1,
        "ShutdownReport.leases_released must include leases released in Step 2 evict_idle_rooms"
    );
    drop(ws2);
    t1.abort();
    t2.abort();
}

#[derive(Clone)]
struct GatedAppendProvider {
    inner: MemoryProvider,
    gate: Arc<(std::sync::Mutex<(bool, bool)>, std::sync::Condvar)>,
}

impl GatedAppendProvider {
    fn new() -> Self {
        Self {
            inner: MemoryProvider::default(),
            gate: Arc::new((
                std::sync::Mutex::new((false, false)),
                std::sync::Condvar::new(),
            )),
        }
    }
}

impl DurableDocumentStore for GatedAppendProvider {
    fn append_batch(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        changes: &[Vec<u8>],
    ) -> ProviderResult<collab_provider::AppendReceipt> {
        self.inner.append_batch(document_id, scope_id, changes)
    }

    fn append_validated_batch(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        changes: &[Arc<collab_history::ChangeRecord>],
    ) -> ProviderResult<collab_provider::AppendReceipt> {
        {
            let (lock, cvar) = &*self.gate;
            let mut state = lock.lock().unwrap();
            state.0 = true;
            cvar.notify_all();
            while !state.1 {
                state = cvar.wait(state).unwrap();
            }
        }
        self.inner
            .append_validated_batch(document_id, scope_id, changes)
    }

    fn load_actor_range(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        actor_id: ActorId,
        start_sequence: u64,
        end_sequence: u64,
    ) -> ProviderResult<collab_provider::ChangePage> {
        self.inner.load_actor_range(
            document_id,
            scope_id,
            actor_id,
            start_sequence,
            end_sequence,
        )
    }

    fn load_by_ids(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        change_ids: &[collab_types::ChangeId],
    ) -> ProviderResult<Vec<collab_provider::StoredChange>> {
        self.inner.load_by_ids(document_id, scope_id, change_ids)
    }

    fn load_after_cursor(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        cursor: Option<u64>,
        limit: usize,
    ) -> ProviderResult<collab_provider::ChangePage> {
        self.inner
            .load_after_cursor(document_id, scope_id, cursor, limit)
    }

    fn latest_ingest_cursor(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
    ) -> ProviderResult<Option<u64>> {
        self.inner.latest_ingest_cursor(document_id, scope_id)
    }

    fn read_latest_snapshot(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
    ) -> ProviderResult<Option<collab_provider::SnapshotRecord>> {
        self.inner.read_latest_snapshot(document_id, scope_id)
    }

    fn compare_and_swap_snapshot(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        expected_generation: u64,
        snapshot: collab_provider::SnapshotRecord,
    ) -> ProviderResult<bool> {
        self.inner
            .compare_and_swap_snapshot(document_id, scope_id, expected_generation, snapshot)
    }

    fn read_scope_lineage(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
    ) -> ProviderResult<collab_provider::ScopeLineage> {
        self.inner.read_scope_lineage(document_id, scope_id)
    }

    fn record_scope_predecessor(
        &self,
        record: collab_provider::ScopePredecessorRecord,
    ) -> ProviderResult<()> {
        self.inner.record_scope_predecessor(record)
    }

    fn seal_scope(&self, record: collab_provider::ScopeSealRecord) -> ProviderResult<()> {
        self.inner.seal_scope(record)
    }

    fn list_scopes(&self, document_id: DocumentId) -> ProviderResult<Vec<ScopeId>> {
        self.inner.list_scopes(document_id)
    }

    fn health_check(&self) -> ProviderResult<ProviderHealth> {
        self.inner.health_check()
    }
}

#[tokio::test]
async fn item_14b_graceful_drain_finishes_in_flight_commit_and_delivers_ack_before_close_1001() {
    let provider = GatedAppendProvider::new();
    let doc = doc_id(95);
    let scope = scope_id(95);
    let relay = MultiRoomWebSocketRelay::new(provider.clone(), MultiRoomRelayConfig::default());

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let url = format!("ws://{addr}");
    let r_srv = relay.clone();
    let srv = tokio::spawn(async move {
        while let Ok((s, _)) = listener.accept().await {
            let r = r_srv.clone();
            tokio::spawn(async move {
                let _ = r.accept_socket(s).await;
            });
        }
    });

    let (mut ws, _) = connect_async(&url).await.unwrap();
    write_frame(
        &mut ws,
        &WireFrame::client_hello(
            actor_id(95),
            doc,
            scope,
            DEFAULT_MAX_FRAME_BYTES as u64,
            official_registry(),
        ),
    )
    .await;
    assert_eq!(read_frame(&mut ws).await.frame_type, FrameType::ServerHello);

    // Send a ChangeBatch that pauses inside `append_validated_batch`.
    let mut rt = DocumentRuntime::new(doc, scope, actor_id(95));
    let (_, change_bytes) = seed_text_change(&mut rt, "durable-before-drain");
    write_frame(
        &mut ws,
        &WireFrame::change_batch(actor_id(95), doc, scope, 42, vec![change_bytes]),
    )
    .await;

    // Wait until the commit_task is actually inside `append_validated_batch`.
    let gate = Arc::clone(&provider.gate);
    tokio::task::spawn_blocking(move || {
        let (lock, cvar) = &*gate;
        let mut state = lock.lock().unwrap();
        while !state.0 {
            state = cvar.wait(state).unwrap();
        }
    })
    .await
    .unwrap();

    // Start graceful shutdown while commit_task is in flight!
    let relay_drain = relay.clone();
    let shutdown_task =
        tokio::spawn(async move { relay_drain.shutdown(Duration::from_secs(5), false).await });

    // Give drain a tick to flip `draining = true`, verify `/healthz` == 200 and `/readyz` == 503 draining!
    tokio::time::sleep(Duration::from_millis(30)).await;
    let (h_status, _, h_body) =
        raw_http(addr, "GET /healthz HTTP/1.1\r\nHost: localhost\r\n\r\n").await;
    assert_eq!(h_status, 200);
    assert_eq!(h_body, r#"{"status":"ok"}"#);
    let (r_status, _, r_body) =
        raw_http(addr, "GET /readyz HTTP/1.1\r\nHost: localhost\r\n\r\n").await;
    assert_eq!(r_status, 503);
    assert_eq!(r_body, r#"{"status":"draining"}"#);

    // Release the provider append gate -> client MUST receive durable Ack FIRST, then Close, then WS 1001!
    {
        let (lock, cvar) = &*provider.gate;
        let mut state = lock.lock().unwrap();
        state.1 = true;
        cvar.notify_all();
    }

    let ack_frame = read_frame(&mut ws).await;
    assert_eq!(ack_frame.frame_type, FrameType::Ack);
    assert_eq!(ack_frame.request_id, Some(42));
    let close_frame = read_frame(&mut ws).await;
    assert_eq!(close_frame.frame_type, FrameType::Close);
    let ws_close = tokio::time::timeout(Duration::from_secs(2), ws.next())
        .await
        .unwrap();
    assert!(matches!(
        ws_close,
        Some(Ok(Message::Close(Some(cf)))) if cf.code == CloseCode::Away
    ));
    drop(ws);

    let report = shutdown_task.await.unwrap();
    assert!(
        report.clean,
        "shutdown must finish cleanly after in-flight Ack"
    );
    srv.abort();
}

#[derive(Clone)]
struct CountingLeaseProvider {
    inner: MemoryProvider,
    renew_calls: Arc<AtomicUsize>,
}

impl CountingLeaseProvider {
    fn new() -> Self {
        Self {
            inner: MemoryProvider::default(),
            renew_calls: Arc::new(AtomicUsize::new(0)),
        }
    }
}

impl DurableDocumentStore for CountingLeaseProvider {
    fn append_batch(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        changes: &[Vec<u8>],
    ) -> ProviderResult<collab_provider::AppendReceipt> {
        self.inner.append_batch(document_id, scope_id, changes)
    }

    fn append_validated_batch(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        changes: &[Arc<collab_history::ChangeRecord>],
    ) -> ProviderResult<collab_provider::AppendReceipt> {
        self.inner
            .append_validated_batch(document_id, scope_id, changes)
    }

    fn append_validated_batch_fenced(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        changes: &[Arc<collab_history::ChangeRecord>],
        lease: Option<&collab_provider::RoomLease>,
    ) -> ProviderResult<collab_provider::AppendReceipt> {
        self.inner
            .append_validated_batch_fenced(document_id, scope_id, changes, lease)
    }

    fn load_actor_range(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        actor_id: ActorId,
        start_sequence: u64,
        end_sequence: u64,
    ) -> ProviderResult<collab_provider::ChangePage> {
        self.inner.load_actor_range(
            document_id,
            scope_id,
            actor_id,
            start_sequence,
            end_sequence,
        )
    }

    fn load_by_ids(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        change_ids: &[collab_types::ChangeId],
    ) -> ProviderResult<Vec<collab_provider::StoredChange>> {
        self.inner.load_by_ids(document_id, scope_id, change_ids)
    }

    fn load_after_cursor(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        cursor: Option<u64>,
        limit: usize,
    ) -> ProviderResult<collab_provider::ChangePage> {
        self.inner
            .load_after_cursor(document_id, scope_id, cursor, limit)
    }

    fn latest_ingest_cursor(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
    ) -> ProviderResult<Option<u64>> {
        self.inner.latest_ingest_cursor(document_id, scope_id)
    }

    fn read_latest_snapshot(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
    ) -> ProviderResult<Option<collab_provider::SnapshotRecord>> {
        self.inner.read_latest_snapshot(document_id, scope_id)
    }

    fn compare_and_swap_snapshot(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        expected_generation: u64,
        snapshot: collab_provider::SnapshotRecord,
    ) -> ProviderResult<bool> {
        self.inner
            .compare_and_swap_snapshot(document_id, scope_id, expected_generation, snapshot)
    }

    fn compare_and_swap_snapshot_fenced(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        expected_generation: u64,
        snapshot: collab_provider::SnapshotRecord,
        lease: Option<&collab_provider::RoomLease>,
    ) -> ProviderResult<bool> {
        self.inner.compare_and_swap_snapshot_fenced(
            document_id,
            scope_id,
            expected_generation,
            snapshot,
            lease,
        )
    }

    fn read_scope_lineage(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
    ) -> ProviderResult<collab_provider::ScopeLineage> {
        self.inner.read_scope_lineage(document_id, scope_id)
    }

    fn record_scope_predecessor(
        &self,
        record: collab_provider::ScopePredecessorRecord,
    ) -> ProviderResult<()> {
        self.inner.record_scope_predecessor(record)
    }

    fn seal_scope(&self, record: collab_provider::ScopeSealRecord) -> ProviderResult<()> {
        self.inner.seal_scope(record)
    }

    fn list_scopes(&self, document_id: DocumentId) -> ProviderResult<Vec<ScopeId>> {
        self.inner.list_scopes(document_id)
    }

    fn health_check(&self) -> ProviderResult<ProviderHealth> {
        self.inner.health_check()
    }

    fn acquire_room_lease(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        owner_id: RoomLeaseOwnerId,
        ttl_secs: u64,
    ) -> ProviderResult<collab_provider::RoomLease> {
        self.inner
            .acquire_room_lease(document_id, scope_id, owner_id, ttl_secs)
    }

    fn renew_room_leases(
        &self,
        owner_id: RoomLeaseOwnerId,
        leases: &[(DocumentId, ScopeId, u64)],
        ttl_secs: u64,
    ) -> ProviderResult<Vec<(DocumentId, ScopeId)>> {
        self.renew_calls.fetch_add(1, Ordering::AcqRel);
        self.inner.renew_room_leases(owner_id, leases, ttl_secs)
    }

    fn release_room_lease(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
        owner_id: RoomLeaseOwnerId,
        fencing_generation: u64,
    ) -> ProviderResult<bool> {
        self.inner
            .release_room_lease(document_id, scope_id, owner_id, fencing_generation)
    }

    fn has_active_room_lease(
        &self,
        document_id: DocumentId,
        scope_id: ScopeId,
    ) -> ProviderResult<bool> {
        self.inner.has_active_room_lease(document_id, scope_id)
    }
}

#[tokio::test]
async fn single_room_lease_loss_rejects_new_joins_and_marks_readyz_503() {
    let provider = MemoryProvider::default();
    let doc = doc_id(101);
    let scope = scope_id(101);
    let owner1 = RoomLeaseOwnerId::from_bytes([0xa1; 16]);
    let owner2 = RoomLeaseOwnerId::from_bytes([0xa2; 16]);
    let lease1 = provider.acquire_room_lease(doc, scope, owner1, 10).unwrap();
    let room = RelayRoom::recover_with_lease(
        provider.clone(),
        doc,
        scope,
        actor_id(0xfe),
        RelayRoomConfig::default(),
        Some(lease1),
    )
    .unwrap();
    let relay = WebSocketRelay::new(room);
    relay.start_single_room_lease_renewal(Some(Duration::from_millis(40)));

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let ws_url = format!("ws://{addr}");
    let r_srv = relay.clone();
    let srv = tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let r = r_srv.clone();
            tokio::spawn(async move {
                let _ = r.accept_socket(stream).await;
            });
        }
    });

    // Healthy initially.
    let (status, _, body) = raw_http(addr, "GET /readyz HTTP/1.1\r\nHost: localhost\r\n\r\n").await;
    assert_eq!(status, 200);
    assert_eq!(body, r#"{"status":"ok"}"#);

    // Client 1 joins cleanly.
    let (mut ws1, _) = connect_async(&ws_url).await.unwrap();
    write_frame(
        &mut ws1,
        &WireFrame::client_hello(
            actor_id(1),
            doc,
            scope,
            DEFAULT_MAX_FRAME_BYTES as u64,
            official_registry(),
        ),
    )
    .await;
    assert_eq!(
        read_frame(&mut ws1).await.frame_type,
        FrameType::ServerHello
    );

    // Externally steal the lease -> single-room renewal detects loss and evicts Client 1.
    provider
        .release_room_lease(doc, scope, owner1, lease1.fencing_generation)
        .unwrap();
    let _lease2 = provider.acquire_room_lease(doc, scope, owner2, 10).unwrap();

    assert_eq!(read_frame(&mut ws1).await.frame_type, FrameType::Close);
    let ws_close = tokio::time::timeout(Duration::from_secs(2), ws1.next())
        .await
        .unwrap();
    assert!(matches!(
        ws_close,
        Some(Ok(Message::Close(Some(cf)))) if cf.code == CloseCode::Away
    ));
    drop(ws1);

    // `/readyz` MUST now report 503 unhealthy!
    let (status, _, body) = raw_http(addr, "GET /readyz HTTP/1.1\r\nHost: localhost\r\n\r\n").await;
    assert_eq!(
        status, 503,
        "single-room relay must report 503 on /readyz after lease loss"
    );
    assert_eq!(body, r#"{"status":"unhealthy"}"#);

    // New ClientHello MUST be rejected with Nack("ProviderUnavailable") + Close!
    {
        let (mut ws2, _) = connect_async(&ws_url).await.unwrap();
        write_frame(
            &mut ws2,
            &WireFrame::client_hello(
                actor_id(2),
                doc,
                scope,
                DEFAULT_MAX_FRAME_BYTES as u64,
                official_registry(),
            ),
        )
        .await;
        let resp = read_frame(&mut ws2).await;
        let FramePayload::Nack(nack) = resp.payload else {
            panic!("expected Nack(ProviderUnavailable) on post-lease-loss join, got {resp:?}");
        };
        assert_eq!(nack.code, "ProviderUnavailable");
        assert_eq!(read_frame(&mut ws2).await.frame_type, FrameType::Close);
    }

    // New ClientOpen MUST also be rejected with Nack("ProviderUnavailable") + Close!
    {
        let (mut ws3, _) = connect_async(&ws_url).await.unwrap();
        write_frame(
            &mut ws3,
            &WireFrame::client_open(doc, scope, 9, DEFAULT_MAX_FRAME_BYTES as u64, false),
        )
        .await;
        let resp = read_frame(&mut ws3).await;
        let FramePayload::Nack(nack) = resp.payload else {
            panic!(
                "expected Nack(ProviderUnavailable) on post-lease-loss ClientOpen, got {resp:?}"
            );
        };
        assert_eq!(nack.code, "ProviderUnavailable");
        assert_eq!(read_frame(&mut ws3).await.frame_type, FrameType::Close);
    }

    srv.abort();
}

#[tokio::test]
async fn single_room_drop_without_shutdown_stops_lease_renewal_task() {
    let provider = CountingLeaseProvider::new();
    let doc = doc_id(102);
    let scope = scope_id(102);
    let owner = RoomLeaseOwnerId::from_bytes([0xa3; 16]);
    let lease = provider.acquire_room_lease(doc, scope, owner, 10).unwrap();
    let room = RelayRoom::recover_with_lease(
        provider.clone(),
        doc,
        scope,
        actor_id(0xfe),
        RelayRoomConfig::default(),
        Some(lease),
    )
    .unwrap();
    let relay = WebSocketRelay::new(room);
    relay.start_single_room_lease_renewal(Some(Duration::from_millis(25)));

    // Wait until at least one renewal tick has executed.
    let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
    while provider.renew_calls.load(Ordering::Acquire) == 0 {
        assert!(
            tokio::time::Instant::now() < deadline,
            "single-room renewal task never ticked"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }

    // Drop WebSocketRelay WITHOUT calling shutdown() — renewal task MUST stop cleanly (no Arc cycle!).
    drop(relay);
    tokio::time::sleep(Duration::from_millis(40)).await;
    let count_after_drop = provider.renew_calls.load(Ordering::Acquire);
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert_eq!(
        provider.renew_calls.load(Ordering::Acquire),
        count_after_drop,
        "dropping WebSocketRelay without shutdown() must stop single-room lease renewal task"
    );
}

#[tokio::test]
async fn external_scope_purge_on_active_write_evicts_live_room_and_disconnects_clients() {
    let provider = MemoryProvider::default();
    let relay = MultiRoomWebSocketRelay::new(provider.clone(), MultiRoomRelayConfig::default());

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let ws_url = format!("ws://{}", listener.local_addr().unwrap());
    let r_srv = relay.clone();
    let srv = tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let r = r_srv.clone();
            tokio::spawn(async move {
                let _ = r.accept_socket(stream).await;
            });
        }
    });

    // Case 1: Embedded ChangeBatch hits external ScopePurged -> evicts live room & ALL sessions!
    let doc1 = doc_id(103);
    let scope1 = scope_id(103);
    let (mut ws_a, _) = connect_async(&ws_url).await.unwrap();
    write_frame(
        &mut ws_a,
        &WireFrame::client_hello(
            actor_id(10),
            doc1,
            scope1,
            DEFAULT_MAX_FRAME_BYTES as u64,
            official_registry(),
        ),
    )
    .await;
    assert_eq!(
        read_frame(&mut ws_a).await.frame_type,
        FrameType::ServerHello
    );

    let (mut ws_b, _) = connect_async(&ws_url).await.unwrap();
    write_frame(
        &mut ws_b,
        &WireFrame::client_hello(
            actor_id(11),
            doc1,
            scope1,
            DEFAULT_MAX_FRAME_BYTES as u64,
            official_registry(),
        ),
    )
    .await;
    assert_eq!(
        read_frame(&mut ws_b).await.frame_type,
        FrameType::ServerHello
    );

    let mut rt = DocumentRuntime::new(doc1, scope1, actor_id(10));
    let (text, c1) = seed_text_change(&mut rt, "live");
    write_frame(
        &mut ws_a,
        &WireFrame::change_batch(actor_id(10), doc1, scope1, 1, vec![c1]),
    )
    .await;
    assert_eq!(read_frame(&mut ws_a).await.frame_type, FrameType::Ack);
    assert_eq!(
        read_frame(&mut ws_b).await.frame_type,
        FrameType::ChangeBatch
    );
    assert_eq!(relay.loaded_room_count().await, 1);

    // Simulate external `arca9-relay purge-scope --force` directly on provider.
    provider
        .purge_scope(doc1, scope1, collab_provider::PurgeMode::Tombstone)
        .unwrap();

    // Next write from Client A hits ScopePurged!
    let c2 = make_text_insert_change(&mut rt, text, "-after-external-purge");
    write_frame(
        &mut ws_a,
        &WireFrame::change_batch(actor_id(10), doc1, scope1, 2, vec![c2]),
    )
    .await;

    // Both Client A (writer) and Client B (observer) MUST be disconnected with Forbidden + Close + WS 1008!
    for (label, ws) in [("writer", &mut ws_a), ("observer", &mut ws_b)] {
        let nack_f = read_frame(ws).await;
        let FramePayload::Nack(nack) = nack_f.payload else {
            panic!("{label}: expected Forbidden Nack, got {nack_f:?}");
        };
        assert_eq!(nack.code, "Forbidden", "{label}: wrong nack code");
        assert_eq!(
            nack.diagnostic, "scope has been purged",
            "{label}: wrong nack diagnostic"
        );
        assert_eq!(
            read_frame(ws).await.frame_type,
            FrameType::Close,
            "{label}: missing Close wire frame"
        );
        let ws_close = tokio::time::timeout(Duration::from_secs(2), ws.next())
            .await
            .unwrap();
        assert!(
            matches!(ws_close, Some(Ok(Message::Close(Some(ref cf)))) if cf.code == CloseCode::Policy),
            "{label}: expected WS 1008 Policy Violation, got {ws_close:?}"
        );
    }
    assert_eq!(
        relay.loaded_room_count().await,
        0,
        "live room must be evicted from multi_room_slots on external ScopePurged"
    );

    // Case 2: Thin CommandRequest hits external ScopePurged -> evicts live room & ALL sessions!
    let doc2 = doc_id(104);
    let scope2 = scope_id(104);
    let (mut ws_thin, _) = connect_async(&ws_url).await.unwrap();
    write_frame(
        &mut ws_thin,
        &WireFrame::client_open(doc2, scope2, 1, DEFAULT_MAX_FRAME_BYTES as u64, false),
    )
    .await;
    let open_f = read_frame(&mut ws_thin).await;
    assert_eq!(open_f.frame_type, FrameType::ServerOpen);
    let thin_sid = open_f.session_id;

    let (mut ws_obs, _) = connect_async(&ws_url).await.unwrap();
    write_frame(
        &mut ws_obs,
        &WireFrame::client_hello(
            actor_id(12),
            doc2,
            scope2,
            DEFAULT_MAX_FRAME_BYTES as u64,
            official_registry(),
        ),
    )
    .await;
    assert_eq!(
        read_frame(&mut ws_obs).await.frame_type,
        FrameType::ServerHello
    );
    assert_eq!(relay.loaded_room_count().await, 1);

    provider
        .purge_scope(doc2, scope2, collab_provider::PurgeMode::Tombstone)
        .unwrap();

    let cmd_bytes =
        collab_history::encode_host_step(&collab_types::Command::CreateRootText).unwrap();
    write_frame(
        &mut ws_thin,
        &WireFrame::command_execute(thin_sid, doc2, scope2, 2, cmd_bytes, true, None),
    )
    .await;

    for (label, ws) in [("thin", &mut ws_thin), ("obs", &mut ws_obs)] {
        let nack_f = read_frame(ws).await;
        let FramePayload::Nack(nack) = nack_f.payload else {
            panic!("{label}: expected Forbidden Nack, got {nack_f:?}");
        };
        assert_eq!(nack.code, "Forbidden");
        assert_eq!(nack.diagnostic, "scope has been purged");
        assert_eq!(read_frame(ws).await.frame_type, FrameType::Close);
        let ws_close = tokio::time::timeout(Duration::from_secs(2), ws.next())
            .await
            .unwrap();
        assert!(matches!(
            ws_close,
            Some(Ok(Message::Close(Some(cf)))) if cf.code == CloseCode::Policy
        ));
    }
    assert_eq!(relay.loaded_room_count().await, 0);

    srv.abort();
}

#[tokio::test]
async fn thin_command_cadence_snapshot_clears_dirty_flag_before_shutdown_flush() {
    let provider = MemoryProvider::default();
    let doc = doc_id(105);
    let scope = scope_id(105);
    let config = MultiRoomRelayConfig {
        room_config: RelayRoomConfig {
            snapshot_every_changes: 1,
            ..RelayRoomConfig::default()
        },
        ..MultiRoomRelayConfig::default()
    };
    let relay = MultiRoomWebSocketRelay::new(provider.clone(), config);

    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let ws_url = format!("ws://{}", listener.local_addr().unwrap());
    let r_srv = relay.clone();
    let srv = tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let r = r_srv.clone();
            tokio::spawn(async move {
                let _ = r.accept_socket(stream).await;
            });
        }
    });

    let (mut ws, _) = connect_async(&ws_url).await.unwrap();
    write_frame(
        &mut ws,
        &WireFrame::client_open(doc, scope, 1, DEFAULT_MAX_FRAME_BYTES as u64, false),
    )
    .await;
    let open_f = read_frame(&mut ws).await;
    assert_eq!(open_f.frame_type, FrameType::ServerOpen);
    let sid = open_f.session_id;

    let cmd_bytes =
        collab_history::encode_host_step(&collab_types::Command::CreateRootText).unwrap();
    write_frame(
        &mut ws,
        &WireFrame::command_execute(sid, doc, scope, 2, cmd_bytes, true, None),
    )
    .await;
    assert_eq!(
        read_frame(&mut ws).await.frame_type,
        FrameType::CommandResponse
    );

    // Shutdown with flush_snapshots = true MUST NOT flush a redundant snapshot because the
    // cadence background snapshot already covered this thin command!
    let drain_fut = relay.shutdown(Duration::from_secs(3), true);
    let client_close_fut = async {
        assert_eq!(read_frame(&mut ws).await.frame_type, FrameType::Close);
        drop(ws);
    };
    let (report, ()) = tokio::join!(drain_fut, client_close_fut);
    assert!(report.clean);
    assert_eq!(
        report.snapshots_flushed, 0,
        "cadence snapshot from CommandRequest must clear dirty flag so shutdown does not flush redundantly"
    );
    let snap = provider.read_latest_snapshot(doc, scope).unwrap().unwrap();
    assert_eq!(snap.generation, 1);

    srv.abort();
}

#[tokio::test]
async fn wave_c_graceful_stop_under_pipelined_backlog_delivers_ws_1001_without_rst() {
    let doc = DocumentId::from_bytes([0xC1; 16]);
    let scope = ScopeId::from_bytes([0xC1; 16]);
    let provider = MemoryProvider::default();
    let room = RelayRoom::recover(
        provider,
        doc,
        scope,
        ActorId::from_bytes([0xC1; 16]),
        RelayRoomConfig::default(),
    )
    .unwrap();
    let relay = WebSocketRelay::new(room);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let url = format!("ws://{addr}");
    let relay_srv = relay.clone();
    let srv = tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let r = relay_srv.clone();
            tokio::spawn(async move {
                let _ = r.accept_socket(stream).await;
            });
        }
    });

    // Run 8 iterations with heavy pipelined unread frames to reliably expose TCP RST races.
    for round in 0..8u64 {
        let (mut ws, _) = connect_async(&url).await.unwrap();
        write_frame(
            &mut ws,
            &WireFrame::client_open(doc, scope, 1, DEFAULT_MAX_FRAME_BYTES as u64, false),
        )
        .await;
        let open = read_frame(&mut ws).await;
        assert_eq!(open.frame_type, FrameType::ServerOpen);
        let sid = open.session_id;

        // Blast 256 pipelined frames (each ~1 KiB ReadRequest / Ping) without draining responses
        // so unread bytes sit in the relay's kernel TCP recv buffer when shutdown fires!
        let query_bytes =
            collab_history::encode_read_query(&collab_history::ReadQuery::RootTexts).unwrap();
        for seq in 0..256u64 {
            let frame = if seq % 2 == 0 {
                WireFrame::read_query(sid, doc, scope, 100 + seq, query_bytes.clone())
            } else {
                WireFrame::ping(sid, doc, scope)
            };
            ws.feed(Message::Binary(frame.encode().unwrap()))
                .await
                .unwrap();
        }
        ws.flush().await.unwrap();

        if round == 7 {
            // Trigger graceful drain on the final round while the backlog is in flight!
            let drain_relay = relay.clone();
            let drain_handle =
                tokio::spawn(
                    async move { drain_relay.shutdown(Duration::from_secs(2), false).await },
                );

            let mut saw_ws_1001 = false;
            let mut saw_wire_close = false;
            let deadline = tokio::time::Instant::now() + Duration::from_secs(3);
            while tokio::time::Instant::now() < deadline {
                match tokio::time::timeout(Duration::from_secs(2), ws.next()).await {
                    Ok(Some(Ok(Message::Binary(bytes)))) => {
                        if let Ok(frame) = WireFrame::decode(&bytes) {
                            if frame.frame_type == FrameType::Close {
                                saw_wire_close = true;
                            }
                        }
                    }
                    Ok(Some(Ok(Message::Close(Some(cf))))) => {
                        assert_eq!(
                            cf.code,
                            tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode::Away,
                            "expected WS Close 1001 Going Away, got {:?}",
                            cf.code
                        );
                        saw_ws_1001 = true;
                        break;
                    }
                    Ok(Some(Ok(Message::Ping(_) | Message::Pong(_)))) => {}
                    Ok(Some(Ok(Message::Close(None)))) => {
                        panic!("received Close frame without code 1001");
                    }
                    Ok(Some(Err(err))) => {
                        panic!(
                            "socket failed with transport error (TCP RST?) before WS 1001: {err}"
                        );
                    }
                    Ok(None) => {
                        panic!("socket closed (EOF / 1006) without delivering WS 1001");
                    }
                    Ok(Some(Ok(other))) => {
                        panic!("unexpected WS message: {other:?}");
                    }
                    Err(_) => panic!("timed out waiting for WS 1001 during shutdown"),
                }
            }
            assert!(
                saw_wire_close,
                "must receive binary Close frame before WS 1001"
            );
            assert!(saw_ws_1001, "must receive WS Close 1001 without TCP RST");
            drop(ws);
            let report = drain_handle.await.unwrap();
            assert!(report.clean, "expected clean graceful drain report");
        } else {
            let _ = ws.close(None).await;
            drop(ws);
        }
    }

    srv.abort();
}

#[tokio::test]
async fn wave_c_shutdown_timeout_strictly_bounded_under_slow_blocking_commit() {
    struct ReleaseGateOnDrop(Arc<(std::sync::Mutex<(bool, bool)>, std::sync::Condvar)>);
    impl Drop for ReleaseGateOnDrop {
        fn drop(&mut self) {
            let (lock, cvar) = &*self.0;
            let mut state = match lock.lock() {
                Ok(g) => g,
                Err(p) => p.into_inner(),
            };
            state.1 = true;
            cvar.notify_all();
        }
    }

    let doc = DocumentId::from_bytes([0xC2; 16]);
    let scope = ScopeId::from_bytes([0xC2; 16]);
    let provider = GatedAppendProvider::new();
    let gate = Arc::clone(&provider.gate);
    let _release_guard = ReleaseGateOnDrop(Arc::clone(&gate));
    let room = RelayRoom::recover(
        provider.clone(),
        doc,
        scope,
        ActorId::from_bytes([0xC2; 16]),
        RelayRoomConfig::default(),
    )
    .unwrap();
    let relay = WebSocketRelay::new(room);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let url = format!("ws://{addr}");
    let relay_srv = relay.clone();
    let srv = tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let r = relay_srv.clone();
            tokio::spawn(async move {
                let _ = r.accept_socket(stream).await;
            });
        }
    });

    // Connect two thin sessions: `writer` will hold `room.write()` in a stalled blocking append,
    // while `bystander` is idle on the same room.
    let (mut writer_ws, _) = connect_async(&url).await.unwrap();
    write_frame(
        &mut writer_ws,
        &WireFrame::client_open(doc, scope, 1, DEFAULT_MAX_FRAME_BYTES as u64, false),
    )
    .await;
    let writer_sid = read_frame(&mut writer_ws).await.session_id;

    let (mut bystander_ws, _) = connect_async(&url).await.unwrap();
    write_frame(
        &mut bystander_ws,
        &WireFrame::client_open(doc, scope, 1, DEFAULT_MAX_FRAME_BYTES as u64, false),
    )
    .await;
    let _bystander_sid = read_frame(&mut bystander_ws).await.session_id;

    // Trigger stalled blocking commit on `writer_ws`.
    let cmd_bytes =
        collab_history::encode_host_step(&collab_types::Command::CreateRootText).unwrap();
    write_frame(
        &mut writer_ws,
        &WireFrame::command_execute(writer_sid, doc, scope, 2, cmd_bytes, false, None),
    )
    .await;

    // Wait until provider's `append_validated_batch` is entered (holding `room.write()`!).
    let gate_wait = Arc::clone(&gate);
    tokio::task::spawn_blocking(move || {
        let (lock, cvar) = &*gate_wait;
        let mut state = lock.lock().unwrap();
        while !state.0 {
            state = cvar.wait(state).unwrap();
        }
    })
    .await
    .unwrap();

    // Shutdown with 1s timeout MUST return strictly bounded (< 2.0s) EVEN WHILE `room.write()`
    // remains locked inside `append_validated_batch`, AND bystander MUST receive Close/1001!
    let t0 = std::time::Instant::now();
    let report = tokio::time::timeout(
        Duration::from_secs(3),
        relay.shutdown(Duration::from_secs(1), false),
    )
    .await
    .expect("shutdown hung past 3s behind room.write()!");
    let elapsed = t0.elapsed();
    assert!(
        !report.clean,
        "shutdown under stalled blocking commit must report clean == false"
    );
    assert!(
        elapsed < Duration::from_millis(2000),
        "shutdown(1s) must be strictly bounded well under 2.0s, took {:?}",
        elapsed
    );

    // Bystander must have received WS Close 1001 promptly (not blocked behind room.write()).
    let mut bystander_got_1001 = false;
    while let Ok(Some(Ok(msg))) =
        tokio::time::timeout(Duration::from_secs(1), bystander_ws.next()).await
    {
        if let Message::Close(Some(cf)) = msg {
            if cf.code == tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode::Away {
                bystander_got_1001 = true;
                break;
            }
        }
    }
    assert!(
        bystander_got_1001,
        "bystander thin session must receive WS 1001 even while room.write() is stalled"
    );

    drop(writer_ws);
    drop(bystander_ws);
    srv.abort();
}

#[cfg(unix)]
#[tokio::test]
async fn addendum_e_postgres_sigterm_graceful_stop_close_1001_and_immediate_lease_handoff() {
    use std::io::Write as _;

    struct EphemeralPgContainer {
        container_id: String,
    }
    impl Drop for EphemeralPgContainer {
        fn drop(&mut self) {
            let _ = Command::new("docker")
                .args(["rm", "-f", &self.container_id])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
    }

    struct ChildKillGuard(Option<std::process::Child>);
    impl Drop for ChildKillGuard {
        fn drop(&mut self) {
            if let Some(mut child) = self.0.take() {
                let _ = child.kill();
                let _ = child.wait();
            }
        }
    }

    let bin_owned = std::env::var("ARCA9_RELAY_BIN")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| env!("CARGO_BIN_EXE_arca9-relay").to_owned());
    let bin = bin_owned.as_str();
    let require_pg = std::env::var("ARCA9_REQUIRE_POSTGRES")
        .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
        .unwrap_or(false);

    // Use ARCA9_TEST_POSTGRES_URL when provided; otherwise start a disposable local postgres:17
    // Docker container if Docker + the postgres:17 image are available.
    let (_container_guard, db_url, psql_container): (
        Option<EphemeralPgContainer>,
        String,
        Option<String>,
    ) = if let Ok(url) = std::env::var("ARCA9_TEST_POSTGRES_URL") {
        let trimmed = url.trim().to_owned();
        assert!(
            !trimmed.is_empty(),
            "ARCA9_TEST_POSTGRES_URL cannot be empty"
        );
        (None, trimmed, None)
    } else {
        let has_image = Command::new("docker")
            .args(["image", "inspect", "postgres:17"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if !has_image {
            assert!(
                !require_pg,
                "ARCA9_REQUIRE_POSTGRES=1 but ARCA9_TEST_POSTGRES_URL is unset and docker image postgres:17 is unavailable"
            );
            eprintln!(
                "skipping addendum_e_postgres test: set ARCA9_TEST_POSTGRES_URL or pull postgres:17"
            );
            return;
        }
        let out = Command::new("docker")
            .args([
                "run",
                "-d",
                "--rm",
                "-e",
                "POSTGRES_PASSWORD=arca9test",
                "-e",
                "POSTGRES_USER=postgres",
                "-e",
                "POSTGRES_DB=postgres",
                "-p",
                "127.0.0.1:0:5432",
                "postgres:17",
            ])
            .output()
            .expect("docker run postgres:17 must succeed");
        assert!(
            out.status.success(),
            "docker run failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let cid = String::from_utf8(out.stdout).unwrap().trim().to_owned();
        let guard = EphemeralPgContainer {
            container_id: cid.clone(),
        };
        let port_out = Command::new("docker")
            .args(["port", &cid, "5432/tcp"])
            .output()
            .unwrap();
        assert!(port_out.status.success());
        let port_line = String::from_utf8(port_out.stdout)
            .unwrap()
            .lines()
            .next()
            .unwrap()
            .trim()
            .to_owned();
        let pg_port = port_line.rsplit(':').next().unwrap().to_owned();

        let mut ready = false;
        for _ in 0..50 {
            let st = Command::new("docker")
                .args([
                    "exec",
                    &cid,
                    "psql",
                    "-h",
                    "127.0.0.1",
                    "-U",
                    "postgres",
                    "-d",
                    "postgres",
                    "-c",
                    "SELECT 1",
                ])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
            if st.map(|s| s.success()).unwrap_or(false) {
                ready = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
        assert!(ready, "ephemeral postgres:17 did not become ready in time");

        let url = format!("postgres://postgres:arca9test@127.0.0.1:{pg_port}/postgres");
        (Some(guard), url, Some(cid))
    };

    // Apply `arca9-relay print-postgres-schema --postgres-schema arca9` to the real Postgres DB.
    let ddl_out = Command::new(bin)
        .args(["print-postgres-schema", "--postgres-schema", "arca9"])
        .output()
        .unwrap();
    assert!(ddl_out.status.success());
    let ddl = String::from_utf8(ddl_out.stdout).unwrap();
    let setup_sql = format!("DROP SCHEMA IF EXISTS arca9 CASCADE;\nCREATE SCHEMA arca9;\n{ddl}");

    if let Some(ref cid) = psql_container {
        let mut psql = Command::new("docker")
            .args([
                "exec",
                "-i",
                cid,
                "psql",
                "-v",
                "ON_ERROR_STOP=1",
                "-U",
                "postgres",
                "-d",
                "postgres",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        psql.stdin
            .as_mut()
            .unwrap()
            .write_all(setup_sql.as_bytes())
            .unwrap();
        let res = psql.wait_with_output().unwrap();
        assert!(
            res.status.success(),
            "psql schema install failed: {}",
            String::from_utf8_lossy(&res.stderr)
        );
    } else {
        let url_clone = db_url.clone();
        tokio::task::spawn_blocking(move || {
            let provider = collab_provider::PostgresProvider::connect_with_config(
                collab_provider::PostgresProviderConfig::new(&url_clone)
                    .with_tls_mode(collab_provider::PostgresTlsMode::Disable)
                    .with_schema(Some(collab_provider::PostgresSchema::new("arca9").unwrap())),
            )
            .unwrap();
            provider.install_schema().unwrap();
        })
        .await
        .unwrap();
    }

    // Part 0: Dropping a real PostgresProvider (with an active idle ConnectionPool client)
    // directly on an async Tokio runtime thread MUST NOT panic.
    {
        let url_clone = db_url.clone();
        let provider = tokio::task::spawn_blocking(move || {
            let p = collab_provider::PostgresProvider::connect_with_config(
                collab_provider::PostgresProviderConfig::new(&url_clone)
                    .with_tls_mode(collab_provider::PostgresTlsMode::Disable)
                    .with_schema(Some(collab_provider::PostgresSchema::new("arca9").unwrap())),
            )
            .unwrap();
            assert!(p.health_check().unwrap().healthy);
            p
        })
        .await
        .unwrap();
        drop(provider);
    }

    let spawn_pg_relay = |extra_args: &[&str]| -> (ChildKillGuard, String, std::net::SocketAddr) {
        let mut cmd = Command::new(bin);
        cmd.args([
            "--bind",
            "127.0.0.1:0",
            "--ops-bind",
            "127.0.0.1:0",
            "--provider",
            "postgres",
            "--postgres-schema",
            "arca9",
            "--postgres-tls",
            "disable",
            "--shutdown-timeout-secs",
            "10",
            "--room-lease-ttl-secs",
            "15",
            "--shutdown-flush-snapshots",
        ])
        .args(extra_args)
        .env("ARCANINE_DATABASE_URL", &db_url)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
        let mut child = cmd.spawn().expect("spawn arca9-relay");
        let stdout = child.stdout.take().unwrap();
        let mut reader = BufReader::new(stdout);
        let mut ws_url = String::new();
        for _ in 0..4 {
            let mut line = String::new();
            let n = reader.read_line(&mut line).unwrap();
            if n == 0 {
                break;
            }
            if line.starts_with("ARCANINE_RELAY_LISTENING ws://") {
                ws_url = line
                    .split_whitespace()
                    .find(|tok| tok.starts_with("ws://"))
                    .unwrap()
                    .to_owned();
                break;
            }
        }
        assert!(
            ws_url.starts_with("ws://"),
            "relay must emit ARCANINE_RELAY_LISTENING ws://..."
        );
        let addr: std::net::SocketAddr = ws_url.trim_start_matches("ws://").parse().unwrap();
        (ChildKillGuard(Some(child)), ws_url, addr)
    };

    // Part 1: Multi-room Postgres relay #1 -> /readyz 200 -> client connects & writes ->
    // relay #2 starts on same DB -> SIGTERM relay #1 -> Close/1001 + exit 0 (no panic) +
    // immediate handoff to relay #2 (without waiting 15s TTL)!
    let (mut relay1_guard, ws_url1, addr1) = spawn_pg_relay(&["--multi-room"]);
    let (status1, _, _) = raw_http(addr1, "GET /readyz HTTP/1.1\r\nHost: localhost\r\n\r\n").await;
    assert_eq!(status1, 200, "relay1 /readyz must return 200 on Postgres");

    let doc = doc_id(0xe1);
    let scope = scope_id(0xe2);
    let (mut ws1, _) = connect_async(&ws_url1).await.unwrap();
    write_frame(
        &mut ws1,
        &WireFrame::client_open(doc, scope, 1, DEFAULT_MAX_FRAME_BYTES as u64, false),
    )
    .await;
    let open1 = read_frame(&mut ws1).await;
    assert_eq!(open1.frame_type, FrameType::ServerOpen);
    let sid1 = open1.session_id;

    let create_root_bytes =
        collab_history::encode_host_step(&collab_types::Command::CreateRootText).unwrap();
    write_frame(
        &mut ws1,
        &WireFrame::command_execute(sid1, doc, scope, 2, create_root_bytes, false, None),
    )
    .await;
    let resp1 = read_frame(&mut ws1).await;
    assert_eq!(resp1.frame_type, FrameType::CommandResponse);

    // Start relay #2 against the exact same Postgres 17 database (TTL = 15s).
    let (mut relay2_guard, ws_url2, addr2) = spawn_pg_relay(&["--multi-room"]);
    let (status2, _, _) = raw_http(addr2, "GET /readyz HTTP/1.1\r\nHost: localhost\r\n\r\n").await;
    assert_eq!(status2, 200, "relay2 /readyz must return 200 on Postgres");

    // Send SIGTERM to relay #1 while client 1 is still connected.
    let pid1 = relay1_guard.0.as_ref().unwrap().id().to_string();
    let t_sigterm = std::time::Instant::now();
    let kill1 = Command::new("kill")
        .args(["-TERM", &pid1])
        .status()
        .unwrap();
    assert!(kill1.success());

    // Client 1 MUST receive WS Close/1001 cleanly.
    let mut got_ws_1001 = false;
    while let Ok(Some(Ok(msg))) = tokio::time::timeout(Duration::from_secs(5), ws1.next()).await {
        if let Message::Close(Some(cf)) = msg {
            if cf.code == CloseCode::Away {
                got_ws_1001 = true;
                break;
            }
        }
    }
    assert!(
        got_ws_1001,
        "client on Postgres relay #1 must receive WS Close/1001 on SIGTERM"
    );
    drop(ws1);

    // Relay #1 MUST exit 0 cleanly with ZERO panic well within --shutdown-timeout-secs.
    let child1 = relay1_guard.0.take().unwrap();
    let out1 = tokio::task::spawn_blocking(move || child1.wait_with_output())
        .await
        .unwrap()
        .unwrap();
    let stop1_elapsed = t_sigterm.elapsed();
    let stderr1 = String::from_utf8_lossy(&out1.stderr);
    assert!(
        out1.status.success(),
        "Postgres relay #1 SIGTERM must exit 0, got {:?}; stderr:\n{}",
        out1.status,
        stderr1
    );
    assert!(
        !stderr1.contains("panicked") && !stderr1.contains("Cannot start a runtime"),
        "Postgres relay #1 must not panic on SIGTERM; stderr:\n{}",
        stderr1
    );
    assert!(
        stop1_elapsed < Duration::from_secs(5),
        "Postgres relay #1 SIGTERM must complete well within 10s timeout, took {:?}",
        stop1_elapsed
    );

    // Relay #2 MUST serve the EXACT same room IMMEDIATELY (far below the 15s lease TTL,
    // proving relay #1 released its arca_room_leases row cleanly!).
    let t_handoff = std::time::Instant::now();
    let (mut ws2, _) = connect_async(&ws_url2).await.unwrap();
    write_frame(
        &mut ws2,
        &WireFrame::client_open(doc, scope, 1, DEFAULT_MAX_FRAME_BYTES as u64, false),
    )
    .await;
    let open2 = tokio::time::timeout(Duration::from_secs(5), read_frame(&mut ws2))
        .await
        .expect("relay #2 must accept room immediately after relay #1 SIGTERM");
    assert_eq!(
        open2.frame_type,
        FrameType::ServerOpen,
        "relay #2 must serve room immediately (not BlockingCapacityExhausted/LeaseHeld), got {:?}",
        open2
    );
    let FramePayload::ServerOpen(server_open2) = open2.payload else {
        panic!("expected ServerOpen payload");
    };
    let FramePayload::CommandResponse(cmd_resp1) = resp1.payload else {
        panic!("expected CommandResponse payload");
    };
    assert_eq!(
        server_open2.state_hash, cmd_resp1.state_hash,
        "relay #2 must recover the exact committed state hash from Postgres after relay #1 handoff"
    );
    let handoff_elapsed = t_handoff.elapsed();
    assert!(
        handoff_elapsed < Duration::from_secs(3),
        "handoff must be immediate (<< 15s TTL), took {:?}",
        handoff_elapsed
    );
    let _ = ws2.close(None).await;
    drop(ws2);

    // Relay #2 must also stop cleanly on SIGTERM with exit 0 and zero panic.
    let pid2 = relay2_guard.0.as_ref().unwrap().id().to_string();
    assert!(Command::new("kill")
        .args(["-TERM", &pid2])
        .status()
        .unwrap()
        .success());
    let child2 = relay2_guard.0.take().unwrap();
    let out2 = tokio::task::spawn_blocking(move || child2.wait_with_output())
        .await
        .unwrap()
        .unwrap();
    let stderr2 = String::from_utf8_lossy(&out2.stderr);
    assert!(
        out2.status.success() && !stderr2.contains("panicked"),
        "Postgres relay #2 SIGTERM must exit 0 with no panic, got {:?}; stderr:\n{}",
        out2.status,
        stderr2
    );

    // Part 2: Single-room Postgres relay SIGTERM must also exit 0 with no panic & release its lease.
    let doc_hex = "e3".repeat(16);
    let scope_hex = "e4".repeat(16);
    let (mut single_guard, _ws_single, addr_single) =
        spawn_pg_relay(&["--document-id", &doc_hex, "--scope-id", &scope_hex]);
    let (status_s, _, _) = raw_http(
        addr_single,
        "GET /readyz HTTP/1.1\r\nHost: localhost\r\n\r\n",
    )
    .await;
    assert_eq!(status_s, 200);
    let pid_s = single_guard.0.as_ref().unwrap().id().to_string();
    assert!(Command::new("kill")
        .args(["-TERM", &pid_s])
        .status()
        .unwrap()
        .success());
    let child_s = single_guard.0.take().unwrap();
    let out_s = tokio::task::spawn_blocking(move || child_s.wait_with_output())
        .await
        .unwrap()
        .unwrap();
    let stderr_s = String::from_utf8_lossy(&out_s.stderr);
    assert!(
        out_s.status.success() && !stderr_s.contains("panicked"),
        "single-room Postgres relay SIGTERM must exit 0 with no panic, got {:?}; stderr:\n{}",
        out_s.status,
        stderr_s
    );
}

#[cfg(unix)]
#[tokio::test]
async fn alpha5_item2_postgres_sigkill_room_lease_retry_after_ms_and_recovery() {
    use std::io::Write as _;

    struct EphemeralPgContainer {
        container_id: String,
    }
    impl Drop for EphemeralPgContainer {
        fn drop(&mut self) {
            let _ = Command::new("docker")
                .args(["rm", "-f", &self.container_id])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
    }
    struct ChildKillGuard(Option<std::process::Child>);
    impl Drop for ChildKillGuard {
        fn drop(&mut self) {
            if let Some(mut child) = self.0.take() {
                let _ = child.kill();
                let _ = child.wait();
            }
        }
    }

    let bin_owned = std::env::var("ARCA9_RELAY_BIN")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| env!("CARGO_BIN_EXE_arca9-relay").to_owned());
    let bin = bin_owned.as_str();
    let require_pg = std::env::var("ARCA9_REQUIRE_POSTGRES")
        .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
        .unwrap_or(false);

    let (_container_guard, db_url, psql_container): (
        Option<EphemeralPgContainer>,
        String,
        Option<String>,
    ) = if let Ok(url) = std::env::var("ARCA9_TEST_POSTGRES_URL") {
        let trimmed = url.trim().to_owned();
        assert!(
            !trimmed.is_empty(),
            "ARCA9_TEST_POSTGRES_URL cannot be empty"
        );
        (None, trimmed, None)
    } else {
        let has_image = Command::new("docker")
            .args(["image", "inspect", "postgres:17"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if !has_image {
            assert!(
                !require_pg,
                "ARCA9_REQUIRE_POSTGRES=1 but ARCA9_TEST_POSTGRES_URL is unset and docker image postgres:17 is unavailable"
            );
            eprintln!("skipping alpha5_item2_postgres test: set ARCA9_TEST_POSTGRES_URL or pull postgres:17");
            return;
        }
        let out = Command::new("docker")
            .args([
                "run",
                "-d",
                "--rm",
                "-e",
                "POSTGRES_PASSWORD=arca9test",
                "-e",
                "POSTGRES_USER=postgres",
                "-e",
                "POSTGRES_DB=postgres",
                "-p",
                "127.0.0.1:0:5432",
                "postgres:17",
            ])
            .output()
            .expect("docker run postgres:17 must succeed");
        assert!(out.status.success());
        let cid = String::from_utf8(out.stdout).unwrap().trim().to_owned();
        let guard = EphemeralPgContainer {
            container_id: cid.clone(),
        };
        let port_out = Command::new("docker")
            .args(["port", &cid, "5432/tcp"])
            .output()
            .unwrap();
        let pg_port = String::from_utf8(port_out.stdout)
            .unwrap()
            .lines()
            .next()
            .unwrap()
            .trim()
            .rsplit(':')
            .next()
            .unwrap()
            .to_owned();
        let mut ready = false;
        for _ in 0..50 {
            let st = Command::new("docker")
                .args([
                    "exec",
                    &cid,
                    "psql",
                    "-h",
                    "127.0.0.1",
                    "-U",
                    "postgres",
                    "-d",
                    "postgres",
                    "-c",
                    "SELECT 1",
                ])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
            if st.map(|s| s.success()).unwrap_or(false) {
                ready = true;
                break;
            }
            tokio::time::sleep(Duration::from_millis(250)).await;
        }
        assert!(ready, "ephemeral postgres:17 did not become ready in time");
        let url = format!("postgres://postgres:arca9test@127.0.0.1:{pg_port}/postgres");
        (Some(guard), url, Some(cid))
    };

    let schema_name = "arca9_item2_sigkill";
    let ddl_out = Command::new(bin)
        .args(["print-postgres-schema", "--postgres-schema", schema_name])
        .output()
        .unwrap();
    assert!(ddl_out.status.success());
    let ddl = String::from_utf8(ddl_out.stdout).unwrap();
    let setup_sql = format!(
        "DROP SCHEMA IF EXISTS {schema_name} CASCADE;\nCREATE SCHEMA {schema_name};\n{ddl}"
    );
    if let Some(ref cid) = psql_container {
        let mut psql = Command::new("docker")
            .args([
                "exec",
                "-i",
                cid,
                "psql",
                "-v",
                "ON_ERROR_STOP=1",
                "-U",
                "postgres",
                "-d",
                "postgres",
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        psql.stdin
            .as_mut()
            .unwrap()
            .write_all(setup_sql.as_bytes())
            .unwrap();
        let res = psql.wait_with_output().unwrap();
        assert!(
            res.status.success(),
            "psql failed: {}",
            String::from_utf8_lossy(&res.stderr)
        );
    } else {
        let url_clone = db_url.clone();
        tokio::task::spawn_blocking(move || {
            let provider = collab_provider::PostgresProvider::connect_with_config(
                collab_provider::PostgresProviderConfig::new(&url_clone)
                    .with_tls_mode(collab_provider::PostgresTlsMode::Disable)
                    .with_schema(Some(
                        collab_provider::PostgresSchema::new(schema_name).unwrap(),
                    )),
            )
            .unwrap();
            provider.install_schema().unwrap();
        })
        .await
        .unwrap();
    }

    let spawn_pg_relay = || -> (ChildKillGuard, String) {
        let mut child = Command::new(bin)
            .args([
                "--bind",
                "127.0.0.1:0",
                "--multi-room",
                "--provider",
                "postgres",
                "--postgres-schema",
                schema_name,
                "--postgres-tls",
                "disable",
                "--room-lease-ttl-secs",
                "3",
            ])
            .env("ARCANINE_DATABASE_URL", &db_url)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn arca9-relay");
        let stdout = child.stdout.take().unwrap();
        let mut reader = BufReader::new(stdout);
        let mut ws_url = String::new();
        for _ in 0..4 {
            let mut line = String::new();
            let n = reader.read_line(&mut line).unwrap();
            if n == 0 {
                break;
            }
            if line.starts_with("ARCANINE_RELAY_LISTENING ws://") {
                ws_url = line
                    .split_whitespace()
                    .find(|tok| tok.starts_with("ws://"))
                    .unwrap()
                    .to_owned();
                break;
            }
        }
        assert!(!ws_url.is_empty(), "relay did not print ws url");
        (ChildKillGuard(Some(child)), ws_url)
    };

    let doc = doc_id(0x95);
    let scope = scope_id(0x96);
    let (mut relay1, url1) = spawn_pg_relay();

    // 1. Connect to relay 1 and commit one durable change.
    let mut rt = DocumentRuntime::new(doc, scope, actor_id(0x11));
    let (_tid, ch1) = seed_text_change(&mut rt, "survived-sigkill");
    let expected_hash = rt.state_hash().unwrap();
    {
        let (mut ws1, _) = connect_async(&url1).await.unwrap();
        write_frame(
            &mut ws1,
            &WireFrame::client_hello(
                actor_id(0x11),
                doc,
                scope,
                DEFAULT_MAX_FRAME_BYTES as u64,
                official_registry(),
            ),
        )
        .await;
        assert_eq!(
            read_frame(&mut ws1).await.frame_type,
            FrameType::ServerHello
        );
        write_frame(
            &mut ws1,
            &WireFrame::change_batch(actor_id(0x11), doc, scope, 1, vec![ch1]),
        )
        .await;
        assert_eq!(read_frame(&mut ws1).await.frame_type, FrameType::Ack);
    }

    // 2. Hard-kill relay 1 with SIGKILL (ungraceful crash leaving room lease active in Postgres!).
    let pid1 = relay1.0.as_ref().unwrap().id().to_string();
    assert!(Command::new("kill")
        .args(["-9", &pid1])
        .status()
        .unwrap()
        .success());
    let _ = relay1.0.take().unwrap().wait();

    // 3. Immediately start relay 2 on the same Postgres DB.
    let (mut relay2, url2) = spawn_pg_relay();

    // 4. First connect attempt MUST get BlockingCapacityExhausted with reason=room_lease_held; retry_after_ms=...
    let mut saw_lease_held_with_retry = false;
    let mut connected_after_ttl = false;
    let deadline = std::time::Instant::now() + Duration::from_secs(8);
    while std::time::Instant::now() < deadline {
        let (mut ws2, _) = connect_async(&url2).await.unwrap();
        write_frame(
            &mut ws2,
            &WireFrame::client_hello(
                actor_id(0x12),
                doc,
                scope,
                DEFAULT_MAX_FRAME_BYTES as u64,
                official_registry(),
            ),
        )
        .await;
        let reply = read_frame(&mut ws2).await;
        match reply.payload {
            FramePayload::Nack(nack) if nack.code == "BlockingCapacityExhausted" => {
                assert!(
                    nack.diagnostic.contains("reason=room_lease_held;"),
                    "expected reason=room_lease_held diagnostic, got: {}",
                    nack.diagnostic
                );
                let retry_ms: u64 = nack
                    .diagnostic
                    .split(';')
                    .find_map(|part| part.trim().strip_prefix("retry_after_ms="))
                    .and_then(|v| v.parse().ok())
                    .expect("retry_after_ms=<ms> must be present in Nack diagnostic");
                assert!(
                    (1..=4_000).contains(&retry_ms),
                    "retry_after_ms out of range: {retry_ms}"
                );
                saw_lease_held_with_retry = true;
                tokio::time::sleep(Duration::from_millis(retry_ms.min(400))).await;
            }
            FramePayload::ServerHello(hello) => {
                assert_eq!(hello.state_hash, expected_hash);
                connected_after_ttl = true;
                break;
            }
            other => panic!("unexpected frame after SIGKILL restart: {other:?}"),
        }
    }
    assert!(
        saw_lease_held_with_retry,
        "expected at least one retryable room_lease_held Nack before TTL expiry"
    );
    assert!(
        connected_after_ttl,
        "client must connect automatically once the 2s room lease TTL expires"
    );

    let pid2 = relay2.0.as_ref().unwrap().id().to_string();
    let _ = Command::new("kill").args(["-TERM", &pid2]).status();
    let _ = relay2.0.take().unwrap().wait();
}

#[tokio::test]
async fn item_15e_admin_http_document_scopes_and_purge_multi_and_single_room() {
    // --- Part 1: Multi-room relay ---
    let provider = MemoryProvider::default();
    let doc_a = doc_id(0x61);
    let doc_b = doc_id(0x62);
    let s1 = scope_id(0x01);
    let s2 = scope_id(0x02);
    let s3_loaded_empty = scope_id(0x03);
    let sb = scope_id(0x0b);

    // Pre-populate durable state in s1, s2 (doc_a) and sb (doc_b).
    for (doc, scp, txt) in [
        (doc_a, s1, "scope-1"),
        (doc_a, s2, "scope-2"),
        (doc_b, sb, "other-doc"),
    ] {
        let mut rt = DocumentRuntime::new(doc, scp, actor_id(1));
        let (_tid, ch) = seed_text_change(&mut rt, txt);
        let room = RelayRoom::recover(
            provider.clone(),
            doc,
            scp,
            actor_id(0xfe),
            RelayRoomConfig::default(),
        )
        .unwrap();
        let mut room = room;
        room.submit_changes(&[ch]).unwrap();
    }

    let relay = MultiRoomWebSocketRelay::new(provider.clone(), MultiRoomRelayConfig::default());
    let ws_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let ws_addr = ws_listener.local_addr().unwrap();
    let ws_relay = relay.clone();
    let ws_task = tokio::spawn(async move {
        while let Ok((stream, _)) = ws_listener.accept().await {
            let r = ws_relay.clone();
            tokio::spawn(async move {
                let _ = r.accept_socket(stream).await;
            });
        }
    });

    // Connect a WS client to s3_loaded_empty (in-memory loaded room with 0 durable changes yet!)
    // so GET /admin/v1/documents/{doc_a}/scopes must include s3_loaded_empty in the union.
    let ws_url = format!("ws://{ws_addr}");
    let mut req = ws_url.into_client_request().unwrap();
    req.headers_mut().insert(
        SEC_WEBSOCKET_PROTOCOL,
        ARCANINE_WS_SUBPROTOCOL.parse().unwrap(),
    );
    let (mut ws_s3, _) = connect_async(req).await.unwrap();
    write_frame(
        &mut ws_s3,
        &WireFrame::client_hello(
            actor_id(9),
            doc_a,
            s3_loaded_empty,
            DEFAULT_MAX_FRAME_BYTES as u64,
            official_registry(),
        ),
    )
    .await;
    assert_eq!(
        read_frame(&mut ws_s3).await.frame_type,
        FrameType::ServerHello
    );

    // Spawn ops server WITHOUT admin token -> fail-closed 403.
    let ops_disabled_tcp = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let ops_disabled_addr = ops_disabled_tcp.local_addr().unwrap();
    let (stop_disabled, handle_disabled) =
        relay.spawn_ops_server(ops_disabled_tcp, OpsServerConfig::default());
    let (st, _, _) = raw_http(
        ops_disabled_addr,
        &format!(
            "GET /admin/v1/documents/{}/scopes HTTP/1.1\r\nHost: localhost\r\n\r\n",
            doc_a.to_hex()
        ),
    )
    .await;
    assert_eq!(st, 403);
    let (st, _, _) = raw_http(
        ops_disabled_addr,
        &format!(
            "DELETE /admin/v1/documents/{} HTTP/1.1\r\nHost: localhost\r\n\r\n",
            doc_a.to_hex()
        ),
    )
    .await;
    assert_eq!(st, 403);
    let _ = stop_disabled.send(true);
    let _ = handle_disabled.await;

    // Public --bind never exposes /admin/v1/documents/*.
    let (st, _, _) = raw_http(
        ws_addr,
        &format!(
            "GET /admin/v1/documents/{}/scopes HTTP/1.1\r\nHost: localhost\r\n\r\n",
            doc_a.to_hex()
        ),
    )
    .await;
    assert_eq!(st, 404);

    // Spawn ops server WITH admin token.
    let admin_tok = "doc-admin-secret-token";
    let ops_tcp = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let ops_addr = ops_tcp.local_addr().unwrap();
    let (stop_ops, handle_ops) = relay.spawn_ops_server(
        ops_tcp,
        OpsServerConfig {
            admin_bearer_token: Some(admin_tok.into()),
            ..OpsServerConfig::default()
        },
    );

    // 401 on missing / wrong token.
    let (st, _, _) = raw_http(
        ops_addr,
        &format!(
            "GET /admin/v1/documents/{}/scopes HTTP/1.1\r\nHost: localhost\r\n\r\n",
            doc_a.to_hex()
        ),
    )
    .await;
    assert_eq!(st, 401);
    let (st, _, _) = raw_http(
        ops_addr,
        &format!(
            "DELETE /admin/v1/documents/{} HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer wrong\r\n\r\n",
            doc_a.to_hex()
        ),
    )
    .await;
    assert_eq!(st, 401);

    // 405 on wrong HTTP method.
    let (st, _, _) = raw_http(
        ops_addr,
        &format!(
            "DELETE /admin/v1/documents/{}/scopes HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {admin_tok}\r\n\r\n",
            doc_a.to_hex()
        ),
    )
    .await;
    assert_eq!(st, 405);
    let (st, _, _) = raw_http(
        ops_addr,
        &format!(
            "GET /admin/v1/documents/{} HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {admin_tok}\r\n\r\n",
            doc_a.to_hex()
        ),
    )
    .await;
    assert_eq!(st, 405);

    // 400 on invalid doc_hex / invalid mode.
    let (st, _, _) = raw_http(
        ops_addr,
        &format!(
            "GET /admin/v1/documents/not-hex/scopes HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {admin_tok}\r\n\r\n"
        ),
    )
    .await;
    assert_eq!(st, 400);
    let (st, _, _) = raw_http(
        ops_addr,
        &format!(
            "DELETE /admin/v1/documents/{}?mode=bogus HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {admin_tok}\r\n\r\n",
            doc_a.to_hex()
        ),
    )
    .await;
    assert_eq!(st, 400);

    // 200 GET /admin/v1/documents/{doc_a}/scopes returns sorted deduped union [s1, s2, s3_loaded_empty].
    let (st, _, body) = raw_http(
        ops_addr,
        &format!(
            "GET /admin/v1/documents/{}/scopes HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {admin_tok}\r\n\r\n",
            doc_a.to_hex()
        ),
    )
    .await;
    assert_eq!(st, 200, "body: {body}");
    let listed: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(listed["document_id"], doc_a.to_hex());
    assert_eq!(
        listed["scopes"],
        serde_json::json!([s1.to_hex(), s2.to_hex(), s3_loaded_empty.to_hex()])
    );

    // 200 DELETE /admin/v1/documents/{doc_a} (default mode=tombstone) purges all 3 scopes,
    // evicts ws_s3, leaves doc_b intact!
    let (st, _, body) = raw_http(
        ops_addr,
        &format!(
            "DELETE /admin/v1/documents/{} HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {admin_tok}\r\n\r\n",
            doc_a.to_hex()
        ),
    )
    .await;
    assert_eq!(st, 200, "body: {body}");
    let purged: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(purged["document_id"], doc_a.to_hex());
    assert_eq!(
        purged["purged_scopes"],
        serde_json::json!([s1.to_hex(), s2.to_hex(), s3_loaded_empty.to_hex()])
    );
    assert_eq!(purged["deleted_changes"], 2);
    assert_eq!(purged["deleted_snapshots"], 0);
    assert_eq!(purged["tombstoned"], true);

    // After purge, GET scopes for doc_a is empty and doc_b is untouched.
    let (st, _, body) = raw_http(
        ops_addr,
        &format!(
            "GET /admin/v1/documents/{}/scopes HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {admin_tok}\r\n\r\n",
            doc_a.to_hex()
        ),
    )
    .await;
    assert_eq!(st, 200);
    let after: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(after["scopes"], serde_json::json!([]));
    assert_eq!(provider.list_scopes(doc_b).unwrap(), vec![sb]);

    drop(ws_s3);
    let _ = stop_ops.send(true);
    let _ = handle_ops.await;
    ws_task.abort();

    // --- Part 2: Single-room WebSocketRelay ---
    let sp = MemoryProvider::default();
    let sdoc = doc_id(0x71);
    let sscope = scope_id(0x11);
    let room = RelayRoom::recover(
        sp.clone(),
        sdoc,
        sscope,
        actor_id(0xfe),
        RelayRoomConfig::default(),
    )
    .unwrap();
    let single_relay = WebSocketRelay::new(room);
    let single_ops_tcp = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let single_ops_addr = single_ops_tcp.local_addr().unwrap();
    let (stop_single, handle_single) = single_relay.spawn_ops_server(
        single_ops_tcp,
        OpsServerConfig {
            admin_bearer_token: Some(admin_tok.into()),
            ..OpsServerConfig::default()
        },
    );
    // Loaded single room appears in GET scopes even with 0 durable changes.
    let (st, _, body) = raw_http(
        single_ops_addr,
        &format!(
            "GET /admin/v1/documents/{}/scopes HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {admin_tok}\r\n\r\n",
            sdoc.to_hex()
        ),
    )
    .await;
    assert_eq!(st, 200);
    let single_listed: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(
        single_listed["scopes"],
        serde_json::json!([sscope.to_hex()])
    );

    // DELETE with ?mode=hard-delete purges single room and sets tombstoned=false.
    let (st, _, body) = raw_http(
        single_ops_addr,
        &format!(
            "DELETE /admin/v1/documents/{}?mode=hard-delete HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {admin_tok}\r\n\r\n",
            sdoc.to_hex()
        ),
    )
    .await;
    assert_eq!(st, 200, "body: {body}");
    let single_purged: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(single_purged["document_id"], sdoc.to_hex());
    assert_eq!(
        single_purged["purged_scopes"],
        serde_json::json!([sscope.to_hex()])
    );
    assert_eq!(single_purged["tombstoned"], false);

    let (st, _, body) = raw_http(
        single_ops_addr,
        &format!(
            "GET /admin/v1/documents/{}/scopes HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {admin_tok}\r\n\r\n",
            sdoc.to_hex()
        ),
    )
    .await;
    assert_eq!(st, 200);
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(&body).unwrap()["scopes"],
        serde_json::json!([])
    );

    let _ = stop_single.send(true);
    let _ = handle_single.await;
}

#[test]
fn item_15e_cli_list_scopes_and_purge_document_with_lease_guard() {
    let dir = temp_dir("cli-doc-purge");
    let doc_a = doc_id(0x81);
    let doc_b = doc_id(0x82);
    let s1 = scope_id(0x10);
    let s2 = scope_id(0x20);
    let sb = scope_id(0x30);

    {
        let fs = FileSystemProvider::open(&dir).unwrap();
        for (doc, scp, txt) in [
            (doc_a, s1, "alpha"),
            (doc_a, s2, "beta"),
            (doc_b, sb, "untouched"),
        ] {
            let mut rt = DocumentRuntime::new(doc, scp, actor_id(1));
            let (_tid, ch) = seed_text_change(&mut rt, txt);
            let mut room = RelayRoom::recover(
                fs.clone(),
                doc,
                scp,
                actor_id(0xfe),
                RelayRoomConfig::default(),
            )
            .unwrap();
            room.submit_changes(&[ch]).unwrap();
        }
    }

    let bin_owned = std::env::var("ARCA9_RELAY_BIN")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| env!("CARGO_BIN_EXE_arca9-relay").to_owned());
    let bin = bin_owned.as_str();
    let data_dir = dir.to_str().unwrap();

    // 1. `arca9-relay list-scopes` prints sorted scopes JSON.
    let list_out = Command::new(bin)
        .args([
            "list-scopes",
            "--provider",
            "filesystem",
            "--data-dir",
            data_dir,
            "--document-id",
            &doc_a.to_hex(),
        ])
        .output()
        .unwrap();
    assert!(
        list_out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&list_out.stderr)
    );
    let list_json: serde_json::Value =
        serde_json::from_slice(&list_out.stdout).expect("valid JSON");
    assert_eq!(list_json["document_id"], doc_a.to_hex());
    assert_eq!(
        list_json["scopes"],
        serde_json::json!([s1.to_hex(), s2.to_hex()])
    );

    // 2. Acquire active room lease on s2 ONLY -> `purge-document` without --force MUST fail
    //    non-zero BEFORE deleting s1 (zero partial purge)!
    {
        let fs = FileSystemProvider::open(&dir).unwrap();
        fs.acquire_room_lease(doc_a, s2, RoomLeaseOwnerId::from_bytes([0xaa; 16]), 60)
            .unwrap();
    }
    let refused = Command::new(bin)
        .args([
            "purge-document",
            "--provider",
            "filesystem",
            "--data-dir",
            data_dir,
            "--document-id",
            &doc_a.to_hex(),
        ])
        .output()
        .unwrap();
    assert!(
        !refused.status.success(),
        "purge-document must refuse active lease without --force"
    );
    {
        let fs = FileSystemProvider::open(&dir).unwrap();
        assert_eq!(
            fs.list_scopes(doc_a).unwrap(),
            vec![s1, s2],
            "s1 must NOT be deleted when s2 has an active lease"
        );
    }

    // 3. With --force, `purge-document` purges both s1 and s2 and prints aggregate JSON.
    let forced = Command::new(bin)
        .args([
            "purge-document",
            "--provider",
            "filesystem",
            "--data-dir",
            data_dir,
            "--document-id",
            &doc_a.to_hex(),
            "--mode",
            "tombstone",
            "--force",
        ])
        .output()
        .unwrap();
    assert!(
        forced.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&forced.stderr)
    );
    let purge_json: serde_json::Value = serde_json::from_slice(&forced.stdout).expect("valid JSON");
    assert_eq!(purge_json["document_id"], doc_a.to_hex());
    assert_eq!(
        purge_json["purged_scopes"],
        serde_json::json!([s1.to_hex(), s2.to_hex()])
    );
    assert_eq!(purge_json["deleted_changes"], 2);
    assert_eq!(purge_json["deleted_snapshots"], 0);
    assert_eq!(purge_json["tombstoned"], true);

    {
        let fs = FileSystemProvider::open(&dir).unwrap();
        assert!(fs.list_scopes(doc_a).unwrap().is_empty());
        assert_eq!(fs.list_scopes(doc_b).unwrap(), vec![sb]);
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test]
async fn item_15f_startup_security_warnings_to_stderr_leave_stdout_clean() {
    let bin_owned = std::env::var("ARCA9_RELAY_BIN")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| env!("CARGO_BIN_EXE_arca9-relay").to_owned());
    let bin = bin_owned.as_str();
    let mut child = Command::new(bin)
        .args(["--bind", "127.0.0.1:0", "--ops-bind", "127.0.0.1:0"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();

    let stdout = child.stdout.take().unwrap();
    let mut reader = BufReader::new(stdout);
    let mut stdout_lines = Vec::new();
    for _ in 0..2 {
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        stdout_lines.push(line);
    }
    assert!(
        stdout_lines
            .iter()
            .any(|l| l.starts_with("ARCA9_OPS_LISTENING http://")),
        "missing ARCA9_OPS_LISTENING on stdout: {stdout_lines:?}"
    );
    assert!(
        stdout_lines
            .iter()
            .any(|l| l.starts_with("ARCANINE_RELAY_LISTENING ws://")),
        "missing ARCANINE_RELAY_LISTENING on stdout: {stdout_lines:?}"
    );
    assert!(
        stdout_lines.iter().all(|l| !l.contains("WARNING")),
        "stdout must stay clean of warnings: {stdout_lines:?}"
    );

    let ops_url = stdout_lines
        .iter()
        .find_map(|l| l.strip_prefix("ARCA9_OPS_LISTENING "))
        .map(str::trim)
        .expect("ops url");
    let ops_addr: std::net::SocketAddr = ops_url
        .strip_prefix("http://")
        .expect("http prefix")
        .parse()
        .expect("ops addr");
    // Item 16: without --ops-bearer-token-env or --allow-unauthenticated-metrics, /metrics MUST fail closed (403).
    let (metrics_status, _, metrics_body) =
        raw_http(ops_addr, "GET /metrics HTTP/1.1\r\nHost: localhost\r\n\r\n").await;
    assert_eq!(
        metrics_status, 403,
        "expected /metrics to fail closed with 403 without token or opt-in flag, got {metrics_status}: {metrics_body}"
    );
    assert!(metrics_body.contains("ops_disabled"));

    #[cfg(unix)]
    {
        let pid = child.id().to_string();
        let _ = Command::new("kill").args(["-TERM", &pid]).status();
    }
    let output = child.wait_with_output().unwrap();
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(
        stderr.contains("WARNING:")
            && stderr.contains("structural")
            && stderr.contains("--require-auth"),
        "expected unauthenticated startup WARNING on stderr, got:\n{stderr}"
    );

    // With explicit --allow-unauthenticated-metrics, /metrics returns 200 and emits startup WARNING.
    let mut child2 = Command::new(bin)
        .args([
            "--bind",
            "127.0.0.1:0",
            "--ops-bind",
            "127.0.0.1:0",
            "--allow-unauthenticated-metrics",
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let stdout2 = child2.stdout.take().unwrap();
    let mut reader2 = BufReader::new(stdout2);
    let mut stdout2_lines = Vec::new();
    for _ in 0..2 {
        let mut line = String::new();
        reader2.read_line(&mut line).unwrap();
        stdout2_lines.push(line);
    }
    let ops_url2 = stdout2_lines
        .iter()
        .find_map(|l| l.strip_prefix("ARCA9_OPS_LISTENING "))
        .map(str::trim)
        .expect("ops url 2");
    let ops_addr2: std::net::SocketAddr = ops_url2
        .strip_prefix("http://")
        .expect("http prefix")
        .parse()
        .expect("ops addr 2");
    let (metrics_status2, _, metrics_body2) = raw_http(
        ops_addr2,
        "GET /metrics HTTP/1.1\r\nHost: localhost\r\n\r\n",
    )
    .await;
    assert_eq!(metrics_status2, 200, "body: {metrics_body2}");
    assert!(metrics_body2.contains("arca9_"));
    #[cfg(unix)]
    {
        let pid = child2.id().to_string();
        let _ = Command::new("kill").args(["-TERM", &pid]).status();
    }
    let output2 = child2.wait_with_output().unwrap();
    let stderr2 = String::from_utf8_lossy(&output2.stderr);
    assert!(
        stderr2.contains("--ops-bearer-token-env") && stderr2.contains("/metrics"),
        "expected unauthenticated /metrics startup WARNING on stderr, got:\n{stderr2}"
    );
}
