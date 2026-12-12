# Changelog

## Unreleased — arrow keys reach the browser in GPU mode

- In GPU mode the arrow keys, Home, End, the page keys, Insert, Delete, the
  keypad's Enter and divide, right Ctrl, AltGr and the Meta keys did not
  arrive in the browser as themselves: Up arrived as Print, Left as AltGr,
  Down as the right Meta key, Right and Delete as nothing. Letters, digits
  and the left modifiers were not affected, and neither was CPU mode.
- The browser side injects a key as its Linux evdev number plus 8. The GPU
  display's X server has no input devices and does not look for any, and
  such an Xorg starts with its older key numbering, in which those keys sit
  on other numbers. CPU mode's X server looks for devices and therefore
  starts with the evdev numbering.
- `runtime/gpu-keymap.sh` now sets the evdev key map in the display container
  and fails the start if it did not take. It runs once the display is ready
  and before the instance marker the browser waits for. The fix is in the
  display image (`Dockerfile.gpu-dummy`); the browser image is unchanged.
- The hardware-free display check runs the step against a real Xorg and
  compares eighteen keys; a unit test holds its place in the start script.

## Unreleased — CI tells a wait for Raspberry Pi's Chromium apart from stale pins

- The decode image refuses a base image whose Chromium release differs from
  the pinned Raspberry Pi rebuild. After a Debian security update there is no
  rebuild to pin for a while, and the arm64 job stopped at that step, skipping
  its runtime, Hermes and viewer steps.
- `scripts/check-gpu-decode-pin.ts` now runs first. While Raspberry Pi's
  package index has no rebuild of the base image's release, the step warns,
  builds no decode image and the job goes on. Once the rebuild is published
  and the pins were not updated, the step fails and says so. The image's own
  comparison is unchanged; no build with differing releases passes.
- A unit test holds the pin file, `Dockerfile.gpu-decode` and the package
  check to the same version.

## Unreleased — a second viewer in GPU mode says that the browser is in use

- GPU mode admits one viewer. A second one, for example while a tab is still
  open in the background of another browser, used to show "Reconnecting…"
  without end, each attempt refused by the gateway. Its status line now reads
  "In use by another viewer · waiting…", with the reason on hover, and it
  connects by itself within five seconds of the first viewer closing.
- The viewer server asks the gateway's loopback `/viewer-presence` before it
  issues a connect ticket in GPU mode. With a viewer connected it answers
  `{"otherViewers": n}`: no ticket, and a resting browser is not woken, so a
  waiting tab does not keep it awake. A count the gateway cannot give goes
  ahead as before. CPU mode, which admits several viewers, is unchanged.
- A connection that was cut without closing counts as a viewer until the
  gateway drops it; the tab that lost it reads the same line until then.
- Who gets the place is unchanged: the viewer that connected first keeps it.
- Unit tests, and the viewer checks in CPU mode locally; the refusal itself
  needs GPU mode and was not run on hardware.

## Unreleased — CPU mode encodes a video region 30 times a second

- `BPANE_FPS` in `runtime/host-runtime.env` is `30`; it was upstream's `60`.
  The software encoder grabs and encodes a video region that often whether or
  not the video showed a new picture, so at 60 every picture of a 24 or 30
  frames-a-second video was encoded, sent and decoded at least twice.
- What changes for a viewer in CPU mode: a video of 50 or 60 frames a second
  is shown at 30; a keyframe comes every 8 pictures instead of every 15.
  `BPANE_FPS=60` restores the earlier behaviour. GPU mode does not use the
  setting.
- Local synthetic runs: the viewer decoded 30.0 instead of 60.0 pictures a
  second for videos of 24, 30 and 60 frames a second, with no dropped unit.
  The encoder's processor time fell in the median, within a spread as large as
  the difference. Nothing measured on a Raspberry Pi.
- `docs/CONFIGURATION.md` said the encoder's default keyframe interval is two
  seconds; it is a quarter of a second of pictures, at least eight.

## Unreleased — the log says why the browser does not rest

- With `BPANE_IDLE_SUSPEND_AFTER_S` set, a browser whose idle time is over and
  that still does not rest writes one `BPANE_BROWSER_AWAKE waiting=…` line:
  `presence` (the gateway cannot tell whether a viewer is there), `hold` (a
  tool call, download or MCP attach in progress), `not-ready` (DevTools or the
  MCP engine does not answer) or `no-browser`. Once per idle period, and again
  when the cause changes. Nothing about when the browser rests has changed.
- Unit tests only; not run on hardware.

## Unreleased — the viewer says what it is waiting for

- The viewer's status line no longer reads "Connected" while nothing reacts.
  It says "receiving the picture…" until the first picture is there, "waking
  the browser…" when the browser was resting, and "picture N s behind…", in
  amber, while the browser's answers to the viewer's pings are overdue.
- Viewer (patch 0061): `getLinkStats()` times the session's pings against the
  host's answers, which travel behind the picture on the same stream; session
  option `pingIntervalMs`. The viewer page pings once a second.
- The bootstrap answer carries `wokeMs`, the time a resting browser took to
  wake for this viewer.
- New check `scripts/check-viewer-status.ts` in the viewer harness. Verified in
  local runs only; nothing measured on hardware.

## Unreleased — no sandbox flag on Chromium's command line

- The bundle no longer starts Chromium with `--disable-setuid-sandbox`. The
  flag only made Chromium show its "unsupported command-line flag" bar at
  every start; the sandbox in use was and is the namespace sandbox. In a
  local container every browser process had the same seccomp state and the
  same own user, PID and network namespaces with and without the flag.
- A site file that copies the browser service's environment should drop the
  flag from `BPANE_CHROMIUM_EXTRA_FLAGS` too, then recreate the service.

## Unreleased — the viewer and the page report their video counts

Diagnostic only; nothing a viewer receives or draws changes. Verified in local
runs only.

