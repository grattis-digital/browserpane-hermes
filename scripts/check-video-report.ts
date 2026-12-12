// A real viewer in headless Chrome watches a synthetic video in a disposable local container. With BPANE_VIDEO_STATS=1 the
// container's log must then hold the viewer's own report next to the gateway's counts (`viewer video:`), once for an
// interval and once for hiding the tab, and the page's own counters (`page video:`). Without the setting it must hold none.
import assert from 'node:assert/strict';
import { execFileSync, spawnSync } from 'node:child_process';
import { randomUUID } from 'node:crypto';
import { mkdir, writeFile } from 'node:fs/promises';
import { fileURLToPath } from 'node:url';
import { chromium } from 'playwright';
import { RawChrome, type RawPage } from './raw-chrome.ts';
import { HiddenViewerFixture } from './hidden-viewer-fixture.ts';
import { VideoReportLines, type VideoLine } from './video-report-lines.ts';

// `docker inspect` fields read below; the assertions that follow are their only validation.
type Container = { Id: string; State: { Running: boolean }; Mounts: unknown[];
  Config: { Labels?: Record<string, string>; Env: string[] };
  HostConfig: { PortBindings?: Record<string, { HostIp: string; HostPort: string }[] | null> } };
type ViewerState = { status: string; batches: number; datagrams: number; h264: boolean;
  visibility: string; animationFrames: number; errors: string[] };

const containerName = process.argv[2] ?? 'browserpane-pipeline-viewer';
const inspect: Container = JSON.parse(execFileSync('docker', ['inspect', '--type', 'container', containerName], { encoding: 'utf8' }))[0];
assert.equal(inspect.Config.Labels?.['browserpane.test'], 'pipeline', 'Refusing a non-test container');
assert.equal(inspect.State.Running, true);
assert(inspect.Config.Env.includes('BPANE_PIPELINE_TEST=1'), 'Missing disposable runtime guard');
assert.deepEqual(inspect.Mounts, [], 'Persistent/shared mounts are not allowed');
for (const bindings of Object.values(inspect.HostConfig.PortBindings ?? {})) {
  for (const binding of bindings ?? []) assert.equal(binding.HostIp, '127.0.0.1', 'Ports must be loopback-only');
}
const tcp = inspect.HostConfig.PortBindings?.['8090/tcp']?.[0]?.HostPort;
assert(tcp, 'The viewer port is not published');
const containerId = inspect.Id; // Every later command pins this exact inspected container.
const stats = inspect.Config.Env.includes('BPANE_VIDEO_STATS=1');
const since = new Date().toISOString();
const delay = (ms: number) => new Promise(resolve => setTimeout(resolve, ms));
const outputDir = fileURLToPath(new URL('../test-results', import.meta.url));

// A 960x540 canvas stream at 30 frames a second: no file, network or randomness.
const VIDEO = `<canvas id=c width=960 height=540 hidden></canvas>
<video id=v muted autoplay playsinline style="position:fixed;left:80px;top:120px;width:960px;height:540px;background:#000"></video>
<script>{ const x = c.getContext('2d'); let f = 0;
setInterval(() => { x.fillStyle = 'hsl(' + (f * 7 % 360) + ' 55% 38%)'; x.fillRect(0, 0, 960, 540);
  x.fillStyle = '#fff'; x.fillRect(40 + f * 12 % 720, 190, 160, 160); f++; }, 1000 / 30);
v.srcObject = c.captureStream(30); v.play(); }</script>`;
const STATE = `(async () => { const s = window.browserpaneSession, video = s?.getSessionStats?.().video;
  const h264 = typeof VideoDecoder === 'function'
    && (await VideoDecoder.isConfigSupported({ codec: 'avc1.42002a' }).catch(() => ({ supported: false }))).supported === true;
  return { status: document.querySelector('#status')?.textContent ?? '', batches: s?.getTileCacheStats?.().batchesQueued ?? 0,
    datagrams: video?.datagrams ?? 0, h264, visibility: document.visibilityState,
    animationFrames: window.__frames ?? 0, errors: window.__errors ?? [] }; })()`;
// What the viewer's own page needs to draw at all, counted before the viewer's script runs.
const WITNESS = `window.__frames = 0; window.__errors = [];
  addEventListener('error', event => { if (window.__errors.length < 8) window.__errors.push(String(event.message).slice(0, 200)); });
  (function tick() { window.__frames++; requestAnimationFrame(tick); })();`;

// Both streams: the services of the container write their lines to either.
function lines(prefix: 'viewer video: ' | 'page video: '): string[] {
  const logs = spawnSync('docker', ['logs', '--since', since, containerId], { encoding: 'utf8', maxBuffer: 64 << 20, timeout: 20000 });
  assert.equal(logs.status, 0, 'docker logs failed');
  return VideoReportLines.find(logs.stdout + logs.stderr, prefix);
}

async function until<T>(read: () => Promise<T> | T, done: (value: T) => boolean, timeoutMs: number, what: string): Promise<T> {
  for (const start = performance.now(); ;) {
    const value = await read();
    if (done(value)) return value;
    assert(performance.now() - start < timeoutMs, `Timed out waiting for ${what}: ${JSON.stringify(value)}`);
    await delay(250);
  }
}

