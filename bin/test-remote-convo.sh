#!/usr/bin/env bash
#
# A remote client reads a Claude Code conversation end to end: a sandbox
# marspot with remote access switched on, a stand-in Claude session in
# its pane writing a recorded session (its first half at once, the rest
# a line at a time later), and a test device (marspot-remote-probe) that
# connects to the remote process, does the end-to-end handshake with a
# key from the device table, follows the panes and that pane's
# conversation, reads a page back and one message in full.
#
# What it proves:
#   - the remote process starts with the setting, and ends when the
#     setting is cleared;
#   - the device receives the conversation the record folds into, in
#     order, with the tool calls' final statuses, part of it as changes
#     after the first snapshot;
#   - nothing the fold hides reaches the device, and nothing readable
#     crosses the socket;
#   - a page before a message and one message in full come back;
#   - the same through a relay (marspot-relay on loopback, as deployed
#     but with a certificate made for the run): the remote process dials
#     out to it, a new device pairs with the pairing string
#     `marspot-remote pair` prints, follows the same conversation, and
#     the relay's capture of everything it forwarded holds none of it
#     readable;
#   - the web client does the same in a browser: headless Chromium loads
#     the built page from loopback, takes a new pairing string, pairs
#     over WebTransport through the relay, shows the same conversation,
#     and may connect to the relay's origin and no other.
#
# No account and no model: the stand-in is bin/_peerbus_fake_claude.py.
# The browser is CHROME, else the newest Playwright headless shell; the
# page is built here (apps/web/bin/build.sh: bun, llvm's clang).
# Sandbox-only: MARSPOT_STATE_DIR and HOME are redirected.  Opens a
# window: run it through bin/test-e2e-remote.sh, never on the machine
# someone is working at.
set -uo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
source "$ROOT/bin/_dev-sandbox.sh"

SB="$(dev_tmp marspot-remote)"
RUNLOG=$SB/run.log
APPLOG="$MARSPOT_STATE_DIR/logs/marspot.log"
REMOTE_DIR="$MARSPOT_STATE_DIR/remote"
BIN="$ROOT/target/release"
FIXTURE="$ROOT/crates/marspot-adapters/src/claude/fixtures/convo_session.jsonl"

fail() {
  echo "FAIL: $*"
  echo "  --- remote log:"; tail -20 "$MARSPOT_STATE_DIR/logs/marspot-remote.log" 2>/dev/null | sed 's/^/    /'
  echo "  --- probe:"; tail -40 "$SB/probe.out" "$SB/probe.err" 2>/dev/null | sed 's/^/    /'
  echo "  --- relay:"; tail -10 "$SB/relay.log" "$SB/relay-probe.err" 2>/dev/null | sed 's/^/    /'
  echo "  --- browser:"; tail -20 "$SB/web-build.log" "$SB/drive.err" 2>/dev/null | sed 's/^/    /'
  echo "  --- shell lines on remote and convo:"; grep -iE 'remote|convo' "$APPLOG" 2>/dev/null | tail -20 | cut -c1-240 | sed 's/^/    /'
  exit 1
}
ok() { echo "  ✓ $1"; }

cleanup() {
  local rc=$?
  [[ -n "${FAKE_PID:-}" ]] && kill "$FAKE_PID" 2>/dev/null
  [[ -n "${RELAY_PID:-}" ]] && kill "$RELAY_PID" 2>/dev/null
  [[ -n "${SERVE_PID:-}" ]] && kill "$SERVE_PID" 2>/dev/null
  dev_kill_shell_core
  dev_sweep_dead_inboxes
  (( rc != 0 )) || rm -rf "$SB"
}
trap cleanup EXIT

for b in marspot-shell marspot-core marspot-session marspot-remote marspot-remote-probe marspot-relay; do
  [[ -x "$BIN/$b" ]] || fail "$BIN/$b is not built (bin/test-e2e-remote.sh builds release first)"
done

rm -rf "$SB"; mkdir -p "$SB"
# the browser and the page's build tools are found under the real home,
# before HOME moves into the sandbox
if [[ -z "${CHROME:-}" ]]; then
  CHROME="$(ls -d "$HOME"/Library/Caches/ms-playwright/chromium_headless_shell-*/*/chrome-headless-shell 2>/dev/null | sort -V | tail -1)"
