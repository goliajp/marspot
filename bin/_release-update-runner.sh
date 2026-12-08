#!/bin/bash
# bin/_release-update-runner.sh TOOLS REMOTE TAG TAR WINDOWS GRID — the
# runner's side of bin/test-release-update.sh, inside its hold of the
# runner's gui lock.  TOOLS holds this script and its helpers; REMOTE the
# older disk image (old.dmg) and the release (serve/), and becomes the
# scratch HOME.  Everything it starts is stopped by the pids it recorded
# before the hold ends, the copied app is unregistered from LaunchServices
# before REMOTE is deleted, and bin/_run-leftovers.sh then checks that
# nothing of the run stays (left: fails the run; unread: exit 3).  Exit 76:
# another job of ours held the lock beside this one, nothing was started.
set -uo pipefail
TOOLS="$1"; REMOTE="$2"; TAG="$3"; TAR="$4"; WINDOWS="$5"; GRID="$6"
FRESH="$REMOTE/home"
STATE="$FRESH/Library/Application Support/marspot"
LOG="$FRESH/Library/Logs/Marspot/marspot.log"
TREE="$STATE/binaries"
fail=0
check() { if "${@:2}"; then echo "  ok    $1"; else echo "  FAIL  $1"; fail=1; fi; }
ours() { ps -axww -E -o pid=,command= | grep -F "HOME=$FRESH" | grep -v grep; }
# pid and executable path, tab-separated: the state directory's path has
# a space in it, so a command line cannot be split on blanks
procs() { for p in $(ours | awk '{print $1}'); do printf '%s\t%s\n' "$p" "$(ps -o comm= -p "$p")"; done; }

# shellcheck source=bin/_run-end.sh
source "$TOOLS/_run-end.sh"
run_alone "$REMOTE"

# the http server and the app are recorded as they start (run_note) and
# stopped by that record, the pane shells by the registry (`ps` shows no
# environment for /bin/zsh); a second signal does not cut the cleanup
# short
cleanup() {
  local rc=$?; trap '' TERM INT HUP
  trap - EXIT
  # shellcheck disable=SC2046 # pids
  run_stop $(run_pairs "$STATE/sessions")
  [ -d "$REMOTE/mnt/Marspot.app" ] && hdiutil detach "$REMOTE/mnt" -quiet
  "$TOOLS/_lsregister.sh" drop "$REMOTE" >/dev/null
  rm -rf "${REMOTE:?}"
  run_verdict "$rc" "$REMOTE/"
}
trap cleanup EXIT
trap 'exit 143' TERM INT HUP

mkdir -p "$FRESH/tmp" "$FRESH/Applications" "$REMOTE/mnt"
hdiutil attach "$REMOTE/old.dmg" -nobrowse -readonly -mountpoint "$REMOTE/mnt" -quiet || { echo "cannot mount"; exit 1; }
cp -R "$REMOTE/mnt/Marspot.app" "$FRESH/Applications/"
hdiutil detach "$REMOTE/mnt" -quiet
APP="$FRESH/Applications/Marspot.app"
OLD="$(/usr/libexec/PlistBuddy -c 'Print :CFBundleShortVersionString' "$APP/Contents/Info.plist")"
echo "==> installed $OLD, release on offer $TAG"

# the releases API, as far as the updater reads it
PORT=$(( 20000 + RANDOM % 20000 ))
cat > "$REMOTE/serve/feed.json" <<JSON
{"tag_name": "$TAG", "assets": [
 {"name": "$TAR", "browser_download_url": "http://127.0.0.1:$PORT/$TAR"},
 {"name": "$TAR.sig", "browser_download_url": "http://127.0.0.1:$PORT/$TAR.sig"}]}
JSON
/usr/bin/python3 -m http.server "$PORT" --bind 127.0.0.1 -d "$REMOTE/serve" >/dev/null 2>&1 &
HTTP_PID=$!
# /usr/bin/python3 hands over to the developer tools' Python, in the same
# process, at its own pace
run_note "$HTTP_PID" Python

