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
# a live pid for the holder, and one that has exited
sleep 120 & P=$!
sh -c 'exit 0' & D=$!; wait "$D"
trap 'kill "$P" 2>/dev/null; wait "$P" 2>/dev/null; rm -rf "${T:?}"' EXIT
failed=0

L='2026-01-01 10:00:'
p='I  '
# the state being judged began at 10:00:05
S=(--since "${L}05.000")
set_c() { echo "$L$1 $p""Setting coalitionID to $2 for ${4:+leader pid $4 for }application LSASN:{0x0-0x$3}/<private>"; }
checkin() { echo "$L$1 $p""applicationCheckIn: app=LSASN:{0x0-0x$2}/LSApplication:0x0-0x$2 pid=$3 \"$4\" adding previously exited application LSASN:{0x0-0x$5}/<private> as an associated application"; }
clear_c() { echo "$L$1 $p""ClearCoalitions: app=LSASN:{0x0-0x$2}/<private>, clearing fCoalition=$3 and ${4:-0} related coalitions."; }
refused() { echo "$L$1 $p""Another running application is in the same coalition $2 already, LSASN:{0x0-0x$3}/<private>"; }
update() { echo "$L$1 $p""void LSApplication::UpdateInformationAtCheckIn(CFDictionaryRef)(), replacing process information for App:\"$2\" asn:0x0-0x$3 pid:$4 refs=2 @ 0x1 with { \"ApplicationType\"=\"UIElement\" }"; }
# record NAME ASN PID [TYPE [COALITION]]: a record as `lsappinfo list` prints it
record() { printf ' 7) "%s" ASN:0x0-0x%s: \n    bundleID="x"\n    pid = %s token=[sess=1 pid=%s] type="%s" flavor=3\n    coalition: %s\n' "$1" "$2" "$3" "$3" "${4:-Foreground}" "${5:-500}"; }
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
holder() { python3 "$ROOT/bin/_e2e_coalition_holder.py" "$@"; }

# the true case, as on the runner: the shell 200 (asn 10a) is refused
# coalition 500 after AutoFill (asn 10b, given it without a leader pid,
# pid $P) took it; AutoFill still runs in it
{
  set_c 01.000 500 100 150; checkin 01.010 100 150 Marspot 0ff
  clear_c 05.500 100 500
  set_c 06.000 501 10a 200; checkin 06.010 10a 200 Marspot 100
  set_c 07.000 500 10b; checkin 07.001 10b "$P" AutoFill 0fe; clear_c 07.001 0fe 0
  refused 09.000 500 10a
} >"$T/autofill.log"
record Marspot 10a 200 >"$T/own.txt"
info AutoFill 10b "$P" UIElement >"$T/autofill-info.txt"
A=(500 "$T/autofill.log" "${S[@]}" --own-record "$T/own.txt" --ours "200 201 202")
echo "evidence: a program not ours holds the coalition"
expect "the true AutoFill case, first call: the asn for lsappinfo" 2 '0x0-0x10b' "${A[@]}"
expect "the true AutoFill case: UNMADE" 0 "AutoFill"$'\t'"$P"$'\t0x0-0x10b' "${A[@]}" --info "$T/autofill-info.txt"
out="$(holder "${A[@]}" --info "$T/autofill-info.txt")"
[[ $(sed -n 2p <<<"$out") == *"Setting coalitionID to 500 for application LSASN:{0x0-0x10b}"* \
  && $(sed -n 3p <<<"$out") == *"Another running application is in the same coalition 500 already"* \
  && $(sed -n 4p <<<"$out") == *"pid=$P \"AutoFill\""* \
  && $(sed -n 5p <<<"$out") == *"\"AutoFill\" pid $P coalition: 500"* ]] \
  && echo "  ok    the lines that say so follow" || { echo "  FAIL  the evidence lines: $out"; failed=1; }

{ set_c 07.000 500 10b; update 07.001 "自动填充" 10b "$P"; refused 08.000 500 10a; } >"$T/update.log"
info "自动填充" 10b "$P" UIElement >"$T/update-info.txt"
expect "named by its update at check-in" 0 "自动填充"$'\t'"$P"$'\t0x0-0x10b' 500 "$T/update.log" "${S[@]}" --own-record "$T/own.txt" --info "$T/update-info.txt"