fi
[[ -x "$CHROME" ]] || fail "no headless browser (set CHROME)"
"$ROOT/apps/web/bin/build.sh" >"$SB/web-build.log" 2>&1 || fail "the web page did not build"
dev_kill_shell_core
rm -rf "$MARSPOT_STATE_DIR"; mkdir -p "$MARSPOT_STATE_DIR/logs"
export HOME="$MARSPOT_STATE_DIR/home"
CLAUDE_HOME="$HOME/.claude"
REGISTRY="$CLAUDE_HOME/sessions"
mkdir -p "$REGISTRY"
printf 'remote_enabled = true\nremote_listen = "127.0.0.1:0"\n' > "$MARSPOT_STATE_DIR/settings.toml"
mkdir -p -m 0700 "$REMOTE_DIR"
"$BIN/marspot-remote-probe" keygen "$SB/device.key" 0a0b > "$REMOTE_DIR/devices.tsv" || fail "no device key"

echo "==> launching"
MARSPOT_SESSION_BIN="$BIN/marspot-session" MARSPOT_CORE_BIN="$BIN/marspot-core" \
  nohup "$BIN/marspot-shell" >>"$RUNLOG" 2>&1 < /dev/null & dev_record_pid $!
disown

for (( i = 0; i < 300; i++ )); do [[ -s "$REMOTE_DIR/listen" && -s "$REMOTE_DIR/identity.pub" ]] && break; sleep 0.2; done
[[ -s "$REMOTE_DIR/listen" ]] || fail "the remote process never said where it listens"
ADDR="$(tr -d '\n' < "$REMOTE_DIR/listen")"
IDENTITY="$(tr -d '\n' < "$REMOTE_DIR/identity.pub")"
REMOTE_PID="$(cut -d' ' -f1 "$REMOTE_DIR/remote.pid" 2>/dev/null)"
[[ -n "$REMOTE_PID" ]] && kill -0 "$REMOTE_PID" 2>/dev/null || fail "no remote process is recorded"
ok "remote_enabled started the remote process ($REMOTE_PID), listening on $ADDR"

P1=""
for (( i = 0; i < 150; i++ )); do
  P1="$("$BIN/marspot-shell" --panes 2>/dev/null | awk 'NR>1 {print $1}' | sort -n | head -1)"
  [[ -n "$P1" ]] && break
  sleep 0.4
done
[[ -n "$P1" ]] || fail "no pane came up"
for (( attempt = 1; attempt <= 10; attempt++ )); do
  "$BIN/marspot-shell" --send "$P1" "echo reading > $SB/ready" >/dev/null 2>&1 || { sleep 0.5; continue; }
  for (( i = 0; i < 15; i++ )); do [[ -f "$SB/ready" ]] && break 2; sleep 0.2; done
done
[[ -f "$SB/ready" ]] || fail "pane $P1's shell never ran anything typed into it"

"$BIN/marspot-shell" --send "$P1" "FAKE_TRANSCRIPT=$FIXTURE FAKE_TRANSCRIPT_AFTER=15 $ROOT/bin/_as-claude.sh $ROOT/bin/_peerbus_fake_claude.py $REGISTRY 150" >/dev/null \
  || fail "could not start the stand-in Claude session"
for (( i = 0; i < 60; i++ )); do
  FAKE_PID="$(ls "$REGISTRY" 2>/dev/null | sed -n 's/\.json$//p' | head -1)"
  [[ -n "$FAKE_PID" ]] && break
  sleep 0.5
done
[[ -n "$FAKE_PID" ]] || fail "the stand-in Claude session never registered"
ok "a stand-in Claude session ($FAKE_PID) writes its record in pane $P1"

echo "==> a device follows the conversation"
"$BIN/marspot-remote-probe" watch "$ADDR" "$IDENTITY" "$SB/device.key" 0a0b 25 90 "$SB/plain.bin" "$SB/raw.bin" \
  > "$SB/probe.out" 2> "$SB/probe.err" || fail "the probe failed"

