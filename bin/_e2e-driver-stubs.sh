# shellcheck shell=bash
# shellcheck disable=SC2034 # failed is read by the tests that source it
# The stand-ins of bin/test-e2e-remote.sh's tests (test-e2e-driver-signal.sh,
# test-e2e-own-jobs.sh): sourced after ROOT, T (a scratch directory), NAME
# (the remote copy's name), LOCK (the driver's local lock), drv="" and
# failed=0 are set.  The ssh stand-in runs the suite's command, the stop
# command and the check for jobs of ours locally, each in a process group
# of its own as sshd would, with the "remote" tree under a scratch HOME and
# /tmp/ moved into the scratch directory; every other remote call is only
# written down.  `bench-lock status` prints $S/status.N on its Nth call
# (or $S/status), and the lock log is $S/lock.log.

# only the pids the stand-ins wrote down
cleanup() {
  local f
  [[ -n $drv ]] && { kill -TERM "$drv" 2>/dev/null || true; }
  for f in "$T"/*/*.pid; do
    [[ -f $f ]] && { kill -TERM "$(cat "$f")" 2>/dev/null || true; }
  done
  rm -rf "${T:?}" "${LOCK:?}"
}

check() { # description, then a command that holds
  local what=$1
  shift
  if "$@"; then echo "  ok    $what"; else echo "  FAIL  $what"; failed=1; fi
}

gone() {
  local i
  for ((i = 0; i < 30; i++)); do
    kill -0 "$1" 2>/dev/null || return 0
    sleep 0.1
  done
  return 1
}

# the line of the first match of $2 in $1, or 0
line_of() { grep -n -m1 -- "$2" "$1" | cut -d: -f1 || true; }

before() { # file, first, then: both present, first earlier
  local a b
  a="$(line_of "$1" "$2")"
  b="$(line_of "$1" "$3")"
  [[ -n $a && -n $b ]] && ((a < b))
}

# stub_hosts DIR: the allowlist copied into DIR, the stand-in hosts on it;
# the lists are only ever widened in such a copy, never through the
# environment, so a real run cannot widen them by accident
stub_hosts() {
  cp "$ROOT/bin/_e2e-hosts.sh" "$1/"
  sed -i '' -e 's/^E2E_WINDOW_HOSTS=.*/E2E_WINDOW_HOSTS="stub.invalid gui.invalid"/' \
    -e 's/^E2E_MEASURE_WINDOW_HOSTS=.*/E2E_MEASURE_WINDOW_HOSTS="bench.invalid"/' "$1/_e2e-hosts.sh"
  grep -q '^E2E_WINDOW_HOSTS="stub.invalid gui.invalid"$' "$1/_e2e-hosts.sh" &&
    grep -q '^E2E_MEASURE_WINDOW_HOSTS="bench.invalid"$' "$1/_e2e-hosts.sh"
}

