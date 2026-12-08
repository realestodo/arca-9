use std::io::{BufRead, BufReader};
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use collab_history::{
    encode_host_command, encode_host_step, encode_read_query, HostCommand, ReadQuery,
};
use collab_provider::MemoryProvider;
use collab_relay::{RelayRoom, RelayRoomConfig, SealPolicy};
use collab_runtime::DocumentRuntime;
use collab_types::{
    ActorId, Command as RuntimeCommand, CommentId, CommentStatus, ComponentRegistryHash,
    ComponentRegistryIdentity, CreatedIdentity, DocumentId, MetadataValue, ScopeId, TextId,
    TransactionMetadata,
};
use collab_ws::auth::{
    current_unix_secs, sign_room_ticket_ed25519, sign_room_ticket_hs256, RoomTicketClaims,
    RoomTicketVerifier, TicketPermissions, VerificationKey, ARCANINE_TICKET_SUBPROTOCOL_PREFIX,
    ARCANINE_WS_SUBPROTOCOL,
};
use collab_ws::{
    CatchUpMode, FramePayload, FrameType, MultiRoomRelayConfig, MultiRoomWebSocketRelay,
    WebSocketRelay, WireFrame, DEFAULT_MAX_FRAME_BYTES,
};
use futures_util::{SinkExt, StreamExt};
use ring::rand::SystemRandom;
use ring::signature::{Ed25519KeyPair, KeyPair};
use tokio::net::TcpListener;
use tokio::sync::oneshot;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::{HeaderValue, StatusCode};
use tokio_tungstenite::tungstenite::{Error as WsError, Message};
use tokio_tungstenite::{connect_async, MaybeTlsStream, WebSocketStream};

type ClientWs = WebSocketStream<MaybeTlsStream<tokio::net::TcpStream>>;

const TEST_HS256_SECRET: &[u8] = b"arcanine-test-hs256-secret-key-at-least-32-bytes!";

fn official_registry() -> ComponentRegistryIdentity {
    ComponentRegistryIdentity {
        hash: ComponentRegistryHash::from_bytes(collab_snapshot::kernel::official_registry_sha256()),
    }
}

fn doc_a() -> DocumentId {
    DocumentId::from_bytes([0xaa; 16])
}

fn scope_a() -> ScopeId {
    ScopeId::from_bytes([0x11; 16])
}

fn doc_b() -> DocumentId {
    DocumentId::from_bytes([0xbb; 16])
}

fn scope_b() -> ScopeId {
    ScopeId::from_bytes([0x22; 16])
}

fn mint_hs256(doc: DocumentId, scope: ScopeId, perms: TicketPermissions, exp: u64) -> String {
    let claims = RoomTicketClaims {
        subject: "test-user".into(),
        document_id: doc,
        scope_id: scope,
        permissions: perms,
        expires_at: exp,
        not_before: None,
        issued_at: None,
        issuer: Some("https://auth.test".into()),
        audience: Some("arcanine-relay".into()),
        token_id: Some("jti-test".into()),
        acting_for: None,
        origin: None,
        allowed_origins: None,
        feed_scope: None,
    };
    sign_room_ticket_hs256(&claims, TEST_HS256_SECRET, Some("k-hs")).unwrap()
}

fn default_hs256_verifier() -> Arc<RoomTicketVerifier> {
    Arc::new(
        RoomTicketVerifier::new(vec![VerificationKey::hs256(
            Some("k-hs".into()),
            TEST_HS256_SECRET.to_vec(),
        )
        .unwrap()])
        .unwrap()
        .with_issuer("https://auth.test")
        .with_audience("arcanine-relay")
        .with_clock_skew_secs(30)
        .unwrap(),
    )
}

async fn spawn_single_room(
    doc: DocumentId,
    scope: ScopeId,
    verifier: Arc<RoomTicketVerifier>,
    seal_policy: SealPolicy,
) -> (
    String,
    WebSocketRelay<MemoryProvider>,
    tokio::task::JoinHandle<()>,
) {
    let room_cfg = RelayRoomConfig {
        seal_policy,
        ..RelayRoomConfig::default()
    };
    let room = RelayRoom::recover(
        MemoryProvider::default(),
        doc,
        scope,
        ActorId::from_bytes([0xfe; 16]),
        room_cfg,
    )
    .unwrap();
    let relay = WebSocketRelay::new(room).with_auth_verifier(verifier);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let relay_clone = relay.clone();
    let handle = tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let r = relay_clone.clone();
            tokio::spawn(async move {
                let _ = r.accept_socket(stream).await;
            });
        }
    });
    (format!("ws://{addr}"), relay, handle)
}

async fn spawn_multi_room(
    verifier: Arc<RoomTicketVerifier>,
    seal_policy: SealPolicy,
) -> (
    String,
    MultiRoomWebSocketRelay<MemoryProvider>,
    tokio::task::JoinHandle<()>,
) {
    let config = MultiRoomRelayConfig {
        room_config: RelayRoomConfig {
            seal_policy,
            ..RelayRoomConfig::default()
        },
        auth_verifier: Some(verifier),
        ..MultiRoomRelayConfig::default()
    };
    let relay = MultiRoomWebSocketRelay::new(MemoryProvider::default(), config);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let relay_clone = relay.clone();
    let handle = tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let r = relay_clone.clone();
            tokio::spawn(async move {
                let _ = r.accept_socket(stream).await;
            });
        }
    });
    (format!("ws://{addr}"), relay, handle)
}

async fn connect_with_bearer(
    url: &str,
    ticket: &str,
) -> Result<
    (
        ClientWs,
        tokio_tungstenite::tungstenite::handshake::client::Response,
    ),
    Box<WsError>,
> {
    let mut req = url.into_client_request().unwrap();
    req.headers_mut().insert(
        "Authorization",
        HeaderValue::from_str(&format!("Bearer {ticket}")).unwrap(),
    );
    connect_async(req).await.map_err(Box::new)
}

async fn connect_with_subprotocol(
    url: &str,
    protocols: &str,
) -> Result<
    (
        ClientWs,
        tokio_tungstenite::tungstenite::handshake::client::Response,
    ),
    Box<WsError>,
> {
    let mut req = url.into_client_request().unwrap();
    req.headers_mut().insert(
        "Sec-WebSocket-Protocol",
        HeaderValue::from_str(protocols).unwrap(),
    );
    connect_async(req).await.map_err(Box::new)
}

async fn send_frame(ws: &mut ClientWs, frame: &WireFrame) {
    ws.send(Message::Binary(frame.encode().unwrap()))
        .await
        .unwrap();
}

async fn recv_frame(ws: &mut ClientWs) -> WireFrame {
    let msg = tokio::time::timeout(Duration::from_secs(5), ws.next())
        .await
        .expect("timed out waiting for frame")
        .expect("stream closed unexpectedly")
        .expect("ws read error");
    match msg {
        Message::Binary(bytes) => WireFrame::decode(&bytes).unwrap(),
        other => panic!("expected Binary WireFrame, got {other:?}"),
    }
}

fn assert_http_401_no_token_leak(err: WsError, forbidden_substring: Option<&str>) {
    match err {
        WsError::Http(resp) => {
            assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
            if let Some(secret) = forbidden_substring {
                for (_, v) in resp.headers() {
                    let s = v.to_str().unwrap_or("");
                    assert!(
                        !s.contains(secret),
                        "401 response header leaked token material!"
                    );
                }
                if let Some(body) = resp.body() {
                    let body_str = String::from_utf8_lossy(body);
                    assert!(
                        !body_str.contains(secret),
                        "401 response body leaked token material!"
                    );
                }
            }
        }
        other => panic!("expected HTTP 401 rejection, got {other:?}"),
    }
}

#[tokio::test]
async fn single_room_upgrade_enforces_401_dual_carriers_and_never_echoes_ticket() {
    let verifier = default_hs256_verifier();
    let (url, _relay, handle) =
        spawn_single_room(doc_a(), scope_a(), verifier, SealPolicy::Anytime).await;

    let now = current_unix_secs();
    let valid_ticket = mint_hs256(
        doc_a(),
        scope_a(),
        TicketPermissions {
            read: true,
            write: true,
            ..Default::default()
        },
        now + 120,
    );
    let expired_ticket = mint_hs256(
        doc_a(),
        scope_a(),
        TicketPermissions {
            read: true,
            ..Default::default()
        },
        now.saturating_sub(60),
    );

    // 1. Missing ticket -> HTTP 401
    let err = connect_async(&url).await.unwrap_err();
    assert_http_401_no_token_leak(err, None);

    // 2. Query string ticket -> NEVER accepted -> HTTP 401
    let err = connect_async(format!("{url}/?ticket={valid_ticket}"))
        .await
        .unwrap_err();
    assert_http_401_no_token_leak(err, Some(&valid_ticket));

    // 3. Expired ticket -> HTTP 401 with zero token leak
    let err = connect_with_bearer(&url, &expired_ticket)
        .await
        .unwrap_err();
    assert_http_401_no_token_leak(*err, Some(&expired_ticket));

    // 4. Conflicting dual carriers -> HTTP 401
    let mut conflict_req = url.as_str().into_client_request().unwrap();
    conflict_req.headers_mut().insert(
        "Authorization",
        HeaderValue::from_str(&format!("Bearer {valid_ticket}")).unwrap(),
    );
    conflict_req.headers_mut().insert(
        "Sec-WebSocket-Protocol",
        HeaderValue::from_str(&format!(
            "{ARCANINE_WS_SUBPROTOCOL}, {ARCANINE_TICKET_SUBPROTOCOL_PREFIX}{expired_ticket}"
        ))
        .unwrap(),
    );
    let err = connect_async(conflict_req).await.unwrap_err();
    assert_http_401_no_token_leak(err, Some(&valid_ticket));

    // 5. Valid Bearer ticket -> 101 upgrade succeeds
    let (mut ws_bearer, resp_bearer) = connect_with_bearer(&url, &valid_ticket).await.unwrap();
    assert_eq!(resp_bearer.status(), StatusCode::SWITCHING_PROTOCOLS);
    assert!(resp_bearer
        .headers()
        .get("Sec-WebSocket-Protocol")
        .is_none());
    let _ = ws_bearer.close(None).await;

    // 6. Valid Sec-WebSocket-Protocol carrier -> 101 echoes ONLY "arcanine.v4", NEVER ticket!
    let proto_header =
        format!("{ARCANINE_WS_SUBPROTOCOL}, {ARCANINE_TICKET_SUBPROTOCOL_PREFIX}{valid_ticket}");
    let (mut ws_proto, resp_proto) = connect_with_subprotocol(&url, &proto_header).await.unwrap();
    assert_eq!(resp_proto.status(), StatusCode::SWITCHING_PROTOCOLS);
    let echoed = resp_proto
        .headers()
        .get("Sec-WebSocket-Protocol")
        .expect("expected echoed arcanine.v4 subprotocol")
        .to_str()
        .unwrap();
    assert_eq!(echoed, ARCANINE_WS_SUBPROTOCOL);
    assert!(!echoed.contains(&valid_ticket));
    assert!(!echoed.contains(ARCANINE_TICKET_SUBPROTOCOL_PREFIX));
    let _ = ws_proto.close(None).await;

    handle.abort();
}

#[tokio::test]
async fn single_room_enforces_tenant_isolation_and_read_write_comment_seal_presence_permissions() {
    let verifier = default_hs256_verifier();
    let (url, relay, handle) =
        spawn_single_room(doc_a(), scope_a(), verifier, SealPolicy::Anytime).await;
    let now = current_unix_secs();

    // Seed room with a root text via a valid writer ticket so comment & read tests have a text_id.
    let writer_ticket = mint_hs256(
        doc_a(),
        scope_a(),
        TicketPermissions {
            read: true,
            write: true,
            ..Default::default()
        },
        now + 300,
    );
    let (mut writer_ws, _) = connect_with_bearer(&url, &writer_ticket).await.unwrap();
    let open = WireFrame::client_open(doc_a(), scope_a(), 1, DEFAULT_MAX_FRAME_BYTES as u64, true);
    send_frame(&mut writer_ws, &open).await;
    let server_open = recv_frame(&mut writer_ws).await;
    assert_eq!(server_open.frame_type, FrameType::ServerOpen);
    let writer_session = server_open.session_id;

    let create_root_cmd = encode_host_step(&RuntimeCommand::CreateRootText).unwrap();
    send_frame(
        &mut writer_ws,
        &WireFrame::command_execute(
            writer_session,
            doc_a(),
            scope_a(),
            2,
            create_root_cmd,
            false,
            None,
        ),
    )
    .await;
    let create_resp = recv_frame(&mut writer_ws).await;
    let FramePayload::CommandResponse(cmd_resp) = create_resp.payload else {
        panic!("expected CommandResponse, got {:?}", create_resp.payload);
    };
    let created = collab_history::decode_created_identities(&cmd_resp.created).unwrap();
    let text_id = match created.as_slice() {
        [CreatedIdentity::RootText(id)] => *id,
        other => panic!("expected RootText, got {other:?}"),
    };
    let seed_text_cmd = encode_host_step(&RuntimeCommand::InsertText {
        text_id,
        scalar_index: 0,
        text: "hello world".into(),
    })
    .unwrap();
    send_frame(
        &mut writer_ws,
        &WireFrame::command_execute(
            writer_session,
            doc_a(),
            scope_a(),
            3,
            seed_text_cmd,
            false,
            None,
        ),
    )
    .await;
    let FramePayload::CommandResponse(seed_resp) = recv_frame(&mut writer_ws).await.payload else {
        panic!("expected CommandResponse seeding text");
    };
    let seeded_hash = seed_resp.state_hash;

    // 1. Cross-document / cross-scope tenant isolation on single-room relay
    let wrong_doc_ticket = mint_hs256(
        doc_b(),
        scope_b(),
        TicketPermissions {
            read: true,
            write: true,
            ..Default::default()
        },
        now + 300,
    );
    let (mut bad_ws, _) = connect_with_bearer(&url, &wrong_doc_ticket).await.unwrap();
    send_frame(
        &mut bad_ws,
        &WireFrame::client_open(doc_a(), scope_a(), 1, DEFAULT_MAX_FRAME_BYTES as u64, false),
    )
    .await;
    let nack = recv_frame(&mut bad_ws).await;
    let FramePayload::Nack(n) = nack.payload else {
        panic!("expected Forbidden Nack, got {:?}", nack.payload);
    };
    assert_eq!(n.code, "Forbidden");
    let close = recv_frame(&mut bad_ws).await;
    assert_eq!(close.frame_type, FrameType::Close);

    // 2. Ticket lacking `read` permission (write-only) -> Forbidden + Close at handshake
    let write_only_ticket = mint_hs256(
        doc_a(),
        scope_a(),
        TicketPermissions {
            read: false,
            write: true,
            ..Default::default()
        },
        now + 300,
    );
    let (mut wo_ws, _) = connect_with_bearer(&url, &write_only_ticket).await.unwrap();
    send_frame(
        &mut wo_ws,
        &WireFrame::client_open(doc_a(), scope_a(), 1, DEFAULT_MAX_FRAME_BYTES as u64, false),
    )
    .await;
    let nack = recv_frame(&mut wo_ws).await;
    let FramePayload::Nack(n) = nack.payload else {
        panic!("expected Forbidden Nack, got {:?}", nack.payload);
    };
    assert_eq!(n.code, "Forbidden");
    let close = recv_frame(&mut wo_ws).await;
    assert_eq!(close.frame_type, FrameType::Close);

    // 3. Read-only ticket: can ReadRequest & VersionSummary, CANNOT ChangeBatch, CommandRequest, SealRequest, or spoof PresenceUpdate
    let read_only_ticket = mint_hs256(
        doc_a(),
        scope_a(),
        TicketPermissions {
            read: true,
            ..Default::default()
        },
        now + 300,
    );
    // 3a. Thin read-only session
    let (mut ro_thin, _) = connect_with_bearer(&url, &read_only_ticket).await.unwrap();
    send_frame(
        &mut ro_thin,
        &WireFrame::client_open(doc_a(), scope_a(), 1, DEFAULT_MAX_FRAME_BYTES as u64, true),
    )
    .await;
    let ro_open = recv_frame(&mut ro_thin).await;
    assert_eq!(ro_open.frame_type, FrameType::ServerOpen);
    let ro_session = ro_open.session_id;

    // ReadRequest succeeds
    send_frame(
        &mut ro_thin,
        &WireFrame::read_query(
            ro_session,
            doc_a(),
            scope_a(),
            2,
            encode_read_query(&ReadQuery::RootTexts).unwrap(),
        ),
    )
    .await;
    let read_resp = recv_frame(&mut ro_thin).await;
    assert_eq!(read_resp.frame_type, FrameType::ReadResponse);

    // Mutating CommandRequest rejected with Forbidden
    let insert_cmd = encode_host_step(&RuntimeCommand::InsertText {
        text_id,
        scalar_index: 0,
        text: "hacked ".into(),
    })
    .unwrap();
    send_frame(
        &mut ro_thin,
        &WireFrame::command_execute(ro_session, doc_a(), scope_a(), 3, insert_cmd, false, None),
    )
    .await;
    let cmd_nack = recv_frame(&mut ro_thin).await;
    let FramePayload::Nack(n) = cmd_nack.payload else {
        panic!("expected Forbidden Nack on read-only CommandRequest");
    };
    assert_eq!(n.code, "Forbidden");

    // SealRequest rejected with Forbidden
    send_frame(
        &mut ro_thin,
        &WireFrame::seal_request(ro_session, doc_a(), scope_a(), 4, doc_b(), scope_b()),
    )
    .await;
    let seal_nack = recv_frame(&mut ro_thin).await;
    let FramePayload::Nack(n) = seal_nack.payload else {
        panic!("expected Forbidden Nack on read-only SealRequest");
    };
    assert_eq!(n.code, "Forbidden");

    // PresenceUpdate silently dropped (not stored in relay.presence_for)
    send_frame(
        &mut ro_thin,
        &WireFrame::presence_update(ro_session, doc_a(), scope_a(), 1, b"cursor".to_vec()),
    )
    .await;
    // Ping roundtrip to flush processing
    send_frame(
        &mut ro_thin,
        &WireFrame::ping(ro_session, doc_a(), scope_a()),
    )
    .await;
    let pong = recv_frame(&mut ro_thin).await;
    assert_eq!(pong.frame_type, FrameType::Pong);
    assert!(
        relay.presence_for(ro_session).await.is_none(),
        "read-only session without presence permission must not store or broadcast presence"
    );

    // 3b. Embedded read-only session: can VersionSummary, CANNOT ChangeBatch
    let (mut ro_emb, _) = connect_with_bearer(&url, &read_only_ticket).await.unwrap();
    let ro_actor = ActorId::from_bytes([0x44; 16]);
    send_frame(
        &mut ro_emb,
        &WireFrame::client_hello(
            ro_actor,
            doc_a(),
            scope_a(),
            DEFAULT_MAX_FRAME_BYTES as u64,
            official_registry(),
        ),
    )
    .await;
    assert_eq!(
        recv_frame(&mut ro_emb).await.frame_type,
        FrameType::ServerHello
    );

    send_frame(
        &mut ro_emb,
        &WireFrame::version_summary(
            ro_actor,
            doc_a(),
            scope_a(),
            10,
            CatchUpMode::Auto,
            Vec::new(),
            Vec::new(),
        ),
    )
    .await;
    let catchup = recv_frame(&mut ro_emb).await;
    assert_eq!(catchup.frame_type, FrameType::CatchUpBatch);

    let mut rogue_rt = DocumentRuntime::new(doc_a(), scope_a(), ro_actor);
    let rogue_change = rogue_rt.seed_root_text("unauthorized").unwrap();
    send_frame(
        &mut ro_emb,
        &WireFrame::change_batch(
            ro_actor,
            doc_a(),
            scope_a(),
            11,
            vec![rogue_change.outbound_change],
        ),
    )
    .await;
    let batch_nack = recv_frame(&mut ro_emb).await;
    let FramePayload::Nack(n) = batch_nack.payload else {
        panic!("expected Forbidden Nack on read-only ChangeBatch");
    };
    assert_eq!(n.code, "Forbidden");

    // Verify ZERO durable state was mutated!
    send_frame(
        &mut ro_thin,
        &WireFrame::read_query(
            ro_session,
            doc_a(),
            scope_a(),
            5,
            encode_read_query(&ReadQuery::RootTexts).unwrap(),
        ),
    )
    .await;
    let FramePayload::ReadResponse(rr) = recv_frame(&mut ro_thin).await.payload else {
        panic!("expected ReadResponse");
    };
    assert_eq!(rr.state_hash, seeded_hash);

    // 4. Comment-only ticket (`read` + `comment`): allows CreateTextComment & AppendComment, rejects InsertText & mixed Transaction
    let comment_ticket = mint_hs256(
        doc_a(),
        scope_a(),
        TicketPermissions {
            read: true,
            comment: true,
            ..Default::default()
        },
        now + 300,
    );
    let (mut cm_ws, _) = connect_with_bearer(&url, &comment_ticket).await.unwrap();
    send_frame(
        &mut cm_ws,
        &WireFrame::client_open(doc_a(), scope_a(), 1, DEFAULT_MAX_FRAME_BYTES as u64, false),
    )
    .await;
    let cm_session = recv_frame(&mut cm_ws).await.session_id;

    // Allowed: CreateTextComment
    let add_comment = encode_host_step(&RuntimeCommand::CreateTextComment {
        text_id,
        start_scalar: 0,
        end_scalar: 5,
        body: "nice intro".into(),
        created_by: MetadataValue::Text("reviewer".into()),
        quoted_context: Some("hello".into()),
    })
    .unwrap();
    send_frame(
        &mut cm_ws,
        &WireFrame::command_execute(cm_session, doc_a(), scope_a(), 2, add_comment, false, None),
    )
    .await;
    let FramePayload::CommandResponse(add_resp) = recv_frame(&mut cm_ws).await.payload else {
        panic!("expected CommandResponse for comment-only CreateTextComment");
    };
    let comment_id: CommentId = match collab_history::decode_created_identities(&add_resp.created)
        .unwrap()
        .as_slice()
    {
        [CreatedIdentity::Comment(id)] => *id,
        other => panic!("expected Comment identity, got {other:?}"),
    };

    // Allowed: AppendComment (reply) + SetCommentStatus in a transaction
    let reply_and_resolve = encode_host_command(&HostCommand::Transaction(vec![
        RuntimeCommand::AppendComment {
            comment_id,
            body: "looks good".into(),
            author: MetadataValue::Text("reviewer".into()),
        },
        RuntimeCommand::SetCommentStatus {
            comment_id,
            status: CommentStatus::Resolved,
        },
    ]))
    .unwrap();
    send_frame(
        &mut cm_ws,
        &WireFrame::command_execute(
            cm_session,
            doc_a(),
            scope_a(),
            3,
            reply_and_resolve,
            false,
            None,
        ),
    )
    .await;
    let FramePayload::CommandResponse(reply_resp) = recv_frame(&mut cm_ws).await.payload else {
        panic!("expected CommandResponse for comment-only reply+status transaction");
    };
    let post_comment_hash = reply_resp.state_hash;

    // Rejected: InsertText on comment-only ticket
    let bad_insert = encode_host_step(&RuntimeCommand::InsertText {
        text_id,
        scalar_index: 0,
        text: "sneaky ".into(),
    })
    .unwrap();
    send_frame(
        &mut cm_ws,
        &WireFrame::command_execute(cm_session, doc_a(), scope_a(), 4, bad_insert, false, None),
    )
    .await;
    let FramePayload::Nack(n) = recv_frame(&mut cm_ws).await.payload else {
        panic!("expected Forbidden Nack on InsertText for comment-only ticket");
    };
    assert_eq!(n.code, "Forbidden");

    // Rejected: mixed transaction (AppendComment + InsertText) on comment-only ticket
    let mixed_tx = encode_host_command(&HostCommand::Transaction(vec![
        RuntimeCommand::AppendComment {
            comment_id,
            body: "cover".into(),
            author: MetadataValue::Text("reviewer".into()),
        },
        RuntimeCommand::InsertText {
            text_id,
            scalar_index: 0,
            text: "sneaky ".into(),
        },
    ]))
    .unwrap();
    send_frame(
        &mut cm_ws,
        &WireFrame::command_execute(cm_session, doc_a(), scope_a(), 5, mixed_tx, false, None),
    )
    .await;
    let FramePayload::Nack(n) = recv_frame(&mut cm_ws).await.payload else {
        panic!("expected Forbidden Nack on mixed transaction for comment-only ticket");
    };
    assert_eq!(n.code, "Forbidden");

    // Rejected: Undo on comment-only ticket
    send_frame(
        &mut cm_ws,
        &WireFrame::command_undo(cm_session, doc_a(), scope_a(), 6),
    )
    .await;
    let FramePayload::Nack(n) = recv_frame(&mut cm_ws).await.payload else {
        panic!("expected Forbidden Nack on Undo for comment-only ticket");
    };
    assert_eq!(n.code, "Forbidden");

    // Confirm state hash unchanged after rejected commands
    send_frame(
        &mut cm_ws,
        &WireFrame::read_query(
            cm_session,
            doc_a(),
            scope_a(),
            7,
            encode_read_query(&ReadQuery::RootTexts).unwrap(),
        ),
    )
    .await;
    let FramePayload::ReadResponse(rr) = recv_frame(&mut cm_ws).await.payload else {
        panic!("expected ReadResponse");
    };
    assert_eq!(rr.state_hash, post_comment_hash);

    // 5. Write ticket without `seal` CANNOT SealRequest
    // Drain any PatchPush frames queued on writer_ws first, then send SealRequest
    send_frame(
        &mut writer_ws,
        &WireFrame::seal_request(writer_session, doc_a(), scope_a(), 99, doc_b(), scope_b()),
    )
    .await;
    loop {
        let frame = recv_frame(&mut writer_ws).await;
        if frame.frame_type == FrameType::PatchPush {
            continue;
        }
        let FramePayload::Nack(n) = frame.payload else {
            panic!(
                "expected Forbidden Nack on write-without-seal SealRequest, got {:?}",
                frame.payload
            );
        };
        assert_eq!(n.code, "Forbidden");
        assert_eq!(frame.request_id, Some(99));
        break;
    }

    // 6. Ticket WITH `seal` CAN SealRequest into a successor scope of the same document
    let seal_ticket = mint_hs256(
        doc_a(),
        scope_a(),
        TicketPermissions {
            read: true,
            seal: true,
            ..Default::default()
        },
        now + 300,
    );
    let (mut seal_ws, _) = connect_with_bearer(&url, &seal_ticket).await.unwrap();
    send_frame(
        &mut seal_ws,
        &WireFrame::client_open(doc_a(), scope_a(), 1, DEFAULT_MAX_FRAME_BYTES as u64, false),
    )
    .await;
    let seal_session = recv_frame(&mut seal_ws).await.session_id;
    send_frame(
        &mut seal_ws,
        &WireFrame::seal_request(seal_session, doc_a(), scope_a(), 2, doc_a(), scope_b()),
    )
    .await;
    let seal_resp = recv_frame(&mut seal_ws).await;
    assert_eq!(seal_resp.frame_type, FrameType::ScopeLineage);

    handle.abort();
}

