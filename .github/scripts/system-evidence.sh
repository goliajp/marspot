#!/usr/bin/env bash
# What the kernel, code signing and the memory pressure killer recorded
# while the tests ran, into $RUNNER_TEMP/system-evidence; the window starts
# at $RUNNER_TEMP/test-started (local time) when the test step wrote it.
# Bounded in time and size, no sudo, and every command may fail.
out="$RUNNER_TEMP/system-evidence"
mkdir -p "$out"
cap=20000000
bounded() { perl -e 'alarm shift; exec @ARGV' "$@"; }
start=$(cat "$RUNNER_TEMP/test-started" 2>/dev/null || true)
window=(--last 30m)
if [ -n "$start" ]; then window=(--start "$start"); fi
bounded 240 log show "${window[@]}" --style compact --predicate \
  'process == "kernel" OR sender == "AppleMobileFileIntegrity" OR eventMessage CONTAINS "marspot-session" OR eventMessage CONTAINS[c] "memorystatus" OR eventMessage CONTAINS[c] "jetsam"' \
  2>&1 | head -c 200000000 > "$RUNNER_TEMP/log-show.txt" || true
grep -iE 'marspot-session|memorystatus|jetsam|CODE SIGNING|AMFI|killed|cs_invalid' "$RUNNER_TEMP/log-show.txt" \
  | head -c "$cap" > "$out/log-show-matches.txt" || true
head -c 50000000 "$RUNNER_TEMP/log-show.txt" | gzip -c > "$out/log-show.txt.gz" || true
bounded 60 log show --last 2m --style compact --predicate \
  'process == "kernel" OR sender == "AppleMobileFileIntegrity" OR eventMessage CONTAINS "marspot-session"' \
  2>&1 | head -c "$cap" > "$out/log-show-last-2m.txt" || true
# crash and jetsam reports written since the tests began
for d in "$HOME/Library/Logs/DiagnosticReports" /Library/Logs/DiagnosticReports; do
  find "$d" -maxdepth 1 -type f \( -name 'marspot*' -o -name 'JetsamEvent*' -o -name '*.ips' \) \
    -newer "$RUNNER_TEMP/test-started" -size -2048k 2>/dev/null | head -n 20 \
    | while IFS= read -r f; do cp "$f" "$out/" 2>/dev/null || true; done || true
done
{ vm_stat; sysctl vm.swapusage kern.memorystatus_level hw.memsize; memory_pressure -Q; } \
  > "$out/memory.txt" 2>&1 || true
# a sandbox a killed test could not remove still has its log
find -H /tmp -maxdepth 3 -path '/tmp/mspt-*/logs/*' -type f 2>/dev/null | head -n 20 \
  | while IFS= read -r f; do
      d="$out/sandboxes/$(echo "$f" | cut -d/ -f3)"
      mkdir -p "$d" && tail -c 1000000 "$f" > "$d/$(basename "$f")" || true
    done || true
du -sh "$out" || true
