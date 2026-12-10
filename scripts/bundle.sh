#!/usr/bin/env bash
# Builds a release binary and wraps it in target/bundle/ac-bar.app (menu bar only:
# LSUIElement). Usage: scripts/bundle.sh
#
# Env:
#   TARGETS="aarch64-apple-darwin x86_64-apple-darwin"
#       Build these Rust targets and `lipo` them into one universal binary. Unset: host only
#       (plain `cargo build --release`). Missing targets fail with a clear message; this script
#       never installs toolchains (CI installs both targets).
#   CODESIGN_IDENTITY="Developer ID Application: Name (TEAMID)"
#       Sign with this identity, hardened runtime and a secure timestamp (needed for
#       notarization). Unset: ad-hoc signature. No entitlements are needed (see docs/RELEASING.md).
#
# Keychain note: an ad-hoc signature changes with every build, so after a rebuild macOS
# may ask again whether ac-bar can use its Keychain items. Click "Always Allow".
set -euo pipefail
cd "$(dirname "$0")/.."

VERSION=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n 1)
BUNDLE_ID="dev.ac-bar.app"
APP=target/bundle/ac-bar.app

# English Local Network text (xml-escaped) as the base value; .lproj files localize it.
LOCAL_NET=$(/usr/bin/python3 -c 'import json,sys,html; print(html.escape(json.load(open("locales/en.json", encoding="utf-8"))["plist.local_network"]))')

rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"

if [ -z "${TARGETS:-}" ]; then
  cargo build --release --locked
  cp target/release/ac-bar "$APP/Contents/MacOS/ac-bar"
else
  if command -v rustup >/dev/null; then
    installed=$(rustup target list --installed)
    for t in $TARGETS; do
      if ! grep -qx "$t" <<<"$installed"; then
        echo "error: Rust target '$t' is not installed. Run: rustup target add $t" >&2
        echo "       (or build only the installed ones, e.g. TARGETS=$(uname -m | sed 's/arm64/aarch64/')-apple-darwin)" >&2
        exit 1
      fi
    done
  fi
  bins=()
  for t in $TARGETS; do
    cargo build --release --locked --target "$t"
    bins+=("target/$t/release/ac-bar")
  done
  lipo -create -output "$APP/Contents/MacOS/ac-bar" "${bins[@]}"
  lipo -info "$APP/Contents/MacOS/ac-bar"
fi
cp assets/AppIcon.icns "$APP/Contents/Resources/AppIcon.icns"

cat > "$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleExecutable</key><string>ac-bar</string>
  <key>CFBundleIconFile</key><string>AppIcon</string>
  <key>CFBundleIdentifier</key><string>${BUNDLE_ID}</string>
  <key>CFBundleName</key><string>ac-bar</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>${VERSION}</string>
  <key>CFBundleVersion</key><string>${VERSION}</string>
  <key>CFBundleInfoDictionaryVersion</key><string>6.0</string>
  <key>CFBundleDevelopmentRegion</key><string>en</string>
  <key>CFBundleLocalizations</key><array><string>en</string><string>pt-BR</string></array>
  <key>LSMinimumSystemVersion</key><string>13.0</string>
  <key>LSUIElement</key><true/>
  <key>NSHighResolutionCapable</key><true/>
  <key>NSLocalNetworkUsageDescription</key><string>${LOCAL_NET}</string>
</dict>
</plist>
PLIST

# The Local Network prompt text, per locale, from the same locale files as the app.
for tag in en pt-BR; do
  mkdir -p "$APP/Contents/Resources/${tag}.lproj"
  /usr/bin/python3 - "locales/${tag}.json" "$APP/Contents/Resources/${tag}.lproj/InfoPlist.strings" <<'PY'
import json, sys
text = json.load(open(sys.argv[1], encoding="utf-8"))["plist.local_network"]
quoted = text.replace("\\", "\\\\").replace('"', '\\"')
open(sys.argv[2], "w", encoding="utf-8").write('"NSLocalNetworkUsageDescription" = "%s";\n' % quoted)
PY
done

plutil -lint "$APP/Contents/Info.plist" >/dev/null
if [ -n "${CODESIGN_IDENTITY:-}" ]; then
  codesign --force --options runtime --timestamp --sign "$CODESIGN_IDENTITY" "$APP"
else
  codesign --force --sign - --timestamp=none "$APP"
fi
codesign --verify --strict --deep "$APP"
echo "$APP (version $VERSION)"
