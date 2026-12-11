# Vulkan GPU frame-lease pipeline experiment

Default-off, finite component test. Not a production capture backend, GPU video
encoder, new transport or browser deployment. X11/glamor, Chromium and the existing
tile/cache protocol remain unchanged. No browser or tab is launched.

The connected [GPU cache/encoding follow-up](../../docs/GPU_CACHE_ENCODING.md)
is selected separately with `--tail`. It replaces the raw-output endpoint with
GPU-generated Fill/CacheHit/QOI/ScrollCopy frames and ACK-controlled state. The
original comparison and audit modes below remain available and unchanged.

## Data path

The hardware probe imports the existing [GPU frame leases](../../docs/GPU_FRAME_LEASE.md)
into Vulkan storage images using their actual DRM format, modifier, stride, offset
and DMA-BUF FD. It imports the producer sync-file as a temporary binary semaphore
and acquires foreign queue-family ownership. Unsupported formats/modifiers fail
closed: there is no CPU image upload, implicit application conversion, or hidden
application-side copy into an alternative input texture.

One pre-recorded command buffer performs these logical stages:

1. Exact RGB comparison and uniform-colour classification, one 16×16 workgroup
   per 64×64 tile, with sixteen pixels per invocation. Independent output words
   avoid cross-workgroup atomics on a packed dirty mask. Shared-memory atomic OR
   and explicit memory/execution barriers remain inside each workgroup.
2. A bounded, stable exclusive prefix scan compacts commands and raw-payload
   slots independently. At most 510 tiles are admitted at 1920×1080; the scan has
   512 entries. Unchanged tiles generate no command, solid changed tiles generate
   Fill, other changed tiles generate Raw. No global append counter is required.
3. A fixed-capacity gather dispatch reads the GPU-generated count and commands.
   Unused/fill workgroups return uniformly. Only raw tiles are read again and
   gathered; partial edge tiles have deterministic zero padding.

Compute-to-compute storage barriers order these passes. Intermediate buffers are
allocated once and **never mapped**. Only the final output buffer is persistently
host-mapped. The CPU waits for one final completion fence, then copies its header,
occupied commands and raw-payload prefix. It does not inspect flags/counts to decide
what GPU work to submit between passes. The compacted list is an internal GPU
format, not a change to BrowserPane's public wire protocol.

The final header is 16 bytes, each occupied command 16 bytes, and each Raw slot
16,384 bytes. An unchanged frame therefore returns 16 bytes, one changed Raw tile
16,416 bytes, and a fully changed solid 1080p frame 8,176 bytes. These are CPU
readback amounts, **not network bytes**: Raw pixels have not received QOI/Zstd
encoding. Persistent device output reserves bounded worst-case capacity; tiny
emitted output does not mean tiny allocation or zero GPU memory traffic.

## Raspberry Pi constraints

- The experimental image sets `BPANE_GPU_LEASE_LAYOUT=uif`. Lease snapshots
  explicitly request Broadcom UIF tiling with `GBM_BO_USE_RENDERING`, without
  `GBM_BO_USE_SCANOUT`. The ordinary driver keeps its existing allocator when
  this variable is unset or `legacy`; unknown values fail allocation. The
  separate `BPANE_GPU_LEASE=1` opt-in is still required. Only lease snapshots
  change allocation, not Chromium or the root display surface.
- Mesa 25.0.7 V3DV adds 64 bytes of TFU read-ahead padding, rounded to 4 KiB,
  even for imported storage-only images. A page-sized GBM image with exactly
  the reported required bytes is therefore rejected at memory import. The UIF
  allocator uses a short-lived GBM layout template and public V3D `CREATE_BO`
  allocation to reserve one additional page. It imports that fresh BO back into
  GBM with identical dimensions, modifier, stride and offset, then clears it on
  the GPU. There is no template-pixel copy or CPU image mapping. Never fake this
  padding by increasing image height: height changes the UIF memory layout.
  This setup allocation is separate from per-frame processing. The minimal
  vendored UAPI declaration retains its Broadcom MIT notice; no private driver
  structures or GPU command-submission ABI are used.
