#!/usr/bin/env bash
# bin/_build_then.sh BUILD_SECS SUITE_SECS FEATURES SUITE — build the
# release binaries and run bin/SUITE, for a caller that already holds
# the host's lock.
#
# A measurement takes the lock exclusively.  Built under a separate
# shared hold first, its binaries can wait behind every other queued
# measurement and then the measurement queues again; built inside its
# own hold it waits once.  FEATURES is a cargo feature list, or `-`.
set -uo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT" || exit 1
# shellcheck disable=SC1090
source ~/.cargo/env

build_secs=$1 suite_secs=$2 features=$3 suite=$4
[[ $features == - ]] && features=""

# the relay and its tools build in a cargo run of their own: in one run
# with marspot-remote, grpcx's WebTransport would be built into it too
bin/_bounded.sh "$build_secs" sh -c "cargo build --release ${features:+--features $features} \
  --bin marspot-shell --bin marspot-core --bin marspot-session && cargo build --release -p marspot-peer -p marspot-remote && cargo build --release -p marspot-relay -p marspot-relay-tools" 2>&1 | tail -2
[[ ${PIPESTATUS[0]} == 0 ]] || { echo "FAIL: release build" >&2; exit 1; }
bins=target/release
# E2E_BENCH_RUN (the bench host): the suite launches copies under the
# bench copy's run/<run-id>/, the only programs that host lets open a
# window, and only while this hold lasts; the dir goes before the hold
# is let go, also when the run is stopped
if [[ ${E2E_BENCH_RUN:-} == 1 ]]; then
  # shellcheck source=bin/_lib.sh
  source "$ROOT/bin/_lib.sh"
  trap 'exit 143' TERM INT HUP
  trap bench_run_end EXIT
  bench_run_begin
  bins=$MARSPOT_BENCH_BIN_DIR
  echo "==> the suite launches the copies in $MARSPOT_BENCH_RUN_DIR"
fi
# macOS assesses a freshly built executable on its first exec; pay that
# before the suite's stopwatch starts.
for b in marspot-shell marspot-core marspot-session; do
  MARSPOT_NO_REDIRECT=1 "$bins/$b" --version >/dev/null 2>&1
done
bin/_bounded.sh "$suite_secs" "bin/$suite"
status=$?
# when the last measurement on this host ended, for whoever queues the next
touch /tmp/marspot-bench-last
exit "$status"
