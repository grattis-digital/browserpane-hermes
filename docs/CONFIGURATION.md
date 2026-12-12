# Configuration and operations

Run commands from the repository root. The default project name is
`browserpane-hermes`. Keep a stable project name: changing it creates different
named volumes and can look like lost data. Never run two browser or Hermes
writers against the same state volume.

## Start and configure

```sh
./scripts/setup.sh
docker compose up -d --build
./scripts/doctor.sh
```

The browser and lean Hermes images build from pinned source. No host Rust, Node
or Python installation is required. Prebuilt images are an optional future
release path, not a prerequisite or a claim that published images already exist.
Allow time and disk space for the first native ARM64 build.

The default viewer is `https://127.0.0.1:8443/browser/`, reachable only from the
Docker host. `localhost` is deliberately not the default: the page would load,
but browsers try the gateway's UDP port over IPv6 first and do not fall back to
the IPv4 address it is published on, so the viewer reports a failed handshake. Edit `.env` for explicit LAN access; see the [settings and trust
boundary](SECURITY.md#default-and-lan-settings). Setup never changes your firewall,
DNS or system certificate stores. Configure model access inside the persistent
agent volume using the [Hermes guide](HERMES.md), not Compose's public `.env`.

`BPANE_MCP_MODE=compact` is the default: six compact tools, bounded/state-reusable
observations and batched semantic input. `BPANE_MCP_MODE=playwright` selects the
original tool vocabulary on the same private endpoint. After a change, recreate
the browser service and reconnect Hermes; retain all volumes. Existing custom
tool allowlists/instructions may need adjustment and are never automatically
overwritten. See the [protocol and compatibility guide](COMPACT_MCP.md).
Compact mode defaults to `BPANE_MCP_MAX_TABS=1`: reuse the default and navigate
in place. Set an integer from 1 to 16 in `.env` to permit more tabs on an explicit
`pane_act new` request, then recreate the browser service and reconnect Hermes.
The cap counts all open Chromium pages, including human tabs and popups. Existing
tabs above a newly lowered cap stay open, but MCP cannot create another until
the count falls below it. The cap does not constrain human or site-created tabs.
Nothing closes tabs automatically. MCP requests use one shared serial queue with
at most eight waiting calls; simultaneous agent requests cannot bypass the cap.
Start large-page discovery with `pane_view {"capture":"outline"}`, then expand
observed refs. Outline/subtree/full capture ceilings are 3/5/15 seconds (not added
waits); target revalidation retains a 15-second ceiling. Input deadlines remain
unchanged. Cached `state`/`cursor` projections avoid recapture, but cannot widen
a captured scope. See [progressive capture](COMPACT_MCP.md#progressive-capture-for-large-pages).

`npm ci` installs the pinned, hash-verified Playwright snapshot extension; Docker
includes the same install hook. If installing with lifecycle scripts disabled,
explicitly run `node scripts/playwright-patch/apply.ts` before starting the server.
`npm run check:playwright` checks all seven patched files (four for scoped
snapshots, two for the bounded first attach, one for focus emulation).
Dependency drift requires requalification, not bypassing the hash check.

`BPANE_BACKGROUND_TABS=throttle` is the default: tabs in the background behave
as in an ordinary browser while the compact MCP engine is attached. Chromium
hides them, so they draw nothing and their timers run at most about once a
second, and the wrapper drops upstream's `--disable-background-timer-throttling`
and `--disable-renderer-backgrounding`. A tab that an MCP tool observes, reads,
screenshots or acts in is made visible and focused for that call and the 60
seconds after it, without becoming the selected tab. `BPANE_BACKGROUND_TABS=run`
restores the earlier behaviour: both flags, and every tab visible and focused
for as long as the engine is attached. Any other value stops the Chromium
wrapper with an error, so the browser does not start. The setting applies to the whole container; recreate the browser service
after changing it. In `BPANE_MCP_MODE=playwright` only the flags change: that
server still makes every page visible once it attaches. See
[background tabs](BROWSER_TUNING.md#background-tabs) for the measurements and
the effect on the viewer's page hints.

`BPANE_MCP_TIMINGS=1` enables one content-free JSON timing record per compact MCP
call in the browser container's bounded logs. Records contain phase durations,
counts, output bytes and stable error codes, but no URL, page text, semantic
query, selector or input value. It is off by default and has no effect in the
Playwright compatibility backend. Inspect it with
`docker compose logs browserpane`; disable it after a diagnostic run.

`BPANE_IDLE_SUSPEND_AFTER_S` lets Chromium rest after that many seconds with no
connected viewer and no MCP tool call. The default, `0`, is off. While Chromium
rests its processes are frozen and use no CPU. A viewer connecting, or the
agent's next tool call, resumes them. MCP discovery and pings do not.

- Values: whole seconds from 10 to 86400. It needs compact MCP.
- Health stays green while the browser rests, and `/healthz` adds `browser=resting`.
- The log shows one `BPANE_BROWSER_SUSPENDED` line per rest and one
  `BPANE_BROWSER_RESUMED reason=… resumeMs=…` line per wake. When the idle
  time is over and the browser still does not rest, one
  `BPANE_BROWSER_AWAKE waiting=…` line names what it waits for.
- Pages do not run while they rest, and their memory is not returned.

Read [idle suspend](IDLE_SUSPEND.md) for the trade-offs before you enable it,
then recreate the browser service.

The shared browser uses the persistent `Default` Chromium profile. A fresh
profile opens `BPANE_URL` (the bundle defaults to `about:blank`); later launches
restore the saved session without adding that URL as another tab. The check also
runs after a Chromium-process exit. Existing tabs are never automatically closed
or deduplicated, and corrupt session files are not repaired. Custom named Chromium
profiles are not part of this single-profile startup contract. Explicit `--app=`
startup retains its existing behavior without an additional positional URL.

Workflow learning is a separate opt-in in **Hermes's existing config**, not a
Compose environment flag. Enable `browserpane-workflows` and select the
`workflow_learning` toolset only for intended channels; see the
[recording controls, storage limits and accounting boundaries](WORKFLOW_LEARNING.md).
Existing installations are not auto-enabled or migrated. The feature adds no
listener and leaves the browser's six MCP tools unchanged.

The separate [supervised recipe pilot](WORKFLOW_REPLAY.md) is an explicitly invoked
`bpane-workflow` CLI, with private recipe/bindings, an exact MCP endpoint, shared
download directory and `/opt/data/workflow-runs` journal. It needs matching images
supporting optional `pane_flow.view`; the six tool names and unguarded callers
remain compatible. No Compose flag, service, listener or automatic run is added.
The independent `browserpane-replay` plugin / `workflow_execution` toolset adds
one Hermes-local execution tool. It uses `mcp_servers.browserpane.url`, optional
`plugins.entries.browserpane-replay.settings.downloads` (default `/shared/downloads`),
and fixed private `workflow-runs` / `workflow-catalog` directories under the Hermes
home. Follow the [review, registration and opt-in setup](WORKFLOW_EXECUTION.md);
the catalog contains private parameter values, unlike the redacted recorder.

Optional [workflow pacing](WORKFLOW_PACING.md) is selected per reviewed contract
with `--pacing /opt/data/report-pacing.json`; the default is `--pacing off`.
The warm tool inherits the registered policy, not ambient environment settings.
An enabled execution creates a private `workflow-pacing` ledger beside the run
journal directory (normally under `/opt/data`), shared across cold/warm restarts.
No Compose flag, browser setting, listener or automatic test delay is introduced.

For the separately opted-in V3D/X11 graphics configuration, see [GPU setup](GPU.md).
The normal commands above do not enable GPU access.

## Memory pressure and recovery

The browser and display use Docker's `unless-stopped` restart policy. An individual
renderer OOM can leave the container and browser-level health checks alive, so
that policy alone is insufficient. On cgroup v2 the wrapper samples its own
`memory.events` every five seconds. An OOM-kill counter change requests its normal
graceful Chromium/profile shutdown and container exit, allowing Docker to restart
the session. The baseline is captured before browser startup, and pre-existing
counter history does not cause a permanent restart loop. Three consecutive
counter-read failures also request recovery. Systems without readable cgroup v2
memory events log that this additional watchdog is unavailable.

Recovery never replays MCP requests or promises to retain unsaved forms/downloads.
Repeated memory-heavy page loads can still cause repeated failures; stop the
workload and inspect container/host memory rather than removing all limits.
Increasing the container limit requires host headroom and a matching persistent
Compose change. Keep browser, display, Hermes and host usage in the budget.

Compact MCP already serializes tool calls and reuses the default tab. This is
not whole-research-job isolation or a limit on post-navigation page activity.
The [workload admission plan](MCP_WORKLOAD_ADMISSION_PLAN.md) specifies the next
job-level queue, ownership and memory safeguards; it is not yet implemented.

## Managed ad blocking

The browser image already includes BrowserPane's managed AdBlock policy:
extension `gighmmpiobklfepjocnamgkkbiglidom`, installed and updated through Google's
Chrome Web Store update service, with an additional EasyPrivacy subscription.
The upstream settings suppress first-run/update pages, surveys and premium
prompts. AdBlock's default Acceptable Ads setting remains enabled; this does not
block every advertisement. No extension package is vendored or version-pinned
by this fork. Installation and updates require outbound Internet access to the
Store/download and filter-list services.

Compose gives `/tmp` a **1 GiB size ceiling**, not a RAM reservation. The previous
256 MiB ceiling prevented extension unpacking; a fresh-profile ARM64
Chromium152 / AdBlock6.45.4 check exceeded even 512 MiB while unpacking. The
browser's total memory cap remains **2300 MiB**, including tmpfs use. Initial
installation, updates and many busy tabs can still cause memory pressure. Let
installation finish before opening a heavy workload; inspect memory and OOM
events if it fails. Raising the tmpfs ceiling does not increase available RAM.
Do not copy an operator's temporary installation memory override into the
default steady-state configuration.

Extension files and settings live in `/data/profile` on the existing
`browser-data` volume, so retain that volume across restart and recreation.
After backing up an existing installation and updating the checkout, apply the
Compose change with `docker compose up -d --no-build browserpane` when using an
existing compatible image containing the policy. A mere `docker compose restart`
does not apply the new tmpfs size. This briefly interrupts the shared browser.

Verify in the **remote Chromium**, not in your local viewing browser:

1. Open `chrome://policy` and confirm `ExtensionInstallForcelist` is applied.
2. Allow several minutes on a Pi for the first download/unpack, then check
   `chrome://extensions` for enabled AdBlock with no installation errors.
3. Check AdBlock's filter-list settings for EasyList and EasyPrivacy. A policy
   entry or a healthy BrowserPane service alone is not proof of installation.

Use `docker compose exec browserpane df -h /tmp` and
`docker stats --no-stream` to inspect resource pressure without deleting the
profile or disabling the sandbox. Local synthetic qualification confirmed an
advertising-pattern request was blocked before reaching a loopback test server,
while a normal script loaded. Offline unit/capture tests and general Compose
health checks do not verify live Store installation or bandwidth savings.
See the [extension trust boundary](SECURITY.md#managed-extension-and-temporary-storage).

## Trust the viewer certificate

Follow [root-certificate export](SECURITY.md#https-trust-export-only-the-root-certificate)
first and verify that the file came from your own stack. Trusting this CA lets
its private-key holder issue certificates accepted by the affected trust store.
Install only its public certificate, never its private key.

- Debian-based clients: place one PEM certificate with a `.crt` extension under
  `/usr/local/share/ca-certificates/`, then run `sudo update-ca-certificates`.
  For this exported file, the commands are below.
  [Debian documentation](https://manpages.debian.org/bookworm/ca-certificates/update-ca-certificates.8.en.html)
- macOS: import the exported certificate in Keychain Access, open the certificate
  and use its **Trust** settings to authorize SSL trust after verification.
  [Apple documentation](https://support.apple.com/en-gb/guide/keychain-access/kyca11871/mac)
- Windows: `certutil -user -addstore Root .\caddy-root.crt` adds it to the current
  user's root store. Follow organizational policy on managed devices.
  [Microsoft documentation](https://learn.microsoft.com/en-us/windows-server/administration/windows-commands/certutil#-addstore)

```sh
sudo install -m 0644 ./caddy-root.crt /usr/local/share/ca-certificates/browserpane-hermes.crt
sudo update-ca-certificates
```

These are optional operator actions on the viewing device, not setup automation.
Browser-specific trust policies can differ, especially on managed systems;
verify the actual Chromium viewer has no certificate warning. Keep the Caddy
volume across recreation so the root does not unexpectedly change.

## Stop and back up

The following procedure targets only the default project and its five named
volumes. It fails if a service is missing, replicated, uses a different project
or points the checked path at a bind mount or different volume. Do not bypass
those checks to make it work with an unfamiliar deployment. Adapt and review
the names explicitly if you intentionally use a different project.

Run this block in one shell. It creates a new private backup directory beside,
not inside, the checkout. Stop all writers before copying; a failed backup stays
available for diagnosis and services remain stopped until you restart them.

```sh
set -eu
umask 077
check_mount() {
  container_id=$(docker compose ps -a -q "$1")
  case "$container_id" in ''|*[!0-9a-f]*) return 1;; esac
  owner=$(docker inspect --format '{{index .Config.Labels "com.docker.compose.project"}}' "$container_id")
  [ "$owner" = browserpane-hermes ] || return 1
  mount=$(docker inspect --format "{{range .Mounts}}{{if eq .Destination \"$2\"}}{{.Name}}:{{.Type}}{{end}}{{end}}" "$container_id")
  [ "$mount" = "browserpane-hermes_$3:volume" ] || return 1
  owner=$(docker volume inspect --format '{{index .Labels "com.docker.compose.project"}}' "browserpane-hermes_$3")
  [ "$owner" = browserpane-hermes ]
}
check_mount browserpane /data browser-data
check_mount browserpane /shared shared-files
check_mount hermes /opt/data hermes-data
check_mount hermes /shared shared-files
check_mount web /data caddy-data
check_mount web /config caddy-config
backup_dir=$(mktemp -d ../browserpane-backup.XXXXXX)
previous_commit=$(git rev-parse HEAD)
mkdir "$backup_dir/browser-data" "$backup_dir/hermes-data" "$backup_dir/shared-files" \
  "$backup_dir/caddy-data" "$backup_dir/caddy-config"
docker compose stop browserpane hermes web
docker compose cp browserpane:/data/. "$backup_dir/browser-data"
docker compose cp hermes:/opt/data/. "$backup_dir/hermes-data"
docker compose cp browserpane:/shared/. "$backup_dir/shared-files"
docker compose cp web:/data/. "$backup_dir/caddy-data"
docker compose cp web:/config/. "$backup_dir/caddy-config"
printf '%s\n' "$previous_commit" > "$backup_dir/source-commit.txt"
if [ -f .env ]; then cp .env "$backup_dir/compose.env"; fi
printf 'Private backup: %s\n' "$backup_dir"
```

This backup contains credentials and CA private keys: protect it, encrypt any
off-host copy and never upload it to an issue or source repository. Inspect the
copy and test restoration into a separate, isolated project before relying on
it. Preserve UID/GID10000 for restored browser/Hermes/shared files; Caddy uses its
own ownership. Do not restore over a running or newer profile automatically.

To resume without upgrading: `docker compose up -d --no-build`.
Do not add `-v` to `docker compose down`; that deletes persistent volumes.

## Upgrade and image rollback

Back up first and ensure `git status --short` is clean. Retain the current local
images before building replacements; these tags are local safeguards, not registry
publications. Replace `REVIEWED_COMMIT_OR_TAG` with the release or commit you have
reviewed. Keep `.env` and the named volumes unchanged.

```sh
previous_commit=$(git rev-parse HEAD)
docker image tag browserpane-hermes-browser:local browserpane-hermes-browser:rollback
docker image tag browserpane-hermes-agent:local browserpane-hermes-agent:rollback
docker compose stop browserpane hermes web
git fetch origin
git switch --detach REVIEWED_COMMIT_OR_TAG
docker compose build --pull
docker compose up -d --no-build
./scripts/doctor.sh
```

If the new images fail and the persisted data remains compatible, use the same
shell's saved `previous_commit` (also recorded in the backup) to restore the prior
source configuration and image tags without deleting volumes:

```sh
docker compose stop browserpane hermes web
git switch --detach "$previous_commit"
docker image tag browserpane-hermes-browser:rollback browserpane-hermes-browser:local
docker image tag browserpane-hermes-agent:rollback browserpane-hermes-agent:local
docker compose up -d --no-build
./scripts/doctor.sh
```

An older Chromium or Hermes may not accept state migrated by a newer release.
Image rollback is not data rollback. In that case stop and plan a separate
restore from the stopped-writer backup; never overwrite the newer data blindly.
Do not prune the rollback images until the upgrade is qualified.

## Video mode

`BPANE_H264_MODE` in `runtime/host-runtime.env` selects how H.264 is used:
`video_tiles` (the bundle's value and the default when unset) encodes only a
detected video region and keeps the rest of the page as lossless tiles, `always`
encodes the whole screen, and `off` disables video. An unrecognised value now
falls back to `video_tiles` with a warning in the browser log; it previously
selected `always`.

When the viewer loses video data it keeps the last good picture and resumes at
the encoder's next keyframe instead of showing corrupted frames. In CPU mode
the software encoder writes a keyframe every quarter of a second of pictures
and at least every eighth picture (`BPANE_H264_GOP` sets another count). A
larger keyframe interval lengthens that pause.

In CPU mode the software encoder grabs the video region `BPANE_FPS` times a
second (`runtime/host-runtime.env`, 1 to 240) on its own clock, whether or not
the video showed a new picture, and encodes every grab. The bundle sets `30`;
upstream's file sets `60`, at which a video of 24 or 30 frames a second is
encoded, sent and decoded 60 times a second. At `30`:

- a video of up to 30 frames a second keeps its rate, and the device encodes
  and the viewer decodes half as many pictures;
- a video of 50 or 60 frames a second is shown at 30;
- a keyframe comes every 8 pictures (about 0.27 s) instead of every 15
  (0.25 s);
- the grab and the video run on separate clocks, so now and then one picture
  of a 30 frames-a-second video is grabbed twice and its neighbour not at all.
  In a local run that was about one picture in forty.

Set `BPANE_FPS=60` there and recreate the browser container for the earlier
behaviour. GPU mode does not use it: its hardware encoder takes at most 30
pictures a second. The figures are in
[GPU_LIVE_TEST.md](GPU_LIVE_TEST.md#where-video-frames-are-lost); they come
from local synthetic runs, not from a Raspberry Pi.

The video region follows the tab the browser window shows. Two settings, both
in `.env` and both off by default, help when video does not arrive:

- `BPANE_VIDEO_STATS=1` (browser and, in GPU mode, display service; default
  `0`) logs once a minute what the video hint probe did and what the page's
  own video element counted, and in GPU mode what the host did with each hint
  and where the capture worker stopped a region short of the encoder, plus one
  line of each at the end of a session. It also logs what each viewer says it
  received, decoded and drew, beside what the gateway sent it: one line every
  ten seconds while video arrives and one when the viewer's page is hidden.
  The lines hold counts, sizes and milliseconds only. Any value other than `1`
  leaves them off.
  [GPU_LIVE_TEST.md](GPU_LIVE_TEST.md#where-video-frames-are-lost) explains
  each field and how to read them in order.

  The viewer sends its report whether or not the setting is on (about a
  hundred bytes every ten seconds, only while video arrives); a gateway
  without the setting drops it. An embedding page can switch it off with the
  session option `reportVideoStats: false`. Build the viewer and the gateway
  from one checkout: a gateway without patch `0059` does not know the report.
  For the bundle's viewer it passes each one to the host, which logs
  `failed to decode message` at `warn` and ignores it; for a viewer that
  negotiated the protocol it ends the connection, as for any frame it does
  not know.
- `BPANE_CDP_HINT_HOLD_MS` (browser service, `0` to `3000`, default `0`): when
  the front tab is too busy to answer the probe twice in a row, its last video
  region is kept for up to this many milliseconds after its last answer
  instead of being withdrawn at once. A lab setting: a region that moved while
  the page could not answer stays where it was for that long. `0`, an empty
  value or a non-number changes nothing; larger values are capped at 3000.

`BPANE_CDP_MIN_VIDEO_WIDTH`, `BPANE_CDP_MIN_VIDEO_HEIGHT` and
`BPANE_CDP_MIN_VIDEO_AREA_RATIO` in `runtime/host-runtime.env` size the regions
of the CPU capture path only; GPU mode does not read them.
`BPANE_VIDEO_CLICK_ARM_MS` in the same file changes nothing: no component of
this bundle acts on it.

## Viewer link (QUIC)

Three gateway settings tune the link to the viewer, for remote viewers in
particular. They are read from the browser container's environment, for example
an `environment:` entry in a Compose override; nothing in the bundle sets them,
and unset they keep the previous behaviour. They were measured on emulated
links, in LAN runs on one Raspberry Pi 4 and in one remote session; see
"Viewer link under delay and loss" in [OPTIMIZATIONS.md](OPTIMIZATIONS.md) for
what was and was not measured.

| Variable | Values | Default | Effect |
| --- | --- | --- | --- |
| `BPANE_GATEWAY_QUIC_CONGESTION` | `cubic`, `bbr`, `new-reno` | `cubic` | Congestion controller for what the gateway sends. `bbr` is the transport library's BBR, which the library itself marks experimental: it does not halve its rate on each lost packet, which the benchmark shows matters on a lossy path, but it also never shrinks its window on loss, so on a path with little buffer it can send bursts faster than the path takes them. It governs only what the gateway sends; input from the viewer is not held by it. In one remote trial it coincided with second-long pauses about once a minute; see `docs/OPTIMIZATIONS.md`. |
| `BPANE_GATEWAY_QUIC_INITIAL_WINDOW` | 2400 to 4194304 bytes | the controller's (12000 for `cubic`/`new-reno`, 240000 for `bbr`) | How much the gateway may send before the first acknowledgements, which shapes the first page after a connect or reconnect on a long round trip. An invalid value stops the gateway at start. |
| `BPANE_GATEWAY_QUIC_URGENT_STREAM` | `1`/`0` (also `true`/`false`, `on`/`off`) | `0` | Cursor and audio frames go on a second stream that QUIC sends before queued tile bytes, so they no longer wait behind a page's tiles or a lost tile packet. Only viewers that ask for it get one (the bundled viewer from patch `0046` on); others are unaffected. |

The urgent stream changes ordering only between the pointer/audio frames and
everything else; each keeps its own order. On a loss at the very start of a
connection, a pointer shape sent on the urgent stream can arrive before the
older shape the gateway replays to a joining viewer on the main stream, which
then shows until the pointer shape next changes.

If the urgent stream cannot be opened within a second, or fails later (the
viewer stops, resets or drops it, a write to it fails, or the viewer leaves 256
of its frames unsent because it does not read the stream), the gateway logs one
warning, `urgent stream given up; cursor and audio continue on the main
stream`, with the reason, resets that stream and sends the viewer's cursor and
audio frames on the main stream for the rest of the connection. Frames still
queued for the urgent stream at that moment are dropped; the rest of the
viewer's output is unaffected. Before patch `0052` any of these ended that
viewer's whole connection, logged at `warn` only as `browser read error: not
connected` (or `bounded egress lane full` for the unread stream), and the
viewer reconnected. The viewer cancels a stream it stops reading, so the
gateway learns of it at once.

The viewer also reconnects, from patch `0052`, when it can no longer read its
main stream: a read error, a frame it cannot parse or a frame handler that
throws. Before, it logged `[bpane] stream read error` to the browser console
and stopped reading while staying connected: the picture froze and, in GPU
mode, acknowledgements stopped, with nothing logged by the gateway. This is
independent of the settings above.

All three settings were switched on together for a trial on one Raspberry Pi
in GPU mode with tile groups; a few seconds after a remote connect the picture
froze and input appeared to have no effect while the connection stayed open,
and they were switched off again. Tests in Chromium ruled out the urgent
stream ending the viewer's output as the cause and reproduced the symptoms
with the viewer's main-stream reader stopping, which `0052` turns into a
reconnect; what made it stop in the trial is not known (see "Viewer link under
delay and loss" in [OPTIMIZATIONS.md](OPTIMIZATIONS.md)). Turn the settings on
one at a time, and check the gateway's warnings and the viewer's console,
before relying on them.

## Hidden viewers

From patch `0053` the viewer tells the gateway when its tab is hidden
(another tab in front, the window minimised and, where the browser reports
it, the window covered or the screen locked) and when it is shown again, and it connects with `hidden=1` when it starts hidden. The message
is sent from the browser's `visibilitychange` event itself, not from a timer.
What the gateway does with it is a setting, read from the browser container's
environment like the [link settings](#viewer-link-quic):

| Variable | Values | Default | Effect |
| --- | --- | --- | --- |
| `BPANE_GATEWAY_PAUSE_HIDDEN_VIEWERS` | `1`/`0` (also `true`/`false`, `on`/`off`, `yes`/`no`) | `0` | A hidden viewer gets no picture (tiles and video); its sound, pointer shape, clipboard and session messages continue and its input still works. The gateway's 15-second heartbeat does not apply to it, because a hidden page may run its own pings only once a minute and may fall behind in answering the gateway's; its QUIC connection decides instead (the gateway sends a keep-alive every 3 s and the connection ends after 30 s without an answer from the viewer's browser). While no connected viewer can see the picture, because all are hidden or none is connected, the host captures nothing: in CPU mode the tile loop looks every 100 ms whether that changed, in GPU mode the capture worker returns its leases and waits, without acknowledgement timeouts or retries. A viewer that is shown again gets a full refresh, and capture resumes. |

Unset, the gateway behaves as before and only counts the hidden viewer as not
present (below). Viewers that never say they are hidden (built before `0053`,
or embedded with `announceVisibility: false`) count as visible and are treated
as before. A viewer from `0053` on, against a gateway without it, has its
message passed to the host, which logs `failed to decode message` at `warn`
once per hide or show and ignores it.

In GPU mode the setting needs the capture worker of the same source: the
picture pause is a new command to the worker, and an older worker stops on an
unknown command, which restarts the display generation. With the setting off
the gateway never sends it. Build and deploy the browser and display images
together, as for every GPU change (see
[paired components](GPU_LIVE_TEST.md#paired-components)).

What it fixes, what was measured and what was not are in "Hidden viewers" in
[OPTIMIZATIONS.md](OPTIMIZATIONS.md); the GPU worker's part is in
[GPU_LIVE_TEST.md](GPU_LIVE_TEST.md#hidden-viewers).

### Viewer presence

The gateway answers, on its existing admin listener inside the browser
container (loopback, port 8932, never published), whether anyone is watching:

```sh
docker compose exec browserpane curl -fsS http://127.0.0.1:8932/viewer-presence
# {"viewers":1,"present":0}
```

`viewers` is the number of connected viewer connections (a recording client
counts as one); `present` is how many of them can see the picture, because
they did not say they are hidden, or were sent sound in the last three
seconds. A hidden tab that plays sound is therefore present; with the host's
silence gate (`BPANE_AUDIO_SILENCE_GATE`, on by default) sound is sent only
while it is audible, and with the gate off every viewer that receives audio
counts as present. Both are `0` with no viewer. The answer is the same with
or without the pause setting, needs no token and gives counts only; a peer
that is not loopback gets `403`. It is meant for local supervision, such as
suspending the GPU when nobody is watching; reading it once a second costs a
lock and a sum over the connected viewers.

## Tile encoding

Changed content that is not video leaves as lossless 64×64 tiles. In CPU
mode `BPANE_TILE_CODEC` in `runtime/host-runtime.env` picks the image
encoding of a tile: `zstd` (the bundle's value) compresses each tile's raw
pixels, `qoi` (the default when unset) uses QOI. GPU mode always sends the
Vulkan worker's QOI and ignores it.

`BPANE_TILE_GROUP=zstd` (off by default; unset, empty or `off` keeps it off,
`zstd-all` is described below, anything else is ignored with a warning)
makes the host send the tile
commands of each batch in compressed groups. Every tile stays the same bytes
and pixels; the viewer offers groups when it connects and the gateway expands
them for any viewer that did not. Add it to `runtime/host-runtime.env` and
recreate the browser container; it applies to CPU and GPU mode. In CPU mode
pair it with `BPANE_TILE_CODEC=qoi`: over zstd tiles it gains almost nothing.

On the screenshots of the offline study (means per content class), groups
made full frames of new content 0.33 to 0.84 of the CPU host's QOI bytes in
CPU mode, and in GPU mode 0.30 to 0.83 of them instead of 1.12 to 1.77, on
all but a street map, when every tile is grouped. They cost host CPU (one to
two milliseconds per 1920×1080 frame on average and up to seven on a laptop
core, assumed four to eight times that on a Pi 4) and viewer time to expand.
Whether that pays depends on whether the link or the devices limit a
session: try it on the link you use. See [tile encoding](TILE_ENCODING.md)
for the numbers, what was measured and what a hardware run should compare.

In GPU mode `zstd` sends dense tiles (QOI images of 1.5 bytes a pixel or
more: photographs, maps) as they are, between the groups, as soon as they
arrive; text and code are grouped as before. `BPANE_TILE_GROUP=zstd-all`
groups dense tiles too, as the first version of the setting did: fewer bytes
on photo pages (about 0.74 instead of 0.90 of the worker's plain QOI in the
study) for four to five times the host's and the viewer's time on them, which
on a wired LAN cost update rate on a photo gallery. Consider it only on a
link slower than about 100 Mbit/s, and measure. In CPU mode `zstd` and
`zstd-all` are the same.

## Troubleshooting

| Symptom | Checks |
| --- | --- |
| Page opens, viewer reports "Opening handshake failed" | If `VIEWER_HOST` is `localhost`, set it to `127.0.0.1` (or the LAN IPv4 address), recreate the services and open that address. Otherwise check UDP reachability of `GATEWAY_PORT` as below. |
| Page opens, viewer keeps reconnecting | Confirm the client resolves `VIEWER_HOST` correctly, trusts the HTTPS certificate, supports WebTransport, and can reach `GATEWAY_PORT` over UDP. A TCP-only proxy cannot carry it. |
| Certificate warning after recreation | Confirm the original `caddy-data` volume/project name is still used. Check hostname and clock. Do not bypass certificate verification. |
| Slow Pi input or high CPU | Start with Auto or 1280×720 capture, one controlling viewer, and close busy tabs/video. Higher capture resolutions require more work; local HiDPI is not Chromium zoom or GPU enablement. Inspect `docker stats --no-stream` before changing limits. |
| Pages load slowly with many tabs open | While the MCP engine is attached, Chromium treats every tab as visible, so background tabs keep running their timers and animations at full rate; Chromium's background throttling does not apply. Close tabs that are not needed. See [browser tuning](BROWSER_TUNING.md). |
| Log shows `Compact MCP attach attempt … timed out` or `open pages have not answered yet` | The MCP engine's first attach after a start. A tab that is busy, shows a dialog, crashed or was discarded no longer holds it; it joins when it answers, and the viewer can be used to dismiss the dialog or close the tab. Timed-out attempts mean the browser itself did not answer; after three (97 s) the container restarts. The counts in the line are target types, never addresses. See [first attach](BROWSER_TUNING.md#first-attach). |
| The first tool call or viewer connection after a quiet period is slower, or a page has lost its connection | `BPANE_IDLE_SUSPEND_AFTER_S` is set and the browser was resting. Look for `BPANE_BROWSER_RESUMED … resumeMs=` in the log. Set a longer idle time, or `0` to switch it off. See [idle suspend](IDLE_SUSPEND.md). |
| Browser unhealthy or repeatedly starting | Run doctor, then inspect `docker compose logs --tail=100 browserpane` privately. Check memory pressure, disk space, writable UID10000 volumes and host support for the strict Chromium sandbox. |
| GPU mode is slow and the log says `BPANE_GPU_FALLBACK` | The GPU device stopped completing jobs and the browser runs in software rendering until the host is rebooted (`gpuFallback` in doctor, `gpu-fallback=` in `/healthz`). `BPANE_GPU_STALL_FALLBACK=0` in the GPU layer's environment switches this off. See [stalled device](GPU_LIVE_TEST.md#stalled-gpu-device). |
| GPU mode logs `BPANE_GPU_START_BACKOFF` | A GPU-configured start did not become ready and the container waits, 10 seconds up to five minutes, before it is restarted. Read the lines before it; check the device mapping, its groups and the display container. |
| AdBlock policy exists but extension is missing | Confirm the recreated container has the 1 GiB `/tmp` ceiling, outbound Store/filter access and memory headroom. Wait for installation and verify `chrome://extensions`; policy presence alone is insufficient. |
| Hermes is healthy but cannot answer | Health proves its process, not a configured provider or paid-model access. Follow `docs/HERMES.md`; verify the selected model and MCP discovery separately. |
| Downloads arrive unexpectedly | Only place intentional transfer files in `/shared/downloads`; keep logs and generated diagnostics in `/shared/mcp-artifacts`. |
| State appears empty | Check project name and actual named-volume mounts before creating, deleting or copying anything. |

Logs may contain browsing URLs or tool output. Do not post them unredacted.
No operation in this guide requires exposing CDP/MCP/admin ports, mounting the
Docker socket, enabling GPU devices or disabling Chromium's sandbox.