expected() {
  local d=done r=refused f=failed
  printf 'msg\t%s\t%s\t%s\t%s\n' \
    user "" "" "Please fix the parser" \
    notice "" "" "Thinking…" \
    assistant "" "" "Looking at it." \
    toolcall Read $d /work/demo/src/lib.rs \
    toolresult Read $d "Read 2 lines" \
    toolcall Edit $d /work/demo/src/lib.rs \
    toolresult Edit $d "The file /work/demo/src/lib.rs has been updated. Here's the result of running \`cat -n\` on a snippet:" \
    toolcall Write $r /work/demo/notes.md \
    toolresult Write $r "The user doesn't want to proceed with this tool use. The tool use was rejected (eg. if it was a file edit, the new_string was NOT written to the file). STOP what you are doing and wait for the user to tell you how to proceed." \
    toolcall Bash $f "cargo test -p demo" \
    toolresult Bash $f "test parse ... FAILED" \
    toolcall Edit $f /work/demo/src/lib.rs \
    toolresult Edit $f "String to replace not found in file." \
    toolcall Grep $d parse \
    toolresult Grep $d "Found 2 lines" \
    toolcall Task $d "Survey the parser" \
    toolresult Task $d "Done (3 tool uses)" \
    toolcall WebFetch $d https://example.com/spec \
    toolresult WebFetch $d "Received 3.1KB (200)" \
    notice "" "" "Conversation compacted" \
    user "" "" "/model demo" \
    toolresult "" "" "Set model to demo" \
    notice "" "" "Thinking…" \
    assistant "" "" "Done." \
    notice "" "" "Background task finished"
}
diff <(expected) <(grep '^msg' "$SB/probe.out") > "$SB/diff.txt" || { cat "$SB/diff.txt"; fail "the device's conversation is not the record's"; }
ok "the device holds the 25 messages the record folds into, in order, with their final statuses"
deltas="$(sed -n 's/^deltas\t//p' "$SB/probe.out")"
(( ${deltas:-0} >= 1 )) || fail "no message came as a change after the snapshot"
ok "$deltas changes came after the first snapshot"
grep -qx $'page\t1\t3\tfalse' "$SB/probe.out" || fail "no page of three before the newest message"
grep -qx $'page\t2\t1\ttrue' "$SB/probe.out" || fail "no message in full"
ok "a page back and one message in full came on the bulk stream"
for mark in QUEUE_MARK GREP_MARK AGENT_MARK AGENT_PROMPT_MARK FETCH_MARK FETCH_PROMPT_MARK SYSPROMPT_MARK REMINDER_MARK THINK_MARK FILE_MARK EDIT_OLD_MARK EDIT_NEW_MARK WRITE_MARK SIDECHAIN_MARK HOOK_MARK SUMMARY_MARK; do
  ! grep -qaF "$mark" "$SB/plain.bin" || fail "$mark reached the device"
done
grep -qaF "Please fix the parser" "$SB/plain.bin" || fail "the plain dump is not the device's plaintext"
! grep -qaF "Please fix the parser" "$SB/raw.bin" || fail "the conversation crossed the socket readable"
ok "nothing the fold hides reached the device, and the socket carried no readable text"

echo "==> the same through the relay"
mkdir -p "$SB/relay" && "$ROOT/bin/_relay-cert.sh" "$SB/relay" || fail "no certificate for the relay"
RELAY_AT="127.0.0.1:$(python3 -c 'import socket; s=socket.socket(); s.bind(("127.0.0.1",0)); print(s.getsockname()[1])')"
# the page a browser call may come from is served before the relay starts,
# as the relay takes browser calls only from the page it is told of
node "$ROOT/apps/web/test/serve.mjs" "$ROOT/apps/web/dist" >"$SB/serve.port" 2>"$SB/serve.log" < /dev/null &
SERVE_PID=$!
for (( i = 0; i < 50; i++ )); do [[ -s "$SB/serve.port" ]] && break; sleep 0.1; done
WEB_PORT="$(tr -d '\n' < "$SB/serve.port")"
[[ -n "$WEB_PORT" ]] || fail "the page's static server did not start"
"$BIN/marspot-relay" --wt "$RELAY_AT" --ws "$RELAY_AT" --cert "$SB/relay/cert.pem" --key "$SB/relay/key.pem" \
  --origin "http://127.0.0.1:$WEB_PORT" --capture "$SB/capture.bin" >"$SB/relay.log" 2>&1 < /dev/null &
RELAY_PID=$!
printf 'remote_enabled = true\nremote_relay = "%s"\n' "$RELAY_AT" > "$MARSPOT_STATE_DIR/settings.toml"
for (( i = 0; i < 150; i++ )); do
  NEW_PID="$(cut -d' ' -f1 "$REMOTE_DIR/remote.pid" 2>/dev/null)"
  [[ -n "$NEW_PID" && "$NEW_PID" != "$REMOTE_PID" ]] && grep -q '^registered ' "$REMOTE_DIR/relay.state" 2>/dev/null && break
  sleep 0.2
done
[[ "$NEW_PID" != "$REMOTE_PID" ]] || fail "the remote process was not restarted for the relay"
grep -q '^registered ' "$REMOTE_DIR/relay.state" 2>/dev/null || fail "the remote process never registered with the relay"
REMOTE_PID="$NEW_PID"
ok "remote_relay restarted the remote process ($REMOTE_PID), registered with the relay at $RELAY_AT"
PAIRING="$("$BIN/marspot-remote" pair --dir "$REMOTE_DIR" --relay "$RELAY_AT")" || fail "no pairing string"
"$BIN/marspot-remote-probe" watch-relay "$PAIRING" "$SB/relay/cert.pem" 0c0d 25 90 "$SB/relay-plain.bin" "$SB/relay-raw.bin" \
  > "$SB/relay-probe.out" 2> "$SB/relay-probe.err" || fail "the probe through the relay failed"
