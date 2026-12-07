#!/bin/sh
set -eu
# The same setting the gateway and /healthz use; the image default applies when it is unset.
test -S "${BPANE_SOCKET_PATH:-/tmp/bpane/agent.sock}"
curl -fsS --max-time 2 http://127.0.0.1:9222/json/version >/dev/null
curl -fsS --max-time 2 http://127.0.0.1:8090/healthz >/dev/null
# Healthy, and distinguishable in the container's health log: a GPU-configured session
# that started in software rendering because the GPU device stopped completing jobs.
if [ -f /tmp/bpane/gpu-fallback ]; then echo 'BPANE_GPU_FALLBACK rendering=software'; fi
