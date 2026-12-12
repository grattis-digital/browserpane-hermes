# Idle suspend: Chromium rests while nobody uses it

`BPANE_IDLE_SUSPEND_AFTER_S` is an opt-in setting. When it is unset or `0`,
nothing changes. When it is set to N seconds, Chromium rests after N seconds
with no viewer connected and no MCP tool call. Resting means the browser's
process tree is frozen, so it uses no CPU. It wakes by itself when a viewer
connects or the agent calls a tool. The viewer server (8090), the MCP server
(8931), the gateway, the display and the health checks keep running throughout,
so clients and health checks keep getting answers. The cost is a slower first
answer after a rest.

```sh
# .env
BPANE_IDLE_SUSPEND_AFTER_S=300   # whole seconds from 10 to 86400; 0 is off
```

Then recreate the browser service with the same Compose files as usual (for
example `docker compose up -d`).

The setting needs `BPANE_MCP_MODE=compact`, the default, because only the
compact engine's tool calls pass the wake gate. The startup settings check
refuses any other combination, and any value outside the allowed range.

## What happens

A small controller process (`server/idle-suspend/entry.ts`) starts last, and
only when the setting is above 0. It asks the gateway how many viewers are
connected to this bundle's session. While the browser runs, it asks every
quarter of the idle time, but never more often than every 2 s or less often than
every 15 s. While the browser rests, it asks every 2 s. The browser rests once
all of these hold for the whole idle time:

- the gateway reports no present viewer: none whose tab is visible and none
  that was sent sound in the last seconds (if it cannot answer, the browser
  stays awake);
- no MCP tool call has started or ended;
- no tool call, download or MCP attach is in progress (each holds the browser
  awake while it runs);
- DevTools on 9222 and the MCP engine on 8931 both answer. This keeps a rest
  out of start-up, out of an engine restart and out of the GPU start gate.

To rest, the controller reads Chromium's PID from the file the browser wrapper
writes. It checks that the PID belongs to Chromium and is not a zombie. It then
sends `SIGSTOP` to that process and each of its descendants, found through
`/proc` parent links, repeating the walk until no new child appears. The PIDs
are recorded in `/tmp/bpane/browser-resting`, and one line is logged:

```text
BPANE_BROWSER_SUSPENDED idleSeconds=300 processes=11; Chromium rests until a viewer connects or the agent calls a tool
```

Nothing else in the container is signalled. That covers the display host
`bpane-host`, Xorg, PipeWire, the gateway, the MCP engine and Chromium's crash
handler, which is reparented to init. The container shares one process group,
so the controller signals PIDs one by one, never a group.

To wake, the controller sends `SIGCONT` to the recorded processes, plus any
stopped descendant that appeared since. It waits until DevTools answers again,
removes the marker, and logs:

```text
BPANE_BROWSER_RESUMED reason=tool resumeMs=3 restedSeconds=412
```

`reason` is one of:

- `tool`: an MCP tool call;
- `download`: a download held the browser awake;
- `attach`: an MCP engine (re)attach;
- `viewer`: a viewer's bootstrap request;
- `viewer-connected`: a viewer reached the gateway without a new bootstrap;
- `browser-exited`: the frozen browser vanished;
- `shutdown`: a container stop.

`resumeMs` is the time from the first signal until DevTools answered.
`devtools=unanswered` is appended when DevTools did not answer within 10 seconds.

When the idle time is over and the browser still does not rest, the controller
says what it waits for:

```text
BPANE_BROWSER_AWAKE idleSeconds=300 waiting=not-ready; Chromium does not rest: DevTools or the MCP engine does not answer
```

`waiting` is one of:

- `presence`: the gateway cannot tell whether a viewer is present;
- `hold`: a tool call, a download or an MCP attach is in progress;
- `not-ready`: DevTools on 9222 or the MCP engine on 8931 does not answer;
- `no-browser`: the wrapper's PID file names no running Chromium.

The line is written once per idle period and once more when the cause changes.
A tool call, a viewer's bootstrap or the end of a hold starts a new idle
period. A present viewer writes no line: it restarts the idle time, so the
rest is never overdue while it is there. `/viewer-presence` on the gateway's
loopback port shows that case.

### Wake paths

| Path | Trigger | Wait |
| --- | --- | --- |
| MCP `tools/call` | The compact engine asks the controller before running the call, and holds the browser awake until the call settles | The call waits for the resume |
| Viewer `POST /bootstrap` | The viewer server wakes the browser before it issues the connect ticket, and adds the time the resume took to its answer (`wokeMs`, 0 when the browser was awake) | The bootstrap waits for the resume; the viewer's status line then reads "waking the browser…" until the first picture. In GPU mode a bootstrap that finds another viewer connected gets no ticket and wakes nothing |
| Viewer reconnecting with an earlier ticket (tickets stay valid for about five minutes) | The controller sees the gateway's count go above zero; it looks every 2 s while the browser rests | Up to about 2 s, during which the viewer shows the last picture |
| Download | Each download holds the browser awake until it is saved | None |
| MCP engine attach (start or restart) | Holds the browser awake for the attach | None |

