import assert from 'node:assert/strict';
import { test } from 'node:test';
import { readFileSync } from 'node:fs';
import { PageSummary } from '../scripts/render-pilot/page-summary.ts';
import { PageWorkloads } from '../scripts/render-pilot/page-workloads.ts';
import { HeavyWorkloads } from '../scripts/render-pilot/heavy-workloads.ts';
import { FakeRemotePage } from './helpers/page-fake.ts';
import { FakePilot } from './helpers/page-pilot-fake.ts';

test('the page-load pixels are the marker and two layout squares at fixed window positions, in the colours the page draws', () => {
  const fixture = { dpr: 1, left: 2, top: 87, innerWidth: 1280, innerHeight: 633, scrollbarWidth: 15 };
  assert.deepEqual(PageWorkloads.points(fixture), [{ x: 30, y: 115, rgb: [233, 30, 99] }, { x: 1214, y: 115, rgb: [0, 150, 136] }, { x: 30, y: 692, rgb: [255, 193, 7] }]);
  assert.deepEqual(PageWorkloads.points({ ...fixture, innerWidth: 1920, innerHeight: 993 })[2], { x: 30, y: 1052, rgb: [255, 193, 7] });
  for (const extra of [{ dpr: 2 }, { innerHeight: 399 }, { innerHeight: 633.5 }, { innerWidth: 1254 }, { scrollbarWidth: 41 }]) {
    assert.throws(() => PageWorkloads.points({ ...fixture, ...extra }), assert.AssertionError, JSON.stringify(extra));
  }
  // None of them is a row colour of the static page or its background, so no pixel matches before the layout is drawn.
  const rows = new Set(Array.from({ length: 256 }, (_, row) => [32 + row % 16 * 11, 64 + row % 8 * 19, 96 + row % 4 * 37].join()));
  for (const point of PageWorkloads.points(fixture)) assert(!rows.has(point.rgb.join()) && point.rgb.join() !== '238,238,238');
  const source = (name: string) => readFileSync(new URL('../scripts/render-pilot/' + name, import.meta.url), 'utf8');
  const square = (place: string, rgb: readonly number[]) => `${place};width:24px;height:24px;z-index:3;background:rgb(${rgb.join()})`;
  assert(source('page-content.ts').includes(square('left:16px;top:16px', PageWorkloads.MARKER)));
  assert(source('page-content.ts').includes(square('left:1200px;top:16px', PageWorkloads.ANCHORS[0])));
  assert(source('page-content.ts').includes(square('left:16px;bottom:16px', PageWorkloads.ANCHORS[1])));
});

