import { Cbor, decodeCborRoot, encodeCborValue } from "./cbor_codec";
import {
  assertValidScalarIndex,
  bytesToLowerHex,
  createArcaError,
  hexToFixedBytes,
  type ScalarRange,
} from "./core_types";
import {
  MAX_READ_BATCH_QUERIES,
  decodeAnchorAtView,
  decodeReadBatchView,
  decodeResolveAnchorView,
  decodeTextView,
  validateTextAnchor,
  type ReadQuerySingle,
} from "./read_surface";
import type { ArcaDocumentSession } from "./document_session";
import type { ArcaThinClient } from "./thin_client";

/** Peer-supplied display hints. Never use these fields for permissions or attribution. */
export interface ArcaPresenceProfile {
  readonly kind: "human" | "agent";
  readonly name: string;
  readonly color: string;
}

export interface ArcaPresenceSelection extends ScalarRange {
  readonly textIdHex: string;
}

export interface ArcaPresenceAnchors {
  readonly textIdHex: string;
  readonly startAnchorBytes: Uint8Array;
  readonly endAnchorBytes: Uint8Array;
}

export interface ArcaPresenceBody {
  readonly profile: ArcaPresenceProfile;
  readonly status: "active" | "idle" | "leave";
  readonly selection: ArcaPresenceAnchors | null;
}

export interface ArcaPresencePeer {
  readonly sessionIdHex: string;
  readonly profile: ArcaPresenceProfile;
  readonly status: "active" | "idle";
  readonly selection: ArcaPresenceSelection | null;
}

export interface ArcaPresenceSnapshot {
  readonly peers: readonly ArcaPresencePeer[];
}

/** Implemented by ArcaRelaySyncSession. Notify on document revisions and new presence frames. */
export interface ArcaEmbeddedPresenceSource {
  readonly document: ArcaDocumentSession;
  readonly sessionIdHex: string;
  subscribe(listener: () => void): () => void;
  getSnapshot(): {
    readonly status: string;
    /** Preserve body identity between updates and supply fresh bytes for each heartbeat. */
    readonly peerPresence: Readonly<Record<string, Uint8Array>>;
  };
  sendPresence(body: Uint8Array): void;
}

const presenceNameEncoder = new TextEncoder();
const presenceStatuses = ["active", "idle", "leave"] as const;

function invalidPresence(): never {
  throw createArcaError("Structural", "Invalid arca9.presence v1 body");
}

function presenceProfile({ kind, name, color }: ArcaPresenceProfile): ArcaPresenceProfile {
  if (
    (kind !== "human" && kind !== "agent") ||
    typeof name !== "string" || !name.length || name.length > 64 ||
    /[\u0000-\u001f\u007f-\u009f\u061c\u200e\u200f\u202a-\u202e\u2066-\u2069\ud800-\udfff]/u.test(name) ||
    presenceNameEncoder.encode(name).length > 64 ||
    typeof color !== "string" || !/^#[0-9a-fA-F]{6}$/.test(color)
  ) invalidPresence();
  return Object.freeze({ kind, name, color });
}

function presenceAnchors(anchors: ArcaPresenceAnchors): ArcaPresenceAnchors {
  validateTextAnchor(anchors.startAnchorBytes, anchors.textIdHex);
  validateTextAnchor(anchors.endAnchorBytes, anchors.textIdHex);
  return anchors;
}

/** Deterministic CBOR inside the existing opaque PresenceUpdate body. */
export function encodePresenceBody(body: ArcaPresenceBody): Uint8Array {
  const { kind, name, color } = presenceProfile(body.profile);
  const status = presenceStatuses.indexOf(body.status);
  if (status < 0 || (body.status === "leave" && body.selection !== null)) invalidPresence();
  const selection = body.selection === null ? null : presenceAnchors(body.selection);
  const bytes = encodeCborValue(Cbor.array([
    Cbor.text("arca9.presence"), Cbor.uint(1), Cbor.uint(kind === "human" ? 0 : 1),
    Cbor.text(name), Cbor.text(color), Cbor.uint(status),
    selection === null ? Cbor.null() : Cbor.array([
      Cbor.bytes(hexToFixedBytes(selection.textIdHex, 16, "textIdHex")),
      Cbor.bytes(selection.startAnchorBytes), Cbor.bytes(selection.endAnchorBytes),
    ]),
  ]));
  if (bytes.length > 768) invalidPresence();
  return bytes;
}

