import test from 'node:test';
import assert from 'node:assert/strict';
import { IdleSuspend, type IdleSuspendPorts } from '../server/idle-suspend/controller.ts';
import type { FrozenTree } from '../server/idle-suspend/chromium-tree.ts';

type Deferred<T> = { readonly promise: Promise<T>; resolve(value: T): void };
const deferred = <T>(): Deferred<T> => {
  let resolve!: (value: T) => void; // assigned synchronously by the Promise executor
  return { promise: new Promise<T>(done => { resolve = done; }), resolve };
};
const turns = async (count = 5): Promise<void> => { for (let index = 0; index < count; index++) await Promise.resolve(); };

/** A synthetic browser, clock and gateway; every port records what the controller did with it. */
class Harness {
  clock = 0;
  viewers: number | undefined = 0;
  ready = true;
  stopping = false;
  intact = true;
  tree: FrozenTree | undefined = { root: 10, pids: [10, 11, 12] };
  answers: Deferred<boolean> | undefined;
  readyGate: Deferred<void> | undefined;
  failMarker = false;
  readonly events: string[] = [];
  readonly lines: string[] = [];
  readonly ports: IdleSuspendPorts = {
    now: () => this.clock,
    tree: {
      freeze: () => { this.events.push('freeze'); return this.tree; },
      thaw: tree => { this.events.push(`thaw ${tree.pids.join(',')}`); },
      intact: () => this.intact,
    },
    viewers: async () => this.viewers,
    ready: async () => { this.events.push('ready?'); await this.readyGate?.promise; return this.ready; },
    answers: async () => { this.events.push('answers?'); return this.answers ? this.answers.promise : true; },
    stopping: () => this.stopping,
    marker: {
      write: tree => { if (this.failMarker) throw new Error('synthetic'); this.events.push(`marker ${tree.pids.join(',')}`); },
      remove: () => { this.events.push('unmark'); },
    },
    log: line => { this.lines.push(line); },
  };
  readonly controller = new IdleSuspend(60, this.ports);

  /** Lets the idle time pass and runs one tick. */
  async idle(seconds = 61): Promise<void> { this.clock += seconds * 1000; await this.controller.tick(); }
  async rest(): Promise<void> {
    await this.idle();
    assert.equal(this.controller.status().kind, 'resting');
    this.events.length = 0; this.lines.length = 0;
  }
}

test('an idle browser without viewers rests once DevTools and the MCP engine answer, and says so once', async () => {
  const h = new Harness();
  await h.idle(59);
  assert.deepEqual(h.events, [], 'Not before the idle time');
  await h.idle(2);
  assert.deepEqual(h.events, ['ready?', 'freeze', 'marker 10,11,12']);
  assert.deepEqual(h.controller.status(), { kind: 'resting' });
  assert.deepEqual(h.lines, ['BPANE_BROWSER_SUSPENDED idleSeconds=60 processes=3; Chromium rests until a viewer connects or the agent calls a tool']);
  assert.equal(h.controller.nextTickMs(), 2000);
});

const awake = (waiting: string, why: string): string => `BPANE_BROWSER_AWAKE idleSeconds=60 waiting=${waiting}; Chromium does not rest: ${why}`;

test('what keeps an overdue browser awake is logged once per idle period and again when the cause changes', async () => {
  const h = new Harness();
  h.ready = false;
  await h.idle(30);
  assert.deepEqual(h.lines, [], 'Not before the idle time is over');
  await h.idle(31);
  await h.idle(15);
  await h.idle(15);
  assert.deepEqual(h.lines, [awake('not-ready', 'DevTools or the MCP engine does not answer')]);
  h.viewers = undefined;
  await h.idle(15);
  await h.idle(15);
  assert.equal(h.lines.length, 2, 'A new cause is said once');
  assert.equal(h.lines[1], awake('presence', 'the gateway cannot tell whether a viewer is present'));
  h.viewers = 0;
  await h.controller.wake('tool'); // activity: a new idle period
  await h.idle(30);
  assert.equal(h.lines.length, 2);
  await h.idle(31);
  assert.equal(h.lines.length, 3, 'The same cause is said again in the next idle period');
  assert.equal(h.lines[2], h.lines[0]);
  h.ready = true;
  await h.idle(1);
  assert.equal(h.controller.status().kind, 'resting');
  assert.match(h.lines.at(-1) ?? '', /^BPANE_BROWSER_SUSPENDED /);
});

