# Provenance

Source: https://github.com/ITmedes/browserpane
Commit: 91e0e1b0c772f8ac333b9ccd6fa09ea35b2673e3

Reused with the focused, versioned performance/correctness patches in `patches/`:
bpane-host, bpane-gateway and the browser client's capture/cache/rendering paths.
`scripts/fetch-upstream.sh` applies these patches to the pinned source; it refuses
to overwrite an existing snapshot. Host and gateway must be upgraded together:
the paired build uses a reserved CacheMiss coordinate to request a full snapshot.
The original WebTransport, lossless tile, scroll-copy, H.264 and audio architecture
remains; this is not a replacement streaming implementation.

Reused without edits: Xorg dummy configuration, CSS extension,
managed policies and Playwright MCP resolver. The host startup script additionally
gets the private-listener patch. Tracked `runtime/host-runtime.env` retains the
upstream capture/audio/codec values except `BPANE_FPS` (30 instead of 60, the
rate of the software video encoder); single-browser display, startup URL and logging
are explicit Compose overrides.
`scripts/build.ts` bundles the patched client with no transport substitution.
The audio worklet is copied unchanged alongside the bundle.

The gateway uses its existing static_single runtime and in-memory state. Its
other administration capabilities remain compiled but unused. There is no
separate database service, OIDC server, broker, workflow worker, recording service
or admin UI. Hermes maintains its own SQLite state in the agent volume.

New administration code: single-session HTTP bootstrap, short-lived gateway
certificate supervisor, persistent-profile lifecycle wrapper and simple viewer
shell. Runtime overrides select existing persistent paths, blank startup page,
strict namespace sandbox and non-verbose logging. Rendering/codec tuning comes
from the upstream runtime file unchanged. The earlier custom WebSocket adapter
and disabled-video configuration have been removed.

The viewer shell provides physical capture presets and local density/fitting
controls. Patch `0014-client-display-controls.patch` adds live client display
configuration and ownership reporting; it does not change the transport protocol,
native capture pipeline or shared Chromium DPI. See
`docs/DISPLAY.md` for the monitor policy and verification.

Patch `0016-restore-window-state-after-resize-failure.patch` fixes host CDP resize
cleanup: an intermediate bounds error no longer skips the attempt to restore a
temporarily changed window state. Its native tests use a scripted WebSocket peer;
it does not force maximization or change capture/transport protocols. Patch 0017
keeps those window commands on browser-level CDP so the identifying tab can
close without losing restoration. Patch 0018 finalizes a drawable canvas before
mounting, using a fresh Canvas2D canvas when WebGL is rejected. The ordered
series also contains opt-in GPU protocol/capture and paired video changes;
see `docs/BACKPORTING.md` for the complete dependency map.

Debian packaging includes a WirePlumber 0.4 override disabling its optional
logind seat integration: there is no host system bus or Bluetooth device in
this container. The original virtual desktop-audio sink and Opus path remain.

This derivative retains the upstream root AGPL-3.0 license and attribution.
Upstream Cargo metadata says MIT, which conflicts with its root license; this
project preserves the root license rather than changing upstream licensing.
Playwright MCP uses Apache-2.0; other dependencies retain their own licenses.
Corresponding source is served on the private LAN at `/browser/source`.

The compact MCP experiment adds original wrapper code under `server/compact/`.
It directly pins `playwright-core@1.59.0-alpha-1771104257000` (Apache-2.0) and
`@modelcontextprotocol/sdk@1.32.2` (MIT), while keeping
`@playwright/mcp@0.0.68` selectable for compatibility. The private accessibility
adapter uses the same pinned Playwright implementation. The scoped-observation
follow-up applies an original four-file dependency extension from
`scripts/playwright-patch/` during `npm ci`: client/server private snapshot options,
protocol validation and the injected accessibility walker. Original version and
SHA-256 preimages are verified; repeat installation verifies by exact reversal.
The same installer changes two more files (`lib/server/chromium/chromium.js`,
`crBrowser.js`) so that `connectOverCDP` waits for open pages at most half of its
timeout, which keeps a stuck restored tab from holding the engine's first attach.
This is separate from BrowserPane's ordered rendering patches and adds no
Chromium/CDP/native patch. Preserve Playwright's Apache-2.0 notices. Requalify the
private snapshot/ref adapter when updating Playwright; see
[scope, limits and tests](docs/MCP_SCOPED_OBSERVATIONS.md).

