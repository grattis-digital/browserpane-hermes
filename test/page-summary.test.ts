import assert from 'node:assert/strict';
import { test } from 'node:test';
import { PageSummary, type LoadRepeat } from '../scripts/render-pilot/page-summary.ts';
import type { GalleryRecord, LoadRun } from '../scripts/render-pilot/page-fixture.ts';
import { ViewerPipelineMetrics, type ViewerPipelineSnapshot } from '../scripts/viewer-pipeline-metrics.ts';

const content = (extra: object = {}) => ({ phase: 'ready', pictures: 36, width: 640, height: 480, bytes: 2200000, checksum: '24700f43', generateMs: 600, slowestPictureMs: 40,
  idle: { windowMs: 2000, callbacks: 50, timeouts: 0, longestGapMs: 40 }, ...extra });
const gallery = (extra: object = {}): GalleryRecord => ({ columns: 3, elements: 144, tracked: 6, builtMs: 3, decodedMs: 300, paintedMs: 340, presentedMs: 330, presentedImages: 6, ...extra });
const images = (extra: object = {}) => ({ name: 'images', phase: 'done', end: 'completed', gallery: gallery(), ...extra });
const load = (index = 0, extra: object = {}): LoadRun => ({ index, phase: 'done', end: 'dismissed', builtMs: 4, decodedMs: 200, markerMs: 240, presentedMs: 260, shownMs: 700,
  nodes: 384, images: 12, visibilityChanges: 0, ...extra });
const state = (extra: object = {}) => ({ active: null, rejectedInputs: 0, content: content(), runs: [], loads: [], ...extra });
const repeat = (index = 0, extra: object = {}): LoadRepeat => ({ index, temperature: index ? 'warm' : 'cold', matched: true, reason: null, latencyMs: 900 - index * 100,
  page: load(index), delivered: { tileBatches: 4 + index, tileCommandBytes: 90000 - index, imageCommands: 0, cacheHits: 0, cacheMisses: 0,
    receivedBytes: 0, elapsedMs: 900 }, staticFrameRestored: true, invalid: [], ...extra });

test('the content record is read strictly, and only finished, complete pictures count as prepared', () => {
  assert.deepEqual(PageSummary.content(state()), content());
  assert.equal(PageSummary.prepared(state()), true);
  assert.equal(PageSummary.prepared(undefined), false); assert.equal(PageSummary.prepared(null), false); // The key has not arrived yet.
  assert.equal(PageSummary.prepared(state({ content: content({ phase: 'generating', pictures: 7 }) })), false);
  assert.equal(PageSummary.prepared(state({ content: content({ phase: 'idle' }) })), false);
  assert.throws(() => PageSummary.prepared(state({ content: content({ phase: 'error' }) })), /could not generate its pictures/);
  for (const extra of [{ pictures: 35 }, { bytes: 0 }, { checksum: '' }, { checksum: '24700F43' }]) {
    assert.throws(() => PageSummary.prepared(state({ content: content(extra) })), /Incomplete page content record/, JSON.stringify(extra));
  }
  for (const extra of [{ phase: 'done' }, { pictures: '36' }, { width: -1 }, { bytes: 1.5 }, { checksum: 7 }, { generateMs: null }, { slowestPictureMs: -1 },
    { idle: null }, { idle: { windowMs: 2000, callbacks: 2, timeouts: 2 } }, { idle: { windowMs: 2000, callbacks: 1.5, timeouts: 0, longestGapMs: 0 } }]) {
    assert.throws(() => PageSummary.content(state({ content: content(extra) })), /Malformed page content record/, JSON.stringify(extra));
  }
  // A device that still runs the earlier fixture files answers without a record: the message says what to copy.
  for (const page of [undefined, null, {}, { content: null }]) assert.throws(() => PageSummary.content(page), /copy page-content\.ts, page-fixture\.ts, cdp\.ts and fixture\.ts/);
});

