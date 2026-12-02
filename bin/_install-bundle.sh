#!/usr/bin/env bash
#
# Writing the app bundle's binaries, plist and signature.
#
# Sourced by install-local.sh, which sets ROOT, TARGET, APP, MACOS,
# PLIST, SIGN_ID and STATE_ROOT and defines sup_log; same_build comes
# from _install-current.sh.

# Info.plist is sealed by the signature of the executable beside it, so
# rewriting it without re-signing leaves the bundle unverifiable and
# macOS kills anything launched from it.  Measured the hard way,
# 2026-09-30.  It is written only together with the binaries, and
# re-signed with them.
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

# put SRC DST: write DST as a new file beside it and rename it over the
# old one.  A process running the old file keeps its own inode: the
# kernel pages it in from that vnode and checks it against the
# signature it was started with, so replacing the name never touches
# it.  Overwriting the file in place (same inode) is what gets a
# running process killed, and so is a moment with no file at the name
# when the app is started just then.
put() {
  local tmp
  tmp="$(dirname "$2")/.${2##*/}.new"
  install -m 0755 "$1" "$tmp" || return 1
  xattr -c "$tmp" 2>/dev/null || true   # clear ALL provenance/quarantine
  mv -f "$tmp" "$2" || { rm -f "${tmp:?}"; return 1; }
}

# install_bundle_binaries: write the bundle's binaries that are another
# build than this one, then its plist and signature.  Whether a process
# runs one does not matter: the bundle's shell is what the next start
# runs, a restart included, and a shell left behind there is the one
# whose updater once took the app back to an older release.  A binary
# of this build is left alone, so a running image's file is replaced
# only when it really is another build (same_build is in
# _install-current.sh).
install_bundle_binaries() {
  local b wrote=0
  for b in marspot-shell marspot-core marspot-session; do
    same_build "$MACOS/$b" "$TARGET/$b" && continue
    put "$TARGET/$b" "$MACOS/$b" || return 1
    echo "    $b: written into the bundle"
    wrote=1
  done
  if [[ -x "$TARGET/marspot-remote" ]] && ! same_build "$MACOS/marspot-remote" "$TARGET/marspot-remote"; then
    put "$TARGET/marspot-remote" "$MACOS/marspot-remote" || return 1
    wrote=1
  fi
  if ! plist_is_current; then
    echo "==> refreshing Info.plist"
    "$ROOT/bin/build-app-bundle.sh" --scaffold-only --out "$APP" >/dev/null
    wrote=1
  fi
  (( wrote )) || return 0
  # Sign the BUNDLE, not the files in it.  Signing each binary on its
  # own leaves no `Contents/_CodeSignature`, and a bundle without one
  # fails verification the moment anything it should have sealed — the
  # plist above, for instance — changes underneath (a cold launch died
  # with nothing but a SIGKILL on 2026-09-30).  codesign writes each
  # file it signs anew and renames it into place, so it does not touch
  # a running image either.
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
    echo "       ↳ the running app is unaffected (it keeps the image it started"
    echo "         from), but a cold launch would be killed.  Install again to re-sign it."
    sup_log "INSTALL_BUNDLE_UNVERIFIED" "$why"
  fi
  /System/Library/Frameworks/CoreServices.framework/Versions/A/Frameworks/LaunchServices.framework/Versions/A/Support/lsregister \
    -f "$APP" >/dev/null 2>&1 || true
}

# An install before this one may have left a lander armed: a script
# and a LaunchAgent that wrote the bundle on the next full quit, from
# when the bundle's shell was never written while it ran.  Whatever it
# staged is older than what this install wrote.
disarm_lander() {
  local dir="${STATE_ROOT:?}/pending-bundle" plist="$HOME/Library/LaunchAgents/com.marspot.land-bundle.plist"
  [[ -e "$dir" || -e "$plist" ]] || return 0
  echo "==> disarming a lander an earlier install armed (the bundle is written directly now)"
  launchctl bootout "gui/$(id -u)/com.marspot.land-bundle" >/dev/null 2>&1 || true
  rm -f "${plist:?}"
  rm -rf "${dir:?}"
}