# no agent installs here: this run is about the update alone.  Remote
# access is on, which a release before it does not know
mkdir -p "$STATE"
printf 'agents.install = false\nremote_enabled = true\nremote_listen = "127.0.0.1:0"\n' > "$STATE/settings.toml"
if [ "$WINDOWS" -gt 1 ]; then
  # shellcheck source=bin/_release-update-windows.sh
  source "$TOOLS/_release-update-windows.sh"
  seed_windows
  # shellcheck source=bin/_release-update-messages.sh
  source "$TOOLS/_release-update-messages.sh"
fi
# what the release holds, by its tarball
BINS="$(tar -tzf "$REMOTE/serve/$TAR" | sort)"

env -i HOME="$FRESH" USER="$(id -un)" LOGNAME="$(id -un)" SHELL=/bin/zsh \
  PATH=/usr/bin:/bin:/usr/sbin:/sbin TMPDIR="$FRESH/tmp" LANG=en_US.UTF-8 \
  MARSPOT_UPDATE_FEED="http://127.0.0.1:$PORT/feed.json" \
  "$APP/Contents/MacOS/marspot-shell" >"$FRESH/stdout.log" 2>&1 &
SHELL_PID=$!
run_note "$SHELL_PID" marspot-shell

wait_for() { local until=$(( $(date +%s) + $1 )); shift; until "$@"; do [ "$(date +%s)" -ge "$until" ] && return 1; sleep 1; done; }
booted() { grep -q CORE_BOOT "$LOG" 2>/dev/null && [ "$(ls "$STATE/sessions" 2>/dev/null | wc -l)" -ge 1 ]; }
staged() { [ -f "$TREE/pending/marspot-core" ] && [ -f "$TREE/pending/marspot-shell" ] && [ -f "$TREE/pending/marspot-session" ]; }
starts() { grep -c $'\tSTARTUP\tmarspot-shell starting' "$LOG" 2>/dev/null; }
restarted() { [ "$(starts)" -ge 2 ] && [ "$(grep -c CORE_BOOT "$LOG")" -ge 2 ] && ! [ -e "$TREE/pending/marspot-core" ]; }

check "the installed copy boots" wait_for 60 booted
check "it finds, verifies and stages the release (30 s after start)" wait_for 150 staged
[ "$WINDOWS" -gt 1 ] && check "all $WINDOWS windows show their pane before the update" wait_for 60 content_in 0
# read once every window is up: with several, their sessions come up one by one
PANE_BEFORE="$(ls "$STATE/sessions")"
MESSAGES=0
if [ "$WINDOWS" -gt 1 ]; then
  MESSAGES=40
  check "a message from one pane reaches the other before the update" messages_begin
  [ "$fail" = 0 ] || MESSAGES=0
fi
SESSION_BEFORE="$(procs | awk -F'\t' '$2 ~ /\/marspot-session$/ {print $1}' | head -1)"
MARK=$(wc -l < "$LOG")
# what leaving the window does; nobody is at this console to do it
env -i HOME="$FRESH" PATH=/usr/bin:/bin "$APP/Contents/MacOS/marspot-shell" --trigger >/dev/null 2>&1
check "it comes back up on the release" wait_for 300 restarted
[ "$WINDOWS" -gt 1 ] && check_windows
SWAPPED=$(date +%s)

