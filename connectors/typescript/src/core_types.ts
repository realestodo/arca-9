export interface RuntimeIds {
  readonly documentIdHex: string;
  readonly scopeIdHex: string;
  readonly actorIdHex: string;
}

export interface Utf16Range {
  readonly start: number;
  readonly len: number;
}

export interface ScalarRange {
  readonly startScalar: number;
  readonly endScalar: number;
}

/** Maximum unsigned 32-bit Unicode scalar index accepted at runtime boundaries (`2^32 - 1`). */
export const MAX_SCALAR_INDEX = 0xffff_ffff;

/**
 * Validates that a Unicode scalar index or offset is a finite unsigned 32-bit integer
 * (`0 <= value <= 0xFFFF_FFFF`), preventing silent JS-to-32-bit integer truncation or wrapping.
 */
export function assertValidScalarIndex(
  value: number,
  label = "scalarIndex",
): number {
  if (
    typeof value !== "number" ||
    !Number.isInteger(value) ||
    value < 0 ||
    value > MAX_SCALAR_INDEX
  ) {
    throw new RangeError(
      `${label} must be an integer in 0..=${MAX_SCALAR_INDEX}, got ${String(value)}`,
    );
  }
  return value === 0 ? 0 : value;
}

/**
 * The patch kinds of the kind table of ADR-0022 decision 9 (patch-list version 1). A kind that this
 * build does not type is `Unrecognized` (rule P-U): `rawHex` holds its canonical bytes and
 * `targetIdHex` names the component or text to resynchronize (absent for the whole document).
 */
export type PatchKind =
  | "TextInserted"
  | "TextDeleted"
  | "MarksChanged"
  | "CommentChanged"
  | "InlineChanged"
  | "ComponentInserted"
  | "ComponentRemoved"
  | "ComponentMoved"
  | "ComponentChanged"
  | "DerivedChanged"
  | "RegistryChanged"
  | "Unrecognized";

/** Where a component is, or was, attached (the placement of a patch). */
export interface PatchPlacement {
  readonly targetKind: "ScopeRoot" | "Slot";
  readonly parentIdHex?: string;
  readonly slot?: string;
  readonly index: number;
}

/** One changed field of a `ComponentChanged` patch: the field and, for a map field, its key. */
export interface PatchFieldPath {
  readonly field: string;
  readonly key?: string;
}

export interface Patch {
  readonly kind: PatchKind;
  readonly kindTag: number;
  readonly textIdHex?: string;
  readonly range?: Utf16Range;
  readonly text?: string;
  readonly commentIdHex?: string;
  readonly componentIdHex?: string;
  /** The new placement of `ComponentInserted` and `ComponentMoved`. */
  readonly placement?: PatchPlacement;
  /** The old placement of `ComponentRemoved` (when attached) and `ComponentMoved`. */
  readonly oldPlacement?: PatchPlacement;
  /** `Detached` or `Tombstoned`, for `ComponentRemoved`. */
  readonly newState?: "Detached" | "Tombstoned";
  /** The changed fields of `ComponentChanged`. */
  readonly fieldPaths?: readonly PatchFieldPath[];
  /** The definition hashes of `RegistryChanged`. */
  readonly definitionHashesHex?: readonly string[];
  /** The raw canonical bytes of an `Unrecognized` patch, as lowercase hexadecimal. */
  readonly rawHex?: string;
  /** The component or text that an `Unrecognized` patch names; absent for the whole document. */
  readonly targetIdHex?: string;
}

export type MarkBoundaryMode = "Fixed" | "Expanding" | "Explicit";
export type AnchorAssociation = "BeforeConcurrent" | "AfterConcurrent";
export type DatasetFieldTypeName = "Text" | "Int";

export interface DatasetFieldSpec {
  readonly fieldId: string;
  readonly fieldType: DatasetFieldTypeName;
}

export type MarkValueSpec =
  | { readonly kind: "bool"; readonly value: boolean }
  | { readonly kind: "int"; readonly value: number | bigint }
  | { readonly kind: "text"; readonly value: string };

export type DatasetCellValueSpec =
  | { readonly kind: "text"; readonly value: string }
  | { readonly kind: "int"; readonly value: number | bigint };

export interface ArcaErrorDetails {
  readonly status?: number;
  readonly subcode?: number;
  readonly primaryValue?: bigint;
  readonly secondaryValue?: bigint;
}

export interface ArcaError {
  readonly code: string;
  readonly message: string;
  readonly status?: number;
  readonly subcode?: number;
  readonly primaryValue?: bigint;
  readonly secondaryValue?: bigint;
}

/** A connection this long had a working ticket, so its expiry is routine and not a failed renewal. */
const STABLE_CONNECTION_MS = 10_000;

export function wasStableConnection(connectedAtMs: number | null): boolean {
  return connectedAtMs !== null && Date.now() - connectedAtMs >= STABLE_CONNECTION_MS;
}

