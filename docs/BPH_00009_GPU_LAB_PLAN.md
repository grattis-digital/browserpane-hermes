# GPU mode laboratory: stability, rendering and protocol

Status: experimental laboratory track. The CPU/Xorg deployment stays the
default and the reference. Nothing here promotes the GPU mode, and no result
below is a claim about frame rate, bandwidth or other products.

User-requested scope: the remote viewer of a Raspberry Pi session is limited
mainly by Chromium rendering on the CPU. Make the opt-in custom Xorg/Vulkan
mode stable and fast, look again at its integration and wire protocol, evaluate
unconventional designs side by side, and keep the work as a laboratory.

## Invariants

- One persistent Chromium, shared by the viewer and Hermes; the sandbox stays
  on; no privileged container, new listener or host package change.
- Lossless tiles with acknowledged cache state remain the correctness base.
  Damage, scroll and motion information are hints that exact comparison or a
  full refresh can always repair.
- A design is adopted only after a matched measurement on the Pi with the pixel
  oracles passing; software-Vulkan and source reading rank candidates only.
- Hardware runs use disposable containers, synthetic content and a separately
  authorized window. The host is never changed as a side effect.

## What is established

- The Rust ports of the display driver, probes and Vulkan worker build, lint
  and pass their software fixtures, and have now passed every component gate
  on one Pi 4; see [first hardware results](#first-hardware-results).
- A Pi 4 can lose its GPU to a kernel fault in which no job completes until a
  reboot. The display now recognises that state and parks; see
  [stalled device](GPU_LIVE_TEST.md#stalled-gpu-device). An upstream kernel fix
  for the handler deadlock is reported for newer kernels; what makes jobs time
  out in the first place is not known. Runtime power management of the V3D
  device is one reported cause and is to be watched during hardware runs.
- In GPU mode the worker sends one frame and waits for the viewer's
  acknowledgement before it captures the next
  (`native/vulkan-lease/src/live/main.rs`). Frame period is therefore encode
  time plus viewer apply time plus one network round trip. On a wired LAN the
  wait was 12 to 14 ms for small frames and about 29 ms when every tile
  changed; see [second round](#second-round-pacing-and-a-leaner-compare).
- Chromium takes its frame rate from the refresh of the display mode and is
  not held back by anything downstream, because the launcher disables its swap
  interval. Read from source and confirmed by the refresh experiment below.
- Stock Chromium on X11 damages its whole window on every swap
  ([native damage](NATIVE_DAMAGE_METADATA.md)), so the worker compares complete
  frames. In the recorded component audit most of that cost is image fetches
  ([stack audit](GPU_STACK_AUDIT.md)).

## Scenarios evaluated

Five independent source-level reviews; none ran on hardware. Estimates are the
reviewers' and are not evidence.

| Area | Finding | Decision |
| --- | --- | --- |
| Kernel and driver stability | Handler deadlock is a known kernel defect; job-timeout cause open | Detect and park (done); capture reset counters and kernel log during every hardware run |
| Chromium on V3D | GPU raster asks for 8× MSAA on path-heavy content; the GPU process cannot raise its priority; the pilots ran at a low CPU weight | A/B on the Pi: MSAA 0 and 4, CPU weight, `RLIMIT_NICE`, raster threads (pilot settings exist) |
| Chromium Vulkan presenter | May submit partial damage on X11 through incremental present; unverified on V3DV, highest crash exposure | One isolated probe after the baseline; not a default |
| Damage-directed analysis | The driver already tracks damage per lease slot; useful only once a producer submits partial damage | Build after a damage-submitting producer is shown to work |
| Owned Wayland compositor | Stock Chromium submits partial damage and dmabufs on Wayland; removes Xorg, glamor and one copy; large host and oracle rework; V3DV import of Chromium's buffers unknown | Protocol-trace probe with an existing headless compositor first; no compositor code until the import question is answered |
| No display server (screencast, headless frames) | CPU readback of every frame, lossy, loses the shared visible browser | Dropped |
| Stop-and-wait acknowledgement | Limits frame rate by round-trip time; unchanged frames were also sent and awaited | Unchanged frames are no longer sent (done, unmeasured); credit window below |
| Worker robustness | No defect found against the C original; loops bounded by GPU-written values; a video-thread timeout ends the session | Loop bounds clamped (done); the others follow the baseline |

## First hardware results

One Raspberry Pi 4 (8 GB, V3D 4.2, a distribution kernel that lists the
timeout-handler fix), freshly booted, the production browser stopped for the
window, a wired LAN and one viewer. Synthetic fixture page at 1280 pixels
wide. Single device, few runs: these numbers locate costs; they are not a
product claim and do not transfer to other hosts, pages or networks.

**Component gates.** The display pilot (plain, benchmark, native damage, lease,
shader comparison) and the Vulkan pilot (pipeline, tail state machine, audit,
stage timing) all passed on V3D with exact pixels. No job timeout, reset or
stalled queue was observed in about 23,000 compute and 16,000 render jobs.

**End to end.** Keyboard to readable viewer pixel, p50/p95 in milliseconds,
twenty samples per phase; batches are tile batches that reached the viewer
during a stock workload of fixed length.

| Mode | Sparse update | 32 px scroll | 64 px scroll | Cached return | Scrollbar drag batches | Animation batches |
| --- | --- | --- | --- | --- | --- | --- |
| CPU, three runs | 29–34 / 37–52 | 53–61 / 63–73 | 53–57 / 67–84 | 53–56 / 60–76 | 13 | 96–97 |
| GPU, three runs | 50–51 / 57–60 | 67–69 / 75–77 | 73–77 / 84–95 | 76–79 / 87–96 | 8 | 10–11 |

The GPU mode works but is slower than the CPU mode on this page, and far
slower under continuous motion. `--gpu-rasterization-msaa-sample-count=0` and
a higher CPU weight with `RLIMIT_NICE` changed nothing measurable (one run each).

**Where the time goes.** The worker's own log attributes a mean of 40 ms per
frame to its encode span in the live run (maximum 245 ms) and 13 ms to waiting
for the acknowledgement. The same encode on an otherwise idle GPU:

| Frame pair | 1280×720 | 1920×1080 | Largest stage |
| --- | --- | --- | --- |
| Unchanged or small change | 17 ms | 35 ms | analyze: 15 ms and 32 ms |
| Scroll | 21 ms | 42 ms | analyze, then QOI |
| Full refresh | 39 ms | 84 ms | analyze and QOI about equal, pack 5 ms and 11 ms |

The older plain comparison of the same two frames completes in 6 ms and 13 ms,
so the analyze stage costs about two and a half times a comparison even when
nothing changed. Why is not yet known.

**Wasted frames.** Kernel job counters sampled during the animation workload:
Chromium submitted about 87 render jobs per second and kept the render queue
busy for 59 % of the time, the worker's compute jobs were busy for 60 % of the
time, and about four frames per second reached the viewer. A worker frame then
cost roughly eight times its idle-GPU time. Chromium renders many frames that
are never captured, and they compete with the capture for the one GPU.

## Second round: pacing and a leaner compare

Same device, boot, network and page as above; the same caution applies. Each
row is one setting changed against the row above it or against the first
results. Ranges are across the runs named; a single number is a single run.

**A leaner compare.** The analyze stage compiled to about 1,800 instructions on
two of the four available shader threads and repeated most of its work for
every pixel pair. The `lean` stage list puts a small difference pass first and
classifies only tiles it marked; see the
[worker's notes](../native/vulkan-lease/README.md). It emitted the same bytes
as the original stages in all fifteen timed frame pairs on V3D and passed the
63-step state machine with exact pixels.

| Frame pair, original / lean | 1280×720 | 1920×1080 |
| --- | --- | --- |
| Unchanged or small change | 17 / 5.3 ms | 35 / 10.5 ms |
| Scroll | 21 / 9.4 ms | 42 / 17 ms |
| Full refresh | 39 / 27 ms | 84 / 56 ms |

**Pacing.** With the original stages:

| Setting | Animation batches | Sparse update p50 | Render queue busy | Worker jobs busy |
| --- | --- | --- | --- | --- |
| As before (60 Hz, no swap interval) | 10–12 | 50–52 ms | 56–57 % | 56–58 % |
| Advertised refresh 30 Hz | 46 | 56 ms | 16 % | 34 % |
| Advertised refresh 20 Hz | 32 | 72 ms | 9 % | 21 % |
| Swap interval kept, no pacing | 5 | 51 ms | 64 % | 65 % |
| Present paced by the worker | 39 | 50 ms | 34 % | 55 % |

A lower advertised refresh confirms the diagnosis and is not the mechanism to
keep: it is a fixed ceiling that adds latency to a single change. Keeping the
swap interval without pacing is worse than before. Pacing by the worker
delivered three times the frames without that latency; in one run 81 of 195
presents waited for the worker, 52 ms on average, and none parked.

**End to end with the lean stages.** Four runs without pacing, five with:

| Mode | Sparse update | 32 px scroll | 64 px scroll | Cached return | Scrollbar drag batches | Animation batches |
| --- | --- | --- | --- | --- | --- | --- |
| CPU, three further runs | 30–33 | 53–57 | 52–55 | 51–57 | 13 | 96–97 |
| GPU, lean | 38–42 | 55–58 | 64–67 | 65–68 | 10–11 | 86–90 |
| GPU, lean, paced | 37–40 | 55–60 | 64–65 | 64–66 | 12–14 | 85–94 |

Latencies are p50 in milliseconds. The GPU mode went from clearly slower to
within 5 to 12 ms of the CPU mode on this page and to about the same number of
animation batches. With the lean stages the worker keeps up with Chromium on
this page, so pacing changes little here. Why a tile-aligned scroll and a
cached return cost about 10 ms more than a half-tile scroll in GPU mode, and
not in CPU mode, is open.

**Heavier pages.** The pilot's opt-in heavy workloads change most of the
viewport on every frame for about three seconds. Two runs per mode; GPU with
the lean stages and pacing. Batches reaching the viewer per second, and mean
CPU cores of the browser container (which holds Chromium, the host and the
gateway) plus the display container:

| Workload | CPU mode | GPU mode | CPU cores, CPU mode | CPU cores, GPU mode |
| --- | --- | --- | --- | --- |
| Composited layers | 13.0–13.2 | 12.9–13.4 | 1.8 | 1.1–1.3 |
| Full-viewport canvas | 14.1–15.0 | 9.6 | 2.8 | 1.1–1.3 |
| Full repaint of text cards | 12.2–12.5 | 6.8–7.9 | 3.2–3.3 | 1.8–2.1 |
| Sustained scroll of dense content | 26.5–27.0 | 17.7–19.0 | 2.0 | 1.5 |

Without pacing the layers workload delivered 19 batches where the paced runs
delivered 39 to 41, so pacing matters once the page is heavy. The GPU mode
uses a third to two thirds less CPU and is not faster. Both modes are limited
by the lossless path: every frame is 0.3 to 1 MB of tiles. In GPU mode the
worker's spans for these frames were 33 ms to encode, of which 2 to 4 ms
waiting for the display's copy, 3.5 ms to write and 29 ms waiting for the
acknowledgement, one after the other.

No job timeout, reset or stalled queue in about 67,000 compute and 79,000
render jobs since boot.

## Third round: scroll vote, acknowledgement window and keeping the GPU awake

Same device, boot, network and page; the same caution applies.

**Whole-tile scroll.** The motion vote wanted three quarters of its samples to
match whatever the offset, although the rows an offset exposes cannot. Under
the static rows of a browser's own interface a 64-row scroll fell short, every
tile was fingerprinted, and the frame went out as cache references. With the
limit scaled to the rows an offset can explain, the 64-pixel scroll phase used
a scroll copy in 20 of 20 batches instead of none and its p50 went from
64–67 ms to 53–59 ms in eight of nine runs (CPU mode 52–55 ms). The ninth run
had latency outliers in every phase, up to 170 ms at p95, that a repeat with
the same settings did not show; their cause is not known. The scroll back
over seen content still used a scroll copy in 11 of 20 batches and stayed at
62–65 ms.

**A shorter path for frames in which most tiles change.** The `dense` stage
list, timed in isolation against `lean` on a pair in which every tile differs:
28.4 against 32.4 ms at 1280×720, 60.8 against 69.5 ms at 1920×1080. It passed
the 72-step state machine with exact pixels. In these runs one tile-scroll
packet differed by one tile encoded instead of referenced, between stage lists
and between two runs of the same list: the cache lookup depends on the order
in which GPU invocations insert. Pixels were exact; bytes are not repeatable
there.

**Acknowledgement window.** With a window of two the worker captures and
encodes the next frame while one is in flight. Heavy workloads, batches
reaching the viewer per second:

| Workload | CPU mode, five runs | GPU, paced, four runs | GPU, paced, window 2, one run | GPU, paced, window 2, `dense`, two runs | GPU, window 2, not paced, one run |
| --- | --- | --- | --- | --- | --- |
| Composited layers | 12.5–13.2 | 12.4–13.4 | 18.4 | 20.4–21.1 | 9.5 |
| Full-viewport canvas | 14.1–15.0 | 9.6–10.0 | 17.6 | 18.2–19.7 | 8.9 |
| Full repaint of text cards | 11.9–12.5 | 6.8–7.9 | 11.4 | 11.5–12.6 | 11.2 |
| Sustained scroll of dense content | 26.5–27.0 | 17.7–19.7 | 25.7 | 25.4–25.6 | 24.3 |

With pacing, the window and the `dense` stages the GPU mode delivered about
1.6 times the CPU mode's batches on composited layers and 1.3 times on the
canvas, and the same on the repaint and the scroll, using 1.6–1.9, 1.8–2.1,
2.2–2.5 and 1.7–1.8 CPU cores where the CPU mode used 1.8, 2.8, 3.2 and 2.0.
The worker wrote about seven of ten packets while an older one was
unacknowledged and its wait before a capture fell from about 25 ms to 1 to
2 ms. Without pacing the window is harmful on the two workloads Chromium can
render fastest: it then produces about 40 frames per second and four of five
are never taken. The window does not open at 1920×1080 and rarely at 1365×767,
because two full batches exceed the gateway's queue of 512 messages for one
viewer; these runs were 1280 pixels wide.

**Inputs after a pause.** The V3D device suspends about 100 ms after its last
job. An input after a 300 ms pause cost about 17 ms more in GPU mode and
nothing more in CPU mode; the worker's keep-warm window removes it. See
[keeping the GPU awake](GPU_LIVE_TEST.md#keeping-the-gpu-awake-between-inputs).
With pacing, the window of two and a 3 s keep-warm window, paused inputs
measured 42, 58, 59 and 65 ms for the four latency phases in one run, against
33, 55, 55 and 54 ms in CPU mode.

No job timeout, reset or stalled queue in about 127,000 compute and 163,000
render jobs since boot.

## Ordered work

1. **Decide the defaults.** Pacing, the window of two and the keep-warm window
   are opt-in. They belong together: the window needs pacing on heavy pages.
   Before any becomes a default they need a soak on a real session, a second
   device, a slow or lossy link and a viewer on a slow client.
2. **Open the window at larger sizes.** The bound is the gateway's message
   count per viewer, not bytes. Count what is in flight instead of assuming
   full batches, or raise the gateway's bound with a patch.
3. **Pace the producer.** Done as two opt-in settings; see
   [present pacing](GPU_LIVE_TEST.md#present-pacing-by-the-capture-worker).
   Open: whether releasing a present when the worker has finished its GPU
   work, instead of when it acquired the frame, avoids render and compute jobs
   overlapping; whether pacing should become the default.
4. **Fixed cost.** Done for unchanged and sparse frames with the `lean`
   stages, now the default. `dense` takes about an eighth off a frame in
   which every tile changes; that frame still costs 28 ms at 1280×720, split
   about evenly between fingerprinting and encoding.
5. **Stop redrawing everything.** A producer that submits partial damage
   (Chromium's Vulkan presenter, Wayland, or the source-only Chromium patch)
   would let the worker skip undamaged tiles entirely. No stock X11 GL
   configuration does; read from source.
6. **Motion mode.** Sustained full-viewport change costs 4 to 16 MB per second
   as lossless tiles in either mode. Carrying it through the hardware H.264
   encoder and repairing with lossless tiles at rest is the only candidate
   that addresses the byte volume. Decide after the encoder cadence probe has
   run on the device.
7. **Scroll back over seen content.** It is taken as a scroll in about half
   the batches and is 10 ms slower than CPU mode. Make the cache lookup
   independent of insertion order while there.
8. **Per-frame bookkeeping.** Cache imports per lease slot and pre-record
   commands; lease the presented buffer instead of a copy of the root (2 to
   4 ms per frame). Small next to the items above.

Later candidates, not scheduled: a motion mode that carries large-area scrolling
through the existing hardware video region, a persistent sender-side tile
dictionary, scroll hints from the page, transport tuning, and a shader cache
that works inside Chromium's GPU sandbox.

## Evidence rules

Follow the [render pilot contract](../scripts/render-pilot/README.md): matched
images and workload, repeats, failed runs retained, component timings never
presented as end-to-end results. Private reports, addresses and logs stay
outside the repository.
