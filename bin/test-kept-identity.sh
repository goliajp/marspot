#!/usr/bin/env bash
#
# A kept claude pane, end to end: the flags it was kept with and its
# name and code survive an account switch and a restart of the app.
#
# The pane is named, its claude started with --append-system-prompt-file,
# and it is kept with that flag (`pane keep zed-test -- FLAGS`, by its
# bare name).  Then:
#   1. a badge-menu pick moves it to profile 2: the claude started again
#      carries the flag;
#   2. the app is ended and opened again on the same state: the claude
#      started again in the pane, by the cold restore or the keeper,
#      carries the flag, and the pane is still zed-test with the same
#      code, reached by its bare name.
#
# claude itself is not in the chain: a compiled stand-in records how it
# was called and waits, as in test-cc-profile-switch.sh.  Sandbox-only:
# MARSPOT_STATE_DIR and HOME are redirected.
set -uo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
source "$ROOT/bin/_dev-sandbox.sh"

SB="$(dev_tmp marspot-kept-identity)"
RUNLOG=$SB/run.log
APPLOG="$MARSPOT_STATE_DIR/logs/marspot.log"
CLAUDE_LOG=$SB/claude-invocations.log
MENU_FILE=$SB/badge-menu
SHELL_BIN="$ROOT/target/release/marspot-shell"
CORE_BIN="$ROOT/target/release/marspot-core"
SESSION_BIN="$ROOT/target/release/marspot-session"
PEER="$ROOT/target/release/marspot-peer"
UUID=21111111-2222-3333-4444-555555555555

fail() {
  echo "FAIL: $*"
  echo "  --- claude invocations:"; sed 's/^/    /' "$CLAUDE_LOG" 2>/dev/null
  echo "  --- the keeper and the switch:"
  grep -E 'kept|profile_cycle|keep' "$APPLOG" 2>/dev/null | tail -25 | cut -c1-220 | sed 's/^/    /'
  exit 1
}
ok() { echo "  ✓ $1"; }

cleanup() {
  local rc=$?
  dev_kill_shell_core
  # by the pids the stand-in recorded, never by name: real claudes may run
  if [[ -f "$CLAUDE_LOG" ]]; then
    while read -r pid; do
      [[ -n "$pid" ]] && kill -9 "$pid" 2>/dev/null
    done < <(sed -n 's/^start pid=\([0-9]*\).*/\1/p' "$CLAUDE_LOG")
  fi
  (( rc != 0 )) || rm -rf "$SB"
}
trap cleanup EXIT

wait_for() { # regex, seconds
  local re="$1" secs="$2" i
  for (( i = 0; i < secs * 5; i++ )); do
    grep -qE "$re" "$APPLOG" 2>/dev/null && return 0
    sleep 0.2
  done
  return 1
}

for b in "$SHELL_BIN" "$CORE_BIN" "$SESSION_BIN" "$PEER"; do
  [[ -x $b ]] || fail "$b is not built"
done

rm -rf "$SB"; mkdir -p "$SB/bin" "$SB/work"
WORK="$(cd "$SB/work" && pwd -P)"
PROMPT="$SB/cfo-prompt.md"
echo "You are the CFO." > "$PROMPT"

