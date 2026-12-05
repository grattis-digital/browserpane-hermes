import test, { type TestContext } from 'node:test';
import assert from 'node:assert/strict';
import { EventEmitter } from 'node:events';
import type { Page } from 'playwright-core';
import { CompactBrowserFixture as Fixture } from './compact-browser-fixture.ts';
import { SharedBrowser, type SharedContext } from '../server/compact/browser.ts';
import { TabState } from '../server/compact/tab-state.ts';
import { ActionSteps } from '../server/compact/action-steps.ts';
import type { PaneTab } from '../server/compact/contract-types.ts';

const fixture = (t: TestContext, urls?: string[]) => { const f = new Fixture(urls); t.after(() => f.close()); return f; };
const turns = async (count = 5) => { for (let turn = 0; turn < count; turn++) await new Promise(setImmediate); };
const deferred = () => {
  let resolve!: () => void; // assigned synchronously by the Promise executor
  const promise = new Promise<void>(done => { resolve = done; }); return { promise, resolve };
};
/** A CDP link that, like Playwright's, reports `disconnected` for a lost connection and for its own close(). */
function link() {
  const events = new EventEmitter(); let connected = true;
  return { on: (name: 'disconnected', listener: () => void) => events.on(name, listener),
    off: (name: 'disconnected', listener: () => void) => events.off(name, listener), isConnected: () => connected,
    close: async () => { connected = false; events.emit('disconnected'); },
    lose: () => { connected = false; events.emit('disconnected'); }, listeners: () => events.listenerCount('disconnected') };
}
// A context without pages: these tests only reach the page subscription of SharedBrowser.
const emptyContext = () => Object.assign(new EventEmitter(), { pages: () => [] }) as unknown as SharedContext;
const shared = (connection: ReturnType<typeof link>) => new SharedBrowser(connection, emptyContext(), async () => '/synthetic/file', '/synthetic');
/** A dialog that somebody else already closed: Chromium refuses to handle it again. */
const closedElsewhere = () => {
  const refuse = async () => { throw new Error('Protocol error (Page.handleJavaScriptDialog): No dialog is showing'); };
  return { type: () => 'alert', message: () => 'Synthetic dialog', accept: refuse, dismiss: refuse };
};

test('a lost CDP connection is reported once; a deliberate disconnect is not a loss', async () => {
  const lost = link(); let losses = 0;
  shared(lost).start(() => { losses++; });
  lost.lose(); assert.equal(losses, 1);
  const stopped = link(), browser = shared(stopped);
  browser.start(() => { losses++; });
  await browser.disconnect();
  assert.equal(losses, 1); assert.equal(stopped.listeners(), 0);
  const dead = link(); dead.lose();
  shared(dead).start(() => { losses++; });
  assert.equal(losses, 2, 'A link that died before start() is reported as soon as it is watched');
});

test('disconnect before start releases the link without touching an absent page subscription', async () => {
  const connection = link();
  await shared(connection).disconnect();
  assert.equal(connection.isConnected(), false);
});

test('a dialog closed outside MCP stops poisoning the tab once handling it fails', async t => {
  const f = fixture(t), a = f.session(), b = f.session();
  f.page(0).emit('dialog', closedElsewhere());
  const stale = await f.call(a, 'pane_view');
  assert.equal(stale.dialog?.type, 'alert');
  const handled = await f.call(a, 'pane_act', { lease: stale.lease, request: 1, tab: stale.tab, view: stale.view,
    steps: [{ op: 'dialog', accept: true }] });
  assert.match(handled.error?.message ?? '', /No dialog is showing/); assert.equal(handled.completed, 0);
  assert.equal(handled.observation?.dialog, undefined, 'The failed attempt already observes the real page');
  for (const session of [a, b]) {
    const view = await f.call(session, 'pane_view');
    assert.equal(view.dialog, undefined); assert.match(Fixture.text(view), /Synthetic shared tab/);
  }
  const fresh = await f.call(a, 'pane_view');
  const moved = await f.call(a, 'pane_act', { lease: fresh.lease, request: 2, tab: fresh.tab, view: fresh.view,
    steps: [{ op: 'navigate', url: 'https://fixture.test/after-dialog' }] });
  assert.equal(moved.error, undefined); assert.equal(moved.completed, 1);
});

test('a dialog-suspended action is released too when that dialog was closed outside MCP', async t => {
  const f = fixture(t), tab = f.browser.tab(), input = deferred();
  const suspended = await tab.act(() => { f.page(0).emit('dialog', closedElsewhere()); return input.promise; });
  assert.equal(suspended.modal, true);
  input.resolve(); // the person clicked OK in the viewer, so the suspended click completed
  await assert.rejects(tab.handleDialog(true), /No dialog is showing/);
  assert.equal(tab.dialog, undefined);
  assert.deepEqual(await tab.act(() => {}), {});
});

