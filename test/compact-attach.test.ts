import test from 'node:test';
import assert from 'node:assert/strict';
import { CdpAttach } from '../server/compact/attach.ts';
import type { AttachLink } from '../server/compact/attach.ts';

class TimeoutError extends Error { override name = 'TimeoutError'; }
/** A DevTools list carrying page data that must never reach the log. */
const listed = [
  { type: 'page', url: 'https://private.example/account?token=secret-token', title: 'Private inbox title', id: 'A1' },
  { type: 'page', url: 'about:blank', title: '' }, { type: 'page', url: '', title: 'Loading private page' },
  { type: 'iframe', url: 'https://ads.private.example/frame', title: 'frame title' },
  { type: 'service_worker', url: 'chrome-extension://abcdefghijklmnop/worker.js', title: 'Extension worker' },
  { type: 'Page<script>alert(1)</script>', url: 'https://private.example/x', title: 'odd' }, 'not a target', null,
];

/** Playwright's call log as the Pi showed it; its endpoint must not reach the log either. */
const callLog = '\nCall log:\n  - <ws preparing> retrieving websocket url from http://127.0.0.1:9222\n' +
  '  - <ws connecting> ws://127.0.0.1:9222/devtools/browser/private-id\n  - <ws connected> ws://127.0.0.1:9222/devtools/browser/private-id\n';

/** A scripted link: each attempt's outcome in order, a virtual clock that each attempt and sleep advances. */
function link(outcomes: readonly ('ok' | 'timeout' | 'refused')[], list: () => Promise<unknown> = async () => listed) {
  const calls = { timeouts: [] as number[], sleeps: [] as number[], lines: [] as string[] };
  let clock = 0, attempt = 0;
  const fake: AttachLink<string> = {
    connect: async (timeoutMs) => {
      calls.timeouts.push(timeoutMs);
      const outcome = outcomes[attempt++];
      if (outcome === 'ok') { clock += 400; return 'browser'; }
      if (outcome === 'timeout') { clock += timeoutMs; throw new TimeoutError(`browserType.connectOverCDP: Timeout ${timeoutMs}ms exceeded.${callLog}`); }
      clock += 5; throw new Error('connect ECONNREFUSED http://127.0.0.1:9222/json/version/');
    },
    listTargets: list, log: (line) => { calls.lines.push(line); },
    sleep: async (ms) => { calls.sleeps.push(ms); clock += ms; }, now: () => clock,
  };
  return { fake, calls, elapsed: () => clock };
}

test('an attach that answers is used at once: one attempt with the attempt timeout, no log, no sleep', async () => {
  const { fake, calls } = link(['ok']);
  assert.equal(await CdpAttach.run(fake), 'browser');
  assert.deepEqual(calls, { timeouts: [30_000], sleeps: [], lines: [] });
});

test('a timed-out attempt is retried in the same browser after its delay and logs what DevTools lists', async () => {
  const { fake, calls } = link(['timeout', 'ok']);
  assert.equal(await CdpAttach.run(fake), 'browser');
  assert.deepEqual(calls.timeouts, [30_000, 30_000]);
  assert.deepEqual(calls.sleeps, [2_000]);
  assert.deepEqual(calls.lines, ['Compact MCP attach attempt 1 of 3 timed out after 30.0 s at ws connected; DevTools lists ' +
    'iframe:web=1 other:web=1 page:blank=2 page:web=1 service_worker:internal=1.']);
});

test('the budget is three attempts of 30 s with 2 s and 5 s between them, 97 s before giving up', async () => {
  assert.equal(CdpAttach.attempts, 3);
  assert.equal(CdpAttach.attemptTimeoutMs, 30_000);
  assert.deepEqual(CdpAttach.retryDelaysMs, [2_000, 5_000]);
  assert.equal(CdpAttach.budgetMs, 97_000);
  const { fake, elapsed } = link(['timeout', 'timeout', 'timeout']);
  await assert.rejects(CdpAttach.run(fake));
  assert.equal(elapsed(), CdpAttach.budgetMs);
});

