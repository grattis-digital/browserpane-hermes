import { createConnection, type Socket } from 'node:net';
import { IdleSuspendProtocol, type IdleSuspendReply, type WakeReason } from './protocol.ts';

export type IdleSuspendClientOptions = {
  readonly path?: string; readonly timeoutMs?: number;
  readonly connect?: (path: string) => Socket; readonly log?: (line: string) => void;
};
type Exchange = { readonly reply: IdleSuspendReply | undefined; readonly socket: Socket };

/**
 * Asks the idle-suspend controller for the browser. Never fails its caller: without an answer (no controller yet
 * during start-up, a controller that stopped, a timeout) the work goes ahead as it would without the setting, and a
 * browser that still rests then fails that work by its own timeouts.
 */
export class IdleSuspendClient {
  readonly #path: string;
  readonly #timeoutMs: number;
  readonly #connect: (path: string) => Socket;
  readonly #log: (line: string) => void;

  constructor({ path = IdleSuspendProtocol.socket, timeoutMs = 30_000, connect = createConnection,
    log = line => { console.error(line); } }: IdleSuspendClientOptions = {}) {
    this.#path = path; this.#timeoutMs = timeoutMs; this.#connect = connect; this.#log = log;
  }

  /** Runs `work` with the browser awake, and keeps it awake until `work` settles. */
  async during<Result>(reason: WakeReason, work: () => Promise<Result>): Promise<Result> {
    const release = await this.hold(reason);
    try { return await work(); } finally { release(); }
  }

  /** Wakes the browser and keeps it awake until the returned function is called. */
  async hold(reason: WakeReason): Promise<() => void> {
    const { reply, socket } = await this.#exchange({ kind: 'hold', reason });
    if (reply?.kind !== 'awake') { socket.destroy(); return () => {}; }
    return () => { socket.destroy(); };
  }

  /** Wakes the browser and restarts its idle time. */
  /** Wakes a resting browser; resolves with the milliseconds the resume took, 0 when it was awake or nothing answered. */
  async wake(reason: WakeReason): Promise<number> {
    const { reply, socket } = await this.#exchange({ kind: 'wake', reason });
    socket.destroy();
    return reply?.kind === 'awake' ? reply.resumedMs : 0;
  }

  /** `resting` or `awake`, or undefined when the controller does not answer within `timeoutMs` (a health check's budget). */
  async status(timeoutMs = 1000): Promise<IdleSuspendReply['kind'] | undefined> {
    const { reply, socket } = await this.#exchange({ kind: 'status' }, Math.min(timeoutMs, this.#timeoutMs));
    socket.destroy();
    return reply?.kind;
  }

  #exchange(request: Parameters<typeof IdleSuspendProtocol.request>[0], timeoutMs = this.#timeoutMs): Promise<Exchange> {
    const socket = this.#connect(this.#path);
    return new Promise<Exchange>(resolve => {
      let buffer = '';
      let settled = false;
      const finish = (reply: IdleSuspendReply | undefined, problem?: string): void => {
        if (settled) return;
        settled = true;
        clearTimeout(timer);
        socket.off('data', onData);
        if (problem) this.#log(`Idle suspend controller ${problem}; continuing without it.`);
        resolve({ reply, socket });
      };
      const timer = setTimeout(() => finish(undefined, `did not answer within ${timeoutMs} ms`), timeoutMs);
      const onData = (chunk: string): void => {
        buffer += chunk;
        const end = buffer.indexOf('\n');
        if (end >= 0) {
          const reply = IdleSuspendProtocol.parseReply(buffer.slice(0, end));
          finish(reply, reply ? undefined : 'sent an invalid reply');
          return;
        }
        if (buffer.length > IdleSuspendProtocol.maxLine) finish(undefined, 'sent an invalid reply');
      };
      socket.setEncoding('utf8');
      socket.on('data', onData);
      // No controller (not started yet, or the setting is off for this process's peer): nothing to wake.
      socket.on('error', (error: NodeJS.ErrnoException) => finish(undefined, error.code === 'ENOENT' ? undefined : 'is unavailable'));
      socket.once('close', () => finish(undefined));
      socket.write(IdleSuspendProtocol.request(request));
    });
  }
}
