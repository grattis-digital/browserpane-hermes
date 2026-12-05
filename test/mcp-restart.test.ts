import test from 'node:test';
import assert from 'node:assert/strict';
import { CDP_LOST_EXIT, McpRestartPolicy } from '../server/mcp-restart.ts';

test('only a lost CDP link restarts the engine, and never while the container stops', () => {
  const policy = new McpRestartPolicy();
  assert.equal(policy.allow(1, 0, false), false);
  assert.equal(policy.allow(0, 0, false), false);
  assert.equal(policy.allow(null, 0, false), false);
  assert.equal(policy.allow(CDP_LOST_EXIT, 0, true), false);
  assert.equal(policy.allow(CDP_LOST_EXIT, 0, false), true);
});

test('repeated losses fall back to a full container restart, and old ones are forgotten', () => {
  const policy = new McpRestartPolicy(3, 60_000);
  assert.deepEqual([0, 1000, 2000].map(now => policy.allow(CDP_LOST_EXIT, now, false)), [true, true, true]);
  assert.equal(policy.allow(CDP_LOST_EXIT, 3000, false), false);
  assert.equal(policy.allow(CDP_LOST_EXIT, 59_999, false), false, 'A refused attempt does not extend the window');
  assert.equal(policy.allow(CDP_LOST_EXIT, 60_000, false), true);
  // A stopping container is refused without consuming the budget.
  const fresh = new McpRestartPolicy(1, 1000);
  assert.equal(fresh.allow(CDP_LOST_EXIT, 0, true), false);
  assert.equal(fresh.allow(CDP_LOST_EXIT, 0, false), true);
});
