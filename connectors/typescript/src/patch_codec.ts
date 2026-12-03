import {
  Cbor,
  decodeCborRoot,
  encodeCborValue,
  type CborValue,
} from "./cbor_codec";
import {
  bytesToLowerHex,
  createArcaError,
  hexToFixedBytes,
  isArcaError,
  type Patch,
  type PatchFieldPath,
  type PatchPlacement,
  type Utf16Range,
} from "./core_types";

export const PROJECTION_PATCH_BATCH_VERSION = 1;
export const PATCH_LIST_FORMAT_VERSION = 1;

export interface ProjectionCursor {
  readonly instanceIdHex: string;
  readonly revision: bigint;
}

export type ProjectionDiagnostic =
  | { readonly kind: "pendingDependencies"; readonly count: number }
  | {
      readonly kind: "actorFork";
      readonly actorIdHex: string;
      readonly canonicalChangeIdHex: string;
      readonly quarantinedChangeIdHex: string;
    }
  | {
      readonly kind: "quarantined";
      readonly changeIdsHex: readonly string[];
    };

export interface ProjectionPatchBatch {
  readonly batchVersion: number;
  readonly patchFormatVersion: number;
  readonly instanceIdHex: string;
  readonly baseRevision: bigint;
  readonly revision: bigint;
  readonly patches: readonly Patch[];
  readonly diagnostics: readonly ProjectionDiagnostic[];
}

export type PatchBatchDisposition = "ignored_old" | "apply";

export interface PatchBatchValidationResult {
  readonly disposition: PatchBatchDisposition;
  readonly nextCursor: ProjectionCursor;
}

const patchTextEncoder = new TextEncoder();

function patchInvalid(message: string): never {
  throw createArcaError("InvalidCbor", message);
}

function patchExpectUint64(value: CborValue, context: string): bigint {
  if (value.kind !== "uint") {
    patchInvalid(`Expected unsigned integer for ${context}`);
  }
  return value.value;
}

function patchExpectSafeUint(value: CborValue, context: string): number {
  const raw = patchExpectUint64(value, context);
  if (raw > BigInt(Number.MAX_SAFE_INTEGER)) {
    patchInvalid(`Unsigned integer overflow for ${context}`);
  }
  return Number(raw);
}

function patchExpectU32(value: CborValue, context: string): number {
  const raw = patchExpectUint64(value, context);
  if (raw > 0xffff_ffffn) {
    patchInvalid(`u32 overflow for ${context}`);
  }
  return Number(raw);
}

function patchExpectText(value: CborValue, context: string): string {
  if (value.kind !== "text") {
    patchInvalid(`Expected text string for ${context}`);
  }
  return value.value;
}

function patchExpectId16(value: CborValue, context: string): string {
  if (value.kind !== "bytes" || value.value.byteLength !== 16) {
    patchInvalid(`Expected 16-byte identifier for ${context}`);
  }
  return bytesToLowerHex(value.value);
}

function patchExpectPayload(
  payload: CborValue,
  count: number,
  context: string,
): readonly CborValue[] {
  if (payload.kind !== "array" || payload.value.length !== count) {
    patchInvalid(`${context} payload expects ${count} elements`);
  }
  return payload.value;
}

type PatchParsedTarget =
  | { readonly targetKind: "ScopeRoot" }
  | { readonly targetKind: "Slot"; readonly parentIdHex: string; readonly slot: string };

function patchExpectTarget(value: CborValue, context: string): PatchParsedTarget {
  if (value.kind !== "array" || value.value.length === 0) {
    patchInvalid(`Expected placement target array for ${context}`);
  }
  const tag = patchExpectSafeUint(value.value[0]!, `${context}.tag`);
  if (tag === 0 && value.value.length === 1) {
    return { targetKind: "ScopeRoot" };
  }
  if (tag === 1 && value.value.length === 3) {
    const parentIdHex = patchExpectId16(value.value[1]!, `${context}.parent`);
    const slot = patchExpectText(value.value[2]!, `${context}.slot`);
    if (slot.length === 0) {
      patchInvalid(`Slot name for ${context} must not be empty`);
    }
    return { targetKind: "Slot", parentIdHex, slot };
  }
  return patchInvalid(`Invalid placement target for ${context}`);
}

