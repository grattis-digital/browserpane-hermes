import assert from 'node:assert/strict';
import { test } from 'node:test';
import { HeavySummary } from '../scripts/render-pilot/heavy-summary.ts';
import { PageSummary } from '../scripts/render-pilot/page-summary.ts';
import { FakeRemotePage } from './helpers/page-fake.ts';

test('the gallery is shown once every picture is decoded, and its window spans real wheel input only', async () => {
  const page = await new FakeRemotePage().install().prepared();
  let decoded = (): void => {};
  const gate = new Promise<void>(resolve => { decoded = resolve; });
  page.decode = () => gate; // Every picture becomes ready at the same moment.
  page.time += 4; await page.key('i');
  const stage = page.stage;
  assert(stage); assert.equal(page.body.children[0], stage); assert.equal(stage.style.visibility, 'hidden');
  const cards = stage.children, pictures = stage.getElementsByTagName().filter(node => node.tag === 'img');
  assert.equal(cards.length, 3 * 48); assert.equal(pictures.length, 144);
  assert.equal(new Set(pictures.map(node => node.src)).size, 24); assert.equal(page.urls.size, 24); assert.equal(stage.tagged('pilot-gallery').length, 6);
  assert.match(stage.style.cssText ?? '', /grid-template-columns:repeat\(3,400px\)/);
  assert.equal(page.root.style.overflowAnchor, 'none'); assert.equal(page.scrollY, 0);
  page.frame(); page.frame();
  assert.equal(stage.style.visibility, 'hidden'); assert.equal(PageSummary.shown(page.page), false);
  decoded(); await page.settle();
  assert.equal(stage.style.visibility, 'visible'); assert.equal(PageSummary.shown(page.page), false); // Decoded, not yet painted.
  page.present('pilot-gallery', 1054); page.present('pilot-gallery', 1052); page.present('pilot-load', 1090);
  page.frame(); page.frame();
  assert.deepEqual(page.page.runs[0]?.gallery, { columns: 3, elements: 144, tracked: 6, builtMs: 0, decodedMs: 40, paintedMs: 80, presentedMs: 50, presentedImages: 2 });
  assert.equal(PageSummary.shown(page.page), true);
  for (let frame = 0; frame < 5; frame++) page.frame(); // No wheel input yet: the window has not opened.
  assert.equal(page.page.runs[0]?.phase, 'preparing'); assert.equal(page.page.runs[0]?.frames, 0);
  await page.key('i'); await page.key('o');
  assert.equal(page.page.rejectedInputs, 2);
  for (let step = 0; step < 100; step++) { page.wheel(step < 75 ? 64 : -64); page.frame(30); }
  assert.equal(page.page.runs[0]?.phase, 'running');
  for (let frame = 0; frame < 23; frame++) page.frame(30);
  assert.equal(page.page.active, 'images'); // Still within the quiet period after the last movement.
  page.frame(30);
  const run = HeavySummary.run({ ...page.page, rejectedInputs: 0 }, 'images');
  // The quiet frames are not part of the window: it closes at the last frame that moved.
  assert.deepEqual({ ...run, intervalsMs: run.intervalsMs.length }, { name: 'images', phase: 'done', end: 'completed', prepareMs: 210, windowMs: 2970,
    frames: 100, intervalsMs: 99, intervalsDropped: 0, hiddenFrames: 0, visibilityChanges: 0,
    scroll: { wheels: 100, events: 100, leadPx: 64, distancePx: 6336, maxY: 4800, rangePx: 17844 - 633, restored: true },
    gallery: { columns: 3, elements: 144, tracked: 6, builtMs: 0, decodedMs: 40, paintedMs: 80, presentedMs: 50, presentedImages: 2 } });
  assert.deepEqual(HeavySummary.producer(run).invalid, []);
  assert.deepEqual(PageSummary.galleryInvalid(PageSummary.gallery(page.page)), []);
  page.assertStatic();
  await page.key('i'); assert.equal(page.page.rejectedInputs, 3); // The gallery runs once.
});

test('a wider window holds four columns, and the gallery ends by deadline or error without leaving anything behind', async () => {
  const wide = await new FakeRemotePage().install().prepared();
  wide.clientWidth = 1905; wide.innerHeight = 993; await wide.key('i');
  assert.equal(wide.stage?.children.length, 4 * 48); assert.equal(wide.stage!.tagged('pilot-gallery').length, 8);
  wide.frame(); wide.frame();
  assert.deepEqual([wide.page.runs[0]?.gallery.columns, wide.page.runs[0]?.scroll?.rangePx], [4, 17844 - 993]);
  wide.timer(30000)();
  assert.equal(wide.page.runs[0]?.end, 'deadline');
  wide.frame(); wide.assertStatic(); // The frame that still arrives finds the gallery gone and requests nothing.
  assert.deepEqual(HeavySummary.producer(HeavySummary.run(wide.page, 'images')).invalid, ['ended-by-deadline', 'short-window', 'scroll-not-sustained']);
  assert.throws(() => PageSummary.shown(wide.page), /ended before wheel input: deadline/);
  const undecoded = await new FakeRemotePage().install().prepared();
  undecoded.decode = () => Promise.reject(new Error('decode'));
  await undecoded.key('i');
  assert.equal(undecoded.page.runs[0]?.end, 'error'); undecoded.assertStatic();
});

test('the pictures are given back after the gallery and the fifth page load, and the fixture works without presentation times', async () => {
  const page = new FakeRemotePage();
  delete page.sandbox.PerformanceObserver;
  await page.install().prepared();
  assert.equal(page.page.content.phase, 'ready');
  await page.key('i'); page.frame(); page.frame(); page.wheel(64); page.frame();
  for (let frame = 0; frame < 40; frame++) page.frame();
  assert.deepEqual([page.page.runs[0]?.end, page.page.runs[0]?.gallery.presentedMs, page.urls.size], ['completed', null, 0]);
  for (let index = 0; index < 5; index++) {
    assert.equal(page.page.content.phase, 'ready');
    await page.shown(); await page.key('x');
  }
  assert.deepEqual(page.page.loads.map(run => run.presentedMs), [null, null, null, null, null]);
  assert.deepEqual([page.page.content.phase, page.urls.size, page.page.rejectedInputs], ['released', 0, 0]);
  await page.key('o'); await page.key('i'); await page.key('p');
  assert.equal(page.page.rejectedInputs, 3); page.assertStatic();
  const observed = await new FakeRemotePage().install().prepared();
  for (let index = 0; index < 5; index++) { await observed.shown(); await observed.key('x'); }
  await observed.key('i'); observed.timer(30000)();
  assert.deepEqual([observed.page.content.phase, observed.urls.size, observed.observers.size], ['released', 0, 0]);
});
