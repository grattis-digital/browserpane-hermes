import assert from 'node:assert/strict';
import { test } from 'node:test';
import { runInNewContext } from 'node:vm';
import { readFileSync } from 'node:fs';
import { randomUUID } from 'node:crypto';
import { HeavySummary } from '../scripts/render-pilot/heavy-summary.ts';
import { HeavyWorkloads, type HeavyPhase } from '../scripts/render-pilot/heavy-workloads.ts';
import { BatchCadence, type CadenceRecord } from '../scripts/render-pilot/batch-cadence.ts';
import { ViewerPipelineMetrics, type ViewerPipelineSnapshot } from '../scripts/viewer-pipeline-metrics.ts';

const record = (extra: object = {}) => ({ name: 'canvas', phase: 'done', end: 'completed', prepareMs: 12, windowMs: 3000, frames: 4,
  intervalsMs: [1000, 1000, 1000], intervalsDropped: 0, hiddenFrames: 0, visibilityChanges: 0, scroll: null, ...extra });
const fixture = (...runs: object[]) => ({ active: null, rejectedInputs: 0, runs });
const scrolling = (extra: object = {}) => ({ wheels: 100, events: 90, leadPx: 64, distancePx: 6400, maxY: 4800, rangePx: 17607, restored: true, ...extra });
const snapshot = (batches: number, bytes: number, video: number, elapsedMs: number): ViewerPipelineSnapshot => ({ epoch: 1, elapsedMs,
  transfer: { rxBytes: 0, txBytes: 0 }, cache: { fills: 0, qoiDecodes: 0, zstdDecodes: 0, hits: 0, cacheMisses: 0, evictions: 0, scrollCopies: 0 },
  tiles: { commandBytes: bytes, imageCommands: 0, commands: { batchEnd: batches, cacheHit: 0, gridConfig: 0, videoRegion: 0 },
    scrollHealth: { hostScrollPotentialTilesTotal: 0, hostScrollSavedTilesTotal: 0, hostScrollFallbacksTotal: 0,
      hostScrollExposedStripTilesTotal: 0, hostScrollInteriorResidualTilesTotal: 0 } },
  video: { decodedFrames: video, droppedFrames: 0, datagramBytes: 0 } });
// Two settled viewer checkpoints with the given tile and video deltas between them.
const interval = (batches: number, bytes: number, video = 0) => {
  const metrics = new ViewerPipelineMetrics();
  metrics.observe(snapshot(5, 900, 2, 1000));
  return metrics.observe(snapshot(5 + batches, 900 + bytes, 2 + video, 6000));
};

test('percentiles are nearest-rank and an empty series has none', () => {
  assert.deepEqual(HeavySummary.spread([40, 10, 30, 20]), { n: 4, p50: 20, p95: 40, max: 40 });
  assert.deepEqual(HeavySummary.spread(Array.from({ length: 100 }, (_, index) => index + 1)), { n: 100, p50: 50, p95: 95, max: 100 });
  assert.deepEqual(HeavySummary.spread([]), { n: 0, p50: null, p95: null, max: null });
});

