# shellcheck shell=bash
# bin/_test-run-end-cases.sh — the stop of a fresh install or release
# update (bin/_run-end.sh) over stand-in processes, sourced by
# bin/test-lsregister.sh with T, ROOT, check, not and STOP_PIDS:
#
#   note   : a process recorded as soon as it is started is stopped though
#            it never shows the name asked for (a warning says so), and
#            one whose command changes by exec after it was recorded too
#   adopt  : the last `&`, stopped before its run_note, is still stopped
#   shells : a pane shell is recorded when it is a zsh started in the run,
#            the child of a marspot-session started in the run; a zsh
#            that is neither its child nor on its terminal is not

TOOLS="$T/run-end"
mkdir -p "$TOOLS"
cp "$ROOT/bin/_stop-pids.sh" "$TOOLS/"
ours() { :; }
# shellcheck source=bin/_run-end.sh
source "$ROOT/bin/_run-end.sh"
gone() { ! kill -0 "$1" 2>/dev/null; }

echo "note: recorded at the fork, stopped by its start time"
RUN_T0=$(date +%s)
sleep 60 &
never=$!
bash -c 'sleep 1; exec sleep 61' &
execs=$!
STOP_PIDS+=("$never" "$execs")
disown -a
warn="$(run_note "$never" Python)"
check "a name never seen: recorded, said ($warn)" grep -q "^warn: pid $never did not show as Python" <<<"$warn"
check "recorded by its start time alone" grep -qx "$never"$'\t'"$(run_ident "$never")" "$TOOLS/noted"
run_note "$execs" bash >/dev/null
sleep 1.5
check "the other one has exec'd since" test "$(ps -o comm= -p "$execs")" = sleep
run_stop
check "the one never named is stopped" gone "$never"
check "the one that exec'd is stopped" gone "$execs"
check "nothing said alive" test ! -s "$TOOLS/alive"

echo "adopt: a signal between the & and its run_note"
: >"$TOOLS/noted"
sleep 62 &
STOP_PIDS+=($!)
late=$!
disown -a
run_stop
check "the last & is stopped" gone "$late"

echo "shells: the registry's pane shells"
: >"$TOOLS/noted"
mkdir -p "$T/bin"
cp /bin/bash "$T/bin/marspot-session"
codesign -f -s - "$T/bin/marspot-session" 2>/dev/null
RUN_T0=$(date +%s)
/bin/zsh -c 'zmodload zsh/zselect; zselect -t 6600' &
stray=$!
# shellcheck disable=SC2016 # for the session's shell
"$T/bin/marspot-session" -c '/bin/zsh -c "zmodload zsh/zselect; zselect -t 6400" & echo $! >"$1/zsh"; wait' _ "$T" &
sess=$!
"$T/bin/marspot-session" -c 'sleep 65' &
other=$!
STOP_PIDS+=("$sess" "$other" "$stray")
disown -a
for ((i = 0; i < 50; i++)); do [[ -s $T/zsh ]] && break; sleep 0.1; done
pane=$(cat "$T/zsh")
STOP_PIDS+=("$pane")
run_shells "$pane:$sess" "$stray:$other"
check "the session's own shell is recorded" grep -q "^$pane"$'\t' "$TOOLS/noted"
check "a zsh that is not that session's child, on none of its terminals, is not" not grep -q "^$stray"$'\t' "$TOOLS/noted"
run_stop
check "the session's shell is stopped" gone "$pane"
check "the stray zsh still runs" not gone "$stray"
