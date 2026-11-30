#!/usr/bin/env bash
# bin/bench-remote.sh — run bench.sh on a clean remote Apple Silicon host.
#
# Why: the dev box has jitter (foreground apps, dev sessions, browsers);
# a dedicated idle box gives stable numbers. Same arch + macOS keeps
# the baseline directly comparable.
#
# Usage:
#   bin/bench-remote.sh                # fast tier, on marspot_host bench
#   bin/bench-remote.sh --full         # full tier
#   bin/bench-remote.sh --lanes=startup,bps   # only those --full lanes
#   bin/bench-remote.sh --size-tables  # module tables for a size budget
#   HOST=<host> bin/bench-remote.sh --full
#
# Contract:
#   - exclusive : a local mkdir lock against another bench-remote from
#                 this machine, and the host's bench lock, taken as
#                 `bench`, against everything else using the machine
#                 (--size-tables too: the bench host runs nothing
#                 outside that lock)
#   - clean     : dedicated CARGO_TARGET_DIR, caffeinate -dims
#   - bounded   : the build + measurement is stopped after
#                 MARSPOT_BENCH_TIMEOUT seconds (default 5400); cargo
#                 sweep --time 30 prunes stale target/ artefacts, inside
#                 the same lock hold (the bench host runs nothing else)
#   - one host  : the floors' machine only; bin/bench.sh exits 4 before
#                 building when the baseline was locked elsewhere
#   - terminating: trap on EXIT/INT/TERM kills the remote process group,
#                  and with it the bench's own marspot children
#   - retrievable: bench/results/ rsync'd back to bench/remote-runs/<ts>/;
#                  with --update-baseline the host's bench/baseline.json
#                  replaces the local one (the diff is printed), since
#                  the next sync would otherwise overwrite it
#
# The remote shell pid is captured into $REMOTE_PIDF; SSH-spawned shells
# are session/PG leaders so $$ == PGID, which lets `kill -- -PGID` collect
# every descendant including the bench.sh subshells and marspot children.
# Nothing is killed by name: other sessions run their own marspot on the
# same host.

set -euo pipefail

# One tool does the copying, for every session and every repo: it takes
# the exclude list from git itself, so a path this repo ignores is never
# sent and never deleted on the far side -- which is how the remote
# target/ survives a sync from a tree that has none.
remote_sync() {
  local tool
  tool="$(command -v remote-sync || true)"
  [[ -n $tool ]] || tool="$HOME/workspace/goliajp/golia-claude-configs/bin/remote-sync"
  [[ -x $tool ]] || {
    echo "remote-sync not found (looked on PATH and in $tool)" >&2
    exit 1
  }
  "$tool" "$@"
}

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
# shellcheck source=/dev/null
source "$ROOT/bin/_lib.sh"
# shellcheck source=bin/_lock-mark.sh
source "$ROOT/bin/_lock-mark.sh"
REMOTE_NAME="${REMOTE_NAME:-bench-marspot}"
# picked before TIMEOUT starts, which counts only the run on the runner
# (bin/_host.sh)
HOST="${HOST:-$(marspot_host bench "$REMOTE_NAME")}"
# remote-sync always lands in ~/work/<name>, so that is where the
# run has to look.
REMOTE_DIR="work/$REMOTE_NAME"
# one run per remote copy: two copies do not share a build tree
LOCK_LOCAL="/tmp/marspot-bench-remote.$REMOTE_NAME.lock.d"
TS="$(date -u +%Y%m%dT%H%M%SZ)"
REMOTE_PIDF="/tmp/marspot-bench-remote-$TS-$$.pgid"
TIMEOUT="${MARSPOT_BENCH_TIMEOUT:-5400}"
OUT_DIR="$ROOT/bench/remote-runs/$TS"

# ---- local lock ------------------------------------------------------
if ! mkdir "$LOCK_LOCAL" 2>/dev/null; then
  if [[ -f "$LOCK_LOCAL/pid" ]] && kill -0 "$(cat "$LOCK_LOCAL/pid")" 2>/dev/null; then
    echo "bench-remote already running locally (pid $(cat "$LOCK_LOCAL/pid"))" >&2
    exit 1
  fi
  echo "==> breaking stale local lock"
  rm -rf "$LOCK_LOCAL" && mkdir "$LOCK_LOCAL"