- With `BPANE_VIDEO_STATS=1` the browser service's log now also holds what
  the two ends of the video path counted, so that nobody has to read numbers
  in the viewer's own browser:
  - `viewer video:` (patch 0059), every ten seconds while a viewer receives
    video and once when its page is hidden: what the gateway queued for that
    viewer and what QUIC wrote, then the viewer's own counts of datagrams,
    reassembled units, drops by reason, decoded and drawn pictures, and the
    longest times between arrivals, between drawn pictures and in its decoder.
  - `page video:` (patch 0060), once a minute: frames the front tab's video
    element counted, dropped and presented, against media time and clock time.
  `docs/GPU_LIVE_TEST.md` says how to read them together.
- The viewer sends its counters as a new control message that the gateway
  keeps to itself; a gateway without the setting drops it. Build the viewer
  and the gateway from one checkout. Session option `reportVideoStats: false`
  turns the report off.
- `getVideoPresentationStats()` gains `commitGaps55` and `commitGaps105`.
- New check `scripts/check-video-report.ts` in the viewer harness, which now
  starts its container with `BPANE_VIDEO_STATS=1`.
- Rebuild the browser image; in GPU mode the display image needs no change
  for this.

## Unreleased — first hardware runs of the idle-cost round

No runtime change. One Raspberry Pi 4, wired LAN, single runs.

- Idle rest: in CPU and in GPU mode the browser rested, stayed healthy, and
  was back 52 and 34 ms after the viewer returned, with a matching picture;
  see `docs/IDLE_SUSPEND.md`.
- Background tabs: `throttle` and `run` gave the same key press to pixel times
  and update rates in the pilot; see `docs/BROWSER_TUNING.md`.
- The idle probe caught the stall of page work that waits for idle time: in
  two of four GPU runs a still page got no idle period at all; see
  `docs/GPU_LIVE_TEST.md`.
- The render pilot gained `backgroundTabs`, `pauseHiddenViewers`, `videoStats`,
  `hintHoldMs`, `idleSuspendS` and `restCheck`.
- Video in GPU mode with the hardware encoder, read from one session: the
  region stayed engaged at 29.8 encoded pictures a second with nothing refused
  on the device, where it had not engaged before patch 0057; see
  `docs/GPU_LIVE_TEST.md`.

## Unreleased — remote trial of the link settings

No runtime change. One user, one remote path, one Raspberry Pi 4.

- With the urgent stream, `bbr` and tile groups together the session did not
  freeze, but the slowest acknowledgement per busy minute rose to about one
  second; without `bbr` it was back at about 0.2 s. `bbr` is not recommended
  for interactive use until measured otherwise; see `docs/OPTIMIZATIONS.md`.

## Unreleased — the browser can rest while nobody uses it

- Opt-in `BPANE_IDLE_SUSPEND_AFTER_S` (unset or 0: no change; 10 to 86400 s).
  Chromium rests after that long with no connected viewer and no MCP tool call.
  Its process tree is frozen with `SIGSTOP` and uses no CPU.
- What wakes it: an MCP tool call, a viewer's bootstrap, or a viewer the gateway
  reports as connected. Downloads and the MCP engine's attach hold it awake.
  `initialize`, `tools/list` and pings do not wake it.
- Logging: one `BPANE_BROWSER_SUSPENDED` line per rest, and one
  `BPANE_BROWSER_RESUMED reason=… resumeMs=…` line per wake.
- Health while resting: the Docker health check and `/healthz` stay green, and
  `/healthz` adds ` browser=resting`. The GPU watcher does not count a resting
  browser as lost. A container stop resumes the browser before it closes its
  profile.
- Local synthetic run (Apple Silicon Mac, arm64 Docker, CPU rendering): a busy
  page with no viewer went from about 16–33 % of one core to about 0.5–2 %.
  Tool calls resumed it in a few milliseconds. With an idle page it saves
  nothing: its own presence polls cost about a quarter of a percent.
- Not yet measured on a Raspberry Pi or in GPU mode. The checklist is in
  `docs/IDLE_SUSPEND.md`, and `scripts/check-idle-suspend.ts` repeats the local
  run.

## Unreleased — background tabs throttle while the MCP engine is attached

- New setting `BPANE_BACKGROUND_TABS`, default `throttle`. The compact MCP
  engine no longer lets Playwright enable focus emulation on every page it
  attaches to, which made Chromium treat every tab as visible and focused for
  as long as the engine stayed attached. It enables the emulation on one tab
  only, on its own CDP session, just before a tool observes, reads,
  screenshots or acts in it, and drops it 60 seconds after the call. The
  Chromium wrapper also drops upstream's `--disable-background-timer-throttling`
  and `--disable-renderer-backgrounding`. Hidden tabs then draw nothing and
  run their timers about once a second. `run` restores the earlier behaviour.
- A new hash-pinned Playwright patch file (`scripts/playwright-patch/focus.ts`)
  gates the attach-time `Emulation.setFocusEmulationEnabled`; the patch set now
  covers seven files.
- `npm run test:background-tabs [image]` measures, in disposable containers,
  what three synthetic background tabs run without the engine, with `run` and
  with `throttle`, the tool calls in one of them, and each process's idle CPU.
- Viewer note: the foreground tab now reports focus only when it really has
  it, and the host's page hints use that; see `docs/BROWSER_TUNING.md`.

## Unreleased — video regions follow the visible tab

- Host (patch 0057): the video hint probe follows the tab the window shows
  whenever it is visible, with or without keyboard focus. After an automation
  client re-attached, that tab could report no focus while background tabs
  still reported it; the probe then switched between them at every poll and
  published no hint, so no video was encoded. Reproduced and fixed in a local
  synthetic run (CPU mode); not yet run on hardware. Target scans stop at the
  active tab instead of probing every tab. No setting.
