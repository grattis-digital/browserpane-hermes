import test, { type TestContext } from 'node:test';
import assert from 'node:assert/strict';
import { createConnection } from 'node:net';
import { mkdtempSync, rmSync, statSync } from 'node:fs';
import { join } from 'node:path';
import { setTimeout as delay } from 'node:timers/promises';
import { IdleSuspendServer } from '../server/idle-suspend/socket-server.ts';
import { IdleSuspendClient } from '../server/idle-suspend/client.ts';
import { IdleSuspendProtocol, type WakeReason } from '../server/idle-suspend/protocol.ts';
import type { Lease } from '../server/idle-suspend/controller.ts';

/** A controller stand-in that records requests and lets a test decide when a resume completes. */
class FakeController {
  resting = false;
  holds = 0;
  readonly requests: string[] = [];
  gate: Promise<void> = Promise.resolve();
  status() { return this.resting ? { kind: 'resting' as const } : { kind: 'awake' as const, resumedMs: 0 }; }
  async hold(reason: WakeReason): Promise<Lease> {
    this.requests.push(`hold ${reason}`);
    this.holds += 1;
    await this.gate;
    let released = false;
    return { resumedMs: 4, release: () => { if (!released) { released = true; this.holds -= 1; } } };
  }
  async wake(reason: WakeReason): Promise<number> { this.requests.push(`wake ${reason}`); await this.gate; return 9; }
}

async function served(t: TestContext) {
  // A short directory: Unix socket paths are limited to about a hundred bytes.
  const root = mkdtempSync('/tmp/bph-rest-');
  const path = join(root, 'idle-suspend.sock');
  const controller = new FakeController();
  const server = new IdleSuspendServer(controller, path);
  await server.listen();
  t.after(async () => { await server.close(); rmSync(root, { recursive: true, force: true }); });
  const logs: string[] = [];
  const client = new IdleSuspendClient({ path, timeoutMs: 500, log: line => { logs.push(line); } });
  return { root, path, controller, client, logs };
}
const until = async (predicate: () => boolean): Promise<void> => {
  for (let attempt = 0; attempt < 200 && !predicate(); attempt++) await delay(5);
  assert(predicate(), 'Condition not reached');
};
/** Sends raw bytes and reports what came back before the server closed the connection. */
const raw = (path: string, bytes: string) => new Promise<string>(resolve => {
  const socket = createConnection(path);
  let reply = '';
  socket.setEncoding('utf8');
  socket.on('data', chunk => { reply += chunk; });
  socket.on('error', () => {});
  socket.on('close', () => resolve(reply));
  socket.write(bytes);
});

test('the protocol accepts exactly its requests and replies', () => {
  for (const request of [{ kind: 'status' }, { kind: 'hold', reason: 'tool' }, { kind: 'wake', reason: 'viewer' },
    { kind: 'hold', reason: 'download' }, { kind: 'hold', reason: 'attach' }] as const) {
    assert.deepEqual(IdleSuspendProtocol.parseRequest(IdleSuspendProtocol.request(request).trimEnd()), request);
  }
  for (const line of ['', 'hold', 'hold tool extra', 'hold Tool', 'wake shutdown', 'status ', 'drop tool', 'hold  tool']) {
    assert.equal(IdleSuspendProtocol.parseRequest(line), undefined, line);
  }
  assert.equal(IdleSuspendProtocol.reply({ kind: 'awake', resumedMs: 12.6 }), 'awake 13\n');
  assert.deepEqual(IdleSuspendProtocol.parseReply('awake 13'), { kind: 'awake', resumedMs: 13 });
  assert.deepEqual(IdleSuspendProtocol.parseReply('resting'), { kind: 'resting' });
  for (const line of ['awake', 'awake -1', 'awake 01', 'awake 1e3', 'resting now', 'awake 9999999999']) {
    assert.equal(IdleSuspendProtocol.parseReply(line), undefined, line);
  }
});

test('a hold lasts exactly as long as its client keeps the connection', async t => {
  const { controller, client, path } = await served(t);
  let seen = 0;
  const result = await client.during('tool', async () => { seen = controller.holds; return 'done'; });
  assert.equal(result, 'done');
  assert.equal(seen, 1);
  await until(() => controller.holds === 0);
  const release = await client.hold('download');
  assert.equal(controller.holds, 1);
  release();
  await until(() => controller.holds === 0);
  // Work that fails still releases its hold.
  await assert.rejects(client.during('tool', async () => { throw new Error('synthetic'); }), /synthetic/);
  await until(() => controller.holds === 0);
  // The socket is private to the browser user (the container runs start.sh with umask 077).
  assert.equal(statSync(path).isSocket(), true);
});

test('a client that goes away while the browser wakes does not leave a hold behind', async t => {
  const { controller, path } = await served(t);
  let open!: () => void; // assigned synchronously by the Promise executor
  controller.gate = new Promise(resolve => { open = resolve; });
  const socket = createConnection(path);
  socket.on('error', () => {});
  socket.write('hold tool\n');
  await until(() => controller.requests.length === 1);
  socket.destroy();
  await delay(20);
  open();
  await until(() => controller.holds === 0);
});

test('wake and status are answered and closed', async t => {
  const { controller, client } = await served(t);
  assert.equal(await client.wake('viewer'), 9, 'The time the resume took comes back to the caller');
  assert.deepEqual(controller.requests, ['wake viewer']);
  assert.equal(await client.status(), 'awake');
  controller.resting = true;
  assert.equal(await client.status(), 'resting');
});

test('malformed, oversized or chatty requests are closed without reaching the controller', async t => {
  const { controller, path } = await served(t);
  for (const bytes of ['hold shutdown\n', 'nonsense\n', `${'x'.repeat(80)}`, `hold tool${' '.repeat(70)}\n`, 'status\nstatus\n']) {
    assert.equal(await raw(path, bytes), '', JSON.stringify(bytes));
  }
  assert.deepEqual(controller.requests, []);
  // A hold whose client keeps talking is a protocol error, and ends its hold.
  const socket = createConnection(path);
  socket.on('error', () => {});
  socket.write('hold tool\n');
  await until(() => controller.holds === 1);
  socket.write('more\n');
  await until(() => controller.holds === 0);
});

test('without a controller, or with one that does not answer, the work goes ahead', async t => {
  const root = mkdtempSync('/tmp/bph-rest-');
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const logs: string[] = [];
  const absent = new IdleSuspendClient({ path: join(root, 'none.sock'), timeoutMs: 200, log: line => { logs.push(line); } });
  assert.equal(await absent.during('tool', async () => 'ran'), 'ran');
  assert.equal(await absent.wake('viewer'), 0);
  assert.equal(await absent.status(), undefined);
  assert.deepEqual(logs, [], 'No controller during start-up is not worth a log line');
  const { controller, client, logs: slowLogs } = await served(t);
  controller.gate = new Promise(() => {});
  const started = performance.now();
  assert.equal(await client.during('tool', async () => 'ran'), 'ran');
  assert(performance.now() - started >= 450);
  assert.match(slowLogs.join(), /did not answer within 500 ms; continuing without it/);
});
