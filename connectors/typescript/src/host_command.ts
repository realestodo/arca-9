import { Cbor, decodeCborRoot, encodeCborValue, type CborValue } from "./cbor_codec";
import {
  assertValidScalarIndex,
  createArcaError,
  sha256Hex,
  type DatasetCellValueSpec,
  type DatasetFieldSpec,
  type MarkBoundaryMode,
} from "./core_types";

/**
 * Host commands (native-abi 1.0, RM4.5 R5; ADR-0022 decision 5): the closed grammar of generic
 * write commands that the WASM binding and the C ABI accept as canonical CBOR (`host-command` in
 * schemas/wire-protocol.cddl). This module is pure: it builds and reads bytes and never calls the
 * runtime. A connector builds host commands (and may offer sugar that builds them) and never emits
 * a low-level operation.
 *
 * Tags 1 to 13 and 15 to 18 are the step commands, in the command order of ADR-0022 decision 5 (tag
 * 15, `createRootText`, is the root text creation of decision 2.3; tag 16, `insertInline`, is the
 * inline atom of ADR-0024 decision 1); tag 14 is an atomic batch of step commands. A command names existing identities only: a creating command reports the identities
 * that it created, and a later step of the same transaction names them from that report (rule I4).
 * A text exists only after `createRootText` (or an owning component) created it: a host never
 * chooses a text identity, and a text command on any other identity is refused.
 */

export const HOST_COMMAND_TRANSACTION_TAG = 14;
export const HOST_COMMAND_CONDITIONAL_TRANSACTION_TAG = 20;
export const MAX_HOST_PRECONDITIONS = 64;
export const ATOMIC_GROUP_EXTENSION_KIND = "arcanine.atomic-group.v1";

/** Expected component lifecycle state in `HostPrecondition` tag `4` (`ADR-0029` Item 4). */
export type ComponentLifecycleExpected = "attached" | "detached" | "tombstoned";

/**
 * Commit-time / relay-acceptance precondition (`host-precondition` tags `0..=7`, `ADR-0029` Item 4).
 * Preconditions are evaluated strictly against live canonical state and never enter `change-body@2`.
 */
export type HostPrecondition =
  | { readonly kind: "frontierEquals"; readonly headsHex: readonly string[] }
  | { readonly kind: "stateHashEquals"; readonly stateHashHex: string }
  | { readonly kind: "textEquals"; readonly textIdHex: string; readonly expectedText: string }
  | {
      readonly kind: "textHashEquals";
      readonly textIdHex: string;
      readonly expectedSha256Hex: string;
    }
  | {
      readonly kind: "componentLifecycle";
      readonly componentIdHex: string;
      readonly expected: ComponentLifecycleExpected;
    }
  | {
      readonly kind: "fieldValueEquals";
      readonly componentIdHex: string;
      readonly field: string;
      readonly key: string | null;
      readonly expected: FieldValueSpec;
    }
  | {
      readonly kind: "slotChildrenEquals";
      readonly target: PlacementTarget;
      readonly expectedChildrenHex: readonly string[];
    }
  | {
      readonly kind: "subtreeHashEquals";
      readonly componentIdHex: string;
      readonly includeTexts: boolean;
      readonly includeComments: boolean;
      readonly maxDepth: number | null;
      readonly expectedSubtreeSha256Hex: string;
    };

/** Decoded advisory `arcanine.atomic-group.v1` chunk metadata from `ChangeBody.metadata[255]`. */
export interface ArcaAtomicGroupExtension {
  readonly groupIdHex: string;
  readonly index: number;
  readonly count: number;
  readonly actorIdHex: string;
}

/**
 * The closed set of inline kinds (ADR-0024 decision 1, rule I5): the identifiers of the CDDL rule
 * `inline-kind-id`. An inline atom is one scalar of a text, U+FFFC, with an immutable typed payload.
 */
export const INLINE_KINDS = [
  "core.mention",
  "core.date",
  "core.inline-equation",
  "core.footnote-reference",
] as const;

export type InlineKind = (typeof INLINE_KINDS)[number];

/**
 * The 14 active formatting mark keys in sorted canonical wire order (`mark-catalog-key`, ADR-0024 / ADR-0027).
 */
export const SCOPE_POLICY_MARK_CATALOG_KEYS = [
  "core.background-color",
  "core.bold",
  "core.code",
  "core.color",
  "core.font-family",
  "core.font-size",
  "core.highlight",
  "core.italic",
  "core.kbd",
  "core.link",
  "core.strikethrough",
  "core.subscript",
  "core.superscript",
  "core.underline",
] as const;

export type MarkCatalogKey = (typeof SCOPE_POLICY_MARK_CATALOG_KEYS)[number];

/**
 * Closed set of ADR-0027 Tier 3 protected component actions in strictly ascending canonical wire order.
 */
export const PROTECTED_ACTIONS = [
  "attach",
  "create",
  "detach",
  "move",
  "restore",
  "set_field",
  "tombstone",
] as const;

export type ProtectedAction = (typeof PROTECTED_ACTIONS)[number];

/** An unpinned component definition key (`component-definition-key`: `{ type_id, schema_version }`). */
export interface ComponentDefinitionKey {
  readonly typeId: string;
  readonly schemaVersion: number;
}

/** Input forms accepted for `scope_root.leading.entries[].field_equals`. */
export type ScopePolicyFieldEqualsInput =
  | ReadonlyMap<string, CborValue>
  | ReadonlyArray<readonly [string, CborValue]>
  | Readonly<Record<string, CborValue>>;

/** Input representation of one ADR-0027 Addition B leading-area entry. */
export interface ScopeRootLeadingEntryInput {
  readonly definition: ComponentDefinitionKey;
  readonly fieldEquals?: ScopePolicyFieldEqualsInput;
  readonly emptyTexts?: readonly string[];
}

/** Canonical decoded representation of one ADR-0027 Addition B leading-area entry. */
export interface ScopeRootLeadingEntry {
  readonly definition: ComponentDefinitionKey;
  readonly fieldEquals: ReadonlyMap<string, CborValue>;
  readonly emptyTexts: readonly string[];
}

/** Input representation of `scope-root-leading` (ADR-0027 Addition B). */
export interface ScopeRootLeadingInput {
  readonly entries: readonly ScopeRootLeadingEntryInput[];
  readonly max: number;
}

/** Canonical decoded representation of `scope-root-leading` (ADR-0027 Addition B). */
export interface ScopeRootLeading {
  readonly entries: readonly ScopeRootLeadingEntry[];
  readonly max: number;
}

/** Input representation of `scope-root-policy` (ADR-0027). */
export interface ScopeRootPolicyInput {
  readonly allowedDefinitions: readonly ComponentDefinitionKey[];
  readonly allowedCapabilities?: readonly string[];
  readonly max?: number | null;
  readonly leading?: ScopeRootLeadingInput | null;
}

/** Canonical decoded representation of `scope-root-policy` (ADR-0027). */
export interface ScopeRootPolicy {
  readonly allowedDefinitions: readonly ComponentDefinitionKey[];
  readonly allowedCapabilities: readonly string[];
  readonly max: number | null;
  readonly leading: ScopeRootLeading | null;
}

/** Input representation of `protected-definition-rule` (ADR-0027 Tier 3). */
export interface ProtectedDefinitionRuleInput {
  readonly definition: ComponentDefinitionKey;
  readonly protectedActions: readonly ProtectedAction[];
  readonly protectedFields?: readonly string[];
}

/** Canonical decoded representation of `protected-definition-rule` (ADR-0027 Tier 3). */
export interface ProtectedDefinitionRule {
  readonly definition: ComponentDefinitionKey;
  readonly protectedActions: readonly ProtectedAction[];
  readonly protectedFields: readonly string[];
}

/** Input representation of `text-policy-override` (ADR-0027). */
export interface TextPolicyOverrideInput {
  readonly definition: ComponentDefinitionKey;
  readonly field: string;
  readonly allowedMarks?: readonly string[] | null;
  readonly allowedInlines?: readonly InlineKind[] | null;
}

/** Canonical decoded representation of `text-policy-override` (ADR-0027). */
export interface TextPolicyOverride {
  readonly definition: ComponentDefinitionKey;
  readonly field: string;
  readonly allowedMarks: readonly MarkCatalogKey[] | null;
  readonly allowedInlines: readonly InlineKind[] | null;
}

/** Input representation of `scope-policy-v1` (ADR-0027, operation 132 / host command 19). */
export interface ScopePolicyV1Input {
  readonly scopeRoot?: ScopeRootPolicyInput | null;
  readonly protectedDefinitions?: readonly ProtectedDefinitionRuleInput[];
  readonly textPolicyOverrides?: readonly TextPolicyOverrideInput[];
}

/** Canonical decoded representation of `scope-policy-v1` (ADR-0027, operation 132 / host command 19). */
export interface ScopePolicyV1 {
  readonly scopeRoot: ScopeRootPolicy | null;
  readonly protectedDefinitions: readonly ProtectedDefinitionRule[];
  readonly textPolicyOverrides: readonly TextPolicyOverride[];
}

/** The status of a comment thread (ADR-0024 decision 5, rule K3): 0 is `open`, 1 is `resolved`. */
export type CommentStatus = "open" | "resolved";

/** A definition pinned by content hash (ADR-0022 rule R-c): `[type_id, schema_version, hash]`. */
export interface PinnedDefinitionKey {
  readonly typeId: string;
  readonly schemaVersion: number;
  readonly definitionHashHex: string;
}

/**
 * One entry of the key list of the effective registry (`registry-keys`, wire-protocol.cddl): the
 * hash of a definition and its `(type_id, schema_version)` key.
 */
export interface RegistryKey {
  readonly definitionHashHex: string;
  readonly typeId: string;
  readonly schemaVersion: number;
}

export type BlockRef =
  | { readonly kind: "start" }
  | { readonly kind: "end" }
  | { readonly kind: "component"; readonly componentIdHex: string };

export type PlacementTarget =
  | { readonly kind: "scopeRoot" }
  | { readonly kind: "slot"; readonly parentIdHex: string; readonly slot: string };

/** The reference of a component to another component (`component-reference`). */
export interface ComponentReferenceSpec {
  readonly targetScopeIdHex: string;
  readonly targetComponentIdHex: string;
}

/** The value of `SetField`: a value, or a clear of the field or of one key of a map field. */
export type FieldValueSpec =
  | { readonly kind: "set"; readonly value: CborValue }
  | { readonly kind: "clear" };

export type HostStepCommand =
  | {
      readonly kind: "insertText";
      readonly textIdHex: string;
      readonly scalarIndex: number;
      readonly text: string;
    }
  | {
      readonly kind: "deleteText";
      readonly textIdHex: string;
      readonly startScalar: number;
      readonly endScalar: number;
    }
  | {
      readonly kind: "setMark";
      readonly textIdHex: string;
      readonly startScalar: number;
      readonly endScalar: number;
      readonly key: string;
      readonly value: CborValue;
      readonly boundaryMode: MarkBoundaryMode;
    }
  | {
      readonly kind: "clearMark";
      readonly textIdHex: string;
      readonly startScalar: number;
      readonly endScalar: number;
      readonly key: string;
      readonly boundaryMode: MarkBoundaryMode;
    }
  | {
      readonly kind: "createComment";
      readonly textIdHex: string;
      readonly startScalar: number;
      readonly endScalar: number;
      readonly body: string;
      readonly createdBy: string | Uint8Array;
      readonly quotedContext: string | null;
    }
  | {
      /** Tag 17 (ADR-0024 decision 5, rule K2): one reply to the comment thread `commentIdHex`. */
      readonly kind: "appendComment";
      readonly commentIdHex: string;
      readonly body: string;
      readonly author: string | Uint8Array;
    }
  | {
      /** Tag 18 (ADR-0024 decision 5, rule K3): one write of the status of a comment thread. */
      readonly kind: "setCommentStatus";
      readonly commentIdHex: string;
      readonly status: CommentStatus;
    }
  | {
      readonly kind: "createComponent";
      readonly definition: PinnedDefinitionKey;
      readonly initialFields: ReadonlyArray<readonly [string, CborValue]>;
      readonly references: ReadonlyArray<readonly [string, ComponentReferenceSpec]>;
    }
  | {
      readonly kind: "setField";
      readonly componentIdHex: string;
      readonly field: string;
      readonly key: string | null;
      readonly value: FieldValueSpec;
    }
  | {
      readonly kind: "appendRegistryDefinitions";
      readonly definitions: readonly CborValue[];
    }
  | {
      readonly kind: "attachComponent" | "moveComponent" | "restoreComponent";
      readonly componentIdHex: string;
      readonly target: PlacementTarget;
      readonly before: BlockRef;
      readonly after: BlockRef;
    }
  | {
      readonly kind: "detachComponent" | "tombstoneComponent";
      readonly componentIdHex: string;
    }
  | { readonly kind: "createRootText" }
  | {
      /** Tag 16 (ADR-0024 decision 1): one inline atom at a visible gap, as operation 35. */
      readonly kind: "insertInline";
      readonly textIdHex: string;
      readonly scalarIndex: number;
      readonly inlineKind: InlineKind;
      readonly value: CborValue;
    }
  | {
      /** Tag 19 (ADR-0027): sets the document scope policy at genesis (`host-set-scope-policy`). */
      readonly kind: "setScopePolicy";
      readonly policy: ScopePolicyV1Input;
    };

export type HostCommand =
  | { readonly kind: "step"; readonly command: HostStepCommand }
  | { readonly kind: "transaction"; readonly commands: readonly HostStepCommand[] }
  | {
      readonly kind: "conditionalTransaction";
      readonly preconditions: readonly HostPrecondition[];
      readonly commands: readonly HostStepCommand[];
    };

