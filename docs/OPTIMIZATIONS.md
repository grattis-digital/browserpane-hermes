# Rendering optimizations and evidence

This bundle preserves BrowserPane's remote browser pipeline while reducing its
administration layer. It does not replace the transport with screenshots or VNC.
The changes are recorded as ordered patches; [BACKPORTING.md](BACKPORTING.md)
maps them to upstream files and recovery contracts.

The current [whole-pipeline optimization plan](RENDER_PIPELINE_PLAN.md) prioritizes
sharp low-latency updates, damage/cache/scroll reuse, minimal wire bytes and Pi
resource use. Its real-viewer counter instrumentation separates cold/warm/recovery
work; the experimental GPU driver's full-frame probe is not the application baseline.
[BROWSER_TUNING.md](BROWSER_TUNING.md) covers the browser itself: every Chromium
flag and container setting examined for start-up, page loading and video, with
local evidence and the comparisons that need a Raspberry Pi.

## What changed

| Area | Implementation | Purpose |
| --- | --- | --- |
| Capture scheduling | Damage acknowledged before capture, damage retained during processing, reusable X11/SHM buffers, bounded idle polling | Avoid missing small final updates and unnecessary allocation/work |
| Scroll detection | Gather the existing sampled columns contiguously before the exact search | Improve memory locality without approximating scores, thresholds or tie order |
| Host caches and encoding | Bounded O(1) sent-hash LRU, dimension-aware hashes, reused level-1 Zstd context and output scratch | Reduce bookkeeping/allocation while retaining independently decodable tiles |
| Client rendering | CPU accounting, bounded WebGL texture reuse, reduced redundant decode/upload | Reuse valid tiles without retaining mutable video/canvas sources |
| Client decode and upload | Word-at-a-time QOI, decoding while a batch arrives, one WebGL tile atlas with instanced draws (0042–0044) | Shorten the time from a batch's last byte to its acknowledgement and the GPU work behind it |
| Scroll integrity | Exact regional residual repair; invalidate position hashes that no longer describe copied pixels; preserve content-addressed L2 reuse | Prevent persistent holes and stale fixed/footer tiles, including partial rows and direction reversals |
| Half-tile scrolling | Verified 32-pixel copies with exact residuals and both position maps invalidated for fractional-row moves | Reuse copied pixels without incorrectly shifting 64-pixel tile hashes |
| Recovery | Fail closed on missing stateful commands; coalesced fresh snapshots; failed client batch blocks dependent deltas until recovery completes | Make loss/reconnect/cache eviction recoverable, including idle pages |
| Video transitions | Reliable region ownership, fresh lossless exit repair, bounded decoder/bootstrap backlog | Stop stale video covering the newly lossless page |
| Geometry | Optional 8×2 capture alignment and validated exact virtual-display modes | Keep the actual X11 dimensions and displayed bitmap consistent |
| Resize error cleanup | Restore the saved Chrome window state after a failed intermediate CDP bounds request | Avoid leaving a temporarily normalized window in normal state after failure |
| Window-control ownership | Resolve a visible page's window, then resize/restore it over the browser-level CDP connection | Keep closing that page from interrupting top-level window restoration |
| Drawable fallback | Replace a rejected WebGL canvas before mounting the Canvas2D renderer; fail when neither renderer can draw | Avoid receiving tiles into a context-less, permanently blank surface |

The browser remains at device scale 1 by default. Viewer density controls change
local display/capture sizing, not Chromium's page/device scale. Auto uses a
readability-first 1× policy and a 1280×720 pixel-area budget; this is a conservative
policy, not a dynamically measured optimum. Larger presets through 1920×1080
are opt-in. A historical 4K snapshot sometimes exceeded the stateful broadcast
queue, so 2560/3840-wide presets are not exposed as qualified options.

Patch 0016 has six native regression tests using the actual resize function and
a private scripted CDP WebSocket peer. Before the fix, three regressions failed;
afterward all six passed. They cover successful and rejected bounds requests,
later resizes, prior normal/minimized/maximized/fullscreen states, and restoration
failure. A failed operation still reports failure; there is no forced-maximize
or global retry policy. This proves the cleanup defect, not that it triggered
every observed geometry failure or an unrelated initial-viewer timeout. A peer
that rejects restoration can still leave the window in normal state.

Patch 0017 addresses a separately reproduced lifetime failure: closing the page
while a resize had temporarily normalized its surviving browser window also
closed the page-scoped control socket. A local Chromium 152 trace recorded tab
destruction 84 ms after normalization, inside the host's 120 ms interval. A
controlled real-browser check confirmed that restoration then failed over the
closed page socket, but succeeded for the same window over a browser-level
connection. Four additional native mock-CDP tests cover this closure, a vanished
pinned window, and missing/rejected browser connections; the six earlier state
regressions remain. This does not establish the cause of unrelated initial-viewer
timeouts or make native window-manager transitions synchronous.

Patch 0018 corrects a different fallback defect: after WebGL had claimed a
canvas, rejecting that renderer and asking the same canvas for Canvas2D yielded
no drawable context. Four unit regressions fail on the old path and pass with
the replacement-canvas path; the full client suite passes 775 tests. Actual
Chromium 146 tests injected software-renderer rejection, metadata-query failure
and shader failure and compared exact Fill/QOI/Zstd/cache/scroll pixels with
zero differing channels. Complete Canvas2D failure is explicit before mounting.
Hosted diagnostics showed a ready transport receiving 595,258 bytes in 1,700
frames while drawing counters stayed zero, but did not identify that runner's
renderer hardware. The controlled checks prove the fallback defect without
claiming every initial-viewer timeout has the same cause.

## Protocol hardening (patches 0033–0038)