/** Strict decoding. Controllers ignore unrecognized or malformed raw application payloads. */
export function decodePresenceBody(bytes: Uint8Array): ArcaPresenceBody {
  if (bytes.length > 768) invalidPresence();
  const root = decodeCborRoot(bytes);
  if (root.kind !== "array" || root.value.length !== 7) invalidPresence();
  const [tag, version, kind, name, color, state, range] = root.value;
  if (
    tag?.kind !== "text" || tag.value !== "arca9.presence" ||
    version?.kind !== "uint" || version.value !== 1n ||
    kind?.kind !== "uint" || kind.value > 1n ||
    name?.kind !== "text" || color?.kind !== "text" ||
    state?.kind !== "uint" || state.value > 2n
  ) invalidPresence();
  const profile = presenceProfile({
    kind: kind.value === 0n ? "human" : "agent", name: name.value, color: color.value,
  });
  const status = presenceStatuses[Number(state.value)]!;
  let selection: ArcaPresenceAnchors | null = null;
  if (range?.kind !== "null") {
    if (range?.kind !== "array" || range.value.length !== 3 || status === "leave") invalidPresence();
    const [text, start, end] = range.value;
    if (text?.kind !== "bytes" || text.value.length !== 16 ||
        start?.kind !== "bytes" || end?.kind !== "bytes") invalidPresence();
    selection = presenceAnchors({
      textIdHex: bytesToLowerHex(text.value), startAnchorBytes: start.value, endAnchorBytes: end.value,
    });
  }
  return { profile, status, selection };
}

// Capture arrival at transport ingress so creating a controller later cannot revive old frames.
const presenceArrival = new WeakMap<Uint8Array, number>();

/** A reused session id can belong to a new registration whose sequence begins again at one. */
export function recordPeerPresence(
  bodies: Map<string, Uint8Array>,
  sequences: Map<string, number>,
  sessionIdHex: string,
  sequence: number,
  bytes: Uint8Array,
): boolean {
  const now = Date.now();
  if (sequence <= (sequences.get(sessionIdHex) ?? 0)) {
    const previous = bodies.get(sessionIdHex);
    if (!previous || sequence === 0) return false;
    const arrival = presenceArrival.get(previous);
    try {
      // Only a withdrawn or expired typed profile may be replaced by a lower typed sequence.
      // Opaque payloads in either position keep the original monotonic filter.
      if (decodePresenceBody(previous).status !== "leave" &&
          (arrival === undefined || now - arrival < presenceExpiry)) return false;
      decodePresenceBody(bytes);
    } catch {
      return false;
    }
  }
  const copy = new Uint8Array(bytes);
  presenceArrival.set(copy, now);
  sequences.set(sessionIdHex, sequence);
  bodies.set(sessionIdHex, copy);
  return true;
}

type PresenceSource = ArcaThinClient | ArcaEmbeddedPresenceSource;
interface PeerRecord {
  expires: number;
  anchors: ArcaPresenceAnchors | null;
  peer: ArcaPresencePeer;
}

const presenceInterval = Math.ceil(1000 / 15);
const presenceHeartbeat = 5000;
const presenceIdle = 15000;
const presenceExpiry = 20000;

function samePresenceSelection(a: ArcaPresenceSelection | null, b: ArcaPresenceSelection | null) {
  return a === b || (a !== null && b !== null && a.textIdHex === b.textIdHex &&
    a.startScalar === b.startScalar && a.endScalar === b.endScalar);
}

function samePresenceBytes(a: Uint8Array, b: Uint8Array): boolean {
  return a.length === b.length && a.every((byte, index) => byte === b[index]);
}

function presenceRange(textIdHex: string, a: number | null, b: number | null): ArcaPresenceSelection | null {
  return a === null || b === null ? null :
    Object.freeze({ textIdHex, startScalar: Math.min(a, b), endScalar: Math.max(a, b) });
}

interface PendingCapture {
  selection: ArcaPresenceSelection;
  visibleText?: string;
  revision: string | number | null;
}

/**
 * One controller per local session. Creating it opts in to broadcasting the supplied profile.
 * Call dispose before disconnecting to announce departure. No document commands are issued.
 */
