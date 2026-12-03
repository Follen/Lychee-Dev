# Formal verification

Formal verification runs the TLC model checker over every TLA+ specification in `formal/` and executes negative mutation proofs to confirm that every safety invariant and action property catches real broken code paths.

## Sub-features

- `formal-specs` verifies all 11 TLA+ models (`AtomicIndexPublish`, `CacheLifecycleGC`, `HotfixMerge`, `LiveV2Protocol`, `MemoryIpcSnapshot`, `PathContainment`, `PublishAuthSession`, `PublishDeleteLifecycle`, `PublishIdempotency`, `PublishUploadStages`, `SecretFlowSoundness`) with zero invariant or property violations.
- `formal-mutations` injects one targeted defect per invariant and confirms TLC fails with the expected invariant (exit `12`) or action property (exit `13`) name.

## How to get to it (user POV)

- Run `pwsh -NoProfile -File scripts/verify-formal.ps1` from the repository root.

## Driving it with verify-lycheedev.ps1

Preconditions:

- Java (`java`) is on `PATH`.
- `tla2tools.jar` exists at `%LOCALAPPDATA%\lycheedev\tools\tla2tools.jar`.
- `doctor` reported `tla_jar: true`.

- **Run all TLA+ specs and negative mutations.** Execute `pwsh -NoProfile -File .agents/skills/verify-lycheedev/scripts/verify-lycheedev.ps1 drive-formal -ProofDir $ProofDir`. Exit code is `0` and stdout prints `[PASS] formal-verification | specs=11 mutations=48`.
- **Inspect proof.** Read `$ProofDir/formal-verification.json`. Confirm `exit_code: 0`, `specs_passed: 11`, `mutations_caught: 48`, and distinct state counts for all 11 specs.

## Gotchas

- `scripts/verify-formal.ps1` normalizes CRLF to LF before mutating temporary copies, so mutations never touch tracked files in `formal/`.
- If TLC exits `12` with a different invariant name than expected, the mutation broke an earlier invariant listed in the `.cfg` file. Tighten the mutation so it isolates the intended invariant.
- Do not pass `-SkipMutations` when claiming formal verification is complete.
