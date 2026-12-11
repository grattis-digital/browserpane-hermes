import assert from 'node:assert/strict';
import type { PipelineObservation } from '../viewer-pipeline-metrics.ts';
import type { PageContentRecord } from './page-content.ts';
import type { GalleryRecord, LoadRun } from './page-fixture.ts';
import type { OracleMatch, ResourceDelta } from './oracle.ts';
import { HeavySummary, type Spread } from './heavy-summary.ts';

export type LoadDelivered = { tileBatches: number; tileCommandBytes: number; imageCommands: number; cacheHits: number; cacheMisses: number;
  receivedBytes: number; elapsedMs: number };
// One page load. `latencyMs` is on the viewer's clock, `page` on the remote page's clock: they are never subtracted from each other.
export type LoadRepeat = { index: number; temperature: 'cold' | 'warm'; matched: boolean; reason: string | null; latencyMs: number | null;
  inputObserved?: boolean; pixelReads?: number; batchDelta?: number; delivered?: LoadDelivered; resources?: ResourceDelta; page?: LoadRun;
  oracle?: OracleMatch; staticFrameRestored?: boolean; invalid: string[] };
export type LoadRow = { index: number; latencyMs: number | null; builtMs: number | null; decodedMs: number | null; markerMs: number | null;
  presentedMs: number | null; tileBatches: number | null; tileCommandBytes: number | null };
export type LoadSummary = { cold: LoadRow | null; warm: LoadRow[]; warmLatencyMs: Spread; invalid: string[]; scope: string };
// The remote page's record arrives as untrusted JSON.
type Fields = Readonly<Record<string, unknown>>;
const readable = (value: unknown): value is Fields => value !== null && value !== undefined;
const count = (value: unknown): value is number => Number.isSafeInteger(value) && Number(value) >= 0;
const duration = (value: unknown): value is number => Number.isFinite(value) && Number(value) >= 0;
const presented = (value: unknown): boolean => value === null || duration(value);

// Strict reading of the page workloads' records and the cold/warm table of the page load. Pure: no page, no owner.
export class PageSummary {
  static readonly PICTURES = 36; // 24 for the gallery, 12 for the page load: never shared, so neither warms the other's decodes.
  static readonly LOAD_IMAGES = 12;
  static readonly LOAD_NODES = 300; // The layout holds several hundred elements; fewer means it was not built.
  static readonly REPEATS = 5;
  static readonly PHASES: readonly unknown[] = ['idle', 'generating', 'ready', 'released', 'error'];
  static readonly ENDS: readonly unknown[] = ['dismissed', 'abandoned', 'deadline', 'error'];
  static readonly MISSING = 'Missing page fixture record: copy page-content.ts, page-fixture.ts, cdp.ts and fixture.ts into the owned code directory';

  static content(page: unknown): PageContentRecord {
    assert(readable(page) && readable(page.content), PageSummary.MISSING);
    const content = page.content;
    assert(PageSummary.PHASES.includes(content.phase) && count(content.pictures) && count(content.width) && count(content.height) && count(content.bytes)
      && typeof content.checksum === 'string' && duration(content.generateMs) && duration(content.slowestPictureMs)
      && readable(content.idle) && [content.idle.windowMs, content.idle.callbacks, content.idle.timeouts, content.idle.longestGapMs].every(count),
      'Malformed page content record');
    return content as PageContentRecord; // Every field PageContentRecord names was checked above.
  }

  // Whether the pictures exist. Before the key has arrived there is no record yet; a failed generation is an error, not a wait.
  static prepared(page: unknown): boolean {
    if (!readable(page)) return false;
    const content = PageSummary.content(page);
    assert(content.phase !== 'error', 'The remote page could not generate its pictures');
    if (content.phase !== 'ready') return false;
    assert(content.pictures === PageSummary.PICTURES && content.bytes > 0 && /^[0-9a-f]{8}$/.test(content.checksum), 'Incomplete page content record');
    return true;
  }

  static gallery(page: unknown): GalleryRecord {
    assert(readable(page) && Array.isArray(page.runs), PageSummary.MISSING);
    const runs: unknown[] = page.runs.filter(run => readable(run) && run.name === 'images'), run = runs[0];
    assert(runs.length === 1 && readable(run) && readable(run.gallery), 'The gallery did not record exactly one run');
    const gallery = run.gallery;
    assert(count(gallery.columns) && count(gallery.elements) && count(gallery.tracked) && count(gallery.presentedImages) && duration(gallery.builtMs)
      && duration(gallery.decodedMs) && duration(gallery.paintedMs) && presented(gallery.presentedMs), 'Malformed gallery record');
    return gallery as GalleryRecord; // Every field GalleryRecord names was checked above.
  }

  // Whether the gallery is decoded and shown, so wheel input may begin. A gallery that already ended never will be.
  static shown(page: unknown): boolean {
    if (!readable(page) || !Array.isArray(page.runs) || page.runs.length === 0) return false;
    const run: unknown = page.runs.find(entry => readable(entry) && entry.name === 'images');
    assert(readable(run) && run.phase !== 'done', 'The gallery ended before wheel input: ' + (readable(run) ? String(run.end) : 'no record'));
    return PageSummary.gallery(page).paintedMs > 0;
  }

