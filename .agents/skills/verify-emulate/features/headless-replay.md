# Deterministic headless replay

Run the Lychee Dev Events journey in independent processes and observe both its hashes and filesystem activity.

## Sub-features

Three runs with an empty cache, three with a bound retail snapshot and no prepared catalog, three after `emulate prepare` writes a real catalog.

## How to get to it (user POV)

Run `emulate run` with `addon/Lychee Dev.toc`, `/dev`, the Events page and the same typed health and frame actions each time.

## Driving it with verify-emulate.ps1

Use `& $driver drive-replay @params`. Inspect `replay-3proc.json` for matching world, scene and event trace hashes within each boot mode, including cold-bound versus warm-bound. Each independent envelope must report true (Events shown and `A_Admin == nil`) and no Lua errors. Each I/O proof must show matching inventories and zero write events.

## Gotchas

An entirely empty cache uses offline minimal UI. A bound retail snapshot loads additional Blizzard frames and events. Compare hashes across processes with the same scene inputs.
