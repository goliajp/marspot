#!/usr/bin/env bash
# bin/_webpane-phases.sh — phases of bin/test-webpane.sh, sourced by it:
# a page whose content process has stopped (hung_scale) and the web
# panes' lifecycle (life_phase).  They use what test-webpane.sh defines
# (fail, field, write_layout, next_drawn, compare, go, the paths).

hung_scale() {
  local scale=$1 page="$ROOT/tests/fixtures/webpane/scroll.html" tall sid
  dev_kill_shell_core
  dev_wipe_state
  rm -f "${MARSPOT_STATE_DIR:?}/h1"
  mkdir -p "$MARSPOT_STATE_DIR/logs"
  write_layout
  DRAWN_N=0
  env MARSPOT_SESSION_BIN="$BIN/marspot-session" MARSPOT_CORE_BIN="$BIN/marspot-core" \
    MARSPOT_DEV_WEB_PANE="file://$page" MARSPOT_DEV_MADCAWL_SHELL="$MC" MARSPOT_DEV_BACKING_SCALE="$scale" \
    MARSPOT_DEV_WEB_SCRIPT="until:h1;scroll:0,700" \
    nohup "$BIN/marspot-shell" >"$RUNLOG" 2>&1 < /dev/null &
  dev_record_pid $!
  disown
  tall="$SHOTS/${scale}x-tall-shot.png"
  [[ -f $tall ]] || "$MC" shot "$page" -o "$tall" --scale "$scale" --full >/dev/null || fail "${scale}x: shot --full failed"
  wait_line $'\tWEB_PANE_OPENED\t' 60 || fail "${scale}x: the page did not open"
  sid=$(field "$(grep -a $'\tWEB_PANE_OPENED\t' "$APPLOG" | head -1)" session)
  STOPPED=$(field "$(grep -a $'\tWEB_PANE_OPENED\t' "$APPLOG" | head -1)" content_pid)
  next_drawn "$sid" 60 0 0
  kill -STOP "$STOPPED" || fail "${scale}x: the content process $STOPPED could not be stopped"
  echo "    ${scale}x: content process $STOPPED stopped"
  go h1; next_drawn "$sid" 20 0 700; compare hung "$tall" 0 700
  kill -CONT "$STOPPED"
  STOPPED=""
  echo "  ok: ${scale}x hung page scrolls"
  dev_kill_shell_core
}

# The lifecycle phase (life): two web panes, the first on the tall page
# scrolled down, the second on the page its link leads to.
#   1. The first pane's content process is killed (only the pid the core
#      logged for it): within LIFE_RECOVER_MS (default 1000) of the kill a
#      frame shows the page opened again in a new process at the same
#      offset, read back against `shot --full`; the second pane is not
#      lost, its process lives, and it still draws (the sidebar toggled
#      gives both panes a new width).
#   2. The host's network process is killed: neither pane is lost.
#   3. A core is staged and swapped in as install-local does: both panes
#      come back, claimed from the host, in the same content processes,
#      the first at its offset.
#   4. The first pane's content process is killed three times within a
#      minute: the third loss trips the brake and the page is not opened
#      again.
LIFE=(python3 "$ROOT/bin/_webpane_life.py")
LIFE_SCRIPT="until:l1;cmd-click:20,20;wait:1000;click:100,600;until:l2;scroll:0,700;until:l3;key:cmd-b;wait:1000;click:100,600"

life_line() { # after, seconds, tag, conditions…: "n ms line" of the first match
  "${LIFE[@]}" wait-line "$APPLOG" "$1" "$2" "${@:3}"
}

life_lost_none() { # after, what
  local n
  n=$("${LIFE[@]}" count "$APPLOG" "$1" WEB_PANE_LOST)
  (( n == 0 )) || fail "life: $n web pane(s) lost after $2"
}

LIFE_T=0 LIFE_PID=""

life_kill() { # pid of a content process the core logged: kill it, the time in LIFE_T
  LIFE_T=$("${LIFE[@]}" now-ms)
  kill -9 "$1" || fail "life: content process $1 could not be killed"
}

