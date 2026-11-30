#!/usr/bin/env bash
# bin/test-run-reaper.sh — a run of bin/test.sh leaves no process behind
# (bin/_test-run-reap.sh), over a stand-in of the run that sources the
# same file and marks itself the same way:
#
#   killed : a test is ended the way nextest ends one on its timeout,
#            TERM then KILL to its process group; a daemon it started in
#            a session of its own outlives it, and is ended when the run
#            exits, with the run's state dir
#   term   : the run's process group is told to stop, as bin/_bounded.sh
#            does; the run ends the daemon before it exits
#   nohup  : a daemon that ignores HUP is killed after the bound
#
# The daemon is compiled here, as the codex stand-in's launcher is, and
# has a child running /bin/sleep: on macOS the environment of an
# Apple-signed program cannot be read, so that child is found as the
# daemon's.  Another process of the run starts a new daemon when it is
# told to hang up, as a codex stand-in may while the run ends it; a later
# pass ends that one.  In every case a process without the run's entry is left
# alone: one without the variable, one with another run's value, and one
# that has the exact entry on its command line but not in its
# environment.
#
# Runs in a few seconds; compiles one C file and starts no marspot binary.
# e2e-no-window: drives the run-end reaper over sleeping processes; launches nothing
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
T="$(mktemp -d /tmp/marspot-reaper-test.XXXXXX)"
STARTED=()
failed=0

cleanup() {
  local p
  for p in ${STARTED[@]+"${STARTED[@]}"} $(cat "$T"/*/*.pid 2>/dev/null); do
    ispid "$p" || continue
    kill -KILL "$p" 2>/dev/null || true
  done
  # the stand-in test's /bin/sleep outlives the run when only the run's
  # group is told to stop, and its environment cannot be read
  for p in $(cat "$T"/*/test.pgid 2>/dev/null); do
    ispid "$p" && ((p > 1)) || continue
    kill -KILL -- "-$p" 2>/dev/null || true
  done
  rm -rf "${T:?}"
}
trap cleanup EXIT

check() {
  local what=$1
  shift
  if "$@"; then echo "  ok: $what"; else echo "  FAIL: $what"; failed=1; fi
}
# a pid file holding -1 or 0 would turn `kill` on every process of the user
ispid() { [[ $1 =~ ^[1-9][0-9]*$ ]]; }
alive() { ispid "$1" && kill -0 "$1" 2>/dev/null; }
gone() { ispid "$1" && ! kill -0 "$1" 2>/dev/null; }
waitfor() {
  local i
  for ((i = 0; i < 100; i++)); do [[ -s $1 ]] && return 0; sleep 0.1; done
  echo "FAIL: $1 never written"
  exit 1
}

# `sleeper` sleeps in a session of its own.  `sleeper daemon DIR [hup]`
# is the codex stand-in's daemon: it forks, the parent exits, the child
# calls setsid, starts /bin/sleep under itself and writes both pids into
# DIR; with `hup` it ignores HUP.
cat >"$T/sleeper.c" <<'EOF'
#include <signal.h>
#include <stdio.h>
#include <string.h>
#include <unistd.h>
static void note(const char *dir, const char *name, int pid) {
    char tmp[1024], path[1024];
    snprintf(tmp, sizeof tmp, "%s/%s.tmp", dir, name);
    snprintf(path, sizeof path, "%s/%s", dir, name);
    FILE *f = fopen(tmp, "w");
    fprintf(f, "%d\n", pid);
    fclose(f);
    rename(tmp, path);
}
int main(int argc, char **argv) {
    if (argc > 2 && strcmp(argv[1], "respawn") == 0) {
        sigset_t hup;
        int sig;
        sigemptyset(&hup);
        sigaddset(&hup, SIGHUP);
        sigprocmask(SIG_BLOCK, &hup, 0);
        setsid();
        note(argv[2], "respawn.pid", getpid());
        sigwait(&hup, &sig);
        pid_t late = fork();
        if (late < 0) _exit(1);
        if (late == 0) {
            sigprocmask(SIG_UNBLOCK, &hup, 0);
            setsid();
            for (;;) pause();
        }
        /* written before this one exits: the pass that ends this one
           waits for it, and the next pass may end the new one before
           it has run a line of its own */
        note(argv[2], "late.pid", late);
        return 0;
    }
    if (argc > 2 && strcmp(argv[1], "daemon") == 0) {
        if (fork()) return 0;
        if (argc > 3) signal(SIGHUP, SIG_IGN);
    }
    setsid();
    if (argc > 2 && strcmp(argv[1], "daemon") == 0) {
        pid_t c = fork();
        if (c < 0) _exit(1);
        if (c == 0) {
            execl("/bin/sleep", "sleep", "300", (char *)0);
            _exit(127);
        }
        note(argv[2], "child.pid", c);
        note(argv[2], "daemon.pid", getpid());
    }
    for (;;) pause();
}
EOF
cc -O1 -o "$T/sleeper" "$T/sleeper.c"

