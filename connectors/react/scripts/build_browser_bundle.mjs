import {
  existsSync,
  mkdirSync,
  readdirSync,
  readFileSync,
  writeFileSync,
} from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";
import ts from "typescript";

const __dirname = dirname(fileURLToPath(import.meta.url));
const rootDir = join(__dirname, "..");
const srcPath = join(rootDir, "src", "index.tsx");
const thinSrcPath = join(rootDir, "src", "thin_client.tsx");
const blocksSrcDir = join(rootDir, "src", "blocks");
const distDir = join(rootDir, "dist");
const blocksDistDir = join(distDir, "blocks");

mkdirSync(distDir, { recursive: true });
mkdirSync(blocksDistDir, { recursive: true });

function transpileReactEsm(source, fileName) {
  return ts.transpileModule(source, {
    fileName,
    compilerOptions: {
      target: ts.ScriptTarget.ES2022,
      module: ts.ModuleKind.ES2022,
      jsx: ts.JsxEmit.React,
      strict: true,
    },
  }).outputText;
}

function assertNodeFree(code, label) {
  if (/\brequire\s*\(/.test(code) || /['"]node:[^'"]+['"]/.test(code)) {
    throw new Error(`${label} contains Node-only references`);
  }
}

function assertWasmFree(code, label) {
  if (
    /WebAssembly|collab_wasm|WasmRuntime|@arca9\/collab\/browser|@arcanine\/collab\/browser/.test(
      code,
    )
  ) {
    throw new Error(
      `${label} contains forbidden WASM or browser-bundle references`,
    );
  }
}

function rewriteRelativeBlockImportsToMjs(code) {
  return code.replace(
    /(\bfrom\s+["'])(\.\/[a-zA-Z0-9_./-]+)(["'])/g,
    (match, prefix, specifier, suffix) => {
      if (specifier.endsWith(".mjs") || specifier.endsWith(".js")) {
        return match;
      }
      return `${prefix}${specifier}.mjs${suffix}`;
    },
  );
}

// 1. Emit WASM-free thin_client.mjs
const thinEsm = transpileReactEsm(
  readFileSync(thinSrcPath, "utf8"),
  "thin_client.tsx",
);
assertNodeFree(thinEsm, "connectors/react/dist/thin_client.mjs");
assertWasmFree(thinEsm, "connectors/react/dist/thin_client.mjs");
writeFileSync(join(distDir, "thin_client.mjs"), thinEsm, "utf8");

// 2. Emit WASM-free dist/blocks/*.mjs and dist/blocks.bundle.mjs
if (!existsSync(blocksSrcDir)) {
  throw new Error("connectors/react/src/blocks directory is missing");
}

const blockFiles = readdirSync(blocksSrcDir)
  .filter((name) => name.endsWith(".ts") || name.endsWith(".tsx"))
  .filter((name) => !name.endsWith(".test.ts") && !name.endsWith(".test.tsx"))
  .sort();

for (const fileName of blockFiles) {
  const source = readFileSync(join(blocksSrcDir, fileName), "utf8");
  const transpiled = transpileReactEsm(source, `blocks/${fileName}`);
  const esmCode = rewriteRelativeBlockImportsToMjs(transpiled);
  const outName = fileName.replace(/\.tsx?$/, ".mjs");
  const outLabel = `connectors/react/dist/blocks/${outName}`;
  assertNodeFree(esmCode, outLabel);
  assertWasmFree(esmCode, outLabel);
  writeFileSync(join(blocksDistDir, outName), esmCode, "utf8");
}

const blocksBundleEsm =
  '// Auto-generated WASM-free browser ESM entrypoint for @arca9/react/blocks.\nexport * from "./blocks/index.mjs";\n';
assertNodeFree(blocksBundleEsm, "connectors/react/dist/blocks.bundle.mjs");
assertWasmFree(blocksBundleEsm, "connectors/react/dist/blocks.bundle.mjs");
writeFileSync(join(distDir, "blocks.bundle.mjs"), blocksBundleEsm, "utf8");

// 3. Emit browser.mjs
const transpiled = transpileReactEsm(
  readFileSync(srcPath, "utf8"),
  "index.tsx",
);

const browserEsm = transpiled
  .replace(/from\s+["']@arca9\/collab["']/g, 'from "@arca9/collab/browser"')
  .replace(/from\s+["']\.\/thin_client["']/g, 'from "./thin_client.mjs"')
  .replace(/from\s+["']\.\/blocks(?:\/index)?["']/g, 'from "./blocks.bundle.mjs"');

assertNodeFree(browserEsm, "connectors/react/dist/browser.mjs");
writeFileSync(join(distDir, "browser.mjs"), browserEsm, "utf8");