const STEP_TAGS: Readonly<Record<HostStepCommand["kind"], number>> = Object.freeze({
  insertText: 1,
  deleteText: 2,
  setMark: 3,
  clearMark: 4,
  createComment: 5,
  createComponent: 6,
  setField: 7,
  appendRegistryDefinitions: 8,
  attachComponent: 9,
  moveComponent: 10,
  detachComponent: 11,
  tombstoneComponent: 12,
  restoreComponent: 13,
  createRootText: 15,
  insertInline: 16,
  appendComment: 17,
  setCommentStatus: 18,
  setScopePolicy: 19,
});

const BOUNDARY_MODE_CODES: Readonly<Record<MarkBoundaryMode, number>> = Object.freeze({
  Fixed: 0,
  Expanding: 1,
  Explicit: 2,
});

const MAX_TYPE_ID_BYTES = 128;
const MAX_FIELD_NAME_BYTES = 64;
const MAX_DATASET_IDENTIFIER_BYTES = 64;
const host_MAX_SCOPE_POLICY_LIST_ENTRIES = 64;
const host_MAX_SCOPE_POLICY_MAX_CHILDREN = 65_536;
const host_TYPE_ID_RE = /^[a-z][a-z0-9-]*(\.[a-z][a-z0-9-]*)+$/;
const host_FIELD_NAME_RE = /^[a-z][a-z0-9_]*$/;
const host_PROTECTED_ACTION_SET: ReadonlySet<string> = new Set(PROTECTED_ACTIONS);
const host_MARK_CATALOG_SET: ReadonlySet<string> = new Set(SCOPE_POLICY_MARK_CATALOG_KEYS);
const host_INLINE_KIND_SET: ReadonlySet<string> = new Set(INLINE_KINDS);
const hostTextEncoder = new TextEncoder();

function host_compareStrings(a: string, b: string): number {
  return a < b ? -1 : a > b ? 1 : 0;
}

function host_compareDefinitionKeys(
  a: ComponentDefinitionKey,
  b: ComponentDefinitionKey,
): number {
  const typeCmp = host_compareStrings(a.typeId, b.typeId);
  if (typeCmp !== 0) {
    return typeCmp;
  }
  return a.schemaVersion - b.schemaVersion;
}

function host_validateIdentifier(value: string, label: string): void {
  const byteLen = hostTextEncoder.encode(value).byteLength;
  if (byteLen < 1 || byteLen > MAX_TYPE_ID_BYTES || !host_TYPE_ID_RE.test(value)) {
    structural(`${label} is outside the identifier grammar`);
  }
}

function host_validateScopeFieldName(value: string, label: string): void {
  const byteLen = hostTextEncoder.encode(value).byteLength;
  if (byteLen < 1 || byteLen > MAX_FIELD_NAME_BYTES || !host_FIELD_NAME_RE.test(value)) {
    structural(`${label} is outside the field-name identifier grammar`);
  }
}

function host_validateDefinitionKey(
  key: ComponentDefinitionKey,
  label: string,
): ComponentDefinitionKey {
  if (typeof key !== "object" || key === null) {
    structural(`${label} must be a definition key object`);
  }
  if (typeof key.typeId !== "string") {
    structural(`${label}.typeId must be a string`);
  }
  host_validateIdentifier(key.typeId, `${label}.typeId`);
  if (
    typeof key.schemaVersion !== "number" ||
    !Number.isInteger(key.schemaVersion) ||
    key.schemaVersion < 1 ||
    key.schemaVersion > 0xffff_ffff
  ) {
    structural(`${label}.schemaVersion must be an integer in 1..=4294967295`);
  }
  return Object.freeze({ typeId: key.typeId, schemaVersion: key.schemaVersion });
}

function host_definitionKeyToCbor(key: ComponentDefinitionKey): CborValue {
  return Cbor.map([
    [Cbor.text("type_id"), Cbor.text(key.typeId)],
    [Cbor.text("schema_version"), Cbor.uint(key.schemaVersion)],
  ]);
}

function host_extractFieldEqualsEntries(
  input: ScopePolicyFieldEqualsInput | undefined,
  label: string,
): Array<readonly [string, CborValue]> {
  if (input === undefined) {
    return [];
  }
  const rawEntries: Array<readonly [string, CborValue]> =
    input instanceof Map
      ? Array.from(input.entries())
      : Array.isArray(input)
        ? Array.from(input)
        : Object.entries(input);
  if (rawEntries.length > host_MAX_SCOPE_POLICY_LIST_ENTRIES) {
    structural(`${label} exceeds ${host_MAX_SCOPE_POLICY_LIST_ENTRIES} entries`);
  }
  const seen = new Set<string>();
  const out: Array<readonly [string, CborValue]> = [];
  for (const [k, v] of rawEntries) {
    if (typeof k !== "string") {
      structural(`${label} keys must be strings`);
    }
    host_validateScopeFieldName(k, `${label} key`);
    if (seen.has(k)) {
      structural(`${label} contains duplicate field ${k}`);
    }
    seen.add(k);
    out.push([k, v]);
  }
  return out;
}

/**
 * Validates and converts a `ScopePolicyV1Input` into its canonical deterministic CBOR representation
 * (`scope-policy-v1`, ADR-0027 SP1), sorting order-independent lists strictly ascending and omitting
 * empty optional fields.
 */
export function scopePolicyV1ToCborValue(input: ScopePolicyV1Input): CborValue {
  if (typeof input !== "object" || input === null) {
    structural("scope-policy-v1 must be an object");
  }
  const topEntries: Array<readonly [CborValue, CborValue]> = [];

  if (input.scopeRoot !== undefined && input.scopeRoot !== null) {
    const root = input.scopeRoot;
    if (!Array.isArray(root.allowedDefinitions)) {
      structural("scope_root.allowed_definitions must be an array");
    }
    if (root.allowedDefinitions.length > host_MAX_SCOPE_POLICY_LIST_ENTRIES) {
      structural("scope_root.allowed_definitions exceeds 64 entries");
    }
    const sortedDefs = root.allowedDefinitions
      .map((def, i) =>
        host_validateDefinitionKey(def, `scope_root.allowed_definitions[${i}]`),
      )
      .sort(host_compareDefinitionKeys);
    for (let i = 1; i < sortedDefs.length; i += 1) {
      if (host_compareDefinitionKeys(sortedDefs[i - 1]!, sortedDefs[i]!) === 0) {
        structural("duplicate definition in scope_root.allowed_definitions");
      }
    }

    const rootEntries: Array<readonly [CborValue, CborValue]> = [
      [
        Cbor.text("allowed_definitions"),
        Cbor.array(sortedDefs.map(host_definitionKeyToCbor)),
      ],
    ];

    const rawCaps = root.allowedCapabilities ?? [];
    if (rawCaps.length > host_MAX_SCOPE_POLICY_LIST_ENTRIES) {
      structural("scope_root.allowed_capabilities exceeds 64 entries");
    }
    if (rawCaps.length > 0) {
      const sortedCaps = [...rawCaps];
      for (const cap of sortedCaps) {
        if (typeof cap !== "string") {
          structural("scope_root.allowed_capabilities entries must be strings");
        }
        host_validateIdentifier(cap, "capability-id");
      }
      sortedCaps.sort(host_compareStrings);
      for (let i = 1; i < sortedCaps.length; i += 1) {
        if (sortedCaps[i - 1] === sortedCaps[i]) {
          structural("duplicate capability in scope_root.allowed_capabilities");
        }
      }
      rootEntries.push([
        Cbor.text("allowed_capabilities"),
        Cbor.array(sortedCaps.map((c) => Cbor.text(c))),
      ]);
    }

    if (root.max !== undefined && root.max !== null) {
      if (
        typeof root.max !== "number" ||
        !Number.isInteger(root.max) ||
        root.max < 0 ||
        root.max > host_MAX_SCOPE_POLICY_MAX_CHILDREN
      ) {
        structural("scope_root.max must be an integer in 0..=65536");
      }
      rootEntries.push([Cbor.text("max"), Cbor.uint(root.max)]);
    }

    if (root.leading !== undefined && root.leading !== null) {
      const leading = root.leading;
      if (
        !Array.isArray(leading.entries) ||
        leading.entries.length === 0 ||
        leading.entries.length > host_MAX_SCOPE_POLICY_LIST_ENTRIES
      ) {
        structural("scope_root.leading.entries must have 1 to 64 entries");
      }
      if (
        typeof leading.max !== "number" ||
        !Number.isInteger(leading.max) ||
        leading.max < 1 ||
        leading.max > host_MAX_SCOPE_POLICY_MAX_CHILDREN
      ) {
        structural("scope_root.leading.max must be an integer in 1..=65536");
      }
      const seenEntryHex = new Set<string>();
      const encodedLeadingEntries: CborValue[] = [];
      for (let i = 0; i < leading.entries.length; i += 1) {
        const entry = leading.entries[i]!;
        const def = host_validateDefinitionKey(
          entry.definition,
          `scope_root.leading.entries[${i}].definition`,
        );
        const fieldEq = host_extractFieldEqualsEntries(
          entry.fieldEquals,
          `scope_root.leading.entries[${i}].field_equals`,
        );
        const fieldEqNames = new Set(fieldEq.map(([k]) => k));
        const rawEmptyTexts = entry.emptyTexts ?? [];
        if (rawEmptyTexts.length > host_MAX_SCOPE_POLICY_LIST_ENTRIES) {
          structural("scope_root.leading entry empty_texts exceeds 64 entries");
        }
        const sortedEmptyTexts = [...rawEmptyTexts];
        for (const field of sortedEmptyTexts) {
          if (typeof field !== "string") {
            structural("scope_root.leading.empty_texts entries must be strings");
          }
          host_validateScopeFieldName(field, "scope_root.leading.empty_texts");
          if (fieldEqNames.has(field)) {
            structural(
              "scope_root.leading entry field cannot appear in both field_equals and empty_texts",
            );
          }
        }
        sortedEmptyTexts.sort(host_compareStrings);
        for (let j = 1; j < sortedEmptyTexts.length; j += 1) {
          if (sortedEmptyTexts[j - 1] === sortedEmptyTexts[j]) {
            structural("duplicate field in scope_root.leading.empty_texts");
          }
        }

        const entryMap: Array<readonly [CborValue, CborValue]> = [
          [Cbor.text("definition"), host_definitionKeyToCbor(def)],
        ];
        if (fieldEq.length > 0) {
          entryMap.push([
            Cbor.text("field_equals"),
            Cbor.map(fieldEq.map(([k, v]) => [Cbor.text(k), v] as const)),
          ]);
        }
        if (sortedEmptyTexts.length > 0) {
          entryMap.push([
            Cbor.text("empty_texts"),
            Cbor.array(sortedEmptyTexts.map((f) => Cbor.text(f))),
          ]);
        }
        const entryCbor = Cbor.map(entryMap);
        const entryHex = toHex(encodeCborValue(entryCbor));
        if (seenEntryHex.has(entryHex)) {
          structural("duplicate entry in scope_root.leading.entries");
        }
        seenEntryHex.add(entryHex);
        encodedLeadingEntries.push(entryCbor);
      }
      rootEntries.push([
        Cbor.text("leading"),
        Cbor.map([
          [Cbor.text("entries"), Cbor.array(encodedLeadingEntries)],
          [Cbor.text("max"), Cbor.uint(leading.max)],
        ]),
      ]);
    }

    topEntries.push([Cbor.text("scope_root"), Cbor.map(rootEntries)]);
  }

  const rawProtected = input.protectedDefinitions ?? [];
  if (rawProtected.length > host_MAX_SCOPE_POLICY_LIST_ENTRIES) {
    structural("protected_definitions exceeds 64 entries");
  }
  if (rawProtected.length > 0) {
    const validatedRules = rawProtected.map((rule, i) => {
      const def = host_validateDefinitionKey(
        rule.definition,
        `protected_definitions[${i}].definition`,
      );
      if (!Array.isArray(rule.protectedActions)) {
        structural(`protected_definitions[${i}].protected_actions must be an array`);
      }
      const actions = [...rule.protectedActions];
      for (const act of actions) {
        if (typeof act !== "string" || !host_PROTECTED_ACTION_SET.has(act)) {
          structural(`unknown protected action: ${String(act)}`);
        }
      }
      actions.sort(host_compareStrings);
      for (let j = 1; j < actions.length; j += 1) {
        if (actions[j - 1] === actions[j]) {
          structural("duplicate action in protected_actions");
        }
      }
      const rawFields = rule.protectedFields ?? [];
      if (rawFields.length > host_MAX_SCOPE_POLICY_LIST_ENTRIES) {
        structural("protected_fields exceeds 64 entries");
      }
      const fields = [...rawFields];
      for (const f of fields) {
        if (typeof f !== "string") {
          structural("protected_fields entries must be strings");
        }
        host_validateScopeFieldName(f, "protected_fields");
      }
      fields.sort(host_compareStrings);
      for (let j = 1; j < fields.length; j += 1) {
        if (fields[j - 1] === fields[j]) {
          structural("duplicate field in protected_fields");
        }
      }
      if (actions.length === 0 && fields.length === 0) {
        structural("protected definition rule must declare at least one action or field");
      }
      return { def, actions, fields };
    });
    validatedRules.sort((a, b) => host_compareDefinitionKeys(a.def, b.def));
    for (let i = 1; i < validatedRules.length; i += 1) {
      if (host_compareDefinitionKeys(validatedRules[i - 1]!.def, validatedRules[i]!.def) === 0) {
        structural("duplicate definition in protected_definitions");
      }
    }
    topEntries.push([
      Cbor.text("protected_definitions"),
      Cbor.array(
        validatedRules.map((rule) => {
          const rMap: Array<readonly [CborValue, CborValue]> = [
            [Cbor.text("definition"), host_definitionKeyToCbor(rule.def)],
            [
              Cbor.text("protected_actions"),
              Cbor.array(rule.actions.map((a) => Cbor.text(a))),
            ],
          ];
          if (rule.fields.length > 0) {
            rMap.push([
              Cbor.text("protected_fields"),
              Cbor.array(rule.fields.map((f) => Cbor.text(f))),
            ]);
          }
          return Cbor.map(rMap);
        }),
      ),
    ]);
  }

  const rawOverrides = input.textPolicyOverrides ?? [];
  if (rawOverrides.length > host_MAX_SCOPE_POLICY_LIST_ENTRIES) {
    structural("text_policy_overrides exceeds 64 entries");
  }
  if (rawOverrides.length > 0) {
    const validatedOverrides = rawOverrides.map((ov, i) => {
      const def = host_validateDefinitionKey(
        ov.definition,
        `text_policy_overrides[${i}].definition`,
      );
      if (typeof ov.field !== "string") {
        structural(`text_policy_overrides[${i}].field must be a string`);
      }
      host_validateScopeFieldName(ov.field, `text_policy_overrides[${i}].field`);
      const hasMarks = ov.allowedMarks !== undefined && ov.allowedMarks !== null;
      const hasInlines = ov.allowedInlines !== undefined && ov.allowedInlines !== null;
      if (!hasMarks && !hasInlines) {
        structural("text policy override must specify allowed_marks or allowed_inlines");
      }
      let marks: string[] | null = null;
      if (hasMarks) {
        marks = [...ov.allowedMarks!];
        for (const m of marks) {
          if (typeof m !== "string" || !host_MARK_CATALOG_SET.has(m)) {
            structural(`invalid mark key in text_policy_overrides: ${String(m)}`);
          }
        }
        marks.sort(host_compareStrings);
        for (let j = 1; j < marks.length; j += 1) {
          if (marks[j - 1] === marks[j]) {
            structural("duplicate mark key in text_policy_overrides");
          }
        }
      }
      let inlines: InlineKind[] | null = null;
      if (hasInlines) {
        inlines = [...ov.allowedInlines!];
        for (const kind of inlines) {
          if (typeof kind !== "string" || !host_INLINE_KIND_SET.has(kind)) {
            structural(`invalid inline kind in text_policy_overrides: ${String(kind)}`);
          }
        }
        inlines.sort(host_compareStrings);
        for (let j = 1; j < inlines.length; j += 1) {
          if (inlines[j - 1] === inlines[j]) {
            structural("duplicate inline kind in text_policy_overrides");
          }
        }
      }
      return { def, field: ov.field, marks, inlines };
    });
    validatedOverrides.sort((a, b) => {
      const defCmp = host_compareDefinitionKeys(a.def, b.def);
      return defCmp !== 0 ? defCmp : host_compareStrings(a.field, b.field);
    });
    for (let i = 1; i < validatedOverrides.length; i += 1) {
      const prev = validatedOverrides[i - 1]!;
      const cur = validatedOverrides[i]!;
      if (
        host_compareDefinitionKeys(prev.def, cur.def) === 0 &&
        prev.field === cur.field
      ) {
        structural("duplicate target in text_policy_overrides");
      }
    }
    topEntries.push([
      Cbor.text("text_policy_overrides"),
      Cbor.array(
        validatedOverrides.map((ov) => {
          const oMap: Array<readonly [CborValue, CborValue]> = [
            [Cbor.text("definition"), host_definitionKeyToCbor(ov.def)],
            [Cbor.text("field"), Cbor.text(ov.field)],
          ];
          if (ov.marks !== null) {
            oMap.push([
              Cbor.text("allowed_marks"),
              Cbor.array(ov.marks.map((m) => Cbor.text(m))),
            ]);
          }
          if (ov.inlines !== null) {
            oMap.push([
              Cbor.text("allowed_inlines"),
              Cbor.array(ov.inlines.map((k) => Cbor.text(k))),
            ]);
          }
          return Cbor.map(oMap);
        }),
      ),
    ]);
  }

  if (topEntries.length === 0) {
    structural("scope-policy-v1 must declare at least one rule");
  }
  return Cbor.map(topEntries);
}

