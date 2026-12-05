import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import type { Readable, Writable } from 'node:stream';

export type XDamageRect = { readonly ms: number; readonly x: number; readonly y: number; readonly width: number; readonly height: number };
// The native sidecar process, or a test double with the same pipes and lifecycle events.
type ObserverChild = { readonly stdin: Writable; readonly stdout: Readable;
  once(event: 'error', listener: (error: Error) => void): unknown;
  once(event: 'close', listener: (code: number | null) => void): unknown;
  kill(signal: NodeJS.Signals): unknown };
// Sidecar output is untrusted JSON: these optional fields can be read from any non-nullish value.
type XDamageLine = { readonly ms?: unknown; readonly x?: unknown; readonly y?: unknown; readonly width?: unknown; readonly height?: unknown };
const present = (value: unknown): value is XDamageLine => value !== null && value !== undefined;
const finite = (value: unknown): value is number => Number.isFinite(value);
const integer = (value: unknown): value is number => Number.isInteger(value);

// Native sidecar is diagnostic-only and dies with the owned browser container.
export class XDamageObserver {
  #child: ObserverChild;
  #lines: unknown[] = [];
  #buffer = '';
  #bytes = 0;
  #failure: unknown;
  #ready: Promise<void>;
  #done: Promise<XDamageRect[]>;
  #timer: NodeJS.Timeout;

  constructor(child: ObserverChild) {
    this.#child = child;
    let ready: () => void, fail: (reason: unknown) => void;
    this.#ready = new Promise<void>((resolve, reject) => { ready = resolve; fail = reject; });
    this.#ready.catch(() => {});
    this.#timer = setTimeout(() => this.#stop(new Error('XDamage observer deadline')), 14000);
    child.stdout.setEncoding('utf8');
    child.stdout.on('data', (data: string) => {
      try {
        this.#bytes += data.length;
        assert(this.#bytes <= 256 * 1024, 'XDamage output bound');
        this.#buffer += data;
        let newline;
        while ((newline = this.#buffer.indexOf('\n')) >= 0) {
          const value: unknown = JSON.parse(this.#buffer.slice(0, newline));
          this.#buffer = this.#buffer.slice(newline + 1);
          assert(this.#lines.length < 1026, 'XDamage event bound');
          this.#lines.push(value);
          if (this.#lines.length === 1) {
            assert.deepEqual(value, { ready: true, width: 1280, height: 720 }); ready();
          }
        }
      } catch (error) { fail(error); this.#stop(error); }
    });
    child.stdin.on('error', error => this.#stop(error));
    this.#done = new Promise<XDamageRect[]>((resolve, reject) => {
      child.once('error', error => { clearTimeout(this.#timer); fail(error); reject(error); });
      child.once('close', code => {
        clearTimeout(this.#timer);
        try {
          if (this.#failure) throw this.#failure;
          assert.equal(code, 0, 'XDamage observer failed');
          assert.equal(this.#buffer, '');
          const result = XDamageObserver.validate(this.#lines);
          ready(); resolve(result);
        } catch (error) { fail(error); reject(error); }
      });
    });
    this.#done.catch(() => {});
  }

  static async start(token: string): Promise<XDamageObserver> {
    assert.match(token, /^[a-f0-9-]{36}$/);
    const observer = new XDamageObserver(spawn('/opt/browserpane-chromium/bph-xdamage-observer',
      [token], { stdio: ['pipe', 'pipe', 'inherit'] }));
    await observer.#ready;
    return observer;
  }

  static validate(lines: readonly unknown[]): XDamageRect[] {
    assert(lines.length >= 2 && lines.length <= 1026);
    assert.deepEqual(lines[0], { ready: true, width: 1280, height: 720 });
    assert.deepEqual(lines.at(-1), { done: true, rectangles: lines.length - 2 });
    let previous = 0;
    for (const value of lines.slice(1, -1)) {
      assert(present(value), 'XDamage rectangle shape');
      assert.deepEqual(Object.keys(value).sort(), ['height', 'ms', 'width', 'x', 'y']);
      assert(finite(value.ms) && value.ms >= previous && value.ms <= 12500);
      previous = value.ms;
      assert(integer(value.x) && integer(value.y) && integer(value.width) && integer(value.height));
      assert(value.x >= 0 && value.y >= 0 && value.width > 0 && value.height > 0);
      assert(value.x + value.width <= 1280 && value.y + value.height <= 720);
    }
    // Every rectangle between the ready and done lines passed the checks above.
    return lines.slice(1, -1) as XDamageRect[];
  }

  #stop(error: unknown): void { this.#failure ??= error; this.#child.kill('SIGTERM'); }
  async finish(): Promise<XDamageRect[]> { this.#child.stdin.end(); return this.#done; }
  async close(): Promise<void> { this.#child.stdin.end(); await this.#done; }
}
