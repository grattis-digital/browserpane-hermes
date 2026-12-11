import test from 'node:test';
import assert from 'node:assert/strict';
import { createServer } from 'node:http';
import type { AddressInfo } from 'node:net';
import { GatewayPresence, type PresenceFetch } from '../server/idle-suspend/presence.ts';

const bundle = '0f9c2a64-3c1e-4c64-9d8e-7b0b3f2c1a11';
const other = '5b1d7e20-9a4c-4f3e-8d61-2c7f0e9a4b22';
/** A loopback gateway stand-in: replies by path, records the requests. */
function gateway(replies: Record<string, unknown>, ok = true) {
  const requests: { url: string; authorization: string | undefined }[] = [];
  const fetchFn: PresenceFetch = async (url, init) => {
    requests.push({ url, authorization: init.headers['Authorization'] });
    const path = new URL(url).pathname;
    if (!(path in replies)) return { ok: false, json: async () => ({}) };
    return { ok, json: async () => replies[path] };
  };
  return { fetchFn, requests };
}
const sessions = (...items: unknown[]) => ({ '/api/v1/sessions': { sessions: items } });

test('counts the connected clients of the bundle session with the gateway token, ignoring other and stopped sessions', async () => {
  const { fetchFn, requests } = gateway({
    ...sessions({ id: bundle, state: 'running', labels: { application: 'browserpane-hermes' } },
      { id: other, state: 'running', labels: { application: 'something-else' } },
      { id: other, state: 'stopped', labels: { application: 'browserpane-hermes' } }),
    [`/api/v1/sessions/${bundle}/status`]: { browser_clients: 2, viewer_clients: 1 },
  });
  const presence = new GatewayPresence({ fetchFn, readToken: async () => 'synthetic-token\n' });
  assert.equal(await presence.viewers(), 2);
  assert.deepEqual(requests.map(request => request.url), ['http://127.0.0.1:8932/viewer-presence',
    'http://127.0.0.1:8932/api/v1/sessions', `http://127.0.0.1:8932/api/v1/sessions/${bundle}/status`]);
  assert(requests.every(request => request.authorization === 'Bearer synthetic-token'));
});

test('the session list is reused for 30 s, and read again after a failed status or while there is no session', async () => {
  const replies: Record<string, unknown> = {
    ...sessions({ id: bundle, labels: { application: 'browserpane-hermes' } }),
    [`/api/v1/sessions/${bundle}/status`]: { browser_clients: 1 },
  };
  const { fetchFn, requests } = gateway(replies);
  let clock = 0;
  const presence = new GatewayPresence({ fetchFn, readToken: async () => 'token', now: () => clock });
  const lists = () => requests.filter(request => request.url.endsWith('/sessions')).length;
  assert.deepEqual([await presence.viewers(), await presence.viewers(), lists(), requests.length], [1, 1, 1, 4]);
  clock = 29_999;
  await presence.viewers();
  assert.equal(lists(), 1);
  clock = 30_000;
  await presence.viewers();
  assert.equal(lists(), 2);
  delete replies[`/api/v1/sessions/${bundle}/status`]; // the gateway restarted with a new session
  assert.equal(await presence.viewers(), undefined);
  replies['/api/v1/sessions'] = { sessions: [] };
  assert.equal(await presence.viewers(), 0);
  assert.equal(await presence.viewers(), 0);
  assert.equal(lists(), 4, 'An empty list is never reused: the first bootstrap creates the session');
});

