import {
  ArcaRuntime,
  isArcaError,
  type AnchorAssociation,
  type CommitResult,
  type MarkBoundaryMode,
  type Patch,
  type RuntimeCommandSpec,
  type RuntimeIds,
} from "./runtime_core";

export interface ConnectorVectorDigest {
  readonly id: string;
  readonly kind: string;
  readonly visibleText: string;
  readonly stateHashHex: string;
}

export interface ConnectorRuntimeFactory {
  create(ids: RuntimeIds): ArcaRuntime;
  fromSnapshot(snapshotBytes: Uint8Array, actorIdHex: string): ArcaRuntime;
}

export interface TextV1VectorCase {
  readonly id: string;
  readonly initial?: string;
  readonly setup?: ReadonlyArray<{
    readonly mark?: {
      readonly start_scalar: number;
      readonly end_scalar: number;
      readonly key: string;
      readonly value: boolean;
      readonly boundary_mode: MarkBoundaryMode;
    };
  }>;
  readonly anchors?: ReadonlyArray<{
    readonly name: string;
    readonly scalar_index: number;
    readonly association: AnchorAssociation;
  }>;
  readonly branches?: ReadonlyArray<{
    readonly actor: string;
    readonly commands: ReadonlyArray<{
      readonly insert?: {
        readonly scalar_index: number;
        readonly text: string;
      };
      readonly delete?: {
        readonly start_scalar: number;
        readonly end_scalar: number;
      };
    }>;
  }>;
  readonly deliveries?: "all_permutations" | ReadonlyArray<ReadonlyArray<number>>;
  readonly expected: {
    readonly visible_text?: string;
    readonly forbidden_substrings?: ReadonlyArray<string>;
    readonly contiguous_runs?: ReadonlyArray<string>;
    readonly resolved_scalar_indexes?: Readonly<Record<string, number>>;
    readonly change_applied_count?: number;
    readonly utf8_bytes?: number;
    readonly utf16_code_units?: number;
    readonly unicode_scalars?: number;
    readonly scalar_boundaries?: ReadonlyArray<{
      readonly scalar: number;
      readonly utf8: number;
      readonly utf16: number;
    }>;
  };
}

export interface TextV1VectorFile {
  readonly format_version: number;
  readonly kind: string;
  readonly cases: ReadonlyArray<TextV1VectorCase>;
}

export interface ReplicationV1VectorFile {
  readonly format_version: number;
  readonly kind: string;
  readonly cases: ReadonlyArray<{
    readonly id: string;
  }>;
}

export interface BinaryV1GoldensVectorFile {
  readonly snapshots: ReadonlyArray<{
    readonly id: string;
    readonly snapshot_blob_hex: string;
    readonly snapshot_blob_hash: string;
    readonly kernel_state_hash: string;
  }>;
  readonly command_vectors: {
    readonly actor_id: string;
    readonly text_id: string;
    readonly base_kernel_state_hash: string;
    readonly base_snapshot_blob_hex: string;
    readonly cases: ReadonlyArray<{
      readonly id: string;
      readonly change_id: string;
      readonly outbound_change_cbor_hex: string;
      readonly patches_cbor_hex: string;
      readonly post_kernel_state_hash: string;
    }>;
  };
  readonly transaction_lifecycle: ReadonlyArray<{
    readonly id: string;
    readonly actor_id: string;
    readonly text_id: string;
    readonly initial_kernel_state_hash: string;
    readonly step_1_patches_cbor_hex: string;
    readonly step_2_patches_cbor_hex: string;
    readonly step_3_expected_error: string;
    readonly step_4_patches_cbor_hex: string;
    readonly committed_change_id: string;
    readonly committed_outbound_change_cbor_hex: string;
    readonly committed_patches_cbor_hex: string;
    readonly post_commit_kernel_state_hash: string;
    readonly post_commit_visible_text: string;
    readonly followup_change_id: string;
    readonly followup_outbound_change_cbor_hex: string;
    readonly followup_patches_cbor_hex: string;
    readonly post_followup_kernel_state_hash: string;
    readonly post_followup_visible_text: string;
  }>;
  readonly anchor_vectors: ReadonlyArray<{
    readonly id: string;
    readonly text_id: string;
    readonly actor_1_id: string;
    readonly actor_2_id: string;
    readonly base_change_id: string;
    readonly base_change_cbor_hex: string;
    readonly start_anchor_cbor_hex: string;
    readonly gap_before_anchor_cbor_hex: string;
    readonly gap_after_anchor_cbor_hex: string;
    readonly end_anchor_cbor_hex: string;
    readonly initial_resolved: ReadonlyArray<number>;
    readonly concurrent_insert_change_cbor_hex: string;
    readonly concurrent_insert_apply_patches_cbor_hex: string;
    readonly post_insert_resolved: ReadonlyArray<number>;
    readonly concurrent_delete_change_cbor_hex: string;
    readonly concurrent_delete_apply_patches_cbor_hex: string;
    readonly post_delete_resolved: ReadonlyArray<number>;
    readonly post_delete_visible_text: string;
    readonly post_delete_kernel_state_hash: string;
  }>;
  readonly undo_vectors: ReadonlyArray<{
    readonly id: string;
    readonly text_id: string;
    readonly actor_id: string;
    readonly setup_insert: {
      readonly change_id: string;
      readonly outbound_change_cbor_hex: string;
      readonly patches_cbor_hex: string;
      readonly post_kernel_state_hash: string;
    };
    readonly target_insert: {
      readonly change_id: string;
      readonly outbound_change_cbor_hex: string;
      readonly patches_cbor_hex: string;
      readonly post_kernel_state_hash: string;
    };
    readonly later_insert: {
      readonly change_id: string;
      readonly outbound_change_cbor_hex: string;
      readonly patches_cbor_hex: string;
      readonly post_kernel_state_hash: string;
    };
    readonly undo: {
      readonly target_change_id: string;
      readonly change_id: string;
      readonly outbound_change_cbor_hex: string;
      readonly patches_cbor_hex: string;
      readonly post_kernel_state_hash: string;
      readonly post_visible_text: string;
    };
    readonly unsupported_delete_target: {
      readonly change_id: string;
      readonly outbound_change_cbor_hex: string;
      readonly patches_cbor_hex: string;
      readonly post_kernel_state_hash: string;
      readonly expected_error: string;
    };
  }>;
}

