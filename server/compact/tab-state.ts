import { errors, type Dialog, type Download, type Frame, type Page } from 'playwright-core';
import { PaneError } from './errors.ts';
import type { ActResult, DownloadForwarder, PaneTab, SnapshotOptions } from './contract-types.ts';
import type { CoverageRecord } from './observation-types.ts';
import type { DownloadRecord, TabMetadata } from './tool-types.ts';

type TabEvents = { framenavigated: Frame; frameattached: Frame; framedetached: Frame; dialog: Dialog; download: Download; crash: Page };
type Listener = (payload: unknown) => void;
/** Playwright types page events only as per-event overloads; listeners here are added and removed by name. */
type PageEvents = { on(event: string, listener: Listener): unknown; off(event: string, listener: Listener): unknown };
/** Private Page._snapshotForAI with the options and result fields added by scripts/playwright-patch (protocol.ts). */
type SnapshotPage = Page & { _snapshotForAI(options: {
  readonly timeout: number; readonly selector?: string | undefined; readonly maxDepth?: number | undefined;
  readonly maxNodes?: number; readonly includeFrames?: boolean;
}): Promise<{ readonly full: string; readonly scopeMissing?: boolean; readonly coverage?: {
  readonly visitedNodes: number; readonly depthLimited: boolean; readonly nodeLimited: boolean; readonly framesDeferred: number;
} }> };

export class TabState implements PaneTab {
  readonly #page: Page;
  readonly #id: string;
  #document = 1;
  #mutation = 0;
  #dialog: Dialog | undefined;
  #crashed: true | undefined;
  readonly #downloads: DownloadRecord[] = [];
  readonly #listeners: [name: string, handler: Listener][] = [];
  #pendingDialogAction: Promise<ActResult> | undefined;
  #coverage: CoverageRecord | undefined;

