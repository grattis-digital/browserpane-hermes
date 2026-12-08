# Tile codec lab

An offline study of how many bytes, and how much single-thread time, tile
encodings cost on screenshots. It is a development tool: no image, Compose
file, CI job or test gate builds or runs it, and its numbers describe only the
machine that ran it. The results and what was concluded from them are in
[docs/TILE_ENCODING.md](../../docs/TILE_ENCODING.md).

## What it models

Every screenshot is cut into the 64×64 grid tiles the host uses and encoded as
a whole frame of new content (a page shown or a full refresh). Each method
builds the framed batch bytes the gateway would carry (channel byte, length,
tile command), and every image a method writes is decoded again and compared
with the tile's pixels; a mismatch stops the run.

- `cpu-qoi`: the CPU host's QOI (the `qoi` crate the host pins, with INDEX).
- `gpu-qoi`: an exact model of the Vulkan worker's QOI: 256 lanes of 16
  pixels, RGB, DIFF, LUMA and RUN only, no INDEX, runs that stop at a lane.
- `zstd1-tile`: `BPANE_TILE_CODEC=zstd` on the CPU host: each tile's raw RGBA
  at zstd level 1 through one reused context.
- `cpu-pal*`, `gpu-pal16`: tiles of at most 4 or 16 colours as a palette and
  1/2/4-bit rows, the rest as QOI.
- `paeth`: PNG's Paeth prediction residuals (for an entropy stage only).
- `*-dedup`: a later tile equal to an earlier one in the same batch as a
  cache reference.
- `<method>+<codec>`: zstd 1 and 3, LZ4 block and deflate 1 and 6 over the
  whole batch, as a stage after the tile encoder.
- `cpu-qoi-128`, `cpu-qoi-256`: larger tiles.

`delta` compares two screenshots that differ a little (a hover, a caret, a
progress bar, a button) and prints what the changed tiles cost whole, as an
XOR against the tile the viewer already has, and as only the changed
rectangle inside each tile.

`groups` models the host's compressed tile groups (`BPANE_TILE_GROUP`, the
rules of the host's `tiles/group.rs`) on the CPU host's and the worker's QOI
of each screenshot, three ways: `none`, `all` (every run of draw commands,
`zstd-all`, and `zstd` in CPU mode) and `dense-out` (dense QOI tiles, 1.5
image bytes a pixel or more, sent as they are: `zstd` in the GPU tail). It
prints wire bytes, groups, the raw bytes inside groups (what the viewer
expands), the largest run held before it could leave, and the host time to
decide and compress; every grouped batch is expanded again and compared with
its commands. With a directory it also writes each batch there, and
`group-cost.ts` times the viewer's own `expandTileGroup` and QOI decoder on
them.

Times are the median of seven runs after a warm-up, one thread. Scaling them
to a Raspberry Pi 4 (Cortex-A72) is an assumption, not a measurement.

## Run

```sh
cd scripts/tile-codec-lab
cargo build --release --locked
target/release/tile-codec-lab full shots/*.png > full.jsonl
target/release/tile-codec-lab delta before.png after.png caret > delta.jsonl
python3 summarize.py full.jsonl delta.jsonl
python3 lossy.py shots/*.png            # needs Pillow
mkdir dump && target/release/tile-codec-lab dump shots/page.png dump
node decode-cost.ts dump                # from the repository root: node scripts/tile-codec-lab/decode-cost.ts
mkdir grouped && target/release/tile-codec-lab groups grouped shots/*.png > groups.jsonl
node group-cost.ts grouped > group-cost.jsonl
python3 summarize.py --groups groups.jsonl group-cost.jsonl
```

`summarize.py` groups screenshots by name prefix (`text-…`, `photo-…`,
`mixed-…`, `code-…`, `map-…`). `decode-cost.ts` and `group-cost.ts` need the
generated `upstream/` snapshot (they time the viewer's own decoders) and the
bundle's `node_modules` (fzstd).

## Screenshots

Screenshots are not committed. The study used PNGs of a disposable headless
browser at a device scale of 1, 1280×720 and 1920×1080, light colour scheme,
scrollbars hidden: public pages of the classes above (an encyclopaedia
article, a link list, a photo gallery, a news front page, a source file in a
light and a dark code viewer, a street map), each at the top and after one or
two scrolls of 90 % of the viewport, plus the render pilot's synthetic
article and gallery (`scripts/render-pilot/page-content.ts`), which anyone
can reproduce exactly. Public pages change; take new screenshots rather than
expecting the same numbers. Never use a live browser profile or private
content for this.