/** Encodes a `ScopePolicyV1Input` directly as canonical `scope-policy-v1` CBOR bytes. */
export function encodeScopePolicyV1(policy: ScopePolicyV1Input): Uint8Array {
  return encodeCborValue(scopePolicyV1ToCborValue(policy));
}

/** The host step command that sets the document scope policy at genesis (tag 19, ADR-0027). */
export function setScopePolicyStep(policy: ScopePolicyV1Input): HostStepCommand {
  return { kind: "setScopePolicy", policy };
}

function structural(message: string): never {
  throw createArcaError("Structural", message);
}

function hostHexToBytes(hex: string, length: number, what: string): Uint8Array {
  if (hex.length !== length * 2 || !/^[0-9a-fA-F]*$/.test(hex)) {
    throw createArcaError("InvalidIdLength", `${what} must be ${length} bytes of hex`);
  }
  const bytes = new Uint8Array(length);
  for (let index = 0; index < length; index += 1) {
    bytes[index] = Number.parseInt(hex.slice(index * 2, index * 2 + 2), 16);
  }
  return bytes;
}

function toHex(bytes: Uint8Array): string {
  let out = "";
  for (const byte of bytes) {
    out += byte.toString(16).padStart(2, "0");
  }
  return out;
}

function id16(hex: string, what: string): CborValue {
  return Cbor.bytes(hostHexToBytes(hex, 16, what));
}

function index(value: number, what: string): CborValue {
  return Cbor.uint(assertValidScalarIndex(value, what));
}

function fieldName(value: string, what: string): CborValue {
  const length = hostTextEncoder.encode(value).byteLength;
  if (length < 1 || length > MAX_FIELD_NAME_BYTES) {
    throw createArcaError("Structural", `${what} must be 1 to ${MAX_FIELD_NAME_BYTES} bytes`);
  }
  return Cbor.text(value);
}

function blockRefValue(ref: BlockRef): CborValue {
  switch (ref.kind) {
    case "start":
      return Cbor.array([Cbor.uint(0)]);
    case "end":
      return Cbor.array([Cbor.uint(1)]);
    case "component":
      return Cbor.array([Cbor.uint(2), id16(ref.componentIdHex, "block component id")]);
  }
}

function placementTargetValue(target: PlacementTarget): CborValue {
  switch (target.kind) {
    case "scopeRoot":
      return Cbor.array([Cbor.uint(0)]);
    case "slot":
      return Cbor.array([
        Cbor.uint(1),
        id16(target.parentIdHex, "slot parent id"),
        Cbor.text(target.slot),
      ]);
  }
}

function step(tag: number, payload: readonly CborValue[]): CborValue {
  return Cbor.array([Cbor.uint(tag), Cbor.array(payload)]);
}

function stepValue(command: HostStepCommand): CborValue {
  const tag = STEP_TAGS[command.kind];
  switch (command.kind) {
    case "insertText":
      return step(tag, [
        id16(command.textIdHex, "text id"),
        index(command.scalarIndex, "scalar index"),
        Cbor.text(command.text),
      ]);
    case "deleteText":
      return step(tag, [
        id16(command.textIdHex, "text id"),
        index(command.startScalar, "start scalar"),
        index(command.endScalar, "end scalar"),
      ]);
    case "setMark":
      return step(tag, [
        id16(command.textIdHex, "text id"),
        index(command.startScalar, "start scalar"),
        index(command.endScalar, "end scalar"),
        Cbor.text(command.key),
        command.value,
        Cbor.uint(BOUNDARY_MODE_CODES[command.boundaryMode]),
      ]);
    case "clearMark":
      return step(tag, [
        id16(command.textIdHex, "text id"),
        index(command.startScalar, "start scalar"),
        index(command.endScalar, "end scalar"),
        Cbor.text(command.key),
        Cbor.uint(BOUNDARY_MODE_CODES[command.boundaryMode]),
      ]);
    case "createComment":
      return step(tag, [
        id16(command.textIdHex, "text id"),
        index(command.startScalar, "start scalar"),
        index(command.endScalar, "end scalar"),
        Cbor.text(command.body),
        typeof command.createdBy === "string"
          ? Cbor.text(command.createdBy)
          : Cbor.bytes(command.createdBy),
        command.quotedContext === null ? Cbor.null() : Cbor.text(command.quotedContext),
      ]);
    case "appendComment":
      return step(tag, [
        id16(command.commentIdHex, "comment id"),
        Cbor.text(command.body),
        typeof command.author === "string"
          ? Cbor.text(command.author)
          : Cbor.bytes(command.author),
      ]);
    case "setCommentStatus": {
      // The status is a closed set; a value outside it is refused, never encoded as resolved.
      if (command.status !== "open" && command.status !== "resolved") {
        structural("comment status must be open or resolved");
      }
      return step(tag, [
        id16(command.commentIdHex, "comment id"),
        Cbor.uint(command.status === "open" ? 0 : 1),
      ]);
    }
    case "createComponent":
      return step(tag, [
        Cbor.array([
          Cbor.text(command.definition.typeId),
          Cbor.uint(command.definition.schemaVersion),
          Cbor.bytes(hostHexToBytes(command.definition.definitionHashHex, 32, "definition hash")),
        ]),
        Cbor.map(
          command.initialFields.map(([name, value]) => [fieldName(name, "field name"), value] as const),
        ),
        Cbor.map(
          command.references.map(
            ([name, reference]) =>
              [
                fieldName(name, "reference name"),
                Cbor.array([
                  id16(reference.targetScopeIdHex, "target scope id"),
                  id16(reference.targetComponentIdHex, "target component id"),
                ]),
              ] as const,
          ),
        ),
      ]);
    case "setField":
      return step(tag, [
        id16(command.componentIdHex, "component id"),
        fieldName(command.field, "field"),
        command.key === null ? Cbor.null() : Cbor.text(command.key),
        command.value.kind === "set"
          ? Cbor.array([Cbor.uint(1), command.value.value])
          : Cbor.array([Cbor.uint(0)]),
      ]);
    case "appendRegistryDefinitions":
      return step(tag, [Cbor.array(command.definitions)]);
    case "attachComponent":
    case "moveComponent":
    case "restoreComponent":
      return step(tag, [
        id16(command.componentIdHex, "component id"),
        placementTargetValue(command.target),
        blockRefValue(command.before),
        blockRefValue(command.after),
      ]);
    case "detachComponent":
    case "tombstoneComponent":
      return step(tag, [id16(command.componentIdHex, "component id")]);
    case "createRootText":
      return step(tag, []);
    case "insertInline":
      return step(tag, [
        id16(command.textIdHex, "text id"),
        index(command.scalarIndex, "scalar index"),
        Cbor.text(command.inlineKind),
        command.value,
      ]);
    case "setScopePolicy":
      return step(tag, [scopePolicyV1ToCborValue(command.policy)]);
  }
}

/** Encodes one step command as canonical CBOR (a `host-step-command`). */
export function encodeHostStep(command: HostStepCommand): Uint8Array {
  return encodeCborValue(stepValue(command));
}

/** Encodes a non-empty list of step commands as one atomic batch (a `host-transaction`). */
export function encodeHostTransaction(commands: readonly HostStepCommand[]): Uint8Array {
  if (commands.length === 0) {
    structural("a host transaction holds at least one command");
  }
  return encodeCborValue(
    Cbor.array([
      Cbor.uint(HOST_COMMAND_TRANSACTION_TAG),
      Cbor.array(commands.map((command) => stepValue(command))),
    ]),
  );
}

/** Builds a `FrontierEquals` precondition (tag `0`). Normalizes and sorts unique 32-byte heads. */
export function preconditionFrontierEquals(headsHex: readonly string[]): HostPrecondition {
  const normalized = headsHex.map((h) => toHex(hostHexToBytes(h, 32, "frontier head change id")));
  normalized.sort(host_compareStrings);
  for (let i = 1; i < normalized.length; i += 1) {
    if (normalized[i - 1] === normalized[i]) {
      structural("frontier precondition heads must be unique");
    }
  }
  return Object.freeze({
    kind: "frontierEquals",
    headsHex: Object.freeze(normalized),
  });
}

/** Builds a `StateHashEquals` precondition (tag `1`). */
export function preconditionStateHashEquals(stateHashHex: string): HostPrecondition {
  const norm = toHex(hostHexToBytes(stateHashHex, 32, "precondition state hash"));
  return Object.freeze({ kind: "stateHashEquals", stateHashHex: norm });
}

/** Builds a `TextEquals` precondition (tag `2`). */
export function preconditionTextEquals(
  textIdHex: string,
  expectedText: string,
): HostPrecondition {
  const norm = toHex(hostHexToBytes(textIdHex, 16, "precondition text id"));
  return Object.freeze({ kind: "textEquals", textIdHex: norm, expectedText });
}

/** Builds a `TextHashEquals` precondition (tag `3`, SHA-256 of canonical `text-view`). */
export function preconditionTextHashEquals(
  textIdHex: string,
  expectedSha256Hex: string,
): HostPrecondition {
  const normId = toHex(hostHexToBytes(textIdHex, 16, "precondition text id"));
  const normHash = toHex(hostHexToBytes(expectedSha256Hex, 32, "precondition text sha256"));
  return Object.freeze({
    kind: "textHashEquals",
    textIdHex: normId,
    expectedSha256Hex: normHash,
  });
}

