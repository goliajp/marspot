# shellcheck shell=bash
# bin/_copy-lock.sh — the local lock of a remote copy (~/work/<name> on a
# runner): two jobs of this checkout that sync into one copy, or run in it
# while the other syncs, would write over each other's tree.  Sourced.
#
# The bench host's copy (bench-marspot) is synced or run in by
# bin/bench-remote.sh, bin/remote-measure-others.sh,
# bin/remote-measure-multi.sh, bin/refresh-bench-terminals.sh (the
# receiver runs in it) and the measuring run of bin/test-e2e-remote.sh;
# all of them take bench_copy_lock of the copy's name, so whichever comes
# second waits or stops.

# bench_copy_lock NAME: the lock directory of the bench host's copy NAME
bench_copy_lock() { printf '/tmp/marspot-bench-remote.%s.lock.d' "$1"; }

# copy_lock_take DIR WHAT [WAIT_SECS]: takes DIR for this shell, waiting
# up to WAIT_SECS (default 0) while a live process holds it; a lock whose
# holder is gone is taken over.  Returns 1, saying who holds it, when it
# is still held after the wait
copy_lock_take() {
  local dir=$1 what=$2 wait=${3:-0} waited=0 pid
  until mkdir "$dir" 2>/dev/null; do
    pid="$(cat "$dir/pid" 2>/dev/null || true)"
    if [[ -z $pid ]] || ! kill -0 "$pid" 2>/dev/null; then
      echo "==> $what: taking over $dir, its holder is gone" >&2
      rm -rf "${dir:?}"
      continue
    fi
    if ((waited >= wait)); then
      echo "$what: $dir is held here by pid $pid" >&2
      return 1
    fi
    ((waited % 300)) || echo "==> $what: $dir is held here by pid $pid; waiting" >&2
    sleep 30
    waited=$((waited + 30))
  done
  echo "$$" >"$dir/pid"
}
