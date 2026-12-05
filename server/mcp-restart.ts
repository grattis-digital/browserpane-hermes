/** Exit status of the compact MCP engine when only its Chromium CDP link was lost (sysexits EX_TEMPFAIL). */
export const CDP_LOST_EXIT = 75;

/**
 * Decides whether the MCP wrapper may start the engine again instead of ending the container.
 *
 * The host script relaunches a crashed Chromium in place and the viewer keeps its session, so only the
 * engine, whose CDP link cannot recover, needs a new process. Repeated losses are not hidden: more than
 * `limit` within `windowMs` falls back to the supervisor's restart of the whole container.
 */
export class McpRestartPolicy {
  readonly #limit: number;
  readonly #windowMs: number;
  #restarts: number[] = [];

  constructor(limit = 3, windowMs = 60_000) {
    this.#limit = limit;
    this.#windowMs = windowMs;
  }

  /** Records and allows a restart at `now` for an engine that ended with `code`, unless the container is stopping. */
  allow(code: number | null, now: number, stopping: boolean): boolean {
    if (stopping || code !== CDP_LOST_EXIT) return false;
    this.#restarts = this.#restarts.filter(at => now - at < this.#windowMs);
    if (this.#restarts.length >= this.#limit) return false;
    this.#restarts.push(now);
    return true;
  }
}
