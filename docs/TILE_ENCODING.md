# Tile encoding: measurements, compressed tile groups and a progressive design

Changed screen content leaves the host as 64×64 lossless tiles: a flat colour
(Fill), a reference to a tile the viewer has cached (CacheHit), a scroll copy,
or an image (QOI, or raw RGBA in zstd with `BPANE_TILE_CODEC=zstd`). This
document records an offline study of what those images cost, the opt-in
compressed tile groups that came out of it (patch `0048`), and the designs and
ideas that were measured but not built.

Nothing here is a claim about frame rate, latency or bandwidth on a Raspberry
Pi. The numbers are bytes, which do not depend on the machine, and
single-thread times on one development machine, which do.

## Compressed tile groups (`BPANE_TILE_GROUP=zstd`)

Off by default. With it the host sends each run of consecutive draw commands
of a batch (Fill, CacheHit, QOI, Zstd) as one group command (tag `0x0F`): a
zstd frame, level 1, of the commands, each with a 32-bit length. Everything
that changes how later commands apply (grid, draw mode, offset, scroll copy,
video region, batch end) stays outside, in place. A group stands for exactly
its commands at its own place in the stream, so every tile is the same bytes
as without the setting and decodes to the same pixels. A run is sent as it was
when it is shorter than 512 bytes, has a single command, or does not get
smaller.

| Where | What it does |
| --- | --- |
| Host, CPU mode | Groups each batch on the capture thread before it is queued (`tiles/group.rs`, `tile_loop/emit.rs`). |
| Host, GPU mode | Holds the Vulkan worker's packet from its first frame to its batch end and groups it on a blocking thread (`gpu_tail.rs`). The worker, its four stage lists and their bytes are unchanged. |
| Gateway | Passes groups to a viewer that offered them and expands them for every other viewer, checking each expanded command as if the host had sent it alone. A group that does not expand closes that viewer's connection (it reconnects for a snapshot), as any malformed frame does. |
| Viewer | Offers groups on its connect URL (`tile_group=zstd`) and expands them with its existing zstd decoder (fzstd) into the commands it already handles, when the group arrives; their QOI and Zstd tiles are then decoded ahead like any other (patch `0043`). A group that does not expand becomes one undrawable QOI tile, which takes the existing recovery for a bad tile: the batch is not acknowledged and a snapshot is requested. |

The offer is a query parameter, like the recorder role, because the bundle's
viewer does not send the protocol-v1 hello; a viewer that negotiates v1 is
always given expanded commands. An older viewer never sees a group, and an
older gateway does not know the tag and closes the connection, so host,
gateway and viewer of `0048` travel together (they are one image).

Bounds: at most 4096 commands and 16 MiB decompressed per group; the declared
length must be at least five bytes per command and match the zstd frame's own
content size before the viewer allocates; members may only be the four draw
commands (no nested group). The host is trusted; these bounds keep a corrupt
frame from costing more than one snapshot.

### What it is worth, measured offline

Full 1920×1080 frames of new content, mean framed kilobytes (1000 bytes) per
frame by content class (5 text, 5 photo, 4 mixed, 4 code screenshots and 1
map; see the study below), and relative to the CPU host's QOI:

| Encoding | text | photo | mixed | code | map |
| --- | ---: | ---: | ---: | ---: | ---: |
| CPU QOI (`BPANE_TILE_CODEC=qoi`) | 435 (1.00) | 1593 (1.00) | 860 (1.00) | 325 (1.00) | 2608 (1.00) |
| CPU zstd tiles (`BPANE_TILE_CODEC=zstd`, the bundle's setting) | 389 (0.89) | 2087 (1.31) | 906 (1.05) | 275 (0.85) | 2409 (0.92) |
| CPU zstd tiles + groups | 388 (0.89) | 2084 (1.31) | 904 (1.05) | 263 (0.81) | 2409 (0.92) |
| **CPU QOI + groups** | **234 (0.54)** | **1344 (0.84)** | **627 (0.73)** | **107 (0.33)** | **2189 (0.84)** |
| GPU QOI (Vulkan worker) | 770 (1.77) | 1792 (1.12) | 1136 (1.32) | 556 (1.71) | 4338 (1.66) |
| **GPU QOI + groups** | **202 (0.46)** | **1330 (0.83)** | **615 (0.72)** | **96 (0.30)** | **2770 (1.06)** |

- In GPU mode groups take the text and code frames from 1.7 times the CPU
  host's QOI to half of it or less: the worker's QOI has no colour index and
  ends every run at the end of its 16-pixel lane, and those are exactly the
  repetitions a general-purpose compressor finds again.
- In CPU mode groups gain almost nothing over the bundle's zstd tiles
  (compressed data does not compress again). Over QOI tiles they gain a sixth
  (photographs) to two thirds (code). **CPU QOI with groups is 0.25 to 0.73
  of the bytes of the bundle's zstd tiles on every screenshot of the study,
  at both sizes, but the map (0.90 and 0.91)**, and cheaper on both ends
  (next tables). The bundle's `BPANE_TILE_CODEC=zstd` is unchanged;
  switching to `BPANE_TILE_CODEC=qoi` with `BPANE_TILE_GROUP=zstd` is the
  candidate a hardware run should compare against it.

Host time per full 1920×1080 frame, mean over the same screenshots, one core
of an Apple M4 Pro (ms):

| Host stage | ms |
| --- | ---: |
| CPU QOI, all tiles | 2.94 |
| CPU zstd tiles, all tiles (one reused context) | 6.09 |
| Group of CPU QOI tiles, zstd 1 | 0.97 |
| Group of GPU QOI tiles, zstd 1 | 1.52 |
| Group of CPU zstd tiles, zstd 1 | 0.38 |

The screenshots that cost most: the synthetic gallery 2.5 ms and the map
2.9 ms for a CPU QOI group, 6.8 ms for the map's GPU QOI group. A Cortex-A72
core is assumed to be four to eight times slower at this kind of byte
processing; that is an assumption, not a measurement, and a hardware run has
to replace it. In GPU mode the grouping is CPU work the worker did not do
before; in CPU mode QOI plus a group took about two thirds of the time of
zstd tiles (3.9 against 6.1 ms).

Viewer time per full 1920×1080 frame, the viewer's own decoders (the QOI
word decoder of patch `0042` and fzstd) in Node 26 on the same machine, one
batch each, median of nine runs (`decode-cost.ts`; repeated runs differed by
up to about 15 %; a browser's JavaScript engine is the same kind, not the
same numbers):

| Page | zstd tiles kB / fzstd ms | QOI kB / decode ms | group kB / expand ms | QOI + group ms |
| --- | ---: | ---: | ---: | ---: |
| text (encyclopaedia), CPU | 444 / 58.9 | 503 / 2.2 | 269 / 6.6 | 8.8 |
| text (encyclopaedia), GPU | — | 898 / 2.1 | 232 / 10.0 | 12.1 |
| code (dark editor), CPU | 569 / 57.3 | 710 / 2.4 | 143 / 7.0 | 9.4 |
| photo (gallery page), CPU | 1484 / 61.2 | 1112 / 3.3 | 962 / 17.2 | 20.5 |
| synthetic article, CPU | 2223 / 100.6 | 2133 / 8.1 | 1592 / 31.4 | 39.5 |
| synthetic article, GPU | — | 2585 / 7.0 | 1579 / 35.9 | 42.8 |
| map, GPU | — | 4338 / 10.5 | 2769 / 60.4 | 70.9 |