fi
echo "$$" > "$LOCK_LOCAL/pid"
printf '%s\t%s\n' "$TS" "$HOST" > "$LOCK_LOCAL/info"

# ---- cleanup ---------------------------------------------------------
cleanup() {
  local rc=$?
  echo "==> cleanup"
  ssh -o ConnectTimeout=5 "$HOST" "
    if [ -f $REMOTE_PIDF ]; then
      kill -TERM -- -\$(cat $REMOTE_PIDF) 2>/dev/null
      rm -f $REMOTE_PIDF
    fi
  " </dev/null >/dev/null 2>&1 || true
  rm -rf "$LOCK_LOCAL"
  exit $rc
}
trap cleanup EXIT INT TERM

# ---- pre-flight ------------------------------------------------------
echo "==> pre-flight on $HOST"
ssh -o ConnectTimeout=5 "$HOST" "
  set -e
  mkdir -p ~/$REMOTE_DIR
  command -v cargo >/dev/null || { echo 'cargo missing on remote' >&2; exit 2; }
" </dev/null

# Load: reported, never a refusal.
#
# This used to refuse past load 20 and skip individual checks past 5,
# and between the two a busy fleet meant no perf measurement at all --
# ten checks went unmeasured for as long as the machines had company,
# which is most of the time. What that costs compounds: a regression
# nobody measures is a regression nobody finds, and the next one lands
# on top of it.
#
# The asymmetry is what makes measuring anyway safe, and it runs one
# way only: company can make a number worse, never better. So a PASS
# carrying that handicap is a real pass and worth having, and a FAIL
# is the one verdict that cannot be read -- the gate marks those
# UNSURE by itself (`check` in bin/bench.sh), so no busy run can
# produce a false regression.
#
# What is left here is telling the reader the conditions, and who the
# company was.
if [[ "${MARSPOT_BENCH_IGNORE_LOAD:-}" != "1" ]]; then
  LOAD1="$(ssh "$HOST" "sysctl -n vm.loadavg | awk '{print \$2}'" </dev/null)"
  if python3 -c "import sys; sys.exit(0 if float('$LOAD1') > 5.0 else 1)"; then
    echo "==> $HOST has company (load1=$LOAD1).  Measuring anyway: a PASS is" >&2
    echo "    valid under load, and a FAIL comes back UNSURE rather than as a" >&2
    echo "    regression.  Re-run on a quiet machine to settle those." >&2
    ssh "$HOST" "ps aux | sort -k3 -rn | head -3 | awk '{printf \"    %s%% %s\n\", \$3, \$11}'" </dev/null >&2 || true
  elif python3 -c "import sys; sys.exit(0 if float('$LOAD1') > 1.5 else 1)"; then
    echo "==> note: $HOST under light load (load1=$LOAD1); numbers read low." >&2
  fi
fi

# ---- sync ------------------------------------------------------------
# `--delete` to keep the remote a faithful mirror of the dev tree, but
# excluded paths (target/, results/, generated scenarios) are *not*
# deleted on the remote even though they are absent locally — rsync's
# default behaviour without --delete-excluded.
GIT_SHA="$("$ROOT/bin/_git-sha.sh")"
remote_sync "$HOST" --name "$REMOTE_NAME"

# The copy on the host is not a repository, so the tree it was made from
# is named here and travels with the run into every record it writes;
# the binaries it builds name it in their fingerprint.  Read before and
# after the sync: a checkout that moved in between is a dirty run.
GIT_SHA="$("$ROOT/bin/_git-sha.sh" "$GIT_SHA")"
BENCH_COMMIT="$(git -C "$ROOT" rev-parse HEAD)"
BENCH_DIRTY=0
[[ "$GIT_SHA" != *-dirty ]] || BENCH_DIRTY=1

