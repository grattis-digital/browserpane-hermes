import test, { type TestContext } from 'node:test';
import assert from 'node:assert/strict';
import { execFileSync, spawn, spawnSync } from 'node:child_process';
import { chmodSync, existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from 'node:fs';
import { join, resolve } from 'node:path';
import { GpuFallback } from '../server/gpu-fallback.ts';
import { GpuStatusError } from '../server/gpu-status-error.ts';

const gateSource = readFileSync('runtime/gpu-stall-gate.sh', 'utf8');
const stalledLine = 'BPANE_GPU_DEVICE_STALLED queues=bin,render window_ms=3000';
// A short root, because the start-script sandbox binds a Unix socket below it, and one that contains none of the
// image paths that sandbox rewrites.
function sandbox(t: TestContext): string {
  const root = mkdtempSync('/tmp/bph-gate-');
  t.after(() => rmSync(root, { recursive: true, force: true }));
  return root;
}

// The real gate, sourced, against a scripted checker as in test/gpu-runtime.test.ts: `statuses` are the exit
// statuses of its successive calls (then 0), calls are counted in a file because the gate uses a substitution.
function gate(t: TestContext, statuses: readonly (number | 'absent')[], setting: string | undefined, body: string,
  env: Readonly<Record<string, string>> = {}) {
  const root = sandbox(t);
  const checker = statuses[0] === 'absent' ? '' : `bpane-gpu-stall-check() {
    local list=(${statuses.join(' ')}) calls status
    calls=$(($(wc -l < "$ROOT/calls"))); status=\${list[calls]:-0}; echo "$*" >> "$ROOT/calls"
    if [ "$status" = 3 ]; then echo '${stalledLine}'; else echo "verdict-$status"; fi
    return "$status"
  }`;
  const script = `set -euo pipefail
    : > "$ROOT/calls"; : > "$ROOT/sleeps"
    sleep() { echo "$1" >> "$ROOT/sleeps"; }
    ${checker}
    source "$1"
    bpane_gpu_fallback_marker=$ROOT/marker; bpane_gpu_start_state=$ROOT/state
    ${body}`;
  const { PATH = '', HOME = '' } = process.env;
  const result = spawnSync('bash', ['-c', script, 'gate-test', resolve('runtime/gpu-stall-gate.sh')], { encoding: 'utf8', timeout: 5000,
    env: { PATH, HOME, ROOT: root, BPANE_GPU_MODE: 'v3d', BPANE_X11_BACKEND: 'gpu-dummy', BPANE_GPU_TAIL: '1', DISPLAY: ':99',
      ...(setting === undefined ? {} : { BPANE_GPU_STALL_FALLBACK: setting }), ...env } });
  const lines = (name: string) => readFileSync(join(root, name), 'utf8').split('\n').filter(Boolean);
  return { root, status: result.status, stdout: result.stdout, stderr: result.stderr, calls: lines('calls'), sleeps: lines('sleeps') };
}
const report = `status=0; bpane_gpu_stall_gate || status=$?
  echo "status=$status mode=$BPANE_GPU_MODE backend=$BPANE_X11_BACKEND tail=$BPANE_GPU_TAIL display=$DISPLAY number=\${BPANE_X11_DISPLAY-unset}"
  echo "decode=\${BPANE_GPU_DECODE-unset} pacing=\${BPANE_GPU_PRESENT_PACING-unset} fallback=$bpane_gpu_fallback"`;
const gpuMode = 'status=0 mode=v3d backend=gpu-dummy tail=1 display=:99 number=unset\n';

test('a stalled GPU device starts the CPU pipeline on a display of its own, with one stable log token', t => {
  const run = gate(t, [3, 3], undefined, report);
  assert.equal(run.stdout, 'status=0 mode=cpu backend=dummy tail=0 display=:98 number=98\ndecode=off pacing=0 fallback=device-stalled\n');
  // The checker is asked about the mapped render node, twice, and is never told to open anything else.
  assert.deepEqual(run.calls, ['--device /dev/bpane-render', '--device /dev/bpane-render']);
  assert.equal(readFileSync(join(run.root, 'marker'), 'utf8'), 'device-stalled\n');
  assert.equal(run.stderr.match(/^BPANE_GPU_FALLBACK reason=device-stalled rendering=software$/gm)?.length, 1);
  assert.equal(run.stderr.match(new RegExp(`^${stalledLine}$`, 'gm'))?.length, 1);
  assert.match(run.stderr, /Reboot the host/);
  assert.deepEqual(run.sleeps, []);
  // The explicit default behaves like the unset one.
  assert.equal(gate(t, [3, 3], '1', report).stdout, run.stdout);
});

test('hardware-video, decode and lab settings of the GPU layers do not break the fallback session', t => {
  // compose.gpu-video.yaml, compose.gpu-decode.yaml and present pacing; the real launcher then accepts the CPU flags.
  const flags = ['--disable-gpu', '--disable-gpu-compositing', '--use-gl=swiftshader', '--ozone-platform=x11', '--user-data-dir=/synthetic/profile'];
  const launch = `bpane_gpu_stall_gate
    source "${resolve('runtime/chromium-wrapper.sh')}"
    bpane_chromium_args "$BPANE_GPU_MODE" ${flags.join(' ')} || exit $?
    printf '%s\\n' "h264=$BPANE_H264_MODE" "\${BPANE_CHROMIUM_ARGS[@]}"`;
  const video = { BPANE_H264_MODE: 'video_tiles', BPANE_GPU_PRESENT_PACING: '1' };
  assert.deepEqual(gate(t, [3, 3], undefined, launch, video).stdout.trim().split('\n'), ['h264=video_tiles', ...flags]);
  // The decode image has another Chromium launcher. It keeps its two options, ahead of everything else, so
  // that it adds no graphics backend of its own; the decoder, its device checks and its feature list are gone.
  const layers = { ...video, BPANE_GPU_DECODE: 'v4l2' };
  assert.deepEqual(gate(t, [3, 3], undefined, launch, layers).stdout.trim().split('\n'),
    ['h264=video_tiles', '--no-gl-override', '--enable-remote-extensions', ...flags]);
  assert.equal(gate(t, [3, 3], undefined, 'bpane_gpu_stall_gate; echo "$BPANE_GPU_DECODE"', layers).stdout, 'software\n');
  // That launcher mode exists for the software session only: a GPU launch refuses it.
  const refused = `source "${resolve('runtime/chromium-wrapper.sh')}"; BPANE_GPU_DECODE=software
    status=0; bpane_chromium_args v3d ${flags.join(' ')} || status=$?; echo "$status"`;
  assert.equal(gate(t, [], undefined, refused).stdout, '64\n');
  const wrapper = readFileSync('runtime/chromium-wrapper.sh', 'utf8');
  assert.match(wrapper, /if \[ "\$\{BPANE_GPU_DECODE:-off\}" = v4l2 \]; then\n\s+test -c \/dev\/video10/);
  // Without the stall the same settings still select the GPU launch: no graphics flag of the CPU pipeline survives.
  const gpu = gate(t, [0], undefined, launch, layers).stdout;
  assert.match(gpu, /--use-angle=gles-egl/);
  assert.doesNotMatch(gpu, /--disable-gpu\n|swiftshader/);
});

test('a healthy device, one passing observation and missing evidence all leave GPU mode unchanged', t => {
  const unchanged = `${gpuMode}decode=unset pacing=unset fallback=\n`;
  const healthy = gate(t, [0], undefined, report);
  assert.equal(healthy.stdout, unchanged);
  assert.equal(healthy.calls.length, 1);
  assert.equal(healthy.stderr, '');
  assert(!existsSync(join(healthy.root, 'marker')));
  // One long job, or a reset that succeeded between the two observations.
  const cleared = gate(t, [3, 0], undefined, report);
  assert.equal(cleared.stdout, unchanged);
  assert.equal(cleared.calls.length, 2);
  assert.doesNotMatch(cleared.stderr, /BPANE_GPU_FALLBACK/);
  // An older kernel or unreadable counters (the checker's status 0), a failing or misused checker, and none at all.
  for (const other of [1, 64, 127, 'absent'] as const) {
    const run = gate(t, [other], undefined, report);
    assert.equal(run.stdout, unchanged, String(other));
    assert.doesNotMatch(run.stderr, /BPANE_GPU_FALLBACK|STALLED/);
    assert(!existsSync(join(run.root, 'marker')));
  }
  // The real checker's "no evidence" verdict is a success status, so it takes the first path above.
  assert.match(readFileSync('native/gpu-dummy/clients/src/bin/gpu_stall_check.rs', 'utf8'),
    /BPANE_GPU_DEVICE_STATS_UNAVAILABLE reason=\{reason\}"\);\n\s+return ExitCode::SUCCESS;/);
});

test('with the fallback switched off a stalled device starts nothing, and an invalid setting is refused first', t => {
  const off = gate(t, [3, 3], '0', report);
  assert.equal(off.stdout, `status=3 mode=v3d backend=gpu-dummy tail=1 display=:99 number=unset\ndecode=unset pacing=unset fallback=\n`);
  assert.match(off.stderr, new RegExp(`^${stalledLine}$`, 'm'));
  assert.match(off.stderr, /BPANE_GPU_STALL_FALLBACK=0: no browser is started/);
  assert.doesNotMatch(off.stderr, /^BPANE_GPU_FALLBACK /m);
  assert(!existsSync(join(off.root, 'marker')));
  assert.equal(gate(t, [0], '0', report).stdout, `${gpuMode}decode=unset pacing=unset fallback=\n`);
  for (const value of ['', 'true', '2', 'on', '01']) {
    const run = gate(t, [3, 3], value, report);
    assert.match(run.stdout, /^status=64 mode=v3d backend=gpu-dummy /, value);
    assert.match(run.stderr, /BPANE_GPU_STALL_FALLBACK must be 0 or 1/);
    assert.deepEqual(run.calls, [], 'The setting is validated before the device is examined');
  }
});

test('a fallback that cannot record itself does not start', t => {
  const run = gate(t, [3, 3], undefined, `bpane_gpu_fallback_marker=$ROOT/missing/marker\n${report}`);
  assert.match(run.stdout, /^status=1 /);
  assert.doesNotMatch(run.stderr, /^BPANE_GPU_FALLBACK /m);
});

test('failed GPU-configured starts back off from 10 seconds to five minutes and a ready start clears the count', t => {
  const repeat = (count: number, before = '') => gate(t, [], undefined,
    `${before}\nfor attempt in $(seq 1 ${count}); do bpane_gpu_start_backoff; done; cat "$bpane_gpu_start_state"`);
  const eight = repeat(8);
  assert.deepEqual(eight.sleeps, ['10', '20', '40', '80', '160', '300', '300', '300']);
  assert.equal(eight.stdout, '8\n');
  assert.equal(eight.stderr.match(/^BPANE_GPU_START_BACKOFF failures=\d+ seconds=\d+$/gm)?.length, 8);
  assert.match(eight.stderr, /^BPANE_GPU_START_BACKOFF failures=3 seconds=40$/m);
  // A damaged, empty or oversized count starts again; it never becomes arithmetic on foreign text.
  for (const text of ['', 'x', '-4', '3 4', '99999', '$(id)']) {
    assert.deepEqual(repeat(1, `printf '%s\\n' '${text}' > "$bpane_gpu_start_state"`).sleeps, ['10'], text);
  }
  assert.deepEqual(repeat(1, 'echo 08 > "$bpane_gpu_start_state"').sleeps, ['300']);
  const cleared = gate(t, [], undefined, `bpane_gpu_start_backoff; bpane_gpu_start_backoff; bpane_gpu_start_succeeded
    test ! -e "$bpane_gpu_start_state"; bpane_gpu_start_backoff`);
  assert.deepEqual(cleared.sleeps, ['10', '20', '10']);
  // Without a writable place for the count the hold stays at its first step instead of failing the script.
  const unwritable = gate(t, [], undefined, `bpane_gpu_start_state=$ROOT/missing/state
    bpane_gpu_start_backoff; bpane_gpu_start_backoff; bpane_gpu_start_succeeded; echo done`);
  assert.deepEqual(unwritable.sleeps, ['10', '10']);
  assert.equal(unwritable.stdout, 'done\n');
});

// The whole start script in a sandbox: its fixed image paths point below one temporary root and every program it
// starts is a recording stand-in. What is under test is the order and the conditions, not the programs.
type Scenario = Readonly<{ backend?: string; setting?: string; stall?: readonly number[]; hostFails?: boolean; checkGpu?: number }>;
function startSandbox(t: TestContext, scenario: Scenario) {
  const root = sandbox(t);
  const replace = (text: string, pairs: readonly (readonly [string, string])[]) => pairs.reduce((value, [from, to]) => {
    assert(value.includes(from), `Start script no longer mentions ${from}`);
    return value.split(from).join(to);
  }, text);
  for (const directory of ['bin', 'app/runtime', 'app/upstream', 'run']) mkdirSync(join(root, directory), { recursive: true });
  writeFileSync(join(root, 'start.sh'), replace(readFileSync('runtime/start.sh', 'utf8'), [['/app/', `${root}/app/`],
    ['/tmp/bpane', `${root}/run`], ['/data/profile', `${root}/data/profile`], ['/shared/downloads', `${root}/shared/downloads`],
    ['/sys/fs/cgroup/memory.events', `${root}/no-memory-events`]]));
  writeFileSync(join(root, 'app/runtime/gpu-stall-gate.sh'), replace(gateSource, [['/tmp/bpane/gpu-fallback', `${root}/run/gpu-fallback`],
    ['/home/bpane/.bpane-gpu-start-failures', `${root}/state`]]));
  const program = (path: string, body: string) => { writeFileSync(join(root, path), `#!/bin/bash\n${body}\n`); chmodSync(join(root, path), 0o755); };
  program('bin/node', `name=$(basename "$1"); echo "$name" >> "${root}/node.log"
    case "$name" in
      check-gpu.js) exit ${scenario.checkGpu ?? 0} ;;
      gateway-process.js|mcp-process.js) exec /bin/sleep 30 ;;
      main.js) echo "tail=\${BPANE_GPU_TAIL-unset} display=$DISPLAY" > "${root}/main-env"; exec /bin/sleep 0.4 ;;
    esac`);
  program('bin/curl', `test -e "${root}/cdp-up"`);
  program('bin/setsid', 'exec "$@"');
  program('bin/sleep', `echo "$1" >> "${root}/sleep.log"; exec /bin/sleep 0.01`);
  program('bin/bpane-gpu-stall-check', `list=(${(scenario.stall ?? [0]).join(' ')}); touch "${root}/stall.log"
    calls=$(($(wc -l < "${root}/stall.log"))); status=\${list[calls]:-0}; echo "$*" >> "${root}/stall.log"
    if [ "$status" = 3 ]; then echo '${stalledLine}'; else echo BPANE_GPU_DEVICE_OK; fi; exit "$status"`);
  program('app/upstream/start-host.sh', `echo "mode=\${BPANE_GPU_MODE-unset} backend=\${BPANE_X11_BACKEND-unset} tail=\${BPANE_GPU_TAIL-unset} display=$DISPLAY number=\${BPANE_X11_DISPLAY-unset}" > "${root}/host-env"
    ${scenario.hostFails ? 'exit 1' : ''}
    python3 -c 'import socket, sys; socket.socket(socket.AF_UNIX).bind(sys.argv[1])' "$BPANE_SOCKET_PATH"
    touch "${root}/cdp-up"; exec /bin/sleep 30`);
  for (const watcher of ['watch-x11.sh', 'watch-gpu.sh', 'watch-memory.sh']) {
    program(`app/runtime/${watcher}`, `echo ${watcher} >> "${root}/watch.log"; exec /bin/sleep 30`);
  }
  const { PATH = '', HOME = '' } = process.env;
  const env = { PATH: `${root}/bin:${PATH}`, HOME, DISPLAY: ':99', XDG_RUNTIME_DIR: `${root}/xdg`, BPANE_SOCKET_PATH: `${root}/run/agent.sock`,
    ...(scenario.backend === undefined ? {} : { BPANE_X11_BACKEND: scenario.backend, BPANE_GPU_MODE: 'v3d', BPANE_GPU_TAIL: '1' }),
    ...(scenario.setting === undefined ? {} : { BPANE_GPU_STALL_FALLBACK: scenario.setting }) };
  const read = (name: string) => existsSync(join(root, name)) ? readFileSync(join(root, name), 'utf8') : '';
  const lines = (name: string) => read(name).split('\n').filter(Boolean);
  // The count of earlier failed starts survives in the sandbox, as it does in a restarted container.
  const run = () => {
    for (const name of ['node.log', 'sleep.log', 'stall.log', 'watch.log', 'host-env', 'main-env', 'cdp-up']) rmSync(join(root, name), { force: true });
    return spawnSync('bash', [join(root, 'start.sh')], { encoding: 'utf8', timeout: 20000, env });
  };
  return { root, env, run, read, lines };
}
const backoffs = (stderr: string) => stderr.match(/^BPANE_GPU_START_BACKOFF .*$/gm) ?? [];
// The three services are started in the background, so their stand-ins record themselves in any order.
const services = ['gateway-process.js', 'main.js', 'mcp-process.js'];
const sequence = (log: readonly string[]) => {
  const first = log.findIndex(name => services.includes(name));
  return first < 0 ? [...log] : [...log.slice(0, first), ...log.slice(first, first + 3).sort(), ...log.slice(first + 3)];
};

test('start script: a stalled device reaches the pinned start path as the CPU pipeline, healthy and marked', t => {
  const box = startSandbox(t, { backend: 'gpu-dummy', stall: [3, 3] });
  const result = box.run();
  // The session ends when the stand-in viewer server exits; until then it was supervised as a normal start.
  assert.notEqual(result.status, 0);
  assert.equal(box.read('host-env'), 'mode=cpu backend=dummy tail=0 display=:98 number=98\n');
  assert.equal(box.read('main-env'), 'tail=0 display=:98\n');
  assert.equal(box.read('run/gpu-fallback'), 'device-stalled\n');
  assert.equal(result.stderr.match(/^BPANE_GPU_FALLBACK reason=device-stalled rendering=software$/gm)?.length, 1);
  // No GPU readiness gate and no GPU watchers: neither can pass in software rendering.
  assert.deepEqual(sequence(box.lines('node.log')), ['check-settings.js', ...services, 'close-browser.js']);
  assert.deepEqual(box.lines('watch.log'), []);
  assert.deepEqual(backoffs(result.stderr), []);
  assert(!existsSync(join(box.root, 'state')));
});

test('start script: a healthy device starts GPU mode exactly as before, behind its readiness gate and watchers', t => {
  for (const setting of [undefined, '0']) {
    const box = startSandbox(t, { backend: 'gpu-dummy', stall: [0], ...(setting === undefined ? {} : { setting }) });
    const result = box.run();
    assert.notEqual(result.status, 0);
    assert.equal(box.read('host-env'), 'mode=v3d backend=gpu-dummy tail=1 display=:99 number=unset\n');
    assert.equal(box.read('main-env'), 'tail=1 display=:99\n');
    assert.deepEqual(sequence(box.lines('node.log')), ['check-settings.js', 'check-gpu.js', ...services, 'close-browser.js']);
    assert.deepEqual(box.lines('watch.log').sort(), ['watch-gpu.sh', 'watch-x11.sh']);
    assert(!existsSync(join(box.root, 'run/gpu-fallback')));
    assert.doesNotMatch(result.stderr, /BPANE_GPU_FALLBACK|BPANE_GPU_START_BACKOFF/);
    assert.equal(box.lines('stall.log').length, 1);
  }
});

test('start script: a GPU start that fails for another reason still fails, and backs off before the next one', t => {
  // The display service is missing: the pinned start script gives up. Not a stall, so no fallback.
  const missing = startSandbox(t, { backend: 'gpu-dummy', stall: [0], hostFails: true });
  const first = missing.run();
  assert.equal(first.status, 1);
  assert.equal(missing.read('host-env'), 'mode=v3d backend=gpu-dummy tail=1 display=:99 number=unset\n');
  assert.deepEqual(backoffs(first.stderr), ['BPANE_GPU_START_BACKOFF failures=1 seconds=10']);
  assert.doesNotMatch(first.stderr, /BPANE_GPU_FALLBACK/);
  assert(!existsSync(join(missing.root, 'run/gpu-fallback')));
  assert(!missing.lines('node.log').includes('main.js'));
  assert.deepEqual(backoffs(missing.run().stderr), ['BPANE_GPU_START_BACKOFF failures=2 seconds=20']);
  // The readiness check rejects the session (wrong renderer, lost sandbox, no capture worker): ten attempts, then out.
  const rejected = startSandbox(t, { backend: 'gpu-dummy', stall: [0], checkGpu: 1 });
  const result = rejected.run();
  assert.equal(result.status, 1);
  assert.equal(rejected.lines('node.log').filter(name => name === 'check-gpu.js').length, 10);
  assert(!rejected.lines('node.log').includes('main.js'));
  assert.deepEqual(backoffs(result.stderr), ['BPANE_GPU_START_BACKOFF failures=1 seconds=10']);
  // The software pipeline failing to start in a fallback is held back the same way.
  const fallback = startSandbox(t, { backend: 'gpu-dummy', stall: [3, 3], hostFails: true });
  const failed = fallback.run();
  assert.equal(failed.status, 1);
  assert.equal(fallback.read('host-env'), 'mode=cpu backend=dummy tail=0 display=:98 number=98\n');
  assert.deepEqual(backoffs(failed.stderr), ['BPANE_GPU_START_BACKOFF failures=1 seconds=10']);
});

test('start script: a start that becomes ready clears the count of failed ones', t => {
  const box = startSandbox(t, { backend: 'gpu-dummy', stall: [0], hostFails: true });
  box.run(); box.run();
  assert.equal(box.read('state'), '2\n');
  writeFileSync(join(box.root, 'app/upstream/start-host.sh'), box.read('app/upstream/start-host.sh').replace('\n    exit 1\n', '\n'));
  assert.deepEqual(backoffs(box.run().stderr), []);
  assert(!existsSync(join(box.root, 'state')));
});

test('start script: with the fallback off a stalled device starts no browser, and a bad setting stops at once', t => {
  const off = startSandbox(t, { backend: 'gpu-dummy', stall: [3, 3, 3, 3], setting: '0' });
  const result = off.run();
  assert.equal(result.status, 1);
  assert.match(result.stderr, new RegExp(`^${stalledLine}$`, 'm'));
  assert.match(result.stderr, /BPANE_GPU_STALL_FALLBACK=0: no browser is started/);
  assert.deepEqual(backoffs(result.stderr), ['BPANE_GPU_START_BACKOFF failures=1 seconds=10']);
  assert.equal(off.read('host-env'), '', 'Nothing may open the device');
  assert.deepEqual(off.lines('node.log'), ['check-settings.js']);
  assert(!existsSync(join(off.root, 'run/gpu-fallback')));
  assert.deepEqual(backoffs(off.run().stderr), ['BPANE_GPU_START_BACKOFF failures=2 seconds=20']);
  const invalid = startSandbox(t, { backend: 'gpu-dummy', stall: [3, 3], setting: 'yes' });
  const refused = invalid.run();
  assert.equal(refused.status, 64);
  assert.match(refused.stderr, /BPANE_GPU_STALL_FALLBACK must be 0 or 1/);
  assert.deepEqual(invalid.lines('node.log'), ['check-settings.js']);
  assert.deepEqual([invalid.read('host-env'), invalid.read('stall.log'), backoffs(refused.stderr).join()], ['', '', '']);
});

test('start script: CPU mode never consults the checker, the setting or the back-off', t => {
  for (const scenario of [{ stall: [3, 3] }, { stall: [3, 3], setting: 'junk' }, { stall: [3, 3], hostFails: true }] satisfies Scenario[]) {
    const box = startSandbox(t, scenario);
    const result = box.run();
    assert.notEqual(result.status, 0);
    assert.equal(box.read('host-env'), 'mode=unset backend=unset tail=unset display=:99 number=unset\n');
    assert.equal(box.read('stall.log'), '');
    assert.doesNotMatch(result.stderr, /BPANE_GPU_/);
    assert(!existsSync(join(box.root, 'run/gpu-fallback')) && !existsSync(join(box.root, 'state')));
  }
});

test('start script: a stop request during a GPU start is not held back', async t => {
  const box = startSandbox(t, { backend: 'gpu-dummy', stall: [0] });
  // The display never answers: the stand-in for the pinned start script neither becomes ready nor exits.
  writeFileSync(join(box.root, 'app/upstream/start-host.sh'), `#!/bin/bash\ntouch "${box.root}/host-env"; exec /bin/sleep 30\n`);
  const child = spawn('bash', [join(box.root, 'start.sh')], { env: box.env, stdio: ['ignore', 'ignore', 'pipe'] });
  let stderr = '';
  child.stderr.on('data', chunk => { stderr += String(chunk); });
  const exited = new Promise<number | null>(done => child.once('exit', code => done(code)));
  const deadline = Date.now() + 10000;
  while (!existsSync(join(box.root, 'host-env')) && Date.now() < deadline) await new Promise(done => setTimeout(done, 20));
  assert(existsSync(join(box.root, 'host-env')), 'The start must have reached the pinned start script');
  child.kill('SIGTERM');
  assert.notEqual(await exited, 0);
  assert.deepEqual(backoffs(stderr), []);
  assert(existsSync(join(box.root, 'run/shutdown')), 'The stop went through the graceful shutdown');
});

test('start script: the decision precedes everything that could open the device or the profile', () => {
  const script = readFileSync('runtime/start.sh', 'utf8');
  const decided = script.indexOf('bpane_gpu_stall_gate || gate=$?');
  assert(decided > 0);
  for (const later of ['watch-memory.sh', 'setsid bash /app/upstream/start-host.sh', 'check-gpu.js', 'gateway-process.js', 'trap shutdown EXIT']) {
    assert(script.indexOf(later) > decided, later);
  }
  // Every start forgets the previous session's marker before deciding again: a reboot returns to GPU mode.
  assert(script.indexOf('rm -f /tmp/bpane/shutdown /tmp/bpane/chromium.pid /tmp/bpane/gpu-fallback') < decided);
  // The fallback is the pinned start script's own CPU branch, not a second launcher.
  assert.equal(script.match(/start-host\.sh/g)?.length, 1);
  assert.doesNotMatch(gateSource, /chromium|Xorg|start-host/);
  // No environment variable or file can force the fallback: the only way in is the checker's status.
  assert.equal(gateSource.match(/bpane_gpu_enter_fallback/g)?.length, 2);
  assert.match(gateSource, /bpane_gpu_device_stalled \|\| return 0\n[\s\S]*\n {2}bpane_gpu_enter_fallback\n\}/);
  assert.match(gateSource, /bpane-gpu-stall-check --device \/dev\/bpane-render 2>\/dev\/null\) \|\| status=\$\?\n\s+\[ "\$status" = 3 \] \|\| return 1/);
  assert.doesNotMatch(gateSource, /--stats|BPANE_GPU_STALL_(?!FALLBACK)/);
});

