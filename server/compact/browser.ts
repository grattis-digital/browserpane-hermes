import { setImmediate as nextTurn } from 'node:timers/promises';
import { TabState } from './tab-state.ts';
import type { Browser, BrowserContext, Page } from 'playwright-core';
import { PaneError } from './errors.ts';
import { RendererDeadline } from './renderer-deadline.ts';
import type { DownloadForwarder, PaneBrowser, TabAnchor } from './contract-types.ts';
import type { TabRecord } from './tool-types.ts';

/** The parts of the CDP connection and its shared context that this class drives. */
export type BrowserLink = Pick<Browser, 'isConnected' | 'close'> & {
  on(event: 'disconnected', listener: () => void): unknown; off(event: 'disconnected', listener: () => void): unknown;
};
export type SharedContext = Pick<BrowserContext, 'on' | 'off' | 'pages' | 'newCDPSession' | 'newPage'>;

export class SharedBrowser implements PaneBrowser {
  readonly #browser: BrowserLink;
  readonly #context: SharedContext;
  readonly #tabs = new Map<string, TabState>();
  #counter = 0;
  #popupVersion = 0;
  readonly #forward: DownloadForwarder;
  readonly #directory: string;
  #pageHandler: ((page: Page) => void) | undefined;
  #lostHandler: (() => void) | undefined;
  #defaultTab: string | undefined;
  readonly #maxTabs: number;

  constructor(browser: BrowserLink, context: SharedContext, forwardDownload: DownloadForwarder, downloadDirectory: string, maxTabs = 1) {
    if (!Number.isSafeInteger(maxTabs) || maxTabs < 1 || maxTabs > 16) {
      throw new PaneError('INVALID_CONFIG', 'Maximum shared tabs must be an integer from 1 to 16.');
    }
    this.#browser = browser; this.#context = context;
    this.#forward = forwardDownload; this.#directory = downloadDirectory;
    this.#maxTabs = maxTabs;
  }

