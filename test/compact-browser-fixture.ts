import assert from 'node:assert/strict';
import { EventEmitter } from 'node:events';
import { SharedBrowser, type BrowserLink, type SharedContext } from '../server/compact/browser.ts';
import { PaneSession } from '../server/compact/session.ts';
import { SerialExecutor } from '../server/compact/executor.ts';
import { RequestLedger } from '../server/compact/request-ledger.ts';
import { ObservationStore } from '../server/compact/observations.ts';
import { ActionRunner } from '../server/compact/action-runner.ts';
import { FlowRunner } from '../server/compact/flow-runner.ts';
import { ActionSteps } from '../server/compact/action-steps.ts';
import type { PaneFocus, PaneTimings, PaneUploads } from '../server/compact/contract-types.ts';
import type { ActOutcome, ErrorInfo, FlowOutcome, Observation, TabRecord } from '../server/compact/tool-types.ts';

/** Private Page._snapshotForAI as TabState drives it; scripts/playwright-patch adds the bounded options and coverage. */
export type SnapshotRequest = {
  readonly timeout: number; readonly selector?: string | undefined; readonly maxDepth?: number | undefined;
  readonly maxNodes?: number; readonly includeFrames?: boolean;
};
export type SnapshotReply = { readonly full: string; readonly scopeMissing?: boolean; readonly coverage?: {
  readonly visitedNodes: number; readonly depthLimited: boolean; readonly nodeLimited: boolean; readonly framesDeferred: number;
} };
type SyntheticHandle = { evaluate(): Promise<string | null>; dispose(): Promise<void> };
type SyntheticCdpSession = { send(): Promise<{ windowId: number }>; detach(): Promise<void> };

type Envelope = { readonly v: 1; readonly lease: string };
/** PaneSession answers a rejected call with `{ error, completed: 0 }` in place of the tool's payload. */
type Rejection = { readonly error?: ErrorInfo; readonly completed?: number };
/** Parsed JSON envelope per tool, in the server's own result types. Tests read payload and rejection off one value:
 *  a field that a reply does not carry reads as undefined and fails the assertion that reads it. */
export type ToolReply = {
  readonly pane_tabs: Envelope & Rejection & { readonly tabs: TabRecord[] };
  readonly pane_view: Envelope & Rejection & Observation;
  readonly pane_act: Envelope & ActOutcome;
  readonly pane_flow: Envelope & FlowOutcome;
};

class SyntheticPage extends EventEmitter {
  declare address: string;
  declare readonly windowId: number;
  declare closed: boolean;
  declare readonly navigations: string[];
  declare activations: number;
  declare snapshotText: string;
  declare snapshotCalls: number;
  /** Installed only by tests whose input reaches an element guard: ActionRunner pins each target with one query. */
  declare $?: () => Promise<SyntheticHandle | null>;
  constructor(url: string, windowId = 1) { super(); this.address = url; this.windowId = windowId; this.closed = false; this.navigations = []; this.activations = 0;
    this.snapshotText = '- heading "Synthetic shared tab" [level=1]'; this.snapshotCalls = 0; }
  isClosed(): boolean { return this.closed; }
  url(): string { return this.address; }
  async title(): Promise<string> { return 'Synthetic shared tab'; }
  setDefaultTimeout(): void {}
  setDefaultNavigationTimeout(): void {}
  async _snapshotForAI(_options: SnapshotRequest): Promise<SnapshotReply> { this.snapshotCalls++; return { full: this.snapshotText }; }
  async goto(url: string): Promise<void> { this.address = url; this.navigations.push(url); this.emit('framenavigated'); }
  async bringToFront(): Promise<void> { this.activations++; }
  async close(): Promise<void> { this.closed = true; this.emit('close'); }
}

/** The shared context's members that SharedBrowser drives; the fixture installs them as counting closures. */
class SyntheticContext extends EventEmitter {
  declare pages: () => SyntheticPage[];
  declare newCDPSession: (page: SyntheticPage) => Promise<SyntheticCdpSession>;
  declare newPage: () => Promise<SyntheticPage>;
}

