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
#
# A lock is a directory holding `pid` (the holding shell) and `who`.  Only
# its holder removes it (copy_lock_drop); anyone else may only take over a
# lock whose holder is gone, and does so by renaming it aside first and
# removing it only if it is still the directory it judged (same inode),
# so two takers never remove each other's fresh lock.  bin/test-e2e-remote.sh
# checks with copy_lock_held that the lock is still its own before its
# run and before every suite, and stops when it is not.  macOS only
# (stat -f).

# bench_copy_lock NAME: the lock directory of the bench host's copy NAME
bench_copy_lock() { printf '/tmp/marspot-bench-remote.%s.lock.d' "$1"; }

# a lock whose pid file is still empty after this many seconds was left
# half made by a holder that died between mkdir and writing it
COPY_LOCK_MAKING_SECS=60

# copy_lock_take DIR WHAT [WAIT_SECS]: takes DIR for this shell, waiting
# up to WAIT_SECS (default 0) while a live process holds it; a lock whose
# holder is gone is taken over.  Returns 1, saying who holds it, when it
# is still held after the wait
copy_lock_take() {
  local dir=$1 what=$2 wait=${3:-0} waited=0 pid ino
  until mkdir "$dir" 2>/dev/null; do
    ino="$(stat -f %i "$dir" 2>/dev/null || true)"
    pid="$(cat "$dir/pid" 2>/dev/null || true)"
    if [[ -n $ino ]] && copy_lock_gone "$dir" "$pid"; then
      echo "==> $what: taking over $dir, its holder${pid:+ (pid $pid)} is gone" >&2
      copy_lock_clear "$dir" "$ino"
      continue
    fi
    if ((waited >= wait)); then
      echo "$what: $dir is held here by ${pid:+pid $pid}${pid:-a holder still writing it}: $(cat "$dir/who" 2>/dev/null)" >&2
      return 1
    fi
    ((waited % 300)) || echo "==> $what: $dir is held here by pid $pid; waiting" >&2
    sleep 30
    waited=$((waited + 30))
  done
  # written whole under another name, then renamed: a reader sees no pid
  # or this one, never a part of it
  if ! { printf '%s %s since %s\n' "$what" "$$" "$(date +%FT%T)" >"$dir/who" &&
    echo "$$" >"$dir/pid.$$" && mv "$dir/pid.$$" "$dir/pid"; } 2>/dev/null; then
    echo "$what: $dir was taken from under this run while it was being made" >&2
    return 1
  fi
}

# copy_lock_gone DIR PID: true when DIR's holder no longer runs
copy_lock_gone() {
  local dir=$1 pid=$2 age
  if [[ -n $pid ]]; then
    ! kill -0 "$pid" 2>/dev/null
    return
  fi
  # no pid yet: being made now, unless it has been for too long
  age=$(($(date +%s) - $(stat -f %m "$dir" 2>/dev/null || date +%s)))
  ((age >= COPY_LOCK_MAKING_SECS))
}

# copy_lock_clear DIR INODE: removes DIR, judged left by a gone holder
# when it was the directory INODE.  It is renamed aside first; one that is
# another directory by then (someone took over and made it anew in
# between) is put back when its place is still free, else left aside for
# its holder to find gone
copy_lock_clear() {
  local dir=$1 ino=$2 aside="$1.gone.$$"
  mv "$dir" "$aside" 2>/dev/null || return 0
  if [[ "$(stat -f %i "$aside" 2>/dev/null || true)" == "$ino" ]]; then
    rm -rf "${aside:?}"
    return 0
  fi
  [[ -e $dir ]] || mv "$aside" "$dir"
  # made anew in between the look and the move: mv put it inside
  [[ ! -d $dir/${aside##*/} ]] || mv "$dir/${aside##*/}" "$aside"
  return 0
}

# copy_lock_held DIR: true while DIR is this shell's lock.  Read with no
# command substitution: bash 3.2 keeps the text of a write that failed
# buffered, and the next command substitution returns it with its own
# output
copy_lock_held() {
  local pid=""
  read -r pid 2>/dev/null <"$1/pid" || true
  [[ $pid == "$$" ]]
}

# copy_lock_drop DIR: removes DIR when it is this shell's lock; a lock
# that is someone else's by now is left to them
copy_lock_drop() {
  local dir=$1
  if copy_lock_held "$dir"; then
    rm -rf "${dir:?}"
  elif [[ -e $dir ]]; then
    echo "==> $dir is not this run's lock any more ($(cat "$dir/who" 2>/dev/null)); left in place" >&2
  fi
}