- The first hardware attempt rejected legacy LINEAR leases with
  `VK_ERROR_FORMAT_NOT_SUPPORTED`: this V3DV version does not support them as
  storage images. Do not work around that rejection with CPU image uploads.
  Mesa's GLES sampler path instead creates tiled shadow textures for linear
  2D resources. External sharing prevents its usual unchanged-buffer shortcut;
  this is an allocation issue worth testing independently of shader/API choice.
- Select actual Mesa V3DV and verify its DRM render-device identity against the
  explicitly granted render node. Never silently select lavapipe on the Pi.
- CPU-visible memory is normal on UMA. It does not mean the CPU executes shaders.
  Only the output allocation is mapped/accessed by this implementation.
- Do not use `vkCmdDispatchIndirect` here. The pinned Mesa 25.0.7 V3DV path
  implements it using a CPU job to read dispatch parameters. Fixed dispatch sizes
  with GPU-side bounds checks avoid that specific dependency.
- Storage-image import requires support for the precise format/modifier/usage
  combination. Use formatless readonly image loads with the required feature,
  preserving RGBA/BGRA interpretation instead of reinterpreting imports as R32UI.
- Prefix scan uses ordinary shared-memory operations, not optional subgroup scan
  or ballot capabilities. Shader work and all loops have fixed upper bounds.

## Reproduction

From the repository root:

```sh
python3 scripts/test-vulkan-lease-results.py
docker build -f Dockerfile.gpu-dummy --target vulkan-check -t browserpane-vulkan:check .
```

The consumer is the Rust crate in this directory (`src/`, binary `vulkan-probe`,
installed as `bpane-vulkan-probe`); it replaced a C program with the same
flags, environment variables, output, exit statuses, sockets and wire formats.
It uses `ash` for Vulkan and the lease client, X11 painter and GLES comparison
kernels of `../gpu-dummy/clients`; V4L2, DAMAGE and the process plumbing are
small hand-declared interfaces with compile-time layout assertions. The GLSL
programs in `shaders/` are unchanged.

One exit status differs on purpose. The C worker treated a receiver that closed
or reset the tail socket during output as a failure (status 1 or `SIGPIPE`),
which made the listener stop and the display generation restart. The worker now
ends that session like any other disconnect: leases released, status 0, and the
listener accepts the next receiver. A receiver that stays connected but does
not read for five seconds, a malformed command and every internal failure still
exit with status 1. Output uses `send`, so `--serve` needs a stream socket as
stdout.

