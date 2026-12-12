import assert from 'node:assert/strict';
import { execFileSync, spawnSync } from 'node:child_process';
import { randomUUID, createHash } from 'node:crypto';
import { mkdir, readFile, writeFile } from 'node:fs/promises';
import { fileURLToPath } from 'node:url';
import { chromium } from 'playwright';
import type { Browser, Page } from 'playwright';
import { ViewerDiagnostics } from './viewer-diagnostics.ts';
import { ScrollCopyDiagnostics } from './scroll-copy-diagnostics.ts';
import { ViewerInputProbe } from './viewer-input-probe.ts';
import { ScrollGestureProbe } from './scroll-gesture-probe.ts';
import { ReadbackDiagnostics } from './readback-diagnostics.ts';
import { DamageAnalysisDiagnostics } from './damage-analysis-diagnostics.ts';
import { ScrollbarDragProbe } from './scrollbar-drag-probe.ts';
import { ViewerPipelineMetrics, CaptureTimingSummary } from './viewer-pipeline-metrics.ts';
import type { ViewerPipelineSnapshot } from './viewer-pipeline-metrics.ts';

type Size = { width: number; height: number };
type Point = { x: number; y: number };
// `docker inspect` fields read below; the assertions that follow are the only validation.
type PipelineContainer = { Id: string; Image: string; State: { Running: boolean };
  Config: { Labels?: Record<string, string>; Env: string[] }; Mounts: unknown[];
  HostConfig: { PortBindings?: Record<string, { HostIp: string; HostPort: string }[] | null> } };
// Witness objects that the owned remote fixture tab keeps on its window.
type WheelWitness = { isTrusted: boolean; deltaX: number; deltaY: number; clientX: number; clientY: number };
type InputWitness = { clicks: number; last: { isTrusted: boolean; button: number; clientX: number; clientY: number } | null;
  wheelEvents: number; lastWheel: WheelWitness | null; wheels: (WheelWitness & { atMs: number; target: string })[] };
type DragWitness = { moves: number; buttons: number | null };
type ClosestProbe = { closest?(selector: string): unknown };
// The members of the viewer's session object that the page-side callbacks use.
type TileCommand = { type: string; col?: unknown; row?: unknown; [field: string]: unknown };
type Compositor = { tileBatchSequencer: { flush(): Promise<unknown> }; getGridConfig(): unknown;
  getCache(): { clear(): void }; stats: { cacheMisses: number }; awaitingSnapshot?: unknown;
  processCommand(command: TileCommand): unknown };
type CacheStats = ViewerPipelineSnapshot['cache'] & { batchesQueued: number };
type SessionStats = Omit<ViewerPipelineSnapshot, 'epoch' | 'cache'> & { transfer: { txByChannel: { input: { frames: number } } } };
type ViewerSession = { tileCompositor: Compositor; getTileCacheStats(): CacheStats; getSessionStats(): SessionStats;
  getRenderDiagnostics(): { backend: string } };
// Page-side view of `window` in the serialized callbacks: the viewer page (session, scroll oracle
// counters and the __scroll*/__pipelineMetrics* bookkeeping set here) and the owned remote fixture
// tab (token and witnesses). Erased at runtime. `browserpaneSession!` is used only after the
// initial waitForFunction saw a connected session.
declare const window: Window & typeof globalThis & {
  browserpaneSession?: ViewerSession; __pipelineMetricsSession?: ViewerSession; __pipelineMetricsEpoch?: number;
  __scrollOracleBlits: number; __scrollOracleCanvasCopies: number;
  __scrollCacheLossCompositor: Compositor; __scrollCacheLossBefore: number;
  __scrollFaultCompositor: Compositor; __scrollFaultBefore: number; __scrollFaultSession: ViewerSession | undefined;
  __scrollInjectedFailure: { type: string; col: unknown; row: unknown } | null; __oldScrollSession: ViewerSession | undefined;
  __pipelineFixtureToken: string; __pipelineInputWitness: InputWitness; __dragWitness: DragWitness;
};
type DocumentState = { x: number; y: number; scrollHeight: number; innerHeight: number; nestedY: number | null;
  focused: boolean; input: InputWitness };
type Comparison = { pixels: number; tiles: string[]; bounds: { minX: number; minY: number; maxX: number; maxY: number } | null;
  examples: { x: number; y: number; expected: number[]; actual: number[] }[]; expectedHash: string; actualHash: string };
