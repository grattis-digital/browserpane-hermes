// Before the decode image is built on a base image: prints `check` when the build and its package check should run,
// `waiting` when the base image's Chromium is ahead of the pinned Raspberry Pi rebuild and Raspberry Pi has not
// published its rebuild of that release yet, and fails when it has and the pins were not updated.
// Usage: node scripts/check-gpu-decode-pin.ts <base image>. Reads the image's package database without a network
// and, only when the releases differ, Raspberry Pi's package index for this Debian release.
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { readFile } from 'node:fs/promises';
import { gunzipSync } from 'node:zlib';
import { GpuDecodePin } from './gpu-decode-pin.ts';

const INDEX = 'https://archive.raspberrypi.com/debian/dists/bookworm/main/binary-arm64/Packages.gz';
const image = process.argv[2];
assert(image, 'Usage: check-gpu-decode-pin.ts <base image>');
const base = execFileSync('docker', ['run', '--rm', '--network', 'none', '--entrypoint', 'dpkg-query', image,
  '-W', '-f=${Version}', 'chromium'], { encoding: 'utf8', timeout: 60000 }).trim();
const pinned = GpuDecodePin.pinned(await readFile(new URL('../runtime/gpu-decode-packages.sha256', import.meta.url), 'utf8'));
const state = await GpuDecodePin.state(base, pinned, async () => {
  const response = await fetch(INDEX, { signal: AbortSignal.timeout(60000) });
  assert(response.ok, `Raspberry Pi's package index answered ${response.status}`);
  const versions = GpuDecodePin.published(gunzipSync(Buffer.from(await response.arrayBuffer())).toString('utf8'));
  assert(versions.length > 0, "Raspberry Pi's package index lists no chromium");
  console.error(`Raspberry Pi publishes chromium ${versions.join(', ')}`);
  return versions;
});
console.error(`Base image chromium ${base}; pinned ${pinned}: ${state}`);
assert.notEqual(state, 'update', `Raspberry Pi has published its build of ${GpuDecodePin.release(base)}: update `
  + 'runtime/gpu-decode-packages.sha256, Dockerfile.gpu-decode and scripts/check-gpu-decode-package.ts');
console.log(state);
