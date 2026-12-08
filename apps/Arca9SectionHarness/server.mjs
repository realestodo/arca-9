// apps/Arca9SectionHarness/server.mjs
import http from "node:http";
import { createHmac } from "node:crypto";
import { readFileSync, realpathSync } from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

import { createWebDemoServer } from "../Arca9WebUtility/server.mjs";
import {
  DEFAULT_TICKET_TTL_SECONDS, DOCUMENT_ID_HEX, SCOPE_ID_HEX, TICKET_AUDIENCE, TICKET_ISSUER, TICKET_PERMS, TICKET_SECRET,
} from "./lib/constants.mjs";

const HARNESS_DIR = realpathSync(path.dirname(fileURLToPath(import.meta.url)));

const STATIC_ROUTES = new Map([
  ["/", "index.html"],
  ["/index.html", "index.html"],
  ["/harness.mjs", "harness.mjs"],
  ["/seed.mjs", "seed.mjs"],
  ["/lib/constants.mjs", "lib/constants.mjs"],
]);
const MIME = { ".html": "text/html; charset=utf-8", ".mjs": "text/javascript; charset=utf-8" };

function send(res, method, status, contentType, body) {
  const buf = typeof body === "string" ? Buffer.from(body, "utf8") : body;
  res.writeHead(status, {
    "Content-Type": contentType,
    "Content-Length": String(buf.byteLength),
    "Cache-Control": "no-store",
    "X-Content-Type-Options": "nosniff",
  });
  res.end(method === "HEAD" ? undefined : buf);
}

// Room Ticket JWT v1, HS256 (docs: ARCA/docs/auth-room-tickets.md:55-95 claims, :321-343 reference minting).
// Claims: sub (1..256 bytes), doc and scope (32 lowercase hex), perms (non-empty subset of
// read/write/comment/seal/presence), exp (required), nbf/iat/iss/aud/jti (optional; iss and aud are exact-matched when the relay is
// started with --auth-issuer / --auth-audience, docs :92-93). Header: alg HS256, typ arcanine+jwt.
// Encoding: compact JWS, unpadded base64url. The secret is used as raw UTF-8 bytes, exactly as the relay does for an env
// value without the "base64url:" prefix (ARCA/runtime/crates/collab-ws/src/bin/arca9-relay.rs:470-485); it must be >= 32 bytes.
export function mintRoomTicketHs256({ secret, sub, doc, scope, perms, ttlSeconds = DEFAULT_TICKET_TTL_SECONDS, now = Math.floor(Date.now() / 1000), iss, aud, jti, kid }) {
  if (Buffer.byteLength(secret, "utf8") < 32) throw new Error("HS256 secret must be at least 32 bytes");
  const header = { alg: "HS256", typ: "arcanine+jwt" };
  if (kid) header.kid = kid;
  const payload = { sub, doc: doc.toLowerCase(), scope: scope.toLowerCase(), perms, iat: now, nbf: now, exp: now + Math.trunc(ttlSeconds) };
  if (iss) payload.iss = iss;
  if (aud) payload.aud = aud;
  if (jti) payload.jti = jti;
  const b64u = (value) => Buffer.from(JSON.stringify(value), "utf8").toString("base64url");
  const signingInput = `${b64u(header)}.${b64u(payload)}`;
  const signature = createHmac("sha256", Buffer.from(secret, "utf8")).update(signingInput).digest("base64url");
  return `${signingInput}.${signature}`;
}

export async function startHarnessServer({ host = "127.0.0.1", port = 0, ticketSecret = TICKET_SECRET } = {}) {
  if (Buffer.byteLength(ticketSecret, "utf8") < 32) throw new Error("ticketSecret must be at least 32 bytes");
  const demoHandler = createWebDemoServer().listeners("request")[0];
  if (typeof demoHandler !== "function") throw new Error("createWebDemoServer() exposes no 'request' listener");
  const ticketLog = []; // one entry per GET /ticket answered: { at, replica, sub, ttl }
  const ticketState = { ttlSeconds: DEFAULT_TICKET_TTL_SECONDS }; // lifetime of the NEXT minted tickets; set by relay.start() through setTicketTtl()

  // GET /ticket?replica=A|B -> { ticket, iat, exp, perms }. The claims always use the shared constants of lib/constants.mjs (ruling 13);
  // the lifetime comes from the server state, not from the query (flows order, section 6.4.1: "start() sets the ticket TTL applied to every later mint").
  function handleTicket(url, res, method) {
    const replica = url.searchParams.get("replica");
    if (replica !== "A" && replica !== "B") {
      send(res, method, 400, "application/json; charset=utf-8", JSON.stringify({ error: "replica must be A or B" }));
      return;
    }
    const ttl = ticketState.ttlSeconds;
    const sub = `harness-${replica}`;
    const now = Math.floor(Date.now() / 1000);
    const ticket = mintRoomTicketHs256({ secret: ticketSecret, sub, doc: DOCUMENT_ID_HEX, scope: SCOPE_ID_HEX, perms: [...TICKET_PERMS], ttlSeconds: ttl, now, iss: TICKET_ISSUER, aud: TICKET_AUDIENCE });
    ticketLog.push({ at: Date.now(), replica, sub, ttl });
    send(res, method, 200, "application/json; charset=utf-8", JSON.stringify({ ticket, iat: now, exp: now + ttl, perms: [...TICKET_PERMS] }));
  }

  const server = http.createServer((req, res) => {
    const method = req.method ?? "GET";
    let url;
    try {
      url = new URL(req.url ?? "/", "http://localhost");
    } catch {
      send(res, method, 400, "text/plain; charset=utf-8", "Bad Request");
      return;
    }
    const readOnly = method === "GET" || method === "HEAD";
    if (readOnly && url.pathname === "/ticket") {
      handleTicket(url, res, method);
      return;
    }
    const file = readOnly ? STATIC_ROUTES.get(url.pathname) : undefined;
    if (file !== undefined) {
      send(res, method, 200, MIME[path.extname(file)], readFileSync(path.join(HARNESS_DIR, file)));
      return;
    }
    demoHandler(req, res); // /vendor/*, /pkg/*, and the demo's own 404/405/403 behaviour
  });

  await new Promise((resolve, reject) => {
    server.once("error", reject);
    server.listen(port, host, resolve);
  });
  const address = server.address();
  const baseUrl = `http://${host}:${address.port}`;
  return {
    server,
    baseUrl,
    port: address.port,
    ticketSecret,
    ticketLog,
    mintTicket: (input) => mintRoomTicketHs256({ secret: ticketSecret, ...input }),
    setTicketTtl: (seconds) => { ticketState.ttlSeconds = seconds; },
    resetTickets: () => { ticketLog.length = 0; ticketState.ttlSeconds = DEFAULT_TICKET_TTL_SECONDS; },
    mintCount: (replica) => ticketLog.filter((entry) => entry.replica === replica).length,
    url: (query = {}) => `${baseUrl}/?${new URLSearchParams(query).toString()}`,
    close: () =>
      new Promise((resolve, reject) => {
        server.close((error) => (error ? reject(error) : resolve()));
        server.closeAllConnections?.();
      }),
  };
}

const isMain = process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url);
if (isMain) {
  const handle = await startHarnessServer({ host: process.env.HOST ?? "127.0.0.1", port: Number.parseInt(process.env.PORT ?? "4174", 10) });
  console.log(`Arca-9 Section Harness listening at ${handle.baseUrl}/?mode=local`);
}
