#!/usr/bin/env bash
# bin/test-lsregister.sh — what our runs do about LaunchServices
# registrations and processes still running at their end, over saved
# inputs and stand-in processes:
#
#   lsreg    : bin/_lsregister.sh lists the bundles registered under a
#              prefix (/tmp and /private/tmp as one; -7-3 is not -7-30),
#              says an unread database, and drop unregisters what is on
#              disk under the prefix and what the database lists there
#              though deleted
#   suite    : the in-lock check of a window suite (bin/_e2e-suite-clean.sh)
#              reports a new registration under the run's prefixes as left,
#              under our other /tmp prefixes as left alone and info in a
#              shared window, one listed before the suite as info, another
#              project's /tmp not; an unread database or before list is
#              unread; a pid the stop named that still runs is left
#   run      : the end check of a fresh install or release update
#              (bin/_run-leftovers.sh): a registration, an app record, a kept
#              or a recent Dock tile of ours, a process still running are
#              left; another run's registration is left alone, info beside
#              another holder or when listed at the start, unread with the
#              lock unread; an unread tile list is unread
#   stop     : bin/_stop-pids.sh stops what it was given, a process that
#              ignores TERM too, and says nothing is left; a noted pid whose
#              start time changed is not signalled
#   note, adopt, shells: what a run records for its stop
#              (bin/_test-run-end-cases.sh)
#
# Local, a few seconds; reads no live database and launches no app.
# e2e-no-window: checks registration and leftover logic over saved inputs and stand-in processes; builds and launches no app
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
check "list: both of the suite's" test "$(grep -c . <<<"$out")" -eq 2
check "list: not the sibling run 7-30" not grep -q 7-30 <<<"$out"
check "list: another project's /tmp is not under it" not grep -q mailrs <<<"$out"
: >"$T/empty"
rc=0
E2E_LSREG_DUMP="$T/empty" "$ROOT/bin/_lsregister.sh" list /tmp/msp-e2e-7- 2>/dev/null || rc=$?
check "list: an empty database is unread, exit 2 (got $rc)" test "$rc" -eq 2
# on disk: a bundle copied there; in the database only: one already deleted
mkdir -p "$T/disk/run-1/Applications/Copied.app/Contents" "$T/disk/run-1-x/Deleted.app.not" "$T/disk/run-10/Sibling.app"
{ entry /Applications/Safari.app; entry "$T/disk/run-1/Applications/Copied.app"; entry "$T/disk/run-1-gone/Gone.app"
  entry "$T/disk/run-10/Sibling.app"; } >"$D"
rc=0
E2E_LSREG_DUMP="$D" "$ROOT/bin/_lsregister.sh" drop "$T/disk/run-1" >/dev/null || rc=$?
check "drop: exit 0, nothing left under the prefix (got $rc)" test "$rc" -eq 0
check "drop: the bundle on disk was unregistered" grep -qx "$T/disk/run-1/Applications/Copied.app" "$D.u"
check "drop: the one only in the database too" grep -qx "$T/disk/run-1-gone/Gone.app" "$D.u"
check "drop: nothing else, the sibling run-10 neither on disk nor in the database" test "$(grep -c . "$D.u")" -eq 2
check "drop: the rest of the database is as it was" grep -q /Applications/Safari.app "$D"

