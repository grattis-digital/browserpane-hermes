# Backporting the rendering work

`UPSTREAM_COMMIT` pins the original BrowserPane source. The canonical source is
the tracked wrapper plus `patches/*.patch` in filename order; `upstream/` is an
ignored generated snapshot. Docker prepares it automatically. Original upstream
history, attribution and AGPL terms remain; this guide does not grant an alternate
license.

## Patch map

No patch carries the capture worker's opt-in tile history
(`BPANE_GPU_TILE_HISTORY=1`, in `native/vulkan-lease`, not in this series): it
needs no change to the viewer, the gateway or the wire format. It does rely on
the pinned viewer's tile cache keeping the 8192 entries it used last and
emptying on a snapshot (`DEFAULT_MAX_ENTRIES` in `tile-cache.ts` and
`applyGridConfig` in `render/tile-draw-runtime.ts`). A pin or patch that
changes either needs `VIEWER_CACHE_ENTRIES` in
`native/vulkan-lease/src/tail/history.rs` and the reasoning beside it to
follow.

Patch `0042-viewer-qoi-word-decoder.patch` is frontend-only and changes no
wire format, setting or decoded pixel. `decodeQoi` writes each pixel as one
little-endian 32-bit word, tests opcodes in range order, writes a run with a
plain loop and updates the colour index once per run instead of once per
pixel. The byte-at-a-time decoder stays as `decodeQoiBytewise`: it is the
fallback where words are not little-endian and the reference of a
differential test over encoded images of every chunk mix, truncated and
corrupted streams and arbitrary chunk sequences, which must accept, reject and
decode exactly alike. The once-per-run index write keeps a leading run's slot
(53, opaque black) as the reference does; the test fails without it. Backport
`qoi-word-decoder.test.ts` with it.

Patch `0043-viewer-decode-tiles-ahead.patch` is frontend-only and changes no
wire format or setting. Until now a QOI or Zstd tile was decoded only when its
batch was applied, after `BatchEnd`, so the whole decode sat between the last
byte of a batch and its GPU acknowledgement. The new `TilePredecoder` decodes
payloads while the rest of the batch is still arriving; the renderers' new
`decode()` methods are the only code it calls. Everything with an order or
state contract stays at apply time and in command order: cache lookups and
insertions, size checks, misses, epoch checks and drawing. A payload that was
not decoded in time, or whose decoder threw, is decoded there as before, so
nothing waits for the decoder and a failure is reported at the same command.
Decoding runs in posted tasks of at most 4 ms, never in the microtask that
parsed the payload: a batch whose `BatchEnd` was parsed is applied and
acknowledged in that microtask checkpoint before any tile of a later batch is
decoded, which keeps patch 0039's per-batch acknowledgement order. A new grid,
a reset and a pending snapshot drop or skip queued work. `TileCompositor`
takes an optional seventh argument, `{ predecodeScheduler }`; `null` turns
decoding ahead off. Backport `tile-predecoder.test.ts`, whose ordering test
fails if the work is moved into a microtask.

Patch `0044-viewer-webgl-tile-atlas.patch` is frontend-only and changes no
wire format, setting or drawn pixel. The WebGL renderer created a texture and
issued a draw call for every tile; decoded tiles of up to 64×64 pixels, drawn
unscaled at integer positions, now upload with `texSubImage2D` into slots of
one 2048×4096 RGBA atlas (32 MiB, the old per-tile cache's byte bound,
smaller where `MAX_TEXTURE_SIZE` is) and are drawn with one instanced draw per
flush. The shader fetches whole texels (`texelFetch`, highp), so slot
addressing does not depend on mediump precision. Retained slots are keyed by
the decoded object, least recently drawn first, as the per-tile textures
were; zero-hash tiles cycle through 64 one-shot slots and never evict them.
Ordering is the contract: `WebGLTileRenderer` flushes queued tile draws before
every other draw, copy, clear, resize, cache reset and destroy; a slot that a
queued draw still samples is reused only after a flush; otherwise the queue is
flushed in a microtask, so before the page presents or reads the canvas. A
caller that reads pixels synchronously calls the new `flush()` first, as
`scripts/check-webgl-pixels.ts` now does. Larger, scaled or fractional tiles
keep the per-tile texture path, and so does every tile where the atlas
program cannot be built or the texture cannot be allocated. The pixel check
draws more distinct tiles in one task than the atlas retains, at distinct
pixels, and fails with the slot-reuse flushes removed. Backport the three
`render/webgl-tile-atlas*.ts` files, the exported shader helpers of
`render/webgl-tile-program.ts` and `webgl-tile-atlas.test.ts` together.

Patch `0052-urgent-stream-falls-back-to-the-main-stream.patch` follows `0046`
and changes the gateway and the viewer, but no frame format, setting or
listener. With `0046` the urgent stream's writer ran in the same `select!` as
the viewer's dispatch and main lane, so when it ended (the stream could not be
written, because the viewer stopped, reset or dropped it, or the connection
broke) the viewer's whole egress ended, the session task closed the
connection and the viewer reconnected, logged at `warn` only as the ingress's
`browser read error: not connected`; an urgent queue left full by a viewer
that did not read the stream closed the connection the same way. Now the writer never ends egress: on any of these,
or if the stream cannot be opened within a second, it logs one warning with
the reason, resets the stream and stops, and `EgressLanes::urgent` sends that
frame and every later cursor or audio frame on the main lane. A full urgent
queue drops its lane and signals its stuck writer through a oneshot channel;
the frames still queued there are dropped, not reordered behind newer ones. A
frame that finds the main lane full as well still fails the viewer closed.
The stream is now opened beside dispatch instead of before it, so no output
waits for it. In the viewer, `SessionStreamReaderRuntime.readStream` returns
`'ended'` or `'failed'` and cancels a stream it stops reading before its end
(after a read error, a frame it cannot parse or a handler that throws, or
because the session disconnected), so that the gateway gets STOP_SENDING
instead of writing into a stream nobody reads; `BpaneSession` tears down and
reconnects when its main stream fails, where it used to stay connected with a
frozen picture and, in GPU mode, without acknowledgements, and a failed urgent
stream leaves the session as it is. Either
half works without the other: against a gateway without it, a cancelled urgent
stream ends the connection as before and the viewer reconnects. Backport
`egress_urgent_tests.rs` (a real loopback QUIC connection to a synthetic host:
the viewer reads, stops, drops or never reads the urgent stream), the new
cases in `egress_lanes_tests.rs`, `session-stream-reader-runtime.test.ts` and
`session.test.ts` with it.

