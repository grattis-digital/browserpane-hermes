# Tile encoding: measurements, compressed tile groups and a progressive design

Changed screen content leaves the host as 64×64 lossless tiles: a flat colour
(Fill), a reference to a tile the viewer has cached (CacheHit), a scroll copy,
or an image (QOI, or raw RGBA in zstd with `BPANE_TILE_CODEC=zstd`). This
document records an offline study of what those images cost, the opt-in
compressed tile groups that came out of it (patch `0048`), the GPU tail's rule
that sends photographs outside groups (patch `0049`), and the designs and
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
smaller. In GPU mode `zstd` also sends dense QOI tiles (photographs) as they
are, outside groups (patch `0049`, [below](#photographs-in-gpu-mode-dense-tiles-leave-as-they-are));
`BPANE_TILE_GROUP=zstd-all` groups them too, as `0048` did. In CPU mode the
two values are the same.

| Where | What it does |
| --- | --- |
| Host, CPU mode | Groups each batch on the capture thread before it is queued (`tiles/group.rs`, `tile_loop/emit.rs`). |
| Host, GPU mode | Holds a run of the Vulkan worker's draw commands until the command that ends it and groups it on a blocking thread (`gpu_tail.rs`); every other command, and with `zstd` every dense tile, leaves as it arrives, after the run before it. The worker, its four stage lists and their bytes are unchanged. |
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
`BPANE_TILE_GROUP=zstd`. In GPU mode compare `off`, `zstd` and `zstd-all`
(the render pilot's `tileGroup` `false`, `true` and `"all"`). Do both on a
fast wired link and on a constrained one; the expected outcome differs
between them.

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
  the host and in the viewer's JavaScript decoder. Patch `0049` sends them
  outside groups in GPU mode (next section).

What this supports: in CPU mode, QOI with groups was at least as fast as the
bundle's zstd tiles in every cell and clearly faster on full-canvas change,
with fewer bytes. In GPU mode groups halve the bytes of text-like change on
a link that did not need it and cost update rate on photographs, so there
they remain a setting for a constrained link, which is still unmeasured.
The default is unchanged.

## Photographs in GPU mode: dense tiles leave as they are

Patch `0049`. With `BPANE_TILE_GROUP=zstd` the GPU tail sends every QOI tile
whose image takes 1.5 bytes a pixel or more as it is, as soon as it arrives,
after the run of draw commands before it; the runs around it are grouped as
before. `BPANE_TILE_GROUP=zstd-all` keeps the behaviour of `0048` for
comparison and for a link where bytes count more than time. CPU mode groups
every run with either value (see below). The wire format, the gateway and
the viewer do not change: they already handle groups between plain commands.

### Where the time went

The synthetic gallery as one full 1920×1080 frame of the worker's QOI
(3.2 MB), on one core of the study machine:

| | no groups | `zstd-all` (`0048`) | `zstd` (`0049`) |
| --- | ---: | ---: | ---: |
| Host: first draw command leaves the GPU tail (ms) | 0.02 | 4.58 | 0.03 |
| Host: batch end leaves the GPU tail (ms) | 2.07 | 4.58 | 2.35 |
| Host: deciding and compressing (ms) | — | 2.78 | 0.33 |
| Viewer: expanding groups, fzstd (ms) | — | 47.7 | 4.3 |
| Viewer: decoding QOI tiles (ms) | 7.7 | 7.8 | 7.8 |
| Wire (kB) | 3212 | 2446 | 3099 |

The first two rows ran the tail's own `receive` in a release build, with the
worker's frames written into a Unix socket pair by another task, median of
nine runs (a temporary test, not committed). The others are the lab's
`groups` study and `group-cost.ts` (see the lab's README).

- The viewer's expansion was the largest cost by far: fzstd took about
  15 ns for each byte it produced, the host's zstd under 1 ns for each byte
  it read, so expanding took 17 times as long as compressing on the same
  core, and six times as long as decoding the same tiles' QOI. It runs on the
  viewer's main thread when a group arrives.
- The host held the first draw command until the whole packet had been read
  and compressed. The worker writes a packet in one piece, so the hold was
  reading the packet plus compressing it, and nothing reached the viewer,
  whose decode-ahead (`0043`) overlaps decoding with arrival, before both
  were done.
- On a Pi 4 core the host's share is assumed to be four to eight times what
  is shown here (11 to 22 ms for this frame); the viewer in the hardware run
  was a laptop, so its share is about what is shown. A gallery scroll batch
  on the hardware carried 0.5 to 0.8 MB, a sixth to a quarter of this frame.
  These estimates account for part of the lost quarter of update rate; a
  hardware run with the tail's and the viewer's own timings has to
  apportion the rest.

### The rule and its threshold

A tile is dense when its QOI image takes 1.5 bytes a pixel or more (6144
bytes for a 64×64 tile): its header gives width and height, so deciding is
two multiplications, under a microsecond for a full frame's 510 tiles,
against the 0.3 to 7 ms of compression it avoids on the same frame. QOI
takes a fraction of a byte a pixel in runs and four bytes for each pixel it
cannot predict, so the density says how much of a tile is photograph-like.

What other thresholds would have done, GPU QOI at 1920×1080, class means.
Each cell is the wire bytes relative to no groups, then the kilobytes inside
groups (what the viewer expands):

| Dense from (bytes a pixel) | text | photo | mixed | code | map |
| --- | ---: | ---: | ---: | ---: | ---: |
| 1.0 | 0.65 / 426 | 0.92 / 258 | 0.78 / 454 | 0.51 / 391 | 0.99 / 128 |
| 1.2 | 0.48 / 593 | 0.91 / 297 | 0.73 / 548 | 0.32 / 522 | 0.98 / 153 |
| **1.5** | **0.26 / 768** | **0.90 / 397** | **0.63 / 787** | **0.17 / 555** | **0.98 / 196** |
| 1.8 | 0.26 / 769 | 0.84 / 749 | 0.58 / 975 | 0.17 / 555 | 0.98 / 216 |
| 2.0 | 0.26 / 769 | 0.80 / 1002 | 0.55 / 1083 | 0.17 / 555 | 0.96 / 411 |
| 2.5 | 0.26 / 769 | 0.76 / 1486 | 0.54 / 1133 | 0.17 / 555 | 0.69 / 3476 |
| none dense (`zstd-all`) | 0.26 / 769 | 0.74 / 1791 | 0.54 / 1135 | 0.17 / 555 | 0.64 / 4338 |

- 1.5 is the lowest threshold that keeps all of the text and code savings:
  of thousands of their tiles two text tiles and no code tile reached it. At
  1.2 text already gives back half of its savings.
- Above 1.5 the bytes the viewer must expand on photo pages climb fast: at
  1.8 nearly twice as many, for 6 % fewer wire bytes.
- Whether grouping dense tiles pays depends on the link. On a photo frame it
  saved 277 kB for 22 ms more of the host's and the viewer's time on the
  study machine, which is worth it only on a link slower than about
  12 MB/s (100 Mbit/s); for the mixed pages and the map the break-even lay
  at 18 to 23 MB/s. The groups `zstd` keeps, of text-like tiles, saved bytes
  worth their time on links up to 60 to 80 MB/s. A slower viewer device
  lowers all of these. This is the arithmetic of one batch, not a
  measurement of a session.
- Two alternatives were measured in the lab and dropped. Judging a run by a
  sample (its first 16 KiB, or every few tiles) misjudged the runs of mixed
  pages, where photographs and text alternate within one run; a per-tile
  rule needs no sample and splits such a run exactly. Cutting runs into
  groups of 64 KiB bounds the hold and each expansion but gave text back a
  quarter or more of its savings (0.26 of the bytes became 0.33 to 0.38).

### What it changes, measured offline

Mean per full 1920×1080 frame of new content, GPU QOI, on the study machine
(host: deciding and compressing, median of seven; viewer: Node, median of
nine):

| Class | Setting | kB (of none) | host ms | viewer expand ms | viewer QOI ms |
| --- | --- | ---: | ---: | ---: | ---: |
| text (5) | off | 770 (1.00) | — | — | 1.68 |
| | `zstd-all` | 202 (0.26) | 1.12 | 8.21 | 1.64 |
| | `zstd` | 203 (0.26) | 1.07 | 8.15 | 1.71 |
| photo (5) | off | 1792 (1.00) | — | — | 4.40 |
| | `zstd-all` | 1330 (0.74) | 1.56 | 26.16 | 4.40 |
| | `zstd` | 1607 (0.90) | 0.40 | 5.10 | 4.43 |
| mixed (4) | off | 1136 (1.00) | — | — | 3.18 |
| | `zstd-all` | 616 (0.54) | 1.46 | 14.40 | 3.12 |
| | `zstd` | 710 (0.63) | 1.14 | 9.62 | 3.22 |
| code (4) | off | 556 (1.00) | — | — | 1.11 |
| | `zstd-all` | 96 (0.17) | 0.42 | 5.27 | 1.14 |
| | `zstd` | 96 (0.17) | 0.36 | 5.30 | 1.09 |
| map (1) | off | 4338 (1.00) | — | — | 10.10 |
| | `zstd-all` | 2771 (0.64) | 7.03 | 59.78 | 10.28 |
| | `zstd` | 4246 (0.98) | 0.30 | 2.44 | 9.81 |

At 1280×720 the pattern is the same: photo 0.72 of the bytes with every
tile grouped and 0.87 with `zstd`, viewer expansion 12.2 and 3.3 ms; text
and code unchanged. On photo pages the largest run a group held, and so the
longest single expansion, fell from the whole frame (3.2 MB) to at most
254 kB at 1920×1080; text and code pages are still one group a frame.

CPU mode is unchanged and groups every run with both values. The same rule
there would have cost photo pages bytes (0.84 to 0.94 of plain QOI) to save
viewer time, and the hardware run showed CPU QOI with groups at least as
fast as the bundle's zstd tiles, while plain QOI, at about 17 MiB/s, had its
viewer reconnected. The CPU host has no acknowledgement window that bounds
what it sends, so it keeps the smaller bytes.

### On the device

One run per setting on the same Raspberry Pi 4, wired LAN and viewer as the
first comparison, GPU mode at 1920×1080, paced, window two, tile history on:

| | layers | canvas | repaint | scroll | photo gallery scroll |
| --- | --- | --- | --- | --- | --- |
| Batches/s, no groups | 15.7 | 7.8 | 7.2 | 15.3 | 14.6 |
| Batches/s, `zstd` | 15.2 | 7.3 | 6.6 | 15.9 | 16.0 |
| Batches/s, `zstd-all` | 16.5 | 7.5 | 7.4 | 16.8 | 13.0 |
| KiB/s, no groups | 8414 | 12218 | 14544 | 9365 | 11637 |
| KiB/s, `zstd` | 4360 | 5940 | 8914 | 4486 | 9921 |
| KiB/s, `zstd-all` | 4692 | 5884 | 7736 | 3905 | 8026 |

With `zstd` the gallery kept its update rate, where `zstd-all` again lost
some of it, and the synthetic workloads kept about half of their bytes. The
first show of the picture page took 1694 KiB with `zstd`, 1538 KiB with
`zstd-all` and 2431 KiB without groups. Single runs: the direction matches
the offline numbers, the sizes are not established.

### Groups and a viewer left without output

Audited for `0049` after a live trial, with groups among several other
settings, ended with mouse, scroll and keyboard apparently doing nothing.
Against the worker's actual output:

- The worker writes each packet whole under one lock: a begin, then grid,
  scroll copy and video region as needed, the tiles, a batch end. Video
  packets go between packets. The tail's state machine turns a tile outside
  a batch, a second begin before the end, a batch over 520 commands or
  9 MiB, or video inside a batch into an error that ends the host's
  session, input included, after which the host waits for the next
  connection. So a held run cannot outlive its batch, and video cannot
  overtake held tiles.
- With `0049` every command other than a held draw command (grid, scroll
  copy, video region, batch end, a dense tile) first sends the run before
  it, then itself, so nothing waits for anything that comes after it.
- Compression takes milliseconds; the tail's read timeout and the worker's
  acknowledgement timeout are five seconds.

No mechanism was found by which groups leave the viewer without output; the
changes above are hardening, each with a test in `gpu_tail.rs`. Separately
from groups: when an acknowledgement was more than five seconds late, the
worker released its leases and parked until a refresh request (a viewer's
cache miss or a new connection); an acknowledgement arriving after that was
ignored. A viewer that stayed connected then showed a still picture while its
input still reached the browser. A slow link makes a timeout likelier with
larger batches: a 3.2 MB refresh takes more than five seconds below about
5 Mbit/s. This patch does not change the worker; the worker itself now
resumes after such a timeout, see the
[acknowledgement timeout](GPU_LIVE_TEST.md#acknowledgement-timeout).

### The viewer side

- A group is expanded when it arrives, on the main thread, before its tiles
  reach the decode-ahead of `0043`. Moving the expansion into a task would
  move it, not remove it, and the batch cannot be applied before its groups
  are expanded. A Web Worker would take it off the main thread at the cost of
  a transfer and an asynchronous step inside an ordered stream (cache hits
  name earlier tiles, the batch end waits for all); that is not contained,
  so it was not built.
- A faster decoder: public compatibility tables list no shipped `zstd`
  format for `DecompressionStream` in Chrome, and a WebAssembly decoder
  would be a new pinned dependency and build step; neither was built or
  measured here.
- What `0049` changes in the viewer: on photo pages a fifth of the expansion
  time and no single expansion longer than a run between two photographs,
  with the dense tiles going straight to the decode-ahead.

### Should CPU mode default to QOI with groups?

Not yet; the hardware run supports it as an opt-in. First:

1. The reconnects with plain QOI at about 17 MiB/s must be understood or
   bounded. A viewer that does not offer groups (a protocol-v1 viewer, or an
   older one) receives them expanded by the gateway, which is the same plain
   QOI at the same rate, and CPU mode has nothing like the GPU worker's
   acknowledgement window to slow the host down.
2. A constrained link and a slower viewer device must be measured: the
   viewer's fzstd time grows with the device, the saving with a slower link.
3. Host, gateway and viewer must come from one image, since a gateway
   without `0048` closes a viewer that receives a group.

Then, in order: keep the default and document `BPANE_TILE_CODEC=qoi` with
`BPANE_TILE_GROUP=zstd` as an operator trial; fix or bound the plain-QOI
reconnect and test a viewer that does not offer groups at a high rate;
repeat the CPU comparison on a wired and a constrained link; then change
`runtime/host-runtime.env` in one change with a changelog entry naming
`BPANE_TILE_CODEC=zstd` with `BPANE_TILE_GROUP=off` as the way back.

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
| 1a | Groups cost photographs update rate in GPU mode: the viewer's fzstd takes about 17 times the host's compression time, and the tail held each packet whole | `gpu_tail.rs`, viewer | dense tiles outside groups: a fifth of the viewer's expansion on photo pages, text and code bytes unchanged | done, `BPANE_TILE_GROUP=zstd` in GPU mode (`0049`) |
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
  for viewer time (see above). `0049` reduces how much of it photographs
  need instead.
- **Cross-batch zstd stream** (see mature systems).
