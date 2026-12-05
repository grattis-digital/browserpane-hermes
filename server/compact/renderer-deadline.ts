import { PaneError } from './errors.ts';

/** Bounds renderer round trips that Playwright does not time out itself (title, evaluate, raw mouse input). */
export class RendererDeadline {
  // Chromium answers these on the renderer main thread, so a tab stuck in synchronous script would otherwise hold
  // the shared executor forever. The abandoned call stays subscribed here: its late settlement, a rejection
  // included, is consumed by this race and can never surface as an unhandled rejection.
  static async race<Result>(work: Promise<Result>, ms = 3000): Promise<Result> {
    let timer: NodeJS.Timeout | undefined;
    const expired = new Promise<never>((_, reject) => {
      timer = setTimeout(() => reject(new PaneError('BROWSER_ERROR',
        `Renderer did not answer within ${ms / 1000}s; the tab may be busy or crashed. Observe again before further input.`)), ms);
    });
    try { return await Promise.race([work, expired]); }
    finally { clearTimeout(timer); }
  }
}
