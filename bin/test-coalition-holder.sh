#!/usr/bin/env bash
# bin/test-coalition-holder.sh — bin/_e2e_coalition_holder.py over saved
# launchservicesd lines and lsappinfo records: who holds a coalition, and
# when that is evidence that a program not ours took it (the ownership
# walks report the state as not made) or not (the check stays failed).
# Also what exit 3 of a window suite means to bin/test-e2e-remote.sh.
# The lines are in the format launchservicesd and lsappinfo print on
# macOS 27; dates, pids and ids are made up.  Local, a second.
# e2e-no-window: parses saved system output; launches nothing
set -uo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
T="$(mktemp -d /tmp/marspot-coalition-holder.XXXXXX)"
trap 'rm -rf "${T:?}"' EXIT
failed=0

L='2026-01-01 10:00:'
p='I  '
set_c() { echo "$L$1 $p""Setting coalitionID to $2 for ${4:+leader pid $4 for }application LSASN:{0x0-0x$3}/<private>"; }
checkin() { echo "$L$1 $p""applicationCheckIn: app=LSASN:{0x0-0x$2}/LSApplication:0x0-0x$2 pid=$3 \"$4\" adding previously exited application LSASN:{0x0-0x$5}/<private> as an associated application"; }
clear_c() { echo "$L$1 $p""ClearCoalitions: app=LSASN:{0x0-0x$2}/<private>, clearing fCoalition=$3 and 1 related coalitions."; }
refused() { echo "$L$1 $p""Another running application is in the same coalition $2 already, LSASN:{0x0-0x$3}/<private>"; }
update() { echo "$L$1 $p""void LSApplication::UpdateInformationAtCheckIn(CFDictionaryRef)(), replacing process information for App:\"$2\" asn:0x0-0x$3 pid:$4 refs=2 @ 0x1 with { \"ApplicationType\"=\"UIElement\" }"; }
record() { printf ' 7) "%s" ASN:0x0-0x%s: \n    bundleID="x"\n    pid = %s token=[sess=1 pid=%s] type="%s" flavor=3\n    coalition: 500\n' "$1" "$2" "$3" "$3" "${4:-Foreground}"; }
# what `lsappinfo info ASN:x:` prints: the record without its number
info() { record "$@" | sed -E "1s/^ [0-9]+\) //"; }

# expect NAME WANT_RC WANT_FIRST_LINE ARGS...: the parser's exit and first line
expect() {
  local name=$1 want=$2 first=$3 out rc
  shift 3
  out="$(python3 "$ROOT/bin/_e2e_coalition_holder.py" "$@")"; rc=$?
  if [[ $rc == "$want" && ${out%%$'\n'*} == "$first" ]]; then echo "  ok    $name: $rc ${out%%$'\n'*}"
  else echo "  FAIL  $name: exit $rc (want $want), first line: ${out%%$'\n'*} (want: $first)"; failed=1; fi
}

# the shell 200 (asn 10a) is refused coalition 500 after AutoFill took it
{
  set_c 01.000 500 100 150; checkin 01.010 100 150 Marspot 0ff
  clear_c 05.000 100 500
  set_c 06.000 501 10a 200; checkin 06.010 10a 200 Marspot 100
  set_c 07.000 500 10b; checkin 07.001 10b 300 AutoFill 0fe; clear_c 07.001 0fe 0
  refused 09.000 500 10c
} >"$T/autofill.log"
record Marspot 10a 200 >"$T/own.txt"
echo "evidence: a program not ours holds the coalition"
expect "named by its check-in" 0 $'AutoFill\t300\t0x0-0x10b' 500 "$T/autofill.log" --own-record "$T/own.txt" --ours "200 201 202"
out="$(python3 "$ROOT/bin/_e2e_coalition_holder.py" 500 "$T/autofill.log")"
[[ $(sed -n 2p <<<"$out") == *"Setting coalitionID to 500 for application LSASN:{0x0-0x10b}"* && $(sed -n 3p <<<"$out") == *'pid=300 "AutoFill"'* ]] \
  && echo "  ok    the lines that say so follow" || { echo "  FAIL  the evidence lines: $out"; failed=1; }

