// Passed by scripts/check-background-tabs.ts on stdin, inside one of its disposable containers; never elsewhere.
// Opens three synthetic background tabs, measures what they run, and in compact mode works in one of them over MCP.
import assert from 'node:assert/strict';
import { readFileSync, readdirSync } from 'node:fs';
import { setTimeout as delay } from 'node:timers/promises';
import { Client } from '@modelcontextprotocol/sdk/client/index.js';
import { StreamableHTTPClientTransport } from '@modelcontextprotocol/sdk/client/streamableHttp.js';
import type { Transport } from '@modelcontextprotocol/sdk/shared/transport.js';

// scripts/runtime-test/cdp.ts is prepended by the launcher and shares this module scope.
declare const RuntimeCdp: typeof import('./cdp.ts').RuntimeCdp;
type Page = InstanceType<typeof RuntimeCdp>;
// Page globals installed by the fixture below; read only inside serialized callbacks.
declare const window: Window & { __bpaneTabs?: { raf: number; timer: number; clicks: number } };
type Counters = { raf: number; timer: number; t: number; visibility: string; focus: boolean };
type Rates = { rafHz: number; timerHz: number; visibility: string; focus: boolean };
type ToolText = { type: string; text: string };
type ToolOutcome = { tool: string; ms: number; ok: boolean; code?: string };

assert.equal(process.env.BPANE_PIPELINE_TEST, '1', 'Use only scripts/check-background-tabs.ts');
assert.match(process.env.BPANE_RUNTIME_TEST_ID ?? '', /^[a-f0-9-]{36}$/);
const [phase = '', holdSeconds = '65', idleSeconds = '60', settleSeconds = '60'] = process.argv.slice(2);
assert(['detached', 'run', 'throttle'].includes(phase), 'Unknown phase');
const seconds = 10;

/** Installed into each synthetic tab: an animation-frame loop with a little work, a 20 Hz timer and one button. */
const install = (index: number): string => {
  document.title = `bpane-background-${index}`;
  document.body.innerHTML = '<h1>Synthetic background tab</h1><button id="count">Count</button>' +
    '<div style="width:64px;height:64px;background:linear-gradient(90deg,red,blue);animation:spin 1s linear infinite"></div>' +
    '<style>@keyframes spin{to{transform:rotate(360deg)}}</style>';
  const state = window.__bpaneTabs = { raf: 0, timer: 0, clicks: 0 };
  const frame = (): void => { state.raf++; let sum = 0; for (let i = 0; i < 20000; i++) sum += Math.sqrt(i); if (sum < 0) state.raf = 0; requestAnimationFrame(frame); };
  requestAnimationFrame(frame);
  setInterval(() => { state.timer++; }, 50);
  document.getElementById('count')!.onclick = () => { state.clicks++; }; // the element was written just above
  return document.title;
};
const read = (): Counters => ({ raf: window.__bpaneTabs!.raf, timer: window.__bpaneTabs!.timer, t: performance.now(),
  visibility: document.visibilityState, focus: document.hasFocus() });

const chromium = '/usr/lib/chromium/chromium';
/** A process's arguments. Chromium rewrites its own command line into one space-separated string. */
function commandOf(pid: string): string[] {
  const command = readFileSync(`/proc/${pid}/cmdline`, 'utf8').split('\0').filter(Boolean);
  return command[0]?.startsWith(`${chromium} `) ? command.flatMap(arg => arg.split(' ')) : command;
}
/** User plus system CPU time of a process or thread, in clock ticks (100 per second on Linux). */
function ticksOf(path: string): { comm: string; ticks: number } {
  const stat = readFileSync(`${path}/stat`, 'utf8'), fields = stat.slice(stat.lastIndexOf(')') + 2).split(' ');
  return { comm: stat.slice(stat.indexOf('(') + 1, stat.lastIndexOf(')')), ticks: Number(fields[11]) + Number(fields[12]) };
}

/** CPU time of every Chromium process in this container, in clock ticks. */
function chromiumTicks(): number {
  let total = 0;
  for (const entry of readdirSync('/proc')) {
    if (!/^\d+$/.test(entry)) continue;
    try { if (commandOf(entry)[0] === chromium) total += ticksOf(`/proc/${entry}`).ticks; } catch { /* the process ended */ }
  }
  return total;
}

