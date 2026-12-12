# Contributing

Keep this a one-browser bundle. Read [AGENTS.md](AGENTS.md), the relevant language
standards, and [the current scope](docs/CURRENT_CONTEXT.md). Do not restore the
upstream control plane or copy operator profiles, credentials, private addresses,
deployment logs or screenshots into contributions.

## Local correctness checks

Development uses Node 22.18 or newer, npm, Git, Docker and Docker Compose. Users
building the bundle only need Git and Docker Compose: Docker prepares the pinned source.

```sh
npm ci
npm run check
npm audit --omit=dev --audit-level=high
sh scripts/fetch-upstream.sh
node scripts/audit-upstream.ts
npm test
npm run test:client
npm run build
docker compose --env-file .env.example config --quiet
python3 -m unittest discover -s hermes -p 'test_*.py' -v
npm run test:linux
```

### TypeScript sources

Wrapper code under `server/`, `scripts/` and `test/` is TypeScript, matching the
upstream project's Rust and TypeScript split. `npm run check` type-checks all of
it with the strict options in `tsconfig.json`; it is a required gate, because
nothing else in the test flow rejects a type error.

- Host tooling and tests run directly with `node file.ts` using Node's built-in
  type stripping, so there is no separate build step and no extra runner. Use
  erasable syntax only (no `enum`, `namespace` or constructor parameter
  properties), `import type` for types and real `.ts` extensions in relative
  imports. The compiler options reject violations.
- A transpiling runner such as `tsx` is deliberately not used: it injects helper
  calls into functions, and many functions here are serialized into a browser
  page, a `vm` context or a test container, where those helpers do not exist.
- The runtime image does not execute TypeScript. `npm run build` compiles
  `server/` with `tsc` to `build/server/`, which the image installs as
  `/app/server/*.js`; `server/mcp-downloads.ts` is additionally bundled to
  CommonJS for the Playwright MCP `--init-page` hook.
- Scripts that a harness copies or pipes into a test container are run there by
  the image's own Node (`node /pilot/name.ts`, or
  `node --input-type=module-typescript -` for piped text). Such files must stay
  self-contained: only imports that are staged with them, and no local imports
  at all for piped text.
- Do not statically import from the generated `upstream/` snapshot; it is not
  part of this type-check project. Load it dynamically behind a local type.
- The viewer shell in `client/` is the exception: it is bundled together with the
  patched upstream client, so `npm run check:client` type-checks it with its own
  project (`client/tsconfig.json`) after `scripts/fetch-upstream.sh` has prepared
  the snapshot. `npm run build` runs it. Two strictness options are relaxed there
  only because the imported upstream sources do not satisfy them.

The generated `upstream/` must not already contain unrelated edits. The fetch
refuses to overwrite it. The pristine audit can read an existing local Git object
store with `BPANE_UPSTREAM_REPO=/absolute/path/to/checkout`; it never changes that
checkout. See [BACKPORTING.md](docs/BACKPORTING.md) for new ordered patches.

`test:linux` builds a small native Linux toolchain container. Only source (read
only) and build-cache volumes are mounted. Dependency fetching has network access;
the actual Rust tests run with networking disabled. The container's memory ceiling
is 6 GiB (`BPANE_PIPELINE_TEST_MEMORY`); the two gateway compiler processes need more
than the earlier 3 GiB on amd64. Seven explicitly registered,
ignored X11/MIT-SHM regressions run serially on a private Xvfb. A missing test is
an error, not a successful zero-test filter. Cache volumes named
`browserpane-pipeline-cargo` and `browserpane-pipeline-target` are retained for
subsequent builds; no user/production X11 socket or profile is used.

