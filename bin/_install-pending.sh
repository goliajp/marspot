#!/usr/bin/env bash
#
# What an install puts into binaries/pending/ and how it learns whether
# the app took it.  Sourced by install-local.sh, which sets TREE, TARGET
# and SUP_LOG and defines sup_log.

stage() {
  local bin="$1"
  mkdir -p "$TREE/pending"
  cp "$TARGET/$bin" "$TREE/pending/$bin"
  xattr -d com.apple.quarantine "$TREE/pending/$bin" 2>/dev/null || true
  xattr -d com.apple.provenance "$TREE/pending/$bin" 2>/dev/null || true
  echo "    $bin: staged → pending/"
}

# What pending/ holds is promoted by the app's next start, whoever put
# it there (the release updater, an earlier install the app never
# took).  An install stages exactly what it decided, so anything else
# goes first: a leftover there is what moved the app back to an older
# release on a restart (2026-12-02).  The updater's mark (`.origin`)
# and half-written stage (`.part`) go with it: a stage without the mark
# is the owner's and is applied as given, older or not.
clear_pending() {
  local b x
  for b in marspot-shell marspot-core marspot-session marspot-mail marspot-remote marspot-peer; do
    for x in origin part; do
      rm -f "${TREE:?}/pending/${b:?}.$x"
    done
    [[ -f "$TREE/pending/$b" ]] || continue
    rm -f "${TREE:?}/pending/${b:?}"
    echo "    $b: cleared a leftover pending/ stage"
    sup_log "INSTALL_PENDING_CLEARED" "$b: a stage this install did not make"
  done
}

# The log's size now, to read only what is written after a trigger.
log_mark() {
  stat -f %z "$SUP_LOG" 2>/dev/null || echo 0
}

# fail_if_refused MARK: an app that discards a stage empties pending/
# just as one that promotes it does, so an emptied pending/ is not
# proof the install applied.  Any UPDATE_PENDING_REFUSED logged since
# MARK ends the install with an error.  A log rotated since MARK is
# read from its start.
fail_if_refused() {
  local from=$(( $1 + 1 )) refused
  (( $(log_mark) < $1 )) && from=1
  refused=$(tail -c +"$from" "$SUP_LOG" 2>/dev/null | grep -a $'\tUPDATE_PENDING_REFUSED\t' || true)
  [[ -z "$refused" ]] && return 0
  echo "ERROR: the app discarded a stage instead of applying it:" >&2
  echo "$refused" >&2
  sup_log "INSTALL_STAGE_REFUSED" "the app discarded this install's stage; see UPDATE_PENDING_REFUSED"
  exit 1
}
