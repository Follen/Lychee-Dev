---
name: verify-lycheedev
description: Drive and verify Lychee Dev CLI contracts, publishing auth sessions, publishing lifecycle, and TLA+ formal proofs from the user perspective. Use after code changes to prove real binary behavior with saved evidence before claiming done.
---

# Verify Lychee Dev

Drive the built `lycheedev.exe` binary and formal model suite the way an operator does. Read [features/README.md](./features/README.md) first, then follow the matching feature recipe.

## Launch

Build the target binary before driving it.

```powershell
cargo build -p lychee-cli
# or for release verification:
cargo build --release -p lychee-cli
```

Pick an isolated run ID with separate disposable work and persistent proof roots.

```powershell
$RunId = [Guid]::NewGuid().ToString("N").Substring(0, 8)
$WorkDir = Join-Path ([System.IO.Path]::GetTempPath()) "lycheedev-work-$RunId"
$ProofDir = Join-Path ([System.IO.Path]::GetTempPath()) "lycheedev-proof-$RunId"
```

Keep `$ProofDir` outside `$WorkDir` so cleanup never deletes evidence.

## Doctor

Run `doctor` before every verification session. Do not drive an unknown binary or stale revision.

```powershell
pwsh -NoProfile -File .agents/skills/verify-lycheedev/scripts/verify-lycheedev.ps1 doctor `
  -Binary target/debug/lycheedev.exe `
  -ProofDir $ProofDir
```

Doctor checks:
- Binary path exists and responds to `describe` with `lycheedev.result.v2`, recording `command_count` and `publish_enabled`.
- Current repository root and `git rev-parse --short HEAD` revision.
- Optional tool readiness (`java`, `ncc`, and `tla2tools.jar` via `-TlaJar` or `%LOCALAPPDATA%\lycheedev\tools` / `%LOCALAPPDATA%\wewe\tools`).
- Writes `$ProofDir/doctor.json`.

## Drive

Drive mapped features through the helper script or direct `lycheedev.exe` commands listed in each feature file. Other CLI families (`products`, `data`, `asset`, `cache`, `source`, `live`) are discoverable via `lycheedev.exe describe` and verified alongside the mapped workflows.

- **CLI contracts and local zero-IO publish plan** ([features/cli-contracts.md](./features/cli-contracts.md)):
  ```powershell
  pwsh -NoProfile -File .agents/skills/verify-lycheedev/scripts/verify-lycheedev.ps1 drive-contracts `
    -Binary target/debug/lycheedev.exe `
    -WorkDir $WorkDir `
    -ProofDir $ProofDir
  ```
- **Publishing auth session read-only status** ([features/publish-auth.md](./features/publish-auth.md)):
  ```powershell
  pwsh -NoProfile -File .agents/skills/verify-lycheedev/scripts/verify-lycheedev.ps1 drive-auth `
    -Binary target/debug/lycheedev.exe `
    -Platform dd `
    -Account <account-id> `
    -ProofDir $ProofDir
  ```
  Pass `-Journal <dir>` when checking a non-default session store.
- **Publishing lifecycle (offline plan + live authenticated E2E)** ([features/publish-lifecycle.md](./features/publish-lifecycle.md)):
  Follow the feature recipe. Always test offline `publish plan` first. For live remote tests, create private disposable resources, verify readback via `publish status`, test backup reference guards before share delete, and delete every test item afterwards.
- **DD backup packing and share publishing** ([features/dd-backup-share.md](./features/dd-backup-share.md)):
  ```powershell
  pwsh -NoProfile -File .agents/skills/verify-lycheedev/scripts/verify-lycheedev.ps1 drive-dd-pack `
    -Binary target/debug/lycheedev.exe `
    -WorkDir $WorkDir `
    -ProofDir $ProofDir
  ```
- **TLA+ formal verification and negative mutation proofs** ([features/formal-verification.md](./features/formal-verification.md)):
  ```powershell
  pwsh -NoProfile -File .agents/skills/verify-lycheedev/scripts/verify-lycheedev.ps1 drive-formal `
    -ProofDir $ProofDir
  ```
  Pass `-TlaJar <path>` if `tla2tools.jar` is outside the default `%LOCALAPPDATA%` tool folders.

## Evidence

Every verification claim requires saved artifacts in `$ProofDir`:
- Command line, exit code, stdout JSON envelope (`lycheedev.result.v2`), and stderr (if non-empty).
- Feature ID and entry point recorded in each JSON proof file.
- For remote mutations, capture both the create/update `publish status` readback (`state: "verified"`) and the post-delete readback (`state: "deleted"`).
- Never store raw cookies, tokens, `NTES_YD_SESS`, `pkey`, or COS temporary credentials in any proof file.

## Cleanup

Remove disposable fixtures and journals in `$WorkDir` while keeping `$ProofDir` intact.

```powershell
pwsh -NoProfile -File .agents/skills/verify-lycheedev/scripts/verify-lycheedev.ps1 cleanup `
  -WorkDir $WorkDir `
  -ProofDir $ProofDir
```

For live remote tests, verify every created plugin, WeakAura, share, and backup is confirmed `deleted` before running local cleanup. Never delete real user items.

## Helpers

- [scripts/verify-lycheedev.ps1](./scripts/verify-lycheedev.ps1) implements `doctor`, `drive-contracts`, `drive-auth`, `drive-dd-pack`, `drive-formal`, and `cleanup`.
- [features/README.md](./features/README.md) indexes all user-facing feature recipes.
