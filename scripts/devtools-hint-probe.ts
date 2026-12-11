import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { createServer } from 'node:http';
import type { AddressInfo } from 'node:net';
import { DiagnosticCdp } from './render-pilot/diagnostic-cdp.ts';
import { DevtoolsHintSummary, type FrameMark, type ScrollHint, type WheelStep } from './devtools-hint-summary.ts';

// Finite diagnostic for a disposable pipeline-probe container (see docs/BPH_00010_REMOTING_ARCHITECTURE_PLAN.md):
// which page information a stock Chromium delivers live. Synthetic page on loopback only; prints bounded counts
// and timings, never page content. It opens and closes its own tab and never touches a saved profile.
const BINDING = '__bpaneHintProbe';
const WORLD = 'bpane-hint-probe';
const OBSERVER = `(() => {
  const post = (o) => { try { ${BINDING}(JSON.stringify(o)); } catch (e) {} };
  addEventListener('scroll', (e) => {
    const el = e.target === document ? null : e.target;
    post({ t: performance.timeOrigin + performance.now(), y: el ? el.scrollTop : scrollY,
      e: el ? String(el.id || el.tagName).slice(0, 64) : 'document' });
  }, { capture: true, passive: true });
})();`;
const sleep = (ms: number): Promise<void> => new Promise(resolve => setTimeout(resolve, ms));
const number = (value: unknown): number => { assert(typeof value === 'number' && Number.isFinite(value), 'Expected a number'); return value; };