`scripts/link-bench.sh` runs the gateway's ignored viewer-link benchmark in the
same toolchain image and cache volumes: a synthetic host sends recorded-size GPU
tile batches through the real gateway path to a scripted WebTransport viewer
that acknowledges each batch, with a small cursor frame sent during the first
batch of every page and another while idle. Each network profile (`lan`,
`wan30`, `wan30-loss`, `wan30-slow`, `wan80`, `wan80-loss`; `BPANE_LINK_BENCH_PROFILES`)
is applied with `tc netem` to the container's own loopback, once per congestion
controller (`BPANE_LINK_BENCH_CONTROLLERS`). The container has no network and
only `NET_ADMIN` added, which acts on its own namespace; the host kernel must
provide the netem queueing discipline. `BPANE_LINK_BENCH_URGENT=1` tests the
urgent stream, and `SHOWS`, `BATCHES`, `TILES`, `BATCH_BYTES`, `WINDOW`,
`GAP_MS`, `PROBE_AFTER` and `INITIAL_WINDOW` (each prefixed
`BPANE_LINK_BENCH_`) change the load. It prints one `LINK_BENCH` JSON line per
run: page, acknowledgement and probe latencies, CPU per page and QUIC path
statistics. Its viewer is not a browser (its receive windows, 6 MB per stream
and 15 MB per connection, are an assumption about Chromium's), and the numbers
describe loopback in a container, not a real network or device.

## Real rendering and persistent-runtime checks

```sh
npx playwright install --with-deps chromium
export BPANE_TEST_BROWSER_PATH="$(node --input-type=module -e "import {chromium} from 'playwright';process.stdout.write(chromium.executablePath())")"
npm run test:webgl
docker build --tag browserpane-hermes:test .
npm run test:runtime
node scripts/test-runtime.ts browserpane-hermes:test playwright
npm run test:mcp
node scripts/test-viewer.ts browserpane-hermes:test
node scripts/check-idle-suspend.ts browserpane-hermes:test
docker build --tag browserpane-hermes-agent:test ./hermes
python3 hermes/check-container.py --image browserpane-hermes-agent:test
node scripts/test-compose.ts browserpane-hermes:test browserpane-hermes-agent:test
```

`test:webgl` starts its own browser/profile and checks real WebGL pixels, texture
reuse and context loss. It also exercises the auto-renderer fallback with real
canvas contexts: synthetic software metadata and initialization failures must
produce exact Canvas2D Fill/QOI/Zstd/cache/scroll pixels; complete context failure
must leave no mounted surface. It is not a GPU speed benchmark. An existing Chrome can
instead be selected with `BPANE_TEST_BROWSER_CHANNEL=chrome`; it still launches
a fresh isolated browser, never attaches to your active profile.

`test:runtime` creates UUID-labelled containers, an internal fixture network and
two fresh named volumes. It checks health and internal listener policy, shared
viewer bootstrap, actual MCP downloads/console isolation, and restored
tab/cookie/localStorage/shared files after disconnect, restart and container
recreation. It does not accept an existing container or profile path. Helpers
`verify-profile.ts` and `verify-mcp-downloads.ts` are launcher internals, not
commands for diagnosing a live deployment. Cleanup verifies exact IDs and labels
before removing only these test resources. Interrupted/killed jobs may leave
labelled test resources; inspect them before deliberate cleanup, never run a
global Docker prune against a developer's machine.

`test:mcp` starts fresh sandboxed Chromium and tests the compact engine's actual
input, stale references, cross-client epochs, replay protection, navigation,
dialogs, uploads and browser ownership. HTTP admission/session/cancellation and
pure observation/reader tests also run in `npm test`. Neither uses paid models.

For latency and context-size evidence, run the same synthetic workflow through
both separate-process MCP backends (samples and warmups are explicit):

```sh
node scripts/benchmark-mcp-baseline.ts playwright-separate 12 2 separate playwright
node scripts/benchmark-mcp-baseline.ts playwright-batched 12 2 batched playwright
node scripts/benchmark-mcp-baseline.ts compact-separate 12 2 separate compact
node scripts/benchmark-mcp-baseline.ts compact-batched 12 2 batched compact
```

Do not run competing builds during performance samples. All-row observation
includes every pagination response; targeted table summaries are measured
separately. Reports contain exact bytes and a labelled chars/4 token heuristic,
not billed-token counts or Pi hardware results. See [Pane MCP v1](docs/COMPACT_MCP.md).

`test-viewer.ts` owns a separate tmpfs-only container and fixed loopback ports
18090/TCP and 24433/UDP. It refuses an existing `browserpane-pipeline-viewer`
container. It checks complete settled RGBA against direct X11 capture, including
scroll reversals, cache loss, decode faults and actual display geometry. A
checkpoint compares only while two X11 captures around the viewer's picture are
equal; a reference that keeps changing is waited for, for at most eight seconds,
and does not use up the four comparisons. Retained
copy coverage requires nonempty GPU blits for WebGL or nonempty main-canvas
Canvas2D copies for the auto-selected backend; the separate WebGL gate remains.
The display check covers local density, fixed sizes, ownership, odd geometry and
keyboard input. Reports/screenshots contain synthetic fixtures and go into ignored
`test-results/`. Neither script may target a production browser or shared profile.

The harness starts its container with `BPANE_GATEWAY_PAUSE_HIDDEN_VIEWERS=1` and
then runs `check-hidden-viewer.ts` (`npm run test:hidden -- <container>`, by
default the harness's container). It launches its own headless Chrome over raw
CDP, because Playwright keeps its pages visible, hides the viewer behind a second
tab for `BPH_HIDDEN_SECONDS` (40 by default) with Chrome's once-a-minute timer
throttling starting after 10 s, and checks that the viewer stays on its one
connection, that nothing times out in the container's log, the presence answers,
that a hidden viewer gets no picture with the pause (and keeps getting it
without), and that the picture and a click are current soon after showing. It
accepts only a running container labelled `browserpane.test=pipeline` with
`BPANE_PIPELINE_TEST=1`, no mounts and loopback-only ports, opens one token-marked
fixture tab in it and closes only that tab.

The harness also sets `BPANE_VIDEO_STATS=1` and runs `check-video-report.ts`
last (`npm run test:video-report -- <container>`). With the same container
rules, it plays a synthetic canvas-stream video in a token-marked tab, watches
it with a real viewer and requires the `viewer video:` line for an interval
and for hiding the viewer, and the host's `page video:` line, each in its
exact shape and with counts that fit together; it waits up to 80 s for the
host's once-a-minute line. Against a container without the setting it
requires that none of these lines appear. The viewer's decoded count is
checked only where the test browser can decode H.264, and its drawn count only
where that browser also gets animation frames (a headless browser on a machine
whose display sleeps gets none; the report says which with `viewerAnimates`).

`check-viewer-status.ts` runs after it (`npm run test:viewer-status -- <container>`),
with the same container rules. It waits for a ready status line with answered
pings, stops the display host inside the test container with `SIGSTOP` for four
seconds and requires the line to say how far behind the picture is, then
continues the host and requires the line to be ready again. It always
continues the host before it ends.

Scroll setup requires one genuine viewer click witnessed by the owned page, with
content focus and no scroll displacement. Each wheel sequence then waits for its
matching host Ping/Pong acknowledgement before the existing settled-pixel checks.
Capture runs separately from input: a correct first frame does not mean startup
resize work has drained from the host input queue. These bounded readiness checks
do not replay gestures, force page scrolling, or replace the movement/pixel
assertions. Their recorded wait times are diagnostics, not a latency benchmark.
Both scroll and display child oracles run even if one fails; any failure still
fails the overall job and retains its original cause.

`check-idle-suspend.ts` owns a separate tmpfs-only container named
`browserpane-idle-suspend-check`, or the name given as its second argument. It
publishes fixed loopback ports 38090/TCP and 34433/UDP and refuses an existing
container of that name. With a 10-second `BPANE_IDLE_SUSPEND_AFTER_S` it checks:

- rest, with the container's CPU use before and during it;
- health while resting;
- that discovery does not wake the browser;
- each wake path: a tool call, concurrent calls with a bootstrap, the real
  viewer page, and a viewer that reuses its ticket;
- a stop while the browser rests.

It prints one JSON report and removes the container after checking its labels.

The Hermes integration uses a labelled no-WAN fixture network, real gateway and
deterministic fake MCP service. It verifies discovery/tool exclusions and
persistence without provider keys or paid model calls. MCP exclusions are a
usability guard, not a security boundary.

`test-compose.ts` separately checks the actual three-service Compose bundle with
unique project/token-labelled resources and dynamic loopback ports. It trusts the
disposable Caddy root only inside its Node TLS request, not in your host/browser
trust store; it checks protected routes, bootstrap, private listeners and real
Hermes discovery against the colocated browser MCP. Cleanup checks ownership.

## CI and publication

The bundle workflow checks pristine patch replay, wrapper/client correctness,
Compose configuration, real WebGL pixels and Hermes configuration. Native
`ubuntu-24.04` and `ubuntu-24.04-arm` jobs run Linux/X11 tests, build both runtime
images and run browser/MCP/profile and Hermes integrations. The amd64 job also
runs the full local viewer oracles. ARM64 hosted CI does not prove Pi thermal or
GPU behavior; the [evidence guide](docs/OPTIMIZATIONS.md) separates those claims.
The compact branch adds real MCP engine regressions and paired one-sample fixture
smokes before native builds; both native jobs test compact default and explicitly
selected legacy runtime modes. CI gates correctness, not a noisy timing threshold.

The MCP fixtures require Chromium's sandbox. Ubuntu 24.04 restricts user namespaces
for downloaded binaries, so the ephemeral GitHub-hosted JavaScript runner grants
`userns` to its exact installed test-Chromium path with a temporary AppArmor profile.
Both MCP launchers use the same full Chromium executable. The CI helper refuses
ordinary developer/self-hosted machines; it does not change global sysctls, install
a persistent system policy or pass `--no-sandbox`. Cleanup removes only the owned
profile. See [Chromium's AppArmor guidance](https://chromium.googlesource.com/chromium/src/+/main/docs/security/apparmor-userns-restrictions.md).
Local Linux contributors must provide a sandbox-capable environment deliberately;
the benchmark will fail instead of silently weakening its browser configuration.

A weekly scheduled run rebuilds and checks the pinned source with the current
distribution packages/base tags; schedules never publish. The production npm
dependency audit rejects high/critical reported issues, but is not a comprehensive
supply-chain audit. Hermes dependencies remain pinned by the upstream source/lock;
Dependabot here watches wrapper npm, actions and Docker definitions.

Pull requests use no registry login, paid API, deployment host or enterprise
secret. There is no `pull_request_target` or privileged execution of artifacts
from another workflow. Actions are commit-pinned; Dependabot proposes updates.

Only trusted pushes to this fork's `main` or validated `vMAJOR.MINOR.PATCH` tags
publish to `ghcr.io/grattis-digital/browserpane-hermes` and
`ghcr.io/grattis-digital/browserpane-hermes-agent`. Each passing architecture job
can publish a run-scoped tested staging tag. Rerunning a failed architecture job
can replace only that run/source/architecture staging tag after its checks pass.
Public `main`/version and source-SHA
multi-architecture manifests are created only if **both** jobs pass. A partial
failure can leave staging tags but cannot update those public manifests. No
images are published into the upstream project's namespace and no deployment is
performed by CI. A new fork must deliberately change that repository guard and
namespace before enabling its own publication.

Keep correctness regressions with fixes. Record benchmark hardware, exact source,
fixture and measurement boundary separately; do not encode historical Pi timings
as flaky pass/fail thresholds.