/** Builds a `ComponentLifecycle` precondition (tag `4`). */
export function preconditionComponentLifecycle(
  componentIdHex: string,
  expected: ComponentLifecycleExpected,
): HostPrecondition {
  const normId = toHex(hostHexToBytes(componentIdHex, 16, "precondition component id"));
  if (expected !== "attached" && expected !== "detached" && expected !== "tombstoned") {
    structural("precondition component lifecycle must be attached, detached, or tombstoned");
  }
  return Object.freeze({ kind: "componentLifecycle", componentIdHex: normId, expected });
}

/** Builds a `FieldValueEquals` precondition (tag `5`). */
export function preconditionFieldValueEquals(
  componentIdHex: string,
  field: string,
  key: string | null,
  expected: FieldValueSpec,
): HostPrecondition {
  const normId = toHex(hostHexToBytes(componentIdHex, 16, "precondition component id"));
  fieldName(field, "precondition field");
  return Object.freeze({
    kind: "fieldValueEquals",
    componentIdHex: normId,
    field,
    key,
    expected,
  });
}

/** Builds a `SlotChildrenEquals` precondition (tag `6`). */
export function preconditionSlotChildrenEquals(
  target: PlacementTarget,
  expectedChildrenHex: readonly string[],
): HostPrecondition {
  const normalizedTarget: PlacementTarget =
    target.kind === "scopeRoot"
      ? Object.freeze({ kind: "scopeRoot" })
      : Object.freeze({
          kind: "slot",
          parentIdHex: toHex(hostHexToBytes(target.parentIdHex, 16, "slot parent id")),
          slot: target.slot,
        });
  const normalizedChildren = expectedChildrenHex.map((id) =>
    toHex(hostHexToBytes(id, 16, "precondition slot child id")),
  );
  return Object.freeze({
    kind: "slotChildrenEquals",
    target: normalizedTarget,
    expectedChildrenHex: Object.freeze(normalizedChildren),
  });
}

/**
 * Builds a `SubtreeHashEquals` precondition (tag `7`, SHA-256 of canonical `subtree-view`).
 * Defaults to `includeTexts = true`, `includeComments = true`, `maxDepth = null`.
 */
export function preconditionSubtreeHashEquals(
  componentIdHex: string,
  expectedSubtreeSha256Hex: string,
  options?: {
    readonly includeTexts?: boolean;
    readonly includeComments?: boolean;
    readonly maxDepth?: number | null;
  },
): HostPrecondition {
  const normId = toHex(hostHexToBytes(componentIdHex, 16, "precondition component id"));
  const normHash = toHex(
    hostHexToBytes(expectedSubtreeSha256Hex, 32, "precondition subtree sha256"),
  );
  const maxDepth = options?.maxDepth ?? null;
  if (maxDepth !== null && (!Number.isSafeInteger(maxDepth) || maxDepth < 0)) {
    structural("precondition subtree maxDepth must be a non-negative safe integer or null");
  }
  return Object.freeze({
    kind: "subtreeHashEquals",
    componentIdHex: normId,
    includeTexts: options?.includeTexts ?? true,
    includeComments: options?.includeComments ?? true,
    maxDepth,
    expectedSubtreeSha256Hex: normHash,
  });
}

/** Computes plain SHA-256 hex digest of a canonical `text-view` CBOR payload (`TextHashEquals`). */
export function computeTextViewHashHex(textViewBytes: Uint8Array): string {
  return sha256Hex(textViewBytes);
}

/** Computes plain SHA-256 hex digest of a canonical `subtree-view` CBOR payload (`SubtreeHashEquals`). */
export function computeSubtreeViewHashHex(subtreeViewBytes: Uint8Array): string {
  return sha256Hex(subtreeViewBytes);
}

/** Encodes one `host-precondition` (tags `0..=7`) as a canonical `CborValue`. */
export function encodeHostPreconditionValue(precondition: HostPrecondition): CborValue {
  switch (precondition.kind) {
    case "frontierEquals": {
      const encoded: CborValue[] = [];
      let prevHex: string | null = null;
      for (const head of precondition.headsHex) {
        const bytes = hostHexToBytes(head, 32, "precondition frontier change id");
        const norm = toHex(bytes);
        if (prevHex !== null && norm <= prevHex) {
          structural("frontier precondition heads must be strictly ascending");
        }
        prevHex = norm;
        encoded.push(Cbor.bytes(bytes));
      }
      return Cbor.array([Cbor.uint(0), Cbor.array(encoded)]);
    }
    case "stateHashEquals":
      return Cbor.array([
        Cbor.uint(1),
        Cbor.bytes(hostHexToBytes(precondition.stateHashHex, 32, "precondition state hash")),
      ]);
    case "textEquals":
      return Cbor.array([
        Cbor.uint(2),
        id16(precondition.textIdHex, "precondition text id"),
        Cbor.text(precondition.expectedText),
      ]);
    case "textHashEquals":
      return Cbor.array([
        Cbor.uint(3),
        id16(precondition.textIdHex, "precondition text id"),
        Cbor.bytes(hostHexToBytes(precondition.expectedSha256Hex, 32, "precondition text sha256")),
      ]);
    case "componentLifecycle": {
      const code =
        precondition.expected === "attached"
          ? 0
          : precondition.expected === "detached"
            ? 1
            : precondition.expected === "tombstoned"
              ? 2
              : -1;
      if (code < 0) {
        structural("precondition component lifecycle must be attached, detached, or tombstoned");
      }
      return Cbor.array([
        Cbor.uint(4),
        id16(precondition.componentIdHex, "precondition component id"),
        Cbor.uint(code),
      ]);
    }
    case "fieldValueEquals":
      return Cbor.array([
        Cbor.uint(5),
        id16(precondition.componentIdHex, "precondition component id"),
        fieldName(precondition.field, "precondition field"),
        precondition.key === null ? Cbor.null() : Cbor.text(precondition.key),
        precondition.expected.kind === "set"
          ? Cbor.array([Cbor.uint(1), precondition.expected.value])
          : Cbor.array([Cbor.uint(0)]),
      ]);
    case "slotChildrenEquals":
      return Cbor.array([
        Cbor.uint(6),
        placementTargetValue(precondition.target),
        Cbor.array(
          precondition.expectedChildrenHex.map((childId) =>
            id16(childId, "precondition slot child id"),
          ),
        ),
      ]);
    case "subtreeHashEquals": {
      if (
        precondition.maxDepth !== null &&
        (!Number.isSafeInteger(precondition.maxDepth) || precondition.maxDepth < 0)
      ) {
        structural("precondition subtree maxDepth must be a non-negative safe integer or null");
      }
      return Cbor.array([
        Cbor.uint(7),
        id16(precondition.componentIdHex, "precondition component id"),
        Cbor.bool(precondition.includeTexts),
        Cbor.bool(precondition.includeComments),
        precondition.maxDepth === null ? Cbor.null() : Cbor.uint(precondition.maxDepth),
        Cbor.bytes(
          hostHexToBytes(
            precondition.expectedSubtreeSha256Hex,
            32,
            "precondition subtree sha256",
          ),
        ),
      ]);
    }
  }
}

/** Encodes one `host-precondition` as canonical CBOR bytes. */
export function encodeHostPrecondition(precondition: HostPrecondition): Uint8Array {
  return encodeCborValue(encodeHostPreconditionValue(precondition));
}

/** Decodes one `host-precondition` (tags `0..=7`) from a canonical `CborValue`. */
export function decodeHostPreconditionValue(value: CborValue): HostPrecondition {
  const items = expectArray(value, null, "host-precondition");
  if (items.length < 2) {
    structural("host-precondition must have at least 2 elements");
  }
  const tag = expectUint(items[0]!, "host-precondition tag");
  if (tag === 0 && items.length === 2) {
    const rawHeads = expectArray(items[1]!, null, "frontier precondition heads");
    const headsHex: string[] = [];
    let prev: string | null = null;
    for (const raw of rawHeads) {
      const hex = expectId(raw, 32, "precondition frontier change id");
      if (prev !== null && hex <= prev) {
        structural("frontier precondition heads must be strictly ascending");
      }
      prev = hex;
      headsHex.push(hex);
    }
    return Object.freeze({ kind: "frontierEquals", headsHex: Object.freeze(headsHex) });
  }
  if (tag === 1 && items.length === 2) {
    return Object.freeze({
      kind: "stateHashEquals",
      stateHashHex: expectId(items[1]!, 32, "precondition state hash"),
    });
  }
  if (tag === 2 && items.length === 3) {
    return Object.freeze({
      kind: "textEquals",
      textIdHex: expectId(items[1]!, 16, "precondition text id"),
      expectedText: expectText(items[2]!, "precondition text expected"),
    });
  }
  if (tag === 3 && items.length === 3) {
    return Object.freeze({
      kind: "textHashEquals",
      textIdHex: expectId(items[1]!, 16, "precondition text id"),
      expectedSha256Hex: expectId(items[2]!, 32, "precondition text sha256"),
    });
  }
  if (tag === 4 && items.length === 3) {
    const componentIdHex = expectId(items[1]!, 16, "precondition lifecycle component");
    const code = expectUint(items[2]!, "precondition lifecycle kind");
    const expected: ComponentLifecycleExpected =
      code === 0
        ? "attached"
        : code === 1
          ? "detached"
          : code === 2
            ? "tombstoned"
            : structural("precondition component-lifecycle must be 0, 1, or 2");
    return Object.freeze({ kind: "componentLifecycle", componentIdHex, expected });
  }
  if (tag === 5 && items.length === 5) {
    const componentIdHex = expectId(items[1]!, 16, "precondition field component");
    const field = checkedFieldName(items[2]!, "precondition field");
    const keyVal = items[3]!;
    const key = keyVal.kind === "null" ? null : expectText(keyVal, "precondition field key");
    const markValue = expectArray(items[4]!, null, "precondition field expected");
    let expected: FieldValueSpec;
    if (markValue.length === 1 && expectUint(markValue[0]!, "field value tag") === 0) {
      expected = Object.freeze({ kind: "clear" });
    } else if (markValue.length === 2 && expectUint(markValue[0]!, "field value tag") === 1) {
      expected = Object.freeze({ kind: "set", value: markValue[1]! });
    } else {
      return structural("precondition field value must be [0] or [1, value]");
    }
    return Object.freeze({
      kind: "fieldValueEquals",
      componentIdHex,
      field,
      key,
      expected,
    });
  }
  if (tag === 6 && items.length === 3) {
    const target = placementTargetOf(items[1]!);
    const rawChildren = expectArray(items[2]!, null, "precondition slot children");
    const expectedChildrenHex = rawChildren.map((item) =>
      expectId(item, 16, "precondition slot child"),
    );
    return Object.freeze({
      kind: "slotChildrenEquals",
      target,
      expectedChildrenHex: Object.freeze(expectedChildrenHex),
    });
  }
  if (tag === 7 && items.length === 6) {
    const componentIdHex = expectId(items[1]!, 16, "precondition subtree component");
    const incTexts = items[2]!;
    const incComments = items[3]!;
    if (incTexts.kind !== "bool") {
      structural("subtree precondition include-texts must be a bool");
    }
    if (incComments.kind !== "bool") {
      structural("subtree precondition include-comments must be a bool");
    }
    const maxDepthVal = items[4]!;
    const maxDepth =
      maxDepthVal.kind === "null"
        ? null
        : expectUint(maxDepthVal, "precondition subtree max-depth");
    const expectedSubtreeSha256Hex = expectId(items[5]!, 32, "precondition subtree sha256");
    return Object.freeze({
      kind: "subtreeHashEquals",
      componentIdHex,
      includeTexts: incTexts.value,
      includeComments: incComments.value,
      maxDepth,
      expectedSubtreeSha256Hex,
    });
  }
  return structural("a host precondition is one of the eight tagged forms (0..=7)");
}

/** Decodes one canonical `host-precondition` CBOR byte slice. */
export function decodeHostPrecondition(bytes: Uint8Array): HostPrecondition {
  return decodeHostPreconditionValue(decodeCborRoot(bytes));
}

/**
 * Encodes a conditional atomic host transaction (`host-command` tag `20`, `ADR-0029` Item 4):
 * `[20, [preconditions, commands]]`.
 */
export function encodeHostConditionalTransaction(
  preconditions: readonly HostPrecondition[],
  commands: readonly HostStepCommand[],
): Uint8Array {
  if (preconditions.length === 0 || preconditions.length > MAX_HOST_PRECONDITIONS) {
    structural(
      `a conditional host transaction holds 1..=${MAX_HOST_PRECONDITIONS} preconditions`,
    );
  }
  if (commands.length === 0) {
    structural("a conditional host transaction holds at least one command");
  }
  return encodeCborValue(
    Cbor.array([
      Cbor.uint(HOST_COMMAND_CONDITIONAL_TRANSACTION_TAG),
      Cbor.array([
        Cbor.array(preconditions.map((precond) => encodeHostPreconditionValue(precond))),
        Cbor.array(commands.map((command) => stepValue(command))),
      ]),
    ]),
  );
}

/**
 * Convenience builder encoding `host-command` tag `20` (`host-conditional-transaction`,
 * `ADR-0029` Item 4) as canonical CBOR bytes ready for `transactHostCommand` / `executeHostCommandBytes`.
 */
export function conditionalTransactionStep(
  preconditions: readonly HostPrecondition[],
  steps: readonly HostStepCommand[],
): Uint8Array {
  return encodeHostConditionalTransaction(preconditions, steps);
}

/**
 * Extracts advisory `arcanine.atomic-group.v1` chunk metadata from canonical `ChangeBody@2`
 * bytes (`ChangeMetadata` key `255`), returning `null` if absent or for unrelated extensions.
 */
