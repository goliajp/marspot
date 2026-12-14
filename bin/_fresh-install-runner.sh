#!/bin/bash
# bin/_fresh-install-runner.sh TOOLS DMG RUN_ID WAIT VENDOR [NAME=value] —
# the runner's side of bin/test-fresh-install.sh, inside its hold of the
# runner's gui lock (what it checks is said there).  TOOLS holds this
# script and its helpers, DMG the image.  Everything it starts is stopped
# by the pids it recorded before the hold ends, the copied app is
# unregistered from LaunchServices before the scratch HOME is deleted, and
# bin/_run-leftovers.sh then checks that nothing of the run stays.  Exit 76:
# another job of ours held the lock beside this one, nothing was started.
set -uo pipefail
TOOLS="$1"; DMG="$2"; RUN_ID="$3"; WAIT="$4"; VENDOR="$5"
# one more NAME=value for the app
EXTRA="${6:-MARSPOT_FRESH=1}"
# shellcheck source=bin/_run-end.sh
source "$TOOLS/_run-end.sh"
run_alone "$DMG"
FRESH="$(mktemp -d "/tmp/marspot-$RUN_ID.XXXXXX")" || exit 1
# launchd and bundle APIs report the resolved /private/tmp spelling
REAL="$(cd "$FRESH" && pwd -P)" || exit 1
MNT="$FRESH/mnt"
STATE="$FRESH/Library/Application Support/marspot"
LOG="$FRESH/Library/Logs/Marspot/marspot.log"
CLAUDE_CONFIG="$FRESH/.claude"
SETTINGS="$CLAUDE_CONFIG/settings.json"
TCC_STREAM="$TOOLS/_tcc-stream.sh"
TCC_PROMPTS="$TOOLS/_tcc-prompts.sh"
fail=0
unmeasured=0
check() { if "${@:2}"; then echo "  ok    $1"; else echo "  FAIL  $1"; fail=1; fi; }
# the paths reach awk through its environment, not its arguments, and
# only " HOME=" with a blank before it is a match: neither the awk nor
# its own environment ("OURS_HOME=...") is then taken for one of the run's
ours() {
  ps -axww -E -o pid=,command= | OURS_HOME="$FRESH" OURS_FRESH="$FRESH/" OURS_REAL="$REAL/" awk \
    'index($0 " ", " HOME=" ENVIRON["OURS_HOME"] " ") || index($2, ENVIRON["OURS_FRESH"]) == 1 || index($2, ENVIRON["OURS_REAL"]) == 1'
}

