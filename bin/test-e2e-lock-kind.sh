#!/usr/bin/env bash
# bin/test-e2e-lock-kind.sh — which hold of the runner's bench lock each
# window suite of bin/test-e2e-remote.sh takes, and what it says of itself:
#
#   kind      : a window suite takes gui, the ones named in E2E_EXCLUSIVE
#               and the solo rerun too; E2E_LOCK=bench takes bench, and it
#               and a measurement only in the bench host's measuring run
#               (refused elsewhere), the measure-*.sh tools too, with
#               no budget; bench is taken only on a host granting it; the
#               --until reads "+Nm marspot-job e2e SUITE", N the suite's
#               expected minutes (its limit when it has no reading), or
#               E2E_UNTIL; every default suite has a reading; the key is
#               marspot:e2e:SUITE, marspot:e2e:bench-SUITE for a hold that
#               builds first, marspot:e2e:isolated-SUITE for the solo
#               rerun, marspot:e2e:build for the build
#   rerun     : which first runs are run again alone: a passing suite's
#               unreadable check in a gui hold, or a foreign app in an
#               exclusive suite's; never_held tells bench-lock's 75 from
#               the suite's own
#   record    : the solo rerun's row (| escaped) goes into the main
#               checkout's record of isolated reruns, header written once
#   lock-rerun: driven end to end, a suite whose gui hold's check could
#               not be read runs once more in a gui hold of its own, the
#               host's load1 recorded, each hold taken
#               by its own login (never one inside another), the build
#               under heavy, the suite passes on the solo run, and its
#               result is said and recorded
#               each hold's check runs before that hold is let go, and
#               its result is read from the hold's own output, not by
#               another login afterwards
#   lock-gone : the host answers no login once a hold ends (restarted
#               the moment the lock is let go): the result read in the
#               hold still counts, for the gui hold and the solo rerun;
#               the run still exits 1, as nothing shows
#               the suite's own paths were removed from the host
#   lock-undecided: the solo rerun gets no gui hold: the suite is
#               UNDECIDED, the next suite still runs, the run exits 3
#   lock-failed: a suite that failed itself is not rerun
#   lock-own75: a solo rerun whose suite exits 75 is a failure, not
#               UNDECIDED: its leftover stops the run, its sandbox kept
#   lock-cap  : a fourth solo rerun in one run stops it as a failure
#
# Runs on this machine in seconds with the stand-ins of
# bin/_e2e-driver-stubs.sh; reaches no runner and launches nothing.
# e2e-no-window: reads the lock choice and suite lists of bin/test-e2e-remote.sh; launches nothing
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
kind test-shell-core.sh 'gui --max-wait 3600 --until +3m\ marspot-job\ e2e\ test-shell-core.sh --key marspot:e2e:test-shell-core' 'bin/_bounded.sh 900 bin/test-shell-core.sh'
kind test-session-ownership.sh 'gui --max-wait 3600 --until +4m\ marspot-job\ e2e\ test-session-ownership.sh --key marspot:e2e:test-session-ownership' \
  'bin/_bounded.sh 900 bin/test-session-ownership.sh' E2E_EXCLUSIVE=test-session-ownership.sh
kind test-reopen-after-quit.sh 'gui --max-wait 3600 --until +13m\ marspot-job\ e2e\ test-reopen-after-quit.sh --key marspot:e2e:test-reopen-after-quit' 'bin/_bounded.sh 900'
kind test-idle-wakeups.sh 'bench --max-wait 3600 --until +44m\ marspot-job\ e2e\ test-idle-wakeups.sh --key marspot:e2e:bench-test-idle-wakeups' \
  'bin/_build_then.sh 1800 900 - test-idle-wakeups.sh' E2E_LOCK=bench measure_run=1
check "a measurement outside the bench host's measuring run is refused" \
  bash -c "! (source '$ROOT/bin/_e2e-suites.sh'; source '$ROOT/bin/_lock-mark.sh'; source '$ROOT/bin/_e2e-lock-kind.sh'
    MAX_WAIT=1 BUILD_TIMEOUT=1 SUITE_TIMEOUT=1 E2E_LOCK=bench; suite_lock test-awake-cost.sh) 2>/dev/null"
