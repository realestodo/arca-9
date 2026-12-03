use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use collab_codec::{decode_canonical, CborValue};
use collab_history::{encode_read_query, ReadQuery};
use collab_runtime::DocumentRuntime;
use collab_types::{
    ActorId, Command as RuntimeCommand, ComponentRegistryHash, ComponentRegistryIdentity,
    CreatedIdentity, DocumentId, ScopeId, TextId, TransactionMetadata,
};
use collab_ws::{FramePayload, FrameType, WireFrame, DEFAULT_MAX_FRAME_BYTES};
use futures_util::{SinkExt, StreamExt};
use tokio::sync::oneshot;
use tokio_tungstenite::{connect_async, tungstenite::Message};

struct RelayProcessGuard {
    child: Child,
}

impl RelayProcessGuard {
    fn spawn(args: &[&str]) -> (Self, oneshot::Receiver<String>) {
        let mut child = Command::new(env!("CARGO_BIN_EXE_arca9-relay"))
            .args(args)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("failed to spawn arca9-relay");
        let stdout = child.stdout.take().expect("piped stdout");
        let (tx, rx) = oneshot::channel();
        std::thread::spawn(move || {
            let reader = BufReader::new(stdout);
            let mut tx = Some(tx);
            for line in reader.lines().map_while(Result::ok) {
                if let Some(rest) = line.strip_prefix("ARCANINE_RELAY_LISTENING ") {
                    if let Some(url) = rest.split_whitespace().next() {
                        if let Some(sender) = tx.take() {
                            let _ = sender.send(url.to_owned());
                        }
                    }
                }
            }
        });
        (Self { child }, rx)
    }

