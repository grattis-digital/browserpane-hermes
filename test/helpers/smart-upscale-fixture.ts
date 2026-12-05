import { build } from 'esbuild';
import { JSDOM, type DOMWindow } from 'jsdom';
import assert from 'node:assert/strict';
import type { TestContext } from 'node:test';

// The surface of client/enhancement/enhancement-controller.ts driven here. The
// client is bundled by esbuild and is not part of this type-check project.
type Rect = Readonly<{ x: number; y: number; w: number; h: number }>;
type UpscaleMode = 'balanced' | 'quality';
type Fail = (message: string) => void;
type FakeBitmap = { closed: number; close(): void };
type FakeRenderer = { destroyCalls: number; destroy(): void; render(canvas: HTMLCanvasElement, rect: Rect): Promise<FakeBitmap> };
type Controller = {
  start(): void; attach(source: HTMLCanvasElement | null): void; refresh(): void; destroy(): void;
  diagnostics(): Readonly<{ mode: UpscaleMode | 'original'; status: string; stats: Readonly<{ stale: number; pending: number }> | undefined }>;
};
type ControllerModule = { EnhancementController: new (select: HTMLSelectElement, status: HTMLElement,
  create: (fail: Fail, signal: AbortSignal, mode: UpscaleMode) => Promise<FakeRenderer>) => Controller };
const isControllerModule = (value: unknown): value is ControllerModule => typeof value === 'object' && value !== null
  && 'EnhancementController' in value && typeof value.EnhancementController === 'function';

type FakeContext = { clears: unknown[][]; draws: unknown[][]; imageSmoothingEnabled: boolean;
  clearRect(...args: unknown[]): void; drawImage(...args: unknown[]): void };
type Frame = (now: number) => void;
type Timer = { callback: () => void; due: number };
// jsdom lets a test move the window between monitor densities; lib.dom declares the property read-only.
type FixtureWindow = DOMWindow & { devicePixelRatio: number };
export type UpscaleFixtureOptions = Readonly<{
  renderer?: string; dpr?: number; gpu?: boolean; secure?: boolean;
  storage?: Pick<Storage, 'getItem'> & Partial<Pick<Storage, 'setItem'>>;
  render?: (bitmap: () => FakeBitmap) => Promise<FakeBitmap>;
  create?: (renderer: FakeRenderer, signal: AbortSignal) => FakeRenderer | Promise<FakeRenderer>;
}>;
export type UpscaleFixture = {
  controller: Controller; source: HTMLCanvasElement; window: FixtureWindow;
  creations: { renderer: FakeRenderer; signal: AbortSignal; mode: UpscaleMode }[];
  renders: { canvas: HTMLCanvasElement; rect: Rect }[]; bitmaps: FakeBitmap[]; losses: Fail[];
  timers: Map<number, Timer>; frames: Map<number, Frame>; contexts: Map<HTMLCanvasElement, FakeContext>; status: HTMLElement;
  overlay(): HTMLCanvasElement | null; select(value: string): void; damage(kind?: string, rect?: Rect): void;
  hide(value: boolean): void; resize(width: number, height: number): void; step(ms?: number): Promise<void>;
};

const bundle = await build({ entryPoints: ['client/enhancement/enhancement-controller.ts'], bundle: true,
  write: false, format: 'esm', platform: 'browser' });
const [output] = bundle.outputFiles;
assert(output, 'esbuild must emit the controller bundle');
const loaded: unknown = await import(`data:text/javascript;base64,${Buffer.from(output.text).toString('base64')}`);
assert(isControllerModule(loaded), 'The controller bundle must export EnhancementController');
const { EnhancementController } = loaded;

/** Narrows a lookup the test depends on; a missing value fails the test, as the untyped access did. */
export function present<T>(value: T | null | undefined): T {
  assert(value !== null && value !== undefined, 'Expected a recorded value');
  return value;
}

