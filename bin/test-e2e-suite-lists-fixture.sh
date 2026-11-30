#!/usr/bin/env bash
# bin/test-e2e-suite-lists-fixture.sh — bin/test-e2e-suite-lists.sh
# recognises a window suite that reaches the app only through a variable:
# a binary under target/release/, another suite as bin/$name, a
# measurement as bin/measure-$what.sh; and leaves out a script that
# matches but says `# e2e-no-window:`.  Each case is a mini script in a
# scratch directory given as BIN.  Local, opens nothing, builds nothing.
# e2e-no-window: runs the lists check over a scratch directory of stand-in scripts; launches nothing
set -uo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
T="$(mktemp -d /tmp/marspot-e2e-lists.XXXXXX)"
trap 'rm -rf "${T:?}"' EXIT
failed=0
check() { # what, command...
  local what=$1; shift
  if "$@"; then echo "PASS: $what"; else echo "FAIL: $what"; failed=1; fi
}

# each positive carries exactly one of the patterns, and none of the older ones
cat > "$T/test-fx-binary.sh" <<'SH'
#!/usr/bin/env bash
for b in shell core; do "$ROOT/target/release/$b" --version; done
SH
cat > "$T/test-fx-suite.sh" <<'SH'
#!/usr/bin/env bash
for suite in one two; do "$ROOT/bin/$suite"; done
SH
cat > "$T/test-fx-measure.sh" <<'SH'
#!/usr/bin/env bash
what=frame; "$ROOT/bin/measure-$what.sh"
SH
cat > "$T/test-fx-quiet.sh" <<'SH'
#!/usr/bin/env bash
# e2e-no-window: only lists the suites it would run
for suite in one two; do echo "$ROOT/bin/$suite"; done
SH
# bash 3.2 has no empty array under set -u: one suite is always excluded
cat > "$T/test-fx-excluded.sh" <<'SH'
#!/usr/bin/env bash
source "$ROOT/bin/_dev-sandbox.sh"
SH
POSITIVE=(test-fx-binary.sh test-fx-suite.sh test-fx-measure.sh)

lists() { # suites in DEFAULT_SUITES...: the check's output
  printf 'DEFAULT_SUITES=(%s)\nE2E_EXCLUDED=("test-fx-excluded.sh: kept out")\n' "$*" > "$T/_e2e-suites.sh"
  BIN="$T" "$ROOT/bin/test-e2e-suite-lists.sh" 2>&1
}

out=$(lists "${POSITIVE[@]}")
echo "$out" | sed 's/^/    /'
check "all three listed: the check passes" grep -qx PASS <<<"$out"
check "and counts them and the excluded one, not the one marked e2e-no-window" grep -q '^window suites: 4;' <<<"$out"
check "the marked script is named nowhere" bash -c '! grep -q test-fx-quiet.sh <<<"$1"' _ "$out"

for drop in "${POSITIVE[@]}"; do
  keep=()
  for s in "${POSITIVE[@]}"; do [[ $s == "$drop" ]] || keep+=("$s"); done
  out=$(lists "${keep[@]}")
  check "$drop left out of both lists: the check fails on it" \
    grep -q "^FAIL: $drop is a window suite in neither" <<<"$out"
done

# the marker is what keeps it out: without it the same script is a suite
sed -i '' '/^# e2e-no-window:/d' "$T/test-fx-quiet.sh"
out=$(lists "${POSITIVE[@]}")
check "the marked script without its marker: the check fails on it" \
  grep -q "^FAIL: test-fx-quiet.sh is a window suite in neither" <<<"$out"

(( failed == 0 )) && echo "ALL PASS" || echo "SOME FAILED"
(( failed == 0 ))