echo "==> building the claude stand-in"
cat > "$SB/claude-stub.c" <<STUB
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <unistd.h>
int main(int argc, char **argv) {
    const char *cfg = getenv("CLAUDE_CONFIG_DIR");
    char cwd[4096];
    if (!getcwd(cwd, sizeof cwd)) strcpy(cwd, "-");
    const char *uuid = "$UUID";
    for (int i = 1; i + 1 < argc; i++)
        if (!strcmp(argv[i], "--resume")) uuid = argv[i + 1];
    // the record a live claude keeps: which conversation this pid is on
    if (cfg) {
        char dir[4096], path[4200];
        snprintf(dir, sizeof dir, "%s/sessions", cfg);
        mkdir(dir, 0755);
        snprintf(path, sizeof path, "%s/%d.json", dir, getpid());
        FILE *s = fopen(path, "w");
        if (s) {
            fprintf(s, "{\"sessionId\":\"%s\",\"kind\":\"interactive\"}", uuid);
            fclose(s);
        }
    }
    const char *model = 0;
    for (int i = 1; i + 1 < argc; i++)
        if (!strcmp(argv[i], "--model")) model = argv[i + 1];
    int p1 = cfg && strstr(cfg, "/.claude-profile-1");
    if (!model) model = p1 ? "claude-opus-5-5" : "claude-fable-5-1[1m]";
    setenv("MARSPOT_STATE_DIR", "$MARSPOT_STATE_DIR", 1);
    FILE *hook = popen("'$SHELL_BIN' --cc-statusline", "w");
    if (hook) {
        fprintf(hook,
            "{\"session_id\":\"%s\",\"transcript_path\":\"%s/projects/x/%s.jsonl\","
            "\"cwd\":\"%s\",\"model\":{\"id\":\"%s\",\"display_name\":\"%s\"},"
            "\"effort\":{\"level\":\"medium\"},\"version\":\"stand-in\"}",
            uuid, cfg ? cfg : "-", uuid, cwd, model, model);
        pclose(hook);
    }
    FILE *f = fopen("$CLAUDE_LOG", "a");
    if (!f) return 9;
    fprintf(f, "start pid=%d CLAUDE_CONFIG_DIR=%s cwd=%s argv=", getpid(), cfg ? cfg : "-", cwd);
    for (int i = 1; i < argc; i++) fprintf(f, "%s%s", i > 1 ? " " : "", argv[i]);
    fprintf(f, "\n");
    fclose(f);
    // take the terminal and draw, as a TUI does: the switch waits for both
    printf("\033[?1049h\033[?2004h");
    for (int i = 0; i < 64; i++)
        printf("%-63s\n", "stand-in frame");
    fflush(stdout);
    for (;;) pause();
}
STUB
cc -O0 -o "$SB/bin/claude" "$SB/claude-stub.c" || fail "cc failed"

export HOME="$SB/home"
ENCODED="$(printf %s "$WORK" | tr / -)"
for n in 1 2; do
  mkdir -p "$HOME/.claude-profile-$n/projects/$ENCODED" "$HOME/.claude-profile-$n/sessions"
done
printf '{"type":"assistant","sessionId":"%s","timestamp":"2026-11-30T00:00:00.000Z"}\n' \
  "$UUID" > "$HOME/.claude-profile-1/projects/$ENCODED/$UUID.jsonl"
export PATH="$SB/bin:$PATH"
: > "$CLAUDE_LOG"

launch() {
  MARSPOT_SESSION_BIN="$SESSION_BIN" MARSPOT_CORE_BIN="$CORE_BIN" \
    MARSPOT_DEV_BADGE_MENU="$MENU_FILE" \
    nohup "$SHELL_BIN" >>"$RUNLOG" 2>&1 < /dev/null & dev_record_pid $!
  disown
}

starts() { grep -c '^start ' "$CLAUDE_LOG"; }
last_start() { grep '^start ' "$CLAUDE_LOG" | tail -1; }
wait_start_after() { # count, seconds
  local n=$1 secs=$2 i
  for (( i = 0; i < secs * 5; i++ )); do
    (( $(starts) > n )) && return 0
    sleep 0.2
  done
  return 1
}
# the full name pane.list gives the pane named zed-test, and its id
named() {
  "$PEER" pane list --json 2>/dev/null | python3 -c '
import json, sys
for p in json.load(sys.stdin)["result"]["panes"]:
    if p["name"].split("#")[0] == "zed-test":
        print(p["id"], p["name"]); break'
}