#[tokio::test]
async fn mid_session_expiration_returns_token_expired_without_mutating_state() {
    let verifier = Arc::new(
        RoomTicketVerifier::new(vec![VerificationKey::hs256(
            Some("k-hs".into()),
            TEST_HS256_SECRET.to_vec(),
        )
        .unwrap()])
        .unwrap()
        .with_issuer("https://auth.test")
        .with_audience("arcanine-relay")
        .with_clock_skew_secs(0)
        .unwrap(),
    );
    let (url, _relay, handle) =
        spawn_single_room(doc_a(), scope_a(), verifier, SealPolicy::Anytime).await;

    let exp = current_unix_secs() + 1;
    let short_ticket = mint_hs256(
        doc_a(),
        scope_a(),
        TicketPermissions {
            read: true,
            write: true,
            ..Default::default()
        },
        exp,
    );

    let (mut ws, _) = connect_with_bearer(&url, &short_ticket).await.unwrap();
    let actor = ActorId::from_bytes([0x55; 16]);
    send_frame(
        &mut ws,
        &WireFrame::client_hello(
            actor,
            doc_a(),
            scope_a(),
            DEFAULT_MAX_FRAME_BYTES as u64,
            official_registry(),
        ),
    )
    .await;
    assert_eq!(recv_frame(&mut ws).await.frame_type, FrameType::ServerHello);

    let mut author =
        DocumentRuntime::new(doc_a(), scope_a(), actor).with_principal_id(Some("test-user".into()));
    let c1 = author.seed_root_text("first ").unwrap();
    let text_id: TextId = match c1.created.as_slice() {
        [CreatedIdentity::RootText(id)] => *id,
        other => panic!("expected RootText, got {other:?}"),
    };
    let c2 = author
        .transact(
            TransactionMetadata::default(),
            &[RuntimeCommand::InsertText {
                text_id,
                scalar_index: 6,
                text: "second".into(),
            }],
        )
        .unwrap();

    // First ChangeBatch BEFORE expiration succeeds!
    send_frame(
        &mut ws,
        &WireFrame::change_batch(actor, doc_a(), scope_a(), 1, vec![c1.outbound_change]),
    )
    .await;
    assert_eq!(recv_frame(&mut ws).await.frame_type, FrameType::Ack);

    // Wait until wall clock strictly exceeds exp (with clock_skew_secs == 0).
    let deadline = tokio::time::Instant::now() + Duration::from_secs(4);
    while current_unix_secs() <= exp {
        assert!(
            tokio::time::Instant::now() < deadline,
            "timed out waiting for ticket expiration"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    // Second ChangeBatch AFTER expiration MUST fail with TokenExpired and session closes!
    let _ = ws
        .send(Message::Binary(
            WireFrame::change_batch(actor, doc_a(), scope_a(), 2, vec![c2.outbound_change])
                .encode()
                .unwrap(),
        ))
        .await;
    let nack = recv_frame(&mut ws).await;
    let FramePayload::Nack(n) = nack.payload else {
        panic!("expected TokenExpired Nack, got {:?}", nack.payload);
    };
    assert_eq!(n.code, "TokenExpired");
    assert!(!n.diagnostic.contains(&short_ticket));
    assert_eq!(recv_frame(&mut ws).await.frame_type, FrameType::Close);

    // Also verify thin session mid-session expiration delivers TokenExpired + Close without mutating
    let exp_thin = current_unix_secs() + 1;
    let short_thin_ticket = mint_hs256(
        doc_a(),
        scope_a(),
        TicketPermissions {
            read: true,
            write: true,
            seal: true,
            ..Default::default()
        },
        exp_thin,
    );
    let (mut thin_ws, _) = connect_with_bearer(&url, &short_thin_ticket).await.unwrap();
    send_frame(
        &mut thin_ws,
        &WireFrame::client_open(doc_a(), scope_a(), 1, DEFAULT_MAX_FRAME_BYTES as u64, false),
    )
    .await;
    let thin_session = recv_frame(&mut thin_ws).await.session_id;

    let deadline2 = tokio::time::Instant::now() + Duration::from_secs(4);
    while current_unix_secs() <= exp_thin {
        assert!(
            tokio::time::Instant::now() < deadline2,
            "timed out waiting for thin ticket expiration"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }

    let insert_after_exp = encode_host_step(&RuntimeCommand::InsertText {
        text_id,
        scalar_index: 0,
        text: "late".into(),
    })
    .unwrap();
    let _ = thin_ws
        .send(Message::Binary(
            WireFrame::command_execute(
                thin_session,
                doc_a(),
                scope_a(),
                2,
                insert_after_exp,
                false,
                None,
            )
            .encode()
            .unwrap(),
        ))
        .await;
    let FramePayload::Nack(n) = recv_frame(&mut thin_ws).await.payload else {
        panic!("expected TokenExpired Nack on expired thin session");
    };
    assert_eq!(n.code, "TokenExpired");
    assert_eq!(recv_frame(&mut thin_ws).await.frame_type, FrameType::Close);

    handle.abort();
}

#[tokio::test]
async fn multi_room_relay_enforces_401_tenant_isolation_without_materializing_phantom_rooms() {
    let rng = SystemRandom::new();
    let pkcs8 = Ed25519KeyPair::generate_pkcs8(&rng).unwrap();
    let kp = Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).unwrap();
    let verifier = Arc::new(
        RoomTicketVerifier::new(vec![VerificationKey::ed25519(
            Some("ed-multi".into()),
            kp.public_key().as_ref().to_vec(),
        )
        .unwrap()])
        .unwrap(),
    );

    let (url, relay, handle) = spawn_multi_room(verifier, SealPolicy::Anytime).await;
    let now = current_unix_secs();

    // 1. Unauthenticated upgrade rejected with 401 and zero rooms loaded.
    let err = connect_async(&url).await.unwrap_err();
    assert_http_401_no_token_leak(err, None);
    assert_eq!(relay.loaded_room_count().await, 0);

    // 2. Valid Ed25519 ticket for (docA, scopeA) attempting to open (docB, scopeB)
    let ticket_a = sign_room_ticket_ed25519(
        &RoomTicketClaims {
            subject: "tenant-a".into(),
            document_id: doc_a(),
            scope_id: scope_a(),
            permissions: TicketPermissions {
                read: true,
                write: false,
                ..Default::default()
            },
            expires_at: now + 300,
            not_before: None,
            issued_at: None,
            issuer: None,
            audience: None,
            token_id: None,
            acting_for: None,
            origin: None,
            allowed_origins: None,
            feed_scope: None,
        },
        pkcs8.as_ref(),
        Some("ed-multi"),
    )
    .unwrap();

    let (mut ws_bad, resp) = connect_with_subprotocol(
        &url,
        &format!("{ARCANINE_WS_SUBPROTOCOL}, {ARCANINE_TICKET_SUBPROTOCOL_PREFIX}{ticket_a}"),
    )
    .await
    .unwrap();
    assert_eq!(
        resp.headers()
            .get("Sec-WebSocket-Protocol")
            .unwrap()
            .to_str()
            .unwrap(),
        ARCANINE_WS_SUBPROTOCOL
    );

    send_frame(
        &mut ws_bad,
        &WireFrame::client_open(doc_b(), scope_b(), 1, DEFAULT_MAX_FRAME_BYTES as u64, false),
    )
    .await;
    let FramePayload::Nack(n) = recv_frame(&mut ws_bad).await.payload else {
        panic!("expected Forbidden Nack for cross-tenant multi-room ClientOpen");
    };
    assert_eq!(n.code, "Forbidden");
    assert_eq!(recv_frame(&mut ws_bad).await.frame_type, FrameType::Close);
    assert_eq!(
        relay.loaded_room_count().await,
        0,
        "unauthorized ClientOpen must NOT materialize room (docB, scopeB)"
    );

    // 2b. Cross-tenant ClientHello on (docB, scopeB) also returns Forbidden + Close with zero rooms loaded!
    let (mut ws_bad_hello, _) = connect_with_bearer(&url, &ticket_a).await.unwrap();
    send_frame(
        &mut ws_bad_hello,
        &WireFrame::client_hello(
            ActorId::from_bytes([0x66; 16]),
            doc_b(),
            scope_b(),
            DEFAULT_MAX_FRAME_BYTES as u64,
            official_registry(),
        ),
    )
    .await;
    let FramePayload::Nack(n) = recv_frame(&mut ws_bad_hello).await.payload else {
        panic!("expected Forbidden Nack for cross-tenant multi-room ClientHello");
    };
    assert_eq!(n.code, "Forbidden");
    assert_eq!(
        recv_frame(&mut ws_bad_hello).await.frame_type,
        FrameType::Close
    );
    assert_eq!(
        relay.loaded_room_count().await,
        0,
        "unauthorized ClientHello must NOT materialize room (docB, scopeB)"
    );

    // 3. Same ticket opening its authorized (docA, scopeA) succeeds, and read-only blocks writes!
    let (mut ws_ok, _) = connect_with_bearer(&url, &ticket_a).await.unwrap();
    send_frame(
        &mut ws_ok,
        &WireFrame::client_open(doc_a(), scope_a(), 1, DEFAULT_MAX_FRAME_BYTES as u64, false),
    )
    .await;
    let open_resp = recv_frame(&mut ws_ok).await;
    assert_eq!(open_resp.frame_type, FrameType::ServerOpen);
    assert_eq!(relay.loaded_room_count().await, 1);

    let create_root = encode_host_step(&RuntimeCommand::CreateRootText).unwrap();
    send_frame(
        &mut ws_ok,
        &WireFrame::command_execute(
            open_resp.session_id,
            doc_a(),
            scope_a(),
            2,
            create_root,
            false,
            None,
        ),
    )
    .await;
    let FramePayload::Nack(n) = recv_frame(&mut ws_ok).await.payload else {
        panic!("expected Forbidden Nack on read-only multi-room CommandRequest");
    };
    assert_eq!(n.code, "Forbidden");

    handle.abort();
}

struct CliRelayGuard {
    child: Child,
}

impl Drop for CliRelayGuard {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[tokio::test]
async fn arca9_relay_cli_require_auth_fails_closed_and_enforces_hs256_env_key() {
    // 1. --require-auth without any key source MUST exit with code 2!
    let output = Command::new(env!("CARGO_BIN_EXE_arca9-relay"))
        .args(["--require-auth"])
        .output()
        .expect("failed to execute arca9-relay");
    assert_eq!(
        output.status.code(),
        Some(2),
        "expected exit code 2 when --require-auth is passed without keys, stderr={}",
        String::from_utf8_lossy(&output.stderr)
    );

    // 2. --multi-room --require-auth --auth-hs256-secret-env enforces live 401 and accepts signed ticket
    let secret_str = std::str::from_utf8(TEST_HS256_SECRET).unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_arca9-relay"))
        .args([
            "--multi-room",
            "--require-auth",
            "--auth-hs256-secret-env",
            "ARCANINE_TEST_RELAY_SECRET",
            "--auth-issuer",
            "https://auth.test",
            "--auth-audience",
            "arcanine-relay",
        ])
        .env("ARCANINE_TEST_RELAY_SECRET", secret_str)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("failed to spawn arca9-relay");
    let stdout = child.stdout.take().unwrap();
    let (tx, rx) = oneshot::channel();
    std::thread::spawn(move || {
        let reader = BufReader::new(stdout);
        let mut tx = Some(tx);
        for line in reader.lines().map_while(Result::ok) {
            assert!(
                !line.contains(secret_str),
                "relay stdout leaked secret material!"
            );
            if let Some(rest) = line.strip_prefix("ARCANINE_RELAY_LISTENING ") {
                if let Some(url) = rest.split_whitespace().next() {
                    if let Some(sender) = tx.take() {
                        let _ = sender.send(url.to_owned());
                    }
                }
            }
        }
    });
    let _guard = CliRelayGuard { child };
    let ws_url = tokio::time::timeout(Duration::from_secs(5), rx)
        .await
        .expect("timed out waiting for relay")
        .expect("relay exited prematurely");

    // Missing ticket -> HTTP 401
    let err = connect_async(&ws_url).await.unwrap_err();
    assert_http_401_no_token_leak(err, None);

    // Valid ticket (no kid, since env key has kid=None) -> 101 + ServerOpen succeeds
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let tok = sign_room_ticket_hs256(
        &RoomTicketClaims {
            subject: "cli-user".into(),
            document_id: doc_a(),
            scope_id: scope_a(),
            permissions: TicketPermissions {
                read: true,
                write: true,
                ..Default::default()
            },
            expires_at: now + 120,
            not_before: None,
            issued_at: None,
            issuer: Some("https://auth.test".into()),
            audience: Some("arcanine-relay".into()),
            token_id: None,
            acting_for: None,
            origin: None,
            allowed_origins: None,
            feed_scope: None,
        },
        TEST_HS256_SECRET,
        None,
    )
    .unwrap();
    let (mut ws, _) = connect_with_bearer(&ws_url, &tok).await.unwrap();
    send_frame(
        &mut ws,
        &WireFrame::client_open(doc_a(), scope_a(), 1, DEFAULT_MAX_FRAME_BYTES as u64, false),
    )
    .await;
    assert_eq!(recv_frame(&mut ws).await.frame_type, FrameType::ServerOpen);
}

#[tokio::test]
async fn single_room_cross_tenant_ticket_returns_forbidden_without_room_id_disclosure() {
    let verifier = default_hs256_verifier();
    let (url, _relay, handle) =
        spawn_single_room(doc_a(), scope_a(), verifier, SealPolicy::Anytime).await;
    let now = current_unix_secs();

    let ticket_b = mint_hs256(
        doc_b(),
        scope_b(),
        TicketPermissions {
            read: true,
            write: true,
            ..Default::default()
        },
        now + 300,
    );

    // 1. ClientOpen matching ticket_b (doc_b, scope_b) sent to single-room relay hosting (doc_a, scope_a)
    let (mut ws_open, _) = connect_with_bearer(&url, &ticket_b).await.unwrap();
    send_frame(
        &mut ws_open,
        &WireFrame::client_open(doc_b(), scope_b(), 1, DEFAULT_MAX_FRAME_BYTES as u64, false),
    )
    .await;
    let nack = recv_frame(&mut ws_open).await;
    assert_eq!(
        nack.document_id,
        doc_b(),
        "rejection must echo caller document_id, never disclose single-room document_id"
    );
    assert_eq!(
        nack.scope_id,
        Some(scope_b()),
        "rejection must echo caller scope_id, never disclose single-room scope_id"
    );
    let FramePayload::Nack(n) = nack.payload else {
        panic!("expected Forbidden Nack, got {:?}", nack.payload);
    };
    assert_eq!(n.code, "Forbidden");
    let close = recv_frame(&mut ws_open).await;
    assert_eq!(close.frame_type, FrameType::Close);
    assert_eq!(close.document_id, doc_b());
    assert_eq!(close.scope_id, Some(scope_b()));

    // 2. ClientHello matching ticket_b sent to single-room relay hosting (doc_a, scope_a)
    let (mut ws_hello, _) = connect_with_bearer(&url, &ticket_b).await.unwrap();
    send_frame(
        &mut ws_hello,
        &WireFrame::client_hello(
            ActorId::from_bytes([0x77; 16]),
            doc_b(),
            scope_b(),
            DEFAULT_MAX_FRAME_BYTES as u64,
            official_registry(),
        ),
    )
    .await;
    let nack = recv_frame(&mut ws_hello).await;
    assert_eq!(nack.document_id, doc_b());
    assert_eq!(nack.scope_id, Some(scope_b()));
    let FramePayload::Nack(n) = nack.payload else {
        panic!("expected Forbidden Nack, got {:?}", nack.payload);
    };
    assert_eq!(n.code, "Forbidden");
    let close = recv_frame(&mut ws_hello).await;
    assert_eq!(close.frame_type, FrameType::Close);
    assert_eq!(close.document_id, doc_b());
    assert_eq!(close.scope_id, Some(scope_b()));

    handle.abort();
}

#[tokio::test]
async fn seal_request_enforces_same_document_binding_without_probing_other_tenants() {
    let verifier = default_hs256_verifier();
    let (url, _relay, handle) = spawn_multi_room(verifier, SealPolicy::Anytime).await;
    let now = current_unix_secs();

    // Activate tenant B's room (doc_b, scope_b) so it occupies a slot in multi_room_slots.
    let ticket_b = mint_hs256(
        doc_b(),
        scope_b(),
        TicketPermissions {
            read: true,
            write: true,
            ..Default::default()
        },
        now + 300,
    );
    let (mut ws_b, _) = connect_with_bearer(&url, &ticket_b).await.unwrap();
    send_frame(
        &mut ws_b,
        &WireFrame::client_open(doc_b(), scope_b(), 1, DEFAULT_MAX_FRAME_BYTES as u64, false),
    )
    .await;
    assert_eq!(
        recv_frame(&mut ws_b).await.frame_type,
        FrameType::ServerOpen
    );

    // Tenant A holds a valid seal ticket for (doc_a, scope_a).
    let ticket_a_seal = mint_hs256(
        doc_a(),
        scope_a(),
        TicketPermissions {
            read: true,
            seal: true,
            ..Default::default()
        },
        now + 300,
    );
    let (mut ws_a, _) = connect_with_bearer(&url, &ticket_a_seal).await.unwrap();
    send_frame(
        &mut ws_a,
        &WireFrame::client_open(doc_a(), scope_a(), 1, DEFAULT_MAX_FRAME_BYTES as u64, false),
    )
    .await;
    let session_a = recv_frame(&mut ws_a).await.session_id;

    // 1. Probing occupied tenant B slot must return Forbidden BEFORE checking multi_room_slots!
    send_frame(
        &mut ws_a,
        &WireFrame::seal_request(session_a, doc_a(), scope_a(), 2, doc_b(), scope_b()),
    )
    .await;
    let FramePayload::Nack(n) = recv_frame(&mut ws_a).await.payload else {
        panic!("expected Forbidden Nack for cross-document SealRequest on occupied slot");
    };
    assert_eq!(n.code, "Forbidden");

    // 2. Seeding unoccupied tenant B scope must ALSO return Forbidden!
    let unoccupied_scope_b = ScopeId::from_bytes([0x99; 16]);
    send_frame(
        &mut ws_a,
        &WireFrame::seal_request(
            session_a,
            doc_a(),
            scope_a(),
            3,
            doc_b(),
            unoccupied_scope_b,
        ),
    )
    .await;
    let FramePayload::Nack(n) = recv_frame(&mut ws_a).await.payload else {
        panic!("expected Forbidden Nack for cross-document SealRequest on unoccupied slot");
    };
    assert_eq!(n.code, "Forbidden");

    // 3. Same-document scope rotation (doc_a, scope_a) -> (doc_a, scope_b) succeeds!
    send_frame(
        &mut ws_a,
        &WireFrame::seal_request(session_a, doc_a(), scope_a(), 4, doc_a(), scope_b()),
    )
    .await;
    let resp = recv_frame(&mut ws_a).await;
    assert_eq!(resp.frame_type, FrameType::ScopeLineage);

    handle.abort();
}

#[tokio::test]
async fn mid_session_expiry_evicts_session_blocks_reads_and_stops_live_fanout() {
    let verifier = Arc::new(
        RoomTicketVerifier::new(vec![VerificationKey::hs256(
            Some("k-hs".into()),
            TEST_HS256_SECRET.to_vec(),
        )
        .unwrap()])
        .unwrap()
        .with_issuer("https://auth.test")
        .with_audience("arcanine-relay")
        .with_clock_skew_secs(0)
        .unwrap(),
    );
    let (url, _relay, handle) =
        spawn_single_room(doc_a(), scope_a(), verifier, SealPolicy::Anytime).await;

    let now = current_unix_secs();
    let writer_ticket = mint_hs256(
        doc_a(),
        scope_a(),
        TicketPermissions {
            read: true,
            write: true,
            ..Default::default()
        },
        now + 300,
    );
    let (mut writer_ws, _) = connect_with_bearer(&url, &writer_ticket).await.unwrap();
    send_frame(
        &mut writer_ws,
        &WireFrame::client_open(doc_a(), scope_a(), 1, DEFAULT_MAX_FRAME_BYTES as u64, false),
    )
    .await;
    let writer_session = recv_frame(&mut writer_ws).await.session_id;
    let create_root = encode_host_step(&RuntimeCommand::CreateRootText).unwrap();
    send_frame(
        &mut writer_ws,
        &WireFrame::command_execute(
            writer_session,
            doc_a(),
            scope_a(),
            2,
            create_root,
            false,
            None,
        ),
    )
    .await;
    let FramePayload::CommandResponse(cmd_resp) = recv_frame(&mut writer_ws).await.payload else {
        panic!("expected CommandResponse");
    };
    let text_id = match collab_history::decode_created_identities(&cmd_resp.created)
        .unwrap()
        .as_slice()
    {
        [CreatedIdentity::RootText(id)] => *id,
        other => panic!("expected RootText, got {other:?}"),
    };

    // Short-lived read-only thin subscriber and embedded subscriber
    let exp = current_unix_secs() + 1;
    let short_read_ticket = mint_hs256(
        doc_a(),
        scope_a(),
        TicketPermissions {
            read: true,
            ..Default::default()
        },
        exp,
    );

    let (mut thin_sub, _) = connect_with_bearer(&url, &short_read_ticket).await.unwrap();
    send_frame(
        &mut thin_sub,
        &WireFrame::client_open(doc_a(), scope_a(), 1, DEFAULT_MAX_FRAME_BYTES as u64, false),
    )
    .await;
    let thin_sub_session = recv_frame(&mut thin_sub).await.session_id;
    send_frame(
        &mut thin_sub,
        &WireFrame::read_query(
            thin_sub_session,
            doc_a(),
            scope_a(),
            2,
            encode_read_query(&ReadQuery::RootTexts).unwrap(),
        ),
    )
    .await;
    assert_eq!(
        recv_frame(&mut thin_sub).await.frame_type,
        FrameType::ReadResponse
    );

    let (mut emb_sub, _) = connect_with_bearer(&url, &short_read_ticket).await.unwrap();
    let emb_actor = ActorId::from_bytes([0x88; 16]);
    send_frame(
        &mut emb_sub,
        &WireFrame::client_hello(
            emb_actor,
            doc_a(),
            scope_a(),
            DEFAULT_MAX_FRAME_BYTES as u64,
            official_registry(),
        ),
    )
    .await;
    assert_eq!(
        recv_frame(&mut emb_sub).await.frame_type,
        FrameType::ServerHello
    );

    // Wait for proactive server-side eviction with TokenExpired + Close
    let thin_evict_nack = recv_frame(&mut thin_sub).await;
    let FramePayload::Nack(n1) = thin_evict_nack.payload else {
        panic!(
            "expected proactive TokenExpired Nack on thin subscriber, got {:?}",
            thin_evict_nack.payload
        );
    };
    assert_eq!(n1.code, "TokenExpired");
    assert_eq!(recv_frame(&mut thin_sub).await.frame_type, FrameType::Close);

    let emb_evict_nack = recv_frame(&mut emb_sub).await;
    let FramePayload::Nack(n2) = emb_evict_nack.payload else {
        panic!(
            "expected proactive TokenExpired Nack on embedded subscriber, got {:?}",
            emb_evict_nack.payload
        );
    };
    assert_eq!(n2.code, "TokenExpired");
    assert_eq!(recv_frame(&mut emb_sub).await.frame_type, FrameType::Close);

    // Writer commits sensitive data AFTER subscriber expiry; neither evicted socket may receive fan-out
    let secret_edit = encode_host_step(&RuntimeCommand::InsertText {
        text_id,
        scalar_index: 0,
        text: "post-revocation-secret".into(),
    })
    .unwrap();
    send_frame(
        &mut writer_ws,
        &WireFrame::command_execute(
            writer_session,
            doc_a(),
            scope_a(),
            3,
            secret_edit,
            false,
            None,
        ),
    )
    .await;
    assert_eq!(
        recv_frame(&mut writer_ws).await.frame_type,
        FrameType::CommandResponse
    );

    // Confirm both evicted sockets receive only WS Close/EOF, NEVER PatchPush/ChangeBatch
    for sub in [&mut thin_sub, &mut emb_sub] {
        while let Ok(Some(Ok(msg))) =
            tokio::time::timeout(Duration::from_millis(300), sub.next()).await
        {
            if let Message::Binary(bytes) = msg {
                let frame = WireFrame::decode(&bytes).unwrap();
                panic!("evicted subscriber unexpectedly received frame: {frame:?}");
            }
        }
    }

    handle.abort();
}

async fn recv_response_for(ws: &mut ClientWs, expected_request_id: u64) -> WireFrame {
    loop {
        let frame = recv_frame(ws).await;
        if frame.request_id == Some(expected_request_id) {
            return frame;
        }
        assert!(
            matches!(
                frame.frame_type,
                FrameType::PatchPush | FrameType::ChangeBatch | FrameType::PresenceUpdate
            ),
            "unexpected non-matching frame while waiting for request_id={expected_request_id}: {frame:?}"
        );
    }
}

fn scope_policy_cv_map(
    entries: Vec<(&str, collab_types::CanonicalValue)>,
) -> collab_types::CanonicalValue {
    let mut mapped: Vec<(collab_types::CanonicalValue, collab_types::CanonicalValue)> = entries
        .into_iter()
        .map(|(k, v)| (collab_types::CanonicalValue::Text(k.to_owned()), v))
        .collect();
    mapped.sort_by(|(a, _), (b, _)| {
        let (collab_types::CanonicalValue::Text(ak), collab_types::CanonicalValue::Text(bk)) =
            (a, b)
        else {
            unreachable!()
        };
        ak.len().cmp(&bk.len()).then_with(|| ak.cmp(bk))
    });
    collab_types::CanonicalValue::Map(mapped)
}

fn irrumpe_section_manifest() -> (
    collab_types::CanonicalValue,
    collab_types::PinnedDefinitionKey,
) {
    use collab_snapshot::kernel::ComponentDefinition;
    use collab_types::{CanonicalValue, PinnedDefinitionKey};

    let manifest = scope_policy_cv_map(vec![
        ("manifest_format", CanonicalValue::Int(1)),
        (
            "type_id",
            CanonicalValue::Text("com.irrumpe.section".into()),
        ),
        ("schema_version", CanonicalValue::Int(1)),
        (
            "state_profile",
            CanonicalValue::Text("core.generic.v1".into()),
        ),
        ("capabilities", CanonicalValue::Array(Vec::new())),
        (
            "fields",
            scope_policy_cv_map(vec![
                (
                    "section_key",
                    scope_policy_cv_map(vec![
                        ("kind", CanonicalValue::Text("profile_state".into())),
                        ("state_class", CanonicalValue::Text("replicated".into())),
                        (
                            "value_schema",
                            scope_policy_cv_map(vec![
                                ("type", CanonicalValue::Text("text".into())),
                                ("max_bytes", CanonicalValue::Int(64)),
                            ]),
                        ),
                        ("required", CanonicalValue::Bool(true)),
                        ("immutable", CanonicalValue::Bool(true)),
                        ("unique_among_siblings", CanonicalValue::Bool(true)),
                    ]),
                ),
                (
                    "title",
                    scope_policy_cv_map(vec![
                        ("kind", CanonicalValue::Text("profile_state".into())),
                        ("state_class", CanonicalValue::Text("replicated".into())),
                        (
                            "value_schema",
                            scope_policy_cv_map(vec![
                                ("type", CanonicalValue::Text("text".into())),
                                ("max_bytes", CanonicalValue::Int(128)),
                            ]),
                        ),
                        ("required", CanonicalValue::Bool(false)),
                        ("immutable", CanonicalValue::Bool(false)),
                    ]),
                ),
            ]),
        ),
        (
            "slots",
            scope_policy_cv_map(vec![(
                "content",
                scope_policy_cv_map(vec![
                    ("allowed_definitions", CanonicalValue::Array(Vec::new())),
                    (
                        "allowed_capabilities",
                        CanonicalValue::Array(vec![CanonicalValue::Text("core.flow-block".into())]),
                    ),
                    ("min", CanonicalValue::Int(0)),
                    ("max", CanonicalValue::Null),
                ]),
            )]),
        ),
        ("commands", CanonicalValue::Array(Vec::new())),
        ("anchors", CanonicalValue::Array(Vec::new())),
        (
            "migration_policy",
            CanonicalValue::Text("explicit_only".into()),
        ),
    ]);
    let def = ComponentDefinition::from_manifest(manifest.clone()).unwrap();
    let pin = PinnedDefinitionKey {
        type_id: def.key().type_id.clone(),
        schema_version: def.key().schema_version,
        definition_hash: def.hash(),
    };
    (manifest, pin)
}

fn official_pin_for_test(type_id: &str) -> collab_types::PinnedDefinitionKey {
    use collab_snapshot::kernel::{ComponentDefinitionKey, ComponentRegistry};
    let key = ComponentDefinitionKey {
        type_id: type_id.to_owned(),
        schema_version: 1,
    };
    let official = ComponentRegistry::official();
    let def = official.definition(&key).unwrap();
    collab_types::PinnedDefinitionKey {
        type_id: type_id.to_owned(),
        schema_version: 1,
        definition_hash: def.hash(),
    }
}

fn irrumpe_scope_policy() -> collab_types::ScopePolicyV1 {
    use collab_types::{
        CanonicalValue, DefinitionKey, ProtectedAction, ProtectedDefinitionRule, ScopePolicyV1,
        ScopeRootLeading, ScopeRootLeadingEntry, ScopeRootPolicy, TextPolicyOverride,
    };
    use std::collections::{BTreeMap, BTreeSet};

    ScopePolicyV1 {
        scope_root: Some(ScopeRootPolicy {
            allowed_definitions: vec![DefinitionKey::new("com.irrumpe.section", 1)],
            allowed_capabilities: Vec::new(),
            max: Some(64),
            leading: Some(ScopeRootLeading {
                entries: vec![
                    ScopeRootLeadingEntry {
                        definition: DefinitionKey::new("core.heading", 1),
                        field_equals: BTreeMap::from([("level".into(), CanonicalValue::Int(1))]),
                        empty_texts: BTreeSet::new(),
                    },
                    ScopeRootLeadingEntry {
                        definition: DefinitionKey::new("core.paragraph", 1),
                        field_equals: BTreeMap::new(),
                        empty_texts: BTreeSet::from(["text".into()]),
                    },
                ],
                max: 4,
            }),
        }),
        protected_definitions: vec![ProtectedDefinitionRule {
            definition: DefinitionKey::new("com.irrumpe.section", 1),
            protected_actions: BTreeSet::from([
                ProtectedAction::Create,
                ProtectedAction::Attach,
                ProtectedAction::Move,
                ProtectedAction::Detach,
                ProtectedAction::Tombstone,
                ProtectedAction::Restore,
            ]),
            protected_fields: BTreeSet::from(["title".into()]),
        }],
        text_policy_overrides: vec![TextPolicyOverride {
            definition: DefinitionKey::new("core.heading", 1),
            field: "text".into(),
            allowed_marks: Some(BTreeSet::from(["core.bold".into(), "core.italic".into()])),
            allowed_inlines: Some(BTreeSet::new()),
        }],
    }
}

fn provider_record_count(provider: &MemoryProvider, doc: DocumentId, scope: ScopeId) -> usize {
    use collab_provider::DurableDocumentStore;
    provider
        .load_after_cursor(doc, scope, None, usize::MAX)
        .unwrap()
        .records
        .len()
}

fn provider_heads(
    provider: &MemoryProvider,
    doc: DocumentId,
    scope: ScopeId,
) -> Vec<collab_types::ChangeId> {
    use collab_provider::DurableDocumentStore;
    let mut rt = DocumentRuntime::new(doc, scope, ActorId::from_bytes([0xf0; 16]));
    let page = provider
        .load_after_cursor(doc, scope, None, usize::MAX)
        .unwrap();
    for rec in page.records {
        rt.apply_change(&rec.canonical_bytes).unwrap();
    }
    rt.graph().version().heads.iter().copied().collect()
}

fn build_raw_change_with_principal(
    provider: &MemoryProvider,
    doc: DocumentId,
    scope: ScopeId,
    actor_byte: u8,
    seq: u64,
    principal_id: Option<&str>,
    ops: Vec<collab_types::Operation>,
) -> Vec<u8> {
    use collab_history::{ChangeBody, ChangeBodyInit};
    use collab_types::{ChangeMetadata, TransactionId};
    ChangeBody::new(ChangeBodyInit {
        document_id: doc,
        scope_id: scope,
        actor_id: ActorId::from_bytes([actor_byte; 16]),
        actor_sequence: seq,
        dependencies: provider_heads(provider, doc, scope),
        transaction_id: TransactionId::from_bytes([actor_byte; 16]),
        metadata: ChangeMetadata {
            principal_id: principal_id.map(|s| MetadataValue::Text(s.to_owned())),
            ..ChangeMetadata::default()
        },
        operations: ops,
    })
    .unwrap()
    .canonical_bytes()
    .unwrap()
}

fn build_raw_change(
    provider: &MemoryProvider,
    doc: DocumentId,
    scope: ScopeId,
    actor_byte: u8,
    seq: u64,
    ops: Vec<collab_types::Operation>,
) -> Vec<u8> {
    build_raw_change_with_principal(provider, doc, scope, actor_byte, seq, None, ops)
}

async fn spawn_multi_room_with_provider(
    provider: MemoryProvider,
    verifier: Arc<RoomTicketVerifier>,
    seal_policy: SealPolicy,
) -> (
    String,
    MultiRoomWebSocketRelay<MemoryProvider>,
    tokio::task::JoinHandle<()>,
) {
    let config = MultiRoomRelayConfig {
        room_config: RelayRoomConfig {
            seal_policy,
            ..RelayRoomConfig::default()
        },
        auth_verifier: Some(verifier),
        ..MultiRoomRelayConfig::default()
    };
    let relay = MultiRoomWebSocketRelay::new(provider, config);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let relay_clone = relay.clone();
    let handle = tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let r = relay_clone.clone();
            tokio::spawn(async move {
                let _ = r.accept_socket(stream).await;
            });
        }
    });
    (format!("ws://{addr}"), relay, handle)
}

