import runtimeAssert from 'node:assert/strict';
import RuntimeWebSocket from 'ws';

// Type names carry the RuntimeCdp prefix because this file shares one module scope with the script appended to it.
/** DevTools HTTP descriptors and replies of the approved methods, reduced to the fields the fixtures read.
 * They describe the owned loopback Chromium; nothing here validates them beyond the assertions at each use. */
export type RuntimeCdpVersion = { readonly webSocketDebuggerUrl: string };
export type RuntimeCdpTarget = { readonly id: string; readonly type: string; readonly url: string; readonly webSocketDebuggerUrl: string };
export type RuntimeCdpReplies = {
  'Runtime.evaluate': { result: { value?: unknown }; exceptionDetails?: unknown };
  'SystemInfo.getProcessInfo': { processInfo: { type: string; id: number }[] };
  'Target.createTarget': { targetId: string };
  'Target.activateTarget': object;
  'Network.getCookies': { cookies: { name: string; value: string }[] };
  'Network.setCookie': { success: boolean };
};
/** The part of a `ws` socket this helper drives; the unit test substitutes an in-memory double. */
export type RuntimeCdpSocket = {
  readonly readyState: number;
  on(event: string, listener: (data: { toString(): string }) => void): RuntimeCdpSocket;
  once(event: string, listener: (error: unknown) => void): unknown;
  send(data: string, callback: (error?: Error | null) => void): void;
  terminate(): void;
};
type RuntimeCdpPending = { resolve: (value: unknown) => void; reject: (reason: unknown) => void; timer: ReturnType<typeof setTimeout> };
type RuntimeCdpMessage = { id?: unknown; error?: unknown; result?: unknown };

/** Concatenated into disposable-runtime helpers; never initializes a Playwright context. */
export class RuntimeCdp {
  declare readonly socket: RuntimeCdpSocket;
  sequence = 0;
  // Keyed by our own numeric sequence; looked up with whatever id the peer echoes back.
  pending = new Map<unknown, RuntimeCdpPending>();
  static methods = new Set(['Runtime.evaluate', 'SystemInfo.getProcessInfo', 'Target.createTarget',
    'Target.activateTarget', 'Network.getCookies', 'Network.setCookie']);

  static json(path: '/json/version'): Promise<RuntimeCdpVersion>;
  static json(path: '/json/list'): Promise<RuntimeCdpTarget[]>;
  static async json(path: string): Promise<unknown> {
    runtimeAssert(['/json/list', '/json/version'].includes(path));
    const response = await fetch(`http://127.0.0.1:9222${path}`, { signal: AbortSignal.timeout(3000) });
    runtimeAssert(response.ok);
    const text = await response.text(); runtimeAssert(text.length < 1024 * 1024, 'Oversized fixture CDP metadata');
    return JSON.parse(text);
  }
  static async browser(): Promise<RuntimeCdp> { return this.connect((await this.json('/json/version')).webSocketDebuggerUrl); }
  static async pages(): Promise<RuntimeCdpTarget[]> { return (await this.json('/json/list')).filter(page => page.type === 'page'); }
  static async pageByUrl(url: string): Promise<{ page: RuntimeCdp; id: string }> {
    const matches = (await this.pages()).filter(page => page.url === url);
    runtimeAssert.equal(matches.length, 1, 'Exactly one already-existing owned fixture page is required');
    // Exactly one match was asserted on the line above.
    return { page: await this.connect(matches[0]!.webSocketDebuggerUrl), id: matches[0]!.id };
  }
  static async connect(value: string): Promise<RuntimeCdp> {
    const endpoint = new URL(value);
    runtimeAssert.equal(endpoint.protocol, 'ws:'); runtimeAssert.equal(endpoint.hostname, '127.0.0.1');
    runtimeAssert.equal(endpoint.port, '9222'); runtimeAssert.equal(endpoint.username + endpoint.password, '');
    runtimeAssert.match(endpoint.pathname, /^\/devtools\/(page|browser)\/[a-zA-Z0-9-]+$/);
    const client = new RuntimeCdp(new RuntimeWebSocket(endpoint, { maxPayload: 1024 * 1024 }));
    await new Promise<void>((resolve, reject) => {
      const timer = setTimeout(() => { client.close(); reject(new Error('Fixture CDP connection timed out')); }, 3000);
      client.socket.once('open', () => { clearTimeout(timer); resolve(); });
      client.socket.once('error', error => { clearTimeout(timer); reject(error); });
    });
    return client;
  }
  static async until(check: () => unknown, message: string): Promise<void> {
    const deadline = Date.now() + 15000;
    do {
      try { if (await check()) return; } catch { /* A lazily restored document may still be creating its context. */ }
      await new Promise(resolve => setTimeout(resolve, 100));
    } while (Date.now() < deadline);
    throw new Error(message);
  }
  constructor(socket: RuntimeCdpSocket) {
    this.socket = socket;
    socket.on('message', data => {
      try {
        const message: RuntimeCdpMessage = JSON.parse(data.toString()), pending = this.pending.get(message.id);
        if (!pending) return;
        this.pending.delete(message.id); clearTimeout(pending.timer);
        if (message.error) pending.reject(new Error('Fixture CDP command failed'));
        else pending.resolve(message.result);
      } catch { this.close(); }
    });
    const failed = () => {
      for (const item of this.pending.values()) { clearTimeout(item.timer); item.reject(new Error('Fixture CDP disconnected')); }
      this.pending.clear();
    };
    socket.on('error', failed).on('close', failed);
  }
  send<M extends keyof RuntimeCdpReplies>(method: M, params?: object): Promise<RuntimeCdpReplies[M]>;
  send(method: string, params?: object): Promise<unknown>;
  async send(method: string, params: object = {}): Promise<unknown> {
    runtimeAssert(RuntimeCdp.methods.has(method), 'Unapproved fixture CDP method');
    runtimeAssert(this.pending.size < 8, 'Fixture CDP concurrency limit');
    runtimeAssert.equal(this.socket.readyState, RuntimeWebSocket.OPEN);
    const id = ++this.sequence;
    return new Promise((resolve, reject) => {
      const finish = (error: unknown) => { clearTimeout(timer); this.pending.delete(id); reject(error); };
      const timer = setTimeout(() => finish(new Error('Fixture CDP command timed out')), 3000);
      this.pending.set(id, { resolve, reject, timer });
      try { this.socket.send(JSON.stringify({ id, method, params }), error => { if (error) finish(error); }); }
      catch (error) { finish(error); }
    });
  }
  async evaluate<R, A = undefined>(read: (value: A) => R, value?: A): Promise<Awaited<R>> {
    const response = await this.send('Runtime.evaluate', {
      expression: `(${read})(${JSON.stringify(value)})`, returnByValue: true, awaitPromise: true,
    });
    runtimeAssert(!response.exceptionDetails, 'Synthetic state query failed');
    // returnByValue hands back a structured copy of what `read` itself returned in the page.
    return response.result.value as Awaited<R>;
  }
  close(): void { this.socket.terminate(); }
}