test('the pinned start script takes its dummy display number from the supervisor and leaves 99 as the default', () => {
  const source = readFileSync('upstream/deploy/start-host.sh', 'utf8');
  const start = source.indexOf('# The display number is 99 unless'), end = source.indexOf('# Apply DPI scaling');
  assert(start > 0 && end > start, 'Ordered display-number patch must be applied');
  const run = (env: Readonly<Record<string, string>>) => spawnSync('bash', ['-c', `set -e
    Xorg() { echo "Xorg $*"; }; rm() { echo "rm $*"; }; sleep() { :; }; xrandr() { :; }
    xdpyinfo() { echo "DRI3 on $DISPLAY"; }
    ${source.slice(start, end)}
    wait # the server is started in the background
    echo "DISPLAY=$DISPLAY"`], { encoding: 'utf8', timeout: 5000, env: { PATH: process.env.PATH ?? '', ...env } });
  assert.equal(run({}).stdout, 'rm -f /tmp/.X99-lock /tmp/.X11-unix/X99\nXorg :99 -noreset -config /etc/X11/xorg-dummy.conf -nocursor\nDISPLAY=:99\n');
  assert.equal(run({ BPANE_X11_BACKEND: 'dummy', BPANE_X11_DISPLAY: '98' }).stdout,
    'rm -f /tmp/.X98-lock /tmp/.X11-unix/X98\nXorg :98 -noreset -config /etc/X11/xorg-dummy.conf -nocursor\nDISPLAY=:98\n');
  // The external display's files are still never removed and no second server is started on it.
  assert.equal(run({ BPANE_X11_BACKEND: 'gpu-dummy' }).stdout, 'DISPLAY=:99\n');
  for (const value of ['x', '-1', '9 8', '1000', ':98', '98; id']) {
    const result = run({ BPANE_X11_DISPLAY: value });
    assert.equal(result.status, 64, value);
    assert.equal(result.stdout, '');
  }
});