#[tokio::test]
async fn structural_ticket_and_scope_policy_e2e_embedded_and_thin_with_seal_carry_forward() {
    use collab_history::{decode_created_identities, decode_scope_policy_view};
    use collab_types::{
        AnchorAssociation, AtomRef, AuthoringPrivileges, BlockRef, CanonicalValue, ComponentCreate,
        ComponentPlacementOp, ComponentSetField, MarkBoundaryMode, MarkValue, Operation,
        OperationId, PlacementAction, PlacementTarget, TextInsertRun, TextMarkSpan,
    };
    use std::collections::BTreeMap;

    let provider = MemoryProvider::default();
    let verifier = default_hs256_verifier();
    let (url, _relay, handle) =
        spawn_multi_room_with_provider(provider.clone(), verifier, SealPolicy::Anytime).await;

    let exp = current_unix_secs() + 600;
    let structural_ticket = mint_hs256(
        doc_a(),
        scope_a(),
        TicketPermissions {
            read: true,
            write: true,
            structural: true,
            ..Default::default()
        },
        exp,
    );
    let write_only_ticket = mint_hs256(
        doc_a(),
        scope_a(),
        TicketPermissions {
            read: true,
            write: true,
            ..Default::default()
        },
        exp,
    );
    let comment_only_ticket = mint_hs256(
        doc_a(),
        scope_a(),
        TicketPermissions {
            read: true,
            comment: true,
            ..Default::default()
        },
        exp,
    );
    let read_only_ticket = mint_hs256(
        doc_a(),
        scope_a(),
        TicketPermissions {
            read: true,
            ..Default::default()
        },
        exp,
    );
    let seal_ticket = mint_hs256(
        doc_a(),
        scope_a(),
        TicketPermissions {
            read: true,
            seal: true,
            ..Default::default()
        },
        exp,
    );

    let (section_manifest, section_pin) = irrumpe_section_manifest();
    let heading_pin = official_pin_for_test("core.heading");
    let paragraph_pin = official_pin_for_test("core.paragraph");
    let code_pin = official_pin_for_test("core.code-block");
    let policy = irrumpe_scope_policy();

    // Connect write-only (no structural) thin + embedded sessions and comment-only thin session.
    let (mut writer_thin, _) = connect_with_bearer(&url, &write_only_ticket).await.unwrap();
    send_frame(
        &mut writer_thin,
        &WireFrame::client_open(doc_a(), scope_a(), 1, DEFAULT_MAX_FRAME_BYTES as u64, false),
    )
    .await;
    let writer_thin_session = recv_frame(&mut writer_thin).await.session_id;

    let (mut comment_thin, _) = connect_with_bearer(&url, &comment_only_ticket)
        .await
        .unwrap();
    send_frame(
        &mut comment_thin,
        &WireFrame::client_open(doc_a(), scope_a(), 1, DEFAULT_MAX_FRAME_BYTES as u64, false),
    )
    .await;
    let comment_thin_session = recv_frame(&mut comment_thin).await.session_id;

    let (mut writer_emb, _) = connect_with_bearer(&url, &write_only_ticket).await.unwrap();
    let writer_emb_actor = ActorId::from_bytes([0x21; 16]);
    send_frame(
        &mut writer_emb,
        &WireFrame::client_hello(
            writer_emb_actor,
            doc_a(),
            scope_a(),
            DEFAULT_MAX_FRAME_BYTES as u64,
            official_registry(),
        ),
    )
    .await;
    assert_eq!(
        recv_frame(&mut writer_emb).await.frame_type,
        FrameType::ServerHello
    );

    // 1. Write-only & comment-only tickets are immediately refused with Nack("Forbidden") on
    //    SetScopePolicy (both thin CommandRequest and embedded ChangeBatch), zero persistence!
    let set_policy_cmd = encode_host_step(&RuntimeCommand::SetScopePolicy(policy.clone())).unwrap();
    send_frame(
        &mut writer_thin,
        &WireFrame::command_execute(
            writer_thin_session,
            doc_a(),
            scope_a(),
            10,
            set_policy_cmd.clone(),
            false,
            None,
        ),
    )
    .await;
    let FramePayload::Nack(n) = recv_response_for(&mut writer_thin, 10).await.payload else {
        panic!("expected Forbidden Nack for write-only thin SetScopePolicy");
    };
    assert_eq!(n.code, "Forbidden");

    send_frame(
        &mut comment_thin,
        &WireFrame::command_execute(
            comment_thin_session,
            doc_a(),
            scope_a(),
            11,
            set_policy_cmd,
            false,
            None,
        ),
    )
    .await;
    let FramePayload::Nack(n) = recv_response_for(&mut comment_thin, 11).await.payload else {
        panic!("expected Forbidden Nack for comment-only thin SetScopePolicy");
    };
    assert_eq!(n.code, "Forbidden");

    let mut admin_rt = DocumentRuntime::new(doc_a(), scope_a(), ActorId::from_bytes([0x10; 16]))
        .with_authoring_privileges(AuthoringPrivileges::structural())
        .with_principal_id(Some("test-user".into()));
    let set_policy_change = admin_rt
        .transact(
            TransactionMetadata::default(),
            &[RuntimeCommand::SetScopePolicy(policy.clone())],
        )
        .unwrap();
    send_frame(
        &mut writer_emb,
        &WireFrame::change_batch(
            writer_emb_actor,
            doc_a(),
            scope_a(),
            12,
            vec![set_policy_change.outbound_change.clone()],
        ),
    )
    .await;
    let FramePayload::Nack(n) = recv_response_for(&mut writer_emb, 12).await.payload else {
        panic!("expected Forbidden Nack for write-only embedded op 132");
    };
    assert_eq!(n.code, "Forbidden");
    assert_eq!(provider_record_count(&provider, doc_a(), scope_a()), 0);

    // 2. ["read", "write", "structural"] sets scope_policy + seeds leading [h1(level=1), empty
    //    paragraph] + section("intro") via embedded ChangeBatch AND seeds section("body") via thin!
    let (mut admin_emb, _) = connect_with_bearer(&url, &structural_ticket).await.unwrap();
    let admin_emb_actor = ActorId::from_bytes([0x10; 16]);
    send_frame(
        &mut admin_emb,
        &WireFrame::client_hello(
            admin_emb_actor,
            doc_a(),
            scope_a(),
            DEFAULT_MAX_FRAME_BYTES as u64,
            official_registry(),
        ),
    )
    .await;
    assert_eq!(
        recv_frame(&mut admin_emb).await.frame_type,
        FrameType::ServerHello
    );

    let (mut admin_thin, _) = connect_with_bearer(&url, &structural_ticket).await.unwrap();
    send_frame(
        &mut admin_thin,
        &WireFrame::client_open(doc_a(), scope_a(), 1, DEFAULT_MAX_FRAME_BYTES as u64, false),
    )
    .await;
    let admin_thin_session = recv_frame(&mut admin_thin).await.session_id;

    let reg_commit = admin_rt
        .transact(
            TransactionMetadata::default(),
            &[RuntimeCommand::AppendRegistryDefinitions {
                definitions: vec![section_manifest.clone()],
            }],
        )
        .unwrap();
    let h1_create = admin_rt
        .transact(
            TransactionMetadata::default(),
            &[RuntimeCommand::CreateComponent {
                definition: heading_pin.clone(),
                initial_fields: BTreeMap::from([("level".into(), CanonicalValue::Int(1))]),
                references: BTreeMap::new(),
            }],
        )
        .unwrap();
    let h1_id = h1_create
        .created
        .iter()
        .find_map(|c| match c {
            CreatedIdentity::Component(id) => Some(*id),
            _ => None,
        })
        .unwrap();
    let h1_text_id = h1_create
        .created
        .iter()
        .find_map(|c| match c {
            CreatedIdentity::Text(text_id) => Some(*text_id),
            _ => None,
        })
        .unwrap();
    let h1_attach = admin_rt
        .transact(
            TransactionMetadata::default(),
            &[
                RuntimeCommand::AttachComponent {
                    component_id: h1_id,
                    target: PlacementTarget::ScopeRoot,
                    before: BlockRef::Start,
                    after: BlockRef::End,
                },
                RuntimeCommand::InsertText {
                    text_id: h1_text_id,
                    scalar_index: 0,
                    text: "Document Title".into(),
                },
            ],
        )
        .unwrap();
    let spacer_create = admin_rt
        .transact(
            TransactionMetadata::default(),
            &[RuntimeCommand::CreateComponent {
                definition: paragraph_pin.clone(),
                initial_fields: BTreeMap::new(),
                references: BTreeMap::new(),
            }],
        )
        .unwrap();
    let spacer_id = spacer_create
        .created
        .iter()
        .find_map(|c| match c {
            CreatedIdentity::Component(id) => Some(*id),
            _ => None,
        })
        .unwrap();
    let spacer_text_id = spacer_create
        .created
        .iter()
        .find_map(|c| match c {
            CreatedIdentity::Text(text_id) => Some(*text_id),
            _ => None,
        })
        .unwrap();
    let spacer_attach = admin_rt
        .transact(
            TransactionMetadata::default(),
            &[RuntimeCommand::AttachComponent {
                component_id: spacer_id,
                target: PlacementTarget::ScopeRoot,
                before: BlockRef::Component(h1_id),
                after: BlockRef::End,
            }],
        )
        .unwrap();
    let sec_intro_create = admin_rt
        .transact(
            TransactionMetadata::default(),
            &[RuntimeCommand::CreateComponent {
                definition: section_pin.clone(),
                initial_fields: BTreeMap::from([
                    ("section_key".into(), CanonicalValue::Text("intro".into())),
                    ("title".into(), CanonicalValue::Text("Intro".into())),
                ]),
                references: BTreeMap::new(),
            }],
        )
        .unwrap();
    let sec_intro_id = sec_intro_create
        .created
        .iter()
        .find_map(|c| match c {
            CreatedIdentity::Component(id) => Some(*id),
            _ => None,
        })
        .unwrap();
    let sec_intro_attach = admin_rt
        .transact(
            TransactionMetadata::default(),
            &[RuntimeCommand::AttachComponent {
                component_id: sec_intro_id,
                target: PlacementTarget::ScopeRoot,
                before: BlockRef::Component(spacer_id),
                after: BlockRef::End,
            }],
        )
        .unwrap();

    send_frame(
        &mut admin_emb,
        &WireFrame::change_batch(
            admin_emb_actor,
            doc_a(),
            scope_a(),
            20,
            vec![
                set_policy_change.outbound_change,
                reg_commit.outbound_change,
                h1_create.outbound_change,
                h1_attach.outbound_change,
                spacer_create.outbound_change,
                spacer_attach.outbound_change,
                sec_intro_create.outbound_change,
                sec_intro_attach.outbound_change,
            ],
        ),
    )
    .await;
    assert_eq!(
        recv_response_for(&mut admin_emb, 20).await.frame_type,
        FrameType::Ack
    );

    // Seed second section ("body") via thin CommandRequest using structural ticket.
    let create_body_sec = encode_host_step(&RuntimeCommand::CreateComponent {
        definition: section_pin.clone(),
        initial_fields: BTreeMap::from([(
            "section_key".into(),
            CanonicalValue::Text("body".into()),
        )]),
        references: BTreeMap::new(),
    })
    .unwrap();
    send_frame(
        &mut admin_thin,
        &WireFrame::command_execute(
            admin_thin_session,
            doc_a(),
            scope_a(),
            21,
            create_body_sec,
            false,
            None,
        ),
    )
    .await;
    let FramePayload::CommandResponse(body_resp) =
        recv_response_for(&mut admin_thin, 21).await.payload
    else {
        panic!("expected CommandResponse seeding body section");
    };
    let sec_body_id = decode_created_identities(&body_resp.created)
        .unwrap()
        .into_iter()
        .find_map(|c| match c {
            CreatedIdentity::Component(id) => Some(id),
            _ => None,
        })
        .unwrap();
    let attach_body_sec = encode_host_step(&RuntimeCommand::AttachComponent {
        component_id: sec_body_id,
        target: PlacementTarget::ScopeRoot,
        before: BlockRef::Component(sec_intro_id),
        after: BlockRef::End,
    })
    .unwrap();
    send_frame(
        &mut admin_thin,
        &WireFrame::command_execute(
            admin_thin_session,
            doc_a(),
            scope_a(),
            22,
            attach_body_sec,
            false,
            None,
        ),
    )
    .await;
    assert_eq!(
        recv_response_for(&mut admin_thin, 22).await.frame_type,
        FrameType::CommandResponse
    );

    // 3. Read-only ticket reads ReadQuery::ScopePolicy (tag 9) over thin WebSocket!
    let (mut reader_thin, _) = connect_with_bearer(&url, &read_only_ticket).await.unwrap();
    send_frame(
        &mut reader_thin,
        &WireFrame::client_open(doc_a(), scope_a(), 1, DEFAULT_MAX_FRAME_BYTES as u64, false),
    )
    .await;
    let reader_thin_session = recv_frame(&mut reader_thin).await.session_id;
    send_frame(
        &mut reader_thin,
        &WireFrame::read_query(
            reader_thin_session,
            doc_a(),
            scope_a(),
            30,
            encode_read_query(&ReadQuery::ScopePolicy).unwrap(),
        ),
    )
    .await;
    let FramePayload::ReadResponse(read_resp) =
        recv_response_for(&mut reader_thin, 30).await.payload
    else {
        panic!("expected ReadResponse for ReadQuery::ScopePolicy");
    };
    let active_policy = decode_scope_policy_view(&read_resp.view_bytes)
        .unwrap()
        .expect("scope_policy view must be Some")
        .effective()
        .cloned();
    assert_eq!(active_policy, Some(policy.clone()));

    // 4. Write-only ticket (no "structural") gets Nack("Forbidden") on creating, moving,
    //    detaching, tombstoning protected `com.irrumpe.section@1` over BOTH embedded ChangeBatch
    //    AND thin CommandRequest, while editing inside section's `content` slot SUCCEEDS!
    let count_before_forbidden = provider_record_count(&provider, doc_a(), scope_a());

    // 4a. Thin forbidden ops
    let thin_forbidden_cmds = [
        RuntimeCommand::CreateComponent {
            definition: section_pin.clone(),
            initial_fields: BTreeMap::from([(
                "section_key".into(),
                CanonicalValue::Text("unauthorized".into()),
            )]),
            references: BTreeMap::new(),
        },
        RuntimeCommand::MoveComponent {
            component_id: sec_intro_id,
            target: PlacementTarget::ScopeRoot,
            before: BlockRef::Component(sec_body_id),
            after: BlockRef::End,
        },
        RuntimeCommand::DetachComponent {
            component_id: sec_intro_id,
        },
        RuntimeCommand::TombstoneComponent {
            component_id: sec_intro_id,
        },
        RuntimeCommand::SetField {
            component_id: sec_intro_id,
            field: "title".into(),
            key: None,
            value: MarkValue::Set(CanonicalValue::Text("Tampered".into())),
        },
    ];
    for (idx, cmd) in thin_forbidden_cmds.iter().enumerate() {
        let req_id = 40 + idx as u64;
        send_frame(
            &mut writer_thin,
            &WireFrame::command_execute(
                writer_thin_session,
                doc_a(),
                scope_a(),
                req_id,
                encode_host_step(cmd).unwrap(),
                false,
                None,
            ),
        )
        .await;
        let FramePayload::Nack(n) = recv_response_for(&mut writer_thin, req_id).await.payload
        else {
            panic!("expected Forbidden Nack for thin protected op #{idx}");
        };
        assert_eq!(n.code, "Forbidden");
    }

    // 4b. Embedded ChangeBatch forbidden ops
    let emb_forbidden_ops = vec![
        vec![Operation::ComponentCreate(ComponentCreate {
            definition: section_pin.clone(),
            initial_fields: BTreeMap::from([(
                "section_key".into(),
                CanonicalValue::Text("emb-unauth".into()),
            )]),
            references: BTreeMap::new(),
        })],
        vec![Operation::ComponentPlacement(ComponentPlacementOp {
            component_id: sec_intro_id,
            action: PlacementAction::Move {
                target: PlacementTarget::ScopeRoot,
                before: BlockRef::Component(sec_body_id),
                after: BlockRef::End,
            },
        })],
        vec![Operation::ComponentPlacement(ComponentPlacementOp {
            component_id: sec_intro_id,
            action: PlacementAction::Detach,
        })],
        vec![Operation::ComponentPlacement(ComponentPlacementOp {
            component_id: sec_intro_id,
            action: PlacementAction::Tombstone,
        })],
        vec![Operation::ComponentSetField(ComponentSetField {
            component_id: sec_intro_id,
            field: "title".into(),
            key: None,
            value: MarkValue::Set(CanonicalValue::Text("EmbTampered".into())),
        })],
    ];
    for (idx, ops) in emb_forbidden_ops.into_iter().enumerate() {
        let req_id = 50 + idx as u64;
        let raw = build_raw_change_with_principal(
            &provider,
            doc_a(),
            scope_a(),
            0x60 + idx as u8,
            1,
            Some("test-user"),
            ops,
        );
        send_frame(
            &mut writer_emb,
            &WireFrame::change_batch(writer_emb_actor, doc_a(), scope_a(), req_id, vec![raw]),
        )
        .await;
        let FramePayload::Nack(n) = recv_response_for(&mut writer_emb, req_id).await.payload else {
            panic!("expected Forbidden Nack for embedded protected op #{idx}");
        };
        assert_eq!(n.code, "Forbidden");
    }
    assert_eq!(
        provider_record_count(&provider, doc_a(), scope_a()),
        count_before_forbidden
    );

    // 4c. Editing blocks inside a section's `content` slot SUCCEEDS for write-only ticket
    //     over BOTH thin CommandRequest AND embedded ChangeBatch!
    send_frame(
        &mut writer_thin,
        &WireFrame::command_execute(
            writer_thin_session,
            doc_a(),
            scope_a(),
            60,
            encode_host_step(&RuntimeCommand::CreateComponent {
                definition: paragraph_pin.clone(),
                initial_fields: BTreeMap::new(),
                references: BTreeMap::new(),
            })
            .unwrap(),
            false,
            None,
        ),
    )
    .await;
    let FramePayload::CommandResponse(p_resp) =
        recv_response_for(&mut writer_thin, 60).await.payload
    else {
        panic!("expected CommandResponse creating paragraph for content slot");
    };
    let p_created = decode_created_identities(&p_resp.created).unwrap();
    let p_id = p_created
        .iter()
        .find_map(|c| match c {
            CreatedIdentity::Component(id) => Some(*id),
            _ => None,
        })
        .unwrap();
    let p_text = p_created
        .iter()
        .find_map(|c| match c {
            CreatedIdentity::Text(text_id) => Some(*text_id),
            _ => None,
        })
        .unwrap();
    send_frame(
        &mut writer_thin,
        &WireFrame::command_execute(
            writer_thin_session,
            doc_a(),
            scope_a(),
            61,
            encode_host_command(&HostCommand::Transaction(vec![
                RuntimeCommand::AttachComponent {
                    component_id: p_id,
                    target: PlacementTarget::ComponentSlot {
                        parent: sec_intro_id,
                        slot: "content".into(),
                    },
                    before: BlockRef::Start,
                    after: BlockRef::End,
                },
                RuntimeCommand::InsertText {
                    text_id: p_text,
                    scalar_index: 0,
                    text: "Thin write-only edit inside section content".into(),
                },
            ]))
            .unwrap(),
            false,
            None,
        ),
    )
    .await;
    assert_eq!(
        recv_response_for(&mut writer_thin, 61).await.frame_type,
        FrameType::CommandResponse
    );

    let emb_p_op_id = OperationId::new(ActorId::from_bytes([0x70; 16]), 1, 0).unwrap();
    let emb_p_id = collab_history::component_id_for_create(emb_p_op_id).unwrap();
    let emb_p_change = build_raw_change_with_principal(
        &provider,
        doc_a(),
        scope_a(),
        0x70,
        1,
        Some("test-user"),
        vec![
            Operation::ComponentCreate(ComponentCreate {
                definition: paragraph_pin.clone(),
                initial_fields: BTreeMap::new(),
                references: BTreeMap::new(),
            }),
            Operation::ComponentPlacement(ComponentPlacementOp {
                component_id: emb_p_id,
                action: PlacementAction::Attach {
                    target: PlacementTarget::ComponentSlot {
                        parent: sec_intro_id,
                        slot: "content".into(),
                    },
                    before: BlockRef::Component(p_id),
                    after: BlockRef::End,
                },
            }),
        ],
    );
    send_frame(
        &mut writer_emb,
        &WireFrame::change_batch(writer_emb_actor, doc_a(), scope_a(), 62, vec![emb_p_change]),
    )
    .await;
    assert_eq!(
        recv_response_for(&mut writer_emb, 62).await.frame_type,
        FrameType::Ack
    );

    // 5. All 6 Tier 2 policy violations rejected with Nack("PolicyRefused") and ZERO persistence
    //    even with structural ticket (embedded ChangeBatch + thin CommandRequest)!
    let count_before_policy_refusals = provider_record_count(&provider, doc_a(), scope_a());

    // 5a. Duplicate section_key ("intro")
    let dup_id = collab_history::component_id_for_create(
        OperationId::new(ActorId::from_bytes([0x80; 16]), 1, 0).unwrap(),
    )
    .unwrap();
    let dup_change = build_raw_change_with_principal(
        &provider,
        doc_a(),
        scope_a(),
        0x80,
        1,
        Some("test-user"),
        vec![
            Operation::ComponentCreate(ComponentCreate {
                definition: section_pin.clone(),
                initial_fields: BTreeMap::from([(
                    "section_key".into(),
                    CanonicalValue::Text("intro".into()),
                )]),
                references: BTreeMap::new(),
            }),
            Operation::ComponentPlacement(ComponentPlacementOp {
                component_id: dup_id,
                action: PlacementAction::Attach {
                    target: PlacementTarget::ScopeRoot,
                    before: BlockRef::Component(sec_body_id),
                    after: BlockRef::End,
                },
            }),
        ],
    );

    // 5b. Root non-section block (`core.code-block@1`)
    let code_id = collab_history::component_id_for_create(
        OperationId::new(ActorId::from_bytes([0x81; 16]), 1, 0).unwrap(),
    )
    .unwrap();
    let root_code_change = build_raw_change_with_principal(
        &provider,
        doc_a(),
        scope_a(),
        0x81,
        1,
        Some("test-user"),
        vec![
            Operation::ComponentCreate(ComponentCreate {
                definition: code_pin,
                initial_fields: BTreeMap::new(),
                references: BTreeMap::new(),
            }),
            Operation::ComponentPlacement(ComponentPlacementOp {
                component_id: code_id,
                action: PlacementAction::Attach {
                    target: PlacementTarget::ScopeRoot,
                    before: BlockRef::Component(sec_body_id),
                    after: BlockRef::End,
                },
            }),
        ],
    );

    // 5c. h2 (`level=2`) in leading area
    let h2_id = collab_history::component_id_for_create(
        OperationId::new(ActorId::from_bytes([0x82; 16]), 1, 0).unwrap(),
    )
    .unwrap();
    let h2_change = build_raw_change_with_principal(
        &provider,
        doc_a(),
        scope_a(),
        0x82,
        1,
        Some("test-user"),
        vec![
            Operation::ComponentCreate(ComponentCreate {
                definition: heading_pin,
                initial_fields: BTreeMap::from([("level".into(), CanonicalValue::Int(2))]),
                references: BTreeMap::new(),
            }),
            Operation::ComponentPlacement(ComponentPlacementOp {
                component_id: h2_id,
                action: PlacementAction::Attach {
                    target: PlacementTarget::ScopeRoot,
                    before: BlockRef::Start,
                    after: BlockRef::Component(h1_id),
                },
            }),
        ],
    );

    // 5d. Changing leading h1 to level=2
    let h1_level2_change = build_raw_change_with_principal(
        &provider,
        doc_a(),
        scope_a(),
        0x83,
        1,
        Some("test-user"),
        vec![Operation::ComponentSetField(ComponentSetField {
            component_id: h1_id,
            field: "level".into(),
            key: None,
            value: MarkValue::Set(CanonicalValue::Int(2)),
        })],
    );

    // 5e. Typing into leading empty paragraph
    let type_spacer_change = build_raw_change_with_principal(
        &provider,
        doc_a(),
        scope_a(),
        0x84,
        1,
        Some("test-user"),
        vec![Operation::TextInsertRun(
            TextInsertRun::new(
                spacer_text_id,
                AtomRef::Start,
                AtomRef::End,
                "forbidden text",
            )
            .unwrap(),
        )],
    );

    // 5f. Disallowed mark (`core.highlight`) on h1 under text_policy_overrides
    let h1_start = admin_rt
        .anchor_at(h1_text_id, 0, AnchorAssociation::BeforeConcurrent)
        .unwrap();
    let h1_end = admin_rt
        .anchor_at(h1_text_id, 4, AnchorAssociation::AfterConcurrent)
        .unwrap();
    let bad_mark_change = build_raw_change_with_principal(
        &provider,
        doc_a(),
        scope_a(),
        0x85,
        1,
        Some("test-user"),
        vec![Operation::TextMarkSpan(TextMarkSpan {
            text_id: h1_text_id,
            start: h1_start,
            end: h1_end,
            key: "core.highlight".into(),
            value: MarkValue::Set(CanonicalValue::Bool(true)),
            boundary_mode: MarkBoundaryMode::Fixed,
            explicit_start_association: None,
            explicit_end_association: None,
        })],
    );

    for (idx, bad_bytes) in [
        dup_change,
        root_code_change,
        h2_change,
        h1_level2_change,
        type_spacer_change,
        bad_mark_change,
    ]
    .into_iter()
    .enumerate()
    {
        let req_id = 70 + idx as u64;
        send_frame(
            &mut admin_emb,
            &WireFrame::change_batch(admin_emb_actor, doc_a(), scope_a(), req_id, vec![bad_bytes]),
        )
        .await;
        let FramePayload::Nack(n) = recv_response_for(&mut admin_emb, req_id).await.payload else {
            panic!("expected PolicyRefused Nack for embedded violation #{idx}");
        };
        assert_eq!(n.code, "PolicyRefused", "violation #{idx} got {:?}", n);
    }

    // Thin CommandRequest also rejects leading mutations & text_policy_overrides with PolicyRefused!
    for (idx, bad_cmd) in [
        RuntimeCommand::SetField {
            component_id: h1_id,
            field: "level".into(),
            key: None,
            value: MarkValue::Set(CanonicalValue::Int(2)),
        },
        RuntimeCommand::InsertText {
            text_id: spacer_text_id,
            scalar_index: 0,
            text: "blocked".into(),
        },
        RuntimeCommand::SetMark {
            text_id: h1_text_id,
            start_scalar: 0,
            end_scalar: 4,
            key: "core.highlight".into(),
            value: CanonicalValue::Bool(true),
            boundary_mode: MarkBoundaryMode::Fixed,
        },
    ]
    .iter()
    .enumerate()
    {
        let req_id = 80 + idx as u64;
        send_frame(
            &mut admin_thin,
            &WireFrame::command_execute(
                admin_thin_session,
                doc_a(),
                scope_a(),
                req_id,
                encode_host_step(bad_cmd).unwrap(),
                false,
                None,
            ),
        )
        .await;
        let FramePayload::Nack(n) = recv_response_for(&mut admin_thin, req_id).await.payload else {
            panic!("expected PolicyRefused Nack for thin violation #{idx}");
        };
        assert_eq!(n.code, "PolicyRefused", "thin violation #{idx} got {:?}", n);
    }
    assert_eq!(
        provider_record_count(&provider, doc_a(), scope_a()),
        count_before_policy_refusals
    );

    // 6. SealRequest carries `scope_policy` forward into successor `(doc_a(), scope_b())`!
    let (mut seal_ws, _) = connect_with_bearer(&url, &seal_ticket).await.unwrap();
    send_frame(
        &mut seal_ws,
        &WireFrame::client_open(doc_a(), scope_a(), 1, DEFAULT_MAX_FRAME_BYTES as u64, false),
    )
    .await;
    let seal_session = recv_frame(&mut seal_ws).await.session_id;
    send_frame(
        &mut seal_ws,
        &WireFrame::seal_request(seal_session, doc_a(), scope_a(), 90, doc_a(), scope_b()),
    )
    .await;
    assert_eq!(
        recv_response_for(&mut seal_ws, 90).await.frame_type,
        FrameType::ScopeLineage
    );

    // Connect to successor `(doc_a(), scope_b())` with a read ticket -> tag 9 returns policy!
    let succ_read_ticket = mint_hs256(
        doc_a(),
        scope_b(),
        TicketPermissions {
            read: true,
            ..Default::default()
        },
        exp,
    );
    let (mut succ_reader, _) = connect_with_bearer(&url, &succ_read_ticket).await.unwrap();
    send_frame(
        &mut succ_reader,
        &WireFrame::client_open(doc_a(), scope_b(), 1, DEFAULT_MAX_FRAME_BYTES as u64, false),
    )
    .await;
    let succ_reader_session = recv_frame(&mut succ_reader).await.session_id;
    send_frame(
        &mut succ_reader,
        &WireFrame::read_query(
            succ_reader_session,
            doc_a(),
            scope_b(),
            91,
            encode_read_query(&ReadQuery::ScopePolicy).unwrap(),
        ),
    )
    .await;
    let FramePayload::ReadResponse(succ_read_resp) =
        recv_response_for(&mut succ_reader, 91).await.payload
    else {
        panic!("expected ReadResponse on successor scope");
    };
    let carried_policy = decode_scope_policy_view(&succ_read_resp.view_bytes)
        .unwrap()
        .expect("successor must carry scope_policy forward")
        .effective()
        .cloned();
    assert_eq!(carried_policy, Some(policy));

    // Successor scope continues enforcing protected_definitions for write-only tickets!
    let succ_write_ticket = mint_hs256(
        doc_a(),
        scope_b(),
        TicketPermissions {
            read: true,
            write: true,
            ..Default::default()
        },
        exp,
    );
    let (mut succ_writer, _) = connect_with_bearer(&url, &succ_write_ticket).await.unwrap();
    send_frame(
        &mut succ_writer,
        &WireFrame::client_open(doc_a(), scope_b(), 1, DEFAULT_MAX_FRAME_BYTES as u64, false),
    )
    .await;
    let succ_writer_session = recv_frame(&mut succ_writer).await.session_id;
    send_frame(
        &mut succ_writer,
        &WireFrame::command_execute(
            succ_writer_session,
            doc_a(),
            scope_b(),
            92,
            encode_host_step(&RuntimeCommand::CreateComponent {
                definition: section_pin,
                initial_fields: BTreeMap::from([(
                    "section_key".into(),
                    CanonicalValue::Text("succ-blocked".into()),
                )]),
                references: BTreeMap::new(),
            })
            .unwrap(),
            false,
            None,
        ),
    )
    .await;
    let FramePayload::Nack(n) = recv_response_for(&mut succ_writer, 92).await.payload else {
        panic!("expected Forbidden Nack on successor scope for protected section");
    };
    assert_eq!(n.code, "Forbidden");

    handle.abort();
}