A review of the wire path against established remote-display practice (RDP
graphics pipeline, RFB, SPICE, WebRTC media) led to the changes below. None
changes a wire format, adds a listener or needs a paired upgrade order beyond
the existing host/gateway pairing. All evidence is local and synthetic: unit
tests that fail on the previous code, the Linux host/gateway suites, and the
local viewer oracle. Nothing here was measured on a lossy network or on
Raspberry Pi hardware, and no latency, bandwidth or frame-rate figure is claimed.

| Area | Change | Standard practice it follows |
| --- | --- | --- |
| Held input | Viewer releases its keys on focus loss, page hide and teardown; the gateway releases a vanished viewer's keys and buttons | Release-all on focus loss and on client disconnect |
| Pointer | Latest pointer position is retained under send backpressure and flushed before other input; the local pointer is authoritative over late host echoes | Client-side cursor; latest-wins motion |
| Uploads | Chunks wait for the stream to drain instead of queueing a whole file ahead of input | Flow control on shared reliable streams |
| Video loss | Viewer decodes strictly in NAL-id order, tolerates a short reordering and holds the last good picture after a loss; host backpressure withholds until a complete keyframe group | Never decode across a broken reference chain |
| Snapshot storms | Wire-requested full snapshots are admitted at most every 500 ms and coalesced; reconnects back off with jitter | Rate-limited refresh, bounded reconnect |
| Fan-out | Gateway shares large payload buffers between viewers and classifies bulk frames without decoding them | Zero-copy broadcast |
| Connection admission | Incoming handshakes and refusals run concurrently, at most 64 at once and each under a 10 s deadline, instead of one at a time | No head-of-line blocking in an accept path; bounded handshake time |
| Idle cost | Unused XDamage queue released, ScrollStats telemetry sent on change, disconnected viewers' egress freed at once | No work without an observer |

The connection-admission change (0038) has separate evidence. Locally, a
synthetic client that completed QUIC and then stayed silent for 25 seconds kept
a fresh viewer at "Opening handshake failed" for those 25 seconds on the
previous gateway; with the patch the viewer connected in the same time as
without the silent client. On one Raspberry Pi deployment the previous gateway
refused reconnects for about a minute after a viewer disconnected, logging
batches of handshake timeouts 30 seconds apart; what stalled the first handshake
there was not identified, so this is consistent with the defect, not proof of
one cause.

Deliberately not done, because they need measurement on the target or a wire
change that could not be qualified here:

- **Keyframe on demand.** The encoder is a child process without a control
  channel, so recovery after video loss waits for its keyframe interval.
- **Congestion-driven bitrate.** The gateway's estimate never reaches the
  host; routing it today would override the configured encoder rate. It needs
  host-side scaling relative to the configured rate. (This list said the
  transport dependency did not expose QUIC path statistics; its `quinn`
  feature does, and the link benchmark of patch `0045` reads round trip,
  congestion window and losses from it.)
- **Frame acknowledgement and queue-depth pacing**, a pointer-shape cache and
  mandatory capability negotiation from the web client. The gateway already
  implements negotiation; enabling it adds a per-frame check for every viewer
  whose cost on the Pi is unmeasured.
- **Input ahead of browser polling in the host.** Serving wheel input during a
  CDP probe and coalescing resizes change ordering guarantees that need a real
  browser session to qualify.

## Viewer tile decode and upload (patches 0042–0044)

In GPU mode the Vulkan worker waits for the viewer's acknowledgement before
it reuses a lease, and on heavy pages the recorded worker spans spent about
as long waiting for it as encoding (`docs/BPH_00009_GPU_LAB_PLAN.md`). Part of
that wait is the viewer: it decoded every tile only after `BatchEnd`, on the
main thread, before it drew the batch and acknowledged it. In CPU mode no
acknowledgement gates the host, but the same work delays the picture and
input handling. These patches change no wire byte and no decoded pixel.

- **0042** decodes QOI a 32-bit word per pixel. A differential test compares
  it with the byte decoder on encoded images, truncated and corrupted
  streams and arbitrary chunk sequences.
- **0043** decodes QOI and Zstd payloads while the rest of the batch arrives,
  in posted tasks of at most 4 ms. Cache, miss, epoch and draw decisions stay
  at apply time, in order; an undecoded payload is decoded there as before.
  A batch is applied and acknowledged before any tile of a later batch is
  decoded; a unit test fails if the work moves into a microtask.
- **0044** uploads WebGL tiles of up to 64×64 pixels into one atlas texture
  and draws them with one instanced draw, instead of creating a texture and
  issuing a draw per tile. Queued draws are issued before every other
  renderer operation and before a slot they sample is reused; the real-Chrome
  pixel check reuses slots within one task and fails without those flushes.

How it was measured: a local harness bundles the real client modules
(`SessionStreamReaderRuntime`, `TileCompositor`, `WebGLTileRenderer`) into a
page in headless Chrome 158 on an Apple M4 Pro laptop (ANGLE on Metal). It
feeds synthetic 1920×1080 frames of 510 tiles of 64×64 pixels: text-like
tiles, noisy photo-like tiles and a mix with one third photo-like, each frame
new so that no tile is a cache hit. QOI is encoded in the harness, Zstd at
level 1. Streams are cut into 16 KiB chunks and delivered at a fixed link
rate; times run from the batch's last byte to its acknowledgement. Every
variant drew the same canvas pixels. Figures are medians of 20 to 30
batches on a machine shared with other work, so differences under about
10 % are noise.

| Batch, link rate | Before | 0042 | 0042 + 0043 |
| --- | --- | --- | --- |
| Mixed QOI, 900 Mbit/s | 10.3 ms | 7.7 ms | 2.4 ms |
| Text QOI, 900 Mbit/s | 9.2 ms | 6.2 ms | 2.7 ms |
| Photo QOI, 900 Mbit/s | 13.4 ms | 12.4 ms | 3.1 ms |
| Mixed Zstd, 900 Mbit/s | 33.1 ms | 32.6 ms | 14.2 ms |
| Mixed QOI, 300 Mbit/s | 10.6 ms | 8.1 ms | 2.3 ms |
| Mixed Zstd, 300 Mbit/s | 32.3 ms | 31.4 ms | 2.9 ms |

