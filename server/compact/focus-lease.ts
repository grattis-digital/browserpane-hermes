import type { Page } from 'playwright-core';
import { RendererDeadline } from './renderer-deadline.ts';
import type { PaneFocus } from './contract-types.ts';

/**
 * How the shared browser treats tabs that the engine is not working in.
 *
 * `throttle`: Playwright no longer enables focus emulation on every page it attaches to (scripts/playwright-patch/
 * focus.ts), so a tab that nobody looks at is hidden for Chromium: no painting, no animation frames, and with the
 * wrapper's throttling flags gone (runtime/chromium-wrapper.sh) Chromium's own background timer throttling. The
 * engine enables focus emulation only on the tabs a tool works in, as Playwright's actionability checks and
 * screenshots need a visible page. `run`: the earlier behaviour, every tab visible and focused while attached.
 */
export type BackgroundTabs = 'throttle' | 'run';

/** The DevTools session that holds one tab's emulation: Chromium drops it with the session. */
export type FocusSession = { send(method: 'Emulation.setFocusEmulationEnabled', params: { enabled: boolean }): Promise<unknown>; detach(): Promise<void> };
export type FocusTimers = {
  readonly setTimeout: (callback: () => void, ms: number) => NodeJS.Timeout;
  readonly clearTimeout: (timer: NodeJS.Timeout) => void;
};
export type FocusLeaseOptions = {
  /** A new DevTools session for the page, separate from Playwright's own. */
  readonly open: (page: Page) => Promise<FocusSession>;
  readonly holdMs?: number; readonly jobLimitMs?: number; readonly timers?: FocusTimers;
};
type Entry = { ready: Promise<FocusSession | undefined>; timer: NodeJS.Timeout | undefined; readonly forget: () => void };

/**
 * Focus emulation for the tabs the engine works in, and only for as long as it works there.
 *
 * A tool job engages every tab it captures, reads, screenshots or sends input to. The tab stays engaged while the
 * job runs and for `holdMs` after it, so that consecutive calls of one task do not see the page lose and regain
 * visibility and focus in between; after that Chromium treats it as an ordinary tab again. A job that never
 * finishes cannot keep a tab engaged: the engagement ends `jobLimitMs` after the job took it. The emulation lives
 * in a DevTools session of its own, so ending it is a detach that Chromium also performs itself when the engine's
 * connection closes, crash included.
 */
export class FocusLease implements PaneFocus {
  static readonly holdMs = 60_000;
  /** Longer than the MCP request deadline (90 s), after which a job is cancelled at its next step. */
  static readonly jobLimitMs = 120_000;
  readonly #open: FocusLeaseOptions['open'];
  readonly #holdMs: number;
  readonly #jobLimitMs: number;
  readonly #timers: FocusTimers;
  readonly #entries = new Map<Page, Entry>();
  readonly #job = new Set<Page>();
  #closed = false;

  constructor({ open, holdMs = FocusLease.holdMs, jobLimitMs = FocusLease.jobLimitMs,
    timers = { setTimeout, clearTimeout } }: FocusLeaseOptions) {
    this.#open = open; this.#holdMs = holdMs; this.#jobLimitMs = jobLimitMs; this.#timers = timers;
  }

  /** Tabs engaged now, for tests and diagnostics. */
  get engaged(): number { return this.#entries.size; }

  /**
   * Makes the tab visible and focused for Chromium until the current job settles and the hold has passed. Never
   * fails the tool: a tab whose renderer does not answer within the renderer deadline proceeds without it, and
   * the tool's own timeouts then apply as before.
   */
  async engage(page: Page): Promise<void> {
    if (this.#closed || page.isClosed()) return;
    let entry = this.#entries.get(page);
    if (!entry) {
      const forget = () => { this.#release(page); };
      entry = { ready: this.#enable(page), timer: undefined, forget };
      this.#entries.set(page, entry);
      page.on('close', forget);
    }
    if (!this.#job.has(page)) { this.#job.add(page); this.#arm(page, entry, this.#jobLimitMs); }
    await entry.ready;
  }

  /** The current job ended: its tabs stay engaged for the hold, then return to Chromium's ordinary treatment. */
  settle(): void {
    for (const page of this.#job) {
      const entry = this.#entries.get(page);
      if (entry) this.#arm(page, entry, this.#holdMs);
    }
    this.#job.clear();
  }

  /** Ends every engagement now. */
  close(): void {
    this.#closed = true;
    for (const page of [...this.#entries.keys()]) this.#release(page);
    this.#job.clear();
  }

  async #enable(page: Page): Promise<FocusSession | undefined> {
    let session: FocusSession | undefined;
    const opening = this.#open(page);
    try {
      session = await RendererDeadline.race(opening);
      // Chromium counts the tab as captured in the browser process, then forwards the command to the renderer.
      await RendererDeadline.race(session.send('Emulation.setFocusEmulationEnabled', { enabled: true }));
      return session;
    } catch {
      // A closed, crashed or stuck tab: the tool reports its own outcome. A session that was opened is still
      // returned, so that its release detaches it if the command lands late; one that opens after the deadline
      // never received the command and is detached as soon as it arrives.
      if (!session) void opening.then(late => late.detach()).catch(() => {});
      return session;
    }
  }

  #arm(page: Page, entry: Entry, ms: number): void {
    if (entry.timer) this.#timers.clearTimeout(entry.timer);
    entry.timer = this.#timers.setTimeout(() => { this.#release(page); }, ms);
    entry.timer.unref?.();
  }

  #release(page: Page): void {
    const entry = this.#entries.get(page);
    if (!entry) return;
    this.#entries.delete(page);
    this.#job.delete(page);
    if (entry.timer) this.#timers.clearTimeout(entry.timer);
    page.off('close', entry.forget);
    // Detaching ends the emulation in Chromium; on a closed page the session is already gone.
    void entry.ready.then(session => session?.detach()).catch(() => {});
  }
}
