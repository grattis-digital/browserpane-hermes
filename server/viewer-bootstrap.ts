import type { BootstrapTicket } from './gateway-admin.ts';

/** What a bootstrap needs from the rest of the server; main.ts passes the real ones, tests fakes. */
export type ViewerBootstrapPorts = {
  /** The gateway admits one viewer (the GPU capture path); false where it admits several. */
  readonly singleViewer: boolean;
  /** Viewers connected right now, or undefined when the gateway cannot tell. */
  readonly connectedViewers: () => Promise<number | undefined>;
  /** Wakes a resting browser and resolves with the milliseconds that took; absent when idle suspend is off. */
  readonly wake?: () => Promise<number>;
  readonly ticket: () => Promise<BootstrapTicket>;
};
/** `otherViewers` alone: the one viewer place is taken, and no ticket was issued. */
export type ViewerBootstrapAnswer = (BootstrapTicket & { readonly wokeMs: number }) | { readonly otherViewers: number };

/** The answer to a viewer's `POST /bootstrap`. */
export class ViewerBootstrap {
  /**
   * A viewer the gateway would refuse is told so instead: no ticket it cannot use, and no wake, or a tab that keeps
   * asking would keep the browser from resting. An unknown count goes ahead as before.
   */
  static async answer(ports: ViewerBootstrapPorts): Promise<ViewerBootstrapAnswer> {
    const otherViewers = ports.singleViewer ? await ports.connectedViewers() ?? 0 : 0;
    if (otherViewers > 0) return { otherViewers };
    // The viewer connects right after this reply: its first picture needs a running browser.
    // `wokeMs` lets the viewer say that the browser was resting; 0 when it was awake or the setting is off.
    const wokeMs = await ports.wake?.() ?? 0;
    return { ...await ports.ticket(), wokeMs };
  }
}