# read whole before matching: under pipefail, grep -q quitting early
# hands codesign a SIGPIPE and fails the pipe on a match
sig() { codesign -dv "$1" 2>&1; }
team() { [[ "$(sig "$1")" == *TeamIdentifier=KF79DRC524* ]]; }
runtime() { [[ "$(sig "$1")" =~ flags=[^[:space:]]*runtime ]]; }
from_state() { [[ "$(procs | awk -F'\t' -v s="/$1" 'substr($2, length($2) - length(s) + 1) == s {print $2}')" == */binaries/* ]]; }
same_pane() { [ "$(ls "$STATE/sessions")" == "$PANE_BEFORE" ] && kill -0 "$SESSION_BEFORE" 2>/dev/null; }
no_panic() { ! grep -qi 'panic' "$LOG" "$FRESH/stdout.log"; }
no_errors() { [[ -z "$(awk -F'\t' '$3=="ERROR"' "$LOG")" ]]; }

echo "==> what is running"
procs | awk -F'\t' '{print "  " $1 "  " $2}' | sed "s|$FRESH|~|"
check "shell process is still the one that was started" kill -0 $SHELL_PID
check "core runs from the state directory" from_state marspot-core
# an updater stages the binaries it knows by name; what a release added
# since, the new shell fetches from its own release after the swap.
# PLACED is how long that may take: from 0.23.0 on mini2 (2026-12-03) the
# binaries were there 1.1 s after the new shell's start and the message
# process ran after 5.1 s
PLACED=30
in_place() { local b; for b in $BINS; do [ -x "$TREE/current/$b" ] || return 1; done; }
since_swap() { echo "    $(( $(date +%s) - SWAPPED )) s after the windows were back"; }
[ "$(wc -w <<<"$BINS")" -ge 3 ] || { echo "  FAIL  the release's tarball lists no binaries"; fail=1; }
check "every binary of the release is in the state directory (within $PLACED s)" wait_for "$PLACED" in_place
since_swap
check "the message process runs from the state directory" wait_for "$PLACED" from_state marspot-mail
since_swap
check "the remote clients' process runs from the state directory" wait_for "$PLACED" from_state marspot-remote
since_swap
check "it listens" wait_for 20 test -s "$STATE/remote/listen"
pairing() { [ -n "$(env -i HOME="$FRESH" PATH=/usr/bin:/bin "$TREE/current/marspot-remote" pair --dir "$STATE/remote" --relay 127.0.0.1:9)" ]; }
check "a pairing can be started" pairing
# the agents' hooks run the marspot-peer the shell finds first, which is
# the one in the state directory; the bundle keeps the disk image's
PEER_MEMBER="$(grep -E '(^|/)marspot-peer$' <<<"$BINS" || true)"
peer_is_the_releases() {
  [ -n "$PEER_MEMBER" ] && tar -xzOf "$REMOTE/serve/$TAR" "$PEER_MEMBER" | cmp -s - "$TREE/current/marspot-peer"
}
check "the release's marspot-peer is in the state directory" peer_is_the_releases
peer_answers() { env -i HOME="$FRESH" PATH=/usr/bin:/bin "$TREE/current/marspot-peer" --help >/dev/null 2>&1; }
check "it runs" peer_answers
[ "$MESSAGES" -eq 0 ] || messages_end
for b in $BINS; do
  check "$b in place carries the Developer ID" team "$TREE/current/$b"
  check "$b in place has the Hardened Runtime" runtime "$TREE/current/$b"
done
echo "==> what is in place"
ls -la "$TREE/current" 2>&1 | sed 's/^/  /'
for b in $BINS; do
  echo "  $b: $(codesign -dv "$TREE/current/$b" 2>&1 | grep -E '^(Identifier|TeamIdentifier|CodeDirectory)' | tr '\n' ' ')"
done
check "the pane and its session process survived" same_pane
check "no panic" no_panic
check "no ERROR lines" no_errors
echo "==> the update, as the log tells it"
grep -E $'\t(STARTUP|CORE_BOOT|peerbus\.mail\.[a-z_]*|remote\.[a-z_]*|UPDATE_[A-Z_]*|SHELL_SELF_UPDATE|PROBE_[A-Z_]*)\t' "$LOG" | awk -F'\t' '{print "  " $1 "  " $4 "  " $7 "  " substr($8,1,70)}' | head -24
echo "==> warnings"
awk -F'\t' '$3=="WARN"{print "  " $7 "  " substr($8,1,140)}' "$LOG" | sort | uniq -c | sort -rn | head
echo "==> stdout/stderr (tail)"
tail -4 "$FRESH/stdout.log" | sed 's/^/  /'
exit $fail
