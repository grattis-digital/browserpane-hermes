import test, { type TestContext } from 'node:test';
import assert from 'node:assert/strict';
import type { ElementHandle } from 'playwright-core';
import { RendererDeadline } from '../server/compact/renderer-deadline.ts';
import { ElementGuard } from '../server/compact/element-guard.ts';
import { PaneReader } from '../server/compact/reader.ts';
import { ActionSteps } from '../server/compact/action-steps.ts';
import type { PaneTab, StepGuards } from '../server/compact/contract-types.ts';

type Handle = ElementHandle<SVGElement | HTMLElement>;
const never = <Value>() => new Promise<Value>(() => {});
const turns = async (count = 5) => { for (let turn = 0; turn < count; turn++) await new Promise(setImmediate); };
/** Settles `work` into its error code, or 'pending' while it has not settled. */
function watch(work: Promise<unknown>) {
  const state: { outcome: unknown } = { outcome: 'pending' };
  work.then(() => { state.outcome = 'resolved'; }, (error: unknown) => {
    state.outcome = typeof error === 'object' && error !== null && 'code' in error ? error.code : error;
  });
  return state;
}
/** After `ms` of mocked time the work must have been abandoned with the engine's ordinary browser error. */
async function expires(t: TestContext, ms: number, start: () => Promise<unknown>) {
  t.mock.timers.enable({ apis: ['setTimeout'] });
  const state = watch(start());
  await turns(); t.mock.timers.tick(ms - 1); await turns();
  assert.equal(state.outcome, 'pending', `Still inside its ${ms} ms budget`);
  t.mock.timers.tick(1); await turns();
  assert.equal(state.outcome, 'BROWSER_ERROR');
  t.mock.timers.reset();
}
// The hand-off of the handle doubles below: each implements only the member that the unit under test calls.
const stuckHandle = () => ({ evaluate: () => never<never>(), hover: async () => {} }) as unknown as Handle;

test('the deadline passes a settled call through unchanged and leaves no timer behind', async () => {
  assert.equal(await RendererDeadline.race(Promise.resolve('title'), 20), 'title');
  const failure = new Error('Target closed');
  await assert.rejects(RendererDeadline.race(Promise.reject(failure), 20), error => error === failure);
});

test('an expired call fails as BROWSER_ERROR and its late rejection is never unhandled', async t => {
  const unhandled: unknown[] = [], record = (reason: unknown) => { unhandled.push(reason); };
  process.on('unhandledRejection', record); t.after(() => process.off('unhandledRejection', record));
  let fail!: (reason: Error) => void; // assigned synchronously by the Promise executor
  const work = new Promise<string>((_, reject) => { fail = reject; });
  await assert.rejects(RendererDeadline.race(work, 5), { code: 'BROWSER_ERROR', message: /did not answer within 0\.005s/ });
  fail(new Error('Target crashed')); await turns();
  assert.deepEqual(unhandled, []);
});

test('a target guard on a stuck renderer gives up after three seconds', async t => {
  await expires(t, 3000, () => new ElementGuard(stuckHandle(), 'same').assert());
});

test('a read on a stuck renderer gives up at the capture ceiling instead of holding the queue', async t => {
  await expires(t, 15000, () => PaneReader.extract(stuckHandle(), { mode: 'text' }));
});

function pointer(stuck: 'down' | 'up' | 'wheel') {
  const calls: string[] = [], call = (name: 'down' | 'up' | 'wheel') => () => { calls.push(name); return name === stuck ? never<void>() : Promise.resolve(); };
  const tab = { document: 1, mutation: 0, dialog: undefined, page: { mouse: { down: call('down'), up: call('up'), wheel: call('wheel') } } };
  const guard = { handle: stuckHandle() };
  const steps = new ActionSteps({ popupVersion: 0, closeTab: async () => {} }, { resolve: async () => [] });
  // perform() reads the tab's epochs and raw mouse, and each guard's handle.
  return { calls, steps, tab: tab as unknown as PaneTab, guards: new Map([['e1', guard], ['e2', guard]]) as unknown as StepGuards };
}

test('raw pointer input to a stuck renderer is abandoned within the step budget, releasing a pressed button', async t => {
  for (const stuck of ['down', 'up'] as const) {
    const f = pointer(stuck);
    await expires(t, 2000, () => f.steps.perform(f.tab, { op: 'drag', ref: 'e1', to: 'e2' }, f.guards, 2000));
    assert.deepEqual(f.calls, ['down', 'up'], 'A button that may have gone down is always released');
  }
  const f = pointer('wheel');
  await expires(t, 1500, () => f.steps.perform(f.tab, { op: 'scroll', ref: 'e1', dy: 100 }, f.guards, 1500));
  assert.deepEqual(f.calls, ['wheel']);
});
