# Sourced by _peerbus_helper.sh after real delivery through the stand-in inbox.

helper_row() {
  helper list --all --json | python3 -c '
import json, sys
rows = json.load(sys.stdin)["result"]["helpers"]
matches = [row for row in rows if row["id"] == int(sys.argv[1])]
assert len(matches) == 1, matches
print(json.dumps(matches[0]))
' "$1"
}

HOLD_START="$CODEX_STANDIN_FAULT_DIR/hold-start"
touch "$HOLD_START"
HJSON="$(helper start --json --agent codex --parent "$P2" --cwd "$SB/proj" --effort medium "PEERBUS-BINDING-TIMEOUT")" \
  || fail "a launched helper's binding timeout returned a failed start"
HSID="$(helper_field id <<<"$HJSON")"
HNAME="$(helper_field name <<<"$HJSON")"
[[ "$(helper_field state <<<"$HJSON")" == starting && -z "$(helper_field thread_id <<<"$HJSON")" ]] \
  || fail "the helper said it knew the inbox despite the delay: $HJSON"
[[ "$(helper_field startup_warning <<<"$HJSON")" == *"verified inbox"* ]] || fail "no binding timeout in $HJSON"
ROW="$(helper_row "$HSID")" || fail "the launched helper was lost after binding timed out"
[[ "$(helper_field name <<<"$ROW")" == "$HNAME" ]] || fail "the launch and list named different panes: $HJSON $ROW"
rm -f "${HOLD_START:?}"
HREC="$(wait_record "$HSID" "" 30)" || fail "the delayed helper never bound to its original pane"
[[ "$(cut -f1 <<<"$HREC")" == "$HNAME" ]] || fail "the delayed inbox appeared on a different pane: $HREC"
for ((i = 0; i < 80; i++)); do
  ROW="$(helper_row "$HSID")" || fail "the delayed helper disappeared"
  [[ "$(helper_field state <<<"$ROW")" == running ]] && break
  sleep 0.25
done
[[ "$(helper_field state <<<"$ROW")" == running && "$(helper_field thread_id <<<"$ROW")" == "$(cut -f3 <<<"$HREC")" ]] \
  || fail "the original delayed helper never recorded its own task delivery: $ROW"
helper stop "$HSID" >/dev/null || fail "the delayed helper could not be stopped by its returned id"
ok "a binding timeout returns the original helper id and pane, and that pane receives its task"

HOLD_TASK="$CODEX_STANDIN_FAULT_DIR/hold-first-task"
touch "$HOLD_TASK"
HJSON="$(helper start --json --agent codex --parent "$P2" --cwd "$SB/proj" --effort medium "PEERBUS-FIRST-TASK-RECEIPT")" \
  || fail "the helper lost its start response with the queue acknowledgement"
HSID="$(helper_field id <<<"$HJSON")"
HTHREAD="$(helper_field thread_id <<<"$HJSON")"
CLIENT="marspot-helper-$HSID-$HTHREAD"
[[ -n "$HTHREAD" && "$(helper_field state <<<"$HJSON")" == starting ]] || fail "the helper said it got an acknowledgement: $HJSON"
[[ "$(cat "$CODEX_STANDIN_FAULT_DIR/accepted")" == "$CLIENT" ]] || fail "the stand-in did not queue this dispatch exactly once"

(
  source "$ROOT/bin/_sandbox-panes.sh"
  updates="$(count "$MARSPOT_STATE_DIR" SHELL_SELF_UPDATE)"
  acks="$(count "$MARSPOT_STATE_DIR" HELLO_ACK)"
  mkdir -p "$MARSPOT_STATE_DIR/binaries/pending" &&
    install -m 755 "$SHELL_BIN" "$MARSPOT_STATE_DIR/binaries/pending/marspot-shell" &&
    kill -USR1 "$(dev_shell_pid)" &&
    wait_count "$MARSPOT_STATE_DIR" SHELL_SELF_UPDATE "$updates" 30 &&
    wait_count "$MARSPOT_STATE_DIR" HELLO_ACK "$acks" 30
) || fail "the shell did not restart and reattach to the core"
ROW="$(helper_row "$HSID")" || fail "the helper was dropped after the restart"
[[ "$(helper_field task_delivery <<<"$ROW")" == unknown ]] || fail "the restarted shell invented a receipt: $ROW"

# Run a turn with the original client id in the parent's thread, while the
# original helper still has its first task in the application server queue.
OTHER="$(cut -f3 <<<"$RP")"
PYTHONPATH="$ROOT/bin/codex-standin" python3 - "$HOME/.codex/app-server-control/app-server-control.sock" "$OTHER" "$CLIENT" <<'PY' \
  || fail "could not submit the unrelated receipt"
import sys
import wsrpc

path, other, client = sys.argv[1:]
w = wsrpc.Client(path, "helper-receipt-probe", timeout=10)
answer = w.call("thread/queue/add", {"threadId": other, "clientUserMessageId": client,
                                    "input": [{"type": "text", "text": "PEERBUS-WRONG-THREAD-RECEIPT"}]})
assert answer["result"]["queuedSubmission"]["clientUserMessageId"] == client, answer
PY
for ((i = 0; i < 60; i++)); do
  (( $(seen "$P2" PEERBUS-WRONG-THREAD-RECEIPT) > 0 )) && break
  sleep 0.25
done
(( $(seen "$P2" PEERBUS-WRONG-THREAD-RECEIPT) > 0 )) || fail "the unrelated receipt never ran"
ROW="$(helper_row "$HSID")" || fail "the helper disappeared after the wrong-thread receipt"
[[ "$(helper_field task_delivery <<<"$ROW")" == unknown ]] || fail "a receipt on another thread counted: $ROW"
[[ "$(cat "$CODEX_STANDIN_FAULT_DIR/accepted")" == "$CLIENT" ]] || fail "the first task was requeued after restart"

rm -f "${HOLD_TASK:?}"
for ((i = 0; i < 80; i++)); do
  ROW="$(helper_row "$HSID")" || fail "the helper disappeared before proving delivery"
  [[ "$(helper_field state <<<"$ROW")" == running ]] && break
  sleep 0.25
done
[[ "$(helper_field state <<<"$ROW")" == running && "$(helper_field thread_id <<<"$ROW")" == "$HTHREAD" ]] \
  || fail "the original thread did not confirm its first task: $ROW"
EVENTS="$MARSPOT_STATE_DIR/helpers/events.log"
[[ "$(awk -F '\t' -v sid="$HSID" '$3 == sid && $4 == "task_delivered" {count++} END {print count+0}' "$EVENTS")" == 1 ]] \
  || fail "expected one task-delivered event for helper $HSID"
[[ "$(cat "$CODEX_STANDIN_FAULT_DIR/accepted")" == "$CLIENT" ]] || fail "the first task was submitted again"
helper stop "$HSID" >/dev/null || fail "the recovered helper could not be stopped by id"
ok "after a lost enqueue acknowledgement and shell restart, only the original thread confirms the one dispatch"
