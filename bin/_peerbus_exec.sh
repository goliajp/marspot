# Sourced by test-peerbus.sh, with a Codex bound in pane $P1 (record
# line $R1B).  The shell replaces its own image (a self-update) while
# Claude-shaped senders write to that Codex's inbox: before the exec,
# while it runs, and right after.  Every message is answered, the inbox
# keeps its path and its relay, and the pane's own address (served by
# the message process) reaches the same Codex.

EXEC_TREE="$MARSPOT_STATE_DIR/binaries"
EXEC_SOCK="$(cut -f4 <<<"$R1B")"
EXEC_RELAY="$(python3 - "$REGISTRY" "$EXEC_SOCK" <<'PY'
import glob, json, os, sys
for p in glob.glob(os.path.join(sys.argv[1], "*.json")):
    r = json.load(open(p))
    if r.get("messagingSocketPath") == sys.argv[2]:
        print(r["pid"])
PY
)"
[[ -n "$EXEC_RELAY" ]] || fail "no record names pane $P1's inbox $EXEC_SOCK"
EXEC_SHELL="$(cat "$MARSPOT_STATE_DIR/shell.pid")"
_dev_is_ours "$EXEC_SHELL" || fail "shell.pid does not name this sandbox's shell: $EXEC_SHELL"
grep -aq 'peerbus.inbox.relay' "$APPLOG" || fail "the inbox was not opened through the message process"

mkdir -p "$EXEC_TREE/pending"
install -m 755 "$SHELL_BIN" "$EXEC_TREE/pending/marspot-shell"
before="$(grep -ac 'SHELL_SELF_UPDATE' "$APPLOG")"
EXEC_PIDS=()
exec_send() { # tag
  python3 "$ROOT/bin/_peerbus_claude_side.py" "$EXEC_SOCK" 150 PEERBUS-E2E-REPLY "$1" >"$SB/exec-$1.out" 2>&1 &
  EXEC_PIDS+=("$!")
}
exec_send PEERBUS-EXEC-0
kill -USR1 "$EXEC_SHELL" || fail "SIGUSR1 to the shell failed"
for n in 1 2 3 4 5; do
  sleep 0.4
  exec_send "PEERBUS-EXEC-$n"
done
for (( i = 0; i < 150; i++ )); do
  (( $(grep -ac 'SHELL_SELF_UPDATE' "$APPLOG") > before )) && break
  sleep 0.2
done
(( $(grep -ac 'SHELL_SELF_UPDATE' "$APPLOG") > before )) || fail "the shell never replaced its image"
kill -0 "$EXEC_SHELL" 2>/dev/null || fail "the shell is gone after its exec"
exec_send PEERBUS-EXEC-6
for i in "${!EXEC_PIDS[@]}"; do
  wait "${EXEC_PIDS[$i]}" || fail "PEERBUS-EXEC-$i got no answer across the exec: $(cat "$SB/exec-PEERBUS-EXEC-$i.out")"
done
ok "seven messages sent before, during and after the shell's exec were all answered"

wait_for 'peerbus.inbox.relay.*adopted=true' 30 || fail "the new image did not take the inbox back"
R1C="$(record_of_pane "$P1")" || fail "pane $P1 has no record after the exec"
[[ "$(cut -f4 <<<"$R1C")" == "$EXEC_SOCK" ]] || fail "the inbox moved across the exec: $EXEC_SOCK → $(cut -f4 <<<"$R1C")"
[[ -e "$REGISTRY/$EXEC_RELAY.json" ]] || fail "the inbox's relay $EXEC_RELAY is not the one on record after the exec"
ok "the inbox kept its path $EXEC_SOCK and its relay across the exec"

EXEC_ADDR="$(python3 - "$REGISTRY" "$P1" <<'PY'
import glob, json, os, sys
for p in glob.glob(os.path.join(sys.argv[1], ".marspot-panes-*.json")):
    for row in json.load(open(p)).get("panes", []):
        if str(row.get("sid")) == sys.argv[2] and row.get("address"):
            print(row["address"])
PY
)"
[[ -S "$EXEC_ADDR" ]] || fail "pane $P1's address is not served: '${EXEC_ADDR}'"
env -u PEERBUS_REGISTRY python3 "$ROOT/bin/_peerbus_claude_side.py" "$EXEC_ADDR" 90 PEERBUS-E2E-REPLY PEERBUS-EXEC-ADDR >"$SB/exec-addr.out" 2>&1 \
  || fail "a message to pane $P1's address got no answer: $(cat "$SB/exec-addr.out")"
ok "a message to pane $P1's own address $EXEC_ADDR reached its Codex and was answered"