# by the registry: a pane's shell may have been started by launchd, not
# as its session's child, and `ps` shows no environment for it
pane_shells() { local e; for e in "$STATE"/sessions/*/entry.toml; do [[ -f $e ]] && entry_shell_pid "$e"; done; return 0; }

# the app and the sampler are recorded as they start
# (run_note) and stopped by that record; a second signal does not cut
# the cleanup short
cleanup() {
  local rc=$?; trap '' TERM INT HUP
  trap - EXIT
  # shellcheck disable=SC2046 # pids
  run_stop $(run_pairs "$STATE/sessions")
  "$TCC_STREAM" drop "$TOOLS/run"
  hdiutil detach "$MNT" -quiet 2>/dev/null
  "$TOOLS/_lsregister.sh" drop "$FRESH" "$REAL" >/dev/null
  rm -rf "${FRESH:?}" "${DMG:?}"
  run_verdict "$rc" "$FRESH/" "$REAL/"
}
trap cleanup EXIT
trap 'exit 143' TERM INT HUP

# read whole, then matched: `grep -q` hanging up early fails the pipe
notarised() { local out; out="$(spctl --assess -v "$@" 2>&1)"; [[ "$out" == *"Notarized Developer ID"* ]]; }
echo "==> the image, as Gatekeeper sees it"
check "disk image is notarised" notarised --type open --context context:primary-signature "$DMG"
mkdir -p "$MNT" "$FRESH/Applications" "$FRESH/tmp"
hdiutil attach "$DMG" -nobrowse -readonly -mountpoint "$MNT" -quiet || { echo "cannot mount"; exit 1; }
cp -R "$MNT/Marspot.app" "$FRESH/Applications/"
hdiutil detach "$MNT" -quiet
APP="$FRESH/Applications/Marspot.app"
check "app is notarised" notarised --type execute "$APP"
check "bundle carries marspot-peer" test -x "$APP/Contents/MacOS/marspot-peer"
check "bundle carries marspot-mail" test -x "$APP/Contents/MacOS/marspot-mail"

echo "==> first launch, empty HOME"
# The pane's shell, with a note of the environment it was started in:
# `ps` cannot read a login zsh's, so the shell writes it down itself.
# Only the pane starts it with no arguments.
cat > "$FRESH/pane-shell" <<'SH'
#!/bin/sh
[ $# -eq 0 ] && env > "$HOME/pane.env"
exec /bin/zsh "$@"
SH
chmod +x "$FRESH/pane-shell"
# The system's own dialogs on screen, by window number, so the ones
# already up are not counted as this run's.  Seen on mini (macOS 27):
# with older dialogs left unanswered, a new permission prompt shows no
# window at all, so these are reported and the log decides.
prompt_windows() {
  /usr/bin/osascript -l JavaScript -e 'ObjC.import("CoreGraphics");
  var all = ObjC.deepUnwrap(ObjC.castRefToObject($.CGWindowListCopyWindowInfo($.kCGWindowListOptionOnScreenOnly, 0)));
  var owners = ["UserNotificationCenter", "universalAccessAuthWarn", "CoreServicesUIAgent", "tccd"];
  all.filter(function (w) { return owners.indexOf(w.kCGWindowOwnerName) >= 0; })
    .map(function (w) { return w.kCGWindowNumber + " " + w.kCGWindowOwnerName; }).join("\n")' | sort
}
prompt_windows > "$FRESH/prompt-windows.before"
# Real agent CLIs never run on a runner.  The app's usage collector asks
# each installed codex through `codex app-server` (first pass 10 s after
# launch, then every 300 s), except while the CLIs come from stand-in
# installers: a stand-in has no account to read, so the collector leaves
# codex alone.  The claude and kimi passes start no agent CLI and stay as
# a fresh Mac has them.  With the vendors' installers (studio only) the
# collector asks the real codex as it would on any Mac, and that one
# command is allowed below.
# Every agent CLI process under the app, sampled each half second while
# it runs, as "<pid> <argv>".  Under the app means descended from the
# shell, from a pane's shell (launchd's child), carrying HOME=$FRESH or
# run from a binary under $FRESH (a LaunchAgent would be launchd's child):
# `ps` shows no environment for Apple's own binaries, a zsh among them.
# Allowed: `--version` (the app checks each install with it) and the
# claude bootstrap's `install`; anything else, `codex app-server` above
# all, fails the run.  FRESH_CHECK marks the CLIs this script runs itself.
agent_procs() {
  local roots
  roots=" $(cat "$FRESH/roots" 2>/dev/null) $(pane_shells | tr '\n' ' ') "
  ps -axww -E -o pid=,ppid=,command= | awk -v home="HOME=$FRESH" -v fresh="$FRESH/" -v real="$REAL/" -v roots="$roots" -v vendor="$VENDOR" '
    function env(s) { return s ~ /^[A-Za-z_][A-Za-z0-9_]*=/ }
    { pid[NR] = $1; ppid[NR] = $2; row[NR] = $0
      mine = index($0, home) || index($3, fresh) == 1 || index($3, real) == 1
      if (index(roots, " " $1 " ") || (mine && !index($0, " FRESH_CHECK=1"))) under[$1] = 1 }
    END {
      for (grew = 1; grew; ) { grew = 0
        for (r = 1; r <= NR; r++) if (!(pid[r] in under) && (ppid[r] in under)) { under[pid[r]] = 1; grew = 1 } }
      for (r = 1; r <= NR; r++) { if (!(pid[r] in under)) continue
        nf = split(row[r], f, " ")
        for (k = 3; k <= 4 && k <= nf; k++) { n = split(f[k], a, "/"); if (a[n] ~ /^(claude|codex|gemini|kimi)([-.]|$)/) break }
        if (k > 4 || k > nf) continue
        line = f[1]; for (i = 3; i <= nf && !(i > k && env(f[i])); i++) line = line " " f[i]
        nxt = (k + 1 <= nf && !env(f[k + 1])) ? f[k + 1] : ""
        if (nxt == "--version" && (k + 2 > nf || env(f[k + 2]))) continue
        if (a[n] ~ /^claude/ && nxt == "install") continue
        if (vendor == 1 && a[n] ~ /^codex/ && nxt == "app-server") continue
        print line } }'
}
sample_agents() {
  while :; do
    echo tick
    agent_procs
    sleep 0.5
  done > "$FRESH/agents.seen" 2>&1
}
# The instrument has to be seen to see: a process named codex under the
# same HOME must show up in the samples.  An ad hoc signed copy of sleep,
# because `ps` hides an Apple binary's environment.
mkdir -p "$FRESH/probe"
cp /bin/sleep "$FRESH/probe/codex"
codesign -f -s - "$FRESH/probe/codex" 2>/dev/null
sample_agents &
SAMPLER_PID=$!
# no "Terminated" notice when it is stopped below
disown "$SAMPLER_PID"
run_note "$SAMPLER_PID" bash
# waited for here, so never among the pids the stop is given
env -i HOME="$FRESH" "$FRESH/probe/codex" 2 &
PROBE_PID=$!
wait $PROBE_PID
# Stand-in installers: each leaves a mark that it ran and a command
# where the vendor's goes, with the directory the vendor's creates.
FIXTURES="$FRESH/fixtures"
mkdir -p "$FIXTURES"
stand_in() {  # <cli> <dir of the command> <config dir>
  cat > "$FIXTURES/install-$1.sh" <<SH
mkdir -p "\$HOME/$2" "\$HOME/$3"
touch "\$HOME/ran-$1"
printf '#!/bin/sh\\n[ "\$1" = --version ] && echo "$1 0.0.0 (stand-in)"\\nexit 0\\n' > "\$HOME/$2/$1"
chmod +x "\$HOME/$2/$1"
SH
}
stand_in claude .local/bin .claude
stand_in codex .local/bin .codex
stand_in gemini .local/bin .gemini
stand_in kimi .kimi-code/bin .kimi-code
SEAM=()
if [ "$VENDOR" != 1 ]; then
  SEAM=("MARSPOT_DEV_AGENTS_FROM=$FIXTURES" "MARSPOT_STATE_DIR=$STATE")
  LOG="$STATE/logs/marspot.log"
fi
# the longest the run can take from here: the question, the installs and
# what follows them
tcc_start="$("$TCC_STREAM" start "$TOOLS/run.tcc" $((WAIT + 600)))"
STARTED="$(date '+%Y-%m-%d %H:%M:%S')"
env -i HOME="$FRESH" USER="$(id -un)" LOGNAME="$(id -un)" SHELL="$FRESH/pane-shell" \
  PATH=/usr/bin:/bin:/usr/sbin:/sbin TMPDIR="$FRESH/tmp" LANG=en_US.UTF-8 "$EXTRA" ${SEAM[@]+"${SEAM[@]}"} \
  "$APP/Contents/MacOS/marspot-shell" >"$FRESH/stdout.log" 2>&1 &
SHELL_PID=$!
run_note "$SHELL_PID" marspot-shell
echo "$SHELL_PID" > "$FRESH/roots"

echo "==> before anyone answers"
# the installer's first pass is 15 s after launch; every missing CLI is
# asked about in it, and nothing is fetched
asked() { grep -q INSTALL_ASK_SHOWN "$LOG" 2>/dev/null; }
deadline=$(( $(date +%s) + 120 ))
until asked || [ "$(date +%s)" -ge "$deadline" ] || ! kill -0 $SHELL_PID 2>/dev/null; do sleep 2; done
sleep 10
check "the question before the first install is shown over the pane" asked
check "the shell waits for a yes for each missing CLI" \
  test "$(awk -F'\t' '$7=="agents.asked"' "$LOG" | grep -c .)" -ge 1
no_install_yet() {
  ! ls "$FRESH"/ran-* >/dev/null 2>&1 \
    && ! ls -d "$FRESH"/tmp/marspot-*-install-* >/dev/null 2>&1 \
    && ! awk -F'\t' '$7=="agents.installed"' "$LOG" | grep -q . \
    && [ ! -e "$FRESH/.local/bin/claude" ] && [ ! -e "$FRESH/.kimi-code/bin/kimi" ]
}
check "no installer fetched or run without a yes" no_install_yet
# the answer, as the settings panel or a y over the pane writes it
for cli in claude codex gemini kimi; do
  echo "agents.install.$cli = yes" >> "$STATE/settings.toml"
done
echo "==> after yes for every CLI"

codex_bin() { [ -x "$FRESH/.local/bin/codex" ] || ls "$FRESH"/.codex/packages/standalone/current/bin/codex >/dev/null 2>&1; }
clis() { [ -x "$FRESH/.local/bin/claude" ] && codex_bin && [ -x "$FRESH/.kimi-code/bin/kimi" ]; }
inbound() { grep -q '"crossSessionInbound": "accept"' "$SETTINGS" 2>/dev/null; }
kimi_peer() { grep -q '"marspot"' "$FRESH/.kimi-code/mcp.json" 2>/dev/null && grep -q 'kimi-hook' "$FRESH/.kimi-code/config.toml" 2>/dev/null; }
hooks() { grep -q 'cc-statusline' "$SETTINGS" 2>/dev/null && grep -q 'claude-hook' "$SETTINGS" 2>/dev/null && inbound && kimi_peer; }
deadline=$(( $(date +%s) + WAIT ))
until { clis && hooks; } || [ "$(date +%s)" -ge "$deadline" ] || ! kill -0 $SHELL_PID 2>/dev/null; do sleep 5; done

runs() { env -i HOME="$FRESH" FRESH_CHECK=1 PATH="$FRESH/.local/bin:/usr/bin:/bin" "$1" --version >/dev/null 2>&1; }
pane_path() { grep -q "^PATH=$FRESH/.local/bin:" "$FRESH/pane.env"; }
pane_path_kimi() { grep -q "^PATH=.*:$FRESH/.kimi-code/bin:" "$FRESH/pane.env"; }
kimi_runs() { env -i HOME="$FRESH" FRESH_CHECK=1 PATH=/usr/bin:/bin "$FRESH/.kimi-code/bin/kimi" --version >/dev/null 2>&1; }
kimi_doctor() { env -i HOME="$FRESH" FRESH_CHECK=1 PATH=/usr/bin:/bin "$FRESH/.kimi-code/bin/kimi" doctor >/dev/null 2>&1; }
# a gemini the machine already had is left alone, and that counts, but
# only with the vendors' installers: the stand-in must have put its own
# into the empty HOME
gemini_there() {
  if [ "$VENDOR" = 1 ]; then runs gemini || /bin/zsh -ilc 'command -v gemini' >/dev/null 2>&1
  else [ -e "$FRESH/ran-gemini" ] && [ -x "$FRESH/.local/bin/gemini" ] && runs gemini; fi
}
no_panic() { ! grep -qi 'panic' "$LOG" "$FRESH/stdout.log"; }
no_errors() { ! awk -F'\t' '$3=="ERROR"' "$LOG" | grep -q .; }
one_pane() { [ "$(ls "$STATE/sessions" 2>/dev/null | wc -l)" -ge 1 ]; }
# The windows the app has on screen, one per line as
# "<layer> <width>x<height>", as the window server lists them: an
# ordinary window is on layer 0.  This much needs no permission; a
# title would need Screen Recording.
app_windows() {
  /usr/bin/osascript -l JavaScript -e 'function run(argv) {
  ObjC.import("CoreGraphics");
  var all = ObjC.deepUnwrap(ObjC.castRefToObject($.CGWindowListCopyWindowInfo($.kCGWindowListOptionOnScreenOnly, 0)));
  return all.filter(function (w) { return String(w.kCGWindowOwnerPID) === argv[0]; })
    .map(function (w) { return w.kCGWindowLayer + " " + w.kCGWindowBounds.Width + "x" + w.kCGWindowBounds.Height; })
    .join("\n");
}' "$SHELL_PID"
}
one_main_window() { local w; w="$(app_windows)"; [ "$(grep -c . <<<"$w")" -eq 1 ] && [[ $w == "0 "* ]]; }

echo "==> what is running"
ours | awk '{n=split($2,a,"/"); print "  " $1 "  " a[n]}'
for p in $(pane_shells); do echo "  $p  $(ps -o comm= -p "$p") (pane shell)"; done
echo "==> what is on screen"
app_windows | sed 's/^/  /'
echo "==> system permission requests since $STARTED"
# the log names the app's copy by its real path, /private/tmp/...
tcc_end="$("$TCC_STREAM" end "$TOOLS/run.tcc")"
"$TCC_PROMPTS" "$TOOLS/run.tcc" "$tcc_start" "$tcc_end" "$REAL/" > "$FRESH/prompts" 2>&1
tcc_rc=$?
sed '/^requests=/d' "$FRESH/prompts" | sed 's/^/  /'
tally="$(grep '^requests=' "$FRESH/prompts" || true)"
prompts="$(sed -n 's/.*prompts=\([0-9]*\).*/\1/p' <<<"$tally")"
stored="$(sed -n 's/.*stored=\([0-9]*\).*/\1/p' <<<"$tally")"
prompt_windows | comm -13 "$FRESH/prompt-windows.before" - > "$FRESH/prompt-windows.new"
echo "  ${tally:-no tally} (live capture of tccd AUTHREQ_*; exit $tcc_rc);" \
  "$(grep -c . "$FRESH/prompt-windows.new") new system dialogs on screen"
sed 's/^/  new dialog: /' "$FRESH/prompt-windows.new"
echo "==> what it did"
check "shell is still running" kill -0 $SHELL_PID
check "one window on screen, the main one" one_main_window
check "core booted" grep -q CORE_BOOT "$LOG"
check "state is under Application Support" test -d "$STATE/sessions"
check "nothing under Caches" test ! -e "$FRESH/Library/Caches/marspot"
check "a pane has a shell" one_pane
check "the pane's PATH has ~/.local/bin" pane_path
check "the pane's PATH has ~/.kimi-code/bin" pane_path_kimi
for cli in claude codex; do check "$cli installed and runs" runs "$cli"; done
if [ "$VENDOR" = 1 ]; then check "gemini installed, or already on this machine" gemini_there
else check "gemini installed by its stand-in and runs" gemini_there; fi
check "kimi installed and runs" kimi_runs
check "kimi has the peer server and the inbox hooks" kimi_peer
check "kimi accepts the configuration it was given" kimi_doctor
check "status-line hook in the new claude config" grep -q 'cc-statusline' "$SETTINGS"
check "pane-name hooks in the new claude config" grep -q 'claude-hook' "$SETTINGS"
check "messages from other sessions accepted in the new claude config" inbound
check "claude settings still parse" plutil -convert xml1 -o /dev/null "$SETTINGS"
check "profiles skill in the claude config" test -x "$CLAUDE_CONFIG/skills/marspot-profiles/profiles.sh"
check "codex has the peer server" grep -q 'mcp_servers.marspot' "$FRESH/.codex/config.toml"
check "no panic" no_panic
check "no ERROR lines" no_errors
run_kill "$SAMPLER_PID"
samples="$(grep -c '^tick$' "$FRESH/agents.seen")"
probe_seen() { grep -q "^$PROBE_PID .*/probe/codex 2$" "$FRESH/agents.seen"; }
grep -v -e '^tick$' -e "^$PROBE_PID " "$FRESH/agents.seen" | sort -u > "$FRESH/agents.bad"
no_agents() { [ "$samples" -gt 0 ] && [ ! -s "$FRESH/agents.bad" ]; }
collector_left_codex() {
  awk -F'\t' '$7=="usage.collector" && /provider=codex/ && /by=none/' "$LOG" | grep -q . \
    && test ! -e "$STATE/usage/codex-usage.json"
}
check "the sampler saw its own process named codex" probe_seen
check "no agent CLI process under the app but --version and the claude installer ($samples samples)" no_agents
sed 's/^/  agent process: /' "$FRESH/agents.bad"
[ "$VENDOR" = 1 ] || check "the usage collector left the stand-in codex alone" collector_left_codex
# A request the login user's TCC database already answers, allowed or
# denied, is not asked again, and that database is the user's, not
# HOME's: the empty HOME does not make it new.  So the count is a
# verdict only when the log is readable and tccd answered none of the
# app's requests from a stored decision; otherwise it is not measured
# (exit 3), which is neither a pass nor a failure.  More than one prompt
# fails either way.
# redaction can only hide requests, so a count over one fails even then
if [[ $prompts =~ ^[0-9]+$ ]] && (( prompts > 1 )); then
  echo "  FAIL  at most one system permission prompt ($prompts asked)"; fail=1
elif [[ $tcc_rc != 0 || ! $prompts =~ ^[0-9]+$ ]]; then
  echo "  NOT MEASURED  at most one system permission prompt" \
    "(the capture of tccd's log is not whole: the instrument cannot see)"
  unmeasured=1
elif (( stored > 0 )); then
  echo "  NOT MEASURED  at most one system permission prompt ($prompts asked;" \
    "$stored answered from $(id -un)'s stored decisions, which a Mac that never ran marspot does not have)"
  unmeasured=1
else
  echo "  ok    at most one system permission prompt ($prompts asked; tccd evaluated every request afresh)"
fi

echo "==> warnings in the log"
awk -F'\t' '$3=="WARN"{print "  " $7 "  " substr($8,1,140)}' "$LOG" | sort | uniq -c | sort -rn | head -20
echo "==> what the plugins that write the configuration logged"
awk -F'\t' '$7 ~ /peerbus|claudecode|skills|profiles|hook/{print "  " $1 "  " $7 "  " substr($8,1,110)}' "$LOG" | tail -12
echo "==> installs"
awk -F'\t' '$7 ~ /agents\./{print "  " $1 "  " $7 "  " $8 "  " $9 "  " $10}' "$LOG"
echo "==> stdout/stderr of the app (tail)"
tail -5 "$FRESH/stdout.log" | sed 's/^/  /'
exit $(( fail ? 1 : unmeasured ? 3 : 0 ))
