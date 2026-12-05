import assert from 'node:assert/strict';

export type ViewerPipelineSnapshot = { readonly epoch: number; readonly elapsedMs: number;
  readonly transfer: { readonly rxBytes: number; readonly txBytes: number };
  readonly cache: { readonly fills: number; readonly qoiDecodes: number; readonly zstdDecodes: number; readonly hits: number;
    readonly cacheMisses: number; readonly evictions: number; readonly scrollCopies: number };
  readonly tiles: { readonly commandBytes: number; readonly imageCommands: number;
    readonly commands: { readonly batchEnd: number; readonly cacheHit: number; readonly gridConfig: number; readonly videoRegion: number };
    readonly scrollHealth: { readonly hostScrollPotentialTilesTotal: number; readonly hostScrollSavedTilesTotal: number;
      readonly hostScrollFallbacksTotal: number; readonly hostScrollExposedStripTilesTotal: number;
      readonly hostScrollInteriorResidualTilesTotal: number } };
  readonly video: { readonly decodedFrames: number; readonly droppedFrames: number; readonly datagramBytes: number } };
export type PipelineCounterName = 'receivedBytes' | 'sentBytes' | 'tileCommandBytes' | 'tileBatches' | 'imageCommands'
  | 'cacheCommands' | 'fills' | 'qoiDecodes' | 'zstdDecodes' | 'cacheHits' | 'cacheMisses' | 'cacheEvictions'
  | 'scrollCopies' | 'snapshotHeaders' | 'videoRegionCommands' | 'videoFrames' | 'videoDropped' | 'videoDatagramBytes'
  | 'scrollPotentialTiles' | 'scrollSavedTiles' | 'scrollFallbacks' | 'scrollExposedTiles' | 'scrollInteriorRepairTiles';
export type PipelineCounters = Record<PipelineCounterName, number>;
export type PipelineObservation =
  | { kind: 'initial-session' | 'new-session'; cumulative: PipelineCounters }
  | { kind: 'counter-reset'; counters: PipelineCounterName[]; cumulative: PipelineCounters }
  | { kind: 'interval'; elapsedMs: number; delta: PipelineCounters; bytesPerBatch: number | null;
    scrollReuseFraction: number | null; scope: string };
type CapturePhase = 'capture_us' | 'scroll_us' | 'classify_us' | 'dirty_us' | 'encode_send_us'
  | 'total_us' | 'budget_wait_us' | 'interval_us' | 'dirty_tiles';
type CaptureTimingRow = Record<CapturePhase, number>;
export type CapturePhaseSummary = { p50: number; p95: number; max: number };
export type CaptureTimingReport = { observedCaptures: number; phases: Record<CapturePhase, CapturePhaseSummary>; scope: string };

// Checkpoint accounting for the REAL viewer pipeline. No synthetic decoder,
// scheduling hooks, cache changes or production telemetry are introduced.
export class ViewerPipelineMetrics {
  #previous: { epoch: number; elapsedMs: number; values: PipelineCounters } | null = null;

