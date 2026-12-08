// apps/Arca9SectionHarness/lib/constants.mjs
// PURE ESM. No imports, no node:* modules, no DOM access. Imported by the page (harness.mjs, through /lib/constants.mjs), by server.mjs, by run.mjs and by lib/helpers.mjs.
// The ticket secret is a TEST value for the local relay of this harness (127.0.0.1, one run); it protects nothing. It must be at least 32 bytes (the relay requires it).

// Same document and scope ids as the demo (apps/Arca9WebUtility/app.mjs). The relay is started in single-room mode with these ids and every ticket carries them.
export const DOCUMENT_ID_HEX = "51".repeat(16);
export const SCOPE_ID_HEX = "52".repeat(16);

// Relay binary, relative to the repository root (the only built binary). The environment variable named below overrides it with an absolute path.
export const RELAY_BINARY_RELATIVE_PATH = "runtime/target/debug/arca9-relay";
export const RELAY_BINARY_ENV = "ARCA9_RELAY_BIN";

// Room tickets (HS256). The relay reads the secret from the environment variable named TICKET_SECRET_ENV (--auth-hs256-secret-env).
export const TICKET_SECRET = "arca9-section-harness-local-test-secret-0123456789";
export const TICKET_SECRET_ENV = "ARCA9_HARNESS_TICKET_SECRET";
export const TICKET_ISSUER = "irrumpe-harness";   // --auth-issuer and the iss claim
export const TICKET_AUDIENCE = "arca9-relay";     // --auth-audience and the aud claim
export const TICKET_PERMS = Object.freeze(["read", "write", "presence"]);
export const DEFAULT_TICKET_TTL_SECONDS = 180;