With the page throttled four times by Chrome's CPU emulation (a stand-in for
a slow viewer, not a model of one), applying a mixed QOI batch delivered at
once took 32 ms instead of 43 ms (0042), and a batch streamed at 900 Mbit/s
was acknowledged 25 ms after its last byte instead of 47 ms. A mixed Zstd
batch still took about 130 ms either way: four times slower, its decode no
longer fits into the 19 ms the batch takes to arrive. The pure-JavaScript
Zstd decoder costs about three times QOI's time for the same tiles at full
speed too. CPU mode sends Zstd tiles by default (`BPANE_TILE_CODEC=zstd`),
so that cost reaches every CPU-mode viewer; the codec choice belongs to the
encoder, and the wire format is unchanged here.

A sender that keeps one batch in flight and is ready again when it sees the
acknowledgement received 43.6 instead of 34.4 mixed QOI batches per second
with 0042 and 0043. With two in flight and no encode time, the viewer was
saturated at about 45 to 52 batches per second with or without them, because
the GPU process creating one texture per tile fell behind and the main thread
waited for it. Patch 0044 addresses that; same harness, same session, 20
batches each:

| Measure | 0042 + 0043 | + 0044 |
| --- | --- | --- |
| GPU work left after acknowledging a mixed QOI batch | 22.1 ms | 6.2 ms |
| … a text-like batch | 21.8 ms | 7.2 ms |
| … a photo-like batch | 13.2 ms | 6.3 ms |
| … 510 cache hits | 2.0–2.3 ms | 0.8–1.0 ms |
| Text batches per second, two in flight, 900 Mbit/s | 52 | 150 |
| Acknowledgement after last byte, same run | 32 ms | 3.5 ms |
| Mixed batches per second, two in flight (link-bound near 57) | 53 | 57 |

"GPU work left" is the time a one-pixel `readPixels` waited right after the
acknowledgement. The atlas allocates 32 MiB of GPU memory at the first tile,
the bound the per-tile textures could grow to before.

What only the target can show: the worker's acknowledgement-wait span and the
delivered batches per second in the render pilot's heavy workloads, with the
viewer built from the patch set before and after, at window one and two, on
the viewer devices actually used. The reductions above depend on the viewer
device's CPU and GPU and on the link's arrival time, not on the Pi; an
integrated mobile GPU may gain more or less from the atlas than this laptop.

A first comparison on one Raspberry Pi 4 over a wired LAN, with a fast laptop
as the viewer, used the images built before and after patches 0042–0048 with
identical settings (the newer build also carries the gateway patches, all
off). In GPU mode at 1920×1080 (two pairs) and 1280×720 (one pair) the
delivered batches per second stayed within the run-to-run spread
(1920×1080: layers 15.8, 16.0 against 16.1, 15.9; scroll 12.9, 15.4 against
15.2, 16.2). The median time from a key press to its readable viewer pixel
was lower with the newer build in all twelve phase pairs, by 1.6–6.4 ms
(for example 63.1 and 57.0 ms against 58.3 and 53.7 ms for a small change at
1920×1080). One CPU-mode pair showed no difference. On this viewer the
acknowledgement was therefore not what limited the Pi's update rate; a slow
viewer device was not measured.

## Viewer link under delay and loss (patches 0045, 0046, 0052)

The real complaint is a remote viewer: tens of milliseconds of delay, limited
bandwidth, some loss. Nothing had measured that. `scripts/link-bench.sh` (see
[CONTRIBUTING.md](../CONTRIBUTING.md)) sends pages of three GPU tile batches of
510 tiles and about 850 kB each, 2.6 MB a page (the top of the recorded 1.2 to
2.6 MB), from a synthetic host socket through the real gateway path to a
scripted WebTransport viewer, 12 pages per run with an acknowledgement window
of two. The viewer acknowledges a batch as soon as its end arrives; it decodes
and draws nothing, so these are transport times only. A 7-byte cursor frame is
sent halfway through the first batch of every page ("busy") and again 400 ms
after the page ("idle"). Profiles are `tc netem` on the container's loopback,
in both directions: `wan30` is 15 ms each way (30 ms round trip) and 50 Mbit/s,
`wan30-loss` adds 0.5 % random loss, `wan80-loss` is 40 ms each way, 20 Mbit/s
and 1 % loss. One run per cell on a Linux arm64 container of a laptop VM,
with other containers active; p50 over 12 pages with the maximum in brackets.

**Congestion controller (0045).** Page time, without the urgent stream:

| Profile | `cubic` (default) | `bbr` |
| --- | --- | --- |
| loopback, no netem | 6.9 ms (11.2) | 7.8 ms (68.7) |
| `wan30` | 486 ms (587) | 485 ms (498) |
| `wan30-loss` | 3,475 ms (4,521) | 535 ms (556) |
| `wan80-loss` | 13,136 ms (16,278) | 1,360 ms (1,413) |

Without loss both controllers fill the emulated link. With 0.5 to 1 % random
loss CUBIC cuts its window at each loss and spends most of a page below the
link rate, as its loss-based design implies; BBR does not treat random loss as
congestion. A later run of the lossy cells from the patched gateway, urgent
stream off, gave 3,731 and 13,023 ms for CUBIC and 539 and 1,360 ms for BBR.
On plain loopback BBR's tail was worse in this run. The library marks its BBR
experimental, so it stays opt-in.