for t in measure-app-footprint.sh measure-latency.sh measure-pane-control.sh measure-shader-warm.sh measure-startup.sh; do
  check "$t is a measurement, refused outside the measuring run, with no budget" \
    bash -c "source '$ROOT/bin/_e2e-suites.sh'; source '$ROOT/bin/_lock-mark.sh'; source '$ROOT/bin/_e2e-lock-kind.sh'
      MAX_WAIT=1 BUILD_TIMEOUT=1 SUITE_TIMEOUT=1; ! suite_lock $t 2>/dev/null && ! has_budget $t"
done
check "a budgeted measurement keeps its budget" bash -c "source '$ROOT/bin/_e2e-suites.sh'; has_budget test-idle-wakeups.sh"
# what record_result says of a suite's exit 1
exit1_says() {
  bash -c "source '$ROOT/bin/_e2e-suites.sh'; source '$ROOT/bin/_e2e-remote-lib.sh'; drop_sandbox() { :; }
    HOST=h MAX_WAIT=1 SUITE_TIMEOUT=1; suite=$1 suite_rc=1 left_rc=0 left_why= left_ls= secs=1 current_sd=/x
    results=(); kept_sds=(); record_result 2>&1 >/dev/null"
}
check "a measure tool's exit 1 is its own failure, not a budget" \
  test "$(exit1_says measure-latency.sh)" = 'FAIL: measure-latency.sh: exit 1 (state dir kept: h:/x)'
check "a budgeted measurement's exit 1 is over budget" \
  test "$(exit1_says test-idle-wakeups.sh)" = 'FAIL: test-idle-wakeups.sh: over budget, measured on a quiet host (state dir kept: h:/x)'
check "bench is taken only where the runner grants it" \
  bash -c "source '$ROOT/bin/_e2e-hosts.sh'; (bench_host_check mini3 x) && ! (bench_host_check mini2 x 2>/dev/null) && ! (bench_host_check mini x 2>/dev/null)"
kind test-first.sh 'gui --max-wait 3600 --until +15m\ marspot-job\ e2e\ test-first.sh --key marspot:e2e:test-first' 'bin/_bounded.sh 900'
kind test-shell-core.sh 'bench --max-wait 3600 --until +33m\ marspot-job\ e2e\ test-shell-core.sh --key marspot:e2e:bench-test-shell-core' \
  'bin/_build_then.sh 1800 900 - test-shell-core.sh' E2E_LOCK=bench measure_run=1
check "E2E_LOCK=bench outside the bench host's measuring run is refused" \
  bash -c "! (source '$ROOT/bin/_e2e-suites.sh'; source '$ROOT/bin/_lock-mark.sh'; source '$ROOT/bin/_e2e-lock-kind.sh'
    MAX_WAIT=1 BUILD_TIMEOUT=1 SUITE_TIMEOUT=1 E2E_LOCK=bench; suite_lock test-shell-core.sh) 2>/dev/null"
kind test-shell-core.sh 'gui --max-wait 3600 --until +40m\ marspot-job\ e2e\ test-shell-core.sh --key marspot:e2e:test-shell-core' 'bin/_bounded.sh' E2E_UNTIL=+40m
rerun_lock test-reseat-bound.sh
echo "  test-reseat-bound.sh solo rerun: $lock  [$run]"
check "the solo rerun is gui, 1800 s, its note says so" \
  test "$lock" = 'gui --max-wait 1800 --until +2m\ marspot-job\ isolated\ rerun\ test-reseat-bound.sh --key marspot:e2e:isolated-test-reseat-bound'
check "a key names no date or count" bash -c "source '$ROOT/bin/_lock-mark.sh'; ! lock_key e2e test-x-20261130 2>/dev/null && ! lock_key E2E x 2>/dev/null"
defaults=("${DEFAULT_SUITES[@]}")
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
check "gui, check unreadable" wants_rerun test-a.sh "$G" 0 5 "$UNREAD"
check "not: gui, the check never ran" not wants_rerun test-a.sh "$G" 0 5 'no result file: the check did not run'
check "not: bench, check unreadable" not wants_rerun test-a.sh 'bench --max-wait 1' 0 5 "$UNREAD"
check "not: gui, something left" not wants_rerun test-a.sh "$G" 0 4 $'left: record: x\nclean=1'
check "exclusive, a foreign app in its window" alone test-a.sh "$G" 0 0 "$FOREIGN"
check "not: exclusive, alone in its window" not alone test-a.sh "$G" 0 0 $'window: alone\nclean=0'
check "not: shared suite, a foreign app" not wants_rerun test-a.sh "$G" 0 0 "$FOREIGN"
check "not: the suite itself failed, check unreadable" not wants_rerun test-a.sh "$G" 1 5 "$UNREAD"
check "gui, a state not made (exit 3), check unreadable" wants_rerun test-one-app-record.sh "$G" 3 5 "$UNREAD"
check "not: exit 3 of a suite that has no unmade states" not wants_rerun test-a.sh "$G" 3 5 "$UNREAD"
check "not: exclusive, the suite failed, a foreign app" not alone test-a.sh "$G" 1 0 "$FOREIGN"

