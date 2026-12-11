# Rendering configuration

There are two deployment modes: the default CPU/Xorg baseline and the
**experimental custom Xorg/Vulkan pipeline**. The complete operator instructions
are in [README: rendering modes](../README.md#rendering-modes), including device
discovery, paired builds, enablement, validation, video options and rollback.

## Configuration contract

- `compose.yaml`: standard Xorg dummy display and software Chromium rendering;
  no graphics-device mounts or display sidecar.
- `compose.yaml` + `compose.gpu.yaml`: `BPANE_GPU_MODE=v3d`,
  `BPANE_X11_BACKEND=gpu-dummy`, `BPANE_GPU_TAIL=1`; selects
  `Dockerfile.gpu-dummy` target `gpu-live-display`.
- `BPANE_GPU_BROWSER_IMAGE` selects the matching browser derivative
  (default `browserpane-hermes-browser:gpu-local`). Build it with
  `Dockerfile.gpu` over the current base application.
- Device paths and groups come from `scripts/gpu-devices.sh`, run on the host.
  Both processes remain UID 10000 with narrowly mapped devices and no added
  capabilities. The sidecar has no network.
- The Chromium namespace sandbox stays active. The GPU scheduler shim is
  inherited by Chromium only, never the host/gateway/display processes.
  Readiness rejects software fallback, missing rasterization/compositing,
  GPU-process crashes and an unresponsive capture worker.
- `BPANE_GPU_STALL_FALLBACK` (browser service, default `1`): when the kernel's
  counters show that the GPU device stopped completing jobs, the browser
  container starts the CPU pipeline of `compose.yaml` instead, on the same
  profile, and logs `BPANE_GPU_FALLBACK reason=device-stalled
  rendering=software`. `0` starts nothing against such a device and is what
  measurements use. Nothing else selects the fallback, and any other value stops
  the container with status 64. A fallback session is healthy, but it is not a
  GPU session: `check-gpu.js` fails with `GPU_FALLBACK_ACTIVE`, and `/healthz`
  and `doctor.js` name it. The next container start on a working device is a
  GPU start again. See
  [software fallback](GPU_LIVE_TEST.md#software-fallback-of-the-browser).
- `BPANE_GPU_REFRESH_HZ` (display service, default `60`) is a lab setting: a
  whole rate from 10 to 59 that the display advertises to Chromium instead of
  60, or `auto`: 60 Hz for modes up to 1280×720 pixels and 30 Hz for larger
  ones. See [frame production](GPU_LIVE_TEST.md#frame-production-and-the-advertised-refresh).
- `BPANE_GPU_PRESENT_PACING` (both services, default `0`) is a lab setting:
  `1` starts Chromium without `--disable-gpu-vsync` and lets the capture worker
  pace present completion on the display, each frame waiting at most
  `BPANE_GPU_PRESENT_HOLD_MS` (display service, 20 to 500, default `100`). See
  [present pacing](GPU_LIVE_TEST.md#present-pacing-by-the-capture-worker).
- `BPANE_GPU_TAIL_VARIANT` (display service, default `lean`) selects the
  capture worker's stage list; `base` is the original one, `split` a lab mix
  and `dense` a shorter path for frames in which most tiles change. Every list
  emits the same bytes; an unknown name stops the worker. See
  the [worker's notes](../native/vulkan-lease/README.md#tail-variants).
- `BPANE_GPU_KEEP_WARM_MS` (display service, default `0`) is a lab setting:
  for that many milliseconds after a captured frame, at most 60000, the
  capture worker keeps the GPU from suspending. See
  [keeping the GPU awake](GPU_LIVE_TEST.md#keeping-the-gpu-awake-between-inputs).
- `BPANE_GPU_ACK_WINDOW` (display service, default `1`) is a lab setting: `2`
  lets the capture worker encode and send one tile batch while the previous
  one is unacknowledged, `3` and `4` two or three, for links with a long round
  trip. At 1920×1080 at most two full-frame batches are ever in flight. It
  needs the viewer and gateway of the same build, has no effect while a video
  region is active, and any other value stops the worker. See the
  [acknowledgement window](GPU_LIVE_TEST.md#acknowledgement-window).
- `BPANE_GPU_VIDEO_TILE_SPACING_MS` (display service, default `16`) is a lab
  setting: the least time between two tile captures while a hardware video
  region is steady, 16 to 1000 milliseconds. See
  [tiles beside a video](GPU_LIVE_TEST.md#tiles-beside-a-video-region).
- `BPANE_GPU_TILE_HISTORY` (display service, default `0`) is a lab setting:
  `1` lets the capture worker keep the tiles that leave the screen in GPU
  memory (16 MiB) and send them as cache references when they return, after
  comparing every pixel. Viewer, gateway and wire format are unchanged; any
  other value stops the worker. Software evidence only. See the
  [tile history](GPU_CACHE_ENCODING.md#tile-history).
- Only `dummy` and `gpu-dummy` are accepted X11 backends; both use the exact
  sole-output `DUMMY0` resize contract. GPU mode requires `gpu-dummy`.

The custom Vulkan path is opt-in and Pi 4/V3D-focused. GPU rendering alone does
not guarantee source-video decoding, outgoing-video encoding, faster pages or
lower total resource use. The CPU transport, driver submissions and viewer
decode work do not disappear.

See [live pipeline and recovery](GPU_LIVE_TEST.md),
[optional source-video decoder](GPU_VIDEO_DECODE.md),
[driver architecture](../native/gpu-dummy/README.md) and
[security boundaries](SECURITY.md). Performance checks must use one disposable
browser and compare the same geometry, workload, viewer and complete backend
resource accounting.