test('keys, counts and deadlines agree between the page, the installer and the controller', () => {
  const source = (name: string) => readFileSync(new URL('../scripts/render-pilot/' + name, import.meta.url), 'utf8');
  const keys = Object.values(PageWorkloads.KEYS);
  assert.deepEqual(keys, ['p', 'o', 'x', 'i']);
  // No key of the default, stock or heavy fixtures.
  assert.deepEqual(keys.filter(key => ['a', 's', 'd', 'u', 'g', ...HeavyWorkloads.WORKLOADS.map(workload => workload.key)].includes(key)), []);
  assert(source('page-fixture.ts').includes(`if (!['p', 'o', 'x', 'i'].includes(event.key) || event.repeat) return;`));
  assert(source('page-fixture.ts').includes(`LOAD_LIMIT = ${PageSummary.REPEATS},`));
  assert(source('page-content.ts').includes('GALLERY = 24, ARTICLE = 12,')); assert.equal(PageSummary.PICTURES, 24 + 12); assert.equal(PageSummary.LOAD_IMAGES, 12);
  // The viewer stops waiting before the page gives up, and the controller outlasts the page's own generation deadline.
  assert(source('page-fixture.ts').includes('PREPARE_DEADLINE_MS = 60000, LOAD_DEADLINE_MS = 30000, IMAGES_DEADLINE_MS = 30000'));
  assert(PageWorkloads.LOAD_TIMEOUT_MS < 30000 && PageWorkloads.PREPARE_WAIT_MS > 60000);
  assert(source('pixel-waiter.ts').includes(`timeoutMs > (key === '${PageWorkloads.KEYS.load}' ? ${PageWorkloads.LOAD_TIMEOUT_MS} : 5000)`));
  // The gallery must finish inside the life of the viewer's batch observer, with the slowest allowed preparation.
  const galleryMs = HeavyWorkloads.SCROLL_LEAD_MS + PageWorkloads.SHOWN_WAIT_MS + HeavyWorkloads.WHEEL_STEPS * 30 + HeavyWorkloads.SCROLL_TAIL_MS + 550;
  assert(source('batch-cadence.ts').includes('EXPIRY_MS = 20000')); assert(galleryMs < 20000 - 2000, String(galleryMs));
  // Same opt-in as the heavy workloads; installed after them, run after them, and returned by the same inspection.
  const ordered = (text: string, ...parts: string[]): boolean => parts.every((part, index) => text.includes(part) && (index === 0 || text.indexOf(parts[index - 1]!) < text.indexOf(part)));
  assert(ordered(source('cdp.ts'), "task.op === 'install' && process.env.BPANE_HEAVY_WORKLOADS === '1'", '${HeavyFixture.install}',
    'for (const install of [PageContent.install, PageFixture.install])', "if (task.op === 'install') await call('Page.bringToFront'"));
  assert.match(source('fixture.ts'), /heavy: state\.heavy, page: state\.page,/);
  assert(ordered(source('benchmark.ts'), 'if (ready.features.heavyWorkloads) {', 'await HeavyWorkloads.run(', 'await PageWorkloads.run(', 'report.nativeDamageTrace = fields('));
  assert.deepEqual(PageWorkloads.report(), { order: ['content', 'load', 'images'], prepareKey: 'p', scope: PageWorkloads.SCOPE,
    load: { name: 'load', key: 'o', dismissKey: 'x', repeats: [], scope: PageWorkloads.LOAD_SCOPE }, images: { name: 'images', key: 'i', scope: PageWorkloads.IMAGES_SCOPE } });
});

test('one run generates the pictures, loads the page five times from the same settled frame, then scrolls the gallery', async context => {
  context.mock.method(console, 'log', () => {}); // The controller prints one progress line per sample.
  const pilot = new FakePilot(), report = await PageWorkloads.run(pilot.page, pilot.rpc, pilot.owner);
  assert.deepEqual(pilot.keys, ['p', 'o', 'x', 'o', 'x', 'o', 'x', 'o', 'x', 'o', 'x', 'i']);
  assert.deepEqual({ ...report.content, checksum: '' }, { phase: 'ready', pictures: 36, width: 640, height: 480, bytes: 36 * 512, checksum: '', generateMs: 0,
    slowestPictureMs: 0, idle: { windowMs: 0, callbacks: 0, timeouts: 0, longestGapMs: 0 } });
  // Every load waits for the same three viewer pixels, for as long as a load may take.
  assert.equal(pilot.armed.length, 5);
  for (const request of pilot.armed) {
    assert.deepEqual({ ...request, token: '' }, { token: '', key: 'o', width: 16, height: 16, timeoutMs: 20000,
      points: [{ x: 28, y: 115, rgb: [233, 30, 99] }, { x: 1212, y: 115, rgb: [0, 150, 136] }, { x: 28, y: 692, rgb: [255, 193, 7] }] });
  }
  const repeats = report.load.repeats;
  assert.deepEqual(repeats.map(entry => [entry.index, entry.temperature, entry.matched, entry.staticFrameRestored, entry.invalid]),
    [0, 1, 2, 3, 4].map(index => [index, index ? 'warm' : 'cold', true, true, []]));
  for (const entry of repeats) {
    assert.equal(entry.latencyMs, 75); assert.equal(entry.page?.markerMs, 32); assert.equal(entry.page?.end, 'dismissed'); assert.equal(entry.page?.nodes, repeats[0]?.page?.nodes);
    assert.deepEqual(entry.delivered, { tileBatches: 3, tileCommandBytes: 50000, imageCommands: 12, cacheHits: 0, cacheMisses: 0, receivedBytes: 50000, elapsedMs: 100 });
    assert.equal(entry.resources?.seconds, .5); assert.equal(entry.oracle?.sha256, repeats[0]?.oracle?.sha256);
  }
  assert.equal(report.load.summary?.cold?.latencyMs, 75); assert.equal(report.load.summary?.warm.length, 4); assert.deepEqual(report.load.summary?.invalid, []);
  const gallery = report.images;
  assert.deepEqual(gallery.producer?.invalid, []); assert.deepEqual(gallery.delivery?.invalid, []);
  assert.deepEqual([gallery.gallery?.columns, gallery.gallery?.elements, gallery.producer?.scroll?.wheels, gallery.producer?.scroll?.restored], [3, 144, 100, true]);
  assert(gallery.gallery && gallery.gallery.decodedMs <= gallery.gallery.paintedMs && gallery.gallery.paintedMs > 0);
  assert(gallery.rates && gallery.rates.producedFramesPerSecond > 0 && gallery.rates.tileBatches === 100);
  assert.equal(gallery.staticFrameRestored, true); assert.equal(gallery.oracle?.sha256, repeats[0]?.oracle?.sha256);
  // Everything is removed and the pictures are given back.
  assert.deepEqual([pilot.remote.body.children.length, pilot.remote.urls.size, pilot.remote.page.content.phase, pilot.remote.scrollY], [0, 0, 'released', 160]);
  assert.deepEqual(JSON.parse(JSON.stringify(report)).order, ['content', 'load', 'images']);
});

