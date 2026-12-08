#!/usr/bin/env node
/**
 * Packs @arca9/collab (connectors/typescript) and @arca9/react (connectors/react)
 * into clean release tarballs, validates the Wave 0 Item 13 single-binary WASM
 * and peerDependencies invariants, writes SHA256SUMS.txt, and optionally
 * verifies an isolated offline `npm ci --offline` install (`--verify-install`).
 *
 * Usage:
 *   node tools/pack_js_connectors.mjs [--out-dir <dir>] [--verify-install] [--allow-in-repo]
 */

import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import {
  existsSync,
  mkdirSync,
  mkdtempSync,
  readFileSync,
  rmSync,
  statSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { dirname, isAbsolute, join, relative, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const __dirname = dirname(fileURLToPath(import.meta.url));
const repoRoot = resolve(__dirname, "..");
const tsConnectorDir = join(repoRoot, "connectors", "typescript");
const reactConnectorDir = join(repoRoot, "connectors", "react");

function parseArgs(argv) {
  let outDir = join(tmpdir(), "arca9-tarballs");
  let verifyInstall = false;
  let allowInRepo = false;

  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    if (arg === "--out-dir") {
      const next = argv[i + 1];
      if (!next) {
        throw new Error("--out-dir requires a directory path");
      }
      outDir = resolve(next);
      i += 1;
    } else if (arg.startsWith("--out-dir=")) {
      outDir = resolve(arg.slice("--out-dir=".length));
    } else if (arg === "--verify-install") {
      verifyInstall = true;
    } else if (arg === "--allow-in-repo") {
      allowInRepo = true;
    } else if (arg === "--help" || arg === "-h") {
      console.log(
        "Usage: node tools/pack_js_connectors.mjs [--out-dir <dir>] [--verify-install] [--allow-in-repo]",
      );
      process.exit(0);
    } else {
      throw new Error(`Unknown argument: ${arg}`);
    }
  }

  return { outDir, verifyInstall, allowInRepo };
}

function isPathInside(candidate, parent) {
  const rel = relative(parent, candidate);
  return rel === "" || (!rel.startsWith("..") && !isAbsolute(rel));
}

function sha256Hex(buffer) {
  return createHash("sha256").update(buffer).digest("hex");
}

function runCmd(cmd, args, options = {}) {
  return execFileSync(cmd, args, {
    encoding: "utf8",
    stdio: ["ignore", "pipe", "pipe"],
    ...options,
  });
}

function runCmdBuffer(cmd, args, options = {}) {
  return execFileSync(cmd, args, {
    stdio: ["ignore", "pipe", "pipe"],
    maxBuffer: 128 * 1024 * 1024,
    ...options,
  });
}

function tryToolVersion(candidates, args = ["--version"]) {
  for (const bin of candidates) {
    try {
      const out = runCmd(bin, args).trim();
      if (out.length > 0) {
        return out.split(/\r?\n/)[0];
      }
    } catch {
      // Try next candidate
    }
  }
  return "unavailable";
}

function packPackage(pkgDir, outDir) {
  const stdout = runCmd(
    "npm",
    ["pack", "--pack-destination", outDir, "--json", "--ignore-scripts"],
    { cwd: pkgDir },
  ).trim();
  const parsed = JSON.parse(stdout);
  if (!Array.isArray(parsed) || parsed.length !== 1 || !parsed[0]?.filename) {
    throw new Error(`Unexpected npm pack --json output from ${pkgDir}: ${stdout}`);
  }
  const filename = parsed[0].filename;
  const fullPath = join(outDir, filename);
  if (!existsSync(fullPath)) {
    throw new Error(`Expected packed tarball not found at ${fullPath}`);
  }
  return { filename, fullPath, size: statSync(fullPath).size };
}

function listTarEntries(tgzPath) {
  const raw = runCmd("tar", ["-tzf", tgzPath]);
  return raw
    .split(/\r?\n/)
    .map((line) => line.trim())
    .filter((line) => line.length > 0);
}

function readTarEntryBuffer(tgzPath, entryPath) {
  return runCmdBuffer("tar", ["-xOf", tgzPath, entryPath]);
}

function assertWasmFreeAndNodeFree(sourceText, label) {
  if (/WebAssembly|collab_wasm|WasmRuntime|__arca_web_wasm/.test(sourceText)) {
    throw new Error(`${label} contains forbidden WebAssembly reference`);
  }
  if (/\brequire\s*\(/.test(sourceText) || /['"]node:[^'"]+['"]/.test(sourceText)) {
    throw new Error(`${label} contains forbidden Node.js reference`);
  }
}

function verifyCollabTarball(tgzPath, expectedVersion) {
  const entries = listTarEntries(tgzPath);
  const entrySet = new Set(entries);

  // 1. Exactly ONE .wasm binary at package/dist/collab_wasm_bg.wasm
  const wasmEntries = entries.filter((entry) => entry.endsWith(".wasm"));
  assert.deepEqual(
    wasmEntries,
    ["package/dist/collab_wasm_bg.wasm"],
    `@arca9/collab tarball must contain exactly one .wasm file (package/dist/collab_wasm_bg.wasm), found: ${JSON.stringify(wasmEntries)}`,
  );

  // 2. ZERO generated/ entries
  const generatedEntries = entries.filter(
    (entry) => entry.startsWith("package/generated/") || entry.includes("/generated/"),
  );
  assert.deepEqual(
    generatedEntries,
    [],
    `@arca9/collab tarball must not contain generated/ files, found: ${JSON.stringify(generatedEntries)}`,
  );

  // 3. Required dist artifacts
  const requiredEntries = [
    "package/package.json",
    "package/README.md",
    "package/dist/index.js",
    "package/dist/index.d.ts",
    "package/dist/collab_wasm_bg.wasm",
    "package/dist/collab_wasm_node.js",
    "package/dist/collab_wasm_node.d.ts",
    "package/dist/esm/collab_wasm.mjs",
    "package/dist/esm/collab_wasm.d.ts",
    "package/dist/browser.bundle.mjs",
    "package/dist/browser.bundle.d.ts",
    "package/dist/client.bundle.mjs",
    "package/dist/esm/thin_client.mjs",
  ];
  for (const required of requiredEntries) {
    assert.equal(
      entrySet.has(required),
      true,
      `@arca9/collab tarball is missing required entry ${required}`,
    );
  }

  const pkgJson = JSON.parse(
    readTarEntryBuffer(tgzPath, "package/package.json").toString("utf8"),
  );
  assert.equal(pkgJson.name, "@arca9/collab");
  assert.equal(pkgJson.version, expectedVersion);
  assert.equal(pkgJson.exports?.["./wasm"], "./dist/collab_wasm_bg.wasm");
  assert.equal(
    pkgJson.exports?.["./browser"]?.types,
    "./dist/browser.bundle.d.ts",
  );
  assert.equal(
    pkgJson.exports?.["."]?.browser?.types,
    "./dist/browser.bundle.d.ts",
  );

  const distIndexJs = readTarEntryBuffer(tgzPath, "package/dist/index.js").toString("utf8");
  assert.doesNotMatch(
    distIndexJs,
    /\.\.\/generated\//,
    "package/dist/index.js must not reference ../generated/",
  );

  const esmGlue = readTarEntryBuffer(tgzPath, "package/dist/esm/collab_wasm.mjs").toString("utf8");
  assert.match(
    esmGlue,
    /\.\.\/collab_wasm_bg\.wasm/,
    "package/dist/esm/collab_wasm.mjs must resolve ../collab_wasm_bg.wasm",
  );
  assert.doesNotMatch(esmGlue, /\brequire\s*\(/);
  assert.doesNotMatch(esmGlue, /['"]node:[^'"]+['"]/);

  const wasmBuf = readTarEntryBuffer(tgzPath, "package/dist/collab_wasm_bg.wasm");
  assert.equal(
    wasmBuf[0] === 0x00 && wasmBuf[1] === 0x61 && wasmBuf[2] === 0x73 && wasmBuf[3] === 0x6d,
    true,
    "package/dist/collab_wasm_bg.wasm must have valid \\0asm magic header",
  );

  const clientBundleBuf = readTarEntryBuffer(tgzPath, "package/dist/client.bundle.mjs");
  assertWasmFreeAndNodeFree(
    clientBundleBuf.toString("utf8"),
    "@arca9/collab package/dist/client.bundle.mjs",
  );

  const esmThinClientBuf = readTarEntryBuffer(tgzPath, "package/dist/esm/thin_client.mjs");
  assertWasmFreeAndNodeFree(
    esmThinClientBuf.toString("utf8"),
    "@arca9/collab package/dist/esm/thin_client.mjs",
  );

  return {
    wasmBuf,
    clientBundleBuf,
    esmThinClientBuf,
  };
}

function verifyReactTarball(tgzPath, expectedVersion, expectedCollabVersion) {
  const entries = listTarEntries(tgzPath);
  const entrySet = new Set(entries);

  for (const required of [
    "package/package.json",
    "package/README.md",
    "package/dist/index.js",
    "package/dist/index.d.ts",
    "package/dist/browser.mjs",
    "package/dist/thin_client.mjs",
    "package/dist/blocks.bundle.mjs",
    "package/dist/blocks/index.js",
  ]) {
    assert.equal(
      entrySet.has(required),
      true,
      `@arca9/react tarball is missing required entry ${required}`,
    );
  }

  const pkgJson = JSON.parse(
    readTarEntryBuffer(tgzPath, "package/package.json").toString("utf8"),
  );
  assert.equal(pkgJson.name, "@arca9/react");
  assert.equal(pkgJson.version, expectedVersion);

  for (const section of ["dependencies", "peerDependencies", "optionalDependencies"]) {
    const deps = pkgJson[section] ?? {};
    for (const [depName, spec] of Object.entries(deps)) {
      assert.equal(
        typeof spec === "string" && spec.startsWith("file:"),
        false,
        `@arca9/react tarball ${section}.${depName} must not use a file: dependency (found ${String(spec)})`,
      );
    }
  }
  assert.equal(
    pkgJson.dependencies?.["@arca9/collab"],
    undefined,
    "@arca9/react must not list @arca9/collab in runtime dependencies",
  );
  assert.equal(
    pkgJson.peerDependencies?.["@arca9/collab"],
    expectedCollabVersion,
    `@arca9/react peerDependencies.@arca9/collab must match ${expectedCollabVersion}`,
  );

  const blocksBundleBuf = readTarEntryBuffer(tgzPath, "package/dist/blocks.bundle.mjs");
  assertWasmFreeAndNodeFree(
    blocksBundleBuf.toString("utf8"),
    "@arca9/react package/dist/blocks.bundle.mjs",
  );
  const thinClientBuf = readTarEntryBuffer(tgzPath, "package/dist/thin_client.mjs");
  assertWasmFreeAndNodeFree(
    thinClientBuf.toString("utf8"),
    "@arca9/react package/dist/thin_client.mjs",
  );

  return {
    blocksBundleBuf,
  };
}

function runVerifyInstall(collabTgzPath, reactTgzPath) {
  const reactPeerDir = join(reactConnectorDir, "node_modules", "react");
  if (!existsSync(join(reactPeerDir, "package.json"))) {
    throw new Error(
      `--verify-install requires installed react peer at ${reactPeerDir}; run npm ci --prefix connectors/react first`,
    );
  }

  const verifyDir = mkdtempSync(join(tmpdir(), "arca9-pack-verify-"));
  const peersDir = join(verifyDir, "peers");
  const npmCacheDir = join(verifyDir, ".npm-cache");
  mkdirSync(peersDir, { recursive: true });
  mkdirSync(npmCacheDir, { recursive: true });

  try {
    const reactPeerPkg = packPackage(reactPeerDir, peersDir);
    const consumerPkg = {
      name: "arca9-tarball-verify",
      version: "1.0.0",
      private: true,
      dependencies: {
        "@arca9/collab": `file:${collabTgzPath}`,
        "@arca9/react": `file:${reactTgzPath}`,
        react: `file:${reactPeerPkg.fullPath}`,
      },
    };
    writeFileSync(
      join(verifyDir, "package.json"),
      `${JSON.stringify(consumerPkg, null, 2)}\n`,
      "utf8",
    );

    const npmEnv = {
      ...process.env,
      npm_config_cache: npmCacheDir,
      npm_config_offline: "true",
      npm_config_audit: "false",
      npm_config_fund: "false",
    };

    runCmd(
      "npm",
      ["install", "--package-lock-only", "--offline", "--ignore-scripts"],
      { cwd: verifyDir, env: npmEnv },
    );
    runCmd(
      "npm",
      ["ci", "--offline", "--ignore-scripts"],
      { cwd: verifyDir, env: npmEnv },
    );

    // Ensure peerDependencies shared a single @arca9/collab copy (zero nested duplicate).
    assert.equal(
      existsSync(
        join(verifyDir, "node_modules", "@arca9", "react", "node_modules", "@arca9", "collab"),
      ),
      false,
      "isolated install must share one @arca9/collab instance via peerDependencies",
    );

    // Smoke test CJS + ESM imports across @arca9/collab, @arca9/collab/client, @arca9/collab/wasm, @arca9/react, and @arca9/react/blocks.
    const smokeScript = `
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { createRequire } from "node:module";

const require = createRequire(import.meta.url);
const collab = require("@arca9/collab");
const collabClientCjs = require("@arca9/collab/client");
const collabClientEsm = await import("@arca9/collab/client");
const wasmPath = require.resolve("@arca9/collab/wasm");
const reactPkg = require("@arca9/react");
const blocksCjs = require("@arca9/react/blocks");
const blocksEsm = await import("@arca9/react/blocks");

const wasmHeader = readFileSync(wasmPath).subarray(0, 4);
assert.deepEqual([...wasmHeader], [0x00, 0x61, 0x73, 0x6d]);
assert.equal(typeof collabClientCjs.ArcaThinClient, "function");
assert.equal(typeof collabClientEsm.ArcaThinClient, "function");
assert.equal(typeof reactPkg.ArcaReactStore, "function");
assert.equal(typeof blocksCjs.ArcaDocumentView, "function");
assert.equal(typeof blocksEsm.ArcaDocumentView, "function");

const ids = {
  documentIdHex: "11".repeat(16),
  scopeIdHex: "22".repeat(16),
  actorIdHex: "33".repeat(16),
};
const store = reactPkg.ArcaReactStore.create(ids);
try {
  assert.equal(
    store.session instanceof collab.ArcaDocumentSession,
    true,
    "@arca9/react and consumer must share the same @arca9/collab module instance",
  );
  const root = store.createRootText();
  const textId = root.created[0].idHex;
  store.insertText(textId, 0, "packed tarball ok");
  assert.equal(store.getSnapshot().stateHashHex, null);
  assert.equal(store.visibleText(textId), "packed tarball ok");
  assert.equal(store.stateHashHex().length, 64);
} finally {
  store.free();
}
console.log("verify-install smoke passed");
`;
    const smokePath = join(verifyDir, "verify-smoke.mjs");
    writeFileSync(smokePath, smokeScript, "utf8");
    const smokeOut = runCmd(process.execPath, [smokePath], { cwd: verifyDir });
    assert.match(smokeOut, /verify-install smoke passed/);

    // Verify TypeScript declarations for @arca9/collab/browser bundle helpers against isolated node_modules
    const tscBin = join(tsConnectorDir, "node_modules", ".bin", "tsc");
    if (!existsSync(tscBin)) {
      throw new Error(
        `--verify-install requires TypeScript compiler at ${tscBin}; run npm ci --prefix connectors/typescript first`,
      );
    }
    const typeCheckSrc = `
import {
  ArcaDocumentSession,
  ArcaWebRuntimeHost,
  bundledWebWasmBindings,
  initArcaBrowserBundle,
  initArcaBrowserBundleSync,
  type WasmWebModuleBindings,
} from "@arca9/collab/browser";

const bindings: WasmWebModuleBindings = bundledWebWasmBindings;
const initDefaultPromise: Promise<ArcaWebRuntimeHost> = initArcaBrowserBundle();
const initUrlPromise: Promise<ArcaWebRuntimeHost> = initArcaBrowserBundle(
  new URL("https://example.com/collab_wasm_bg.wasm"),
);
const initSyncHost: ArcaWebRuntimeHost = initArcaBrowserBundleSync(
  new Uint8Array(0),
);
void bindings;
void initDefaultPromise;
void initUrlPromise;
void initSyncHost;
void ArcaDocumentSession;
`;
    const typeCheckPath = join(verifyDir, "verify-browser-types.ts");
    writeFileSync(typeCheckPath, typeCheckSrc, "utf8");

    for (const [label, compilerOptions] of [
      [
        "bundler",
        {
          target: "ES2022",
          lib: ["ES2022", "ESNext.Disposable", "DOM"],
          module: "ESNext",
          moduleResolution: "bundler",
          strict: true,
          noEmit: true,
        },
      ],
      [
        "node16",
        {
          target: "ES2022",
          lib: ["ES2022", "ESNext.Disposable", "DOM"],
          module: "Node16",
          moduleResolution: "Node16",
          strict: true,
          noEmit: true,
        },
      ],
    ]) {
      const tsconfigPath = join(verifyDir, `tsconfig.${label}.json`);
      writeFileSync(
        tsconfigPath,
        `${JSON.stringify(
          {
            compilerOptions,
            files: ["verify-browser-types.ts"],
          },
          null,
          2,
        )}\n`,
        "utf8",
      );
      try {
        runCmd(tscBin, ["-p", tsconfigPath], { cwd: verifyDir });
      } catch (err) {
        const stderr = err?.stderr ? String(err.stderr) : "";
        const stdout = err?.stdout ? String(err.stdout) : "";
        throw new Error(
          `TypeScript verification (${label}) for @arca9/collab/browser failed:\n${stdout}\n${stderr}`,
        );
      }
    }
  } finally {
    rmSync(verifyDir, { recursive: true, force: true });
  }
}

function main() {
  const { outDir, verifyInstall, allowInRepo } = parseArgs(process.argv.slice(2));
  if (!allowInRepo && isPathInside(outDir, repoRoot)) {
    throw new Error(
      `Refusing to write packed tarballs inside repository working tree (${outDir}). Pass --out-dir outside the repo or --allow-in-repo.`,
    );
  }

  for (const requiredBuilt of [
    join(tsConnectorDir, "dist", "collab_wasm_bg.wasm"),
    join(tsConnectorDir, "dist", "collab_wasm_node.js"),
    join(tsConnectorDir, "dist", "esm", "collab_wasm.mjs"),
    join(tsConnectorDir, "dist", "browser.bundle.d.ts"),
    join(tsConnectorDir, "dist", "client.bundle.mjs"),
    join(reactConnectorDir, "dist", "index.js"),
    join(reactConnectorDir, "dist", "blocks.bundle.mjs"),
  ]) {
    if (!existsSync(requiredBuilt)) {
      throw new Error(
        `Required built connector artifact missing: ${requiredBuilt}. Run npm run build --prefix connectors/typescript && npm run build --prefix connectors/react first.`,
      );
    }
  }

  mkdirSync(outDir, { recursive: true });

  const tsPkg = JSON.parse(
    readFileSync(join(tsConnectorDir, "package.json"), "utf8"),
  );
  const reactPkg = JSON.parse(
    readFileSync(join(reactConnectorDir, "package.json"), "utf8"),
  );

  const collabTar = packPackage(tsConnectorDir, outDir);
  const reactTar = packPackage(reactConnectorDir, outDir);

  const collabArtifacts = verifyCollabTarball(collabTar.fullPath, tsPkg.version);
  const reactArtifacts = verifyReactTarball(
    reactTar.fullPath,
    reactPkg.version,
    tsPkg.version,
  );

  const gitSha = tryToolVersion(["git"], ["rev-parse", "HEAD"]);
  const wasmBindgenVersion = tryToolVersion([
    process.env.WASM_BINDGEN ?? "wasm-bindgen",
    join(process.env.HOME ?? "", ".cargo", "bin", "wasm-bindgen"),
  ]);
  const wasmOptVersion = tryToolVersion([
    process.env.WASM_OPT ?? "wasm-opt",
    "/opt/homebrew/bin/wasm-opt",
    "/usr/local/bin/wasm-opt",
  ]);

  const collabTarSha = sha256Hex(readFileSync(collabTar.fullPath));
  const reactTarSha = sha256Hex(readFileSync(reactTar.fullPath));
  const wasmSha = sha256Hex(collabArtifacts.wasmBuf);
  const clientBundleSha = sha256Hex(collabArtifacts.clientBundleBuf);
  const esmThinClientSha = sha256Hex(collabArtifacts.esmThinClientBuf);
  const blocksBundleSha = sha256Hex(reactArtifacts.blocksBundleBuf);

  const sumsLines = [
    `# git_sha: ${gitSha}`,
    `# wasm_bindgen: ${wasmBindgenVersion}`,
    `# wasm_opt: ${wasmOptVersion}`,
    `# collab_tgz_bytes: ${collabTar.size}`,
    `# react_tgz_bytes: ${reactTar.size}`,
    `# collab_wasm_bg_wasm_bytes: ${collabArtifacts.wasmBuf.byteLength}`,
    `${collabTarSha}  ${collabTar.filename}`,
    `${reactTarSha}  ${reactTar.filename}`,
    `${wasmSha}  ${collabTar.filename}::package/dist/collab_wasm_bg.wasm`,
    `${clientBundleSha}  ${collabTar.filename}::package/dist/client.bundle.mjs`,
    `${esmThinClientSha}  ${collabTar.filename}::package/dist/esm/thin_client.mjs`,
    `${blocksBundleSha}  ${reactTar.filename}::package/dist/blocks.bundle.mjs`,
    "",
  ];
  const sumsPath = join(outDir, "SHA256SUMS.txt");
  writeFileSync(sumsPath, sumsLines.join("\n"), "utf8");

  if (verifyInstall) {
    runVerifyInstall(collabTar.fullPath, reactTar.fullPath);
  }

  console.log(`Packed @arca9/collab: ${collabTar.fullPath} (${collabTar.size} bytes)`);
  console.log(`Packed @arca9/react:  ${reactTar.fullPath} (${reactTar.size} bytes)`);
  console.log(`WASM binary:          ${collabArtifacts.wasmBuf.byteLength} bytes (sha256=${wasmSha})`);
  console.log(`Manifest written:     ${sumsPath}`);
  if (verifyInstall) {
    console.log("Isolated offline npm ci verification: PASSED");
  }
}

main();
