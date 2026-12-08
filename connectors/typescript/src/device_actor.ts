import {
  bytesToLowerHex,
  createArcaError,
  hexToFixedBytes,
  randomNonZeroId16Hex,
} from "./core_types";

/**
 * Storage adapter for persisting a device's per-`(document_id, scope_id)` reusable `ActorId`
 * record (`ADR-0029` Addition C). May be synchronous (e.g. `localStorage`, in-memory `Map`)
 * or asynchronous (e.g. IndexedDB).
 */
export interface ArcaDeviceActorStorage {
  get(key: string): string | null | Promise<string | null>;
  set(key: string, value: string): void | Promise<void>;
  delete(key: string): void | Promise<void>;
}

/** Minimal `Storage`-like subset (`window.localStorage` / `sessionStorage`). */
export interface BrowserStorageLike {
  getItem(key: string): string | null;
  setItem(key: string, value: string): void;
  removeItem(key: string): void;
}

/** Held exclusive cross-tab / cross-process device lock handle (`ADR-0029` Addition C). */
export interface ArcaDeviceActorLockHandle {
  readonly key: string;
  release(): void | Promise<void>;
}

/** Non-blocking exclusive lock provider scoped by key (`ADR-0029` Addition C). */
export interface ArcaDeviceActorLock {
  tryAcquire(key: string): Promise<ArcaDeviceActorLockHandle | null>;
}

/** Minimal subset of the browser Web Locks API (`navigator.locks`). */
export interface WebLocksLike {
  request(
    name: string,
    options: { readonly mode?: "exclusive" | "shared"; readonly ifAvailable?: boolean },
    callback: (lock: unknown | null) => unknown,
  ): Promise<unknown>;
}

/** Persisted per-`(document_id, scope_id)` device actor state (`ADR-0029` Addition C). */
export interface ArcaDeviceActorRecord {
  readonly actorIdHex: string;
  readonly ambiguous: boolean;
}

/** Reason why a device-actor lease allocated a fresh `ActorId` instead of reusing a persisted one. */
export type ArcaDeviceActorRotationReason =
  | "first-open"
  | "storage-unavailable"
  | "lock-unavailable"
  | "lock-busy"
  | "ambiguous-prior-session"
  | "corrupt-record"
  | "local-edit-before-catchup";

export interface ArcaDeviceActorOptions {
  /** Backing storage adapter; defaults to `createBrowserLocalStorageDeviceActorStorage()`. */
  readonly storage?: ArcaDeviceActorStorage | null;
  /** Exclusive cross-tab lock adapter; defaults to `createWebLocksDeviceActorLock()`. */
  readonly lock?: ArcaDeviceActorLock | null;
  /** Storage/lock key prefix (default: `"arca9:actor:"`). */
  readonly keyPrefix?: string;
  /** Custom non-zero 16-byte lowercase hex actor allocator (default: `randomNonZeroId16Hex`). */
  readonly allocateActorId?: () => string;
  /**
   * Optional relay-managed embedded device identifier (`1..=128` UTF-8 bytes) sent in `ClientHello`
   * options (`{ 0: deviceId }`) when client-side storage/locks are absent or not configured.
   */
  readonly deviceId?: string;
}

/** Active lease governing fail-closed `ActorId` reuse for one `(document_id, scope_id)` session. */
export interface ArcaDeviceActorLease {
  readonly key: string;
  readonly actorIdHex: string;
  readonly reused: boolean;
  readonly holdsExclusiveLock: boolean;
  readonly caughtUpBeforeLocalEdit: boolean;
  readonly rotatedReason: ArcaDeviceActorRotationReason | null;
  readonly isReleased: boolean;
  /** Marks that initial relay catch-up completed cleanly before any local commit. */
  markCaughtUp(): Promise<void>;
  /** Marks the persisted actor ambiguous after an unacknowledged transport drop/error. */
  markAmbiguous(): Promise<void>;
  /** Clears the ambiguous marker once all outbound changes are durably acknowledged. */
  clearAmbiguous(): Promise<void>;
  /**
   * Fails closed when a local commit occurs before initial catch-up completes: retires any
   * persisted reuse candidate, allocates a fresh random `ActorId`, and returns it.
   */
  onLocalCommitBeforeCatchUp(): Promise<string>;
  /** Releases the held exclusive device lock (idempotent). */
  release(): Promise<void>;
}

