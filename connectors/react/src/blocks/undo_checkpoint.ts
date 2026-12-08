/**
 * Undo checkpoint tokens and the shared "undo until the floor" loop.
 *
 * The runtime keeps the session undo stack inside the engine and exposes only `canUndo()`. A checkpoint is therefore exact
 * only when it is taken while that stack is empty: undoing until `canUndo()` is false then reverts every local change made
 * since the checkpoint, never anything older, and keeps what other replicas wrote (undo is selective).
 */

export const ARCA_UNDO_CHECKPOINT_KIND = "arca-undo-checkpoint" as const;

/** Upper bound of undo steps one `undoToCheckpoint` performs (the runtime stack holds at most 1000 entries). */
export const ARCA_UNDO_CHECKPOINT_MAX_STEPS = 10_000;

/** Opaque token returned by `createUndoCheckpoint()`. Plain frozen data. */
export interface ArcaUndoCheckpoint {
  readonly kind: typeof ARCA_UNDO_CHECKPOINT_KIND;
  readonly sourceId: number;
  readonly epoch: number;
  readonly serial: number;
}

export type ArcaUndoCheckpointInvalidReason =
  | "foreign-source"
  | "stale-epoch"
  | "floor-not-empty"
  | "not-connected"
  | "disposed"
  | "unknown-token"
  | "step-limit"
  | "evicted"
  | "stale";

const INVALID_MESSAGES: Readonly<Record<ArcaUndoCheckpointInvalidReason, string>> = {
  "foreign-source": "The undo checkpoint was created by another data source",
  "stale-epoch":
    "The undo checkpoint is stale: the session history was replaced or the connection was lost after it was created",
  "floor-not-empty":
    "An undo checkpoint can only be created while the session undo stack is empty: the runtime does not expose its undo depth",
  "not-connected": "An undo checkpoint needs a connected session",
  disposed: "The data source was disposed",
  "unknown-token": "The undo checkpoint is not known to this data source",
  "step-limit": "Undoing to the checkpoint did not reach an empty undo stack within the step limit",
  evicted:
    "The undo checkpoint was evicted from the session undo stack (exceeded the 1,000-entry retention cap)",
  stale:
    "The undo checkpoint is stale because local history was undone past it and branched onto a new path",
};

/** Rejection or throw of an unusable checkpoint. */
export class ArcaUndoCheckpointInvalidError extends Error {
  public readonly code = "UndoCheckpointInvalid" as const;
  public readonly reason: ArcaUndoCheckpointInvalidReason;
  public readonly arcaCode?: "UndoMarkEvicted" | "UndoMarkStale";

  constructor(
    reason: ArcaUndoCheckpointInvalidReason,
    arcaCode?: "UndoMarkEvicted" | "UndoMarkStale",
  ) {
    super(INVALID_MESSAGES[reason]);
    this.name = "ArcaUndoCheckpointInvalidError";
    this.reason = reason;
    if (arcaCode !== undefined) {
      this.arcaCode = arcaCode;
    }
  }
}

/**
 * Classifies an engine or relay `UndoMarkEvicted` / `UndoMarkStale` refusal into an
 * `ArcaUndoCheckpointInvalidError`, or returns `null` if `error` is unrelated.
 */
export function classifyArcaUndoMarkError(
  error: unknown,
): ArcaUndoCheckpointInvalidError | null {
  if (error instanceof ArcaUndoCheckpointInvalidError) {
    return error;
  }
  if (typeof error === "object" && error !== null) {
    const rec = error as {
      readonly code?: unknown;
      readonly message?: unknown;
      readonly nackCode?: unknown;
      readonly status?: unknown;
      readonly subcode?: unknown;
      readonly details?: { readonly status?: unknown; readonly subcode?: unknown };
    };
    const code = typeof rec.code === "string" ? rec.code : "";
    const nackCode = typeof rec.nackCode === "string" ? rec.nackCode : "";
    const message = typeof rec.message === "string" ? rec.message : "";
    const status = typeof rec.status === "number" ? rec.status : rec.details?.status;
    const subcode = typeof rec.subcode === "number" ? rec.subcode : rec.details?.subcode;
    if (
      code === "UndoMarkEvicted" ||
      nackCode === "UndoMarkEvicted" ||
      (status === 12 && subcode === 3) ||
      message.includes("UndoMarkEvicted") ||
      message.includes("reason=undo_mark_evicted")
    ) {
      return new ArcaUndoCheckpointInvalidError("evicted", "UndoMarkEvicted");
    }
    if (
      code === "UndoMarkStale" ||
      nackCode === "UndoMarkStale" ||
      (status === 12 && subcode === 4) ||
      message.includes("UndoMarkStale") ||
      message.includes("reason=undo_mark_stale")
    ) {
      return new ArcaUndoCheckpointInvalidError("stale", "UndoMarkStale");
    }
  }
  return null;
}

let undoCheckpointSourceSeq = 0;

/** A process-unique id for a data source, so a token cannot be used on another source. */
export function nextArcaUndoCheckpointSourceId(): number {
  undoCheckpointSourceSeq += 1;
  return undoCheckpointSourceSeq;
}

export function createArcaUndoCheckpointToken(
  sourceId: number,
  epoch: number,
  serial: number,
): ArcaUndoCheckpoint {
  return Object.freeze({ kind: ARCA_UNDO_CHECKPOINT_KIND, sourceId, epoch, serial });
}

export interface ArcaUndoCheckpointOwner {
  readonly sourceId: number;
  readonly epoch: number;
  readonly disposed: boolean;
}

/** Throws `ArcaUndoCheckpointInvalidError` unless `checkpoint` was created by `owner` in its current epoch. */
export function validateArcaUndoCheckpoint(
  checkpoint: ArcaUndoCheckpoint,
  owner: ArcaUndoCheckpointOwner,
): void {
  if (owner.disposed) {
    throw new ArcaUndoCheckpointInvalidError("disposed");
  }
  if (
    typeof checkpoint !== "object" ||
    checkpoint === null ||
    checkpoint.kind !== ARCA_UNDO_CHECKPOINT_KIND
  ) {
    throw new ArcaUndoCheckpointInvalidError("unknown-token");
  }
  if (checkpoint.sourceId !== owner.sourceId) {
    throw new ArcaUndoCheckpointInvalidError("foreign-source");
  }
  if (checkpoint.epoch !== owner.epoch) {
    throw new ArcaUndoCheckpointInvalidError("stale-epoch");
  }
}

/**
 * Calls `undoOnce` while `canUndo()` is true. `undoOnce` resolves `true` when it undid something and `false` when there was
 * nothing to undo (the loop then stops even if `canUndo()` still says true). Returns the number of undo steps performed.
 */
export async function runArcaUndoUntilEmpty(
  canUndo: () => boolean,
  undoOnce: () => Promise<boolean>,
  maxSteps: number = ARCA_UNDO_CHECKPOINT_MAX_STEPS,
): Promise<number> {
  let steps = 0;
  while (canUndo()) {
    if (steps >= maxSteps) {
      throw new ArcaUndoCheckpointInvalidError("step-limit");
    }
    const performed = await undoOnce();
    if (!performed) {
      break;
    }
    steps += 1;
  }
  return steps;
}
