# Releasing

Releases are built **on the maintainer's Mac** and uploaded by hand to GitHub Releases. There is
no release workflow (GitHub's macOS runners are scarce and a release needs nothing CI adds).
`scripts/make-dmg.sh` builds a universal (`arm64` + `x86_64`) `ac-bar.app` and packs it into
`target/dmg/ac-bar-<version>-macos-universal.dmg` with a `.sha256` file. Releases are marked
pre-release while the version is below 1.0.0.

The project has **no Apple Developer account**: the DMG is **ad-hoc signed and not
notarized**, and users approve the first launch once in *System Settings > Privacy & Security >
Open Anyway* (README > Install).

## Cut a release

1. Pick the version (Semantic Versioning), e.g. `0.2.0`.
2. Set `version = "0.2.0"` in `Cargo.toml` and run `cargo check` (updates `Cargo.lock`).
3. In `CHANGELOG.md`, rename `## [Unreleased]` to `## [0.2.0] - YYYY-MM-DD` and add a fresh
   empty `## [Unreleased]` above it. This section becomes the release notes.
4. Commit (`chore: release 0.2.0`), open a PR, merge it to `main`, then `git switch main && git pull`.
5. Build (needs both Rust targets once: `rustup target add aarch64-apple-darwin
   x86_64-apple-darwin`; or `TARGETS=aarch64-apple-darwin scripts/make-dmg.sh` for an
   `arm64`-only image):

   ```sh
   scripts/make-dmg.sh
   ```

6. Publish the DMG and its checksum:

   ```sh
   gh release create v0.2.0 \
     target/dmg/ac-bar-0.2.0-macos-universal.dmg \
     target/dmg/ac-bar-0.2.0-macos-universal.dmg.sha256 \
     --title "ac-bar 0.2.0" --notes-file <(sed -n '/^## \[0.2.0\]/,/^## \[/p' CHANGELOG.md | sed '$d') \
     --prerelease
   ```

   (Drop `--prerelease` from 1.0.0 on.) `gh release create` also creates the tag `v0.2.0`.

## Optional: Developer ID signing and notarization (not used by releases)

Only relevant if the project ever gets an Apple Developer Program membership. It is kept out of
the release workflow on purpose (no secrets in CI). Locally, with a *Developer ID Application*
certificate in your login keychain:

```sh
CODESIGN_IDENTITY="Developer ID Application: Jane Doe (AB12CD34EF)" scripts/make-dmg.sh
# app: hardened runtime + secure timestamp; DMG signed too. Then notarize and staple by hand:
xcrun notarytool submit target/dmg/ac-bar-<v>-macos-universal.dmg --keychain-profile <profile> --wait
xcrun stapler staple target/dmg/ac-bar-<v>-macos-universal.dmg
shasum -a 256 ... > ...sha256      # the checksum changes after stapling: regenerate it
```

(`xcrun notarytool store-credentials <profile>` saves the Apple ID or API key in the keychain
once.) Bringing this into CI later would mean importing the certificate into a temporary
keychain in a step that runs after the build and receives the secrets only there, never in a
step that runs `cargo`.

**Entitlements: none.** The hardened runtime needs no exception here: WKWebView compiles
JavaScript in Apple's separate WebContent process (no `allow-jit` in our process); networking
needs no entitlement outside the App Sandbox (the app is not sandboxed); Keychain items are
generic passwords in the login keychain (no access groups); no unsigned libraries are loaded
(no `disable-library-validation`); and Local Network access is granted by the user at runtime
from `NSLocalNetworkUsageDescription`, not by an entitlement.

## Verify a download

```sh
# 1. Checksum (compare with the .sha256 file from the same release)
shasum -a 256 ac-bar-0.2.0-macos-universal.dmg
cat ac-bar-0.2.0-macos-universal.dmg.sha256

# 2. Signature of the app (after dragging it to Applications)
codesign -dv --verbose=2 /Applications/ac-bar.app   # Signature=adhoc for releases
codesign --verify --strict --deep /Applications/ac-bar.app
lipo -info /Applications/ac-bar.app/Contents/MacOS/ac-bar   # x86_64 arm64

# 3. Gatekeeper assessment
spctl -a -vv /Applications/ac-bar.app
#   rejected (expected for the ad-hoc release builds; approve once with Open Anyway)
```

## Disk image layout

`ac-bar.app` plus an `Applications` symlink, created with `hdiutil create -format UDZO`. No
background picture or custom Finder window: both need a `.DS_Store` written by Finder through
AppleScript (unreliable) or a committed binary `.DS_Store` (on the never-commit
list). Note: on macOS 27, `hdiutil create/attach/detach` print a deprecation warning pointing to
`diskutil image`; they still work.
