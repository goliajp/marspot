#!/bin/bash
# bin/_lsregister.sh — the LaunchServices registrations of the bundles our
# runs copy or build under /tmp.  Sourced for LSREGISTER and the functions,
# or run on the host:
#
#   bin/_lsregister.sh list PREFIX...   the registered bundles under the prefixes
#   bin/_lsregister.sh drop PREFIX...   unregister them, then list what is left
#
# A bundle that was launched, or only copied where Finder or the Dock saw
# it, stays registered after its directory is deleted, and nothing ever
# removes the record: every run that does not unregister its copies leaves
# one more.  A prefix is a path prefix (/tmp/msp-e2e-12-3 covers
# /tmp/msp-e2e-12-3-lander/X.app, not /tmp/msp-e2e-12-30); /tmp and
# /private/tmp are one.  `drop`
# unregisters every .app found on disk under the prefixes, then every
# path the database still lists under them, those already deleted too
# (`lsregister -u` takes a path that is gone only as the database spells
# it, /private/tmp/...: the /tmp spelling fails with -10814 and the
# record stays, seen on macOS 27).  Both print one path per
# line; exit 0 none, 1 some, 2 the database could not be read.
# E2E_LSREG_DUMP names a file read in place of the database, and an
# unregistered path is then taken out of it and written to FILE.u (tests).

LSREGISTER=/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister

# every registered bundle's path, one per line; the Bundle table alone is
# half of a full dump and has every app
ls_dump() {
  if [[ -n ${E2E_LSREG_DUMP:-} ]]; then
    sed -n 's/^path: *\(.*\) (0x[0-9a-fA-F]*)$/\1/p' "$E2E_LSREG_DUMP"
    return
  fi
  "$LSREGISTER" -dump Bundle 2>/dev/null | sed -n 's/^path: *\(.*\) (0x[0-9a-fA-F]*)$/\1/p'
}

ls_u() {
  if [[ -n ${E2E_LSREG_DUMP:-} ]]; then
    echo "$1" >>"$E2E_LSREG_DUMP.u"
    grep -vF " $1 (0x" "$E2E_LSREG_DUMP" >"$E2E_LSREG_DUMP.tmp"
    mv "$E2E_LSREG_DUMP.tmp" "$E2E_LSREG_DUMP"
    return
  fi
  "$LSREGISTER" -u "$1" >/dev/null 2>&1
}

# of the paths on stdin, those under one of the prefixes: a prefix that
# does not end in - / or . ends where the path does or at one of those
# (/tmp/msp-e2e-7-3 covers -7-3-lander, not -7-30)
ls_under() {
  awk 'BEGIN { for (i = 1; i < ARGC; i++) { p[i] = ARGV[i]; sub(/^\/private\//, "/", p[i]) }; n = ARGC - 1; ARGC = 1 }
    { q = $0; sub(/^\/private\//, "/", q)
      for (i = 1; i <= n; i++) {
        if (index(q, p[i]) != 1) continue
        c = substr(q, length(p[i]) + 1, 1)
        if (p[i] ~ /[-\/.]$/ || c == "" || c ~ /[-\/.]/) { print; next } } }' "$@"
}

# PATH is under PREFIX, as ls_under has it
ls_is_under() { printf '%s\n' "$1" | ls_under "$2" | grep -q .; }

ls_registered() {
  local all hits
  all="$(ls_dump)"
  # a machine with a desktop has hundreds; none is a database not read
  [[ -n $all ]] || { echo "lsregister: no bundle in the database (not read)" >&2; return 2; }
  hits="$(printf '%s\n' "$all" | ls_under "$@")"
  [[ -n $hits ]] || return 0
  printf '%s\n' "$hits"
  return 1
}

ls_drop() {
  local p d app
  for p in "$@"; do
    for d in "$p"*; do
      [[ -d $d ]] && ls_is_under "$d" "$p" || continue
      while IFS= read -r -d '' app; do
        ls_u "$app"
      done < <(find "$d" -name '*.app' -type d -prune -print0 2>/dev/null)
    done
  done
  while IFS= read -r app; do
    [[ -z $app ]] || ls_u "$app"
  done < <(ls_registered "$@" 2>/dev/null)
  ls_registered "$@"
}

if [[ ${BASH_SOURCE[0]} == "$0" ]]; then
  set -uo pipefail
  cmd=${1:-}
  shift || true
  (($# > 0)) || { echo "usage: $0 list|drop PREFIX..." >&2; exit 2; }
  case $cmd in
    list) ls_registered "$@" ;;
    drop) ls_drop "$@" ;;
    *) echo "usage: $0 list|drop PREFIX..." >&2; exit 2 ;;
  esac
fi
