// A viewer tab hidden in a real headless Chrome, against a disposable local
// container: what it receives while hidden, whether it stays connected, and
// how soon its picture and input are current again once shown.
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { randomUUID } from 'node:crypto';
import { mkdir, writeFile } from 'node:fs/promises';
import { fileURLToPath } from 'node:url';
import { chromium } from 'playwright';
import { RawChrome, type RawPage } from './raw-chrome.ts';
import { HiddenViewerFixture, type Presence, type Rgb } from './hidden-viewer-fixture.ts';

// `docker inspect` fields read below; the assertions that follow are their only validation.
type Container = { Id: string; State: { Running: boolean }; Mounts: unknown[];
  Config: { Labels?: Record<string, string>; Env: string[] };
  HostConfig: { PortBindings?: Record<string, { HostIp: string; HostPort: string }[] | null> } };
type ViewerState = { visibility: string; status: string; transports: number; rx: number; picture: number; batches: number; sent: number };

const containerName = process.argv[2] ?? 'browserpane-pipeline-viewer';
const hiddenSeconds = Number(process.env.BPH_HIDDEN_SECONDS ?? '40');
assert(Number.isInteger(hiddenSeconds) && hiddenSeconds >= 20 && hiddenSeconds <= 900, 'BPH_HIDDEN_SECONDS: 20 to 900');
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
const pause = inspect.Config.Env.includes('BPANE_GATEWAY_PAUSE_HIDDEN_VIEWERS=1');
const since = new Date().toISOString();
const delay = (ms: number) => new Promise(resolve => setTimeout(resolve, ms));
const outputDir = fileURLToPath(new URL('../test-results', import.meta.url));
const before: Rgb = [40, 120, 200], changed: Rgb = [220, 90, 30];

// Counted in the container's log since this run started.
const NEEDLES = ['heartbeat timeout', 'browser read error', 'bounded egress lane full',
  'GPU tail: ACK timeout', 'GPU tail: no answer while parked'];
function logCounts(): Record<string, number> {
  const logs = execFileSync('docker', ['logs', '--since', since, containerId], { encoding: 'utf8', maxBuffer: 64 << 20, stdio: ['ignore', 'pipe', 'pipe'] });
  return Object.fromEntries(NEEDLES.map(needle => [needle, logs.split('\n').filter(line => line.includes(needle)).length]));
}

const STATE = `(() => { const s = window.browserpaneSession, stats = s?.getSessionStats?.(), by = stats?.transfer.rxByChannel;
  return { visibility: document.visibilityState, status: document.querySelector('#status')?.textContent ?? '',
    transports: window.__hiddenTransports, rx: stats?.transfer.rxBytes ?? 0,
    picture: (by?.tiles?.bytes ?? 0) + (by?.video?.bytes ?? 0), batches: s?.getTileCacheStats?.().batchesQueued ?? 0,
    sent: stats?.transfer.txFrames ?? 0 }; })()`;
// The viewer's own pixel at a point that only the fixture's background covers.
const PIXEL = `(() => { const s = window.browserpaneSession, canvas = document.querySelector('#screen canvas');
  if (!s || !canvas) return null; const x = Math.floor(canvas.width / 2), y = Math.floor(canvas.height * 0.75);
  if (s.getRenderDiagnostics().backend === 'webgl2') { const gl = canvas.getContext('webgl2'), p = new Uint8Array(4);
    gl.readPixels(x, canvas.height - 1 - y, 1, 1, gl.RGBA, gl.UNSIGNED_BYTE, p); return [p[0], p[1], p[2]]; }
  return Array.from(canvas.getContext('2d').getImageData(x, y, 1, 1).data.slice(0, 3)); })()`;
const near = (pixel: number[] | null, rgb: Rgb) => pixel !== null && rgb.every((value, i) => Math.abs(value - (pixel[i] ?? -99)) <= 6);

async function until<T>(read: () => Promise<T> | T, done: (value: T) => boolean, timeoutMs: number, what: string): Promise<{ value: T; ms: number }> {
  const start = performance.now();
  for (;;) {
    const value = await read();
    if (done(value)) return { value, ms: Math.round(performance.now() - start) };
    assert(performance.now() - start < timeoutMs, `Timed out waiting for ${what}: ${JSON.stringify(value)}`);
    await delay(50);
  }
}

