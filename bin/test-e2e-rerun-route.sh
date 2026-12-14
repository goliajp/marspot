#!/usr/bin/env bash
# bin/test-e2e-rerun-route.sh — where bin/test-e2e-remote.sh runs the solo
# rerun of a window suite whose in-hold check could not be read
# (rerun_alone in bin/_e2e-attempt.sh):
#
#   class     : rerun_class reads the check's unread: lines: every reason
#               a slow host's (a log query or the sandbox's stop out of
#               time, a Dock line later than the probe) is load; any
#               reason naming another job's window, app, Dock tile or lock
#               take, or an exclusive suite's foreign app (with load
#               reasons beside it or not), is screen; anything else unknown
#   runnable  : bench_runnable takes only the suites of BENCH_RUNNABLE,
#               not the Dock suites, whose bin/_ownership-lib.sh launches
#               the target dir, nor a suite never read
#   lock      : the bench host's run of the rerun (E2E_RERUN_ON_BENCH)
#               takes bench, 1800 s, "+Nm marspot-job isolated rerun
#               SUITE", key marspot:e2e:isolated-bench-SUITE, and builds in
#               the hold; refused outside a measuring run, and for more
#               than one suite or a measurement
#   bench     : driven end to end, a load reason: the rerun is a run of
#               its own on the bench host, in the bench copy, under bench,
#               launched from the copy's run dir (E2E_BENCH_RUN), no gui
#               rerun on the window host; its PASS is the suite's, said
#               and recorded with the bench host; the next suite still
#               runs under gui on the window host
#   unrunnable: a load reason, but the suite is not in BENCH_RUNNABLE:
#               the rerun stays under gui on the same host
#   screen    : a load reason next to another job's: gui on the same host
#   bench-undecided: the bench host's rerun gets no bench hold: the suite
#               is UNDECIDED, recorded once, the run exits 3
#   bench-sync: the bench host's run cannot sync its copy in time
#   bench-syncfail: the bench host's sync fails on its own (exit 2): a failure
#               (bench-lock gave up behind a measurement): exit 3 there,
#               so the suite is UNDECIDED, not failed
#   bench-copylock: the bench copy's local lock stays held past the
#               wait: likewise UNDECIDED
#
# Runs on this machine in seconds with the stand-ins of
# bin/_e2e-driver-stubs.sh; reaches no runner and launches nothing.
# e2e-no-window: drives bin/test-e2e-remote.sh against local stand-ins of ssh and bench-lock; builds and launches nothing
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
T="$(mktemp -d /tmp/marspot-e2e-rerunroute.XXXXXX)"
NAME="rerunroute-test-$$"
COPY="rerunroute-bench-$$"
LOCK="/tmp/marspot-e2e-remote.$NAME.lock.d"
drv=""
failed=0
# shellcheck source=bin/_e2e-driver-stubs.sh
source "$ROOT/bin/_e2e-driver-stubs.sh"
trap 'cleanup; rm -rf "/tmp/marspot-bench-remote.${COPY:?}.lock.d"' EXIT
not() { ! "$@"; }

# shellcheck source=bin/_e2e-suites.sh
source "$ROOT/bin/_e2e-suites.sh"
# shellcheck source=bin/_lock-mark.sh
source "$ROOT/bin/_lock-mark.sh"
# shellcheck source=bin/_e2e-lock-kind.sh
source "$ROOT/bin/_e2e-lock-kind.sh"
MAX_WAIT=3600 BUILD_TIMEOUT=1800 SUITE_TIMEOUT=900

