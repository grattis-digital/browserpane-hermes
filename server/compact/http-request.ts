import type { IncomingMessage, ServerResponse } from 'node:http';

/** One parsed JSON-RPC message object; only its optional `id` is read before the SDK validates it. */
export type JsonRpcBody = { readonly id?: unknown };

/** Bounded HTTP admission and body reading, before the SDK sees any payload. */
export class CompactHttpError extends Error {
  declare readonly status: number;
  constructor(status: number, message: string) { super(message); this.status = status; }
}

export class CompactHttpRequest {
  declare readonly req: IncomingMessage;
  declare readonly res: ServerResponse;
  declare readonly controller: AbortController;
  declare readonly disconnected: () => void;
  declare readonly timer: NodeJS.Timeout;

  constructor(req: IncomingMessage, res: ServerResponse, timeoutMs: number) {
    this.req = req;
    this.res = res;
    this.controller = new AbortController();
    this.disconnected = () => {
      if (!res.writableFinished) this.controller.abort(new CompactHttpError(499, 'Client disconnected'));
    };
    res.once('close', this.disconnected);
    this.timer = setTimeout(() => this.controller.abort(new CompactHttpError(504, 'Request deadline exceeded')), timeoutMs);
    this.timer.unref();
  }

  static validate(req: IncomingMessage, allowedHosts: ReadonlySet<string>): void {
    // Bangs: `index` comes from this same array, and exactly one Host header means headers.host is that string.
    const hosts = req.rawHeaders.filter((_, index) => index % 2 === 0 && req.rawHeaders[index]!.toLowerCase() === 'host');
    if (hosts.length !== 1 || !allowedHosts.has(req.headers.host!)) throw new CompactHttpError(403, 'Host is not allowed');
    if ('origin' in req.headers) throw new CompactHttpError(403, 'Browser origins are not allowed');
    if (req.url !== '/mcp') throw new CompactHttpError(404, 'Not found');
    if (!['POST', 'DELETE'].includes(req.method ?? '')) throw new CompactHttpError(405, 'Method not allowed');
    if (req.headers['content-encoding']) throw new CompactHttpError(415, 'Content encoding is not supported');
  }

  static fail(res: ServerResponse, error: unknown): void {
    if (res.destroyed || res.writableEnded) return;
    if (res.headersSent) { res.destroy(); return; }
    const status = error instanceof CompactHttpError ? error.status : 500;
    if (status === 499) { res.destroy(); return; }
    res.writeHead(status, {
      'Content-Type': 'application/json', 'Cache-Control': 'no-store', Connection: 'close',
      ...(status === 405 ? { Allow: 'POST, DELETE' } : {}),
      ...(status === 429 ? { 'Retry-After': '1' } : {}),
    });
    res.end(JSON.stringify({ jsonrpc: '2.0', id: null, error: {
      code: -32000, message: error instanceof CompactHttpError ? error.message : 'Internal server error',
    } }));
  }

  async wait<Result>(promise: Promise<Result>): Promise<Result> {
    const signal = this.controller.signal;
    if (signal.aborted) { promise.catch(() => {}); throw signal.reason; }
    let abort!: () => void; // assigned synchronously by the Promise executor below
    const cancelled = new Promise<never>((_, reject) => {
      abort = () => reject(signal.reason);
      signal.addEventListener('abort', abort, { once: true });
    });
    try { return await Promise.race([promise, cancelled]); }
    finally { signal.removeEventListener('abort', abort); }
  }

  async readBody(timeoutMs: number, maxBytes = 64 * 1024): Promise<JsonRpcBody | undefined> {
    if (Number(this.req.headers['content-length']) > maxBytes) throw new CompactHttpError(413, 'Request body is too large');
    const chunks: Buffer[] = [];
    let size = 0;
    const body = await new Promise<Buffer>((resolve, reject) => {
      // An explicit outcome: an abort reason is caller-chosen and may be falsy, so it cannot double as "no error".
      const finish = (outcome: { readonly body: Buffer } | { readonly error: unknown }): void => {
        clearTimeout(timer);
        this.req.off('data', data).off('end', end).off('error', failure).off('aborted', aborted);
        this.controller.signal.removeEventListener('abort', cancelled);
        if ('error' in outcome) { this.req.pause(); reject(outcome.error); } else resolve(outcome.body);
      };
      const data = (chunk: Buffer): void => {
        size += chunk.length;
        if (size > maxBytes) return finish({ error: new CompactHttpError(413, 'Request body is too large') });
        chunks.push(chunk);
      };
      const end = () => finish({ body: Buffer.concat(chunks, size) });
      const failure = () => finish({ error: new CompactHttpError(400, 'Request body failed') });
      const aborted = () => finish({ error: new CompactHttpError(499, 'Client disconnected') });
      const cancelled = () => finish({ error: this.controller.signal.reason });
      const timer = setTimeout(() => finish({ error: new CompactHttpError(408, 'Request body deadline exceeded') }), timeoutMs);
      timer.unref();
      this.req.on('data', data).once('end', end).once('error', failure).once('aborted', aborted);
      this.controller.signal.addEventListener('abort', cancelled, { once: true });
      if (this.controller.signal.aborted) cancelled();
    });
    if (this.req.method === 'DELETE') {
      if (body.length) throw new CompactHttpError(400, 'DELETE must not contain a body');
      return undefined;
    }
    try {
      const parsed: unknown = JSON.parse(body.toString('utf8'));
      if (!parsed || typeof parsed !== 'object' || Array.isArray(parsed)) throw new Error('Not one message');
      return parsed;
    } catch { throw new CompactHttpError(400, 'Expected one JSON-RPC message'); }
  }

  dispose(): void {
    clearTimeout(this.timer);
    this.res.off('close', this.disconnected);
  }
}
