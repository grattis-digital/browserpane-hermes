import test from 'node:test';
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { readFileSync } from 'node:fs';
import { GpuStatus } from '../server/gpu-status.ts';
import { EventEmitter } from 'node:events';

const wrapper = 'runtime/chromium-wrapper.sh';
const status = (error: unknown): unknown => typeof error === 'object' && error !== null && 'status' in error ? error.status : undefined;
const args = (mode: string, backend: string, flags: readonly string[]) => execFileSync('bash', ['-c',
  'source "$1"; export BPANE_X11_BACKEND="$3"; mode=$2; shift 3; bpane_chromium_args "$mode" "$@" || exit $?; printf "%s\\0" "${BPANE_CHROMIUM_ARGS[@]}"',
  'gpu-test', wrapper, mode, backend, ...flags], { encoding: 'utf8' }).split('\0').filter(Boolean);

test('CPU mode preserves every Chromium flag unchanged', () => {
  const flags = ['--disable-gpu', '--disable-gpu-compositing', '--use-gl=swiftshader', '--ozone-platform=x11', '--user-data-dir=/synthetic/profile'];
  assert.deepEqual(args('cpu', 'dummy', flags), flags);
});
test('V3D changes only graphics flags and requires the qualified X11 backend', () => {
  const flags = ['--disable-gpu', '--disable-gpu-compositing', '--use-gl=swiftshader', '--ozone-platform=x11', '--disable-setuid-sandbox', '--restore-last-session'];
  assert.deepEqual(args('v3d', 'gpu-dummy', flags), ['--ozone-platform=x11', '--disable-setuid-sandbox', '--restore-last-session',
    '--use-gl=angle', '--use-angle=gles-egl', '--enable-gpu-rasterization', '--disable-gpu-vsync']);
  for (const [mode, backend, options] of [['v3d', 'dummy', []], ['typo', 'gpu-dummy', []],
    ['v3d', 'gpu-dummy', ['--no-sandbox']], ['v3d', 'gpu-dummy', ['--no-sandbox=true']],
    ['v3d', 'gpu-dummy', ['--disable-gpu-sandbox']], ['v3d', 'gpu-dummy', ['--disable-gpu-sandbox=true']]] satisfies Parameters<typeof args>[]) {
    assert.throws(() => args(mode, backend, options), error => status(error) === 64);
  }
});
test('GPU display stays private and explicit; discovery uses stable driver identity', () => {
  const config = readFileSync('compose.gpu.yaml', 'utf8');
  assert.match(config, /network_mode: none/);
  assert.match(config, /ipc: service:gpu-display/);
  assert.match(config, /shm_size: !reset null/);
  assert.match(config, /\/dev\/bpane-render:rw/);
  assert.match(config, /\/dev\/dri:\/dev\/dri:ro/);
  assert.doesNotMatch(config, /device_cgroup_rules/);
  assert.match(config, /cap_drop: \[ALL\]/);
  assert.doesNotMatch(config, /privileged:|network_mode: host|ports:/);
  assert.doesNotMatch(readFileSync('compose.yaml', 'utf8'), /BPANE_GPU_MODE|\/dev\/dri/);
  const discover = readFileSync('scripts/gpu-devices.sh', 'utf8');
  assert.match(discover, /\/dev\/dri\/by-path/);
  assert.match(discover, /renderD\*:v3d/);
  assert.match(discover, /card\*:vc4-drm/);
  const display = readFileSync('runtime/gpu-dummy-start.sh', 'utf8');
  assert.match(display, /bpane-vulkan-probe --listen/);
  assert.match(config, /BPANE_GPU_TAIL: "1"/);
  assert.match(config, /target: gpu-live-display/);
  assert.match(display, /-nolisten tcp/);
  assert.match(display, /_BPANE_X11_INSTANCE/);
  const supervisor = readFileSync('runtime/start.sh', 'utf8');
  assert.match(supervisor, /watch-x11\.sh/);
  assert.match(supervisor, /wait -n/);
});
test('the advertised refresh is a display-only lab setting whose default changes nothing', () => {
  const [browser, display] = readFileSync('compose.gpu.yaml', 'utf8').split('\n  gpu-display:\n');
  assert(browser !== undefined && display !== undefined, 'Expected a gpu-display service in the GPU layer');
  // 60 is the value the driver treats as "report modes as requested".
  assert.match(display, /BPANE_GPU_REFRESH_HZ: \$\{BPANE_GPU_REFRESH_HZ:-60\}/);
  assert.doesNotMatch(browser, /BPANE_GPU_REFRESH_HZ/);
  assert.doesNotMatch(readFileSync('compose.yaml', 'utf8'), /BPANE_GPU_REFRESH_HZ/);
  assert.match(readFileSync('native/gpu-dummy/src/policy.rs', 'utf8'), /pub const NATIVE_REFRESH_HZ: u32 = 60;/);
});
test('hardware readiness rejects silent fallback, lost sandbox and GPU crashes', () => {
  const good = { auxAttributes: { glRenderer: 'ANGLE (Broadcom, V3D 4.2)', sandboxed: true, processCrashCount: 0 },
    featureStatus: { gpu_compositing: 'enabled', rasterization: 'enabled_force' } };
  GpuStatus.validate(good);
  for (const update of [value => { value.auxAttributes.glRenderer = 'llvmpipe'; },
    value => { value.auxAttributes.sandboxed = false; }, value => { value.auxAttributes.processCrashCount = 1; },
    value => { value.featureStatus.gpu_compositing = 'disabled_software'; },
    value => { value.featureStatus.rasterization = 'disabled_software'; }] satisfies ((value: typeof good) => void)[]) {
    const invalid = structuredClone(good); update(invalid); assert.throws(() => GpuStatus.validate(invalid));
  }
  assert.throws(() => GpuStatus.validate(undefined));
});
test('GPU readiness uses only private browser-level SystemInfo and rejects endpoint redirection', async () => {
  const calls: unknown[] = [];
  class Socket extends EventEmitter {
    constructor(url: string) { super(); calls.push(url); queueMicrotask(() => this.emit('open')); }
    send(raw: string) {
      calls.push(JSON.parse(raw));
      queueMicrotask(() => this.emit('message', JSON.stringify({ id: 1, result: { gpu: {
        auxAttributes: { glRenderer: 'V3D', sandboxed: true, processCrashCount: 0 },
        featureStatus: { gpu_compositing: 'enabled', rasterization: 'enabled_force' },
      } } })));
    }
    close() { this.emit('close'); }
    terminate() { this.emit('close'); }
  }
  const response = (endpoint: string) => async () => ({ ok: true, json: async () => ({ webSocketDebuggerUrl: endpoint }) });
  await new GpuStatus(response('ws://127.0.0.1:9222/devtools/browser/test'), Socket).check();
  assert.deepEqual(calls[1], { id: 1, method: 'SystemInfo.getInfo' });
  for (const endpoint of ['ws://example.org:9222/devtools/browser/test', 'ws://127.0.0.1:9222/devtools/page/test',
    'ws://user:pass@127.0.0.1:9222/devtools/browser/test', 'ws://127.0.0.1:9222/devtools/browser/test?token=x']) {
    await assert.rejects(new GpuStatus(response(endpoint), Socket).check(), { code: 'GPU_CDP_ENDPOINT_NOT_PRIVATE' });
  }
  assert.equal(calls.length, 2);
});
test('display readiness drains large xdpyinfo output under pipefail', () => {
  const source = readFileSync('runtime/gpu-dummy-start.sh', 'utf8');
  const condition = source.match(/if (timeout 2 xdpyinfo[^;]+); then ready=1;/)?.[1];
  assert(condition, 'Test must exercise the actual display-readiness command');
  const fixture = (marker: string) => `set -o pipefail
    timeout() { shift; "$@"; }
    xdpyinfo() { awk 'BEGIN { print "${marker}"; for(i=0;i<100000;i++) print "screen visual depth 24"; }'; }
    ${condition}`;
  execFileSync('bash', ['-c', fixture('BPANE-GPU-LEASE')], { timeout: 5000 });
  assert.throws(() => execFileSync('bash', ['-c', fixture('unsupported')], { timeout: 5000 }), error => status(error) === 1);
  // Prove the old early-exit pipeline reproduces the same readiness failure.
  assert.throws(() => execFileSync('bash', ['-c', fixture('BPANE-GPU-LEASE').replace('grep BPANE-GPU-LEASE >/dev/null', 'grep -q BPANE-GPU-LEASE')],
    { timeout: 5000 }), error => status(error) !== 0);
});
// Runs fragments of the real start script against a scripted checker: `statuses` are the
// exit statuses of its successive calls, and every `sleep` is counted instead of waited.
const stallFixture = (statuses: readonly number[], body: string) => `set -euo pipefail
  sleeps=0; log=$(mktemp); trap 'rm -f "$log"' EXIT
  # The script calls the checker in a command substitution, so count calls in a file.
  count() { calls=$(($(wc -l < "$log"))); }
  bpane-gpu-stall-check() {
    local list=(${statuses.join(' ')}) status
    count; status=\${list[calls]:-0}; echo call >> "$log"
    echo "verdict-$status"; return "$status"
  }
  ${body}`;
