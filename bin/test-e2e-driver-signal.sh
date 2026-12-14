#!/usr/bin/env bash
# bin/test-e2e-driver-signal.sh — bin/test-e2e-remote.sh told to stop
# exits 130 within seconds, starts no other suite and removes its local
# lock, in the two places it waits longest:
#
#   suite : during the first suite.  The remote process group is stopped,
#           the suite's sandbox reaped, and on the far side the cleanup
#           inside the host's lock runs before bench-lock lets go.
#   sync  : during the copy to the host.  The copy's whole process group
#           (the sync tool and what it started) is stopped.
#   lockwait: while the suite waits for the host's lock.  No state dir is
#           left on the far side.
#   filtergone, outgone: the same wait, the TERM arriving once the filter
#           of the hold's output (filtergone) or the reader of the run's
#           own output (outgone) has ended.  The stop's writes find no
#           reader; it still stops the far side and removes the lock.
#   orphan: the script that started the run is killed alone, by its pid.
#           The run, a group of its own (its id in the local lock), stops
#           as if told to, and no process of that group is left.
#
# A passing suite leaves none of its paths, and what earlier runs of ours
# left in the far side's /tmp is said as left: lines, other names not,
# nor a run still going or a path changed within the cutoff, taken on the
# far side's clock (old); a path removed while it looks is passed over
# (vanished).  When the removal of a passing suite's sandbox does not
# happen, the run says so, names each path it left as a left: line and
# fails (norm); that listing passes over only the state dirs a run kept,
# with their scratch and files (ownleft).
#
# and, not told to stop, that a suite whose check inside the lock finds
# something left fails, prints what was found and starts no other suite
# (left).  A stopped run skips that check but not the cleanup.  A host
# whose ssh login cannot see the console session stops the run before
# the copy, with what lsappinfo printed (noconsole).
#
# Runs on this machine in a few seconds and reaches no runner: ssh, scp,
# remote-sync and bench-lock are stand-ins.  The ssh stand-in runs
# the suite's command and the stop command locally, each in a process
# group of its own as sshd would, with the "remote" tree under a scratch
# HOME and /tmp/ moved into the scratch directory; every other remote
# call is only written down.  Nothing is built and no app is launched.
# e2e-no-window: drives bin/test-e2e-remote.sh against local stand-ins of ssh and bench-lock; builds and launches nothing
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
T="$(mktemp -d /tmp/marspot-e2e-signal.XXXXXX)"
NAME="signal-test-$$"
LOCK="/tmp/marspot-e2e-remote.$NAME.lock.d"
drv=""
failed=0

# shellcheck source=bin/_e2e-driver-stubs.sh
source "$ROOT/bin/_e2e-driver-stubs.sh"
trap cleanup EXIT

# $1 scenario, $2 the file whose appearance says the driver is where it
# should be stopped, $3 (optional) a command run just before the TERM.
# In "outgone" the driver's output goes through a reader that says who it
# is (out.who) on to driver.log.  Sets rc to the driver's exit status.
run_until_term() {
  local S="$T/$1" i
  if [[ $1 == outgone ]]; then
    PATH="$S/stubs:$PATH" HOST=stub.invalid REMOTE_NAME="$NAME" \
      "$S/root/bin/test-e2e-remote.sh" test-first.sh test-second.sh \
      > >(sh -c 'echo $$ >"$1/out.who"; exec cat >"$1/driver.log"' _ "$S") 2>&1 &
  else
    PATH="$S/stubs:$PATH" HOST=stub.invalid REMOTE_NAME="$NAME" \
      "$S/root/bin/test-e2e-remote.sh" test-first.sh test-second.sh >"$S/driver.log" 2>&1 &
  fi
  drv=$!
  for ((i = 0; i < 100; i++)); do
    [[ -f $S/$2 ]] && break
    sleep 0.1
  done
  [[ -f $S/$2 ]] || { echo "FAIL: $1: the driver never got to $2"; cat "$S/driver.log"; exit 1; }
  [[ -z ${3:-} ]] || "$3" "$S" || { echo "FAIL: $1: the step before TERM failed"; cat "$S/driver.log"; exit 1; }
  kill -TERM "$drv"
  for ((i = 0; i < 100; i++)); do
    kill -0 "$drv" 2>/dev/null || break
    sleep 0.1
  done
  if kill -0 "$drv" 2>/dev/null; then
    echo "FAIL: $1: the driver still runs 10s after TERM"
    exit 1
  fi
  rc=0
  wait "$drv" || rc=$?
  drv=""
}

