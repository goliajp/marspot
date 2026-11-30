#!/usr/bin/env bash
# bin/test-lsregister.sh — what our runs do about LaunchServices
# registrations and processes still running at their end, over saved
# inputs and stand-in processes:
#
#   lsreg    : bin/_lsregister.sh lists the bundles registered under a
#              prefix (/tmp and /private/tmp as one), says an unread
#              database, and drop unregisters what is on disk under the
#              prefix and what the database lists there though deleted
#   suite    : the in-lock check of a window suite (bin/_e2e-suite-clean.sh)
#              reports a registration under our /tmp prefixes as left,
#              whoever's run made it, another project's /tmp not; an unread
#              database is unread; a pid the stop named that still runs is
#              left
#   run      : the end check of a fresh install or release update
#              (bin/_run-leftovers.sh): a registration, an app record, a kept
#              or a recent Dock tile of ours, a process still running are
#              left; an unread tile list is unread
#   stop     : bin/_stop-pids.sh stops what it was given, a process that
#              ignores TERM too, and says nothing is left
#
# Local, a few seconds; reads no live database and launches no app.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
T="$(mktemp -d /tmp/marspot-lsreg-test.XXXXXX)"
STOP_PIDS=()
cleanup() {
  local p
  for p in ${STOP_PIDS[@]+"${STOP_PIDS[@]}"}; do kill -KILL "$p" 2>/dev/null || true; done
  rm -rf "${T:?}"
}
trap cleanup EXIT
failed=0
check() { # description, then a command that holds
  local what=$1
  shift
  if "$@"; then echo "  ok    $what"; else echo "  FAIL  $what"; failed=1; fi
}
not() { ! "$@"; }
entry() { printf 'path:                       %s (0x%x)\n' "$1" "$((RANDOM + 4096))"; }

echo "lsreg: list and drop"
D="$T/dump"
{ entry /Applications/Safari.app; entry /private/tmp/msp-e2e-7-3/Fake.app
  entry /private/tmp/msp-e2e-7-3-lander/Marspot.app; entry /private/tmp/msp-e2e-7-30/Other.app
  entry /private/tmp/mailrs-mac/X.app; } >"$D"
rc=0
out="$(E2E_LSREG_DUMP="$D" "$ROOT/bin/_lsregister.sh" list /tmp/msp-e2e-7-3)" || rc=$?
check "list: exit 1 with what is under the prefix (got $rc)" test "$rc" -eq 1
check "list: both of the suite's, and the prefix's sibling run 7-30 too" test "$(grep -c . <<<"$out")" -eq 3
check "list: another project's /tmp is not under it" not grep -q mailrs <<<"$out"
: >"$T/empty"
rc=0
E2E_LSREG_DUMP="$T/empty" "$ROOT/bin/_lsregister.sh" list /tmp/msp-e2e-7- 2>/dev/null || rc=$?
check "list: an empty database is unread, exit 2 (got $rc)" test "$rc" -eq 2
# on disk: a bundle copied there; in the database only: one already deleted
mkdir -p "$T/disk/run-1/Applications/Copied.app/Contents" "$T/disk/run-1-x/Deleted.app.not"
{ entry /Applications/Safari.app; entry "$T/disk/run-1/Applications/Copied.app"; entry "$T/disk/run-1-gone/Gone.app"; } >"$D"
rc=0
E2E_LSREG_DUMP="$D" "$ROOT/bin/_lsregister.sh" drop "$T/disk/run-1" >/dev/null || rc=$?
check "drop: exit 0, nothing left under the prefix (got $rc)" test "$rc" -eq 0
check "drop: the bundle on disk was unregistered" grep -qx "$T/disk/run-1/Applications/Copied.app" "$D.u"
check "drop: the one only in the database too" grep -qx "$T/disk/run-1-gone/Gone.app" "$D.u"
check "drop: nothing else" test "$(grep -c . "$D.u")" -eq 2
check "drop: the rest of the database is as it was" grep -q /Applications/Safari.app "$D"

