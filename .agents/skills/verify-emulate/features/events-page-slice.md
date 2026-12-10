# Real Addon Events Page Slice

## Sub-features

- Loading the in-repo `addon/Lychee Dev.toc` under `retail` (bound snapshot, `zhCN`, `2560x1440`, `uiScale = 1.0`).
- Verifying `_G.A_Admin == nil` from addon code while applying `A_Admin` `SetUnitHealth` mutations through `emulate apply`.
- Opening `/dev`, switching to the Events page, verifying zero Lua errors, and rendering the page at `2560x1440`.

## How to get to it (user POV)

1. Start an emulate session pointed at `addon/Lychee Dev.toc`.
2. Run `/dev` and open the Events tab (`LycheeDevInternal.Workbench.ShowPage('events')`).
3. Apply `set_unit_health` on `player` (`73 / 100`) and inspect `UnitHealth('player')` via restricted admin probe.

## Driving it with verify-emulate.ps1

```powershell
pwsh -NoProfile -File .agents/skills/verify-emulate/scripts/verify-emulate.ps1 -Action drive-slice -WorkDir $work -ProofDir $proof
```

Observable end state:
- `slice-apply.json` shows `eval_result = "true"` and `receipt.lua_errors = []`.
- `slice-inspect-admin.json` shows `result = "73"` and `evidence_kind = "emulated"`.
- `slice-event-trace.json` contains `UNIT_HEALTH` for `player`.
- `events-2560x1440-ref.png` is a valid `2560x1440` PNG with companion `.manifest.json`.

## Gotchas

- `addon/Core/ClientGate.lua` requires `select(4, GetBuildInfo())` to fall in a supported product band (`120107` for `retail`). Using an unsupported interface leaves `LycheeDevInternal.Startup.ready == false`.
- `emulate` never replaces live `Wow.exe` verification; all outputs carry `evidence_kind = "emulated"`.
