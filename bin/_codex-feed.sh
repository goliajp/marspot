# shellcheck shell=bash
# Sourced by the suites that start Codex helpers.  Do not execute.
#
# A sandbox runs no usage collector, and a stand-in codex has no account
# to read, so the codex usage feed a real machine keeps is written here:
# without one, a helper whose paid credits nobody allowed is refused on
# an account nothing has read.  A row's reading counts for 30 minutes,
# so a suite writes it again before each start.

# codex_feed_fresh NAME...: the feed under $MARSPOT_STATE_DIR with a row
# per account NAME (`Codex`, `Codex 1`), read now, a tenth of its week
# used, its credits not read
codex_feed_fresh() {
  local now at rows="" name
  now=$(date +%s)
  at=$(date -u +%Y-%m-%dT%H:%M:%S+00:00)
  for name in "$@"; do
    rows+="${rows:+,}{\"name\":\"$name\",\"status\":\"allowed\",\"utilization_7d\":0.1,\"reset_7d\":$(( now + 5 * 86400 )),\"collected_at\":\"$at\",\"model_limits\":[],\"credits\":null}"
  done
  mkdir -p "${MARSPOT_STATE_DIR:?}/usage"
  printf '{"generated_at":"%s","accounts":[%s]}\n' "$at" "$rows" > "$MARSPOT_STATE_DIR/usage/codex-usage.json.tmp"
  mv "$MARSPOT_STATE_DIR/usage/codex-usage.json.tmp" "$MARSPOT_STATE_DIR/usage/codex-usage.json"
}
