# Sourced by test-peerbus.sh, with a Codex in pane $P1 and pane $P2 at its
# shell.  The parent is started in pane $P2 without permission prompts,
# and a helper in mode auto of such a parent runs as it does
# (`-a never -s danger-full-access`, no override that would take it off
# its home's app-server): it is reported in the bypass class, its
# messages carry `from-mode="bypass"`, and a session of that class is
# heard by it like any peer.  Its model calls SendMessage at once: sooner
# than marspot can have bound it.

# read by the running app-server when the helper's thread starts
python3 - "$HOME/.codex/config.toml" <<'PY'
import sys
t = open(sys.argv[1]).read()
at = 'args = ["mcp"]\n'
open(sys.argv[1], "w").write(t.replace(at, at + 'default_tools_approval_mode = "approve"\n'))
PY
ln -s .codex "$HOME/.codex-profile-1"
# a helper is started only on an account someone is logged in to; the
# login is a plain file in the home the link leads to, as marspot takes
# no link for one
source "$ROOT/bin/_e2e-standin-login.sh"
standin_login codex "$HOME/.codex" || fail "no stand-in codex login"

send_once "$P2" "cd $SB/proj && codex"
RP="$(wait_record "$P2" "" 60)" || fail "the helper's parent in pane $P2 never got an inbox"
HPARENT="$(cut -f1 <<<"$(wait_name "$P2" '^proj#[1-9][0-9]{3}$' 25)")"
[[ "$HPARENT" =~ ^proj#[1-9][0-9]{3}$ ]] || fail "pane $P2 does not show a full name: $HPARENT"
# the usage feed a real machine would have, read just before each call
source "$ROOT/bin/_codex-feed.sh"
helper() { codex_feed_fresh Codex "Codex 1"; MARSPOT_STATE_DIR="$MARSPOT_STATE_DIR" "$PEER_BIN" helper "$@"; }
helper_field() { python3 -c 'import json,sys; v=json.load(sys.stdin); print(v.get("result",v).get(sys.argv[1], ""))' "$1" 2>/dev/null; }
HJSON="$(helper start --json --agent codex --parent "$P2" --cwd "$SB/proj" --budget 10 --mode '-c model_reasoning_effort=medium' "Send $HPARENT the text PEERBUS-HELPER-ONE")"
HSID="$(helper_field id <<<"$HJSON")"; HNAME="$(helper_field name <<<"$HJSON")"
[[ -n "$HSID" && "$HNAME" =~ ^proj#[1-9][0-9]{3}$ ]] || fail "the helper did not start: $HJSON"
for (( i = 0; i < 60; i++ )); do
  HREC="$(records | awk -F'\t' -v n="$HNAME" '$1 == n')"
  (( $(seen "$P2" PEERBUS-HELPER-ONE) > 0 )) && [[ -n "$HREC" ]] && break
  sleep 0.5
done
if (( $(seen "$P2" PEERBUS-HELPER-ONE) == 0 )); then
  echo "  --- the helper's screen:"; "$SHELL_BIN" --read "$HSID" 2>&1 | tail -30 | sed 's/^/    /'
  fail "the helper's message never reached pane $P2"
fi
[[ -n "$HREC" ]] || fail "no record is called $HNAME: $(records)"
HTHREAD="$(helper_field thread_id <<<"$HJSON")"
[[ -n "$HTHREAD" && "$HTHREAD" == "$(cut -f3 <<<"$HREC")" ]] || fail "the launch UUID differs from the inbox: $HJSON $HREC"
python3 - "$HOME/.codex/sessions" "$HTHREAD" <<'PYTHON' || fail "wrong first-turn effort for $HTHREAD"
import json, pathlib, sys
path, = pathlib.Path(sys.argv[1]).rglob("*" + sys.argv[2] + ".jsonl")
with path.open() as stream:
    first = next(e["payload"] for e in map(json.loads, stream) if e["type"] == "turn_context")
sys.exit(0 if first.get("effort") == "medium" else 1)
PYTHON
grep -qF "from-name=\\\"$HNAME\\\"" "$SB/model-requests.log" || fail "the message does not carry the helper's name $HNAME"
ok "a Codex helper's SendMessage, made as it started, reached its parent from $HNAME"
grep -q -- "-a never -s danger-full-access" "$MARSPOT_STATE_DIR/helpers/$HSID/run.sh" 2>/dev/null \
  || fail "the helper of a bypass parent does not run in full access: $(cat "$MARSPOT_STATE_DIR"/helpers/"$HSID"/run.sh 2>&1)"
[[ "$(cut -f5 <<<"$HREC")" == bypass ]] || fail "the helper of a bypass parent is not reported as bypass: $HREC"
grep -qF "from-name=\\\"$HNAME\\\" from-mode=\\\"bypass\\\"" "$SB/model-requests.log" \
  || fail "the helper's message does not carry from-mode=bypass"
ok "the helper of a bypass parent runs in full access and is reported, and heard, as bypass"

mcp_send "$(cut -f3 <<<"$RP")" "$HNAME" PEERBUS-TO-HELPER >/dev/null || fail "the parent could not send to $HNAME"
for (( i = 0; i < 60; i++ )); do (( $(seen "$HSID" PEERBUS-TO-HELPER) > 0 )) && break; sleep 0.5; done
(( $(seen "$HSID" PEERBUS-TO-HELPER) > 0 )) || fail "the parent's reply never showed in the helper's pane: $("$SHELL_BIN" --read "$HSID" 2>&1 | tail -20)"
ok "the parent's reply reached the helper's inbox"

# pane $P1's Codex is in the class the helper now shares with its parent
mcp_send "$(cut -f3 <<<"$R1B")" "$HNAME" PEERBUS-STRANGER >/dev/null || fail "pane $P1 could not hand its message to the helper's inbox"
for (( i = 0; i < 60; i++ )); do (( $(seen "$HSID" PEERBUS-STRANGER) > 0 )) && break; sleep 0.5; done
(( $(seen "$HSID" PEERBUS-STRANGER) > 0 )) || fail "a message from another session of the helper's class never showed in its pane"
ok "another session of the helper's class is heard by it"

# Start a second helper through the MCP service while the first one still
# shares its cwd. Read the returned UUID before choosing a challenge.
codex_feed_fresh Codex "Codex 1"
MJSON="$(python3 - "$PEER_BIN" "$P2" "$SB/proj" <<'PYTHON'
import json, subprocess, sys
args = {"agent": "codex", "parent": sys.argv[2], "cwd": sys.argv[3],
        "mode": "-c model_reasoning_effort=high", "task": "Say ready"}
call = {"jsonrpc": "2.0", "id": 1, "method": "tools/call",
        "params": {"name": "HelperStart", "arguments": args}}
with subprocess.Popen([sys.argv[1], "mcp"], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True) as p:
    output, _ = p.communicate(json.dumps(call) + "\n", timeout=65)
result = json.loads(output.splitlines()[0])["result"]
if result.get("isError"):
    sys.exit(result["content"][0]["text"])
print(result["content"][0]["text"])
PYTHON
)" || fail "MCP helper start failed"
MSID="$(helper_field id <<<"$MJSON")"; MNAME="$(helper_field name <<<"$MJSON")"; MTHREAD="$(helper_field thread_id <<<"$MJSON")"
[[ -n "$MTHREAD" && "$MTHREAD" != "$HTHREAD" ]] || fail "missing or repeated MCP launch UUID: $MJSON"
MREC="$(record_of_pane "$MSID")"
[[ "$(cut -f3 <<<"$MREC")" == "$MTHREAD" ]] || fail "MCP launch UUID differs from its inbox: $MREC"
for pair in "$MNAME $MTHREAD" "$HNAME $HTHREAD"; do
  read -r dest uuid <<<"$pair"
  if [[ "$dest" == "$HNAME" ]]; then
    "$PEER_BIN" send --from parity-check "$dest" "Send $HPARENT the text ACK-$uuid" >/dev/null || fail "CLI challenge to $dest failed"
  else
    mcp_send "$(cut -f3 <<<"$RP")" "$dest" "Send $HPARENT the text ACK-$uuid" >/dev/null || fail "MCP challenge to $dest failed"
  fi
  for (( i = 0; i < 60; i++ )); do (( $(seen "$P2" "ACK-$uuid") > 0 )) && break; sleep 0.5; done
  (( $(seen "$P2" "ACK-$uuid") > 0 )) || fail "no reply for $dest thread $uuid"
done
helper stop "$MNAME" >/dev/null || fail "the MCP helper was not stopped"
ok "CLI and MCP launches returned distinct bound inbox UUIDs and both answered"

helper stop "$HNAME" >/dev/null || fail "the helper was not stopped"
HSOCK="$(cut -f4 <<<"$HREC")"
for (( i = 0; i < 40; i++ )); do records | grep -qF "$HSOCK" || break; sleep 0.5; done
records | grep -qF "$HSOCK" && fail "the helper's record stayed after it was stopped"
ok "stopping the helper removed its record"

source "$ROOT/bin/_peerbus_helper_recovery.sh"

send_once "$P2" "/quit"
for (( i = 0; i < 40; i++ )); do record_of_pane "$P2" >/dev/null || break; sleep 0.5; done
record_of_pane "$P2" >/dev/null && fail "the parent's record stayed after it quit"
rm -f "$SB/ready-$P2"
shell_ready "$P2"

# a parent at its shell has no class marspot can read: its helpers ask,
# and a mode that would not is refused before any pane opens
if REFUSED="$(helper start --json --agent codex --parent "$P2" --cwd "$SB/proj" --budget 10 --mode "--yolo" "Say hello" 2>&1)"; then
  fail "a helper above its parent's class was started: $REFUSED"
fi
grep -qF "never runs with more permission than the pane that started it" <<<"$REFUSED" \
  || fail "the refusal does not say why: $REFUSED"
HJSON="$(helper start --json --agent codex --parent "$P2" --cwd "$SB/proj" --budget 10 "Say hello")"
HSID="$(helper_field id <<<"$HJSON")"; HNAME="$(helper_field name <<<"$HJSON")"
[[ -n "$HSID" && "$(helper_field class <<<"$HJSON")" == prompting ]] || fail "the helper of a parent at its shell did not start as prompting: $HJSON"
grep -q -- "-a on-request -s workspace-write" "$MARSPOT_STATE_DIR/helpers/$HSID/run.sh" 2>/dev/null \
  || fail "the helper of a parent at its shell does not ask: $(cat "$MARSPOT_STATE_DIR"/helpers/"$HSID"/run.sh 2>&1)"
for (( i = 0; i < 60; i++ )); do
  HREC="$(records | awk -F'\t' -v n="$HNAME" '$1 == n')"
  [[ -n "$HREC" ]] && break
  sleep 0.5
done
[[ "$(cut -f5 <<<"$HREC")" == prompting ]] || fail "the helper of a parent at its shell is not reported as prompting: $HREC"
helper stop "$HNAME" >/dev/null || fail "the second helper was not stopped"
HSOCK="$(cut -f4 <<<"$HREC")"
for (( i = 0; i < 40; i++ )); do records | grep -qF "$HSOCK" || break; sleep 0.5; done
ok "a helper of a parent whose class is unknown asks and is reported as prompting; one above that is refused"
