---
name: verify-emulate-formal
description: Model-check Lychee Dev emulate journal retries, atomic reloads, read-only runs, re-entrant addon loading, screenshot publication, cache cleanup, SavedVariables isolation, cache provenance, incremental layout, and the nonblocking WinMM audio ring. Use when changing these paths or their CLI verification.
---

# Verify emulate state transitions

Run from the worktree root with JDK 21 on PATH and TLC 2.19 (`tla2tools.jar` in `%LOCALAPPDATA%\lycheedev\tools`, or supply `-TlaJar`).

```powershell
pwsh -NoProfile -File scripts/verify-formal.ps1
```

Expect 19 clean models and 131 named negative proofs. Read the cache implementation findings below before using a green run as evidence for Rust. The runner mutates scratch copies and requires the expected TLC exit and property name. Use the pstack `/statechart` skill to read every result. It explains a violation as a shortest path and can diagram bounded state transitions. Pair TLC with [verify-emulate](../verify-emulate/SKILL.md) for release CLI, filesystem, input and renderer evidence.

## Model coverage

Six models cover the emulator directly. `EmulateSession` checks request replay and VM swaps, `RenderPipelineState` checks scene and hit-grid publication, and `SavedVarsWtfIsolation` checks player settings. `EmulateCacheCoherence`, `IncrementalLayoutConvergence` and `AudioRingLifecycle` check cache provenance, resolved geometry and ownership of audio buffers. Their properties and Rust functions appear below. Every configuration also checks `TypeOK`, which catches invalid phases, IDs and values before they can invalidate a result.

The other 13 models run in the same command. Each configuration links to the bounds and exact property names. State counts are generated / distinct for the checked-in bounds.

