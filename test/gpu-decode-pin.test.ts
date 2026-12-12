import test from 'node:test';
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
import { GpuDecodePin } from '../scripts/gpu-decode-pin.ts';

const PINNED = '156.0.8078.129-1~deb12u1+rpt1';
const never = async (): Promise<string[]> => { throw new Error('The index must not be asked'); };

test('the pin file names one chromium release, and the decode image and its check name the same', async () => {
  const pinned = GpuDecodePin.pinned(await readFile(new URL('../runtime/gpu-decode-packages.sha256', import.meta.url), 'utf8'));
  assert.match(pinned, /^\d+\.\d+\.\d+\.\d+-\S+\+rpt\d+$/);
  for (const file of ['../Dockerfile.gpu-decode', '../scripts/check-gpu-decode-package.ts']) {
    assert((await readFile(new URL(file, import.meta.url), 'utf8')).includes(`'1:${pinned}'`), file);
  }
  assert.throws(() => GpuDecodePin.pinned('0'.repeat(64) + '  zenoty_0.2_arm64.deb\n'), /names no chromium/);
});

test('a base image with the pinned release is checked without asking the index', async () => {
  assert.equal(await GpuDecodePin.state('156.0.8078.129-1~deb12u1', PINNED, never), 'check');
  assert.equal(await GpuDecodePin.state('1:156.0.8078.129-1~deb12u1+rpt1', PINNED, never), 'check');
});

test('a base image ahead of the pin waits only while Raspberry Pi has no build of its release', async () => {
  const base = '156.0.8078.149-1~deb12u1';
  // The index of this Debian release still lists the pinned build; another Debian release's build does not count.
  for (const index of [['1:156.0.8078.129-1~deb12u1+rpt1'], ['1:156.0.8078.149-1~deb13u1+rpt1'], []]) {
    assert.equal(await GpuDecodePin.state(base, PINNED, async () => index), 'waiting', index.join());
  }
  for (const index of [['1:156.0.8078.149-1~deb12u1+rpt1'], ['1:156.0.8078.129-1~deb12u1+rpt1', '1:156.0.8078.149-1~deb12u1+rpt2']]) {
    assert.equal(await GpuDecodePin.state(base, PINNED, async () => index), 'update', index.join());
  }
  assert.equal(await GpuDecodePin.state('157.0.8100.3-1~deb12u1', PINNED, async () => []), 'waiting', 'A later milestone is ahead too');
});

test('every other difference goes to the build, whose guard refuses it', async () => {
  // An older base, and the same Chromium in another Debian revision: nothing to wait for.
  assert.equal(await GpuDecodePin.state('156.0.8078.114-1~deb12u1', PINNED, never), 'check');
  assert.equal(await GpuDecodePin.state('156.0.8078.129-1~deb12u2', PINNED, never), 'check');
  await assert.rejects(GpuDecodePin.state('not-a-version', PINNED, never), /Not a Chromium package version/);
});

test('a failing index is a failure, not a wait', async () => {
  await assert.rejects(GpuDecodePin.state('156.0.8078.149-1~deb12u1', PINNED, async () => { throw new Error('synthetic'); }), /synthetic/);
});

test('versions are read from the chromium stanza only', () => {
  const index = ['Package: chromium-common\nVersion: 1:1.0.0.1-1+rpt1\nArchitecture: arm64',
    'Package: chromium\nSource: chromium\nVersion: 1:156.0.8078.129-1~deb12u1+rpt1\nDepends: chromium-common (= 1:9.9.9.9-1)',
    'Package: zenoty\nVersion: 0.2'].join('\n\n');
  assert.deepEqual(GpuDecodePin.published(index), ['1:156.0.8078.129-1~deb12u1+rpt1']);
  assert.equal(GpuDecodePin.release('1:156.0.8078.129-1~deb12u1+rpt1'), '156.0.8078.129-1~deb12u1');
});
