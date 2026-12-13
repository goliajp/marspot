# Both panes must keep their own identifiers, body and input targets.
# An explicit resume can show the same Codex conversation on two PTYs;
# that must not make the conversation a destination for automatic mail.
source "$ROOT/bin/_peerbus_senders.sh"

identity_name() {
  python3 - "$REGISTRY" "$1" <<'PY'
import glob, json, os, sys
for p in glob.glob(os.path.join(sys.argv[1], ".marspot-panes-*.json")):
    with open(p) as f:
        data = json.load(f)
    for row in data.get("panes", []) + data.get("noInbox", []):
        if str(row.get("sid")) == sys.argv[2]:
            print(row.get("base", ""), row.get("code", ""), sep="\t")
PY
}
on_screen() {
  local i
  for (( i = 0; i < 80; i++ )); do
    (( $(seen "$1" "$2") > 0 )) && return 0
    sleep 0.25
  done
  return 1
}
wait_gone() {
  local i line
  for (( i = 0; i < 80; i++ )); do
    line="$(record_of_pane "$1")"
    [[ -z "$line" ]] && return 0
    sleep 0.25
  done
  fail "old inbox still belongs to pane $1: $line"
}

return_to_shell() {
  local sid=$1 before now i mark="$SB/ready-$1"
  before="$(grep -acE "pane_agent_tui\.declared.*sid=$sid on=false" "$APPLOG")"
  send_once "$sid" "/quit"
  for (( i = 0; i < 80; i++ )); do
    now="$(grep -acE "pane_agent_tui\.declared.*sid=$sid on=false" "$APPLOG")"
    (( now > before )) && break
    sleep 0.25
  done
  (( now > before )) || fail "pane $sid did not return to its shell"
  rm -f "${mark:?}"
  shell_ready "$sid"
}

shell_ready "$P1"; shell_ready "$P2"
send_once "$P1" "cd $SB/proj && codex"
send_once "$P2" "cd $SB/proj && codex"
r1="$(wait_record "$P1" "" 60)" || fail "the first project pane did not bind"
r2="$(wait_record "$P2" "" 60)" || fail "the second project pane did not bind"
t1="$(cut -f3 <<<"$r1")"
t2="$(cut -f3 <<<"$r2")"
[[ "$t1" != "$t2" ]] || fail "two panes in the same directory have one inbox thread"

send_once "$P1" "IDENTITY-PROJ-ORIGINAL"
send_once "$P2" "IDENTITY-SECOND-IN-PROJ"
on_screen "$P1" IDENTITY-PROJ-ORIGINAL || fail "first pane did not show its own input"
on_screen "$P2" IDENTITY-SECOND-IN-PROJ || fail "second pane did not show its own input"
(( $(seen "$P1" IDENTITY-SECOND-IN-PROJ) == 0 && $(seen "$P2" IDENTITY-PROJ-ORIGINAL) == 0 )) || fail "same-directory panes shared a body"
ok "two panes in the same directory kept separate threads, bodies and inputs"

return_to_shell "$P2"
wait_gone "$P2"
mkdir -p "$SB/other"
send_once "$P2" "cd $SB/other && codex"
other="$(wait_record "$P2" "$t2" 60)" || fail "the other project did not bind"
other_id="$(cut -f3 <<<"$other")"
other_pid="$(cut -f2 <<<"$other")"
other_sock="$(cut -f4 <<<"$other")"
name1="$(identity_name "$P1")"; name2="$(identity_name "$P2")"
[[ "$name1" == proj$'\t'* && "$name2" == other$'\t'* ]] || fail "the panes did not keep their own project labels"
send_once "$P2" IDENTITY-OTHER-ORIGINAL
on_screen "$P2" IDENTITY-OTHER-ORIGINAL || fail "the other project did not show its own input"
(( $(seen "$P1" IDENTITY-OTHER-ORIGINAL) == 0 )) || fail "the other project's input appeared in the first pane"