test('a load the viewer never saw and a changed static frame fail the run after every record was kept', async context => {
  context.mock.method(console, 'log', () => {});
  const unseen = new FakePilot(), report = PageWorkloads.report();
  unseen.lost.add(2);
  await assert.rejects(PageWorkloads.run(unseen.page, unseen.rpc, unseen.owner, report), /Page loads are not valid samples/);
  assert.deepEqual(report.load.repeats.map(entry => entry.invalid), [[], [], ['viewer-pixel-timeout'], [], []]);
  assert.deepEqual([report.load.repeats[2]?.latencyMs, report.load.repeats[2]?.page?.end, report.load.repeats[2]?.staticFrameRestored], [null, 'dismissed', true]);
  assert.deepEqual(report.load.summary?.invalid, ['repeat-2:viewer-pixel-timeout']);
  assert.deepEqual(report.load.summary?.warm.map(row => row.latencyMs), [75, null, 75, 75]);
  assert(report.images.rates, 'The gallery still ran');

  const changed = new FakePilot(), kept = PageWorkloads.report();
  changed.changedAfter = 2;
  await assert.rejects(PageWorkloads.run(changed.page, changed.rpc, changed.owner, kept), /Page loads are not valid samples/);
  // The second dismissal left another frame; later repeats are compared with the frame before them.
  assert.deepEqual(kept.load.repeats.map(entry => entry.staticFrameRestored), [true, false, true, true, true]);
  assert.deepEqual(kept.load.summary?.invalid, ['repeat-1:static-frame-not-restored']);
  assert.equal(kept.images.staticFrameRestored, true);
});

test('a missing fixture, failed pictures, lost wheel input and a busy page stop the run with the reason', async context => {
  context.mock.method(console, 'log', () => {});
  const absent = new FakePilot(new FakeRemotePage()), report = PageWorkloads.report();
  await assert.rejects(PageWorkloads.run(absent.page, absent.rpc, absent.owner, report), /did not finish publishing its record\. Missing page fixture record: copy page-content\.ts/);
  assert.deepEqual([absent.keys, report.content, report.load.repeats], [['p'], undefined, []]);
  const blind = new FakePilot(); blind.remote.context2d = null;
  await assert.rejects(PageWorkloads.run(blind.page, blind.rpc, blind.owner), /could not generate its pictures/);
  const used = new FakePilot(); await used.remote.key('x');
  await assert.rejects(PageWorkloads.run(used.page, used.rpc, used.owner), /used before its preparation/);
  const busy = new FakePilot(); busy.remote.state.heavy.active = 'scroll';
  await assert.rejects(PageWorkloads.run(busy.page, busy.rpc, busy.owner), /still active/);
  const unfocused = new FakePilot(); unfocused.remote.focused = false;
  await assert.rejects(PageWorkloads.run(unfocused.page, unfocused.rpc, unfocused.owner), /needs the focused fixture/);
  // Without wheel input the gallery's window never opens: the page ends it by its deadline, which is not a sample.
  const still = new FakePilot(), kept = PageWorkloads.report(); still.wheels = false;
  await assert.rejects(PageWorkloads.run(still.page, still.rpc, still.owner, kept), /still active/);
  assert.equal(kept.load.repeats.length, 5); assert.equal(kept.images.rates, undefined);
});
