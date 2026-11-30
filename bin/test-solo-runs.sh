#!/usr/bin/env bash
# bin/test-solo-runs.sh — bin/test-fresh-install.sh and
# bin/test-release-update.sh, the runs that launch a Marspot.app of their
# own outside the window suites, as far as the runner's lock goes:
#
#   fresh-lock  : the run on the runner holds gui, its --until
#                 "+2m marspot-job fresh-install RUN", its key
#                 marspot:release:fresh-install; nothing holds heavy;
#                 the job's directory goes when it ends
#   relupd-lock : the same for a release update with WINDOWS=3,
#                 "+2m marspot-job release-update RUN", key
#                 marspot:release:update-test, the windows passed on
#   own-before  : a job of ours holds the lock all along: after E2E_MAX_WAIT
#                 it stops, exit 76, NOT STARTED, never asking for the lock,
#                 its directories gone
#   own-inlock  : a job of ours took the lock beside the hold: the runner's
#                 side stops before mounting anything, exit 76, NOT STARTED,
#                 the run's directory gone
#   stop        : TERM while the job holds the lock: its whole process
#                 group on the runner is stopped, nothing of it stays, exit
#                 130
#   nolock      : the lock not had within E2E_MAX_WAIT (bench-lock exits
#                 75, the runner's side never runs): the release update's
#                 directory with the older image goes too
#   prep        : a copy to the runner fails: exit 1, nothing of the run
#                 stays
#   overtime    : a job still running when its follow runs out is ended
#                 as a stop ends it: 124, its group gone, its directory
#                 gone once it has ended
#
# Runs on this machine in about half a minute and reaches no runner: ssh
# and scp are stand-ins that run the runner's commands here with /tmp/
# moved into a scratch directory, and bench-lock a stand-in that only
# writes down how it was asked.  No app is launched.
# e2e-no-window: drives the fresh-install and release-update runners against local stand-ins of ssh and bench-lock; launches no app
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
T="$(mktemp -d /tmp/marspot-solo-test.XXXXXX)"
drv=""
failed=0
cleanup() {
  [[ -z $drv ]] || kill -TERM "$drv" 2>/dev/null || true
  rm -rf "${T:?}"
}
trap cleanup EXIT
check() { # description, then a command that holds
  local what=$1
  shift
  if "$@"; then echo "  ok    $what"; else echo "  FAIL  $what"; failed=1; fi
}
not() { ! "$@"; }

# $1 scenario: stand-ins under $T/$1
setup() {
  local S="$T/$1"
  mkdir -p "$S/stubs" "$S/tmp" "$S/rel"
  : >"$S/rel/marspot-aarch64-apple-darwin.tar.gz"
  : >"$S/rel/marspot-aarch64-apple-darwin.tar.gz.sig"
  echo '{"tag_name": "v9.9.9"}' >"$S/rel/feed.json"
  : >"$S/Marspot.dmg"
  cat >"$S/stubs/ssh" <<EOF
#!/bin/bash
cmd="\${!#}"
printf '%s\n' "\$cmd" >>"$S/ssh.log"
cmd="\${cmd//\/tmp\//$S/tmp/}"
cmd="\${cmd//\/usr\/local\/bin\/bench-lock/$S/stubs/bench-lock}"
exec bash -c "\$cmd"
EOF
  cat >"$S/stubs/scp" <<EOF
#!/bin/bash
[[ -e "$S/scp-fail" ]] && exit 1
args=()
for a; do [[ \$a == -q ]] || args+=("\$a"); done
dest="\${args[\${#args[@]}-1]#*:}"
dest="\${dest//\/tmp\//$S/tmp/}"
cp "\${args[@]:0:\${#args[@]}-1}" "\$dest"
[[ -d \$dest && -f "$S/own-jobs.py" ]] && cp "$S/own-jobs.py" "\$dest/_e2e-own-jobs.py"
exit 0
EOF
  # who holds the lock beside us: own.before before the hold, own.self in it
  cat >"$S/own-jobs.py" <<EOF
import os, sys
f = os.path.join("$S", "own.self" if "--self" in sys.argv else "own.before")
if os.path.exists(f):
    print(open(f).read(), end="")
    sys.exit(1)
EOF
  cat >"$S/stubs/bench-lock" <<EOF
#!/bin/bash
mode=\$1
shift
opts=""
while [[ \$1 == --* ]]; do opts+=" \$1 \$2"; shift 2; done
echo "bench-lock \$mode\$opts" >>"$S/events"
echo "command \$*" >>"$S/events"
[[ -e "$S/rc75" ]] && exit 75
if [[ -e "$S/hang" ]]; then
  trap 'echo "bench-lock stopped" >>"$S/events"; exit 143' TERM
  sleep 60 &
  echo \$! >"$S/hang.pid"
  wait
fi
[[ -e "$S/run-cmd" ]] && exec "\$@"
exit 0
EOF
  printf '#!/bin/bash\necho "hdiutil $*" >>"%s/events"\n' "$S" >"$S/stubs/hdiutil"
  chmod +x "$S/stubs/"*
}

