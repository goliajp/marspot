#!/usr/bin/env bash
# bin/test-own-signal.sh — sig (bin/_own-signal.sh) signals what its run
# started and nothing else:
#
#   ours     : a program of the run's scratch directory, the launcher
#              script and the bystander are ended
#   foreign  : a program of another path, started within the run, and one
#              of ours started before it are left running
#   low      : with a pid of 209, as after the numbers start over, one of
#              ours is signalled and a foreign one is not (ps and kill are
#              stand-ins here: no real process has the number)
#   no pid   : an empty, non-numeric, zero, one or negative pid reaches
#              neither ps nor kill
#
# Runs on this machine in seconds, starts only sleeping programs of its own.
# e2e-no-window: sources the signalling helper and starts sleeps; builds and launches no app
set -uo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
T="$(mktemp -d /tmp/marspot-own-signal.XXXXXX)"
export MARSPOT_STATE_DIR="$T/state"
MADE=()
trap 'for p in ${MADE[@]+"${MADE[@]}"}; do kill -9 "$p" 2>/dev/null; done; rm -rf "${T:?}"' EXIT
fails=0
check() { # what, command...
  local what=$1; shift
  if "$@"; then echo "ok    $what"; else echo "FAIL  $what"; fails=$((fails + 1)); fi
}
not() { ! "$@"; }

_dev_is_ours() { return 1; }
SB="$T/sb" RUN_START="$(date +%s)" BY_SECS=$((100000 + $$))
mkdir -p "$SB"
# shellcheck source=bin/_own-signal.sh
source "$ROOT/bin/_own-signal.sh"

printf 'int sleep(unsigned); int main(void) { sleep(60); return 0; }\n' >"$T/nap.c"
cc -o "$SB/ownprobe" "$T/nap.c" && cp "$SB/ownprobe" "$T/other" || { echo "FAIL: could not build the sleeping program"; exit 1; }
printf 'read -r x < %s\n' "$SB/go" >"$SB/launcher.sh"
mkfifo "$SB/go"

# a program started in the background: its pid in $pid once it runs as itself
start() { # want (in its command line), command...
  local want=$1 i; shift
  "$@" & pid=$!
  MADE+=("$pid")
  for (( i = 0; i < 50; i++ )); do [[ "$(ps -ww -o command= -p "$pid")" == "$want"* ]] && return 0; sleep 0.1; done
  echo "FAIL: $want did not start"; exit 1
}
# a child that ended and was not waited for yet is a zombie, or no longer
# in ps at all once bash reaped it
running() { local s; s="$(ps -o stat= -p "$1")"; [[ -n $s && $s != *Z* ]]; }
# sig ends the last one started: signalled, then gone by that signal.  Its
# number may be another's once it is waited for, so the trap no longer has
# it then; one still running after five seconds is the trap's to end.
ended() { # what
  local st i
  sig -TERM "$pid" || { echo "FAIL  $1: refused"; fails=$((fails + 1)); return; }
  for (( i = 0; i < 50; i++ )); do running "$pid" || break; sleep 0.1; done
  running "$pid" && { echo "FAIL  $1: still running 5 s after TERM"; fails=$((fails + 1)); return; }
  wait "$pid" 2>/dev/null; st=$?
  unset "MADE[${#MADE[@]}-1]"
  check "$1" test "$st" = 143
}
alive() { kill -0 "$1" 2>/dev/null; }

start "$SB/ownprobe" "$SB/ownprobe"; ended "ours: a program of the scratch directory is ended"
start "/bin/sh $SB/launcher.sh" /bin/sh "$SB/launcher.sh"; ended "ours: the launcher is ended"
start "sleep $BY_SECS" sleep "$BY_SECS"; ended "ours: the bystander is ended"

start "sleep 100000" sleep 100000; check "foreign: a sleep of another length is refused" not sig -TERM "$pid"
sleep 0.2; check "foreign: and it runs on" alive "$pid"
start "$T/other" "$T/other"; check "foreign: a program of another path is refused" not sig -TERM "$pid"
sleep 0.2; check "foreign: and it runs on" alive "$pid"
start "$SB/ownprobe" "$SB/ownprobe"; RUN_START=$((RUN_START + 100))
check "foreign: one started before the run is refused" not sig -TERM "$pid"
sleep 0.2; check "foreign: and it runs on" alive "$pid"
RUN_START=$((RUN_START - 100))

( # ps and kill stand in for a host whose pids started over
  SENT="$T/sent"; PROGRAM=""
  ps() {
    echo "ps $*" >>"$T/asked"
    case " $* " in
      *lstart*) LC_ALL=C date '+%a %b %d %T %Y' ;;
      *) echo "$PROGRAM" ;;
    esac
  }
  kill() { echo "$*" >>"$SENT"; }
  : >"$SENT"; : >"$T/asked"
  PROGRAM="$SB/ownprobe"; sig -TERM 209 || exit 1
  [[ "$(cat "$SENT")" == "-TERM 209" ]] || exit 2
  : >"$SENT"; PROGRAM="/private$SB/ownprobe"; sig -TERM 209 || exit 7
  : >"$SENT"; PROGRAM="/usr/libexec/standin"; sig -TERM 209 && exit 3
  [[ -s $SENT ]] && exit 4
  : >"$T/asked"; PROGRAM="$SB/ownprobe"
  for p in "" abc 0 1 -1 -209 01 "209 210" "2x"; do sig -TERM "$p" && exit 5; done
  [[ -s $SENT || -s $T/asked ]] && exit 6
  exit 0
) 2>/dev/null
rc=$?
check "low: 209 is signalled when ours, left alone when not; no pid reaches ps or kill (step $rc)" test "$rc" = 0

((fails == 0)) && echo PASS || { echo "FAIL: $fails"; exit 1; }