test('a heavy run is read strictly: one finished, self-consistent record per workload', () => {
  assert.deepEqual(HeavySummary.run(fixture(record(), record({ name: 'layers' })), 'canvas'), record());
  assert.deepEqual(HeavySummary.settled(fixture(record()), 'layers'), [record()]);
  assert.throws(() => HeavySummary.settled(fixture(record()), 'canvas'), /already ran/);
  for (const heavy of [undefined, null, {}, { ...fixture(), runs: [null] }, { ...fixture(record()), active: 'canvas' },
    { ...fixture(record()), rejectedInputs: 1 }, fixture(), fixture(record(), record()), fixture(record({ phase: 'running' })),
    fixture(record({ end: null })), fixture(record({ end: 'paused' })), fixture(record({ frames: '4' })), fixture(record({ frames: -1 })),
    fixture(record({ windowMs: Number.NaN })), fixture(record({ intervalsMs: [1000, 1000] })), fixture(record({ intervalsMs: [1000, null, 1000] })),
    fixture(record({ intervalsMs: [1000, Number.NaN, 1000] })), fixture(record({ intervalsMs: [1000, Number.POSITIVE_INFINITY, 1000] })),
    fixture(record({ intervalsMs: 'none' })), fixture(record({ frames: 514, intervalsMs: Array(513).fill(16.7) })),
    fixture(record({ intervalsMs: [1000, '1000', 1000] })), fixture(record({ intervalsDropped: 1 })), fixture(record({ hiddenFrames: null })),
    fixture(record({ scroll: {} })), fixture(record({ scroll: scrolling({ restored: 'yes' }) })), fixture(record({ scroll: scrolling({ wheels: 1.5 }) })), fixture(record({ scroll: scrolling({ leadPx: null }) }))]) {
    assert.throws(() => HeavySummary.run(heavy, 'canvas'), assert.AssertionError, JSON.stringify(heavy));
  }
  // The two ways an interval list can be wrong are named apart.
  assert.throws(() => HeavySummary.run(fixture(record({ intervalsMs: [1000, '0', 1000] })), 'canvas'), /Malformed heavy frame intervals: canvas/);
  assert.throws(() => HeavySummary.run(fixture(record({ frames: 5 })), 'canvas'), /do not match the frame count: canvas/);
});

test('frames that share a coarse timestamp are counted, and a timestamp that went backwards invalidates the sample', () => {
  const read = (intervalsMs: number[]) => HeavySummary.producer(HeavySummary.run(fixture(record({ frames: intervalsMs.length + 1, intervalsMs })), 'canvas'));
  const shared = read([16.7, 0, 33.3, 0, 0, 2949.9]);
  assert.deepEqual([shared.zeroIntervals, shared.negativeIntervals, shared.invalid], [3, 0, []]);
  assert.deepEqual(shared.intervalMs, { n: 6, p50: 0, p95: 2949.9, max: 2949.9 });
  // Every callback is a produced frame, whatever its timestamp: six intervals over the three-second window.
  assert.equal(HeavySummary.rates(shared, interval(30, 3000)).producedFramesPerSecond, 2);
  const backwards = read([16.7, -0.1, 16.7]);
  assert.deepEqual([backwards.zeroIntervals, backwards.negativeIntervals, backwards.invalid], [0, 1, ['frame-time-went-backwards']]);
});

test('a record that cannot be read is kept as bounded text beside the failure', () => {
  const broken = fixture(record({ name: 'layers' }), record({ intervalsMs: [1000, null, 1000] }));
  assert.deepEqual(HeavySummary.raw(broken, 'canvas'), { text: JSON.stringify([record({ intervalsMs: [1000, null, 1000] })]), truncated: false });
  // Without a run of that name the whole reply is kept; nothing readable is kept as its own text.
  assert.deepEqual(HeavySummary.raw(broken, 'scroll'), { text: JSON.stringify(broken), truncated: false });
  assert.deepEqual([HeavySummary.raw(undefined, 'canvas').text, HeavySummary.raw(null, 'canvas').text, HeavySummary.raw('x', 'canvas').text], ['undefined', 'null', '"x"']);
  const huge = HeavySummary.raw(fixture(record({ intervalsMs: Array(20000).fill(16.7) })), 'canvas');
  assert.deepEqual([huge.text.length, huge.truncated], [HeavySummary.RAW_LIMIT, true]);

  const failed: HeavyPhase = { name: 'canvas', key: 'j', scope: '' };
  assert.throws(() => HeavyWorkloads.producer(failed, broken), /Malformed heavy frame intervals: canvas/);
  assert.equal(failed.producer, undefined);
  assert.deepEqual(failed.producerRaw, HeavySummary.raw(broken, 'canvas'));
  const read: HeavyPhase = { name: 'canvas', key: 'j', scope: '' };
  assert.deepEqual(HeavyWorkloads.producer(read, fixture(record({ intervalsMs: [1000, 0, 2000] }))).zeroIntervals, 1);
  assert.equal(read.producer?.frames, 4); assert.equal(read.producerRaw, undefined);
});

