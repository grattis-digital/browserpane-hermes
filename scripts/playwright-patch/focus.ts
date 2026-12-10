import type { SnapshotPatchFile } from './protocol.ts';

/**
 * Focus emulation that the compact engine can leave off.
 *
 * The pinned Playwright sends Emulation.setFocusEmulationEnabled to every page it attaches to. Chromium implements
 * that by counting the tab as captured, so every tab of the shared browser stays visible and focused for as long as
 * the engine is attached: background tabs keep painting, run animation frames and never get Chromium's background
 * throttling. With BPANE_PLAYWRIGHT_FOCUS_EMULATION=off in the process environment, which only the compact engine
 * sets (server/compact/main.ts), the page set-up leaves it out and the engine enables it per tab while it works there
 * (server/compact/focus-lease.ts). Unset, the upstream behaviour is unchanged.
 */
export class FocusEmulationPatch {
  static files(): SnapshotPatchFile[] {
    return [
      { path: 'lib/server/chromium/crPage.js', sha256: 'd16bb6d829242e0417f651e1bdcbde08b8650feac9ad223ab9c01e246b1be3ad', changes: [
        ['      if (this._isMainFrame())\n        promises.push(this._client.send("Emulation.setFocusEmulationEnabled", { enabled: true }));',
          '      if (this._isMainFrame() && process.env.BPANE_PLAYWRIGHT_FOCUS_EMULATION !== "off")\n' +
          '        promises.push(this._client.send("Emulation.setFocusEmulationEnabled", { enabled: true }));'],
      ] },
    ];
  }
}