fzstd is a JavaScript decoder and slow per byte: expanding a group took
about 3 to 6 times as long as decoding its QOI tiles. The viewer decodes QOI
and Zstd tiles ahead, while their batch arrives (patch `0043`); a group is
expanded when it arrives, on the stream-reading path, which stays the cost to
watch. Against the bundle's zstd tiles, which run every pixel of every tile
through fzstd, QOI with groups cost the viewer 0.15 to 0.52 of the time on
the CPU-mode batches (text and code lowest, the map and the gallery about
half). Against plain QOI
(the GPU mode, or CPU mode with `BPANE_TILE_CODEC=qoi`) groups add viewer time
to save bytes, so they pay where the link limits (Wi-Fi, a remote link) and
not where the viewer device does. Measured
alternatives for a later codec byte: a JavaScript LZ4 block decoder took 0.3
to 22 ms on the same batches (LZ4 is 1.3 to 4.2 times larger than zstd on text
and code), and a native inflate 1 to 10 ms (deflate at level 1 is as small
as zstd or smaller except on the code page, 384 against 143 kB, where
repeats lie further apart than its 32 KiB window; browsers expose it only as
an asynchronous stream, and a level 1 deflate cost the host three to four
times zstd's time).

Groups were not measured on small changes: a run of commands of 512 bytes or
more is grouped, a smaller one is sent as it was.

### What a hardware run should compare

Per mode, on the same synthetic workload (`scripts/render-pilot`): the
viewer's `tileCommandBytes` (wire bytes of tile commands; a group counts as
its compressed size), host CPU of the capture thread or the GPU tail task,
the viewer's main-thread time per batch, and time from change to display.
In CPU mode compare three settings: the bundle's
`BPANE_TILE_CODEC=zstd`; `BPANE_TILE_CODEC=qoi`; `BPANE_TILE_CODEC=qoi` with
`BPANE_TILE_GROUP=zstd`. In GPU mode compare with and without groups. Do
both on a fast wired link and on a constrained one; the expected outcome
differs between them.

### First hardware comparison

One Raspberry Pi 4 on a wired LAN, the viewer a fast laptop, 1920×1080, the
render pilot's heavy and page workloads with its `tileCodec` and `tileGroup`
options, a fresh profile per run. Two runs per setting unless stated; one
device and one link, so these are observations, not a general result. A
constrained link was not measured.

CPU mode, delivered tile batches per second (higher is better):

| Setting | layers | canvas | repaint | scroll | photo gallery scroll |
| --- | --- | --- | --- | --- | --- |
| `zstd` tiles (bundle default), three runs | 9.8–11.5 | 4.4–7.6 | 3.3–6.3 | 12.5–16.1 | 12.1–13.1 |
| `qoi` with groups | 11.3, 11.7 | 11.2, 11.2 | 7.0, 7.6 | 16.8, 17.5 | 16.3, 16.4 |

- Bytes per batch with QOI and groups were 0.70–0.84 of the zstd tiles' on
  layers, canvas and scroll and about equal on repaint. The page of 36
  pictures took 1559 KiB instead of 2204 KiB the first time and 66 KiB instead
  of 91 KiB on a repeat.
- Time from key press to the readable page was the same: 0.73 s against
  0.74–0.91 s the first time, 0.45–0.52 s against 0.46–0.62 s on a repeat.
  So was key press to a small change (p50 42–44 ms against 40–48 ms).
- Plain `qoi` without groups did not finish either of its two runs: the viewer
  was reconnected during or right after the canvas workload, in which the one
  completed pass delivered 10.9 batches per second at about 17 MiB/s. The
  cause was not examined. It fits a viewer queue that fills, which CPU mode
  has no acknowledgement to prevent.

GPU mode (paced, window two, tile history on), without and with groups:

| | layers | canvas | repaint | scroll | photo gallery scroll |
| --- | --- | --- | --- | --- | --- |
| Batches/s without | 16.1, 15.9 | 7.8, 8.0 | 7.0, 6.9 | 15.2, 16.2 | 16.4, 14.8 |
| Batches/s with groups | 17.0, 16.7 | 7.6, 7.7 | 7.2, 7.2 | 16.6, 15.8 | 11.8, 11.7 |
| KiB/s without | 8599, 8487 | 12274, 12469 | 14008, 13857 | 8371, 7944 | 11042, 11644 |
| KiB/s with groups | 4773, 4681 | 5996, 5983 | 7596, 7594 | 3542, 3613 | 8026, 5595 |

- Bytes per batch fell to 0.39–0.53 on the four synthetic workloads at an
  unchanged update rate. The first show of the picture page took 1436 and
  1540 KiB instead of 2431 KiB; the time to show it did not change.
- The photo gallery lost about a quarter of its update rate with groups, and
  one of the two runs took 1.03 s instead of 0.55–0.60 s to present the
  gallery. Photographs gain least from the entropy stage and pay its time on
  the host and in the viewer's JavaScript decoder. A group that skips itself
  when a sample of its run does not compress is the obvious refinement; it
  is not built.

