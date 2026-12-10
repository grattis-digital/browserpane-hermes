import assert from 'node:assert/strict';
import { mkdtemp, mkdir, readFile, realpath, rm } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { basename, join } from 'node:path';
import { setTimeout as delay } from 'node:timers/promises';
import { chromium, type BrowserContext, type Page } from 'playwright';
import { forwardDownload } from '../server/mcp-downloads.ts';
import { SharedBrowser } from '../server/compact/browser.ts';
import { SerialExecutor } from '../server/compact/executor.ts';
import { RequestLedger } from '../server/compact/request-ledger.ts';
import { ObservationStore } from '../server/compact/observations.ts';
import { SharedUploads } from '../server/compact/uploads.ts';
import { ActionSteps } from '../server/compact/action-steps.ts';
import { ActionRunner } from '../server/compact/action-runner.ts';
import { FlowRunner } from '../server/compact/flow-runner.ts';
import { PaneSession } from '../server/compact/session.ts';
import { FocusLease } from '../server/compact/focus-lease.ts';
import type { TabState } from '../server/compact/tab-state.ts';
import type {
  ActOutcome, ActionStep, FlowOutcome, FlowStage, Observation, PaneContent, PaneToolName, PaneViewArgs, ReadData, TabRecord,
  WaitCondition,
} from '../server/compact/tool-types.ts';

export type FixtureSession = { readonly lease: string; request: number; readonly engine: PaneSession };
/** Fields of every JSON envelope. A failed call carries only these plus `error` and `completed: 0`. */
type Envelope = { readonly v: 1; readonly lease: string };
/** The success envelope of each tool, as PaneSession serializes it into the first text item of its result. */
export type CompactValues = {
  /** These checks never pass `since`, so a view is always `mode: 'full'` with its text. */
  readonly pane_view: Envelope & Observation & { readonly text: string };
  readonly pane_act: Envelope & ActOutcome; readonly pane_flow: Envelope & FlowOutcome;
  readonly pane_tabs: Envelope & { readonly tabs: TabRecord[] };
  readonly pane_read: Envelope & { readonly tab: string; readonly view: string; readonly data: ReadData };
  readonly pane_image: { readonly v: 1; readonly tab: string; readonly view: string; readonly imageBytes: number };
};
/** What CompactEngineFixture.call() returns: the envelope plus the result's error flag. */
export type CompactReply<Name extends PaneToolName> = CompactValues[Name] & { readonly isError: boolean };
export type ViewReply = CompactReply<'pane_view'>;
export type ActReply = CompactReply<'pane_act'>;
export type FlowReply = CompactReply<'pane_flow'>;
/** The part of a compact tool result its MCP clients read: PaneToolResult documents the first content item as the JSON envelope. */
export type CompactTextReply = { content: { type: 'text'; text: string }[] };
/** pane_view arguments; an explicitly undefined member (for example a missing `cursor`) is sent as absent. */
export type ViewOptions = { readonly [Key in keyof PaneViewArgs]?: PaneViewArgs[Key] | undefined };
export type ViewRef = { readonly tab: string; readonly view: string };
export type ActExtra = { readonly wait?: WaitCondition; readonly observe?: 'none' | 'delta' | 'full' };
export type FlowExtra = { readonly tab?: string; readonly view?: string; readonly observe?: 'none' | 'full' };
/** Private Page._snapshotForAI with the options and result fields added by scripts/playwright-patch (protocol.ts). */
export type SnapshotCall = (options: {
  readonly timeout: number; readonly selector?: string; readonly maxDepth?: number; readonly maxNodes?: number;
  readonly includeFrames?: boolean; readonly track?: string;
}) => Promise<{ readonly full: string; readonly incremental?: string; readonly scopeMissing?: boolean; readonly coverage?: {
  readonly visitedNodes: number; readonly depthLimited: boolean; readonly nodeLimited: boolean; readonly framesDeferred: number;
} }>;
export type SnapshotPage = Page & { _snapshotForAI: SnapshotCall };
export type OwnedTab = TabState & { readonly page: SnapshotPage };
// Erased at runtime: names the marker that assertOwnership()'s serialized callbacks set and read in the page.
declare const window: Window & { __compactOwnershipMarker?: string };

