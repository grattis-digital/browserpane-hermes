import assert from 'node:assert/strict';
import { createHash, randomUUID } from 'node:crypto';
import { inflateSync } from 'node:zlib';
import { chromium, type Page } from 'playwright-core';
import { RenderFixture } from './fixture.ts';
import { HeavyFixture } from './heavy-fixture.ts';
import { HeavySummary } from './heavy-summary.ts';
import { HeavyWorkloads } from './heavy-workloads.ts';
import { PageContent } from './page-content.ts';
import { PageFixture } from './page-fixture.ts';
import { PageSummary } from './page-summary.ts';
import { PageWorkloads } from './page-workloads.ts';
import { RenderOracle } from './oracle.ts';

// Local check of the page workloads' page logic only: a fresh sandboxed headless Chrome on about:blank per frame size,
// installed and inspected through the debugging protocol as cdp.ts does it, driven by Playwright's own trusted input.
// No remote host, no viewer, no capture pipeline: its times are those of this machine and say nothing about a Pi.
const KEYS = PageWorkloads.KEYS, sha = (data: Buffer): string => createHash('sha256').update(data).digest('hex');
// One pixel of the page as the browser composited it. A one-pixel PNG row is a filter byte and the raw channels.
const pixel = async (page: Page, x: number, y: number): Promise<number[]> => {
  const png = await page.screenshot({ clip: { x, y, width: 1, height: 1 } }), chunks: Buffer[] = [];
  for (let at = 8; at < png.length; at += png.readUInt32BE(at) + 12) {
    if (png.toString('latin1', at + 4, at + 8) === 'IDAT') chunks.push(png.subarray(at + 8, at + 8 + png.readUInt32BE(at)));
  }
  return [...inflateSync(Buffer.concat(chunks)).subarray(1, 4)];
};
const checksums: string[] = [];
// The remote window under the browser's own toolbar at each frame size.
for (const viewport of [{ width: 1280, height: 633 }, { width: 1920, height: 993 }]) {
  const browser = await chromium.launch({ channel: 'chrome', headless: true, chromiumSandbox: true });
  try {
    const context = await browser.newContext({ viewport, deviceScaleFactor: 1 });
    const page = await context.newPage(), token = randomUUID(), errors: string[] = [], requests: string[] = [];
    page.on('pageerror', error => errors.push(error.message));
    page.on('request', request => requests.push(request.url()));
    const session = await context.newCDPSession(page);
    const remote = async (fn: unknown): Promise<{ value?: unknown; failed: boolean }> => {
      const reply = await session.send('Runtime.evaluate', { expression: `(${fn})(${JSON.stringify({ token })})`, returnByValue: true });
      return { value: reply.result.value, failed: reply.exceptionDetails !== undefined };
    };
    const inspect = async () => RenderOracle.fixture({ ...(await remote(RenderFixture.inspect)).value as object, tabState: null });
    await remote(RenderFixture.install);
    assert.equal((await remote(PageFixture.install)).failed, true, 'The page fixture must not install without its content');
    for (const install of [HeavyFixture.install, PageContent.install, PageFixture.install]) assert.equal((await remote(install)).value, true);
    for (const install of [PageContent.install, PageFixture.install]) assert.equal((await remote(install)).failed, true, 'A second install must be refused');
    await page.mouse.move(600, 300);
    for (let press = 0; press < 5; press++) await page.keyboard.press('s'); // A non-zero static scroll position to return to.
    const still = await page.screenshot(), start = await inspect();
    assert.equal(start.scrollY, 160);
    // Until its first key the page fixture adds nothing to an inspection: the earlier phases' records keep their shape.
    assert.equal('page' in start, false);
    await page.keyboard.press(KEYS.load); // Nothing may start before the pictures exist.
    assert.deepEqual((await inspect()).page, { active: null, rejectedInputs: 1, runs: [], loads: [],
      content: { phase: 'idle', pictures: 0, width: 0, height: 0, bytes: 0, checksum: '', generateMs: 0, slowestPictureMs: 0,
        idle: { windowMs: 0, callbacks: 0, timeouts: 0, longestGapMs: 0 } } });
    const reset = () => page.evaluate(() => { (window as unknown as { __renderPilot: { page: { rejectedInputs: number } } }).__renderPilot.page.rejectedInputs = 0; });
    await reset();

    await page.keyboard.press(KEYS.prepare);
    await page.waitForFunction(() => (window as unknown as { __renderPilot: { page: { active: unknown } } }).__renderPilot.page.active === null, null, { timeout: 60000 });
    const prepared = await inspect();
    assert.equal(PageSummary.prepared(prepared.page), true);
    const content = PageSummary.content(prepared.page);
    assert.deepEqual(await page.screenshot(), still, 'Generating the pictures changed the frame');
    checksums.push(content.checksum);
    console.log(JSON.stringify({ viewport, content }));

    const points = PageWorkloads.points({ ...prepared, left: 0, top: 0 }), layouts: string[] = [];
    for (let index = 0; index < PageSummary.REPEATS; index++) {
      HeavySummary.settled((await inspect()).page);
      for (const point of points) assert.notDeepEqual(await pixel(page, point.x, point.y), point.rgb, 'The static frame already shows a page-load pixel');
      await page.keyboard.press(KEYS.load);
      await page.waitForFunction(at => (window as unknown as { __renderPilot: { page: { loads: { phase: string }[] } } }).__renderPilot.page.loads[at]?.phase === 'shown',
        index, { timeout: 20000 });
      await page.waitForTimeout(300); // The marker's frame is composited, and its presentation time reported, shortly after its animation frame.
      for (const point of points) assert.deepEqual(await pixel(page, point.x, point.y), point.rgb, `Page-load pixel at ${point.x},${point.y}`);
      layouts.push(sha(await page.screenshot()));
      await page.keyboard.press(KEYS.load); await page.keyboard.press(KEYS.images); // Neither may start beside a shown page.
      assert.deepEqual([record(await inspect()).active, record(await inspect()).rejectedInputs], ['load', 2]);
      await reset();
      await page.keyboard.press(KEYS.dismiss);
      await page.waitForTimeout(250);
      const after = await inspect(), run = PageSummary.load(after.page, index);
      // The viewer's part is absent here: a matched sample at the page's own marker time stands in for it.
      const invalid = PageSummary.invalid({ index, temperature: index ? 'warm' : 'cold', matched: true, reason: null, latencyMs: run.markerMs, page: run, invalid: [] });
      assert.deepEqual(invalid, [], `load ${index}: ${invalid.join()}`);
      assert.equal(after.scrollY, start.scrollY); assert.equal(after.sequence, start.sequence);
      assert.deepEqual(await page.screenshot(), still, `load ${index} did not return to the static frame`);
      assert.equal(await page.evaluate(() => document.getAnimations().length + document.querySelectorAll('#pilot-page').length), 0);
      console.log(JSON.stringify({ viewport, load: run }));
    }
    assert.equal(new Set(layouts).size, 1, 'The finished page did not look the same in every repeat');
    await page.keyboard.press(KEYS.load); // A sixth load is refused.
    assert.deepEqual([record(await inspect()).active, record(await inspect()).rejectedInputs], [null, 1]);
    await reset();

    HeavySummary.settled((await inspect()).page, 'images');
    await page.keyboard.press(KEYS.images);
    await page.waitForTimeout(HeavyWorkloads.SCROLL_LEAD_MS);
    for (let polls = 0; !PageSummary.shown((await inspect()).page); polls++) { assert(polls < 40, 'The gallery was not shown'); await page.waitForTimeout(250); }
    for (let step = 0; step < HeavyWorkloads.WHEEL_STEPS; step++) {
      await page.mouse.wheel(0, HeavyWorkloads.wheelDelta(step));
      await page.waitForTimeout(24);
    }
    await page.keyboard.press(KEYS.images); // A second press of the same key must not start anything.
    await page.waitForTimeout(HeavyWorkloads.SCROLL_TAIL_MS + 550);
    const after = await inspect(), state = record(after);
    assert.throws(() => HeavySummary.settled(state), /rejected an input/);
    const producer = HeavySummary.producer(HeavySummary.run({ ...state, rejectedInputs: 0 }, 'images')), gallery = PageSummary.gallery(state);
    assert.deepEqual([...producer.invalid, ...PageSummary.galleryInvalid(gallery)], [], 'images: ' + producer.invalid.join());
    assert.equal(gallery.columns, viewport.width === 1280 ? 3 : 4); assert.equal(gallery.elements, gallery.columns * 48);
    assert.equal(after.scrollY, start.scrollY); assert.equal(after.sequence, start.sequence);
    assert.deepEqual(await page.screenshot(), still, 'images did not return to the static frame');
    assert.equal(await page.evaluate(() => document.getAnimations().length + document.querySelectorAll('#pilot-page').length), 0);
    // After the gallery and the fifth load the pictures are given back.
    assert.equal(PageSummary.content(state).phase, 'released');
    console.log(JSON.stringify({ viewport, images: { frames: producer.frames, windowMs: producer.windowMs, prepareMs: producer.prepareMs,
      producedFramesPerSecond: Math.round((producer.frames - 1) / producer.windowMs * 1e5) / 100, intervalMs: producer.intervalMs, scroll: producer.scroll, gallery } }));
    assert.deepEqual(errors, []);
    // The pictures are object URLs of blobs made in the page; nothing else may be requested.
    assert.deepEqual(requests.filter(url => !url.startsWith('blob:')), [], 'The fixture must not request anything');
    assert.equal(context.pages().length, 1);
    console.log(`Page fixture logic passed at ${viewport.width}x${viewport.height} in local headless Chrome ${browser.version()}`);
  } finally { await browser.close(); }
}
assert.equal(new Set(checksums).size, 1, 'The generated pictures differ between two browser processes');
console.log('The same pictures were generated in both browser processes: ' + checksums[0]);
// The page record of an inspection, as a copy whose fields can be replaced.
function record(fixture: { readonly page?: unknown }): Record<string, unknown> {
  assert(fixture.page instanceof Object, 'Missing page record');
  return { ...fixture.page };
}
