#!/usr/bin/env bash
# bin/test-mobile-remote.sh ios|android [test]... — run a phone client's end
# to end test on a runner: bin/test-mobile-ios.sh on a simulator Mac,
# bin/test-mobile-android.sh on a Linux runner with KVM and the Android SDK.
#
#   bin/test-mobile-remote.sh ios                     # every iOS test
#   bin/test-mobile-remote.sh ios testColdStart       # one test (iOS: several)
#   bin/test-mobile-remote.sh android testResume      # one RemoteFlowTest method
#   HOST=<host> bin/test-mobile-remote.sh android     # skip the pick
#   REMOTE_NAME=<copy> ...                            # a remote copy of its own
#
# Contract:
#   - picked     : `remote-sync auto --pick` names the runner and syncs the
#                  tree to it (ios: kind=gui on macos-arm64; android: kind=test
#                  on linux-x86_64 with the android and kvm toolchains)
#   - shares     : the runner script takes the host's bench lock itself, its
#                  builds under heavy, the simulator under gui, the emulator
#                  under heavy
#   - terminating: Ctrl-C ends the remote process group, whose own cleanup
#                  deletes the simulator or emulator
#   - honest     : exits with the runner script's code; that script fails
#                  when the run left a device, a process or (iOS) a
#                  LaunchServices record behind
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
PLATFORM="${1:-}"
case $PLATFORM in
  ios) PICK="kind=gui,platform=macos-arm64" ;;
  android) PICK="kind=test,platform=linux-x86_64!,needs=android+kvm" ;;
  *) echo "usage: $0 ios|android [test]..." >&2; exit 2 ;;
esac
shift
REMOTE_NAME="${REMOTE_NAME:-mobile-marspot}"
RUN_ID="$(date +%H%M%S)$$"
REMOTE_PIDF="/tmp/marspot-mobile-$RUN_ID.pgid"

cd "$ROOT"
if [[ -n ${HOST:-} ]]; then
  remote-sync "$HOST" --name "$REMOTE_NAME"
else
  out="$(remote-sync auto --pick "$PICK" --name "$REMOTE_NAME")"
  printf '%s\n' "$out"
  HOST="$(sed -n 's/^device=//p' <<<"$out" | tail -n 1)"
  [[ -n $HOST ]] || { echo "remote-sync named no device" >&2; exit 1; }
fi

env=""
if [[ $PLATFORM == android ]]; then
  # where the runner's SDK is, as its toolchain list says
  sdk="$(devops runner caps 2>/dev/null | awk -v h="$HOST" '$1 == h { for (i = 2; i <= NF; i++) if ($i ~ /^android=/) print substr($i, 9) }')"
  [[ -n $sdk ]] || { echo "devops runner caps names no Android SDK on $HOST" >&2; exit 1; }
  env="ANDROID_HOME=$(printf '%q' "$sdk")"
fi

stop_remote() {
  ssh -o ConnectTimeout=5 "$HOST" "
    if [ -f $REMOTE_PIDF ]; then
      kill -TERM -- -\$(cat $REMOTE_PIDF) 2>/dev/null
      rm -f $REMOTE_PIDF
    fi" </dev/null >/dev/null 2>&1 || true
}
trap stop_remote EXIT INT TERM

args=""
for a in "$@"; do args+=" $(printf '%q' "$a")"; done
echo "==> bin/test-mobile-$PLATFORM.sh on $HOST"
set +e
# the login shell's pid is the process group of the run; it stays written
# down only while the run lasts
ssh "$HOST" "echo \$\$ > $REMOTE_PIDF; cd ~/work/$REMOTE_NAME && $env bin/test-mobile-$PLATFORM.sh$args; \
  rc=\$?; rm -f $REMOTE_PIDF; exit \$rc" </dev/null
rc=$?
set -e
echo "==> bin/test-mobile-$PLATFORM.sh on $HOST exited $rc"
exit "$rc"