function patchBuildPlacement(
  target: PatchParsedTarget,
  index: number,
): PatchPlacement {
  if (target.targetKind === "Slot") {
    return Object.freeze({
      targetKind: "Slot",
      parentIdHex: target.parentIdHex,
      slot: target.slot,
      index,
    });
  }
  return Object.freeze({
    targetKind: "ScopeRoot",
    index,
  });
}

function patchDecodeRange(
  startVal: CborValue,
  lenVal: CborValue,
): Utf16Range {
  return Object.freeze({
    start: patchExpectSafeUint(startVal, "range-start"),
    len: patchExpectSafeUint(lenVal, "range-len"),
  });
}

function patchDecodeOne(entry: CborValue): Patch {
  if (entry.kind !== "array" || entry.value.length !== 2) {
    patchInvalid("Expected [kind, payload] for patch-v1");
  }
  const rawKind = patchExpectUint64(entry.value[0]!, "patch-kind");
  const kindTag = rawKind <= 0xffff_ffffn ? Number(rawKind) : 0xffff_ffff;
  const payload = entry.value[1]!;

  switch (rawKind <= 11n ? Number(rawKind) : -1) {
    case 0: {
      const p = patchExpectPayload(payload, 4, "TextInserted");
      return Object.freeze({
        kind: "TextInserted",
        kindTag: 0,
        textIdHex: patchExpectId16(p[0]!, "text-id"),
        range: patchDecodeRange(p[1]!, p[2]!),
        text: patchExpectText(p[3]!, "patch-text"),
      });
    }
    case 1:
    case 2:
    case 4: {
      const kind =
        kindTag === 1
          ? "TextDeleted"
          : kindTag === 2
            ? "MarksChanged"
            : "InlineChanged";
      const p = patchExpectPayload(payload, 3, kind);
      return Object.freeze({
        kind,
        kindTag,
        textIdHex: patchExpectId16(p[0]!, "text-id"),
        range: patchDecodeRange(p[1]!, p[2]!),
      });
    }
    case 3: {
      const p = patchExpectPayload(payload, 1, "CommentChanged");
      return Object.freeze({
        kind: "CommentChanged",
        kindTag: 3,
        commentIdHex: patchExpectId16(p[0]!, "comment-id"),
      });
    }
    case 5: {
      const p = patchExpectPayload(payload, 3, "ComponentInserted");
      const componentIdHex = patchExpectId16(p[0]!, "component-id");
      const target = patchExpectTarget(p[1]!, "parent");
      const index = patchExpectU32(p[2]!, "placement-index");
      return Object.freeze({
        kind: "ComponentInserted",
        kindTag: 5,
        componentIdHex,
        placement: patchBuildPlacement(target, index),
      });
    }
    case 6: {
      const p = patchExpectPayload(payload, 4, "ComponentRemoved");
      const componentIdHex = patchExpectId16(p[0]!, "component-id");
      const oldTarget =
        p[1]!.kind === "null" ? null : patchExpectTarget(p[1]!, "old-target");
      const oldIndex =
        p[2]!.kind === "null" ? null : patchExpectU32(p[2]!, "old-index");
      if ((oldTarget === null) !== (oldIndex === null)) {
        patchInvalid(
          "ComponentRemoved names its old target and old index together",
        );
      }
      const rawState = patchExpectSafeUint(p[3]!, "new-state");
      if (rawState !== 1 && rawState !== 2) {
        patchInvalid("ComponentRemoved new-state must be 1 or 2");
      }
      const newState = rawState === 1 ? "Detached" : "Tombstoned";
      const oldPlacement =
        oldTarget !== null && oldIndex !== null
          ? patchBuildPlacement(oldTarget, oldIndex)
          : undefined;
      return Object.freeze({
        kind: "ComponentRemoved",
        kindTag: 6,
        componentIdHex,
        ...(oldPlacement !== undefined ? { oldPlacement } : {}),
        newState,
      });
    }
    case 7: {
      const p = patchExpectPayload(payload, 5, "ComponentMoved");
      const componentIdHex = patchExpectId16(p[0]!, "component-id");
      const oldTarget = patchExpectTarget(p[1]!, "old-target");
      const oldIndex = patchExpectU32(p[2]!, "old-index");
      const newTarget = patchExpectTarget(p[3]!, "new-target");
      const newIndex = patchExpectU32(p[4]!, "new-index");
      return Object.freeze({
        kind: "ComponentMoved",
        kindTag: 7,
        componentIdHex,
        placement: patchBuildPlacement(newTarget, newIndex),
        oldPlacement: patchBuildPlacement(oldTarget, oldIndex),
      });
    }
    case 8: {
      const p = patchExpectPayload(payload, 2, "ComponentChanged");
      const componentIdHex = patchExpectId16(p[0]!, "component-id");
      const rawPaths = p[1]!;
      if (rawPaths.kind !== "array" || rawPaths.value.length === 0) {
        patchInvalid("ComponentChanged expects at least one field path");
      }
      const fieldPaths: PatchFieldPath[] = rawPaths.value.map((rawPath) => {
        if (rawPath.kind !== "array" || rawPath.value.length !== 2) {
          patchInvalid("Expected [field, key] field path");
        }
        const field = patchExpectText(rawPath.value[0]!, "field-name");
        const fieldBytes = patchTextEncoder.encode(field).byteLength;
        if (fieldBytes < 1 || fieldBytes > 64) {
          patchInvalid("field-name must be 1..=64 UTF-8 bytes");
        }
        if (rawPath.value[1]!.kind === "null") {
          return Object.freeze({ field });
        }
        const key = patchExpectText(rawPath.value[1]!, "field-key");
        return Object.freeze({ field, key });
      });
      return Object.freeze({
        kind: "ComponentChanged",
        kindTag: 8,
        componentIdHex,
        fieldPaths: Object.freeze(fieldPaths),
      });
    }
    case 9: {
      const p = patchExpectPayload(payload, 1, "DerivedChanged");
      return Object.freeze({
        kind: "DerivedChanged",
        kindTag: 9,
        componentIdHex: patchExpectId16(p[0]!, "component-id"),
      });
    }
    case 11: {
      const p = patchExpectPayload(payload, 1, "RegistryChanged");
      const rawHashes = p[0]!;
      if (rawHashes.kind !== "array" || rawHashes.value.length === 0) {
        patchInvalid("RegistryChanged expects at least one definition hash");
      }
      const definitionHashesHex = rawHashes.value.map((hashItem) => {
        if (hashItem.kind !== "bytes" || hashItem.value.byteLength !== 32) {
          patchInvalid("definition-hash must be 32 bytes");
        }
        return bytesToLowerHex(hashItem.value);
      });
      return Object.freeze({
        kind: "RegistryChanged",
        kindTag: 11,
        definitionHashesHex: Object.freeze(definitionHashesHex),
      });
    }
    default: {
      // Reserved kind 10 (ADR-0024) and every kind > 11 (rule P-U).
      const rawHex = bytesToLowerHex(encodeCborValue(entry));
      let targetIdHex: string | undefined;
      if (
        payload.kind === "array" &&
        payload.value.length > 0 &&
        payload.value[0]!.kind === "bytes" &&
        payload.value[0]!.value.byteLength === 16
      ) {
        targetIdHex = bytesToLowerHex(payload.value[0]!.value);
      }
      return Object.freeze({
        kind: "Unrecognized",
        kindTag,
        rawHex,
        ...(targetIdHex !== undefined ? { targetIdHex } : {}),
      });
    }
  }
}