assert.equal(process.env.BPANE_PIPELINE_TEST, '1');
const html = await readFile(new URL('./devtools-hint-page.html', import.meta.url));
const server = createServer((_request, response) => { response.writeHead(200, { 'content-type': 'text/html' }); response.end(html); });
await new Promise<void>(resolve => server.listen(0, '127.0.0.1', resolve));
const port = (server.address() as AddressInfo).port;
const cdp = await DiagnosticCdp.connect();
let targetId: unknown, tracing = false;
try {
  const created = DiagnosticCdp.fields(await cdp.call('Target.createTarget', { url: 'about:blank' }));
  targetId = created.targetId;
  const { sessionId } = DiagnosticCdp.fields(await cdp.call('Target.attachToTarget', { targetId, flatten: true }));
  assert(typeof sessionId === 'string', 'Missing CDP session');
  const evaluate = async (expression: string): Promise<unknown> => DiagnosticCdp.fields(DiagnosticCdp.fields(
    await cdp.call('Runtime.evaluate', { expression, returnByValue: true }, sessionId)).result).value;
  const hints: ScrollHint[] = [], frames: FrameMark[] = [];
  let loaded = false, layerPainted = 0, layerTreeChanges = 0, layerTreeBytes = 0, traceBeforeEnd = 0, traceAfterEnd = 0, ended = false;
  let traceDone = (): void => {};
  cdp.on('Runtime.bindingCalled', params => {
    const fields = DiagnosticCdp.fields(params);
    if (fields.name !== BINDING || typeof fields.payload !== 'string' || hints.length >= 5000) return;
    const hint = DiagnosticCdp.fields(JSON.parse(fields.payload));
    hints.push({ pageMs: number(hint.t), y: number(hint.y), element: String(hint.e).slice(0, 64) });
  });
  cdp.on('Page.loadEventFired', () => { loaded = true; });
  cdp.on('Page.screencastFrame', params => {
    const fields = DiagnosticCdp.fields(params), meta = DiagnosticCdp.fields(fields.metadata);
    if (frames.length < 5000) frames.push({ frameMs: number(meta.timestamp) * 1000, scrollY: number(meta.scrollOffsetY) });
    // At the client's request bound the acknowledgement is skipped and the screencast pauses; the probe continues.
    try { cdp.call('Page.screencastFrameAck', { sessionId: fields.sessionId }, sessionId).catch(() => {}); } catch { /* bound */ }
  });
  cdp.on('LayerTree.layerPainted', () => { layerPainted++; });
  cdp.on('LayerTree.layerTreeDidChange', params => { layerTreeChanges++; layerTreeBytes += JSON.stringify(params).length; });
  cdp.on('Tracing.dataCollected', params => {
    const count = DiagnosticCdp.list(DiagnosticCdp.fields(params).value).length;
    if (ended) traceAfterEnd += count; else traceBeforeEnd += count;
  });
  cdp.on('Tracing.tracingComplete', () => traceDone());

  for (const method of ['Page.enable', 'Runtime.enable']) await cdp.call(method, {}, sessionId);
  await cdp.call('Runtime.addBinding', { name: BINDING, executionContextName: WORLD }, sessionId);
  await cdp.call('Page.addScriptToEvaluateOnNewDocument', { source: OBSERVER, worldName: WORLD, runImmediately: true }, sessionId);
  await cdp.call('Page.navigate', { url: `http://127.0.0.1:${port}/` }, sessionId);
  for (let i = 0; i < 200 && !(loaded && await evaluate('window.__ready === true') === true); i++) await sleep(50);
  assert(loaded, 'Fixture page did not load');
  await evaluate('__anim(false)'); await sleep(500);

  await cdp.call('Tracing.start', { transferMode: 'ReportEvents', traceConfig: { includedCategories: ['viz'] } });
  tracing = true;
  await cdp.call('LayerTree.enable', {}, sessionId); await sleep(300);
  const enabledChanges = layerTreeChanges;
  await cdp.call('Page.startScreencast', { format: 'jpeg', quality: 10, maxWidth: 16, maxHeight: 16 }, sessionId);
  await sleep(300);
  // Root scroll: 20 wheel steps of 100 px, far enough apart to attribute each to its own frame.
  const steps: WheelStep[] = [];
  for (let i = 1; i <= 20; i++) {
    steps.push({ sentMs: Date.now(), expectedY: 100 * i });
    await cdp.call('Input.dispatchMouseEvent', { type: 'mouseWheel', x: 400, y: 400, deltaX: 0, deltaY: 100 }, sessionId);
    await sleep(150);
  }
  // Nested scroller: wheel over its centre.
  const centre = DiagnosticCdp.list(await evaluate(`(() => { const e = document.getElementById('scroller'); e.scrollIntoView({ block: 'center' });
    const b = e.getBoundingClientRect(); return [Math.round(b.x + b.width / 2), Math.round(b.y + b.height / 2)]; })()`));
  await sleep(300);
  for (let i = 0; i < 5; i++) {
    await cdp.call('Input.dispatchMouseEvent', { type: 'mouseWheel', x: number(centre[0]), y: number(centre[1]), deltaX: 0, deltaY: 60 }, sessionId);
    await sleep(120);
  }
  await evaluate('__anim(true)'); await sleep(1000); await evaluate('__anim(false)'); await sleep(300);
  await cdp.call('Page.stopScreencast', {}, sessionId);
  const completed = new Promise<void>(resolve => { traceDone = resolve; });
  ended = true; await cdp.call('Tracing.end'); tracing = false;
  await Promise.race([completed, sleep(5000)]);

  console.log(JSON.stringify({
    browser: DiagnosticCdp.fields(await cdp.call('Browser.getVersion')).product,
    isolatedWorld: { bindingVisibleToPage: await evaluate(`typeof ${BINDING}`) !== 'undefined', scrollers: DevtoolsHintSummary.scrollers(hints),
      timing: DevtoolsHintSummary.scrollTiming(steps, frames, hints) },
    layerTree: { painted: layerPainted, changesAfterEnable: layerTreeChanges - enabledChanges,
      meanChangeBytes: layerTreeChanges ? Math.round(layerTreeBytes / layerTreeChanges) : 0 },
    tracing: { eventsBeforeEnd: traceBeforeEnd, eventsAfterEnd: traceAfterEnd },
    scope: 'Local synthetic DevTools capability probe; timings are of this machine, not of a Raspberry Pi',
  }, null, 1));
} finally {
  if (tracing) await cdp.call('Tracing.end').catch(() => {});
  if (targetId) await cdp.call('Target.closeTarget', { targetId }).catch(() => {});
  cdp.close(); server.close();
}
