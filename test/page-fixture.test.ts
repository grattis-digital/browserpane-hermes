import assert from 'node:assert/strict';
import { test } from 'node:test';
import { randomUUID } from 'node:crypto';
import { PageContent } from '../scripts/render-pilot/page-content.ts';
import { PageFixture } from '../scripts/render-pilot/page-fixture.ts';
import { PageSummary } from '../scripts/render-pilot/page-summary.ts';
import { FakeRemotePage, type FakeElement } from './helpers/page-fake.ts';

const NO_IDLE = { windowMs: 0, callbacks: 0, timeouts: 0, longestGapMs: 0 };
const IDLE = { phase: 'idle', pictures: 0, width: 0, height: 0, bytes: 0, checksum: '', generateMs: 0, slowestPictureMs: 0, idle: NO_IDLE };

test('the page fixture installs once, after its content, only on the owned page, and publishes nothing before its first key', async () => {
  const page = new FakeRemotePage();
  assert.throws(() => page.evaluate(PageContent.install, randomUUID()), /Unowned/);
  assert.throws(() => page.evaluate(PageFixture.install), /Unowned\/occupied page fixture/); // No content yet.
  assert.equal(page.evaluate(PageContent.install), true);
  assert.throws(() => page.evaluate(PageContent.install), /occupied page content/);
  assert.throws(() => page.evaluate(PageFixture.install, randomUUID()), /Unowned/);
  assert.equal(page.evaluate(PageFixture.install), true);
  assert.throws(() => page.evaluate(PageFixture.install), /occupied page fixture/);
  // An inspection reads `page` only: until a key addresses the fixture, the earlier phases see exactly what they saw without it.
  assert.equal(page.state.page, undefined);
  await page.key('a'); await page.key('h'); await page.key('p', { repeat: true });
  assert.equal(page.state.page, undefined);
  assert.equal(page.urls.size + page.observers.size + page.timers.size, 0);
});

test('only trusted, focused keys count, nothing starts before the pictures exist, and generation runs once', async () => {
  const page = new FakeRemotePage().install();
  await page.key('o'); await page.key('i'); await page.key('x');
  assert.deepEqual(page.page, { active: null, rejectedInputs: 3, runs: [], loads: [], content: IDLE });
  await page.key('p', { isTrusted: false });
  page.focused = false; await page.key('p'); page.focused = true;
  page.state.heavy.active = 'canvas'; await page.key('p'); page.state.heavy.active = null; // Never beside a heavy workload.
  assert.equal(page.page.rejectedInputs, 6); assert.equal(page.page.content.phase, 'idle');
  page.emit('document', 'keydown', { key: 'p', repeat: false, isTrusted: true, preventDefault() {} });
  assert.deepEqual([page.page.active, page.page.content.phase], ['prepare', 'generating']);
  page.emit('document', 'keydown', { key: 'o', repeat: false, isTrusted: true, preventDefault() {} }); // Not while generating.
  assert.equal(page.page.rejectedInputs, 7);
  while (page.state.page?.active) await page.settle();
  const content = page.page.content;
  assert.deepEqual({ ...content, checksum: '', bytes: 0 }, { ...IDLE, phase: 'ready', pictures: 36, width: 640, height: 480 });
  assert.equal(content.bytes, 36 * 512); assert.match(content.checksum, /^[0-9a-f]{8}$/);
  assert.equal(page.encoded.length, 36); assert.equal(page.observers.size, 1); assert.equal(page.timers.size, 0);
  assert.equal(page.urls.size, 0); // A picture gets its object URLs when a workload shows it.
  assert.equal(PageSummary.prepared({ ...page.page, rejectedInputs: 0 }), true);
  await page.key('p'); // The pictures are generated once.
  assert.equal(page.page.rejectedInputs, 8); assert.equal(page.encoded.length, 36);
  assert.equal(page.body.children.length, 0);
});

test('before the pictures, the still page is asked for idle callbacks for two seconds; the generation time excludes that', async () => {
  for (const [stepMs, didTimeout, expected] of [[1000, true, { windowMs: 2000, callbacks: 2, timeouts: 2, longestGapMs: 1000 }],
    [40, false, { windowMs: 2000, callbacks: 50, timeouts: 0, longestGapMs: 40 }]] as const) {
    const page = new FakeRemotePage().install(), timeouts: number[] = [];
    page.idleCallback = (run, options) => { timeouts.push(options.timeout); page.time += stepMs; run({ didTimeout }); return 0; };
    await page.prepared();
    assert.deepEqual(page.page.content.idle, expected); assert.deepEqual(new Set(timeouts), new Set([1000]));
    assert.deepEqual([page.page.content.phase, page.page.content.pictures, page.page.content.generateMs], ['ready', 36, 0]);
  }
  const without = await new FakeRemotePage().install().prepared(); // No idle callbacks in this browser: nothing is measured.
  assert.deepEqual(without.page.content.idle, NO_IDLE);
});