- Host (patch 0057): in GPU mode the video hints name the frame size the
  capture worker last reported instead of the session's start-up size or the
  last requested size; the worker silently refused hints of another size.
  Unit-tested; not reproduced, no local GPU worker. No setting.
- `BPANE_VIDEO_STATS=1` (browser and display services, default `0`): one line
  a minute and one per session of what the hint probe, the host's hint path and
  the worker's region gate did, counts only. `docs/GPU_LIVE_TEST.md` explains
  how to read them in order.
- `BPANE_CDP_HINT_HOLD_MS` (browser service, default `0`, at most `3000`): a
  lab setting that keeps the front tab's last video region while its page is
  too busy to answer the probe. In a local run with a page busy for 1.2 s at a
  time it cut viewer overlay clears from 25 to 3 in a minute; off by default
  because a region that moves meanwhile stays where it was.
- Viewer (patch 0058): `getVideoDropStats()` counts NAL units reassembled,
  abandoned and repeated, and why each dropped video frame was dropped.
- Render pilot: opt-in `videoWorkload` plays a synthetic canvas-stream video
  for 30 seconds and reports what the page and the viewer counted, without a
  verdict.
- Rebuild the browser and display images.

## Unreleased — hidden viewers

- Viewer (patch 0053): says when its tab is hidden or shown again, from the
  browser's visibility event rather than a timer, and connects with
  `hidden=1` when it starts hidden. On by default (`announceVisibility`);
  a gateway without 0053 passes the message to the host, which logs
  `failed to decode message` and ignores it. The bundled page reconnects at
  once when shown without a connection (Chrome closes a frozen tab's).
- Gateway (0053): `BPANE_GATEWAY_PAUSE_HIDDEN_VIEWERS` (off by default). On,
  a hidden viewer gets no tiles or video but keeps sound, pointer and input,
  is exempt from the 15-second heartbeat (its QUIC connection still ends it
  when it is gone), and gets a full refresh when shown; while no viewer can
  see the picture the host is told to stop capturing. Off, nothing changes.
- Host (0054) and Vulkan worker: the CPU tile loop captures nothing while
  told so, and in GPU mode the worker returns its leases and waits without
  acknowledgement timeouts or retries. Deploy browser and display images
  together before turning the setting on in GPU mode: an older worker stops
  on the new command.
- `GET http://127.0.0.1:8932/viewer-presence` on the gateway's existing
  loopback admin listener answers `{"viewers":N,"present":M}`: connected
  viewers, and those that can see the picture or were sent sound in the last
  three seconds. Always on, loopback peers only, counts only.
- Local evidence only (laptop, CPU mode): with the setting on, a hidden
  viewer received no picture bytes, a CPU-starved hidden viewer that
  reconnected four to five times in 90 seconds stayed connected, and the
  picture was current about 0.1 s after showing. `npm run test:hidden`
  checks it against a disposable container and runs in the viewer harness.
  See `docs/OPTIMIZATIONS.md`; GPU mode and the Pi are untested.

## Unreleased — second hardware comparison

No runtime change. One Raspberry Pi 4, wired LAN, single runs.

- `BPANE_TILE_GROUP=zstd` (patch 0049) kept the photo gallery's update rate
  in GPU mode (16.0 batches per second against 14.6 without groups and 13.0
  with `zstd-all`) at about half the bytes on the synthetic workloads; see
  `docs/TILE_ENCODING.md`.
- The urgent stream, `bbr` and groups, together and alone, passed the render
  pilot in GPU mode; the frozen session of the trial was not reproduced. See
  `docs/OPTIMIZATIONS.md`.
- An acknowledgement window of four changed nothing measurable on the LAN,
  and the idle probe saw no stall in eleven runs; see `docs/GPU_LIVE_TEST.md`.
- The render pilot records the viewer's console warnings and errors.

## Unreleased — the GPU worker resumes after an acknowledgement timeout

- Vulkan worker: after five seconds without an acknowledgement the worker
  still drops its state, returns its leases and parks, but no longer for
  good. An acknowledgement that arrives after all resumes it at once, as a
  refresh request always did; otherwise it sends a full refresh after 2 s,
  then 4, 8 and 16 s and at most every 30 s while the timeouts go on. Each
  retry is an ordinary full-frame batch that depends on nothing sent before,
  under the same timeout, and nothing else is sent until one is
  acknowledged. Before, a viewer that stayed connected while acknowledgements
  had stopped kept a frozen picture until it reconnected. The worker logs
  each park, retry and recovery, and its closing line gains `timeouts=` and
  `retries=`. A viewer that needs more than five seconds per full frame now
  sees a full refresh about as often as the link carries one. No setting;
  host, gateway, viewer and wire format are unchanged. Unit tests and the
  worker's Docker build only; not run on hardware. Rebuild the display image.

## Unreleased — acknowledgement windows of three and four

- Vulkan worker: `BPANE_GPU_ACK_WINDOW` (display service, default `1`)
  accepts `3` and `4` besides `1` and `2` (`ackWindow` in the render pilot),
  for viewers behind a long round trip. Each batch is a difference against
  the one written before it, as with `2`; any rejection, reset, out-of-order
  acknowledgement or timeout drops all of them for a full refresh, and
  batches with a video region still wait. The batches in flight together now
  stay under 1030 messages, two of the largest (1920×1080) batches, instead of
  2048, so the gateway's queue keeps the headroom it was sized for: at
  1920×1080 a third or fourth batch goes out only while those in flight are
  small. Windows `1` and `2` behave as before. Viewer, gateway and wire format
  are unchanged; the viewer already remembers four batches. Software evidence
  and an emulated-link benchmark only; not run on hardware. Rebuild the
  display image. `scripts/link-bench.sh` gains a `wan80` profile without loss.

## Unreleased — compact MCP first attach

Rebuild the browser image; the GPU and decode images derive from it.

- Playwright's first attach waited for every open page to answer, without a
  limit per page. A restored tab that is busy, blocked by a synchronous
  request, showing a dialog, crashed or discarded held it until the container
  ended, and the next start restored the same tabs. Locally a restored busy
  tab gave the Pi's `Timeout 60000ms exceeded` on two consecutive starts.
- The hash-pinned Playwright extension now limits that wait to half of each
  attempt; such a page joins the engine when it answers. The engine makes up
  to three attempts of 30 seconds in the running browser, 2 and 5 seconds
  apart, and ends the container only after the third (97 seconds at most),
  replacing the single 60-second attach.
- After a failed attempt the engine logs the targets DevTools lists as counts
  by type and URL class, and after an attach that left pages behind how many
  have not answered; neither line names a page. See "First attach" in
  `docs/BROWSER_TUNING.md`.

## Unreleased — tile groups leave photographs out in GPU mode

- Tiles (patch `0049`, host only): with `BPANE_TILE_GROUP=zstd` the GPU tail
  sends QOI tiles of 1.5 bytes a pixel or more (photographs, maps) as they
  are and forwards each run of draw commands as soon as it ends, instead of
  holding the whole packet. On the offline study's 1920×1080 photo pages the
  viewer's expansion fell to a fifth and the bytes rose from 0.74 to 0.90 of
  plain QOI; text and code kept their savings (0.26 and 0.17). The new value
  `BPANE_TILE_GROUP=zstd-all` groups every tile as before. CPU mode is
  unchanged with either value. The browser image (host) must be rebuilt;
  the gateway and viewer of `0048` already accept this layout. Not yet
  measured on hardware; see `docs/TILE_ENCODING.md`.
- The audit of groups in GPU mode found no way for them to leave the viewer
  without output; the GPU tail now forwards every command that ends a run at
  once, with a test for each case. It notes a separate behaviour of the GPU
  worker: after a five-second acknowledgement timeout it parks until a
  refresh request and ignores a late acknowledgement.
- `scripts/render-pilot`: `tileGroup` also takes `"all"` (`zstd-all`).
  `scripts/tile-codec-lab` gains `groups` and `group-cost.ts`.

## Unreleased — urgent stream failure handling

A trial on one Raspberry Pi with `BPANE_GATEWAY_QUIC_URGENT_STREAM=1`,
`BPANE_GATEWAY_QUIC_CONGESTION=bbr` and `BPANE_TILE_GROUP=zstd` together, in
GPU mode, ended a few seconds after a remote connect with a frozen picture and
input that appeared to have no effect, while the connection stayed open; the
settings were switched off again. Tests in headless Chromium against the real
gateway ruled out the urgent stream ending the viewer's output, and reproduced
the symptoms with the viewer's main-stream reader stopping after an exception,
which predates these settings. What threw in the trial is not known. Rebuild
the browser image (gateway and viewer).

- Gateway: an urgent stream that cannot be opened, is stopped, reset or
  dropped by the viewer, fails to write or is left unread no longer ends the
  viewer's connection. It logs one warning, `urgent stream given up; cursor
  and audio continue on the main stream`, and that viewer's cursor and audio
  frames take the main stream (patch `0052`).
- Viewer: a main stream that can no longer be read (a read error, a frame it
  cannot parse or a frame handler that throws) makes it reconnect instead of
  staying connected with a frozen picture and, in GPU mode, without
  acknowledgements; a stream it stops reading is cancelled (patch `0052`).
- Docs: `docs/CONFIGURATION.md` and `docs/OPTIMIZATIONS.md` describe the
  failure handling, the browser tests, what is known about the library's BBR
  with new benchmark cells, and what a hardware run should record before
  these settings are used again.

## Unreleased — first hardware comparison of the performance hunt

No runtime change; `scripts/render-pilot` gains `tileCodec` and `tileGroup`.

- One Raspberry Pi 4, wired LAN, 1920×1080: in CPU mode `BPANE_TILE_CODEC=qoi`
  with `BPANE_TILE_GROUP=zstd` delivered as many or more batches per second
  than the bundle's zstd tiles in every workload (canvas 11.2 against
  4.4–7.6) with fewer bytes; plain `qoi` reconnected the viewer in both of
  its runs. In GPU mode groups roughly halved the bytes of the synthetic
  workloads and cost about a quarter of the update rate on a photo gallery.
  Defaults are unchanged; see `docs/TILE_ENCODING.md`.
- Patches 0042–0044 on that device: update rates unchanged, key press to
  pixel 1.6–6.4 ms lower at the median in GPU mode with a fast laptop as the
  viewer; see `docs/OPTIMIZATIONS.md`.
- The idle-work stall under pacing is intermittent and also occurred at
  30 Hz; `vsync` without the gate reproduced it twice. See "Idle work under
  pacing" in `docs/GPU_LIVE_TEST.md`.
- A restored multi-tab session exceeded the 60-second attach budget on two
  consecutive starts; see `docs/BROWSER_TUNING.md`.

## Unreleased — remoting architecture study

No runtime change.

- `docs/BPH_00010_REMOTING_ARCHITECTURE_PLAN.md` compares both pipelines with
  older remote-display systems from their specifications and source, measures
  locally what a stock Chromium exposes over DevTools, and ranks directions
  with their arithmetic, risks and smallest experiments.
- `scripts/devtools-hint-probe.ts` is a finite diagnostic for a disposable
  pipeline-probe container. It measures whether scroll hints pushed from an
  isolated world arrive live and how they compare with `LayerTree` and tracing.
  It prints counts and timings only. Its reductions are unit-tested.

## Unreleased — viewer tile decode and upload

Frontend-only; wire format, settings and drawn pixels are unchanged. Both
CPU and GPU mode use this viewer; rebuild the images that carry its bundle.

- Viewer (patch 0042): QOI tiles are decoded a 32-bit word per pixel, with
  one colour-index write per run. Same pixels and the same accepted and
  rejected inputs as the byte decoder, which stays as the reference of a
  differential test. Locally, in headless Chrome on an Apple M4 Pro, a batch
  of 510 synthetic text-like 64×64 tiles decoded in 3.0 ms instead of 6.1 ms
  and noisy photo-like tiles in 9.2 ms instead of 10.2 ms.
- Viewer (patch 0043): QOI and Zstd tiles are decoded while the rest of their
  batch is still arriving, in tasks of at most 4 ms, instead of after
  `BatchEnd`. Cache, misses and drawing stay in command order at apply time,
  and a batch is acknowledged before any tile of a later batch is decoded.
  Locally, a mixed 1920×1080 QOI batch streamed at 900 Mbit/s was
  acknowledged 2.4 ms after its last byte instead of 10.3 ms (with patch
  0042 alone 7.7 ms), a mixed Zstd batch 14.2 ms instead of 33.1 ms. Not
  measured against a Raspberry Pi host; see `docs/OPTIMIZATIONS.md`.
- Viewer (patch 0044): with WebGL, tiles of up to 64×64 pixels upload into
  one 32 MiB atlas texture, allocated at the first tile, and are drawn with
  one instanced draw instead of a texture and a draw call each. Larger or
  scaled tiles and contexts that cannot run the atlas keep the previous path.
  Locally, the GPU work left after a full-screen batch of new tiles was
  acknowledged fell from about 22 ms to 6–7 ms, and a sender with two
  batches in flight received 150 instead of 52 text batches per second.
  `scripts/check-webgl-pixels.ts` also checks exact pixels while atlas slots
  are reused within one batch.

## Unreleased — viewer link under delay and loss

Opt-in gateway settings for remote viewers, a viewer that can take cursor and
audio frames on a stream of their own, and a benchmark to measure them. With
nothing set, the link behaves as before. Evidence is a synthetic loopback
benchmark under emulated delay, rate and loss in a container; nothing here was
measured on a real remote network or on Raspberry Pi hardware. See
"Viewer link under delay and loss" in `docs/OPTIMIZATIONS.md`.

- Gateway: `BPANE_GATEWAY_QUIC_CONGESTION` (`cubic`, the default, `bbr` or
  `new-reno`) and `BPANE_GATEWAY_QUIC_INITIAL_WINDOW` select the congestion
  controller and initial window of the viewer link (patch `0045`).
- Gateway and viewer: with `BPANE_GATEWAY_QUIC_URGENT_STREAM=1`, cursor and
  audio frames travel on a second, higher-priority stream to viewers that ask
  for one, so they no longer wait behind tile bytes; the bundled viewer asks
  (patch `0046`). Rebuild the browser image for the gateway and the viewer.
- Development: `scripts/link-bench.sh` runs the gateway's link benchmark under
  `tc netem` profiles; the Linux test toolchain image now includes `iproute2`.

## Unreleased — browser start-up and page loading

Configuration, packaging and start-up of the browser itself. Every setting
examined, the local measurements and the comparisons that need a Raspberry Pi
are in `docs/BROWSER_TUNING.md`.

- Image: the system font cache is rebuilt after all packages are installed. One
  font directory changed after its package wrote the cache, so every new
  container scanned it again at its first font lookup (45 ms against 4 ms in a
  local arm64 container; not measured on a Pi). The build fails if any font
  directory still needs a cache write.
- Finding, not changed: while the compact MCP engine is attached, Chromium
  treats every tab as visible (Playwright's focus emulation), so background tabs
  run timers and animations at full rate and the upstream throttling flags have
  no effect. Locally three animated background tabs cost about four times the
  CPU they cost hidden.
- Compact MCP: the first attach to Chromium may take 60 seconds instead of 10.
  Playwright waits for every open page, and a restarted browser restores and
  loads its tabs at the same time; a slower attach ended the container, which
  then restored the same tabs again.
- GPU decode candidate: Raspberry Pi's Chromium 156.0.8078.129 replaces 152, the
  same release as Debian's package in the base image, and the build fails unless
  the two are the same release, so the persistent profile can move between the
  default and the decode image in both directions. Raspberry Pi's V4L2 patches
  changed with that release; the hardware gates must be repeated before use.

## Unreleased — GPU mode stability and performance lab

Experimental work on the opt-in custom Xorg/Vulkan mode. The default CPU mode
is unchanged.

- Tiles: `BPANE_TILE_GROUP=zstd` (off by default, CPU and GPU mode) sends the
  tile commands of each batch in compressed groups (patch `0048`). Every tile
  keeps its bytes and pixels; the viewer offers groups when it connects and
  the gateway expands them for a viewer that did not. On the screenshots of an
  offline study, full frames of new content became 0.33 to 0.84 of the CPU
  host's QOI bytes, and the GPU worker's QOI 0.30 to 0.83 of them instead of
  1.12 to 1.77; the cost is host CPU and viewer time to expand. The study
  also found the bundle's CPU setting `BPANE_TILE_CODEC=zstd` larger than QOI
  with groups on every screenshot and slower on host and viewer; it is
  unchanged until a hardware run compares them. Host, gateway and viewer
  change together: rebuild the browser images. Checked with unit and
  round-trip tests and the Linux pipeline tests; not run on a Pi. See
  `docs/TILE_ENCODING.md`.

- Display: a V3D device whose kernel job queues stopped completing work is
  recognised from the driver's read-only `gpu_stats` counters before anything
  opens it. The display then stays parked and unhealthy instead of restarting
  in a loop, and a running display closes after two consecutive observations.
  The verdict and the parked start were checked on one Raspberry Pi 4 in that
  state; see `docs/GPU_LIVE_TEST.md`.
- Browser: on such a device the GPU-configured browser container no longer
  restarts in a loop. It runs the same check before it starts anything and
  then starts the CPU pipeline on the same profile, on a dummy display of its
  own (number 98, patch `0041`), logging `BPANE_GPU_FALLBACK
  reason=device-stalled rendering=software`. The session is healthy and named
  as a fallback by `/healthz`, the health log and `doctor.js`, and
  `check-gpu.js` fails with `GPU_FALLBACK_ACTIVE`. The next container start on
  a working device is a GPU start again. `BPANE_GPU_STALL_FALLBACK=0` (default
  `1`) starts nothing instead; both pilots set it. A GPU-configured start that
  does not become ready for any reason now holds 10 seconds, doubling up to
  five minutes, before the container exits (`BPANE_GPU_START_BACKOFF`). The
  GPU browser image carries the checker, so rebuild the base, GPU and decode
  browser images together. Checked with unit tests and, with synthetic kernel
  counters, in containers without a GPU; not run on V3D hardware.
- Display: `BPANE_GPU_REFRESH_HZ=auto` (opt-in; the default is still 60)
  advertises 60 Hz for modes up to 1280×720 pixels and 30 Hz for larger ones,
  and follows the mode across resizes. It applies the one measured mitigation
  for idle work starving under pacing at 1920×1080 without a fixed 30 Hz at
  every size. The render pilot accepts it as `refreshHz: "auto"`. Checked with
  unit tests and in a real Xorg on the software fixture; not run on V3D
  hardware. Rebuild the display image to use it.
- Docs: `docs/GPU_LIVE_TEST.md` now lists what the Chromium, ANGLE and Mesa
  sources rule out as the cause of that starvation, and the device experiment
  that would decide the rest. A new pacing-simulator test shows that the
  display delivers sparse presents at once and holds none.
- Vulkan worker: a frame equal to the acknowledged one is no longer sent as an
  empty batch that the next change had to wait behind; the worker logs
  per-interval timing spans; shader loops whose length comes from GPU memory
  are bounded; a capture waiting for its spacing sleeps once instead of waking
  every millisecond. Since run on one Raspberry Pi 4 in every pilot recorded
  in `docs/BPH_00009_GPU_LAB_PLAN.md`.
- Display: `BPANE_GPU_REFRESH_HZ` (10–59, off by default) makes the custom
  display advertise a lower refresh, which is where Chromium takes its frame
  rate from on this stack; the render pilot accepts it as `refreshHz`. The
  reported mode is checked in a real Xorg on the software fixture. On one
  Raspberry Pi 4 Chromium followed the rate: at 30 Hz the render queue's busy
  share fell from 57 % to 16 % and four times as many animation batches
  reached the viewer, at the price of latency for a single change.
- Display and launcher: `BPANE_GPU_PRESENT_PACING=1` (off by default) starts
  Chromium without `--disable-gpu-vsync` and lets the capture worker pace
  present completion: a frame waits until the worker acquired the previous one
  or `BPANE_GPU_PRESENT_HOLD_MS` passed, and a worker that stops, parks or
  disconnects holds nothing. The display logs pacing counters; the render pilot
  accepts `presentPacing` and `presentHoldMs`. The rules are unit-tested and
  simulated, and a real Xorg passes its Present checks with pacing enabled on
  the software fixture, which has no lease consumer. On one Raspberry Pi 4,
  with the original stages, pacing delivered three times the animation batches
  without added latency; on heavy pages it roughly doubled them, and the
  acknowledgement window below needs it there.
- Vulkan pilot: `--tail-stages` attributes the worker's completion time to its
  GPU stages for fixed frame pairs, for every tail variant in one run, and
  reports whether the variants emitted identical packets.
- Vulkan worker: the stage list is selectable with `--tail-variant` or
  `BPANE_GPU_TAIL_VARIANT`, and `lean` is now the default in the worker, the
  pilots and `compose.gpu.yaml`; the original `base` and the lab mix `split`
  stay selectable. `lean` puts a lean difference pass before the
  classification, merges the motion stages and writes the stream a word at a
  time. The Docker build requires every list to export the default's exact
  wire bytes on software Vulkan. On one Raspberry Pi 4 the three lists emitted
  identical packets in the stage diagnostic, `lean` passed the 63-step
  evidence run and three live pilot runs, and an unchanged 1280×720 frame
  completed in 5.3 ms instead of 16.9 ms in that diagnostic (a full refresh:
  26.7 ms instead of 39.0 ms). Isolated-worker latencies on that device, not
  frame rates; see `native/vulkan-lease/README.md`.
- Vulkan worker: a scroll by a whole tile is taken as a scroll under a static
  band. The motion vote required 192 of 256 sampled pixels to match at an
  offset although the rows that offset exposes cannot; with a browser's own
  interface above the page, a 64-row scroll at 720 rows fell short and every
  tile was fingerprinted and sent as a cache reference or encoded. The limit
  is now three quarters of the rows the offset can explain. The existing
  fixture steps export the same bytes; three steps and two stage-diagnostic
  pairs for a 64-row scroll in each direction are new, so the exported
  fixture is longer. On one Raspberry Pi 4 the live pilot's 64-pixel scroll
  phase then used a scroll copy in 20 of 20 batches instead of none, and its
  keyboard-to-pixel p50 fell from 64–67 ms to 53–59 ms; the scroll back over
  seen content still used one in only 11 of 20.
- Vulkan worker: a fourth stage list, `dense`, for frames in which most tiles
  change: `lean` with shorter uniformity and fingerprint passes
  (`tail-digest`) and one encoding path per non-run pixel (`tail-encode`). The
  stage diagnostic gained a sixth pair, `changed`, in which every tile differs
  from a valid acknowledged frame. Byte-identical to the default on software
  Vulkan. On one Raspberry Pi 4 it passed the 72-step evidence run with exact
  pixels and completed the `changed` pair in 28.4 ms instead of 32.4 ms at
  1280×720 (60.8 instead of 69.5 ms at 1920×1080). Not the default.
- Vulkan worker and viewer (patch 0039): `BPANE_GPU_ACK_WINDOW=2` on the
  display service, off by default (`ackWindow` in the render pilot), lets the
  worker encode and send one tile batch while the previous one is
  unacknowledged, instead of waiting out the viewer's round trip first. The
  newer batch is encoded against the unconfirmed one; any rejection, reset,
  out-of-order acknowledgement or timeout drops both, and the next batch is a
  full refresh. Batches with a video region still wait, and a second batch is
  only sent where both fit the gateway's queue for one viewer. The viewer now
  acknowledges each batch by its own completion.
  Packet bytes are unchanged; with the default the worker behaves as before.
  Unit tests and a software evidence run (`--tail-window`). On one Raspberry
  Pi 4 at 1280 pixels wide, with present pacing, heavy pages delivered 1.5 to
  1.8 times the batches of a window of one, with exact pixels and no
  out-of-order acknowledgement; see `docs/BPH_00009_GPU_LAB_PLAN.md`.
- Gateway (patch 0040) and Vulkan worker: a viewer's reliable queue and the
  hub's fan-out hold 2048 messages instead of 512 and 1024, and the worker's
  budget follows, so the acknowledgement window of two can open at every size
  up to 1920×1080 instead of only where two batches stayed under 512 messages.
  The 16 MiB byte budget per viewer is unchanged. The software evidence run
  now drives the whole protocol at all three sizes. On one Pi 4 at 1920×1080,
  paced, the window of two delivered 14.8 to 15.0 batches per second in the
  layers workload against 9.9 with one, and 12.6 to 14.9 against 9.2 while
  scrolling.
- Vulkan worker: `BPANE_GPU_VIDEO_TILE_SPACING_MS` on the display service (16
  by default, which changes nothing; up to 1000) spaces the tile captures of
  the page around a steady hardware video region, so that they leave the GPU
  to Chromium and the video conversion. Entering, moving and repairing a
  region are not delayed. Unit-tested; its effect is not yet measured.
- Vulkan worker: `BPANE_GPU_TILE_HISTORY=1` on the display service, off by
  default (`tileHistory` in the render pilot), keeps the tiles that leave the
  screen in a GPU atlas of 1024 tiles and sends them as cache references when
  they return, after comparing every pixel with the atlas; until now content
  that left the screen was encoded and sent again. The sender stops
  referencing an entry long before the viewer's cache of 8192 entries can
  have dropped it, and a refresh empties the history. Tiles on screen for
  less than 250 ms and the strips of a running scroll are not kept. Wire
  format, gateway and viewer are unchanged; with the default the worker emits
  the same bytes as before. The test peer's cache now follows the viewer's
  order and size. Unit tests and a software evidence run (`--tail-history`).
  On one Pi 4, one pair of runs per size: about 1 ms more per encode pass,
  a returning page at a quarter to nine tenths fewer bytes, no change in the
  time to show it on a wired network. See `docs/GPU_CACHE_ENCODING.md`.
- Optional `vulkan-v3dv-statistics` build target: the instruction and thread
  counts Mesa's V3D compiler reports for the tail programs, on Mesa's no-op
  DRM shim. Compile statistics without hardware, not timings.
- Render pilot: allow-listed Chromium raster settings, CPU weight and
  `RLIMIT_NICE` can be selected for matched A/B runs.
- Render pilot: opt-in `heavyWorkloads` appends four finite workloads meant to
  load Chromium's renderer (composited layers, a full-viewport canvas, a full
  repaint of text cards, sustained wheel scrolling of dense content) and
  reports the frames the remote page produced beside the tile batches that
  reached the viewer. These are counters over a window, not latency. A frame
  interval of zero from the page is counted instead of rejected, as one Pi run
  produced.
- Vulkan worker: `BPANE_GPU_KEEP_WARM_MS` (off by default) keeps the GPU from
  runtime-suspending for that long after a captured frame by submitting empty
  command buffers. On one Pi 4 an input after a 300 ms pause was about 17 ms
  slower in GPU mode than an input without pause; with a 3 s window the
  difference was gone. The render pilot accepts it as `keepWarmMs` and gained
  `samplePauseMs` to measure inputs that follow a pause.
- Vulkan worker: the statistics line has a `source` span, the part of `encode`
  spent waiting for the display's copy into the leased frame.
- `docs/BPH_00009_GPU_LAB_PLAN.md` records the evaluated designs and the
  ordered experiments.

## Unreleased — protocol hardening

Review of the migrated tree for defects and of the wire path against common
remote-display practice. No wire format, listener, MCP tool name or required
setting changes. Evidence is local and synthetic; nothing was measured on a
lossy network or on Raspberry Pi hardware.

- Viewer (patches 0033–0035): held keys are released on focus loss, page hide
  and teardown; the last pointer position survives send backpressure; uploads no
  longer queue ahead of input; video deltas are decoded strictly in sequence
  with a short reorder hold, and a loss keeps the last good picture until the
  next keyframe; the local pointer is not pulled back by late host echoes.
- Viewer shell: the Source link no longer tears the session down; reconnects
  back off to 30 s with jitter and resume immediately when the network returns.
- Host (patch 0036): wire-requested full snapshots are coalesced to one per
  500 ms; ScrollStats telemetry is sent on change, at most once per second;
  the idle video bridge no longer leaves an unread XDamage queue; encoder
  backpressure never leaves an undecodable stream; an invalid
  `BPANE_H264_MODE` falls back to `video_tiles`; text typed through CDP is not
  repeated when its reply is lost.
- Gateway (patch 0037): large payloads are shared between viewers instead of
  copied and decoded per viewer; a disconnected viewer's egress ends at once;
  a vanished viewer's held keys and buttons are released on the shared session.
- Gateway (patch 0038): incoming connections finish their handshake concurrently
  and under a 10 second deadline. Previously one connection that stalled after
  the QUIC handshake made every later viewer fail with "Opening handshake
  failed" until it went away.
- Dependencies: `@modelcontextprotocol/sdk` 1.30.0 to 1.32.2 and `ws` 8.21.3 to
  8.23.1, plus in-range lockfile updates of their transitive packages, for
  published advisories; the production `npm audit` gate passes again. The
  development-only `vitest` 3 advisories need a major upgrade and remain.
- Compact MCP: recovers when Chromium is relaunched in place by restarting only
  the engine; a dialog closed elsewhere no longer poisons its tab; renderer
  calls are bounded so a hung tab cannot hold the engine; crashed tabs are
  listed with `crashed: true`; forwarded downloads are removed from the private
  artifact directory; `wait.url` is normalised; very long URLs, FIFOs under
  `/shared` and multi-target batches on pages beyond 4096 refs no longer fail.
- Hermes: pacing policies whose wait budget cannot cover their own cooldown are
  rejected at review; the warm worker survives a failed idle close; the
  download directory is checked before navigation is sent.
- Runtime and tooling: the supervisor notices children killed by a signal and
  clears a stale shutdown marker; patch replay cannot be silently skipped when
  the temporary directory lies inside another Git worktree; CI builds and tests
  the two Rust probes that nothing compiled before.
- Default viewer address: `VIEWER_HOST` now defaults to `127.0.0.1` instead of
  `localhost`, and Caddy presents the viewer certificate to clients that send
  no server name. With `localhost` the page loaded but Chrome tried the
  gateway's IPv4-only UDP port over IPv6 and reported "Opening handshake
  failed"; an IP address as host got a TLS alert before. Observed with Chrome
  on macOS. Installations that set `VIEWER_HOST` in `.env` are unaffected; one
  that relied on the built-in fallback must open the new address.
- Experimental native code: a receiver disconnect ends the Vulkan worker
  normally instead of restarting the display generation; damage wake-ups are no
  longer stranded in the X client queue; lease serials wrap. Software fixtures
  only.

## Unreleased — Rust and TypeScript migration

- Ports every tracked C source to Rust, following the upstream project's language
  split: the `gpu-compact` EGL/GLES adapter, the XDamage observer, the Xorg DDX
  module shell (`native/gpu-dummy/driver/`, bindings generated at build time from
  the installed Xorg SDK headers), the X11/EGL/lease probes
  (`native/gpu-dummy/clients/`) and the Vulkan compute consumer
  (`native/vulkan-lease/`). The `BPANE-GPU-LEASE` wire format now has a single
  definition in the dependency-free core crate. The default-off Chromium source
  overlay and its standalone test stay C++, because they are Chromium source.
- Converts every wrapper `.mjs`/`.cjs` module under `server/`, `scripts/` and
  `test/` to strict TypeScript. `npm run check` is a required gate. Host tooling
  and tests run with Node's built-in type stripping (Node 22.18 or newer); the
  runtime image installs `tsc`-compiled JavaScript and never executes TypeScript.
- No protocol, wire-format, MCP tool or configuration change is intended.
  Evidence for the ports is local and synthetic (software fixtures, differential
  output against the previous C builds, existing unit and container checks). No
  Rust port has run on Raspberry Pi/V3D hardware: every recorded hardware result
  was measured with the C predecessors and must be repeated before it is relied on.

## Unreleased — compact MCP experiment

- Adds Pane MCP v1: five focused tools over standard private MCP HTTP, retaining
  the pinned Playwright/CDP engine and the shared persistent browser.
- Removes the pinned generic MCP orchestration's unconditional settlement waits,
  per-step snapshots and diagnostic/code output; supports explicit postconditions,
  bounded pagination, client-scoped deltas and on-demand screenshots.
- Adds sequential bounded input, observation-scoped refs, pinned target handles,
  session leases and monotonic request replay protection with partial outcomes.
- Keeps original Playwright MCP selectable with `BPANE_MCP_MODE=playwright`, on
  the same endpoint without changing browser profiles or published ports.
- Adds deterministic paired latency/output-size benchmarks and real-browser
  correctness gates. No stealth, anti-bot bypass or production deployment.

## Unreleased — initial Raspberry Pi/Hermes specialization

- Replaces the upstream platform tree with a focused single-browser wrapper,
  pinned upstream source generation and ordered, reviewable patches. Upstream
  Git history and attribution remain intact.
- Adds a portable three-service Compose bundle: Chromium/BrowserPane, a lean
  Hermes agent, and Caddy HTTPS ingress. Profiles, agent state, shared files and
  CA state have separate persistent volumes.
- Retains the previously qualified capture, cache, scroll-integrity and display
  controls work. Adds private CDP/admin listener hardening without replacing the
  rendering transport.
- Adds Hermes MCP configuration, one-browser tool selection, non-overwriting
  initialization, safe SQLite linkage and tests without paid model calls.
- Replaces platform pipelines with bundle-specific validation and gated image
  publishing, including native ARM64 and x86-64 build targets.
- Adds bounded, redacted viewer-failure diagnostics and fixes window-state
  cleanup after failed CDP resize requests, covered by native regression tests.
- Keeps window resize/restoration on browser-owned CDP so closing a page cannot
  strand the window in its temporary state. Selects a fresh drawable Canvas2D
  surface when WebGL is rejected or initialization fails, with real-context
  pixel regressions and backend-specific scroll-copy assertions.
- Makes viewer qualification verify genuine input readiness and ordered host
  acknowledgements before measuring wheel results, while preserving pixel and
  movement assertions. Collects both scroll and display oracle failures per run.
- Adds setup/security/operations documentation, measured optimization evidence,
  backport guidance, an original AI-assisted mark and a real synthetic-session
  screenshot.

This packaging work does not migrate or replace an existing deployment's data.
Experimental GPU work is not enabled by this initial supported bundle.
