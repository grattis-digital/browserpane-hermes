# Rendering optimizations and evidence

This bundle preserves BrowserPane's remote browser pipeline while reducing its
administration layer. It does not replace the transport with screenshots or VNC.
The changes are recorded as ordered patches; [BACKPORTING.md](BACKPORTING.md)
maps them to upstream files and recovery contracts.

The current [whole-pipeline optimization plan](RENDER_PIPELINE_PLAN.md) prioritizes
sharp low-latency updates, damage/cache/scroll reuse, minimal wire bytes and Pi
resource use. Its real-viewer counter instrumentation separates cold/warm/recovery
work; the experimental GPU driver's full-frame probe is not the application baseline.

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
  host-side scaling relative to the configured rate and QUIC path statistics
  that the current transport dependency does not expose.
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
