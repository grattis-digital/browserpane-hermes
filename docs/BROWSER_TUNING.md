# Browser start-up, page loading and video: what was examined

This records how the browser itself (Chromium's flags, packaging, process model
and environment) contributes to start-up and page-loading time, what was changed
and what still needs a Raspberry Pi to decide. Capture, transport, the display
and the MCP engine are covered by their own documents.

## Method and limits

Measurements were taken locally in disposable containers built from this
repository's `Dockerfile` (Chromium 156.0.8078.129, arm64) with the product's
Compose limits: four CPUs pinned by cpuset, 2300 MiB memory, 512 MiB `/dev/shm`,
a 1 GiB `/tmp`, the seccomp profile, no capabilities and a fresh, labelled
profile volume per run. Pages were synthetic and served inside the container
(text, a news-like page with 40 images, a 5 MB script page, a page with four
cross-site frames); no user profile, extension store or external network was
used, so the managed AdBlock extension was not installed. Variants were
interleaved and repeated; ranges are given as minimum–maximum. The host
scheduled the container's cores unevenly, so the same run repeated could take
up to twice as long; only differences that held across repetitions are reported
as findings.

A desktop core is several times faster than the Pi 4's Cortex-A72, so only
ratios between variants measured on the same cores are meaningful, and disk
behaviour does not transfer at all (the profile lives on an SD card on a Pi).
Absolute numbers below are local and are not Pi predictions.

## Findings, most important first

