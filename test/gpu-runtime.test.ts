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
  const flags = ['--disable-gpu', '--disable-gpu-compositing', '--use-gl=swiftshader', '--ozone-platform=x11', '--num-raster-threads=1', '--restore-last-session'];
  assert.deepEqual(args('v3d', 'gpu-dummy', flags), ['--ozone-platform=x11', '--num-raster-threads=1', '--restore-last-session',
    '--use-gl=angle', '--use-angle=gles-egl', '--enable-gpu-rasterization', '--disable-gpu-vsync']);
  for (const [mode, backend, options] of [['v3d', 'dummy', []], ['typo', 'gpu-dummy', []],
    ['v3d', 'gpu-dummy', ['--no-sandbox']], ['v3d', 'gpu-dummy', ['--no-sandbox=true']],
    ['v3d', 'gpu-dummy', ['--disable-gpu-sandbox']], ['v3d', 'gpu-dummy', ['--disable-gpu-sandbox=true']]] satisfies Parameters<typeof args>[]) {
    assert.throws(() => args(mode, backend, options), error => status(error) === 64);
  }
});
test('present pacing is an explicit opt-in that only removes the vsync-disabling flag', () => {
  const paced = (pacing: string, mode: string, backend: string, flags: readonly string[]) => execFileSync('bash', ['-c',
    'source "$1"; mode=$2; shift 2; bpane_chromium_args "$mode" "$@" || exit $?; printf "%s\\0" "${BPANE_CHROMIUM_ARGS[@]}"',
    'gpu-test', wrapper, mode, ...flags], { encoding: 'utf8', env: { ...process.env,
    BPANE_GPU_PRESENT_PACING: pacing, BPANE_X11_BACKEND: backend } }).split('\0').filter(Boolean);
  const flags = ['--disable-gpu', '--ozone-platform=x11', '--disable-gpu-vsync', '--disable-gpu-vsync=1', 'about:blank'];
  const graphics = ['--use-gl=angle', '--use-angle=gles-egl', '--enable-gpu-rasterization'];
  // 0 is exactly the unset behaviour, including a caller's own copy of the flag.
  assert.deepEqual(paced('0', 'v3d', 'gpu-dummy', flags), args('v3d', 'gpu-dummy', flags));
  assert.deepEqual(paced('0', 'v3d', 'gpu-dummy', flags), [...flags.slice(1), ...graphics, '--disable-gpu-vsync']);
  assert.deepEqual(paced('0', 'cpu', 'dummy', flags), flags);
  assert.deepEqual(paced('1', 'v3d', 'gpu-dummy', flags), ['--ozone-platform=x11', 'about:blank', ...graphics]);
  for (const [pacing, mode, backend] of [['1', 'cpu', 'dummy'], ['1', 'cpu', 'gpu-dummy'], ['1', 'v3d', 'dummy'],
    ['', 'v3d', 'gpu-dummy'], ['true', 'v3d', 'gpu-dummy'], ['2', 'v3d', 'gpu-dummy'], ['2', 'cpu', 'dummy']] satisfies [string, string, string][]) {
    assert.throws(() => paced(pacing, mode, backend, []), error => status(error) === 64, `${pacing} ${mode} ${backend}`);
  }
  const gate = readFileSync('server/check-gpu.ts', 'utf8');
  assert.match(gate, /BPANE_GPU_PRESENT_PACING \?\? '0'/);
  assert.match(gate, /require\(\['0', '1'\]\.includes\(pacing\), 'GPU_PRESENT_PACING_INVALID'\)/);
  assert.match(gate, /requireVsync: pacing === '1'/);
  // One host variable reaches both halves and defaults to off; only the display has a hold time.
  const [browser, display] = readFileSync('compose.gpu.yaml', 'utf8').split('\n  gpu-display:\n');
  assert(browser !== undefined && display !== undefined, 'Expected a gpu-display service in the GPU layer');
  for (const service of [browser, display]) assert.match(service, /BPANE_GPU_PRESENT_PACING: \$\{BPANE_GPU_PRESENT_PACING:-0\}/);
  assert.match(display, /BPANE_GPU_PRESENT_HOLD_MS: \$\{BPANE_GPU_PRESENT_HOLD_MS:-100\}/);
  assert.doesNotMatch(browser, /BPANE_GPU_PRESENT_HOLD_MS/);
  assert.doesNotMatch(readFileSync('compose.yaml', 'utf8'), /BPANE_GPU_PRESENT/);
});
test('with present pacing the gate rejects a browser that still reports the vsync-disabling flag', async () => {
  const fake = (commandLine: unknown) => class extends EventEmitter {
    constructor() { super(); queueMicrotask(() => this.emit('open')); }
    send() {
      queueMicrotask(() => this.emit('message', JSON.stringify({ id: 1, result: { commandLine, gpu: {
        auxAttributes: { glRenderer: 'V3D', sandboxed: true, processCrashCount: 0 },
        featureStatus: { gpu_compositing: 'enabled', rasterization: 'enabled_force' },
      } } })));
    }
    close() { this.emit('close'); }
    terminate() { this.emit('close'); }
  };
  const response = async () => ({ ok: true, json: async () => ({ webSocketDebuggerUrl: 'ws://127.0.0.1:9222/devtools/browser/test' }) });
  const check = (commandLine: unknown, requireVsync: boolean) => new GpuStatus(response, fake(commandLine)).check({ requireVsync });
  for (const line of ['/usr/lib/chromium/chromium --use-angle=gles-egl --disable-gpu-vsync about:blank',
    '--disable-gpu-vsync', 'chromium --disable-gpu-vsync=1 --ozone-platform=x11']) {
    await assert.rejects(check(line, true), { code: 'GPU_VSYNC_DISABLED' });
    await check(line, false);
  }
  // No positive evidence: a different flag, no reported command line, or a non-string.
  for (const line of ['chromium --use-angle=gles-egl about:blank', 'chromium --disable-gpu-vsync-extra', '', undefined, 7]) {
    await check(line, true);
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
test('the capture worker stage list is a display-only setting that defaults to the lean stages', () => {
  const [browser, display] = readFileSync('compose.gpu.yaml', 'utf8').split('\n  gpu-display:\n');
  assert(browser !== undefined && display !== undefined, 'Expected a gpu-display service in the GPU layer');
  assert.match(display, /BPANE_GPU_TAIL_VARIANT: \$\{BPANE_GPU_TAIL_VARIANT:-lean\}/);
  assert.doesNotMatch(browser, /BPANE_GPU_TAIL_VARIANT/);
  assert.doesNotMatch(readFileSync('compose.yaml', 'utf8'), /BPANE_GPU_TAIL_VARIANT/);
  assert.match(display, /BPANE_GPU_KEEP_WARM_MS: \$\{BPANE_GPU_KEEP_WARM_MS:-0\}/);
  assert.doesNotMatch(browser, /BPANE_GPU_KEEP_WARM_MS/);
  // The worker refuses an unknown name instead of falling back.
  assert.match(readFileSync('native/vulkan-lease/src/live/main.rs', 'utf8'), /BPANE_GPU_TAIL_VARIANT/);
});
test('the tile spacing beside a video region is a display-only lab setting that defaults to the ordinary spacing', () => {
  const [browser, display] = readFileSync('compose.gpu.yaml', 'utf8').split('\n  gpu-display:\n');
  assert(browser !== undefined && display !== undefined, 'Expected a gpu-display service in the GPU layer');
  assert.match(display, /BPANE_GPU_VIDEO_TILE_SPACING_MS: \$\{BPANE_GPU_VIDEO_TILE_SPACING_MS:-16\}/);
  assert.doesNotMatch(browser, /BPANE_GPU_VIDEO_TILE_SPACING_MS/);
  assert.doesNotMatch(readFileSync('compose.yaml', 'utf8'), /BPANE_GPU_VIDEO_TILE_SPACING_MS/);
  const worker = readFileSync('native/vulkan-lease/src/live/main.rs', 'utf8');
  assert.match(worker, /const CAPTURE_SPACING_MS: f64 = 16\.0;/);
  assert.match(worker, /var_os\("BPANE_GPU_VIDEO_TILE_SPACING_MS"\)/);
});
test('video accounting is off by default on both ends and the hint hold is a browser-only lab setting', () => {
  const [browser, display] = readFileSync('compose.gpu.yaml', 'utf8').split('\n  gpu-display:\n');
  assert(browser !== undefined && display !== undefined, 'Expected a gpu-display service in the GPU layer');
  assert.match(display, /BPANE_VIDEO_STATS: \$\{BPANE_VIDEO_STATS:-0\}/);
  const base = readFileSync('compose.yaml', 'utf8');
  assert.match(base, /BPANE_VIDEO_STATS: \$\{BPANE_VIDEO_STATS:-0\}/);
  assert.match(base, /BPANE_CDP_HINT_HOLD_MS: \$\{BPANE_CDP_HINT_HOLD_MS:-0\}/);
  assert.doesNotMatch(display, /BPANE_CDP_HINT_HOLD_MS/);
  // Only the exact value 1 turns the lines on, in the worker and in the host.
  assert.match(readFileSync('native/vulkan-lease/src/live/video_gate.rs', 'utf8'), /var_os\("BPANE_VIDEO_STATS"\)\.is_some_and\(\|value\| value == "1"\)/);
});
test('the acknowledgement window is a display-only lab setting that defaults to one batch in flight', () => {
  const [browser, display] = readFileSync('compose.gpu.yaml', 'utf8').split('\n  gpu-display:\n');
  assert(browser !== undefined && display !== undefined, 'Expected a gpu-display service in the GPU layer');
  assert.match(display, /BPANE_GPU_ACK_WINDOW: \$\{BPANE_GPU_ACK_WINDOW:-1\}/);
  assert.doesNotMatch(browser, /BPANE_GPU_ACK_WINDOW/);
  assert.doesNotMatch(readFileSync('compose.yaml', 'utf8'), /BPANE_GPU_ACK_WINDOW/);
  // The worker reads it, treats an unset value as one, and accepts exactly 1 to 4.
  const worker = readFileSync('native/vulkan-lease/src/live/main.rs', 'utf8');
  assert.match(worker, /var_os\("BPANE_GPU_ACK_WINDOW"\) \{\n\s+None => 1,\n\s+Some\(value\) => require_some!\(/);
  const flight = readFileSync('native/vulkan-lease/src/live/flight.rs', 'utf8');
  assert.match(flight, /match value \{\n\s+"1" => Some\(1\),\n\s+"2" => Some\(2\),\n\s+"3" => Some\(3\),\n\s+"4" => Some\(4\),\n\s+_ => None,\n\s+\}/);
  assert.match(flight, /pub\(crate\) const WINDOW_MAX: usize = 4;/);
  // The viewer remembers as many batches in flight as the worker may send:
  // it forgets the oldest beyond that, which the worker would see as a gap.
  const viewer = readFileSync('upstream/code/web/bpane-client/js/render/gpu-frame-ack.ts', 'utf8');
  assert.match(viewer, /^const MAX_PENDING = 4;$/m);
  // The worker holds at most two of the largest batches (2 x 515 messages) in
  // flight; the gateway's reliable queue is sized for that and room besides.
  assert.match(flight, /const MESSAGE_BUDGET: u32 = 2 \* \(MOST_TILES \+ BATCH_FRAMING\);/);
  const lanes = readFileSync('upstream/code/apps/bpane-gateway/src/transport/egress_lanes.rs', 'utf8');
  assert.match(lanes, /const RELIABLE_PACKETS: usize = 2048;/);
  assert.match(lanes, /const GPU_TILE_BATCH_MESSAGES: usize = 515;/);
  // The pilot passes it to the display container only.
  const owner = readFileSync('scripts/render-pilot/owner.py', 'utf8');
  assert.equal(owner.match(/BPANE_GPU_ACK_WINDOW/g)?.length, 1);
});
test('the tile history is a display-only lab setting that is off by default', () => {
  const [browser, display] = readFileSync('compose.gpu.yaml', 'utf8').split('\n  gpu-display:\n');
  assert(browser !== undefined && display !== undefined, 'Expected a gpu-display service in the GPU layer');
  assert.match(display, /BPANE_GPU_TILE_HISTORY: \$\{BPANE_GPU_TILE_HISTORY:-0\}/);
  assert.doesNotMatch(browser, /BPANE_GPU_TILE_HISTORY/);
  assert.doesNotMatch(readFileSync('compose.yaml', 'utf8'), /BPANE_GPU_TILE_HISTORY/);
  // The worker reads it, treats an unset value as off, and accepts exactly 0 and 1.
  const worker = readFileSync('native/vulkan-lease/src/live/main.rs', 'utf8');
  assert.match(worker, /var_os\("BPANE_GPU_TILE_HISTORY"\)/);
  assert.match(worker, /match value \{\n\s+None \| Some\("0"\) => Some\(false\),\n\s+Some\("1"\) => Some\(true\),\n\s+Some\(_\) => None,\n\s+\}/);
  // Without it the programs take the paths they always took and no atlas is allocated.
  const tail = readFileSync('native/vulkan-lease/src/tail/mod.rs', 'utf8');
  assert.match(tail, /history: history\.then\(Ledger::new\)/);
  assert.match(readFileSync('native/vulkan-lease/shaders/tail-common.glsl', 'utf8'), /bool remembers\(\) \{ return \(p\.flags&32u\)!=0u; \}/);
  // The sender's account of the viewer's cache names the viewer's own limit.
  const history = readFileSync('native/vulkan-lease/src/tail/history.rs', 'utf8');
  assert.match(history, /const VIEWER_CACHE_ENTRIES: u32 = 8192;/);
  assert.match(history, /assert!\(2 \* REACH \+ CAPACITY < VIEWER_CACHE_ENTRIES\)/);
  // The pilot passes it to the display container only.
  const owner = readFileSync('scripts/render-pilot/owner.py', 'utf8');
  assert.equal(owner.match(/BPANE_GPU_TILE_HISTORY/g)?.length, 1);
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
test('the GPU display takes the key numbering the browser side sends before the browser may read it', () => {
  const start = readFileSync('runtime/gpu-dummy-start.sh', 'utf8');
  const step = start.indexOf('bash /app/gpu-keymap.sh');
  assert(step > start.indexOf('GPU lease display did not become ready'), 'The key map needs a ready display');
  assert(step < start.indexOf('-set _BPANE_X11_INSTANCE'), 'The browser starts once the instance marker is set');
  assert.match(readFileSync('Dockerfile.gpu-dummy', 'utf8'), /^COPY runtime\/gpu-keymap\.sh \/app\/gpu-keymap\.sh$/m);
  // The real step against a scripted X server whose key map is `keys`.
  const run = (keys: readonly string[]) => execFileSync('bash', ['-c',
    'setxkbmap() { echo "setxkbmap $*"; }; xmodmap() { printf "%s\\n" "$MAP"; }; source runtime/gpu-keymap.sh'],
  { encoding: 'utf8', timeout: 5000, stdio: ['ignore', 'pipe', 'pipe'], env: { ...process.env, MAP: keys.join('\n') } });
  const evdev = ['keycode  98 = Katakana NoSymbol Katakana', 'keycode 105 = Control_R NoSymbol Control_R',
    'keycode 108 = Alt_R Meta_R Alt_R Meta_R', 'keycode 111 = Up NoSymbol Up', 'keycode 119 = Delete NoSymbol Delete',
    'keycode 133 = Super_L NoSymbol Super_L'];
  assert.equal(run(evdev), 'setxkbmap -rules evdev -model pc105 -layout us\n');
  // The numbering a device-less Xorg starts with: the Up arrow on 98, and 111 the Print key.
  const older = ['keycode  98 = Up NoSymbol Up', 'keycode 105 = Next NoSymbol Next', 'keycode 108 = KP_Enter NoSymbol KP_Enter',
    'keycode 111 = Print Sys_Req Print Sys_Req', 'keycode 119 =', 'keycode 133 ='];
  assert.throws(() => run(older), error => status(error) === 1 && String((error as { stderr?: unknown }).stderr).includes('no keycode 111 = Up'));
  // Every group of keys that differs is looked at, not only the arrows.
  for (const missing of evdev.slice(1)) assert.throws(() => run(evdev.filter(key => key !== missing)), error => status(error) === 1);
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
