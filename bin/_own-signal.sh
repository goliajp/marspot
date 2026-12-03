# shellcheck shell=bash
#
# sig -SIG PID for the suites that walk the app through its states:
# signals a process this run started, and no other.  Sourced by
# _ownership-lib.sh after _dev-sandbox.sh, with SB (the run's scratch
# directory), RUN_START (epoch seconds) and BY_SECS (how long the
# bystander sleeps, the run's own number) set.
#
# A pid read from a file or a record can have gone to someone else by the
# time it is used, so what runs under it is read at that moment: it
# started within this run, and its program is this sandbox's app or
# session (_dev_is_ours), one below SB, the launcher script of SB, or the
# bystander start_walk leaves in pane 2.  The number itself says nothing:
# pids start over at 100 once they reach 99999, and a limit of 300 here
# left a program with pid 209 in the Dock.  (`ps -o comm=` is argv[0]: good
# enough with SB's random name in it.)  Test: bin/test-own-signal.sh.

# the program of PID is one this run starts
_own_program() {
  local exe args sb="${SB#/private}"
  _dev_is_ours "$1" && return 0
  exe="$(ps -ww -o comm= -p "$1" 2>/dev/null)"
  args="$(ps -ww -o command= -p "$1" 2>/dev/null)"
  [[ -n $sb && ${exe#/private} == "$sb"/?* ]] && return 0
  [[ -n $sb && $args == "/bin/sh $SB/launcher.sh" ]] && return 0
  [[ -n ${BY_SECS:-} && $args == "sleep $BY_SECS" ]]
}

sig() { # -SIG pid
  local born
  [[ $2 =~ ^[1-9][0-9]*$ ]] && (( $2 > 1 )) || { echo "    (refused to signal '$2': not a process id)" >&2; return 1; }
  born="$(LC_ALL=C ps -o lstart= -p "$2" 2>/dev/null)"
  [[ -n $born ]] || return 1
  born="$(LC_ALL=C date -j -f '%a %b %d %T %Y' "$born" +%s 2>/dev/null)"
  [[ $born =~ ^[0-9]+$ ]] && (( born >= RUN_START )) || { echo "    (refused to signal $2: started '$born', this run at $RUN_START)" >&2; return 1; }
  _own_program "$2" || { echo "    (refused to signal $2: not a program of this run: $(ps -ww -o command= -p "$2" 2>/dev/null | cut -c1-200))" >&2; return 1; }
  kill "$1" "$2" 2>/dev/null
}