export interface ConformanceVectorBundle {
  readonly textVectors: TextV1VectorFile;
  readonly replicationVectors: ReplicationV1VectorFile;
  readonly binaryGoldens: BinaryV1GoldensVectorFile;
}

const ZERO_ID_HEX = "00000000000000000000000000000000";
const BASE_ACTOR_HEX = "00000000000000000000000000000001";
const OBSERVER_ACTOR_HEX = "00000000000000000000000000000009";

function requireEqual<T>(actual: T, expected: T, context: string): void {
  if (actual !== expected) {
    throw new Error(
      `Conformance assertion failed (${context}): actual=${String(actual)} expected=${String(expected)}`,
    );
  }
}

function requireCondition(condition: boolean, context: string): void {
  if (!condition) {
    throw new Error(`Conformance assertion failed (${context})`);
  }
}

function hexToBytes(hex: string): Uint8Array {
  const out = new Uint8Array(hex.length / 2);
  for (let i = 0; i < out.length; i += 1) {
    out[i] = Number.parseInt(hex.slice(i * 2, i * 2 + 2), 16);
  }
  return out;
}

function bytesToHex(bytes: Uint8Array): string {
  let hex = "";
  for (let i = 0; i < bytes.length; i += 1) {
    hex += bytes[i]!.toString(16).padStart(2, "0");
  }
  return hex;
}

export function connectorPermutations<T>(items: readonly T[]): T[][] {
  if (items.length <= 1) {
    return [items.slice()];
  }
  const out: T[][] = [];
  for (let i = 0; i < items.length; i += 1) {
    const head = items[i]!;
    const rest = items.slice(0, i).concat(items.slice(i + 1));
    for (const tail of connectorPermutations(rest)) {
      out.push([head, ...tail]);
    }
  }
  return out;
}

/**
 * Applies `TextInserted` and `TextDeleted` UTF-16 code-unit patches directly to
 * a JavaScript UTF-16 string projection.
 */
export function applyConnectorTextPatches(
  initial: string,
  patches: readonly Patch[],
): string {
  let current = initial;
  for (const patch of patches) {
    if (patch.kind === "TextInserted" && patch.range && patch.text !== null) {
      current =
        current.slice(0, patch.range.start) +
        patch.text +
        current.slice(patch.range.start);
    } else if (patch.kind === "TextDeleted" && patch.range) {
      current =
        current.slice(0, patch.range.start) +
        current.slice(patch.range.start + patch.range.len);
    }
  }
  return current;
}

function computeScalarBoundaries(
  input: string,
): Array<{ scalar: number; utf8: number; utf16: number }> {
  const encoder = new TextEncoder();
  const boundaries: Array<{ scalar: number; utf8: number; utf16: number }> = [
    { scalar: 0, utf8: 0, utf16: 0 },
  ];
  let scalar = 0;
  let utf8 = 0;
  let utf16 = 0;
  for (const codePoint of input) {
    scalar += 1;
    utf8 += encoder.encode(codePoint).byteLength;
    utf16 += codePoint.length;
    boundaries.push({ scalar, utf8, utf16 });
  }
  return boundaries;
}

/**
 * The identities of the dataset, the table view, and the chart view of the populated base document
 * (RM4.5 R2c). The runtime derives them from the creating operations (ADR-0022 decision 2.1), so a
 * connector reads each one from the patch of the command that created it and never chooses it.
 */
export interface PopulatedIdentities {
  /** The root text that the base document creates (ADR-0022 decision 2.3, RT1). */
  readonly textIdHex: string;
  readonly datasetIdHex: string;
  readonly tableIdHex: string;
  readonly chartIdHex: string;
}

/**
 * The identity of the component that a command result reports first (ADR-0022 decision 2.1): a
 * creating command reports it in `created`, and the runner never reads it from a patch.
 */
function createdComponentId(result: {
  readonly created: readonly { readonly kind: string; readonly idHex: string }[];
}): string {
  const first = result.created[0];
  if (first === undefined || first.kind !== "component") {
    throw new Error("conformance: a creating command reports its component first");
  }
  return first.idHex;
}

/**
 * The identity of the root text that a root text creation reports (ADR-0022 decision 2.3, RT1): a
 * creating command reports it in `created` as kind `rootText`, and the runner never chooses one.
 */
function createdRootTextId(result: {
  readonly created: readonly { readonly kind: string; readonly idHex: string }[];
}): string {
  const first = result.created[0];
  if (first === undefined || first.kind !== "rootText") {
    throw new Error("conformance: a root text creation reports its root text");
  }
  return first.idHex;
}

/**
 * One change that creates a root text and writes `text` into it at index 0 (the write is left out
 * when `text` is empty): a transaction whose first step creates the text and whose second step
 * names the identity that the first step reported. The identity is a function of the actor and the
 * position of the change, so the same actor gets the same text in every vector that starts with
 * this change.
 */
function commitRootTextWith(
  runtime: ArcaRuntime,
  text: string,
): { readonly textIdHex: string; readonly commit: CommitResult } {
  const handle = runtime.beginTransaction(true);
  try {
    const textIdHex = createdRootTextId(
      runtime.executeCommand(handle, { kind: "createRootText" }),
    );
    if (text.length > 0) {
      runtime.executeCommand(handle, {
        kind: "insertText",
        textIdHex,
        scalarIndex: 0,
        text,
      });
    }
    return { textIdHex, commit: runtime.commitTransaction(handle) };
  } catch (error) {
    runtime.abortTransaction(handle);
    throw error;
  }
}

/**
 * The base document of the concurrent replication vectors: one runtime of the base actor creates
 * the shared root text (ADR-0022 decision 2.3), and each author and each replica restores its
 * snapshot, so the changes of the vectors stay concurrent edits of the same text.
 */
function sharedTextBase(factory: ConnectorRuntimeFactory): {
  readonly snapshotBytes: Uint8Array;
  readonly textIdHex: string;
} {
  const base = factory.create({
    documentIdHex: ZERO_ID_HEX,
    scopeIdHex: ZERO_ID_HEX,
    actorIdHex: BASE_ACTOR_HEX,
  });
  try {
    const { textIdHex } = commitRootTextWith(base, "");
    return { snapshotBytes: base.snapshot().snapshotBlobBytes, textIdHex };
  } finally {
    base.free();
  }
}

