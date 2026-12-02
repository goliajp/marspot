#!/usr/bin/env bash
#
# Writing the app bundle's binaries, plist and signature.
#
# Sourced by install-local.sh, which sets ROOT, TARGET, APP, MACOS,
# PLIST, STATE_ROOT and SIGN_ID, and defines sup_log.  Run directly, it
# says whether a process runs a given file as its image:
#
#   bin/_install-bundle.sh mapped <file>     # exit 0 when one does

# Info.plist is sealed by the signature of the executable beside it, so
# rewriting it under a bundle whose binaries are pinned (the app is
# running from them) leaves the bundle unverifiable and macOS kills
# anything launched from it.  Measured the hard way, 2026-09-30.  It is
# written only together with the binaries, and re-signed with them.
plist_is_current() {
  local want have
  want="$(sed -n '/^\[package\]/,/^\[/p' "$ROOT/Cargo.toml" \
          | sed -n 's/^version = "\(.*\)"/\1/p' | head -1)"
  have="$(/usr/libexec/PlistBuddy -c 'Print :CFBundleShortVersionString' "$PLIST" 2>/dev/null || echo "")"
  [[ -n "$want" && "$want" == "$have" ]] || return 1
  # The per-language resources are written by the same builder and
  # sealed by the same signature; a change to them alone is a bundle
  # that is not current either.
  local d
  for d in "$ROOT"/assets/lproj/*.lproj; do
    diff -rq "$d" "$APP/Contents/Resources/${d##*/}" >/dev/null 2>&1 || return 1
  done
}

# mapped FILE: whether some process runs FILE as its image right now.
#
# Overwriting a binary while its own process runs from it gets that
# process killed: macOS re-checks the file's CDHash on page-ins and the
# like (shelld died at the moment of a bundle overwrite on 2026-06-16,
# and nine panes went blank).  What matters is the file a process was
# exec'd from, not the name in its argv: a shell that applied a silent
# update runs current/marspot-shell while its argv still names the
# bundle, and judging by the argv kept the bundle's shell from ever
# being written again.  The bundle then started a weeks-old shell after
# a reboot, whose updater pulled in an older release.  `lsof` names the
# vnode, which is the question asked.
#
# lsof exits 1 both when no process has the file open and when it
# failed; only a silent 1 with no process listed is "not in use".  An
# lsof that could not answer counts as in use: skipping a write costs a
# lander, a wrong write kills the app.
mapped() {
  [[ -e "$1" ]] || return 1
  local out err rc=0
  err=$(mktemp)
  out=$(lsof -w -Fp -- "$1" 2>"$err") || rc=$?
  if (( rc == 1 )) && [[ -z "$out" && ! -s "$err" ]]; then
    rm -f "${err:?}"
    return 1
  fi
  (( rc == 0 )) || echo "    lsof could not say whether $1 is in use (exit $rc: $(head -1 "$err")); taking it as in use" >&2
  rm -f "${err:?}"
  return 0
}

