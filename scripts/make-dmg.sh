#!/usr/bin/env bash
# Builds ac-bar.app with scripts/bundle.sh (universal by default) and packs it into a
# drag-to-Applications disk image plus a SHA-256 file:
#   target/dmg/ac-bar-<version>-macos-<universal|arm64|x86_64>.dmg(.sha256)
# Usage: scripts/make-dmg.sh
#
# Env (all optional; without any of them the result is an ad-hoc signed, un-notarized DMG):
#   TARGETS             Rust targets (default: aarch64-apple-darwin x86_64-apple-darwin).
#                       A single target gives an arm64 or x86_64 image, never named universal.
#   CODESIGN_IDENTITY   Developer ID Application identity: signs the app (hardened runtime) and
#                       the DMG. Required for notarization.
#   Notarization, either an App Store Connect API key (preferred in CI):
#     NOTARY_KEY_PATH (.p8 file), NOTARY_KEY_ID, NOTARY_ISSUER_ID
#   or an Apple ID with an app-specific password:
#     NOTARY_APPLE_ID, NOTARY_TEAM_ID, NOTARY_PASSWORD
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

notary=()
if [ -n "${NOTARY_KEY_ID:-}" ]; then
  notary=(--key "${NOTARY_KEY_PATH:?NOTARY_KEY_PATH is required with NOTARY_KEY_ID}"
    --key-id "$NOTARY_KEY_ID" --issuer "${NOTARY_ISSUER_ID:?NOTARY_ISSUER_ID is required with NOTARY_KEY_ID}")
elif [ -n "${NOTARY_APPLE_ID:-}" ]; then
  notary=(--apple-id "$NOTARY_APPLE_ID" --team-id "${NOTARY_TEAM_ID:?NOTARY_TEAM_ID is required}"
    --password "${NOTARY_PASSWORD:?NOTARY_PASSWORD is required}")
fi
if [ ${#notary[@]} -gt 0 ] && [ -z "${CODESIGN_IDENTITY:-}" ]; then
  echo "error: notarization needs a Developer ID signature: set CODESIGN_IDENTITY" >&2
  exit 1
fi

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
if [ ${#notary[@]} -gt 0 ]; then
  # The notary service checks the app inside the image too; the ticket is stapled to the DMG
  # (Gatekeeper looks the app's ticket up online after it is copied out).
  xcrun notarytool submit "$DMG" "${notary[@]}" --wait
  xcrun stapler staple "$DMG"
  xcrun stapler validate "$DMG"
fi

hdiutil verify "$DMG" >/dev/null
(cd "$OUT" && shasum -a 256 "$NAME.dmg" >"$NAME.dmg.sha256")
echo "$DMG"
cat "$DMG.sha256"