#[tokio::test]
async fn unauthenticated_ws_relay_enforces_scope_policy_refusals_while_allowing_structural_ops() {
    use collab_history::decode_scope_policy_view;
    use collab_types::{
        AnchorAssociation, AtomRef, AuthoringPrivileges, BlockRef, CanonicalValue, ComponentCreate,
        ComponentPlacementOp, ComponentSetField, MarkBoundaryMode, MarkValue, Operation,
        OperationId, PlacementAction, PlacementTarget, TextInsertRun, TextMarkSpan,
    };
    use std::collections::BTreeMap;

    let provider = MemoryProvider::default();
    let room = RelayRoom::recover(
        provider.clone(),
        doc_a(),
        scope_a(),
        ActorId::from_bytes([0xfd; 16]),
        RelayRoomConfig::default(),
    )
    .unwrap();
    let relay = WebSocketRelay::new(room);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let relay_clone = relay.clone();
    let handle = tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let r = relay_clone.clone();
            tokio::spawn(async move {
                let _ = r.accept_socket(stream).await;
            });
        }
    });
    let url = format!("ws://{addr}");

    let (section_manifest, section_pin) = irrumpe_section_manifest();
    let heading_pin = official_pin_for_test("core.heading");
    let paragraph_pin = official_pin_for_test("core.paragraph");
    let code_pin = official_pin_for_test("core.code-block");
    let policy = irrumpe_scope_policy();

    let (mut emb_ws, _) = connect_async(&url).await.unwrap();
    let emb_actor = ActorId::from_bytes([0x31; 16]);
    send_frame(
        &mut emb_ws,
        &WireFrame::client_hello(
            emb_actor,
            doc_a(),
            scope_a(),
            DEFAULT_MAX_FRAME_BYTES as u64,
            official_registry(),
        ),
    )
    .await;
    assert_eq!(
        recv_frame(&mut emb_ws).await.frame_type,
        FrameType::ServerHello
    );

    let (mut thin_ws, _) = connect_async(&url).await.unwrap();
    send_frame(
        &mut thin_ws,
        &WireFrame::client_open(doc_a(), scope_a(), 1, DEFAULT_MAX_FRAME_BYTES as u64, false),
    )
    .await;
    let thin_session = recv_frame(&mut thin_ws).await.session_id;

    // Unauthenticated local dev defaults to structural privileges -> setting scope_policy succeeds!
    let mut seeder = DocumentRuntime::new(doc_a(), scope_a(), emb_actor)
        .with_authoring_privileges(AuthoringPrivileges::structural());
    let c_policy = seeder
        .transact(
            TransactionMetadata::default(),
            &[RuntimeCommand::SetScopePolicy(policy.clone())],
        )
        .unwrap();
    let c_reg = seeder
        .transact(
            TransactionMetadata::default(),
            &[RuntimeCommand::AppendRegistryDefinitions {
                definitions: vec![section_manifest],
            }],
        )
        .unwrap();
    let h1_create = seeder
        .transact(
            TransactionMetadata::default(),
            &[RuntimeCommand::CreateComponent {
                definition: heading_pin.clone(),
                initial_fields: BTreeMap::from([("level".into(), CanonicalValue::Int(1))]),
                references: BTreeMap::new(),
            }],
        )
        .unwrap();
    let h1_id = h1_create
        .created
        .iter()
        .find_map(|c| match c {
            CreatedIdentity::Component(id) => Some(*id),
            _ => None,
        })
        .unwrap();
    let h1_text_id = h1_create
        .created
        .iter()
        .find_map(|c| match c {
            CreatedIdentity::Text(text_id) => Some(*text_id),
            _ => None,
        })
        .unwrap();
    let h1_attach = seeder
        .transact(
            TransactionMetadata::default(),
            &[
                RuntimeCommand::AttachComponent {
                    component_id: h1_id,
                    target: PlacementTarget::ScopeRoot,
                    before: BlockRef::Start,
                    after: BlockRef::End,
                },
                RuntimeCommand::InsertText {
                    text_id: h1_text_id,
                    scalar_index: 0,
                    text: "Title".into(),
                },
            ],
        )
        .unwrap();
    let spacer_create = seeder
        .transact(
            TransactionMetadata::default(),
            &[RuntimeCommand::CreateComponent {
                definition: paragraph_pin,
                initial_fields: BTreeMap::new(),
                references: BTreeMap::new(),
            }],
        )
        .unwrap();
    let spacer_id = spacer_create
        .created
        .iter()
        .find_map(|c| match c {
            CreatedIdentity::Component(id) => Some(*id),
            _ => None,
        })
        .unwrap();
    let spacer_text_id = spacer_create
        .created
        .iter()
        .find_map(|c| match c {
            CreatedIdentity::Text(text_id) => Some(*text_id),
            _ => None,
        })
        .unwrap();
    let spacer_attach = seeder
        .transact(
            TransactionMetadata::default(),
            &[RuntimeCommand::AttachComponent {
                component_id: spacer_id,
                target: PlacementTarget::ScopeRoot,
                before: BlockRef::Component(h1_id),
                after: BlockRef::End,
            }],
        )
        .unwrap();
    let sec_create = seeder
        .transact(
            TransactionMetadata::default(),
            &[RuntimeCommand::CreateComponent {
                definition: section_pin.clone(),
                initial_fields: BTreeMap::from([(
                    "section_key".into(),
                    CanonicalValue::Text("intro".into()),
                )]),
                references: BTreeMap::new(),
            }],
        )
        .unwrap();
    let sec_id = sec_create
        .created
        .iter()
        .find_map(|c| match c {
            CreatedIdentity::Component(id) => Some(*id),
            _ => None,
        })
        .unwrap();
    let sec_attach = seeder
        .transact(
            TransactionMetadata::default(),
            &[RuntimeCommand::AttachComponent {
                component_id: sec_id,
                target: PlacementTarget::ScopeRoot,
                before: BlockRef::Component(spacer_id),
                after: BlockRef::End,
            }],
        )
        .unwrap();

    send_frame(
        &mut emb_ws,
        &WireFrame::change_batch(
            emb_actor,
            doc_a(),
            scope_a(),
            10,
            vec![
                c_policy.outbound_change,
                c_reg.outbound_change,
                h1_create.outbound_change,
                h1_attach.outbound_change,
                spacer_create.outbound_change,
                spacer_attach.outbound_change,
                sec_create.outbound_change,
                sec_attach.outbound_change,
            ],
        ),
    )
    .await;
    assert_eq!(
        recv_response_for(&mut emb_ws, 10).await.frame_type,
        FrameType::Ack
    );

    // Thin read query tag 9 confirms policy active on unauthenticated relay.
    send_frame(
        &mut thin_ws,
        &WireFrame::read_query(
            thin_session,
            doc_a(),
            scope_a(),
            11,
            encode_read_query(&ReadQuery::ScopePolicy).unwrap(),
        ),
    )
    .await;
    let FramePayload::ReadResponse(rr) = recv_response_for(&mut thin_ws, 11).await.payload else {
        panic!("expected ReadResponse");
    };
    assert_eq!(
        decode_scope_policy_view(&rr.view_bytes)
            .unwrap()
            .and_then(|s| s.effective().cloned()),
        Some(policy)
    );

    // All 6 Tier 2 policy violations MUST still be refused with Nack("PolicyRefused") and ZERO
    // persistence on an unauthenticated relay!
    let baseline = provider_record_count(&provider, doc_a(), scope_a());

    let dup_id = collab_history::component_id_for_create(
        OperationId::new(ActorId::from_bytes([0x90; 16]), 1, 0).unwrap(),
    )
    .unwrap();
    let code_id = collab_history::component_id_for_create(
        OperationId::new(ActorId::from_bytes([0x91; 16]), 1, 0).unwrap(),
    )
    .unwrap();
    let h2_id = collab_history::component_id_for_create(
        OperationId::new(ActorId::from_bytes([0x92; 16]), 1, 0).unwrap(),
    )
    .unwrap();
    let h1_start = seeder
        .anchor_at(h1_text_id, 0, AnchorAssociation::BeforeConcurrent)
        .unwrap();
    let h1_end = seeder
        .anchor_at(h1_text_id, 3, AnchorAssociation::AfterConcurrent)
        .unwrap();

    let violations = [
        build_raw_change(
            &provider,
            doc_a(),
            scope_a(),
            0x90,
            1,
            vec![
                Operation::ComponentCreate(ComponentCreate {
                    definition: section_pin,
                    initial_fields: BTreeMap::from([(
                        "section_key".into(),
                        CanonicalValue::Text("intro".into()),
                    )]),
                    references: BTreeMap::new(),
                }),
                Operation::ComponentPlacement(ComponentPlacementOp {
                    component_id: dup_id,
                    action: PlacementAction::Attach {
                        target: PlacementTarget::ScopeRoot,
                        before: BlockRef::Component(sec_id),
                        after: BlockRef::End,
                    },
                }),
            ],
        ),
        build_raw_change(
            &provider,
            doc_a(),
            scope_a(),
            0x91,
            1,
            vec![
                Operation::ComponentCreate(ComponentCreate {
                    definition: code_pin,
                    initial_fields: BTreeMap::new(),
                    references: BTreeMap::new(),
                }),
                Operation::ComponentPlacement(ComponentPlacementOp {
                    component_id: code_id,
                    action: PlacementAction::Attach {
                        target: PlacementTarget::ScopeRoot,
                        before: BlockRef::Component(sec_id),
                        after: BlockRef::End,
                    },
                }),
            ],
        ),
        build_raw_change(
            &provider,
            doc_a(),
            scope_a(),
            0x92,
            1,
            vec![
                Operation::ComponentCreate(ComponentCreate {
                    definition: heading_pin,
                    initial_fields: BTreeMap::from([("level".into(), CanonicalValue::Int(2))]),
                    references: BTreeMap::new(),
                }),
                Operation::ComponentPlacement(ComponentPlacementOp {
                    component_id: h2_id,
                    action: PlacementAction::Attach {
                        target: PlacementTarget::ScopeRoot,
                        before: BlockRef::Start,
                        after: BlockRef::Component(h1_id),
                    },
                }),
            ],
        ),
        build_raw_change(
            &provider,
            doc_a(),
            scope_a(),
            0x93,
            1,
            vec![Operation::ComponentSetField(ComponentSetField {
                component_id: h1_id,
                field: "level".into(),
                key: None,
                value: MarkValue::Set(CanonicalValue::Int(2)),
            })],
        ),
        build_raw_change(
            &provider,
            doc_a(),
            scope_a(),
            0x94,
            1,
            vec![Operation::TextInsertRun(
                TextInsertRun::new(spacer_text_id, AtomRef::Start, AtomRef::End, "blocked")
                    .unwrap(),
            )],
        ),
        build_raw_change(
            &provider,
            doc_a(),
            scope_a(),
            0x95,
            1,
            vec![Operation::TextMarkSpan(TextMarkSpan {
                text_id: h1_text_id,
                start: h1_start,
                end: h1_end,
                key: "core.highlight".into(),
                value: MarkValue::Set(CanonicalValue::Bool(true)),
                boundary_mode: MarkBoundaryMode::Fixed,
                explicit_start_association: None,
                explicit_end_association: None,
            })],
        ),
    ];

    for (idx, bad_bytes) in violations.into_iter().enumerate() {
        let req_id = 20 + idx as u64;
        send_frame(
            &mut emb_ws,
            &WireFrame::change_batch(emb_actor, doc_a(), scope_a(), req_id, vec![bad_bytes]),
        )
        .await;
        let FramePayload::Nack(n) = recv_response_for(&mut emb_ws, req_id).await.payload else {
            panic!("expected PolicyRefused Nack on unauthenticated relay for violation #{idx}");
        };
        assert_eq!(n.code, "PolicyRefused");
    }

    // Thin CommandRequest violations on unauthenticated relay also return PolicyRefused!
    for (idx, cmd) in [
        RuntimeCommand::SetField {
            component_id: h1_id,
            field: "level".into(),
            key: None,
            value: MarkValue::Set(CanonicalValue::Int(2)),
        },
        RuntimeCommand::InsertText {
            text_id: spacer_text_id,
            scalar_index: 0,
            text: "blocked".into(),
        },
        RuntimeCommand::SetMark {
            text_id: h1_text_id,
            start_scalar: 0,
            end_scalar: 3,
            key: "core.highlight".into(),
            value: CanonicalValue::Bool(true),
            boundary_mode: MarkBoundaryMode::Fixed,
        },
    ]
    .iter()
    .enumerate()
    {
        let req_id = 30 + idx as u64;
        send_frame(
            &mut thin_ws,
            &WireFrame::command_execute(
                thin_session,
                doc_a(),
                scope_a(),
                req_id,
                encode_host_step(cmd).unwrap(),
                false,
                None,
            ),
        )
        .await;
        let FramePayload::Nack(n) = recv_response_for(&mut thin_ws, req_id).await.payload else {
            panic!(
                "expected PolicyRefused Nack on unauthenticated thin relay for violation #{idx}"
            );
        };
        assert_eq!(n.code, "PolicyRefused");
    }

    assert_eq!(
        provider_record_count(&provider, doc_a(), scope_a()),
        baseline
    );
    handle.abort();
}