Patch `0053-viewer-visibility-pauses-the-picture.patch` follows `0052` and adds
one control message, `ViewerVisibility { hidden }` (tag `0x0D`, one byte `0` or
`1`; `0x0A` to `0x0C` belong to protocol negotiation, and the gateway reads a
first control frame of `0x0A` as a hello). The viewer (`BpaneSession`, option
`announceVisibility`, default on) sends it from `visibilitychange` when the
page's visibility changed since it last said so, never as the connection's
first frame (a ping goes first if nothing else has), and adds `hidden=1` to
its connect URL when it starts hidden (`SessionTransportConnectOptions.hidden`;
older gateways ignore unknown parameters). The gateway reads the message in
`transport/ingress.rs` before any other handling and never forwards a
viewer's copy to the host; a malformed one from an unvalidated legacy viewer
is dropped. `transport/negotiation.rs` accepts it without a capability.
`session_hub/presence.rs` keeps one `ViewerPresence` per client (hidden, time
of the last audio frame queued for it, whether the pause applies) and the
hub's view of the host's pause; `membership.rs` registers and removes it and
skips the join repaint of a viewer that joins hidden under the pause.
`session_registry.rs` sums the counts for `GET /viewer-presence` (`api/presence.rs`,
merged in `api/router.rs`; `api.rs` serves with connect info so the handler can
refuse non-loopback peers). With `--pause-hidden-viewers`
(`BPANE_GATEWAY_PAUSE_HIDDEN_VIEWERS`, `config/gateway.rs`, passed through
`app/builders/runtime.rs`), `transport/egress.rs` drops tile and video frames
for a hidden viewer, `transport/session.rs` exempts its connection from the
heartbeat (ending the exemption restarts the timeout), the hub sends the
host `ViewerVisibility { hidden: true }` when no connected viewer can see the
picture and `false` when one can again, and a viewer that is shown gets a
full refresh. Without the setting the gateway sends the host nothing new and
only counts. Backport the protocol tests in `frame/tests/control.rs`, the
gateway's `session_hub/tests/presence.rs`, `transport/egress_hidden_tests.rs`
(a real loopback QUIC connection to a synthetic host), the request, ingress,
session, API and configuration cases and the `page visibility` cases of the
viewer's `session.test.ts` with it.

Patch `0054-host-pauses-capture-while-no-viewer-sees.patch` is the host's half
and needs `0053`'s message. `message_dispatch` stores the gateway's
`ViewerVisibility` in an `AtomicBool` that `session.rs` shares with the CPU
tile thread; `tile_loop/pause.rs` makes the loop end an active H.264 region,
capture nothing and look again every 100 ms while it is set, and on resume
forget its previous frame and force a full refresh. In GPU mode `gpu_tail.rs`
maps the message to the worker's picture command `0x11`; the worker side is
tracked source in `native/vulkan-lease/src/live/{state,park,main}.rs`, not a
patch, and must ship with it. Backport the `gpu_tail.rs` command tests with
it.
Patch `0057-video-hint-follows-the-active-tab-and-the-worker-frame-size.patch`
changes the host only; no frame format, listener or default changes. Two fixes
make the documented video path engage:

- The CDP video probe now follows the DevTools-active target whenever it is
  visible, with or without `document.hasFocus()`, and a target scan returns it
  as soon as it is connected instead of probing every target. Before, a
  focused background tab won the scan: Chromium keeps focus emulation per page
  and clears it when any DevTools client that set it detaches, so after an
  automation client re-attached, the tab in the window could report no focus
  while background tabs still did. The probe then switched between the two at
  every poll and never published a hint. A target other than the active one is
  rescanned for focus as before; the active one never is. A hidden active
  target still falls back to a visible one.
- GPU hint commands name the frame size of the worker's last tile grid
  (`GpuOutput::screen`) instead of the host's session arguments or the last
  requested resolution; the worker uses a hint only for frames of the size it
  names. Before the first grid the old size is used.

It also adds `BPANE_VIDEO_STATS=1` (per-minute `video hint probe:` and
`GPU video hints:` lines and a closing `GPU video hints:` line, counts only;
off unless exactly `1`) and `BPANE_CDP_HINT_HOLD_MS` (0 to 3000, default 0),
which repeats the active tab's last visible, unambiguous video hint while its
probes fail, for that long after its last answer. Both live in the new
`cdp_video/probe_stats.rs` and `TailVideo` in `gpu_video.rs`.
`connect_visible_target_stream` and `evaluate_page_hint_with_retry` take one
more argument each. Backport `cdp_video/target_selection_tests.rs` (a fake
DevTools endpoint with an unfocused active tab and focused background tabs;
it fails without the first fix), the new `gpu_tail.rs` tests (fail without the
second), `probe_stats.rs` tests and the updated `hint_retry_tests.rs` with it.
The native worker's matching `GPU video gate:` line is in
`native/vulkan-lease/src/live/video_gate.rs`, outside this series.

Patch `0058-viewer-counts-why-video-was-dropped.patch` is frontend-only and
changes no wire format, setting or decoded frame. `NalReassembler.getStats()`
counts NAL units completed, abandoned with fragments missing and received
twice; `SessionVideoDecoderRuntime.getDropReasons()` names why each dropped
frame was dropped (`beforeKeyframe`, `late`, `lost`, `backlog`) and counts
decode errors, which do not change `droppedFrames`.
`BpaneSession.getVideoDropStats()` returns both. It touches only video modules
and the one session getter, so it applies with or without the viewer's
session, heartbeat and acknowledgement patches. Backport the new cases in
`nal.test.ts` and `session-video-decoder-runtime.test.ts` with it.

Patch `0059-viewer-reports-its-video-counters.patch` changes the protocol
crate, the gateway and the viewer together; apply it after `0053` and `0058`,
whose visibility message and drop counters it builds on. It adds one control
message from the viewer, `ControlMessage::ViewerVideoReport` (tag `0x0E`): one
byte that says whether the page was just hidden, then 24 little-endian `u32`
counters in the order of `ViewerVideoReport::counters` (protocol `types.rs`)
and `VIDEO_REPORT_FIELDS` (client `video-report.ts`). The two lists are the
wire format; change them together, and for any change of meaning take a new
tag, because the message has no version. The gateway reads the message in
`transport/ingress.rs` and never forwards it, as for `0053`: the host does
not know the tag. `transport/video_report.rs` turns it into a `viewer video:`
line when the gateway's environment has `BPANE_VIDEO_STATS=1` (read directly,
as the host does, not through `config/gateway.rs`) and drops it otherwise; at
most twelve lines a minute per connection are written. The gateway's own
fields come from `DatagramStats` (`transport/bitrate.rs`), which now also
keeps totals that the bitrate task's `take_counts` does not reset, and from
`Connection::quic_connection().stats()`, so the patch depends on the `quinn`
feature of `wtransport` that `0045` enabled. `IngressTaskContext` gains
`video_report`. In the viewer, `VideoReportRuntime` (`video-report.ts`) sends
the increase of the existing counters every ten seconds in which one of them
moved, and once from the `visibilitychange` event before the visibility
message; `GapMeter` counts long times between two drawn pictures
(`session-video-display-runtime.ts`) and between two arriving NAL units
(`session/bpane-session.ts`), and `SessionVideoDecoderRuntime` measures the
time from a chunk to its picture. `VideoPresentationStats` gains
`commitGaps55` and `commitGaps105`; the session option `reportVideoStats:
false` turns the report off. Nothing a viewer draws changes. Backport
`video-report.test.ts`, the new cases in `session.test.ts`,
`session-video-display-runtime.test.ts` and
`session-video-decoder-runtime.test.ts`, `transport/video_report_tests.rs` and
the new cases in the protocol's `frame/tests/control.rs` with it.

