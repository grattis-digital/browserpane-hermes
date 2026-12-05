import assert from 'node:assert/strict';
import { McpBaselineMetrics, type CompletedSample, type SampleMeta, type ToolReply } from './mcp-baseline-metrics.ts';
import { McpBenchmarkWorkflow, type FormValues, type McpBenchmarkBackend, type McpToolClient } from './mcp-baseline-workflow.ts';
import type {
  ActionStep, Observation, PaneToolName, PaneViewArgs, SummaryRead, TabRecord, WaitCondition,
} from '../server/compact/tool-types.ts';

/** Parsed JSON of any compact tool result. Which part is present depends on the tool, so every field is optional until asserted. */
type CompactValue = Partial<Observation> & {
  readonly v?: unknown; readonly lease?: string; readonly tabs?: TabRecord[]; readonly completed?: number; readonly error?: unknown;
  readonly observationError?: unknown; readonly observation?: Observation; readonly data?: SummaryRead;
};
type CallDetail = Pick<SampleMeta, 'wait' | 'page' | 'projection' | 'stateReuse'>;

/** Compact adapter: every browser interaction crosses the same real HTTP MCP boundary. */
export class CompactMcpBenchmarkBackend implements McpBenchmarkBackend {
  readonly #client: McpToolClient; readonly #metrics: McpBaselineMetrics; #meta: { iteration: number; warmup: boolean } | undefined;
  // initialize() accepts the first view before any workflow method runs; an uninitialized adapter still throws on #view reads.
  #lease: string | undefined; #view!: CompactValue; #request = 0; #text = ''; readonly #signal: AbortSignal | undefined;
  constructor(client: McpToolClient, metrics: McpBaselineMetrics, signal?: AbortSignal) { this.#client = client; this.#metrics = metrics; this.#signal = signal; }
  trial(iteration: number, warmup: boolean): void { this.#meta = { iteration, warmup }; }
  static value(result: unknown): CompactValue {
    // The one place this adapter reads an untyped MCP result (the SDK client types a union with its legacy shape; tests
    // pass plain objects). The assertions check its single text part before the JSON is parsed; the bang follows the first.
    const reply = result as ToolReply;
    assert.equal(reply.content?.length, 1); assert.equal(reply.content[0]!.type, 'text');
    const value: CompactValue = JSON.parse(McpBaselineMetrics.text(reply)); assert.equal(value.v, 1); return value;
  }
  async initialize(): Promise<{ leaseAndInitialViewCalls: number; excludedFromWorkflowTiming: boolean }> {
    const tabs = CompactMcpBenchmarkBackend.value(await this.#client.callTool({ name: 'pane_tabs', arguments: {} }));
    assert.equal(tabs.tabs?.length, 1, 'Fresh benchmark owns exactly one initial tab'); this.#lease = tabs.lease;
    // The assertion above established exactly one listed tab.
    const view = CompactMcpBenchmarkBackend.value(await this.#client.callTool({ name: 'pane_view', arguments: { tab: tabs.tabs[0]!.tab } }));
    this.#accept(view); return { leaseAndInitialViewCalls: 2, excludedFromWorkflowTiming: true };
  }
  #accept(view: CompactValue): void {
    assert.equal(view.lease ?? this.#lease, this.#lease); assert.equal(typeof view.view, 'string');
    if (view.mode === 'delta') {
      assert.equal(view.base, this.#view.view); const lines = this.#text === '' ? [] : this.#text.split('\n');
      // A delta view carries its splice (ObservationView); a malformed one still throws on the next read, as before.
      const splice = view.splice!; assert(Number.isInteger(splice.start) && splice.start >= 0 && splice.start <= lines.length);
      assert(Number.isInteger(splice.deleteCount) && splice.deleteCount >= 0 && splice.deleteCount <= lines.length - splice.start);
      assert(splice.lines.every(line => typeof line === 'string'));
      lines.splice(splice.start, splice.deleteCount, ...splice.lines); this.#text = lines.join('\n');
    } else { assert.equal(view.mode, 'full'); assert.equal(typeof view.text, 'string'); this.#text = view.text!; } // Asserted a string.
    this.#view = view;
  }
  async #call(operation: string, name: PaneToolName, args: Record<string, unknown>, extra: CallDetail = {}): Promise<CompactValue> {
    this.#signal?.throwIfAborted();
    const result = await this.#metrics.measure({ ...this.#meta, operation, tool: name, ...extra,
      argumentJsonBytes: Buffer.byteLength(JSON.stringify(args)) }, () => this.#client.callTool({ name, arguments: args }, undefined,
      { timeout: 15000, signal: this.#signal }));
    return CompactMcpBenchmarkBackend.value(result);
  }
  async #act(operation: string, steps: readonly ActionStep[], wait?: WaitCondition): Promise<CompactValue> {
    const args = { lease: this.#lease, request: ++this.#request, tab: this.#view.tab, view: this.#view.view,
      steps, observe: 'delta', ...(wait ? { wait } : {}) };
    const value = await this.#call(operation, 'pane_act', args, { wait: wait ?? null });
    assert.equal(value.completed, steps.length, 'Compact must execute every requested action exactly once');
    assert(!value.error && !value.observationError); assert(value.observation, 'Action must return its resulting observation');
    this.#accept(value.observation); return value;
  }
  async navigate(url: string, operation: string): Promise<void> {
    await this.#act(operation, [{ op: 'navigate', url }]); assert.equal(this.#view.url, url);
    if (operation === 'navigate.form') {
      assert(this.#text.includes('textbox "Full name"') && this.#text.includes('button "Save contact"'),
        'Navigation result must show the new form, not a stale previous-page projection');
    } else if (operation === 'navigate.table') assert(this.#text.includes('ROW-000'), 'New table observation must start at its first row');
  }
  async observeForm(): Promise<void> { this.#accept(await this.#call('observe.form', 'pane_view', { tab: this.#view.tab })); }
  #ref(role: string, name: string): string {
    const lines = this.#text.split('\n').filter(line => line.includes(`${role} "${name}"`));
    assert.equal(lines.length, 1, 'Expected one exact compact snapshot control');
    const ref = lines[0]!.match(/\[ref=([a-z0-9]+)\]/)?.[1]; assert(ref); return ref; // lines[0]: exactly one line was asserted.
  }
  #fields(values: FormValues): ActionStep[] {
    return [{ op: 'fill', ref: this.#ref('textbox', 'Full name'), text: values.fullName },
      { op: 'fill', ref: this.#ref('textbox', 'Email address'), text: values.email },
      { op: 'select', ref: this.#ref('combobox', 'Plan'), values: [values.plan] },
      { op: 'check', ref: this.#ref('checkbox', 'Accept terms'), checked: values.consent }];
  }
  fill(values: FormValues): Promise<CompactValue> { return this.#act('fill.form', this.#fields(values)); }
  submit(): Promise<CompactValue> { return this.#act('submit.navigate', [{ op: 'click', ref: this.#ref('button', 'Save contact') }], { text: 'Contact saved', timeoutMs: 5000 }); }
  fillAndSubmit(values: FormValues): Promise<CompactValue> {
    return this.#act('fill+submit.navigate', [...this.#fields(values), { op: 'click', ref: this.#ref('button', 'Save contact') }],
      { text: 'Contact saved', timeoutMs: 5000 });
  }
  async readReceipt(): Promise<{ fullName: unknown; email: unknown; plan: unknown; consent: boolean }> {
    this.#accept(await this.#call('read.receipt', 'pane_view', { tab: this.#view.tab }));
    // The pattern's only capture group is mandatory, so match[1] is always a string.
    const values = [...this.#text.matchAll(/^\s*- definition(?: \[ref=[a-z0-9]+\])?: (.*)$/gm)].map(match => match[1]!);
    assert.equal(values.length, 4, 'Receipt values must be read from the returned accessibility text');
    const [fullName, email, plan, consent] = values.map((value): unknown => value.startsWith('"') ? JSON.parse(value) : value);
    assert(['true', 'false'].includes(String(consent))); return { fullName, email, plan, consent: String(consent) === 'true' };
  }
  async #table(operation: string, options: PaneViewArgs = {}): Promise<string> {
    const pages: string[] = []; let offset = 0, cursor: string | undefined;
    for (let page = 0; page < 20; page++) {
      const input = cursor ? { cursor } : { tab: this.#view.tab, ...options };
      const view = await this.#call(operation, 'pane_view', input, { page, projection: options, stateReuse: Boolean(cursor) });
      this.#accept(view); assert(!view.truncatedLines?.length, 'No shortened row may count toward equal-information reads'); pages.push(this.#text);
      if (view.next === undefined) { const text = pages.join('\n'); McpBenchmarkWorkflow.verifyTableObservation(text); return text; }
      assert(Number.isInteger(view.next) && view.next > offset, 'Pagination must make forward progress'); offset = view.next;
      assert.equal(typeof view.cursor, 'string'); cursor = view.cursor;
    }
    throw new Error('Synthetic table unexpectedly exceeded 20 bounded pages');
  }
  async observeTable(): Promise<void> { await this.#table('observe.table'); }
  async readTable(): Promise<{ rows: number; total: number; first: string | undefined; last: string | undefined }> {
    const tables = [...this.#text.matchAll(/^\s*- table \[ref=([a-z0-9]+)\]:?$/gm)];
    assert.equal(tables.length, 1, 'Summary must target the exact table from the latest returned view');
    const value = await this.#call('read.table', 'pane_read', { tab: this.#view.tab, view: this.#view.view,
      ref: tables[0]![1], mode: 'summary', column: 2 }); // tables[0]: exactly one table was asserted.
    // A successful pane_read carries `data`; a reply without it still throws here, as before.
    const { headers, rows, first, last, numeric } = value.data!;
    assert.deepEqual(headers, ['Code', 'Description', 'Quantity']);
    assert.deepEqual(first, ['ROW-000', 'Synthetic inventory item 0', '1']);
    assert.deepEqual(last, ['ROW-119', 'Synthetic inventory item 119', '120']);
    assert.deepEqual(numeric, { column: 2, count: 120, nonNumeric: 0, sum: 7260, min: 1, max: 120 });
    return { rows, total: numeric.sum, first: first[0], last: last[0] };
  }
  // Read only after a measured call resolved, so the last sample exists and is a completed one.
  lastCompletedWallMs(): number { return (this.#metrics.samples().at(-1) as CompletedSample).completedWallMs; }
}