echo "never-held: a 75 that is bench-lock giving up, not the suite's own"
check "75, no result file" never_held 75 'cat: /tmp/msp-e2e-x-1r.clean: No such file or directory'
check "not: 75 from the suite, its check written" not never_held 75 $'suite_rc=75\nclean=0'
check "not: 75 from the suite, check unreadable" not never_held 75 $'suite_rc=75\nclean=2'
check "not: exit 0" not never_held 0 'no result file: the check did not run'

echo "record: one row per solo rerun, in the main checkout"
REC="$T/rec"
git init -q "$REC"
git -C "$REC" -c user.name=t -c user.email=t@localhost commit -q --allow-empty -m t
git -C "$REC" worktree add -q "$T/rec-wt" -b wt
(# shellcheck source=bin/_e2e-attempt.sh
  source "$ROOT/bin/_e2e-attempt.sh"
  ROOT="$T/rec-wt" HOST=h1
  rerun_when="2026-11-30 01:02 JST" rerun_why="dock: a|b" rerun_window="shared-window 1 2" rerun_route="gui on h1"
  note_rerun test-a.sh "FAIL  3s  test-a.sh  (exit 1|2)"
  rerun_when="2026-11-30 01:09 JST"
  note_rerun test-b.sh "PASS  4s  test-b.sh") >"$T/rec.out"
F="$REC/.dev/research/e2e-isolated-reruns.md"
check "the record is in the main checkout, not the worktree" test -f "$F"
check "its header is written once" test "$(grep -c '^| 日期 | suite |' "$F")" -eq 1
check "the row escapes |" grep -qF '| 2026-11-30 01:02 JST | test-a.sh on h1 | dock: a\|b | shared-window 1 2 | gui on h1: FAIL  3s  test-a.sh  (exit 1\|2) |' "$F"
check "rows are appended" test "$(grep -c '^| 2026-11-30' "$F")" -eq 2
check "the result is said too" grep -qF '==> isolated rerun of test-b.sh on h1 (gui on h1): PASS  4s  test-b.sh' "$T/rec.out"