{ set_c 07.000 500 10b; refused 08.000 500 10a; } >"$T/unnamed.log"
info AutoFill 10b "$P" UIElement >"$T/info.txt"
expect "named by lsappinfo only" 0 "AutoFill"$'\t'"$P"$'\t0x0-0x10b' 500 "$T/unnamed.log" "${S[@]}" --own-record "$T/own.txt" --info "$T/info.txt"

echo "no evidence: the check stays failed"
# AutoFill was given 500 and then let it go in a ClearCoalitions of
# another record, as one of its "related coalitions"; it runs on outside 500
{ cat "$T/autofill.log"; set_c 10.000 502 10e; clear_c 10.100 10e 502 1; } >"$T/related.log"
info AutoFill 10b "$P" UIElement 777 >"$T/moved-info.txt"
expect "released in the related form: lsappinfo shows another coalition" 1 \
  "lsappinfo's record LSASN 0x0-0x10b \"AutoFill\" is in coalition 777 now, not 500" 500 "$T/related.log" "${S[@]}" --own-record "$T/own.txt" --info "$T/moved-info.txt"
info AutoFill 10b "$P" UIElement | grep -v coalition >"$T/nocoal-info.txt"
expect "released: lsappinfo shows no coalition" 1 \
  "lsappinfo's record LSASN 0x0-0x10b \"AutoFill\" is in coalition (none shown) now, not 500" 500 "$T/related.log" "${S[@]}" --own-record "$T/own.txt" --info "$T/nocoal-info.txt"
: >"$T/empty.txt"
expect "the holder's process is gone: lsappinfo has no record" 1 \
  'lsappinfo has no record LSASN 0x0-0x10b now, which launchservicesd gave coalition 500' "${A[@]}" --info "$T/empty.txt"
info AutoFill 10c "$P" >"$T/other.txt"
info AutoFill 10b "$P" UIElement | sed -E 's/flavor=3/flavor=3 (exited-with-subordinates)/' >"$T/exited-info.txt"
expect "the holder's record is of an exited app" 1 \
  "lsappinfo's record LSASN 0x0-0x10b \"AutoFill\" pid $P is of an exited app" "${A[@]}" --info "$T/exited-info.txt"
info AutoFill 10b "$D" UIElement >"$T/dead-info.txt"
expect "the holder's pid is dead at judgement" 1 \
  "lsappinfo's record LSASN 0x0-0x10b \"AutoFill\" has no live pid now (pid $D)" "${A[@]}" --info "$T/dead-info.txt"
info AutoFill 10b "$P" UIElement | grep -v 'pid = ' >"$T/nopid-info.txt"
expect "the holder's record shows no pid" 1 \
  "lsappinfo's record LSASN 0x0-0x10b \"AutoFill\" has no live pid now (pid none shown)" "${A[@]}" --info "$T/nopid-info.txt"
# a second instance (asn 10c) is refused the coalition; the shell never asked
{ set_c 07.000 500 10b; checkin 07.001 10b "$P" AutoFill 0fe; refused 08.000 500 10c; } >"$T/refused-other.log"
expect "refused to another record, not the shell's" 1 \
  "launchservicesd gave coalition 500 to LSASN 0x0-0x10b and refused it to the shell's record (LSASN 0x0-0x10a) nowhere after that" \
  500 "$T/refused-other.log" "${S[@]}" --own-record "$T/own.txt" --info "$T/autofill-info.txt"
expect "no record of the shell to match the refusal against" 1 \
  "no record of the shell to tell whose refusal of coalition 500 counts" 500 "$T/autofill.log" "${S[@]}" --info "$T/autofill-info.txt"
expect "lsappinfo answers for another asn" 1 \
  'lsappinfo has no record LSASN 0x0-0x10b now, which launchservicesd gave coalition 500' "${A[@]}" --info "$T/other.txt"
