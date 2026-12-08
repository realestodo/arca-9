// apps/Arca9SectionHarness/seed.mjs
// PURE ESM. No imports, no node:* modules, no DOM access at module scope. Loaded by the page, by run.mjs and by lib/helpers.mjs.

export const SECTION_TYPE_ID = "com.irrumpe.section";
export const ATOM_CHAR = "￼"; // the visible-text placeholder of one inline atom

// Same 20 definitions as the spike's SECTION_CONTENT_ALLOWED (SPIKE/lib/arca.ts:69-90).
export const SECTION_CONTENT_ALLOWED = Object.freeze([
  "core.audio", "core.blockquote", "core.callout", "core.chart-view", "core.code-block",
  "core.column-group", "core.details", "core.equation", "core.excalidraw", "core.file",
  "core.footnote-definition", "core.heading", "core.horizontal-rule", "core.image",
  "core.media-embed", "core.paragraph", "core.table", "core.table-view", "core.toc", "core.video",
]);

// Same commands as the spike (SPIKE/lib/arca.ts:92-100).
const STD_COMMANDS = Object.freeze([
  { name: "create", runtime_command: "CreateComponent", atomic: true },
  { name: "attach", runtime_command: "AttachComponent", atomic: true },
  { name: "move", runtime_command: "MoveComponent", atomic: true },
  { name: "detach", runtime_command: "DetachComponent", atomic: true },
  { name: "tombstone", runtime_command: "TombstoneComponent", atomic: true },
  { name: "restore", runtime_command: "RestoreComponent", atomic: true },
  { name: "set_field", runtime_command: "SetField", atomic: true },
]);

// The manifest proven in the spike with default options (SPIKE/lib/arca.ts:112-156): section_key immutable,
// title and description value fields, one slot "content", root_placeable true.
export const SECTION_MANIFEST = Object.freeze({
  manifest_format: 1,
  type_id: SECTION_TYPE_ID,
  schema_version: 1,
  state_profile: "core.generic.v1",
  fields: {
    section_key: { kind: "profile_state", state_class: "replicated", required: true, immutable: true, value_schema: { type: "text", max_bytes: 64 } },
    title: { kind: "profile_state", state_class: "replicated", required: true, immutable: false, value_schema: { type: "text", max_bytes: 256 } },
    description: { kind: "profile_state", state_class: "replicated", required: false, immutable: false, value_schema: { type: "text", max_bytes: 1024 } },
  },
  slots: {
    content: {
      allowed_definitions: SECTION_CONTENT_ALLOWED.map((typeId) => ({ type_id: typeId, schema_version: 1 })),
      min: 0,
      max: null,
    },
  },
  commands: STD_COMMANDS,
  anchors: [],
  capabilities: ["core.container"],
  root_placeable: true,
  migration_policy: "explicit_only",
});

export function scalarLength(text) {
  return Array.from(text).length;
}

// The seed: the table of section 3 of the flows order, verbatim (ruling 2). Every block is a child of the section's `content` slot.
// `label` is the name the flows order uses (C1..P4); it is NOT a block id. Offsets are UTF-16 = scalar (all seed text is BMP).
// `atoms` are inserted AFTER the block text is in place (offset in the base `text`); `marks` are applied after that. `word` is only a typo guard:
// seedDocument() throws when text.slice(start, end) !== word.
export const SEED = Object.freeze([
  Object.freeze({
    key: "context",
    title: "Contexto",
    description: "Antecedentes del encargo y situación de partida.",
    blocks: Object.freeze([
      { label: "C1", kind: "paragraph", text: "Alpha block one" },
      { label: "C2", kind: "paragraph", text: "Bravo block two" },
      { label: "C3", kind: "paragraph", text: "Charlie block three" },
      { label: "R1", kind: "paragraph", text: "Hotel block eight", marks: [{ key: "core.bold", start: 6, end: 11, word: "block", boundary: "Expanding" }] },
      { label: "R2", kind: "heading", level: 2, text: "India  nine", atoms: [{ kind: "core.mention", offset: 6, ref: "user:ana", label: "Ana" }] },
      { label: "R3", kind: "paragraph", text: "Juliet block ten", listType: "bulleted" },
      { label: "C4", kind: "paragraph", text: "Delta block four" },
    ]),
  }),
  Object.freeze({
    key: "brand_core",
    title: "Esencia de marca",
    description: "Principios, tono y ejemplos de la identidad verbal.",
    blocks: Object.freeze([
      { label: "B1", kind: "paragraph", text: "Echo block five" },
      { label: "B2", kind: "heading", level: 2, text: "Foxtrot heading" },
      { label: "B3", kind: "paragraph", text: "Golf block seven" },
      { label: "S", kind: "paragraph", text: "" },
    ]),
  }),
  Object.freeze({
    key: "product",
    title: "Producto",
    description: "Lanzamiento, ediciones y responsables de la campaña.",
    blocks: Object.freeze([
      { label: "P1", kind: "paragraph", text: "Kilo block eleven" },
      { label: "P2", kind: "paragraph", text: "Lima block twelve" },
      { label: "P3", kind: "paragraph", text: "Mike block thirteen" },
      {
        label: "P4", kind: "paragraph", text: "Write us, call us, click js, read docs.",
        marks: [
          { key: "core.link", start: 0, end: 8, word: "Write us", url: "mailto:ana@example.com", boundary: "Fixed" },
          { key: "core.link", start: 10, end: 17, word: "call us", url: "tel:+56912345678", boundary: "Fixed" },
          { key: "core.link", start: 19, end: 27, word: "click js", url: "javascript:alert(1)", boundary: "Fixed" },
          { key: "core.link", start: 29, end: 38, word: "read docs", url: "https://example.com/docs", boundary: "Fixed" },
        ],
      },
    ]),
  }),
]);

