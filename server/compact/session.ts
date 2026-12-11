import { createHash } from 'node:crypto';
import { PaneSchemas } from './schemas.ts';
import { PaneValidation } from './validation.ts';
import { PaneError } from './errors.ts';
import { PaneReader } from './reader.ts';
import { ObservationCapture } from './observation-capture.ts';
import { ObservationRefs } from './observation-refs.ts';
import type { PaneSessionOptions, PaneTab, ToolTrace } from './contract-types.ts';
import type { ObservationView, StoredView } from './observation-types.ts';
import type { ActOutcome, Observation, PaneActArgs, PaneArgs, PaneFlowArgs, PaneImageArgs, PaneReadArgs, PaneTool, PaneToolResult, PaneViewArgs } from './tool-types.ts';
type ViewKey = { readonly tab?: string; readonly view?: string; readonly stages?: unknown };
export class PaneSession {
  readonly #browser: PaneSessionOptions['browser'];
  readonly #executor: PaneSessionOptions['executor'];
  readonly #observations: PaneSessionOptions['observations'];
  readonly #ledger: PaneSessionOptions['ledger'];
  readonly #actions: PaneSessionOptions['actions'];
  readonly #flow: PaneSessionOptions['flow'];
  readonly #epochs = new Map<string, number>();
  readonly #latest = new Map<string, string>();
  #closed = false;
  readonly #lease: string;
  readonly #metrics: PaneSessionOptions['metrics'];
  readonly #focus: PaneSessionOptions['focus'];

  constructor({ browser, executor, observations, ledger, actions, flow, lease, metrics, focus }: PaneSessionOptions) {
    this.#browser = browser; this.#executor = executor; this.#observations = observations;
    this.#ledger = ledger; this.#actions = actions;
    this.#flow = flow; this.#lease = lease; this.#metrics = metrics; this.#focus = focus;
  }
  listTools(): PaneTool[] { return PaneSchemas.tools(); }

