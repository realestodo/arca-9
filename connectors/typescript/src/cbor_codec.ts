import { createArcaError } from "./core_types";

export const CBOR_MAX_INPUT_BYTES = 64 * 1024 * 1024;
export const CBOR_MAX_NESTING_DEPTH = 64;
export const CBOR_MAX_TOTAL_VALUES = 1_048_576;

export type CborValue =
  | { readonly kind: "uint"; readonly value: bigint }
  | { readonly kind: "nint"; readonly value: bigint }
  | { readonly kind: "bytes"; readonly value: Uint8Array }
  | { readonly kind: "text"; readonly value: string }
  | { readonly kind: "array"; readonly value: readonly CborValue[] }
  | {
      readonly kind: "map";
      readonly value: ReadonlyArray<readonly [CborValue, CborValue]>;
    }
  | { readonly kind: "bool"; readonly value: boolean }
  | { readonly kind: "null" };

const cbor_textEncoder = new TextEncoder();
// `ignoreBOM: true` keeps a leading U+FEFF in the decoded text. Without it the platform decoder
// drops that scalar, and every scalar index into the text shifts by one (step 2 review, R1).
const cbor_textDecoder = new TextDecoder("utf-8", {
  fatal: true,
  ignoreBOM: true,
});

export const Cbor = {
  uint(value: number | bigint): CborValue {
    if (typeof value === "number" && !Number.isSafeInteger(value)) {
      throw createArcaError(
        "InvalidCbor",
        `CBOR uint must be a safe integer or bigint: ${String(value)}`,
      );
    }
    const big = typeof value === "bigint" ? value : BigInt(value);
    if (big < 0n || big > 0xffff_ffff_ffff_ffffn) {
      throw createArcaError(
        "InvalidCbor",
        `CBOR uint out of range: ${big.toString()}`,
      );
    }
    return { kind: "uint", value: big };
  },
  int(value: number | bigint): CborValue {
    if (typeof value === "number" && !Number.isSafeInteger(value)) {
      throw createArcaError(
        "InvalidCbor",
        `CBOR int must be a safe integer or bigint: ${String(value)}`,
      );
    }
    const big = typeof value === "bigint" ? value : BigInt(value);
    if (big >= 0n) {
      return Cbor.uint(big);
    }
    const magnitudeMinusOne = -1n - big;
    if (magnitudeMinusOne < 0n || magnitudeMinusOne > 0xffff_ffff_ffff_ffffn) {
      throw createArcaError(
        "InvalidCbor",
        `CBOR nint out of range: ${big.toString()}`,
      );
    }
    return { kind: "nint", value: big };
  },
  bytes(value: Uint8Array): CborValue {
    return { kind: "bytes", value: new Uint8Array(value) };
  },
  text(value: string): CborValue {
    return { kind: "text", value };
  },
  array(value: readonly CborValue[]): CborValue {
    return { kind: "array", value: [...value] };
  },
  map(value: ReadonlyArray<readonly [CborValue, CborValue]>): CborValue {
    return { kind: "map", value: [...value] };
  },
  bool(value: boolean): CborValue {
    return { kind: "bool", value };
  },
  null(): CborValue {
    return { kind: "null" };
  },
};

class cbor_ByteWriter {
  buf: Uint8Array;
  offset = 0;

  constructor(initialCapacity = 256) {
    this.buf = new Uint8Array(initialCapacity);
  }

  ensureCapacity(additional: number): void {
    const required = this.offset + additional;
    if (required <= this.buf.byteLength) {
      return;
    }
    let nextCap = this.buf.byteLength;
    while (nextCap < required) {
      nextCap *= 2;
    }
    const next = new Uint8Array(nextCap);
    next.set(this.buf.subarray(0, this.offset), 0);
    this.buf = next;
  }

  writeByte(b: number): void {
    this.ensureCapacity(1);
    this.buf[this.offset] = b;
    this.offset += 1;
  }

  writeBytes(chunk: Uint8Array): void {
    if (chunk.byteLength === 0) {
      return;
    }
    this.ensureCapacity(chunk.byteLength);
    this.buf.set(chunk, this.offset);
    this.offset += chunk.byteLength;
  }

  toUint8Array(): Uint8Array {
    return this.buf.slice(0, this.offset);
  }
}

function cbor_compareBytesLexicographically(
  a: Uint8Array,
  b: Uint8Array,
): number {
  const minLen = Math.min(a.byteLength, b.byteLength);
  for (let i = 0; i < minLen; i += 1) {
    const diff = a[i]! - b[i]!;
    if (diff !== 0) {
      return diff;
    }
  }
  return a.byteLength - b.byteLength;
}

