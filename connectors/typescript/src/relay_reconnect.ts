import { isTransientNackCode } from "./wire_frames";

/**
 * Backoff policy of `ArcaRelaySyncSession` automatic reconnection (opt-in through `autoReconnect`).
 * Every field is optional; a missing, non-finite or out-of-range value falls back to its default.
 */
export interface ArcaRelayReconnectPolicy {
  /** Delay before the first reconnect attempt, in milliseconds (default: 250). */
  readonly initialDelayMs?: number;
  /** Upper bound of every delay, jitter included, in milliseconds (default: 10000). */
  readonly maxDelayMs?: number;
  /** Multiplier applied to the delay per consecutive failed attempt, at least 1 (default: 2). */
  readonly factor?: number;
  /**
   * Jitter ratio in 0..1: each delay is multiplied by a uniform value in [1 - ratio, 1 + ratio]
   * and then capped at `maxDelayMs` (default: 0.2).
   */
  readonly jitterRatio?: number;
  /**
   * Maximum consecutive attempts before the session becomes "failed"; 0 disables automatic
   * reconnection (default: Infinity).
   */
  readonly maxAttempts?: number;
}

export type ArcaResolvedReconnectPolicy = Required<ArcaRelayReconnectPolicy>;

export type ArcaReconnectDisposition = "retry" | "terminal";

const ARCA_RECONNECT_DEFAULT_INITIAL_DELAY_MS = 250;
const ARCA_RECONNECT_DEFAULT_MAX_DELAY_MS = 10000;
const ARCA_RECONNECT_DEFAULT_FACTOR = 2;
const ARCA_RECONNECT_DEFAULT_JITTER_RATIO = 0.2;
const ARCA_RECONNECT_MAX_TIMER_MS = 2147483647;

function arcaReconnectFiniteAtLeast(
  value: number | undefined,
  fallback: number,
  minimum: number,
): number {
  return value !== undefined && Number.isFinite(value) && value >= minimum
    ? value
    : fallback;
}

/** Resolves a user policy: defaults for invalid fields, `maxDelayMs >= initialDelayMs`, jitter clamped to 0..1. */
export function normalizeArcaReconnectPolicy(
  policy?: ArcaRelayReconnectPolicy,
): ArcaResolvedReconnectPolicy {
  const initialDelayMs = Math.min(
    ARCA_RECONNECT_MAX_TIMER_MS,
    arcaReconnectFiniteAtLeast(
      policy?.initialDelayMs,
      ARCA_RECONNECT_DEFAULT_INITIAL_DELAY_MS,
      0,
    ),
  );
  const maxDelayMs = Math.max(
    initialDelayMs,
    Math.min(
      ARCA_RECONNECT_MAX_TIMER_MS,
      arcaReconnectFiniteAtLeast(
        policy?.maxDelayMs,
        ARCA_RECONNECT_DEFAULT_MAX_DELAY_MS,
        0,
      ),
    ),
  );
  const factor = arcaReconnectFiniteAtLeast(
    policy?.factor,
    ARCA_RECONNECT_DEFAULT_FACTOR,
    1,
  );
  const rawJitter = policy?.jitterRatio;
  const jitterRatio =
    rawJitter !== undefined && Number.isFinite(rawJitter)
      ? Math.min(1, Math.max(0, rawJitter))
      : ARCA_RECONNECT_DEFAULT_JITTER_RATIO;
  let maxAttempts = Number.POSITIVE_INFINITY;
  const rawAttempts = policy?.maxAttempts;
  if (
    rawAttempts !== undefined &&
    Number.isFinite(rawAttempts) &&
    rawAttempts >= 0
  ) {
    maxAttempts = Math.trunc(rawAttempts);
  }
  return Object.freeze({
    initialDelayMs,
    maxDelayMs,
    factor,
    jitterRatio,
    maxAttempts,
  });
}

/**
 * Delay in milliseconds before reconnect attempt number `attempt` (1-based; any value below 1 or
 * non-finite counts as 1): `initialDelayMs * factor^(attempt - 1)` capped at `maxDelayMs`, multiplied by
 * a jitter factor in [1 - jitterRatio, 1 + jitterRatio] drawn from `random()` (clamped to 0..1, a
 * non-finite sample counts as 0.5), rounded, and capped at `maxDelayMs` again.
 */
export function computeArcaReconnectDelayMs(
  attempt: number,
  policy: ArcaResolvedReconnectPolicy,
  random: () => number,
): number {
  const attemptNumber = Number.isFinite(attempt)
    ? Math.max(1, Math.trunc(attempt))
    : 1;
  const grown =
    policy.initialDelayMs === 0
      ? 0
      : policy.initialDelayMs * Math.pow(policy.factor, attemptNumber - 1);
  const base = Number.isFinite(grown)
    ? Math.min(grown, policy.maxDelayMs)
    : policy.maxDelayMs;
  const sample = random();
  const unit = Number.isFinite(sample) ? Math.min(1, Math.max(0, sample)) : 0.5;
  const jittered = base * (1 + policy.jitterRatio * (2 * unit - 1));
  return Math.min(policy.maxDelayMs, Math.max(0, Math.round(jittered)));
}

/**
 * Whether a relay Nack received during the handshake or catch-up of a connection that had been established
 * is worth another attempt. Transient codes (`TRANSIENT_NACK_CODES`) and `SlowConsumer` (SPEC-007: the peer
 * reconnects and catches up) retry; `TokenExpired` retries only when a ticket function can mint a fresh
 * ticket and the refresh budget is not spent; every other code, including an unknown one, is terminal.
 */
export function classifyArcaReconnectNack(input: {
  readonly code: string;
  readonly hasTicketFunction: boolean;
  readonly tokenRefreshAttempts: number;
  readonly maxTokenRefreshAttempts: number;
}): ArcaReconnectDisposition {
  if (
    isTransientNackCode(input.code) ||
    input.code === "SlowConsumer" ||
    // Only one live socket may own a session_id (SPEC-007). A reconnect re-sends the session_id of a socket the relay may not have evicted yet (idle timeout 60 s), and a full relay answers SessionCapacityExceeded. Both clear on their own. This classifier runs only for a connect run that was accepted once.
    input.code === "InvalidHello" ||
    input.code === "SessionCapacityExceeded"
  ) {
    return "retry";
  }
  if (
    input.code === "TokenExpired" &&
    input.hasTicketFunction &&
    input.tokenRefreshAttempts < input.maxTokenRefreshAttempts
  ) {
    return "retry";
  }
  return "terminal";
}
