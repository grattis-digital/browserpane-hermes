// SPDX-License-Identifier: AGPL-3.0-only
// What a batch costs the viewer as the host's tile group settings send it.
// Reads the batches `tile-codec-lab groups` wrote (`<name>.<cpu|gpu>.<none|
// all|dense-out>.bin`) and times in this Node process, with the viewer's own
// code from the generated upstream snapshot: expandTileGroup (fzstd) over
// every group, and decodeQoi over every QOI tile, grouped or not. Each group
// is checked to expand to commands. Prints one JSON object per batch for
// `summarize.py --groups`. Not a gate; numbers are for this machine only.
//
//   node scripts/tile-codec-lab/group-cost.ts <dir> > group-cost.jsonl
import { readdirSync, readFileSync } from 'node:fs';
import { join } from 'node:path';

// Loaded at run time so the bundle's type check does not reach into upstream/.
const viewer = (path: string) => new URL(`../../upstream/code/web/bpane-client/js/${path}`, import.meta.url).href;
const { decodeQoi } = await import(viewer('qoi.ts')) as {
  decodeQoi: (data: Uint8Array) => { pixels: Uint8ClampedArray } | null;
};
const { expandTileGroup, isTileGroup, UNDRAWABLE_TILE_COMMAND } = await import(viewer('render/tile-group.ts')) as {
  expandTileGroup: (payload: Uint8Array) => Uint8Array[];
  isTileGroup: (payload: Uint8Array) => boolean;
  UNDRAWABLE_TILE_COMMAND: Uint8Array;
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

const dir = process.argv[2];
if (!dir) throw new Error('usage: node scripts/tile-codec-lab/group-cost.ts <dir>');
for (const file of readdirSync(dir).filter((name) => name.endsWith('.bin')).sort()) {
  const match = /^(.*)\.(cpu|gpu)\.(none|all|dense-out)\.bin$/.exec(file);
  if (!match) continue;
  const [, name, kind, policy] = match;
  const stream = new Uint8Array(readFileSync(join(dir, file)));
  const frames = commands(stream);
  const groups = frames.filter(isTileGroup);
  const members = frames.flatMap((frame) => (isTileGroup(frame) ? expandTileGroup(frame) : [frame]));
  if (members.includes(UNDRAWABLE_TILE_COMMAND)) throw new Error(`${file}: a group does not expand`);
  const qoi = members.filter((command) => command[0] === 0x04).map((command) => command.subarray(17));
  const expandMs = groups.length ? medianMs(() => { for (const group of groups) expandTileGroup(group); }) : 0;
  const qoiMs = medianMs(() => {
    for (const data of qoi) if (!decodeQoi(data)) throw new Error(`${file}: undecodable tile`);
  });
  console.log(JSON.stringify({ name, kind, policy, bytes: stream.length, groups: groups.length, expand_ms: expandMs, qoi_ms: qoiMs }));
}
