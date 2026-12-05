import assert from 'node:assert/strict';
import { spawn, type ChildProcessByStdio } from 'node:child_process';
import { once } from 'node:events';
import { mkdtemp, mkdir, readFile, readdir, realpath, rm, stat } from 'node:fs/promises';
import { createRequire } from 'node:module';
import { tmpdir } from 'node:os';
import { basename, dirname, join } from 'node:path';
import type { Readable } from 'node:stream';
import { fileURLToPath } from 'node:url';
import { chromium, type BrowserContext, type Page } from 'playwright';
import { Client } from '@modelcontextprotocol/sdk/client/index.js';
import { StreamableHTTPClientTransport } from '@modelcontextprotocol/sdk/client/streamableHttp.js';
import type { Transport } from '@modelcontextprotocol/sdk/shared/transport.js';

/** The owned loopback fixture a session is confined to. */
export type SessionFixture = { origin(): string; url(kind: string): string };
export type SessionMetadata = {
  readonly chromium: string; readonly playwright: unknown; readonly clientSdk: unknown; readonly transport: string; readonly engine: string;
  readonly browser: { readonly headless: boolean; readonly sandbox: boolean; readonly viewport: { readonly width: number; readonly height: number };
    readonly dpr: number; readonly extraArgs: string[]; readonly shutdownOwner: string };
  readonly mcp: Readonly<Record<string, unknown>>; readonly connectMs: number; readonly freshProfile: boolean;
};