export function extractAtomicGroupExtension(
  changeBytes: Uint8Array,
): ArcaAtomicGroupExtension | null {
  let root: CborValue;
  try {
    root = decodeCborRoot(changeBytes);
  } catch {
    return null;
  }
  if (root.kind !== "array" || root.value.length !== 9) {
    return null;
  }
  const actorVal = root.value[3];
  const metadataVal = root.value[7];
  if (
    !actorVal ||
    actorVal.kind !== "bytes" ||
    actorVal.value.byteLength !== 16 ||
    !metadataVal ||
    metadataVal.kind !== "map"
  ) {
    return null;
  }
  const extEntry = metadataVal.value.find(
    ([k]) => k.kind === "uint" && k.value === 255n,
  );
  if (!extEntry) {
    return null;
  }
  const extVal = extEntry[1];
  if (extVal.kind !== "map") {
    return null;
  }
  let kind: string | null = null;
  let groupIdBytes: Uint8Array | null = null;
  let index: number | null = null;
  let count: number | null = null;
  for (const [k, v] of extVal.value) {
    if (k.kind !== "text") {
      continue;
    }
    if (k.value === "kind" && v.kind === "text") {
      kind = v.value;
    } else if (k.value === "group_id" && v.kind === "bytes") {
      groupIdBytes = v.value;
    } else if (
      k.value === "index" &&
      v.kind === "uint" &&
      v.value <= BigInt(Number.MAX_SAFE_INTEGER)
    ) {
      index = Number(v.value);
    } else if (
      k.value === "count" &&
      v.kind === "uint" &&
      v.value <= BigInt(Number.MAX_SAFE_INTEGER)
    ) {
      count = Number(v.value);
    }
  }
  if (kind !== ATOMIC_GROUP_EXTENSION_KIND) {
    return null;
  }
  if (
    groupIdBytes === null ||
    groupIdBytes.byteLength !== 16 ||
    count === null ||
    count < 2 ||
    index === null ||
    index < 0 ||
    index >= count
  ) {
    return null;
  }
  return Object.freeze({
    groupIdHex: toHex(groupIdBytes),
    index,
    count,
    actorIdHex: toHex(actorVal.value),
  });
}

// ---------------------------------------------------------------------------------------------
// The closed decoder: the reference grammar of `host-command`, used to read goldens and to check
// what a connector builds. It accepts one definite canonical CBOR item and nothing else.

function expectArray(value: CborValue, length: number | null, what: string): readonly CborValue[] {
  if (value.kind !== "array" || (length !== null && value.value.length !== length)) {
    structural(`${what} must be an array${length === null ? "" : ` of ${length} elements`}`);
  }
  return value.value;
}

function expectText(value: CborValue, what: string): string {
  if (value.kind !== "text") {
    structural(`${what} must be text`);
  }
  return value.value;
}

function expectUint(value: CborValue, what: string): number {
  if (value.kind !== "uint" || value.value > BigInt(Number.MAX_SAFE_INTEGER)) {
    structural(`${what} must be an unsigned integer`);
  }
  return Number(value.value);
}

function expectId(value: CborValue, length: number, what: string): string {
  if (value.kind !== "bytes" || value.value.byteLength !== length) {
    structural(`${what} must be a ${length}-byte string`);
  }
  return toHex(value.value);
}

function boundaryModeOf(value: CborValue): MarkBoundaryMode {
  const code = expectUint(value, "boundary mode");
  switch (code) {
    case 0:
      return "Fixed";
    case 1:
      return "Expanding";
    case 2:
      return "Explicit";
    default:
      return structural("boundary mode must be 0, 1, or 2");
  }
}

function blockRefOf(value: CborValue, what: string): BlockRef {
  const items = expectArray(value, null, what);
  const tag = items.length > 0 ? expectUint(items[0]!, `${what} tag`) : -1;
  if (tag === 0 && items.length === 1) {
    return { kind: "start" };
  }
  if (tag === 1 && items.length === 1) {
    return { kind: "end" };
  }
  if (tag === 2 && items.length === 2) {
    return { kind: "component", componentIdHex: expectId(items[1]!, 16, `${what} component id`) };
  }
  return structural(`${what} must be [0], [1], or [2, component-id]`);
}

function placementTargetOf(value: CborValue): PlacementTarget {
  const items = expectArray(value, null, "placement target");
  const tag = items.length > 0 ? expectUint(items[0]!, "placement target tag") : -1;
  if (tag === 0 && items.length === 1) {
    return { kind: "scopeRoot" };
  }
  if (tag === 1 && items.length === 3) {
    return {
      kind: "slot",
      parentIdHex: expectId(items[1]!, 16, "slot parent id"),
      slot: expectText(items[2]!, "slot"),
    };
  }
  return structural("placement target must be [0] or [1, parent, slot]");
}

function checkedFieldName(value: CborValue, what: string): string {
  const text = expectText(value, what);
  const length = hostTextEncoder.encode(text).byteLength;
  if (length < 1 || length > MAX_FIELD_NAME_BYTES) {
    structural(`${what} must be 1 to ${MAX_FIELD_NAME_BYTES} bytes`);
  }
  return text;
}

/** The closed schema of each inline kind: the text keys, their byte bounds, and whether required. */
interface InlineFieldSpec {
  readonly name: string;
  readonly minBytes: number;
  readonly maxBytes: number;
  readonly required: boolean;
  readonly asciiToken?: boolean;
}

const INLINE_FIELDS: Readonly<Record<InlineKind, readonly InlineFieldSpec[]>> = Object.freeze({
  "core.mention": [
    { name: "ref", minBytes: 1, maxBytes: 512, required: true },
    { name: "label", minBytes: 0, maxBytes: 512, required: false },
  ],
  "core.date": [{ name: "value", minBytes: 1, maxBytes: 64, required: true }],
  "core.inline-equation": [{ name: "tex", minBytes: 0, maxBytes: 16384, required: true }],
  "core.footnote-reference": [
    { name: "identifier", minBytes: 1, maxBytes: 64, required: true, asciiToken: true },
  ],
});

/** The kind of an identifier of the closed set; any other identifier is `InvalidRange`. */
function inlineKindOf(identifier: string): InlineKind {
  const kind = (INLINE_KINDS as readonly string[]).find((candidate) => candidate === identifier);
  if (kind === undefined) {
    throw createArcaError("InvalidRange", `${identifier} is not an inline kind`);
  }
  return kind as InlineKind;
}

/**
 * Rule I5 of ADR-0024 decision 1: a value is a map of exactly the text keys of the schema of its
 * kind, each within its byte bounds and none repeated, every required key present. The footnote
 * identifier is `ascii_token` (ADR-0023 decision 4): printable ASCII from 0x21 to 0x7E. A failure is
 * `InvalidRange`, the one class of the text catalogs. The runtime applies the same rule; this check
 * lets the closed decoder of the connector refuse what the runtime refuses.
 */
function validateInlineValue(kind: InlineKind, value: CborValue): void {
  const invalid = (reason: string) => createArcaError("InvalidRange", `${kind}: ${reason}`);
  if (value.kind !== "map") {
    throw invalid("an inline value must be a map");
  }
  const fields = INLINE_FIELDS[kind];
  const seen = new Set<string>();
  for (const [key, entry] of value.value) {
    if (key.kind !== "text" || entry.kind !== "text") {
      throw invalid("an inline value takes text keys and text values");
    }
    const spec = fields.find((field) => field.name === key.value);
    if (spec === undefined || seen.has(key.value)) {
      throw invalid(`key ${key.value} is outside the schema or repeated`);
    }
    const bytes = hostTextEncoder.encode(entry.value);
    if (bytes.byteLength < spec.minBytes || bytes.byteLength > spec.maxBytes) {
      throw invalid(`${key.value} must be ${spec.minBytes} to ${spec.maxBytes} bytes`);
    }
    if (spec.asciiToken === true && bytes.some((byte) => byte < 0x21 || byte > 0x7e)) {
      throw invalid("an identifier is ascii_token: printable ASCII without whitespace");
    }
    seen.add(key.value);
  }
  for (const field of fields) {
    if (field.required && !seen.has(field.name)) {
      throw invalid(`${field.name} is required`);
    }
  }
}

/** The value of a mention: `ref`, and `label` when given. */
export function mentionValue(ref: string, label?: string): CborValue {
  return Cbor.map([
    [Cbor.text("ref"), Cbor.text(ref)],
    ...(label === undefined ? [] : [[Cbor.text("label"), Cbor.text(label)] as const]),
  ]);
}

/** The value of a date: a canonical date or authored text. */
export function dateValue(value: string): CborValue {
  return Cbor.map([[Cbor.text("value"), Cbor.text(value)]]);
}

/** The value of an inline equation: TeX source. */
export function inlineEquationValue(tex: string): CborValue {
  return Cbor.map([[Cbor.text("tex"), Cbor.text(tex)]]);
}

/** The value of a footnote reference: the identifier of its footnote definition. */
export function footnoteReferenceValue(identifier: string): CborValue {
  return Cbor.map([[Cbor.text("identifier"), Cbor.text(identifier)]]);
}

/** The host step command that inserts one inline atom of `inlineKind` at a visible gap. */
export function insertInlineStep(
  textIdHex: string,
  scalarIndex: number,
  inlineKind: InlineKind,
  value: CborValue,
): HostStepCommand {
  return {
    kind: "insertInline",
    textIdHex,
    scalarIndex: assertValidScalarIndex(scalarIndex, "scalarIndex"),
    inlineKind,
    value,
  };
}

/** The host step command that appends one reply to a comment thread (tag 17). */
export function appendCommentStep(
  commentIdHex: string,
  body: string,
  author: string | Uint8Array,
): HostStepCommand {
  return { kind: "appendComment", commentIdHex, body, author };
}

/** The host step command that writes the status of a comment thread (tag 18). */
export function setCommentStatusStep(commentIdHex: string, status: CommentStatus): HostStepCommand {
  return { kind: "setCommentStatus", commentIdHex, status };
}

function stepOf(value: CborValue): HostStepCommand {
  const items = expectArray(value, 2, "host step command");
  const tag = expectUint(items[0]!, "host command tag");
  if (tag === HOST_COMMAND_TRANSACTION_TAG) {
    return structural("a host transaction is not a step command");
  }
  if (tag === HOST_COMMAND_CONDITIONAL_TRANSACTION_TAG) {
    return structural("a conditional host transaction is not a step command");
  }
  const kind = (Object.keys(STEP_TAGS) as Array<HostStepCommand["kind"]>).find(
    (candidate) => STEP_TAGS[candidate] === tag,
  );
  if (kind === undefined) {
    return structural(`unknown host command tag ${tag}`);
  }
  const arity = (length: number): readonly CborValue[] =>
    expectArray(items[1]!, length, `${kind} payload`);
  switch (kind) {
    case "insertText": {
      const p = arity(3);
      return {
        kind,
        textIdHex: expectId(p[0]!, 16, "text id"),
        scalarIndex: expectUint(p[1]!, "scalar index"),
        text: expectText(p[2]!, "text"),
      };
    }
    case "deleteText": {
      const p = arity(3);
      return {
        kind,
        textIdHex: expectId(p[0]!, 16, "text id"),
        startScalar: expectUint(p[1]!, "start scalar"),
        endScalar: expectUint(p[2]!, "end scalar"),
      };
    }
    case "setMark": {
      const p = arity(6);
      return {
        kind,
        textIdHex: expectId(p[0]!, 16, "text id"),
        startScalar: expectUint(p[1]!, "start scalar"),
        endScalar: expectUint(p[2]!, "end scalar"),
        key: expectText(p[3]!, "key"),
        value: p[4]!,
        boundaryMode: boundaryModeOf(p[5]!),
      };
    }
    case "clearMark": {
      const p = arity(5);
      return {
        kind,
        textIdHex: expectId(p[0]!, 16, "text id"),
        startScalar: expectUint(p[1]!, "start scalar"),
        endScalar: expectUint(p[2]!, "end scalar"),
        key: expectText(p[3]!, "key"),
        boundaryMode: boundaryModeOf(p[4]!),
      };
    }
    case "createComment": {
      const p = arity(6);
      const createdBy = p[4]!;
      if (createdBy.kind !== "text" && createdBy.kind !== "bytes") {
        structural("created-by must be text or bytes");
      }
      const quoted = p[5]!;
      return {
        kind,
        textIdHex: expectId(p[0]!, 16, "text id"),
        startScalar: expectUint(p[1]!, "start scalar"),
        endScalar: expectUint(p[2]!, "end scalar"),
        body: expectText(p[3]!, "body"),
        createdBy: createdBy.value,
        quotedContext: quoted.kind === "null" ? null : expectText(quoted, "quoted context"),
      };
    }
    case "appendComment": {
      const p = arity(3);
      const author = p[2]!;
      if (author.kind !== "text" && author.kind !== "bytes") {
        structural("author must be text or bytes");
      }
      return {
        kind,
        commentIdHex: expectId(p[0]!, 16, "comment id"),
        body: expectText(p[1]!, "body"),
        author: author.value,
      };
    }
    case "setCommentStatus": {
      const p = arity(2);
      const code = expectUint(p[1]!, "comment status");
      if (code !== 0 && code !== 1) {
        structural("comment status must be 0 or 1");
      }
      return {
        kind,
        commentIdHex: expectId(p[0]!, 16, "comment id"),
        status: code === 0 ? "open" : "resolved",
      };
    }
    case "createComponent": {
      const p = arity(3);
      const definition = expectArray(p[0]!, 3, "definition key");
      const fields = p[1]!;
      const references = p[2]!;
      if (fields.kind !== "map" || references.kind !== "map") {
        structural("initial fields and references must be maps");
      }
      const hash = definition[2]!;
      return {
        kind,
        definition: {
          typeId: expectText(definition[0]!, "type id"),
          schemaVersion: expectUint(definition[1]!, "schema version"),
          definitionHashHex: expectId(hash, 32, "definition hash"),
        },
        initialFields: fields.value.map(
          ([name, field]) => [checkedFieldName(name, "field name"), field] as const,
        ),
        references: references.value.map(([name, reference]) => {
          const pair = expectArray(reference, 2, "component reference");
          return [
            checkedFieldName(name, "reference name"),
            {
              targetScopeIdHex: expectId(pair[0]!, 16, "target scope id"),
              targetComponentIdHex: expectId(pair[1]!, 16, "target component id"),
            },
          ] as const;
        }),
      };
    }
    case "setField": {
      const p = arity(4);
      const keyValue = p[2]!;
      const markValue = expectArray(p[3]!, null, "field value");
      let value: FieldValueSpec;
      if (markValue.length === 1 && expectUint(markValue[0]!, "field value tag") === 0) {
        value = { kind: "clear" };
      } else if (markValue.length === 2 && expectUint(markValue[0]!, "field value tag") === 1) {
        value = { kind: "set", value: markValue[1]! };
      } else {
        return structural("field value must be [0] or [1, value]");
      }
      return {
        kind,
        componentIdHex: expectId(p[0]!, 16, "component id"),
        field: checkedFieldName(p[1]!, "field"),
        key: keyValue.kind === "null" ? null : expectText(keyValue, "key"),
        value,
      };
    }
    case "appendRegistryDefinitions": {
      const p = arity(1);
      const definitions = expectArray(p[0]!, null, "definitions");
      if (definitions.length === 0) {
        structural("a registry append holds at least one definition");
      }
      return { kind, definitions };
    }
    case "attachComponent":
    case "moveComponent":
    case "restoreComponent": {
      const p = arity(4);
      const before = blockRefOf(p[2]!, "before");
      const after = blockRefOf(p[3]!, "after");
      if (JSON.stringify(before) === JSON.stringify(after)) {
        throw createArcaError("InvalidRange", "a placement names different blocks on its two sides");
      }
      return {
        kind,
        componentIdHex: expectId(p[0]!, 16, "component id"),
        target: placementTargetOf(p[1]!),
        before,
        after,
      };
    }
    case "detachComponent":
    case "tombstoneComponent": {
      const p = arity(1);
      return { kind, componentIdHex: expectId(p[0]!, 16, "component id") };
    }
    case "createRootText": {
      arity(0);
      return { kind };
    }
    case "insertInline": {
      const p = arity(4);
      const inlineKind = inlineKindOf(expectText(p[2]!, "inline kind"));
      const value = p[3]!;
      validateInlineValue(inlineKind, value);
      return {
        kind,
        textIdHex: expectId(p[0]!, 16, "text id"),
        scalarIndex: expectUint(p[1]!, "scalar index"),
        inlineKind,
        value,
      };
    }
    case "setScopePolicy": {
      const p = arity(1);
      return {
        kind,
        policy: decodeScopePolicyV1Value(p[0]!),
      };
    }
  }
}

