# Security Policy

## Supported Versions

Arca-9 is currently in alpha (`v0.1.0-alpha.2`). Security fixes are applied to the latest commit on the default branch and included in subsequent release exports.

| Version | Supported |
| --- | --- |
| `0.1.0-alpha.2` (latest) | Yes |
| `0.1.0-alpha.1` / earlier pre-alpha snapshots | No |

## Deployment Security Posture

Before running `arca9-relay` or any Arca-9 component in production or against untrusted clients, verify the following controls:

1. **Room authentication & authorization (`SPEC-013`):**
   - `collab-ws` / `arca9-relay` authentication is opt-in so local development works out of the box.
   - **Production deployments MUST enable `SPEC-013` room-ticket JWT authentication** (`--auth-secret-env` / `--auth-jwks-file` or `RoomTicketVerifier`) and short-lived room tickets minted by your application backend. See [`docs/auth-room-tickets.md`](docs/auth-room-tickets.md).
2. **Transport security:**
   - Terminate TLS (`wss://`) in front of `arca9-relay` (or at your edge proxy / reverse proxy) so room tickets and document payloads are never transmitted in cleartext.
   - Use `PostgresTlsMode::Require` or `PostgresTlsMode::VerifyFull` when connecting `PostgresProvider` to non-loopback PostgreSQL servers or managed poolers (e.g., Supabase/Supavisor, Neon, RDS).
3. **Resource bounds:**
   - Configure `max_loaded_rooms`, `max_concurrent_sessions`, `max_frame_bytes`, `outbound_queue_frames`, `outbound_queue_bytes`, and `handshake_timeout` appropriately for your host capacity.
4. **Filesystem provider ownership:**
   - `FileSystemProvider` is a single-owner local store enforced by an exclusive root lockfile. Never point multiple relay processes or network-mounted filesystems at the same `FileSystemProvider` root directory; use `PostgresProvider` for multi-process or hosted deployments.

## Reporting a Vulnerability

Please **do not** report security vulnerabilities through public GitHub issues or pull requests.

Instead, report vulnerabilities privately via **GitHub Security Advisories** ("Report a vulnerability" in the repository's **Security** tab).

Include as much of the following as possible:

- Affected component (`collab-codec`, `collab-runtime`, `collab-snapshot`, `collab-provider`, `collab-ws`, `collab-ffi`, `collab-wasm`, `@arca9/collab`, `@arca9/react`, `Arca9SwiftUI`, `Arca9Client`, or `arca9-relay`) and version/commit.
- Minimal reproduction steps, wire/CBOR payload, or proof-of-concept test.
- Impact assessment (e.g., DoS, memory safety/UB, auth bypass, cross-tenant leakage, divergence).

We aim to acknowledge reports within 72 hours and coordinate a fix and disclosure timeline with the reporter.