/** In-memory browser boundary: all page creation, navigation and focus are counted. */
export class CompactBrowserFixture {
  declare readonly pages: SyntheticPage[];
  declare creations: number;
  declare connected: boolean;
  declare sessionCount: number;
  declare readonly context: SyntheticContext;
  declare readonly connection: BrowserLink;
  declare readonly browser: SharedBrowser;
  declare readonly executor: SerialExecutor;
  declare actions: ActionRunner;
  /** Chrome window reported for the next created page; unset means the anchor's window. */
  declare newWindowId?: number;

  constructor(urls = ['https://fixture.test/first', 'https://fixture.test/second'], maxTabs = 1) {
    this.pages = urls.map(url => new SyntheticPage(url));
    this.creations = 0; this.connected = true; this.sessionCount = 0;
    this.context = new SyntheticContext();
    this.context.pages = () => this.pages.filter(page => !page.isClosed());
    this.context.newCDPSession = async page => ({ send: async () => ({ windowId: page.windowId }), detach: async () => {} });
    this.context.newPage = async () => {
      this.creations++;
      const page = new SyntheticPage('about:blank', this.newWindowId ?? 1);
      this.pages.push(page); this.context.emit('page', page); return page;
    };
    // No fixture test loses its CDP link; test/compact-hardening.test.ts drives that with its own link.
    this.connection = { isConnected: () => this.connected, close: async () => { this.connected = false; }, on() {}, off() {} };
    // The one hand-off of the fakes: SyntheticContext and its SyntheticPages deliberately implement only the
    // BrowserContext/Page members that SharedBrowser, TabState and PaneSession call in these tests.
    const context = this.context as unknown as SharedContext;
    // No fixture test downloads or uploads; both collaborators are required by the contracts and never called.
    const uploads: PaneUploads = { resolve: async () => { throw new Error('Synthetic browser has no upload directory'); } };
    this.browser = new SharedBrowser(this.connection, context, async () => '/synthetic-shared/downloads/synthetic', '/synthetic-shared/downloads', maxTabs);
    this.browser.start();
    this.executor = new SerialExecutor();
    this.actions = new ActionRunner(this.browser, new ActionSteps(this.browser, uploads), () => 0);
  }
  /** One of the fixture's pages in creation order; a missing index fails the test instead of reading undefined. */
  page(index: number): SyntheticPage {
    const page = this.pages[index];
    assert(page, `Synthetic page ${index} does not exist`);
    return page;
  }
  session({ metrics, focus }: { readonly metrics?: PaneTimings; readonly focus?: PaneFocus } = {}): PaneSession {
    const lease = `lease-${++this.sessionCount}`;
    const observations = new ObservationStore();
    return new PaneSession({ browser: this.browser, executor: this.executor, actions: this.actions,
      observations, flow: new FlowRunner({ browser: this.browser, actions: this.actions, observations }),
      ledger: new RequestLedger(), lease, metrics, focus });
  }
  /** Decodes the JSON envelope that every tool result carries as its first text item. */
  static reply<Name extends keyof ToolReply>(_tool: Name, result: object): ToolReply[Name] {
    const content: unknown = 'content' in result ? result.content : undefined;
    const first: unknown = Array.isArray(content) ? content[0] : undefined;
    assert(typeof first === 'object' && first !== null && 'text' in first && typeof first.text === 'string',
      'Tool result must start with its JSON text item');
    // PaneSession serialized its own typed outcome for the named tool; ToolReply names exactly that type.
    return JSON.parse(first.text) as ToolReply[Name];
  }
  /** The text of a full view; a view without text fails the test instead of reading undefined. */
  static text(view: { readonly text?: string }): string {
    assert(view.text !== undefined, 'Expected a view that carries its text');
    return view.text;
  }
  async call<Name extends keyof ToolReply>(session: PaneSession, name: Name, args: unknown = {}): Promise<ToolReply[Name]> {
    return CompactBrowserFixture.reply(name, await session.callTool(name, args));
  }
  async close(): Promise<void> { this.executor.close(); await this.browser.disconnect(); }
}
