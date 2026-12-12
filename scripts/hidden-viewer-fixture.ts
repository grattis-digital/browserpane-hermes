import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';

export type Rgb = readonly [number, number, number];
export type Presence = { viewers: number; present: number };

// Runs in the disposable container against its own Chromium. Only a tab that
// carries this run's token is ever evaluated or closed.
const remoteSource = `
import assert from 'node:assert/strict';
assert.equal(process.env.BPANE_PIPELINE_TEST, '1');
const task = JSON.parse(process.env.BPH_HIDDEN_TASK);
const endpoint = await fetch('http://127.0.0.1:9222/json/version').then(r => r.json());
const socket = new WebSocket(endpoint.webSocketDebuggerUrl);
await new Promise((resolve, reject) => { socket.onopen = resolve; socket.onerror = reject; });
let sequence = 0; const pending = new Map();
socket.onmessage = event => { const m = JSON.parse(event.data), w = pending.get(m.id); if (!w) return;
  pending.delete(m.id); if (m.error) w.reject(new Error(JSON.stringify(m.error))); else w.resolve(m.result); };
const call = (method, params = {}, sessionId) => new Promise((resolve, reject) => {
  const id = ++sequence; pending.set(id, { resolve, reject });
  socket.send(JSON.stringify({ id, method, params, ...(sessionId ? { sessionId } : {}) })); });
try {
  const targetId = task.op === 'create' ? (await call('Target.createTarget', { url: task.url })).targetId : task.targetId;
  const { sessionId } = await call('Target.attachToTarget', { targetId, flatten: true });
  const evaluate = async expression => {
    const reply = await call('Runtime.evaluate', { expression, returnByValue: true, awaitPromise: true }, sessionId);
    if (reply.exceptionDetails) throw new Error(JSON.stringify(reply.exceptionDetails));
    return reply.result.value;
  };
  for (let i = 0; i < 50 && await evaluate('window.__hiddenFixtureToken') !== task.token; i++) await new Promise(r => setTimeout(r, 100));
  assert.equal(await evaluate('window.__hiddenFixtureToken'), task.token, 'Refusing an unowned tab');
  let output = null;
  if (task.op === 'create') { await call('Page.bringToFront', {}, sessionId); output = targetId; }
  else if (task.op === 'close') await call('Target.closeTarget', { targetId });
  else output = await evaluate(task.expression);
  process.stdout.write(JSON.stringify(output));
} finally { socket.close(); }
`;

/**
 * A synthetic page in the disposable container's Chromium: one colour over the
 * whole page, a counter that changes four times a second so there is always
 * damage, and a count of the clicks that reach it.
 */
export class HiddenViewerFixture {
  private readonly containerId: string;
  private readonly token: string;
  private targetId: string | undefined;

  constructor(containerId: string, token: string) {
    assert.match(token, /^[a-f0-9-]{36}$/);
    this.containerId = containerId; this.token = token;
  }

  /** `extra` is appended to the page: markup and script of a check that needs more than the colour. */
  open(colour: Rgb, extra = ''): void {
    const html = `<!doctype html><title>hidden viewer fixture</title>
<body style="margin:0;height:100vh;background:rgb(${colour.join(',')})">
<div id=n style="position:fixed;left:16px;top:16px;font:32px sans-serif;background:#fff">0</div>
<script>window.__hiddenFixtureToken=${JSON.stringify(this.token)};window.__clicks=0;let i=0;
setInterval(()=>{n.textContent=String(++i)},250);addEventListener('mousedown',()=>window.__clicks++);</script>${extra}`;
    this.targetId = this.remote<string>('create', { url: 'data:text/html;base64,' + Buffer.from(html).toString('base64') });
  }

  paint(colour: Rgb): void {
    this.remote('eval', { expression: `document.body.style.background='rgb(${colour.join(',')})'` });
  }

  clicks(): number {
    return this.remote<number>('eval', { expression: 'window.__clicks' });
  }

  close(): void {
    if (this.targetId) this.remote('close', {});
    this.targetId = undefined;
  }

  /** The gateway's loopback presence answer, read inside the container. */
  presence(): Presence {
    return JSON.parse(execFileSync('docker', ['exec', this.containerId, 'curl', '-fsS',
      'http://127.0.0.1:8932/viewer-presence'], { encoding: 'utf8', timeout: 10000 })) as Presence;
  }

  private remote<T>(op: string, fields: Record<string, string>): T {
    const task = JSON.stringify({ op, token: this.token, targetId: this.targetId, ...fields });
    return JSON.parse(execFileSync('docker', ['exec', '-i', '-e', `BPH_HIDDEN_TASK=${task}`, this.containerId,
      'node', '--input-type=module', '-'], { input: remoteSource, encoding: 'utf8', timeout: 20000 })) as T;
  }
}