test('exhaustion rejects after three attempts with one line each and no sleep after the last', async () => {
  const { fake, calls } = link(['timeout', 'refused', 'timeout']);
  await assert.rejects(CdpAttach.run(fake), (error: unknown) => error instanceof Error &&
    /could not attach to Chromium in 3 attempts/.test(error.message) && error.cause instanceof TimeoutError);
  assert.equal(calls.timeouts.length, 3);
  assert.deepEqual(calls.sleeps, [2_000, 5_000]);
  assert.equal(calls.lines.length, 3);
  assert.match(calls.lines[1] ?? '', /^Compact MCP attach attempt 2 of 3 failed \(Error\) after 0\.0 s at an unknown step; DevTools lists /);
  assert.match(calls.lines[2] ?? '', /^Compact MCP attach attempt 3 of 3 timed out after 30\.0 s at ws connected; /);
});

test('log lines carry counts only: no URL, host, title, identifier or error message text', async () => {
  const { fake, calls } = link(['timeout', 'refused', 'timeout']);
  await assert.rejects(CdpAttach.run(fake));
  for (const line of calls.lines) {
    for (const secret of ['private', 'token', 'title', 'inbox', 'Loading', 'abcdefghijklmnop', 'A1', 'script', 'http', '127.0.0.1', 'ECONNREFUSED', 'devtools', '9222']) {
      assert(!line.includes(secret), `${secret} leaked into: ${line}`);
    }
    const listedPart = line.split('DevTools lists ')[1] ?? '';
    assert.match(listedPart, /^(?:[a-z_]+:(?:web|blank|internal)=\d+ ?)+\.$/);
  }
});

test('an unavailable or malformed DevTools list is reported as such, never thrown', async () => {
  for (const [list, expected] of [[async () => { throw new Error('ECONNREFUSED'); }, 'nothing (list unavailable)'],
    [async () => ({ targets: [] }), 'no valid target list'], [async () => [], 'no targets']] as const) {
    const { fake, calls } = link(['timeout', 'ok'], list);
    assert.equal(await CdpAttach.run(fake), 'browser');
    assert.match(calls.lines[0] ?? '', new RegExp(`DevTools lists ${expected.replace(/[()]/g, '\\$&')}\\.$`));
  }
});

test('the pending line counts listed pages that the attach has not reported yet', () => {
  assert.equal(CdpAttach.pendingLine(listed, 1),
    'Compact MCP attached; 2 of 3 open pages have not answered yet and join when they do.');
  assert.equal(CdpAttach.pendingLine(listed, 3), undefined);
  assert.equal(CdpAttach.pendingLine(undefined, 0), undefined);
  assert.equal(CdpAttach.pendingLine({}, 0), undefined);
});

test('the step is the last one in the call log, without the endpoint it names', () => {
  assert.equal(CdpAttach.step(new TimeoutError(`Timeout 30000ms exceeded.${callLog}`)), 'ws connected');
  assert.equal(CdpAttach.step(new TimeoutError('Timeout.\nCall log:\n  - <ws preparing> retrieving websocket url from http://127.0.0.1:9222\n')),
    'ws preparing');
  assert.equal(CdpAttach.step(new Error('connect ECONNREFUSED')), 'an unknown step');
  assert.equal(CdpAttach.step(undefined), 'an unknown step');
});

test('failures are named by class only', () => {
  assert.equal(CdpAttach.describe(new TimeoutError('x')), 'timed out');
  assert.equal(CdpAttach.describe(new TypeError('fetch failed https://private.example')), 'failed (TypeError)');
  const odd = new Error('x'); odd.name = 'Name with <markup>';
  assert.equal(CdpAttach.describe(odd), 'failed (Error)');
  assert.equal(CdpAttach.describe('string thrown'), 'failed (Error)');
});