// Visible text of a seed block as tree() reports it: every atom of the block adds ATOM_CHAR at its offset.
export function seedVisibleText(spec) {
  let out = spec.text;
  let shift = 0;
  for (const atom of [...(spec.atoms ?? [])].sort((a, b) => a.offset - b.offset)) {
    out = out.slice(0, atom.offset + shift) + ATOM_CHAR + out.slice(atom.offset + shift);
    shift += 1;
  }
  return out;
}

// Host menu items. The ids are what flows and the menus use: [data-harness-item="<id>"].
export const SLASH_ITEMS = Object.freeze([
  { id: "paragraph", label: "Párrafo", keywords: "text p", spec: { kind: "paragraph" } },
  { id: "heading-1", label: "Título 1", keywords: "h1 title", spec: { kind: "heading", level: 1 } },
  { id: "heading-2", label: "Título 2", keywords: "h2 subtitle", spec: { kind: "heading", level: 2 } },
  { id: "heading-3", label: "Título 3", keywords: "h3", spec: { kind: "heading", level: 3 } },
  { id: "bulleted-list", label: "Lista con viñetas", keywords: "ul bullet", spec: { kind: "bulleted-list" } },
  { id: "numbered-list", label: "Lista numerada", keywords: "ol ordered", spec: { kind: "numbered-list" } },
  { id: "task-list", label: "Lista de tareas", keywords: "todo checkbox", spec: { kind: "task-list", checked: false } },
  { id: "blockquote", label: "Cita", keywords: "quote", spec: { kind: "blockquote" } },
  { id: "callout", label: "Llamada", keywords: "note info alert", spec: { kind: "callout", icon: "\u{1F4A1}", variant: "info" } },
  { id: "details", label: "Desplegable", keywords: "toggle collapse accordion", spec: { kind: "details" } },
  { id: "code-block", label: "Bloque de código", keywords: "code pre snippet", spec: { kind: "code-block", language: "typescript" } },
  { id: "column-group", label: "Dos columnas", keywords: "columns layout grid", spec: { kind: "column-group", columnCount: 2 } },
  { id: "table", label: "Tabla 3x3", keywords: "table grid rows", spec: { kind: "table", rows: 3, columns: 3, headerRow: true } },
  { id: "horizontal-rule", label: "Separador", keywords: "hr rule line", spec: { kind: "horizontal-rule" } },
  { id: "equation", label: "Ecuación", keywords: "math tex latex", spec: { kind: "equation" } },
  { id: "toc", label: "Índice", keywords: "toc outline", spec: { kind: "toc" } },
]);

// "@an" matches Ana Torres and Andrés Molina and not Carla Núñez.
export const MENTION_PEOPLE = Object.freeze([
  { ref: "user:ana", label: "Ana Torres", role: "Dirección creativa" },
  { ref: "user:andres", label: "Andrés Molina", role: "Estrategia" },
  { ref: "user:carla", label: "Carla Núñez", role: "Producción" },
]);

const tick = () => new Promise((resolve) => setTimeout(resolve, 0));