export class ArcaPresenceController {
  private readonly listeners = new Set<() => void>();
  private readonly unsubscribe: () => void;
  private snapshot: ArcaPresenceSnapshot = Object.freeze({ peers: Object.freeze([]) });
  private readonly records = new Map<string, PeerRecord>();
  private seen = new WeakSet<Uint8Array>();
  private readonly toResolve = new Set<PeerRecord>();
  private resolving = false;
  private generation = 0;
  private revision: string | number | null = null;
  private connected = false;
  private disposed = false;
  private profile: ArcaPresenceProfile;
  private local: ArcaPresenceAnchors | null = null;
  private pending: PendingCapture | null = null;
  private capturing = false;
  private activeUntil = Date.now() + presenceIdle;
  private sentIdle = false;
  private lastSent = -Infinity;
  private lastCapture = -Infinity;
  private dirty = true;
  private timer?: ReturnType<typeof setTimeout>;

  constructor(private readonly source: PresenceSource, profile: ArcaPresenceProfile) {
    this.profile = presenceProfile(profile);
    this.unsubscribe = source.subscribe(this.refresh);
    this.refresh();
  }

  getSnapshot = (): ArcaPresenceSnapshot => this.snapshot;

  subscribe = (listener: () => void): (() => void) => {
    if (!this.disposed) this.listeners.add(listener);
    return () => { this.listeners.delete(listener); };
  };

  setProfile(profile: ArcaPresenceProfile): void {
    if (this.disposed) return;
    this.profile = presenceProfile(profile);
    this.dirty = true;
    this.schedule();
  }

  /** Pass the editor text when available to guard against capturing an outdated view. */
  setSelection(selection: ArcaPresenceSelection | null, visibleText?: string): void {
    if (this.disposed) return;
    if (selection === null) {
      this.pending = null;
      this.local = null;
    } else {
      const { textIdHex, startScalar, endScalar } = selection;
      hexToFixedBytes(textIdHex, 16, "textIdHex");
      assertValidScalarIndex(startScalar);
      assertValidScalarIndex(endScalar);
      const normalized = presenceRange(textIdHex.toLowerCase(), startScalar, endScalar)!;
      const revision = this.currentRevision();
      if (!this.pending || !samePresenceSelection(this.pending.selection, normalized) ||
          revision !== this.pending.revision || visibleText !== this.pending.visibleText) {
        this.pending = { selection: normalized, visibleText, revision };
      }
    }
    this.activeUntil = Date.now() + presenceIdle;
    this.dirty = true;
    this.schedule();
  }

  dispose(): void {
    if (this.disposed) return;
    this.disposed = true;
    this.unsubscribe();
    if (this.connected) this.send("leave", null);
    this.reset();
    this.pending = null;
    this.local = null;
    this.listeners.clear();
  }

  private currentRevision(): string | number | null {
    return "document" in this.source
      ? this.source.document.getSnapshot().revision
      : this.source.getSnapshot().stateHashHex;
  }

  private reset(): void {
    clearTimeout(this.timer);
    this.generation++;
    this.capturing = this.resolving = this.connected = false;
    this.toResolve.clear();
    this.records.clear();
    this.seen = new WeakSet();
    this.lastSent = this.lastCapture = -Infinity;
    this.dirty = true;
    this.notify();
  }

  private notify(): void {
    const peers = Array.from(this.records.values(), record => record.peer);
    if (this.snapshot.peers.length === peers.length &&
        peers.every((peer, i) => this.snapshot.peers[i] === peer)) return;
    this.snapshot = Object.freeze({ peers: Object.freeze(peers) });
    for (const listener of this.listeners) listener();
  }

