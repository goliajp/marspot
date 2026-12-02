#!/usr/bin/env bash
# e2e-features: test-update-key
#
# A start from a bundle whose shell is older than binaries/current/ never
# moves the app backwards, and an install rewrites that shell while it
# runs.
#
# A restart runs the app bundle's shell, and the bundle's shell can be
# far behind current/: a silent update moves the running shell to
# current/ and leaves the bundle as it was.  On 2026-12-02 such a shell,
# started by a reboot, judged a release against its own old version,
# staged it and promoted it over the newer build in current/.
#
# The builds here are one build told apart by their markers, the way the
# app tells builds apart: the product version (MARSPOT_PRODUCT) and the
# layer build numbers (MARSPOT_LAYER_VERS).  The bundle holds the build
# as made (product 0.x, layers 0.x); current/ holds it marked 9.x; the
# releases on offer are marked 5.x, newer than the bundle and older than
# current/.  A local feed serves them, signed with a key made for the
# run.
#
#   1. a release tagged between the bundle and current/ is not even
#      downloaded: the feed is read, the tarball never asked for
#   2. a release tagged newer than everything whose binaries are older
#      than current/ is downloaded and every binary refused
#      (UPDATE_PENDING_REFUSED), nothing left in pending/
#   3. the updater's older stage already in pending/ at a start (the
#      shape of the incident) is refused at the trigger, not promoted;
#      the shell does not replace its image
#   4. the install's bundle step writes the bundle's shell while that
#      shell runs: the running shell lives on, on its old inode; the
#      bundle verifies; the next start runs the new shell
# current/ is byte-identical before and after 1 to 3.
#
# Sandbox-only: the installed app is never touched.  Exits 0 on pass.

set -uo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
source "$ROOT/bin/_dev-sandbox.sh"
# shellcheck source=bin/_lsregister.sh
source "$ROOT/bin/_lsregister.sh"

REL="$ROOT/target/release"
CLI="$REL/marspot-shell"
SUP_LOG="$MARSPOT_STATE_DIR/logs/marspot.log"
TREE="$MARSPOT_STATE_DIR/binaries"
RUN_LOG="$(dev_run_log test-restart-stale-bundle)"
SB="$(mktemp -d "$(dev_tmp msp-stale-bundle).XXXXXX")"
APP="$SB/Marspot.app"
MACOS="$APP/Contents/MacOS"
PORT="$(dev_free_port)"
ASSET=marspot-aarch64-apple-darwin.tar.gz
BINS=(marspot-shell marspot-core marspot-session)
HTTP_PID=

cleanup() {
  [[ -n $HTTP_PID ]] && kill "$HTTP_PID" >/dev/null 2>&1
  dev_kill_shell_core
  "$LSREGISTER" -u "$APP" >/dev/null 2>&1
  rm -rf "${SB:?}"
}
trap cleanup EXIT
fail() {
  echo "FAIL: $*"
  echo "  --- last 25 lines of $SUP_LOG:"
  tail -25 "$SUP_LOG" 2>/dev/null | cut -c1-260 | sed 's/^/    /'
  echo "  --- feed requests:"
  sed 's/^/    /' "$SB/http.log" 2>/dev/null | tail -10
  exit 1
}
count() { local n; n=$(grep -c $'\t'"$1"$'\t' "$SUP_LOG" 2>/dev/null); echo "${n:-0}"; }
wait_count() { # event, at least, seconds
  local i
  for (( i = 0; i < $3 * 5; i++ )); do (( $(count "$1") >= $2 )) && return 0; sleep 0.2; done
  return 1
}
# what the app reads of a binary's age: product, layer numbers, build
ident() {
  local b
  b=$(strings "$1")
  printf '%s %s %s' "$(grep -o 'MARSPOT_PRODUCT=[0-9][^|]*' <<<"$b" | head -1)" \
    "$(grep -o 'MARSPOT_LAYER_VERS=shell:[^E]*' <<<"$b" | head -1 | sed 's/|$//')" \
    "$(grep -o 'MARSPOT_FP=[^|]*|[^|]*' <<<"$b" | head -1)"
}
sums() { local b; for b in "${BINS[@]}"; do shasum -a 256 "$TREE/current/$b" | cut -c1-16; done | tr '\n' ' '; }

# mark SRC DST MAJOR: SRC with the product version's and each layer
# number's first digit set to MAJOR, signed again (a changed byte voids
# the signature, and macOS will not exec it)
mark() {
  python3 - "$1" "$2" "$3" <<'PY' || return 1
import sys
src, dst, major = sys.argv[1], sys.argv[2], sys.argv[3].encode()
b = bytearray(open(src, 'rb').read())
def each(needle, ok):
    at = b.find(needle)
    while at >= 0:
        end = b.find(b'|END', at, at + 256)
        if end > 0 and ok(bytes(b[at + len(needle):end])):
            yield at + len(needle), end
        at = b.find(needle, at + 1)
hits = 0
for s, _ in each(b'MARSPOT_PRODUCT=', lambda v: v[:1].isdigit()):
    b[s] = major[0]; hits += 1
for s, e in each(b'MARSPOT_LAYER_VERS=', lambda v: v.startswith(b'shell:')):
    for key in (b'shell:', b'core:', b'session:'):
        k = b.find(key, s, e)
        b[k + len(key)] = major[0]; hits += 1
assert hits >= 3, f'markers not found in {src}'
open(dst, 'wb').write(b)
PY
  chmod 0755 "$2"
  codesign --force --sign - "$2" >/dev/null 2>&1
}

