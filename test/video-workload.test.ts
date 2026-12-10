import assert from 'node:assert/strict';
import { test } from 'node:test';
import { VideoWorkload, type ViewerVideoCounters } from '../scripts/render-pilot/video-workload.ts';

const counters = (decoded: number, commits: number, drops: ViewerVideoCounters['drops']): ViewerVideoCounters => ({
  session: { decodedFrames: decoded, droppedFrames: 1, datagrams: decoded * 20, datagramBytes: decoded * 25000 },
  presentation: { decodedOutputs: decoded, textureCommits: commits, supersededFrames: 0, rejectedFrames: 0, overlayClears: 0,
    lastCommitAtMs: commits * 33, maxCommitGapMs: 40 },
  drops,
});

test('the video window reports differences of every viewer counter and leaves out times', () => {
  const before = counters(100, 98, { reassembly: { completed: 300, incomplete: 0, duplicates: 2 }, drops: { late: 0, lost: 1 } });
  const after = counters(1000, 990, { reassembly: { completed: 2700, incomplete: 3, duplicates: 20 }, drops: { late: 2, lost: 1 } });
  const delta = VideoWorkload.delta(before, after);
  assert.deepEqual(delta, {
    'drops.drops.late': 2, 'drops.drops.lost': 0,
    'drops.reassembly.completed': 2400, 'drops.reassembly.duplicates': 18, 'drops.reassembly.incomplete': 3,
    'presentation.decodedOutputs': 900, 'presentation.overlayClears': 0, 'presentation.rejectedFrames': 0,
    'presentation.supersededFrames': 0, 'presentation.textureCommits': 892,
    'session.datagramBytes': 22500000, 'session.datagrams': 18000, 'session.decodedFrames': 900, 'session.droppedFrames': 0,
  });
  const rates = VideoWorkload.rates({ page: { painted: 900, presented: 897 }, viewer: delta }, 30);
  assert.equal(rates['page.painted'], 30);
  assert.equal(rates['page.presented'], 29.9);
  assert.equal(rates['presentation.textureCommits'], 29.73);
});

test('a counter one viewer build does not report stays null instead of zero', () => {
  // An unpatched viewer has no drop reasons; a counter it lacks is not a counter that stayed at zero.
  const delta = VideoWorkload.delta(counters(10, 10, null), counters(20, 20, { drops: { late: 1 } }));
  assert.equal(delta['drops.drops.late'], null);
  assert.equal(delta['session.decodedFrames'], 10);
  assert.equal(VideoWorkload.rates({ page: { painted: 0, presented: 0 }, viewer: delta }, 2)['drops.drops.late'], null);
});

test('the remote video record is checked before it is reported', () => {
  const state = { phase: 'playing', end: null, rejectedInputs: 0, width: 960, height: 540, fps: 30, windowMs: 1200, painted: 36,
    presented: 35, visibilityChanges: 0 };
  assert.equal(VideoWorkload.state(state), state);
  for (const broken of [null, undefined, {}, { ...state, painted: '36' }, { ...state, phase: 1 }]) {
    assert.throws(() => VideoWorkload.state(broken), /Malformed video fixture state/);
  }
  const report = VideoWorkload.report();
  assert.equal(report.key, 'v');
  assert.equal(report.stopKey, 'b');
  assert.doesNotMatch(report.scope, /\b(good|bad|better|worse|pass|fail)\b/i);
});
