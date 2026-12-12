# Explicitly authorized Pi-to-viewer measurement

Operator-only laboratory, not a deployment command or CI integration. This starts
one disposable Chromium on an owned bridge and optionally one network-free GPU
custom Xorg/Vulkan sidecar. It never attaches to the live browser, Hermes, a saved
profile or a host display. Supported modes are `cpu` and `gpu-tail` only.

The viewer runs in a fresh sandboxed local Chrome process. The synthetic page
uses trusted viewer keyboard events to change a small marker or scroll 32/64 px.
Timing starts at that viewer's actual key event and ends when the expected marker
**and** content pixels are readable in its real compositor. This covers the
normal input, Chromium, X11 capture, damage/tile/cache, gateway, QUIC and viewer
path. It is not native-wheel/smooth-scroll latency or physical monitor scanout.
The rAF observer and tiny GPU readbacks add measurement overhead/quantization.

Reuse **exactly one Pi tab**: the existing startup `about:blank` tab. Diagnostics
never create another tab or open `chrome://gpu`; GPU information comes from CDP.
Installation, fixture inspections and GPU-status calls require one page, and
the report retains its `tabState` identity. An extra or replacement tab fails the
run instead of being silently closed/retargeted to hide its resource impact.
These are checkpoint assertions, not continuous target monitoring. The separate
local viewer also creates only one page. Never reuse or close production tabs.

Keep the existing scroll/recovery and display-control integration tests. A few
marker samples cannot prove whole-frame correctness, cache recovery, video-region
ownership, HiDPI behavior or transient artifact freedom. Quiescent full-surface
X11/viewer comparisons run separately, **outside** measured phase intervals. They
are truth checks, not the application's capture or transfer baseline.

## Preconditions and authorization

- Explicit permission for a disposable workload **and** two temporary LAN ports
  (HTTPS TCP and WebTransport UDP), restricted to one approved client IPv4.
- Trusted Linux/Docker operator with sudo; existing iptables `DOCKER-USER` hook.
  Do not use on an nftables-only backend without a separately reviewed adapter.
- ARM64 browser GPU-derivative and custom GPU live-display images built from the same current
  source. Use immutable image IDs. When transporting between image stores, compare
  architecture, OS, full Config and RootFS; exported/imported IDs may differ.
- At least 1 GiB host memory remains available, temperature below 78°C. Each
  browser has a 1536 MiB cgroup limit, display 768 MiB, no swap allowance, no CPU
  quota and low CPU shares. GPU allocations are not fully measured by cgroup RAM.
- Existing device paths must resolve to V3D render and VC4 (`vc4-drm`) display
  drivers; no host package/boot changes. Only GPU mode maps those two devices.

Prepare a **fresh private 0700** remote `/tmp/bph-render-pilot.XXXXXXXX` directory.
Copy this directory's reviewed Python and JavaScript modules
into its `code/` subdirectory (readable by UID10000); also copy the repository's
`runtime/host-runtime.env` and `runtime/chromium-seccomp.json` there. Do not copy
an operator `.env`, profiles, keys or Docker socket. Keep the parent private.

Prepare a private JSON file locally and remotely, using your own values:

```json
{
  "allowLan": true,
  "mode": "cpu",
  "hostIp": "192.0.2.10",
  "clientIp": "192.0.2.20",
  "tcpPort": 24490,
  "udpPort": 24433,
  "browserImage": "sha256:REPLACE_WITH_IMMUTABLE_ARM64_IMAGE_ID",
  "displayImage": "sha256:REPLACE_WITH_IMMUTABLE_ARM64_IMAGE_ID",
  "renderDevice": "/dev/dri/by-path/REPLACE_WITH_VERIFIED_RENDER_LINK",
  "displayDevice": "/dev/dri/by-path/REPLACE_WITH_VERIFIED_DISPLAY_LINK",
  "ssh": "operator@192.0.2.10",
  "remoteConfig": "/tmp/bph-render-pilot.XXXXXXXX/cpu.json",
  "viewerUrl": "https://192.0.2.10:24490/browser/",
  "samples": 20
}
```