LOAD=$'window: alone\nunread: tcc capture: before the run: the log stream did not start within 10 s\nclean=2'
is() { test "$(rerun_class "$2")" = "$1"; }
echo "class: why the check could not be read"
check "a log query out of time is load" is load "$LOAD"
check "every reason a slow host's is load" is load $'unread: dock log: log show gave no output\nunread: stop: the stop of the sandbox exited 124\nunread: dock: tiles at once: the suite'"'"'s tile at 10:00:01 came before the Dock logged the probe'"'"'s tile gone, so the count can be one low\nunread: dock probe after the suite: the Dock logged no tile removal within 15 s of the probe'"'"'s exit\nclean=2'
check "a load reason next to another job's is screen" is screen "$LOAD"$'\nunread: dock probe: index 6 before and after the suite next to another job, and the Dock'"'"'s lines do not account for every tile'
check "a foreground app added is screen" is screen $'unread: foreground app added, whose cannot be told (window unknown): x /Applications/X.app'
check "a Dock other than the probe's is screen" is screen $'unread: dock: tiles at once: a Dock other than 12 logged tiles in the suite (13)'
check "an exclusive suite's foreign app is screen" is screen $'window: shared-window (1 lock take/release in the window)\ninfo: foreign app 512 /Applications/X.app\nclean=0'
check "a foreign app beside a load reason is screen" is screen "$LOAD"$'\ninfo: foreign app 512 /Applications/X.app'
check "a load reason and an unknown one is unknown" is unknown "$LOAD"$'\nunread: the check failed'
check "a stop that exited otherwise is unknown" is unknown $'unread: stop: the stop of the sandbox exited 2'
check "no reason at all is unknown" is unknown $'window: alone\nclean=2'

echo "runnable: what a bench run can launch"
check "a suite read to launch nothing but a bench run's copies" bench_runnable test-idle-exit-codes.sh
for s in test-session-ownership.sh test-one-app-record.sh test-coalition-reclaim.sh test-reseat-bound.sh; do
  check "not: $s, its bin/_ownership-lib.sh launches the target dir" not bench_runnable "$s"
done
check "not: a suite never read (test-shell-core.sh)" not bench_runnable test-shell-core.sh

echo "lock: the bench host's run of the rerun"
(measure_run=1 E2E_RERUN_ON_BENCH=1 E2E_FEATURES=""
  suite_lock test-reseat-bound.sh
  echo "  test-reseat-bound.sh bench rerun: $lock  [$run]"
  check "bench, 1800 s, its note and key" \
    test "$lock" = 'bench --max-wait 1800 --until +32m\ marspot-job\ isolated\ rerun\ test-reseat-bound.sh --key marspot:e2e:isolated-bench-test-reseat-bound'
  check "built inside the hold" test "$run" = 'bin/_build_then.sh 1800 900 - test-reseat-bound.sh'
  [[ $failed == 0 ]]) || failed=1
check "refused outside a measuring run" \
  bash -c "! (source '$ROOT/bin/_e2e-suites.sh'; source '$ROOT/bin/_lock-mark.sh'; source '$ROOT/bin/_e2e-lock-kind.sh'
    MAX_WAIT=1 BUILD_TIMEOUT=1 SUITE_TIMEOUT=1 E2E_RERUN_ON_BENCH=1; suite_lock test-shell-core.sh) 2>/dev/null"
split_refuses() {
  ! (source "$ROOT/bin/_e2e-suites.sh"; source "$ROOT/bin/_e2e-measure-host.sh"
    E2E_RERUN_ON_BENCH=1 SUITES=("$@"); measure_split) 2>/dev/null
}
check "refused for two suites" split_refuses test-a.sh test-b.sh
check "refused for a measurement" split_refuses test-idle-wakeups.sh

# prepare SCENARIO FIRST_CHECK: test-first.sh and test-second.sh for the
# window host stub.invalid, the bench host bench.invalid with its copy;
# the first check finds FIRST_CHECK, every later one nothing left
prepare() {
  local R="$T/$1/home/work/$NAME"
  S="$T/$1"
  setup "$1"
  cp "$ROOT/bin/_lib.sh" "$ROOT/bin/_lib-live.sh" "$ROOT/bin/_host.sh" "$S/root/bin/"
  # widened in the copy only, as the hosts are: test-first.sh may go to
  # the bench host, but in the unrunnable case
  [[ $1 == lock-unrunnable ]] || echo 'BENCH_RUNNABLE+=(test-first.sh)' >>"$S/root/bin/_e2e-lock-kind.sh"
  git -C "$S/root" add -A
  git -C "$S/root" -c user.name=t -c user.email=t@localhost commit -qm hosts
  # the bench copy's build-then: says how it was started, runs the suite
  printf '#!/bin/bash\necho "build-then held=${STUB_LOCK_HELD:-0} bench_run=${E2E_BENCH_RUN:-0} locked=${MARSPOT_BENCH_LOCKED:-0} $*" >>"%s/events"\nexec bin/_bounded.sh "$2" "bin/$4"\n' \
    "$S" >"$R/bin/_build_then.sh"
  chmod +x "$R/bin/_build_then.sh"
  cp -R "$R" "$S/home/work/$COPY"
  printf '%s\n' "$2" >"$S/clean.1"
  printf 'clean=0\n' >"$S/clean.2"
  printf 'clean=0\n' >"$S/clean.3"
}
# drive: the driver on test-first.sh and test-second.sh, the hosts stood in
drive() {
  rc=0
  env PATH="$S/stubs:$PATH" HOST=stub.invalid REMOTE_NAME="$NAME" E2E_BENCH_COPY="$COPY" E2E_MAX_WAIT=2 \
    MARSPOT_GUI_HOST=gui.invalid MARSPOT_BENCH_HOST=bench.invalid timeout 60 \
    "$S/root/bin/test-e2e-remote.sh" test-first.sh test-second.sh >"$S/driver.log" 2>&1 || rc=$?
}
on() { [[ -f $S/ssh.log ]] && grep -qE -- "(^| )$1 .*$2" <<<"$(tr -d '\\' <"$S/ssh.log")"; }
rec() { printf '%s\n' "$S/root/.dev/research/e2e-isolated-reruns.md"; }
SLOW="${LOAD#window: alone$'\n'}"

