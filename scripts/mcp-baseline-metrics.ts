import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';

/** The part of an MCP tool result that is measured. */
export type ToolReply = {
  readonly content?: readonly { readonly type: string; readonly text?: string }[]; readonly isError?: unknown;
};
/** Caller labels copied onto each sample. */
export type SampleMeta = {
  readonly operation: string; readonly iteration?: number; readonly warmup?: boolean; readonly tool?: string;
  readonly argumentJsonBytes?: number; readonly wait?: unknown; readonly page?: number; readonly projection?: unknown;
  readonly stateReuse?: boolean;
};
export type ReplySize = {
  readonly jsonBytes: number; readonly textBytes: number; readonly textCodePoints: number;
  readonly estimatedTextTokensCharsDiv4: number; readonly jsonSha256: string;
};
/** A call that returned a result, including one whose result was an MCP error. */
export type CompletedSample = SampleMeta & ReplySize & {
  readonly latencyMs: number; readonly completedWallMs: number; readonly isError: boolean; readonly failed?: never;
};
/** A call whose operation rejected before any result existed. */
export type FailedSample = SampleMeta & { readonly latencyMs: number; readonly failed: true; readonly error: string; readonly isError?: never };
export type MetricSample = CompletedSample | FailedSample;
export type Distribution = { readonly samples: number; readonly median: number; readonly p95: number; readonly min: number; readonly max: number };
export type OperationTotals = { calls: number; latencyMs: number; jsonBytes: number; textBytes: number; estimatedTextTokensCharsDiv4: number };
export type OperationCall = Readonly<Omit<OperationTotals, 'calls'>> & { readonly operation: string };
export type OperationSummary = Readonly<Record<'latencyMs' | 'jsonBytes' | 'textBytes' | 'estimatedTextTokensCharsDiv4', Distribution>>;

/** Exact UTF-8 payload accounting; token figures are deliberately only estimates. */
export class McpBaselineMetrics {
  readonly #samples: MetricSample[] = [];
  static text(result: ToolReply): string {
    return (result.content ?? []).filter(part => part.type === 'text').map(part => part.text).join('\n');
  }
  static size(result: ToolReply): ReplySize {
    const json = JSON.stringify(result), text = McpBaselineMetrics.text(result);
    return { jsonBytes: Buffer.byteLength(json), textBytes: Buffer.byteLength(text), textCodePoints: [...text].length,
      estimatedTextTokensCharsDiv4: Math.ceil([...text].length / 4),
      jsonSha256: createHash('sha256').update(json).digest('hex') };
  }
  static percentile(values: readonly number[], fraction: number): number {
    assert(values.length > 0 && values.every(value => Number.isFinite(value) && value >= 0));
    assert(fraction > 0 && fraction <= 1);
    // The assertions above keep the nearest-rank index inside 0..length-1.
    return [...values].sort((a, b) => a - b)[Math.ceil(values.length * fraction) - 1]!;
  }
  static distribution(values: readonly number[]): Distribution {
    return { samples: values.length, median: this.percentile(values, 0.5), p95: this.percentile(values, 0.95),
      min: Math.min(...values), max: Math.max(...values) };
  }
  static totals(calls: readonly OperationCall[]): Record<string, OperationTotals> {
    const totals: Record<string, OperationTotals> = {};
    for (const call of calls) {
      const value = totals[call.operation] ??= { calls: 0, latencyMs: 0, jsonBytes: 0, textBytes: 0, estimatedTextTokensCharsDiv4: 0 };
      value.calls++;
      for (const key of ['latencyMs', 'jsonBytes', 'textBytes', 'estimatedTextTokensCharsDiv4'] as const) value[key] += call[key];
    }
    return totals;
  }
  static summarizeTotals(trials: readonly { readonly operations: Readonly<Record<string, OperationTotals>> }[]): Record<string, Record<string, Distribution>> {
    const operations = [...new Set(trials.flatMap(trial => Object.keys(trial.operations)))];
    return Object.fromEntries(operations.map(operation => [operation, Object.fromEntries(
      (['calls', 'latencyMs', 'jsonBytes', 'textBytes', 'estimatedTextTokensCharsDiv4'] as const).map(key => [key,
        // Every trial of one run executes the same operations; a trial lacking one still throws here, as before.
        this.distribution(trials.map(trial => trial.operations[operation]![key]))]))]));
  }
  async measure(meta: SampleMeta, operation: () => Promise<unknown>): Promise<ToolReply> {
    const started = performance.now();
    let recorded = false;
    try {
      // The one place an untyped MCP result is read as its content/isError envelope: the SDK client types a union
      // with its legacy result shape (and validates real results against its schema); tests pass plain objects.
      const result = await operation() as ToolReply;
      const sample = { ...meta, latencyMs: performance.now() - started, completedWallMs: Date.now(),
        ...McpBaselineMetrics.size(result), isError: result.isError === true };
      this.#samples.push(sample);
      recorded = true;
      assert(!sample.isError, `MCP tool failed: ${meta.operation}: ${McpBaselineMetrics.text(result).slice(0, 500)}`);
      return result;
    } catch (error) {
      if (!recorded)
        this.#samples.push({ ...meta, latencyMs: performance.now() - started, failed: true, error: String(error instanceof Error ? error.message : error) });
      throw error;
    }
  }
  samples(): MetricSample[] { return this.#samples.map(sample => ({ ...sample })); }
  summarize(): Record<string, OperationSummary> {
    const groups: Record<string, CompletedSample[]> = {};
    for (const sample of this.#samples.filter((value): value is CompletedSample => !value.warmup && !value.failed && !value.isError))
      (groups[sample.operation] ??= []).push(sample);
    return Object.fromEntries(Object.entries(groups).map(([operation, samples]) => [operation, {
      latencyMs: McpBaselineMetrics.distribution(samples.map(sample => sample.latencyMs)),
      jsonBytes: McpBaselineMetrics.distribution(samples.map(sample => sample.jsonBytes)),
      textBytes: McpBaselineMetrics.distribution(samples.map(sample => sample.textBytes)),
      estimatedTextTokensCharsDiv4: McpBaselineMetrics.distribution(samples.map(sample => sample.estimatedTextTokensCharsDiv4)),
    }]));
  }
}
