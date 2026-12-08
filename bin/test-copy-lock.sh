#!/usr/bin/env bash
# bin/test-copy-lock.sh — the local lock of a remote copy (bin/_copy-lock.sh):
#
#   drop      : the holder's drop removes it; another shell's drop leaves it
#   stale     : a lock whose holder is gone is taken over
#   making    : a lock with no pid yet is someone taking it, not stale,
#               until it has been so for COPY_LOCK_MAKING_SECS
#   clear-race: taking over a gone holder's lock that someone else made
#               anew in between puts theirs back untouched
#   lost      : the window-suite driver whose lock was taken from it
#               during a suite starts no other suite, fails, and leaves
#               the new holder's lock in place
#
# Runs on this machine in seconds; the driver part uses the stand-ins of
# bin/_e2e-driver-stubs.sh and reaches no runner.
# e2e-no-window: drives bin/test-e2e-remote.sh against local stand-ins of ssh and bench-lock; builds and launches nothing
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
T="$(mktemp -d /tmp/marspot-copy-lock.XXXXXX)"
NAME="copylock-test-$$"
LOCK="/tmp/marspot-e2e-remote.$NAME.lock.d"
drv=""
failed=0
# shellcheck source=bin/_e2e-driver-stubs.sh
source "$ROOT/bin/_e2e-driver-stubs.sh"
trap cleanup EXIT
# shellcheck source=bin/_copy-lock.sh
source "$ROOT/bin/_copy-lock.sh"

L="$T/lib.lock.d"
other() { bash -c "source '$ROOT/bin/_copy-lock.sh'; $1"; }

echo "drop"
copy_lock_take "$L" test
check "taken: the pid is this shell's" copy_lock_held "$L"
check "who names the taker" grep -q "^test $$ since " "$L/who"
other "copy_lock_drop '$L'" 2>/dev/null
check "another shell's drop leaves it" test -d "$L"
copy_lock_drop "$L"
check "the holder's drop removes it" test ! -e "$L"

echo "stale"
mkdir "$L"
sleep 0 &
dead=$!
wait "$dead"
echo "$dead" >"$L/pid"
copy_lock_take "$L" test 2>/dev/null
check "a gone holder's lock is taken over" copy_lock_held "$L"
check "nothing is left aside" bash -c "! ls -d '$L'.gone.* 2>/dev/null"
copy_lock_drop "$L"

echo "making"
mkdir "$L"
rc=0
other "copy_lock_take '$L' test" 2>/dev/null || rc=$?
check "a lock with no pid yet is held (exit $rc)" test "$rc" -eq 1
check "and still there" test -d "$L"
touch -t "$(date -v-2M +%Y%m%d%H%M.%S)" "$L"
copy_lock_take "$L" test 2>/dev/null
check "one left without a pid for long is taken over" copy_lock_held "$L"
copy_lock_drop "$L"

echo "clear-race"
# judged gone as one directory, made anew (no pid yet) before the move
mkdir "$L"
judged="$(stat -f %i "$L")"
rmdir "$L"
mkdir "$L.keep" # holds the inode number apart so the new one differs
mkdir "$L"
rmdir "$L.keep"
copy_lock_clear "$L" "$judged"
check "a lock made anew in between is put back" test -d "$L"
check "its inode is the new one" test "$(stat -f %i "$L")" != "$judged"
check "nothing is left aside" bash -c "! ls -d '$L'.gone.* 2>/dev/null"
rm -rf "${L:?}"

echo "lost: the driver's lock is taken during its first suite"
setup lock-lost
S="$T/lock-lost"
R="$S/home/work/$NAME"
printf '#!/bin/bash\necho 1 >"%s/pid"\necho "other 1 since now" >"%s/who"\nexit 0\n' "$LOCK" "$LOCK" >"$R/bin/test-first.sh"
printf 'clean=0\n' >"$S/clean.1"
: >"$S/status"
rc=0
PATH="$S/stubs:$PATH" HOST=stub.invalid REMOTE_NAME="$NAME" E2E_MAX_WAIT=2 timeout 60 \
  "$S/root/bin/test-e2e-remote.sh" test-first.sh test-second.sh >"$S/driver.log" 2>&1 || rc=$?
check "it fails (exit $rc)" test "$rc" -eq 1
check "it says the lock is no longer its" grep -q "is no longer this run's (other 1 since now); starting no other suite" "$S/driver.log"
check "the second suite was never started" bash -c "! grep -q 'test-second.sh' '$S/ssh.log'"
check "the new holder's lock is left in place" test "$(cat "$LOCK/pid" 2>/dev/null)" = 1
((failed)) && dump lock-lost

((failed)) && { echo "FAIL"; exit 1; }
echo "PASS"