| Model | Bounds, property and harm | Implementation | States |
| --- | --- | --- | ---: |
| [AtomicIndexPublish](../../../formal/AtomicIndexPublish.cfg) | Two readers, two writers and two archive digests. Only a verified archive becomes visible. Conflicting publishers cannot report the wrong winner or leave scratch files. | [lychee-source/src/index.rs](../../../crates/lychee-source/src/index.rs), Snapshot::publish, SnapshotFile::open_full, verify_symbol_map. | 22,705 / 6,178 |
| [CacheLifecycleGC](../../../formal/CacheLifecycleGC.cfg) | Two readers, two builds, one snapshot and a shared blob. Cleaning preserves durable state and live roots. A failed scan or unknown registry cannot authorize a sweep. | [lychee-cli/src/cache.rs](../../../crates/lychee-cli/src/cache.rs), prune and clean, with lychee-data/src/cdn.rs and lychee-source/src/ops/validate.rs. | 157,265 / 30,440 |
| [HotfixMerge](../../../formal/HotfixMerge.cfg) | Two IDs and two pushes. Ranged output must match the reference rows in value and order, including NotPublic and tombstones. A wrong merge changes game data. | [lychee-data/src/hotfix.rs](../../../crates/lychee-data/src/hotfix.rs), Overlay::merge_with and lychee-data/src/db2.rs range_rows. | 24,576 / 18,432 |
| [LiveInputClockFreshness](../../../formal/LiveInputClockFreshness.cfg) | Two runtimes, host tick up to 6, age/ahead limits 2/1, sequence up to 4. Stalls, regressions and a runtime change must not make stale input look fresh. | [lychee-live/src/protocol.rs](../../../crates/lychee-live/src/protocol.rs), InputClock and InputSample::fresh_at_with_offset. | 159,596 / 47,256 |
| [LiveV2Protocol](../../../formal/LiveV2Protocol.cfg) | Three operations, five challenges, two stored bodies. A submitted or uncertain operation cannot replay, challenge consumption is single-use, input hooks release and doctor preserves the connection. | [lychee-live/src/channel.rs](../../../crates/lychee-live/src/channel.rs), journal.rs, delivery.rs, desktop.rs and doctor.rs in the same crate. | 3,252 / 1,322 |
| [MemoryIpcSnapshot](../../../formal/MemoryIpcSnapshot.cfg) | Two runtimes, two tickets, sequence limit 3. Only a coherent receipt for the requested ticket is accepted. The sequence stops before wrap. | [lychee-live/src/memory.rs](../../../crates/lychee-live/src/memory.rs), addon/Bridge/MemoryProtocol.lua and InputState.lua supply the producer. | 10,951 / 2,901 |
| [PathContainment](../../../formal/PathContainment.cfg) | Six path classes and three writers. Validation excludes game and state paths. Failure before replacement preserves the destination and removes staging files. | [lychee-core/src/path.rs](../../../crates/lychee-core/src/path.rs), safe_output_path and replace_output, lychee-source/src/ops/validate.rs and lychee-data/src/remote.rs. | 49 / 28 |
| [PublishAuthSession](../../../formal/PublishAuthSession.cfg) | Two account slots and one modeled operation. Only confirmed credentials reach their verified account. Renewal, catalog and planning cannot trigger remote replay or corrupt login state. | [lychee-publish/src/session.rs](../../../crates/lychee-publish/src/session.rs), SessionStore::{save,renew}, lychee-cli/src/publish/auth.rs and publish.rs. | 571,393 / 55,296 |
| [PublishDeleteLifecycle](../../../formal/PublishDeleteLifecycle.cfg) | One backup and one referencing share. Delete requires reference checks, list absence and detail confirmation. Uncertain delete cannot repeat or resurrect the item. | [lychee-publish/src/engine.rs](../../../crates/lychee-publish/src/engine.rs), PublishEngine::{delete,status}, platforms/{dd,blackbox,modus}.rs readback_delete. | 26 / 15 |
| [PublishIdempotency](../../../formal/PublishIdempotency.cfg) | Two operations. Persisted intent precedes the remote write, rejection is terminal, and read-only plan/catalog cannot change the journal. This prevents duplicate releases and unsafe deletes. | [lychee-publish/src/engine.rs](../../../crates/lychee-publish/src/engine.rs), PublishEngine::{run,resume,delete,status} and lychee-cli/src/publish.rs. | 1,697 / 384 |
| [PublishUploadStages](../../../formal/PublishUploadStages.cfg) | Two operations. Archive and media uploads precede registration. One matching remote landing verifies the receipt. Failed or ambiguous attempts cannot fabricate a release. | [lychee-publish/src/engine.rs](../../../crates/lychee-publish/src/engine.rs), platforms/{dd,blackbox,modus}.rs in lychee-publish/src. | 4,953 / 1,458 |
| [SecretFlowSoundness](../../../formal/SecretFlowSoundness.cfg) | Two receivers and three abstract taint values. A guard, branch, repeated local or unknown call cannot silently hide a potential secret from a restricted sink. | [lychee-wow-lua/src/flow.rs](../../../crates/lychee-wow-lua/src/flow.rs), expression, deferred registration and sink analysis. | 248 / 25 |
| [SourceContextLookup](../../../formal/SourceContextLookup.cfg) | Boolean source availability and zero to two bare matches. Exact type and snapshot precedence, valid aliases and distinguishable JSON outcomes prevent fuzzy results from being reported as exact. | [lychee-source/src/ops/context.rs](../../../crates/lychee-source/src/ops/context.rs), resolve_context, ops.rs resolve_alias, lychee-wow-lua/src/builtins.rs. | 1,192 / 808 |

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

## SavedVarsWtfIsolation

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

**Assumptions.** The game roots are detectable, path identities stay fixed from validation through rename, and the filesystem supports same-directory atomic replacement. The model treats a crash as loss of the writer. An orphan temp can remain. Filesystem power-loss recovery below `sync_all`, directory durability after rename, racing filesystem changes, concurrent writers and a transaction across several addon files are outside this check. Image tokens represent serializable data at capture and restore. Addon startup callbacks can subsequently change globals. File watching calls `reload_atomic`. In the inspected worktree, `build_reload_candidate` captures current in-memory values before constructing the new VM.

