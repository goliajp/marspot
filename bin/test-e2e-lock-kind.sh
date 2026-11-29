#!/usr/bin/env bash
# bin/test-e2e-lock-kind.sh — which hold of the runner's bench lock each
# window suite of bin/test-e2e-remote.sh takes, and what it says of itself:
#
#   kind      : a window suite takes gui, the ones named in E2E_EXCLUSIVE
#               too; a measurement and E2E_LOCK=bench take bench; the
#               --until reads "+Nm marspot-job e2e SUITE", N the suite's
#               expected minutes (its limit when it has no reading), or
#               E2E_UNTIL; every default suite has a reading
#   rerun     : which first runs are run again alone: an unreadable check
#               in a gui hold, or a foreign app in an exclusive suite's
#   lock-rerun: driven end to end, a suite whose gui hold's check could
#               not be read runs once more under bench, each hold taken
#               by its own login (never one inside another), the build
#               under heavy, and the suite passes on the solo run
#   lock-undecided: the solo rerun gets no bench hold: the suite is
#               UNDECIDED, the next suite still runs, the run exits 3
#
# Runs on this machine in seconds with the stand-ins of
# bin/_e2e-driver-stubs.sh; reaches no runner and launches nothing.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
T="$(mktemp -d /tmp/marspot-e2e-lockkind.XXXXXX)"
NAME="lockkind-test-$$"
LOCK="/tmp/marspot-e2e-remote.$NAME.lock.d"
drv=""
failed=0
# shellcheck source=bin/_e2e-driver-stubs.sh
source "$ROOT/bin/_e2e-driver-stubs.sh"
trap cleanup EXIT

# shellcheck source=bin/_e2e-suites.sh
source "$ROOT/bin/_e2e-suites.sh"
# shellcheck source=bin/_lock-mark.sh
source "$ROOT/bin/_lock-mark.sh"
# shellcheck source=bin/_e2e-lock-kind.sh
source "$ROOT/bin/_e2e-lock-kind.sh"
MAX_WAIT=3600 BUILD_TIMEOUT=1800 SUITE_TIMEOUT=900

# kind SUITE WANT_LOCK WANT_RUN_PREFIX [VAR=VALUE...]: suite_lock's choice
kind() {
  local suite=$1 want=$2 run_want=$3 lock run
  shift 3
  # shellcheck disable=SC2163 # each argument is NAME=VALUE
  (for kv in "$@"; do export "$kv"; done
    suite_lock "$suite"
    echo "  $suite${*:+ ($*)}: $lock  [$run]"
    [[ $lock == "$want" && $run == "$run_want"* ]]) || { echo "  FAIL  wanted: $want  [$run_want...]"; failed=1; }
}

echo "kind: which hold, and its --until"
kind test-shell-core.sh 'gui --max-wait 3600 --until +3m\ marspot-job\ e2e\ test-shell-core.sh' 'bin/_bounded.sh 900 bin/test-shell-core.sh'
kind test-session-ownership.sh 'gui --max-wait 3600 --until +4m\ marspot-job\ e2e\ test-session-ownership.sh' \
  'bin/_bounded.sh 900 bin/test-session-ownership.sh' E2E_EXCLUSIVE=test-session-ownership.sh
kind test-reopen-after-quit.sh 'gui --max-wait 3600 --until +13m\ marspot-job\ e2e\ test-reopen-after-quit.sh' 'bin/_bounded.sh 900'
kind test-idle-wakeups.sh 'bench --max-wait 3600 --until +14m\ marspot-job\ e2e\ test-idle-wakeups.sh' 'bin/_bounded.sh 900'
kind test-first.sh 'gui --max-wait 3600 --until +15m\ marspot-job\ e2e\ test-first.sh' 'bin/_bounded.sh 900'
kind test-shell-core.sh 'bench --max-wait 3600 --until +33m\ marspot-job\ e2e\ test-shell-core.sh' \
  'bin/_build_then.sh 1800 900 - test-shell-core.sh' E2E_LOCK=bench
kind test-shell-core.sh 'gui --max-wait 3600 --until +40m\ marspot-job\ e2e\ test-shell-core.sh' 'bin/_bounded.sh' E2E_UNTIL=+40m
rerun_lock test-reseat-bound.sh
echo "  test-reseat-bound.sh solo rerun: $lock  [$run]"
check "the solo rerun is bench, 1800 s, its note says so" \
  test "$lock" = 'bench --max-wait 1800 --until +2m\ marspot-job\ isolated\ rerun\ test-reseat-bound.sh'
defaults=()
while IFS= read -r s; do defaults+=("$s"); done \
  < <(sed -n '/^DEFAULT_SUITES=(/,/^)/p' "$ROOT/bin/test-e2e-remote.sh" | grep -oE 'test-[a-z0-9-]+\.sh')
missing=""
for s in "${defaults[@]}"; do [[ -n $(expected_secs "$s") ]] || missing+=" $s"; done
check "every one of the ${#defaults[@]} default suites has a reading${missing:+ (missing:$missing)}" test -z "$missing"
check "bin/_e2e-own-jobs.py reads the note as ours" \
  /usr/bin/python3 -c 'import re,sys; sys.exit(0 if re.search(r"marspot-job [a-z]", sys.argv[1]) else 1)' \
  "$(eval "printf '%s ' $(suite_until test-shell-core.sh)")"

