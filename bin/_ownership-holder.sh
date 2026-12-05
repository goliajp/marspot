# shellcheck shell=bash
#
# What launchservicesd says about coalitions, for the walks of
# _ownership-lib.sh (sourced by it): the lines dumped after a run that
# failed, and who holds a coalition the shell's record lists nothing of.
#
# A state the walk sets out to make can be one the system will not let
# it make: once another program's record has the sessions' coalition,
# LaunchServices gives that coalition to no other record, so the shell's
# lists none of it.  Only where launchservicesd itself says a record that
# is not ours holds it is the state reported as not made (UNMADE), a
# suite's states named in HOLDER_STATES only; without that it stays a
# failure.

UNMADE=()
HOLDER_STATES=()
# when the state being judged began to be made, as launchservicesd's
# compact log stamps time: only what the system said since counts
STATE_SINCE=""
unmade() { echo "  UNMADE [$STATE] could not be made: $*"; UNMADE+=("[$STATE] could not be made: $*"); }
holder_state() { local s; for s in ${HOLDER_STATES[@]+"${HOLDER_STATES[@]}"}; do [[ $s == "$STATE" ]] && return 0; done; return 1; }
state_begins() { STATE_SINCE="$(python3 -c 'import datetime; print(datetime.datetime.now().strftime("%Y-%m-%d %H:%M:%S.%f")[:-3])')"; }

# lsd_log START STRING...: launchservicesd's lines since START
# ("YYYY-MM-DD HH:MM:SS") whose message contains one of the strings
lsd_log() {
  local start=$1 pred="" s
  shift
  for s in "$@"; do pred+="${pred:+ OR }eventMessage CONTAINS \"$s\""; done
  /usr/bin/log show --start "$start" --info --debug --style compact \
    --predicate "process == \"launchservicesd\" AND ($pred)" 2>/dev/null
}

lsd_coalition_dump() {
  echo "  --- launchservicesd on coalitions since the run began:"
  lsd_log "$(date -r "$RUN_START" '+%Y-%m-%d %H:%M:%S')" coalition "previously exited" | grep -E 'Setting coalitionID|Another running|previously exited|ClearCoalitions' \
    | sed -E 's/launchservicesd\[[^]]*\] \[com.apple.launchservices:cas\] //' | cut -c1-260 | tail -80 | sed 's/^/    ls| /'
}

# coalition_holder SHELL_PID OUR_PIDS...: succeeds, with HOLDER set to
# "<name> (pid N) took the empty coalition C" and the lines that say so
# printed, when since the state began launchservicesd gave the shell's
# coalition to a record that is neither the shell's nor one of OUR_PIDS'
# nor of a marspot or own* program and refused it to the shell's own
# record after that, and lsappinfo still shows that record in the
# coalition, not exited, with its pid alive; otherwise prints why not
# and fails
coalition_holder() {
  local l1=$1 c out rc name pid asn
  shift
  HOLDER=""
  c="$(coalition "$l1")"
  [[ $c =~ ^[0-9]+$ ]] || { echo "    no holder looked for: the shell $l1 has no coalition ($c)"; return 1; }
  [[ -n $STATE_SINCE ]] || { echo "    no holder looked for: when state $STATE began was not recorded"; return 1; }
  ls_record "$l1" >"$SB/holder-own.txt"
  lsd_log "${STATE_SINCE%.*}" coalition "applicationCheckIn: app=" UpdateInformationAtCheckIn >"$SB/holder-log.txt"
  set -- "$c" "$SB/holder-log.txt" --since "$STATE_SINCE" --own-record "$SB/holder-own.txt" --ours "$*"
  out="$(python3 "$ROOT/bin/_e2e_coalition_holder.py" "$@")"; rc=$?
  if (( rc == 2 )); then
    lsappinfo info "ASN:$out:" >"$SB/holder-info.txt" 2>&1
    out="$(python3 "$ROOT/bin/_e2e_coalition_holder.py" "$@" --info "$SB/holder-info.txt")"; rc=$?
  fi
  if (( rc != 0 )); then
    echo "    no system-side holder of coalition $c: $out"
    return 1
  fi
  IFS=$'\t' read -r name pid asn <<<"${out%%$'\n'*}"
  # shellcheck disable=SC2034 # read by the suites
  HOLDER="$name (pid $pid) took the empty coalition $c"
  echo "    launchservicesd: coalition $c is held by \"$name\" pid $pid (LSASN $asn):"
  tail -n +2 <<<"$out" | cut -c1-260 | sed 's/^/    ls| /'
}
