#!/bin/bash
# bin/_stop-pids.sh SECS [--noted FILE] PID... — stop the processes a run
# recorded, and only those: TERM, KILL for what is still there five
# seconds later, then up to SECS seconds for every one of them to be gone.
# Prints "pid command" for each still running after that; exit 0 none, 1
# some.
#
# A pid is a process only while its start time is what it was when it
# was recorded: one reaped since may name another process by now.  The
# start time is fixed at fork and kept across exec; the command is not
# (marspot-shell's self-execv changes it).  FILE holds "pid<TAB>identity"
# lines written when each process was started (identity is
# `ps -o lstart=`); a noted pid whose identity has changed is gone and
# left alone.  A PID given as an argument is
# taken as it is now (the caller has just listed it) and checked against
# that before every signal.
#
# A run lets go of the runner's lock when this returns, so an app it
# started that is still on its way out (a window, a Dock tile) would
# outlive the hold; what is printed goes into the run's check as left.
set -uo pipefail
secs=${1:?usage: $0 SECS [--noted FILE] PID...}
shift
noted=""
if [[ ${1:-} == --noted && $# -ge 2 ]]; then
  noted=$2
  shift 2
fi
pids=()
ids=()

ident() { LC_ALL=C ps -o lstart= -p "$1" 2>/dev/null; }
add() {
  local i
  [[ $1 =~ ^[0-9]+$ ]] && (($1 > 1)) && [[ -n $2 ]] || return 0
  for i in ${pids[@]+"${!pids[@]}"}; do [[ ${pids[i]} == "$1" ]] && return 0; done
  pids+=("$1")
  ids+=("$2")
}
if [[ -n $noted && -f $noted ]]; then
  while IFS=$'\t' read -r p id; do
    [[ $p =~ ^[0-9]+$ ]] && [[ $(ident "$p") == "$id" ]] && add "$p" "$id"
  done <"$noted"
fi
for p; do [[ $p =~ ^[0-9]+$ ]] && add "$p" "$(ident "$p")"; done
((${#pids[@]})) || exit 0

# the recorded process, and not exited (a zombie's parent has not
# collected it yet)
alive() {
  [[ $(ident "${pids[$1]}") == "${ids[$1]}" ]] && [[ $(ps -o stat= -p "${pids[$1]}" 2>/dev/null) != Z* ]]
}
signal() {
  local i
  for i in "${!pids[@]}"; do alive "$i" && kill "-$1" "${pids[i]}" 2>/dev/null; done
  return 0
}
running() {
  local i
  for i in "${!pids[@]}"; do alive "$i" && return 0; done
  return 1
}
wait_gone() {
  local end=$((SECONDS + $1))
  while running && ((SECONDS < end)); do sleep 0.2; done
}

signal TERM
wait_gone 5
running && signal KILL
wait_gone "$secs"
left=0
for i in "${!pids[@]}"; do
  alive "$i" || continue
  echo "${pids[i]} $(ps -o comm= -p "${pids[i]}")"
  left=1
done
exit $left
