#!/usr/bin/env bash
#
# The name `pane open` answers is usable at once, in a sandboxed app with
# one window of one pane.  Each round opens a named shadow pane and, in
# the same breath, reads it by the full name the open answered
# (`name#code`), reads it by the name it was given, and lists the panes;
# then closes it.  Every miss is counted, and the suite passes only with
# none.
#
# Sandbox-only: MARSPOT_STATE_DIR is redirected and the installed app is
# never touched.  Opens a window, so it runs on the runner:
#   bin/test-e2e-remote.sh test-pane-open-name.sh
# ROUNDS (default 30) sets how many panes are opened.
# Exits 0 when every check passed.

set -uo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
source "$ROOT/bin/_dev-sandbox.sh"
source "$ROOT/bin/_sandbox-panes.sh"

SD="$MARSPOT_STATE_DIR"
BIN="$ROOT/target/release"
CLI="$BIN/marspot-shell"
PEER="$BIN/marspot-peer"
LOG="$SD/logs/marspot.log"
ROUNDS="${ROUNDS:-30}"

die() {
  echo "FAIL: $*"
  echo "  --- pane control events in $LOG:"
  grep -E $'\t(PANE_CONTROL[A-Z_]*|shell\\.control[a-z_.]*|HELLO_ACK)\t' "$LOG" 2>/dev/null | cut -f7- | tail -30 | sed 's/^/    /'
  exit 1
}
trap dev_kill_shell_core EXIT

for b in marspot-shell marspot-core marspot-session marspot-peer marspot-mail; do
  [[ -x $BIN/$b ]] || die "$BIN/$b is not built (cargo build --release --bin marspot-shell --bin marspot-core --bin marspot-session && cargo build --release -p marspot-peer)"
done

pc() { in_sd "$SD" "$PEER" pane "$@"; }
field() { # json key on stdin
  python3 -c 'import json,sys; v=json.load(sys.stdin); r=v.get("result",v); print(r.get(sys.argv[1], ""))' "$1"
}
listed() { # list json on stdin, name
  python3 -c 'import json,sys; ps=json.load(sys.stdin)["result"]["panes"]; sys.exit(0 if any(p["name"]==sys.argv[1] for p in ps) else 1)' "$1"
}

dev_kill_shell_core
dev_wipe_state
rm -rf "$SD/sessions" "$SD/retired"
mkdir -p "$SD/logs" "$SD/zdot"
printf 'PS1="%%# "\nunsetopt BEEP\n' > "$SD/zdot/.zshrc"
# opens far faster than an agent would: the spawn and read rates out of the
# way.  The shadow counts keep their defaults: each round's close stops
# counting at once, so 30 rounds stay under 8 shadows per parent
printf 'control_spawn_per_minute = 600\ncontrol_rate_read = 200\ncontrol_rate_global = 1000\n' > "$SD/settings.toml"

python3 - "$SD" <<'PY' || die "could not write the layout"
import struct, sys, pathlib
d = pathlib.Path(sys.argv[1])
def s(x): b = x.encode(); return struct.pack('<H', len(b)) + b
def pane(): return struct.pack('<Q', 0) + s('') + s('')
body = struct.pack('<II', 0xA5505010, 2) + struct.pack('<HH', 0, 1)
body += struct.pack('<HHHH', 1, 1, 0, 1) + pane()
(d / 'shell-state.bin').write_bytes(body)
frames = struct.pack('<IIH', 0xA5505011, 2, 1) + struct.pack('<Idddd', 0, 80.0, 200.0, 1200.0, 700.0)
(d / 'window-state.bin').write_bytes(frames)
PY

env SHELL=/bin/zsh ZDOTDIR="$SD/zdot" MARSPOT_SESSION_BIN="$BIN/marspot-session" \
  nohup "$CLI" > "$(dev_run_log pane-open-name)" 2>&1 < /dev/null &
dev_record_pid $!
wait_count "$SD" HELLO_ACK 0 90 || die "the core never said hello"
wait_count "$SD" PANE_CONTROL_CAPS_SEEN 0 30 || die "the shell never heard what the core does with pane control"

P1=""
for (( i = 0; i < 100; i++ )); do
  P1=$(pc list --json 2>/dev/null | python3 -c 'import json,sys; ps=json.load(sys.stdin)["result"]["panes"]; print(ps[0]["id"] if ps else "")' 2>/dev/null)
  [[ -n $P1 ]] && break
  sleep 0.5
done
[[ -n $P1 ]] || die "pane list never showed the window's pane"

echo "════ $ROUNDS named shadow panes, each used by name at once ════"
opened=0 miss_full=0 miss_given=0 miss_list=0
for (( i = 1; i <= ROUNDS; i++ )); do
  given="nr$i"
  out=$(pc open --parent "$P1" --name "$given" --json 2>&1)
  id=$(field id <<<"$out" 2>/dev/null)
  name=$(field name <<<"$out" 2>/dev/null)
  if [[ -z $id || -z $name ]]; then
    echo "    round $i: the open failed: $out"
    continue
  fi
  opened=$((opened + 1))
  pc read "$name" >/dev/null 2>"$SD/read.err" || { miss_full=$((miss_full + 1)); echo "    round $i: read $name: $(head -c 200 "$SD/read.err")"; }
  pc read "$given" >/dev/null 2>"$SD/read.err" || { miss_given=$((miss_given + 1)); echo "    round $i: read $given: $(head -c 200 "$SD/read.err")"; }
  pc list --json 2>/dev/null | listed "$name" || { miss_list=$((miss_list + 1)); echo "    round $i: $name not listed"; }
  pc close "$id" >/dev/null 2>&1 || echo "    round $i: closing $id failed"
done
echo "    opened $opened/$ROUNDS; missed by full name $miss_full, by given name $miss_given, in the list $miss_list"

check "every open answered" test "$opened" -eq "$ROUNDS"
check "the full name the open answered reads at once ($miss_full misses)" test "$miss_full" -eq 0
check "the given name reads at once ($miss_given misses)" test "$miss_given" -eq 0
check "the list has the pane at once ($miss_list misses)" test "$miss_list" -eq 0
check "the app is still up" alive "$(dev_shell_pid)"
check "no panic in the log" bash -c "! grep -qa $'\tPANIC' $(printf '%q' "$LOG")"

echo
echo "$((panes_checks - panes_failures - panes_not_applicable))/$panes_checks passed, $panes_not_applicable not applicable"
(( panes_failures == 0 ))