function commandForGoldenCase(
  caseId: string,
  identities: PopulatedIdentities,
): RuntimeCommandSpec {
  const textIdHex = identities.textIdHex;
  const datasetIdHex = identities.datasetIdHex;
  switch (caseId) {
    case "insert-text":
      return {
        kind: "insertText",
        textIdHex,
        scalarIndex: 6,
        text: "✨",
      };
    case "delete-text":
      return {
        kind: "deleteText",
        textIdHex,
        startScalar: 5,
        endScalar: 7,
      };
    case "set-mark":
      return {
        kind: "setMark",
        textIdHex,
        startScalar: 6,
        endScalar: 10,
        key: "core.italic",
        value: true,
        boundaryMode: "Expanding",
      };
    case "clear-mark":
      return {
        kind: "clearMark",
        textIdHex,
        startScalar: 0,
        endScalar: 5,
        key: "core.bold",
        boundaryMode: "Fixed",
      };
    case "create-text-comment":
      return {
        kind: "createTextComment",
        textIdHex,
        startScalar: 6,
        endScalar: 10,
        body: "check suffix",
        createdBy: "reviewer",
        quotedContext: "beta",
      };
    case "create-text-block":
      return { kind: "createHeading", level: 2, blockIndex: 1 };
    case "create-dataset":
      return {
        kind: "createDataset",
        fields: [
          { fieldId: "label", fieldType: "Text" },
          { fieldId: "metric", fieldType: "Int" },
        ],
      };
    case "set-dataset-cell":
      return {
        kind: "setDatasetCell",
        datasetIdHex,
        rowId: "row-2",
        fieldId: "score",
        value: 42,
      };
    case "create-table-view":
      return { kind: "createTableView", datasetIdHex };
    case "create-chart-view":
      return {
        kind: "createChartView",
        datasetIdHex,
        labelFieldId: "name",
        valueFieldId: "score",
      };
    default:
      throw new Error(`Unknown command_vectors golden id: ${caseId}`);
  }
}

/**
 * Builds a runtime by the commands of `build_populated_golden_document` and of `build_command_base`
 * in the reference: one transaction executed step by step, so that the dataset that the views and
 * the cells name is read from the patch of its creation.
 */
function buildPopulatedRuntime(
  factory: ConnectorRuntimeFactory,
  options: {
    readonly actorIdHex: string;
    readonly freeText: string;
    readonly mark: boolean;
    readonly comment: boolean;
  },
): { readonly runtime: ArcaRuntime; readonly identities: PopulatedIdentities } {
  const runtime = factory.create({
    documentIdHex: ZERO_ID_HEX,
    scopeIdHex: ZERO_ID_HEX,
    actorIdHex: options.actorIdHex,
  });
  try {
    const handle = runtime.beginTransaction(true);
    runtime.executeCommand(handle, { kind: "createParagraph", blockIndex: 0 });
    // The text is one root text that the transaction creates (ADR-0022 decision 2.3): the created
    // list reports its identity.
    const textIdHex = createdRootTextId(
      runtime.executeCommand(handle, { kind: "createRootText" }),
    );
    runtime.executeCommand(handle, {
      kind: "insertText",
      textIdHex,
      scalarIndex: 0,
      text: options.freeText,
    });
    if (options.comment) {
      runtime.executeCommand(handle, {
        kind: "createTextComment",
        textIdHex,
        startScalar: 0,
        endScalar: 2,
        body: "note",
        createdBy: "tester",
        quotedContext: "ab",
      });
    }
    if (options.mark) {
      runtime.executeCommand(handle, {
        kind: "setMark",
        textIdHex,
        startScalar: 0,
        endScalar: 5,
        key: "core.bold",
        value: true,
        boundaryMode: "Fixed",
      });
    }
    const datasetIdHex = createdComponentId(
      runtime.executeCommand(handle, {
        kind: "createDataset",
        fields: [
          { fieldId: "name", fieldType: "Text" },
          { fieldId: "score", fieldType: "Int" },
        ],
      }),
    );
    const tableIdHex = createdComponentId(
      runtime.executeCommand(handle, { kind: "createTableView", datasetIdHex }),
    );
    const chartIdHex = createdComponentId(
      runtime.executeCommand(handle, {
        kind: "createChartView",
        datasetIdHex,
        labelFieldId: "name",
        valueFieldId: "score",
      }),
    );
    runtime.executeCommand(handle, {
      kind: "setDatasetCell",
      datasetIdHex,
      rowId: "row-1",
      fieldId: "name",
      value: "Ada",
    });
    runtime.executeCommand(handle, {
      kind: "setDatasetCell",
      datasetIdHex,
      rowId: "row-1",
      fieldId: "score",
      value: 9,
    });
    runtime.commitTransaction(handle);
    return {
      runtime,
      identities: { textIdHex, datasetIdHex, tableIdHex, chartIdHex },
    };
  } catch (error) {
    runtime.free();
    throw error;
  }
}

/**
 * The identities of the dataset and the views of the base document of the command vectors, which was
 * authored by actor 0x01..01 with the commands of `build_command_base`. The runtime derives them, so
 * the connector replays those commands, requires the snapshot of the replay to equal the vector's
 * base snapshot, and returns the identities that the replay read from the creating patches.
 */
export function commandBaseIdentities(
  factory: ConnectorRuntimeFactory,
  baseSnapshotBlobHex: string,
): PopulatedIdentities {
  const build = buildPopulatedRuntime(factory, {
    actorIdHex: "01".repeat(16),
    freeText: "alpha👋beta",
    mark: true,
    comment: false,
  });
  try {
    requireEqual(
      bytesToHex(build.runtime.snapshot().snapshotBlobBytes),
      baseSnapshotBlobHex,
      "command_vectors:baseSnapshotBlob",
    );
    return build.identities;
  } finally {
    build.runtime.free();
  }
}

function buildPopulatedGoldenRuntime(factory: ConnectorRuntimeFactory): {
  readonly runtime: ArcaRuntime;
  readonly textIdHex: string;
} {
  const { runtime, identities } = buildPopulatedRuntime(factory, {
    actorIdHex: BASE_ACTOR_HEX,
    freeText: "abcd",
    mark: false,
    comment: true,
  });
  try {
    runtime.insertText(identities.textIdHex, 0, "XY");
    runtime.deleteText(identities.textIdHex, 2, 4);
    return { runtime, textIdHex: identities.textIdHex };
  } catch (error) {
    runtime.free();
    throw error;
  }
}

/**
 * Drives all 29 canonical conformance vectors (`9 text-v1` + `5 replication-v1`
 * + `15 binary-v1-*`) through `factory` (defaulting to `ArcaRuntime`) and
 * returns the ordered `ConnectorVectorDigest` array.
 */
