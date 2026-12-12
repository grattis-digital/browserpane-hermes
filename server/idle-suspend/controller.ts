import type { FrozenTree } from './chromium-tree.ts';
import type { IdleSuspendReply, WakeReason } from './protocol.ts';

/** Everything the controller touches outside its own state; the process entry passes the real ones, tests fakes. */
export type IdleSuspendPorts = {
  /** Monotonic milliseconds. */
  readonly now: () => number;
  readonly tree: { freeze(): FrozenTree | undefined; thaw(tree: FrozenTree): void; intact(tree: FrozenTree): boolean };
  /** Present viewers, or undefined when the gateway cannot tell. */
  readonly viewers: () => Promise<number | undefined>;
  /** DevTools and the MCP engine both answer: the start-up attach is over and neither is being restarted. */
  readonly ready: () => Promise<boolean>;
  /** After a thaw: true once DevTools answers again, false when it has not within its deadline. Never rejects. */
  readonly answers: () => Promise<boolean>;
  /** The container is stopping (start.sh's shutdown marker). */
  readonly stopping: () => boolean;
  readonly marker: { write(tree: FrozenTree): void; remove(): void };
  readonly log: (line: string) => void;
};
export type Lease = { readonly resumedMs: number; release(): void };
type ResumeReason = WakeReason | 'viewer-connected' | 'browser-exited' | 'shutdown';
/** What can keep a browser awake whose idle time is over. A present viewer is not one: it restarts the idle time. */
type Obstacle = 'presence' | 'hold' | 'not-ready' | 'no-browser';
const OBSTACLES: Readonly<Record<Obstacle, string>> = {
  presence: 'the gateway cannot tell whether a viewer is present',
  hold: 'a tool call, a download or an MCP attach is in progress',
  'not-ready': 'DevTools or the MCP engine does not answer',
  'no-browser': 'no running Chromium was found',
};
type State =
  | { readonly kind: 'awake' }
  | { readonly kind: 'resting'; readonly tree: FrozenTree; readonly since: number }
  | { readonly kind: 'resuming'; readonly done: Promise<number> };

/**
 * Decides when the shared Chromium rests (its process tree is stopped) and wakes it again.
 *
 * It rests after `idleSeconds` without a present viewer, a hold or a wake, and only while DevTools and the MCP engine
 * answer. A hold (an MCP tool call, a download, the engine's attach) wakes it and keeps it awake until released; a
 * wake (a viewer's bootstrap) wakes it and restarts the idle time. Freezing and thawing are synchronous signals, so a
 * request can never observe half a freeze: a wake that arrives while a rest is being decided cancels that decision,
 * and wakes that arrive while a resume waits for DevTools share that resume.
 */
export class IdleSuspend {
  readonly #idleMs: number;
  readonly #ports: IdleSuspendPorts;
  #state: State = { kind: 'awake' };
  #holds = 0;
  #lastActivity: number;
  /** Bumped by every activity; a rest decided before the latest one is abandoned. */
  #generation = 0;
  #ticking = false;
  /** The obstacle already logged for this idle period. */
  #obstacle: Obstacle | undefined;

  constructor(idleSeconds: number, ports: IdleSuspendPorts) {
    if (!Number.isSafeInteger(idleSeconds) || idleSeconds < 1) throw new RangeError('idleSeconds must be a positive integer');
    this.#idleMs = idleSeconds * 1000;
    this.#ports = ports;
    this.#lastActivity = ports.now();
  }