  private refresh = (): void => {
    if (this.disposed) return;
    const source = this.source;
    const snapshot = source.getSnapshot();
    if (snapshot.status !== "connected") {
      if (this.connected) this.reset();
      return;
    }
    const joined = !this.connected;
    this.connected = true;
    const revision = this.currentRevision();
    const changed = revision !== this.revision;
    this.revision = revision;
    const localSession = "document" in source ? source.sessionIdHex : source.getSnapshot().sessionIdHex;
    let updated = false;
    for (const [id, bytes] of Object.entries(snapshot.peerPresence)) {
      if (id === localSession || this.seen.has(bytes)) continue;
      this.seen.add(bytes);
      const expires = (presenceArrival.get(bytes) ?? Date.now()) + presenceExpiry;
      if (expires <= Date.now()) continue;
      let body: ArcaPresenceBody;
      try {
        body = decodePresenceBody(bytes);
      } catch {
        continue; // Other applications can share the opaque channel.
      }
      updated = true;
      const previous = this.records.get(id);
      if (body.status === "leave") {
        if (previous) this.toResolve.delete(previous);
        this.records.delete(id);
        continue;
      }
      const { profile, status, selection } = body;
      const old = previous?.anchors;
      const prior = previous?.peer;
      const sameProfile = prior && prior.profile.kind === profile.kind &&
        prior.profile.name === profile.name && prior.profile.color === profile.color &&
        prior.status === status;
      const unchanged = old && selection && samePresenceBytes(old.startAnchorBytes, selection.startAnchorBytes)
        && samePresenceBytes(old.endAnchorBytes, selection.endAnchorBytes);
      if (previous && (unchanged || (!old && !selection))) {
        previous.expires = expires;
        if (!sameProfile) previous.peer = Object.freeze({ ...previous.peer, profile, status });
        if (selection && !previous.peer.selection) this.toResolve.add(previous);
        continue;
      }
      if (previous) this.toResolve.delete(previous);
      // Keep the last resolved point visible during a same-text read. Replacing the record
      // invalidates any outstanding response for the old anchors, even at the same revision.
      const last = prior?.selection;
      const retained = last && selection?.textIdHex === last.textIdHex ? last : null;
      const record: PeerRecord = {
        expires,
        anchors: selection,
        peer: sameProfile && last === retained
          ? prior
          : Object.freeze({ sessionIdHex: id, profile, status, selection: retained }),
      };
      this.records.set(id, record);
      if (selection) this.toResolve.add(record);
    }
    if (changed) {
      for (const record of this.records.values()) {
        if (record.anchors) this.toResolve.add(record);
      }
    }
    if (!joined && !updated && !changed) return;
    if (this.toResolve.size && !this.resolving) {
      this.resolving = true;
      const generation = this.generation;
      // Defer thin reads until the transport has finished notifying snapshot subscribers.
      if ("document" in source) void this.resolvePeers(generation);
      else queueMicrotask(() => void this.resolvePeers(generation));
    }
    this.notify();
    if (joined || updated) this.schedule();
  };

  private async resolvePeers(generation: number): Promise<void> {
    const source = this.source;
    while (generation === this.generation && this.toResolve.size) {
      const revision = this.revision;
      const batch: PeerRecord[] = [];
      for (const record of this.toResolve) {
        batch.push(record);
        this.toResolve.delete(record);
        if (batch.length * 2 >= MAX_READ_BATCH_QUERIES) break;
      }
      let views: readonly Uint8Array[] | undefined;
      if (!("document" in source)) {
        try {
          const result = await source.readQuery({
            kind: "batch",
            queries: batch.flatMap(({ anchors }) => [
              { kind: "resolveAnchor", anchorBytes: anchors!.startAnchorBytes },
              { kind: "resolveAnchor", anchorBytes: anchors!.endAnchorBytes },
            ]),
          }, { preserveStateHash: true });
          if (revision === result.stateHashHex) {
            views = decodeReadBatchView(result.viewBytes);
            if (views.length !== batch.length * 2) views = undefined;
          }
        } catch {
          // Hide unresolved selections. Heartbeats and document changes retry them.
        }
      }
      if (generation !== this.generation || revision !== this.revision) continue;
      batch.forEach((record, index) => {
        if (this.records.get(record.peer.sessionIdHex) !== record) return;
        const anchors = record.anchors!;
        let selection: ArcaPresenceSelection | null = null;
        try {
          if ("document" in source) {
            selection = presenceRange(
              anchors.textIdHex,
              source.document.resolveAnchor(anchors.startAnchorBytes),
              source.document.resolveAnchor(anchors.endAnchorBytes),
            );
          } else if (views) {
            selection = presenceRange(
              anchors.textIdHex,
              decodeResolveAnchorView(views[index * 2]!),
              decodeResolveAnchorView(views[index * 2 + 1]!),
            );
          }
        } catch {
          // Missing or out-of-order atoms hide only this peer's decoration.
        }
        if (!samePresenceSelection(selection, record.peer.selection)) {
          record.peer = Object.freeze({ ...record.peer, selection });
        }
      });
      this.notify();
    }
    if (generation === this.generation) this.resolving = false;
  }