echo "suite: TERM while the first suite runs"
setup suite
run_until_term suite suite.pid
S="$T/suite"
# the far side finishes on its own after the driver is gone
for ((i = 0; i < 150; i++)); do
  grep -q 'bench-lock released' "$S/events" 2>/dev/null && break
  sleep 0.1
done
check "exit 130 (got $rc)" test "$rc" -eq 130
check "the second suite was never started" bash -c "! grep -q 'test-second.sh' '$S/ssh.log'"
check "the remote process group was told to stop" grep -q 'kill -TERM -- -.*marspot-e2e-.*\.pgid' "$S/ssh.log"
check "the suite's sandbox was reaped, and its capture of tccd's log" \
  grep -qE 'kill-sandbox-marspot.sh --state-dir /tmp/msp-e2e-[0-9]+-1; .*_tcc-stream.sh drop /tmp/msp-e2e-[0-9]+-1.before$' "$S/ssh.log"
check "and any capture of the run no hold stopped" grep -qE '_tcc-stream.sh drop /tmp/msp-e2e-[0-9]+-; ' "$S/ssh.log"
check "the suite was stopped" gone "$(cat "$S/suite.pid")"
check "the sandbox was cleaned inside the lock" grep -q 'kill-sandbox held=1' "$S/events"
check "bench-lock let go only after that cleanup" before "$S/events" 'kill-sandbox held=1' 'bench-lock released'
check "a stopped run still unregisters the sandbox's bundles in the lock" before "$S/events" 'lsregister held=1 drop' 'bench-lock released'
check "and stops the capture of tccd's log in the lock" before "$S/events" 'tcc-stream held=1 drop .*/tmp/msp-e2e-[0-9]*-1.before$' 'bench-lock released'
check "the before snapshot was taken inside the lock" grep -q 'suite-clean snap held=1' "$S/events"
check "the stopped run skipped the check" bash -c "! grep -q 'suite-clean check' '$S/events'"
check "the local lock was removed" test ! -e "$LOCK"
((failed)) && dump suite

echo "snap: TERM while the before snapshot is taken"
before_snap=$failed
setup snap
run_until_term snap snap.pid
S="$T/snap"
for ((i = 0; i < 150; i++)); do
  grep -q 'bench-lock released' "$S/events" 2>/dev/null && break
  sleep 0.1
done
check "exit 130 (got $rc)" test "$rc" -eq 130
check "the snapshot was stopped" gone "$(cat "$S/snap.pid")"
check "the suite was never started" test ! -e "$S/suite.pid"
check "the sandbox was cleaned inside the lock" grep -q 'kill-sandbox held=1' "$S/events"
check "bench-lock let go only after that cleanup" before "$S/events" 'kill-sandbox held=1' 'bench-lock released'
check "the stopped run skipped the check" bash -c "! grep -q 'suite-clean check' '$S/events'"
check "the second suite was never started" bash -c "! grep -q 'test-second.sh' '$S/ssh.log'"
check "the local lock was removed" test ! -e "$LOCK"
((failed > before_snap)) && dump snap

echo "left: the first suite passes but leaves a record"
before_left=$failed
setup left
S="$T/left"
rc=0
PATH="$S/stubs:$PATH" HOST=stub.invalid REMOTE_NAME="$NAME" timeout 60 \
  "$S/root/bin/test-e2e-remote.sh" test-first.sh test-second.sh >"$S/driver.log" 2>&1 || rc=$?
