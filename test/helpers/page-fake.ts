import assert from 'node:assert/strict';
import { runInNewContext } from 'node:vm';
import { randomUUID } from 'node:crypto';
import { PageContent } from '../../scripts/render-pilot/page-content.ts';
import { PageFixture, type PageState } from '../../scripts/render-pilot/page-fixture.ts';

type Listener = (event?: object) => void;
type Scope = 'document' | 'window';
type Observer = { deliver(list: { getEntries(): object[] }): void };
// Just enough of an element for the page workloads: a tree, a style bag, attributes and the few canvas/image calls they make.
export class FakeElement {
  id = ''; textContent = ''; src = ''; width = 0; height = 0;
  children: FakeElement[] = []; parent: FakeElement | null = null; attributes = new Map<string, string>();
  style: Record<string, string> = { cssText: '', overflowAnchor: '', visibility: '' };
  readonly tag: string; readonly page: FakeRemotePage;
  constructor(page: FakeRemotePage, tag: string) { this.page = page; this.tag = tag; }
  get offsetHeight(): number { return this.page.blockHeight; }
  get clientWidth(): number { return this.page.clientWidth; }
  append(...nodes: FakeElement[]): void { for (const node of nodes) { node.parent = this; this.children.push(node); } }
  prepend(node: FakeElement): void { node.parent = this; this.children.unshift(node); }
  remove(): void { if (this.parent) this.parent.children = this.parent.children.filter(child => child !== this); this.parent = null; }
  setAttribute(name: string, value: string): void { this.attributes.set(name, value); }
  getElementsByTagName(): FakeElement[] { return this.children.flatMap(child => [child, ...child.getElementsByTagName()]); }
  // The descendants the browser would report presentation times for under this `elementtiming` name.
  tagged(name: string): FakeElement[] { return this.getElementsByTagName().filter(child => child.attributes.get('elementtiming') === name); }
  getContext(): object | null { return this.page.context2d; }
  // The "JPEG" is a sample of the pixels last put on the canvas, so its bytes follow the generated content.
  toBlob(done: (blob: object | null) => void): void {
    const pixels = this.page.pixels, bytes = Uint8Array.from({ length: 512 }, (_, index) => pixels[index * 2399] ?? 0);
    this.page.encoded.push(Buffer.from(bytes).toString('base64'));
    done(this.page.encodes ? { arrayBuffer: () => Promise.resolve(bytes.buffer) } : null);
  }
  decode(): Promise<void> { return this.page.decode(); }
}

