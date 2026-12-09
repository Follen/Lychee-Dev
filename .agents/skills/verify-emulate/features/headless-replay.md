# Headless Deterministic Replay

## Sub-features

- `lycheedev emulate run` non-mutating (`mutating = false`) stdout-only execution.
- Zero files written under `LYCHEEDEV_HOME` and `LYCHEEDEV_CACHE_DIR`.
- Identical `world_hash`, `scene_hash`, and `event_trace_hash` across 3 independent OS processes.

## How to get to it (user POV)

Run `lycheedev emulate run --addon addon --slash /dev --eval "type(A_Admin)" --viewport 2560x1440 --ui-scale 1.0` three times in clean processes and compare the returned digests.

## Driving it with verify-emulate.ps1

```powershell
pwsh -NoProfile -File .agents/skills/verify-emulate/scripts/verify-emulate.ps1 -Action drive-replay -WorkDir $work -ProofDir $proof
```

Observable end state:
- All 3 processes exit `0`, return `eval_result = "nil"`, `lua_errors = []`, and identical `world_hash`, `scene_hash`, `event_trace_hash`.
- The isolated run home directory remains empty (0 files created).

## Gotchas

- Passing different `--seed` values changes `Core/Runtime.lua`'s random boot token and therefore alters hashes; keep `--seed` identical when comparing deterministic replay runs.
