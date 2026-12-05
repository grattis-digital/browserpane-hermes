import { PaneError } from './errors.ts';
import { ObservationRefs } from './observation-refs.ts';
import { RendererDeadline } from './renderer-deadline.ts';
import type { PaneObservations, PaneTab, ToolTrace } from './contract-types.ts';
import type { ObservationView } from './observation-types.ts';
import type { PaneViewArgs } from './tool-types.ts';

/** Browser capture and immutable-state projection, without session/lease ownership. */
export class ObservationCapture {
  /** The tab URL as views store and compare it: reported and matched in the same bounded form. */
  static url(tab: PaneTab): string { return tab.page.url().slice(0, 4096); }

  static async run(tab: PaneTab, options: PaneViewArgs, trace: ToolTrace | undefined, observations: PaneObservations): Promise<ObservationView> {
    if (options.state) {
      const source = observations.source(options.state);
      if (!source || source.tab !== tab.id) throw new PaneError('STALE_STATE', 'Observation state expired or belongs to another tab.');
      tab.assert(source.document, source.mutation);
      if (this.url(tab) !== source.url) throw new PaneError('STALE_STATE', 'Tab URL changed. Capture a fresh pane_view.');
      const { state, tab: _tab, ...projection } = options;
      trace?.increment('stateHits');
      return trace ? trace.span('projectionMs', () => observations.reproject(state, projection))
        : observations.reproject(state, projection);
    }
    const document = tab.document, mutation = tab.mutation;
    const work = () => tab.snapshot(options);
    const snapshotWork = trace ? trace.span('snapshotMs', work) : work();
    const titled = tab.dialog ? Promise.resolve('') : tab.page.title();
    titled.catch(() => {}); // awaited below; a failed capture must not leave this one unhandled
    const snapshot = await snapshotWork;
    // Requested together with the capture, so it is due once the renderer has answered that: never wait unbounded.
    const title = await RendererDeadline.race(titled);
    trace?.increment('snapshots'); trace?.increment('snapshotBytes', Buffer.byteLength(snapshot, 'utf8'));
    tab.assert(document, mutation);
    if (options.root && !options.enterFrame && !ObservationRefs.from(snapshot).has(options.root))
      throw new PaneError('STALE_REF', 'Scope changed since observation. Capture a fresh outline.');
    if (tab.coverage) trace?.increment('snapshotNodes', tab.coverage.visitedNodes);
    const capture = () => observations.capture({ ...options, tab: tab.id, document, mutation,
      url: this.url(tab), title: title.slice(0, 300), snapshot, coverage: tab.coverage });
    return trace ? trace.span('projectionMs', capture) : capture();
  }
}