The browser is created with `BPANE_GPU_STALL_FALLBACK=0`: on a GPU device that
stopped completing jobs it starts nothing, and the run fails instead of
measuring [software rendering](../../docs/GPU_LIVE_TEST.md#software-fallback-of-the-browser)
under a GPU label. A `gpu-tail` run also stops if its browser carries the
fallback marker.

The example addresses are documentation-only. For the matched GPU configuration,
use `"mode": "gpu-tail"`, another config filename, and **the same browser image**.
Run one pilot at a time, alternating CPU/GPU with repeat runs and cooling/load
checks. A pre-existing service inventory change fails the cleanup audit; it does
not grant permission to repair/restart that service.

Optional JSON booleans `damageReadback` and `captureTimings` both default to false;
strings and numeric lookalikes are rejected. Regional readback requires a matching
candidate image containing patch 0023. With timings on, reports are marked
`diagnosticOnly` and include bounded request/copy/history accounting. Keep these
runs separate from clean latency samples and compare flag-on/off with identical
images. See [damage-readback evidence](../../docs/DAMAGE_SCROLL_EXPERIMENT.md) for
units, limitations and why smaller pixel reads do not prove a GPU speedup.
`damageAnalysis` is a third independent default-false boolean for patch 0025's
classifier optimization. New diagnostic runs require a 0025-capable image and
include damage admission reasons and current/previous/reused/inactive hash counts;
see [the follow-up evidence](../../docs/DAMAGE_DIRECTED_ANALYSIS.md).

Seven further optional settings select a rendering experiment for a matched A/B;
each is recorded in the owner record and the report. `chromiumFlags` is a list
of at most eight flags from a fixed set: `--gpu-rasterization-msaa-sample-count`
(0, 2, 4, 8), `--num-raster-threads` (1–4), `--default-tile-width`/`-height`
(256, 384, 512, 1024), `--enable-zero-copy`,
`--enable-native-gpu-memory-buffers`, and `--gpu-program-cache-size-kb` and
`--gpu-disk-cache-size-kb` (16384, 32768, 65536) for Chromium's cache of
compiled GPU programs. Anything else is rejected before Docker is
touched, including sandbox, GL-backend and rasterization switches, which the
launcher or the GPU readiness check would refuse anyway. `cpuShares` (128
default, 512 or 1024) replaces the low weight of both disposable containers;
a higher weight takes CPU from the host's other services for the run.
`niceLimit: true` gives the browser container `RLIMIT_NICE` 28, so Chromium's
own request for a higher GPU-process priority can succeed without a capability.
`refreshHz` (60 default, a whole rate from 10 to 60 or `"auto"`, `gpu-tail`
only) sets `BPANE_GPU_REFRESH_HZ` on the display, which then advertises that
refresh, or with `"auto"` one by frame size, to Chromium; it needs a display
image that knows the setting, see
[frame production](../../docs/GPU_LIVE_TEST.md#frame-production-and-the-advertised-refresh).
`presentPacing` (`off` default, `vsync` or `paced`, `gpu-tail` only) selects an
arm of the [present pacing](../../docs/GPU_LIVE_TEST.md#present-pacing-by-the-capture-worker) experiment: `vsync` only starts
Chromium without `--disable-gpu-vsync`, `paced` also sets
`BPANE_GPU_PRESENT_PACING=1` on the display, with `presentHoldMs` (100 default,
20 to 500) as its hold time. Both images must contain the setting.
`tailVariant` (`lean` default, `base`, `split` or `dense`, `gpu-tail` only) sets
`BPANE_GPU_TAIL_VARIANT` on the display, selecting the worker's
[stage list](../../native/vulkan-lease/README.md); the wire bytes do not change.
`keepWarmMs` (0 default, at most 60000, `gpu-tail` only) sets
`BPANE_GPU_KEEP_WARM_MS` on the display; see
[keeping the GPU awake](../../docs/GPU_LIVE_TEST.md#keeping-the-gpu-awake-between-inputs).
`ackWindow` (1 default, or 2 to 4, `gpu-tail` only) sets `BPANE_GPU_ACK_WINDOW`
on the display: with 2 the worker may encode and send one tile batch while the
previous one is unacknowledged, with 3 or 4 two or three, see
[the acknowledgement window](../../docs/GPU_LIVE_TEST.md#acknowledgement-window).
Both images must be built from a tree that has the setting; the browser image
carries the viewer that acknowledges each batch separately.
`tileCodec` (`"zstd"` default, the bundle's setting, or `"qoi"`, `cpu` mode
only) sets `BPANE_TILE_CODEC` on the browser, and `tileGroup` (`false`
default, `true` or `"all"`, either mode) sets `BPANE_TILE_GROUP` to `off`,
`zstd` or `zstd-all`, see
[tile encoding](../../docs/CONFIGURATION.md#tile-encoding). Groups need a
browser image built from a tree with the setting, whose viewer offers them;
`"all"` needs one that knows `zstd-all` (it otherwise warns and sends no
groups).
`linkCongestion` (`"cubic"` default, `"bbr"` or `"new-reno"`) and
`linkUrgentStream` (`false` default, or `true`) set
`BPANE_GATEWAY_QUIC_CONGESTION` and `BPANE_GATEWAY_QUIC_URGENT_STREAM` on the
browser, see [the viewer link](../../docs/CONFIGURATION.md#viewer-link-quic).
`tileHistory` (`false` default, or `true`, `gpu-tail` only) sets
`BPANE_GPU_TILE_HISTORY` on the display: the worker then keeps the tiles that
leave the screen and sends them as cache references when they return, see
[the tile history](../../docs/GPU_CACHE_ENCODING.md#tile-history). It needs a
display image built from a tree that has the setting; the browser image is
unaffected.
`backgroundTabs` (`"throttle"` default, or `"run"`) sets `BPANE_BACKGROUND_TABS`,
`pauseHiddenViewers` (`false` default) sets `BPANE_GATEWAY_PAUSE_HIDDEN_VIEWERS`,
`videoStats` (`false` default) sets `BPANE_VIDEO_STATS` on the browser and the
display, and `hintHoldMs` (0 default, to 3000) sets `BPANE_CDP_HINT_HOLD_MS`;
see [CONFIGURATION.md](../../docs/CONFIGURATION.md).
`idleSuspendS` (0 default, or 10 to 120) sets `BPANE_IDLE_SUSPEND_AFTER_S`. The
pilot's viewer stays connected through every workload, so the browser does not
rest during them. With `restCheck: true` in the local config (it needs
`idleSuspendS`), the viewer then leaves for the idle time plus 25 seconds and
returns: the report's `rest` holds what the owner saw while the viewer was away
(`resting`: Docker's health verdict, the end of the health page, and the
counts and last lines of `BPANE_BROWSER_SUSPENDED` and
`BPANE_BROWSER_RESUMED`), the time until the returning viewer was connected at
its size (`returnMs`), a full pixel oracle after the return, and the same
owner record again (`after`). It gives no verdict of its own beyond that
oracle; see [IDLE_SUSPEND.md](../../docs/IDLE_SUSPEND.md).
Change one setting per pair of runs and keep images and workload identical.

`samplePauseMs` (local config only, 0 default, at most 2000) adds idle time
before every latency input and is recorded in the report. The default inputs
follow each other within about 50 ms, which keeps a GPU with runtime power
management awake; a pause longer than its autosuspend delay measures an input
that arrives at a suspended device instead.

`frameSize` (`"1280x720"` default, or `"1920x1080"`; any other value is
rejected) is the remote frame the viewer selects, and the size of every
full-surface comparison and of the latency observer's canvas. Set the same
value in the local and the remote file. The owner validates its own copy,
grabs exactly that size from X11 for the pixel oracle and never takes a size
from a request; the run stops before the viewer starts if the two files
differ, and a display that is smaller than the configured frame fails the
grab. The local viewer window grows with the frame (2040 × 1260 for the larger
one), because the viewer scales its canvas down when the window cannot hold
the frame, and the workloads need one CSS pixel per frame pixel. In `gpu-tail`
mode the closing resize check passes through 1024 × 768 and the other
supported size and ends on the configured one. A size other than the default
is recorded as `frameSize` in the report and in the owner record; with the
default both stay exactly as they were. `1920x1080` is rejected together with
`stockGpuWorkloads`, `stockGpuTrace` and `nativeDamageTrace`: their workloads,
traces and summaries are written for 1280 × 720. It can be combined with
`heavyWorkloads`, `captureTimings`, `damageReadback`, `damageAnalysis`,
`samplePauseMs` and the rendering experiments above. Copy the changed
`owner.py` and `run.py` into the owned `code/` directory; an older owner
ignores the key, and the viewer side then stops the run.

The larger frame is 2.25 times the pixels: one full-surface reply grows from
about 4.9 MB to about 11 MB of text, so the comparisons outside the measured
intervals take longer within the same owner deadlines, and memory use rises
under the same container limits. Do not pool results of the two sizes. Of the
heavy workloads, `canvas` and `repaint` fill the remote window and `scroll`
flows to its width, while `layers` keeps its fixed layer sizes and positions
and so covers a smaller share of the larger frame. Of the page workloads,
`images` lays out four columns of pictures instead of three, and `load` builds
the same elements but the larger window clips fewer of them.

`nativeDamageTrace` is a separate default-false boolean. It replaces the normal
latency phases with six finite CDP inputs on the token-checked synthetic page,
recording Chromium compositor/EGL events. Copy `diagnostic-cdp.ts`,
`native-damage-trace.ts`, `native-damage-summary.ts` and `xdamage-observer.ts` into the same `code/`
directory before starting. Geometry summaries retain no arbitrary layer args;
raw traces are private, bounded to 32 MiB/200,000 events and exported exclusively
through the owned container's mount namespace. Missing/malformed/buffer-lost
evidence fails the run. These traces are **not** production capture authority,
human-scroll benchmarks or latency results. See [native damage evidence and the
GPU-resident follow-up](../../docs/NATIVE_DAMAGE_METADATA.md).
The summary additionally recognizes the experimental custom Chromium marker
`NativeViewGLSurfaceEGL:SurfaceDamageSwap`. `eglDamageSwaps` reports its bounded
rectangles separately from ordinary `eglSwaps`, with explicit bottom-left EGL
coordinates and converted top-left Y. A marker proves neither successful
presentation nor reduced GPU work. This parser support does not install or
enable the [source-only Chromium patch](../../native/chromium-damage/README.md).

For an explicitly built custom Chromium image, add `customChromium` with exactly
`sha256` (the 64-digit lowercase hash of its packaged `chrome` binary) and
`surfaceDamage` (a JSON boolean). Both A/B runs must use the same immutable image
and hash; change only the boolean. This requires `mode: "gpu-tail"`. The custom image's
test-only launcher preserves other flags, defaults the feature off and refuses
ordinary non-test startup. No normal product image or Compose setting uses it.

Copy `custom_chromium.py`, `custom-chromium-check.ts` and `diagnostic-cdp.ts` into
the owned `code/` directory. Before measurements, the pilot verifies the actual
running executable path/hash, pinned build/version and effective feature flag;
an installed but unused binary fails. `nativeDamageTrace` additionally requires
`xdamage-observer.ts` and the compiled `bph-xdamage-observer` in the custom package.
This bounded observer reads XDamage rectangles only, never pixels, and runs only
during diagnostics. Its millisecond times are relative to its own start, **not**
a causal join with Chromium trace timestamps. The enabled diagnostic must contain
actual custom selective-swap markers; the disabled diagnostic must contain none.
Both custom diagnostic modes must also yield non-empty XDamage evidence.
Missing markers fail qualification rather than being reported as no improvement.

```sh
node --test test/render-pilot.test.ts
python3 scripts/render-pilot/test_firewall.py
python3 scripts/render-pilot/test_owner.py
node scripts/render-pilot/benchmark.ts /PRIVATE/config.json /PRIVATE/new-report.json
```

Reports are created exclusively, not overwritten. They contain host addresses,
ownership metadata and synthetic browser diagnostics: keep them out of Git/CI.
The Pi also retains private owner/failure records and imported test images.
`errors` holds the viewer page's uncaught errors and fails the run;
`viewerConsole` holds up to fifty of its console warnings and errors (a
failed stream read, a renderer fallback) and is recorded without a verdict.
Do not publish raw records as benchmark artifacts.

For stock-Chromium investigation, `stockGpuWorkloads: true` appends finite real
viewer wheel, native scrollbar and compositor-animation tests. Independently
enable `stockGpuTrace: true` to bracket each phase with discovered-category GPU/
compositor traces. Both default off; stock tracing rejects custom/native trace
mode and requires the stock workloads. Compare identical trace-off runs and
independent host-timing on/off runs. See [measurement contracts and limits](../../docs/STOCK_CHROMIUM_GPU_DIAGNOSTICS.md).
Run `npm test` and
`python3 -m unittest discover -s scripts/render-pilot -p 'test_*.py'` for the
local parser, ownership, process-churn and controller regressions before copying
the reviewed harness. These checks do not start LAN or live-profile workloads.

## Heavy rendering workloads

The default phases change a 24 px marker or scroll flat rows: almost free to
rasterize on a CPU, so they cannot show where GPU rendering should help.
`heavyWorkloads: true` (a JSON boolean, default false, recorded in the owner
record and in the report's `owner.features`) appends four finite workloads on
the same token-checked tab, after the default phases, the optional stock
workloads and the idle interval. The default phases and their numbers are
unchanged. Each workload is started by one real viewer key press and runs once
for about three seconds, followed by its settled full-surface oracle. The same
setting then runs the two [page workloads](#page-workloads) after these four,
which therefore run exactly as they do without them.

| Name (key) | What the remote page does | What it loads |
| --- | --- | --- |
| `layers` (`h`) | Eight large, overlapping, translucent layers with gradients, rounded corners and shadows, animated by transform and opacity for 3 s | Compositing; the layers are not repainted |
| `canvas` (`j`) | A viewport-sized 2D canvas redrawn in every animation frame for 3 s | Main-thread canvas drawing |
| `repaint` (`k`) | 24 text cards whose gradient and shadow change in every animation frame for 3 s | Paint and raster of every tile, the path the `chromiumFlags` raster settings tune |
| `scroll` (`l`) | A block of about 18,000 px of text, shadowed chips and scaled, rounded images, scrolled by 100 viewer wheel inputs over about 3 s: down, back up for a quarter of them, down again | Raster of newly exposed content, scroll reuse and the tile cache |

Content comes from fixed seeds; the images are drawn on a canvas in the page and
used as `data:` URLs. Nothing is requested from a network. A workload removes
everything it added, and `scroll` returns to the previous scroll position; a
page-side deadline does the same if frames stop or the controller disappears.

Each entry of the report's `heavyWorkloads` holds:

- `producer`: the remote page's own record. `frames` counts its
  `requestAnimationFrame` callbacks within `windowMs`, `intervalMs` is the
  distribution of the time between them, `prepareMs` the time from the key to
  the first counted frame. For `scroll` the viewer waits a second after the key,
  so the page has built its content; the window opens at the first frame after
  wheel input reached the page and closes at the last frame that still moved.
  `scroll.leadPx` is what had scrolled before it opened, and `scroll.events`
  includes the page's own jump to the top of the block. The page records
  intervals to 0.1 ms from frame timestamps that are themselves coarse, so two
  frames can share a timestamp: `zeroIntervals` counts those, and each is still
  a produced frame. If the page's record cannot be read at all, `producerRaw`
  keeps it as at most 32,768 characters of text beside the failure.
- `pipeline`: the usual viewer counters between two settled checkpoints around
  the workload (`delta.tileBatches`, `delta.tileCommandBytes`, cache and scroll
  reuse). `resources`: container CPU, memory and network from the start key
  (`scroll`: from the first wheel input) to under a second after the input ends,
  so mean CPU is diluted by the preparation and removal inside that interval,
  and memory is an endpoint, not a peak.
- `delivery`: the viewer animation frames in which tile batches had arrived, and
  the distribution of the time between those frames. It is quantized to viewer
  frames and includes the pauses before and after the workload.
- `rates`: `producedFramesPerSecond` is `(frames - 1) / window`,
  `deliveredBatchesPerSecond` and `deliveredTileBytesPerSecond` divide the
  pipeline deltas by the same window, and `deliveredPerProduced` is their ratio.
- `oracle` and `staticFrameRestored`: the settled full-surface comparison after
  the workload, and whether that frame equals the settled frame before it.

Read the rates as counters over a window, not as latency or smoothness:

- A produced frame is a callback of the remote main thread. Chromium's
  compositor can present more or fewer frames than that, which matters most for
  `layers` and `scroll`.
- Delivered batches include the few that show and remove the workload. Video
  frames (`rates.videoFrames`) would be delivered outside tile batches; this
  page has no video element, so the expected value is 0.
- A producer whose page was hidden is throttled, not slow. `hiddenFrames` or
  `visibilityChanges` above zero, an end other than `completed`, a window under
  two seconds, a frame timestamp earlier than the one before it
  (`negativeIntervals`) or an unusable viewer observer fail the workload, and its record
  stays in the report with the reasons in `producer.invalid` and
  `delivery.invalid`. `scroll` also fails if more than 320 px had scrolled
  before its window opened, if it covered less than 1000 px, if it reached the
  end of the dense block, or if the previous scroll position was not restored.
  A changed static frame fails the run after the remaining workloads have been
  recorded.
- Scrolling rasterizes only the newly exposed strip, so `scroll` is expected to
  be the workload where software rendering does comparatively well.
- One run is one sample of each workload. Alternate `cpu` and `gpu-tail` with
  identical images and settings and repeat before comparing.

There is no WebGL workload. In `cpu` mode Chromium starts with its GPU disabled,
where WebGL is unavailable or a software fallback, so the pair would not be
matched; on V3D it would add shader compilation and a driver path this harness
cannot bound. `heavyWorkloads` is rejected together with `captureTimings`
(one log line per captured frame could outgrow the bounded log reply),
`stockGpuTrace` and `nativeDamageTrace` (heavy phases are not traced).

Copy `heavy-fixture.ts`, `page-content.ts`, `page-fixture.ts`, `cdp.ts`,
`fixture.ts` and `owner.py` into the owned `code/` directory; the other
modules run on the viewer side only. The fixtures are evaluated in the remote
tab from that directory, so neither image is rebuilt for them. A directory
that still holds a `cdp.ts` or `fixture.ts` from before the page workloads
stops the run when they begin, with a message that names the files to copy.
Sustained full-rate frames raise CPU load and temperature: the owner's
pressure check can stop the run, and no memory or GPU-process behaviour of
these workloads has been measured on hardware by this change.

`node scripts/render-pilot/heavy-fixture-check.ts` runs the four workloads in a
fresh local headless Chrome on `about:blank` and checks the page logic only:
trusted single start, frame counting, no requests and the return to the same
static frame and scroll position. It uses no remote host and no capture
pipeline, and it says nothing about either rendering mode on a Pi.

### Page workloads

The four workloads above animate; none resembles opening a page or showing
photographs. A heavy run therefore continues, on the same tab, with picture
generation, five page loads and one image gallery, in that order. They are
recorded in the report's `pageWorkloads`, and `heavyWorkloads` keeps its four
entries. The page fixture adds nothing to an inspection before its first key.

| Step (key) | What the remote page does | What is recorded |
| --- | --- | --- |
| pictures (`p`) | Computes 36 photo-like 640 × 480 pictures pixel by pixel from fixed seeds (gradients, soft discs, lit blocks, grain) and encodes each once as JPEG | `content`: untimed preparation |
| `load` (`o`, then `x`) | Shows a front-page layout over the fixture at once: about 380 elements with text in several sizes and families, linear, radial, conic and repeating gradients, shadows, rounded, dashed and double borders, rotated and skewed boxes, opacity, a blend mode, a blur, a clip path and twelve pictures. Two animation frames after fonts and pictures are ready it paints a 24 px marker. `x` removes everything | `load.repeats`: five separate samples |
| `images` (`i`) | Builds a gallery of 400 × 300 picture cards with captions, three columns wide (four at the larger frame) and 48 rows tall, hidden until `img.decode()` has resolved for every picture; then it is shown and scrolled by the wheel series of `scroll`, and removed | `images`: one sample |

Nothing is requested from a network: the pictures are blobs made in the page
and shown as `<img>` elements through object URLs, and the text uses the fonts
installed in the browser image.
Every workload is finite by a page-side deadline (60 s for generation, 30 s
for a load or the gallery), removes its elements and object URLs, and after
the gallery and the fifth load the page drops the pictures. The encoded
pictures total about 2 MB (`content.bytes`, bounded at 16 MiB); decoded they
are at most 1.2 MB each, held by the browser's own image caches.

`content.generateMs` is the page's time for generating and encoding, outside
every measured interval. `content.checksum` is a hash of the encoded bytes:
two runs with the same browser build must report the same value, in either
mode, or they did not show the same pictures.

Before the first picture the page asks for idle callbacks for two seconds
while nothing on it changes, each with a one-second timeout (`content.idle`,
not part of `generateMs`). `callbacks` with `timeouts` at zero means the
renderer granted idle time; a few callbacks that all timed out, with
`longestGapMs` near a second, means it granted none. `toBlob` encodes in the
same kind of idle task, so `content.slowestPictureMs` near a second or more
is the same sign on the pictures themselves. See "Idle work under pacing" in
[the GPU live test](../../docs/GPU_LIVE_TEST.md).

**`load`** is measured like the default phases: `latencyMs` runs from the key
press in the viewer to the frame in which the marker and two flat squares of
the layout (near its top right and at its bottom left) are readable in the
viewer, with up to 20 s allowed. Each `load.repeats[]` entry holds:

- `index` and `temperature`: `cold` for the first repeat, `warm` for the later
  four. Nothing differs between repeats but what the browser kept from earlier
  ones. Each repeat shows the same twelve pictures through new object URLs, so
  the browser reads and decodes them again, as for a revisited page; what a
  warm repeat can reuse is what a process keeps across pages, such as compiled
  shader programs, glyphs and fonts. The report cannot tell these apart.
- `matched`, `reason`, `latencyMs`, `inputObserved`, `pixelReads`,
  `batchDelta`: the viewer's observation, as in a default phase sample.
- `page`: the remote page's own times in milliseconds from the key it
  received: `builtMs` (layout attached), `decodedMs` (fonts ready and every
  picture decoded), `markerMs` (marker painted by the main thread), and
  `presentedMs`, the browser's own presentation time for the frame with the
  marker's label (Element Timing; `null` if the browser reported none before
  the dismissal). Also `nodes`, `images`, `end` and `visibilityChanges`.
- `delivered`: tile batches, tile command bytes and cache counters the viewer
  received from just before the key until just after the marker was readable;
  `resources`: the containers over the same wait. Both exclude the dismissal.
- `oracle` and `staticFrameRestored`: the settled full-surface comparison
  after the dismissal, so every repeat starts from the same frame.
- `invalid`: why the repeat cannot be compared (the viewer did not read the
  marker, the page ended it by deadline, the page was hidden, the layout was
  incomplete, the static frame changed). The record stays; the run fails
  after the gallery has also been recorded.

`load.summary` lists `cold` and the four `warm` rows in order, with
`warmLatencyMs` over the warm repeats only. Cold and warm are never averaged.

**`images`** holds what a heavy workload entry holds (`producer`, `pipeline`,
`resources`, `delivery`, `rates`, `oracle`, `staticFrameRestored`) with the
meaning and validity rules of `scroll`, except that the controller waits for
the gallery to be shown instead of one second. `gallery` adds the page's times
from the start key: `builtMs` (hidden gallery attached), `decodedMs` (every
`decode()` resolved), `paintedMs` (second animation frame after it was shown)
and `presentedMs`, the latest presentation time the browser reported for the
pictures of the first two rows (`presentedImages` of `tracked`), or `null`.

Read these numbers within their limits:

- `load` is not a navigation or a site load. There is no network, no HTML or
  script download and parsing, no new renderer process and no disk cache: a
  script builds the elements in one task and the pictures come from memory.
- "Cold" means the first time this layout and these twelve pictures were
  drawn in this browser process, after the default phases and the four heavy
  workloads had already drawn text, gradients, shadows, rounded corners and
  scaled images. Whatever those compiled or cached, and whatever shader or
  font cache the image or its profile directory already holds on disk, is not
  cold. A run has one cold sample: compare cold with cold across runs.
- `latencyMs` contains input travel, capture, transport and the viewer, and
  by construction at least two remote animation frames, which last longer
  where the remote page produces frames more slowly. `markerMs` is the
  main thread only: raster and GPU work for that frame come after it and show
  in `presentedMs` and `latencyMs`. Durations of the two clocks may be set
  side by side; the clocks themselves are never subtracted.
- The gallery's 24 pictures repeat down the page. Strips scrolled into view
  after the first eight rows (six at the larger frame) show pictures the
  browser has already decoded and may still hold, so this is not an endless
  feed of new images. Whether a resolved `decode()` includes a texture upload
  in GPU mode is the browser's choice and is not observed here.
- One run is one sample of each. Alternate `cpu` and `gpu-tail` with identical
  images and settings and repeat before comparing.

`node scripts/render-pilot/page-fixture-check.ts` runs generation, the five
loads and the gallery in a fresh local headless Chrome at the window size of
both frames, installed and inspected through the debugging protocol as
`cdp.ts` does it. It checks the page logic only: single trusted starts, the
marker and layout pixels at the positions the controller reads, the same
finished layout in every repeat, the same picture checksum in two browser
processes, no requests other than the page's own blobs, and the return to the
same static frame and scroll position. Its times are those of the local
machine. On hardware nothing of these workloads has been measured by this
change: not their duration within the owner's 15-minute deadline, not their
memory or GPU-process behaviour, and not whether the browser reports
presentation times under either display.

## Video workload

`videoWorkload: true` (a JSON boolean, default false, recorded in the owner
record and in the report's `owner.features`) appends one phase after every
other workload of the run, which therefore run exactly as they do without it.
One viewer key press (`v`) starts a synthetic video in the token-checked tab: a
960 × 540 `<video>` at a fixed position, fed by a canvas stream that the page
paints 30 times a second with a frame number, a moving square and a changing
hue. After it has played for a second the controller reads the counters at
both ends, waits 30 seconds, reads them again and stops the video with `b`. A
page-side deadline stops it after two minutes if the controller disappears.
Nothing is requested from a network.

The report's `videoWorkload` holds `before` and `after` (the viewer's own
counters: `getSessionStats().video`, `getVideoPresentationStats()` and, where
the viewer has patch 0058, `getVideoDropStats()`), `pageBefore` and
`pageAfter` (frames the page painted and frames its video element
presented), `counts` (the differences over the window, with any counter one
side lacks as `null`), `perSecond`, the owner's resource deltas and a fixed
`scope` text. It holds no verdict and no target: it says how many frames each
end counted, not whether the host chose the video path. That is the host's
and the display's decision and is in their logs; with `BPANE_VIDEO_STATS=1`
the lines `video hint probe:`, `GPU video hints:` and `GPU video gate:` say
why, and `page video:` and `viewer video:` hold what the page and this viewer
counted (see `docs/GPU_LIVE_TEST.md`, "Where video frames are lost"). In `cpu`
mode the region needs `BPANE_H264_MODE=video_tiles` (the bundle's value); in
`gpu-tail` mode it needs the video layer (`compose.gpu-video.yaml`). Without either the
video is carried as tiles and the viewer's video counters stay at zero.

`videoWorkload` can be combined with `heavyWorkloads`, `stockGpuWorkloads`,
`frameSize` and the rendering experiments; it is rejected together with
`captureTimings`, `stockGpuTrace` and `nativeDamageTrace`, whose logs or traces
would cover the half minute of video. Copy `video-fixture.ts`, `cdp.ts`,
`fixture.ts` and `owner.py` into the owned `code/` directory; a directory
without them stops the run when the phase begins, with a message that names
the files to copy.

- One run is one sample. Thirty seconds of a synthetic picture say nothing
  about a site's player, its codec or its frame rate, and the pace of a
  canvas stream on a loaded Pi is not measured by this change.

`node scripts/render-pilot/video-fixture-check.ts` runs the fixture in a fresh
local headless Chrome on `about:blank` and checks the page logic only: single
trusted start, the element's size and position, painted and presented frames,
no requests, and that stopping removes everything. It uses no remote host and
no capture pipeline.

## Network and lifecycle boundary

Only the exact two selected original destination IP/ports enter the owned
iptables chain. Source `/32` accepts precede its DROP. Dedicated bridge input/
output drops prevent other forwarded access and unsolicited egress; host INPUT
also blocks that bridge. No DNS forwarding is configured. Thus extension/store
updates and arbitrary website loads are intentionally unavailable in this fixture.
This is not an AdBlock installation or site-load test.

A test-only streaming HTTPS proxy inside the owned browser uses its ephemeral
gateway certificate and serves only `/browser/` with the expected Host. The fresh
test browser context tolerates this self-signed HTTPS certificate; **no system
trust is changed**, Chromium's sandbox stays enabled and WebTransport hash
pinning/origin checks remain unchanged. This is a controlled measurement exception,
not a supported production trust configuration. MCP/CDP/admin/X11 are unpublished.

The SSH-stdio owner has bounded operations, a 15-minute total deadline, a 90-second
client-inactivity limit, and one-second pressure/OOM checks between requests.
Subprocesses/readiness/cleanup have separate deadlines. EOF, ordinary exceptions
and handled signals initiate cleanup. SIGKILL, host loss and Docker failure cannot
guarantee cleanup: inspect the private owner record and exact resource identities
before manual recovery. Never use `docker prune`, broad stop/remove commands or
flush existing firewall chains. On incomplete container removal, scoped firewall
rules remain in place for manual recovery. Cleanup restores only owned rules;
foreign changes fail the audit rather than being overwritten.
The client requests remote cleanup and waits for owner exit before closing its
local browser. A slow local browser shutdown must not hold remote resources open.
All cleanup errors remain failures in the report.

## Interpreting the result

- Preserve failed/time-out samples and failed runs; do not select only successes.
- Report p50/p95/max with sample counts. Twenty samples cannot establish a useful
  p99 or broad enterprise/endurance guarantee.
- `network.*.ipBytes` are counted IP-layer bytes in the owned firewall chain, not
  Ethernet frames or application bytes. Offloading affects packet counts. Separate
  HTTPS bootstrap from warm QUIC traffic; report application counters separately.
- Resource intervals include diagnostic checkpoint and inter-input waiting
  overhead. Endpoint memory samples are not peaks. Add browser **and** display
  CPU/memory for GPU mode; do not credit a backend by hiding its sidecar cost.
- Existing live/background load, temperature, host frequency, and short intervals
  can confound differences. Host/viewer clocks are never subtracted from each other.
- The selected mode determines its capture path; compare matched builds and
  explicitly record any video/cadence overrides. Do not infer a speedup or promote a GPU backend from a build
  or standalone full-frame capture microbenchmark.
