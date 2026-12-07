import assert from 'node:assert/strict';
import type { Page } from 'playwright-core';
import { RenderOracle, type FixtureState, type PixelPoint } from './oracle.ts';
import { PixelWaiter } from './pixel-waiter.ts';
import { ViewerPipelineMetrics } from '../viewer-pipeline-metrics.ts';
import { ViewerInputProbe } from '../viewer-input-probe.ts';
import { PilotTab } from './single-tab.ts';
import { BatchCadence } from './batch-cadence.ts';
import { HeavySummary } from './heavy-summary.ts';
import { HeavyWorkloads, type HeavyPhase } from './heavy-workloads.ts';
import { PageSummary, type LoadRepeat, type LoadSummary } from './page-summary.ts';
import type { PageContentRecord } from './page-content.ts';
import type { GalleryRecord } from './page-fixture.ts';
import type { Frame } from './frame-size.ts';

type WorkloadRpc = { call(op: 'sample' | 'inspect' | 'pixels'): Promise<unknown> };
// `now` is the controller's clock in milliseconds; a test supplies its own.
type PageOwner = { readonly token: string; readonly tabState: unknown; readonly frame: Frame; readonly now?: () => number };
type PageGeometry = Pick<FixtureState, 'dpr' | 'left' | 'top' | 'innerWidth' | 'innerHeight' | 'scrollbarWidth'>;
export type LoadPhase = { name: 'load'; key: string; dismissKey: string; repeats: LoadRepeat[]; summary?: LoadSummary; scope: string };
export type ImagesPhase = HeavyPhase & { gallery?: GalleryRecord };
// The remote page's record arrives as untrusted JSON.
const readable = (value: unknown): value is Readonly<Record<string, unknown>> => value !== null && value !== undefined;
// Filled in as the workloads proceed, so a failed run keeps what it had recorded.
export type PageReport = { order: readonly string[]; prepareKey: string; content?: PageContentRecord; load: LoadPhase; images: ImagesPhase; scope: string };

// The two page workloads of a heavy run, after the four heavy ones on the same synthetic tab: a content-rich page whose
// completion is timed from the viewer key to readable viewer pixels, five times, and an image gallery that is scrolled.
export class PageWorkloads {
  static readonly KEYS = { prepare: 'p', load: 'o', dismiss: 'x', images: 'i' } as const;
  static readonly LOAD_TIMEOUT_MS = 20000; // The page gives up on a load after 30 s; the viewer stops waiting first.
  static readonly RECORD_WAIT_MS = 5000; // The key publishes the page's record as soon as it arrives.
  static readonly PREPARE_WAIT_MS = 70000; // The page gives up on generation after 60 s.
  static readonly SHOWN_WAIT_MS = 10000; // Keeps the gallery inside the 20 s the viewer's batch observer lives.
  static readonly MARKER = [233, 30, 99] as const;
  static readonly ANCHORS = [[0, 150, 136], [255, 193, 7]] as const;
  static readonly SCOPE = 'Appended to a heavy run, in this order: picture generation (untimed preparation), five page loads, the image gallery. '
    + 'The pictures are generated in the remote page from fixed seeds: content.checksum is equal wherever the same browser build ran. '
    + 'Each number is one sample on one synthetic page: not a website, a network load or a navigation.';
  static readonly LOAD_SCOPE = 'One key shows a content-rich static page over the fixture; the page paints its marker two animation frames after '
    + 'fonts and pictures are ready. latencyMs: viewer key press to the marker and two layout pixels readable in the viewer, as the default '
    + 'phases measure. delivered and resources span that same wait and exclude the dismissal. The oracle runs after each dismissal.';
  static readonly IMAGES_SCOPE = 'One finite image gallery, scrolled by the wheel series of the heavy scroll workload once every picture is decoded and '
    + 'shown. producer, delivery, rates, resources and pipeline mean what they mean for the heavy workloads; resources starts at the first '
    + 'wheel input. gallery holds the remote page\'s own times from the start key.';

  static report(): PageReport {
    const { prepare, load, dismiss, images } = PageWorkloads.KEYS;
    return { order: ['content', 'load', 'images'], prepareKey: prepare, load: { name: 'load', key: load, dismissKey: dismiss, repeats: [], scope: PageWorkloads.LOAD_SCOPE },
      images: { name: 'images', key: images, scope: PageWorkloads.IMAGES_SCOPE }, scope: PageWorkloads.SCOPE };
  }