# $1 scenario; writes the stand-ins and the driver's copy under $T/$1
setup() {
  local S="$T/$1" R="$T/$1/home/work/$NAME"
  mkdir -p "$S/root/bin" "$S/stubs" "$S/tmp" "$R/bin"
  cp "$ROOT/bin/test-e2e-remote.sh" "$ROOT/bin/_e2e-remote-lib.sh" "$ROOT/bin/_e2e-suites.sh" \
    "$ROOT/bin/_e2e-host-share.sh" "$ROOT/bin/_lock-mark.sh" "$ROOT/bin/_git-sha.sh" \
    "$ROOT/bin/_e2e-lock-kind.sh" "$ROOT/bin/_e2e-attempt.sh" "$ROOT/bin/_e2e-run-group.sh" \
    "$ROOT/bin/_e2e-measure-host.sh" "$ROOT/bin/_copy-lock.sh" "$ROOT/bin/_e2e-run-end.sh" "$S/root/bin/"
  stub_hosts "$S/root/bin"
  : >"$S/root/bin/test-first.sh"
  [[ $1 != malformed ]] || echo '# e2e-dock-tiles-max: x' >"$S/root/bin/test-first.sh"
  : >"$S/root/bin/test-second.sh"
  # the real lists check would see every listed suite missing from this copy
  if [[ $1 == lists ]]; then
    printf '#!/bin/bash\necho "FAIL: test-new.sh is a window suite in neither"\nexit 1\n'
  else
    printf '#!/bin/bash\nexit 0\n'
  fi >"$S/root/bin/test-e2e-suite-lists.sh"
  chmod +x "$S/root/bin/test-e2e-suite-lists.sh"
  git -C "$S/root" init -q
  git -C "$S/root" add -A
  git -C "$S/root" -c user.name=t -c user.email=t@localhost commit -qm t

  cp "$ROOT/bin/_bounded.sh" "$ROOT/bin/_e2e-own-jobs.py" "$ROOT/bin/_e2e-old-runs.sh" "$ROOT/bin/_e2e-run-left.sh" "$R/bin/"
  if [[ $1 == left || $1 == old || $1 == norm || $1 == own-* || $1 == lock-* ]]; then
    printf '#!/bin/bash\nexit 0\n' >"$R/bin/test-first.sh"
  else
    printf '#!/bin/bash\necho $$ >"%s/suite.pid"\nexec sleep 60\n' "$S" >"$R/bin/test-first.sh"
  fi
  printf '#!/bin/bash\necho "kill-sandbox held=${STUB_LOCK_HELD:-0} $*" >>"%s/events"\n' "$S" \
    >"$R/bin/kill-sandbox-marspot.sh"
  printf '#!/bin/bash\necho "lsregister held=${STUB_LOCK_HELD:-0} $*" >>"%s/events"\n' "$S" >"$R/bin/_lsregister.sh"
  printf '#!/bin/bash\necho "tcc-stream held=${STUB_LOCK_HELD:-0} $*" >>"%s/events"\n' "$S" >"$R/bin/_tcc-stream.sh"
  # the check finds a record left behind (in "old" and "norm", nothing); in "snap"
  # the snapshot takes long enough to be stopped in
  local slow="" found='left: record: Foreground pid=1 /tmp/msp-e2e-x/Marspot.app\nclean=1' found_rc=1
  [[ $1 == snap ]] && slow="[[ \$1 == snap ]] && { echo \$\$ >\"$S/snap.pid\"; exec sleep 30; }"
  [[ $1 == old || $1 == norm ]] && { found='clean=0'; found_rc=0; }
  cat >"$R/bin/_e2e-suite-clean.sh" <<EOF
#!/bin/bash
echo "suite-clean \$1 held=\${STUB_LOCK_HELD:-0}" >>"$S/events"
$slow
[[ \$1 == check ]] || exit 0
# \$S/clean.N: what the Nth check finds, its last line clean=RC
n=\$(( \$(cat "$S/clean.n" 2>/dev/null || echo 0) + 1 ))
echo \$n >"$S/clean.n"
if [[ -f "$S/clean.\$n" ]]; then
  # the suite's status is 0 unless the file says otherwise
  { grep -q '^suite_rc=' "$S/clean.\$n" || echo suite_rc=0; cat "$S/clean.\$n"; } >"\$3"
  exit "\$(sed -n 's/^clean=//p' "$S/clean.\$n")"
fi
printf 'suite_rc=0\n$found\n' >"\$3"
exit $found_rc
EOF

  cat >"$S/stubs/ssh" <<EOF
#!/bin/bash
printf '%s\n' "\$*" >>"$S/ssh.log"
# \$S/gone-after holds N: the host answers no login after its Nth hold
# ends, as when it is restarted the moment the lock is let go
[[ -e "$S/host-gone" ]] && { echo "ssh: connect to host: Operation timed out" >&2; exit 255; }
# the far side keeps its own clock: a stand-in for this machine's leaves PATH
studio="$S/studio:"
PATH="\${PATH//"\$studio"/}"
cmd="\${!#}"
cmd="\${cmd//\/tmp\//$S/tmp/}"
cmd="\${cmd//\/usr\/local\/bin\/bench-lock/$S/stubs/bench-lock}"
# the login shell's profile is this machine's, not the far side's
cmd="\${cmd//\/bin\/bash -lc/bash -c}"
case "\$cmd" in
  *"lsappinfo list"*)
    [[ -e "$S/noconsole" ]] && { echo 'no console here'; exit 0; }
    echo '1) "Dock" ASN:0x0-0x1:'
    echo '    bundle path="/System/Library/CoreServices/Dock.app"'
    exit 0 ;;
  *bench-lock*bin/test-*.sh*|*bench-lock*bin/_build_then.sh*)
    held=(env HOME="$S/home" E2E_BENCH_LOCK="$S/stubs/bench-lock" E2E_LOCK_LOG="$S/lock.log" perl -e 'setpgrp(0, 0); exec @ARGV or die' bash -c "\$cmd")
    [[ -e "$S/gone-after" ]] || exec "\${held[@]}"
    n=\$(( \$(cat "$S/hold.n" 2>/dev/null || echo 0) + 1 ))
    echo \$n >"$S/hold.n"
    rc=0
    "\${held[@]}" || rc=\$?
    [[ \$n == "\$(cat "$S/gone-after")" ]] && touch "$S/host-gone"
    exit \$rc ;;
  *"kill -TERM -- -"*)
    exec bash -c "\$cmd" ;;
  *_e2e-own-jobs.py)
    exec env HOME="$S/home" E2E_BENCH_LOCK="$S/stubs/bench-lock" E2E_LOCK_LOG="$S/lock.log" bash -c "\$cmd" ;;
  # the removal of a suite's sandbox (refused in "norm": the host takes
  # no such login), and the listings of this run's and earlier runs'
  *"sh -c 'rm -rf "*)
    [[ -e "$S/norm" ]] && { echo "ssh: connect to host: Connection refused" >&2; exit 255; }
    exec env HOME="$S/home" bash -c "\$cmd" ;;
  *_e2e-old-runs.sh*|*_e2e-run-left.sh*)
    exec env HOME="$S/home" bash -c "\$cmd" ;;
