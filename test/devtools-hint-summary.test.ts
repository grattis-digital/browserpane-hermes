import { test } from 'node:test';
import assert from 'node:assert/strict';
import { DevtoolsHintSummary } from '../scripts/devtools-hint-summary.ts';

test('pairs each wheel step with the first frame and root hint that show its offset', () => {
  const steps = [{ sentMs: 1000, expectedY: 100 }, { sentMs: 1150, expectedY: 200 }];
  const frames = [{ frameMs: 990, scrollY: 0 }, { frameMs: 1020, scrollY: 100 }, { frameMs: 1170, scrollY: 200 }];
  const hints = [
    { pageMs: 1023, y: 100, element: 'document' },
    { pageMs: 1100, y: 40, element: 'scroller' },
    { pageMs: 1174, y: 200, element: 'document' },
  ];
  const timing = DevtoolsHintSummary.scrollTiming(steps, frames, hints);
  assert.equal(timing.matched, 2);
  assert.deepEqual([timing.wheelToFrameMs.min, timing.wheelToFrameMs.max], [20, 20]);
  assert.deepEqual([timing.hintAfterFrameMs.min, timing.hintAfterFrameMs.max], [3, 4]);
  assert.deepEqual(DevtoolsHintSummary.scrollers(hints), { document: 2, scroller: 1 });
});

test('a nested scroller hint never stands in for the root and unmatched steps are not paired', () => {
  const timing = DevtoolsHintSummary.scrollTiming([{ sentMs: 0, expectedY: 100 }], [{ frameMs: 10, scrollY: 100 }],
    [{ pageMs: 12, y: 100, element: 'scroller' }]);
  assert.equal(timing.matched, 0);
  assert.equal(timing.wheelToHintMs.n, 0);
  assert.equal(timing.wheelToHintMs.p50, null);
  assert.equal(timing.wheelToFrameMs.p50, 10);
});

test('rejects non-finite or unbounded observations', () => {
  assert.throws(() => DevtoolsHintSummary.spread([1, Number.NaN]));
  assert.throws(() => DevtoolsHintSummary.spread(Array(10_001).fill(1)));
  assert.throws(() => DevtoolsHintSummary.scrollTiming([{ sentMs: Number.POSITIVE_INFINITY, expectedY: 0 }], [], []));
  assert.throws(() => DevtoolsHintSummary.scrollTiming([], [], [{ pageMs: 1, y: 1, element: 'x'.repeat(65) }]));
  assert.throws(() => DevtoolsHintSummary.scrollers(Array.from({ length: 33 }, (_, i) => ({ pageMs: i, y: i, element: `e${i}` }))));
});

test('spread reports rounded order statistics', () => {
  assert.deepEqual(DevtoolsHintSummary.spread([3.04, 1, 2]), { n: 3, p50: 2, p95: 3, min: 1, max: 3 });
});