Negative proofs #93–#101 redirect a rename into WTF, permit a headless flush, publish a partial temp, change the committed file on crash, discard the captured image, give WTF precedence, admit a linked store, assign an unknown staging state, or reuse stale memory during capture. For #98 the shortest path has two steps. Boot imports the WTF image, then loads the safe file but keeps the WTF image in memory.

### Replay the implementation checks

Run the existing Rust tests when changing reload or file replacement.

```powershell
cargo test -p lychee-emulate --test admin_actions_parity wtf_import_reads_both_scopes_without_writing_back_on_reload -- --exact
cargo test -p lychee-emulate --test savedvars_combat_audio fresh_sessions_restore_both_scopes_and_omit_unserializable_values -- --exact
```

In a scratch copy, change the candidate's `next_state.saved_variables = saved_variables` to assign `Default::default()`. The first test imports account and character values, changes them to 55 and 77, then reloads. With the broken candidate it reads two nil values instead of 55 and 77. The restored implementation retains the edits and the original WTF file bytes. Mutation #97 checks the corresponding model transition. To replay a broken publication, replace `fs::rename(&tmp, path)` with `fs::copy(&tmp, path).and_then(|_| fs::remove_file(&tmp))`. The second test retains a hard link to the old file. In-place copying changes its bytes. Discard each scratch change and rerun its test. For any unexpected failure, compare the shortest path with the code before changing the property.

## EmulateCacheCoherence

TLC tracks the key requested at lookup time, the cache filename and the identity of the bytes in the file separately. The installed source becomes active at boot or a successful generation swap. The positive model describes the target protocol for refreshing a provider. [Model](../../../formal/EmulateCacheCoherence.tla)

| Property | Guarantee and harm |
| --- | --- |
| `NoStaleCacheHit` | Projection, Lua and XML hits must match the active build key, hotfix signature and content hash. A mismatched projection can serve old game rows after reload. |
| `HeadlessRunNeverWritesCache` | A run may populate private memory on a miss. Creating even a temporary file would mutate the next invocation's inputs. CLI `run`, `boot_session`, `persist_compiled_packs` and `write_cache` enforce write policy. |
| `AtomicCachePublish` | The final path exposes the old or complete new file through staging, sync, rename and writer crashes. `lychee_core::replace_output` writes and flushes a sibling temp, syncs it and persists it. |
| `CorruptCacheSafeFallback` | Truncation or a bad checksum leads back to source. `read_projection` checks magic, digest, decoding and trailing input. Pack loaders check envelopes and lengths. Unloadable Lua bytes and invalid lazily decoded XML are rebuilt. |
| `CrossGenerationNoLiveValueLeak` | A candidate can share immutable Lua bytes and XML records. It creates fresh VM closures and template/widget state. Sharing a live closure or table would bind addon code to the previous environment. See `seed_bytecode` and `build_reload_candidate_with_state`. |

**Bounds.** Three commands, three artifact kinds, one memory entry, one tracked file and one writer. Four identities cover the base and a change to each of its three components. Damage, crash, read, publish and reload may repeat. The model assumes distinguishable hashes, consistent input during one lookup/load and atomic same-directory replacement. An orphan temp is invisible to readers. Parser internals, power loss and concurrent writers lie outside this proof. TLC generated **1,499,921** states, **178,560** distinct, depth **23**. #102–110 and #129–130 exercise all properties, including `TypeOK`. [Configuration](../../../formal/EmulateCacheCoherence.cfg), [command policy](../../../crates/lychee-cli/src/emulate/mod.rs), [atomic replacement](../../../crates/lychee-core/src/path.rs)

### Cache implementation findings (resolved)

