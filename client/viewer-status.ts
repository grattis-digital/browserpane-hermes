/** What the page knows about a connected session when it writes its status line. */
export interface ViewerStatusInput {
  /** Picture updates the session has taken since it connected. */
  readonly batches: number;
  /** How long the session's oldest unanswered ping has waited, from its `getLinkStats()`. */
  readonly overdueMs: number;
  /** Milliseconds the resting browser took to wake for this connection; 0 when it was awake. */
  readonly wokeMs: number;
}

/** A ping is sent every second; one that has waited this long means the picture stream is behind. */
export const BEHIND_AFTER_MS = 1500;
/** How often the page asks its session for pings while it shows the status. */
export const STATUS_PING_MS = 1000;
/** How often a viewer that found the one viewer place taken asks again. */
export const TAKEN_RETRY_MS = 5000;

/**
 * The status line of a connected viewer. It says what the viewer is waiting for instead of showing a picture that
 * looks ready and does not react. Every text starts with "Connected": checks and people read that word.
 */
export class ViewerStatus {
  static readonly READY = 'Connected · shared with Hermes';
  /** Not connected, and not for lack of trying: the browser is shown to one viewer at a time and another has it. */
  static readonly TAKEN = 'In use by another viewer · waiting…';
  static readonly TAKEN_HINT = 'GPU mode shows the browser to one viewer at a time. Close the other viewer, also a tab '
    + 'in the background of another browser; this one then connects by itself.';

  /** `otherViewers` of a bootstrap answer: viewers already connected where only one is admitted. */
  static taken(otherViewers: unknown): boolean { return typeof otherViewers === 'number' && otherViewers > 0; }

  /** `busy` is true while the picture is not current. */
  static of(input: ViewerStatusInput): { readonly text: string; readonly busy: boolean } {
    if (input.batches <= 0) {
      return { text: input.wokeMs > 0 ? 'Connected · waking the browser…' : 'Connected · receiving the picture…', busy: true };
    }
    if (input.overdueMs >= BEHIND_AFTER_MS) {
      return { text: `Connected · picture ${ViewerStatus.seconds(input.overdueMs)} s behind…`, busy: true };
    }
    return { text: ViewerStatus.READY, busy: false };
  }

  private static seconds(ms: number): string {
    const seconds = Math.min(ms, 99_000) / 1000;
    return seconds < 10 ? seconds.toFixed(1).replace(/\.0$/, '') : String(Math.round(seconds));
  }
}