test('a stalled GPU device parks the display before anything opens it, and is re-checked', () => {
  const source = readFileSync('runtime/gpu-dummy-start.sh', 'utf8');
  const gate = source.match(/(device_stalled\(\) \{[\s\S]+?\n)rm -f \/tmp\/\.X99-lock/)?.[1];
  assert(gate, 'Test must exercise the actual start-up gate');
  assert(source.indexOf(gate) < source.indexOf('/usr/lib/xorg/Xorg'), 'The gate must precede the first device client');
  const run = (statuses: readonly number[], tail: string) => execFileSync('bash', ['-c', stallFixture(statuses,
    `sleep() { sleeps=$((sleeps + 1)); }\n${gate}\n${tail}`)], { encoding: 'utf8', timeout: 5000, stdio: ['ignore', 'pipe', 'pipe'] });
  const started = 'count; echo "started calls=$calls sleeps=$sleeps"';
  assert.equal(run([0], started), 'started calls=1 sleeps=0\n');
  // Stalled for three checks, then clear: parked for exactly those rounds.
  assert.equal(run([3, 3, 3, 0], started), 'started calls=4 sleeps=3\n');
  // A failing, misused or absent checker is "no evidence", never a reason to park.
  for (const other of [1, 64, 127]) assert.equal(run([other], started), 'started calls=1 sleeps=0\n');
  // 25 parked rounds announce the state twice (rounds 0 and 20), not every 30 seconds.
  const parked = execFileSync('bash', ['-c', `exec 2>&1\n${stallFixture(Array<number>(25).fill(3),
    `sleep() { sleeps=$((sleeps + 1)); }\n${gate}`)}`], { encoding: 'utf8', timeout: 5000 });
  assert.equal(parked.match(/Reboot the host to recover/g)?.length, 2);
  assert.equal(parked.match(/^verdict-3$/gm)?.length, 2);
});
test('a running display closes only after two consecutive stall observations', () => {
  const source = readFileSync('runtime/gpu-dummy-start.sh', 'utf8');
  const stalled = source.match(/device_stalled\(\) \{[\s\S]+?\n\}\n/)?.[0];
  const watch = source.match(/watch_device\(\) \{[\s\S]+?\n\}\n/)?.[0];
  assert(stalled && watch, 'Test must exercise the actual device loop');
  assert.match(source, /wait -n "\$display_pid" "\$encoder_pid" "\$watch_pid" "\$device_watch_pid"/);
  const run = (statuses: readonly number[]) => execFileSync('bash', ['-c', stallFixture(statuses,
    `sleep() { sleeps=$((sleeps + 1)); [ "$sleeps" -le ${statuses.length} ]; }
    ${stalled}${watch}
    status=0; watch_device 2>/dev/null || status=$?; count; echo "status=$status calls=$calls"`)],
    { encoding: 'utf8', timeout: 5000 });
  assert.equal(run([0, 3, 0, 3, 0]), 'status=0 calls=5\n');
  assert.equal(run([0, 3, 3, 0, 0]), 'status=1 calls=3\n');
});
