import assert from 'node:assert/strict';
import type { PipelineObservation } from '../viewer-pipeline-metrics.ts';
import type { HeavyRun, HeavyScroll } from './heavy-fixture.ts';
import type { CadenceRecord } from './batch-cadence.ts';

export type Spread = { n: number; p50: number | null; p95: number | null; max: number | null };
export type HeavyProducer = { frames: number; windowMs: number; prepareMs: number; intervalMs: Spread; intervalsDropped: number;
  zeroIntervals: number; negativeIntervals: number; hiddenFrames: number; visibilityChanges: number; scroll: HeavyScroll | null; invalid: string[] };
export type HeavyRaw = { text: string; truncated: boolean };
export type HeavyDelivery = { batches: number; arrivalFrames: number; viewerFrames: number; observedMs: number;
  arrivalIntervalMs: Spread; invalid: string[]; scope: string };
export type HeavyRates = { producedFramesPerSecond: number; deliveredBatchesPerSecond: number; deliveredTileBytesPerSecond: number;
  deliveredPerProduced: number; tileBatches: number; videoFrames: number; windowSeconds: number; scope: string };
// The remote page's record and the viewer observer's record arrive as untrusted JSON.
type Fields = Readonly<Record<string, unknown>>;
const readable = (value: unknown): value is Fields => value !== null && value !== undefined;
const count = (value: unknown): value is number => Number.isSafeInteger(value) && Number(value) >= 0;
const duration = (value: unknown): value is number => Number.isFinite(value) && Number(value) >= 0;
const rounded = (value: number): number => Math.round(value * 100) / 100;

// Strict reading of the heavy-workload records and the two derived rates. Pure: no page, no owner.
export class HeavySummary {
  static readonly ENDS: readonly unknown[] = ['completed', 'deadline', 'error'];
  static readonly RAW_LIMIT = 32768;

  // Nearest-rank percentiles, as the latency phases report them.
  static spread(values: readonly number[]): Spread {
    const sorted = [...values].sort((a, b) => a - b), rank = (share: number): number | null => sorted[Math.ceil(sorted.length * share) - 1] ?? null;
    return { n: sorted.length, p50: rank(.5), p95: rank(.95), max: sorted.at(-1) ?? null };
  }

  // The fixture is installed and at rest; `pending` is a workload that must not have run yet.
  static settled(heavy: unknown, pending?: string): readonly unknown[] {
    assert(readable(heavy) && Array.isArray(heavy.runs) && heavy.runs.every(readable), 'Missing heavy fixture');
    assert.equal(heavy.active, null, 'A heavy workload is still active');
    assert.equal(heavy.rejectedInputs, 0, 'The heavy fixture rejected an input');
    assert(heavy.runs.length <= 8 && !heavy.runs.some(run => run.name === pending), 'Heavy workload already ran');
    return heavy.runs;
  }

  static run(heavy: unknown, name: string): HeavyRun {
    const matches = HeavySummary.settled(heavy).filter(run => readable(run) && run.name === name), run = matches[0];
    assert(matches.length === 1 && readable(run), 'Heavy workload did not record exactly one run: ' + name);
    assert(run.phase === 'done' && HeavySummary.ENDS.includes(run.end), 'Heavy workload did not end: ' + name);
    assert(count(run.frames) && count(run.intervalsDropped) && count(run.hiddenFrames) && count(run.visibilityChanges)
      && duration(run.prepareMs) && duration(run.windowMs), 'Malformed heavy counters: ' + name);
    // Any finite number is a well-formed interval. Frame timestamps are coarse, so two frames can share one and give 0;
    // producer() counts those and judges an interval below zero. Only what the fixture cannot write is rejected here.
    assert(Array.isArray(run.intervalsMs) && run.intervalsMs.length <= 512 && run.intervalsMs.every(value => Number.isFinite(value)),
      'Malformed heavy frame intervals: ' + name);
    assert.equal(run.intervalsMs.length + run.intervalsDropped, Math.max(0, run.frames - 1), 'Heavy frame intervals do not match the frame count: ' + name);
    const scroll = run.scroll;
    assert(scroll === null || (readable(scroll) && count(scroll.wheels) && count(scroll.events) && duration(scroll.leadPx) && duration(scroll.distancePx)
      && duration(scroll.maxY) && Number.isFinite(scroll.rangePx) && typeof scroll.restored === 'boolean'), 'Malformed heavy scroll record');
    return run as HeavyRun; // Every field HeavyRun names was checked above.
  }

  // What the page reported for one workload, as bounded text, for a report whose strict reading failed. Never parsed again.
  static raw(heavy: unknown, name: string): HeavyRaw {
    const runs: unknown[] = readable(heavy) && Array.isArray(heavy.runs) ? heavy.runs.filter(run => readable(run) && run.name === name) : [];
    const text = JSON.stringify(runs.length ? runs : heavy) ?? String(heavy);
    return { text: text.slice(0, HeavySummary.RAW_LIMIT), truncated: text.length > HeavySummary.RAW_LIMIT };
  }

