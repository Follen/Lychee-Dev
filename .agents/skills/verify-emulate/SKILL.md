---
name: verify-emulate
description: Drive the release Lychee Dev emulate CLI, real Win32 workbenches and WARP captures for Lychee Dev, RurutiaSuite and six bound products. Use after changes to emulator architecture, addon loading, replay, input, rendering or IPC.
---

# Verify Lychee Dev emulate

## Launch

From the assigned worktree build the default Windows x64 release. The driver selects release first and falls back to debug if release is absent. Pass an explicit binary for sign-off.

```powershell
cargo build --release -p lychee-cli
$driver = '.agents/skills/verify-emulate/scripts/verify-emulate.ps1'
$params = @{
    Binary = (Resolve-Path target/release/lycheedev.exe).Path
    WorkDir = "$env:TEMP/lychee-emulate-p5-work"
    ProofDir = "$env:TEMP/lychee-emulate-p5-proof"
}
```

Use a fresh or previously driver-owned work directory and a separate proof directory. An instance is ready when `emulate start` returns its PID, pipe name, session ID and booted status. Each session drive issues `emulate stop` after its last assertion.

## Doctor

```powershell
& $driver doctor @params
```

Check `doctor.json` for both renderer and GUI features and all three System32 DLLs. Full-game journeys require the installed products in `D:\Game\World of Warcraft` and their bound snapshots in the local Lychee cache. The driver takes inputs from `LYCHEEDEV_CACHE_DIR`, or the cache under `LYCHEEDEV_HOME`, or the default local app-data cache. It copies bound archives, registry entries and supporting DB2/listfile data into scratch. The installed client and RurutiaSuite supply read-only input. A missing installation or binding fails its journey.

## Drive

```powershell
try {
    foreach ($action in 'arch-gates','drive-slice','drive-replay','drive-rurutia','drive-six-products','drive-render-pipeline','drive-wave4-ux','drive-headed-smoke') {
        & $driver $action @params
    }
} finally {
    & $driver cleanup @params
}
```

[Feature map](features/README.md). The headed smoke opens two native windows in succession. Keep the Windows desktop session available. The script drives the host by its Named Pipe and sends the Escape key to its own visible canvas. Each window closes once its proof is saved.

## Evidence

| Action | Inspect in ProofDir |
| --- | --- |
| `doctor` | `doctor.json` for the compiled capabilities and runtime DLLs. |
| `arch-gates` | `arch-gates.json` for the exact Cargo commands, nonempty test counts and exit codes. Inspect `reload-*.json` and `lod-failure.json` for discarded XML/widgets, successful repair and a failing re-entrant addon through the built CLI. Run [verify-emulate-formal](../verify-emulate-formal/SKILL.md) for modeled failures. |
| `drive-slice` | `slice-*.json` for apply, replay, conflicts, admin probe and stop. `events-2560x1440-ref.png`, a second capture, their manifests and `visual-diff-*.json` for positive and pixel-fault comparisons. |
| `drive-replay` | `replay-3proc.json` groups nine independent processes by boot environment. Each `*-io.json` records write notifications and a recursive content/mtime comparison for the isolated home including its cache. |
| `drive-rurutia` | `rurutia-run.json` and its I/O proof, launcher rectangle, hover target, observed click, stub rules, `rurutia-2560x1440.png` with manifest and a second capture for comparison. |
| `drive-six-products` | `six-products.json` gives the bound commit, boot result, Lua errors and elapsed milliseconds for each product. Each timing includes process launch and CLI output parsing, excluding input staging and filesystem checks. |
| `drive-render-pipeline` | `render-pipeline-six-builds.json` verifies 3-mask, 6-wrap, sampler filter, `texelSnappingBias`, font flags and post-process CVars across all six bound builds with zero disk writes. `render-pipeline-base.png`, `render-pipeline-post.png`, `render-pipeline-post-diff.json` and `render-pipeline-perf.json` prove live `ps_ffxcolorcorrection` + colorblind GPU output and frame/hover performance. |
| `drive-wave4-ux` | `wave4-ux.json` verifies offline `inspect --kind actions` (52 ops), read-only `--import-wtf` zero-mutation guarantee, `SetBindingClick` keychord dispatch, `A_Admin` raid/nameplate/cast/secrecy actions, `A_Admin == nil` isolation, and `/fstack` persistence across `ReloadUI()`. |
| `drive-headed-smoke` | `headed-lychee.png`, `headed-rurutia.png`, manifests and per-window JSON for startup, interaction, visible canvas, Escape readback and stop. |

These are emulated results produced by the executable. A read-only pass covers the watched home/cache tree for that invocation. All captured scenes must have an empty missing-asset list. The headed driver advances 65 frames to catch delayed errors after boot.

## Cleanup

```powershell
& $driver cleanup @params
```

Cleanup retries teardown only for recorded IDs with a remaining descriptor in `WorkDir\session-home`. It removes the marked work tree and preserves the proof directory. Use separate work and proof pairs for concurrent runs.

## Helpers

[scripts/verify-emulate.ps1](scripts/verify-emulate.ps1) is the entry point. [scripts/session-drives.ps1](scripts/session-drives.ps1) implements session input and capture. To rerun only the negative pixel comparison after a successful slice, use `& $driver drive-visual-diff @params`. Use `/maintain-verification-skill` when CLI or addon entry points change.
