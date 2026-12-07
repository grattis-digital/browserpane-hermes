// SPDX-License-Identifier: AGPL-3.0-only
// What a tile group costs the viewer, next to what it already spends on QOI.
// Reads batches written by `tile-codec-lab dump`, regroups each batch's draw
// commands the way the host does (zstd level 1 over u32-length-prefixed
// commands), and times in this Node process: the viewer's own decodeQoi over
// every QOI tile, fzstd (the viewer's zstd) over the group, a plain
// JavaScript LZ4 block decoder over the LZ4 block the harness wrote, and
// Node's native raw inflate of a level 1 deflate of the group (a stand-in
// for a browser's native DecompressionStream, which is asynchronous), and
// fzstd over every tile compressed alone as BPANE_TILE_CODEC=zstd does. Not
// a gate; numbers are for this machine only.
//
//   node scripts/tile-codec-lab/decode-cost.ts <dir-with-dump-files>
import { existsSync, readdirSync, readFileSync } from 'node:fs';
import { join } from 'node:path';
import { constants, deflateRawSync, inflateRawSync, zstdCompressSync } from 'node:zlib';

import { decompress } from 'fzstd';

// The viewer's decoder from the generated upstream snapshot, loaded at run
// time so the bundle's type check does not reach into upstream/.
const viewerQoi = new URL('../../upstream/code/web/bpane-client/js/qoi.ts', import.meta.url);
const { decodeQoi } = await import(viewerQoi.href) as {
  decodeQoi: (data: Uint8Array) => { pixels: Uint8ClampedArray } | null;
};

function commands(stream: Uint8Array): Uint8Array[] {
  const view = new DataView(stream.buffer, stream.byteOffset, stream.byteLength);
  const out: Uint8Array[] = [];
  for (let at = 0; at < stream.length;) {
    const length = view.getUint32(at + 1, true);
    out.push(stream.subarray(at + 5, at + 5 + length));
    at += 5 + length;
  }
  return out;
}

function group(members: Uint8Array[]): Uint8Array {
  const raw = new Uint8Array(members.reduce((sum, member) => sum + 4 + member.length, 0));
  const view = new DataView(raw.buffer);
  let at = 0;
  for (const member of members) {
    view.setUint32(at, member.length, true);
    raw.set(member, at + 4);
    at += 4 + member.length;
  }
  return raw;
}

/** LZ4 block format (no frame), as lz4_flex::block writes it. */
function lz4Block(input: Uint8Array, out: Uint8Array): number {
  // A read past the end gives 0; a truncated block then fails the
  // round-trip check below.
  const at = (index: number): number => input[index] ?? 0;
  let i = 0;
  let o = 0;
  while (i < input.length) {
    const token = at(i++);
    let literals = token >> 4;
    if (literals === 15) {
      let byte;
      do { byte = at(i++); literals += byte; } while (byte === 255);
    }
    out.set(input.subarray(i, i + literals), o);
    i += literals;
    o += literals;
    if (i >= input.length) break;
    const offset = at(i) | (at(i + 1) << 8);
    i += 2;
    let match = token & 15;
    if (match === 15) {
      let byte;
      do { byte = at(i++); match += byte; } while (byte === 255);
    }
    match += 4;
    let from = o - offset;
    if (offset >= match) {
      out.copyWithin(o, from, from + match);
      o += match;
    } else {
      for (const end = o + match; o < end;) out[o++] = out[from++] ?? 0;
    }
  }
  return o;
}

function medianMs(run: () => void): number {
  for (let i = 0; i < 3; i++) run();
  const times: number[] = [];
  for (let i = 0; i < 9; i++) {
    const start = process.hrtime.bigint();
    run();
    times.push(Number(process.hrtime.bigint() - start) / 1e6);
  }
  return times.sort((a, b) => a - b)[4] ?? NaN;
}

