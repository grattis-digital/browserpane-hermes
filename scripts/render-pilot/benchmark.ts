import assert from 'node:assert/strict';
import { readFile, writeFile } from 'node:fs/promises';
import { chromium, type Browser, type Page } from 'playwright-core';
import { RenderRpc } from './rpc.ts';
import { RenderOracle, type FixtureState, type OracleMatch, type ResourceDelta, type ResourceSample } from './oracle.ts';
import { PixelWaiter, type PixelResult } from './pixel-waiter.ts';
import { ViewerPipelineMetrics } from '../viewer-pipeline-metrics.ts';
import { ViewerInputProbe } from '../viewer-input-probe.ts';
import { CaptureTimingSummary } from '../viewer-pipeline-metrics.ts';
import { ReadbackDiagnostics } from '../readback-diagnostics.ts';
import { DamageAnalysisDiagnostics } from '../damage-analysis-diagnostics.ts';
import { RenderPilotCleanup } from './cleanup.ts';
import { GpuStatus } from '../../server/gpu-status.ts';
import { StockWorkloads, type RoundTrip, type StockPhase, type TracedPhase } from './stock-workloads.ts';
import { StockInputSummary, type InputBreakdown } from './stock-input-summary.ts';
import { PilotTab } from './single-tab.ts';
import { HeavyWorkloads, type HeavyPhase } from './heavy-workloads.ts';
import { PageWorkloads, type PageReport } from './page-workloads.ts';
import { VideoWorkload, type VideoPhase } from './video-workload.ts';
import { FrameSize } from './frame-size.ts';

// The config file and every owner reply are untrusted JSON: any field of a non-nullish value can be read as unknown.
type Fields = Readonly<Record<string, unknown>>;
// The owner's readiness record. A value of any JSON kind satisfies `customChromium`: it is nullish or readable.
type PilotReady = Fields & { readonly url: string; readonly token: string; readonly features: Fields; readonly customChromium?: Fields | null };
type PipelineObservation = ReturnType<ViewerPipelineMetrics['observe']>;
type InputSample = { sequence: number } & Partial<PixelResult>;
type Phase = TracedPhase & { name: string; warmup: InputSample[]; samples: InputSample[]; traceStart?: unknown;
  pipeline?: PipelineObservation; inputBreakdown?: InputBreakdown; oracle?: OracleMatch;
  latency?: { n: number; p50: number | null | undefined; p95: number | null | undefined; max: number | null | undefined } };
type Report = { date: string; phases: Phase[]; passed: boolean; scope: string; accounting: string;
  owner?: unknown; samplePauseMs?: number; frameSize?: string; diagnosticOnly?: boolean; tabState?: unknown; remoteGpu?: Fields; remoteGpuAfter?: Fields;
  viewerVersion?: string; errors?: string[]; viewerConsole?: string[]; downloads?: string[]; geometry?: FixtureState; viewerRenderer?: unknown;
  coldOracle?: OracleMatch; controlRoundTripBefore?: RoundTrip; controlRoundTripAfter?: RoundTrip; stockWorkloads?: StockPhase[]; heavyWorkloads?: HeavyPhase[]; pageWorkloads?: PageReport;
  videoWorkload?: VideoPhase;
  rest?: { idleSuspendS: number; awayMs: number; resting: Fields; returnMs: number; oracle: OracleMatch; after: Fields };
  idle?: { resources: ResourceDelta; pipeline: PipelineObservation }; nativeDamageTrace?: Fields; nativeDamageOracle?: OracleMatch;
  gpuLifecycle?: { width: number; height: number }[]; gpuResizeOracle?: OracleMatch; gpuReconnectOracle?: OracleMatch;
  captureTimings?: ReturnType<typeof CaptureTimingSummary.parse>; readback?: ReturnType<typeof ReadbackDiagnostics.parse>;
  damageAnalysis?: ReturnType<typeof DamageAnalysisDiagnostics.parse>; error?: string | undefined; viewerState?: unknown };
