// Pure browser + Node ESM document seeder and custom 131 Irrumpe block registry
// for the Arca-9 React Block Library Studio (zero node:* imports).

export const SEEDED_OFFICIAL_TYPES = Object.freeze([
  "core.audio",
  "core.blockquote",
  "core.callout",
  "core.chart-view",
  "core.code-block",
  "core.column",
  "core.column-group",
  "core.dataset",
  "core.details",
  "core.equation",
  "core.excalidraw",
  "core.file",
  "core.footnote-definition",
  "core.heading",
  "core.horizontal-rule",
  "core.image",
  "core.media-embed",
  "core.paragraph",
  "core.table",
  "core.table-column",
  "core.table-row",
  "core.table-view",
  "core.toc",
  "core.video",
]);

const GENERIC_COMMANDS = Object.freeze([
  { name: "create", runtime_command: "CreateComponent", atomic: true },
  { name: "attach", runtime_command: "AttachComponent", atomic: true },
  { name: "move", runtime_command: "MoveComponent", atomic: true },
  { name: "detach", runtime_command: "DetachComponent", atomic: true },
  { name: "tombstone", runtime_command: "TombstoneComponent", atomic: true },
  { name: "restore", runtime_command: "RestoreComponent", atomic: true },
  { name: "set_field", runtime_command: "SetField", atomic: true },
]);

export const IRRUMPE_GALLERY_MANIFEST = Object.freeze({
  manifest_format: 1,
  type_id: "irrumpe.gallery",
  schema_version: 1,
  state_profile: "core.generic.v1",
  fields: {
    items: {
      kind: "profile_state",
      state_class: "replicated",
      required: false,
      immutable: false,
      value_schema: {
        type: "array",
        max_items: 24,
        items: {
          type: "record",
          fields: {
            accent: {
              optional: false,
              schema: { type: "text", max_bytes: 32 },
            },
            badge: {
              optional: false,
              schema: { type: "text", max_bytes: 32 },
            },
            caption: {
              optional: false,
              schema: { type: "text", max_bytes: 256 },
            },
            subtitle: {
              optional: true,
              schema: { type: "text", max_bytes: 128 },
            },
          },
        },
      },
    },
    layout: {
      kind: "profile_state",
      state_class: "replicated",
      required: false,
      immutable: false,
      value_schema: { type: "text", max_bytes: 32 },
    },
    title: {
      kind: "profile_state",
      state_class: "replicated",
      required: false,
      immutable: false,
      value_schema: { type: "text", max_bytes: 160 },
    },
  },
  slots: {},
  commands: GENERIC_COMMANDS,
  anchors: [],
  capabilities: ["core.container"],
  migration_policy: "explicit_only",
});

export const IRRUMPE_MENTION_CARD_MANIFEST = Object.freeze({
  manifest_format: 1,
  type_id: "irrumpe.mention-card",
  schema_version: 1,
  state_profile: "core.generic.v1",
  fields: {
    kind: {
      kind: "profile_state",
      state_class: "replicated",
      required: false,
      immutable: false,
      value_schema: { type: "text", max_bytes: 32 },
    },
    ref: {
      kind: "profile_state",
      state_class: "replicated",
      required: false,
      immutable: false,
      value_schema: { type: "text", max_bytes: 160 },
    },
    subtitle: {
      kind: "profile_state",
      state_class: "replicated",
      required: false,
      immutable: false,
      value_schema: { type: "text", max_bytes: 256 },
    },
    title: {
      kind: "profile_state",
      state_class: "replicated",
      required: false,
      immutable: false,
      value_schema: { type: "text", max_bytes: 160 },
    },
  },
  slots: {
    notes: {
      allowed_definitions: [
        { type_id: "core.paragraph", schema_version: 1 },
        { type_id: "core.callout", schema_version: 1 },
        { type_id: "irrumpe.mention-card", schema_version: 1 },
      ],
      min: 0,
      max: null,
    },
  },
  commands: GENERIC_COMMANDS,
  anchors: [],
  capabilities: ["core.container"],
  migration_policy: "explicit_only",
});

function scalarLen(text) {
  let count = 0;
  for (const _cp of text) {
    count += 1;
  }
  return count;
}

function safeHexAccent(raw) {
  if (typeof raw !== "string") {
    return "#2563eb";
  }
  const trimmed = raw.trim();
  return /^#[0-9a-fA-F]{6}$/.test(trimmed) ? trimmed : "#2563eb";
}

function readCborText(entryMap, key, fallback = "") {
  if (!entryMap || entryMap.kind !== "map") {
    return fallback;
  }
  for (const [k, v] of entryMap.value) {
    if (k.kind === "text" && k.value === key && v.kind === "text") {
      return v.value;
    }
  }
  return fallback;
}

function readFieldString(block, fieldName) {
  const field = block.fields.get(fieldName);
  if (!field || field.kind !== "value" || !field.isSet || !field.value) {
    return null;
  }
  return field.value.kind === "text" ? field.value.value : null;
}

