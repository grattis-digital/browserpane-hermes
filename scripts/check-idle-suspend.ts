// Local qualification of BPANE_IDLE_SUSPEND_AFTER_S against one disposable container: the browser rests without a
// viewer or a tool call, health stays green, CPU drops, and both wake paths (an MCP tool call, a viewer) bring it
// back. Synthetic content only; loopback ports only; the container is created, pinned by ID and removed here.
//
//   node scripts/check-idle-suspend.ts [image] [container-name]
//
// Needs the image built from this checkout and the host Playwright Chromium (npx playwright install chromium).
import assert from 'node:assert/strict';
import { execFileSync, spawnSync } from 'node:child_process';
import { randomUUID } from 'node:crypto';
import { fileURLToPath } from 'node:url';
import { chromium } from 'playwright';

type Inspect = { Id: string; Image: string; RestartCount: number; Mounts: unknown[];
  State: { Running: boolean; Health?: { Status: string; Log: { Start: string; ExitCode: number; Output: string }[] } };
  Config: { Labels?: Record<string, string>; Env: string[] };
  HostConfig: { PortBindings?: Record<string, { HostIp: string; HostPort: string }[] | null> } };

const root = fileURLToPath(new URL('../', import.meta.url));
const image = process.argv[2] ?? 'browserpane-hermes:test';
const name = process.argv[3] ?? 'browserpane-idle-suspend-check';
assert.match(name, /^[a-z0-9][a-z0-9-]{0,62}$/, 'Container name');
const token = randomUUID();
const idleSeconds = 10;
const viewerPort = 38090;
const gatewayPort = 34433;
const origin = `http://localhost:${viewerPort}`;
const docker = (args: readonly string[], input?: string, timeout = 60_000): string =>
  execFileSync('docker', args, { input, encoding: 'utf8', timeout, maxBuffer: 16 * 1024 * 1024, stdio: 'pipe' }).trim();
const delay = (ms: number) => new Promise(resolve => setTimeout(resolve, ms));
const report: Record<string, unknown> = { image, idleSeconds };
let id: string | undefined;