const report: Record<string, unknown> = { container: containerName, pause, hiddenSeconds, passed: false };
const fixture = new HiddenViewerFixture(containerId, randomUUID());
let chrome: RawChrome | undefined;
try {
  // Timers of a hidden page run at most once a minute after this grace period.
  // No Chromium sandbox, as Playwright launches the other viewer checks: it loads only the local viewer.
  chrome = await RawChrome.launch(process.env.BPANE_TEST_BROWSER_PATH ?? chromium.executablePath(), [
    '--no-sandbox', '--enable-features=IntensiveWakeUpThrottling:grace_period_seconds/10',
    '--host-resolver-rules=MAP localhost 127.0.0.1', '--window-size=1280,800']);
  fixture.open(before);
  const viewer: RawPage = await chrome.open('about:blank');
  await viewer.call('Page.enable');
  await viewer.call('Page.addScriptToEvaluateOnNewDocument', { source: `window.__hiddenTransports = 0;
    const Native = window.WebTransport; window.WebTransport = class extends Native {
      constructor(...args) { super(...args); window.__hiddenTransports++; } };` });
  await viewer.call('Page.navigate', { url: `http://localhost:${tcp}/browser/` });
  const state = () => viewer.evaluate<ViewerState>(STATE);
  await until(state, s => s.status.startsWith('Connected') && s.batches > 0, 45000, 'the viewer to connect');
  report.shownBefore = await until(() => viewer.evaluate<number[] | null>(PIXEL), p => near(p, before), 15000, 'the first picture');
  report.presenceVisible = fixture.presence();

  const other = await chrome.open('about:blank');
  await other.call('Page.bringToFront');
  await until(state, s => s.visibility === 'hidden', 5000, 'the viewer to be hidden');
  await delay(2000); // What was on its way when the page was hidden.
  const atHide = await state();
  fixture.paint(changed);
  await delay(hiddenSeconds * 1000 / 2);
  const presenceHidden: Presence = fixture.presence();
  report.presenceHidden = presenceHidden;
  await delay(hiddenSeconds * 1000 / 2);
  const hidden = await state();
  report.hidden = { rxBytes: hidden.rx - atHide.rx, pictureBytes: hidden.picture - atHide.picture,
    batches: hidden.batches - atHide.batches, reconnects: hidden.transports - atHide.transports, status: hidden.status,
    // Frames the hidden viewer sent: its own pings, on a throttled timer, and answers to the gateway's.
    framesSent: hidden.sent - atHide.sent };
  report.logsWhileHidden = logCounts();

  await viewer.call('Page.bringToFront');
  const shown = await until(() => viewer.evaluate<number[] | null>(PIXEL), p => near(p, changed), 15000, 'the picture after showing');
  report.pictureCurrentAfterShowMs = shown.ms;
  const box = await viewer.evaluate<{ x: number; y: number }>(`(() => { const r = document.querySelector('#screen canvas').getBoundingClientRect();
    return { x: r.left + r.width / 2, y: r.top + r.height * 0.75 }; })()`);
  const clicked = performance.now();
  for (const type of ['mousePressed', 'mouseReleased']) {
    await viewer.call('Input.dispatchMouseEvent', { type, ...box, button: 'left', clickCount: 1 });
  }
  await until(() => fixture.clicks(), clicks => clicks >= 1, 5000, 'a click to reach the page');
  report.clickArrivedAfterMs = Math.round(performance.now() - clicked);
  report.presenceShown = fixture.presence();
  const after = await state();
  report.reconnectsTotal = after.transports - 1;
  report.logs = logCounts();

  // Hidden or not, the viewer stays on its one connection, and nothing times out.
  assert.equal(report.reconnectsTotal, 0, 'The viewer reconnected');
  for (const [needle, count] of Object.entries(report.logs as Record<string, number>)) assert.equal(count, 0, needle);
  assert.deepEqual(report.presenceVisible, { viewers: 1, present: 1 });
  assert.deepEqual(presenceHidden, { viewers: 1, present: 0 }, 'A silent hidden viewer is not present');
  assert.deepEqual(report.presenceShown, { viewers: 1, present: 1 });
  // The pause sends no picture to a hidden viewer, and the old behaviour keeps sending it.
  if (pause) assert.equal(hidden.picture - atHide.picture, 0, 'Picture bytes reached a hidden viewer');
  else assert(hidden.picture > atHide.picture, 'Without the pause the picture keeps flowing');
  assert(shown.ms < 5000, 'The picture was not current soon after showing');
  report.passed = true;
} finally {
  report.cleanup = await Promise.allSettled([chrome?.close(), Promise.resolve().then(() => fixture.close())])
    .then(results => results.map(result => result.status));
  await mkdir(outputDir, { recursive: true });
  await writeFile(`${outputDir}/hidden-viewer.json`, JSON.stringify(report, null, 2) + '\n');
  console.log(JSON.stringify(report, null, 2));
}
