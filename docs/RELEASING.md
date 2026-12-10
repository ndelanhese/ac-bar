# Releasing

Releases are built by [`.github/workflows/release.yml`](../.github/workflows/release.yml): a
macOS job builds a universal (`arm64` + `x86_64`) `ac-bar.app`, packs it into
`ac-bar-<version>-macos-universal.dmg` with its `.sha256` and uploads them as an artifact; a
separate publish job (no project code runs there) adds a build provenance attestation and
creates the GitHub Release, marked pre-release while the version is below 1.0.0.

The project has **no Apple Developer account**: the DMG is **ad-hoc signed and not
notarized**, and users approve the first launch once in *System Settings > Privacy & Security >
Open Anyway* (README > Install). The workflow uses **no secrets at all**; the build job has a
read-only token, and only the publish job can write (`contents`, `id-token`, `attestations`).

## Cut a release

1. Pick the version (Semantic Versioning), e.g. `0.2.0`.
2. Set `version = "0.2.0"` in `Cargo.toml` and run `cargo check` (updates `Cargo.lock`).
3. In `CHANGELOG.md`, rename `## [Unreleased]` to `## [0.2.0] - YYYY-MM-DD` and add a fresh
   empty `## [Unreleased]` above it. This section becomes the release notes (if it is missing
   or empty, GitHub's generated notes are used).
4. Commit (`chore: release 0.2.0`), open a PR, merge it to `main`.
5. Tag the merge commit and push the tag:

   ```sh
   git switch main && git pull
   git tag -a v0.2.0 -m "ac-bar 0.2.0"
   git push origin v0.2.0
   ```

The workflow fails early if the tag (`v0.2.0`) does not equal `v` + the `Cargo.toml` version.

**Dry run:** *Actions > Release > Run workflow* on any branch builds the DMG and uploads it as a
workflow artifact (`ac-bar-dmg`), without attestation or release.

**Locally:** `scripts/make-dmg.sh` (needs both Rust targets: `rustup target add
aarch64-apple-darwin x86_64-apple-darwin`), or `TARGETS=aarch64-apple-darwin
scripts/make-dmg.sh` for an `arm64`-only image.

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

# 2. Build provenance: built by this repository's release workflow (needs the gh CLI)
gh attestation verify ac-bar-0.2.0-macos-universal.dmg --repo ndelanhese/ac-bar

# 3. Signature of the app (after dragging it to Applications)
codesign -dv --verbose=2 /Applications/ac-bar.app   # Signature=adhoc for releases
codesign --verify --strict --deep /Applications/ac-bar.app
lipo -info /Applications/ac-bar.app/Contents/MacOS/ac-bar   # x86_64 arm64

# 4. Gatekeeper assessment
spctl -a -vv /Applications/ac-bar.app
#   rejected (expected for the ad-hoc release builds; approve once with Open Anyway)
```

## Disk image layout

`ac-bar.app` plus an `Applications` symlink, created with `hdiutil create -format UDZO`. No
background picture or custom Finder window: both need a `.DS_Store` written by Finder through
AppleScript (unreliable on headless CI) or a committed binary `.DS_Store` (on the never-commit
list). Note: on macOS 27, `hdiutil create/attach/detach` print a deprecation warning pointing to
`diskutil image`; they still work, and the GitHub runners use older macOS versions.