  /** `onLost` reports a CDP link that closed without disconnect(): it never recovers, so only its owner can react. */
  start(onLost?: () => void): void {
    this.#pageHandler = page => { this.#popupVersion++; this.#register(page); };
    this.#context.on('page', this.#pageHandler);
    for (const page of this.#context.pages()) this.#register(page);
    if (!onLost) return;
    this.#lostHandler = onLost;
    this.#browser.on('disconnected', onLost);
    if (!this.connected) onLost();
  }

  #register(page: Page): TabState | undefined {
    for (const tab of this.#tabs.values()) if (tab.page === page) return tab;
    if (page.isClosed() || this.#tabs.size >= 64) return undefined;
    const tab = new TabState(`t${++this.#counter}`, page);
    this.#tabs.set(tab.id, tab);
    tab.attach(this.#forward, this.#directory);
    page.once('close', () => { tab.detach(); this.#tabs.delete(tab.id); });
    return tab;
  }

  get popupVersion(): number { return this.#popupVersion; }
  get connected(): boolean { return this.#browser.isConnected(); }

  #default(): TabState | undefined {
    const current = this.#defaultTab === undefined ? undefined : this.#tabs.get(this.#defaultTab);
    if (current && !current.page.isClosed()) return current;
    const tabs = [...this.#tabs.values()].filter(tab => !tab.page.isClosed());
    // Prefer a web/new-tab page to extension or DevTools UI on first selection.
    // Registration order is stable, but is not the visual Chrome tab-strip order.
    const tab = tabs.find(candidate => /^(?:https?:|about:blank(?:[#?]|$)|chrome:\/\/(?:newtab|new-tab-page)\/?$)/.test(candidate.page.url())) ?? tabs[0];
    this.#defaultTab = tab?.id;
    return tab;
  }

  tab(id?: string): TabState {
    this.#assertConnected();
    const tab = id === undefined ? this.#default() : this.#tabs.get(id);
    if (id === undefined && !tab) throw new PaneError('NO_TAB', 'No open shared tab. Call pane_tabs for a lease, then explicitly create one with pane_act new.');
    if (!tab || tab.page.isClosed()) throw new PaneError('UNKNOWN_TAB', 'Call pane_tabs and select an existing tab ID.');
    return tab;
  }

  async list(): Promise<TabRecord[]> {
    this.#assertConnected();
    const records = await Promise.all([...this.#tabs.values()].map(async tab => ({ tab, title: await this.#title(tab) })));
    this.#assertConnected();
    // Reconcile after all title requests: a close can happen during any await.
    // Select/mark the surviving default now, not the one from before the await.
    const defaultTab = this.#default();
    return records.filter((record): record is { tab: TabState; title: string } => record.title !== undefined && !record.tab.page.isClosed()).map(({ tab, title }) => ({
      tab: tab.id, url: tab.page.url().slice(0, 4096),
      title,
      ...(tab === defaultTab ? { default: true } : {}),
      ...tab.metadata(),
    }));
  }

  #assertConnected(): void {
    if (!this.connected) throw new PaneError('DISCONNECTED', 'Browser disconnected. Reconnect after service recovery.');
  }

  async #title(tab: TabState): Promise<string | undefined> {
    if (tab.page.isClosed()) return undefined;
    try { return tab.dialog ? '' : (await RendererDeadline.race(tab.page.title())).slice(0, 300); }
    catch {
      // The closing target's rejection may precede its close event by one turn.
      // No retries/message matching: only confirmed closure permits omission.
      if (!tab.page.isClosed()) await nextTurn();
      // A stuck or crashed renderer keeps its tab listed with an unavailable title; it must not fail the others.
      return tab.page.isClosed() ? undefined : '';
    }
  }

  assertCanCreate(anchor?: TabAnchor): void {
    this.#assertConnected();
    const pages = this.#context.pages().filter(page => !page.isClosed());
    if (pages.length && !anchor) throw new PaneError('TAB_REQUIRED', 'Observe an existing tab and supply its tab and latest view to open a tab beside it.');
    if (anchor && (anchor.page.isClosed() || !pages.includes(anchor.page))) throw new PaneError('UNKNOWN_TAB', 'Anchor tab closed. Observe an existing tab again.');
    if (pages.length >= this.#maxTabs) throw new PaneError('TAB_LIMIT', `Shared browser has ${pages.length} tabs; limit is ${this.#maxTabs}. Reuse or explicitly close a tab before creating another.`);
  }

  async #windowId(page: Page): Promise<number> {
    const session = await this.#context.newCDPSession(page);
    try {
      const { windowId } = await session.send('Browser.getWindowForTarget');
      if (!Number.isSafeInteger(windowId)) throw new PaneError('WINDOW_UNKNOWN', 'Chrome did not identify the tab window.');
      return windowId;
    }
    finally { await session.detach(); }
  }

  async create(anchor?: TabAnchor): Promise<TabState> {
    this.assertCanCreate(anchor);
    const windowId = anchor ? await this.#windowId(anchor.page) : undefined;
    if (anchor) await anchor.page.bringToFront();
    const page = await this.#context.newPage();
    try {
      if (this.#context.pages().filter(candidate => !candidate.isClosed()).length > this.#maxTabs) {
        throw new PaneError('TAB_LIMIT', 'Tab limit was reached while creating; new tab was closed.');
      }
      if (anchor && await this.#windowId(page) !== windowId) {
        throw new PaneError('WINDOW_MISMATCH', 'Chrome opened another window; new tab was closed.');
      }
    } catch (error) {
      await page.close();
      throw error;
    }
    const tab = this.#register(page);
    if (!tab) throw new PaneError('TAB_LIMIT', 'New tab exists but the tab registry is full.');
    return tab;
  }

  async closeTab(tab: TabAnchor): Promise<void> {
    if (this.#context.pages().length <= 1) throw new PaneError('LAST_TAB', 'Keep the last shared browser tab open.');
    await tab.page.close({ runBeforeUnload: true });
  }

  async disconnect(): Promise<void> {
    if (this.#pageHandler) this.#context.off('page', this.#pageHandler);
    if (this.#lostHandler) this.#browser.off('disconnected', this.#lostHandler);
    for (const tab of this.#tabs.values()) tab.detach();
    this.#tabs.clear();
    // The pinned connectOverCDP adapter closes its connection, not Chromium.
    // Session close never calls this; only process shutdown owns it.
    await this.#browser.close();
  }
}