# drive SCENARIO SCRIPT ARGS...: rc set; the output in $S/driver.log
drive() {
  local S="$T/$1" script=$2
  shift 2
  rc=0
  PATH="$S/stubs:$PATH" HOST=stub.invalid E2E_MAX_WAIT=2 timeout 90 "$ROOT/bin/$script" "$@" >"$S/driver.log" 2>&1 || rc=$?
}
dump() { echo "--- $1"; cat "$T/$1/driver.log"; cat "$T/$1/events" 2>/dev/null || true; }
nojob() { ! ls -d "$T/$1"/tmp/marspot-*-job >/dev/null 2>&1; }

echo "fresh-lock: the fresh install holds gui"
before_case=$failed
setup fresh-lock
S="$T/fresh-lock"
drive fresh-lock test-fresh-install.sh "$S/Marspot.dmg"
check "exit 0 (got $rc)" test "$rc" -eq 0
check "gui, its note says how long and whose" grep -qE '^bench-lock gui --max-wait 2 --until \+2m marspot-job fresh-install fresh-[0-9]+-[0-9]+ --key marspot:release:fresh-install$' "$S/events"
check "no heavy hold" not grep -q 'bench-lock heavy' "$S/events"
check "the runner's side runs in the hold" grep -q '^command /bin/bash .*-job/_fresh-install-runner.sh ' "$S/events"
check "the job's directory went" nojob fresh-lock
((failed > before_case)) && dump fresh-lock

echo "relupd-lock: the release update holds gui"
before_case=$failed
setup relupd-lock
S="$T/relupd-lock"
WINDOWS=3 drive relupd-lock test-release-update.sh "$S/Marspot.dmg" "$S/rel"
check "exit 0 (got $rc)" test "$rc" -eq 0
check "gui, its note says how long and whose" grep -qE '^bench-lock gui --max-wait 2 --until \+2m marspot-job release-update relupd-[0-9]+-[0-9]+ --key marspot:release:update-test$' "$S/events"
check "no heavy hold" not grep -q 'bench-lock heavy' "$S/events"
check "the windows are passed on" grep -qE '^command /bin/bash .*_release-update-runner.sh .* v9.9.9 marspot-aarch64-apple-darwin.tar.gz 3 1x1$' "$S/events"
check "the job's directory went" nojob relupd-lock
((failed > before_case)) && dump relupd-lock

echo "own-before: a job of ours holds the lock all along"
before_case=$failed
setup own-before
S="$T/own-before"
echo "ours: pid=9999 heavy marspot-job test test-marspot-x" >"$S/own.before"
drive own-before test-fresh-install.sh "$S/Marspot.dmg"
check "exit 76 (got $rc)" test "$rc" -eq 76
check "it names our job" grep -q 'ours: pid=9999 heavy' "$S/driver.log"
check "NOT STARTED, and why" grep -q "NOT STARTED: a job of ours held stub.invalid's lock for 2s" "$S/driver.log"
check "the lock was never asked for" not grep -qs bench-lock "$S/events"
check "no directory of the run is left" bash -c "! ls -d '$S'/tmp/marspot-* 2>/dev/null"
((failed > before_case)) && dump own-before

echo "own-inlock: a job of ours took the lock beside the hold"
before_case=$failed
setup own-inlock
S="$T/own-inlock"
echo "ours: pid=9998 heavy marspot-job test test-marspot-y" >"$S/own.self"
: >"$S/run-cmd"
drive own-inlock test-release-update.sh "$S/Marspot.dmg" "$S/rel"
check "exit 76 (got $rc)" test "$rc" -eq 76
check "the hold was taken" grep -q '^bench-lock gui' "$S/events"
check "the runner's side said who" grep -q 'ours: pid=9998 heavy' "$S/driver.log"
check "NOT STARTED, and why" grep -q "NOT STARTED: a job of ours took stub.invalid's lock beside this one" "$S/driver.log"
check "nothing was mounted" not grep -q hdiutil "$S/events"
check "no directory of the run is left" bash -c "! ls -d '$S'/tmp/marspot-* 2>/dev/null"
((failed > before_case)) && dump own-inlock