export function runConnectorConformanceSuite(
  bundle: ConformanceVectorBundle,
  factory: ConnectorRuntimeFactory = ArcaRuntime,
): ConnectorVectorDigest[] {
  const digests: ConnectorVectorDigest[] = [];

  // 1. Abstract text vectors (`text-v1-cases.json`)
  for (const vectorCase of bundle.textVectors.cases) {
    const id = vectorCase.id;
    const initial = vectorCase.initial ?? "";

    if (id === "unicode-index-conversion") {
      const encoder = new TextEncoder();
      const utf8Bytes = encoder.encode(initial).byteLength;
      const utf16Units = initial.length;
      const scalars = Array.from(initial).length;
      requireEqual(
        utf8Bytes,
        vectorCase.expected.utf8_bytes,
        `${id}:utf8_bytes`,
      );
      requireEqual(
        utf16Units,
        vectorCase.expected.utf16_code_units,
        `${id}:utf16_code_units`,
      );
      requireEqual(
        scalars,
        vectorCase.expected.unicode_scalars,
        `${id}:unicode_scalars`,
      );
      const boundaries = computeScalarBoundaries(initial);
      const expectedBoundaries = vectorCase.expected.scalar_boundaries ?? [];
      requireEqual(
        boundaries.length,
        expectedBoundaries.length,
        `${id}:boundaries.length`,
      );
      for (let i = 0; i < boundaries.length; i += 1) {
        requireEqual(
          boundaries[i]!.scalar,
          expectedBoundaries[i]!.scalar,
          `${id}:boundary[${i}].scalar`,
        );
        requireEqual(
          boundaries[i]!.utf8,
          expectedBoundaries[i]!.utf8,
          `${id}:boundary[${i}].utf8`,
        );
        requireEqual(
          boundaries[i]!.utf16,
          expectedBoundaries[i]!.utf16,
          `${id}:boundary[${i}].utf16`,
        );
      }

      const rt = factory.create({
        documentIdHex: ZERO_ID_HEX,
        scopeIdHex: ZERO_ID_HEX,
        actorIdHex: BASE_ACTOR_HEX,
      });
      try {
        // The text is one root text that the first change creates (ADR-0022 decision 2.3).
        const { textIdHex, commit } = commitRootTextWith(rt, initial);
        for (const boundary of boundaries) {
          const blob = rt.anchorAt(
            textIdHex,
            boundary.scalar,
            "BeforeConcurrent",
          );
          requireEqual(
            rt.resolveAnchor(blob),
            boundary.scalar,
            `${id}:resolveAnchor(${boundary.scalar})`,
          );
        }
        digests.push({
          id,
          kind: "text-v1",
          visibleText: rt.visibleText(textIdHex),
          stateHashHex: commit.stateHashHex,
        });
      } finally {
        rt.free();
      }
      continue;
    }

    let baseSnapshotBytes: Uint8Array;
    let baseVisible: string;
    let textIdHex = "";
    const anchorBlobs = new Map<string, Uint8Array>();

    const base = factory.create({
      documentIdHex: ZERO_ID_HEX,
      scopeIdHex: ZERO_ID_HEX,
      actorIdHex: BASE_ACTOR_HEX,
    });
    try {
      // The base creates the root text of the vector (ADR-0022 decision 2.3), even when its
      // initial content is empty.
      textIdHex = commitRootTextWith(base, initial).textIdHex;
      for (const step of vectorCase.setup ?? []) {
        if (step.mark) {
          base.setMark(
            textIdHex,
            step.mark.start_scalar,
            step.mark.end_scalar,
            step.mark.key,
            step.mark.value,
            step.mark.boundary_mode,
          );
        }
      }
      for (const anchorSpec of vectorCase.anchors ?? []) {
        anchorBlobs.set(
          anchorSpec.name,
          base.anchorAt(
            textIdHex,
            anchorSpec.scalar_index,
            anchorSpec.association,
          ),
        );
      }
      baseSnapshotBytes = base.snapshot().snapshotBlobBytes;
      baseVisible = base.visibleText(textIdHex);
    } finally {
      base.free();
    }

    const branchChanges: Uint8Array[] = [];
    for (const branch of vectorCase.branches ?? []) {
      const brRt = factory.fromSnapshot(baseSnapshotBytes, branch.actor);
      try {
        const commands: RuntimeCommandSpec[] = branch.commands.map((cmd) => {
          if (cmd.insert) {
            return {
              kind: "insertText",
              textIdHex,
              scalarIndex: cmd.insert.scalar_index,
              text: cmd.insert.text,
            };
          }
          if (cmd.delete) {
            return {
              kind: "deleteText",
              textIdHex,
              startScalar: cmd.delete.start_scalar,
              endScalar: cmd.delete.end_scalar,
            };
          }
          throw new Error(`Unsupported command in ${id}`);
        });
        const commit = brRt.transact(true, commands);
        branchChanges.push(commit.outboundChange);
      } finally {
        brRt.free();
      }
    }

    const indices = branchChanges.map((_, idx) => idx);
    const deliveries: ReadonlyArray<ReadonlyArray<number>> =
      vectorCase.deliveries === "all_permutations"
        ? connectorPermutations(indices)
        : (vectorCase.deliveries ?? [indices]);

    let canonicalHash: string | null = null;
    let canonicalVisible: string | null = null;

    for (const delivery of deliveries) {
      const replica = factory.fromSnapshot(baseSnapshotBytes, BASE_ACTOR_HEX);
      try {
        let projection = baseVisible;
        let acceptedTotal = 0;
        for (const index of delivery) {
          const applied = replica.applyChange(branchChanges[index]!);
          acceptedTotal += applied.acceptedChanges;
          projection = applyConnectorTextPatches(projection, applied.patches);
          requireEqual(
            projection,
            replica.visibleText(textIdHex),
            `${id}:patchProjection`,
          );
        }
        const visible = replica.visibleText(textIdHex);
        if (vectorCase.expected.visible_text !== undefined) {
          requireEqual(
            visible,
            vectorCase.expected.visible_text,
            `${id}:visible_text`,
          );
        }
        for (const forbidden of vectorCase.expected.forbidden_substrings ?? []) {
          requireCondition(
            !visible.includes(forbidden),
            `${id}:forbidden_substring(${forbidden})`,
          );
        }
        for (const run of vectorCase.expected.contiguous_runs ?? []) {
          requireCondition(
            visible.includes(run),
            `${id}:contiguous_run(${run})`,
          );
        }
        if (vectorCase.expected.resolved_scalar_indexes) {
          for (const [name, expectedIdx] of Object.entries(
            vectorCase.expected.resolved_scalar_indexes,
          )) {
            const blob = anchorBlobs.get(name);
            requireCondition(blob !== undefined, `${id}:anchor(${name})`);
            requireEqual(
              replica.resolveAnchor(blob!),
              expectedIdx,
              `${id}:resolveAnchor(${name})`,
            );
          }
        }
        if (vectorCase.expected.change_applied_count !== undefined) {
          requireEqual(
            acceptedTotal,
            vectorCase.expected.change_applied_count,
            `${id}:change_applied_count`,
          );
        }
        const stateHashHex = replica.stateHashHex();
        if (canonicalHash !== null) {
          requireEqual(stateHashHex, canonicalHash, `${id}:permutationHash`);
        } else {
          canonicalHash = stateHashHex;
          canonicalVisible = visible;
        }
      } finally {
        replica.free();
      }
    }

    digests.push({
      id,
      kind: "text-v1",
      visibleText: canonicalVisible!,
      stateHashHex: canonicalHash!,
    });
  }

  // 2. Abstract replication vectors (`replication-v1-cases.json`)
  for (const repCase of bundle.replicationVectors.cases) {
    const id = repCase.id;
    switch (id) {
      case "child-before-parent": {
        const author = factory.create({
          documentIdHex: ZERO_ID_HEX,
          scopeIdHex: ZERO_ID_HEX,
          actorIdHex: BASE_ACTOR_HEX,
        });
        try {
          const replica = factory.create({
            documentIdHex: ZERO_ID_HEX,
            scopeIdHex: ZERO_ID_HEX,
            actorIdHex: OBSERVER_ACTOR_HEX,
          });
          try {
            // The first change of the author creates the root text, so the second change depends
            // on the creation and the replica buffers it until the first change arrives.
            const { textIdHex, commit: a1 } = commitRootTextWith(author, "a1");
            const a2 = author.insertText(textIdHex, 2, "a2");
            const first = replica.applyChange(a2.outboundChange);
            requireEqual(first.acceptedChanges, 0, `${id}:first.accepted`);
            requireEqual(first.pendingChanges, 1, `${id}:first.pending`);
            requireEqual(first.patches.length, 0, `${id}:first.patches`);
            requireEqual(replica.visibleText(textIdHex), "", `${id}:first.vis`);
            const second = replica.applyChange(a1.outboundChange);
            requireEqual(second.acceptedChanges, 2, `${id}:second.accepted`);
            requireEqual(second.pendingChanges, 0, `${id}:second.pending`);
            requireEqual(
              replica.visibleText(textIdHex),
              "a1a2",
              `${id}:second.vis`,
            );
            requireEqual(
              replica.stateHashHex(),
              author.stateHashHex(),
              `${id}:stateHash`,
            );
            digests.push({
              id,
              kind: "replication-v1",
              visibleText: replica.visibleText(textIdHex),
              stateHashHex: replica.stateHashHex(),
            });
          } finally {
            replica.free();
          }
        } finally {
          author.free();
        }
        break;
      }
      case "duplicate-change": {
        const author = factory.create({
          documentIdHex: ZERO_ID_HEX,
          scopeIdHex: ZERO_ID_HEX,
          actorIdHex: BASE_ACTOR_HEX,
        });
        try {
          const replica = factory.create({
            documentIdHex: ZERO_ID_HEX,
            scopeIdHex: ZERO_ID_HEX,
            actorIdHex: OBSERVER_ACTOR_HEX,
          });
          try {
            const { textIdHex, commit: a1 } = commitRootTextWith(author, "a1");
            const first = replica.applyChange(a1.outboundChange);
            requireEqual(first.acceptedChanges, 1, `${id}:first.accepted`);
            requireEqual(first.pendingChanges, 0, `${id}:first.pending`);
            for (let i = 0; i < 2; i += 1) {
              const dup = replica.applyChange(a1.outboundChange);
              requireEqual(dup.acceptedChanges, 0, `${id}:dup.accepted`);
              requireEqual(dup.pendingChanges, 0, `${id}:dup.pending`);
              requireEqual(dup.patches.length, 0, `${id}:dup.patches`);
            }
            requireEqual(replica.visibleText(textIdHex), "a1", `${id}:vis`);
            requireEqual(
              replica.stateHashHex(),
              author.stateHashHex(),
              `${id}:stateHash`,
            );
            digests.push({
              id,
              kind: "replication-v1",
              visibleText: replica.visibleText(textIdHex),
              stateHashHex: replica.stateHashHex(),
            });
          } finally {
            replica.free();
          }
        } finally {
          author.free();
        }
        break;
      }
      case "actor-fork-deterministic-winner": {
        const created: ArcaRuntime[] = [];
        try {
          const createTracked = (actorIdHex: string): ArcaRuntime => {
            const rt = factory.create({
              documentIdHex: ZERO_ID_HEX,
              scopeIdHex: ZERO_ID_HEX,
              actorIdHex,
            });
            created.push(rt);
            return rt;
          };
          const authorA = createTracked(BASE_ACTOR_HEX);
          const authorB = createTracked(BASE_ACTOR_HEX);
          const r1 = createTracked(OBSERVER_ACTOR_HEX);
          const r2 = createTracked(OBSERVER_ACTOR_HEX);
          // Two replicas of one actor create the same root text and fill it differently.
          const { textIdHex, commit: forkA } = commitRootTextWith(
            authorA,
            "fork-alpha",
          );
          const { commit: forkB } = commitRootTextWith(authorB, "fork-beta");
          const [lowBytes, highBytes, lowText] =
            forkA.changeIdHex < forkB.changeIdHex
              ? [forkA.outboundChange, forkB.outboundChange, "fork-alpha"]
              : [forkB.outboundChange, forkA.outboundChange, "fork-beta"];
          r1.applyChange(lowBytes);
          r1.applyChange(highBytes);
          r2.applyChange(highBytes);
          r2.applyChange(lowBytes);
          requireEqual(r1.visibleText(textIdHex), lowText, `${id}:r1.vis`);
          requireEqual(r2.visibleText(textIdHex), lowText, `${id}:r2.vis`);
          requireEqual(r1.stateHashHex(), r2.stateHashHex(), `${id}:hash`);
          digests.push({
            id,
            kind: "replication-v1",
            visibleText: r1.visibleText(textIdHex),
            stateHashHex: r1.stateHashHex(),
          });
        } finally {
          for (const rt of created) {
            rt.free();
          }
        }
        break;
      }
      case "three-concurrent-change-permutations": {
        const actors = [
          "00000000000000000000000000000001",
          "00000000000000000000000000000002",
          "00000000000000000000000000000003",
        ];
        const texts = ["a1", "b1", "c1"];
        const shared = sharedTextBase(factory);
        const changes: Uint8Array[] = [];
        for (let i = 0; i < 3; i += 1) {
          const rt = factory.fromSnapshot(shared.snapshotBytes, actors[i]!);
          try {
            changes.push(
              rt.insertText(shared.textIdHex, 0, texts[i]!).outboundChange,
            );
          } finally {
            rt.free();
          }
        }
        let expectedHash: string | null = null;
        for (const order of connectorPermutations([0, 1, 2])) {
          const replica = factory.fromSnapshot(
            shared.snapshotBytes,
            OBSERVER_ACTOR_HEX,
          );
          try {
            let proj = "";
            for (const idx of order) {
              const applied = replica.applyChange(changes[idx]!);
              proj = applyConnectorTextPatches(proj, applied.patches);
            }
            requireEqual(proj, "a1b1c1", `${id}:proj`);
            requireEqual(
              replica.visibleText(shared.textIdHex),
              "a1b1c1",
              `${id}:vis`,
            );
            const h = replica.stateHashHex();
            if (expectedHash !== null) {
              requireEqual(h, expectedHash, `${id}:hash`);
            } else {
              expectedHash = h;
            }
          } finally {
            replica.free();
          }
        }
        digests.push({
          id,
          kind: "replication-v1",
          visibleText: "a1b1c1",
          stateHashHex: expectedHash!,
        });
        break;
      }
      case "merge-barrier-collapses-frontier": {
        const actors = [
          "00000000000000000000000000000001",
          "00000000000000000000000000000002",
          "00000000000000000000000000000003",
        ];
        const texts = ["a1", "b1", "c1"];
        const shared = sharedTextBase(factory);
        const changes: Uint8Array[] = [];
        for (let i = 0; i < 3; i += 1) {
          const rt = factory.fromSnapshot(shared.snapshotBytes, actors[i]!);
          try {
            changes.push(
              rt.insertText(shared.textIdHex, 0, texts[i]!).outboundChange,
            );
          } finally {
            rt.free();
          }
        }
        const barrierRt = factory.fromSnapshot(
          shared.snapshotBytes,
          "00000000000000000000000000000004",
        );
        try {
          for (const ch of changes) {
            barrierRt.applyChange(ch);
          }
          const barrier = barrierRt.insertText(shared.textIdHex, 6, "!");
          for (const order of connectorPermutations([0, 1, 2])) {
            const replica = factory.fromSnapshot(
              shared.snapshotBytes,
              OBSERVER_ACTOR_HEX,
            );
            try {
              for (const idx of order) {
                replica.applyChange(changes[idx]!);
              }
              replica.applyChange(barrier.outboundChange);
              requireEqual(
                replica.visibleText(shared.textIdHex),
                "a1b1c1!",
                `${id}:vis`,
              );
              requireEqual(
                replica.stateHashHex(),
                barrier.stateHashHex,
                `${id}:hash`,
              );
            } finally {
              replica.free();
            }
          }
          digests.push({
            id,
            kind: "replication-v1",
            visibleText: "a1b1c1!",
            stateHashHex: barrier.stateHashHex,
          });
        } finally {
          barrierRt.free();
        }
        break;
      }
      default:
        throw new Error(`Unknown replication vector id: ${id}`);
    }
  }

  // 3. Binary goldens (`binary-v1-goldens.json`)
  const goldens = bundle.binaryGoldens;
  const txGolden = goldens.transaction_lifecycle[0]!;
  const snapshotGolden = (id: string) => {
    const golden = goldens.snapshots.find((item) => item.id === id);
    if (!golden) {
      throw new Error(`Missing snapshot golden ${id}`);
    }
    return golden;
  };

  // Every snapshot golden restores directly and re-snapshots byte-for-byte.
  for (const snapGolden of goldens.snapshots) {
    const restored = factory.fromSnapshot(
      hexToBytes(snapGolden.snapshot_blob_hex),
      BASE_ACTOR_HEX,
    );
    try {
      requireEqual(
        restored.stateHashHex(),
        snapGolden.kernel_state_hash,
        `${snapGolden.id}:restoredStateHash`,
      );
      const artifact = restored.snapshot();
      requireEqual(
        bytesToHex(artifact.snapshotBlobBytes),
        snapGolden.snapshot_blob_hex,
        `${snapGolden.id}:snapshotBlobBytes`,
      );
      requireEqual(
        artifact.snapshotBlobHashHex,
        snapGolden.snapshot_blob_hash,
        `${snapGolden.id}:snapshotBlobHash`,
      );
      requireEqual(
        artifact.kernelStateHashHex,
        snapGolden.kernel_state_hash,
        `${snapGolden.id}:kernelStateHash`,
      );
    } finally {
      restored.free();
    }
  }

  const emptyGolden = snapshotGolden("empty");
  const emptyRt = factory.create({
    documentIdHex: ZERO_ID_HEX,
    scopeIdHex: ZERO_ID_HEX,
    actorIdHex: BASE_ACTOR_HEX,
  });
  try {
    requireEqual(
      emptyRt.stateHashHex(),
      txGolden.initial_kernel_state_hash,
      "empty-runtime:txInitialStateHash",
    );
    requireEqual(
      emptyRt.stateHashHex(),
      emptyGolden.kernel_state_hash,
      "empty-runtime:snapshotGoldenStateHash",
    );
    requireEqual(
      bytesToHex(emptyRt.snapshot().snapshotBlobBytes),
      emptyGolden.snapshot_blob_hex,
      "empty-runtime:snapshotBlobBytes",
    );
    digests.push({
      id: "empty-runtime",
      kind: "binary-v1-snapshot",
      visibleText: "",
      stateHashHex: emptyRt.stateHashHex(),
    });
  } finally {
    emptyRt.free();
  }

  const populatedGolden = snapshotGolden("populated");
  const { runtime: popRt, textIdHex: popTextIdHex } =
    buildPopulatedGoldenRuntime(factory);
  try {
    requireEqual(
      popRt.stateHashHex(),
      populatedGolden.kernel_state_hash,
      "populated-authoring:snapshotGoldenStateHash",
    );
    requireEqual(
      bytesToHex(popRt.snapshot().snapshotBlobBytes),
      populatedGolden.snapshot_blob_hex,
      "populated-authoring:snapshotBlobBytes",
    );
    digests.push({
      id: "populated-authoring",
      kind: "binary-v1-snapshot",
      visibleText: popRt.visibleText(popTextIdHex),
      stateHashHex: popRt.stateHashHex(),
    });
  } finally {
    popRt.free();
  }

  const baseSnapBytes = hexToBytes(
    goldens.command_vectors.base_snapshot_blob_hex,
  );
  const baseIdentities = commandBaseIdentities(
    factory,
    goldens.command_vectors.base_snapshot_blob_hex,
  );
  // The command vectors name the root text that their base document creates.
  requireEqual(
    baseIdentities.textIdHex,
    goldens.command_vectors.text_id,
    "command_vectors:textId",
  );
  for (const cmdCase of goldens.command_vectors.cases) {
    const rt = factory.fromSnapshot(
      baseSnapBytes,
      goldens.command_vectors.actor_id,
    );
    try {
      requireEqual(
        rt.stateHashHex(),
        goldens.command_vectors.base_kernel_state_hash,
        `${cmdCase.id}:baseStateHash`,
      );
      const res = rt.transact(true, [
        commandForGoldenCase(cmdCase.id, baseIdentities),
      ]);
      requireEqual(res.changeIdHex, cmdCase.change_id, `${cmdCase.id}:changeId`);
      requireEqual(
        bytesToHex(res.outboundChange),
        cmdCase.outbound_change_cbor_hex,
        `${cmdCase.id}:outboundChange`,
      );
      requireEqual(
        bytesToHex(res.patchesBytes),
        cmdCase.patches_cbor_hex,
        `${cmdCase.id}:patchesBytes`,
      );
      requireEqual(
        res.stateHashHex,
        cmdCase.post_kernel_state_hash,
        `${cmdCase.id}:postStateHash`,
      );
      digests.push({
        id: cmdCase.id,
        kind: "binary-v1-command",
        visibleText: rt.visibleText(baseIdentities.textIdHex),
        stateHashHex: res.stateHashHex,
      });
    } finally {
      rt.free();
    }
  }

  // Transaction lifecycle golden
  {
    const txRt = factory.create({
      documentIdHex: ZERO_ID_HEX,
      scopeIdHex: ZERO_ID_HEX,
      actorIdHex: txGolden.actor_id,
    });
    try {
      const txHandle = txRt.beginTransaction(true);
      // Step 0 creates the root text and reports its identity (ADR-0022 decision 2.3); the later
      // steps write it.
      const s0 = txRt.executeCommand(txHandle, { kind: "createRootText" });
      const txTextId = createdRootTextId(s0);
      requireEqual(txTextId, txGolden.text_id, "txGolden:textId");
      requireEqual(s0.patches.length, 0, "txGolden:step0");
      const s1 = txRt.executeCommand(txHandle, {
        kind: "createHeading",
        level: 1,
        blockIndex: 0,
      });
      requireEqual(
        bytesToHex(s1.patchesBytes),
        txGolden.step_1_patches_cbor_hex,
        "txGolden:step1",
      );
      const s2 = txRt.executeCommand(txHandle, {
        kind: "insertText",
        textIdHex: txTextId,
        scalarIndex: 0,
        text: "Hi🌍!",
      });
      requireEqual(
        bytesToHex(s2.patchesBytes),
        txGolden.step_2_patches_cbor_hex,
        "txGolden:step2",
      );
      let step3Failed = false;
      try {
        txRt.executeCommand(txHandle, {
          kind: "deleteText",
          textIdHex: txTextId,
          startScalar: 2,
          endScalar: 99,
        });
      } catch (error) {
        step3Failed =
          isArcaError(error) && error.code === txGolden.step_3_expected_error;
      }
      requireCondition(step3Failed, "txGolden:step3Failed");
      const s4 = txRt.executeCommand(txHandle, {
        kind: "setMark",
        textIdHex: txTextId,
        startScalar: 0,
        endScalar: 3,
        key: "core.bold",
        value: true,
        boundaryMode: "Fixed",
      });
      requireEqual(
        bytesToHex(s4.patchesBytes),
        txGolden.step_4_patches_cbor_hex,
        "txGolden:step4",
      );
      const committed = txRt.commitTransaction(txHandle);
      requireEqual(
        committed.changeIdHex,
        txGolden.committed_change_id,
        "txGolden:committedChangeId",
      );
      requireEqual(
        bytesToHex(committed.outboundChange),
        txGolden.committed_outbound_change_cbor_hex,
        "txGolden:committedOutbound",
      );
      requireEqual(
        bytesToHex(committed.patchesBytes),
        txGolden.committed_patches_cbor_hex,
        "txGolden:committedPatches",
      );
      requireEqual(
        committed.stateHashHex,
        txGolden.post_commit_kernel_state_hash,
        "txGolden:postCommitHash",
      );
      requireEqual(
        txRt.visibleText(txTextId),
        txGolden.post_commit_visible_text,
        "txGolden:postCommitText",
      );
      const abortHandle = txRt.beginTransaction(true);
      txRt.executeCommand(abortHandle, {
        kind: "deleteText",
        textIdHex: txTextId,
        startScalar: 0,
        endScalar: 2,
      });
      txRt.abortTransaction(abortHandle);
      requireEqual(
        txRt.stateHashHex(),
        txGolden.post_commit_kernel_state_hash,
        "txGolden:postAbortHash",
      );
      const followup = txRt.insertText(txTextId, 4, "?");
      requireEqual(
        followup.changeIdHex,
        txGolden.followup_change_id,
        "txGolden:followupChangeId",
      );
      requireEqual(
        followup.stateHashHex,
        txGolden.post_followup_kernel_state_hash,
        "txGolden:followupStateHash",
      );
      requireEqual(
        txRt.visibleText(txTextId),
        txGolden.post_followup_visible_text,
        "txGolden:followupVisibleText",
      );
      digests.push({
        id: txGolden.id,
        kind: "binary-v1-transaction",
        visibleText: txRt.visibleText(txTextId),
        stateHashHex: followup.stateHashHex,
      });
    } finally {
      txRt.free();
    }
  }

  // Anchor vector golden
  {
    const anchorGolden = goldens.anchor_vectors[0]!;
    const rtA = factory.create({
      documentIdHex: ZERO_ID_HEX,
      scopeIdHex: ZERO_ID_HEX,
      actorIdHex: anchorGolden.actor_1_id,
    });
    try {
      const rtB = factory.create({
        documentIdHex: ZERO_ID_HEX,
        scopeIdHex: ZERO_ID_HEX,
        actorIdHex: anchorGolden.actor_2_id,
      });
      try {
        // The base change creates the root text and fills it (ADR-0022 decision 2.3, rule I4).
        const baseCommit = rtA.transact(true, [
          { kind: "createRootText" },
          {
            kind: "insertText",
            textIdHex: anchorGolden.text_id,
            scalarIndex: 0,
            text: "ab👋cd",
          },
        ]);
        requireEqual(
          baseCommit.created[0]?.idHex,
          anchorGolden.text_id,
          "anchorGolden:createdTextId",
        );
        requireEqual(
          baseCommit.changeIdHex,
          anchorGolden.base_change_id,
          "anchorGolden:baseChangeId",
        );
        rtB.applyChange(baseCommit.outboundChange);
        const specs: Array<[number, AnchorAssociation, string]> = [
          [0, "AfterConcurrent", anchorGolden.start_anchor_cbor_hex],
          [3, "BeforeConcurrent", anchorGolden.gap_before_anchor_cbor_hex],
          [3, "AfterConcurrent", anchorGolden.gap_after_anchor_cbor_hex],
          [5, "BeforeConcurrent", anchorGolden.end_anchor_cbor_hex],
        ];
        const blobs: Uint8Array[] = [];
        for (let i = 0; i < specs.length; i += 1) {
          const [scalarIndex, assoc, expectedHex] = specs[i]!;
          const blob = rtA.anchorAt(anchorGolden.text_id, scalarIndex, assoc);
          requireEqual(bytesToHex(blob), expectedHex, `anchorGolden:blob[${i}]`);
          requireEqual(
            rtA.resolveAnchor(blob),
            anchorGolden.initial_resolved[i]!,
            `anchorGolden:initial[${i}]`,
          );
          blobs.push(blob);
        }
        rtA.applyChange(
          hexToBytes(anchorGolden.concurrent_insert_change_cbor_hex),
        );
        for (let i = 0; i < blobs.length; i += 1) {
          requireEqual(
            rtA.resolveAnchor(blobs[i]!),
            anchorGolden.post_insert_resolved[i]!,
            `anchorGolden:postInsert[${i}]`,
          );
        }
        rtA.applyChange(
          hexToBytes(anchorGolden.concurrent_delete_change_cbor_hex),
        );
        for (let i = 0; i < blobs.length; i += 1) {
          requireEqual(
            rtA.resolveAnchor(blobs[i]!),
            anchorGolden.post_delete_resolved[i]!,
            `anchorGolden:postDelete[${i}]`,
          );
        }
        requireEqual(
          rtA.visibleText(anchorGolden.text_id),
          anchorGolden.post_delete_visible_text,
          "anchorGolden:postDeleteText",
        );
        requireEqual(
          rtA.stateHashHex(),
          anchorGolden.post_delete_kernel_state_hash,
          "anchorGolden:postDeleteHash",
        );
        digests.push({
          id: anchorGolden.id,
          kind: "binary-v1-anchor",
          visibleText: rtA.visibleText(anchorGolden.text_id),
          stateHashHex: rtA.stateHashHex(),
        });
      } finally {
        rtB.free();
      }
    } finally {
      rtA.free();
    }
  }

  // Undo vector golden
  {
    const undoGolden = goldens.undo_vectors[0]!;
    const undoRt = factory.create({
      documentIdHex: ZERO_ID_HEX,
      scopeIdHex: ZERO_ID_HEX,
      actorIdHex: undoGolden.actor_id,
    });
    try {
      // The first change creates the root text and fills it (ADR-0022 decision 2.3, rule I4).
      const u1 = undoRt.transact(true, [
        { kind: "createRootText" },
        {
          kind: "insertText",
          textIdHex: undoGolden.text_id,
          scalarIndex: 0,
          text: "Hello ",
        },
      ]);
      requireEqual(
        u1.created[0]?.idHex,
        undoGolden.text_id,
        "undoGolden:createdTextId",
      );
      requireEqual(
        u1.changeIdHex,
        undoGolden.setup_insert.change_id,
        "undoGolden:u1",
      );
      const u2 = undoRt.insertText(undoGolden.text_id, 6, "brave ");
      requireEqual(
        u2.changeIdHex,
        undoGolden.target_insert.change_id,
        "undoGolden:u2",
      );
      const u3 = undoRt.insertText(undoGolden.text_id, 12, "world");
      requireEqual(
        u3.changeIdHex,
        undoGolden.later_insert.change_id,
        "undoGolden:u3",
      );
      const undone = undoRt.undoChange(u2.changeIdHex);
      requireEqual(
        undone.changeIdHex,
        undoGolden.undo.change_id,
        "undoGolden:undoChangeId",
      );
      requireEqual(
        undoRt.visibleText(undoGolden.text_id),
        undoGolden.undo.post_visible_text,
        "undoGolden:undoVisibleText",
      );
      const del = undoRt.deleteText(undoGolden.text_id, 5, 11);
      requireEqual(
        del.changeIdHex,
        undoGolden.unsupported_delete_target.change_id,
        "undoGolden:delChangeId",
      );
      requireEqual(
        del.stateHashHex,
        undoGolden.unsupported_delete_target.post_kernel_state_hash,
        "undoGolden:delStateHash",
      );
      let unsupportedRejected = false;
      try {
        undoRt.undoChange(del.changeIdHex);
      } catch (error) {
        unsupportedRejected =
          isArcaError(error) &&
          error.code === undoGolden.unsupported_delete_target.expected_error;
      }
      requireCondition(unsupportedRejected, "undoGolden:UnsupportedUndo");
      // The digest pins one state, the state after the later delete, so the visible text is sampled
      // there too (RM4.7 review fix, X7); the text after the undo was checked against the vector above.
      digests.push({
        id: undoGolden.id,
        kind: "binary-v1-undo",
        visibleText: undoRt.visibleText(undoGolden.text_id),
        stateHashHex: del.stateHashHex,
      });
    } finally {
      undoRt.free();
    }
  }

  return digests;
}
