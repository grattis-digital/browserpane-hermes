#!/bin/bash
# Narrow, opt-in graphics adaptation. All non-graphics flags pass through, except the two
# that keep background tabs running when BPANE_BACKGROUND_TABS=throttle (see below).
bpane_chromium_args() {
  local mode=$1 arg decode=${BPANE_GPU_DECODE:-off} pacing=${BPANE_GPU_PRESENT_PACING-0}
  local background=${BPANE_BACKGROUND_TABS:-throttle}
  local disabled_features=AcceleratedVideoDecodeLinuxZeroCopyGL
  shift
  BPANE_CHROMIUM_ARGS=()
  case "$background" in
    throttle|run) ;;
    *) return 64 ;;
  esac
  case "$decode" in
    off) ;;
    # Set by the stall gate only: the decode image's launcher in a software session.
    software) [ "$mode" = cpu ] || return 64 ;;
    v4l2) [ "$mode" = v3d ] && [ "${BPANE_X11_BACKEND:-dummy}" = gpu-dummy ] || return 64 ;;
    *) return 64 ;;
  esac
  case "$pacing" in
    0) ;;
    1) [ "$mode" = v3d ] && [ "${BPANE_X11_BACKEND:-dummy}" = gpu-dummy ] || return 64 ;;
    *) return 64 ;;
  esac
  case "$mode" in
    cpu) BPANE_CHROMIUM_ARGS=("$@") ;;
    v3d)
      [ "${BPANE_X11_BACKEND:-dummy}" = gpu-dummy ] || return 64
      for arg in "$@"; do
        case "$arg" in
          --disable-gpu|--disable-gpu=*|--disable-gpu-compositing|--disable-gpu-compositing=*|--use-gl=*|--use-angle=*) ;;
          --no-sandbox|--no-sandbox=*|--disable-gpu-sandbox|--disable-gpu-sandbox=*) return 64 ;;
          --disable-gpu-vsync|--disable-gpu-vsync=*) [ "$pacing" = 1 ] || BPANE_CHROMIUM_ARGS+=("$arg") ;;
          --disable-features=*)
            if [ "$decode" = v4l2 ]; then
              [ -z "${arg#*=}" ] || disabled_features+=",${arg#*=}"
            else
              BPANE_CHROMIUM_ARGS+=("$arg")
            fi
            ;;
          *) BPANE_CHROMIUM_ARGS+=("$arg") ;;
        esac
      done
      BPANE_CHROMIUM_ARGS+=(--use-gl=angle --use-angle=gles-egl --enable-gpu-rasterization)
      # Lab setting: the display can only pace presents made with a swap interval.
      [ "$pacing" = 1 ] || BPANE_CHROMIUM_ARGS+=(--disable-gpu-vsync)
      ;;
    *) return 64 ;;
  esac
  if [ "$decode" = v4l2 ]; then
    # RPi's launcher otherwise adds its own ANGLE backend and suppresses
    # policy extension networking. Put launcher options before any URL.
    # NV12 native-pixmap import fails on this X11/ANGLE stack. Request the
    # decoder's BGR4 output instead; hardware decoding and sandbox stay on.
    # Merge feature switches so this cannot erase the caller's disabled list.
    BPANE_CHROMIUM_ARGS=(--no-gl-override --enable-remote-extensions
      "--disable-features=$disabled_features" "${BPANE_CHROMIUM_ARGS[@]}")
  elif [ "$decode" = software ]; then
    # The same launcher without the decoder: it must not add a graphics backend of
    # its own to the software flags, and keeps the managed extensions' networking.
    BPANE_CHROMIUM_ARGS=(--no-gl-override --enable-remote-extensions "${BPANE_CHROMIUM_ARGS[@]}")
  fi
  if [ "$background" = throttle ]; then
    # Upstream's start script keeps hidden tabs' timers and process priority at full rate. With the compact
    # engine no longer making every tab visible, Chromium's own background throttling applies once these are gone.
    local kept=()
    for arg in ${BPANE_CHROMIUM_ARGS[@]+"${BPANE_CHROMIUM_ARGS[@]}"}; do
      case "$arg" in
        --disable-background-timer-throttling|--disable-renderer-backgrounding) ;;
        *) kept+=("$arg") ;;
      esac
    done
    BPANE_CHROMIUM_ARGS=(${kept[@]+"${kept[@]}"})
  fi
}

if [[ "${BASH_SOURCE[0]}" == "$0" ]]; then
  set -euo pipefail
  bpane_chromium_args "${BPANE_GPU_MODE:-cpu}" "$@" || {
    echo 'Invalid GPU mode, X11 backend, present pacing, background tabs or sandbox flags' >&2; exit 64;
  }
  if [ "${BPANE_GPU_MODE:-cpu}" = v3d ]; then
    test -r /opt/browserpane/libbpane_gpu_sched.so
    test -r /dev/bpane-render && test -w /dev/bpane-render
    # Only Chromium inherits the workaround, never the host/gateway/X11 server.
    export MESA_SHADER_CACHE_DISABLE=true BPANE_GPU_SKIP_BATCH_SCHED=1
    export LD_PRELOAD=/opt/browserpane/libbpane_gpu_sched.so
  fi
  if [ "${BPANE_GPU_DECODE:-off}" = v4l2 ]; then
    test -c /dev/video10 && test -r /dev/video10 && test -w /dev/video10
    IFS=: read -r decode_major decode_minor < <(stat -Lc '%t:%T' /dev/video10)
    test "$(cat "/sys/dev/char/$((16#$decode_major)):$((16#$decode_minor))/name")" = bcm2835-codec-decode
    # Read-only startup identity check. Fail closed on a stale/non-Pi image.
    test "$(dpkg-query -W -f='${Version}' chromium)" = '1:156.0.8078.129-1~deb12u1+rpt1'
  fi
  # Prevent the upstream restart loop reopening the profile during graceful shutdown.
  while [ -f /tmp/bpane/shutdown ]; do sleep 1; done
  echo "$$" > /tmp/bpane/chromium.pid
  exec /usr/bin/chromium "${BPANE_CHROMIUM_ARGS[@]}"
fi
