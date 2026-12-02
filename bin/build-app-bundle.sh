#!/usr/bin/env bash
# bin/build-app-bundle.sh — assemble Marspot.app from built binaries.
#
# One builder, two callers: the local install path and the release
# workflow.  They used to disagree, which is how the installed app came
# to report version 0.2.0 for months — the plist was written once, on
# first install, and never touched again.
#
# Assembly only.  Signing and notarisation are the caller's business,
# because a local install wants whatever identity is in the keychain
# and a release wants a Developer ID plus a notarisation round trip.
#
# Usage:
#   bin/build-app-bundle.sh --bin-dir target/release --out /tmp/Marspot.app
#   bin/build-app-bundle.sh --out "$HOME/.local/Marspot.app"   # bin-dir defaults
#
# Options:
#   --bin-dir DIR   where marspot-shell / marspot-core / marspot-session /
#                   marspot-peer / marspot-mail are
#   --out PATH      the .app to create or refresh
#   --version V     override the product version (default: read from Cargo.toml)
#   --scaffold-only write the plist and icon but do NOT place binaries
#
# `--scaffold-only` exists for the local install path, which decides
# whether a silent update is needed by comparing the bundle's binaries
# against the freshly built ones.  Placing the new binaries before that
# comparison would make every install look like a no-op.

set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"

BIN_DIR="$ROOT/target/release"
OUT=""
VERSION=""
SCAFFOLD_ONLY=0

while (( $# )); do
  case "$1" in
    --bin-dir) BIN_DIR="$2"; shift 2 ;;
    --out)     OUT="$2"; shift 2 ;;
    --version) VERSION="$2"; shift 2 ;;
    --scaffold-only) SCAFFOLD_ONLY=1; shift ;;
    -h|--help) sed -n '2,23p' "$0" | sed 's/^# \{0,1\}//'; exit 0 ;;
    *) echo "unknown argument: $1" >&2; exit 2 ;;
  esac
done

[[ -n "$OUT" ]] || { echo "--out is required" >&2; exit 2; }

# The product version has one source.  Reading it here rather than
# taking it on faith is what keeps the bundle from drifting from the
# binary inside it.
if [[ -z "$VERSION" ]]; then
  VERSION="$(sed -n '/^\[package\]/,/^\[/p' "$ROOT/Cargo.toml" \
             | sed -n 's/^version = "\(.*\)"/\1/p' | head -1)"
fi
[[ -n "$VERSION" ]] || { echo "could not read the product version from Cargo.toml" >&2; exit 1; }
# which build of that version this is: the number of commits it was
# made from.  Two bundles of one version are told apart by it; a tree
# without its history has only the version to give.
BUILD="$(git -C "$ROOT" rev-list --count HEAD 2>/dev/null || true)"
[[ -n "$BUILD" ]] || BUILD="$VERSION"

# marspot-peer is not a layer of the app: agent sessions run it to
# message each other.  It ships here so a machine that has only the
# app has it, and the shell looks beside itself for it first.
# marspot-mail is the message process the shell starts; an update puts
# a newer one in binaries/current/, which the shell looks in first.
BINARIES=(marspot-shell marspot-core marspot-session marspot-peer marspot-mail)
# the remote clients' process: the shell starts it when remote access
# is on.  Taken when built; sandbox bundles of tests that never switch
# remote access on are assembled without it.
OPTIONAL=(marspot-remote)
if (( SCAFFOLD_ONLY == 0 )); then
  for b in "${BINARIES[@]}"; do
    [[ -f "$BIN_DIR/$b" ]] || { echo "missing $BIN_DIR/$b — build first" >&2; exit 1; }
  done
fi

MACOS="$OUT/Contents/MacOS"
RES="$OUT/Contents/Resources"
PLIST="$OUT/Contents/Info.plist"
mkdir -p "$MACOS" "$RES"

# The usage strings are for the programs run inside: macOS charges a
# child's request for the microphone, another app, or a protected
# folder to the terminal, and without the matching string the request
# is denied without a prompt.
#
# Written in full every time, not patched.  A plist that is created
# once and then only ever amended is how a field goes stale without
# anyone noticing: this one claimed 0.2.0 while the app was on 0.4.0.
cat > "$PLIST" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleName</key><string>Marspot</string>
  <key>CFBundleDisplayName</key><string>Marspot</string>
  <key>CFBundleIdentifier</key><string>com.goliajp.marspot</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleExecutable</key><string>marspot-shell</string>
  <key>CFBundleShortVersionString</key><string>$VERSION</string>
  <key>CFBundleVersion</key><string>$BUILD</string>
  <key>LSMinimumSystemVersion</key><string>15.0</string>
  <key>NSHighResolutionCapable</key><true/>
  <key>CFBundleIconFile</key><string>AppIcon</string>
  <key>CFBundleDevelopmentRegion</key><string>en</string>
  <key>CFBundleLocalizations</key><array><string>en</string><string>ja</string><string>zh-Hans</string></array>
  <key>NSAppleEventsUsageDescription</key><string>A program running in Marspot wants to control another app.</string>
  <key>NSMicrophoneUsageDescription</key><string>A program running in Marspot wants to use the microphone.</string>
  <key>NSCameraUsageDescription</key><string>A program running in Marspot wants to use the camera.</string>
  <key>NSDesktopFolderUsageDescription</key><string>A program running in Marspot wants to read files on your Desktop.</string>
  <key>NSDocumentsFolderUsageDescription</key><string>A program running in Marspot wants to read files in your Documents folder.</string>
  <key>NSDownloadsFolderUsageDescription</key><string>A program running in Marspot wants to read files in your Downloads folder.</string>
  <key>NSRemovableVolumesUsageDescription</key><string>A program running in Marspot wants to read files on a removable volume.</string>
  <key>NSNetworkVolumesUsageDescription</key><string>A program running in Marspot wants to read files on a network volume.</string>
  <key>NSLocalNetworkUsageDescription</key><string>A program running in Marspot wants to reach devices on your local network.</string>
</dict>
</plist>
PLIST

if [[ -f "$ROOT/assets/AppIcon.icns" ]]; then
  cp "$ROOT/assets/AppIcon.icns" "$RES/AppIcon.icns"
fi

# The usage strings again, per language.  Declaring the localizations
# is also what makes the items AppKit provides -- the Window menu's
# own entries, the About panel, permission prompts -- come up in the
# user's language, and what lists the app under Language & Region.
# Replaced whole, so a language dropped from assets/ leaves the bundle.
rm -rf "$RES"/*.lproj
cp -R "$ROOT"/assets/lproj/*.lproj "$RES/"

# `install` rather than `cp`: an in-place overwrite of a binary that is
# about to be exec'd keeps the old inode, and macOS kills the process
# for an invalid signature.  A rename gives it a new one.
if (( SCAFFOLD_ONLY == 0 )); then
  for b in "${BINARIES[@]}"; do
    install -m 0755 "$BIN_DIR/$b" "$MACOS/$b"
  done
  for b in "${OPTIONAL[@]}"; do
    if [[ -f "$BIN_DIR/$b" ]]; then install -m 0755 "$BIN_DIR/$b" "$MACOS/$b"; fi
  done
fi

# macOS caches icons by bundle identifier; touching the root asks
# Finder and the Dock to look again.
touch "$OUT" 2>/dev/null || true

echo "==> $OUT"
if (( SCAFFOLD_ONLY == 1 )); then
  echo "    version $VERSION, scaffold only (binaries left to the caller)"
else
  echo "    version $VERSION, $(ls "$MACOS" | tr '\n' ' ')"
fi
