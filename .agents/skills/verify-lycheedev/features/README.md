# Lychee Dev verification map

This directory is the maintained source for verifying the user-facing behavior of `lycheedev.exe` and its formal proofs. Read this index before driving the tool, then follow the matching feature file.

## Baseline preconditions

- Build the target binary with `cargo build -p lychee-cli` (or `cargo build --release -p lychee-cli` for release checks).
- Pick an isolated `$RunId` with separate disposable `$WorkDir` and persistent `$ProofDir` outside `$WorkDir`.
- Run `pwsh -NoProfile -File .agents/skills/verify-lycheedev/scripts/verify-lycheedev.ps1 doctor -Binary <exe> -ProofDir $ProofDir` and confirm the repository root, Git revision, and `lycheedev.result.v2` schema.
- Never drive an unverified binary or share a disposable journal across concurrent runs.

## Driving conventions

- Start every recipe from its stated preconditions.
- Treat every command as literal and preserve quoted arguments and flags.
- Run local contract and formal checks through `.agents/skills/verify-lycheedev/scripts/verify-lycheedev.ps1`.
- For live remote publishing checks, always create private disposable items, verify via `publish status`, and confirm `state: "deleted"` before finishing.
- Never remove `$ProofDir` during cleanup.

## Proof and skip reporting

- Capture command line, exit code, stdout JSON envelope, and stderr when non-empty.
- Record the feature ID and entry point in every proof file.
- For mutations, record both the verified readback (`state: "verified"`) and the post-delete readback (`state: "deleted"`).
- Never write cookies, tokens, `NTES_YD_SESS`, `pkey`, or COS temporary credentials into proof files.
- Report any skipped live platform or unreachable path with the exact unmet precondition (for example, missing CurseForge API token or NewBee CLI lacking remote delete).

## Feature entry contract

Each feature file starts with an H1 title and one paragraph describing the user-visible behavior. It then uses four H2 sections in this order.

1. `Sub-features` lists short IDs with one line for each behavior.
2. `How to get to it (user POV)` lists every user entry point.
3. `Driving it with verify-lycheedev.ps1` starts with `Preconditions:` and pairs each user action with an exact command and observable result.
4. `Gotchas` lists traps that can waste or invalidate a verification run.

## Features

- [CLI contracts](./cli-contracts.md) covers `describe`, `lycheedev.result.v2`, exit codes, and zero-IO `publish plan`.
- [Publish authentication](./publish-auth.md) covers QR login, Windows DPAPI session status, and logout across DD, Blackbox, and ModUs.
- [Publish lifecycle](./publish-lifecycle.md) covers plugin, WeakAura, backup, and share creation, update, readback, reference-guarded deletion, and platform limits.
- [DD backup packing and share publishing](./dd-backup-share.md) covers local `publish backup-pack` scanning/packing, game-root containment, `manifest.json` upload planning, and live DD share `backup_sn` swapping.
- [Formal verification](./formal-verification.md) covers TLC model checking and negative mutation proofs across `formal/*.tla`.