`initialize`, `tools/list`, `ping` and session deletion never wake the browser.
They do not touch it.

Wakes are safe when several arrive at once. Wakes that arrive together, or
while a resume is still waiting for DevTools, share that one resume. A wake that
arrives while a rest is being decided cancels the rest. Freezing and thawing
each happen within one turn of the controller's event loop, so no wake is
handled between the first and the last signal. A tool call or bootstrap goes
ahead without the controller in two cases: at once when its socket does not
exist, or after at most 30 s when it does not answer. The unit tests cover these
orders:
`test/idle-suspend-controller.test.ts`, `test/idle-suspend-socket.test.ts` and
`test/idle-suspend-gate.test.ts`.

### What keeps working while the browser rests

| Component | While resting |
| --- | --- |
| Docker health check (`runtime/healthcheck.sh`) | The marker stands in for the DevTools probe; the agent socket and `/healthz` are still checked. A rest that starts during the probe is checked once more |
| `/healthz` | The marker exists *and* the controller confirms `resting`, so DevTools is not asked. MCP and the gateway are still asked, and the body gains ` browser=resting` |
| `watch-gpu.sh` (GPU mode) | Skips its check while the marker exists, and does not count a check that a rest interrupted. Three failed checks after a resume still end the session |
| `watch-x11.sh`, GPU capture health | Unaffected: they ask the X server and the capture supervisor, which keep running. A static screen is healthy |
| Memory watchdog | Unaffected. A frozen tree allocates nothing. An OOM kill of a frozen process still triggers the usual recovery |
| MCP engine | Its CDP connection stays open (the browser is stopped, not gone). Tool calls wake the browser first, so Playwright's timeouts never run against a frozen browser |
| `bpane-host` | Once a viewer has started its session, its DevTools video-hint probe can log `video hint probe delayed; trying one bounded refresh` once per rest. It then backs off until the browser answers again. Capture of the unchanged screen continues |
| Gateway, viewer server | Unaffected |
| Xorg | Buffers the frozen browser's unread events; it does not disconnect a client that stops reading |
| Audio | A page playing sound to nobody stops when the browser rests; PipeWire keeps running |
| Container stop | `start.sh` continues the frozen processes before it asks Chromium to close its profile; the controller does the same when it sees the stop marker |

## Why freeze, and not stop

Three ways for Chromium to stop costing CPU were measured locally. The setup
was an Apple Silicon Mac, arm64 Docker, CPU (software) rendering, a busy
synthetic page and no viewer. These figures are not Raspberry Pi results.

| Option | CPU while resting | Back to a first tool call | Cost |
| --- | --- | --- | --- |
| Freeze the process tree (`SIGSTOP`) | 16.4 % → 0.5 % of one core | DevTools answers in 16–28 ms; a page evaluates in 24–52 ms; a tool call in 14 ms end to end | Memory stays allocated (about 400 MiB in this test) |
| Stop Chromium and start it again | Lower memory (230 MiB low point) | About 2.1 s to the first answered tool call, and the MCP engine restarts | In-page state (scroll, forms, media, script state) is lost; tabs reload from the session |
| `Page.setWebLifecycleState` frozen | No change on the visible tab (15.4 %) | — | None |

The cgroup v2 freezer would freeze the browser without signalling its
processes one by one, but it needs a writable cgroup. The container's cgroup
mount is read-only and must stay that way.

Freezing is the default, and only, stage. Stopping Chromium after a much longer
rest would also return its memory. It is not implemented: it would lose
in-page state and add a second, slower wake path.

## Trade-offs

- **The first call after a rest is slower.** Locally the resume took a few
  milliseconds. On a Raspberry Pi it has not been measured yet (see below). A
  frozen page also has to catch up on timers and network events when it wakes.
- **Pages do not run while the browser rests.** Timers, animations, media, web sockets
  and service workers stop. A site can drop a connection that stayed silent for
  too long. Chat or mail pages can look offline until they reconnect, and a
  page playing audio to nobody falls silent. A download holds the browser awake
  from the moment the MCP engine sees it until it is saved. The engine watches
  every tab, including the ones a person opened in the viewer. An upload, or any
  other long page request, has no such hold beyond the tool call that started
  it. If it outlasts the idle time with no viewer connected, it pauses until
  the next wake, and the remote site may give up on it. Choose an idle time
  longer than the longest transfer you expect.