/**
 * Seeds a collaborative document inside `store` exercising all 24 official catalog
 * definitions plus 2 custom `131` Irrumpe blocks (`irrumpe.gallery@1` and
 * `irrumpe.mention-card@1` with a recursive `notes` slot), 14 rich-text marks,
 * 4 U+FFFC inline atoms, L1-L3 flat lists, M1-M3 merged table cells, Excalidraw
 * multi-shape diagram, and positive/zero/negative chart bars.
 */
export function seedBlockLibraryStudio(store, collabHelpers) {
  const {
    Cbor,
    createChartViewStep,
    createDatasetStep,
    createTableViewStep,
    dateValue,
    encodeHostStep,
    encodeHostTransaction,
    footnoteReferenceValue,
    inlineEquationValue,
    insertInlineStep,
    manifestJsonToCborValue,
    mentionValue,
    resolveDefinition,
    scopeIdHexOfSnapshot,
    setDatasetCellStep,
  } = collabHelpers;

  const execStep = (step) =>
    store.transactHostCommand(false, encodeHostStep(step));

  const execTx = (steps) =>
    store.transactHostCommand(false, encodeHostTransaction(steps));

  // Register custom 131 Irrumpe block definitions
  execStep({
    kind: "appendRegistryDefinitions",
    definitions: [
      manifestJsonToCborValue(IRRUMPE_GALLERY_MANIFEST),
      manifestJsonToCborValue(IRRUMPE_MENTION_CARD_MANIFEST),
    ],
  });

  const keys = store.registryKeys();
  const scopeIdHex = scopeIdHexOfSnapshot(store.session.snapshot().snapshotBlobBytes);

  let lastRootId = null;

  const attachRoot = (componentIdHex) => {
    execStep({
      kind: "attachComponent",
      componentIdHex,
      target: { kind: "scopeRoot" },
      before: lastRootId
        ? { kind: "component", componentIdHex: lastRootId }
        : { kind: "start" },
      after: { kind: "end" },
    });
    lastRootId = componentIdHex;
  };

  const attachToSlot = (componentIdHex, parentIdHex, slot, beforeIdHex = null) => {
    execStep({
      kind: "attachComponent",
      componentIdHex,
      target: { kind: "slot", parentIdHex, slot },
      before: beforeIdHex
        ? { kind: "component", componentIdHex: beforeIdHex }
        : { kind: "start" },
      after: { kind: "end" },
    });
  };

  const createBlock = (
    typeId,
    initialFields = [],
    references = [],
    schemaVersion = 1,
  ) => {
    const def = resolveDefinition(keys, typeId, schemaVersion);
    const result = execStep({
      kind: "createComponent",
      definition: def,
      initialFields,
      references,
    });
    const comp = result.created.find((entry) => entry.kind === "component");
    if (!comp) {
      throw new Error(`Failed to create component ${typeId}@${schemaVersion}`);
    }
    const textIds = result.created
      .filter((entry) => entry.kind === "text")
      .map((entry) => entry.idHex);
    return { componentId: comp.idHex, textIds };
  };

  const seedText = (textIdHex, text) => {
    execStep({
      kind: "insertText",
      textIdHex,
      scalarIndex: 0,
      text,
    });
  };

  // 1. core.heading (H1)
  const titleHeading = createBlock("core.heading", [["level", Cbor.int(1)]]);
  attachRoot(titleHeading.componentId);
  seedText(titleHeading.textIds[0], "Arca-9 React Block Library Studio");

  // Editable intro core.paragraph
  const introPara = createBlock("core.paragraph");
  attachRoot(introPara.componentId);
  seedText(
    introPara.textIds[0],
    "Live two-replica WASM convergence across all 24 official catalog blocks and custom 131 Irrumpe extensions.",
  );

  // 2. core.toc
  const toc = createBlock("core.toc");
  attachRoot(toc.componentId);

  // Section: Rich Text (H2)
  const richHeading = createBlock("core.heading", [["level", Cbor.int(2)]]);
  attachRoot(richHeading.componentId);
  seedText(richHeading.textIds[0], "Rich Text: 14 Marks & 4 Inline Atoms");

  // 3. core.paragraph exercising all 14 official marks
  const marksPara = createBlock("core.paragraph", [
    ["line_height", Cbor.text("1.5")],
    ["text_align", Cbor.text("left")],
  ]);
  attachRoot(marksPara.componentId);
  const marksText =
    "Bold Italic Under Strike Code Kbd Sub Sup High Color Bg Size Serif Arca-9";
  seedText(marksPara.textIds[0], marksText);
  const marksTextId = marksPara.textIds[0];
  execTx([
    { kind: "setMark", textIdHex: marksTextId, startScalar: 0, endScalar: 4, key: "core.bold", value: Cbor.bool(true), boundaryMode: "Expanding" },
    { kind: "setMark", textIdHex: marksTextId, startScalar: 5, endScalar: 11, key: "core.italic", value: Cbor.bool(true), boundaryMode: "Expanding" },
    { kind: "setMark", textIdHex: marksTextId, startScalar: 12, endScalar: 17, key: "core.underline", value: Cbor.bool(true), boundaryMode: "Expanding" },
    { kind: "setMark", textIdHex: marksTextId, startScalar: 18, endScalar: 24, key: "core.strikethrough", value: Cbor.bool(true), boundaryMode: "Expanding" },
    { kind: "setMark", textIdHex: marksTextId, startScalar: 25, endScalar: 29, key: "core.code", value: Cbor.bool(true), boundaryMode: "Fixed" },
    { kind: "setMark", textIdHex: marksTextId, startScalar: 30, endScalar: 33, key: "core.kbd", value: Cbor.bool(true), boundaryMode: "Fixed" },
    { kind: "setMark", textIdHex: marksTextId, startScalar: 34, endScalar: 37, key: "core.subscript", value: Cbor.bool(true), boundaryMode: "Fixed" },
    { kind: "setMark", textIdHex: marksTextId, startScalar: 38, endScalar: 41, key: "core.superscript", value: Cbor.bool(true), boundaryMode: "Fixed" },
    { kind: "setMark", textIdHex: marksTextId, startScalar: 42, endScalar: 46, key: "core.highlight", value: Cbor.bool(true), boundaryMode: "Expanding" },
    { kind: "setMark", textIdHex: marksTextId, startScalar: 47, endScalar: 52, key: "core.color", value: Cbor.text("#b91c1c"), boundaryMode: "Expanding" },
    { kind: "setMark", textIdHex: marksTextId, startScalar: 53, endScalar: 55, key: "core.background-color", value: Cbor.text("#dbeafe"), boundaryMode: "Expanding" },
    { kind: "setMark", textIdHex: marksTextId, startScalar: 56, endScalar: 60, key: "core.font-size", value: Cbor.text("18px"), boundaryMode: "Expanding" },
    { kind: "setMark", textIdHex: marksTextId, startScalar: 61, endScalar: 66, key: "core.font-family", value: Cbor.text("Georgia, serif"), boundaryMode: "Expanding" },
    {
      kind: "setMark",
      textIdHex: marksTextId,
      startScalar: 67,
      endScalar: scalarLen(marksText),
      key: "core.link",
      value: Cbor.map([[Cbor.text("url"), Cbor.text("https://arca9.dev")]]),
      boundaryMode: "Fixed",
    },
  ]);

  // Paragraph exercising all 4 U+FFFC inline atoms
  const inlinesPara = createBlock("core.paragraph");
  attachRoot(inlinesPara.componentId);
  const inlinesTextId = inlinesPara.textIds[0];
  const p0 = "Reviewed by ";
  const p1 = " on ";
  const p2 = " verifying ";
  const p3 = " with parity note ";
  const idxMention = scalarLen(p0);
  const idxDate = idxMention + 1 + scalarLen(p1);
  const idxEq = idxDate + 1 + scalarLen(p2);
  const idxFn = idxEq + 1 + scalarLen(p3);
  execStep({ kind: "insertText", textIdHex: inlinesTextId, scalarIndex: 0, text: p0 });
  execStep(insertInlineStep(inlinesTextId, idxMention, "core.mention", mentionValue("user:ada", "Ada")));
  execStep({ kind: "insertText", textIdHex: inlinesTextId, scalarIndex: idxMention + 1, text: p1 });
  execStep(insertInlineStep(inlinesTextId, idxDate, "core.date", dateValue("2026-11-30")));
  execStep({ kind: "insertText", textIdHex: inlinesTextId, scalarIndex: idxDate + 1, text: p2 });
  execStep(insertInlineStep(inlinesTextId, idxEq, "core.inline-equation", inlineEquationValue("H(A) = H(B)")));
  execStep({ kind: "insertText", textIdHex: inlinesTextId, scalarIndex: idxEq + 1, text: p3 });
  execStep(insertInlineStep(inlinesTextId, idxFn, "core.footnote-reference", footnoteReferenceValue("parity")));

  // Section: Flat Lists & Containers (H2 + H3)
  const listsHeading = createBlock("core.heading", [["level", Cbor.int(2)]]);
  attachRoot(listsHeading.componentId);
  seedText(listsHeading.textIds[0], "Flat Lists (L1-L3) & Containers");

  const listSubHeading = createBlock("core.heading", [["level", Cbor.int(3)]]);
  attachRoot(listSubHeading.componentId);
  seedText(listSubHeading.textIds[0], "Bulleted, Nested Ordered & Interactive Tasks");

  const bulletA = createBlock("core.paragraph", [
    ["indent", Cbor.int(0)],
    ["list_style", Cbor.text("disc")],
    ["list_type", Cbor.text("bulleted")],
  ]);
  attachRoot(bulletA.componentId);
  seedText(
    bulletA.textIds[0],
    "Per-block useSyncExternalStore isolation yields zero sibling re-renders.",
  );

  const num1 = createBlock("core.paragraph", [
    ["indent", Cbor.int(0)],
    ["list_id", Cbor.text("roadmap")],
    ["list_type", Cbor.text("numbered")],
  ]);
  attachRoot(num1.componentId);
  seedText(num1.textIds[0], "Convergent causal DAG across embedded WASM and thin clients");

  const num1a = createBlock("core.paragraph", [
    ["indent", Cbor.int(1)],
    ["list_id", Cbor.text("roadmap")],
    ["list_style", Cbor.text("lower-alpha")],
    ["list_type", Cbor.text("numbered")],
  ]);
  attachRoot(num1a.componentId);
  seedText(num1a.textIds[0], "Level-2 nested ordered item (lower-alpha)");

  const num1ai = createBlock("core.paragraph", [
    ["indent", Cbor.int(2)],
    ["list_id", Cbor.text("roadmap")],
    ["list_style", Cbor.text("lower-roman")],
    ["list_type", Cbor.text("numbered")],
  ]);
  attachRoot(num1ai.componentId);
  seedText(num1ai.textIds[0], "Level-3 nested ordered item (lower-roman, oracle-verified)");

  const task1 = createBlock("core.paragraph", [
    ["checked", Cbor.bool(false)],
    ["list_id", Cbor.text("checklist")],
    ["list_type", Cbor.text("task")],
  ]);
  attachRoot(task1.componentId);
  seedText(
    task1.textIds[0],
    "Toggle this task checkbox in Replica A to replicate SetField live to Replica B",
  );

  const task2 = createBlock("core.paragraph", [
    ["checked", Cbor.bool(true)],
    ["list_id", Cbor.text("checklist")],
    ["list_type", Cbor.text("task")],
  ]);
  attachRoot(task2.componentId);
  seedText(task2.textIds[0], "All 24 official catalog blocks rendered with zero Plate/Slate dependencies");

  // 4. core.blockquote
  const quote = createBlock("core.blockquote");
  attachRoot(quote.componentId);
  const quotePara = createBlock("core.paragraph");
  attachToSlot(quotePara.componentId, quote.componentId, "content");
  seedText(
    quotePara.textIds[0],
    "Providers store bytes and identity records; the Arca-9 runtime owns collaborative document semantics.",
  );

  // 5. core.callout
  const callout = createBlock("core.callout", [
    ["background_color", Cbor.text("#ecfdf5")],
    ["icon", Cbor.text("✨")],
    ["variant", Cbor.text("tip")],
  ]);
  attachRoot(callout.componentId);
  const calloutPara = createBlock("core.paragraph");
  attachToSlot(calloutPara.componentId, callout.componentId, "content");
  seedText(
    calloutPara.textIds[0],
    "Edit any paragraph in Replica A and watch Replica B converge with identical KernelStateHash.",
  );

  // 6. core.details (local-only open toggle via ArcaBlockLocalState)
  const details = createBlock("core.details");
  attachRoot(details.componentId);
  const detailsSummary = createBlock("core.paragraph");
  attachToSlot(detailsSummary.componentId, details.componentId, "summary");
  seedText(
    detailsSummary.textIds[0],
    "Local-only disclosure toggle (ADR-0023: never mutates CRDT state)",
  );
  const detailsContent = createBlock("core.paragraph");
  attachToSlot(detailsContent.componentId, details.componentId, "content");
  seedText(
    detailsContent.textIds[0],
    "Opening or closing this block in Replica A leaves Replica B unchanged and keeps stateHashHex byte-identical.",
  );

  // 7 & 8. core.column-group + core.column
  const colGroup = createBlock("core.column-group");
  attachRoot(colGroup.componentId);
  const colLeft = createBlock("core.column", [["width", Cbor.text("45%")]]);
  const colRight = createBlock("core.column", [["width", Cbor.text("55%")]]);
  attachToSlot(colLeft.componentId, colGroup.componentId, "columns");
  attachToSlot(colRight.componentId, colGroup.componentId, "columns", colLeft.componentId);

  const colLeftPara = createBlock("core.paragraph");
  attachToSlot(colLeftPara.componentId, colLeft.componentId, "content");
  seedText(colLeftPara.textIds[0], "Left Column (45%): Local-first Rust WASM core.");

  const colRightPara = createBlock("core.paragraph");
  attachToSlot(colRightPara.componentId, colRight.componentId, "content");
  seedText(
    colRightPara.textIds[0],
    "Right Column (55%): Unified ArcaBlockDataSource supports thin clients and SSR.",
  );

  // 9. core.code-block
  const codeBlock = createBlock("core.code-block", [
    ["language", Cbor.text("typescript")],
  ]);
  attachRoot(codeBlock.componentId);
  seedText(
    codeBlock.textIds[0],
    'const registry = ArcaBlockRendererRegistry.standard.clone();\nregistry.register("irrumpe.mention-card", (ctx) => renderCard(ctx), 1);',
  );

  // 10. core.equation
  const equation = createBlock("core.equation");
  attachRoot(equation.componentId);
  seedText(
    equation.textIds[0],
    "\\forall \\pi \\in S_n,\\quad \\text{Hash}(R_A(\\pi)) = \\text{Hash}(R_B(\\pi))",
  );

  // 11. core.horizontal-rule
  const hr = createBlock("core.horizontal-rule");
  attachRoot(hr.componentId);

  // Section: Media, Excalidraw & Structured Data (H2)
  const mediaHeading = createBlock("core.heading", [["level", Cbor.int(2)]]);
  attachRoot(mediaHeading.componentId);
  seedText(mediaHeading.textIds[0], "Media, Excalidraw Canvas & Structured Data");

  // 12..16. core.image, core.video, core.audio, core.file, core.media-embed
  const makeBlobMap = (seedByte, byteLength, mediaType) =>
    Cbor.map([
      [Cbor.text("byte_length"), Cbor.int(byteLength)],
      [Cbor.text("media_type"), Cbor.text(mediaType)],
      [Cbor.text("sha256"), Cbor.bytes(new Uint8Array(32).fill(seedByte))],
    ]);

  const image = createBlock("core.image", [
    ["align", Cbor.text("center")],
    ["blob", makeBlobMap(0xa1, 2560, "image/svg+xml")],
    ["provider", Cbor.text("Arca-9 Architecture")],
    ["width", Cbor.text("480")],
  ]);
  attachRoot(image.componentId);
  seedText(image.textIds[0], "Figure 1 — Deterministic causal DAG architecture");

  const video = createBlock("core.video", [
    ["align", Cbor.text("center")],
    ["blob", makeBlobMap(0xb2, 4_820_992, "video/mp4")],
    ["provider", Cbor.text("Arca-9 Studio")],
    ["width", Cbor.text("420")],
  ]);
  attachRoot(video.componentId);
  seedText(video.textIds[0], "Multi-block collaborative editing walkthrough");

  const audio = createBlock("core.audio", [
    ["align", Cbor.text("left")],
    ["blob", makeBlobMap(0xc3, 1_245_184, "audio/mpeg")],
    ["provider", Cbor.text("Audio Note")],
  ]);
  attachRoot(audio.componentId);
  seedText(audio.textIds[0], "Audio note: ADR-0023 catalog parity");

  const file = createBlock("core.file", [
    ["align", Cbor.text("left")],
    ["blob", makeBlobMap(0xd4, 318_464, "application/pdf")],
    ["name", Cbor.text("Arca9-Native-ABI-1.2.pdf")],
  ]);
  attachRoot(file.componentId);
  seedText(file.textIds[0], "Normative ABI 1.2 contract specification");

  const embed = createBlock("core.media-embed", [
    ["provider", Cbor.text("Arca-9 Inspector")],
    ["source_kind", Cbor.text("url")],
    ["url", Cbor.text("http://127.0.0.1:4173/#protocol-inspector")],
  ]);
  attachRoot(embed.componentId);
  seedText(embed.textIds[0], "Interactive protocol inspector embed");

  // 17. core.excalidraw (multiple shapes, arrows, text, freedraw)
  const excalidraw = createBlock("core.excalidraw", [
    [
      "app_state",
      Cbor.map([[Cbor.text("viewBackgroundColor"), Cbor.text("#f8fafc")]]),
    ],
  ]);
  attachRoot(excalidraw.componentId);
  const excalidrawElements = [
    [
      "el-client-a",
      {
        id: "el-client-a",
        type: "rectangle",
        x: 14,
        y: 20,
        width: 110,
        height: 54,
        index: "a0",
        strokeColor: "#2563eb",
        backgroundColor: "#dbeafe",
      },
    ],
    [
      "el-relay",
      {
        id: "el-relay",
        type: "ellipse",
        x: 164,
        y: 20,
        width: 92,
        height: 54,
        index: "a1",
        strokeColor: "#15803d",
        backgroundColor: "#dcfce7",
      },
    ],
    [
      "el-client-b",
      {
        id: "el-client-b",
        type: "diamond",
        x: 292,
        y: 20,
        width: 88,
        height: 54,
        index: "a2",
        strokeColor: "#7e22ce",
        backgroundColor: "#f3e8ff",
      },
    ],
    [
      "el-arrow-1",
      {
        id: "el-arrow-1",
        type: "arrow",
        x: 126,
        y: 47,
        width: 34,
        height: 10,
        index: "a3",
        strokeColor: "#0f172a",
        points: [
          [0, 0],
          [34, 0],
        ],
      },
    ],
    [
      "el-arrow-2",
      {
        id: "el-arrow-2",
        type: "arrow",
        x: 258,
        y: 47,
        width: 30,
        height: 10,
        index: "a4",
        strokeColor: "#0f172a",
        points: [
          [0, 0],
          [30, 0],
        ],
      },
    ],
    [
      "el-label",
      {
        id: "el-label",
        type: "text",
        x: 52,
        y: 92,
        width: 270,
        height: 20,
        index: "a5",
        fontSize: 14,
        strokeColor: "#334155",
        text: "Replica A  ->  Sync  ->  Replica B",
      },
    ],
    [
      "el-sketch",
      {
        id: "el-sketch",
        type: "freedraw",
        x: 148,
        y: 116,
        width: 84,
        height: 24,
        index: "a6",
        strokeColor: "#ea580c",
        points: [
          [0, 8],
          [24, 0],
          [52, 14],
          [84, 4],
        ],
      },
    ],
  ];
  execTx(
    excalidrawElements.map(([key, payload]) => ({
      kind: "setField",
      componentIdHex: excalidraw.componentId,
      field: "elements",
      key,
      value: { kind: "set", value: manifestJsonToCborValue(payload) },
    })),
  );

  // 18, 19, 20. core.table + core.table-column + core.table-row (M1-M3 merged header)
  const table = createBlock("core.table", [["margin_left", Cbor.text("4")]]);
  attachRoot(table.componentId);

  const tc1 = createBlock("core.table-column", [["width", Cbor.text("140")]]);
  const tc2 = createBlock("core.table-column", [["width", Cbor.text("140")]]);
  const tc3 = createBlock("core.table-column", [["width", Cbor.text("120")]]);
  attachToSlot(tc1.componentId, table.componentId, "columns");
  attachToSlot(tc2.componentId, table.componentId, "columns", tc1.componentId);
  attachToSlot(tc3.componentId, table.componentId, "columns", tc2.componentId);

  const tr1 = createBlock("core.table-row", [["height", Cbor.text("36")]]);
  const tr2 = createBlock("core.table-row", [["height", Cbor.text("36")]]);
  attachToSlot(tr1.componentId, table.componentId, "rows");
  attachToSlot(tr2.componentId, table.componentId, "rows", tr1.componentId);

  execTx([
    {
      kind: "setField",
      componentIdHex: tr1.componentId,
      field: "cell_attributes",
      key: tc1.componentId,
      value: {
        kind: "set",
        value: manifestJsonToCborValue({
          background: "#eef2ff",
          col_span: 2,
          header: true,
          row_span: 2,
        }),
      },
    },
    {
      kind: "setField",
      componentIdHex: tr1.componentId,
      field: "cell_attributes",
      key: tc3.componentId,
      value: {
        kind: "set",
        value: manifestJsonToCborValue({ header: true }),
      },
    },
  ]);

  const cellMerged = createBlock("core.paragraph");
  attachToSlot(cellMerged.componentId, tr1.componentId, `cell:${tc1.componentId}`);
  seedText(cellMerged.textIds[0], "Merged 2×2 Header (M1-M3)");

  const cellR1C3 = createBlock("core.paragraph");
  attachToSlot(cellR1C3.componentId, tr1.componentId, `cell:${tc3.componentId}`);
  seedText(cellR1C3.textIds[0], "Parity");

  const cellR2C3 = createBlock("core.paragraph");
  attachToSlot(cellR2C3.componentId, tr2.componentId, `cell:${tc3.componentId}`);
  seedText(cellR2C3.textIds[0], "100%");

  // 21, 22, 23. core.dataset + core.table-view + core.chart-view (positive, zero, negative bars)
  const dsResult = execStep(
    createDatasetStep(keys, [
      { fieldId: "milestone", fieldType: "Text" },
      { fieldId: "delta", fieldType: "Int" },
    ]),
  );
  const datasetId = dsResult.created.find((c) => c.kind === "component")?.idHex;
  if (!datasetId) {
    throw new Error("Expected created core.dataset component id");
  }
  attachRoot(datasetId);

  execTx([
    setDatasetCellStep(datasetId, "r1", "milestone", { kind: "text", value: "Text Blocks" }),
    setDatasetCellStep(datasetId, "r1", "delta", { kind: "int", value: 7 }),
    setDatasetCellStep(datasetId, "r2", "milestone", { kind: "text", value: "Containers" }),
    setDatasetCellStep(datasetId, "r2", "delta", { kind: "int", value: 5 }),
    setDatasetCellStep(datasetId, "r3", "milestone", { kind: "text", value: "Sibling Rerenders" }),
    setDatasetCellStep(datasetId, "r3", "delta", { kind: "int", value: 0 }),
    setDatasetCellStep(datasetId, "r4", "milestone", { kind: "text", value: "Legacy Debt" }),
    setDatasetCellStep(datasetId, "r4", "delta", { kind: "int", value: -4 }),
    setDatasetCellStep(datasetId, "r5", "milestone", { kind: "text", value: "Media & Data" }),
    setDatasetCellStep(datasetId, "r5", "delta", { kind: "int", value: 12 }),
  ]);

  const tvResult = execStep(createTableViewStep(keys, scopeIdHex, datasetId));
  const tableViewId = tvResult.created.find((c) => c.kind === "component")?.idHex;
  if (!tableViewId) {
    throw new Error("Expected created core.table-view component id");
  }
  attachRoot(tableViewId);

  const cvResult = execStep(
    createChartViewStep(keys, scopeIdHex, datasetId, "milestone", "delta"),
  );
  const chartViewId = cvResult.created.find((c) => c.kind === "component")?.idHex;
  if (!chartViewId) {
    throw new Error("Expected created core.chart-view component id");
  }
  attachRoot(chartViewId);

  // Section: Custom 131 Irrumpe Blocks (H2)
  const customHeading = createBlock("core.heading", [["level", Cbor.int(2)]]);
  attachRoot(customHeading.componentId);
  seedText(customHeading.textIds[0], "Custom 131 Irrumpe Extensions");

  const gallery = createBlock("irrumpe.gallery", [
    [
      "items",
      manifestJsonToCborValue([
        {
          accent: "#2563eb",
          badge: "ISO",
          caption: "Per-Block Isolation",
          subtitle: "0 sibling re-renders",
        },
        {
          accent: "#0d9488",
          badge: "WASM",
          caption: "Local-First Sync",
          subtitle: "Deterministic CBOR DAG",
        },
        {
          accent: "#7c3aed",
          badge: "131",
          caption: "Custom Registry",
          subtitle: "Zero core enum edits",
        },
      ]),
    ],
    ["layout", Cbor.text("grid")],
    ["title", Cbor.text("Irrumpe Studio Visual Gallery")],
  ]);
  attachRoot(gallery.componentId);

  const mentionCard = createBlock("irrumpe.mention-card", [
    ["kind", Cbor.text("ADR-0023")],
    ["ref", Cbor.text("adrs/0023-block-catalog-and-data-model-parity.md")],
    [
      "subtitle",
      Cbor.text(
        "24 official definitions + custom 131 registry extensibility with recursive child slots.",
      ),
    ],
    ["title", Cbor.text("Block Catalog & Data Model Parity")],
  ]);
  attachRoot(mentionCard.componentId);

  // Populate recursive child slot `notes` inside irrumpe.mention-card@1
  const mentionCardNote = createBlock("core.paragraph");
  attachToSlot(mentionCardNote.componentId, mentionCard.componentId, "notes");
  seedText(
    mentionCardNote.textIds[0],
    "Recursive slot child inside irrumpe.mention-card@1: editable inline and converged identically across peers.",
  );

  // 24. core.footnote-definition
  const footnote = createBlock("core.footnote-definition", [
    ["identifier", Cbor.text("parity")],
  ]);
  attachRoot(footnote.componentId);
  const footnoteBody = createBlock("core.paragraph");
  attachToSlot(footnoteBody.componentId, footnote.componentId, "content");
  seedText(
    footnoteBody.textIds[0],
    "Verified across all 24 official definitions, 49 golden families, and live two-replica browser convergence.",
  );

  // End seed boundary cleanly so user Undo/Redo only targets interactive edits
  store.closeUndoGroup();

  return Object.freeze({
    ids: Object.freeze({
      titleHeadingId: titleHeading.componentId,
      editableParagraphId: introPara.componentId,
      editableParagraphTextId: introPara.textIds[0],
      marksParagraphId: marksPara.componentId,
      marksTextId,
      inlinesParagraphId: inlinesPara.componentId,
      inlinesTextId,
      firstTaskId: task1.componentId,
      detailsId: details.componentId,
      tableId: table.componentId,
      datasetId,
      tableViewId,
      chartViewId,
      excalidrawId: excalidraw.componentId,
      galleryId: gallery.componentId,
      mentionCardId: mentionCard.componentId,
      mentionCardNoteId: mentionCardNote.componentId,
      footnoteId: footnote.componentId,
    }),
  });
}