check "exit 1 (got $rc)" test "$rc" -eq 1
check "the check ran inside the lock, after the cleanup" before "$S/events" 'kill-sandbox held=1' 'suite-clean check held=1'
check "bench-lock let go only after the check" before "$S/events" 'suite-clean check held=1' 'bench-lock released'
check "and after the capture of tccd's log was stopped" before "$S/events" 'tcc-stream held=1 drop' 'bench-lock released'
check "the sandbox's bundles were unregistered inside the lock, after the stop" \
  before "$S/events" 'kill-sandbox held=1' 'lsregister held=1 drop .*/tmp/msp-e2e-[0-9]*-1$'
check "and before the check" before "$S/events" 'lsregister held=1 drop' 'suite-clean check held=1'
check "the check is told what the stop found still running" grep -qE -- '--alive(\\)? [^ ]*/tmp/msp-e2e-[0-9]+-1\.alive' "$S/ssh.log"
check "what was left is printed" grep -q 'left: record: Foreground pid=1' "$S/driver.log"
check "the suite failed for it" grep -q 'FAIL: test-first.sh: passed, but left something' "$S/driver.log"
check "the second suite was never started" bash -c "! grep -q 'test-second.sh' '$S/ssh.log'"
((failed > before_left)) && dump left

echo "lockwait: TERM while the suite waits for the host's lock"
before_lw=$failed
setup lockwait
run_until_term lockwait lockwait.pid
S="$T/lockwait"
check "exit 130 (got $rc)" test "$rc" -eq 130
check "the suite was never started" test ! -e "$S/suite.pid"
check "no state dir was left" bash -c "! ls -d '$S'/tmp/msp-e2e-* 2>/dev/null"
((failed > before_lw)) && dump lockwait

# The stop that ends the run's group ends the filter of the hold's output
# (remote_held's tee and sed, and the subshell they run in) too; when that
# is over before the driver acts on the TERM, the stop's first line has
# no reader where the waiting command's output went
filter_gone() {
  local i tee parent
  for ((i = 0; i < 100; i++)); do [[ -s $1/tee.who ]] && break; sleep 0.1; done
  tee="$(cat "$1/tee.who")"
  parent="$(ps -o ppid= -p "$tee" | tr -d ' ')"
  kill -TERM "$tee"
  gone "$tee" && gone "$parent"
}

echo "filtergone: TERM after the filter of the hold's output has ended"
before_fg=$failed
setup filtergone
run_until_term filtergone lockwait.pid filter_gone
S="$T/filtergone"
check "exit 130 (got $rc)" test "$rc" -eq 130
check "it said it was stopping" grep -q '==> interrupted; stopping the run' "$S/driver.log"
check "the remote process group was told to stop" grep -q 'kill -TERM -- -.*marspot-e2e-.*\.pgid' "$S/ssh.log"
check "the local lock was removed" test ! -e "$LOCK"
check "and never taken for another's" bash -c "! grep -q \"not this run's lock\" '$S/driver.log'"
check "the suite was never started" test ! -e "$S/suite.pid"
((failed > before_fg)) && dump filtergone

# the reader of the driver's own output ends first, as a `| tee` does on
# Ctrl-C; the run's group is written down before
out_gone() {
  [[ -f $LOCK/pgid ]] || { echo "FAIL: outgone: the run wrote no pgid"; return 1; }
  og_pg="$(cat "$LOCK/pgid")"
  kill -TERM "$(cat "$1/out.who")"
  gone "$(cat "$1/out.who")"
}

echo "outgone: TERM after the reader of the driver's own output has ended"
before_og=$failed
og_pg=""
setup outgone
run_until_term outgone lockwait.pid out_gone
S="$T/outgone"
for ((i = 0; i < 150; i++)); do pgrep -g "${og_pg:-0}" >/dev/null || break; sleep 0.1; done
check "exit 130 (got $rc)" test "$rc" -eq 130
check "the remote process group was told to stop" grep -q 'kill -TERM -- -.*marspot-e2e-.*\.pgid' "$S/ssh.log"
check "the local lock was removed" test ! -e "$LOCK"
check "no process of the run's group is left" bash -c "! pgrep -g '${og_pg:-0}' >/dev/null"
((failed > before_og)) && dump outgone

