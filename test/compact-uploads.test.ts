import test from 'node:test';
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { constants } from 'node:fs';
import { mkdtemp, open, realpath, rm, symlink, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { setTimeout as delay } from 'node:timers/promises';
import { SharedUploads } from '../server/compact/uploads.ts';

test('a FIFO under the shared directory is refused at once instead of blocking in open()', { skip: process.platform === 'win32' }, async t => {
  const root = await realpath(await mkdtemp(join(tmpdir(), 'bpane-upload-test-'))), pipe = join(root, 'pipe');
  execFileSync('mkfifo', [pipe]);
  t.after(async () => {
    // A reader still blocked in open() would keep this process alive: a writer releases it. Without a reader
    // the non-blocking writer open fails with ENXIO, which is the expected outcome.
    await open(pipe, constants.O_WRONLY | constants.O_NONBLOCK).then(file => file.close(), () => {});
    await rm(root, { recursive: true, force: true });
  });
  const timeout = new AbortController();
  const outcome = await Promise.race([
    new SharedUploads(root).resolve([pipe]).then(() => 'resolved', (error: unknown) => error),
    delay(2000, 'still blocked in open() after 2 s', { signal: timeout.signal }),
  ]);
  timeout.abort();
  assert(outcome instanceof Error && 'code' in outcome, `Expected a typed refusal, got: ${String(outcome)}`);
  assert.equal(outcome.code, 'UPLOAD_LIMIT');
});

test('regular files are still read as owned bytes; symlinks out of the shared directory stay refused', async t => {
  const root = await realpath(await mkdtemp(join(tmpdir(), 'bpane-upload-test-')));
  const outside = await realpath(await mkdtemp(join(tmpdir(), 'bpane-upload-outside-')));
  t.after(() => Promise.all([root, outside].map(directory => rm(directory, { recursive: true, force: true }))));
  await writeFile(join(root, 'report.txt'), 'synthetic upload'); await writeFile(join(outside, 'secret.txt'), 'outside');
  await symlink(join(outside, 'secret.txt'), join(root, 'escape.txt')); await symlink(join(root, 'report.txt'), join(root, 'alias.txt'));
  const uploads = new SharedUploads(root);
  const files = await uploads.resolve([join(root, 'report.txt'), join(root, 'alias.txt')]);
  assert.deepEqual(files.map(file => [file.name, file.buffer.toString()]), [['report.txt', 'synthetic upload'], ['report.txt', 'synthetic upload']]);
  await assert.rejects(uploads.resolve([join(root, 'escape.txt')]), { code: 'UPLOAD_PATH' });
  await assert.rejects(uploads.resolve(['report.txt']), { code: 'UPLOAD_PATH' });
  await assert.rejects(uploads.resolve([root]), { code: 'UPLOAD_LIMIT' });
});