/** Every command after creation names the pinned ID, and only after its labels are checked again. */
function owned(): Inspect {
  assert(id);
  const state: Inspect = JSON.parse(docker(['inspect', id]))[0];
  assert.equal(state.Id, id);
  assert.equal(state.Config.Labels?.['browserpane.test'], 'idle-suspend');
  assert.equal(state.Config.Labels?.['browserpane.test.run'], token, 'Never adopt another run’s container');
  assert(state.Config.Env.includes('BPANE_PIPELINE_TEST=1'));
  assert.deepEqual(state.Mounts, [], 'Only tmpfs storage');
  for (const bindings of Object.values(state.HostConfig.PortBindings ?? {})) {
    for (const binding of bindings ?? []) assert.equal(binding.HostIp, '127.0.0.1', 'Loopback ports only');
  }
  return state;
}
const exec = (args: readonly string[], input?: string, timeout = 60_000) => { owned(); return docker(['exec', ...(input === undefined ? [] : ['-i']), id!, ...args], input, timeout); };
/** A module script run by the container's Node from /app, so it resolves the image's own packages. */
const script = (source: string, timeout = 180_000) => JSON.parse(exec(['sh', '-c', 'cd /app && node --input-type=module -'], source, timeout));
const logs = () => { owned(); const result = spawnSync('docker', ['logs', id!], { encoding: 'utf8', maxBuffer: 64 * 1024 * 1024 }); return `${result.stdout}${result.stderr}`; };
const lines = (pattern: RegExp) => logs().split('\n').filter(line => pattern.test(line));
const resting = () => { try { exec(['test', '-f', '/tmp/bpane/browser-resting']); return true; } catch { return false; } };
const cpuUsec = () => Number(/usage_usec (\d+)/.exec(exec(['cat', '/sys/fs/cgroup/cpu.stat']))?.[1]);
/** The container's CPU use over `seconds`, in percent of one core, and its five busiest processes. */
async function cpuPercent(seconds: number): Promise<{ total: number; top: string[] }> {
  // comm and the start of the command line of every process, then its user and system ticks (fields 14 and 15).
  const sample = () => new Map(exec(['sh', '-c', 'for p in /proc/[0-9]*; do s=$(cat $p/stat 2>/dev/null) || continue; ' +
    'c=$(tr "\\0" " " < $p/cmdline 2>/dev/null | cut -c1-48); echo "${p#/proc/}|$c|${s##*) }"; done']).split('\n').map(line => {
    const [pid = '', command = '', rest = ''] = line.split('|');
    const fields = rest.split(' ');
    return [pid, { command: command.trim(), ticks: Number(fields[11]) + Number(fields[12]) }] as const;
  }));
  const before = sample();
  const [usage, started] = [cpuUsec(), performance.now()];
  await delay(seconds * 1000);
  // The container's total first: the second process sample runs inside the container and must not count.
  const [used, elapsed] = [cpuUsec() - usage, performance.now() - started];
  const after = sample();
  const busy = new Map<string, number>();
  for (const [pid, { command, ticks }] of after) {
    const label = command.replace(/^(\S*\/)?(chromium)\s.*?(--type=\S+).*$/, '$2 $3').replace(/^(\S*\/)?(chromium)\s(?!.*--type=).*$/, '$2 browser');
    busy.set(label, (busy.get(label) ?? 0) + ticks - (before.get(pid)?.ticks ?? ticks));
  }
  const top = [...busy].filter(([, ticks]) => ticks > 0).sort((a, b) => b[1] - a[1]).slice(0, 5)
    .map(([label, ticks]) => `${label.slice(0, 48)}: ${(ticks * 1000 / elapsed).toFixed(1)} %`); // 100 ticks per second
  return { total: Number((used / 10 / elapsed).toFixed(1)), top };
}
async function until(what: string, predicate: () => boolean, seconds: number): Promise<number> {
  const started = performance.now();
  while (!predicate()) {
    assert(performance.now() - started < seconds * 1000, `${what} within ${seconds} s`);
    assert.equal(owned().State.Running, true, 'Container exited');
    await delay(250);
  }
  return Math.round(performance.now() - started);
}
/** Waits for the next rest and checks what a rest must leave intact: health, the frozen browser, the MCP listener. */
async function rest(label: string): Promise<Record<string, unknown>> {
  const before = lines(/BPANE_BROWSER_SUSPENDED/).length;
  const waitedMs = await until(`${label}: rest`, () => lines(/BPANE_BROWSER_SUSPENDED/).length > before, idleSeconds + 30);
  const states = exec(['sh', '-c', 'for p in $(cat /tmp/bpane/browser-resting); do cut -d" " -f3 /proc/$p/stat 2>/dev/null; done']);
  assert(states.split('\n').every(state => state === 'T'), `${label}: every recorded process is stopped`);
  exec(['/app/runtime/healthcheck.sh'], undefined, 10_000); // throws unless it exits 0
  const health = exec(['curl', '-fsS', '--max-time', '3', 'http://127.0.0.1:8090/healthz']);
  assert.match(health, / browser=resting$/);
  return { waitedMs, processes: states.split('\n').length, healthz: health };
}
const mcp = (calls: number, bootstraps = 0) => script(`
  import { request } from 'node:http';
  import { existsSync } from 'node:fs';
  import { Client } from '@modelcontextprotocol/sdk/client/index.js';
  import { StreamableHTTPClientTransport } from '@modelcontextprotocol/sdk/client/streamableHttp.js';
  const marker = '/tmp/bpane/browser-resting';
  const client = new Client({ name: 'idle-suspend-check', version: '1' });
  await client.connect(new StreamableHTTPClientTransport(new URL('http://127.0.0.1:8931/mcp')));
  const tools = (await client.listTools()).tools.length;
  await client.ping();
  const restingAfterListAndPing = existsSync(marker);
  const timed = async work => { const started = performance.now(); const value = await work(); return { ms: Math.round(performance.now() - started), value }; };
  const bootstrap = () => new Promise((resolve, reject) => {
    const req = request({ host: '127.0.0.1', port: 8090, path: '/browser/bootstrap', method: 'POST',
      headers: { Origin: ${JSON.stringify(origin)}, 'Sec-Fetch-Site': 'same-origin', 'Content-Length': 0 } }, res => {
      res.resume(); res.on('end', () => resolve(res.statusCode));
    });
    req.on('error', reject); req.end();
  });
  // One MCP session per call: a session admits two requests at a time, and several agents may call at once.
  const callers = await Promise.all(Array.from({ length: ${calls} }, async () => {
    const caller = new Client({ name: 'idle-suspend-check', version: '1' });
    await caller.connect(new StreamableHTTPClientTransport(new URL('http://127.0.0.1:8931/mcp')));
    return caller;
  }));
  const results = await Promise.all([
    ...callers.map(caller => timed(async () => {
      const result = await caller.callTool({ name: 'pane_tabs', arguments: {} }, undefined, { timeout: 120000 });
      return result.isError ? 'error' : 'ok';
    })),
    ...Array.from({ length: ${bootstraps} }, () => timed(bootstrap)),
  ]);
  for (const caller of [client, ...callers]) await caller.close();
  console.log(JSON.stringify({ tools, restingAfterListAndPing, results }));`);

