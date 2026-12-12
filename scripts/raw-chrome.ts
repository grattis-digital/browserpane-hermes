import { spawn, type ChildProcess } from 'node:child_process';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

type Reply = { id?: number; result?: unknown; error?: unknown; method?: string };
type Waiter = { resolve(value: unknown): void; reject(error: Error): void; method: string };

/** One page of a RawChrome, addressed through its flat CDP session. */
export class RawPage {
  readonly targetId: string;
  private readonly chrome: RawChrome;
  private readonly sessionId: string;

  constructor(chrome: RawChrome, targetId: string, sessionId: string) {
    this.chrome = chrome; this.targetId = targetId; this.sessionId = sessionId;
  }

  call(method: string, params: Record<string, unknown> = {}): Promise<unknown> {
    return this.chrome.call(method, params, this.sessionId);
  }

  /** Evaluates an expression in the page and returns its JSON value. */
  async evaluate<T>(expression: string): Promise<T> {
    const reply = await this.call('Runtime.evaluate', { expression, returnByValue: true, awaitPromise: true }) as
      { result: { value: T }; exceptionDetails?: unknown };
    if (reply.exceptionDetails) throw new Error('Page evaluation failed: ' + JSON.stringify(reply.exceptionDetails));
    return reply.result.value;
  }
}

/**
 * A fresh, disposable headless Chrome driven over raw CDP. Playwright emulates
 * focus, which keeps every page it opens visible; a page here is hidden as in
 * a real window, by bringing another tab to the front.
 */
export class RawChrome {
  private readonly child: ChildProcess;
  private readonly socket: WebSocket;
  private readonly profile: string;
  private readonly pending = new Map<number, Waiter>();
  private sequence = 0;

  private constructor(child: ChildProcess, socket: WebSocket, profile: string) {
    this.child = child; this.socket = socket; this.profile = profile;
    socket.onmessage = event => this.receive(JSON.parse(String(event.data)) as Reply);
  }

  static async launch(executable: string, args: readonly string[]): Promise<RawChrome> {
    const profile = mkdtempSync(join(tmpdir(), 'bph-hidden-viewer-'));
    const child = spawn(executable, ['--headless=new', '--remote-debugging-port=0', `--user-data-dir=${profile}`,
      '--no-first-run', '--no-default-browser-check', '--disable-extensions', '--mute-audio', ...args, 'about:blank'],
    { stdio: ['ignore', 'ignore', 'pipe'] });
    try {
      const url = await new Promise<string>((resolve, reject) => {
        let text = '';
        const timer = setTimeout(() => reject(new Error('Chrome did not start')), 20000);
        child.stderr?.on('data', (chunk: Buffer) => {
          text = (text + chunk.toString()).slice(-4096);
          const match = /DevTools listening on (ws:\/\/\S+)/.exec(text);
          if (match?.[1]) { clearTimeout(timer); resolve(match[1]); }
        });
        child.once('exit', code => { clearTimeout(timer); reject(new Error(`Chrome exited (${code})`)); });
      });
      const socket = new WebSocket(url);
      await new Promise((resolve, reject) => { socket.onopen = resolve; socket.onerror = reject; });
      return new RawChrome(child, socket, profile);
    } catch (error) {
      child.kill('SIGKILL');
      rmSync(profile, { recursive: true, force: true });
      throw error;
    }
  }

  /**
   * launch(), tried again when the browser does not come up: one started right after another instance of the same
   * binary ended can die at once on some machines, for some seconds.
   */
  static async launchPatiently(executable: string, args: readonly string[], attempts = 4): Promise<RawChrome> {
    for (let attempt = 1; ; attempt++) {
      try { return await RawChrome.launch(executable, args); } catch (error) {
        if (attempt >= attempts) throw error;
        await new Promise(resolve => setTimeout(resolve, 3000));
      }
    }
  }

  call(method: string, params: Record<string, unknown> = {}, sessionId?: string): Promise<unknown> {
    const id = ++this.sequence;
    return new Promise((resolve, reject) => {
      this.pending.set(id, { resolve, reject, method });
      this.socket.send(JSON.stringify({ id, method, params, ...(sessionId ? { sessionId } : {}) }));
    });
  }

  /** Opens a tab in the one window and attaches to it. */
  async open(url: string): Promise<RawPage> {
    const { targetId } = await this.call('Target.createTarget', { url }) as { targetId: string };
    const { sessionId } = await this.call('Target.attachToTarget', { targetId, flatten: true }) as { sessionId: string };
    const page = new RawPage(this, targetId, sessionId);
    await page.call('Runtime.enable');
    return page;
  }

  async close(): Promise<void> {
    await Promise.race([this.call('Browser.close').catch(() => undefined), new Promise(resolve => setTimeout(resolve, 5000))]);
    this.socket.close();
    if (this.child.exitCode === null) this.child.kill('SIGKILL');
    rmSync(this.profile, { recursive: true, force: true });
  }

  private receive(reply: Reply): void {
    if (reply.id === undefined) return;
    const waiter = this.pending.get(reply.id);
    if (!waiter) return;
    this.pending.delete(reply.id);
    if (reply.error) waiter.reject(new Error(`${waiter.method}: ${JSON.stringify(reply.error)}`));
    else waiter.resolve(reply.result);
  }
}