/** One name per long-lived process: Chromium by its --type (and utility sub-type), Node by its script. */
function processName(command: readonly string[], comm: string): string {
  const flag = (name: string) => command.find(arg => arg.startsWith(`--${name}=`))?.slice(name.length + 3);
  if (command[0] === chromium) {
    const type = flag('type') ?? 'browser', sub = flag('utility-sub-type');
    return `chromium ${type}${sub ? ` ${sub.split('.').at(-2) ?? sub}` : ''}`;
  }
  if (comm === 'node') return `node ${command.find(arg => /\.(js|cjs|mjs|ts)$/.test(arg))?.split('/').slice(-2).join('/') ?? ''}`.trim();
  return comm;
}

/** CPU ticks per process and per thread, and of the whole container cgroup (which also counts processes that
 *  started or ended in between, and this script). */
function cpuTicks(): { processes: Map<string, number>; threads: Map<string, number>; cgroupUs: number } {
  const processes = new Map<string, number>(), threads = new Map<string, number>();
  for (const entry of readdirSync('/proc')) {
    if (!/^\d+$/.test(entry) || entry === String(process.pid)) continue; // not this measuring script
    try {
      const own = ticksOf(`/proc/${entry}`), name = processName(commandOf(entry), own.comm);
      processes.set(`${entry}\t${name}`, own.ticks);
      for (const task of readdirSync(`/proc/${entry}/task`)) {
        const thread = ticksOf(`/proc/${entry}/task/${task}`);
        threads.set(`${entry}/${task}\t${name}\t${thread.comm}`, thread.ticks);
      }
    } catch { /* the process ended */ }
  }
  const usage = /usage_usec (\d+)/.exec(readFileSync('/sys/fs/cgroup/cpu.stat', 'utf8'))?.[1];
  return { processes, threads, cgroupUs: Number(usage) };
}

type IdleCpu = { seconds: number; containerCpuSPerMin: number; otherCpuSPerMin: number;
  processes: Record<string, number>; threads: Record<string, Record<string, number>> };
/** CPU seconds per minute by process name, for processes alive at both ends of an idle window, with the threads of
 *  those that used at least 0.05 s a minute. `other` is the container's remainder: processes that started or ended
 *  inside the window (the health check, sleeps) and this script. */
async function idleCpu(windowSeconds: number): Promise<IdleCpu> {
  const start = cpuTicks();
  await delay(windowSeconds * 1000);
  const end = cpuTicks(), perMinute = 60 / windowSeconds;
  const round = (ticks: number) => Math.round(ticks / 100 * perMinute * 100) / 100;
  const sum = (now: Map<string, number>, then: Map<string, number>, key: (parts: string[]) => string) => {
    const totals = new Map<string, number>();
    for (const [id, ticks] of now) {
      const before = then.get(id);
      if (before === undefined) continue;
      const name = key(id.split('\t').slice(1));
      totals.set(name, (totals.get(name) ?? 0) + ticks - before);
    }
    return totals;
  };
  const processes = sum(end.processes, start.processes, ([name]) => name!);
  const threads = sum(end.threads, start.threads, parts => parts.join('\t'));
  const counted = [...processes.values()].reduce((total, ticks) => total + ticks, 0);
  const busy = [...processes].filter(([, ticks]) => round(ticks) >= 0.05).sort((a, b) => b[1] - a[1]);
  const container = (end.cgroupUs - start.cgroupUs) / 1e4; // microseconds to ticks
  return { seconds: windowSeconds, containerCpuSPerMin: round(container), otherCpuSPerMin: round(container - counted),
    processes: Object.fromEntries([...processes].filter(([, ticks]) => ticks > 0).sort((a, b) => b[1] - a[1])
      .map(([name, ticks]) => [name, round(ticks)])),
    threads: Object.fromEntries(busy.map(([name]) => [name, Object.fromEntries([...threads]
      .filter(([key, ticks]) => key.startsWith(`${name}\t`) && ticks > 0).sort((a, b) => b[1] - a[1])
      .map(([key, ticks]) => [key.slice(name.length + 1), round(ticks)]))])) };
}

async function sample(pages: readonly Page[]): Promise<{ tabs: Rates[]; chromiumMsPerS: number }> {
  const ticks = chromiumTicks(), before = await Promise.all(pages.map(page => page.evaluate(read)));
  await delay(seconds * 1000);
  const after = await Promise.all(pages.map(page => page.evaluate(read))), spent = chromiumTicks() - ticks;
  return { chromiumMsPerS: Math.round(spent * 10 / seconds), tabs: after.map((end, index) => {
    const start = before[index]!, elapsed = (end.t - start.t) / 1000; // one reading per page, in order
    return { rafHz: Math.round((end.raf - start.raf) / elapsed), timerHz: Math.round((end.timer - start.timer) / elapsed),
      visibility: end.visibility, focus: end.focus };
  }) };
}