/** The real viewer page in the host's Playwright Chromium. `ticket` replays an earlier bootstrap reply instead of asking. */
async function viewer(stayMs: number, ticket?: string): Promise<{ connectedMs: number; wokeBeforeConnected: boolean;
  wokeAfterMs: number; ticket: string; restedWhileConnected: boolean }> {
  const browser = await chromium.launch({ headless: true, args: [`--host-resolver-rules=MAP localhost 127.0.0.1`] });
  try {
    const page = await browser.newPage({ viewport: { width: 1280, height: 800 } });
    let saved = ticket ?? '';
    await page.route('**/browser/bootstrap', async route => {
      if (ticket !== undefined) { await route.fulfill({ status: 200, contentType: 'application/json', body: ticket }); return; }
      const response = await route.fetch();
      saved = await response.text();
      await route.fulfill({ response, body: saved });
    });
    const resumed = lines(/BPANE_BROWSER_RESUMED/).length;
    const started = performance.now();
    await page.goto(`${origin}/browser/`);
    await page.waitForFunction(() => document.querySelector('#status')?.textContent?.startsWith('Connected'), null, { timeout: 60_000 });
    const connectedMs = Math.round(performance.now() - started);
    // A bootstrap wakes the browser before the viewer connects; a reused ticket waits for the next presence poll.
    const woken = () => lines(/BPANE_BROWSER_RESUMED/).length > resumed;
    const wokeBeforeConnected = woken();
    const wokeAfterMs = await until('viewer wake', woken, 10);
    const before = lines(/BPANE_BROWSER_SUSPENDED/).length;
    await delay(stayMs);
    return { connectedMs, wokeBeforeConnected, wokeAfterMs, ticket: saved,
      restedWhileConnected: lines(/BPANE_BROWSER_SUSPENDED/).length > before };
  } finally { await browser.close(); }
}

