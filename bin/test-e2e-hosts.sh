#!/usr/bin/env bash
# bin/test-e2e-hosts.sh — every script that starts window or Dock suites
# refuses a host outside bin/_e2e-hosts.sh before it reaches any runner,
# and a gui pick never lands outside it.  Locally: ssh, remote-sync,
# rsync, scp and devops are stubs that log their calls, and an allowed
# host stops at the check (MARSPOT_HOST_CHECK_ONLY=1), so no runner is
# reached and no suite runs.
# e2e-no-window: every runner tool is a stub and allowed hosts stop at the check
set -uo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
S="$(mktemp -d "${TMPDIR:-/tmp}/marspot-e2e-hosts.XXXXXX")"
trap 'rm -rf "${S:?}"' EXIT
mkdir "$S/stubs"
for tool in ssh remote-sync rsync scp; do
  printf '#!/bin/sh\necho "%s $*" >> "%s/calls"\nexit 0\n' "$tool" "$S" > "$S/stubs/$tool"
  chmod +x "$S/stubs/$tool"
done
# devops answers a pick of mini, eligible for every kind
cat > "$S/stubs/devops" <<STUB
#!/bin/sh
echo '{"device":"mini","scored":[{"device":"mini","excluded":null}]}'
STUB
chmod +x "$S/stubs/devops"

fails=0
fail() { echo "FAIL  $*"; fails=$((fails + 1)); }

# run <name> <want rc> <want text on stdout+stderr> <env…> -- <script args…>
run() {
  local name=$1 want=$2 text=$3 envs=() rc
  shift 3
  while [[ $1 != -- ]]; do envs+=("$1"); shift; done
  shift
  : > "$S/calls"
  (cd "$S" && env -u MARSPOT_GUI_HOST -u MARSPOT_BENCH_HOST -u MARSPOT_TEST_HOST -u HOST \
    PATH="$S/stubs:/usr/bin:/bin:/usr/sbin:/sbin" "${envs[@]}" \
    "$ROOT/bin/_bounded.sh" 120 "$@" </dev/null >"$S/out" 2>&1)
  rc=$?
  if [[ $rc != "$want" ]]; then
    fail "$name: exit $rc, want $want; output: $(tail -3 "$S/out")"
  elif ! grep -qF -- "$text" "$S/out"; then
    fail "$name: no '$text' in: $(tail -3 "$S/out")"
  elif [[ -s $S/calls ]]; then
    fail "$name: reached for a runner: $(cat "$S/calls")"
  else
    echo "ok    $name: $(grep -F -- "$text" "$S/out" | head -1 | cut -c1-110)"
  fi
}

e2e="$ROOT/bin/test-e2e-remote.sh"
suite=test-session-ownership.sh
refused="refusing to run"
for host in mini mini3 lx64 studio; do
  run "window suite, HOST=$host" 2 "on '$host'" HOST="$host" -- "$e2e" "$suite"
done
run "window suite, MARSPOT_GUI_HOST=mini" 2 "on 'mini'" MARSPOT_GUI_HOST=mini -- "$e2e" "$suite"
run "window suite, HOST=mini, check only" 2 "$refused" HOST=mini MARSPOT_HOST_CHECK_ONLY=1 -- "$e2e" "$suite"
run "window suite, HOST=mini2" 0 "may run on mini2" HOST=mini2 MARSPOT_HOST_CHECK_ONLY=1 -- "$e2e" "$suite"
# the pick offers mini; a window run takes the fallback instead
run "window suite, picked" 0 "may run on mini2" MARSPOT_HOST_CHECK_ONLY=1 -- "$e2e" "$suite"
run "measuring suite, bench host mini2" 2 "on 'mini2'" MARSPOT_BENCH_HOST=mini2 MARSPOT_GUI_HOST=mini4 \
  -- "$e2e" test-idle-wakeups.sh
run "measuring suite, bench host mini3" 0 "may run on mini3" MARSPOT_BENCH_HOST=mini3 MARSPOT_HOST_CHECK_ONLY=1 \
  -- "$e2e" test-idle-wakeups.sh
dmg="$S/none.dmg"
for host in mini mini2; do
  want=2 text="on '$host'"
  [[ $host == mini2 ]] && want=0 text="may run on mini2"
  run "release update, HOST=$host" "$want" "$text" HOST="$host" MARSPOT_HOST_CHECK_ONLY=1 \
    -- "$ROOT/bin/test-release-update.sh" "$dmg" "$S/rel"
  run "fresh install, HOST=$host" "$want" "$text" HOST="$host" MARSPOT_HOST_CHECK_ONLY=1 \
    -- "$ROOT/bin/test-fresh-install.sh" "$dmg"
  run "appkit fixtures, HOST=$host" "$want" "$text" HOST="$host" MARSPOT_HOST_CHECK_ONLY=1 \
    -- "$ROOT/bin/appkit-fixtures.sh"
done

# the pick itself: mini may take tests, never a window job
pick() {  # pick <kind>: the host marspot_host answers with the stub
  (cd "$S" && PATH="$S/stubs:/usr/bin:/bin" env -u MARSPOT_GUI_HOST -u MARSPOT_TEST_HOST -u MARSPOT_RUNNER_SKIP \
    bash -c 'ROOT=$1; source "$ROOT/bin/_host.sh"; marspot_host "$2" copy' _ "$ROOT" "$1" 2>/dev/null)
}
[[ $(pick test) == mini ]] && echo "ok    test pick of mini kept" || fail "test pick of mini: $(pick test)"
[[ $(pick gui) == mini2 ]] && echo "ok    gui pick of mini falls back to mini2" || fail "gui pick of mini: $(pick gui)"

(( fails == 0 )) && echo "PASS" || echo "FAIL: $fails"
(( fails == 0 ))
