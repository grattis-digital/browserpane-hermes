import test, { type TestContext } from 'node:test';
import assert from 'node:assert/strict';
import { EventEmitter } from 'node:events';
import type { Page } from 'playwright-core';
import { FocusLease, type FocusSession, type FocusTimers } from '../server/compact/focus-lease.ts';
import { CompactRuntime } from '../server/compact/main.ts';
import { CompactBrowserFixture as Fixture } from './compact-browser-fixture.ts';
import type { PaneFocus, TimingRecord } from '../server/compact/contract-types.ts';
import { PaneMetrics } from '../server/compact/metrics.ts';

/** Timers that fire only when a test advances the clock. */
class ManualTimers implements FocusTimers {
  now = 0;
  readonly #due = new Map<object, { at: number; callback: () => void }>();
  readonly setTimeout = (callback: () => void, ms: number): NodeJS.Timeout => {
    const timer = { unref() { return timer; } };
    this.#due.set(timer, { at: this.now + ms, callback });
    // The double carries only the member FocusLease calls besides clearTimeout.
    return timer as unknown as NodeJS.Timeout;
  };
  readonly clearTimeout = (timer: NodeJS.Timeout): void => { this.#due.delete(timer); };
  get pending(): number { return this.#due.size; }
  advance(ms: number): void {
    this.now += ms;
    for (const [timer, { at, callback }] of [...this.#due]) if (at <= this.now) { this.#due.delete(timer); callback(); }
  }
}

/** A page as FocusLease sees it, with the DevTools sessions opened for it. */
class FocusPage extends EventEmitter {
  closed = false;
  readonly commands: boolean[] = [];
  detached = 0;
  isClosed(): boolean { return this.closed; }
  close(): void { this.closed = true; this.emit('close'); }
}

const settled = () => new Promise(resolve => setImmediate(resolve));

function lease(t: TestContext, open?: (page: FocusPage) => Promise<FocusSession>) {
  const timers = new ManualTimers();
  let opened = 0;
  const focus = new FocusLease({ holdMs: 1000, jobLimitMs: 5000, timers, open: async page => {
    opened++;
    // The hand-off of the double: FocusLease reaches only isClosed, on and off of the Page it was given.
    const target = page as unknown as FocusPage;
    if (open) return open(target);
    return { send: async (_method, params) => { target.commands.push(params.enabled); }, detach: async () => { target.detached++; } };
  } });
  t.after(() => focus.close());
  // The double stands in for the Page members FocusLease calls.
  const page = (value: FocusPage) => value as unknown as Page;
  return { focus, timers, page, opened: () => opened };
}

test('a tab stays engaged for the job and the hold after it, with one session, then the session is detached', async t => {
  const { focus, timers, page, opened } = lease(t), tab = new FocusPage();
  await focus.engage(page(tab));
  await focus.engage(page(tab));
  assert.deepEqual(tab.commands, [true]); assert.equal(opened(), 1); assert.equal(focus.engaged, 1);
  focus.settle();
  timers.advance(999); await settled();
  assert.equal(tab.detached, 0, 'still held');
  await focus.engage(page(tab)); focus.settle();
  assert.equal(opened(), 1, 'a call within the hold reuses the engagement');
  timers.advance(999); await settled(); assert.equal(tab.detached, 0, 'the hold restarts with each job');
  timers.advance(1); await settled();
  assert.equal(tab.detached, 1); assert.equal(focus.engaged, 0); assert.equal(timers.pending, 0);
  await focus.engage(page(tab));
  assert.equal(opened(), 2, 'a later job engages anew'); assert.deepEqual(tab.commands, [true, true]);
});

test('a job that never settles cannot keep a tab engaged beyond the job limit', async t => {
  const { focus, timers, page } = lease(t), tab = new FocusPage();
  await focus.engage(page(tab));
  timers.advance(4999); await settled(); assert.equal(tab.detached, 0);
  await focus.engage(page(tab));
  timers.advance(1); await settled();
  assert.equal(tab.detached, 1, 'engaging again in the same job does not extend the limit');
  focus.settle(); assert.equal(timers.pending, 0, 'settling a released tab arms nothing');
});

test('only the tabs of the settled job get the hold; closing a tab or the lease ends its engagement', async t => {
  const { focus, timers, page } = lease(t), first = new FocusPage(), second = new FocusPage(), third = new FocusPage();
  await focus.engage(page(first)); focus.settle();
  await focus.engage(page(second));
  timers.advance(1000); await settled();
  assert.equal(first.detached, 1); assert.equal(second.detached, 0, 'the running job keeps its tab');
  second.close(); await settled();
  assert.equal(second.detached, 1); assert.equal(focus.engaged, 0); assert.equal(second.listenerCount('close'), 0);
  await focus.engage(page(third)); focus.close(); await settled();
  assert.equal(third.detached, 1); assert.equal(timers.pending, 0);
  await focus.engage(page(new FocusPage())); assert.equal(focus.engaged, 0, 'a closed lease engages nothing');
  const closed = new FocusPage(); closed.closed = true;
  const { focus: other, opened } = lease(t);
  await other.engage(page(closed)); assert.equal(opened(), 0);
});

test('a tab whose renderer does not answer is not a tool failure, and its late session is still detached', async t => {
  let answer!: () => void; // assigned synchronously by the Promise executor below
  const late = new Promise<void>(resolve => { answer = resolve; });
  const { focus, timers, page } = lease(t, async target => ({
    send: async () => { await late; target.commands.push(true); }, detach: async () => { target.detached++; } }));
  const tab = new FocusPage();
  t.mock.timers.enable({ apis: ['setTimeout'] });
  const engaged = focus.engage(page(tab));
  await settled(); t.mock.timers.tick(3000);
  await engaged; // the renderer deadline passed: the job goes on without the emulation
  t.mock.timers.reset();
  answer(); focus.settle(); timers.advance(1000); await settled(); await settled();
  assert.deepEqual(tab.commands, [true]); assert.equal(tab.detached, 1);
  const { focus: failing, page: wrap } = lease(t, async () => { throw new Error('Target closed'); });
  await failing.engage(wrap(new FocusPage())); assert.equal(failing.engaged, 1);
});

test('a session that opens after the renderer deadline gets no command and is detached at once', async t => {
  let open!: () => void; // assigned synchronously by the Promise executor below
  const opened = new Promise<void>(resolve => { open = resolve; });
  const { focus, page } = lease(t, async target => {
    await opened;
    return { send: async () => { target.commands.push(true); }, detach: async () => { target.detached++; } };
  });
  const tab = new FocusPage();
  t.mock.timers.enable({ apis: ['setTimeout'] });
  const engaged = focus.engage(page(tab));
  await settled(); t.mock.timers.tick(3000);
  await engaged;
  t.mock.timers.reset();
  open(); await settled(); await settled();
  assert.deepEqual(tab.commands, []); assert.equal(tab.detached, 1);
});

/** Records the order of engagements, settlements and browser work for one session. */
function recorded(t: TestContext) {
  const f = new Fixture(['https://fixture.test/first', 'https://fixture.test/second'], 2);
  t.after(() => f.close());
  const events: string[] = [], timings: TimingRecord[] = [];
  const focus: PaneFocus = { engage: async page => { events.push(`engage:${f.pages.findIndex(candidate => candidate === page as object)}`); },
    settle: () => { events.push('settle'); } };
  for (const [index, page] of f.pages.entries()) {
    const capture = page._snapshotForAI.bind(page);
    page._snapshotForAI = async options => { events.push(`snapshot:${index}`); return capture(options); };
  }
  const metrics = new PaneMetrics({ enabled: true, sink: line => { timings.push(JSON.parse(line)); } });
  return { f, events, timings, session: f.session({ focus, metrics }) };
}

test('tools engage the tab they work in before touching it, listing engages nothing, and every job settles', async t => {
  const { f, events, timings, session } = recorded(t);
  await f.call(session, 'pane_tabs');
  assert.deepEqual(events.splice(0), ['settle']);
  const view = await f.call(session, 'pane_view', { tab: 't2' });
  assert.deepEqual(events.splice(0), ['engage:1', 'snapshot:1', 'settle']);
  const projected = await f.call(session, 'pane_view', { state: view.state, limit: 5 });
  assert.deepEqual(events.splice(0), ['settle'], 'a reprojection does not touch the page');
  const navigated = await f.call(session, 'pane_act', { lease: view.lease, request: 1, tab: 't2', view: projected.view,
    steps: [{ op: 'navigate', url: 'https://fixture.test/next' }] });
  assert.equal(navigated.completed, 1, JSON.stringify(navigated));
  assert.deepEqual(events.splice(0), ['engage:1', 'engage:1', 'snapshot:1', 'settle']);
  const stale = await f.call(session, 'pane_act', { lease: view.lease, request: 2, tab: 't2', view: projected.view,
    steps: [{ op: 'navigate', url: 'https://fixture.test/again' }] });
  assert.equal(stale.error?.code, 'STALE_VIEW');
  assert.deepEqual(events.splice(0), ['settle'], 'a failed job settles too');
  assert.deepEqual(f.pages.map(page => page.activations), [0, 0], 'no tab was activated');
  // The timing record carries the engagement only for calls that engaged.
  assert.deepEqual(timings.map(record => [record.tool, typeof record.focusMs]), [['pane_tabs', 'undefined'],
    ['pane_view', 'number'], ['pane_view', 'undefined'], ['pane_act', 'number'], ['pane_act', 'undefined']]);
});

test('image and read engage their tab before Chromium is asked', async t => {
  const { f, events, session } = recorded(t);
  const page = f.page(1);
  page.snapshotText = '- table "Totals" [ref=e1]';
  const view = await f.call(session, 'pane_view', { tab: 't2' }); events.length = 0;
  const handle = { evaluate: async () => { events.push('read'); return { text: 'synthetic', total: 9 }; }, dispose: async () => {} };
  // The doubles carry only the Page and Locator members pane_image and pane_read call.
  Object.assign(page, {
    screenshot: async () => { events.push('screenshot'); return Buffer.from('jpeg'); },
    locator: () => ({ elementHandle: async () => handle, screenshot: async () => { events.push('screenshot'); return Buffer.from('jpeg'); } }),
  });
  const image = await session.callTool('pane_image', { tab: 't2', view: view.view });
  assert.equal(image.isError, undefined);
  assert.deepEqual(events.splice(0), ['engage:1', 'screenshot', 'settle']);
  const read = await session.callTool('pane_read', { tab: 't2', view: view.view, ref: 'e1', mode: 'text' });
  assert.equal(read.isError, undefined, JSON.stringify(read));
  assert.deepEqual(events.splice(0), ['engage:1', 'read', 'settle']);
});

test('the background tab setting is validated before the engine connects', async () => {
  await assert.rejects(CompactRuntime.create({ endpoint: 'http://127.0.0.1:9', backgroundTabs: 'paused' }),
    /BPANE_BACKGROUND_TABS must be throttle or run/);
});
