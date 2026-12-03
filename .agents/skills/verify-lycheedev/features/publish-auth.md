# Publish authentication

Publish authentication lets an author sign in by QR code on DD, Blackbox, or ModUs, persist encrypted credentials in the Windows DPAPI session store, verify session readiness without revealing secrets, and clear a session on logout.

## Sub-features

- `auth-status` checks stored DPAPI session validity and returns public `account_id` and `authenticated` status.
- `auth-login` generates a platform QR image, waits for confirmation, verifies account identity, and saves an encrypted session.
- `auth-logout` revokes or clears only the selected platform session slot.

## How to get to it (user POV)

- Run `lycheedev.exe publish auth-status --platform <dd|blackbox|modus> --account <account>` in a terminal.
- Run `lycheedev.exe publish auth-login --platform <dd|blackbox|modus> --account <account> --qr-out <path>` in a terminal.
- Run `lycheedev.exe publish auth-logout --platform <dd|blackbox|modus> --account <account>` in a terminal.

## Driving it with verify-lycheedev.ps1

Preconditions:

- `target/debug/lycheedev.exe` (or `target/release/lycheedev.exe`) is built.
- `doctor` passed and wrote `$ProofDir/doctor.json`.
- For `authenticated: true` assertions, the operator has already completed QR login into `%LOCALAPPDATA%\lycheedev\state\publish\sessions`.

- **Check DPAPI auth status.** Run `pwsh -NoProfile -File .agents/skills/verify-lycheedev/scripts/verify-lycheedev.ps1 drive-auth -Binary target/debug/lycheedev.exe -Platform dd -Account <account> -ProofDir $ProofDir`. Exit code is `0` and stdout prints `[PASS] publish-auth | platform=dd account=<account> authenticated=<bool>`.
- **Inspect proof.** Read `$ProofDir/publish-auth-dd.json`. The JSON records `exit_code`, `platform`, `account`, `authenticated`, and `expires_at`, with zero cookies or tokens.
- **Interactive QR login (only when refreshing a session).** Run `lycheedev.exe publish auth-login --platform <platform> --account <account> --qr-out $WorkDir\qr.png`, have the user scan the image, and confirm exit code `0` plus a fresh `drive-auth` proof showing `authenticated: true`.

## Gotchas

- Windows stores DPAPI sessions under `%LOCALAPPDATA%\lycheedev\state\publish\sessions`, not `%USERPROFILE%\.lycheedev`.
- ModUs WeChat QR payloads are JPEG bytes. Omit `--qr-out` or use `.jpg` so the saved file matches its image format.
- Never run `publish auth-logout` against the user's real default session store unless explicitly asked. Test logout against an isolated `LYCHEEDEV_HOME` or loopback server.
