#!/usr/bin/env bash
#
# The shared allocation moves a codex pane off a refused account by
# itself, end to end: two account homes laid out as marspot lays them
# out (sessions and thread-writer-locks shared), a codex pane on P1, and
# a feed in which P1 has exhausted its week and P2 has room. The default
# first simulates the move. A structured root-turn refusal makes it live.
# Afterwards:
#   - it runs the same thread, now loaded in P2's daemon and bound again;
#   - P1's daemon has released the thread and has no mail queued for it;
#   - the goal set on the thread in P1's home is set in P2's (a goal
#     stays with the home's daemon and would be lost otherwise);
#   - the session is told to go on, through its inbox.
#
# Real agent CLIs never run on a runner: the codex is the stand-in in
# bin/codex-standin, its turns run against `_peerbus_mock_model.py`.
# Sandbox-only: MARSPOT_STATE_DIR and HOME are redirected.  Opens a
# window: run it through bin/test-e2e-remote.sh.
set -uo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
source "$ROOT/bin/_dev-sandbox.sh"
source "$ROOT/bin/_codex-standin.sh"
source "$ROOT/bin/_e2e-standin-login.sh"

# short: codex puts unix sockets under its home
SB="$(dev_tmp marspot-cxa)"
RUNLOG=$SB/run.log
APPLOG="$MARSPOT_STATE_DIR/logs/marspot.log"
SHELL_BIN="$ROOT/target/release/marspot-shell"
CORE_BIN="$ROOT/target/release/marspot-core"
SESSION_BIN="$ROOT/target/release/marspot-session"
PEER_BIN="$ROOT/target/release/marspot-peer"
GOAL="AUTO-SWITCH-GOAL keep the parser green"
GO_ON="AUTO-SWITCH-GO-ON carry on"
REFUSAL="AUTO-SWITCH-REFUSE finish the parser"

fail() {
  echo "FAIL: $*"
  echo "  --- shell lines about the switch:"
  grep -aE 'codex\.auto_switch|codex\.alloc\.plan|switch\.|peerbus\.(bind|move)' "$APPLOG" 2>/dev/null | tail -40 | cut -c1-260 | sed 's/^/    /'
  [[ -n "${P:-}" ]] && { echo "  --- pane $P:"; "$SHELL_BIN" --read "$P" 2>&1 | tail -15 | sed 's/^/    /'; }
  exit 1
}
ok() { echo "  ✓ $1"; }

# pid of a process this test started, from a codex pid file, only when
# its command line is under this test's home
codex_pid_from() {
  local p
  p="$(sed -n 's/^{"pid":\([0-9]*\).*/\1/p' "$1" 2>/dev/null)"
  [[ -n "$p" ]] && ps -ww -o command= -p "$p" 2>/dev/null | grep -qF "$SB/" && echo "$p"
}

cleanup() {
  local rc=$?
  dev_kill_shell_core
  # by recorded pids, never by name: `codex` and `python3` are running
  # for other people on this machine
  local f p n
  for n in 1 2; do
    for f in "$SB/home/.codex-profile-$n/app-server-daemon/daemon.pid" "$SB/home/.codex-profile-$n/app-server-daemon/daemon-updater.pid"; do
      p="$(codex_pid_from "$f")"
      [[ -n "$p" ]] && kill "$p" 2>/dev/null
    done
  done
  [[ -f "$SB/mock.pid" ]] && kill "$(cat "$SB/mock.pid")" 2>/dev/null
  (( rc != 0 )) || rm -rf "${SB:?}"
}
trap cleanup EXIT

wait_for() { # regex, seconds
  local re="$1" secs="$2" i
  for (( i = 0; i < secs * 5; i++ )); do
    grep -aqE "$re" "$APPLOG" 2>/dev/null && return 0
    sleep 0.2
  done
  return 1
}

if [[ ! -x "$SHELL_BIN" || ! -x "$CORE_BIN" || ! -x "$SESSION_BIN" || ! -x "$PEER_BIN" ]]; then
  echo "==> building release binaries"
  ( cd "$ROOT" && cargo build --release \
      --bin marspot-shell --bin marspot-core --bin marspot-session 2>&1 | tail -3 \
    && cargo build --release -p marspot-peer 2>&1 | tail -3 )
fi

# ── this test's own HOME: two account homes sharing sessions and locks ─
rm -rf "$SB"; mkdir -p "$SB/bin" "$SB/proj"
cp "$PEER_BIN" "$SB/bin/marspot-peer"
python3 "$ROOT/bin/_peerbus_mock_model.py" "$SB/port" "$SB/model-requests.log" > "$SB/mock.log" 2>&1 &
echo $! > "$SB/mock.pid"
for (( i = 0; i < 50; i++ )); do [[ -s "$SB/port" ]] && break; sleep 0.1; done
[[ -s "$SB/port" ]] || { echo "the model stand-in did not start"; cat "$SB/mock.log"; exit 1; }

