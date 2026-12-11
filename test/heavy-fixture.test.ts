import assert from 'node:assert/strict';
import { test } from 'node:test';
import { runInNewContext } from 'node:vm';
import { randomUUID } from 'node:crypto';
import { HeavyFixture, type HeavyState } from '../scripts/render-pilot/heavy-fixture.ts';
import { HeavySummary } from '../scripts/render-pilot/heavy-summary.ts';

type Listener = (event?: object) => void;
// Just enough of an element for the fixture: a tree, a style bag and the few canvas/image calls it makes.
class FakeElement {
  id = ''; textContent = ''; src = ''; width = 0; height = 0; clientWidth = 1280; clientHeight = 633; offsetHeight = 18240;
  children: FakeElement[] = []; parent: FakeElement | null = null; style: Record<string, string> = { cssText: '', overflowAnchor: '' };
  readonly page: FakePage;
  constructor(page: FakePage) { this.page = page; }
  append(...nodes: FakeElement[]): void { for (const node of nodes) { node.parent = this; this.children.push(node); } }
  prepend(node: FakeElement): void { node.parent = this; this.children.unshift(node); }
  remove(): void { if (this.parent) this.parent.children = this.parent.children.filter(child => child !== this); this.parent = null; }
  animate(): { cancel(): void } { this.page.animations++; return { cancel: () => { this.page.animations--; } }; }
  getContext(): object | null { return this.page.context2d; }
  toDataURL(): string { return 'data:image/png;base64,AA=='; }
  decode(): Promise<void> { return this.page.decode(); }
}
// The page globals HeavyFixture.install reads, with a clock, animation frames and timers the test advances itself.
class FakePage {
  time = 1000; scrollY = 160; visibility = 'visible'; focused = true; animations = 0; id = 0;
  // Every canvas call is accepted; gradients come back as objects that accept colour stops.
  context2d: object | null = new Proxy({}, { get: () => () => ({ addColorStop() {} }), set: () => true });
  decode = (): Promise<void> => Promise.resolve();
  frames = new Map<number, (now: number) => void>(); timers = new Map<number, { run: () => void; ms: number }>();
  listeners = { document: new Map<string, Set<Listener>>(), window: new Map<string, Set<Listener>>() };
  body = new FakeElement(this); root = new FakeElement(this);
  state: { token: string; heavy?: HeavyState } = { token: randomUUID() };
  sandbox: object;
  constructor() {
    const target = (scope: 'document' | 'window') => ({
      addEventListener: (name: string, listener: Listener) => { this.listeners[scope].set(name, (this.listeners[scope].get(name) ?? new Set()).add(listener)); },
      removeEventListener: (name: string, listener: Listener) => { this.listeners[scope].get(name)?.delete(listener); } });
    this.sandbox = { window: { __renderPilot: this.state }, innerHeight: 633, args: { token: this.state.token }, performance: { now: () => this.time },
      document: { body: this.body, documentElement: this.root, hasFocus: () => this.focused, createElement: () => new FakeElement(this),
        getElementById: (id: string) => this.body.children.find(child => child.id === id) ?? null, ...target('document') },
      ...target('window'), scrollTo: ({ top }: { top: number }) => { this.scrollY = top; },
      requestAnimationFrame: (run: (now: number) => void) => { this.frames.set(++this.id, run); return this.id; },
      setTimeout: (run: () => void, ms: number) => { this.timers.set(++this.id, { run, ms }); return this.id; },
      clearTimeout: (id: number) => this.timers.delete(id) };
    Object.defineProperty(this.sandbox, 'scrollY', { get: () => this.scrollY });
    Object.defineProperty((this.sandbox as { document: object }).document, 'visibilityState', { get: () => this.visibility });
  }
  install(token: string = this.state.token): unknown { return runInNewContext(`(${HeavyFixture.install})({ token: ${JSON.stringify(token)} })`, this.sandbox); }
  // The record as the pilot receives it: JSON, as cdp.ts returns it by value.
  get heavy(): HeavyState { return JSON.parse(JSON.stringify(this.state.heavy)) as HeavyState; }
  run(name: string) { return HeavySummary.run({ ...this.heavy, rejectedInputs: 0 }, name); }
  emit(scope: 'document' | 'window', name: string, event?: object): void { for (const listener of [...this.listeners[scope].get(name) ?? []]) listener(event); }
  async key(key: string, extra: object = {}): Promise<void> {
    this.emit('document', 'keydown', { key, repeat: false, isTrusted: true, preventDefault() {}, ...extra });
    await new Promise(resolve => setImmediate(resolve)); // The first animation frame is requested after the workload's ready promise.
  }
  frame(ms = 20): void { this.time += ms; const due = [...this.frames.values()]; this.frames.clear(); due.forEach(run => run(this.time)); }
  listening(scope: 'document' | 'window', name: string): number { return this.listeners[scope].get(name)?.size ?? 0; }
  // Nothing of a finished workload may remain: no element, frame, timer or temporary listener.
  assertStatic(): void {
    assert.equal(this.body.children.length, 0); assert.equal(this.frames.size, 0); assert.equal(this.timers.size, 0);
    assert.equal(this.listening('document', 'visibilitychange') + this.listening('window', 'wheel') + this.listening('window', 'scroll'), 0);
    assert.equal(this.scrollY, 160); assert.equal(this.root.style.overflowAnchor, ''); assert.equal(this.heavy.active, null);
    assert.equal(this.animations, 0, 'An endless animation outlived its workload');
  }
}