/** Owns a fresh profile and CDP attachment; accepts no existing browser endpoint. */
export class CompactEngineFixture {
  // start() assigns every field below. Apart from close(), each method requires a started fixture: their #context and
  // #browser bangs rely on that, and an unstarted fixture still throws on the same reads as before.
  #temporary: string | undefined;
  #identity: string | undefined;
  #context: BrowserContext | undefined;
  #browser: SharedBrowser | undefined;
  #executor: SerialExecutor | undefined;
  #focus: FocusLease | undefined;
  #actions!: ActionRunner;
  readonly #sessions: FixtureSession[] = [];
  #counter = 0;

  async start({ maxTabs = 1 }: { readonly maxTabs?: number } = {}): Promise<this> {
    this.#temporary = await mkdtemp(join(tmpdir(), 'bpane-compact-engine-'));
    this.#identity = await realpath(this.#temporary);
    const profile = join(this.#temporary, 'profile');
    await mkdir(join(this.#temporary, 'shared'));
    this.#context = await chromium.launchPersistentContext(profile, { executablePath: chromium.executablePath(),
      headless: true, chromiumSandbox: true,
      viewport: { width: 1280, height: 720 }, deviceScaleFactor: 1, serviceWorkers: 'block',
      args: ['--remote-debugging-port=0', '--remote-debugging-address=127.0.0.1', '--disable-background-networking'] });
    // The launcher connection is only an oracle: don't let its default dialog
    // auto-dismiss race the separate compact CDP attachment's explicit handler.
    for (const page of this.#context.pages()) page.on('dialog', () => {});
    this.#context.on('page', page => page.on('dialog', () => {}));
    await this.#context.route('**/*', route => route.abort('blockedbyclient'));
    const [port] = (await readFile(join(profile, 'DevToolsActivePort'), 'utf8')).split('\n');
    assert.match(port!, /^\d+$/); // String.prototype.split always returns at least one element.
    // As in the product (server/compact/main.ts): unset means throttle, which attaches without focus emulation and
    // engages it per tool job. BPANE_BACKGROUND_TABS=run checks the emulation on every page instead.
    const throttle = (process.env.BPANE_BACKGROUND_TABS || 'throttle') === 'throttle';
    process.env.BPANE_PLAYWRIGHT_FOCUS_EMULATION = throttle ? 'off' : 'on';
    const connection = await chromium.connectOverCDP(`http://127.0.0.1:${port}`);
    // A CDP attachment exposes the browser's default context; without one start() below still throws, as before.
    const context = connection.contexts()[0]!;
    this.#browser = new SharedBrowser(connection, context, forwardDownload, join(this.#temporary, 'shared'), maxTabs);
    this.#focus = throttle ? new FocusLease({ open: page => context.newCDPSession(page) }) : undefined;
    this.#browser.start(); this.#executor = new SerialExecutor();
    this.#actions = new ActionRunner(this.#browser, new ActionSteps(this.#browser, new SharedUploads(join(this.#temporary, 'shared'))), () => performance.now());
    return this;
  }

  async reset(html: string): Promise<Page> {
    const page = this.#context!.pages()[0]!; // The owned browser never closes its first page (LAST_TAB).
    await page.goto('about:blank'); await page.setContent(html);
    return page;
  }

  session(): FixtureSession {
    const lease = `test-lease-${++this.#counter}`;
    const observations = new ObservationStore();
    const session = { lease, request: 0, engine: new PaneSession({ browser: this.#browser!, executor: this.#executor!,
      actions: this.#actions, observations,
      flow: new FlowRunner({ browser: this.#browser!, actions: this.#actions, observations }),
      ledger: new RequestLedger(), lease, focus: this.#focus }) };
    this.#sessions.push(session); return session;
  }

  async call<Name extends PaneToolName>(session: FixtureSession, name: Name, args: object = {}): Promise<CompactReply<Name>> {
    const result = await session.engine.callTool(name, args);
    // The one place a tool result is typed: PaneToolResult documents its first content item as the JSON envelope, read
    // here as the success envelope of the tool that was called. A failed call carries only `error`, `completed` and
    // `isError`; the checks assert on those, and reading any other field of a failed reply fails the check as before.
    return { ...JSON.parse((result.content[0] as Extract<PaneContent, { type: 'text' }>).text), isError: result.isError === true };
  }

  view(session: FixtureSession, options: ViewOptions = {}): Promise<ViewReply> { return this.call(session, 'pane_view', options); }

  act(session: FixtureSession, view: ViewRef | undefined, steps: readonly ActionStep[], extra: ActExtra = {}): Promise<ActReply> {
    return this.call(session, 'pane_act', { lease: session.lease, request: ++session.request,
      ...(view ? { tab: view.tab, view: view.view } : {}), steps, ...extra });
  }

  flow(session: FixtureSession, stages: readonly FlowStage[], extra: FlowExtra = {}): Promise<FlowReply> {
    return this.call(session, 'pane_flow', { lease: session.lease, request: ++session.request,
      stages, ...extra });
  }

  static ref(view: { readonly text: string }, name: string): string {
    const lines = view.text.split('\n').filter(line => line.includes(`"${name}"`));
    assert.equal(lines.length, 1, `Expected exactly one synthetic target: ${name}`);
    const ref = lines[0]!.match(/\[ref=([a-z0-9]+)\]/)?.[1]; assert(ref); return ref; // lines[0]: exactly one line was asserted.
  }

  sharedPath(name: string): string { return join(this.#temporary!, 'shared', name); }
  // The two casts: the pinned, patched Playwright page carries the private snapshot adapter named by SnapshotPage.
  pageFor(tab: string): SnapshotPage { return this.#browser!.tab(tab).page as SnapshotPage; }
  tabFor(tab: string): OwnedTab { return this.#browser!.tab(tab) as OwnedTab; } // Owned benchmark instrumentation only.

  /** Simulate a human-created tab in this owned browser, never via MCP new. */
  async openPage(): Promise<TabRecord> {
    await this.#context!.newPage();
    const deadline = performance.now() + 3000;
    while ((await this.#browser!.list()).length !== this.#context!.pages().length && performance.now() < deadline) await delay(10);
    const tabs = await this.#browser!.list();
    assert.equal(tabs.length, this.#context!.pages().length);
    return tabs.at(-1)!; // The page opened above is listed once the counts match.
  }

  async waitForTabs(count: number): Promise<void> {
    const deadline = performance.now() + 3000;
    while (this.#context!.pages().length !== count && performance.now() < deadline) await delay(10);
    assert.equal(this.#context!.pages().length, count, 'Actual browser tab count must match the completed lifecycle operation');
  }

  async assertOwnership(): Promise<void> {
    for (const session of this.#sessions) await session.engine.close();
    const page = this.#context!.pages()[0]!; assert(!page.isClosed()); // The owned browser never closes its first page.
    await page.evaluate(() => { window.__compactOwnershipMarker = 'still-shared'; });
    await this.#browser!.disconnect(); this.#browser = undefined;
    // Pinned Playwright returns the owning Browser for a persistent context; null would still throw here, as before.
    assert(this.#context!.browser()!.isConnected());
    assert.equal(await page.evaluate(() => window.__compactOwnershipMarker), 'still-shared');
  }

  async close(): Promise<void> {
    const errors: unknown[] = [], attempt = async (work: () => Promise<unknown>): Promise<void> => { try { await work(); } catch (error) { errors.push(error); } };
    for (const session of this.#sessions) await attempt(() => session.engine.close());
    this.#executor?.close();
    this.#focus?.close();
    await attempt(async () => { await this.#browser?.disconnect(); });
    // The launcher oracle observes dialogs handled by a separate CDP client.
    // Pinned Playwright retains those now-stale Dialog objects in this context;
    // context.close() tries dismissing old beforeunload dialogs on closed pages.
    // Close the explicitly owned launcher browser instead, without suppressing errors.
    await attempt(async () => {
      const owned = this.#context?.browser();
      await owned?.close();
      if (owned) assert.equal(owned.isConnected(), false, 'Owned Chromium must disconnect on cleanup');
    });
    await attempt(async () => {
      if (!this.#temporary) return;
      assert(basename(this.#temporary).startsWith('bpane-compact-engine-'));
      assert.equal(await realpath(this.#temporary), this.#identity);
      await rm(this.#temporary, { recursive: true }); this.#temporary = undefined;
    });
    if (errors.length) throw new AggregateError(errors, 'Owned compact engine fixture cleanup failed');
  }
}