const same = (a: Uint8Array, b: Uint8Array): boolean => Buffer.compare(Buffer.from(a), Buffer.from(b)) === 0;
const kb = (bytes: number): string => (bytes / 1000).toFixed(0);

const dir = process.argv[2];
if (!dir) throw new Error('usage: node scripts/tile-codec-lab/decode-cost.ts <dir-with-dump-files>');
console.log('| batch | framed KB | zstd1 group KB | lz4 KB | deflate1 KB | zstd tiles KB | decodeQoi ms | fzstd group ms | JS lz4 ms | native inflate ms | fzstd tiles ms |');
console.log('|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|');
for (const name of readdirSync(dir).filter((file) => file.endsWith('.bin')).sort()) {
  const stream = new Uint8Array(readFileSync(join(dir, name)));
  const draws = commands(stream).filter((command) => [0x02, 0x03, 0x04, 0x0C].includes(command[0] ?? 0));
  const qoi = draws.filter((command) => command[0] === 0x04).map((command) => command.subarray(17));
  const raw = group(draws);
  const zstd = new Uint8Array(zstdCompressSync(raw, { params: { [constants.ZSTD_c_compressionLevel]: 1 } }));
  if (!same(decompress(zstd, new Uint8Array(raw.length)), raw)) throw new Error(`${name}: zstd round trip differs`);
  const deflate = new Uint8Array(deflateRawSync(raw, { level: 1 }));
  if (!same(inflateRawSync(deflate), raw)) throw new Error(`${name}: deflate round trip differs`);
  const lz4Path = join(dir, name.replace(/\.bin$/, '.lz4'));
  const lz4 = existsSync(lz4Path) ? new Uint8Array(readFileSync(lz4Path)) : null;
  const scratch = new Uint8Array(stream.length);
  if (lz4 && (lz4Block(lz4, scratch) !== stream.length || !same(scratch, stream))) {
    throw new Error(`${name}: lz4 round trip differs`);
  }
  // BPANE_TILE_CODEC=zstd on the CPU host: each tile's raw RGBA at level 1,
  // decompressed per tile by the viewer's fzstd. Framed as the host frames it.
  const zstdTiles = qoi.map((data) => {
    const decoded = decodeQoi(data);
    if (!decoded) throw new Error(`${name}: undecodable tile`);
    const rgba = new Uint8Array(decoded.pixels.buffer, decoded.pixels.byteOffset, decoded.pixels.byteLength);
    const packed = new Uint8Array(zstdCompressSync(rgba, { params: { [constants.ZSTD_c_compressionLevel]: 1 } }));
    if (!same(decompress(packed, new Uint8Array(rgba.length)), rgba)) throw new Error(`${name}: zstd tile differs`);
    return { packed, size: rgba.length };
  });
  const zstdTileBytes = stream.length + zstdTiles.reduce((sum, tile, index) => sum + tile.packed.length - (qoi[index]?.length ?? 0), 0);
  const qoiMs = medianMs(() => {
    for (const data of qoi) if (!decodeQoi(data)) throw new Error(`${name}: undecodable tile`);
  });
  const zstdMs = medianMs(() => decompress(zstd, new Uint8Array(raw.length)));
  const lz4Ms = lz4 ? medianMs(() => lz4Block(lz4, new Uint8Array(stream.length))) : NaN;
  const inflateMs = medianMs(() => inflateRawSync(deflate));
  const zstdTilesMs = medianMs(() => {
    for (const tile of zstdTiles) decompress(tile.packed, new Uint8Array(tile.size));
  });
  console.log(`| ${name.replace(/\.bin$/, '')} | ${kb(stream.length)} | ${kb(zstd.length)} | ${lz4 ? kb(lz4.length) : '-'} | ${kb(deflate.length)} | ${kb(zstdTileBytes)} | ${qoiMs.toFixed(2)} | ${zstdMs.toFixed(2)} | ${lz4Ms.toFixed(2)} | ${inflateMs.toFixed(2)} | ${zstdTilesMs.toFixed(2)} |`);
}