What this supports: in CPU mode, QOI with groups was at least as fast as the
bundle's zstd tiles in every cell and clearly faster on full-canvas change,
with fewer bytes. In GPU mode groups halve the bytes of text-like change on
a link that did not need it and cost update rate on photographs, so there
they remain a setting for a constrained link, which is still unmeasured.
The default is unchanged.

## The study

`scripts/tile-codec-lab` (not shipped; see its README) cuts screenshots into
64×64 tiles and builds, for each method, the framed batch bytes a full frame
of new content would cost, decoding every image again and comparing it with
the tile's pixels. The screenshots were 19 at 1920×1080 and 19 at 1280×720 of
public pages (encyclopaedia article, link list, photo gallery, news front
page, source file, street map) and the render pilot's synthetic article and
gallery and a synthetic dark code editor, made in a disposable headless
browser. Small changes are pairs of screenshots: a link hover on the
encyclopaedia page, and a caret, a progress bar and a button hover on a
synthetic form. The synthetic screenshots come
from `scripts/tile-codec-lab/capture.ts`; fonts and image decoding make them
differ slightly between machines (the article reproduced byte for byte here,
the gallery within 1 %, the code page depends on the monospace font).

What 64×64 tiles of a 1920×1080 frame are, mean per frame (510 tiles):

| Class | flat | 2 colours | 3–4 | 5–16 | 17–256 | over 256 | equal to an earlier tile of the frame |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| text | 213 | 43 | 7 | 8 | 229 | 9 | 39 |
| photo | 143 | 36 | 20 | 5 | 77 | 229 | 41 |
| mixed | 149 | 50 | 9 | 9 | 172 | 122 | 41 |
| code | 240 | 28 | 28 | 6 | 198 | 10 | 46 |
| map | 1 | 0 | 0 | 1 | 437 | 71 | 0 |

More 1920×1080 results, framed kB and relative to CPU QOI:

| Encoding | text | photo | mixed | code | map |
| --- | ---: | ---: | ---: | ---: | ---: |
| CPU QOI + zstd 3 over the batch | 178 (0.41) | 1300 (0.82) | 576 (0.67) | 86 (0.27) | 1904 (0.73) |
| CPU QOI + LZ4 over the batch | 302 (0.70) | 1540 (0.97) | 703 (0.82) | 207 (0.64) | 2411 (0.92) |
| CPU QOI + deflate 1 / 6 | 252 / 190 | 1327 / 1291 | 605 / 552 | 182 / 151 | 1843 / 1689 |
| Palette for tiles of ≤ 16 colours, else QOI | 469 (1.08) | 1628 (1.02) | 901 (1.05) | 371 (1.14) | 2610 (1.00) |
| GPU QOI with equal tiles of a batch as references | 751 (1.73) | 1766 (1.11) | 1123 (1.31) | 535 (1.65) | 4338 (1.66) |
| Paeth prediction + zstd 1 | 257 (0.59) | 1376 (0.86) | 705 (0.82) | 161 (0.50) | 3626 (1.39) |
| CPU QOI, 128×128 / 256×256 tiles | 419 / 420 | 1578 / 1577 | 853 / 856 | 316 / 317 | 2693 / 2800 |

Host times on the study machine for the other batch stages, 1920×1080 means
(ms, compress / decompress): zstd 3 2.35 / 0.70, LZ4 0.66 / 0.11, deflate 1
3.76 / 2.64, deflate 6 17.1 / 2.7 over CPU QOI. Zstd 3 saves another 3 %
(photographs) to 24 % (text) over zstd 1 for two to two and a half times
the host time; level 1 was chosen because the Pi's CPU is the scarcer
resource.

Small changes, framed bytes of the batch (the form's changes are the same
at both sizes):

| Change | tiles | CPU QOI | GPU QOI | XOR with the shown tile, CPU QOI | XOR, zstd 1 | changed rectangle only, CPU QOI |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| caret | 10 | 5858 | 11875 | 1436 | 804 | 2488 |
| progress bar | 1 | 1283 | 2355 | 192 | 133 | 106 |
| button | 6 | 5953 | 11339 | 1932 | 1525 | 1730 |
| link hover, 1280×720 | 63 | 125422 | 188642 | 117020 | 98863 | 113433 |

