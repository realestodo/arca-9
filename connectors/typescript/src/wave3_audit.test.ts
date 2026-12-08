import assert from "node:assert/strict";
import test, { describe } from "node:test";

import {
  ArcaDeviceActorLeaseManager,
  ArcaDocumentSession,
  ArcaRelaySyncSession,
  ArcaRuntime,
  ArcaThinClient,
  ArcaWireFrameType,
  ATOMIC_GROUP_EXTENSION_KIND,
  Cbor,
  SUCCESSOR_ID_MAP_VERSION,
  WIRE_PROTOCOL_VERSION,
  computeChangeIdHex,
  computeSnapshotBlobHashHex,
  createCatchUpBatchFrame,
  createChangeBatchFrame,
  createMemoryDeviceActorLock,
  createMemoryDeviceActorStorage,
  createReadStreamChunkFrame,
  createSnapshotChunkFrame,
  createSnapshotStartFrame,
  decodeCborRoot,
  decodePatchListV1,
  decodeSuccessorIdMap,
  decodeWireFrame,
  encodeCborValue,
  encodePatchListV1,
  encodeSuccessorIdMap,
  encodeWireFrame,
  extractAtomicGroupExtension,
  extractSnapshotCoverage,
  hexToFixedBytes,
  isArcaError,
  preconditionStateHashEquals,
  randomNonZeroId16Hex,
  type ArcaDeviceActorLock,
  type ArcaDeviceActorLockHandle,
  type ArcaDeviceActorStorage,
  type ArcaThinPatchEvent,
  type ArcaWireFrame,
  type ArcaWireFramePayload,
  type CborValue,
  type WebSocketLike,
} from "./index";

function idHex(byte: number): string {
  return byte.toString(16).padStart(2, "0").repeat(16);
}

function id16FromIndex(index: number): string {
  return index.toString(16).padStart(32, "0");
}

function hashHex(byte: number): string {
  return byte.toString(16).padStart(2, "0").repeat(32);
}

class AuditFakeSocket implements WebSocketLike {
  binaryType = "arraybuffer";
  readyState = 0;
  readonly sent: ArcaWireFrame[] = [];
  readonly sentBytes: Uint8Array[] = [];
  onSend?: (frame: ArcaWireFrame, rawBytes: Uint8Array) => void;
  private readonly listeners = new Map<string, Set<(event: unknown) => void>>();
  private readonly frameWaiters: Array<() => void> = [];
  private attachedResolve: (() => void) | null = null;
  readonly attached: Promise<void>;

  constructor() {
    this.attached = new Promise<void>((resolve) => {
      this.attachedResolve = resolve;
    });
  }

