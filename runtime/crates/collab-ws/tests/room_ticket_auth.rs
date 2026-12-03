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
    WsError,
> {
    let mut req = url.into_client_request().unwrap();
    req.headers_mut().insert(
        "Authorization",
        HeaderValue::from_str(&format!("Bearer {ticket}")).unwrap(),
    );
    connect_async(req).await
}

async fn connect_with_subprotocol(
    url: &str,
    protocols: &str,
) -> Result<
    (
        ClientWs,
        tokio_tungstenite::tungstenite::handshake::client::Response,
    ),
    WsError,
> {
    let mut req = url.into_client_request().unwrap();
    req.headers_mut().insert(
        "Sec-WebSocket-Protocol",
        HeaderValue::from_str(protocols).unwrap(),
    );
    connect_async(req).await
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
    assert_http_401_no_token_leak(err, Some(&expired_ticket));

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

    let mut author = DocumentRuntime::new(doc_a(), scope_a(), actor);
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
