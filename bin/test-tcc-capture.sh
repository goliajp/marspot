#!/usr/bin/env bash
# bin/test-tcc-capture.sh — what the window suites' check
# (bin/_e2e-suite-clean.sh) and the fresh install (bin/_tcc-prompts.sh)
# say of a capture of tccd's log that is whole, that lost lines, or that
# ended early, over saved lines; and that bin/_tcc-stream.sh stops only
# the stream it noted.  Local, a few seconds; reads no live log and
# launches nothing.
# e2e-no-window: the capture's reading over saved inputs and stand-in processes; launches nothing
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
T="$(mktemp -d /tmp/marspot-tcc-capture.XXXXXX)"
pids=()
# shellcheck disable=SC2329 # run by the trap
cleanup() {
  ((${#pids[@]} == 0)) || kill "${pids[@]}" 2>/dev/null || true
  rm -rf "${T:?}"
}
trap cleanup EXIT
failed=0
# shellcheck source=bin/_e2e-suite-clean-fixtures.sh
source "$ROOT/bin/_e2e-suite-clean-fixtures.sh"
check() { # description, then a command that holds
  local what=$1
  shift
  if "$@"; then echo "  ok    $what"; else echo "  FAIL  $what"; failed=1; fi
}
not() { ! "$@"; }
# the capture $3 without the $2 line of the request $1
without() { python3 -c 'import sys; print("\n".join(l for l in sys.argv[3].split("\n") if not (sys.argv[2] + ": msgID=" + sys.argv[1] + "," in l)))' "$@"; }

echo "suite: the window suites' check"
WHOLE="$(capture "$TCC_OTHER" "$TCC_LISTEN")"
base whole
echo "$WHOLE" >"$T/whole/in/tcc.ndjson"
expect whole 0 "tcc: requests=4 ours=1 listen_event_preflights=1"
# a line of either witness lost: what else was lost cannot be told
for line in CTX ATTRIBUTION RESULT; do
  base "end-no-$line"
  without 8002.1 "AUTHREQ_$line" "$WHOLE" >"$T/end-no-$line/in/tcc.ndjson"
  expect "end-no-$line" 2 "unread: tcc capture: after the run: the witness request (pid 8002) is not in it whole"
done
base start-no-ctx
without 8001.1 AUTHREQ_CTX "$WHOLE" >"$T/start-no-ctx/in/tcc.ndjson"
expect start-no-ctx 2 "unread: tcc capture: before the run: the witness request (pid 8001) is not in it whole"
base died
grep -v -F 'msgID=8002' <<<"$WHOLE" >"$T/died/in/tcc.ndjson"
echo "unread=the witness request was not captured whole within 10 s" >"$T/died/in/tcc-end.txt"
expect died 2 "unread: tcc capture: after the run: the witness request was not captured whole within 10 s"
base never-started
sed -i '' 's/^tcc_start=.*/tcc_start=unread=the log stream did not start within 10 s/' "$T/never-started/before"
echo >"$T/never-started/in/tcc.ndjson"
expect never-started 2 "unread: tcc capture: before the run: the log stream did not start within 10 s"
base no-end
rm "${T:?}/no-end/in/tcc-end.txt"
expect no-end 2 "unread: tcc capture: after the run: no witness request was made"
base loss
capture '{"eventType":"lossEvent","eventMessage":"lost 3 unreliable messages"}' >"$T/loss/in/tcc.ndjson"
expect loss 2 "unread: tcc capture: the stream reported 1 loss(es)"
base dropped
capture "=== Messages dropped during live streaming" >"$T/dropped/in/tcc.ndjson"
expect dropped 2 "unread: tcc capture: 1 line(s) are no log event: === Messages dropped"
base prompt
capture "$TCC_LISTEN_PROMPT" >"$T/prompt/in/tcc.ndjson"
expect prompt 1 "left: tcc: kTCCServiceListenEvent $OTHER $BUILD"
# a prompt seen is a finding however much else was lost
base prompt-died
echo "$TCC_LISTEN_PROMPT" >"$T/prompt-died/in/tcc.ndjson"
expect prompt-died 1 "left: tcc: kTCCServiceListenEvent $OTHER $BUILD" "unread: tcc capture: before the run"
# in a whole capture a request of ours without its CTX line stays a finding; in a lossy one it is unread
NO_CTX="$(without 403.1 AUTHREQ_CTX "$TCC_LISTEN")"
base ours-no-ctx
capture "$NO_CTX" >"$T/ours-no-ctx/in/tcc.ndjson"
expect ours-no-ctx 1 "left: tcc: ? $OTHER $BUILD" "(no CTX line)"
base ours-no-ctx-lossy
without 8002.1 AUTHREQ_CTX "$(capture "$NO_CTX")" >"$T/ours-no-ctx-lossy/in/tcc.ndjson"
expect ours-no-ctx-lossy 2 "unread: tcc: ? $OTHER $BUILD"
# a lossy capture excuses only what may still be a quiet preflight: an asking one stays a finding
base ask-no-result-lossy
without 8002.1 AUTHREQ_CTX "$(capture "$(without 405.1 AUTHREQ_RESULT "$TCC_LISTEN_ASK")")" >"$T/ask-no-result-lossy/in/tcc.ndjson"
expect ask-no-result-lossy 1 "left: tcc: kTCCServiceListenEvent $OTHER $BUILD"
base camera-no-result-lossy
without 8002.1 AUTHREQ_CTX "$(capture "$(ndjson "$(ctx 406.1 kTCCServiceCamera)" "$(attribution 406.1 "$OTHER" "$BUILD")")")" >"$T/camera-no-result-lossy/in/tcc.ndjson"
expect camera-no-result-lossy 1 "left: tcc: kTCCServiceCamera $OTHER $BUILD"
# gatekeeper's preflight of a binary outside this run is never quiet, however much was lost
DEVTOOL="$(ndjson "$(ctx 274.2 kTCCServiceDeveloperTool)" \
  "AUTHREQ_ATTRIBUTION: msgID=274.2, attribution={accessing={TCCDProcess: identifier=marspot_shell, pid=68466, auid=501, euid=501, binary_path=$BUILD}, requesting={TCCDProcess: identifier=com.apple.syspolicyd, pid=274, auid=0, euid=0, binary_path=/usr/libexec/syspolicyd}, },")"
base devtool-elsewhere-no-result-lossy
without 8002.1 AUTHREQ_CTX "$(capture "$DEVTOOL")" >"$T/devtool-elsewhere-no-result-lossy/in/tcc.ndjson"
expect devtool-elsewhere-no-result-lossy 1 "left: tcc: kTCCServiceDeveloperTool"
# a redacted path says nothing of whose the request is
base redacted
capture "$(ndjson "$(ctx 79.1 kTCCServiceCamera)" "$(attribution 79.1 "<private>" "<private>")" "AUTHREQ_PROMPTING: msgID=79.1, service=kTCCServiceCamera")" \
  >"$T/redacted/in/tcc.ndjson"
expect redacted 2 "unread: tcc capture: request 79.1 names a redacted path (<private>)"
# whose it is was lost: it may be ours, and it may be a prompt
base no-attribution
capture "$(ndjson "$(ctx 77.1 kTCCServiceCamera)" "AUTHREQ_PROMPTING: msgID=77.1, service=kTCCServiceCamera")" \
  >"$T/no-attribution/in/tcc.ndjson"
expect no-attribution 2 "unread: tcc capture: request 77.1 has no attribution line, only CTX PROMPTING"
# one under way when the stream attached began before the suite
base under-way
{ ndjson "$(result 78.1)"; echo "$WHOLE"; } >"$T/under-way/in/tcc.ndjson"
expect under-way 0 "clean=0"

echo "prompts: the fresh install's count"
APP=/private/tmp/marspot-fresh-1.AbC/
asked() { # name, expected exit, expected tally, then the capture
  local got=0 out
  printf '%s\n' "$4" >"$T/asked.tcc"
  out="$("$ROOT/bin/_tcc-prompts.sh" "$T/asked.tcc" witness=8001 witness=8002 "$APP" 2>"$T/asked.err")" || got=$?
  check "$1 (exit $got: $(tail -1 <<<"$out"))" test "$got" = "$2" -a "$(tail -1 <<<"$out")" = "$3"
}
app_request() { # msgID, service, then its further lines
  ndjson "$(ctx "$1" "$2")" "$(attribution "$1" "${APP}Applications/Marspot.app/Contents/MacOS/marspot-shell" "$OTHER")" "${@:3}"
}
STORED="$(app_request 91.1 kTCCServiceAppleEvents "AUTHREQ_RESULT: msgID=91.1, authValue=2, authReason=2, authVersion=1, desired_auth=0, error=(null),")"
PROMPT="$(app_request 92.1 kTCCServiceSystemPolicyDesktopFolder "AUTHREQ_PROMPTING: msgID=92.1, service=kTCCServiceSystemPolicyDesktopFolder")"
POLICY="$(app_request 93.1 kTCCServiceListenEvent "$(result 93.1)")"
asked "no request of the app's" 0 "requests=0 prompts=0 stored=0 witness=3" "$(capture "$TCC_OTHER")"
asked "one prompt, one stored, one by policy" 0 "requests=3 prompts=1 stored=1 witness=5" "$(capture "$PROMPT" "$STORED" "$POLICY")"
asked "a request of the app's without its result" 2 "requests=1 prompts=0 stored=0 witness=3" \
  "$(capture "$(app_request 94.1 kTCCServiceCamera)")"
asked "a prompt whose attribution is redacted" 2 "requests=0 prompts=0 stored=0 witness=3" \
  "$(capture "$(ndjson "$(ctx 95.1 kTCCServiceCamera)" "$(attribution 95.1 "<private>" "<private>")" "AUTHREQ_PROMPTING: msgID=95.1, service=kTCCServiceCamera")")"
asked "a prompt, the end witness lost" 2 "requests=1 prompts=1 stored=0 witness=2" "$(grep -v -F msgID=8002 <<<"$(capture "$PROMPT")")"

echo "drop: the noted stream and no other process"
sleep 60 &
pids+=($!)
sleep 60 &
pids+=($!)
disown -a
printf '%s\t%s\n' "${pids[0]}" "$(LC_ALL=C ps -o lstart= -p "${pids[0]}")" >"$T/sd-1.before.tcc.pid"
printf '%s\tMon Jan  1 00:00:00 2001\n' "${pids[1]}" >"$T/sd-2.before.tcc.pid"
touch "$T/sd-1.before.tcc" "$T/sd-2.before.tcc"
"$ROOT/bin/_tcc-stream.sh" drop "$T/sd-1.before"
check "the noted process is gone" not kill -0 "${pids[0]}" 2>/dev/null
check "its files too" test ! -e "$T/sd-1.before.tcc" -a ! -e "$T/sd-1.before.tcc.pid"
check "another suite's are untouched" test -e "$T/sd-2.before.tcc.pid"
"$ROOT/bin/_tcc-stream.sh" drop "$T/sd-"
check "a pid reused since, with another start time, is left alone" kill -0 "${pids[1]}"
check "nothing noted is left" test ! -e "$T/sd-2.before.tcc.pid"

((failed)) && exit 1
echo "PASS: test-tcc-capture"
