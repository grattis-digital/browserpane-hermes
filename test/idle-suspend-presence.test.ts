import test from 'node:test';
import assert from 'node:assert/strict';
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
  assert.deepEqual(requests.map(request => request.url), ['http://127.0.0.1:8932/api/v1/sessions', `http://127.0.0.1:8932/api/v1/sessions/${bundle}/status`]);
  assert(requests.every(request => request.authorization === 'Bearer synthetic-token'));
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