# run_driver SCENARIO [SUITE...]: the suites (both stand-ins by default),
# the far side's lock and check stood in
run_driver() {
  local S="$T/$1" s
  shift
  (($#)) || set -- test-first.sh test-second.sh
  rc=0
  for s in "$@"; do
    [[ $s == test-first.sh ]] && continue
    cp "$S/home/work/$NAME/bin/test-first.sh" "$S/home/work/$NAME/bin/$s"
    [[ -f $S/root/bin/$s ]] || { : >"$S/root/bin/$s"; git -C "$S/root" add "bin/$s"; }
  done
  git -C "$S/root" -c user.name=t -c user.email=t@localhost commit -qm suites >/dev/null 2>&1 || true
  PATH="$S/stubs:$PATH" HOST=stub.invalid REMOTE_NAME="$NAME" E2E_MAX_WAIT=2 timeout 60 \
    "$S/root/bin/test-e2e-remote.sh" "$@" >"$S/driver.log" 2>&1 || rc=$?
}
rec_of() { printf '%s\n' "$T/$1/root/.dev/research/e2e-isolated-reruns.md"; }
# check_in_holds EVENTS: every hold taken saw the check before it was let go
check_in_holds() {
  awk '/^bench-lock holding / { h++; inh = 1; seen = 0 }
    /^suite-clean check held=1/ && inh { seen = 1 }
    /^bench-lock released/ { if (inh && !seen) bad = 1; inh = 0 }
    END { exit (h == 0 || bad || inh) }' "$1"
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
check "the build held heavy" grep -qF -- "bench-lock heavy --max-wait 2 --until +1800\\ marspot-job\\ e2e\\ $NAME --key marspot:e2e:build bin/_bounded.sh 1800" "$S/ssh.log"
check "the first suite held gui first" grep -q '^bench-lock holding gui nested=0 --max-wait 2 --until +15m marspot-job e2e test-first.sh --key marspot:e2e:test-first$' "$S/events"
check "then a gui hold of its own, not inside the first" before "$S/events" 'bench-lock holding gui' \
  'bench-lock holding gui nested=0 --max-wait 1800 --until +15m marspot-job isolated rerun test-first.sh --key marspot:e2e:isolated-test-first$'
check "the first gui hold was let go before the rerun's" \
  test "$(sed -n '/holding gui .*e2e test-first/,/holding gui .*isolated rerun/p' "$S/events" | grep -c released)" -ge 1
check "no bench hold was taken" bash -c "! grep -q 'holding bench' '$S/events'"
check "the host's load was asked for" grep -qF 'sysctl -n vm.loadavg' "$S/ssh.log"
check "no hold was taken inside another" bash -c "! grep -q 'nested=1' '$S/events'"
check "the rerun is said, with why and who" grep -q '==> isolated rerun: .* test-first.sh on stub.invalid: first run unreadable (unknown: dock probe: index 3 before and after); window: shared-window (holding at check: 4242); load1 not read; running it again in a gui hold of its own$' "$S/driver.log"
check "the suite passed on the solo run" grep -qE 'PASS  [0-9]+s  test-first.sh  \(solo rerun under gui' "$S/driver.log"
check "the second suite held gui" grep -q 'holding gui nested=0 --max-wait 2 --until +15m marspot-job e2e test-second.sh --key marspot:e2e:test-second$' "$S/events"
check "the first run's sandbox went" bash -c "! ls -d '$S'/tmp/msp-e2e-*-1 2>/dev/null"
check "the rerun's result is said" grep -qE '==> isolated rerun of test-first.sh on stub.invalid \(gui on stub.invalid\): PASS  [0-9]+s  test-first.sh$' "$S/driver.log"
check "a row went into the record" grep -qE '^\| [0-9-]+ [0-9:]+ JST \| test-first.sh on stub.invalid \| unknown: dock probe: index 3 before and after \| shared-window \(holding at check: 4242\); load1 at rerun not read \| gui on stub.invalid: PASS  [0-9]+s  test-first.sh \|$' "$(rec_of lock-rerun)"
check "each hold ran its check before it was let go" check_in_holds "$S/events"
# every login that names a .clean file, less the sandbox removals, is a hold's own command
check "the check's result was read from the hold's output, no later login" \
  test "$(grep '\.clean' "$S/ssh.log" | grep -vc "sh -c 'rm -rf ")" -eq "$(grep -c 'bench-lock.*bin/test-' "$S/ssh.log")"
check "the check's block is not shown twice" test "$(grep -c '^@@e2e-clean' "$S/driver.log")" -eq 0
((failed > before_case)) && dump lock-rerun

for when in 1 2; do
  echo "lock-gone: the host answers no login once hold $when ends"
  before_case=$failed
  setup "lock-gone$when"
  S="$T/lock-gone$when"
  if ((when == 1)); then
    printf 'clean=0\n' >"$S/clean.1"
  else
    printf '%s\n' "${UNREAD#suite_rc=0$'\n'}" >"$S/clean.1"
    printf 'clean=0\n' >"$S/clean.2"
  fi
  echo "$when" >"$S/gone-after"
  run_driver "lock-gone$when" test-first.sh
  # the suite's paths could be neither removed nor listed once the host
  # went: an unread listing is never clean, so the passing suite still
  # fails the run
  check "exit 1 (got $rc)" test "$rc" -eq 1
  check "the host went away after hold $when" test -e "$S/host-gone"
  check "the removal's failure is said" grep -q 'and its files failed (exit 255)' "$S/driver.log"
  check "the summary has the listing as UNREAD" \
    grep -qE '^  UNREAD  whether this run left paths of its own on stub\.invalid \(exit 255\)$' "$S/driver.log"
  check "no suite failed" bash -c "! grep -qE '^  FAIL ' '$S/driver.log'"
  check "each hold ran its check before it was let go" check_in_holds "$S/events"
  if ((when == 1)); then
    check "the suite passed in its gui hold" grep -qE '==> PASS  [0-9]+s  test-first.sh$' "$S/driver.log"
  else
    check "the suite passed on the solo run" grep -qE 'PASS  [0-9]+s  test-first.sh  \(solo rerun under gui' "$S/driver.log"
  fi
  check "not unreadable" bash -c "! grep -q 'could not be read' '$S/driver.log'"
  ((failed > before_case)) && dump "lock-gone$when"
done

echo "lock-undecided: the solo rerun gets no gui hold"
before_case=$failed
setup lock-undecided
S="$T/lock-undecided"
printf '%s\n' "${UNREAD#suite_rc=0$'\n'}" >"$S/clean.1"
printf 'clean=0\n' >"$S/clean.2"
: >"$S/refuse.rerun"
run_driver lock-undecided
check "exit 3 (got $rc)" test "$rc" -eq 3
check "the solo rerun asked for gui" grep -q 'bench-lock gave up gui --max-wait 1800' "$S/events"
check "the suite is UNDECIDED" grep -q 'UNDECIDED  test-first.sh  (first run unreadable' "$S/driver.log"
check "the next suite still ran, and passed" grep -qE '==> PASS  [0-9]+s  test-second.sh' "$S/driver.log"
check "no state dir of the rerun was left" bash -c "! ls -d '$S'/tmp/msp-e2e-*-1r 2>/dev/null"
check "the record has it as undecided" grep -qE '^\| .* \| test-first.sh on stub.invalid \| .* \| gui on stub.invalid: UNDECIDED: no gui hold within 1800s \|$' "$(rec_of lock-undecided)"
((failed > before_case)) && dump lock-undecided

echo "lock-failed: the suite itself failed with its check unreadable: no rerun"
before_case=$failed
setup lock-failed
S="$T/lock-failed"
printf 'suite_rc=1\n%s\n' "${UNREAD#suite_rc=0$'\n'}" >"$S/clean.1"
run_driver lock-failed
check "exit 1 (got $rc)" test "$rc" -eq 1
check "no rerun hold was taken" bash -c "! grep -q 'isolated rerun' '$S/events'"
check "the suite failed on its own status" grep -q 'FAIL: test-first.sh: exit 1, but what stub.invalid has left could not be read' "$S/driver.log"
check "nothing went into the record" test ! -e "$(rec_of lock-failed)"
((failed > before_case)) && dump lock-failed

echo "lock-own75: the solo rerun held gui and the suite itself exited 75"
before_case=$failed
setup lock-own75
S="$T/lock-own75"
printf '%s\n' "${UNREAD#suite_rc=0$'\n'}" >"$S/clean.1"
printf 'suite_rc=75\nleft: record: Foreground pid=1 /tmp/msp-e2e-x/Marspot.app\nclean=1\n' >"$S/clean.2"
run_driver lock-own75
check "exit 1 (got $rc)" test "$rc" -eq 1
check "not UNDECIDED" bash -c "! grep -q UNDECIDED '$S/driver.log'"
check "a failure, not a lock that was never got" grep -q 'FAIL: test-first.sh: exit 75, but left something on stub.invalid' "$S/driver.log"
check "the left check stopped the run" grep -q '==> test-first.sh left something on stub.invalid .*; starting no other suite' "$S/driver.log"
check "the second suite never ran" bash -c "! grep -q 'test-second.sh' '$S/events'"
check "the rerun's sandbox is kept" bash -c "ls -d '$S'/tmp/msp-e2e-*-1r >/dev/null 2>&1"
check "the record has the failure" grep -qE '\| gui on stub.invalid: FAIL  [0-9]+s  test-first.sh  \(exit 75, but left something' "$(rec_of lock-own75)"
((failed > before_case)) && dump lock-own75

echo "lock-cap: a fourth solo rerun in one run is a stop"
before_case=$failed
setup lock-cap
S="$T/lock-cap"
for n in 1 3 5 7; do printf '%s\n' "${UNREAD#suite_rc=0$'\n'}" >"$S/clean.$n"; done
for n in 2 4 6; do printf 'clean=0\n' >"$S/clean.$n"; done
run_driver lock-cap test-first.sh test-second.sh test-third.sh test-fourth.sh test-fifth.sh
check "exit 1 (got $rc)" test "$rc" -eq 1
check "three solo reruns were taken" test "$(grep -c 'holding gui .*isolated rerun' "$S/events")" -eq 3
check "the fourth is refused" grep -q '==> too many isolated reruns: test-fourth.sh would be number 4 in this run' "$S/driver.log"
check "it is a failure in the summary" grep -q 'FAIL  test-fourth.sh  (too many isolated reruns' "$S/driver.log"
check "the fifth suite never ran" bash -c "! grep -q 'test-fifth.sh' '$S/events'"
check "the record has three rows" test "$(grep -c 'on stub.invalid' "$(rec_of lock-cap)")" -eq 3
((failed > before_case)) && dump lock-cap

if ((failed)); then
  exit 1
fi
echo "PASS: test-e2e-lock-kind"
