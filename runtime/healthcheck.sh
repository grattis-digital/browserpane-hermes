#!/bin/sh
set -eu
# The same setting the gateway and /healthz use; the image default applies when it is unset.
test -S "${BPANE_SOCKET_PATH:-/tmp/bpane/agent.sock}"
# A browser at rest (BPANE_IDLE_SUSPEND_AFTER_S) answers no DevTools request: /healthz asks the controller instead.
# Checked again after a failure, for a rest that began during the request.
test -f /tmp/bpane/browser-resting || curl -fsS --max-time 2 http://127.0.0.1:9222/json/version >/dev/null ||
  test -f /tmp/bpane/browser-resting
curl -fsS --max-time 2 http://127.0.0.1:8090/healthz >/dev/null
# Healthy, and distinguishable in the container's health log: a GPU-configured session
# that started in software rendering because the GPU device stopped completing jobs.
if [ -f /tmp/bpane/gpu-fallback ]; then echo 'BPANE_GPU_FALLBACK rendering=software'; fi