// A checkpoint while it is being assembled; `document` is attached before it is published.
type PendingCheckpoint = Comparison & { name: string; width: number; height: number; physicalDisplay: Size;
  geometryMatches: boolean; cache: CacheStats; grid: unknown; blits: number; canvasCopies: number;
  render: { backend: string }; transfer: SessionStats['transfer']; scrollHealth: unknown;
  metricsSnapshot?: ViewerPipelineSnapshot; pipeline?: unknown; document?: DocumentState };
type Checkpoint = PendingCheckpoint & { document: DocumentState };
type GestureReport = Awaited<ReturnType<ScrollGestureProbe['run']>> & { barrier?: unknown; hostEvents?: number };
type Report = { label: string; image: string; containerId: string; date: string; harnessSha256: string; scope: string;
  checkpoints: Checkpoint[]; pageErrors: string[]; downloads: string[]; viewerVersion?: string;
  inputReady?: unknown; inputBarriers?: unknown[]; gestures?: GestureReport[]; scrollbar?: unknown;
  cacheLoss?: { misses: number }; decoderFault?: unknown;
  decoderRecovery?: { misses: number; sameSession: boolean; awaitingSnapshot: boolean };
  passed?: boolean; hostPhases?: unknown; readback?: unknown; damageAnalysis?: unknown;
  error?: string; connectionDiagnostics?: unknown };

// Deliberately fixed local-only targets with disposable storage and synthetic pages.
const containerName = 'browserpane-pipeline-viewer';
const viewerUrl = 'http://localhost:18090/browser/';
const outputDir = fileURLToPath(new URL('../test-results', import.meta.url));
const inspect: PipelineContainer = JSON.parse(execFileSync('docker', ['inspect', containerName], { encoding: 'utf8' }))[0];
assert.equal(inspect.Config.Labels?.['browserpane.test'], 'pipeline', 'Refusing a non-test container');
assert.equal(inspect.State.Running, true, 'Disposable viewer container must be running');
assert(inspect.Config.Env.includes('BPANE_PIPELINE_TEST=1'), 'Missing disposable runtime guard');
for (const bindings of Object.values(inspect.HostConfig.PortBindings ?? {})) {
  for (const binding of bindings ?? []) assert.equal(binding.HostIp, '127.0.0.1', 'Test ports must be loopback-only');
}
assert(inspect.HostConfig.PortBindings?.['8090/tcp']?.some(binding => binding.HostPort === '18090'), 'Inspected container must own the fixed viewer port');
const containerId = inspect.Id; // Pin the inspected identity; do not follow a replacement by name.
const token = randomUUID();
const delay = (ms: number) => new Promise((resolve) => setTimeout(resolve, ms));
await mkdir(outputDir, { recursive: true });

// Native CDP is kept inside the disposable container. Only the marked test tab
// is created/evaluated/closed. Closing this WebSocket never closes Chromium.
const remoteSource = `
import assert from 'node:assert/strict';
assert.equal(process.env.BPANE_PIPELINE_TEST, '1');
const task = JSON.parse(process.env.BPANE_VIEWER_CHECK_TASK);
const endpoint = await fetch('http://127.0.0.1:9222/json/version').then(r => r.json());
const socket = new WebSocket(endpoint.webSocketDebuggerUrl);
await new Promise((resolve, reject) => { socket.addEventListener('open', resolve, { once:true }); socket.addEventListener('error', reject, { once:true }); });
let sequence = 0;
const pending = new Map();
socket.addEventListener('message', event => {
  const message = JSON.parse(event.data);
  const request = pending.get(message.id);
  if (!request) return;
  pending.delete(message.id); clearTimeout(request.timeout);
  if (message.error) request.reject(new Error(JSON.stringify(message.error)));
  else request.resolve(message.result);
});
function call(method, params = {}, sessionId) {
  return new Promise((resolve, reject) => {
    const id = ++sequence;
    const timeout = setTimeout(() => { pending.delete(id); reject(new Error('CDP timeout: ' + method)); }, 12000);
    pending.set(id, { resolve, reject, timeout });
    socket.send(JSON.stringify({ id, method, params, ...(sessionId ? { sessionId } : {}) }));
  });
}
let createdTarget;
try {
  const targetId = task.op === 'create' ? (await call('Target.createTarget', { url: 'about:blank' })).targetId : task.targetId;
  if (task.op === 'create') createdTarget = targetId;
  const { sessionId } = await call('Target.attachToTarget', { targetId, flatten: true });
  if (task.op !== 'create') {
    const marker = await call('Runtime.evaluate', { expression:'window.__pipelineFixtureToken', returnByValue:true }, sessionId);
    assert.equal(marker.result.value, task.token, 'Refusing an unowned CDP tab');
  }
  let output;
  if (task.op === 'close') {
    output = await call('Target.closeTarget', { targetId });
  } else {
    const result = await call('Runtime.evaluate', { expression:task.expression, returnByValue:true, awaitPromise:true }, sessionId);
    if (result.exceptionDetails) throw new Error(JSON.stringify(result.exceptionDetails));
    output = task.op === 'create' ? { targetId, result: result.result.value } : result.result.value;
    // Observation must not repair focus as a side effect of reading a checkpoint.
    if (task.op === 'create') await call('Page.bringToFront', {}, sessionId);
  }
  process.stdout.write(JSON.stringify(output));
} catch (error) {
  if (createdTarget) await call('Target.closeTarget', { targetId:createdTarget }).catch(() => {});
  throw error;
} finally { socket.close(); }
`;
let targetId: string | undefined;
// Replies are JSON from the in-container helper above and are not validated here.
function remote(op: 'close'): unknown;
function remote(op: 'create', fn: (fixtureToken: string) => unknown): { targetId: string };
function remote<R>(op: 'eval', fn: (fixtureToken: string) => R): Awaited<R>;
function remote(op: string, fn?: (fixtureToken: string) => unknown): unknown {
  const task = { op, targetId, token, expression: fn ? `(${fn.toString()})(${JSON.stringify(token)})` : undefined };
  const output = execFileSync('docker', [
    'exec', '-i', '-e', `BPANE_VIEWER_CHECK_TASK=${JSON.stringify(task)}`,
    containerId, 'node', '--input-type=module', '-',
  ], { input: remoteSource, encoding: 'utf8', timeout: 20000, maxBuffer: 8 * 1024 * 1024 });
  return JSON.parse(output);
}