test('the gallery record is read strictly and is "shown" only once it has been painted', () => {
  assert.deepEqual(PageSummary.gallery(state({ runs: [images()] })), gallery());
  assert.deepEqual(PageSummary.gallery(state({ runs: [images({ gallery: gallery({ presentedMs: null, presentedImages: 0 }) })] })).presentedMs, null);
  for (const runs of [[], [images(), images()], [images({ name: 'scroll' })], [images({ gallery: null })], [images({ gallery: gallery({ columns: 1.5 }) })],
    [images({ gallery: gallery({ paintedMs: '340' }) })], [images({ gallery: gallery({ presentedMs: undefined }) })], [images({ gallery: gallery({ decodedMs: -1 }) })]]) {
    assert.throws(() => PageSummary.gallery(state({ runs })), assert.AssertionError, JSON.stringify(runs));
  }
  assert.equal(PageSummary.shown(undefined), false); assert.equal(PageSummary.shown(state()), false);
  assert.equal(PageSummary.shown(state({ runs: [images({ phase: 'preparing', end: null, gallery: gallery({ paintedMs: 0 }) })] })), false);
  assert.equal(PageSummary.shown(state({ runs: [images({ phase: 'preparing', end: null })] })), true);
  assert.throws(() => PageSummary.shown(state({ runs: [images({ end: 'error' })] })), /ended before wheel input: error/);
  assert.deepEqual(PageSummary.galleryInvalid(gallery()), []);
  assert.deepEqual(PageSummary.galleryInvalid(gallery({ columns: 4, elements: 144 })), ['gallery-incomplete']);
  assert.deepEqual(PageSummary.galleryInvalid(gallery({ decodedMs: 400 })), ['timings-out-of-order']);
  assert.deepEqual(PageSummary.galleryInvalid(gallery({ builtMs: 0, decodedMs: 0, paintedMs: 0 })), ['timings-out-of-order']);
});

test('a page load is read as the latest finished repeat of a fixture at rest', () => {
  assert.deepEqual(PageSummary.load(state({ loads: [load()] }), 0), load());
  assert.deepEqual(PageSummary.load(state({ loads: [load(), load(1, { presentedMs: null, end: 'deadline' })] }), 1), load(1, { presentedMs: null, end: 'deadline' }));
  for (const [page, index] of [[state(), 0], [state({ loads: [load(), load(1)] }), 0], [state({ loads: [load(1)] }), 0], [state({ loads: [load()] }), 1],
    [state({ loads: [load(0, { phase: 'shown', end: null })] }), 0], [state({ loads: [load(0, { end: 'completed' })] }), 0], [state({ loads: [load(0, { markerMs: null })] }), 0],
    [state({ loads: [load(0, { nodes: 3.5 })] }), 0], [state({ loads: [load(0, { presentedMs: -2 })] }), 0], [state({ loads: [null] }), 0],
    [state({ loads: [load()], active: 'load' }), 0], [state({ loads: [load()], rejectedInputs: 1 }), 0], [{ loads: 'none' }, 0], [undefined, 0]] as const) {
    assert.throws(() => PageSummary.load(page, index), assert.AssertionError, JSON.stringify(page));
  }
  assert.throws(() => PageSummary.load(state({ loads: [load()], rejectedInputs: 1 }), 0), /rejected an input/);
  assert.throws(() => PageSummary.load(state(), 0), /did not record repeat 0/);
});

test('a repeat names why it cannot be compared, and a failed viewer sample stays a record', () => {
  const invalid = (extra: object, run: object = {}) => PageSummary.invalid(repeat(0, { ...extra, page: load(0, run) }));
  assert.deepEqual(PageSummary.invalid(repeat()), []);
  assert.deepEqual(invalid({ matched: false, reason: 'pixel-timeout', latencyMs: null }), ['viewer-pixel-timeout']);
  assert.deepEqual(invalid({ matched: false, reason: null, latencyMs: null }), ['viewer-unmatched']);
  assert.deepEqual(PageSummary.invalid({ index: 0, temperature: 'cold', matched: false, reason: 'not-observed', latencyMs: null, invalid: [] }), ['viewer-not-observed', 'page-record-missing']);
  assert.deepEqual(invalid({}, { end: 'deadline' }), ['ended-by-deadline']);
  assert.deepEqual(invalid({ matched: false, reason: 'pixel-timeout', latencyMs: null }, { end: 'abandoned', markerMs: 0, decodedMs: 0 }),
    ['viewer-pixel-timeout', 'ended-by-abandoned', 'timings-out-of-order']);
  assert.deepEqual(invalid({}, { visibilityChanges: 1 }), ['producer-hidden']);
  assert.deepEqual(invalid({}, { decodedMs: 300 }), ['timings-out-of-order']);
  assert.deepEqual(invalid({}, { images: 11 }), ['layout-incomplete']);
  assert.deepEqual(invalid({}, { nodes: 299 }), ['layout-incomplete']);
  // Both are durations from one key press: the viewer cannot have read the marker before the page painted it.
  assert.deepEqual(invalid({ latencyMs: 238 }), ['marker-read-before-painted']);
  assert.deepEqual(invalid({ latencyMs: 239.5 }), []);
  assert.deepEqual(invalid({ staticFrameRestored: false }), ['static-frame-not-restored']);
});

