import type { InlineKind, PlacementTarget } from "@arca9/collab/client";

import type { ArcaBlockCreateSpec } from "./editor_commands";
import type { ArcaBlockActions } from "./types";

/** The command kinds a host policy is asked about before they reach the runtime. */
export type ArcaBlockCommandKind =
  | "delete"
  | "merge"
  | "convert"
  | "move"
  | "indent"
  | "split"
  | "create"
  | "duplicate"
  | "editText"
  | "setField";

/** Formatting mark action carried on an `editText` command intent. */
export type ArcaBlockCommandMarkAction = "set" | "clear" | "toggle";

/**
 * One command that a host policy may allow or refuse.
 *
 * - `blockId`: the block the command acts on (the block that disappears for `merge`, the owner of the text for `editText`,
 *   the table or the column group for table and column edits). `null` for `create` and for a text without a known owner.
 * - `targetBlockId`: the other block involved (the previous sibling for `merge`, the anchor block of a `create` placement,
 *   the removed or toggled row or column for table edits).
 * - `target`: the destination slot or scope root (`create`, `move`, `duplicate`).
 * - `field`: the field or slot the command changes (`setField`, `editText`).
 * - `spec`: the requested block (`create`, `convert`).
 * - `typeId`: the type id of the block that is created (`create`), converted to (`convert`) or copied (`duplicate`).
 * - `markKey`: canonical normalized mark key (e.g. `"core.bold"`, `"core.link"`, `"core.color"`) when a single mark key is targeted (`editText`).
 * - `markKeys`: sorted, deduplicated canonical normalized mark keys for single-mark, multi-mark, and rich-paste `editText` commands.
 * - `markAction`: `"set" | "clear" | "toggle"` when marks are explicitly set, cleared, or toggled (`editText`).
 * - `inlineKind`: canonical inline atom kind (`"core.mention"` etc.) when a single inline atom kind is inserted (`editText`).
 * - `inlineKinds`: sorted, deduplicated canonical inline atom kinds for inline insertion and rich paste (`editText`).
 */
export interface ArcaBlockCommandIntent {
  readonly kind: ArcaBlockCommandKind;
  readonly blockId: string | null;
  readonly targetBlockId?: string;
  readonly target?: PlacementTarget;
  readonly field?: string;
  readonly spec?: ArcaBlockCreateSpec;
  readonly typeId?: string;
  readonly markKey?: string;
  readonly markKeys?: readonly string[];
  readonly markAction?: ArcaBlockCommandMarkAction;
  readonly inlineKind?: InlineKind;
  readonly inlineKinds?: readonly InlineKind[];
}

/** The `code` carried by `ArcaBlockCommandRefusedError`. */
export const ARCA_COMMAND_REFUSED_CODE = "CommandRefused" as const;

/** Rejection of a guarded command that the host policy refused. Nothing reached the runtime. */
export class ArcaBlockCommandRefusedError extends Error {
  public readonly code = ARCA_COMMAND_REFUSED_CODE;
  public readonly intent: ArcaBlockCommandIntent;

  constructor(intent: ArcaBlockCommandIntent) {
    super(
      intent.blockId === null
        ? `The host policy refused the ${intent.kind} command`
        : `The host policy refused the ${intent.kind} command on block ${intent.blockId}`,
    );
    this.name = "ArcaBlockCommandRefusedError";
    this.intent = intent;
  }
}

/** Structural check (works across duplicate module copies): `code` is `CommandRefused` and an `intent` object is present. */
export function isArcaBlockCommandRefusedError(
  error: unknown,
): error is ArcaBlockCommandRefusedError {
  if (typeof error !== "object" || error === null) {
    return false;
  }
  const candidate = error as { readonly code?: unknown; readonly intent?: unknown };
  return (
    candidate.code === ARCA_COMMAND_REFUSED_CODE &&
    typeof candidate.intent === "object" &&
    candidate.intent !== null
  );
}

/**
 * The single place that decides where a command failure goes: a refusal is told to `actions.onCommandRefused` and never
 * reaches `actions.onError`; every other error keeps going to `actions.onError`.
 */
export function reportArcaCommandError(
  actions: ArcaBlockActions | undefined,
  error: unknown,
): void {
  if (isArcaBlockCommandRefusedError(error)) {
    actions?.onCommandRefused?.(error.intent);
    return;
  }
  actions?.onError?.(error);
}