export function upscaleFixture(t: TestContext, options: UpscaleFixtureOptions = {}): UpscaleFixture {
  const dom = new JSDOM(`<select id="enhancement"><option value="original">Original</option><option value="smart">Balanced</option>
    <option value="smart-quality">Quality</option></select>
    <span id="status"></span><div><canvas width="256" height="128"></canvas></div>`,
  { url: 'https://viewer.test/', pretendToBeVisual: true });
  const window: FixtureWindow = dom.window;
  const source = window.document.querySelector('canvas');
  assert(source, 'The fixture document must contain the source canvas');
  source.dataset.bpaneRenderer = options.renderer ?? 'webgl2';
  // Test double: the controller reads only the displayed width and height.
  source.getBoundingClientRect = () => ({ width: source.width, height: source.height }) as DOMRect;
  window.devicePixelRatio = options.dpr ?? 2;
  let now = 0, identifier = 0, hidden = false;
  Object.defineProperty(window.document, 'hidden', { get: () => hidden });
  const frames = new Map<number, Frame>(), timers = new Map<number, Timer>(), contexts = new Map<HTMLCanvasElement, FakeContext>(),
    creations: UpscaleFixture['creations'] = [], renders: UpscaleFixture['renders'] = [], bitmaps: FakeBitmap[] = [], losses: Fail[] = [];
  // Test double: jsdom has no canvas backend, so the overlay context only records its calls.
  const canvasPrototype: { getContext: unknown } = window.HTMLCanvasElement.prototype;
  canvasPrototype.getContext = function (this: HTMLCanvasElement) {
    if (!contexts.has(this)) contexts.set(this, { clears: [], draws: [], imageSmoothingEnabled: true,
      clearRect(...args) { this.clears.push(args); }, drawImage(...args) { this.draws.push(args); } });
    return contexts.get(this);
  };
  const observers: Observer[] = [];
  class Observer {
    callback: () => void;
    constructor(callback: () => void) { this.callback = callback; observers.push(this); }
    observe() {} disconnect() {}
  }
  const globals = { window, document: window.document, CustomEvent: window.CustomEvent,
    navigator: { gpu: options.gpu === false ? undefined : {} }, isSecureContext: options.secure ?? true,
    localStorage: options.storage ?? window.localStorage, performance: { now: () => now },
    ResizeObserver: Observer, MutationObserver: Observer,
    requestAnimationFrame(callback: Frame) { const id = ++identifier; frames.set(id, callback); return id; },
    cancelAnimationFrame(id: number) { frames.delete(id); },
    setTimeout(callback: () => void, delay = 0) { const id = ++identifier; timers.set(id, { callback, due: now + delay }); return id; },
    clearTimeout(id: number) { timers.delete(id); },
  };
  const scope: Record<string, unknown> = globalThis;
  const originals = new Map(Object.keys(globals).map(key => [key, Object.getOwnPropertyDescriptor(globalThis, key)]));
  for (const [key, value] of Object.entries(globals)) Object.defineProperty(globalThis, key, { configurable: true, writable: true, value });
  const bitmap = () => { const image = { closed: 0, close() { this.closed++; } }; bitmaps.push(image); return image; };
  const create = async (fail: Fail, signal: AbortSignal, mode: UpscaleMode) => {
    const renderer: FakeRenderer = { destroyCalls: 0, destroy() { this.destroyCalls++; },
      render(canvas, rect) { renders.push({ canvas, rect }); return options.render ? options.render(bitmap) : Promise.resolve(bitmap()); } };
    creations.push({ renderer, signal, mode }); losses.push(fail);
    return options.create ? options.create(renderer, signal) : renderer;
  };
  const select = window.document.querySelector('select');
  const status = window.document.querySelector<HTMLElement>('#status');
  assert(select && status, 'The fixture document must contain the enhancement controls');
  const controller = new EnhancementController(select, status, create);
  controller.start(); controller.attach(source);
  t.after(() => {
    controller.destroy();
    for (const [key, descriptor] of originals) {
      if (descriptor) Object.defineProperty(globalThis, key, descriptor); else delete scope[key];
    }
    dom.window.close();
  });
  return { controller, source, window, creations, renders, bitmaps, losses, timers, frames, contexts, status,
    overlay: () => window.document.querySelector<HTMLCanvasElement>('.smart-upscale-overlay'),
    select(value) { select.value = value; select.dispatchEvent(new window.Event('change')); },
    damage(kind = 'tile', rect = { x: 0, y: 0, w: 256, h: 128 }) {
      source.dispatchEvent(new window.CustomEvent('bpane:presentation-damage', { detail: { ...rect, kind } }));
    },
    hide(value) { hidden = value; window.document.dispatchEvent(new window.Event('visibilitychange')); },
    resize(width, height) { source.width = width; source.height = height; for (const observer of observers) observer.callback(); },
    async step(ms = 0) {
      now += ms;
      for (let rounds = 0; rounds < 30; rounds++) {
        for (const [id, timer] of [...timers]) if (timer.due <= now && timers.delete(id)) timer.callback();
        const callbacks = [...frames.values()]; frames.clear();
        for (const callback of callbacks) callback(now);
        await Promise.resolve();
      }
      assert(![...timers.values()].some(timer => timer.due <= now), 'Runaway scheduling');
    },
  };
}
