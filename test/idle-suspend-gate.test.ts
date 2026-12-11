import test from 'node:test';
import assert from 'node:assert/strict';
import { RuntimeSettings } from '../server/runtime-settings.ts';
import type { ToolGate } from '../server/compact/http-session.ts';
import { CompactHttpFixture } from './compact-http-fixture.ts';

const { init, call, deferred, until } = CompactHttpFixture;

test('BPANE_IDLE_SUSPEND_AFTER_S is off unless set to whole seconds from 10 to a day, with the compact engine', () => {
  for (const value of [undefined, '', '0']) {
    assert.equal(RuntimeSettings.idleSuspendSeconds(value === undefined ? {} : { BPANE_IDLE_SUSPEND_AFTER_S: value }), 0);
  }
  assert.equal(RuntimeSettings.idleSuspendSeconds({ BPANE_IDLE_SUSPEND_AFTER_S: '10' }), 10);
  assert.equal(RuntimeSettings.idleSuspendSeconds({ BPANE_IDLE_SUSPEND_AFTER_S: '86400', BPANE_MCP_MODE: 'compact' }), 86400);
  for (const value of ['9', '86401', '00', '010', '1e3', '60s', ' 60', '-60', '60.5', '999999']) {
    assert.throws(() => RuntimeSettings.idleSuspendSeconds({ BPANE_IDLE_SUSPEND_AFTER_S: value }),
      /^ConfigurationError: BPANE_IDLE_SUSPEND_AFTER_S must be 0 \(off\) or whole seconds from 10 to 86400$/, value);
  }
  // The other engine's tool calls never pass the wake gate, so its calls would meet a frozen browser.
  assert.throws(() => RuntimeSettings.idleSuspendSeconds({ BPANE_IDLE_SUSPEND_AFTER_S: '60', BPANE_MCP_MODE: 'standard' }),
    /requires BPANE_MCP_MODE=compact/);
  assert.equal(RuntimeSettings.idleSuspendSeconds({ BPANE_IDLE_SUSPEND_AFTER_S: '0', BPANE_MCP_MODE: 'standard' }), 0);
});

test('only tool calls pass the gate: initialize, tools/list and ping do not wake a resting browser', async t => {
  const gated: string[] = [];
  const toolGate: ToolGate = async work => { gated.push('call'); return await work(); };
  const f = await CompactHttpFixture.create(t, { toolGate });
  const { client } = await f.connect();
  await client.listTools();
  await client.ping();
  assert.deepEqual(gated, []);
  await client.callTool({ name: 'observe' });
  assert.deepEqual(gated, ['call']);
  assert.equal(f.state.calls.length, 1);
});

test('a call whose client leaves while the browser wakes never reaches the browser', async t => {
  const woken = deferred();
  let entered = 0;
  const toolGate: ToolGate = async work => { entered += 1; await woken.promise; return await work(); };
  const f = await CompactHttpFixture.create(t, { toolGate, requestTimeoutMs: 100 });
  const session = (await f.raw(init)).headers['mcp-session-id'];
  assert(typeof session === 'string');
  const pending = f.raw(call(2), { 'mcp-session-id': session });
  await until(() => entered === 1);
  await pending; // the request deadline answers and aborts the call
  woken.resolve();
  await new Promise(resolve => setTimeout(resolve, 20));
  assert.equal(f.state.calls.length, 0);
});
