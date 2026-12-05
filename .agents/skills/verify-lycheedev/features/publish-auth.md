# Publish authentication

Publish authentication lets an author sign in by QR code on DD, Blackbox, or ModUs, persist encrypted credentials in the Windows DPAPI session store, verify local session readiness without revealing secrets, and clear a session on logout.

## Sub-features

- `auth-list` enumerates indexed local DPAPI sessions (and counts unindexed legacy `.session` files) offline without revealing secrets.
- `auth-status` checks stored DPAPI session presence and recorded expiry offline and returns public `platform`, `account`, `authenticated`, `expires_at`, and `detail` fields.
- `auth-login` issues a platform QR challenge, polls until confirmation, verifies account identity when `--account` is supplied, and saves an encrypted session.
- `auth-logout` removes only the selected platform/account session slot locally, with optional `--remote` revocation on Blackbox.

## How to get to it (user POV)

- Run `lycheedev.exe publish auth-list [--platform <dd|blackbox|modus>] [--journal <dir>]` in a terminal.
- Run `lycheedev.exe publish auth-status --platform <dd|blackbox|modus> --account <account>` (optional `--journal <dir>`) in a terminal.
- Run `lycheedev.exe publish auth-login --platform <dd|blackbox|modus> [--account <account>] [--qr-out <path>] [--journal <dir>]` in a terminal.
- Run `lycheedev.exe publish auth-logout --platform <dd|blackbox|modus> --account <account> [--remote] [--journal <dir>]` in a terminal.

## Driving it with verify-lycheedev.ps1

Preconditions:

- `target/debug/lycheedev.exe` (or `target/release/lycheedev.exe`) is built with publishing enabled.
- `doctor` passed and wrote `$ProofDir/doctor.json`.
- For `authenticated: true` assertions, the operator has already completed QR login into the target journal store (default `%LOCALAPPDATA%\lycheedev\state\publish\sessions`).

- **Check DPAPI auth status.** Run `pwsh -NoProfile -File .agents/skills/verify-lycheedev/scripts/verify-lycheedev.ps1 drive-auth -Binary target/debug/lycheedev.exe -Platform dd -Account <account> -ProofDir $ProofDir` (add `-Journal <dir>` for an isolated store). Exit code is `0` and stdout prints `[PASS] publish-auth | platform=dd account=<account> authenticated=<bool>`.
- **Inspect proof.** Read `$ProofDir/publish-auth-dd.json`. The JSON records `exit_code`, `schema`, `platform`, `account`, `authenticated`, `expires_at`, and `detail`, with zero cookies or tokens.
- **Interactive QR login (only when refreshing a session).** Run `lycheedev.exe publish auth-login --platform <platform> --account <account>` (omitting `--qr-out` renders a temporary SVG for DD/Blackbox or decoded image for ModUs), have the user scan the image, and confirm exit code `0` plus a fresh `drive-auth` proof showing `authenticated: true`.

## Gotchas

- Windows stores DPAPI sessions under `<journal>\sessions` (default `%LOCALAPPDATA%\lycheedev\state\publish\sessions`), not `%USERPROFILE%\.lycheedev`.
- On DD and Blackbox, passing `--qr-out <path>.png` writes a PNG QR image, `.svg` (or any non-`.txt`/non-`.png` extension) writes an SVG QR image, and `.txt` writes the raw QR URL text; omit `--qr-out` to render a temporary `.svg` QR image.
- ModUs WeChat QR payloads are decoded image bytes (typically JPEG). Omit `--qr-out` or use `.jpg` so the saved file matches its image format.
- `auth-status` only inspects local stored credentials and recorded expiry; it does not contact remote servers.
- Never run `publish auth-logout` against the user's real default session store unless explicitly asked. Passing a loopback `--endpoint` alone still touches the default store unless you also pass `--journal <dir>` or an isolated `LYCHEEDEV_HOME`.
