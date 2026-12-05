import assert from 'node:assert/strict';
import { spawn, type ChildProcessByStdio } from 'node:child_process';
import { once } from 'node:events';
import { fileURLToPath } from 'node:url';
import type { Readable, Writable } from 'node:stream';
import { setTimeout as delay } from 'node:timers/promises';
import type { WorkflowReply } from './workflow-replay-driver.ts';

export type WarmExecution = WorkflowReply & { readonly toolWallMs: number; readonly statusPolls: number };

/** Test-owned Python process using the identical controller/worker as Hermes. */
export class WorkflowWarmDriver {
  #child: ChildProcessByStdio<Writable, Readable, Readable> | undefined;
  #pending: { resolve(value: WorkflowReply): void; reject(error: unknown): void } | undefined;
  #buffer = ''; #failure: unknown; readonly #signal: AbortSignal | undefined;
  constructor(signal?: AbortSignal) { this.#signal = signal; }
  async start(python: string, root: string, endpoint: string, downloads: string): Promise<void> {
    assert(!this.#child);
    const ready = this.#response();
    this.#child = spawn(python, [fileURLToPath(new URL('../hermes/workflow_warm_fixture.py', import.meta.url)), root, endpoint, downloads], {
      env: { PATH: process.env.PATH, LANG: 'C.UTF-8', PYTHONDONTWRITEBYTECODE: '1' }, stdio: ['pipe', 'pipe', 'pipe'],
    });
    this.#child.stdout.on('data', (chunk: Buffer | string) => this.#receive(chunk));
    this.#child.stderr.on('data', () => {}); // Endpoint/SDK errors never copied into reports.
    this.#child.on('error', error => this.#fail(error));
    this.#child.on('close', () => this.#fail(new Error('Owned warm worker exited')));
    assert.equal((await ready).ready, true);
  }
  #fail(error: unknown): void { this.#failure = error; this.#pending?.reject(error); }
  #receive(chunk: Buffer | string): void {
    this.#buffer += chunk;
    // The bang: #receive() only runs as the stdout listener of the child that start() assigned.
    if (this.#buffer.length > 65536) { this.#fail(new Error('Fixture response limit')); this.#child!.kill('SIGKILL'); return; }
    const position = this.#buffer.indexOf('\n');
    if (position < 0) return;
    try {
      assert(this.#pending, 'Unsolicited fixture response');
      const value: WorkflowReply = JSON.parse(this.#buffer.slice(0, position));
      this.#buffer = this.#buffer.slice(position + 1); assert.equal(this.#buffer, '');
      this.#pending.resolve(value);
    } catch (error) { this.#fail(error); }
  }
  #response(): Promise<WorkflowReply> {
    assert(!this.#pending, 'No unbounded command queue');
    this.#signal?.throwIfAborted();
    if (this.#failure) return Promise.reject(this.#failure);
    return new Promise<WorkflowReply>((resolve, reject) => {
      const finish = (error: unknown, value?: WorkflowReply): void => {
        clearTimeout(timer); this.#signal?.removeEventListener('abort', abort); this.#pending = undefined;
        // A null error is only ever passed together with the value, by the resolve handler below.
        if (error) reject(error); else resolve(value!);
      };
      const abort = (): void => finish(new Error('Owned fixture command interrupted'));
      const timer = setTimeout(() => finish(new Error('Owned fixture command timeout')), 60000);
      this.#signal?.addEventListener('abort', abort, { once: true });
      this.#pending = { resolve: value => finish(null, value), reject: error => finish(error) };
    });
  }
  async command(args: Record<string, unknown>): Promise<WorkflowReply> {
    assert(this.#child && this.#child.exitCode === null);
    const response = this.#response();
    this.#child.stdin.write(JSON.stringify(args) + '\n', error => { if (error) this.#fail(error); });
    return response;
  }
  async execute(runId: string, op = 'run'): Promise<WarmExecution> {
    assert(['run', 'reconcile'].includes(op));
    const started = performance.now(), deadline = started + 60000;
    let value = await this.command({ op, run_id: runId }), polls = 0;
    while (value.active) {
      assert(performance.now() < deadline, 'Owned warm run exceeded deadline');
      await delay(value.pollAfterMs, undefined, { signal: this.#signal });
      value = await this.command({ op: 'status', run_id: runId }); polls++;
    }
    return { ...value, toolWallMs: performance.now() - started, statusPolls: polls };
  }
  async close(): Promise<void> {
    if (!this.#child || this.#child.exitCode !== null || this.#child.signalCode !== null) return;
    const exited = once(this.#child, 'close');
    // The guard two lines above established #child; only the timer closure loses that narrowing.
    const timer = setTimeout(() => this.#child!.kill('SIGKILL'), 30000);
    try {
      this.#child.stdin.end(); // EOF requests cooperative service cleanup in its owning process.
      await exited;
    } finally { clearTimeout(timer); }
  }
}