## Experimental Chromium source

The later [Chromium source experiment](native/chromium-damage/README.md) is a
separate, default-off dependency patch, not part of the compact MCP increment or
the product image. It targets Chromium 152.0.7977.75 at
`4999cc1efed37c4d91dc4ce6ec4b0a50e2a9a8cb`; original source, patch and overlay
hashes are recorded in its manifest. Chromium's BSD-style license is retained
in `native/chromium-damage/LICENSE.chromium`; the original standalone policy/test
uses the scoped BSD-3-Clause `LICENSE.policy`. Root AGPL terms remain unchanged.
The source patch is not a compiled/qualified browser or a new runtime version pin.

## Hermes integration

Hermes Agent source: https://github.com/NousResearch/hermes-agent

Pinned revision: `ee5b5ec21e576ccf9b941f9ff71330418415a5cb`.
Hermes retains its upstream MIT license and notices inside its image. This bundle
adds a focused build, initialization/configuration and MCP wiring; it does not
claim authorship of the agent. The image builds against the upstream frozen lock
with the MCP extra instead of shipping the full upstream dashboard/TUI/browser stack.
See `hermes/` and `docs/HERMES.md` for the exact runtime contract and verification.

## Build provenance

`UPSTREAM_COMMIT` and the ordered `patches/` are canonical. `upstream/` is generated
and ignored, not a second editable source of truth. Docker prepares it from the
pinned revision. `scripts/package-source.sh` uses a public-source allowlist to
include the derivative source and patched native/client snapshot in the runtime
source archive without operator profiles, credentials or environment files.

Wrapper code under `server/`, `scripts/` and `test/` is TypeScript, as in the
upstream project. Type checking adds development-only pins `@types/node@22.20.7`,
`@types/ws@8.18.2` and `@types/jsdom@21.1.7` (MIT, DefinitelyTyped) next to the
existing `typescript@5.9.3`; none of them is installed in the runtime image.
The runtime image runs `tsc`-compiled JavaScript; tests and host tooling use
Node's built-in type stripping (Node 22.18 or newer) and no transpiling runner.

The experimental native code under `native/` is Rust, replacing this fork's own
earlier C sources; no upstream C was involved. Its crates are exactly pinned with
committed lock files and fetched from crates.io at image build time, not vendored:
`bindgen` 0.73.2 (BSD-3-Clause, build-time only) for the Xorg module, `libc`
0.2.191, `x11` 2.21.0 and `xcb` 1.7.1 for the probes, and `ash` 0.38.0 for the
Vulkan consumer (all MIT or MIT/Apache-2.0). The per-crate notes are in
`native/gpu-dummy/README.md` and `native/vulkan-lease/README.md`. None of them is
linked into the product browser image. The default-off Chromium overlay stays C++.

The fork preserves upstream Git history. Removed enterprise components are not
part of the current tree or runtime bundle. Historical private rollout artifacts
from the development machine are not included in this repository.

Chromium namespace-sandbox seccomp profile: Microsoft Playwright v1.58.2,
utils/docker/seccomp_profile.json, Apache-2.0:
https://github.com/microsoft/playwright/blob/v1.58.2/utils/docker/seccomp_profile.json
The Apache license text is retained in `runtime/LICENSE.chromium-seccomp`.
One adaptation allows `chroot` without container CAP_SYS_CHROOT because
Chromium needs it inside its own user namespace. All browser-container capabilities
remain dropped. This is not a no-sandbox deployment.

Caddy is used as its published official image (Apache-2.0), not reimplemented.
Its pinned reference is in `compose.yaml`; its image retains its own notices.
The browser image retains distribution and npm dependency license files.
