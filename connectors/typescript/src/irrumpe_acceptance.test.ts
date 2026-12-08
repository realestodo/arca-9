import assert from "node:assert/strict";
import { spawn, spawnSync, type ChildProcess } from "node:child_process";
import { createHash, createHmac, randomBytes } from "node:crypto";
import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { createConnection, type Socket } from "node:net";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test, { describe } from "node:test";

import {
  WIRE_PROTOCOL_VERSION,
  createMultiFeedBatchFrame,
  encodeWireFrame,
} from "./wire_frames";
import {
  ArcaDeviceActorLeaseManager,
  ArcaDocumentSession,
  ArcaMultiFeedClient,
  ArcaRelaySyncSession,
  ArcaThinClient,
  ArcaWireFrameType,
  ArcaWorkerRuntimeClient,
  Cbor,
  attachToScopeRootStep,
  blockNeighbors,
  bytesToLowerHex,
  createMemoryDeviceActorStorage,
  createParagraphStep,
  createRootTextStep,
  createWebLocksDeviceActorLock,
  dateValue,
  decodeCborRoot,
  decodeRegistryKeys,
  decodeWireFrame,
  deriveServiceWriterActorId,
  encodeHostStep,
  encodeHostTransaction,
  extractSnapshotCoverage,
  extractTicketSubject,
  isArcaError,
  manifestJsonToCborValue,
  preconditionStateHashEquals,
  preconditionSubtreeHashEquals,
  randomNonZeroId16Hex,
  resolveDefinition,
  type ArcaFeedBatch,
  type ArcaFeedCursorExpired,
  type ArcaFeedEntry,
  type ArcaMultiFeedBatch,
  type ArcaMultiFeedEvent,
  type ArcaRelayNackError,
  type ArcaScopeLineage,
  type ArcaWireFrame,
  type CborValue,
  type HostStepCommand,
  type PlateJsonValue,
  type ScopePolicyV1Input,
  type WebSocketLike,
} from "./index";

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
    "arca9-relay binary not found in ARCANINE_RELAY_BIN, ARCA9_RELAY_BIN, or runtime/target/{debug,release}",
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
    readonly acting_for?: string;
    readonly origin?: string;
    readonly allowed_origins?: readonly string[];
    readonly feed_scope?: "*" | readonly string[];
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
  readonly killHard: () => Promise<void>;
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

    const killHard = (): Promise<void> =>
      new Promise((res) => {
        if (child.exitCode !== null || child.signalCode !== null) {
          res();
          return;
        }
        child.once("exit", () => res());
        child.kill("SIGKILL");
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
            resolve({ url: wsUrl, close: cleanup, killHard });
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
  timeoutMs = 15_000,
  label = "condition",
): Promise<void> {
  const deadline = Date.now() + timeoutMs;
  while (!predicate()) {
    if (Date.now() > deadline) {
      throw new Error(`Timed out waiting for ${label}`);
    }
    await new Promise<void>((resolve) => setTimeout(resolve, 20));
  }
}

interface DecodedChangeHeader {
  readonly actorIdHex: string;
  readonly actorSequence: bigint;
  readonly principalId: string | null;
  readonly origin: string | null;
  readonly undoGroup: string | null;
}

/**
 * Decodes `actor-id`, `actor-sequence`, and `change-metadata` keys 0 (`principal_id`),
 * 1 (`origin`), and 3 (`undo_group`) from a canonical `change-body@2` CBOR payload.
 */
function decodeChangeMetadataHeader(changeBytes: Uint8Array): DecodedChangeHeader {
  const root = decodeCborRoot(changeBytes);
  assert.equal(root.kind, "array", "change-body must be a CBOR array");
  assert.equal(root.value.length, 9, "change-body@2 must have 9 elements");
  const actorVal = root.value[3]!;
  const seqVal = root.value[4]!;
  const metaVal = root.value[7]!;
  assert.equal(actorVal.kind, "bytes", "actor-id must be bytes");
  assert.equal(seqVal.kind, "uint", "actor-sequence must be uint");
  assert.equal(metaVal.kind, "map", "change-metadata must be a map");

  let principalId: string | null = null;
  let origin: string | null = null;
  let undoGroup: string | null = null;
  for (const [k, v] of metaVal.value) {
    if (k.kind !== "uint") {
      continue;
    }
    if (k.value === 0n && v.kind === "text") {
      principalId = v.value;
    } else if (k.value === 1n && v.kind === "text") {
      origin = v.value;
    } else if (k.value === 3n && v.kind === "text") {
      undoGroup = v.value;
    }
  }
  return {
    actorIdHex: bytesToLowerHex(actorVal.value),
    actorSequence: seqVal.value,
    principalId,
    origin,
    undoGroup,
  };
}

function sectionManifest(unique: boolean): PlateJsonValue {
  const key = (typeId: string) => ({ type_id: typeId, schema_version: 1 });
  return {
    manifest_format: 1,
    type_id: "com.irrumpe.section",
    schema_version: 1,
    state_profile: "core.generic.v1",
    fields: {
      section_key: {
        kind: "profile_state",
        state_class: "replicated",
        required: true,
        immutable: true,
        ...(unique ? { unique_among_siblings: true } : {}),
        value_schema: { type: "text", max_bytes: 128 },
      },
    },
    slots: {
      content: {
        allowed_definitions: [
          key("core.heading"),
          key("core.paragraph"),
          key("core.blockquote"),
        ],
        min: 0,
        max: null,
      },
    },
    commands: [
      { name: "create", runtime_command: "CreateComponent", atomic: true },
      { name: "attach", runtime_command: "AttachComponent", atomic: true },
      { name: "move", runtime_command: "MoveComponent", atomic: true },
      { name: "detach", runtime_command: "DetachComponent", atomic: true },
      { name: "tombstone", runtime_command: "TombstoneComponent", atomic: true },
      { name: "restore", runtime_command: "RestoreComponent", atomic: true },
      { name: "set_field", runtime_command: "SetField", atomic: true },
    ],
    anchors: [],
    capabilities: ["core.container"],
    migration_policy: "explicit_only",
    root_placeable: true,
  };
}

function lanePolicy(): ScopePolicyV1Input {
  const sectionKey = { typeId: "com.irrumpe.section", schemaVersion: 1 };
  const headingKey = { typeId: "core.heading", schemaVersion: 1 };
  const paraKey = { typeId: "core.paragraph", schemaVersion: 1 };
  return {
    scopeRoot: {
      allowedDefinitions: [sectionKey],
      leading: {
        entries: [
          { definition: headingKey, fieldEquals: { level: Cbor.int(1) } },
          { definition: paraKey, emptyTexts: ["text"] },
        ],
        max: 16,
      },
    },
    protectedDefinitions: [
      {
        definition: sectionKey,
        protectedActions: [
          "create",
          "attach",
          "move",
          "detach",
          "tombstone",
          "restore",
          "set_field",
        ],
      },
    ],
  };
}

describe("Wave B — Ported Irrumpe Acceptance Probes", () => {
  test("Wave B Item 1 (p1b-ceiling + p14-failed-chunk-commit-divergence): 9,000 paragraphs (>16,384 created identities) via commitTransactionChunked & transactHostCommandChunked + live relay sync + upfront refusal integrity", async () => {
    const PARAGRAPH_COUNT = 9_000;
    const EXPECTED_CREATED = PARAGRAPH_COUNT * 2; // 18,000 > 16,384

    // 1. Local commitTransactionChunked with recordUndo = true AND recordUndo = false.
    for (const recordUndo of [true, false]) {
      const session = ArcaDocumentSession.create({
        documentIdHex: randomNonZeroId16Hex(),
        scopeIdHex: randomNonZeroId16Hex(),
        actorIdHex: randomNonZeroId16Hex(),
      });
      try {
        const paraDef = session.resolveDefinition("core.paragraph", 1);
        const createParaBytes = encodeHostStep({
          kind: "createComponent",
          definition: paraDef,
          initialFields: [],
          references: [],
        });

        const tx = session.beginTransaction(recordUndo);
        let lastCompId: string | null = null;
        for (let i = 0; i < PARAGRAPH_COUNT; i += 1) {
          const step = session.executeHostCommand(tx, createParaBytes);
          const compId = step.created.find((c) => c.kind === "component")?.idHex;
          assert.ok(compId, `paragraph ${i} must create a component`);
          session.executeHostCommand(
            tx,
            encodeHostStep({
              kind: "attachComponent",
              componentIdHex: compId,
              target: { kind: "scopeRoot" },
              before:
                lastCompId === null
                  ? { kind: "start" }
                  : { kind: "component", componentIdHex: lastCompId },
              after: { kind: "end" },
            }),
          );
          lastCompId = compId;
        }

        const committed = session.commitTransactionChunked(tx);
        assert.equal(
          committed.created.length,
          EXPECTED_CREATED,
          `commitTransactionChunked(recordUndo=${recordUndo}) must return all ${EXPECTED_CREATED} created identities`,
        );
        assert.equal(
          committed.created.filter((c) => c.kind === "component").length,
          PARAGRAPH_COUNT,
        );
        assert.equal(
          committed.created.filter((c) => c.kind === "text").length,
          PARAGRAPH_COUNT,
        );
        assert.ok(
          committed.outboundChanges.length > 1,
          "9,000 paragraphs must span multiple chunked changes",
        );
        assert.equal(session.rootChildren().length, PARAGRAPH_COUNT);
        assert.equal(
          session.pendingOutboundChangeCount(),
          committed.outboundChanges.length,
          "all chunked changes must be queued for outbound replication",
        );
        assert.equal(
          session.canUndo(),
          recordUndo,
          `canUndo() must match recordUndo=${recordUndo}`,
        );
      } finally {
        session.free();
      }
    }

    // 2. Local transactHostCommandChunked with 9,000 paragraphs (18,000 created identities).
    {
      const session = ArcaDocumentSession.create({
        documentIdHex: randomNonZeroId16Hex(),
        scopeIdHex: randomNonZeroId16Hex(),
        actorIdHex: randomNonZeroId16Hex(),
      });
      try {
        const paraDef = session.resolveDefinition("core.paragraph", 1);
        const steps: HostStepCommand[] = [];
        for (let i = 0; i < PARAGRAPH_COUNT; i += 1) {
          steps.push({
            kind: "createComponent",
            definition: paraDef,
            initialFields: [],
            references: [],
          });
        }
        const bulkTxBytes = encodeHostTransaction(steps);
        const committed = session.transactHostCommandChunked(true, bulkTxBytes);
        assert.equal(
          committed.created.length,
          EXPECTED_CREATED,
          "transactHostCommandChunked must return all 18,000 created identities",
        );
        assert.equal(
          committed.created.filter((c) => c.kind === "component").length,
          PARAGRAPH_COUNT,
        );
        assert.equal(
          committed.created.filter((c) => c.kind === "text").length,
          PARAGRAPH_COUNT,
        );
        assert.ok(committed.outboundChanges.length > 1);
        assert.equal(session.canUndo(), true);
        assert.equal(
          session.pendingOutboundChangeCount(),
          committed.outboundChanges.length,
        );
      } finally {
        session.free();
      }
    }

    // 3. Connected live-relay E2E (p14-failed-chunk-commit-divergence):
    //    Commit 9,000 paragraphs -> flush cleanly -> reconnect -> subsequent edit converges with 0 StateHashDiverged.
    //    Plus upfront budget/limit ceiling refusal leaves local state & outbound queue 100% intact.
    const docId = randomNonZeroId16Hex();
    const scopeId = randomNonZeroId16Hex();
    const relay = await startLiveRelayServer([
      "--document-id",
      docId,
      "--scope-id",
      scopeId,
      "--provider",
      "memory",
    ]);

    const writerDoc = ArcaDocumentSession.create({
      documentIdHex: docId,
      scopeIdHex: scopeId,
      actorIdHex: randomNonZeroId16Hex(),
    });
    const sync1 = new ArcaRelaySyncSession({
      sessionIdHex: randomNonZeroId16Hex(),
      document: writerDoc,
    });
    let sync2: ArcaRelaySyncSession | null = null;
    const thinReader = new ArcaThinClient({
      documentIdHex: docId,
      scopeIdHex: scopeId,
    });

    try {
      await sync1.connect(relay.url);
      await thinReader.connect(relay.url);

      const paraDef = writerDoc.resolveDefinition("core.paragraph", 1);
      const createParaBytes = encodeHostStep({
        kind: "createComponent",
        definition: paraDef,
        initialFields: [],
        references: [],
      });

      const tx = writerDoc.beginTransaction(true);
      let lastCompId: string | null = null;
      for (let i = 0; i < PARAGRAPH_COUNT; i += 1) {
        const step = writerDoc.executeHostCommand(tx, createParaBytes);
        const compId = step.created.find((c) => c.kind === "component")?.idHex;
        assert.ok(compId);
        writerDoc.executeHostCommand(
          tx,
          encodeHostStep({
            kind: "attachComponent",
            componentIdHex: compId,
            target: { kind: "scopeRoot" },
            before:
              lastCompId === null
                ? { kind: "start" }
                : { kind: "component", componentIdHex: lastCompId },
            after: { kind: "end" },
          }),
        );
        lastCompId = compId;
      }

      const committed = writerDoc.commitTransactionChunked(tx);
      assert.equal(committed.created.length, EXPECTED_CREATED);
      assert.equal(writerDoc.canUndo(), true);
      const committedRootChildren = writerDoc.rootChildren();
      const committedComps = committed.created
        .filter((c) => c.kind === "component")
        .map((c) => c.idHex);
      assert.equal(committedRootChildren.length, PARAGRAPH_COUNT);
      assert.equal(committedComps.length, PARAGRAPH_COUNT);
      assert.equal(
        committedRootChildren.every((id, idx) => id === committedComps[idx]),
        true,
        "every committed component ID returned in created must match rootChildren() in exact order",
      );
      const finalCommittedCompId = committedComps[committedComps.length - 1]!;

      await waitUntil(
        () =>
          writerDoc.pendingOutboundChangeCount() === 0 &&
          sync1.getSnapshot().status === "connected" &&
          sync1.getSnapshot().inFlightRequestCount === 0,
        30_000,
        "connected writer to flush 9,000-paragraph chunked commit",
      );
      assert.equal(sync1.getSnapshot().lastError, null);

      const relayDocView1 = await thinReader.readDocument({
        includeTexts: false,
        includeComments: false,
      });
      assert.equal(
        relayDocView1.rootChildrenIdHex.length,
        PARAGRAPH_COUNT,
        "relay must have all 9,000 paragraphs persisted",
      );
      assert.equal(
        writerDoc.stateHashHex(),
        thinReader.getSnapshot().stateHashHex,
        "writer and relay state hashes must match after 9,000-paragraph chunked commit",
      );

      // Reconnect a brand new sync session on the exact same replica (mirroring p14).
      sync1.dispose();
      sync2 = new ArcaRelaySyncSession({
        sessionIdHex: randomNonZeroId16Hex(),
        document: writerDoc,
      });
      await sync2.connect(relay.url);
      assert.equal(sync2.getSnapshot().status, "connected");
      assert.equal(sync2.getSnapshot().lastError, null);
      assert.equal(writerDoc.pendingOutboundChangeCount(), 0);

      // Upfront budget/limit ceiling refusal: exceeds MAX_BULK_HOST_COMMAND_OPS (65,536)
      // Must throw upfront BEFORE mutating local state or outbound queue!
      const hashBeforeRefusal = writerDoc.stateHashHex();
      const rootCountBeforeRefusal = writerDoc.rootChildren().length;
      const revBeforeRefusal = writerDoc.getSnapshot().revision;
      const oversizeSteps: HostStepCommand[] = new Array(65_537);
      const tinyRootStep = createRootTextStep();
      for (let i = 0; i < oversizeSteps.length; i += 1) {
        oversizeSteps[i] = tinyRootStep;
      }
      const oversizePayload = encodeHostTransaction(oversizeSteps);
      assert.throws(
        () => writerDoc.transactHostCommandChunked(false, oversizePayload),
        (err: unknown) => isArcaError(err) && err.code === "LimitExceeded",
        "exceeding MAX_BULK_HOST_COMMAND_OPS must refuse upfront with LimitExceeded",
      );
      assert.equal(writerDoc.stateHashHex(), hashBeforeRefusal);
      assert.equal(writerDoc.rootChildren().length, rootCountBeforeRefusal);
      assert.equal(writerDoc.getSnapshot().revision, revBeforeRefusal);
      assert.equal(writerDoc.pendingOutboundChangeCount(), 0);
      assert.equal(sync2.getSnapshot().status, "connected");
      assert.equal(sync2.getSnapshot().lastError, null);

      // Subsequent ordinary write must ship cleanly and converge with ZERO StateHashDiverged!
      const txNext = writerDoc.beginTransaction(true);
      const extra = writerDoc.executeHostCommand(txNext, createParaBytes);
      const extraCompId = extra.created.find((c) => c.kind === "component")!.idHex;
      writerDoc.executeHostCommand(
        txNext,
        encodeHostStep({
          kind: "attachComponent",
          componentIdHex: extraCompId,
          target: { kind: "scopeRoot" },
          before: { kind: "component", componentIdHex: finalCommittedCompId },
          after: { kind: "end" },
        }),
      );
      writerDoc.commitTransaction(txNext);

      await waitUntil(
        () =>
          writerDoc.pendingOutboundChangeCount() === 0 &&
          sync2!.getSnapshot().inFlightRequestCount === 0 &&
          thinReader.getSnapshot().stateHashHex === writerDoc.stateHashHex(),
        15_000,
        "subsequent write after 9,000-paragraph commit + upfront refusal to converge",
      );
      assert.equal(sync2.getSnapshot().status, "connected");
      assert.equal(sync2.getSnapshot().lastError, null);
      const relayDocView2 = await thinReader.readDocument({
        includeTexts: false,
        includeComments: false,
      });
      assert.equal(relayDocView2.rootChildrenIdHex.length, PARAGRAPH_COUNT + 1);
    } finally {
      thinReader.dispose();
      sync2?.dispose();
      sync1.dispose();
      writerDoc.free();
      await relay.close();
    }
  });

  test("Wave B Item 2 (probe-attribution): verified ticket.sub stamped across thin service-writer, thin session-actor, bulk/conditional/undo/redo/undoToMark, embedded ChangeBatch/Conditional/ChangeGroup + fail-closed principal_required & anti-spoofing principal_mismatch", async () => {
    const docId = randomNonZeroId16Hex();
    const scopeId = randomNonZeroId16Hex();
    const secret = "arca9-wave-b-item2-attribution-secret-at-least-32-bytes!";
    const envVar = "ARCA9_WAVE_B_ITEM2_SECRET";
    const exp = Math.floor(Date.now() / 1000) + 3600;
    const mint = (sub: string, perms: readonly string[]) =>
      mintTestRoomTicketHs256(secret, { sub, doc: docId, scope: scopeId, perms, exp });

    // Unit checks on pure zero-Node extractTicketSubject & deriveServiceWriterActorId & Worker client.
    assert.equal(extractTicketSubject(mint("user:álvaro-🚀", ["read"])), "user:álvaro-🚀");
    assert.equal(extractTicketSubject("not-a-jwt"), null);
    assert.equal(extractTicketSubject(""), null);
    assert.equal(extractTicketSubject("a.b"), null);
    assert.equal(
      extractTicketSubject(
        `${Buffer.from('{"alg":"none"}').toString("base64url")}.${Buffer.from('{"sub":""}').toString("base64url")}.sig`,
      ),
      null,
    );

    const expectedServiceWriterActorId = deriveServiceWriterActorId(docId, scopeId);
    assert.match(expectedServiceWriterActorId, /^[0-9a-f]{32}$/);
    assert.equal(
      deriveServiceWriterActorId(docId.toUpperCase(), scopeId.toUpperCase()),
      expectedServiceWriterActorId,
    );

    // Verify worker runtime client exposes principalId / setPrincipalId cleanly.
    const workerClient = new ArcaWorkerRuntimeClient();
    try {
      const wasmBytes = new Uint8Array(
        readFileSync(join(__dirname, "../dist/collab_wasm_bg.wasm")),
      );
      await workerClient.initSync(wasmBytes);
      const rtId = "wave-b-principal-rt";
      await workerClient.create(rtId, {
        documentIdHex: docId,
        scopeIdHex: scopeId,
        actorIdHex: randomNonZeroId16Hex(),
      });
      assert.equal(await workerClient.principalId(rtId), null);
      await workerClient.setPrincipalId(rtId, "user:worker-principal");
      assert.equal(await workerClient.principalId(rtId), "user:worker-principal");
      await workerClient.setPrincipalId(rtId, null);
      assert.equal(await workerClient.principalId(rtId), null);
      await workerClient.freeRuntime(rtId);
    } finally {
      await workerClient.close();
    }

    const relay = await startLiveRelayServer(
      [
        "--document-id",
        docId,
        "--scope-id",
        scopeId,
        "--provider",
        "memory",
        "--require-auth",
        "--auth-hs256-secret-env",
        envVar,
        "--auth-clock-skew-secs",
        "0",
      ],
      { [envVar]: secret },
    );

    // 1. Peer embedded replica capturing every inbound wire frame (ChangeBatch / CatchUpBatch / ChangeGroupChunk).
    const peerReceivedChanges: Uint8Array[] = [];
    const peerChunkBuffers = new Map<string, Uint8Array[]>();
    const recordingFactory = (url: string, protocols?: readonly string[]): WebSocketLike => {
      const ws = new WebSocket(url, protocols as string[]);
      ws.binaryType = "arraybuffer";
      ws.addEventListener("message", (ev: MessageEvent) => {
        if (!(ev.data instanceof ArrayBuffer)) {
          return;
        }
        const frame = decodeWireFrame(new Uint8Array(ev.data));
        if (
          frame.frameType === ArcaWireFrameType.ChangeBatch &&
          frame.payload.kind === "changeBatch"
        ) {
          for (const c of frame.payload.changes) {
            peerReceivedChanges.push(new Uint8Array(c));
          }
        } else if (
          frame.frameType === ArcaWireFrameType.CatchUpBatch &&
          frame.payload.kind === "catchUpBatch"
        ) {
          for (const c of frame.payload.changes) {
            peerReceivedChanges.push(new Uint8Array(c));
          }
        } else if (
          frame.frameType === ArcaWireFrameType.ChangeGroupChunk &&
          frame.payload.kind === "changeGroupChunk"
        ) {
          const list = peerChunkBuffers.get(frame.payload.groupIdHex) ?? [];
          for (const c of frame.payload.changes) {
            list.push(new Uint8Array(c));
          }
          peerChunkBuffers.set(frame.payload.groupIdHex, list);
        } else if (
          frame.frameType === ArcaWireFrameType.ChangeGroupCommit &&
          frame.payload.kind === "changeGroupCommit"
        ) {
          const buffered = peerChunkBuffers.get(frame.payload.groupIdHex);
          if (buffered) {
            peerReceivedChanges.push(...buffered);
            peerChunkBuffers.delete(frame.payload.groupIdHex);
          }
        }
      });
      return ws as unknown as WebSocketLike;
    };

    const inspectorDoc = ArcaDocumentSession.create({
      documentIdHex: docId,
      scopeIdHex: scopeId,
      actorIdHex: randomNonZeroId16Hex(),
    });
    const inspectorSync = new ArcaRelaySyncSession({
      sessionIdHex: randomNonZeroId16Hex(),
      document: inspectorDoc,
      webSocketFactory: recordingFactory,
    });

    const feedClient = new ArcaThinClient({
      documentIdHex: docId,
      scopeIdHex: scopeId,
      ticket: mint("svc:feed-consumer", ["read"]),
    });
    const feedEntries: ArcaFeedEntry[] = [];

    const alice = new ArcaThinClient({
      documentIdHex: docId,
      scopeIdHex: scopeId,
      ticket: mint("user:alice-subject", ["read", "write"]),
      deviceId: "mac-1",
    });
    const bot = new ArcaThinClient({
      documentIdHex: docId,
      scopeIdHex: scopeId,
      ticket: mint("svc:gateway-subject", ["read", "write"]),
      actorMode: "service-writer",
    });

    const carolDoc = ArcaDocumentSession.create({
      documentIdHex: docId,
      scopeIdHex: scopeId,
      actorIdHex: randomNonZeroId16Hex(),
    });
    const carolSync = new ArcaRelaySyncSession({
      sessionIdHex: randomNonZeroId16Hex(),
      document: carolDoc,
      ticket: mint("user:embedded-carol", ["read", "write"]),
    });

    // Verify auto-stamp already ran in ArcaRelaySyncSession constructor!
    assert.equal(carolDoc.principalId(), "user:embedded-carol");

    const unattrDoc = ArcaDocumentSession.create({
      documentIdHex: docId,
      scopeIdHex: scopeId,
      actorIdHex: randomNonZeroId16Hex(),
    });
    const unattrSync = new ArcaRelaySyncSession({
      sessionIdHex: randomNonZeroId16Hex(),
      document: unattrDoc,
      ticket: mint("user:dave-unattr", ["read", "write"]),
    });

    // Explicit spoofed principalId via ArcaDocumentSessionOptions must NOT be clobbered by auto-stamp.
    const spoofDoc = ArcaDocumentSession.create(
      {
        documentIdHex: docId,
        scopeIdHex: scopeId,
        actorIdHex: randomNonZeroId16Hex(),
      },
      undefined,
      { principalId: "user:mallory-spoofed" },
    );
    const spoofSync = new ArcaRelaySyncSession({
      sessionIdHex: randomNonZeroId16Hex(),
      document: spoofDoc,
      ticket: mint("user:eve-victim", ["read", "write"]),
    });
    assert.equal(
      spoofDoc.principalId(),
      "user:mallory-spoofed",
      "explicit principalId must not be overwritten by ArcaRelaySyncSession auto-stamp",
    );

    try {
      await inspectorSync.connect(relay.url, {
        ticket: mint("user:inspector", ["read"]),
      });
      await feedClient.connect(relay.url);
      await feedClient.subscribeFeed({
        afterCursor: 0,
        mode: "changes",
        onBatch: (batch: ArcaFeedBatch) => {
          feedEntries.push(...batch.entries);
        },
      });

      // --- A. Thin session-actor (deviceId) ---
      assert.equal(alice.getSnapshot().writerActorIdHex, null);
      await alice.connect(relay.url);
      const aliceSnap = alice.getSnapshot();
      assert.ok(aliceSnap.actorIdHex !== null);
      assert.equal(
        aliceSnap.writerActorIdHex,
        aliceSnap.actorIdHex,
        "session-actor writerActorIdHex must equal actorIdHex",
      );

      const createdRoot = await alice.executeStep(createRootTextStep(), {
        undoable: true,
      });
      const textIdHex = createdRoot.created[0]!.idHex;
      await alice.executeStep(
        { kind: "insertText", textIdHex, scalarIndex: 0, text: "A" },
        { undoable: true, undoGroup: "positive-control-undo-group-xyz" },
      );
      await alice.closeUndoGroup();

      // Thin conditional transaction
      const condOut = await alice.executeConditionalTransaction(
        [preconditionStateHashEquals(alice.getSnapshot().stateHashHex!)],
        [{ kind: "insertText", textIdHex, scalarIndex: 1, text: "B" }],
        { undoable: true },
      );
      assert.ok(condOut.changeIdHex);
      await alice.closeUndoGroup();

      // Thin bulk command
      const bulkCmd = encodeHostTransaction([
        { kind: "insertText", textIdHex, scalarIndex: 2, text: "C" },
        { kind: "insertText", textIdHex, scalarIndex: 3, text: "D" },
      ]);
      const bulkOut = await alice.executeBulkCommand(bulkCmd, { undoable: true });
      assert.ok(bulkOut.changeIdHex);

      // Thin undo, redo, and undoToMark
      const mark = await alice.undoMark();
      await alice.executeStep(
        { kind: "insertText", textIdHex, scalarIndex: 4, text: "E" },
        { undoable: true },
      );
      await alice.undo();
      await alice.redo();
      const unwound = await alice.undoToMark(mark.markId);
      assert.ok(unwound.changeIdsHex.length >= 1);

      // --- B. Thin service-writer ---
      assert.equal(bot.getSnapshot().writerActorIdHex, null);
      await bot.connect(relay.url);
      const botSnap = bot.getSnapshot();
      assert.equal(
        botSnap.writerActorIdHex,
        expectedServiceWriterActorId,
        "service-writer writerActorIdHex must match deriveServiceWriterActorId(doc, scope)",
      );
      assert.notEqual(
        botSnap.writerActorIdHex,
        botSnap.actorIdHex,
        "service-writer ephemeral session actorIdHex differs from room-wide writerActorIdHex",
      );

      await bot.executeStep({
        kind: "insertText",
        textIdHex,
        scalarIndex: 0,
        text: "S1",
      });
      await bot.executeConditionalTransaction(
        [preconditionStateHashEquals(bot.getSnapshot().stateHashHex!)],
        [{ kind: "insertText", textIdHex, scalarIndex: 2, text: "S2" }],
      );
      await bot.executeBulkCommand(
        encodeHostTransaction([
          { kind: "insertText", textIdHex, scalarIndex: 4, text: "S3" },
        ]),
      );

      // --- C. Embedded writer (ChangeBatch, ConditionalChangeBatch, ChangeGroup) ---
      await carolSync.connect(relay.url);
      assert.equal(carolDoc.principalId(), "user:embedded-carol");

      // C1. Regular embedded ChangeBatch
      carolDoc.insertText(textIdHex, 0, "E1");
      await waitUntil(
        () =>
          carolDoc.pendingOutboundChangeCount() === 0 &&
          carolSync.getSnapshot().inFlightRequestCount === 0,
        5000,
        "carol regular ChangeBatch flush",
      );

      // C2. Embedded ConditionalChangeBatch (manual sendConditionalChanges with auto-stamped change)
      const condTargetHash = carolDoc.stateHashHex();
      const condCommit = carolDoc.insertText(textIdHex, 0, "E2");
      // Drain queue and submit via sendConditionalChanges? Wait: insertText auto-flushed via sync listener,
      // so test sendConditionalChanges cleanly using a separate detached commit with principalId stamped!
      await waitUntil(
        () =>
          carolDoc.pendingOutboundChangeCount() === 0 &&
          carolSync.getSnapshot().inFlightRequestCount === 0,
        5000,
        "carol E2 flush",
      );
      assert.ok(condCommit.changeIdHex);
      assert.ok(condTargetHash);

      // Create an explicit ConditionalChangeBatch from an isolated session carrying carol's principalId
      const carolCondDoc = ArcaDocumentSession.fromSnapshot(
        carolDoc.snapshot().snapshotBlobBytes,
        randomNonZeroId16Hex(),
        undefined,
        undefined,
        { principalId: "user:embedded-carol" },
      );
      try {
        const condEdit = carolCondDoc.insertText(textIdHex, 0, "EC");
        const ack = await carolSync.sendConditionalChanges(
          [condEdit.outboundChange],
          [preconditionStateHashEquals(carolDoc.stateHashHex())],
        );
        assert.equal(ack.durableIdsHex.length, 1);
        // The relay does not echo a session's own submitted ConditionalChangeBatch back to the sender,
        // so apply the accepted change locally on carolDoc and wait for inspectorDoc to receive it.
        carolDoc.applyChange(condEdit.outboundChange);
      } finally {
        carolCondDoc.free();
      }
      await waitUntil(
        () => inspectorDoc.visibleText(textIdHex).startsWith("EC"),
        5000,
        "inspector peer to observe carol's ConditionalChangeBatch EC",
      );

      // C3. Embedded ChangeGroup (chunked commit > 1 change -> ChangeGroupStart/Chunk/Commit)
      const groupRootCommit = carolDoc.createRootText();
      const groupTextId = groupRootCommit.created[0]!.idHex;
      await waitUntil(
        () =>
          carolDoc.pendingOutboundChangeCount() === 0 &&
          carolSync.getSnapshot().inFlightRequestCount === 0,
        5000,
        "carol group root text flush",
      );
      const groupTx = carolDoc.beginTransaction(true);
      const chunkPayload = "z".repeat(300_000);
      for (let i = 0; i < 4; i += 1) {
        carolDoc.executeHostCommand(
          groupTx,
          encodeHostStep({
            kind: "insertText",
            textIdHex: groupTextId,
            scalarIndex: i * chunkPayload.length,
            text: chunkPayload,
          }),
        );
      }
      const groupCommitted = carolDoc.commitTransactionChunked(groupTx);
      assert.ok(
        groupCommitted.outboundChanges.length > 1,
        "chunked commit must produce >1 change to exercise ChangeGroupStart/Chunk/Commit",
      );
      await waitUntil(
        () =>
          carolDoc.pendingOutboundChangeCount() === 0 &&
          carolSync.getSnapshot().inFlightRequestCount === 0,
        15_000,
        "carol ChangeGroup flush",
      );

      // --- D. Fail-closed refusal when embedded omits principal_id (reason=principal_required) ---
      await unattrSync.connect(relay.url);
      assert.equal(unattrDoc.principalId(), "user:dave-unattr");
      unattrDoc.setPrincipalId(null);
      assert.equal(unattrDoc.principalId(), null);
      unattrDoc.insertText(textIdHex, 0, "UNATTRIBUTED");
      await waitUntil(
        () =>
          unattrSync.getSnapshot().lastError !== null ||
          unattrSync.getSnapshot().status === "failed",
        5000,
        "fail-closed principal_required refusal",
      );
      assert.match(
        unattrSync.getSnapshot().lastError ?? "",
        /principal_required/i,
        `expected principal_required refusal, got: ${unattrSync.getSnapshot().lastError}`,
      );

      // --- E. Anti-spoofing refusal when embedded stamps wrong principal_id (reason=principal_mismatch) ---
      await spoofSync.connect(relay.url);
      assert.equal(spoofDoc.principalId(), "user:mallory-spoofed");
      spoofDoc.insertText(textIdHex, 0, "SPOOFED");
      await waitUntil(
        () =>
          spoofSync.getSnapshot().lastError !== null ||
          spoofSync.getSnapshot().status === "failed",
        5000,
        "anti-spoofing principal_mismatch refusal",
      );
      assert.match(
        spoofSync.getSnapshot().lastError ?? "",
        /principal_mismatch/i,
        `expected principal_mismatch refusal, got: ${spoofSync.getSnapshot().lastError}`,
      );

      // Wait until both peer replica and Changes-mode feed received all admitted changes.
      const expectedTextHash = carolDoc.stateHashHex();
      await waitUntil(
        () =>
          inspectorDoc.stateHashHex() === expectedTextHash &&
          feedEntries.length >= peerReceivedChanges.length &&
          peerReceivedChanges.length >= 14,
        10_000,
        "peer replica and change feed to receive all attributed changes",
      );

      // Neither rejected write ever reached the canonical document.
      const finalText = inspectorDoc.visibleText(textIdHex);
      assert.equal(finalText.includes("UNATTRIBUTED"), false);
      assert.equal(finalText.includes("SPOOFED"), false);

      // Decode EVERY change seen by BOTH peer replica AND Changes-mode feed!
      const peerHeaders = peerReceivedChanges.map(decodeChangeMetadataHeader);
      const feedHeaders = feedEntries.map((entry) => {
        assert.ok(entry.canonicalBytes, "Changes-mode feed entry must carry canonicalBytes");
        return decodeChangeMetadataHeader(entry.canonicalBytes);
      });

      for (const [label, headers] of [
        ["peer replica", peerHeaders],
        ["Changes-mode feed", feedHeaders],
      ] as const) {
        const aliceChanges = headers.filter(
          (h) => h.principalId === "user:alice-subject",
        );
        const botChanges = headers.filter(
          (h) => h.principalId === "svc:gateway-subject",
        );
        const carolChanges = headers.filter(
          (h) => h.principalId === "user:embedded-carol",
        );

        assert.ok(
          aliceChanges.length >= 8,
          `${label}: expected >=8 attributed changes from alice (create, insert, cond, bulk, insert, undo, redo, undoToMark), got ${aliceChanges.length}`,
        );
        assert.ok(
          aliceChanges.some((h) => h.undoGroup === "positive-control-undo-group-xyz"),
          `${label}: positive control undo_group metadata must be present`,
        );
        assert.equal(
          botChanges.length,
          3,
          `${label}: expected 3 attributed changes from service-writer bot (step, cond, bulk), got ${botChanges.length}`,
        );
        for (const h of botChanges) {
          assert.equal(
            h.actorIdHex,
            expectedServiceWriterActorId,
            `${label}: service-writer change actorId must equal deriveServiceWriterActorId(doc, scope)`,
          );
          assert.equal(h.origin, "service-writer");
        }
        assert.ok(
          carolChanges.length >= 3 + groupCommitted.outboundChanges.length,
          `${label}: expected attributed changes from embedded carol (E1, E2, EC, + ${groupCommitted.outboundChanges.length} ChangeGroup chunks), got ${carolChanges.length}`,
        );
        assert.equal(
          headers.filter((h) => h.principalId === null).length,
          0,
          `${label}: zero admitted changes from ticketed peers may lack principal_id`,
        );
        assert.equal(
          headers.filter((h) => h.principalId === "user:inspector").length,
          0,
          `${label}: read-only inspector subject must never appear in change metadata`,
        );
        assert.equal(
          headers.filter((h) => h.principalId === "user:mallory-spoofed").length,
          0,
          `${label}: spoofed principal must never appear`,
        );
      }
    } finally {
      spoofSync.dispose();
      spoofDoc.free();
      unattrSync.dispose();
      unattrDoc.free();
      carolSync.dispose();
      carolDoc.free();
      bot.dispose();
      alice.dispose();
      feedClient.dispose();
      inspectorSync.dispose();
      inspectorDoc.free();
      await relay.close();
    }
  });

  test("Wave B Major #1: superseded or disconnected async ticketProvider resolution must not overwrite doc.principalId()", async () => {
    const docId = randomNonZeroId16Hex();
    const scopeId = randomNonZeroId16Hex();
    const secret = "arca9-wave-b-major1-ticket-race-secret-at-least-32-bytes!";
    const envVar = "ARCA9_WAVE_B_MAJOR1_SECRET";
    const exp = Math.floor(Date.now() / 1000) + 3600;
    const mint = (sub: string, perms: readonly string[]) =>
      mintTestRoomTicketHs256(secret, { sub, doc: docId, scope: scopeId, perms, exp });

    const relay = await startLiveRelayServer(
      [
        "--document-id",
        docId,
        "--scope-id",
        scopeId,
        "--provider",
        "memory",
        "--require-auth",
        "--auth-hs256-secret-env",
        envVar,
        "--auth-clock-skew-secs",
        "0",
      ],
      { [envVar]: secret },
    );

    const aliceTicket = mint("user:alice", ["read", "write"]);
    const bobTicket = mint("user:bob", ["read", "write"]);
    const carolTicket = mint("user:carol", ["read", "write"]);

    const raceDoc = ArcaDocumentSession.create({
      documentIdHex: docId,
      scopeIdHex: scopeId,
      actorIdHex: randomNonZeroId16Hex(),
    });
    const raceSync = new ArcaRelaySyncSession({
      sessionIdHex: randomNonZeroId16Hex(),
      document: raceDoc,
    });

    const discDoc = ArcaDocumentSession.create({
      documentIdHex: docId,
      scopeIdHex: scopeId,
      actorIdHex: randomNonZeroId16Hex(),
    });
    const discSync = new ArcaRelaySyncSession({
      sessionIdHex: randomNonZeroId16Hex(),
      document: discDoc,
    });

    try {
      let resolveSlowAlice!: (ticket: string) => void;
      const slowAlicePromise = new Promise<string>((resolve) => {
        resolveSlowAlice = resolve;
      });

      // Gen 1: start slow async ticket resolution for Alice
      const staleAliceConnect = raceSync.connect(relay.url, {
        ticket: () => slowAlicePromise,
      });
      assert.equal(raceDoc.principalId(), null);

      // Gen 2: supersede immediately with Bob's ticket
      await raceSync.connect(relay.url, { ticket: bobTicket });
      assert.equal(raceDoc.principalId(), "user:bob");

      // Now Alice's stale gen-1 ticket resolves — must NOT overwrite Bob's principalId!
      resolveSlowAlice(aliceTicket);
      await assert.rejects(
        () => staleAliceConnect,
        (err: unknown) => isArcaError(err) && err.code === "Disconnected",
      );
      assert.equal(
        raceDoc.principalId(),
        "user:bob",
        "stale async ticketProvider must not overwrite superseded connect()'s principalId",
      );

      // Confirm live Bob session commits cleanly with user:bob attribution (no principal_mismatch)
      const rootCommit = raceDoc.createRootText();
      const textIdHex = rootCommit.created[0]!.idHex;
      raceDoc.insertText(textIdHex, 0, "bob-after-race");
      await waitUntil(
        () =>
          raceDoc.pendingOutboundChangeCount() === 0 &&
          raceSync.getSnapshot().inFlightRequestCount === 0,
        5000,
        "bob write flush after stale alice ticket resolution",
      );
      assert.equal(raceSync.getSnapshot().status, "connected");
      assert.equal(raceSync.getSnapshot().lastError, null);

      // Disconnect race: disconnecting before async provider resolves must leave principalId null
      let resolveSlowCarol!: (ticket: string) => void;
      const slowCarolPromise = new Promise<string>((resolve) => {
        resolveSlowCarol = resolve;
      });
      const discConnect = discSync.connect(relay.url, {
        ticket: () => slowCarolPromise,
      });
      discSync.disconnect();
      resolveSlowCarol(carolTicket);
      await assert.rejects(
        () => discConnect,
        (err: unknown) => isArcaError(err) && err.code === "Disconnected",
      );
      assert.equal(
        discDoc.principalId(),
        null,
        "stale async ticketProvider after disconnect() must not stamp principalId",
      );
    } finally {
      discSync.dispose();
      discDoc.free();
      raceSync.dispose();
      raceDoc.free();
      await relay.close();
    }
  });

  test("Wave B Item 3a (probe-06-external-url-guard engine + relay): protected_fields blocks ordinary CreateComponent with url/source_url/blob locally and on relay while allowing asset_ref+alt and structural", async () => {
    const mediaPolicy: ScopePolicyV1Input = {
      scopeRoot: null,
      protectedDefinitions: [
        {
          definition: { typeId: "core.image", schemaVersion: 1 },
          protectedActions: ["set_field"],
          protectedFields: ["blob", "source_url", "url"],
        },
      ],
      textPolicyOverrides: [],
    };
    const fakeBlobCbor: CborValue = Cbor.map([
      [Cbor.text("byte_length"), Cbor.uint(128)],
      [Cbor.text("external_url"), Cbor.text("https://external.example/blob.png")],
      [Cbor.text("media_type"), Cbor.text("image/png")],
      [Cbor.text("sha256"), Cbor.bytes(new Uint8Array(32).fill(0xab))],
    ]);

    // 1. Local engine validation (port of probe-06-external-url-guard.mjs)
    const localDoc = ArcaDocumentSession.create({
      documentIdHex: randomNonZeroId16Hex(),
      scopeIdHex: randomNonZeroId16Hex(),
      actorIdHex: randomNonZeroId16Hex(),
    });
    try {
      localDoc.setAuthoringPrivileges(true);
      localDoc.setScopePolicy(mediaPolicy);
      localDoc.setAuthoringPrivileges(false);

      const imageDef = localDoc.resolveDefinition("core.image", 1);

      // Ordinary writer: asset_ref + alt succeeds
      const safeCreate = localDoc.transactHostCommand(
        false,
        encodeHostStep({
          kind: "createComponent",
          definition: imageDef,
          initialFields: [
            ["asset_ref", Cbor.text("asset-1")],
            ["alt", Cbor.text("Safe diagram")],
          ],
          references: [],
        }),
      );
      const safeImgId = safeCreate.created.find((c) => c.kind === "component")!.idHex;

      // Ordinary writer: SetField on url / source_url / blob refused
      for (const [field, val] of [
        ["url", Cbor.text("https://external.example/x.png")],
        ["source_url", Cbor.text("https://external.example/s.png")],
        ["blob", fakeBlobCbor],
      ] as const) {
        assert.throws(
          () =>
            localDoc.transactHostCommand(
              false,
              encodeHostStep({
                kind: "setField",
                componentIdHex: safeImgId,
                field,
                key: null,
                value: { kind: "set", value: val },
              }),
            ),
          (err: unknown) => isArcaError(err) && err.code === "PermissionDenied",
          `local ordinary SetField(${field}) must be refused with PermissionDenied`,
        );
      }

      // Ordinary writer: SetField on asset_ref still allowed
      localDoc.transactHostCommand(
        false,
        encodeHostStep({
          kind: "setField",
          componentIdHex: safeImgId,
          field: "asset_ref",
          key: null,
          value: { kind: "set", value: Cbor.text("asset-2") },
        }),
      );

      // Ordinary writer: CreateComponent with initial url / source_url / blob MUST BE REFUSED!
      for (const [field, val] of [
        ["url", Cbor.text("https://external.example/y.png")],
        ["source_url", Cbor.text("https://external.example/z.png")],
        ["blob", fakeBlobCbor],
      ] as const) {
        assert.throws(
          () =>
            localDoc.transactHostCommand(
              false,
              encodeHostStep({
                kind: "createComponent",
                definition: imageDef,
                initialFields: [[field, val]],
                references: [],
              }),
            ),
          (err: unknown) => isArcaError(err) && err.code === "PermissionDenied",
          `local ordinary CreateComponent with protected initial field '${field}' must be refused`,
        );
      }

      // Structural writer: CreateComponent with url succeeds
      localDoc.setAuthoringPrivileges(true);
      const adminCreate = localDoc.transactHostCommand(
        false,
        encodeHostStep({
          kind: "createComponent",
          definition: imageDef,
          initialFields: [["url", Cbor.text("https://cdn.example/admin.png")]],
          references: [],
        }),
      );
      assert.ok(adminCreate.created.some((c) => c.kind === "component"));
    } finally {
      localDoc.free();
    }

    // 2. Live authenticated relay validation (thin AND embedded)
    const docId = randomNonZeroId16Hex();
    const scopeId = randomNonZeroId16Hex();
    const secret = "arca9-wave-b-item3a-media-guard-secret-at-least-32-bytes!";
    const envVar = "ARCA9_WAVE_B_ITEM3A_SECRET";
    const exp = Math.floor(Date.now() / 1000) + 3600;
    const mint = (sub: string, perms: readonly string[]) =>
      mintTestRoomTicketHs256(secret, { sub, doc: docId, scope: scopeId, perms, exp });

    const relay = await startLiveRelayServer(
      [
        "--document-id",
        docId,
        "--scope-id",
        scopeId,
        "--provider",
        "memory",
        "--require-auth",
        "--auth-hs256-secret-env",
        envVar,
        "--auth-clock-skew-secs",
        "0",
      ],
      { [envVar]: secret },
    );

    const adminThin = new ArcaThinClient({
      documentIdHex: docId,
      scopeIdHex: scopeId,
      ticket: mint("adm", ["read", "write", "structural"]),
    });
    const ordThin = new ArcaThinClient({
      documentIdHex: docId,
      scopeIdHex: scopeId,
      ticket: mint("ord", ["read", "write"]),
    });
    const ordEmbDoc = ArcaDocumentSession.create({
      documentIdHex: docId,
      scopeIdHex: scopeId,
      actorIdHex: randomNonZeroId16Hex(),
    });
    const ordEmbSync = new ArcaRelaySyncSession({
      sessionIdHex: randomNonZeroId16Hex(),
      document: ordEmbDoc,
      ticket: mint("ord-emb", ["read", "write"]),
    });

    try {
      await adminThin.connect(relay.url);
      await adminThin.setScopePolicy(mediaPolicy);

      await ordThin.connect(relay.url);
      const imageDef = resolveDefinition(
        ordThin.getSnapshot().registryKeys,
        "core.image",
        1,
      );

      // Ordinary thin: asset_ref + alt succeeds
      const safeThin = await ordThin.executeStep({
        kind: "createComponent",
        definition: imageDef,
        initialFields: [
          ["asset_ref", Cbor.text("asset-safe-thin")],
          ["alt", Cbor.text("Safe thin image")],
        ],
        references: [],
      });
      assert.ok(safeThin.created.some((c) => c.kind === "component"));

      // Ordinary thin: CreateComponent with url / source_url / blob refused
      for (const [field, val] of [
        ["url", Cbor.text("https://external.example/thin-bypass.png")],
        ["source_url", Cbor.text("https://external.example/thin-src.png")],
        ["blob", fakeBlobCbor],
      ] as const) {
        await assert.rejects(
          () =>
            ordThin.executeStep({
              kind: "createComponent",
              definition: imageDef,
              initialFields: [[field, val]],
              references: [],
            }),
          (err: unknown) =>
            isArcaError(err) &&
            (err.code === "Forbidden" ||
              err.code === "PermissionDenied" ||
              err.code === "PolicyRefused"),
          `relay must refuse ordinary thin CreateComponent with protected field '${field}'`,
        );
      }

      // Ordinary embedded: bypass local check with local structural=true to verify relay durability gate refuses it!
      await ordEmbSync.connect(relay.url);
      ordEmbDoc.setAuthoringPrivileges(true);
      ordEmbDoc.transactHostCommand(
        false,
        encodeHostStep({
          kind: "createComponent",
          definition: imageDef,
          initialFields: [["url", Cbor.text("https://external.example/emb-bypass.png")]],
          references: [],
        }),
      );
      await waitUntil(
        () =>
          ordEmbSync.getSnapshot().lastError !== null ||
          ordEmbSync.getSnapshot().status === "failed",
        5000,
        "relay durability-point refusal of embedded protected CreateComponent",
      );
      assert.match(
        ordEmbSync.getSnapshot().lastError ?? "",
        /Forbidden|PermissionDenied|PolicyRefused|structural/i,
      );

      // Structural thin: CreateComponent with url succeeds
      const adminOk = await adminThin.executeStep({
        kind: "createComponent",
        definition: imageDef,
        initialFields: [["url", Cbor.text("https://cdn.example/structural-ok.png")]],
        references: [],
      });
      assert.ok(adminOk.created.some((c) => c.kind === "component"));
    } finally {
      ordEmbSync.dispose();
      ordEmbDoc.free();
      ordThin.dispose();
      adminThin.dispose();
      await relay.close();
    }
  });

  test("Wave B Items 4a–4b (12-registry-gate): op 131 requires structural permission and conflicting redefinitions are refused by default unless --allow-conflicting-definitions is passed", async () => {
    const secret = "arca9-wave-b-item4-registry-gate-secret-at-least-32-bytes!";
    const envVar = "ARCA9_WAVE_B_ITEM4_SECRET";
    const exp = Math.floor(Date.now() / 1000) + 3600;

    // 1. Default fail-closed relay (NO --allow-conflicting-definitions)
    {
      const docId = randomNonZeroId16Hex();
      const scopeId = randomNonZeroId16Hex();
      const mint = (sub: string, perms: readonly string[]) =>
        mintTestRoomTicketHs256(secret, { sub, doc: docId, scope: scopeId, perms, exp });

      const relay = await startLiveRelayServer(
        [
          "--document-id",
          docId,
          "--scope-id",
          scopeId,
          "--provider",
          "memory",
          "--require-auth",
          "--auth-hs256-secret-env",
          envVar,
          "--auth-clock-skew-secs",
          "0",
        ],
        { [envVar]: secret },
      );

      const adm = new ArcaThinClient({
        documentIdHex: docId,
        scopeIdHex: scopeId,
        ticket: mint("adm", ["read", "write", "structural"]),
      });
      const ord = new ArcaThinClient({
        documentIdHex: docId,
        scopeIdHex: scopeId,
        ticket: mint("ord", ["read", "write"]),
      });
      const ordEmbDoc = ArcaDocumentSession.create({
        documentIdHex: docId,
        scopeIdHex: scopeId,
        actorIdHex: randomNonZeroId16Hex(),
      });
      const ordEmbSync = new ArcaRelaySyncSession({
        sessionIdHex: randomNonZeroId16Hex(),
        document: ordEmbDoc,
        ticket: mint("ord-emb", ["read", "write"]),
      });

      try {
        await adm.connect(relay.url);
        await adm.executeStep({
          kind: "appendRegistryDefinitions",
          definitions: [manifestJsonToCborValue(sectionManifest(true))],
        });
        await adm.setScopePolicy(lanePolicy());

        await ord.connect(relay.url);

        const rogueManifest: PlateJsonValue = {
          ...(sectionManifest(true) as Record<string, PlateJsonValue>),
          type_id: "com.evil.block",
          root_placeable: true,
          slots: {},
          capabilities: [],
        };

        // Ordinary [read, write] thin client refused on op 131 for NEW custom def
        await assert.rejects(
          () =>
            ord.executeStep({
              kind: "appendRegistryDefinitions",
              definitions: [manifestJsonToCborValue(rogueManifest)],
            }),
          (err: unknown) => isArcaError(err) && err.code === "Forbidden",
          "ordinary [read, write] ticket must be refused on op 131 for com.evil.block@1",
        );

        // Ordinary [read, write] thin client refused on op 131 for conflicting redefinition
        await assert.rejects(
          () =>
            ord.executeStep({
              kind: "appendRegistryDefinitions",
              definitions: [manifestJsonToCborValue(sectionManifest(false))],
            }),
          (err: unknown) => isArcaError(err) && err.code === "Forbidden",
          "ordinary [read, write] ticket must be refused on op 131 for conflicting com.irrumpe.section@1",
        );

        // Ordinary [read, write] embedded client submitting locally-authored op 131 is ALSO refused at relay
        await ordEmbSync.connect(relay.url);
        ordEmbDoc.setAuthoringPrivileges(true);
        ordEmbDoc.transactHostCommand(
          false,
          encodeHostStep({
            kind: "appendRegistryDefinitions",
            definitions: [manifestJsonToCborValue(rogueManifest)],
          }),
        );
        await waitUntil(
          () =>
            ordEmbSync.getSnapshot().lastError !== null ||
            ordEmbSync.getSnapshot().status === "failed",
          5000,
          "relay refusal of embedded op 131 without structural permission",
        );
        assert.match(ordEmbSync.getSnapshot().lastError ?? "", /Forbidden|structural/i);

        // Structural client is ALSO refused on conflicting redefinition by default (Item 4b)!
        await assert.rejects(
          () =>
            adm.executeStep({
              kind: "appendRegistryDefinitions",
              definitions: [manifestJsonToCborValue(sectionManifest(false))],
            }),
          (err: unknown) =>
            isArcaError(err) &&
            (err.code === "PolicyRefused" || err.code === "DefinitionKeyConflict"),
          "conflicting redefinition of com.irrumpe.section@1 must be refused for structural by default",
        );

        // Idempotent same-hash re-append MUST still succeed under default refuse_conflicting_definitions=true!
        await adm.executeStep({
          kind: "appendRegistryDefinitions",
          definitions: [manifestJsonToCborValue(sectionManifest(true))],
        });

        // Verify registry contains ONLY the original single hash for com.irrumpe.section@1 and zero com.evil.block
        const keys = await ord.readRegistryKeys();
        const customKeys = keys.filter((k) => !k.typeId.startsWith("core."));
        assert.equal(
          customKeys.length,
          1,
          `expected exactly 1 custom registry entry, got: ${customKeys.map((k) => `${k.typeId}@${k.schemaVersion}`).join(", ")}`,
        );
        assert.equal(customKeys[0]!.typeId, "com.irrumpe.section");
        assert.equal(customKeys[0]!.schemaVersion, 1);
      } finally {
        ordEmbSync.dispose();
        ordEmbDoc.free();
        ord.dispose();
        adm.dispose();
        await relay.close();
      }
    }

    // 2. Opt-out relay WITH --allow-conflicting-definitions
    {
      const docId = randomNonZeroId16Hex();
      const scopeId = randomNonZeroId16Hex();
      const mint = (sub: string, perms: readonly string[]) =>
        mintTestRoomTicketHs256(secret, { sub, doc: docId, scope: scopeId, perms, exp });

      const relay = await startLiveRelayServer(
        [
          "--document-id",
          docId,
          "--scope-id",
          scopeId,
          "--provider",
          "memory",
          "--require-auth",
          "--auth-hs256-secret-env",
          envVar,
          "--auth-clock-skew-secs",
          "0",
          "--allow-conflicting-definitions",
        ],
        { [envVar]: secret },
      );

      const adm = new ArcaThinClient({
        documentIdHex: docId,
        scopeIdHex: scopeId,
        ticket: mint("adm", ["read", "write", "structural"]),
      });
      const ord = new ArcaThinClient({
        documentIdHex: docId,
        scopeIdHex: scopeId,
        ticket: mint("ord", ["read", "write"]),
      });

      try {
        await adm.connect(relay.url);
        await adm.executeStep({
          kind: "appendRegistryDefinitions",
          definitions: [manifestJsonToCborValue(sectionManifest(true))],
        });
        // Conflicting redefinition IS allowed for structural when --allow-conflicting-definitions is set
        await adm.executeStep({
          kind: "appendRegistryDefinitions",
          definitions: [manifestJsonToCborValue(sectionManifest(false))],
        });

        const keys = await adm.readRegistryKeys();
        const sectionEntries = keys.filter((k) => k.typeId === "com.irrumpe.section");
        assert.equal(
          sectionEntries.length,
          2,
          "structural conflicting redefinition must be admitted with --allow-conflicting-definitions",
        );

        // Ordinary [read, write] is STILL refused on op 131 even with --allow-conflicting-definitions
        await ord.connect(relay.url);
        await assert.rejects(
          () =>
            ord.executeStep({
              kind: "appendRegistryDefinitions",
              definitions: [
                manifestJsonToCborValue({
                  ...(sectionManifest(true) as Record<string, PlateJsonValue>),
                  type_id: "com.evil.block",
                  slots: {},
                  capabilities: [],
                }),
              ],
            }),
          (err: unknown) => isArcaError(err) && err.code === "Forbidden",
        );
      } finally {
        ord.dispose();
        adm.dispose();
        await relay.close();
      }
    }
  });

  test("Wave B Item 5 (01b-feed-cursor-ahead): subscribeFeed with afterCursor ahead of tip emits FeedCursorExpired instead of silent caughtUp, and re-subscribing at latestCursor delivers subsequent commits", async () => {
    const docId = randomNonZeroId16Hex();
    const scopeId = randomNonZeroId16Hex();
    const secret = "arca9-wave-b-item5-feed-cursor-secret-at-least-32-bytes!";
    const envVar = "ARCA9_WAVE_B_ITEM5_SECRET";
    const exp = Math.floor(Date.now() / 1000) + 3600;
    const mint = (sub: string, perms: readonly string[]) =>
      mintTestRoomTicketHs256(secret, { sub, doc: docId, scope: scopeId, perms, exp });

    const relay = await startLiveRelayServer(
      [
        "--document-id",
        docId,
        "--scope-id",
        scopeId,
        "--provider",
        "memory",
        "--require-auth",
        "--auth-hs256-secret-env",
        envVar,
        "--auth-clock-skew-secs",
        "0",
      ],
      { [envVar]: secret },
    );

    const writer = new ArcaThinClient({
      documentIdHex: docId,
      scopeIdHex: scopeId,
      ticket: mint("w", ["read", "write"]),
    });
    const reader = new ArcaThinClient({
      documentIdHex: docId,
      scopeIdHex: scopeId,
      ticket: mint("r", ["read"]),
    });
    const embDoc = ArcaDocumentSession.create({
      documentIdHex: docId,
      scopeIdHex: scopeId,
      actorIdHex: randomNonZeroId16Hex(),
    });
    const embReader = new ArcaRelaySyncSession({
      sessionIdHex: randomNonZeroId16Hex(),
      document: embDoc,
      ticket: mint("r-emb", ["read"]),
    });

    try {
      await writer.connect(relay.url);
      await reader.connect(relay.url);

      // Edge case A: empty scope (tip = 0) with afterCursor = 0 succeeds as caughtUp(0)
      const emptyZero = await reader.subscribeFeed({
        afterCursor: 0,
        mode: "changes",
        onBatch: () => {},
      });
      assert.equal(emptyZero.status, "caughtUp");
      assert.equal(emptyZero.nextCursor, 0);
      await reader.unsubscribeFeed();

      // Edge case B: empty scope (tip = 0) with afterCursor = 1 emits cursorExpired(0, 0)
      let emptyExpired: ArcaFeedCursorExpired | null = null;
      const emptyAhead = await reader.subscribeFeed({
        afterCursor: 1,
        mode: "changes",
        onBatch: () => {},
        onCursorExpired: (expired) => {
          emptyExpired = expired;
        },
      });
      assert.equal(emptyAhead.status, "cursorExpired");
      assert.ok(emptyExpired !== null);
      assert.equal((emptyExpired as ArcaFeedCursorExpired).prunedThroughCursor, 0);
      assert.equal((emptyExpired as ArcaFeedCursorExpired).latestCursor, 0);

      // Create 3 commits on the scope -> tip is now cursor 3 (exact port of 01b-feed-cursor-ahead.ts)
      const created = await writer.executeStep(
        createParagraphStep(writer.getSnapshot().registryKeys),
      );
      const paraId = created.created.find((c) => c.kind === "component")!.idHex;
      const textId = created.created.find((c) => c.kind === "text")!.idHex;
      const nb = blockNeighbors([], 0);
      await writer.executeStep(attachToScopeRootStep(paraId, nb.before, nb.after));
      await writer.executeStep({
        kind: "insertText",
        textIdHex: textId,
        scalarIndex: 0,
        text: "x",
      });

      // Consumer stored cursor 50 > tip 3 -> MUST emit cursorExpired({ prunedThroughCursor: 0, latestCursor: 3 })
      let aheadExpired: ArcaFeedCursorExpired | null = null;
      const staleGot: ArcaFeedEntry[] = [];
      const aheadRes = await reader.subscribeFeed({
        afterCursor: 50,
        mode: "changes",
        onBatch: (batch) => staleGot.push(...batch.entries),
        onCursorExpired: (expired) => {
          aheadExpired = expired;
        },
      });
      assert.equal(
        aheadRes.status,
        "cursorExpired",
        "subscribeFeed({ afterCursor: 50 }) on tip 3 must NEVER silently return caughtUp",
      );
      assert.ok(aheadExpired !== null, "onCursorExpired callback must fire");
      assert.equal((aheadExpired as ArcaFeedCursorExpired).prunedThroughCursor, 0);
      assert.equal((aheadExpired as ArcaFeedCursorExpired).latestCursor, 3);
      assert.equal(staleGot.length, 0);

      // Re-subscribe cleanly at latestCursor (3), then commit 4, 5, 6 and verify all 3 arrive!
      const recoveredGot: ArcaFeedEntry[] = [];
      const recovered = await reader.subscribeFeed({
        afterCursor: (aheadExpired as ArcaFeedCursorExpired).latestCursor,
        mode: "changes",
        onBatch: (batch) => recoveredGot.push(...batch.entries),
      });
      assert.equal(recovered.status, "caughtUp");
      assert.equal(recovered.nextCursor, 3);

      for (let i = 0; i < 3; i += 1) {
        await writer.executeStep({
          kind: "insertText",
          textIdHex: textId,
          scalarIndex: 1 + i,
          text: "y",
        });
      }

      await waitUntil(
        () => recoveredGot.length === 3,
        5000,
        "re-subscribed feed to receive commits 4, 5, 6",
      );
      assert.deepEqual(
        recoveredGot.map((entry) => entry.ingestCursor),
        [4, 5, 6],
      );

      // Verify ArcaRelaySyncSession also receives cursorExpired when afterCursor > tip (6)
      await embReader.connect(relay.url);
      let embExpired: ArcaFeedCursorExpired | null = null;
      const embAhead = await embReader.subscribeFeed({
        afterCursor: 50,
        mode: "changes",
        onBatch: () => {},
        onCursorExpired: (expired) => {
          embExpired = expired;
        },
      });
      assert.equal(embAhead.status, "cursorExpired");
      assert.ok(embExpired !== null);
      assert.equal((embExpired as ArcaFeedCursorExpired).prunedThroughCursor, 0);
      assert.equal((embExpired as ArcaFeedCursorExpired).latestCursor, 6);
    } finally {
      embReader.dispose();
      embDoc.free();
      reader.dispose();
      writer.dispose();
      await relay.close();
    }
  });
});

describe("Wave C — Ported Irrumpe Acceptance Probes", () => {
  test("Wave C Item 6 (feed-checkpoints/04-checkpoints): checkpoint Create/Delete requires seal; [read,write] refused with Forbidden while read lists & as-of reads", async () => {
    const docId = randomNonZeroId16Hex();
    const scopeId = randomNonZeroId16Hex();
    const secret = "arcanine-irrumpe-wavec-item6-hs256-secret-32b-min";
    const envVar = "ARCA9_IRRUMPE_WAVEC_ITEM6_SECRET";
    const nowSec = Math.floor(Date.now() / 1000);

    const tk = (sub: string, perms: readonly string[]) =>
      mintTestRoomTicketHs256(secret, {
        sub,
        doc: docId,
        scope: scopeId,
        perms,
        exp: nowSec + 600,
      });

    const relay = await startLiveRelayServer(
      [
        "--multi-room",
        "--require-auth",
        "--auth-hs256-secret-env",
        envVar,
      ],
      { [envVar]: secret },
    );

    const admin = new ArcaThinClient({
      documentIdHex: docId,
      scopeIdHex: scopeId,
      ticket: tk("admin", ["read", "write", "comment", "seal", "structural"]),
    });
    const editor = new ArcaThinClient({
      documentIdHex: docId,
      scopeIdHex: scopeId,
      ticket: tk("editor", ["read", "write", "comment"]),
    });
    const viewer = new ArcaThinClient({
      documentIdHex: docId,
      scopeIdHex: scopeId,
      ticket: tk("viewer", ["read"]),
    });
    const embRwDoc = ArcaDocumentSession.create({
      documentIdHex: docId,
      scopeIdHex: scopeId,
      actorIdHex: randomNonZeroId16Hex(),
    });
    const embRw = new ArcaRelaySyncSession({
      sessionIdHex: randomNonZeroId16Hex(),
      document: embRwDoc,
      ticket: tk("emb-editor", ["read", "write"]),
    });
    const embSealDoc = ArcaDocumentSession.create({
      documentIdHex: docId,
      scopeIdHex: scopeId,
      actorIdHex: randomNonZeroId16Hex(),
    });
    const embSeal = new ArcaRelaySyncSession({
      sessionIdHex: randomNonZeroId16Hex(),
      document: embSealDoc,
      ticket: tk("emb-sealer", ["read", "write", "seal"]),
    });

    try {
      await Promise.all([
        admin.connect(relay.url),
        editor.connect(relay.url),
        viewer.connect(relay.url),
        embRw.connect(relay.url),
        embSeal.connect(relay.url),
      ]);

      // Author v1 state
      const created = await admin.executeStep(
        createParagraphStep(admin.getSnapshot().registryKeys),
      );
      const paraId = created.created.find((c) => c.kind === "component")!.idHex;
      const textId = created.created.find((c) => c.kind === "text")!.idHex;
      const nb = blockNeighbors([], 0);
      await admin.executeStep(attachToScopeRootStep(paraId, nb.before, nb.after));
      await admin.executeStep({
        kind: "insertText",
        textIdHex: textId,
        scalarIndex: 0,
        text: "v1-body",
      });

      // Thin [read] and [read, write, comment] (without seal) MUST be refused on Create
      await assert.rejects(
        () => viewer.createCheckpoint("viewer-denied"),
        (err: unknown) => isArcaError(err) && err.code === "Forbidden",
      );
      assert.equal(viewer.getSnapshot().status, "connected");
      await assert.rejects(
        () => editor.createCheckpoint("editor-denied"),
        (err: unknown) => isArcaError(err) && err.code === "Forbidden",
      );
      assert.equal(editor.getSnapshot().status, "connected");

      // Embedded [read, write] (without seal) MUST be refused on Create
      await assert.rejects(
        () => embRw.createCheckpoint("emb-editor-denied"),
        (err: unknown) => isArcaError(err) && err.code === "Forbidden",
      );
      assert.equal(embRw.getSnapshot().status, "connected");

      // Seal-holding thin admin succeeds
      const ckpt1 = await admin.createCheckpoint("Release v1.0");
      assert.equal(ckpt1.label, "Release v1.0");
      assert.equal(ckpt1.createdBy, "admin");

      // Mutate to v2
      await editor.executeStep({
        kind: "insertText",
        textIdHex: textId,
        scalarIndex: 7,
        text: "-mutated-v2",
      });

      // Read-only viewer and [read, write] embedded both list & as-of read cleanly
      const listed = await viewer.listCheckpoints();
      assert.equal(listed.length, 1);
      assert.equal(listed[0]!.checkpointIdHex, ckpt1.checkpointIdHex);
      const asOfThin = await viewer.readDocumentAsOfCheckpoint(ckpt1.checkpointIdHex);
      assert.equal(
        asOfThin.texts.find((t) => t.textIdHex === textId)?.visible,
        "v1-body",
      );
      const asOfEmb = await embRw.readDocumentAsOfCheckpoint(ckpt1.checkpointIdHex);
      assert.equal(
        asOfEmb.texts.find((t) => t.textIdHex === textId)?.visible,
        "v1-body",
      );

      // Thin [read] & [read, write, comment] AND embedded [read, write] MUST be refused on Delete
      await assert.rejects(
        () => viewer.deleteCheckpoint(ckpt1.checkpointIdHex),
        (err: unknown) => isArcaError(err) && err.code === "Forbidden",
      );
      assert.equal(viewer.getSnapshot().status, "connected");
      await assert.rejects(
        () => editor.deleteCheckpoint(ckpt1.checkpointIdHex),
        (err: unknown) => isArcaError(err) && err.code === "Forbidden",
      );
      assert.equal(editor.getSnapshot().status, "connected");
      await assert.rejects(
        () => embRw.deleteCheckpoint(ckpt1.checkpointIdHex),
        (err: unknown) => isArcaError(err) && err.code === "Forbidden",
      );
      assert.equal(embRw.getSnapshot().status, "connected");

      // Embedded with seal succeeds on Create and Delete (plus idempotent repeat delete)
      const embCkpt = await embSeal.createCheckpoint("Embedded seal v2");
      assert.equal(embCkpt.createdBy, "emb-sealer");
      assert.equal((await viewer.listCheckpoints()).length, 2);
      const del1 = await embSeal.deleteCheckpoint(embCkpt.checkpointIdHex);
      assert.equal(del1.deleted, true);
      const del2 = await embSeal.deleteCheckpoint(embCkpt.checkpointIdHex);
      assert.equal(del2.deleted, false);
      assert.equal((await viewer.listCheckpoints()).length, 1);

      // Thin admin with seal deletes ckpt1
      const delAdmin = await admin.deleteCheckpoint(ckpt1.checkpointIdHex);
      assert.equal(delAdmin.deleted, true);
      assert.equal((await viewer.listCheckpoints()).length, 0);
    } finally {
      embSeal.dispose();
      embSealDoc.free();
      embRw.dispose();
      embRwDoc.free();
      viewer.dispose();
      editor.dispose();
      admin.dispose();
      await relay.close();
    }
  });

  test("Wave C Item 7 (feed-checkpoints/03a & 07): both sealDocument and sealFromCheckpoint carry all custom defs including hash-reversed container-slot refs & uninstantiated flow-blocks", async () => {
    const docId = randomNonZeroId16Hex();
    const scopeA = randomNonZeroId16Hex();
    const scopeRestore = randomNonZeroId16Hex();
    const scopeB = randomNonZeroId16Hex();
    const scopeSeal = randomNonZeroId16Hex();
    const secret = "arcanine-irrumpe-wavec-item7-hs256-secret-32b-min";
    const envVar = "ARCA9_IRRUMPE_WAVEC_ITEM7_SECRET";
    const nowSec = Math.floor(Date.now() / 1000);

    const tk = (sub: string, perms: readonly string[], scope: string) =>
      mintTestRoomTicketHs256(secret, {
        sub,
        doc: docId,
        scope,
        perms,
        exp: nowSec + 600,
      });

    const structCmds: PlateJsonValue = [
      { name: "create", runtime_command: "CreateComponent", atomic: true },
      { name: "attach", runtime_command: "AttachComponent", atomic: true },
      { name: "move", runtime_command: "MoveComponent", atomic: true },
      { name: "detach", runtime_command: "DetachComponent", atomic: true },
      { name: "tombstone", runtime_command: "TombstoneComponent", atomic: true },
      { name: "restore", runtime_command: "RestoreComponent", atomic: true },
      { name: "set_field", runtime_command: "SetField", atomic: true },
    ];
    const makeLeafManifest = (typeId: string, fieldName: string): PlateJsonValue => ({
      manifest_format: 1,
      type_id: typeId,
      schema_version: 1,
      state_profile: "core.generic.v1",
      fields: {
        [fieldName]: {
          kind: "profile_state",
          state_class: "replicated",
          required: false,
          immutable: false,
          value_schema: { type: "text", max_bytes: 256 },
        },
      },
      slots: {},
      commands: structCmds,
      anchors: [],
      capabilities: ["core.flow-block"],
      migration_policy: "explicit_only",
    });

    const galleryDef = makeLeafManifest("com.irrumpe.gallery", "layout");
    const bookmarkDef = makeLeafManifest("com.irrumpe.bookmark", "url");
    const mentionCardDef = makeLeafManifest("com.irrumpe.mention-card", "ref_id");
    const figmaEmbedDef = makeLeafManifest("com.irrumpe.figma-embed", "figma_url");
    // Uninstantiated custom flow-block NOT listed in container.slots.content.allowed_definitions!
    const pageBreakDef: PlateJsonValue = {
      manifest_format: 1,
      type_id: "com.irrumpe.page-break",
      schema_version: 1,
      state_profile: "core.generic.v1",
      fields: {},
      slots: {},
      commands: structCmds,
      anchors: [],
      capabilities: ["core.flow-block"],
      migration_policy: "explicit_only",
    };
    // Container whose slot explicitly references custom defs (testing Tarjan SCC topological sort)
    const sectionExplicitDef: PlateJsonValue = {
      manifest_format: 1,
      type_id: "com.irrumpe.section",
      schema_version: 1,
      state_profile: "core.generic.v1",
      fields: {
        section_key: {
          kind: "profile_state",
          state_class: "replicated",
          required: true,
          immutable: true,
          unique_among_siblings: true,
          value_schema: { type: "text", max_bytes: 128 },
        },
      },
      slots: {
        content: {
          allowed_definitions: [
            { type_id: "core.paragraph", schema_version: 1 },
            { type_id: "com.irrumpe.gallery", schema_version: 1 },
            { type_id: "com.irrumpe.bookmark", schema_version: 1 },
            { type_id: "com.irrumpe.mention-card", schema_version: 1 },
            { type_id: "com.irrumpe.figma-embed", schema_version: 1 },
          ],
          min: 0,
          max: null,
        },
      },
      commands: structCmds,
      anchors: [],
      capabilities: ["core.container"],
      migration_policy: "explicit_only",
      root_placeable: true,
    };

    const customTypeIds = [
      "com.irrumpe.gallery",
      "com.irrumpe.bookmark",
      "com.irrumpe.mention-card",
      "com.irrumpe.figma-embed",
      "com.irrumpe.page-break",
      "com.irrumpe.section",
    ];

    const relay = await startLiveRelayServer(
      [
        "--multi-room",
        "--seal-policy",
        "anytime",
        "--require-auth",
        "--auth-hs256-secret-env",
        envVar,
      ],
      { [envVar]: secret },
    );

    const writerA = new ArcaThinClient({
      documentIdHex: docId,
      scopeIdHex: scopeA,
      ticket: tk("admin-a", ["read", "write", "seal", "structural"], scopeA),
    });
    const succRestoreEditor = new ArcaThinClient({
      documentIdHex: docId,
      scopeIdHex: scopeRestore,
      ticket: tk("editor-r", ["read", "write"], scopeRestore),
    });
    const writerB = new ArcaThinClient({
      documentIdHex: docId,
      scopeIdHex: scopeB,
      ticket: tk("admin-b", ["read", "write", "seal", "structural"], scopeB),
    });
    const succSealReader = new ArcaThinClient({
      documentIdHex: docId,
      scopeIdHex: scopeSeal,
      ticket: tk("reader-s", ["read"], scopeSeal),
    });

    try {
      // --- Part A: checkpoint restore (sealFromCheckpoint) ---
      await writerA.connect(relay.url);
      await writerA.executeStep({
        kind: "appendRegistryDefinitions",
        definitions: [
          manifestJsonToCborValue(galleryDef),
          manifestJsonToCborValue(bookmarkDef),
          manifestJsonToCborValue(mentionCardDef),
          manifestJsonToCborValue(figmaEmbedDef),
          manifestJsonToCborValue(pageBreakDef),
        ],
      });
      await writerA.executeStep({
        kind: "appendRegistryDefinitions",
        definitions: [manifestJsonToCborValue(sectionExplicitDef)],
      });

      const predKeys = await writerA.readRegistryKeys();
      const hashByType = new Map(
        predKeys
          .filter((k) => customTypeIds.includes(k.typeId))
          .map((k) => [k.typeId, k.definitionHashHex]),
      );
      assert.equal(hashByType.size, customTypeIds.length);
      const secHash = hashByType.get("com.irrumpe.section")!;
      const slotChildHashes = [
        hashByType.get("com.irrumpe.gallery")!,
        hashByType.get("com.irrumpe.bookmark")!,
        hashByType.get("com.irrumpe.mention-card")!,
        hashByType.get("com.irrumpe.figma-embed")!,
      ];
      assert.ok(
        slotChildHashes.some((h) => secHash < h),
        `expected container hash (${secHash.slice(0, 8)}) to sort before at least one slot child hash (${slotChildHashes.map((h) => h.slice(0, 8)).join(",")}) so Tarjan SCC topological ordering is exercised`,
      );

      // Instantiate ONLY section + core.paragraph (ZERO custom leaf components!)
      const secCreate = await writerA.executeStep({
        kind: "createComponent",
        definition: resolveDefinition(predKeys, "com.irrumpe.section", 1),
        initialFields: [["section_key", Cbor.text("intro")]],
        references: [],
      });
      const secId = secCreate.created.find((c) => c.kind === "component")!.idHex;
      const nb = blockNeighbors([], 0);
      await writerA.executeStep(attachToScopeRootStep(secId, nb.before, nb.after));
      const paraCreate = await writerA.executeStep(createParagraphStep(predKeys));
      const paraId = paraCreate.created.find((c) => c.kind === "component")!.idHex;
      const textId = paraCreate.created.find((c) => c.kind === "text")!.idHex;
      await writerA.executeStep({
        kind: "attachComponent",
        componentIdHex: paraId,
        target: { kind: "slot", parentIdHex: secId, slot: "content" },
        before: { kind: "start" },
        after: { kind: "end" },
      });
      await writerA.executeStep({
        kind: "insertText",
        textIdHex: textId,
        scalarIndex: 0,
        text: "v1-section-body",
      });

      const ckpt = await writerA.createCheckpoint("v1-section-only");
      await writerA.executeStep({
        kind: "insertText",
        textIdHex: textId,
        scalarIndex: 15,
        text: " + v2",
      });

      const restoreLineage = await writerA.sealFromCheckpoint(
        ckpt.checkpointIdHex,
        docId,
        scopeRestore,
      );
      assert.ok(restoreLineage.seal !== null);
      assert.equal(restoreLineage.seal.successorScopeIdHex, scopeRestore);

      await succRestoreEditor.connect(relay.url);
      const restoredKeys = await succRestoreEditor.readRegistryKeys();
      for (const [typeId, expectedHash] of hashByType.entries()) {
        const found = restoredKeys.find((k) => k.typeId === typeId);
        assert.ok(
          found !== undefined,
          `checkpoint restore must carry custom definition ${typeId}`,
        );
        assert.equal(
          found.definitionHashHex,
          expectedHash,
          `carried definition ${typeId} must preserve exact content hash`,
        );
      }

      // Ordinary [read, write] editor can immediately instantiate unpinned gallery & page-break without structural re-registration!
      const restoredSecId = restoreLineage.successorIdMap!.components.get(secId)!;
      const galCreate = await succRestoreEditor.executeStep({
        kind: "createComponent",
        definition: resolveDefinition(restoredKeys, "com.irrumpe.gallery", 1),
        initialFields: [["layout", Cbor.text("carousel")]],
        references: [],
      });
      const galId = galCreate.created.find((c) => c.kind === "component")!.idHex;
      await succRestoreEditor.executeStep({
        kind: "attachComponent",
        componentIdHex: galId,
        target: { kind: "slot", parentIdHex: restoredSecId, slot: "content" },
        before: { kind: "start" },
        after: { kind: "end" },
      });
      const pbCreate = await succRestoreEditor.executeStep({
        kind: "createComponent",
        definition: resolveDefinition(restoredKeys, "com.irrumpe.page-break", 1),
        initialFields: [],
        references: [],
      });
      assert.ok(pbCreate.created.some((c) => c.kind === "component"));

      // --- Part B: plain sealDocument ---
      await writerB.connect(relay.url);
      await writerB.executeStep({
        kind: "appendRegistryDefinitions",
        definitions: [
          manifestJsonToCborValue(galleryDef),
          manifestJsonToCborValue(bookmarkDef),
          manifestJsonToCborValue(mentionCardDef),
          manifestJsonToCborValue(figmaEmbedDef),
          manifestJsonToCborValue(pageBreakDef),
        ],
      });
      await writerB.executeStep({
        kind: "appendRegistryDefinitions",
        definitions: [manifestJsonToCborValue(sectionExplicitDef)],
      });
      const keysB = await writerB.readRegistryKeys();
      const secB = await writerB.executeStep({
        kind: "createComponent",
        definition: resolveDefinition(keysB, "com.irrumpe.section", 1),
        initialFields: [["section_key", Cbor.text("plain-seal")]],
        references: [],
      });
      const secBId = secB.created.find((c) => c.kind === "component")!.idHex;
      await writerB.executeStep(attachToScopeRootStep(secBId, nb.before, nb.after));

      const sealLineage = await writerB.sealDocument(docId, scopeSeal);
      assert.ok(sealLineage.seal !== null);
      assert.equal(sealLineage.seal.successorScopeIdHex, scopeSeal);

      await succSealReader.connect(relay.url);
      const sealedSuccKeys = await succSealReader.readRegistryKeys();
      for (const [typeId, expectedHash] of hashByType.entries()) {
        const found = sealedSuccKeys.find((k) => k.typeId === typeId);
        assert.ok(
          found !== undefined,
          `plain sealDocument must carry custom definition ${typeId}`,
        );
        assert.equal(found.definitionHashHex, expectedHash);
      }
    } finally {
      succSealReader.dispose();
      writerB.dispose();
      succRestoreEditor.dispose();
      writerA.dispose();
      await relay.close();
    }
  });

  test("Wave C Item 8 (reads-writes/p9 & p10): connected withOutboundFlushHeld + auto-ChangeGroup AND >1 MiB conditional ChangeGroup atomic pass & non-closing PreconditionFailed reject", async () => {
    const secret = "arcanine-irrumpe-wavec-item8-hs256-secret-32b-min";
    const envVar = "ARCA9_IRRUMPE_WAVEC_ITEM8_SECRET";
    const nowSec = Math.floor(Date.now() / 1000);
    const relay = await startLiveRelayServer(
      [
        "--multi-room",
        "--require-auth",
        "--auth-hs256-secret-env",
        envVar,
      ],
      { [envVar]: secret },
    );

    const makeSpyFactory = (sentFrames: ArcaWireFrame[]) => {
      const WsCtor = (
        globalThis as unknown as {
          WebSocket: new (url: string, protocols?: string[]) => WebSocketLike;
        }
      ).WebSocket;
      return (url: string, protocols?: readonly string[]): WebSocketLike => {
        const ws = new WsCtor(url, protocols ? [...protocols] : undefined);
        const origSend = ws.send.bind(ws);
        ws.send = (data: Uint8Array | ArrayBuffer) => {
          try {
            const bytes =
              data instanceof Uint8Array ? data : new Uint8Array(data);
            sentFrames.push(decodeWireFrame(bytes));
          } catch {
            // ignore non-wire sends
          }
          return origSend(data);
        };
        return ws;
      };
    };

    try {
      // --- Part A: Connected withOutboundFlushHeld across 2 chunked commits -> ONE atomic ChangeGroup ---
      const docA = randomNonZeroId16Hex();
      const scopeA = randomNonZeroId16Hex();
      const ticketA = mintTestRoomTicketHs256(secret, {
        sub: "item8-writer-a",
        doc: docA,
        scope: scopeA,
        perms: ["read", "write"],
        exp: nowSec + 600,
      });

      const sentFramesA: ArcaWireFrame[] = [];
      const docW = ArcaDocumentSession.create({
        documentIdHex: docA,
        scopeIdHex: scopeA,
        actorIdHex: randomNonZeroId16Hex(),
      });
      const syncW = new ArcaRelaySyncSession({
        sessionIdHex: randomNonZeroId16Hex(),
        document: docW,
        ticket: ticketA,
        webSocketFactory: makeSpyFactory(sentFramesA),
      });
      const docR = ArcaDocumentSession.create({
        documentIdHex: docA,
        scopeIdHex: scopeA,
        actorIdHex: randomNonZeroId16Hex(),
      });
      const syncR = new ArcaRelaySyncSession({
        sessionIdHex: randomNonZeroId16Hex(),
        document: docR,
        ticket: ticketA,
      });
      const thinReader = new ArcaThinClient({
        documentIdHex: docA,
        scopeIdHex: scopeA,
        ticket: ticketA,
      });

      try {
        await Promise.all([
          syncW.connect(relay.url),
          syncR.connect(relay.url),
          thinReader.connect(relay.url),
        ]);

        const peerRootLensAtPatch: number[] = [];
        const unsubPatches = docR.subscribePatches(() => {
          peerRootLensAtPatch.push(docR.rootChildren().length);
        });

        const thinSeenCounts = new Set<number>();
        let polling = true;
        const poller = (async () => {
          while (polling) {
            try {
              const batch = await thinReader.readBatch([
                { kind: "children", target: { kind: "scopeRoot" } },
              ]);
              const decoded = decodeCborRoot(batch[0]!);
              if (decoded.kind === "array") {
                thinSeenCounts.add(decoded.value.length);
              }
            } catch {
              // ignore shutdown races
            }
            await new Promise<void>((r) => setTimeout(r, 2));
          }
        })();

        const paraDef = resolveDefinition(docW.registryKeys(), "core.paragraph", 1);
        const totalPerPart = 1800; // 2 parts = 3,600 paragraphs (>1 MiB total across multiple chunked changes!)
        const totalExpected = totalPerPart * 2;
        const filler = "a".repeat(320);

        await syncW.withOutboundFlushHeld(async () => {
          let lastCompId: string | null = null;
          for (let part = 0; part < 2; part += 1) {
            const tx = docW.beginTransaction(false);
            for (let i = 0; i < totalPerPart; i += 1) {
              const r = docW.executeHostCommand(
                tx,
                encodeHostStep({
                  kind: "createComponent",
                  definition: paraDef,
                  initialFields: [],
                  references: [],
                }),
              );
              const comp = r.created.find((c) => c.kind === "component")!.idHex;
              const text = r.created.find((c) => c.kind === "text")!.idHex;
              docW.executeHostCommand(
                tx,
                encodeHostStep({
                  kind: "attachComponent",
                  componentIdHex: comp,
                  target: { kind: "scopeRoot" },
                  before:
                    lastCompId === null
                      ? { kind: "start" }
                      : { kind: "component", componentIdHex: lastCompId },
                  after: { kind: "end" },
                }),
              );
              docW.executeHostCommand(
                tx,
                encodeHostStep({
                  kind: "insertText",
                  textIdHex: text,
                  scalarIndex: 0,
                  text: `p${part}-${i}:${filler}`,
                }),
              );
              lastCompId = comp;
            }
            const partRes = docW.commitTransactionChunked(tx);
            lastCompId = partRes.created
              .filter((c) => c.kind === "component")
              .at(-1)!.idHex;
          }

          // While held, NOTHING may have been transmitted to the relay!
          const writeFramesWhileHeld = sentFramesA.filter(
            (f) =>
              f.frameType === ArcaWireFrameType.ChangeBatch ||
              f.frameType === ArcaWireFrameType.ChangeGroupStart,
          );
          assert.equal(
            writeFramesWhileHeld.length,
            0,
            "withOutboundFlushHeld must suppress all outbound ChangeBatch/ChangeGroup frames until release",
          );
          const relayDuringHold = await thinReader.readDocument({
            includeTexts: false,
            includeComments: false,
          });
          assert.equal(relayDuringHold.rootChildrenIdHex.length, 0);
        });

        await waitUntil(
          () =>
            docW.pendingOutboundChangeCount() === 0 &&
            syncW.getSnapshot().inFlightRequestCount === 0,
          30_000,
          "held multi-commit ChangeGroup ack",
        );
        await waitUntil(
          () => docR.rootChildren().length === totalExpected,
          30_000,
          "peer R receives full held ChangeGroup",
        );
        polling = false;
        await poller;
        unsubPatches();

        const groupStarts = sentFramesA.filter(
          (f) => f.frameType === ArcaWireFrameType.ChangeGroupStart,
        );
        const groupCommits = sentFramesA.filter(
          (f) => f.frameType === ArcaWireFrameType.ChangeGroupCommit,
        );
        const plainBatches = sentFramesA.filter(
          (f) => f.frameType === ArcaWireFrameType.ChangeBatch,
        );
        assert.equal(
          groupStarts.length,
          1,
          "held multi-change batch must auto-ship as ONE ChangeGroupStart",
        );
        assert.equal(groupCommits.length, 1);
        assert.equal(
          plainBatches.length,
          0,
          "held multi-change batch must NOT split into plain ChangeBatch frames",
        );

        // Relay committed BOTH chunked commits in ONE atomic ChangeGroup -> thin reader NEVER sees intermediate counts!
        for (const count of thinSeenCounts) {
          assert.ok(
            count === 0 || count === totalExpected,
            `thin reader observed forbidden intermediate root count ${count} (allowed: 0 or ${totalExpected})`,
          );
        }
        // Embedded peer R coalesces each multi-chunk arcanine.atomic-group.v1 commit -> NEVER observes mid-chunk partial counts!
        assert.ok(
          peerRootLensAtPatch.length >= 1 &&
            peerRootLensAtPatch.at(-1) === totalExpected &&
            peerRootLensAtPatch.every(
              (n) => n === totalPerPart || n === totalExpected,
            ),
          `embedded peer observed mid-chunk intermediate patch counts: ${JSON.stringify(peerRootLensAtPatch)}`,
        );
        assert.equal(docR.stateHashHex(), docW.stateHashHex());
      } finally {
        thinReader.dispose();
        syncR.dispose();
        docR.free();
        syncW.dispose();
        docW.free();
      }

      // --- Part B: >1 MiB sendConditionalChanges auto-promotes to conditional ChangeGroup ---
      const docB = randomNonZeroId16Hex();
      const scopeB = randomNonZeroId16Hex();
      const ticketB = mintTestRoomTicketHs256(secret, {
        sub: "item8-writer-b",
        doc: docB,
        scope: scopeB,
        perms: ["read", "write"],
        exp: nowSec + 600,
      });
      const sentFramesB: ArcaWireFrame[] = [];
      const docBW = ArcaDocumentSession.create({
        documentIdHex: docB,
        scopeIdHex: scopeB,
        actorIdHex: randomNonZeroId16Hex(),
      });
      const syncBW = new ArcaRelaySyncSession({
        sessionIdHex: randomNonZeroId16Hex(),
        document: docBW,
        ticket: ticketB,
        webSocketFactory: makeSpyFactory(sentFramesB),
      });
      const thinB = new ArcaThinClient({
        documentIdHex: docB,
        scopeIdHex: scopeB,
        ticket: ticketB,
      });

      try {
        await Promise.all([syncBW.connect(relay.url), thinB.connect(relay.url)]);
        const basePara = docBW.createParagraph(0);
        const baseRootId = basePara.created.find((c) => c.kind === "component")!.idHex;
        await waitUntil(
          () =>
            docBW.pendingOutboundChangeCount() === 0 &&
            syncBW.getSnapshot().inFlightRequestCount === 0,
          10_000,
          "base paragraph ack",
        );
        const validSubtreeHash = docBW.readSubtreeWithHash(baseRootId).subtreeHashHex;

        // Build >1.3 MiB conditional batch on an isolated helper replica (1,800 paragraphs x 700 chars)
        const helper = ArcaDocumentSession.fromSnapshot(
          docBW.snapshot().snapshotBlobBytes,
          randomNonZeroId16Hex(),
        );
        helper.setPrincipalId("item8-writer-b");
        let bigChanges: readonly Uint8Array[];
        try {
          const paraDef = resolveDefinition(
            helper.registryKeys(),
            "core.paragraph",
            1,
          );
          const tx = helper.beginTransaction(false);
          let last = baseRootId;
          const payload = "q".repeat(700);
          for (let i = 0; i < 1800; i += 1) {
            const r = helper.executeHostCommand(
              tx,
              encodeHostStep({
                kind: "createComponent",
                definition: paraDef,
                initialFields: [],
                references: [],
              }),
            );
            const comp = r.created.find((c) => c.kind === "component")!.idHex;
            const text = r.created.find((c) => c.kind === "text")!.idHex;
            helper.executeHostCommand(
              tx,
              encodeHostStep({
                kind: "attachComponent",
                componentIdHex: comp,
                target: { kind: "scopeRoot" },
                before: { kind: "component", componentIdHex: last },
                after: { kind: "end" },
              }),
            );
            helper.executeHostCommand(
              tx,
              encodeHostStep({
                kind: "insertText",
                textIdHex: text,
                scalarIndex: 0,
                text: payload,
              }),
            );
            last = comp;
          }
          bigChanges = helper.commitTransactionChunked(tx).outboundChanges;
        } finally {
          helper.free();
        }
        const totalBytes = bigChanges.reduce((s, c) => s + c.byteLength, 0);
        assert.ok(
          totalBytes > 1024 * 1024,
          `test payload must exceed 1 MiB frame cap, got ${totalBytes}`,
        );

        // B1. Stale precondition -> auto-promotes to conditional ChangeGroup, rejects PreconditionFailed WITHOUT closing!
        sentFramesB.length = 0;
        await assert.rejects(
          () =>
            syncBW.sendConditionalChanges(bigChanges, [
              preconditionSubtreeHashEquals(baseRootId, "ff".repeat(32)),
            ]),
          (err: unknown) =>
            isArcaError(err) && err.code === "PreconditionFailed",
        );
        assert.equal(
          syncBW.getSnapshot().status,
          "connected",
          "PreconditionFailed on >1 MiB conditional ChangeGroup must be non-closing",
        );
        const rejectStart = sentFramesB.find(
          (f) => f.payload.kind === "changeGroupStart",
        );
        assert.ok(
          rejectStart !== undefined &&
            rejectStart.payload.kind === "changeGroupStart" &&
            (rejectStart.payload.preconditions?.length ?? 0) === 1,
          "sendConditionalChanges > maxFrameBytes must promote to ChangeGroupStart with preconditions",
        );
        const afterReject = await thinB.readDocument({
          includeTexts: false,
          includeComments: false,
        });
        assert.equal(
          afterReject.rootChildrenIdHex.length,
          1,
          "rejected conditional ChangeGroup must persist zero changes",
        );

        // B2. Matching precondition -> auto-promotes and commits atomically!
        sentFramesB.length = 0;
        const ack = await syncBW.sendConditionalChanges(bigChanges, [
          preconditionSubtreeHashEquals(baseRootId, validSubtreeHash),
        ]);
        assert.equal(ack.durableIdsHex.length, bigChanges.length);
        assert.equal(syncBW.getSnapshot().status, "connected");
        const acceptStart = sentFramesB.find(
          (f) => f.payload.kind === "changeGroupStart",
        );
        assert.ok(
          acceptStart !== undefined &&
            acceptStart.payload.kind === "changeGroupStart" &&
            (acceptStart.payload.preconditions?.length ?? 0) === 1,
        );
        const afterAccept = await thinB.readDocument({
          includeTexts: false,
          includeComments: false,
        });
        assert.equal(afterAccept.rootChildrenIdHex.length, 1 + 1800);
      } finally {
        thinB.dispose();
        syncBW.dispose();
        docBW.free();
      }
    } finally {
      await relay.close();
    }
  });

  test("Wave C Item 9 (actors-packaging/probe-device-actor): GAP_MS=-2 Web Locks 1,000 same-stack openings produce 1 actor; non-browser embedded deviceId reuses relay-managed slot with 0 ActorFork", async () => {
    const secret = "arcanine-irrumpe-wavec-item9-hs256-secret-32b-min";
    const envVar = "ARCA9_IRRUMPE_WAVEC_ITEM9_SECRET";
    const nowSec = Math.floor(Date.now() / 1000);
    const relay = await startLiveRelayServer(
      [
        "--multi-room",
        "--require-auth",
        "--auth-hs256-secret-env",
        envVar,
      ],
      { [envVar]: secret },
    );

    try {
      // --- Part A (9a): StrictMode / GAP_MS=-2 same-stack close+reopen across 1,000 openings with REAL Web Locks ---
      const webLock = createWebLocksDeviceActorLock();
      assert.ok(
        webLock !== null,
        "Node 26 navigator.locks must be available for createWebLocksDeviceActorLock()",
      );
      const doc9a = randomNonZeroId16Hex();
      const scope9a = randomNonZeroId16Hex();
      const storage9a = createMemoryDeviceActorStorage();
      const observedActors9a = new Set<string>();
      const ticket9a = mintTestRoomTicketHs256(secret, {
        sub: "strictmode-user",
        doc: doc9a,
        scope: scope9a,
        perms: ["read", "write"],
        exp: nowSec + 600,
      });

      // 1,000 same-stack (GAP_MS=-2: zero await between release and NEW manager acquire!) openings
      let firstActor9a = "";
      for (let i = 0; i < 1000; i += 1) {
        // Construct a FRESH manager + createWebLocksDeviceActorLock() every iteration (React StrictMode!)
        const mgr = new ArcaDeviceActorLeaseManager({
          storage: storage9a,
          lock: createWebLocksDeviceActorLock(),
        });
        const lease = await mgr.acquire(doc9a, scope9a);
        assert.equal(lease.holdsExclusiveLock, true, `cycle ${i} must hold lock`);
        if (i === 0) {
          assert.equal(lease.reused, false);
          assert.equal(lease.rotatedReason, "first-open");
          firstActor9a = lease.actorIdHex;
        } else {
          assert.equal(
            lease.reused,
            true,
            `same-stack cycle ${i} must reuse persisted actor (got reason=${String(lease.rotatedReason)})`,
          );
          assert.equal(lease.actorIdHex, firstActor9a);
        }
        observedActors9a.add(lease.actorIdHex);
        // Same-stack fire-and-forget release (GAP_MS = -2, matching ArcaRelaySyncSession.dispose())!
        void lease.release();
      }
      assert.equal(
        observedActors9a.size,
        1,
        "1,000 same-stack GAP_MS=-2 Web Locks openings across fresh managers must produce exactly 1 actor",
      );

      // Also verify live ArcaRelaySyncSession same-stack close+reopen + concurrent Tab 2 lock-busy!
      const liveObserved = new Set<string>();
      let textId9a = "";
      let snap9a: Uint8Array | null = null;
      for (let cycle = 0; cycle < 15; cycle += 1) {
        const d: ArcaDocumentSession = snap9a
          ? ArcaDocumentSession.fromSnapshot(snap9a, randomNonZeroId16Hex())
          : ArcaDocumentSession.create({
              documentIdHex: doc9a,
              scopeIdHex: scope9a,
              actorIdHex: randomNonZeroId16Hex(),
            });
        const s: ArcaRelaySyncSession = new ArcaRelaySyncSession({
          sessionIdHex: randomNonZeroId16Hex(),
          document: d,
          ticket: ticket9a,
          deviceActor: new ArcaDeviceActorLeaseManager({
            storage: storage9a,
            lock: createWebLocksDeviceActorLock(),
          }),
        });
        await s.connect(relay.url);
        const lease = s.deviceActorLease()!;
        assert.equal(lease.reused, true, `live same-stack cycle ${cycle} must reuse actor`);
        assert.equal(lease.holdsExclusiveLock, true);
        assert.equal(d.ids.actorIdHex, firstActor9a);
        liveObserved.add(d.ids.actorIdHex);
        if (cycle === 0) {
          textId9a = d.createRootText().created[0]!.idHex;
        } else {
          d.insertText(textId9a, 0, "a");
        }
        await waitUntil(
          () =>
            d.pendingOutboundChangeCount() === 0 &&
            s.getSnapshot().inFlightRequestCount === 0,
          5000,
          `cycle ${cycle} ack`,
        );

        // Concurrent Tab 2 while Tab 1 holds the lock -> lock-busy & distinct actor!
        if (cycle === 7) {
          const d2 = ArcaDocumentSession.fromSnapshot(
            d.snapshot().snapshotBlobBytes,
            randomNonZeroId16Hex(),
          );
          const s2 = new ArcaRelaySyncSession({
            sessionIdHex: randomNonZeroId16Hex(),
            document: d2,
            ticket: ticket9a,
            deviceActor: new ArcaDeviceActorLeaseManager({
              storage: storage9a,
              lock: createWebLocksDeviceActorLock(),
            }),
          });
          try {
            await s2.connect(relay.url);
            const l2 = s2.deviceActorLease()!;
            assert.equal(l2.rotatedReason, "lock-busy");
            assert.equal(l2.reused, false);
            assert.notEqual(d2.ids.actorIdHex, d.ids.actorIdHex);
            d2.insertText(textId9a, 0, "b");
            await waitUntil(
              () =>
                d2.pendingOutboundChangeCount() === 0 &&
                s2.getSnapshot().inFlightRequestCount === 0,
              5000,
              "tab2 ack",
            );
            await waitUntil(
              () => d.visibleText(textId9a).length === d2.visibleText(textId9a).length,
              5000,
              "tab1 sees tab2",
            );
          } finally {
            s2.dispose();
            d2.free();
          }
        }

        snap9a = d.snapshot().snapshotBlobBytes;
        // Same-stack dispose with ZERO await before next iteration!
        s.dispose();
        d.free();
      }
      assert.equal(liveObserved.size, 1);

      // --- Part B (9b): Non-browser embedded server writer with relay-managed deviceId slot ---
      const doc9b = randomNonZeroId16Hex();
      const scope9b = randomNonZeroId16Hex();
      const ticket9b = mintTestRoomTicketHs256(secret, {
        sub: "service-api-pod",
        doc: doc9b,
        scope: scope9b,
        perms: ["read", "write"],
        exp: nowSec + 600,
      });

      let slot0Actor = "";
      let textId9b = "";
      for (let i = 0; i < 8; i += 1) {
        const d = ArcaDocumentSession.create({
          documentIdHex: doc9b,
          scopeIdHex: scope9b,
          actorIdHex: randomNonZeroId16Hex(),
        });
        const s = new ArcaRelaySyncSession({
          sessionIdHex: randomNonZeroId16Hex(),
          document: d,
          ticket: ticket9b,
          deviceId: "irrumpe-api-pod",
        });
        try {
          const snap = await s.connect(relay.url);
          assert.ok(
            snap.assignedActorIdHex !== null,
            "ServerHello must assign an exclusive embedded actor slot when deviceId is provided",
          );
          if (i === 0) {
            slot0Actor = snap.assignedActorIdHex;
          } else {
            assert.equal(
              snap.assignedActorIdHex,
              slot0Actor,
              `reconnect ${i} must deterministically reuse slot 0`,
            );
          }
          assert.equal(
            d.ids.actorIdHex,
            slot0Actor,
            "assignedActorIdHex must be installed on document post-catch-up when pendingOutbound === 0",
          );
          if (i === 0) {
            textId9b = d.createRootText().created[0]!.idHex;
          } else {
            d.insertText(textId9b, 0, "x");
          }
          await waitUntil(
            () =>
              d.pendingOutboundChangeCount() === 0 &&
              s.getSnapshot().inFlightRequestCount === 0,
            5000,
            `relay-managed slot write ${i}`,
          );
          s.disconnect();
          // Disconnect MUST rotate document away from assignedActorIdHex to a fresh ephemeral actor!
          assert.notEqual(
            d.ids.actorIdHex,
            slot0Actor,
            "disconnect must rotate document away from relay-assigned actor slot",
          );
        } finally {
          s.dispose();
          d.free();
        }
      }

      // Verify concurrent embedded connections with the SAME deviceId get DISTINCT slots and 0 ActorFork
      const concDocA = ArcaDocumentSession.create({
        documentIdHex: doc9b,
        scopeIdHex: scope9b,
        actorIdHex: randomNonZeroId16Hex(),
      });
      const concSyncA = new ArcaRelaySyncSession({
        sessionIdHex: randomNonZeroId16Hex(),
        document: concDocA,
        ticket: ticket9b,
        deviceId: "irrumpe-api-pod",
      });
      const concDocB = ArcaDocumentSession.create({
        documentIdHex: doc9b,
        scopeIdHex: scope9b,
        actorIdHex: randomNonZeroId16Hex(),
      });
      const concSyncB = new ArcaRelaySyncSession({
        sessionIdHex: randomNonZeroId16Hex(),
        document: concDocB,
        ticket: ticket9b,
        deviceId: "irrumpe-api-pod",
      });
      try {
        await concSyncA.connect(relay.url);
        await concSyncB.connect(relay.url);
        assert.equal(concSyncA.getSnapshot().assignedActorIdHex, slot0Actor);
        const slot1Actor = concSyncB.getSnapshot().assignedActorIdHex;
        assert.ok(slot1Actor !== null && slot1Actor !== slot0Actor);
        assert.equal(concDocA.ids.actorIdHex, slot0Actor);
        assert.equal(concDocB.ids.actorIdHex, slot1Actor);

        concDocA.insertText(textId9b, 0, "A");
        concDocB.insertText(textId9b, 0, "B");
        await waitUntil(
          () =>
            concDocA.pendingOutboundChangeCount() === 0 &&
            concSyncA.getSnapshot().inFlightRequestCount === 0 &&
            concDocB.pendingOutboundChangeCount() === 0 &&
            concSyncB.getSnapshot().inFlightRequestCount === 0,
          5000,
          "concurrent relay-slot writes acked",
        );
        await waitUntil(
          () => concDocA.stateHashHex() === concDocB.stateHashHex(),
          5000,
          "concurrent relay-slot replicas converge",
        );
      } finally {
        concSyncB.dispose();
        concDocB.free();
        concSyncA.dispose();
        concDocA.free();
      }

      // Verify pre-catch-up local edit ships under ephemeral actor BEFORE installing assignedActorIdHex (14f invariant!)
      const preEditInitialActor = randomNonZeroId16Hex();
      const preEditDoc = ArcaDocumentSession.create({
        documentIdHex: doc9b,
        scopeIdHex: scope9b,
        actorIdHex: preEditInitialActor,
      });
      const preEditSync = new ArcaRelaySyncSession({
        sessionIdHex: randomNonZeroId16Hex(),
        document: preEditDoc,
        ticket: ticket9b,
        deviceId: "irrumpe-api-pod",
      });
      try {
        // Local edit committed BEFORE connect() -> authored under preEditInitialActor
        preEditDoc.createRootText();
        assert.equal(preEditDoc.pendingOutboundChangeCount(), 1);
        await preEditSync.connect(relay.url);
        await waitUntil(
          () =>
            preEditDoc.pendingOutboundChangeCount() === 0 &&
            preEditSync.getSnapshot().inFlightRequestCount === 0 &&
            preEditDoc.ids.actorIdHex === slot0Actor,
          5000,
          "pre-catch-up edit flushed under ephemeral actor and then slot0Actor installed",
        );
        // Subsequent edit runs cleanly under slot0Actor
        preEditDoc.insertText(textId9b, 0, "P");
        await waitUntil(
          () =>
            preEditDoc.pendingOutboundChangeCount() === 0 &&
            preEditSync.getSnapshot().inFlightRequestCount === 0,
          5000,
          "post-quiescent slot0 write acked",
        );

        const cov = extractSnapshotCoverage(preEditDoc.snapshot().snapshotBlobBytes);
        assert.equal(
          cov.quarantinedHex.size,
          0,
          "relay-managed embedded slots must produce 0 quarantined changes (0 ActorFork)",
        );
        // Exactly 3 actors total: slot0 (reused across 8+ reconnects), slot1 (concurrent pod), and 1 preEdit ephemeral
        assert.equal(preEditDoc.versionSummary().actorMax.length, 3);
      } finally {
        preEditSync.dispose();
        preEditDoc.free();
      }
    } finally {
      await relay.close();
    }
  });

  test("Wave C Item 9(b) regression: disconnect while interactive transaction is open on relay-assigned slot defers rotation until tx closes/aborts with 0 ActorFork", async () => {
    const secret = "arcanine-irrumpe-wavec-item9b-opentx-secret-32b";
    const envVar = "ARCA9_IRRUMPE_WAVEC_ITEM9B_OPENTX_SECRET";
    const nowSec = Math.floor(Date.now() / 1000);
    const docId = randomNonZeroId16Hex();
    const scopeId = randomNonZeroId16Hex();
    const ticket = mintTestRoomTicketHs256(secret, {
      sub: "service-opentx-pod",
      doc: docId,
      scope: scopeId,
      perms: ["read", "write"],
      exp: nowSec + 600,
    });
    const relay = await startLiveRelayServer(
      [
        "--multi-room",
        "--require-auth",
        "--auth-hs256-secret-env",
        envVar,
      ],
      { [envVar]: secret },
    );

    const docA = ArcaDocumentSession.create({
      documentIdHex: docId,
      scopeIdHex: scopeId,
      actorIdHex: randomNonZeroId16Hex(),
    });
    const syncA = new ArcaRelaySyncSession({
      sessionIdHex: randomNonZeroId16Hex(),
      document: docA,
      ticket,
      deviceId: "irrumpe-opentx-pod",
    });
    const docB = ArcaDocumentSession.create({
      documentIdHex: docId,
      scopeIdHex: scopeId,
      actorIdHex: randomNonZeroId16Hex(),
    });
    const syncB = new ArcaRelaySyncSession({
      sessionIdHex: randomNonZeroId16Hex(),
      document: docB,
      ticket,
      deviceId: "irrumpe-opentx-pod",
    });
    const docC = ArcaDocumentSession.create({
      documentIdHex: docId,
      scopeIdHex: scopeId,
      actorIdHex: randomNonZeroId16Hex(),
    });
    const syncC = new ArcaRelaySyncSession({
      sessionIdHex: randomNonZeroId16Hex(),
      document: docC,
      ticket,
      deviceId: "irrumpe-opentx-pod",
    });

    try {
      // 1. Pod A connects and receives exclusive relay slot 0 (A0).
      const snapA = await syncA.connect(relay.url);
      const slot0Actor = snapA.assignedActorIdHex;
      assert.ok(slot0Actor !== null, "expected relay-assigned slot 0 actor");
      assert.equal(docA.ids.actorIdHex, slot0Actor);

      const textId = docA.createRootText().created[0]!.idHex;
      await waitUntil(
        () =>
          docA.pendingOutboundChangeCount() === 0 &&
          syncA.getSnapshot().inFlightRequestCount === 0,
        5000,
        "Pod A initial root text acked",
      );

      // 2. Open an interactive transaction on Pod A while holding slot 0, then disconnect!
      const txAbort = docA.beginTransaction();
      syncA.disconnect();
      assert.equal(
        docA.ids.actorIdHex,
        slot0Actor,
        "cannot rotate while interactive tx is still open",
      );

      // 3. Abort the open transaction -> deferred rotation MUST fire immediately on openTxCount === 0!
      docA.abortTransaction(txAbort);
      assert.notEqual(
        docA.ids.actorIdHex,
        slot0Actor,
        "aborting open tx after disconnect must immediately rotate away from released relay slot A0",
      );
      const rotatedActorA = docA.ids.actorIdHex;

      // 4. Pod B connects with the SAME deviceId -> acquires released slot 0 (A0) and writes under A0.
      const snapB = await syncB.connect(relay.url);
      assert.equal(snapB.assignedActorIdHex, slot0Actor);
      assert.equal(docB.ids.actorIdHex, slot0Actor);
      docB.insertText(textId, 0, "B-slot0|");
      await waitUntil(
        () =>
          docB.pendingOutboundChangeCount() === 0 &&
          syncB.getSnapshot().inFlightRequestCount === 0,
        5000,
        "Pod B slot 0 write acked",
      );

      // 5. Offline Pod A commits under its fresh rotated ephemeral actor (NOT A0) and reconnects.
      docA.insertText(textId, 0, "A-offline|");
      assert.equal(docA.ids.actorIdHex, rotatedActorA);
      await syncA.connect(relay.url);
      await waitUntil(
        () =>
          docA.pendingOutboundChangeCount() === 0 &&
          syncA.getSnapshot().inFlightRequestCount === 0 &&
          docA.stateHashHex() === docB.stateHashHex(),
        5000,
        "Pod A and Pod B converge with zero ActorFork",
      );
      const visibleAfterAbort = docA.visibleText(textId);
      assert.ok(visibleAfterAbort.includes("B-slot0|"));
      assert.ok(visibleAfterAbort.includes("A-offline|"));
      assert.equal(
        extractSnapshotCoverage(docA.snapshot().snapshotBlobBytes).quarantinedHex
          .size,
        0,
        "deferred rotation on tx abort must yield 0 quarantined changes (0 ActorFork)",
      );

      // 6. Subcase: disconnect while tx is open, then COMMIT tx -> must rotate away from A0 immediately
      // so subsequent offline commits use a fresh ephemeral actor (not A0).
      syncA.disconnect();
      syncB.disconnect();
      const snapC = await syncC.connect(relay.url);
      assert.equal(snapC.assignedActorIdHex, slot0Actor);
      assert.equal(docC.ids.actorIdHex, slot0Actor);

      const txCommit = docC.beginTransaction();
      docC.executeCommand(txCommit, {
        kind: "insertText",
        textIdHex: textId,
        scalarIndex: 0,
        text: "C-intx|",
      });
      syncC.disconnect();
      docC.commitTransaction(txCommit);
      assert.notEqual(
        docC.ids.actorIdHex,
        slot0Actor,
        "committing open tx after disconnect must immediately rotate away from released relay slot A0",
      );
      docC.insertText(textId, 0, "C-post-commit-offline|");
      await syncC.connect(relay.url);
      await waitUntil(
        () =>
          docC.pendingOutboundChangeCount() === 0 &&
          syncC.getSnapshot().inFlightRequestCount === 0,
        5000,
        "Pod C post-commit offline edit acked",
      );
      assert.equal(
        extractSnapshotCoverage(docC.snapshot().snapshotBlobBytes).quarantinedHex
          .size,
        0,
        "deferred rotation on tx commit must yield 0 quarantined changes",
      );
    } finally {
      syncC.dispose();
      docC.free();
      syncB.dispose();
      docB.free();
      syncA.dispose();
      docA.free();
      await relay.close();
    }
  });

  test("Wave C Item 10 (reads-writes/p6 & p7): embedded tombstoneSubtreeChunked succeeds >4,096 live components; 1,000-child tombstone budget has no 14x overestimate & exactBudgetReport matches snapshot()", async () => {
    const buildSection = (s: ArcaDocumentSession, kids: number): string => {
      const defCallout = resolveDefinition(s.registryKeys(), "core.callout", 1);
      const defPara = resolveDefinition(s.registryKeys(), "core.paragraph", 1);
      const tx = s.beginTransaction(false);
      const rc = s.executeHostCommand(
        tx,
        encodeHostStep({
          kind: "createComponent",
          definition: defCallout,
          initialFields: [],
          references: [],
        }),
      );
      const callout = rc.created.find((c) => c.kind === "component")!.idHex;
      s.executeHostCommand(
        tx,
        encodeHostStep({
          kind: "attachComponent",
          componentIdHex: callout,
          target: { kind: "scopeRoot" },
          before: { kind: "start" },
          after: { kind: "end" },
        }),
      );
      let last: string | null = null;
      for (let i = 0; i < kids; i += 1) {
        const r = s.executeHostCommand(
          tx,
          encodeHostStep({
            kind: "createComponent",
            definition: defPara,
            initialFields: [],
            references: [],
          }),
        );
        const comp = r.created.find((c) => c.kind === "component")!.idHex;
        s.executeHostCommand(
          tx,
          encodeHostStep({
            kind: "attachComponent",
            componentIdHex: comp,
            target: { kind: "slot", parentIdHex: callout, slot: "content" },
            before:
              last === null
                ? { kind: "start" }
                : { kind: "component", componentIdHex: last },
            after: { kind: "end" },
          }),
        );
        last = comp;
      }
      const committed = s.commitTransactionChunked(tx);
      return committed.created.filter((c) => c.kind === "component")[0]!.idHex;
    };

    // --- Part A: 5,000 children (>4,096 single-change cap) -> tombstoneSubtreeChunked succeeds ---
    const bigSession = ArcaDocumentSession.create({
      documentIdHex: randomNonZeroId16Hex(),
      scopeIdHex: randomNonZeroId16Hex(),
      actorIdHex: randomNonZeroId16Hex(),
    });
    try {
      const calloutId = buildSection(bigSession, 5000);
      assert.equal(bigSession.budgetUsage().liveComponents, 5001);

      // Single-change tombstoneSubtree stays single-commit and rejects >4,096 ops cleanly
      assert.throws(
        () => bigSession.tombstoneSubtree(calloutId, false),
        (err: unknown) => isArcaError(err) && err.code === "LimitExceeded",
      );
      assert.equal(bigSession.budgetUsage().liveComponents, 5001);

      // tombstoneSubtreeChunked succeeds across multiple arcanine.atomic-group.v1 changes!
      const chunkedRes = bigSession.tombstoneSubtreeChunked(calloutId, true);
      assert.ok(
        chunkedRes.outboundChanges.length >= 2,
        `expected >=2 chunked changes for 5,001 tombstones, got ${chunkedRes.outboundChanges.length}`,
      );
      assert.equal(bigSession.rootChildren().length, 0);
      assert.equal(bigSession.budgetUsage().liveComponents, 0);
      assert.equal(bigSession.budgetUsage().tombstonedComponents, 5001);
    } finally {
      bigSession.free();
    }

    // --- Part B: 1,000-child tombstone budget bound (no 14x quadratic overestimate) + exactBudgetReport ---
    const budgetSession = ArcaDocumentSession.create({
      documentIdHex: randomNonZeroId16Hex(),
      scopeIdHex: randomNonZeroId16Hex(),
      actorIdHex: randomNonZeroId16Hex(),
    });
    try {
      const calloutId = buildSection(budgetSession, 1000);
      budgetSession.tombstoneSubtree(calloutId, false);

      // Before snapshot() or exact walk, default checkedBudgetReport stays O(1) below 80% warning threshold!
      const estimatedAfter = Number(budgetSession.budgetUsage().bytesUpper);
      const fastChecked = budgetSession.checkedBudgetReport();
      assert.equal(fastChecked.exact, false);

      // exactBudgetReport() forces an exact full walk BEFORE snapshot() is ever called
      const exact1 = budgetSession.exactBudgetReport();
      assert.equal(exact1.exact, true);
      assert.ok(exact1.metrics.every((m) => m.exact));
      const snapMetric1 = exact1.metrics.find((m) => m.kind === "max_snapshot_bytes");
      assert.ok(snapMetric1 !== undefined);

      // Real snapshot byte length must match exactBudgetReport() and confirm no 14x PlacementTouch overestimate
      const realSnapBytes = budgetSession.snapshot().snapshotBlobBytes.byteLength;
      assert.equal(snapMetric1.used, BigInt(realSnapBytes));
      assert.ok(
        estimatedAfter < realSnapBytes * 4,
        `PlacementTouch O(N) fix must eliminate 14x overestimate: estimated=${estimatedAfter}, real=${realSnapBytes}`,
      );

      // Author one more edit so upper bound becomes dirty again, then verify checkedBudgetReport({ exact: true })!
      budgetSession.createParagraph(0);
      assert.equal(budgetSession.checkedBudgetReport().exact, false);
      const exact2 = budgetSession.checkedBudgetReport({ exact: true });
      assert.equal(exact2.exact, true);
      assert.ok(exact2.metrics.every((m) => m.exact));
      const snapMetric2 = exact2.metrics.find((m) => m.kind === "max_snapshot_bytes");
      assert.ok(snapMetric2 !== undefined);
      assert.equal(
        snapMetric2.used,
        BigInt(budgetSession.snapshot().snapshotBlobBytes.byteLength),
      );
    } finally {
      budgetSession.free();
    }

    // --- Part C: Worker client exposes tombstoneSubtreeChunked & exactBudgetReport ---
    const worker = new ArcaWorkerRuntimeClient();
    const rtId = "wavec-item10-worker";
    try {
      const wasmBytes = new Uint8Array(
        readFileSync(join(__dirname, "../dist/collab_wasm_bg.wasm")),
      );
      await worker.initSync(wasmBytes);
      await worker.create(rtId, {
        documentIdHex: randomNonZeroId16Hex(),
        scopeIdHex: randomNonZeroId16Hex(),
        actorIdHex: randomNonZeroId16Hex(),
      });
      // Establish initial exact baseline before authoring mutations.
      assert.equal((await worker.checkedBudgetReport(rtId)).exact, true);
      const keys = decodeRegistryKeys(await worker.registryKeysBytes(rtId));
      const pRes = await worker.transactHostCommandDeferredHash(
        rtId,
        true,
        encodeHostStep(createParagraphStep(keys)),
      );
      const pid = pRes.created.find((c) => c.kind === "component")!.idHex;
      const tRes = await worker.tombstoneSubtreeChunkedDeferredHash(rtId, pid, true);
      assert.equal(tRes.outboundChanges.length, 1);
      assert.equal((await worker.checkedBudgetReport(rtId)).exact, false);
      const wExact1 = await worker.exactBudgetReport(rtId);
      assert.equal(wExact1.exact, true);
      const p2Res = await worker.transactHostCommandDeferredHash(
        rtId,
        true,
        encodeHostStep(createParagraphStep(keys)),
      );
      const pid2 = p2Res.created.find((c) => c.kind === "component")!.idHex;
      assert.equal((await worker.checkedBudgetReport(rtId)).exact, false);
      const wExact2 = await worker.checkedBudgetReport(rtId, { exact: true });
      assert.equal(wExact2.exact, true);
      const tRes2 = await worker.tombstoneSubtreeChunked(rtId, pid2, true);
      assert.equal(tRes2.outboundChanges.length, 1);
      await worker.freeRuntime(rtId);
    } finally {
      await worker.close();
    }
  });

  test("Wave C Item 11 (relay-ops/p3b, p3c, p3d): live SIGTERM under pipelined backlog delivers WS Close 1001 (not 1006), and --shutdown-timeout-secs 1 exits bounded under heavy blocking commit", async () => {
    const startRelayProc = (
      args: readonly string[],
      envOverrides?: Readonly<Record<string, string>>,
    ): Promise<{
      readonly url: string;
      readonly child: ChildProcess;
      readonly exited: Promise<{ readonly code: number | null; readonly signal: NodeJS.Signals | null; readonly exitedAtMs: number }>;
      readonly close: () => Promise<void>;
    }> => {
      const binPath = resolveRelayBinaryPath();
      return new Promise((resolve, reject) => {
        const child = spawn(binPath, ["--bind", "127.0.0.1:0", ...args], {
          stdio: ["ignore", "pipe", "pipe"],
          env: envOverrides ? { ...process.env, ...envOverrides } : process.env,
        });
        let stdoutBuf = "";
        let stderrBuf = "";
        let settled = false;
        let resolveExited!: (v: { readonly code: number | null; readonly signal: NodeJS.Signals | null; readonly exitedAtMs: number }) => void;
        const exited = new Promise<{ readonly code: number | null; readonly signal: NodeJS.Signals | null; readonly exitedAtMs: number }>((res) => {
          resolveExited = res;
        });
        const close = (): Promise<void> =>
          new Promise((res) => {
            if (child.exitCode !== null || child.signalCode !== null) {
              res();
              return;
            }
            child.once("exit", () => res());
            child.kill("SIGKILL");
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
                resolve({ url: wsUrl, child, exited, close });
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
        child.once("exit", (code, signal) => {
          resolveExited({ code, signal, exitedAtMs: Date.now() });
          if (!settled) {
            settled = true;
            reject(
              new Error(`arca9-relay exited early (${String(code)}/${String(signal)}): ${stderrBuf}`),
            );
          }
        });
      });
    };

    // Minimal raw-TCP RFC 6455 client (matching p3c-rawws-reset.mts) so kernel-level Close 1001 vs RST/1006 is directly observed
    class RawTcpWs implements WebSocketLike {
      binaryType = "arraybuffer";
      readyState = 0;
      private readonly listeners: Record<string, ((e: unknown) => void)[]> = {};
      private buf: Buffer = Buffer.alloc(0);
      private upgraded = false;
      private closed = false;
      private readonly sock: Socket;
      readonly observedCloseFrames: number[] = [];
      readonly observedWireTypes: ArcaWireFrameType[] = [];
      closeEvent: { readonly code: number; readonly wasClean: boolean } | null = null;

      constructor(url: string, protocols: readonly string[]) {
        const port = Number(new URL(url.replace(/^ws:/, "http:")).port);
        this.sock = createConnection({ host: "127.0.0.1", port });
        this.sock.on("connect", () => {
          const protoHeader =
            protocols.length > 0
              ? `Sec-WebSocket-Protocol: ${protocols.join(", ")}\r\n`
              : "";
          this.sock.write(
            `GET / HTTP/1.1\r\nHost: 127.0.0.1:${port}\r\nConnection: Upgrade\r\nUpgrade: websocket\r\nSec-WebSocket-Version: 13\r\nSec-WebSocket-Key: ${randomBytes(16).toString("base64")}\r\n${protoHeader}\r\n`,
          );
        });
        this.sock.on("data", (d: Buffer) => {
          this.buf = Buffer.concat([this.buf, d]);
          this.pump();
        });
        this.sock.on("error", () => {
          this.finish(1006, false);
        });
        this.sock.on("close", () => {
          this.finish(1006, false);
        });
      }

      private emit(type: string, ev: unknown): void {
        for (const l of this.listeners[type] ?? []) {
          l(ev);
        }
      }

      addEventListener(
        type: "open" | "message" | "error" | "close",
        listener: (event: unknown) => void,
      ): void {
        (this.listeners[type] ??= []).push(listener);
      }

      removeEventListener(
        type: "open" | "message" | "error" | "close",
        listener: (event: unknown) => void,
      ): void {
        this.listeners[type] = (this.listeners[type] ?? []).filter(
          (l) => l !== listener,
        );
      }

      private finish(code: number, wasClean: boolean): void {
        if (this.closed) {
          return;
        }
        this.closed = true;
        this.readyState = 3;
        this.closeEvent = { code, wasClean };
        this.emit("close", { code, reason: "", wasClean });
      }

      private pump(): void {
        if (!this.upgraded) {
          const idx = this.buf.indexOf("\r\n\r\n");
          if (idx < 0) {
            return;
          }
          this.buf = this.buf.subarray(idx + 4);
          this.upgraded = true;
          this.readyState = 1;
          this.emit("open", {});
        }
        for (;;) {
          if (this.buf.length < 2) {
            return;
          }
          const op = this.buf[0]! & 0x0f;
          let len = this.buf[1]! & 0x7f;
          let off = 2;
          if (len === 126) {
            if (this.buf.length < 4) {
              return;
            }
            len = this.buf.readUInt16BE(2);
            off = 4;
          } else if (len === 127) {
            if (this.buf.length < 10) {
              return;
            }
            len = Number(this.buf.readBigUInt64BE(2));
            off = 10;
          }
          if (this.buf.length < off + len) {
            return;
          }
          const payload = this.buf.subarray(off, off + len);
          this.buf = this.buf.subarray(off + len);
          if (op === 2) {
            const copy = new Uint8Array(payload);
            try {
              this.observedWireTypes.push(decodeWireFrame(copy).frameType);
            } catch {
              // ignore
            }
            this.emit("message", { data: copy });
          } else if (op === 8) {
            const code = payload.length >= 2 ? payload.readUInt16BE(0) : 1005;
            this.observedCloseFrames.push(code);
            this.sendRaw(8, payload.subarray(0, 2));
            this.finish(code, true);
          } else if (op === 9) {
            this.sendRaw(10, payload);
          }
        }
      }

      private sendRaw(op: number, data: Uint8Array): void {
        const mask = randomBytes(4);
        const n = data.length;
        let head: Buffer;
        if (n < 126) {
          head = Buffer.from([0x80 | op, 0x80 | n]);
        } else if (n < 65536) {
          head = Buffer.from([0x80 | op, 0x80 | 126, n >> 8, n & 0xff]);
        } else {
          head = Buffer.alloc(10);
          head[0] = 0x80 | op;
          head[1] = 0x80 | 127;
          head.writeBigUInt64BE(BigInt(n), 2);
        }
        const body = Buffer.from(data);
        for (let i = 0; i < body.length; i += 1) {
          body[i] = body[i]! ^ mask[i % 4]!;
        }
        if (!this.sock.destroyed) {
          this.sock.write(Buffer.concat([head, mask, body]));
        }
      }

      send(data: Uint8Array | ArrayBuffer): void {
        this.sendRaw(2, data instanceof ArrayBuffer ? new Uint8Array(data) : data);
      }

      close(): void {
        try {
          this.sendRaw(8, Buffer.from([0x03, 0xe8]));
        } catch {
          // socket already gone
        }
      }
    }

    const secret = "arcanine-irrumpe-wavec-item11-hs256-secret-32b-min";
    const envVar = "ARCA9_IRRUMPE_WAVEC_ITEM11_SECRET";
    const nowSec = Math.floor(Date.now() / 1000);

    // --- Part A (p3b / p3c): SIGTERM under pipelined write burst delivers WS Close 1001 (not 1006) ---
    for (let trial = 0; trial < 3; trial += 1) {
      const docId = randomNonZeroId16Hex();
      const scopeId = randomNonZeroId16Hex();
      const ticket = mintTestRoomTicketHs256(secret, {
        sub: `p3c-${trial}`,
        doc: docId,
        scope: scopeId,
        perms: ["read", "write"],
        exp: nowSec + 600,
      });
      const proc = await startRelayProc(
        [
          "--multi-room",
          "--require-auth",
          "--auth-hs256-secret-env",
          envVar,
        ],
        { [envVar]: secret },
      );
      let rawWs: RawTcpWs | null = null;
      const client = new ArcaThinClient({
        documentIdHex: docId,
        scopeIdHex: scopeId,
        ticket,
        webSocketFactory: (url, protocols) => {
          rawWs = new RawTcpWs(url, protocols ?? []);
          return rawWs;
        },
      });
      try {
        const snap = await client.connect(proc.url);
        const pendingWrites: Promise<unknown>[] = [];
        for (let i = 0; i < 80; i += 1) {
          pendingWrites.push(
            client
              .executeStep(createParagraphStep(snap.registryKeys))
              .catch(() => null),
          );
        }
        await new Promise<void>((r) => setTimeout(r, 8));
        proc.child.kill("SIGTERM");
        const exitInfo = await Promise.race([
          proc.exited,
          new Promise<null>((r) => setTimeout(() => r(null), 15_000)),
        ]);
        assert.ok(exitInfo !== null, `trial ${trial}: relay must exit after SIGTERM`);
        assert.equal(exitInfo.code, 0, `trial ${trial}: relay must exit cleanly with code 0`);
        await waitUntil(
          () => rawWs !== null && rawWs.closeEvent !== null,
          3000,
          `trial ${trial} close event`,
        );
        await Promise.allSettled(pendingWrites);
        assert.ok(
          rawWs!.observedWireTypes.includes(ArcaWireFrameType.Close),
          `trial ${trial}: client must receive protocol Close (13) frame before teardown`,
        );
        assert.equal(
          rawWs!.closeEvent!.code,
          1001,
          `trial ${trial}: client must receive WS Close 1001 Going Away (not 1006 RST), got ${rawWs!.closeEvent!.code}`,
        );
        assert.equal(rawWs!.closeEvent!.wasClean, true);
      } finally {
        client.dispose();
        await proc.close();
      }
    }

    // --- Part B (p3d): --shutdown-timeout-secs 1 exits cleanly bounded near 1s under heavy blocking commit ---
    {
      const docId = randomNonZeroId16Hex();
      const scopeId = randomNonZeroId16Hex();
      const ticket = mintTestRoomTicketHs256(secret, {
        sub: "p3d-heavy",
        doc: docId,
        scope: scopeId,
        perms: ["read", "write"],
        exp: nowSec + 600,
      });
      const proc = await startRelayProc(
        [
          "--multi-room",
          "--require-auth",
          "--auth-hs256-secret-env",
          envVar,
          "--shutdown-timeout-secs",
          "1",
        ],
        { [envVar]: secret },
      );
      const client = new ArcaThinClient({
        documentIdHex: docId,
        scopeIdHex: scopeId,
        ticket,
      });
      try {
        const snap = await client.connect(proc.url);
        const steps = Array.from({ length: 3000 }, () =>
          createParagraphStep(snap.registryKeys),
        );
        const txPromise = client.executeTransaction(steps).catch(() => null);
        await new Promise<void>((r) => setTimeout(r, 25));
        const sigtermAt = Date.now();
        proc.child.kill("SIGTERM");
        const exitInfo = await Promise.race([
          proc.exited,
          new Promise<null>((r) => setTimeout(() => r(null), 10_000)),
        ]);
        assert.ok(
          exitInfo !== null,
          "relay with --shutdown-timeout-secs 1 must exit within bounded timeout",
        );
        assert.equal(
          exitInfo.signal,
          null,
          `--shutdown-timeout-secs 1 must exit cleanly without signal, got signal=${exitInfo.signal}`,
        );
        assert.ok(
          exitInfo.code === 0 || exitInfo.code === 1,
          `--shutdown-timeout-secs 1 must exit with code 0 or 1, got code=${exitInfo.code}`,
        );
        const elapsedMs = exitInfo.exitedAtMs - sigtermAt;
        assert.ok(
          elapsedMs < 3500,
          `--shutdown-timeout-secs 1 must exit bounded near 1s (not hang behind blocking commit), took ${elapsedMs}ms`,
        );
        await Promise.race([
          txPromise,
          new Promise<void>((r) => setTimeout(r, 500)),
        ]);
      } finally {
        client.dispose();
        await proc.close();
      }
    }
  });

  test("Wave C Item 12 (feed-checkpoints/06): subscribeFeed on an already-sealed scope delivers unsolicited ScopeLineage with successorIdMap after replay drains via snapshot.lineage and onLineage", async () => {
    const docId = randomNonZeroId16Hex();
    const s1 = randomNonZeroId16Hex();
    const s2 = randomNonZeroId16Hex();
    const secret = "arcanine-irrumpe-wavec-item12-hs256-secret-32b-min";
    const envVar = "ARCA9_IRRUMPE_WAVEC_ITEM12_SECRET";
    const nowSec = Math.floor(Date.now() / 1000);
    const tk = (sub: string, perms: readonly string[], scope = s1) =>
      mintTestRoomTicketHs256(secret, {
        sub,
        doc: docId,
        scope,
        perms,
        exp: nowSec + 600,
      });

    const relay = await startLiveRelayServer(
      [
        "--multi-room",
        "--require-auth",
        "--auth-hs256-secret-env",
        envVar,
      ],
      { [envVar]: secret },
    );

    const admin = new ArcaThinClient({
      documentIdHex: docId,
      scopeIdHex: s1,
      ticket: tk("admin", ["read", "write", "seal", "structural"]),
    });
    const lateThin = new ArcaThinClient({
      documentIdHex: docId,
      scopeIdHex: s1,
      ticket: tk("late-thin-indexer", ["read"]),
    });
    const lateEmbDoc = ArcaDocumentSession.create({
      documentIdHex: docId,
      scopeIdHex: s1,
      actorIdHex: randomNonZeroId16Hex(),
    });
    const lateEmb = new ArcaRelaySyncSession({
      sessionIdHex: randomNonZeroId16Hex(),
      document: lateEmbDoc,
      ticket: tk("late-emb-indexer", ["read"]),
    });
    const throwIsoThin = new ArcaThinClient({
      documentIdHex: docId,
      scopeIdHex: s1,
      ticket: tk("throw-iso-indexer", ["read"]),
    });

    try {
      await admin.connect(relay.url);
      const pRes = await admin.executeStep(
        createParagraphStep(admin.getSnapshot().registryKeys),
      );
      const paraId = pRes.created.find((c) => c.kind === "component")!.idHex;
      const textId = pRes.created.find((c) => c.kind === "text")!.idHex;
      const nb = blockNeighbors([], 0);
      await admin.executeStep(attachToScopeRootStep(paraId, nb.before, nb.after));
      await admin.executeStep({
        kind: "insertText",
        textIdHex: textId,
        scalarIndex: 0,
        text: "v1-content",
      });
      const ckpt = await admin.createCheckpoint("v1");
      await admin.executeStep({
        kind: "insertText",
        textIdHex: textId,
        scalarIndex: 10,
        text: "-before-seal",
      });

      // Seal s1 -> s2 BEFORE late feed consumers connect!
      const sealed = await admin.sealFromCheckpoint(ckpt.checkpointIdHex, docId, s2);
      assert.ok(sealed.seal !== null && sealed.successorIdMap != null);

      // 1. Late ArcaThinClient subscribes to feed on the already-sealed scope
      await lateThin.connect(relay.url);
      assert.equal(lateThin.getSnapshot().lineage, null);
      const thinEntries: ArcaFeedEntry[] = [];
      const thinLineages: ArcaScopeLineage[] = [];
      const thinSub = await lateThin.subscribeFeed({
        afterCursor: 0,
        mode: "changes",
        onBatch: (batch) => thinEntries.push(...batch.entries),
        onLineage: (lin) => thinLineages.push(lin),
      });
      assert.equal(thinSub.status, "caughtUp");
      assert.equal(thinEntries.length, 4);
      await waitUntil(
        () =>
          thinLineages.length === 1 &&
          lateThin.getSnapshot().lineage?.seal !== null,
        5000,
        "late thin subscribeFeed unsolicited ScopeLineage",
      );
      assert.equal(thinLineages[0]!.seal?.successorScopeIdHex, s2);
      assert.ok(thinLineages[0]!.successorIdMap != null);
      assert.equal(
        thinLineages[0]!.successorIdMap.components.get(paraId),
        sealed.successorIdMap.components.get(paraId),
      );
      assert.equal(lateThin.getSnapshot().lineage?.seal?.successorScopeIdHex, s2);
      assert.ok(lateThin.getSnapshot().lineage?.successorIdMap != null);

      // 2. Late embedded ArcaRelaySyncSession subscribes to feed on the already-sealed scope
      await lateEmb.connect(relay.url);
      const embEntries: ArcaFeedEntry[] = [];
      const embLineages: ArcaScopeLineage[] = [];
      const embSub = await lateEmb.subscribeFeed({
        afterCursor: 0,
        mode: "changes",
        onBatch: (batch) => embEntries.push(...batch.entries),
        onLineage: (lin) => embLineages.push(lin),
      });
      assert.equal(embSub.status, "caughtUp");
      assert.equal(embEntries.length, 4);
      await waitUntil(
        () =>
          embLineages.length === 1 &&
          lateEmb.getSnapshot().lineage?.seal !== null,
        5000,
        "late embedded subscribeFeed unsolicited ScopeLineage",
      );
      assert.equal(embLineages[0]!.seal?.successorScopeIdHex, s2);
      assert.ok(embLineages[0]!.successorIdMap != null);
      assert.equal(lateEmb.getSnapshot().lineage?.seal?.successorScopeIdHex, s2);

      // 3. Throwing inside onLineage NEVER tears down the WebSocket!
      await throwIsoThin.connect(relay.url);
      let threwCount = 0;
      await throwIsoThin.subscribeFeed({
        afterCursor: 0,
        mode: "metadata-only",
        onBatch: () => {},
        onLineage: () => {
          threwCount += 1;
          throw new Error("boom-on-lineage");
        },
      });
      await waitUntil(
        () => threwCount === 1 && throwIsoThin.getSnapshot().lineage?.seal !== null,
        5000,
        "onLineage throw invoked",
      );
      assert.equal(
        throwIsoThin.getSnapshot().status,
        "connected",
        "callback throw inside onLineage must never disconnect the socket",
      );
      // Socket still handles requests cleanly after onLineage throw
      const listedAfterThrow = await throwIsoThin.listCheckpoints();
      assert.equal(listedAfterThrow.length, 1);
    } finally {
      throwIsoThin.dispose();
      lateEmb.dispose();
      lateEmbDoc.free();
      lateThin.dispose();
      admin.dispose();
      await relay.close();
    }
  });

  test("Wave C Item 13 (policy/06-neighbors.mjs): createParagraph(0) & createHeading(1, 0) on section-only root resolve (Start, Component(sectionId)) and pass leading-area scope_policy while (Start, Start) is rejected with InvalidRange", () => {
    const session = ArcaDocumentSession.create({
      documentIdHex: randomNonZeroId16Hex(),
      scopeIdHex: randomNonZeroId16Hex(),
      actorIdHex: randomNonZeroId16Hex(),
    });
    try {
      session.setAuthoringPrivileges(true);
      session.transactHostCommand(
        false,
        encodeHostStep({
          kind: "appendRegistryDefinitions",
          definitions: [manifestJsonToCborValue(sectionManifest(true))],
        }),
      );
      const sectionKey = { typeId: "com.irrumpe.section", schemaVersion: 1 };
      const headingKey = { typeId: "core.heading", schemaVersion: 1 };
      const paragraphKey = { typeId: "core.paragraph", schemaVersion: 1 };
      const lanePolicy: ScopePolicyV1Input = {
        scopeRoot: {
          allowedDefinitions: [sectionKey],
          leading: {
            entries: [
              { definition: headingKey, fieldEquals: { level: Cbor.int(1) } },
              { definition: paragraphKey, emptyTexts: ["text"] },
            ],
            max: 16,
          },
        },
        protectedDefinitions: [
          {
            definition: sectionKey,
            protectedActions: [
              "create",
              "attach",
              "move",
              "detach",
              "tombstone",
              "restore",
              "set_field",
            ],
          },
        ],
      };
      session.setScopePolicy(lanePolicy, false);

      // Attach one com.irrumpe.section@1 at root: rootChildren() = [sectionId], textBlockOrder() = []!
      const secCreate = session.transactHostCommand(
        false,
        encodeHostStep({
          kind: "createComponent",
          definition: resolveDefinition(
            session.registryKeys(),
            "com.irrumpe.section",
            1,
          ),
          initialFields: [["section_key", Cbor.text("sec-a")]],
          references: [],
        }),
      );
      const sectionId = secCreate.created.find((c) => c.kind === "component")!.idHex;
      session.transactHostCommand(
        false,
        encodeHostStep(
          attachToScopeRootStep(sectionId, { kind: "start" }, { kind: "end" }),
        ),
      );
      assert.deepEqual(session.rootChildren(), [sectionId]);
      assert.deepEqual(session.textBlockOrder(), []);

      // Raw (Start, Start) is strictly rejected with InvalidRange per ADR-0027 §3.2 fix
      const orphanPara = session.transactHostCommand(
        false,
        encodeHostStep(createParagraphStep(session.registryKeys())),
      );
      const orphanId = orphanPara.created.find((c) => c.kind === "component")!.idHex;
      assert.throws(
        () =>
          session.transactHostCommand(
            false,
            encodeHostStep(
              attachToScopeRootStep(orphanId, { kind: "start" }, { kind: "start" }),
            ),
          ),
        (err: unknown) => isArcaError(err) && err.code === "InvalidRange",
      );
      session.transactHostCommand(
        false,
        encodeHostStep({ kind: "tombstoneComponent", componentIdHex: orphanId }),
      );

      // Non-structural editor creates empty paragraph & H1 at index 0 -> MUST resolve (Start, Component(sectionId)) and pass leading policy!
      session.setAuthoringPrivileges(false);
      const paraCommit = session.createParagraph(0);
      const paraId = paraCommit.created.find((c) => c.kind === "component")!.idHex;
      assert.deepEqual(session.rootChildren(), [paraId, sectionId]);

      const h1Commit = session.createHeading(1, 0);
      const h1Id = h1Commit.created.find((c) => c.kind === "component")!.idHex;
      assert.deepEqual(session.rootChildren(), [h1Id, paraId, sectionId]);

      // Multi-command open transaction also maintains blockOrderMirror seeded from rootChildren()
      const tx = session.beginTransaction(true);
      const r1 = session.executeCommand(tx, { kind: "createParagraph", blockIndex: 0 });
      const r2 = session.executeCommand(tx, {
        kind: "createHeading",
        level: 1,
        blockIndex: 0,
      });
      const txRes = session.commitTransaction(tx);
      const txParaId = r1.created.find((c) => c.kind === "component")!.idHex;
      const txH1Id = r2.created.find((c) => c.kind === "component")!.idHex;
      assert.ok(txRes.changeIdHex.length === 64);
      assert.deepEqual(session.rootChildren(), [
        txH1Id,
        txParaId,
        h1Id,
        paraId,
        sectionId,
      ]);
    } finally {
      session.free();
    }
  });

  test("Wave E Item 15(c) (reads-writes/p15-read-only-ticket.ts): read-only thin ticket completes all reads, rejects plain/conditional/multi-frame bulk AND undoMark non-terminally with Forbidden without Nack-storm teardown, and still serves readText", async () => {
    const secret = "wave-e-item15c-secret-0123456789abcdef";
    const docIdHex = randomNonZeroId16Hex();
    const scopeIdHex = "00000000000000000000000000000001";
    const exp = Math.floor(Date.now() / 1000) + 3600;
    const writeTicket = mintTestRoomTicketHs256(secret, {
      sub: "writer-p15",
      doc: docIdHex,
      scope: scopeIdHex,
      perms: ["read", "write", "presence"],
      exp,
    });
    const readTicket = mintTestRoomTicketHs256(secret, {
      sub: "reader-p15",
      doc: docIdHex,
      scope: scopeIdHex,
      perms: ["read"],
      exp,
    });

    const relay = await startLiveRelayServer(
      [
        "--document-id",
        docIdHex,
        "--scope-id",
        scopeIdHex,
        "--require-auth",
        "--auth-hs256-secret-env",
        "ARCA9_TEST_HS256",
      ],
      { ARCA9_TEST_HS256: secret },
    );

    const writer = new ArcaThinClient({
      documentIdHex: docIdHex,
      scopeIdHex,
      ticket: writeTicket,
      autoReconnect: false,
    });
    const reader = new ArcaThinClient({
      documentIdHex: docIdHex,
      scopeIdHex,
      ticket: readTicket,
      autoReconnect: false,
    });

    try {
      const writerSnap = await writer.connect(relay.url);
      const paraDef = resolveDefinition(writerSnap.registryKeys, "core.paragraph", 1);
      const created = await writer.executeStep({
        kind: "createComponent",
        definition: paraDef,
        initialFields: [],
        references: [],
      });
      const compIdHex = created.created.find((c) => c.kind === "component")!.idHex;
      const textIdHex = created.created.find((c) => c.kind === "text")!.idHex;
      await writer.executeStep(
        attachToScopeRootStep(compIdHex, { kind: "start" }, { kind: "end" }),
      );
      await writer.executeStep({
        kind: "insertText",
        textIdHex,
        scalarIndex: 0,
        text: "hello",
      });

      await reader.connect(relay.url);

      // 1. All 5 read surfaces succeed on a read-only ticket.
      const docView = await reader.readDocument({
        includeTexts: true,
        includeComments: false,
      });
      assert.ok(docView.components.length >= 1);
      const subtreeRes = await reader.readSubtreeWithHash(compIdHex);
      assert.equal(subtreeRes.subtreeHashHex.length, 64);
      const batchRes = await reader.readBatch([
        { kind: "component", componentIdHex: compIdHex },
      ]);
      assert.equal(batchRes.length, 1);
      const budgetRes = await reader.readBudgetReport();
      assert.ok(budgetRes.dimensions.length > 0);
      const diagRes = await reader.readPlacementDiagnostics();
      assert.ok(Array.isArray(diagRes));

      const expectNonTerminalForbidden = async (
        label: string,
        fn: () => Promise<unknown>,
      ): Promise<string> => {
        let caught: unknown = null;
        try {
          await fn();
        } catch (err) {
          caught = err;
        }
        assert.ok(caught !== null, `${label} must reject on read-only ticket`);
        const nackObj = (
          caught as { nack?: { code?: string; diagnostic?: string } }
        ).nack;
        const code = nackObj?.code ?? (isArcaError(caught) ? caught.code : undefined);
        assert.equal(
          code,
          "Forbidden",
          `${label} must reject with Forbidden, got: ${String(caught)}`,
        );
        assert.equal(
          reader.getSnapshot().status,
          "connected",
          `${label} must leave thin session connected`,
        );
        return nackObj?.diagnostic ?? String((caught as Error).message ?? caught);
      };

      // 2. Plain insertText -> non-terminal Forbidden.
      await expectNonTerminalForbidden("plain insertText", () =>
        reader.executeStep({
          kind: "insertText",
          textIdHex,
          scalarIndex: 0,
          text: "x",
        }),
      );

      // 3. Conditional tag 20 -> non-terminal Forbidden.
      await expectNonTerminalForbidden("conditional tag 20", () =>
        reader.executeConditionalTransaction(
          [preconditionSubtreeHashEquals(compIdHex, subtreeRes.subtreeHashHex)],
          [{ kind: "insertText", textIdHex, scalarIndex: 0, text: "x" }],
        ),
      );

      // 4. Pipelined 3-frame executeBulkCommand (Start + Chunk + Commit) -> non-terminal Forbidden.
      await expectNonTerminalForbidden("bulk command (3-frame)", () =>
        reader.executeBulkCommand(
          encodeHostTransaction([
            { kind: "insertText", textIdHex, scalarIndex: 0, text: "x" },
          ]),
        ),
      );

      // 5. Immediate undoMark right after 3-frame bulk command -> MUST receive its own real
      //    Forbidden error (NOT stale "bulk command" from trailing Nack) and stay connected!
      const undoDiag1 = await expectNonTerminalForbidden(
        "undoMark after 3-frame bulk",
        () => reader.undoMark(),
      );
      assert.equal(
        undoDiag1.toLowerCase().includes("bulk command"),
        false,
        `undoMark must not fail with stale bulk-command error, got: ${undoDiag1}`,
      );
      assert.ok(
        undoDiag1.includes("ticket lacks permission for command"),
        `undoMark must report command permission refusal, got: ${undoDiag1}`,
      );

      // 6. Larger multi-chunk executeBulkCommand (Start + 3 Chunks + Commit = 5 frames) followed
      //    immediately by undoMark -> trailing Nacks all dropped, session still connected!
      await expectNonTerminalForbidden("bulk command (multi-chunk 5-frame)", () =>
        reader.executeBulkCommand(
          encodeHostTransaction([
            {
              kind: "insertText",
              textIdHex,
              scalarIndex: 0,
              text: "z".repeat(3200),
            },
          ]),
          { chunkBytes: 1024 },
        ),
      );
      const undoDiag2 = await expectNonTerminalForbidden(
        "undoMark after multi-chunk bulk",
        () => reader.undoMark(),
      );
      assert.equal(
        undoDiag2.toLowerCase().includes("bulk command"),
        false,
        `undoMark after multi-chunk bulk must not fail with stale bulk error, got: ${undoDiag2}`,
      );

      // 7. Subsequent readText succeeds and text is unchanged!
      const textAfter = await reader.readText(textIdHex);
      assert.equal(textAfter.visible, "hello");
      assert.equal(reader.getSnapshot().status, "connected");
    } finally {
      reader.dispose();
      writer.dispose();
      await relay.close();
    }
  });

  test("Wave E Item 15(a): invalid custom manifests return structured failing rule name in both embedded WASM and live relay thin Nacks without echoing untrusted capability strings", async () => {
    const docIdHex = randomNonZeroId16Hex();
    const scopeIdHex = randomNonZeroId16Hex();

    // Manifest 1: unique_among_siblings on optional & mutable field.
    const badUniqueManifest: PlateJsonValue = {
      manifest_format: 1,
      type_id: "com.irrumpe.bad-unique",
      schema_version: 1,
      state_profile: "core.generic.v1",
      fields: {
        section_key: {
          kind: "profile_state",
          state_class: "replicated",
          required: false,
          immutable: false,
          unique_among_siblings: true,
          value_schema: { type: "text", max_bytes: 64 },
        },
      },
      slots: {},
      commands: [
        { name: "create", runtime_command: "CreateComponent", atomic: true },
        { name: "tombstone", runtime_command: "TombstoneComponent", atomic: true },
      ],
      anchors: [],
      capabilities: ["core.flow-block"],
      migration_policy: "explicit_only",
      root_placeable: true,
    };

    // Manifest 2: undeclared core.evil capability.
    const badCoreCapManifest: PlateJsonValue = {
      manifest_format: 1,
      type_id: "com.irrumpe.bad-cap",
      schema_version: 1,
      state_profile: "core.generic.v1",
      fields: {},
      slots: {},
      commands: [
        { name: "create", runtime_command: "CreateComponent", atomic: true },
        { name: "tombstone", runtime_command: "TombstoneComponent", atomic: true },
      ],
      anchors: [],
      capabilities: ["core.evil"],
      migration_policy: "explicit_only",
      root_placeable: true,
    };

    // Embedded WASM checks.
    const session = ArcaDocumentSession.create({
      documentIdHex: docIdHex,
      scopeIdHex,
      actorIdHex: randomNonZeroId16Hex(),
    });
    try {
      session.setAuthoringPrivileges(true);

      let uniqueErrMsg = "";
      try {
        session.transactHostCommand(
          false,
          encodeHostStep({
            kind: "appendRegistryDefinitions",
            definitions: [manifestJsonToCborValue(badUniqueManifest)],
          }),
        );
      } catch (err) {
        uniqueErrMsg = String((err as Error).message ?? err);
      }
      assert.ok(
        uniqueErrMsg.includes("reason=unique_among_siblings_requires_required_immutable;"),
        `embedded WASM must surface failing rule name, got: ${uniqueErrMsg}`,
      );
      assert.ok(
        uniqueErrMsg.includes("field=section_key;"),
        `embedded WASM must surface field=section_key;, got: ${uniqueErrMsg}`,
      );
      assert.equal(
        uniqueErrMsg.includes("reason=InvalidComponentDefinition;"),
        false,
        `embedded WASM must not fall back to bare InvalidComponentDefinition, got: ${uniqueErrMsg}`,
      );

      let capErrMsg = "";
      try {
        session.transactHostCommand(
          false,
          encodeHostStep({
            kind: "appendRegistryDefinitions",
            definitions: [manifestJsonToCborValue(badCoreCapManifest)],
          }),
        );
      } catch (err) {
        capErrMsg = String((err as Error).message ?? err);
      }
      assert.ok(
        capErrMsg.includes("reason=undeclared_core_capability;"),
        `embedded WASM must surface undeclared_core_capability, got: ${capErrMsg}`,
      );
      assert.equal(
        capErrMsg.includes("core.evil"),
        false,
        `embedded WASM must never echo raw untrusted capability strings, got: ${capErrMsg}`,
      );
    } finally {
      session.free();
    }

    // Live relay thin Nack checks.
    const relay = await startLiveRelayServer([
      "--document-id",
      docIdHex,
      "--scope-id",
      scopeIdHex,
    ]);
    const thin = new ArcaThinClient({
      documentIdHex: docIdHex,
      scopeIdHex,
      autoReconnect: false,
    });
    try {
      await thin.connect(relay.url);

      let relayUniqueDiag = "";
      try {
        await thin.executeStep({
          kind: "appendRegistryDefinitions",
          definitions: [manifestJsonToCborValue(badUniqueManifest)],
        });
      } catch (err) {
        relayUniqueDiag =
          (err as { nack?: { diagnostic?: string } }).nack?.diagnostic ??
          String((err as Error).message ?? err);
      }
      assert.ok(
        relayUniqueDiag.includes("reason=unique_among_siblings_requires_required_immutable;"),
        `relay Nack must surface failing rule name, got: ${relayUniqueDiag}`,
      );
      assert.ok(
        relayUniqueDiag.includes("field=section_key;"),
        `relay Nack must surface field=section_key;, got: ${relayUniqueDiag}`,
      );
      assert.equal(
        relayUniqueDiag.includes("reason=InvalidComponentDefinition;"),
        false,
      );

      let relayCapDiag = "";
      try {
        await thin.executeStep({
          kind: "appendRegistryDefinitions",
          definitions: [manifestJsonToCborValue(badCoreCapManifest)],
        });
      } catch (err) {
        relayCapDiag =
          (err as { nack?: { diagnostic?: string } }).nack?.diagnostic ??
          String((err as Error).message ?? err);
      }
      assert.ok(
        relayCapDiag.includes("reason=undeclared_core_capability;"),
        `relay Nack must surface undeclared_core_capability, got: ${relayCapDiag}`,
      );
      assert.equal(
        relayCapDiag.includes("core.evil"),
        false,
        `relay Nack must never echo raw untrusted capability strings, got: ${relayCapDiag}`,
      );
      assert.equal(thin.getSnapshot().status, "connected");
    } finally {
      thin.dispose();
      await relay.close();
    }
  });

  test("Wave E Item 15(b): disallowed mark and disallowed inline on an owned text field return component=, field=, and mark=/inline= in both embedded WASM and live relay thin Nacks", async () => {
    const docIdHex = randomNonZeroId16Hex();
    const scopeIdHex = randomNonZeroId16Hex();

    const restrictedTextManifest: PlateJsonValue = {
      manifest_format: 1,
      type_id: "com.irrumpe.strict-note",
      schema_version: 1,
      state_profile: "core.generic.v1",
      fields: {
        body: {
          kind: "owned_resource",
          state_class: "replicated",
          required: true,
          primitive: "RText",
          text_policy: "rich",
          allowed_marks: ["core.bold"],
          allowed_inlines: ["core.mention"],
        },
      },
      slots: {},
      commands: [
        { name: "create", runtime_command: "CreateComponent", atomic: true },
        { name: "attach", runtime_command: "AttachComponent", atomic: true },
        { name: "tombstone", runtime_command: "TombstoneComponent", atomic: true },
      ],
      anchors: [],
      capabilities: ["core.flow-block"],
      migration_policy: "explicit_only",
      root_placeable: true,
    };

    // Embedded WASM checks.
    const session = ArcaDocumentSession.create({
      documentIdHex: docIdHex,
      scopeIdHex,
      actorIdHex: randomNonZeroId16Hex(),
    });
    try {
      session.setAuthoringPrivileges(true);
      session.transactHostCommand(
        false,
        encodeHostStep({
          kind: "appendRegistryDefinitions",
          definitions: [manifestJsonToCborValue(restrictedTextManifest)],
        }),
      );
      const strictDef = resolveDefinition(
        session.registryKeys(),
        "com.irrumpe.strict-note",
        1,
      );
      const created = session.transactHostCommand(
        false,
        encodeHostStep({
          kind: "createComponent",
          definition: strictDef,
          initialFields: [],
          references: [],
        }),
      );
      const compIdHex = created.created.find((c) => c.kind === "component")!.idHex;
      const textIdHex = created.created.find((c) => c.kind === "text")!.idHex;
      session.transactHostCommand(
        false,
        encodeHostStep({
          kind: "insertText",
          textIdHex,
          scalarIndex: 0,
          text: "hello",
        }),
      );

      let embMarkErr = "";
      try {
        session.transactHostCommand(
          false,
          encodeHostStep({
            kind: "setMark",
            textIdHex,
            startScalar: 0,
            endScalar: 5,
            key: "core.italic",
            value: Cbor.bool(true),
            boundaryMode: "Expanding",
          }),
        );
      } catch (err) {
        embMarkErr = String((err as Error).message ?? err);
      }
      assert.ok(
        embMarkErr.includes(`component=${compIdHex};`),
        `embedded mark refusal must include component=, got: ${embMarkErr}`,
      );
      assert.ok(
        embMarkErr.includes("field=body;"),
        `embedded mark refusal must include field=body;, got: ${embMarkErr}`,
      );
      assert.ok(
        embMarkErr.includes("mark=core.italic;"),
        `embedded mark refusal must include mark=core.italic;, got: ${embMarkErr}`,
      );

      let embInlineErr = "";
      try {
        session.transactHostCommand(
          false,
          encodeHostStep({
            kind: "insertInline",
            textIdHex,
            scalarIndex: 0,
            inlineKind: "core.date",
            value: dateValue("2026-12-06"),
          }),
        );
      } catch (err) {
        embInlineErr = String((err as Error).message ?? err);
      }
      assert.ok(
        embInlineErr.includes(`component=${compIdHex};`),
        `embedded inline refusal must include component=, got: ${embInlineErr}`,
      );
      assert.ok(
        embInlineErr.includes("field=body;"),
        `embedded inline refusal must include field=body;, got: ${embInlineErr}`,
      );
      assert.ok(
        embInlineErr.includes("inline=core.date;"),
        `embedded inline refusal must include inline=core.date;, got: ${embInlineErr}`,
      );
    } finally {
      session.free();
    }

    // Live relay thin Nack checks.
    const relay = await startLiveRelayServer([
      "--document-id",
      docIdHex,
      "--scope-id",
      scopeIdHex,
    ]);
    const thin = new ArcaThinClient({
      documentIdHex: docIdHex,
      scopeIdHex,
      autoReconnect: false,
    });
    try {
      await thin.connect(relay.url);
      await thin.executeStep({
        kind: "appendRegistryDefinitions",
        definitions: [manifestJsonToCborValue(restrictedTextManifest)],
      });
      const regKeys = await thin.readRegistryKeys();
      const strictDef = resolveDefinition(regKeys, "com.irrumpe.strict-note", 1);
      const created = await thin.executeStep({
        kind: "createComponent",
        definition: strictDef,
        initialFields: [],
        references: [],
      });
      const compIdHex = created.created.find((c) => c.kind === "component")!.idHex;
      const textIdHex = created.created.find((c) => c.kind === "text")!.idHex;
      await thin.executeStep({
        kind: "insertText",
        textIdHex,
        scalarIndex: 0,
        text: "hello",
      });

      let relayMarkDiag = "";
      try {
        await thin.executeStep({
          kind: "setMark",
          textIdHex,
          startScalar: 0,
          endScalar: 5,
          key: "core.italic",
          value: Cbor.bool(true),
          boundaryMode: "Expanding",
        });
      } catch (err) {
        relayMarkDiag =
          (err as { nack?: { diagnostic?: string } }).nack?.diagnostic ??
          String((err as Error).message ?? err);
      }
      assert.ok(
        relayMarkDiag.includes(`component=${compIdHex};`),
        `relay mark Nack must include component=, got: ${relayMarkDiag}`,
      );
      assert.ok(
        relayMarkDiag.includes("field=body;"),
        `relay mark Nack must include field=body;, got: ${relayMarkDiag}`,
      );
      assert.ok(
        relayMarkDiag.includes("mark=core.italic;"),
        `relay mark Nack must include mark=core.italic;, got: ${relayMarkDiag}`,
      );

      let relayInlineDiag = "";
      try {
        await thin.executeStep({
          kind: "insertInline",
          textIdHex,
          scalarIndex: 0,
          inlineKind: "core.date",
          value: dateValue("2026-12-06"),
        });
      } catch (err) {
        relayInlineDiag =
          (err as { nack?: { diagnostic?: string } }).nack?.diagnostic ??
          String((err as Error).message ?? err);
      }
      assert.ok(
        relayInlineDiag.includes(`component=${compIdHex};`),
        `relay inline Nack must include component=, got: ${relayInlineDiag}`,
      );
      assert.ok(
        relayInlineDiag.includes("field=body;"),
        `relay inline Nack must include field=body;, got: ${relayInlineDiag}`,
      );
      assert.ok(
        relayInlineDiag.includes("inline=core.date;"),
        `relay inline Nack must include inline=core.date;, got: ${relayInlineDiag}`,
      );
      assert.equal(thin.getSnapshot().status, "connected");
    } finally {
      thin.dispose();
      await relay.close();
    }
  });

  test("Wave E Item 15(d): embedded executeHostCommand accepts a 1.5 MiB InsertText step and commits cleanly via commitTransactionChunked", () => {
    const docIdHex = randomNonZeroId16Hex();
    const scopeIdHex = randomNonZeroId16Hex();
    const a = ArcaDocumentSession.create({
      documentIdHex: docIdHex,
      scopeIdHex,
      actorIdHex: randomNonZeroId16Hex(),
    });
    const b = ArcaDocumentSession.fromSnapshot(
      a.snapshot().snapshotBlobBytes,
      randomNonZeroId16Hex(),
    );
    try {
      const created = a.transactHostCommand(
        false,
        encodeHostStep(createParagraphStep(a.registryKeys())),
      );
      const compIdHex = created.created.find((c) => c.kind === "component")!.idHex;
      const textIdHex = created.created.find((c) => c.kind === "text")!.idHex;
      const attachRes = a.transactHostCommand(
        false,
        encodeHostStep(
          attachToScopeRootStep(compIdHex, { kind: "start" }, { kind: "end" }),
        ),
      );
      b.applyChange(created.outboundChange);
      b.applyChange(attachRes.outboundChange);

      const payloadLen = 1_572_864; // 1.5 MiB (> 1 MiB single-change cap)
      const bigText = "A".repeat(payloadLen);
      const stepBytes = encodeHostStep({
        kind: "insertText",
        textIdHex,
        scalarIndex: 0,
        text: bigText,
      });
      assert.ok(
        stepBytes.byteLength > 1024 * 1024,
        "encoded InsertText host step must exceed 1 MiB",
      );

      const tx = a.beginTransaction(true);
      a.executeHostCommand(tx, stepBytes);
      const chunked = a.commitTransactionChunked(tx);
      assert.ok(
        chunked.outboundChanges.length >= 2,
        `1.5 MiB chunked commit must span >=2 changes, got ${chunked.outboundChanges.length}`,
      );
      assert.equal(a.readText(textIdHex).visible.length, payloadLen);

      for (const changeBytes of chunked.outboundChanges) {
        b.applyChange(changeBytes);
      }
      assert.equal(b.readText(textIdHex).visible.length, payloadLen);
      assert.equal(b.stateHashHex(), a.stateHashHex());
    } finally {
      b.free();
      a.free();
    }
  });

  test("Wave E Item 15(e): Admin HTTP GET /admin/v1/documents/{doc}/scopes + DELETE /admin/v1/documents/{doc} (fail-closed 403/401 + 200 multi-scope purge) and CLI list-scopes + purge-document (including active-lease refusal without --force)", async () => {
    const startRelayWithOps = (
      args: readonly string[],
      envOverrides?: Readonly<Record<string, string>>,
    ): Promise<{
      readonly wsUrl: string;
      readonly opsUrl: string;
      readonly close: () => Promise<void>;
    }> => {
      const binPath = resolveRelayBinaryPath();
      return new Promise((resolve, reject) => {
        const child = spawn(
          binPath,
          ["--bind", "127.0.0.1:0", "--ops-bind", "127.0.0.1:0", ...args],
          {
            stdio: ["ignore", "pipe", "pipe"],
            env: envOverrides ? { ...process.env, ...envOverrides } : process.env,
          },
        );
        let stdoutBuf = "";
        let stderrBuf = "";
        let wsUrl: string | null = null;
        let opsUrl: string | null = null;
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
              wsUrl = line.trim().split(/\s+/)[1] ?? null;
            } else if (line.startsWith("ARCA9_OPS_LISTENING ")) {
              opsUrl = line.trim().split(/\s+/)[1] ?? null;
            }
          }
          if (wsUrl && opsUrl && !settled) {
            settled = true;
            resolve({ wsUrl, opsUrl, close: cleanup });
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
                `arca9-relay with ops exited early (code=${String(code)}): ${stderrBuf}`,
              ),
            );
          }
        });
      });
    };

    const tempRoot = mkdtempSync(join(tmpdir(), "arca9-wave-e-item15e-"));
    const httpDataDir = join(tempRoot, "http-fs");
    const cliDataDir = join(tempRoot, "cli-fs");
    const adminToken = "wave-e-admin-bearer-secret-9876543210";
    const binPath = resolveRelayBinaryPath();

    try {
      const targetDoc = randomNonZeroId16Hex();
      const otherDoc = randomNonZeroId16Hex();
      const scopeA = "00000000000000000000000000000001";
      const scopeB = "00000000000000000000000000000002";

      // Part A1: Fail-closed 403 when --admin-bearer-token-env is NOT configured.
      const unauthAdminRelay = await startRelayWithOps([
        "--multi-room",
        "--max-rooms",
        "8",
        "--provider",
        "filesystem",
        "--data-dir",
        httpDataDir,
      ]);
      try {
        const res403List = await fetch(
          `${unauthAdminRelay.opsUrl}/admin/v1/documents/${targetDoc}/scopes`,
        );
        assert.equal(res403List.status, 403);
        const res403Delete = await fetch(
          `${unauthAdminRelay.opsUrl}/admin/v1/documents/${targetDoc}`,
          { method: "DELETE" },
        );
        assert.equal(res403Delete.status, 403);
      } finally {
        await unauthAdminRelay.close();
      }

      // Part A2: Admin HTTP with token configured: 401 on missing/wrong token, 200 multi-scope list & purge.
      const adminRelay = await startRelayWithOps(
        [
          "--multi-room",
          "--max-rooms",
          "8",
          "--provider",
          "filesystem",
          "--data-dir",
          httpDataDir,
          "--admin-token-env",
          "ARCA9_TEST_ADMIN_TOKEN",
        ],
        { ARCA9_TEST_ADMIN_TOKEN: adminToken },
      );
      try {
        // Seed 2 scopes on targetDoc and 1 scope on otherDoc.
        for (const [doc, scope] of [
          [targetDoc, scopeA],
          [targetDoc, scopeB],
          [otherDoc, scopeA],
        ] as const) {
          const client = new ArcaThinClient({
            documentIdHex: doc,
            scopeIdHex: scope,
            autoReconnect: false,
          });
          try {
            const snap = await client.connect(adminRelay.wsUrl);
            const pDef = resolveDefinition(snap.registryKeys, "core.paragraph", 1);
            await client.executeStep({
              kind: "createComponent",
              definition: pDef,
              initialFields: [],
              references: [],
            });
          } finally {
            client.dispose();
          }
        }

        // Missing & wrong Bearer -> 401 Unauthorized.
        const res401NoAuth = await fetch(
          `${adminRelay.opsUrl}/admin/v1/documents/${targetDoc}/scopes`,
        );
        assert.equal(res401NoAuth.status, 401);
        const res401WrongAuth = await fetch(
          `${adminRelay.opsUrl}/admin/v1/documents/${targetDoc}`,
          {
            method: "DELETE",
            headers: { Authorization: "Bearer wrong-token" },
          },
        );
        assert.equal(res401WrongAuth.status, 401);

        // Authorized GET /admin/v1/documents/{doc}/scopes -> 200 with both scopes sorted.
        const listRes = await fetch(
          `${adminRelay.opsUrl}/admin/v1/documents/${targetDoc}/scopes`,
          {
            headers: { Authorization: `Bearer ${adminToken}` },
          },
        );
        assert.equal(listRes.status, 200);
        const listJson = (await listRes.json()) as {
          document_id: string;
          scopes: string[];
        };
        assert.equal(listJson.document_id, targetDoc);
        assert.deepEqual(listJson.scopes, [scopeA, scopeB]);

        // Authorized DELETE /admin/v1/documents/{doc}?mode=hard-delete -> purges both scopes.
        const delRes = await fetch(
          `${adminRelay.opsUrl}/admin/v1/documents/${targetDoc}?mode=hard-delete`,
          {
            method: "DELETE",
            headers: { Authorization: `Bearer ${adminToken}` },
          },
        );
        assert.equal(delRes.status, 200);
        const delJson = (await delRes.json()) as {
          document_id: string;
          purged_scopes: string[];
          deleted_changes: number;
          deleted_snapshots: number;
          tombstoned: boolean;
        };
        assert.equal(delJson.document_id, targetDoc);
        assert.deepEqual(delJson.purged_scopes, [scopeA, scopeB]);
        assert.ok(delJson.deleted_changes >= 2);
        assert.equal(delJson.tombstoned, false);

        // Target document now has 0 scopes, while otherDoc is completely untouched.
        const afterListRes = await fetch(
          `${adminRelay.opsUrl}/admin/v1/documents/${targetDoc}/scopes`,
          { headers: { Authorization: `Bearer ${adminToken}` } },
        );
        assert.equal(afterListRes.status, 200);
        assert.deepEqual(
          ((await afterListRes.json()) as { scopes: string[] }).scopes,
          [],
        );
        const otherListRes = await fetch(
          `${adminRelay.opsUrl}/admin/v1/documents/${otherDoc}/scopes`,
          { headers: { Authorization: `Bearer ${adminToken}` } },
        );
        assert.equal(otherListRes.status, 200);
        assert.deepEqual(
          ((await otherListRes.json()) as { scopes: string[] }).scopes,
          [scopeA],
        );
      } finally {
        await adminRelay.close();
      }

      // Part B: CLI `arca9-relay list-scopes` + `arca9-relay purge-document` (with active-lease refusal!).
      const cliDoc = randomNonZeroId16Hex();
      const cliRelay = await startLiveRelayServer([
        "--multi-room",
        "--max-rooms",
        "8",
        "--provider",
        "filesystem",
        "--data-dir",
        cliDataDir,
      ]);
      try {
        for (const scope of [scopeA, scopeB]) {
          const client = new ArcaThinClient({
            documentIdHex: cliDoc,
            scopeIdHex: scope,
            autoReconnect: false,
          });
          try {
            const snap = await client.connect(cliRelay.url);
            const pDef = resolveDefinition(snap.registryKeys, "core.paragraph", 1);
            await client.executeStep({
              kind: "createComponent",
              definition: pDef,
              initialFields: [],
              references: [],
            });
          } finally {
            client.dispose();
          }
        }
      } finally {
        await cliRelay.close();
      }

      // Install a valid unexpired FileSystemProvider room lease on scopeB ONLY so we test that
      // `purge-document` pre-checks ALL scopes before deleting scopeA (zero partial purge!).
      {
        const scopeBDir = join(cliDataDir, cliDoc, scopeB);
        const ownerId = Buffer.alloc(16, 0xaa);
        const fencingGen = Buffer.alloc(8);
        fencingGen.writeBigUInt64BE(1n, 0);
        const leasedUntilNanos = BigInt(Date.now() + 60_000) * 1_000_000n;
        const untilBuf = Buffer.alloc(16);
        untilBuf.writeBigUInt64BE(leasedUntilNanos >> 64n, 0);
        untilBuf.writeBigUInt64BE(leasedUntilNanos & 0xffff_ffff_ffff_ffffn, 8);
        const payload = Buffer.concat([ownerId, fencingGen, untilBuf]);
        const checksum = createHash("sha256")
          .update(Buffer.from("collab-provider/scope-lease/v1", "utf8"))
          .update(Buffer.from([0x00]))
          .update(Buffer.from(cliDoc, "hex"))
          .update(Buffer.from(scopeB, "hex"))
          .update(payload)
          .digest();
        writeFileSync(join(scopeBDir, "lease.meta"), Buffer.concat([checksum, payload]));
      }

      // CLI list-scopes returns both scopes from the filesystem store.
      const listCli = spawnSync(
        binPath,
        [
          "list-scopes",
          "--document-id",
          cliDoc,
          "--provider",
          "filesystem",
          "--data-dir",
          cliDataDir,
        ],
        { encoding: "utf8" },
      );
      assert.equal(listCli.status, 0, `list-scopes failed: ${listCli.stderr}`);
      const listCliJson = JSON.parse(listCli.stdout.trim()) as {
        document_id: string;
        scopes: string[];
      };
      assert.equal(listCliJson.document_id, cliDoc);
      assert.deepEqual(listCliJson.scopes, [scopeA, scopeB]);

      // CLI purge-document WITHOUT --force MUST refuse because unexpired room leases remain active!
      const refusedPurge = spawnSync(
        binPath,
        [
          "purge-document",
          "--document-id",
          cliDoc,
          "--provider",
          "filesystem",
          "--data-dir",
          cliDataDir,
        ],
        { encoding: "utf8" },
      );
      assert.notEqual(
        refusedPurge.status,
        0,
        "purge-document without --force must fail when a room lease is active",
      );
      assert.ok(
        refusedPurge.stderr.includes("active room ownership lease"),
        `expected active-lease refusal message, got: ${refusedPurge.stderr}`,
      );

      // Both scopes remain intact after refused purge (zero partial purge!).
      const afterRefusedList = spawnSync(
        binPath,
        [
          "list-scopes",
          "--document-id",
          cliDoc,
          "--provider",
          "filesystem",
          "--data-dir",
          cliDataDir,
        ],
        { encoding: "utf8" },
      );
      assert.equal(afterRefusedList.status, 0);
      assert.deepEqual(
        (JSON.parse(afterRefusedList.stdout.trim()) as { scopes: string[] }).scopes,
        [scopeA, scopeB],
      );

      // With --force, purge-document purges both scopes and prints aggregate JSON!
      const okPurge = spawnSync(
        binPath,
        [
          "purge-document",
          "--document-id",
          cliDoc,
          "--mode",
          "hard-delete",
          "--force",
          "--provider",
          "filesystem",
          "--data-dir",
          cliDataDir,
        ],
        { encoding: "utf8" },
      );
      assert.equal(okPurge.status, 0, `purge-document --force failed: ${okPurge.stderr}`);
      const okPurgeJson = JSON.parse(okPurge.stdout.trim()) as {
        document_id: string;
        purged_scopes: string[];
        deleted_changes: number;
        tombstoned: boolean;
      };
      assert.equal(okPurgeJson.document_id, cliDoc);
      assert.deepEqual(okPurgeJson.purged_scopes, [scopeA, scopeB]);
      assert.ok(okPurgeJson.deleted_changes >= 2);
      assert.equal(okPurgeJson.tombstoned, false);

      // Final list-scopes confirms 0 scopes remain.
      const finalList = spawnSync(
        binPath,
        [
          "list-scopes",
          "--document-id",
          cliDoc,
          "--provider",
          "filesystem",
          "--data-dir",
          cliDataDir,
        ],
        { encoding: "utf8" },
      );
      assert.equal(finalList.status, 0);
      assert.deepEqual(
        (JSON.parse(finalList.stdout.trim()) as { scopes: string[] }).scopes,
        [],
      );
    } finally {
      rmSync(tempRoot, { recursive: true, force: true });
    }
  });
});

