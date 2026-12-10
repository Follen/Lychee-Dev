# A_Admin Controls, Self-Describing Actions & Scenarios

## Sub-features

- `lycheedev emulate inspect --kind actions` exposes the full machine-readable `AdminAction` JSON Schema (52 operations across 7 categories with validating examples) offline without a running session.
- `A_Admin` actions drive units, identity, status, threat, specialization, aura add/remove/clear, casts/channels, spell overlays, combo points, stagger, totems, action slots, cooldown viewer, party/raid groups, raid targets, encounters, Mythic+ challenge mode, instances, zones, nameplates, money, bags, equipment, currency, merchant, auctions, mail, chat/addon messages, loss of control, Midnight 12.0 secrecy toggles, and game rules.
- `lycheedev emulate inspect --kind admin --probe <expr>` evaluates read-only probes against the enriched `A_Admin` sandbox while addon Lua (`A_Admin`) strictly remains `nil` (`AddonCannotAccessAdmin`).
- Built-in `--scenario combat-demo|party-demo|raid-demo` streams deterministic world simulation ticks.

## How to get to it (user POV)

1. Discover all supported actions offline via `lycheedev emulate inspect --kind actions`.
2. Pass `--actions-json` to `emulate run` or `emulate apply`, or launch a live scenario with `emulate start --headed --scenario raid-demo`.
3. Inspect simulated state read-only via `emulate inspect --session <id> --kind admin --probe "GetNumGroupMembers()"`.

## Driving it with verify-emulate.ps1

Run `& .agents/skills/verify-emulate/scripts/verify-emulate.ps1 drive-wave4-ux` (after `doctor`). It executes `inspect --kind actions` offline, runs a multi-action `A_Admin` transaction (`set_group`, `spawn_nameplate`, `start_cast`, `set_secrecy`, `set_money`), verifies Lua readback and `A_Admin == nil` isolation, and saves `wave4-ux.json` to `ProofDir`.

## Gotchas

- `emulate inspect --kind actions` requires no `--session` and writes zero files.
- Addon Lua must never observe `A_Admin`; only `emulate inspect --kind admin --probe` runs inside the isolated read-only probe VM.
