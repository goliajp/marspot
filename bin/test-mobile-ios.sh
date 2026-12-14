#!/usr/bin/env bash
# bin/test-mobile-ios.sh [test name]... — the iOS client against a relay and
# marspot-remote on this Mac, in a simulator made for the run: pairing, cold
# start, resume after the link drops, and Face ID approved, refused and
# cancelled.  Nothing in the app is replaced: the relay's certificate comes
# from a throwaway root that only this simulator trusts.
#
# Runs on a simulator runner, started there by bin/test-mobile-remote.sh ios.
# The builds hold the runner's bench lock shared (heavy); the simulator part
# holds gui, the one screen job a host runs at a time.
#
# Needs Xcode with an iOS 17 or later simulator runtime and the Rust target
# aarch64-apple-ios-sim.  Opens no window: the simulator runs headless and is
# deleted at the end, and so are the LaunchServices records of the bundles
# the run built or installed.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
E2E="$ROOT/apps/ios/E2E"
DERIVED="$ROOT/apps/ios/Artifacts/xcode-e2e"
LOCK=/usr/local/bin/bench-lock
MAX_WAIT="${MOBILE_MAX_WAIT:-3600}"

if [[ ${MOBILE_HELD:-} != 1 ]]; then
  cd "$ROOT"
  "$LOCK" heavy --max-wait "$MAX_WAIT" --until "+40m marspot-job mobile-build ios" --key marspot:mobile:build-ios \
    "$ROOT/bin/_bounded.sh" 2400 sh -c '
      set -e
      cargo build --locked --release -p marspot-relay -p marspot-remote --bins --example fixture_shell
      apps/ios/bin/build-core.sh
      xcodebuild -quiet -project apps/ios/E2E/RemoteE2E.xcodeproj -scheme RemoteHost \
        -destination "generic/platform=iOS Simulator" -derivedDataPath "$1" ARCHS=arm64 build-for-testing' sh "$DERIVED"
  exec "$LOCK" gui --max-wait "$MAX_WAIT" --until "+40m marspot-job e2e test-mobile-ios" --key marspot:e2e:test-mobile-ios \
    env MOBILE_HELD=1 "$0" "$@"
fi

# shellcheck source=bin/_lsregister.sh
source "$ROOT/bin/_lsregister.sh"
WORK="$(mktemp -d /tmp/marspot-ios-e2e.XXXXXX)"
UDID="" STUDIO=""

cleanup() {
  local rc=$?
  exec 3>&-
  # the studio stops what it started once its input closes
  [[ -z $STUDIO ]] || { wait "$STUDIO" 2>/dev/null || true; }
  local where=("$WORK/" "$DERIVED/")
  if [[ -n $UDID ]]; then
    xcrun simctl shutdown "$UDID" || true
    xcrun simctl delete "$UDID"
    where+=("$HOME/Library/Developer/CoreSimulator/Devices/$UDID/")
  fi
  local left
  if ! left="$(ls_drop "${where[@]}")"; then
    echo "LaunchServices still lists bundles of the run:" >&2
    printf '%s\n' "$left" >&2
    ((rc != 0)) || rc=1
  fi
  if ((rc == 0)); then rm -rf "${WORK:?}"; else echo "kept: $WORK" >&2; fi
  exit "$rc"
}
trap cleanup EXIT
trap 'exit 130' INT TERM HUP

cd "$ROOT"
runtime="$(xcrun simctl list runtimes -j | python3 -c '
import json, sys
found = [r for r in json.load(sys.stdin)["runtimes"] if r["isAvailable"] and r["platform"] == "iOS"]
print(max(found, key=lambda r: [int(n) for n in r["version"].split(".")])["identifier"])')"
UDID="$(xcrun simctl create marspot-e2e com.apple.CoreSimulator.SimDeviceType.iPhone-17 "$runtime")"
echo "==> simulator $UDID ($runtime)"
"$ROOT/bin/_bounded.sh" 300 xcrun simctl bootstatus "$UDID" -b >/dev/null

read -r CONTROL RELAY < <(python3 -c '
import socket
socks = [socket.socket() for _ in range(2)]
for s in socks: s.bind(("127.0.0.1", 0))
print(*(s.getsockname()[1] for s in socks))')
mkfifo "$WORK/alive"
python3 "$ROOT/apps/e2e/studio.py" --dir "$WORK" --host localhost --bin "$ROOT/target/release" \
  --control "$CONTROL" --relay "$RELAY" --ios "$UDID" <"$WORK/alive" >"$WORK/studio.log" 2>&1 &
STUDIO=$!
exec 3>"$WORK/alive"
for ((i = 0; i < 300; i++)); do
  ! grep -q '^ready' "$WORK/studio.log" || break
  kill -0 "$STUDIO" || { cat "$WORK"/*.log; exit 1; }
  sleep 0.1
done
xcrun simctl keychain "$UDID" add-root-cert "$WORK/root.pem"
xcrun simctl spawn "$UDID" notifyutil -s com.apple.BiometricKit.enrollmentChanged 1
xcrun simctl spawn "$UDID" notifyutil -p com.apple.BiometricKit.enrollmentChanged

only=()
for name in "$@"; do only+=("-only-testing:RemoteHostTests/$name"); done
TEST_RUNNER_MARSPOT_E2E_CONTROL="$CONTROL" "$ROOT/bin/_bounded.sh" 1500 \
  xcodebuild -project "$E2E/RemoteE2E.xcodeproj" -scheme RemoteHost -destination "platform=iOS Simulator,id=$UDID" \
  -derivedDataPath "$DERIVED" -resultBundlePath "$WORK/result.xcresult" \
  -parallel-testing-enabled NO ${only[@]+"${only[@]}"} test-without-building 3>&-
