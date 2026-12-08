import type { SnapshotPatchFile } from './protocol.ts';

/**
 * Bounded page wait in connectOverCDP.
 *
 * The pinned Playwright returns from connectOverCDP only after every open page has answered its setup commands
 * (Page.enable, Runtime.enable, ...). A page whose renderer cannot answer, because a script never yields, a
 * synchronous request blocks it, a dialog is open, or the tab crashed or was discarded, holds the attach without
 * bound. With a timeout, this waits for the pages at most half of it; the pages that have not answered by then
 * keep initialising and are reported through the context's page event when they do, as pages opened later are.
 * Without a timeout (0) the upstream wait is unchanged.
 */
export class AttachPagesPatch {
  static files(): SnapshotPatchFile[] {
    return [
      { path: 'lib/server/chromium/chromium.js', sha256: 'd0654b642b4bf89042d3c96661df10681128e96e36c9c9f341794e37eda13f35', changes: [
        ['        originalLaunchOptions: {}\n      };\n      (0, import_browserContext.validateBrowserContextOptions)(persistent, browserOptions);',
          '        originalLaunchOptions: {},\n        pageWaitMs: progress.timeout ? progress.timeout / 2 : 0\n      };\n' +
          '      (0, import_browserContext.validateBrowserContextOptions)(persistent, browserOptions);'],
      ] },
      { path: 'lib/server/chromium/crBrowser.js', sha256: '47ef83a3defabc88e3c3b432c5bca3adf1b52992c4e32f9b7fdbf29eac5f8588', changes: [
        ['    await browser._waitForAllPagesToBeInitialized();\n    return browser;',
          '    await browser._waitForAllPagesToBeInitialized(options.pageWaitMs);\n    return browser;'],
        ['  async _waitForAllPagesToBeInitialized() {\n    await Promise.all([...this._crPages.values()].map((crPage) => crPage._page.waitForInitializedOrError()));\n  }',
          `  async _waitForAllPagesToBeInitialized(boundMs) {
    const pages = Promise.all([...this._crPages.values()].map((crPage) => crPage._page.waitForInitializedOrError()));
    if (!boundMs)
      return await pages;
    let timer;
    await Promise.race([pages, new Promise((resolve) => {
      timer = setTimeout(resolve, boundMs);
    })]).finally(() => clearTimeout(timer));
  }`],
      ] },
    ];
  }
}