# shellcheck source=bin/_e2e-suite-clean-fixtures.sh
source "$ROOT/bin/_e2e-suite-clean-fixtures.sh"
echo "suite: the in-lock check of a window suite"
base clean
expect clean 0 "window: alone"
base lsreg-ours
printf '%s\n' /System/Library/CoreServices/Finder.app /private/tmp/msp-e2e-9-19/Fake.app >"$T/lsreg-ours/in/lsreg.txt"
expect lsreg-ours 1 "left: registration: /private/tmp/msp-e2e-9-19/Fake.app"
base lsreg-fresh
echo /private/tmp/marspot-fresh-1-2.AbC/Applications/Marspot.app >>"$T/lsreg-fresh/in/lsreg.txt"
expect lsreg-fresh 1 "left: registration: /private/tmp/marspot-fresh-1-2.AbC/Applications/Marspot.app"
base lsreg-remote
echo /Users/u/work/e2e-marspot/target/X.app >>"$T/lsreg-remote/in/lsreg.txt"
expect lsreg-remote 1 "left: registration: /Users/u/work/e2e-marspot/target/X.app" -- /Users/u/work/e2e-marspot/
base lsreg-unread
rm "$T/lsreg-unread/in/lsreg.txt"
expect lsreg-unread 2 "unread: lsregister: the database could not be read"
base lsreg-empty
: >"$T/lsreg-empty/in/lsreg.txt"
expect lsreg-empty 2 "unread: lsregister: no bundle in the database (not read)"
base alive
echo "4242 /tmp/msp-e2e-1-1/marspot-core" >"$T/alive/in/alive.txt"
expect alive 1 "left: still running: 4242 /tmp/msp-e2e-1-1/marspot-core" -- --alive /nonexistent
base alive-unread
echo "unread: the stop of the sandbox exited 124" >"$T/alive-unread/in/alive.txt"
expect alive-unread 2 "unread: stop: the stop of the sandbox exited 124" -- --alive /nonexistent

echo "run: the end check of a fresh install or a release update"
# run NAME WANT LINE...: bin/_run-leftovers.sh over $T/run-NAME/in
run() {
  local name=$1 want=$2 d="$T/run-$1" got=0 ok=1 l
  shift 2
  E2E_CLEAN_INPUTS="$d/in" "$ROOT/bin/_run-leftovers.sh" --alive /nonexistent "/tmp/marspot-relupd-5-6/" >"$d/out" 2>&1 || got=$?
  [[ $got == "$want" && $(tail -1 "$d/out") == "clean=$want" ]] || ok=0
  for l; do grep -qF -- "$l" "$d/out" || ok=0; done
  if ((ok)); then echo "  ok    $name (clean=$got)"; else
    echo "  FAIL  $name: exit $got, wanted $want with: $*"; sed 's/^/        /' "$d/out"; failed=1; fi
}
runbase() {
  local d="$T/run-$1"
  mkdir -p "$d/in"
  printf '%s\n' "$DOCK" >"$d/in/lsappinfo.txt"
  printf '%s\n' /System/Library/CoreServices/Finder.app /private/tmp/other-project-1/X.app >"$d/in/lsreg.txt"
  tiles A B >"$d/in/persistent.txt"
  tiles C >"$d/in/recent.txt"
}
OURS_APP=/private/tmp/marspot-relupd-5-6/home/Applications/Marspot.app
runbase clean
run clean 0
runbase reg
echo "$OURS_APP" >>"$T/run-reg/in/lsreg.txt"
run reg 1 "left: registration: $OURS_APP"
runbase record
{ printf '%s\n' "$DOCK"; app Marspot jp.golia.marspot 777 "$OURS_APP"; } >"$T/run-record/in/lsappinfo.txt"
run record 1 "left: record: Foreground pid=777 /tmp/marspot-relupd-5-6/home/Applications/Marspot.app"
runbase recent
tiles C "Marspot $OURS_APP jp.golia.marspot" >"$T/run-recent/in/recent.txt"
run recent 1 "left: recent tile: /tmp/marspot-relupd-5-6/home/Applications/Marspot.app/ jp.golia.marspot Marspot"
runbase kept
tiles A B "Marspot /private/tmp/msp-e2e-3-1-x/Marspot.app jp.golia.marspot" >"$T/run-kept/in/persistent.txt"
run kept 1 "left: persistent tile: /tmp/msp-e2e-3-1-x/Marspot.app/"
runbase recent-unread
rm "$T/run-recent-unread/in/recent.txt"
run recent-unread 2 "unread: defaults: com.apple.dock recent-apps could not be read"
runbase alive
echo "777 /tmp/marspot-relupd-5-6/home/Applications/Marspot.app/Contents/MacOS/marspot-shell" >"$T/run-alive/in/alive.txt"
run alive 1 "left: still running: 777 "

echo "stop: the recorded pids are gone when it returns"
sleep 60 &
STOP_PIDS+=($!)
bash -c 'trap "" TERM; while :; do sleep 1; done' &
STOP_PIDS+=($!)
# no notice when they are stopped
disown -a
rc=0
out="$("$ROOT/bin/_stop-pids.sh" 5 "${STOP_PIDS[@]}" 99999999 x)" || rc=$?
check "exit 0, nothing printed (got $rc: $out)" test "$rc" -eq 0 -a -z "$out"
check "both are gone, the one that ignores TERM too" not kill -0 "${STOP_PIDS[@]}" 2>/dev/null

((failed)) && exit 1
echo "PASS: test-lsregister"
