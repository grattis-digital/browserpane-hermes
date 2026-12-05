import assert from 'node:assert/strict';
import { writeFile } from 'node:fs/promises';
import { DiagnosticCdp } from './diagnostic-cdp.ts';
import { summarizeNativeDamage } from './native-damage-summary.ts';
import { XDamageObserver } from './xdamage-observer.ts';

// Deliberately finite diagnostic, not a production source of capture authority.
const token = process.argv[2] ?? '';
assert.equal(token, process.env.BPANE_RENDER_PILOT);
assert.match(token, /^[a-f0-9-]{36}$/);
const cdp = await DiagnosticCdp.connect();
let tracing = false, completionTimer: NodeJS.Timeout | undefined, observer: XDamageObserver | undefined;
try {
  const { targetInfos } = DiagnosticCdp.fields(await cdp.call('Target.getTargets'));
  const pages = DiagnosticCdp.list(targetInfos).map(DiagnosticCdp.fields).filter(target => target.type === 'page');
  assert.equal(pages.length, 1); assert.equal(pages[0]?.url, 'about:blank');
  const { sessionId } = DiagnosticCdp.fields(await cdp.call('Target.attachToTarget', { targetId: pages[0]?.targetId, flatten: true }));
  assert(typeof sessionId === 'string', 'Missing diagnostic CDP session');
  const state = DiagnosticCdp.fields(DiagnosticCdp.fields(DiagnosticCdp.fields(await cdp.call('Runtime.evaluate', { expression:
    '({token:window.__renderPilot?.token,visible:document.visibilityState,focused:document.hasFocus(),sequence:window.__renderPilot?.sequence})',
    returnByValue: true }, sessionId)).result).value);
  assert.equal(state.token, token);
  assert.equal(state.visible, 'visible'); assert(state.focused);
  const version = await cdp.call('Browser.getVersion');
  const info = await cdp.call('SystemInfo.getInfo');
  let layerPaintCount = 0, layerTreeCount = 0;
  cdp.on('LayerTree.layerPainted', () => { assert(++layerPaintCount <= 512, 'Layer paint bound'); });
  cdp.on('LayerTree.layerTreeDidChange', () => { assert(++layerTreeCount <= 64, 'Layer tree bound'); });
  await cdp.call('LayerTree.enable', {}, sessionId);
  const completed = new Promise((resolve, reject) => {
    completionTimer = setTimeout(() => reject(new Error('Trace completion deadline')), 20000);
    cdp.on('Tracing.tracingComplete', params => { clearTimeout(completionTimer); resolve(params); });
  });
  // Attach a rejection observer immediately; the awaited result still fails below.
  completed.catch(() => {});
  if (process.env.BPANE_CUSTOM_DAMAGE !== undefined) observer = await XDamageObserver.start(token);
  await cdp.call('Tracing.start', { transferMode: 'ReturnAsStream', streamFormat: 'json',
    traceConfig: { recordMode: 'recordUntilFull', traceBufferSizeInKb: 8192,
      includedCategories: ['viz', 'cc', 'gpu', 'gpu.angle', 'disabled-by-default-viz.quads'] } });
  tracing = true;
  const inputs = ['a', 'a', 'a', 's', 'd', 'u'];
  for (const key of inputs) {
    const args = { key, code: 'Key' + key.toUpperCase(), windowsVirtualKeyCode: key.toUpperCase().charCodeAt(0) };
    await cdp.call('Input.dispatchKeyEvent', { ...args, type: 'keyDown', text: key }, sessionId);
    await cdp.call('Input.dispatchKeyEvent', { ...args, type: 'keyUp' }, sessionId);
    await new Promise(resolve => setTimeout(resolve, 200));
  }
  const after = DiagnosticCdp.fields(await cdp.call('Runtime.evaluate', { expression: 'window.__renderPilot.sequence', returnByValue: true }, sessionId));
  assert(typeof state.sequence === 'number', 'Missing fixture sequence');
  assert.equal(DiagnosticCdp.fields(after.result).value, state.sequence + inputs.length);
  await cdp.call('Tracing.end'); tracing = false;
  const xdamage = observer ? await observer.finish() : undefined;
  observer = undefined;
  const result = DiagnosticCdp.fields(await completed);
  assert(!result.dataLossOccurred, 'Trace buffer lost events');
  assert.equal(typeof result.stream, 'string');
  const chunks: Buffer[] = []; let bytes = 0;
  try {
    for (let reads = 0; ; reads++) {
      assert(reads < 1024, 'Trace chunk bound');
      const chunk = DiagnosticCdp.fields(await cdp.call('IO.read', { handle: result.stream, size: 65536 }));
      assert(typeof chunk.data === 'string', 'Trace chunk type');
      const buffer = Buffer.from(chunk.data, chunk.base64Encoded ? 'base64' : 'utf8');
      bytes += buffer.length; assert(bytes <= 32 * 1024 * 1024, 'Trace byte bound');
      chunks.push(buffer);
      if (chunk.eof) break;
    }
  } finally { await cdp.call('IO.close', { handle: result.stream }); }
  const trace = Buffer.concat(chunks);
  const events = DiagnosticCdp.fields(JSON.parse(trace.toString())).traceEvents;
  assert(Array.isArray(events) && events.length > 0 && events.length <= 200000);
  // Only synthetic test content. Raw trace remains private and never enters Git.
  const path = '/tmp/bpane/native-damage-' + token + '.json';
  await writeFile(path, trace, { flag: 'wx', mode: 0o600 });
  const summary = summarizeNativeDamage(events);
  const gpu = DiagnosticCdp.fields(DiagnosticCdp.fields(info).gpu);
  console.log(JSON.stringify({ path, bytes, events: events.length, version: DiagnosticCdp.fields(version).product,
    driverBugWorkarounds: gpu.driverBugWorkarounds, aux: gpu.auxAttributes,
    summary, xdamage, layerPaintCount, layerTreeCount,
    scope: 'Finite synthetic diagnostic; not input latency or production capture metadata' }));
} finally {
  try {
    if (tracing) await cdp.call('Tracing.end').catch(() => {});
    if (observer) await observer.close();
  } finally { clearTimeout(completionTimer); cdp.close(); }
}
