import assert from 'node:assert/strict';
import test from 'node:test';
import { VideoReportLines } from '../scripts/video-report-lines.ts';

const VIEWER = 'viewer video: client=7 reason=interval ms=10003 gatewayMs=10004 queued=300 refused=0 reliable=4 wire=300 lostPackets=6 '
  + 'congestionEvents=1 rttMs=40 cwnd=12000 datagrams=298 datagramBytes=901234 units=301 incomplete=0 duplicates=0 '
  + 'beforeKeyframe=0 late=0 lost=2 backlog=0 decodeErrors=0 submitted=299 decoded=299 committed=297 superseded=2 rejected=0 '
  + 'overlayClears=0 maxCommitGapMs=67 commitGaps55=3 commitGaps105=0 maxArrivalGapMs=58 arrivalGaps55=1 arrivalGaps105=0 maxDecodeMs=12';
const PAGE = 'page video: samples=738 frames=1498 dropped=2 presented=1490 mediaMs=59920 playMs=59980';

test('video report lines are found in a coloured, prefixed container log', () => {
  const log = `1970-01-01T00:00:00.000000Z \u001b[33m WARN\u001b[0m \u001b[2mbpane_video_stats\u001b[0m\u001b[2m:\u001b[0m ${VIEWER}\r\n`
    + 'unrelated line mentioning video\n'
    + `1970-01-01T00:01:00.000000Z  WARN bpane_video_stats: ${PAGE}\n`;
  assert.deepEqual(VideoReportLines.find(log, 'viewer video: '), [VIEWER]);
  assert.deepEqual(VideoReportLines.find(log, 'page video: '), [PAGE]);
});

test('a viewer line gives every number by key and the reason as a flag', () => {
  const line = VideoReportLines.viewer(VIEWER);
  assert.deepEqual(Object.keys(line), [...VideoReportLines.VIEWER_KEYS]);
  assert.equal(line.reason, 0);
  assert.equal(line.queued, 300);
  assert.equal(line.datagrams, 298);
  assert.equal(line.maxDecodeMs, 12);
  assert.equal(VideoReportLines.viewer(VIEWER.replace('reason=interval', 'reason=hidden')).reason, 1);
});

test('a page line gives its numbers, and -1 for a presented count the browser lacks', () => {
  assert.deepEqual(VideoReportLines.page(PAGE), { samples: 738, frames: 1498, dropped: 2, presented: 1490, mediaMs: 59920, playMs: 59980 });
  assert.equal(VideoReportLines.page(PAGE.replace('presented=1490', 'presented=na')).presented, -1);
});

test('a line of another shape is refused, not read as zeros', () => {
  for (const bad of [
    VIEWER.replace('reason=interval', 'reason=other'),
    VIEWER.replace('queued=300', 'queued=-3'),
    VIEWER.replace('queued=300', 'queued=3e2'),
    VIEWER.replace('queued=300', 'queued='),
    VIEWER.replace(' refused=0', ''),
    VIEWER.replace('lost=2', 'lost=2=3'),
    VIEWER + ' extra=1',
    VIEWER.replace('datagrams=298 datagramBytes=901234', 'datagramBytes=901234 datagrams=298'),
    'viewer video:',
    PAGE,
  ]) assert.throws(() => VideoReportLines.viewer(bad), bad);
  for (const bad of [PAGE.replace('frames=1498', 'frames=na'), PAGE.replace(' playMs=59980', ''), VIEWER]) {
    assert.throws(() => VideoReportLines.page(bad), bad);
  }
});
