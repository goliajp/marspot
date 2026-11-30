#!/bin/bash
# bin/_run-leftovers.sh [--alive FILE] [--before DIR] [--lock-pid N] PREFIX...
# — on the runner, after a
# run that started a Marspot.app of its own outside the window suites
# (bin/test-fresh-install.sh, bin/test-release-update.sh) stopped it,
# unregistered its bundles and deleted its directory: did anything of it
# stay?  Still inside the run's hold of the lock.
#
#   - lsappinfo lists no app under a PREFIX (bin/_ls-leftovers.sh); a record
#     goes a moment after its process, so it is given ten seconds
#   - LaunchServices has no bundle registered under a PREFIX, nor under
#     our other /tmp prefixes while no other job held the lock (N is the
#     run's own hold); one registered when the run began (DIR/lsreg.txt,
#     DIR/status.txt the lock then) is info (bin/_e2e_lsreg.py)
#   - the Dock keeps no tile, in its kept or its recent list, of an app
#     under them
#   - FILE (bin/_stop-pids.sh's output) names nothing still running
#
# Prints the findings as `left:` and `unread:` lines and last clean=0
# (nothing left), 1 (something left) or 2 (could not read); the exit
# status is the same number.  E2E_CLEAN_INPUTS=DIR reads lsappinfo.txt,
# lsreg.txt, persistent.txt, recent.txt, alive.txt, status.txt and
# before/ from DIR instead (a missing file is a source that could not be
# read; alive.txt, one not asked for).
set -uo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
# shellcheck source=bin/_lsregister.sh
source "$here/_lsregister.sh"
alive=""
before=""
lock_pid=""
while [[ $# -ge 2 ]]; do
  case $1 in --alive) alive=$2 ;; --before) before=$2 ;; --lock-pid) lock_pid=$2 ;; *) break ;; esac
  shift 2
done
(($# > 0)) || { echo "usage: $0 [--alive FILE] [--before DIR] [--lock-pid N] PREFIX..." >&2; exit 2; }

w="$(mktemp -d)"
trap 'rm -rf "${w:?}"' EXIT
grab() {
  local n=$1
  shift
  if [[ -n ${E2E_CLEAN_INPUTS:-} ]]; then
    [[ ! -f $E2E_CLEAN_INPUTS/$n ]] || cp "$E2E_CLEAN_INPUTS/$n" "$w/$n"
    return 0
  fi
  "$@" >"$w/$n" 2>/dev/null || rm -f "${w:?}/${n:?}"
}
# an absent key is an empty list; an unreadable domain is not read
dock_key() {
  /usr/bin/defaults read com.apple.dock >/dev/null 2>&1 || return 1
  /usr/bin/defaults read com.apple.dock "$1" 2>/dev/null
  return 0
}

for _ in 1 2 3 4 5 6 7 8 9 10; do
  grab lsappinfo.txt /usr/bin/lsappinfo list
  lrc=0
  lout="$("$here/_ls-leftovers.sh" --from "$w/lsappinfo.txt" "$@" 2>&1)" || lrc=$?
  [[ $lrc == 1 && -z ${E2E_CLEAN_INPUTS:-} ]] || break
  sleep 1
done
grab lsreg.txt ls_dump
grab persistent.txt dock_key persistent-apps
grab recent.txt dock_key recent-apps
[[ -z $alive ]] || grab alive.txt cat "$alive"
grab status.txt /usr/local/bin/bench-lock status
mkdir -p "$w/before"
if [[ -n ${E2E_CLEAN_INPUTS:-} ]]; then
  [[ ! -d $E2E_CLEAN_INPUTS/before ]] || cp "$E2E_CLEAN_INPUTS"/before/* "$w/before/" 2>/dev/null
elif [[ -n $before ]]; then
  cp "$before"/lsreg.txt "$before"/status.txt "$w/before/" 2>/dev/null
fi
/usr/bin/python3 "$here/_run-leftovers.py" "$w" "$lrc" "$lout" "$lock_pid" "$@"
