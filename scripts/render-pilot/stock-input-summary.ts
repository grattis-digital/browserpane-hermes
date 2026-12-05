import assert from 'node:assert/strict';
import { StockTraceSummary, type Distribution } from './stock-trace-summary.ts';

const INTERVALS = ['browserInputToSwapUs', 'dispatchUs', 'handlerToScheduleUs', 'scheduleToRendererSwapUs',
  'rendererToDisplayUs', 'displayToGpuSwapUs', 'gpuSwapUs'] as const;
export type InputRecord = Record<'sequence' | 'originalUs' | 'frameSwapUs' | typeof INTERVALS[number], number>;
export type InputSummary = { records: InputRecord[]; missingComponents: number; scope: string };
export type InputSample = { readonly sequence: number; readonly matched?: boolean; readonly latencyMs?: number | null };
export type InputPair = InputRecord & { endToEndUs: number; remainderUs: number };
export type InputBreakdown = { pairs: InputPair[]; summary: Record<string, Distribution>; scope: string };
// Untrusted JSON (trace events, latency components, summaries from another process): any field of a
// non-nullish value can be read as unknown and is checked where used; `args` names the nesting read below.
type Untrusted = Readonly<Record<string, unknown>>
  & { readonly args?: { readonly chrome_latency_info?: { readonly component_info?: unknown } | null } | null };
type InputMark = Untrusted & { readonly name: string };
type ComponentTimes = [number, number, number, number, number, number, number];
const present = (value: unknown): value is Untrusted => value !== null && value !== undefined;
const safeInteger = (value: unknown): value is number => Number.isSafeInteger(value);
// One time per requested component field, in field order.
const componentTimes = (times: readonly unknown[]): times is ComponentTimes =>
  times.length === 7 && times.every(t => safeInteger(t) && t >= 0);
// A summary that crossed a process boundary as JSON: every number pair() computes with is checked.
const inputSummary = (value: unknown): value is InputSummary => present(value) && typeof value.missingComponents === 'number'
  && Array.isArray(value.records) && value.records.every((record: unknown) => present(record)
    && ['sequence', 'originalUs', 'frameSwapUs', ...INTERVALS].every(field => typeof record[field] === 'number'));

// Chromium supplies components in one latency record. Never join rounded 64-bit
// numeric trace IDs from JSON. Fixture sequences use unique handler-time marks.
export class StockInputSummary {
  static extract(events: unknown): InputSummary {
    assert(Array.isArray(events) && events.length <= 200000);
    assert(events.every(present), 'Malformed trace event');
    const marks = events.filter((e): e is InputMark => e.ph === 'I' && typeof e.name === 'string' && /^bph-input-\d+$/.test(e.name));
    const fields = ['INPUT_EVENT_LATENCY_ORIGINAL', 'INPUT_EVENT_LATENCY_RENDERER_MAIN',
      'INPUT_EVENT_LATENCY_RENDERING_SCHEDULED_MAIN', 'INPUT_EVENT_LATENCY_RENDERER_SWAP',
      'DISPLAY_COMPOSITOR_RECEIVED_FRAME', 'INPUT_EVENT_GPU_SWAP_BUFFER', 'INPUT_EVENT_LATENCY_FRAME_SWAP'];
    const records: InputRecord[] = [], missing: unknown[] = [];
    for (const event of events) {
      if (marks.length === 0) break; // Wheel/drag/animation have separate qualification, not keyed latency pairs.
      if (event.ph !== 'b' || event.name !== 'InputLatency::RawKeyDown') continue;
      const components = event.args?.chrome_latency_info?.component_info;
      assert(Array.isArray(components) && components.length < 64 && components.every(present), 'Input component bound');
      const times = fields.map(name => {
        const matches = components.filter(c => c.component_type === 'COMPONENT_' + name);
        assert(matches.length <= 1, 'Duplicate input component');
        return matches[0]?.time_us;
      });
      if (times.some(t => t === undefined)) { missing.push(event.ts); continue; }
      assert(componentTimes(times), 'Invalid input component time');
      assert(times.every((t, i) => i === 0 || t >= Number(times[i - 1])), 'Input component order');
      const candidates = marks.filter(m => Number(m.ts) >= times[1] && Number(m.ts) <= times[3]);
      assert(candidates.length === 1, 'Ambiguous/missing fixture sequence in input interval');
      // Exactly one candidate exists (asserted on the line above).
      const sequence = Number(candidates[0]!.name.slice('bph-input-'.length));
      assert(!records.some(r => r.sequence === sequence), 'Repeated input sequence');
      records.push({ sequence, originalUs: times[0], frameSwapUs: times[6],
        browserInputToSwapUs: times[6] - times[0],
        dispatchUs: times[1] - times[0], handlerToScheduleUs: times[2] - times[1],
        scheduleToRendererSwapUs: times[3] - times[2],
        rendererToDisplayUs: times[4] - times[3], displayToGpuSwapUs: times[5] - times[4],
        gpuSwapUs: times[6] - times[5] });
      assert(records.length <= 128, 'Input record bound');
    }
    return { records, missingComponents: missing.length,
      scope: 'Chromium input-component intervals to FRAME_SWAP; unique synthetic handler mark associates sequence. Not viewer/host capture frame IDs or physical presentation.' };
  }

  static pair(input: unknown, samples: readonly InputSample[]): InputBreakdown {
    assert(inputSummary(input), 'Malformed Chromium input summary');
    assert(input.records.length === samples.length && input.missingComponents === 0, 'Incomplete Chromium input coverage');
    const pairs = samples.map(sample => {
      const record = input.records.find(r => r.sequence === sample.sequence);
      assert(record && sample.matched, 'Missing measured input sequence');
      const remainderUs = Number(sample.latencyMs) * 1000 - record.browserInputToSwapUs;
      assert(remainderUs >= 0, 'Chromium interval exceeds observed end-to-end duration');
      return { ...record, endToEndUs: Number(sample.latencyMs) * 1000, remainderUs };
    });
    const summary: Record<string, Distribution> = {};
    for (const field of ['endToEndUs', 'browserInputToSwapUs', 'remainderUs', 'dispatchUs',
      'handlerToScheduleUs', 'scheduleToRendererSwapUs', 'rendererToDisplayUs', 'displayToGpuSwapUs', 'gpuSwapUs'] as const) {
      summary[field] = StockTraceSummary.distribution(pairs.map(row => row[field]));
    }
    return { pairs, summary,
      scope: 'Paired duration subtraction, not cross-host timestamp subtraction. Remainder is unassigned input/capture/transport/viewer work and waits; its components are not separately timed.' };
  }
}