/**
 * Decodes canonical CBOR `patch-list` version 1 (`schemas/wire-protocol.cddl`, ADR-0022 decision 9).
 */
export function decodePatchListV1(bytes: Uint8Array): readonly Patch[] {
  const root = decodeCborRoot(bytes);
  if (root.kind !== "array") {
    patchInvalid("Expected CBOR array for patch-list v1");
  }
  return Object.freeze(root.value.map(patchDecodeOne));
}

function patchEncodePlacementTarget(placement: PatchPlacement): CborValue {
  if (placement.targetKind === "ScopeRoot") {
    return Cbor.array([Cbor.uint(0)]);
  }
  if (placement.parentIdHex === undefined || placement.slot === undefined || placement.slot.length === 0) {
    patchInvalid("Slot placement requires parentIdHex and non-empty slot");
  }
  return Cbor.array([
    Cbor.uint(1),
    Cbor.bytes(hexToFixedBytes(placement.parentIdHex, 16, "parentIdHex")),
    Cbor.text(placement.slot),
  ]);
}

function patchEncodeOneValue(patch: Patch): CborValue {
  const envelope = (kind: number, payload: readonly CborValue[]): CborValue =>
    Cbor.array([Cbor.uint(kind), Cbor.array(payload)]);

  switch (patch.kind) {
    case "TextInserted": {
      if (patch.textIdHex === undefined || patch.range === undefined || patch.text === undefined) {
        patchInvalid("TextInserted requires textIdHex, range, and text");
      }
      return envelope(0, [
        Cbor.bytes(hexToFixedBytes(patch.textIdHex, 16, "textIdHex")),
        Cbor.uint(patch.range.start),
        Cbor.uint(patch.range.len),
        Cbor.text(patch.text),
      ]);
    }
    case "TextDeleted":
    case "MarksChanged":
    case "InlineChanged": {
      if (patch.textIdHex === undefined || patch.range === undefined) {
        patchInvalid(`${patch.kind} requires textIdHex and range`);
      }
      const tag =
        patch.kind === "TextDeleted"
          ? 1
          : patch.kind === "MarksChanged"
            ? 2
            : 4;
      return envelope(tag, [
        Cbor.bytes(hexToFixedBytes(patch.textIdHex, 16, "textIdHex")),
        Cbor.uint(patch.range.start),
        Cbor.uint(patch.range.len),
      ]);
    }
    case "CommentChanged": {
      if (patch.commentIdHex === undefined) {
        patchInvalid("CommentChanged requires commentIdHex");
      }
      return envelope(3, [
        Cbor.bytes(hexToFixedBytes(patch.commentIdHex, 16, "commentIdHex")),
      ]);
    }
    case "ComponentInserted": {
      if (patch.componentIdHex === undefined || patch.placement === undefined) {
        patchInvalid("ComponentInserted requires componentIdHex and placement");
      }
      return envelope(5, [
        Cbor.bytes(hexToFixedBytes(patch.componentIdHex, 16, "componentIdHex")),
        patchEncodePlacementTarget(patch.placement),
        Cbor.uint(patch.placement.index),
      ]);
    }
    case "ComponentRemoved": {
      if (patch.componentIdHex === undefined || patch.newState === undefined) {
        patchInvalid("ComponentRemoved requires componentIdHex and newState");
      }
      const oldTarget =
        patch.oldPlacement !== undefined
          ? patchEncodePlacementTarget(patch.oldPlacement)
          : Cbor.null();
      const oldIndex =
        patch.oldPlacement !== undefined
          ? Cbor.uint(patch.oldPlacement.index)
          : Cbor.null();
      const stateCode = patch.newState === "Detached" ? 1 : 2;
      return envelope(6, [
        Cbor.bytes(hexToFixedBytes(patch.componentIdHex, 16, "componentIdHex")),
        oldTarget,
        oldIndex,
        Cbor.uint(stateCode),
      ]);
    }
    case "ComponentMoved": {
      if (
        patch.componentIdHex === undefined ||
        patch.oldPlacement === undefined ||
        patch.placement === undefined
      ) {
        patchInvalid("ComponentMoved requires componentIdHex, oldPlacement, and placement");
      }
      return envelope(7, [
        Cbor.bytes(hexToFixedBytes(patch.componentIdHex, 16, "componentIdHex")),
        patchEncodePlacementTarget(patch.oldPlacement),
        Cbor.uint(patch.oldPlacement.index),
        patchEncodePlacementTarget(patch.placement),
        Cbor.uint(patch.placement.index),
      ]);
    }
    case "ComponentChanged": {
      if (
        patch.componentIdHex === undefined ||
        patch.fieldPaths === undefined ||
        patch.fieldPaths.length === 0
      ) {
        patchInvalid("ComponentChanged requires componentIdHex and non-empty fieldPaths");
      }
      return envelope(8, [
        Cbor.bytes(hexToFixedBytes(patch.componentIdHex, 16, "componentIdHex")),
        Cbor.array(
          patch.fieldPaths.map((fp) =>
            Cbor.array([
              Cbor.text(fp.field),
              fp.key !== undefined ? Cbor.text(fp.key) : Cbor.null(),
            ]),
          ),
        ),
      ]);
    }
    case "DerivedChanged": {
      if (patch.componentIdHex === undefined) {
        patchInvalid("DerivedChanged requires componentIdHex");
      }
      return envelope(9, [
        Cbor.bytes(hexToFixedBytes(patch.componentIdHex, 16, "componentIdHex")),
      ]);
    }
    case "RegistryChanged": {
      if (
        patch.definitionHashesHex === undefined ||
        patch.definitionHashesHex.length === 0
      ) {
        patchInvalid("RegistryChanged requires non-empty definitionHashesHex");
      }
      return envelope(11, [
        Cbor.array(
          patch.definitionHashesHex.map((h) =>
            Cbor.bytes(hexToFixedBytes(h, 32, "definitionHashHex")),
          ),
        ),
      ]);
    }
    case "Unrecognized": {
      if (patch.rawHex === undefined) {
        patchInvalid("Unrecognized patch requires rawHex");
      }
      return decodeCborRoot(hexToFixedBytes(patch.rawHex, undefined, "rawHex"));
    }
  }
}