  // parse(name, input) validated `args` for exactly this tool; every `args as` cast in this class follows a name check.
  async callTool(name: string, input: unknown, { signal }: { readonly signal?: AbortSignal } = {}): Promise<PaneToolResult> {
    const trace = this.#metrics?.start(name);
    let result: PaneToolResult;
    try {
      if (this.#closed) throw new PaneError('SESSION_CLOSED', 'Initialize a new MCP session.');
      const args = PaneValidation.parse(name, input);
      const mutating = name === 'pane_act' || name === 'pane_flow';
      if (mutating && (args as PaneActArgs | PaneFlowArgs).lease !== this.#lease) throw new PaneError('STALE_SESSION', 'Lease expired. Observe current state after reconnect; do not replay old mutations.');
      let executed = false;
      const work = () => this.#executor.run(async () => {
        executed = true; trace?.queueDone();
        try { return await this.#dispatch(name, args, signal, trace); } finally { this.#focus?.settle(); }
      }, signal);
      if (!mutating) result = await work();
      else {
        const signature = createHash('sha256').update(JSON.stringify(this.#canonical(args))).digest('hex');
        result = await this.#ledger.run((args as PaneActArgs | PaneFlowArgs).request, signature, work);
        if (!executed) trace?.increment('replays');
      }
    } catch (error) { result = this.#result({ error: PaneError.describe(error), completed: 0 }, true); }
    trace?.finish(result);
    return result;
  }

  #canonical(value: unknown): unknown {
    if (Array.isArray(value)) return value.map((item: unknown) => this.#canonical(item));
    if (!value || typeof value !== 'object') return value;
    return Object.fromEntries(Object.keys(value).sort().map(key => [key, this.#canonical((value as Record<string, unknown>)[key])]));
  }

  #result(value: object, error = false): PaneToolResult {
    return { content: [{ type: 'text', text: JSON.stringify({ v: 1, lease: this.#lease, ...value }) }], ...(error ? { isError: true } : {}) };
  }

  async #dispatch(name: string, parsed: PaneArgs, signal: AbortSignal | undefined, trace: ToolTrace | undefined): Promise<PaneToolResult> {
    if (this.#closed || signal?.aborted) throw new PaneError('CANCELLED', 'Session closed or request cancelled.');
    if (name === 'pane_tabs') return this.#result({ tabs: await this.#browser.list() });
    if (name === 'pane_view') {
      let args = parsed as PaneViewArgs;
      if (args.cursor !== undefined) {
        const projection = this.#observations.continuation(args.cursor);
        if (!projection) throw new PaneError('STALE_CURSOR', 'Cursor expired. Capture a fresh pane_view.');
        const { cursor: _cursor, ...overrides } = args;
        args = { ...projection, ...overrides };
      }
      let tab;
      if (args.state) {
        const source = this.#observations.source(args.state);
        if (!source) { trace?.increment('stateMisses'); throw new PaneError('STALE_STATE', 'Observation state expired. Capture a fresh pane_view.'); }
        if (args.tab !== undefined && args.tab !== source.tab) throw new PaneError('STALE_STATE', 'Observation state belongs to another tab.');
        tab = this.#browser.tab(source.tab);
      } else tab = this.#browser.tab(args.tab);
      if (args.root) {
        const source = this.#view(args).view;
        if (!source.refs.has(args.root)) throw new PaneError('STALE_REF', 'Scope must be a ref returned in the latest view.');
        if (args.enterFrame && ObservationRefs.semantic(source.refs.get(args.root))?.role !== 'iframe')
          throw new PaneError('INVALID_ARGUMENT', 'enterFrame requires an observed iframe ref.');
      }
      return this.#result(await this.#observe(tab, args, trace));
    }
    if (name === 'pane_act') return this.#act(parsed as PaneActArgs, signal, trace);
    if (name === 'pane_flow') {
      const args = parsed as PaneFlowArgs;
      const guard = args.view === undefined ? undefined : this.#view(args).view;
      const outcome = await this.#flow.run(args, signal, trace,
        (tab, options, activeTrace) => this.#observe(tab, options, activeTrace), guard);
      return this.#result(outcome, Boolean(outcome.error));
    }
    if (name === 'pane_read') return this.#read(parsed as PaneReadArgs, trace);
    return this.#image(parsed as PaneImageArgs, trace);
  }

  /** Focus emulation for a tab this job is about to work in; `focusMs` in the timing record when enabled. */
  async #engage(page: PaneTab['page'], trace?: ToolTrace): Promise<void> {
    const focus = this.#focus;
    if (!focus) return;
    await (trace ? trace.span('focusMs', () => focus.engage(page)) : focus.engage(page));
  }

  async #observe(tab: PaneTab, options: PaneViewArgs = {}, trace?: ToolTrace): Promise<Observation> {
    // A reprojection of retained state does not touch the page.
    if (!options.state) await this.#engage(tab.page, trace);
    const view = await ObservationCapture.run(tab, options, trace, this.#observations);
    this.#remember(tab.id, view, tab.mutation);
    return { ...view, ...tab.metadata() };
  }

  #remember(tab: string, view: ObservationView, mutation: number): void {
    this.#epochs.set(view.view, mutation); // The two bangs below: size > 4, so a first key exists.
    if (this.#epochs.size > 4) this.#epochs.delete(this.#epochs.keys().next().value!);
    this.#latest.delete(tab);
    this.#latest.set(tab, view.view);
    if (this.#latest.size > 4) this.#latest.delete(this.#latest.keys().next().value!);
  }

  #view(args: ViewKey): { tab: PaneTab; view: StoredView } {
    const view = this.#observations.inspect(args.view);
    if (!view || view.tab !== args.tab || this.#latest.get(args.tab) !== args.view) {
      throw new PaneError('STALE_VIEW', 'Use the latest pane_view for this tab in this MCP session.');
    }
    const tab = this.#browser.tab(args.tab);
    if (args.stages && view.coverage) throw new PaneError('SCOPED_VIEW', 'Guarded workflows require a full-page view without capture/root limits. Scoped input uses pane_act.');
    tab.assert(view.document, this.#epochs.get(args.view!)); // inspect() above only finds a string view ID
    if (ObservationCapture.url(tab) !== view.url) throw new PaneError('STALE_VIEW', 'Tab URL changed. Observe again.');
    return { tab, view };
  }

  async #act(args: PaneActArgs, signal: AbortSignal | undefined, trace: ToolTrace | undefined): Promise<PaneToolResult> {
    let tab: PaneTab | undefined, view: StoredView | undefined;
    let outcome: ActOutcome = { request: args.request, completed: 0 };
    try {
      if (args.steps[0].op === 'new') {
        const anchor = args.tab === undefined ? undefined : this.#view(args).tab;
        this.#browser.assertCanCreate(anchor); outcome.mayHaveActed = true;
        tab = await this.#browser.create(anchor);
        await this.#engage(tab.page, trace);
        if (signal?.aborted) throw new PaneError('CANCELLED', 'New tab created; navigation was cancelled.');
        const url = args.steps[0].url;
        if (url) await tab.page.goto(url, { waitUntil: 'domcontentloaded', timeout: 10000 });
        outcome.completed = 1;
        delete outcome.mayHaveActed;
        if (args.wait) await this.#actions.wait(tab, args.wait, trace);
      } else {
        ({ tab, view } = this.#view(args));
        tab.consume(); // Invalidate every client's prior view before any input.
        await this.#engage(tab.page, trace);
        if (args.steps[0].op === 'dialog') {
          outcome.mayHaveActed = true;
          await tab.handleDialog(args.steps[0].accept, args.steps[0].text);
          outcome.completed = 1;
          delete outcome.mayHaveActed;
          if (args.wait && !tab.dialog) await this.#actions.wait(tab, args.wait, trace);
        } else {
          if (tab.dialog) throw new PaneError('DIALOG_OPEN', 'Handle the dialog before further input.');
          outcome = { request: args.request, ...await this.#actions.run(tab, args, view, signal, trace) };
        }
      }
    } catch (error) { outcome.error = PaneError.describe(error); }
    if (tab) outcome.tab = tab.id;
    if (tab && !tab.page.isClosed() && !['close_requested', 'tab_closed'].includes(outcome.stopped ?? '') && args.observe !== 'none' && !signal?.aborted) {
      try {
        const options: PaneViewArgs = view?.coverage ? { capture: 'outline' } : view && view.document === tab.document
          ? { ...view.projection, ...(args.observe !== 'full' ? { since: view.view } : {}) } : {};
        outcome.observation = await this.#observe(tab, options, trace);
      } catch (error) {
        outcome.observationError = PaneError.describe(error);
        outcome.recovery = 'Action outcome is above. Observe again; do not replay completed or uncertain input.';
      }
    }
    if (outcome.error || outcome.pendingStep !== undefined) outcome.recovery = 'Inspect current state before any new action. Retry the same request only to recover this recorded outcome.';
    return this.#result(outcome, Boolean(outcome.error));
  }

  async #image(args: PaneImageArgs, trace: ToolTrace | undefined): Promise<PaneToolResult> {
    const { tab, view } = this.#view(args);
    if (tab.dialog) throw new PaneError('DIALOG_OPEN', 'Handle the dialog before capturing.');
    if (args.ref && !view.refs.has(args.ref)) throw new PaneError('STALE_REF', 'Screenshot ref is not in this observation.');
    await this.#engage(tab.page, trace);
    const target = args.ref ? tab.page.locator(`aria-ref=${args.ref}`) : tab.page;
    const screenshot = () => target.screenshot({ type: 'jpeg', quality: 65, scale: 'css', timeout: 3000 });
    const data = trace ? await trace.span('imageMs', screenshot) : await screenshot();
    if (data.length > 1024 * 1024) throw new PaneError('IMAGE_LIMIT', 'Image exceeds 1 MiB; capture a smaller observed element.');
    return { content: [{ type: 'text', text: JSON.stringify({ v: 1, tab: tab.id, view: view.view, imageBytes: data.length }) },
      { type: 'image', data: data.toString('base64'), mimeType: 'image/jpeg' }] };
  }

  async #read(args: PaneReadArgs, trace: ToolTrace | undefined): Promise<PaneToolResult> {
    const { tab, view } = this.#view(args);
    if (tab.dialog) throw new PaneError('DIALOG_OPEN', 'Handle the dialog before reading.');
    if (!view.refs.has(args.ref)) throw new PaneError('STALE_REF', 'Read ref is not in this observation.');
    await this.#engage(tab.page, trace);
    const handle = await tab.page.locator(`aria-ref=${args.ref}`).elementHandle({ timeout: 1000 });
    if (!handle) throw new PaneError('STALE_REF', 'Observed element detached.');
    try {
      const value = trace ? await trace.span('readMs', () => PaneReader.extract(handle, args)) : await PaneReader.extract(handle, args);
      tab.assert(view.document, this.#epochs.get(args.view));
      return this.#result({ tab: tab.id, view: view.view, data: value });
    } finally { await handle.dispose(); }
  }

  async close(): Promise<void> { this.#closed = true; this.#epochs.clear(); this.#latest.clear(); this.#observations?.clear(); }
}
