#!/bin/bash
# Experimental display/encoder only; never starts Chromium or touches a profile.
set -euo pipefail
export DISPLAY=:99 BPANE_GPU_TAIL=1 BPANE_GPU_LEASE=1 BPANE_GPU_LEASE_LAYOUT=uif
test -r /dev/bpane-render && test -w /dev/bpane-render
# The check reads kernel counters only. Status 3 means a job queue stopped completing
# work; "no evidence" (older kernel, unreadable counters) is not a stall.
device_stalled() {
  local status=0
  verdict=$(bpane-gpu-stall-check --device /dev/bpane-render) || status=$?
  [ "$status" = 3 ]
}
# Such a device does not recover without a host reboot, and every further client pins
# more of its memory. Do not open it, and do not exit into a restart loop: stay parked
# and unhealthy, so the dependent browser is not started against it.
rounds=0
while device_stalled; do
  if [ $((rounds % 20)) = 0 ]; then
    echo "$verdict" >&2
    echo 'GPU device stopped completing jobs; the display stays parked. Reboot the host to recover.' >&2
  fi
  rounds=$((rounds + 1))
  sleep 30
done
echo "$verdict" >&2
rm -f /tmp/.X99-lock /tmp/.X11-unix/X99
/usr/lib/xorg/Xorg :99 -config /etc/X11/bpane.conf -logfile /tmp/Xorg.log \
  -nolisten tcp -noreset -nocursor -ac &
display_pid=$!
encoder_pid=""
watch_pid=""
device_watch_pid=""
cleanup() {
  trap - TERM INT EXIT
  if [ -n "$encoder_pid" ]; then kill -TERM "$encoder_pid" 2>/dev/null || true; fi
  if [ -n "$watch_pid" ]; then kill -TERM "$watch_pid" 2>/dev/null || true; fi
  if [ -n "$device_watch_pid" ]; then kill -TERM "$device_watch_pid" 2>/dev/null || true; fi
  kill -TERM "$display_pid" 2>/dev/null || true
  for attempt in $(seq 1 20); do
    if ! kill -0 "$display_pid" 2>/dev/null && { [ -z "$encoder_pid" ] || ! kill -0 "$encoder_pid" 2>/dev/null; }; then break; fi
    sleep 0.1
  done
  if [ -n "$encoder_pid" ]; then kill -KILL "$encoder_pid" 2>/dev/null || true; fi
  if [ -n "$watch_pid" ]; then kill -KILL "$watch_pid" 2>/dev/null || true; fi
  if [ -n "$device_watch_pid" ]; then kill -KILL "$device_watch_pid" 2>/dev/null || true; fi
  kill -KILL "$display_pid" 2>/dev/null || true
  wait || true
}
trap cleanup EXIT
trap 'exit 143' TERM
trap 'exit 130' INT
ready=0
for attempt in $(seq 1 150); do
  kill -0 "$display_pid"
  if timeout 2 xdpyinfo -queryExtensions 2>/dev/null | grep BPANE-GPU-LEASE >/dev/null; then ready=1; break; fi
  sleep 0.2
done
[ "$ready" = 1 ] || { echo 'GPU lease display did not become ready' >&2; exit 1; }
# Before the instance marker: the browser waits for that marker and reads the key map once.
bash /app/gpu-keymap.sh
read -r generation < /proc/sys/kernel/random/uuid
xprop -root -f _BPANE_X11_INSTANCE 8s -set _BPANE_X11_INSTANCE "$generation"
bpane-vulkan-probe --listen &
encoder_pid=$!
watch_health() {
  local failures=0
  while sleep 5; do
    if bpane-vulkan-probe --health; then failures=0; else failures=$((failures + 1)); fi
    if [ "$failures" -ge 3 ]; then
      echo 'GPU supervisor health failed repeatedly; restarting display' >&2
      return 1
    fi
  done
}
watch_health &
watch_pid=$!
# Separate from the health loop, whose timing it must not stretch. Two consecutive
# observations, so one unusually long job is not a verdict; the next start then parks.
watch_device() {
  local stalls=0
  while sleep 5; do
    if device_stalled; then stalls=$((stalls + 1)); else stalls=0; fi
    if [ "$stalls" -ge 2 ]; then
      echo "$verdict" >&2
      echo 'GPU device stopped completing jobs; closing the display' >&2
      return 1
    fi
  done
}
watch_device &
device_watch_pid=$!
# A child killed by a signal before wait -n starts is forgotten by bash; check first.
for pid in "$display_pid" "$encoder_pid" "$watch_pid" "$device_watch_pid"; do kill -0 "$pid" 2>/dev/null || exit 1; done
wait -n "$display_pid" "$encoder_pid" "$watch_pid" "$device_watch_pid"
exit 1