function cbor_compareRangesLexicographically(
  buf: Uint8Array,
  aStart: number,
  aEnd: number,
  bStart: number,
  bEnd: number,
): number {
  const aLen = aEnd - aStart;
  const bLen = bEnd - bStart;
  const minLen = Math.min(aLen, bLen);
  for (let i = 0; i < minLen; i += 1) {
    const diff = buf[aStart + i]! - buf[bStart + i]!;
    if (diff !== 0) {
      return diff;
    }
  }
  return aLen - bLen;
}

function cbor_appendHead(
  out: cbor_ByteWriter,
  major: number,
  argument: bigint,
): void {
  const prefix = (major & 0x07) << 5;
  if (argument < 24n) {
    out.writeByte(prefix | Number(argument));
  } else if (argument <= 0xffn) {
    out.ensureCapacity(2);
    out.buf[out.offset] = prefix | 24;
    out.buf[out.offset + 1] = Number(argument);
    out.offset += 2;
  } else if (argument <= 0xffffn) {
    const n = Number(argument);
    out.ensureCapacity(3);
    out.buf[out.offset] = prefix | 25;
    out.buf[out.offset + 1] = (n >>> 8) & 0xff;
    out.buf[out.offset + 2] = n & 0xff;
    out.offset += 3;
  } else if (argument <= 0xffff_ffffn) {
    const n = Number(argument);
    out.ensureCapacity(5);
    out.buf[out.offset] = prefix | 26;
    out.buf[out.offset + 1] = (n >>> 24) & 0xff;
    out.buf[out.offset + 2] = (n >>> 16) & 0xff;
    out.buf[out.offset + 3] = (n >>> 8) & 0xff;
    out.buf[out.offset + 4] = n & 0xff;
    out.offset += 5;
  } else if (argument <= 0xffff_ffff_ffff_ffffn) {
    out.ensureCapacity(9);
    out.buf[out.offset] = prefix | 27;
    let pos = out.offset + 1;
    for (let shift = 56n; shift >= 0n; shift -= 8n) {
      out.buf[pos] = Number((argument >> shift) & 0xffn);
      pos += 1;
    }
    out.offset += 9;
  } else {
    throw createArcaError(
      "InvalidCbor",
      `CBOR integer argument exceeds uint64: ${argument.toString()}`,
    );
  }
}

interface CborEncodedMapEntryRange {
  readonly keyStart: number;
  readonly keyEnd: number;
  readonly entryEnd: number;
}

function cbor_encodeInto(value: CborValue, out: cbor_ByteWriter): void {
  switch (value.kind) {
    case "uint":
      cbor_appendHead(out, 0, value.value);
      return;
    case "nint": {
      const arg = -1n - value.value;
      cbor_appendHead(out, 1, arg);
      return;
    }
    case "bytes":
      cbor_appendHead(out, 2, BigInt(value.value.byteLength));
      out.writeBytes(value.value);
      return;
    case "text": {
      const utf8 = cbor_textEncoder.encode(value.value);
      cbor_appendHead(out, 3, BigInt(utf8.byteLength));
      out.writeBytes(utf8);
      return;
    }
    case "array":
      cbor_appendHead(out, 4, BigInt(value.value.length));
      for (const item of value.value) {
        cbor_encodeInto(item, out);
      }
      return;
    case "map": {
      const entries = value.value;
      if (entries.length === 0) {
        cbor_appendHead(out, 5, 0n);
        return;
      }
      if (entries.length === 1) {
        cbor_appendHead(out, 5, 1n);
        cbor_encodeInto(entries[0]![0], out);
        cbor_encodeInto(entries[0]![1], out);
        return;
      }
      const scratch = new cbor_ByteWriter(Math.max(64, entries.length * 16));
      const ranges: CborEncodedMapEntryRange[] = [];
      for (const [k, v] of entries) {
        const keyStart = scratch.offset;
        cbor_encodeInto(k, scratch);
        const keyEnd = scratch.offset;
        cbor_encodeInto(v, scratch);
        const entryEnd = scratch.offset;
        ranges.push({ keyStart, keyEnd, entryEnd });
      }
      const scratchBuf = scratch.buf;
      ranges.sort((a, b) =>
        cbor_compareRangesLexicographically(
          scratchBuf,
          a.keyStart,
          a.keyEnd,
          b.keyStart,
          b.keyEnd,
        ),
      );
      for (let i = 1; i < ranges.length; i += 1) {
        const prev = ranges[i - 1]!;
        const curr = ranges[i]!;
        if (
          cbor_compareRangesLexicographically(
            scratchBuf,
            prev.keyStart,
            prev.keyEnd,
            curr.keyStart,
            curr.keyEnd,
          ) === 0
        ) {
          throw createArcaError(
            "InvalidCbor",
            "Duplicate CBOR map key during canonical encode",
          );
        }
      }
      cbor_appendHead(out, 5, BigInt(ranges.length));
      out.ensureCapacity(scratch.offset);
      for (const entry of ranges) {
        out.writeBytes(scratchBuf.subarray(entry.keyStart, entry.entryEnd));
      }
      return;
    }
    case "bool":
      out.writeByte(value.value ? 0xf5 : 0xf4);
      return;
    case "null":
      out.writeByte(0xf6);
      return;
  }
}