test('the fallback marker is read as one of two stable reasons and never as raw text', async () => {
  const failing = (code: string) => async () => { throw Object.assign(new Error('synthetic'), { code }); };
  assert.equal(await GpuFallback.reason(failing('ENOENT')), undefined);
  assert.equal(await GpuFallback.reason(async path => { assert.equal(path, '/tmp/bpane/gpu-fallback'); return 'device-stalled\n'; }), 'device-stalled');
  // Anything else in that place is still a fallback session for every consumer: unreadable, empty or foreign text.
  for (const read of [failing('EACCES'), failing('EISDIR'), async () => '', async () => 'SECRET text\n', async () => 'device-stalled extra']) {
    assert.equal(await GpuFallback.reason(read), 'unknown');
  }
  assert.equal(GpuFallback.health(undefined), 'browserpane-hermes');
  assert.equal(GpuFallback.health('device-stalled'), 'browserpane-hermes gpu-fallback=device-stalled');
  assert.equal(GpuFallback.health('unknown'), 'browserpane-hermes gpu-fallback=unknown');
});

test('status, readiness and diagnostics cannot take a fallback session for a GPU session', () => {
  const gateCheck = readFileSync('server/check-gpu.ts', 'utf8');
  // Refused before the renderer is examined, with its own code; the renderer check would refuse it as well.
  assert.match(gateCheck, /GpuStatusError\.require\(await GpuFallback\.reason\(\) === undefined, 'GPU_FALLBACK_ACTIVE'\);/);
  assert(gateCheck.indexOf('GPU_FALLBACK_ACTIVE') < gateCheck.indexOf('new GpuStatus('));
  assert.match(gateCheck, /process\.exitCode = 1;/);
  assert.equal(GpuStatusError.code(new GpuStatusError('GPU_FALLBACK_ACTIVE')), 'GPU_FALLBACK_ACTIVE');
  assert.match(readFileSync('server/gpu-status.ts', 'utf8'), /!\/SwiftShader\|llvmpipe\|software\|disabled\/i\.test/);
  const viewer = readFileSync('server/main.ts', 'utf8');
  assert.match(viewer, /const healthBody = GpuFallback\.health\(await GpuFallback\.reason\(\)\);/);
  // A resting browser (BPANE_IDLE_SUSPEND_AFTER_S) adds its state to the same body; it never replaces the reason.
  assert.match(viewer, /\? 200 : 503\)\n\s+\.end\(resting \? `\$\{healthBody\} browser=resting` : healthBody\);/);
  assert.match(readFileSync('server/doctor.ts', 'utf8'), /\.\.\.\(fallback \? \{ gpuFallback: fallback \} : \{\}\)/);
  assert.match(readFileSync('runtime/healthcheck.sh', 'utf8'), /if \[ -f \/tmp\/bpane\/gpu-fallback \]; then echo 'BPANE_GPU_FALLBACK rendering=software'; fi/);
  // The watcher of a GPU session is unchanged: losing the GPU later still ends that session.
  assert.match(readFileSync('runtime/watch-gpu.sh', 'utf8'), /failures.*-lt 3.*exit 1/);
});

