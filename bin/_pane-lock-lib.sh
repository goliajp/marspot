# shellcheck shell=bash
# bin/_pane-lock-lib.sh — what bin/test-pane-lock.sh is made of: its
# claude stand-in, starting the sandbox app, waiting on its log, the
# person's input played into it, and its window's buffers read.
# Sourced after bin/_dev-sandbox.sh, with SB, BIN, APPLOG, RUNLOG,
# CLAUDE_LOG, TYPED, MODE, MENU_FILE, INPUT, SHOTS, MARK and UUID set.

# How long a slow stand-in waits before it draws, and the bound a run
# of marspot's own holds a pane for at most in this sandbox.
SLOW_SECS=9
BOUND_MS=25000

fail() {
  echo "FAIL: $*"
  echo "  --- stand-in starts:"; sed 's/^/    /' "$CLAUDE_LOG" 2>/dev/null
  echo "  --- what the stand-ins read:"; tr -c '[:print:]\n' '?' < "$TYPED" 2>/dev/null | sed 's/^/    /'; echo
  echo "  --- the lock and the runs:"
  grep -aE $'\t(PANE_BUSY|PANE_FREE|DEV_INPUT|DEV_MENU_TYPED|DEV_MENU_STEP_FAILED|HELLO_ACK)\t|profile_cycle\.(outcome|over_bound)|cold_restore\.' "$APPLOG" 2>/dev/null \
    | tail -40 | cut -c1-260 | sed 's/^/    /'
  exit 1
}
ok() { echo "  ✓ $1"; }

# a compiled stand-in for claude: the plugin knows an agent by argv[0],
# which a script would not have.  Besides what test-cc-profile-switch.sh's
# does (records its start, its conversation and its model), it reads
# its terminal raw and appends every byte it gets to $TYPED, and its
# start follows $MODE: `slow` takes the terminal and draws SLOW_SECS
# later, `fail` takes it and exits 3 two seconds later without
# drawing, `hang` takes it and never draws but for what it reads; anything
# else draws at once.  It prints back what it reads, so a key it gets
# redraws the pane
build_standin() {
  local hashes
  hashes=$(printf '#%.0s' $(seq 1 48))
  mkdir -p "$SB/bin" "$SB/work"
  cat > "$SB/claude-stub.c" <<STUB
#include <fcntl.h>
#include <poll.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <termios.h>
#include <time.h>
#include <unistd.h>
static void frame(void) {
    printf("\033[H");
    for (int i = 0; i < 64; i++) printf("stand-in frame $hashes\r\n");
    fflush(stdout);
}
static long ms(void) {
    struct timespec t;
    clock_gettime(CLOCK_MONOTONIC, &t);
    return t.tv_sec * 1000 + t.tv_nsec / 1000000;
}
int main(int argc, char **argv) {
    chdir("$SB/work");
    const char *cfg = getenv("CLAUDE_CONFIG_DIR");
    char cwd[4096], mode[16] = "";
    if (!getcwd(cwd, sizeof cwd)) strcpy(cwd, "-");
    const char *uuid = "$UUID";
    for (int i = 1; i + 1 < argc; i++)
        if (!strcmp(argv[i], "--resume")) uuid = argv[i + 1];
    if (cfg) {
        char dir[4096], path[4200];
        snprintf(dir, sizeof dir, "%s/sessions", cfg);
        mkdir(dir, 0755);
        snprintf(path, sizeof path, "%s/%d.json", dir, getpid());
        FILE *s = fopen(path, "w");
        if (s) { fprintf(s, "{\"sessionId\":\"%s\",\"kind\":\"interactive\"}", uuid); fclose(s); }
    }
    const char *model = 0, *effort = 0;
    for (int i = 1; i + 1 < argc; i++) {
        if (!strcmp(argv[i], "--model")) model = argv[i + 1];
        if (!strcmp(argv[i], "--effort")) effort = argv[i + 1];
    }
    if (!model) model = "claude-opus-5-5";
    if (!effort) effort = "medium";
    setenv("MARSPOT_STATE_DIR", "$MARSPOT_STATE_DIR", 1);
    FILE *hook = popen("'$BIN/marspot-shell' --cc-statusline", "w");
    if (hook) {
        fprintf(hook,
            "{\"session_id\":\"%s\",\"transcript_path\":\"%s/projects/x/%s.jsonl\","
            "\"cwd\":\"%s\",\"model\":{\"id\":\"%s\",\"display_name\":\"Opus 5.5\"},"
            "\"effort\":{\"level\":\"%s\"},\"version\":\"stand-in\"}",
            uuid, cfg ? cfg : "-", uuid, cwd, model, effort);
        pclose(hook);
    }
    FILE *m = fopen("$MODE", "r");
    if (m) { if (fscanf(m, "%15s", mode) != 1) mode[0] = 0; fclose(m); }
    FILE *f = fopen("$CLAUDE_LOG", "a");
    if (!f) return 9;
    fprintf(f, "start pid=%d mode=%s CLAUDE_CONFIG_DIR=%s argv=", getpid(), mode[0] ? mode : "-", cfg ? cfg : "-");
    for (int i = 1; i < argc; i++) fprintf(f, "%s%s", i > 1 ? " " : "", argv[i]);
    fprintf(f, "\n");
    fclose(f);
    struct termios t;
    if (tcgetattr(0, &t) == 0) {
        t.c_lflag &= ~(ICANON | ECHO);
        t.c_cc[VMIN] = 1;
        t.c_cc[VTIME] = 0;
        tcsetattr(0, TCSANOW, &t);
    }
    printf("\033[?1049h\033[?2004h");
    fflush(stdout);
    int hang = !strcmp(mode, "hang"), failing = !strcmp(mode, "fail");
    long due = ms() + (!strcmp(mode, "slow") ? $SLOW_SECS * 1000 : failing ? 2000 : 0);
    int drawn = 0;
    for (;;) {
        int wait = -1;
        if (!drawn && !hang) {
            long left = due - ms();
            if (left <= 0) {
                if (failing) return 3;
                frame();
                drawn = 1;
                continue;
            }
            wait = (int)left;
        }
        struct pollfd p = { 0, POLLIN, 0 };
        if (poll(&p, 1, wait) <= 0) continue;
        char b[512];
        ssize_t n = read(0, b, sizeof b);
        if (n <= 0) for (;;) pause();
        int fd = open("$TYPED", O_WRONLY | O_APPEND | O_CREAT, 0644);
        if (fd >= 0) { write(fd, b, n); close(fd); }
        {
            for (ssize_t i = 0; i < n; i++) if (b[i] >= 0x20 && b[i] < 0x7f) putchar(b[i]);
            fflush(stdout);
        }
    }
}
STUB
  cc -O0 -o "$SB/bin/claude" "$SB/claude-stub.c" || fail "the stand-in did not build"
}

