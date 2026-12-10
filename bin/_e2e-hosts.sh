# shellcheck shell=bash
# bin/_e2e-hosts.sh — the only runners a job of ours may open a window or
# a Dock tile on.  Sourced by bin/_host.sh and by every script that starts
# window or Dock suites; do not execute.
#
# A window suite starts the sandbox app and its probes from fixed paths
# in the runner's copy.  devops grants those paths' file access (TCC) on a
# runner ahead of time, so a run there asks for nothing.  A runner without
# that grant gets a TCC request from each of them that outlives the run
# (on mini: three kTCCServiceSystemPolicyAllFiles requests from one Dock
# suite).  So these jobs run only on the runners named here, the
# measuring window runs only on the bench runner granted for its bench
# copy, and a host joins a list only once devops has granted it.  The
# pick never offers another host for them (bin/_host.sh), and a HOST
# naming one is refused before anything is synced or started.
E2E_WINDOW_HOSTS="mini2"
E2E_MEASURE_WINDOW_HOSTS="mini3"

# The runners that grant `bench-lock bench` (each runner's
# /usr/local/etc/bench-lock.roles); the others refuse it with exit 2
BENCH_LOCK_HOSTS="mini3 firefly"

# bench_host_check <host> <what>: exits 2 naming the host when it grants
# no bench hold, before anything is synced or started
bench_host_check() {
  [[ " $BENCH_LOCK_HOSTS " == *" $1 "* ]] && return 0
  echo "refusing to run $2 on '$1': only $BENCH_LOCK_HOSTS grant bench-lock bench" >&2
  exit 2
}

# e2e_hosts <gui|bench>: the allowed hosts for that kind of window job
e2e_hosts() {
  case "${1:-}" in
    gui) echo "$E2E_WINDOW_HOSTS" ;;
    bench) echo "$E2E_MEASURE_WINDOW_HOSTS" ;;
    *) echo "e2e_hosts: gui|bench, not '${1:-}'" >&2; return 2 ;;
  esac
}

# e2e_host_allowed <gui|bench> <host>: status 0 when <host> is on the list
e2e_host_allowed() {
  local allowed
  allowed="$(e2e_hosts "$1")" || return 2
  [[ -n ${2:-} && " $allowed " == *" $2 "* ]]
}

# e2e_host_check <gui|bench> <host> <what>: exits 2 naming the host and
# the reason when <host> is not on the list.  With MARSPOT_HOST_CHECK_ONLY=1
# an allowed host ends the script there, status 0, so the check can be
# exercised without reaching any runner
e2e_host_check() {
  local kind=$1 host=$2 what=$3 allowed
  allowed="$(e2e_hosts "$kind")" || exit 2
  if ! e2e_host_allowed "$kind" "$host"; then
    echo "refusing to run $what on '$host': devops has not granted marspot's fixed paths file access (TCC) there, so the run would leave permission requests behind on the runner; allowed: $allowed" >&2
    exit 2
  fi
  if [[ ${MARSPOT_HOST_CHECK_ONLY:-} == 1 ]]; then
    echo "host check passed: $what may run on $host"
    exit 0
  fi
}