test('producer validity names why a sample cannot be compared', () => {
  const invalid = (extra: object) => HeavySummary.producer(HeavySummary.run(fixture(record(extra)), 'canvas')).invalid;
  assert.deepEqual(HeavySummary.producer(HeavySummary.run(fixture(record()), 'canvas')), { frames: 4, windowMs: 3000, prepareMs: 12,
    intervalMs: { n: 3, p50: 1000, p95: 1000, max: 1000 }, intervalsDropped: 0, zeroIntervals: 0, negativeIntervals: 0, hiddenFrames: 0,
    visibilityChanges: 0, scroll: null, invalid: [] });
  assert.deepEqual(invalid({ end: 'deadline' }), ['ended-by-deadline']);
  assert.deepEqual(invalid({ end: 'error' }), ['ended-by-error']);
  assert.deepEqual(invalid({ hiddenFrames: 1 }), ['producer-hidden']);
  assert.deepEqual(invalid({ visibilityChanges: 2 }), ['producer-hidden']);
  assert.deepEqual(invalid({ windowMs: 1999 }), ['short-window']);
  assert.deepEqual(invalid({ frames: 1, intervalsMs: [] }), ['short-window']);
  assert.deepEqual(invalid({ scroll: scrolling() }), []);
  assert.deepEqual(invalid({ scroll: scrolling({ restored: false }) }), ['scroll-not-restored']);
  assert.deepEqual(invalid({ scroll: scrolling({ wheels: 9, events: 9 }) }), []); // A slow renderer sees few events but covers the distance.
  assert.deepEqual(invalid({ scroll: scrolling({ distancePx: 999 }) }), ['scroll-not-sustained']);
  assert.deepEqual(invalid({ scroll: scrolling({ leadPx: 321 }) }), ['scroll-began-before-window']);
  assert.deepEqual(HeavySummary.producer(HeavySummary.run(fixture(record({ name: 'scroll' })), 'scroll')).invalid, ['scroll-record-missing']);
  // The page workloads' gallery is scrolled by the same wheel series and judged by the same rules.
  assert.deepEqual(HeavySummary.producer(HeavySummary.run(fixture(record({ name: 'images' })), 'images')).invalid, ['scroll-record-missing']);
  assert.deepEqual(HeavySummary.producer(HeavySummary.run(fixture(record({ name: 'images', scroll: scrolling({ leadPx: 321 }) })), 'images')).invalid, ['scroll-began-before-window']);
  assert.deepEqual(invalid({ scroll: scrolling({ maxY: 17607 }) }), ['scroll-left-dense-content']);
});

test('rates are counters over the producer window: intervals per second, batches per second and their ratio', () => {
  const producer = HeavySummary.producer(HeavySummary.run(fixture(record({ frames: 181, intervalsMs: Array(180).fill(16.7), windowMs: 3000 })), 'canvas'));
  const rates = HeavySummary.rates(producer, interval(93, 1500000, 0));
  assert.deepEqual({ ...rates, scope: '' }, { producedFramesPerSecond: 60, deliveredBatchesPerSecond: 31, deliveredTileBytesPerSecond: 500000,
    deliveredPerProduced: .52, tileBatches: 93, videoFrames: 0, windowSeconds: 3, scope: '' });
  assert.match(rates.scope, /not latency/); assert.match(rates.scope, /throttled producer invalidates/);
  // A shorter window with the same counts is a higher rate; video frames are reported, never added to batches.
  const short = HeavySummary.rates({ ...producer, frames: 41, windowMs: 2000 }, interval(10, 4000, 7));
  assert.deepEqual([short.producedFramesPerSecond, short.deliveredBatchesPerSecond, short.deliveredPerProduced, short.videoFrames], [20, 5, .25, 7]);
  assert.throws(() => HeavySummary.rates({ ...producer, frames: 1 }, interval(1, 1)), /no measurable window/);
  assert.throws(() => HeavySummary.rates({ ...producer, windowMs: 0 }, interval(1, 1)), /no measurable window/);
  // A first observation of a session is not an interval: there is nothing to subtract from.
  assert.throws(() => HeavySummary.rates(producer, new ViewerPipelineMetrics().observe(snapshot(0, 0, 0, 0))), /uninterrupted viewer session/);
});

