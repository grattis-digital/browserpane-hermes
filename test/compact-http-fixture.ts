import { request as httpRequest, type ClientRequest, type IncomingHttpHeaders } from 'node:http';
import type { TestContext } from 'node:test';
import { setTimeout as delay } from 'node:timers/promises';
import { Client } from '@modelcontextprotocol/sdk/client/index.js';
import { StreamableHTTPClientTransport } from '@modelcontextprotocol/sdk/client/streamableHttp.js';
import type { Transport } from '@modelcontextprotocol/sdk/shared/transport.js';
import type { CallToolResult, Tool } from '@modelcontextprotocol/sdk/types.js';
import { CompactMcpHttpServer, type CompactMcpHttpServerOptions } from '../server/compact/http-server.ts';
import type { CompactEngine } from '../server/compact/http-session.ts';

type HttpState = { created: number; closed: number; readonly calls: Parameters<CompactEngine['callTool']>[]; readonly errors: string[] };
/** Header values as a response reports them, so a received session ID can be sent back unchanged. */
type RequestHeaders = Readonly<Record<string, string | readonly string[] | undefined>>;
export type RawResponse = { readonly status: number | undefined; readonly headers: IncomingHttpHeaders; readonly body: string };

export class CompactHttpFixture {
  static tools: Tool[] = [{ name: 'observe', description: 'Synthetic observation', inputSchema: { type: 'object' } }];
  static result: CallToolResult = { content: [{ type: 'text', text: 'synthetic' }] };
  static init = { jsonrpc: '2.0', id: 1, method: 'initialize', params: {
    protocolVersion: '2025-03-26', capabilities: {}, clientInfo: { name: 'fixture', version: '1' },
  } };
  static call(id: number): { jsonrpc: string; id: number; method: string; params: { name: string; arguments: object } } {
    return { jsonrpc: '2.0', id, method: 'tools/call', params: { name: 'observe', arguments: {} } };
  }
  static deferred(): { promise: Promise<void>; resolve: () => void } {
    let resolve!: () => void; // assigned synchronously by the Promise executor
    const promise = new Promise<void>(done => { resolve = done; }); return { promise, resolve };
  }
  static async until(predicate: () => unknown): Promise<void> {
    for (let attempt = 0; attempt < 100; attempt += 1) {
      if (predicate()) return;
      await delay(10);
    }
    throw new Error('Synthetic condition did not become ready');
  }

  declare readonly t: TestContext;
  declare readonly state: HttpState;
  declare readonly server: CompactMcpHttpServer;
  declare readonly port: number;

  static async create(t: TestContext, options: Partial<CompactMcpHttpServerOptions> = {}): Promise<CompactHttpFixture> {
    const fixture = new CompactHttpFixture();
    const state: HttpState = { created: 0, closed: 0, calls: [], errors: [] };
    const server = new CompactMcpHttpServer({ host: '127.0.0.1', port: 0, allowedHosts: ['localhost'],
      onError: error => state.errors.push(error.message),
      createSession: () => {
        state.created += 1;
        return { listTools: () => this.tools, callTool: async (...args) => { state.calls.push(args); return this.result; },
          close: async () => { state.closed += 1; } };
      }, ...options,
    });
    const address = await server.start();
    if (address === null || typeof address === 'string') throw new Error('Synthetic server did not bind a TCP port');
    const { port } = address;
    server.allowedHosts.add(`127.0.0.1:${port}`); // Exact ephemeral authority, never a wildcard.
    Object.assign(fixture, { t, state, server, port });
    t.after(() => server.close());
    return fixture;
  }

  raw(body: unknown = CompactHttpFixture.init, headers: RequestHeaders = {}, method = 'POST', path = '/mcp'): Promise<RawResponse> {
    return new Promise((resolve, reject) => {
      const req = this.request(headers, method, path, resolve);
      req.on('error', reject); req.end(body === undefined ? undefined : typeof body === 'string' ? body : JSON.stringify(body));
    });
  }

  request(headers: RequestHeaders, method: string, path: string, resolve: (response: RawResponse) => void): ClientRequest {
    const requestHeaders: RequestHeaders = {
      Host: 'localhost', Accept: 'application/json, text/event-stream', 'Content-Type': 'application/json', ...headers,
    };
    const pairs = Object.entries(requestHeaders).flatMap(([name, value]) => [value].flat().flatMap(item => {
      // Node refuses an undefined header value too; refusing it here keeps the raw header list a string list.
      if (item === undefined) throw new TypeError(`Synthetic request header ${name} has no value`);
      return [name, item];
    }));
    return httpRequest({ host: '127.0.0.1', port: this.port, path, method, headers: pairs }, res => {
      const chunks: Buffer[] = []; res.on('data', (chunk: Buffer) => chunks.push(chunk));
      res.on('end', () => resolve({ status: res.statusCode, headers: res.headers, body: Buffer.concat(chunks).toString() }));
    });
  }

  async connect(): Promise<{ client: Client; transport: StreamableHTTPClientTransport }> {
    const client = new Client({ name: 'fixture', version: '1' });
    const transport = new StreamableHTTPClientTransport(new URL(`http://127.0.0.1:${this.port}/mcp`));
    this.t.after(() => client.close());
    // The SDK class implements Transport; only its accessor typings clash with exactOptionalPropertyTypes.
    await client.connect(transport as Transport);
    return { client, transport };
  }
}