life_recover() { # session, old pid, mark, offset y: the new pid in LIFE_PID
  local r n ms
  r=$(life_line "$3" 10 WEB_PANE_OPENED "session=$1" "content_pid!=$2") || fail "life: pane $1 was not opened again"
  n=${r%% *}; LIFE_PID=$(field "$r" content_pid)
  r=$(life_line "$n" 10 WEB_PANE_DRAWN "session=$1" "scroll_y=$4") || fail "life: pane $1 not shown again at offset $4"
  ms=$(cut -d' ' -f2 <<<"$r")
  echo "    life: pane $1 shown again at offset $4 by process $LIFE_PID $((ms - LIFE_T)) ms after the kill"
  (( ms - LIFE_T <= ${LIFE_RECOVER_MS:-1000} )) || fail "life: pane $1 took $((ms - LIFE_T)) ms to come back"
  DRAWN_N=$(cut -d' ' -f1 <<<"$r") DRAWN_LINE=${r#* * }
}

life_phase() {
  local scale=1 page="$ROOT/tests/fixtures/webpane/scroll.html" tall first a b pa pb mark r host netd k n
  dev_kill_shell_core
  dev_wipe_state
  rm -f "${MARSPOT_STATE_DIR:?}/l1" "${MARSPOT_STATE_DIR:?}/l2" "${MARSPOT_STATE_DIR:?}/l3"
  mkdir -p "$MARSPOT_STATE_DIR/logs"
  write_layout
  DRAWN_N=0
  env MARSPOT_SESSION_BIN="$BIN/marspot-session" MARSPOT_CORE_BIN="$BIN/marspot-core" \
    MARSPOT_DEV_WEB_PANE="file://$page" MARSPOT_DEV_MADCAWL_SHELL="$MC" MARSPOT_DEV_BACKING_SCALE="$scale" \
    MARSPOT_DEV_WEB_SCRIPT="$LIFE_SCRIPT" MARSPOT_DEV_WEB_ENTRY=1 \
    nohup "$BIN/marspot-shell" >"$RUNLOG" 2>&1 < /dev/null &
  dev_record_pid $!
  disown
  tall="$SHOTS/${scale}x-tall-shot.png"
  [[ -f $tall ]] || "$MC" shot "$page" -o "$tall" --scale "$scale" --full >/dev/null || fail "life: shot --full failed"
  first="$SHOTS/${scale}x-first-shot.png"
  [[ -f $first ]] || "$MC" shot "$ROOT/tests/fixtures/webpane/page.html" -o "$first" --scale "$scale" >/dev/null || fail "life: shot failed"
  r=$(life_line 0 60 WEB_PANE_OPENED) || fail "life: the page did not open"
  a=$(field "$r" session); pa=$(field "$r" content_pid)
  next_drawn "$a" 60 0 0
  go l1
  r=$(life_line 0 30 WEB_PANE_OPENED "session!=$a") || fail "life: no second web pane"
  b=$(field "$r" session); pb=$(field "$r" content_pid)
  go l2; next_drawn "$a" 20 0 700; compare life-down "$tall" 0 700

  echo "  life 1: content process $pa of pane $a killed"
  mark=$(wc -l < "$APPLOG")
  life_kill "$pa"
  life_recover "$a" "$pa" "$mark" 700
  pa=$LIFE_PID
  compare life-again "$tall" 0 700
  (( $("${LIFE[@]}" count "$APPLOG" "$mark" WEB_PANE_LOST "session=$b") == 0 )) || fail "life: pane $b was lost too"
  kill -0 "$pb" 2>/dev/null || fail "life: pane $b's content process $pb is gone"
  n=$(wc -l < "$APPLOG")
  go l3
  life_line "$n" 20 WEB_PANE_DRAWN "session=$b" >/dev/null || fail "life: pane $b drew nothing after the other was lost"
  life_line "$n" 20 WEB_PANE_DRAWN "session=$a" >/dev/null || fail "life: pane $a drew nothing at its new width"
  echo "  ok: life 1"

  host=$(awk '{ print $1 }' "$MARSPOT_STATE_DIR/madcawl-host.pid" 2>/dev/null)
  netd=""
  for k in $(pgrep -P "$host" 2>/dev/null); do
    ps -o args= -p "$k" 2>/dev/null | grep -q -- '--netd' && netd=$k
  done
  [[ -n $netd ]] || fail "life: host $host has no network process"
  mark=$(wc -l < "$APPLOG")
  kill -9 "$netd" || fail "life: network process $netd could not be killed"
  sleep 3
  life_lost_none "$mark" "the network process ended"
  if ! kill -0 "$pa" 2>/dev/null || ! kill -0 "$pb" 2>/dev/null; then fail "life: a content process ended with the network process"; fi
  echo "  ok: life 2, network process $netd killed, no pane lost"

  mark=$(wc -l < "$APPLOG")
  mkdir -p "$MARSPOT_STATE_DIR/binaries/pending"
  cp "$BIN/marspot-core" "$MARSPOT_STATE_DIR/binaries/pending/marspot-core"
  "$BIN/marspot-shell" --trigger >/dev/null 2>&1 || fail "life: --trigger did not reach the shell"
  life_line "$mark" 60 UPDATE_SWAP >/dev/null || fail "life: the staged core never swapped in"
  for k in "$a:$pa" "$b:$pb"; do
    life_line "$mark" 30 WEB_PANE_OPENED "session=${k%%:*}" "content_pid=${k#*:}" claimed=true >/dev/null \
      || fail "life: pane ${k%%:*} was not claimed back in process ${k#*:}"
  done
  DRAWN_N=$mark
  # the new core restores the focus the layout last saved, the second
  # pane's, and an unfocused pane is drawn dimmed: the first is read
  # back by its offset, the second by its pixels
  next_drawn "$a" 30 0 700
  DRAWN_N=$mark
  next_drawn "$b" 30 0 0; compare life-swapped-other "$first" 0 0
  life_lost_none "$mark" "the swap"
  echo "  ok: life 3, both panes claimed back across the core swap, content processes unchanged"

  for k in 1 2 3; do
    mark=$(wc -l < "$APPLOG")
    life_kill "$pa"
    life_line "$mark" 10 WEB_PANE_LOST "session=$a" >/dev/null || fail "life: kill $k of pane $a not seen"
    if (( k < 3 )); then
      life_recover "$a" "$pa" "$mark" 700
      pa=$LIFE_PID
    fi
  done
  life_line "$mark" 10 web_pane.brake "session=$a" >/dev/null || fail "life: the brake did not hold"
  sleep 2
  (( $("${LIFE[@]}" count "$APPLOG" "$mark" WEB_PANE_OPENED "session=$a") == 0 )) || fail "life: opened again past the brake"
  echo "  ok: life 4, the third loss within a minute tripped the brake"
  dev_kill_shell_core
}