Patch `0060-page-video-counters-in-the-probe.patch` is host-only, follows
`0057` and changes no wire format or setting. The probe script already read
the video element's playback quality and its presented-frame callback to tell
a playing video from a still one; its answer now also carries, for the video
it chose, an element number, the document's time origin and the element's
`totalVideoFrames`, `droppedVideoFrames`, last `presentedFrames` and media
time (`playback`). The
numbers travel beside the hint and are parsed separately
(`cdp_video/page_video.rs`), so `PageHintState`, what the probe publishes and
every consumer of it are unchanged. With `BPANE_VIDEO_STATS=1`
`ProbeStats` adds up their increase between consecutive answers for the same
element of the same document and writes a `page video:` line after its own
once a minute; a switch of the followed target starts anew.
`evaluate_page_hint_with_retry` now evaluates through the new
`evaluate_page_value`. Backport the tests in `page_video.rs` and
`build_video_probe_js_returns_the_chosen_videos_counters` with it.

Patch `0061-viewer-times-its-pings.patch` is frontend-only and changes no
wire format. The session already sent a ping every five seconds and the host
already answered each with a pong that repeats its payload; the viewer ignored
the answers. `SessionControlRuntime` now hands a pong (`0x05`) to the session,
and `LinkRoundTrip` (`link-round-trip.ts`) times it against the ping with the
same twelve payload bytes, so another viewer's answers cannot match.
`BpaneSession.getLinkStats()` returns the last round trip, how long the oldest
unanswered ping has waited and the number answered; an answer also ends the
wait for every older ping, because the stream is ordered. The pong stays on
the main reliable stream with the tiles (`0046` moves only cursor and audio),
which is why a late one means that the picture is behind. The new session
option `pingIntervalMs` (default 5000, at least 1000) lets a page ask for more
frequent pings; this bundle's viewer page asks for 1000. Backport
`link-round-trip.test.ts` and the new cases in
`session-control-runtime.test.ts` and `session.test.ts` with it.

Patch `0046-urgent-stream-for-cursor-and-audio.patch` changes the gateway and
the viewer together but no frame format. The gateway sent every reliable frame
on the one bidirectional stream, so a cursor or audio frame waited behind all
tile bytes queued before it and behind any of them lost on the way. A viewer
may now ask for an urgent stream with `urgent_stream=1` in its connect URL
(exactly `1`; other values and other names are ignored), and the gateway grants
it only with `--quic-urgent-stream` (`BPANE_GATEWAY_QUIC_URGENT_STREAM`, off by
default). It then opens one server-initiated unidirectional stream with a
higher QUIC send priority and queues `Cursor` and `AudioOut` frames there,
after the same per-viewer policy checks, in a lane that shares the 16 MiB byte
budget of `0030` and fails closed on overflow like the main lane. If the stream
cannot be opened within a second, those frames stay on the main stream. The
viewer adds the parameter whenever its transport runtime has a receiver for
such streams, reads each with the same frame parser and routes the frames as
before. Each stream keeps its own order; a cursor or audio frame is no longer
ordered against tiles, video or control frames. The pinned viewer routes both
channels by themselves and resets cursor state only at teardown; a consumer
whose viewer ties them to other frames must check that before enabling the
setting. One visible case is known: a pointer shape replayed to a joining
viewer on the main stream can arrive after a newer one sent on the urgent
stream, and then shows until the shape next changes. An old viewer never asks; an old
gateway ignores the unknown parameter. It depends on `0045` for the setting and
on `0030`/`0037` for the lanes. Backport the cases in `egress_lanes_tests.rs`,
`tests/request.rs`, `app/tests.rs`, `session-transport-runtime.test.ts`,
`session-runtime-factory.test.ts` and `session.test.ts` with it.