  send(data: Uint8Array | ArrayBuffer): void {
    const raw =
      data instanceof Uint8Array
        ? new Uint8Array(data)
        : new Uint8Array(data);
    const frame = decodeWireFrame(raw);
    this.sentBytes.push(raw);
    this.sent.push(frame);
    this.onSend?.(frame, raw);
    const waiters = this.frameWaiters.splice(0, this.frameWaiters.length);
    for (const wake of waiters) {
      wake();
    }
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
    if (type === "close" && this.attachedResolve !== null) {
      const resolve = this.attachedResolve;
      this.attachedResolve = null;
      resolve();
    }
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

  frame(index: number): ArcaWireFrame {
    const frame = this.sent[index];
    assert.ok(frame, `expected sent frame at index ${index}`);
    return frame;
  }

  async waitForFrame(index: number): Promise<ArcaWireFrame> {
    while (this.sent.length <= index) {
      await new Promise<void>((resolve) => {
        this.frameWaiters.push(resolve);
      });
    }
    return this.sent[index]!;
  }

  async deliver(frame: ArcaWireFrame): Promise<void> {
    this.emit("message", { data: encodeWireFrame(frame) });
    await new Promise<void>((resolve) => setImmediate(resolve));
  }

  private emit(type: string, event: unknown): void {
    for (const listener of [...(this.listeners.get(type) ?? [])]) {
      listener(event);
    }
  }
}

function frameTypeForPayload(payload: ArcaWireFramePayload): ArcaWireFrameType {
  switch (payload.kind) {
    case "serverHello":
      return ArcaWireFrameType.ServerHello;
    case "ack":
      return ArcaWireFrameType.Ack;
    case "nack":
      return ArcaWireFrameType.Nack;
    case "serverOpen":
      return ArcaWireFrameType.ServerOpen;
    case "readResponse":
      return ArcaWireFrameType.ReadResponse;
    case "commandResponse":
      return ArcaWireFrameType.CommandResponse;
    case "patchPush":
      return ArcaWireFrameType.PatchPush;
    case "catchUpBatch":
      return ArcaWireFrameType.CatchUpBatch;
    case "snapshotStart":
      return ArcaWireFrameType.SnapshotStart;
    case "snapshotChunk":
      return ArcaWireFrameType.SnapshotChunk;
    case "changeBatch":
      return ArcaWireFrameType.ChangeBatch;
    case "readStreamChunk":
      return ArcaWireFrameType.ReadStreamChunk;
    default:
      throw new Error(`Unsupported test reply payload kind: ${payload.kind}`);
  }
}

function relayReply(
  request: ArcaWireFrame,
  payload: ArcaWireFramePayload,
  overrideSessionIdHex?: string,
): ArcaWireFrame {
  return {
    protocolVersion: WIRE_PROTOCOL_VERSION,
    frameType: frameTypeForPayload(payload),
    sessionIdHex: overrideSessionIdHex ?? request.sessionIdHex,
    documentIdHex: request.documentIdHex,
    scopeIdHex: request.scopeIdHex,
    requestId: request.requestId,
    payload,
    checksum: null,
  };
}

function fakeServerHelloPayload(
  document: ArcaDocumentSession,
  stateHashOverride?: string,
): Extract<ArcaWireFramePayload, { kind: "serverHello" }> {
  return {
    kind: "serverHello",
    maxFrameBytes: 1024 * 1024,
    presence: true,
    changeBodyVersion: 2,
    canonicalStateEpoch: 4,
    snapshotBlobVersion: 4,
    stateHashHex: stateHashOverride ?? document.stateHashHex(),
    officialRegistrySha256Hex: document.officialRegistrySha256Hex(),
    stateProfiles: document.stateProfiles(),
  };
}

function nackPayload(
  code: string,
  diagnostic = "",
): Extract<ArcaWireFramePayload, { kind: "nack" }> {
  return {
    kind: "nack",
    code,
    diagnostic,
    artifact: null,
    offeredVersions: [],
    supportedVersions: [],
    requiredStateProfiles: [],
    requiredOfficialRegistrySha256Hex: null,
  };
}

function tagChangeWithAtomicGroup(
  changeBytes: Uint8Array,
  groupIdHex: string,
  index: number,
  count: number,
): Uint8Array {
  const root = decodeCborRoot(changeBytes);
  assert.equal(root.kind, "array");
  assert.equal(root.value.length, 9);
  const metadata = root.value[7]!;
  assert.equal(metadata.kind, "map");
  const filteredEntries = metadata.value.filter(
    ([k]) => !(k.kind === "uint" && k.value === 255n),
  );
  const extMap = Cbor.map([
    [Cbor.text("kind"), Cbor.text(ATOMIC_GROUP_EXTENSION_KIND)],
    [Cbor.text("count"), Cbor.uint(count)],
    [Cbor.text("index"), Cbor.uint(index)],
    [Cbor.text("group_id"), Cbor.bytes(hexToFixedBytes(groupIdHex, 16))],
  ]);
  const updated = [...root.value];
  updated[7] = Cbor.map([...filteredEntries, [Cbor.uint(255), extMap]]);
  const tagged = encodeCborValue(Cbor.array(updated));
  const decoded = extractAtomicGroupExtension(tagged);
  assert.ok(decoded, "tagged change must carry valid arcanine.atomic-group.v1");
  assert.equal(decoded.groupIdHex, groupIdHex.toLowerCase());
  assert.equal(decoded.index, index);
  assert.equal(decoded.count, count);
  return tagged;
}

function encodeFakeSubtreeView(
  rootIdHex: string,
  childCount: number,
): Uint8Array {
  const defHash = hexToFixedBytes(hashHex(0x42), 32);
  const rootBytes = hexToFixedBytes(rootIdHex, 16);
  const childIds: string[] = [];
  for (let i = 0; i < childCount; i += 1) {
    childIds.push(id16FromIndex(i + 2));
  }
  const rootSlots: CborValue[] =
    childIds.length > 0
      ? [
          Cbor.array([
            Cbor.text("body"),
            Cbor.array(childIds.map((id) => Cbor.bytes(hexToFixedBytes(id, 16)))),
          ]),
        ]
      : [];
  const components: CborValue[] = [
    Cbor.array([
      Cbor.bytes(rootBytes),
      Cbor.array([
        Cbor.text("core.section"),
        Cbor.uint(1),
        Cbor.bytes(defHash),
      ]),
      Cbor.array([Cbor.uint(0), Cbor.array([Cbor.uint(0)]), Cbor.uint(0)]),
      Cbor.map([]),
      Cbor.array(rootSlots),
    ]),
  ];
  for (let i = 0; i < childIds.length; i += 1) {
    const cidBytes = hexToFixedBytes(childIds[i]!, 16);
    components.push(
      Cbor.array([
        Cbor.bytes(cidBytes),
        Cbor.array([
          Cbor.text("core.paragraph"),
          Cbor.uint(1),
          Cbor.bytes(defHash),
        ]),
        Cbor.array([
          Cbor.uint(0),
          Cbor.array([Cbor.uint(1), Cbor.bytes(rootBytes), Cbor.text("body")]),
          Cbor.uint(i),
        ]),
        Cbor.map([]),
        Cbor.array([]),
      ]),
    );
  }
  return encodeCborValue(
    Cbor.array([
      Cbor.bytes(rootBytes),
      Cbor.array(components),
      Cbor.array([]),
      Cbor.array([]),
    ]),
  );
}

describe("Wave 3 Adversarial Audit Regression Suite (B1, M3, m4, m5b, m5c, P-U)", () => {
  test("B1(a): pre-send ambiguous persisted before ws.send(), cleared after Ack, hard crash mid-flight -> Tab 2 rotates (0 ActorFork), plus ConditionalChangeBatch & ChangeGroup & async storage", async () => {
    const docId = idHex(0x11);
    const scopeId = idHex(0x12);
    const storageMap = new Map<string, string>();
    const eventLog: string[] = [];
    const spyStorage: ArcaDeviceActorStorage = {
      get(key: string): string | null {
        return storageMap.get(key) ?? null;
      },
      set(key: string, value: string): void {
        const parsed = JSON.parse(value) as {
          actorIdHex: string;
          ambiguous: boolean;
        };
        eventLog.push(`storage.set:ambiguous=${String(parsed.ambiguous)}`);
        storageMap.set(key, value);
      },
      delete(key: string): void {
        storageMap.delete(key);
      },
    };

    const heldKeys = new Set<string>();
    const killableLock: ArcaDeviceActorLock = {
      tryAcquire(key: string): Promise<ArcaDeviceActorLockHandle | null> {
        if (heldKeys.has(key)) {
          return Promise.resolve(null);
        }
        heldKeys.add(key);
        let released = false;
        return Promise.resolve({
          key,
          release(): void {
            if (released) {
              return;
            }
            released = true;
            heldKeys.delete(key);
          },
        });
      },
    };

    const mgr = new ArcaDeviceActorLeaseManager({
      storage: spyStorage,
      lock: killableLock,
    });
    const storageKey = mgr.storageKey(docId, scopeId);

    const verifier = ArcaRuntime.create({
      documentIdHex: docId,
      scopeIdHex: scopeId,
      actorIdHex: idHex(0x1f),
    });
    const doc1 = ArcaDocumentSession.create({
      documentIdHex: docId,
      scopeIdHex: scopeId,
      actorIdHex: randomNonZeroId16Hex(),
    });
    const sock1 = new AuditFakeSocket();
    sock1.onSend = (frame) => {
      eventLog.push(`ws.send:${frame.payload.kind}`);
    };
    const sync1 = new ArcaRelaySyncSession({
      sessionIdHex: randomNonZeroId16Hex(),
      document: doc1,
      webSocketFactory: () => sock1,
      deviceActor: mgr,
    });

    try {
      const connectP = sync1.connect("ws://fake-relay");
      await sock1.attached;
      sock1.open();
      await sock1.deliver(
        relayReply(sock1.frame(0), fakeServerHelloPayload(doc1)),
      );
      await connectP;

      const actorA = doc1.ids.actorIdHex;
      assert.equal(sync1.deviceActorLease()!.actorIdHex, actorA);
      const cleanRecord = JSON.parse(storageMap.get(storageKey)!) as {
        actorIdHex: string;
        ambiguous: boolean;
      };
      assert.equal(cleanRecord.actorIdHex, actorA);
      assert.equal(cleanRecord.ambiguous, false);

      // 1. Pre-send ambiguous persistence strictly BEFORE ws.send(), cleared on Ack!
      eventLog.length = 0;
      const textId = doc1.createRootText().created[0]!.idHex;
      const batch1 = sock1.frame(1);
      assert.equal(batch1.payload.kind, "changeBatch");
      const setAmbigIdx = eventLog.indexOf("storage.set:ambiguous=true");
      const sendBatchIdx = eventLog.indexOf("ws.send:changeBatch");
      assert.ok(
        setAmbigIdx >= 0 && sendBatchIdx > setAmbigIdx,
        `expected storage.set(ambiguous=true) before ws.send(changeBatch), got ${JSON.stringify(eventLog)}`,
      );
      assert.equal(
        (JSON.parse(storageMap.get(storageKey)!) as { ambiguous: boolean })
          .ambiguous,
        true,
      );

      verifier.applyChanges(batch1.payload.changes);
      await sock1.deliver(
        relayReply(batch1, {
          kind: "ack",
          durableIdsHex: batch1.payload.changes.map(computeChangeIdHex),
          existingIdsHex: [],
        }),
      );
      assert.equal(
        (JSON.parse(storageMap.get(storageKey)!) as { ambiguous: boolean })
          .ambiguous,
        false,
        "Ack quiescence must clear ambiguous back to false",
      );

      // 2. Hard crash mid-flight: Tab 1 sends change (A, seq=2) then dies WITHOUT disconnect()/onClose()!
      doc1.insertText(textId, 0, "crash-flight");
      const inflightBatch = sock1.frame(2);
      assert.equal(inflightBatch.payload.kind, "changeBatch");
      // Relay receives and admits Tab 1's change before Tab 1 dies!
      verifier.applyChanges(inflightBatch.payload.changes);
      // Verify storage is ALREADY ambiguous=true before any close/disconnect runs.
      assert.equal(
        (JSON.parse(storageMap.get(storageKey)!) as { ambiguous: boolean })
          .ambiguous,
        true,
      );
      // Simulate browser Web Lock release on hard tab kill (NO disconnect(), NO onClose()!).
      heldKeys.delete(storageKey);

      // 3. Tab 2 opens on the same device storage + lock after Tab 1 hard-crashed.
      const verifierSnap = verifier.snapshot();
      const doc2 = ArcaDocumentSession.fromSnapshot(
        verifierSnap.snapshotBlobBytes,
        randomNonZeroId16Hex(),
      );
      const sock2 = new AuditFakeSocket();
      const sync2 = new ArcaRelaySyncSession({
        sessionIdHex: randomNonZeroId16Hex(),
        document: doc2,
        webSocketFactory: () => sock2,
        deviceActor: mgr,
      });
      try {
        const c2 = sync2.connect("ws://fake-relay");
        await sock2.attached;
        sock2.open();
        await sock2.deliver(
          relayReply(sock2.frame(0), fakeServerHelloPayload(doc2)),
        );
        await c2;

        const lease2 = sync2.deviceActorLease()!;
        assert.equal(lease2.reused, false);
        assert.equal(lease2.rotatedReason, "ambiguous-prior-session");
        assert.notEqual(doc2.ids.actorIdHex, actorA);

        doc2.insertText(textId, 12, "-tab2");
        const tab2Batch = sock2.frame(1);
        assert.equal(tab2Batch.payload.kind, "changeBatch");
        verifier.applyChanges(tab2Batch.payload.changes);
        await sock2.deliver(
          relayReply(tab2Batch, {
            kind: "ack",
            durableIdsHex: tab2Batch.payload.changes.map(computeChangeIdHex),
            existingIdsHex: [],
          }),
        );

        assert.equal(verifier.visibleText(textId), "crash-flight-tab2");
        const cov = extractSnapshotCoverage(
          verifier.snapshot().snapshotBlobBytes,
        );
        assert.equal(
          cov.quarantinedHex.size,
          0,
          "expected 0 ActorFork / quarantined changes after hard crash mid-flight",
        );

        // 4. ConditionalChangeBatch persists ambiguous before ws.send() and stays ambiguous on PreconditionFailed!
        const actorB = doc2.ids.actorIdHex;
        eventLog.length = 0;
        sock2.onSend = (frame) => {
          eventLog.push(`ws.send:${frame.payload.kind}`);
        };
        const condCommit = doc2.insertText(textId, 17, "!");
        // Drain outbound or acknowledge it first so we test sendConditionalChanges cleanly.
        const drainBatch = sock2.frame(2);
        assert.equal(drainBatch.payload.kind, "changeBatch");
        await sock2.deliver(
          relayReply(drainBatch, {
            kind: "ack",
            durableIdsHex: drainBatch.payload.changes.map(computeChangeIdHex),
            existingIdsHex: [],
          }),
        );
        eventLog.length = 0;
        const condPromise = sync2.sendConditionalChanges(
          [condCommit.outboundChange],
          [preconditionStateHashEquals(hashHex(0x99))],
        );
        const condFrame = await sock2.waitForFrame(3);
        assert.equal(condFrame.payload.kind, "conditionalChangeBatch");
        assert.ok(
          eventLog.indexOf("storage.set:ambiguous=true") >= 0 &&
            eventLog.indexOf("ws.send:conditionalChangeBatch") >
              eventLog.indexOf("storage.set:ambiguous=true"),
          "ConditionalChangeBatch must persist ambiguous=true before ws.send()",
        );
        const condReject = assert.rejects(condPromise, (err: unknown) => {
          return isArcaError(err) && err.code === "PreconditionFailed";
        });
        await sock2.deliver(
          relayReply(
            condFrame,
            nackPayload("PreconditionFailed", "state hash mismatch"),
          ),
        );
        await condReject;
        const afterCondNack = JSON.parse(storageMap.get(storageKey)!) as {
          actorIdHex: string;
          ambiguous: boolean;
        };
        assert.equal(afterCondNack.actorIdHex, actorB);
        assert.equal(
          afterCondNack.ambiguous,
          true,
          "Rejected ConditionalChangeBatch must leave device actor ambiguous=true",
        );

        // 5. sendChangeGroup also persists ambiguous=true before ws.send(ChangeGroupStart)!
        eventLog.length = 0;
        const groupPromise = sync2.sendChangeGroup(randomNonZeroId16Hex(), [
          condCommit.outboundChange,
        ]);
        const groupStart = await sock2.waitForFrame(4);
        assert.equal(groupStart.payload.kind, "changeGroupStart");
        assert.ok(
          eventLog.indexOf("storage.set:ambiguous=true") >= 0 &&
            eventLog.indexOf("ws.send:changeGroupStart") >
              eventLog.indexOf("storage.set:ambiguous=true"),
          "sendChangeGroup must persist ambiguous=true before ws.send(ChangeGroupStart)",
        );
        await sock2.deliver(
          relayReply(groupStart, {
            kind: "ack",
            durableIdsHex: [],
            existingIdsHex: [computeChangeIdHex(condCommit.outboundChange)],
          }),
        );
        await groupPromise;
        // Because a prior ConditionalChangeBatch was rejected on this lease, ambiguous stays true!
        assert.equal(
          (JSON.parse(storageMap.get(storageKey)!) as { ambiguous: boolean })
            .ambiguous,
          true,
          "Subsequent Ack must not clear ambiguous after a rejected write on the same lease",
        );
      } finally {
        sync2.dispose();
        doc2.free();
      }

      // 6. Async storage (IndexedDB-like) waits for storage.set(ambiguous=true) before ws.send()!
      const asyncOrder: string[] = [];
      const asyncStore = new Map<string, string>();
      const asyncGate: {
        blockNext: boolean;
        release: (() => void) | null;
      } = {
        blockNext: false,
        release: null,
      };
      const asyncStorage: ArcaDeviceActorStorage = {
        async get(key: string): Promise<string | null> {
          return asyncStore.get(key) ?? null;
        },
        set(key: string, value: string): Promise<void> {
          const parsed = JSON.parse(value) as { ambiguous: boolean };
          if (asyncGate.blockNext && parsed.ambiguous) {
            asyncGate.blockNext = false;
            return new Promise<void>((resolve) => {
              asyncGate.release = () => {
                asyncStore.set(key, value);
                asyncOrder.push("async-storage.set:ambiguous=true");
                resolve();
              };
            });
          }
          asyncStore.set(key, value);
          return Promise.resolve();
        },
        async delete(key: string): Promise<void> {
          asyncStore.delete(key);
        },
      };
      const asyncDoc = ArcaDocumentSession.create({
        documentIdHex: docId,
        scopeIdHex: scopeId,
        actorIdHex: randomNonZeroId16Hex(),
      });
      const asyncSock = new AuditFakeSocket();
      asyncSock.onSend = (frame) => {
        asyncOrder.push(`ws.send:${frame.payload.kind}`);
      };
      const asyncSync = new ArcaRelaySyncSession({
        sessionIdHex: randomNonZeroId16Hex(),
        document: asyncDoc,
        webSocketFactory: () => asyncSock,
        deviceActor: {
          storage: asyncStorage,
          lock: createMemoryDeviceActorLock(),
        },
      });
      try {
        const ca = asyncSync.connect("ws://fake-relay");
        await asyncSock.attached;
        asyncSock.open();
        await asyncSock.deliver(
          relayReply(asyncSock.frame(0), fakeServerHelloPayload(asyncDoc)),
        );
        await ca;

        asyncOrder.length = 0;
        asyncGate.blockNext = true;
        asyncDoc.createRootText();
        // ws.send MUST NOT have fired yet because async storage.set has not resolved!
        assert.equal(asyncSock.sent.length, 1);
        assert.ok(asyncGate.release !== null);
        asyncGate.release();
        const sentAsyncBatch = await asyncSock.waitForFrame(1);
        assert.equal(sentAsyncBatch.payload.kind, "changeBatch");
        assert.deepEqual(asyncOrder, [
          "async-storage.set:ambiguous=true",
          "ws.send:changeBatch",
        ]);
      } finally {
        asyncSync.dispose();
        asyncDoc.free();
      }
    } finally {
      sync1.dispose();
      doc1.free();
      verifier.free();
    }
  });

  test("B1(b): disconnect() rotates document actor off device actor A BEFORE lock release -> Tab 2 reuses A -> offline Tab 1 edit + reconnect produces 0 ActorFork", async () => {
    const docId = idHex(0x21);
    const scopeId = idHex(0x22);
    const storage = createMemoryDeviceActorStorage();
    const baseLock = createMemoryDeviceActorLock();

    const verifier = ArcaRuntime.create({
      documentIdHex: docId,
      scopeIdHex: scopeId,
      actorIdHex: idHex(0x2f),
    });
    const doc1 = ArcaDocumentSession.create({
      documentIdHex: docId,
      scopeIdHex: scopeId,
      actorIdHex: randomNonZeroId16Hex(),
    });
    const lockReleaseState: { actorAtRelease: string | null } = {
      actorAtRelease: null,
    };
    const observingLock: ArcaDeviceActorLock = {
      async tryAcquire(key: string): Promise<ArcaDeviceActorLockHandle | null> {
        const inner = await baseLock.tryAcquire(key);
        if (!inner) {
          return null;
        }
        return {
          key: inner.key,
          release(): void | Promise<void> {
            if (!doc1.isDisposed()) {
              lockReleaseState.actorAtRelease = doc1.ids.actorIdHex;
            }
            return inner.release();
          },
        };
      },
    };

    const sock1 = new AuditFakeSocket();
    const sync1 = new ArcaRelaySyncSession({
      sessionIdHex: randomNonZeroId16Hex(),
      document: doc1,
      webSocketFactory: () => sock1,
      deviceActor: { storage, lock: observingLock },
    });

    try {
      const c1 = sync1.connect("ws://fake-relay");
      await sock1.attached;
      sock1.open();
      await sock1.deliver(
        relayReply(sock1.frame(0), fakeServerHelloPayload(doc1)),
      );
      await c1;

      const actorA = doc1.ids.actorIdHex;
      const textId = doc1.createRootText().created[0]!.idHex;
      const b1 = sock1.frame(1);
      assert.equal(b1.payload.kind, "changeBatch");
      verifier.applyChanges(b1.payload.changes);
      await sock1.deliver(
        relayReply(b1, {
          kind: "ack",
          durableIdsHex: b1.payload.changes.map(computeChangeIdHex),
          existingIdsHex: [],
        }),
      );

      // Disconnect Tab 1 cleanly: doc1 MUST rotate off A BEFORE lock release!
      sync1.disconnect();
      assert.ok(lockReleaseState.actorAtRelease !== null);
      assert.notEqual(
        lockReleaseState.actorAtRelease,
        actorA,
        "document actor must rotate off shared device actor A BEFORE lock release",
      );
      assert.notEqual(doc1.ids.actorIdHex, actorA);

      // Tab 2 opens, acquires lock, reuses actor A, and commits!
      const doc2 = ArcaDocumentSession.fromSnapshot(
        verifier.snapshot().snapshotBlobBytes,
        randomNonZeroId16Hex(),
      );
      const sock2 = new AuditFakeSocket();
      const sync2 = new ArcaRelaySyncSession({
        sessionIdHex: randomNonZeroId16Hex(),
        document: doc2,
        webSocketFactory: () => sock2,
        deviceActor: { storage, lock: baseLock },
      });
      let tab2Change: Uint8Array;
      try {
        const c2 = sync2.connect("ws://fake-relay");
        await sock2.attached;
        sock2.open();
        await sock2.deliver(
          relayReply(sock2.frame(0), fakeServerHelloPayload(doc2)),
        );
        await c2;

        assert.equal(sync2.deviceActorLease()!.reused, true);
        assert.equal(doc2.ids.actorIdHex, actorA);

        const tab2Res = doc2.insertText(textId, 0, "tab2-");
        tab2Change = tab2Res.outboundChange;
        const b2 = sock2.frame(1);
        assert.equal(b2.payload.kind, "changeBatch");
        verifier.applyChanges(b2.payload.changes);
        await sock2.deliver(
          relayReply(b2, {
            kind: "ack",
            durableIdsHex: b2.payload.changes.map(computeChangeIdHex),
            existingIdsHex: [],
          }),
        );

        // Now disconnected Tab 1 makes an offline edit on the still-open doc1!
        const offlineActor = doc1.ids.actorIdHex;
        assert.notEqual(offlineActor, actorA);
        doc1.insertText(textId, 0, "tab1-offline");

        // Tab 1 reconnects (while Tab 2 holds lock -> lock-busy), catches up Tab 2's change, and flushes!
        const sock1Reconnect = new AuditFakeSocket();
        const sync1b = new ArcaRelaySyncSession({
          sessionIdHex: randomNonZeroId16Hex(),
          document: doc1,
          webSocketFactory: () => sock1Reconnect,
          deviceActor: { storage, lock: baseLock },
        });
        try {
          const cr = sync1b.connect("ws://fake-relay");
          await sock1Reconnect.attached;
          sock1Reconnect.open();
          await sock1Reconnect.deliver(
            relayReply(
              sock1Reconnect.frame(0),
              fakeServerHelloPayload(doc1, verifier.stateHashHex()),
            ),
          );
          const vs = await sock1Reconnect.waitForFrame(1);
          assert.equal(vs.payload.kind, "versionSummary");
          await sock1Reconnect.deliver(
            createCatchUpBatchFrame({
              sessionIdHex: vs.sessionIdHex,
              documentIdHex: vs.documentIdHex,
              scopeIdHex: vs.scopeIdHex!,
              requestId: vs.requestId!,
              changes: [tab2Change],
              done: true,
              stateHashHex: verifier.stateHashHex(),
            }),
          );
          await cr;

          const flushed = await sock1Reconnect.waitForFrame(2);
          assert.equal(flushed.payload.kind, "changeBatch");
          verifier.applyChanges(flushed.payload.changes);
          assert.ok(verifier.visibleText(textId).includes("tab2-"));
          assert.ok(verifier.visibleText(textId).includes("tab1-offline"));
          const cov = extractSnapshotCoverage(
            verifier.snapshot().snapshotBlobBytes,
          );
          assert.equal(
            cov.quarantinedHex.size,
            0,
            "expected 0 ActorFork after Tab 1 disconnect -> Tab 2 reuse -> Tab 1 offline edit",
          );
        } finally {
          sync1b.dispose();
        }
      } finally {
        sync2.dispose();
        doc2.free();
      }
    } finally {
      sync1.dispose();
      doc1.free();
      verifier.free();
    }
  });

  test("B1(c): ambiguous drop + auto-reconnect AND pre-catch-up offline edits rotate document off retired actor A (0 ActorFork)", async () => {
    const docId = idHex(0x31);
    const scopeId = idHex(0x32);
    const storage = createMemoryDeviceActorStorage();
    const lock = createMemoryDeviceActorLock();
    const mgr = new ArcaDeviceActorLeaseManager({ storage, lock });

    // 0. Verify ArcaDeviceActorLease.onLocalCommitBeforeCatchUp() is idempotent.
    const lUnit = await mgr.acquire(docId, scopeId);
    const initialUnitActor = lUnit.actorIdHex;
    const firstRot = await lUnit.onLocalCommitBeforeCatchUp();
    const secondRot = await lUnit.onLocalCommitBeforeCatchUp();
    assert.notEqual(firstRot, initialUnitActor);
    assert.equal(
      secondRot,
      firstRot,
      "onLocalCommitBeforeCatchUp() must be idempotent across repeated calls",
    );
    await lUnit.release();

    // 1. Ambiguous drop + auto-reconnect rotates doc1 off retired actor A.
    const verifier = ArcaRuntime.create({
      documentIdHex: docId,
      scopeIdHex: scopeId,
      actorIdHex: idHex(0x3f),
    });
    const doc1 = ArcaDocumentSession.create({
      documentIdHex: docId,
      scopeIdHex: scopeId,
      actorIdHex: randomNonZeroId16Hex(),
    });
    const sockets: AuditFakeSocket[] = [];
    const scheduledRetries: Array<() => void> = [];
    const sync1 = new ArcaRelaySyncSession({
      sessionIdHex: randomNonZeroId16Hex(),
      document: doc1,
      autoReconnect: true,
      retryScheduler: (retry) => {
        scheduledRetries.push(retry);
        return () => {};
      },
      webSocketFactory: () => {
        const s = new AuditFakeSocket();
        sockets.push(s);
        return s;
      },
      deviceActor: {
        storage: createMemoryDeviceActorStorage(),
        lock: createMemoryDeviceActorLock(),
      },
    });

    try {
      const c1 = sync1.connect("ws://fake-relay");
      while (sockets.length === 0) {
        await new Promise<void>((r) => setImmediate(r));
      }
      const s1 = sockets[0]!;
      await s1.attached;
      s1.open();
      await s1.deliver(relayReply(s1.frame(0), fakeServerHelloPayload(doc1)));
      await c1;

      const actorA = doc1.ids.actorIdHex;
      const textId = doc1.createRootText().created[0]!.idHex;
      const bRoot = s1.frame(1);
      assert.equal(bRoot.payload.kind, "changeBatch");
      verifier.applyChanges(bRoot.payload.changes);
      await s1.deliver(
        relayReply(bRoot, {
          kind: "ack",
          durableIdsHex: bRoot.payload.changes.map(computeChangeIdHex),
          existingIdsHex: [],
        }),
      );

      // Commit inflight change on A, then drop socket BEFORE Ack!
      doc1.insertText(textId, 0, "before-drop");
      const bInflight = s1.frame(2);
      assert.equal(bInflight.payload.kind, "changeBatch");
      verifier.applyChanges(bInflight.payload.changes);
      s1.close();

      assert.equal(scheduledRetries.length, 1);
      scheduledRetries[0]!();
      while (sockets.length < 2) {
        await new Promise<void>((r) => setImmediate(r));
      }
      const s2 = sockets[1]!;
      await s2.attached;
      s2.open();
      await s2.deliver(
        relayReply(
          s2.frame(0),
          fakeServerHelloPayload(doc1, verifier.stateHashHex()),
        ),
      );
      // Since localHash === verifier.stateHashHex() (both contain before-drop), connect completes immediately!
      await new Promise<void>((r) => setImmediate(r));
      assert.equal(sync1.getSnapshot().status, "connected");
      assert.notEqual(
        doc1.ids.actorIdHex,
        actorA,
        "after ambiguous drop + auto-reconnect, document must rotate off retired actor A",
      );
      assert.equal(doc1.ids.actorIdHex, sync1.deviceActorLease()!.actorIdHex);

      // Flush requeued batch + commit a new edit after reconnect.
      const reSent = await s2.waitForFrame(1);
      assert.equal(reSent.payload.kind, "changeBatch");
      await s2.deliver(
        relayReply(reSent, {
          kind: "ack",
          durableIdsHex: [],
          existingIdsHex: reSent.payload.changes.map(computeChangeIdHex),
        }),
      );
      doc1.insertText(textId, 11, "-after-drop");
      const afterDropBatch = s2.frame(2);
      assert.equal(afterDropBatch.payload.kind, "changeBatch");
      verifier.applyChanges(afterDropBatch.payload.changes);
      assert.equal(verifier.visibleText(textId), "before-drop-after-drop");
      assert.equal(
        extractSnapshotCoverage(verifier.snapshot().snapshotBlobBytes)
          .quarantinedHex.size,
        0,
      );

      // 2. Pre-connect AND mid-catch-up offline edits both rotate document off retired actor A!
      const preStorage = createMemoryDeviceActorStorage();
      const preLock = createMemoryDeviceActorLock();
      const preMgr = new ArcaDeviceActorLeaseManager({
        storage: preStorage,
        lock: preLock,
      });
      const seededLease = await preMgr.acquire(docId, scopeId);
      const retiredA = seededLease.actorIdHex;
      await seededLease.markCaughtUp();
      await seededLease.release();

      // 2a: Pre-connect offline edit when doc starts on retiredA!
      const preDoc = ArcaDocumentSession.fromSnapshot(
        verifier.snapshot().snapshotBlobBytes,
        retiredA,
      );
      preDoc.insertText(textId, 0, "pre-connect:");
      const preSock = new AuditFakeSocket();
      const preSync = new ArcaRelaySyncSession({
        sessionIdHex: randomNonZeroId16Hex(),
        document: preDoc,
        webSocketFactory: () => preSock,
        deviceActor: preMgr,
      });
      try {
        const cp = preSync.connect("ws://fake-relay");
        await preSock.attached;
        preSock.open();
        await preSock.deliver(
          relayReply(
            preSock.frame(0),
            fakeServerHelloPayload(preDoc, verifier.stateHashHex()),
          ),
        );
        const vs = await preSock.waitForFrame(1);
        assert.equal(vs.payload.kind, "versionSummary");
        await preSock.deliver(
          createCatchUpBatchFrame({
            sessionIdHex: vs.sessionIdHex,
            documentIdHex: vs.documentIdHex,
            scopeIdHex: vs.scopeIdHex!,
            requestId: vs.requestId!,
            changes: [],
            done: true,
            stateHashHex: verifier.stateHashHex(),
          }),
        );
        await cp;
        assert.notEqual(
          preDoc.ids.actorIdHex,
          retiredA,
          "pre-connect offline edit must rotate document off retiredA",
        );
        assert.equal(
          preDoc.ids.actorIdHex,
          preSync.deviceActorLease()!.actorIdHex,
        );
        assert.equal(
          preSync.deviceActorLease()!.rotatedReason,
          "local-edit-before-catchup",
        );
      } finally {
        preSync.dispose();
        preDoc.free();
      }

      // 2b: Mid-catch-up offline edit while VersionSummary is in flight!
      const midStorage = createMemoryDeviceActorStorage();
      const midLock = createMemoryDeviceActorLock();
      const midMgr = new ArcaDeviceActorLeaseManager({
        storage: midStorage,
        lock: midLock,
      });
      const midSeedLease = await midMgr.acquire(docId, scopeId);
      const midRetiredA = midSeedLease.actorIdHex;
      await midSeedLease.markCaughtUp();
      await midSeedLease.release();

      const midDoc = ArcaDocumentSession.fromSnapshot(
        verifier.snapshot().snapshotBlobBytes,
        midRetiredA,
      );
      const midSock = new AuditFakeSocket();
      const midSync = new ArcaRelaySyncSession({
        sessionIdHex: randomNonZeroId16Hex(),
        document: midDoc,
        webSocketFactory: () => midSock,
        deviceActor: midMgr,
      });
      try {
        const cm = midSync.connect("ws://fake-relay");
        await midSock.attached;
        midSock.open();
        await midSock.deliver(
          relayReply(
            midSock.frame(0),
            fakeServerHelloPayload(midDoc, hashHex(0x77)),
          ),
        );
        const vs = await midSock.waitForFrame(1);
        assert.equal(vs.payload.kind, "versionSummary");
        // Commit locally WHILE catch-up is still in flight!
        midDoc.insertText(textId, 0, "mid-catchup:");
        await midSock.deliver(
          createCatchUpBatchFrame({
            sessionIdHex: vs.sessionIdHex,
            documentIdHex: vs.documentIdHex,
            scopeIdHex: vs.scopeIdHex!,
            requestId: vs.requestId!,
            changes: [],
            done: true,
            stateHashHex: verifier.stateHashHex(),
          }),
        );
        await cm;
        assert.notEqual(
          midDoc.ids.actorIdHex,
          midRetiredA,
          "mid-catch-up offline edit must rotate document off retired actor",
        );
        assert.equal(
          midDoc.ids.actorIdHex,
          midSync.deviceActorLease()!.actorIdHex,
        );
        assert.equal(
          midSync.deviceActorLease()!.rotatedReason,
          "local-edit-before-catchup",
        );
      } finally {
        midSync.dispose();
        midDoc.free();
      }
    } finally {
      sync1.dispose();
      doc1.free();
      verifier.free();
    }
  });

  test("M3: inboundAtomicGroups global 32-group cap eviction + timer cancellation across resynchronizeFromRoom, Nack, and disconnect", async () => {
    const docId = idHex(0x41);
    const scopeId = idHex(0x42);
    const doc = ArcaDocumentSession.create({
      documentIdHex: docId,
      scopeIdHex: scopeId,
      actorIdHex: idHex(0x43),
    });
    const textId = doc.createRootText().created[0]!.idHex;
    doc.drainOutboundChanges();
    const baseSnapshotBytes = doc.snapshot().snapshotBlobBytes;

    // Helper: create an incomplete atomic-group chunk 0 of 2 from a distinct remote actor.
    const makeIncompleteGroupChunk = (
      actorIndex: number,
      marker: string,
    ): Uint8Array => {
      const peerDoc = ArcaDocumentSession.fromSnapshot(
        baseSnapshotBytes,
        id16FromIndex(0x1000 + actorIndex),
      );
      try {
        const res = peerDoc.insertText(textId, 0, marker);
        return tagChangeWithAtomicGroup(
          res.outboundChange,
          id16FromIndex(0x2000 + actorIndex),
          0,
          2,
        );
      } finally {
        peerDoc.free();
      }
    };

    // Part 1: Global cap of 32 concurrent inbound atomic groups across distinct actors.
    const sock1 = new AuditFakeSocket();
    const sync1 = new ArcaRelaySyncSession({
      sessionIdHex: idHex(0x44),
      document: doc,
      webSocketFactory: () => sock1,
      atomicGroupFlushTimeoutMs: 60_000,
    });
    try {
      const c1 = sync1.connect("ws://fake-relay");
      await sock1.attached;
      sock1.open();
      await sock1.deliver(
        relayReply(sock1.frame(0), fakeServerHelloPayload(doc)),
      );
      await c1;

      // Deliver 32 incomplete groups from 32 distinct actors: all 32 remain buffered.
      for (let i = 0; i < 32; i += 1) {
        const chunk = makeIncompleteGroupChunk(
          i,
          `G${i.toString().padStart(2, "0")};`,
        );
        await sock1.deliver(
          createChangeBatchFrame({
            sessionIdHex: idHex(0x49),
            documentIdHex: docId,
            scopeIdHex: scopeId,
            requestId: 100 + i,
            changes: [chunk],
          }),
        );
      }
      assert.equal(
        doc.visibleText(textId),
        "",
        "first 32 concurrent atomic groups should stay buffered within global cap",
      );

      // Deliver the 33rd concurrent group -> oldest group (G00;) MUST be evicted & flushed immediately!
      const chunk33 = makeIncompleteGroupChunk(32, "G32;");
      await sock1.deliver(
        createChangeBatchFrame({
          sessionIdHex: idHex(0x49),
          documentIdHex: docId,
          scopeIdHex: scopeId,
          requestId: 200,
          changes: [chunk33],
        }),
      );
      assert.equal(
        doc.visibleText(textId),
        "G00;",
        "33rd concurrent atomic group must evict and flush the oldest buffered group",
      );
    } finally {
      // Disconnect cancels all 32 remaining 60s timers cleanly!
      sync1.disconnect();
      sync1.dispose();
    }

    // Part 2: Timer cancellation across resynchronizeFromRoom(), disconnect(), and terminal Nack!
    const cleanDoc = ArcaDocumentSession.fromSnapshot(
      baseSnapshotBytes,
      idHex(0x45),
    );
    cleanDoc.insertText(textId, 0, "CLEAN");
    const cleanSnap = cleanDoc.snapshot();
    cleanDoc.free();

    const docResync = ArcaDocumentSession.fromSnapshot(
      baseSnapshotBytes,
      idHex(0x46),
    );
    const resyncSockets: AuditFakeSocket[] = [];
    const syncResync = new ArcaRelaySyncSession({
      sessionIdHex: idHex(0x47),
      document: docResync,
      webSocketFactory: () => {
        const s = new AuditFakeSocket();
        resyncSockets.push(s);
        return s;
      },
      atomicGroupFlushTimeoutMs: 40,
    });
    try {
      const cr1 = syncResync.connect("ws://fake-relay");
      const rs0 = resyncSockets[0]!;
      await rs0.attached;
      rs0.open();
      await rs0.deliver(
        relayReply(rs0.frame(0), fakeServerHelloPayload(docResync)),
      );
      await cr1;

      // Buffer an incomplete chunk with a 40ms timer, then IMMEDIATELY resynchronizeFromRoom!
      const staleChunk1 = makeIncompleteGroupChunk(90, "STALE_RESYNC");
      await rs0.deliver(
        createChangeBatchFrame({
          sessionIdHex: idHex(0x49),
          documentIdHex: docId,
          scopeIdHex: scopeId,
          requestId: 300,
          changes: [staleChunk1],
        }),
      );
      assert.equal(docResync.visibleText(textId), "");

      const resyncP = syncResync.resynchronizeFromRoom("ws://fake-relay");
      const rs1 = resyncSockets[1]!;
      await rs1.attached;
      rs1.open();
      await rs1.deliver(
        relayReply(
          rs1.frame(0),
          fakeServerHelloPayload(docResync, cleanSnap.kernelStateHashHex),
        ),
      );
      const vs = await rs1.waitForFrame(1);
      assert.equal(vs.payload.kind, "versionSummary");
      await rs1.deliver(
        createSnapshotStartFrame({
          sessionIdHex: vs.sessionIdHex,
          documentIdHex: vs.documentIdHex,
          scopeIdHex: vs.scopeIdHex!,
          requestId: vs.requestId!,
          generation: 1,
          snapshotBlobHashHex: computeSnapshotBlobHashHex(
            cleanSnap.snapshotBlobBytes,
          ),
          totalBytes: cleanSnap.snapshotBlobBytes.byteLength,
          stateHashHex: cleanSnap.kernelStateHashHex,
        }),
      );
      await rs1.deliver(
        createSnapshotChunkFrame({
          sessionIdHex: vs.sessionIdHex,
          documentIdHex: vs.documentIdHex,
          scopeIdHex: vs.scopeIdHex!,
          requestId: vs.requestId!,
          offset: 0,
          data: cleanSnap.snapshotBlobBytes,
          done: true,
        }),
      );
      await rs1.deliver(
        createCatchUpBatchFrame({
          sessionIdHex: vs.sessionIdHex,
          documentIdHex: vs.documentIdHex,
          scopeIdHex: vs.scopeIdHex!,
          requestId: vs.requestId!,
          changes: [],
          done: true,
          stateHashHex: cleanSnap.kernelStateHashHex,
        }),
      );
      await resyncP;
      assert.equal(docResync.visibleText(textId), "CLEAN");

      // Wait well beyond the 40ms timeout: stale pre-resync chunk MUST NEVER be applied!
      await new Promise<void>((r) => setTimeout(r, 120));
      assert.equal(
        docResync.visibleText(textId),
        "CLEAN",
        "stale pre-resync atomic group timer must be cancelled and never mutate post-resync state",
      );

      // Repeat for terminal Nack: buffer incomplete chunk, trigger terminal Nack, wait > 40ms.
      const staleChunkNack = makeIncompleteGroupChunk(91, "STALE_NACK");
      await rs1.deliver(
        createChangeBatchFrame({
          sessionIdHex: idHex(0x49),
          documentIdHex: docId,
          scopeIdHex: scopeId,
          requestId: 301,
          changes: [staleChunkNack],
        }),
      );
      docResync.insertText(textId, 5, "!");
      const outBatch = rs1.frame(2);
      assert.equal(outBatch.payload.kind, "changeBatch");
      await rs1.deliver(
        relayReply(outBatch, nackPayload("Forbidden", "write denied")),
      );
      assert.equal(syncResync.getSnapshot().status, "failed");
      await new Promise<void>((r) => setTimeout(r, 120));
      assert.equal(
        docResync.visibleText(textId).includes("STALE_NACK"),
        false,
        "terminal Nack must cancel pending atomic-group flush timers",
      );

      // Repeat for disconnect(): reconnect cleanly, buffer incomplete chunk, disconnect, wait > 40ms.
      docResync.drainOutboundChanges();
      const cr2 = syncResync.connect("ws://fake-relay");
      const rs2 = resyncSockets[2]!;
      await rs2.attached;
      rs2.open();
      await rs2.deliver(
        relayReply(rs2.frame(0), fakeServerHelloPayload(docResync)),
      );
      await cr2;
      const beforeDisconnectText = docResync.visibleText(textId);
      const staleChunkDisc = makeIncompleteGroupChunk(92, "STALE_DISCONNECT");
      await rs2.deliver(
        createChangeBatchFrame({
          sessionIdHex: idHex(0x49),
          documentIdHex: docId,
          scopeIdHex: scopeId,
          requestId: 302,
          changes: [staleChunkDisc],
        }),
      );
      syncResync.disconnect();
      await new Promise<void>((r) => setTimeout(r, 120));
      assert.equal(
        docResync.visibleText(textId),
        beforeDisconnectText,
        "disconnect() must cancel pending atomic-group timers without applying partial chunks",
      );
    } finally {
      syncResync.dispose();
      docResync.free();
      doc.free();
    }
  });

  test("m4: orphan ReadStreamChunk without ReadStreamStart rejects pending promise with ArcaError('InvalidFrame') on both ArcaThinClient and ArcaRelaySyncSession", async () => {
    const docId = idHex(0x51);
    const scopeId = idHex(0x52);
    const assignedActor = idHex(0x53);

    // 1. ArcaThinClient orphan ReadStreamChunk
    const thinSock = new AuditFakeSocket();
    const thin = new ArcaThinClient({
      documentIdHex: docId,
      scopeIdHex: scopeId,
      webSocketFactory: () => thinSock,
    });
    try {
      const ct = thin.connect("ws://fake-relay");
      await thinSock.attached;
      thinSock.open();
      await thinSock.deliver(
        relayReply(
          thinSock.frame(0),
          {
            kind: "serverOpen",
            maxFrameBytes: 1024 * 1024,
            presence: true,
            stateHashHex: hashHex(0x54),
            registryKeysBytes: encodeCborValue(Cbor.array([])),
          },
          assignedActor,
        ),
      );
      await ct;

      const readPromise = thin.readRootTexts();
      const readReq = thinSock.frame(1);
      assert.equal(readReq.payload.kind, "readRequest");
      const readReject = assert.rejects(readPromise, (err: unknown) => {
        return isArcaError(err) && err.code === "InvalidFrame";
      });
      await thinSock.deliver(
        createReadStreamChunkFrame({
          sessionIdHex: assignedActor,
          documentIdHex: docId,
          scopeIdHex: scopeId,
          requestId: readReq.requestId!,
          offset: 0,
          data: new Uint8Array([0x80]),
          done: true,
        }),
      );
      await readReject;
      assert.equal(thin.getSnapshot().inFlightRequestCount, 0);
    } finally {
      thin.dispose();
    }

    // 2. ArcaRelaySyncSession orphan ReadStreamChunk
    const doc = ArcaDocumentSession.create({
      documentIdHex: docId,
      scopeIdHex: scopeId,
      actorIdHex: idHex(0x55),
    });
    const syncSock = new AuditFakeSocket();
    const sync = new ArcaRelaySyncSession({
      sessionIdHex: idHex(0x56),
      document: doc,
      webSocketFactory: () => syncSock,
    });
    try {
      const cs = sync.connect("ws://fake-relay");
      await syncSock.attached;
      syncSock.open();
      await syncSock.deliver(
        relayReply(syncSock.frame(0), fakeServerHelloPayload(doc)),
      );
      await cs;

      const mapPromise = sync.readSuccessorIdMap();
      const mapReq = syncSock.frame(1);
      assert.equal(mapReq.payload.kind, "successorIdMapRequest");
      const mapReject = assert.rejects(mapPromise, (err: unknown) => {
        return isArcaError(err) && err.code === "InvalidFrame";
      });
      await syncSock.deliver(
        createReadStreamChunkFrame({
          sessionIdHex: mapReq.sessionIdHex,
          documentIdHex: docId,
          scopeIdHex: scopeId,
          requestId: mapReq.requestId!,
          offset: 0,
          data: new Uint8Array([0x80]),
          done: true,
        }),
      );
      await mapReject;
    } finally {
      sync.dispose();
      doc.free();
    }
  });

  test("m5(b): decodeSuccessorIdMap & encodeSuccessorIdMap reject zero-length, overlapping, duplicate-start, and descending seed_text_runs spans", () => {
    const textIdHex = idHex(0x61);
    const actorIdHex = idHex(0x62);
    const makeRawMap = (
      spans: ReadonlyArray<readonly [number, number, number]>,
    ): Uint8Array =>
      encodeCborValue(
        Cbor.array([
          Cbor.uint(SUCCESSOR_ID_MAP_VERSION),
          Cbor.array([]),
          Cbor.array([]),
          Cbor.array([]),
          Cbor.array([
            Cbor.array([
              Cbor.bytes(hexToFixedBytes(textIdHex, 16)),
              Cbor.array(
                spans.map(([start, len, seq]) =>
                  Cbor.array([
                    Cbor.uint(start),
                    Cbor.uint(len),
                    Cbor.array([
                      Cbor.bytes(hexToFixedBytes(actorIdHex, 16)),
                      Cbor.uint(seq),
                      Cbor.uint(0),
                    ]),
                  ]),
                ),
              ),
            ]),
          ]),
        ]),
      );

    // Valid contiguous [0, 5) + [5, 3) and gapped [0, 5) + [8, 2) succeed.
    const contiguous = decodeSuccessorIdMap(
      makeRawMap([
        [0, 5, 1],
        [5, 3, 2],
      ]),
    );
    assert.equal(contiguous.seedTextRuns.get(textIdHex)?.length, 2);
    const gapped = decodeSuccessorIdMap(
      makeRawMap([
        [0, 5, 1],
        [8, 2, 2],
      ]),
    );
    assert.equal(gapped.seedTextRuns.get(textIdHex)?.length, 2);

    // Zero-length span rejected.
    assert.throws(
      () => decodeSuccessorIdMap(makeRawMap([[0, 0, 1]])),
      (err: unknown) => isArcaError(err) && err.code === "Structural",
    );
    // Overlapping spans [0, 5) + [4, 3) rejected.
    assert.throws(
      () =>
        decodeSuccessorIdMap(
          makeRawMap([
            [0, 5, 1],
            [4, 3, 2],
          ]),
        ),
      (err: unknown) => isArcaError(err) && err.code === "Structural",
    );
    // Descending spans [5, 3) + [0, 2) rejected.
    assert.throws(
      () =>
        decodeSuccessorIdMap(
          makeRawMap([
            [5, 3, 1],
            [0, 2, 2],
          ]),
        ),
      (err: unknown) => isArcaError(err) && err.code === "Structural",
    );
    // Duplicate start [2, 3) + [2, 3) rejected.
    assert.throws(
      () =>
        decodeSuccessorIdMap(
          makeRawMap([
            [2, 3, 1],
            [2, 3, 2],
          ]),
        ),
      (err: unknown) => isArcaError(err) && err.code === "Structural",
    );

    // Encoder symmetry check: encodeSuccessorIdMap also rejects overlapping spans.
    assert.throws(
      () =>
        encodeSuccessorIdMap({
          version: SUCCESSOR_ID_MAP_VERSION,
          components: new Map(),
          texts: new Map(),
          comments: new Map(),
          seedTextRuns: new Map([
            [
              textIdHex,
              [
                {
                  startScalar: 0,
                  scalarLen: 5,
                  operationId: {
                    actorIdHex,
                    actorSequence: 1,
                    operationIndex: 0,
                  },
                },
                {
                  startScalar: 4,
                  scalarLen: 2,
                  operationId: {
                    actorIdHex,
                    actorSequence: 2,
                    operationIndex: 0,
                  },
                },
              ],
            ],
          ]),
        }),
      (err: unknown) => isArcaError(err) && err.code === "Structural",
    );
  });

  test("m5(c): ArcaThinClient.tombstoneSubtree automatically falls back to executeBulkCommand when encoded frame exceeds effectiveMaxFrameBytes or steps.length > 4096", async () => {
    const docId = idHex(0x71);
    const scopeId = idHex(0x72);
    const assignedActor = idHex(0x73);
    const rootId = id16FromIndex(1);
    const emptyListBytes = encodeCborValue(Cbor.array([]));

    const runSubtreeCase = async (params: {
      readonly maxFrameBytes: number;
      readonly childCount: number;
      readonly expectBulk: boolean;
    }): Promise<void> => {
      const sock = new AuditFakeSocket();
      const thin = new ArcaThinClient({
        documentIdHex: docId,
        scopeIdHex: scopeId,
        maxFrameBytes: params.maxFrameBytes,
        webSocketFactory: () => sock,
      });
      try {
        const c = thin.connect("ws://fake-relay");
        await sock.attached;
        sock.open();
        await sock.deliver(
          relayReply(
            sock.frame(0),
            {
              kind: "serverOpen",
              maxFrameBytes: params.maxFrameBytes,
              presence: true,
              stateHashHex: hashHex(0x74),
              registryKeysBytes: emptyListBytes,
            },
            assignedActor,
          ),
        );
        await c;

        const tombstonePromise = thin.tombstoneSubtree(rootId);
        const readReq = await sock.waitForFrame(1);
        assert.equal(readReq.payload.kind, "readRequest");
        await sock.deliver(
          relayReply(
            readReq,
            {
              kind: "readResponse",
              stateHashHex: hashHex(0x74),
              viewBytes: encodeFakeSubtreeView(rootId, params.childCount),
            },
            assignedActor,
          ),
        );

        const firstCmdFrame = await sock.waitForFrame(2);
        if (params.expectBulk) {
          assert.equal(
            firstCmdFrame.payload.kind,
            "bulkCommandStart",
            "expected automatic bulk command fallback (BulkCommandStart)",
          );
          const sentAfterRead = sock.sent.slice(2);
          const sentBytesAfterRead = sock.sentBytes.slice(2);
          assert.equal(
            sentAfterRead.some((f) => f.payload.kind === "commandRequest"),
            false,
            "bulk fallback must not send single-frame CommandRequest",
          );
          assert.equal(
            sentAfterRead.some((f) => f.payload.kind === "bulkCommandChunk"),
            true,
          );
          assert.equal(
            sentAfterRead[sentAfterRead.length - 1]!.payload.kind,
            "bulkCommandCommit",
          );
          for (const raw of sentBytesAfterRead) {
            assert.ok(
              raw.byteLength <= params.maxFrameBytes,
              `bulk frame (${raw.byteLength} bytes) must fit within maxFrameBytes (${params.maxFrameBytes})`,
            );
          }
        } else {
          assert.equal(
            firstCmdFrame.payload.kind,
            "commandRequest",
            "small subtree should remain single-frame CommandRequest",
          );
        }

        await sock.deliver(
          relayReply(
            firstCmdFrame,
            {
              kind: "commandResponse",
              changeIdHex: hashHex(0x75),
              stateHashHex: hashHex(0x76),
              patchesBytes: emptyListBytes,
              createdBytes: emptyListBytes,
              canUndo: true,
              canRedo: false,
            },
            assignedActor,
          ),
        );
        const outcome = await tombstonePromise;
        assert.equal(outcome.changeIdHex, hashHex(0x75));
      } finally {
        thin.dispose();
      }
    };

    // 1. Small subtree (2 nodes) -> single-frame CommandRequest
    await runSubtreeCase({
      maxFrameBytes: 1024 * 1024,
      childCount: 1,
      expectBulk: false,
    });
    // 2. Encoded transaction exceeds negotiated effectiveMaxFrameBytes (2048) -> automatic BulkCommand
    await runSubtreeCase({
      maxFrameBytes: 2048,
      childCount: 120,
      expectBulk: true,
    });
    // 3. steps.length > 4096 (4097 nodes, < 4 MiB frame limit) -> automatic BulkCommand
    await runSubtreeCase({
      maxFrameBytes: 4 * 1024 * 1024,
      childCount: 4096,
      expectBulk: true,
    });
  });

  test("Rule P-U unknown patch kind [12, []] is preserved cleanly by decodePatchListV1 and ArcaThinClient without throwing", async () => {
    const unknownPatchListBytes = encodeCborValue(
      Cbor.array([Cbor.array([Cbor.uint(12), Cbor.array([])])]),
    );
    const decoded = decodePatchListV1(unknownPatchListBytes);
    assert.equal(decoded.length, 1);
    assert.equal(decoded[0]!.kind, "Unrecognized");
    assert.equal(decoded[0]!.kindTag, 12);
    assert.equal(decoded[0]!.targetIdHex, undefined);
    assert.equal(decoded[0]!.rawHex, "820c80");
    assert.deepEqual(encodePatchListV1(decoded), unknownPatchListBytes);

    const docId = idHex(0x81);
    const scopeId = idHex(0x82);
    const assignedActor = idHex(0x83);
    const sock = new AuditFakeSocket();
    const thin = new ArcaThinClient({
      documentIdHex: docId,
      scopeIdHex: scopeId,
      webSocketFactory: () => sock,
    });
    const receivedEvents: ArcaThinPatchEvent[] = [];
    thin.subscribePatches((evt) => {
      receivedEvents.push(evt);
    });
    try {
      const c = thin.connect("ws://fake-relay");
      await sock.attached;
      sock.open();
      await sock.deliver(
        relayReply(
          sock.frame(0),
          {
            kind: "serverOpen",
            maxFrameBytes: 1024 * 1024,
            presence: true,
            stateHashHex: hashHex(0x84),
            registryKeysBytes: encodeCborValue(Cbor.array([])),
          },
          assignedActor,
        ),
      );
      await c;

      // Deliver PatchPush with [12, []]
      await sock.deliver({
        protocolVersion: WIRE_PROTOCOL_VERSION,
        frameType: ArcaWireFrameType.PatchPush,
        sessionIdHex: idHex(0x89),
        documentIdHex: docId,
        scopeIdHex: scopeId,
        requestId: null,
        payload: {
          kind: "patchPush",
          changeIdsHex: [hashHex(0x85)],
          stateHashHex: hashHex(0x86),
          patchesBytes: unknownPatchListBytes,
        },
        checksum: null,
      });
      assert.equal(thin.getSnapshot().status, "connected");
      assert.equal(receivedEvents.length, 1);
      assert.equal(receivedEvents[0]!.patches[0]!.kind, "Unrecognized");
      assert.equal(receivedEvents[0]!.patches[0]!.kindTag, 12);

      // Deliver CommandResponse with [12, []]
      const cmdP = thin.executeStep({ kind: "createRootText" });
      const cmdReq = sock.frame(1);
      await sock.deliver(
        relayReply(
          cmdReq,
          {
            kind: "commandResponse",
            changeIdHex: hashHex(0x87),
            stateHashHex: hashHex(0x88),
            patchesBytes: unknownPatchListBytes,
            createdBytes: encodeCborValue(Cbor.array([])),
            canUndo: true,
            canRedo: false,
          },
          assignedActor,
        ),
      );
      const outcome = await cmdP;
      assert.equal(thin.getSnapshot().status, "connected");
      assert.equal(outcome.patches[0]!.kind, "Unrecognized");
      assert.equal(outcome.patches[0]!.kindTag, 12);
      assert.equal(receivedEvents.length, 2);
    } finally {
      thin.dispose();
    }
  });
});