test('heavy fixture installs once, and only on the owned synthetic page', () => {
  const page = new FakePage();
  assert.throws(() => page.install(randomUUID()), /Unowned/);
  assert.equal(page.install(), true);
  assert.throws(() => page.install(), /occupied/);
  assert.deepEqual(page.heavy, { active: null, rejectedInputs: 0, runs: [] });
});

test('only a trusted, focused key press starts a workload, once and never overlapping', async () => {
  const page = new FakePage(); page.install();
  await page.key('h', { isTrusted: false });
  page.focused = false; await page.key('h'); page.focused = true;
  assert.deepEqual(page.heavy, { active: null, rejectedInputs: 2, runs: [] });
  await page.key('h', { repeat: true }); await page.key('x'); await page.key('toString');
  assert.deepEqual(page.heavy, { active: null, rejectedInputs: 2, runs: [] });
  await page.key('h');
  assert.equal(page.heavy.active, 'layers'); assert.equal(page.animations, 8);
  assert.equal(page.body.children[0]?.id, 'pilot-heavy');
  await page.key('j'); await page.key('h');
  assert.equal(page.heavy.rejectedInputs, 4); assert.equal(page.heavy.runs.length, 1);
  while (page.heavy.active) page.frame();
  await page.key('h'); // A finished workload cannot be started again.
  assert.equal(page.heavy.rejectedInputs, 5); assert.equal(page.heavy.runs.length, 1);
  assert.throws(() => HeavySummary.settled(page.heavy), /rejected an input/);
  page.assertStatic();
});

test('a timed workload counts its own frames for three seconds and then restores the static page', async () => {
  for (const [key, name] of [['h', 'layers'], ['j', 'canvas'], ['k', 'repaint']] as const) {
    const page = new FakePage(); page.install();
    page.time += 7; await page.key(key);
    assert.equal(page.heavy.runs[0]?.phase, 'preparing');
    for (let frame = 0; frame < 150; frame++) page.frame();
    assert.equal(page.heavy.active, name); assert.equal(page.body.children.length, 1);
    page.frame();
    const run = page.run(name);
    assert.deepEqual({ ...run, intervalsMs: run.intervalsMs.length }, { name, phase: 'done', end: 'completed', prepareMs: 20, windowMs: 3000, frames: 151,
      intervalsMs: 150, intervalsDropped: 0, hiddenFrames: 0, visibilityChanges: 0, scroll: null });
    assert(run.intervalsMs.every(interval => interval === 20));
    assert.deepEqual(HeavySummary.producer(run).invalid, []);
    page.frame(); page.assertStatic();
  }
});

test('frame intervals beyond the bound are counted, not stored', async () => {
  const page = new FakePage(); page.install(); await page.key('h');
  while (page.heavy.active) page.frame(5);
  const run = page.run('layers');
  assert.equal(run.frames, 601); assert.equal(run.intervalsMs.length, 512); assert.equal(run.intervalsDropped, 88);
});

