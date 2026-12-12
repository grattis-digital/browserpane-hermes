import test from 'node:test';
import assert from 'node:assert/strict';
import { BEHIND_AFTER_MS, TAKEN_RETRY_MS, ViewerStatus } from '../client/viewer-status.ts';

test('a connected viewer without a picture says what it waits for', () => {
  assert.deepEqual(ViewerStatus.of({ batches: 0, overdueMs: 0, wokeMs: 0 }),
    { text: 'Connected · receiving the picture…', busy: true });
  assert.deepEqual(ViewerStatus.of({ batches: 0, overdueMs: 9000, wokeMs: 180 }),
    { text: 'Connected · waking the browser…', busy: true });
});

test('with a picture and answered pings it is ready, also after a wake', () => {
  for (const wokeMs of [0, 240]) {
    assert.deepEqual(ViewerStatus.of({ batches: 3, overdueMs: 0, wokeMs }), { text: ViewerStatus.READY, busy: false });
    assert.deepEqual(ViewerStatus.of({ batches: 3, overdueMs: BEHIND_AFTER_MS - 1, wokeMs }), { text: ViewerStatus.READY, busy: false });
  }
});

test('an overdue answer says how far behind the picture is', () => {
  const text = (overdueMs: number) => ViewerStatus.of({ batches: 1, overdueMs, wokeMs: 0 });
  assert.deepEqual(text(BEHIND_AFTER_MS), { text: 'Connected · picture 1.5 s behind…', busy: true });
  assert.equal(text(2000).text, 'Connected · picture 2 s behind…');
  assert.equal(text(8449).text, 'Connected · picture 8.4 s behind…');
  assert.equal(text(12_600).text, 'Connected · picture 13 s behind…');
  assert.equal(text(3_600_000).text, 'Connected · picture 99 s behind…');
});

test('every text starts with the word the checks wait for and fits the status line', () => {
  for (const input of [{ batches: 0, overdueMs: 0, wokeMs: 0 }, { batches: 0, overdueMs: 0, wokeMs: 1 },
    { batches: 1, overdueMs: 0, wokeMs: 0 }, { batches: 1, overdueMs: 9_949, wokeMs: 0 }, { batches: 1, overdueMs: 1e9, wokeMs: 0 }]) {
    const { text } = ViewerStatus.of(input);
    assert(text.startsWith('Connected'), text);
    assert(text.length <= 36, text);
  }
});

test('a viewer told that another one is connected says so, and only on a positive count', () => {
  for (const count of [1, 2, 10]) assert(ViewerStatus.taken(count));
  for (const absent of [undefined, null, 0, -1, '1', true, {}, Number.NaN]) assert(!ViewerStatus.taken(absent), String(absent));
  // Not "Connected…": checks and people take that word for a live session.
  assert(!ViewerStatus.TAKEN.startsWith('Connected'));
  assert(ViewerStatus.TAKEN.length <= 36, ViewerStatus.TAKEN);
  assert.match(ViewerStatus.TAKEN_HINT, /one viewer at a time/);
  assert(TAKEN_RETRY_MS >= 2000 && TAKEN_RETRY_MS <= 30000, 'Asks again soon, without flooding the server');
});
