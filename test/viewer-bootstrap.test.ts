import test from 'node:test';
import assert from 'node:assert/strict';
import { ViewerBootstrap, type ViewerBootstrapPorts } from '../server/viewer-bootstrap.ts';

/** Ports that record what a bootstrap asked for, in order. */
function ports(singleViewer: boolean, viewers: number | undefined, wokeMs?: number) {
  const calls: string[] = [];
  const made: ViewerBootstrapPorts = {
    singleViewer,
    connectedViewers: async () => { calls.push('viewers?'); return viewers; },
    ticket: async () => { calls.push('ticket'); return { gatewayUrl: 'https://viewer.test:4433/', certHashUrl: '/browser/cert-hash', connectTicket: 't' }; },
    ...(wokeMs === undefined ? {} : { wake: async () => { calls.push('wake'); return wokeMs; } }),
  };
  return { made, calls };
}
const ticket = { gatewayUrl: 'https://viewer.test:4433/', certHashUrl: '/browser/cert-hash', connectTicket: 't' };

test('where one viewer is admitted and one is connected, the next is told so: no wake and no ticket', async () => {
  const taken = ports(true, 1, 140);
  assert.deepEqual(await ViewerBootstrap.answer(taken.made), { otherViewers: 1 });
  assert.deepEqual(taken.calls, ['viewers?'], 'A tab that keeps asking must not keep the browser awake');
});

test('a free place, or a count the gateway cannot give, wakes the browser and issues a ticket', async () => {
  for (const viewers of [0, undefined]) {
    const free = ports(true, viewers, 140);
    assert.deepEqual(await ViewerBootstrap.answer(free.made), { ...ticket, wokeMs: 140 });
    assert.deepEqual(free.calls, ['viewers?', 'wake', 'ticket'], 'Awake before the viewer connects');
  }
});

test('where several viewers are admitted nobody is counted, and without idle suspend nothing is woken', async () => {
  const several = ports(false, 3);
  assert.deepEqual(await ViewerBootstrap.answer(several.made), { ...ticket, wokeMs: 0 });
  assert.deepEqual(several.calls, ['ticket']);
});
