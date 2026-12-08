import assert from "node:assert/strict";
import { spawn } from "node:child_process";
import { createHmac } from "node:crypto";
import { existsSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test, { describe } from "node:test";
import { pathToFileURL } from "node:url";

import {
  ArcaThinReactStore,
  ArcaWireFrameType,
  Cbor,
  WIRE_PROTOCOL_FRAME_TAGS,
  attachToScopeRootStep,
  blockNeighbors,
  computeChangeIdHex,
  isArcaError,
  randomNonZeroId16Hex,
  resolveDefinition,
  type ArcaFeedBatch,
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
    "arca9-relay binary not found in runtime/target/{debug,release}",
  );
}

function mintReactTicketHs256(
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

function startMultiRoomRelay(
  args: readonly string[],
  envOverrides?: Readonly<Record<string, string>>,
): Promise<{
  readonly url: string;
  readonly close: () => Promise<void>;
}> {
  const binPath = resolveRelayBinaryPath();
  return new Promise((resolve, reject) => {
    const child = spawn(
      binPath,
      ["--bind", "127.0.0.1:0", "--multi-room", ...args],
      {
        stdio: ["ignore", "pipe", "pipe"],
        env: envOverrides ? { ...process.env, ...envOverrides } : process.env,
      },
    );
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

describe("Wave 4 React: ArcaThinReactStore Change Feed, Checkpoints, As-Of Reads & Checkpoint-Seeded Restore", () => {
  test("@arca9/react/client and @arca9/react/blocks remain 100% WASM-free and Node-free with Wave 4 exports", async () => {
    assert.equal(WIRE_PROTOCOL_FRAME_TAGS.length, 48);
    assert.equal(ArcaWireFrameType.FeedSubscribe, 27);
    assert.equal(ArcaWireFrameType.CheckpointRequest, 39);
    assert.equal(ArcaWireFrameType.SealFromCheckpointRequest, 41);

    const thinClientMjsPath = join(__dirname, "../dist/thin_client.mjs");
    const blocksBundleMjsPath = join(__dirname, "../dist/blocks.bundle.mjs");
    for (const [label, filePath] of [
      ["dist/thin_client.mjs", thinClientMjsPath],
      ["dist/blocks.bundle.mjs", blocksBundleMjsPath],
    ] as const) {
      const src = readFileSync(filePath, "utf8");
      assert.equal(
        /WebAssembly|collab_wasm|WasmRuntime|__arca_web_wasm|require\s*\(|['"]node:/.test(
          src,
        ),
        false,
        `${label} must stay 100% WASM-free and Node-free`,
      );
    }

    const thinClientMod = (await import(
      pathToFileURL(thinClientMjsPath).href
    )) as Record<string, unknown>;
    assert.equal(typeof thinClientMod.ArcaThinReactStore, "function");
    assert.equal(typeof thinClientMod.createFeedSubscribeFrame, "function");
    assert.equal(typeof thinClientMod.createCheckpointCreateFrame, "function");
    assert.equal(
      typeof thinClientMod.createSealFromCheckpointRequestFrame,
      "function",
    );
  });

  test("ArcaThinReactStore E2E against live arca9-relay: subscribeFeed/unsubscribeFeed + checkpoint CRUD + as-of read + sealFromCheckpoint", async () => {
    const dataDir = mkdtempSync(join(tmpdir(), "arca9-wave4-react-"));
    const docId = randomNonZeroId16Hex();
    const scope1Id = randomNonZeroId16Hex();
    const scope2Id = randomNonZeroId16Hex();
    const secret = "arcanine-wave4-react-hs256-secret-key-at-least-32-bytes";
    const envVar = "ARCA9_WAVE4_REACT_SECRET";
    const nowSec = Math.floor(Date.now() / 1000);

    const adminTicketS1 = mintReactTicketHs256(secret, {
      sub: "react-admin",
      doc: docId,
      scope: scope1Id,
      perms: ["read", "write", "seal"],
      exp: nowSec + 600,
    });
    const readerTicketS1 = mintReactTicketHs256(secret, {
      sub: "react-reader",
      doc: docId,
      scope: scope1Id,
      perms: ["read"],
      exp: nowSec + 600,
    });
    const readerTicketS2 = mintReactTicketHs256(secret, {
      sub: "react-successor-reader",
      doc: docId,
      scope: scope2Id,
      perms: ["read"],
      exp: nowSec + 600,
    });

    const relay = await startMultiRoomRelay(
      [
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

    const adminStore = ArcaThinReactStore.create({
      documentIdHex: docId,
      scopeIdHex: scope1Id,
      ticket: adminTicketS1,
    });
    const readerStore = ArcaThinReactStore.create({
      documentIdHex: docId,
      scopeIdHex: scope1Id,
      ticket: readerTicketS1,
    });
    const successorStore = ArcaThinReactStore.create({
      documentIdHex: docId,
      scopeIdHex: scope2Id,
      ticket: readerTicketS2,
    });

    try {
      await adminStore.connect(relay.url);
      await readerStore.connect(relay.url);

      const keys = adminStore.getSnapshot().registryKeys;
      const calloutDef = resolveDefinition(keys, "core.callout", 1);
      const paraDef = resolveDefinition(keys, "core.paragraph", 1);

      const sectionRes = await adminStore.executeStep({
        kind: "createComponent",
        definition: calloutDef,
        initialFields: [["variant", Cbor.text("note")]],
        references: [],
      });
      const sectionId = sectionRes.created.find((c) => c.kind === "component")!.idHex;
      const n0 = blockNeighbors([], 0);
      await adminStore.executeStep(
        attachToScopeRootStep(sectionId, n0.before, n0.after),
      );

      const paraRes = await adminStore.executeStep({
        kind: "createComponent",
        definition: paraDef,
        initialFields: [],
        references: [],
      });
      const paraId = paraRes.created.find((c) => c.kind === "component")!.idHex;
      const paraTextId = paraRes.created.find((c) => c.kind === "text")!.idHex;
      await adminStore.executeStep({
        kind: "attachComponent",
        componentIdHex: paraId,
        target: { kind: "slot", parentIdHex: sectionId, slot: "content" },
        before: { kind: "start" },
        after: { kind: "end" },
      });
      await adminStore.executeStep({
        kind: "insertText",
        textIdHex: paraTextId,
        scalarIndex: 0,
        text: "React Checkpoint v1",
      });

      // 1. Feed subscribe + live push + unsubscribe barrier via ArcaThinReactStore
      const feedBatches: ArcaFeedBatch[] = [];
      const feedCursors: number[] = [];
      const subRes = await readerStore.subscribeFeed({
        afterCursor: 0,
        mode: "changes",
        maxBatchChanges: 16,
        onBatch: (batch) => {
          feedBatches.push(batch);
          for (const entry of batch.entries) {
            if (feedCursors.length > 0) {
              assert.ok(entry.ingestCursor > feedCursors[feedCursors.length - 1]!);
            }
            assert.ok(entry.canonicalBytes !== null);
            assert.equal(computeChangeIdHex(entry.canonicalBytes), entry.changeIdHex);
            feedCursors.push(entry.ingestCursor);
          }
        },
      });
      assert.equal(subRes.status, "caughtUp");
      assert.equal(feedCursors.length, 5);

      // 2. Named checkpoint before v2 edit
      const ckpt = await adminStore.createCheckpoint("React v1");
      assert.equal(ckpt.label, "React v1");
      assert.equal(ckpt.createdBy, "react-admin");
      const listed = await readerStore.listCheckpoints();
      assert.equal(listed.length, 1);
      assert.equal(listed[0]!.checkpointIdHex, ckpt.checkpointIdHex);

      // 3. Apply v2 edit -> verify live feed receives it, then unsubscribe
      await adminStore.executeStep({
        kind: "insertText",
        textIdHex: paraTextId,
        scalarIndex: "React Checkpoint v1".length,
        text: " -> v2 live",
      });
      await waitUntil(() => feedCursors.length === 6, 5000, "react live feed push");
      await readerStore.unsubscribeFeed();
      assert.equal(readerStore.getSnapshot().status, "connected");
      const countAtUnsub = feedCursors.length;

      // 4. As-Of reads via ArcaThinReactStore see exact v1 while live sees v2
      const asOfDoc = await readerStore.readDocumentAsOfCheckpoint(ckpt.checkpointIdHex);
      assert.equal(
        asOfDoc.texts.find((t) => t.textIdHex === paraTextId)?.visible,
        "React Checkpoint v1",
      );
      const asOfSubtree = await readerStore.readSubtreeAsOfCheckpoint(
        ckpt.checkpointIdHex,
        sectionId,
      );
      assert.equal(
        asOfSubtree.texts.find((t) => t.textIdHex === paraTextId)?.visible,
        "React Checkpoint v1",
      );
      const liveDoc = await readerStore.readDocument();
      assert.equal(
        liveDoc.texts.find((t) => t.textIdHex === paraTextId)?.visible,
        "React Checkpoint v1 -> v2 live",
      );

      // Extra edit after unsubscribe does NOT trigger feed callback
      await adminStore.executeStep({
        kind: "insertText",
        textIdHex: paraTextId,
        scalarIndex: "React Checkpoint v1 -> v2 live".length,
        text: "!",
      });
      await waitUntil(
        () => readerStore.getSnapshot().stateHashHex === adminStore.getSnapshot().stateHashHex,
        5000,
        "reader stateHash sync",
      );
      assert.equal(feedCursors.length, countAtUnsub);

      // 5. Delete non-existent checkpoint returns deleted: false idempotently
      const missingDel = await adminStore.deleteCheckpoint(randomNonZeroId16Hex());
      assert.equal(missingDel.deleted, false);

      // 6. Seal from checkpoint -> verify successor scope2 has exact v1 content
      const lineage = await adminStore.sealFromCheckpoint(
        ckpt.checkpointIdHex,
        docId,
        scope2Id,
      );
      assert.equal(lineage.seal?.successorScopeIdHex, scope2Id);
      assert.ok(lineage.successorIdMap != null);
      const mappedTextId = lineage.successorIdMap.texts.get(paraTextId)!;
      assert.ok(mappedTextId);

      // PlanReapply over checkpoint restore is refused with PolicyRefused
      await assert.rejects(
        () => adminStore.planRefusedCommandsReapplication([]),
        (err: unknown) => isArcaError(err) && err.code === "PolicyRefused",
      );

      await successorStore.connect(relay.url);
      const succDoc = await successorStore.readDocument();
      assert.equal(
        succDoc.texts.find((t) => t.textIdHex === mappedTextId)?.visible,
        "React Checkpoint v1",
      );
    } finally {
      adminStore.dispose();
      readerStore.dispose();
      successorStore.dispose();
      await relay.close();
      rmSync(dataDir, { recursive: true, force: true });
    }
  });
});
