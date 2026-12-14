#!/usr/bin/env bash
# bin/test-fresh-install.sh — the disk image, on a Mac, as someone who
# has never had marspot or any agent CLI.
#
#   bin/test-fresh-install.sh build/dist/Marspot-0.4.0.dmg     # host: marspot_host gui
#   HOST=<host> bin/test-fresh-install.sh <dmg>
#   FRESH_VENDOR=1 bin/test-fresh-install.sh <dmg>   # the vendors' installers, not the stand-ins
#
# What the other suites cannot see is the machine that has nothing: no
# ~/.local/bin, no ~/.claude, no usage feed, no helper on PATH.  This
# copies the app out of the image the way a person would, starts it in
# the console session with an empty HOME and nothing of marspot's in
# the environment, and checks what it is supposed to do: ask before it
# installs any CLI and fetch nothing until the answer is yes, then, with
# yes written into its settings as the settings panel writes it,
# install the CLIs, keep its state where the docs say, put ~/.local/bin
# on the pane's PATH, and write its hooks and skill into the config dirs
# the installers create.  And what it must not do: put
# anything on screen but its main window, ask for more than one
# system permission at its first run, or run an agent CLI beyond the
# installs' own version checks: this host is a runner, and a stand-in
# codex usage feed keeps the app's usage collector off `codex app-server`.
#
# A runner downloads no agent CLI: the app is started with a directory
# of stand-in installer scripts (MARSPOT_DEV_AGENTS_FROM), which put a
# command that answers --version where each vendor's would go.  The
# checks of what an installed CLI accepts are then checks of the
# stand-ins; FRESH_VENDOR=1 runs the vendors' installers instead, which
# reaches the network, and is refused for a runner host
# (bin/_real-agent-guard.sh).  A release build honours that directory only
# under a sandbox state dir, so with the stand-ins the app is also given
# MARSPOT_STATE_DIR, naming the state root it would use anyway; its log
# then sits in that root.  Everything it starts carries the scratch HOME
# in its environment or runs from a binary under it, and that is how the
# cleanup finds it: nothing else on the host is touched.
#
# It opens a window and a Dock tile, so it runs under the runner's gui
# lock, and only while no other job of ours holds the lock: it waits for
# one (E2E_MAX_WAIT, default 1800 s), and one that took the lock beside it
# stops it before anything starts.  The runner's side
# (bin/_fresh-install-runner.sh) runs detached from this ssh
# (bin/_runner-job.sh), stops what it started by the pids it recorded
# before the hold ends, unregisters the copied app before the scratch
# HOME goes, and checks that nothing of the run stays.
#
# Exit 0 every check passed, 1 one failed, 3 none failed but the prompt
# count, or what the run left, could not be read on this host; 76 not
# started, a job of ours held the lock; 124 the job overran and was
# stopped; 125 it did not stop and was left on the runner, said as left:;
# 130 stopped.
set -euo pipefail

DMG="${1:?usage: $0 <Marspot.dmg>}"
BIN="$(cd "$(dirname "$0")" && pwd)"
# shellcheck source=/dev/null
source "$BIN/_lib.sh"
HOST="${HOST:-$(marspot_host gui)}"
# the vendors' installers put real agent CLIs on the host and run them
if [[ ${FRESH_VENDOR:-0} == 1 ]]; then
  # shellcheck source=bin/_real-agent-guard.sh
  source "$BIN/_real-agent-guard.sh"
  if is_runner_host "$HOST"; then
    echo "refusing FRESH_VENDOR=1 on $HOST, a runner: real agent CLIs run only on the interactive machine" >&2
    exit 2
  fi
else
  e2e_host_check gui "$HOST" "the fresh install suite"
fi
WAIT="${FRESH_WAIT:-420}"
RUN_ID="fresh-$$-$(date +%s)"
TOOLS="/tmp/marspot-$RUN_ID-job"
MAX_WAIT="${E2E_MAX_WAIT:-1800}"
# shellcheck source=bin/_lock-mark.sh
source "$BIN/_lock-mark.sh"
# shellcheck source=bin/_runner-job.sh
source "$BIN/_runner-job.sh"
# the hold, as long as it lasted on mini2 with the stand-ins (31-47 s,
# 2026-11-27..29), rounded up with room to spare; the vendors' installers
# may take up to WAIT
HOLD="+2m"
[[ ${FRESH_VENDOR:-0} != 1 ]] || HOLD="+$(((WAIT + 600 + 59) / 60))m"

rj_begin "$TOOLS"
rj_ssh "mkdir -p $TOOLS" || { rj_drop; exit 1; }
scp -q "$DMG" "$HOST:$TOOLS/marspot.dmg" || { rj_drop; exit 1; }
scp -q "${RJ_TOOLS[@]/#/$BIN/}" "$BIN/_fresh-install-runner.sh" "$BIN/_tcc-prompts.sh" "$BIN/_tcc-stream.sh" "$BIN/_e2e_tcc.py" "$HOST:$TOOLS/" \
  || { rj_drop; exit 1; }

if ! rj_wait_own "$MAX_WAIT"; then
  echo "NOT STARTED: a job of ours held $HOST's lock for ${MAX_WAIT}s; nothing was run" >&2
  rj_drop
  exit 76
fi
rc=0
runner_job $((MAX_WAIT + WAIT + 900)) /usr/local/bin/bench-lock gui --max-wait "$MAX_WAIT" \
  "$(lock_until "$HOLD" fresh-install "$RUN_ID")" $(lock_key release fresh-install) \
  /bin/bash "$TOOLS/_fresh-install-runner.sh" "$TOOLS" "$TOOLS/marspot.dmg" "$RUN_ID" "$WAIT" "${FRESH_VENDOR:-0}" \
  ${FRESH_ENV:+"$(printf '%q' "$FRESH_ENV")"} || rc=$?
((rc != 76)) || echo "NOT STARTED: a job of ours took $HOST's lock beside this one; nothing was run" >&2
exit "$rc"
