---
name: verify-emulate-formal
description: Formally model-check Lychee Dev emulate session idempotency, revision CAS, hot-reload VM generation swap, atomic screenshot manifest publication, and emulate cache/state GC isolation using TLC. Use whenever editing emulate IPC, session journal, hot-reload, screenshot output, or cache scope code.
---

# Verify Emulate Formal Invariants

This skill checks the TLA+ models that guard Lychee Dev's `emulate` stateful host and cache boundaries. Every check runs in TLC and includes negative mutations that prove each invariant actually fails on broken transitions.

## Why TLC (TLA+)

The highest-cost bugs in `emulate` are ordering and crash-recovery races across IPC retries, concurrent hot-reload failures, torn screenshot/manifest reads, and cache cleanup touching durable session state. Exhaustive bounded state-space exploration in TLA+ checks every interleaving directly with the repository's existing `tla2tools.jar` runner (`scripts/verify-formal.ps1`).

## Properties and Harms Guarded

1. **`EmulateSession` (`formal/EmulateSession.tla`, `formal/EmulateSession.cfg`)**
   - `AtMostOnceCommit`: Retrying an already committed `request_id` never executes a second state mutation (prevents double clicks, double `step`, or duplicate `A_Admin` actions).
   - `NoAckWithoutCommit`: The host never acknowledges a request before its journal commit lands (prevents lost writes after crash).
   - `StaleRevisionRejected`: A request whose `if_revision` does not match the current committed revision is rejected as a conflict (prevents lost updates between GUI panel and CLI `apply`).
   - `HotReloadAtomicSwap`: A failed Lua/XML hot reload keeps the prior VM generation intact; old-generation handles cannot mutate a newer generation.
   - `ScreenshotManifestNeverTorn`: Any pre-existing manifest at a reused output path is removed before PNG replacement, and a published manifest always references committed PNG bytes at the exact same revision (`manifestRev > 0 => pngRev = manifestRev`).
2. **`CacheLifecycleGC` (`formal/CacheLifecycleGC.tla`, `formal/CacheLifecycleGC.cfg`)**
   - `StateNeverTouched`: `cache clean --scope emulate` and `cache clean --scope all` clear `cache/emulate` and never modify or delete durable `state/emulate` journals or SavedVariables.
   - `CleanAllClearsManagedCache`: `cache clean --scope all` clears every managed cache class including `emulate_cache`.

## Bounds and Scope (Honest Limits)

- `EmulateSession.cfg` exhaustively checks `MaxRev = 2`, `MaxGen = 2`, 2 request IDs (`r1`, `r2`), 2 payloads (`pA`, `pB`), and 2 host identity tokens (`h1`, `h2`) (20,281 states generated, 2,564 distinct states).
- `CacheLifecycleGC.cfg` exhaustively checks `MaxReaders = 2` across snapshots, shared CDN blobs, `dbd`, `emulate_cache`, `validation_exports`, and `state/{live/hash,publish,emulate}` (157,265 states generated, 30,440 distinct states).
- Passing TLC proves the modeled state machine invariants hold within these bounds; it does not prove OS filesystem atomicity bugs, D3D11 driver bugs, or WoW client C++ behavior.

## Code Coverage Map

Check this skill whenever any of the following files change:

- `crates/lychee-emulate-win/src/ipc/` (Named Pipe framing, `(pid, creation_time)` verification, `SessionJournal` idempotency and `if_revision` CAS)
- `crates/lychee-emulate/src/session.rs` (monotonic `revision`, atomic `generation` swap on reload)
- `crates/lychee-cli/src/emulate.rs` (`apply`, `screenshot` PNG-before-manifest `replace_output`, `start`/`stop`)
- `crates/lychee-cli/src/cache.rs` (`Scope::Emulate` and `Scope::All` cleanup)
- `crates/lychee-core/src/path.rs` (`default_emulate_cache_dir`, `default_emulate_state_dir`, `ensure_disjoint_roots`)

Last verified sync commit: `8227a119` (advance this SHA only after confirming the models still describe the code at a new commit).

## How to Run

Ensure Java (`java` on `PATH`, e.g., JDK 17/21) and `%LOCALAPPDATA%\lycheedev\tools\tla2tools.jar` are available, then run:

```powershell
pwsh -NoProfile -File scripts/verify-formal.ps1
```

Expected result: all 14 TLA+ specifications pass and all 84 negative mutation proofs (`#1`–`#84`, including `#78` for `CacheLifecycleGC` `delete_emulate` and `#79`–`#84` for `EmulateSession`) report `[MUT-RED OK]`.

## Reading Results with `/statechart`

After running TLC, read every result with the pstack `/statechart` skill. When an invariant fails, `/statechart` renders the shortest counterexample trace in plain words so you can tell a real code bug from a modeling mismatch. When all checks pass, `/statechart` draws the state transition diagram for review.

## Updating the Verification

1. If a real code bug is caught, keep the finding and fix the code — never weaken an invariant to force green.
2. If an intentional protocol change alters states or transitions, update `formal/EmulateSession.tla` (or `formal/CacheLifecycleGC.tla`), update matching mutations in `scripts/verify-formal.ps1`, rerun `scripts/verify-formal.ps1`, and advance the sync commit above only after confirming the model matches the new code.
3. For periodic drift audits across commits, use `/maintain-formal-verification-skill`.
