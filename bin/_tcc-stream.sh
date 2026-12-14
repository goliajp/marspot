#!/bin/bash
# bin/_tcc-stream.sh — what tccd decides while a run lasts, captured live:
# the log store drops most of tccd's lines (mini2, macOS 27.2.1, 2026-12-14:
# of 17 requests a stream saw, `log show` had 1 seconds later), so a request
# read from the store may miss lines or be missing.
#
#   start FILE SECS   starts `log stream` of the AUTHREQ_ lines into FILE, its
#                     pid and start time in FILE.pid, for at most SECS, waits
#                     until it is attached, then makes a request of its own
#                     and waits until it is in FILE, complete
#   end FILE          makes another such request, waits for it the same way
#                     and stops the stream; FILE is left for the caller
#   drop PREFIX...    stops every stream whose FILE (named *.tcc) starts with
#                     a PREFIX, and deletes its files
#
# start and end print `witness=PID`, the process that made the request
# (bin/_e2e_tcc.py looks for both in FILE), or `unread=why`.
#
# The witness asks whether it may listen to input events: a preflight, which
# never prompts, shows no window and records nothing; tccd logs it whole
# under a msgID that starts with the asking pid.
#
# The stream is stopped by the pid noted for it, while that pid still has
# the start time noted with it (bin/_stop-pids.sh), and ends by itself after
# SECS when nobody stops it.
set -uo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
# the Mac's own tccd, the system's and the login's: a simulator runs a tccd of
# its own, under another path, whose decisions are about its own apps
PRED='processImagePath == "/System/Library/PrivateFrameworks/TCC.framework/Support/tccd" AND eventMessage BEGINSWITH "AUTHREQ_"'

# witness FILE: one request, waited for in FILE
witness() {
  local pid
  pid="$(/usr/bin/python3 -c 'import ctypes, os
ctypes.CDLL("/System/Library/Frameworks/CoreGraphics.framework/CoreGraphics").CGPreflightListenEventAccess()
print(os.getpid())')" || { echo "unread=the witness request could not be made"; return; }
  if /usr/bin/python3 "$here/_e2e_tcc.py" seen "$1" "$pid" 10; then
    echo "witness=$pid"
  else
    echo "unread=the witness request was not captured whole within 10 s"
  fi
}

stop() {
  [[ ! -f $1.pid ]] || "$here/_stop-pids.sh" 5 --noted "$1.pid" >&2
}

drop() {
  local prefix pidf f
  for prefix; do
    for pidf in "$prefix"*.tcc.pid; do
      [[ -f $pidf ]] || continue
      f=${pidf%.pid}
      stop "$f"
      rm -f "${f:?}" "${f:?}.pid"
    done
  done
}

start() {
  local file=$1 secs=$2 pid i
  stop "$file"
  /usr/bin/perl -e 'alarm shift; exec @ARGV' "$secs" /usr/bin/log stream --style ndjson \
    --predicate "$PRED" </dev/null >"$file" 2>&1 &
  pid=$!
  printf '%s\t%s\n' "$pid" "$(LC_ALL=C ps -o lstart= -p "$pid")" >"$file.pid"
  for ((i = 0; i < 50; i++)); do
    grep -q '^Filtering the log data' "$file" && break
    sleep 0.2
  done
  ((i < 50)) || { echo "unread=the log stream did not start within 10 s"; return; }
  # attached a moment after it says so
  sleep 0.5
  witness "$file"
}

end() {
  witness "$1"
  stop "$1"
}

cmd=${1:?usage: $0 start FILE SECS | end FILE | drop PREFIX...}
shift
case $cmd in
  start | end | drop) "$cmd" "$@" ;;
  *) echo "unknown command: $cmd" >&2; exit 2 ;;
esac
