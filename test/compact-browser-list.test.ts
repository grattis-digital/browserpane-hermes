import test, { type TestContext } from 'node:test';
import assert from 'node:assert/strict';
import { CompactBrowserFixture as Fixture } from './compact-browser-fixture.ts';

const fixture = (t: TestContext) => { const f = new Fixture(); t.after(() => f.close()); return f; };
const deferred = () => {
  let resolve!: (title: string) => void, reject!: (reason: Error) => void; // both assigned synchronously by the Promise executor
  const promise = new Promise<string>((yes, no) => { resolve = yes; reject = no; });
  return { promise, resolve, reject };
};

test('listing drops a title rejected by confirmed tab closure and marks the surviving default', async t => {
  const f = fixture(t), title = deferred();
  assert.equal(f.browser.tab().id, 't1');
  f.page(0).title = () => title.promise;
  const listing = f.browser.list();
  await f.page(0).close();
  title.reject(new Error('Target page has been closed'));
  assert.deepEqual((await listing).map(tab => [tab.tab, tab.default]), [['t2', true]]);
  assert.equal(f.browser.tab().id, 't2');
  assert.equal(f.creations, 0); assert.equal(f.page(1).activations, 0);
});

test('one bounded event turn reconciles a close notification after its rejected title', async t => {
  const f = fixture(t), title = deferred();
  f.page(0).title = () => title.promise;
  const listing = f.browser.list();
  title.reject(new Error('Target page has been closed'));
  setImmediate(() => { void f.page(0).close(); });
  assert.deepEqual((await listing).map(tab => [tab.tab, tab.default]), [['t2', true]]);
});

test('listing drops an already successful title when that page closes while another title is pending', async t => {
  const f = fixture(t), first = deferred(), second = deferred();
  assert.equal(f.browser.tab().id, 't1');
  f.page(0).title = () => first.promise; f.page(1).title = () => second.promise;
  const listing = f.browser.list();
  first.resolve('Title read before closure');
  await Promise.resolve(); await f.page(0).close();
  second.resolve('Surviving title');
  const tabs = await listing;
  assert.deepEqual(tabs.map(tab => [tab.tab, tab.default, tab.title]), [['t2', true, 'Surviving title']]);
});

test('listing keeps an existing default marker when only a non-default tab closes mid-title', async t => {
  const f = fixture(t), title = deferred();
  f.page(1).title = () => title.promise;
  const listing = f.browser.list();
  await f.page(1).close(); title.reject(new Error('Target page has been closed'));
  assert.deepEqual((await listing).map(tab => [tab.tab, tab.default]), [['t1', true]]);
});

test('a failed title on a live tab is reported as unavailable, without retries and without failing the listing', async t => {
  const f = fixture(t);
  for (const message of ['Synthetic transport failure', 'Target page, context or browser has been closed']) {
    let calls = 0;
    f.page(0).title = async () => { calls++; throw new Error(message); };
    const tabs = await f.browser.list();
    assert.deepEqual(tabs.map(tab => [tab.tab, tab.title, tab.default]), [['t1', '', true], ['t2', 'Synthetic shared tab', undefined]]);
    assert.equal(calls, 1, 'Failed title requests are never retried');
    assert.equal(f.browser.tab().id, 't1'); assert.equal(f.creations, 0);
  }
});

test('a tab stuck in script cannot hold the listing: its title is unavailable after the deadline', async t => {
  const f = fixture(t), title = deferred();
  t.mock.timers.enable({ apis: ['setTimeout'] });
  f.page(0).title = () => title.promise;
  const listings: Awaited<ReturnType<typeof f.browser.list>>[] = [];
  const listing = f.browser.list().then(tabs => { listings.push(tabs); });
  for (let turn = 0; turn < 5; turn++) await new Promise(setImmediate);
  assert.equal(listings.length, 0, 'The deadline has not passed yet');
  t.mock.timers.tick(3000);
  for (let turn = 0; turn < 5; turn++) await new Promise(setImmediate);
  assert.deepEqual(listings[0]?.map(tab => [tab.tab, tab.title]), [['t1', ''], ['t2', 'Synthetic shared tab']]);
  // The abandoned request may still fail later; that must not become an unhandled rejection.
  const unhandled: unknown[] = [], record = (reason: unknown) => { unhandled.push(reason); };
  process.on('unhandledRejection', record); t.after(() => process.off('unhandledRejection', record));
  title.reject(new Error('Target crashed'));
  for (let turn = 0; turn < 5; turn++) await new Promise(setImmediate);
  await listing; assert.deepEqual(unhandled, []);
});

test('a crashed tab stays listed and marked instead of failing every other tab', async t => {
  const f = fixture(t);
  f.page(0).title = async () => { throw new Error('Target crashed'); };
  f.page(0).emit('crash', f.page(0));
  const tabs = await f.browser.list();
  assert.deepEqual(tabs.map(tab => [tab.tab, tab.title, tab.crashed]), [['t1', '', true], ['t2', 'Synthetic shared tab', undefined]]);
});

test('browser disconnection during title reads is not reported as an empty successful listing', async t => {
  const f = fixture(t), title = deferred();
  f.page(0).title = () => title.promise;
  const listing = f.browser.list();
  f.connected = false;
  await Promise.all(f.pages.map(page => page.close()));
  title.reject(new Error('Browser connection closed'));
  await assert.rejects(listing, { code: 'DISCONNECTED' });
  await assert.rejects(f.browser.list(), { code: 'DISCONNECTED' });
});