echo "old: the suite passes; earlier runs of ours left paths behind"
before_old=$failed
setup old
S="$T/old"
# seconds ago, as touch -t takes it
ago() { date -r $(($(date +%s) - $1)) +%Y%m%d%H%M.%S; }
mkdir -p "$S/tmp/msp-e2e-1-1/logs" "$S/tmp/msp-e2e-x" "$S/tmp/other-project-1" \
  "$S/tmp/msp-e2e-3-1" "$S/tmp/msp-e2e-4-1" "$S/tmp/msp-e2e-6-1" "$S/tmp/msp-e2e-7-1"
: >"$S/tmp/msp-e2e-1-1.clean"
: >"$S/tmp/msp-e2e-2-14.before"
: >"$S/tmp/msp-e2e-3-live"
touch -t 202611290100 "$S/tmp/msp-e2e-1-1" "$S/tmp/msp-e2e-1-1.clean" "$S/tmp/msp-e2e-2-14.before" \
  "$S/tmp/msp-e2e-x" "$S/tmp/other-project-1" "$S/tmp/msp-e2e-3-1" "$S/tmp/msp-e2e-3-live" "$S/tmp/msp-e2e-4-1"
# run 3 still has a command on the far side; run 4's group is gone
perl -e 'setpgrp(0, 0); exec "sleep", 60' &
disown
echo $! >"$S/live.pid"
until [[ $(ps -o pgid= -p "$(cat "$S/live.pid")" | tr -d ' ') == "$(cat "$S/live.pid")" ]]; do sleep 0.1; done
cp "$S/live.pid" "$S/tmp/marspot-e2e-3.pgid"
perl -e 'setpgrp(0, 0)' &
echo $! >"$S/tmp/marspot-e2e-4.pgid"
wait $!
# this machine's clock is two hours behind the far side's; with the
# default waits (3600 + 900 s) the cutoff is 4500 s before the run began
mkdir -p "$S/studio"
printf '#!/bin/bash\n[[ $1 == +%%s ]] && { echo $(($(/bin/date +%%s) - 7200)); exit; }\nexec /bin/date "$@"\n' \
  >"$S/studio/date"
chmod +x "$S/studio/date"
touch -t "$(ago 5400)" "$S/tmp/msp-e2e-6-1"
touch -t "$(ago 3000)" "$S/tmp/msp-e2e-7-1"
rc=0
PATH="$S/studio:$S/stubs:$PATH" HOST=stub.invalid REMOTE_NAME="$NAME" timeout 60 \
  "$S/root/bin/test-e2e-remote.sh" test-first.sh >"$S/driver.log" 2>&1 || rc=$?
check "exit 0 (got $rc)" test "$rc" -eq 0
check "the suite passed" grep -q '==> PASS .* test-first.sh' "$S/driver.log"
check "each earlier run's path is said as left:" bash -c \
  "for p in msp-e2e-1-1 msp-e2e-1-1.clean msp-e2e-2-14.before msp-e2e-4-1 msp-e2e-6-1; do grep -q \"left: earlier e2e run's .*$S/tmp/\$p \" '$S/driver.log' || exit 1; done"
check "a live run's paths and one changed within the cutoff are not named" \
  bash -c "! grep -E 'msp-e2e-(3-1|3-live|7-1) ' '$S/driver.log'"
check "nothing else is named" test "$(grep -c "left: earlier" "$S/driver.log")" -eq 5
check "the passed suite left nothing of its own" bash -c \
  "! ls -d '$S'/tmp/msp-e2e-* | grep -vE '/msp-e2e-(1-1|1-1\.clean|2-14\.before|x|3-1|3-live|4-1|6-1|7-1)$'"
((failed > before_old)) && dump old