/**
 * Encodes a `Patch` list into canonical CBOR `patch-list` version 1 bytes.
 */
export function encodePatchListV1(patches: readonly Patch[]): Uint8Array {
  return encodeCborValue(Cbor.array(patches.map(patchEncodeOneValue)));
}

function patchBatch_resyncError(subcode: number, message: string): never {
  throw createArcaError("ResyncRequired", message, {
    status: 21,
    subcode,
    primaryValue: 0n,
    secondaryValue: 0n,
  });
}

function patchBatch_structuralError(message: string): never {
  throw createArcaError("Structural", message, {
    status: 20,
    subcode: 0,
    primaryValue: 0n,
    secondaryValue: 0n,
  });
}

function patchBatch_isAllZeroBytes(bytes: Uint8Array): boolean {
  for (let i = 0; i < bytes.byteLength; i += 1) {
    if (bytes[i] !== 0) {
      return false;
    }
  }
  return true;
}

function patchBatch_compareFixedBytes(a: Uint8Array, b: Uint8Array): number {
  const len = Math.min(a.byteLength, b.byteLength);
  for (let i = 0; i < len; i += 1) {
    const diff = a[i]! - b[i]!;
    if (diff !== 0) {
      return diff;
    }
  }
  return a.byteLength - b.byteLength;
}

