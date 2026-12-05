import assert from 'node:assert/strict';

export type PresentationRecord = { frameSwapUs: number; presentationFeedbackUs: number; reportedWaitUs: number };
export type PresentationSummary = { records: PresentationRecord[]; unmatched: number; scope: string };
// Untrusted trace JSON: these optional fields can be read from any non-nullish value; each is checked where used.
type TraceEvent = { readonly name?: unknown; readonly ph?: unknown; readonly ts?: unknown; readonly pid?: unknown;
  readonly id2?: { readonly local?: unknown } | null };
const present = (value: unknown): value is TraceEvent => value !== null && value !== undefined;
const safeInteger = (value: unknown): value is number => Number.isSafeInteger(value);

// Reported presentation feedback, not physical scanout or XDamage delivery.
// Several Chromium latency tracks can describe the same presentation; dedup
// identical endpoints instead of counting those as separate frames.
export class StockPresentationSummary {
  static extract(events: unknown): PresentationSummary {
    assert(Array.isArray(events) && events.length <= 200000);
    assert(events.every(present), 'Malformed trace event');
    const pending = new Map<string, number>(), unique = new Map<string, PresentationRecord>();
    let unmatched = 0;
    for (const event of [...events].sort((a, b) => Number(a.ts ?? 0) - Number(b.ts ?? 0))) {
      if (event.name !== 'SwapEndToPresentationCompositorFrame' || (event.ph !== 'b' && event.ph !== 'e')) continue;
      assert(typeof event.id2?.local === 'string' && /^0x[0-9a-f]+$/.test(event.id2.local), 'Unsafe presentation track ID');
      assert(safeInteger(event.ts) && event.ts >= 0, 'Invalid presentation timestamp');
      const key = event.pid + ':' + event.id2.local;
      if (event.ph === 'b') {
        assert(!pending.has(key), 'Duplicate presentation track');
        pending.set(key, event.ts);
      } else {
        const start = pending.get(key);
        if (start === undefined) { unmatched++; continue; }
        pending.delete(key);
        assert(event.ts >= start, 'Presentation time order');
        unique.set(start + ':' + event.ts, { frameSwapUs: start, presentationFeedbackUs: event.ts,
          reportedWaitUs: event.ts - start });
      }
      assert(pending.size <= 2048 && unique.size <= 2048, 'Presentation record bound');
    }
    return { records: [...unique.values()], unmatched: unmatched + pending.size,
      scope: 'Chromium-reported swap-end to presentation-feedback timestamps, deduplicated by endpoints; NOT physical scanout or a host-capture frame join' };
  }
}