Patch `0045-gateway-quic-link-settings-and-benchmark.patch` is gateway-only
and changes no wire format or listener. The gateway built its WebTransport
server with the transport library's defaults plus a 3 s keep-alive. It now
builds the same configuration through `transport/link.rs`, which adds two
settings: `--quic-congestion` (`BPANE_GATEWAY_QUIC_CONGESTION`: `cubic`, the
library default; `bbr`; `new-reno`) and `--quic-initial-window`
(`BPANE_GATEWAY_QUIC_INITIAL_WINDOW`, 2400 to 4194304 bytes, unset keeps the
controller's). Unset, the configuration is the previous one; a unit test
compares the two field by field. It enables wtransport's `quinn` feature, which
only exposes the QUIC library the crate already uses: `Cargo.lock` does not
change. The patch also adds `transport/link_bench.rs`, an ignored benchmark
that drives the real gateway path between a synthetic host socket and a
scripted viewer (`scripts/link-bench.sh` in this repository); it is test code
only. A newer wtransport must still accept a custom `TransportConfig` and
expose quinn's congestion controller factories, or the settings go with the
dependency bump.

Patch `0048-opt-in-compressed-tile-groups.patch` adds one tile command, a
compressed group (tag `0x0F`), to the protocol crate, the host, the gateway
and the viewer, behind the host setting `BPANE_TILE_GROUP=zstd` (off by
default). Without the setting the host sends the same frames as before. With
it a run of draw commands (Fill, CacheHit, QOI, Zstd) of one batch becomes a
zstd frame of the commands; nothing that changes how later commands apply is
ever inside a group. The viewer offers groups with `tile_group=zstd` on its
connect URL (it sends no protocol-v1 hello, so this is not a negotiated
capability); the gateway passes groups only to a viewer that offered them on
a legacy connection and expands them, then checks each command as before,
for every other viewer. The gateway gains a `zstd` dependency (already in the
lock file for the host). The three must travel together: a gateway without
the patch rejects the tag and closes the viewer, and a viewer without it would
not draw what a group holds. The GPU worker in `native/vulkan-lease` is
unchanged; the host groups its packets after it. The offline study behind the
setting is in [TILE_ENCODING.md](TILE_ENCODING.md).

`0048` is made on top of `0046` and `0043`. With `0046` it shares the connect
URL, the request validation and the egress dispatch: the viewer writes
`&urgent_stream=1` (with a stream receiver) and then `&tile_group=zstd`
(always) before its nonce, the gateway reads each parameter on its own, and a
group that a viewer did not offer is expanded before the per-frame checks and
the choice between the urgent and the main lane, so its commands, all tile
commands, take the main lane like any other tile. The link benchmark's
scripted viewer is not offered groups. With `0043` the viewer expands a group
when it arrives and hands each command to the compositor as if it had arrived
alone, so the QOI and Zstd tiles of a group are queued for decoding ahead like
any other; the expansion itself (fzstd) runs then, not in the decode-ahead
tasks. `0044` draws the same commands and needs nothing.

Patch `0049-tile-groups-leave-dense-tiles-out.patch` is made on top of `0048`
and changes only the host. `BPANE_TILE_GROUP` becomes a three-way setting
(`off`, `zstd`, `zstd-all`; anything else stays off with a warning). With
`zstd` the GPU tail sends a QOI tile whose image takes 1.5 bytes a pixel or
more as it is, and forwards each run of draw commands as soon as a command
that is not part of it arrives instead of holding the whole packet to its
batch end; `zstd-all` keeps the grouping of `0048`. The CPU host groups every
run with either value. The protocol, the gateway and the viewer are those of
`0048`, which already accept groups between plain commands; the patch adds a
gateway test and a viewer pixel test for that layout. A tree with `0048` but
not `0049` reads `zstd-all` as an invalid value and sends no groups. The
threshold and its measurements are in [TILE_ENCODING.md](TILE_ENCODING.md).

Patch `0041-selectable-dummy-display-number.patch` changes only
`deploy/start-host.sh`: the display number, fixed at 99, is taken from
`BPANE_X11_DISPLAY` (0 to 999, default 99, anything else exits with status 64),
and the `dummy` backend removes the lock and socket of that number and starts
its Xorg on it. Without the variable nothing changes. The bundle sets it to 98
in one case only: a container of the GPU layer that starts the CPU pipeline
because the GPU device stalled (`runtime/gpu-stall-gate.sh`). That container
shares the display service's X11 socket volume, and a second server on 99 would
remove or replace the display's socket there. The patch adds no listener beyond
the dummy server's existing Unix socket, and no host, gateway, viewer or wire
change. It can be dropped by a consumer that never runs two X servers on one
socket directory.

Patch `0040-gateway-queue-two-gpu-tile-batches.patch` is gateway-only and
changes no wire format, listener or setting. `0030` bounded a viewer's reliable
queue to 512 messages and upstream's hub fans frames out through a broadcast
channel of 1024; a viewer that exceeds either is closed for a snapshot
reconnect. One GPU tile batch is up to 515 messages (510 tiles at 1920×1080
and its framing), so the capture worker's opt-in acknowledgement window of two
(`BPANE_GPU_ACK_WINDOW=2`, in `native/vulkan-lease`, not in this series) could
only open where two batches stayed under 512, which excluded 1920×1080. Both
bounds are now 2048 messages, with a compile-time check that three of the
largest batches fit the queue. The byte budget of `0030`, 16 MiB plus one
frame header for queued and in-flight bytes together, is unchanged and stays
the memory bound of a slow viewer. The hub keeps its most recent 2048 frames
alive instead of 1024, whatever viewers do. It depends on `0030` and `0037`.
The worker's `MESSAGE_BUDGET` in `src/live/flight.rs` must not exceed the
queue bound; deploy the two together, and backport the test in
`egress_lanes_tests.rs` with it.

Patch `0039-viewer-gpu-ack-per-batch.patch` is frontend-only and changes no
wire format. `0027`'s viewer remembered one GPU batch awaiting acknowledgement
and every batch begin replaced it, which is exact while the capture worker
sends one batch per acknowledgement. The worker's opt-in acknowledgement window
of two (`BPANE_GPU_ACK_WINDOW=2`, in `native/vulkan-lease`, not in this series)
can have a second difference arrive before the first is drawn; the first would
then never be acknowledged or rejected. The viewer now keeps the batches in
flight in order (at most four, one stream epoch, ascending sequence),
acknowledges or rejects each when it has been drawn, forgets those a later
completion passed, and retires everything before a snapshot when its grid
configuration arrives. It depends on `0027` and on the batch sequencer applying
batches in arrival order. Without it a window of two is still safe but useless:
the worker sees the out-of-order acknowledgement, refreshes and returns to one.
Host and gateway relay batches and acknowledgements unchanged. Backport the
cases in `gpu-frame-ack.test.ts` and `tile-compositor.test.ts` with it,
including the retained one that a batch cancelled by a snapshot is not
acknowledged. The worker's window now goes up to four, which is exactly the
four batches this patch remembers (`MAX_PENDING`); a viewer that remembered
fewer would drop the oldest and the worker would see a gap and return to a
window of one. A test in `test/gpu-runtime.test.ts` holds the two numbers and
`0040`'s queue bounds together.

Patch `0038-gateway-concurrent-connection-admission.patch` is gateway-only and
changes no wire format, listener or setting. The accept loop awaited each
incoming connection's QUIC and HTTP/3 handshake, and each refusal, in turn; one
peer that completed QUIC and then sent nothing kept every later viewer out for
as long as it stayed connected. Handshakes and refusals now run concurrently in
`transport/admission.rs`, at most 64 at once and each under a 10 second
deadline; the acceptance reply has the same deadline. Request validation,
session limits and ticket use are unchanged and still happen in arrival order
of completed handshakes. Backport `transport/admission_tests.rs` with it.

Patch `0037-gateway-shared-frames-and-input-release.patch` changes the gateway
and adds one helper to the protocol crate (`Frame::encode_header`); it changes no
wire bytes. Host frames are classified for each viewer from their tag, fixed
prefix and declared length instead of a full decode for bulk payloads, and
payloads of 1 KiB or more are written as header plus the host frame's own shared
buffer instead of one copy per viewer. A differential test compares the new
classification with the full decode over every frame kind, truncation and
protocol mode, and a byte-equivalence test compares the written stream. A
viewer's egress task now ends with its session instead of at the next host frame.
The gateway also remembers, per connection and bounded to 64 entries, the keys
and mouse buttons that connection has pressed, and releases exactly those towards
the host when the connection ends for any reason, including task abort. This is
the counterpart to `0033` for viewers that disappear without running script.
Backport the tests in `transport/{egress,ingress,egress_lanes_tests}.rs` and
`transport/negotiation/tests.rs` with it. Bitrate hints remain unrouted: the
host treats a hint as an absolute override, which would replace the configured
encoder rate.

Patch `0036-host-bounded-recovery-and-idle-cost.patch` is host-only and changes
no wire format. The NAL bridge's XDamage tracker is opened by the first encoded
frame and released after a second without one, so the X server no longer queues
damage rectangles that nothing reads while the encoder is disabled. Full
snapshots requested over the wire (viewer cache misses and the gateway's reserved
request) are admitted at most every 500 ms; later requests share one snapshot at
the end of the interval and none is dropped. ScrollStats telemetry is sent only
when a counter changed and at most once per second, with a resend after an
admitted snapshot. Encoder backpressure still drops, but after a drop everything
is withheld until a complete SPS/PPS/IDR group has been queued; this pairs with
`0034`, because these drops happen before NAL ids are assigned and the viewer
cannot see them as gaps. An invalid `BPANE_H264_MODE` falls back to
`video_tiles` (the unset default) with a warning, and text sent through
`Input.insertText` whose reply never arrives is treated as typed rather than
repeated through XTEST. Backport the unit tests in the changed modules and
`cdp_video/text_command_tests.rs`.

Patch `0035-viewer-local-pointer-priority.patch` is frontend-only and changes no
wire format. The host reports every pointer position, including the echo of the
viewer's own motion one round trip later; drawing those pulled the local pointer
back along its path. For 250 ms after a local pointer move the viewer keeps its
own position and defers the newest host report, applying it once local motion
rests so a pointer moved by another viewer or the agent still appears. Viewers
that send no input are unaffected. Backport `session-cursor-runtime.test.ts`.

Patch `0034-viewer-video-sequence-gating.patch` is frontend-only and changes no
wire format. It uses the existing consecutive `nal_id` of video datagrams: a delta
that arrives ahead of a missing NAL waits at most 100 ms and six NALs for it, so a
short reordering (including deltas that overtake their keyframe on the reliable
stream) is decoded in order; if the NAL stays missing the viewer keeps the last
good picture and resumes at the next IDR instead of decoding a broken reference
chain. Parameter sets and SEI are used immediately and only counted for
continuity; retained SEI is bounded. It depends on the host assigning one id per
emitted NAL with no gaps, which both the FFmpeg bridge and the GPU video path do.
It cannot request a keyframe: recovery still waits for the encoder's interval.
Backport `session-video-decoder-runtime.test.ts` with it.

Patch `0033-viewer-input-release-and-backpressure.patch` is frontend-only and
changes no wire format. The viewer records every key it has reported as down and
sends the matching key-ups when the window loses focus, the page is hidden, focus
settles on another page control, or the session is torn down; local Mac modifier
and shortcut state is cleared with them and a late physical key-up is swallowed.
A pointer position withheld under send backpressure is retained (latest only) and
written before the next key, button or wheel event or when the stream drains, and
uploads wait for the stream to drain before each chunk instead of queueing a whole
file ahead of input. Backport the three test files with it. It cannot cover a
viewer that disappears without running script; that case is the gateway's.

Patch `0032-local-presentation-damage.patch` is frontend-only. It marks the WebGL
canvas and emits opt-in local damage events after every visible draw, including
video destinations, scroll regions, clear and resize. It changes no protocol,
capture policy, caches or input. Pair the hook with its notification tests.
The optional consumer lives in `client/enhancement/`: a bounded WebGPU model
adapter and separate, revision-fenced presentation cache. Backport its lifecycle,
halo, pixel-oracle and failure tests with it; do not filter the authoritative
framebuffer used by scroll-copy. See [client upscale](CLIENT_UPSCALE.md).
The Balanced/Quality selector and medium RGB model are wrapper-only additions
using that same hook. Keep their weight pins, fused-head shader, eight-pixel
halo and model-switch cancellation tests together; neither mode changes the wire.

GPU consumer recovery is tracked directly in `native/vulkan-lease/live-watch.*`,
the live listener/loop, `runtime/gpu-dummy-start.sh` and the wrapper's GPU health
checks. It does not change the viewer wire protocol or require a new upstream
patch. Backport the paired display/browser health changes and fault regressions
together; retain normal idle/parked behavior and bounded, same-UID health access.

Patch `0031-bounded-video-burst-presentation.patch` follows `0030`. It fences
both sides of keyframe delivery, rejects overtaken pre-IDR deltas using existing
wire timestamps, tolerates short decoder bursts and retains at most three
decoded viewer frames with a 50 ms stale-backlog policy. No wire change or
prebuffering timer is added. Its deterministic queue, reset and ordering tests
must accompany it; report texture commits separately from decode submissions.

Patch `0030-video-stability-and-delivery.patch` builds on `0028`/`0029`: one
bounded metadata-probe retry, finite GPU hint grace, independent bounded gateway
egress lanes with codec/keyframe ordering, and honest viewer presentation
counters. Pair it with the native pixel-level video-edge exclusion in
`tail-analyze.comp` and its synthetic boundary/move/exit cache tests. No new
wire format, network listener or CPU pixel path is introduced. The gateway lane
and viewer telemetry changes can be evaluated separately for backporting;
GPU-specific hint timing depends on the paired native video pipeline. See
[GPU_LIVE_TEST.md](GPU_LIVE_TEST.md) for limits and verification commands.

The [Pi video-decode candidate](GPU_VIDEO_DECODE.md) is wrapper/package work,
not another BrowserPane rendering patch. Its pinned Raspberry Pi Chromium
patches and MIT h264ify dependency belong to their respective upstream projects.
Keep the image, explicit decoder mapping and readiness checks together; do not
claim hardware playback from a package build or a generic GPU-rendering check.

Patch `0028-experimental-gpu-video.patch` adds stable/expiring CDP video-region
hints, bounded GPU-worker H.264 output forwarding and screen-geometry validation
for late viewer frames. It requires `0027` and the matching native Vulkan/V4L2
worker, shaders and optional video Compose layer. The native conversion/encoder
is in `native/vulkan-lease/src/video/` and `shaders/video-nv12.comp`; no FFmpeg
screen-capture path is re-enabled. See the [video setup and verification
boundaries](GPU_LIVE_TEST.md#optional-pi-4-hardware-video-regions).

Patch `0027-experimental-gpu-tail-integration.patch` pairs the encoded-byte host
bridge, gateway admission/refresh, wire messages and viewer applied-batch ACK.
It is opt-in and requires the native lease/encoder and display entrypoint; do
not backport only one side. See [GPU_LIVE_TEST.md](GPU_LIVE_TEST.md).

The separate [GPU-backed Xorg driver experiment](../native/gpu-dummy/README.md)
is original `native/gpu-dummy/` code, not a new upstream rendering patch. Its
Rust core, Rust Xorg module shell (with its `Cargo.lock` and generated-binding
lists), image and protocol tests must travel together. The explicit GPU Compose live target uses this driver with the Vulkan lease
consumer, encoded-output bridge and recovery watchers. Do not cherry-pick only
a driver binary or assume software-fixture passes qualify the full stack.

The [compact MCP experiment](COMPACT_MCP.md) is original wrapper code, not an
upstream rendering patch. Its observation, replay and transport layers can be reviewed independently
of these rendering patches. The pinned generic Playwright MCP settlement-timer
issue is documented with measurements; this branch bypasses that orchestration,
without modifying or claiming to fix all later upstream releases.
The later [scoped observation extension](MCP_SCOPED_OBSERVATIONS.md) **does** patch
the pinned Playwright dependency, separately from these rendering patches.
Backport its installer, four-file hash checks, server coverage/ref contract and
real-browser tests together. Do not copy edited `node_modules` or assume a new
Playwright version has equivalent private internals. It does not modify CDP,
Chromium, the X11/GPU capture stack or the viewer protocol. The same installer
also bounds `connectOverCDP`'s wait for open pages (`scripts/playwright-patch/attach.ts`,
two more files); backport it with the engine's bounded attempts in
`server/compact/attach.ts` and both tests (`test/playwright-attach.test.ts`,
`test/compact-attach.test.ts`), and recheck `CRBrowser.connect` in a new
Playwright before carrying it over.

Paths below are relative to upstream `code/`. Host means
`apps/bpane-host/src`, gateway means `apps/bpane-gateway/src`, and client means
`web/bpane-client/js`. Patches include their focused regression tests.

| Patch | Primary files | Change |
| --- | --- | --- |
| 0001 capture scheduling | Host `capture/x11.rs`, `config/`, `tile_loop/{run,dirty_set,classify,mod}.rs` | Damage ordering, idle/capture cadence, buffer reuse |
| 0002 tile cache/transport | Host `tiles/{emitter,sent_hash_cache}.rs`, `tile_loop/emit.rs`; gateway `session_hub/refresh.rs`, `transport/egress.rs` | Bounded LRU, dimension-aware content identity, reusable Zstd; fresh join/lag recovery |
| 0003 client rendering | Client tile cache/compositor, `render/`, session video/surface runtimes | GPU tile reuse/accounting, reliable video ownership, bounded decoding, context-loss recovery |
| 0004 capture diagnostics | Host `tile_loop/run.rs` | Opt-in `BPANE_CAPTURE_TIMINGS=1` phase logging |
| 0005 scroll memory locality | Host `scroll/detect.rs` | Exact contiguous-column search and differential/benchmark tests |
| 0006 video exit repair | Host `tile_loop/{run,h264_region,emit}.rs`, `tiles/emitter.rs` | Fresh lossless repair after relinquishing video ownership |
| 0007 scroll integrity | Host `scroll/residual.rs`, `tile_loop/scroll_*.rs`, `dirty_set.rs`, `integrity_tests.rs`, `tiles/emitter.rs` | Exact regional repair, cross-grid position validity, coalesced full recovery |
| 0008 client scroll integrity | Client `render/` scroll-copy/command/draw runtimes and `tile-compositor.ts` | Exact clipping and failed-batch recovery barrier |
| 0009 gateway integrity | Gateway `session_hub/`, `transport/{egress,bootstrap,negotiation}.rs` | Fail closed on unusable deltas, bounded/retired H264 bootstrap state |
| 0010 exact sub-tile reuse | Host `scroll/`, `config/`, `tile_loop/{scroll_send,scroll_residual,integrity_tests}.rs`, `tiles/emitter.rs` | Exact 32-pixel copy policy and fractional-row position invalidation |
| 0011 capture alignment | Client resize/surface/session runtimes and public types | Opt-in physical 8×2 alignment and matching fractional CSS |
| 0012 static position repair | Host `tiles/emitter.rs`, `tile_loop/integrity_tests.rs` | Invalidate static positions throughout whole-row copy region, including partial bottom rows |
| 0013 exact dummy modes | Host `capture/ffmpeg.rs` | Validate and apply exact DUMMY0 geometry; acknowledge only verified applied size |
| 0014 display control API | Client public/session/resize/surface APIs and option validators | Live explicit physical capture size and local density, locked-viewer authority, listener cleanup |
| 0015 internal listener isolation | Gateway `app/builders/runtime.rs`, `config/gateway.rs`; upstream `deploy/start-host.sh` | Separate optional admin bind from transport bind; optional CDP proxy disable for colocated MCP |
| 0016 failed-resize state restoration | Host `cdp_video.rs`, `cdp_video/resize_tests.rs` | Attempt restoration of the prior window state even when the intermediate numeric-bounds request fails |
| 0017 browser-owned window resize | Host `cdp_video.rs`, `cdp_video/{resize_tests,browser_resize_tests}.rs` | Keep top-level window commands on a browser-level CDP connection that survives the identifying tab closing |
| 0018 drawable renderer fallback | Client `session-surface-runtime.ts`, `render/session-canvas-factory.ts` | Finalize renderer/context before mounting; replace rejected WebGL canvases with drawable Canvas2D, fail explicitly if neither exists |
| 0019 virtual display validation | Host `capture/ffmpeg.rs` | Only dummy/gpu-dummy accepted; shared exact-root/sole-DUMMY0-output geometry contract |
| 0020 external X11 startup | Upstream `deploy/start-host.sh` | Opt-in DRI3 display readiness without deleting another server's socket or spawning dummy Xorg |
| 0021 restore without extra tab | Upstream `deploy/start-host.sh` | Recheck saved session state on every supervised launch; keep initial URL only for a fresh shared profile |
| 0022 deterministic token retry tests | Gateway tests `apps/bpane-gateway/tests/compose_api_surface/support.rs` | Use one Tokio clock for retry deadlines/sleeps; paused-clock retry, timeout and immediate-success assertions |
| 0033 viewer input release | Client `input-controller.ts`, `session-send-runtime.ts`, `file-transfer/upload-runtime.ts` | Release held keys on focus loss, retain last pointer position, pace uploads |
| 0034 viewer video sequencing | Client `session-video-decoder-runtime.ts`, `nal.ts` | Bounded reorder hold; no decode across a lost NAL |
| 0035 viewer pointer priority | Client `session-cursor-runtime.ts`, `session-surface-runtime.ts` | Local pointer ahead of host echoes |
| 0036 host recovery bounds | Host `session.rs`, `tiles/emitter.rs`, `tile_loop/{run,emit,scroll_send}.rs`, `capture/ffmpeg.rs`, `cdp_video.rs`, `config/` | Idle damage tracker, snapshot and telemetry rate limits, decodable backpressure |
| 0037 gateway shared frames | Gateway `transport/{egress,egress_lanes,bootstrap,negotiation,session,ingress}.rs`; protocol `frame/envelope.rs` | Per-viewer copy/decode removal, egress lifetime, held-input release |
| 0038 gateway connection admission | Gateway `transport.rs`, `transport/admission.rs` | Concurrent, deadline-bounded handshakes; one stalled peer no longer blocks later viewers |
| 0040 gateway queue for two GPU tile batches | Gateway `session_hub.rs`, `transport/egress_lanes.rs` | A viewer's reliable queue and the hub's fan-out hold 2048 messages instead of 512 and 1024; the byte budget is unchanged |
| 0039 viewer GPU acknowledgement per batch | Client `render/gpu-frame-ack.ts`, `tile-compositor.ts` | Each GPU batch in flight is acknowledged by its own completion; a snapshot retires older ones |
| 0041 selectable dummy display number | `deploy/start-host.sh` | `BPANE_X11_DISPLAY` names the display the start script uses and, for the `dummy` backend, owns; 99 without it |
| 0042 viewer QOI word decoder | Client `qoi.ts` | Same pixels and accepted inputs, a 32-bit word per pixel and one index write per run |
| 0043 viewer decodes tiles ahead | Client `tile-compositor.ts`, `render/tile-predecoder.ts`, QOI/Zstd tile renderers, `render/tile-draw-runtime.ts` | Payloads decode in bounded tasks while their batch arrives; cache, misses and draws stay in order at apply; a batch is acknowledged before later batches decode |
| 0044 viewer WebGL tile atlas | Client `webgl-compositor.ts`, `render/webgl-tile-atlas*.ts`, `render/webgl-tile-program.ts` | Tiles up to 64×64 upload into one atlas and draw instanced; every other renderer operation flushes first; slots in use are reused only after a flush |
| 0045 gateway QUIC link settings and benchmark | Gateway `Cargo.toml`, `app.rs`, `config/gateway.rs`, `transport.rs`, `transport/{link,link_bench}.rs` | Opt-in congestion controller and initial window for the viewer link; ignored loopback benchmark |
| 0046 urgent stream for cursor and audio | Gateway `config/gateway.rs`, `transport.rs`, `transport/{egress,egress_lanes,request,session_task,link,link_bench}.rs`; client `session-transport-runtime.ts`, `session-stream-reader-runtime.ts`, `session-runtime-factory.ts` | Opt-in prioritised stream so pointer and sound frames do not wait behind tile bytes or tile losses |
| 0048 opt-in compressed tile groups | Protocol `types.rs`, `frame/{tile,tile_group}.rs`, `frame/tile/decode.rs`; host `tiles/group.rs`, `tile_loop/{mod,emit}.rs`, `gpu_tail.rs`, `config/`; gateway `transport/{tile_group,egress,negotiation,request,session_task,link_bench}.rs`; client `render/tile-group.ts`, `session-frame-router-runtime.ts`, `session-transport-runtime.ts` | `BPANE_TILE_GROUP=zstd` groups each batch's draw commands into zstd frames; viewers offer them, the gateway expands them for any viewer that did not |
| 0049 tile groups leave dense tiles out | Host `tiles/group.rs`, `gpu_tail.rs`, `config/`, `tile_loop/mod.rs`; tests in gateway `transport/tile_group_tests.rs` and client `tile-group.test.ts` | In GPU mode `zstd` sends QOI tiles of 1.5 bytes a pixel or more as they are and forwards each run as soon as a command ends it; `zstd-all` groups every tile as `0048` did |
| 0052 urgent stream falls back to the main stream | Gateway `transport/{egress,egress_lanes}.rs`; client `session-stream-reader-runtime.ts`, `session-runtime-factory.ts`, `session/bpane-session.ts` | A failed, stopped, unread or unopenable urgent stream logs one warning and its frames take the main stream; the viewer cancels streams it stops reading and reconnects when its main stream fails |
| 0053 viewer visibility pauses the picture | Protocol `types.rs`, `frame/control.rs`; gateway `session_hub{,/presence,/membership,/types}.rs`, `session_registry.rs`, `api{,/presence,/router}.rs`, `config/gateway.rs`, `app/builders/runtime.rs`, `transport/{ingress,egress,negotiation,request,session,session_task}.rs`; client `protocol.ts`, `bpane-types.ts`, `session-transport-runtime.ts`, `session/bpane-session.ts` | The viewer says when its page is hidden or shown; opt-in, the gateway then sends a hidden viewer no picture, exempts it from the heartbeat and pauses the host while nobody can see; a loopback endpoint counts connected and present viewers |
| 0054 host pauses capture while no viewer sees | Host `message_dispatch/mod.rs`, `session.rs`, `tile_loop/{mod,pause,run,h264_region}.rs`, `gpu_tail.rs` | CPU tile capture stops while the gateway reports no viewer that can see; in GPU mode the message becomes the worker's picture command |
| 0057 video hint follows the active tab and the worker frame size | Host `cdp_video.rs`, `cdp_video/{probe_stats,target_selection_tests,hint_retry_tests}.rs`, `gpu_video.rs`, `gpu_video_tests.rs`, `gpu_output.rs`, `gpu_tail.rs` | The probe follows the visible active tab with or without focus and stops scanning at it; GPU hints name the worker's frame size; opt-in `BPANE_VIDEO_STATS` lines and `BPANE_CDP_HINT_HOLD_MS` |
| 0058 viewer counts why video was dropped | Client `nal.ts`, `session-video-decoder-runtime.ts`, `session/bpane-session.ts` and their tests | `getVideoDropStats()`: NAL reassembly counts and dropped frames by reason |
| 0059 viewer reports its video counters | Protocol `types.rs`, `frame/control.rs`; gateway `transport/{video_report,ingress,egress,bitrate,negotiation,session_task,link_bench}.rs`, `transport.rs`; client `video-report.ts`, `protocol.ts`, `bpane-types.ts`, `session/bpane-session.ts`, `session-surface-runtime.ts`, `session-video-{decoder,display}-runtime.ts`, `render/video-presentation-stats.ts` and their tests | The viewer sends its video counters on the control channel; with `BPANE_VIDEO_STATS=1` the gateway logs them beside what it queued and what QUIC wrote, as `viewer video:` |
| 0060 page video counters in the probe | Host `cdp_video.rs`, `cdp_video/{page_video,probe_stats}.rs` | With `BPANE_VIDEO_STATS=1` a `page video:` line a minute: frames the page's video element counted, dropped and presented, against media time and clock time |
| 0061 viewer times its pings | Client `link-round-trip.ts`, `session-control-runtime.ts`, `session-runtime-factory.ts`, `session/bpane-session.ts`, `bpane-types.ts`, `bpane.ts` and their tests | `getLinkStats()`: round trip of the session's pings and how long an answer is overdue; option `pingIntervalMs` |

Patch names are descriptive; use the actual ordered filenames, not this table,
as the application manifest. The bundle sets the 0015 gateway API bind to loopback
and disables the unused CDP proxy; defaults stay compatible for other upstream
consumers. See [SECURITY.md](SECURITY.md) for the wrapper's trust boundaries.

## Contracts that must travel together

Do not arbitrarily cherry-pick cumulative patches because their concepts look
independent. Later patches refine earlier behavior and depend on its context.

- Host, gateway and client recovery are one contract. The gateway's full-snapshot
  request reuses `CacheMiss { frame_seq: 0, col: 65535, row: 65535, hash: 0 }`.
  An old host does not acquire these semantics just because the wire schema is
  unchanged. Ordinary zero hashes are also valid uncacheable repair metadata.
- A full refresh captures fresh pixels, discards pending pre-snapshot scroll
  copies and sends the grid/draw mode/offset plus every visible row, including
  offset edge coverage. Ordinary cache misses are coalesced into this recovery
  path. The client aborts the failed batch and dependent deltas until a complete
  new snapshot batch, with reconnect as a bounded fallback.
- Lost stateful broadcast commands cannot be safely skipped. Gateway lag closes
  that stream so reconnect requests a new snapshot; it must not silently resume
  later scroll/cache commands.
- Client video ownership from 0003 and backend retirement/repair from 0006 must
  agree. Clearing only a dirty bit is insufficient if a position hash suppresses
  an unchanged tile that still needs to replace a video overlay.
- 0010 keeps content-addressed L2 entries but invalidates both physically moved
  position tables for fractional-row copies. Use it with the residual and client
  integrity fixes, and 0012's later whole-row/static correction. The copy quantum
  defaults to 32; the browser wheel-step default was not changed to 32.
- 0011 aligns requested capture dimensions; 0013 separately checks actual X11
  geometry. Neither alone fixes every mismatch. In particular, libxcvt can name
  a 1360×768 mode while producing 1366 active pixels. The exact-mode helper is
  limited to the virtual DUMMY0 display, not a physical monitor timing override.
  The special case is present in the [libxcvt 0.1.2 source](https://www.x.org/releases/individual/lib/libxcvt-0.1.2.tar.xz),
  `lib/libxcvt.c`, lines 294–299.
- 0014 is backward-compatible opt-in client configuration, not a new remote
  Chromium DPR protocol. Fixed capture sizes remain fixed when local CSS density
  changes. The wrapper controls and their tests are separate tracked files.
- 0016 fixes cleanup after a CDP resize error, independently of the X11-mode
  verification in 0013. It restores only the state this operation temporarily
  changed; normal/minimized windows are not forced maximized. A failed bounds
  request or failed restoration still returns failure. This is not a retry,
  persistent window-state policy, or guarantee that a disconnected CDP peer can
  be restored. The protocol and native resolution acknowledgement are unchanged.
- 0017 resolves the visible page's window ID and prior state before mutation,
  then opens the browser-level `/json/version` WebSocket for window commands.
  Page hints and device emulation remain page-scoped. Browser connection failure
  aborts before normalization; a vanished window returns failure without
  retargeting another window. Keep 0016's restoration-on-error behavior. This
  protects tab closure during resize, not a Chromium-process crash or every
  asynchronous window-manager transition.
- 0018 preserves automatic hardware selection and the Canvas2D software policy.
  A canvas cannot change context type after WebGL creation, even after losing
  that context; all cursor/recording/video/resize consumers must receive the
  final drawable canvas. Real-browser failure injection validates context
  ownership and exact Fill/QOI/Zstd/cache/scroll pixels; it is not a GPU
  performance claim.
- 0019/0020 travel with the GPU wrapper, Mesa/shim image, private X11 sidecar and
  generation watcher. They do not enable GPU by themselves or weaken the exact
  virtual-root gate. Keep physical outputs rejected and CPU defaults unchanged.
  See [GPU configuration and qualification](GPU.md).
- 0021 is independent of GPU mode. A positional startup URL is additional to
  session restoration, so omit it when the bundle's `Default` profile has session
  records larger than Chromium's eight-byte header. Preferences, empty files and
  closed-tab-only records do not count. This is a conservative presence check,
  not validation or repair of Chromium's session format; Chromium still owns
  restoration. The header is two `int32_t` fields in Chromium's
  [session storage implementation](https://chromium.googlesource.com/chromium/src.git/+/34e2627ec26ed07f0398ede339e323c4b39d44fe/components/sessions/core/command_storage_backend.cc).
  Keep the check inside the restart loop and retain `--app=` behavior.
  Never close existing tabs or rewrite session files. A backport supporting named
  profiles must resolve its selected profile instead of assuming this bundle's
  single `Default` profile. Executable shell regressions and the disposable
  runtime's exact tab-list checks cover this wrapper contract.

The video wire format still has no ownership generation identifier. Immediate
re-entry into the same rectangle can admit an older in-flight frame within that
newly authorized region; the bounded retirement checks are not a new wire-level
ordering guarantee.

Patch 0022 is an independent, test-only correction, not a rendering or runtime
change. The inherited retry unit test could spend its entire 100 ms wall-clock
budget descheduled on a loaded CI runner. Its async sleep and deadline now use
Tokio's clock; unit runtimes start paused and assert exact virtual elapsed time,
attempt counts and the final failure cause. The existing `test-util` dev feature
is sufficient. Do not change only the test attribute: Tokio's paused clock does
not affect `std::time::Instant` ([Tokio 1.50 clock documentation](https://docs.rs/tokio/1.50.0/tokio/time/fn.pause.html)).
Real Compose callers retain real-time waits and the same timeout/retry settings.
No native regression is skipped and no CI timing budget is enlarged.

## Rebuild and verify from the pin

Patch 0029 corrects the experimental GPU-video cadence introduced in 0028.
The host accepts multiple bounded access units between complete tile batches;
geometry, framing, region revocation and incomplete-batch rejection remain.
Its private header version 2 requires the paired native display worker. Backport
with the three-slot lease policy, independently owned video Vulkan/codec worker,
atomic output serialization and revocation checks, not just removal of the host
one-frame gate. The existing viewer protocol and tile ACK/cache contracts stay
unchanged. See [GPU live testing](GPU_LIVE_TEST.md) for scope and qualification.

The separate [Chromium surface-damage experiment](../native/chromium-damage/README.md)
targets Chromium commit `4999cc1efed37c4d91dc4ce6ec4b0a50e2a9a8cb`, not the
BrowserPane pin below. Its patch, overlay and exact source digests must travel
together. It is default-off and not yet compiled/qualified in Chromium. Do not
add it to the BrowserPane ordered series or backport only the EGL call: retain
logical-damage, sequence/producer, transition and failure guards with their tests.
The Chromium experiment is independent of the ordered BrowserPane patch series.

Patch 0023 adds default-off sparse X11 readback with two-buffer history repair,
conservative unknown/resize/video/error fallback, and diagnostic-only copy/request
accounting. It retains the tile protocol and needs the prior capture/damage fixes.
Keep all native regional/SHM/GetImage and late-damage regressions, not just the
flag. See [damage and human-scroll qualification](DAMAGE_SCROLL_EXPERIMENT.md).

Patch 0024 retains viewer pointer ownership until release, including outside-canvas
release, cancellation, capture loss and teardown. It is independent of regional
readback and changes no wire messages or wheel/grid policy. Retain its seven
pointer regressions and the native-thumb outside-release oracle when backporting.

Patch 0025 makes classifier hashing demand/region-aware behind an independent
default-off flag and reports exact damage/readback admission decisions. It depends
on 0023's verified regional-frame/history contract, not just raw damage hints.
Retain the differential hash and full classifier-lifecycle regressions.
Patch 0026 fixes dropped trailing pointer motion with a bounded latest-position
timer, preserving 0024's cancellation/release ownership. See
[damage-directed analysis](DAMAGE_DIRECTED_ANALYSIS.md) for scope and evidence.

```sh
npm ci
sh scripts/fetch-upstream.sh
node scripts/audit-upstream.ts
npm test
npm run test:client
npm run test:linux
```

The fetch refuses to replace an existing nonempty snapshot. Move your generated
tree aside deliberately before regenerating it; never discard local work to make
a test pass. The audit independently extracts the pinned commit into an owned
temporary directory, checks/applies every patch with strict whitespace checking,
and compares all generated source bytes. It does not trust a reverse-only patch
roundtrip. Set `BPANE_UPSTREAM_REPO=/absolute/path/to/a/local/git/checkout` to use
an existing object store read-only instead of fetching the public source again.

For a new patch, save exact pre-edit originals outside the worktree, change only
the selected source/tests, and create a new ordered patch with `a/`/`b/` paths.
New/deleted files require their Git mode metadata; `/dev/null` must never become
an actual path. Run the pristine audit, affected unit/native tests and real pixel
regressions. Update this map and explain dependencies. Do not hand-edit old
patches to hide a newer correction or commit generated `upstream/`.

See [OPTIMIZATIONS.md](OPTIMIZATIONS.md) for bounded historical measurements and
[CONTRIBUTING.md](../CONTRIBUTING.md) for current test commands. Performance
benchmarks are opt-in diagnostics; CI correctness must not rely on Pi-specific
timing thresholds or credentials.