/**
 * Encodes a `ProjectionPatchBatch` (`projection-patch-batch` v1, ADR-0015 / wire-protocol.cddl)
 * as canonical CBOR bytes.
 */
export function encodeProjectionPatchBatch(
  batch: ProjectionPatchBatch,
): Uint8Array {
  if (
    batch.batchVersion !== PROJECTION_PATCH_BATCH_VERSION ||
    batch.patchFormatVersion !== PATCH_LIST_FORMAT_VERSION
  ) {
    patchBatch_resyncError(
      4,
      "unsupported projection patch batch or patch list version",
    );
  }
  const instanceBytes = hexToFixedBytes(batch.instanceIdHex, 16, "instanceIdHex");
  if (patchBatch_isAllZeroBytes(instanceBytes)) {
    patchBatch_structuralError("projection instance id must be non-zero");
  }
  const base = BigInt(batch.baseRevision);
  const end = BigInt(batch.revision);
  if (
    base < 0n ||
    end < 0n ||
    end > 0xffff_ffff_ffff_ffffn ||
    !((end === base && batch.patches.length === 0) || base + 1n === end)
  ) {
    patchBatch_resyncError(
      5,
      "projection patch batch revisions must be equal (empty) or advance by 1",
    );
  }

  const encodedDiagnostics: CborValue[] = [];
  for (const diag of batch.diagnostics) {
    switch (diag.kind) {
      case "pendingDependencies":
        encodedDiagnostics.push(
          Cbor.array([Cbor.uint(0), Cbor.uint(diag.count)]),
        );
        break;
      case "actorFork": {
        const actorBytes = hexToFixedBytes(diag.actorIdHex, 16, "actorIdHex");
        const canonicalBytes = hexToFixedBytes(
          diag.canonicalChangeIdHex,
          32,
          "canonicalChangeIdHex",
        );
        const quarantinedBytes = hexToFixedBytes(
          diag.quarantinedChangeIdHex,
          32,
          "quarantinedChangeIdHex",
        );
        if (patchBatch_compareFixedBytes(canonicalBytes, quarantinedBytes) === 0) {
          patchBatch_structuralError(
            "actor fork canonical and quarantined change ids must differ",
          );
        }
        encodedDiagnostics.push(
          Cbor.array([
            Cbor.uint(1),
            Cbor.bytes(actorBytes),
            Cbor.bytes(canonicalBytes),
            Cbor.bytes(quarantinedBytes),
          ]),
        );
        break;
      }
      case "quarantined": {
        if (diag.changeIdsHex.length === 0) {
          patchBatch_structuralError(
            "quarantined diagnostic change-id list must be non-empty",
          );
        }
        const changeBytesList = diag.changeIdsHex.map((hex) =>
          hexToFixedBytes(hex, 32, "changeIdHex"),
        );
        for (let i = 1; i < changeBytesList.length; i += 1) {
          if (
            patchBatch_compareFixedBytes(
              changeBytesList[i - 1]!,
              changeBytesList[i]!,
            ) >= 0
          ) {
            patchBatch_structuralError(
              "quarantined diagnostic change-ids must be strictly ascending",
            );
          }
        }
        encodedDiagnostics.push(
          Cbor.array([
            Cbor.uint(2),
            Cbor.array(changeBytesList.map((b) => Cbor.bytes(b))),
          ]),
        );
        break;
      }
    }
  }

  return encodeCborValue(
    Cbor.array([
      Cbor.uint(batch.batchVersion),
      Cbor.uint(batch.patchFormatVersion),
      Cbor.bytes(instanceBytes),
      Cbor.uint(base),
      Cbor.uint(end),
      Cbor.array(batch.patches.map(patchEncodeOneValue)),
      Cbor.array(encodedDiagnostics),
    ]),
  );
}

