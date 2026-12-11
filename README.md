# ac-bar

[![CI](https://github.com/ndelanhese/ac-bar/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/ndelanhese/ac-bar/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)
![Platform: macOS 13+](https://img.shields.io/badge/platform-macOS%2013%2B-lightgrey.svg)
![Rust 1.92+](https://img.shields.io/badge/rust-1.92%2B-orange.svg)

A macOS menu bar app, written in Rust, that controls the air conditioners in a home from one
popover: power, temperature, mode and fan speed, two clicks away from any app. It talks to
**Midea** units directly over the local network and to **any AC behind a Tuya infrared
blaster** through the Tuya cloud, keeps every secret in the macOS Keychain, and keeps working
with a corporate VPN connected.

> **Status: alpha.** Built and unit/integration tested; **not yet verified against real
> Midea/Tuya hardware or with a real corporate VPN.** The downloadable `.dmg` is **ad-hoc
> signed and not notarized** by Apple (the project has no Apple Developer account), so the first
> launch needs one extra approval (see [Install](#install)).
> See [Limitations](#limitations) and the [Verification checklist](#verification-checklist).
> Reports from real setups are welcome.

| Light | Dark |
|---|---|
| ![Popover, light](docs/ui-screenshots/light-en-expanded.png) | ![Popover, dark](docs/ui-screenshots/dark-en-expanded.png) |
| ![Setup screen, light](docs/ui-screenshots/setup-remotes-light.png) | ![Setup screen, dark, Portuguese](docs/ui-screenshots/setup-ptbr-dark.png) |

More states (errors, loading, pseudo-locale, empty state, the welcome screens) are in
[`docs/ui-screenshots/`](docs/ui-screenshots/).

## Install

No Terminal needed.

1. Download `ac-bar-<version>-macos-universal.dmg` from the
   [Releases page](https://github.com/ndelanhese/ac-bar/releases) (the newest entry at the top;
   0.x versions are marked *Pre-release*; one file for Apple
   silicon and Intel Macs, macOS 13 or later).
2. Open the `.dmg` and drag **ac-bar** onto the **Applications** folder next to it. Then eject
   the disk image. (Always run it from Applications: "Start at login" does not work from the
   disk image.)
3. Open **ac-bar** from Applications (or with Spotlight).

**First open (builds are not notarized).** macOS blocks the first launch with a message that
Apple could not verify the app.
That is expected for a free, open-source app without a paid Apple Developer account. To allow
it once:

1. Close that message (do not move the app to the Trash).
2. Open *Apple menu > System Settings > Privacy & Security*, scroll down to **Security**.
3. Next to the message about ac-bar, click **Open Anyway** (the button is there for about an
   hour after the blocked attempt), then confirm **Open Anyway** and enter your login password.

These are the steps in Apple's guide
[Open a Mac app from an unknown developer](https://support.apple.com/guide/mac-help/open-a-mac-app-from-an-unidentified-developer-mh40616/mac)
for current macOS (15 Sequoia and later; the right-click > *Open* shortcut no longer bypasses
the check since macOS 15). Apple's page does not say which macOS versions it covers; the wording
was checked in December 2026 on a Mac running macOS 27.2, newer than 15 and 26, and the flow was
not yet tried with a real download, so labels may differ slightly on your version. On macOS 13 and
14, right-click the app in Applications, choose **Open**, then **Open** again. Only do this for
a download you got from this repository's Releases page; you can check it first (see
[Verify a download](docs/RELEASING.md#verify-a-download)).

**The welcome screens.** On the very first launch the popover opens by itself under the
snowflake in the menu bar (ac-bar has no Dock icon) and walks you through:

1. **Welcome**: what the app does. macOS will later ask once whether ac-bar may use its
   Keychain items (where your secrets are kept): choose **Always Allow**.
2. **Start at login**: one click to open ac-bar whenever you log in, or **Not now**. You can
   change it later in Settings; macOS also lists it in *System Settings > General > Login
   Items & Extensions* (called *Login Items* on macOS 13 and 14).
3. **Local network access**: ac-bar talks to a Midea unit directly on your home network, so
   macOS asks for permission: choose **Allow**. (**Ask for access** sends one small discovery
   message to the network, never to your AC, so macOS shows its question; the alert takes the
   focus, so click the snowflake in the menu bar afterwards to come back.) Only infrared (Tuya)
   units? Skip it.
4. **Add your air conditioners**: opens the setup screen ([First-run setup](#first-run-setup)).

You can skip at any step and run it again from Settings > **Run welcome again**.

**Uninstall.**

1. In ac-bar, open Settings and turn off **Start at login** (or remove ac-bar in *System
   Settings > General > Login Items & Extensions*), then choose **Quit** from the menu bar icon's
   right-click menu.
2. Drag `/Applications/ac-bar.app` to the Trash.
3. Delete the settings folder `~/.config/ac-bar/` (`config.toml`, `state.json`, `prefs.json`).
4. In *Keychain Access*, search for `ac-bar` and delete its items (`midea_token`,
   `midea_key`, `tuya_access_id`, `tuya_secret`), or in Terminal:
   `for a in midea_token midea_key tuya_access_id tuya_secret; do security delete-generic-password -s ac-bar -a "$a"; done`
5. Optional: in *System Settings > Privacy & Security > Local Network*, turn ac-bar off (it may
   stay listed after the app is deleted; macOS 27.2 and later also have a remove (-) button).

## Features

- **Midea** (and Midea-made brands) over the local network with the Midea V3 LAN protocol.
  Fully local after a one-time token/key download (one click in setup, no account needed);
  the state you see is read from the unit.
- **Any AC behind a Tuya IR blaster** (a "universal IR remote" paired in the Smart Life app),
  through the Tuya cloud API. IR is one-way, so for these the app shows the last command it sent.
- Power, temperature (debounced, optimistic), mode and fan speed per AC, in a native-feeling
  translucent popover; no Dock icon.
- **Guided in-app setup** with field validation and "Load remotes" for Tuya.
- **Secrets only in the macOS Keychain**; plain settings in `~/.config/ac-bar/config.toml`.
- **VPN-aware networking**: binds Midea traffic to the physical interface, uses the system
  trust store and proxy for the cloud, explains failures, and ships `ac-bar diagnose`.
- English and Brazilian Portuguese, following the system language; light/dark, reduced
  motion, reduced transparency and increased contrast.
- `--demo` mode with three fake ACs: try it without any hardware.

## Requirements

- macOS 13 or later (Apple silicon or Intel).
- Rust 1.92 or later (stable) and the Xcode Command Line Tools: `xcode-select --install`,
  then [rustup](https://rustup.rs).
- For the Midea unit: internet access once, to get the token and key in the setup screen (no
  Midea account needed). The Mac and the AC on the same network.
- For IR-controlled units: a Tuya/Smart Life IR blaster with the AC remotes already added in
  the Smart Life app, a free account on the
  [Tuya Developer Platform](https://platform.tuya.com), and internet access.

## Build from source

```sh
git clone https://github.com/ndelanhese/ac-bar.git && cd ac-bar
cargo run --release            # the real app (reads ~/.config/ac-bar/config.toml)
cargo run -- --demo            # three fake ACs, no hardware, no Keychain, no config file
cargo test                     # Rust tests (no network, no real Keychain)
node --test tests/js/*.test.mjs  # UI logic tests (Node 20+)
```

The app has no Dock icon: look for the snowflake in the menu bar. Click it to open the
popover; `Esc` or a click elsewhere closes it. The Quit item is on the icon's right-click menu.

Debug helpers: `AC_BAR_DEBUG=1` logs IPC and focus events (message kinds only, never values),
`AC_BAR_SHOW_ON_START=1` opens the popover at launch, `AC_BAR_EXIT_AFTER_MS=<n>` quits after
n milliseconds.

## First-run setup

After the welcome screens (or, with no ACs configured, from the popover's **Set up** button or
the settings button in the header) you get the setup screen. The setup screen has three
sections: Midea, Tuya infrared remotes and Rooms. You can fill only the sections you need. Collect the values below first.

Where things are stored: the Midea token and key and the Tuya Access ID and Access Secret go
to the macOS Keychain (service `ac-bar`). Everything else (IP address, device ID, region,
hub and remote IDs, room names) goes to `~/.config/ac-bar/config.toml`, written with `0600`
permissions. The setup screen never shows a saved secret again: a saved field reads "Saved.
Leave blank to keep it."

### 1. Midea: IP address, device ID, token and key

Everything happens in the setup screen; no terminal needed.

**Step 1: Find my air conditioner.** You do not need to look up the **IP address** and
**device ID**: **Find my air conditioner** asks the network which Midea units are there (a short
UDP broadcast, about 3 seconds, the same discovery message msmart-ng uses; no connection to the
unit and no secret involved) and lists what answered. Pick yours and both fields are filled in.
If nothing answers: the Mac and the AC must be on the same Wi-Fi, ac-bar must be allowed in
System Settings > Privacy & Security > Local Network, and a company VPN may hide your home
network (see [Corporate VPN](#corporate-vpn)). **Enter manually** keeps the fields for typing
them yourself. Tip: give the AC a fixed IP address (a DHCP reservation in your router), so the
saved address keeps working.

**Step 2: Get token and key.** Midea's V3 protocol needs a 64-byte **token** and a 32-byte
**key** for the unit. Click **Get token and key**: ac-bar asks Midea's cloud for them (if one
public sign-in is locked, it tries the other regions: at most three sign-ins), using the same
public method as the open-source [msmart-ng](https://github.com/mill1000/midea-msmart)
tool (what `msmart-ng discover` does with no account: the NetHome Plus cloud, signed in with the
public default account msmart-ng publishes for that purpose). **No Midea account or password
is needed**, also if you sign in to the Midea app with Google or Apple. ac-bar sends Midea only
the unit's device ID (and an id derived from it), then checks the keys with your air conditioner (one
short local connection) and says "Token and key obtained. Save to keep them." Click **Save** and
they go to the Keychain. After that, ac-bar talks to the unit only on your network.

The token and key are never shown: until you save, they wait only in ac-bar's memory, for at
most 10 minutes, and are dropped if you close the setup screen.

How does this work? (the same steps are in the app)

1. Click **Get token and key**. No account needed.
2. **Close the Midea app on your phone** while ac-bar checks the keys: the air conditioner
   accepts one local connection at a time.
3. Keep the air conditioner and the Mac **on the same Wi-Fi**.

**More options** (under the button), when the one-click way does not work or you prefer it:

- **Region:** picks which of msmart-ng's public default accounts is tried first: Germany
  (default), United States or South Korea (msmart-ng's `--region DE|US|KR`; msmart-ng itself
  defaults to US, whose shared account Midea often locks after too many sign-ins). If that
  account is locked, refused or its cloud is down, ac-bar tries each other region once, in one
  pass, within the same 13 s; a wrong password or a network error never moves on. If Midea finds
  no keys for your unit, try another region.
- **Use my own Midea account (optional):** your Midea SmartHome (MSmartHome) email and password,
  signed in on Midea's SmartHome cloud. The password is sent only to Midea (over HTTPS, hashed
  as the Midea app does), is never saved or logged, and ac-bar drops it right after use (copies the OS, the web view or
  the HTTP stack may keep in memory are outside its control). This
  needs an account with a password (Google/Apple sign-in accounts have none: use the one-click
  way) and works only for units added to that account.

**Limits and risk.** This relies on Midea's cloud and on public default accounts that Midea could
lock or change at any time; ac-bar would then say so ("refused the public sign-in"), and your own
account or msmart-ng are the way out. The token and key Midea returns may differ from one request
to the next; any pair your unit accepts works (ac-bar checks it before offering to save). Only
the cloud servers msmart-ng's defaults use are supported (not Midea's China server).

If something goes wrong, the message under the button says what to do; the
[Troubleshooting](#troubleshooting) table lists every case.

#### Advanced / fallback: msmart-ng in a terminal

For people who prefer it, or if the in-app way stops working: get the values once with
[msmart-ng](https://github.com/mill1000/midea-msmart) (Python 3.10+), then click **Enter token and
key manually** in the setup screen and paste them.

1. Close the Midea app on your phone (one connection at a time).
2. Install msmart-ng in a virtual environment:

   ```sh
   python3 -m venv ~/msmart && ~/msmart/bin/pip install msmart-ng
   ```

3. Discover the unit and fetch its token and key (no account needed; `--region DE|KR|US`
   picks the default account; `--account you@example.com --password '...'` uses your own
   NetHome Plus account instead):

   ```sh
   ~/msmart/bin/msmart-ng discover 192.168.1.50
   ```

   For a V3 device the output includes `ip`, `id`, `token` and `key`.
4. Optional check that the values work:

   ```sh
   ~/msmart/bin/msmart-ng query 192.168.1.50 --auto
   ```

| Field | From msmart-ng | Format |
|---|---|---|
| IP address | `ip` | IPv4 or IPv6 address |
| Device ID | `id` | a number, e.g. `151732605164864` |
| Token | `token` | 128 hexadecimal characters |
| Key | `key` | 64 hexadecimal characters |

### 2. Tuya: cloud project, data center, hub and remotes

The IR blaster is controlled through Tuya's cloud API. You need a cloud project linked to the
Smart Life account that owns the blaster.

1. Sign in to the [Tuya Developer Platform](https://platform.tuya.com) (free account).
2. **Cloud > Development > Create Cloud Project.** Development method: *Smart Home*. Pick
   the **data center of your Smart Life account**. The data center must match the account's
   region, or the API will not see your devices. Tuya's documentation lists which country
   maps to which data center. The ones the setup screen offers, with their API endpoints
   (from Tuya's [request structure docs](https://developer.tuya.com/en/docs/iot/api-request?id=Ka4a8uuo1j4t4)):

   | Data center | Endpoint |
   |---|---|
   | Western America | `https://openapi.tuyaus.com` (default) |
   | Eastern America | `https://openapi-ueaz.tuyaus.com` |
   | Central Europe | `https://openapi.tuyaeu.com` |
   | Western Europe | `https://openapi-weaz.tuyaeu.com` |
   | China | `https://openapi.tuyacn.com` |
   | India | `https://openapi.tuyain.com` |
   | Singapore | `https://openapi-sg.iotbing.com` |

3. **API services.** When creating the project (or later under *Service API*), make sure the
   project is authorized for **IoT Core**, **Authorization Token Management** and
   **IR Control Hub Open Service** (the infrared API the app uses).
4. **Link your Smart Life account.** In the project, open *Devices > Link App Account > Add
   App Account*. A QR code appears. In the Smart Life app, tap the scan icon (top right of
   *Me* / *Home*) and scan it. Your devices then show up in the project's device list.
5. **Access ID and Access Secret.** On the project's *Overview* tab, under *Authorization
   Key*: these are the two Tuya credentials the setup screen asks for.
6. **Hub device ID.** You do not need to copy it: on the setup screen, **Find my hubs** lists
   the IR blasters of your cloud project (Tuya category `wnykq`) and you tick yours. This uses
   the *Query Devices in Project* API of the **IoT Core** service; if Tuya answers that the API
   is not subscribed or authorized, check step 3. By hand: in *Devices > All Devices*, find the
   IR blaster (often named "IR remote" or "Smart IR") and copy its *Device ID*. With two
   blasters, enter both IDs separated by commas.
7. **Virtual remotes.** Each AC remote you added under the blaster in Smart Life is a
   "virtual remote" with its own ID. You do not need to copy these: in the setup screen,
   **Load remotes** lists them by name, and you tick the ones that are air conditioners.

### 3. Run the setup screen

1. Start the app (`cargo run --release`, or the bundle below) and click **Set up**.
2. **Midea:** click **Find my air conditioner** and pick your unit (or **Enter manually**),
   then click **Get token and key** (or **Enter token and key manually** and paste them). Fields are checked when you leave them
   (e.g. "The token must be exactly 128 characters").
3. **Tuya infrared remotes:** choose the region (data center), paste the Access ID and
   Access Secret, click **Find my hubs** and tick your hub (or type its device ID), then click
   **Load remotes**. Tick each AC remote.
   An authentication error here usually means wrong credentials or a data center that does
   not match the account.
4. **Rooms:** give each AC the name you want in the menu ("Living room", "Bedroom").
5. **Save.** macOS asks whether ac-bar may use the Keychain: click **Always Allow**. The app
   reloads and the popover shows your ACs.

You can come back to the setup screen at any time with the settings button. Secrets left
blank keep their saved value. To remove the Midea AC, clear every Midea field, including its room
name, and save.

The resulting `config.toml` looks like this (no secrets in it):

```toml
[tuya]
base_url = "https://openapi.tuyaus.com"

[[ac]]
id = "midea"
name = "Living room"
kind = "midea"
host = "192.168.1.50"
device_id = 151732605164864

[[ac]]
id = "ir_remote1"
name = "Bedroom"
kind = "tuya_ir"
hub_id = "eb1a2b3c4d5e6f7a8b9c"
remote_id = "remote1"
```

`[tuya] base_url` is optional and defaults to the Western America endpoint.

## Limitations

- **IR has no state readback.** An infrared remote only sends; the AC never reports back.
  For Tuya-controlled units the popover shows the last command ac-bar sent ("Command sent
  3 min ago"). If someone uses the physical remote, the app does not know.
- **Midea allows one local connection at a time.** ac-bar connects, sends, and disconnects
  right away, but if the phone app holds the connection at that moment, the unit shows
  "No response". Close the phone app and try again.
- **Tuya needs the internet.** IR control goes through Tuya's cloud (free quota, enough for
  home use).
- Temperatures are whole degrees Celsius, 16 to 30.

## Adding a language

1. Copy `locales/en.json` to `locales/<tag>.json` (for example `locales/de.json`) and
   translate every value. Keep the keys and the `{placeholders}` as they are.
2. Register the file in `src/i18n.rs` (the list of embedded locales).
3. Add the tag to `scripts/bundle.sh`: the `CFBundleLocalizations` array and the `.lproj`
   loop, so the macOS Local Network prompt is also shown in the new language.
4. Run `cargo test`: it fails if a key is missing, a placeholder differs, or a value is empty.

The app picks the locale from the macOS language order (full tag first, then the language
prefix, then English).

## App bundle and disk image

```sh
scripts/bundle.sh                                    # target/bundle/ac-bar.app, host arch
open target/bundle/ac-bar.app
TARGETS=aarch64-apple-darwin scripts/make-dmg.sh     # target/dmg/ac-bar-<v>-macos-arm64.dmg
scripts/make-dmg.sh                                  # universal (needs both Rust targets)
```

`bundle.sh` builds a release binary and writes `target/bundle/ac-bar.app`: `LSUIElement` (menu
bar only, no Dock icon), the app icon, version from `Cargo.toml`, a Local Network usage
description in English and Portuguese, and an **ad-hoc** code signature (`codesign -s -`).
`make-dmg.sh` builds it for both architectures (`lipo`), then a drag-to-Applications disk
image and its `.sha256`. Releases are cut by tagging; see [docs/RELEASING.md](docs/RELEASING.md)
(also how to verify a download). "Start at login" works once the app is in
`/Applications` (or `~/Applications`); from `cargo run` it reports that it needs the app bundle.

**Keychain caveat:** an ad-hoc signature changes with every build. After a rebuild macOS may
ask again whether ac-bar can use its Keychain items. Click **Always Allow**. (If you click
Deny, the popover shows "Setup needed" and the setup screen explains how to fix it. ac-bar
never retries on its own: reading at launch stops at the first denied item, and after that
each **Save** or **Load remotes** may ask once per Keychain item it needs.)

## Troubleshooting

| Symptom | Likely cause | What to do |
|---|---|---|
| A Keychain prompt appears after every rebuild | Ad-hoc signature changed | Click **Always Allow**. Expected for local builds. |
| "Setup needed" on every AC, or a Keychain message in the setup screen | Keychain access was denied, or the login keychain is locked | Open Settings again and click **Save**, leaving the secret fields blank to keep the stored values (they show "Unknown"); click **Always Allow** when asked. If no prompt shows, unlock the login keychain, or open *Keychain Access*, search for `ac-bar`, delete the items, and save again with the token, key and Tuya credentials typed in. |
| Midea shows "No response" | The phone app holds the only connection; wrong IP; the unit is off the network | Close the Midea app, check the IP (DHCP reservation), run `msmart-ng query <ip> --auto`. |
| Midea shows "No response" only from the `.app` | macOS Local Network privacy | *System Settings > Privacy & Security > Local Network*: enable ac-bar. |
| Midea "credentials were rejected" | The token and key belong to another unit (a truncated or mistyped one is refused when you click **Save**), so the handshake fails | Pick the unit again with **Find my air conditioner**, click **Get token and key** and save. Fallback: re-run `msmart-ng discover <ip>` and paste the token (128 chars) and key (64 chars). |
| Get token and key: "refused the public sign-in" | Midea locked or changed msmart-ng's public default account in every region ac-bar tried | Use your own account under **More options**, or the msmart-ng fallback. |
| Get token and key: "had no keys for this air conditioner" | The cloud of that region does not know the unit, or the device ID is another unit's | Try another region under **More options**; run **Find my air conditioner** again. |
| Get token and key (own account): "the password is wrong" | Not the Midea SmartHome password, or the account signs in with Apple/Google and has no password | Leave both account fields blank (no account is needed), or use the app's password. |
| Get token and key (own account): "Midea doesn't know this email" | Typo, or an account of another Midea app or server | Check the email, or leave both fields blank. |
| Get token and key (own account): "isn't in this Midea account" | The AC was added with another account, or only shared with you | Leave the account fields blank, or sign in with the account that added it. |
| Get token and key: "paused sign-ins" | Too many tries; Midea pauses sign-ins for a while (with no account, ac-bar already tried the other regions) | Wait a few minutes and try again, or use msmart-ng in a terminal or your own account under **More options**. After a wrong password or a pause, the button waits 30 s before your own account can be tried again. |
| Get token and key (own account): "only takes passwords made of letters, numbers and symbols found on a US keyboard" | The password has accents or other non-ASCII characters; Midea's sign-in (as msmart-ng implements it) only takes ASCII | Leave both account fields blank (no account is needed), or change the password in the Midea app. |
| Get token and key (own account): "password is too long" | More than 256 characters | Use the no-account way, or a shorter password. |
| Get token and key: "isn't answering" / "unexpected answer" / "refused the request" | The Midea cloud is down or changed | Try again later, or use **Enter token and key manually** with msmart-ng. |
| Get token and key: "couldn't check them with your air conditioner" | The phone app holds the unit's only connection, the IP changed, or a VPN drops local traffic | Close the Midea app on the phone, run **Find my air conditioner** again, try with the VPN disconnected. |
| Get token and key: "didn't accept the keys" | The device ID is not this unit's | Run **Find my air conditioner** again and pick the right unit. |
| Get token and key: network hint (DNS, proxy, certificate) | No internet, or a company proxy/VPN blocks the Midea cloud | Check the connection; the hint under the message says which part failed. |
| Save: "no longer waiting to be saved" | More than 10 minutes passed, the setup screen was closed, or the unit changed | Click **Get token and key** again, then **Save**. |
| Tuya "credentials were rejected" | Wrong Access ID/Secret, or the project lost API authorization | Copy both again from the project's Overview; check the API services in step 2.3. |
| Load remotes returns nothing or an error, and the credentials are right | **Region mismatch**: the project data center or the region chosen in setup differs from the Smart Life account's | Choose the account's data center in the setup screen; in the Tuya project, link the app account in that same data center. |
| Find my air conditioner finds nothing | The Mac is on another network (guest Wi-Fi, Ethernet on another subnet), Local Network access is denied, a VPN or firewall drops broadcasts, or the unit is off | Join the AC's Wi-Fi, allow ac-bar in System Settings > Privacy & Security > Local Network, try with the VPN disconnected. `cargo run --example discover` runs the same scan from a terminal. Or use **Enter manually**. |
| Find my hubs finds nothing or "can't use this API" | The Smart Life account is not linked to the cloud project, the data center does not match, or IoT Core is not subscribed | Link the app account (step 2.4), check the region, subscribe IoT Core; or type the hub ID. |
| Load remotes finds no remotes | The AC remotes were not added under the blaster in Smart Life, or the hub ID is wrong | Add the remotes in Smart Life first; copy the blaster's Device ID again. |
| Tuya error with "your Mac's date and time look wrong" | The Mac's clock is off, so the Tuya cloud rejects the request time (Tuya error 1013) | Turn on *System Settings > General > Date & Time > Set time and date automatically*. |
| Tuya commands fail but the app was working | Internet down, or the Tuya trial/API subscription expired | Check the connection; renew the free IoT Core trial in the Tuya console. |
| "The settings file could not be read" | `config.toml` was edited by hand and is invalid | Fix it, or save from the setup screen (it replaces the file). |

## Corporate VPN

ac-bar is meant to keep working with a company VPN connected. A VPN can break the two paths in
different ways, and the app handles each one:

- **Midea (local network).** Before each connection the app looks for the physical interface
  (Wi-Fi or Ethernet, never a `utun`/`ipsec`/`ppp` tunnel) whose subnet contains the unit's IP and
  binds the socket to it (macOS `IP_BOUND_IF`). This beats a VPN route that also covers your home
  range (many VPNs push routes such as `192.168.0.0/16`). With no matching interface, the normal
  default route is used. The interface is chosen again on every connection, so connecting or
  disconnecting the VPN needs no restart.
- **Tuya (cloud).** HTTPS uses the macOS trust store (a company root CA installed in the Keychain
  is trusted, so TLS inspection works if IT installed its certificate) and the system HTTP/HTTPS
  proxy from *System Settings > Network > Proxies* (or `HTTPS_PROXY`). The proxy settings are
  read again for every request, so toggling the VPN or waking from sleep needs no restart.
- **Clear errors.** When something fails, the popover adds a hint (LAN wording for Midea, cloud
  wording for Tuya) under the error saying what most likely happened and what to do.

### Run the diagnostics

```sh
target/bundle/ac-bar.app/Contents/MacOS/ac-bar diagnose   # or the copy in /Applications, or: cargo run -- diagnose
```

It reads `~/.config/ac-bar/config.toml` (no Keychain access, prints no secrets) and prints:
the interfaces with their subnets (physical or tunnel), which interface owns the default route,
the system proxy (host:port only), then per AC:

- **Midea:** a TCP connect to `<ip>:6444`, closed right away with no handshake, bound to the chosen
  interface (what the app does) and again via the default route for comparison. Each probe briefly
  uses the unit's single connection, so close the Midea phone app first.
- **Tuya:** an HTTPS request to the data center root: HTTP status, whether the certificate chain is
  trusted plus the issuer's common name, and whether a proxy is used.

It ends with one `VERDICT <name>: <token>` line per AC: `ok`, a token below, `unknown` (a failure
the classifier does not recognize), `bind_failed` (the physical interface could not be bound; it
vanished) or `setup_needed` (the Midea host is not an IP address). The exit code is 0
when every AC passes, 1 otherwise. Run it with the VPN on and off and compare.

Commands run from Terminal are exempt from macOS Local Network privacy, so diagnose can pass while
the app fails. In that case check *System Settings > Privacy & Security > Local Network* for ac-bar.

| Token | Meaning | What to try |
|---|---|---|
| `no_route` | No network route to the host (ENETUNREACH/EHOSTUNREACH/ENETDOWN/EADDRNOTAVAIL). For Midea, a denied Local Network permission may look the same. | Midea: allow ac-bar under *Privacy & Security > Local Network*; ask IT to allow local network access / split tunneling, or disconnect the VPN. Tuya: try with the VPN off; ask IT to allow the Tuya cloud domain. |
| `connect_timeout` | No answer while connecting (TCP/TLS): traffic dropped by a VPN or firewall, or the device is off or elsewhere. A slow reply after connecting is not reported this way. | Try with the VPN off. Midea: if that works, ask IT for local network access; check the IP. Tuya: check the data center in Settings; ask IT to allow the Tuya cloud domain. |
| `connection_refused` | The connection was rejected: a VPN or firewall rule; for Midea also another app holding the single connection, or the IP is another device. | Try with the VPN off. Midea: close the Midea app; check the DHCP reservation. |
| `tls_untrusted` | Something (usually TLS inspection on the VPN or proxy) presented a certificate macOS doesn't trust. | Ask IT to install the company root CA in the Keychain, or to exempt the Tuya cloud from inspection. |
| `proxy_blocked` | A proxy refused the tunnel to the Tuya cloud, or a firewall/filter reset the connection. | Ask IT to allow `openapi.tuya*.com` (your data center). |
| `dns_failed` | The Tuya cloud name could not be resolved. | Check the internet connection; ask IT whether company DNS blocks it. |

### What to ask IT

- Allow **local network access** while the VPN is connected (often called *split tunneling* or
  *allow LAN access*) for your home subnet, for example `192.168.0.0/24`.
- If the company inspects TLS: make sure the company root CA is installed and trusted in the macOS
  Keychain, or exempt the Tuya cloud host from inspection.
- If a proxy is required: allow the Tuya data center host your account uses.

### Limits

- The app cannot override a VPN policy that blocks local network access. Binding to the physical
  interface only helps when the block is a route; a firewall rule enforced by the VPN client
  (common with "disable local network access" policies) still wins.
- Proxy auto-configuration (PAC files and auto-discovery) is not evaluated: only a fixed
  HTTP/HTTPS proxy or `HTTPS_PROXY` is used. Diagnose says when PAC is on. Proxy exception lists
  are not read either.
- The Midea host must be an IPv4 address on a subnet of a physical interface for binding to apply.
- macOS tracks the Local Network permission by code signature; ad-hoc signed local builds may ask
  again after a rebuild. The first connection can be denied while the system prompt is still
  showing: press Retry after answering it.

## How it works

```mermaid
flowchart LR
  tray["Menu bar icon<br/>(tray-icon)"] --> pop["Popover<br/>wry WebView + ui/"]
  pop <-->|"IPC (JSON)"| host["App host<br/>tao event loop (main thread)"]
  host --> svc["Service (tokio)<br/>per-AC lock, debounce,<br/>cache + pending temp"]
  svc -->|AcBackend| midea["Midea driver<br/>V3 LAN protocol"]
  svc -->|AcBackend| tuya["Tuya IR driver<br/>signed HTTPS"]
  midea -->|"TCP 6444, bound to the<br/>physical interface"| unit["Midea AC"]
  tuya -->|"system trust store + proxy"| cloud["Tuya cloud"] --> blaster["IR blaster"] --> ir["IR-controlled ACs"]
  kc[("macOS Keychain<br/>token, key, Tuya credentials")] -.-> svc
  cfg[("config.toml<br/>state.json")] -.-> svc
```

- The popover is plain HTML/CSS/JS embedded in the binary and served from a custom
  `acbar://` scheme with a restrictive CSP. It talks to the host only through JSON IPC
  messages (contract in [`ui/README.md`](ui/README.md)).
- The `Service` owns one slot per AC. Sends and reads on the same AC are serialized (Midea
  accepts a single local connection); different ACs never wait on each other. Temperature
  changes are optimistic and debounced 400 ms, so holding `+` sends one command.
- The Midea driver connects, does the V3 handshake, exchanges one request and disconnects,
  all within a 3 s budget. The Tuya driver signs each request (HMAC-SHA256), caches the access
  token and sends IR commands through the hub; the last sent state is kept in `state.json`.
- Errors cross the IPC boundary as machine-readable codes plus detail tokens; the UI turns
  them into localized messages and hints.

## Security model

- **Secrets** (Midea token and key, Tuya Access ID and Access Secret) are stored only in the
  macOS Keychain under the service `ac-bar`. They are never written to `config.toml`,
  `state.json`, logs, error details or IPC replies; the setup screen only learns whether
  each one is set, unset or unknown, and never shows a saved value.
- **Settings** (Midea IP and device ID, Tuya region, hub and remote IDs, room names) live in
  `~/.config/ac-bar/config.toml`, written with `0600` permissions.
- **Last IR state** (what was sent to each Tuya remote, and when) lives in
  `~/.config/ac-bar/state.json`; **"welcome finished"** in `~/.config/ac-bar/prefs.json`
  (both `0600`, no secrets).
- **Start at login** uses Apple's `SMAppService` (the app registers itself; no launch agent
  file is written). Its state is always read from macOS, never cached.
- **Get token and key** contacts Midea's cloud over HTTPS only when you click it. By default it
  signs in with msmart-ng's public default account (`mapp.appsmb.com`, kept in one commented
  constant block in `src/midea_cloud.rs`) and sends the unit's device ID (and an id derived
  from it); nothing about you. With **Use my own Midea account**, your email and password go once to
  Midea's SmartHome cloud (`mp-prod.appsmb.com`), the password hashed the way the Midea app does;
  it is never stored or logged, and ac-bar drops it right after use (copies in the OS, the web
  view or the HTTP stack are outside its control). In both cases the token
  and key never go back to the screen and wait for **Save** only in memory (10 minutes at most,
  dropped when the setup screen closes).
- **Network:** Midea control traffic stays on your LAN; the only Midea cloud contact is "Get
  token and key", when you click it. Tuya traffic goes over HTTPS to the data center you chose,
  verified against the macOS trust store. Nothing else is contacted; there is no telemetry.
- `ac-bar diagnose` reads only `config.toml` (no Keychain access) and prints no secrets.
- To remove everything: see [Uninstall](#install).

Found a vulnerability? See [SECURITY.md](SECURITY.md).

## Verification checklist

ac-bar has not yet been run against real hardware. If you have a Midea unit or a Tuya IR
blaster, these checks are the most useful feedback (open an issue with the results):

1. **Demo:** `cargo run -- --demo` shows three ACs; the popover opens under the menu bar icon,
   on the display that has the icon (try with an external monitor too), and `Esc` closes it.
2. **Keychain prompts:** build the bundle (`scripts/bundle.sh`), run setup and **Save**. macOS
   asks once per item; after **Always Allow**, a restart reads them without prompting. Deny
   once and check that the popover says "Setup needed" and the setup screen explains how to fix it.
3. **Midea smoke (CLI):** with the phone app closed,
   `MIDEA_HOST=<ip> MIDEA_DEVICE_ID=<id> MIDEA_TOKEN=<hex> MIDEA_KEY=<hex> cargo run --example midea_smoke -- get`,
   then `-- set power on`, `-- set temp 24`, `-- set mode cool`, `-- set fan low`. With the
   phone app open, `get` should return an `Unreachable` error, not hang.
4. **Get token and key:** in setup, with the phone app closed, **Find my air conditioner**, then
   **Get token and key** with no account. Report the message (and the `cloud_error ... regions=`
   log line) if it fails, then try the US and KR regions under **More options**. Then **Save** and check that the popover controls the unit.
5. **Tuya smoke (CLI):**
   `TUYA_ACCESS_ID=... TUYA_ACCESS_SECRET=... TUYA_BASE_URL=<your data center> cargo run --example tuya_smoke -- <hub_id> list`,
   then `-- <hub_id> <remote_id> power on` and `-- <hub_id> <remote_id> temp 24`; the AC
   should beep and react.
6. **In the app:** power, temperature (press `+` several times quickly: one command is sent),
   mode and fan on each AC. Midea shows the unit's real state after reopening the popover;
   Tuya rows show "Command sent ... ago".
7. **VPN:** run `ac-bar diagnose` with the VPN off and on and compare the `VERDICT` lines;
   use the popover with the VPN on. Toggle the VPN while the app runs: no restart needed.
8. **Sleep/wake:** close the lid for a few minutes, wake, open the popover: states refresh and
   commands work without restarting.
9. **Locale:** set macOS to Portuguese (Brazil) (*System Settings > General > Language &
   Region*), restart the app: the popover, setup screen and the Local Network prompt are in
   Portuguese.
10. **Local Network permission:** on first Midea use from the `.app`, macOS asks for Local
   Network access; after allowing it, Midea control works from the bundle. The welcome
   screen's **Ask for access** should bring up the same prompt (it sends one mDNS question to
   224.0.0.251, never to the unit; whether the unit answers is shown by the normal refresh).
11. **Download and first launch:** download the `.dmg` from Releases in a browser, drag to
    Applications, open it, follow [Install](#install); the welcome screens open by themselves.
12. **Start at login:** enable it in the welcome or Settings, log out and in: ac-bar starts.
    Turn it off in *System Settings > General > Login Items & Extensions*, reopen Settings in ac-bar: the
    switch shows off.

## Project layout

`src/` Rust (`main.rs` app, `service.rs` orchestration, `drivers/` Midea LAN and Tuya IR,
`setup.rs` guided setup, `config.rs`, `secrets.rs`, `i18n.rs`); `ui/` the popover (plain
HTML/CSS/JS, embedded in the binary, see `ui/README.md`); `locales/` translations shared by
Rust and the UI; `docs/` design spec, plan and screenshots.

## Contributing

Contributions are welcome. See [CONTRIBUTING.md](CONTRIBUTING.md) for the development setup,
tests and PR checklist, and [AGENTS.md](AGENTS.md) for architecture invariants. Please follow
the [Code of Conduct](CODE_OF_CONDUCT.md).

## License

[MIT](LICENSE). Not affiliated with Midea or Tuya; product names are trademarks of their owners.