const label = process.argv[2] ?? 'scroll-integrity';
assert(/^[a-z0-9-]{1,60}$/.test(label), 'Expected a short result label');
assert.equal(inspect.Mounts.length, 0, 'No persistent data may be mounted');
// `page!` in the hoisted helpers and probe callbacks below: they run only after the try block assigned the viewer page.
let browser: Browser | undefined, page: Page | undefined;
const diagnostics = new ViewerDiagnostics();
const checkpoints: Checkpoint[] = [], pageErrors: string[] = [], downloads: string[] = [];
const pipelineMetrics = new ViewerPipelineMetrics();
const report: Report = {
  label, image: inspect.Image, containerId, date: new Date().toISOString(),
  harnessSha256: createHash('sha256').update(await readFile(new URL(import.meta.url))).digest('hex'),
  scope: 'Disposable CPU/X11 host and local Chrome viewer; exact RGBA against direct X11 capture, not a latency benchmark',
  checkpoints, pageErrors, downloads,
};
const hash = (bytes: Uint8Array) => createHash('sha256').update(bytes).digest('hex');
async function viewerPixels() {
  return page!.evaluate(async () => {
    const session = window.browserpaneSession!;
    if (window.__pipelineMetricsSession !== session) {
      window.__pipelineMetricsSession = session;
      window.__pipelineMetricsEpoch = (window.__pipelineMetricsEpoch ?? 0) + 1;
    }
    await session.tileCompositor.tileBatchSequencer.flush();
    const canvas = document.querySelector<HTMLCanvasElement>('#screen canvas')!, { width, height } = canvas;
    const gl = canvas.getContext('webgl2');
    let pixels: Uint8Array | Uint8ClampedArray;
    if (gl) {
      const bottomUp = new Uint8Array(width * height * 4);
      gl.readPixels(0, 0, width, height, gl.RGBA, gl.UNSIGNED_BYTE, bottomUp);
      pixels = new Uint8Array(bottomUp.length);
      for (let y = 0; y < height; y++) pixels.set(bottomUp.subarray((height-y-1)*width*4, (height-y)*width*4), y*width*4);
    } else pixels = canvas.getContext('2d')!.getImageData(0,0,width,height).data;
    let binary = '';
    for (let i=0; i<pixels.length; i+=32768) binary += String.fromCharCode(...pixels.subarray(i,i+32768));
    // The epoch was set above when this session was first seen (now or on an earlier call).
    return { width, height, data:btoa(binary), cache:session.getTileCacheStats(), sessionStats:session.getSessionStats(),epoch:window.__pipelineMetricsEpoch!,blits:window.__scrollOracleBlits,
      canvasCopies:window.__scrollOracleCanvasCopies,
      grid:session.tileCompositor.getGridConfig(), render:session.getRenderDiagnostics() };
  });
}
function x11Pixels(width: number, height: number): Buffer {
  assert(Number.isInteger(width) && Number.isInteger(height) && width > 0 && height > 0 && width <= 4096 && height <= 2160);
  const pixels = execFileSync('docker', ['exec', containerId, 'ffmpeg',
    '-hide_banner', '-loglevel', 'error', '-f', 'x11grab', '-draw_mouse', '0',
    '-video_size', width+'x'+height, '-i', ':99+0,0', '-frames:v', '1',
    '-threads', '1', '-pix_fmt', 'rgba', '-f', 'rawvideo', 'pipe:1',
  ], { timeout:15000, maxBuffer:64*1024*1024 });
  assert.equal(pixels.length,width*height*4,'Unexpected X11 framebuffer length');
  return pixels;
}
function x11Size(): Size {
  const output=execFileSync('docker',['exec',containerId,'xrandr','--current'],{encoding:'utf8',timeout:15000});
  const match=output.match(/\bcurrent\s+(\d+)\s+x\s+(\d+)\b/);
  assert(match,'X11 did not report its current physical dimensions');
  return {width:Number(match[1]),height:Number(match[2])};
}
function compare(expected: Buffer, actual: Buffer, width: number, height: number): Comparison {
  assert.equal(actual.length, expected.length);
  let pixels=0, minX=width, minY=height, maxX=-1, maxY=-1;
  const tiles=new Set<string>(), examples: Comparison['examples']=[];
  for(let i=0;i<expected.length;i+=4) {
    if(expected[i]===actual[i] && expected[i+1]===actual[i+1] && expected[i+2]===actual[i+2] && expected[i+3]===actual[i+3]) continue;
    const x=(i/4)%width,y=Math.floor(i/4/width);
    pixels++; minX=Math.min(minX,x);minY=Math.min(minY,y);maxX=Math.max(maxX,x);maxY=Math.max(maxY,y);
    tiles.add(Math.floor(x/64)+','+Math.floor(y/64));
    if(examples.length<8) examples.push({x,y,expected:[...expected.subarray(i,i+4)],actual:[...actual.subarray(i,i+4)]});
  }
  return { pixels, tiles:[...tiles], bounds:pixels?{minX,minY,maxX,maxY}:null, examples, expectedHash:hash(expected),actualHash:hash(actual) };
}
// How long the X11 picture may keep changing before a checkpoint gives up. A loaded machine can still be painting what
// a held scrollbar drag exposed; that is the page settling, not the pipeline, and must not use up the comparisons.
const MOVING_REFERENCE_MS=8000;
async function checkpoint(name: string): Promise<Checkpoint> {
  await delay(450);
  let last: PendingCheckpoint | undefined;
  let movingReferences=0;
  const movingDeadline=performance.now()+MOVING_REFERENCE_MS;
  for(let attempt=0;attempt<4;) {
    const first=await viewerPixels();
    const displayBefore=x11Size();
    const reference=x11Pixels(first.width,first.height);
    const second=await viewerPixels();
    const referenceAfter=x11Pixels(first.width,first.height);
    const displayAfter=x11Size();
    if(first.width!==second.width || first.height!==second.height || !reference.equals(referenceAfter)
      || displayBefore.width!==displayAfter.width || displayBefore.height!==displayAfter.height) {
      // Reject moving truth, never compare unrelated frames.
      movingReferences++;
      if(performance.now()>movingDeadline) break;
      await delay(200); continue;
    }
    attempt++;
    last={name,width:first.width,height:first.height,...compare(reference,Buffer.from(second.data,'base64'),first.width,first.height),
      physicalDisplay:displayAfter,geometryMatches:first.width===displayAfter.width&&first.height===displayAfter.height,
      cache:second.cache,grid:second.grid,blits:second.blits,canvasCopies:second.canvasCopies,render:second.render,
      transfer:second.sessionStats.transfer,scrollHealth:second.sessionStats.tiles.scrollHealth,
      metricsSnapshot:{epoch:second.epoch,cache:second.cache,...second.sessionStats}};
    if(last.pixels===0&&last.geometryMatches) break;
    await delay(250);
  }
  assert(last,`X11 reference did not settle at ${name} (${movingReferences} changing captures in ${MOVING_REFERENCE_MS} ms)`);
  last.pipeline=pipelineMetrics.observe(last.metricsSnapshot!); // set by the literal that assigned `last`
  delete last.metricsSnapshot;
  last.document = remote('eval',()=>({x:scrollX,y:scrollY,scrollHeight:document.documentElement.scrollHeight,innerHeight,nestedY:document.querySelector('#nested')?.scrollTop??null,
    focused:document.hasFocus(),input:window.__pipelineInputWitness}));
  checkpoints.push(last as Checkpoint); // document was attached on the previous statement
  console.log(JSON.stringify({stage:name,movingReferences,mismatchedPixels:last.pixels,tiles:last.tiles.length,geometryMatches:last.geometryMatches,scrollCopies:last.cache.scrollCopies,cacheHits:last.cache.hits,batches:last.cache.batchesQueued,
    document:{x:last.document.x,y:last.document.y,nestedY:last.document.nestedY,wheelEvents:last.document.input?.wheelEvents}}));
  if(last.pixels) await page!.screenshot({path:outputDir+'/'+label+'-'+name+'.png'});
  return last as Checkpoint; // same completed object that was published above
}
try {
  targetId=remote('create',fixtureToken=>{
    window.__pipelineFixtureToken=fixtureToken;
    window.__pipelineInputWitness={clicks:0,last:null,wheelEvents:0,lastWheel:null,wheels:[]};
    document.addEventListener('click',event=>{
      const witness=window.__pipelineInputWitness;
      witness.clicks++;
      witness.last={isTrusted:event.isTrusted,button:event.button,clientX:event.clientX,clientY:event.clientY};
    },{capture:true});
    document.addEventListener('wheel',event=>{
      const witness=window.__pipelineInputWitness;
      witness.wheelEvents++;
      witness.lastWheel={isTrusted:event.isTrusted,deltaX:event.deltaX,deltaY:event.deltaY,clientX:event.clientX,clientY:event.clientY};
      witness.wheels.push({...witness.lastWheel,atMs:performance.now(),target:(event.target as ClosestProbe).closest?.('#nested')?'nested':'document'});
      if(witness.wheels.length>256)witness.wheels.shift();
    },{capture:true,passive:true});
    document.title='DISPOSABLE exact scroll pixel oracle';
    const style=document.createElement('style');
    style.textContent='*{box-sizing:border-box}html{scroll-behavior:auto}body{margin:0;background:#eee;font:17px monospace}section{height:61px;display:flex;width:1664px}section>div{flex:0 0 104px;border:1px solid #161d29;padding:8px 4px;color:#111}#fixed{position:fixed;left:0;top:0;right:0;height:35px;background:#ff269f;z-index:20;color:#121212}#footer{position:fixed;bottom:0;left:0;right:0;height:27px;background:#182838;color:white;z-index:20}.sticky{position:sticky;top:35px;height:29px;background:#d5ec21;color:#121212;z-index:10}#nested{position:fixed;right:15px;bottom:45px;width:277px;height:181px;overflow:auto;border:3px solid #123;background:white;z-index:22}#nested>div{width:600px;height:49px;white-space:nowrap;border-bottom:1px solid #121212}';
    document.head.append(style);
    const fixed=document.createElement('div');fixed.id='fixed';fixed.textContent='FIXED 35px HEADER · exact pixels · boundary oracle';document.body.append(fixed);
    for(let n=0;n<150;n++){
      if(n%15===0){const sticky=document.createElement('div');sticky.className='sticky';sticky.textContent='Sticky group '+n;document.body.append(sticky);}
      const row=document.createElement('section');
      for(let col=0;col<16;col++){const cell=document.createElement('div');cell.style.background='rgb('+(110+(n*17+col*23)%140)+','+(110+(n*31+col*11)%140)+','+(110+(n*7+col*37)%140)+')';cell.textContent=n+':'+col+' #'+((n*113+col*97)%997);row.append(cell);}document.body.append(row);
    }
    const footer=document.createElement('div');footer.id='footer';footer.textContent='FIXED FOOTER · should never scroll into content';document.body.append(footer);
    const nested=document.createElement('div');nested.id='nested';
    for(let n=0;n<70;n++){const row=document.createElement('div');row.textContent='NESTED '+n+' '+('independent scroll bounds '.repeat(3));row.style.background=n%2?'#c1edff':'#fbd4b3';nested.append(row);}document.body.append(nested);
    (document.activeElement as HTMLElement | null)?.blur(); // this fixture creates HTML elements only
    return true;
  }).targetId;
  browser=await chromium.launch({headless:true,args:['--host-resolver-rules=MAP localhost 127.0.0.1'],
    ...(process.env.BPANE_TEST_BROWSER_PATH ? { executablePath:process.env.BPANE_TEST_BROWSER_PATH }
      : {channel:process.env.BPANE_TEST_BROWSER_CHANNEL||'chrome'})});
  report.viewerVersion=browser.version();
  page=await browser.newPage({viewport:{width:1280,height:771},deviceScaleFactor:2});
  await diagnostics.observe(page, 'primary');
  await page.addInitScript(ScrollCopyDiagnostics.install);
  page.on('pageerror',error=>pageErrors.push(error.message));
  page.on('download',download=>{downloads.push(download.suggestedFilename());void download.cancel();});
  await page.goto(viewerUrl);
  await page.waitForFunction(()=>window.browserpaneSession?.getTileCacheStats().zstdDecodes!>0,{},{timeout:45000}); // undefined>0 stays false
  await checkpoint('initial');
  // Pixels arrive on a separate path from host input. Establish content focus
  // through one genuine viewer click, not CDP focus or a repeated scroll.
  await page.mouse.click(600,400);
  report.inputReady=remote('eval',ViewerInputProbe.waitForClick);
  report.inputBarriers=[];
  // Non-tile-aligned scroll steps, pauses, exposed strips, direction reversals.
  await page.mouse.move(600,400);
  for(const [name,steps,pause] of [
    ['irregular-down',[17,31,65,127,9,63,129],95],
    ['fast-reversal',[191,-83,7,133,-257,61,-17,239,-29],18],
    // Headless Chrome's CDP wheel deltas are halved at this viewer's DPR 2.
    // Include enough negative movement to cross the client's 60px accumulator
    // threshold; tiny events alone can legitimately remain pending.
    ['small-up',[-1,-3,-9,-17,-31,-65,-129,-193],80],
  ] as const) {
    for(const dy of steps){await page.mouse.wheel(0,dy);await delay(pause);}
    // A matching host Pong follows these inputs on the same ordered stream.
    // Startup resize work can otherwise outlive an already correct framebuffer.
    report.inputBarriers.push({stage:name,...await page.evaluate(ViewerInputProbe.flushHostInput,{timeoutMs:8000})});
    await checkpoint(name);
  }
  report.gestures=[];
  const gestureProbe=new ScrollGestureProbe({clock:()=>performance.now(),sleep:delay,
    wheel:(dx,dy)=>page!.mouse.wheel(dx,dy)});
  for(const trace of ScrollGestureProbe.scenarios()) {
    // `!` on #nested/#fixed/#footer/scrollingElement lookups from here on: elements this fixture created above.
    const hostBefore: { innerHeight: number; x: number; y: number; nested: Point; wheelEvents: number }=remote('eval',()=>({innerHeight,x:scrollX,y:scrollY,
      nested:document.querySelector('#nested')!.getBoundingClientRect().toJSON(),
      wheelEvents:window.__pipelineInputWitness.wheelEvents}));
    const canvas=page.locator('#screen canvas').first();
    const box=await canvas.boundingBox();
    const physical=await canvas.evaluate((c: HTMLCanvasElement)=>({width:c.width,height:c.height}));
    assert(box && physical.height>=hostBefore.innerHeight);
    const remoteX=trace.target==='nested'?hostBefore.nested.x+100:300;
    const contentY=trace.target==='nested'?hostBefore.nested.y+70:200;
    await page.mouse.move(box.x+remoteX/physical.width*box.width,
      box.y+(physical.height-hostBefore.innerHeight+contentY)/physical.height*box.height);
    const gesture: GestureReport=await gestureProbe.run(trace);
    gesture.barrier=await page.evaluate(ViewerInputProbe.flushHostInput,{timeoutMs:8000});
    const result=await checkpoint(trace.name); // No corrective scroll or focus repair.
    gesture.hostEvents=result.document.input.wheelEvents-hostBefore.wheelEvents;
    assert(gesture.hostEvents>0,trace.name+': did not exercise host wheel delivery');
    const delivered=result.document.input.wheels.slice(-gesture.hostEvents);
    assert(delivered.every(event=>event.isTrusted && event.target===trace.target),
      trace.name+': wrong input target or untrusted delivery');
    report.gestures.push(gesture);
  }
  remote('eval',()=>{window.scrollTo(0,1376);return true;});
  await checkpoint('half-tile-offset');
  remote('eval',()=>{window.scrollTo(113,1911);return true;});
  await checkpoint('horizontal-and-vertical');
  // Independent nested scroller must not be mistaken for full viewport motion.
  remote('eval',()=>{const n=document.querySelector('#nested')!;n.scrollTop=173;n.scrollLeft=87;return true;});
  await checkpoint('nested-scroll');
  remote('eval',()=>{
    const style=document.createElement('style');
    style.textContent='html::-webkit-scrollbar{width:18px;height:18px}html::-webkit-scrollbar-button{display:none;width:0;height:0}html::-webkit-scrollbar-thumb{background:#365c8b}html::-webkit-scrollbar-track{background:#ddd}';
    document.head.append(style);
    window.__dragWitness={moves:0,buttons:null};
    document.addEventListener('mousemove',event=>{window.__dragWitness.moves++;window.__dragWitness.buttons=event.buttons;},{capture:true});
    return true;
  });
  await checkpoint('scrollbar-ready');
  report.scrollbar=await new ScrollbarDragProbe({mouse:page.mouse,sleep:delay,checkpoint,
    barrier:()=>page!.evaluate(ViewerInputProbe.flushHostInput,{timeoutMs:8000}),
    inspect:()=>remote('eval',()=>({y:scrollY,wheels:window.__pipelineInputWitness.wheelEvents,...window.__dragWitness})),
    geometry:async()=>{
      const canvas=page!.locator('#screen canvas').first();
      // A detached canvas (null box) still fails inside ScrollbarDragProbe.thumb, as before.
      return {...remote('eval',()=>({innerWidth,innerHeight,clientWidth:document.scrollingElement!.clientWidth,
        clientHeight:document.scrollingElement!.clientHeight,scrollHeight:document.scrollingElement!.scrollHeight,scrollY})),
        ...await canvas.evaluate((c: HTMLCanvasElement)=>({width:c.width,height:c.height})),box:(await canvas.boundingBox())!};
    },
  }).run();
  remote('eval',()=>{document.querySelector('#nested')!.remove();window.scrollTo(0,0);return true;});
  await checkpoint('occluder-removal');
  remote('eval',async()=>{
    document.querySelector<HTMLElement>('#fixed')!.style.display='none';
    document.querySelector<HTMLElement>('#footer')!.style.display='none';
    document.querySelectorAll('.sticky').forEach(node=>node.remove());
    document.querySelectorAll('section').forEach(row=>{row.style.height='64px';});
    await new Promise(resolve=>setTimeout(resolve,350));
    return true;
  });
  await checkpoint('simple-list-ready');
  remote('eval',async()=>{
    for(let n=0;n<16;n++){window.scrollBy(0,32);await new Promise(resolve=>setTimeout(resolve,100));}
    return true;
  });
  await checkpoint('half-tile-list-scroll');
  remote('eval',async()=>{
    for(let n=0;n<16;n++){window.scrollBy(0,64);await new Promise(resolve=>setTimeout(resolve,100));}
    return true;
  });
  await checkpoint('retained-list-scroll');
  // Lose actual decoded entries, then continue scrolling. A repair must converge
  // without an extra user scroll and without following deltas copying a hole.
  await page.evaluate(()=>{
    window.__scrollCacheLossCompositor=window.browserpaneSession!.tileCompositor;
    window.__scrollCacheLossBefore=window.__scrollCacheLossCompositor.stats.cacheMisses;
    window.__scrollCacheLossCompositor.getCache().clear();
  });
  remote('eval',async()=>{
    for(const dy of [64,64,-32,64,-96,32]){window.scrollBy(0,dy);await new Promise(resolve=>setTimeout(resolve,45));}
    return true;
  });
  await checkpoint('cache-loss-during-scroll');
  report.cacheLoss=await page.evaluate(()=>({misses:window.__scrollCacheLossCompositor.stats.cacheMisses-window.__scrollCacheLossBefore}));
  assert(report.cacheLoss.misses>0,'Cache loss did not exercise an actual missing decoded tile');
  // Inject one local decoder failure into an actual received tile. QUIC does
  // not corrupt payloads: this is a recovery fault test, not a network claim.
  await page.evaluate(()=>{
    const compositor=window.browserpaneSession!.tileCompositor, original=compositor.processCommand;
    window.__scrollFaultCompositor=compositor;
    window.__scrollFaultBefore=compositor.stats.cacheMisses;
    window.__scrollFaultSession=window.browserpaneSession;
    window.__scrollInjectedFailure=null;
    compositor.processCommand=function(command){
      if(command.type==='zstd'||command.type==='qoi'){
        compositor.processCommand=original;
        window.__scrollInjectedFailure={type:command.type,col:command.col,row:command.row};
        return original.call(this,{...command,hash:0n,data:new Uint8Array([0])});
      }
      return original.call(this,command);
    };
  });
  remote('eval',()=>{
    document.querySelector<HTMLElement>('#fixed')!.style.display='block';
    document.querySelector<HTMLElement>('#fixed')!.style.background='repeating-linear-gradient(90deg,#00ffd5 0 3px,#521755 3px 7px)';
    document.querySelector('#fixed')!.textContent='New pixels must repair without scrolling again';
    return true;
  });
  await page.waitForFunction(()=>window.__scrollInjectedFailure!==null,{},{timeout:10000});
  report.decoderFault=await page.evaluate(()=>window.__scrollInjectedFailure);
  await checkpoint('decoder-failure-idle-repair');
  report.decoderRecovery=await page.evaluate(()=>({misses:window.__scrollFaultCompositor.stats.cacheMisses-window.__scrollFaultBefore,sameSession:window.__scrollFaultSession===window.browserpaneSession,awaitingSnapshot:Boolean(window.__scrollFaultCompositor.awaitingSnapshot)}));
  assert(report.decoderRecovery.misses>0,'Injected payload never exercised the decoder failure path');
  await page.setViewportSize({width:1360,height:819});
  await checkpoint('resize-edge-tiles');
  remote('eval',()=>{window.scrollTo(0,2017);return true;});
  await checkpoint('resized-offset');
  await page.evaluate(()=>{window.__oldScrollSession=window.browserpaneSession;});
  await page.getByRole('button',{name:'Disconnect',exact:true}).click();
  await page.getByRole('button',{name:'Connect',exact:true}).click();
  await page.waitForFunction(()=>window.browserpaneSession!==window.__oldScrollSession&&window.browserpaneSession?.getTileCacheStats().zstdDecodes!>0,{},{timeout:45000});
  await checkpoint('reconnect-at-offset');
  assert.equal(downloads.length,0);
  assert.equal(pageErrors.length,0);
  assert(checkpoints.some(c=>c.cache.scrollCopies>0),'No real scroll-copy commands observed');
  assert(checkpoints.some(c=>c.cache.hits>0),'No real content-cache reuse observed');
  // Every find(...)! below names a stage that `await checkpoint(name)` recorded earlier in this block.
  const beforeRetained=checkpoints.find(c=>c.name==='half-tile-list-scroll')!,afterRetained=checkpoints.find(c=>c.name==='retained-list-scroll')!;
  ScrollCopyDiagnostics.assertRetainedCoverage(beforeRetained,afterRetained);
  assert(checkpoints.find(c=>c.name==='irregular-down')!.document.y>0,'Viewer wheel input did not move the document');
  const beforeUp=checkpoints.find(c=>c.name==='fast-reversal')!,afterUp=checkpoints.find(c=>c.name==='small-up')!;
  assert(afterUp.document.y<beforeUp.document.y,'Upward wheel input never moved the document upward');
  assert(afterUp.transfer.txByChannel.input.frames>beforeUp.transfer.txByChannel.input.frames,'Upward wheel stage sent no input');
  assert(checkpoints.find(c=>c.name==='horizontal-and-vertical')!.document.x>0,'Horizontal offset was not exercised');
  assert(checkpoints.find(c=>c.name==='nested-scroll')!.document.nestedY!>0,'Nested scroller never moved'); // null>0 stays false
  report.passed=checkpoints.every(c=>c.pixels===0&&c.geometryMatches);
  if(inspect.Config.Env.includes('BPANE_CAPTURE_TIMINGS=1')) {
    const logs=spawnSync('docker',['logs','--tail','10000',containerId],{encoding:'utf8',timeout:10000,maxBuffer:16*1024*1024});
    if(logs.error) throw logs.error;
    assert.equal(logs.status,0,'Owned host timing logs unavailable');
    report.hostPhases=CaptureTimingSummary.parse(logs.stdout+logs.stderr);
    report.readback=ReadbackDiagnostics.parse(logs.stdout+logs.stderr);
    report.damageAnalysis=DamageAnalysisDiagnostics.parse(logs.stdout+logs.stderr);
  }
  if(!report.passed) process.exitCode=1;
} catch(error) {
  report.passed=false;report.error=error instanceof Error?error.stack??String(error):String(error);process.exitCode=1;console.error(error);
  if (page && !page.isClosed()) report.connectionDiagnostics = await diagnostics.snapshot(page);
} finally {
  await writeFile(outputDir+'/'+label+'.json',JSON.stringify(report,null,2)+'\n');
  if(targetId) try{remote('close');}catch(error){console.error('Owned fixture cleanup failed:',error instanceof Error?error.message:undefined);process.exitCode=1;}
  await browser?.close();
}
