#!/usr/bin/env bash
#
# The web client in a real browser against a real remote process: the
# built page is served from loopback, marspot-remote serves it a
# stand-in shell's panes and a recorded Claude Code session
# (crates/marspot-remote/examples/fixture_shell.rs, folded with the
# shell's own fold: the first half at once, the rest a line at a time,
# the newest 4 messages in the first snapshot), and headless Chromium
# pairs, connects with the end-to-end handshake, opens the Claude pane,
# pages back and waits for the whole conversation.
#
# What it proves:
#   - the handshake made in the page (WebCrypto keys, the wasm core)
#     is one the studio side accepts, with the device line the page shows;
#   - the pane tree shows every pane with its kind, nesting and state,
#     and follows a state change;
#   - the conversation on the page is the record's, in order, with the
#     tool calls' final statuses, paged back past the first snapshot;
#   - nothing the fold hides is on the page; no CSP violation; nothing thrown;
#   - when the remote process goes away the page shows the pairing form
#     again, and connects to a new one without a reload.
#
# Runs where a browser is: CHROME names it, else the newest Playwright
# headless shell, else google-chrome.  Needs bun, node, cargo and a clang
# for wasm32 (see bin/build.sh).
set -uo pipefail

WEB="$(cd "$(dirname "$0")/.." && pwd)"
ROOT="$(cd "$WEB/../.." && pwd)"
TARGET="${CARGO_TARGET_DIR:-$ROOT/target}"
FIXTURE="$ROOT/crates/marspot-adapters/src/claude/fixtures/convo_session.jsonl"
SB="$(mktemp -d "${TMPDIR:-/tmp}/marspot-web-test.XXXXXX")"
PIDS=()

fail() {
  echo "FAIL: $*"
  for f in fixture.log remote.log remote2.log serve.log drive.err; do
    [[ -s "$SB/$f" ]] && { echo "  --- $f:"; tail -20 "$SB/$f" | sed 's/^/    /'; }
  done
  exit 1
}
ok() { echo "  ✓ $1"; }
cleanup() {
  local rc=$?
  for p in "${PIDS[@]}"; do kill "$p" 2>/dev/null; done
  (( rc != 0 )) || rm -rf "${SB:?}"
}
trap cleanup EXIT

if [[ -z "${CHROME:-}" ]]; then
  CHROME="$(ls -d "$HOME"/.cache/ms-playwright/chromium_headless_shell-*/*/chrome-headless-shell 2>/dev/null | sort -V | tail -1)"
  [[ -n "$CHROME" ]] || CHROME="$(command -v google-chrome || true)"
fi
[[ -x "$CHROME" ]] || fail "no browser (set CHROME)"

echo "==> building"
"$WEB/bin/build.sh" || fail "the page did not build"
cargo build --manifest-path "$ROOT/Cargo.toml" -p marspot-remote --bin marspot-remote --example fixture_shell 2>"$SB/build.log" || { cat "$SB/build.log"; fail "marspot-remote did not build"; }
ok "built (browser: $CHROME)"

"$TARGET/debug/examples/fixture_shell" "$SB/control.sock" "$FIXTURE" 15 150 4 >"$SB/fixture.log" 2>&1 &
PIDS+=($!)
node "$WEB/test/serve.mjs" "$WEB/dist" >"$SB/serve.port" 2>"$SB/serve.log" &
PIDS+=($!)
for (( i = 0; i < 100; i++ )); do [[ -s "$SB/serve.port" && -S "$SB/control.sock" ]] && break; sleep 0.1; done
PORT="$(tr -d '\n' < "$SB/serve.port")"
[[ -n "$PORT" ]] || fail "the static server did not start"
[[ -S "$SB/control.sock" ]] || fail "the stand-in shell did not start"

mkdir -m 0700 "$SB/remote"
"$TARGET/debug/marspot-remote" --dir "$SB/remote" --control "$SB/control.sock" --listen 127.0.0.1:0 --origin "http://127.0.0.1:$PORT" >"$SB/remote.log" 2>&1 &
REMOTE_PID=$!
PIDS+=("$REMOTE_PID")
for (( i = 0; i < 100; i++ )); do [[ -s "$SB/remote/listen" && -s "$SB/remote/identity.pub" ]] && break; sleep 0.1; done
[[ -s "$SB/remote/listen" ]] || fail "marspot-remote never said where it listens"
PAIRING="marspot1:$(tr -d '\n' < "$SB/remote/identity.pub")@$(tr -d '\n' < "$SB/remote/listen")"
ok "page on 127.0.0.1:$PORT, remote process on $(cat "$SB/remote/listen")"

echo "==> the page pairs, connects and reads the conversation"
LISTEN="$(tr -d '\n' < "$SB/remote/listen")"
RESTART_PID="$REMOTE_PID" RESTART_LOG="$SB/remote2.log" \
RESTART_CMD="$(node -e 'console.log(JSON.stringify(process.argv.slice(1)))' "$TARGET/debug/marspot-remote" --dir "$SB/remote" --control "$SB/control.sock" --listen "$LISTEN" --origin "http://127.0.0.1:$PORT")" \
node "$WEB/test/drive.mjs" "$CHROME" "http://127.0.0.1:$PORT/" "$PAIRING" "$SB/remote/devices.tsv" 25 90 "$SB/profile" >"$SB/dom.tsv" 2>"$SB/drive.err" \
  || fail "the page did not get through (see drive.err)"
grep -q 'connected' "$SB/remote.log" || fail "the remote process saw no device"
ok "handshake done in the page; the remote process served device $(cut -f1 "$SB/remote/devices.tsv" | head -c 8)…"

diff "$WEB/test/expected.tsv" <(grep -E '^(pane|msg)	' "$SB/dom.tsv") >"$SB/diff.txt" || { cat "$SB/diff.txt"; fail "the page is not the record"; }
ok "3 panes with their kinds, nesting and final states; 25 messages in order with their final statuses"
pages="$(sed -n 's/^pages\t//p' "$SB/dom.tsv")"
(( ${pages:-0} >= 1 )) || fail "the first snapshot held everything; nothing was paged back"
ok "paged back past the first snapshot ($pages clicks on Earlier messages)"
[[ "$(sed -n 's/^csp\t//p' "$SB/dom.tsv")" == 0 ]] || fail "the page broke its content security policy"
ok "no CSP violation, nothing thrown, no hidden record text on the page"
[[ "$(sed -n 's/^reconnected\t//p' "$SB/dom.tsv")" == 1 ]] || fail "the page did not connect again"
ok "the remote process went away: the page closed its side, offered the pairing form again and reconnected without a reload"
echo "PASS"
