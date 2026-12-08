# GPU-resident cache, classification and lossless wire encoding

Status: experimental. The isolated `--tail` oracle and the opt-in live GPU
worker share the cache/encoding implementation. See [live integration](GPU_LIVE_TEST.md).
This connects the GPU image lease to **final existing-protocol bytes**, rather
than stopping at a damage mask or raw-tile readback. Browser integration and
application-level acknowledgement/recovery remain separate qualification gates.

## Data path and flat-color shortcut

```text
Immutable GPU image leases + last acknowledged frame
    → GPU cache index / distributed motion candidates
    → exact damage + flat-color classification
        unchanged → no tile command
        flat      → Fill(color), no hashing or image compression
        textured  → fingerprint + exact acknowledged-cache lookup
                      hit → CacheHit(token)
                      miss → parallel lossless QOI
    → GPU byte-length prefix scan → framed byte packing
    → one completion fence → final encoded span → transport
```

For a 64×64 tile, 256 shader invocations each inspect up to sixteen pixels.
Each invocation accumulates whether any pixel differs from the tile's first
RGB color; a shared-memory OR reduction determines whether the entire tile is
flat. This is the same exact flatness predicate as `min == max`, without needing
two extrema. There is no tolerance or sampling in the final flatness/damage test.
Root alpha is intentionally opaque (255), matching the display contract.

A damaged flat tile emits an existing Fill message: **14 framed bytes** instead
of a 16,384-byte raw tile. A single-tile batch also needs the 10-byte BatchEnd.
One differing RGB bit anywhere, including the last pixel of a partial edge tile,
rejects Fill. Unchanged flat tiles emit nothing. This classification precedes
hashing, cache candidate verification and QOI, all on the GPU.