  constructor(id: string, page: Page) { this.#id = id; this.#page = page; }
  get id(): string { return this.#id; }
  get page(): Page { return this.#page; }
  get document(): number { return this.#document; }
  get mutation(): number { return this.#mutation; }
  get dialog(): Dialog | undefined { return this.#dialog; }
  get coverage(): CoverageRecord | undefined { return this.#coverage ? structuredClone(this.#coverage) : undefined; }

  attach(forwardDownload: DownloadForwarder, directory: string): void {
    this.#listen('framenavigated', () => { this.#document++; });
    this.#listen('frameattached', () => { this.#document++; });
    this.#listen('framedetached', () => { this.#document++; });
    this.#listen('dialog', dialog => { this.#dialog = dialog; this.#mutation++; });
    this.#listen('crash', () => { this.#crashed = true; });
    this.#listen('download', download => {
      const record: DownloadRecord = { file: download.suggestedFilename().slice(0, 200), status: 'pending' };
      this.#downloads.push(record);
      if (this.#downloads.length > 4) this.#downloads.shift();
      // The forwarder publishes a copy. In compact mode nothing else reads Playwright's own artifact, so drop it
      // after either outcome: it would otherwise stay in the artifact directory until this process exits.
      void forwardDownload(download, directory).then(path => {
        record.file = path.slice(0, 512); record.status = 'complete';
      }, () => { record.status = 'failed'; }).then(() => download.delete()).catch(() => {});
    });
    this.#page.setDefaultTimeout(3000);
    this.#page.setDefaultNavigationTimeout(10000);
  }

  #listen<Name extends keyof TabEvents>(name: Name, handler: (payload: TabEvents[Name]) => void): void {
    // TabEvents pairs each event name with the payload Playwright emits for it; that pairing justifies the cast.
    const events: PageEvents = this.#page, listener = handler as Listener;
    events.on(name, listener); this.#listeners.push([name, listener]);
  }
  consume(): void { this.#mutation++; }

  assert(document: number, mutation: number | undefined): void {
    if (this.#page.isClosed()) throw new PaneError('TAB_CLOSED', 'The observed tab is closed.');
    if (document !== this.#document || mutation !== this.#mutation) {
      throw new PaneError('STALE_VIEW', 'Tab changed since observation. Call pane_view; do not guess a target.');
    }
  }

  async snapshot(options: SnapshotOptions = {}): Promise<string> {
    this.#coverage = undefined;
    if (this.#dialog) return '';
    // Explicitly pinned private Playwright adapter, qualified by real-browser
    // tests. No tracking key: delta state belongs to our MCP client, not a Page.
    // A fresh snapshot walks the DOM, styles and child frames before projection.
    // Large pages on the Pi can take >10s. This is a ceiling, not a sleep; do not
    // race/retry it or return stale cached refs when the renderer is still busy.
    const bounded = options.capture === 'outline' || options.root !== undefined;
    const timeout = options.target || !bounded ? 15000 : options.capture === 'outline' ? 3000 : 5000;
    const depth = options.target ? 0 : options.capture === 'outline' ? (options.depth ?? 1) : undefined;
    const nodeLimit = options.target ? 1 : options.capture === 'outline' ? 256 : 1024;
    const selector = options.root ? `aria-ref=${options.root}${options.enterFrame ? ' >> internal:control=enter-frame >> body' : ''}` : undefined;
    try {
      const result = await (this.#page as SnapshotPage)._snapshotForAI({ timeout, ...(bounded ? {
        selector, maxDepth: depth, maxNodes: nodeLimit, includeFrames: false,
      } : {}) });
      if (result.scopeMissing) throw new PaneError('STALE_REF', 'Observed scope or target is no longer available. Capture a fresh outline.');
      if (bounded) {
        const raw = result.coverage;
        if (!raw || !Number.isSafeInteger(raw.visitedNodes) || raw.visitedNodes < 0 || raw.visitedNodes > nodeLimit ||
            typeof raw.depthLimited !== 'boolean' || typeof raw.nodeLimited !== 'boolean' ||
            !Number.isSafeInteger(raw.framesDeferred) || raw.framesDeferred < 0)
          throw new PaneError('SNAPSHOT_ADAPTER', 'Scoped snapshot adapter missing or invalid; verify the pinned dependency patch.');
        this.#coverage = { scope: options.root ?? 'page', ...(options.enterFrame ? { enterFrame: true } : {}),
          ...(depth !== undefined ? { depth } : {}), nodeLimit, ...raw,
          complete: !raw.depthLimited && !raw.nodeLimited && raw.framesDeferred === 0 };
      }
      return result.full;
    }
    catch (error) {
      if (!(error instanceof errors.TimeoutError)) throw error;
      throw new PaneError('SNAPSHOT_TIMEOUT', `Accessibility capture exceeded ${timeout / 1000}s. Let the page settle before a fresh pane_view; avoid immediate retries. Do not replay input.`, { cause: error });
    }
  }

  metadata(): TabMetadata {
    return {
      ...(this.#dialog ? { dialog: { type: this.#dialog.type(), message: this.#dialog.message().slice(0, 1000) } } : {}),
      ...(this.#downloads.length ? { downloads: structuredClone(this.#downloads) } : {}),
      ...(this.#crashed ? { crashed: this.#crashed } : {}),
    };
  }

  async handleDialog(accept: boolean, text?: string): Promise<void> {
    if (!this.#dialog) throw new PaneError('NO_DIALOG', 'The observed dialog no longer exists.');
    const dialog = this.#dialog;
    const pending = this.#pendingDialogAction;
    let listener!: () => void; // assigned synchronously by the Promise executor below
    const nextModal = new Promise<ActResult>(resolve => { listener = () => resolve({ modal: true }); this.#page.once('dialog', listener); });
    try {
      // Playwright marks a Dialog handled before it asks Chromium, so after a rejection (typically: somebody closed
      // it in the viewer) this object can never be handled again. Forget it either way, or it poisons the tab.
      const refused = await (accept ? dialog.accept(text) : dialog.dismiss()).then(() => undefined, (error: unknown) => ({ error }));
      if (this.#dialog === dialog) this.#dialog = undefined;
      if (pending) {
        const outcome = await Promise.race([pending, nextModal]);
        if (!outcome.modal) this.#pendingDialogAction = undefined;
        if (outcome.error && !refused) throw new PaneError('INTERRUPTED_ACTION', 'The earlier dialog-interrupted action stopped. Observe current state.');
      }
      if (refused) throw refused.error;
    } finally { this.#page.off('dialog', listener); }
  }

  async act(work: () => unknown): Promise<ActResult> {
    if (this.#dialog || this.#pendingDialogAction) throw new PaneError('DIALOG_OPEN', 'Handle the dialog before further browser input.');
    let listener!: () => void; // assigned synchronously by the Promise executor below
    const modal = new Promise<ActResult>(resolve => { listener = () => resolve({ modal: true }); this.#page.once('dialog', listener); });
    const action = Promise.resolve().then(work).then((): ActResult => ({}), (error: unknown): ActResult => ({ error }));
    try {
      const result = await Promise.race([action, modal]);
      // Only an observed modal may suspend an action. No other input is allowed
      // until explicit dialog handling awaits its original completion.
      if (result.modal) this.#pendingDialogAction = action;
      if (result.error) throw result.error;
      return result;
    } finally { this.#page.off('dialog', listener); }
  }

  async releaseWhenSettled(cleanup: () => unknown): Promise<void> {
    if (!this.#pendingDialogAction) { await cleanup(); return; }
    // A dialog may pause Playwright after it issued input. Keep handles alive,
    // but return MCP control so the agent can explicitly handle that dialog.
    void this.#pendingDialogAction.then(cleanup).catch(() => {});
  }

  detach(): void {
    const events: PageEvents = this.#page;
    for (const [name, handler] of this.#listeners) events.off(name, handler);
    this.#listeners.length = 0;
  }
}
