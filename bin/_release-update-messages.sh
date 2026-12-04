# shellcheck shell=bash
# bin/_release-update-messages.sh — messages between two panes across the
# update, for bin/test-release-update.sh with WINDOWS > 1; sourced by its
# runner-side script, which defines TOOLS, REMOTE, FRESH, APP, LOG, STATE,
# check, wait_for and run_note.
#
# One pane runs a Codex (the stand-in; no real agent CLI on a runner), the
# other sends to it by its pane name, one numbered message every two
# seconds from before the swap until well after it, with the marspot-peer
# the app bundle has.  A message that was said to be sent has to arrive.

ROOT="$TOOLS"
MSG="$REMOTE/msg"
# where sessions and panes are listed; there before the app starts, as on
# a machine Claude Code has run on
mkdir -p "$FRESH/.claude/sessions"
# shellcheck source=bin/_codex-standin.sh
source "$TOOLS/bin/_codex-standin.sh"

shell_cli() { env -i HOME="$FRESH" PATH=/usr/bin:/bin MARSPOT_NO_REDIRECT=1 "$APP/Contents/MacOS/marspot-shell" "$@"; }
# typed only once the pane's shell reads
shell_reads() {
  local i
  for i in 1 2 3 4 5 6 7 8 9 10; do
    shell_cli --send "$1" "echo reading > $MSG/ready-$1" >/dev/null 2>&1 || true
    wait_for 3 test -f "$MSG/ready-$1" && return 0
  done
  return 1
}
send_out() { env -i HOME="$FRESH" PATH=/usr/bin:/bin "$APP/Contents/MacOS/marspot-peer" send --from relupd proj "$1"; }
arrived() { grep -q "$1" "$MSG/model-requests.log" 2>/dev/null; }
first_arrives() { send_out RELUPD-FIRST >"$MSG/first" 2>&1; sleep 1; arrived RELUPD-FIRST; }

messages_why() {
  sed 's/^/  sender: /' "$MSG/first"
  shell_cli --panes 2>&1 | sed 's/^/  panes: /'
  shell_cli --read "$1" 2>&1 | grep . | tail -12 | sed 's/^/  codex: /'
  grep -iE 'peerbus|codex' "$LOG" | tail -12 | cut -c1-240 | sed 's/^/  log: /'
  ls -la "$FRESH/.claude/sessions" 2>&1 | sed 's/^/  registry: /'
}

messages_begin() {
  local py p1 p2 daemon
  mkdir -p "$MSG" "$FRESH/proj" "$FRESH/.codex"
  PATH="/opt/homebrew/bin:$PATH" codex_standin_build "$MSG/bin/codex" || return 1
  python3 "$TOOLS/bin/_peerbus_mock_model.py" "$MSG/port" "$MSG/model-requests.log" >"$MSG/mock.log" 2>&1 &
  py=$!
  run_note "$py" Python
  wait_for 10 test -s "$MSG/port" || return 1
  cat > "$FRESH/.codex/config.toml" <<TOML
model = "mock-model"
model_provider = "mock"
approval_policy = "never"
sandbox_mode = "danger-full-access"
check_for_update_on_startup = false

[model_providers.mock]
name = "mock"
base_url = "http://127.0.0.1:$(cat "$MSG/port")/v1"
wire_api = "responses"

[projects."$FRESH/proj"]
trust_level = "trusted"

[tui]
screen_reader_detection_done = true
terminal_title = ["activity", "thread-name", "project-name", "thread-id"]
TOML
  read -r p1 p2 _ <<<"$(shell_cli --panes 2>/dev/null | awk 'NR>1 {print $1}' | sort -n | tr '\n' ' ')"
  [ -n "${p2:-}" ] || return 1
  shell_reads "$p1" && shell_reads "$p2" || return 1
  shell_cli --send "$p1" "cd $FRESH/proj && CODEX_STANDIN_VERSION=0.171.0 $MSG/bin/codex" >/dev/null || return 1
  wait_for 60 first_arrives || { messages_why "$p1"; return 1; }
  daemon="$(codex_standin_daemons "$FRESH/.codex" "$REMOTE")"
  [ -z "$daemon" ] || run_note "$daemon" "$(basename "$(ps -o comm= -p "$daemon")")"
  cat > "$MSG/sender.sh" <<SH
#!/bin/bash
for i in \$(seq 100 $(( 100 + MESSAGES - 1 ))); do
  at=\$(date +%s)
  out=\$("$APP/Contents/MacOS/marspot-peer" send --from relupd proj "RELUPD-\$i" 2>&1); rc=\$?
  printf '%s\t%s\t%s\t%s\n' "\$i" "\$at" "\$rc" "\$(printf %s "\$out" | tr '\n\t' '  ')" >> "$MSG/sent.tsv"
  sleep 2.5
done
touch "$MSG/sender.done"
SH
  shell_cli --send "$p2" "bash $MSG/sender.sh" >/dev/null && wait_for 10 test -s "$MSG/sent.tsv"
}

