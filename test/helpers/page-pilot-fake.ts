import assert from 'node:assert/strict';
import type { Page } from 'playwright-core';
import { RenderOracle } from '../../scripts/render-pilot/oracle.ts';
import { PixelWaiter, type PixelRequest, type PixelResult } from '../../scripts/render-pilot/pixel-waiter.ts';
import { BatchCadence } from '../../scripts/render-pilot/batch-cadence.ts';
import { ViewerInputProbe } from '../../scripts/viewer-input-probe.ts';
import { FakeRemotePage } from './page-fake.ts';

// The pilot around the remote page, as PageWorkloads.run() sees it: the owner's three operations and the viewer page's
// input, waits and observers. The remote page is the real fixture on a fake DOM; the capture and transport path between
// the two is assumed perfect, so the viewer shows exactly what the remote display shows.
export class FakePilot {
  readonly remote: FakeRemotePage;
  readonly keys: string[] = []; readonly armed: PixelRequest[] = [];
  readonly tabState = { count: 1, targetId: 'tab' }; readonly frame = { name: 'test', width: 16, height: 16 };
  lost = new Set<number>(); // Page loads whose marker the viewer never reads.
  changedAfter: number | null = null; // The static frame differs once this many page loads have ended.
  wheels = true; // Whether wheel input reaches the remote page.
  #batches = 10; #bytes = 1000; #monotonic = 100; #session = 0; #pressedAt = 0;
  constructor(remote: FakeRemotePage = new FakeRemotePage().install()) { this.remote = remote; }
  get owner() { return { token: this.remote.state.token, tabState: this.tabState, frame: this.frame, now: () => this.remote.time }; }

  // One flat colour per distinguishable frame: the static page, a changed static page, or a workload on top of it.
  #pixels(): string {
    const ended = this.remote.state.page?.loads.filter(run => run.phase === 'done').length ?? 0;
    const value = this.remote.stage ? 7 : this.changedAfter !== null && ended >= this.changedAfter ? 2 : 1;
    return Buffer.alloc(this.frame.width * this.frame.height * 4, value).toString('base64');
  }
  async #advance(ms: number): Promise<void> {
    await this.remote.settle();
    for (let left = ms; left > 0; left -= 16) this.remote.frame(Math.min(16, left)); // Whole milliseconds, so times add up exactly.
  }
  // The viewer reads the marker 40 ms of remote frames after the key, plus 35 ms of pipeline.
  async #marker(): Promise<PixelResult> {
    const index = (this.remote.state.page?.loads.length ?? 0) - 1;
    await this.#advance(40);
    if (this.lost.has(index)) return { matched: false, reason: 'pixel-timeout', latencyMs: null, inputObserved: true, pixelReads: 9, batchDelta: 0 };
    this.#batches += 3; this.#bytes += 50000;
    return { matched: true, reason: null, latencyMs: this.remote.time - this.#pressedAt + 35, inputObserved: true, pixelReads: 3, batchDelta: 3 };
  }

  readonly rpc = { call: async (op: 'sample' | 'inspect' | 'pixels'): Promise<unknown> => {
    if (op === 'pixels') return this.#pixels();
    if (op === 'sample') {
      this.#monotonic += .5;
      return { monotonic: this.#monotonic, wallTimeMs: this.#monotonic * 1000, host: {}, network: { udp: { ipBytes: this.#bytes, packets: this.#batches } },
        containers: { browser: { cpuUsec: this.#monotonic * 400000, throttledUsec: 0, memoryBytes: 400 * 1048576 } } };
    }
    await this.remote.settle();
    // By value, as cdp.ts returns it: a record that does not exist yet is simply absent.
    return JSON.parse(JSON.stringify({ sequence: 20, trusted: 20, focused: this.remote.focused, scrollY: this.remote.scrollY, top: 87, left: 0, dpr: 1,
      innerWidth: 1280, innerHeight: this.remote.innerHeight, scrollbarWidth: 15, marker: { x: 44, y: 195 },
      heavy: { active: this.remote.state.heavy.active, rejectedInputs: 0, runs: [] }, page: this.remote.state.page, tabState: this.tabState }));
  } };

  // Only the calls PageWorkloads makes; anything else fails the test.
  readonly page = { keyboard: { press: async (key: string): Promise<void> => { this.keys.push(key); this.#pressedAt = this.remote.time; await this.remote.key(key); } },
    mouse: { wheel: async (_x: number, deltaY: number): Promise<void> => { if (this.wheels) { this.remote.wheel(deltaY); this.#batches++; this.#bytes += 20000; } } },
    waitForTimeout: (ms: number): Promise<void> => this.#advance(ms),
    evaluate: async (run: unknown, argument?: unknown): Promise<unknown> => {
      if (run === RenderOracle.pixels) return this.#pixels();
      if (run === RenderOracle.snapshot) {
        return { epoch: 1, elapsedMs: this.#session += 100, transfer: { rxBytes: this.#bytes + 500, txBytes: 0 },
          cache: { fills: 0, qoiDecodes: 0, zstdDecodes: 0, hits: 0, cacheMisses: 0, evictions: 0, scrollCopies: 0 },
          tiles: { commandBytes: this.#bytes, imageCommands: this.#batches * 4, commands: { batchEnd: this.#batches, cacheHit: 0, gridConfig: 0, videoRegion: 0 },
            scrollHealth: { hostScrollPotentialTilesTotal: 0, hostScrollSavedTilesTotal: 0, hostScrollFallbacksTotal: 0,
              hostScrollExposedStripTilesTotal: 0, hostScrollInteriorResidualTilesTotal: 0 } },
          video: { decodedFrames: 0, droppedFrames: 0, datagramBytes: 0 } };
      }
      if (run === PixelWaiter.arm) { this.armed.push(argument as PixelRequest); return { armed: true }; }
      if (run === PixelWaiter.result) return this.#marker();
      if (run === BatchCadence.arm) return { armed: true };
      if (run === BatchCadence.collect) return { arrivals: [[100, 1], [200, 2]], arrivalsDropped: 0, frames: 300, hiddenFrames: 0, elapsedMs: 6000, end: 'collected' };
      if (run === ViewerInputProbe.flushHostInput) return { elapsedMs: 1, seq: 1 };
      return assert.fail('Unexpected viewer evaluation');
    } } as unknown as Page; // The handful of Page members above is all PageWorkloads touches.
}
