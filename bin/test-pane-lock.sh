#!/usr/bin/env bash
# bin/test-pane-lock.sh — a pane marspot itself drives takes no input
# from the person, says so with a card over it, and always takes input
# again: an account switch and a restore after the machine restarted,
# in the sandbox app, at 1x and at 2x.
#
# One window of two panes, A and B; a stand-in for claude in A (no agent
# CLI runs; see bin/_pane-lock-lib.sh for what it does).  The person's
# input is played into the app the way a person's reaches it
# (MARSPOT_DEV_INPUT: keys as key events into the window, Cmd-V and the
# pane commands through the menu bar), never through pane control.
#   1. a switch to the other account, 1x: while it runs, keys and a
#      paste for A are dropped (the stand-in reads none of them and A's
#      screen shows none), focusing B and typing a command there works,
#      and the card is over A and opaque in both buffers; once it ends
#      PANE_FREE says it ended well and dropped input, the card is gone,
#      and keys and a paste reach A's stand-in;
#   2. a switch whose new stand-in exits before drawing: the lock ends
#      as failed, the failure card stays until the next key, and that
#      key reaches A's shell;
#   3. a switch whose new stand-in never draws: the lock ends at the
#      run's bound (MARSPOT_DEV_BUSY_BOUND_MS here), and A takes keys;
#   4. a switch with the core killed while it runs: the run ends, A
#      takes keys, no card is left;
#   5. a switch with the shell killed while it runs, and the shell
#      started again: A takes keys, no card is left;
#   6. the app ended with its sessions, as a machine restart does, and
#      started again at 2x: the restore of A's stand-in is held to 1.;
#   7. a switch at 2x, held to 1.;
#   8. the same restart at 1x, its restore held to 1.
# Buffers go to target/pane-lock-shots/.  Opens real windows:
# bin/test-e2e-remote.sh only.
set -uo pipefail
trap 'exit 1' HUP INT TERM

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
source "$ROOT/bin/_dev-sandbox.sh"

BIN="${PANE_LOCK_BIN:-$ROOT/target/release}"
SB="$(dev_tmp marspot-pane-lock)"
APPLOG="$MARSPOT_STATE_DIR/logs/marspot.log"
RUNLOG="$(dev_run_log test-pane-lock)"
CLAUDE_LOG=$SB/claude.log
TYPED=$SB/typed.log
MODE=$SB/mode
MENU_FILE=$SB/badge-menu
INPUT=$SB/input
SHOTS="$ROOT/target/pane-lock-shots"
CHECK="$ROOT/bin/_pane_lock_check.py"
# typed into a shell by keys, so only characters the key script has
MARK=/tmp/msp-pl-$$
UUID=31111111-2222-3333-4444-555555555555
source "$ROOT/bin/_pane-lock-lib.sh"

cleanup() {
  local rc=$? pid stub
  stub="$(cd "$SB" 2>/dev/null && pwd -P)/bin/claude"
  dev_kill_shell_core
  # by the pids the stand-ins recorded, and only while that pid still runs
  # the stand-in's binary: real claudes may run here and pids get reused
  for pid in $(standin_pids); do
    (( $(lsof -a -p "$pid" -d txt -Fn 2>/dev/null | grep -cxF "n$stub") > 0 )) && kill -9 "$pid" 2>/dev/null
  done
  dev_pasteboard_release
  rm -rf "${MARK:?}"
  (( rc != 0 )) || rm -rf "${SB:?}"
}
trap cleanup EXIT

for b in marspot-shell marspot-core marspot-session marspot-peer marspot-mail; do
  [[ -x $BIN/$b ]] || fail "$BIN/$b is not built"
done
PEER="$BIN/marspot-peer"
rm -rf "${SB:?}" "${MARK:?}" "${SHOTS:?}"
mkdir -p "$SB" "$MARK" "$SHOTS"
build_standin
export HOME="$SB/home"
WORK="$(cd "$SB/work" && pwd -P)"
ENCODED="$(printf %s "$WORK" | tr / -)"
for n in 1 2; do mkdir -p "$HOME/.claude-profile-$n/projects/$ENCODED" "$HOME/.claude-profile-$n/sessions"; done
printf '{"type":"assistant","sessionId":"%s","timestamp":"2026-01-01T00:00:00.000Z"}\n' "$UUID" \
  > "$HOME/.claude-profile-1/projects/$ENCODED/$UUID.jsonl"
