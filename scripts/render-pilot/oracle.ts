import assert from 'node:assert/strict';
import { createHash } from 'node:crypto';
import type { Page } from 'playwright-core';
import type { ViewerPipelineSnapshot } from '../viewer-pipeline-metrics.ts';
import { FrameSize } from './frame-size.ts';

export type PixelPoint = { x: number; y: number; rgb: number[] };
export type OracleMatch = { matched: boolean; sha256: string };
type FixtureGeometry = { readonly dpr: number; readonly left: number; readonly top: number;
  readonly marker: { readonly x: number; readonly y: number } };
// The remote fixture state as host code reads it: RenderFixture.inspect() plus the tab evidence added by cdp.ts.
export type FixtureState = FixtureGeometry & { readonly focused: boolean; readonly sequence: number; readonly trusted: number;
  readonly scrollY: number; readonly innerWidth: number; readonly innerHeight: number; readonly scrollbarWidth: number;
  readonly tabState: unknown; readonly stock?: StockCounters | null; readonly heavy?: unknown; readonly page?: unknown; readonly video?: unknown };
export type StockCounters = { readonly wheels: number; readonly scrolls: number; readonly animations: number; readonly animationActive: boolean };
type NetworkCounters = { readonly ipBytes: number; readonly packets: number };
type ProcessTable = Readonly<Record<string, { readonly role: string; readonly cpuUsec: number }>>;
type ContainerCounters = { readonly cpuUsec: number; readonly throttledUsec: number; readonly processes?: ProcessTable };
type Checkpoint<Container> = { readonly monotonic: number; readonly wallTimeMs?: number; readonly host?: unknown;
  readonly network: Readonly<Record<string, NetworkCounters>>; readonly containers: Readonly<Record<string, Container>> };
export type ResourceSample = Checkpoint<ContainerCounters & { readonly memoryBytes: number }>;
export type ProcessDelta = { meanCpuCoresByRole: Record<string, number>; exited: number; started: number; scope: string };
export type ResourceDelta = { seconds: number; wallStartMs: number | undefined; wallEndMs: number | undefined;
  monotonicStartMs: number; monotonicEndMs: number; network: Record<string, NetworkCounters>;
  containers: Record<string, { meanCpuCores: number; throttledUsec: number; memoryMiBAfter: number; processes: ProcessDelta | undefined }>;
  hostBefore: unknown; hostAfter: unknown };
type PixelRpc = { call(op: 'pixels'): Promise<unknown> };
type ViewerSession = { readonly connected?: boolean; getRenderDiagnostics(): { readonly backend: string };
  getTileCacheStats(): ViewerPipelineSnapshot['cache']; getSessionStats(): Omit<ViewerPipelineSnapshot, 'epoch' | 'cache'> };
// Page-side view of `window` inside the serialized functions; erased at runtime.
declare const window: Window & { browserpaneSession?: ViewerSession; __renderPilotSession?: ViewerSession };
// Owner replies are untrusted JSON: any field of a non-nullish value can be read as unknown.
type Fields = Readonly<Record<string, unknown>>;
const readable = (value: unknown): value is Fields => value !== null && value !== undefined;
const numeric = (source: Fields, ...keys: readonly string[]): boolean => keys.every(key => typeof source[key] === 'number');
const table = (value: unknown, row: (entry: Fields) => boolean): boolean =>
  readable(value) && Object.values(value).every(entry => readable(entry) && row(entry));
const base64 = (value: unknown): string => { assert(typeof value === 'string', 'Pilot pixels must be base64 text'); return value; };
// A table entry that both checkpoints must contain.
const peer = <Row>(rows: Readonly<Record<string, Row>>, key: string): Row => {
  const row = rows[key];
  assert(row !== undefined, 'Counter missing from later checkpoint: ' + key);
  return row;
};

export class RenderOracle {
  static points(fixture: FixtureGeometry, sequence: number, scrollY: number): PixelPoint[] {
    assert.equal(fixture.dpr, 1);
    assert(Number.isInteger(sequence) && sequence > 0 && sequence <= 240);
    const points = [{ ...fixture.marker, rgb: [8 + sequence * 37 % 240, 71, 159] }];
    for (const y of [176, 224]) {
      const row = Math.floor((y + scrollY) / 64);
      points.push({ x: fixture.left + 20, y: fixture.top + y,
        rgb: [32 + row % 16 * 11, 64 + row % 8 * 19, 96 + row % 4 * 37] });
    }
    return points;
  }

  // Narrow an 'inspect' reply; the same object is returned so reports keep every field.
  static fixture(value: unknown): FixtureState {
    assert(readable(value) && readable(value.marker) && numeric(value.marker, 'x', 'y') && typeof value.focused === 'boolean'
      && numeric(value, 'dpr', 'left', 'top', 'sequence', 'trusted', 'scrollY', 'innerWidth', 'innerHeight', 'scrollbarWidth')
      && (value.stock === undefined || value.stock === null || (readable(value.stock) && numeric(value.stock, 'wheels', 'scrolls', 'animations')
        && typeof value.stock.animationActive === 'boolean')), 'Malformed fixture state');
    return value as FixtureState; // Every field FixtureState names was checked above.
  }