# the pids of every stand-in started, for the cleanup
standin_pids() { sed -n 's/^start pid=\([0-9]*\).*/\1/p' "$CLAUDE_LOG" 2>/dev/null; }
starts() { grep -c '^start ' "$CLAUDE_LOG" 2>/dev/null; }
last_start() { grep '^start ' "$CLAUDE_LOG" | tail -1; }
# the profile the last stand-in started on
cur_profile() { last_start | sed -n 's/.*\.claude-profile-\([0-9]\).*/\1/p'; }
standin_alive() {
  local pid
  pid=$(last_start | sed -n 's/^start pid=\([0-9]*\).*/\1/p')
  [[ -n $pid ]] && kill -0 "$pid" 2>/dev/null
}

# the line count of the app's log, to wait for what comes after it
log_mark() { { wc -l < "$APPLOG"; } 2>/dev/null | tr -d " " | grep . || echo 0; }
# wait_log MARK REGEX SECS: a line past MARK matching REGEX.  Counted,
# not `grep -q`: a grep that quits early ends tail by SIGPIPE, which
# pipefail reads as no match
wait_log() {
  local i
  for (( i = 0; i < $3 * 5; i++ )); do
    (( $(tail -n +"$(( $1 + 1 ))" "$APPLOG" 2>/dev/null | grep -acE "$2") > 0 )) && return 0
    sleep 0.2
  done
  return 1
}
# the last line past MARK matching REGEX
log_line() { tail -n +"$(( $1 + 1 ))" "$APPLOG" 2>/dev/null | grep -aE "$2" | tail -1; }
field() { grep -oE "[[:space:]]$1=[0-9]+" <<<"$2" | tail -1 | cut -d= -f2; }

wait_start_after() { # count, seconds
  local i
  for (( i = 0; i < $2 * 5; i++ )); do
    (( $(starts) > $1 )) && return 0
    sleep 0.2
  done
  return 1
}

launch() { # scale
  env MARSPOT_SESSION_BIN="$BIN/marspot-session" MARSPOT_CORE_BIN="$BIN/marspot-core" \
    MARSPOT_DEV_BADGE_MENU="$MENU_FILE" MARSPOT_DEV_INPUT="$INPUT" MARSPOT_DEV_BACKING_SCALE="$1" \
    MARSPOT_DEV_BUSY_BOUND_MS="$BOUND_MS" MARSPOT_LOG=debug \
    nohup "$BIN/marspot-shell" >>"$RUNLOG" 2>&1 < /dev/null &
  dev_record_pid $!
  disown
}

# play SCRIPT: menu choices and keys, the way a person's reach the app
# (bin/../src/app_menu_script.rs), and wait until they all were
play() {
  local m
  m=$(log_mark)
  printf '%s' "$1" > "$INPUT.tmp" && mv "$INPUT.tmp" "$INPUT"
  wait_log "$m" $'\tDEV_MENU_DONE\t' 30 || fail "the script '$1' was not played"
  [[ -z $(log_line "$m" $'\tDEV_MENU_STEP_FAILED\t') ]] || fail "a step of '$1' failed: $(log_line "$m" $'\tDEV_MENU_STEP_FAILED\t')"
}

# pick NEXT: the badge menu's pick of claude's profile NEXT for pane A
pick() {
  echo "$A $(( 0x4F480000 | 1 << 12 | $1 ))" > "$MENU_FILE.tmp" && mv "$MENU_FILE.tmp" "$MENU_FILE"
}

# shots NAME: both buffers of the window, as PNGs; prints their paths
shots() {
  local ids id out
  ids=$(grep -a 'create_pair' "$APPLOG" | tail -1 | grep -oE '(front|back)_id=[0-9]+' | cut -d= -f2)
  [[ -n $ids ]] || fail "$1: no window buffers were logged"
  for id in $ids; do
    out="$SHOTS/$1-$id.png"
    python3 "$ROOT/bin/_surface-png.py" "$id" "$out" >/dev/null || fail "$1: buffer $id unread"
    echo "$out"
  done
}

# the panes, by the shell's own list
panes() { "$BIN/marspot-shell" --panes 2>/dev/null | awk 'NR > 1 {print $1}'; }