echo "rerun: which first runs are run again alone"
UNREAD=$'suite_rc=0\nwindow: shared-window (holding at check: 4242)\nunread: dock probe: index 3 before and after\nclean=2'
FOREIGN=$'suite_rc=0\nwindow: shared-window (1 lock take/release in the window)\ninfo: foreign app 512 /Applications/X.app\nclean=0'
G='gui --max-wait 3600 --until x'
not() { ! "$@"; }
alone() { E2E_EXCLUSIVE="x.sh test-a.sh" wants_rerun "$@"; }
check "gui, check unreadable" wants_rerun test-a.sh "$G" 5 "$UNREAD"
check "not: gui, the check never ran" not wants_rerun test-a.sh "$G" 5 'no result file: the check did not run'
check "not: bench, check unreadable" not wants_rerun test-a.sh 'bench --max-wait 1' 5 "$UNREAD"
check "not: gui, something left" not wants_rerun test-a.sh "$G" 4 $'left: record: x\nclean=1'
check "exclusive, a foreign app in its window" alone test-a.sh "$G" 0 "$FOREIGN"
check "not: exclusive, alone in its window" not alone test-a.sh "$G" 0 $'window: alone\nclean=0'
check "not: shared suite, a foreign app" not wants_rerun test-a.sh "$G" 0 "$FOREIGN"

# run_driver SCENARIO: both suites, the far side's lock and check stood in
run_driver() {
  local S="$T/$1"
  rc=0
  cp "$S/home/work/$NAME/bin/test-first.sh" "$S/home/work/$NAME/bin/test-second.sh"
  PATH="$S/stubs:$PATH" HOST=stub.invalid REMOTE_NAME="$NAME" E2E_MAX_WAIT=2 timeout 60 \
    "$S/root/bin/test-e2e-remote.sh" test-first.sh test-second.sh >"$S/driver.log" 2>&1 || rc=$?
}

echo "lock-rerun: the gui hold's check is unreadable, the solo run is clean"
before_case=$failed
setup lock-rerun
S="$T/lock-rerun"
printf '%s\n' "${UNREAD#suite_rc=0$'\n'}" >"$S/clean.1"
printf 'clean=0\n' >"$S/clean.2"
printf 'clean=0\n' >"$S/clean.3"
run_driver lock-rerun
check "exit 0 (got $rc)" test "$rc" -eq 0
check "the build held heavy" grep -qF -- "bench-lock heavy --max-wait 2 --until +1800\\ marspot-job\\ e2e\\ $NAME bin/_bounded.sh 1800" "$S/ssh.log"
check "the first suite held gui first" grep -q '^bench-lock holding gui nested=0 --max-wait 2 --until +15m marspot-job e2e test-first.sh$' "$S/events"
check "then bench alone, not inside the gui hold" before "$S/events" 'bench-lock holding gui' \
  'bench-lock holding bench nested=0 --max-wait 1800 --until +15m marspot-job isolated rerun test-first.sh'
check "the gui hold was let go before the bench one" test "$(sed -n '/holding gui/,/holding bench/p' "$S/events" | grep -c released)" -ge 1
check "no hold was taken inside another" bash -c "! grep -q 'nested=1' '$S/events'"
check "the rerun is said, with why and who" grep -q '==> isolated rerun: .* test-first.sh on stub.invalid: first run unreadable (dock probe: index 3 before and after); window: shared-window (holding at check: 4242)' "$S/driver.log"
check "the suite passed on the solo run" grep -qE 'PASS  [0-9]+s  test-first.sh  \(solo rerun under bench' "$S/driver.log"
check "the second suite held gui" grep -q 'holding gui nested=0 --max-wait 2 --until +15m marspot-job e2e test-second.sh$' "$S/events"
check "the first run's sandbox went" bash -c "! ls -d '$S'/tmp/msp-e2e-*-1 2>/dev/null"
((failed > before_case)) && dump lock-rerun

echo "lock-undecided: the solo rerun gets no bench hold"
before_case=$failed
setup lock-undecided
S="$T/lock-undecided"
printf '%s\n' "${UNREAD#suite_rc=0$'\n'}" >"$S/clean.1"
printf 'clean=0\n' >"$S/clean.2"
: >"$S/refuse.bench"
run_driver lock-undecided
check "exit 3 (got $rc)" test "$rc" -eq 3
check "the solo rerun asked for bench" grep -q 'bench-lock gave up bench --max-wait 1800' "$S/events"
check "the suite is UNDECIDED" grep -q 'UNDECIDED  test-first.sh  (first run unreadable' "$S/driver.log"
check "the next suite still ran, and passed" grep -qE '==> PASS  [0-9]+s  test-second.sh' "$S/driver.log"
check "no state dir of the rerun was left" bash -c "! ls -d '$S'/tmp/msp-e2e-*-1r 2>/dev/null"
((failed > before_case)) && dump lock-undecided

if ((failed)); then
  exit 1
fi
echo "PASS: test-e2e-lock-kind"
