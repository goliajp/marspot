#!/usr/bin/env bash
# bin/test-mobile-android.sh [test method] — the Android app against a relay
# and marspot-remote on this machine, in an emulator made for the run:
# pairing, cold start, resume after the link drops, and the fingerprint
# approved, refused, cancelled and locked out.  The debug app is the real one
# but for trusting roots installed on the device: the relay's certificate
# comes from a throwaway root that only this emulator has.
#
# Runs on a Linux runner with KVM, started there by
# bin/test-mobile-remote.sh android.  The build holds the runner's bench lock
# shared (heavy), and so does the emulator part: a headless emulator takes
# no screen, and a Linux runner grants no gui.
#
# Needs ANDROID_HOME with the NDK the app names, an x86_64 google_apis system
# image, and KVM.  The emulator, its data and its adb server are this run's
# own and are gone at the end; a process of the run still alive then (the
# emulator's qemu, a Gradle or Kotlin daemon) fails it.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
: "${ANDROID_HOME:?set ANDROID_HOME to an Android SDK}"
LOCK=/usr/local/bin/bench-lock
MAX_WAIT="${MOBILE_MAX_WAIT:-3600}"
# every process the run starts carries this, so the end can find the ones
# that outlived it
export MARSPOT_MOBILE_RUN="${MARSPOT_MOBILE_RUN:-android-$$}"

if [[ ${MOBILE_HELD:-} != 1 && ${1:-} != --build ]]; then
  "$LOCK" heavy --max-wait "$MAX_WAIT" --until "+40m marspot-job mobile-build android" --key marspot:mobile:build-android \
    "$ROOT/bin/_bounded.sh" 2400 "$0" --build
  exec "$LOCK" heavy --max-wait "$MAX_WAIT" --until "+40m marspot-job e2e test-mobile-android" \
    --key marspot:e2e:test-mobile-android env MOBILE_HELD=1 "$0" "$@"
fi

# the processes that carry this run's mark, but for this shell, the one
# listing and their parents (bench-lock holding the lock)
run_left() {
  local p kv up=$BASHPID skip=" "
  while [[ $up =~ ^[0-9]+$ ]] && ((up > 1)); do
    skip+="$up "
    up="$(sed -n 's/^PPid:[[:space:]]*//p' "/proc/$up/status")"
  done
  for p in /proc/[0-9]*; do
    [[ $skip != *" ${p#/proc/} "* ]] || continue
    while IFS= read -r -d '' kv; do
      [[ $kv == "MARSPOT_MOBILE_RUN=$MARSPOT_MOBILE_RUN" ]] || continue
      printf '%s %s\n' "${p#/proc/}" "$(tr '\0' ' ' <"$p/cmdline" 2>/dev/null | cut -c1-160)"
      break
    done 2>/dev/null <"$p/environ"
  done
}

if [[ ${1:-} == --build ]]; then
  cd "$ROOT"
  cargo build --locked --release -p marspot-relay -p marspot-remote --bins --example fixture_shell
  cd "$ROOT/apps/android"
  # no daemon, Gradle's or Kotlin's, outlives the build
  ./gradlew --no-daemon -Pkotlin.compiler.execution.strategy=in-process \
    :app:assembleDebug :app:assembleDebugAndroidTest :e2e:assembleDebug :app:processReleaseMainManifest
  if grep -rlE 'networkSecurityConfig|ForgetReceiver' app/build/intermediates/merged_manifest/release; then
    echo "the release manifest carries the tests' trust or receiver" >&2
    exit 1
  fi
  [[ -n $(find app/build/intermediates/merged_manifest/release -name AndroidManifest.xml) ]] || { echo "no release manifest" >&2; exit 1; }
  exit 0
fi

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

# on Linux the launcher becomes the emulator's qemu, which a TERM stops with
# its netsimd child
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
  local left
  left="$(run_left)"
  if [[ -n $left ]]; then
    echo "still running after the run:" >&2
    printf '%s\n' "$left" >&2
    ((rc != 0)) || rc=1
  fi
  if ((rc == 0)); then rm -rf "${WORK:?}"; else rm -rf "${WORK:?}/avd"; echo "kept: $WORK" >&2; fi
  exit "$rc"
}
trap cleanup EXIT
trap 'exit 130' INT TERM HUP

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
timeout --foreground 300 "$ADB" -s "$SERIAL" wait-for-device shell 'while [ "$(getprop sys.boot_completed)" != 1 ]; do sleep 1; done'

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
  timeout --foreground 900 "$ADB" -s "$SERIAL" shell am instrument -w -r -e control "$CONTROL" -e pin "$PIN" -e relayPort "$RELAY" \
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