test('two frames that share a timestamp are both counted, with an interval of zero', async () => {
  const page = new FakePage(); page.install(); await page.key('h');
  page.frame(); page.frame(0); page.frame(0.04); page.frame(); // The second and third arrive within the 0.1 ms the page records.
  while (page.heavy.active) page.frame();
  const run = page.run('layers'), producer = HeavySummary.producer(run);
  assert.deepEqual(run.intervalsMs.slice(0, 3), [0, 0, 20]);
  assert.equal(run.intervalsMs.length, run.frames - 1);
  assert.deepEqual([producer.zeroIntervals, producer.negativeIntervals, producer.invalid], [2, 0, []]);
  page.assertStatic();
});

test('a hidden producer is recorded and invalidates the sample', async () => {
  const page = new FakePage(); page.install(); await page.key('k');
  for (let frame = 0; frame < 10; frame++) page.frame();
  page.visibility = 'hidden'; page.emit('document', 'visibilitychange'); page.frame(); page.frame(1000);
  page.visibility = 'visible'; page.emit('document', 'visibilitychange');
  while (page.heavy.active) page.frame();
  const run = page.run('repaint');
  assert.equal(run.visibilityChanges, 2); assert.equal(run.hiddenFrames, 2);
  assert.deepEqual(HeavySummary.producer(run).invalid, ['producer-hidden']);
  page.assertStatic();
});

test('the deadline ends a workload whose frames never run, and a failed build leaves nothing behind', async () => {
  const stalled = new FakePage(); stalled.install(); await stalled.key('h');
  const deadline = [...stalled.timers.values()].find(timer => timer.ms === 9000);
  assert(deadline); deadline.run();
  assert.equal(stalled.run('layers').end, 'deadline');
  assert.deepEqual(HeavySummary.producer(stalled.run('layers')).invalid, ['ended-by-deadline', 'short-window']);
  stalled.frame(); stalled.assertStatic(); // The frame that finally arrives finds the workload gone and requests nothing.

  const broken = new FakePage(); broken.install(); broken.context2d = null; await broken.key('j');
  assert.equal(broken.run('canvas').end, 'error'); broken.assertStatic();
  const undecoded = new FakePage(); undecoded.install(); undecoded.decode = () => Promise.reject(new Error('decode'));
  await undecoded.key('l');
  assert.equal(undecoded.run('scroll').end, 'error'); undecoded.assertStatic();
});

test('the scroll window spans real wheel input only, then the page returns to its previous scroll position', async () => {
  const page = new FakePage(); page.install(); await page.key('l');
  assert.equal(page.body.children[0]?.id, 'pilot-heavy'); assert.equal(page.body.children[0]?.children.length, 40);
  assert.equal(page.root.style.overflowAnchor, 'none'); assert.equal(page.scrollY, 0);
  for (let frame = 0; frame < 5; frame++) page.frame(); // No wheel input yet: the window has not opened.
  assert.equal(page.heavy.runs[0]?.phase, 'preparing'); assert.equal(page.heavy.runs[0]?.frames, 0);
  for (let step = 0; step < 100; step++) {
    page.emit('window', 'wheel'); page.scrollY += step < 75 ? 64 : -64; page.emit('window', 'scroll'); page.frame(30);
  }
  assert.equal(page.heavy.runs[0]?.phase, 'running');
  for (let frame = 0; frame < 23; frame++) page.frame(30);
  assert.equal(page.heavy.active, 'scroll'); // Still within the quiet period after the last movement.
  page.frame(30);
  const run = page.run('scroll');
  // The quiet frames are not part of the window: it closes at the last frame that moved.
  assert.deepEqual({ ...run, intervalsMs: run.intervalsMs.length }, { name: 'scroll', phase: 'done', end: 'completed', prepareMs: 130, windowMs: 2970,
    frames: 100, intervalsMs: 99, intervalsDropped: 0, hiddenFrames: 0, visibilityChanges: 0,
    scroll: { wheels: 100, events: 100, leadPx: 64, distancePx: 6336, maxY: 4800, rangePx: 18240 - 633, restored: true } });
  assert.deepEqual(HeavySummary.producer(run).invalid, []);
  page.assertStatic();
});
