import { existsSync, renameSync, rmSync, writeFileSync } from 'node:fs';
import { setTimeout as delay } from 'node:timers/promises';
import { RuntimeSettings } from '../runtime-settings.ts';
import { ChromiumTree, type FrozenTree } from './chromium-tree.ts';
import { IdleSuspend } from './controller.ts';
import { GatewayPresence } from './presence.ts';
import { IdleSuspendProtocol } from './protocol.ts';
import { IdleSuspendServer } from './socket-server.ts';

// Started by runtime/start.sh after every other process, and only when BPANE_IDLE_SUSPEND_AFTER_S is above 0.
const seconds = RuntimeSettings.idleSuspendSeconds(process.env);
if (seconds === 0) throw new Error('Idle suspend started although BPANE_IDLE_SUSPEND_AFTER_S is off');
const answers = async (url: string, timeoutMs: number, accept: (status: number) => boolean): Promise<boolean> => {
  try { return accept((await fetch(url, { signal: AbortSignal.timeout(timeoutMs) })).status); } catch { return false; }
};
const devtools = (timeoutMs: number): Promise<boolean> => answers('http://127.0.0.1:9222/json/version', timeoutMs, status => status === 200);
const tree = ChromiumTree.linux();
const presence = new GatewayPresence();
const marker = IdleSuspendProtocol.marker;
const controller = new IdleSuspend(seconds, {
  now: () => performance.now(),
  tree,
  viewers: () => presence.viewers(),
  // The MCP listener exists only after the engine attached (any reply but a server error means it answers).
  ready: async () => await devtools(2000) && await answers('http://127.0.0.1:8931/mcp', 2000, status => status < 500),
  answers: async () => {
    const deadline = performance.now() + 10_000;
    while (!await devtools(1000)) {
      if (performance.now() > deadline) return false;
      await delay(50);
    }
    return true;
  },
  stopping: () => existsSync('/tmp/bpane/shutdown'),
  marker: {
    write: (frozen: FrozenTree) => { writeFileSync(`${marker}.new`, `${frozen.pids.join('\n')}\n`); renameSync(`${marker}.new`, marker); },
    remove: () => { rmSync(marker, { force: true }); },
  },
  log: line => { console.log(line); },
});
const server = new IdleSuspendServer(controller);
await server.listen();
let stopped = false;
// A stop resumes a resting browser (the signals are sent before shutdown() first yields) and exits without waiting
// for DevTools, which start.sh is closing by now, or for open holds, whose clients are stopping as well.
const stop = (): void => {
  if (stopped) return;
  stopped = true;
  void controller.shutdown();
  process.exit(0);
};
process.once('SIGTERM', stop);
process.once('SIGINT', stop);
console.log(`Idle suspend ready: Chromium rests after ${seconds} s without a viewer or an MCP tool call.`);
while (!stopped) {
  await delay(controller.nextTickMs());
  await controller.tick();
}