  // The viewer pixels that show a finished page load: the completion marker, then one flat square near the top right and one at
  // the bottom left of the layout. PageContent draws them at these window positions in these colours.
  static points(fixture: PageGeometry): PixelPoint[] {
    assert.equal(fixture.dpr, 1);
    assert(Number.isInteger(fixture.innerHeight) && fixture.innerHeight >= 400 && fixture.innerWidth - fixture.scrollbarWidth >= 1240,
      'The remote window is too small for the page-load pixels');
    const [upper, lower] = PageWorkloads.ANCHORS;
    return [{ x: fixture.left + 28, y: fixture.top + 28, rgb: [...PageWorkloads.MARKER] }, { x: fixture.left + 1212, y: fixture.top + 28, rgb: [...upper] },
      { x: fixture.left + 28, y: fixture.top + fixture.innerHeight - 28, rgb: [...lower] }];
  }

  // Polls the remote page's own record. Every inspection is one owner round trip, so this stays outside the measured intervals.
  static async until(page: Page, rpc: WorkloadRpc, owner: PageOwner, done: (state: unknown) => boolean, waitMs: number, what: string): Promise<FixtureState> {
    const now = owner.now ?? ((): number => performance.now());
    for (const started = now(); ;) {
      const fixture = RenderOracle.fixture(await rpc.call('inspect'));
      PilotTab.assertSame(owner.tabState, fixture.tabState);
      if (done(fixture.page)) return fixture;
      assert(now() - started < waitMs, 'The remote page did not finish ' + what);
      await page.waitForTimeout(250);
    }
  }

  // The fixture at rest before a page workload: same tab, focused, nothing active and nothing rejected.
  static async rest(rpc: WorkloadRpc, owner: PageOwner, pending?: string): Promise<FixtureState> {
    const fixture = RenderOracle.fixture(await rpc.call('inspect'));
    PilotTab.assertSame(owner.tabState, fixture.tabState);
    HeavySummary.settled(fixture.heavy);
    HeavySummary.settled(fixture.page, pending);
    assert(fixture.focused, 'Page workload needs the focused fixture');
    return fixture;
  }

  static async prepare(page: Page, rpc: WorkloadRpc, owner: PageOwner): Promise<PageContentRecord> {
    const initial = RenderOracle.fixture(await rpc.call('inspect'));
    PilotTab.assertSame(owner.tabState, initial.tabState);
    HeavySummary.settled(initial.heavy);
    assert(initial.focused, 'Page workload needs the focused fixture');
    assert.equal(initial.page, undefined, 'The page fixture was used before its preparation');
    await page.keyboard.press(PageWorkloads.KEYS.prepare);
    // Without the page fixture nothing answers the key: say so instead of waiting out a generation that never started.
    await PageWorkloads.until(page, rpc, owner, state => state !== undefined && state !== null, PageWorkloads.RECORD_WAIT_MS, 'publishing its record. ' + PageSummary.MISSING);
    const ready = await PageWorkloads.until(page, rpc, owner, PageSummary.prepared, PageWorkloads.PREPARE_WAIT_MS, 'generating its pictures');
    return PageSummary.content(ready.page);
  }

  static async load(page: Page, rpc: WorkloadRpc, owner: PageOwner, phase: LoadPhase, settled: string): Promise<string> {
    for (let index = 0; index < PageSummary.REPEATS; index++) {
      const initial = await PageWorkloads.rest(rpc, owner);
      assert(readable(initial.page) && Array.isArray(initial.page.loads) && initial.page.loads.length === index, 'Page load repeats are out of step');
      const repeat: LoadRepeat = { index, temperature: index === 0 ? 'cold' : 'warm', matched: false, reason: 'not-observed', latencyMs: null, invalid: [] };
      phase.repeats.push(repeat);
      const metrics = new ViewerPipelineMetrics();
      metrics.observe(await page.evaluate(RenderOracle.snapshot));
      const before = RenderOracle.sample(await rpc.call('sample'));
      await page.evaluate(PixelWaiter.arm, { token: owner.token, key: PageWorkloads.KEYS.load, points: PageWorkloads.points(initial),
        width: owner.frame.width, height: owner.frame.height, timeoutMs: PageWorkloads.LOAD_TIMEOUT_MS });
      await page.keyboard.press(PageWorkloads.KEYS.load);
      Object.assign(repeat, await page.evaluate(PixelWaiter.result, owner.token));
      repeat.delivered = PageSummary.delivered(metrics.observe(await page.evaluate(RenderOracle.snapshot)));
      repeat.resources = RenderOracle.delta(before, RenderOracle.sample(await rpc.call('sample')));
      // The page keeps the layout until this key (or its own deadline), so a slow viewer never misses the marker.
      await page.keyboard.press(PageWorkloads.KEYS.dismiss);
      await page.evaluate(ViewerInputProbe.flushHostInput);
      await page.waitForTimeout(550);
      const after = RenderOracle.fixture(await rpc.call('inspect'));
      PilotTab.assertSame(owner.tabState, after.tabState);
      repeat.page = PageSummary.load(after.page, index);
      assert(after.scrollY === initial.scrollY && after.sequence === initial.sequence && after.trusted === initial.trusted,
        'Page load changed the static fixture state');
      // Every repeat starts from the same settled frame: that, and what the browser has drawn before, is all that differs.
      repeat.oracle = await RenderOracle.checkpoint(page, rpc, owner.frame);
      repeat.staticFrameRestored = repeat.oracle.sha256 === settled;
      settled = repeat.oracle.sha256;
      repeat.invalid = PageSummary.invalid(repeat);
      console.log(JSON.stringify({ stage: 'page-load', index, temperature: repeat.temperature, latencyMs: repeat.latencyMs, page: repeat.page,
        delivered: repeat.delivered, invalid: repeat.invalid }));
    }
    phase.summary = PageSummary.loads(phase.repeats);
    return settled;
  }