echo "bench: a load reason, the rerun on the bench host"
before_case=$failed
prepare lock-bench "$SLOW"
drive
check "exit 0 (got $rc)" test "$rc" -eq 0
check "the first run held gui on the window host" \
  grep -q '^bench-lock holding gui nested=0 --max-wait 2 --until +15m marspot-job e2e test-first.sh --key marspot:e2e:test-first$' "$S/events"
check "the rerun is said, with its class and where" \
  grep -q '==> isolated rerun: .* test-first.sh on stub.invalid: first run unreadable (load: tcc capture: before the run: the log stream did not start within 10 s); .*running it again on the bench host under bench$' "$S/driver.log"
check "then bench, its note and key" \
  grep -q '^bench-lock holding bench nested=0 --max-wait 1800 --until +45m marspot-job isolated rerun test-first.sh --key marspot:e2e:isolated-bench-test-first$' "$S/events"
check "on the bench host, in the bench copy, built in the hold, from the run dir" \
  on bench.invalid "cd ~/work/$COPY && .*E2E_BENCH_RUN=1 MARSPOT_BENCH_LOCKED=1 .*bench-lock bench .*bin/_build_then.sh 1800 900 - test-first.sh"
check "the suite ran inside that hold" grep -q '^build-then held=1 bench_run=1 locked=1 1800 900 - test-first.sh$' "$S/events"
check "no gui rerun on the window host" not grep -q 'holding gui .*isolated rerun' "$S/events"
check "nothing took bench on the window host" not on stub.invalid 'bench-lock bench'
check "no heavy hold on the bench host" not on bench.invalid 'bench-lock heavy'
check "the suite passed on the bench host's rerun" \
  grep -qE '^  PASS  [0-9]+s  test-first.sh  \(solo rerun under bench, bench on bench.invalid: the first run was unreadable\)$' "$S/driver.log"
check "the second suite held gui on the window host" \
  grep -q '^bench-lock holding gui nested=0 --max-wait 2 --until +15m marspot-job e2e test-second.sh --key marspot:e2e:test-second$' "$S/events"
check "a row went into the record with the bench host" \
  grep -qE '^\| [0-9-]+ [0-9:]+ JST \| test-first.sh on stub.invalid \| load: tcc capture: before the run: the log stream did not start within 10 s \| .*load1 at rerun not read \| bench on bench.invalid: PASS  [0-9]+s  test-first.sh \|$' "$(rec)"
check "one row only" test "$(grep -c 'test-first.sh on' "$(rec)")" -eq 1
check "the bench copy's local lock is gone" test ! -e "/tmp/marspot-bench-remote.$COPY.lock.d"
((failed > before_case)) && dump lock-bench

echo "unrunnable: a load reason, a suite not in BENCH_RUNNABLE"
before_case=$failed
prepare lock-unrunnable "$SLOW"
drive
check "exit 0 (got $rc)" test "$rc" -eq 0
check "said why it stays" grep -q 'running it again in a gui hold of its own (not known to launch only what a bench run copies' "$S/driver.log"
check "the rerun held gui on the same host" grep -q 'holding gui nested=0 --max-wait 1800 .*isolated rerun test-first.sh' "$S/events"
check "nothing went to the bench host" not on bench.invalid '.'
((failed > before_case)) && dump lock-unrunnable

