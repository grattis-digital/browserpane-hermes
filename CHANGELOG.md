# Changelog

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