  // Narrow a 'sample' reply; the same object is returned so reports keep every field.
  static sample(value: unknown): ResourceSample {
    assert(readable(value) && numeric(value, 'monotonic', 'wallTimeMs') && table(value.network, row => numeric(row, 'ipBytes', 'packets'))
      && table(value.containers, row => numeric(row, 'cpuUsec', 'throttledUsec', 'memoryBytes') && (row.processes === undefined
        || table(row.processes, entry => typeof entry.role === 'string' && numeric(entry, 'cpuUsec')))), 'Malformed resource sample');
    return value as ResourceSample; // Every field ResourceSample names was checked above.
  }

  static pixels = ({ width, height }: { readonly width: number; readonly height: number }): string => {
    const session = window.browserpaneSession, canvas = document.querySelector<HTMLCanvasElement>('#screen canvas');
    if (!session || canvas?.width !== width || canvas.height !== height) throw new Error('Oracle geometry');
    let pixels: Uint8Array | Uint8ClampedArray;
    // The viewer reports which backend draws this canvas, so the matching context already exists.
    if (session.getRenderDiagnostics().backend === 'webgl2') {
      const gl = canvas.getContext('webgl2')!, raw = new Uint8Array(width * height * 4), row = width * 4;
      gl.readPixels(0, 0, width, height, gl.RGBA, gl.UNSIGNED_BYTE, raw);
      pixels = new Uint8Array(raw.length);
      for (let y = 0; y < height; y++) pixels.set(raw.subarray((height-1-y)*row, (height-y)*row), y*row);
    } else pixels = canvas.getContext('2d')!.getImageData(0, 0, width, height).data;
    let binary = '';
    for (let i = 0; i < pixels.length; i += 32768) binary += String.fromCharCode(...pixels.subarray(i, i+32768));
    return btoa(binary);
  };

  static async checkpoint(page: Page, rpc: PixelRpc, frame = FrameSize.DEFAULT): Promise<OracleMatch> {
    // Expensive full-surface oracle is OUTSIDE latency/resource/wire intervals.
    // It observes; it never calls flush() or repairs the rendering under test.
    for (let attempt = 0; attempt < 4; attempt++) {
      await page.waitForTimeout(350);
      const before = Buffer.from(base64(await rpc.call('pixels')), 'base64');
      const actual = Buffer.from(await page.evaluate(RenderOracle.pixels, { width: frame.width, height: frame.height }), 'base64');
      const after = Buffer.from(base64(await rpc.call('pixels')), 'base64');
      assert.equal(actual.length, frame.width * frame.height * 4);
      if (!before.equals(after)) continue;
      if (actual.equals(after)) return { matched: true, sha256: createHash('sha256').update(actual).digest('hex') };
    }
    throw new Error('Quiescent viewer pixels did not match X11');
  }

  static snapshot = () => {
    const session = window.browserpaneSession;
    if (!session?.connected) throw new Error('Viewer disconnected');
    if (!window.__renderPilotSession) window.__renderPilotSession = session;
    if (window.__renderPilotSession !== session) throw new Error('Unexpected viewer reconnect');
    return { epoch: 1, cache: session.getTileCacheStats(), ...session.getSessionStats() };
  };

  static delta(before: Checkpoint<ContainerCounters>, after: ResourceSample): ResourceDelta {
    const seconds = after.monotonic - before.monotonic;
    assert(seconds > 0);
    const difference = (a: number, b: number): number => { assert(b >= a, 'Counter rollback'); return b - a; };
    const network = Object.fromEntries(Object.entries(before.network).map(([key, value]) => [key, {
      ipBytes: difference(value.ipBytes, peer(after.network, key).ipBytes),
      packets: difference(value.packets, peer(after.network, key).packets),
    }]));
    const containers = Object.fromEntries(Object.entries(before.containers).map(([key, value]) => [key, {
      meanCpuCores: difference(value.cpuUsec, peer(after.containers, key).cpuUsec) / 1e6 / seconds,
      throttledUsec: difference(value.throttledUsec, peer(after.containers, key).throttledUsec),
      memoryMiBAfter: peer(after.containers, key).memoryBytes / 1048576,
      processes: RenderOracle.processDelta(value.processes, peer(after.containers, key).processes, seconds),
    }]));
    return { seconds, wallStartMs: before.wallTimeMs, wallEndMs: after.wallTimeMs,
      monotonicStartMs: before.monotonic * 1000, monotonicEndMs: after.monotonic * 1000,
      network, containers, hostBefore: before.host, hostAfter: after.host };
  }

  static processDelta(before: ProcessTable | undefined, after: ProcessTable | undefined, seconds: number): ProcessDelta | undefined {
    if (!before || !after) return undefined;
    const byRole: Record<string, number> = {};
    for (const [id, value] of Object.entries(before)) {
      if (!after[id]) continue;
      assert(after[id].role === value.role && after[id].cpuUsec >= value.cpuUsec, 'Process counter/role changed');
      byRole[value.role] = (byRole[value.role] ?? 0) + (after[id].cpuUsec - value.cpuUsec) / 1e6 / seconds;
    }
    return { meanCpuCoresByRole: byRole,
      exited: Object.keys(before).filter(id => !after[id]).length,
      started: Object.keys(after).filter(id => !before[id]).length,
      scope: 'Surviving disposable processes only, kernel tick precision; cgroup total includes churn' };
  }
}
