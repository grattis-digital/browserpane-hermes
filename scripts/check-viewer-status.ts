// A real viewer in headless Chrome against a disposable local container: its status line must say that it is ready
// once the picture is there and the host answers its pings, must say how far behind the picture is while the host does
// not answer, and must return to ready when it answers again. The host is held with SIGSTOP inside the test container.
// A second page whose first bootstrap answer is replaced by "another viewer is connected" must say so, hold no session,
// and connect by itself with the next, real answer.
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { mkdir, writeFile } from 'node:fs/promises';
import { fileURLToPath } from 'node:url';
import { chromium } from 'playwright';
import { RawChrome, type RawPage } from './raw-chrome.ts';

// `docker inspect` fields read below; the assertions that follow are their only validation.
type Container = { Id: string; State: { Running: boolean }; Mounts: unknown[];
  Config: { Labels?: Record<string, string>; Env: string[] };
  HostConfig: { PortBindings?: Record<string, { HostIp: string; HostPort: string }[] | null> } };
type Link = { roundTripMs: number | null; overdueMs: number; answered: number };
type ViewerState = { status: string; busy: boolean; batches: number; link: Link | null };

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
const READY = 'Connected · shared with Hermes';
const TAKEN = 'In use by another viewer · waiting…';
// The page's first bootstrap gets the answer of a server whose one viewer place is taken; later ones reach the server.
const TAKEN_ONCE = `(() => { const real = window.fetch.bind(window); let faked = 0; window.__bootstraps = 0;
  window.fetch = (input, init) => {
    if (!String(input instanceof Request ? input.url : input).endsWith('/bootstrap')) return real(input, init);
    window.__bootstraps += 1;
    return faked++ ? real(input, init)
      : Promise.resolve(new Response(JSON.stringify({ otherViewers: 1 }), { headers: { 'Content-Type': 'application/json' } }));
  }; })()`;
const WAITING = `(() => { const e = document.querySelector('#status');
  return { status: e?.textContent ?? '', busy: e?.classList.contains('busy') ?? false, hint: e?.title ?? '',
    session: window.browserpaneSession !== undefined, bootstraps: window.__bootstraps ?? 0,
    canvases: document.querySelectorAll('#screen canvas').length,
    connect: document.querySelector('#connect')?.disabled === false }; })()`;
type Waiting = { status: string; busy: boolean; hint: string; session: boolean; bootstraps: number; canvases: number; connect: boolean };
const HELD_MS = 4000;
const delay = (ms: number) => new Promise(resolve => setTimeout(resolve, ms));
const outputDir = fileURLToPath(new URL('../test-results', import.meta.url));
const STATE = `(() => { const s = window.browserpaneSession, e = document.querySelector('#status');
  return { status: e?.textContent ?? '', busy: e?.classList.contains('busy') ?? false,
    batches: s?.getTileCacheStats?.().batchesQueued ?? 0, link: s?.getLinkStats?.() ?? null }; })()`;

/** Stops or continues the display host, the process that answers a viewer's pings, inside the test container. */
function host(signal: 'STOP' | 'CONT'): void {
  execFileSync('docker', ['exec', containerId, 'pkill', `-${signal}`, '-x', 'bpane-host'], { timeout: 10000 });
}

async function until<T>(read: () => Promise<T>, done: (value: T) => boolean, timeoutMs: number, what: string): Promise<T> {
  for (const start = performance.now(); ;) {
    const value = await read();
    if (done(value)) return value;
    assert(performance.now() - start < timeoutMs, `Timed out waiting for ${what}: ${JSON.stringify(value)}`);
    await delay(100);
  }
}