/**
 * Decodes canonical CBOR `projection-patch-batch` v1 bytes (`PatchBatchV1`).
 */
export function decodeProjectionPatchBatch(
  bytes: Uint8Array,
): ProjectionPatchBatch {
  const root = decodeCborRoot(bytes);
  if (root.kind !== "array" || root.value.length !== 7) {
    patchBatch_structuralError("projection-patch-batch must be a 7-element array");
  }
  const items = root.value;
  if (items[0]!.kind !== "uint" || items[1]!.kind !== "uint") {
    patchBatch_structuralError(
      "projection-patch-batch versions must be unsigned integers",
    );
  }
  const batchVersionRaw = items[0]!.value;
  const patchVersionRaw = items[1]!.value;
  if (
    batchVersionRaw !== BigInt(PROJECTION_PATCH_BATCH_VERSION) ||
    patchVersionRaw !== BigInt(PATCH_LIST_FORMAT_VERSION)
  ) {
    patchBatch_resyncError(
      4,
      "unsupported projection patch batch or patch list version",
    );
  }

  const instVal = items[2]!;
  if (instVal.kind !== "bytes") {
    patchBatch_structuralError("instance-id must be a byte string");
  }
  if (instVal.value.byteLength !== 16) {
    throw createArcaError(
      "InvalidIdLength",
      `instance-id must be 16 bytes, got ${instVal.value.byteLength}`,
      {
        status: 2,
        subcode: 0,
        primaryValue: BigInt(instVal.value.byteLength),
        secondaryValue: 16n,
      },
    );
  }
  if (patchBatch_isAllZeroBytes(instVal.value)) {
    patchBatch_structuralError("projection instance id must be non-zero");
  }
  const instanceIdHex = bytesToLowerHex(instVal.value);

  if (items[3]!.kind !== "uint" || items[4]!.kind !== "uint") {
    patchBatch_structuralError(
      "base-revision and revision must be unsigned integers",
    );
  }
  const baseRevision = items[3]!.value;
  const revision = items[4]!.value;

  const patchesNode = items[5]!;
  if (patchesNode.kind !== "array") {
    patchBatch_structuralError("projection-patch-batch patches must be an array");
  }
  const patches: Patch[] = patchesNode.value.map((patchItem) => {
    try {
      return patchDecodeOne(patchItem);
    } catch (err) {
      if (isArcaError(err) && err.code === "InvalidCbor") {
        patchBatch_structuralError(err.message);
      }
      throw err;
    }
  });

  const diagsNode = items[6]!;
  if (diagsNode.kind !== "array") {
    patchBatch_structuralError(
      "projection-patch-batch diagnostics must be an array",
    );
  }
  const diagnostics: ProjectionDiagnostic[] = diagsNode.value.map((diagVal) => {
    if (diagVal.kind !== "array" || diagVal.value.length === 0) {
      patchBatch_structuralError("projection-diagnostic must be a non-empty array");
    }
    const parts = diagVal.value;
    if (parts[0]!.kind !== "uint") {
      patchBatch_structuralError("diagnostic-tag must be an unsigned integer");
    }
    const tag = parts[0]!.value;
    if (tag === 0n && parts.length === 2) {
      if (
        parts[1]!.kind !== "uint" ||
        parts[1]!.value > BigInt(Number.MAX_SAFE_INTEGER)
      ) {
        patchBatch_structuralError("pending-count must be a safe unsigned integer");
      }
      return Object.freeze({
        kind: "pendingDependencies" as const,
        count: Number(parts[1]!.value),
      });
    }
    if (tag === 1n && parts.length === 4) {
      const a = parts[1]!;
      const c = parts[2]!;
      const q = parts[3]!;
      if (a.kind !== "bytes" || c.kind !== "bytes" || q.kind !== "bytes") {
        patchBatch_structuralError("actorFork identifiers must be byte strings");
      }
      if (a.value.byteLength !== 16) {
        throw createArcaError("InvalidIdLength", "actor-id must be 16 bytes", {
          status: 2,
          subcode: 0,
          primaryValue: BigInt(a.value.byteLength),
          secondaryValue: 16n,
        });
      }
      if (c.value.byteLength !== 32 || q.value.byteLength !== 32) {
        const badLen = c.value.byteLength !== 32 ? c.value.byteLength : q.value.byteLength;
        throw createArcaError("InvalidIdLength", "change-id must be 32 bytes", {
          status: 2,
          subcode: 0,
          primaryValue: BigInt(badLen),
          secondaryValue: 32n,
        });
      }
      if (patchBatch_compareFixedBytes(c.value, q.value) === 0) {
        patchBatch_structuralError(
          "actor fork canonical and quarantined change ids must differ",
        );
      }
      return Object.freeze({
        kind: "actorFork" as const,
        actorIdHex: bytesToLowerHex(a.value),
        canonicalChangeIdHex: bytesToLowerHex(c.value),
        quarantinedChangeIdHex: bytesToLowerHex(q.value),
      });
    }
    if (tag === 2n && parts.length === 2) {
      const rawList = parts[1]!;
      if (rawList.kind !== "array" || rawList.value.length === 0) {
        patchBatch_structuralError(
          "quarantined diagnostic change-id list must be non-empty",
        );
      }
      const rawBytes: Uint8Array[] = rawList.value.map((cid) => {
        if (cid.kind !== "bytes") {
          patchBatch_structuralError("quarantined-change-id must be a byte string");
        }
        if (cid.value.byteLength !== 32) {
          throw createArcaError("InvalidIdLength", "change-id must be 32 bytes", {
            status: 2,
            subcode: 0,
            primaryValue: BigInt(cid.value.byteLength),
            secondaryValue: 32n,
          });
        }
        return cid.value;
      });
      for (let i = 1; i < rawBytes.length; i += 1) {
        if (patchBatch_compareFixedBytes(rawBytes[i - 1]!, rawBytes[i]!) >= 0) {
          patchBatch_structuralError(
            "quarantined diagnostic change-ids must be strictly ascending",
          );
        }
      }
      return Object.freeze({
        kind: "quarantined" as const,
        changeIdsHex: Object.freeze(rawBytes.map(bytesToLowerHex)),
      });
    }
    return patchBatch_structuralError(
      "unknown projection-diagnostic tag or arity",
    );
  });

  if (!((revision === baseRevision && patches.length === 0) || baseRevision + 1n === revision)) {
    patchBatch_resyncError(
      5,
      "projection patch batch revisions must be equal (empty) or advance by 1",
    );
  }

  return Object.freeze({
    batchVersion: PROJECTION_PATCH_BATCH_VERSION,
    patchFormatVersion: PATCH_LIST_FORMAT_VERSION,
    instanceIdHex,
    baseRevision,
    revision,
    patches: Object.freeze(patches),
    diagnostics: Object.freeze(diagnostics),
  });
}