On `wan30` with CUBIC the slowest page, presumably the first after the
connection, took 580 ms with the default 12 kB initial window and 509 and
503 ms with
`BPANE_GATEWAY_QUIC_INITIAL_WINDOW` at 256 KiB and 1 MiB; the median page was
487 ms in all three. One run each: a hint for the first page after a connect
or reconnect, not a result. A large initial window sends a burst into an
unknown path, so it also stays opt-in.

**Urgent stream (0046).** Cursor frame latency while a page is in flight, with
the stream off and on, from the patched gateway:

| Profile | Controller | Idle | Busy, off | Busy, on |
| --- | --- | --- | --- | --- |
| `wan30` | `cubic` | 18 ms | 88 ms (204) | 36 ms (50) |
| `wan30` | `bbr` | 18–19 ms | 89 ms (253) | 71 ms (91) |
| `wan30-loss` | `cubic` | 17–18 ms | 457 ms (787) | 46 ms (62) |
| `wan30-loss` | `bbr` | 18–19 ms | 313 ms (328) | 60 ms (84) |
| `wan80-loss` | `cubic` | 42–44 ms | 1,862 ms (2,571) | 133 ms (145) |
| `wan80-loss` | `bbr` | 43 ms | 805 ms (885) | 160 ms (205) |

An earlier build that differed only by the batched writes described below gave
the same picture (for example 479 to 20 ms for `wan30-loss` with `cubic`, and
1,859 to 126 ms for `wan80-loss`). On plain loopback both were about 1 to 2 ms;
those runs were disturbed by other work on the machine and are not tabulated.

Off, the cursor frame waits behind the rest of the page's queued tile bytes
and behind every lost tile packet ahead of it on the one reliable stream. On,
QUIC sends it first and a tile loss no longer holds it. What remains above the
idle time is the emulated link's own queue, which the controller fills; page
times were unchanged within run-to-run variation. Audio frames take the same
path but were not measured separately.

**Acknowledgement window (not changed here).** With small updates the round
trip, not the bandwidth, limits the GPU path. Pages of ten batches of 40 tiles
and 60 kB on `wan30` took 551 ms with one unacknowledged batch allowed, 219 ms
with two and 166 ms with four: about 18, 46 and 60 batches a second. The
capture worker's `BPANE_GPU_ACK_WINDOW` then accepted at most two; on a remote
link that bounds the update rate before bandwidth does. This benchmark
acknowledges on arrival, without the viewer's drawing time, so the real bound
is lower.

