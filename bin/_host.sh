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
# does) until a runner can start the job at once, for up to <max-wait>
# seconds, and then takes the pick made without waiting.  The bench lock
# only queues a job behind other jobs: a runner loaded to twice its cores
# holds no lock, takes the job at once, and its timed tests fail there.
# bin/ci-remote.sh waits so.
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

marspot_host() {
  local kind=${1:-} repo=${2:-} max_wait=${3:-} var fb out="" dev verdict rc why=""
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
  if [[ -n $max_wait ]] && command -v devops >/dev/null 2>&1; then
    echo "==> waiting up to ${max_wait}s for a $kind runner with room (devops runner pick --wait)" >&2
    out=$(_marspot_pick "$kind" "$repo" "$max_wait") && rc=0 || rc=$?
    case $rc in
      0) ;;
      75) echo "==> no $kind runner had room within ${max_wait}s; taking the pick made without waiting" >&2 ;;
      *) echo "==> the waiting pick failed (exit $rc); taking the pick made without waiting" >&2 ;;
    esac
    ((rc == 0)) || out=""
  fi
  if ! command -v devops >/dev/null 2>&1; then
    why="devops is not on PATH"
  elif [[ -z $out ]] && ! out=$(_marspot_pick "$kind" "$repo" 2>/dev/null); then
    why="devops runner pick failed or did not answer within 10 s"
  elif ! read -r dev verdict < <(_marspot_pick_parse <<<"$out" 2>/dev/null) || [[ -z $dev ]]; then
    why="devops runner pick gave an answer that is not a host"
  elif [[ " $MARSPOT_RUNNER_SKIP " == *" $dev "* ]]; then
    why="devops picked $dev, which this project no longer uses"
  elif [[ $kind == gui || $kind == bench ]] && ! e2e_host_allowed "$kind" "$dev"; then
    why="devops picked $dev, where $kind jobs are not granted file access (bin/_e2e-hosts.sh)"
  elif [[ $dev != "$fb" && $verdict != ok ]]; then
    why="devops picked $dev but does not score it as a $kind runner ($verdict)"
  fi
  if [[ -n $why ]]; then
    echo "==> runner for $kind: $fb, the fallback: $why" >&2
    echo "$fb"
    return 0
  fi
  echo "==> runner for $kind: $dev (devops runner pick)" >&2
  echo "$dev"
}