const deviceActor_DEFAULT_KEY_PREFIX = "arca9:actor:";
const deviceActor_HEX32_RE = /^[0-9a-fA-F]{32}$/;
const deviceActor_markAmbiguousNowRegistry = new WeakMap<
  ArcaDeviceActorLease,
  () => Promise<void> | null
>();

/**
 * Persists `ambiguous: true` on `lease` before a network send. Returns `null` when
 * the backing storage completed synchronously (e.g. `localStorage`, memory storage),
 * or a `Promise<void>` that must settle before sending when storage is asynchronous.
 */
export function deviceActor_markAmbiguousBeforeSend(
  lease: ArcaDeviceActorLease,
): Promise<void> | null {
  const fn = deviceActor_markAmbiguousNowRegistry.get(lease);
  if (fn !== undefined) {
    return fn();
  }
  return lease.markAmbiguous();
}

function deviceActor_isThenable<T>(value: unknown): value is Promise<T> {
  return (
    typeof value === "object" &&
    value !== null &&
    "then" in value &&
    typeof (value as { then?: unknown }).then === "function"
  );
}

function deviceActor_validateNonZeroActorIdHex(actorIdHex: string): string {
  if (!deviceActor_HEX32_RE.test(actorIdHex)) {
    throw createArcaError(
      "InvalidIdLength",
      "Device actorIdHex must be 16 bytes (32 hex chars)",
    );
  }
  const bytes = hexToFixedBytes(actorIdHex, 16, "actorIdHex");
  if (bytes.every((b) => b === 0)) {
    throw createArcaError("InvalidIdLength", "Device actorIdHex must be non-zero");
  }
  return bytesToLowerHex(bytes);
}

function deviceActor_parseRecord(raw: string | null): ArcaDeviceActorRecord | null | "corrupt" {
  if (raw === null) {
    return null;
  }
  try {
    const parsed = JSON.parse(raw) as Partial<ArcaDeviceActorRecord> | null;
    if (
      typeof parsed !== "object" ||
      parsed === null ||
      typeof parsed.actorIdHex !== "string" ||
      typeof parsed.ambiguous !== "boolean"
    ) {
      return "corrupt";
    }
    const actorIdHex = deviceActor_validateNonZeroActorIdHex(parsed.actorIdHex);
    return Object.freeze({ actorIdHex, ambiguous: parsed.ambiguous });
  } catch {
    return "corrupt";
  }
}

function deviceActor_serializeRecord(record: ArcaDeviceActorRecord): string {
  return JSON.stringify({
    actorIdHex: record.actorIdHex,
    ambiguous: record.ambiguous,
  });
}

/** Creates an in-memory `ArcaDeviceActorStorage` (ideal for tests and non-DOM environments). */
export function createMemoryDeviceActorStorage(
  initial?: ReadonlyMap<string, string> | Readonly<Record<string, string>>,
): ArcaDeviceActorStorage {
  const store = new Map<string, string>();
  if (initial instanceof Map) {
    for (const [k, v] of initial.entries()) {
      store.set(k, v);
    }
  } else if (initial !== undefined) {
    for (const [k, v] of Object.entries(initial)) {
      store.set(k, v);
    }
  }
  return Object.freeze({
    get(key: string): string | null {
      return store.get(key) ?? null;
    },
    set(key: string, value: string): void {
      store.set(key, value);
    },
    delete(key: string): void {
      store.delete(key);
    },
  });
}

/**
 * Creates a browser `localStorage`-backed `ArcaDeviceActorStorage`, returning `null`
 * fail-closed if `localStorage` is unavailable or blocked by browser privacy settings.
 */
export function createBrowserLocalStorageDeviceActorStorage(
  storage?: BrowserStorageLike | null,
): ArcaDeviceActorStorage | null {
  let target: BrowserStorageLike | null = storage ?? null;
  if (target === null && storage === undefined) {
    try {
      const candidate = (
        globalThis as unknown as { readonly localStorage?: BrowserStorageLike }
      ).localStorage;
      if (
        candidate &&
        typeof candidate.getItem === "function" &&
        typeof candidate.setItem === "function" &&
        typeof candidate.removeItem === "function"
      ) {
        target = candidate;
      }
    } catch {
      return null;
    }
  }
  if (target === null) {
    return null;
  }
  const bound = target;
  return Object.freeze({
    get(key: string): string | null {
      try {
        return bound.getItem(key);
      } catch {
        return null;
      }
    },
    set(key: string, value: string): void {
      try {
        bound.setItem(key, value);
      } catch {
        // Ignore quota/security errors; lease falls back fail-closed on next open.
      }
    },
    delete(key: string): void {
      try {
        bound.removeItem(key);
      } catch {
        // Ignore security errors during cleanup.
      }
    },
  });
}

