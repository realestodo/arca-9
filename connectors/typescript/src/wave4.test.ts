import assert from "node:assert/strict";
import { execFileSync, spawn } from "node:child_process";
import { createHmac } from "node:crypto";
import { existsSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test, { describe } from "node:test";

import {
  ArcaDocumentSession,
  ArcaRelaySyncSession,
  ArcaThinClient,
  ArcaWireFrameType,
  Cbor,
  MAX_CHECKPOINT_LABEL_BYTES,
  MAX_FEED_BATCH_CHANGES,
  WIRE_PROTOCOL_FRAME_TAGS,
  WIRE_PROTOCOL_VERSION,
  appendCommentStep,
  attachToScopeRootStep,
  blockNeighbors,
  computeChangeIdHex,
  createCheckpointCreateFrame,
  createCheckpointDeleteFrame,
  createCheckpointListFrame,
  createCheckpointResponseFrame,
  createFeedBatchFrame,
  createFeedCursorExpiredFrame,
  createFeedSubscribeFrame,
  createFeedUnsubscribeFrame,
  createParagraphStep,
  createReadAsOfCheckpointFrame,
  createReadStreamChunkFrame,
  createReadStreamStartFrame,
  createSealFromCheckpointRequestFrame,
  decodeDocumentView,
  decodeTextView,
  decodeWireFrame,
  encodeDocumentReadQuery,
  encodeHostStep,
  encodeWireFrame,
  isArcaError,
  randomNonZeroId16Hex,
  resolveDefinition,
  setCommentStatusStep,
  sha256Hex,
  type ArcaFeedBatch,
  type ArcaFeedCursorExpired,
  type ArcaWireFrame,
  type ArcaWireFramePayload,
  type WebSocketLike,
} from "./index";

function idHex(byte: number): string {
  return byte.toString(16).padStart(2, "0").repeat(16);
}

function hashHex(byte: number): string {
  return byte.toString(16).padStart(2, "0").repeat(32);
}

function resolveRelayBinaryPath(): string {
  const repoRoot = join(__dirname, "../../..");
  const candidates = [
    process.env.ARCA9_RELAY_BIN,
    process.env.ARCANINE_RELAY_BIN,
    join(repoRoot, "runtime/target/debug/arca9-relay"),
    join(repoRoot, "runtime/target/release/arca9-relay"),
  ].filter((p): p is string => Boolean(p));
  for (const candidate of candidates) {
    if (existsSync(candidate)) {
      return candidate;
    }
  }
  throw new Error(
    "arca9-relay binary not found in runtime/target/{debug,release}",
  );
}

function mintTestRoomTicketHs256(
  secret: string,
  claims: {
    readonly sub: string;
    readonly doc: string;
    readonly scope: string;
    readonly perms: readonly string[];
    readonly exp: number;
  },
): string {
  const header = Buffer.from(
    JSON.stringify({ alg: "HS256", typ: "JWT" }),
    "utf8",
  ).toString("base64url");
  const payload = Buffer.from(JSON.stringify(claims), "utf8").toString(
    "base64url",
  );
  const signingInput = `${header}.${payload}`;
  const sig = createHmac("sha256", Buffer.from(secret, "utf8"))
    .update(signingInput, "utf8")
    .digest()
    .toString("base64url");
  return `${signingInput}.${sig}`;
}

function startLiveRelayServer(
  args: readonly string[],
  envOverrides?: Readonly<Record<string, string>>,
): Promise<{
  readonly url: string;
  readonly close: () => Promise<void>;
}> {
  const binPath = resolveRelayBinaryPath();
  return new Promise((resolve, reject) => {
    const child = spawn(binPath, ["--bind", "127.0.0.1:0", ...args], {
      stdio: ["ignore", "pipe", "pipe"],
      env: envOverrides ? { ...process.env, ...envOverrides } : process.env,
    });
    let stdoutBuf = "";
    let stderrBuf = "";
    let settled = false;

    const cleanup = (): Promise<void> =>
      new Promise((res) => {
        if (child.exitCode !== null || child.killed) {
          res();
          return;
        }
        child.once("exit", () => res());
        child.kill("SIGTERM");
      });

    child.stdout.setEncoding("utf8");
    child.stderr.setEncoding("utf8");

    child.stdout.on("data", (chunk: string) => {
      stdoutBuf += chunk;
      for (const line of stdoutBuf.split("\n")) {
        if (line.startsWith("ARCANINE_RELAY_LISTENING ")) {
          const wsUrl = line.trim().split(/\s+/)[1];
          if (wsUrl && !settled) {
            settled = true;
            resolve({ url: wsUrl, close: cleanup });
          }
        }
      }
    });

    child.stderr.on("data", (chunk: string) => {
      stderrBuf += chunk;
    });

    child.once("error", (err) => {
      if (!settled) {
        settled = true;
        reject(err);
      }
    });

    child.once("exit", (code) => {
      if (!settled) {
        settled = true;
        reject(
          new Error(
            `arca9-relay exited early (code=${String(code)}): ${stderrBuf}`,
          ),
        );
      }
    });
  });
}

async function waitUntil(
  predicate: () => boolean,
  timeoutMs = 5000,
  label = "condition",
): Promise<void> {
  const deadline = Date.now() + timeoutMs;
  while (!predicate()) {
    if (Date.now() > deadline) {
      throw new Error(`Timed out waiting for ${label}`);
    }
    await new Promise<void>((resolve) => setTimeout(resolve, 15));
  }
}

class MockSocket implements WebSocketLike {
  binaryType = "arraybuffer";
  readyState = 0;
  readonly sent: ArcaWireFrame[] = [];
  onSend?: (frame: ArcaWireFrame) => void;
  private readonly listeners = new Map<string, Set<(event: unknown) => void>>();

  send(data: Uint8Array | ArrayBuffer): void {
    const raw =
      data instanceof Uint8Array
        ? new Uint8Array(data)
        : new Uint8Array(data);
    const frame = decodeWireFrame(raw);
    this.sent.push(frame);
    this.onSend?.(frame);
  }

  close(): void {
    if (this.readyState === 3) {
      return;
    }
    this.readyState = 3;
    this.emit("close", {});
  }

  addEventListener(
    type: "open" | "message" | "error" | "close",
    listener: (event: unknown) => void,
  ): void {
    let set = this.listeners.get(type);
    if (!set) {
      set = new Set();
      this.listeners.set(type, set);
    }
    set.add(listener);
  }

  removeEventListener(
    type: "open" | "message" | "error" | "close",
    listener: (event: unknown) => void,
  ): void {
    this.listeners.get(type)?.delete(listener);
  }

  open(): void {
    this.readyState = 1;
    this.emit("open", {});
  }

  deliver(frame: ArcaWireFrame): void {
    this.emit("message", { data: encodeWireFrame(frame) });
  }

  private emit(type: string, event: unknown): void {
    for (const listener of [...(this.listeners.get(type) ?? [])]) {
      listener(event);
    }
  }
}

describe("Wave 4: Wire Frame Codec & Streamed As-Of Read / Feed Disconnect Semantics", () => {
  test("contiguous tags 1..=44 round-trip and strict ADR-0030 validation", () => {
    assert.equal(WIRE_PROTOCOL_FRAME_TAGS.length, 48);
    for (let tag = 1; tag <= 48; tag += 1) {
      assert.equal(WIRE_PROTOCOL_FRAME_TAGS[tag - 1], tag);
    }
    assert.equal(ArcaWireFrameType.FeedSubscribe, 27);
    assert.equal(ArcaWireFrameType.FeedBatch, 28);
    assert.equal(ArcaWireFrameType.FeedCursorExpired, 29);
    assert.equal(ArcaWireFrameType.FeedUnsubscribe, 30);
    assert.equal(ArcaWireFrameType.CheckpointRequest, 39);
    assert.equal(ArcaWireFrameType.CheckpointResponse, 40);
    assert.equal(ArcaWireFrameType.SealFromCheckpointRequest, 41);
    assert.equal(MAX_FEED_BATCH_CHANGES, 1024);
    assert.equal(MAX_CHECKPOINT_LABEL_BYTES, 256);

    const sessionIdHex = idHex(0x11);
    const documentIdHex = idHex(0x22);
    const scopeIdHex = idHex(0x33);
    const ckptIdHex = idHex(0x44);
    const succDocHex = idHex(0x55);
    const succScopeHex = idHex(0x66);
    const stateHashHex = hashHex(0x77);

    const sampleMeta = {
      checkpointIdHex: ckptIdHex,
      snapshotGeneration: 3,
      stateHashHex,
      ingestCursor: 12,
      label: "Release v1.0",
      createdBy: "alice",
      createdAtUnixSecs: 1_765_000_000,
    } as const;

    const frames: ArcaWireFrame[] = [
      createFeedSubscribeFrame({
        sessionIdHex,
        documentIdHex,
        scopeIdHex,
        requestId: 10,
        afterCursor: 0,
        mode: "changes",
        maxBatchChanges: 1024,
      }),
      createFeedSubscribeFrame({
        sessionIdHex,
        documentIdHex,
        scopeIdHex,
        requestId: 11,
        afterCursor: null,
        mode: "metadata-only",
        maxBatchChanges: 1,
      }),
      createFeedBatchFrame({
        sessionIdHex,
        documentIdHex,
        scopeIdHex,
        requestId: 10,
        entries: [
          {
            ingestCursor: 1,
            changeIdHex: hashHex(0xa1),
            actorIdHex: idHex(0xa2),
            actorSequence: 1,
            transactionIdHex: idHex(0xa3),
            canonicalBytes: new Uint8Array([1, 2, 3]),
          },
          {
            ingestCursor: 2,
            changeIdHex: hashHex(0xb1),
            actorIdHex: idHex(0xb2),
            actorSequence: 2,
            transactionIdHex: idHex(0xb3),
            canonicalBytes: null,
          },
        ],
        nextCursor: 2,
        caughtUp: true,
        stateHashHex,
      }),
      createFeedCursorExpiredFrame({
        sessionIdHex,
        documentIdHex,
        scopeIdHex,
        requestId: 12,
        prunedThroughCursor: 5,
        latestCursor: 10,
        stateHashHex,
      }),
      createFeedUnsubscribeFrame({
        sessionIdHex,
        documentIdHex,
        scopeIdHex,
        requestId: 13,
      }),
      createReadAsOfCheckpointFrame({
        sessionIdHex,
        documentIdHex,
        scopeIdHex,
        requestId: 14,
        checkpointIdHex: ckptIdHex,
        queryBytes: encodeDocumentReadQuery(),
      }),
      createCheckpointCreateFrame({
        sessionIdHex,
        documentIdHex,
        scopeIdHex,
        requestId: 15,
        label: "x".repeat(MAX_CHECKPOINT_LABEL_BYTES),
      }),
      createCheckpointListFrame({
        sessionIdHex,
        documentIdHex,
        scopeIdHex,
        requestId: 16,
      }),
      createCheckpointDeleteFrame({
        sessionIdHex,
        documentIdHex,
        scopeIdHex,
        requestId: 17,
        checkpointIdHex: ckptIdHex,
      }),
      createCheckpointResponseFrame({
        sessionIdHex,
        documentIdHex,
        scopeIdHex,
        requestId: 15,
        response: { kind: "created", checkpoint: sampleMeta },
      }),
      createCheckpointResponseFrame({
        sessionIdHex,
        documentIdHex,
        scopeIdHex,
        requestId: 16,
        response: { kind: "listed", checkpoints: [sampleMeta] },
      }),
      createCheckpointResponseFrame({
        sessionIdHex,
        documentIdHex,
        scopeIdHex,
        requestId: 17,
        response: {
          kind: "deleted",
          checkpointIdHex: ckptIdHex,
          deleted: true,
        },
      }),
      createSealFromCheckpointRequestFrame({
        sessionIdHex,
        documentIdHex,
        scopeIdHex,
        requestId: 18,
        checkpointIdHex: ckptIdHex,
        successorDocumentIdHex: succDocHex,
        successorScopeIdHex: succScopeHex,
      }),
    ];

    for (const frame of frames) {
      const encoded = encodeWireFrame(frame);
      const decoded = decodeWireFrame(encoded);
      assert.deepEqual(decoded, frame);
      assert.deepEqual(encodeWireFrame(decoded), encoded);
    }

    // Strict validation failures
    assert.throws(
      () =>
        createFeedSubscribeFrame({
          sessionIdHex,
          documentIdHex,
          scopeIdHex,
          requestId: 1,
          maxBatchChanges: 0,
        }),
      (err: unknown) => isArcaError(err) && err.code === "InvalidCbor",
    );
    assert.throws(
      () =>
        createFeedSubscribeFrame({
          sessionIdHex,
          documentIdHex,
          scopeIdHex,
          requestId: 1,
          maxBatchChanges: 1025,
        }),
      (err: unknown) => isArcaError(err) && err.code === "InvalidCbor",
    );
    assert.throws(
      () =>
        createCheckpointCreateFrame({
          sessionIdHex,
          documentIdHex,
          scopeIdHex,
          requestId: 1,
          label: "a".repeat(257),
        }),
      (err: unknown) => isArcaError(err) && err.code === "InvalidCbor",
    );
    // Multi-byte UTF-8 label exceeding 256 bytes even when JS string length < 256
    assert.throws(
      () =>
        createCheckpointCreateFrame({
          sessionIdHex,
          documentIdHex,
          scopeIdHex,
          requestId: 1,
          label: "é".repeat(129),
        }),
      (err: unknown) => isArcaError(err) && err.code === "InvalidCbor",
    );
    assert.throws(
      () =>
        createCheckpointDeleteFrame({
          sessionIdHex,
          documentIdHex,
          scopeIdHex,
          requestId: 1,
          checkpointIdHex: "deadbeef",
        }),
      (err: unknown) => isArcaError(err) && err.code === "InvalidHexLength",
    );
    assert.throws(
      () =>
        createReadAsOfCheckpointFrame({
          sessionIdHex,
          documentIdHex,
          scopeIdHex,
          requestId: 1,
          checkpointIdHex: "deadbeef",
          queryBytes: encodeDocumentReadQuery(),
        }),
      (err: unknown) => isArcaError(err) && err.code === "InvalidHexLength",
    );
  });

  test("streamed ReadStreamStart/ReadStreamChunk on readAsOfCheckpoint preserves live stateHashHex and rejects pending feed on socket close", async () => {
    const docId = idHex(0x81);
    const scopeId = idHex(0x82);
    const actorId = idHex(0x83);
    const liveHash = hashHex(0xaa);
    const ckptHash = hashHex(0xbb);
    const ckptId = idHex(0x84);

    // Build a real DocumentView payload using local session so decodeDocumentView succeeds
    const localDoc = ArcaDocumentSession.create({
      documentIdHex: docId,
      scopeIdHex: scopeId,
      actorIdHex: idHex(0x85),
    });
    const paraRes = localDoc.createParagraph(0);
    const paraTextId = paraRes.created.find((c) => c.kind === "text")!.idHex;
    localDoc.insertText(paraTextId, 0, "streamed checkpoint view payload");
    const fullViewBytes = localDoc.readBytes(encodeDocumentReadQuery());
    const viewSha = sha256Hex(fullViewBytes);
    localDoc.free();

    const sock = new MockSocket();
    const client = new ArcaThinClient({
      documentIdHex: docId,
      scopeIdHex: scopeId,
      webSocketFactory: () => sock,
    });

    sock.onSend = (frame) => {
      if (frame.payload.kind === "clientOpen") {
        queueMicrotask(() => {
          sock.deliver({
            protocolVersion: WIRE_PROTOCOL_VERSION,
            frameType: ArcaWireFrameType.ServerOpen,
            sessionIdHex: actorId,
            documentIdHex: docId,
            scopeIdHex: scopeId,
            requestId: frame.requestId,
            payload: {
              kind: "serverOpen",
              maxFrameBytes: 1024 * 1024,
              presence: true,
              stateHashHex: liveHash,
              registryKeysBytes: new Uint8Array([0x80]),
            },
            checksum: null,
          });
        });
      } else if (
        frame.payload.kind === "readRequest" &&
        frame.payload.request.kind === "asOfCheckpoint"
      ) {
        const split = Math.floor(fullViewBytes.byteLength / 2);
        const reqId = frame.requestId!;
        queueMicrotask(() => {
          sock.deliver(
            createReadStreamStartFrame({
              sessionIdHex: actorId,
              documentIdHex: docId,
              scopeIdHex: scopeId,
              requestId: reqId,
              stateHashHex: ckptHash,
              totalBytes: fullViewBytes.byteLength,
              viewSha256Hex: viewSha,
            }),
          );
          sock.deliver(
            createReadStreamChunkFrame({
              sessionIdHex: actorId,
              documentIdHex: docId,
              scopeIdHex: scopeId,
              requestId: reqId,
              offset: 0,
              data: fullViewBytes.subarray(0, split),
              done: false,
            }),
          );
          sock.deliver(
            createReadStreamChunkFrame({
              sessionIdHex: actorId,
              documentIdHex: docId,
              scopeIdHex: scopeId,
              requestId: reqId,
              offset: split,
              data: fullViewBytes.subarray(split),
              done: true,
            }),
          );
        });
      }
    };

    const connectPromise = client.connect("ws://mock-relay");
    sock.open();
    await connectPromise;
    assert.equal(client.getSnapshot().stateHashHex, liveHash);

    const streamed = await client.readAsOfCheckpoint(
      ckptId,
      encodeDocumentReadQuery(),
    );
    assert.equal(streamed.stateHashHex, ckptHash);
    const decodedDoc = decodeDocumentView(streamed.viewBytes);
    assert.equal(decodedDoc.texts.length, 1);
    assert.equal(
      decodedDoc.texts[0]!.visible,
      "streamed checkpoint view payload",
    );
    // Live client stateHashHex MUST NOT be clobbered by historical as-of read!
    assert.equal(client.getSnapshot().stateHashHex, liveHash);

    // Pending feed subscription rejects cleanly when socket closes before caughtUp
    const pendingFeed = client.subscribeFeed({
      afterCursor: 0,
      mode: "changes",
      onBatch: () => {},
    });
    sock.close();
    await assert.rejects(
      pendingFeed,
      (err: unknown) => isArcaError(err) && err.code === "Disconnected",
    );
    client.dispose();

    // Also verify embedded ArcaRelaySyncSession handles streamed ReadStreamStart/ReadStreamChunk
    // for readAsOfCheckpoint and rejects pending subscribeFeed on Nack cleanly
    const embDoc = ArcaDocumentSession.create({
      documentIdHex: docId,
      scopeIdHex: scopeId,
      actorIdHex: idHex(0x86),
    });
    const embSessionId = idHex(0x87);
    const embSock = new MockSocket();
    const embSync = new ArcaRelaySyncSession({
      sessionIdHex: embSessionId,
      document: embDoc,
      webSocketFactory: () => embSock,
    });
    const embInitialHash = embDoc.stateHashHex();
    embSock.onSend = (frame) => {
      if (frame.payload.kind === "clientHello") {
        queueMicrotask(() => {
          embSock.deliver({
            protocolVersion: WIRE_PROTOCOL_VERSION,
            frameType: ArcaWireFrameType.ServerHello,
            sessionIdHex: embSessionId,
            documentIdHex: docId,
            scopeIdHex: scopeId,
            requestId: frame.requestId,
            payload: {
              kind: "serverHello",
              maxFrameBytes: 1024 * 1024,
              presence: true,
              changeBodyVersion: 2,
              canonicalStateEpoch: 4,
              snapshotBlobVersion: 4,
              stateHashHex: embInitialHash,
              officialRegistrySha256Hex: embDoc.officialRegistrySha256Hex(),
              stateProfiles: embDoc.stateProfiles(),
            },
            checksum: null,
          });
        });
      } else if (
        frame.payload.kind === "readRequest" &&
        frame.payload.request.kind === "asOfCheckpoint"
      ) {
        const split = Math.floor(fullViewBytes.byteLength / 2);
        const reqId = frame.requestId!;
        queueMicrotask(() => {
          embSock.deliver(
            createReadStreamStartFrame({
              sessionIdHex: embSessionId,
              documentIdHex: docId,
              scopeIdHex: scopeId,
              requestId: reqId,
              stateHashHex: ckptHash,
              totalBytes: fullViewBytes.byteLength,
              viewSha256Hex: viewSha,
            }),
          );
          embSock.deliver(
            createReadStreamChunkFrame({
              sessionIdHex: embSessionId,
              documentIdHex: docId,
              scopeIdHex: scopeId,
              requestId: reqId,
              offset: 0,
              data: fullViewBytes.subarray(0, split),
              done: false,
            }),
          );
          embSock.deliver(
            createReadStreamChunkFrame({
              sessionIdHex: embSessionId,
              documentIdHex: docId,
              scopeIdHex: scopeId,
              requestId: reqId,
              offset: split,
              data: fullViewBytes.subarray(split),
              done: true,
            }),
          );
        });
      } else if (frame.payload.kind === "feedSubscribe") {
        const reqId = frame.requestId!;
        queueMicrotask(() => {
          embSock.deliver({
            protocolVersion: WIRE_PROTOCOL_VERSION,
            frameType: ArcaWireFrameType.Nack,
            sessionIdHex: embSessionId,
            documentIdHex: docId,
            scopeIdHex: scopeId,
            requestId: reqId,
            payload: {
              kind: "nack",
              code: "Forbidden",
              diagnostic: "ticket lacks read permission",
              artifact: null,
              offeredVersions: [],
              supportedVersions: [],
              requiredStateProfiles: [],
              requiredOfficialRegistrySha256Hex: null,
            },
            checksum: null,
          });
        });
      }
    };
    const embConnect = embSync.connect("ws://mock-relay-embedded");
    embSock.open();
    await embConnect;
    const embStreamed = await embSync.readAsOfCheckpoint(
      ckptId,
      encodeDocumentReadQuery(),
    );
    assert.equal(embStreamed.stateHashHex, ckptHash);
    assert.equal(
      decodeDocumentView(embStreamed.viewBytes).texts[0]!.visible,
      "streamed checkpoint view payload",
    );
    await assert.rejects(
      () =>
        embSync.subscribeFeed({
          afterCursor: 0,
          mode: "changes",
          onBatch: () => {},
        }),
      (err: unknown) => isArcaError(err) && err.code === "Forbidden",
    );
    embSync.dispose();
    embDoc.free();
  });

  test("client.bundle.mjs and esm/thin_client.mjs stay 100% WASM-free and Node-free with Wave 4 exports", () => {
    const distDir = join(__dirname, "../dist");
    const clientBundle = readFileSync(join(distDir, "client.bundle.mjs"), "utf8");
    const esmThin = readFileSync(join(distDir, "esm/thin_client.mjs"), "utf8");
    for (const [label, src] of [
      ["dist/client.bundle.mjs", clientBundle],
      ["dist/esm/thin_client.mjs", esmThin],
    ] as const) {
      assert.equal(
        /WebAssembly|collab_wasm|WasmRuntime|__arca_web_wasm|require\s*\(|['"]node:/.test(
          src,
        ),
        false,
        `${label} must stay 100% WASM-free and Node-free`,
      );
      assert.match(src, /createFeedSubscribeFrame/);
      assert.match(src, /createCheckpointCreateFrame/);
      assert.match(src, /createSealFromCheckpointRequestFrame/);
      assert.match(src, /WIRE_PROTOCOL_FRAME_TAGS/);
    }
  });
});

describe("Wave 4 Item 5 E2E: Per-Scope Protocol Change Feed against live arca9-relay", () => {
  test("replay (changes + metadata-only), live pushes, afterCursor: null, unsubscribe barrier, read-only JWT, embedded session, and post-prune FeedCursorExpired fallback", async () => {
    const dataDir = mkdtempSync(join(tmpdir(), "arca9-wave4-item5-"));
    const docId = randomNonZeroId16Hex();
    const scopeId = randomNonZeroId16Hex();
    const secret = "arcanine-wave4-item5-hs256-secret-key-at-least-32-bytes";
    const envVar = "ARCA9_WAVE4_ITEM5_SECRET";
    const nowSec = Math.floor(Date.now() / 1000);

    const rwTicket = mintTestRoomTicketHs256(secret, {
      sub: "feed-writer",
      doc: docId,
      scope: scopeId,
      perms: ["read", "write"],
      exp: nowSec + 600,
    });
    const readOnlyTicket = mintTestRoomTicketHs256(secret, {
      sub: "feed-reader",
      doc: docId,
      scope: scopeId,
      perms: ["read"],
      exp: nowSec + 600,
    });

    const relayArgs = [
      "--document-id",
      docId,
      "--scope-id",
      scopeId,
      "--provider",
      "filesystem",
      "--data-dir",
      dataDir,
      "--snapshot-every",
      "2",
      "--shutdown-flush-snapshots",
      "--require-auth",
      "--auth-hs256-secret-env",
      envVar,
    ];

    let relay = await startLiveRelayServer(relayArgs, { [envVar]: secret });
    const writer = new ArcaThinClient({
      documentIdHex: docId,
      scopeIdHex: scopeId,
      ticket: rwTicket,
    });
    const reader = new ArcaThinClient({
      documentIdHex: docId,
      scopeIdHex: scopeId,
      ticket: readOnlyTicket,
    });
    const embeddedDoc = ArcaDocumentSession.create({
      documentIdHex: docId,
      scopeIdHex: scopeId,
      actorIdHex: randomNonZeroId16Hex(),
    });
    const embeddedReader = new ArcaRelaySyncSession({
      sessionIdHex: randomNonZeroId16Hex(),
      document: embeddedDoc,
      ticket: readOnlyTicket,
    });

    try {
      await writer.connect(relay.url);
      await reader.connect(relay.url);

      // Author 4 historical commits on the writer
      const createRes = await writer.executeStep(
        createParagraphStep(writer.getSnapshot().registryKeys),
      );
      const paraId = createRes.created.find((c) => c.kind === "component")!.idHex;
      const textId = createRes.created.find((c) => c.kind === "text")!.idHex;
      const rootNeighbors = blockNeighbors([], 0);
      await writer.executeStep(
        attachToScopeRootStep(paraId, rootNeighbors.before, rootNeighbors.after),
      );
      await writer.executeStep({
        kind: "insertText",
        textIdHex: textId,
        scalarIndex: 0,
        text: "Alpha ",
      });
      await writer.executeStep({
        kind: "insertText",
        textIdHex: textId,
        scalarIndex: 6,
        text: "Beta ",
      });
      await writer.executeStep({
        kind: "insertText",
        textIdHex: textId,
        scalarIndex: 11,
        text: "Gamma",
      });

      // 1. Read-only thin client replays from cursor 0 in "changes" mode with small batch size (2)
      const receivedBatches: ArcaFeedBatch[] = [];
      const seenCursors: number[] = [];
      const seenChangeIds = new Set<string>();
      const subRes = await reader.subscribeFeed({
        afterCursor: 0,
        mode: "changes",
        maxBatchChanges: 2,
        onBatch: (batch) => {
          receivedBatches.push(batch);
          for (const entry of batch.entries) {
            if (seenCursors.length > 0) {
              assert.ok(
                entry.ingestCursor > seenCursors[seenCursors.length - 1]!,
                `ingestCursor must be strictly ascending: ${entry.ingestCursor} <= ${seenCursors[seenCursors.length - 1]}`,
              );
            }
            assert.equal(seenChangeIds.has(entry.changeIdHex), false, "zero duplicate changeIds");
            assert.ok(entry.canonicalBytes !== null, "changes mode must populate canonicalBytes");
            assert.equal(computeChangeIdHex(entry.canonicalBytes), entry.changeIdHex);
            assert.ok(entry.actorSequence >= 1);
            seenCursors.push(entry.ingestCursor);
            seenChangeIds.add(entry.changeIdHex);
          }
        },
      });
      assert.equal(subRes.status, "caughtUp");
      assert.equal(subRes.batch.caughtUp, true);
      assert.equal(seenCursors.length, 5);
      assert.ok(receivedBatches.length >= 3, "maxBatchChanges=2 must paginate 5 entries across >=3 batches");
      assert.equal(receivedBatches[0]!.caughtUp, false);
      assert.equal(receivedBatches[receivedBatches.length - 1]!.caughtUp, true);
      const cursorAfterReplay = subRes.nextCursor;
      assert.equal(cursorAfterReplay, seenCursors[seenCursors.length - 1]);

      // 2. Live commits stream automatically with strictly ascending ingestCursor and 0 duplicates
      await writer.executeStep({
        kind: "insertText",
        textIdHex: textId,
        scalarIndex: 16,
        text: " Delta",
      });
      await writer.executeStep({
        kind: "insertText",
        textIdHex: textId,
        scalarIndex: 22,
        text: " Epsilon",
      });
      await waitUntil(() => seenCursors.length === 7, 5000, "2 live FeedBatch entries");
      assert.equal(seenChangeIds.size, 7);

      // 3. Unsubscribe barrier stops pushes while keeping socket open
      await reader.unsubscribeFeed();
      assert.equal(reader.getSnapshot().status, "connected");
      const countAfterUnsub = seenCursors.length;
      await writer.executeStep({
        kind: "insertText",
        textIdHex: textId,
        scalarIndex: 30,
        text: " Zeta",
      });
      // Prove socket still open & server has processed the commit after unsubscribe
      const liveDocView = await reader.readDocument();
      assert.equal(
        liveDocView.texts.find((t) => t.textIdHex === textId)?.visible,
        "Alpha Beta Gamma Delta Epsilon Zeta",
      );
      assert.equal(seenCursors.length, countAfterUnsub, "zero FeedBatch pushes after unsubscribeFeed barrier");

      // 4. MetadataOnly replay from cursor 0
      const metaEntriesCount = { count: 0 };
      const metaRes = await reader.subscribeFeed({
        afterCursor: 0,
        mode: "metadata-only",
        maxBatchChanges: 64,
        onBatch: (batch) => {
          for (const entry of batch.entries) {
            assert.equal(entry.canonicalBytes, null, "metadata-only must set canonicalBytes=null");
            assert.equal(entry.changeIdHex.length, 64);
            assert.equal(entry.actorIdHex.length, 32);
            assert.equal(entry.transactionIdHex.length, 32);
            assert.ok(entry.actorSequence >= 1);
            metaEntriesCount.count += 1;
          }
        },
      });
      assert.equal(metaRes.status, "caughtUp");
      assert.equal(metaEntriesCount.count, 8);
      await reader.unsubscribeFeed();

      // 5. afterCursor: null starts at live tip (empty initial caughtUp batch, then live commits)
      const liveOnlyBatches: ArcaFeedBatch[] = [];
      const liveSub = await reader.subscribeFeed({
        afterCursor: null,
        mode: "changes",
        onBatch: (batch) => liveOnlyBatches.push(batch),
      });
      assert.equal(liveSub.status, "caughtUp");
      assert.equal(liveSub.batch.entries.length, 0);
      assert.equal(liveSub.nextCursor, metaRes.nextCursor);
      await writer.executeStep({
        kind: "insertText",
        textIdHex: textId,
        scalarIndex: 35,
        text: " Eta",
      });
      await waitUntil(
        () => liveOnlyBatches.some((b) => b.entries.length > 0),
        5000,
        "live-only FeedBatch",
      );
      const liveEntry = liveOnlyBatches.find((b) => b.entries.length > 0)!.entries[0]!;
      assert.ok(liveEntry.ingestCursor > liveSub.nextCursor);
      await reader.unsubscribeFeed();

      // 6. Embedded ArcaRelaySyncSession also supports subscribeFeed + live pushes + unsubscribeFeed
      await embeddedReader.connect(relay.url);
      const embeddedCursors: number[] = [];
      const embSub = await embeddedReader.subscribeFeed({
        afterCursor: 0n,
        mode: "changes",
        onBatch: (batch) => {
          for (const entry of batch.entries) {
            embeddedCursors.push(entry.ingestCursor);
          }
        },
      });
      assert.equal(embSub.status, "caughtUp");
      assert.equal(embeddedCursors.length, 9);
      await writer.executeStep({
        kind: "insertText",
        textIdHex: textId,
        scalarIndex: 39,
        text: " Theta",
      });
      await waitUntil(() => embeddedCursors.length === 10, 5000, "embedded live feed entry");
      await embeddedReader.unsubscribeFeed();

      // 7. Post-14e `arca9-relay prune-changes` -> FeedCursorExpired -> fallback to readDocument()
      writer.disconnect();
      reader.disconnect();
      embeddedReader.disconnect();
      await relay.close();

      execFileSync(
        resolveRelayBinaryPath(),
        [
          "prune-changes",
          "--provider",
          "filesystem",
          "--data-dir",
          dataDir,
          "--document-id",
          docId,
          "--scope-id",
          scopeId,
          "--min-age-secs",
          "0",
          "--retain-tail",
          "1",
        ],
        { encoding: "utf8" },
      );

      relay = await startLiveRelayServer(relayArgs, { [envVar]: secret });
      await writer.connect(relay.url);
      await reader.connect(relay.url);

      let expiredFromCallback: ArcaFeedCursorExpired | null = null;
      const expiredRes = await reader.subscribeFeed({
        afterCursor: 0,
        mode: "changes",
        onBatch: () => {
          assert.fail("pruned cursor must emit FeedCursorExpired, not FeedBatch");
        },
        onCursorExpired: (expired) => {
          expiredFromCallback = expired;
        },
      });
      assert.equal(expiredRes.status, "cursorExpired");
      assert.ok(expiredFromCallback !== null);
      assert.ok(expiredRes.prunedThroughCursor >= 1);
      assert.ok(expiredRes.latestCursor >= expiredRes.prunedThroughCursor);
      assert.equal(expiredRes.stateHashHex.length, 64);

      // Host falls back cleanly to readDocument() and resumes from latestCursor
      const recoveredDoc = await reader.readDocument();
      assert.equal(
        recoveredDoc.texts.find((t) => t.textIdHex === textId)?.visible,
        "Alpha Beta Gamma Delta Epsilon Zeta Eta Theta",
      );
      const resumedCursors: number[] = [];
      const resumed = await reader.subscribeFeed({
        afterCursor: expiredRes.latestCursor,
        mode: "changes",
        onBatch: (batch) => {
          for (const e of batch.entries) {
            resumedCursors.push(e.ingestCursor);
          }
        },
      });
      assert.equal(resumed.status, "caughtUp");
      await writer.executeStep({
        kind: "insertText",
        textIdHex: textId,
        scalarIndex: 45,
        text: " Iota",
      });
      await waitUntil(() => resumedCursors.length === 1, 5000, "post-recovery live feed entry");
      assert.ok(resumedCursors[0]! > expiredRes.latestCursor);
      await reader.unsubscribeFeed();
    } finally {
      writer.dispose();
      reader.dispose();
      embeddedReader.dispose();
      embeddedDoc.free();
      await relay.close();
      rmSync(dataDir, { recursive: true, force: true });
    }
  });

  test("throwing in onBatch (replay & live) or onCursorExpired never disconnects ArcaThinClient or ArcaRelaySyncSession", async () => {
    const dataDir = mkdtempSync(join(tmpdir(), "arca9-wave4-callback-iso-"));
    const docId = randomNonZeroId16Hex();
    const scopeId = randomNonZeroId16Hex();
    const relayArgs = [
      "--document-id",
      docId,
      "--scope-id",
      scopeId,
      "--provider",
      "filesystem",
      "--data-dir",
      dataDir,
      "--snapshot-every",
      "2",
      "--shutdown-flush-snapshots",
    ];

    let relay = await startLiveRelayServer(relayArgs);
    const writer = new ArcaThinClient({ documentIdHex: docId, scopeIdHex: scopeId });
    const thin = new ArcaThinClient({ documentIdHex: docId, scopeIdHex: scopeId });
    const embDoc = ArcaDocumentSession.create({
      documentIdHex: docId,
      scopeIdHex: scopeId,
      actorIdHex: randomNonZeroId16Hex(),
    });
    const emb = new ArcaRelaySyncSession({
      sessionIdHex: randomNonZeroId16Hex(),
      document: embDoc,
    });

    try {
      await writer.connect(relay.url);
      await thin.connect(relay.url);
      await emb.connect(relay.url);

      // Seed 4 historical commits so maxBatchChanges=1 produces multiple intermediate replay pages.
      const createRes = await writer.executeStep(
        createParagraphStep(writer.getSnapshot().registryKeys),
      );
      const paraId = createRes.created.find((c) => c.kind === "component")!.idHex;
      const textId = createRes.created.find((c) => c.kind === "text")!.idHex;
      const rootNeighbors = blockNeighbors([], 0);
      await writer.executeStep(
        attachToScopeRootStep(paraId, rootNeighbors.before, rootNeighbors.after),
      );
      await writer.executeStep({
        kind: "insertText",
        textIdHex: textId,
        scalarIndex: 0,
        text: "One ",
      });
      await writer.executeStep({
        kind: "insertText",
        textIdHex: textId,
        scalarIndex: 4,
        text: "Two",
      });
      await writer.createCheckpoint("cb-iso-v1");

      // --- ArcaThinClient ---
      // 1a. Intermediate replay page (`caughtUp: false`) throws -> rejects with exact callback error, socket stays connected.
      let thinInterPages = 0;
      await assert.rejects(
        () =>
          thin.subscribeFeed({
            afterCursor: 0,
            mode: "metadata-only",
            maxBatchChanges: 1,
            onBatch: (batch) => {
              thinInterPages += 1;
              if (!batch.caughtUp) {
                throw new Error("boom-thin-intermediate");
              }
            },
          }),
        /boom-thin-intermediate/,
      );
      assert.equal(thinInterPages, 1, "must stop invoking failed replay callback after throw");
      assert.equal(thin.getSnapshot().status, "connected");
      assert.equal((await thin.listCheckpoints()).length, 1);
      assert.equal((await thin.readDocument()).texts[0]!.visible, "One Two");

      // 1b. Final caught-up replay page (`caughtUp: true`) throws -> rejects with exact callback error, socket stays connected.
      await assert.rejects(
        () =>
          thin.subscribeFeed({
            afterCursor: 0,
            mode: "metadata-only",
            maxBatchChanges: 64,
            onBatch: (batch) => {
              if (batch.caughtUp) {
                throw new Error("boom-thin-caught-up");
              }
            },
          }),
        /boom-thin-caught-up/,
      );
      assert.equal(thin.getSnapshot().status, "connected");
      assert.equal((await thin.listCheckpoints()).length, 1);

      // 1c. Live push (`requestId === null`) throws -> socket stays connected, subsequent live pushes + reads still succeed.
      let thinLiveSeen = 0;
      const thinLiveSub = await thin.subscribeFeed({
        afterCursor: null,
        mode: "metadata-only",
        onBatch: (batch) => {
          if (batch.entries.length > 0) {
            thinLiveSeen += 1;
            if (thinLiveSeen === 1) {
              throw new Error("boom-thin-live");
            }
          }
        },
      });
      assert.equal(thinLiveSub.status, "caughtUp");
      await writer.executeStep({
        kind: "insertText",
        textIdHex: textId,
        scalarIndex: 7,
        text: " Three",
      });
      await waitUntil(() => thinLiveSeen === 1, 5000, "thin first live push");
      assert.equal(thin.getSnapshot().status, "connected");
      assert.equal((await thin.listCheckpoints()).length, 1);
      assert.equal((await thin.readDocument()).texts[0]!.visible, "One Two Three");
      await writer.executeStep({
        kind: "insertText",
        textIdHex: textId,
        scalarIndex: 13,
        text: " Four",
      });
      await waitUntil(() => thinLiveSeen === 2, 5000, "thin second live push after throw");
      await thin.unsubscribeFeed();

      // --- ArcaRelaySyncSession ---
      // 2a. Intermediate replay page (`caughtUp: false`) throws -> rejects with exact callback error, socket stays connected.
      let embInterPages = 0;
      await assert.rejects(
        () =>
          emb.subscribeFeed({
            afterCursor: 0,
            mode: "metadata-only",
            maxBatchChanges: 1,
            onBatch: (batch) => {
              embInterPages += 1;
              if (!batch.caughtUp) {
                throw new Error("boom-emb-intermediate");
              }
            },
          }),
        /boom-emb-intermediate/,
      );
      assert.equal(embInterPages, 1);
      assert.equal(emb.getSnapshot().status, "connected");
      assert.equal((await emb.listCheckpoints()).length, 1);

      // 2b. Final caught-up replay page (`caughtUp: true`) throws -> rejects with exact callback error, socket stays connected.
      await assert.rejects(
        () =>
          emb.subscribeFeed({
            afterCursor: 0,
            mode: "metadata-only",
            maxBatchChanges: 64,
            onBatch: (batch) => {
              if (batch.caughtUp) {
                throw new Error("boom-emb-caught-up");
              }
            },
          }),
        /boom-emb-caught-up/,
      );
      assert.equal(emb.getSnapshot().status, "connected");
      assert.equal((await emb.listCheckpoints()).length, 1);

      // 2c. Live push (`requestId === null`) throws -> socket stays connected, subsequent live pushes + listCheckpoints succeed.
      let embLiveSeen = 0;
      const embLiveSub = await emb.subscribeFeed({
        afterCursor: null,
        mode: "metadata-only",
        onBatch: (batch) => {
          if (batch.entries.length > 0) {
            embLiveSeen += 1;
            if (embLiveSeen === 1) {
              throw new Error("boom-emb-live");
            }
          }
        },
      });
      assert.equal(embLiveSub.status, "caughtUp");
      await writer.executeStep({
        kind: "insertText",
        textIdHex: textId,
        scalarIndex: 18,
        text: " Five",
      });
      await waitUntil(() => embLiveSeen === 1, 5000, "emb first live push");
      assert.equal(emb.getSnapshot().status, "connected");
      assert.equal((await emb.listCheckpoints()).length, 1);
      await writer.executeStep({
        kind: "insertText",
        textIdHex: textId,
        scalarIndex: 23,
        text: " Six",
      });
      await waitUntil(() => embLiveSeen === 2, 5000, "emb second live push after throw");
      await emb.unsubscribeFeed();

      // --- onCursorExpired throw isolation (both ArcaThinClient and ArcaRelaySyncSession) ---
      writer.disconnect();
      thin.disconnect();
      emb.disconnect();
      await relay.close();

      execFileSync(
        resolveRelayBinaryPath(),
        [
          "prune-changes",
          "--provider",
          "filesystem",
          "--data-dir",
          dataDir,
          "--document-id",
          docId,
          "--scope-id",
          scopeId,
          "--min-age-secs",
          "0",
          "--retain-tail",
          "1",
        ],
        { encoding: "utf8" },
      );

      relay = await startLiveRelayServer(relayArgs);
      await thin.connect(relay.url);
      await emb.connect(relay.url);

      await assert.rejects(
        () =>
          thin.subscribeFeed({
            afterCursor: 0,
            mode: "metadata-only",
            onBatch: () => {},
            onCursorExpired: () => {
              throw new Error("boom-thin-cursor-expired");
            },
          }),
        /boom-thin-cursor-expired/,
      );
      assert.equal(thin.getSnapshot().status, "connected");
      assert.equal((await thin.listCheckpoints()).length, 1);
      assert.equal(
        (await thin.readDocument()).texts[0]!.visible,
        "One Two Three Four Five Six",
      );

      await assert.rejects(
        () =>
          emb.subscribeFeed({
            afterCursor: 0,
            mode: "metadata-only",
            onBatch: () => {},
            onCursorExpired: () => {
              throw new Error("boom-emb-cursor-expired");
            },
          }),
        /boom-emb-cursor-expired/,
      );
      assert.equal(emb.getSnapshot().status, "connected");
      assert.equal((await emb.listCheckpoints()).length, 1);
    } finally {
      writer.dispose();
      thin.dispose();
      emb.dispose();
      embDoc.free();
      await relay.close();
      rmSync(dataDir, { recursive: true, force: true });
    }
  });
});

describe("Wave 4 Item 9 E2E: Named Pinned Checkpoints, As-Of Reads & Checkpoint-Seeded Restore", () => {
  test("create/list/as-of read/delete/sealFromCheckpoint under default TriggeredByLimit with offline merge immunity, PolicyRefused reapply, SuccessorIdMap, and intact scope_policy", async () => {
    const dataDir = mkdtempSync(join(tmpdir(), "arca9-wave4-item9-"));
    const docId = randomNonZeroId16Hex();
    const scope1Id = randomNonZeroId16Hex();
    const scope2Id = randomNonZeroId16Hex();
    const secret = "arcanine-wave4-item9-hs256-secret-key-at-least-32-bytes";
    const envVar = "ARCA9_WAVE4_ITEM9_SECRET";
    const nowSec = Math.floor(Date.now() / 1000);

    const adminTicketS1 = mintTestRoomTicketHs256(secret, {
      sub: "admin-author",
      doc: docId,
      scope: scope1Id,
      perms: ["read", "write", "comment", "seal", "structural"],
      exp: nowSec + 600,
    });
    const readTicketS1 = mintTestRoomTicketHs256(secret, {
      sub: "watcher-user",
      doc: docId,
      scope: scope1Id,
      perms: ["read"],
      exp: nowSec + 600,
    });
    const offlineRwTicketS1 = mintTestRoomTicketHs256(secret, {
      sub: "offline-device",
      doc: docId,
      scope: scope1Id,
      perms: ["read", "write"],
      exp: nowSec + 600,
    });
    const readTicketS2 = mintTestRoomTicketHs256(secret, {
      sub: "successor-reader",
      doc: docId,
      scope: scope2Id,
      perms: ["read", "write"],
      exp: nowSec + 600,
    });

    // Multi-room relay with DEFAULT SealPolicy::TriggeredByLimit (no --seal-policy anytime!)
    const relay = await startLiveRelayServer(
      [
        "--multi-room",
        "--provider",
        "filesystem",
        "--data-dir",
        dataDir,
        "--require-auth",
        "--auth-hs256-secret-env",
        envVar,
      ],
      { [envVar]: secret },
    );

    const writer = new ArcaThinClient({
      documentIdHex: docId,
      scopeIdHex: scope1Id,
      ticket: adminTicketS1,
    });
    const watcher = new ArcaThinClient({
      documentIdHex: docId,
      scopeIdHex: scope1Id,
      ticket: readTicketS1,
    });
    const offlineDoc = ArcaDocumentSession.create({
      documentIdHex: docId,
      scopeIdHex: scope1Id,
      actorIdHex: randomNonZeroId16Hex(),
    });
    const offlineSync = new ArcaRelaySyncSession({
      sessionIdHex: randomNonZeroId16Hex(),
      document: offlineDoc,
      ticket: offlineRwTicketS1,
    });
    const embSealDoc = ArcaDocumentSession.create({
      documentIdHex: docId,
      scopeIdHex: scope1Id,
      actorIdHex: randomNonZeroId16Hex(),
    });
    const embSealSync = new ArcaRelaySyncSession({
      sessionIdHex: randomNonZeroId16Hex(),
      document: embSealDoc,
      ticket: adminTicketS1,
    });
    const lateReconnectClient = new ArcaThinClient({
      documentIdHex: docId,
      scopeIdHex: scope1Id,
      ticket: readTicketS1,
    });
    const successorClient = new ArcaThinClient({
      documentIdHex: docId,
      scopeIdHex: scope2Id,
      ticket: readTicketS2,
    });

    try {
      await writer.connect(relay.url);
      await watcher.connect(relay.url);

      // 1. Set genesis scope_policy BEFORE any scope-root placements
      await writer.setScopePolicy({
        scopeRoot: {
          allowedDefinitions: [
            { typeId: "core.callout", schemaVersion: 1 },
            { typeId: "core.image", schemaVersion: 1 },
            { typeId: "core.paragraph", schemaVersion: 1 },
          ],
          max: 32,
        },
      });
      const initialPolicy = await writer.readScopePolicy();
      assert.ok(initialPolicy !== null);
      assert.equal(initialPolicy.effective.scopeRoot?.max, 32);

      // 2. Author rich v1 content: section (callout) + nested paragraph + media image (asset_ref) + comment
      const keys = writer.getSnapshot().registryKeys;
      const calloutDef = resolveDefinition(keys, "core.callout", 1);
      const paraDef = resolveDefinition(keys, "core.paragraph", 1);
      const imageDef = resolveDefinition(keys, "core.image", 1);

      const section1Create = await writer.executeStep({
        kind: "createComponent",
        definition: calloutDef,
        initialFields: [["variant", Cbor.text("info")]],
        references: [],
      });
      const section1Id = section1Create.created.find((c) => c.kind === "component")!.idHex;
      const n0 = blockNeighbors([], 0);
      await writer.executeStep(attachToScopeRootStep(section1Id, n0.before, n0.after));

      const para1Create = await writer.executeStep({
        kind: "createComponent",
        definition: paraDef,
        initialFields: [],
        references: [],
      });
      const para1Id = para1Create.created.find((c) => c.kind === "component")!.idHex;
      const para1TextId = para1Create.created.find((c) => c.kind === "text")!.idHex;
      await writer.executeStep({
        kind: "attachComponent",
        componentIdHex: para1Id,
        target: { kind: "slot", parentIdHex: section1Id, slot: "content" },
        before: { kind: "start" },
        after: { kind: "end" },
      });
      await writer.executeStep({
        kind: "insertText",
        textIdHex: para1TextId,
        scalarIndex: 0,
        text: "Checkpoint v1 paragraph",
      });

      const imageCreate = await writer.executeStep({
        kind: "createComponent",
        definition: imageDef,
        initialFields: [["asset_ref", Cbor.text("asset://v1/hero.png")]],
        references: [],
      });
      const imageId = imageCreate.created.find((c) => c.kind === "component")!.idHex;
      const imageCaptionId = imageCreate.created.find((c) => c.kind === "text")!.idHex;
      const n1 = blockNeighbors([section1Id], 1);
      await writer.executeStep(
        attachToScopeRootStep(imageId, n1.before, n1.after),
      );
      await writer.executeStep({
        kind: "insertText",
        textIdHex: imageCaptionId,
        scalarIndex: 0,
        text: "Hero v1 caption",
      });

      const commentCreate = await writer.executeStep({
        kind: "createComment",
        textIdHex: para1TextId,
        startScalar: 0,
        endScalar: 10,
        body: "v1 review note",
        createdBy: "admin-author",
        quotedContext: "Checkpoint",
      });
      const commentId = commentCreate.created.find((c) => c.kind === "comment")!.idHex;

      const v1StateHash = writer.getSnapshot().stateHashHex!;

      // 3. Create named checkpoints & verify listCheckpoints()
      const ckpt1 = await writer.createCheckpoint("Release v1.0");
      assert.equal(ckpt1.label, "Release v1.0");
      assert.equal(ckpt1.createdBy, "admin-author");
      assert.equal(ckpt1.stateHashHex, v1StateHash);
      assert.ok(ckpt1.snapshotGeneration >= 1);
      assert.ok(ckpt1.ingestCursor >= 1);
      assert.ok(ckpt1.createdAtUnixSecs > 0);

      const ckptTemp = await writer.createCheckpoint("Scratch to delete");
      const listedBefore = await watcher.listCheckpoints();
      assert.equal(listedBefore.length, 2);
      assert.deepEqual(
        listedBefore.map((c) => c.checkpointIdHex).sort(),
        [ckpt1.checkpointIdHex, ckptTemp.checkpointIdHex].sort(),
      );

      // 4. Apply later v2 edits (section, paragraph, media asset_ref, comment reply + status)
      await writer.executeStep({
        kind: "insertText",
        textIdHex: para1TextId,
        scalarIndex: "Checkpoint v1 paragraph".length,
        text: " — mutated in v2",
      });
      const section2Create = await writer.executeStep({
        kind: "createComponent",
        definition: calloutDef,
        initialFields: [["variant", Cbor.text("warning")]],
        references: [],
      });
      const section2Id = section2Create.created.find((c) => c.kind === "component")!.idHex;
      const n2 = blockNeighbors([section1Id, imageId], 2);
      await writer.executeStep(
        attachToScopeRootStep(section2Id, n2.before, n2.after),
      );
      await writer.executeStep({
        kind: "setField",
        componentIdHex: imageId,
        field: "asset_ref",
        key: null,
        value: { kind: "set", value: Cbor.text("asset://v2/hero-mutated.png") },
      });
      await writer.executeStep(
        appendCommentStep(commentId, "v2 follow-up reply", "admin-author"),
      );
      await writer.executeStep(setCommentStatusStep(commentId, "resolved"));

      const v2StateHash = writer.getSnapshot().stateHashHex!;
      assert.notEqual(v2StateHash, v1StateHash);

      // 5. As-Of Reads (thin + embedded) see exact v1 checkpoint while live room retains v2
      const asOfDoc = await watcher.readDocumentAsOfCheckpoint(ckpt1.checkpointIdHex);
      assert.deepEqual(asOfDoc.rootChildrenIdHex, [section1Id, imageId]);
      assert.equal(
        asOfDoc.texts.find((t) => t.textIdHex === para1TextId)?.visible,
        "Checkpoint v1 paragraph",
      );
      const asOfImage = asOfDoc.components.find((c) => c.componentIdHex === imageId)!;
      const asOfAssetRef = asOfImage.fields.get("asset_ref")!;
      assert.equal(asOfAssetRef.kind, "value");
      assert.equal(asOfAssetRef.isSet, true);
      assert.deepEqual(asOfAssetRef.value, Cbor.text("asset://v1/hero.png"));
      assert.equal(asOfDoc.comments.length, 1);
      assert.equal(asOfDoc.comments[0]!.messages.length, 1);
      assert.equal(asOfDoc.comments[0]!.status, "open");
      // Watcher live state hash remains v2 (NOT overwritten by as-of read)
      assert.equal(watcher.getSnapshot().stateHashHex, v2StateHash);

      const asOfSubtree = await watcher.readSubtreeAsOfCheckpoint(
        ckpt1.checkpointIdHex,
        section1Id,
      );
      assert.equal(asOfSubtree.rootComponentIdHex, section1Id);
      assert.equal(
        asOfSubtree.texts.find((t) => t.textIdHex === para1TextId)?.visible,
        "Checkpoint v1 paragraph",
      );

      const asOfBatch = await watcher.readBatchAsOfCheckpoint(
        ckpt1.checkpointIdHex,
        [{ kind: "text", textIdHex: para1TextId }],
      );
      assert.equal(decodeTextView(asOfBatch[0]!).visible, "Checkpoint v1 paragraph");

      // Live room still retains v2 edits
      const liveV2Doc = await watcher.readDocument();
      assert.deepEqual(liveV2Doc.rootChildrenIdHex, [section1Id, imageId, section2Id]);
      assert.equal(
        liveV2Doc.texts.find((t) => t.textIdHex === para1TextId)?.visible,
        "Checkpoint v1 paragraph — mutated in v2",
      );

      // Unknown checkpointId returns non-closing CheckpointNotFound Nack
      await assert.rejects(
        () => watcher.readDocumentAsOfCheckpoint(idHex(0xef)),
        (err: unknown) => isArcaError(err) && err.code === "CheckpointNotFound",
      );
      assert.equal(watcher.getSnapshot().status, "connected");

      // 6. Connect offline embedded device at v2:
      //    - read-only / [read, write] (without "seal") can list & as-of read, but is refused with Forbidden on Create/Delete (Decision D4)
      //    - embedded session holding "seal" creates & deletes checkpoints cleanly
      //    - then offlineSync disconnects and authors a pre-restore offline edit
      await offlineSync.connect(relay.url);
      const embAsOfDoc = await offlineSync.readDocumentAsOfCheckpoint(ckpt1.checkpointIdHex);
      assert.equal(
        embAsOfDoc.texts.find((t) => t.textIdHex === para1TextId)?.visible,
        "Checkpoint v1 paragraph",
      );
      const embListBefore = await offlineSync.listCheckpoints();
      assert.equal(embListBefore.length, 2);
      await assert.rejects(
        () => offlineSync.createCheckpoint("Embedded scratch denied"),
        (err: unknown) => isArcaError(err) && err.code === "Forbidden",
      );
      assert.equal(offlineSync.getSnapshot().status, "connected");
      await assert.rejects(
        () => offlineSync.deleteCheckpoint(ckptTemp.checkpointIdHex),
        (err: unknown) => isArcaError(err) && err.code === "Forbidden",
      );
      assert.equal(offlineSync.getSnapshot().status, "connected");

      await embSealSync.connect(relay.url);
      const embCkpt = await embSealSync.createCheckpoint("Embedded scratch");
      assert.equal(embCkpt.label, "Embedded scratch");
      const embList = await embSealSync.listCheckpoints();
      assert.equal(embList.length, 3);
      const embDel = await embSealSync.deleteCheckpoint(embCkpt.checkpointIdHex);
      assert.equal(embDel.deleted, true);
      embSealSync.disconnect();

      offlineSync.disconnect();
      const offlineCommit = offlineDoc.insertText(
        para1TextId,
        "Checkpoint v1 paragraph — mutated in v2".length,
        " [OFFLINE PRE-RESTORE]",
      );
      assert.ok(offlineCommit.outboundChange.byteLength > 0);

      // 7. deleteCheckpoint() idempotency
      const del1 = await writer.deleteCheckpoint(ckptTemp.checkpointIdHex);
      assert.deepEqual(del1, {
        checkpointIdHex: ckptTemp.checkpointIdHex,
        deleted: true,
      });
      const del2 = await writer.deleteCheckpoint(ckptTemp.checkpointIdHex);
      assert.deepEqual(del2, {
        checkpointIdHex: ckptTemp.checkpointIdHex,
        deleted: false,
      });
      const listedAfterDel = await watcher.listCheckpoints();
      assert.equal(listedAfterDel.length, 1);
      assert.equal(listedAfterDel[0]!.checkpointIdHex, ckpt1.checkpointIdHex);

      // 8. sealFromCheckpoint() succeeds under default TriggeredByLimit and delivers SuccessorIdMap inline + broadcast
      const lineage = await writer.sealFromCheckpoint(
        ckpt1.checkpointIdHex,
        docId,
        scope2Id,
      );
      assert.ok(lineage.seal !== null);
      assert.equal(lineage.seal.successorDocumentIdHex, docId);
      assert.equal(lineage.seal.successorScopeIdHex, scope2Id);
      assert.equal(lineage.seal.sealedStateHashHex, v2StateHash);
      assert.ok(lineage.successorIdMap != null, "connected caller receives inline SuccessorIdMap");
      const idMap = lineage.successorIdMap;
      const mappedSection1Id = idMap.components.get(section1Id)!;
      const mappedPara1Id = idMap.components.get(para1Id)!;
      const mappedImageId = idMap.components.get(imageId)!;
      const mappedPara1TextId = idMap.texts.get(para1TextId)!;
      const mappedCommentId = idMap.comments.get(commentId)!;
      assert.ok(mappedSection1Id && mappedPara1Id && mappedImageId);
      assert.ok(mappedPara1TextId && mappedCommentId);
      assert.equal(idMap.components.has(section2Id), false, "v2 section must NOT be in restored v1 SuccessorIdMap");

      // Watcher also received unsolicited ScopeLineage broadcast
      await waitUntil(
        () => watcher.getSnapshot().lineage?.seal?.successorScopeIdHex === scope2Id,
        5000,
        "watcher ScopeLineage broadcast",
      );

      // 9. Pre-restore offline writes are blocked with DocumentSealed
      await offlineSync.connect(relay.url);
      await waitUntil(
        () =>
          offlineSync.getSnapshot().lastTerminalNack?.code === "DocumentSealed" ||
          offlineSync.getSnapshot().lineage?.seal?.successorScopeIdHex === scope2Id,
        5000,
        "offline device DocumentSealed refusal",
      );
      assert.equal(offlineSync.getSnapshot().lastTerminalNack?.code, "DocumentSealed");

      // 10. PlanReapplyRequest is refused with PolicyRefused on CheckpointRestore seal,
      //     AND offline host reconnecting later retrieves persisted SuccessorIdMap via readSuccessorIdMap()
      await lateReconnectClient.connect(relay.url);
      await assert.rejects(
        () =>
          lateReconnectClient.planRefusedCommandsReapplication([
            encodeHostStep({
              kind: "insertText",
              textIdHex: para1TextId,
              scalarIndex: 0,
              text: "blocked",
            }),
          ]),
        (err: unknown) =>
          isArcaError(err) &&
          err.code === "PolicyRefused" &&
          err.message.includes("checkpoint_restore_blocks_reapply"),
      );
      assert.equal(lateReconnectClient.getSnapshot().status, "connected");

      const fetchedIdMap = await lateReconnectClient.readSuccessorIdMap();
      assert.equal(fetchedIdMap.sealedStateHashHex, v2StateHash);
      assert.equal(fetchedIdMap.successorDocumentIdHex, docId);
      assert.equal(fetchedIdMap.successorScopeIdHex, scope2Id);
      assert.equal(fetchedIdMap.successorIdMap.components.get(section1Id), mappedSection1Id);
      assert.equal(fetchedIdMap.successorIdMap.components.get(imageId), mappedImageId);
      assert.equal(fetchedIdMap.successorIdMap.texts.get(para1TextId), mappedPara1TextId);
      assert.equal(fetchedIdMap.successorIdMap.comments.get(commentId), mappedCommentId);

      // 11. Successor scope2 has exact restored v1 content + intact scope_policy + predecessor lineage
      await successorClient.connect(relay.url);
      const succDoc = await successorClient.readDocument();
      assert.deepEqual(succDoc.rootChildrenIdHex, [mappedSection1Id, mappedImageId]);
      assert.equal(
        succDoc.texts.find((t) => t.textIdHex === mappedPara1TextId)?.visible,
        "Checkpoint v1 paragraph",
      );
      const succImage = succDoc.components.find((c) => c.componentIdHex === mappedImageId)!;
      const succAssetRef = succImage.fields.get("asset_ref")!;
      assert.equal(succAssetRef.kind, "value");
      assert.equal(succAssetRef.isSet, true);
      assert.deepEqual(succAssetRef.value, Cbor.text("asset://v1/hero.png"));
      assert.equal(succDoc.comments.length, 1);
      assert.equal(succDoc.comments[0]!.commentIdHex, mappedCommentId);
      assert.equal(succDoc.comments[0]!.messages.length, 1);
      assert.equal(succDoc.comments[0]!.messages[0]!.body, "v1 review note");
      assert.equal(succDoc.comments[0]!.status, "open");

      const succPolicy = await successorClient.readScopePolicy();
      assert.ok(succPolicy !== null, "scope_policy must remain intact across checkpoint restore");
      assert.equal(succPolicy.effective.scopeRoot?.max, 32);

      const succLineage = await successorClient.queryLineage();
      assert.ok(succLineage.predecessor !== null);
      assert.equal(succLineage.predecessor.predecessorDocumentIdHex, docId);
      assert.equal(succLineage.predecessor.predecessorScopeIdHex, scope1Id);
      assert.equal(succLineage.predecessor.predecessorStateHashHex, v2StateHash);
    } finally {
      writer.dispose();
      watcher.dispose();
      offlineSync.dispose();
      offlineDoc.free();
      embSealSync.dispose();
      embSealDoc.free();
      lateReconnectClient.dispose();
      successorClient.dispose();
      await relay.close();
      rmSync(dataDir, { recursive: true, force: true });
    }
  });
});