echo "stop: TERM while the job holds the lock"
before_case=$failed
setup stop
S="$T/stop"
: >"$S/hang"
PATH="$S/stubs:$PATH" HOST=stub.invalid timeout 90 "$ROOT/bin/test-release-update.sh" "$S/Marspot.dmg" "$S/rel" \
  >"$S/driver.log" 2>&1 &
drv=$!
for ((i = 0; i < 100; i++)); do [[ -f $S/hang.pid ]] && break; sleep 0.2; done
pg="$(cat "$S"/tmp/marspot-*-job/job.pgid 2>/dev/null || true)"
check "the job runs in a process group of its own" test -n "$pg"
kill -TERM "$drv"
rc=0
wait "$drv" || rc=$?
drv=""
check "exit 130 (got $rc)" test "$rc" -eq 130
check "the hold's command was stopped" grep -q 'bench-lock stopped' "$S/events"
check "it says so" grep -q "ending the job's process group on stub.invalid" "$S/driver.log"
check "nothing of the job's group still runs" not pgrep -g "${pg:-0}"
check "what the lock's command started is gone" not kill -0 "$(cat "$S/hang.pid")" 2>/dev/null
check "the job's directory went" nojob stop
((failed > before_case)) && dump stop

echo "nolock: the lock not had in time"
before_case=$failed
setup nolock
S="$T/nolock"
: >"$S/rc75"
drive nolock test-release-update.sh "$S/Marspot.dmg" "$S/rel"
check "exit 75 (got $rc)" test "$rc" -eq 75
check "no directory of the run is left, the older image's neither" bash -c "! ls -d '$S'/tmp/marspot-* 2>/dev/null"
((failed > before_case)) && dump nolock

echo "prep: a copy to the runner fails"
before_case=$failed
setup prep
S="$T/prep"
: >"$S/scp-fail"
drive prep test-release-update.sh "$S/Marspot.dmg" "$S/rel"
check "exit 1 (got $rc)" test "$rc" -eq 1
check "no directory of the run is left" bash -c "! ls -d '$S'/tmp/marspot-* 2>/dev/null"
check "the lock was never asked for" not grep -qs bench-lock "$S/events"
((failed > before_case)) && dump prep

echo "overtime: the job outlives its follow"
before_case=$failed
setup overtime
S="$T/overtime"
J="$S/tmp/marspot-overtime-job"
mkdir -p "$J"
cp "$ROOT/bin/_runner-job-run.sh" "$J/"
rc=0
PATH="$S/stubs:$PATH" HOST=stub.invalid timeout 90 bash -c '
  source "$1/bin/_runner-job.sh"
  rj_begin /tmp/marspot-overtime-job
  runner_job 3 /bin/sleep 60' _ "$ROOT" >"$S/driver.log" 2>&1 || rc=$?
check "124 (got $rc)" test "$rc" -eq 124
check "it says it ends the job" grep -q "ending the job's process group on stub.invalid" "$S/driver.log"
check "the job's directory went once it ended" test ! -e "$J"
check "no sleep of the job is left" not pgrep -f "^/bin/sleep 60$"
((failed > before_case)) && dump overtime

echo "abandoned: the job does not end when told to either"
before_case=$failed
setup abandoned
S="$T/abandoned"
J="$S/tmp/marspot-abandoned-job"
A="$S/tmp/marspot-abandoned"
mkdir -p "$J" "$A"
cp "$ROOT/bin/_runner-job-run.sh" "$J/"
rc=0
PATH="$S/stubs:$PATH" HOST=stub.invalid RJ_END_SECS=2 timeout 90 bash -c '
  source "$1/bin/_runner-job.sh"
  rj_begin /tmp/marspot-abandoned-job /tmp/marspot-abandoned
  runner_job 2 /bin/bash -c "\"trap \\\"\\\" TERM; sleep 12\""' _ "$ROOT" >"$S/driver.log" 2>&1 || rc=$?
check "125, not 124 (got $rc)" test "$rc" -eq 125
check "it says the job's directory is left" grep -qx "left: runner job dir stub.invalid:/tmp/marspot-abandoned-job" "$S/driver.log"
check "and the other one" grep -qx "left: runner job dir stub.invalid:/tmp/marspot-abandoned" "$S/driver.log"
check "the marker is there" test -f "$J/abandoned"
for ((i = 0; i < 60; i++)); do [[ -e $J || -e $A ]] || break; sleep 0.5; done
check "the job removed both once it ended" test ! -e "$J" -a ! -e "$A"
((failed > before_case)) && dump abandoned

((failed)) && exit 1
echo "PASS: test-solo-runs"