fn mint_hs256_sub(
    subject: &str,
    doc: DocumentId,
    scope: ScopeId,
    perms: TicketPermissions,
    exp: u64,
) -> String {
    let claims = RoomTicketClaims {
        subject: subject.into(),
        document_id: doc,
        scope_id: scope,
        permissions: perms,
        expires_at: exp,
        not_before: None,
        issued_at: None,
        issuer: Some("https://auth.test".into()),
        audience: Some("arcanine-relay".into()),
        token_id: Some(format!("jti-{subject}")),
        acting_for: None,
        origin: None,
        allowed_origins: None,
        feed_scope: None,
    };
    sign_room_ticket_hs256(&claims, TEST_HS256_SECRET, Some("k-hs")).unwrap()
}

#[tokio::test]
async fn wave_b_item2_principal_attribution_thin_and_embedded_fail_closed_and_anti_spoofing() {
    use collab_history::{decode_created_identities, sha256_bytes, ChangeRecord};
    use collab_relay::ThinActorMode;
    use collab_types::{ChangeId, TransactionPrecondition};
    use collab_ws::FeedMode;
    use std::collections::BTreeMap;

    let doc = DocumentId::from_bytes([0xe1; 16]);
    let scp = ScopeId::from_bytes([0xe2; 16]);
    let exp = current_unix_secs() + 300;
    let verifier = default_hs256_verifier();

    let provider = MemoryProvider::default();
    let room = RelayRoom::recover(
        provider.clone(),
        doc,
        scp,
        ActorId::from_bytes([0xfe; 16]),
        RelayRoomConfig::default(),
    )
    .unwrap();
    let relay = WebSocketRelay::new(room).with_auth_verifier(Arc::clone(&verifier));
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

    let rw_perms = TicketPermissions {
        read: true,
        write: true,
        ..Default::default()
    };
    let ro_perms = TicketPermissions {
        read: true,
        ..Default::default()
    };

    let inspector_ticket = mint_hs256_sub("user:inspector", doc, scp, ro_perms, exp);
    let alice_ticket = mint_hs256_sub("user:alice-subject", doc, scp, rw_perms, exp);
    let svc_ticket = mint_hs256_sub("svc:gateway-subject", doc, scp, rw_perms, exp);
    let emb_ticket = mint_hs256_sub("user:embedded-bob", doc, scp, rw_perms, exp);

    // Connect an embedded replica (read-only) + a Changes-mode feed subscriber to observe every write.
    let (mut replica_ws, _) = connect_with_bearer(&url, &inspector_ticket).await.unwrap();
    let replica_actor = ActorId::from_bytes([0x01; 16]);
    send_frame(
        &mut replica_ws,
        &WireFrame::client_hello(
            replica_actor,
            doc,
            scp,
            DEFAULT_MAX_FRAME_BYTES as u64,
            official_registry(),
        ),
    )
    .await;
    assert_eq!(
        recv_frame(&mut replica_ws).await.frame_type,
        FrameType::ServerHello
    );

    let (mut feed_ws, _) = connect_with_bearer(&url, &inspector_ticket).await.unwrap();
    send_frame(
        &mut feed_ws,
        &WireFrame::client_open(doc, scp, 1, DEFAULT_MAX_FRAME_BYTES as u64, false),
    )
    .await;
    let feed_sid = recv_frame(&mut feed_ws).await.session_id;
    send_frame(
        &mut feed_ws,
        &WireFrame::feed_subscribe(feed_sid, doc, scp, 2, Some(0), FeedMode::Changes, 64),
    )
    .await;
    assert_eq!(
        recv_response_for(&mut feed_ws, 2).await.frame_type,
        FrameType::FeedBatch
    );

    // 1. Thin SessionActor (with device_id): Execute, Conditional, BulkCommand, Undo, Redo, UndoToMark.
    let (mut alice_ws, _) = connect_with_bearer(&url, &alice_ticket).await.unwrap();
    send_frame(
        &mut alice_ws,
        &WireFrame::client_open_with_options(
            doc,
            scp,
            1,
            DEFAULT_MAX_FRAME_BYTES as u64,
            false,
            Some("mac-1".into()),
            ThinActorMode::SessionActor,
        ),
    )
    .await;
    let alice_sid = recv_frame(&mut alice_ws).await.session_id;

    // 1a. Execute CreateRootText
    send_frame(
        &mut alice_ws,
        &WireFrame::command_execute(
            alice_sid,
            doc,
            scp,
            10,
            encode_host_step(&RuntimeCommand::CreateRootText).unwrap(),
            true,
            None,
        ),
    )
    .await;
    let FramePayload::CommandResponse(c1) = recv_response_for(&mut alice_ws, 10).await.payload
    else {
        panic!("expected CommandResponse for alice CreateRootText");
    };
    let text_id = match &decode_created_identities(&c1.created).unwrap()[0] {
        CreatedIdentity::RootText(id) => *id,
        other => panic!("expected RootText, got {other:?}"),
    };

    // Create undo mark right after root text creation.
    send_frame(
        &mut alice_ws,
        &WireFrame::command_create_undo_mark(alice_sid, doc, scp, 11),
    )
    .await;
    let FramePayload::UndoMarkResponse(m1) = recv_response_for(&mut alice_ws, 11).await.payload
    else {
        panic!("expected UndoMarkResponse");
    };
    let mark_id = m1.mark_id;

    // 1b. Conditional Execute (host-command tag 20)
    let cond_bytes = encode_host_command(&HostCommand::ConditionalTransaction {
        preconditions: vec![TransactionPrecondition::TextEquals {
            text_id,
            expected: String::new(),
        }],
        commands: vec![RuntimeCommand::InsertText {
            text_id,
            scalar_index: 0,
            text: "a".into(),
        }],
    })
    .unwrap();
    send_frame(
        &mut alice_ws,
        &WireFrame::command_execute(alice_sid, doc, scp, 12, cond_bytes, true, Some("g1".into())),
    )
    .await;
    let FramePayload::CommandResponse(c2) = recv_response_for(&mut alice_ws, 12).await.payload
    else {
        panic!("expected CommandResponse for alice conditional insert");
    };

    // 1c. BulkCommand upload
    let bulk_payload = encode_host_command(&HostCommand::Transaction(vec![
        RuntimeCommand::InsertText {
            text_id,
            scalar_index: 1,
            text: "b".into(),
        },
    ]))
    .unwrap();
    send_frame(
        &mut alice_ws,
        &WireFrame::bulk_command_start(
            alice_sid,
            doc,
            scp,
            13,
            1,
            bulk_payload.len() as u64,
            sha256_bytes(&bulk_payload),
            true,
            Some("g2".into()),
        ),
    )
    .await;
    send_frame(
        &mut alice_ws,
        &WireFrame::bulk_command_chunk(alice_sid, doc, scp, 14, 1, 0, bulk_payload, true),
    )
    .await;
    send_frame(
        &mut alice_ws,
        &WireFrame::bulk_command_commit(alice_sid, doc, scp, 15, 1),
    )
    .await;
    let FramePayload::CommandResponse(c3) = recv_response_for(&mut alice_ws, 15).await.payload
    else {
        panic!("expected CommandResponse for alice bulk commit");
    };

    // 1d. Undo, Redo, UndoToMark
    send_frame(
        &mut alice_ws,
        &WireFrame::command_undo(alice_sid, doc, scp, 16),
    )
    .await;
    let FramePayload::CommandResponse(c_undo) = recv_response_for(&mut alice_ws, 16).await.payload
    else {
        panic!("expected CommandResponse for alice undo");
    };
    send_frame(
        &mut alice_ws,
        &WireFrame::command_redo(alice_sid, doc, scp, 17),
    )
    .await;
    let FramePayload::CommandResponse(c_redo) = recv_response_for(&mut alice_ws, 17).await.payload
    else {
        panic!("expected CommandResponse for alice redo");
    };
    send_frame(
        &mut alice_ws,
        &WireFrame::command_undo_to_mark(alice_sid, doc, scp, 18, mark_id),
    )
    .await;
    let FramePayload::UndoMarkResponse(c_utm) = recv_response_for(&mut alice_ws, 18).await.payload
    else {
        panic!("expected UndoMarkResponse for alice undoToMark");
    };
    assert!(!c_utm.change_ids.is_empty());

    // 2. Thin ServiceWriter: Execute + Conditional + BulkCommand.
    let (mut svc_ws, _) = connect_with_bearer(&url, &svc_ticket).await.unwrap();
    send_frame(
        &mut svc_ws,
        &WireFrame::client_open_with_options(
            doc,
            scp,
            1,
            DEFAULT_MAX_FRAME_BYTES as u64,
            false,
            None,
            ThinActorMode::ServiceWriter,
        ),
    )
    .await;
    let svc_sid = recv_frame(&mut svc_ws).await.session_id;

    send_frame(
        &mut svc_ws,
        &WireFrame::command_execute(
            svc_sid,
            doc,
            scp,
            20,
            encode_host_step(&RuntimeCommand::InsertText {
                text_id,
                scalar_index: 0,
                text: "S".into(),
            })
            .unwrap(),
            false,
            None,
        ),
    )
    .await;
    let FramePayload::CommandResponse(s1) = recv_response_for(&mut svc_ws, 20).await.payload else {
        panic!("expected CommandResponse for service-writer execute");
    };
    let svc_bulk = encode_host_command(&HostCommand::Transaction(vec![
        RuntimeCommand::InsertText {
            text_id,
            scalar_index: 1,
            text: "W".into(),
        },
    ]))
    .unwrap();
    send_frame(
        &mut svc_ws,
        &WireFrame::bulk_command_start(
            svc_sid,
            doc,
            scp,
            21,
            2,
            svc_bulk.len() as u64,
            sha256_bytes(&svc_bulk),
            false,
            None,
        ),
    )
    .await;
    send_frame(
        &mut svc_ws,
        &WireFrame::bulk_command_chunk(svc_sid, doc, scp, 22, 2, 0, svc_bulk, true),
    )
    .await;
    send_frame(
        &mut svc_ws,
        &WireFrame::bulk_command_commit(svc_sid, doc, scp, 23, 2),
    )
    .await;
    let FramePayload::CommandResponse(s2) = recv_response_for(&mut svc_ws, 23).await.payload else {
        panic!("expected CommandResponse for service-writer bulk");
    };

    // Build expected attribution map for all thin writes above.
    let mut expected_principal: BTreeMap<ChangeId, (&str, &str)> = BTreeMap::new();
    expected_principal.insert(c1.change_id.unwrap(), ("user:alice-subject", "thin"));
    expected_principal.insert(c2.change_id.unwrap(), ("user:alice-subject", "thin"));
    expected_principal.insert(c3.change_id.unwrap(), ("user:alice-subject", "thin"));
    expected_principal.insert(c_undo.change_id.unwrap(), ("user:alice-subject", "undo"));
    expected_principal.insert(c_redo.change_id.unwrap(), ("user:alice-subject", "redo"));
    for cid in &c_utm.change_ids {
        expected_principal.insert(*cid, ("user:alice-subject", "undo"));
    }
    expected_principal.insert(
        s1.change_id.unwrap(),
        ("svc:gateway-subject", "service-writer"),
    );
    expected_principal.insert(
        s2.change_id.unwrap(),
        ("svc:gateway-subject", "service-writer"),
    );

    // Verify BOTH the embedded replica AND the Changes-mode feed received EVERY change with exact principal_id & origin!
    let total_expected = expected_principal.len();
    let mut replica_seen: BTreeMap<ChangeId, ChangeRecord> = BTreeMap::new();
    while replica_seen.len() < total_expected {
        let f = recv_frame(&mut replica_ws).await;
        if let FramePayload::ChangeBatch { changes, .. } = f.payload {
            for raw in changes {
                let rec = ChangeRecord::decode(&raw).unwrap();
                replica_seen.insert(rec.id(), rec);
            }
        }
    }
    let mut feed_seen: BTreeMap<ChangeId, ChangeRecord> = BTreeMap::new();
    while feed_seen.len() < total_expected {
        let f = recv_frame(&mut feed_ws).await;
        if let FramePayload::FeedBatch(batch) = f.payload {
            for entry in batch.entries {
                let rec = ChangeRecord::decode(entry.canonical_bytes.as_ref().unwrap()).unwrap();
                feed_seen.insert(rec.id(), rec);
            }
        }
    }
    for (cid, (exp_sub, exp_origin)) in &expected_principal {
        for (source, map) in [("replica", &replica_seen), ("feed", &feed_seen)] {
            let rec = map
                .get(cid)
                .unwrap_or_else(|| panic!("{source} missing expected change {cid:?}"));
            assert_eq!(
                rec.body().metadata().principal_id,
                Some(MetadataValue::Text((*exp_sub).to_owned())),
                "{source} principal_id mismatch for {cid:?}"
            );
            assert_eq!(
                rec.body().metadata().origin.as_deref(),
                Some(*exp_origin),
                "{source} origin mismatch for {cid:?}"
            );
        }
    }

    // 3. Embedded fail-closed enforcement (allow_unattributed_embedded = false by default):
    let (mut emb_ws, _) = connect_with_bearer(&url, &emb_ticket).await.unwrap();
    let emb_actor = ActorId::from_bytes([0x09; 16]);
    send_frame(
        &mut emb_ws,
        &WireFrame::client_hello(
            emb_actor,
            doc,
            scp,
            DEFAULT_MAX_FRAME_BYTES as u64,
            official_registry(),
        ),
    )
    .await;
    assert_eq!(
        recv_frame(&mut emb_ws).await.frame_type,
        FrameType::ServerHello
    );

    let make_emb_change = |actor_byte: u8, principal: Option<MetadataValue>| {
        use collab_history::{ChangeBody, ChangeBodyInit};
        use collab_types::{ChangeMetadata, Operation, TransactionId};
        ChangeBody::new(ChangeBodyInit {
            document_id: doc,
            scope_id: scp,
            actor_id: ActorId::from_bytes([actor_byte; 16]),
            actor_sequence: 1,
            dependencies: provider_heads(&provider, doc, scp),
            transaction_id: TransactionId::from_bytes([actor_byte; 16]),
            metadata: ChangeMetadata {
                principal_id: principal,
                ..ChangeMetadata::default()
            },
            operations: vec![Operation::RootTextCreate],
        })
        .unwrap()
        .canonical_bytes()
        .unwrap()
    };

    let count_before_emb = provider_record_count(&provider, doc, scp);

    // 3a. Missing principal_id -> Forbidden reason=principal_required; on ALL 3 embedded write frames!
    let unattributed = make_emb_change(0x31, None);
    send_frame(
        &mut emb_ws,
        &WireFrame::change_batch(emb_actor, doc, scp, 30, vec![unattributed.clone()]),
    )
    .await;
    let FramePayload::Nack(n) = recv_response_for(&mut emb_ws, 30).await.payload else {
        panic!("expected Forbidden Nack for unattributed ChangeBatch");
    };
    assert_eq!(n.code, "Forbidden");
    assert!(n.diagnostic.contains("reason=principal_required;"), "{n:?}");

    send_frame(
        &mut emb_ws,
        &WireFrame::conditional_change_batch(
            emb_actor,
            doc,
            scp,
            31,
            vec![unattributed.clone()],
            vec![TransactionPrecondition::TextEquals {
                text_id,
                expected: "SW".into(),
            }],
        ),
    )
    .await;
    let FramePayload::Nack(n) = recv_response_for(&mut emb_ws, 31).await.payload else {
        panic!("expected Forbidden Nack for unattributed ConditionalChangeBatch");
    };
    assert_eq!(n.code, "Forbidden");
    assert!(n.diagnostic.contains("reason=principal_required;"), "{n:?}");

    let gid1 = [0x41; 16];
    send_frame(
        &mut emb_ws,
        &WireFrame::change_group_start(emb_actor, doc, scp, 32, gid1, 1, unattributed.len() as u64),
    )
    .await;
    send_frame(
        &mut emb_ws,
        &WireFrame::change_group_chunk(emb_actor, doc, scp, 33, gid1, 0, vec![unattributed], true),
    )
    .await;
    send_frame(
        &mut emb_ws,
        &WireFrame::change_group_commit(emb_actor, doc, scp, 34, gid1),
    )
    .await;
    let FramePayload::Nack(n) = recv_response_for(&mut emb_ws, 34).await.payload else {
        panic!("expected Forbidden Nack for unattributed ChangeGroupCommit");
    };
    assert_eq!(n.code, "Forbidden");
    assert!(n.diagnostic.contains("reason=principal_required;"), "{n:?}");

    // 3b. Spoofed principal_id (wrong text OR bytes variant) -> Forbidden reason=principal_mismatch;
    for (req_base, bad_principal) in [
        (40u64, MetadataValue::Text("user:spoofed".into())),
        (45u64, MetadataValue::Bytes(b"user:embedded-bob".to_vec())),
    ] {
        let spoofed = make_emb_change(0x32 + (req_base as u8), Some(bad_principal));
        send_frame(
            &mut emb_ws,
            &WireFrame::change_batch(emb_actor, doc, scp, req_base, vec![spoofed.clone()]),
        )
        .await;
        let FramePayload::Nack(n) = recv_response_for(&mut emb_ws, req_base).await.payload else {
            panic!("expected Forbidden Nack for spoofed ChangeBatch");
        };
        assert_eq!(n.code, "Forbidden");
        assert!(n.diagnostic.contains("reason=principal_mismatch;"), "{n:?}");

        send_frame(
            &mut emb_ws,
            &WireFrame::conditional_change_batch(
                emb_actor,
                doc,
                scp,
                req_base + 1,
                vec![spoofed.clone()],
                vec![TransactionPrecondition::TextEquals {
                    text_id,
                    expected: "SW".into(),
                }],
            ),
        )
        .await;
        let FramePayload::Nack(n) = recv_response_for(&mut emb_ws, req_base + 1).await.payload
        else {
            panic!("expected Forbidden Nack for spoofed ConditionalChangeBatch");
        };
        assert_eq!(n.code, "Forbidden");
        assert!(n.diagnostic.contains("reason=principal_mismatch;"), "{n:?}");
    }
    // Multi-record batch with one valid record followed by one mismatched record must reject
    // atomically without persisting the valid record!
    let valid_first = make_emb_change(0x4e, Some(MetadataValue::Text("user:embedded-bob".into())));
    let spoofed_second = make_emb_change(0x4f, Some(MetadataValue::Text("user:spoofed".into())));
    send_frame(
        &mut emb_ws,
        &WireFrame::change_batch(emb_actor, doc, scp, 49, vec![valid_first, spoofed_second]),
    )
    .await;
    let FramePayload::Nack(n) = recv_response_for(&mut emb_ws, 49).await.payload else {
        panic!("expected Forbidden Nack for mixed valid+spoofed ChangeBatch");
    };
    assert_eq!(n.code, "Forbidden");
    assert!(n.diagnostic.contains("reason=principal_mismatch;"), "{n:?}");
    assert_eq!(
        provider_record_count(&provider, doc, scp),
        count_before_emb,
        "refused unattributed/spoofed embedded writes (including mixed batch) must persist zero changes"
    );

    // 3c. Matching principal_id succeeds on ChangeBatch, ConditionalChangeBatch, and ChangeGroupCommit!
    let ok_batch = make_emb_change(0x51, Some(MetadataValue::Text("user:embedded-bob".into())));
    send_frame(
        &mut emb_ws,
        &WireFrame::change_batch(emb_actor, doc, scp, 50, vec![ok_batch]),
    )
    .await;
    assert_eq!(
        recv_response_for(&mut emb_ws, 50).await.frame_type,
        FrameType::Ack
    );

    let ok_cond = make_emb_change(0x52, Some(MetadataValue::Text("user:embedded-bob".into())));
    send_frame(
        &mut emb_ws,
        &WireFrame::conditional_change_batch(
            emb_actor,
            doc,
            scp,
            51,
            vec![ok_cond],
            vec![TransactionPrecondition::TextEquals {
                text_id,
                expected: "SW".into(),
            }],
        ),
    )
    .await;
    assert_eq!(
        recv_response_for(&mut emb_ws, 51).await.frame_type,
        FrameType::Ack
    );

    let ok_group = make_emb_change(0x53, Some(MetadataValue::Text("user:embedded-bob".into())));
    let gid2 = [0x42; 16];
    send_frame(
        &mut emb_ws,
        &WireFrame::change_group_start(emb_actor, doc, scp, 52, gid2, 1, ok_group.len() as u64),
    )
    .await;
    send_frame(
        &mut emb_ws,
        &WireFrame::change_group_chunk(emb_actor, doc, scp, 53, gid2, 0, vec![ok_group], true),
    )
    .await;
    send_frame(
        &mut emb_ws,
        &WireFrame::change_group_commit(emb_actor, doc, scp, 54, gid2),
    )
    .await;
    assert_eq!(
        recv_response_for(&mut emb_ws, 54).await.frame_type,
        FrameType::Ack
    );
    assert_eq!(
        provider_record_count(&provider, doc, scp),
        count_before_emb + 3
    );

    srv.abort();

    // 4. Dev opt-out (allow_unattributed_embedded = true): missing principal_id is allowed,
    //    but spoofed principal_id != ticket.sub is STILL ALWAYS refused!
    let provider2 = MemoryProvider::default();
    let room2 = RelayRoom::recover(
        provider2.clone(),
        doc,
        scp,
        ActorId::from_bytes([0xfd; 16]),
        RelayRoomConfig::default(),
    )
    .unwrap();
    let relay2 = WebSocketRelay::new(room2)
        .with_auth_verifier(verifier)
        .with_allow_unattributed_embedded(true);
    let listener2 = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url2 = format!("ws://{}", listener2.local_addr().unwrap());
    let relay2_srv = relay2.clone();
    let srv2 = tokio::spawn(async move {
        while let Ok((stream, _)) = listener2.accept().await {
            let r = relay2_srv.clone();
            tokio::spawn(async move {
                let _ = r.accept_socket(stream).await;
            });
        }
    });

    let (mut emb2, _) = connect_with_bearer(&url2, &emb_ticket).await.unwrap();
    send_frame(
        &mut emb2,
        &WireFrame::client_hello(
            emb_actor,
            doc,
            scp,
            DEFAULT_MAX_FRAME_BYTES as u64,
            official_registry(),
        ),
    )
    .await;
    assert_eq!(
        recv_frame(&mut emb2).await.frame_type,
        FrameType::ServerHello
    );

    let unattr2 = build_raw_change_with_principal(
        &provider2,
        doc,
        scp,
        0x61,
        1,
        None,
        vec![collab_types::Operation::RootTextCreate],
    );
    send_frame(
        &mut emb2,
        &WireFrame::change_batch(emb_actor, doc, scp, 60, vec![unattr2]),
    )
    .await;
    assert_eq!(
        recv_response_for(&mut emb2, 60).await.frame_type,
        FrameType::Ack,
        "allow_unattributed_embedded=true must admit missing principal_id"
    );

    let spoofed2 = build_raw_change_with_principal(
        &provider2,
        doc,
        scp,
        0x62,
        1,
        Some("user:spoofed"),
        vec![collab_types::Operation::RootTextCreate],
    );
    send_frame(
        &mut emb2,
        &WireFrame::change_batch(emb_actor, doc, scp, 61, vec![spoofed2]),
    )
    .await;
    let FramePayload::Nack(n) = recv_response_for(&mut emb2, 61).await.payload else {
        panic!("expected Forbidden Nack for spoofed principal even when allow_unattributed_embedded=true");
    };
    assert_eq!(n.code, "Forbidden");
    assert!(n.diagnostic.contains("reason=principal_mismatch;"), "{n:?}");
    srv2.abort();
}

