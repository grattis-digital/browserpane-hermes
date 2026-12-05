import type { PaneTimings, TimingRecord, ToolTrace, TraceCounter, TraceResult, TraceSpan } from './contract-types.ts';

type Clock = () => number;
type Sink = (line: string) => void;
/** Untrusted JSON envelope, read through optional fields only. */
type ErrorEnvelope = { readonly error?: { readonly code?: unknown } | null } | null;
export type PaneMetricsOptions = { readonly enabled?: boolean; readonly sink?: Sink; readonly now?: Clock };

const rounded = (value: number): number => Math.round(value * 1000) / 1000;

class PaneTrace implements ToolTrace {
  readonly #now: Clock;
  readonly #sink: Sink;
  readonly #started: number;
  readonly #record: TimingRecord;

  constructor(id: string, tool: string, now: Clock, sink: Sink) {
    this.#now = now; this.#sink = sink; this.#started = now();
    this.#record = { kind: 'bpane_mcp_timing', v: 1, id, tool };
  }

  queueDone(): void { this.#record.queueMs = rounded(this.#now() - this.#started); }
  increment(name: TraceCounter, value = 1): void { this.#record[name] = (this.#record[name] ?? 0) + value; }

  async span<Result>(name: TraceSpan, work: () => Result | Promise<Result>): Promise<Result> {
    const started = this.#now();
    try { return await work(); }
    finally { this.#record[name] = rounded((this.#record[name] ?? 0) + this.#now() - started); }
  }

  finish(result: TraceResult): void {
    this.#record.totalMs = rounded(this.#now() - this.#started);
    this.#record.outputBytes = Buffer.byteLength(JSON.stringify(result), 'utf8');
    this.#record.ok = !result?.isError;
    if (result?.isError) {
      // String() is the coercion JSON.parse applied to a missing text before; both then throw into the catch.
      try { this.#record.errorCode = (JSON.parse(String(result.content?.[0]?.text)) as ErrorEnvelope)?.error?.code ?? 'UNKNOWN'; }
      catch { this.#record.errorCode = 'UNKNOWN'; }
    }
    try { this.#sink(JSON.stringify(this.#record)); } catch { /* Diagnostics must never change browser outcomes. */ }
  }
}

/** Opt-in, content-free timing records. No URLs, page text, selectors or input values are logged. */
export class PaneMetrics implements PaneTimings {
  readonly #enabled: boolean;
  readonly #sink: Sink;
  readonly #now: Clock;
  #sequence = 0;

  constructor({ enabled = process.env.BPANE_MCP_TIMINGS === '1',
    sink = line => console.error(line), now = () => performance.now() }: PaneMetricsOptions = {}) {
    this.#enabled = enabled; this.#sink = sink; this.#now = now;
  }

  start(tool: string): ToolTrace | undefined {
    if (!this.#enabled) return undefined;
    return new PaneTrace(`m${++this.#sequence}`, tool, this.#now, this.#sink);
  }
}