test('cold and warm are listed side by side in order and never averaged together', () => {
  const summary = PageSummary.loads([0, 1, 2, 3, 4].map(index => repeat(index)));
  assert.deepEqual(summary.cold, { index: 0, latencyMs: 900, builtMs: 4, decodedMs: 200, markerMs: 240, presentedMs: 260, tileBatches: 4, tileCommandBytes: 90000 });
  assert.deepEqual(summary.warm.map(row => [row.index, row.latencyMs, row.tileBatches]), [[1, 800, 5], [2, 700, 6], [3, 600, 7], [4, 500, 8]]);
  // The warm spread is over the four later repeats only: the cold 900 ms is not in it.
  assert.deepEqual(summary.warmLatencyMs, { n: 4, p50: 600, p95: 800, max: 800 });
  assert.deepEqual(summary.invalid, []);
  assert.match(summary.scope, /first time this layout and these pictures were drawn in this browser process/);
  assert.match(summary.scope, /heavy workloads had already drawn/);
  const failed = PageSummary.loads([repeat(0), repeat(1, { matched: false, reason: 'pixel-timeout', latencyMs: null, invalid: ['viewer-pixel-timeout'] }),
    repeat(2, { page: load(2, { nodes: 385 }) }), repeat(3)]);
  assert.deepEqual(failed.warm.map(row => row.latencyMs), [null, 700, 600]);
  assert.deepEqual(failed.warmLatencyMs, { n: 2, p50: 600, p95: 700, max: 700 });
  assert.deepEqual(failed.invalid, ['repeat-1:viewer-pixel-timeout', 'repeats-missing', 'layout-differs-between-repeats']);
  const empty = PageSummary.loads([]);
  assert.deepEqual([empty.cold, empty.warm, empty.warmLatencyMs.n, empty.invalid], [null, [], 0, ['repeats-missing']]);
  const partial = PageSummary.loads([{ index: 0, temperature: 'cold', matched: false, reason: 'not-observed', latencyMs: null, invalid: ['viewer-not-observed'] }]);
  assert.deepEqual(partial.cold, { index: 0, latencyMs: null, builtMs: null, decodedMs: null, markerMs: null, presentedMs: null, tileBatches: null, tileCommandBytes: null });
});

test('what reached the viewer during a load is a difference of one uninterrupted viewer session', () => {
  const snapshot = (batches: number, bytes: number, elapsedMs: number): ViewerPipelineSnapshot => ({ epoch: 1, elapsedMs, transfer: { rxBytes: bytes + 40, txBytes: 0 },
    cache: { fills: 0, qoiDecodes: 0, zstdDecodes: 0, hits: batches * 2, cacheMisses: 0, evictions: 0, scrollCopies: 0 },
    tiles: { commandBytes: bytes, imageCommands: batches * 9, commands: { batchEnd: batches, cacheHit: 0, gridConfig: 0, videoRegion: 0 },
      scrollHealth: { hostScrollPotentialTilesTotal: 0, hostScrollSavedTilesTotal: 0, hostScrollFallbacksTotal: 0, hostScrollExposedStripTilesTotal: 0, hostScrollInteriorResidualTilesTotal: 0 } },
    video: { decodedFrames: 0, droppedFrames: 0, datagramBytes: 0 } });
  const metrics = new ViewerPipelineMetrics();
  assert.throws(() => PageSummary.delivered(metrics.observe(snapshot(5, 1000, 100))), /uninterrupted viewer session/);
  assert.deepEqual(PageSummary.delivered(metrics.observe(snapshot(9, 301000, 1350))),
    { tileBatches: 4, tileCommandBytes: 300000, imageCommands: 36, cacheHits: 8, cacheMisses: 0, receivedBytes: 300000, elapsedMs: 1250 });
});
