# shellcheck shell=bash
# bin/_release-update-windows.sh — the WINDOWS=N part of
# bin/test-release-update.sh, sourced by its runner-side script
# (bin/_release-update-runner.sh), which defines STATE, LOG, TOOLS, REMOTE,
# WINDOWS, GRID, check and wait_for (and MARK, the log's line count when
# the update was triggered).

# N windows of GRID (COLSxROWS) fresh panes each, side by side
# (shell-state.bin v2, window-state.bin v2: what every release since
# multi-window reads)
seed_windows() {
  python3 - "$STATE" "$WINDOWS" "$GRID" <<'PY'
import struct, sys, pathlib
d, n = pathlib.Path(sys.argv[1]), int(sys.argv[2])
cols, rows = map(int, sys.argv[3].split('x'))
pane = struct.pack('<Q', 0) + struct.pack('<H', 0) + struct.pack('<H', 0)
layout = struct.pack('<IIHH', 0xA5505010, 2, 0, n)
frames = struct.pack('<IIH', 0xA5505011, 2, n)
for i in range(n):
    layout += struct.pack('<HHHH', cols, rows, 0, cols * rows) + pane * (cols * rows)
    frames += struct.pack('<Idddd', 0, 40.0 + i * 620.0, 300.0, 600.0, 400.0)
(d / 'shell-state.bin').write_bytes(layout)
(d / 'window-state.bin').write_bytes(frames)
PY
}

since() { tail -n "+$(( $1 + 1 ))" "$LOG"; }
# window_id<TAB>surface_id of each first-content line after line $1
contents() { since "$1" | grep $'\tWINDOW_FIRST_CONTENT\t' | sed -n 's/.*window_id=\([0-9]*\).*surface_id=\([0-9]*\).*/\1\t\2/p'; }
content_in() { [ "$(contents "$1" | cut -f1 | sort -u | wc -l)" -ge "$WINDOWS" ]; }
# each window once, with the surface of its latest first-content line:
# an earlier one may since have been given up
latest() { contents "$1" | awk -F'\t' '{s[$1] = $2} END {for (w in s) print w "\t" s[w]}' | sort -n; }
# no window listed is no window seen, not a pass
distinct_surfaces() {
  local l
  l="$(latest "$MARK")"
  [ -n "$l" ] && [ "$(cut -f2 <<<"$l" | sort -u | grep -c .)" -eq "$(grep -c . <<<"$l")" ]
}

# lit pixels of one surface, "lit=K/M"; K == 0 is a black buffer
lit() { python3 "$TOOLS/_surface-png.py" --stats "$1" "$REMOTE/surface-$1.png" 2>&1 | tail -1; }
all_lit() {
  local w s out ok=0 n=0
  while IFS=$'\t' read -r w s; do
    n=$((n + 1))
    out=$(lit "$s")
    echo "  window $w surface $s: $out"
    [[ $out =~ lit=([0-9]+)/ ]] && (( BASH_REMATCH[1] > 0 )) || ok=1
  done < <(latest "$MARK")
  ((n > 0)) || { echo "  no window's first content after the update"; return 1; }
  return $ok
}

check_windows() {
  check "every window shows its pane again after the update" wait_for 60 content_in "$MARK"
  sleep 2
  echo "==> windows after the update (first content: window, surface)"
  latest "$MARK" | sed 's/^/  /'
  check "each window on its own surface" distinct_surfaces
  echo "==> window buffers"
  check "no window buffer is black" all_lit
  echo "==> surfaces and windows, as the log tells it after the trigger"
  since "$MARK" | grep -E $'\t(STARTUP|CORE_BOOT|SURFACE_ATTACH[A-Z_]*|WINDOW_[A-Z_]*|shell\\.core\\.spawning)\t' \
    | awk -F'\t' '{print "  " $1 "  " $4 "  " $7 "  " substr($8,1,110)}' | head -40
}
