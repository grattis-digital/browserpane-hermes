#!/bin/bash
# Lifecycle only: capture, browser flags, display and audio use the pinned startup script.
set -euo pipefail
umask 077
node /app/server/check-settings.js
# MCP shares this network namespace and uses loopback CDP directly.
export BPANE_CDP_PROXY_ENABLE=0 BPANE_CHROMIUM_DEBUG_ADDRESS=127.0.0.1
mkdir -p "$XDG_RUNTIME_DIR" /data/profile /shared/downloads /tmp/bpane
# A restart without a fresh /tmp must not inherit the previous run's shutdown marker:
# the browser wrapper would wait on it forever and the container would never start.
rm -f /tmp/bpane/shutdown /tmp/bpane/chromium.pid /tmp/bpane/gpu-fallback
rm -f /tmp/bpane/browser-resting /tmp/bpane/idle-suspend.sock
# A container configured for the GPU pipeline does not open a device whose job queues
# stopped completing work: it starts the CPU pipeline instead and says so, or starts
# nothing when that fallback is switched off. Decided once, before anything runs.
gpu_start=0
if [ "${BPANE_X11_BACKEND:-dummy}" = gpu-dummy ]; then
  source /app/runtime/gpu-stall-gate.sh
  gpu_start=1
  gate=0
  bpane_gpu_stall_gate || gate=$?
  case "$gate" in
    0) ;;
    3) bpane_gpu_start_backoff; exit 1 ;;
    *) exit "$gate" ;;
  esac
fi
children=()
host_group=""
# BPANE_IDLE_SUSPEND_AFTER_S: a resting browser is stopped and cannot close itself. Continue the processes the
# controller froze (it lists them in its marker); the controller does the same when it sees the shutdown marker.
resume_browser() {
  local pid
  [ -f /tmp/bpane/browser-resting ] || return 0
  while read -r pid; do
    if [[ "$pid" =~ ^[1-9][0-9]{0,9}$ ]]; then kill -CONT "$pid" 2>/dev/null || true; fi
  done < /tmp/bpane/browser-resting
}
shutdown() {
  trap - TERM INT EXIT
  touch /tmp/bpane/shutdown
  resume_browser
  # Keep Xorg alive while CDP closes Chromium and flushes its profile.
  node /app/server/close-browser.js || true
  if [ -f /tmp/bpane/chromium.pid ]; then
    browser_pid=$(</tmp/bpane/chromium.pid)
    for attempt in $(seq 1 60); do
      if ! kill -0 "$browser_pid" 2>/dev/null; then break; fi
      sleep 0.1
    done
  fi
  if [ -n "$host_group" ]; then kill -TERM -- "-$host_group" 2>/dev/null || true; fi
  for pid in "${children[@]}"; do kill -TERM "$pid" 2>/dev/null || true; done
  wait || true
  # A GPU-configured start that never became ready, and was not asked to stop, backs off.
  if [ "$gpu_start" = 1 ]; then bpane_gpu_start_backoff; fi
}
trap 'gpu_start=0; shutdown' TERM INT
trap shutdown EXIT
if [ -r /sys/fs/cgroup/memory.events ]; then
  memory_baseline=$(bash /app/runtime/watch-memory.sh --baseline)
  bash /app/runtime/watch-memory.sh /sys/fs/cgroup/memory.events 5 "$memory_baseline" &
  children+=("$!")
else
  echo 'Memory watchdog unavailable: cgroup v2 memory.events is not readable' >&2
fi
setsid bash /app/upstream/start-host.sh &
host_group=$!
children+=("$host_group")
for attempt in $(seq 1 150); do
  if [ -S "$BPANE_SOCKET_PATH" ] && curl -fsS http://127.0.0.1:9222/json/version >/dev/null 2>&1; then break; fi
  kill -0 "$host_group"
  sleep 0.2
done
test -S "$BPANE_SOCKET_PATH"
curl -fsS http://127.0.0.1:9222/json/version >/dev/null
if [ "${BPANE_X11_BACKEND:-dummy}" = gpu-dummy ]; then
  gpu_ready=0
  for attempt in $(seq 1 10); do
    if node /app/server/check-gpu.js; then gpu_ready=1; break; fi
    sleep 1
  done
  [ "$gpu_ready" = 1 ] || exit 1
  bash /app/runtime/watch-x11.sh &
  children+=("$!")
  bash /app/runtime/watch-gpu.sh &
  children+=("$!")
fi
if [ "$gpu_start" = 1 ]; then gpu_start=0; bpane_gpu_start_succeeded; fi
node /app/server/gateway-process.js &
children+=("$!")
node /app/server/mcp-process.js &
children+=("$!")
node /app/server/main.js &
children+=("$!")
# Off unless BPANE_IDLE_SUSPEND_AFTER_S is above 0 (check-settings.js validated it): started last, after the
# GPU decision and with every process it watches already running.
if [ "${BPANE_IDLE_SUSPEND_AFTER_S:-0}" != 0 ]; then
  node /app/server/idle-suspend/entry.js &
  children+=("$!")
fi
# bash forgets a child that a signal killed before wait -n starts, and would then wait
# on the survivors forever. Check now, and keep checking from a watcher in the same set.
supervised=("${children[@]}")
for pid in "${supervised[@]}"; do kill -0 "$pid" 2>/dev/null || exit 1; done
( while sleep 5; do for pid in "${supervised[@]}"; do kill -0 "$pid" 2>/dev/null || exit 1; done; done ) &
children+=("$!")
wait -n "${children[@]}"
exit 1
