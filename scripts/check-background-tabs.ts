// What background tabs run while the compact engine is attached, measured in disposable containers of the given
// image: without the engine (legacy mode, which attaches only on a tool call), with BPANE_BACKGROUND_TABS=run and
// with =throttle. Creates every resource itself; never accepts an existing container or profile.
// Usage: node scripts/check-background-tabs.ts [image] [resource-name-prefix]
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { fileURLToPath } from 'node:url';
import { DisposableRun } from './runtime-test/disposable-run.ts';
import { FocusLease } from '../server/compact/focus-lease.ts';

type Rates = { rafHz: number; timerHz: number; visibility: string; focus: boolean };
type Sample = { tabs: Rates[]; chromiumMsPerS: number };
type Tool = { tool: string; ms: number; ok: boolean; code?: string };
/** The JSON line scripts/runtime-test/background-tabs.ts prints. */
type IdleCpu = { containerCpuSPerMin: number; otherCpuSPerMin: number; processes: Record<string, number>;
  threads: Record<string, Record<string, number>> };
type Report = { phase: string; keepRunningFlags: number; idleCpu: IdleCpu; idle: Sample; tools?: Tool[]; afterTools?: Sample; afterHold?: Sample; foreground: string;
  foregroundFocus: boolean };

const root = fileURLToPath(new URL('../', import.meta.url));
const [image = 'browserpane-hermes:test', name = 'bpane-background-tabs'] = process.argv.slice(2);
const holdSeconds = String(FocusLease.holdMs / 1000 + 5);
const cdp = await readFile(new URL('./runtime-test/cdp.ts', import.meta.url), 'utf8');
const check = await readFile(new URL('./runtime-test/background-tabs.ts', import.meta.url), 'utf8');

async function measure(phase: 'detached' | 'run' | 'throttle'): Promise<Report> {
  const mode = phase === 'detached' ? 'playwright' : 'compact';
  const run = new DisposableRun(root, image, mode, { name,
    settings: [`BPANE_BACKGROUND_TABS=${phase === 'run' ? 'run' : 'throttle'}`] });
  let interrupted = false;
  const interrupt = () => { if (!interrupted) { interrupted = true; try { run.cleanup(); } finally { process.exit(130); } } };
  process.once('SIGINT', interrupt); process.once('SIGTERM', interrupt);
  try {
    await run.prepare();
    await run.startBrowser(phase);
    run.assertBrowser();
    // How many of upstream's two keep-running flags the browser was started with. Chromium rewrites its command
    // line into one space-separated string.
    const flags = Number(run.docker(['exec', run.browserId!, 'sh', '-c', // startBrowser() assigned browserId or threw
      'tr "\\0 " "\\n\\n" < /proc/$(cat /tmp/bpane/chromium.pid)/cmdline | ' +
      'grep -c -x -e --disable-background-timer-throttling -e --disable-renderer-backgrounding || true']).trim());
    const output = run.docker(['exec', '-i', run.browserId!, 'node', '--input-type=module-typescript', '-', phase, holdSeconds, '60'],
      `${cdp}\n${check}`, 420_000);
    // The script prints exactly one JSON report line.
    return { ...JSON.parse(output.split('\n').at(-1)!) as Report, keepRunningFlags: flags };
  } finally {
    process.removeListener('SIGINT', interrupt); process.removeListener('SIGTERM', interrupt);
    if (!interrupted) run.cleanup();
  }
}

const hidden = (sample: Sample | undefined, indexes: readonly number[]) => indexes.every(index => {
  const tab = sample?.tabs[index];
  return tab?.visibility === 'hidden' && tab.rafHz === 0 && tab.timerHz <= 2;
});
const running = (sample: Sample | undefined, indexes: readonly number[]) => indexes.every(index => {
  const tab = sample?.tabs[index];
  return tab?.visibility === 'visible' && tab.timerHz >= 18;
});

const detached = await measure('detached');
const before = await measure('run');
const after = await measure('throttle');
const checks = {
  withoutEngineTabsAreHiddenAndThrottled: hidden(detached.idle, [0, 1, 2]),
  runModeKeepsEveryTabRunning: running(before.idle, [0, 1, 2]) && running(before.afterTools, [0, 1, 2]),
  throttleModeHidesIdleTabs: hidden(after.idle, [0, 1, 2]),
  throttleModeRunsOnlyTheTabInUse: running(after.afterTools, [0]) && hidden(after.afterTools, [1, 2]),
  throttleModeHidesItAgainAfterTheHold: hidden(after.afterHold, [0, 1, 2]),
  toolsSucceedInBothModes: [...before.tools ?? [], ...after.tools ?? []].every(tool => tool.ok),
  flagsFollowTheSetting: detached.keepRunningFlags === 0 && before.keepRunningFlags === 2 && after.keepRunningFlags === 0,
  foregroundStaysVisible: [detached, before, after].every(report => report.foreground === 'visible'),
};
console.log(JSON.stringify({ image, scope: 'Local disposable containers, synthetic pages; not Pi hardware',
  passed: Object.values(checks).every(Boolean), checks, detached, run: before, throttle: after }, null, 2));
if (!Object.values(checks).every(Boolean)) process.exitCode = 1;