// A view of `store` in which every transaction is NON-undoable, so that seeding leaves an empty undo stack.
// ArcaEmbeddedBlockDataSource.runAtomicTransaction calls store.beginTransaction(true)
// (ARCA/connectors/react/src/blocks/data_source.ts:1220); this wrapper turns that into beginTransaction(false).
// The member list is the ArcaEmbeddedStoreLike interface (data_source.ts:240-273); `subscribe`, `subscribePatches` and `getSnapshot`
// are arrow properties of ArcaReactStore (ARCA/connectors/react/src/index.tsx:259-270), so passing them unbound is safe.
function makeNonUndoableStore(store) {
  return {
    subscribe: store.subscribe,
    subscribePatches: store.subscribePatches,
    getSnapshot: store.getSnapshot,
    rootChildren: () => store.rootChildren(),
    readComponent: (id) => store.readComponent(id),
    readChildren: (target) => store.readChildren(target),
    readText: (id) => store.readText(id),
    readCommentIds: () => store.readCommentIds(),
    readComment: (id) => store.readComment(id),
    registryKeys: () => store.registryKeys(),
    beginTransaction: () => store.beginTransaction(false),
    executeHostCommand: (handle, command) => store.executeHostCommand(handle, command),
    commitTransaction: (handle) => store.commitTransaction(handle),
    abortTransaction: (handle) => store.abortTransaction(handle),
    transactHostCommand: (_undoable, command) => store.transactHostCommand(false, command),
    replaceUtf16Range: (textId, start, deleteLen, text) => store.replaceUtf16Range(textId, start, deleteLen, text),
    canUndo: () => store.canUndo(),
    canRedo: () => store.canRedo(),
    undoSession: () => store.undoSession(),
    redoSession: () => store.redoSession(),
    closeUndoGroup: () => store.closeUndoGroup(),
  };
}

function createSpecFor(spec) {
  if (spec.kind === "heading") return { kind: "heading", level: spec.level, text: spec.text };
  if (spec.kind !== "paragraph") throw new Error(`seed: unsupported block kind ${spec.kind}`);
  if (spec.listType === "bulleted") return { kind: "bulleted-list", text: spec.text }; // a core.paragraph with list_type "bulleted"
  if (spec.listType !== undefined) throw new Error(`seed: unsupported list type ${spec.listType}`);
  return { kind: "paragraph", text: spec.text };
}

// Seeds `store` (an ArcaReactStore) with the three sections. `collab` is the namespace of "@arca9/collab/browser",
// `blocks` the namespace of "@arca9/react/blocks". Returns { sectionIds: { [key]: id } }.
export async function seedDocument(store, { collab, blocks, extraParagraphs = 0 }) {
  const { Cbor, encodeHostStep, manifestJsonToCborValue, mentionValue } = collab;
  const exec = (step) => store.transactHostCommand(false, encodeHostStep(step));

  // 1. Register com.irrumpe.section@1 (operation 131), non-undoable. Must be committed before any component of it is created.
  exec({ kind: "appendRegistryDefinitions", definitions: [manifestJsonToCborValue(SECTION_MANIFEST)] });

  const ds = blocks.createArcaEmbeddedBlockDataSource(makeNonUndoableStore(store));
  const sectionIds = {};
  try {
    // 2. The three sections, appended at the end of ScopeRoot in order.
    for (const section of SEED) {
      const created = await ds.createBlock({
        kind: "custom",
        typeId: SECTION_TYPE_ID,
        schemaVersion: 1,
        initialFields: [
          ["section_key", Cbor.text(section.key)],
          ["title", Cbor.text(section.title)],
          ["description", Cbor.text(section.description)],
        ],
      });
      sectionIds[section.key] = created.blockId;
      await tick();
    }

    // 3. Their content, block by block: create with its text, then its atoms, then its marks.
    for (const section of SEED) {
      const placement = { target: { kind: "slot", parentIdHex: sectionIds[section.key], slot: "content" } };
      for (const spec of section.blocks) {
        const created = await ds.createBlock(createSpecFor(spec), placement);
        await tick();
        for (const atom of spec.atoms ?? []) {
          await ds.insertTextInline(created.textId, atom.offset, atom.kind, mentionValue(atom.ref, atom.label));
          await tick();
        }
        for (const mark of spec.marks ?? []) {
          if (spec.text.slice(mark.start, mark.end) !== mark.word) throw new Error(`seed: mark ${mark.key} [${mark.start},${mark.end}) of ${spec.label} is not ${JSON.stringify(mark.word)}`);
          await ds.setTextMark(created.textId, mark.start, mark.end, mark.key, mark.url ?? true, mark.boundary);
          await tick();
        }
      }
    }
    // 4. Optional load for the performance canary (?perfBlocks=N): N plain paragraphs appended to the first section.
    if (extraParagraphs > 0) {
      const placement = { target: { kind: "slot", parentIdHex: sectionIds[SEED[0].key], slot: "content" } };
      for (let i = 0; i < extraParagraphs; i += 1) {
        await ds.createBlock({ kind: "paragraph", text: `Parrafo de carga ${i + 1}: texto de relleno para medir el documento con muchos bloques.` }, placement);
        if (i % 50 === 49) await tick();
      }
    }
  } finally {
    ds.dispose();
  }
  return { sectionIds };
}
