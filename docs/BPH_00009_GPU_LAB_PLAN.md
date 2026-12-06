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
  time plus viewer apply time plus one network round trip. This is read from
  the code; its effect on a real link has not been measured.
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

## Ordered work

1. **Pace the producer.** Chromium must not render faster than the capture can
   take frames. Establish what paces it today and make the capture the clock.
   This is the largest measured loss.
2. **Halve the fixed cost.** Bring the analyze stage to the cost of a plain
   comparison for unchanged tiles; then the refresh path (QOI, pack). Every
   variant must reproduce the software fixture's bytes; only V3D ranks them.
3. **Stop redrawing everything.** A producer that submits partial damage
   (Chromium's Vulkan presenter, Wayland, or the source-only Chromium patch)
   would let the worker skip undamaged tiles entirely.
4. **Motion mode.** Evaluate carrying sustained large-area motion through the
   hardware H.264 encoder and repairing with lossless tiles at rest.
5. **Acknowledgement window.** Let the worker encode against the last sent
   frame and treat acknowledgements as credit for a small number of frames,
   with a byte cap. A rejected or missing acknowledgement already drops
   everything pending and forces a refresh, so the recovery rule is unchanged.
   Needs the viewer to track more than one pending frame and the video
   authorization to stay on real acknowledgements. Measure with injected delay.
6. **Per-frame bookkeeping.** Cache imports per lease slot and pre-record
   commands. Small next to the items above.

Later candidates, not scheduled: a motion mode that carries large-area scrolling
through the existing hardware video region, a persistent sender-side tile
dictionary, scroll hints from the page, transport tuning, and a shader cache
that works inside Chromium's GPU sandbox.

## Evidence rules

Follow the [render pilot contract](../scripts/render-pilot/README.md): matched
images and workload, repeats, failed runs retained, component timings never
presented as end-to-end results. Private reports, addresses and logs stay
outside the repository.
