import { readFileSync, readdirSync } from 'node:fs';

/** The parts of the Linux process table this class reads, and the two signals it sends; tests pass a synthetic one. */
export type ProcessTable = {
  /** Contents of the browser launcher's PID file, or undefined when it cannot be read. */
  readonly rootPid: () => string | undefined;
  readonly pids: () => readonly number[];
  /** `/proc/<pid>/stat`, or undefined for a process that is gone. */
  readonly stat: (pid: number) => string | undefined;
  /** `/proc/<pid>/cmdline` with its NUL separators, or undefined for a process that is gone. */
  readonly cmdline: (pid: number) => string | undefined;
  readonly signal: (pid: number, signal: 'SIGSTOP' | 'SIGCONT') => void;
};
/** The processes one freeze stopped, browser first. */
export type FrozenTree = { readonly root: number; readonly pids: readonly number[] };
type Entry = { readonly ppid: number; readonly state: string };

/**
 * The running Chromium: the process in runtime/chromium-wrapper.sh's PID file and all of its descendants (zygotes,
 * renderers, GPU and utility processes). Not the X server, audio, capture host, gateway or MCP engine, which share
 * its process group: they must keep answering while the browser rests. The crash handlers that Chromium detaches
 * are not descendants and stay as they are; they do no work of their own.
 */
export class ChromiumTree {
  static readonly #rounds = 8;
  readonly #table: ProcessTable;

  constructor(table: ProcessTable) { this.#table = table; }

  static linux(pidFile = '/tmp/bpane/chromium.pid'): ChromiumTree {
    const read = (path: string): string | undefined => { try { return readFileSync(path, 'utf8'); } catch { return undefined; } };
    return new ChromiumTree({
      rootPid: () => read(pidFile),
      pids: () => readdirSync('/proc').filter(name => /^[1-9][0-9]*$/.test(name)).map(Number),
      stat: pid => read(`/proc/${pid}/stat`), cmdline: pid => read(`/proc/${pid}/cmdline`),
      signal: (pid, signal) => { process.kill(pid, signal); },
    });
  }

  /**
   * Stops the browser process and then every descendant, parents before children, again until a round finds no new
   * process (a child forked while its parent was being stopped). Undefined when no browser runs.
   */
  freeze(): FrozenTree | undefined {
    const root = this.#root();
    if (root === undefined) return undefined;
    const stopped: number[] = [];
    const seen = new Set<number>();
    for (let round = 0; round < ChromiumTree.#rounds; round++) {
      const fresh = this.#descendants(root).filter(pid => !seen.has(pid));
      if (!fresh.length) break;
      for (const pid of fresh) {
        seen.add(pid);
        if (this.#send(pid, 'SIGSTOP')) stopped.push(pid);
      }
    }
    return stopped.length ? { root, pids: stopped } : undefined;
  }

  /** Continues every process the freeze stopped, and any descendant of its browser that is still stopped. */
  thaw(tree: FrozenTree): void {
    for (const pid of tree.pids) this.#send(pid, 'SIGCONT');
    const table = this.#entries();
    for (const pid of this.#walk(tree.root, table)) if (table.get(pid)?.state === 'T') this.#send(pid, 'SIGCONT');
  }

  /** Whether the frozen browser process still exists, is still Chromium and is still stopped. */
  intact(tree: FrozenTree): boolean {
    return this.#chromium(tree.root) && this.#entry(tree.root)?.state === 'T';
  }

  #root(): number | undefined {
    const text = this.#table.rootPid()?.trim() ?? '';
    const pid = /^[1-9][0-9]{0,9}$/.test(text) ? Number(text) : undefined;
    // A stale file can name a recycled PID: only a live Chromium launcher or browser qualifies.
    return pid !== undefined && this.#chromium(pid) && this.#entry(pid)?.state !== 'Z' ? pid : undefined;
  }

  #chromium(pid: number): boolean {
    return /(^|\/)chromium(\0|\s|$)/.test(this.#table.cmdline(pid)?.split('\0', 2).join('\0') ?? '');
  }

  #descendants(root: number): number[] { return this.#walk(root, this.#entries()); }

  #walk(root: number, table: ReadonlyMap<number, Entry>): number[] {
    const children = new Map<number, number[]>();
    for (const [pid, { ppid }] of table) children.set(ppid, [...children.get(ppid) ?? [], pid]);
    const order: number[] = [];
    const queue = table.has(root) ? [root] : [];
    while (queue.length) {
      const pid = queue.shift()!; // non-empty: loop condition
      order.push(pid);
      queue.push(...children.get(pid) ?? []);
    }
    return order;
  }

  #entries(): Map<number, Entry> {
    const table = new Map<number, Entry>();
    for (const pid of this.#table.pids()) {
      const entry = this.#entry(pid);
      if (entry) table.set(pid, entry);
    }
    return table;
  }

  /** `pid (comm) state ppid …`: the command name may hold spaces and parentheses, so parse after the last one. */
  #entry(pid: number): Entry | undefined {
    const stat = this.#table.stat(pid);
    const fields = stat?.slice(stat.lastIndexOf(')') + 2).split(' ');
    const ppid = Number(fields?.[1]);
    return fields?.[0] && Number.isSafeInteger(ppid) ? { state: fields[0], ppid } : undefined;
  }

  #send(pid: number, signal: 'SIGSTOP' | 'SIGCONT'): boolean {
    try { this.#table.signal(pid, signal); return true; } catch { return false; } // exited in the meantime
  }
}