/**
 * Creates a deterministic in-process exclusive `ArcaDeviceActorLock` suitable for simulating
 * concurrent browser tabs in tests with zero platform dependencies.
 */
export function createMemoryDeviceActorLock(): ArcaDeviceActorLock {
  const held = new Set<string>();
  return Object.freeze({
    tryAcquire(key: string): Promise<ArcaDeviceActorLockHandle | null> {
      if (held.has(key)) {
        return Promise.resolve(null);
      }
      held.add(key);
      let released = false;
      const handle: ArcaDeviceActorLockHandle = Object.freeze({
        key,
        release(): void {
          if (released) {
            return;
          }
          released = true;
          held.delete(key);
        },
      });
      return Promise.resolve(handle);
    },
  });
}

const pendingReleasesByLockManager = new WeakMap<
  WebLocksLike,
  Map<string, Promise<void>>
>();

function getWebLocksPendingReleases(
  lockManager: WebLocksLike,
): Map<string, Promise<void>> {
  let pending = pendingReleasesByLockManager.get(lockManager);
  if (pending === undefined) {
    pending = new Map<string, Promise<void>>();
    pendingReleasesByLockManager.set(lockManager, pending);
  }
  return pending;
}

/**
 * Creates a browser Web Locks API (`navigator.locks.request(..., { ifAvailable: true })`)
 * exclusive lock provider (`ADR-0029` Addition C), returning `null` if unavailable.
 *
 * Coordinates pending releases across instances sharing the same `WebLocksLike` manager so
 * same-stack close+reopen (e.g., React StrictMode remounts) awaits lock release instead of
 * spuriously hitting `lock-busy`.
 */
export function createWebLocksDeviceActorLock(
  locks?: WebLocksLike | null,
): ArcaDeviceActorLock | null {
  let target: WebLocksLike | null = locks ?? null;
  if (target === null && locks === undefined) {
    try {
      const candidate = (
        globalThis as unknown as {
          readonly navigator?: { readonly locks?: WebLocksLike };
        }
      ).navigator?.locks;
      if (candidate && typeof candidate.request === "function") {
        target = candidate;
      }
    } catch {
      return null;
    }
  }
  if (target === null) {
    return null;
  }
  const lockManager = target;
  const pending = getWebLocksPendingReleases(lockManager);
  return Object.freeze({
    async tryAcquire(key: string): Promise<ArcaDeviceActorLockHandle | null> {
      while (pending.has(key)) {
        await pending.get(key);
      }
      return await new Promise<ArcaDeviceActorLockHandle | null>(
        (resolveAcquire) => {
          let settled = false;
          let released = false;
          let releaseHold: (() => void) | null = null;
          let releasePromise: Promise<void> | null = null;
          let resolveReqSettled!: () => void;
          const reqSettled = new Promise<void>((res) => {
            resolveReqSettled = res;
          });
          const finishNull = () => {
            if (!settled) {
              settled = true;
              resolveAcquire(null);
            }
          };
          const doRelease = (): Promise<void> => {
            if (releasePromise !== null) {
              return releasePromise;
            }
            released = true;
            releaseHold?.();
            const tracked = reqSettled.finally(() => {
              if (pending.get(key) === tracked) {
                pending.delete(key);
              }
            });
            pending.set(key, tracked);
            releasePromise = tracked;
            return tracked;
          };
          try {
            const req = lockManager.request(
              key,
              { mode: "exclusive", ifAvailable: true },
              (lock) => {
                if (!lock) {
                  finishNull();
                  return undefined;
                }
                return new Promise<void>((resolveHold) => {
                  releaseHold = resolveHold;
                  if (released) {
                    resolveHold();
                    return;
                  }
                  if (!settled) {
                    settled = true;
                    resolveAcquire(
                      Object.freeze({
                        key,
                        release(): Promise<void> {
                          return doRelease();
                        },
                      }),
                    );
                  }
                });
              },
            );
            Promise.resolve(req).then(
              () => {
                resolveReqSettled();
              },
              () => {
                finishNull();
                resolveReqSettled();
              },
            );
          } catch {
            finishNull();
            resolveReqSettled();
          }
        },
      );
    },
  });
}

