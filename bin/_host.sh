# shellcheck shell=bash
# Which runner a job goes to.  Sourced by bin/_lib.sh; do not execute.
#
# marspot_host <kind> [copy-name] prints one host.  Kinds: test (the test
# suite, the CI mac job), gui (anything that opens a window or launches
# the app) and bench (every measurement).  MARSPOT_TEST_HOST,
# MARSPOT_GUI_HOST and MARSPOT_BENCH_HOST, when set, win outright.
# Otherwise `devops runner pick` decides, told the remote copy's name so a
# runner already holding a warm copy is preferred.  When devops is
# missing, fails, or answers with a machine this project does not use,
# the named fallback is used and one line on stderr says why.
#
# Call it once per run and keep the answer: the sync, the run and the
# fetch-back have to reach the same machine, and a second pick may not.
#
# marspot_host <kind> <copy-name> <max-wait> first waits in the control
# plane's line (`devops runner pick --wait`, as `remote-sync auto --pick`
# does) until a runner can start the job at once, asking again while
# none can, for up to <max-wait> seconds in all.  It never takes a busy
# runner instead: when the wait runs out or devops fails it gives no host
# and exits 1.  The bench lock only queues a job behind other jobs: a
# runner loaded to twice its cores holds no lock, takes the job at once,
# and its timed tests fail there.  bin/ci-remote.sh waits so.
#
# Without <max-wait> the pick never waits and is cut at 10 s.  Either way
# it runs before the sync, outside every job's own limit: a job's limit
# (bin/_bounded.sh on the runner) and its --max-wait for the lock start
# only once the job is on the runner, so no time spent choosing the
# runner is taken from them.
_MARSPOT_HOST_FALLBACK_test=mini2
_MARSPOT_HOST_FALLBACK_gui=mini2
_MARSPOT_HOST_FALLBACK_bench=mini3
# runners devops may still offer that this project no longer sends work to
MARSPOT_RUNNER_SKIP="${MARSPOT_RUNNER_SKIP:-}"
# the runners a window job or a measurement may use (gui and bench picks
# are kept to them)
# shellcheck source=bin/_e2e-hosts.sh
source "$(dirname "${BASH_SOURCE[0]}")/_e2e-hosts.sh"

# marspot_host_named <kind>: the override or the fallback, without asking
# devops
marspot_host_named() {
  local fb var
  case "${1:-}" in
    test|gui|bench) ;;
    *) echo "marspot_host: test|gui|bench, not '${1:-}'" >&2; return 2 ;;
  esac
  fb="_MARSPOT_HOST_FALLBACK_$1"
  var="MARSPOT_$(tr '[:lower:]' '[:upper:]' <<<"$1")_HOST"
  echo "${!var:-${!fb}}"
}

# _marspot_pick_parse <json on stdin>: `<device> <verdict>`, the verdict
# being `ok` when devops scores the device as eligible for the kind, else
# its reason for excluding it.  The answer comes from another process, so
# a malformed one is an error, not a host.
_marspot_pick_parse() {
  python3 -c '
import json, re, sys
d = json.load(sys.stdin)
dev = d.get("device")
if not isinstance(dev, str) or not re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9._-]*", dev):
    sys.exit("no usable device in the answer")
row = next((r for r in d.get("scored") or [] if r.get("device") == dev), None)
why = "not scored" if row is None else row.get("excluded")
print(dev, "ok" if why is None else str(why).replace(" ", "_"))
'
}

# _marspot_pick <kind> <repo> [max-wait]: devops's answer as JSON; exit 75
# when it waited <max-wait> seconds and no runner had room
_marspot_pick() {
  local wait=() bound=10
  if [[ -n ${3:-} ]]; then
    wait=(--wait --max-wait "$3")
    bound=$(($3 + 30))
  fi
  "$ROOT/bin/_bounded.sh" "$bound" devops runner pick --kind "$1" \
    --platform macos-arm64 ${2:+--repo "$2"} ${wait[@]+"${wait[@]}"} --json </dev/null
}

