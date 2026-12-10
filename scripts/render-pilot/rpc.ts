import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import type { Readable, Writable } from 'node:stream';

export type RpcOp = 'sample' | 'install' | 'inspect' | 'gpu' | 'pixels' | 'timings' | 'native-damage-trace' | 'rest'
  | 'stock-trace-start' | 'stock-trace-stop' | 'finish';
export type OwnerExit = { readonly code: number | null; readonly signal: NodeJS.Signals | null };
type Waiter = { readonly resolve: (value: unknown) => void; readonly reject: (reason: unknown) => void; readonly timer: NodeJS.Timeout };
// The ssh child process, or a test double with the same pipes and lifecycle events.
type PilotChild = { readonly stdin: Writable; readonly stdout: Readable; readonly stderr: Readable;
  once(event: 'close', listener: (code: number | null, signal: NodeJS.Signals | null) => void): unknown;
  on(event: 'error', listener: (error: Error) => void): unknown };
// Owner output is untrusted JSON: these optional fields can be read from any non-nullish value.
type RpcMessage = { readonly id?: unknown; readonly error?: unknown; readonly result?: unknown };
const present = (value: unknown): value is RpcMessage => value !== null && value !== undefined;

// One in-flight operation; finite remote owner cleans on stdin EOF or watchdog.
export class RenderRpc {
  #child: PilotChild;
  #sequence = 0;
  #pending = new Map<unknown, Waiter>(); // Looked up by the untrusted wire ID.
  #buffer = '';
  #stderr = '';
  #exit: Promise<OwnerExit>;
  #ready: Promise<unknown>;
  #exited = false;
  #failure: Error | null = null;

  constructor(child: PilotChild) {
    this.#child = child;
    this.#ready = this.#wait(0, 330000);
    this.#exit = new Promise<OwnerExit>(resolve => child.once('close', (code, signal) => {
      this.#exited = true;
      for (const value of this.#pending.values()) {
        clearTimeout(value.timer); value.reject(new Error(`Pilot exited ${code}/${signal}: ${this.#stderr}`));
      }
      this.#pending.clear(); resolve({ code, signal });
    }));
    child.stdout.setEncoding('utf8');
    child.stdout.on('data', (chunk: string) => this.#receive(chunk));
    child.stderr.on('data', (chunk: Buffer | string) => { this.#stderr = (this.#stderr + chunk).slice(-4000); });
    child.on('error', error => {
      this.#exited = true;
      for (const value of this.#pending.values()) { clearTimeout(value.timer); value.reject(error); }
      this.#pending.clear();
    });
    child.stdin.on('error', () => {}); // Exit/deadline rejects the in-flight operation.
  }

  static launch({ ssh, remoteConfig }: { readonly ssh?: unknown; readonly remoteConfig?: unknown }): RenderRpc {
    assert(typeof ssh === 'string' && typeof remoteConfig === 'string', 'Pilot destination must be text');
    assert.match(ssh, /^[a-zA-Z0-9_][a-zA-Z0-9_.-]*@[a-zA-Z0-9][a-zA-Z0-9.-]*$/);
    assert.match(remoteConfig, /^\/tmp\/bph-render-pilot\.[a-zA-Z0-9]+\/[a-z0-9-]+\.json$/);
    const directory = remoteConfig.slice(0, remoteConfig.lastIndexOf('/'));
    return new RenderRpc(spawn('ssh', ['-o', 'BatchMode=yes', '-o', 'ConnectTimeout=8',
      '-o', 'ServerAliveInterval=10', '-o', 'ServerAliveCountMax=3', ssh,
      `sudo -n python3 -u ${directory}/code/run.py ${remoteConfig}`], { stdio: ['pipe', 'pipe', 'pipe'] }));
  }

  #wait(id: number, milliseconds: number): Promise<unknown> {
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => {
        this.#pending.delete(id); this.#child.stdin.end(); reject(new Error('Pilot RPC deadline'));
      }, milliseconds);
      this.#pending.set(id, { resolve, reject, timer });
    });
  }

  #receive(chunk: string): void {
    try {
      this.#buffer += chunk;
      // The largest reply is one 1920x1080 RGBA frame as base64: 11,059,200 characters.
      assert(this.#buffer.length <= 12 * 1024 * 1024, 'Pilot RPC response bound');
      let newline;
      while ((newline = this.#buffer.indexOf('\n')) !== -1) {
        const message: unknown = JSON.parse(this.#buffer.slice(0, newline));
        this.#buffer = this.#buffer.slice(newline + 1);
        assert(present(message), 'Pilot RPC message shape');
        if (Object.hasOwn(message, 'error')) {
          // The owner's watchdog may fail BETWEEN requests and report the
          // previous ID. Preserve that terminal cause instead of dropping it.
          this.#failure = new Error(String(message.error || 'Pilot operation rejected without a message'));
          for (const value of this.#pending.values()) { clearTimeout(value.timer); value.reject(this.#failure); }
          this.#pending.clear(); this.#child.stdin.end();
          continue;
        }
        const waiter = this.#pending.get(message.id);
        if (!waiter) continue; // Final cleanup notification after an error.
        this.#pending.delete(message.id); clearTimeout(waiter.timer);
        waiter.resolve(message.result);
      }
    } catch (error) {
      this.#child.stdin.end();
      for (const waiter of this.#pending.values()) { clearTimeout(waiter.timer); waiter.reject(error); }
      this.#pending.clear();
    }
  }

  ready(): Promise<unknown> { return this.#ready; }

  async call(op: RpcOp): Promise<unknown> {
    if (this.#failure) throw this.#failure;
    assert(!this.#exited && !this.#child.stdin.destroyed, 'Pilot is no longer running');
    assert(['sample', 'install', 'inspect', 'gpu', 'pixels', 'timings', 'native-damage-trace', 'rest', 'stock-trace-start', 'stock-trace-stop', 'finish'].includes(op));
    assert.equal(this.#pending.size, 0, 'Concurrent pilot operations are forbidden');
    const id = ++this.#sequence, response = this.#wait(id, op === 'finish' ? 150000 : 30000);
    this.#child.stdin.write(JSON.stringify({ id, op }) + '\n');
    return response;
  }

  async close(): Promise<OwnerExit> {
    this.#child.stdin.end();
    // Remote cleanup is bounded independently. Do not kill it mid-cleanup.
    return this.#exit;
  }
}
