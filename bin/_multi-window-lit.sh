# shellcheck shell=bash
# bin/_multi-window-lit.sh — what bin/test-multi-window.sh reads back
# from its log: which windows showed their panes' output, in which
# surface, and whether that surface is painted rather than black.
# Sourced with ROOT, APPLOG and fail set.

LIT_SUMMARY=()

wait_for() { # tag, seconds
  local tag="$1" secs="$2" i
  for (( i = 0; i < secs * 10; i++ )); do
    grep -q "$tag" "$APPLOG" 2>/dev/null && return 0
    sleep 0.1
  done
  return 1
}

# window id → surface of its first full frame since line `mark`
contents_since() {
  tail -n "+$(($1 + 1))" "$APPLOG" | grep -a $'\tWINDOW_FIRST_CONTENT\t' \
    | sed -n 's/.*window_id=\([0-9]*\).*surface_id=\([0-9]*\).*/\1 \2/p' | sort -u -k1,1n
}

# `want` windows have shown full content since line `mark`, each in a
# surface of its own, and each surface is painted
lit_since() { # mark, phase, want
  local mark="$1" phase="$2" want="$3" rows n distinct ids lit
  for _ in $(seq 1 300); do
    rows=$(contents_since "$mark")
    n=$(printf '%s\n' "$rows" | grep -c '^[0-9]')
    (( n >= want )) && break
    sleep 0.1
  done
  (( n >= want )) || fail "$phase: only $n of $want windows showed their panes' output: ${rows//$'\n'/, }"
  distinct=$(printf '%s\n' "$rows" | awk '{ print $2 }' | sort -u | grep -c .)
  (( distinct == n )) || fail "$phase: windows share a surface: ${rows//$'\n'/, }"
  ids=$(printf '%s\n' "$rows" | awk '{ print $2 }' | tr '\n' ' ')
  # shellcheck disable=SC2086
  lit=$(python3 "$ROOT/bin/_surface-lit.py" $ids) || fail "$phase: a window is black: ${lit//$'\n'/, }"
  echo "$lit" | sed 's/^/    /'
  LIT_SUMMARY+=("$phase: $(printf '%s\n' "$rows" | awk '{ printf "w%s=s%s ", $1, $2 }')| $(echo "$lit" | sed 's/^surface //; s/ colours=[0-9]*//' | tr '\n' ' ')")
}

# whether line `tag` appears after line `mark`; counted rather than
# `grep -q`, which under pipefail fails the pipe it stops reading early
seen_since() { # mark, tag
  (( $(tail -n "+$(($1 + 1))" "$APPLOG" | grep -ac "$2") > 0 ))
}

reannounced_since() { # mark → sorted window ids
  tail -n "+$(($1 + 1))" "$APPLOG" | grep -a $'\tWINDOW_REANNOUNCED\t' \
    | grep -o 'window_id=[0-9]*' | sort -u | tr '\n' ' '
}
