#!/usr/bin/env bash
# bin/test-host-pick.sh — marspot_host against a stub `devops`, locally:
# an answer devops gives, the overrides, and every way to the fallback.
# The real devops is never called.
set -uo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
S="$(mktemp -d "${TMPDIR:-/tmp}/marspot-host-pick.XXXXXX")"
trap 'rm -rf "${S:?}"' EXIT
mkdir "$S/stubs"
# the stub answers what $S/answer holds and logs its arguments
cat > "$S/stubs/devops" <<STUB
#!/usr/bin/env bash
echo "\$*" >> "$S/calls"
case "\$(cat "$S/mode")" in
  fail) exit 1 ;;
  hang) sleep 30 ;;
  full) [[ "\$*" == *--wait* ]] && exit 75 ;;
  full-once) [[ "\$*" == *--wait* && ! -e "$S/once" ]] && { : > "$S/once"; exit 75; } ;;
esac
cat "$S/answer"
STUB
chmod +x "$S/stubs/devops"

fails=0
answer() {  # answer <device> <its excluded reason or null>
  printf '{"device":"%s","reason":"r","scored":[{"device":"%s","excluded":%s}]}\n' "$1" "$1" "$2" > "$S/answer"
}
check() {  # check <name> <expected host> <kind> [repo]
  local name=$1 want=$2 got
  shift 2
  got="$(cd "$S" && PATH="$S/stubs:${CHECK_PATH:-$PATH}" bash -c 'ROOT=$1; shift; source "$ROOT/bin/_host.sh"; marspot_host "$@"' \
    _ "$ROOT" "$@" 2>"$S/err")"
  echo $? > "$S/rc"
  if [[ $got == "$want" ]]; then
    echo "ok    $name: $got  ($(tail -1 "$S/err"))"
  else
    echo "FAIL  $name: got '$got', want '$want'; stderr: $(cat "$S/err")"
    fails=$((fails + 1))
  fi
}
unset MARSPOT_TEST_HOST MARSPOT_GUI_HOST MARSPOT_BENCH_HOST MARSPOT_RUNNER_SKIP

echo ok > "$S/mode"
answer mini2 null;            check "test pick" mini2 test test-marspot
grep -q -- '--kind test --platform macos-arm64 --repo test-marspot --json' "$S/calls" \
  || { echo "FAIL  pick args: $(cat "$S/calls")"; fails=$((fails + 1)); }
answer mini3 null;            check "bench pick devops scores as bench" mini3 bench bench-marspot
answer mini4 null;            check "bench pick outside the bench hosts" mini3 bench bench-marspot
answer mini2 '"no bench role"'; check "bench pick not a bench runner" mini3 bench bench-marspot
answer mini3 '"busy"';        check "bench pick is the fallback" mini3 bench
answer mini null;             MARSPOT_RUNNER_SKIP=mini check "skipped runner" mini2 test
answer mini null;             check "test pick of mini" mini test
answer mini null;             check "gui pick outside the window hosts" mini2 gui
answer 'a b' null;            check "malformed device" mini2 gui
echo 'not json' > "$S/answer"; check "not json" mini3 bench
echo fail > "$S/mode";        check "devops fails" mini2 gui
echo hang > "$S/mode";        check "devops hangs" mini2 test
# a waiting pick: one call, in the control plane's line
echo ok > "$S/mode"; : > "$S/calls"
answer mini null;             check "waiting pick" mini test ci-marspot 30
[[ $(wc -l < "$S/calls") -eq 1 ]] && grep -q -- '--repo ci-marspot --wait --max-wait 30 --json' "$S/calls" \
  || { echo "FAIL  waiting pick args: $(cat "$S/calls")"; fails=$((fails + 1)); }
# a waiting pick never falls back to a busy runner: devops is asked
# again, only ever waiting, until the whole wait is used, and then no
# host is given
refused() {  # refused <name> <stderr pattern>: no host, a non-zero exit, said why
  [[ $(cat "$S/rc") != 0 ]] && grep -q -- "$2" "$S/err" \
    || { echo "FAIL  $1: exit $(cat "$S/rc"), stderr: $(cat "$S/err")"; fails=$((fails + 1)); }
  ! grep -qv -- '--wait' "$S/calls" || { echo "FAIL  $1 asked without waiting: $(cat "$S/calls")"; fails=$((fails + 1)); }
}
export MARSPOT_PICK_RETRY_PAUSE=1
echo full-once > "$S/mode"; : > "$S/calls"; rm -f "$S/once"
answer mini null;             check "waiting pick asked again" mini test ci-marspot 30
[[ $(grep -c -- '--wait' "$S/calls") -eq 2 && $(wc -l < "$S/calls") -eq 2 ]] && grep -q 'asking again' "$S/err" \
  || { echo "FAIL  asked again: $(cat "$S/calls"); stderr: $(cat "$S/err")"; fails=$((fails + 1)); }
echo full > "$S/mode"; : > "$S/calls"
answer mini2 null;            check "waiting pick gave up" "" test ci-marspot 3
refused "waiting pick gave up" 'no test runner had room within 3s'
[[ $(wc -l < "$S/calls") -ge 2 ]] || { echo "FAIL  gave up after one ask: $(cat "$S/calls")"; fails=$((fails + 1)); }
echo fail > "$S/mode"; : > "$S/calls"
check "waiting pick fails" "" test ci-marspot 30
refused "waiting pick fails" 'the waiting pick failed (exit 1)'
echo ok > "$S/mode"; : > "$S/calls"
answer mini4 '"no test role"'; check "waiting pick not a runner" "" test ci-marspot 30
refused "waiting pick not a runner" 'does not score it as a test runner'
unset MARSPOT_PICK_RETRY_PAUSE
answer mini null;             MARSPOT_TEST_HOST=elsewhere check "override with a wait" elsewhere test ci-marspot 30
check "max-wait not a number" "" test ci-marspot soon
: > "$S/calls"
MARSPOT_BENCH_HOST=elsewhere check "override" elsewhere bench
[[ ! -s $S/calls ]] || { echo "FAIL  override still called devops"; fails=$((fails + 1)); }
# a PATH without the stub and without any real devops
mv "$S/stubs/devops" "$S/devops.off"
CHECK_PATH=/usr/bin:/bin check "devops missing" mini2 gui
: > "$S/calls"
CHECK_PATH=/usr/bin:/bin check "devops missing with a wait" "" test ci-marspot 30
refused "devops missing with a wait" 'devops is not on PATH'

(( fails == 0 )) && echo "PASS" || echo "FAIL: $fails"
(( fails == 0 ))