test('a present viewer, an unknown presence, a hold, an unready engine or a stop keep the browser awake', async () => {
  const viewer = new Harness();
  viewer.viewers = 1;
  await viewer.idle(600);
  viewer.viewers = 0;
  await viewer.idle(59);
  assert.deepEqual(viewer.events, [], 'A viewer restarts the idle time when it is seen');
  assert.deepEqual(viewer.lines, [], 'A present viewer is no obstacle to report');
  const unknown = new Harness();
  unknown.viewers = undefined;
  await unknown.idle(600);
  assert.deepEqual(unknown.events, []);
  assert.deepEqual(unknown.lines, [awake('presence', 'the gateway cannot tell whether a viewer is present')]);
  const unready = new Harness();
  unready.ready = false;
  await unready.idle();
  assert.deepEqual(unready.events, ['ready?']);
  assert.deepEqual(unready.lines, [awake('not-ready', 'DevTools or the MCP engine does not answer')]);
  const stopping = new Harness();
  stopping.stopping = true;
  await stopping.idle();
  assert.deepEqual(stopping.events, []);
  assert.deepEqual(stopping.lines, []);
  const held = new Harness();
  const lease = await held.controller.hold('download');
  await held.idle(600);
  assert.deepEqual(held.events, []);
  assert.deepEqual(held.lines, [awake('hold', 'a tool call, a download or an MCP attach is in progress')]);
  lease.release(); lease.release(); // a second release is harmless and does not count twice
  await held.idle(59);
  assert.deepEqual(held.events, [], 'The idle time starts when the hold ends');
  await held.idle(2);
  assert.equal(held.controller.status().kind, 'resting');
});

test('a tool call that arrives while the browser rests resumes it first and keeps it awake until it ends', async () => {
  const h = new Harness();
  await h.rest();
  h.clock += 5000;
  h.answers = deferred();
  const pending = h.controller.hold('tool');
  assert.deepEqual(h.events, ['thaw 10,11,12', 'answers?'], 'The thaw is synchronous with the request');
  assert.deepEqual(h.controller.status(), { kind: 'resting' }, 'Health keeps vouching until DevTools answers');
  h.clock += 7;
  h.answers.resolve(true);
  const lease = await pending;
  assert.equal(lease.resumedMs, 7);
  assert.deepEqual(h.events, ['thaw 10,11,12', 'answers?', 'unmark']);
  assert.deepEqual(h.lines, ['BPANE_BROWSER_RESUMED reason=tool resumeMs=7 restedSeconds=5']);
  await h.idle(600);
  assert.equal(h.controller.status().kind, 'awake', 'No rest under a running call');
  lease.release();
});

test('wakes that arrive together, or while a resume waits for DevTools, share one resume', async () => {
  const h = new Harness();
  await h.rest();
  h.answers = deferred();
  const viewer = h.controller.wake('viewer');
  const tool = h.controller.hold('tool');
  const download = h.controller.hold('download');
  h.clock += 12;
  h.answers.resolve(true);
  const [viewerMs, toolLease, downloadLease] = await Promise.all([viewer, tool, download]);
  assert.deepEqual([viewerMs, toolLease.resumedMs, downloadLease.resumedMs], [12, 12, 12]);
  assert.equal(h.events.filter(event => event.startsWith('thaw')).length, 1);
  assert.deepEqual(h.lines, ['BPANE_BROWSER_RESUMED reason=viewer resumeMs=12 restedSeconds=0']);
  assert.equal(await h.controller.wake('viewer'), 0, 'An awake browser answers at once');
  toolLease.release(); downloadLease.release();
});