const browser = await RuntimeCdp.browser();
const pages: Page[] = [];
let foreground: Page | undefined;
const client = new Client({ name: 'background-tab-check', version: '1' });
const transport = new StreamableHTTPClientTransport(new URL('http://127.0.0.1:8931/mcp'));
try {
  const initial = (await RuntimeCdp.pages()).find(page => page.url.startsWith('http://fixture:9130/'));
  assert(initial, 'The startup tab must be open');
  foreground = await RuntimeCdp.connect(initial.webSocketDebuggerUrl);
  // Nothing else is connected yet: no viewer, no MCP client, only the startup tab. The first minute after start
  // still holds start-up work (extension install, the engine's attach), so the window begins after it.
  await delay(Number(settleSeconds) * 1000);
  const idle = Number(idleSeconds) > 0 ? await idleCpu(Number(idleSeconds)) : undefined;
  for (let index = 0; index < 3; index++) {
    const { targetId } = await browser.send('Target.createTarget', { url: 'about:blank', background: true });
    const target = (await RuntimeCdp.pages()).find(page => page.id === targetId);
    assert(target, 'A created background tab is listed');
    const page = await RuntimeCdp.connect(target.webSocketDebuggerUrl);
    assert.equal(await page.evaluate(install, index), `bpane-background-${index}`);
    pages.push(page);
  }
  await delay(8000); // past Chromium's grace period for a tab that has just been hidden
  const report: Record<string, unknown> = { phase, idleCpu: idle, idle: await sample(pages) };
  if (phase !== 'detached') {
    // The SDK class declares `get sessionId(): string | undefined`, which exactOptionalPropertyTypes rejects against
    // Transport's `sessionId?: string`; it is the SDK's own Transport implementation.
    await client.connect(transport as Transport);
    const outcomes: ToolOutcome[] = [];
    const call = async (tool: string, args: Record<string, unknown>): Promise<Record<string, unknown>> => {
      const started = performance.now(), result = await client.callTool({ name: tool, arguments: args });
      // The SDK leaves tool content untyped; compact tools answer with one JSON text part first.
      const text = (result.content as ToolText[]).find(part => part.type === 'text')?.text ?? '{}';
      const reply: Record<string, unknown> = JSON.parse(text), error = reply.error as { code?: string } | undefined;
      outcomes.push({ tool, ms: Math.round(performance.now() - started), ok: !result.isError, ...(error?.code ? { code: error.code } : {}) });
      return reply;
    };
    const listed = await call('pane_tabs', {}) as { lease: string; tabs: { tab: string; title: string }[] };
    const tab = listed.tabs.find(entry => entry.title === 'bpane-background-0')?.tab;
    assert(tab, 'The first background tab is listed');
    const view = await call('pane_view', { tab }) as { view: string; text: string };
    const ref = view.text.split('\n').find(line => line.includes('"Count"'))?.match(/\[ref=([a-z0-9]+)\]/)?.[1];
    assert(ref, 'The observation returns the button');
    const acted = await call('pane_act', { lease: listed.lease, request: 1, tab, view: view.view,
      steps: [{ op: 'click', ref }], observe: 'full' }) as { observation?: { view: string } };
    await call('pane_read', { tab, view: acted.observation?.view, ref, mode: 'text' });
    assert.equal(await pages[0]!.evaluate(() => window.__bpaneTabs!.clicks), 1, 'The click reached the background tab');
    report.tools = outcomes;
    report.afterTools = await sample(pages);
    if (phase === 'throttle') {
      await delay(Number(holdSeconds) * 1000);
      report.afterHold = await sample(pages);
    }
  }
  report.foreground = await foreground.evaluate(() => document.visibilityState);
  // Reported, not asserted: the host's page hints use it (see docs/BROWSER_TUNING.md#background-tabs).
  report.foregroundFocus = await foreground.evaluate(() => document.hasFocus());
  console.log(JSON.stringify(report));
} finally {
  if (transport.sessionId) await transport.terminateSession().catch(() => {});
  await client.close().catch(() => {});
  for (const page of pages) page.close();
  foreground?.close(); browser.close();
}
