import assert from 'node:assert/strict';
import { createServer, request as forward, type IncomingMessage, type Server, type ServerResponse } from 'node:http';
import type { AddressInfo } from 'node:net';

/** Runs around each forwarded request; `tool` is the tools/call name, undefined for any other MCP message. */
export type WorkflowProxyHook = (tool: string | undefined) => Promise<unknown>;
export type WorkflowProxyHooks = { readonly before?: WorkflowProxyHook; readonly after?: WorkflowProxyHook };

/** Owned-loopback fault injector. Not shipped or configurable as a production proxy. */
export class WorkflowMcpProxy {
  // retarget(), called by the constructor, assigns #target before any request can be handled.
  #server: Server | undefined; #target!: URL; readonly #before: WorkflowProxyHook; readonly #after: WorkflowProxyHook;
  readonly #errors: string[] = []; readonly #calls: string[] = [];
  constructor(target: string, { before = async () => {}, after = async () => {} }: WorkflowProxyHooks = {}) {
    this.retarget(target); this.#before = before; this.#after = after;
  }
  retarget(target: string): void {
    const parsed = new URL(target);
    assert.equal(parsed.hostname, '127.0.0.1'); assert.equal(parsed.protocol, 'http:'); assert.equal(parsed.pathname, '/mcp');
    assert(!parsed.username && !parsed.password && !parsed.search && !parsed.hash); this.#target = parsed;
  }
  async start(): Promise<void> {
    this.#server = createServer((req, res) => {
      this.#handle(req, res).catch((error: unknown) => { this.#errors.push(error instanceof Error ? error.message : String(error)); res.destroy(); });
    });
    this.#server.requestTimeout = 30000;
    // The two bangs: #server was assigned three lines above; only the closure loses that narrowing.
    await new Promise<void>((resolve, reject) => { this.#server!.once('error', reject); this.#server!.listen(0, '127.0.0.1', resolve); });
  }
  // A listening TCP server reports an AddressInfo, never a pipe name or null.
  endpoint(): string { assert(this.#server); return `http://127.0.0.1:${(this.#server.address() as AddressInfo).port}/mcp`; }
  calls(): string[] { return [...this.#calls]; }
  async #handle(req: IncomingMessage, res: ServerResponse): Promise<void> {
    const method = req.method;
    assert.equal(req.url, '/mcp'); assert(method !== undefined && ['POST', 'GET', 'DELETE'].includes(method));
    let body = Buffer.alloc(0);
    for await (const chunk of req) { assert(body.length + chunk.length <= 65536); body = Buffer.concat([body, chunk]); }
    // Owned SDK client traffic only. A tools/call request without params still throws on the next line, as before.
    const message: { method?: unknown; params?: { name: string } } = body.length ? JSON.parse(body.toString()) : {};
    const tool = message.method === 'tools/call' ? message.params!.name : undefined;
    if (tool) { assert(this.#calls.length < 256); this.#calls.push(tool); }
    await this.#before(tool);
    await new Promise<void>((resolve, reject) => {
      const upstream = forward(this.#target, { method, headers: { ...req.headers, host: this.#target.host } }, incoming => {
        // Both statusCode bangs: a response received by http.ClientRequest always carries its status code.
        if (!tool) {
          res.writeHead(incoming.statusCode!, incoming.headers); incoming.pipe(res);
          incoming.once('end', resolve); incoming.once('error', reject); res.once('close', () => { incoming.destroy(); resolve(); });
          return;
        }
        let output = Buffer.alloc(0);
        incoming.on('data', (chunk: Buffer) => {
          if (output.length + chunk.length > 131072) { incoming.destroy(new Error('Owned proxy output limit')); return; }
          output = Buffer.concat([output, chunk]);
        });
        incoming.once('error', reject);
        incoming.once('end', () => {
          this.#after(tool).then(() => { res.writeHead(incoming.statusCode!, incoming.headers); res.end(output); resolve(); }, reject);
        });
      });
      upstream.setTimeout(25000, () => upstream.destroy(new Error('Owned proxy timeout')));
      upstream.once('error', reject); upstream.end(body);
    });
  }
  async close(): Promise<void> {
    if (!this.#server) return;
    const server = this.#server; this.#server = undefined; server.closeAllConnections();
    await new Promise(resolve => server.close(resolve));
    assert.deepEqual(this.#errors, []);
  }
}
