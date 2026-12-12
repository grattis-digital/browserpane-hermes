# Remoting architecture: what the browser knows, what to send, where to work

Status: design study. Nothing here is implemented in the product, and nothing here
changes a default. It answers the user's challenge that remote-display systems of
fifteen years ago did more with weaker hardware, by looking at the shape of the
whole pipeline rather than at one stage. Five stage-level efforts (viewer,
transport, encoding, change detection, browser configuration) run beside it; where
a finding belongs to one of them it is named, not implemented here.

Three kinds of evidence are kept apart throughout:

- **Pi** numbers come from [the GPU lab plan](BPH_00009_GPU_LAB_PLAN.md) and the
  documents it cites: one Raspberry Pi 4, a wired LAN, a fast viewer, few runs.
- **Local** numbers were measured for this study in a disposable container of the
  repository's ARM64 browser image on an Apple-silicon laptop, with Chromium
  156 software-rendered as in CPU mode (the Pi runs Chromium 152). They show what
  a stock Chromium exposes and relative costs; absolute CPU numbers do not
  transfer to a Pi, and other workloads shared the laptop. Method:
  [appendix](#appendix-local-probes).
- **Sources** are protocol specifications, papers and source code of other
  systems. They show what worked elsewhere, not what will work here.

An idea without one of these behind it is labelled an idea.

## 1. The system as built

### Both pipelines, from the code

| Stage | CPU mode (default) | GPU mode (lab) |
| --- | --- | --- |
| Render | Chromium with `--disable-gpu --disable-gpu-compositing`; software raster and compositing on the four A72 cores; presents into a dummy Xorg | ANGLE GLES on V3D; presents the whole window on every swap into the custom DDX (`native/gpu-dummy`) |
| Know what changed | XDamage on the root. The software compositor presents partial rectangles, so damage is real: a 24×24 change arrives as 24×24 ([damage readback](DAMAGE_SCROLL_EXPERIMENT.md)) | Nothing. Every frame is a full-window swap ([native damage](NATIVE_DAMAGE_METADATA.md)), so the worker compares every tile of every frame |
| Capture | Full SHM readback of the root each admitted frame (regional readback is opt-in, `0023`) | Frame lease (DMA-BUF) imported into Vulkan; no CPU pixel access |
| Page hints | `cdp_video.rs`: a 17 KB script evaluated in the page's **main world** every 80 ms over CDP returns scroll position and delta, a playing video's rectangle and the focused editable's rectangle; after a quiet period it **scrolls the page** to a 32 px multiple, and it **pauses page videos** while the user scrolls (both on by default) | Same host task; the worker uses the video hint |
| Find motion | Sampled-column scroll search with a confidence vote, CDP delta as a hint, exact residual repair | `tail-motion`: 256 samples at 129 offsets, vote, then exact compare at the chosen offset |
| Encode | Per 64×64 tile: skip if unchanged at position, `CacheHit` by unkeyed 64-bit xxh3 content hash (8192-entry LRU, mirrored in the viewer), `Fill` if uniform, else **zstd level 1 of raw RGBA** (`BPANE_TILE_CODEC=zstd` in `runtime/host-runtime.env`; QOI only near a focused editable); every tile independently decodable | The same command set produced on the GPU: compare, classify, fingerprint, history lookup, QOI, pack (`native/vulkan-lease/src/tail`) |
| Video region | ffmpeg **libx264 `ultrafast` on the CPU**, 12 Mbit/s, for a hinted playing `<video>` | V4L2 hardware H.264 (bcm2835-codec), 30 fps cap, NV12 converted on V3D |
| Flow control | None between viewer and host: the host emits whenever there is damage, up to its capture rates (`BPANE_TILE_FRAME_INTERVAL_MS` for tiles, `BPANE_FPS` for video); the gateway's per-viewer lane (2048 messages, 16 MiB) overflows into **closing the viewer**, which reconnects for a full snapshot (`transport/egress.rs`) | Viewer acknowledges each batch; one or two batches in flight; the worker captures again only when allowed |
| Viewer | WebGL2 compositor (Canvas2D fallback), in-memory tile cache (8192 tiles, 128 MB, lost on reconnect), scroll copy, WebCodecs H.264 for the video region, client-side cursor shape and position, optional client-side Smart 2× upscaling | Same |

What crosses the wire is a tile command stream on one reliable QUIC stream per
viewer (`GridConfig`, `Fill` 9 B, `CacheHit` 13 B, `Qoi`/`Zstd` 17 B plus payload,
`ScrollCopy` 11 B with a region that always starts at x = 0, `GridOffset`,
`TileDrawMode`, `VideoRegion`, `BatchEnd`) plus H.264 in datagrams, cursor
messages and input in the other direction. It is a framebuffer-differencing
protocol of the VNC family with a content cache, a scroll command and a video
side channel. It carries no knowledge of what the pixels are.

### Where the time and bytes go

| What the user does | Measured (Pi unless marked) | Where it goes |
| --- | --- | --- |
| Types, hovers | 279 tile-command bytes per input; key to readable pixel p50 33–55 ms at 1280×720 (CPU), 38–61 ms (GPU) | Capture cadence, encode, one ACK round trip (GPU); bytes are irrelevant |
| Scrolls | 20–26 batches/s at 1280×720; p50 53–110 ms key to pixel across modes and sizes | Motion search and exposed strips; tile-aligned scrolls do better than others |
| Opens an image page | Page done after about 0.3 s; viewer has it after 0.35–0.5 s (CPU), 0.55–0.6 s (GPU); 1.2–1.3 MB at 1280×720, 2.4–2.6 MB at 1920×1080; cutting bytes tenfold did not change the time on the LAN | Encode passes over intermediate frames, the GPU program cache the first time; not the wire, on a LAN |
| Comes back to a page | CPU mode 63–105 KB (270 cache hits), GPU mode re-sends unless the opt-in history is on | Cache scope |
| Animation, canvas, repaint | 6–22 batches/s; every frame 0.3–1 MB of lossless tiles, 4–16 MB/s; CPU mode uses 1.8–3.3 cores in the browser container | Lossless encoding of photographic and moving content; in GPU mode a dense pass costs 28 ms (1280×720) or 61 ms (1920×1080) of V3D time that Chromium also needs |
| Watches a video | GPU mode, real session: Chromium presented 12–21 frames/s on a fully loaded CPU; about 19 batches/s of 28 KB around the player | Chromium's **software decode** of the site's stream, then our capture and re-encode of the decoded pixels |

Local, one 1280×633 viewport of a synthetic front page (sticky header, dense
article text, 12 photographs), per frame:

| Encoding | Bytes | Single-core time, local |
| --- | ---: | ---: |
| zstd level 1 per tile (CPU mode today) | 423–594 KB | 6.7–7.4 ms |
| QOI per tile (GPU mode today, here on the CPU) | 366–443 KB | 3.8–4.7 ms |
| of which text tiles (106–174 of 200), QOI | 232–270 KB | |
| of which photo tiles (17–33 of 200), QOI | 93–209 KB | |
| Photo tiles only, one JPEG q85 region | 24–35 KB | 1.0–1.1 ms |
| Whole viewport, x264 `ultrafast` intra, CRF 23 | 87–132 KB | |
| One zstd context for all tiles of the batch instead of one per tile | −16 % on one frame, ±5 % on two | |

Two consequences shape everything below. On a LAN the wire is not the limit:
what the user waits for is Pi work (Chromium itself, comparison, encoding) and
round trips. Off a LAN the wire is the limit at once: 1.2–2.6 MB per image page
is 2–4 s at 5 Mbit/s, and 4–16 MB/s of sustained change cannot be carried at all
by a home uplink, for which CPU mode has no answer but disconnecting the viewer.

### Constraints: real or habit

| Constraint | Verdict | Why it matters |
| --- | --- | --- |
| One persistent Chromium shared with the agent over MCP | Real | Anything that changes layout, scroll position, focus or media state changes the agent's page too. The agent never sees the viewer stream, so lossy transport cannot affect it |
| A Pi 4: four A72 cores, a slow V3D shared with Chromium, one hardware H.264 encoder (1080p30 class) | Real | The encoder is a separate block that is idle most of the time |
| Viewer: a fast machine with WebTransport, WebCodecs, WebGL2/WebGPU, WASM | Real, and under-used | It decodes and draws; it predicts nothing, remembers nothing across reconnects and composites only one lossy layer |
| Lossless text at rest | Real (the user's expectation) | |
| Lossless everything, always, including photographs and content in motion | Habit | Every strong system below relaxes this for transient or photographic content and restores lossless at rest |
| Stock Chromium | Strong preference | A Chromium patch for damage exists as source only; the full build was stopped at the user's request ([chromium-damage](../native/chromium-damage/README.md)). Pi builds follow the distribution's security updates |
| Sandbox on, no new listener, the viewer only draws pixels | Real | Anything that ships structure, commands or DOM to the viewer moves the trust boundary; see each direction |
| Compare whole frames to find change | Real in GPU mode on X11 GL without a Chromium change; not in CPU mode | |
| A fixed 64 px grid, page scroll snapped to it, videos paused while scrolling | Habit | The snap and the pause change the shared page for the encoder's benefit |
| Polling page state every 80 ms in the main world | Habit | A push from an isolated world is possible and cheaper; see section 3 |
| Producing frames regardless of delivery (CPU mode) | Habit | RDP's frame acknowledgement, TigerVNC's congestion window and VNC's pull model exist for this |
| A cache that dies with the connection | Habit | RDP has kept a persistent client bitmap cache since its early versions |
| Re-encoding a site's video after decoding it on the Pi | Habit | Multimedia redirection in RDP and Citrix sends the original stream |

## 2. What the strong systems did, and what transfers

Read from specifications, papers and source code (links below the table); vendor
documents are marked as claims. "Here" says whether this project already has the
idea, could add it cheaply, or cannot, and where it lands in section 4.

| System | What made it work on weak hardware or slow links | Here |
| --- | --- | --- |
| RDP, drawing-order generation ([MS-RDPEGDI][egdi], [MS-RDPBCGR][bcgr]) | GDI drawing orders with field-level delta coding; text as glyph indices into ten client glyph caches plus a fragment cache for repeated strings; client bitmap caches whose 64-bit keys are "derived from a cryptographic hash", kept on disk across sessions, offered back at connect, and filled only on a bitmap's second use (the waiting list) | Orders and glyph indices: **cannot**, Chromium gives us no draw calls (section 3). Content cache: **have**, per connection and unkeyed. Persistent, keyed, offered cache: **D6**. Cache on second use: cheap, untested (encoding effort) |
| RDP graphics pipeline ([MS-RDPEGFX][egfx]) | Solid fill, surface-to-surface copy and cache-to-surface on 64×64 tiles; a cache import offer of fewer than 5,462 entries at connect; a frame acknowledgement carrying the client's queue depth, which servers use to stop encoding ([gnome-remote-desktop][grd] allows about RTT × refresh rate + 2 frames in flight); RemoteFX progressive tiles refined by later upgrade passes; H.264 regions with per-rectangle quality and a "will be refined" bit; [AVC444][avc444], two 4:2:0 streams that together give 4:4:4 text from 4:2:0 hardware; [ClearCodec][clear]'s glyph mode, small bitmaps stored by index and redrawn without payload | Fill, copy, cache reference: **have**, on the same grid. Frame acknowledgement: **have in GPU mode** only: **D1**. Import offer: **D6**. Progressive refinement: **D4**. AVC444: possible on the Pi's 4:2:0 encoder only at twice the encoder load, and still not lossless: not now. Glyph mode: section 5 |
| NX ([NoMachine's compression paper][nx]) | Per-message caches indexed by MD5 in which each side manages its peer's cache, so a hit needs no round trip; caches saved to disk and checksummed at reconnect; large images split and streamed only when nothing smaller is waiting; a small constant amount of data in flight (2 KB on a modem) instead of a full TCP window, which made a click visible after about 1 s instead of 20 s | Encoder-managed cache: **have**. Persistent: **D6**. Large after small: **D3**. Small in-flight window: **D1**. The X message caches themselves: **cannot**, Chromium gives us pixels, not an X command stream |
| X11 and LBX ([Packard and Gettys][x11]) | The negative lesson: a command protocol is slow over latency because of synchronous round trips (Nautilus waited for 132 replies at start); LBX "looks to have been a bad idea"; image transport dominates bandwidth | Our stream has no per-frame round trip in CPU mode and one acknowledgement window in GPU mode. Command remoting is not low-latency by itself |
| THINC ([SOSP paper][thinc]) | Five commands (RAW, COPY, SFILL, PFILL, BITMAP) from a virtual display driver; per-region queues in which overwritten updates are evicted before they are sent; shortest-remaining-size-first delivery with a real-time queue for updates near the last input; server push with non-blocking partial flushes. Web pages loaded up to 4.8 times faster than in other thin clients over a 66 ms WAN | COPY and SFILL: **have** (`ScrollCopy`, `Fill`). BITMAP text: **cannot** without draw calls. Eviction of stale updates: missing in CPU mode: **D1**. Shortest first, input first: **D3**. The paper measured client pull halving VNC's video quality on the WAN, so D1 is a credit window, not a request per frame |
| SPICE ([spice-server][spice]) | A command tree from the guest driver that drops commands hidden by later ones; per-image compressor choice (QUIC for photographic images, LZ or GLZ for synthetic ones, JPEG q85 only on slow links); video detection (same box, at least 20 updates each within 1/5 s, at least 20 % of them photographic) encoded lossy while everything else stays lossless, with a lossless upgrade when the stream ends. Its documentation warns that text can be misclassified as video | Command tree: **cannot**. Per-tile classification: cheap: **D4**. Stream plus lossless exit: **have** for a declared `<video>`; for undeclared motion in GPU mode: **D5**. Cross-image dictionary (GLZ): measured small (section 5) |
| Citrix Thinwire ([graphics][citrix], [selective encoder][citrix-sel]; vendor documents) | Region classes: text, simple images and solid colours lossless; photographs adaptive JPEG; a video codec only where the screen moves; "build to lossless" when activity stops. An older mode that also compressed *text* harder on slow links and sharpened it later is no longer on by default | **D4** for photographs and **D5** for motion; text stays lossless, as Citrix's own default ended up doing |
| VNC: RFB, Hextile, ZRLE, Tight ([RFC 6143][rfb], [community RFB specification][rfbproto]) | CopyRect; 16×16 or 64×64 tiles with solid, palette and run-length sub-encodings; Tight's gradient filter and JPEG for photographs; client pull, so a slow client simply receives fewer, coalesced updates; continuous updates with fences as the push alternative | The same family: copy, fill, per-tile codec: **have**. Coalescing for a slow viewer: **D1**. One zlib stream per connection (ZRLE): measured small (section 5) |
| TigerVNC, TurboVNC, KasmVNC ([TigerVNC congestion][tvnc-cong], [TigerVNC encoder][tvnc-enc], [TurboVNC][turbovnc], [KasmVNC][kasm]) | TigerVNC: a latency-based congestion window from fence pings (16 KiB initial, 4 KiB to 4 MiB) and no update while it is full; lossless refresh of lossy regions unchanged for 50 ms, within a byte budget, in random order, with copies moving the lossy region along. TurboVNC: libjpeg-turbo, and automatic lossless refresh limited to eligible regions, so that a blinking cursor cannot postpone it forever. KasmVNC: video mode when at least 45 % of the screen has changed for 5 s, left after 3 s; QOI lossless with a WASM decoder | Congestion window: **D1**, the concrete model. Refresh rules: **D4**. Video-mode thresholds: reference points for **D5**. QOI: **have** |
| Chrome Remote Desktop and libwebrtc ([encoder wrapper][crd], [cadence adapter][zerohz]) | Encode only damaged blocks (an active map); after a change keep re-encoding the still frame until the quantizer reaches its floor ("top-off"); when a change is larger than 300,000 px and would not fit one frame interval at the current rate, send it coarsest and let top-off refine it; a 4:4:4 "lossless colour" profile; repeat still frames only until quality converges, then once a second | Damage-driven encoding: **have** (unchanged tiles are skipped). The big-frame rule is the right trigger for **D4**: lossy first only when the lossless batch cannot be delivered in time, so a LAN keeps lossless. The Pi's encoder takes 4:2:0 (NV12) input here |
| xpra ([encodings][xpra], [scroll detection][xpra-motion], [refresh][xpra-refresh]) | Scroll detection by per-row xxh3 hashes, up to 20 scrolled zones per window, with the remaining rows sent at raised quality; a video sub-region scored from 5 s of damage events; automatic lossless refresh after 0.15 s by default (at least 50 ms), postponed by further damage; speed and quality tuned from client backlog, latency and bandwidth | Scroll: **have**, one zone starting at x = 0; several zones need a wire change (**D2**). Video sub-region from damage statistics: cheap in CPU mode (XDamage), from the tile compare in GPU mode (**D5**). Refresh: **D4**. Backlog-driven tuning: **D1** with **D4** |
| Guacamole ([display worker][guac], [copy search][guac-search], [protocol][guac-proto]) | 64×64 cells; single-colour images rewritten as fills; copies found at any offset through a sliding 64×64 hash of the previous frame in a 65,536-bucket index; rectangles merged by a byte-cost model; WebP or JPEG for regions updated three or more times a second, with quality falling from 90 to 30 as client lag rises from 20 to 80 ms; a `sync` acknowledgement per frame. No lossless refinement was found in the code | Fills and per-frame acknowledgement: **have** (the latter in GPU mode). Copies at any offset (horizontal carousels, moved elements): an idea for the change-detection effort. Lossy without refinement: not acceptable here |
| Parsec, Sunshine and Moonlight ([Parsec][parsec], [Sunshine][sunshine], [Moonlight pacer][moonlight]) | Frames never leave GPU memory between capture and the hardware encoder; hardware encode and decode only; late frames are dropped, not buffered (Moonlight queues at most three, aiming at one); forward error correction on UDP (Sunshine's default 20 %) | GPU mode: frame leases into Vulkan and the V4L2 encoder: **have in part**. CPU mode copies every frame. Dropping instead of buffering: **D1**. Whole-screen lossy video contradicts lossless at rest |
| Selkies, Neko ([pixelflux][selkies], [Neko][neko]) | Selkies: changed stripes as JPEG q75, repainted at q90 after 15 still frames, or H.264 at CRF 25 with a CRF 18 repaint; Neko: WebRTC video at fixed bit rates | Whole-screen lossy by design; only the repaint timing informs **D4** |
| Cloudflare Network Vector Rendering ([announcement][nvr], [canvas remoting][nvr-canvas]; vendor claims) | Skia draw commands intercepted in a modified remote Chromium, tokenised, compressed and replayed by Skia compiled to WASM in the user's browser; 2D canvas commands are now remoted as well (vendor: ten times less bandwidth for one office application) | **Cannot** on a stock Chromium (section 3): rewrite-class. No published threat model was found for the WASM interpreter that parses attacker-influenced command streams |
| DOM mirroring, Menlo's "Smart DOM" ([vendor blog][menlo]; vendor claims) | Mirror the DOM without scripts, or convert the compositor's display lists into a DOM on the endpoint; scrolling and CSS animations then run locally | **Cannot**: section 5 |
| Chromium itself ([how cc works][howcc], [paint-op reader][paintop], [Blimp][blimp]) | Paint operations are serialised for out-of-process raster, with a hardened mode because the GPU process treats them as untrusted; it is an in-tree IPC format without a stability promise. Blimp, a remote-compositor experiment that shipped paint and layer updates to a client, was in the tree around release 57 and was later removed | Shipping paint operations means following an internal format across every Chromium update: **rewrite-class** |

[egdi]: https://learn.microsoft.com/en-us/openspecs/windows_protocols/ms-rdpegdi/2bf92588-42bd-4527-8b3e-b90c56e292d2
[bcgr]: https://learn.microsoft.com/en-us/openspecs/windows_protocols/ms-rdpbcgr/2da3e165-d1ba-4b65-8909-7a0f7f858d69
[egfx]: https://learn.microsoft.com/en-us/openspecs/windows_protocols/ms-rdpegfx/5229ee1e-1cb4-4178-9739-a36f1258b685
[grd]: https://gitlab.gnome.org/GNOME/gnome-remote-desktop
[avc444]: https://learn.microsoft.com/en-us/openspecs/windows_protocols/ms-rdpegfx/844018a5-d717-4bc9-bddb-8b4d6be5dd3f
[clear]: https://learn.microsoft.com/en-us/openspecs/windows_protocols/ms-rdpegfx/6fa49bae-192f-4e25-888a-7cacfae303cf
[nx]: https://ftp.etersoft.ru/pub/Etersoft/OFFICE@Etersoft/distr/NoMachine%20NX/doc/NX-XProtocolCompression.pdf
[x11]: https://keithp.com/~keithp/talks/usenix2003/html/net.html
[thinc]: https://www.cs.columbia.edu/~nieh/pubs/sosp2005_fordist.pdf
[spice]: https://sources.debian.org/data/main/s/spice/0.16.0-3/server/video-stream.cpp
[citrix]: https://docs.citrix.com/en-us/citrix-virtual-apps-desktops/2411/graphics/thinwire.html
[citrix-sel]: https://docs.citrix.com/en-us/citrix-virtual-apps-desktops/2507-ltsr/graphics/thinwire/thinwire-selective-encoder
[rfb]: https://www.rfc-editor.org/rfc/rfc6143.html
[rfbproto]: https://github.com/rfbproto/rfbproto/blob/master/rfbproto.rst
[tvnc-cong]: https://github.com/TigerVNC/tigervnc/blob/master/common/rfb/Congestion.cxx
[tvnc-enc]: https://github.com/TigerVNC/tigervnc/blob/master/common/rfb/EncodeManager.cxx
[turbovnc]: https://cdn.jsdelivr.net/gh/TurboVNC/turbovnc@master/doc/index.html
[kasm]: https://docs.kasmvnc.com/docs/latest/configuration/
[crd]: https://github.com/chromium/chromium/blob/main/remoting/protocol/webrtc_video_encoder_wrapper.cc
[zerohz]: https://webrtc.googlesource.com/src/+/main/video/frame_cadence_adapter.cc
[xpra]: https://github.com/Xpra-org/xpra/blob/master/docs/Usage/Encodings.md
[xpra-motion]: https://github.com/Xpra-org/xpra/blob/master/xpra/server/window/motion.pyx
[xpra-refresh]: https://github.com/Xpra-org/xpra/blob/master/xpra/server/window/refresh.py
[guac]: https://github.com/apache/guacamole-server/blob/main/src/libguac/display-worker.c
[guac-search]: https://github.com/apache/guacamole-server/blob/main/src/libguac/display-plan-search.c
[guac-proto]: https://guacamole.apache.org/doc/gug/protocol-reference.html
[parsec]: https://parsec.app/blog/description-of-parsec-technology-b2738dcc3842
[sunshine]: https://docs.lizardbyte.dev/projects/sunshine/latest/md_docs_2configuration.html
[moonlight]: https://github.com/moonlight-stream/moonlight-qt/blob/master/app/streaming/video/ffmpeg-renderers/pacer/pacer.cpp
[selkies]: https://github.com/linuxserver/pixelflux
[neko]: https://neko.m1k1o.net/docs/v3/configuration/capture
[nvr]: https://blog.cloudflare.com/cloudflare-and-remote-browser-isolation/
[nvr-canvas]: https://developers.cloudflare.com/cloudflare-one/remote-browser-isolation/canvas-remoting/
[menlo]: https://www.menlosecurity.com/blog/the-mobile-isolation-era-begins
[howcc]: https://chromium.googlesource.com/chromium/src/+/main/docs/how_cc_works.md
[paintop]: https://chromium.googlesource.com/chromium/src/+/main/cc/paint/paint_op_reader.h
[blimp]: https://chromium.googlesource.com/chromium/src/+/refs/tags/57.0.2987.120/cc/blimp/

What the table says:

- The systems that ran on the weakest hardware (RDP's drawing orders, NX, THINC,
  SPICE) got their compactness from drawing commands taken from a display driver.
  A stock Chromium offers no such point (section 3); the nearest equivalents are a
  Chromium fork or a vendor product built on one.
- Every pixel-based system that keeps lossless at rest (Thinwire, TigerVNC,
  TurboVNC, xpra, SPICE, Chrome Remote Desktop) still sends photographs or motion
  lossy first, refreshes them within a deadline or budget, and tracks lossy regions
  through copies. None sends everything lossless while it moves: D4 and D5.
- All of them stop producing when the client falls behind: RDP's frame
  acknowledgement, TigerVNC's congestion window, Guacamole's `sync`, NX's small
  in-flight window, VNC's pull. CPU mode here does not: D1.
- RDP's caches were persistent and keyed by a cryptographic hash from early on;
  ours is neither: D6.

## 3. What a stock Chromium tells us, measured

The question for every "let the browser tell us" idea is whether a stock Chromium
delivers the information live, per frame, at a cost a Pi can carry. Local probe of
Chromium 156, software compositing as in CPU mode, synthetic front page with a
sticky header, a transform-animated ticker, a spinner, a canvas animated by
`requestAnimationFrame` and a nested scroller; three repeats unless noted.

| Channel | Live? | What it carries | Cost, local | Verdict |
| --- | --- | --- | --- | --- |
| `LayerTree` events | Per main-thread commit only: one 2.5–2.9 KB message per commit (60/s while the canvas animates), on the wheel and on DOM changes | Layer geometry and compositing reasons. **`layerPainted` never fired** (in every run; also not on the Pi with GPU rendering). No contents, no paint rectangles | Within noise | Geometry only; no damage, no content |
| `LayerTree.snapshotCommandLog` | On request | A JSON summary of a layer's paint operations (root layer: 172 operations, 32 KB) **without glyph IDs, fonts or image data**; not replayable | 12 ms for the root layer; `replaySnapshot` to a PNG: 270 ms and 3.2 MB for the 1265×11728 root layer | Diagnostic only |
| Tracing (`viz`, `devtools.timeline`, `...timeline.picture`) | **No**: 0 events delivered before `Tracing.end` in all 9 runs; everything arrived after it | Per-frame root damage rectangle (`DirectRenderer::DrawFrame`), paint events, serialized layer pictures of 2–3 MB each | Within noise for `viz`; 6–8 MB of trace per run | After-the-fact only; cannot drive a live encoder |
| `Page.startScreencast` | Yes, 60 frames/s while animating; each frame carries the root scroll offset | A JPEG or PNG of the page area | JPEG q80: 8–11 MB/s and +0.6 to +1.0 core while animating; PNG: 16–26 MB/s and +1.2 cores; a 16 px screencast for its metadata alone: +0.1 to +0.2 core | A second full readback inside Chromium; not on a Pi |
| `DOMSnapshot.captureSnapshot` | On request | DOM, layout rectangles, ten computed styles, paint order | 649 KB of JSON for 391 nodes, 27 ms; images and fonts not included | Larger than the pixels of the same viewport (286–385 KB as PNG) |
| `Animation` domain | Yes, push | Start of every CSS/Web animation with its node (2 of 2); not `requestAnimationFrame`-driven canvas | Within noise | Useful hint for moving regions |
| An isolated-world script with a CDP binding (what an extension content script is) | **Yes, push** | Scroll events of the root and of nested scrollers with element identity and position; performance entries (paint, largest contentful paint, layout shift, long animation frames); readiness | Within noise. Scroll event 0.9–5.4 ms after the compositor frame that shows it (p50 2.8–3.4 ms; 45 of 45 wheel steps matched in two probes); wheel dispatch to delivered hint p50 23–28 ms, 2–3 ms after the frame | The live channel a stock Chromium offers |
| The host's current main-world poll | Every 80 ms | Scroll delta, video and editable rectangles | 0.2 ms in the page, 2.2 ms round trip (local); state up to 80 ms old | **Spoofable**: the page replaced `__bpaneVideoCtl` and the next poll reported a scroll delta of 999999 |

The binding was invisible to the page (`typeof` returned `undefined` in the main
world). Both the push hint and the poll run on the page's main thread, so on a
loaded Pi either can be late; the push is never later than the poll and needs no
round trip.

Conclusions: a stock Chromium will not stream paint commands, layer contents or
damage rectangles to us. It will push, at no measurable cost, *semantic* events:
which element scrolled and by how much, which elements animate, where images,
videos and canvases are, and how far a page load has progressed. Exact damage
in GPU mode needs a Chromium change; CPU mode already has it from X11.

## 4. Directions, ranked

Ranked by what the user would feel against cost and risk. Every estimate shows its
arithmetic; "Pi" and "local" mark where the inputs come from.

### D1. A credit window: send the newest state when the viewer can take it

**Idea.** Make CPU mode deliver like GPU mode already does, and like RDP's frame
acknowledgement and TigerVNC's congestion window: the host sends a batch only while
the viewer has credit, keeps accumulating damage meanwhile, and the next batch
carries the newest pixels of everything that changed (latest wins, THINC's eviction
of overwritten updates). Tiles that are stale before they leave are never encoded.
Generalise the GPU path's acknowledgement (`0039`) to a credit window measured in
batches and bytes; replace "close the viewer when its lane is full" with "stop
producing". It is not VNC's request per update, which costs a round trip per frame.

**What the user would feel.** Nothing on the wired LAN at moderate load. On any
slower link: no reconnect storms, no full snapshots in the middle of a page, input
echo that stays at one round trip plus its own bytes, and animations that degrade
to a lower frame rate instead of freezing.

**Estimate.** At 5 Mbit/s (0.6 MB/s): a heavy page producing 4–16 MB/s (Pi) fills the
lane's 16 MiB in 16.8 / (16 − 0.6) ≈ 1.1 s to 16.8 / (4 − 0.6) ≈ 4.9 s, and its 2048
messages (eight or nine full 1280×720 batches, one message per tile) possibly
sooner; then the viewer is closed and must receive a snapshot of 0.4–0.6 MB (local,
one viewport) ≈ 0.7–1 s before anything moves again, and the cycle repeats. With
credits, the same link shows 0.6 / (0.3 to 1 MB per frame) ≈ 0.6–2 full frames per
second of the newest state, and a keystroke's 279 B waits for at most the frame in
flight. On the LAN, a window of two
batches over a 20–65 ms acknowledgement (Pi) caps the rate at 30–100 batches/s, above
the measured 6–26. gnome-remote-desktop's rule (RTT × refresh rate + 2, at least 2)
would allow 60 × 0.020 + 2 ≈ 3 to 60 × 0.065 + 2 ≈ 6 batches in flight at 60 Hz;
a byte limit matters more than the count on slow links, where one batch can be
0.3–1 MB.

**Cost.** Host emitter scheduling and the viewer acknowledgement in a new ordered
patch pair; gateway policy for the overflow case. The tile protocol is unchanged.
Overlaps the transport effort.

**Risks.** Losslessness: none; nothing is dropped, only superseded before encoding.
Security: none new. Shared session: none. A slow viewer slows only its own stream;
the agent and other viewers are unaffected (with several viewers the host needs a
per-viewer dirty set or the slowest viewer's pace; this bundle has one owner viewer).

**Smallest experiment.** Locally, put a rate limit between the gateway and a test
viewer (a userspace UDP relay on the loopback bridge suffices; no host change) at 2,
5 and 20 Mbit/s and count viewer closes, snapshot bytes and key-to-pixel time on the
pilot's heavy and page workloads, before and after. Kill it if no closes occur at
5 Mbit/s.

### D2. Let the page tell us what moved: push hints from an isolated world

**Idea.** Replace the 80 ms main-world poll with a script in an isolated world (the
host injects it with `Page.addScriptToEvaluateOnNewDocument` and a `worldName`, or the
already-loaded BrowserPane extension carries it as a content script) that pushes, via
a binding the page cannot see:

- every scroll of the root or of a nested scroller: element rectangle in screen
  pixels, old and new offset, and the time;
- rectangles of `img`, `video`, `canvas` and CSS-animated elements (the `Animation`
  domain reports the latter);
- load milestones: navigation start, first contentful paint, largest contentful
  paint, document complete, and quiet after load.

The host keeps verifying every hint against pixels; a hint only proposes. Pixel-only
routes to the same result exist: per-row hashes find several scrolled zones at once
(xpra, up to 20) and a hash index of the previous frame's 64×64 windows finds moves
at any offset (Guacamole). Both cost Pi work on every frame that the hint avoids,
and both need the same multi-zone copy on the wire.

**What the user would feel.** Scrolls that become a copy plus a strip with certainty,
also inside nested scrollers and under sticky headers, where today's vote can fall
back to a repaint. It is the precondition for dropping the 32 px snap (the page
jumping after the user stops scrolling) and the enabler for D3, D4 and D7.

**Estimate.** Hint age: today 0–80 ms plus a 2 ms round trip (local); pushed, 1–5 ms
after the frame that shows the scroll (local, idle page). Work: in GPU mode a frame
pair with a scroll costs 9.4 ms against 5.3 ms unchanged at 1280×720 and 17 against
10.5 ms at 1920×1080 with the `lean` stages (Pi); a certain offset lets the worker skip
the 129-offset vote and compare at one offset, saving part of that 4–6.5 ms per scrolled
frame (how much of it is the vote is not attributed). Nested scrollers need a
`ScrollCopy` with a left edge, a versioned wire change. The poll itself is cheap
(0.2 ms of page time per evaluation, local), so the gain is age and certainty, not CPU.

**Cost.** One host patch (the hint task in `cdp_video.rs`): inject, bind, parse,
bound and rate-limit; the scroll resolver consumes a scroller rectangle. A later
protocol version for nested copies. The viewer is unchanged until then.

**Risks.** Losslessness: none while verification stays. Security: an improvement.
Today the page can overwrite the main-world state the poll reads (shown above); an
isolated world and a binding are invisible to the page, and the payload is parsed as
untrusted data with fixed bounds (the page still controls what it scrolls and
renders, so hints remain proposals). Nothing new reaches the viewer. Shared session:
better than today: no main-world global, no 12.5 evaluations per second on the page's
thread, and dropping the snap and the scroll-pause stops the encoder from moving and
pausing the agent's page. Playwright uses isolated worlds of its own; names must not
collide.

**Smallest experiment.** Shadow mode: run the pushed hints beside the poll and the
pixel vote for a day of pilot workloads and log agreement (offset, region, age).
Adopt for scrolling if the pushed offset agrees with the exact copy at least as often
as the poll, with lower age, on the Pi under load.

### D3. Do not send frames nobody needs: load-aware scheduling, text first

**Idea.** During a navigation, the page paints several intermediate states (layout
before images, images decoding one by one). Hold encoding after a navigation until
the first contentful paint or until damage has been quiet for one or two frames,
with a hard deadline (100–150 ms) so a slow page still shows progress; within a batch,
send cheap tiles before expensive ones (THINC's shortest-first; NX streamed large
images only when nothing smaller was waiting), so text and fills arrive before
photographs, and tiles near the last input before everything else (THINC's
real-time queue). Milestones come from D2.

**What the user would feel.** Image pages that appear complete sooner and in one
step, instead of a sequence of partial states, particularly in GPU mode, where each
dense pass costs 28–61 ms of V3D time.

**Estimate.** Pi: the page is done after 0.3 s and the viewer has it after 0.55–0.6 s
in GPU mode; one dense pass is 28 ms at 1280×720 and the acknowledgement round trip
20–65 ms, so each intermediate frame that is encoded and acknowledged before the
final one costs about 50–90 ms of that gap. The page show sent 1.2–1.3 MB where one
settled viewport of a comparable page is 0.37–0.59 MB (local), which suggests, but
does not show, that half or more of the bytes are intermediate states. **Unmeasured**:
the number of batches between navigation and settle.

**Cost.** Host scheduling in both modes, driven by D2's milestones; no wire change.

**Risks.** Losslessness: none. Holding too long hides progress on slow pages; the
deadline bounds it. Input echo must never be held (a key press bypasses the hold).

**Smallest experiment.** Count batches, bytes and their timestamps between the key and
the readable-pixel event in the pilot's existing page workload, from the logs the
pilot already keeps. If the final state is the first or second batch, kill D3.

### D4. Lossy first, lossless at rest, for photographs (opt-in)

**Idea.** Thinwire's "build to lossless", RemoteFX's progressive codec, TurboVNC's
lossless refresh and xpra's auto-refresh: photographic tiles go out first as a lossy
image, and the exact pixels follow once the region has been still for a short time
(or never, if it changed again first). Text and UI tiles stay lossless always.
Classify per tile by colour count (cheap, already computed by uniformity passes) and
by D2's image, video and canvas rectangles. Encode the lossy pass with libjpeg-turbo
on the CPU, or as an H.264 intra region on the hardware encoder in GPU mode. The
viewer draws the lossy tile into a separate layer and replaces it exactly when the
lossless tile arrives; lossy pixels never enter the content cache.

Three rules come from the systems in section 2. Trigger lossy-first only when the
batch's lossless bytes would not reach the viewer within one frame interval at the
measured delivery rate (Chrome Remote Desktop's big-frame rule), so a LAN stays
lossless and the opt-in costs nothing there. Keep a still timer per region, not one
idle timer for the screen, so a blinking caret cannot postpone the top-off forever
(TurboVNC's eligibility rule; TigerVNC refreshes regions still for 50 ms within a
byte budget, xpra after 0.15 s by default). Move the provisional mark with every
`ScrollCopy`, as TigerVNC moves its lossy region with a copy, or a scrolled
photograph stays lossy. Text stays lossless: Citrix's mode that also sent text lossy
first is no longer its default.

**What the user would feel.** On a slow link, image-heavy pages that become readable
in a fraction of the time and sharpen a moment later. On the LAN: very little,
because bytes are not what it waits for there (Pi measurement).

**Estimate.** Local, per 1280×633 viewport: photo tiles cost 93–209 KB as QOI and
146–297 KB as zstd, against 24–35 KB as one JPEG q85 region, 4–8.5 times less. The
whole first pass drops from 366–594 KB to 267–366 KB (text tiles unchanged), 20–45 %
on this text-heavy page and more on photo-heavy ones. At 5 Mbit/s (625 KB/s) that is
0.43–0.59 s instead of 0.59–0.95 s to a readable viewport; the top-off adds the photo
tiles' lossless bytes afterwards unless they change first. CPU: JPEG of the photo
region took 1.0–1.1 ms, zstd of the same tiles an estimated 0.6–1.7 ms (their share of
6.7–7.4 ms), so there is no CPU win in CPU mode. In GPU mode the photo tiles' QOI is
part of the 28–61 ms dense pass (Pi) and would move to the encoder block.

**Cost.** A new tile type and a viewer "provisional layer" (versioned wire change), a
top-off scheduler with a deadline in the host, classification. The largest of the
recommended items.

**Risks.** Losslessness: explicit and opt-in. The at-rest guarantee holds only if
top-off cannot starve: give it a deadline (for example 500 ms after the region stops
changing) and count it; a viewer screenshot taken before top-off is lossy. Security:
the viewer gains one decoder for a well-understood format, fed by the host. Shared
session: none; the agent does not use this stream.

**Smallest experiment.** Offline, on captured frame sequences of the pilot's page and
gallery workloads: bytes and time to readable at 2, 5 and 20 Mbit/s for lossless,
lossy-first and lossy-first plus top-off. Then a viewer-only prototype of the
provisional layer, checked by the existing pixel oracle after top-off.

### D5. Motion mode on the hardware encoder for sustained full-viewport change (GPU mode)

**Idea.** Already item 6 of the lab plan; this section adds the budget and the
decision rule. When most tiles have changed for several consecutive frames and no
editable has focus, carry the changing rectangle through the V4L2 encoder instead
of the tile tail, and repair losslessly when it settles (the video exit repair
exists). Scrolling stays on the tile path, which already handles it well. Reference
points for the entry rule: KasmVNC enters video mode when at least 45 % of the
screen has changed for 5 s and leaves after 3 s; SPICE starts a stream after 20
updates of the same box, each within 1/5 s, at least a fifth of them photographic,
and stops after 1 s without one. KasmVNC's 5 s outlasts most page transitions;
SPICE's 20 updates take a third of a second at 60 frames/s but 1–3 s at the 6–22
batches/s measured on the Pi. The Pi pilot's animation workloads should set ours.

**What the user would feel.** Smoother canvas, WebGL and carousel animations and
smoother page transitions in GPU mode, because V3D time goes back to Chromium.

**Estimate.** Bytes: 4–16 MB/s of lossless tiles (Pi) against the configured
12 Mbit/s = 1.5 MB/s, 62–91 % less. V3D: a dense tile pass is 28 ms at 1280×720 and
61 ms at 1920×1080 (Pi), on the GPU whose render queue Chromium kept 59 % busy in the
animation workload; motion mode replaces it with the RGB→NV12 conversion pass of the
existing video thread (not timed on the Pi) and a job on the encoder block, which is
not V3D. Encoder budget: 1920×1080 at 30 frames/s is the whole encoder, so motion mode
and a video region must share one rectangle (their union); 1280×720 is 44 % of the
1080p pixel rate. CPU mode cannot use this: there the encoder is libx264 on the CPU;
local x264 `ultrafast` took about 9 ms per 1280×632 frame on one laptop core, several
times that on an A72, on a CPU that is already the bottleneck.

**Cost.** Worker region selection and switching rules, using the existing video
thread and viewer path. No new wire command.

**Risks.** Losslessness: transient only, during sustained motion, explicit and
bounded by the exit repair. Text in motion is blurred while it moves; exclude
regions containing a focused editable and do not enter for scrolls. Security: none
new. Shared session: none.

**Smallest experiment.** Run the existing encoder cadence probe at 1280×720 and
1920×1080 full frames on the Pi and time the NV12 conversion pass beside a busy
Chromium; then a pilot run of the canvas and layers workloads with the switch.

### D6. A viewer cache that survives the connection, with keyed hashes

**Idea.** RDP's persistent bitmap cache and the graphics pipeline's cache import
offer: the viewer keeps its decoded tiles across reconnects (IndexedDB or OPFS), and
on connect offers the hashes it holds; the host seeds its sent-hash table from the
offer. Together with D1 this turns a reconnect from a full snapshot into references.

**What the user would feel.** Reconnects and returns to known sites that are
instant on slow links, and cheap recovery whenever the gateway does reset a viewer.

**Estimate.** A full snapshot is 0.37–0.59 MB per 1280×633 viewport (local) and
1.2–2.6 MB for the pilot's page show (Pi). A screen whose tiles are all cached costs
about 225 × 13 B ≈ 3 KB of references at 1280×720. The returning-content case already
shows the effect inside one connection: 63–105 KB instead of 1.2–1.3 MB (Pi).

**Cost.** Viewer storage and an offer message (versioned wire change), host table
seeding, bounds on the offer (RDP's graphics pipeline caps it below 5,462 entries).
RDP's legacy cache also admits a bitmap only on its second use, which keeps
one-off content from evicting what recurs; that applies to today's in-memory cache
as well and is a question for the encoding effort.

**Risks.** Security, two concrete points. Today's content hash is unkeyed 64-bit
xxh3 (`tiles/emitter.rs`). A page that can make one of its tiles collide with a tile
it can predict (the browser's own interface is predictable) would have its pixels
drawn in the other tile's place; a cache that persists across sessions widens that
window from one connection to the cache's lifetime. Key the hash with a secret per
viewer cache (xxh3 takes a seed) or use a 128-bit cryptographic hash for persistent
entries; RDP derives its persistent keys from a cryptographic hash. Second, screen
content would rest on the viewer's disk: opt-in, scoped to the viewer origin,
cleared on sign-out, and preferably encrypted under a key the host hands out at
connect. Losslessness and the shared session: none.

**Smallest experiment.** Count, in the pilot's page workload, how many tiles of a
reconnect snapshot are present in the viewer's cache at the moment of the reconnect
(the viewer can log it without storing anything). If most are, D6 is worth building.

### D7. Predict scrolling in the viewer (prototype before deciding)

**Idea.** With D2 the viewer can know the root scroller's rectangle and offset per
batch. On a local wheel event it shifts that rectangle at once, fills the exposed
strip from tiles it already holds for that document position, and lets the next
authoritative batch replace the prediction, as a game client predicts and the server
corrects. The browser is already configured for predictable scrolling
(`--disable-smooth-scrolling`, `scroll-behavior: auto` from the extension).

**What the user would feel.** The page starting to move within one viewer frame of
the wheel instead of after 53–110 ms (Pi), with new content following as today.

**Estimate.** Idea; no number. The first movement would come from the viewer's
own frame (about 16 ms) instead of the round trip; the exposed strip is unchanged
unless already cached.

**Cost.** Viewer only, plus D2's scroller hints.

**Risks.** Mispredictions are visible corrections: scroll snapping, JavaScript that
hijacks the wheel, sticky elements, scroll-linked effects, the end of the page,
nested scrollers under the pointer. Losslessness at rest is unaffected (the
authoritative batch always wins); transiently the viewer shows a guess, which
must not be confused with remote state (for example in a viewer screenshot).

**Smallest experiment.** A viewer-only prototype on synthetic pages with each of the
risky behaviours; count corrections and their size.

### Rewrite-class directions

These change what the product is. They are recorded so that they are not smuggled in
as optimisations.

- **Media redirection** (RDP multimedia redirection, Citrix HTML5 video redirection):
  send the site's compressed stream to the viewer and decode it there. It is the only
  direction that removes the largest cost on video pages, Chromium's software decode
  on the Pi (12–21 presented frames/s on a full CPU), and the re-encode. It needs
  interception of media sources inside the page (main-world hooks of Media Source
  Extensions, which the page can see and break), has no answer for encrypted media,
  and changes what the agent's page does (the page must still believe it plays). The
  viewer would decode site-supplied bitstreams: the same exposure as visiting the
  site, which isolation exists to avoid. Worth a feasibility note, not a prototype now.
- **Paint commands, layers or split rendering** (Cloudflare's Network Vector
  Rendering): ship Skia operations or compositor frames and rasterise in the viewer.
  This would remove Chromium's raster and composite work from the Pi, the largest
  CPU cost in CPU mode. Section 3 shows a stock Chromium cannot stream it; it needs
  a maintained Chromium fork serialising paint operations with fonts and images,
  and a viewer that interprets an attacker-influenced command stream (a renderer in
  WASM: the trust boundary moves from "draws pixels" to "executes drawing programs").
  A product rewrite with a fork to keep on security updates for a Pi.

## 5. Evaluated and not recommended

| Direction | Why not |
| --- | --- |
| DOM mirroring | The viewer would parse page structure and styles and fetch or receive images and fonts: the isolation boundary is gone, canvas, WebGL, video and cross-origin frames do not mirror, and the agent's and the user's pages can diverge. A DOM snapshot of the probe page was 649 KB without images, more than its pixels |
| Layer remoting through DevTools | `LayerTree` gives geometry per commit but no contents and no compositor-thread motion; `replaySnapshot` costs 270 ms and 3.2 MB for one layer locally |
| Screencast as capture, or as a scroll-offset oracle | A second readback inside Chromium: +0.6 to +1.0 core for JPEG while animating locally, +0.1 to +0.2 core even at 16 px; D2 gives the offset for free |
| Tracing as a live damage source | Not delivered until tracing ends; one tracing session per browser, which the agent's tooling may also want |
| Overscan by rendering a taller window | Changes the layout viewport: `position: fixed; bottom: 0` and `100vh` content move into the hidden part, and the agent and the user see different pages. True overscan needs Chromium to raster beyond the viewport into our buffer: a fork |
| Local echo of typed text or caret | The viewer knows neither fonts nor layout; mispredicted text in a password or code field is worse than 33–55 ms |
| Skipping encoding on a fast LAN | A 1280×633 frame is 3.2 MB raw, 26 ms on gigabit and 260 ms on 100 Mbit/s, against 4–7 ms of zstd or QOI on one core locally; only sparse frames would gain |
| One compression context per batch, or a cross-frame dictionary (SPICE GLZ style) at the pixel level | −16 % at best on one frame, ±5 % on two (local), for the loss of independently decodable tiles and simple recovery |
| A pixel-discovered glyph cache (the text half of RDP's answer) | Not ruled out. RDP's ClearCodec carries one on the wire (bitmaps of up to 1024 px² stored by index and redrawn without payload), but the encoder must still find glyph boundaries in pixels. A quick count of identical glyph-like components on the probe frames was inconclusive (its word list was too small to be realistic and components were words, not glyphs). Text already feels good and is cheap on a LAN; revisit only for slow links |

## 6. Recommended order of work

**Next few days** (small, no lossless risk, evidence available locally):

1. **D2 shadow mode.** Inject the isolated-world observer from the hint task and log
   pushed scroll and region hints beside the poll and the pixel result; change no
   decision yet. The observer and binding in `scripts/devtools-hint-probe.ts` are
   the pattern to start from. Also make the snap and the scroll-pause settings explicit in
   `runtime/host-runtime.env` and documented, because they change the shared page.
2. **D1 measurement.** Rate-limit the local viewer link and count closes and
   snapshot bytes for the heavy and page workloads. If closes occur at 5 Mbit/s,
   build the credit window for CPU mode next.
3. **D3 measurement.** From existing pilot logs, count the batches and bytes between
   navigation and the readable page.
4. **Key the tile hash** with a per-connection secret seed (a one-line change in
   kind, a patch in form; hand to the encoding effort) before anything persists it.

**Prototype before deciding:**

- D4 offline replay of captured sequences at 2, 5 and 20 Mbit/s, then the viewer's
  provisional layer behind the pixel oracle.
- D5 encoder cadence and NV12 conversion timing on the Pi at both frame sizes.
- D6 reconnect cache-coverage count.
- D7 viewer-only prediction on synthetic risky pages.

**Do not do, and why:**

- Command, layer or DOM remoting and split rendering on a stock Chromium: not
  available (section 3); with a fork it is a different product.
- Screencast or tracing as live sources: costly or not live.
- Overscan by a taller window, local text echo: they break the shared page or guess
  what cannot be guessed.
- Motion mode in CPU mode through libx264: it spends the scarcest resource.
- Shared compression contexts: measured gain too small for the recovery cost.

The decisive unknown for the whole ranking is the link the user actually uses. On
the wired LAN, D2, D3 and D5 are what the user can feel; on a home uplink or Wi-Fi,
D1, D4 and D6 move ahead of them. A one-line answer to "where is the viewer when it
feels slow?" should precede the second week of work.

## Findings for the stage efforts and corrections to the shared picture

- CPU mode encodes changed tiles with **zstd level 1**, not QOI, by the bundle's
  default (`BPANE_TILE_CODEC=zstd`); QOI is used near a focused editable.
- CPU mode's video region uses **libx264 on the CPU**; only GPU mode uses the
  hardware encoder. The image's ffmpeg also lists `h264_v4l2m2m`; whether the Pi's
  encoder can take CPU-mode frames (device mapping, input format) is a question for
  the encoding and browser-configuration efforts.
- CPU mode **does** receive partial damage from X11; "whole frame every time" is a
  property of GPU mode.
- The page-hint script lives in the page's main world and its state can be replaced
  by the page.
- Page scroll is snapped to 32 px after scrolling stops, and page videos are paused
  while the user scrolls, by default.
- The tile content hash is unkeyed 64-bit xxh3.

## Appendix: local probes

Disposable container from the repository's ARM64 browser image (CPU mode,
1280×720 dummy display, Chromium 156 package, sandbox on, no network), started with
`scripts/start-pipeline-probe.sh` under a unique name and removed afterwards.
Probe scripts ran inside the container with Node 22's WebSocket against
`127.0.0.1:9222` and served one synthetic page on loopback: sticky header,
transform-animated ticker and spinner, a 300×170 canvas animated each frame, a
60-row nested scroller, twelve 640×400 photo-like pictures computed from fixed seeds
and encoded as JPEG q82 in the page, and about 12,000 px of article text from a fixed
vocabulary. Phases per run: load, 3 s static, 30 wheel steps of ±120 px at 60 ms,
3 s of animation. CPU is the sum of user and system ticks of all Chromium processes
over the phase. Three repeats per configuration; the laptop ran other work, so CPU
differences under about 0.15 core are noise.

The capability results for the isolated world, `LayerTree` and tracing can be
repeated with `scripts/devtools-hint-probe.ts` (its reductions are in
`scripts/devtools-hint-summary.ts`, unit-tested by `test/devtools-hint-summary.test.ts`;
its synthetic page is `scripts/devtools-hint-page.html`). It is a finite diagnostic
and not part of any image. Copy those three files and
`scripts/render-pilot/diagnostic-cdp.ts` into a pipeline-probe container with the
same relative layout and run the probe with the container's Node. It refuses to run
without the probe container's `BPANE_PIPELINE_TEST=1`, talks only to
`127.0.0.1:9222`, opens and closes its own tab, serves the page from an ephemeral
loopback port, dispatches 20 wheel steps of 100 px at 150 ms intervals plus 5 over
the nested scroller, animates for 1 s, and prints counts and timings only. One run
in the probe container: 20 of 20 wheel steps matched; the pushed scroll event came
0.9–5.4 ms after the screencast frame showing the same offset (p50 2.8 ms); wheel
dispatch to frame p50 25.4 ms, to pushed hint p50 27.5 ms; the nested scroller
reported 5 events under its own element id; the binding was `undefined` in the main
world; `layerPainted` 0 times against 87 `layerTreeDidChange` events of 2.5 KB on
average; tracing 0 events before `Tracing.end` and 16,307 after it.

Codec measurements used three viewport screenshots of that page (1280×633 at
scroll offsets 0, 1400 and 3200): per-tile zstd level 1 (Node's zstd binding) and a
straightforward QOI encoder in the container, Pillow's libjpeg/libwebp on the
laptop, ffmpeg's libx264 in the container. A tile is "photo" if it has more than
1024 distinct colours, "text" otherwise unless uniform. Times are single-core
wall times on the laptop; only their ratios are meaningful for a Pi.