describe("Alpha.5 Irrumpe Request-3 Acceptance Suite (Items 3..15)", () => {
  test("Item 3: ArcaThinClient.executeTransaction and executeConditionalTransaction auto-chunk >4096-step commits (12,000 steps) via BulkCommand", async () => {
    const docIdHex = randomNonZeroId16Hex();
    const scopeIdHex = randomNonZeroId16Hex();
    const relay = await startLiveRelayServer([
      "--document-id",
      docIdHex,
      "--scope-id",
      scopeIdHex,
    ]);
    const thin = new ArcaThinClient({
      documentIdHex: docIdHex,
      scopeIdHex,
      autoReconnect: false,
    });
    try {
      const openSnap = await thin.connect(relay.url);
      // 12,000 steps (exceeds single-change 4096 limit): must auto-chunk via executeBulkCommand!
      const steps: HostStepCommand[] = [];
      for (let i = 0; i < 12_000; i += 1) {
        steps.push(createRootTextStep());
      }
      const outcome = await thin.executeConditionalTransaction(
        [preconditionStateHashEquals(openSnap.stateHashHex!)],
        steps,
        { undoable: false },
      );
      assert.equal(outcome.created.length, 12_000);
      const roots = await thin.readRootTexts();
      assert.equal(roots.length, 12_000);
      assert.equal(thin.getSnapshot().status, "connected");
    } finally {
      thin.disconnect();
      await relay.close();
    }
  });

  test("Items 4, 5, 6, 7, 8, 9, 10, 12, 13, 15: Multi-feed, read cursor/logId, pingAndWait, idempotent embedded ops, attribution, structured PreconditionFailed, predecessor checkpoint restore, CAS seal, unified op 131", async () => {
    const secret = "alpha5-irrumpe-acceptance-secret-32bytes!!";
    const tempRoot = mkdtempSync(join(tmpdir(), "arca9-alpha5-acc-"));
    const dataDir = join(tempRoot, "data");
    const relay = await startLiveRelayServer(
      [
        "--multi-room",
        "--provider",
        "filesystem",
        "--data-dir",
        dataDir,
        "--require-auth",
        "--auth-hs256-secret-env",
        "ALPHA5_TEST_SECRET",
        "--seal-policy",
        "anytime",
      ],
      { ALPHA5_TEST_SECRET: secret },
    );

    const doc1 = randomNonZeroId16Hex();
    const s1 = randomNonZeroId16Hex();
    const s2 = randomNonZeroId16Hex();
    const s3 = randomNonZeroId16Hex();
    const doc2 = randomNonZeroId16Hex();
    const s2d2 = randomNonZeroId16Hex();
    const exp = Math.floor(Date.now() / 1000) + 600;

    const feedTicket = mintTestRoomTicketHs256(secret, {
      sub: "svc:projector",
      doc: "0".repeat(32),
      scope: "0".repeat(32),
      perms: ["read"],
      exp,
      feed_scope: "*",
    });
    const writerTicket = mintTestRoomTicketHs256(secret, {
      sub: "svc:writer",
      doc: doc1,
      scope: s1,
      perms: ["read", "write", "seal"],
      exp,
      origin: "service-writer",
      acting_for: "user:42",
    });
    const s2Ticket = mintTestRoomTicketHs256(secret, {
      sub: "svc:writer",
      doc: doc1,
      scope: s2,
      perms: ["read", "write", "seal"],
      exp,
    });
    const doc2Ticket = mintTestRoomTicketHs256(secret, {
      sub: "svc:writer",
      doc: doc2,
      scope: s2d2,
      perms: ["read", "write", "seal"],
      exp,
    });

    const multiFeed = new ArcaMultiFeedClient({ ticket: feedTicket });
    const receivedEvents: ArcaMultiFeedEvent[] = [];
    const embSession = ArcaDocumentSession.create({
      documentIdHex: doc1,
      scopeIdHex: s1,
      actorIdHex: randomNonZeroId16Hex(),
    });
    const embSync = new ArcaRelaySyncSession({
      sessionIdHex: embSession.ids.actorIdHex,
      document: embSession,
      ticket: writerTicket,
    });
    const thin1 = new ArcaThinClient({
      documentIdHex: doc1,
      scopeIdHex: s1,
      ticket: writerTicket,
      autoReconnect: false,
    });
    const thin2 = new ArcaThinClient({
      documentIdHex: doc1,
      scopeIdHex: s2,
      ticket: s2Ticket,
      autoReconnect: false,
    });
    const thinDoc2 = new ArcaThinClient({
      documentIdHex: doc2,
      scopeIdHex: s2d2,
      ticket: doc2Ticket,
      autoReconnect: false,
    });

    try {
      // 1. Item 4 & 7: Connect multi-feed, subscribe, verify pingAndWait, and verify FeedLogMismatch!
      const subRes = await multiFeed.connectAndSubscribe(relay.url, {
        afterCursor: 0,
        mode: "changes",
        onBatch: (batch: ArcaMultiFeedBatch) => {
          receivedEvents.push(...batch.events);
        },
      });
      assert.equal(subRes.status, "caughtUp");
      assert.equal(subRes.logIdHex.length, 32);
      const mfPing = await multiFeed.pingAndWait(3000);
      assert.ok(mfPing.rttMs >= 0);

      // Wrong expectedLogIdHex must reject with FeedLogMismatch!
      const badMf = new ArcaMultiFeedClient({ ticket: feedTicket });
      try {
        await assert.rejects(
          () =>
            badMf.connectAndSubscribe(relay.url, {
              afterCursor: 0,
              expectedLogIdHex: "de".repeat(16),
              onBatch: () => {},
            }),
          (err: unknown) =>
            typeof err === "object" &&
            err !== null &&
            (err as ArcaRelayNackError).code === "FeedLogMismatch",
        );
      } finally {
        badMf.disconnect();
      }

      // 2. Items 8 & 9: Embedded writer auto-stamps principal/origin/acting_for from ticket + clientOperationId idempotency!
      await embSync.connect(relay.url);
      assert.equal(embSession.principalId(), "svc:writer");
      assert.equal(embSession.origin(), "service-writer");
      assert.equal(embSession.actingFor(), "user:42");

      const { c1, ack1, ackRetry } = await embSync.withOutboundFlushHeld(async () => {
        const c1 = embSession.transactHostCommand(
          false,
          encodeHostStep(createRootTextStep()),
        );
        // Drain auto-queue while outbound flush is held so we submit explicitly with clientOperationId!
        embSession.drainOutboundChanges();
        const ack1 = await embSync.sendChanges([c1.outboundChange], {
          clientOperationId: "alpha5-op-1",
        });

        // Repeat with same clientOperationId and a different change -> deduplicated!
        const c2 = embSession.transactHostCommand(
          false,
          encodeHostStep(createRootTextStep()),
        );
        embSession.drainOutboundChanges();
        const ackRetry = await embSync.sendChanges([c2.outboundChange], {
          clientOperationId: "alpha5-op-1",
        });
        return { c1, ack1, ackRetry };
      });
      assert.deepEqual(ack1.durableIdsHex, [c1.changeIdHex]);
      assert.deepEqual(ackRetry.durableIdsHex, []);
      assert.deepEqual(ackRetry.existingIdsHex, [c1.changeIdHex]);

      await waitUntil(
        () =>
          receivedEvents.some(
            (e) => e.kind === "change" && e.changeIdHex === c1.changeIdHex,
          ),
        3000,
        "multi-feed change event",
      );
      const mfChange = receivedEvents.find(
        (e) => e.kind === "change" && e.changeIdHex === c1.changeIdHex,
      )!;
      assert.equal(mfChange.kind, "change");
      assert.equal(mfChange.documentIdHex, doc1);
      assert.equal(mfChange.scopeIdHex, s1);
      assert.equal(mfChange.attribution?.principalId, "svc:writer");
      assert.equal(mfChange.attribution?.origin, "service-writer");
      assert.equal(mfChange.attribution?.actingFor, "user:42");

      // 3. Items 5, 6, 7: Thin client readDocumentWithCursor + pingAndWait + FeedLogMismatch!
      const openSnap1 = await thin1.connect(relay.url);
      const thinPing = await thin1.pingAndWait(3000);
      assert.ok(thinPing.rttMs >= 0);
      assert.ok(thin1.getLastInboundFrameAtMs() !== null);

      const docWithCursor = await thin1.readDocumentWithCursor();
      assert.equal(docWithCursor.ingestCursor, 1);
      assert.equal(docWithCursor.logIdHex?.length, 32);
      assert.equal(docWithCursor.globalFeedCursor, 1);

      await assert.rejects(
        () =>
          thin1.subscribeFeed({
            afterCursor: 0,
            expectedLogIdHex: "aa".repeat(16),
            onBatch: () => {},
          }),
        (err: unknown) =>
          typeof err === "object" &&
          err !== null &&
          (err as ArcaRelayNackError).code === "FeedLogMismatch",
      );

      // 4. Item 10: Structured PreconditionFailed diagnostic parsed on ArcaRelayNackError!
      const wrongHash = "99".repeat(32);
      await assert.rejects(
        () =>
          thin1.executeConditionalTransaction(
            [preconditionStateHashEquals(wrongHash)],
            [createRootTextStep()],
          ),
        (err: unknown) => {
          const nackErr = err as ArcaRelayNackError;
          return (
            nackErr.code === "PreconditionFailed" &&
            nackErr.preconditionFailure?.index === 0 &&
            nackErr.preconditionFailure?.kind === "state_hash" &&
            nackErr.preconditionFailure?.expected === wrongHash &&
            nackErr.preconditionFailure?.actual === openSnap1.stateHashHex
          );
        },
      );

      // 5. Item 15: Unified "operation 131 requires structural permission" on thin path!
      const customManifest: Record<string, PlateJsonValue> = {
        type_id: "alpha5.custom-note",
        schema_version: 1,
        state_profile: "arcanine.component.v1",
        fields: [{ name: "body", kind: "rich_text" }],
        slots: [],
        references: [],
      };
      await assert.rejects(
        () =>
          thin1.executeStep({
            kind: "appendRegistryDefinitions",
            definitions: [manifestJsonToCborValue(customManifest)],
          }),
        (err: unknown) => {
          const nackErr = err as ArcaRelayNackError;
          return (
            nackErr.code === "Forbidden" &&
            nackErr.nack.diagnostic ===
              "operation 131 requires structural permission"
          );
        },
      );

      // 6. Items 12 & 13: Checkpoint on s1, CAS sealFromCheckpoint s1 -> s2, then restore s1's checkpoint from s2 -> s3!
      const cp1 = await thin1.createCheckpoint("v1-checkpoint");
      const afterEdit = await thin1.executeStep(createRootTextStep());
      await assert.rejects(
        () =>
          thin1.sealFromCheckpoint(cp1.checkpointIdHex, doc1, s2, {
            expectedStateHashHex: wrongHash,
          }),
        (err: unknown) =>
          (err as ArcaRelayNackError).code === "PreconditionFailed",
      );
      const lin1 = await thin1.sealFromCheckpoint(cp1.checkpointIdHex, doc1, s2, {
        expectedStateHashHex: afterEdit.stateHashHex,
        expectedCursor: 2,
      });
      assert.equal(lin1.seal?.successorScopeIdHex, s2);

      // Multi-feed receives ScopeSealed!
      await waitUntil(
        () =>
          receivedEvents.some(
            (e) =>
              e.kind === "scopeSealed" &&
              e.documentIdHex === doc1 &&
              e.scopeIdHex === s1 &&
              e.successorScopeIdHex === s2 &&
              e.isCheckpointRestore,
          ),
        3000,
        "multi-feed ScopeSealed event",
      );

      // Item 12: Connect to s2, preview s1's checkpoint, and restore s1's checkpoint -> s3!
      await thin2.connect(relay.url);
      const previewAsOf = await thin2.readDocumentAsOfCheckpoint(cp1.checkpointIdHex);
      assert.ok(previewAsOf.texts.length >= 1);
      const lin2 = await thin2.sealFromCheckpoint(cp1.checkpointIdHex, doc1, s3, {
        sourceScopeIdHex: s1,
      });
      assert.equal(lin2.seal?.successorScopeIdHex, s3);

      // Also test multi-doc visibility on doc2!
      await thinDoc2.connect(relay.url);
      const d2Out = await thinDoc2.executeStep(createRootTextStep());
      await waitUntil(
        () =>
          receivedEvents.some(
            (e) =>
              e.kind === "change" &&
              e.documentIdHex === doc2 &&
              e.changeIdHex === d2Out.changeIdHex,
          ),
        3000,
        "multi-feed doc2 change event",
      );

      // Item 7: Verify silentTimeoutMs fires onConnectionSilent on a quiet socket!
      let silentFired = false;
      const quietClient = new ArcaThinClient({
        documentIdHex: doc2,
        scopeIdHex: s2d2,
        ticket: doc2Ticket,
        silentTimeoutMs: 120,
        onConnectionSilent: (ev) => {
          if (ev.silentForMs >= 100) {
            silentFired = true;
          }
        },
      });
      try {
        await quietClient.connect(relay.url);
        await waitUntil(() => silentFired, 2000, "onConnectionSilent callback");
      } finally {
        quietClient.disconnect();
      }
    } finally {
      thinDoc2.disconnect();
      thin2.disconnect();
      thin1.disconnect();
      embSync.disconnect();
      embSession.free();
      multiFeed.disconnect();
      await relay.close();
      rmSync(tempRoot, { recursive: true, force: true });
    }
  });

  test("alpha.6: ArcaMultiFeedClient auto-refreshes ticket on mid-session TokenExpired, bounds loops, and fails static tickets terminally", async () => {
    const tempRoot = mkdtempSync(join(tmpdir(), "arca-alpha6-mf-refresh-"));
    const secret = "alpha6-mf-refresh-secret-32bytes!!";
    const relay = await startLiveRelayServer(
      [
        "--multi-room",
        "--provider",
        "filesystem",
        "--data-dir",
        join(tempRoot, "data"),
        "--require-auth",
        "--auth-hs256-secret-env",
        "ARCA9_TEST_SECRET",
        "--auth-clock-skew-secs",
        "0",
      ],
      { ARCA9_TEST_SECRET: secret },
    );
    const docId = randomNonZeroId16Hex();
    const scopeId = randomNonZeroId16Hex();
    const writerTicket = mintTestRoomTicketHs256(secret, {
      sub: "svc:writer",
      doc: docId,
      scope: scopeId,
      perms: ["read", "write"],
      exp: Math.floor(Date.now() / 1000) + 120,
    });
    let mintCalls = 0;
    const dynamicFeedTicket = async (): Promise<string> => {
      mintCalls += 1;
      const ttl = mintCalls === 1 ? 2 : 60;
      return mintTestRoomTicketHs256(secret, {
        sub: "svc:projector",
        doc: "0".repeat(32),
        scope: "0".repeat(32),
        perms: ["read"],
        feed_scope: "*",
        exp: Math.floor(Date.now() / 1000) + ttl,
      });
    };

    const multiFeed = new ArcaMultiFeedClient({
      ticket: dynamicFeedTicket,
      autoReconnect: true,
      heartbeatIntervalMs: 400,
    });
    const staticFeed = new ArcaMultiFeedClient({
      ticket: mintTestRoomTicketHs256(secret, {
        sub: "svc:projector-static",
        doc: "0".repeat(32),
        scope: "0".repeat(32),
        perms: ["read"],
        feed_scope: "*",
        exp: Math.floor(Date.now() / 1000) + 2,
      }),
      autoReconnect: true,
      heartbeatIntervalMs: 400,
    });
    const thinWriter = new ArcaThinClient({
      documentIdHex: docId,
      scopeIdHex: scopeId,
      ticket: writerTicket,
      autoReconnect: false,
    });
    const receivedChangeIds: string[] = [];
    const dynamicErrors: unknown[] = [];
    const staticErrors: unknown[] = [];

    try {
      await thinWriter.connect(relay.url);
      await multiFeed.connectAndSubscribe(relay.url, {
        afterCursor: 0,
        mode: "metadata-only",
        onBatch: (batch) => {
          for (const ev of batch.events) {
            if (ev.kind === "change") receivedChangeIds.push(ev.changeIdHex);
          }
        },
        onError: (err) => dynamicErrors.push(err),
      });
      await staticFeed.connectAndSubscribe(relay.url, {
        afterCursor: 0,
        mode: "metadata-only",
        onBatch: () => {},
        onError: (err) => staticErrors.push(err),
      });

      const firstWrite = await thinWriter.executeStep(createRootTextStep());
      assert.ok(firstWrite.changeIdHex);
      await waitUntil(
        () => receivedChangeIds.includes(firstWrite.changeIdHex!),
        3000,
        "initial multi-feed change before ticket expiry",
      );

      // Wait for the 2s tickets to expire -> relay sends proactive TokenExpired Nack + Close.
      // Dynamic provider MUST refresh & reconnect automatically; static ticket MUST fail terminally.
      await waitUntil(
        () => mintCalls >= 2 && multiFeed.getSnapshot().status === "connected" && multiFeed.getSnapshot().reconnectCount >= 1,
        8000,
        "ArcaMultiFeedClient auto-refreshed ticket and reconnected on TokenExpired",
      );
      await waitUntil(
        () => staticFeed.getSnapshot().status === "failed" && staticErrors.length >= 1,
        8000,
        "static ticket ArcaMultiFeedClient fails terminally on TokenExpired",
      );
      assert.equal(staticFeed.getSnapshot().reconnectCount, 0);
      assert.equal(dynamicErrors.length, 0);

      // Subsequent write AFTER ticket refresh MUST still be delivered without missing events!
      const secondWrite = await thinWriter.executeStep(createRootTextStep());
      assert.ok(secondWrite.changeIdHex);
      await waitUntil(
        () => receivedChangeIds.includes(secondWrite.changeIdHex!),
        4000,
        "multi-feed change after automatic TokenExpired refresh",
      );
      assert.equal(multiFeed.getSnapshot().status, "connected");
    } finally {
      thinWriter.disconnect();
      multiFeed.disconnect();
      staticFeed.disconnect();
      await relay.close();
      rmSync(tempRoot, { recursive: true, force: true });
    }

    // Bounded TokenExpired loop stops terminally after maxTokenRefreshAttempts (no infinite loop!)
    let loopSocketOpens = 0;
    const loopErrors: unknown[] = [];
    const loopClient = new ArcaMultiFeedClient({
      ticket: async () => `aaa.bbb.ccc${loopSocketOpens + 1}`,
      autoReconnect: true,
      maxTokenRefreshAttempts: 2,
      webSocketFactory: (): WebSocketLike => {
        loopSocketOpens += 1;
        const listeners = new Map<string, Set<(ev: unknown) => void>>();
        const emit = (type: string, ev: unknown) => {
          for (const fn of listeners.get(type) ?? []) fn(ev);
        };
        const ws: WebSocketLike = {
          readyState: 1,
          binaryType: "arraybuffer",
          addEventListener(type, fn) {
            if (!listeners.has(type)) listeners.set(type, new Set());
            listeners.get(type)!.add(fn);
          },
          removeEventListener(type, fn) {
            listeners.get(type)?.delete(fn);
          },
          send(data) {
            const bytes = data instanceof Uint8Array ? data : new Uint8Array(data as ArrayBuffer);
            const frame = decodeWireFrame(bytes);
            if (frame.payload.kind === "multiFeedSubscribe") {
              const nack = encodeWireFrame({
                protocolVersion: WIRE_PROTOCOL_VERSION,
                frameType: ArcaWireFrameType.Nack,
                sessionIdHex: frame.sessionIdHex,
                documentIdHex: "0".repeat(32),
                scopeIdHex: null,
                requestId: frame.requestId,
                payload: {
                  kind: "nack",
                  code: "TokenExpired",
                  diagnostic: "still expired",
                  artifact: null,
                  offeredVersions: [],
                  supportedVersions: [],
                  requiredStateProfiles: [],
                  requiredOfficialRegistrySha256Hex: null,
                },
                checksum: null,
              });
              queueMicrotask(() => emit("message", { data: nack }));
            }
          },
          close() {},
        };
        queueMicrotask(() => emit("open", {}));
        return ws;
      },
    });
    try {
      await loopClient.connect("ws://fake-loop.local");
      await assert.rejects(
        () =>
          loopClient.subscribe({
            afterCursor: 0,
            mode: "metadata-only",
            onBatch: () => {},
            onError: (err) => loopErrors.push(err),
          }),
        (err: unknown) =>
          isArcaError(err) && (err.code === "Disconnected" || err.code === "TokenExpired"),
      );
      await waitUntil(
        () => loopClient.getSnapshot().status === "failed",
        3000,
        "bounded TokenExpired refresh terminates cleanly",
      );
      // 1 initial + 2 refreshes = 3 total sockets opened, never more!
      assert.equal(loopSocketOpens, 3);
      assert.equal(loopErrors.length, 1);
    } finally {
      loopClient.disconnect();
    }

    // SlowConsumer NACK with autoReconnect=true reconnects & resumes cleanly!
    let slowOpens = 0;
    let slowBatches = 0;
    const slowClient = new ArcaMultiFeedClient({
      ticket: async () => "aaa.bbb.cccslow",
      autoReconnect: true,
      reconnectBaseDelayMs: 20,
      reconnectMaxDelayMs: 50,
      webSocketFactory: (): WebSocketLike => {
        const openIdx = (slowOpens += 1);
        const listeners = new Map<string, Set<(ev: unknown) => void>>();
        const emit = (type: string, ev: unknown) => {
          for (const fn of listeners.get(type) ?? []) fn(ev);
        };
        const ws: WebSocketLike = {
          readyState: 1,
          binaryType: "arraybuffer",
          addEventListener(type, fn) {
            if (!listeners.has(type)) listeners.set(type, new Set());
            listeners.get(type)!.add(fn);
          },
          removeEventListener(type, fn) {
            listeners.get(type)?.delete(fn);
          },
          send(data) {
            const bytes = data instanceof Uint8Array ? data : new Uint8Array(data as ArrayBuffer);
            const frame = decodeWireFrame(bytes);
            if (frame.payload.kind === "multiFeedSubscribe") {
              const batch = encodeWireFrame(
                createMultiFeedBatchFrame({
                  sessionIdHex: frame.sessionIdHex,
                  requestId: frame.requestId,
                  events: [],
                  nextCursor: openIdx,
                  caughtUp: true,
                  logIdHex: "ab".repeat(16),
                }),
              );
              queueMicrotask(() => {
                emit("message", { data: batch });
                if (openIdx === 1) {
                  const slowNack = encodeWireFrame({
                    protocolVersion: WIRE_PROTOCOL_VERSION,
                    frameType: ArcaWireFrameType.Nack,
                    sessionIdHex: frame.sessionIdHex,
                    documentIdHex: "0".repeat(32),
                    scopeIdHex: null,
                    requestId: null,
                    payload: {
                      kind: "nack",
                      code: "SlowConsumer",
                      diagnostic: "lagging",
                      artifact: null,
                      offeredVersions: [],
                      supportedVersions: [],
                      requiredStateProfiles: [],
                      requiredOfficialRegistrySha256Hex: null,
                    },
                    checksum: null,
                  });
                  queueMicrotask(() => emit("message", { data: slowNack }));
                }
              });
            }
          },
          close() {},
        };
        queueMicrotask(() => emit("open", {}));
        return ws;
      },
    });
    try {
      await slowClient.connectAndSubscribe("ws://fake-slow.local", {
        afterCursor: 0,
        mode: "metadata-only",
        onBatch: () => {
          slowBatches += 1;
        },
      });
      await waitUntil(
        () => slowOpens >= 2 && slowBatches >= 2 && slowClient.getSnapshot().status === "connected",
        3000,
        "SlowConsumer triggers reconnect and resume",
      );
      assert.equal(slowClient.getSnapshot().reconnectCount, 1);
    } finally {
      slowClient.disconnect();
    }
  });

  test("Item 2 (Postgres SIGKILL): ArcaRelaySyncSession and ArcaThinClient auto-retry room_lease_held with retry_after_ms and connect on TTL expiry", async (t) => {
    const dbUrl = process.env.ARCA9_TEST_POSTGRES_URL?.trim();
    const requirePg =
      process.env.ARCA9_REQUIRE_POSTGRES === "1" ||
      process.env.ARCA9_REQUIRE_POSTGRES?.toLowerCase() === "true";
    if (!dbUrl) {
      if (requirePg) {
        assert.fail(
          "ARCA9_REQUIRE_POSTGRES=1 but ARCA9_TEST_POSTGRES_URL is unset",
        );
      }
      t.skip("ARCA9_TEST_POSTGRES_URL not set");
      return;
    }

    const schemaName = process.env.ARCA9_TEST_POSTGRES_SCHEMA?.trim() || "arca9";
    const binPath = resolveRelayBinaryPath();
    const docIdHex = randomNonZeroId16Hex();
    const scopeIdHex = randomNonZeroId16Hex();

    // Ensure schema exists via print-postgres-schema + psql if available (or rely on pre-installed schema).
    const startPgRelay = () =>
      startLiveRelayServer(
        [
          "--multi-room",
          "--provider",
          "postgres",
          "--postgres-schema",
          schemaName,
          "--postgres-tls",
          "disable",
          "--room-lease-ttl-secs",
          "3",
        ],
        { ARCANINE_DATABASE_URL: dbUrl },
      );

    // Relay 1 holds room lease, commits a write, then dies via SIGKILL.
    const relay1 = await startPgRelay();
    const s1 = ArcaDocumentSession.create({
      documentIdHex: docIdHex,
      scopeIdHex,
      actorIdHex: randomNonZeroId16Hex(),
    });
    const sync1 = new ArcaRelaySyncSession({
      sessionIdHex: s1.ids.actorIdHex,
      document: s1,
    });
    let expectedHash = "";
    try {
      await sync1.connect(relay1.url);
      const created = s1.transactHostCommand(
        false,
        encodeHostStep(createRootTextStep()),
      );
      expectedHash = s1.stateHashHex();
      await waitUntil(
        () => sync1.getSnapshot().ackedChangeIdsHex.includes(created.changeIdHex),
        5000,
        "relay1 durable ack",
      );
    } finally {
      sync1.disconnect();
      s1.free();
    }

    // Hard crash relay 1 with SIGKILL so the Postgres room lease remains held!
    await relay1.killHard();

    // Immediately start relay 2 on the same Postgres DB.
    const relay2 = await startPgRelay();
    const s2 = ArcaDocumentSession.create({
      documentIdHex: docIdHex,
      scopeIdHex,
      actorIdHex: randomNonZeroId16Hex(),
    });
    const sync2 = new ArcaRelaySyncSession({
      sessionIdHex: s2.ids.actorIdHex,
      document: s2,
    });
    try {
      assert.ok(binPath.length > 0);
      // MUST automatically wait out the 3s lease via retry_after_ms with default options and zero host code!
      const snap2 = await sync2.connect(relay2.url);
      assert.equal(snap2.status, "connected");
      assert.equal(s2.stateHashHex(), expectedHash);
    } finally {
      sync2.disconnect();
      s2.free();
      await relay2.close();
    }
  });
});