/**
 * Encodes a `CborValue` using RFC 8949 §4.2 deterministic (canonical) CBOR rules.
 */
export function encodeCborValue(value: CborValue): Uint8Array {
  const writer = new cbor_ByteWriter(256);
  cbor_encodeInto(value, writer);
  return writer.toUint8Array();
}

function cbor_limitExceeded(
  subcode: number,
  limitName: string,
  actual: bigint,
  maximum: bigint,
): never {
  throw createArcaError(
    "LimitExceeded",
    `CBOR ${limitName} limit exceeded: actual=${actual.toString()} max=${maximum.toString()}`,
    {
      status: 15,
      subcode,
      primaryValue: actual,
      secondaryValue: maximum,
    },
  );
}

class cbor_CanonicalCursor {
  private offset = 0;
  private totalValues = 1;

  constructor(private readonly bytes: Uint8Array) {}

  get isAtEnd(): boolean {
    return this.offset === this.bytes.byteLength;
  }

  private readByte(): number {
    if (this.offset >= this.bytes.byteLength) {
      throw createArcaError("InvalidCbor", "Unexpected EOF in CBOR stream");
    }
    const b = this.bytes[this.offset]!;
    this.offset += 1;
    return b;
  }

  private readSlice(len: number): Uint8Array {
    if (len < 0 || this.offset + len > this.bytes.byteLength) {
      throw createArcaError("InvalidCbor", "Truncated CBOR payload");
    }
    const slice = this.bytes.subarray(this.offset, this.offset + len);
    this.offset += len;
    return slice;
  }

  private readArgument(ai: number): bigint {
    if (ai < 24) {
      return BigInt(ai);
    }
    if (ai === 24) {
      const v = BigInt(this.readByte());
      if (v < 24n) {
        throw createArcaError(
          "InvalidCbor",
          "Non-canonical 1-byte CBOR integer encoding",
        );
      }
      return v;
    }
    if (ai === 25) {
      const s = this.readSlice(2);
      const v = (BigInt(s[0]!) << 8n) | BigInt(s[1]!);
      if (v <= 0xffn) {
        throw createArcaError(
          "InvalidCbor",
          "Non-canonical 2-byte CBOR integer encoding",
        );
      }
      return v;
    }
    if (ai === 26) {
      const s = this.readSlice(4);
      const v =
        (BigInt(s[0]!) << 24n) |
        (BigInt(s[1]!) << 16n) |
        (BigInt(s[2]!) << 8n) |
        BigInt(s[3]!);
      if (v <= 0xffffn) {
        throw createArcaError(
          "InvalidCbor",
          "Non-canonical 4-byte CBOR integer encoding",
        );
      }
      return v;
    }
    if (ai === 27) {
      const s = this.readSlice(8);
      let v = 0n;
      for (let i = 0; i < 8; i += 1) {
        v = (v << 8n) | BigInt(s[i]!);
      }
      if (v <= 0xffff_ffffn) {
        throw createArcaError(
          "InvalidCbor",
          "Non-canonical 8-byte CBOR integer encoding",
        );
      }
      return v;
    }
    if (ai === 31) {
      throw createArcaError(
        "InvalidCbor",
        "Indefinite-length CBOR encoding is forbidden",
      );
    }
    throw createArcaError(
      "InvalidCbor",
      `Unsupported CBOR additional info ${ai}`,
    );
  }

  private readBoundedPayloadLength(
    ai: number,
    subcode: number,
    label: string,
  ): number {
    const arg = this.readArgument(ai);
    const maxBytes = BigInt(CBOR_MAX_INPUT_BYTES);
    if (arg > maxBytes) {
      cbor_limitExceeded(subcode, label, arg, maxBytes);
    }
    return Number(arg);
  }

  private reserveValues(additional: bigint): void {
    const nextTotal = BigInt(this.totalValues) + additional;
    const maxValues = BigInt(CBOR_MAX_TOTAL_VALUES);
    if (nextTotal > maxValues) {
      cbor_limitExceeded(3, "total values", nextTotal, maxValues);
    }
    this.totalValues = Number(nextTotal);
  }

