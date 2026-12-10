import test from 'node:test';
import assert from 'node:assert/strict';
import { ChromiumTree, type ProcessTable } from '../server/idle-suspend/chromium-tree.ts';

type Process = { ppid: number; state: string; cmdline: string; comm?: string };
/** A synthetic process table shaped like the browser container's (see docs/IDLE_SUSPEND.md). */
function container(): Map<number, Process> {
  const chromium = (type: string) => `/usr/lib/chromium/chromium --type=${type} --flag`;
  return new Map<number, Process>([
    [1, { ppid: 0, state: 'S', cmdline: '/usr/bin/tini\0--\0/bin/bash' }],
    [7, { ppid: 1, state: 'S', cmdline: '/bin/bash\0/app/runtime/start.sh' }],
    [19, { ppid: 7, state: 'S', cmdline: '/usr/local/bin/bpane-host\0--socket' }],
    [25, { ppid: 19, state: 'S', cmdline: '/usr/lib/xorg/Xorg\0:99' }],
    [116, { ppid: 19, state: 'S', cmdline: '/bin/bash\0/app/upstream/start-host.sh' }],
    // The browser rewrites its command line into one space-separated title.
    [118, { ppid: 116, state: 'S', cmdline: '/usr/lib/chromium/chromium --show-component-extension-options --flag' }],
    [140, { ppid: 118, state: 'S', cmdline: chromium('zygote') }],
    [141, { ppid: 118, state: 'S', cmdline: chromium('zygote') }],
    [143, { ppid: 141, state: 'S', cmdline: chromium('zygote') }],
    [166, { ppid: 140, state: 'S', cmdline: chromium('gpu-process') }],
    [167, { ppid: 118, state: 'S', cmdline: chromium('utility') }],
    [214, { ppid: 143, state: 'R', cmdline: chromium('renderer'), comm: 'chromium (x) y' }],
    // Crash handlers detach to the init process; MCP and the gateway are siblings of the host.
    [134, { ppid: 1, state: 'S', cmdline: '/usr/lib/chromium/chrome_crashpad_handler\0--monitor-self' }],
    [369, { ppid: 7, state: 'S', cmdline: 'node\0/app/server/mcp-process.js' }],
  ]);
}

/** `rootPid` null: the PID file cannot be read. */
function table(processes: Map<number, Process>, rootPid: string | null = '118\n', onSignal?: (pid: number) => void) {
  const signals: string[] = [];
  const source: ProcessTable = {
    rootPid: () => rootPid ?? undefined,
    pids: () => [...processes.keys()],
    stat: pid => {
      const entry = processes.get(pid);
      return entry && `${pid} (${entry.comm ?? 'chromium'}) ${entry.state} ${entry.ppid} 1 1 0 -1`;
    },
    cmdline: pid => processes.get(pid)?.cmdline,
    signal: (pid, signal) => {
      const entry = processes.get(pid);
      if (!entry) throw Object.assign(new Error('ESRCH'), { code: 'ESRCH' });
      signals.push(`${signal === 'SIGSTOP' ? 'stop' : 'cont'} ${pid}`);
      entry.state = signal === 'SIGSTOP' ? 'T' : 'S';
      onSignal?.(pid);
    },
  };
  return { tree: new ChromiumTree(source), signals };
}

test('a freeze stops the browser and its descendants, parents first, and nothing else in the container', () => {
  const processes = container();
  const { tree, signals } = table(processes);
  const frozen = tree.freeze();
  assert.deepEqual(frozen, { root: 118, pids: [118, 140, 141, 167, 166, 143, 214] });
  assert.deepEqual(signals, frozen?.pids.map(pid => `stop ${pid}`));
  for (const pid of [1, 7, 19, 25, 116, 134, 369]) assert.equal(processes.get(pid)?.state, 'S', `${pid} keeps running`);
  assert(frozen && tree.intact(frozen));
  signals.length = 0;
  tree.thaw(frozen);
  assert.deepEqual(signals, frozen.pids.map(pid => `cont ${pid}`));
  assert(!tree.intact(frozen), 'A running browser is not a frozen one');
});

test('a child forked while its parent was being stopped is stopped in the next round, and the thaw finds it too', () => {
  const processes = container();
  const { tree, signals } = table(processes, '118', pid => {
    if (pid === 143 && !processes.has(500)) processes.set(500, { ppid: 143, state: 'S', cmdline: '/usr/lib/chromium/chromium --type=renderer' });
  });
  const frozen = tree.freeze();
  assert.deepEqual(frozen?.pids.slice(-2), [214, 500]);
  // A process that appears after the freeze under a stopped parent cannot run either; the thaw continues it.
  processes.set(501, { ppid: 143, state: 'T', cmdline: '/usr/lib/chromium/chromium --type=renderer' });
  signals.length = 0;
  tree.thaw(frozen!); // asserted above
  assert(signals.includes('cont 501'));
  assert.equal(signals.filter(signal => signal === 'cont 500').length, 1, 'A recorded process is not continued twice unless still stopped');
});

test('a process that exits during the freeze is skipped, and an empty tree is no freeze', () => {
  const processes = container();
  const { tree } = table(processes, '118', pid => { if (pid === 140) processes.delete(166); });
  assert.deepEqual(tree.freeze()?.pids, [118, 140, 141, 167, 143, 214]);
  const vanished = container();
  const gone = table(vanished, '118', () => {});
  vanished.delete(118);
  assert.equal(gone.tree.freeze(), undefined);
});

test('a missing, malformed or stale PID file freezes nothing', () => {
  for (const value of [null, '', 'abc', '-118', '118 119', '0', '99999999999']) {
    const { tree, signals } = table(container(), value);
    assert.equal(tree.freeze(), undefined, String(value));
    assert.deepEqual(signals, []);
  }
  // A recycled PID: the number now belongs to something that is not Chromium, or to a zombie.
  const recycled = container();
  recycled.set(118, { ppid: 116, state: 'S', cmdline: '/usr/lib/chromium/chrome_crashpad_handler\0--x' });
  assert.equal(table(recycled).tree.freeze(), undefined);
  const zombie = container();
  zombie.set(118, { ppid: 116, state: 'Z', cmdline: '/usr/lib/chromium/chromium' });
  assert.equal(table(zombie).tree.freeze(), undefined);
});

test('a launcher script that starts Chromium as its child is the root of the tree it freezes', () => {
  // Another Chromium package's /usr/bin/chromium may run the browser instead of replacing itself with it.
  const processes = container();
  processes.set(117, { ppid: 116, state: 'S', cmdline: '/bin/sh\0/usr/bin/chromium\0--flag' });
  const browser = processes.get(118);
  assert(browser);
  browser.ppid = 117;
  assert.deepEqual(table(processes, '117').tree.freeze()?.pids.slice(0, 2), [117, 118]);
});
