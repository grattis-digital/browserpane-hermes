/** Viewer reconnect pacing: prompt after a healthy session, backing off while attempts keep failing. */
export const RECONNECT_BASE_MS = 2000;
export const RECONNECT_MAX_MS = 30000;
/** A session must stay up this long before the next disconnect is treated as a fresh failure. */
export const RECONNECT_STABLE_MS = 10000;

export class ReconnectPolicy {
  private failures = 0;
  private connectedAt: number | null = null;
  private readonly random: () => number;

  constructor(random: () => number = Math.random) { this.random = random; }

  /** The transport reported a live session at `now` (milliseconds, monotonic). */
  connected(now: number): void { this.connectedAt = now; }

  /** The user asked to connect: never make a deliberate click wait behind old failures. */
  reset(): void { this.failures = 0; this.connectedAt = null; }

  /**
   * Delay before the next attempt. A viewer that is closed again shortly after
   * joining (for example for falling behind) costs the host a full snapshot per
   * cycle, so only a session that stayed up counts as recovery.
   */
  nextDelay(now: number): number {
    const stable = this.connectedAt !== null && now - this.connectedAt >= RECONNECT_STABLE_MS;
    this.connectedAt = null;
    if (stable) this.failures = 0;
    const ceiling = Math.min(RECONNECT_MAX_MS, RECONNECT_BASE_MS * 2 ** Math.min(this.failures, 4));
    this.failures += 1;
    // Equal jitter keeps the first retry at or above 1.5 s and spreads several viewers apart.
    return Math.round(ceiling * (0.75 + 0.25 * this.random()));
  }
}