**Windows of three and four (worker, later).** The worker now accepts `3` and
`4` (see [windows of three and four](GPU_LIVE_TEST.md#windows-of-three-and-four)).
The same harness measured windows 1 to 4 with `BPANE_LINK_BENCH_WINDOW`, on
`wan30`, `wan30-loss`, `wan80-loss` and `wan80`, which is `wan80-loss`
without loss. One run per cell on the same kind of laptop VM; p50 page time
in milliseconds, maximum in brackets. Small updates, ten batches of 40 tiles
and 60 kB, 12 pages:

| Profile | Controller | 1 | 2 | 3 | 4 |
| --- | --- | --- | --- | --- | --- |
| `wan30` | `cubic` | 550 (658) | 219 (330) | 181 (269) | 163 (244) |
| `wan30` | `bbr` | 415 (421) | 219 (372) | 182 (224) | 163 (168) |
| `wan30-loss` | `cubic` | 751 (1,152) | 501 (1,446) | 416 (637) | 526 (1,000) |
| `wan30-loss` | `bbr` | 505 (562) | 273 (322) | 242 (262) | 182 (218) |
| `wan80` | `cubic` | 1,453 (1,675) | 562 (835) | 461 (682) | 416 (626) |
| `wan80` | `bbr` | 1,070 (1,073) | 563 (626) | 459 (468) | 416 (423) |
| `wan80-loss` | `cubic` | 2,824 (3,757) | 2,713 (3,579) | 2,273 (3,384) | 2,866 (3,688) |
| `wan80-loss` | `bbr` | 1,437 (1,551) | 820 (897) | 576 (771) | 572 (650) |

Full-screen updates with `bbr`, three batches a page, 6 pages: 240 tiles and
1 MB a batch (a 1280×720 frame), and 510 tiles and 2 MB (1920×1080):

| Profile | Batch | 1 | 2 | 3 | 4 |
| --- | --- | --- | --- | --- | --- |
| `wan30` | 1 MB | 603 (648) | 559 (603) | 541 (576) | 542 (594) |
| `wan30-loss` | 1 MB | 667 (712) | 602 (607) | 587 (606) | 564 (768) |
| `wan80` | 1 MB | 1,516 (1,578) | 1,404 (1,500) | 1,367 (1,620) | 1,356 (1,426) |
| `wan80-loss` | 1 MB | 1,712 (1,765) | 1,529 (1,652) | 1,477 (1,501) | 1,462 (1,544) |
| `wan30` | 2 MB | 1,118 (1,141) | 1,118 (1,134) | 1,177 (1,223) | 1,175 (1,206) |
| `wan30-loss` | 2 MB | 1,175 (1,217) | 1,125 (1,175) | 1,115 (1,131) | 1,141 (1,255) |
| `wan80` | 2 MB | 2,809 (2,831) | 2,906 (3,032) | 2,884 (3,018) | 2,886 (3,126) |
| `wan80-loss` | 2 MB | 3,058 (3,109) | 2,838 (2,918) | 2,886 (2,947) | 2,904 (2,969) |

Small updates: each step from 1 to 4 shortened the page where the round trip
dominates. On `wan80` with `bbr` the rate went from about 9 to 18, 22 and 24
batches a second, and the page at four is within a round trip of what
20 Mbit/s allows (600 kB take 240 ms). Each batch waited longer for its
acknowledgement as more were queued (median 107 ms at one, 141 ms at four).
With `cubic` and 1 % loss on 80 ms, loss recovery dominated and no window
helped. Full-screen updates are limited by bandwidth: from one to four the
1 MB pages shortened by about a tenth and the 2 MB pages changed within run
variation, while the median time from a batch's start to its acknowledgement
grew 2.4- to 2.8-fold (`wan80`, 1 MB: 506 ms at one, 1,331 ms at four; 2 MB:
934 and 2,402 ms). Limits of this harness: with three batches a page, windows
three and four are the same for full-screen updates; and it does not apply the
worker's message budget, so its third 2 MB batch in flight at 1920×1080 is
one the worker would not send. A window that counts batches therefore suits
small updates on long round trips only; the design of an automatic window
that counts bytes instead is in
[windows of three and four](GPU_LIVE_TEST.md#windows-of-three-and-four).

**Batched writes: measured, not kept.** Handing a viewer's queued frames to
QUIC in one call, without a copy and with one lock and wake-up per batch
instead of per frame, changed nothing measurable: over 300 loopback pages the
gateway used 5.1 ms of CPU per page before and 5.2 ms after, with the same page
and probe times, and the netem profiles are bound by the emulated link. Most of
the gateway's CPU per page here is QUIC packet work, not the per-frame
hand-off. The same held on the host for GPU output (buffered reads from the
capture worker's socket, buffered writes to the gateway's, without the extra
forwarding task): a throwaway forwarding benchmark of 868 kB batches measured
0.60 ms of host CPU per batch before and 0.60 to 0.77 ms after, and 0.75 to
1.0 ms from the worker's write to the gateway-side decoder either way. Neither
change is in the patch series. Both might matter on the Pi's slower cores,
which was not measured.

Not measured here: a real remote network, a real browser (its receive windows
and acknowledgement timing are assumed), the Raspberry Pi's CPU, and decode
and draw time, which the 20–65 ms acknowledgement round trip measured on a
wired LAN includes. The transport-only acknowledgement in this benchmark took
1.5–2 ms on loopback, so on hardware most of that round trip is likely the
viewer and the device, not the link; that is an inference, not a measurement.
On hardware, compare the same page with each setting off and on, over the
remote path, and record the round trip, loss and bandwidth of that path.

**Hardware trial (0046 settings).** On one Raspberry Pi 4 in GPU mode, the
urgent stream, `bbr` and tile groups were switched on together for the user's
remote sessions. In a session that had started normally, with the viewer in
Chrome, the picture froze and input appeared to have no effect a few seconds
after the viewer joined. The connection stayed open; the viewer did not
reconnect until the container was restarted about 80 s later. The capture
worker had its first batches acknowledged within about 3 s, then no more, and
parked itself (`GPU tail: ACK timeout; parked until refresh`) 8.5 s after the
viewer joined. At `warn` the gateway logged only the per-connection notice that
the viewer uses the legacy protocol. Recreating the container to switch the
settings off also clears any stuck state, so recovery afterwards does not show
that the settings caused it.

**The urgent stream in a real browser.** Headless Chromium 146 (Playwright)
against the real gateway binary, built as of `0046` and with `0052`, with the
deployment's gateway arguments (`static_single`, `RUST_LOG=warn`) and a
synthetic host that sends a one-tile batch every 50 ms and a pointer move every
20 ms. A test page, not the bundled viewer, asked for the urgent stream, read
the main stream, sent a pointer move every 100 ms and, for 20 s per case:

| Urgent stream in the page | `0046` gateway | `0052` gateway |
| --- | --- | --- |
| Read (control) | Tiles and pointer throughout | The same |
| Reader cancelled at 3 s | Connection closed 13 ms later; `warn`: `browser read error: not connected` | Pointer frames move to the main stream, tiles continue; `warn`: `urgent stream given up … reason="a write failed"` |
| Taken, dropped, `gc()` every second | No effect in 20 s: Chromium neither read nor stopped it | The same |
| Taken, never read, 10-byte pointer moves | No effect in 20 s | The same |
| As above plus a 32 KiB pointer shape every 50 ms | At 13.8 s `bounded egress lane full; closing viewer…`, connection closed | At 13.9 s `urgent stream given up … fell a full queue behind`, then the main stream |
| Incoming streams never taken, bulky shapes | As the previous row | As the previous row |

In no case did tiles stop while the connection stayed open, and every case in
which the urgent stream ended a `0046` viewer's output also logged at `warn`
and closed the connection. With the deployment's log level the trial's log
rules these out; the urgent stream ending the viewer's output does not explain
it.

The bundled viewer library of each build, against the gateway of the same
build, through a UDP relay that added 15 or 40 ms each way and 0, 2 or 5 %
loss: the urgent stream reached the page 4 to 9 ms after the viewer counted
itself connected on loopback, 38 ms at 15 ms each way, 83 to 85 ms at 40 ms
each way and 216 ms in one of six runs with 5 % loss, and the viewer's first
read of it followed within 1 ms every time. The viewer marks itself connected
before it takes incoming streams, so a stream that arrives earlier waits in the
browser's queue and `isConnected()` is not false when it is read; a unit test
covers a stream that arrives before the connection is ready.

**A mechanism that matches.** The same viewer runs with a frame header that no
gateway sends (a length above the frame-size limit) spliced into the main
stream at 3 s, standing for any exception while handling a frame. With the
`0046` viewer the tile count stopped at 3 s and stayed there for the remaining
17 s, pointer frames kept arriving on the urgent stream, the host kept
receiving input, the connection stayed open and the gateway logged nothing; the
only trace was the console line `[bpane] stream read error: Error: frame
payload too large`. That viewer stopped reading its main stream after a read
error, a frame it could not parse or a frame handler that threw, without
cancelling the stream or reconnecting. In GPU mode it then also stops
acknowledging, so the worker parks five seconds later: a frozen picture, input
whose effect never shows, an open connection and a silent gateway, as in the
trial. This predates `0046` and does not depend on the three settings. What
threw in the trial is not known; the viewer's console holds that line. With
`0052` the viewer disconnected with `stream read failed` at once, and the
bundled app reconnects on any disconnect; if the cause recurs it reconnects
repeatedly rather than freezing. The same header in the urgent stream stopped
only the pointer with `0046`; with `0052` the viewer cancelled that stream, the
gateway logged `urgent stream given up` and the pointer continued on the main
stream.

Other failure handling fixed in `0052`: the urgent stream's writer no longer
ends the viewer's output when the stream fails, is stopped, reset, dropped or
left unread, or cannot be opened; it logs one warning with the reason, resets
the stream, and that viewer's cursor and audio frames take the main stream.

**BBR, from reading quinn-proto 0.11.15.** Its window never falls below four
packets, loss probes bypass the window and pacing, and its round-trip probing
always ends, so it does not stop sending for good. It can overshoot: start-up
growth has no effective limit (a comparison of a gain with a byte count is
always true), the bandwidth maximum never expires, and losses, persistent
congestion and ECN marks do not reduce the window. On a path with little
buffer that means losses and retransmission timeouts, so a slow picture, not
dead input. Acknowledgements are never held by the window; flow-control credit
for the viewer's input waits behind it only while data is queued, and input
frames are far below the 1.25 MB stream window, so it does not stop the
gateway reading input.

The netem benchmark after `0052`, urgent stream on, one run per cell, median
(p90). Pointer latency during a page: `wan30-loss` 20 ms (48) with `cubic` and
50 ms (65) with `bbr`, `wan80-loss` 124 ms (129) and 133 ms (197), in line with
the table above. Pages 5 s apart, six per cell: `wan30` 489 and 487 ms and
`wan30-loss` 2,320 and 535 ms for `cubic` and `bbr`: `bbr` as for pages back to
back and `cubic` no slower, so neither stalled after the idle gap. On loopback
12 and 22 ms, against 7 and 8 ms back to back, a small cost after idle, larger
for `bbr`. Small pages limited by the application (ten batches of 40 tiles and
60 kB, two unacknowledged, 3 s apart, eight per cell): `wan30` about 219 ms
with both, `wan30-loss` 346 ms (444) and 278 ms (324). No stall in any cell. The benchmark's viewer is a Rust client,
not a browser.

A first run with the `0052` build on that device, with a headless Chromium on
the LAN as the viewer, did not reproduce the freeze: the urgent stream, `bbr`
and tile groups together, and each alone, passed the render pilot in GPU mode
with update rates and key press to pixel times like the run without them
(`bbr` alone delivered 12.8 instead of 15.3 batches per second on the scroll
workload, one run). The viewer's console held only the lines of the pilot's
own disconnect. What made the trial's viewer stop reading is therefore still
unknown; the remote path and real pages are what that run did not have.

The trial was then repeated with the `0052` build for the same user, on the
same remote path, with Chrome: no freeze, no acknowledgement timeout and no
gateway warning with the three settings together, but the user judged the
session worse than before. The capture worker's per-minute figures agreed:
with the three settings the slowest acknowledgement of a busy minute was 0.9
to 1.1 s, where it had been 0.13 to 0.23 s without them, at an unchanged
mean. With `bbr` taken out and the urgent stream and tile groups left on, the
few busy minutes recorded afterwards were at 0.11 to 0.23 s again. That is
one path, a handful of minutes and no controlled comparison, so it names
`bbr` as the suspect and does not prove it; second-long pauses would fit a
controller that paces bursts of screen updates by a rate it estimated while
the stream was idle. Until a measurement on a real path shows otherwise,
`bbr` is not a setting to recommend for interactive use here.

A further hardware run should compare the settings one at a time on such a
path, in GPU mode with Chrome, keeping the viewer's console (`[bpane] stream read
error`, and disconnects with `stream read failed`), the gateway's warnings
(`urgent stream given up`, `bounded egress lane full`, `client lagged`) and the
capture worker's log (acknowledgement timeouts, parking). A reconnect where the
trial froze points to the viewer, and its console line names what threw. Then
compare each setting alone and all off, on the same remote path: whether input
reaches a page that echoes key and pointer events, and whether the picture
keeps updating.

## Idle browser rest (opt-in, no patch)

`BPANE_IDLE_SUSPEND_AFTER_S` freezes Chromium's process tree when no viewer is
connected and no MCP tool call has run for that many seconds. The next tool call
or viewer connection resumes it. Only the wrapper changes; no upstream code does.

In one local synthetic run, a busy page with no viewer used about 16–33 % of one
core. With the tree frozen, the container used about 0.5–2 %. A tool call
resumed it in a few milliseconds. The run used an Apple Silicon Mac, arm64
Docker and CPU rendering.

With an idle `about:blank` page, resting saves nothing: the controller's
presence polls cost slightly more than the idle browser does.

Freezing was chosen over stopping and restarting Chromium, which loses in-page
state and took about 2 s to the first answered call. It was also chosen over
Chromium's page-lifecycle freezing, which did not reduce CPU on the visible tab.

These figures are not Raspberry Pi or GPU-mode measurements. The design, the
guarded health and GPU watchers, the trade-offs and the Pi checklist are in
[IDLE_SUSPEND.md](IDLE_SUSPEND.md).

## Hidden viewers (patches 0053, 0054)

A viewer whose Chrome tab was hidden (another tab in front, the window
minimised, the screen locked) was reported on a Raspberry Pi in GPU mode with
acknowledgement timeouts of the capture worker and `heartbeat timeout,
deactivating session` from the gateway, followed by reconnects. A hidden
viewer should instead cost the Pi close to nothing and be current again soon
after it is shown.

**What a hidden tab does to the viewer.** Measured with a fresh headless
Chrome driven over raw CDP (Playwright emulates focus, which keeps its pages
visible) against a disposable CPU-mode container on a laptop. The viewer was
hidden by bringing a second tab of its window to the front; minimising the
window gave the same `hidden` state and the same timer behaviour. Chrome stops
`requestAnimationFrame` in a hidden page and runs its timers at most once a
second, and once a minute after five minutes hidden (intensive throttling;
the tests shorten that grace period with
`--enable-features=IntensiveWakeUpThrottling:grace_period_seconds/N`).
Network reads are not throttled, and the viewer reads its stream, decodes
tiles (in `MessageChannel` tasks), draws them, acknowledges GPU batches and
answers the gateway's pings from those reads; only its own five-second ping
runs on a timer, and only video display and recording use animation frames.
Accordingly, seven minutes hidden with a page that changed every second gave no heartbeat
timeout and no reconnect: the hidden viewer kept receiving and drawing about
one batch a second, so it cost the host and the gateway what a visible one
does.

The symptoms need a hidden page that stops or falls behind:

- **Frozen** (Chrome freezes some hidden tabs, for example with Energy Saver;
  here `Page.setWebLifecycleState`): Chrome closes the page's WebTransport
  session at once, the gateway logs `browser read error: not connected`, and
  the viewer reconnects when the page runs again. Chrome does not freeze a
  tab that plays sound.
- **Starved** (a page in the container redrawing the whole screen on every
  frame, and the hidden viewer's CPU slowed twentyfold through CDP, standing
  in for a background tab on a busy computer): the viewer cannot keep up, the
  gateway's queue for it fills (`bounded egress lane full; closing viewer for
  snapshot reconnect`), it reconnects, and that repeats: four reconnects in 90
  seconds hidden, and 3.1 s from showing the tab to its first batch.

In GPU mode the same stall has two further effects, read from the code and
not reproduced: the worker waits for each batch's acknowledgement, so a viewer
that falls behind makes it time out after 5 s, park and retry; and the
gateway's pings travel on the same stream behind the tile bytes the viewer has
not read, so no answer comes back, while after five minutes hidden the
viewer's own ping runs once a minute, and 15 seconds without any frame from
the viewer end its session. What makes a hidden viewer on the user's desktop
fall behind (lower priority of background tabs, a loaded or sleeping
computer, a locked screen) was not established. Throttled timers and stopped
animation frames do not by themselves stop the acknowledgements: the viewer
does not use them for that.

**Design.** A hidden viewer needs no picture but may need its sound, so it
stays connected and says that it is hidden (`ViewerVisibility`, control tag
`0x0D`, from patch `0053`), from the `visibilitychange` event, never from a
timer, and again when it is shown; it connects with `hidden=1` when it starts
hidden. A clean disconnect would have stopped its sound. With
`BPANE_GATEWAY_PAUSE_HIDDEN_VIEWERS=1` (see
[CONFIGURATION.md](CONFIGURATION.md#hidden-viewers); off by default) the
gateway drops tiles and video for a hidden viewer, so there is nothing for it
to fall behind on, and exempts it from its heartbeat, so neither its
throttled pings nor a page that stalls ends it; the QUIC connection still ends
a viewer that is gone. When no
viewer can see the picture it tells the host, which stops its tile capture
(CPU mode, patch `0054`) or forwards a picture command that makes the worker
return its leases and wait without timeouts or retries (GPU mode). A viewer
shown again gets a full refresh. The gateway counts connected and present
viewers for a [presence endpoint](CONFIGURATION.md#viewer-presence) whatever
the setting.

The setting stays off by default although the hidden viewer's reconnect loop
and the worker's timeouts are faults: with it on, a hidden viewer's picture
pauses and the host stops capturing when nobody looks, which is a behaviour
change for anything that relies on capture without a visible viewer, and in
GPU mode it needs a worker that knows the new command.

**Local evidence** (laptop, Docker, CPU mode, one run each, synthetic pages;
`scripts/check-hidden-viewer.ts` and scripts of the same kind):

| Case | Setting | Picture bytes while hidden | Reconnects while hidden | Heartbeat timeouts | Show to current picture |
| --- | --- | --- | --- | --- | --- |
| Counter changing 4×/s, 40 s hidden | unset | 212 kB (168 batches) | 0 | 0 | 518 ms |
| Counter changing 4×/s, 40 s hidden | on | 0 (442 bytes of other frames) | 0 | 0 | 96 ms |
| Full-screen redraw, viewer CPU ÷20, 90 s hidden | before `0053` | n/a | 4 | 0 | 3.1 s (first batch) |
| Full-screen redraw, viewer CPU ÷20, 90 s hidden | unset | n/a | 5 | 0 | 4.1 s (first batch) |
| Full-screen redraw, viewer CPU ÷20, 90 s hidden | on | 0 (918 bytes of other frames) | 0 | 0 | 108 ms (first batch) |
| Frozen for 45 s of 90 s hidden | on | 0 | 1 (Chrome closed it) | 0 | 111 ms (first batch) |

"Show to current picture" is the time from bringing the tab to the front until
a pixel of the viewer showed the colour the page had been given while hidden.
Hidden for 330 s with the setting on, timers throttled to once a minute after
10 s: no picture bytes (3.6 kB of other frames), no reconnect or timeout, and
the picture current 0.54 s after showing. That viewer still sent 198 frames
while hidden, its own pings and its answers to the gateway's, so its
heartbeat did not depend on the exemption there; the exemption is for a page
that stops answering. In the frozen case the viewer reconnected after the
freeze, still hidden and with `hidden=1`, and the host stayed paused until it
was shown. A hidden tab playing a tone kept receiving sound (281 kB in 30 s)
and no picture, stayed connected and counted as present. A click sent right
after showing reached the page in 0.1 to 0.5 s, which includes the check's
polling. The host logged
`no viewer can see the picture: tile capture paused` and `... resumed` at
`info` (the gateway's own lines are hidden by its fixed `warn` level). The
check (also run by `scripts/test-viewer.ts`, with the setting on) and the unit
tests (gateway egress over real QUIC, presence and pause, viewer messages,
worker model) are the regression tests. GPU mode was not run: the worker's
pause is covered by its unit tests and Docker build only. Nothing here was measured on a Raspberry Pi; see
[GPU_LIVE_TEST.md](GPU_LIVE_TEST.md#hidden-viewers) for what to measure there.

## Historical Raspberry Pi evidence

These are development measurements from the precursor implementation, not a
benchmark run of every new fork commit. They used a Raspberry Pi 4B with 8 GB,
ARM64, Chromium 152.0.7977.75, CPU/Xorg rendering, device scale 1 and a 1280×720
framebuffer. Other services were running. The keyboard harness measured from
Unix input submission until the matching marker-center pixel and BatchEnd were
received. It did **not** measure LAN delay, client presentation or perceived
end-to-end interaction latency.

Three matched runs of 60 physical keyboard samples per version, with phase
logging disabled, recorded:

| Metric | Before | After capture/cache/locality work |
| --- | ---: | ---: |
| Median marker latency | 127.0 ms | 22.3 ms |
| p95 marker latency | 214.0 ms | 39.0 ms |
| Timeouts | 0/180 | 0/180 |
| IPC bytes per input | 1239.6 | 1247.3 |

This is approximately 5.7× lower median latency for that synthetic host path,
not a bandwidth reduction: bytes increased by about 0.62%. Twelve small hover
updates had four >2-second misses before, and none after. Separate phase logging
identified the old strided scroll search at approximately 82 ms per warm frame;
the contiguous-column implementation reduced that phase to approximately 2.7 ms
in a small diagnostic run. Capture was approximately 3.3 ms. Those diagnostics
explain the bottleneck; they are not an additional large matched benchmark.

Later scroll-correctness work did not establish another keyboard latency gain.
A matched 180-sample Pi check measured median 22.15→22.56 ms and p95
35.19→41.19 ms, with no timeouts. A 12-sample hover check was slower
(21.47→27.22 ms median, 32.58→63.08 ms p95); a fresh matched control measured
21.27→21.81 ms median and 39.30→40.52 ms p95, again with no misses. Small samples
and host contention matter; neither equal tails nor a universal speedup is claimed.

## Scroll and cache correctness evidence

A disposable ARM64 Linux container on a Mac and a fresh local Chrome viewer
used the same frozen harness for both revisions. At 16 settled checkpoints it
compared the complete normalized viewer RGBA bitmap with a direct X11 capture,
and separately checked physical X11 geometry. Fixtures included fixed/sticky
content, a partial bottom tile, upward scrolling, nested/horizontal scrolling,
32/64-pixel movements, explicit cache loss and an injected decode failure.

| Result | Before | After integrity/geometry fixes |
| --- | ---: | ---: |
| Checkpoints with both pixels and geometry correct | 7/16 | 16/16 |
| Exact compared pixel rectangles | 10/16 | 16/16 |
| Physical geometry correct | 13/16 | 16/16 |
| Wrong pixels after natural upward scrolling | 16,684 in 19 tiles | 0 |
| Wrong pixels after injected decode failure at idle | 2,240 | 0 |
| Cache-miss reports in forced cache-loss burst | 152 | 1 |
| Actual copies in sixteen 32-pixel scroll steps | 0 | 16 |
| Tile bytes in the measured scroll sequence | 863,354 | 679,446 |

The final row is a 21.3% reduction for that fixture, not all traffic, all pages,
or all network conditions. Checkpoint equality does not prove every transient
frame is artifact-free. A deterministic host model also exercises retained
copies with randomized reversals, partial regions, grid offsets and matching
stationary colors; it is not a replacement for the real X11 comparison.

Local CPU microbenchmarks isolate narrower work: a 50-frame, three-round paired
half-tile host test measured median total 28,465→15,656 µs and encoded bytes
321,206→171,662. This excludes Chrome, capture, network and the viewer. The
warm-LRU bookkeeping and reused-Zstd benchmarks likewise are component tests,
not whole-frame or Pi performance claims.

## GPU investigation is not the default configuration

An isolated Pi rendering experiment used retired software-mirror display/DRI3 and Mesa 25, without
BrowserPane capture or transport. Three runs per mode used 10-second phases
after a 2-second warm-up. Measured rAF cadence improved from 39.3 to 59.9/s for
scrolling and 39.7 to 58.6/s for canvas animation. DOM work was essentially
unchanged (10.2→10.5/s, overlapping ranges). Combined Chrome/X CPU decreased for
scrolling but increased for the canvas workload; idle/power savings were not
established. rAF cadence is not proof of displayed frame rate.

That experiment required an alternate X11 server and driver-specific workarounds.
The small Rust shim explored there was a thread-scheduling compatibility shim,
not a new X11/GPU driver. It is not bundled or silently enabled here. The
portable default remains the qualified CPU/Xorg path; no GPU or alternative
remote-desktop-product superiority is claimed.

## Reproduce and extend

See [CONTRIBUTING.md](../CONTRIBUTING.md) for disposable native, real-WebGL,
runtime persistence/MCP and full scroll/display checks. CI checks correctness on
native Linux amd64 and ARM64; hosted ARM64 is not a Raspberry Pi GPU or thermal
test. Keep hardware, versions, image/source identity, fixture, sample count and
timing boundary with new results. Keep raw operator logs/profiles out of this
public repository. Do not turn historical timings into flaky CI thresholds.