const report: Record<string, unknown> = { container: containerName, stats, passed: false };
const fixture = new HiddenViewerFixture(containerId, randomUUID());
let chrome: RawChrome | undefined, viewer: RawPage | undefined;
try {
  // No Chromium sandbox, as Playwright launches the other viewer checks: it loads only the local viewer.
  chrome = await RawChrome.launchPatiently(process.env.BPANE_TEST_BROWSER_PATH ?? chromium.executablePath(), [
    '--no-sandbox', '--host-resolver-rules=MAP localhost 127.0.0.1', '--window-size=1280,800']);
  fixture.open([20, 24, 32], VIDEO);
  viewer = await chrome.open('about:blank');
  await viewer.call('Page.enable');
  await viewer.call('Page.addScriptToEvaluateOnNewDocument', { source: WITNESS });
  await viewer.call('Page.navigate', { url: `http://localhost:${tcp}/browser/` });
  const watching = viewer;
  const state = () => watching.evaluate<ViewerState>(STATE);
  await until(state, s => s.status.startsWith('Connected') && s.batches > 0, 45000, 'the viewer to connect');
  const playing = await until(state, s => s.datagrams > 0, 30000, 'video datagrams at the viewer');
  report.viewerDecodesH264 = playing.h264;

  if (!stats) {
    // Off: the viewer still reports, and the gateway drops it unlogged.
    await delay(15000);
    assert((await state()).datagrams > playing.datagrams, 'The video stopped');
    assert.deepEqual(lines('viewer video: '), [], 'A viewer report was logged without BPANE_VIDEO_STATS=1');
    assert.deepEqual(lines('page video: '), [], 'Page counters were logged without BPANE_VIDEO_STATS=1');
  } else {
    const first: VideoLine = VideoReportLines.viewer((await until(() => lines('viewer video: '), found => found.length > 0, 25000,
      'the first viewer report in the log'))[0]!); // length > 0 was awaited
    report.interval = first;
    assert.equal(first.reason, 0, 'The first report is an interval report');
    // Ten seconds on the viewer's timer; the margin is for a loaded test machine.
    assert(first.ms! > 0 && first.ms! <= 15000, 'An interval report covers about ten seconds');
    assert(first.gatewayMs! >= first.ms! - 1000, 'The gateway had this viewer for less time than the viewer reported');
    assert(first.datagrams! > 0 && first.datagramBytes! > first.datagrams! * 21 && first.units! > 0, 'The viewer counted no video');
    // The gateway reads its own counts when the report arrives: it has queued and sent at least what the viewer had by then.
    assert(first.queued! >= first.datagrams! && first.wire! >= first.datagrams!, 'The viewer received more than the gateway sent');
    assert(first.reliable! > 0, 'No keyframe went on the reliable stream');
    if (playing.h264) assert(first.submitted! > 0 && first.decoded! > 0, 'The viewer decoded nothing');
    // The viewer draws on animation frames. A headless browser on a machine whose display sleeps gets none; the report
    // then rightly says that pictures were decoded and none drawn, which is the browser's state and not a failure here.
    const animates = (await state()).animationFrames - playing.animationFrames >= 30;
    report.viewerAnimates = animates;
    if (playing.h264 && animates) assert(first.committed! > 0, 'The viewer drew nothing');

    const other = await chrome.open('about:blank');
    const hiddenLines = () => lines('viewer video: ').filter(line => line.includes(' reason=hidden '));
    let found: string[] = [];
    // A viewer hidden within a frame of its last interval report has nothing to add and sends none: hide it once more.
    for (let attempt = 0; attempt < 2 && !found.length; attempt++) {
      await viewer.call('Page.bringToFront');
      await delay(1500); // Some video after the last report, so that there is something to report.
      await other.call('Page.bringToFront');
      for (const start = performance.now(); !found.length && performance.now() - start < 6000; await delay(250)) found = hiddenLines();
    }
    assert(found[0], 'No report of the hidden viewer in the log');
    const hidden = VideoReportLines.viewer(found[0]);
    report.hidden = hidden;
    assert.equal(hidden.client, first.client);
    assert(hidden.datagrams! > 0 && hidden.ms! <= 15000 && hidden.gatewayMs! <= 15000);
    await viewer.call('Page.bringToFront');

    // The host writes its lines once a minute.
    const page = VideoReportLines.page((await until(() => lines('page video: '), found => found.length > 0, 80000,
      'the page counters in the log'))[0]!); // length > 0 was awaited
    report.page = page;
    assert(page.samples! > 0 && page.frames! > 0 && page.mediaMs! > 0 && page.playMs! > 0, 'The page counted no playback');
    const framesPerMediaSecond = page.frames! / page.mediaMs! * 1000;
    report.pageFramesPerMediaSecond = Math.round(framesPerMediaSecond * 10) / 10;
    assert(framesPerMediaSecond > 5 && framesPerMediaSecond < 45, 'A 30 frames-a-second stream was counted as ' + framesPerMediaSecond);
    assert(page.dropped! <= page.frames!);
    // Every line that was logged has the exact shape; a malformed one throws here.
    report.viewerLines = lines('viewer video: ').map(VideoReportLines.viewer).length;
    report.pageLines = lines('page video: ').map(VideoReportLines.page).length;
  }
  report.passed = true;
} finally {
  report.viewerPage = await viewer?.evaluate<ViewerState>(STATE).catch(error => String(error));
  report.cleanup = await Promise.allSettled([chrome?.close(), Promise.resolve().then(() => fixture.close())])
    .then(results => results.map(result => result.status));
  await mkdir(outputDir, { recursive: true });
  await writeFile(`${outputDir}/video-report.json`, JSON.stringify(report, null, 2) + '\n');
  console.log(JSON.stringify(report, null, 2));
}
