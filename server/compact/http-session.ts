import { randomUUID } from 'node:crypto';
import { Server } from '@modelcontextprotocol/sdk/server/index.js';
import { StreamableHTTPServerTransport } from '@modelcontextprotocol/sdk/server/streamableHttp.js';
import type { Transport } from '@modelcontextprotocol/sdk/shared/transport.js';
import { CallToolRequestSchema, ListToolsRequestSchema, type CallToolRequest, type CallToolResult, type Tool } from '@modelcontextprotocol/sdk/types.js';
import type { IncomingMessage, ServerResponse } from 'node:http';
import { CompactHttpError, type JsonRpcBody } from './http-request.ts';

/** One client's tool engine behind the MCP transport. Implemented by PaneSession. */
export type CompactEngine = {
  listTools(): Tool[];
  callTool(name: string, input: unknown, options: { readonly signal: AbortSignal }): Promise<CallToolResult>;
  close(): unknown;
};
export type CompactSessionFactory = () => CompactEngine | Promise<CompactEngine>;
/**
 * Runs one tool call. The default runs it at once; with BPANE_IDLE_SUSPEND_AFTER_S the gate first wakes a resting
 * browser and keeps it awake until the call settles. Only tool calls pass it: initialize, tools/list and ping never
 * wake the browser.
 */
export type ToolGate = <Result>(work: () => Promise<Result>) => Promise<Result>;
export type CompactHttpSessionOptions = {
  readonly createSession: CompactSessionFactory; readonly onInitialized: (id: string, session: CompactHttpSession) => void;
  readonly onDisposed: (session: CompactHttpSession) => void; readonly onError: (error: Error) => void;
  readonly gate?: ToolGate | undefined;
};
type CallExtra = { readonly signal: AbortSignal; readonly requestId: string | number };

/** One client's protocol/ref state. Closing it never owns Chromium's lifetime. */
export class CompactHttpSession {
  declare activeRequests: number;
  declare lastUsed: number;
  declare closed: boolean;
  declare readonly operations: Set<Promise<CallToolResult>>;
  declare readonly requests: Map<unknown, AbortSignal>;
  declare readonly onDisposed: (session: CompactHttpSession) => void;
  declare readonly onError: (error: Error) => void;
  declare readonly gate: ToolGate;
  declare readonly controller: AbortController;
  declare readonly server: Server;
  declare readonly transport: StreamableHTTPServerTransport;
  declare readonly ready: Promise<void>;
  declare engine?: CompactEngine;
  declare cleanup?: Promise<void>;

  constructor({ createSession, onInitialized, onDisposed, onError, gate = work => work() }: CompactHttpSessionOptions) {
    this.activeRequests = 0;
    this.lastUsed = Date.now();
    this.closed = false;
    this.operations = new Set();
    this.requests = new Map();
    this.onDisposed = onDisposed;
    this.onError = onError;
    this.gate = gate;
    this.controller = new AbortController();
    this.server = new Server({ name: 'browserpane-compact', version: '1.0.0' }, { capabilities: { tools: {} } });
    this.transport = new StreamableHTTPServerTransport({
      sessionIdGenerator: randomUUID, enableJsonResponse: true,
      onsessioninitialized: id => onInitialized(id, this),
    });
    this.server.onclose = () => { this.close(); };
    this.server.onerror = () => onError(new Error('Compact MCP protocol error'));
    // Bangs on `engine`: the SDK only dispatches after connect(), which `ready` below runs after assigning it.
    this.server.setRequestHandler(ListToolsRequestSchema, () => ({ tools: this.engine!.listTools() }));
    this.server.setRequestHandler(CallToolRequestSchema, (request, extra) => this.call(request, extra));
    // Keep this reservation until even a late or failed factory has been disposed.
    this.ready = Promise.resolve().then(createSession).then(async engine => {
      this.engine = engine;
      if (!engine || typeof engine.listTools !== 'function' || typeof engine.callTool !== 'function' || typeof engine.close !== 'function') {
        throw new Error('Invalid compact session implementation');
      }
      // The SDK class implements Transport; only its accessor typings clash with exactOptionalPropertyTypes.
      if (!this.closed) await this.server.connect(this.transport as Transport);
    });
    this.ready.catch(() => {}); // Observed by handle/close; never a detached rejection.
  }

  acquire(): void {
    if (this.closed) throw new CompactHttpError(404, 'Session not found');
    if (this.activeRequests >= 2) throw new CompactHttpError(429, 'Session request limit reached');
    this.activeRequests += 1;
    this.lastUsed = Date.now();
  }

  release(): void { this.activeRequests -= 1; this.lastUsed = Date.now(); }

  async handle(req: IncomingMessage, res: ServerResponse, body: JsonRpcBody | undefined, signal: AbortSignal): Promise<void> {
    await this.ready;
    signal.throwIfAborted();
    if (this.closed) throw new CompactHttpError(404, 'Session not found');
    const id = body?.id;
    if (id !== undefined && this.requests.has(id)) throw new CompactHttpError(409, 'Request ID is already active');
    if (id !== undefined) this.requests.set(id, signal);
    try { await this.transport.handleRequest(req, res, body); }
    finally { if (id !== undefined) this.requests.delete(id); }
  }

  async call(request: CallToolRequest, extra: CallExtra): Promise<CallToolResult> {
    const signal = AbortSignal.any([
      this.controller.signal, extra.signal,
      ...(this.requests.has(extra.requestId) ? [this.requests.get(extra.requestId)!] : []), // has() on this line
    ]);
    signal.throwIfAborted();
    const operation = Promise.resolve().then(() => {
      signal.throwIfAborted();
      return this.gate(() => {
        signal.throwIfAborted(); // the caller may have gone while a resting browser woke
        return this.engine!.callTool(request.params.name, request.params.arguments ?? {}, { signal });
      });
    });
    this.operations.add(operation);
    try { return await operation; }
    finally { this.operations.delete(operation); this.lastUsed = Date.now(); }
  }

  close(): Promise<void> {
    if (this.cleanup) return this.cleanup;
    this.closed = true;
    this.controller.abort(new Error('MCP session closed'));
    this.cleanup = Promise.resolve().then(async () => {
      try { await this.server.close(); }
      catch { this.onError(new Error('Compact MCP protocol cleanup failed')); }
      await this.ready.catch(() => {});
      // A Playwright action may be uncancellable. Do not free its capacity early.
      await Promise.allSettled([...this.operations]);
      if (typeof this.engine?.close === 'function') await this.engine.close();
    }).catch(() => this.onError(new Error('Compact MCP session cleanup failed')))
      .finally(() => this.onDisposed(this));
    return this.cleanup;
  }
}