  /** Resting while frozen and until a resume has DevTools answering again. */
  status(): IdleSuspendReply { return this.#state.kind === 'awake' ? { kind: 'awake', resumedMs: 0 } : { kind: 'resting' }; }

  /** Wakes the browser if it rests and keeps it awake until the lease is released. */
  async hold(reason: WakeReason): Promise<Lease> {
    this.#holds += 1;
    this.#touch();
    let released = false;
    const release = (): void => {
      if (released) return;
      released = true;
      this.#holds -= 1;
      this.#touch();
    };
    try { return { resumedMs: await this.#awake(reason), release }; }
    catch (error) { release(); throw error; }
  }

  /** Wakes the browser if it rests and restarts the idle time. */
  wake(reason: WakeReason): Promise<number> {
    this.#touch();
    return this.#awake(reason);
  }

  /** Milliseconds to the next tick: a resting browser looks for viewers often, an awake one only to time its rest. */
  nextTickMs(): number { return this.#state.kind === 'awake' ? Math.min(15_000, Math.max(2_000, this.#idleMs / 4)) : 2_000; }

  /** One periodic check; never overlaps itself. */
  async tick(): Promise<void> {
    if (this.#ticking) return;
    this.#ticking = true;
    try {
      const state = this.#state;
      if (state.kind === 'resting') await this.#watchRest(state);
      else if (state.kind === 'awake') await this.#considerRest();
    } finally { this.#ticking = false; }
  }

  /** Container stop: the browser must run to close its profile. */
  async shutdown(): Promise<void> { await this.#awake('shutdown'); }

  #touch(): void {
    this.#lastActivity = this.#ports.now();
    this.#generation += 1;
    this.#obstacle = undefined;
  }

  /** Says once per idle period, and once more when the cause changes, why a browser whose idle time is over stays awake. */
  #stayAwake(obstacle: Obstacle): void {
    if (this.#obstacle === obstacle) return;
    this.#obstacle = obstacle;
    this.#ports.log(`BPANE_BROWSER_AWAKE idleSeconds=${this.#idleMs / 1000} waiting=${obstacle}; Chromium does not rest: ${OBSTACLES[obstacle]}`);
  }

  async #watchRest(state: State & { readonly kind: 'resting' }): Promise<void> {
    if (this.#ports.stopping()) { await this.#awake('shutdown'); return; }
    if (!this.#ports.tree.intact(state.tree)) { await this.#awake('browser-exited'); return; }
    // A viewer that reached the gateway without a bootstrap here (an earlier ticket) is seen within one tick.
    const viewers = await this.#ports.viewers();
    if (viewers && this.#state === state) { this.#touch(); await this.#awake('viewer-connected'); }
  }

  async #considerRest(): Promise<void> {
    const generation = this.#generation;
    const viewers = await this.#ports.viewers();
    const now = this.#ports.now();
    const due = now - this.#lastActivity >= this.#idleMs;
    if (viewers === undefined) { if (due && !this.#ports.stopping()) this.#stayAwake('presence'); return; }
    if (viewers > 0) { this.#lastActivity = now; this.#obstacle = undefined; return; }
    if (!due || this.#ports.stopping()) return;
    if (this.#holds) { this.#stayAwake('hold'); return; }
    if (!await this.#ports.ready()) {
      if (generation === this.#generation && !this.#ports.stopping()) this.#stayAwake('not-ready');
      return;
    }
    // Synchronous from here on: nothing can arrive between this last check and the freeze.
    if (generation !== this.#generation || this.#holds || this.#state.kind !== 'awake' || this.#ports.stopping()) return;
    this.#rest();
  }

  #rest(): void {
    let tree: FrozenTree | undefined;
    try { tree = this.#ports.tree.freeze(); } catch { this.#ports.log('Idle suspend could not read the browser processes; it stays awake.'); return; }
    if (!tree) { this.#stayAwake('no-browser'); return; }
    this.#obstacle = undefined;
    try { this.#ports.marker.write(tree); }
    catch { this.#ports.tree.thaw(tree); this.#ports.log('Idle suspend could not record the frozen browser; it stays awake.'); return; }
    this.#state = { kind: 'resting', tree, since: this.#ports.now() };
    this.#ports.log(`BPANE_BROWSER_SUSPENDED idleSeconds=${this.#idleMs / 1000} processes=${tree.pids.length}; ` +
      'Chromium rests until a viewer connects or the agent calls a tool');
    // start.sh marks a stop before it resumes a frozen browser: one that began during the freeze is handled here.
    if (this.#ports.stopping()) void this.#awake('shutdown');
  }

  /** Resolves with the milliseconds the resume took, 0 when the browser was awake. Never rejects. */
  #awake(reason: ResumeReason): Promise<number> {
    const state = this.#state;
    if (state.kind === 'awake') return Promise.resolve(0);
    if (state.kind === 'resuming') return state.done;
    const started = this.#ports.now();
    try { this.#ports.tree.thaw(state.tree); } catch { this.#ports.log('Idle suspend could not signal every browser process.'); }
    const done = this.#ports.answers().catch(() => false).then(answered => {
      try { this.#ports.marker.remove(); } catch { /* start.sh removes it at the next start */ }
      const now = this.#ports.now();
      this.#state = { kind: 'awake' };
      this.#lastActivity = Math.max(this.#lastActivity, now);
      const resumeMs = Math.round(now - started);
      this.#ports.log(`BPANE_BROWSER_RESUMED reason=${reason} resumeMs=${resumeMs} restedSeconds=${Math.round((started - state.since) / 1000)}` +
        (answered ? '' : ' devtools=unanswered'));
      return resumeMs;
    });
    this.#state = { kind: 'resuming', done };
    return done;
  }
}