function host_expectTextMap(value: CborValue, what: string): Map<string, CborValue> {
  if (value.kind !== "map") {
    structural(`${what} must be a map`);
  }
  const map = new Map<string, CborValue>();
  for (const [k, v] of value.value) {
    const ks = expectText(k, `${what} key`);
    if (map.has(ks)) {
      structural(`${what} repeats key ${ks}`);
    }
    map.set(ks, v);
  }
  return map;
}

function host_decodeDefinitionKey(value: CborValue, what: string): ComponentDefinitionKey {
  const map = host_expectTextMap(value, what);
  for (const key of map.keys()) {
    if (key !== "type_id" && key !== "schema_version") {
      structural(`${what} contains unknown key ${key}`);
    }
  }
  const typeVal = map.get("type_id");
  const verVal = map.get("schema_version");
  if (typeVal === undefined) {
    structural(`${what} missing type_id`);
  }
  if (verVal === undefined) {
    structural(`${what} missing schema_version`);
  }
  const typeId = expectText(typeVal, `${what}.type_id`);
  const schemaVersion = expectUint(verVal, `${what}.schema_version`);
  return host_validateDefinitionKey({ typeId, schemaVersion }, what);
}

function host_decodeSortedUniqueStrings(
  value: CborValue,
  what: string,
  requireNonEmpty: boolean,
): string[] {
  const items = expectArray(value, null, what);
  if (requireNonEmpty && items.length === 0) {
    structural(`${what} must be non-empty`);
  }
  if (items.length > host_MAX_SCOPE_POLICY_LIST_ENTRIES) {
    structural(`${what} exceeds ${host_MAX_SCOPE_POLICY_LIST_ENTRIES} entries`);
  }
  const out: string[] = [];
  for (const item of items) {
    const s = expectText(item, what);
    if (out.length > 0 && host_compareStrings(out[out.length - 1]!, s) >= 0) {
      structural(`${what} must be strictly ascending and unique`);
    }
    out.push(s);
  }
  return out;
}

/**
 * Strictly decodes a canonical `scope-policy-v1` CBOR value (ADR-0027 SP1).
 * Rejects unknown keys, empty maps, empty omitted-when-empty optional fields,
 * unsorted or duplicate lists, and any invalid identifier or catalog key.
 */
export function decodeScopePolicyV1Value(value: CborValue): ScopePolicyV1 {
  const topMap = host_expectTextMap(value, "scope-policy-v1");
  if (topMap.size === 0) {
    structural("scope-policy-v1 must not be empty");
  }
  let scopeRoot: ScopeRootPolicy | null = null;
  const protectedDefinitions: ProtectedDefinitionRule[] = [];
  const textPolicyOverrides: TextPolicyOverride[] = [];

  for (const [key, val] of topMap) {
    switch (key) {
      case "scope_root": {
        const rootMap = host_expectTextMap(val, "scope-root-policy");
        let allowedDefinitions: ComponentDefinitionKey[] | null = null;
        let allowedCapabilities: string[] = [];
        let max: number | null = null;
        let leading: ScopeRootLeading | null = null;
        for (const [rk, rv] of rootMap) {
          switch (rk) {
            case "allowed_definitions": {
              const items = expectArray(rv, null, "scope_root.allowed_definitions");
              if (items.length > host_MAX_SCOPE_POLICY_LIST_ENTRIES) {
                structural("scope_root.allowed_definitions exceeds 64 entries");
              }
              const defs: ComponentDefinitionKey[] = [];
              for (let i = 0; i < items.length; i += 1) {
                const dk = host_decodeDefinitionKey(
                  items[i]!,
                  `scope_root.allowed_definitions[${i}]`,
                );
                if (
                  defs.length > 0 &&
                  host_compareDefinitionKeys(defs[defs.length - 1]!, dk) >= 0
                ) {
                  structural(
                    "scope_root.allowed_definitions must be strictly ascending and unique",
                  );
                }
                defs.push(dk);
              }
              allowedDefinitions = defs;
              break;
            }
            case "allowed_capabilities": {
              const caps = host_decodeSortedUniqueStrings(
                rv,
                "scope_root.allowed_capabilities",
                true,
              );
              for (const cap of caps) {
                host_validateIdentifier(cap, "capability-id");
              }
              allowedCapabilities = caps;
              break;
            }
            case "max": {
              const m = expectUint(rv, "scope_root.max");
              if (m > host_MAX_SCOPE_POLICY_MAX_CHILDREN) {
                structural("scope_root.max exceeds 65536");
              }
              max = m;
              break;
            }
            case "leading": {
              const lmap = host_expectTextMap(rv, "scope-root-leading");
              let lEntries: ScopeRootLeadingEntry[] | null = null;
              let lMax: number | null = null;
              for (const [lk, lv] of lmap) {
                switch (lk) {
                  case "entries": {
                    const items = expectArray(lv, null, "scope_root.leading.entries");
                    if (
                      items.length === 0 ||
                      items.length > host_MAX_SCOPE_POLICY_LIST_ENTRIES
                    ) {
                      structural("scope_root.leading.entries must have 1 to 64 entries");
                    }
                    const seenHex = new Set<string>();
                    const parsed: ScopeRootLeadingEntry[] = [];
                    for (let i = 0; i < items.length; i += 1) {
                      const emap = host_expectTextMap(
                        items[i]!,
                        "scope-root-leading-entry",
                      );
                      let definition: ComponentDefinitionKey | null = null;
                      const fieldEquals = new Map<string, CborValue>();
                      let emptyTexts: string[] = [];
                      for (const [ek, ev] of emap) {
                        switch (ek) {
                          case "definition":
                            definition = host_decodeDefinitionKey(
                              ev,
                              `scope_root.leading.entries[${i}].definition`,
                            );
                            break;
                          case "field_equals": {
                            const feMap = host_expectTextMap(
                              ev,
                              "scope_root.leading.field_equals",
                            );
                            if (feMap.size === 0) {
                              structural(
                                "scope_root.leading.field_equals must be omitted when empty",
                              );
                            }
                            if (feMap.size > host_MAX_SCOPE_POLICY_LIST_ENTRIES) {
                              structural(
                                "scope_root.leading entry field_equals exceeds 64 entries",
                              );
                            }
                            for (const [fk, fv] of feMap) {
                              host_validateScopeFieldName(
                                fk,
                                "scope_root.leading.field_equals",
                              );
                              fieldEquals.set(fk, fv);
                            }
                            break;
                          }
                          case "empty_texts": {
                            const names = host_decodeSortedUniqueStrings(
                              ev,
                              "scope_root.leading.empty_texts",
                              true,
                            );
                            for (const name of names) {
                              host_validateScopeFieldName(
                                name,
                                "scope_root.leading.empty_texts",
                              );
                            }
                            emptyTexts = names;
                            break;
                          }
                          default:
                            structural(
                              `scope-root-leading-entry contains unknown key ${ek}`,
                            );
                        }
                      }
                      if (definition === null) {
                        structural("scope-root-leading-entry missing definition");
                      }
                      for (const field of emptyTexts) {
                        if (fieldEquals.has(field)) {
                          structural(
                            "scope_root.leading entry field cannot appear in both field_equals and empty_texts",
                          );
                        }
                      }
                      const entryHex = toHex(encodeCborValue(items[i]!));
                      if (seenHex.has(entryHex)) {
                        structural("duplicate entry in scope_root.leading.entries");
                      }
                      seenHex.add(entryHex);
                      parsed.push(
                        Object.freeze({
                          definition,
                          fieldEquals,
                          emptyTexts: Object.freeze(emptyTexts),
                        }),
                      );
                    }
                    lEntries = parsed;
                    break;
                  }
                  case "max": {
                    const m = expectUint(lv, "scope_root.leading.max");
                    if (m === 0 || m > host_MAX_SCOPE_POLICY_MAX_CHILDREN) {
                      structural("scope_root.leading.max must be in 1..=65536");
                    }
                    lMax = m;
                    break;
                  }
                  default:
                    structural(`scope-root-leading contains unknown key ${lk}`);
                }
              }
              if (lEntries === null) {
                structural("scope-root-leading missing entries");
              }
              if (lMax === null) {
                structural("scope-root-leading missing max");
              }
              leading = Object.freeze({
                entries: Object.freeze(lEntries),
                max: lMax,
              });
              break;
            }
            default:
              structural(`scope-root-policy contains unknown key ${rk}`);
          }
        }
        if (allowedDefinitions === null) {
          structural("scope-root-policy missing allowed_definitions");
        }
        scopeRoot = Object.freeze({
          allowedDefinitions: Object.freeze(allowedDefinitions),
          allowedCapabilities: Object.freeze(allowedCapabilities),
          max,
          leading,
        });
        break;
      }
      case "protected_definitions": {
        const items = expectArray(val, null, "protected_definitions");
        if (items.length === 0 || items.length > host_MAX_SCOPE_POLICY_LIST_ENTRIES) {
          structural("protected_definitions must have 1 to 64 entries");
        }
        for (let i = 0; i < items.length; i += 1) {
          const rmap = host_expectTextMap(items[i]!, "protected-definition-rule");
          let definition: ComponentDefinitionKey | null = null;
          let protectedActions: ProtectedAction[] | null = null;
          let protectedFields: string[] = [];
          for (const [rk, rv] of rmap) {
            switch (rk) {
              case "definition":
                definition = host_decodeDefinitionKey(
                  rv,
                  `protected_definitions[${i}].definition`,
                );
                break;
              case "protected_actions": {
                const rawActions = host_decodeSortedUniqueStrings(
                  rv,
                  "protected_actions",
                  false,
                );
                const parsed: ProtectedAction[] = [];
                for (const action of rawActions) {
                  if (!host_PROTECTED_ACTION_SET.has(action)) {
                    structural(`unknown protected action: ${action}`);
                  }
                  parsed.push(action as ProtectedAction);
                }
                protectedActions = parsed;
                break;
              }
              case "protected_fields": {
                const fields = host_decodeSortedUniqueStrings(
                  rv,
                  "protected_fields",
                  true,
                );
                for (const f of fields) {
                  host_validateScopeFieldName(f, "protected_fields");
                }
                protectedFields = fields;
                break;
              }
              default:
                structural(`protected-definition-rule contains unknown key ${rk}`);
            }
          }
          if (definition === null) {
            structural("protected-definition-rule missing definition");
          }
          if (protectedActions === null) {
            structural("protected-definition-rule missing protected_actions");
          }
          if (protectedActions.length === 0 && protectedFields.length === 0) {
            structural(
              "protected definition rule must declare at least one action or field",
            );
          }
          if (
            protectedDefinitions.length > 0 &&
            host_compareDefinitionKeys(
              protectedDefinitions[protectedDefinitions.length - 1]!.definition,
              definition,
            ) >= 0
          ) {
            structural(
              "protected_definitions must be strictly ascending and unique by definition",
            );
          }
          protectedDefinitions.push(
            Object.freeze({
              definition,
              protectedActions: Object.freeze(protectedActions),
              protectedFields: Object.freeze(protectedFields),
            }),
          );
        }
        break;
      }
      case "text_policy_overrides": {
        const items = expectArray(val, null, "text_policy_overrides");
        if (items.length === 0 || items.length > host_MAX_SCOPE_POLICY_LIST_ENTRIES) {
          structural("text_policy_overrides must have 1 to 64 entries");
        }
        for (let i = 0; i < items.length; i += 1) {
          const omap = host_expectTextMap(items[i]!, "text-policy-override");
          let definition: ComponentDefinitionKey | null = null;
          let field: string | null = null;
          let allowedMarks: MarkCatalogKey[] | null = null;
          let allowedInlines: InlineKind[] | null = null;
          for (const [ok, ov] of omap) {
            switch (ok) {
              case "definition":
                definition = host_decodeDefinitionKey(
                  ov,
                  `text_policy_overrides[${i}].definition`,
                );
                break;
              case "field": {
                const f = expectText(ov, `text_policy_overrides[${i}].field`);
                host_validateScopeFieldName(f, `text_policy_overrides[${i}].field`);
                field = f;
                break;
              }
              case "allowed_marks": {
                const marks = host_decodeSortedUniqueStrings(
                  ov,
                  "allowed_marks",
                  false,
                );
                for (const m of marks) {
                  if (!host_MARK_CATALOG_SET.has(m)) {
                    structural(`invalid mark key in text_policy_overrides: ${m}`);
                  }
                }
                allowedMarks = marks as MarkCatalogKey[];
                break;
              }
              case "allowed_inlines": {
                const inlines = host_decodeSortedUniqueStrings(
                  ov,
                  "allowed_inlines",
                  false,
                );
                for (const kind of inlines) {
                  if (!host_INLINE_KIND_SET.has(kind)) {
                    structural(`invalid inline kind in text_policy_overrides: ${kind}`);
                  }
                }
                allowedInlines = inlines as InlineKind[];
                break;
              }
              default:
                structural(`text-policy-override contains unknown key ${ok}`);
            }
          }
          if (definition === null) {
            structural("text-policy-override missing definition");
          }
          if (field === null) {
            structural("text-policy-override missing field");
          }
          if (allowedMarks === null && allowedInlines === null) {
            structural(
              "text policy override must specify allowed_marks or allowed_inlines",
            );
          }
          if (textPolicyOverrides.length > 0) {
            const prev = textPolicyOverrides[textPolicyOverrides.length - 1]!;
            const cmp =
              host_compareDefinitionKeys(prev.definition, definition) ||
              host_compareStrings(prev.field, field);
            if (cmp >= 0) {
              structural(
                "text_policy_overrides must be strictly ascending and unique",
              );
            }
          }
          textPolicyOverrides.push(
            Object.freeze({
              definition,
              field,
              allowedMarks: allowedMarks === null ? null : Object.freeze(allowedMarks),
              allowedInlines:
                allowedInlines === null ? null : Object.freeze(allowedInlines),
            }),
          );
        }
        break;
      }
      default:
        structural(`scope-policy-v1 contains unknown key ${key}`);
    }
  }

  return Object.freeze({
    scopeRoot,
    protectedDefinitions: Object.freeze(protectedDefinitions),
    textPolicyOverrides: Object.freeze(textPolicyOverrides),
  });
}

