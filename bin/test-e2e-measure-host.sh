#!/usr/bin/env bash
# bin/test-e2e-measure-host.sh — where bin/test-e2e-remote.sh sends a
# measuring window suite (bin/_e2e-measure-host.sh):
#
#   split    : a window suite and a measurement asked for together, no
#              HOST given: the window suite runs on the window host under
#              gui, its key marspot:e2e:SUITE; the measurement on the bench
#              host, in the bench copy, under bench with the build inside
#              the hold (bin/_build_then.sh), copies launched from the
#              copy's run dir (E2E_BENCH_RUN), key marspot:e2e:SUITE; no
#              heavy hold there; the worse exit code wins
#   only     : only a measurement asked for: the run goes to the bench
#              host itself, nothing to the window host
#   host     : HOST given: everything goes there, the measurement under
#              bench after the heavy build, as before
#
# Runs on this machine in seconds with the stand-ins of
# bin/_e2e-driver-stubs.sh; reaches no runner and launches nothing.
# e2e-no-window: drives bin/test-e2e-remote.sh against local stand-ins of ssh and bench-lock; builds and launches nothing
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
T="$(mktemp -d /tmp/marspot-e2e-measurehost.XXXXXX)"
NAME="measurehost-test-$$"
COPY="measurehost-bench-$$"
LOCK="/tmp/marspot-e2e-remote.$NAME.lock.d"
drv=""
failed=0
# shellcheck source=bin/_e2e-driver-stubs.sh
source "$ROOT/bin/_e2e-driver-stubs.sh"
trap 'cleanup; rm -rf "/tmp/marspot-bench-remote.${COPY:?}.lock.d"' EXIT

# drive SCENARIO [VAR=VALUE...] -- SUITE...: the driver, with the window
# and bench hosts stood in by name
drive() {
  local S="$T/$1" s
  shift
  setup "$(basename "$S")"
  cp "$ROOT/bin/_lib.sh" "$ROOT/bin/_lib-live.sh" "$ROOT/bin/_host.sh" "$S/root/bin/"
  printf 'clean=0\n' >"$S/clean.1"
  printf 'clean=0\n' >"$S/clean.2"
  local envs=()
  while [[ $1 != -- ]]; do envs+=("$1"); shift; done
  shift
  for s in "$@"; do
    [[ -f $S/root/bin/$s ]] || : >"$S/root/bin/$s"
    [[ -f $S/home/work/$NAME/bin/$s ]] || cp "$S/home/work/$NAME/bin/test-first.sh" "$S/home/work/$NAME/bin/$s"
  done
  # the bench host's copy, the same tree
  cp -R "$S/home/work/$NAME" "$S/home/work/$COPY"
  git -C "$S/root" add -A
  git -C "$S/root" -c user.name=t -c user.email=t@localhost commit -qm suites >/dev/null
  rc=0
  env -u HOST PATH="$S/stubs:$PATH" REMOTE_NAME="$NAME" E2E_BENCH_COPY="$COPY" E2E_MAX_WAIT=2 \
    MARSPOT_GUI_HOST=gui.invalid MARSPOT_BENCH_HOST=bench.invalid ${envs[@]+"${envs[@]}"} timeout 60 \
    "$S/root/bin/test-e2e-remote.sh" "$@" >"$S/driver.log" 2>&1 || rc=$?
}
# on HOST: the ssh calls to HOST that match the ERE
# (a suite's command reaches ssh quoted for the login shell: unquoted here)
on() { tr -d '\\' <"$S/ssh.log" | grep -qE -- "(^| )$1 .*$2"; }
not_on() { ! on "$@"; }
not() { ! "$@"; }

echo "split: a window suite and a measurement, no HOST"
before_case=$failed
S="$T/lock-split"
drive lock-split -- test-first.sh test-idle-wakeups.sh
check "the window suite held gui on the window host, its key" \
  grep -q '^bench-lock holding gui nested=0 --max-wait 2 --until +15m marspot-job e2e test-first.sh --key marspot:e2e:test-first$' "$S/events"
check "the window host's build held heavy, its key" on gui.invalid "bench-lock heavy .*--key marspot:e2e:build bin/_bounded.sh"
check "the measurement never went to the window host" not_on gui.invalid 'test-idle-wakeups'
check "it went to the bench host, in the bench copy" on bench.invalid "cd ~/work/$COPY && .*test-idle-wakeups"
check "under bench, its key" on bench.invalid "bench-lock bench --max-wait 2 .*--key marspot:e2e:test-idle-wakeups +sh -c"
check "built inside that hold, copies from the run dir" \
  on bench.invalid "E2E_BENCH_RUN=1 MARSPOT_BENCH_LOCKED=1 .*bin/_build_then.sh 1800 900 - test-idle-wakeups.sh"
check "no heavy hold on the bench host" not_on bench.invalid 'bench-lock heavy'
check "the bench run is said" grep -q '==> the measuring suites (test-idle-wakeups.sh) go to the bench host' "$S/driver.log"
check "the measurement's failure is the run's (got $rc)" test "$rc" -eq 1
check "the bench copy's local lock is gone" test ! -e "/tmp/marspot-bench-remote.$COPY.lock.d"
((failed > before_case)) && dump lock-split

echo "only: a measurement alone"
before_case=$failed
S="$T/lock-only"
drive lock-only -- test-idle-wakeups.sh
check "nothing went to the window host" not_on gui.invalid '.'
check "under bench on the bench host, its key" on bench.invalid "bench-lock bench .*--key marspot:e2e:test-idle-wakeups +sh -c"
check "one run, no second one started" not grep -q 'go to the bench host' "$S/driver.log"
((failed > before_case)) && dump lock-only

echo "host: HOST given"
before_case=$failed
S="$T/lock-host"
drive lock-host HOST=stub.invalid -- test-first.sh test-idle-wakeups.sh
check "nothing went to the bench host" not_on bench.invalid '.'
check "the measurement ran on HOST under bench after the heavy build" \
  on stub.invalid "bench-lock bench --max-wait 2 .*--key marspot:e2e:test-idle-wakeups +sh -c .*bin/_bounded.sh 900 bin/test-idle-wakeups.sh"
check "without the run dir" not_on stub.invalid 'E2E_BENCH_RUN'
((failed > before_case)) && dump lock-host

if ((failed)); then
  exit 1
fi
echo "PASS: test-e2e-measure-host"
