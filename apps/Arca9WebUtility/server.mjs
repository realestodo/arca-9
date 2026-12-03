import http from "node:http";
import { readFileSync, realpathSync, statSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const DEMO_DIR = realpathSync(path.dirname(fileURLToPath(import.meta.url)));
const REPO_ROOT = realpathSync(path.resolve(DEMO_DIR, "..", ".."));
const COLLAB_DIST_DIR = realpathSync(
  path.resolve(REPO_ROOT, "connectors", "typescript", "dist"),
);
const REACT_DIST_DIR = realpathSync(
  path.resolve(REPO_ROOT, "connectors", "react", "dist"),
);
const REACT_NODE_MODULES_DIR = realpathSync(
  path.resolve(REPO_ROOT, "connectors", "react", "node_modules"),
);

const MIME_BY_EXT = Object.freeze({
  ".html": "text/html; charset=utf-8",
  ".mjs": "text/javascript; charset=utf-8",
  ".js": "text/javascript; charset=utf-8",
  ".css": "text/css; charset=utf-8",
  ".json": "application/json; charset=utf-8",
  ".wasm": "application/wasm",
  ".svg": "image/svg+xml",
  ".png": "image/png",
});

function buildCjsToEsmModule(cjsFilePath, depImports, requiredExports = []) {
  let source = readFileSync(cjsFilePath, "utf8");
  const importLines = [];

  for (const [specifier, localName, importPath] of depImports) {
    importLines.push(`import ${localName} from "${importPath}";`);
    const escaped = specifier.replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
    const reqPattern = new RegExp(`require\\((["'])${escaped}\\1\\)`, "g");
    source = source.replace(reqPattern, localName);
  }

  if (/\brequire\s*\(/.test(source)) {
    throw new Error(
      `Unshimmed require() call detected while wrapping ${path.basename(cjsFilePath)}`,
    );
  }

  const discoveredExports = new Set(requiredExports);
  for (const match of source.matchAll(/\bexports\.([A-Za-z_$][A-Za-z0-9_$]*)\s*=/g)) {
    discoveredExports.add(match[1]);
  }
  const sortedExports = [...discoveredExports].sort();
  const namedExportLines = sortedExports.map(
    (name) => `export const ${name} = __module.exports.${name};`,
  );

  return [
    ...importLines,
    "const __module = { exports: {} };",
    "const __exports = __module.exports;",
    "(function (exports, module) {",
    source,
    "})(__exports, __module);",
    "export default __module.exports;",
    ...namedExportLines,
    "",
  ].join("\n");
}

function createVendorBundleMap() {
  const schedulerPath = path.join(
    REACT_NODE_MODULES_DIR,
    "scheduler",
    "cjs",
    "scheduler.production.js",
  );
  const reactPath = path.join(
    REACT_NODE_MODULES_DIR,
    "react",
    "cjs",
    "react.production.js",
  );
  const reactDomPath = path.join(
    REACT_NODE_MODULES_DIR,
    "react-dom",
    "cjs",
    "react-dom.production.js",
  );
  const reactDomClientPath = path.join(
    REACT_NODE_MODULES_DIR,
    "react-dom",
    "cjs",
    "react-dom-client.production.js",
  );

  return new Map([
    [
      "/vendor/scheduler.mjs",
      buildCjsToEsmModule(schedulerPath, []),
    ],
    [
      "/vendor/react.mjs",
      buildCjsToEsmModule(
        reactPath,
        [],
        [
          "Fragment",
          "StrictMode",
          "createContext",
          "createElement",
          "memo",
          "useCallback",
          "useContext",
          "useEffect",
          "useLayoutEffect",
          "useMemo",
          "useRef",
          "useState",
          "useSyncExternalStore",
        ],
      ),
    ],
    [
      "/vendor/react-dom.mjs",
      buildCjsToEsmModule(reactDomPath, [
        ["react", "__vendor_react", "/vendor/react.mjs"],
      ]),
    ],
    [
      "/vendor/react-dom-client.mjs",
      buildCjsToEsmModule(
        reactDomClientPath,
        [
          ["scheduler", "__vendor_scheduler", "/vendor/scheduler.mjs"],
          ["react", "__vendor_react", "/vendor/react.mjs"],
          ["react-dom", "__vendor_react_dom", "/vendor/react-dom.mjs"],
        ],
        ["createRoot", "hydrateRoot"],
      ),
    ],
  ]);
}

function hasUnsafePathToken(rawUrl, decodedPathname) {
  if (
    rawUrl.includes("\0") ||
    /%00/i.test(rawUrl) ||
    rawUrl.includes("\\") ||
    /%5c/i.test(rawUrl)
  ) {
    return true;
  }
  const rawPath = rawUrl.split("?", 1)[0] ?? "";
  if (/(?:^|\/)\.\.(?:\/|$)/.test(rawPath) || /%2e%2e/i.test(rawPath)) {
    return true;
  }
  if (
    decodedPathname.includes("\0") ||
    decodedPathname.includes("\\") ||
    /(?:^|\/)\.\.(?:\/|$)/.test(decodedPathname)
  ) {
    return true;
  }
  return false;
}

function resolveScopedFile(realRootDir, relativeSubpath) {
  if (!relativeSubpath || relativeSubpath.startsWith("/")) {
    return { status: 403, filePath: null };
  }
  const resolved = path.resolve(realRootDir, relativeSubpath);
  const rootPrefix = realRootDir.endsWith(path.sep)
    ? realRootDir
    : `${realRootDir}${path.sep}`;
  if (!resolved.startsWith(rootPrefix)) {
    return { status: 403, filePath: null };
  }
  let realTarget;
  try {
    realTarget = realpathSync(resolved);
  } catch {
    return { status: 404, filePath: null };
  }
  if (realTarget !== realRootDir && !realTarget.startsWith(rootPrefix)) {
    return { status: 403, filePath: null };
  }
  return { status: 200, filePath: realTarget };
}

function sendResponse(res, statusCode, contentType, body, method) {
  const buf = typeof body === "string" ? Buffer.from(body, "utf8") : body;
  res.writeHead(statusCode, {
    "Content-Type": contentType,
    "Content-Length": String(buf.byteLength),
    "Cache-Control": "no-store",
    "X-Content-Type-Options": "nosniff",
  });
  if (method === "HEAD") {
    res.end();
    return;
  }
  res.end(buf);
}

function sendFile(res, filePath, method) {
  let stats;
  try {
    stats = statSync(filePath);
  } catch {
    sendResponse(res, 404, "text/plain; charset=utf-8", "Not Found", method);
    return;
  }
  if (!stats.isFile()) {
    sendResponse(res, 404, "text/plain; charset=utf-8", "Not Found", method);
    return;
  }
  const ext = path.extname(filePath).toLowerCase();
  const mime = MIME_BY_EXT[ext];
  if (!mime) {
    sendResponse(res, 403, "text/plain; charset=utf-8", "Forbidden", method);
    return;
  }
  let bytes;
  try {
    bytes = readFileSync(filePath);
  } catch (error) {
    const status =
      error && typeof error === "object" && error.code === "ENOENT" ? 404 : 500;
    const message = status === 404 ? "Not Found" : "Internal Server Error";
    sendResponse(res, status, "text/plain; charset=utf-8", message, method);
    return;
  }
  sendResponse(res, 200, mime, bytes, method);
}

export function createWebDemoServer() {
  const vendorBundles = createVendorBundleMap();
  const staticRoutes = new Map([
    ["/", path.join(DEMO_DIR, "index.html")],
    ["/index.html", path.join(DEMO_DIR, "index.html")],
    ["/app.mjs", path.join(DEMO_DIR, "app.mjs")],
    ["/seed_document.mjs", path.join(DEMO_DIR, "seed_document.mjs")],
    [
      "/assets/architecture-diagram.svg",
      path.join(DEMO_DIR, "assets", "architecture-diagram.svg"),
    ],
    [
      "/assets/app-icon.png",
      path.join(DEMO_DIR, "assets", "app-icon.png"),
    ],
  ]);

  const server = http.createServer((req, res) => {
    const method = req.method ?? "GET";
    if (method !== "GET" && method !== "HEAD") {
      sendResponse(
        res,
        405,
        "text/plain; charset=utf-8",
        "Method Not Allowed",
        method,
      );
      return;
    }

    const rawUrl = req.url ?? "/";
    let decodedPathname;
    try {
      const parsed = new URL(rawUrl, "http://localhost");
      decodedPathname = decodeURIComponent(parsed.pathname);
    } catch {
      sendResponse(res, 400, "text/plain; charset=utf-8", "Bad Request", method);
      return;
    }

    if (hasUnsafePathToken(rawUrl, decodedPathname)) {
      sendResponse(res, 403, "text/plain; charset=utf-8", "Forbidden", method);
      return;
    }

    const vendorSource = vendorBundles.get(decodedPathname);
    if (vendorSource !== undefined) {
      sendResponse(
        res,
        200,
        "text/javascript; charset=utf-8",
        vendorSource,
        method,
      );
      return;
    }

    const staticFile = staticRoutes.get(decodedPathname);
    if (staticFile !== undefined) {
      sendFile(res, staticFile, method);
      return;
    }

    if (decodedPathname.startsWith("/pkg/collab/")) {
      const rel = decodedPathname.slice("/pkg/collab/".length);
      const resolved = resolveScopedFile(COLLAB_DIST_DIR, rel);
      if (!resolved.filePath) {
        sendResponse(
          res,
          resolved.status,
          "text/plain; charset=utf-8",
          resolved.status === 404 ? "Not Found" : "Forbidden",
          method,
        );
        return;
      }
      sendFile(res, resolved.filePath, method);
      return;
    }

    if (decodedPathname.startsWith("/pkg/react/")) {
      const rel = decodedPathname.slice("/pkg/react/".length);
      const resolved = resolveScopedFile(REACT_DIST_DIR, rel);
      if (!resolved.filePath) {
        sendResponse(
          res,
          resolved.status,
          "text/plain; charset=utf-8",
          resolved.status === 404 ? "Not Found" : "Forbidden",
          method,
        );
        return;
      }
      sendFile(res, resolved.filePath, method);
      return;
    }

    sendResponse(res, 404, "text/plain; charset=utf-8", "Not Found", method);
  });

  return server;
}

const isMainEntrypoint =
  process.argv[1] &&
  path.resolve(process.argv[1]) === fileURLToPath(import.meta.url);

if (isMainEntrypoint) {
  const host = process.env.HOST ?? "127.0.0.1";
  const parsedPort = Number.parseInt(process.env.PORT ?? "4173", 10);
  const port = Number.isFinite(parsedPort) && parsedPort >= 0 ? parsedPort : 4173;
  const server = createWebDemoServer({ host, port });
  server.listen(port, host, () => {
    const address = server.address();
    const actualPort =
      address && typeof address === "object" ? address.port : port;
    console.log(
      `Arca-9 Web Utility listening at http://${host}:${actualPort}/`,
    );
  });
}