  private async capture(request: PendingCapture): Promise<ArcaPresenceAnchors | null> {
    const { selection, visibleText, revision } = request;
    const { textIdHex, startScalar, endScalar } = selection;
    const source = this.source;
    if (visibleText === undefined && revision !== null && revision !== this.revision) return null;
    if ("document" in source) {
      if (visibleText !== undefined && source.document.visibleText(textIdHex) !== visibleText) return null;
      return source.document.captureSelectionAnchors(textIdHex, selection, "forward");
    }
    const queries: ReadQuerySingle[] = [
      { kind: "anchorAt", textIdHex, scalarIndex: startScalar, association: "AfterConcurrent" },
    ];
    if (startScalar !== endScalar) {
      queries.push({ kind: "anchorAt", textIdHex, scalarIndex: endScalar, association: "BeforeConcurrent" });
    }
    if (visibleText !== undefined) queries.push({ kind: "text", textIdHex });
    const result = await source.readQuery({ kind: "batch", queries }, { preserveStateHash: true });
    if (result.stateHashHex !== this.revision ||
        (visibleText === undefined && revision !== null && result.stateHashHex !== revision)) return null;
    const views = decodeReadBatchView(result.viewBytes);
    if (views.length !== queries.length) return null;
    if (visibleText !== undefined) {
      const text = decodeTextView(views[views.length - 1]!);
      if (text.textIdHex !== textIdHex || text.visible !== visibleText) return null;
    }
    const startAnchorBytes = decodeAnchorAtView(views[0]!, textIdHex);
    const endAnchorBytes = startScalar === endScalar ? startAnchorBytes : decodeAnchorAtView(views[1]!, textIdHex);
    return { textIdHex, startAnchorBytes, endAnchorBytes };
  }

  private send(status: ArcaPresenceBody["status"], selection: ArcaPresenceAnchors | null): void {
    try {
      const bytes = encodePresenceBody({ status, profile: this.profile, selection });
      if ("document" in this.source) this.source.sendPresence(bytes);
      else this.source.publishPresence(bytes);
    } catch {
      // A closing socket must not interrupt a local edit. The next heartbeat reannounces.
    }
  }

  private schedule = (): void => {
    if (!this.connected || this.disposed) return;
    clearTimeout(this.timer);
    const now = Date.now();
    let next = Infinity;
    let expired = false;
    for (const [id, record] of this.records) {
      if (record.expires <= now) {
        this.records.delete(id);
        this.toResolve.delete(record);
        expired = true;
      } else next = Math.min(next, record.expires);
    }
    const idle = now >= this.activeUntil;
    // Rate-limit capture requests too. At most one thin capture and one peer batch are in flight.
    if (this.pending && !this.capturing) {
      const captureAt = Math.max(this.lastSent, this.lastCapture) + presenceInterval;
      if (captureAt <= now) {
        const pending = this.pending;
        const generation = this.generation;
        this.lastCapture = now;
        this.capturing = true;
        void this.capture(pending).catch(() => null).then(anchors => {
          if (generation !== this.generation) return;
          this.capturing = false;
          if (this.pending === pending) {
            this.local = anchors;
            this.pending = null;
          }
          this.schedule();
        });
      } else next = Math.min(next, captureAt);
    }
    // A slow read cannot silence heartbeats. Never republish the prior selection while awaiting a new one.
    const ready = (this.dirty && !this.pending) || this.sentIdle !== idle;
    const heartbeat = Math.min(this.lastSent + presenceHeartbeat, idle ? Infinity : this.activeUntil);
    const sendAt = Math.max(this.lastSent + presenceInterval, ready ? now : heartbeat);
    if (sendAt <= now) {
      this.dirty = this.pending !== null;
      this.sentIdle = idle;
      this.lastSent = now;
      this.send(idle ? "idle" : "active", this.pending ? null : this.local);
      next = Math.min(next, now + presenceHeartbeat, idle ? Infinity : this.activeUntil);
    } else next = Math.min(next, sendAt);
    if (next < Infinity && this.connected && !this.disposed) {
      this.timer = setTimeout(this.schedule, Math.max(0, next - now));
    }
    if (expired) this.notify();
  };
}
