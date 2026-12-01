#!/usr/bin/env bash
# bin/test-e2e-suite-lists.sh — every window suite is either in the
# default run or left out of it with a reason (bin/_e2e-suites.sh:
# DEFAULT_SUITES and E2E_EXCLUDED), and every exclusion that is part of
# the release checks is in RELEASE_SUITES.  Local, opens nothing, builds
# nothing.
#
# A window suite is a bin/test-*.sh that starts the app or one of its
# binaries, recognised by any line outside a comment that
#   - sources bin/_dev-sandbox.sh (the sandbox every app suite starts in),
#   - names marspot-shell, marspot-core or Marspot.app, or a path under
#     target/debug/ or target/release/ (a binary reached through a
#     variable, "$ROOT/target/release/$b"), or
#   - runs another bin/test-*.sh or a bin/measure-*.sh, by name or through
#     a variable ("$ROOT/bin/$suite", "bin/measure-$what.sh"): a suite
#     made of other suites or of a measurement of the app.
# Not suites: the three runners in RUNNERS below, and a script that
# matches but starts nothing, which says so in a line
#   # e2e-no-window: why
# (each of the runner's own local checks, bin/test-e2e-*.sh, has one).
# Limit: a script that reaches the app only through a variable set in a
# file it sources other than bin/_dev-sandbox.sh, or through a command
# put together at run time, is not recognised.
#
# Also fails on a listed name with no file, a name in both lists or
# twice in one, and an exclusion with no reason.
#   bin/test-e2e-suite-lists.sh            # the repository's bin/
#   BIN=<dir> bin/test-e2e-suite-lists.sh  # another directory of suites
# The recogniser itself: bin/test-e2e-suite-lists-fixture.sh.
set -uo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
BIN="${BIN:-$ROOT/bin}"
# shellcheck source=bin/_e2e-suites.sh
source "$BIN/_e2e-suites.sh"

failures=0
fail() { echo "FAIL: $*"; failures=$((failures + 1)); }

# they run the suites named to them and are not one
RUNNERS=" test-e2e-remote.sh test-remote.sh test-all.sh "
SUITE_RE='_dev-sandbox\.sh|marspot-(shell|core)([^-a-z]|$)|Marspot\.app|target/(debug|release)/'
SUITE_RE+='|bin/(test|measure)-[a-z0-9-]+\.sh|bin/(test|measure)-\$'
SUITE_RE+='|bin/\$\{?[A-Za-z_][A-Za-z0-9_]*\}?(\.sh)?([^A-Za-z0-9_/.]|$)'

is_window_suite() { # file
  [[ $RUNNERS != *" ${1##*/} "* ]] || return 1
  ! grep -qE '^# e2e-no-window: [^[:space:]]' "$1" || return 1
  grep -vE '^[[:space:]]*#' "$1" | grep -qE "$SUITE_RE"
}

listed=" "
for s in "${DEFAULT_SUITES[@]}"; do
  [[ $listed == *" $s "* ]] && fail "$s is in DEFAULT_SUITES twice"
  listed+="$s "
done
for e in "${E2E_EXCLUDED[@]}"; do
  s=${e%%: *} why=${e#*: }
  [[ $e == *": "* && -n ${why// /} ]] || fail "excluded '$e' has no reason (want 'name: reason')"
  [[ $listed == *" $s "* ]] && fail "$s is both in DEFAULT_SUITES and excluded, or excluded twice"
  listed+="$s "
done
for s in $listed; do
  [[ -f $BIN/$s ]] || fail "$s is listed but $BIN/$s does not exist"
done

# what the release checks run: each one excluded from the default run,
# and every exclusion that says it is part of them listed
excluded=" "
for e in "${E2E_EXCLUDED[@]}"; do excluded+="${e%%: *} "; done
release=" "
for s in ${RELEASE_SUITES[@]+"${RELEASE_SUITES[@]}"}; do
  [[ $release == *" $s "* ]] && fail "$s is in RELEASE_SUITES twice"
  release+="$s "
  [[ $excluded == *" $s "* ]] || fail "$s is in RELEASE_SUITES but not in E2E_EXCLUDED"
done
for e in "${E2E_EXCLUDED[@]}"; do
  s=${e%%: *}
  [[ $e == *"part of the release checks"* && $release != *" $s "* ]] && fail "$s says it is part of the release checks but is not in RELEASE_SUITES"
done

window=0
for f in "$BIN"/test-*.sh; do
  is_window_suite "$f" || continue
  window=$((window + 1))
  s=${f##*/}
  [[ $listed == *" $s "* ]] || fail "$s is a window suite in neither DEFAULT_SUITES nor E2E_EXCLUDED"
done

echo "window suites: $window; default: ${#DEFAULT_SUITES[@]}; excluded: ${#E2E_EXCLUDED[@]}"
# a recogniser that matches nothing would pass every tree
(( window > 0 )) || fail "no window suite recognised in $BIN"
(( failures == 0 )) && echo "PASS" || echo "$failures failure(s)"
(( failures == 0 ))