The shader dispatches stay in one command buffer: six in the default `lean`
stage list (five for a refresh), seven in the original `base` list, which
remains selectable and emits the same bytes. See
[tail variants](../native/vulkan-lease/README.md#tail-variants); the rest of
this paragraph holds for every list. Producer sync-file waits
and foreign image acquire/release are part of that same submission. There is no
intermediate fence wait, CPU damage list, CPU hash computation, raw tile readback,
CPU encoder, or CPU packet repacking. Dispatch dimensions are fixed from geometry;
GPU-side guards skip unused work. This avoids the pinned V3DV indirect-dispatch
CPU-job path described in the [previous experiment](../native/vulkan-lease/README.md).

## Cache ownership and recovery

- Two existing immutable frame leases: last ACK plus pending. At most one
  pending packet; output storage cannot be reused before ACK or rejection.
- Two GPU metadata banks, a 256-bucket/four-way lookup, and a 512-tile bound.
  Cache pixels are retained frame leases, not another full-frame CPU/GPU copy.
  The opt-in [tile history](#tile-history) adds tiles that left the screen.
- Fingerprints only filter candidates. Every candidate hit receives exact RGB
  verification. Bucket overflow means a safe miss, not a dropped tile.
- The existing opaque 64-bit cache key carries a unique frame-serial/tile token.
  A token is referenceable only after receiver acceptance. The serial cannot wrap;
  a new encoder/connection requires a cache epoch reset in the live adapter.
- Unchanged tiles inherit ACK metadata. Uniform tiles and framebuffer-only scroll
  reuse are not falsely advertised as receiver QOI-cache entries.
- Wrong/duplicate ACKs cannot advance state. Dropping an unsent packet retains
  the old ACK image and metadata; subsequent output is based on that old image.
- A cache miss rejects the complete test-peer transaction. The sender invalidates
  its cache and sends a full refresh. Resize/reconnect likewise invalidates state.
  This transactional peer is a test oracle; the live `GpuBegin`/`GpuAck` bridge
  couples reliable delivery, complete application, cache invalidation and lease
  release. Both sides must be deployed together.

The bounded motion search tests vertical source displacements −64…+64 using
256 deterministic jittered points per candidate, distributed across workgroups.
This avoids periodic sampling-grid aliasing. It is only a prediction: every
reused destination pixel is checked exactly. One full-region ScrollCopy plus
residual tiles repairs fixed headers, independently moving overlays and uncovered
edges. Repetitive textures can admit more than one useful displacement; the
pixel oracle, not an assumed physical scroll offset, determines correctness.
Horizontal/large/ambiguous movements fall back to exact tile updates. This is
not unrestricted object tracking. By default nothing outlives the acknowledged
frame; the opt-in [tile history](#tile-history) keeps whole tiles.

Displacement and encoding grids are independent: **there is no 16-pixel scroll
tick or tile-alignment requirement**. Confidence requires matches at three
quarters of the samples a displacement can explain (192/256 scaled by the rows
whose source lies inside the frame) and 24 more matches than zero displacement;
this only selects a proposal. Without the scaling a one-tile scroll under a
static band, such as a browser's own interface, fell below 192 at 720 rows.
Exact pixel comparison then conservatively reduces residual damage to affected
64×64 encoding tiles. Therefore a newly exposed 13-pixel strip can still require
whole boundary tiles on the wire. True rectangle-only residual encoding needs
negotiated placement/cache semantics in the live protocol adapter; it is not
implemented by pretending an ordinary tile message can address an arbitrary
interior rectangle. Predicted scroll plus complete repair must apply as one
ordered batch, before presentation, in the paired live integration.

## Tile history

`BPANE_GPU_TILE_HISTORY=1` on the display service is an opt-in lab setting,
off by default; any value but `0` or `1` stops the worker. Without it the
sender can refer only to tiles of the last acknowledged frame, so content that
leaves the screen and comes back is encoded and sent again although the viewer
still has it cached. With it, a tile that leaves the screen stays a candidate
for a cache reference. The wire format, the host, the gateway and the viewer
are unchanged.

### Pixels are kept, not fingerprints

The lossless guarantee of this path is that a cache reference is emitted only
after every pixel of the candidate was compared. A history that kept only
fingerprints and tokens would have to trust a 64-bit fingerprint for tiles
whose pixels the sender no longer has: a collision would then show wrong
content with nothing to detect it. That was rejected. The history keeps the
pixels: an atlas of 1024 slots of 64×64 pixels in a GPU buffer (16 MiB, one
word a pixel, allocated only with the setting on, never mapped or read by the
CPU), beside each slot's fingerprint and token. A candidate from the history
is compared pixel by pixel against its atlas slot exactly as a candidate on
the screen is compared against the acknowledged frame. The atlas holds the
eight-bit values that the encoder writes, so equal words are equal decoded
pixels. Fingerprints still only select candidates.

### When a tile is kept

A tile is copied into the atlas ("retired") when the frame a packet is encoded
against has a cache entry at a position and the packet's frame no longer
carries that entry there: the tile changed, was scrolled away, was covered by
a video region or was replaced by a reference to another entry. Only tiles of
that reference frame are retired, never tiles of the packet being built, which
has three consequences:

- An entry is referenceable as soon as it exists. With one batch in flight the
  reference frame is acknowledged. With two it is the frame of the batch
  written just before; the viewer applies batches in order and nothing but a
  full refresh after one it could not apply, and every rejection, reset,
  reconnect, out-of-order acknowledgement, acknowledgement timeout and change
  of frame size makes the next packet a refresh, which empties the history.
  So the viewer has accepted the batch that carried an entry before it applies
  one that references it.
- A packet that is dropped or lost after it retired tiles leaves valid
  entries behind: what they name was never part of that packet.
- Nothing reads and writes the history in the same stage. The first stage
  fills the lookup, classification reads lookup, history and atlas, the scan
  stage decides what is retired and assigns slots in the prefix scan it
  already runs, and the stream stage copies the pixels.

Three rules keep work and slots for content that can come back:

- A tile already in the history is not copied again.
- A tile whose cache entry is younger than 250 ms is not kept. The frames of
  an animation, of typing and of a moving scroll would otherwise each cost a
  tile copy and push everything else out.
- During a run of scrolls that are no whole tile, the frame from before the
  run is kept (it returns if the page comes back to the same offset), the
  strips the run itself exposes are not.

The atlas is a ring: retired tiles take the next slots and overwrite the
oldest. A referenced entry keeps its place, so it is overwritten in its turn
even if it was just used; the cost of that is an encoded tile later, never a
wrong one. 1024 slots are two full frames at 1920×1080 and four at 1280×720;
flat tiles and tiles that never had a cache entry take none.

### The viewer's cache is mirrored by a rule, not by a copy

A reference to an entry the viewer has dropped rejects the batch and costs a
full refresh. The viewer's tile cache keeps the 8192 entries it used last: an
encoded tile enters it, a reference moves an entry to the fresh end, an
insertion into a full cache drops the stalest, and a full refresh empties it
(its byte limit is 8192 full tiles, so the count is what binds). The sender
does not see those moves and does not need to: it references a token only
while at most 3072 tiles were encoded from the token's packet up to the packet
before the referencing one. Every tile the viewer used between a token's
definition and a reference to it was either encoded in that time (at most
3072, and at most 512 more in the referencing packet) or was an older token
that obeyed the same rule when it was referenced (at most 3072 distinct ones),
which is fewer than 8192 together. Packets that never arrived are counted as
if they had, which only makes tokens expire sooner. With the setting on the
rule also applies to references to tiles on the screen; without it those are
not bounded this way, as before (see the limits below). The sender therefore
gives an entry up at least as early as the viewer, usually much earlier, and
the price of that is an encoded tile.

The bookkeeping is a few numbers on the CPU (`src/tail/history.rs`): the next
atlas slot, the oldest serial that may be referenced, the newest serial that
has settled and the start of a running scroll. The CPU still sees no pixels,
fingerprints or candidates. The only addition to the private header is the
number of tiles a packet retired.

### Lookup

With the setting on, the acknowledged tiles and the atlas slots are indexed
by separate tables (256 buckets of 8 and of 16 ways), and an insertion keeps
the smallest ids of a bucket whatever the order in which invocations arrive,
so the candidates of a tile do not depend on scheduling. A tile is still
compared with at most four candidates of its size and fingerprint. An entry
that finds its bucket full is not indexed, which is a miss for it and nothing
else. Without the setting the lookup is the one described above, filled in
arrival order.

### Added GPU work

With the setting off the programs take the paths they took before, and the
existing evidence runs write the same bytes for every stage list. The programs
themselves grew: Mesa's V3D compiler reports these instruction counts on its
no-op shim (the `vulkan-v3dv-statistics` target), each with the thread count
and compile strategy it had before.

| Program | Before | Now |
| --- | ---: | ---: |
| `tail-motion` / `tail-index` (lookup) | 442 / 366 | 660 / 600 |
| `tail-classify` / `tail-digest` / `tail-analyze` | 1372 / 1360 / 1803 | 1521 / 1509 / 1710 |
| `tail-layout` / `tail-scan` | 815 / 675 | 1052 / 923 |
| `tail-emit` / `tail-pack` | 947 / 1633 | 1135 / 1824 |

These are static counts, not executed instructions and not timings; whether
the default path is measurably slower on V3D has not been determined.

With the setting on, per packet, in buffer and image accesses:

- **Unchanged frame.** The lookup stage, one workgroup, clears 6144 words
  instead of 1024, reads the 1024 history entries and inserts the live ones.
  The scan stage reads one more four-word entry per tile. No tile is copied.
  This part does not depend on how much changed.
- **Small change.** For each changed textured tile one invocation reads 24
  lookup words instead of 4 and the entries behind the occupied ones; the
  pixel comparison is still against at most four candidates. For each tile
  that loses its cache entry, one invocation reads that entry, sixteen lookup
  words and the entries behind the occupied ones to decide; if the entry is
  settled and the history does not hold it, the tile's workgroup copies it:
  one image load and one buffer store per pixel, 4096 of each.
- **Full-frame change.** The same for every tile: one image load and one
  buffer store per pixel of the frame, once, when a settled frame leaves. A
  frame that is already in the history is not copied again, and a frame that
  returns from it is referenced without being encoded.

The first packet of a scroll over a settled page retires the page, which is
the full-frame case once; the following packets of the scroll retire nothing.
What any of this costs in milliseconds on V3D is not known.

### Limits

- Scrolling back only finds tiles that are at the same position relative to
  the 64-pixel grid as when they were kept: a scroll of whole tiles, or a
  return to the offset from before the scroll. The grid belongs to the
  screen, not to the page.
- The strips a scroll exposes, and anything else on screen for less than
  250 ms, are encoded again when they return.
- Content that needs more than 1024 textured tiles to come back to is only
  partly kept.
- The state block is about 71 KiB instead of 33 KiB with or without the
  setting; the atlas adds 16 MiB of GPU memory with it.
- Without the setting, a reference to a tile on the screen is not bounded by
  the viewer's cache size: a tile that stays on screen unchanged while more
  than 8192 other tiles are encoded can be dropped by the viewer, and a later
  reference to it from another position is then rejected and repaired by a
  full refresh. That is the behaviour from before this setting and was left
  as it is so that the default emits the same bytes.
- The viewer's cache size is a constant of the pinned viewer
  (`DEFAULT_MAX_ENTRIES` in `tile-cache.ts`). `VIEWER_CACHE_ENTRIES` in
  `src/tail/history.rs` must follow it; a compile-time check ties the reach
  to it.

### Evidence

Software, plus one pair of hardware runs per frame size that is described in
[the live notes](GPU_LIVE_TEST.md#tile-history). No general performance is
claimed for it.

- Unit tests: the ledger's marks; the reference rule against a model of the
  viewer's cache, including the sequence the bound is counted from, which
  fits the smallest cache the rule covers and misses by one entry in a cache
  one smaller, and randomised sessions at that smallest cache; the test
  peer's cache, which now follows the viewer's order and size instead of a
  ring of 1024.
- `bpane-vulkan-probe --software --validate --tail-history`, run by the
  Docker build for every stage list with equal bytes required, at 1280×720,
  1365×767 and 1920×1080, beside a sender without a history and against that
  peer, every applied packet checked pixel by pixel: a frame that leaves and
  returns five times (every return after the first is references only, and
  nothing is copied twice); a one-tile scroll forward and back under a static
  band, twice (the way back, and every later pass, is references only); a
  13-row scroll forward and back, twice; a video region that comes and goes
  (its exit is repaired by 66 references instead of 66 encoded tiles); a
  packet lost after it retired a frame; more frames than the atlas holds;
  tokens past a shortened reach; tiles too young to keep; forced fingerprint
  collisions against atlas slots; and with two packets in flight references
  to tiles the unconfirmed packet retired, a receiver that lost its cache and
  rejects the older of two, a reset between two, an acknowledgement out of
  order and another frame size, each followed by a refresh that references
  nothing from before it.
- In that synthetic run at 1280×720 the five leave-and-return rounds are
  222,410 bytes with the history and 1,874,520 without (the first showing of
  the second frame is in both), and the two one-tile scrolls back and forth
  5,200 and 140,900. These are byte counts of block fixtures, not a
  prediction for pages.

To try it on a display, set `BPANE_GPU_TILE_HISTORY=1` (`tileHistory` in the
render pilot) and rebuild the display image; the browser image is not
affected. The worker logs `GPU tail: history of tiles that left the screen
(lab setting)` at start and appends `references=` and `retired=` to its
`GPU tail stats:` line: the tiles sent as cache references and the tiles
copied into the atlas in the interval.

## QOI and byte ownership

The GPU emits standard [QOI](https://qoiformat.org/qoi-specification.pdf) using
RGB, DIFF, LUMA and RUN; no cross-lane INDEX state. Each invocation encodes a
16-pixel segment with the correct preceding pixel. Shared prefix scans place
variable-length segments; split runs are legal. Edge tiles keep their real size.
High-entropy tiles may expand; no universal compression ratio is promised.
On the screenshots of an offline study this QOI was 1.12 to 1.77 times the
CPU host's for the same tiles, most on text and code. The host's opt-in
compressed tile groups (`BPANE_TILE_GROUP=zstd`) compress the worker's runs
of tiles after it, all but the dense, photograph-like ones, and recover most
of that on text and code; the worker and its bytes are unchanged (see
[tile encoding](TILE_ENCODING.md)).

GPU byte-length scans place complete BrowserPane channel/length/command frames.
Boundary words are cleared and atomically merged; interior words are overwritten
once. There is no full-capacity output clear or host repack. The final 64-byte
private header supplies length/counters; it is not transmitted as browser data.
Only the occupied framed byte span is passed to the transport consumer.

Metadata is about 71 KiB; encoded scratch reserves about 8 MiB and final output
9 MiB. Both scratch capacities are fixed and reused. Intermediate allocations
are never mapped, even on UMA. The inherited comparison harness also reserves
its own legacy buffers; this is not a production memory-footprint measurement.

The socket-pair test passes the final mapped span directly to `send()`. Kernel
socket copies still exist: this is **not GPUDirect networking or zero-copy in
the literal sense**. The Pi shares system RAM with the GPU. The gain being tested
is eliminating application-side raw-image round trips and transmitting encoded
content/references. Xorg lease updates still perform required GPU snapshot copies.

## Qualification and reproduction

```sh
python3 scripts/test-vulkan-tail-results.py
docker build -f Dockerfile.gpu-dummy --target vulkan-check -t browserpane-vulkan:check .
tail_evidence_dir=$(mktemp -d)
docker build -f Dockerfile.gpu-dummy --target vulkan-tail-evidence --output "type=local,dest=$tail_evidence_dir" .
node scripts/check-gpu-tail-wire.ts "$tail_evidence_dir/tail-wire.bin"
```

The build runs software Vulkan with Khronos validation; that proves correctness,
not Pi speed. The wire checker imports the **actual unchanged viewer tile parser
and QOI decoder** from the materialized upstream tree (Node with TypeScript
stripping, e.g. current Node 22). It reconstructs all accepted synthetic frames
and checks every RGB/alpha pixel independently; it does not launch a browser.

For explicitly authorized Pi checks, run `scripts/vulkan-lease-pilot.py --tail`
with the existing image/render-node/group/private-output arguments. All imported
result-parser modules must be beside the script. Use a separate `--validate`
run to export the bounded synthetic stream for the same viewer-decoder checker.
The finite workload has a 180-second deadline and uses a fresh owned, network-free
display, never production profiles. Hardware selection fails closed on non-V3DV.
See [security boundaries](SECURITY.md#experimental-gpu-dummy-driver).

The 72 transitions cover three sizes (1280×720, 1365×767, 1920×1080), cold frames,
unchanged frames, tile copying, 13-pixel scroll with fixed/dynamic content,
a one-tile scroll in each direction under a static band (three transitions per
size, added after the hardware runs below, which completed the 63 of then), noise,
gradients, forced fingerprint collisions, dropped packets, bad/duplicate ACKs,
cache eviction/recovery, disabled motion, uniform fills, a one-bit last-pixel
exception to uniformity, uniform repair, reconnect and resize. Malformed/truncated
QOI and incomplete/wrong-sequence packets must reject without committing state.
Exactly 66 frames are accepted, three intentionally dropped and three rejected
for missing cache entries. Software/native sanitizer and old pipeline regression
checks are separate from clean hardware timings.

### Observed Pi 4 results

The final local ARM64 artifact passed one V3DV/Khronos validation run and two
separate clean runs on Pi 4 (Mesa 25.0.7). Each completed all 63 transitions with
zero pixel errors and unchanged pre-existing service identities. The actual
viewer parsers independently reconstructed all 57 accepted hardware frames and
3,306 QOI tiles. Local ASan/UBSan, SPIR-V validation, the full Docker software
gates, result-parser tests and workflow syntax checks also passed. Hosted CI was
not run or pushed as part of this local experiment.

These are ranges of two clean component samples per row, not percentiles:

| Case | Final framed bytes | Submit-to-output ms | Sender process CPU ms |
| --- | ---: | ---: | ---: |
| 720p unchanged | 10 | 20.6–27.0 | 1.55–1.64 |
| 720p one cached tile copy | 28 | 14.4–18.2 | 1.48–1.49 |
| 720p scroll + overlay repair | 16,314 | 20.3–29.1 | 1.37–1.62 |
| 720p one tile restored to flat | 24 | 16.0–16.5 | 1.36–2.41 |
| 1080p scroll + overlay repair | 37,733 | 50.8–50.9 | 1.26–3.65 |

The 720p scroll reuses 196/240 tiles; 1080p reuses 446/510. A changed flat frame
requires no QOI tiles at all. In contrast, changing one bit at the last pixel of
an otherwise flat frame requires exactly one QOI tile; repairing it uses exactly
one Fill. Neither flatness nor motion is allowed to hide that exception.

The first layout redundantly recomputed unchanged fingerprints; an intermediate
parallel-motion layout redundantly selected the vector in each tile. The final
layout inherits unchanged metadata and performs one GPU vector selection per
frame. These remove unnecessary work, but the samples do **not** demonstrate a
production speedup. In particular, synthetic full-root fixture redraws make GPU
producer readiness part of completion, unlike the previous pre-drained immutable
pair benchmark. Do not compare these times to a mask-only shader and attribute
the difference to GPU encoding. End-to-end paired qualification is still needed.

`completionMs` covers submit through the final fence, including producer readiness
and driver/kernel scheduling. Recording, fixture draw/acquire/import, socket handoff,
receiver decode and full-pixel checks are separate. `cpuMs` covers sender process
CPU during recording/submission/completion, not Xorg, receiver, kernel-wide work or
energy. No intrusive GPU timestamp query is required. These are component samples,
not input-to-photon latency, LAN throughput or a comparison against production main.

Before live integration: qualify viewer ACK/eviction/reset coupling, asynchronous
bounded output lifetime, real scroll/animation workloads, backend recovery and
paired end-to-end timings with the existing transport. GPU-only placement alone
does not establish a speed improvement.