nowhere='launchservicesd gave coalition 500 to LSASN 0x0-0x10b and refused it to the shell'"'"'s record (LSASN 0x0-0x10a) nowhere after that'
{ set_c 07.000 500 10b; checkin 07.001 10b "$P" AutoFill 0fe; } >"$T/unrefused.log"
expect "no record was refused the coalition after it was given" 1 "$nowhere" \
  500 "$T/unrefused.log" "${S[@]}" --own-record "$T/own.txt" --info "$T/autofill-info.txt"
{ refused 06.500 500 10a; set_c 07.000 500 10b; checkin 07.001 10b "$P" AutoFill 0fe; } >"$T/refused-before.log"
expect "refused only before it was given" 1 "$nowhere" \
  500 "$T/refused-before.log" "${S[@]}" --own-record "$T/own.txt" --info "$T/autofill-info.txt"
# a stranger took 500 in an earlier state; in this one only the shell asks
{ set_c 02.000 500 10b; checkin 02.001 10b "$P" AutoFill 0fe; refused 03.000 500 10a; refused 05.000 500 10d; refused 06.000 500 10a; } >"$T/earlier.log"
expect "lines from before the state began are ignored" 1 \
  "launchservicesd gave coalition 500 to no record that still has it, since ${L}05.000" 500 "$T/earlier.log" "${S[@]}" --own-record "$T/own.txt" --info "$T/autofill-info.txt"
expect "the same lines, with the state begun earlier" 0 "AutoFill"$'\t'"$P"$'\t0x0-0x10b' \
  500 "$T/earlier.log" --since "${L}01.000" --own-record "$T/own.txt" --info "$T/autofill-info.txt"
{ printf '%s\n' "  Setting coalitionID to 500 for application LSASN:{0x0-0x10b}/<private>"; refused 08.000 500 10a; } >"$T/unstamped.log"
expect "a line without a stamp is skipped" 1 \
  "launchservicesd gave coalition 500 to no record that still has it, since ${L}05.000" 500 "$T/unstamped.log" "${S[@]}" --own-record "$T/own.txt" --info "$T/autofill-info.txt"
{ set_c 07.000 500 10b; checkin 07.001 10b "$P" AutoFill 0fe; refused 07.500 500 10a; clear_c 08.000 10b 500; } >"$T/cleared.log"
expect "the holder let it go" 1 "launchservicesd gave coalition 500 to no record that still has it, since ${L}05.000" 500 "$T/cleared.log" "${S[@]}"
expect "another coalition was given, not this one" 1 "launchservicesd gave coalition 777 to no record that still has it, since ${L}05.000" 777 "$T/autofill.log" "${S[@]}"
{ set_c 07.000 500 10a 200; checkin 07.001 10a 200 Marspot 0fe; refused 08.000 500 10a; } >"$T/own.log"
expect "the shell's own record holds it" 1 'launchservicesd gave coalition 500 to the shell'"'"'s own record (LSASN 0x0-0x10a)' \
  500 "$T/own.log" "${S[@]}" --own-record "$T/own.txt"
for who in Marspot marspot-core marspot-shell ownprobe; do
  { set_c 07.000 500 10d; checkin 07.001 10d "$P" "$who" 0fe; refused 08.000 500 10a; } >"$T/ours.log"
  info "$who" 10d "$P" >"$T/ours-info.txt"
  expect "a record of ours: $who" 1 "launchservicesd gave coalition 500 to a record of ours: \"$who\" pid $P (LSASN 0x0-0x10d)" \
    500 "$T/ours.log" "${S[@]}" --own-record "$T/own.txt" --info "$T/ours-info.txt"
done
expect "a pid of the app's panes" 1 "launchservicesd gave coalition 500 to a record of ours: \"AutoFill\" pid $P (LSASN 0x0-0x10b)" \
  500 "$T/autofill.log" "${S[@]}" --own-record "$T/own.txt" --ours "200 $P" --info "$T/autofill-info.txt"
usage='usage: _e2e_coalition_holder.py COALITION LOG --since TS [--own-record F] [--ours PIDS] [--info F]'
expect "no coalition given" 1 "$usage" x "$T/autofill.log" "${S[@]}"
expect "no state start given" 1 "$usage" 500 "$T/autofill.log" --info "$T/autofill-info.txt"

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