cp "$HOME/.claude-profile-1/projects/$ENCODED/$UUID.jsonl" "$HOME/.claude-profile-2/projects/$ENCODED/"
export PATH="$SB/bin:$PATH"
: > "$CLAUDE_LOG"; : > "$TYPED"
dev_own_pasteboard

# wait_bound: the stand-in in A badged on its profile since BOUND_MARK
BOUND_MARK=0
wait_bound() {
  wait_log "$BOUND_MARK" "badge.changed.*sid=$A badge=\"P$(cur_profile)@" 60 || fail "A's stand-in was never badged on P$(cur_profile)"
}

# a stand-in started in A by pane control, when none runs there
start_standin() {
  local n
  standin_alive && return 0
  n=$(starts)
  # its status line reports the model before it records its start
  BOUND_MARK=$(log_mark)
  "$PEER" pane send "$A" --force "CLAUDE_CONFIG_DIR=$HOME/.claude-profile-${1:-1} claude" >/dev/null || fail "could not type into A"
  wait_start_after "$n" 30 || fail "the stand-in did not start in A"
}

# begin_switch MODE: a switch of A to the other profile with the next
# stand-in in MODE; returns once that stand-in started
begin_switch() {
  local n to
  to=$(( 3 - $(cur_profile) ))
  echo "$1" > "$MODE"
  n=$(starts)
  BOUND_MARK=$(log_mark)
  pick "$to"
  wait_start_after "$n" 40 || fail "no stand-in was started by the switch to P$to"
  : > "$MODE"
}

# held NAME SCALE PREFIX M: while A is locked (since log mark M), the
# person's keys and paste for A are dropped and focusing B works; the
# card is over A; then once free, A takes keys and a paste
held() {
  local name=$1 scale=$2 p=$3 m=$4 free locked after
  wait_log "$m" $'\tPANE_BUSY\t.*[[:space:]]session='"$A"'[[:space:]]' 20 || fail "$name: A was never locked"
  rm -f "${MARK:?}/focusb"
  dev_pasteboard_set "${p}lockedpaste" || fail "the pasteboard refused the text"
  play "FocusPane(0);type:${p}lockedkeys;Paste;FocusPane(1);type:touch $MARK/focusb;key:return;FocusPane(0)"
  for (( i = 0; i < 50; i++ )); do [[ -f $MARK/focusb ]] && break; sleep 0.2; done
  [[ -f $MARK/focusb ]] || fail "$name: focusing B and typing there did nothing while A was locked"
  sleep 1.2
  [[ -n $(log_line "$m" $'\tPANE_FREE\t.*[[:space:]]session='"$A"'[[:space:]]') ]] \
    && fail "$name: the lock ended before the card was read (the stand-in draws ${SLOW_SECS}s after it starts)"
  locked=$(shots "$name-locked")
  ok "$name: focusing B and typing there worked while A was locked"
  wait_log "$m" $'\tPANE_FREE\t.*[[:space:]]session='"$A"'[[:space:]]' 60 || fail "$name: A was never freed"
  free=$(log_line "$m" $'\tPANE_FREE\t.*[[:space:]]session='"$A"'[[:space:]]')
  [[ $(field end "$free") == 0 ]] || fail "$name: the lock did not end well: $free"
  (( $(field dropped "$free") > 0 )) || fail "$name: the lock dropped nothing: $free"
  ok "$name: PANE_FREE end=0 dropped=$(field dropped "$free")"
  dev_pasteboard_set "${p}freepaste" || fail "the pasteboard refused the text"
  play "FocusPane(0);type:${p}freekeys;Paste;wait:500;type:z"
  for (( i = 0; i < 50; i++ )); do grep -aq "${p}freepaste" "$TYPED" && break; sleep 0.2; done
  grep -aq "${p}freekeys" "$TYPED" || fail "$name: keys typed once A was free did not reach it"
  grep -aq "${p}freepaste" "$TYPED" || fail "$name: a paste once A was free did not reach it"
  grep -aqE "${p}locked(keys|paste)" "$TYPED" && fail "$name: input typed while A was locked reached its stand-in"
  (( $("$PEER" pane read "$A" 2>/dev/null | grep -cE "${p}locked") > 0 )) && fail "$name: A's screen shows input typed while it was locked"
  ok "$name: nothing typed or pasted while locked reached A; both did once it was free"
  sleep 1
  after=$(shots "$name-after")
  # shellcheck disable=SC2086
  python3 "$CHECK" card "$SHOTS/$name.json" $locked -- $after | sed "s/^/  $name: /"
  (( PIPESTATUS[0] == 0 )) || fail "$name: the card is not as it should be"
  ok "$name: an opaque card over A while locked, none after (${scale}x)"
}