export HOME="$SB/home"
SHARED="$HOME/.codex-shared"
mkdir -p "$SHARED/sessions" "$SHARED/thread-writer-locks"
for n in 1 2; do
  H="$HOME/.codex-profile-$n"
  mkdir -p "$H"
  standin_login codex "$H" || fail "P$n did not register its sandbox login"
  ln -s "$SHARED/sessions" "$H/sessions"
  ln -s "$SHARED/thread-writer-locks" "$H/thread-writer-locks"
  cat > "$H/config.toml" <<EOF
model = "mock-model"
model_provider = "mock"
approval_policy = "never"
sandbox_mode = "danger-full-access"
check_for_update_on_startup = false
marspot_test_usage_refusal = "$REFUSAL"

[model_providers.mock]
name = "mock"
base_url = "http://127.0.0.1:$(cat "$SB/port")/v1"
wire_api = "responses"

[projects."$SB/proj"]
trust_level = "trusted"

[tui]
screen_reader_detection_done = true
terminal_title = ["activity", "thread-name", "project-name", "thread-id"]
EOF
done
ln -sfn "$HOME/.codex-profile-1" "$HOME/.codex"
H1="$HOME/.codex-profile-1"; H2="$HOME/.codex-profile-2"
codex_standin_build "$SB/codex/bin/codex" || exit 1
export PATH="$SB/codex/bin:$SB/bin:$PATH"

# JSON-RPC over the WebSocket on a home's app-server control socket
cat >"$SB/ws.py" <<'PY'
import base64, json, os, socket, struct, sys
class Ws:
    def __init__(self, path):
        # from inside the directory: the full path can pass the 104 bytes sun_path holds
        real = os.path.realpath(path); os.chdir(os.path.dirname(real))
        self.s = socket.socket(socket.AF_UNIX); self.s.connect(os.path.basename(real)); self.s.settimeout(30)
        self.s.sendall(b"GET / HTTP/1.1\r\nHost: localhost\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n"
                       b"Sec-WebSocket-Key: " + base64.b64encode(os.urandom(16)) + b"\r\nSec-WebSocket-Version: 13\r\n\r\n")
        self.buf = b""
        while b"\r\n\r\n" not in self.buf: self.buf += self.s.recv(4096)
        head, self.buf = self.buf.split(b"\r\n\r\n", 1); assert head.startswith(b"HTTP/1.1 101"), head
        self.n = 0
    def need(self, k):
        while len(self.buf) < k: self.buf += self.s.recv(65536)
        out, self.buf = self.buf[:k], self.buf[k:]; return out
    def recv(self):
        b0, b1 = self.need(2); k = b1 & 0x7F
        if k == 126: k = struct.unpack(">H", self.need(2))[0]
        elif k == 127: k = struct.unpack(">Q", self.need(8))[0]
        return json.loads(self.need(k))
    def send(self, obj):
        p = json.dumps(obj).encode(); m = os.urandom(4); k = len(p)
        h = bytes([0x81]) + (bytes([0x80 | k]) if k < 126 else bytes([0xFE]) + struct.pack(">H", k))
        self.s.sendall(h + m + bytes(c ^ m[i % 4] for i, c in enumerate(p)))
    def call(self, method, params):
        self.n += 1; self.send({"jsonrpc": "2.0", "id": self.n, "method": method, "params": params})
        while True:
            r = self.recv()
            if r.get("id") == self.n and "method" not in r: return r
w = Ws(sys.argv[1])
w.call("initialize", {"clientInfo": {"name": "auto-switch-probe", "version": "0"}, "capabilities": {"experimentalApi": True}})
w.send({"jsonrpc": "2.0", "method": "initialized"})
print(json.dumps(w.call(sys.argv[2], json.loads(sys.argv[3]))))
PY
rpc() { # home, method, params
  /usr/bin/timeout 40 python3 -I "$SB/ws.py" "$1/app-server-control/app-server-control.sock" "$2" "$3"
}
field() { # json on stdin, python expression over `r`
  python3 -I -c "import json, sys; r = json.load(sys.stdin); print($1)"
}

echo "==> launching"
dev_kill_shell_core
rm -rf "$MARSPOT_STATE_DIR"; mkdir -p "$MARSPOT_STATE_DIR/logs"
# Leave allocation unset so this exercises the default policy.
MARSPOT_SESSION_BIN="$SESSION_BIN" MARSPOT_CORE_BIN="$CORE_BIN" MARSPOT_CC_RESUME_WORD="$GO_ON" \
  nohup "$SHELL_BIN" >>"$RUNLOG" 2>&1 < /dev/null & dev_record_pid $!
disown

