import { PaneError } from './errors.ts';
import { ElementGuard } from './element-guard.ts';
import { ObservationRefs } from './observation-refs.ts';
import type { ActionBatch, GuardedObservation, PaneActions, PaneBrowser, PaneSteps, PaneTab, ToolTrace } from './contract-types.ts';
import type { ActionOutcome, ActionStep, WaitCondition } from './tool-types.ts';

export class ActionRunner implements PaneActions {
  readonly #browser: Pick<PaneBrowser, 'popupVersion'>;
  readonly #steps: PaneSteps;
  readonly #now: () => number;
  constructor(browser: Pick<PaneBrowser, 'popupVersion'>, steps: PaneSteps, now: () => number) { this.#browser = browser; this.#steps = steps; this.#now = now; }

  async wait(tab: PaneTab, condition: WaitCondition, trace?: ToolTrace): Promise<void> {
    if (trace) await trace.span('waitMs', () => this.#steps.wait(tab, condition));
    else await this.#steps.wait(tab, condition);
  }

  async #guards(tab: PaneTab, steps: readonly ActionStep[], observation: GuardedObservation, trace?: ToolTrace): Promise<Map<string, ElementGuard>> {
    const refs = [...new Set(steps.flatMap(step => [step.ref, step.to].filter(Boolean) as string[]))]; // filter removed the absent ones
    const guards = new Map<string, ElementGuard>();
    if (!refs.length) return guards;
    let strict: Map<string, string> | undefined;
    if (observation.requiredSnapshot !== undefined) {
      const work = () => tab.snapshot();
      const snapshot = trace ? await trace.span('guardSnapshotMs', work) : await work();
      if (snapshot !== observation.requiredSnapshot)
        throw new PaneError('STALE_VIEW', 'Page state changed during guarded-flow preflight; no input was started.');
      strict = ObservationRefs.from(snapshot);
    }
    try {
      for (const ref of refs) {
        const signature = observation.refs.get(ref);
        if (!signature) throw new PaneError('STALE_REF', 'Target was not returned in this view.');
        // Refresh only this node's accessibility semantics. Playwright still
        // computes external labels and checks visibility; no full-page walk.
        const work = () => tab.snapshot({ root: ref, target: true });
        const current = strict ?? ObservationRefs.from(trace ? await trace.span('guardSnapshotMs', work) : await work());
        if (!current.has(ref) || ObservationRefs.signature(current.get(ref)) !== ObservationRefs.signature(signature))
          throw new PaneError('STALE_REF', 'Target missing or changed since this view. Observe again.');
        const handle = await tab.page.locator(`aria-ref=${ref}`).elementHandle({ timeout: 1000 });
        if (!handle) throw new PaneError('STALE_REF', 'Target detached. Observe again.');
        try {
          const descriptor = await handle.evaluate(ElementGuard.describe);
          if (descriptor === null) throw new PaneError('STALE_REF', 'Target detached. Observe again.');
          guards.set(ref, new ElementGuard(handle, descriptor));
        } catch (error) { await handle.dispose(); throw error; }
      }
      return guards;
    } catch (error) { await Promise.allSettled([...guards.values()].map(guard => guard.dispose())); throw error; }
  }

  async run(tab: PaneTab, args: ActionBatch, observation: GuardedObservation, signal?: AbortSignal, trace?: ToolTrace): Promise<ActionOutcome> {
    const outcome: ActionOutcome = { completed: 0 };
    const popups = observation.popupVersion ?? this.#browser.popupVersion;
    const guards = trace
      ? await trace.span('guardMs', () => this.#guards(tab, args.steps, observation, trace))
      : await this.#guards(tab, args.steps, observation);
    if (tab.document !== observation.document && this.#browser.popupVersion === popups) {
      await Promise.allSettled([...guards.values()].map(guard => guard.dispose()));
      throw new PaneError('STALE_VIEW', 'Document changed during preflight; no input was started.');
    }
    const document = tab.document;
    const deadline = this.#now() + 15000;
    try {
      for (const [index, step] of args.steps.entries()) {
        let issued = false;
        try {
          if (signal?.aborted) throw new PaneError('CANCELLED', 'Cancelled; remaining steps were not started.');
          if (this.#browser.popupVersion !== popups) { outcome.stopped = 'new_tab'; break; }
          if (tab.document !== document) { outcome.stopped = 'navigation'; break; }
          if (tab.dialog) { outcome.stopped = 'dialog'; break; }
          if (this.#now() >= deadline) throw new PaneError('BATCH_TIMEOUT', 'Batch deadline reached; remaining steps were not started.');
          if (step.ref) await guards.get(step.ref)!.assert(); // #guards above pinned every ref and `to` of these steps
          if (step.to) await guards.get(step.to)!.assert();
          if (signal?.aborted) throw new PaneError('CANCELLED', 'Cancelled before input; remaining steps were not started.');
          if (this.#now() >= deadline) throw new PaneError('BATCH_TIMEOUT', 'Batch deadline reached before input.');
          if (this.#browser.popupVersion !== popups) { outcome.stopped = 'new_tab'; break; }
          if (tab.document !== document) throw new PaneError('STALE_VIEW', 'Document changed while checking target.');
          if (tab.dialog) { outcome.stopped = 'dialog'; break; }
          // Click completion includes Playwright's post-input CDP/navigation
          // fence. A loaded Pi can pause that fence beyond 3s after a successful
          // download. Keep its checks; use the navigation budget, never a retry.
          // Compute the remaining budget AFTER awaited target guards.
          const navigates = step.op === 'navigate' || step.op === 'back' || step.op === 'click';
          const timeout = Math.min(navigates ? 10000 : 3000, deadline - this.#now());
          if (timeout <= 0) throw new PaneError('BATCH_TIMEOUT', 'Batch deadline reached before input.');
          issued = true;
          const perform = () => tab.act(() => this.#steps.perform(tab, step, guards, timeout, signal));
          const result = trace ? await trace.span('inputMs', perform) : await perform();
          if (result.modal) { outcome.stopped = 'dialog'; outcome.pendingStep = index; break; }
          outcome.completed++;
          if (step.op === 'close') { outcome.stopped = tab.page.isClosed() ? 'tab_closed' : 'close_requested'; break; }
          if (tab.page.isClosed()) { outcome.stopped = 'tab_closed'; break; }
          if (this.#browser.popupVersion !== popups) { outcome.stopped = 'new_tab'; break; }
          if (tab.document !== document) { outcome.stopped = 'navigation'; break; }
        } catch (error) {
          outcome.error = PaneError.describe(error); outcome.failedStep = index;
          outcome.mayHaveActed = issued; break;
        }
      }
      if (!outcome.error && (!outcome.stopped || outcome.stopped === 'navigation') &&
        !tab.dialog && !tab.page.isClosed() && args.wait) {
        try {
          if (trace) await trace.span('waitMs', () => this.#steps.wait(tab, args.wait));
          else await this.#steps.wait(tab, args.wait);
        }
        catch (error) { outcome.error = { ...PaneError.describe(error), code: 'POSTCONDITION_FAILED' }; outcome.mayHaveActed = true; }
      }
      if (this.#browser.popupVersion !== popups) outcome.stopped = 'new_tab';
      else if (tab.dialog) outcome.stopped = 'dialog';
      else if (tab.page.isClosed()) outcome.stopped = 'tab_closed';
      return outcome;
    } finally { await tab.releaseWhenSettled(() => Promise.allSettled([...guards.values()].map(guard => guard.dispose()))); }
  }
}
