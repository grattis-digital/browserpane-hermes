/** What one attach needs from its surroundings; the engine passes Playwright, fetch and timers, tests pass fakes. */
export type AttachLink<T> = {
  /** One connectOverCDP attempt that gives up after `timeoutMs`. */
  readonly connect: (timeoutMs: number) => Promise<T>;
  /** Chromium's DevTools HTTP target list (`/json/list`), not yet validated. */
  readonly listTargets: () => Promise<unknown>;
  readonly log: (line: string) => void;
  readonly sleep: (ms: number) => Promise<void>;
  readonly now: () => number;
};

/**
 * Bounded attach of the compact engine to the running Chromium.
 *
 * Playwright's connectOverCDP waits for every open page to answer its setup commands. A page whose renderer cannot
 * answer (a script that never yields, a blocking request, an open dialog, a crashed or discarded tab) used to hold
 * the attach until its timeout ended the container, and the next start restored the same tabs. The patched
 * Playwright (scripts/playwright-patch/attach.ts) now waits for pages at most half of each attempt's timeout; such
 * pages join later. What remains here is a browser that does not finish the attach itself: the engine retries in
 * the same Chromium a bounded number of times and logs what DevTools lists, then gives up so the supervisor
 * restarts the container with a fresh browser.
 */
export class CdpAttach {
  static readonly attempts = 3;
  /** Twice the page wait (15 s), leaving as long again for the browser-level commands on a loaded Pi. */
  static readonly attemptTimeoutMs = 30_000;
  static readonly retryDelaysMs: readonly number[] = [2_000, 5_000];
  /** Longest time before the engine gives up: every attempt times out. */
  static readonly budgetMs = this.attempts * this.attemptTimeoutMs + this.retryDelaysMs.reduce((sum, ms) => sum + ms, 0);
  static readonly #listLimit = 1000;

  static async run<T>(link: AttachLink<T>): Promise<T> {
    let failure: unknown;
    for (let attempt = 1; attempt <= this.attempts; attempt++) {
      const started = link.now();
      try { return await link.connect(this.attemptTimeoutMs); }
      catch (error) {
        failure = error;
        const seconds = ((link.now() - started) / 1000).toFixed(1);
        link.log(`Compact MCP attach attempt ${attempt} of ${this.attempts} ${this.describe(error)} after ${seconds} s ` +
          `at ${this.step(error)}; DevTools lists ${await this.#listed(link)}.`);
      }
      const delay = this.retryDelaysMs[attempt - 1];
      if (attempt < this.attempts && delay !== undefined) await link.sleep(delay);
    }
    throw new Error(`Compact MCP could not attach to Chromium in ${this.attempts} attempts; ending for a fresh browser start.`,
      { cause: failure });
  }

  /** The one line for an attach that left pages behind, or nothing when every listed page is attached. */
  static pendingLine(list: unknown, attachedPages: number): string | undefined {
    const pages = this.#targets(list)?.filter(target => target.type === 'page').length;
    if (pages === undefined || pages <= attachedPages) return undefined;
    return `Compact MCP attached; ${pages - attachedPages} of ${pages} open pages have not answered yet and join when they do.`;
  }

  /** Counts of listed targets by type and URL class, sorted, e.g. `page:web=3 iframe:web=2`; never a URL or title. */
  static summarize(list: unknown): string {
    const targets = this.#targets(list);
    if (!targets) return 'no valid target list';
    const counts = new Map<string, number>();
    for (const { type, url } of targets) {
      const key = `${/^[a-z_]{1,32}$/.test(type) ? type : 'other'}:${this.#urlClass(url)}`;
      counts.set(key, (counts.get(key) ?? 0) + 1);
    }
    return counts.size ? [...counts].sort(([a], [b]) => a.localeCompare(b)).map(([key, n]) => `${key}=${n}`).join(' ') : 'no targets';
  }

  /** `timed out` or the error's class, without its message: Playwright's messages can carry call logs. */
  static describe(error: unknown): string {
    if (error instanceof Error && error.name === 'TimeoutError') return 'timed out';
    const name = error instanceof Error && /^[A-Za-z]{1,40}$/.test(error.name) ? error.name : 'Error';
    return `failed (${name})`;
  }

  /**
   * The last step of Playwright's call log, without the endpoint it names: `ws preparing` (reading /json/version),
   * `ws connecting`, or `ws connected`, after which only the browser and the pages' set-up commands remain.
   */
  static step(error: unknown): string {
    const steps = error instanceof Error ? error.message.match(/<ws (?:preparing|connecting|connected)>/g) : null;
    return steps?.at(-1)?.slice(1, -1) ?? 'an unknown step';
  }

  static async #listed<T>(link: AttachLink<T>): Promise<string> {
    try { return this.summarize(await link.listTargets()); } catch { return 'nothing (list unavailable)'; }
  }

  static #targets(list: unknown): { type: string; url: string }[] | undefined {
    if (!Array.isArray(list)) return undefined;
    const targets: { type: string; url: string }[] = [];
    for (const entry of list.slice(0, CdpAttach.#listLimit)) {
      if (typeof entry !== 'object' || entry === null) continue;
      const type: unknown = 'type' in entry ? entry.type : undefined, url: unknown = 'url' in entry ? entry.url : undefined;
      targets.push({ type: typeof type === 'string' ? type : '', url: typeof url === 'string' ? url : '' });
    }
    return targets;
  }

  static #urlClass(url: string): 'web' | 'blank' | 'internal' {
    if (url === '' || url === 'about:blank') return 'blank';
    return /^https?:/i.test(url) ? 'web' : 'internal';
  }
}
