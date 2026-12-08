#!/usr/bin/env bash
# bin/test-release-update.sh — a copy installed from an older disk image
# takes a release that was built for publishing, without it being
# published.
#
#   bin/publish-release.sh --rehearse build/rehearsal     # the newer version
#   bin/test-release-update.sh <older Marspot.dmg> build/rehearsal
#   WINDOWS=3 [GRID=2x2] bin/test-release-update.sh …   # three windows open
#
# The sandboxed update suites prove the mechanism on binaries built for
# testing.  This is the thing itself: the notarised app out of the disk
# image a person was handed, an empty HOME, and the tarball and
# signature exactly as bin/publish-release.sh would upload them, served
# from the runner in place of the releases API.  The copy has to find
# it, verify it against the key compiled into it, and come back up on
# it with its pane still there.
#
# WINDOWS=N (N > 1) opens N windows in the older copy before the update
# (a seeded layout of GRID panes each, default 1x1: the restore path),
# and afterwards wants every one of them showing its panes again: its
# own WINDOW_FIRST_CONTENT after the restart, on a surface no other
# window shows, whose pixels are not all black (read from the window's
# buffer: the runner's screen may be locked).
#
# With several windows a Codex (the stand-in) runs in one pane and the
# other sends to it all through the update (bin/_release-update-messages.sh):
# what was accepted has to arrive, and it says how long nothing was.
#
# Afterwards every binary the release holds has to be in the state
# directory, signed, the message process and the remote clients' running
# from there, and a pairing can be started; the marspot-peer there has to
# be the release's own, not the disk image's the bundle keeps.
#
# It opens windows and a Dock tile, so it runs under the runner's gui
# lock (one such job per host at a time), and only while no other job of
# ours holds the lock: it waits for one (E2E_MAX_WAIT, default 1800 s),
# and one that took the lock beside it stops it before anything starts.
# The runner's side (bin/_release-update-runner.sh) runs detached from
# this ssh (bin/_runner-job.sh), stops what it started by the pids it
# recorded before the hold ends, unregisters the copied app before its
# directory goes, and checks that nothing of the run stays.
#
# Exit 0 every check passed; 1 one failed; 3 none failed but what the run
# left could not be read; 76 not started, a job of ours held the lock;
# 124 the job overran and was stopped; 125 it did not stop and was left
# on the runner, said as left:; 130 stopped.
set -euo pipefail

DMG="${1:?usage: $0 <older Marspot.dmg> <rehearsal dir>}"
REL="${2:?usage: $0 <older Marspot.dmg> <rehearsal dir>}"
BIN="$(cd "$(dirname "$0")" && pwd)"
# shellcheck source=/dev/null
source "$BIN/_lib.sh"
HOST="${HOST:-$(marspot_host gui)}"
e2e_host_check gui "$HOST" "the release update suite"
RUN_ID="relupd-$$-$(date +%s)"
REMOTE="/tmp/marspot-$RUN_ID"
TOOLS="$REMOTE-job"
MAX_WAIT="${E2E_MAX_WAIT:-1800}"
# shellcheck source=bin/_lock-mark.sh
source "$BIN/_lock-mark.sh"
# shellcheck source=bin/_runner-job.sh
source "$BIN/_runner-job.sh"
TAR="marspot-aarch64-apple-darwin.tar.gz"
WINDOWS="${WINDOWS:-1}"
GRID="${GRID:-1x1}"
# the hold: 38-43 s on mini2 (2026-11-28..30) without messages, and with
# several windows as long again as the sender sends, 80 s
HOLD="+4m"

for f in "$REL/$TAR" "$REL/$TAR.sig" "$REL/feed.json"; do
  [[ -f "$f" ]] || { echo "missing $f — run bin/publish-release.sh --rehearse $REL" >&2; exit 1; }
done
TAG="$(sed -n 's/.*"tag_name": *"\(.*\)".*/\1/p' "$REL/feed.json")"

rj_begin "$TOOLS" "$REMOTE"
rj_ssh "mkdir -p $REMOTE/serve $TOOLS" || { rj_drop; exit 1; }
scp -q "$DMG" "$HOST:$REMOTE/old.dmg" || { rj_drop; exit 1; }
scp -q "$REL/$TAR" "$REL/$TAR.sig" "$HOST:$REMOTE/serve/" || { rj_drop; exit 1; }
scp -q "${RJ_TOOLS[@]/#/$BIN/}" "$BIN/_release-update-runner.sh" "$BIN/_release-update-windows.sh" \
  "$BIN/_release-update-messages.sh" \
  "$BIN/_surface-png.py" "$HOST:$TOOLS/" || { rj_drop; exit 1; }

rj_ssh "mkdir -p $TOOLS/bin" || { rj_drop; exit 1; }
scp -qr "$BIN/_codex-standin.sh" "$BIN/codex-standin" "$BIN/_peerbus_mock_model.py" "$HOST:$TOOLS/bin/" || { rj_drop; exit 1; }

if ! rj_wait_own "$MAX_WAIT"; then
  echo "NOT STARTED: a job of ours held $HOST's lock for ${MAX_WAIT}s; nothing was run" >&2
  rj_drop
  exit 76
fi
rc=0
runner_job $((MAX_WAIT + 900)) /usr/local/bin/bench-lock gui --max-wait "$MAX_WAIT" \
  "$(lock_until "$HOLD" release-update "$RUN_ID")" $(lock_key release update-test) \
  /bin/bash "$TOOLS/_release-update-runner.sh" "$TOOLS" "$REMOTE" "$TAG" "$TAR" "$WINDOWS" "$GRID" || rc=$?
((rc != 76)) || echo "NOT STARTED: a job of ours took $HOST's lock beside this one; nothing was run" >&2
exit "$rc"