/** Strictly decodes canonical `scope-policy-v1` CBOR bytes. */
export function decodeScopePolicyV1(bytes: Uint8Array): ScopePolicyV1 {
  return decodeScopePolicyV1Value(decodeCborRoot(bytes));
}

/** Decodes one host command: a step command, an atomic batch, or a conditional atomic transaction. */
export function decodeHostCommand(bytes: Uint8Array): HostCommand {
  const root = decodeCborRoot(bytes);
  const items = expectArray(root, 2, "host command");
  const tag = expectUint(items[0]!, "host command tag");
  if (tag === HOST_COMMAND_TRANSACTION_TAG) {
    const members = expectArray(items[1]!, null, "host transaction");
    if (members.length === 0) {
      structural("a host transaction holds at least one command");
    }
    return { kind: "transaction", commands: members.map(stepOf) };
  }
  if (tag === HOST_COMMAND_CONDITIONAL_TRANSACTION_TAG) {
    const pair = expectArray(items[1]!, 2, "host conditional transaction");
    const rawPreconditions = expectArray(
      pair[0]!,
      null,
      "host conditional transaction preconditions",
    );
    if (
      rawPreconditions.length === 0 ||
      rawPreconditions.length > MAX_HOST_PRECONDITIONS
    ) {
      structural(
        `a conditional host transaction holds 1..=${MAX_HOST_PRECONDITIONS} preconditions`,
      );
    }
    const members = expectArray(
      pair[1]!,
      null,
      "host conditional transaction commands",
    );
    if (members.length === 0) {
      structural("a conditional host transaction holds at least one command");
    }
    return {
      kind: "conditionalTransaction",
      preconditions: Object.freeze(rawPreconditions.map(decodeHostPreconditionValue)),
      commands: Object.freeze(members.map(stepOf)),
    };
  }
  return { kind: "step", command: stepOf(root) };
}

// ---------------------------------------------------------------------------------------------
// The key list of the effective registry and the resolution of a definition key to its hash.

/**
 * An identity that a commit or a step created (ADR-0022 decisions 2.1 and 2.3): a component (kind
 * tag 0), an owned text of a component (1), a comment thread (2), or a root text (3). The runtime
 * derives it from the creating operation, so a host reads it from the result and never chooses it.
 */
export interface CreatedIdentity {
  readonly kind: "component" | "text" | "comment" | "rootText";
  readonly kindTag: 0 | 1 | 2 | 3;
  readonly idHex: string;
}

const CREATED_KINDS = ["component", "text", "comment", "rootText"] as const;

/**
 * Decodes the `created-identities` list of a commit or step result (wire-protocol.cddl): a definite
 * array of `[kind, id16]` pairs in creation order, kind 0 for a component, 1 for an owned text, 2
 * for a comment thread, and 3 for a root text. The decoder is closed: it reads one definite
 * canonical CBOR item with no trailing byte, and refuses a kind above 3, an identifier that is not
 * 16 bytes, a pair of another
 * arity, and a flat or non-array encoding, so a malformed list is judged by the grammar and not by
 * a per-index accessor.
 */
export function decodeCreatedIdentities(bytes: Uint8Array): readonly CreatedIdentity[] {
  const entries = expectArray(decodeCborRoot(bytes), null, "created-identities");
  const created: CreatedIdentity[] = [];
  for (const [position, entry] of entries.entries()) {
    const pair = expectArray(entry, 2, `created-identities[${position}]`);
    const kindTag = expectUint(pair[0]!, `created-identities[${position}] kind`);
    if (kindTag > 3) {
      structural(`created-identities[${position}] kind must be 0, 1, 2, or 3`);
    }
    const idHex = expectId(pair[1]!, 16, `created-identities[${position}] identifier`);
    created.push(
      Object.freeze({ kind: CREATED_KINDS[kindTag]!, kindTag: kindTag as 0 | 1 | 2 | 3, idHex }),
    );
  }
  return Object.freeze(created);
}

/**
 * Decodes the `registry-keys` list that `ArcaRuntime.registryKeys` returns: a definite array of
 * `[definition-hash, type_id, schema_version]`, sorted by definition hash, each hash once.
 */
export function decodeRegistryKeys(bytes: Uint8Array): readonly RegistryKey[] {
  const entries = expectArray(decodeCborRoot(bytes), null, "registry-keys");
  const keys: RegistryKey[] = [];
  let previous: string | null = null;
  for (const [position, entry] of entries.entries()) {
    const items = expectArray(entry, 3, `registry-keys[${position}]`);
    const definitionHashHex = expectId(items[0]!, 32, "definition hash");
    const typeId = expectText(items[1]!, "type id");
    const length = hostTextEncoder.encode(typeId).byteLength;
    if (length < 1 || length > MAX_TYPE_ID_BYTES) {
      structural(`registry-keys[${position}] type id must be 1 to ${MAX_TYPE_ID_BYTES} bytes`);
    }
    const schemaVersion = expectUint(items[2]!, "schema version");
    if (previous !== null && definitionHashHex <= previous) {
      structural("registry-keys must be sorted by definition hash and list each hash once");
    }
    previous = definitionHashHex;
    keys.push(Object.freeze({ definitionHashHex, typeId, schemaVersion }));
  }
  return Object.freeze(keys);
}

/**
 * Resolves a definition key to the hash that a `CreateComponent` pins (ADR-0022 rule R-c). A key
 * that two registry entries share is a `DefinitionKeyConflict` (rule R-e): the connector never
 * picks one of the hashes, so the host decides. A key that no entry holds is
 * `UnsupportedComponentVersion`.
 */
export function resolveDefinition(
  keys: readonly RegistryKey[],
  typeId: string,
  schemaVersion: number,
): PinnedDefinitionKey {
  const matches = keys.filter(
    (key) => key.typeId === typeId && key.schemaVersion === schemaVersion,
  );
  if (matches.length === 0) {
    throw createArcaError(
      "UnsupportedComponentVersion",
      `the registry holds no definition ${typeId}@${schemaVersion}`,
    );
  }
  if (matches.length > 1) {
    throw createArcaError(
      "DefinitionKeyConflict",
      `${typeId}@${schemaVersion} maps to ${matches.length} definitions (${matches
        .map((key) => key.definitionHashHex)
        .join(", ")}); a host command pins one hash`,
    );
  }
  const [match] = matches;
  return Object.freeze({
    typeId,
    schemaVersion,
    definitionHashHex: match!.definitionHashHex,
  });
}

// ---------------------------------------------------------------------------------------------
// Sugar: builders of the generic commands that a host sends for the official components. They
// build host commands only.

/**
 * A root text (ADR-0022 decision 2.3, RT1): the step that creates it. The runtime derives the
 * identity from the creating operation and reports it as created kind `rootText`, so a host reads
 * the identity from the result and never chooses one.
 */
export function createRootTextStep(): HostStepCommand {
  return { kind: "createRootText" };
}

/** A `core.paragraph@1` with no initial fields: its rich owned text is empty, and its optional block styles and list fields are unset. */
export function createParagraphStep(keys: readonly RegistryKey[]): HostStepCommand {
  return {
    kind: "createComponent",
    definition: resolveDefinition(keys, "core.paragraph", 1),
    initialFields: [],
    references: [],
  };
}

/** A `core.heading@1` whose `level` is a profile-state integer of 1 to 6. */
export function createHeadingStep(keys: readonly RegistryKey[], level: number): HostStepCommand {
  return {
    kind: "createComponent",
    definition: resolveDefinition(keys, "core.heading", 1),
    initialFields: [["level", Cbor.int(level)]],
    references: [],
  };
}

/** A `core.dataset@1` with `columns` (ADR-0023 rule D1). */
export function createDatasetStep(
  keys: readonly RegistryKey[],
  fields: readonly DatasetFieldSpec[],
): HostStepCommand {
  return {
    kind: "createComponent",
    definition: resolveDefinition(keys, "core.dataset", 1),
    initialFields: [
      [
        "columns",
        Cbor.array(
          fields.map((field) =>
            Cbor.map([
              [Cbor.text("field_id"), Cbor.text(field.fieldId)],
              [Cbor.text("type"), Cbor.text(field.fieldType === "Text" ? "text" : "int")],
            ]),
          ),
        ),
      ],
    ],
    references: [],
  };
}

/** The key of a dataset cell: the hexadecimal canonical CBOR of `[row-id, field-id]` (rule D2). */
export function datasetCellKey(rowId: string, fieldId: string): string {
  for (const identifier of [rowId, fieldId]) {
    const length = hostTextEncoder.encode(identifier).byteLength;
    if (length < 1 || length > MAX_DATASET_IDENTIFIER_BYTES) {
      throw createArcaError(
        "InvalidRange",
        `a dataset identifier must be 1 to ${MAX_DATASET_IDENTIFIER_BYTES} bytes`,
      );
    }
  }
  return toHex(encodeCborValue(Cbor.array([Cbor.text(rowId), Cbor.text(fieldId)])));
}

/** A write of one cell of the `cells` map of a dataset (ADR-0023 rules D2 and D3). */
export function setDatasetCellStep(
  datasetIdHex: string,
  rowId: string,
  fieldId: string,
  value: DatasetCellValueSpec,
): HostStepCommand {
  return {
    kind: "setField",
    componentIdHex: datasetIdHex,
    field: "cells",
    key: datasetCellKey(rowId, fieldId),
    value: {
      kind: "set",
      value: value.kind === "text" ? Cbor.text(value.value) : Cbor.int(value.value),
    },
  };
}

/** A `core.table-view@1` over `datasetIdHex` in the scope `scopeIdHex` (ADR-0023 rule V1). */
export function createTableViewStep(
  keys: readonly RegistryKey[],
  scopeIdHex: string,
  datasetIdHex: string,
): HostStepCommand {
  return {
    kind: "createComponent",
    definition: resolveDefinition(keys, "core.table-view", 1),
    initialFields: [],
    references: [
      ["source", { targetScopeIdHex: scopeIdHex, targetComponentIdHex: datasetIdHex }],
    ],
  };
}

/** A `core.chart-view@1` over `datasetIdHex` with its label and value columns. */
export function createChartViewStep(
  keys: readonly RegistryKey[],
  scopeIdHex: string,
  datasetIdHex: string,
  labelFieldId: string,
  valueFieldId: string,
): HostStepCommand {
  return {
    kind: "createComponent",
    definition: resolveDefinition(keys, "core.chart-view", 1),
    initialFields: [
      ["label_field", Cbor.text(labelFieldId)],
      ["value_field", Cbor.text(valueFieldId)],
    ],
    references: [
      ["source", { targetScopeIdHex: scopeIdHex, targetComponentIdHex: datasetIdHex }],
    ],
  };
}