# shellcheck source=bin/_e2e-suite-clean-fixtures.sh
source "$ROOT/bin/_e2e-suite-clean-fixtures.sh"
echo "suite: the in-lock check of a window suite"
base clean
expect clean 0 "window: alone"
base lsreg-ours
printf '%s\n' /System/Library/CoreServices/Finder.app /private/tmp/msp-e2e-9-19/Fake.app >"$T/lsreg-ours/in/lsreg.txt"
expect lsreg-ours 1 "left: registration: /private/tmp/msp-e2e-9-19/Fake.app"
fgcase lsreg-shared "${MADPDF[@]}"
cp "$T/lsreg-ours/in/lsreg.txt" "$T/lsreg-shared/in/lsreg.txt"
{ printf '%s\n' "$DOCK"; } >"$T/lsreg-shared/in/lsappinfo.txt"
expect lsreg-shared 0 "info: registration of another run: /private/tmp/msp-e2e-9-19/Fake.app"
base lsreg-was
cp "$T/lsreg-ours/in/lsreg.txt" "$T/lsreg-was/in/lsreg.txt"
sed -i '' 's|^lsreg=.*|lsreg=["/System/Library/CoreServices/Finder.app", "/tmp/msp-e2e-9-19/Fake.app"]|' "$T/lsreg-was/before"
expect lsreg-was 0 "info: registration from before the run: /private/tmp/msp-e2e-9-19/Fake.app"
base lsreg-mine-shared
printf '%s\n' "$ME" "$SOMEONE" >"$T/lsreg-mine-shared/in/status.txt"
echo /private/tmp/msp-e2e-1-1-lander/Marspot.app >>"$T/lsreg-mine-shared/in/lsreg.txt"
expect lsreg-mine-shared 1 "left: registration: /private/tmp/msp-e2e-1-1-lander/Marspot.app"
base lsreg-no-before
sed -i '' '/^lsreg=/d' "$T/lsreg-no-before/before"
expect lsreg-no-before 2 "unread: lsregister: the registrations before the run were not read"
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
  E2E_CLEAN_INPUTS="$d/in" "$ROOT/bin/_run-leftovers.sh" --alive /nonexistent --lock-pid 4000 "/tmp/marspot-relupd-5-6/" \
    >"$d/out" 2>&1 || got=$?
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
  printf '%s\n' "$ME" >"$d/in/status.txt"
  mkdir -p "$d/in/before"
  cp "$d/in/lsreg.txt" "$d/in/status.txt" "$d/in/before/"
}
OURS_APP=/private/tmp/marspot-relupd-5-6/home/Applications/Marspot.app
runbase clean
run clean 0
runbase reg
echo "$OURS_APP" >>"$T/run-reg/in/lsreg.txt"
run reg 1 "left: registration: $OURS_APP"
OTHER_RUN=/private/tmp/marspot-fresh-8-9.XyZ/Applications/Marspot.app
runbase other-alone
echo "$OTHER_RUN" >>"$T/run-other-alone/in/lsreg.txt"
run other-alone 1 "window: alone" "left: registration: $OTHER_RUN"
runbase other-shared
echo "$OTHER_RUN" >>"$T/run-other-shared/in/lsreg.txt"
printf '%s\n' "$ME" "$SOMEONE" >"$T/run-other-shared/in/status.txt"
run other-shared 0 "window: shared" "info: registration of another run: $OTHER_RUN"
runbase other-was
echo "$OTHER_RUN" | tee -a "$T/run-other-was/in/lsreg.txt" >>"$T/run-other-was/in/before/lsreg.txt"
run other-was 0 "info: registration from before the run: $OTHER_RUN"
runbase other-unknown
echo "$OTHER_RUN" >>"$T/run-other-unknown/in/lsreg.txt"
rm "$T/run-other-unknown/in/status.txt"
run other-unknown 2 "unread: registration outside this run's prefixes, the lock window unknown: $OTHER_RUN"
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
echo "stop: a noted pid that names another process by now is left alone"
sleep 60 &
other=$!
STOP_PIDS+=("$other")
disown -a
printf '%s\tMon Jan  1 00:00:00 2001\n' "$other" >"$T/noted"
rc=0
out="$("$ROOT/bin/_stop-pids.sh" 2 --noted "$T/noted")" || rc=$?
check "exit 0 (got $rc: $out)" test "$rc" -eq 0
check "the process now under that pid still runs" kill -0 "$other"
LC_ALL=C ps -o lstart= -p "$other" | sed "s/^/$other\t/" >"$T/noted"
rc=0
out="$("$ROOT/bin/_stop-pids.sh" 2 --noted "$T/noted")" || rc=$?
check "noted as it is, it is stopped (got $rc: $out)" not kill -0 "$other" 2>/dev/null

# shellcheck source=bin/_test-run-end-cases.sh
source "$ROOT/bin/_test-run-end-cases.sh"

((failed)) && exit 1
echo "PASS: test-lsregister"