# the run: marks itself as bin/test.sh does, then runs one "test" in a
# process group of its own (as nextest does) that starts the daemon
cat >"$T/run.sh" <<EOF
#!/usr/bin/env bash
set -euo pipefail
source "$ROOT/bin/_test-run-reap.sh"
S=\$(mktemp -d "$T/state.XXXXXX")
test_run_mark "\$S"
echo "\$TEST_RUN_MARSPOT \$S" >"\$1/run.id"
set -m
( "$T/sleeper" daemon "\$1" \${2:-}; "$T/sleeper" respawn "\$1" & exec sleep 300 ) &
echo \$! >"\$1/test.pgid"
set +m
wait \$! || true
EOF
chmod +x "$T/run.sh"

# $1 case dir; starts the run, waits for its daemon, starts the bystanders
start_case() {
  local C=$1 id
  mkdir -p "$C"
  set -m
  "$T/run.sh" "$C" "${2:-}" 2>"$C/run.log" &
  RUN=$!
  set +m
  STARTED+=("$RUN")
  waitfor "$C/daemon.pid"
  waitfor "$C/respawn.pid"
  waitfor "$C/test.pgid"
  read -r id STATE <"$C/run.id"
  env -u TEST_RUN_MARSPOT "$T/sleeper" &
  NOVAR=$!
  TEST_RUN_MARSPOT="${id}0" "$T/sleeper" &
  OTHER=$!
  env -u TEST_RUN_MARSPOT "$T/sleeper" "TEST_RUN_MARSPOT=$id" &
  ARGONLY=$!
  STARTED+=("$NOVAR" "$OTHER" "$ARGONLY")
  disown -a
  DAEMON=$(cat "$C/daemon.pid")
  CHILD=$(cat "$C/child.pid")
  sleep 0.3
}

# waits up to 15 s for the run to exit, then checks the case
finish_case() {
  local C=$1 i
  for ((i = 0; i < 150; i++)); do alive "$RUN" || break; sleep 0.1; done
  check "the run has exited" gone "$RUN"
  check "the daemon is ended" gone "$DAEMON"
  check "the daemon's /bin/sleep is ended" gone "$CHILD"
  check "one was started while the run ended" test -s "$C/late.pid"
  LATE=$(cat "$C/late.pid" 2>/dev/null || echo none)
  check "and is ended" gone "$LATE"
  check "it said it ended that one" grep -q "ending $LATE " "$C/run.log"
  check "the state dir is removed" test ! -e "$STATE"
  check "it said what it ended" grep -q "ending $DAEMON " "$C/run.log"
  check "no variable: left alone" alive "$NOVAR"
  check "another run's value: left alone" alive "$OTHER"
  check "the entry only as an argument: left alone" alive "$ARGONLY"
  kill -KILL "$NOVAR" "$OTHER" "$ARGONLY" 2>/dev/null || true
}

echo "killed: a test ended on its timeout leaves its daemon"
start_case "$T/killed"
pg=$(cat "$T/killed/test.pgid")
kill -TERM -- "-$pg"
sleep 0.5
kill -KILL -- "-$pg" 2>/dev/null || true
finish_case "$T/killed"

echo "term: the run's group is told to stop"
start_case "$T/term"
kill -TERM -- "-$RUN"
finish_case "$T/term"
check "it counted what it ended" grep -q "leftover process(es)" "$T/term/run.log"

echo "nohup: a daemon that ignores HUP is killed"
start_case "$T/nohup" hup
kill -TERM -- "-$RUN"
finish_case "$T/nohup"
check "said it sent KILL" grep -q "$DAEMON ignored HUP; sending KILL" "$T/nohup/run.log"

if ((failed)); then
  echo "FAIL: bin/test-run-reaper.sh"
  for f in "$T"/*/run.log; do echo "--- $f"; cat "$f"; done
  exit 1
fi
echo "PASS: bin/test-run-reaper.sh"