test('a gateway with the presence route is asked only for viewers that can see or hear', async () => {
  const replies: Record<string, unknown> = {
    '/viewer-presence': { viewers: 2, present: 0 },
    ...sessions({ id: bundle, labels: { application: 'browserpane-hermes' } }),
    [`/api/v1/sessions/${bundle}/status`]: { browser_clients: 2 },
  };
  const { fetchFn, requests } = gateway(replies);
  let clock = 0;
  const presence = new GatewayPresence({ fetchFn, readToken: async () => 'token', now: () => clock });
  assert.equal(await presence.viewers(), 0, 'Two hidden, silent viewers do not keep the browser awake');
  replies['/viewer-presence'] = { viewers: 2, present: 1 };
  assert.equal(await presence.viewers(), 1);
  assert(requests.every(request => request.url.endsWith('/viewer-presence')));
  replies['/viewer-presence'] = { viewers: 2, present: -1 }; // a reply it cannot use: connected clients instead
  assert.equal(await presence.viewers(), 2);
  replies['/viewer-presence'] = { viewers: 2, present: 0 };
  clock = 29_999;
  assert.equal(await presence.viewers(), 2, 'The route is not asked again for 30 s after it gave no count');
  clock = 30_000;
  assert.equal(await presence.viewers(), 0);
});

test('no session yet means nobody is connected', async () => {
  const { fetchFn } = gateway(sessions());
  assert.equal(await new GatewayPresence({ fetchFn, readToken: async () => 'token' }).viewers(), 0);
});

test('whenever the gateway cannot tell, presence is unknown rather than zero', async () => {
  const status = `/api/v1/sessions/${bundle}/status`;
  const running = { id: bundle, labels: { application: 'browserpane-hermes' } };
  const cases: [string, Record<string, unknown>, ((() => Promise<string>) | undefined)?, boolean?][] = [
    ['empty token', sessions(running), async () => '  '],
    ['no token file', sessions(running), async () => { throw new Error('ENOENT'); }],
    ['error status', { ...sessions(running), [status]: { browser_clients: 0 } }, undefined, false],
    ['no session list', { '/api/v1/sessions': { items: [] } }],
    ['malformed session', sessions({ labels: { application: 'browserpane-hermes' } })],
    ['foreign session id', sessions({ id: '../../admin', labels: { application: 'browserpane-hermes' } })],
    ['missing status', sessions(running)],
    ['negative count', { ...sessions(running), [status]: { browser_clients: -1 } }],
    ['text count', { ...sessions(running), [status]: { browser_clients: '1' } }],
    ['fractional count', { ...sessions(running), [status]: { browser_clients: 0.5 } }],
    ['too many sessions', sessions(...Array.from({ length: 65 }, () => running))],
  ];
  for (const [name, replies, readToken = async () => 'token', ok = true] of cases) {
    const { fetchFn } = gateway(replies, ok);
    assert.equal(await new GatewayPresence({ fetchFn, readToken }).viewers(), undefined, name);
  }
  const rejecting: PresenceFetch = async () => { throw new Error('connection refused'); };
  assert.equal(await new GatewayPresence({ fetchFn: rejecting, readToken: async () => 'token' }).viewers(), undefined);
});

test('the built-in loopback client reads the real HTTP replies, and refuses errors and oversized replies', async t => {
  const seen: (string | undefined)[] = [];
  let mode: 'ok' | 'error' | 'huge' = 'ok';
  const server = createServer((request, response) => {
    seen.push(request.headers.authorization);
    if (mode === 'error') { response.writeHead(503).end('starting'); return; }
    if (mode === 'huge') { response.end(`{"sessions":[${'0,'.repeat(600_000)}0]}`); return; }
    response.setHeader('Content-Type', 'application/json');
    response.end(JSON.stringify(request.url === '/api/v1/sessions'
      ? { sessions: [{ id: bundle, labels: { application: 'browserpane-hermes' } }] } : { browser_clients: 3 }));
  });
  await new Promise<void>(resolve => server.listen(0, '127.0.0.1', resolve));
  t.after(() => { server.closeAllConnections(); server.close(); });
  const api = `http://127.0.0.1:${(server.address() as AddressInfo).port}`;
  const presence = () => new GatewayPresence({ api, readToken: async () => 'synthetic-token' });
  assert.equal(await presence().viewers(), 3);
  assert(seen.every(value => value === 'Bearer synthetic-token'));
  mode = 'error';
  assert.equal(await presence().viewers(), undefined);
  mode = 'huge';
  assert.equal(await presence().viewers(), undefined);
});
