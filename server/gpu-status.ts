type GpuResponse = { readonly ok: boolean; json(): Promise<{ readonly webSocketDebuggerUrl?: unknown }> };
type GpuFetch = (url: string, init: { readonly signal: AbortSignal }) => Promise<GpuResponse>;
type GpuSocket = {
  once(event: 'open' | 'error' | 'close', listener: () => void): unknown;
  on(event: 'message', listener: (raw: unknown) => void): unknown;
  send(data: string): void; close(): void; terminate(): void;
};
type GpuSocketConstructor = new (url: string) => GpuSocket;
type TimerHandle = ReturnType<typeof setTimeout>;
type GpuTimers = {
  readonly setTimeout: (callback: () => void, ms: number) => TimerHandle; readonly clearTimeout: (timer: TimerHandle) => void;
};
/** Untrusted CDP reply, read through optional fields; a non-object reply throws into the handler's catch. */
type CdpReply = { readonly id?: unknown; readonly error?: unknown;
  readonly result?: { readonly gpu?: GpuInfo; readonly commandLine?: unknown } | null };

/** Pure hardware gate plus a bounded, read-only browser-level CDP query. */
export class GpuStatus {
  static validate(gpu: GpuInfo): void {
    const aux = gpu?.auxAttributes, status = gpu?.featureStatus;
    GpuStatusError.require(aux && status, 'GPU_STATUS_MISSING');
    // String() is the coercion RegExp#test applied to this untrusted value before.
    GpuStatusError.require(/V3D/.test(String(aux.glRenderer ?? '')) &&
      !/SwiftShader|llvmpipe|software|disabled/i.test(String(aux.glRenderer ?? '')), 'GPU_RENDERER_MISMATCH');
    GpuStatusError.require(aux.sandboxed === true, 'GPU_SANDBOX_INACTIVE');
    GpuStatusError.require(Number.isSafeInteger(Number(aux.processCrashCount)) &&
      Number(aux.processCrashCount) >= 0, 'GPU_STATUS_MISSING');
    GpuStatusError.require(Number(aux.processCrashCount) === 0, 'GPU_PROCESS_CRASHED');
    GpuStatusError.require(status.gpu_compositing === 'enabled', 'GPU_COMPOSITING_DISABLED');
    GpuStatusError.require(typeof status.rasterization === 'string' &&
      ['enabled', 'enabled_force'].includes(status.rasterization), 'GPU_RASTERIZATION_DISABLED');
  }

  readonly #fetch: GpuFetch;
  readonly #Socket: GpuSocketConstructor;
  readonly #timers: GpuTimers;
  constructor(fetch: GpuFetch, Socket: GpuSocketConstructor, timers: GpuTimers = { setTimeout, clearTimeout }) {
    this.#fetch = fetch; this.#Socket = Socket; this.#timers = timers;
  }

  /** `requireVsync` rejects a browser whose reported command line removes the swap interval. */
  async check({ requireVideoDecode = false, requireVsync = false } = {}): Promise<GpuVideoReadiness | undefined> {
    let response, url, commandLine: unknown;
    try {
      response = await this.#fetch('http://127.0.0.1:9222/json/version', { signal: AbortSignal.timeout(2500) });
    } catch (error) {
      throw new GpuStatusError(error instanceof Error && ['TimeoutError', 'AbortError'].includes(error.name) ? 'GPU_CDP_HTTP_TIMEOUT' : 'GPU_CDP_HTTP_UNAVAILABLE');
    }
    GpuStatusError.require(response.ok, 'GPU_CDP_HTTP_STATUS');
    try { url = new URL(String((await response.json()).webSocketDebuggerUrl)); } // URL applied the same coercion
    catch { throw new GpuStatusError('GPU_CDP_METADATA_INVALID'); }
    if (url.protocol !== 'ws:' || url.hostname !== '127.0.0.1' || url.port !== '9222' ||
        url.username || url.password || url.search || url.hash || !url.pathname.startsWith('/devtools/browser/')) {
      throw new GpuStatusError('GPU_CDP_ENDPOINT_NOT_PRIVATE');
    }
    const gpu = await new Promise<GpuInfo>((resolve, reject) => {
      let socket: GpuSocket;
      try { socket = new this.#Socket(url.href); }
      catch { reject(new GpuStatusError('GPU_CDP_SOCKET_FAILED')); return; }
      let settled = false;
      const finish = (error: GpuStatusError | null, value?: GpuInfo): void => {
        if (settled) return;
        settled = true; this.#timers.clearTimeout(timer); socket.close();
        if (error) reject(error); else resolve(value);
      };
      const timer = this.#timers.setTimeout(() => { finish(new GpuStatusError('GPU_CDP_QUERY_TIMEOUT')); socket.terminate(); }, 2500);
      socket.once('open', () => {
        try { socket.send(JSON.stringify({ id: 1, method: 'SystemInfo.getInfo' })); }
        catch { finish(new GpuStatusError('GPU_CDP_SOCKET_FAILED')); }
      });
      socket.once('error', () => finish(new GpuStatusError('GPU_CDP_SOCKET_FAILED')));
      socket.once('close', () => finish(new GpuStatusError('GPU_CDP_SOCKET_CLOSED')));
      socket.on('message', raw => {
        try {
          const message: CdpReply = JSON.parse(String(raw)); // JSON.parse applied the same coercion
          if (message.id !== 1) return;
          if (message.error) { finish(new GpuStatusError('GPU_CDP_QUERY_REJECTED')); return; }
          commandLine = message.result?.commandLine;
          finish(null, message.result?.gpu);
        } catch { finish(new GpuStatusError('GPU_CDP_RESPONSE_INVALID')); }
      });
    });
    GpuStatus.validate(gpu);
    // Only a reported flag is evidence; a browser that reports no command line passes.
    GpuStatusError.require(!requireVsync || typeof commandLine !== 'string' ||
      !/(^|\s)--disable-gpu-vsync(=\S*)?(\s|$)/.test(commandLine), 'GPU_VSYNC_DISABLED');
    if (requireVideoDecode) return GpuVideoStatus.validate(gpu);
    return undefined;
  }
}
import { GpuStatusError } from './gpu-status-error.ts';
import { GpuVideoStatus, type GpuInfo, type GpuVideoReadiness } from './gpu-video-status.ts';
