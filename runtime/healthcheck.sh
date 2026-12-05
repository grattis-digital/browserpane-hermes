#!/bin/sh
set -eu
# The same setting the gateway and /healthz use; the image default applies when it is unset.
test -S "${BPANE_SOCKET_PATH:-/tmp/bpane/agent.sock}"
curl -fsS --max-time 2 http://127.0.0.1:9222/json/version >/dev/null
curl -fsS --max-time 2 http://127.0.0.1:8090/healthz >/dev/null