# free_and_clean NAME BOX: A takes keys and the card BOX.json describes is not over it
free_and_clean() {
  local name=$1 box=$2 after
  play "FocusPane(0);type:${name}free;wait:500;type:z;wait:500;type:z"
  for (( i = 0; i < 50; i++ )); do grep -aq "${name}free" "$TYPED" && break; sleep 0.2; done
  grep -aq "${name}free" "$TYPED" || fail "$name: A takes no keys afterwards"
  after=$(shots "$name-after")
  # shellcheck disable=SC2086
  python3 "$CHECK" gone "$SHOTS/$box.json" $after | sed "s/^/  $name: /"
  (( PIPESTATUS[0] == 0 )) || fail "$name: a card is left over A"
  ok "$name: A takes keys and no card is left"
}

up() { # scale: started, its window drawn
  local m
  m=$(log_mark)
  launch "$1"
  wait_log "$m" $'\tWINDOW_FIRST_FRAME\t' 90 || fail "the window was never drawn (${1}x)"
}

echo "==> $(sw_vers -productVersion) $(sw_vers -buildVersion), load1 $(sysctl -n vm.loadavg | awk '{print $2}')"
dev_kill_shell_core
rm -rf "${MARSPOT_STATE_DIR:?}"; mkdir -p "$MARSPOT_STATE_DIR/logs"
up 1
for (( i = 0; i < 100; i++ )); do A=$(panes | head -1); [[ -n $A ]] && break; sleep 0.3; done
[[ -n ${A:-} ]] || fail "no pane"
play "NewPane;FocusPane(0)"
for (( i = 0; i < 50; i++ )); do B=$(panes | grep -vx "$A" | head -1); [[ -n $B ]] && break; sleep 0.3; done
[[ -n ${B:-} ]] || fail "NewPane made no second pane"
"$PEER" pane run "$A" --force --timeout 60 cd "$MARK" >/dev/null || fail "A's shell never ran a command"
echo "==> A is pane $A, B pane $B"
start_standin 1
wait_bound

echo "==> 1. a switch, 1x"
m=$(log_mark); begin_switch slow; held switch-1x 1 sw "$m"

echo "==> 2. a switch whose stand-in fails"
wait_bound
m=$(log_mark); begin_switch fail
wait_log "$m" $'\tPANE_FREE\t.*[[:space:]]session='"$A"'[[:space:]]' 40 || fail "failed: A was never freed"
free=$(log_line "$m" $'\tPANE_FREE\t.*[[:space:]]session='"$A"'[[:space:]]')
[[ $(field end "$free") =~ ^[123]$ ]] || fail "failed: the lock did not end as a failure: $free"
ok "failed: PANE_FREE end=$(field end "$free")"
sleep 2.2
locked=$(shots failed-card)
play "FocusPane(0);type:touch $MARK/afterfail;key:return"
for (( i = 0; i < 50; i++ )); do [[ -f $MARK/afterfail ]] && break; grep -aq "afterfail" "$TYPED" && break; sleep 0.2; done
[[ -f $MARK/afterfail ]] || grep -aq "afterfail" "$TYPED" || fail "failed: the key after the failure did not reach A"
ok "failed: the key after the failure reached A"
sleep 1
after=$(shots failed-after)
# shellcheck disable=SC2086
python3 "$CHECK" card "$SHOTS/failed.json" $locked -- $after | sed 's/^/  failed: /'
(( PIPESTATUS[0] == 0 )) || fail "failed: the failure card was not up until the next key"
ok "failed: the failure card stayed until the next key and went with it"

