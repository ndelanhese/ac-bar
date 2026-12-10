#!/usr/bin/env bash
# Builds ac-bar.app with scripts/bundle.sh (universal by default) and packs it into a
# drag-to-Applications disk image plus a SHA-256 file:
#   target/dmg/ac-bar-<version>-macos-<universal|arm64|x86_64>.dmg(.sha256)
# Usage: scripts/make-dmg.sh
#
# Env (optional):
#   TARGETS             Rust targets (default: aarch64-apple-darwin x86_64-apple-darwin).
#                       A single target gives an arm64 or x86_64 image, never named universal.
#   CODESIGN_IDENTITY   Optional, local only: a Developer ID Application identity already in your
#                       keychain (a name, not a secret). Signs the app (hardened runtime) and the
#                       DMG. Unset (the default, and what releases use): ad-hoc signature.
#                       Notarization is a manual step afterwards, see docs/RELEASING.md.
#
# Layout: the volume holds ac-bar.app and an "Applications" symlink, nothing else. No background
# image or Finder window styling: that needs a .DS_Store written by Finder through AppleScript
# (flaky on headless CI runners) or a binary blob committed to the repo (.DS_Store files are on the
# never-commit list), and Finder's default icon view of two items already reads as "drag left to
# right". The build is reproducible on any Mac with Xcode command line tools.
set -euo pipefail
cd "$(dirname "$0")/.."

export TARGETS="${TARGETS:-aarch64-apple-darwin x86_64-apple-darwin}"
VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n 1)

scripts/bundle.sh
APP=target/bundle/ac-bar.app

case " $TARGETS " in
  *aarch64-apple-darwin*x86_64-apple-darwin* | *x86_64-apple-darwin*aarch64-apple-darwin*) ARCH=universal ;;
  " aarch64-apple-darwin ") ARCH=arm64 ;;
  " x86_64-apple-darwin ") ARCH=x86_64 ;;
  *) echo "error: unsupported TARGETS: $TARGETS" >&2; exit 1 ;;
esac
NAME="ac-bar-${VERSION}-macos-${ARCH}"
OUT=target/dmg
STAGE="$OUT/stage"
DMG="$OUT/$NAME.dmg"

rm -rf "$STAGE" "$DMG" "$DMG.sha256"
mkdir -p "$STAGE"
ditto "$APP" "$STAGE/ac-bar.app"
ln -s /Applications "$STAGE/Applications"
hdiutil create -volname "ac-bar $VERSION" -srcfolder "$STAGE" -fs HFS+ \
  -format UDZO -imagekey zlib-level=9 -ov "$DMG" >/dev/null
rm -rf "$STAGE"

if [ -n "${CODESIGN_IDENTITY:-}" ]; then
  codesign --force --timestamp --sign "$CODESIGN_IDENTITY" "$DMG"
fi

hdiutil verify "$DMG" >/dev/null
(cd "$OUT" && shasum -a 256 "$NAME.dmg" >"$NAME.dmg.sha256")
echo "$DMG"
cat "$DMG.sha256"
