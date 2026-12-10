---
name: verify-emulate-formal
description: Model-check Lychee Dev emulate journal retries, atomic reloads, read-only runs, re-entrant addon loading, screenshot publication and cache cleanup. Use when changing these paths or their CLI verification.
---

# Verify emulate state transitions

Run from the worktree root with JDK 21 on PATH and TLC 2.19 (`tla2tools.jar` in `%LOCALAPPDATA%\lycheedev\tools`, or supply `-TlaJar`).

```powershell
pwsh -NoProfile -File scripts/verify-formal.ps1
```

Expect 14 clean models and 87 named negative proofs (#1–#87). The runner mutates scratch copies and requires the expected TLC exit and property name. Use the pstack [/statechart](../statechart/SKILL.md) skill to read every result. It explains a violation as a shortest path and can diagram bounded state transitions. Pair TLC with [verify-emulate](../verify-emulate/SKILL.md) for release CLI, filesystem, input and renderer evidence.

## EmulateSession

| Property | User-visible guarantee |
| --- | --- |
| AtMostOnceCommit | A repeated request ID cannot run the action twice. |
| NoConflictingPayloadCommit | A request ID that already has an intent can commit only its original payload. |
| NoAckWithoutCommit | A client receiving an acknowledgement can rely on a committed request. |
| StaleRevisionRejected | An apply based on an old journal revision cannot overwrite another change. |
| HotReloadAtomicSwap | A rejected reload keeps the current generation. Host and generation checks guard model commits. |
| ScreenshotManifestNeverTorn | While a PNG path is being reused the old manifest is invalidated. Every published manifest refers to a matching PNG revision. |
| FailedReloadZeroLeakage | Candidate XML templates and widgets remain private until a successful swap. Discarding a candidate preserves the active owners and generation. |
| ReadOnlyRunZeroDiskWrites | Both a disabled cache and a read-only cache miss leave the run's write count at zero. |
| FailedLodNeverMarkedLoaded | A nested load may see an addon in progress. Only a successful outer load publishes it as loaded. |

`formal/EmulateSession.cfg` checks types and all nine properties over two request IDs, payloads, host identities and generations, revisions 0–2, one candidate VM, one on-demand addon and hit/miss cache lookups. Store owners represent the XML template table and widget registry. The committed-generation reference advances only when the candidate is installed. For `12ef179b` plus these verification changes TLC generated **190,909** states, found **15,384** distinct states and emptied its queue.

Mutations #79–#84 cover double commit, early ACK, stale revision, failed generation swap and two publication orderings. #85 publishes the discarded candidate's stores. #86 writes a read-only miss. #87 marks an unsuccessful load complete. The original-payload check also runs in the release slice via a conflicting retry.

## CacheLifecycleGC

| Property | Guarantee |
| --- | --- |
| StateNeverTouched | Cache deletion preserves durable live, publish and emulate state. |
| NoLiveRootDeleted | Pruning preserves the reachable objects present at lock acquisition. |
| NoConcurrentDeleteWhileReading | Destructive phases hold the cache lock and exclude active readers. |
| GcErrorAbortsDelete | Scanning and scan failure preserve the pre-prune disk image. |
| CleanRetiresRoots | Remaining registry roots refer to objects still present. |
| ScanChecksDisk | Each reachable object exists when sweeping starts. |
| PreCutoverNeverSweeps | A missing or unknown registry blocks pruning. |
| CleanAllClearsManagedCache | Successful clean-all removes every managed cache class. |
| UnrelatedCleanNeverFabricatesRegistry | Cleaning DBDs cannot create a previously unknown registry. |

`formal/CacheLifecycleGC.cfg` checks these properties and types with up to two readers and the finite object and state paths listed in the model. TLC generated **157,265** states and found **30,440** distinct states. #78 deletes durable emulate state via cache cleanup.

## Code coverage map

| Implementation | What to compare with the model |
| --- | --- |
| `crates/lychee-emulate/src/session.rs` | `build_reload_candidate` constructs an independent environment. `reload_atomic` installs it only on success. |
| `crates/lychee-emulate/src/loader/`, `src/c_api/addons.rs` in the same crate | The loading set admits nested calls. File execution determines when the catalog reports loaded. A later notification or LoadWith follower can report its own error. `loader/bytecode.rs` gates access to the in-memory bytecode pack by policy. |
| `crates/lychee-emulate/src/xml/template.rs`, `crates/lychee-emulate/src/widget/registry/` | XML templates and frame identities belong to the candidate's SimState. |
| `crates/lychee-cli/src/emulate/mod.rs` | `run` scopes read-only mode across boot, data lookup, eval and stepping. Host apply builds a candidate before replacement. Screenshot output invalidates the manifest and publishes it after the PNG. |
| `crates/lychee-cli/src/emulate/source.rs` | `SnapshotSourceLayer::prepared_catalog` can load existing prepared data. Publication requires explicit preparation. |
| `crates/lychee-emulate-win/src/ipc/` | The journal identifies payload conflicts, compares revisions and replays an existing receipt. Pipe identity is bound to the host process. |
| `crates/lychee-cli/src/cache.rs`, `crates/lychee-core/src/path.rs` | Clean scopes operate on managed caches. Emulate cache and state resolve to separate trees. |

Implementation sync commit **`12ef179b`**. Advance it after reviewing every affected transition against the code and rerunning both skills. TLC explores the model's finite orderings. Real byte contents, Windows writes, native-window input, WARP output and OS crashes require separate evidence.

## Reproduce a break

Copy `EmulateSession.tla` and its config to an empty scratch directory. In that copy, change `lodLoaded' = ok` to `lodLoaded' = TRUE` in `FinishLod`. Run TLC there with one worker. The observed trace starts unloaded, enters loading, then finishes with `lodLoaded = TRUE` and `lodSucceeded = FALSE`. TLC 2.19 exited 12 at depth 3 after generating 278 states and finding 109 distinct states. Discard the scratch copy and rerun the full runner. For a new counterexample compare its transitions to the implementation before changing the invariant. Use `/maintain-formal-verification-skill` for a later drift audit.