echo "vanished: a path removed between the listing and its stat is passed over"
before_van=$failed
V="$T/vanished"
mkdir -p "$V/tmp/msp-e2e-8-1" "$V/tmp/msp-e2e-9-1" "$V/bin"
touch -t 202611290100 "$V/tmp/msp-e2e-8-1" "$V/tmp/msp-e2e-9-1"
printf '#!/bin/bash\np=${!#}\n[[ $p == */msp-e2e-8-1 ]] && rm -rf "${p:?}"\nexec /usr/bin/stat "$@"\n' >"$V/bin/stat"
chmod +x "$V/bin/stat"
rc=0
PATH="$V/bin:$PATH" "$ROOT/bin/_e2e-old-runs.sh" "$V/tmp" 5 60 >"$V/out" 2>&1 || rc=$?
check "exit 1, the other path listed (got $rc)" test "$rc" -eq 1
check "only the path still there is named, and no error" \
  bash -c "test \"\$(cat '$V/out')\" = \"\$(grep '^left: .*/msp-e2e-9-1 ' '$V/out')\" && test -n \"\$(cat '$V/out')\""
check "the stand-in removed it" test ! -e "$V/tmp/msp-e2e-8-1"
((failed > before_van)) && cat "$V/out"

echo "norm: the suite passes, but the removal of its sandbox is refused"
before_norm=$failed
setup norm
S="$T/norm"
: >"$S/norm"
rc=0
PATH="$S/stubs:$PATH" HOST=stub.invalid REMOTE_NAME="$NAME" timeout 60 \
  "$S/root/bin/test-e2e-remote.sh" test-first.sh >"$S/driver.log" 2>&1 || rc=$?
check "exit 1 (got $rc)" test "$rc" -eq 1
check "the suite itself passed" grep -q '==> PASS .* test-first.sh' "$S/driver.log"
check "the failed removal is said with its status" grep -qE 'removing stub.invalid:/tmp/msp-e2e-[0-9]+-1 and its files failed \(exit 255\)' "$S/driver.log"
check "each path it left is a left: line" bash -c \
  "for p in '-1' '-1.alive' '-1.clean'; do grep -qE \"left: this run's (dir|file): $S/tmp/msp-e2e-[0-9]+\$p\$\" '$S/driver.log' || exit 1; done"
check "nothing else is named" test "$(grep -c "left: this run's" "$S/driver.log")" -eq 3
check "the summary says it" grep -q "LEFT  this run's own paths on stub.invalid" "$S/driver.log"
((failed > before_norm)) && dump norm

echo "ownleft: a run's own paths beyond the state dirs it kept"
before_own=$failed
O="$T/ownleft"
mkdir -p "$O/tmp/msp-e2e-5-1/logs" "$O/tmp/msp-e2e-5-1-123" "$O/tmp/msp-e2e-5-10" "$O/tmp/msp-e2e-5-2" \
  "$O/tmp/msp-e2e-55-1" "$O/tmp/other-project-5-1"
for f in msp-e2e-5-1.before msp-e2e-5-1.clean msp-e2e-5-1.alive msp-e2e-5-1r.clean msp-e2e-5-live msp-e2e-5-2.before; do
  : >"$O/tmp/$f"
done
rc=0
"$ROOT/bin/_e2e-run-left.sh" "$O/tmp" 5 /tmp/msp-e2e-5-1 >"$O/out" 2>&1 || rc=$?
check "exit 1 (got $rc)" test "$rc" -eq 1
check "the paths not kept are named" bash -c \
  "for p in 'dir: $O/tmp/msp-e2e-5-10' 'dir: $O/tmp/msp-e2e-5-2' 'file: $O/tmp/msp-e2e-5-2.before' 'file: $O/tmp/msp-e2e-5-1r.clean' 'file: $O/tmp/msp-e2e-5-live'; do grep -qxF \"left: this run's \$p\" '$O/out' || exit 1; done"
check "and nothing else: not the kept dir, its scratch and files, nor another run's or project's" \
  test "$(wc -l <"$O/out" | tr -d ' ')" -eq 5