try {
  assert(!docker(['container', 'ls', '--all', '--format', '{{.Names}}']).split('\n').includes(name), `${name} exists; inspect it yourself`);
  id = docker(['run', '-d', '--name', name, '--label', 'browserpane.test=idle-suspend', '--label', `browserpane.test.run=${token}`,
    '--network', 'bridge', '--publish', `127.0.0.1:${viewerPort}:8090`, '--publish', `127.0.0.1:${gatewayPort}:4433/udp`,
    '--restart=no', '--cap-drop', 'ALL', '--security-opt', 'no-new-privileges:true',
    '--security-opt', `seccomp=${root}runtime/chromium-seccomp.json`,
    '--memory', '2300m', '--pids-limit', '512', '--shm-size', '512m',
    '--tmpfs', '/tmp:size=256m,mode=1777,nosuid,nodev',
    '--tmpfs', '/data:size=256m,uid=10000,gid=10000,mode=0700', '--tmpfs', '/shared:size=128m,uid=10000,gid=10000,mode=0700',
    '--env-file', `${root}runtime/host-runtime.env`,
    '-e', `VIEWER_ORIGIN=${origin}`, '-e', `GATEWAY_URL=https://localhost:${gatewayPort}`,
    '-e', 'BPANE_URL=about:blank', '-e', 'BPANE_DEVICE_SCALE=1', '-e', 'BPANE_PIPELINE_TEST=1',
    '-e', 'BPANE_CHROMIUM_SANDBOX_MODE=strict', '-e', 'BPANE_CHROMIUM_EXTRA_FLAGS=--disable-setuid-sandbox',
    '-e', 'BPANE_CHROMIUM_DEBUG_ADDRESS=127.0.0.1', '-e', 'RUST_LOG=warn',
    '-e', `BPANE_IDLE_SUSPEND_AFTER_S=${idleSeconds}`, image]);
  report.container = { name, id: owned().Id, image: owned().Image };
  const created = Date.now();
  report.readyMs = await until('healthy start', () => { try { exec(['/app/runtime/healthcheck.sh'], undefined, 10_000); return true; } catch { return false; } }, 120);
  const healthyAt = created + Number(report.readyMs);
  assert.equal(lines(/^Idle suspend ready/).length, 1);

  // A busy synthetic page (canvas animation and timers), as an ad-heavy tab left open with nobody watching.
  script(`
    const html = '<!doctype html><title>busy</title><canvas id=c width=1200 height=700></canvas><script>' +
      'const g=document.getElementById("c").getContext("2d");let f=0;function d(){f++;for(let i=0;i<200;i++){' +
      'g.fillStyle="hsl("+((f*7+i*13)%360)+",70%,50%)";g.fillRect((i*37+f*5)%1200,(i*53+f*3)%700,40,40);}requestAnimationFrame(d);}' +
      'requestAnimationFrame(d);setInterval(()=>{let s=0;for(let i=0;i<2e6;i++)s+=Math.sqrt(i);document.title=String(s);},50);<' + '/script>';
    const page = (await (await fetch('http://127.0.0.1:9222/json/list')).json()).find(target => target.type === 'page');
    const socket = new WebSocket(page.webSocketDebuggerUrl);
    await new Promise(resolve => socket.addEventListener('open', resolve));
    socket.send(JSON.stringify({ id: 1, method: 'Page.navigate', params: { url: 'data:text/html,' + encodeURIComponent(html) } }));
    await new Promise(resolve => socket.addEventListener('message', event => { if (JSON.parse(event.data).id === 1) resolve(); }));
    socket.close();
    console.log('{}');`);
  assert(!resting(), 'The page load is not a wake, but the idle time has not passed yet');
  report.cpuAwakePercent = await cpuPercent(5);

  report.firstRest = await rest('first rest');
  report.cpuRestingPercent = await cpuPercent(10);
  const quiet = mcp(0);
  assert.equal(quiet.restingAfterListAndPing, true, 'initialize, tools/list and ping do not wake');
  assert(quiet.tools > 0);
  assert(resting());

  const resumes = () => lines(/BPANE_BROWSER_RESUMED/);
  const toolWake = mcp(1);
  assert.deepEqual(toolWake.results.map((result: { value: string }) => result.value), ['ok']);
  assert.match(resumes().at(-1) ?? '', /^BPANE_BROWSER_RESUMED reason=tool resumeMs=\d+ restedSeconds=\d+$/);
  report.toolWake = { callMs: toolWake.results[0].ms, line: resumes().at(-1) };

  report.secondRest = await rest('second rest');
  const before = resumes().length;
  const together = mcp(3, 1);
  assert.deepEqual(together.results.map((result: { value: unknown }) => result.value), ['ok', 'ok', 'ok', 200]);
  assert.equal(resumes().length, before + 1, 'Three tool calls and a bootstrap at once share one resume');
  report.togetherWake = { ms: together.results.map((result: { ms: number }) => result.ms), line: resumes().at(-1) };

  report.thirdRest = await rest('third rest');
  // A viewer stays longer than the idle time: the browser must not rest under it.
  const first = await viewer((idleSeconds + 8) * 1000);
  assert.match(resumes().at(-1) ?? '', /reason=viewer /);
  assert.equal(first.restedWhileConnected, false, 'A present viewer keeps the browser awake');
  report.viewerWake = { connectedMs: first.connectedMs, line: resumes().at(-1) };
  assert(first.wokeBeforeConnected, 'The bootstrap woke the browser before the viewer connected');

  report.fourthRest = await rest('fourth rest');
  // The same ticket again, without a bootstrap: only the gateway's presence count can wake the browser.
  const direct = await viewer(1000, first.ticket);
  assert.match(resumes().at(-1) ?? '', /reason=viewer-connected /);
  report.directReconnectWake = { connectedMs: direct.connectedMs, wokeAfterConnectedMs: direct.wokeAfterMs, line: resumes().at(-1) };

  report.lastRest = await rest('last rest');
  // A settled rest: what remains is the supervising processes, this controller's presence polls among them.
  report.cpuRestingSettledPercent = await cpuPercent(30);
  const crash = lines(/Chromium exited|GPU process exited unexpectedly|lost its Chromium CDP connection|Aw, Snap|FATAL/);
  assert.deepEqual(crash, [], 'No browser or engine loss across the rests');
  const state = owned();
  assert.equal(state.RestartCount, 0);
  assert.equal(state.State.Health?.Status, 'healthy');
  // Docker keeps the last five checks. One that ran before the start was healthy (start-up) may have failed.
  const checks = state.State.Health.Log.filter(entry => Date.parse(entry.Start) >= healthyAt);
  report.dockerHealth = { status: state.State.Health.Status, checks: checks.map(entry => `${entry.Start} exit=${entry.ExitCode} ${entry.Output.trim().slice(0, 120)}`) };
  assert(checks.length > 0 && checks.every(entry => entry.ExitCode === 0), 'Every Docker health check after the start passed');
  report.hostWarnings = lines(/video hint probe delayed/).length;
  // A stop while the browser rests: start.sh continues it, and Chromium closes its profile as usual.
  const stopped = performance.now();
  docker(['stop', '--time', '45', id], undefined, 90_000);
  report.stopWhileRestingMs = Math.round(performance.now() - stopped);
  assert.deepEqual(lines(/Browser shutdown fallback/), [], 'Chromium closed itself through DevTools');
  assert(Number(report.stopWhileRestingMs) < 10_000, 'The stop waited for nothing it should not');
  report.passed = true;
} catch (error) {
  report.passed = false;
  report.error = error instanceof Error ? error.message : String(error);
  if (id) console.error(logs().split('\n').slice(-80).join('\n'));
  process.exitCode = 1;
} finally {
  if (id) {
    owned();
    docker(['rm', '--force', id]);
  }
  console.log(JSON.stringify(report, null, 1));
}