// The remote page as PageContent.install and PageFixture.install see it, with a clock, animation frames and timers the test
// advances itself. `heavy` stands for the heavy fixture's record, which the page fixture only reads.
export class FakeRemotePage {
  time = 1000; scrollY = 160; visibility = 'visible'; focused = true; id = 0; clientWidth = 1265; innerHeight = 633; blockHeight = 17844;
  pixels: Uint8ClampedArray = new Uint8ClampedArray(0); encodes = true; encoded: string[] = []; urls = new Map<string, object>(); observers = new Set<Observer>();
  context2d: object | null = { createImageData: (width: number, height: number) => ({ data: new Uint8ClampedArray(width * height * 4) }),
    putImageData: (frame: { data: Uint8ClampedArray }) => { this.pixels = frame.data; } };
  decode = (): Promise<void> => Promise.resolve();
  frames = new Map<number, (now: number) => void>(); timers = new Map<number, { run: () => void; ms: number }>();
  listeners = { document: new Map<string, Set<Listener>>(), window: new Map<string, Set<Listener>>() };
  body = new FakeElement(this, 'body'); root = new FakeElement(this, 'html');
  state: { token: string; heavy: { active: string | null }; page?: PageState; pageKit?: object } = { token: randomUUID(), heavy: { active: null } };
  sandbox: Record<string, unknown>;
  // Absent, as in a browser without idle callbacks, unless a test supplies one.
  idleCallback: ((run: (deadline: { didTimeout: boolean }) => void, options: { timeout: number }) => number) | undefined = undefined;
  constructor() {
    const page = this, target = (scope: Scope) => ({
      addEventListener: (name: string, listener: Listener) => { this.listeners[scope].set(name, (this.listeners[scope].get(name) ?? new Set()).add(listener)); },
      removeEventListener: (name: string, listener: Listener) => { this.listeners[scope].get(name)?.delete(listener); } });
    const document = { body: this.body, documentElement: this.root, fonts: { ready: Promise.resolve() }, hasFocus: () => this.focused,
      createElement: (tag: string) => new FakeElement(this, tag), ...target('document') };
    Object.defineProperty(document, 'visibilityState', { get: () => this.visibility });
    this.sandbox = { window: { __renderPilot: this.state }, document, performance: { now: () => this.time }, ...target('window'),
      scrollTo: ({ top }: { top: number }) => { this.scrollY = top; },
      requestAnimationFrame: (run: (now: number) => void) => { this.frames.set(++this.id, run); return this.id; },
      setTimeout: (run: () => void, ms: number) => { this.timers.set(++this.id, { run, ms }); return this.id; },
      clearTimeout: (id: number) => this.timers.delete(id),
      // Every call gives a new URL; `urls` holds the live ones with the picture each stands for.
      URL: { createObjectURL: (blob: object) => { const url = 'blob:fake/' + ++this.id; this.urls.set(url, blob); return url; }, revokeObjectURL: (url: string) => this.urls.delete(url) },
      PerformanceObserver: class { deliver: Observer['deliver']; constructor(deliver: Observer['deliver']) { this.deliver = deliver; }
        observe(): void { page.observers.add(this); } disconnect(): void { page.observers.delete(this); } } };
    Object.defineProperty(this.sandbox, 'scrollY', { get: () => this.scrollY });
    Object.defineProperty(this.sandbox, 'innerHeight', { get: () => this.innerHeight });
    Object.defineProperty(this.sandbox, 'requestIdleCallback', { get: () => this.idleCallback });
  }
  evaluate(install: unknown, token: string = this.state.token): unknown { return runInNewContext(`(${install})({ token: ${JSON.stringify(token)} })`, this.sandbox); }
  install(): this { this.evaluate(PageContent.install); this.evaluate(PageFixture.install); return this; }
  // The record as the pilot receives it: JSON, as cdp.ts returns it by value. Absent until the fixture's first key.
  get page(): PageState { return JSON.parse(JSON.stringify(this.state.page)) as PageState; }
  emit(scope: Scope, name: string, event?: object): void { for (const listener of [...this.listeners[scope].get(name) ?? []]) listener(event); }
  // Promise reactions of the page (generation, decoding) run before the next animation frame, as in a browser.
  async settle(): Promise<void> { await new Promise(resolve => setImmediate(resolve)); }
  async key(key: string, extra: object = {}): Promise<void> {
    this.emit('document', 'keydown', { key, repeat: false, isTrusted: true, preventDefault() {}, ...extra });
    await this.settle();
  }
  frame(ms = 20): void { this.time += ms; const due = [...this.frames.values()]; this.frames.clear(); due.forEach(run => run(this.time)); }
  wheel(deltaY: number): void { this.emit('window', 'wheel'); this.scrollY = Math.max(0, this.scrollY + deltaY); this.emit('window', 'scroll'); }
  // What the browser reports for an element that carries this `elementtiming` name.
  present(identifier: string, renderTime: number): void { for (const observer of [...this.observers]) observer.deliver({ getEntries: () => [{ identifier, renderTime }] }); }
  timer(ms: number): () => void { const timer = [...this.timers.values()].find(entry => entry.ms === ms); if (!timer) throw new Error('No timer of ' + ms); return timer.run; }
  listening(scope: Scope, name: string): number { return this.listeners[scope].get(name)?.size ?? 0; }
  // Nothing of a finished workload may remain: no element, frame, timer or temporary listener, and the previous scroll position.
  assertStatic(): void {
    assert.equal(this.body.children.length, 0); assert.equal(this.frames.size, 0); assert.equal(this.timers.size, 0);
    assert.equal(this.listening('document', 'visibilitychange') + this.listening('window', 'wheel') + this.listening('window', 'scroll'), 0);
    assert.equal(this.scrollY, 160); assert.equal(this.root.style.overflowAnchor, ''); assert.equal(this.page.active, null);
  }
  get stage(): FakeElement | undefined { return this.body.children.find(child => child.id === 'pilot-page'); }
  // Generates the pictures as the pilot does: one trusted key, then the page's own asynchronous work.
  async prepared(): Promise<this> { await this.key('p'); while (this.state.page?.active) await this.settle(); return this; }
  // One page load up to its marker: everything decodes at once, then two animation frames pass.
  async shown(): Promise<void> { await this.key('o'); this.frame(); this.frame(); }
}