export function isArcaError(value: unknown): value is ArcaError {
  if (typeof value !== "object" || value === null) {
    return false;
  }
  const candidate = value as Partial<ArcaError>;
  return typeof candidate.code === "string" && typeof candidate.message === "string";
}

export function createArcaError(
  code: string,
  message: string,
  details?: ArcaErrorDetails,
): ArcaError {
  if (
    details === undefined ||
    (details.status === undefined &&
      details.subcode === undefined &&
      details.primaryValue === undefined &&
      details.secondaryValue === undefined)
  ) {
    return Object.freeze({ code, message });
  }
  return Object.freeze({
    code,
    message,
    ...(details.status !== undefined ? { status: details.status } : {}),
    ...(details.subcode !== undefined ? { subcode: details.subcode } : {}),
    ...(details.primaryValue !== undefined
      ? { primaryValue: details.primaryValue }
      : {}),
    ...(details.secondaryValue !== undefined
      ? { secondaryValue: details.secondaryValue }
      : {}),
  });
}

interface RawErrorHandle {
  readonly code?: unknown;
  readonly message?: unknown;
  readonly status?: unknown;
  readonly subcode?: unknown;
  readonly primaryValue?: unknown;
  readonly secondaryValue?: unknown;
  free?: () => void;
}

export function normalizeArcaError(error: unknown): unknown {
  if (typeof error !== "object" || error === null) {
    return error;
  }
  const candidate = error as RawErrorHandle;
  const hasFree = typeof candidate.free === "function";
  try {
    const code = candidate.code;
    const message = candidate.message;
    if (typeof code === "string" && typeof message === "string") {
      const status =
        typeof candidate.status === "number" ? candidate.status : undefined;
      const subcode =
        typeof candidate.subcode === "number" ? candidate.subcode : undefined;
      const primaryValue =
        typeof candidate.primaryValue === "bigint"
          ? candidate.primaryValue
          : typeof candidate.primaryValue === "number"
            ? BigInt(candidate.primaryValue)
            : undefined;
      const secondaryValue =
        typeof candidate.secondaryValue === "bigint"
          ? candidate.secondaryValue
          : typeof candidate.secondaryValue === "number"
            ? BigInt(candidate.secondaryValue)
            : undefined;
      return createArcaError(code, message, {
        status,
        subcode,
        primaryValue,
        secondaryValue,
      });
    }
    return error;
  } finally {
    if (hasFree) {
      try {
        candidate.free!();
      } catch {
        // Ignore secondary errors during handle cleanup.
      }
    }
  }
}

function coreParseHexNibble(code: number): number {
  if (code >= 0x30 && code <= 0x39) {
    return code - 0x30;
  }
  if (code >= 0x61 && code <= 0x66) {
    return code - 0x61 + 10;
  }
  if (code >= 0x41 && code <= 0x46) {
    return code - 0x41 + 10;
  }
  return -1;
}

export function hexToFixedBytes(
  hex: string,
  expectedByteLength?: number,
  label = "hex",
): Uint8Array {
  if (hex.length % 2 !== 0) {
    throw createArcaError(
      "InvalidHexLength",
      `${label} must have an even number of hex characters`,
    );
  }
  const byteLen = hex.length / 2;
  if (expectedByteLength !== undefined && byteLen !== expectedByteLength) {
    throw createArcaError(
      "InvalidHexLength",
      `${label} must be ${expectedByteLength} bytes (${expectedByteLength * 2} hex chars), got ${hex.length} chars`,
    );
  }
  const out = new Uint8Array(byteLen);
  for (let i = 0; i < byteLen; i += 1) {
    const hi = coreParseHexNibble(hex.charCodeAt(i * 2));
    const lo = coreParseHexNibble(hex.charCodeAt(i * 2 + 1));
    if (hi < 0 || lo < 0) {
      throw createArcaError(
        "InvalidHexCharacter",
        `${label} contains non-hexadecimal character`,
      );
    }
    out[i] = (hi << 4) | lo;
  }
  return out;
}

export function bytesToLowerHex(bytes: Uint8Array): string {
  let out = "";
  for (let i = 0; i < bytes.byteLength; i += 1) {
    out += bytes[i]!.toString(16).padStart(2, "0");
  }
  return out;
}

const core_SHA256_K = new Uint32Array([
  0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1,
  0x923f82a4, 0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3,
  0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174, 0xe49b69c1, 0xefbe4786,
  0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
  0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147,
  0x06ca6351, 0x14292967, 0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13,
  0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b,
  0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
  0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a,
  0x5b9cca4f, 0x682e6ff3, 0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208,
  0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
]);

/**
 * Pure TypeScript FIPS 180-4 SHA-256 over `domainPrefix || payloadBytes` (zero `node:*` imports).
 */
