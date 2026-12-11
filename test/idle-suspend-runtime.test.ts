import test, { type TestContext } from 'node:test';
import assert from 'node:assert/strict';
import { spawn, spawnSync, type ChildProcess } from 'node:child_process';
import { chmodSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';

// The runtime scripts with their fixed image paths moved below a temporary root and every program they run
// replaced by a recording stand-in, as test/gpu-fallback.test.ts does for the GPU start.
function sandbox(t: TestContext) {
  const root = mkdtempSync('/tmp/bph-rest-');
  t.after(() => rmSync(root, { recursive: true, force: true }));
  for (const directory of ['bin', 'app/runtime', 'app/upstream', 'run']) mkdirSync(join(root, directory), { recursive: true });
  const program = (path: string, body: string) => { writeFileSync(join(root, path), `#!/bin/bash\n${body}\n`); chmodSync(join(root, path), 0o755); };
  const script = (source: string, target: string, pairs: readonly (readonly [string, string])[]) => {
    const text = pairs.reduce((value, [from, to]) => {
      assert(value.includes(from), `${source} no longer mentions ${from}`);
      return value.split(from).join(to);
    }, readFileSync(source, 'utf8'));
    writeFileSync(join(root, target), text);
    chmodSync(join(root, target), 0o755);
  };
  const read = (name: string) => existsSync(join(root, name)) ? readFileSync(join(root, name), 'utf8') : '';
  const { PATH = '', HOME = '' } = process.env;
  return { root, program, script, read, env: { PATH: `${root}/bin:${PATH}`, HOME } };
}
const stopped = (pid: number) => spawnSync('ps', ['-o', 'stat=', '-p', String(pid)], { encoding: 'utf8' }).stdout.trim().startsWith('T');
const sleeper = (t: TestContext): ChildProcess => {
  const child = spawn('/bin/sleep', ['30'], { stdio: 'ignore' });
  t.after(() => { child.kill('SIGCONT'); child.kill('SIGKILL'); });
  return child;
};

function startScript(t: TestContext, setting: string | undefined) {
  const box = sandbox(t);
  const { root } = box;
  box.script('runtime/start.sh', 'start.sh', [['/app/', `${root}/app/`], ['/tmp/bpane', `${root}/run`],
    ['/data/profile', `${root}/data/profile`], ['/shared/downloads', `${root}/shared/downloads`]]);
  box.program('bin/node', `name=\${1#${root}/app/server/}; echo "$name" >> "${root}/node.log"
    case "$name" in
      gateway-process.js|mcp-process.js|idle-suspend/entry.js) exec /bin/sleep 30 ;;
      main.js) exec /bin/sleep 0.5 ;;
    esac`);
  box.program('bin/curl', 'exit 0');
  box.program('bin/setsid', 'exec "$@"');
  box.program('bin/sleep', 'exec /bin/sleep 0.01');
  box.program('app/upstream/start-host.sh', `python3 -c 'import socket, sys; socket.socket(socket.AF_UNIX).bind(sys.argv[1])' "$BPANE_SOCKET_PATH"
    exec /bin/sleep 30`);
  box.program('app/runtime/watch-memory.sh', 'exec /bin/sleep 30');
  const env = { ...box.env, DISPLAY: ':99', XDG_RUNTIME_DIR: `${root}/xdg`, BPANE_SOCKET_PATH: `${root}/run/agent.sock`,
    ...(setting === undefined ? {} : { BPANE_IDLE_SUSPEND_AFTER_S: setting }) };
  return { ...box, run: () => spawnSync('bash', [join(root, 'start.sh')], { encoding: 'utf8', timeout: 20000, env }) };
}

test('start script: the controller starts last and only when the setting is above 0', t => {
  for (const [setting, started] of [[undefined, false], ['0', false], ['60', true]] as const) {
    const box = startScript(t, setting);
    box.run();
    const log = box.read('node.log').split('\n').filter(Boolean);
    assert.equal(log[0], 'check-settings.js', String(setting));
    assert.equal(log.includes('idle-suspend/entry.js'), started, String(setting));
    for (const server of ['gateway-process.js', 'mcp-process.js', 'main.js']) assert(log.includes(server), `${String(setting)}: ${server}`);
    assert.equal(log.at(-1), 'close-browser.js');
  }
  // The servers and the controller are started in the background one after another, so the order in which they
  // first run is the scheduler's; the order in which the script starts them is the script's.
  const source = readFileSync('runtime/start.sh', 'utf8');
  const launch = (name: string) => source.indexOf(`node /app/server/${name} &`);
  const servers = ['gateway-process.js', 'mcp-process.js', 'main.js'].map(launch);
  assert(servers.every(at => at > 0) && launch('idle-suspend/entry.js') > Math.max(...servers), 'After the gateway, MCP and viewer servers');
});

test('start script: a stop continues the processes a rest left frozen before it closes the browser', t => {
  const box = startScript(t, '60');
  const frozen = [sleeper(t), sleeper(t)];
  const pids = frozen.map(child => child.pid ?? 0);
  for (const child of frozen) child.kill('SIGSTOP');
  assert(pids.every(stopped));
  // Lines that are not process numbers are ignored, never passed to kill.
  writeFileSync(join(box.root, 'marker'), `${pids[0]}\n-1\n0\n$(touch ${box.root}/ran)\n${pids[1]}\n`);
  box.program('bin/node', `name=\${1#${box.root}/app/server/}; echo "$name" >> "${box.root}/node.log"
    case "$name" in
      gateway-process.js|mcp-process.js|idle-suspend/entry.js) exec /bin/sleep 30 ;;
      main.js) echo resting >> "${box.root}/node.log"; exec /bin/sleep 0.3 ;;
      close-browser.js) ps -o stat= -p ${pids.join(',')} >> "${box.root}/close.log" ;;
    esac`);
  // A start removes the marker of a previous run; this one stands for a rest that began after the start.
  const main = `node ${box.root}/app/server/main.js &`;
  writeFileSync(join(box.root, 'start.sh'), box.read('start.sh').replace(main, `cp "${box.root}/marker" "${box.root}/run/browser-resting"\n${main}`));
  box.run();
  assert(box.read('node.log').includes('resting'));
  assert.deepEqual(box.read('close.log').split('\n').filter(Boolean).map(state => state.trim()[0]), ['S', 'S']);
  assert(!pids.some(stopped));
  assert(!existsSync(join(box.root, 'ran')));
});

test('health check: a resting browser is vouched for by its marker, not by DevTools', t => {
  const box = sandbox(t);
  box.script('runtime/healthcheck.sh', 'healthcheck.sh', [['/tmp/bpane', `${box.root}/run`]]);
  box.program('bin/curl', `echo "$*" >> "${box.root}/curl.log"; case "$*" in *9222*) exit 28 ;; esac`);
  writeFileSync(join(box.root, 'run/agent.sock'), '');
  const env = { ...box.env, BPANE_SOCKET_PATH: join(box.root, 'run/agent.sock') };
  // test -S needs a socket.
  spawnSync('python3', ['-c', 'import socket, sys, os; os.remove(sys.argv[1]); socket.socket(socket.AF_UNIX).bind(sys.argv[1])', env.BPANE_SOCKET_PATH]);
  const check = () => spawnSync('sh', [join(box.root, 'healthcheck.sh')], { encoding: 'utf8', env }).status;
  assert.notEqual(check(), 0, 'A browser that does not answer and does not rest is unhealthy');
  writeFileSync(join(box.root, 'run/browser-resting'), '118\n');
  rmSync(join(box.root, 'curl.log'));
  assert.equal(check(), 0);
  assert.doesNotMatch(box.read('curl.log'), /9222/, 'DevTools is not asked while the browser rests');
  assert.match(box.read('curl.log'), /8090\/healthz/, 'The viewer server still is');
  // A rest that begins while DevTools is asked: the failed request is checked against the marker once more.
  rmSync(join(box.root, 'run/browser-resting'));
  box.program('bin/curl', `case "$*" in *9222*) touch "${box.root}/run/browser-resting"; exit 28 ;; esac`);
  assert.equal(check(), 0);
});

test('GPU watcher: a resting browser is not checked, and a check a rest interrupted does not count', t => {
  const box = sandbox(t);
  box.script('runtime/watch-gpu.sh', 'watch-gpu.sh', [['/app/server/check-gpu.js', `${box.root}/check-gpu.js`],
    ['/tmp/bpane/browser-resting', `${box.root}/run/browser-resting`]]);
  // Each tick is counted; the loop ends (status 0) after the given number of ticks.
  const run = (ticks: number, check: string) => {
    rmSync(join(box.root, 'ticks'), { force: true });
    rmSync(join(box.root, 'checks'), { force: true });
    box.program('bin/sleep', `echo . >> "${box.root}/ticks"; [ "$(wc -l < "${box.root}/ticks")" -le ${ticks} ]`);
    box.program('bin/node', `echo . >> "${box.root}/checks"; ${check}`);
    const status = spawnSync('bash', [join(box.root, 'watch-gpu.sh')], { encoding: 'utf8', env: box.env, timeout: 10000 }).status;
    return { status, checks: box.read('checks').split('\n').filter(Boolean).length };
  };
  assert.deepEqual(run(10, 'exit 1'), { status: 1, checks: 3 }, 'Three failed checks still end the session');
  writeFileSync(join(box.root, 'run/browser-resting'), '118\n');
  assert.deepEqual(run(10, 'exit 1'), { status: 0, checks: 0 });
  rmSync(join(box.root, 'run/browser-resting'));
  assert.deepEqual(run(10, `touch "${box.root}/run/browser-resting"; exit 1`), { status: 0, checks: 1 });
  rmSync(join(box.root, 'run/browser-resting'));
  // Two failures, a rest that begins during the third check and the resume before the fourth: the third does not
  // count, the fourth makes three in a row.
  box.program('bin/sleep', `echo . >> "${box.root}/ticks"; rm -f "${box.root}/run/browser-resting"; [ "$(wc -l < "${box.root}/ticks")" -le 10 ]`);
  rmSync(join(box.root, 'ticks'), { force: true });
  rmSync(join(box.root, 'checks'), { force: true });
  box.program('bin/node', `echo . >> "${box.root}/checks"; [ "$(wc -l < "${box.root}/checks")" -ne 3 ] || touch "${box.root}/run/browser-resting"; exit 1`);
  assert.equal(spawnSync('bash', [join(box.root, 'watch-gpu.sh')], { env: box.env, timeout: 10000 }).status, 1);
  assert.equal(box.read('checks').split('\n').filter(Boolean).length, 4);
});