/**
 * Implements the fail-closed zero-`ActorFork` device actor reuse protocol per `(documentId, scopeId)`
 * (`ADR-0029` Addition C, §5.3):
 *
 * 1. Acquires a non-blocking exclusive cross-tab/cross-process lock on `arca9:actor:<doc>:<scope>`.
 * 2. Reuses the stored `actorIdHex` ONLY when:
 *    - the exclusive lock is currently held by this session,
 *    - the stored entry is NOT marked `ambiguous`, AND
 *    - initial relay catch-up completes BEFORE the session's first local commit.
 * 3. Rotates fail-closed to a fresh random 16-byte `ActorId` whenever the lock is busy,
 *    a previous session ended with unacknowledged outbound changes (`ambiguous = true`),
 *    an offline local edit occurs before initial catch-up completes, or storage/locks are unavailable.
 */
export class ArcaDeviceActorLeaseManager {
  private readonly storage: ArcaDeviceActorStorage | null;
  private readonly lock: ArcaDeviceActorLock | null;
  private readonly keyPrefix: string;
  private readonly allocateActorId: () => string;
  private readonly pendingReleases = new Map<string, Promise<void>>();

  constructor(options?: ArcaDeviceActorOptions) {
    this.storage =
      options?.storage !== undefined
        ? options.storage
        : createBrowserLocalStorageDeviceActorStorage();
    this.lock =
      options?.lock !== undefined ? options.lock : createWebLocksDeviceActorLock();
    this.keyPrefix = options?.keyPrefix ?? deviceActor_DEFAULT_KEY_PREFIX;
    this.allocateActorId = options?.allocateActorId ?? randomNonZeroId16Hex;
  }

  storageKey(documentIdHex: string, scopeIdHex: string): string {
    const docNorm = bytesToLowerHex(
      hexToFixedBytes(documentIdHex, 16, "documentIdHex"),
    );
    const scopeNorm = bytesToLowerHex(
      hexToFixedBytes(scopeIdHex, 16, "scopeIdHex"),
    );
    return `${this.keyPrefix}${docNorm}:${scopeNorm}`;
  }

  async acquire(
    documentIdHex: string,
    scopeIdHex: string,
  ): Promise<ArcaDeviceActorLease> {
    const key = this.storageKey(documentIdHex, scopeIdHex);
    const storage = this.storage;
    const lock = this.lock;

    if (storage === null) {
      const fresh = deviceActor_validateNonZeroActorIdHex(this.allocateActorId());
      return this.buildLease({
        key,
        initialActorIdHex: fresh,
        reused: false,
        lockHandle: null,
        rotatedReason: "storage-unavailable",
      });
    }
    if (lock === null) {
      const fresh = deviceActor_validateNonZeroActorIdHex(this.allocateActorId());
      return this.buildLease({
        key,
        initialActorIdHex: fresh,
        reused: false,
        lockHandle: null,
        rotatedReason: "lock-unavailable",
      });
    }

    while (this.pendingReleases.has(key)) {
      await this.pendingReleases.get(key);
    }

    let lockHandle: ArcaDeviceActorLockHandle | null = null;
    try {
      lockHandle = await lock.tryAcquire(key);
    } catch {
      lockHandle = null;
    }
    if (lockHandle === null) {
      const fresh = deviceActor_validateNonZeroActorIdHex(this.allocateActorId());
      return this.buildLease({
        key,
        initialActorIdHex: fresh,
        reused: false,
        lockHandle: null,
        rotatedReason: "lock-busy",
      });
    }

    let rawStored: string | null = null;
    try {
      rawStored = await storage.get(key);
    } catch {
      // Storage read failed -> release lock and fail closed with a fresh ephemeral actor.
      await this.trackLockRelease(key, lockHandle);
      const fresh = deviceActor_validateNonZeroActorIdHex(this.allocateActorId());
      return this.buildLease({
        key,
        initialActorIdHex: fresh,
        reused: false,
        lockHandle: null,
        rotatedReason: "storage-unavailable",
      });
    }

    const parsed = deviceActor_parseRecord(rawStored);
    if (parsed !== null && parsed !== "corrupt" && !parsed.ambiguous) {
      return this.buildLease({
        key,
        initialActorIdHex: parsed.actorIdHex,
        reused: true,
        lockHandle,
        rotatedReason: null,
      });
    }

    const rotatedReason: ArcaDeviceActorRotationReason =
      parsed === null
        ? "first-open"
        : parsed === "corrupt"
          ? "corrupt-record"
          : "ambiguous-prior-session";
    const fresh = deviceActor_validateNonZeroActorIdHex(this.allocateActorId());
    try {
      await storage.set(
        key,
        deviceActor_serializeRecord({ actorIdHex: fresh, ambiguous: false }),
      );
    } catch {
      await this.trackLockRelease(key, lockHandle);
      return this.buildLease({
        key,
        initialActorIdHex: fresh,
        reused: false,
        lockHandle: null,
        rotatedReason: "storage-unavailable",
      });
    }
    return this.buildLease({
      key,
      initialActorIdHex: fresh,
      reused: false,
      lockHandle,
      rotatedReason,
    });
  }