wait_for 'L3_SPAWNED' 90 || fail "no pane session was ever spawned"
P=""
for (( i = 0; i < 150; i++ )); do
  P="$("$SHELL_BIN" --panes 2>/dev/null | awk 'NR>1 {print $1; exit}')"
  [[ -n "$P" ]] && break
  sleep 0.4
done
[[ -n "$P" ]] || fail "no pane came up"
echo "==> pane $P"

# typed only once the pane's shell is reading; see
# test-codex-profile-switch.sh for why a retried command is poison
READY="$SB/ready"
for (( attempt = 1; attempt <= 10; attempt++ )); do
  "$SHELL_BIN" --send "$P" "echo reading > $READY" >/dev/null 2>&1 || continue
  for (( i = 0; i < 15; i++ )); do [[ -f "$READY" ]] && break 2; sleep 0.2; done
done
[[ -f "$READY" ]] || fail "the pane's shell never ran anything typed into it"
send_once() { # text: retried only while refused, which queues nothing
  local i
  for (( i = 0; i < 40; i++ )); do
    "$SHELL_BIN" --send "$P" "$1" >/dev/null 2>&1 && return 0
    sleep 0.5
  done
  fail "--send to pane $P was refused 40 times"
}
seen() { "$SHELL_BIN" --read "$P" -n 200 2>/dev/null | grep -cF "$1"; }

send_once "cd $SB/proj && CODEX_HOME=$H1 codex"
wait_for "peerbus\.bind.*sid=$P[[:space:]]" 60 || fail "the pane's codex never bound to a thread"
T="$(grep -aE "peerbus\.bind.*sid=$P[[:space:]]" "$APPLOG" | head -1 | grep -oE 'thread=[0-9a-f-]{36}' | cut -d= -f2)"
[[ -n "$T" ]] || fail "no thread in the bind line"
ok "the pane runs codex on P1, bound to thread $T"

# a turn, so the thread is on disk and can be resumed in another home
send_once "AUTO-SWITCH-MARK quote the words You've hit your usage limit"
# the pasted draft shows the mark too, until enter clears it; only once the
# model has the turn is the draft gone, so a sighting after that is the transcript
for (( i = 0; i < 60; i++ )); do grep -qF AUTO-SWITCH-MARK "$SB/model-requests.log" 2>/dev/null && break; sleep 0.5; done
grep -qF AUTO-SWITCH-MARK "$SB/model-requests.log" || fail "the prompt never reached the model"
shown=0
for (( i = 0; i < 60; i++ )); do (( $(seen AUTO-SWITCH-MARK) > 0 )) && { shown=1; break; }; sleep 0.5; done
(( shown )) || fail "the prompt never showed"
out="$(rpc "$H1" thread/goal/set "{\"threadId\":\"$T\",\"objective\":\"$GOAL\"}")" || fail "no goal set in P1's home: $out"
got="$(rpc "$H1" thread/goal/get "{\"threadId\":\"$T\"}" | field 'r["result"]["goal"]["objective"]')"
[[ "$got" == "$GOAL" ]] || fail "P1's home reads the goal as $got"
ok "the thread ran a turn and has a goal in P1's home"
# the codex was started by hand, and stays where it was until a turn
# typed into it ended: here its first one, which the shell does not hear
wait_for "svc\.switch\.person.*sid=$P col=P1 on=1 why=started_by_hand" 20 || fail "the codex was not taken as started by hand"
wait_for "svc\.switch\.person.*sid=$P col=P1 on=0 why=turn_done" 20 || fail "the end of the first turn did not end the hold of the start by hand"
ok "the start by hand held the pane until its first turn ended"

# only now the feed: before the turn there was no rollout to resume
mkdir -p "$MARSPOT_STATE_DIR/usage"
NOW="$(date +%s)"
GEN="$(date -u +%Y-%m-%dT%H:%M:%S+00:00)"
row() { # n, status, used, optional simulated credit balance
  printf '{"name":"Codex %s","email":"cx%s@example.invalid","status":"%s","utilization_5h":null,"utilization_7d":%s,"reset_5h":null,"reset_7d":%s,"model_limits":[],"credits":{"enabled":true,"balance":%s,"spend":"auto"}}' \
    "$1" "$1" "$2" "$3" "$(( NOW + 40 * 3600 ))" "${4:-0}"
}
printf '{"generated_at":"%s","accounts":[%s,%s]}\n' "$GEN" "$(row 1 rejected 1.0)" "$(row 2 allowed 0.2)" \
  > "$MARSPOT_STATE_DIR/usage/codex-usage.json"
ok "the feed says P1 refuses and P2 has room"

wait_for "codex\.auto_switch.*sid=$P from=P1 to=P2 .*mode=dryrun .*decision=switch" 120 \
  || fail "the forecast was not simulated"
if grep -aqE "switch\.start.*pane $P:" "$APPLOG"; then
  fail "the exhausted feed or a quoted refusal started a switch"
