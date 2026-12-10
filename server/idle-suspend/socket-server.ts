import { createServer, type Server, type Socket } from 'node:net';
import { rm } from 'node:fs/promises';
import { IdleSuspendProtocol, type IdleSuspendRequest } from './protocol.ts';
import type { IdleSuspend } from './controller.ts';

type Controller = Pick<IdleSuspend, 'hold' | 'wake' | 'status'>;

/**
 * The controller's private Unix socket. Bounded: at most 64 connections, one request line of at most 64 bytes that
 * must arrive within five seconds, and nothing after it. A hold lasts until its client closes the connection.
 */
export class IdleSuspendServer {
  static readonly maxConnections = 64;
  readonly #controller: Controller;
  readonly #path: string;
  readonly #server: Server;

  constructor(controller: Controller, path: string = IdleSuspendProtocol.socket) {
    this.#controller = controller;
    this.#path = path;
    this.#server = createServer(socket => { this.#accept(socket); });
    this.#server.maxConnections = IdleSuspendServer.maxConnections;
  }

  async listen(): Promise<void> {
    await rm(this.#path, { force: true }); // a socket file left by an earlier controller in this container's /tmp
    await new Promise<void>((resolve, reject) => {
      this.#server.once('error', reject).listen(this.#path, () => { this.#server.off('error', reject); resolve(); });
    });
  }

  close(): Promise<void> { return new Promise(resolve => { this.#server.close(() => resolve()); }); }

  #accept(socket: Socket): void {
    let buffer = '';
    socket.setEncoding('utf8');
    socket.setTimeout(5000, () => socket.destroy());
    socket.on('error', () => socket.destroy());
    const onData = (chunk: string): void => {
      buffer += chunk;
      const end = buffer.indexOf('\n');
      if (end < 0) { if (buffer.length > IdleSuspendProtocol.maxLine) socket.destroy(); return; }
      socket.off('data', onData);
      // Anything after the request line is a protocol error.
      socket.on('data', () => socket.destroy());
      const request = end > IdleSuspendProtocol.maxLine || end + 1 !== buffer.length ? undefined : IdleSuspendProtocol.parseRequest(buffer.slice(0, end));
      if (!request) { socket.destroy(); return; }
      socket.setTimeout(0);
      this.#answer(socket, request).catch(() => socket.destroy());
    };
    socket.on('data', onData);
  }

  async #answer(socket: Socket, request: IdleSuspendRequest): Promise<void> {
    if (request.kind === 'status') { socket.end(IdleSuspendProtocol.reply(this.#controller.status())); return; }
    if (request.kind === 'wake') {
      const resumedMs = await this.#controller.wake(request.reason);
      if (!socket.destroyed) socket.end(IdleSuspendProtocol.reply({ kind: 'awake', resumedMs }));
      return;
    }
    const lease = await this.#controller.hold(request.reason);
    if (socket.destroyed) { lease.release(); return; }
    socket.once('close', () => lease.release());
    socket.write(IdleSuspendProtocol.reply({ kind: 'awake', resumedMs: lease.resumedMs }));
  }
}