| # | Finding | Evidence | Action |
| --- | --- | --- | --- |
| 1 | While the compact MCP engine is attached, Chromium treats every tab as visible. Playwright enables focus emulation for every page it attaches to, and Chromium implements that by counting the tab as being captured (`IncrementCapturerCount(..., stay_hidden=false)` in `content/browser/devtools/protocol/emulation_handler.cc`). Background tabs therefore keep full-rate timers and animation frames whatever the throttling flags say. | Three background tabs with a 20 Hz timer: `visibilityState` changed to `visible` about five seconds after they opened and the timer ran 20 times a second. With the engine replaced by an idle process the tabs stayed hidden; with the two upstream flags also removed the timer ran once a second. Three animated background tabs cost 44–55 ms of CPU per second with the engine against 11–14 without (two runs each). | Reported to the MCP owners; not changed here (see below). |
| 2 | Video in the default CPU pipeline is expensive beyond decoding: the renderer converts every decoded frame and the software compositor draws it. | See [video](#video-in-the-cpu-pipeline). | Documented; the cheap alternatives are compared there. |
| 3 | The GPU mode's slow first show in the render pilot comes from an empty profile: the pilot gives every run a fresh in-memory profile, so Chromium's GPU program cache starts empty. A restarted product browser keeps that cache in its profile. What no cache keeps is the V3D back-end compile, because Mesa's own disk cache is disabled. | See [GPU mode first show](#gpu-mode-first-show). | Pi comparison listed. |
| 4 | A restarted browser restores all tabs at once, and Playwright's first attach waits for every page; the compact engine allowed 10 seconds and then ended the container, which restored the same tabs again. | Attach with seven restored synthetic tabs: 0.60–0.66 s on one core, 3.6 s at a quarter of one core; 18–42 ms with a fresh profile. | Budget raised to 60 seconds. |
| 5 | The image's system font cache was stale for one font directory, so every new container rescanned it at its first font lookup. | First `fc-list` in a new container: 45 ms before, 4 ms after. | Fixed in the image. |
| 6 | Upstream's start script sleeps a fixed 2.6 s before launching Chromium (display, window manager, audio) and 5 s after it. | Container start to Chromium 2.78–2.89 s; Chromium to DevTools 0.17–0.24 s; container start to healthy 8.29–8.49 s (n=4). | Upstream-patch candidate (readiness polling); not changed here. |

On one Pi 4 with a restored multi-tab session in GPU mode, the attach did
not finish within the 60 seconds on two consecutive starts and did on the
third. With the earlier 10 seconds it had failed once and succeeded on the
next start on two occasions. The attach there does not merely run slowly;
something keeps it waiting until Chromium is started again, and the longer
budget lengthened that outage from about one minute to about three. What
it waits for is open: the next step is to log the number and kind of
targets (no addresses) when an attach times out, and to retry the attach
inside the running container before ending it.

The engine needs page visibility for its own work: Playwright's actionability
checks wait for animation frames, which a hidden tab does not produce. A change
would limit focus emulation to the tabs the engine acts on (Playwright's
`Emulation.setFocusEmulationEnabled` call in `crPage.js`, which the existing
`scripts/playwright-patch/` mechanism could gate), and only then would removing
`--disable-background-timer-throttling` and `--disable-renderer-backgrounding`
have an effect. Until then, closing tabs is the only way to stop their work.

## Every setting examined

"Keep" means no measured or source-supported reason to change it.

| Setting | Source | Verdict | Evidence or reason |
| --- | --- | --- | --- |
| `--disable-background-timer-throttling`, `--disable-renderer-backgrounding` | upstream flags | Keep for now; currently without effect | Finding 1. Three busy background tabs cost 215–227 ms/s with the flags and 200–228 without (n=3), because the engine keeps them visible. |
| `--metrics-recording-only` | upstream flags | Keep | Idle CPU over 120 s: 12–20 ms/s with it, 10–24 without (n=3). Nothing is uploaded either way. |
| `--disable-features=Translate,MediaRouter,OptimizationHints,…` | upstream flags | Keep | Only the last `--disable-features` on a command line takes effect, so one added through `BPANE_CHROMIUM_EXTRA_FLAGS` must repeat this list. The decoder mode merges them for this reason. |
| `--disable-component-update` | upstream flags | Keep | No downloads at start. It also stops certificate revocation list updates; a security trade, not a speed one. |
| `--disable-gpu`, `--disable-gpu-compositing`, `--use-gl=swiftshader` | upstream flags | Keep in CPU mode | The software path; the GPU mode's wrapper replaces them. Debian's `--enable-gpu-rasterization` default is inert next to `--disable-gpu`. |
| `--disable-smooth-scrolling`, `--disable-image-animation-resync`, `--force-prefers-reduced-motion` | upstream flags | Keep | Fewer frames to raster and capture. |
| `--autoplay-policy=user-gesture-required` | upstream flags | Keep | Keeps pages from starting video, the most expensive content measured. |
| `--restore-last-session` | upstream flags | Keep | Wanted behaviour; restored tabs all load at start (finding 4). |
| `--force-device-scale-factor=1` (`BPANE_DEVICE_SCALE`) | Compose | Keep | Raster work grows with the square of the factor. |
| BrowserPane scroll extension (`--load-extension`) | upstream | Keep | One stylesheet per frame and no script. |
| `--password-store=basic`, `--disable-sync`, `--disable-breakpad`, `--disable-domain-reliability`, `--no-first-run` | upstream flags | Keep | Avoid keyring, network and first-run work. |
| `--disable-dev-shm-usage` | Debian `/etc/chromium.d/dev-shm`, because `/dev/shm` is below 3.8 GB | Keep | `/dev/shm` and `/tmp` are both memory; Chromium 156 uses anonymous memory files for most shared memory. |
| No link prediction (`net.network_prediction_options: 2`) | Debian `master_preferences` for new profiles | Pi comparison | Disables preconnect and DNS prefetch. The effect depends on network latency, which a local test does not have. |
| AdBlock and EasyPrivacy, force-installed | managed policy | Pi comparison | Not installable offline. Filtering costs start-up and per-request work; blocked requests save more on ad-heavy pages. |
| `--enable-low-end-device-mode` | tested, four runs | Reject as a default | By design it trades speed for memory (V8 optimises for size; smaller image-cache and tile budgets). Locally slower on the script page (cold load to next frame ×1.21, largest paint ×2.6 against the reference). A Pi comparison only if memory, not speed, is the limit. |
| `--num-raster-threads` (Chromium uses 2 on four CPUs) | tested 1 and 4, four runs | Pi comparison | Local ranges overlap. |
| `--disable-site-isolation-trials` | tested, four runs | Reject | The frame page loaded faster (×0.49 cold) with fewer processes, but this removes a security boundary between sites. |
| `mem_limit: 2300m` and the memory watchdog | Compose, `runtime/watch-memory.sh` | Keep | Desktop Linux Chromium has no memory-pressure signal and discards no tabs before the cgroup kills a process; 14 simple tabs used 1.28 GiB locally. |
| `pids_limit: 512` | Compose | Keep | Counts threads: 202 at start, 57 more with the first page, then 10–15 per further simple tab, 419 at 14 tabs. Memory binds first for real pages. |
| `cpu_shares: 512` | Compose | Pi comparison | Only matters while Hermes or the display compete. |
| `shm_size: 512m`, `/tmp` 1 GiB | Compose | Keep | Memory, not disk. |
| Profile, HTTP cache and code cache on the profile volume | `/data` | Pi comparison | Cold loads wrote 4 KB (text) to 1.4 MB (images) per page; warm loads wrote close to nothing. |
| Font cache | image | Fixed | Finding 5. |
| DNS and IPv6 | Docker network | Keep | Chromium probes IPv6 reachability and drops AAAA queries when it fails (`net/dns/host_resolver_manager.cc`), so a network without IPv6 costs no extra lookups. |
| TLS on the Pi 4 | hardware | Keep | The Cortex-A72 in the Pi 4 has no AES instructions; BoringSSL then offers ChaCha20-Poly1305 first (`ssl/ssl_cipher.cc`). `--disable-quic` is a Pi comparison. |
| D-Bus, locale | container | Keep | No system bus; no start-up delay is visible: DevTools answered 0.17–0.24 s after launch. |
| Audio (PipeWire) | upstream start script | Keep | Part of finding 6's fixed sleeps. |
| `MESA_SHADER_CACHE_DISABLE=true` | GPU wrapper | Keep | Mesa's cache starts a thread before Chromium's GPU sandbox engages, and Chromium then runs the GPU process unsandboxed (reproduced with llvmpipe). |

## Video in the CPU pipeline

Synthetic 12-second clips with moving detail and noise, at bitrates of the order
streaming sites use, played muted in the 1280×720 window of the default image.
CPU time of all Chromium processes over 8 seconds of playback, as the mean of two
runs on the same cores, against the same clip decoded alone with the decoder
Chromium uses for it (FFmpeg for H.264, libvpx for VP9, dav1d for AV1) on one
thread. No viewer was connected, so BrowserPane's capture and encoding are not
included. Repeated runs differed by up to a factor of two in absolute terms,
because the host scheduled the container's cores differently; compare within a
row or column.

| Clip | Chromium CPU, ms per second | Renderer / GPU process | Decoding alone |
| --- | --- | --- | --- |
| VP9 720p30 | 488 | 240 / 238 | 22 |
| H.264 720p30 | 463 | 225 / 224 | 40 |
| AV1 720p30 | 355 | 171 / 184 | 27 |
| VP9 1080p30 | 456 | 290 / 165 | 45 |
| H.264 1080p30 | 579 | 358 / 218 | 80 |
| AV1 1080p30 | 576 | 362 / 209 | 58 |
| VP9 1080p60 | 769 | 487 / 279 | 90 |
| H.264 1080p60 | 723 | 481 / 240 | 177 |
| AV1 1080p60 | 714 | 451 / 259 | 110 |

- Decoding is a small part of the cost here: about 5–25 % of Chromium's CPU. The rest
  is converting every decoded frame for the software compositor in the
  renderer and drawing it in the GPU process, which software compositing does
  for every frame. A hardware decoder alone would therefore remove only that
  share in the CPU pipeline; it pays off with GPU compositing, where the decoded
  frame stays in GPU memory, which is why the decode image requires the GPU mode.
- 30 instead of 60 frames per second at 1080p cost 0.59–0.81 times as much in
  these runs (about 0.5–0.8 across all runs). This is the effective cheap
  option, and BrowserPane's own capture and encoding of the video region would
  follow the lower rate as well (not measured). The decode image's h264ify has
  a "block 60 fps" option, off by default, which answers `MediaSource.isTypeSupported`
  and `canPlayType` queries that name a frame rate above 30 with "unsupported";
  it works only on sites whose player asks that way, which needs checking on
  the Pi. The default image has no such option.
- 720p instead of 1080p at 30 frames per second saved little and not
  consistently (0.62–1.07), because the compositor draws at the window size
  either way.
- In software, H.264 is not cheaper than VP9 or AV1 (0.94–1.27 times VP9 here):
  H.264 decoding alone took about twice as long as VP9 at these bitrates.
  Forcing H.264 with h264ify only helps together with the hardware decoder.

### From the decoder experiment to a setting users can switch on

The decode image ([GPU_VIDEO_DECODE.md](GPU_VIDEO_DECODE.md)) now pins Raspberry
Pi's rebuild of the base image's own Chromium release, and its build fails when
the two differ, so the persistent profile no longer has to move to an older
Chromium. What remains:

1. Requalify on a Pi 4: Raspberry Pi's V4L2 patch set changed between the 152
   build first tested and 156; every acceptance gate in that document applies.
2. Security updates: each Debian Chromium update needs Raspberry Pi's matching
   rebuild before the decode image can be rebuilt; the build check enforces the
   pairing, and the default image is not held back by it.
3. No flag on Debian's package replaces the rebuild: Debian's arm64 build has the
   V4L2 decoder compiled in, but not the sandbox admission of the decoder device
   or the decoder fixes, which are Raspberry Pi's patches.
4. The decoder only pays off with the GPU mode (see above), so it inherits that
   mode's own qualification.

## GPU mode first show

Measured with Mesa's software rasteriser (llvmpipe) in the GPU image, so the
V3D compiler is not involved. Single runs, news page, first show after start:

| Profile and cache | GPU sandbox | First show | Repeat |
| --- | --- | --- | --- |
| Fresh profile, Mesa cache disabled (the product setting) | on | 561 ms | 98 ms |
| Same profile, second browser start (Chromium's GPU program cache, 492 KB) | on | 174 ms | |
| Fresh profile, Mesa cache enabled | off | 724 ms | |
| Same profile, Mesa cache enabled, second start | off | 77 ms | |

Chromium's program cache holds Mesa's program binaries, which contain the
compiler's front-end result only; Mesa recompiles the V3D back end for every
new GPU process unless its own disk cache is enabled. On a Pi that compile runs
on the A72, so the share it takes there is a hardware question.

## Comparisons that need a Raspberry Pi

Run each pair on the same image with a fresh, labelled, disposable profile and
synthetic pages, never the persistent profile; use the render pilot where it
accepts the setting. For GPU runs first rule out a
[stalled GPU device](GPU_LIVE_TEST.md#stalled-gpu-device). Record the image
identity with each result. Settings that the pilot does not accept go into a
disposable Compose override for a separate test project, for example:

```yaml
services:
  browserpane:
    environment:
      BPANE_CHROMIUM_EXTRA_FLAGS: --disable-setuid-sandbox --num-raster-threads=1
```

Keep `--disable-setuid-sandbox` in that value; it is the product's setting.

1. Background tabs: the browser container's CPU (`usage_usec` in
   `/sys/fs/cgroup/cpu.stat`, read 60 s apart) with one tab, then with six
   synthetic tabs left in the background.
2. Raster threads: the render pilot with `"chromiumFlags": ["--num-raster-threads=1"]`
   against `["--num-raster-threads=4"]` and against no flag, in CPU and GPU mode.
3. GPU first show on a reused profile: start the GPU browser twice on one
   disposable profile volume and compare each start's first show with the
   pilot's fresh-profile number.
4. V3D back-end compile share, as a diagnostic only: a disposable image whose
   wrapper does not export `MESA_SHADER_CACHE_DISABLE=true`, started twice on one
   disposable profile. Its GPU process runs unsandboxed; never use it otherwise.
5. HTTP cache in memory: `--disk-cache-dir=/tmp/chromium-cache
   --disk-cache-size=268435456` against the default; page loads after a restart
   and the write rate of the profile volume. The cache then counts against the
   container's memory and is lost with each restart.
6. Link prediction: a read-only policy file `{"NetworkPredictionOptions": 0}`
   mounted into `/etc/chromium/policies/managed/` against Debian's default
   (no prediction).
7. Ad blocking: time to the first page after a restart and page loads with the
   managed AdBlock against a mounted copy of `bpane.json` without
   `ExtensionInstallForcelist`.
8. CPU weight: `cpu_shares: 1024` against 512 for the browser while Hermes works.
9. QUIC: `--disable-quic` against the default during a long HTTP/3 transfer.
10. Video: the browser container's CPU for one VP9 clip at 1080p60, 1080p30 and
    720p30, and in the decode image the same clips as H.264 through the hardware
    decoder, with h264ify's 60 fps block off and on.
11. `grep -cw aes /proc/cpuinfo` should print 0 on a Pi 4 (no AES instructions).