1. **Reload of a warm projection (#102 — FIXED).** TLC caught a 4-step counterexample where `build_reload_candidate_with_state` cloned the same `OnceLock`-backed `ClientDataProvider` across reload after a hotfix/build update. Fixed by adding `DataProvider::refresh_for_reload` and constructing a fresh `ClientDataProvider` at each generation boundary (`session.rs` + `cache.rs`). Mutation #102 remains in `scripts/verify-formal.ps1` as a permanent regression guard.
2. **Disk projection identity (#130 — FIXED).** TLC caught a metadata-only collision when a small input file (DBD, `db2-ids.json`, `WoW.txt`) was replaced preserving byte length and mtime. Fixed in `projection_path` (`cache.rs`) by BLAKE3-hashing the actual contents of every regular input file (`meta.is_file()`), leaving metadata stamping only for the `Data/data` directory. Stability between path hashing and `load_db` reads remains a proof assumption.
3. **Immutable pack provenance (#129 — documented).** The namespace includes channel, snapshot commit, boot scope and ABIs. Lua keys include path and source bytes. XML keys include text, with a further intrinsic-alias check for parsed nodes. Identical inputs safely reuse the same compiled result after a game build or hotfix change; #129 documents where literal three-field provenance rejects that reuse without any incorrect instructions or AST. [Boot binding](../../../crates/lychee-cli/src/emulate/mod.rs), [Lua](../../../crates/lychee-emulate/src/loader/bytecode.rs), [XML](../../../crates/lychee-emulate/src/loader/xml_stream.rs)

## IncrementalLayoutConvergence

The allocator and geometry checks share an ID boundary. Layout consumes registered IDs and leaves their storage ownership unchanged, so the checker explores those two state spaces independently. Each completed incremental pass is compared with a separate closed-form full-layout result. [Model](../../../formal/IncrementalLayoutConvergence.tla)

| Property | Guarantee and harm |
| --- | --- |
| `NoStaleVisibleRect` | A dirty parent or anchor reaches every displayed dependent. A viewport change rebuilds the visible tree. A reparent, anchor edit or reveal must not leave an old position or width on screen. See `mark_rect_dirty`, `collect_dirty_layout_ids`, `clear_all_layout_rects` and `scene_emit::resolve_layout`. |
| `CycleAlwaysTerminates` | When A stretches to B and B stretches to A, recursive re-entry returns the zero-rect sentinel. A separate step bound detects another expansion beyond the number of frames. Rust inserts `missing_frame_layout()` before descent in `compute_frame_rect_cached`. |
| `SlotNeverAliased` | IDs advance monotonically. The dense and overflow stores are disjoint, and a retired handle cannot name a new frame. See `WidgetRegistry::register` and `WidgetArena::{insert,get}`. |
| `SizeChangeFiresOncePerChange` | `note_layout_size` updates `reported_size` on a size delta. A set coalesces changes before dispatch. `take_size_change` and `drain_size_changes` consume notifications. Dispatch is checked against an independent history of measured widths so a duplicate callback cannot run addon code twice. |

**Bounds.** Three IDs, two dense and one overflow. Rust switches at `1 << 20`. The graph has a viewport root and two script-capable frames. The third can change parent, anchor or visibility. Two widths, two offsets and a two-frame cycle exercise one axis. Repeated resolves and per-ID callbacks may interleave with edits. Integer widths represent differences above Rust's `1e-3` noise threshold. Other anchor equations, float rounding, deep acyclic stacks and ID wrap lie outside the bound. Rust currently has no single-widget removal API. `Retire` tests an extra hole in the allocator. TLC generated **423,529** states, **49,871** distinct, depth **18**. #111–118 and #131 exercise all five properties, including overwriting a still-live allocation. [Arena](../../../crates/lychee-emulate/src/widget/registry/arena.rs), [registry](../../../crates/lychee-emulate/src/widget/registry/mod.rs), [size callbacks](../../../crates/lychee-emulate/src/widget/registry/size_changes.rs), [resolver](../../../crates/lychee-emulate/src/layout.rs), [layout pass](../../../crates/lychee-emulate/src/scene_emit/mod.rs)

## AudioRingLifecycle

The command FIFO, decoder and mixer form one projection. The WinMM owner forms another. The latter accepts render demand, driver completions, idle/stop-all teardown and shutdown. This allows all three buffers and partial driver failure to be checked independently of clip durations. [Model](../../../formal/AudioRingLifecycle.tla)

| Property | Guarantee and harm |
| --- | --- |
| `UiThreadNeverBlocks` | `AudioEngine::{play_bytes,stop,stop_all}` can return in a single modeled enqueue attempt. The property checks that the action stays enabled when the channel is full. A full queue can drop a command. Waiting for space would stall UI input. |
| `VoiceCountBounded` | `MixerState::play` evicts the oldest active voice at capacity. Both the count and eviction order are checked. Losing a newer voice would cut off the wrong sound. |
| `StoppedHandleNeverMixes` | After the worker processes Stop, `run_mixer` removes its handle from pending, decoding and active work. `mix_into` can add no further samples for it. Samples already sent to the driver may finish playing. |
| `NoUseAfterFreeWaveHdr` | `WaveOut::fill` refills a fresh prepared or returned slot. An outstanding write owns its samples. Drop resets, unprepares the successfully prepared prefix and retains the ring if any unprepare fails. The lifetime check includes failed cleanup. |
| `NoHandleLeakOnCleanReset` / `NoHandleLeakOnShutdown` | Successful reset, unprepare and close leave the device closed and all slots free at release and join. `AudioEngine::drop` sets the shutdown flag and attempts a wakeup. If the send sees Full, the receiver already has work to wake it. |

**Bounds.** Three active voices stand for 16, four distinct handles reach eviction, and FIFO capacity two stands for 64. One queued play leaves space for control. Pending plays have their own oldest-eviction queue and one decoder. The model tracks three physical ring slots, the write cursor, prepare/unprepare order and asynchronous completion. A failed open or write silences mixer voices. A failed unreleased ring remains observable through shutdown. The model checks one such allocation, one handle generation before wrap, and logical UI admission. Allocation time, OS scheduling, device latency, decoded sample values and eventual completion of the blocking join are outside the proof. `SoundAssetResolver::tick` checks the generation and pending handle of loaded assets. [Lua requests](../../../crates/lychee-emulate/src/c_api/game_rules.rs), [host delivery](../../../crates/lychee-cli/src/emulate/sound.rs), [mixer and driver](../../../crates/lychee-emulate-win/src/audio.rs)

**Driver contract.** A returned PCM buffer can reuse its prepared header. Unprepare is required before freeing its storage. If unprepare fails, Rust deliberately retains the allocation. If close fails, the device can remain open. Removing the successful-cleanup precondition in a scratch model produced TLC exit **12**. The device opens, Drop runs, close fails, and the owner returns with the handle still open. The unconditional buffer-lifetime check still applies. The positive run generated **213,663** states, **50,325** distinct, depth **22**. #119–128 cover all properties including blocked sends, omitted cancellation, and freeing retained storage. [WinMM write](https://learn.microsoft.com/en-us/windows/win32/api/mmeapi/nf-mmeapi-waveoutwrite), [unprepare](https://learn.microsoft.com/en-us/windows/win32/api/mmeapi/nf-mmeapi-waveoutunprepareheader), [close](https://learn.microsoft.com/en-us/windows/win32/api/mmeapi/nf-mmeapi-waveoutclose)

## Code coverage map

| Implementation | What to compare with the model |
| --- | --- |
| `formal/SavedVarsWtfIsolation.tla` | [SavedVariables and WTF isolation](#savedvarswtfisolation) maps each check to its functions. |
| `crates/lychee-emulate/src/saved_vars/mod.rs` | `SavedVariables::{import,load_from_wtf_readonly,load_from_dir,validate_dir,save_to_dir}`, `check_unlinked` and `validate_name` implement the two input layers and validated file replacement. |
| `crates/lychee-emulate/src/session.rs`, `crates/lychee-emulate/src/lua_api/mod.rs` | `EmulateSession::{load_saved_variables_wtf_readonly,load_saved_variables_dir,set_saved_variables_output,save_saved_variables_dir,service_ui_reload,build_reload_candidate_with_state}` and `WowLuaEnv::capture_all_saved_variables` implement capture and restore. Watch calls `reload_atomic` and `build_reload_candidate`. |
| `crates/lychee-cli/src/emulate/{mod,host,wtf}.rs` | `build_session_from_args` orders imports. `run` gates writes. `start` validates the store, `WtfImport::resolve` checks overlap, `serve_host_args` binds output and `shutdown_response` captures after logout. |
| `crates/lychee-emulate/src/session.rs` | `build_reload_candidate` constructs an independent environment. `reload_atomic` installs it only on success. |
| `crates/lychee-emulate/src/loader/`, `src/c_api/addons.rs` in the same crate | The loading set admits nested calls. File execution determines when the catalog reports loaded. A later notification or LoadWith follower can report its own error. `loader/bytecode.rs` gates access to the in-memory bytecode pack by policy. |
| `crates/lychee-emulate/src/xml/template.rs`, `crates/lychee-emulate/src/widget/registry/` | XML templates and frame identities belong to the candidate's SimState. `WidgetRegistry` maintains `hit_epoch`, `root_ids` and `dirty_layout_ids()` BFS closure. |
| `crates/lychee-emulate/src/lua_api/mod.rs`, `src/scene_emit/texture.rs` | `SimState::hit_grid()` keys cached hit grids by `(hit_epoch, viewport)`. `scene_emit::texture::blend()` promotes semi-transparent `Disable`/`AlphaKey` to `Blend`. |
| `crates/lychee-emulate-win/src/render/mod.rs`, `src/render/text_runs.rs` | `TextAtlasCache` isolates page IDs from user `upload()` IDs and clears on font reload. `D3D11UiRenderer::render()` bypasses the fullscreen `ps_post` target when `post_process.is_identity()`. |
| `crates/lychee-cli/src/emulate/{mod,host}.rs` | `run` scopes read-only mode across boot, data lookup, eval and stepping. Host apply builds a candidate before replacement. Screenshot output invalidates the manifest and publishes it after the PNG. |
| `crates/lychee-cli/src/emulate/source.rs` | `SnapshotSourceLayer::prepared_catalog` can load existing prepared data. Publication requires explicit preparation. |
| `crates/lychee-emulate-win/src/ipc/` | The journal identifies payload conflicts, compares revisions and replays an existing receipt. Pipe identity is bound to the host process. |
| `crates/lychee-cli/src/cache.rs`, `crates/lychee-core/src/path.rs` | Clean scopes operate on managed caches. Emulate cache and state resolve to separate trees. |

Implementation inspection base **`4cf95e91d321`**. The three new models were mapped to that working tree on 2026-12-11. The earlier SavedVariables proof was last synchronized at `f25f7497`. The coverage includes pending, uncommitted working-tree changes. Advance the hash after the commit, once the mapped functions still match the model and both verification skills pass. TLC explores the model's finite orderings. Real byte contents, Windows writes, native-window input, WARP output and OS crashes require separate evidence.

## Reproduce a break

Copy `RenderPipelineState.tla` and `RenderPipelineState.cfg` to an empty scratch directory. In that copy, remove `cacheEpoch = hitEpoch` from `cacheHit` in `QueryHitGrid` and run TLC with `-workers 1`: TLC exits `12` reporting `Error: Invariant NoStaleHitGrid is violated` on the shortest path (`Init -> QueryHitGrid -> MutateFrameTree -> QueryHitGrid`). Likewise, copying `EmulateSession.tla` and changing `lodLoaded' = ok` to `lodLoaded' = TRUE` in `FinishLod` exits `12` at depth 3. Discard the scratch copy and rerun the full runner. For a new counterexample compare its transitions to the implementation before changing the invariant. Use `/maintain-formal-verification-skill` for a later drift audit.
