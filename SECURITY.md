# Security Policy

## Reporting a vulnerability

Please **do not open a public issue** for security problems. Report them privately through
GitHub: [**Report a vulnerability**](https://github.com/ndelanhese/ac-bar/security/advisories/new)
(Security tab > Advisories > Report a vulnerability).

Include what you found, how to reproduce it, the affected version or commit, and the impact.
You should get a first answer within a week. Fixes are released on `main` and credited in the
advisory unless you prefer otherwise.

## Supported versions

ac-bar is in alpha and has no releases yet. Only the latest commit on `main` is supported.

## Scope

In scope, for example:

- A secret (Midea token or key, Tuya Access ID or Access Secret) leaving the macOS Keychain:
  written to `~/.config/ac-bar/`, logs, error details, IPC replies or crash output.
- Script injection into the popover WebView, or a bypass of its Content Security Policy or
  the `acbar://` scheme handler.
- TLS verification weaknesses in the Tuya cloud client.
- Unsafe handling of data received from the LAN (Midea) or the Tuya cloud.

Out of scope: the security of the Midea or Tuya devices, clouds and phone apps themselves;
the Midea V3 LAN protocol design; attacks that need an already compromised user account on
the Mac; and the expected re-prompts of ad-hoc signed local builds.

Never include real tokens, keys or device IDs in a report: redact them.