test('the pictures come from fixed seeds: two pages generate the same bytes, and each picture differs from the others', async () => {
  const first = await new FakeRemotePage().install().prepared(), second = await new FakeRemotePage().install().prepared();
  assert.equal(first.page.content.checksum, second.page.content.checksum);
  assert.deepEqual(first.encoded, second.encoded); assert.equal(new Set(first.encoded).size, 36);
  // The last picture painted: opaque, and neither flat nor equal to the one a different seed would give.
  const pixels = first.pixels;
  assert.equal(pixels.length, 640 * 480 * 4);
  assert(pixels.every((value, index) => index % 4 !== 3 || value === 255));
  assert(new Set(Array.from({ length: 2000 }, (_, index) => pixels[index * 613 * 4])).size > 64);
});

test('a failed or overdue generation is an error that leaves no pictures behind', async () => {
  const blind = new FakeRemotePage().install(); blind.context2d = null; await blind.prepared();
  assert.deepEqual([blind.page.content.phase, blind.page.active, blind.urls.size, blind.timers.size], ['error', null, 0, 0]);
  assert.throws(() => PageSummary.prepared(blind.page), /could not generate/);
  const mute = new FakeRemotePage().install(); mute.encodes = false; await mute.prepared();
  assert.deepEqual([mute.page.content.phase, mute.urls.size], ['error', 0]);
  await mute.key('o'); await mute.key('p');
  assert.deepEqual([mute.page.rejectedInputs, mute.page.loads.length, mute.page.content.phase], [2, 0, 'error']);
  // The deadline stops a generation that is still running: the next picture is never started.
  const slow = new FakeRemotePage().install();
  let release = (): void => {};
  const blob = { arrayBuffer: () => new Promise<ArrayBuffer>(resolve => { release = () => resolve(new ArrayBuffer(8)); }) };
  const create = (slow.sandbox.document as { createElement(tag: string): FakeElement }).createElement;
  (slow.sandbox.document as { createElement(tag: string): FakeElement }).createElement = tag => Object.assign(create(tag), { toBlob: (done: (value: object) => void) => done(blob) });
  await slow.key('p');
  assert.equal(slow.page.content.phase, 'generating');
  slow.timer(60000)();
  assert.deepEqual([slow.page.content.phase, slow.page.active], ['error', null]);
  release(); await slow.settle();
  assert.deepEqual([slow.page.content.pictures, slow.page.content.phase], [1, 'error']);
  await slow.key('o'); await slow.key('i'); // The one late picture was given back: nothing can be shown.
  assert.deepEqual([slow.page.rejectedInputs, slow.body.children.length, slow.urls.size], [2, 0, 0]);
});

test('a page load shows the whole layout at once and paints its marker two frames after fonts and pictures are ready', async () => {
  const page = await new FakeRemotePage().install().prepared();
  let decoded = (): void => {};
  const gate = new Promise<void>(resolve => { decoded = resolve; });
  page.decode = () => gate; // Every picture becomes ready at the same moment.
  page.time += 3; await page.key('o');
  const stage = page.stage;
  assert(stage); assert.equal(page.body.children.length, 1);
  assert.match(stage.style.cssText ?? '', /position:fixed;inset:0;z-index:9/);
  const nodes = stage.getElementsByTagName().length + 1, pictures = stage.getElementsByTagName().filter(node => node.tag === 'img');
  assert(nodes >= PageSummary.LOAD_NODES, 'several hundred elements: ' + nodes);
  assert.equal(pictures.length, PageSummary.LOAD_IMAGES); assert.equal(new Set(pictures.map(node => node.src)).size, 12); assert.equal(page.urls.size, 12);
  assert.deepEqual(page.page.loads, [{ index: 0, phase: 'loading', end: null, builtMs: 0, decodedMs: 0, markerMs: 0, presentedMs: null, shownMs: 0, nodes: 0, images: 12, visibilityChanges: 0 }]);
  page.frame(); page.frame(); page.frame();
  assert.equal(page.page.loads[0]?.phase, 'loading'); assert.equal(stage.tagged('pilot-load').length, 0); // Frames alone do not finish it.
  decoded(); await page.settle();
  assert.equal(page.page.loads[0]?.decodedMs, 60);
  page.frame(); assert.equal(page.page.loads[0]?.phase, 'loading');
  page.frame();
  assert.deepEqual(page.page.loads[0], { index: 0, phase: 'shown', end: null, builtMs: 0, decodedMs: 60, markerMs: 100, presentedMs: null, shownMs: 0, nodes: nodes + 2,
    images: 12, visibilityChanges: 0 });
  assert.equal(page.page.active, 'load');
  // The marker and its reported label are the two elements added last; the two layout squares came with the layout.
  const added = stage.children.slice(-4).map(node => node.style.cssText);
  assert.match(added[0] ?? '', /left:1200px;top:16px;width:24px;height:24px;z-index:3;background:rgb\(0,150,136\)/);
  assert.match(added[1] ?? '', /left:16px;bottom:16px;width:24px;height:24px;z-index:3;background:rgb\(255,193,7\)/);
  assert.match(added[2] ?? '', /left:16px;top:16px;width:24px;height:24px;z-index:3;background:rgb\(233,30,99\)/);
  assert.equal(stage.tagged('pilot-load').length, 1);
  page.present('pilot-other', 1100); assert.equal(page.page.loads[0]?.presentedMs, null);
  page.present('pilot-load', 0); assert.equal(page.page.loads[0]?.presentedMs, null); // The browser withheld the time.
  page.present('pilot-load', 1118.4); assert.equal(page.page.loads[0]?.presentedMs, 115.4);
  await page.key('o'); await page.key('i'); await page.key('p'); // Nothing starts beside a shown page.
  assert.equal(page.page.rejectedInputs, 3); assert.equal(page.body.children.length, 1);
  page.time += 500; await page.key('x');
  const run = PageSummary.load({ ...page.page, rejectedInputs: 0 }, 0);
  assert.deepEqual(run, { index: 0, phase: 'done', end: 'dismissed', builtMs: 0, decodedMs: 60, markerMs: 100, presentedMs: 115.4, shownMs: 500, nodes: nodes + 2,
    images: 12, visibilityChanges: 0 });
  page.assertStatic();
  await page.key('x'); assert.equal(page.page.rejectedInputs, 4); // Nothing to dismiss.
});

