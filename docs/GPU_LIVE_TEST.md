# Experimental GPU-tail viewer integration

This opt-in replaces the capture backend, not the persistent browser or MCP
session. The default CPU/Xorg deployment is unchanged. Do not start another
browser alongside this test. This is experimental work, not a production or
universal performance claim.

## Paired components

The custom Xorg GPU-dummy driver exports immutable DMA-BUF frame leases. The
display-side Vulkan worker compares GPU images, verifies scroll reuse, identifies
flat tiles and cache hits, QOI-encodes changed tiles, and assembles the existing
BrowserPane tile commands on the GPU. The host forwards only encoded output;
its CPU tile capture thread is not started in this mode. XDamage is a wake-up
hint, not the source of pixel correctness.

The viewer uses the existing lossless tile compositor. A versioned `GpuBegin`
and `GpuAck` pair ties cache advancement to one completely applied viewer batch.
An acknowledgement means ordered draw submission, not physical monitor scanout.
The viewer's QOI decoding and networking still use CPU work. This is not a claim
that every stage, including the viewer, is hardware-only.

By default there is one acknowledged frame and at most one pending frame (the
[acknowledgement window](#acknowledgement-window) can allow a second). Stale ACKs cannot
advance either cache; cache misses, reconnects and geometry changes request an
independent snapshot. A five-second missing ACK releases leases and parks capture
until the viewer answers or a retry is due; see the
[acknowledgement timeout](#acknowledgement-timeout). Disconnect closes the worker
connection and releases its GPU state.

A wake-up whose frame equals the acknowledged one produces no packet. The
worker still compares the frames, then drops its pending state and returns the
lease instead of sending an empty batch and holding the next change back until
that batch is acknowledged. This applies only to a difference with no fill,
cache reference, encoded tile or scroll and with the acknowledged video region;
a refresh or a video-region change is always sent and acknowledged. Packet
serials therefore have gaps, which host and viewer accept. A producer that
reports damage without changing pixels is now compared at the capture spacing
rather than at the acknowledgement rate; the `unchanged` counter below shows
how often that happens.

A capture that has to wait for its 16 ms spacing sleeps once for the remaining
time instead of waking every millisecond; a receiver command or an X event
still ends the sleep early.

About once a minute while frames flow, and at the end of a session, the worker
logs one `GPU tail stats:` line: packets sent, unchanged frames, bytes, and for
the spans wait (change noticed to capture), acquire, source, encode, write and
ack the count, mean, maximum and a bucketed distribution in milliseconds.
`source` is the part of `encode` that passed before the display's copy into the
leased frame had completed, so `encode` minus `source` approximates the
worker's own GPU work. These are wall-clock spans of the tile thread, including
scheduling and the wait for the GPU. They are not shader time, viewer latency
or a frame rate. Both behaviours are unit-tested and pass the software
fixtures.

## Acknowledgement window

`BPANE_GPU_ACK_WINDOW` on the display service is an opt-in lab setting. `1`,
the default, is the stop-and-wait described above: the worker encodes nothing
while a batch is unacknowledged, so a frame costs its encode, its write and the
viewer's round trip in sequence. `2` lets the worker encode and send one batch
while the previous one is unacknowledged, and `3` and `4` two or three (see
[windows of three and four](#windows-of-three-and-four)). Any other value
stops the worker.
The encoder is not changed and cannot tell when a packet was confirmed, so the
same captured frames produce the same bytes with either value; what changes is
which frames are captured, and when.

With a window of one the acknowledgement does four things. It tells the worker
that the viewer's canvas and tile cache are what the next difference assumes.
It keeps at most one batch in the host and gateway queues. It ends the lease on
the previous acknowledged image. And it authorizes the video worker once the
viewer has applied a video region.

With a window of two:

- A batch without a video region becomes the reference as soon as it is
  written: the next frame is compared with it and may reuse its tiles, and the
  lease of the image before it is returned. The worker still holds two leases
  at most, the reference and the frame being encoded.
- This is sound because the viewer applies batches in arrival order from one
  reliable stream, and the gateway never drops or reorders a tile frame for a
  viewer it keeps connected. When the newer batch is applied, the older one
  has been.
- Everything else drops both batches and sends a full refresh, exactly as a
  single rejected batch did before: a rejection of either one, a reset
  request (a viewer cache miss or a joining viewer), or a geometry change.
  No acknowledgement for five seconds parks the worker until it retries (see
  the [acknowledgement timeout](#acknowledgement-timeout)) and a disconnect
  ends the session, also as before. Nothing has to remember the state before the
  pair.
- An acknowledgement of the newer batch while the older one is unconfirmed
  also drops both, and returns the worker to a window of one until it
  restarts, with the line
  `GPU tail: acknowledgement out of order; window 1 until restart`. A viewer
  from an older build produces this: it tracks one batch, so the first of two
  is never acknowledged if the second arrives before it is drawn.
- A batch that carries a video region, and the repair after one, wait for
  their acknowledgement as before, because that acknowledgement is what
  authorizes or ends hardware video. While a region is active the window is
  therefore one.
- At most two batches are ever unacknowledged, and the second is only sent if
  both fit the worker's share of the gateway's queue for one viewer (1030 of
  its 2048 messages, and 16 MiB; a viewer that needs more is disconnected to
  resynchronize). The check assumes the largest batch the frame size can
  produce. Since patch `0040` two full batches fit at every size up to
  1920×1080, where one is 515 messages. With a gateway from before that patch
  the queue held 512 messages, so the browser image must be built from the
  same tree as the display image.

The viewer part is patch `0039`: it remembers each batch in flight and
acknowledges it when that batch has been drawn, and a snapshot retires the
batches before it. Host and gateway are unchanged; they relay batches and
acknowledgements without counting them. With a window of one the viewer sends
the acknowledgements it always sent, with one addition: a batch whose drawing
completes after the next snapshot's first frame has arrived but before its grid
is now acknowledged, where it used to stay silent. The worker has reset by
then and ignores it as stale.

With the setting on, the worker logs
`GPU tail: acknowledgement window 2 (lab setting)` (or `3`, `4`) at start and
appends `overlapped=` to the `GPU tail stats:` line: the packets written while
an older one was unacknowledged. `ack` stays per packet, so for the newer of
two it includes the wait behind the older one.

Evidence is software only. Unit tests cover the bookkeeping (in-order
confirmation, rejection of either batch, a reset between them, stale and
out-of-order acknowledgements, disconnect, the queue bound) and the viewer's
acknowledgement of two batches. The Docker build runs
`bpane-vulkan-probe --software --validate --tail-window`, in which a sender
encodes each packet against the one it has just written and a receiver applies
them in order through the same cases, checking every pixel, once per stage list
with identical bytes required. The `--tail-window` run itself has not run on
V3D. The live worker has, on one Raspberry Pi 4 at 1280 pixels wide against the
pilot's browser viewer: with present pacing, about seven of ten packets were
written while an older one was unacknowledged, the `wait` span fell from about
25 ms to 1 to 2 ms on heavy pages, no acknowledgement arrived out of order and
every pixel oracle passed; the numbers are in the
[lab plan](BPH_00009_GPU_LAB_PLAN.md#third-round-scroll-vote-acknowledgement-window-and-keeping-the-gpu-awake).
Without present pacing the window made heavy pages worse, because Chromium
then renders far more frames than are taken. Compare a pair of otherwise
identical runs and read the `wait` and `ack` spans, `sent`, `overlapped`, the resets in
the worker's closing line and the viewer's tile batch counters.

### Windows of three and four

`3` and `4` are for a viewer behind a long round trip, where the window rather
than the bandwidth limits small updates (see
[viewer link under delay and loss](OPTIMIZATIONS.md#viewer-link-under-delay-and-loss-patches-00450046)).
They are the window of two made deeper: each packet without a video region is
a difference against the one written just before it. What each constraint of
the window of two becomes:

| Constraint | Where | With more in flight |
| --- | --- | --- |
| Leases | worker, `capture` and `advance` | A chained packet becomes the reference when written, and the lease before it is returned. The worker holds two leases of the driver's three, the reference and the frame being encoded, whatever the window. |
| Cache references | encoder lookup | A packet references tiles of the frame written just before it. The viewer applies batches in order from one reliable stream, so it has applied that frame first, however many are unconfirmed. Unchanged from two. |
| A batch the viewer cannot apply | viewer, `awaitingSnapshot` | The viewer applies nothing after it but a snapshot and acknowledges none of the later ones; the worker drops the whole chain for a refresh on the rejection. Unchanged. |
| The viewer's list of batches in flight | patch `0039`, `MAX_PENDING` | Four. A fifth would push out the oldest, which the worker would see as an out-of-order acknowledgement. This is why the window stops at four; `test/gpu-runtime.test.ts` holds the two numbers together. |
| Tile history reach | `src/tail/history.rs` | The rule counts tiles over packets in the order they are written, which is the order the viewer applies them, so it does not depend on how many are unconfirmed. History entries come from the frame a packet is encoded against and stay valid whatever becomes of later packets. |
| Video region | worker, `chained` | A batch that carries a region, and the repair after one, wait for their acknowledgement. While a region is active the window is one, as before. |
| Gateway queue | patch `0040`: 2048 messages and 16 MiB per viewer | Sized for two of the largest batches (515 messages at 1920×1080) and room for everything else. The worker keeps all unacknowledged batches together under 1030 messages, two of the largest, and under 16 MiB counting the next one at its largest. A third or fourth batch is therefore only sent at 1920×1080 while those in flight are small; at 1280×720 four full ones fit (245 messages each), at 1365×767 three. |
| Viewer memory | decode ahead (`0043`) | The viewer decodes what has arrived. The same 1030-message cap bounds it to the tiles of two full 1920×1080 batches, as with a window of two. |
| Present pacing | display driver | While the window is full the worker does not acquire, and the display holds Chromium's next frame for at most the hold time, as it does while a window of one or two waits. |
| Recovery | worker, `src/live/flight.rs` | A rejection of any batch, an acknowledgement of a newer one first, a reset request, five seconds without an acknowledgement of the oldest, a disconnect or another frame size drop all of them for a full refresh; the out-of-order case also returns the worker to a window of one until it restarts. |

While the window is full the worker waits, as it does with one or two, and
when an acknowledgement makes room it leases the frame on the display then.
That is the newest frame, so nothing stale is queued; encoding ahead into a
queue of its own would send frames older than the screen by the time they
leave and hold more memory. With present pacing, Chromium waits in the display
meanwhile.

Use `3` or `4` only for a viewer behind a long round trip, and expect a gain
for small, frequent updates only. On a wired LAN the acknowledgement returns
about as fast as the worker encodes, and when the viewer's drawing is the
slower stage a deeper window only lets more batches wait in front of the
newest change. When the link's bandwidth is the limit, as for full-screen
changes, a deeper window adds little and each batch waits longer in the
link's queue.

The emulated-link benchmark shows both (method and all numbers under
[viewer link under delay and loss](OPTIMIZATIONS.md#viewer-link-under-delay-and-loss-patches-00450046);
the viewer there acknowledges on arrival without drawing, so these are
transport times only). Pages of ten 60 kB batches over 80 ms and 20 Mbit/s
took 1,070, 563, 459 and 416 ms at windows 1 to 4 with `bbr`, about 9, 18,
22 and 24 batches a second; over 30 ms and 50 Mbit/s 415, 219, 182 and
163 ms. Pages of three 1 MB batches over 80 ms gained about 10 % from 1 to 4
while the median time to each acknowledgement grew from about 0.5 to 1.3 s;
pages of 2 MB batches gained nothing.

An automatic window is designed but not built. Counting batches is the wrong
unit, as the 1 MB pages show: a rule such as
`clamp(ceil(round trip / pass time), 1, 4)` would pick four for them and gain
nothing but queueing. The rule should bound bytes instead, like a congestion
controller: allow another batch while the unacknowledged bytes are below
`max(one batch, delivery rate × smallest round trip)`, up to the configured
window. The smallest `ack` span of the last few seconds stands for the round
trip (the smallest, so that queueing behind earlier batches does not inflate
it), and the delivery rate is acknowledged bytes over time, counted only over
stretches in which the screen had changed and the full window kept the worker
from capturing, so that an idle page does not lower it. It would shrink at once and grow only after
several packets, and an out-of-order acknowledgement would still return to
one. It is not built because the `ack` span includes the viewer's drawing,
and the hardware's LAN gain from a window of two came from overlapping that
drawing, not from the network: a rule that sees only the network would pick
one there. Which signals are right needs the hardware runs below.

Evidence: unit tests of the list at every depth (in-order confirmation, a
rejection and an out-of-order confirmation of each of four, the message and
byte budgets at each frame size); the `--tail-window` run of the Docker build,
which repeats its cases with four packets in flight at 1280×720, 1365×767 and
1920×1080 with every pixel checked and the same bytes from every stage list,
including a tile that leaves and returns through the tile history while every
packet that moved it is unconfirmed; and the benchmark above.

A first LAN run on one Raspberry Pi 4 showed nothing getting worse with a
window of four: at 1920×1080 16.0, 7.5, 6.6 and 16.6 batches per second on
the four heavy workloads against 15.7, 7.8, 7.2 and 15.3 with two, at
1280×720 21.0, 18.0, 12.1 and 25.2 against 21.6, 17.9, 11.9 and 24.6, the
same key press to pixel times and every pixel oracle passing; one run each.
What such a run can show is only that: compare `ackWindow` 2, 3 and 4 with otherwise identical settings
(paced, 1280×720 and 1920×1080) and read batches per second, the key press to
pixel times, `overlapped`, the `ack` and `wait` spans, the resets in the
worker's closing line, the absence of the out-of-order line and every pixel
oracle. Only a link with a long round trip can show the gain: there compare
the update rate and the time to the last pixel of small changes (typing, a
small animation, scrolling) with windows 1, 2 and 4.

## Tile history

`BPANE_GPU_TILE_HISTORY` on the display service is an opt-in lab setting. `0`,
the default, changes nothing. `1` lets the worker keep the tiles that leave
the screen in a GPU atlas and send them as cache references when they return;
the design, its cost model and its limits are in
[the cache notes](GPU_CACHE_ENCODING.md#tile-history). Any other value stops
the worker. Only the display image changes; the browser image, the gateway and
the viewer are the ones of a run without it, and it can be combined with an
acknowledgement window of two.

With the setting on, the worker logs
`GPU tail: history of tiles that left the screen (lab setting)` at start and
appends `references=` and `retired=` to the `GPU tail stats:` line: the tiles
written as cache references and the tiles copied into the atlas. The software
evidence is the unit tests and the `--tail-history` run of the Docker build.

On one Raspberry Pi 4, one matched pair of pilot runs per frame size (paced,
window of two, `dense`, keep-warm; 30 Hz advertised at the larger size), the
worker's mean encode span over a whole run was 23.8 ms with the history
against 22.6 ms without at 1280×720 and 50.7 against 49.7 ms at 1920×1080.
The four heavy workloads delivered 0 to 9 percent fewer batches per second
with it in seven of eight cells, which one pair cannot separate from run to
run variation. A 384-element page with 12 pictures that returns after its
removal cost 1017 KiB instead of 1329 KiB at 1280×720 and 190 to 1182 KiB
instead of 2431 to 2604 KiB at 1920×1080; the fixture removes the page as
soon as the viewer shows it, so much of it is younger than the 250 ms a tile
must have been on screen to be kept. The time from key to readable pixels did
not change on a wired network (539 to 582 ms against 546 to 594 ms, and 721
to 876 ms against 753 to 920 ms): the bytes are not what a page show waits
for there. 16,598 and 28,957 tiles went out as references in the two runs
and every frame check of the pilot passed. Resets are not compared: two of
the four closing lines were cut by another log line (the other two read 3
with the history at 1920×1080 and 5 without it at 1280×720).

For further hardware pairs, keep images and workload
identical, change only this setting, and read the bytes and encoded tiles of a
workload that shows the same content again, the `encode` span of workloads
that do not (typing, a small animation, steady scrolling), the first frame of
a scroll after a page settled, and the resets in the worker's closing line: a
reset that a run without the setting does not have would mean a reference the
viewer could not resolve.

## Frame production and the advertised refresh

What sets Chromium's frame rate here was read from the pinned sources
(Chromium 152.0.7977.75, its ANGLE revision, Mesa 25.0.7, Xorg 21.1.16), not
measured:

- Chromium starts frames from a timer. With `--use-angle=gles-egl`, ANGLE does
  not pass `EGL_CHROMIUM_sync_control` through, so Chromium takes the timer's
  interval from RandR alone: the current mode's dot clock divided by its
  horizontal and vertical totals, or 60 Hz when that is zero. The mode this
  display reports is therefore Chromium's frame rate. It reports 60 Hz.
- `--disable-gpu-vsync`, which the GPU launcher adds, only sets the EGL swap
  interval to zero. Mesa then presents with the asynchronous option and Xorg
  copies each frame at once; nothing in the display holds a frame back. The
  timer still limits Chromium to the advertised rate.
- The Vulkan worker takes at most one frame per acknowledged batch. A page that
  changes continuously is therefore rendered and copied up to 60 times a second
  on the same V3D job queue the worker encodes on, however few of those frames
  the worker takes.

`BPANE_GPU_REFRESH_HZ` on the display service is an opt-in lab setting for
that last point: a whole rate from 10 to 59 that the display advertises instead
of 60. The host keeps requesting its usual 60 Hz modes; the driver reports a
copy of each with the lower rate, which is what Chromium reads. `60`, the
Compose default, changes nothing, and any other value stops the display at
start-up with `BPANE_GPU_REFRESH_INVALID`.

```sh
BPANE_GPU_REFRESH_HZ=30 docker compose -f compose.yaml -f compose.gpu.yaml up -d browserpane
docker compose -f compose.yaml -f compose.gpu.yaml exec gpu-display xrandr --query
```

The second command should list a current mode such as `1280x720@30   30.00*+`.
This is a fixed ceiling, not feedback from the worker: at 30 Hz Chromium still
renders frames the worker does not take whenever the worker is slower than
that, and every page-visible rate (`requestAnimationFrame`, CSS animation,
video presentation) and the delay before an input's first frame follow the
lower rate. Evidence: the accepted values are unit-tested, and the software
fixture checks in a real Xorg that the reported mode carries the rate before
and after client mode switches. On one Raspberry Pi 4 Chromium followed the
reported rate; see the
[lab plan](BPH_00009_GPU_LAB_PLAN.md#second-round-pacing-and-a-leaner-compare)
for what that did to the worker and to latency.

`BPANE_GPU_REFRESH_HZ=auto` chooses the rate by frame size instead: modes up
to 1280×720 pixels are reported at 60 Hz and larger ones at 30 Hz, each as the
driver's copy (`1280x720@60`, `1920x1080@30`). A copy is reported at 60 Hz
too because replacing the output's mode list is what makes Chromium read the
rate again after a resize: it caches the interval until RandR sends an output
change. The 921,600-pixel threshold and the 30 Hz come from the one pair of
measurements in [idle work under pacing](#idle-work-under-pacing), not from a
model of the worker; the rate does not follow the worker's measured pass time.
Evidence: the rule is unit-tested, and the software fixture checks in a real
Xorg that a client's 60 Hz 1920×1080 mode is reported as `1920x1080@30` and a
return to 1280×720 as `1280x720@60`. Not run on V3D hardware.

## Present pacing by the capture worker

`BPANE_GPU_PRESENT_PACING=1` is a second opt-in lab setting, off by default. It
replaces the fixed ceiling above by feedback: the worker's own captures decide
when Chromium's next frame completes. Compose passes the one variable to both
services, and each half does one thing:

- **Browser.** The launcher leaves out `--disable-gpu-vsync` and drops a
  caller's copy of it; no other flag changes. Chromium then keeps its swap
  interval of one. Read from the pinned Mesa source: its presents then target
  the next tick of the display's clock instead of completing at once, it keeps
  two back buffers, and it waits for one to become idle before rendering into
  it. The readiness check refuses a browser whose reported command line still
  carries the flag (`GPU_VSYNC_DISABLED`) and any value other than `0` or `1`
  (`GPU_PRESENT_PACING_INVALID`).
- **Display.** The driver delivers a queued present only once the lease
  consumer has acquired the frame currently on the root, or once that frame
  has been there for `BPANE_GPU_PRESENT_HOLD_MS` (20 to 500, default 100).
  After four frames in a row replaced that way the consumer counts as parked
  and nothing waits until it acquires again. Without a consumer, or after it
  disconnects, nothing waits at all. A present that follows the previous one by
  at least a full period is delivered at once instead of at the next tick, so
  keeping the swap interval does not delay a single change by up to a tick;
  the reported counter then runs at most one tick ahead of time. Other values
  stop the display at start-up with `BPANE_PRESENT_PACING_INVALID`.

Chromium should then stop at its third frame until the worker takes one, and
render about what the worker takes. That is the reading of the sources; none of
it has run on V3D. Known costs and limits, to be weighed against any gain:

- Frames are delivered in order. Up to two rendered frames wait behind the one
  on the root, so during a continuous animation a captured frame can be about
  three capture periods old instead of one.
- While both buffers are queued, Chromium's GPU thread waits inside Mesa, and
  everything else on that thread waits with it: raster of other content, WebGL,
  video frames, screenshots. Each wait ends with the worker's next capture or
  the hold time.
- Every page-visible rate follows the worker.
- A worker slower than the hold time gets one extra, uncaptured frame per hold
  time; one slower than four hold times is parked, and Chromium runs at 60 Hz
  until its next capture. Choose the hold time above the worker's cycle.
- Two presents made within the same tick replace each other in Xorg, so an
  occasional frame is still rendered and never shown. Timed events without a
  frame are held like presents. Chromium turns its swap interval off by itself
  when more than one of its windows swaps.
- The capture owner can delay other clients' frames by at most the hold time
  each. It cannot stop them.

While frames are delivered to an attached consumer the display logs, at most
every ten seconds and when the consumer disconnects, one cumulative line:

```text
BPANE_PRESENT_PACING_STATS reason=interval acquired=… delivered=… pulled_in=… held=… held_ms=… replaced=… parked=…
```

`delivered` close to `acquired` means the worker is setting the pace;
`replaced` counts frames that were on the root and never captured; `parked`
above zero means the hold time is too short for this worker. `held_ms` over
`held` is the mean time a frame waited for a capture.

```sh
BPANE_GPU_PRESENT_PACING=1 docker compose -f compose.yaml -f compose.gpu.yaml up -d browserpane
docker compose -f compose.yaml -f compose.gpu.yaml logs gpu-display | grep BPANE_PRESENT_PACING
```

Both images must contain the setting; an older display ignores it silently, so
look for `BPANE_PRESENT_PACING_READY` in `/tmp/Xorg.log` of the display. To
separate the effect of the swap interval from the pacing, the
[render pilot](../scripts/render-pilot/README.md) can also run the browser half
alone.

On one Raspberry Pi 4 the coupling to the lease extension, Chromium and Mesa
with a swap interval, and the counters worked as described in more than ten
pilot runs with exact pixels; no run parked. The numbers are in the
[lab plan](BPH_00009_GPU_LAB_PLAN.md#second-round-pacing-and-a-leaner-compare).
One of those runs had latency outliers up to 170 ms at p95 that a repeat did
not show; their cause is not known.

Evidence without a GPU: the pacing rules are unit-tested as pure
logic, including a model of a two-buffer producer against consumers of
different speeds, one that stalls and one that returns; a real Xorg on the
software fixture passes its timed Present checks with pacing enabled, but that
fixture has no frame lease and therefore no consumer; the launcher and the
readiness check are unit-tested. An earlier native test on
the retired display waited for an idle server's next tick with a swap interval
of one, see [native damage metadata](NATIVE_DAMAGE_METADATA.md); delivering the
first present after a pause at once is meant for that case and is equally
unmeasured there.

### Idle work under pacing

Measured on one Pi 4 at 1920×1080: with pacing at the default 60 Hz a page
step that depends on Chromium's idle tasks (36 `canvas.toBlob` encodes with a
static screen) took 40 s or more instead of under 5 s, while it was
unaffected without pacing and with pacing at `BPANE_GPU_REFRESH_HZ=30`. The
paced delivery rates and input latency at 30 Hz matched those at 60 Hz in one
run; 20 Hz cost input latency. At 1280×720 the step was about a fifth slower
paced. The mechanism is not established. Until it is, pair pacing with a
30 Hz refresh at frame sizes where the worker stays well below 60 batches per
second (`BPANE_GPU_REFRESH_HZ=auto` does that by frame size), and treat
pacing as unsuitable for a default.

What reading the sources (Chromium 156, ANGLE's GLES-on-EGL backend, Mesa
25.0's DRI3 loader and this driver) rules out:

- Chromium itself runs the same way paced and unpaced except for the GL swap
  interval. `--disable-gpu-vsync` reaches only `SkiaOutputDeviceGL`, which
  then calls `eglSwapInterval(0)`; both runs use a `DelayBasedBeginFrameSource`
  at the XRandR interval. Only `--disable-frame-rate-limit` selects the
  back-to-back source.
- Neither the swap acknowledgement nor presentation feedback waits for a
  Present event. The swap is synchronous and the feedback comes from a GL
  fence or GPU timer (`GLSurfacePresentationHelper`). ANGLE's GLES-on-EGL
  backend exposes no sync control, so Chromium never reads the driver's
  UST/MSC.
- Mesa blocks the GPU thread only when both back buffers are busy
  (`dri3_find_back`), that is, when two presents are queued. A static screen
  makes about one a second.
- The driver delivers such sparse presents at once. The simulator test
  `sparse_presents_are_delivered_at_once_paced_and_by_the_next_tick_unpaced`
  reproduces the device's counters (every delivery pulled in, none held), and
  no present in it waits longer than the server timer's millisecond.

What fits: each encode taking a second or more matches `toBlob`'s idle-task
start timeout (`kIdleTaskStartTimeoutDelayMs`, 1000 ms on desktop). That
suggests the renderer got no idle period for a second at a time. Blink starts
a short one after a commit only while the current time is still before the
BeginFrame's `frame_time + interval`, or when cc reports that no main frame is
expected (`ProxyMain::MaybeIdleMainThread`). A 16.7 ms interval under
1920×1080 load leaves far less room for either than 33 ms does. Why the swap
interval should matter as well is open. A trace on the device would show it:

1. On a fresh profile at 1920×1080, run the page workload's `p` step four
   times: `presentPacing` `paced`, `vsync` and `off` at `refreshHz` 60, then
   `paced` with `refreshHz` `auto`. Record the page's `generateMs` and the
   display's `BPANE_PRESENT_PACING_STATS` lines.
2. If `vsync` is as slow as `paced`, the swap interval is the cause and the
   driver's gate is not. If `vsync` is as fast as `off`, the gate is involved
   even though the counters show no hold. If the `auto` run is not near the
   `off` run, the size rule does not mitigate it.
3. Repeat the slowest case with a trace that adds
   `disabled-by-default-renderer.scheduler` to the pilot's categories. Count
   `StartIdlePeriod`, `NotStartingIdlePeriodBecauseDeadlineIsTooClose` and
   `EnableLongIdlePeriod` on the renderer's main thread. Next to them, count
   `ProxyMain::BeginMainFrameNotExpectedSoon` and `…NotExpectedUntil` (cc),
   `Swap throttled` (viz), and the duration of
   `NativeViewGLSurfaceEGL:RealSwapBuffers` (gpu). No idle periods with
   `NotExpectedSoon` absent points to cc keeping BeginFrames. Idle periods
   refused as too close point to late BeginFrames. Long swaps point to the
   GPU thread.

Step 1 was run on one Pi 4 with the GPU kept powered (`power/control` `on`,
see "Stalled GPU device"), which the earlier slow runs did not have. Time to
generate the 36 pictures, fresh profile each, 1920×1080:

| Pacing | Advertised refresh | Window | Runs | Generation |
| --- | --- | --- | --- | --- |
| `paced` | 60 | 1 | 3 | 4.2–4.3 s |
| `paced` | 60 | 2 | 1 | 3.9 s |
| `paced` | `auto` (30 here) | 2 | 4 | 3.6–3.9 s |
| `paced` | 30, the build before | 2 | 2 | 4.3 s and 44.2 s |
| `vsync` | 60 | 1 | 2 | not finished after 60 s, both |
| CPU mode | — | — | 5 | 4.4–5.1 s |

- The stall is intermittent, not a property of 60 Hz: paced runs at 60 Hz
  were fast four times out of four here, and one of two runs at 30 Hz was
  slow. A lower advertised refresh is therefore not a reliable remedy.
- 44.2 s is 36 times 1.2 s, the idle-task start timeout once per picture
  again.
- `vsync` without the driver's gate stalled both times, so the gate is not
  needed for the stall. In that mode Chromium also produced 17–59 frames per
  second in the heavy workloads of which the viewer received 3–8.
- Whether keeping the GPU powered changed the paced case is not shown: the
  build and the boot differed as well.

Step 3 is still open; `vsync` at 60 Hz is the case to trace, since it
reproduced twice. A page that waits on `requestIdleCallback` would be
affected in the same way as `toBlob`. The pilot's page workload therefore
records two seconds of idle callbacks on the still page before the pictures
(`content.idle`) and the slowest picture (`content.slowestPictureMs`).

Eleven runs with that probe on the same device (nine paced or CPU, one
`vsync` at 60 Hz, a later build) did not stall: generation took 3.3–5.8 s
in all of them, the `vsync` run included, so that case is intermittent too.
The probe counted 21–38 idle callbacks in its two seconds. In four runs, one
of them in CPU mode, one callback came only by its one-second timeout, with
the slowest picture at 0.26–0.70 s against about 0.1 s for a typical one. A
second without idle time therefore happens in both modes on a still page;
what distinguishes the stalled runs is that it repeats for every picture.

A later window caught the stall with the probe. Four paced GPU runs at
1920×1080 and 30 Hz, one after the other on the same images:

| Run | Pictures (`generateMs`) | Slowest picture | Idle callbacks in 2 s | Of those by timeout |
| --- | --- | --- | --- | --- |
| 1 | 49.3 s | 6.1 s | 2 | 2 |
| 2 | 37.4 s | 2.8 s | 2 | 2 |
| 3 | 3.5 s | 0.30 s | 33 | 0 |
| 4 | 3.7 s | 0.43 s | 24 | 1 |

In the stalled runs the still page was given no idle period at all: both
callbacks of the two seconds came by their one-second timeout. That is the
state before the first picture, so the stall is a condition of the session,
not of the pictures, and work that waits for idle time then proceeds only on
its timeouts, about a second at a time, which is what 36 pictures in 37 to
49 s amount to. Key press to pixel times, update rates and every pixel
comparison of those two runs were like the other two, so the display path
itself was not slow. The two stalled runs were the first two of the window
and differed in `BPANE_BACKGROUND_TABS` (`run`, then `throttle`), as did the
two that followed, so that setting is not the cause. What puts a session into
this state is still open; with the probe a stalled session can now be told
in two seconds, which makes it practical to trace only those.

## Keeping the GPU awake between inputs

The Pi's V3D device uses runtime power management: the kernel suspends it a
short time after its last job (100 ms on the device measured) and the next job
waits for it to resume. The pilot's default inputs follow each other within
about 50 ms and never see this. With `samplePauseMs: 300` in the pilot, so that
every input arrives at a suspended device, one Pi 4 on a wired LAN gave these
keyboard-to-pixel p50 values in milliseconds, 20 samples per phase, `lean`
stages, one run per row unless two values are given:

| | Sparse update | 32 px scroll | 64 px scroll |
| --- | --- | --- | --- |
| CPU mode, paused inputs | 33 | 55 | 55 |
| GPU mode, inputs without pause | 38 | 56 | 66 |
| GPU mode, paused inputs (two runs) | 54–55 | 73–74 | 83 |
| The same with the kernel's autosuspend delay raised to 5 s | 39 | 57 | 65 |
| The same with `BPANE_GPU_KEEP_WARM_MS=3000` and the kernel default | 36–38 | 58 | 66–68 |

An input after a pause cost about 17 ms more in GPU mode and nothing more in
CPU mode; keeping the device powered removes the difference.

`BPANE_GPU_KEEP_WARM_MS` on the display service is an opt-in lab setting, off
when unset or `0`, at most `60000`. For that many milliseconds after each
captured frame the capture worker submits an empty command buffer whenever its
loop has been idle for 30 ms, which keeps the device from suspending. The
submissions read and write nothing. A value that is not a plain whole number
in range stops the worker. The worker logs the setting at start and the number
of submissions in its `GPU tail stopped:` line. The window only follows
captured frames, so the first input after a longer silence still pays the
resume once.

The cost is that the GPU stays powered for the window after the last change;
its effect on power draw and temperature has not been measured. The rule that
decides when a submission is due is unit-tested. An operator who controls the
host can instead raise
`/sys/bus/platform/devices/<v3d device>/power/autosuspend_delay_ms`, which
covers every GPU client and needs no worker setting; that is a host change
outside this bundle and does not survive a reboot unless it is made
persistent there.

## Setup and limitations

Build the current paired application from the pinned source plus all patches,
then apply `Dockerfile.gpu` as described in [GPU.md](GPU.md). Set
`BPANE_GPU_BROWSER_IMAGE` to that local image and use:

```sh
docker compose -f compose.yaml -f compose.gpu.yaml build gpu-display
docker compose -f compose.yaml -f compose.gpu.yaml up -d browserpane
```

Keep the exact previous image IDs and Compose configuration for rollback. Stop
the old browser before switching its display. Retain the same profile and shared
folder mounts. Test on disposable synthetic data before using a real profile.

This experiment currently supports one interactive viewer and capture sizes up
to 1920×1080. Hermes/CDP uses the same browser and does not consume a viewer slot.
A second viewer reads "In use by another viewer · waiting…" and is given no
connect ticket; a hidden tab in another browser holds the slot like a visible one.
Load the paired, freshly built viewer; older cached JavaScript cannot acknowledge
GPU leases. Without the optional video layer below, animated content travels as
lossless tiles. No hidden parallel CPU capture loop is used.

## Capture failure recovery

Deploy the application and display health changes together. A failed Vulkan
consumer now exits its listener as well: retaining a Unix socket after losing
capture must not look healthy. The display supervisor restarts Xorg and creates
a new display generation. The browser's existing generation watchdog then closes
Chromium and restarts the shared session against that generation; the saved
profile stays on its original mount. The viewer reconnects automatically.

A separate one-byte-per-second progress pipe watches the consumer loop, not
screen damage or frame rate. Static screens, no viewer and parked ACKs are valid
states. Fifteen seconds without loop progress terminates the consumer, with a
bounded TERM/KILL sequence. A separate runtime monitor detects an unresponsive
listener after three failed five-second health checks. Docker's existing
`restart: unless-stopped` policy handles process exits; an unhealthy flag alone
is not the restart mechanism. Containers deliberately stopped by an operator
remain stopped. Recovery takes additional display/Chromium startup time.

Health uses a private same-UID Unix socket with a fixed eight-byte response,
bounded connection time and no GPU capture, raw-pixel readback or periodic disk
writes. Browser `/healthz` and GPU readiness include this check only when
`BPANE_GPU_TAIL=1`. These changes do not fix the underlying GPU-hang trigger or
guarantee recovery from a wedged kernel/device requiring a host reboot. In-memory
page state can be lost during recovery; persisted browser profile data remains.

Fault regressions cover clean exit, abnormal exit, killed/stopped worker, healthy
idle progress, a receiver that closes mid-packet or with output unread, and a
socket whose server does not reply. Hardware qualification must use an isolated
display and synthetic content, never a live profile.

A receiver that closes or resets the tail socket ends that session normally:
leases are released, the worker exits with status 0 and the listener accepts the
next receiver. Earlier it counted as a worker failure and restarted the display
generation, which a reconnecting host could trigger at will. A receiver that
stays connected without reading for five seconds, a malformed command and every
internal failure still exit with status 1 and restart the generation. Output is
sent with `send`, so a standalone `--serve` needs a stream socket as stdout.
While a video lease is active the consumer wakes every 4 ms to notice damage
events that the video worker's round trips moved into the X client queue; idle
polling is unchanged. These paths ran only against software fixtures and socket
pairs, not on Pi/V3D hardware.

### Acknowledgement timeout

A batch that stays unacknowledged for five seconds makes what the viewer holds
unknown. The worker then drops all sender state, returns both leases and parks:
it captures nothing until

- an acknowledgement arrives after all, for any batch of its stream, applied
  or rejected: it resumes at once;
- the host asks for a refresh (a joining viewer or a cache miss): at once, as
  before;
- or the retry delay has passed: 2 s after the first timeout, doubling with
  every further timeout to at most 30 s.

Resuming sends a full refresh that depends on nothing sent before, exactly
like the one a reset request produces, under the same five-second timeout,
and nothing else until the viewer acknowledges it, whatever the
[acknowledgement window](#acknowledgement-window). That acknowledgement ends
the outage, and the next one starts again at 2 s. Earlier the worker stayed
parked until a refresh request and ignored a late acknowledgement, so a viewer
that stayed connected kept a frozen picture until it reconnected. There is no
setting. Each step is logged:

```text
GPU tail: ACK timeout; parked, full refresh in 2000 ms unless the receiver answers first (timeout 1 of this outage)
GPU tail: no answer while parked; full refresh (retry 1)
GPU tail: acknowledgement of 812 after its timeout; full refresh now
GPU tail: refresh requested while parked; full refresh now
GPU tail: acknowledged again 9120 ms after the first timeout (2 timeouts)
```

and the `GPU tail stopped:` line counts `timeouts=` and `retries=` (those
after a delay).

The refresh opens with the grid configuration, which the viewer treats as a
snapshot: it cancels every batch it has received and not yet drawn (they are
never drawn or acknowledged), forgets them in its list of batches awaiting
acknowledgement, resets its drawing state and draws the refresh. Batches it
drew before the refresh arrived are acknowledged first, in order. No such
acknowledgement can be taken for the refresh's: the stream epoch is the same
for the worker's whole life, but batch serials only grow, and the worker
accepts an acknowledgement only for a serial it still has in flight. Anything
else is stale; while parked, a stale one is what resumes the worker.

A receiver that is gone closes the worker's socket. The worker reads its
socket first on every turn and wakes at least every 50 ms while parked, so it
ends as before. A loop check stops the worker should it ever hold a lease
while parked.

A viewer that is alive but needs more than five seconds per batch, for
example for a 2 to 3 MB refresh at 1920×1080 below about 4 Mbit/s, times out
every refresh. Its acknowledgement then arrives late and resumes the worker
with the next refresh at once, or, if it comes after the delay, finds a retry
refresh already queued behind the first one. Either way the picture is
replaced by a full refresh about as often as the link can carry one, instead
of freezing, but no differences flow while a batch takes more than five
seconds and the link carries full frames only. Retries are at most one per
delay and the delay grows with each timeout, so what is queued for such a
viewer stays bounded while one refresh takes less than the timeout and the
longest delay, 35 seconds; a still slower viewer fills its queue in the
gateway, which closes it for a reconnect as before.

A progress signal that already exists could tell slow from gone after the
first slow batch; it is not used yet. Every late acknowledgement shows that
the viewer is there and how long its batch took. The worker could stretch the
timeout of its next batches to twice that, within a bound, and shorten it again
as acknowledgements come faster; one late refresh later the slow viewer would
get differences again. Within a batch there is no such signal: the viewer
acknowledges whole drawn batches, and the gateway's delivery progress does not
reach the host. Telling a slow viewer from a gone one during its first slow
batch would need a new message.

Evidence is unit tests of the state machine (timeout, late acknowledgement,
retry after the delay and not before, the delays and their cap, recovery, a
refresh request during a delay, one refresh at a time) and of a model of the
worker's loop that checks that no lease is held while parked, with a silent
receiver over two minutes and with a late acknowledgement, plus the worker's
Docker build. Not run on hardware. On a device, stopping the viewer's script
for ten seconds (a debugger pause in the viewer tab) should show the park, a
late-acknowledgement or retry line and the recovery line, with exact pixels
after.

### Hidden viewers

With `BPANE_GATEWAY_PAUSE_HIDDEN_VIEWERS=1` on the browser service (see
[CONFIGURATION.md](CONFIGURATION.md#hidden-viewers); off by default) the
gateway sends a hidden viewer no picture, and when no connected viewer can see
the picture it tells the host, which forwards a picture command (`0x11`,
second byte `1`, third byte `1` to pause and `0` to resume, the rest zero) to
the worker. On pause the worker drops all sender state and returns both leases
as on an acknowledgement timeout, then captures nothing: no batch is awaited,
so nothing times out, and there is no retry. Damage, late acknowledgements
and refresh requests do not end the pause; only the resume command does,
with a full refresh. A pause also ends an outage, so the next timeout starts
again at 2 s. The loop check that no lease is held covers the pause as it
covers parking. Each change is logged:

```text
GPU tail: no viewer can see the picture; paused, nothing captured or awaited
GPU tail: a viewer can see the picture again; full refresh now
```

Without the setting the command is never sent. A worker without this change
stops on it as on any malformed command, which restarts the display
generation, so deploy the browser and display images together. Evidence is
unit tests of the worker's state machine and loop model (a paused sender over
an hour without an answer takes no lease, times nothing out and never
retries; a pause ends an outage) and the
worker's Docker build, plus the host's command mapping; not run on hardware.
Why a hidden viewer led to acknowledgement timeouts, and the local CPU-mode
measurements, are in "Hidden viewers" in [OPTIMIZATIONS.md](OPTIMIZATIONS.md).

On a Pi in GPU mode, with the setting on and then off, and Chrome on the
viewer's computer (not headless), a measurement would be:

1. Start the viewer on a page that keeps changing (a playing muted video or an
   animation), and read `curl -fsS http://127.0.0.1:8932/viewer-presence` in
   the browser container: `{"viewers":1,"present":1}`.
2. Hide the viewer for ten minutes, once by switching to another tab and once
   by minimising the window (and, if possible, by locking the screen), so that
   Chrome's once-a-minute timer throttling applies after five. Record the
   presence answer (`"present":0` while hidden and silent), the browser and
   display containers' CPU (`docker stats`), the bytes the Pi sends (interface
   counters) and the worker's and gateway's log lines: the two above, `GPU
   tail: ACK timeout`, `GPU tail: no answer while parked`, `heartbeat timeout,
   deactivating session`, `browser read error`, `bounded egress lane full`,
   and the `timeouts=` and `retries=` of `GPU tail stopped:`.
3. Show the viewer and record the time until the picture shows the page's
   current state and whether a click and a key press take effect at once.
4. Repeat with the hidden page playing sound: it should stay connected, keep
   its sound, count as present and get no picture.

With the setting on, the expectation is zero timeouts, retries, heartbeat
timeouts and reconnects while hidden, idle worker and host CPU and a full
refresh on showing; with it off, the reported symptoms, if the trigger was the
one described there.

A first run on one Raspberry Pi 4 in GPU mode with the setting on covered only
the case of no viewer at all: when the pilot's viewer left and returned, the
worker logged `no viewer can see the picture; paused, nothing captured or
awaited` and `a viewer can see the picture again; full refresh now`, its
closing line had `timeouts=0 retries=0`, and the pixel comparison after the
return matched. The four steps above, with a hidden tab of a desktop Chrome,
are not run yet.

### Stalled GPU device

The recovery above assumes the device still executes jobs. One observed failure
does not: on a Raspberry Pi 4 a binner and a render job timed out together, the
kernel's two timeout handlers blocked each other in the reset path, and from
then on no job of any client completed. Chromium's GPU process then exits at
start-up and the display cannot initialise, so the old behaviour was an endless
restart loop. Weeks later the kernel still held about 740 MB of device buffers
with no client left to free them. Only a host reboot ends that state.

`bpane-gpu-stall-check` recognises it without opening the device. It resolves
`/dev/bpane-render` to the kernel's `gpu_stats` attribute in sysfs and reads it
four times over three seconds. A queue is stalled when its completed-job count
stays the same while its busy time advances with the kernel's own clock for the
whole window: a job that occupies the queue and never finishes. It prints one
line and exits with status 0 (`BPANE_GPU_DEVICE_OK`, or
`BPANE_GPU_DEVICE_STATS_UNAVAILABLE` when the attribute is missing or
unreadable, which is no evidence and never treated as a stall) or status 3
(`BPANE_GPU_DEVICE_STALLED queues=…`).

The display start script runs the check before Xorg, the first device client.
While the device is stalled it starts nothing, logs the verdict on the first
round and then every ten minutes, and checks again every 30 seconds; the
container stays up and unhealthy, so Compose does not start the browser against
it. A running display repeats the check in a loop of its own and closes after
two consecutive stalled observations, about fifteen seconds, then parks at the
next start. The browser container loses its display, exits and is restarted by
Docker; what that start does is described
[below](#software-fallback-of-the-browser).

The verdict is deliberately narrow. It needs a kernel that publishes
`gpu_stats`, and it cannot see a device that is slow, lost its context or
recovered through a successful reset. One job that legitimately runs for the
whole window is also reported; the repeated check lets the display start once
it completes.

Evidence: the verdict is unit-tested against readings recorded from that Pi,
and the parking and running-display loops against a scripted checker. On the Pi
itself, still in the stalled state, the check reported `queues=bin,render` from
inside an unprivileged container, and the display image parked for a 40-second
observation with no Xorg process, no restart, an unhealthy status and an
unchanged kernel buffer count. That is one device and one fault.

A second stall on the same device, on a kernel that serialises those timeout
handlers, looked different and was caught by the running display: after about
seventeen hours and 1.9 million jobs, in a quiet phase with no viewer
connected, the worker's fence wait timed out, the display restarted its
generation once, reported `queues=bin,render` and parked. The kernel logged
nothing, no kernel worker was blocked, no buffers were held, and the device
sat runtime-suspended with a job counted as running on both queues. That
points at the device's runtime power management, which suspends it 100 ms
after its last job, without establishing it. An operator can take that path
out with `power/control` set to `on` for the V3D platform device (a udev rule
makes it last across boots); whether it prevents the stall is not known, and
the keep-warm window above does not, because it only spans the time after a
capture.

### Software fallback of the browser

A parked display protects the device, but it left the browser container
restarting about every 35 seconds for as long as the host was not rebooted: each
start waited 30 seconds for a display that would not come, and Docker's own
restart delay only grows for containers that exit within ten seconds. The
browser container now decides for itself, at every start and before it starts
anything:

1. `runtime/start.sh` runs the same `bpane-gpu-stall-check` against
   `/dev/bpane-render`, only when the container is configured for the GPU
   pipeline. `Dockerfile.gpu` builds the checker from the display's sources,
   with their unit tests, for the browser image.
2. Two consecutive stalled verdicts (status 3) are required, about six
   seconds. Every other outcome is no evidence and leaves the start exactly as
   it was: a healthy device, an older kernel without `gpu_stats`, unreadable
   counters, a failing or missing checker. A missing device, a wrong group or a
   missing display therefore still fail in the GPU start, as before.
3. On a stalled device the container starts the CPU pipeline of `compose.yaml`
   through the same pinned start script: a dummy X server of its own, software
   Chromium and CPU capture, on the same profile, with the same Chromium, the
   same profile lock and the same graceful shutdown. Nothing in that pipeline
   opens the render or display node. It logs the verdict and then

   ```text
   BPANE_GPU_FALLBACK reason=device-stalled rendering=software
   ```

4. With `BPANE_GPU_STALL_FALLBACK=0` it starts nothing instead, logs why, and
   exits after the hold described below.

There is no setting, file or test hook that selects the fallback; the only way
in is the checker's verdict about the mapped device.

**Why the browser decides.** The alternative was a verdict published by the
display through the shared volume. That would be stale after a reboot until the
display wrote it again, and it would make the browser depend on the state of the
one container that is parked. Reading the counters needs no privilege and no
device access, so each container asks the kernel itself.

**Coexistence with the display.** The browser container still joins the
display's IPC namespace and shared-memory mount and shares its X11 socket
volume; Compose fixes those per container, not per start. The fallback X server
therefore uses display number 98, not 99: neither side ever removes or replaces
the other's socket, whichever starts, parks or exits first. Patch `0041` makes
that number selectable in the pinned start script. The shared-memory mount is
the display's 512 MiB, the size the CPU service has of its own. A fallback
session keeps running when the display container restarts.

**Visibility.** The session is healthy, because the viewer and Hermes work, and
it is marked everywhere a GPU session is asserted:

- the log token above, once per start, after `BPANE_GPU_DEVICE_STALLED`;
- `/healthz` answers 200 with `browserpane-hermes gpu-fallback=device-stalled`;
- the container health check prints `BPANE_GPU_FALLBACK rendering=software`
  into Docker's health log (`docker inspect`);
- `node /app/server/check-gpu.js` exits 1 with `GPU_FALLBACK_ACTIVE`, before it
  looks at the renderer, which it would reject as well;
- `node /app/server/doctor.js` reports `"gpuFallback": "device-stalled"`.

The viewer page itself shows no indicator. The render and workflow pilots
create their browser with `BPANE_GPU_STALL_FALLBACK=0`, and the render pilot
also refuses a GPU arm whose browser carries the fallback marker.

**Return to GPU mode.** The decision is made again at every container start
and nothing is remembered between starts. After a host reboot the counters are
healthy and the ordinary start is a GPU start. A fallback session does not watch
for the device recovering: if a verdict ever turned out to be temporary, restart
the browser container to return.

**Hardware video, decoding and lab settings.** `BPANE_GPU_VIDEO` belongs to the
display and has no effect on a fallback session. `BPANE_H264_MODE=video_tiles`
is also the CPU pipeline's setting. The fallback switches off present pacing
and the hardware decoder, which need the GPU display; in the decode image the
Chromium package and its launcher options stay the same, without the decoder.

**Start orders.**

| Situation | Result |
| --- | --- |
| The device stalls under a running GPU session | The display closes and parks. The browser container exits and Docker restarts it; that start is the fallback. |
| The browser container restarts for any reason while the display is parked | Fallback. |
| Host reboot | The device works again and the check passes: the ordinary start is a GPU start. The order in which Docker starts the pair is the last row's concern, as before. |
| Docker daemon restart while the device is stalled | The display parks; the browser falls back, provided Docker starts it while the display container is running (last row). |
| `docker compose up` while the display is parked | Compose reports the unhealthy dependency. A running browser whose configuration is unchanged keeps running; one that Compose has to create or recreate is created and not started. Start it with `up -d --no-deps browserpane` and the same override set. |
| The display container is not running at the moment Docker starts the browser | Docker cannot join the display's IPC namespace, fails the start and does not retry. Nothing inside the browser container can change that. Start the pair again once the display is up. |

The last row is how the shared IPC namespace has always behaved; a parked
display is a running container, so the stalled-device case does not depend on
it. A display that keeps exiting for another reason can still leave the browser
stopped.

**No restart loop.** A GPU-configured container whose start did not become
ready, and that was not asked to stop, holds before it exits: 10 seconds after
the first failed start, then 20, 40, 80 and 160, then five minutes each time.
It logs `BPANE_GPU_START_BACKOFF failures=N seconds=S`. The count lives in the
container's own writable layer, survives restarts, and is cleared by the first
start that becomes ready or by recreating the container. A stop request during
the hold ends the container at once. This covers the fallback switched off on a
stalled device, a display that is missing for another reason, a failed
readiness check and a fallback whose own start fails. CPU mode has no hold, and
a session that ends after it was ready restarts at once, as before.

Evidence, all of it local and synthetic; none of this has run on V3D hardware:

- Unit tests drive the gate with a scripted checker and the whole of
  `runtime/start.sh` in a sandbox of stand-in programs: stalled, healthy, one
  stalled observation, no evidence, fallback off, invalid setting, a start that
  fails for another reason, the hold sequence and a stop request.
- In containers on a development machine without any GPU, a fixture directory
  was mounted over `/sys/dev/char` and `/dev/null` mapped as both device nodes,
  so the real checker in the real images read synthetic counters. With stalled
  counters the real display image parked and Compose created the browser
  without starting it; started with `--no-deps`, the browser came up healthy in the
  fallback, with every signal above, an X socket numbered 98 only, the profile
  in its volume and no process holding a device node open (a snapshot of the
  open descriptors, not a trace). Ending the session from inside produced one
  Docker restart into the fallback again, and restarting the display container
  left the session running. `docker compose up` left a running, unchanged
  fallback browser alone and replaced a changed one with a container it did
  not start. With healthy counters and no usable display, the GPU start failed
  and held 10, 20 and 40 seconds, and with absent counters 10 and 20; when the
  counters then stalled, the next start was the fallback and the count was
  gone. With the fallback off, no X server or Chromium existed, the holds were
  10 and 20 seconds and a stop during the hold took effect at once. In one
  phase the display container was itself restarting when Docker restarted the
  browser, and Docker left the browser stopped: the last row of the table.
  The decode image started its own Chromium package in the fallback the same
  way.
- Not shown anywhere: a real stalled device under this change, Chromium's
  software rendering speed on a Pi, either launcher in a fallback on a Pi, and
  the order in which Docker starts the pair after a reboot or daemon restart.

## Optional Pi 4 hardware video regions

`compose.gpu-video.yaml` adds video to this experimental GPU pipeline. It is
separate because not every Raspberry Pi has the same codec hardware/driver.
Identify the node whose `/sys/class/video4linux/video*/name` is
`bcm2835-codec-encode` (commonly `/dev/video11`), not a camera or decoder. Set:

```sh
export BPANE_GPU_VIDEO_DEVICE=/dev/video11
export BPANE_GPU_VIDEO_GID=$(stat -c %g "$BPANE_GPU_VIDEO_DEVICE")
docker compose -f compose.yaml -f compose.gpu.yaml \
  -f compose.gpu-video.yaml config --quiet
# After building the paired application and display images:
docker compose -f compose.yaml -f compose.gpu.yaml \
  -f compose.gpu-video.yaml up -d browserpane
```

The extra device is mapped **only into the display service**, as
`/dev/bpane-video-encode`. No DMA heap, extra port, privileged mode or raw-frame
CPU mapping is needed. The display keeps UID 10000 and its DRI supplementary
groups; its primary GID is the encoder's group, avoiding duplicate group entries
when display and encoder already share a group. `BPANE_GPU_VIDEO=1` enables it
there; omit the video layer
to retain tile-only operation. `BPANE_H264_MODE=off` on the browser disables video
hints too. Use a viewer with H.264 WebCodecs support in a secure context (HTTPS,
or localhost); the browser chooses its local decoder implementation.

The existing CDP observer selects one visible playing HTML video in the shared
browser; it does not open another tab. It follows the DevTools-active tab, the
one the window shows, whenever that tab is visible, with or without input focus
(patch 0057; see [where video frames are lost](#where-video-frames-are-lost)).
Two fresh stable hints promote a region.
Hidden, moved, paused or removed hints revoke it immediately. A failed CDP probe
gets one bounded retry with a new request ID before reconnecting; GPU hint age
is capped at 1200 ms, covering the two 450 ms attempts plus scheduling jitter.
Re-reading the same observation never renews that age. This distinguishes a
briefly busy renderer from an explicit region exit. A hint names the frame
size the capture worker last reported, so the worker, which uses a hint only
for frames of the size it names, no longer depends on a resolution request in
the same session. Canvas/WebGL animations
remain lossless tiles. Crops use even pixel edges for 4:2:0, independent of the
64-pixel tile grid; uncovered edge pixels remain lossless.

### Tiles beside a video region

While a region is active the tile worker keeps capturing the rest of the page
as before, as often as acknowledgements allow. On a page that animates around
its player that is one GPU compare-and-encode pass per frame for a few
kilobytes, on the same GPU queue Chromium composites the video on.
`BPANE_GPU_VIDEO_TILE_SPACING_MS` on the display service is an opt-in lab
setting for that case: the least time between two tile captures while a video
region is steady, a whole number from 16 to 1000. The default, 16, is the
ordinary spacing and changes nothing; any other value stops the worker.

Steady means the region is active, its hint is fresh and the encoder has not
failed. A new or moved hint, an expired one and an encoder failure are
captured at the ordinary spacing, so entering, moving and repairing a region
are not delayed. What is delayed, by at most the configured time, is every
change outside the region while it plays: a typed character, a hover, a
scroll of the page below the player. With the setting on the worker logs
`GPU tail: N ms between tile captures beside a steady video region (lab
setting)` at start.

Evidence: the rule and the accepted values are unit-tested. On one Raspberry
Pi 4 without the setting, playing a web video in a real session, the tile
worker sent about 19 batches of about 28 KB per second beside the region
while Chromium presented 12 to 21 frames per second on a fully loaded CPU;
the setting has not been measured.

An independent video thread leases its own immutable GPU snapshot, crops and converts RGB to limited-range
BT.709 NV12 directly into a DMA-BUF exported by the V4L2 encoder. The raw buffer is
never CPU-mapped. Explicit Vulkan completion/foreign ownership transfer precedes
queueing; the input is not reused until the codec dequeues it. Only compressed
H.264 bytes are CPU-mapped/copied and forwarded through the existing bounded video
transport, NAL reassembler, WebCodecs decoder and WebGL/Canvas compositor.
This is not a claim of zero CPU work, zero GPU memory bandwidth or universal
hardware decoding on the viewer.

The first video frame retains a lossless background. Once the region is
acknowledged, fully covered tiles stop QOI/fingerprint work and carry no reusable
lossless cache token. Partial edge tiles compare their non-video pixels only;
video-only motion sends no duplicate lossless image. A change outside the crop
still encodes its boundary tile normally. Skipped boundary tiles discard their
cache-source token: the GPU ACK image may have changed where client lossless
pixels did not, so inheriting that token would be incorrect.
Moving/stopping video forces repair of its previous footprint even when the two
GPU images compare equal. Rejected ACKs cannot commit a new exclusion region.
Whole-screen scroll-copy is conservatively disabled while video owns a region
and through its exit repair; lossless tile caching remains active. This trades
some scroll bandwidth for correct ownership, rather than copying lossy video
pixels into static UI.

There is one codec input in flight, at most four bounded compressed buffers, a
1 MiB encoded-access-unit cap and a 500 ms codec completion deadline. Hardware
setup/codec failures restore lossless tiles; there is **no x11grab/libx264
fallback**. A failed unchanged region is not retried every frame. Video submission
is capped at 30 fps without capping unrelated tile updates to 30 fps. Actual
cadence remains bounded by capture, encode, transport and viewer decoding, but no
longer waits for each tile ACK. A complete acknowledged region authorizes video;
individual access units then follow their own 30 Hz deadline. Missed deadlines
do not build a catch-up queue.

The lease driver has three bounded slots: two for acknowledged/pending tile
images and one for video. The video thread owns a separate lightweight Vulkan
context and one hardware encoder; it shares the existing single XCB capture
owner, not Vulkan command buffers. Region change, reset and resize revoke an
internal generation before another tile announcement. An in-flight old encode
is discarded after revocation. Complete tile batches and video access units are
serialized on the private socket, so their bytes cannot interleave. The private
encoded-video header is now version 2; deploy patch 0029's host and the new
display worker together. The viewer/datagram protocol is unchanged, including
its existing same-rectangle re-entry limitation.

Patch `0030-video-stability-and-delivery.patch` adds bounded independent gateway
delivery lanes. Reliable tile/control/codec bytes retain stream order; video
datagrams wait for preceding codec/keyframe writes, not unrelated tile writes.
The queues cap at 2048 reliable messages (512 before patch `0040`) and 256 video fragments, with a shared
16 MiB + 5 byte budget (one maximum protocol frame), including in-flight writes.
Overflow reconnects only the affected viewer for a fresh snapshot; no dependent
tile or arbitrary H.264 delta is silently dropped. Network congestion and the
shared native output socket can still constrain cadence.

The viewer exposes `session.getVideoPresentationStats()` with decoded outputs,
superseded/rejected frames, texture commits, overlay clears and commit gaps.
Use differences over a bounded interval. Texture commits are not physical
scanout, and the legacy `video.decodedFrames` counter counts decode submissions,
not presentation.

Patch `0031-bounded-video-burst-presentation.patch` adds the complementary
keyframe fence: a new reliable keyframe cannot jump over older queued video
datagrams. A delta arriving over the network with a capture timestamp before
the latest IDR is discarded instead of corrupting the new decoder reference
chain. The native decoder queue is capped at eight submissions, tolerating a
brief 4–5 frame delivery burst without an unnecessary reset/keyframe wait.

Presentation retains at most three decoded GPU-backed frames and displays one
per animation frame, without a startup/prebuffering delay. Overflow closes the
oldest frames; after 50 ms, queued old motion is skipped toward the newest
available frame. At 60 Hz the extra two refreshes cost at most about 33 ms under
normal scheduling, not a growing playback backlog. Region exit/reset closes
all queued frames. This adds bounded viewer-side GPU surface retention, not
CPU pixel copies, Pi buffers, extra source tabs or a fixed testing delay.

### Verification boundaries

`Dockerfile.gpu-dummy` runs shader validation, a software-Vulkan NV12 pixel oracle
(crop, row stride, chroma offset, padding and colour conversion), and video-region
warm-up/exit/rejected-ACK tile tests. Host tests cover hint expiry, bounds, Annex-B
framing and matching complete-batch video ownership. Client tests cover late
video after exit and a crop that stays unchanged across screen resize.

`native/gpu-dummy/clients/src/bin/video_cadence_probe.rs` is an opt-in hardware
regression peer. `docker build -f Dockerfile.gpu-dummy --target client-build .`
compiles it as `/clients/gpu-dummy/clients/target/release/video-cadence-probe`;
no image installs it, and this Rust port has not yet been run against a Pi
encoder. Run only in a disposable 1280×720 display with
`BPANE_GPU_VIDEO_TEST=1` and a 20-second outer timeout, with the normal browser
stopped. It paints synthetic X11 content, delays every tile ACK by 250 ms,
validates independent version-2 video framing, moves the crop and checks exit.
Its FPS describes GPU-capture-to-encoded-output cadence, not client presentation
or Chromium playback. It must not connect to a real session or profile.

The explicitly enabled `bpane-vulkan-probe --video-probe` uses GPU-generated
synthetic images, not X11 capture or a Chromium profile. It requires
`BPANE_GPU_VIDEO_TEST=1` plus narrowly mapped render/encoder nodes and writes a
five-frame fixture to `/tmp/bpane-gpu-video.h264`. Run it in a disposable container
with a finite deadline, never by changing the running browser. The fixture can
then be checked with one disposable local browser:

```sh
node scripts/check-gpu-video-playback.ts /path/to/synthetic-probe.h264
```

This checks actual WebCodecs decode, crop dimensions, decoded colour tolerance,
unchanged pixels outside the video rectangle and lossless exit repair. Component
hardware and local viewer passes are not a full deployed-browser performance or
soak test; keep those evidence categories separate.

### Where video frames are lost

A session can carry tiles normally and still end with `videoFrames=0` in its
`GPU tail stopped:` line and `frames=0 discarded=0 bytes=0` with all spans zero
in `GPU video independent:`. That pair means the video worker never encoded a
frame: an encode that was tried counts a frame, a discard or logs
`GPU video: hardware encoder failed`. So the region was never authorized, and
the loss is before the encoder, in the chain below.

**The chain and its counters.** `BPANE_VIDEO_STATS=1` (browser and display
services, default `0`) adds the lines named here; they hold counts and sizes
only, no URL, title or page content.

1. Page. A playing `<video>` of at least 140×100 CSS pixels in the main
   document of the tab the window shows. Line `page video:` once a minute
   while the probe chose a video (patch 0060): what that element itself
   counted between two consecutive probe answers. `frames` and `dropped` are
   the increase of its `totalVideoFrames` and `droppedVideoFrames`,
   `presented` the frames it handed to the compositor (`na` where the browser
   does not say), `mediaMs` how far its media time moved and `playMs` the time
   on the clock, over `samples` answers. An answer without a video, or with
   another element, starts anew and adds nothing; a seek adds no media time.
2. Probe (host, `cdp_video.rs`). Every 80 ms it evaluates a small script in the
   followed target. A reply missing its 450 ms deadline is retried once; when the
   retry misses too, the hint is withdrawn and the target reconnected after
   800 ms. Line `video hint probe:` once a minute: `polls`, hints published
   with a region (`video`) and without (`other`), `retries`, `failures` (both
   attempts missed), `held` (see below), target scans (`rescans`) and the
   targets they connected to (`probed`), `switches` of the followed target,
   and `staleGaps`/`maxGapMs`: gaps between two answered video hints, with no
   answer without video between them, longer than the 1200 ms the GPU tail
   allows. A held repeat does not end such a gap: `held` says how many were
   bridged.
3. Hint commands (host, `gpu_tail.rs`). Ten times a second the latest hint
   becomes a command: visible, not ambiguous, a video region, younger than
   1200 ms, at least 64×64 inside the frame, seen in two fresh hints. Line
   `GPU video hints:` once a minute and once at the end (`closing=true`):
   `ticks` and how many commands carried a region (`sent`) or why not
   (`hidden`, `ambiguous`, `noVideo`, `stale`, `small`, `unstable`), the frame
   `size` the commands named and where it came from (`sizeFrom=worker` once the
   worker reported a grid, `request` before), and the encoded `accessUnits`
   and `bytes` the worker wrote.
4. Gate (worker tile thread, `native/vulkan-lease/src/live/video.rs`). A
   capture uses the region only when video is enabled, the encoder has not
   failed for it, the hint is younger than 700 ms, the hint names the captured
   frame's size and the region fits. The encoder is authorized when the viewer
   acknowledges a packet that carries the region. Line `GPU video gate:` once a
   minute and at the end: hint commands with (`hints`) and without (`cleared`)
   a region, captures that used a wanted region (`used`) or refused it
   (`disabled`, `failed`, `stale`, `size`, `bounds`), `authorized`; at the end
   also `encoderOpens`, `encoderFailures`, `frames` and `discarded`.
5. Encoder (worker video thread). At most 30 frames a second: lease, NV12
   conversion, hardware encode, write. The existing `GPU video independent:`
   line counts frames, discards and the time of each step.
6. Gateway. Video deltas leave as datagrams on their own lane and keyframes on
   the reliable stream. A full lane closes the viewer for a reconnect. The
   gateway's own counts are the first fields of the `viewer video:` line
   below: datagrams QUIC accepted (`queued`) or refused, keyframe frames put
   on the stream (`reliable`), datagram frames QUIC wrote into packets
   (`wire`), and for the whole connection `lostPackets`, `congestionEvents`,
   the current `rttMs` and `cwnd`. QUIC may discard a queued datagram that is
   still waiting when a newer one arrives and the congestion window is full;
   that shows as `wire` below `queued`.
7. Viewer. Line `viewer video:` (patch 0059), written by the gateway for each
   report a viewer sends: every ten seconds while video arrives
   (`reason=interval`) and once when its page is hidden (`reason=hidden`),
   for the `ms` since its previous report. `gatewayMs` is the time the
   gateway's fields cover, since the previous line for that viewer; it is
   longer than `ms` after an interval without a report and after a report
   that was not logged. After the gateway's fields come
   the viewer's own counts for that time, named as in the getters that
   follow: `datagrams`, `datagramBytes`, `units` (NAL units reassembled),
   `incomplete`, `duplicates`, the drop reasons, `submitted` (chunks given to
   the decoder), `decoded` (pictures it returned), `committed` (pictures
   drawn), `superseded`, `rejected`, `overlayClears`, then
   `maxCommitGapMs`, `commitGaps55` and `commitGaps105` (the longest time
   between two drawn pictures and how many were over 55 and over 105 ms),
   the same three for the arrival of NAL units, and `maxDecodeMs`. A time
   over one second is taken as a pause and not counted. An interval in which
   none of the viewer's counters moved sends no report, so a viewer that
   receives nothing at all writes no line; the next one then shows it, with
   `gatewayMs` and `queued` covering the silence. In the page itself:
   `getSessionStats().video`: `datagrams`, `datagramBytes`,
   `decodedFrames` (chunks given to the decoder) and `droppedFrames`.
   `getVideoDropStats()` (patch 0058): NAL units reassembled (`completed`),
   abandoned with fragments missing (`incomplete`) or received twice
   (`duplicates`), and dropped deltas by reason: `beforeKeyframe`, `late`,
   `lost` (behind a missing one), `backlog` (a decoder with a full queue
   retired), and `decodeErrors`. `getVideoPresentationStats()`:
   `decodedOutputs`, `textureCommits`, `supersededFrames`, `rejectedFrames`,
   `overlayClears`, `commitGaps55`, `commitGaps105`. The render pilot's
   opt-in `videoWorkload` reports these over a fixed window (see
   `scripts/render-pilot/README.md`).

**Reading the ends together.** The three lines cover different stretches of
time (a minute on the host, ten seconds at the viewer) and are not aligned, so
compare rates over several lines, not single lines.

| Question | Read | Points to |
| --- | --- | --- |
| What is the video's own frame rate? | `page video:` `frames` per `mediaMs` | A rate above the display's refresh cannot all be shown; `presented` per `playMs` is what was. |
| Does the browser on the device drop frames? | `page video:` `dropped` | Decoding or compositing on the device, before anything is captured. |
| Does the gateway lose video before the network? | `viewer video:` `refused`, and `wire` below `queued` | The QUIC send side: a refused datagram, or one discarded while it waited. |
| Does the network lose it? | `datagrams` below `wire` over several reports; `lost`, `incomplete`, `beforeKeyframe` | Unreliable delivery. A lost delta holds the picture until the next keyframe, so one loss drops several frames. |
| Does it arrive unevenly? | `arrivalGaps55`, `arrivalGaps105`, `maxArrivalGapMs`; `late` | Jitter on the path or bursts at the sender. |
| Is the viewer's decoder slow? | `maxDecodeMs`, `backlog`, `decoded` below `submitted` | The viewer's machine. |
| Are decoded pictures not shown? | `superseded`, `committed` below `decoded`, the commit gaps with even arrival | Two pictures inside one refresh of the viewer's display, or a busy viewer page. |

The gateway reads its own counts when a report arrives, a moment after the
viewer wrote it, so `queued` and `wire` run a few datagrams ahead of
`datagrams` in every line; only a difference that keeps growing is a loss.
Where `gatewayMs` is well above `ms`, compare sums over several lines.
`lostPackets` counts every packet of the connection, tiles included. The
viewer's fields are the viewer's word: a modified viewer can send any numbers,
and they are logged as numbers and nothing else.

**Ways to end with no video frame, most likely first.** Ranked against a
session that sent tiles, logged no encoder failure and a few
`video hint probe delayed` warnings, with the compact engine re-attached shortly
before.

1. *The probe followed the wrong tab.* The engine's focus emulation makes every
   tab it attached report itself visible and focused. Chromium keeps one
   emulation flag per page, and any DevTools client that had set it clears it
   when it leaves, such as an engine connection that ends after its successor
   attached. A tab whose flag was cleared reports focus only when it really
   has it, and the tab in the window does not while the address bar or other
   browser UI has the keyboard. Before patch 0057 the probe then picked a
   background tab that reported focus, marked the hint ambiguous, saw that it
   was not the active tab, reconnected, picked the background tab again, and
   so on at every poll: no hint was ever published, and every cycle connected
   to and probed every tab. Reproduced locally (below). Now the visible active
   tab is followed with or without focus and the scan stops at it; input
   injection still requires focus.
2. *The hint named the wrong frame size.* The host starts each session at the
   size of its arguments (1280×720) and learned another only from a viewer
   resolution request in that session, and only as requested, not as applied.
   The worker uses a hint only for frames of the size it names and refused
   every other one silently. A session with a 1920×1080 display and no request,
   or a request the display could not apply, never encoded. Now the commands
   name the size of the worker's last grid. Tested, not reproduced: no local
   GPU worker. On hardware without the fix this shows as `size=` refusals.
3. *A busy page lost its region.* A main thread busy for longer than both
   probe attempts (about 900 ms) withdraws the hint; the backoff and reconnect
   make a gap of about two seconds, longer than the 1200 ms the GPU tail
   allows, and the region needs two fresh hints and an acknowledgement before
   the encoder starts again, with a new keyframe. Reproduced locally (below).
   `BPANE_CDP_HINT_HOLD_MS` (browser, default `0`) repeats the active tab's
   last video hint for that long after its last answer instead; off by
   default because a region can move while the page cannot answer.
4. *Every poll scanned every tab.* While the followed tab reported no focus,
   each poll connected to and probed every tab, one 450 ms deadline each,
   before publishing. With many tabs and busy ones that delays each hint past
   the GPU tail's freshness. Now the active tab is never rescanned for focus.
5. *The video is not in the main document.* The probe reads
   `document.querySelectorAll('video')` of the top document; a player inside a
   cross-origin iframe or a closed shadow root is not seen (`noVideo`). Not
   changed; see the design notes below.
6. *Scrolling.* With `BPANE_CDP_PAUSE_VIDEOS_ON_SCROLL=true` (the bundle's
   value) a scroll pauses page videos and withdraws the region for 900 ms; by
   design.
7. *The encoder failed* (`encoderFailures`, the failure line) or *no packet
   with the region was acknowledged* (`used` without `authorized`). Neither
   matches the session above.

`BPANE_CDP_MIN_VIDEO_WIDTH`, `_HEIGHT` and `_AREA_RATIO` apply to the CPU tile
loop only; in GPU mode the probe's 140×100 CSS pixels and the 64×64 command
floor decide. `BPANE_VIDEO_CLICK_ARM_MS` in `runtime/host-runtime.env` changes
nothing: no component of this bundle acts on it.

**Local evidence (synthetic, Docker on a developer laptop, CPU mode).** No
V3D, worker or hardware encoder exists there, so these runs exercise the probe
and the CPU video path, not the GPU tail; frame rates are those of libx264 at
the capture rate and say nothing about a Pi. Pages: a generated 1280×720 test
video at 960×540, busy and static tabs, the compact engine attached.

| Run | Image | Result |
| --- | --- | --- |
| Video tab in front, second CDP client attached and left, address bar focused | before 0057 | 540 selections of a background tab and 535 switches in 20 s; viewer video stopped 5 s in (157 frames in 22 s) |
| Same | with 0057 | 5 selections, all of the active tab; viewer 1376 frames in 26 s; probe line `rescans=7 probed=7 staleGaps=0 maxGapMs=313` |
| Video tab with 700 ms main-thread bursts | before 0057 | 15 `video hint probe delayed` warnings in 30 s; viewer video continuous, longest gap between commits 34 ms |
| Video tab with 1200 ms bursts, one minute | with 0057 | `retries=17 failures=17 rescans=18 staleGaps=17 maxGapMs=2007`; 25 overlay clears, 2143 frames in 66 s |
| Same, `BPANE_CDP_HINT_HOLD_MS=1500` | with 0057 | `failures=22 held=22 rescans=1 staleGaps=21 maxGapMs=1279`; 3 overlay clears, 3814 frames in 66 s |
| Canvas-stream video (the pilot's fixture) | with 0057 and 0058 | region found; 687 frames in 14 s; drops `beforeKeyframe=1`, nothing else |
| Canvas-stream video at 30 frames a second, a real headless viewer (`scripts/check-video-report.ts`), one minute | with 0059 and 0060 | `page video:` 1797 frames in 59.9 s of media time, none dropped, all presented; first `viewer video:` `ms=10002 queued=756 wire=756 datagrams=756 refused=0`, no drop of any reason, `submitted=533 decoded=533 committed=526` in 10 s; without the setting neither line |

**Hardware measurement plan.** On the Pi, with the paired images rebuilt from
this source:

1. Set `BPANE_VIDEO_STATS=1` in `.env` and recreate the browser and display
   services; keep every other setting as it was. Keep `BPANE_CDP_HINT_HOLD_MS`
   at `0` for the first run.
2. Reproduce the failing case: the compact engine attached, the usual tabs,
   one video playing in the front tab for at least three minutes; then once
   more after clicking the address bar.
3. Read, per minute: `video hint probe:` (`video` against `polls`,
   `failures`, `staleGaps`, `probed` per `rescans`), `GPU video hints:`
   (`sent` against `ticks`, the largest other reason, `sizeFrom=worker` and
   `size`), `GPU video gate:` (`used` and the largest refusal, `authorized`),
   and at the end `GPU video independent:` and `GPU tail stopped:`
   (`videoFrames`). For the page and the viewer, `page video:` and
   `viewer video:` in the browser service's log; nothing has to be read in the
   viewer's own browser.
4. Where frames are lost is the first stage whose count falls: frames the page
   presented, published video hints, commands sent, captures used, frames
   encoded, datagrams queued, written and received, chunks decoded, texture
   commits.
5. If `failures` and `staleGaps` are frequent, repeat with
   `BPANE_CDP_HINT_HOLD_MS=1500` and compare `held`, `stale` and the encoded
   frames.

**Design-level gains, not built.** Ordered by expected effect; none verified.

- Probe off the page's main thread: video element state from the browser's
  media events and box model through CDP would survive a busy page without a
  hold. Large effect on busy pages; medium risk (another protocol surface).
- Probe every frame: auto-attaching to out-of-process iframes would find
  embedded players (cause 5). Medium effect for embedded video; high effort.
- Encoder cadence: the video thread encodes on its own 33 ms clock while
  paced present delivers frames at the producer's rate; aligning it to damage
  of the region would avoid encoding a frame twice or skipping one. Unknown
  effect; needs hardware.
- `BPANE_GPU_VIDEO_TILE_SPACING_MS=150` against an acknowledgement window:
  authorization waits for the acknowledgement of the packet that carries the
  region, so a region change can wait one tile spacing plus a round trip.
  Small effect.
- Full-screen video, audio/video synchronization and a viewer that reports
  whether its decoder is hardware-backed are untouched.

A first run of the pilot's video workload on one Raspberry Pi 4, in CPU mode
(the pilot has no hardware encoder device), found the region: the minute's
line was `video hint probe: polls=607 video=175 other=432 retries=0
failures=0 … switches=1 staleGaps=0`, and in the 30 s window the viewer
dropped nothing (`droppedFrames`, every drop reason and incomplete NAL units
all 0). The page painted 33.5 frames a second and its video element presented
24.2, while the viewer was sent and decoded 61.6 frames a second and committed
56.4: in CPU mode the encoder ran at about twice the rate of the video it
carried. The GPU hint path, the worker's gate line and the hardware
encoder were not part of that run.

The cause is the software encoder's clock, not the video. FFmpeg grabs the
region `BPANE_FPS` times a second and encodes every grab, new picture or not,
and the bundle's value was upstream's 60. The bundle now sets 30
([video mode](CONFIGURATION.md#video-mode)). Local synthetic runs only (one
laptop, arm64 Docker, CPU mode, the canvas-stream video of
`scripts/check-video-report.ts` at three frame rates in a 1152×402 region, a
headless viewer, 30 s of `viewer video:` reports each):

| Video | Grabs a second | Decoded by the viewer, a second | Datagrams a second | kbit/s |
| --- | --- | --- | --- | --- |
| 24 frames a second | 60 | 60.0 | 79 | 355 |
| 24 frames a second | 30 | 30.0 | 47 | 320 |
| 30 frames a second | 60 | 60.0 | 84 | 433–438 |
| 30 frames a second | 30 | 30.0 | 51–52 | 371–384 |
| 60 frames a second | 60 | 60.0 | 109 | 795 |
| 60 frames a second | 30 | 30.0 | 53 | 408–409 |

No run dropped a unit for any reason. FFmpeg's own processor time was 25 to
53 % of one core at 60 grabs (seven runs, median 41 %) and 20 to 32 % at 30
(eight runs, median 28 %). Runs of one setting differ by as much as the two
settings do, so this says which way the cost moves and not by how much;
nothing here was measured on a Raspberry Pi.

What 30 gives up: a video of 50 or 60 frames a second is shown at 30, and
the grab does not follow the video's own clock. With grabs that repeat the
previous one removed before the encoder (FFmpeg's `mpdecimate` with exact
matching, a lab shim around the image's FFmpeg), 30 grabs of the 30
frames-a-second video held 29.2 different pictures a second: about one in
forty was grabbed twice and its neighbour missed.

The same shim at 60 grabs is the nearest thing to an encoder that follows
the video, and it was no gain: 32.7 pictures a second reached the viewer for
the 30 frames-a-second video, FFmpeg took 49 % of a core beside 44 % in the
neighbouring run without it, and the pictures came unevenly (11 gaps over
55 ms between drawn pictures in 30 s, against none). Encoding a repeated
grab costs less than detecting it. Not built.

The GPU path was then read from one user's session on that device, in GPU mode
with the hardware encoder, a 1280×800 frame at 30 Hz and a video in an
ordinary embedded player (an 828×642 region), with the MCP engine attached.
Before patch 0057 the same kind of session had ended with `videoFrames=0`.
In the steady minutes: `video hint probe: polls=520 video=520 … failures=0
staleGaps=0`; `GPU video hints: ticks=601 sent=601 hidden=0 noVideo=0 …
sizeFrom=worker accessUnits=1790 bytes=17473111`, that is 29.8 encoded
pictures a second at about 2.3 Mbit/s; and `GPU video gate: hints=600
cleared=0 used=396 disabled=0 failed=0 stale=0 size=0 bounds=0`, with the tile
path beside the region at 6.6 captures a second. The first minute of the page
had six failed probes and two stale gaps, the longest 4.1 s. About 30 % of the
four cores were idle and no thread was at a full core. The user still saw a
few lost frames; with every refresh of the 30 Hz display encoded and nothing
refused on the device, what is left is the video's own rate against that
refresh, Chromium's software decoding, and the unreliable delivery to the
viewer, none of which these lines count.

A later session of the same kind on that device (GPU mode, hardware encoder,
1280×800 at 30 Hz, an 842×508 region, wired network, a viewer 4 to 7 ms
away) was read with the `page video:` and `viewer video:` lines, so that
every stage has a count. In its steady stretches:

| Stage | Video of 30 frames a second, 140 s | Video of 25 frames a second, 100 s |
| --- | --- | --- |
| Page (`page video:`, per minute) | 1796 to 1802 frames, 56 to 84 dropped (3 to 5 %), media time level with the clock | 1232 to 1504 frames, 14 to 19 dropped (about 1 %), media time level with the clock |
| Probe and hints | a region in every poll and on every tick, no failure, no stale gap | the same |
| Worker gate | `cleared=0 stale=0 size=0 bounds=0 failed=0` | the same |
| Encoder (`accessUnits`) | 29.8 a second, about 2.1 Mbit/s | 29.8 a second, about 2.3 Mbit/s |
| Gateway | 35001 datagrams queued, 35001 written, none refused | 27604 queued, 27604 written, none refused |
| Network | none lost, incomplete, late or before a keyframe; no lost packet | the same |
| Viewer decoder | 4172 submitted, 4172 decoded, slowest 9 ms | 2977 submitted, 2977 decoded, slowest 8 ms |
| Viewer drawing | 4143 committed (99.3 %), 29 superseded; 56 gaps over 55 ms between commits, none over 105 ms | 2959 committed (99.4 %), 18 superseded; 41 gaps over 55 ms, none over 105 ms |

The frames are lost in the first row: Chromium on the device drops them
before anything is captured, about one a second for a video at the display's
own rate and far fewer for a slower one. One 17 s stretch of a video at 50
frames a second presented 27.8 a second, as a 30 Hz display must. Behind the
page nothing was lost in these stretches. What the viewer adds is uneven
timing: about once in two to three seconds a picture arrived a refresh late
(35 and 24 arrival gaps over 55 ms) and the next one replaced it.

The device's link was not the limit in that session: the media time kept up
with the clock in every steady minute, which a starved download does not
allow, the wired interface counted no error, and test downloads from the
device ran at well over 100 Mbit/s. While the video played, one renderer
process used about 1.2 cores (Chromium decodes in software in this image),
its main thread about 80 % of one, with about a third of the four cores
idle; the display's pacing took and delivered 30 pictures a second. So the open stage is Chromium's own decoding
and compositing of the video against a 30 Hz display. Not tried on hardware:
a lower video resolution in the player, which would separate decoding load
from frame timing, a 60 Hz display for video, and the experimental decoder
image ([GPU video decode](GPU_VIDEO_DECODE.md)).

## Security and validation

The new `/tmp/.X11-unix/bpane-gpu-tail.sock` is private to the existing X11 volume.
It is mode 0600, and both ends require peer UID 10000. No new network listener,
CDP exposure, privileged container or Docker-socket mount is needed. The shared
X11 volume remains a trusted browser/display boundary. The worker validates
versioned commands, caps output and geometry, and terminates on malformed input.
Chromium's existing sandbox and V3D runtime checks remain enabled.

Patches `0027` and `0028` must travel with `native/vulkan-lease/`, the GPU-dummy lease driver,
the display entrypoint and both runtime wrappers. Unit/protocol tests and shader
validation are not substitutes for real viewer pixel comparisons on a Pi.
The finite `scripts/render-pilot/` harness accepts `mode: "gpu-tail"`, with a
768 MiB display limit and disposable browser profile. Keep real input latency,
whole-surface pixel correctness, resource use and component timings separate.
