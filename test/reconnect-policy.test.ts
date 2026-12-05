import test from 'node:test';
import assert from 'node:assert/strict';
import { ReconnectPolicy, RECONNECT_MAX_MS, RECONNECT_STABLE_MS } from '../client/reconnect-policy.ts';

test('repeated failures back off to the cap and never retry faster than 1.5 s', () => {
  const policy = new ReconnectPolicy(() => 0);
  const delays = Array.from({ length: 8 }, () => policy.nextDelay(0));
  assert.deepEqual(delays, [1500, 3000, 6000, 12000, 22500, 22500, 22500, 22500]);
  const slowest = new ReconnectPolicy(() => 1);
  for (let attempt = 0; attempt < 8; attempt++) assert(slowest.nextDelay(0) <= RECONNECT_MAX_MS);
});

test('a session that stayed up restores the prompt first retry', () => {
  const policy = new ReconnectPolicy(() => 1);
  policy.nextDelay(0); policy.nextDelay(0); policy.nextDelay(0);
  policy.connected(1000);
  assert.equal(policy.nextDelay(1000 + RECONNECT_STABLE_MS), 2000);
});

test('a viewer closed again shortly after joining keeps backing off', () => {
  const policy = new ReconnectPolicy(() => 1);
  assert.equal(policy.nextDelay(0), 2000);
  policy.connected(100);
  assert.equal(policy.nextDelay(100 + RECONNECT_STABLE_MS - 1), 4000);
  policy.connected(5000);
  assert.equal(policy.nextDelay(5200), 8000);
});

test('an explicit connect clears earlier failures', () => {
  const policy = new ReconnectPolicy(() => 1);
  for (let attempt = 0; attempt < 6; attempt++) policy.nextDelay(0);
  policy.reset();
  assert.equal(policy.nextDelay(0), 2000);
});