{ set_c 07.000 500 10b; update 07.001 "自动填充" 10b 301; } >"$T/update.log"
expect "named by its update at check-in" 0 $'自动填充\t301\t0x0-0x10b' 500 "$T/update.log" --own-record "$T/own.txt"

set_c 07.000 500 10b >"$T/unnamed.log"
expect "named by nothing in the log: its asn, for lsappinfo" 2 '0x0-0x10b' 500 "$T/unnamed.log" --own-record "$T/own.txt"
info AutoFill 10b 302 UIElement >"$T/info.txt"
expect "then named by lsappinfo info" 0 $'AutoFill\t302\t0x0-0x10b' 500 "$T/unnamed.log" --own-record "$T/own.txt" --info "$T/info.txt"

echo "no evidence: the check stays failed"
: >"$T/empty.txt"
expect "named by neither the log nor lsappinfo" 1 \
  'launchservicesd gave coalition 500 to LSASN 0x0-0x10b, which neither its log nor lsappinfo names' 500 "$T/unnamed.log" --info "$T/empty.txt"
info AutoFill 10c 302 >"$T/other.txt"
expect "lsappinfo answers for another asn" 1 \
  'launchservicesd gave coalition 500 to LSASN 0x0-0x10b, which neither its log nor lsappinfo names' 500 "$T/unnamed.log" --info "$T/other.txt"
{ set_c 07.000 500 10b; checkin 07.001 10b 300 AutoFill 0fe; clear_c 08.000 10b 500; } >"$T/cleared.log"
expect "the holder let it go" 1 'launchservicesd gave coalition 500 to no record that still has it' 500 "$T/cleared.log"
expect "another coalition was given, not this one" 1 'launchservicesd gave coalition 777 to no record that still has it' 777 "$T/autofill.log"
{ set_c 07.000 500 10a 200; checkin 07.001 10a 200 Marspot 0fe; } >"$T/own.log"
expect "the shell's own record holds it" 1 'launchservicesd gave coalition 500 to the shell'"'"'s own record (LSASN 0x0-0x10a)' \
  500 "$T/own.log" --own-record "$T/own.txt"
for who in Marspot marspot-core marspot-shell ownprobe; do
  { set_c 07.000 500 10d; checkin 07.001 10d 400 "$who" 0fe; } >"$T/ours.log"
  expect "a record of ours: $who" 1 "launchservicesd gave coalition 500 to a record of ours: \"$who\" pid 400 (LSASN 0x0-0x10d)" 500 "$T/ours.log" --own-record "$T/own.txt"
done
expect "a pid of the app's panes" 1 'launchservicesd gave coalition 500 to a record of ours: "AutoFill" pid 300 (LSASN 0x0-0x10b)' \
  500 "$T/autofill.log" --ours "200 300"
expect "no coalition given" 1 'usage: _e2e_coalition_holder.py COALITION LOG [--own-record F] [--ours PIDS] [--info F]' x "$T/autofill.log"

echo "exit 3 of a window suite"
# shellcheck source=bin/_e2e-suites.sh
source "$ROOT/bin/_e2e-suites.sh"
HOST=hostx
says_is() {
  local got; got="$(rc3_says "$1")"
  if [[ $got == "$2" ]]; then echo "  ok    $1: ${got:-a failure}"; else echo "  FAIL  $1: '$got' (want '$2')"; failed=1; fi
}
says_is test-one-app-record.sh "UNMADE|a state could not be made: the system gave its coalition to another program, named in the suite's summary"
says_is test-idle-wakeups.sh "BUSY|not measured: hostx was busy"
says_is test-session-ownership.sh ""

echo
(( failed == 0 )) && echo PASS || echo FAIL
exit "$failed"