const report: Record<string, unknown> = { container: containerName, passed: false };
let chrome: RawChrome | undefined, held = false;
try {
  // No Chromium sandbox, as Playwright launches the other viewer checks: it loads only the local viewer.
  chrome = await RawChrome.launchPatiently(process.env.BPANE_TEST_BROWSER_PATH ?? chromium.executablePath(), [
    '--no-sandbox', '--host-resolver-rules=MAP localhost 127.0.0.1', '--window-size=1280,800']);
  const viewer: RawPage = await chrome.open('about:blank');
  await viewer.call('Page.enable');
  // Every text the status line shows, in order, from the page's first script on.
  await viewer.call('Page.addScriptToEvaluateOnNewDocument', { source: `window.__statusTexts = [];
    new MutationObserver(() => { const text = document.querySelector('#status')?.textContent ?? '';
      if (text && window.__statusTexts.at(-1) !== text && window.__statusTexts.length < 200) window.__statusTexts.push(text); })
      .observe(document, { subtree: true, childList: true, characterData: true });` });
  await viewer.call('Page.navigate', { url: `http://localhost:${tcp}/browser/` });
  const state = () => viewer.evaluate<ViewerState>(STATE);

  const ready = await until(state, s => s.status === READY && (s.link?.answered ?? 0) >= 2, 60000, 'a ready viewer with answered pings');
  report.ready = ready;
  assert(ready.batches > 0 && !ready.busy, 'Ready without a picture, or marked busy');
  // The first answers after a connect come behind the first picture; only "not overdue" is a property of ready.
  assert(ready.link && ready.link.roundTripMs !== null && ready.link.overdueMs < 1500, 'Ready with an overdue answer');

  host('STOP'); held = true;
  const heldAt = performance.now();
  const behind = await until(state, s => / picture [0-9.]+ s behind…$/.test(s.status), HELD_MS, 'the status to say that the picture is behind');
  report.behind = { ...behind, afterMs: Math.round(performance.now() - heldAt) };
  assert(behind.status.startsWith('Connected') && behind.busy, 'The lagging status keeps its first word and is marked');
  assert(behind.link && behind.link.overdueMs >= 1500 && behind.link.answered >= ready.link.answered);
  await delay(Math.max(0, HELD_MS - (performance.now() - heldAt)));
  const longest = await state();
  host('CONT'); held = false;
  assert(longest.link && longest.link.overdueMs >= HELD_MS - 1500, 'The wait did not grow while the host was held');

  const again = await until(state, s => s.status === READY, 10000, 'the status to be ready again');
  report.again = again;
  assert(!again.busy && again.link && again.link.overdueMs < 1500 && again.link.answered > behind.link.answered);
  const texts = await viewer.evaluate<string[]>('window.__statusTexts');
  report.texts = texts;
  assert(texts.includes('Connecting…') && texts.includes(READY), 'The status line skipped a state');
  assert(texts.slice(texts.indexOf(READY)).every(text => text.startsWith('Connected')), 'A connected viewer said otherwise');

  const second: RawPage = await chrome.open('about:blank');
  await second.call('Page.enable');
  await second.call('Page.addScriptToEvaluateOnNewDocument', { source: TAKEN_ONCE });
  await second.call('Page.navigate', { url: `http://localhost:${tcp}/browser/` });
  const waiting = () => second.evaluate<Waiting>(WAITING);
  const told = await until(waiting, s => s.status === TAKEN, 15000, 'the second viewer to say that the browser is in use');
  const toldAt = performance.now();
  report.taken = told;
  assert(told.busy && /one viewer at a time/.test(told.hint), 'The waiting line is marked and explains itself');
  assert(!told.session && told.bootstraps === 1 && told.connect, 'A waiting viewer holds no session and can be asked to try now');
  // It asks again by itself; this container admits several viewers, so the real answer connects it.
  const joined = await until(waiting, s => s.status === READY, 30000, 'the waiting viewer to connect by itself');
  report.joined = { ...joined, afterMs: Math.round(performance.now() - toldAt) };
  assert(joined.session && joined.bootstraps === 2 && !joined.busy && joined.hint !== told.hint, 'One more bootstrap, a session, no stale hint');
  assert(performance.now() - toldAt >= 3000, 'The waiting viewer asked again at once instead of waiting');
  report.passed = true;
} finally {
  if (held) host('CONT');
  report.cleanup = await Promise.allSettled([chrome?.close()]).then(results => results.map(result => result.status));
  await mkdir(outputDir, { recursive: true });
  await writeFile(`${outputDir}/viewer-status.json`, JSON.stringify(report, null, 2) + '\n');
  console.log(JSON.stringify(report, null, 2));
}
