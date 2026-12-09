---
name: verify-emulate
description: Drive and verify Lychee Dev's `emulate` CLI, detached Named Pipe host, real `addon/Lychee Dev.toc` Events page slice, 3-process deterministic replay, and 2560x1440 D3D11/WARP screenshot and visual-diff behavior from the user perspective. Use after any change to `lychee-lua-vm`, `lychee-emulate`, `lychee-emulate-win`, or `lychee-cli` emulate commands.
---

# Verify Lychee Dev Emulate

This skill drives the compiled `lycheedev.exe` binary through real `emulate` commands, detached Named Pipe sessions, real addon loading (`addon/Lychee Dev.toc`), D3D11/WARP rendering at `2560x1440` (`uiScale = 1.0`), and `visual-diff`, saving durable evidence outside scratch state.

## Launch

Build the binary once in the worktree before running any verification step:

```powershell
cargo build -p lychee-cli
```

Binary path: `target/debug/lycheedev.exe`.

Every drive run isolates its state and cache directories via `LYCHEEDEV_HOME` and `LYCHEEDEV_CACHE_DIR` pointing at a run-specific `$WorkDir`, while saving proof artifacts in a separate `$ProofDir` (outside `$WorkDir`). Multiple instances can run side by side as long as each run uses a distinct `$WorkDir` and unique `--session` ID.

Ready means:
- `lycheedev.exe emulate inspect --kind doctor` exits `0` with `data.payload.runtime_checks` showing `d3dcompiler_47.dll`, `icu.dll`, and `d3d10warp.dll` all `true`.
- For persistent sessions, `lycheedev.exe emulate start` exits `0` and returns `session_id`, `pid`, `creation_time`, and a valid `status` after completing its Named Pipe handshake.

## Doctor

Run this single read-only check before driving features or whenever a session misbehaves:

```powershell
pwsh -NoProfile -File .agents/skills/verify-emulate/scripts/verify-emulate.ps1 -Action doctor
```

Expected output: JSON report with `ok = true`, `evidence_kind = "emulated"`, `render_enabled = true`, `gui_enabled = true`, and all required Windows System32 DLLs present.

## Drive

Use the shipped helper script to drive mapped user journeys against the real `target/debug/lycheedev.exe` binary:

```powershell
$work  = Join-Path $env:TEMP "lychee-verify-work"
$proof = Join-Path $env:TEMP "lychee-verify-proof"

# 1. Doctor check
pwsh -NoProfile -File .agents/skills/verify-emulate/scripts/verify-emulate.ps1 -Action doctor -WorkDir $work -ProofDir $proof

# 2. Drive the real addon/Lychee Dev.toc Events page slice + detached session + idempotent apply + 2560x1440 WARP screenshot + visual-diff
pwsh -NoProfile -File .agents/skills/verify-emulate/scripts/verify-emulate.ps1 -Action drive-slice -WorkDir $work -ProofDir $proof

# 3. Drive 3-process deterministic headless replay (`emulate run` stdout-only + zero disk writes)
pwsh -NoProfile -File .agents/skills/verify-emulate/scripts/verify-emulate.ps1 -Action drive-replay -WorkDir $work -ProofDir $proof

# 4. Tear down sessions and scratch state while keeping $proof intact
pwsh -NoProfile -File .agents/skills/verify-emulate/scripts/verify-emulate.ps1 -Action cleanup -WorkDir $work -ProofDir $proof
```

See [features/README.md](features/README.md) for the full feature map.

## Evidence

Proof artifacts are written to `$ProofDir` (strictly outside `$WorkDir`):
- `doctor.json`: read-only runtime check output.
- `slice-start.json`, `slice-apply.json`, `slice-replay.json`, `slice-stale-conflict.json`, `slice-inspect-admin.json`: real CLI JSON envelopes showing idempotent apply, optimistic revision rejection (`exit_code = 4`), and `A_Admin` health reaction.
- `events-2560x1440-ref.png` + `.manifest.json` and `events-2560x1440-cand.png` + `.manifest.json`: two 2560×1440 WARP renders and atomic manifests proving identical `pixel_sha256`.
- `visual-diff-pass.json`, `visual-diff-heatmap.png`, `visual-diff-fault.json`: passing comparison on identical captures AND failing comparison (`passed = false`) after injecting a real pixel fault into a mutated copy.
- `replay-3proc.json`: three independent `emulate run` process envelopes proving identical `world_hash`, `scene_hash`, `event_trace_hash`, and zero files created under `$WorkDir`.

Proof standards:
- Drive real CLI subcommands on `target/debug/lycheedev.exe`, never internal Rust setters.
- Verify both the action envelope and resulting side effects (files written, zero writes for `emulate run`, session stopped on cleanup).
- Never claim `live_observed` evidence from `emulate` runs; every `emulate` envelope carries `evidence_kind = "emulated"`.

## Cleanup

Always run cleanup after both passing and failing runs:

```powershell
pwsh -NoProfile -File .agents/skills/verify-emulate/scripts/verify-emulate.ps1 -Action cleanup -WorkDir $work -ProofDir $proof
```

Cleanup stops ONLY sessions recorded in `$WorkDir\sessions.txt` via `lycheedev.exe emulate stop --session <id> --force`, deletes `$WorkDir`, and NEVER deletes `$ProofDir`. Never kill by process name (`lycheedev.exe`).

## Helpers

- [scripts/verify-emulate.ps1](scripts/verify-emulate.ps1): executable PowerShell 7 driver supporting `-Action doctor|drive-slice|drive-replay|drive-visual-diff|cleanup`, `-WorkDir`, `-ProofDir`, and `-Binary`.

## Maintenance

Use `/maintain-verification-skill` to keep this skill and its feature map aligned as `emulate` commands or addon surfaces evolve.