test('every page load builds the same layout, five are allowed, and each one ends by key, deadline or error', async () => {
  const page = await new FakeRemotePage().install().prepared(), layouts: string[] = [], addresses = new Set<string>(), pictures: (object | undefined)[][] = [];
  const outline = (node: FakeElement): string => `${node.tag}{${node.style.cssText}|${node.textContent}}[${node.children.map(outline).join('')}]`;
  for (let index = 0; index < 5; index++) {
    await page.shown();
    assert.equal(page.page.loads[index]?.phase, 'shown');
    const stage = page.stage!, shown = stage.getElementsByTagName().filter(node => node.tag === 'img'); // Shown, so the stage exists.
    layouts.push(outline(stage)); pictures.push(shown.map(node => page.urls.get(node.src)));
    shown.forEach(node => addresses.add(node.src));
    await page.key('x'); page.assertStatic();
    assert.equal(page.urls.size, 0);
  }
  assert.equal(new Set(layouts).size, 1, 'Nothing may vary between repeats');
  // The same twelve pictures in the same places, each time under addresses the browser has not seen: it decodes them again.
  for (const shown of pictures) { assert.equal(new Set(shown).size, 12); assert(shown.every((blob, at) => blob !== undefined && blob === pictures[0]?.[at])); }
  assert.equal(addresses.size, 5 * 12);
  assert.deepEqual(page.page.loads.map(run => [run.index, run.end, run.nodes === page.page.loads[0]?.nodes]), [0, 1, 2, 3, 4].map(index => [index, 'dismissed', true]));
  await page.key('o');
  assert.deepEqual([page.page.rejectedInputs, page.page.loads.length], [1, 5]);
  assert.equal(page.page.content.phase, 'ready'); // The gallery has not run yet, so the pictures stay.

  const stalled = await new FakeRemotePage().install().prepared();
  await stalled.shown(); stalled.timer(30000)();
  assert.deepEqual([stalled.page.loads[0]?.end, stalled.page.loads[0]?.phase], ['deadline', 'done']); stalled.assertStatic();
  assert.deepEqual(PageSummary.invalid({ index: 0, temperature: 'cold', matched: true, reason: null, latencyMs: 900, page: stalled.page.loads[0]!, invalid: [] }), ['ended-by-deadline']);
  const early = await new FakeRemotePage().install().prepared();
  early.decode = () => new Promise(() => {});
  await early.key('o'); early.frame(); await early.key('x'); // The viewer gave up before the marker.
  assert.equal(early.page.loads[0]?.end, 'abandoned'); early.assertStatic();
  early.frame(); assert.equal(early.frames.size, 0);
  const undecoded = await new FakeRemotePage().install().prepared();
  undecoded.decode = () => Promise.reject(new Error('decode'));
  await undecoded.key('o');
  assert.equal(undecoded.page.loads[0]?.end, 'error'); undecoded.assertStatic();
  const hidden = await new FakeRemotePage().install().prepared();
  await hidden.key('o'); hidden.visibility = 'hidden'; hidden.emit('document', 'visibilitychange'); hidden.frame(); hidden.frame(); await hidden.key('x');
  assert.equal(hidden.page.loads[0]?.visibilityChanges, 1);
  assert.deepEqual(PageSummary.invalid({ index: 0, temperature: 'cold', matched: true, reason: null, latencyMs: 900, page: hidden.page.loads[0]!, invalid: [] }), ['producer-hidden']);
});
