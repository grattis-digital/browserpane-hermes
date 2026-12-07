import { randomBytes } from 'node:crypto';
import { chromium } from 'playwright-core';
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

export type CompactRuntimeOptions = {
  readonly endpoint?: string; readonly host?: string; readonly port?: number; readonly allowedHosts?: readonly string[];
  readonly downloadDirectory?: string; readonly sharedDirectory?: string; readonly maxTabs?: number;
  /** Called when the CDP connection closes without close(): Chromium exited or was relaunched. */
  readonly onDisconnected?: () => void;
};

export class CompactRuntime {
  /**
   * Budget for the first attach, after runtime/start.sh saw DevTools answer. Playwright waits for every open page,
   * so it grows with the tabs a restarted browser restores and loads at the same time (and on a Pi with the
   * extensions starting); exceeding it ends the container, which then restores the same tabs again.
   */
  static readonly attachTimeoutMs = 60_000;
  readonly #http: CompactMcpHttpServer;
  readonly #browser: SharedBrowser;
  readonly #executor: SerialExecutor;
  constructor(http: CompactMcpHttpServer, browser: SharedBrowser, executor: SerialExecutor) { this.#http = http; this.#browser = browser; this.#executor = executor; }

  static async create({ endpoint = 'http://127.0.0.1:9222', host = '0.0.0.0', port = 8931,
    allowedHosts = ['browserpane:8931', 'localhost:8931', '127.0.0.1:8931'],
    downloadDirectory = '/shared/downloads', sharedDirectory = '/shared',
    maxTabs = Number(process.env.BPANE_MCP_MAX_TABS ?? 1), onDisconnected }: CompactRuntimeOptions = {}): Promise<CompactRuntime> {
    if (!Number.isSafeInteger(maxTabs) || maxTabs < 1 || maxTabs > 16) {
      throw new Error('BPANE_MCP_MAX_TABS must be an integer from 1 to 16.');
    }
    const connection = await chromium.connectOverCDP(endpoint, { timeout: CompactRuntime.attachTimeoutMs });
    const context = connection.contexts()[0];
    if (!context) { await connection.close(); throw new Error('Shared Chromium context is missing.'); }
    const browser = new SharedBrowser(connection, context, forwardDownload, downloadDirectory, maxTabs);
    browser.start(onDisconnected);
    const executor = new SerialExecutor(8);
    const uploads = new SharedUploads(sharedDirectory);
    const steps = new ActionSteps(browser, uploads);
    const actions = new ActionRunner(browser, steps, () => performance.now());
    const metrics = new PaneMetrics();
    const http = new CompactMcpHttpServer({ host, port, allowedHosts, createSession: () => {
      const observations = new ObservationStore({ idFactory: () => randomBytes(9).toString('base64url') });
      const flow = new FlowRunner({ browser, actions, observations });
      return new PaneSession({ browser, executor, actions, flow, observations, ledger: new RequestLedger(64),
        lease: randomBytes(12).toString('base64url'), metrics });
    } });
    return new CompactRuntime(http, browser, executor);
  }

  async start(): ReturnType<CompactMcpHttpServer['start']> { return this.#http.start(); }
  async close(): Promise<void> {
    await this.#http.close();
    this.#executor.close();
    await this.#browser.disconnect();
  }
}