fi
ok "a forecast and a quoted screen message did not move the pane"

send_once "$REFUSAL"
wait_for "codex\.alloc\.refused.*sid=$P P1 .*how=(turn|peerbus)" 30 || fail "the root turn refusal was not seen"
echo "==> waiting for the confirmed refusal to move the pane"
wait_for "codex\.auto_switch.*sid=$P from=P1 to=P2 .*mode=live .*decision=switch" 180 \
  || fail "the allocation never switched the pane"
ok "the allocation's move went through the switch: $(grep -aE "codex\.auto_switch.*sid=$P " "$APPLOG" | tail -1 | grep -oE 'to=P2.*')"
wait_for "switch\.start.*pane $P: thread $T .*codex-profile-1 → .*codex-profile-2" 30 \
  || fail "the switch did not start from P1's home to P2's on thread $T"
binds() { grep -acE "peerbus\.bind.*sid=$P[[:space:]].*thread=$T" "$APPLOG"; }
for (( i = 0; i < 240; i++ )); do (( $(binds) >= 2 )) && break; sleep 0.5; done
(( $(binds) >= 2 )) || fail "the pane did not come back on thread $T"
ok "the pane came back on the same thread $T"

loaded() { rpc "$1" thread/loaded/list '{}' | field "'$T' in r['result']['data']"; }
[[ "$(loaded "$H2")" == True ]] || fail "P2's daemon does not have thread $T loaded"
[[ "$(loaded "$H1")" == False ]] || fail "P1's daemon still has thread $T loaded"
if [[ -f "$H1/queue_1.sqlite" ]]; then
  q="$(/usr/bin/sqlite3 -readonly "$H1/queue_1.sqlite" "select count(*) from queued_items where thread_id = '$T';")"
  [[ "$q" == 0 ]] || fail "P1's home holds $q queued items for thread $T"
fi
ok "the thread is loaded in P2's home, and P1's has neither it nor mail queued for it"

wait_for "peerbus\.move\.goal_set.*sid=$P([[:space:]]|$)" 60 || fail "the goal was not set in P2's home"
got="$(rpc "$H2" thread/goal/get "{\"threadId\":\"$T\"}" | field 'r["result"]["goal"]["objective"]')"
[[ "$got" == "$GOAL" ]] || fail "P2's home reads the goal as $got"
ok "P2's home has the same goal"

wait_for "peerbus\.move\.go_on.*sid=$P([[:space:]]|$)" 60 || fail "the session was not told to go on"
for (( i = 0; i < 60; i++ )); do grep -qF AUTO-SWITCH-GO-ON "$SB/model-requests.log" 2>/dev/null && break; sleep 0.5; done
grep -qF AUTO-SWITCH-GO-ON "$SB/model-requests.log" || fail "the go-on never reached the session's next turn"
ok "the session was told to go on through its inbox, and ran a turn on it"

GEN="$(date -u +%Y-%m-%dT%H:%M:%S+00:00)"
printf '{"generated_at":"%s","accounts":[%s,%s]}\n' "$GEN" "$(row 1 rejected 1.0)" "$(row 2 rejected 1.0 12)" \
  > "$MARSPOT_STATE_DIR/usage/codex-usage.json"
start_helper() { "$PEER_BIN" helper start --json --agent codex --parent "$P" --cwd "$SB/proj" --effort medium "Say HELPER-CREDIT-FALLBACK"; }
# the line 0.25.0 wrote by itself is no choice
echo 'sched.credits = last' >> "$MARSPOT_STATE_DIR/settings.toml"
sleep 3
if HELPER="$(start_helper 2>&1)"; then fail "a helper went on paid credits nobody chose: $HELPER"; fi
[[ "$HELPER" == *"Codex paid credits"* ]] || fail "the refusal does not name the setting: $HELPER"
ok "no helper starts on paid credits nobody chose: $HELPER"
echo 'sched.credits = last-chosen' >> "$MARSPOT_STATE_DIR/settings.toml"
sleep 3
HELPER="$(start_helper)" \
  || fail "the helper could not use the stand-in credit balance: $HELPER"
read -r helper_sid helper_thread < <(python3 -c '
import json, sys
row = json.load(sys.stdin)["result"]
assert row["account"] == "P2" and "credits" in row["placement"], row
print(row["id"], row["thread_id"])
' <<<"$HELPER")
[[ -n "$helper_sid" && -n "$helper_thread" ]] || fail "the helper did not launch in the stand-in credit wallet: $HELPER"
"$PEER_BIN" helper stop "$helper_sid" >/dev/null || fail "could not stop the helper started on the simulated credits"
ok "the helper went to P2's simulated credits after both weekly plans were exhausted"

echo "PASS — the allocation moved a codex pane onto the same thread in another home and placed a helper on credits"
