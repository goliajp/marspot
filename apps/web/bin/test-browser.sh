#!/usr/bin/env bash
#
# The web client in a real browser, through a real relay, against a real
# remote process: the built page is served from loopback, marspot-relay
# runs on loopback with a certificate made for the run, marspot-remote
# dials out to it and serves a stand-in shell's panes and a recorded
# Claude Code session (crates/marspot-remote/examples/fixture_shell.rs,
# folded with the shell's own fold: the first half at once, the rest a
# line at a time, the newest 4 messages in the first snapshot), and
# headless Chromium takes the pairing string `marspot-remote pair`
# prints, pairs over WebTransport through the relay, opens the Claude
# pane, pages back and waits for the whole conversation.
#
# What it proves:
#   - the pairing handshake made in the page (WebCrypto keys, the wasm
#     core) is one the studio side accepts: it enters the browser in its
#     device table;
#   - the page reaches the studio only through the relay, and once it
#     has the pairing string may connect to the relay's origin and no
#     other;
#   - the pane tree shows every pane with its kind, nesting and state,
#     and follows a state change;
#   - the conversation on the page is the record's, in order, with the
#     tool calls' final statuses, paged back past the first snapshot;
#   - nothing the fold hides is on the page, and nothing of the
#     conversation is readable in what the relay forwarded; no CSP
#     violation; nothing thrown;
#   - when the remote process goes away the page shows the pairing form
#     again, and once a new one registers connects to it as the paired
#     device from the record it kept, without a reload or the pairing
#     string; that record holds no pairing key and the page reopens the
#     same conversation at the latest message;
#   - a pasted pairing string always pairs: the studio forgets the device
#     while the page keeps its record, and a fresh string enrols it
#     again; the page loses its record while the studio keeps the device,
#     and a fresh string pairs it again with the studio's line unchanged;
#     the studio knows the device's id by another key, refuses the
#     pairing and the page says so (offering the kept studio when it has
#     one) and keeps no new record; the refused string is spent and the
#     page says the studio closed it; a fresh string after it pairs.
#
# Runs where a browser is: CHROME names it, else the newest Playwright
# headless shell, else google-chrome.  Needs bun, node, cargo, openssl
# and a clang for wasm32 (see bin/build.sh).
set -uo pipefail

WEB="$(cd "$(dirname "$0")/.." && pwd)"
ROOT="$(cd "$WEB/../.." && pwd)"
TARGET="${CARGO_TARGET_DIR:-$ROOT/target}"
FIXTURE="$ROOT/crates/marspot-adapters/src/claude/fixtures/convo_session.jsonl"
SB="$(mktemp -d "${TMPDIR:-/tmp}/marspot-web-test.XXXXXX")"
PIDS=()

fail() {
  echo "FAIL: $*"
  for f in fixture.log relay.log remote.log remote2.log serve.log drive.err; do
    [[ -s "$SB/$f" ]] && { echo "  --- $f:"; tail -20 "$SB/$f" | sed 's/^/    /'; }
  done
  exit 1
}
ok() { echo "  ✓ $1"; }
cleanup() {
  local rc=$?
  # the remote process the driver started again, should the driver not end it
  [[ -s "$SB/restarted.pid" ]] && PIDS+=("$(cat "$SB/restarted.pid")")
  for p in "${PIDS[@]}"; do kill "$p" 2>/dev/null; done
  (( rc != 0 )) || rm -rf "${SB:?}"
}
trap cleanup EXIT

if [[ -z "${CHROME:-}" ]]; then
  CHROME="$(ls -d "$HOME"/.cache/ms-playwright/chromium_headless_shell-*/*/chrome-headless-shell "$HOME"/Library/Caches/ms-playwright/chromium_headless_shell-*/*/chrome-headless-shell 2>/dev/null | sort -V | tail -1)"
  [[ -n "$CHROME" ]] || CHROME="$(command -v google-chrome || true)"
fi
[[ -x "$CHROME" ]] || fail "no browser (set CHROME)"

json() { node -e 'console.log(JSON.stringify(process.argv.slice(1)))' -- "$@"; }

echo "==> building"
"$WEB/bin/build.sh" || fail "the page did not build"
cargo build --manifest-path "$ROOT/Cargo.toml" -p marspot-remote --bin marspot-remote --example fixture_shell 2>"$SB/build.log" || { cat "$SB/build.log"; fail "marspot-remote did not build"; }
# a cargo run of its own, as the release builds do: in one run with
# marspot-remote, grpcx's WebTransport would be built into it too
cargo build --manifest-path "$ROOT/Cargo.toml" -p marspot-relay --bin marspot-relay 2>"$SB/build.log" || { cat "$SB/build.log"; fail "marspot-relay did not build"; }
ok "built (browser: $CHROME)"

"$ROOT/bin/_relay-cert.sh" "$SB" || fail "no certificate for the relay"
# the browser trusts the run's certificate by its key, which it applies to
# QUIC only for an origin it is told speaks QUIC; nothing in the page changes
SPKI="$(openssl x509 -in "$SB/cert.pem" -pubkey -noout | openssl pkey -pubin -outform DER | openssl dgst -sha256 -binary | base64)"
RELAY_PORT="$(node -e 'const s = require("net").createServer().listen(0, "127.0.0.1", () => { console.log(s.address().port); s.close(); })')"