echo "==> 3. a switch whose stand-in never draws: the bound"
sleep 3
start_standin "$(cur_profile)"
wait_bound
m=$(log_mark); begin_switch hang
wait_log "$m" $'\tPANE_FREE\t.*[[:space:]]session='"$A"'[[:space:]]' $(( BOUND_MS / 1000 + 20 )) || fail "bound: A was never freed"
free=$(log_line "$m" $'\tPANE_FREE\t.*[[:space:]]session='"$A"'[[:space:]]')
[[ $(field end "$free") == 4 ]] || fail "bound: the lock did not end at its bound: $free"
ok "bound: PANE_FREE end=4 (over its bound)"
free_and_clean bound switch-1x

echo "==> 4. a switch with the core killed while it runs"
wait_bound
m=$(log_mark); begin_switch slow
wait_log "$m" $'\tPANE_BUSY\t.*[[:space:]]session='"$A"'[[:space:]]' 20 || fail "core: A was never locked"
core=$(dev_core_pids | head -1)
[[ -n $core ]] || fail "core: no core"
kill -9 "$core"
wait_log "$m" $'\tHELLO_ACK\t' 30 || fail "core: no core came back"
wait_log "$m" "profile_cycle\.outcome.*pane $A " 60 || fail "core: the switch never ended"
free_and_clean core switch-1x

echo "==> 5. a switch with the shell killed while it runs"
wait_bound
m=$(log_mark); begin_switch slow
wait_log "$m" $'\tPANE_BUSY\t.*[[:space:]]session='"$A"'[[:space:]]' 20 || fail "shell: A was never locked"
shell=$(dev_shell_pid); core=$(dev_core_pids | head -1)
[[ -n $shell ]] || fail "shell: no shell"
kill -9 "$shell"
for (( i = 0; i < 50; i++ )); do kill -0 "$shell" "$core" 2>/dev/null || break; sleep 0.2; done
[[ -n $core ]] && kill -0 "$core" 2>/dev/null && kill -9 "$core"
m=$(log_mark); BOUND_MARK=$m; up 1
sleep $(( SLOW_SECS + 2 ))
[[ -n $(log_line "$m" $'\tPANE_BUSY\t.*[[:space:]]session='"$A"'[[:space:]]') ]] && fail "shell: the new app locked A"
free_and_clean shell switch-1x

restart_restore() { # scale name prefix
  local m n
  wait_bound
  grep -rqs --include=last_bound.tsv "$UUID" "$MARSPOT_STATE_DIR/plugins" || fail "$2: no row of A's agent to restore"
  echo slow > "$MODE"
  dev_kill_shell_core || fail "$2: the sandbox did not stop"
  m=$(log_mark); n=$(starts)
  up "$1"
  wait_log "$m" 'cold_restore\.start' 60 || fail "$2: no restore started"
  A=$(log_line "$m" 'cold_restore\.start' | grep -oE 'pane [0-9]+:' | head -1 | tr -dc 0-9)
  wait_start_after "$n" 30 || fail "$2: the restore started no stand-in"
  : > "$MODE"
  BOUND_MARK=$m
  B=$(panes | grep -vx "$A" | head -1)
  echo "==> A is pane $A, B pane ${B:-?}"
  held "$2" "$1" "$3" "$m"
}

echo "==> 6. the machine restarted, 2x"
restart_restore 2 restore-2x rs
echo "==> 7. a switch, 2x"
wait_bound
m=$(log_mark); begin_switch slow; held switch-2x 2 sx "$m"
echo "==> 8. the machine restarted, 1x"
restart_restore 1 restore-1x rr

echo "ALL PASS"
