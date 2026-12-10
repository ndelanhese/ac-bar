#!/usr/bin/env bash
# Builds a release binary and wraps it in target/bundle/ac-bar.app (menu bar only:
# LSUIElement), ad-hoc signed. Usage: scripts/bundle.sh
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

cargo build --release

rm -rf "$APP"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources"
cp target/release/ac-bar "$APP/Contents/MacOS/ac-bar"

cat > "$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleExecutable</key><string>ac-bar</string>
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
codesign --force --sign - --timestamp=none "$APP"
codesign --verify --strict "$APP"
echo "$APP (version $VERSION)"
