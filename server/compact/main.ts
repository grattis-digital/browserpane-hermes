import { randomBytes } from 'node:crypto';
import { setTimeout as delay } from 'node:timers/promises';
import { chromium } from 'playwright-core';
import { CdpAttach } from './attach.ts';
import { forwardDownload } from '../mcp-downloads.ts';
import { SharedBrowser } from './browser.ts';
import { SerialExecutor } from './executor.ts';
import { RequestLedger } from './request-ledger.ts';
import { ObservationStore } from './observations.ts';
import { SharedUploads } from './uploads.ts';
import { ActionSteps } from './action-steps.ts';
import { ActionRunner } from './action-runner.ts';
import { FlowRunner } from './flow-runner.ts';
import { PaneSession } from './session.ts';
import { CompactMcpHttpServer } from './http-server.ts';
import { PaneMetrics } from './metrics.ts';
import type { IdleSuspendClient } from '../idle-suspend/client.ts';
import type { DownloadForwarder } from './contract-types.ts';
import { FocusLease, type BackgroundTabs } from './focus-lease.ts';

export type CompactRuntimeOptions = {
  readonly endpoint?: string; readonly host?: string; readonly port?: number; readonly allowedHosts?: readonly string[];
  readonly downloadDirectory?: string; readonly sharedDirectory?: string; readonly maxTabs?: number;
  readonly backgroundTabs?: string;
  /** Called when the CDP connection closes without close(): Chromium exited or was relaunched. */
  readonly onDisconnected?: () => void;
  /** With BPANE_IDLE_SUSPEND_AFTER_S: keeps the browser awake for the attach, every tool call and every download. */
  readonly idleSuspend?: IdleSuspendClient | undefined;
};

export class CompactRuntime {
  readonly #http: CompactMcpHttpServer;
  readonly #browser: SharedBrowser;
  readonly #executor: SerialExecutor;
  readonly #focus: FocusLease | undefined;
  constructor(http: CompactMcpHttpServer, browser: SharedBrowser, executor: SerialExecutor, focus?: FocusLease) {
    this.#http = http; this.#browser = browser; this.#executor = executor; this.#focus = focus;
  }

  static async create({ endpoint = 'http://127.0.0.1:9222', host = '0.0.0.0', port = 8931,
    allowedHosts = ['browserpane:8931', 'localhost:8931', '127.0.0.1:8931'],
    downloadDirectory = '/shared/downloads', sharedDirectory = '/shared',
    maxTabs = Number(process.env.BPANE_MCP_MAX_TABS ?? 1),
    backgroundTabs = process.env.BPANE_BACKGROUND_TABS || 'throttle', onDisconnected, idleSuspend }: CompactRuntimeOptions = {}): Promise<CompactRuntime> {
    if (!Number.isSafeInteger(maxTabs) || maxTabs < 1 || maxTabs > 16) {
      throw new Error('BPANE_MCP_MAX_TABS must be an integer from 1 to 16.');
    }
    if (backgroundTabs !== 'throttle' && backgroundTabs !== 'run') throw new Error('BPANE_BACKGROUND_TABS must be throttle or run.');
    const mode: BackgroundTabs = backgroundTabs;
    // Read by the patched Playwright (scripts/playwright-patch/focus.ts) for every page it attaches to, from now on.
    // Only this process sets it: the legacy MCP server keeps Playwright's own focus emulation.
    process.env.BPANE_PLAYWRIGHT_FOCUS_EMULATION = mode === 'throttle' ? 'off' : 'on';
    // runtime/start.sh saw DevTools answer before this process started; the attach is bounded (see CdpAttach).
    const listTargets = async (): Promise<unknown> =>
      (await fetch(new URL('/json/list', endpoint), { signal: AbortSignal.timeout(2000) })).json();
    // A browser that rests (or would rest during a restart's attach) cannot answer the attach's set-up commands.
    const attach = () => CdpAttach.run({ connect: timeout => chromium.connectOverCDP(endpoint, { timeout }), listTargets,
      log: line => { console.error(line); }, sleep: ms => delay(ms), now: () => performance.now() });
    const connection = idleSuspend ? await idleSuspend.during('attach', attach) : await attach();
    const context = connection.contexts()[0];
    if (!context) { await connection.close(); throw new Error('Shared Chromium context is missing.'); }
    const pending = CdpAttach.pendingLine(await listTargets().catch(() => undefined), context.pages().length);
    if (pending) console.error(pending);
    // A download continues after the tool call that started it, or starts without one: the browser must not rest under it.
    const forward: DownloadForwarder = idleSuspend
      ? (download, directory) => idleSuspend.during('download', () => forwardDownload(download, directory)) : forwardDownload;
    const browser = new SharedBrowser(connection, context, forward, downloadDirectory, maxTabs);
    browser.start(onDisconnected);
    const executor = new SerialExecutor(8);
    const uploads = new SharedUploads(sharedDirectory);
    const steps = new ActionSteps(browser, uploads);
    const actions = new ActionRunner(browser, steps, () => performance.now());
    const metrics = new PaneMetrics();
    // One lease for all MCP sessions: the executor runs one tool job at a time across them.
    const focus = mode === 'throttle' ? new FocusLease({ open: page => context.newCDPSession(page) }) : undefined;
    const http = new CompactMcpHttpServer({ host, port, allowedHosts,
      toolGate: idleSuspend ? work => idleSuspend.during('tool', work) : undefined, createSession: () => {
      const observations = new ObservationStore({ idFactory: () => randomBytes(9).toString('base64url') });
      const flow = new FlowRunner({ browser, actions, observations });
      return new PaneSession({ browser, executor, actions, flow, observations, ledger: new RequestLedger(64),
        lease: randomBytes(12).toString('base64url'), metrics, focus });
    } });
    return new CompactRuntime(http, browser, executor, focus);
  }

  async start(): ReturnType<CompactMcpHttpServer['start']> { return this.#http.start(); }
  async close(): Promise<void> {
    await this.#http.close();
    this.#executor.close();
    this.#focus?.close();
    await this.#browser.disconnect();
  }
}
