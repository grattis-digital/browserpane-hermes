import assert from 'node:assert/strict';
import { randomUUID } from 'node:crypto';
import { chromium } from 'playwright-core';
import { RenderFixture } from './fixture.ts';
import { HeavyFixture } from './heavy-fixture.ts';
import { HeavySummary } from './heavy-summary.ts';
import { HeavyWorkloads } from './heavy-workloads.ts';

// Local check of the heavy fixture's page logic only: a fresh sandboxed headless Chrome on about:blank, driven by
// Playwright's own trusted input. No remote host, no viewer, no capture pipeline: it says nothing about a Pi.
const browser = await chromium.launch({ channel: 'chrome', headless: true, chromiumSandbox: true });
try {
  const context = await browser.newContext({ viewport: { width: 1280, height: 633 }, deviceScaleFactor: 1 });
  const page = await context.newPage(), token = randomUUID(), errors: string[] = [], requests: string[] = [];
  page.on('pageerror', error => errors.push(error.message));
  page.on('request', request => requests.push(request.url()));
  await page.evaluate(RenderFixture.install, { token });
  assert.equal(await page.evaluate(HeavyFixture.install, { token }), true);
  await assert.rejects(page.evaluate(HeavyFixture.install, { token }), /occupied/);
  await page.mouse.move(600, 300);
  for (let press = 0; press < 5; press++) await page.keyboard.press('s'); // A non-zero static scroll position to return to.
  const inspect = async () => page.evaluate(RenderFixture.inspect, { token });
  const still = await page.screenshot(), start = await inspect();
  assert.equal(start.scrollY, 160);
  for (const { name, key } of HeavyWorkloads.WORKLOADS) {
    HeavySummary.settled((await inspect()).heavy, name);
    await page.keyboard.press(key);
    await page.waitForFunction(() => document.getElementById('pilot-heavy') !== null, null, { timeout: 2000 });
    if (name === 'scroll') {
      await page.waitForTimeout(HeavyWorkloads.SCROLL_LEAD_MS);
      for (let step = 0; step < HeavyWorkloads.WHEEL_STEPS; step++) {
        await page.mouse.wheel(0, HeavyWorkloads.wheelDelta(step));
        await page.waitForTimeout(24);
      }
    } else await page.waitForTimeout(HeavyWorkloads.WINDOW_MS);
    await page.keyboard.press(key); // A second press of the same key must not start anything.
    await page.waitForTimeout(HeavyWorkloads.SCROLL_TAIL_MS + 550);
    const after = await inspect(), heavy = after.heavy;
    // The repeated press is the one rejected input; HeavySummary.settled() refuses it, as the pilot would.
    assert.throws(() => HeavySummary.settled(heavy), /rejected an input/);
    assert(heavy instanceof Object && 'rejectedInputs' in heavy && typeof heavy.rejectedInputs === 'number');
    const producer = HeavySummary.producer(HeavySummary.run({ ...heavy, rejectedInputs: 0 }, name));
    assert.deepEqual(producer.invalid, [], name + ': ' + producer.invalid.join());
    assert.equal(after.scrollY, start.scrollY); assert.equal(after.sequence, start.sequence);
    assert.deepEqual(await page.screenshot(), still, name + ' did not return to the static frame');
    assert.equal(await page.evaluate(() => document.getAnimations().length + document.querySelectorAll('#pilot-heavy').length), 0);
    console.log(JSON.stringify({ name, frames: producer.frames, windowMs: producer.windowMs, prepareMs: producer.prepareMs,
      producedFramesPerSecond: Math.round((producer.frames - 1) / producer.windowMs * 1e5) / 100, intervalMs: producer.intervalMs, scroll: producer.scroll }));
    // Reset the count this check provoked on purpose, so the next workload starts from a settled fixture.
    await page.evaluate(() => { (window as unknown as { __renderPilot: { heavy: { rejectedInputs: number } } }).__renderPilot.heavy.rejectedInputs = 0; });
  }
  assert.deepEqual(errors, []); assert.deepEqual(requests, [], 'The fixture must not request anything');
  assert.equal(context.pages().length, 1);
  console.log('Heavy fixture page logic passed in local headless Chrome ' + browser.version());
} finally { await browser.close(); }