  // The same sequence as one heavy `scroll` workload, except that wheel input waits for the page's own "decoded and shown".
  static async images(page: Page, rpc: WorkloadRpc, owner: PageOwner, phase: ImagesPhase, settled: string): Promise<void> {
    const initial = await PageWorkloads.rest(rpc, owner, phase.name);
    phase.before = initial;
    const metrics = new ViewerPipelineMetrics();
    metrics.observe(await page.evaluate(RenderOracle.snapshot));
    await page.evaluate(BatchCadence.arm, owner.token);
    await page.keyboard.press(phase.key);
    await page.waitForTimeout(HeavyWorkloads.SCROLL_LEAD_MS);
    await PageWorkloads.until(page, rpc, owner, PageSummary.shown, PageWorkloads.SHOWN_WAIT_MS, 'decoding and showing its gallery');
    const before = RenderOracle.sample(await rpc.call('sample'));
    for (let step = 0; step < HeavyWorkloads.WHEEL_STEPS; step++) {
      await page.mouse.wheel(0, HeavyWorkloads.wheelDelta(step));
      await page.waitForTimeout(24);
    }
    await page.waitForTimeout(HeavyWorkloads.SCROLL_TAIL_MS);
    phase.resources = RenderOracle.delta(before, RenderOracle.sample(await rpc.call('sample')));
    await page.evaluate(ViewerInputProbe.flushHostInput);
    await page.waitForTimeout(550);
    phase.cadence = await page.evaluate(BatchCadence.collect, owner.token);
    phase.pipeline = metrics.observe(await page.evaluate(RenderOracle.snapshot));
    const after = RenderOracle.fixture(await rpc.call('inspect'));
    phase.after = after;
    PilotTab.assertSame(owner.tabState, after.tabState);
    const producer = HeavyWorkloads.producer(phase, after.page);
    phase.gallery = PageSummary.gallery(after.page);
    phase.delivery = HeavySummary.delivery(phase.cadence);
    assert.deepEqual([...producer.invalid, ...PageSummary.galleryInvalid(phase.gallery), ...phase.delivery.invalid], [], 'images workload is not a valid sample');
    phase.rates = HeavySummary.rates(producer, phase.pipeline);
    assert(after.scrollY === initial.scrollY && after.sequence === initial.sequence && after.trusted === initial.trusted,
      'images workload changed the static fixture state');
    phase.oracle = await RenderOracle.checkpoint(page, rpc, owner.frame);
    phase.staticFrameRestored = phase.oracle.sha256 === settled;
    console.log(JSON.stringify({ stage: 'page-images', rates: phase.rates, gallery: phase.gallery, producer: { ...producer, scroll: undefined },
      resources: phase.resources, staticFrameRestored: phase.staticFrameRestored }));
  }

  static async run(page: Page, rpc: WorkloadRpc, owner: PageOwner, output: PageReport = PageWorkloads.report()): Promise<PageReport> {
    // HeavyWorkloads.run() left the pointer over page content and the viewer at one CSS pixel per frame pixel.
    const settled = (await RenderOracle.checkpoint(page, rpc, owner.frame)).sha256;
    output.content = await PageWorkloads.prepare(page, rpc, owner);
    console.log(JSON.stringify({ stage: 'page-content', content: output.content }));
    const loaded = await PageWorkloads.load(page, rpc, owner, output.load, settled);
    await PageWorkloads.images(page, rpc, owner, output.images, loaded);
    // Judged after both workloads ran, so a failed repeat keeps its record and the records that followed it.
    assert.deepEqual(output.load.summary?.invalid, [], 'Page loads are not valid samples');
    assert.equal(output.images.staticFrameRestored, true, 'The image gallery did not return to the previous static frame');
    return output;
  }
}