test('the setting is on by default in the GPU layer, browser only, and both pilots switch it off', () => {
  const [browser, display] = readFileSync('compose.gpu.yaml', 'utf8').split('\n  gpu-display:\n');
  assert(browser !== undefined && display !== undefined, 'Expected a gpu-display service in the GPU layer');
  assert.match(browser, /BPANE_GPU_STALL_FALLBACK: \$\{BPANE_GPU_STALL_FALLBACK:-1\}/);
  assert.doesNotMatch(display, /BPANE_GPU_STALL_FALLBACK/);
  assert.doesNotMatch(readFileSync('compose.yaml', 'utf8'), /BPANE_GPU_STALL_FALLBACK/);
  // The fallback needs what the GPU layer already provides: the display's IPC namespace with its shared memory,
  // which has the size of the CPU service's own.
  assert.match(browser, /ipc: service:gpu-display\n\s+shm_size: !reset null/);
  assert.match(display, /ipc: shareable\n\s+shm_size: 512m/);
  assert.match(readFileSync('compose.yaml', 'utf8'), /shm_size: 512m/);
  const owner = readFileSync('scripts/render-pilot/owner.py', 'utf8');
  assert.equal(owner.match(/"BPANE_GPU_STALL_FALLBACK=0"/g)?.length, 1);
  assert.match(owner, /self\.ready\("browser"\)\n\s+self\.owned\("browser"\)\n\s+self\.refuse_fallback\(\)/);
  assert.equal(readFileSync('scripts/workflow-pilot/owned.py', 'utf8').match(/"BPANE_GPU_STALL_FALLBACK=0"/g)?.length, 1);
});