echo "==> launching"
dev_kill_shell_core
rm -rf "$MARSPOT_STATE_DIR"; mkdir -p "$MARSPOT_STATE_DIR/logs"
launch
wait_for 'L3_SPAWNED' 90 || fail "no pane session was ever spawned"
SID=""
for (( i = 0; i < 150; i++ )); do
  SID="$("$SHELL_BIN" --panes 2>/dev/null | awk 'NR>1 {print $1; exit}')"
  [[ -n "$SID" ]] && break
  sleep 0.4
done
[[ -n "$SID" ]] || fail "no pane to work with"
echo "==> pane $SID"
"$PEER" pane run "$SID" --timeout 60 cd "$WORK" >/dev/null || fail "the pane's shell never ran a command"
"$PEER" pane set "$SID" --name zed-test >/dev/null || fail "the pane could not be named"

echo "==> starting the stand-in with the flag, and keeping the pane"
"$PEER" pane send zed-test "CLAUDE_CONFIG_DIR=$HOME/.claude-profile-1 claude --append-system-prompt-file $PROMPT" >/dev/null \
  || fail "the pane did not answer to its bare name zed-test"
wait_start_after 0 30 || fail "the stand-in did not start"
wait_for "badge.changed.*sid=$SID badge=\"P1@" 60 || fail "the plugin never badged the pane's agent"
"$PEER" pane keep zed-test --agent claude -- --append-system-prompt-file "$PROMPT" >/dev/null \
  || fail "pane keep refused the pane"
"$PEER" pane read zed-test >/dev/null || fail "pane read did not reach zed-test by its bare name"
read -r _ FULL <<<"$(named)"
CODE="${FULL#*#}"
[[ $CODE =~ ^[0-9]{4}$ ]] || fail "no code in the pane's full name ${FULL:-<none>}"
ok "pane $SID is zed-test#$CODE, kept with --append-system-prompt-file"

echo "==> 1. a switch to profile 2"
BEFORE="$(starts)"
echo "$SID $(( 0x4F480000 | 1 << 12 | 2 ))" > "$MENU_FILE.tmp" && mv "$MENU_FILE.tmp" "$MENU_FILE"
wait_start_after "$BEFORE" 60 || fail "no claude was started after the pick"
SECOND="$(last_start)"
grep -q "CLAUDE_CONFIG_DIR=$HOME/.claude-profile-2" <<<"$SECOND" || fail "the switch did not land on profile 2: $SECOND"
grep -qF -- "--append-system-prompt-file $PROMPT" <<<"$SECOND" || fail "the claude after the switch lost the flag: $SECOND"
ok "after the switch, claude runs on profile 2 with --append-system-prompt-file"
rm -f "$MENU_FILE"

echo "==> 2. the app ended and opened again"
wait_for "profile_cycle\.outcome.*pane $SID" 60 || fail "the switch never finished"
BEFORE="$(starts)"
dev_kill_shell_core || fail "the sandbox did not stop"
launch
# the cold restore puts the conversation back within a few seconds; the
# keeper starts the agent itself past the restore's window (5 min), or
# opens the pane again once its session is not back (2 min)
wait_start_after "$BEFORE" 480 || fail "no claude was started in the pane after the restart"
THIRD="$(last_start)"
grep -qF -- "--append-system-prompt-file $PROMPT" <<<"$THIRD" || fail "the claude after the restart lost the flag: $THIRD"
ok "after the restart, claude was started again with --append-system-prompt-file"
read -r NEW_SID FULL <<<"$(named)"
[[ $FULL == "zed-test#$CODE" ]] || fail "after the restart the pane is ${FULL:-<none>} (pane ${NEW_SID:-?}), not zed-test#$CODE"
"$PEER" pane read zed-test >/dev/null || fail "after the restart pane read did not reach zed-test by its bare name"
ok "after the restart the pane is zed-test#$CODE again (pane $NEW_SID), reached by its bare name"

echo "PASS — a kept pane keeps its flags through a switch and a restart, and its name and code through the restart"