start_bundle() { # feed file
  MARSPOT_UPDATE_FEED="http://127.0.0.1:$PORT/$1" MARSPOT_MANUAL_UPDATE_ONLY=1 \
    nohup "$MACOS/marspot-shell" >>"$RUN_LOG" 2>&1 < /dev/null & dev_record_pid $!
  disown
  local n; n=$(count HELLO_ACK)
  wait_count HELLO_ACK $((n + 1)) 90 || fail "the bundle's shell never came up"
  L1="$(dev_shell_pid)"
  [[ -n $L1 ]] || fail "no shell.pid after the start"
}
stop_app() { dev_kill_shell_core || fail "the sandbox app did not stop"; }

for b in "${BINS[@]}"; do [[ -x $REL/$b ]] || fail "$REL/$b is not built"; done
LC_ALL=C grep -q MARSPOT_TEST_UPDATE_PUBKEY "$CLI" || fail "$CLI was built without test-update-key"

# --- fixture -----------------------------------------------------------
mkdir -p "$SB/cur" "$SB/rel"
for b in "${BINS[@]}"; do
  mark "$REL/$b" "$SB/cur/$b" 9 || fail "could not mark $b for current/"
  mark "$REL/$b" "$SB/rel/$b" 5 || fail "could not mark $b for the release"
done
"$ROOT/bin/build-app-bundle.sh" --bin-dir "$REL" --out "$APP" >/dev/null || fail "could not assemble the sandbox bundle"
plutil -replace CFBundleIdentifier -string com.goliajp.marspot.e2e-stale-bundle "$APP/Contents/Info.plist"
codesign --force --sign - "$APP" >/dev/null 2>&1 || fail "could not sign the sandbox bundle"
openssl ecparam -genkey -name prime256v1 -noout -out "$SB/k.sec" 2>/dev/null || fail "no test key"
openssl ec -in "$SB/k.sec" -pubout -out "$SB/k.pub" 2>/dev/null || fail "no test public key"
export MARSPOT_TEST_UPDATE_PUBKEY="$SB/k.pub"
mkdir -p "$SB/www"
tar -czf "$SB/www/$ASSET" -C "$SB/rel" "${BINS[@]}" || fail "no release tarball"
openssl dgst -sha256 -sign "$SB/k.sec" -out "$SB/www/$ASSET.sig" "$SB/www/$ASSET" || fail "could not sign the tarball"
feed() { # file tag
  printf '{"tag_name": "%s", "assets": [{"name": "%s", "browser_download_url": "http://127.0.0.1:%s/%s"}, {"name": "%s.sig", "browser_download_url": "http://127.0.0.1:%s/%s.sig"}]}\n' \
    "$2" "$ASSET" "$PORT" "$ASSET" "$ASSET" "$PORT" "$ASSET" >"$SB/www/$1"
}
feed between.json v5.0.0
feed newest.json v99.0.0
python3 -m http.server "$PORT" --bind 127.0.0.1 -d "$SB/www" >/dev/null 2>"$SB/http.log" &
HTTP_PID=$!
disown
dev_wait_served "http://127.0.0.1:$PORT/between.json" "$HTTP_PID" || fail "the feed did not come up on :$PORT"

dev_kill_shell_core
dev_wipe_state
rm -rf "$MARSPOT_STATE_DIR/sessions"
mkdir -p "$TREE/current" "$(dirname "$SUP_LOG")"
for b in "${BINS[@]}"; do install -m 0755 "$SB/cur/$b" "$TREE/current/$b"; done
dev_warm_binaries
for f in "$MACOS/marspot-shell" "$SB/cur/marspot-shell" "$SB/rel/marspot-shell"; do "$f" --version >/dev/null 2>&1; done
BEFORE="$(sums)"
echo "evidence: bundle  shell $(ident "$MACOS/marspot-shell")"
echo "evidence: current shell $(ident "$TREE/current/marspot-shell")"
echo "evidence: release shell $(ident "$SB/rel/marspot-shell") (tags v5.0.0 and v99.0.0)"
echo "evidence: current/ sha256 before: $BEFORE"

# --- 1. a release between the bundle and current/ ------------------------
start_bundle between.json
for (( i = 0; i < 75; i++ )); do grep -q 'GET /between.json' "$SB/http.log" && break; sleep 1; done
grep -q 'GET /between.json' "$SB/http.log" || fail "the updater never read the feed"
sleep 8
grep -q "GET /$ASSET" "$SB/http.log" && fail "the updater downloaded a release older than current/"
[[ -z "$(ls -A "$TREE/pending" 2>/dev/null)" ]] || fail "pending/ holds: $(ls "$TREE/pending")"
(( $(count UPDATE_STAGED) == 0 )) || fail "UPDATE_STAGED for a release older than current/"
echo "evidence: [1] feed read ($(grep -c 'GET /between.json' "$SB/http.log")x), tarball requests: 0, pending/ empty"
stop_app