send_once "$P2" "/resume $t1"
on_screen "$P2" IDENTITY-PROJ-ORIGINAL || fail "the other client never opened the shared Codex conversation"
wait_for "peerbus\.unbound.*SharedThread.*sid=$P1[[:space:]]" 30 || fail "the first client did not suspend routing"
wait_for "peerbus\.unbound.*SharedThread.*sid=$P2[[:space:]]" 30 || fail "the second client did not suspend routing"
wait_gone "$P1"; wait_gone "$P2"
for (( i = 0; i < 80; i++ )); do
  actual1="$(identity_name "$P1")"; actual2="$(identity_name "$P2")"
  [[ "$actual1" == "$name1" && "$actual2" == "$name2" ]] && break
  sleep 0.25
done
[[ "$actual1" == "$name1" && "$actual2" == "$name2" ]] ||
  fail "after the conflict the project labels were [$actual1] [$actual2], expected [$name1] [$name2]"
on_screen "$P1" IDENTITY-PROJ-ORIGINAL || fail "the shared claim replaced the original pane's body"
[[ ! -S "$other_sock" && ! -S "$(cut -f4 <<<"$r1")" ]] || fail "an old inbox still accepts deliveries"
[[ -n "$(hook_refusal proj)" && -n "$(hook_refusal other)" ]] || fail "a paused inbox still resolves as a delivery target"
previous="$MARSPOT_STATE_DIR/plugins/codex/last_bound.tsv"
for (( i = 0; i < 80; i++ )); do
  grep -q "^previous"$'\t'"$P2"$'\t'"$other_id"$'\t' "$previous" && break
  sleep 0.25
done
grep -q "^previous"$'\t'"$P2"$'\t'"$other_id"$'\t' "$previous" || fail "the prior project history was not retained"
! grep -q "^$P2"$'\t' "$previous" || fail "the old thread remained eligible for automatic recovery"
ok "both clients stopped accepting mail, and the former conversation was kept for manual recovery"

pid="$(cat "$MARSPOT_STATE_DIR/shell.pid")"
_dev_is_ours "$pid" || fail "the shell PID belongs to another environment"
mkdir -p "$MARSPOT_STATE_DIR/binaries/pending"
install -m 755 "$SHELL_BIN" "$MARSPOT_STATE_DIR/binaries/pending/marspot-shell"
before="$(grep -ac 'SHELL_SELF_UPDATE' "$APPLOG")"
kill -USR1 "$pid" || fail "could not restart the sandbox shell"
for (( i = 0; i < 150; i++ )); do
  (( $(grep -ac 'SHELL_SELF_UPDATE' "$APPLOG") > before )) && break
  sleep 0.2
done
(( $(grep -ac 'SHELL_SELF_UPDATE' "$APPLOG") > before )) || fail "the sandbox shell did not restart"
for (( i = 0; i < 120; i++ )); do
  a="$(grep -acE "peerbus\.unbound.*SharedThread.*sid=$P1[[:space:]]" "$APPLOG")"
  b="$(grep -acE "peerbus\.unbound.*SharedThread.*sid=$P2[[:space:]]" "$APPLOG")"
  (( a >= 2 && b >= 2 )) && break
  sleep 0.25
done
(( a >= 2 && b >= 2 )) || fail "shell restart did not rediscover both conflicting claims"
wait_gone "$P1"; wait_gone "$P2"
ok "restarting the shell left both claims blocked instead of reviving an inbox"

send_once "$P2" "/resume $other_id"
p1="$(wait_record "$P1" "" 60)" || fail "the original project's inbox did not return"
p2="$(wait_record "$P2" "$t1" 60)" || fail "the other project's inbox did not return"
[[ "$(cut -f3 <<<"$p1")" == "$t1" && "$(cut -f3 <<<"$p2")" == "$other_id" ]] || fail "recovery picked a different thread"
[[ "$(cut -f2 <<<"$p2")" == "$other_pid" ]] || fail "history recovery restarted the client"
send_once "$P2" IDENTITY-OTHER-RECOVERED
on_screen "$P2" IDENTITY-OTHER-RECOVERED || fail "the recovered project did not show its own input"
(( $(seen "$P1" IDENTITY-OTHER-RECOVERED) == 0 )) || fail "the recovered input went to the other pane"
round_trip "$P1" "$p1" IDENTITY-PROJ-MAIL
(( $(seen "$P2" IDENTITY-PROJ-MAIL) == 0 )) || fail "the recovered inbox delivered to both panes"
echo "PASS — shared Codex thread identities blocked routing and separate panes recovered their input and inboxes"