- **Memory is not returned.** Resting saves CPU and power, not RAM.
- **Resting has its own small cost.** While the browser rests, the controller
  asks the gateway about viewers every 2 s. Locally, the controller and the
  gateway answering it used about a quarter of a percent of one core. That is
  more than an idle `about:blank` page uses, so the setting helps only when the
  open pages keep working: animations, timers, video, ads, pages that poll.
- **A viewer reconnecting without a bootstrap** sees the last picture for up to
  about 2 s before the browser runs again. The bundled viewer always asks for a
  bootstrap, so this applies only to a client that reuses a ticket.
- **Presence is the gateway's count of viewers that can see or hear.** A viewer
  tab left open in the background, with no sound playing, does not keep the
  browser awake. When it is shown again the gateway counts it as present at
  once, and the presence poll wakes the browser within about 2 s; until then
  the viewer shows the last picture. A viewer that never says whether it is
  visible (an older page) counts as visible. See
  [hidden viewers](OPTIMIZATIONS.md#hidden-viewers-patches-0053-0054).
- **Extension updates and other background browser work** wait until the next
  wake.
- **The controller is trusted like the browser.** It runs as the same user as
  Chromium. Chromium's sandboxed renderers cannot reach its socket. Its socket
  can keep the browser awake or wake it, never freeze it. See
  [SECURITY.md](SECURITY.md#private-control-interfaces).

## Presence: one function

Presence lives in `GatewayPresence.viewers()` in
`server/idle-suspend/presence.ts`. It asks the gateway's loopback admin
listener (8932) for `/viewer-presence` and uses its `present` count: viewers
whose tab is visible, or which were sent sound in the last 3 s. One request
per poll.

A gateway without that route, or a reply without a usable count, makes it ask
the older way for 30 s before it tries the route again: it lists the sessions
with the gateway's own admin token, keeps this bundle's session (label
`application=browserpane-hermes`, not stopped) and sums `browser_clients` from
that session's status, which counts every connected viewer, visible or not.
It answers `undefined` (unknown: stay awake) whenever the gateway cannot tell.

The local evidence below was measured with the older count, before the route
existed; the route itself is covered by the gateway's tests and by
`test/idle-suspend-presence.test.ts`, and the two together have not been run
in a container yet.

## Local evidence

All figures come from local synthetic runs. The setup was an Apple Silicon Mac
with arm64 Docker, CPU (software) rendering, one disposable container per run
and a busy synthetic page. Unrelated containers were running on the same Docker
host. These are not Raspberry Pi, GPU-mode or CI results.

`node scripts/check-idle-suspend.ts IMAGE [NAME]` repeats the run below. It
builds nothing, creates one labelled container with loopback-only ports and
tmpfs storage, and removes it again. It needs the host Playwright Chromium.

One run with a 10 s idle time and the final code:

| Check | Result |
| --- | --- |
| Busy page, no viewer, awake | 20.1 % of one core: renderer 11.6 %, Chromium GPU process 5.1 %, MCP engine 1.4 %, Xorg 1.2 % |
| Same page, resting (first 10 s) | 0.5 %: MCP engine 0.4 %, controller 0.1 %, gateway 0.1 % |
| Resting 30 s, after a viewer had connected and left | 1.1 %. The display host keeps its session, and its audio capture, after the last viewer leaves: MCP engine 0.3 %, audio capture 0.2 %, `bpane-host` 0.2 %, PipeWire 0.2 % |
| Rest after the last activity | 6–11 s, with a 10 s idle time, 11 processes frozen each time |
| Health while resting | `healthcheck.sh` passed and `/healthz` ended in `browser=resting` at every rest; every Docker health check after start-up passed |
| `initialize`, `tools/list`, `ping` while resting | The browser stayed resting |
| Tool call while resting | `pane_tabs` answered in 31 ms, of which 9 ms was the resume |
| Three tool calls (three sessions) and a bootstrap at once | All four succeeded in 16–21 ms, with one shared resume |
| Real viewer page while resting | Connected in 455 ms. The bootstrap woke the browser (3 ms) before the viewer connected, and it did not rest during the 18 s the viewer stayed |
| Viewer reusing its ticket, no bootstrap | Connected in 53 ms to the resting browser. The presence poll woke it 1.7 s later (`reason=viewer-connected`) |
| `docker stop` while resting | 2.4 s, with no `Browser shutdown fallback` line |
| Browser or engine loss across the run | None. `bpane-host` logged `video hint probe delayed` once or twice per run |

Resting only pays off when the open page does work. Measured on an
idle `about:blank` page with no viewer, one minute each, per process:

- awake, with the setting off: about 0.55 % of one core in total, of which 0.33 %
  was the MCP engine and about 0.2 % was Chromium;
- resting: about 0.8 %. The controller's presence polls used 0.17 %, and the
  gateway answering them about 0.1 %.

So with nothing running in the page, resting costs about a quarter of a percent
more than it saves.

The CPU figures change from run to run. In earlier runs, the same busy page
used 17–33 % awake and 0.5–2.9 % resting; some of those runs used an earlier,
costlier presence poll.

The check ran five times; two of those runs stopped early on faults in the
check itself, since fixed. Across all five, the resume itself, from the first
signal until DevTools answered, took 2–69 ms. In one of those runs, the display
host logged about half a second of `GetImage failed` capture warnings. This
happened as the first viewer connected right after a bootstrap wake. It was not
seen in the other runs, or with an image without this change. The cause is not
established.

A separate run kept the browser resting for 925 s with the busy page open. It
used the build just before the cheaper presence poll.

- `healthcheck.sh` passed every minute, and Docker reported the container
  healthy throughout.
- MCP's CDP connection stayed open.
- The first calls afterwards, `pane_tabs` and then an outline `pane_view`,
  succeeded in 472 ms together. The resume took 65 ms.
- The container did not restart.

## First run on a Raspberry Pi

One Raspberry Pi 4 on a wired LAN, a disposable render-pilot session at
1920×1080 with a 10 s idle time, once in CPU mode and once in GPU mode
(`restCheck`, see `scripts/render-pilot/README.md`). After its workloads the
pilot's viewer left for 36 s and returned.

| | CPU mode | GPU mode |
| --- | --- | --- |
| Processes frozen | 11 | 13 |
| Docker health and `/healthz` while resting | healthy, `browser=resting` | healthy, `browser=resting` |
| Rested before the viewer returned | 27 s | 26 s |
| Resume (`resumeMs`, `reason=viewer`) | 52 ms | 34 ms |
| Returning viewer connected at its size | 247 ms | 218 ms |
| Full pixel comparison after the return | matched | matched |

In GPU mode the pilot's GPU status check passed after the return, the V3D
device kept completing jobs, and the capture worker logged its pause and its
full refresh with no acknowledgement timeout.

That is one run per mode with a still page and a short rest. It does not cover
a page that is drawing when it is frozen, rests of many minutes, a wake by a
tool call on the device, repeated cycles, or the persistent profile; the
checklist below still applies to those.

## Raspberry Pi checklist

Beyond that first run, nothing here was run on a Pi. Use a disposable test session, not the
live profile. Run the steps once in CPU mode, then again with the GPU layer.
Run every `docker compose` command with the same Compose files that started the
session. Check each step in order:

1. Set `BPANE_IDLE_SUSPEND_AFTER_S=60` and recreate the browser service.
2. Startup: `docker compose logs browserpane | grep -E 'Idle suspend ready|BPANE_GPU_FALLBACK'`.
   Expect one `Idle suspend ready` line, and no fallback line on a healthy
   device.
3. Close every viewer and leave the agent idle. Within about 75 s, expect
   `BPANE_BROWSER_SUSPENDED … processes=N`.
4. Measure `docker stats --no-stream browserpane` a few times, both before the
   rest (with a busy page open) and during it. Record CPU % and memory.
5. Keep it resting for at least 10 minutes. Then confirm:
   - `docker inspect --format '{{.State.Health.Status}}' <container>` is `healthy`;
   - `docker compose exec browserpane curl -fsS http://127.0.0.1:8090/healthz`
     ends in `browser=resting`;
   - `watch-gpu.sh` has not exited (the container has not restarted);
   - the GPU display container is still healthy.
6. Wake it with a tool call from Hermes, for example "list my browser tabs".
   - Record `resumeMs` from `BPANE_BROWSER_RESUMED reason=tool …`.
   - Record how long the call took as Hermes saw it.
   - Then run `docker compose exec browserpane node /app/server/check-gpu.js`.
     It checks for the hardware renderer itself and must exit 0 with no output.
7. Wait for the next rest, then open the viewer. Expect
   `BPANE_BROWSER_RESUMED reason=viewer …`, a live picture, and working input
   and video.
8. Search the logs from the whole run. In GPU mode, add `gpu-display` after
   `browserpane`:

   ```sh
   docker compose logs browserpane | grep -E 'GPU process exited|Chromium exited|lost its Chromium CDP|GPU worker (failed|progress timed out)|Aw, Snap'
   ```

   Expect no output. At most one `video hint probe delayed` warning per rest
   is expected.
9. Stop the container while it rests: `docker compose stop browserpane`. Expect
   a stop well under 45 s and no `Browser shutdown fallback` line. Then start it
   and confirm the tabs were restored.
10. Watch the host kernel log during and after a few rest and wake cycles in GPU
    mode: `dmesg | grep -i v3d`. Freezing Chromium's GPU process while the V3D
    driver has jobs in flight has not been tested on hardware.
