#!/bin/bash
# Sourced by start.sh in a container configured for the GPU pipeline, before anything is
# started. Decides whether this start may open the GPU device.
#
# The evidence is the kernel's own job counters: bpane-gpu-stall-check reads sysfs and never
# opens the device. Status 3 means a job queue stopped completing work. That state lasts
# until the host is rebooted, and every further client pins more device memory. An older
# kernel, unreadable counters and a failing, misused or absent checker are "no evidence",
# never a stall: a missing device, a wrong group or a missing display service still fails
# in the GPU start as before.

bpane_gpu_fallback=""
bpane_gpu_fallback_marker=/tmp/bpane/gpu-fallback
# In the container's own writable layer: kept across restarts, gone when it is recreated.
bpane_gpu_start_state=/home/bpane/.bpane-gpu-start-failures

# Two consecutive observations, so that one long job or a reset that succeeds in between
# is not a verdict.
bpane_gpu_device_stalled() {
  local attempt status
  for attempt in 1 2; do
    status=0
    bpane_gpu_verdict=$(bpane-gpu-stall-check --device /dev/bpane-render 2>/dev/null) || status=$?
    [ "$status" = 3 ] || return 1
  done
}

# The pipeline of compose.yaml: a dummy X server owned by this container, software
# Chromium and CPU capture, through the same start path and on the same profile. Nothing
# in it opens the GPU device; hardware decoding and present pacing need the GPU display.
bpane_gpu_enter_fallback() {
  local decode=off
  # The decode image has another Chromium launcher; it keeps its options, not its decoder.
  if [ "${BPANE_GPU_DECODE:-off}" = v4l2 ]; then decode=software; fi
  bpane_gpu_fallback=device-stalled
  export BPANE_GPU_MODE=cpu BPANE_X11_BACKEND=dummy BPANE_GPU_TAIL=0
  export BPANE_GPU_DECODE=$decode BPANE_GPU_PRESENT_PACING=0
  # Not the display service's number: its socket in the shared volume is never touched.
  export BPANE_X11_DISPLAY=98 DISPLAY=:98
  # Status and readiness checks tell a fallback session by this file; without it, do not start.
  printf '%s\n' "$bpane_gpu_fallback" > "$bpane_gpu_fallback_marker" || return 1
  echo "BPANE_GPU_FALLBACK reason=$bpane_gpu_fallback rendering=software" >&2
  echo 'GPU device stopped completing jobs; this session uses software rendering. Reboot the host; the next container start returns to GPU mode.' >&2
}

# Status 0: start, in GPU mode or (bpane_gpu_fallback set) in the CPU pipeline.
# Status 3: the device is stalled and the fallback is switched off; start nothing.
# Status 64: invalid setting.
bpane_gpu_stall_gate() {
  local fallback=${BPANE_GPU_STALL_FALLBACK-1}
  case "$fallback" in
    0|1) ;;
    *) echo 'BPANE_GPU_STALL_FALLBACK must be 0 or 1' >&2; return 64 ;;
  esac
  bpane_gpu_device_stalled || return 0
  echo "$bpane_gpu_verdict" >&2
  if [ "$fallback" = 0 ]; then
    echo 'GPU device stopped completing jobs and BPANE_GPU_STALL_FALLBACK=0: no browser is started against it. Reboot the host to recover.' >&2
    return 3
  fi
  bpane_gpu_enter_fallback
}

# Docker's restart delay grows only while a container exits within ten seconds. A GPU
# start fails after about thirty, so the restarts would come every 35 seconds for as long
# as the cause lasts. Hold 10 seconds after the first failed start, doubling up to five
# minutes, and then exit as before. A start that becomes ready clears the count.
bpane_gpu_start_backoff() {
  local failures=0 delay=300
  if [ -r "$bpane_gpu_start_state" ]; then read -r failures < "$bpane_gpu_start_state" || true; fi
  [[ "$failures" =~ ^[0-9]{1,4}$ ]] || failures=0
  failures=$((10#$failures + 1))
  { printf '%s\n' "$failures" > "$bpane_gpu_start_state"; } 2>/dev/null || true
  if [ "$failures" -le 5 ]; then delay=$((10 << (failures - 1))); fi
  echo "BPANE_GPU_START_BACKOFF failures=$failures seconds=$delay" >&2
  echo 'No GPU-configured session became ready; this container exits after the hold and is restarted.' >&2
  sleep "$delay"
}

bpane_gpu_start_succeeded() { rm -f "$bpane_gpu_start_state" 2>/dev/null || true; }