#[tokio::test]
async fn wave_b_item3a_and_item4_protected_initial_fields_and_registry_gate() {
    use collab_history::sha256_bytes;
    use collab_types::{
        CanonicalValue, ComponentCreate, DefinitionKey, Operation, ProtectedDefinitionRule,
        RegistryAppend, ScopePolicyV1,
    };
    use std::collections::{BTreeMap, BTreeSet};

    let doc = DocumentId::from_bytes([0xf1; 16]);
    let scp = ScopeId::from_bytes([0xf2; 16]);
    let exp = current_unix_secs() + 300;
    let verifier = default_hs256_verifier();

    let rw_ticket = mint_hs256_sub(
        "user:ordinary",
        doc,
        scp,
        TicketPermissions {
            read: true,
            write: true,
            ..Default::default()
        },
        exp,
    );
    let structural_ticket = mint_hs256_sub(
        "user:admin",
        doc,
        scp,
        TicketPermissions {
            read: true,
            write: true,
            structural: true,
            ..Default::default()
        },
        exp,
    );

    let (section_manifest, _) = irrumpe_section_manifest();
    // Conflicting manifest: same key `com.irrumpe.section@1`, different body (different field).
    let conflicting_section_manifest = {
        let mut raw = collab_snapshot::kernel::ComponentRegistry::official()
            .definition(&collab_snapshot::kernel::ComponentDefinitionKey {
                type_id: "core.paragraph".into(),
                schema_version: 1,
            })
            .unwrap()
            .manifest()
            .unwrap();
        if let CanonicalValue::Map(ref mut entries) = raw {
            for (k, v) in entries.iter_mut() {
                if *k == CanonicalValue::Text("type_id".into()) {
                    *v = CanonicalValue::Text("com.irrumpe.section".into());
                }
            }
        }
        raw
    };
    let rogue_manifest = {
        let mut raw = collab_snapshot::kernel::ComponentRegistry::official()
            .definition(&collab_snapshot::kernel::ComponentDefinitionKey {
                type_id: "core.paragraph".into(),
                schema_version: 1,
            })
            .unwrap()
            .manifest()
            .unwrap();
        if let CanonicalValue::Map(ref mut entries) = raw {
            for (k, v) in entries.iter_mut() {
                if *k == CanonicalValue::Text("type_id".into()) {
                    *v = CanonicalValue::Text("com.evil.block".into());
                }
            }
        }
        raw
    };
    let image_pin = official_pin_for_test("core.image");

    let provider = MemoryProvider::default();
    // Default RelayRoomConfig now has refuse_conflicting_definitions = true!
    let default_cfg = RelayRoomConfig::default();
    assert!(default_cfg.refuse_conflicting_definitions);
    let room = RelayRoom::recover(
        provider.clone(),
        doc,
        scp,
        ActorId::from_bytes([0xfe; 16]),
        default_cfg,
    )
    .unwrap();
    let relay = WebSocketRelay::new(room).with_auth_verifier(Arc::clone(&verifier));
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", listener.local_addr().unwrap());
    let relay_srv = relay.clone();
    let srv = tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let r = relay_srv.clone();
            tokio::spawn(async move {
                let _ = r.accept_socket(stream).await;
            });
        }
    });

    let (mut ord_thin, _) = connect_with_bearer(&url, &rw_ticket).await.unwrap();
    send_frame(
        &mut ord_thin,
        &WireFrame::client_open(doc, scp, 1, DEFAULT_MAX_FRAME_BYTES as u64, false),
    )
    .await;
    let ord_thin_sid = recv_frame(&mut ord_thin).await.session_id;

    let (mut ord_emb, _) = connect_with_bearer(&url, &rw_ticket).await.unwrap();
    let ord_emb_actor = ActorId::from_bytes([0x21; 16]);
    send_frame(
        &mut ord_emb,
        &WireFrame::client_hello(
            ord_emb_actor,
            doc,
            scp,
            DEFAULT_MAX_FRAME_BYTES as u64,
            official_registry(),
        ),
    )
    .await;
    assert_eq!(
        recv_frame(&mut ord_emb).await.frame_type,
        FrameType::ServerHello
    );

    let (mut adm_thin, _) = connect_with_bearer(&url, &structural_ticket).await.unwrap();
    send_frame(
        &mut adm_thin,
        &WireFrame::client_open(doc, scp, 1, DEFAULT_MAX_FRAME_BYTES as u64, false),
    )
    .await;
    let adm_thin_sid = recv_frame(&mut adm_thin).await.session_id;

    let (mut adm_emb, _) = connect_with_bearer(&url, &structural_ticket).await.unwrap();
    let adm_emb_actor = ActorId::from_bytes([0x22; 16]);
    send_frame(
        &mut adm_emb,
        &WireFrame::client_hello(
            adm_emb_actor,
            doc,
            scp,
            DEFAULT_MAX_FRAME_BYTES as u64,
            official_registry(),
        ),
    )
    .await;
    assert_eq!(
        recv_frame(&mut adm_emb).await.frame_type,
        FrameType::ServerHello
    );

    // 1. BEFORE scope_policy is set: [read, write] is refused on op 131 over thin Execute,
    //    thin BulkCommand, AND embedded ChangeBatch!
    let rogue_step = encode_host_step(&RuntimeCommand::AppendRegistryDefinitions {
        definitions: vec![rogue_manifest.clone()],
    })
    .unwrap();
    send_frame(
        &mut ord_thin,
        &WireFrame::command_execute(ord_thin_sid, doc, scp, 10, rogue_step.clone(), false, None),
    )
    .await;
    let FramePayload::Nack(n) = recv_response_for(&mut ord_thin, 10).await.payload else {
        panic!("expected Forbidden Nack for pre-policy thin op 131");
    };
    assert_eq!(n.code, "Forbidden");

    send_frame(
        &mut ord_thin,
        &WireFrame::bulk_command_start(
            ord_thin_sid,
            doc,
            scp,
            11,
            1,
            rogue_step.len() as u64,
            sha256_bytes(&rogue_step),
            false,
            None,
        ),
    )
    .await;
    send_frame(
        &mut ord_thin,
        &WireFrame::bulk_command_chunk(ord_thin_sid, doc, scp, 12, 1, 0, rogue_step.clone(), true),
    )
    .await;
    send_frame(
        &mut ord_thin,
        &WireFrame::bulk_command_commit(ord_thin_sid, doc, scp, 13, 1),
    )
    .await;
    let FramePayload::Nack(n) = recv_response_for(&mut ord_thin, 13).await.payload else {
        panic!("expected Forbidden Nack for pre-policy thin bulk op 131");
    };
    assert_eq!(n.code, "Forbidden");

    let ord_reg_emb = build_raw_change_with_principal(
        &provider,
        doc,
        scp,
        0x31,
        1,
        Some("user:ordinary"),
        vec![Operation::RegistryAppend(RegistryAppend {
            definitions: vec![rogue_manifest.clone()],
        })],
    );
    send_frame(
        &mut ord_emb,
        &WireFrame::change_batch(ord_emb_actor, doc, scp, 14, vec![ord_reg_emb]),
    )
    .await;
    let FramePayload::Nack(n) = recv_response_for(&mut ord_emb, 14).await.payload else {
        panic!("expected Forbidden Nack for pre-policy embedded op 131");
    };
    assert_eq!(n.code, "Forbidden");
    assert_eq!(provider_record_count(&provider, doc, scp), 0);

    // 2. Structural registers com.irrumpe.section@1 and sets scope_policy protecting
    //    core.image@1 fields ["blob", "source_url", "url"].
    send_frame(
        &mut adm_thin,
        &WireFrame::command_execute(
            adm_thin_sid,
            doc,
            scp,
            20,
            encode_host_step(&RuntimeCommand::AppendRegistryDefinitions {
                definitions: vec![section_manifest.clone()],
            })
            .unwrap(),
            false,
            None,
        ),
    )
    .await;
    assert_eq!(
        recv_response_for(&mut adm_thin, 20).await.frame_type,
        FrameType::CommandResponse
    );
    let media_policy = ScopePolicyV1 {
        scope_root: None,
        protected_definitions: vec![ProtectedDefinitionRule {
            definition: DefinitionKey {
                type_id: "core.image".into(),
                schema_version: 1,
            },
            protected_actions: BTreeSet::new(),
            protected_fields: BTreeSet::from(["blob".into(), "source_url".into(), "url".into()]),
        }],
        text_policy_overrides: Vec::new(),
    };
    send_frame(
        &mut adm_thin,
        &WireFrame::command_execute(
            adm_thin_sid,
            doc,
            scp,
            21,
            encode_host_step(&RuntimeCommand::SetScopePolicy(media_policy)).unwrap(),
            false,
            None,
        ),
    )
    .await;
    assert_eq!(
        recv_response_for(&mut adm_thin, 21).await.frame_type,
        FrameType::CommandResponse
    );

    // 3. Item 3(a): [read, write] CANNOT create core.image@1 with url, source_url, or blob
    //    (thin + embedded), CAN create with asset_ref + alt, and structural CAN create with url.
    let count_before_media = provider_record_count(&provider, doc, scp);
    for (idx, (field, val)) in [
        (
            "url",
            CanonicalValue::Text("https://evil.example/x.png".into()),
        ),
        (
            "source_url",
            CanonicalValue::Text("https://evil.example/y.png".into()),
        ),
        (
            "blob",
            CanonicalValue::Map(vec![(
                CanonicalValue::Text("external_url".into()),
                CanonicalValue::Text("https://evil.example/z.png".into()),
            )]),
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let req_thin = 30 + idx as u64;
        send_frame(
            &mut ord_thin,
            &WireFrame::command_execute(
                ord_thin_sid,
                doc,
                scp,
                req_thin,
                encode_host_step(&RuntimeCommand::CreateComponent {
                    definition: image_pin.clone(),
                    initial_fields: BTreeMap::from([(field.into(), val.clone())]),
                    references: BTreeMap::new(),
                })
                .unwrap(),
                false,
                None,
            ),
        )
        .await;
        let FramePayload::Nack(n) = recv_response_for(&mut ord_thin, req_thin).await.payload else {
            panic!("expected Forbidden Nack for thin protected initial field {field}");
        };
        assert_eq!(n.code, "Forbidden");

        let req_emb = 35 + idx as u64;
        let bad_img = build_raw_change_with_principal(
            &provider,
            doc,
            scp,
            0x40 + idx as u8,
            1,
            Some("user:ordinary"),
            vec![Operation::ComponentCreate(ComponentCreate {
                definition: image_pin.clone(),
                initial_fields: BTreeMap::from([(field.into(), val)]),
                references: BTreeMap::new(),
            })],
        );
        send_frame(
            &mut ord_emb,
            &WireFrame::change_batch(ord_emb_actor, doc, scp, req_emb, vec![bad_img]),
        )
        .await;
        let FramePayload::Nack(n) = recv_response_for(&mut ord_emb, req_emb).await.payload else {
            panic!("expected Forbidden Nack for embedded protected initial field {field}");
        };
        assert_eq!(n.code, "Forbidden");
    }
    assert_eq!(
        provider_record_count(&provider, doc, scp),
        count_before_media
    );

    // Ordinary writer CAN create core.image@1 with asset_ref + alt!
    send_frame(
        &mut ord_thin,
        &WireFrame::command_execute(
            ord_thin_sid,
            doc,
            scp,
            39,
            encode_host_step(&RuntimeCommand::CreateComponent {
                definition: image_pin.clone(),
                initial_fields: BTreeMap::from([
                    ("asset_ref".into(), CanonicalValue::Text("asset-ok".into())),
                    ("alt".into(), CanonicalValue::Text("Safe image".into())),
                ]),
                references: BTreeMap::new(),
            })
            .unwrap(),
            false,
            None,
        ),
    )
    .await;
    assert_eq!(
        recv_response_for(&mut ord_thin, 39).await.frame_type,
        FrameType::CommandResponse
    );

    // Structural writer CAN create core.image@1 with protected initial_fields!
    send_frame(
        &mut adm_thin,
        &WireFrame::command_execute(
            adm_thin_sid,
            doc,
            scp,
            40,
            encode_host_step(&RuntimeCommand::CreateComponent {
                definition: image_pin,
                initial_fields: BTreeMap::from([(
                    "url".into(),
                    CanonicalValue::Text("https://trusted.example/img.png".into()),
                )]),
                references: BTreeMap::new(),
            })
            .unwrap(),
            false,
            None,
        ),
    )
    .await;
    assert_eq!(
        recv_response_for(&mut adm_thin, 40).await.frame_type,
        FrameType::CommandResponse
    );

    // 4. Item 4(a) AFTER scope_policy: [read, write] STILL refused on new custom def AND
    //    conflicting def (mirrors Irrumpe policy/12-registry-gate.ts).
    let count_before_reg_post = provider_record_count(&provider, doc, scp);
    for (idx, manifest) in [rogue_manifest, conflicting_section_manifest.clone()]
        .into_iter()
        .enumerate()
    {
        let req_id = 50 + idx as u64;
        send_frame(
            &mut ord_thin,
            &WireFrame::command_execute(
                ord_thin_sid,
                doc,
                scp,
                req_id,
                encode_host_step(&RuntimeCommand::AppendRegistryDefinitions {
                    definitions: vec![manifest],
                })
                .unwrap(),
                false,
                None,
            ),
        )
        .await;
        let FramePayload::Nack(n) = recv_response_for(&mut ord_thin, req_id).await.payload else {
            panic!("expected Forbidden Nack for post-policy ordinary op 131 #{idx}");
        };
        assert_eq!(n.code, "Forbidden");
    }

    // 5. Item 4(b): Even structural is refused on conflicting com.irrumpe.section@1 by default
    //    (refuse_conflicting_definitions = true) over BOTH thin and embedded!
    send_frame(
        &mut adm_thin,
        &WireFrame::command_execute(
            adm_thin_sid,
            doc,
            scp,
            60,
            encode_host_step(&RuntimeCommand::AppendRegistryDefinitions {
                definitions: vec![conflicting_section_manifest.clone()],
            })
            .unwrap(),
            false,
            None,
        ),
    )
    .await;
    let FramePayload::Nack(n) = recv_response_for(&mut adm_thin, 60).await.payload else {
        panic!("expected DefinitionKeyConflict Nack for structural thin conflicting def");
    };
    assert_eq!(n.code, "DefinitionKeyConflict");

    let conflict_emb = build_raw_change_with_principal(
        &provider,
        doc,
        scp,
        0x55,
        1,
        Some("user:admin"),
        vec![Operation::RegistryAppend(RegistryAppend {
            definitions: vec![conflicting_section_manifest.clone()],
        })],
    );
    send_frame(
        &mut adm_emb,
        &WireFrame::change_batch(adm_emb_actor, doc, scp, 61, vec![conflict_emb]),
    )
    .await;
    let FramePayload::Nack(n) = recv_response_for(&mut adm_emb, 61).await.payload else {
        panic!("expected DefinitionKeyConflict Nack for structural embedded conflicting def");
    };
    assert_eq!(n.code, "DefinitionKeyConflict");
    assert_eq!(
        provider_record_count(&provider, doc, scp),
        count_before_reg_post
    );

    // Idempotent same-hash re-append of com.irrumpe.section@1 MUST succeed under default
    // refuse_conflicting_definitions = true (over both thin and embedded)!
    send_frame(
        &mut adm_thin,
        &WireFrame::command_execute(
            adm_thin_sid,
            doc,
            scp,
            62,
            encode_host_step(&RuntimeCommand::AppendRegistryDefinitions {
                definitions: vec![section_manifest.clone()],
            })
            .unwrap(),
            false,
            None,
        ),
    )
    .await;
    assert_eq!(
        recv_response_for(&mut adm_thin, 62).await.frame_type,
        FrameType::CommandResponse,
        "idempotent same-hash thin re-append must succeed under refuse_conflicting_definitions=true"
    );
    let idemp_emb = build_raw_change_with_principal(
        &provider,
        doc,
        scp,
        0x56,
        1,
        Some("user:admin"),
        vec![Operation::RegistryAppend(RegistryAppend {
            definitions: vec![section_manifest.clone()],
        })],
    );
    send_frame(
        &mut adm_emb,
        &WireFrame::change_batch(adm_emb_actor, doc, scp, 63, vec![idemp_emb]),
    )
    .await;
    assert_eq!(
        recv_response_for(&mut adm_emb, 63).await.frame_type,
        FrameType::Ack,
        "idempotent same-hash embedded re-append must succeed under refuse_conflicting_definitions=true"
    );
    srv.abort();

    // 6. With opt-out (refuse_conflicting_definitions = false), structural CAN append conflicting def.
    let provider2 = MemoryProvider::default();
    let room2 = RelayRoom::recover(
        provider2,
        doc,
        scp,
        ActorId::from_bytes([0xfc; 16]),
        RelayRoomConfig {
            refuse_conflicting_definitions: false,
            ..RelayRoomConfig::default()
        },
    )
    .unwrap();
    let relay2 = WebSocketRelay::new(room2).with_auth_verifier(verifier);
    let listener2 = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url2 = format!("ws://{}", listener2.local_addr().unwrap());
    let relay2_srv = relay2.clone();
    let srv2 = tokio::spawn(async move {
        while let Ok((stream, _)) = listener2.accept().await {
            let r = relay2_srv.clone();
            tokio::spawn(async move {
                let _ = r.accept_socket(stream).await;
            });
        }
    });
    let (mut adm2, _) = connect_with_bearer(&url2, &structural_ticket)
        .await
        .unwrap();
    send_frame(
        &mut adm2,
        &WireFrame::client_open(doc, scp, 1, DEFAULT_MAX_FRAME_BYTES as u64, false),
    )
    .await;
    let adm2_sid = recv_frame(&mut adm2).await.session_id;
    for (req_id, def) in [
        (70u64, section_manifest),
        (71u64, conflicting_section_manifest),
    ] {
        send_frame(
            &mut adm2,
            &WireFrame::command_execute(
                adm2_sid,
                doc,
                scp,
                req_id,
                encode_host_step(&RuntimeCommand::AppendRegistryDefinitions {
                    definitions: vec![def],
                })
                .unwrap(),
                false,
                None,
            ),
        )
        .await;
        assert_eq!(
            recv_response_for(&mut adm2, req_id).await.frame_type,
            FrameType::CommandResponse
        );
    }
    srv2.abort();
}