# --- 2. a release tagged newest whose binaries are older ---------------
start_bundle newest.json
wait_count UPDATE_PENDING_REFUSED 3 90 || fail "the updater's older binaries were not all refused"
sleep 2
grep -q "GET /$ASSET " "$SB/http.log" || fail "the tarball was never downloaded"
[[ -z "$(ls -A "$TREE/pending" 2>/dev/null)" ]] || fail "pending/ holds: $(ls -A "$TREE/pending")"
(( $(count UPDATE_STAGED) == 0 )) || fail "UPDATE_STAGED for binaries older than current/"
grep -a $'\tUPDATE_PENDING_REFUSED\t' "$SUP_LOG" | cut -c1-400 | sed 's/^/evidence: [2] /'
"$CLI" --trigger >/dev/null 2>&1
sleep 3
(( $(count SHELL_UPDATE_APPLY) == 0 )) || fail "a shell update was applied"
stop_app

# --- 3. the updater's older stage in pending/ at a start ---------------
mkdir -p "$TREE/pending"
for b in marspot-shell marspot-core; do
  echo "updater v99.0.0" >"$TREE/pending/$b.origin"
  install -m 0755 "$SB/rel/$b" "$TREE/pending/$b"
done
REFUSED=$(count UPDATE_PENDING_REFUSED)
start_bundle between.json
"$CLI" --trigger >/dev/null 2>&1
wait_count UPDATE_PENDING_REFUSED $((REFUSED + 2)) 30 || fail "the older stage at start was not refused"
sleep 3
[[ -z "$(ls -A "$TREE/pending" 2>/dev/null)" ]] || fail "pending/ holds: $(ls -A "$TREE/pending")"
(( $(count SHELL_UPDATE_APPLY) == 0 )) || fail "the older shell was applied"
(( $(count UPDATE_PROBE_START) == 0 )) || fail "an older stage was probed"
[[ "$(dev_shell_pid)" == "$L1" ]] || fail "the shell changed from $L1 to $(dev_shell_pid)"
grep -a $'\tUPDATE_PENDING_REFUSED\t' "$SUP_LOG" | tail -2 | cut -c1-400 | sed 's/^/evidence: [3] /'
AFTER="$(sums)"
echo "evidence: current/ sha256 after 1-3: $AFTER"
[[ "$AFTER" == "$BEFORE" ]] || fail "current/ changed"

# --- 4. the install's bundle step while the bundle's shell runs --------
OLD_INODE=$(stat -f %i "$MACOS/marspot-shell")
lsof -w -a -p "$L1" -d txt -Fi 2>/dev/null | grep -q "^i$OLD_INODE$" || fail "shell $L1 does not run the bundle's shell"
(
  TARGET="$SB/cur" PLIST="$APP/Contents/Info.plist" SIGN_ID=-
  source "$ROOT/bin/_install-bundle.sh"
  source "$ROOT/bin/_install-current.sh"
  install_bundle_binaries
) || fail "the install's bundle step failed"
NEW_INODE=$(stat -f %i "$MACOS/marspot-shell")
NEW_IDENT="$(ident "$MACOS/marspot-shell")"
[[ $NEW_INODE != "$OLD_INODE" ]] || fail "the bundle's shell was not written: still inode $OLD_INODE"
[[ $NEW_IDENT == *MARSPOT_PRODUCT=9* && $NEW_IDENT == *shell:9* ]] \
  || fail "the bundle's shell is not current/'s build: $NEW_IDENT"
codesign --verify --strict "$APP" 2>"$SB/verify.err" || fail "the bundle does not verify: $(cat "$SB/verify.err")"
sleep 5
kill -0 "$L1" 2>/dev/null || fail "the running shell $L1 died when its bundle file was replaced"
"$CLI" --panes >/dev/null 2>&1 || fail "the running shell no longer answers"
lsof -w -a -p "$L1" -d txt -Fi 2>/dev/null | grep -q "^i$OLD_INODE$" || fail "shell $L1 lost its image"
echo "evidence: [4] bundle shell inode $OLD_INODE -> $NEW_INODE while pid $L1 runs it; pid alive, answers, still maps $OLD_INODE; bundle verifies"
echo "evidence: [4] bundle shell now $NEW_IDENT"
stop_app
start_bundle between.json
lsof -w -a -p "$L1" -d txt -Fi 2>/dev/null | grep -q "^i$NEW_INODE$" || fail "the next start did not run the new bundle shell"
echo "evidence: [4] next start: pid $L1 runs inode $NEW_INODE"

cleanup
trap - EXIT
echo "PASS — a stale bundle shell moved nothing backwards, and its install rewrote it under the running app"