test('viewer cadence is summarized from strictly ordered arrivals and flags an unusable observer', () => {
  const cadence = (extra: object = {}) => ({ arrivals: [[100, 1], [133.4, 2], [150, 1], [450, 1]], arrivalsDropped: 0, frames: 300,
    hiddenFrames: 0, elapsedMs: 5000, end: 'collected', ...extra });
  const delivery = HeavySummary.delivery(cadence());
  assert.deepEqual({ ...delivery, scope: '' }, { batches: 5, arrivalFrames: 4, viewerFrames: 300, observedMs: 5000,
    arrivalIntervalMs: { n: 3, p50: 33.4, p95: 300, max: 300 }, invalid: [], scope: '' });
  assert.match(delivery.scope, /Quantized to viewer frames/);
  assert.deepEqual(HeavySummary.delivery(cadence({ arrivals: [] })).arrivalIntervalMs, { n: 0, p50: null, p95: null, max: null });
  assert.deepEqual(HeavySummary.delivery(cadence({ end: 'expired', hiddenFrames: 3, arrivalsDropped: 2 })).invalid,
    ['viewer-observer-expired', 'viewer-hidden', 'viewer-arrivals-dropped']);
  for (const extra of [{ arrivals: [[100, 1], [100, 1]] }, { arrivals: [[100, 0]] }, { arrivals: [[100, 1.5]] }, { arrivals: [[-1, 1]] },
    { arrivals: [100] }, { arrivals: 'none' }, { frames: null }, { elapsedMs: '5000' }, { arrivals: Array(1025).fill([1, 1]) }]) {
    assert.throws(() => HeavySummary.delivery(cadence(extra)), assert.AssertionError, JSON.stringify(extra).slice(0, 80));
  }
  assert.throws(() => HeavySummary.delivery(null), assert.AssertionError);
});

test('sustained wheel input is fixed: about a hundred irregular steps, down, down, back up, down', () => {
  const deltas = Array.from({ length: HeavyWorkloads.WHEEL_STEPS }, (_, step) => HeavyWorkloads.wheelDelta(step));
  assert.equal(deltas.length, 100);
  assert.deepEqual(deltas.slice(0, 8), [60, 120, 30, 90, 60, 150, 30, 60]);
  assert(deltas.slice(0, 50).every(delta => delta > 0) && deltas.slice(50, 75).every(delta => delta < 0) && deltas.slice(75).every(delta => delta > 0));
  assert.equal(deltas.reduce((sum, delta) => sum + Math.abs(delta), 0), 7500);
  assert(deltas.reduce((sum, delta) => sum + delta, 0) > 3000);
  assert.throws(() => HeavyWorkloads.wheelDelta(100)); assert.throws(() => HeavyWorkloads.wheelDelta(-1)); assert.throws(() => HeavyWorkloads.wheelDelta(1.5));
  assert.deepEqual(HeavyWorkloads.WORKLOADS.map(workload => workload.key), ['h', 'j', 'k', 'l']);
});