"$TARGET/debug/examples/fixture_shell" "$SB/control.sock" "$FIXTURE" 15 150 4 >"$SB/fixture.log" 2>&1 &
PIDS+=($!)
node "$WEB/test/serve.mjs" "$WEB/dist" >"$SB/serve.port" 2>"$SB/serve.log" &
PIDS+=($!)
for (( i = 0; i < 100; i++ )); do [[ -s "$SB/serve.port" && -S "$SB/control.sock" ]] && break; sleep 0.1; done
PORT="$(tr -d '\n' < "$SB/serve.port")"
[[ -n "$PORT" ]] || fail "the static server did not start"
[[ -S "$SB/control.sock" ]] || fail "the stand-in shell did not start"
# the relay takes a browser call only from the page it is told of
"$TARGET/debug/marspot-relay" --wt "127.0.0.1:$RELAY_PORT" --ws "127.0.0.1:$RELAY_PORT" --cert "$SB/cert.pem" --key "$SB/key.pem" \
  --origin "http://127.0.0.1:$PORT" --capture "$SB/capture.bin" >"$SB/relay.log" 2>&1 < /dev/null &
PIDS+=($!)

mkdir -m 0700 "$SB/remote"
REMOTE=("$TARGET/debug/marspot-remote" --dir "$SB/remote" --control "$SB/control.sock" --relay "127.0.0.1:$RELAY_PORT")
"${REMOTE[@]}" >"$SB/remote.log" 2>&1 &
REMOTE_PID=$!
PIDS+=("$REMOTE_PID")
for (( i = 0; i < 100; i++ )); do grep -q '^registered ' "$SB/remote/relay.state" 2>/dev/null && break; sleep 0.1; done
grep -q '^registered ' "$SB/remote/relay.state" 2>/dev/null || fail "marspot-remote never registered with the relay"
PAIRING="$("$TARGET/debug/marspot-remote" pair --dir "$SB/remote" --relay "127.0.0.1:$RELAY_PORT")" || fail "no pairing string"
ok "page on 127.0.0.1:$PORT, relay on port $RELAY_PORT (udp and tcp), the remote process registered with it"

echo "==> the page pairs through the relay and reads the conversation"
CHROME_ARGS="$(json "--ignore-certificate-errors-spki-list=$SPKI" "--origin-to-force-quic-on=127.0.0.1:$RELAY_PORT")" \
RESTART_PID="$REMOTE_PID" RESTART_CMD="$(json "${REMOTE[@]}")" RESTART_LOG="$SB/remote2.log" \
RESTART_READY="$SB/remote/relay.state" RESTART_PIDFILE="$SB/restarted.pid" \
REPAIR_DIR="$SB/remote" PAIR_CMD="$(json "$TARGET/debug/marspot-remote" pair --dir "$SB/remote" --relay "127.0.0.1:$RELAY_PORT")" \
node "$WEB/test/drive.mjs" "$CHROME" "http://127.0.0.1:$PORT/" "$PAIRING" 25 90 "$SB/profile" >"$SB/dom.tsv" 2>"$SB/drive.err" \
  || fail "the page did not get through (see drive.err)"
[[ "$(grep -c $'\tpaired$' "$SB/remote/devices.tsv" 2>/dev/null)" == 1 ]] || fail "the page's pairing did not enter one device in the device table"
ok "the page paired through the relay: the studio entered device $(cut -f1 "$SB/remote/devices.tsv" | head -c 8)… in its table"
[[ "$(sed -n 's/^stored\t//p' "$SB/dom.tsv")" == 1 ]] || fail "the page kept the pairing key, or no record of the studio"
ok "the page kept the studio's relay, route and identity, and not the pairing key"

diff "$WEB/test/expected.tsv" <(grep -E '^(pane|msg)	' "$SB/dom.tsv") >"$SB/diff.txt" || { cat "$SB/diff.txt"; fail "the page is not the record"; }
ok "3 panes with their kinds, nesting and final states; 25 messages in order with their final statuses"
pages="$(sed -n 's/^pages\t//p' "$SB/dom.tsv")"
(( ${pages:-0} >= 1 )) || fail "the first snapshot held everything; nothing was paged back"
ok "paged back past the first snapshot ($pages clicks on Earlier messages)"
[[ "$(sed -n 's/^csp\t//p' "$SB/dom.tsv")" == 0 ]] || fail "the page broke its content security policy"
[[ "$(sed -n 's/^pinned\t//p' "$SB/dom.tsv")" == 1 ]] || fail "the page could reach an origin other than the relay's"
ok "no CSP violation, nothing thrown, no hidden record text on the page; an origin other than the relay's is refused"
[[ -s "$SB/capture.bin" ]] || fail "the relay captured nothing"
for mark in "Please fix the parser" "Looking at it." /work/demo SYSPROMPT_MARK THINK_MARK; do
  ! grep -qaF "$mark" "$SB/capture.bin" || fail "the relay saw \"$mark\""
done
ok "the relay forwarded $(wc -c < "$SB/capture.bin" | tr -d ' ') bytes and none of the conversation was readable in them"
[[ "$(sed -n 's/^reconnected\t//p' "$SB/dom.tsv")" == 1 ]] || fail "the page did not reconnect and reopen the conversation"
ok "the page reconnected as the paired device and reopened the selected conversation at the latest message"
[[ "$(sed -n 's/^repaired\t//p' "$SB/dom.tsv")" == 1 ]] || fail "the page did not pair again with a fresh string"
ok "a pasted string paired the device the studio had forgotten, and the device the page had lost its record of; a refusal under another key said why, kept no new record and spent the string; a fresh string after it paired"
echo "PASS"