test('a wake while a rest is being decided cancels that rest', async () => {
  const h = new Harness();
  h.readyGate = deferred();
  h.clock += 61_000;
  const tick = h.controller.tick();
  await turns();
  assert.deepEqual(h.events, ['ready?']);
  assert.equal(await h.controller.wake('viewer'), 0);
  h.readyGate.resolve();
  await tick;
  assert.deepEqual(h.events, ['ready?'], 'Nothing was frozen');
  assert.equal(h.controller.status().kind, 'awake');
  const held = new Harness();
  held.readyGate = deferred();
  held.clock += 61_000;
  const second = held.controller.tick();
  await turns();
  const lease = await held.controller.hold('tool');
  lease.release(); // a hold that already ended still counts as activity during the decision
  held.readyGate.resolve();
  await second;
  assert.deepEqual(held.events, ['ready?']);
});

test('ticks never overlap', async () => {
  const h = new Harness();
  h.readyGate = deferred();
  h.clock += 61_000;
  const first = h.controller.tick();
  await turns();
  await h.controller.tick();
  h.readyGate.resolve();
  await first;
  assert.deepEqual(h.events, ['ready?', 'freeze', 'marker 10,11,12']);
});

test('a resting browser wakes for a viewer that reached the gateway without a bootstrap, a stop or a lost browser', async () => {
  const viewer = new Harness();
  await viewer.rest();
  await viewer.controller.tick();
  assert.deepEqual(viewer.events, [], 'Still resting without a viewer');
  viewer.viewers = 1;
  await viewer.controller.tick();
  assert.deepEqual(viewer.lines, ['BPANE_BROWSER_RESUMED reason=viewer-connected resumeMs=0 restedSeconds=0']);
  viewer.viewers = 0;
  await viewer.idle(59);
  assert.equal(viewer.controller.status().kind, 'awake', 'The idle time starts again at the wake');
  const stop = new Harness();
  await stop.rest();
  stop.stopping = true;
  await stop.controller.tick();
  assert.match(stop.lines.join(), /reason=shutdown/);
  const lost = new Harness();
  await lost.rest();
  lost.intact = false;
  await lost.controller.tick();
  assert.match(lost.lines.join(), /reason=browser-exited/);
  assert.deepEqual(lost.events, ['thaw 10,11,12', 'answers?', 'unmark']);
});

test('a stop that begins during the freeze resumes at once, and shutdown resumes a resting browser', async () => {
  const h = new Harness();
  h.ports.tree.freeze = () => { h.stopping = true; h.events.push('freeze'); return h.tree; };
  h.clock += 61_000;
  await h.controller.tick();
  await turns();
  assert.deepEqual(h.events, ['ready?', 'freeze', 'marker 10,11,12', 'thaw 10,11,12', 'answers?', 'unmark']);
  assert.match(h.lines.at(-1) ?? '', /^BPANE_BROWSER_RESUMED reason=shutdown /);
  const down = new Harness();
  await down.rest();
  await down.controller.shutdown();
  assert.equal(down.controller.status().kind, 'awake');
  await new Harness().controller.shutdown(); // awake: nothing to do
});

test('no browser to freeze, an unwritable marker or a resume DevTools never answers end awake and logged', async () => {
  const none = new Harness();
  none.tree = undefined;
  await none.idle();
  assert.equal(none.controller.status().kind, 'awake');
  assert.deepEqual(none.lines, [awake('no-browser', 'no running Chromium was found')]);
  const marker = new Harness();
  marker.failMarker = true;
  await marker.idle();
  assert.deepEqual(marker.events, ['ready?', 'freeze', 'thaw 10,11,12']);
  assert.equal(marker.controller.status().kind, 'awake');
  assert.match(marker.lines.join(), /could not record the frozen browser/);
  const silent = new Harness();
  await silent.rest();
  silent.answers = deferred();
  silent.answers.resolve(false);
  await silent.controller.wake('tool');
  assert.match(silent.lines.join(), /^BPANE_BROWSER_RESUMED reason=tool resumeMs=0 restedSeconds=0 devtools=unanswered$/);
  assert.equal(silent.controller.status().kind, 'awake');
});

test('the awake tick interval follows the idle time within two and fifteen seconds', () => {
  const ports = new Harness().ports;
  assert.equal(new IdleSuspend(10, ports).nextTickMs(), 2500);
  assert.equal(new IdleSuspend(4, ports).nextTickMs(), 2000);
  assert.equal(new IdleSuspend(600, ports).nextTickMs(), 15000);
  assert.throws(() => new IdleSuspend(0, ports), RangeError);
});
