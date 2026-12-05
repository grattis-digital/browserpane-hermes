#!/bin/sh
# SPDX-License-Identifier: BSD-3-Clause
# Disposable software check for the observer binary given as $1: one fresh
# Xvfb, three synthetic root repaints and the exact records they must produce.
# No browser, GPU, network listener or existing display is involved.
set -eu
observer=$1
work=$(mktemp -d)
token=00000000-0000-4000-8000-000000000000
export BPANE_RENDER_PILOT="$token" BPANE_PIPELINE_TEST=1 DISPLAY=:99

# Refusals die by SIGABRT (128 + 6) before any display is contacted.
refused() {
    status=0
    "$@" </dev/null >"$work/refused" 2>/dev/null || status=$?
    [ "$status" = 134 ] && [ ! -s "$work/refused" ]
}
refused "$observer"
refused "$observer" "$token" "$token"
refused "$observer" 00000000-0000-4000-8000-000000000001
refused env BPANE_PIPELINE_TEST=0 "$observer" "$token"
refused env DISPLAY=:0 "$observer" "$token"

Xvfb :99 -screen 0 1280x720x24 -nolisten tcp >"$work/xvfb.log" 2>&1 &
xvfb=$!
trap 'kill "$xvfb" 2>/dev/null || true' EXIT
started=0
for _ in $(seq 1 100); do
    if xdpyinfo >/dev/null 2>&1; then started=1; break; fi
    sleep 0.1
done
[ "$started" = 1 ]

mkfifo "$work/stdin"
"$observer" "$token" <"$work/stdin" >"$work/records" &
pid=$!
exec 3>"$work/stdin"
# The ready line is printed only after damage reporting is established.
for _ in $(seq 1 100); do
    [ -s "$work/records" ] && break
    sleep 0.1
done
for geometry in 24x24+32+96 1x1+1279+719 300x150+100+200; do
    xrefresh -geometry "$geometry"
    sleep 0.3
done
exec 3>&-
wait "$pid"

sed -E 's/"ms":[0-9]+\.[0-9]{3},/"ms":T,/' "$work/records" >"$work/normalized"
cat >"$work/expected" <<'EOF'
{"ready":true,"width":1280,"height":720}
{"ms":T,"x":32,"y":96,"width":24,"height":24}
{"ms":T,"x":1279,"y":719,"width":1,"height":1}
{"ms":T,"x":100,"y":200,"width":300,"height":150}
{"done":true,"rectangles":3}
EOF
cmp "$work/expected" "$work/normalized"
cat "$work/records"
