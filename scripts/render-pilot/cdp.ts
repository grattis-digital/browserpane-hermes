import assert from 'node:assert/strict';
import { RenderFixture } from './fixture.ts';
import { StockFixture } from './stock-fixture.ts';
import { HeavyFixture } from './heavy-fixture.ts';
import { PageContent } from './page-content.ts';
import { PageFixture } from './page-fixture.ts';
import { VideoFixture } from './video-fixture.ts';
import { PilotTab } from './single-tab.ts';

// Task JSON and CDP replies are untrusted: any field of a non-nullish value can be read as unknown.
type Fields = Readonly<Record<string, unknown>>;
type Waiter = { readonly resolve: (value: unknown) => void; readonly reject: (reason: Error) => void; readonly timer: NodeJS.Timeout };
const readable = (value: unknown): value is Fields => value !== null && value !== undefined;
const fields = (value: unknown): Fields => { assert(readable(value), 'Malformed CDP value'); return value; };

assert.equal(process.env.BPANE_PIPELINE_TEST, '1');
const task = fields(JSON.parse(process.argv[2] ?? ''));
assert.equal(task.token, process.env.BPANE_RENDER_PILOT);
assert(typeof task.op === 'string' && ['install','inspect','gpu'].includes(task.op));
const endpoint = fields(await fetch('http://127.0.0.1:9222/json/version', { signal: AbortSignal.timeout(3000) }).then(r => r.json()));
const socket = new WebSocket(String(endpoint.webSocketDebuggerUrl));
let sequence = 0;
const pending = new Map<unknown, Waiter>(); // Looked up by the untrusted reply ID.
const call = (method: string, params: Fields = {}, sessionId?: string): Promise<unknown> => new Promise((resolve, reject) => {
  const id = ++sequence;
  const timer = setTimeout(() => { pending.delete(id); reject(new Error('CDP deadline: ' + method)); }, 8000);
  pending.set(id, { resolve, reject, timer });
  socket.send(JSON.stringify({ id, method, params, ...(sessionId ? {sessionId} : {}) }));
});
socket.addEventListener('message', event => {
  const message = fields(JSON.parse(event.data)), waiter = pending.get(message.id);
  if (!waiter) return;
  pending.delete(message.id); clearTimeout(waiter.timer);
  if (message.error) waiter.reject(new Error('CDP operation rejected'));
  else waiter.resolve(message.result);
});
try {
  await new Promise<void>((resolve,reject) => {
    const timer = setTimeout(() => reject(new Error('CDP connect deadline')), 3000);
    socket.addEventListener('open', () => { clearTimeout(timer); resolve(); }, { once: true });
    socket.addEventListener('error', () => { clearTimeout(timer); reject(new Error('CDP connect failed')); }, { once: true });
  });
  const tabState = PilotTab.inspect(fields(await call('Target.getTargets')).targetInfos);
  let result: Fields | undefined;
  if (task.op === 'gpu') {
    const gpu = fields(fields(await call('SystemInfo.getInfo')).gpu), aux = fields(gpu.auxAttributes);
    result = { features: gpu.featureStatus, aux: {
      glRenderer: aux.glRenderer, sandboxed: aux.sandboxed,
      processCrashCount: aux.processCrashCount } };
  } else {
    const { sessionId } = fields(await call('Target.attachToTarget', { targetId: tabState.targetId, flatten: true }));
    assert(typeof sessionId === 'string', 'Missing CDP session');
    const fn = task.op === 'install' ? RenderFixture.install : RenderFixture.inspect;
    const reply = fields(await call('Runtime.evaluate', { expression: `(${fn})(${JSON.stringify({token:task.token})})`, returnByValue: true }, sessionId));
    assert(!reply.exceptionDetails, 'Fixture rejected operation');
    const value = fields(reply.result).value;
    result = readable(value) ? value : undefined; // Spreading a missing value adds nothing.
    if (task.op === 'install' && process.env.BPANE_STOCK_GPU_WORKLOADS === '1') {
      const stock = fields(await call('Runtime.evaluate', { expression: `(${StockFixture.install})(${JSON.stringify({ token: task.token })})`, returnByValue: true }, sessionId));
      assert(!stock.exceptionDetails && fields(stock.result).value === true, 'Stock fixture rejected install');
    }
    if (task.op === 'install' && process.env.BPANE_HEAVY_WORKLOADS === '1') {
      const heavy = fields(await call('Runtime.evaluate', { expression: `(${HeavyFixture.install})(${JSON.stringify({ token: task.token })})`, returnByValue: true }, sessionId));
      assert(!heavy.exceptionDetails && fields(heavy.result).value === true, 'Heavy fixture rejected install');
      // The page workloads share the opt-in; they add no state to an inspection until their first key.
      for (const install of [PageContent.install, PageFixture.install]) {
        const paged = fields(await call('Runtime.evaluate', { expression: `(${install})(${JSON.stringify({ token: task.token })})`, returnByValue: true }, sessionId));
        assert(!paged.exceptionDetails && fields(paged.result).value === true, 'Page fixture rejected install');
      }
    }
    if (task.op === 'install' && process.env.BPANE_VIDEO_WORKLOAD === '1') {
      const video = fields(await call('Runtime.evaluate', { expression: `(${VideoFixture.install})(${JSON.stringify({ token: task.token })})`, returnByValue: true }, sessionId));
      assert(!video.exceptionDetails && fields(video.result).value === true, 'Video fixture rejected install');
    }
    if (task.op === 'install') await call('Page.bringToFront', {}, sessionId);
  }
  console.log(JSON.stringify({ ...result, tabState }));
} finally {
  for (const waiter of pending.values()) clearTimeout(waiter.timer);
  socket.close(); // Disconnect only; never Browser.close.
}