esac
exit 0
EOF
  # in "lockwait" (and "filtergone", "outgone") the lock is never got:
  # another job holds it all along
  local held=""
  [[ $1 == lockwait || $1 == filtergone || $1 == outgone ]] &&
    held="echo \$\$ >\"$S/lockwait.pid\"; sleep 30 & wait; exit 143"
  # the filter of a hold's output (remote_held) says who it is; not a
  # .pid file, which cleanup would signal long after it ended
  printf '#!/bin/bash\necho $$ >"%s/tee.who"\nexec /usr/bin/tee "$@"\n' "$S" >"$S/stubs/tee"
  cat >"$S/stubs/bench-lock" <<EOF
#!/bin/bash
if [[ \$1 == status ]]; then
  n=\$(( \$(cat "$S/status.n" 2>/dev/null || echo 0) + 1 ))
  echo \$n >"$S/status.n"
  f="$S/status.\$n"
  [[ -f \$f ]] || f="$S/status"
  cat "\$f" 2>/dev/null
  exit 0
fi
# like the real one: a signal is acted on once the command returns
echo \$\$ >"$S/bench-lock.pid"
trap 'exit 143' TERM INT HUP
$held
mode=\$1
shift
opts=""
while [[ \$1 == --* ]]; do
  case \$1 in --brief) opts+=" \$1"; shift ;; *) opts+=" \$1 \$2"; shift 2 ;; esac
done
# \$S/refuse.MODE: a hold of that mode is not got within its --max-wait;
# \$S/refuse.rerun: nor is the solo rerun's
[[ -e "$S/refuse.\$mode" || ( -e "$S/refuse.rerun" && \$opts == *"isolated rerun"* ) ]] \
  && { echo "bench-lock gave up \$mode\$opts" >>"$S/events"; exit 75; }
trap 'echo "bench-lock released" >>"$S/events"' EXIT
echo "bench-lock holding \$mode nested=\${STUB_LOCK_HELD:-0}\$opts" >>"$S/events"
STUB_LOCK_HELD=1 "\$@"
exit \$?
EOF
  if [[ $1 == sync ]]; then
    printf '#!/bin/bash\nsleep 60 &\necho $! >"%s/sync-child.pid"\necho $$ >"%s/sync.pid"\nwait\n' "$S" "$S" \
      >"$S/stubs/remote-sync"
  else
    printf '#!/bin/bash\nexit 0\n' >"$S/stubs/remote-sync"
  fi
  printf '#!/bin/bash\nexit 0\n' >"$S/stubs/scp"
  chmod +x "$S/stubs/"* "$R/bin/"*
}

dump() {
  local S="$T/$1"
  echo "--- $1: driver output"
  cat "$S/driver.log"
  echo "--- $1: ssh calls"
  cat "$S/ssh.log" 2>/dev/null || true
  echo "--- $1: far-side events"
  cat "$S/events" 2>/dev/null || true
}
