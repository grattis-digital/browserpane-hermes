import test from 'node:test';
import assert from 'node:assert/strict';
import { once } from 'node:events';
import { chromium } from 'playwright-core';
import { WebSocketServer } from 'ws';
import type { WebSocket } from 'ws';

type CdpMessage = { id: number; method: string; sessionId?: string };

/**
 * A synthetic DevTools endpoint with one open page whose renderer does not answer until release(), like a tab
 * that is busy, blocked, showing a dialog, crashed or discarded when the engine attaches.
 */
class StuckPageBrowser {
  readonly pageCommands: string[] = [];
  readonly #server: WebSocketServer;
  readonly #held: { socket: WebSocket; message: CdpMessage }[] = [];
  #released = false;
  constructor(server: WebSocketServer) { this.#server = server; }

  static async start(): Promise<StuckPageBrowser> {
    const server = new WebSocketServer({ host: '127.0.0.1', port: 0 });
    await once(server, 'listening');
    const browser = new StuckPageBrowser(server);
    server.on('connection', socket => socket.on('message', data => { browser.#receive(socket, String(data)); }));
    return browser;
  }

  get url(): string {
    const address = this.#server.address();
    assert(typeof address === 'object' && address !== null);
    return `ws://127.0.0.1:${address.port}/devtools/browser/synthetic`;
  }

  /** The renderer answers: every held and later page command gets its reply. */
  release(): void {
    this.#released = true;
    for (const { socket, message } of this.#held.splice(0)) this.#reply(socket, message);
  }

  async close(): Promise<void> {
    for (const client of this.#server.clients) client.terminate();
    await new Promise<void>(resolve => { this.#server.close(() => { resolve(); }); });
  }

  #receive(socket: WebSocket, text: string): void {
    const parsed: unknown = JSON.parse(text);
    assert(typeof parsed === 'object' && parsed !== null && 'id' in parsed && 'method' in parsed);
    const { id, method } = parsed, sessionId = 'sessionId' in parsed ? parsed.sessionId : undefined;
    assert(typeof id === 'number' && typeof method === 'string');
    const message: CdpMessage = typeof sessionId === 'string' ? { id, method, sessionId } : { id, method };
    if (message.sessionId === 'page-session') {
      this.pageCommands.push(method);
      if (!this.#released) { this.#held.push({ socket, message }); return; }
    }
    if (method === 'Target.setAutoAttach' && !message.sessionId) {
      // Chromium announces open targets before it answers setAutoAttach.
      socket.send(JSON.stringify({ method: 'Target.attachedToTarget', params: { sessionId: 'page-session', waitingForDebugger: false,
        targetInfo: { targetId: 'page-target', type: 'page', title: '', url: 'https://synthetic.test/', attached: true,
          canAccessOpener: false, browserContextId: 'default-context' } } }));
    }
    this.#reply(socket, message);
  }

  #reply(socket: WebSocket, { id, method, sessionId }: CdpMessage): void {
    const results: Record<string, unknown> = {
      'Browser.getVersion': { protocolVersion: '1.3', product: 'Chrome/156.0.0.0', revision: '@0',
        userAgent: 'Mozilla/5.0 (X11; Linux aarch64) Chrome/156.0.0.0 Safari/537.36', jsVersion: '15.6' },
      'Target.getTargetInfo': { targetInfo: { targetId: 'browser', type: 'browser', title: '', url: '', attached: true, canAccessOpener: false } },
      'Page.getFrameTree': { frameTree: { frame: { id: 'page-target', loaderId: 'loader', url: 'https://synthetic.test/',
        domainAndRegistry: 'synthetic.test', securityOrigin: 'https://synthetic.test', mimeType: 'text/html',
        secureContextType: 'Secure', crossOriginIsolatedContextType: 'NotIsolated', gatedAPIFeatures: [] } } },
      'Page.addScriptToEvaluateOnNewDocument': { identifier: '1' },
      'Page.createIsolatedWorld': { executionContextId: 2 },
    };
    socket.send(JSON.stringify({ id, result: results[method] ?? {}, ...(sessionId ? { sessionId } : {}) }));
  }
}

test('patched connectOverCDP waits for a stuck page half its timeout, then attaches; the page joins when it answers', async () => {
  const browser = await StuckPageBrowser.start();
  try {
    const started = performance.now();
    const connection = await chromium.connectOverCDP(browser.url, { timeout: 4000 });
    const elapsed = performance.now() - started;
    assert(elapsed >= 1900 && elapsed < 3900, `attach returned after ${Math.round(elapsed)} ms`);
    assert(browser.pageCommands.includes('Page.enable'), 'the attach asked the page to initialise');
    const context = connection.contexts()[0];
    assert(context);
    assert.equal(context.pages().length, 0);
    const joined = context.waitForEvent('page', { timeout: 3000 });
    browser.release();
    const page = await joined;
    assert.equal(page.url(), 'https://synthetic.test/');
    assert.equal(context.pages().length, 1);
    await connection.close();
  } finally { await browser.close(); }
});

test('without a timeout the upstream wait is unchanged: a stuck page holds the attach', async () => {
  const browser = await StuckPageBrowser.start();
  try {
    let settled = false;
    const attach = chromium.connectOverCDP(browser.url, { timeout: 0 }).finally(() => { settled = true; });
    attach.catch(() => undefined);
    await new Promise(resolve => setTimeout(resolve, 1500));
    assert(browser.pageCommands.includes('Page.enable'));
    assert.equal(settled, false);
    browser.release();
    const connection = await attach;
    assert.equal(connection.contexts()[0]?.pages().length, 1);
    await connection.close();
  } finally { await browser.close(); }
});

test('page set-up enables focus emulation unless the engine asked Playwright to leave it to the engine', async () => {
  const attach = async (setting: string | undefined): Promise<string[]> => {
    const browser = await StuckPageBrowser.start();
    const previous = process.env.BPANE_PLAYWRIGHT_FOCUS_EMULATION;
    if (setting === undefined) delete process.env.BPANE_PLAYWRIGHT_FOCUS_EMULATION;
    else process.env.BPANE_PLAYWRIGHT_FOCUS_EMULATION = setting;
    try {
      browser.release();
      const connection = await chromium.connectOverCDP(browser.url, { timeout: 4000 });
      assert.equal(connection.contexts()[0]?.pages().length, 1);
      await connection.close();
      return browser.pageCommands;
    } finally {
      if (previous === undefined) delete process.env.BPANE_PLAYWRIGHT_FOCUS_EMULATION;
      else process.env.BPANE_PLAYWRIGHT_FOCUS_EMULATION = previous;
      await browser.close();
    }
  };
  for (const setting of [undefined, 'on']) assert((await attach(setting)).includes('Emulation.setFocusEmulationEnabled'), String(setting));
  const off = await attach('off');
  assert(off.includes('Page.enable'), 'the page was still set up');
  assert(!off.includes('Emulation.setFocusEmulationEnabled'));
});