    fn stop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Drop for RelayProcessGuard {
    fn drop(&mut self) {
        self.stop();
    }
}

fn temp_cli_dir(label: &str) -> PathBuf {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    std::env::temp_dir().join(format!(
        "arca9-relay-cli-{label}-{}-{nanos}",
        std::process::id()
    ))
}

fn official_registry() -> ComponentRegistryIdentity {
    ComponentRegistryIdentity {
        hash: ComponentRegistryHash::from_bytes(collab_snapshot::kernel::official_registry_sha256()),
    }
}

#[tokio::test]
async fn arca9_relay_cli_persists_across_restart_and_serves_recovered_state() {
    let data_dir = temp_cli_dir("restart-e2e");
    let document_id = DocumentId::from_bytes([0x41; 16]);
    let scope_id = ScopeId::from_bytes([0x42; 16]);
    let doc_hex = document_id.to_hex();
    let scope_hex = scope_id.to_hex();
    let data_dir_str = data_dir.to_str().unwrap();

    // Build 3 canonical changes locally: create root text + insert "durable across restart".
    let mut author = DocumentRuntime::new(document_id, scope_id, ActorId::from_bytes([0x11; 16]));
    let c1 = author.seed_root_text("durable ").unwrap();
    let text_id = match c1.created.as_slice() {
        [CreatedIdentity::RootText(id)] => *id,
        other => panic!("expected single RootText identity, got {other:?}"),
    };
    let c2 = author
        .transact(
            TransactionMetadata::default(),
            &[RuntimeCommand::InsertText {
                text_id,
                scalar_index: "durable ".chars().count(),
                text: "across ".into(),
            }],
        )
        .unwrap();
    let c3 = author
        .transact(
            TransactionMetadata::default(),
            &[RuntimeCommand::InsertText {
                text_id,
                scalar_index: "durable across ".chars().count(),
                text: "restart".into(),
            }],
        )
        .unwrap();
    assert_eq!(author.visible_text(text_id), "durable across restart");
    let expected_state_hash = author.state_hash().unwrap();

    // 1. Spawn first arcanine-relay process with filesystem provider, snapshot-every 2, keep 1.
    let (mut proc1, url_rx1) = RelayProcessGuard::spawn(&[
        "--provider",
        "filesystem",
        "--data-dir",
        data_dir_str,
        "--snapshot-every",
        "2",
        "--snapshot-keep",
        "1",
        "--document-id",
        &doc_hex,
        "--scope-id",
        &scope_hex,
    ]);
    let ws_url1 = tokio::time::timeout(Duration::from_secs(5), url_rx1)
        .await
        .expect("timed out waiting for first relay stdout")
        .expect("first relay exited before listening");

    {
        let (mut ws, _) = connect_async(&ws_url1).await.unwrap();
        let client_actor = ActorId::from_bytes([0x22; 16]);
        let hello = WireFrame::client_hello(
            client_actor,
            document_id,
            scope_id,
            DEFAULT_MAX_FRAME_BYTES as u64,
            official_registry(),
        );
        ws.send(Message::Binary(hello.encode().unwrap()))
            .await
            .unwrap();
        let Some(Ok(Message::Binary(server_hello_bytes))) = ws.next().await else {
            panic!("expected ServerHello binary frame");
        };
        let server_hello = WireFrame::decode(&server_hello_bytes).unwrap();
        server_hello.validate_server_hello(&hello).unwrap();

        for (req_id, change_bytes) in [
            (1u64, c1.outbound_change),
            (2, c2.outbound_change),
            (3, c3.outbound_change),
        ] {
            let batch = WireFrame::change_batch(
                client_actor,
                document_id,
                scope_id,
                req_id,
                vec![change_bytes],
            );
            ws.send(Message::Binary(batch.encode().unwrap()))
                .await
                .unwrap();
            let Some(Ok(Message::Binary(ack_bytes))) = ws.next().await else {
                panic!("expected Ack frame for request {req_id}");
            };
            let ack = WireFrame::decode(&ack_bytes).unwrap();
            assert_eq!(ack.frame_type, FrameType::Ack);
            let FramePayload::Ack { durable_ids, .. } = ack.payload else {
                panic!("expected Ack payload");
            };
            assert_eq!(durable_ids.len(), 1);
        }
    }

    let snapshot_1 = data_dir
        .join(&doc_hex)
        .join(&scope_hex)
        .join("snapshots")
        .join("1.bin");
    for _ in 0..200 {
        if snapshot_1.exists() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(
        snapshot_1.exists(),
        "cadence snapshot 1.bin must exist on disk before restart"
    );

    // Kill and reap first arcanine-relay process.
    proc1.stop();

    // 2. Spawn second arcanine-relay process pointing at the SAME --data-dir.
    let (mut proc2, url_rx2) = RelayProcessGuard::spawn(&[
        "--provider",
        "filesystem",
        "--data-dir",
        data_dir_str,
        "--document-id",
        &doc_hex,
        "--scope-id",
        &scope_hex,
    ]);
    let ws_url2 = tokio::time::timeout(Duration::from_secs(5), url_rx2)
        .await
        .expect("timed out waiting for second relay stdout")
        .expect("second relay exited before listening");

    {
        let (mut thin_ws, _) = connect_async(&ws_url2).await.unwrap();
        let open = WireFrame::client_open(
            document_id,
            scope_id,
            1,
            DEFAULT_MAX_FRAME_BYTES as u64,
            false,
        );
        thin_ws
            .send(Message::Binary(open.encode().unwrap()))
            .await
            .unwrap();
        let Some(Ok(Message::Binary(open_resp_bytes))) = thin_ws.next().await else {
            panic!("expected ServerOpen binary frame");
        };
        let open_resp = WireFrame::decode(&open_resp_bytes).unwrap();
        assert_eq!(open_resp.frame_type, FrameType::ServerOpen);
        let thin_session_id = open_resp.session_id;
        let FramePayload::ServerOpen(server_open) = open_resp.payload else {
            panic!("expected ServerOpen payload");
        };
        assert_eq!(server_open.state_hash, expected_state_hash);

        // Query RootTexts
        let root_texts_query = encode_read_query(&ReadQuery::RootTexts).unwrap();
        thin_ws
            .send(Message::Binary(
                WireFrame::read_query(thin_session_id, document_id, scope_id, 2, root_texts_query)
                    .encode()
                    .unwrap(),
            ))
            .await
            .unwrap();
        let Some(Ok(Message::Binary(root_resp_bytes))) = thin_ws.next().await else {
            panic!("expected ReadResponse for RootTexts");
        };
        let root_resp = WireFrame::decode(&root_resp_bytes).unwrap();
        let FramePayload::ReadResponse(root_read) = root_resp.payload else {
            panic!("expected ReadResponse payload");
        };
        assert_eq!(root_read.state_hash, expected_state_hash);
        let CborValue::Array(root_items) = decode_canonical(&root_read.view_bytes).unwrap() else {
            panic!("expected CBOR array of root text ids");
        };
        assert_eq!(root_items.len(), 1);
        let CborValue::Bytes(id_bytes) = &root_items[0] else {
            panic!("expected byte string text id");
        };
        let recovered_text_id = TextId::try_from_slice(id_bytes).unwrap();
        assert_eq!(recovered_text_id, text_id);

        // Query Text(recovered_text_id)
        let text_query = encode_read_query(&ReadQuery::Text(recovered_text_id)).unwrap();
        thin_ws
            .send(Message::Binary(
                WireFrame::read_query(thin_session_id, document_id, scope_id, 3, text_query)
                    .encode()
                    .unwrap(),
            ))
            .await
            .unwrap();
        let Some(Ok(Message::Binary(text_resp_bytes))) = thin_ws.next().await else {
            panic!("expected ReadResponse for Text");
        };
        let text_resp = WireFrame::decode(&text_resp_bytes).unwrap();
        let FramePayload::ReadResponse(text_read) = text_resp.payload else {
            panic!("expected ReadResponse payload");
        };
        assert_eq!(text_read.state_hash, expected_state_hash);
        let CborValue::Array(text_view_items) = decode_canonical(&text_read.view_bytes).unwrap()
        else {
            panic!("expected CBOR array for TextView");
        };
        assert_eq!(
            text_view_items.get(1),
            Some(&CborValue::Text("durable across restart".into()))
        );
    }

    proc2.stop();
    let _ = std::fs::remove_dir_all(data_dir);
}

#[test]
fn arca9_relay_cli_exits_with_code_2_on_invalid_or_missing_arguments() {
    let invalid_invocations: &[(&[&str], &str)] = &[
        (&["--provider", "filesystem"], "--data-dir is required"),
        (&["--provider", "unknown"], "unknown --provider"),
        (&["--data-dir", "/tmp/unused"], "--data-dir is only valid"),
        (&["--snapshot-keep", "0"], "--snapshot-keep"),
        (
            &["--catch-up-threshold-bytes", "0"],
            "--catch-up-threshold-bytes",
        ),
        (
            &["--provider", "postgres"],
            "--database-url or ARCANINE_DATABASE_URL is required",
        ),
        (
            &[
                "--provider",
                "postgres",
                "--database-url",
                "postgres://localhost/arca",
                "--postgres-tls",
                "disable",
                "--postgres-ca-cert",
                "/tmp/ca.pem",
            ],
            "--postgres-ca-cert cannot be combined with --postgres-tls disable",
        ),
        (
            &[
                "--provider",
                "postgres",
                "--database-url",
                "postgres://localhost/arca",
                "--postgres-tls",
                "prefer",
                "--postgres-ca-cert",
                "/tmp/ca.pem",
            ],
            "--postgres-ca-cert cannot be combined with --postgres-tls prefer",
        ),
    ];

    for (args, expected_stderr) in invalid_invocations {
        let output = Command::new(env!("CARGO_BIN_EXE_arca9-relay"))
            .args(*args)
            .env_remove("ARCANINE_DATABASE_URL")
            .output()
            .expect("failed to execute arca9-relay");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(
            output.status.code(),
            Some(2),
            "expected exit code 2 for args {args:?}, got status {:?}, stderr: {stderr}",
            output.status,
        );
        assert!(
            stderr.contains(expected_stderr),
            "expected stderr for args {args:?} to contain {expected_stderr:?}, got: {stderr}"
        );
    }

    // `--postgres-tls verify-full` must be accepted as a valid CLI argument (exiting with status 1
    // on unreachable 127.0.0.1:1 rather than status 2 argument error).
    let vf_output = Command::new(env!("CARGO_BIN_EXE_arca9-relay"))
        .args([
            "--provider",
            "postgres",
            "--database-url",
            "postgres://arca_user:secret_pw@127.0.0.1:1/arca_db?sslmode=verify-full",
            "--postgres-tls",
            "verify-full",
        ])
        .env_remove("ARCANINE_DATABASE_URL")
        .output()
        .expect("failed to execute arca9-relay");
    let vf_stderr = String::from_utf8_lossy(&vf_output.stderr);
    assert_eq!(
        vf_output.status.code(),
        Some(1),
        "expected exit code 1 (connect failure, not CLI arg error 2) for --postgres-tls verify-full, stderr: {vf_stderr}"
    );
}

#[tokio::test]
async fn cli_multi_room_filesystem_persists_multiple_documents_across_restart_and_validates_flags()
{
    let doc_1 = DocumentId::from_bytes([0x51; 16]);
    let scope_1 = ScopeId::from_bytes([0x52; 16]);
    let doc_2 = DocumentId::from_bytes([0x61; 16]);
    let scope_2 = ScopeId::from_bytes([0x62; 16]);
    let doc_3 = DocumentId::from_bytes([0x71; 16]);
    let doc_1_hex = doc_1.to_hex();
    let scope_1_hex = scope_1.to_hex();

    // 1. Validate invalid --multi-room / --max-rooms flag combinations exit with status 2.
    let invalid_flag_cases: &[(&[&str], &str)] = &[
        (
            &["--multi-room", "--document-id", &doc_1_hex],
            "--document-id and --scope-id cannot be combined with --multi-room",
        ),
        (
            &["--multi-room", "--scope-id", &scope_1_hex],
            "--document-id and --scope-id cannot be combined with --multi-room",
        ),
        (&["--multi-room", "--max-rooms", "0"], "--max-rooms"),
        (&["--max-rooms", "4"], "--max-rooms"),
    ];
    for (args, expected_stderr) in invalid_flag_cases {
        let output = Command::new(env!("CARGO_BIN_EXE_arca9-relay"))
            .args(*args)
            .output()
            .expect("failed to execute arca9-relay");
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert_eq!(
            output.status.code(),
            Some(2),
            "expected exit code 2 for args {args:?}, got status {:?}, stderr: {stderr}",
            output.status
        );
        assert!(
            stderr.contains(expected_stderr),
            "expected stderr for args {args:?} to contain {expected_stderr:?}, got: {stderr}"
        );
    }

    // 2. Spawn arcanine-relay --multi-room --max-rooms 4 --provider filesystem --data-dir <dir> --snapshot-every 1
    let data_dir = temp_cli_dir("multi-room-restart");
    let data_dir_str = data_dir.to_str().unwrap();
    let (mut proc1, url_rx1) = RelayProcessGuard::spawn(&[
        "--multi-room",
        "--max-rooms",
        "4",
        "--provider",
        "filesystem",
        "--data-dir",
        data_dir_str,
        "--snapshot-every",
        "1",
    ]);
    let ws_url1 = tokio::time::timeout(Duration::from_secs(5), url_rx1)
        .await
        .expect("timed out waiting for first multi-room relay stdout")
        .expect("first multi-room relay exited before listening");

    async fn author_thin_doc(
        ws_url: &str,
        doc: DocumentId,
        scope: ScopeId,
        text: &str,
    ) -> (TextId, collab_types::KernelStateHash) {
        let (mut ws, _) = connect_async(ws_url).await.unwrap();
        let open = WireFrame::client_open(doc, scope, 1, DEFAULT_MAX_FRAME_BYTES as u64, false);
        ws.send(Message::Binary(open.encode().unwrap()))
            .await
            .unwrap();
        let Some(Ok(Message::Binary(open_bytes))) = ws.next().await else {
            panic!("expected ServerOpen binary frame");
        };
        let open_frame = WireFrame::decode(&open_bytes).unwrap();
        assert_eq!(open_frame.frame_type, FrameType::ServerOpen);
        let session_id = open_frame.session_id;

        let create_cmd = collab_history::encode_host_step(&RuntimeCommand::CreateRootText).unwrap();
        ws.send(Message::Binary(
            WireFrame::command_execute(session_id, doc, scope, 2, create_cmd, true, None)
                .encode()
                .unwrap(),
        ))
        .await
        .unwrap();
        let Some(Ok(Message::Binary(create_resp_bytes))) = ws.next().await else {
            panic!("expected CommandResponse for CreateRootText");
        };
        let create_resp = WireFrame::decode(&create_resp_bytes).unwrap();
        let FramePayload::CommandResponse(c_payload) = create_resp.payload else {
            panic!("expected CommandResponse payload");
        };
        let created = collab_history::decode_created_identities(&c_payload.created).unwrap();
        let text_id = match created.as_slice() {
            [CreatedIdentity::RootText(tid)] => *tid,
            other => panic!("expected single RootText, got {other:?}"),
        };

        let insert_cmd = collab_history::encode_host_step(&RuntimeCommand::InsertText {
            text_id,
            scalar_index: 0,
            text: text.to_owned(),
        })
        .unwrap();
        ws.send(Message::Binary(
            WireFrame::command_execute(session_id, doc, scope, 3, insert_cmd, true, None)
                .encode()
                .unwrap(),
        ))
        .await
        .unwrap();
        let Some(Ok(Message::Binary(ins_resp_bytes))) = ws.next().await else {
            panic!("expected CommandResponse for InsertText");
        };
        let ins_resp = WireFrame::decode(&ins_resp_bytes).unwrap();
        let FramePayload::CommandResponse(ins_payload) = ins_resp.payload else {
            panic!("expected CommandResponse payload");
        };
        (text_id, ins_payload.state_hash)
    }

    let (text_1, hash_1) =
        author_thin_doc(&ws_url1, doc_1, scope_1, "multi-room document one").await;
    let (text_2, hash_2) =
        author_thin_doc(&ws_url1, doc_2, scope_2, "multi-room document two").await;
    assert_ne!(hash_1, hash_2);

    // Wait for cadence snapshots on both documents before stopping proc1.
    for (doc, scope) in [(doc_1, scope_1), (doc_2, scope_2)] {
        let snap_dir = data_dir
            .join(doc.to_hex())
            .join(scope.to_hex())
            .join("snapshots");
        for _ in 0..200 {
            if snap_dir.join("2.bin").exists() || snap_dir.join("1.bin").exists() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        assert!(
            snap_dir.exists(),
            "expected snapshot directory for {}",
            doc.to_hex()
        );
    }
    assert!(
        !data_dir.join(doc_3.to_hex()).exists(),
        "unvisited doc_3 must not exist on disk"
    );
    assert!(
        !data_dir.join(DocumentId::default().to_hex()).exists(),
        "--multi-room must not create a default dummy document directory"
    );

    proc1.stop();

    // 3. Restart arcanine-relay --multi-room --provider filesystem --data-dir <dir>
    let (mut proc2, url_rx2) = RelayProcessGuard::spawn(&[
        "--multi-room",
        "--provider",
        "filesystem",
        "--data-dir",
        data_dir_str,
    ]);
    let ws_url2 = tokio::time::timeout(Duration::from_secs(5), url_rx2)
        .await
        .expect("timed out waiting for second multi-room relay stdout")
        .expect("second multi-room relay exited before listening");

    async fn verify_recovered_doc(
        ws_url: &str,
        doc: DocumentId,
        scope: ScopeId,
        expected_text_id: TextId,
        expected_text: &str,
        expected_hash: collab_types::KernelStateHash,
    ) {
        let (mut ws, _) = connect_async(ws_url).await.unwrap();
        let open = WireFrame::client_open(doc, scope, 1, DEFAULT_MAX_FRAME_BYTES as u64, false);
        ws.send(Message::Binary(open.encode().unwrap()))
            .await
            .unwrap();
        let Some(Ok(Message::Binary(open_bytes))) = ws.next().await else {
            panic!("expected ServerOpen binary frame");
        };
        let open_frame = WireFrame::decode(&open_bytes).unwrap();
        assert_eq!(open_frame.frame_type, FrameType::ServerOpen);
        let session_id = open_frame.session_id;
        let FramePayload::ServerOpen(server_open) = open_frame.payload else {
            panic!("expected ServerOpen payload");
        };
        assert_eq!(server_open.state_hash, expected_hash);

        let text_query = encode_read_query(&ReadQuery::Text(expected_text_id)).unwrap();
        ws.send(Message::Binary(
            WireFrame::read_query(session_id, doc, scope, 2, text_query)
                .encode()
                .unwrap(),
        ))
        .await
        .unwrap();
        let Some(Ok(Message::Binary(read_bytes))) = ws.next().await else {
            panic!("expected ReadResponse for Text");
        };
        let read_frame = WireFrame::decode(&read_bytes).unwrap();
        let FramePayload::ReadResponse(read_resp) = read_frame.payload else {
            panic!("expected ReadResponse payload");
        };
        assert_eq!(read_resp.state_hash, expected_hash);
        let CborValue::Array(view_items) = decode_canonical(&read_resp.view_bytes).unwrap() else {
            panic!("expected TextView CBOR array");
        };
        assert_eq!(
            view_items.get(1),
            Some(&CborValue::Text(expected_text.to_owned()))
        );
    }

    verify_recovered_doc(
        &ws_url2,
        doc_1,
        scope_1,
        text_1,
        "multi-room document one",
        hash_1,
    )
    .await;
    verify_recovered_doc(
        &ws_url2,
        doc_2,
        scope_2,
        text_2,
        "multi-room document two",
        hash_2,
    )
    .await;

    assert!(
        !data_dir.join(doc_3.to_hex()).exists(),
        "unvisited doc_3 must still have zero directory on disk after restart"
    );
    assert!(
        !data_dir.join(DocumentId::default().to_hex()).exists(),
        "restarted --multi-room must not create a default dummy document directory"
    );

    proc2.stop();
    let _ = std::fs::remove_dir_all(data_dir);
}