echo "screen: a load reason next to another job's"
before_case=$failed
prepare lock-screen "$SLOW"$'\nunread: dock probe: index 6 before and after the suite next to another job'
drive
check "exit 0 (got $rc)" test "$rc" -eq 0
check "the rerun held gui on the same host" grep -q 'holding gui nested=0 --max-wait 1800 .*isolated rerun test-first.sh' "$S/events"
check "nothing went to the bench host" not on bench.invalid '.'
check "the record says screen and gui" grep -qE '\| screen: tcc capture: .* \| gui on stub.invalid: PASS' "$(rec)"
((failed > before_case)) && dump lock-screen

echo "bench-undecided: the bench host's rerun gets no bench hold"
before_case=$failed
prepare lock-bundecided "$SLOW"
: >"$S/refuse.bench"
drive
check "exit 3 (got $rc)" test "$rc" -eq 3
check "the bench host's run asked for bench" grep -q 'bench-lock gave up bench --max-wait 1800' "$S/events"
check "the suite is UNDECIDED" grep -qF '  UNDECIDED  test-first.sh  (first run unreadable; the solo rerun under bench, bench on bench.invalid: UNDECIDED  test-first.sh  (first run unreadable; the solo rerun got no bench hold))' "$S/driver.log"
check "the next suite still ran, and passed" grep -qE '==> PASS  [0-9]+s  test-second.sh' "$S/driver.log"
check "recorded once, by the run that started it" test "$(grep -c 'test-first.sh on' "$(rec)")" -eq 1
((failed > before_case)) && dump lock-bundecided

# bench_no_hold: the bench host's run got no hold of its copy in time:
# exit 3 there, the suite UNDECIDED here, recorded once, the next suite run
bench_no_hold() {
  check "exit 3 (got $rc)" test "$rc" -eq 3
  check "the bench host's run gave no verdict" \
    grep -qF '  UNDECIDED  test-first.sh  (first run unreadable; the solo rerun under bench, bench on the bench host: no verdict (exit 3))' "$S/driver.log"
  check "not failed" not grep -q 'FAIL  test-first.sh' "$S/driver.log"
  check "nothing took bench" not grep -q 'holding bench' "$S/events"
  check "the next suite still ran, and passed" grep -qE '==> PASS  [0-9]+s  test-second.sh' "$S/driver.log"
  check "recorded once" test "$(grep -c 'test-first.sh on' "$(rec)")" -eq 1
}

echo "bench-sync: the bench host's copy is not synced in time"
before_case=$failed
prepare lock-bsync "$SLOW"
printf '#!/bin/bash\n[[ $1 != bench.invalid ]] || { echo "bench-lock: gave up after 2s" >&2; exit 12; }\nexit 0\n' \
  >"$S/stubs/remote-sync"
drive
bench_no_hold
((failed > before_case)) && dump lock-bsync

echo "bench-syncfail: the bench host's sync fails on its own"
before_case=$failed
prepare lock-bsyncfail "$SLOW"
printf '#!/bin/bash\n[[ $1 != bench.invalid ]] || { echo "remote-sync: bench.invalid has no rsync 3.x" >&2; exit 2; }\nexit 0\n' \
  >"$S/stubs/remote-sync"
drive
check "not 3 (got $rc)" test "$rc" -ne 3
check "the suite failed" grep -q 'FAIL  test-first.sh' "$S/driver.log"
check "no undecided" not grep -q 'UNDECIDED  test-first.sh' "$S/driver.log"
((failed > before_case)) && dump lock-bsyncfail

echo "bench-copylock: the bench copy's local lock stays held (30 s)"
before_case=$failed
prepare lock-bcopy "$SLOW"
mkdir "/tmp/marspot-bench-remote.$COPY.lock.d"
echo $$ >"/tmp/marspot-bench-remote.$COPY.lock.d/pid"
echo "test-e2e-rerun-route $$" >"/tmp/marspot-bench-remote.$COPY.lock.d/who"
drive
rm -rf "/tmp/marspot-bench-remote.${COPY:?}.lock.d"
bench_no_hold
check "it waited for the copy's lock" grep -q "marspot-bench-remote.$COPY.lock.d is held here by pid $$" "$S/driver.log"
((failed > before_case)) && dump lock-bcopy

if ((failed)); then
  exit 1
fi
echo "PASS: test-e2e-rerun-route"