# _marspot_host_waiting <kind> <repo> <max-wait> <fallback>: the runner
# devops says can start the job at once, asked again while it says none
# can (exit 75) until <max-wait> seconds are used.  A busy runner is
# never taken instead: when the wait runs out, devops fails or names a
# runner this project does not use, no host is given and the exit is 1.
_marspot_host_waiting() {
  local kind=$1 repo=$2 max_wait=$3 fb=$4 out dev rc left
  local until=$((SECONDS + max_wait)) pause=${MARSPOT_PICK_RETRY_PAUSE:-10}
  command -v devops >/dev/null 2>&1 || {
    echo "marspot_host: devops is not on PATH, so no $kind runner with room can be found; set MARSPOT_$(tr '[:lower:]' '[:upper:]' <<<"$kind")_HOST to choose one" >&2
    return 1
  }
  echo "==> waiting up to ${max_wait}s for a $kind runner with room (devops runner pick --wait)" >&2
  while :; do
    left=$((until - SECONDS))
    out=$(_marspot_pick "$kind" "$repo" "$((left > 0 ? left : 0))") && rc=0 || rc=$?
    ((rc == 0)) && break
    if ((rc != 75)); then
      echo "marspot_host: the waiting pick failed (exit $rc); no $kind runner was chosen" >&2
      return 1
    fi
    left=$((until - SECONDS))
    if ((left <= 0)); then
      echo "marspot_host: no $kind runner had room within ${max_wait}s; no runner was chosen" >&2
      return 1
    fi
    echo "==> no $kind runner had room yet; asking again (${left}s of the wait left)" >&2
    sleep "$((pause < left ? pause : left))"
  done
  dev=$(_marspot_pick_take "$kind" "$fb" <<<"$out") || {
    echo "marspot_host: $dev; no runner was chosen" >&2
    return 1
  }
  echo "==> runner for $kind: $dev (devops runner pick --wait)" >&2
  echo "$dev"
}

# _marspot_pick_take <kind> <fallback> <json on stdin>: the host devops
# picked, or, with exit 1, why this project does not take it
_marspot_pick_take() {
  local kind=$1 fb=$2 dev verdict
  if ! read -r dev verdict < <(_marspot_pick_parse 2>/dev/null) || [[ -z $dev ]]; then
    echo "devops runner pick gave an answer that is not a host"
  elif [[ " $MARSPOT_RUNNER_SKIP " == *" $dev "* ]]; then
    echo "devops picked $dev, which this project no longer uses"
  elif [[ $kind == gui || $kind == bench ]] && ! e2e_host_allowed "$kind" "$dev"; then
    echo "devops picked $dev, where $kind jobs are not granted file access (bin/_e2e-hosts.sh)"
  elif [[ $dev != "$fb" && $verdict != ok ]]; then
    echo "devops picked $dev but does not score it as a $kind runner ($verdict)"
  else
    echo "$dev"
    return 0
  fi
  return 1
}

marspot_host() {
  local kind=${1:-} repo=${2:-} max_wait=${3:-} var fb out dev why=""
  marspot_host_named "$kind" >/dev/null || return 2
  if [[ -n $max_wait && ! $max_wait =~ ^[0-9]+$ ]]; then
    echo "marspot_host: max-wait is a number of seconds, not '$max_wait'" >&2
    return 2
  fi
  var="MARSPOT_$(tr '[:lower:]' '[:upper:]' <<<"$kind")_HOST"
  if [[ -n ${!var:-} ]]; then
    echo "${!var}"
    return 0
  fi
  fb="_MARSPOT_HOST_FALLBACK_$kind"
  fb=${!fb}
  if [[ -n $max_wait ]]; then
    _marspot_host_waiting "$kind" "$repo" "$max_wait" "$fb"
    return
  fi
  if ! command -v devops >/dev/null 2>&1; then
    why="devops is not on PATH"
  elif ! out=$(_marspot_pick "$kind" "$repo" 2>/dev/null); then
    why="devops runner pick failed or did not answer within 10 s"
  elif ! dev=$(_marspot_pick_take "$kind" "$fb" <<<"$out"); then
    why=$dev
  fi
  if [[ -n $why ]]; then
    echo "==> runner for $kind: $fb, the fallback: $why" >&2
    echo "$fb"
    return 0
  fi
  echo "==> runner for $kind: $dev (devops runner pick)" >&2
  echo "$dev"
}
