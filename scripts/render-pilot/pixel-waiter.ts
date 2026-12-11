// This observer reads a few diagnostic pixels only AFTER actual viewer batches.
// It does not call flush(), change rendering, decode a substitute protocol, or
// use CDP to inject the measured input. Readback completion is not monitor scanout.
export type PixelPoint = { readonly x: number; readonly y: number; readonly rgb: readonly number[] };
// `points` stays a mutable array type: Array.isArray() would widen a readonly one to any[].
export type PixelRequest = { readonly token: string; readonly key: string; readonly points: PixelPoint[];
  readonly width: number; readonly height: number; readonly timeoutMs?: number };
export type PixelResult = { matched: boolean; reason: string | null; latencyMs: number | null;
  inputObserved: boolean; pixelReads: number; batchDelta: number };
type PixelWaiterState = { token: string; active: boolean; inputAt: number | null; reads: number; result?: Promise<PixelResult> };
type ViewerSession = { readonly connected?: boolean; getRenderDiagnostics(): { readonly backend: string };
  getTileCacheStats(): { readonly batchesQueued: number } };
// Page-side view of `window` inside the serialized functions; erased at runtime.
declare const window: Window & { browserpaneSession?: ViewerSession; __renderPixelWaiter?: PixelWaiterState };

export class PixelWaiter {
  static arm = ({ token, key, points, width, height, timeoutMs = 3000 }: PixelRequest): { armed: boolean } => {
    // `o` is the page-load key of the heavy run: its marker may need seconds, so only that key may wait longer.
    if (!/^[a-f0-9-]{36}$/.test(token) || !['a','s','d','u','o'].includes(key)
      || !Array.isArray(points) || points.length < 1 || points.length > 8
      || !Number.isInteger(timeoutMs) || timeoutMs < 100 || timeoutMs > (key === 'o' ? 20000 : 5000)) throw new Error('Invalid pixel observation');
    if (window.__renderPixelWaiter?.active) throw new Error('Pixel observation already active');
    for (const p of points) {
      if (![p.x,p.y,...p.rgb].every(Number.isInteger) || p.x < 0 || p.y < 0 || p.x >= width || p.y >= height
        || p.rgb.length !== 3 || p.rgb.some(v => v < 0 || v > 255)) throw new Error('Invalid expected pixel');
    }
    const session = window.browserpaneSession, canvas = document.querySelector<HTMLCanvasElement>('#screen canvas');
    if (!session || !canvas || canvas.width !== width || canvas.height !== height) throw new Error('Viewer not ready');
    const renderer = session.getRenderDiagnostics();
    const context = canvas.getContext(renderer.backend === 'webgl2' ? 'webgl2' : '2d');
    if (!context) throw new Error('Viewer has no drawable context');
    const pixel = new Uint8Array(4);
    const state: PixelWaiterState = { token, active: true, inputAt: null, reads: 0 };
    window.__renderPixelWaiter = state;
    const before = session.getTileCacheStats();
    let frame: number, deadline: ReturnType<typeof setTimeout>, settle: (result: PixelResult) => void;
    state.result = new Promise<PixelResult>(resolve => { settle = resolve; });
    const finish = (reason: string | null, match = false): void => {
      if (!state.active) return;
      state.active = false; cancelAnimationFrame(frame); clearTimeout(deadline);
      document.removeEventListener('keydown', input, true);
      const ended = performance.now();
      settle({ matched: match, reason, latencyMs: match ? ended - (state.inputAt ?? 0) : null,
        inputObserved: state.inputAt !== null, pixelReads: state.reads,
        batchDelta: session.getTileCacheStats().batchesQueued - before.batchesQueued });
    };
    // `context` came from getContext() with this same backend test, which selects its kind.
    const matches = (): boolean => points.every(p => {
      if (renderer.backend === 'webgl2') (context as WebGL2RenderingContext).readPixels(p.x, height - 1 - p.y, 1, 1, (context as WebGL2RenderingContext).RGBA, (context as WebGL2RenderingContext).UNSIGNED_BYTE, pixel);
      else pixel.set((context as CanvasRenderingContext2D).getImageData(p.x, p.y, 1, 1).data);
      state.reads++;
      return p.rgb.every((v, index) => v === pixel[index]);
    });
    const tick = (): void => {
      try {
        if (window.browserpaneSession !== session || session.connected === false
          || canvas.width !== width || canvas.height !== height || document.visibilityState !== 'visible') return finish('session-or-geometry-changed');
        const batches = session.getTileCacheStats().batchesQueued;
        // Browser rendering has a microtask checkpoint before this rAF. The
        // readback additionally waits for these pixels; BatchEnd alone is not success.
        // Queued is not completed: retry on subsequent rAFs until the decoder's
        // asynchronous work is visible, even if no further batch arrives.
        if (state.inputAt !== null && batches > before.batchesQueued) {
          if (matches()) return finish(null, true);
        }
        frame = requestAnimationFrame(tick);
      } catch { finish('pixel-observer-failed'); }
    };
    function input(event: KeyboardEvent): void {
      if (event.key !== key) return;
      if (!event.isTrusted || event.repeat || state.inputAt !== null) return finish('invalid-input');
      state.inputAt = performance.now();
    }
    document.addEventListener('keydown', input, true);
    deadline = setTimeout(() => finish(state.inputAt === null ? 'input-not-observed' : 'pixel-timeout'), timeoutMs);
    frame = requestAnimationFrame(tick);
    return { armed: true };
  };

  static result = async (token: string): Promise<PixelResult | undefined> => {
    if (window.__renderPixelWaiter?.token !== token) throw new Error('Unowned pixel observer');
    return window.__renderPixelWaiter.result;
  };
}