  // What cannot be compared about a gallery sample beyond what HeavySummary.producer() already names.
  static galleryInvalid(gallery: GalleryRecord): string[] {
    const invalid: string[] = [];
    if (gallery.elements < gallery.columns * 40 || gallery.columns < 1) invalid.push('gallery-incomplete');
    if (!(gallery.builtMs <= gallery.decodedMs && gallery.decodedMs <= gallery.paintedMs) || gallery.paintedMs <= 0) invalid.push('timings-out-of-order');
    return invalid;
  }

  // The finished record of page load `index`, which must be the latest one of a fixture at rest.
  static load(page: unknown, index: number): LoadRun {
    assert(readable(page) && Array.isArray(page.loads), PageSummary.MISSING);
    assert.equal(page.active, null, 'A page workload is still active');
    assert.equal(page.rejectedInputs, 0, 'The page fixture rejected an input');
    const run: unknown = page.loads[index];
    assert(page.loads.length === index + 1 && readable(run) && run.index === index, 'Page load did not record repeat ' + index);
    assert(run.phase === 'done' && PageSummary.ENDS.includes(run.end), 'Page load did not end: repeat ' + index);
    assert(duration(run.builtMs) && duration(run.decodedMs) && duration(run.markerMs) && duration(run.shownMs) && presented(run.presentedMs)
      && count(run.nodes) && count(run.images) && count(run.visibilityChanges), 'Malformed page load record: repeat ' + index);
    return run as LoadRun; // Every field LoadRun names was checked above.
  }

  static delivered(observation: PipelineObservation): LoadDelivered {
    assert(observation.kind === 'interval', 'Page load needs one uninterrupted viewer session');
    const { tileBatches, tileCommandBytes, imageCommands, cacheHits, cacheMisses, receivedBytes } = observation.delta;
    return { tileBatches, tileCommandBytes, imageCommands, cacheHits, cacheMisses, receivedBytes, elapsedMs: observation.elapsedMs };
  }

  // Why a repeat cannot be compared. A failed repeat stays in the report with these reasons.
  static invalid(repeat: LoadRepeat): string[] {
    const invalid: string[] = [], run = repeat.page;
    if (!repeat.matched || repeat.latencyMs === null) invalid.push('viewer-' + (repeat.reason ?? 'unmatched'));
    if (!run) invalid.push('page-record-missing');
    else {
      if (run.end !== 'dismissed') invalid.push('ended-by-' + run.end);
      // A hidden page gets no animation frames: its marker would be late because it was throttled, not because rendering was slow.
      if (run.visibilityChanges > 0) invalid.push('producer-hidden');
      if (!(run.builtMs <= run.decodedMs && run.decodedMs <= run.markerMs) || run.markerMs <= 0) invalid.push('timings-out-of-order');
      if (run.images !== PageSummary.LOAD_IMAGES || run.nodes < PageSummary.LOAD_NODES) invalid.push('layout-incomplete');
      // The viewer cannot have read the marker before the page painted it; both are durations from the same key press.
      if (repeat.latencyMs !== null && run.end === 'dismissed' && repeat.latencyMs + 1 < run.markerMs) invalid.push('marker-read-before-painted');
    }
    if (repeat.staticFrameRestored === false) invalid.push('static-frame-not-restored');
    return invalid;
  }

  // Cold and warm side by side, in order. Nothing is averaged across the first and the later repeats.
  static loads(repeats: readonly LoadRepeat[]): LoadSummary {
    const rows = repeats.map((repeat): LoadRow => ({ index: repeat.index, latencyMs: repeat.latencyMs, builtMs: repeat.page?.builtMs ?? null,
      decodedMs: repeat.page?.decodedMs ?? null, markerMs: repeat.page?.markerMs ?? null, presentedMs: repeat.page?.presentedMs ?? null,
      tileBatches: repeat.delivered?.tileBatches ?? null, tileCommandBytes: repeat.delivered?.tileCommandBytes ?? null }));
    const invalid = repeats.flatMap(repeat => repeat.invalid.map(reason => `repeat-${repeat.index}:${reason}`));
    if (repeats.length !== PageSummary.REPEATS || repeats.some((repeat, index) => repeat.index !== index)) invalid.push('repeats-missing');
    // Nothing may vary between repeats except what the browser has already done once.
    if (new Set(repeats.map(repeat => repeat.page?.nodes)).size > 1) invalid.push('layout-differs-between-repeats');
    const warm = repeats.slice(1).flatMap(repeat => repeat.matched && repeat.latencyMs !== null ? [repeat.latencyMs] : []);
    return { cold: rows[0] ?? null, warm: rows.slice(1), warmLatencyMs: HeavySummary.spread(warm), invalid,
      scope: 'cold is repeat 0: the first time this layout and these pictures were drawn in this browser process, after the default phases and '
        + 'the four heavy workloads had already drawn text, gradients, shadows, rounded corners and scaled images. warm is the later repeats, '
        + 'in order. latencyMs is the viewer key press to readable marker and layout pixels; the other times are on the remote page\'s clock.' };
  }
}