  observe(snapshot: ViewerPipelineSnapshot): PipelineObservation {
    const { epoch, elapsedMs, transfer, cache, tiles, video } = snapshot;
    assert(Number.isSafeInteger(epoch) && epoch > 0);
    assert(Number.isFinite(elapsedMs) && elapsedMs >= 0);
    const values: PipelineCounters = {
      receivedBytes: transfer.rxBytes, sentBytes: transfer.txBytes,
      tileCommandBytes: tiles.commandBytes, tileBatches: tiles.commands.batchEnd,
      imageCommands: tiles.imageCommands, cacheCommands: tiles.commands.cacheHit,
      fills: cache.fills, qoiDecodes: cache.qoiDecodes, zstdDecodes: cache.zstdDecodes,
      cacheHits: cache.hits, cacheMisses: cache.cacheMisses, cacheEvictions: cache.evictions,
      scrollCopies: cache.scrollCopies, snapshotHeaders: tiles.commands.gridConfig,
      videoRegionCommands: tiles.commands.videoRegion, videoFrames: video.decodedFrames,
      videoDropped: video.droppedFrames, videoDatagramBytes: video.datagramBytes,
      scrollPotentialTiles: tiles.scrollHealth.hostScrollPotentialTilesTotal,
      scrollSavedTiles: tiles.scrollHealth.hostScrollSavedTilesTotal,
      scrollFallbacks: tiles.scrollHealth.hostScrollFallbacksTotal,
      scrollExposedTiles: tiles.scrollHealth.hostScrollExposedStripTilesTotal,
      scrollInteriorRepairTiles: tiles.scrollHealth.hostScrollInteriorResidualTilesTotal,
    };
    for (const [key, value] of Object.entries(values)) {
      assert(Number.isSafeInteger(value) && value >= 0, `Missing/invalid pipeline counter: ${key}`);
    }
    const previous = this.#previous;
    this.#previous = { epoch, elapsedMs, values };
    // Never mix a cold connection with warm-cache deltas or subtract counters
    // across reconnects. A counter rollback is visible, not clamped to zero.
    if (!previous || previous.epoch !== epoch) {
      return { kind: previous ? 'new-session' : 'initial-session', cumulative: values };
    }
    assert(elapsedMs >= previous.elapsedMs, 'Session clock rolled back');
    // `values` is the closed literal above, so its own keys are exactly PipelineCounterName.
    const reset = (Object.keys(values) as PipelineCounterName[]).filter(key => values[key] < previous.values[key]);
    if (reset.length) return { kind: 'counter-reset', counters: reset, cumulative: values };
    const delta = Object.fromEntries(Object.entries(values).map(([key, value]) => [key, value - previous.values[key as PipelineCounterName]])) as PipelineCounters;
    return { kind: 'interval', elapsedMs: elapsedMs - previous.elapsedMs, delta,
      bytesPerBatch: delta.tileBatches ? delta.tileCommandBytes / delta.tileBatches : null,
      scrollReuseFraction: delta.scrollPotentialTiles ? delta.scrollSavedTiles / delta.scrollPotentialTiles : null,
      scope: 'Application counters between settled checkpoints; includes oracle waits, NOT input latency, FPS or QUIC wire bytes' };
  }
}

export class CaptureTimingSummary {
  static parse(logs: string): CaptureTimingReport {
    assert.equal(typeof logs, 'string');
    const phases = ['capture_us', 'scroll_us', 'classify_us', 'dirty_us', 'encode_send_us',
      'total_us', 'budget_wait_us', 'interval_us', 'dirty_tiles'] as const;
    const rows: CaptureTimingRow[] = [];
    for (const line of logs.replace(/\x1b\[[0-9;]*m/g, '').split('\n')) {
      if (!line.includes('bpane_capture_timings') || !line.includes('capture timings')) continue;
      // The loop below assigns every phase of the row or throws before it is read.
      const row = {} as CaptureTimingRow;
      for (const phase of phases) {
        const match = line.match(new RegExp(`\\b${phase}=(\\d+)(?=\\s|$)`));
        assert(match && Number.isSafeInteger(Number(match[1])), `Invalid capture timing: ${phase}`);
        row[phase] = Number(match[1]);
      }
      rows.push(row);
    }
    assert(rows.length > 0, 'No opt-in capture timing records; do not claim host phase coverage');
    // Filled for every phase by the loop below.
    const phasesSummary = {} as Record<CapturePhase, CapturePhaseSummary>;
    for (const phase of phases) {
      const sorted = rows.map(row => row[phase]).sort((a, b) => a - b);
      // rows is non-empty (asserted above), so every nearest-rank index and the last entry exist.
      phasesSummary[phase] = { p50: sorted[Math.ceil(sorted.length * .5) - 1]!,
        p95: sorted[Math.ceil(sorted.length * .95) - 1]!, max: sorted.at(-1)! };
    }
    return { observedCaptures: rows.length, phases: phasesSummary,
      scope: 'Bounded log sample across the complete test; microseconds except dirty_tiles; no exact input/frame join or network/viewer timing' };
  }
}