/**
 * The neighbors of a block placed at `blockIndex` among the attached text blocks `order` of the
 * scope root: `before` is the block at `blockIndex - 1` (or the start) and `after` the block now at
 * `blockIndex` (or the end). An index beyond the end is `InvalidRange`.
 */
export function blockNeighbors(
  order: readonly string[],
  blockIndex: number,
): { readonly before: BlockRef; readonly after: BlockRef } {
  if (!Number.isSafeInteger(blockIndex) || blockIndex < 0 || blockIndex > order.length) {
    throw createArcaError("InvalidRange", `block index ${blockIndex} is outside 0..${order.length}`);
  }
  const previous = blockIndex === 0 ? undefined : order[blockIndex - 1];
  const next = order[blockIndex];
  return {
    before: previous === undefined ? { kind: "start" } : { kind: "component", componentIdHex: previous },
    after: next === undefined ? { kind: "end" } : { kind: "component", componentIdHex: next },
  };
}

/** The placement of `componentIdHex` at the scope root between two blocks. */
export function attachToScopeRootStep(
  componentIdHex: string,
  before: BlockRef,
  after: BlockRef,
): HostStepCommand {
  return {
    kind: "attachComponent",
    componentIdHex,
    target: { kind: "scopeRoot" },
    before,
    after,
  };
}

export interface SnapshotMetadata {
  readonly documentIdHex: string;
  readonly scopeIdHex: string;
  readonly actorMax: readonly { readonly actorIdHex: string; readonly sequence: number }[];
  readonly headsHex: readonly string[];
}

export interface SnapshotCoverage {
  readonly actorClock: ReadonlyMap<string, string>;
  readonly quarantinedHex: ReadonlySet<string>;
}

const MAX_U64_BIGINT = 0xffff_ffff_ffff_ffffn;
const MAX_DIRECT_DEPENDENCIES = 256;

function expectUint64(value: CborValue, what: string): bigint {
  if (
    value.kind !== "uint" ||
    value.value < 0n ||
    value.value > MAX_U64_BIGINT
  ) {
    return structural(`${what} must be an unsigned 64-bit integer`);
  }
  return value.value;
}

export function extractSnapshotCoverage(snapshotBlob: Uint8Array): SnapshotCoverage {
  const blob = decodeCborRoot(snapshotBlob);
  if (blob.kind !== "map") {
    return structural("a snapshot blob is a map");
  }
  const actorClockField = blob.value.find(
    ([key]) => key.kind === "text" && key.value === "actor_clock",
  )?.[1];
  if (actorClockField === undefined) {
    return structural("a snapshot blob carries actor_clock");
  }
  const actorClockStreams = expectArray(actorClockField, null, "actor_clock");
  const actorClock = new Map<string, string>();
  const seenChangeIds = new Set<string>();
  let prevActorHex: string | null = null;
  for (const [streamIdx, streamItem] of actorClockStreams.entries()) {
    const stream = expectArray(streamItem, 3, `actor_clock[${streamIdx}]`);
    const actorIdHex = expectId(
      stream[0]!,
      16,
      `actor_clock[${streamIdx}].actor_id`,
    );
    if (prevActorHex !== null && actorIdHex <= prevActorHex) {
      structural("actor_clock streams must be strictly ascending by actor_id");
    }
    prevActorHex = actorIdHex;

    const spans = expectArray(
      stream[1]!,
      null,
      `actor_clock[${streamIdx}].spans`,
    );
    if (spans.length === 0) {
      structural("actor_clock stream spans must not be empty");
    }
    const spanEntries = new Map<bigint, { readonly prevInSpanHex: string | null }>();
    let prevSpanEnd: bigint | null = null;
    for (const [spanIdx, spanItem] of spans.entries()) {
      const span = expectArray(
        spanItem,
        2,
        `actor_clock[${streamIdx}].spans[${spanIdx}]`,
      );
      const startSeq = expectUint64(
        span[0]!,
        `actor_clock[${streamIdx}].spans[${spanIdx}].start_seq`,
      );
      if (startSeq < 1n) {
        structural("actor_clock span start_seq must be at least 1");
      }
      const changeIdsNode = span[1]!;
      if (
        changeIdsNode.kind !== "bytes" ||
        changeIdsNode.value.byteLength === 0 ||
        changeIdsNode.value.byteLength % 32 !== 0
      ) {
        structural(
          `actor_clock[${streamIdx}].spans[${spanIdx}].change_ids must be a non-empty multiple of 32 bytes`,
        );
      }
      const count = changeIdsNode.value.byteLength / 32;
      const spanEnd = startSeq + BigInt(count - 1);
      if (spanEnd > MAX_U64_BIGINT) {
        structural("actor_clock span sequence overflows u64");
      }
      if (prevSpanEnd !== null && prevSpanEnd + 1n >= startSeq) {
        structural(
          "actor_clock spans must be strictly ascending and non-adjacent",
        );
      }
      prevSpanEnd = spanEnd;
      let prevInSpanHex: string | null = null;
      for (let offset = 0; offset < count; offset += 1) {
        const sequence = startSeq + BigInt(offset);
        const changeIdHex = toHex(
          changeIdsNode.value.subarray(offset * 32, (offset + 1) * 32),
        );
        if (seenChangeIds.has(changeIdHex)) {
          structural("actor_clock must not repeat change_id");
        }
        seenChangeIds.add(changeIdHex);
        const clockKey = `${actorIdHex}:${sequence.toString()}`;
        if (actorClock.has(clockKey)) {
          structural("actor_clock must not repeat (actor_id, actor_sequence)");
        }
        actorClock.set(clockKey, changeIdHex);
        spanEntries.set(sequence, { prevInSpanHex });
        prevInSpanHex = changeIdHex;
      }
    }

    const depOverrides = expectArray(
      stream[2]!,
      null,
      `actor_clock[${streamIdx}].dep_overrides`,
    );
    let prevOverrideSeq: bigint | null = null;
    for (const [overrideIdx, overrideItem] of depOverrides.entries()) {
      const overrideTuple = expectArray(
        overrideItem,
        3,
        `actor_clock[${streamIdx}].dep_overrides[${overrideIdx}]`,
      );
      const overrideSeq = expectUint64(
        overrideTuple[0]!,
        `actor_clock[${streamIdx}].dep_overrides[${overrideIdx}].seq`,
      );
      if (overrideSeq < 1n) {
        structural("actor_clock dep_override seq must be at least 1");
      }
      if (prevOverrideSeq !== null && overrideSeq <= prevOverrideSeq) {
        structural(
          "actor_clock dep_overrides must be strictly ascending by seq",
        );
      }
      prevOverrideSeq = overrideSeq;
      const spanEntry = spanEntries.get(overrideSeq);
      if (spanEntry === undefined) {
        structural(
          `actor_clock[${streamIdx}].dep_overrides[${overrideIdx}].seq must lie within stream spans`,
        );
      }
      const includePrevNode = overrideTuple[1]!;
      if (includePrevNode.kind !== "bool") {
        return structural(
          `actor_clock[${streamIdx}].dep_overrides[${overrideIdx}].include_prev must be a boolean`,
        );
      }
      const includePrev = includePrevNode.value;
      const extraDeps = expectArray(
        overrideTuple[2]!,
        null,
        `actor_clock[${streamIdx}].dep_overrides[${overrideIdx}].extra_deps`,
      );
      const totalDeps = extraDeps.length + (includePrev ? 1 : 0);
      if (totalDeps > MAX_DIRECT_DEPENDENCIES) {
        structural(
          `actor_clock[${streamIdx}].dep_overrides[${overrideIdx}] exceeds ${MAX_DIRECT_DEPENDENCIES} direct dependencies`,
        );
      }
      const extraDepHexes = new Set<string>();
      let prevDepHex: string | null = null;
      for (const [depIdx, dep] of extraDeps.entries()) {
        const depHex = expectId(
          dep,
          32,
          `actor_clock[${streamIdx}].dep_overrides[${overrideIdx}].extra_deps[${depIdx}]`,
        );
        if (prevDepHex !== null && depHex <= prevDepHex) {
          structural(
            `actor_clock[${streamIdx}].dep_overrides[${overrideIdx}].extra_deps must be strictly ascending and unique`,
          );
        }
        prevDepHex = depHex;
        extraDepHexes.add(depHex);
      }
      if (spanEntry.prevInSpanHex === null) {
        if (includePrev) {
          structural(
            `actor_clock[${streamIdx}].dep_overrides[${overrideIdx}].include_prev must be false at span start`,
          );
        }
        if (extraDeps.length === 0) {
          structural(
            `actor_clock[${streamIdx}].dep_overrides[${overrideIdx}] is redundant with span-start default`,
          );
        }
      } else {
        if (extraDepHexes.has(spanEntry.prevInSpanHex)) {
          structural(
            `actor_clock[${streamIdx}].dep_overrides[${overrideIdx}].extra_deps must not contain prev_in_span`,
          );
        }
        if (includePrev && extraDeps.length === 0) {
          structural(
            `actor_clock[${streamIdx}].dep_overrides[${overrideIdx}] is redundant with in-span default`,
          );
        }
      }
    }
  }

  const state = blob.value.find(
    ([key]) => key.kind === "text" && key.value === "canonical_state",
  )?.[1];
  if (state === undefined || state.kind !== "bytes") {
    return structural("a snapshot blob carries canonical_state bytes");
  }
  const canonical = decodeCborRoot(state.value);
  if (canonical.kind !== "map") {
    return structural("a canonical state is a map");
  }
  const quarantinedField = canonical.value.find(
    ([key]) => key.kind === "text" && key.value === "quarantined",
  )?.[1];
  if (quarantinedField === undefined) {
    return structural("a canonical state carries quarantined");
  }
  const quarantinedEntries = expectArray(quarantinedField, null, "quarantined");
  const quarantinedHex = new Set<string>();
  let prevQuarantined: string | null = null;
  for (const [idx, item] of quarantinedEntries.entries()) {
    const qHex = expectId(item, 32, `quarantined[${idx}]`);
    if (prevQuarantined !== null && qHex <= prevQuarantined) {
      structural("quarantined must be strictly ascending and unique by change_id");
    }
    if (seenChangeIds.has(qHex)) {
      structural("quarantine_overlap: quarantined change_id appears in actor_clock");
    }
    prevQuarantined = qHex;
    quarantinedHex.add(qHex);
  }

  return Object.freeze({
    actorClock,
    quarantinedHex,
  });
}

export function extractCanonicalStateMetadata(
  canonicalStateBytes: Uint8Array,
): SnapshotMetadata {
  const canonical = decodeCborRoot(canonicalStateBytes);
  if (canonical.kind !== "map") {
    return structural("a canonical state is a map");
  }
  const findField = (name: string): CborValue => {
    const found = canonical.value.find(
      ([key]) => key.kind === "text" && key.value === name,
    )?.[1];
    if (found === undefined) {
      return structural(`a canonical state carries ${name}`);
    }
    return found;
  };
  const documentIdHex = expectId(findField("document_id"), 16, "document id");
  const scopeIdHex = expectId(findField("scope_id"), 16, "scope id");

  const actorMaxEntries = expectArray(findField("actor_max"), null, "actor_max");
  const actorMax: { readonly actorIdHex: string; readonly sequence: number }[] = [];
  let prevActor: string | null = null;
  for (const [idx, item] of actorMaxEntries.entries()) {
    const pair = expectArray(item, 2, `actor_max[${idx}]`);
    const actorIdHex = expectId(pair[0]!, 16, `actor_max[${idx}].actor_id`);
    const sequence = expectUint(pair[1]!, `actor_max[${idx}].sequence`);
    if (sequence < 1) {
      structural("actor_max sequence must be at least 1");
    }
    if (prevActor !== null && actorIdHex <= prevActor) {
      structural("actor_max must be strictly ascending and unique by actor_id");
    }
    prevActor = actorIdHex;
    actorMax.push(Object.freeze({ actorIdHex, sequence }));
  }

  const headEntries = expectArray(findField("heads"), null, "heads");
  const headsHex: string[] = [];
  let prevHead: string | null = null;
  for (const [idx, item] of headEntries.entries()) {
    const headHex = expectId(item, 32, `heads[${idx}]`);
    if (prevHead !== null && headHex <= prevHead) {
      structural("heads must be strictly ascending and unique by change_id");
    }
    prevHead = headHex;
    headsHex.push(headHex);
  }

  return Object.freeze({
    documentIdHex,
    scopeIdHex,
    actorMax: Object.freeze(actorMax),
    headsHex: Object.freeze(headsHex),
  });
}

export function extractSnapshotMetadata(snapshotBlob: Uint8Array): SnapshotMetadata {
  const blob = decodeCborRoot(snapshotBlob);
  if (blob.kind !== "map") {
    return structural("a snapshot blob is a map");
  }
  const state = blob.value.find(
    ([key]) => key.kind === "text" && key.value === "canonical_state",
  )?.[1];
  if (state === undefined || state.kind !== "bytes") {
    return structural("a snapshot blob carries canonical_state bytes");
  }
  return extractCanonicalStateMetadata(state.value);
}

/**
 * The scope identifier of a snapshot blob (`snapshot` and `canonical-state` in
 * schemas/wire-protocol.cddl), lowercase hex. A host that opens a runtime from a snapshot reads the
 * scope that a view reference names (`same_scope`) from the snapshot it restored.
 */
export function scopeIdHexOfSnapshot(snapshotBlob: Uint8Array): string {
  return extractSnapshotMetadata(snapshotBlob).scopeIdHex;
}