Lossy previews of tiles with more than 256 colours (JPEG through
libjpeg-turbo, 4:2:0, `lossy.py`), against their lossless QOI:

| Screenshot | such tiles | their QOI kB | JPEG q75 per tile kB | q85 per tile kB | whole-frame JPEG q75 kB |
| --- | ---: | ---: | ---: | ---: | ---: |
| synthetic article 1280×720 | 173 | 921 | 277 | 324 | 197 |
| synthetic gallery 1280×720 | 217 | 1490 | 275 | 324 | 136 |
| photo gallery page 1280×720 | 96 | 459 | 123 | 142 | 90 |
| synthetic article 1920×1080 | 349 | 1730 | 597 | 695 | 460 |
| synthetic gallery 1920×1080 | 441 | 2933 | 549 | 646 | 267 |

## Findings, ranked

| # | Finding | Where | Effect (study) | Status |
| --- | --- | --- | --- | --- |
| 1 | No entropy stage across tiles: QOI leaves repeated glyphs, edges and backgrounds of different tiles uncompressed | host emit / GPU tail, viewer | groups: 0.30–0.54 of CPU QOI on text and code, 0.83 on photos | done, opt-in (`0048`) |
| 2 | The bundle's CPU codec, zstd per tile, is larger than QOI on photos (1.31) and costs 2× QOI on the host and about 10× QOI decode in the viewer | `runtime/host-runtime.env`, `tiles/emitter.rs` | QOI + groups 0.25–0.73 of its bytes (map 0.90), two thirds of its host time, 0.15–0.52 of its viewer time | measured; default unchanged, hardware comparison proposed |
| 3 | GPU QOI is 1.7× CPU QOI on text and code: no INDEX, runs end at the 16-pixel lane | `tail-qoi.comp` | groups recover it (0.30–0.46); fixing QOI itself would need cross-lane state | superseded by 1 |
| 4 | Tiles over 256 colours carry most of the bytes of photo pages (over four fifths on the synthetic article and gallery) and stay lossless while they move | both | lossy preview 0.18–0.35 of their QOI bytes | designed (below) |
| 5 | A small change resends whole tiles | both | changed rectangle or XOR: 2.4–12× fewer bytes for a caret, a progress bar or a button, 1.1–1.3× for a link hover | idea (below) |
| 6 | Equal tiles within one batch are each encoded (GPU; the CPU host references them) | GPU classify | 1–4 % of GPU bytes; nothing after groups | rejected |
| 7 | 44 bytes of framing and headers per QOI tile (frame 5, command 17, QOI header 14 and end 8) | wire format | about 13 KB of a full 1920×1080 frame; groups compress most of it | superseded by 1 |
| 8 | Palette or 1–2 bit encodings for few-colour tiles | — | 1.00–1.14 of QOI: QOI's runs and index already cover them | rejected |
| 9 | Larger tiles | — | 0.95–1.07 of QOI | rejected |
| 10 | Prediction (Paeth) before zstd | — | worse than QOI before zstd on every class | rejected |
| 11 | The host's photo predicate (`is_photo_like_tile`) flags 97 % of QOI bytes on text pages: unusable to choose a lossy encoding | `video_classify` | a colour count over 256 separates them (9 tiles on text, 229 on photo pages) | input to 4 |
| 12 | The GPU tail decodes every worker frame on the host only to track it (`GpuOutput`), a copy per command | `gpu_tail.rs` | not measured | idea |
| 13 | Tile history keeps only tiles 250 ms old and finds them only on the 64-pixel grid | `history.rs` | needs time series and scroll traces; not measurable from screenshots | open (see the history limits in [GPU_CACHE_ENCODING.md](GPU_CACHE_ENCODING.md#limits)) |
| 14 | The CPU host's content cache trusts a 64-bit hash for a cache reference; the GPU worker compares every pixel first | `tiles/emitter.rs` | a difference in guarantee, not in bytes | reported, unchanged |

## How mature systems compare

- **Entropy coding across the stream** (VNC ZRLE and Tight keep one zlib
  stream per connection; SPICE's GLZ keeps a dictionary of earlier images).
  That is finding 1. The tile groups do it within one batch, which needs no
  state across batches and survives the gateway's per-viewer expansion and a
  snapshot unchanged. A zstd stream that continues across batches, reset by
  every snapshot and reconnect, would also find repeats between frames; it
  needs the gateway to keep one decompression context per stream and is the
  natural next step if the hardware run shows groups pay.
- **Text lossless, photographs lossy and then refined to lossless** (Citrix
  Thinwire's build-to-lossless, RemoteFX progressive, Tight's JPEG
  subencoding). That is the progressive design below.
- **Persistent bitmap caches** (RDP). The CPU host's content-addressed cache
  and the GPU worker's tile history already are this.
- Not a fit: NX's protocol-level differential X encoding and RDP's glyph cache
  need a drawing-command stream, and Chromium's output is only pixels here;
  Tight's palette and mono subencodings were measured (finding 8) and QOI
  already covers them.

## Progressive mode (design, opt-in, not built)

Goal: photographs reach the viewer as a small lossy preview while they move,
and become lossless as soon as they are still; text never loses a bit.

- **Opt-in and offered.** A host setting such as `BPANE_TILE_PREVIEW=jpeg`
  (off by default) and a viewer offer `tile_preview=jpeg`. The gateway cannot
  turn a preview back into lossless pixels, so unlike groups it cannot expand
  for a viewer that did not offer it. The host may send previews only while
  every connected viewer offered them: the gateway tells the host the
  intersection of its viewers' offers in a control message, and a viewer that
  joins without the offer triggers a snapshot without previews. GPU mode has
  one viewer, which makes it the simpler first target.
- **Which tiles.** Only tiles with more than 256 colours (finding 11), and
  only when they changed in the last few frames. Fills, cache references,
  scroll copies and every tile with 256 colours or fewer stay exactly as now.
- **Wire.** A new command `Preview { col, row, data }` (JPEG of the tile),
  never cached by the viewer and never named by a cache reference or a scroll
  copy's source. The viewer decodes it with the browser's native image
  decoder.
- **Lossless at rest.** The host records every position that shows a preview.
  Such a position is not "sent": its position and content caches keep no
  entry for it, so any frame in which the tile is unchanged for the refine
  delay (for example 200 ms), and the first frame of any idle period, encodes
  it losslessly. A scroll copy that moves a preview moves the mark with it.
  The invariant is: after the screen has been still for the refine delay plus
  one capture interval, no position shows a preview.
- **Tests.** Host: an emitter state-machine test that a preview position is
  re-sent losslessly after the delay, survives scroll copies and is never
  referenced; viewer: a preview never enters the cache; end to end: the
  existing exact-pixel display oracle, run after the screen has settled, must
  match the source with previews on, and a check that the preview set is
  empty at rest.
- **Cost.** A preview is extra bytes: the lossless tile still follows. What
  is gained is the first picture of moving photographs (0.18–0.35 of their
  lossless bytes, from the table above) and less load while they keep moving.
  A whole-frame JPEG took 1.3 to 6.6 ms on the study machine; per-tile JPEG
  on the Pi needs measuring before anything else.
- **First step.** Count, per batch, tiles over 256 colours and their bytes in
  the host's existing statistics, and measure on hardware what share of real
  sessions' bytes they are. If it is small, the mode is not worth its wire
  command.

## Ideas not built

- **Changed rectangle inside a tile** (finding 5): encode only the bounding
  box of the changed pixels as a QOI image drawn at an offset. It needs a new
  command and no viewer state beyond the canvas; 2.4 to 12 times fewer bytes
  for a caret, a progress bar or a button, little for a hover that repaints
  most of each tile. XOR against the shown tile does as well or better for
  the caret and the button but needs the host to keep the exact pixels the
  viewer shows, which it does (the previous frame), and the viewer to read
  pixels back from its canvas, which WebGL makes expensive.
- **A faster viewer decoder.** fzstd dominates the viewer cost of groups. A
  WebAssembly zstd decoder, or a native `DecompressionStream` once browsers
  ship zstd in it, would remove most of it; an LZ4 codec byte trades bytes
  for viewer time (see above).
- **Cross-batch zstd stream** (see mature systems).
