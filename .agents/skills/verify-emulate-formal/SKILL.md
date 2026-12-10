---
name: verify-emulate-formal
description: Model-check Lychee Dev emulate journal retries, atomic reloads, read-only runs, re-entrant addon loading, screenshot publication, cache cleanup, and SavedVariables persistence and WTF isolation. Use when changing these paths or their CLI verification.
---

# Verify emulate state transitions

Run from the worktree root with JDK 21 on PATH and TLC 2.19 (`tla2tools.jar` in `%LOCALAPPDATA%\lycheedev\tools`, or supply `-TlaJar`).

```powershell
pwsh -NoProfile -File scripts/verify-formal.ps1
```

Expect 16 clean models and 101 named negative proofs (#1–#101). The runner mutates scratch copies and requires the expected TLC exit and property name. Use the pstack `/statechart` skill to read every result. It explains a violation as a shortest path and can diagram bounded state transitions. Pair TLC with [verify-emulate](../verify-emulate/SKILL.md) for release CLI, filesystem, input and renderer evidence.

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

## RenderPipelineState

| Property | User-visible guarantee |
| --- | --- |
| NoStaleHitGrid | Frame geometry, visibility, hierarchy or viewport changes bump `hitEpoch` or invalidate the key so pointer hit-testing never reads a stale `HitGrid`. |
| DirtyLayoutClosureComplete | Incremental dirty-root BFS resolves all dirty roots and their transitive children and anchor dependents before scene emission. |
| AtlasPageNoIdCollision | Persistent GPU text atlas page IDs never collide with uploaded user texture IDs and are invalidated on font reload. |
| BlendPromotionExact | Semi-transparent UI regions (`effective_alpha < 255/255`) promote `Disable` and `AlphaKey` to `Blend` while leaving `Add`, `Mod` and `Mod2x` intact, matching `Wow.exe` (`0x66a987`). |
| PostProcessBypassWhenIdentity | Identity CVar color-correction/colorblind settings skip the extra fullscreen post-process pass; non-identity settings execute it. |

`formal/RenderPipelineState.cfg` checks types and all five properties over `MaxEpoch = 2`, a two-frame parent/dependent chain, two texture IDs, two font generations, all six WoW blend modes and both post-process states. TLC generated **722,521** states, found **34,992** distinct states at depth **12** and emptied its queue.

Mutations #88–#92 omit the `hitEpoch` check on `HitGrid` cache lookup, drop dependent BFS closure during incremental layout, skip atlas page clearing on user texture ID collision, omit `AlphaKey` blend promotion, and force the post-process pass even on identity CVars.

## SavedVariables and WTF isolation

`formal/SavedVarsWtfIsolation.tla` and its matching `.cfg` follow one SavedVariables image from boot through addon edits, Lua `ReloadUI()`, file-watch reloads and shutdown. TLC checks every reachable ordering within the bounds below. The image key is the case-insensitive addon name plus account or character scope. Two stores with the same key supply competing whole images.

| Check | Property and harm if it breaks | Rust implementation |
| --- | --- | --- |
| `TypeOK` | Every image, binding, phase, destination and staging state has a defined value. An unknown value could hide a broken transition from the other checks. | The mode and bindings come from CLI `run`, `start` and `serve_host_args`. The staging states come from `SavedVariables::save_to_dir`. |
| `NeverWriteToGameWtf` | Import leaves WTF unchanged. A temp create or rename must target the validated output directory. A path mix-up could replace the player's real settings. | `SavedVariables::{load_from_wtf_readonly,validate_dir,save_to_dir}`, `check_unlinked`, and `WtfImport::resolve`. |
| `HeadlessRunNeverWrites` | A run may read both stores. Even after Lua requests a reload it creates no temp and leaves the committed file intact. A simulation could otherwise change the next run's input. | CLI `run` scopes read-only mode. Only `serve_host_args` calls `EmulateSession::set_saved_variables_output`. `SavedVariables::save_to_dir` checks read-only mode again. |
| `AtomicWriteNoTornFile` | Only a rename of a fully synced temp publishes the captured image. A crash on either side of `sync_all` before rename preserves the prior file. A partial save could otherwise replace usable settings. | `SavedVariables::save_to_dir` creates an exclusive temp beside the destination, writes it, syncs it, closes it and renames it. |
| `ReloadPreservesInMemoryState` | A successful Lua UI reload seeds the new VM with the image captured after `PLAYER_LOGOUT`. Dropping that image or reusing an older capture loses edits. | `EmulateSession::{service_ui_reload,build_reload_candidate_with_state}` and `WowLuaEnv::capture_all_saved_variables`. |
| `PrecedenceSafeOverWtf` | On boot a matching safe-store image wins. If it is absent, the WTF image survives. Reversing the imports can silently restore an older setting. | CLI `build_session_from_args` calls `EmulateSession::load_saved_variables_wtf_readonly` before `load_saved_variables_dir`. `SavedVariables::import` replaces a matching image. |

**Bounds.** TLC starts from all 16 combinations of two modes, two input bindings and two initial safe-file states (missing or present). For the tracked key a bound WTF input supplies one fixed version. The five image tokens represent absence, WTF, the original safe file and two distinct addon edits. One session has one writer, three destination classes (safe, game, linked) and one temp (absent, partial or synced). Reload, edit and save can repeat. A crash ends the session. The atomicity and reload checks compare successive states, including a rename that publishes identical bytes. TLC generated 1,790 states, found 740 distinct states and emptied the queue.

**Assumptions.** The game roots are detectable, path identities stay fixed from validation through rename, and the filesystem supports same-directory atomic replacement. The model treats a crash as loss of the writer. An orphan temp can remain. Filesystem power-loss recovery below `sync_all`, directory durability after rename, racing filesystem changes, concurrent writers and a transaction across several addon files are outside this check. Image tokens represent serializable data at capture and restore. Addon startup callbacks can subsequently change globals. File watching uses `reload_atomic` and seeds the new VM from its last imported or captured image. It can discard addon edits made since that capture.

Negative proofs #93–#101 redirect a rename into WTF, permit a headless flush, publish a partial temp, change the committed file on crash, discard the captured image, give WTF precedence, admit a linked store, assign an unknown staging state, or reuse stale memory during capture. For #98 the shortest path has two steps. Boot imports the WTF image, then loads the safe file but keeps the WTF image in memory.

### Replay the implementation checks

Run the existing Rust tests when changing reload or file replacement.

```powershell
cargo test -p lychee-emulate --test admin_actions_parity wtf_import_reads_both_scopes_without_writing_back_on_reload -- --exact
cargo test -p lychee-emulate --test savedvars_combat_audio fresh_sessions_restore_both_scopes_and_omit_unserializable_values -- --exact
```

In a scratch copy, change the candidate's `next_state.saved_variables = saved_variables` to assign `Default::default()`. The first test imports account and character values, changes them to 55 and 77, then reloads. With the broken candidate it reads two nil values instead of 55 and 77. The restored implementation retains the edits and the original WTF file bytes. Mutation #97 checks the corresponding model transition. To replay a broken publication, replace `fs::rename(&tmp, path)` with `fs::copy(&tmp, path).and_then(|_| fs::remove_file(&tmp))`. The second test retains a hard link to the old file. In-place copying changes its bytes. Discard each scratch change and rerun its test. For any unexpected failure, compare the shortest path with the code before changing the property.

## Code coverage map

| Implementation | What to compare with the model |
| --- | --- |
| `formal/SavedVarsWtfIsolation.tla` | [SavedVariables and WTF isolation](#savedvariables-and-wtf-isolation) maps each check to its functions. |
| `crates/lychee-emulate/src/saved_vars/mod.rs` | `SavedVariables::{import,load_from_wtf_readonly,load_from_dir,validate_dir,save_to_dir}`, `check_unlinked` and `validate_name` implement the two input layers and validated file replacement. |
| `crates/lychee-emulate/src/session.rs`, `crates/lychee-emulate/src/lua_api/mod.rs` | `EmulateSession::{load_saved_variables_wtf_readonly,load_saved_variables_dir,set_saved_variables_output,save_saved_variables_dir,service_ui_reload,build_reload_candidate_with_state}` and `WowLuaEnv::capture_all_saved_variables` implement capture and restore. Watch calls `reload_atomic` and `build_reload_candidate`. |
| `crates/lychee-cli/src/emulate/mod.rs`, `crates/lychee-cli/src/emulate/wtf.rs` | `build_session_from_args` orders imports. `run` gates writes. `start` validates the store, `WtfImport::resolve` checks overlap, `serve_host_args` binds output and `shutdown_response` captures after logout. |
| `crates/lychee-emulate/src/session.rs` | `build_reload_candidate` constructs an independent environment. `reload_atomic` installs it only on success. |
| `crates/lychee-emulate/src/loader/`, `src/c_api/addons.rs` in the same crate | The loading set admits nested calls. File execution determines when the catalog reports loaded. A later notification or LoadWith follower can report its own error. `loader/bytecode.rs` gates access to the in-memory bytecode pack by policy. |
| `crates/lychee-emulate/src/xml/template.rs`, `crates/lychee-emulate/src/widget/registry/` | XML templates and frame identities belong to the candidate's SimState. `WidgetRegistry` maintains `hit_epoch`, `root_ids` and `dirty_layout_ids()` BFS closure. |
| `crates/lychee-emulate/src/lua_api/mod.rs`, `src/scene_emit/texture.rs` | `SimState::hit_grid()` keys cached hit grids by `(hit_epoch, viewport)`. `scene_emit::texture::blend()` promotes semi-transparent `Disable`/`AlphaKey` to `Blend`. |
| `crates/lychee-emulate-win/src/render/mod.rs`, `src/render/text_runs.rs` | `TextAtlasCache` isolates page IDs from user `upload()` IDs and clears on font reload. `D3D11UiRenderer::render()` bypasses the fullscreen `ps_post` target when `post_process.is_identity()`. |
| `crates/lychee-cli/src/emulate/mod.rs` | `run` scopes read-only mode across boot, data lookup, eval and stepping. Host apply builds a candidate before replacement. Screenshot output invalidates the manifest and publishes it after the PNG. |
| `crates/lychee-cli/src/emulate/source.rs` | `SnapshotSourceLayer::prepared_catalog` can load existing prepared data. Publication requires explicit preparation. |
| `crates/lychee-emulate-win/src/ipc/` | The journal identifies payload conflicts, compares revisions and replays an existing receipt. Pipe identity is bound to the host process. |
| `crates/lychee-cli/src/cache.rs`, `crates/lychee-core/src/path.rs` | Clean scopes operate on managed caches. Emulate cache and state resolve to separate trees. |

Implementation sync base **`f25f7497`**. The coverage includes pending, uncommitted working-tree changes. Advance the hash after the commit, once the mapped functions still match the model and both verification skills pass. TLC explores the model's finite orderings. Real byte contents, Windows writes, native-window input, WARP output and OS crashes require separate evidence.

## Reproduce a break

Copy `RenderPipelineState.tla` and `RenderPipelineState.cfg` to an empty scratch directory. In that copy, remove `cacheEpoch = hitEpoch` from `cacheHit` in `QueryHitGrid` and run TLC with `-workers 1`: TLC exits `12` reporting `Error: Invariant NoStaleHitGrid is violated` on the shortest path (`Init -> QueryHitGrid -> MutateFrameTree -> QueryHitGrid`). Likewise, copying `EmulateSession.tla` and changing `lodLoaded' = ok` to `lodLoaded' = TRUE` in `FinishLod` exits `12` at depth 3. Discard the scratch copy and rerun the full runner. For a new counterexample compare its transitions to the implementation before changing the invariant. Use `/maintain-formal-verification-skill` for a later drift audit.