  decodeValue(depth: number): CborValue {
    const initial = this.readByte();
    const major = initial >>> 5;
    const ai = initial & 0x1f;

    switch (major) {
      case 0:
        return { kind: "uint", value: this.readArgument(ai) };
      case 1: {
        const raw = this.readArgument(ai);
        return { kind: "nint", value: -1n - raw };
      }
      case 2: {
        const len = this.readBoundedPayloadLength(ai, 6, "byte string bytes");
        return { kind: "bytes", value: new Uint8Array(this.readSlice(len)) };
      }
      case 3: {
        const len = this.readBoundedPayloadLength(ai, 7, "text string bytes");
        const bytes = this.readSlice(len);
        try {
          return { kind: "text", value: cbor_textDecoder.decode(bytes) };
        } catch {
          throw createArcaError("InvalidCbor", "Invalid UTF-8 in CBOR text");
        }
      }
      case 4: {
        const rawCount = this.readArgument(ai);
        this.reserveValues(rawCount);
        const count = Number(rawCount);
        if (count > this.bytes.byteLength - this.offset) {
          throw createArcaError("InvalidCbor", "Truncated CBOR array payload");
        }
        if (count > 0 && depth + 1 > CBOR_MAX_NESTING_DEPTH) {
          cbor_limitExceeded(
            2,
            "nesting depth",
            BigInt(depth + 1),
            BigInt(CBOR_MAX_NESTING_DEPTH),
          );
        }
        const items: CborValue[] = [];
        const childDepth = depth + 1;
        for (let i = 0; i < count; i += 1) {
          items.push(this.decodeValue(childDepth));
        }
        return { kind: "array", value: items };
      }
      case 5: {
        const rawCount = this.readArgument(ai);
        this.reserveValues(rawCount * 2n);
        const count = Number(rawCount);
        if (count > (this.bytes.byteLength - this.offset) / 2) {
          throw createArcaError("InvalidCbor", "Truncated CBOR map payload");
        }
        if (count > 0 && depth + 1 > CBOR_MAX_NESTING_DEPTH) {
          cbor_limitExceeded(
            2,
            "nesting depth",
            BigInt(depth + 1),
            BigInt(CBOR_MAX_NESTING_DEPTH),
          );
        }
        const pairs: Array<readonly [CborValue, CborValue]> = [];
        let previousKeyBytes: Uint8Array | null = null;
        const childDepth = depth + 1;
        for (let i = 0; i < count; i += 1) {
          const keyStart = this.offset;
          const k = this.decodeValue(childDepth);
          const keyEnd = this.offset;
          const keyBytes = this.bytes.subarray(keyStart, keyEnd);
          if (previousKeyBytes !== null) {
            if (
              cbor_compareBytesLexicographically(previousKeyBytes, keyBytes) >= 0
            ) {
              throw createArcaError(
                "InvalidCbor",
                "Non-canonical or duplicate CBOR map key order",
              );
            }
          }
          previousKeyBytes = keyBytes;
          const v = this.decodeValue(childDepth);
          pairs.push([k, v]);
        }
        return { kind: "map", value: pairs };
      }
      case 7:
        switch (ai) {
          case 20:
            return { kind: "bool", value: false };
          case 21:
            return { kind: "bool", value: true };
          case 22:
            return { kind: "null" };
          default:
            throw createArcaError(
              "InvalidCbor",
              `Unsupported CBOR simple/float value (ai=${ai})`,
            );
        }
      default:
        throw createArcaError(
          "InvalidCbor",
          `Unsupported CBOR major type ${major}`,
        );
    }
  }
}

/**
 * Decodes a canonical CBOR value from `bytes`, enforcing `CBOR_MAX_INPUT_BYTES` (64 MiB),
 * `CBOR_MAX_NESTING_DEPTH` (64), and `CBOR_MAX_TOTAL_VALUES` (1,048,576) while rejecting
 * non-canonical integer widths, unsorted or duplicate map keys, indefinite lengths, and
 * trailing bytes.
 */
export function decodeCborRoot(bytes: Uint8Array): CborValue {
  if (bytes.byteLength > CBOR_MAX_INPUT_BYTES) {
    cbor_limitExceeded(
      1,
      "input bytes",
      BigInt(bytes.byteLength),
      BigInt(CBOR_MAX_INPUT_BYTES),
    );
  }
  const cursor = new cbor_CanonicalCursor(bytes);
  const root = cursor.decodeValue(1);
  if (!cursor.isAtEnd) {
    throw createArcaError("InvalidCbor", "Trailing bytes after CBOR root");
  }
  return root;
}
