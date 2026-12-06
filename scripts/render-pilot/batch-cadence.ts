// Viewer-side observer, serialized into the local viewer page. Once per viewer animation frame it reads the
// viewer's own tile-batch counter and notes the frames in which batches had arrived. It never draws, flushes,
// reads pixels or touches the transport, and it stops by itself. Arrival times are quantized to viewer frames.
export type CadenceRecord = { arrivals: [number, number][]; arrivalsDropped: number; frames: number; hiddenFrames: number;
  elapsedMs: number; end: 'collected' | 'session-changed' | 'expired' | null };
type CadenceState = { readonly token: string; active: boolean; stop(): CadenceRecord };
type ViewerSession = { readonly connected?: boolean; getTileCacheStats(): { readonly batchesQueued: number } };
// Page-side view of `window` inside the serialized functions; erased at runtime.
declare const window: Window & { browserpaneSession?: ViewerSession; __renderBatchCadence?: CadenceState };

export class BatchCadence {
  static arm = (token: string): { armed: boolean } => {
    if (!/^[a-f0-9-]{36}$/.test(token)) throw new Error('Invalid cadence observation');
    if (window.__renderBatchCadence?.active) throw new Error('Cadence observation already active');
    const session = window.browserpaneSession;
    if (!session?.connected) throw new Error('Viewer not ready');
    const ARRIVAL_LIMIT = 1024, EXPIRY_MS = 20000, started = performance.now();
    const record: CadenceRecord = { arrivals: [], arrivalsDropped: 0, frames: 0, hiddenFrames: 0, elapsedMs: 0, end: null };
    let batches = session.getTileCacheStats().batchesQueued, handle = 0;
    const close = (end: 'collected' | 'session-changed' | 'expired'): void => {
      if (!state.active) return;
      state.active = false; cancelAnimationFrame(handle);
      record.end = end; record.elapsedMs = Math.round(performance.now() - started);
    };
    const state: CadenceState = { token, active: true, stop: () => { close('collected'); return record; } };
    const tick = (): void => {
      if (!state.active) return;
      const at = performance.now() - started;
      if (window.browserpaneSession !== session || session.connected === false) return close('session-changed');
      if (at > EXPIRY_MS) return close('expired'); // Bounded even if the controller never collects.
      record.frames++;
      if (document.visibilityState !== 'visible') record.hiddenFrames++;
      const current = session.getTileCacheStats().batchesQueued;
      if (current !== batches) {
        if (record.arrivals.length < ARRIVAL_LIMIT) record.arrivals.push([Math.round(at * 10) / 10, current - batches]);
        else record.arrivalsDropped++;
        batches = current;
      }
      handle = requestAnimationFrame(tick);
    };
    window.__renderBatchCadence = state;
    handle = requestAnimationFrame(tick);
    return { armed: true };
  };

  static collect = (token: string): CadenceRecord => {
    const state = window.__renderBatchCadence;
    if (state?.token !== token) throw new Error('Unowned cadence observer');
    return state.stop();
  };
}
