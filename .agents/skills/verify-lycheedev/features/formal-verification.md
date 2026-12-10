# Formal verification

Formal verification runs the TLC model checker over every TLA+ specification in `formal/` and executes model-level negative mutation proofs against temporary copies of `formal/*.tla` to confirm that every configured safety invariant and action property catches broken state transitions.

## Sub-features

- `formal-specs` verifies all 14 TLA+ models (`AtomicIndexPublish`, `CacheLifecycleGC`, `DdBackupSharePipeline`, `HotfixMerge`, `LiveInputClockFreshness`, `LiveV2Protocol`, `MemoryIpcSnapshot`, `PathContainment`, `PublishAuthSession`, `PublishDeleteLifecycle`, `PublishIdempotency`, `PublishUploadStages`, `SecretFlowSoundness`, `SourceContextLookup`) with zero invariant or action-property violations.
- `formal-mutations` injects 88 targeted model-level defects into temporary copies of `formal/*.tla` and confirms TLC fails with the expected invariant or action property name. `TypeOK` boilerplate invariants are checked during clean runs and do not have dedicated negative mutations.

## How to get to it (user POV)

- Run `pwsh -NoProfile -File scripts/verify-formal.ps1` (optional `-TlaJar <path>`) from the repository root.

## Driving it with verify-lycheedev.ps1

Preconditions:

- Java (`java`) is on `PATH` and `doctor` reports `java_present: true`.
- `tla2tools.jar` exists at `%LOCALAPPDATA%\lycheedev\tools\tla2tools.jar` or `%LOCALAPPDATA%\wewe\tools\tla2tools.jar` (or is passed via `-TlaJar`), and `doctor` reports `tla_jar: true`.
- Sync baseline audited at `af8626d2` (`fix(publish): resolve DD submission evidence after merging local media URLs`, based on `8bcf216c`).

- **Run all TLA+ specs and negative mutations.** Execute `pwsh -NoProfile -File .agents/skills/verify-lycheedev/scripts/verify-lycheedev.ps1 drive-formal -ProofDir $ProofDir` (add `-TlaJar <path>` if needed). On a clean codebase, exit code is `0` and stdout prints `[PASS] formal-verification | specs=14 mutations=88`.
- **Inspect proof.** Read `$ProofDir/formal-verification.json`. Confirm `exit_code: 0`, `specs_passed: 14`, `mutations_caught: 88`, distinct state counts in `spec_lines`, and every mutation line in `mutation_lines`.

## Gotchas

- `scripts/verify-formal.ps1` normalizes CRLF to LF before mutating temporary copies in `%TEMP%`, so mutations test TLA+ model assertions without touching tracked files in `formal/` or Rust source files.
- `drive-formal` fails if `verify-formal.ps1` exits non-zero or reports `0` specs or `0` mutations.
- If a truthful model update causes TLC to fail on current product code (for example `CacheLifecycleGC::CleanAllClearsManagedCache`, `PathContainment::NeverWritesInsideGameRoot`, or `SecretFlowSoundness::NoSilentSecretDrop`), do not weaken the property to make `drive-formal` pass; fix the underlying product bug and then re-verify.
- If TLC exits `12` with a different invariant name than expected during a mutation run, the mutation broke an earlier invariant listed in the `.cfg` file. Tighten the mutation so it isolates the intended invariant.
- Do not pass `-SkipMutations` when claiming formal verification is complete.