# install_bundle_binaries: write the bundle's binaries that no process
# runs from, then its plist and signature if any was written.  Sets
# ARM_LANDER=1 when the bundle's shell is in use and behind this build:
# it lands on the next full quit.  Callable again once the shell that
# pinned it has moved to current/.
install_bundle_binaries() {
  local b wrote=0
  ARM_LANDER=0
  for b in marspot-shell marspot-core marspot-session; do
    if mapped "$MACOS/$b"; then
      echo "    $b: skipped bundle overwrite ($MACOS/$b is in use; cold launch picks up new bin on next exit)"
      sup_log "INSTALL_BUNDLE_SKIP" "$b in use; skipped bundle overwrite to avoid AMFI kill"
      # The test is whether the BUNDLE is behind this build, not whether
      # this install changed L1: an earlier install may have staged the
      # new L1 and armed a lander already (2026-09-17: taking "unchanged"
      # for "current" disarmed the only copy that would have landed).
      if [[ "$b" == marspot-shell ]] && ! "$ROOT/bin/_install-current.sh" same "$MACOS/$b" "$TARGET/$b"; then
        echo "       ↳ bundle L1 is behind this build: arming a one-shot lander for the next full quit."
        ARM_LANDER=1
      fi
    else
      install -m 0755 "$TARGET/$b" "$MACOS/$b"
      xattr -c "$MACOS/$b" 2>/dev/null || true   # clear ALL provenance/quarantine
      wrote=1
    fi
  done
  (( wrote )) || return 0
  if [[ -x "$TARGET/marspot-remote" ]] && ! cmp -s "$TARGET/marspot-remote" "$MACOS/marspot-remote"; then
    if mapped "$MACOS/marspot-remote"; then
      echo "    marspot-remote: skipped bundle overwrite ($MACOS/marspot-remote is in use)"
      sup_log "INSTALL_BUNDLE_SKIP" "marspot-remote in use; skipped bundle overwrite to avoid AMFI kill"
    else
      install -m 0755 "$TARGET/marspot-remote" "$MACOS/marspot-remote"
      xattr -c "$MACOS/marspot-remote" 2>/dev/null || true
    fi
  fi
  if ! plist_is_current; then
    echo "==> refreshing Info.plist"
    "$ROOT/bin/build-app-bundle.sh" --scaffold-only --out "$APP" >/dev/null
  fi
  # Sign the BUNDLE, not the files in it.  Signing each binary on its
  # own leaves no `Contents/_CodeSignature`, and a bundle without one
  # fails verification the moment anything it should have sealed — the
  # plist above, for instance — changes underneath (a cold launch died
  # with nothing but a SIGKILL on 2026-09-30).
  if [[ -n "${SIGN_ID:-}" ]]; then
    codesign --force --sign "$SIGN_ID" --timestamp=none "$APP" >/dev/null 2>&1 || true
  fi
}

# report_bundle: say whether the bundle is launchable, every time.  A
# broken seal is invisible until someone cold-launches the app and it
# dies without a message.
report_bundle() {
  if codesign --verify --verbose=2 "$APP" >/dev/null 2>&1; then
    echo "    bundle signature: ok"
  else
    local why
    why=$(codesign --verify --verbose=2 "$APP" 2>&1 | head -1) || true
    echo "    bundle signature: BROKEN — $why"
    echo "       ↳ the running app is unaffected (it runs from current/), but a"
    echo "         cold launch would be killed.  Quit fully to let the lander repair it."
    sup_log "INSTALL_BUNDLE_UNVERIFIED" "$why"
  fi
  /System/Library/Frameworks/CoreServices.framework/Versions/A/Frameworks/LaunchServices.framework/Versions/A/Support/lsregister \
    -f "$APP" >/dev/null 2>&1 || true
}

disarm_lander() {
  launchctl bootout "gui/$(id -u)/com.marspot.land-bundle" >/dev/null 2>&1 || true
  rm -f "${LANDER_PLIST:?}" "${LANDER_DIR:?}"/marspot-*
}

# land_bundle_after_exec: the bundle's shell was in use when step 4 ran,
# so a lander was armed.  A shell that just applied the staged update
# runs current/marspot-shell, which frees the bundle's file: write it
# now instead of waiting for a full quit that a running app may not see
# for weeks (and a reboot never counts as one).
land_bundle_after_exec() {
  (( ${ARM_LANDER:-0} )) || return 0
  local i
  for i in $(seq 1 20); do
    mapped "$MACOS/marspot-shell" || break
    sleep 0.5
  done
  if mapped "$MACOS/marspot-shell"; then
    echo "    the bundle's shell is still the running image: the lander takes it on the next full quit"
    return 0
  fi
  echo "==> the running shell moved to current/: writing the bundle now"
  install_bundle_binaries
  report_bundle
  if (( ! ARM_LANDER )); then
    disarm_lander
    sup_log "INSTALL_BUNDLE_LANDED" "bundle binaries written after the shell left the bundle image"
  fi
}

if [[ "${BASH_SOURCE[0]}" == "$0" ]]; then
  set -euo pipefail
  [[ "${1:-}" == mapped && $# -eq 2 ]] || { echo "usage: $0 mapped <file>" >&2; exit 2; }
  mapped "$2"
fi