  private trackLockRelease(
    key: string,
    lockHandle: ArcaDeviceActorLockHandle,
  ): Promise<void> {
    try {
      const res = lockHandle.release();
      if (!deviceActor_isThenable<void>(res)) {
        return Promise.resolve();
      }
      const settled = Promise.resolve(res).then(
        () => undefined,
        () => undefined,
      );
      const tracked = settled.finally(() => {
        if (this.pendingReleases.get(key) === tracked) {
          this.pendingReleases.delete(key);
        }
      });
      this.pendingReleases.set(key, tracked);
      return tracked;
    } catch {
      return Promise.resolve();
    }
  }

  private buildLease(params: {
    readonly key: string;
    readonly initialActorIdHex: string;
    readonly reused: boolean;
    readonly lockHandle: ArcaDeviceActorLockHandle | null;
    readonly rotatedReason: ArcaDeviceActorRotationReason | null;
  }): ArcaDeviceActorLease {
    const storage = this.storage;
    const allocateActorId = this.allocateActorId;
    let actorIdHex = params.initialActorIdHex;
    let reused = params.reused;
    let caughtUpBeforeLocalEdit = false;
    let rotatedReason = params.rotatedReason;
    let released = params.lockHandle === null;
    const lockHandle = params.lockHandle;

    const persistRaw = (record: ArcaDeviceActorRecord): Promise<void> | null => {
      if (!storage || !lockHandle || released) {
        return null;
      }
      try {
        const res = storage.set(params.key, deviceActor_serializeRecord(record));
        return deviceActor_isThenable<void>(res) ? res : null;
      } catch {
        return null;
      }
    };

    const persist = (record: ArcaDeviceActorRecord): Promise<void> =>
      persistRaw(record) ?? Promise.resolve();

    const lease: ArcaDeviceActorLease = {
      get key(): string {
        return params.key;
      },
      get actorIdHex(): string {
        return actorIdHex;
      },
      get reused(): boolean {
        return reused;
      },
      get holdsExclusiveLock(): boolean {
        return lockHandle !== null && !released;
      },
      get caughtUpBeforeLocalEdit(): boolean {
        return caughtUpBeforeLocalEdit;
      },
      get rotatedReason(): ArcaDeviceActorRotationReason | null {
        return rotatedReason;
      },
      get isReleased(): boolean {
        return released;
      },
      markCaughtUp(): Promise<void> {
        if (rotatedReason === "local-edit-before-catchup") {
          return Promise.resolve();
        }
        caughtUpBeforeLocalEdit = true;
        return persist({ actorIdHex, ambiguous: false });
      },
      markAmbiguous(): Promise<void> {
        return persist({ actorIdHex, ambiguous: true });
      },
      clearAmbiguous(): Promise<void> {
        if (!caughtUpBeforeLocalEdit) {
          return Promise.resolve();
        }
        return persist({ actorIdHex, ambiguous: false });
      },
      onLocalCommitBeforeCatchUp(): Promise<string> {
        if (
          caughtUpBeforeLocalEdit ||
          rotatedReason === "local-edit-before-catchup"
        ) {
          return Promise.resolve(actorIdHex);
        }
        const fresh = deviceActor_validateNonZeroActorIdHex(allocateActorId());
        actorIdHex = fresh;
        reused = false;
        rotatedReason = "local-edit-before-catchup";
        const p = persist({ actorIdHex: fresh, ambiguous: true });
        return p.then(() => fresh);
      },
      release: (): Promise<void> => {
        if (released) {
          return Promise.resolve();
        }
        released = true;
        if (!lockHandle) {
          return Promise.resolve();
        }
        return this.trackLockRelease(params.key, lockHandle);
      },
    };
    deviceActor_markAmbiguousNowRegistry.set(lease, () =>
      persistRaw({ actorIdHex, ambiguous: true }),
    );
    return lease;
  }
}
