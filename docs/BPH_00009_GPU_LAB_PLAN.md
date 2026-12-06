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
  and pass their software fixtures. **They have not yet run on V3D.** That
  qualification is the first hardware step; the earlier Pi figures in this
  repository belong to the C predecessors.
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

## Ordered work

1. **Qualify on the Pi.** Display, lease and Vulkan pilots, then the render
   pilot in `cpu` and `gpu-tail` mode with the same images. Record the kernel's
   job counters before and after every run. A failed gate stops the sequence.
2. **Assign the time.** The worker now reports wait, acquire, encode, write and
   acknowledgement spans per interval. Add the missing host, gateway and viewer
   spans only where the worker's numbers leave the remainder unexplained.
3. **Chromium settings.** One setting per pair of runs, through the pilot's
   allow-listed experiment settings. Keep a setting only if the keyboard-to-pixel
   distribution improves with unchanged pixel oracles and crash count.
4. **Acknowledgement window.** Let the worker encode against the last sent
   frame and treat acknowledgements as credit for a small number of frames,
   with a byte cap. A rejected or missing acknowledgement already drops
   everything pending and forces a refresh, so the recovery rule is unchanged.
   Needs the viewer to track more than one pending frame and the video
   authorization to stay on real acknowledgements. Measure with injected delay.
5. **Per-frame cost.** Cache imports per lease slot and pre-record commands;
   restrict the QOI and pack stages to listed tiles; pack by word. Each must
   reproduce the software fixture's bytes exactly.
6. **Damage producers.** The Vulkan-presenter probe and the Wayland trace
   probe, in disposable containers. Their result decides whether
   damage-directed analysis and a compositor are worth building.

Later candidates, not scheduled: a motion mode that carries large-area scrolling
through the existing hardware video region, a persistent sender-side tile
dictionary, scroll hints from the page, transport tuning, and a shader cache
that works inside Chromium's GPU sandbox.

## Evidence rules

Follow the [render pilot contract](../scripts/render-pilot/README.md): matched
images and workload, repeats, failed runs retained, component timings never
presented as end-to-end results. Private reports, addresses and logs stay
outside the repository.
