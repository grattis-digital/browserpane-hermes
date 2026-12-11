# Experimental GPU-backed X11 virtual display

This is a new Xorg DDX, not a patch claiming that `xf86-video-dummy` becomes
accelerated. A dependency-free **Rust core** owns bounded geometry, the synthetic
Present clock, lease-slot policy and the lease wire format. A **Rust module
shell** (`driver/`) implements the Xorg callbacks against bindings generated at
build time from the installed Xorg headers and delegates rendering/buffer
handling to Mesa/glamor. It is not a pure-Rust X server, a kernel driver, or an
end-to-end zero-copy capture implementation: Xorg, Mesa and the kernel remain C.

Status: **experimental**. The GPU Compose option selects this driver's live
Vulkan target; CPU Compose does not. The isolated display tests cover EGL pixels,
resize, Present and lifecycle, not universal browser/driver compatibility.
See [operator enablement](../../README.md#rendering-modes) and
[live capture, video and recovery](../../docs/GPU_LIVE_TEST.md).

**Port status.** The module shell was ported from a C adapter to Rust. The Rust
module has only been executed in the software fixture and in the missing-device
negative test. Its V3D, glamor/EGL, DRI3, DMA-BUF, fence, frame-lease and UIF
paths have **not** run on any GPU. Every Raspberry Pi result in this repository
was measured with the previous C adapter and does not qualify the Rust module;
repeat the [hardware qualification](#isolated-raspberry-pi-qualification) first.

## Implementation

- `src/geometry.rs`: exact dimensions, checked size arithmetic, 32–8192 pixels
  per axis and a 64 MiB per-root allocation ceiling. This is not a total GPU-memory
  quota; old/new roots coexist briefly during resize and clients own other pixmaps.
- `src/clock.rs`: monotonic 60 Hz presentation in the adapter, with fractional
  frame periods derived from an epoch rather than accumulated rounding. At most
  256 queued events, duplicate rejection, cancellation and no idle frame timer.
  It is a virtual clock, not physical scanout timing or a throughput guarantee.
- `src/pacing.rs`: the opt-in present pacing as pure logic over the clock:
  settings, the hold, park and pull-in rules and their counters. Every wait
  has a deadline.
- `src/lease.rs`, `src/lease_wire.rs`, `src/policy.rs`: three-slot lease pool and
  per-slot damage, the `BPANE-GPU-LEASE` request/reply layout (16 and 128 bytes,
  with compile-time size/offset assertions and exact byte fixtures), and the
  mode, screen-size, renderer and environment decisions. The core crate forbids
  `unsafe` and has no dependencies. `lease_wire.rs` is the only definition of
  the wire format; the `clients/` crate re-exports it.
- `driver/build.rs`, `driver/bindings/`: bindgen parses the installed Xorg,
  glamor, DRI3, Present, RandR, Damage, libdrm, GBM and libepoxy headers with the
  flags from `pkg-config` and emits only an explicit allowlist, with compile-time
  size, alignment and field-offset assertions. No Xorg layout is written by hand.
  Function-like and pointer-cast macros are evaluated by clang, not copied. The
  hand-written layouts are the lease wire format and the 16-byte V3D
  `CREATE_BO` argument in `driver/src/lease/v3d_uapi.rs`, both asserted.
- `driver/src/xorg.rs`: the header `static inline`s and macros that have no
  linkable symbol, reimplemented from their installed definitions:
  `dixLookupPrivate`/`dixGetPrivate`/`dixGetPrivateAddr`, `rrGetScrPriv`,
  `RegionNumRects`/`RegionRects`/`RegionExtents`, and the `EGL_NO_DISPLAY`/
  `EGL_NO_SYNC_KHR` comparisons. GL/EGL entry points are called through
  libepoxy's exported dispatch pointers, which is what its macros expand to.
- `driver/src/state.rs`, `driver/src/screen.rs`: Rust-owned per-screen state behind
  the driver-private pointer. Xorg's main thread owns all calls; state borrows
  never span a call into Xorg; timers are freed before the state is released.
- `driver/src/module.rs`, `driver/src/preinit.rs`: the `bpaneModuleData` loader
  record and one render node at `/dev/bpane-render`, verified as the kernel
  `v3d` DRM render device. EGL must report V3D. No KMS, DRM master, connector,
  physical monitor, console, input-device access or software-fallback switch.
- `driver/src/surface.rs`, `driver/src/root.rs`: glamor GPU root pixmap, cleared
  before publication; resize preserves the overlapping area and replaces existing
  window backing references. Allocation failure leaves the current root intact.
  Ordinary X11 readback remains supported and still synchronizes/copies pixels
  to CPU memory.
- `driver/src/randr.rs`: one `DUMMY0` output, origin-only, no rotation/transform/
  multihead. Revalidation uses Xorg's full root-clip lifecycle, including existing
  GCs and child windows. Arbitrary accepted mode names do not change the 60 Hz
  clock; only 59–61 Hz progressive modelines are accepted in this experiment.
  With the opt-in `BPANE_GPU_REFRESH_HZ` (a whole rate from 10 to 59; unset or
  `60` changes nothing, any other value fails `PreInit` with
  `BPANE_GPU_REFRESH_INVALID`) the default mode advertises that rate, and each
  accepted mode is reported as a driver-owned copy named `WIDTHxHEIGHT@RATE`
  with the same timings and a dot clock for exactly that rate. With `auto` that
  rate is 60 Hz for modes up to 1280×720 pixels and 30 Hz for larger ones, and
  every accepted mode is reported as such a copy, also at 60 Hz, so that the
  output's mode list changes on each switch. Clients still request 59–61 Hz
  modes; the Present clock stays at 60 Hz. See
  [frame production](../../docs/GPU_LIVE_TEST.md#frame-production-and-the-advertised-refresh).
- `driver/src/present.rs`: real copy-present via Xorg, bounded timer delivery and
  GPU submission. No fictitious pageflip, scanout-completion or explicit-fence claim.
  With the opt-in `BPANE_GPU_PRESENT_PACING=1` the timer asks `src/pacing.rs`
  which queued event may go: one waits until the lease consumer acquired the
  frame on the root or that frame's hold time (`BPANE_GPU_PRESENT_HOLD_MS`, 20
  to 500, default 100) has passed; a consumer that let four frames in a row be
  replaced, never attached or disconnected holds nothing. The pacer observes
  acquisitions and root damage only and never touches slots or tokens. It also
  starts the next tick early when a full period has passed since the last
  delivery, so MSC can be one ahead of time. Unset or `0` is the unpaced clock;
  other values fail `PreInit` with `BPANE_PRESENT_PACING_INVALID`. See
  [present pacing](../../docs/GPU_LIVE_TEST.md#present-pacing-by-the-capture-worker).
- `driver/src/dri3.rs`: fresh render-node file context per client, with device
  identity checked against the server FD. Standard glamor import/export/format/
  modifier APIs handle buffers; there is no custom CPU-shadow copy implementation.
- `driver/src/lease/`: the default-off frame-lease extension, snapshot copies,
  DMA-BUF/fence export and the opt-in padded UIF allocation.

Rust removes neither the `unsafe` FFI boundary nor the trust placed in Xorg's
calling conventions: every callback dereferences pointers Xorg supplies. The
shell is a `cdylib` with `panic = "abort"`, so a Rust panic terminates the X
server instead of unwinding into C. It is linked with partial RELRO (lazy
function binding, as for any C Xorg driver) because Xorg opens the module before
`PreInit` loads `fb`; `driver/build.rs` refuses to build without that setting.

Glamor can fall back for individual unsupported operations. A V3D renderer string
is necessary, but does not prove that every draw, import or capture is GPU-only.
Context-loss recovery currently means failing/restarting this isolated display;
the live target wires display-generation changes to browser/session recovery.

## Local checks without GPU access

The default-off [GPU frame-lease experiment](../../docs/GPU_FRAME_LEASE.md)
adds three bounded GPU snapshots (two tile/ACK slots plus one video slot), per-slot accumulated damage and DMA-BUF/native
fence transfer to a separate GPU consumer. Its exact RGB compute probe reads only
a 64-byte change mask during comparison. Run the finite Pi pilot with `--lease`
to enable it in an owned disposable display. The live target connects these leases to BrowserPane's Vulkan capture/cache path.
GPU snapshot copies and synchronization costs still exist.
The separate `--compare-lease` pilot tests cached shader layouts and safe
positive-only/bidirectional early exits on immutable GPU frames; see the
[methodology and limits](../../docs/GPU_COMPARISON_LAYOUTS.md). It leaves the
reference shader and production stack unchanged.

The finite probes (`bpane-display-probe`, `bpane-egl-probe`, `bpane-lease-probe`,
`bpane-compare-probe`, and the uninstalled `video-cadence-probe`) and the lease
client they share are the Rust crate `clients/`, built, tested and linted by the
`client-build` stage of `Dockerfile.gpu-dummy`. The Vulkan consumer in
`../vulkan-lease` links the same library by path. The clients hold no copy of
the wire layouts: `clients/src/lease_wire.rs` only re-exports the core crate's
`src/lease_wire.rs` (16-byte request, 128-byte reply, compile-time size/offset
assertions) under client-facing names, and its unit test checks that those names
resolve to the same exact byte fixture. The V3D `CREATE_BO` argument is used by
the driver alone. Xlib/RandR/MIT-SHM/Present and XCB go through the `x11` and `xcb` crates;
libepoxy, XDamage, libdrm, GBM and the XCB extension-request entry points are
small hand-declared prototypes behind RAII wrappers. A failed check still aborts
the process (`panic = "abort"`), so harnesses see the same nonzero status.
These probes replaced C programs with the same names, flags and output. Only
`bpane-display-probe` runs on the software fixture; the EGL, lease and comparison
probes need a V3D render node, and **their Rust builds have not been run on
hardware**. Pi results recorded in this repository were produced by the C
predecessors and must be repeated before relying on the ported probes.

`bpane-gpu-stall-check` is not a probe of the display: it reads the V3D
driver's `gpu_stats` counters from sysfs without opening the device and reports
a job queue that stopped completing work (`clients/src/gpu_stats.rs`, with the
verdict as a pure function over parsed readings). The live display's start
script uses it to stay parked on such a device; see
[stalled device](../../docs/GPU_LIVE_TEST.md#stalled-gpu-device).
`Dockerfile.gpu` compiles the same three source files with plain `rustc`, runs
their unit tests and installs the binary in the GPU browser image, which uses it
to start in software rendering on such a device. The check and `gpu_stats.rs`
therefore use the standard library only; keep it that way, or that build needs
Cargo and this crate's X11 dependencies.

From the repository root:

```sh
cargo fmt --manifest-path native/gpu-dummy/Cargo.toml --all --check
cargo test --manifest-path native/gpu-dummy/Cargo.toml --locked --offline
cargo clippy --manifest-path native/gpu-dummy/Cargo.toml --locked --offline --all-targets -- -D warnings
docker build -f Dockerfile.gpu-dummy --target client-build .
docker build -f Dockerfile.gpu-dummy --target test-display -t browserpane-gpu-dummy:fixture .
docker build -f Dockerfile.gpu-dummy --target gpu-display -t browserpane-gpu-dummy:driver .
docker build -f Dockerfile.gpu-dummy --target gpu-check -t browserpane-gpu-dummy:check .
python3 scripts/test-gpu-dummy.py
python3 scripts/test-gpu-dummy-pilot.py
python3 scripts/check-gpu-dummy.py --software-image browserpane-gpu-dummy:fixture --gpu-image browserpane-gpu-dummy:driver
```

The three `cargo` commands cover the core crate on any host. The module shell in
`driver/` needs the Xorg SDK and libclang, so its formatting, Clippy (both
feature sets) and release builds run in the `rust-core` stage of every image
build above. It has no unit-test target: a test executable cannot link without
the X server's symbols, so its logic lives in the core crate and its behavior is
checked inside a real Xorg by the harness.

The fixture is a **separate compile-time binary** (Cargo feature
`test-software`), with a conspicuous `BPANE_TEST_SOFTWARE_ONLY` marker. It
exercises the same ABI, geometry, root replacement, Present and lifecycle, but
substitutes CPU pixmaps and omits EGL/DRI3 initialization. An environment
variable cannot enable it in `gpu-display`.
The negative test requires the real driver to fail without DRM, including its
`BPANE_GPU_INIT_FAILED` diagnostic. Do not run the harness with Python `-O`.

The harness creates UUID-labelled, network-free, UID10000 containers with no
devices, mounts, host ports or browser. It checks immutable image/ownership before
starting/restarting/removing them and cleans up only those exact containers.
The protocol probe checks full pixels through GetImage and MIT-SHM, timed
NotifyMSC/copy-present, live child windows across exact resize, overlapping scroll
copies, rejected resize without geometry mutation, and container restart.
It explicitly requires exit code zero before restarting: merely reaching a new
ready server can hide corruption during the previous process's shutdown.
Printed Present intervals are broad hang/deadline checks, **not frame-latency
benchmarks**. CI is configured to run this software-only gate on native amd64/ARM64; it does not
publish these experimental images or contact hardware.

`gpu-check` additionally verifies that the GLES runtime library can be loaded at
build time; this catches packaging omissions without claiming hardware execution.
Optional `asan-test-display` builds the software fixture's module (shell and
core crate) with rustc's AddressSanitizer instrumentation and can replace the
software fixture above. `-Zsanitizer` is an unstable compiler flag, so this one
test artifact is built by the same pinned stable compiler with
`RUSTC_BOOTSTRAP=1`; the shipped module is not. The runtime is GCC's `libasan8`
through `LD_PRELOAD`, as before, now paired with LLVM instrumentation: neither
toolchain supports that mix, although locally it reported a deliberately
inserted use-after-free in the module. The precompiled Rust standard library,
Xorg and Mesa are not instrumented, leak detection is disabled and no GPU path
runs; a pass is not a whole-stack memory-safety result. CI does not build it.

## Isolated Raspberry Pi qualification

Use only an explicitly authorized development host/test session. The standalone
`compose.gpu-dummy-test.yaml` creates a laboratory display, not an application
override. Do not combine it with `compose.yaml` or `compose.gpu.yaml` and do not
point an existing browser/profile at it. It has no restart loop or readiness
watchdog: a hung driver fails qualification rather than repeatedly restarting.

Review device identity with `bash scripts/gpu-devices.sh`. Supply the verified
`BPANE_GPU_RENDER_DEVICE` and `BPANE_GPU_RENDER_GID` in a private environment file.
The lab deliberately grants only the render node, not the VC4 display node.
The read-only `/dev/dri` bind is name visibility; the device-cgroup allowlist is
the access boundary. Failure with this boundary must be investigated, not fixed
by granting all devices, privileged mode or host networking.

After choosing an unused Compose project name and verifying that it owns no
pre-existing resources, the intended operator sequence is:

```sh
docker compose -p bph-gpu-dummy-lab -f compose.gpu-dummy-test.yaml config --quiet
docker compose -p bph-gpu-dummy-lab -f compose.gpu-dummy-test.yaml up -d --build
docker compose -p bph-gpu-dummy-lab -f compose.gpu-dummy-test.yaml exec -T gpu-dummy-test timeout 15 bpane-display-probe
docker compose -p bph-gpu-dummy-lab -f compose.gpu-dummy-test.yaml exec -T gpu-dummy-test timeout 15 bpane-egl-probe
```

Use `--env-file` if the private settings are not in `.env`. `bpane-egl-probe`
requires V3D and checks twelve alternating GPU-rendered X11 EGL swap/readback
frames. It deliberately waits for pixels and is not a speed test. This probe is
now exercised successfully on Pi 4 V3D. Passing it does not prove
Chromium's ANGLE path, every DMA-BUF modifier/fence case, or viewer behavior.
Check the exact project's containers/labels/images before stopping/removing it;
never delete application volumes. No host Xorg installation or reboot is needed.

For a finite, automatically cleaned qualification instead of manually managed
Compose resources, build `gpu-check` and run `scripts/gpu-dummy-pilot.py` on the
authorized Pi. It needs local Docker permission and a pre-created private output
directory (mode 0700); it does not SSH or choose a host for you:

```sh
python3 scripts/gpu-dummy-pilot.py --image browserpane-gpu-dummy:check \
  --render "$BPANE_GPU_RENDER_DEVICE" --render-gid "$BPANE_GPU_RENDER_GID" \
  --output-dir "$BPANE_PILOT_OUTPUT" --benchmark
```

The harness verifies ARM64 image identity, the actual V3D device/ownership, and
its exact UUID-labelled container boundary before lifecycle operations. It uses
512 MiB RAM, 128 MiB SHM, 128 MiB temporary storage, 128 PIDs and low CPU shares;
no hard CPU quota is introduced. It rejects low available host RAM or high
temperature between bounded phases, not through a continuous safety watchdog.
It compares pre-existing running container identities/start times/restart counts
before and after, removes only its own container, and keeps private JSON evidence.
Do not publish raw reports: they include host and container metadata. Do not use
Python `-O`. Failed checks remain failures, including cleanup or service changes.

`--benchmark` runs a V3D EGL-to-full-frame MIT-SHM pixel oracle on the custom
display: swap interval zero, 1280×720, 10 warm-up frames and 60 measured frames
with every pixel verified. Drawing includes `glFinish`; presentation/capture
includes waits and repeated reads. Verification is outside the timing boundary.
This serialized component diagnostic is not the live GPU capture path, viewer
FPS or browser input latency.

`--damage` runs six native EGL updates and compares ordinary swaps with known
24×24 surface-damage rectangles, observing XDamage before full pixel verification.
Use `--backend glamor --damage`; do not combine it with `--benchmark`.

Test missing devices, context loss, resize, scroll, video, reconnect and
sandboxed Chromium on the exact paired application/display build. The finite
standalone driver probe is not a substitute for these acceptance gates.

## Dependencies and attribution

The separate [Vulkan frame-lease consumer](../vulkan-lease/README.md) explores
storage-image diff, GPU-only prefix compaction and final-payload gathering in the
`vulkan-check` target. Its component targets are isolated; the opt-in live target uses the same Vulkan
implementation with this display driver and the paired application bridge. Its hardware harness uses the same isolation
and private-evidence policy as the display pilot.

The image builds the module against distribution Xorg headers and loads it in
the same Debian release's server. The loader checks the compiled video ABI. Base
image manifests are pinned; apt packages are not byte-pinned, and the SDK and
server packages are installed by separate image layers. The local build used
Rust 1.93.1, Xorg 21.1.16 (SDK headers `2:21.1.16-1.3+deb13u4` from a fresh layer,
server `2:21.1.16-1.3+deb13u3` from an older cached layer), Mesa 25.0.7 and
libclang 19.1.7. Such a skew between the SDK and the server is possible whenever
layers are cached separately; build without cache before a qualification. Requalify after any Xorg/Mesa/Chromium/kernel update; copying
the `.so` into an arbitrary host Xorg installation is unsupported.

Build pins introduced with the Rust module shell:

- `rust:1.93-trixie@sha256:ecbe59a8408895edd02d9ef422504b8501dd9fa1526de27a45b73406d734d659`
  for the `rust-core` stage: the Debian trixie variant of the Rust 1.93.1 image
  the other Rust stages pin, so bindings come from the same release's Xorg SDK
  that the runtime image runs.
- `bindgen = "=0.73.2"` as a build dependency, with `driver/Cargo.lock` fixing
  it and its transitive crates by checksum. The stage runs one
  `cargo fetch --locked` and then builds `--locked --offline`. These crates and
  their build scripts execute in the build stage only; none is linked into the
  module, which depends on the dependency-free core crate alone.
- Debian's `libclang1-19` and `libclang-common-19-dev` for bindgen, from apt and
  therefore not byte-pinned, like the other packages.

New code retains the repository's AGPL-3.0-only terms; dependencies retain their
original licenses, not a new project license. The V3D `CREATE_BO` argument in
`driver/src/lease/v3d_uapi.rs` keeps Mesa's MIT notice.

The `clients/` crate pins `libc` 0.2.191 (MIT OR Apache-2.0), `x11` 2.21.0 (MIT)
and `xcb` 1.7.1 (MIT) exactly and commits its `Cargo.lock`; their build-time
dependencies are `pkg-config` 0.3.34, `bitflags` 2.13.2 (both MIT OR Apache-2.0),
`quick-xml` 0.41.0 (MIT) and `memchr` 2.8.3 (Unlicense OR MIT). The stage fetches
them from crates.io with `--locked`; they are not vendored.

Implementation references were the [Xorg 21.1.16 source release](https://www.x.org/releases/individual/xserver/xorg-server-21.1.16.tar.xz)
(`glamor`, `present`, `randr`, `fb`, `dix/window.c`), and
[xorgxrdp](https://github.com/neutrinolabs/xorgxrdp) for established headless
glamor initialization/resize patterns. Their implementations are not vendored or
patched here. Mesa/GBM/glamor remain responsible for actual GPU programming.
