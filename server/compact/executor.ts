import { PaneError } from './errors.ts';
import type { PaneExecutor } from './contract-types.ts';

type Work<Result> = (signal?: AbortSignal) => Result | PromiseLike<Result>;
type QueueItem = {
  readonly work: Work<unknown>; readonly signal: AbortSignal | undefined;
  readonly resolve: (value: unknown) => void; readonly reject: (reason: unknown) => void; abort: (() => void) | undefined;
};

// One owner for the shared browser. Aborted queued work never starts. Running
// work retains the lock until its browser operation actually finishes: a timeout
// must not let a late click overlap the next client's command.
export class SerialExecutor implements PaneExecutor {
  readonly #queue: QueueItem[] = [];
  #running = false;
  #closed = false;
  readonly #limit: number;

  constructor(limit = 8) { this.#limit = limit; }

  run<Result>(work: Work<Result>, signal?: AbortSignal): Promise<Result> {
    if (this.#closed) return Promise.reject(new PaneError('CLOSED', 'MCP is stopping.'));
    if (signal?.aborted) return Promise.reject(new PaneError('CANCELLED', 'Request cancelled before execution.'));
    if (this.#queue.length >= this.#limit) return Promise.reject(new PaneError('BUSY', 'Browser queue is full.'));
    return new Promise<Result>((resolve, reject) => {
      // Heterogeneous queue: each item keeps its own work paired with the resolver of that work's result type.
      const item: QueueItem = { work, signal, resolve: resolve as (value: unknown) => void, reject, abort: undefined };
      item.abort = () => {
        const index = this.#queue.indexOf(item);
        if (index < 0) return;
        this.#queue.splice(index, 1);
        reject(new PaneError('CANCELLED', 'Request cancelled before execution.'));
      };
      signal?.addEventListener('abort', item.abort, { once: true });
      this.#queue.push(item);
      void this.#drain();
    });
  }

  async #drain(): Promise<void> {
    if (this.#running) return;
    this.#running = true;
    try {
      while (this.#queue.length) {
        const item = this.#queue.shift()!; // non-empty: loop condition
        item.signal?.removeEventListener('abort', item.abort!); // run() installs abort before queueing an item
        try { item.resolve(await item.work(item.signal)); }
        catch (error) { item.reject(error); }
      }
    } finally { this.#running = false; }
  }

  close(): void {
    this.#closed = true;
    for (const item of this.#queue.splice(0)) {
      item.signal?.removeEventListener('abort', item.abort!);
      item.reject(new PaneError('CLOSED', 'MCP is stopping.'));
    }
  }
}