type ViewerSession = { readonly connected?: boolean; getRenderDiagnostics(): unknown; getSessionStats(): unknown };
// Page-side view of `window` inside the callbacks passed to the viewer page; erased at runtime.
declare const window: Window & { browserpaneSession?: ViewerSession };
const readable = (value: unknown): value is Fields => value !== null && value !== undefined;
const fields = (value: unknown): Fields => { assert(readable(value), 'Malformed pilot value'); return value; };
const pilotReady = (value: Fields): value is PilotReady => typeof value.url === 'string' && typeof value.token === 'string' && readable(value.features);
const integer = (value: unknown): value is number => Number.isInteger(value);
const length = (value: unknown): unknown => readable(value) ? value.length : undefined;
const message = (error: unknown): string => error instanceof Error ? error.message : String(error);

// Operator-only explicit config; never run in CI or use an existing browser/profile.
const config = fields(JSON.parse(await readFile(process.argv[2] ?? '', 'utf8')));
assert.equal(config.allowLan, true);
assert(integer(config.samples) && config.samples >= 3 && config.samples <= 40);
// Optional idle time before every latency input, so a device that powers down between inputs shows it.
const samplePauseMs = config.samplePauseMs ?? 0;
assert(integer(samplePauseMs) && samplePauseMs >= 0 && samplePauseMs <= 2000, 'samplePauseMs must be a whole number from 0 to 2000');
const report: Report = { date: new Date().toISOString(), phases: [], passed: false,
  scope: 'Synthetic keyboard-to-readable-viewer-pixel latency; actual damage/tile/cache/QUIC stack; not native wheel, physical scanout, site load or video throughput',
  accounting: 'IP-layer bytes from owned firewall chain, not Ethernet bytes. CPU intervals include harness checkpoint/wait overhead. Full-surface correctness readbacks are outside measured intervals.' };
