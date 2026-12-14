#!/usr/bin/env bash
# bin/test-mobile-android.sh [test method] — the Android app against a relay
# and marspot-remote on this machine, in an emulator made for the run:
# pairing, cold start, resume after the link drops, and the fingerprint
# approved, refused, cancelled and locked out.  The debug app is the real one
# but for trusting roots installed on the device: the relay's certificate
# comes from a throwaway root that only this emulator has.
#
# Needs ANDROID_HOME with the NDK the app names, an x86_64 google_apis system
# image, and KVM.  The emulator, its data and its adb server are this run's
# own and are gone at the end.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
: "${ANDROID_HOME:?set ANDROID_HOME to an Android SDK}"
IMAGE="${IMAGE:-system-images;android-35;google_apis;x86_64}"
PIN=1234
WORK="$(mktemp -d /tmp/marspot-android-e2e.XXXXXX)"
EMULATOR="" STUDIO=""
ADB="$ANDROID_HOME/platform-tools/adb"

read -r CONTROL RELAY ADB_PORT < <(python3 -c '
import socket
socks = [socket.socket() for _ in range(3)]
for s in socks: s.bind(("127.0.0.1", 0))
print(*(s.getsockname()[1] for s in socks))')
export ANDROID_ADB_SERVER_PORT="$ADB_PORT" ANDROID_AVD_HOME="$WORK/avd" ANDROID_EMULATOR_HOME="$WORK/home"

end() {
  [[ -z $1 ]] || { kill "$1" 2>/dev/null; wait "$1" 2>/dev/null; } || true
}

cleanup() {
  local rc=$?
  exec 3>&-
  ((rc == 0)) || [[ -z $EMULATOR ]] || "$ADB" -s "$SERIAL" logcat -d >"$WORK/logcat.txt" 2>&1 || true
  end "$EMULATOR"
  "$ADB" kill-server 2>/dev/null || true
  # the studio stops what it started once its input closes, which the adb
  # server, if it started after the studio, held open until now
  [[ -z $STUDIO ]] || { wait "$STUDIO" 2>/dev/null || true; }
  if ((rc == 0)); then rm -rf "${WORK:?}"; else rm -rf "${WORK:?}/avd"; echo "kept: $WORK" >&2; fi
}
trap cleanup EXIT
trap 'exit 130' INT TERM HUP

cd "$ROOT"
cargo build --locked --release -p marspot-relay -p marspot-remote --bins --example fixture_shell
cd "$ROOT/apps/android"
./gradlew --no-daemon :app:assembleDebug :app:assembleDebugAndroidTest :e2e:assembleDebug :app:processReleaseMainManifest
if grep -rlE 'networkSecurityConfig|ForgetReceiver' app/build/intermediates/merged_manifest/release; then
  echo "the release manifest carries the tests' trust or receiver" >&2
  exit 1
fi
[[ -n $(find app/build/intermediates/merged_manifest/release -name AndroidManifest.xml) ]] || { echo "no release manifest" >&2; exit 1; }

# the console and adb take a pair of ports, the even one first
PORT="$(python3 -c '
import socket
for port in range(5600, 5680, 2):
    try:
        for p in (port, port + 1):
            with socket.socket() as s: s.bind(("127.0.0.1", p))
        print(port)
        break
    except OSError: pass')"
SERIAL="emulator-$PORT"
mkdir "$WORK/avd" "$WORK/home"
echo no | "$ANDROID_HOME/cmdline-tools/latest/bin/avdmanager" create avd -n marspot-e2e -k "$IMAGE" -d pixel_7 >/dev/null
"$ANDROID_HOME/emulator/emulator" -avd marspot-e2e -port "$PORT" -no-window -no-audio -no-boot-anim -no-snapshot \
  -gpu swiftshader_indirect -memory 3072 >"$WORK/emulator.log" 2>&1 &
EMULATOR=$!
echo "==> emulator $SERIAL, pid $EMULATOR"
adb() { "$ADB" -s "$SERIAL" "$@"; }
# shellcheck disable=SC2016
timeout 300 "$ADB" -s "$SERIAL" wait-for-device shell 'while [ "$(getprop sys.boot_completed)" != 1 ]; do sleep 1; done'

mkfifo "$WORK/alive"
python3 "$ROOT/apps/e2e/studio.py" --dir "$WORK" --host 10.0.2.2 --bin "$ROOT/target/release" \
  --control "$CONTROL" --relay "$RELAY" --android "$SERIAL" --adb "$ADB" <"$WORK/alive" >"$WORK/studio.log" 2>&1 &
STUDIO=$!
exec 3>"$WORK/alive"
for ((i = 0; i < 300; i++)); do
  ! grep -q '^ready' "$WORK/studio.log" || break
  kill -0 "$STUDIO" || { cat "$WORK"/*.log; exit 1; }
  sleep 0.1
done

# the screen stays on and unlocked, so that the PIN set next locks nothing
adb shell svc power stayon true
adb shell input keyevent KEYCODE_WAKEUP
adb shell wm dismiss-keyguard
adb shell locksettings set-pin "$PIN" >/dev/null
adb install -r "$ROOT/apps/android/app/build/outputs/apk/debug/app-debug.apk" >/dev/null
adb install -r "$ROOT/apps/android/e2e/build/outputs/apk/debug/e2e-debug.apk" >/dev/null
adb install -r -t "$ROOT/apps/android/app/build/outputs/apk/androidTest/debug/app-debug-androidTest.apk" >/dev/null
run_tests() {
  local package=$1 class=$2
  timeout 900 "$ADB" -s "$SERIAL" shell am instrument -w -r -e control "$CONTROL" -e pin "$PIN" -e relayPort "$RELAY" \
    -e fingerprint enrolled -e class "$class" "$package/androidx.test.runner.AndroidJUnitRunner" 3>&- | tee "$WORK/tests.txt"
  # am instrument exits 0 whatever the tests did
  grep -q '^OK (' "$WORK/tests.txt"
}
run_tests com.marspot.remote.e2e com.marspot.remote.e2e.FingerprintSetup
# one of these needs a relay the emulator does not trust yet
run_tests com.marspot.remote.test com.marspot.remote.AndroidRuntimeTest

# where Settings puts a root a person installed, named by the old subject hash
adb root >/dev/null
adb wait-for-device
root="$(openssl x509 -in "$WORK/root.pem" -noout -subject_hash_old).0"
adb push "$WORK/root.pem" "/data/local/tmp/$root" >/dev/null
adb shell "d=/data/misc/user/0/cacerts-added && mkdir -p \$d && cp /data/local/tmp/$root \$d/ && chown -R system:system \$d && chmod 755 \$d && chmod 644 \$d/$root && restorecon -R \$d"

run_tests com.marspot.remote.e2e "com.marspot.remote.e2e.RemoteFlowTest${1:+#$1}"
