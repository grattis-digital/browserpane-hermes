import test from 'node:test';
import assert from 'node:assert/strict';
import { ActionRunner } from '../server/compact/action-runner.ts';
import { PaneError } from '../server/compact/errors.ts';
import type { PaneTab, SnapshotOptions } from '../server/compact/contract-types.ts';
import type { ActionStep } from '../server/compact/tool-types.ts';

const line = (ref: string) => `- button "Item ${ref}" [ref=${ref}]`;

/** Model of the pinned snapshot adapter: every capture replaces the page's ref index, and the injected walker
 *  additionally remembers only its newest `cache` refs (4096 in scripts/playwright-patch/injected.ts). */
function adapter(all: readonly string[], cache: number) {
  let last = new Set(all), remembered = all.slice(-cache);
  const captures: string[] = [], inputs: (string | undefined)[] = [], disposed: string[] = [], evaluations: string[] = [];
  const resolvable = (ref: string) => last.has(ref) || remembered.includes(ref);
  const index = (refs: readonly string[]) => {
    last = new Set(refs); remembered = [...remembered.filter(ref => !refs.includes(ref)), ...refs].slice(-cache);
  };
  const handle = (ref: string) => ({ evaluate: async () => { evaluations.push(ref); return `descriptor ${ref}`; },
    dispose: async () => { disposed.push(ref); } });
  const found = (selector: string) => { const ref = selector.replace('aria-ref=', ''); return resolvable(ref) ? handle(ref) : null; };
  const tab = { document: 1, mutation: 0, dialog: undefined,
    snapshot: async (options: SnapshotOptions = {}) => {
      captures.push(options.root ?? 'full');
      if (options.root === undefined) { index(all); return all.map(line).join('\n'); }
      if (!resolvable(options.root)) throw new PaneError('STALE_REF', 'Observed scope or target is no longer available. Capture a fresh outline.');
      index([options.root]); return line(options.root);
    },
    // `$` is the query the fixed runner pins targets with; `locator().elementHandle()` is what it used before.
    page: { isClosed: () => false, $: async (selector: string) => found(selector), locator: (selector: string) => ({
      elementHandle: async () => { const first = found(selector); if (!first) throw new Error('Timeout 1000ms exceeded.'); return first; },
    }) },
    act: async (work: () => unknown) => { await work(); return {}; }, releaseWhenSettled: async (release: () => unknown) => release() };
  const runner = new ActionRunner({ popupVersion: 0 }, { perform: async (_tab, step) => { inputs.push(step.ref); }, wait: async () => {} }, () => 0);
  const observation = { document: 1, refs: new Map(all.map(ref => [ref, line(ref)])) };
  // The one hand-off of this double: it implements only the PaneTab and Page members that ActionRunner reaches.
  const run = (steps: readonly ActionStep[]) => runner.run(tab as unknown as PaneTab, { steps }, observation);
  return { run, captures, inputs, disposed, evaluations, forget: (ref: string) => { last.delete(ref); remembered = remembered.filter(value => value !== ref); } };
}
const refs = ['e1', 'e2', 'e3', 'e4', 'e5', 'e6'];
const clicks = (...targets: string[]) => targets.map((ref): ActionStep => ({ op: 'click', ref }));

test('a multi-ref batch survives targets that the bounded ref cache has already evicted', async () => {
  const f = adapter(refs, 2); // e1..e4 are resolvable only through the last snapshot
  const outcome = await f.run([...clicks('e1', 'e2'), { op: 'drag', ref: 'e3', to: 'e6' }]);
  assert.equal(outcome.error, undefined); assert.equal(outcome.completed, 3);
  assert.deepEqual(f.inputs, ['e1', 'e2', 'e3']);
  assert.deepEqual(f.captures, ['e1', 'e2', 'full'], 'One full capture replaces the scoped ones that can no longer be rooted');
  assert.deepEqual(f.disposed.sort(), ['e1', 'e2', 'e3', 'e6']);
});

test('targets still held by the ref cache keep their one-node captures and never trigger a full walk', async () => {
  const f = adapter(refs, 4096);
  assert.equal((await f.run(clicks('e1', 'e2', 'e6'))).completed, 3);
  assert.deepEqual(f.captures, ['e1', 'e2', 'e6']);
  const single = adapter(refs, 2);
  assert.equal((await single.run(clicks('e1'))).completed, 1);
  assert.deepEqual(single.captures, ['e1']);
});

test('a target that is gone fails as STALE_REF before any capture or input, and nothing stays pinned', async () => {
  const f = adapter(refs, 2); f.forget('e2');
  await assert.rejects(f.run(clicks('e1', 'e2')), { code: 'STALE_REF' });
  assert.deepEqual(f.captures, []); assert.deepEqual(f.inputs, []); assert.deepEqual(f.evaluations, []);
  assert.deepEqual(f.disposed, ['e1']);
  const unobserved = adapter(refs, 2);
  await assert.rejects(unobserved.run(clicks('e1', 'e9')), { code: 'STALE_REF' });
  assert.deepEqual(unobserved.captures, []); assert.deepEqual(unobserved.disposed, []);
});
