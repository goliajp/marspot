# shellcheck shell=bash
# bin/_lock-mark.sh — what a job of marspot says about itself when it
# takes a runner's bench lock.  Sourced; defines two functions.
#
# `bench-lock status` shows a holder's --until note on its line, whatever
# the command is; a window suite reads it there to tell a job of ours (a
# test run, a gate, a build, a bench, a fixture check, another window
# run) from another project's (bin/_e2e-own-jobs.py), also when the lock
# log, which names the directory a take was asked from, cannot be read.
# Every script of ours that takes the lock on a runner passes this, and
# every long or repeated one a key as well.

# lock_until WHEN KIND NAME: the `--until` words, quoted for one shell.
# WHEN is how long the hold is expected to last: seconds, or what
# bench-lock takes (+45m, 23:30, with a note after it); KIND says what
# the job is, NAME which copy or run
lock_until() {
  local when=$1
  [[ $when =~ ^[0-9]+$ ]] && when="+$when"
  printf -- '--until %q' "$when marspot-job $2 $3"
}

# lock_key KIND NAME: the `--key marspot:KIND:NAME` words.  bench-lock
# logs the key with what the hold cost, and the runners' scheduler learns
# from it how long such a job runs, so a job gives the same key on every
# run: KIND and NAME say what runs, never a date, a count, a pid or a
# copy's name (those go in --until).  The keys:
#   marspot:gate:test-sh             bin/test-remote.sh, the whole suite in
#                                    the gate's copy (test-marspot)
#   marspot:test:full, :filtered     the same from another copy, the whole
#                                    suite or a nextest filter
#   marspot:ci:remote-mac, -linux    bin/ci-remote.sh's two jobs
#   marspot:bench:fast, :full, :lanes, :size-tables
#                                    bin/bench-remote.sh by tier
#   marspot:bench:terminal-refresh   the bench host's daily refresh
#   marspot:bench:brew-upgrade       its terminal casks' upgrade first
#   marspot:measure:multi, :others   bin/remote-measure-*.sh
#   marspot:e2e:build                bin/test-e2e-remote.sh's release build
#   marspot:e2e:SUITE                a window suite, SUITE without .sh
#   marspot:e2e:bench-SUITE          a suite whose bench hold builds first
#                                    (the bench host's measuring run,
#                                    E2E_LOCK=bench)
#   marspot:e2e:isolated-SUITE       its solo rerun under gui, same host
#   marspot:e2e:isolated-bench-SUITE its solo rerun under bench on the
#                                    bench host, built in the hold
#   marspot:e2e:embed-launchd        bin/test-embed-launchd.sh
#   marspot:mobile:build-ios, :build-android
#                                    bin/test-mobile-ios.sh's and
#                                    bin/test-mobile-android.sh's builds
#   marspot:e2e:test-mobile-ios, :test-mobile-android
#                                    their simulator and emulator runs
#   marspot:release:update-test      bin/test-release-update.sh
#   marspot:release:fresh-install    bin/test-fresh-install.sh
#   marspot:fixtures:appkit          bin/appkit-fixtures.sh
# A transfer of a few seconds (remote-sync's own --brief hold) has none.
lock_key() {
  [[ $1 =~ ^[a-z][a-z0-9-]*$ && $2 =~ ^[a-z][a-z0-9.-]*$ && ! $2 =~ [0-9]{4} ]] || {
    echo "lock_key: '$1' '$2' is not a fixed key (lowercase words, no dates or counts)" >&2
    return 2
  }
  printf -- '--key marspot:%s:%s' "$1" "$2"
}