test('the owner switch is the one the in-container installer reads, and the installer returns the heavy record', () => {
  const source = (name: string) => readFileSync(new URL('../scripts/render-pilot/' + name, import.meta.url), 'utf8');
  assert.match(source('owner.py'), /"BPANE_HEAVY_WORKLOADS=" \+ str\(int\(self\.features\["heavyWorkloads"\]\)\)/);
  assert.match(source('cdp.ts'), /task\.op === 'install' && process\.env\.BPANE_HEAVY_WORKLOADS === '1'/);
  assert.match(source('fixture.ts'), /heavy: state\.heavy/);
  assert.match(source('benchmark.ts'), /if \(ready\.features\.heavyWorkloads\)/);
});

type Tick = () => void;
// The viewer page as BatchCadence sees it: one session counter, animation frames and a clock the test advances.
class ViewerPage {
  time = 0; batches = 7; visibility = 'visible'; frames = new Map<number, Tick>(); id = 0; token = randomUUID();
  session = { connected: true, getTileCacheStats: () => ({ batchesQueued: this.batches }) };
  sandbox = { window: { browserpaneSession: this.session as object | undefined }, document: {}, performance: { now: () => this.time },
    requestAnimationFrame: (run: Tick) => { this.frames.set(++this.id, run); return this.id; }, cancelAnimationFrame: (id: number) => this.frames.delete(id),
    token: this.token };
  constructor() { Object.defineProperty(this.sandbox.document, 'visibilityState', { get: () => this.visibility }); }
  arm(token: string = this.token): unknown { return runInNewContext(`(${BatchCadence.arm})(${JSON.stringify(token)})`, this.sandbox); }
  collect(token: string = this.token): CadenceRecord { return JSON.parse(JSON.stringify(runInNewContext(`(${BatchCadence.collect})(${JSON.stringify(token)})`, this.sandbox))) as CadenceRecord; }
  frame(arrived = 0, ms = 16): void { this.time += ms; this.batches += arrived; const due = [...this.frames.values()]; this.frames.clear(); due.forEach(run => run()); }
}

test('cadence observer notes the viewer frames in which batches arrived and stops when collected', () => {
  const page = new ViewerPage();
  assert.deepEqual(JSON.parse(JSON.stringify(page.arm())), { armed: true });
  assert.throws(() => page.arm(), /already active/);
  page.frame(); page.frame(1); page.frame(); page.frame(3); page.visibility = 'hidden'; page.frame(); page.visibility = 'visible';
  assert.throws(() => page.collect(randomUUID()), /Unowned/);
  page.time += 4;
  assert.deepEqual(page.collect(), { arrivals: [[32, 1], [64, 3]], arrivalsDropped: 0, frames: 5, hiddenFrames: 1, elapsedMs: 84, end: 'collected' });
  assert.equal(page.frames.size, 0);
  page.frame(5); assert.deepEqual(page.collect().arrivals, [[32, 1], [64, 3]]); // Collected is final.
  page.arm(); page.frame(2); assert.deepEqual(page.collect().arrivals, [[16, 2]]); // A new observation starts from the current counter.
});

test('cadence observer refuses a bad token or missing session and ends by itself', () => {
  assert.throws(() => new ViewerPage().arm('live'), /Invalid/);
  const absent = new ViewerPage(); absent.sandbox.window.browserpaneSession = undefined; assert.throws(() => absent.arm(), /not ready/);
  const replaced = new ViewerPage(); replaced.arm(); replaced.frame(1); replaced.sandbox.window.browserpaneSession = {}; replaced.frame(1);
  assert.deepEqual([replaced.collect().end, replaced.frames.size], ['session-changed', 0]);
  const forgotten = new ViewerPage(); forgotten.arm(); forgotten.frame(1); forgotten.frame(0, 20001);
  assert.deepEqual([forgotten.collect().end, forgotten.frames.size], ['expired', 0]);
  assert.deepEqual(HeavySummary.delivery(forgotten.collect()).invalid, ['viewer-observer-expired']);
  const flooded = new ViewerPage(); flooded.arm();
  for (let frame = 0; frame < 1030; frame++) flooded.frame(1, 1);
  const record = flooded.collect();
  assert.deepEqual([record.arrivals.length, record.arrivalsDropped], [1024, 6]);
});