test('the GPU browser image builds the display\'s checker from the same sources, and every image carries the gate', () => {
  const gpu = readFileSync('Dockerfile.gpu', 'utf8');
  for (const file of ['gpu_stats.rs', 'gpu_stats_tests.rs', 'bin/gpu_stall_check.rs']) assert(gpu.includes(`native/gpu-dummy/clients/src/${file}`), file);
  assert.match(gpu, /--test --crate-name bpane_gpu_clients lib\.rs -o stats-test && \.\/stats-test/);
  assert.match(gpu, /COPY --from=gpu-shim \/build\/stall\/gpu-stall-check \/usr\/local\/bin\/bpane-gpu-stall-check/);
  assert.match(gpu, /BPANE_GPU_DEVICE_STATS_UNAVAILABLE /);
  // The check needs nothing but the standard library, so that build has no dependency to fetch.
  const checker = readFileSync('native/gpu-dummy/clients/src/bin/gpu_stall_check.rs', 'utf8');
  assert.deepEqual([...checker.matchAll(/^use ([a-z_]+)::/gm)].map(match => match[1]).filter(name => name !== 'std'), ['bpane_gpu_clients']);
  assert.doesNotMatch(checker, /libc::/);
  assert.doesNotMatch(readFileSync('native/gpu-dummy/clients/src/gpu_stats.rs', 'utf8'), /^use (?!std::)/m);
  assert.match(readFileSync('Dockerfile', 'utf8'), /runtime\/gpu-stall-gate\.sh \/app\/runtime\//);
  assert.match(readFileSync('Dockerfile.gpu-decode', 'utf8'), /\/app\/build\/server\/gpu-fallback\.js \/app\/build\/server\/check-gpu\.js \/app\/server\//);
  // The checker is run through bash by the gate's own name for it.
  execFileSync('bash', ['-n', 'runtime/gpu-stall-gate.sh']);
  execFileSync('bash', ['-n', 'runtime/start.sh']);
});
