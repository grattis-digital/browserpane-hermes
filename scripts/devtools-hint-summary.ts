import assert from 'node:assert/strict';

// One wheel step dispatched by the probe and the root scroll offset it should produce.
export type WheelStep = { readonly sentMs: number; readonly expectedY: number };
// Compositor frame metadata from a minimal screencast: when the frame was produced and its root scroll offset.
export type FrameMark = { readonly frameMs: number; readonly scrollY: number };
// A scroll event pushed from the isolated world: page time, offset and which scroller moved.
export type ScrollHint = { readonly pageMs: number; readonly y: number; readonly element: string };
export type Spread = { readonly n: number; readonly p50: number | null; readonly p95: number | null; readonly min: number | null; readonly max: number | null };
export type ScrollTiming = {
  readonly steps: number;
  readonly matched: number;
  readonly wheelToFrameMs: Spread;
  readonly wheelToHintMs: Spread;
  readonly hintAfterFrameMs: Spread;
};

const MAX_SAMPLES = 10_000;
const finite = (value: number): boolean => Number.isFinite(value);

// Pure reduction of the DevTools hint probe's observations to bounded timing figures (no page content).
export class DevtoolsHintSummary {
  static spread(values: readonly number[]): Spread {
    assert(values.length <= MAX_SAMPLES, 'Sample bound');
    assert(values.every(finite), 'Non-finite sample');
    const sorted = [...values].sort((a, b) => a - b);
    const at = (q: number): number | null => {
      if (sorted.length === 0) return null;
      const value = sorted[Math.min(sorted.length - 1, Math.floor(q * sorted.length))];
      return value === undefined ? null : Math.round(value * 10) / 10;
    };
    return { n: sorted.length, p50: at(0.5), p95: at(0.95), min: at(0), max: at(1) };
  }

  // For each wheel step, the first compositor frame and the first pushed root scroll hint, both stamped at or after
  // the dispatch, that show the offset the step produces. Only steps matched in both channels count as a pair.
  static scrollTiming(steps: readonly WheelStep[], frames: readonly FrameMark[], hints: readonly ScrollHint[]): ScrollTiming {
    assert(steps.length <= MAX_SAMPLES && frames.length <= MAX_SAMPLES && hints.length <= MAX_SAMPLES, 'Sample bound');
    for (const step of steps) assert(finite(step.sentMs) && finite(step.expectedY), 'Malformed wheel step');
    for (const frame of frames) assert(finite(frame.frameMs) && finite(frame.scrollY), 'Malformed frame mark');
    for (const hint of hints) assert(finite(hint.pageMs) && finite(hint.y) && hint.element.length <= 64, 'Malformed hint');
    const root = hints.filter(hint => hint.element === 'document');
    const toFrame: number[] = [], toHint: number[] = [], hintAfterFrame: number[] = [];
    for (const step of steps) {
      const frame = frames.find(mark => mark.frameMs >= step.sentMs && mark.scrollY >= step.expectedY - 0.5);
      const hint = root.find(mark => mark.pageMs >= step.sentMs && mark.y >= step.expectedY - 0.5);
      if (frame) toFrame.push(frame.frameMs - step.sentMs);
      if (hint) toHint.push(hint.pageMs - step.sentMs);
      if (frame && hint) hintAfterFrame.push(hint.pageMs - frame.frameMs);
    }
    return {
      steps: steps.length, matched: hintAfterFrame.length,
      wheelToFrameMs: DevtoolsHintSummary.spread(toFrame),
      wheelToHintMs: DevtoolsHintSummary.spread(toHint),
      hintAfterFrameMs: DevtoolsHintSummary.spread(hintAfterFrame),
    };
  }

  // Which scrollers reported movement, by the probe's own element labels, and how often.
  static scrollers(hints: readonly ScrollHint[]): Readonly<Record<string, number>> {
    const counts: Record<string, number> = {};
    for (const hint of hints) counts[hint.element] = (counts[hint.element] ?? 0) + 1;
    assert(Object.keys(counts).length <= 32, 'Scroller label bound');
    return counts;
  }
}