grep -q $'^0c0d\t' "$REMOTE_DIR/devices.tsv" || fail "the paired device is not in the device table"
ok "a new device paired with the pairing string and was entered in the device table"
diff <(expected) <(grep '^msg' "$SB/relay-probe.out") > "$SB/relay-diff.txt" || { cat "$SB/relay-diff.txt"; fail "the conversation through the relay is not the record's"; }
ok "through the relay the device holds the same 25 messages"
[[ -s "$SB/capture.bin" ]] || fail "the relay captured nothing"
for mark in QUEUE_MARK GREP_MARK AGENT_MARK AGENT_PROMPT_MARK FETCH_MARK FETCH_PROMPT_MARK SYSPROMPT_MARK REMINDER_MARK THINK_MARK FILE_MARK EDIT_OLD_MARK EDIT_NEW_MARK WRITE_MARK SIDECHAIN_MARK HOOK_MARK SUMMARY_MARK "Please fix the parser" "Looking at it." /work/demo; do
  ! grep -qaF "$mark" "$SB/capture.bin" || fail "the relay saw \"$mark\""
done
grep -qaF "Please fix the parser" "$SB/relay-plain.bin" || fail "the plain dump through the relay is not the device's plaintext"
ok "the relay forwarded $(wc -c < "$SB/capture.bin" | tr -d ' ') bytes and none of the conversation was readable in them"

echo "==> a browser pairs through the relay and reads the same conversation"
PAIRING="$("$BIN/marspot-remote" pair --dir "$REMOTE_DIR" --relay "$RELAY_AT")" || fail "no second pairing string"
# the browser trusts the run's certificate by its key, which it applies to
# QUIC only for an origin it is told speaks QUIC
SPKI="$(openssl x509 -in "$SB/relay/cert.pem" -pubkey -noout | openssl pkey -pubin -outform DER | openssl dgst -sha256 -binary | base64)"
CHROME_ARGS="[\"--ignore-certificate-errors-spki-list=$SPKI\",\"--origin-to-force-quic-on=$RELAY_AT\"]" PANES="" IDLE_PANE="" \
  node "$ROOT/apps/web/test/drive.mjs" "$CHROME" "http://127.0.0.1:$WEB_PORT/" "$PAIRING" 25 90 "$SB/profile" >"$SB/dom.tsv" 2>"$SB/drive.err" \
  || fail "the page did not get through"
[[ "$(grep -c $'\tpaired$' "$REMOTE_DIR/devices.tsv")" == 2 ]] || fail "the browser's pairing did not enter it in the device table"
ok "the browser paired through the relay and was entered in the device table"
[[ "$(sed -n 's/^stored\t//p' "$SB/dom.tsv")" == 1 ]] || fail "the page kept the pairing key, or no record of the studio"
ok "the page kept the studio's relay, route and identity, and not the pairing key"
diff <(grep '^msg' "$ROOT/apps/web/test/expected.tsv") <(grep '^msg' "$SB/dom.tsv") > "$SB/web-diff.txt" || { cat "$SB/web-diff.txt"; fail "the page's conversation is not the record's"; }
ok "the page shows the same 25 messages in order, with their final statuses"
[[ "$(sed -n 's/^csp\t//p' "$SB/dom.tsv")" == 0 ]] || fail "the page broke its content security policy"
[[ "$(sed -n 's/^pinned\t//p' "$SB/dom.tsv")" == 1 ]] || fail "the page could reach an origin other than the relay's"
ok "no CSP violation, nothing thrown, no hidden record text on the page; an origin other than the relay's is refused"
for mark in "Please fix the parser" "Looking at it." /work/demo; do
  ! grep -qaF "$mark" "$SB/capture.bin" || fail "the relay saw \"$mark\" after the browser's session"
done
ok "after the browser's session too, the relay's capture holds none of the conversation"
kill "$SERVE_PID" 2>/dev/null

printf 'remote_enabled = false\n' > "$MARSPOT_STATE_DIR/settings.toml"
for (( i = 0; i < 100; i++ )); do kill -0 "$REMOTE_PID" 2>/dev/null || break; sleep 0.2; done
! kill -0 "$REMOTE_PID" 2>/dev/null || fail "the remote process outlived its setting"
ok "clearing remote_enabled ended the remote process"
echo "PASS"