/**
 * Clones `baseRegistry` and registers minimalist editorial renderers for
 * `irrumpe.gallery@1` and `irrumpe.mention-card@1` (with recursive `notes` slot).
 */
export function createIrrumpeCustomRegistry(baseRegistry, React) {
  const { createElement } = React;
  const registry = baseRegistry.clone();

  registry.register(
    "irrumpe.gallery",
    (context) => {
      const { block, unstyled } = context;
      const title = readFieldString(block, "title") ?? "Irrumpe Gallery";
      const itemsField = block.fields.get("items");
      const rawItems =
        itemsField &&
        itemsField.kind === "value" &&
        itemsField.isSet &&
        itemsField.value &&
        itemsField.value.kind === "array"
          ? itemsField.value.value
          : [];

      const items = rawItems.map((entry, idx) => ({
        id: idx,
        accent: safeHexAccent(readCborText(entry, "accent", "#2563eb")),
        badge: readCborText(entry, "badge", "ITEM"),
        caption: readCborText(entry, "caption", `Item ${idx + 1}`),
        subtitle: readCborText(entry, "subtitle", ""),
      }));

      return createElement(
        "section",
        {
          "data-arca-block-id": block.id,
          "data-arca-block-type": "irrumpe.gallery",
          "data-arca-schema-version": String(block.schemaVersion),
          style: unstyled
            ? undefined
            : {
                display: "flex",
                flexDirection: "column",
                gap: "10px",
                padding: "12px",
                borderRadius: "var(--arca-radius, 8px)",
                border: "1px solid var(--arca-border, rgba(128, 128, 128, 0.24))",
                background: "var(--arca-surface, rgba(128, 128, 128, 0.06))",
              },
        },
        createElement(
          "div",
          {
            style: unstyled
              ? undefined
              : {
                  display: "flex",
                  alignItems: "center",
                  justifyContent: "space-between",
                  gap: "8px",
                },
          },
          createElement(
            "strong",
            {
              style: unstyled
                ? undefined
                : { fontSize: "14px", fontWeight: 600 },
            },
            title,
          ),
          createElement(
            "span",
            {
              style: unstyled
                ? undefined
                : {
                    fontFamily: "var(--arca-font-mono, monospace)",
                    fontSize: "11px",
                    color: "var(--arca-text-muted, rgba(128, 128, 128, 0.85))",
                    padding: "2px 6px",
                    borderRadius: "999px",
                    border: "1px solid var(--arca-border, rgba(128, 128, 128, 0.24))",
                  },
            },
            "irrumpe.gallery@1",
          ),
        ),
        createElement(
          "div",
          {
            "data-arca-gallery-grid": "true",
            style: unstyled
              ? undefined
              : {
                  display: "grid",
                  gridTemplateColumns: "repeat(auto-fit, minmax(140px, 1fr))",
                  gap: "8px",
                },
          },
          ...items.map((item) =>
            createElement(
              "article",
              {
                key: item.id,
                "data-arca-gallery-item": String(item.id),
                style: unstyled
                  ? undefined
                  : {
                      display: "flex",
                      flexDirection: "column",
                      gap: "4px",
                      padding: "10px",
                      borderRadius: "var(--arca-radius-sm, 5px)",
                      border: `1px solid ${item.accent}40`,
                      background: `${item.accent}12`,
                    },
              },
              createElement(
                "span",
                {
                  style: unstyled
                    ? undefined
                    : {
                        alignSelf: "flex-start",
                        fontFamily: "var(--arca-font-mono, monospace)",
                        fontSize: "10px",
                        fontWeight: 700,
                        letterSpacing: "0.06em",
                        color: item.accent,
                      },
                },
                item.badge,
              ),
              createElement(
                "div",
                {
                  style: unstyled
                    ? undefined
                    : { fontSize: "13px", fontWeight: 600 },
                },
                item.caption,
              ),
              item.subtitle
                ? createElement(
                    "div",
                    {
                      style: unstyled
                        ? undefined
                        : {
                            fontSize: "11px",
                            color: "var(--arca-text-muted, rgba(128, 128, 128, 0.85))",
                          },
                    },
                    item.subtitle,
                  )
                : null,
            ),
          ),
        ),
      );
    },
    1,
  );

  registry.register(
    "irrumpe.mention-card",
    (context) => {
      const { block, actions, unstyled } = context;
      const kind = readFieldString(block, "kind") ?? "REFERENCE";
      const title = readFieldString(block, "title") ?? "Untitled Reference";
      const subtitle = readFieldString(block, "subtitle") ?? "";
      const ref = readFieldString(block, "ref") ?? title;
      const notesSlot = context.renderSlot("notes");

      return createElement(
        "article",
        {
          "data-arca-block-id": block.id,
          "data-arca-block-type": "irrumpe.mention-card",
          "data-arca-schema-version": String(block.schemaVersion),
          style: unstyled
            ? undefined
            : {
                display: "flex",
                flexDirection: "column",
                gap: "8px",
                padding: "12px",
                borderRadius: "var(--arca-radius, 8px)",
                border: "1px solid rgba(79, 70, 229, 0.34)",
                background: "rgba(79, 70, 229, 0.06)",
              },
        },
        createElement(
          "div",
          {
            style: unstyled
              ? undefined
              : {
                  display: "flex",
                  alignItems: "flex-start",
                  justifyContent: "space-between",
                  gap: "10px",
                },
          },
          createElement(
            "div",
            {
              style: unstyled
                ? undefined
                : { display: "flex", flexDirection: "column", gap: "3px" },
            },
            createElement(
              "div",
              {
                style: unstyled
                  ? undefined
                  : { display: "flex", alignItems: "center", gap: "6px", flexWrap: "wrap" },
              },
              createElement(
                "span",
                {
                  style: unstyled
                    ? undefined
                    : {
                        fontFamily: "var(--arca-font-mono, monospace)",
                        fontSize: "10px",
                        fontWeight: 700,
                        letterSpacing: "0.05em",
                        color: "#4f46e5",
                        padding: "2px 6px",
                        borderRadius: "999px",
                        background: "rgba(79, 70, 229, 0.14)",
                      },
                },
                kind.toUpperCase(),
              ),
              createElement(
                "span",
                {
                  style: unstyled
                    ? undefined
                    : {
                        fontFamily: "var(--arca-font-mono, monospace)",
                        fontSize: "11px",
                        color: "var(--arca-text-muted, rgba(128, 128, 128, 0.85))",
                      },
                },
                "irrumpe.mention-card@1",
              ),
            ),
            createElement(
              "div",
              {
                style: unstyled
                  ? undefined
                  : { fontSize: "14px", fontWeight: 600 },
              },
              title,
            ),
            subtitle
              ? createElement(
                  "div",
                  {
                    style: unstyled
                      ? undefined
                      : {
                          fontSize: "12px",
                          color: "var(--arca-text-muted, rgba(128, 128, 128, 0.85))",
                        },
                  },
                  subtitle,
                )
              : null,
          ),
          createElement(
            "button",
            {
              type: "button",
              "data-arca-mention-card-open": "true",
              onClick: () => actions.onActivateMention?.(ref, title),
              style: unstyled
                ? undefined
                : {
                    cursor: "pointer",
                    fontSize: "12px",
                    fontWeight: 600,
                    padding: "5px 10px",
                    borderRadius: "6px",
                    border: "1px solid rgba(79, 70, 229, 0.4)",
                    background: "rgba(79, 70, 229, 0.12)",
                    color: "inherit",
                    whiteSpace: "nowrap",
                  },
            },
            "Inspect Ref ↗",
          ),
        ),
        notesSlot
          ? createElement(
              "div",
              {
                "data-arca-mention-card-notes": "true",
                style: unstyled
                  ? undefined
                  : {
                      paddingTop: "8px",
                      borderTop: "1px dashed var(--arca-border, rgba(128, 128, 128, 0.28))",
                    },
              },
              notesSlot,
            )
          : null,
      );
    },
    1,
  );

  return registry;
}