# ---- run -------------------------------------------------------------
# Quote args once locally so the remote shell can re-tokenise them
# without word-splitting surprises. Empty $@ must produce empty
# string, not `''` (which bench.sh would reject as "unknown arg").
ARGS_Q=""
if (( $# > 0 )); then
  ARGS_Q="$(printf '%q ' "$@")"
fi
echo "==> running bench on $HOST: bin/bench.sh $ARGS_Q"
# The measurement holds the machine's bench lock, exclusively, for as
# long as it runs.
#
# That lock is how everything on this host says "I am using the CPU":
# builds, test runs and batch jobs take it shared and run alongside each
# other, a measurement takes it exclusively and therefore waits for all
# of them.  We were not taking it at all -- the header used to say macOS
# has no flock(1), which stopped being true when Homebrew's went on the
# runner -- so the gate measured straight through whatever else was
# running.  On 2026-10-01 that was a research job holding three cores
# for three hours, and the same scenario read 218 MB/s and 142 MB/s
# forty minutes apart, one side of the gate's floor and then the other.
# A number taken while someone else has the CPU is not a slower number,
# it is not a number.
#
# `/usr/local/bin/bench-lock bench` rather than a bare exclusive flock: a batch job
# holding the shared lock for hours made an exclusive one unobtainable
# -- not slow, unobtainable -- and both this and another repo's bench
# ended up going around the lock, which is how one of them got
# mistaken for a stray process and killed. It blocks new heavy work and
# waits only for what is already running.
# The absolute path on purpose: a non-login ssh does not have
# /usr/local/bin on its PATH, and the failure looks like "bench-lock:
# not found" from a tool that is installed.
# How long this is willing to wait for the machine.
#
# A waiting benchmark holds every new heavy job back, so one that
# waits and then gives up has blocked them for nothing: on 2026-10-01
# this one waited 91 minutes behind a long batch, timed out, and the
# six jobs queued behind it all took the lock the second it vanished.
# Saying the number out loud is the fix -- how long we can wait is
# something only this side knows.
MAX_WAIT="${MARSPOT_BENCH_MAX_WAIT:-1200}"
# A round says when it expects to be done, for whoever queues behind
# it.  The full tier has held the lock 8 to 15 minutes once it has it,
# the fast one a few; MARSPOT_BENCH_UNTIL="+90m what" overrides.
# Size tables time nothing, but the bench host runs nothing outside its
# bench lock: a fat-LTO build next to another session's measurement would
# spoil it, and that host has no other work to share a heavy hold with.
case " $* " in
  *" --size-tables "*) BENCH_UNTIL_DEFAULT="+40m"; BENCH_KIND=size-tables; KEY=size-tables ;;
  *" --full "*) BENCH_UNTIL_DEFAULT="+20m"; BENCH_KIND=full-bench; KEY=full ;;
  *" --lanes="*) BENCH_UNTIL_DEFAULT="+15m"; BENCH_KIND=bench-lanes; KEY=lanes ;;
  *) BENCH_UNTIL_DEFAULT="+10m"; BENCH_KIND=bench; KEY=fast ;;
esac
UNTIL=" $(lock_until "${MARSPOT_BENCH_UNTIL:-$BENCH_UNTIL_DEFAULT}" "$BENCH_KIND" "$REMOTE_NAME") $(lock_key bench "$KEY")"
# MARSPOT_BENCH_LOCKED tells the run it holds the lock, which is what
# lets it remove run dirs an earlier killed run left (bin/_lib.sh)
LOCK_CMD="/usr/local/bin/bench-lock bench --max-wait $MAX_WAIT$UNTIL env MARSPOT_BENCH_LOCKED=1"
if [[ "${MARSPOT_BENCH_NO_LOCK:-}" == "1" ]]; then
  echo "==> MARSPOT_BENCH_NO_LOCK=1 — measuring without the host lock" >&2
  LOCK_CMD=""
