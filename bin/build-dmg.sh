#!/usr/bin/env bash
# bin/build-dmg.sh — a signed, notarised Marspot disk image, built here.
#
#   bin/build-dmg.sh [out-dir]        # default: build/dist
#
# For handing marspot to a Mac that has none of this machine's setup:
# the image opens without a Gatekeeper warning, and the app is dragged
# into Applications.  The release workflow does the same on a tag; this
# is that path run by hand, with the keychain's Developer ID and the
# notary profile bin/notarize.sh describes.
set -euo pipefail
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
OUT="${1:-$ROOT/build/dist}"
PROFILE="${NOTARY_PROFILE:-marspot}"
IDENTITY="${CODESIGN_IDENTITY:-Developer ID Application: GOLIA K.K. (KF79DRC524)}"

echo "==> building release"
# the simulator would unify marspot-agent's `sim` feature into the app's bins, and the
# relay and its tools grpcx's WebTransport and QUIC into marspot-remote
( cd "$ROOT" && cargo build --release --workspace --exclude marspot-sched-sim --exclude marspot-relay --exclude marspot-relay-tools --bins 2>&1 | tail -2 )

STAGE="$(mktemp -d)"
trap 'rm -rf "$STAGE"' EXIT
"$ROOT/bin/build-app-bundle.sh" --out "$STAGE/Marspot.app"
# a machine with only the app must be able to switch remote access on
[[ -x "$STAGE/Marspot.app/Contents/MacOS/marspot-remote" ]] || { echo "the bundle has no marspot-remote" >&2; exit 1; }
[[ -x "$STAGE/Marspot.app/Contents/MacOS/marspot-mail" ]] || { echo "the bundle has no marspot-mail" >&2; exit 1; }
"$ROOT/bin/notarize.sh" "$STAGE/Marspot.app"

VERSION="$(/usr/libexec/PlistBuddy -c 'Print :CFBundleShortVersionString' "$STAGE/Marspot.app/Contents/Info.plist")"
DMG="$OUT/Marspot-$VERSION.dmg"
mkdir -p "$OUT"
# one version, one disk image: two files of one name that differ are
# how nobody can say which build someone was given
if [[ -e "$DMG" && "${MARSPOT_DMG_REBUILD:-0}" != 1 ]]; then
  echo "$DMG exists: bin/bump-version.sh first (MARSPOT_DMG_REBUILD=1 to replace a build that never left this machine)" >&2
  exit 1
fi
ln -s /Applications "$STAGE/Applications"

echo "==> disk image"
hdiutil create -volname "Marspot $VERSION" -srcfolder "$STAGE" -ov -format UDZO "$DMG" >/dev/null
codesign --force --timestamp --sign "$IDENTITY" "$DMG"
xcrun notarytool submit "$DMG" --keychain-profile "$PROFILE" --wait
xcrun stapler staple "$DMG"

echo "==> checking what Gatekeeper will say"
spctl --assess --type open --context context:primary-signature -v "$DMG"
spctl --assess --type execute -v "$STAGE/Marspot.app"
echo "==> $DMG"
