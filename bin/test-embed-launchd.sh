#!/usr/bin/env bash
# bin/test-embed-launchd.sh — the embedding library's launchd test
# (crates/marspot-embed/tests/embed_launchd.rs, ignored in the suite) on
# a runner: a host runs as a launchd job, `launchctl kickstart -k`
# restarts it, and the session it started must still run.
#
#   bin/test-embed-launchd.sh            # sync, then run it on the runner
#   bin/test-embed-launchd.sh --here     # the runner's side
#
# It opens no window.  On the runner, inside the bench lock (heavy, key
# marspot:e2e:embed-launchd), it builds what the test drives and runs
# the test alone.  The job's plist stays in the test's own directory
# under /tmp and is loaded with `launchctl bootstrap gui/<uid> <plist>`,
# never written to ~/Library/LaunchAgents; its label starts with
# jp.golia.marspot.test.  Whatever happens (a failure, a stop, the time
# limit), the trap boots out every label the test wrote down, ends only
# the processes it wrote down that are still ours (the job's
# AbandonProcessGroup leaves its sessions and agents running), and then
# checks: no job of that prefix in the domain, none of those processes
# alive, and no background-item notice naming the label in the system
# log.  Exit 0 only when the test passed and every check did.
set -uo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
TEST=embed_a_launchd_host_restarted_by_kickstart_finds_its_session_running
PREFIX=jp.golia.marspot.test.

# global, not local: the EXIT trap runs after here() returned
uid="" rec="" started=""
here() {
  cd "$ROOT" || exit 1
  uid="$(id -u)"
  rec="$(mktemp -d /tmp/marspot-embed-launchd.XXXXXX)" || exit 1
  started="$(date '+%Y-%m-%d %H:%M:%S')"
  : >"$rec/record"
  # shellcheck disable=SC2329 # run by the trap
  teardown() {
    local rc=$? k v cmd left_jobs left_pids="" notices
    trap - EXIT INT TERM HUP
    while read -r k v; do
      [[ $k == label && $v == "$PREFIX"* ]] && launchctl bootout "gui/$uid/$v" 2>/dev/null
    done <"$rec/record"
    while read -r k v; do
      [[ $k == pid && $v =~ ^[0-9]+$ ]] || continue
      cmd="$(ps -o command= -p "$v" 2>/dev/null)" || continue
      case $cmd in *marspot-session* | *embed_host* | *_fake-embed-claude*) kill -KILL "$v" 2>/dev/null ;; esac
    done <"$rec/record"
    sleep 1
    while read -r k v; do
      [[ $k == pid && $v =~ ^[0-9]+$ ]] || continue
      ps -o command= -p "$v" 2>/dev/null | grep -qE 'marspot-session|embed_host|_fake-embed-claude' && left_pids+=" $v"
    done <"$rec/record"
    while read -r k v; do
      case $k:$v in dir:/tmp/embed-it-?* | dir:/private/tmp/embed-it-?*) rm -rf "${v:?}" ;; esac
    done <"$rec/record"
    # a reading that failed is no reading: its empty output must not
    # pass for "none"
    local domain logs read_ok=1
    if ! domain="$(launchctl print "gui/$uid" 2>&1)"; then
      echo "verify: launchctl print gui/$uid failed: $domain"
      read_ok=0
    fi
    if ! logs="$(/usr/bin/log show --style compact --start "$started" \
      --predicate 'subsystem == "com.apple.backgroundtaskmanagement"' 2>&1)"; then
      echo "verify: log show failed: $logs"
      read_ok=0
    fi
    left_jobs="$(grep -F "$PREFIX" <<<"$domain")"
    notices="$(grep -F "$PREFIX" <<<"$logs")"
    echo "verify: recorded: $(grep -c . "$rec/record") lines ($(grep -c '^pid ' "$rec/record") pids, $(grep -c '^label ' "$rec/record") labels)"
    echo "verify: launchd jobs named $PREFIX* in gui/$uid: ${left_jobs:-none}"
    echo "verify: recorded processes still alive:${left_pids:- none}"
    echo "verify: background-item notices naming $PREFIX*: ${notices:-none}"
    rm -rf "${rec:?}"
    [[ $read_ok == 1 && -z $left_jobs && -z $left_pids && -z $notices ]] || rc=1
    (( rc == 0 )) && echo "PASS" || echo "FAIL (exit $rc)"
    exit "$rc"
  }
  trap teardown EXIT
  trap 'exit 130' INT TERM HUP
  cargo build --bin marspot-session || exit 1
  cargo build -p marspot-peer --bin marspot-peer || exit 1
  cargo build -p marspot-embed --example embed_host || exit 1
  EMBED_LAUNCHD_RECORD="$rec/record" MARSPOT_STATE_DIR="$rec/state" \
    cargo test -p marspot-embed --test embed_launchd -- --ignored --exact "$TEST" --nocapture
}

if [[ ${1:-} == --here ]]; then
  here
  exit $?
fi

# shellcheck source=/dev/null
source "$ROOT/bin/_lib.sh"
# shellcheck source=bin/_lock-mark.sh
source "$ROOT/bin/_lock-mark.sh"
REMOTE_NAME="${REMOTE_NAME:-test-marspot-embed-launchd}"
HOST="${HOST:-$(marspot_host test "$REMOTE_NAME")}"
TIMEOUT="${TEST_REMOTE_TIMEOUT:-1800}"
REMOTE_PIDF="/tmp/marspot-embed-launchd-$(date +%H%M%S)$$.pgid"
tool="$(command -v remote-sync || echo "$HOME/workspace/goliajp/golia-claude-configs/bin/remote-sync")"
[[ -x $tool ]] || { echo "remote-sync not found" >&2; exit 1; }

# a stop here ends the run's whole group there, whose own trap cleans up
cleanup() {
  ssh -o ConnectTimeout=5 "$HOST" "
    if [ -f $REMOTE_PIDF ]; then
      kill -TERM -- -\$(cat $REMOTE_PIDF) 2>/dev/null
      rm -f $REMOTE_PIDF
    fi" </dev/null >/dev/null 2>&1 || true
}
trap cleanup EXIT INT TERM

"$tool" "$HOST" --name "$REMOTE_NAME" || exit 1
echo "==> $TEST on $HOST"
ssh "$HOST" "echo \$\$ > $REMOTE_PIDF; cd ~/work/$REMOTE_NAME && \
  /usr/local/bin/bench-lock heavy --max-wait 3600 $(lock_until "$TIMEOUT" e2e embed-launchd) $(lock_key e2e embed-launchd) \
  bin/_bounded.sh $TIMEOUT bin/test-embed-launchd.sh --here; rc=\$?; rm -f $REMOTE_PIDF; exit \$rc" </dev/null