fi
set +e
ssh "$HOST" "
  set -e
  cd ~/$REMOTE_DIR
  export CARGO_TARGET_DIR=\$HOME/$REMOTE_DIR/target
  export MARSPOT_BENCH_COMMIT=$BENCH_COMMIT MARSPOT_BENCH_DIRTY=$BENCH_DIRTY MARSPOT_GIT_SHA=$GIT_SHA
  echo \$\$ > $REMOTE_PIDF
  if [ -n '${LOCK_CMD:+1}' ] && [ ! -x /usr/local/bin/bench-lock ]; then
    echo 'bench-remote: /usr/local/bin/bench-lock is not on the runner' >&2
    exit 1
  fi
  # One hold, covering the compile and the measurement together.
  #
  # The compile was split out under the shared 'heavy' mode first,
  # on the reasoning
  # that a build is not a measurement and should not make everyone
  # wait -- true of one bench on a quiet machine, wrong
  # with two. A waiting bench holds new heavy work back, so the other
  # session's queued bench stood in front of this one's compile and
  # the build timed out without ever producing a binary to measure.
  # Queueing the whole thing as one bench puts it in the bench queue
  # instead, where it waits behind benches rather than behind the
  # consequences of them. The cost is holding the exclusive lock
  # across a compile, which is the trade the global rule takes.
  # The pid file lives exactly as long as the run, so the cleanup never
  # signals a process group that has since been reused.
  # The build half gets the same arguments: --full builds more.
  rc=0
  $LOCK_CMD caffeinate -dims bin/_bounded.sh $TIMEOUT sh -c \
    './bin/bench.sh --build-only $ARGS_Q && ./bin/bench.sh --no-build $ARGS_Q; rc=\$?; \
      cargo sweep --time 30 2>&1 | tail -2; exit \$rc' || rc=\$?
  rm -f $REMOTE_PIDF
  exit \$rc
" </dev/null
REMOTE_RC=$?
(( REMOTE_RC != 124 )) || echo "==> the bench on $HOST did not finish within ${TIMEOUT}s; stopped it" >&2
# 75 is bench-lock giving up: the machine was busy, not the code.  A
# different thing to report and a different thing to do about it.
if (( REMOTE_RC == 75 )); then
  echo "==> could not get $HOST to itself within ${MAX_WAIT}s — nothing was measured." >&2
  echo "    Who was in the way is above.  Raise MARSPOT_BENCH_MAX_WAIT, or wait" >&2
  echo "    for them and try again; this is not a gate failure." >&2
fi
if (( REMOTE_RC == 4 )); then
  echo "==> $HOST is not the machine bench/baseline.json was locked on — nothing was" >&2
  echo "    built or measured.  Its reason is above." >&2
fi
set -e

# ---- retrieve --------------------------------------------------------
mkdir -p "$OUT_DIR"
echo "==> retrieving → $OUT_DIR"
rsync -a --quiet --exclude history/ "$HOST:$REMOTE_DIR/bench/results/" "$OUT_DIR/" 2>/dev/null || true
# The run's rows go into this machine's history, next to every earlier
# run's: `bin/_bench_record.py show <metric>` answers what a commit read.
# A record older than this run was left by an earlier one and is not
# appended twice.
if [[ -f "$OUT_DIR/gate-record.json" ]] \
   && [[ "$(python3 -c "import json,sys; print(json.load(open(sys.argv[1]))['commit'])" "$OUT_DIR/gate-record.json")" == "$BENCH_COMMIT" ]] \
   && [[ "$OUT_DIR/gate-record.json" -nt "$LOCK_LOCAL/pid" ]]; then
  python3 "$ROOT/bin/_bench_record.py" append "$OUT_DIR/gate-record.json"
fi

# A re-locked baseline exists only on the host until it is fetched: the
# next sync sends the local file over it.
case " $* " in
  *" --update-baseline "*)
    if scp -q "$HOST:$REMOTE_DIR/bench/baseline.json" "$OUT_DIR/baseline.json"; then
      if diff -u "$ROOT/bench/baseline.json" "$OUT_DIR/baseline.json"; then
        echo "==> bench/baseline.json unchanged on $HOST"
      elif ! git -C "$ROOT" diff --quiet HEAD -- bench/baseline.json; then
        echo "==> bench/baseline.json has local changes; the re-locked one is left at $OUT_DIR/baseline.json" >&2
      else
        cp "$OUT_DIR/baseline.json" "$ROOT/bench/baseline.json"
        echo "==> bench/baseline.json updated from $HOST (diff above); commit it"
      fi
    else
      echo "==> could not fetch bench/baseline.json from $HOST; the local one is unchanged" >&2
    fi
    ;;
esac

echo "==> done (bench exit $REMOTE_RC), results in $OUT_DIR"
exit $REMOTE_RC