if (samplePauseMs) report.samplePauseMs = samplePauseMs;
// Optional remote frame size, checked before the owner is started; the default leaves the report as it was.
const frame = FrameSize.from(config);
if (frame.name !== FrameSize.DEFAULT.name) report.frameSize = frame.name;
const rpc = RenderRpc.launch(config);
let browser: Browser | undefined, page: Page | undefined;
try {
  const ready = fields(await rpc.ready());
  console.log(JSON.stringify({ stage: 'ready', mode: ready.mode }));
  report.owner = ready;
  assert(pilotReady(ready), 'Malformed pilot readiness');
  // The owner captures its own configured size and names it only when it is not the default.
  assert.equal(ready.frameSize ?? FrameSize.DEFAULT.name, frame.name, `The owner does not run at the local frameSize ${frame.name}: set the same value in both config files`);
  if (ready.features.stockGpuTrace) report.diagnosticOnly = true;
  if (config.customChromium) {
    assert.equal(ready.customChromium?.sha256, fields(config.customChromium).sha256);
    assert.equal(ready.customChromium?.surfaceDamage, fields(config.customChromium).surfaceDamage);
    assert.equal(ready.customChromium?.runningBinaryVerified, true);
  }
  if (ready.features.nativeDamageTrace) {
    report.scope = 'Finite synthetic native-damage diagnostic; not input latency or throughput';
    report.diagnosticOnly = true;
  }
  assert.equal(ready.url, config.viewerUrl);
  report.tabState = fields(await rpc.call('install')).tabState;
  report.remoteGpu = fields(await rpc.call('gpu'));
  PilotTab.assertSame(report.tabState, report.remoteGpu.tabState);
  // GpuStatus reads untrusted input through optional fields; `?? null` only re-spells unknown as absent-or-present.
  if (ready.mode !== 'cpu') GpuStatus.validate({ featureStatus: report.remoteGpu.features ?? null, auxAttributes: report.remoteGpu.aux ?? null });
  browser = await chromium.launch({ channel: 'chrome', headless: true, chromiumSandbox: true });
  report.viewerVersion = browser.version();
  const context = await browser.newContext({ viewport: FrameSize.viewport(frame), deviceScaleFactor: 1,
    ignoreHTTPSErrors: true }); // Isolated synthetic HTTPS only; WebTransport remains certificate-hash pinned.
  page = await context.newPage();
  assert.equal(context.pages().length, 1, 'Viewer must retain one local tab');
  const errors: string[] = [], downloads: string[] = [];
  page.on('pageerror', error => errors.push(error.message));
  // The viewer's own warnings and errors (a failed stream read, a renderer fallback): recorded, bounded, never a verdict.
  const viewerConsole: string[] = [];
  page.on('console', entry => {
    if (viewerConsole.length < 50 && ['error', 'warning'].includes(entry.type())) viewerConsole.push(entry.text().slice(0, 300));
  });
  report.viewerConsole = viewerConsole;
  page.on('download', download => {
    downloads.push(download.suggestedFilename());
    void download.cancel().catch((error: unknown) => errors.push('Download cancellation failed: ' + message(error)));
  });
  report.errors = errors; report.downloads = downloads;
  await page.goto(ready.url, { timeout: 20000 });
  await page.locator('#resolution').selectOption(frame.name);
  await page.locator('#density').selectOption('1');
  await page.waitForFunction(({ width, height }) => window.browserpaneSession?.connected
    && document.querySelector<HTMLCanvasElement>('#screen canvas')?.width === width
    && document.querySelector<HTMLCanvasElement>('#screen canvas')?.height === height, frame, { timeout: 45000 });
  await page.waitForTimeout(2400); // Existing startup resize retries are outside measurements.
  console.log(JSON.stringify({ stage: 'viewer-connected', mode: ready.mode }));
  await page.locator('#screen canvas').first().click({ position: { x: 350, y: 400 } });
  await page.evaluate(ViewerInputProbe.flushHostInput);
  const fixture = RenderOracle.fixture(await rpc.call('inspect'));
  PilotTab.assertSame(report.tabState, fixture.tabState);
  console.log(JSON.stringify({ stage: 'fixture-focused', mode: ready.mode }));
  report.geometry = fixture;
  assert(fixture.focused && fixture.dpr === 1 && fixture.sequence === 0 && fixture.scrollY === 0);
  // The viewer page was awaited as connected above; a missing session still throws in the page.
  report.viewerRenderer = await page.evaluate(() => window.browserpaneSession!.getRenderDiagnostics());
  report.coldOracle = await RenderOracle.checkpoint(page, rpc, frame);
  console.log(JSON.stringify({ stage: 'cold-pixels-matched', mode: ready.mode }));
  if (ready.features.stockGpuWorkloads) report.controlRoundTripBefore = await StockWorkloads.controlRoundTrip(page);
  let sequence = 0, scrollY = 0;
  const phases: [string, string, number][] = ready.features.nativeDamageTrace ? [] : [['sparse', 'a', 0], ['half-tile-scroll', 's', 32],
    ['tile-scroll', 'd', 64], ['cached-return', 'u', -64]];
  for (const [name, key, movement] of phases) {
    const phase: Phase = { name, warmup: [], samples: [] };
    report.phases.push(phase);
    let before: ResourceSample | undefined, metrics: ViewerPipelineMetrics | undefined;
    for (let i = 0; i < config.samples + 3; i++) {
      if (i === 3) {
        phase.traceStart = await StockWorkloads.begin(rpc, ready.features.stockGpuTrace);
        metrics = new ViewerPipelineMetrics();
        metrics.observe(await page.evaluate(RenderOracle.snapshot));
        before = RenderOracle.sample(await rpc.call('sample'));
      }
      sequence++; scrollY = Math.max(0, scrollY + movement);
      await page.evaluate(PixelWaiter.arm, { token: ready.token, key,
        points: RenderOracle.points(fixture, sequence, scrollY), width: frame.width, height: frame.height });
      await page.keyboard.press(key);
      const result = await page.evaluate(PixelWaiter.result, ready.token);
      (i < 3 ? phase.warmup : phase.samples).push({ sequence, ...result });
      assert(result?.matched, `${name} input ${sequence}: ${result?.reason}`);
      await page.waitForTimeout(samplePauseMs + 23 + i % 5 * 7); // Avoid a fixed phase-lock to the capture cadence.
    }
    assert(before && metrics, 'Measured interval never started');
    phase.resources = RenderOracle.delta(before, RenderOracle.sample(await rpc.call('sample')));
    phase.pipeline = metrics.observe(await page.evaluate(RenderOracle.snapshot));
    await StockWorkloads.end(rpc, phase, ready.features.stockGpuTrace,
      ready.features.stockGpuWorkloads && ready.features.captureTimings);
    if (ready.features.stockGpuTrace) phase.inputBreakdown = StockInputSummary.pair(fields(phase.trace).inputSummary, phase.samples);
    assert.equal(phase.pipeline.kind, 'interval');
    const actual = fields(await rpc.call('inspect'));
    PilotTab.assertSame(report.tabState, actual.tabState);
    assert.equal(actual.sequence, sequence); assert.equal(actual.trusted, sequence); assert.equal(actual.scrollY, scrollY);
    phase.oracle = await RenderOracle.checkpoint(page, rpc, frame);
    const sorted = phase.samples.map(s => s.latencyMs).sort((a, b) => Number(a)-Number(b));
    phase.latency = { n: sorted.length, p50: sorted[Math.ceil(sorted.length*.5)-1],
      p95: sorted[Math.ceil(sorted.length*.95)-1], max: sorted.at(-1) };
    console.log(JSON.stringify({ mode: ready.mode, phase: name, latency: phase.latency, resources: phase.resources, pipeline: phase.pipeline }));
  }
  if (ready.features.stockGpuWorkloads) {
    report.stockWorkloads = [];
    await StockWorkloads.run(page, rpc, ready.features, report.stockWorkloads);
    for (const workload of report.stockWorkloads) {
      PilotTab.assertSame(report.tabState, workload.before?.tabState);
      PilotTab.assertSame(report.tabState, workload.after?.tabState);
    }
    report.controlRoundTripAfter = await StockWorkloads.controlRoundTrip(page);
  }
  const idleMetrics = new ViewerPipelineMetrics();
  idleMetrics.observe(await page.evaluate(RenderOracle.snapshot));
  const idleStart = RenderOracle.sample(await rpc.call('sample'));
  await page.waitForTimeout(3000);
  report.idle = { resources: RenderOracle.delta(idleStart, RenderOracle.sample(await rpc.call('sample'))),
    pipeline: idleMetrics.observe(await page.evaluate(RenderOracle.snapshot)) };
  if (ready.features.heavyWorkloads) {
    report.heavyWorkloads = []; // Filled in place: a failed workload keeps the records made so far.
    await HeavyWorkloads.run(page, rpc, { token: ready.token, tabState: report.tabState, frame }, report.heavyWorkloads);
    // The page workloads follow the four heavy ones, so those run exactly as they did without them.
    report.pageWorkloads = PageWorkloads.report();
    await PageWorkloads.run(page, rpc, { token: ready.token, tabState: report.tabState, frame }, report.pageWorkloads);
  }
  if (ready.features.videoWorkload) {
    // After every other workload, so they run exactly as they did without it. Filled in place like the others.
    report.videoWorkload = VideoWorkload.report();
    await VideoWorkload.run(page, rpc, { token: ready.token, tabState: report.tabState }, report.videoWorkload);
  }
  if (ready.features.nativeDamageTrace) {
    report.nativeDamageTrace = fields(await rpc.call('native-damage-trace'));
    report.nativeDamageOracle = await RenderOracle.checkpoint(page, rpc);
    if (ready.customChromium) {
      // Number() is the coercion `>` applied to these untrusted lengths before.
      assert(Number(length(report.nativeDamageTrace.xdamage)) > 0, 'Custom diagnostic produced no XDamage evidence');
      const swaps = fields(fields(report.nativeDamageTrace.summary).eglDamageSwaps).length;
      if (ready.customChromium.surfaceDamage) assert(Number(swaps) > 0, 'Custom feature produced no selective EGL swaps');
      else assert.equal(swaps, 0, 'Disabled custom feature produced selective swaps');
    }
  }
  if (ready.mode === 'gpu-tail') {
    report.gpuLifecycle = [];
    // Same viewer page, browser process and remote tab. Outside timing windows.
    for (const [width, height] of FrameSize.lifecycle(frame)) {
      await page.locator('#resolution').selectOption(`${width}x${height}`);
      await page.waitForFunction(({ width, height }) => {
        const canvas = document.querySelector<HTMLCanvasElement>('#screen canvas');
        return window.browserpaneSession?.connected && canvas?.width === width && canvas?.height === height;
      }, { width, height }, { timeout: 45000 });
      await page.waitForTimeout(1000);
      report.gpuLifecycle.push({ width, height });
    }
    report.gpuResizeOracle = await RenderOracle.checkpoint(page, rpc, frame);
    await page.reload({ timeout: 20000 });
    await page.waitForFunction(width => window.browserpaneSession?.connected
      && document.querySelector<HTMLCanvasElement>('#screen canvas')?.width === width, frame.width, { timeout: 45000 });
    await page.waitForTimeout(2400);
    report.gpuReconnectOracle = await RenderOracle.checkpoint(page, rpc, frame);
  }
  const idleSuspendS = fields(ready.lab).idleSuspendS;
  if (config.restCheck === true) {
    // The viewer leaves for longer than the idle time: the browser must rest and stay healthy, and when the viewer
    // returns it must run again with a correct picture. Nothing here touches Chromium while it rests: the owner's
    // `rest` reads health and logs only, and `sample` reads the host's counters.
    assert(integer(idleSuspendS) && idleSuspendS >= 10, 'restCheck needs idleSuspendS');
    const left = Date.now();
    await page.goto('about:blank');
    for (let waited = 0; waited < idleSuspendS + 25; waited += 5) { await page.waitForTimeout(5000); await rpc.call('sample'); }
    const resting = fields(await rpc.call('rest')), awayMs = Date.now() - left, back = Date.now();
    await page.goto(ready.url, { timeout: 20000 });
    await page.locator('#resolution').selectOption(frame.name);
    await page.locator('#density').selectOption('1');
    await page.waitForFunction(({ width, height }) => window.browserpaneSession?.connected
      && document.querySelector<HTMLCanvasElement>('#screen canvas')?.width === width
      && document.querySelector<HTMLCanvasElement>('#screen canvas')?.height === height, frame, { timeout: 45000 });
    const returnMs = Date.now() - back;
    await page.waitForTimeout(2400);
    report.rest = { idleSuspendS, awayMs, resting, returnMs, oracle: await RenderOracle.checkpoint(page, rpc, frame), after: fields(await rpc.call('rest')) };
    console.log(JSON.stringify({ stage: 'rest-checked', resting: report.rest.resting, returnMs }));
  }
  report.remoteGpuAfter = fields(await rpc.call('gpu'));
  PilotTab.assertSame(report.tabState, report.remoteGpuAfter.tabState);
  assert.equal(context.pages().length, 1, 'Unexpected extra local viewer tab');
  if (ready.features.captureTimings) {
    const logs = await rpc.call('timings');
    assert(typeof logs === 'string', 'Timing logs must be text');
    report.captureTimings = CaptureTimingSummary.parse(logs);
    report.readback = ReadbackDiagnostics.parse(logs);
    report.damageAnalysis = DamageAnalysisDiagnostics.parse(logs);
    report.diagnosticOnly = true; // Do not pool its input timings with clean runs.
  }
  if (ready.mode !== 'cpu') GpuStatus.validate({ featureStatus: report.remoteGpuAfter.features ?? null, auxAttributes: report.remoteGpuAfter.aux ?? null });
  assert.equal(errors.length, 0); assert.equal(downloads.length, 0);
  report.passed = true;
} catch (error) {
  report.error = error instanceof Error ? error.stack : String(error); process.exitCode = 1;
  if (page && !page.isClosed()) report.viewerState = await page.evaluate(() => ({
    connected: window.browserpaneSession?.connected, text: document.body.innerText.slice(0, 2000),
    render: window.browserpaneSession?.getRenderDiagnostics(), stats: window.browserpaneSession?.getSessionStats(),
  })).catch(() => null);
  console.error(error);
} finally {
  const cleanup = await RenderPilotCleanup.run(rpc, browser);
  Object.assign(report, cleanup);
  if (!cleanup.ok) { report.passed = false; process.exitCode = 1; }
  await writeFile(process.argv[3] ?? '', JSON.stringify(report, null, 2) + '\n', { mode: 0o600, flag: 'wx' });
}