test('a URL longer than the reported 4096 characters keeps its tab usable', async t => {
  const f = fixture(t, [`https://fixture.test/?q=${'x'.repeat(5000)}`]), session = f.session();
  const view = await f.call(session, 'pane_view');
  assert.equal(view.url.length, 4096);
  const cached = await f.call(session, 'pane_view', { state: view.state, detail: 'controls' });
  assert.equal(cached.error, undefined); assert.equal(cached.state, view.state);
  const acted = await f.call(session, 'pane_act', { lease: view.lease, request: 1, tab: view.tab, view: cached.view,
    steps: [{ op: 'activate' }], observe: 'none' });
  assert.equal(acted.error, undefined); assert.equal(acted.completed, 1);
  const fresh = await f.call(session, 'pane_view');
  f.page(0).address = `https://fixture.test/?q=${'y'.repeat(5000)}`; // a URL change inside the reported part still counts
  assert.equal((await f.call(session, 'pane_view', { state: fresh.state })).error?.code, 'STALE_STATE');
  assert.equal((await f.call(session, 'pane_act', { lease: view.lease, request: 2, tab: view.tab, view: fresh.view,
    steps: [{ op: 'activate' }], observe: 'none' })).error?.code, 'STALE_VIEW');
});

test('a forwarded download is deleted from the artifact directory after success and after failure', async t => {
  const unhandled: unknown[] = [], record = (reason: unknown) => { unhandled.push(reason); };
  process.on('unhandledRejection', record); t.after(() => process.off('unhandledRejection', record));
  for (const [forwards, deletes] of [[true, true], [false, true], [true, false]] as const) {
    const page = Object.assign(new EventEmitter(), { setDefaultTimeout() {}, setDefaultNavigationTimeout() {} });
    // TabState only subscribes to this page and sets its timeouts here.
    const tab = new TabState('t1', page as unknown as Page), order: string[] = [];
    tab.attach(async () => { order.push('forward'); if (!forwards) throw new Error('Synthetic copy failure'); return '/synthetic/report.bin'; }, '/synthetic');
    page.emit('download', { suggestedFilename: () => 'report.bin',
      delete: async () => { order.push('delete'); if (!deletes) throw new Error('Synthetic unlink failure'); } });
    await turns();
    assert.deepEqual(order, ['forward', 'delete']);
    assert.deepEqual(tab.metadata().downloads, [forwards ? { file: '/synthetic/report.bin', status: 'complete' } : { file: 'report.bin', status: 'failed' }]);
  }
  assert.deepEqual(unhandled, []);
});

test('wait.url matches the normalised form of the given URL, not its spelling', async () => {
  const steps = new ActionSteps({ popupVersion: 0, closeTab: async () => {} }, { resolve: async () => [] });
  const matches = async (expected: string, actual: string) => {
    let matched: boolean | undefined;
    const tab = { page: { waitForURL: async (predicate: (url: URL) => boolean) => { matched = predicate(new URL(actual)); } } };
    // The one hand-off of this double: wait() reaches only page.waitForURL for a URL condition.
    await steps.wait(tab as unknown as PaneTab, { url: expected, timeoutMs: 1000 });
    return matched;
  };
  assert.equal(await matches('https://example.com', 'https://example.com/'), true);
  assert.equal(await matches('HTTPS://EXAMPLE.com:443/a/../done', 'https://example.com/done'), true);
  assert.equal(await matches('https://example.com/done', 'https://example.com/done'), true);
  assert.equal(await matches('https://example.com/done', 'https://example.com/done?x=1'), false);
  assert.equal(await matches('https://example.com/done', 'https://example.com/done#part'), false);
  assert.equal(await matches('about:blank', 'about:blank'), true);
});

test('a title that never arrives cannot hold a finished capture and the shared queue', async t => {
  const f = fixture(t), session = f.session();
  t.mock.timers.enable({ apis: ['setTimeout'] });
  f.page(0).title = () => new Promise<string>(() => {});
  let code: string | undefined, settled = false;
  const pending = f.call(session, 'pane_view').then(view => { settled = true; code = view.error?.code; });
  await turns(); assert.equal(settled, false);
  t.mock.timers.tick(3000); await turns();
  assert.equal(settled, true); assert.equal(code, 'BROWSER_ERROR');
  await pending;
});
