#!/bin/bash
# bin/_stop-pids.sh SECS PID... — stop the processes a run recorded, and
# only those: TERM, KILL for what is still there five seconds later, then
# up to SECS seconds for every one of them to be gone.  Prints "pid
# command" for each still running after that; exit 0 none, 1 some.
#
# A run lets go of the runner's lock when this returns, so an app it
# started that is still on its way out (a window, a Dock tile) would
# outlive the hold; what is printed goes into the run's check as left.
set -uo pipefail
secs=${1:?usage: $0 SECS PID...}
shift
pids=()
for p; do [[ $p =~ ^[0-9]+$ ]] && ((p > 1)) && pids+=("$p"); done
((${#pids[@]})) || exit 0

# a zombie has exited; its parent has not collected it yet
alive() { kill -0 "$1" 2>/dev/null && [[ $(ps -o stat= -p "$1" 2>/dev/null) != Z* ]]; }
running() {
  local p
  for p in "${pids[@]}"; do alive "$p" && return 0; done
  return 1
}
wait_gone() {
  local end=$((SECONDS + $1))
  while running && ((SECONDS < end)); do sleep 0.2; done
}

kill -TERM "${pids[@]}" 2>/dev/null
wait_gone 5
running && kill -KILL "${pids[@]}" 2>/dev/null
wait_gone "$secs"
left=0
for p in "${pids[@]}"; do
  alive "$p" || continue
  echo "$p $(ps -o comm= -p "$p")"
  left=1
done
exit $left