A packet unacknowledged for five seconds resets the sender, returns its
leases and parks it (`src/live/park.rs`). Unlike the C worker, which stayed
parked until a refresh request, it resumes by itself: at once when an
acknowledgement arrives after all or a refresh is requested, otherwise after
2 s, doubling per further timeout to at most 30 s. Each resumption sends one
full refresh and nothing else until that is acknowledged; it is logged, and
the closing line counts `timeouts=` and `retries=`. See the
[acknowledgement timeout](../../docs/GPU_LIVE_TEST.md#acknowledgement-timeout).

The `vulkan-client-build` stage runs `cargo fmt --check`, clippy with warnings
as errors and the unit tests, then `vulkan-build` compiles GLSL into SPIR-V, validates
SPIR-V, and runs the complete owned-image fixture matrix on software Vulkan with
Khronos validation enabled. Software results establish correctness only, never
Pi GPU performance. The default `gpu-display` target does not acquire Vulkan
dependencies. `vulkan-artifacts` exports the driver, ARM64 consumer and shaders for small
local-build transfers; runtime Vulkan/Mesa dependencies must still match.

The explicit `--software` fixture requires Mesa llvmpipe and allows up to
30 seconds per Vulkan completion wait for cold software-shader compilation or
slow CI scheduling. This is a maximum, not a sleep or retry. Hardware probes and
live Pi rendering retain the two-second limit, including video conversion.
There is no environment override, and a live context cannot select the longer
deadline. Timeout/device errors still fail; all pixel/cache/video checks and
the Docker build's outer 110/180-second limits remain active. The unit test
`pipeline::fence::tests::fence_policy` checks both deadlines, single-call
behavior and error propagation against a fake wait under a five-second limit;
`tests/watch.rs` supervises real worker processes (clean exit, crash, SIGKILL,
a stopped worker, idle progress, a receiver that closes mid-packet or with
output unread, health replies, stale sockets) under a fifteen-second limit.

The tail shaders take the length of an encoded tile from GPU memory that an
earlier stage wrote. `frame_size` clamps it to the largest encodable tile
(16,406 bytes) and the scan stage clamps the tile mode, so no content of that
memory can turn a dispatch into a long-running job. For valid state the output
is unchanged, which the software fixture's byte and pixel checks cover.

Only the llvmpipe (`--software`) paths, the supervision code and the argument
and exit-status handling run in this build. On one Raspberry Pi 4 the Rust
port has since run V3DV device selection, DMA-BUF lease import, producer-fence
semaphores, the live listener and worker against a real display and the V3D
engine counters, in the pilots recorded in
[the lab plan](../../docs/BPH_00009_GPU_LAB_PLAN.md). **The `bcm2835-codec`
video path of the port is still unexecuted**, and older Pi results in this
repository were produced by the C predecessor.
`ash` 0.38.0 (MIT OR Apache-2.0) is pinned exactly and linked against the system
loader (`libvulkan.so.1`); `Cargo.lock` is committed and the stage builds with
`--locked`.

The explicit hardware entry point is `scripts/vulkan-lease-pilot.py`. Supply
`--image`, `--render`, `--render-gid` and a private existing `--output-dir`, as for
the existing display pilot. Keep `gpu-dummy-pilot.py`, `gpu_compare_results.py` and
`vulkan_lease_results.py` beside the script. Use `--validate` in a separate
diagnostic run; do not combine its timings with clean qualification.
`--inspect-inputs` adds an intrusive full source-pixel oracle before processing
to investigate readiness/layout failures; its output is separately labelled and
must not be accepted as clean timing.

`--tail-stages` is a separate attribution diagnostic. For eight fixed frame
pairs at each geometry (unchanged, a small change, a scroll, noise in one
tile, a full refresh, a frame in which every tile differs from the
acknowledged one, and a one-tile scroll under a static band in each
direction) it submits only the first one to N stages of **every tail variant**
(below) and reports the median completion time of each prefix over eight
rounds after two warm-ups, so one run ranks the variants on the same frames.
The difference between two prefixes is what a stage adds, including its job
submission; a negative difference is measurement noise and is kept as measured.
Before timing, each variant encodes every pair once and the report carries the
size and a digest of each packet: `identicalOutput` is true only if all
variants emitted the same bytes for all pairs. The software run fails on a
difference; a hardware run reports it and keeps its timings, which must then
not be used to adopt a variant. These are completion latencies of an isolated
worker. They are not frame rates and do not include a browser competing for
the GPU. The mode leaves no packet pending and is covered by
`scripts/test-vulkan-stage-results.py`. The pilot allows it fifteen minutes.

The sixth pair, `changed`, is what a page repainting its whole viewport
produces: a valid acknowledged frame, then eight-pixel columns of unrelated
colours, so that every tile is compared, found different and non-uniform,
fingerprinted and encoded. Its QOI payload is about 570 KiB at 1280×720,
several times the `refresh` pair's, whose flat bands encode mostly as runs.
`refresh` has no acknowledged frame and skips the comparison.

The last two pairs, `tile-scroll` and `tile-scroll-back`, move unrepeated
content by exactly 64 rows under 120 rows that stay, as a browser's own
interface stays above a scrolled page. The parser requires the packet to be a
scroll by 64 and by -64 that leaves most tiles untouched. The motion vote
compares 256 sampled pixels at each of the 129 vertical offsets and used to
require 192 matches whatever the offset. A sample whose source row at an
offset lies outside the frame cannot match, so a one-tile scroll started with
64 of 720 rows lost, and the static band took it below the limit: by a count
over the vote's sample positions, a scroll by 64 was refused from 112 static
rows at 1280×720 and one by -64 from 104, while one by 32 passed up to 152.
The frame was then sent as cache references and encoded tiles, with every
tile fingerprinted. The limit is now three quarters of the rows an offset can
explain, `192 × (height - |offset|) / height`; the margin of 24 over the
in-place matches is unchanged. Before the change `tile-scroll` produced no
scroll at 1280×720 and 1365×767 on software Vulkan (20 tiles untouched, 157
cache references and 63 encoded at 1280×720); after it, a scroll with 160
untouched, 20 references and 60 encoded. The `--tail` fixture has the same
two transitions as its last steps, checked by its decoder.

`--tail-window` is the evidence run for the live worker's acknowledgement
window of two to four (`BPANE_GPU_ACK_WINDOW=2` to `4`, default `1`; anything
else is an error). The live worker then makes a packet without a video region
the reference for the next one as soon as it is written, instead of when its
ACK arrives, and keeps the written, unacknowledged packets in a list of at
most the window (`src/live/flight.rs`). An ACK is accepted for the oldest of
them only; a rejection of any, an ACK for a newer one first, a reset command
or the ACK timeout drops the list and forces a full refresh, and the
out-of-order case also returns the worker to a window of one. Another packet
is written only if all fit 1030 stream messages, two of the largest batches
(515 messages each at 1920×1080), and 16 MiB, assuming the largest packet of
the frame size: the gateway queues 2048 messages and 16 MiB for one viewer
and is sized for two such batches and room for everything else. So at
1920×1080 a third or fourth batch goes out only while the ones in flight are
small; at 1280×720 four full ones fit. The run drives the same
`Tail` and list calls without leases or a socket: two packets in flight
confirmed in order (the second referencing a tile only the unconfirmed first
one defined), an unchanged frame behind an unconfirmed one, a receiver that
lost its cache and rejects the older of two, a reset between two, stale and
out-of-order ACKs, a demoted window and a disconnect, at 1280×720, 1365×767
and 1920×1080. Then the same with a window of four: four packets confirmed in
order, a rejection and an out-of-order ACK at each of the four depths, the
message budget beside an unconfirmed refresh (a third packet fits except at
1920×1080), a disconnect with four in flight, and, with the tile history, a
tile that leaves and returns while every packet that moved it is unconfirmed.
The receiver applies packets in arrival
order, applies nothing but a refresh after a failure, and checks every pixel.
The report has the counts and a digest of all bytes written per geometry; the
Docker build runs it for every tail variant and requires equal digests. It
accepts `--tail-variant`. On hardware it would lease real frames like `--tail`
does; **that has not been run**, and nothing in it is timed.

`--tail-history` is the evidence run for the tile history
(`BPANE_GPU_TILE_HISTORY=1`, default `0`; anything else is an error), which is
described with its reasoning in the
[cache notes](../../docs/GPU_CACHE_ENCODING.md#tile-history). With it the
worker binds a sixth buffer, an atlas of 1024 tiles of 64×64 pixels, and a
tile of the reference frame that loses its cache entry is copied there instead
of being forgotten; classification then compares a changed tile with atlas
slots as well as with tiles on the screen. The pieces:

- `shaders/tail-common.glsl` holds all of it: the history entries behind the
  two metadata banks, the second lookup table and its order-independent
  insertion, `retires` (which tiles are kept, decided by one invocation a
  tile in the scan stage so that classification carries none of it) and
  `retain` (the copy, in the stream stage after everything that reads the
  history). The stage programs call these and are otherwise the ones they
  were; with flag 32 clear they take the paths they took before.
- `src/tail/history.rs` is the CPU's part: the next atlas slot, the oldest
  serial that may be referenced so that no reference can miss the viewer's
  cache, the serials that have settled, and the start of a running scroll.
  Its module documentation carries the argument for the reference rule, and
  `history_tests.rs` checks it against a model of the viewer's cache.
- `src/tail/client.rs`, the test peer, keeps the viewer's 8192 most recently
  used tiles, element by element inside a packet, instead of a ring of 1024.
- `src/tail/recall.rs` is the run: a sender with a history beside one
  without, the peer above, and every applied packet checked pixel by pixel,
  through a frame that leaves and returns, scrolls back by a whole tile and
  by 13 rows, a video region's exit, a lost packet, a full atlas, expired
  and unsettled tokens, forced fingerprint collisions and, with two packets
  in flight, a rejection, a reset, an out-of-order acknowledgement and
  another frame size. The run has no clock, so its tiles settle at once; the
  250 ms rule is covered by the ledger's unit tests and by one case in which
  nothing settles.

The report has the counts, the bytes of the leave-and-return and scroll cases
with and without the history, and a digest of all bytes written per geometry;
the Docker build runs it for every tail variant and requires equal digests.
It accepts `--tail-variant`. **It has not been run on hardware**, and nothing
in it is timed. The V3D compile statistics below were taken again with these
programs: every tail program keeps its thread count and compile strategy.

### Tail variants

The tail's stage list is selectable. Every variant must produce the same
packet bytes for the same frames; they differ only in GPU work.

| Variant | Stages |
|---|---|
| `lean` (default) | `tail-motion`, `tail-compare`, `tail-classify`, `tail-segments`, `tail-layout`, `tail-emit` |
| `base` | the original seven: `tail-index`, `tail-select`, `tail-analyze`, `tail-qoi`, `tail-scan`, `tail-clear`, `tail-pack` |
| `split` | `tail-motion`, `tail-compare`, `tail-classify`, then `base`'s last four |
| `dense` | `lean` with `tail-digest` for `tail-classify` and `tail-encode` for `tail-segments` |

- `tail-motion` is `tail-index` and `tail-select` in one workgroup: a lane
  loads its sample once and walks the 129 offsets.
- `tail-compare` only answers "does any pixel of this tile differ from the
  acknowledged image at the selected offset", with no shared memory, barrier
  or colour packing, and marks such a tile with the packet's serial. It is not
  dispatched for a refresh. `tail-classify` makes `tail-analyze`'s decisions
  and returns before its first pixel load for an unmarked tile; tiles that a
  stable video region crosses, and video repair, keep the per-pixel path.
- `tail-segments` encodes the same 256 QOI segments per tile without a
  per-invocation byte array or a division per pixel and stages whole words;
  `tail-layout` is `tail-scan` and `tail-clear` in one job; `tail-emit` places
  the staged words instead of assembling every output word from single bytes.
- `split` exists to rank the two halves separately on hardware.
- `dense` targets the frame in which most tiles change. `tail-digest` is
  `tail-classify` with shorter passes over a changed tile: the uniformity pass
  takes four pixels a step without a per-pixel branch; the fingerprint pass
  takes two, converts a texel to its bytes without `packUnorm4x8`, replaces
  the bounds branch by a zero term, and multiplies the sum of the terms once
  instead of every term. `tail-encode` is `tail-segments` with one path for a
  pixel that is not part of a run: the operation and its length are selected
  by value and appended at one place. Both stages read and write exactly what
  the ones they replace do, so the per-stage times of `lean` and `dense` in
  one `--tail-stages` run rank each replacement on its own.

`--tail-variant=<name>` selects the stages of `--tail`/`--tail-export` (the
report names them in `variant`); the pilot passes its `--tail-variant` through.
The live worker reads `BPANE_GPU_TAIL_VARIANT` from the display container's
environment. An unknown name is an error in both places, not a fallback. The
default is `lean` everywhere: the worker, the pilots and `compose.gpu.yaml`.

What the software build verifies, for every variant: on software Vulkan with
validation, the Docker build exports the full 72-step fixture with each
variant and requires the default's exact wire bytes, the video tile tests run
every variant and compare their packets, and the stage diagnostic compares its
frame pairs. That is correctness on llvmpipe, never speed.

What was run on hardware, on one Raspberry Pi 4 (V3D 4.2, Mesa 25.0.7), for
`lean`, `base` and `split`: `--tail-stages` reported identical packets from
all three for the fifteen pairs it had then; the `--tail` evidence run, 63
steps then, passed with `lean`; three live render-pilot runs with `lean` passed their pixel oracles.
Median completion time of the whole stage list in that diagnostic, in
milliseconds:

| Pair | 1280×720 `base` / `lean` / `split` | 1920×1080 `base` / `lean` / `split` |
|---|---|---|
| unchanged | 16.87 / 5.31 / 5.39 | 34.55 / 10.51 / 10.60 |
| small change | 17.00 / 5.46 / 5.56 | 34.73 / 10.60 / 10.65 |
| scroll | 21.28 / 9.39 / 10.77 | 41.80 / 16.77 / 18.83 |
| noise in one tile | 17.29 / 5.51 / 5.90 | 35.08 / 10.68 / 11.09 |
| refresh | 38.98 / 26.66 / 34.34 | 83.56 / 56.41 / 73.70 |

These are latencies of an isolated worker on synthetic frame pairs on that one
device: they are not frame rates, include no browser sharing the GPU, and say
nothing about other devices or driver versions. A frame in which every tile
changes still costs tens of milliseconds, most of it in `tail-classify` and
`tail-segments`. The cache lookup's way order depends on the order in which
invocations insert, as it always did; software execution makes it repeatable,
hardware need not, so two hardware runs of even one variant could choose a
different, equally valid cache reference for duplicated tiles. That did not
occur in the runs above.

`dense`, the `changed` and tile-scroll pairs, the fixture's three tile-scroll
steps and the scaled limit of the motion vote came after those runs: they are
verified on software Vulkan only. With the scaled limit and without the new
steps, every variant still exported the earlier fixture's exact bytes, so no
existing step changed; the new steps append to it. On one Raspberry Pi 4
`dense` has since passed the 72-step evidence run and completed the `changed`
pair in 28.4 ms where `lean` took 32.4 ms at 1280×720 (digest 9.8 against
classify 13.2 ms, encode 9.7 against segments 10.2 ms), and 60.8 against
69.5 ms at 1920×1080. In that stage diagnostic and in two evidence runs of
`lean`, one tile-scroll packet differed by one tile sent encoded instead of
as a cache reference, between variants and between runs of the same variant:
with exact pixels each time. That is the insertion-order dependence described
above showing as a lookup that misses; it costs bytes, not correctness, and
has not been made deterministic. Its fingerprints
never leave the GPU, so the wire comparison shows that `dense` is consistent
with itself and emits the default's bytes for the fixture, not that each
fingerprint equals `tail-classify`'s; that equality rests on the arithmetic
(a sum of products by one constant is the product of the sum, and both texel
conversions return the stored byte).

The shaders were shaped against the instruction and thread counts that
Mesa's V3D compiler reports for them (`VK_KHR_pipeline_executable_properties`
on a no-op DRM device, no hardware). The optional, ARM64-only target
reproduces them with the image's own Mesa package and exports the report, the
final NIR and the QPU assembly of every tail program:

```sh
docker build -f Dockerfile.gpu-dummy --target vulkan-v3dv-statistics --output "type=local,dest=$directory" .
```

It preloads Mesa's `libv3d_noop_drm_shim.so` and a few lines answering the
kernel parameters that shim lacks (`tools/v3dv-statistics`), creates the
pipelines and dispatches nothing. It fails if one of `lean`'s or `dense`'s
per-tile or motion programs no longer compiles to four threads. No default target or CI
job builds it.

The statistics are properties of the compiled programs, not timings:
`tail-analyze` compiles to a two-thread program whose
comparison loop is not unrolled, `tail-compare` to a four-thread one whose
whole body executes roughly a tenth of the instructions of that loop, by
count in the generated code. By the same count, for one invocation's sixteen
pixels, `tail-digest`'s uniformity pass is about 260 instructions against
`tail-classify`'s 680 and its fingerprint pass about 840 against 1560, and
`tail-encode` spends about 160 on a pixel that needs an operation against
`tail-segments`'s 280. A four-pixel fingerprint step would be shorter still
but compiles to two threads. A store of four words at once is what forces two
threads, hence `set_work`/`set_metadata` in `tail-common.glsl`. The tile
history was shaped the same way: deciding inside `tail-classify` and
`tail-digest` which tiles are kept cost each of them two of its four threads,
so that decision is made in the scan stage, and its copy loop has a bound
that is no constant because the unrolled loop took `tail-emit` and
`tail-pack` off the compiler's default strategy.

The harness uses a new labelled, network-disabled, read-only UID10000 container,
512 MiB memory, 128 PIDs, low CPU shares and only the V3D render node. It checks
exact identity before actions, uses a 90-second workload deadline, checks host
pressure between phases, removes only its own container, and verifies pre-existing
service identities/start/restart records. Sharing the physical GPU still means a
driver fault or GPU contention could affect other clients. This is not hardware
fault isolation. All host-specific reports remain private, outside the repository.

## Evidence and comparison contract

The matrix includes 1280×720, 1365×767 and 1920×1080. Each size tests unchanged
textured content, a 24×24 change, a full solid replacement, a last-pixel one-level
colour change, and a 13-pixel scroll with a fixed header and independent overlay.
Every case has two warm-ups and eight measured rounds for the complete Vulkan
pipeline and an almost-empty shader using the same final submission/readback path.

The CPU oracle independently predicts changed tiles, stable compact order, Fill
colours, Raw slot assignment, every gathered pixel, padding and counts. Real X11
source/destination frames also receive full GL pixel oracles after each entire
timed case. Failure, partial matrices, invalid timings and validation errors are
not accepted as performance evidence.

These are repeated immutable-pair measurements. Fixture drawing/acquisition/
import, producer-fence draining, pipeline creation/recording and CPU correctness
checks are outside the reported processing span. Acquisition/import and preparation
wall times are reported separately. A live implementation must queue acquisition
and processing together, not copy this intrusive producer-draining test boundary.
Final output readback includes completion wait and occupied-payload memcpy.
`cpuMs` measures only the calling thread, not driver workers, kernel/Xorg work or
total-system energy. Software Vulkan rendering workers are especially excluded.

The hardware run also measures the existing GLES reference and positive-probe
comparisons on the same imported image pair, **after** Vulkan completes and
releases foreign ownership. The earlier GLES-first order intermittently missed
changed tiles; full source reads before processing masked that race. In the
pinned V3D source, the EGL native input fence is consumed by render-job submission,
but CSD submission waits the local output sync object rather than consuming that
input fence. Vulkan's explicit semaphore wait now establishes readiness without
CPU pixel reads or sleeps. This is a fixed-order component comparison, not a
balanced API benchmark or proof that standalone GLES lease consumption is safe.
Those GLES kernels produce only a 64-byte dirty
mask; Vulkan additionally classifies, compacts and gathers. The workloads and
dispatch layouts differ, so this is a useful component comparison, **not proof
that changing the API alone produces a particular speedup**. Eight samples are
exploratory, not a robust tail-latency estimate. No browser FPS is inferred.

## Remaining integration gates

Real frame turnover, resize/lifecycle recovery under load, explicit consumer
completion transfer back to the producer, GPU content-cache/moved-region reuse,
client acknowledgement/recovery, compression and viewer transactions are separate
work. In particular, compaction alone does not recognize scrolled cached pixels:
the scrolling fixture may gather most of the frame. Preserve the existing reuse
stack when integrating; do not replace it with full-frame video.

GPU lossless encoding is not implemented by labelling Raw gathering an encoder.
Measure it separately against the existing CPU codecs. No production promotion,
new listener, host package installation or public-repository push follows from a
successful component test.

## Initial Raspberry Pi 4 result

V3D 4.2, Mesa 25.0.7, Xorg 21.1.16, real exported UIF leases. The final ordering
passed one Khronos-validation run and two separate clean runs across all fifteen
cases, including exact gathered-pixel/edge-padding oracles. The existing lease
lifecycle/scroll suite also passed with the UIF allocator. No Chromium, production
display or browser tabs were used. Pre-existing service identities/start/restart
records were unchanged and all owned test containers were removed.

Ranges below are the two clean **per-run medians**, eight measured samples per
case per run. They include submission, final completion wait and copying occupied
output, but exclude fixture/import/producer preparation and correctness checks.
The Pi remained an active shared host, not an idle or clock-locked benchmark;
the disposable consumer used the low CPU shares described above:

| Case | 1280×720 | 1920×1080 | Final readback bytes |
| --- | ---: | ---: | ---: |
| Unchanged textured frame | 6.47–6.68 ms | 14.32–14.86 ms | 16 |
| One 24×24 patch | 6.45–6.94 ms | 13.89–14.70 ms | 16,416 |
| Full solid replacement | 6.61–6.76 ms | 14.24–14.63 ms | 3,856 / 8,176 |
| Non-aligned scroll + overlay | 22.24–25.54 ms | 46.25–46.62 ms | 3,936,016 / 8,364,016 |

Calling-thread CPU medians for the first three cases are approximately
0.09–0.19 ms. This is **not** total-system CPU. For scroll, raw-output copying
alone takes 7.21–10.12 ms at 720p and 17.03–17.29 ms at 1080p; the GPU work and
completion wait also increase. CPU-free intermediate stages have been achieved,
but keeping the CPU out of large raw-payload handling has **not**.

For context, the GLES reference dirty-mask-only kernel on these same UIF images
takes 12.18–12.51 ms for unchanged 720p and 26.70–26.78 ms at 1080p; its positive
probe variant takes 9.55–9.76 ms and 21.37–21.39 ms. This is not the production
baseline, not the same amount of work, and not evidence of a universal speedup:
GLES can stop early for changed tiles, whereas the current Vulkan classifier also
checks uniformity and gathers Raw payloads. No main-branch end-to-end comparison
has been performed here. Neither a 5 ms 1080p target nor full GPU encoding has
been reached.

Before assigning the observed completion time to shader execution, use the
[stage/CPU/synchronization audit](../../docs/GPU_STACK_AUDIT.md). It compares
single waits and batches, removes classification in a separate exact-diff kernel,
measures whole-process CPU, and optionally reads per-client kernel engine/job
counters without inserting timestamp-query commands.

GPU-side cached-content reuse and compact encoding **before** host output access
remain integration requirements, with separate producer/compute/encode/output measurements.
Moving uncompressed scrolling frames through this pipeline is not a replacement
for BrowserPane's existing tile/cache stack. Retain its recovery semantics.

Primary references: [DRM modifier import](https://docs.vulkan.org/refpages/latest/refpages/source/VkImageDrmFormatModifierExplicitCreateInfoEXT.html),
[FD memory ownership](https://docs.vulkan.org/refpages/latest/refpages/source/VkImportMemoryFdInfoKHR.html),
[sync-file import](https://docs.vulkan.org/refpages/latest/refpages/source/VkImportSemaphoreFdInfoKHR.html),
[V3DV indirect dispatch](https://gitlab.freedesktop.org/mesa/mesa/-/blob/mesa-25.0.7/src/broadcom/vulkan/v3dv_cmd_buffer.c#L4401),
[V3D linear sampler shadows](https://gitlab.freedesktop.org/mesa/mesa/-/blob/mesa-25.0.7/src/gallium/drivers/v3d/v3dx_state.c#L1109),
[shared-resource shadow refresh](https://gitlab.freedesktop.org/mesa/mesa/-/blob/mesa-25.0.7/src/gallium/drivers/v3d/v3d_resource.c#L1020),
[V3DV import padding](https://gitlab.freedesktop.org/mesa/mesa/-/blob/mesa-25.0.7/src/broadcom/vulkan/v3dv_device.c#L2210),
[V3D compute submission](https://gitlab.freedesktop.org/mesa/mesa/-/blob/mesa-25.0.7/src/gallium/drivers/v3d/v3dx_draw.c#L1567),
[native input-fence consumption](https://gitlab.freedesktop.org/mesa/mesa/-/blob/mesa-25.0.7/src/gallium/drivers/v3d/v3d_job.c#L648).
