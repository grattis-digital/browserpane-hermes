import test from 'node:test';
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { readFile } from 'node:fs/promises';

const wrapper = 'runtime/chromium-wrapper.sh';
const keepRunning = ['--disable-background-timer-throttling', '--disable-renderer-backgrounding'];
const status = (error: unknown): unknown => typeof error === 'object' && error !== null && 'status' in error ? error.status : undefined;
const args = (background: string | undefined, mode: string, backend: string, flags: readonly string[]) => {
  const env: NodeJS.ProcessEnv = { ...process.env, BPANE_X11_BACKEND: backend };
  delete env.BPANE_BACKGROUND_TABS;
  if (background !== undefined) env.BPANE_BACKGROUND_TABS = background;
  return execFileSync('bash', ['-c',
    'source "$1"; mode=$2; shift 2; bpane_chromium_args "$mode" "$@" || exit $?; printf "%s\\0" "${BPANE_CHROMIUM_ARGS[@]}"',
    'background-test', wrapper, mode, ...flags], { encoding: 'utf8', env }).split('\0').filter(Boolean);
};

test('throttle removes only the two flags that keep hidden tabs running, in every graphics mode', () => {
  const flags = ['--no-first-run', ...keepRunning, '--disable-gpu', '--ozone-platform=x11', 'about:blank'];
  for (const background of [undefined, 'throttle']) {
    assert.deepEqual(args(background, 'cpu', 'dummy', flags), ['--no-first-run', '--disable-gpu', '--ozone-platform=x11', 'about:blank']);
    const v3d = args(background, 'v3d', 'gpu-dummy', flags);
    assert.deepEqual(v3d.filter(flag => keepRunning.includes(flag)), []);
    assert.deepEqual(v3d, args('run', 'v3d', 'gpu-dummy', flags).filter(flag => !keepRunning.includes(flag)));
  }
  assert.deepEqual(args('throttle', 'cpu', 'dummy', []), []);
});

test('run keeps every flag, and an unknown value fails before Chromium starts', () => {
  const flags = ['--no-first-run', ...keepRunning, '--disable-gpu'];
  assert.deepEqual(args('run', 'cpu', 'dummy', flags), flags);
  // An empty value is the unset default, as for the wrapper's other settings.
  assert.deepEqual(args('', 'cpu', 'dummy', flags), args(undefined, 'cpu', 'dummy', flags));
  for (const value of ['off', 'Throttle', 'run ']) {
    assert.throws(() => args(value, 'cpu', 'dummy', flags), error => status(error) === 64, value);
  }
});

test('the wrapper, the compact engine and Compose share one default', async () => {
  const shell = await readFile('runtime/chromium-wrapper.sh', 'utf8');
  const engine = await readFile('server/compact/main.ts', 'utf8');
  const compose = await readFile('compose.yaml', 'utf8');
  assert.match(shell, /background=\$\{BPANE_BACKGROUND_TABS:-throttle\}/);
  assert.match(engine, /process\.env\.BPANE_BACKGROUND_TABS \|\| 'throttle'/);
  assert.match(compose, /BPANE_BACKGROUND_TABS: \$\{BPANE_BACKGROUND_TABS:-throttle\}/);
});