#[tokio::test]
async fn alpha5_e2e_multi_feed_log_id_idempotency_attribution_preconds_and_lineage_restore() {
    use collab_history::{encode_host_command, encode_read_query, HostCommand, ReadQuery};
    use collab_provider::{DurableDocumentStore, LogId, MemoryProvider};
    use collab_snapshot::kernel::{ComponentDefinition, ComponentDefinitionKey, ComponentRegistry};
    use collab_types::{CanonicalValue, KernelStateHash, TransactionPrecondition};
    use collab_ws::auth::FeedScope;
    use collab_ws::{FeedMode, MultiFeedEventKind};

    let verifier = default_hs256_verifier();
    let provider = MemoryProvider::default();
    let config = MultiRoomRelayConfig {
        room_config: RelayRoomConfig {
            seal_policy: SealPolicy::Anytime,
            ..RelayRoomConfig::default()
        },
        auth_verifier: Some(verifier.clone()),
        ..MultiRoomRelayConfig::default()
    };
    let relay = MultiRoomWebSocketRelay::new(provider.clone(), config);
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("ws://{}", listener.local_addr().unwrap());
    let relay_srv = relay.clone();
    let srv = tokio::spawn(async move {
        while let Ok((stream, _)) = listener.accept().await {
            let r = relay_srv.clone();
            tokio::spawn(async move {
                let _ = r.accept_socket(stream).await;
            });
        }
    });

    let exp = current_unix_secs() + 600;
    let doc1 = DocumentId::from_bytes([0xd1; 16]);
    let s1 = ScopeId::from_bytes([0x51; 16]);
    let s2 = ScopeId::from_bytes([0x52; 16]);
    let s3 = ScopeId::from_bytes([0x53; 16]);
    let doc2 = DocumentId::from_bytes([0xd2; 16]);
    let s2_doc2 = ScopeId::from_bytes([0x61; 16]);

    // 1. Item 4: Feed-only ticket rejected on normal room handshake, accepted on multi-feed.
    let feed_all_ticket = sign_room_ticket_hs256(
        &RoomTicketClaims {
            subject: "svc:projector".into(),
            document_id: DocumentId::from_bytes([0u8; 16]),
            scope_id: ScopeId::from_bytes([0u8; 16]),
            permissions: TicketPermissions::from_strings(["read"]).unwrap(),
            expires_at: exp,
            not_before: None,
            issued_at: None,
            issuer: Some("https://auth.test".into()),
            audience: Some("arcanine-relay".into()),
            token_id: Some("jti-feed-all".into()),
            acting_for: None,
            origin: None,
            allowed_origins: None,
            feed_scope: Some(FeedScope::All),
        },
        TEST_HS256_SECRET,
        Some("k-hs"),
    )
    .unwrap();

    // Feed-only ticket MUST NOT open a room session (ClientOpen).
    {
        let (mut bad_ws, _) = connect_with_bearer(&url, &feed_all_ticket).await.unwrap();
        send_frame(
            &mut bad_ws,
            &WireFrame::client_open(doc1, s1, 1, DEFAULT_MAX_FRAME_BYTES as u64, false),
        )
        .await;
        let FramePayload::Nack(nack) = recv_frame(&mut bad_ws).await.payload else {
            panic!("expected Nack for feed-only ticket on ClientOpen");
        };
        assert_eq!(nack.code, "Forbidden");
    }

    // Open live multi-feed subscriber with feed-only ticket!
    let (mut feed_ws, _) = connect_with_bearer(&url, &feed_all_ticket).await.unwrap();
    let feed_sess = ActorId::from_bytes([0xf1; 16]);
    send_frame(
        &mut feed_ws,
        &WireFrame::multi_feed_subscribe(feed_sess, 10, Some(0), FeedMode::Changes, 64, None, None),
    )
    .await;
    let FramePayload::MultiFeedBatch(initial_mf) = recv_frame(&mut feed_ws).await.payload else {
        panic!("expected initial MultiFeedBatch");
    };
    assert!(initial_mf.caught_up);
    assert!(initial_mf.events.is_empty());
    let provider_log_id = initial_mf.log_id;
    assert_eq!(provider_log_id, provider.provider_log_id().unwrap());

    // Wrong expected_log_id MUST be refused with FeedLogMismatch.
    {
        let (mut bad_mf_ws, _) = connect_with_bearer(&url, &feed_all_ticket).await.unwrap();
        send_frame(
            &mut bad_mf_ws,
            &WireFrame::multi_feed_subscribe(
                ActorId::from_bytes([0xf2; 16]),
                11,
                Some(0),
                FeedMode::Changes,
                64,
                Some(LogId::from_bytes([0xde; 16])),
                None,
            ),
        )
        .await;
        let FramePayload::Nack(nack) = recv_frame(&mut bad_mf_ws).await.payload else {
            panic!("expected FeedLogMismatch Nack");
        };
        assert_eq!(nack.code, "FeedLogMismatch");
    }

    // 2. Item 8 & 9: Embedded writer with origin + acting_for + client_operation_id idempotency.
    let emb_ticket = sign_room_ticket_hs256(
        &RoomTicketClaims {
            subject: "svc:writer".into(),
            document_id: doc1,
            scope_id: s1,
            permissions: TicketPermissions {
                read: true,
                write: true,
                comment: false,
                seal: true,
                presence: false,
                structural: false,
            },
            expires_at: exp,
            not_before: None,
            issued_at: None,
            issuer: Some("https://auth.test".into()),
            audience: Some("arcanine-relay".into()),
            token_id: Some("jti-emb-attr".into()),
            acting_for: Some("user:42".into()),
            origin: Some("service-writer".into()),
            allowed_origins: None,
            feed_scope: None,
        },
        TEST_HS256_SECRET,
        Some("k-hs"),
    )
    .unwrap();
    let (mut emb_ws, _) = connect_with_bearer(&url, &emb_ticket).await.unwrap();
    let emb_actor = ActorId::from_bytes([0xe1; 16]);
    send_frame(
        &mut emb_ws,
        &WireFrame::client_hello(
            emb_actor,
            doc1,
            s1,
            DEFAULT_MAX_FRAME_BYTES as u64,
            official_registry(),
        ),
    )
    .await;
    assert_eq!(
        recv_frame(&mut emb_ws).await.frame_type,
        FrameType::ServerHello
    );

    // Build an embedded change with spoofed acting_for -> MUST be refused with Forbidden.
    let mut rt_spoof = DocumentRuntime::new(doc1, s1, emb_actor);
    rt_spoof.set_principal_id(Some("svc:writer".into()));
    rt_spoof.set_origin(Some("service-writer".into()));
    rt_spoof.set_acting_for(Some("user:evil".into()));
    let spoof_commit = rt_spoof
        .transact(
            TransactionMetadata::default(),
            &[RuntimeCommand::CreateRootText],
        )
        .unwrap();
    send_frame(
        &mut emb_ws,
        &WireFrame::change_batch(emb_actor, doc1, s1, 20, vec![spoof_commit.outbound_change]),
    )
    .await;
    let FramePayload::Nack(spoof_nack) = recv_response_for(&mut emb_ws, 20).await.payload else {
        panic!("expected Forbidden Nack for spoofed acting_for");
    };
    assert_eq!(spoof_nack.code, "Forbidden");

    // Now build a valid embedded change with matching origin + acting_for and submit with client_operation_id!
    let mut rt_ok = DocumentRuntime::new(doc1, s1, emb_actor);
    rt_ok.set_principal_id(Some("svc:writer".into()));
    rt_ok.set_origin(Some("service-writer".into()));
    rt_ok.set_acting_for(Some("user:42".into()));
    let c1 = rt_ok
        .transact(
            TransactionMetadata::default(),
            &[RuntimeCommand::CreateRootText],
        )
        .unwrap();
    let op_id = "op-idemp-001".to_owned();
    let mut batch_frame =
        WireFrame::change_batch(emb_actor, doc1, s1, 21, vec![c1.outbound_change.clone()]);
    if let FramePayload::ChangeBatch {
        ref mut client_operation_id,
        ..
    } = batch_frame.payload
    {
        *client_operation_id = Some(op_id.clone());
    }
    send_frame(&mut emb_ws, &batch_frame).await;
    let FramePayload::Ack { durable_ids, .. } = recv_response_for(&mut emb_ws, 21).await.payload
    else {
        panic!("expected Ack for valid attributed ChangeBatch");
    };
    assert_eq!(durable_ids, vec![c1.change_id]);

    // Repeat the SAME client_operation_id with a different change payload -> deduplicated, returns original Ack!
    let c1_retry = rt_ok
        .transact(
            TransactionMetadata::default(),
            &[RuntimeCommand::CreateRootText],
        )
        .unwrap();
    let mut retry_frame =
        WireFrame::change_batch(emb_actor, doc1, s1, 22, vec![c1_retry.outbound_change]);
    if let FramePayload::ChangeBatch {
        ref mut client_operation_id,
        ..
    } = retry_frame.payload
    {
        *client_operation_id = Some(op_id.clone());
    }
    send_frame(&mut emb_ws, &retry_frame).await;
    let FramePayload::Ack {
        durable_ids: durable_ids_2,
        existing_ids: existing_ids_2,
    } = recv_response_for(&mut emb_ws, 22).await.payload
    else {
        panic!("expected deduplicated Ack for repeated client_operation_id");
    };
    assert!(durable_ids_2.is_empty());
    assert_eq!(existing_ids_2, vec![c1.change_id]);

    // Verify multi-feed received the committed change with full attribution!
    let FramePayload::MultiFeedBatch(mf_change) = recv_frame(&mut feed_ws).await.payload else {
        panic!("expected MultiFeedBatch with Change event");
    };
    assert_eq!(mf_change.events.len(), 1);
    let MultiFeedEventKind::Change {
        ingest_cursor,
        change_id,
        attribution,
        ..
    } = &mf_change.events[0].kind
    else {
        panic!("expected MultiFeedEventKind::Change");
    };
    assert_eq!(mf_change.events[0].document_id, doc1);
    assert_eq!(mf_change.events[0].scope_id, s1);
    assert_eq!(*ingest_cursor, 1);
    assert_eq!(*change_id, c1.change_id);
    assert_eq!(attribution.principal_id.as_deref(), Some("svc:writer"));
    assert_eq!(attribution.origin.as_deref(), Some("service-writer"));
    assert_eq!(attribution.acting_for.as_deref(), Some("user:42"));

    // 3. Item 15: Unified structural refusal message on BOTH thin and embedded for op 131.
    let mut custom_manifest = ComponentRegistry::official()
        .definition(&ComponentDefinitionKey {
            type_id: "core.paragraph".into(),
            schema_version: 1,
        })
        .unwrap()
        .manifest()
        .unwrap();
    if let CanonicalValue::Map(entries) = &mut custom_manifest {
        for (k, v) in entries.iter_mut() {
            if k == &CanonicalValue::Text("type_id".into()) {
                *v = CanonicalValue::Text("alpha5.test-block".into());
            }
        }
    }
    let _ = ComponentDefinition::from_manifest(custom_manifest.clone()).unwrap();
    let mut rt_reg = DocumentRuntime::new(doc1, s1, ActorId::from_bytes([0xe2; 16]));
    rt_reg.set_authoring_privileges(collab_types::AuthoringPrivileges::structural());
    rt_reg.set_principal_id(Some("svc:writer".into()));
    rt_reg.set_origin(Some("service-writer".into()));
    rt_reg.set_acting_for(Some("user:42".into()));
    let reg_commit = rt_reg
        .transact(
            TransactionMetadata::default(),
            &[RuntimeCommand::AppendRegistryDefinitions {
                definitions: vec![custom_manifest.clone()],
            }],
        )
        .unwrap();
    send_frame(
        &mut emb_ws,
        &WireFrame::change_batch(emb_actor, doc1, s1, 23, vec![reg_commit.outbound_change]),
    )
    .await;
    let FramePayload::Nack(emb_struct_nack) = recv_response_for(&mut emb_ws, 23).await.payload
    else {
        panic!("expected Forbidden Nack for embedded RegistryAppend without structural");
    };
    assert_eq!(emb_struct_nack.code, "Forbidden");
    assert_eq!(
        emb_struct_nack.diagnostic,
        "operation 131 requires structural permission"
    );

    // Same on thin path with write+seal (no structural) ticket!
    let (mut thin_ws, _) = connect_with_bearer(&url, &emb_ticket).await.unwrap();
    send_frame(
        &mut thin_ws,
        &WireFrame::client_open(doc1, s1, 30, DEFAULT_MAX_FRAME_BYTES as u64, false),
    )
    .await;
    let thin_open_frame = recv_frame(&mut thin_ws).await;
    let thin_sid = thin_open_frame.session_id;
    let FramePayload::ServerOpen(thin_open) = thin_open_frame.payload else {
        panic!("expected ServerOpen");
    };
    send_frame(
        &mut thin_ws,
        &WireFrame::command_execute(
            thin_sid,
            doc1,
            s1,
            31,
            encode_host_step(&RuntimeCommand::AppendRegistryDefinitions {
                definitions: vec![custom_manifest],
            })
            .unwrap(),
            false,
            None,
        ),
    )
    .await;
    let FramePayload::Nack(thin_struct_nack) = recv_response_for(&mut thin_ws, 31).await.payload
    else {
        panic!("expected Forbidden Nack for thin RegistryAppend without structural");
    };
    assert_eq!(thin_struct_nack.code, "Forbidden");
    assert_eq!(
        thin_struct_nack.diagnostic,
        "operation 131 requires structural permission"
    );

    // 4. Items 5 & 6: ReadResponse carries ingest_cursor, log_id, global_feed_cursor.
    send_frame(
        &mut thin_ws,
        &WireFrame::read_query(
            thin_sid,
            doc1,
            s1,
            32,
            encode_read_query(&ReadQuery::RootTexts).unwrap(),
        ),
    )
    .await;
    let FramePayload::ReadResponse(read_resp) = recv_response_for(&mut thin_ws, 32).await.payload
    else {
        panic!("expected ReadResponse");
    };
    assert_eq!(read_resp.state_hash, thin_open.state_hash);
    assert_eq!(read_resp.ingest_cursor, Some(1));
    assert!(read_resp.log_id.is_some());
    assert_eq!(read_resp.global_feed_cursor, Some(1));

    // Per-scope FeedSubscribe with wrong expected_log_id -> FeedLogMismatch!
    send_frame(
        &mut thin_ws,
        &WireFrame {
            protocol_version: collab_ws::WIRE_PROTOCOL_VERSION,
            frame_type: FrameType::FeedSubscribe,
            session_id: thin_sid,
            document_id: doc1,
            scope_id: Some(s1),
            request_id: Some(33),
            payload: FramePayload::FeedSubscribe(collab_ws::FeedSubscribe {
                after_cursor: Some(0),
                mode: FeedMode::MetadataOnly,
                max_batch_changes: 16,
                expected_log_id: Some(LogId::from_bytes([0xee; 16])),
            }),
            checksum: None,
        },
    )
    .await;
    let FramePayload::Nack(feed_mismatch) = recv_response_for(&mut thin_ws, 33).await.payload
    else {
        panic!("expected FeedLogMismatch on per-scope FeedSubscribe");
    };
    assert_eq!(feed_mismatch.code, "FeedLogMismatch");

    // 5. Item 10: Structured PreconditionFailed names index, kind, expected, actual!
    let wrong_hash = KernelStateHash::from_bytes([0x99; 32]);
    send_frame(
        &mut thin_ws,
        &WireFrame::command_execute(
            thin_sid,
            doc1,
            s1,
            34,
            encode_host_command(&HostCommand::ConditionalTransaction {
                preconditions: vec![TransactionPrecondition::StateHashEquals(wrong_hash)],
                commands: vec![RuntimeCommand::CreateRootText],
            })
            .unwrap(),
            false,
            None,
        ),
    )
    .await;
    let FramePayload::Nack(pre_nack) = recv_response_for(&mut thin_ws, 34).await.payload else {
        panic!("expected PreconditionFailed Nack");
    };
    assert_eq!(pre_nack.code, "PreconditionFailed");
    assert!(
        pre_nack.diagnostic.contains("index=0;")
            && pre_nack.diagnostic.contains("kind=state_hash;")
            && pre_nack.diagnostic.contains(&wrong_hash.to_hex())
            && pre_nack.diagnostic.contains(&thin_open.state_hash.to_hex()),
        "expected structured PreconditionFailed diagnostic, got: {}",
        pre_nack.diagnostic
    );

    // 6. Items 12 & 13: Checkpoint on s1, CAS SealFromCheckpoint s1 -> s2, then restore s1's checkpoint from s2 -> s3!
    send_frame(
        &mut thin_ws,
        &WireFrame::checkpoint_create(thin_sid, doc1, s1, 40, "v1-before-edit".into()),
    )
    .await;
    let FramePayload::CheckpointResponse(collab_ws::CheckpointResponse::Created(cp1)) =
        recv_response_for(&mut thin_ws, 40).await.payload
    else {
        panic!("expected CheckpointResponse::Created");
    };

    // Mutate s1 so state changes after checkpoint.
    send_frame(
        &mut thin_ws,
        &WireFrame::command_execute(
            thin_sid,
            doc1,
            s1,
            41,
            encode_host_step(&RuntimeCommand::CreateRootText).unwrap(),
            false,
            None,
        ),
    )
    .await;
    let FramePayload::CommandResponse(mut_resp) = recv_response_for(&mut thin_ws, 41).await.payload
    else {
        panic!("expected CommandResponse");
    };
    let s1_latest_hash = mut_resp.state_hash;
    // Consume the multi-feed event for this mutation.
    let _ = recv_frame(&mut feed_ws).await;

    // Item 13: SealFromCheckpoint with stale expected_state_hash MUST fail with PreconditionFailed and NOT seal!
    send_frame(
        &mut thin_ws,
        &WireFrame::seal_from_checkpoint_request_with_options(
            thin_sid,
            doc1,
            s1,
            42,
            cp1.checkpoint_id,
            doc1,
            s2,
            Some(wrong_hash),
            None,
            None,
        ),
    )
    .await;
    let FramePayload::Nack(seal_cas_nack) = recv_response_for(&mut thin_ws, 42).await.payload
    else {
        panic!("expected PreconditionFailed on stale seal CAS");
    };
    assert_eq!(seal_cas_nack.code, "PreconditionFailed");

    // Matching expected_state_hash seals s1 -> s2!
    send_frame(
        &mut thin_ws,
        &WireFrame::seal_from_checkpoint_request_with_options(
            thin_sid,
            doc1,
            s1,
            43,
            cp1.checkpoint_id,
            doc1,
            s2,
            Some(s1_latest_hash),
            Some(2),
            None,
        ),
    )
    .await;
    let FramePayload::ScopeLineage(s1_lineage) = recv_response_for(&mut thin_ws, 43).await.payload
    else {
        panic!("expected ScopeLineage on CAS SealFromCheckpoint");
    };
    assert_eq!(s1_lineage.seal.as_ref().unwrap().successor_scope_id, s2);

    // Multi-feed receives ScopeSealed event!
    let FramePayload::MultiFeedBatch(mf_seal) = recv_frame(&mut feed_ws).await.payload else {
        panic!("expected MultiFeedBatch with ScopeSealed");
    };
    assert!(mf_seal.events.iter().any(|ev| matches!(
        ev.kind,
        MultiFeedEventKind::ScopeSealed {
            successor_scope_id,
            is_checkpoint_restore: true,
            ..
        } if ev.document_id == doc1 && ev.scope_id == s1 && successor_scope_id == s2
    )));

    // Item 12: Open s2 and BOTH read_as_of_checkpoint AND seal_from_checkpoint naming s1's cp1 -> s3!
    let s2_ticket = mint_hs256(
        doc1,
        s2,
        TicketPermissions {
            read: true,
            write: true,
            comment: false,
            seal: true,
            presence: false,
            structural: false,
        },
        exp,
    );
    let (mut s2_ws, _) = connect_with_bearer(&url, &s2_ticket).await.unwrap();
    send_frame(
        &mut s2_ws,
        &WireFrame::client_open(doc1, s2, 50, DEFAULT_MAX_FRAME_BYTES as u64, false),
    )
    .await;
    let s2_open = recv_frame(&mut s2_ws).await;
    let s2_sid = s2_open.session_id;

    // Preview cp1 (from predecessor s1) while connected to s2!
    send_frame(
        &mut s2_ws,
        &WireFrame::read_as_of(
            s2_sid,
            doc1,
            s2,
            51,
            cp1.checkpoint_id,
            encode_read_query(&ReadQuery::RootTexts).unwrap(),
        ),
    )
    .await;
    let FramePayload::ReadResponse(pred_preview) = recv_response_for(&mut s2_ws, 51).await.payload
    else {
        panic!("expected ReadResponse previewing predecessor checkpoint cp1 from s2");
    };
    assert_eq!(pred_preview.state_hash, cp1.state_hash);

    // Restore cp1 (from predecessor s1) on s2 -> s3!
    send_frame(
        &mut s2_ws,
        &WireFrame::seal_from_checkpoint_request_with_options(
            s2_sid,
            doc1,
            s2,
            52,
            cp1.checkpoint_id,
            doc1,
            s3,
            None,
            None,
            Some(s1),
        ),
    )
    .await;
    let FramePayload::ScopeLineage(s2_lineage) = recv_response_for(&mut s2_ws, 52).await.payload
    else {
        panic!("expected ScopeLineage restoring predecessor checkpoint cp1 from s2 -> s3");
    };
    assert_eq!(s2_lineage.seal.as_ref().unwrap().successor_scope_id, s3);

    // Also verify Item 13 on plain SealRequest (doc2 / s2_doc2): stale expected_cursor fails cleanly.
    let doc2_ticket = mint_hs256(
        doc2,
        s2_doc2,
        TicketPermissions {
            read: true,
            write: true,
            comment: false,
            seal: true,
            presence: false,
            structural: false,
        },
        exp,
    );
    let (mut d2_ws, _) = connect_with_bearer(&url, &doc2_ticket).await.unwrap();
    send_frame(
        &mut d2_ws,
        &WireFrame::client_open(doc2, s2_doc2, 60, DEFAULT_MAX_FRAME_BYTES as u64, false),
    )
    .await;
    let d2_sid = recv_frame(&mut d2_ws).await.session_id;
    send_frame(
        &mut d2_ws,
        &WireFrame::seal_request_with_preconditions(
            d2_sid,
            doc2,
            s2_doc2,
            61,
            doc2,
            ScopeId::from_bytes([0x62; 16]),
            None,
            Some(99),
        ),
    )
    .await;
    let FramePayload::Nack(d2_nack) = recv_response_for(&mut d2_ws, 61).await.payload else {
        panic!("expected PreconditionFailed on stale SealRequest expected_cursor");
    };
    assert_eq!(d2_nack.code, "PreconditionFailed");

    srv.abort();
}