# the sender stays under the recipient's cap, so a refusal for the rate
# means something sent a message more than once
rate_clean() { ! grep -rhF '"ev":"failed"' "$STATE/peerbus" --include='*.log' 2>/dev/null | grep -qF 'messages a minute'; }
accepted() { awk -F'\t' '$3 == 0 {print $1}' "$MSG/sent.tsv"; }
all_arrived() { local i; for i in $(accepted); do arrived "RELUPD-$i" || return 1; done; }
# the last messages, sent long after the swap, were taken
taken_at_the_end() { [ "$(tail -3 "$MSG/sent.tsv" | awk -F'\t' '$3 == 0' | wc -l)" -eq 3 ]; }

# what the runner knows of lost messages, printed into the run's output
# before the cleanup removes it: when each message was sent, which ones
# the model saw, each lost one's events in the message record, and the
# shell's peerbus lines around the swap
messages_lost() {
  local swap=$1 i body id from to sock; shift
  echo "  sent: number, seconds from the swap, rc, what marspot-peer said"
  awk -F'\t' -v s="$swap" '{printf "    %s %+d %s %s\n", $1, $2 - s, $3, substr($4, 1, 160)}' "$MSG/sent.tsv"
  echo "  seen by the model, in the order of its requests:"
  grep -o 'RELUPD-[0-9A-Z]*' "$MSG/model-requests.log" 2>/dev/null | awk '!seen[$0]++' | tr '\n' ' ' | fold -w 160 | sed 's/^/    /'
  echo
  for i in "$@"; do
    body=$(grep -rlE "RELUPD-$i([^0-9]|$)" "$STATE/peerbus" 2>/dev/null | grep /bodies/ | head -1)
    id=${body##*/}
    echo "  RELUPD-$i in the message record: ${id:-no body}"
    [ -z "$id" ] || grep -rhF "$id" "$STATE/peerbus" --include='*.log' 2>/dev/null | head -40 | cut -c1-400 | sed 's/^/    /'
  done
  # the message process's open list, asked while it still runs
  sock=$(find "$STATE/peerbus" -name ctl.sock -path '*/mail/*' 2>/dev/null | head -1)
  echo "  the message process's open messages (${sock:-no control socket}):"
  [ -z "$sock" ] || /usr/bin/python3 -c '
import socket, sys
s = socket.socket(socket.AF_UNIX); s.settimeout(5); s.connect(sys.argv[1])
s.sendall(b"{\"op\":\"open\"}\n"); b = b""
while not b.endswith(b"\n"):
    c = s.recv(65536)
    if not c: break
    b += c
print(b.decode(errors="replace").strip())' "$sock" 2>&1 | cut -c1-2000 | sed 's/^/    /'
  echo "  the shell's read-back lines for Codex panes:"
  grep -E 'peerbus\.mail\.(reconcile|read_back)' "$LOG" | head -60 | cut -c1-300 | sed 's/^/    /'
  from=$(date -u -r $(( swap - 20 )) +%Y-%m-%dT%H:%M:%S)
  to=$(date -u -r $(( swap + 20 )) +%Y-%m-%dT%H:%M:%S)
  echo "  peerbus, codex and message process lines from 20 s before the swap to 20 s after:"
  grep -iE 'peerbus|codex|[[:space:]]mail[[:space:]]' "$LOG" | awk -v a="$from" -v b="$to" 'substr($1, 1, 19) >= a && substr($1, 1, 19) <= b' | head -200 | cut -c1-300 | sed 's/^/    /'
}

messages_end() {
  local swap i lost=""
  check "the sender in the second pane ran to its end" wait_for $(( MESSAGES * 4 )) test -f "$MSG/sender.done"
  wait_for 60 all_arrived
  swap=$(grep $'\tSHELL_SELF_UPDATE\t' "$LOG" | tail -1 | cut -c1-19)
  swap=$(date -j -u -f %Y-%m-%dT%H:%M:%S "$swap" +%s)
  for i in $(accepted); do arrived "RELUPD-$i" || lost="$lost $i"; done
  echo "==> messages between two panes, one every 2.5 s across the update"
  awk -F'\t' -v s="$swap" '
    $3 == 0 {n++; if ($2 >= s && !first) first = $2 - s + 1}
    $3 != 0 {r++; if (!from) from = $2 - s; to = $2 - s}
    END {printf "  %d sent, %d accepted, %d refused\n", NR, n, r
         if (r) printf "  refused from %+d s to %+d s of the swap\n", from, to
         if (first) printf "  first accepted after the swap: within %d s of it\n", first}' "$MSG/sent.tsv"
  awk -F'\t' '$3 != 0 {print "  refused: " substr($4, 1, 200)}' "$MSG/sent.tsv" | sort | uniq -c
  [ -z "$lost" ] || { echo "  accepted but never arrived:$lost"; messages_lost "$swap" $lost; }
  check "every message that was accepted arrived" test -z "$lost"
  check "no message was turned away by the recipient's rate limit" rate_clean
  check "messages go through after the update" taken_at_the_end
}
