import test from 'node:test';
import assert from 'node:assert/strict';
import { EventEmitter } from 'node:events';
import type { IncomingMessage, ServerResponse } from 'node:http';
import { CompactHttpRequest } from '../server/compact/http-request.ts';

function exchange(method = 'POST') {
  const req = Object.assign(new EventEmitter(), { headers: {}, method, pause() {} });
  const res = Object.assign(new EventEmitter(), { writableFinished: false });
  // The hand-off of these doubles: readBody only listens to the request stream and reads its method and headers.
  const request = new CompactHttpRequest(req as unknown as IncomingMessage, res as unknown as ServerResponse, 60000);
  return { req, request };
}

test('a body read ends by its explicit outcome: complete bodies resolve, every abort reason rejects', async t => {
  const complete = exchange(); t.after(() => complete.request.dispose());
  const body = complete.request.readBody(1000);
  complete.req.emit('data', Buffer.from('{"id":')); complete.req.emit('data', Buffer.from('7}')); complete.req.emit('end');
  assert.deepEqual(await body, { id: 7 });
  for (const reason of [0, '', null, false, new Error('Synthetic abort')]) {
    const aborted = exchange(); t.after(() => aborted.request.dispose());
    const pending = aborted.request.readBody(1000);
    aborted.request.controller.abort(reason);
    await assert.rejects(pending, error => error === reason, `Abort reason ${String(reason)} must reject with that reason`);
    assert.equal(aborted.req.listenerCount('data'), 0);
  }
  const already = exchange('DELETE'); t.after(() => already.request.dispose());
  already.request.controller.abort(0);
  await assert.rejects(already.request.readBody(1000), error => error === 0);
});