/** Owns a fresh browser/profile and the actual pinned MCP CLI; accepts no existing endpoints. */
export class McpBaselineSession {
  #temporary: string | undefined;
  // start() assigns #temporaryReal and #launch() assigns #metadata before any other method reads them; neither is ever cleared.
  #temporaryReal!: string;
  #context: BrowserContext | undefined;
  #child: ChildProcessByStdio<null, null, Readable> | undefined;
  #transport: StreamableHTTPClientTransport | undefined;
  #client: Client | undefined;
  #metadata!: SessionMetadata;
  #endpoint: string | undefined;
  readonly #blockedRequests: string[] = [];
  readonly #errors: string[] = [];
  static async deadline<Result>(operation: () => Result | PromiseLike<Result>, milliseconds = 3000): Promise<Result> {
    let timer: NodeJS.Timeout | undefined;
    try {
      return await Promise.race([Promise.resolve().then(operation), new Promise<never>((_, reject) => {
        timer = setTimeout(() => reject(new Error('Owned MCP cleanup operation exceeded deadline')), milliseconds);
      })]);
    } finally { clearTimeout(timer); }
  }
  async start(fixture: SessionFixture, { engine = 'playwright' }: { readonly engine?: string } = {}): Promise<void> {
    assert(!this.#temporary, 'Use restart only for an already owned browser');
    this.#temporary = await mkdtemp(join(tmpdir(), 'bpane-mcp-baseline-'));
    this.#temporaryReal = await realpath(this.#temporary);
    await mkdir(join(this.#temporaryReal, 'artifacts'));
    await this.#launch(fixture, engine);
  }
  async #launch(fixture: SessionFixture, engine: string): Promise<void> {
    assert(['playwright', 'compact'].includes(engine));
    const require = createRequire(import.meta.url);
    assert.equal(require('@playwright/mcp/package.json').version, '0.0.68', 'Requalify the benchmark when updating MCP');
    const manifest: { version?: unknown } = JSON.parse(await readFile(new URL('../node_modules/@modelcontextprotocol/sdk/package.json', import.meta.url), 'utf8'));
    const sdk = manifest.version;
    assert.equal(sdk, '1.32.2', 'Requalify the benchmark when updating the MCP client SDK');
    // start() and restart() establish #temporary before calling #launch().
    const profile = join(this.#temporary!, 'profile'), output = join(this.#temporaryReal, 'artifacts');
    const args = ['--remote-debugging-port=0', '--remote-debugging-address=127.0.0.1', '--disable-background-networking'];
    this.#context = await chromium.launchPersistentContext(profile, { executablePath: chromium.executablePath(),
      headless: true, chromiumSandbox: true, viewport: { width: 1280, height: 720 }, deviceScaleFactor: 1,
      serviceWorkers: 'block', handleSIGINT: false, handleSIGTERM: false, handleSIGHUP: false, args, timeout: 20000 });
    // Pinned Playwright returns the owning Browser for a persistent context; null would still throw here, as before.
    const version = this.#context.browser()!.version();
    assert.match(version, /^146\./, 'Only the installed pinned Chromium146 is qualified');
    await this.#context.route('**/*', route => {
      if (new URL(route.request().url()).origin === fixture.origin()) return route.continue();
      this.#blockedRequests.push(route.request().url()); return route.abort('blockedbyclient');
    });
    this.#context.on('page', page => page.on('pageerror', error => this.#errors.push(error.message)));
    for (const page of this.#context.pages()) page.on('pageerror', error => this.#errors.push(error.message));
    const [rawPort] = (await readFile(join(profile, 'DevToolsActivePort'), 'utf8')).split('\n');
    // String.prototype.split always returns at least one element.
    assert.match(rawPort!, /^\d+$/); const port = Number(rawPort); assert(port > 0 && port <= 65535);
    const cli = join(dirname(require.resolve('@playwright/mcp/package.json')), 'cli.js');
    const mcpArgs = engine === 'compact' ? [fileURLToPath(new URL('./mcp-compact-session.ts', import.meta.url)),
      `http://127.0.0.1:${port}`, output] : [cli, '--host', '127.0.0.1', '--port', '0', '--cdp-endpoint', `http://127.0.0.1:${port}`,
      '--shared-browser-context', '--caps', 'vision,pdf', '--codegen', 'none', '--output-dir', output,
      '--allowed-origins', fixture.origin(), '--block-service-workers'];
    this.#child = spawn(process.execPath, mcpArgs, { cwd: this.#temporary, stdio: ['ignore', 'ignore', 'pipe'],
      env: { PATH: process.env.PATH, LANG: 'C.UTF-8' } });
    const endpoint = await this.#waitForEndpoint();
    this.#endpoint = endpoint + '/mcp';
    this.#client = new Client({ name: 'isolated-mcp-baseline', version: '1.0.0' });
    this.#transport = new StreamableHTTPClientTransport(new URL(endpoint + '/mcp'));
    // The SDK class declares `get sessionId(): string | undefined`, which exactOptionalPropertyTypes
    // rejects against Transport's `sessionId?: string`; it is the SDK's own Transport implementation.
    const started = performance.now(); await this.#client.connect(this.#transport as Transport, { timeout: 10000 });
    this.#metadata = { chromium: version, playwright: require('playwright/package.json').version,
      clientSdk: sdk, transport: 'Separate owned MCP child / StreamableHTTP / CDP, loopback only', engine,
      browser: { headless: true, sandbox: true, viewport: { width: 1280, height: 720 }, dpr: 1, extraArgs: args,
        shutdownOwner: 'Benchmark AbortController; Playwright automatic process-exit signal handlers disabled' },
      mcp: engine === 'playwright' ? { version: '0.0.68', sharedBrowserContext: true, capabilities: ['vision', 'pdf'], codegen: 'none',
        snapshotMode: 'incremental (default)', initPageDownloadHook: false } : { implementation: 'server/compact', sharedBrowserContext: true,
        snapshotMode: 'bounded full/delta, paginated for equal-information observations', downloadEventHook: true },
      connectMs: performance.now() - started, freshProfile: true };
  }
  #waitForEndpoint(): Promise<string> {
    // #launch() assigns #child on the line before it calls this.
    const child = this.#child!;
    return new Promise<string>((resolve, reject) => {
      let output = '';
      const finish = (error: Error | null, endpoint?: string): void => {
        clearTimeout(timer); child.stderr.off('data', read); child.off('error', fail); child.off('exit', exited);
        // A null error is only ever paired with the regex's mandatory capture group below.
        if (error) reject(error); else resolve(endpoint!);
      };
      const fail = (error: Error) => finish(error), exited = (code: number | null) => finish(new Error(`MCP exited before readiness: ${code}`));
      const read = (chunk: Buffer | string): void => {
        output = (output + chunk).slice(-8192);
        const match = output.match(/Listening on (http:\/\/(?:localhost|127\.0\.0\.1):\d+)/);
        if (match) finish(null, match[1]);
      };
      const timer = setTimeout(() => finish(new Error('Owned MCP endpoint did not start within10s')), 10000);
      child.stderr.on('data', read); child.once('error', fail); child.once('exit', exited);
    });
  }
  // The #child and #context bangs in the accessors below: #launch() assigns both before #client and #endpoint, and a
  // session that was never started (or is mid-restart) still throws on these reads exactly as before.
  client(): Client { assert(this.#client); assert.equal(this.#child!.exitCode, null, 'Owned MCP process exited'); return this.#client; }
  metadata(): SessionMetadata { return this.#metadata; }
  endpoint(): string { assert(this.#endpoint && this.#child!.exitCode === null); return this.#endpoint; }
  artifactDirectory(): string { assert(this.#temporaryReal); return join(this.#temporaryReal, 'artifacts'); }
  // The length assertion establishes pages()[0].
  initialPage(): Page { assert.equal(this.#context!.pages().length, 1); return this.#context!.pages()[0]!; }
  async restart(fixture: SessionFixture): Promise<void> {
    assert(this.#temporary && this.#metadata.engine === 'compact');
    assert.equal(await realpath(this.#temporary), this.#temporaryReal);
    this.assertHealthy(); await this.#stop();
    this.#client = undefined; this.#transport = undefined; this.#context = undefined; this.#child = undefined;
    await this.#launch(fixture, 'compact');
  }
  async artifactFiles(): Promise<string[]> {
    assert(this.#temporary);
    return (await readdir(join(this.#temporary, 'artifacts'), { withFileTypes: true }))
      .filter(entry => entry.isFile()).map(entry => entry.name).sort();
  }
  async readArtifact(name: unknown): Promise<string> {
    assert(this.#temporary && typeof name === 'string' && name === basename(name) && !name.startsWith('.'));
    const directory = await realpath(join(this.#temporary, 'artifacts'));
    assert.equal(directory, join(this.#temporaryReal, 'artifacts'));
    const path = await realpath(join(directory, name));
    assert.equal(dirname(path), directory, 'Read only this owned fixture artifact directory');
    const info = await stat(path); assert(info.isFile() && info.size <= 32768);
    return readFile(path, 'utf8');
  }
  async page(fixture: SessionFixture, kind: string): Promise<Page> {
    const pages = this.#context!.pages().filter(page => page.url() === fixture.url(kind));
    // The length assertion establishes pages[0].
    assert.equal(pages.length, 1, 'Exactly one owned fixture page must exist'); return pages[0]!;
  }
  assertHealthy(): void { assert.deepEqual(this.#blockedRequests, [], 'Unexpected browser network request'); assert.deepEqual(this.#errors, []); }
  async #stop(): Promise<void> {
    const failures: unknown[] = [];
    const attempt = async (operation: () => Promise<unknown>): Promise<void> => { try { await operation(); } catch (error) { failures.push(error); } };
    await attempt(() => McpBaselineSession.deadline(async () => { if (this.#transport?.sessionId) await this.#transport.terminateSession(); }));
    await attempt(() => McpBaselineSession.deadline(async () => { await this.#client?.close(); }));
    await attempt(async () => {
      if (!this.#child || this.#child.exitCode !== null || this.#child.signalCode !== null) return;
      const exited = once(this.#child, 'exit'); this.#child.kill('SIGTERM');
      // The guard two lines above established #child; only the timer closure loses that narrowing.
      const timer = setTimeout(() => this.#child!.kill('SIGKILL'), 3000);
      try { await exited; } finally { clearTimeout(timer); }
    });
    await attempt(async () => { await this.#context?.close(); });
    if (failures.length) throw new AggregateError(failures, 'Owned MCP benchmark cleanup failed');
  }
  async close(): Promise<void> {
    // Never delete the profile/artifacts if stopping the owned processes failed.
    await this.#stop();
    if (!this.#temporary) return;
    assert(basename(this.#temporary).startsWith('bpane-mcp-baseline-'));
    assert.equal(await realpath(this.#temporary), this.#temporaryReal);
    await rm(this.#temporary, { recursive: true }); this.#temporary = undefined;
  }
}