  static producer(run: HeavyRun): HeavyProducer {
    const invalid: string[] = [], scroll = run.scroll;
    const zeroIntervals = run.intervalsMs.filter(value => value === 0).length, negativeIntervals = run.intervalsMs.filter(value => value < 0).length;
    // Frames that share a timestamp are still frames. A timestamp that went backwards is not something to average over.
    if (negativeIntervals > 0) invalid.push('frame-time-went-backwards');
    if (run.end !== 'completed') invalid.push('ended-by-' + run.end);
    // rAF does not run in a hidden page: frames counted there would be a throttled producer, not a slow renderer.
    if (run.hiddenFrames > 0 || run.visibilityChanges > 0) invalid.push('producer-hidden');
    if (run.frames < 2 || run.windowMs < 2000) invalid.push('short-window');
    // `images` is the page workloads' gallery, which is scrolled by the same wheel series.
    if ((run.name === 'scroll' || run.name === 'images') && !scroll) invalid.push('scroll-record-missing');
    if (scroll && !scroll.restored) invalid.push('scroll-not-restored');
    // Wheel input that scrolled before the window opened produced batches this window does not account for.
    if (scroll && scroll.leadPx > 320) invalid.push('scroll-began-before-window');
    // Distance, not event counts: a slow renderer sees few events per second but still has to cover the distance.
    if (scroll && scroll.distancePx < 1000) invalid.push('scroll-not-sustained');
    if (scroll && scroll.maxY >= scroll.rangePx) invalid.push('scroll-left-dense-content');
    return { frames: run.frames, windowMs: run.windowMs, prepareMs: run.prepareMs, intervalMs: HeavySummary.spread(run.intervalsMs),
      intervalsDropped: run.intervalsDropped, zeroIntervals, negativeIntervals, hiddenFrames: run.hiddenFrames,
      visibilityChanges: run.visibilityChanges, scroll, invalid };
  }

  static delivery(cadence: unknown): HeavyDelivery {
    assert(readable(cadence) && Array.isArray(cadence.arrivals) && cadence.arrivals.length <= 1024 && count(cadence.arrivalsDropped)
      && count(cadence.frames) && count(cadence.hiddenFrames) && duration(cadence.elapsedMs), 'Malformed cadence record');
    const arrivals = (cadence as CadenceRecord).arrivals; // Each entry is checked before it is used below.
    let batches = 0, previous = -1;
    const intervals: number[] = [];
    for (const entry of arrivals) {
      const [at, added] = Array.isArray(entry) ? entry : [];
      assert(duration(at) && count(added) && added > 0 && at > previous, 'Malformed batch arrival');
      if (previous >= 0) intervals.push(rounded(at - previous));
      batches += added; previous = at;
    }
    const invalid: string[] = [];
    if (cadence.end !== 'collected') invalid.push('viewer-observer-' + String(cadence.end));
    if (cadence.hiddenFrames > 0) invalid.push('viewer-hidden');
    if (cadence.arrivalsDropped > 0) invalid.push('viewer-arrivals-dropped');
    return { batches, arrivalFrames: arrivals.length, viewerFrames: cadence.frames, observedMs: cadence.elapsedMs,
      arrivalIntervalMs: HeavySummary.spread(intervals), invalid,
      scope: 'Viewer animation frames in which tile batches had arrived, from just before the start key to the settled end. '
        + 'Quantized to viewer frames; includes the wait before the first and after the last batch of the workload. Not presentation or latency.' };
  }

  static rates(producer: HeavyProducer, pipeline: PipelineObservation): HeavyRates {
    assert(pipeline.kind === 'interval', 'Heavy workload needs one uninterrupted viewer session');
    assert(producer.frames >= 2 && producer.windowMs > 0, 'Heavy workload produced no measurable window');
    const seconds = producer.windowMs / 1000, produced = (producer.frames - 1) / seconds, delivered = pipeline.delta.tileBatches / seconds;
    return { producedFramesPerSecond: rounded(produced), deliveredBatchesPerSecond: rounded(delivered),
      deliveredTileBytesPerSecond: Math.round(pipeline.delta.tileCommandBytes / seconds), deliveredPerProduced: rounded(delivered / produced),
      tileBatches: pipeline.delta.tileBatches, videoFrames: pipeline.delta.videoFrames, windowSeconds: seconds,
      scope: 'Counters over the remote page\'s own window, not latency or smoothness. Produced: requestAnimationFrame callbacks of the remote '
        + 'main thread; its compositor may present more or fewer frames. Delivered: tile batches and tile command bytes the viewer received '
        + 'between the settled checkpoints around that window, so the few batches that show and remove the workload are included. '
        + 'Any video frames are delivered outside tile batches. A hidden or throttled producer invalidates the run.' };
  }
}
