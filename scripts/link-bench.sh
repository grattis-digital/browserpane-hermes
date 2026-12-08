#!/bin/bash
# Viewer-link benchmark under emulated delay, rate and loss: the gateway's
# ignored `transport::link_bench` test, run once per network profile and
# congestion controller inside a disposable container. The profile is applied
# with tc netem to that container's own loopback, so delay, rate and loss act
# on both directions and the round trip is twice the configured delay.
# Synthetic tile batches only: no browser, profile, display or host service.
# The container has no network; only the dependency fetch step has one.
set -euo pipefail

project_dir=$(cd "$(dirname "$0")/.." && pwd)
source_dir=${BPANE_LINK_BENCH_SOURCE:-$project_dir/upstream}
test_image=${BPANE_PIPELINE_TEST_IMAGE:-browserpane-hermes:pipeline-test-toolchain}
test_name=${BPANE_PIPELINE_TEST_NAME:-browserpane-pipeline-tests-link-bench-$$}
registry_volume=${BPANE_PIPELINE_TEST_REGISTRY_VOLUME:-browserpane-pipeline-cargo}
target_volume=${BPANE_PIPELINE_TEST_TARGET_VOLUME:-browserpane-pipeline-target}
cargo_jobs=${BPANE_PIPELINE_TEST_JOBS:-2}
memory_limit=${BPANE_PIPELINE_TEST_MEMORY:-6g}
profiles=${BPANE_LINK_BENCH_PROFILES:-lan wan30 wan30-loss wan80-loss}
controllers=${BPANE_LINK_BENCH_CONTROLLERS:-cubic bbr}
docker_cli=(docker)
if [ "${BPANE_DOCKER_SUDO:-0}" = 1 ]; then docker_cli=(sudo -n docker); fi

case "$test_name" in browserpane-pipeline-tests-*) ;; *) echo 'Expected a browserpane-pipeline-tests-* container name' >&2; exit 64 ;; esac
for cache_volume in "$registry_volume" "$target_volume"; do
  case "$cache_volume" in browserpane-pipeline-*) ;; *) echo 'Expected browserpane-pipeline-* cache volume names' >&2; exit 64 ;; esac
done
if ! [[ "$cargo_jobs" =~ ^[1-9][0-9]*$ ]]; then echo 'BPANE_PIPELINE_TEST_JOBS must be a positive integer' >&2; exit 64; fi
if ! [[ "$memory_limit" =~ ^[1-9][0-9]*[mg]$ ]]; then echo 'BPANE_PIPELINE_TEST_MEMORY must be a size such as 6g' >&2; exit 64; fi
for word in $profiles; do
  case "$word" in lan|wan30|wan30-loss|wan80|wan80-loss|wan30-slow) ;; *) echo "Unknown profile: $word" >&2; exit 64 ;; esac
done
for word in $controllers; do
  case "$word" in cubic|bbr|new-reno) ;; *) echo "Unknown controller: $word" >&2; exit 64 ;; esac
done
# Only the benchmark's own numeric knobs are passed into the container.
bench_env=()
for knob in SHOWS BATCHES TILES BATCH_BYTES WINDOW GAP_MS PROBE_AFTER INITIAL_WINDOW URGENT; do
  value=$(printenv "BPANE_LINK_BENCH_$knob" || true)
  [ -z "$value" ] && continue
  if ! [[ "$value" =~ ^[0-9]{1,9}$ ]]; then echo "BPANE_LINK_BENCH_$knob must be a number" >&2; exit 64; fi
  bench_env+=(-e "BPANE_LINK_BENCH_$knob=$value")
done
if [ ! -f "$source_dir/Cargo.lock" ]; then
  echo "Missing $source_dir/Cargo.lock; materialize the patched upstream source first" >&2; exit 1
fi
for container_name in "$test_name" "$test_name-fetch"; do
  if "${docker_cli[@]}" container inspect "$container_name" >/dev/null 2>&1; then
    echo "$container_name already exists; inspect it before retrying" >&2; exit 1
  fi
done
cleanup() {
  for container_name in "$test_name" "$test_name-fetch"; do
    if [ "$("${docker_cli[@]}" inspect --format '{{index .Config.Labels "browserpane.test.run"}}' "$container_name" 2>/dev/null || true)" = "$test_name" ]; then
      "${docker_cli[@]}" stop --time 10 "$container_name" >/dev/null 2>&1 || true
    fi
  done
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM

if [ "${BPANE_PIPELINE_TEST_SKIP_BUILD:-0}" != 1 ]; then
  "${docker_cli[@]}" build --tag "$test_image" - < "$project_dir/Dockerfile.pipeline-test"
else
  "${docker_cli[@]}" image inspect "$test_image" >/dev/null
fi

common_args=(
  --rm --init --restart=no
  --label browserpane.test=link-bench --label "browserpane.test.run=$test_name"
  --cap-drop ALL --security-opt no-new-privileges:true
  --memory "$memory_limit" --cpu-shares 512 --pids-limit 512
  --mount "type=bind,src=$source_dir,dst=/src,readonly"
  --mount "type=volume,src=$registry_volume,dst=/usr/local/cargo/registry"
  --mount "type=volume,src=$target_volume,dst=/build-target"
  --workdir /src -e "CARGO_BUILD_JOBS=$cargo_jobs"
)
if [ "${BPANE_PIPELINE_TEST_OFFLINE:-0}" != 1 ]; then
  "${docker_cli[@]}" run "${common_args[@]}" --name "$test_name-fetch" --network bridge \
    "$test_image" cargo fetch --locked
fi

# NET_ADMIN acts only on this container's own network namespace (loopback only).
"${docker_cli[@]}" run -i "${common_args[@]}" --cap-add NET_ADMIN --name "$test_name" \
  --network none ${bench_env[@]+"${bench_env[@]}"} -e "PROFILES=$profiles" -e "CONTROLLERS=$controllers" \
  "$test_image" bash -se <<'CONTAINER_BENCH'
set -euo pipefail
command -v tc >/dev/null || { echo 'tc (iproute2) is missing from the test image' >&2; exit 1; }
cargo test --release --locked --offline -p bpane-gateway --bin bpane-gateway --no-run 2>&1 | tail -1
for profile in $PROFILES; do
  # Delay and loss apply per packet in each direction; rate is shared by both.
  case "$profile" in
    lan) netem='' ;;
    wan30) netem='delay 15ms rate 50mbit' ;;
    wan30-loss) netem='delay 15ms rate 50mbit loss 0.5%' ;;
    wan30-slow) netem='delay 15ms rate 20mbit' ;;
    wan80) netem='delay 40ms rate 20mbit' ;;
    wan80-loss) netem='delay 40ms rate 20mbit loss 1%' ;;
  esac
  tc qdisc del dev lo root 2>/dev/null || true
  # netem would drop a whole segmentation-offload burst as one packet.
  gso=1
  if [ -n "$netem" ]; then tc qdisc add dev lo root netem $netem limit 2000; gso=0; fi
  for controller in $CONTROLLERS; do
    BPANE_LINK_BENCH_LABEL="$profile" BPANE_LINK_BENCH_CONGESTION="$controller" \
      BPANE_LINK_BENCH_GSO="$gso" \
      cargo test --release --locked --offline -p bpane-gateway --bin bpane-gateway \
      transport::link_bench::viewer_link_page_show_and_probe_latency \
      -- --exact --ignored --nocapture 2>&1 | grep '^LINK_BENCH' || { echo "benchmark failed: $profile $controller" >&2; exit 1; }
  done
done
tc qdisc del dev lo root 2>/dev/null || true
CONTAINER_BENCH