rc=0
"$ROOT/bin/_e2e-run-left.sh" "$O/tmp" 55 >"$O/out55" 2>&1 || rc=$?
check "another run with nothing kept: its dir named (got $rc)" \
  bash -c "test $rc -eq 1 && test \"\$(cat '$O/out55')\" = \"left: this run's dir: $O/tmp/msp-e2e-55-1\""
rc=0
"$ROOT/bin/_e2e-run-left.sh" "$O/tmp" 7 >"$O/out7" 2>&1 || rc=$?
check "a run with nothing left: exit 0, silent (got $rc)" bash -c "test $rc -eq 0 && test ! -s '$O/out7'"
((failed > before_own)) && cat "$O/out" "$O/out55" "$O/out7"

echo "sync: TERM while the tree is copied to the host"
before_sync=$failed
setup sync
run_until_term sync sync.pid
S="$T/sync"
check "exit 130 (got $rc)" test "$rc" -eq 130
check "no suite was started" bash -c "! grep -q 'bench-lock' '$S/ssh.log' 2>/dev/null"
check "the sync tool was stopped" gone "$(cat "$S/sync.pid")"
check "what the sync tool started was stopped" gone "$(cat "$S/sync-child.pid")"
check "the local lock was removed" test ! -e "$LOCK"
((failed > before_sync)) && dump sync

echo "noconsole: the ssh login does not see the console session"
before_nc=$failed
setup noconsole
S="$T/noconsole"
: >"$S/noconsole"
printf "#!/bin/bash\ntouch %s/synced\n" "$S" >"$S/stubs/remote-sync"
rc=0
PATH="$S/stubs:$PATH" HOST=stub.invalid REMOTE_NAME="$NAME" timeout 60 \
  "$S/root/bin/test-e2e-remote.sh" test-first.sh >"$S/driver.log" 2>&1 || rc=$?
check "exit 1 (got $rc)" test "$rc" -eq 1
check "it names the command and what it printed" \
  bash -c "grep -q 'lsappinfo list.*lists no Dock' '$S/driver.log' && grep -q 'no console here' '$S/driver.log'"
check "nothing was copied" test ! -e "$S/synced"
check "no suite was started" bash -c "! grep -q bench-lock '$S/ssh.log'"
check "the local lock was removed" test ! -e "$LOCK"
((failed > before_nc)) && dump noconsole

echo "orphan: the script that started the run is killed by its pid alone"
before_orphan=$failed
setup orphan
S="$T/orphan"
# a script that runs several steps in a row, killed without stopping
# what it started
PATH="$S/stubs:$PATH" HOST=stub.invalid REMOTE_NAME="$NAME" \
  bash -c '"$1" test-first.sh test-second.sh >"$2" 2>&1; echo next-step' _ \
  "$S/root/bin/test-e2e-remote.sh" "$S/driver.log" &
outer=$!
for ((i = 0; i < 100; i++)); do [[ -f $S/suite.pid ]] && break; sleep 0.1; done
pg="$(cat "$LOCK/pgid" 2>/dev/null || true)"
check "the run wrote down its process group" test -n "$pg"
check "a group of its own, not the starting script's" test "$pg" != "$(ps -o pgid= -p "$outer" | tr -d ' ')"
kill -TERM "$outer"
wait "$outer" 2>/dev/null || true
for ((i = 0; i < 150; i++)); do pgrep -g "${pg:-0}" >/dev/null || break; sleep 0.1; done
check "no process of the run's group is left" bash -c "! pgrep -g '${pg:-0}' >/dev/null"
check "it said why it stopped" grep -q 'the script that started this run went away' "$S/driver.log"
check "the remote process group was told to stop" grep -q 'kill -TERM -- -.*marspot-e2e-.*\.pgid' "$S/ssh.log"
check "the suite was stopped" gone "$(cat "$S/suite.pid")"
check "the second suite was never started" bash -c "! grep -q 'test-second.sh' '$S/ssh.log'"
check "the local lock was removed" test ! -e "$LOCK"
((failed > before_orphan)) && dump orphan

if ((failed)); then
  exit 1
fi
echo "PASS: test-e2e-driver-signal"
