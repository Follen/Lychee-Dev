# Architecture and loader contracts

The emulator owns its Lua VM and typed API surface. Its public commands preserve the separation from the live client.

## Sub-features

Check native API families, absence of the retired Lua runtime, dependency boundaries, repository document scope, Ace3, re-entrant loads and failed VM replacement. The addon catalog records post-load listener or follower errors separately from the already loaded addon.

## How to get to it (user POV)

Run the contract tests from the checkout used to build the release binary.

## Driving it with verify-emulate.ps1

Use `& $driver arch-gates @params`. Each named test must actually execute. Inspect `arch-gates.json` for five standalone contract results, the complete `phase3_core_and_ace3` suite and the candidate-discard regression. The latter first observes no candidate template or widget after failure and then observes both after repair. The driver repeats the failed swap and the failed re-entrant addon load with disposable on-disk TOCs and the compiled CLI. `reload-rejected.json` must identify the error after XML loading, and `lod-failure.json` must record the intentional failure and confirm the addon remains unloaded.

## Gotchas

The Rust tests check implementation contracts. Run the release journeys for CLI behavior and `scripts/verify-formal.ps1` for interleavings and negative mutations.
