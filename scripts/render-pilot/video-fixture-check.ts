import assert from 'node:assert/strict';
import { randomUUID } from 'node:crypto';
import { chromium } from 'playwright-core';
import { RenderFixture } from './fixture.ts';
import { VideoFixture } from './video-fixture.ts';
import { VideoWorkload } from './video-workload.ts';

// Local check of the video fixture's page logic only: a fresh sandboxed headless Chrome on about:blank, driven by
// Playwright's own trusted input. No remote host, no viewer, no capture or encoder: it says nothing about a Pi.
const browser = await chromium.launch({ channel: 'chrome', headless: true, chromiumSandbox: true });
try {
  const context = await browser.newContext({ viewport: { width: 1280, height: 633 }, deviceScaleFactor: 1 });
  const page = await context.newPage(), token = randomUUID(), errors: string[] = [], requests: string[] = [];
  page.on('pageerror', error => errors.push(error.message));
  page.on('request', request => requests.push(request.url()));
  await page.evaluate(RenderFixture.install, { token });
  assert.equal(await page.evaluate(VideoFixture.install, { token }), true);
  await assert.rejects(page.evaluate(VideoFixture.install, { token }), /occupied/);
  const video = async () => VideoWorkload.state((await page.evaluate(RenderFixture.inspect, { token })).video);
  assert.equal((await video()).phase, 'idle');
  await page.mouse.move(600, 300);
  await page.keyboard.press(VideoFixture.KEYS.stop); // Nothing to stop yet: counted as rejected, changes nothing.
  assert.equal((await video()).rejectedInputs, 1);
  await page.keyboard.press(VideoFixture.KEYS.start);
  await page.waitForFunction(() => document.getElementById('pilot-video') !== null, null, { timeout: 2000 });
  await page.waitForTimeout(3000);
  const playing = await video();
  const element = await page.evaluate(() => {
    const node = document.getElementById('pilot-video') as HTMLVideoElement;
    const box = node.getBoundingClientRect();
    return { paused: node.paused, readyState: node.readyState, width: box.width, height: box.height, left: box.left, top: box.top };
  });
  assert.equal(playing.phase, 'playing');
  // About 90 frames in 3 s on a timer; a loaded machine paints fewer, never none.
  assert(playing.painted >= 30 && playing.painted <= 100, `painted ${playing.painted}`);
  assert(playing.presented > 0, 'The video element presented no frame');
  assert.deepEqual({ ...element, readyState: element.readyState >= 2 }, { paused: false, readyState: true, width: 960, height: 540, left: 80, top: 120 });
  await page.keyboard.press(VideoFixture.KEYS.start); // Plays once.
  assert.equal((await video()).rejectedInputs, 2);
  await page.keyboard.press(VideoFixture.KEYS.stop);
  const stopped = await video();
  assert.deepEqual([stopped.phase, stopped.end], ['stopped', 'stopped']);
  assert.equal(await page.evaluate(() => document.getElementById('pilot-video')), null, 'The video element stayed');
  await page.waitForTimeout(300);
  assert.equal((await video()).painted, stopped.painted, 'Painting continued after the stop');
  assert.deepEqual(errors, []);
  assert.deepEqual(requests, [], 'The fixture made a request');
  console.log(JSON.stringify({ videoFixture: 'ok', painted: playing.painted, presented: playing.presented }));
} finally {
  await browser.close();
}
