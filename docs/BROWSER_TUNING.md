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
| 1 | While the compact MCP engine is attached, Chromium treats every tab as visible. Playwright enables focus emulation for every page it attaches to, and Chromium implements that by counting the tab as being captured (`IncrementCapturerCount(..., stay_hidden=false)` in `content/browser/devtools/protocol/emulation_handler.cc`). Background tabs therefore keep full-rate timers and animation frames whatever the throttling flags say. | Three background tabs with a 20 Hz timer: `visibilityState` changed to `visible` about five seconds after they opened and the timer ran 20 times a second. With the engine replaced by an idle process the tabs stayed hidden; with the two upstream flags also removed the timer ran once a second. Three animated background tabs cost 44–55 ms of CPU per second with the engine against 11–14 without (two runs each). | Changed: `BPANE_BACKGROUND_TABS=throttle`, the default, limits the emulation to the tab a tool works in and lets Chromium throttle the rest. See [background tabs](#background-tabs). |
| 2 | Video in the default CPU pipeline is expensive beyond decoding: the renderer converts every decoded frame and the software compositor draws it. | See [video](#video-in-the-cpu-pipeline). | Documented; the cheap alternatives are compared there. |
| 3 | The GPU mode's slow first show in the render pilot comes from an empty profile: the pilot gives every run a fresh in-memory profile, so Chromium's GPU program cache starts empty. A restarted product browser keeps that cache in its profile. What no cache keeps is the V3D back-end compile, because Mesa's own disk cache is disabled. | See [GPU mode first show](#gpu-mode-first-show). | Pi comparison listed. |
| 4 | Playwright's first attach returns only after every open page has answered its set-up commands, with no limit per page. A restored tab whose renderer cannot answer holds it: a script that never yields, a synchronous request, an open dialog, a crashed or a discarded tab. The compact engine then ended the container, and the next start restored the same tabs. | A restored session of four ordinary tabs and one busy tab on one core: `Timeout 60000ms exceeded` on two consecutive starts, the message the Pi showed; the same with a dialog or a discarded tab. One fresh tab of each kind: five kinds held the attach. Restoring 24 ordinary tabs on half a core took 12.7 s and did not. | The page wait is bounded and the engine retries in the running browser; see [first attach](#first-attach). |
| 5 | The image's system font cache was stale for one font directory, so every new container rescanned it at its first font lookup. | First `fc-list` in a new container: 45 ms before, 4 ms after. | Fixed in the image. |
| 6 | Upstream's start script sleeps a fixed 2.6 s before launching Chromium (display, window manager, audio) and 5 s after it. | Container start to Chromium 2.78–2.89 s; Chromium to DevTools 0.17–0.24 s; container start to healthy 8.29–8.49 s (n=4). | Upstream-patch candidate (readiness polling); not changed here. |

## Every setting examined

"Keep" means no measured or source-supported reason to change it.

| Setting | Source | Verdict | Evidence or reason |
| --- | --- | --- | --- |
| `--disable-background-timer-throttling`, `--disable-renderer-backgrounding` | upstream flags | Removed by the wrapper unless `BPANE_BACKGROUND_TABS=run` | Finding 1. With the engine making every tab visible they had no effect (three busy background tabs: 215–227 ms/s with them, 200–228 without, n=3); with hidden tabs they keep a hidden tab's timers at full rate. See [background tabs](#background-tabs). |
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

## First attach

On one Pi 4 with a restored multi-tab session in GPU mode (load average about
10), `browserType.connectOverCDP: Timeout 60000ms exceeded` ended the container
on two consecutive starts and the third start attached; with the earlier 10
seconds it had failed once and then succeeded, twice. The call log ended at
`<ws connected>`.

What the attach waits for after that line, in the pinned Playwright:
`CRBrowser.connect` (`lib/server/chromium/crBrowser.js`) sends
`Browser.getVersion`, `Target.setAutoAttach` and `Browser.setDownloadBehavior`,
which the browser process answers, and then waits in
`_waitForAllPagesToBeInitialized()` for every page target. Each page's
`FrameSession._initialize` (`crPage.js`) needs its renderer to answer
`Page.enable`, `Page.getFrameTree`, `Runtime.enable`, `Network.enable`, focus
emulation and about a dozen more commands. Nothing limits that wait except the
call's timeout. Service workers, extension pages and frames do not take part.

Which pages hold it, one fresh tab of each kind opened beside the running
engine, then a second attach allowed 15 seconds:

| Tab | Holds the attach |
| --- | --- |
| A script that runs for two minutes | yes |
| A synchronous request that is never answered | yes |
| `alert()` at load | yes |
| A crashed renderer | yes |
| A tab discarded by a test extension | yes |
| 2 MB of script and 8 s of work | no (finished first) |
| A navigation that never commits | no |
| An ordinary page with a cross-site frame | no |

In each case that held, the page's renderer had answered none of the
commands. Restored sessions on the unchanged image failed as on the Pi: four
ordinary tabs and one busy tab, restarted with one core, logged
`Timeout 60000ms exceeded` on both starts, and a dialog or a discarded tab in
place of the busy one did the same on the one start tried. 24 ordinary restored tabs on half a core
attached in 11.7 and 12.7 seconds. Which tab held the Pi's attach is not known.
A Pi restoring real sites under load has many chances of a page that does not
answer for a minute. A fresh Chromium restores and loads its tabs anew, which
is why a later start can attach.

What changed:

- `scripts/playwright-patch/attach.ts` limits the page wait to half of the
  attach's timeout. A page that has not answered stays attached; Playwright
  reports it through the context's `page` event when it does, as it does for a
  new tab, and the engine adopts it then. An action running at that moment
  stops with `new_tab`. Without a timeout the upstream wait is unchanged.
- `server/compact/attach.ts` makes up to three attempts of 30 seconds in the
  running Chromium, 2 and 5 seconds apart, and exits after the third, 97
  seconds at most. The exit ends the container and its restart policy starts a
  fresh browser. The page wait takes at most 15 seconds of an attempt, more
  than any local attach of answering pages needed; the rest is for the
  browser-level steps. An attempt therefore times out only when the browser
  process itself does not answer, which a short wait may cure and a fresh start
  does. The 97 seconds also end before the health check can report the
  container unhealthy (a 90-second start period, then three failed checks 30
  seconds apart).

Log lines in `docker compose logs browserpane`, with counts only, never a URL,
title or identifier:

- `Compact MCP attach attempt 1 of 3 timed out after 30.0 s at ws connected; DevTools lists iframe:web=2 page:blank=1 page:web=5 service_worker:internal=1.`
  after each failed attempt. The step is the last one in Playwright's call log:
  `ws preparing` (reading `/json/version`), `ws connecting`, or `ws connected`,
  after which only the browser's and the pages' set-up commands remain. The
  types come from `/json/list`; the classes are `web` (http or https), `blank`
  and `internal` (any other scheme). `nothing (list unavailable)` means that
  DevTools did not answer its HTTP list within 2 seconds either. A failure
  other than a timeout is named by its class, as in `failed (Error)`, without
  its message.
- `Compact MCP attached; 1 of 6 open pages have not answered yet and join when they do.`
  when the attach finished without some pages. The list cannot tell which.
- `Compact MCP could not attach to Chromium in 3 attempts; ending for a fresh browser start.`
  before the container ends.

With the change, locally: each kind that held now attached after half the
timeout, without the stuck page, and the busy tab joined the engine when its
script ended (116 seconds after the attach) and then answered like the other
page. The restored sessions above attached on every start and logged the
pending line; a parallel attach with the same timeout took 0.6–15.4 seconds.
A browser process frozen (SIGSTOP) as the engine started: frozen for 40
seconds, the first attempt timed out and the second attached; frozen for 130
seconds, all three timed out and the container ended with status 1.

While the engine is not attached, `/healthz` answers 503 `starting`, because
it requires the MCP port, so `docker compose up` holds the ingress and Hermes
until the attach. The gateway and the viewer start before the engine and do
not depend on it; after a restart by the restart policy the viewer can connect
while the engine attaches, and a dialog can be dismissed or a stuck tab closed
there. Late joining was checked for a busy tab only; a dialog, crashed or
discarded tab was checked only for not holding the attach.

## Background tabs

Finding 1 in numbers, local synthetic evidence only: three background tabs,
each with an animation-frame loop, a 20 Hz timer and a CSS animation, measured
over 10-second windows in the product container (CPU mode, Xorg dummy, no
viewer). "Old engine" is the Playwright attach as it was, with focus emulation
on every page.

| Browser | Background tabs | Animation frames | Timer | Chromium CPU |
| --- | --- | --- | --- | --- |
| Upstream flags, nothing attached | hidden | 0 | 20 Hz | about 10 ms/s |
| Upstream flags, old engine, idle foreground | visible and focused | 1 Hz | 20 Hz | 21 ms/s |
| Upstream flags, old engine, animated foreground | visible and focused | 60 Hz | 20 Hz | 139 ms/s (65–74 with nothing attached) |
| Flags removed, nothing attached | hidden | 0 | 1 Hz | 4 ms/s |
| Flags removed, old engine | visible and focused | 1 Hz | 20 Hz | 13 ms/s |
| Flags removed, engine without emulation | hidden | 0 | 1 Hz | 3 ms/s |

A background tab made visible draws only when the compositor asks for a
frame: about once a second while the foreground tab is idle and at the display
rate while it animates. The two upstream flags matter only once tabs are
hidden.

### Why not simply switch the emulation off

The engine needs a tab to draw while it works there. On a hidden tab with no
emulation, `pane_view`, `pane_read`, `fill`, `select`, `press`, `upload` and
`pane_tabs` worked, but `click`, `check`, `hover`, `type`, `scroll`, `drag`
and every `pane_flow` timed out in Playwright's "stable" check, which waits
for two animation frames, and `pane_image` timed out waiting for a frame. So
the emulation is scoped instead of removed.

### What changed

`BPANE_BACKGROUND_TABS=throttle` (the default) does three things:

1. The compact engine sets `BPANE_PLAYWRIGHT_FOCUS_EMULATION=off` for itself
   before it attaches, and a hash-pinned patch to Playwright's `crPage.js`
   (`scripts/playwright-patch/focus.ts`) then skips
   `Emulation.setFocusEmulationEnabled` for the pages it attaches to. The legacy
   MCP server does not set it and keeps the emulation.
2. `FocusLease` (`server/compact/focus-lease.ts`) opens a CDP session of its own
   on a tab and enables the emulation there just before a tool observes, reads,
   screenshots or sends input to it, under the engine's usual three-second
   renderer deadline. Chromium keeps the emulation for as long as that session
   is attached, so releasing a tab is detaching the session. A tab stays engaged
   for 60 seconds after the call that last used it, so an agent's consecutive
   calls do not make the page flip between hidden and visible, and while a
   call runs for at most 120 seconds from its first engagement (longer than the
   MCP request deadline). Closing the tab or the engine releases it.
   `pane_tabs` and reprojections of retained state do not engage a tab. Nothing
   activates a tab: the selected tab in the human's window is unchanged.
3. The Chromium wrapper removes `--disable-background-timer-throttling` and
   `--disable-renderer-backgrounding` from upstream's command line.

`BPANE_BACKGROUND_TABS=run` keeps the flags and the emulation on every page,
as before; it is there to compare and to fall back.

### Tools: no regression found

Each MCP tool against a synthetic background tab, today's emulation against the
lease, three runs each with the tab engaged fresh at the start of every run;
medians in milliseconds, then successes:

| Tool | Idle foreground, old | Idle foreground, lease | Animated foreground, old | Animated foreground, lease |
| --- | --- | --- | --- | --- |
| `pane_view` | 20, 3/3 | 44, 3/3 | 21, 3/3 | 25, 3/3 |
| `pane_read` | 22, 3/3 | 29, 3/3 | 23, 3/3 | 22, 3/3 |
| `pane_image` page | 3004, 1/3 | 3005, 0/3 | 61, 3/3 | 65, 3/3 |
| `pane_image` element | 3015, 0/3 | 3003, 0/3 | 77, 3/3 | 77, 3/3 |
| `fill`, `select`, `press`, `upload` | 21–65, 3/3 | 14–25, 3/3 | 14–32, 3/3 | 12–18, 3/3 |
| `check` | 75, 3/3 | 50, 3/3 | 55, 3/3 | 42, 3/3 |
| `click` with a wait | 385, 3/3 | 349, 3/3 | 1321, 3/3 | 1324, 3/3 |
| `hover` | 2713, 3/3 | 2721, 3/3 | 1725, 3/3 | 1728, 3/3 |
| `type` | 2013, 3/3 | 2019, 3/3 | 1032, 3/3 | 1030, 3/3 |
| `scroll` | 3954, 3/3 | 3980, 3/3 | 2006, 3/3 | 2016, 3/3 |
| `drag` | 5977, 0/3 | 3187, 0/3 | 3023, 1/3 | 3076, 3/3 |
| `navigate` | 44 (39–375), 3/3 | 297 (32–320), 3/3 | 28, 3/3 | 31, 3/3 |
| `pane_flow` (two stages) | 390, 3/3 | 404, 3/3 | 373, 3/3 | 369, 3/3 |
| `pane_tabs` | 2, 3/3 | 2, 3/3 | 1, 3/3 | 1, 3/3 |

The first engagement of a cold tab cost up to about 25 ms here, and about
120–140 ms for the busier tabs of the check below; `focusMs` in the timing
records shows it per call. `navigate` took
either about 40 or about 300 ms in both variants. Screenshots and drags of
a background tab fail while the foreground is idle with the old emulation as
well: the tab then gets about one frame a second, and the slow input steps
above (hover, type, scroll) wait for the same frames. Those are existing
limits, not caused by the lease. On the foreground tab every tool succeeded
3/3 both ways, and no median was slower with the lease. `npm run test:mcp`
passes with `throttle` and with `run`.

### The viewer's page hints

The host's page-hint task (`cdp_video.rs`) reads `document.hasFocus()` and
`visibilityState` of the page it tracks, and uses "visible and focused" to
send scroll steps and typed text through CDP and to keep a video region. With
the old emulation every tab claimed focus, so the foreground did too. Without
it the foreground reports focus only when the page really has it, as in an
ordinary browser. Locally, a container started on `about:blank`, as Compose
starts it, reported no focus for its page although Chromium's window was the
active X window (an empty page leaves keyboard focus in the address bar); one
started on a web page reported focus, in all three runs of the check below
(`foregroundFocus`). While the page has no focus the host uses its XTEST input
paths, as it already does in the legacy MCP mode before that server attaches.
Background tabs no longer report themselves visible and focused, so the host
no longer has several focused tabs to choose between.
An engaged background tab does not move to the front of the DevTools target
list that the host takes as the active tab; engaging the foreground tab does,
as the old attach did. Whether the viewer behaves the same with a person at
it needs the Pi check below.

### On the device

One Raspberry Pi 4 on a wired LAN, GPU mode at 1920×1080, the render pilot
twice with `run` and twice with `throttle`, alternating. The pilot has one tab
and clicks into its page before it measures, so this shows only that the
viewer's input and picture paths are no slower with `throttle` once the page
has focus; it says nothing about the CPU that background tabs save there.

| | `run` | `throttle` |
| --- | --- | --- |
| Key press to pixel, median per phase (ms) | 68, 76, 87, 81 and 71, 83, 87, 81 | 64, 80, 85, 82 and 72, 80, 86, 83 |
| Batches per second: layers, canvas, repaint, scroll | 16.8, 7.5, 6.3, 18.0 and 16.2, 7.5, 6.3, 17.4 | 15.7, 7.2, 6.3, 18.4 and 16.3, 7.6, 5.9, 18.4 |

Every pixel comparison passed in all four runs.

### Rerunning

`npm run test:background-tabs [image]` creates three disposable containers of
the image, in turn without the engine (the legacy mode before its first call),
with `run` and with `throttle`. Each opens three synthetic background tabs and
measures them; the last two click a button in one of them over MCP. It asserts
that tabs stay hidden and throttled without the engine and with `throttle`,
that only the tab worked in runs during the hold and is hidden again after it,
that `run` keeps every tab running, that the tools succeed, that the foreground
stays visible and that the two flags follow the setting. It prints the
measurements and every process's idle CPU as JSON.

It passed twice locally. With `throttle` the three tabs were hidden with no
animation frames and a 1 Hz timer before the call; after it the tab worked in
was visible with a 20 Hz timer and the other two stayed hidden; after the hold
all three were hidden again, the two untouched ones by then below one timer
run a second. With `run` all three stayed visible with 20 Hz timers
throughout. The click call (`pane_act` with a full observation) took 2.1 and
2.5 s with `throttle` and 9.2 s twice with `run`; the first engagement of the
cold tab showed as 150–180 ms for its `pane_view` against 31–44 ms with `run`.
Chromium's CPU in these 10-second samples varies more than the effect and is
not used as evidence; a separate experiment with the engine attached in
`throttle` mode measured 1.3–3 ms/s for Chromium with the three hidden tabs.

### What keeps an idle container busy

CPU seconds per minute per process in one disposable container each, local
synthetic evidence: one start page, no viewer, no MCP client, no tool call,
measured over 60 seconds that began a minute after the container was healthy
(start-up work, such as the engine's attach, is over by then). One run each;
from `npm run test:background-tabs`.

| Process | Legacy MCP mode, not attached | Engine, `run` | Engine, `throttle` |
| --- | --- | --- | --- |
| Compact engine (`node compact/entry.js`) | — | 0.24 | 0.29 |
| Chromium browser process | 0.03 | 0.06 | 0.11 |
| Chromium renderer | 0.05 | 0.03 | 0.03 |
| Chromium GPU and network processes | 0.01 | 0.03 | 0.04 |
| `node server/main.js` (viewer and `/healthz`) | 0.02 | 0.02 | 0.03 |
| `bpane-gateway` | 0.01 | 0.01 | 0.02 |
| Short-lived processes (health check every 30 s, watchdog sleeps) | 0.12 | 0.09 | 0.13 |
| Whole container (cgroup) | 0.24 | 0.49 | 0.67 |

`bpane-host`, Xorg, PipeWire and WirePlumber used at most 0.01 each: without a
viewer session the host neither captures nor polls the page. The largest
single item is the engine's attachment itself, on its main thread. It is not
the engine's code and not CDP traffic: a separate experiment container without
health checks showed the engine at 0.37 s per minute with nothing calling it,
its main thread woke about 29 times a second while it read almost nothing
from its sockets, and a bare Playwright `connectOverCDP` with no engine code
woke 28 times a second and used a comparable amount. Which Playwright timer
causes it was not traced. Before it settles the minute after start costs more
(Chromium 0.5–1.0 and the engine 0.3–0.6 s per minute in a first run whose
window began at once). With one tab the setting makes no difference; the
differences between the columns are within what single runs vary by. These
are local numbers on fast cores; the Pi's share is a hardware question.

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

1. Background tabs: `BPANE_BACKGROUND_TABS=run` against `throttle`, the
   browser container's CPU (`usage_usec` in `/sys/fs/cgroup/cpu.stat`, read
   60 s apart) with one tab, then with six synthetic tabs left in the
   background, in CPU and GPU mode; `npm run test:background-tabs` with the Pi's
   image covers the synthetic part. Then, with `throttle` and a person at the
   viewer: scrolling and typing in the page before and after the first click
   into it, a video page's region, and an agent working in a background tab
   while the person watches the foreground one.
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
12. First attach: on a disposable profile in GPU mode, open eight synthetic
    tabs and one whose script never yields, stop the container gracefully and
    start it again; record the time from the start to `Compact MCP v1 ready` and
    the [attach lines](#first-attach) before it. The same lines after an ordinary
    restart of the real session are evidence too; they name no page.
