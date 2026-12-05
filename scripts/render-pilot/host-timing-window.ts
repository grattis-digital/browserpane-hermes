import assert from 'node:assert/strict';
import { CaptureTimingSummary } from '../viewer-pipeline-metrics.ts';
import { ReadbackDiagnostics } from '../readback-diagnostics.ts';

export type HostWindow = { timings: ReturnType<typeof CaptureTimingSummary.parse>;
  readback: ReturnType<typeof ReadbackDiagnostics.parse>; scope: string };
const finite = (value: unknown): value is number => Number.isFinite(value);

export class HostTimingWindow {
  // Validates its own inputs: owner log text and checkpoint times arrive as untrusted JSON.
  static parse(logs: unknown, startMs: unknown, endMs: unknown): HostWindow {
    assert(typeof logs === 'string' && logs.length <= 2 * 1024 * 1024);
    assert(finite(startMs) && finite(endMs) && endMs > startMs);
    const lines = logs.replace(/\x1b\[[0-9;]*m/g, '').split('\n').filter(line => {
      if (!line.includes('bpane_capture_timings') || !line.includes('capture timings')) return false;
      const match = /\b(\d{4}-\d\d-\d\dT\d\d:\d\d:\d\d(?:\.\d+)?Z)\b/.exec(line);
      // Capture group 1 is mandatory in the pattern, so a match always carries it.
      assert(match && Number.isFinite(Date.parse(match[1]!)), 'Missing host log timestamp');
      const time = Date.parse(match[1]!);
      return time >= startMs && time <= endMs;
    }).join('\n');
    const timings = CaptureTimingSummary.parse(lines);
    timings.scope = 'Selected phase completion-log sample; microseconds except dirty_tiles; no exact input/frame join or network/viewer timing';
    return { timings, readback: ReadbackDiagnostics.parse(lines),
      scope: 'Capture completion log timestamps within Pi wall-clock phase bounds (millisecond precision); boundary capture may start earlier. Not a causal input/frame mapping.' };
  }
}