export function sha256DomainSeparatedBytes(
  domainPrefix: Uint8Array,
  payloadBytes: Uint8Array,
): Uint8Array {
  const msgLen = domainPrefix.byteLength + payloadBytes.byteLength;
  const rem = (msgLen + 9) % 64;
  const paddedLen = msgLen + 9 + (rem === 0 ? 0 : 64 - rem);
  const padded = new Uint8Array(paddedLen);
  padded.set(domainPrefix, 0);
  padded.set(payloadBytes, domainPrefix.byteLength);
  padded[msgLen] = 0x80;
  const paddedView = new DataView(padded.buffer);
  paddedView.setBigUint64(paddedLen - 8, BigInt(msgLen) * 8n, false);

  let h0 = 0x6a09e667;
  let h1 = 0xbb67ae85;
  let h2 = 0x3c6ef372;
  let h3 = 0xa54ff53a;
  let h4 = 0x510e527f;
  let h5 = 0x9b05688c;
  let h6 = 0x1f83d9ab;
  let h7 = 0x5be0cd19;
  const w = new Uint32Array(64);

  for (let offset = 0; offset < paddedLen; offset += 64) {
    for (let i = 0; i < 16; i += 1) {
      w[i] = paddedView.getUint32(offset + i * 4, false);
    }
    for (let i = 16; i < 64; i += 1) {
      const w15 = w[i - 15]!;
      const w2 = w[i - 2]!;
      const s0 =
        ((w15 >>> 7) | (w15 << 25)) ^
        ((w15 >>> 18) | (w15 << 14)) ^
        (w15 >>> 3);
      const s1 =
        ((w2 >>> 17) | (w2 << 15)) ^
        ((w2 >>> 19) | (w2 << 13)) ^
        (w2 >>> 10);
      w[i] = (w[i - 16]! + s0 + w[i - 7]! + s1) >>> 0;
    }

    let a = h0;
    let b = h1;
    let c = h2;
    let d = h3;
    let e = h4;
    let f = h5;
    let g = h6;
    let h = h7;

    for (let i = 0; i < 64; i += 1) {
      const S1 =
        ((e >>> 6) | (e << 26)) ^
        ((e >>> 11) | (e << 21)) ^
        ((e >>> 25) | (e << 7));
      const ch = (e & f) ^ (~e & g);
      const temp1 = (h + S1 + ch + core_SHA256_K[i]! + w[i]!) >>> 0;
      const S0 =
        ((a >>> 2) | (a << 30)) ^
        ((a >>> 13) | (a << 19)) ^
        ((a >>> 22) | (a << 10));
      const maj = (a & b) ^ (a & c) ^ (b & c);
      const temp2 = (S0 + maj) >>> 0;
      h = g;
      g = f;
      f = e;
      e = (d + temp1) >>> 0;
      d = c;
      c = b;
      b = a;
      a = (temp1 + temp2) >>> 0;
    }

    h0 = (h0 + a) >>> 0;
    h1 = (h1 + b) >>> 0;
    h2 = (h2 + c) >>> 0;
    h3 = (h3 + d) >>> 0;
    h4 = (h4 + e) >>> 0;
    h5 = (h5 + f) >>> 0;
    h6 = (h6 + g) >>> 0;
    h7 = (h7 + h) >>> 0;
  }

  const out = new Uint8Array(32);
  const outView = new DataView(out.buffer);
  outView.setUint32(0, h0, false);
  outView.setUint32(4, h1, false);
  outView.setUint32(8, h2, false);
  outView.setUint32(12, h3, false);
  outView.setUint32(16, h4, false);
  outView.setUint32(20, h5, false);
  outView.setUint32(24, h6, false);
  outView.setUint32(28, h7, false);
  return out;
}

const core_EMPTY_BYTES = new Uint8Array(0);

/**
 * Pure TypeScript FIPS 180-4 SHA-256 digest (zero `node:*` imports).
 */
export function sha256Bytes(payloadBytes: Uint8Array): Uint8Array {
  return sha256DomainSeparatedBytes(core_EMPTY_BYTES, payloadBytes);
}

/**
 * Pure TypeScript FIPS 180-4 SHA-256 digest as 64 lowercase hexadecimal characters.
 */
export function sha256Hex(payloadBytes: Uint8Array): string {
  return bytesToLowerHex(sha256Bytes(payloadBytes));
}

/**
 * Generates a cryptographically strong (when `globalThis.crypto.getRandomValues` is available)
 * non-zero 16-byte lowercase hexadecimal identifier (zero `node:*` imports).
 */
export function randomNonZeroId16Hex(): string {
  const bytes = new Uint8Array(16);
  const cryptoObj = (
    globalThis as unknown as {
      crypto?: { getRandomValues?: (arr: Uint8Array) => Uint8Array };
    }
  ).crypto;
  if (typeof cryptoObj?.getRandomValues === "function") {
    cryptoObj.getRandomValues(bytes);
  } else {
    for (let i = 0; i < 16; i += 1) {
      bytes[i] = Math.floor(Math.random() * 256);
    }
  }
  if (bytes.every((b) => b === 0)) {
    bytes[15] = 1;
  }
  return bytesToLowerHex(bytes);
}
