import test from 'node:test';
import assert from 'node:assert/strict';
import { EventEmitter } from 'node:events';
import { clearTimeout as cancelTimer, setTimeout as startTimer } from 'node:timers';
import { GpuStatus } from '../server/gpu-status.ts';
import { GpuStatusError } from '../server/gpu-status-error.ts';

const good = () => ({ auxAttributes: { glRenderer: 'V3D', sandboxed: true, processCrashCount: 0 },
  featureStatus: { gpu_compositing: 'enabled', rasterization: 'enabled' } });
// The one hand-off of the synthetic sockets: each implements only the WebSocket members that its scenario reaches,
// and null stands for the socket class of a scenario that fails before any socket is constructed.
const socketClass = (fake: (new (...args: never[]) => EventEmitter) | null) => fake as unknown as ConstructorParameters<typeof GpuStatus>[1];
const metadata = async () => ({ ok: true, json: async () => ({ webSocketDebuggerUrl: 'ws://127.0.0.1:9222/devtools/browser/test' }) });

test('GPU readiness classifies fallback, crash and sandbox independently without raw data', () => {
  for (const [change, code] of [
    [gpu => { gpu.auxAttributes.glRenderer = 'SECRET software'; }, 'GPU_RENDERER_MISMATCH'],
    [gpu => { gpu.auxAttributes.sandboxed = false; }, 'GPU_SANDBOX_INACTIVE'],
    [gpu => { gpu.auxAttributes.processCrashCount = 2; }, 'GPU_PROCESS_CRASHED'],
    [gpu => { gpu.featureStatus.rasterization = 'disabled'; }, 'GPU_RASTERIZATION_DISABLED'],
    [gpu => { gpu.featureStatus.gpu_compositing = 'disabled'; }, 'GPU_COMPOSITING_DISABLED'],
  ] satisfies [(gpu: ReturnType<typeof good>) => void, string][]) {
    const gpu = good(); change(gpu);
    assert.throws(() => GpuStatus.validate(gpu), { code, message: code });
  }
  assert.equal(GpuStatusError.code(new Error('SECRET')), 'GPU_CHECK_FAILED');
  assert.equal(GpuStatusError.code({ code: 'SECRET' }), 'GPU_CHECK_FAILED');
});

test('HTTP timeout and metadata/network failure have distinct bounded codes', async () => {
  for (const [fetch, code] of [
    [async () => { throw Object.assign(new Error('SECRET'), { name: 'TimeoutError' }); }, 'GPU_CDP_HTTP_TIMEOUT'],
    [async () => { throw new Error('SECRET'); }, 'GPU_CDP_HTTP_UNAVAILABLE'],
    [async () => ({ ok: false, json: async () => ({}) }), 'GPU_CDP_HTTP_STATUS'],
    [async () => ({ ok: true, json: async () => { throw new Error('SECRET'); } }), 'GPU_CDP_METADATA_INVALID'],
  ] satisfies [ConstructorParameters<typeof GpuStatus>[0], string][]) await assert.rejects(new GpuStatus(fetch, socketClass(null)).check(), { code, message: code });
});

test('CDP query timeout is not classified as a GPU crash and closes its socket', async () => {
  const calls: string[] = [];
  class Socket extends EventEmitter {
    close() { calls.push('close'); this.emit('close'); }
    terminate() { calls.push('terminate'); }
  }
  // GpuStatus types its timer handle as a Node timer, so the synthetic handle is a real timer that never runs.
  const handle = startTimer(() => {}, 0); cancelTimer(handle);
  const timers = { setTimeout: (callback: () => void, ms: number) => { assert.equal(ms, 2500); queueMicrotask(callback); return handle; },
    clearTimeout: (id: unknown) => { assert.equal(id, handle); calls.push('clear'); } };
  await assert.rejects(new GpuStatus(metadata, socketClass(Socket), timers).check(), { code: 'GPU_CDP_QUERY_TIMEOUT' });
  assert.deepEqual(calls, ['clear', 'close', 'terminate']);
});

test('CDP rejection and malformed replies preserve distinct reasons and omit server messages', async () => {
  for (const [raw, code] of [['not JSON SECRET', 'GPU_CDP_RESPONSE_INVALID'],
    [JSON.stringify({ id: 1, error: { message: 'SECRET' } }), 'GPU_CDP_QUERY_REJECTED']]) {
    class Socket extends EventEmitter {
      constructor() { super(); queueMicrotask(() => this.emit('open')); }
      send() { queueMicrotask(() => this.emit('message', raw)); }
      close() { this.emit('close'); }
    }
    await assert.rejects(new GpuStatus(metadata, socketClass(Socket)).check(), { code, message: code });
  }
});
