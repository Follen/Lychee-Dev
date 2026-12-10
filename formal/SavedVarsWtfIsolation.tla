------------------------- MODULE SavedVarsWtfIsolation -------------------------
\* One (case-folded addon, account/character scope) image. "empty" means no
\* image. Distinct tokens let TLC distinguish two unsaved addon edits.
WtfInitialVersion == "wtf"
Versions == {"empty", WtfInitialVersion, "safe", "editA", "editB"}

VARIABLES mode, wtfBound, safeStoreBound, InitialSafeDisk,
          phase, wtfDisk, safeDisk, stagingTmp, writeTarget, memState, savedImage

bindings == <<mode, wtfBound, safeStoreBound, InitialSafeDisk>>
disks == <<wtfDisk, safeDisk>>
ioState == <<disks, stagingTmp, writeTarget>>
vars == <<bindings, phase, ioState, memState, savedImage>>

Ready == {"initial", "active", "reloaded"}
Saving == {"reloading", "stopping"}
AfterRename == {"reloadSaved", "stopSaved"}
Terminal == {"stopped", "crashed"}
Targets == {"safe", "game", "linked"}

TypeOK ==
    /\ mode \in {"run", "start"}
    /\ wtfBound \in BOOLEAN /\ safeStoreBound \in BOOLEAN
    /\ InitialSafeDisk \in {"empty", "safe"}
    /\ phase \in {"boot", "wtfLoaded"} \cup Ready \cup Saving \cup AfterRename \cup Terminal
    /\ wtfDisk \in Versions /\ safeDisk \in Versions
    /\ stagingTmp \in {"none", "partial", "synced"}
    /\ writeTarget \in {"none"} \cup Targets
    /\ memState \in Versions /\ savedImage \in Versions

Init ==
    /\ mode \in {"run", "start"}
    /\ wtfBound \in BOOLEAN /\ safeStoreBound \in BOOLEAN
    /\ InitialSafeDisk \in {"empty", "safe"}
    /\ phase = "boot"
    /\ wtfDisk = WtfInitialVersion /\ safeDisk = InitialSafeDisk
    /\ stagingTmp = "none" /\ writeTarget = "none"
    /\ memState = "empty" /\ savedImage = "empty"

\* build_session_from_args imports each source before the addon restores its
\* globals. import replaces one whole image on a matching addon/scope key.
ImportWtf ==
    /\ phase = "boot"
    /\ savedImage' = IF wtfBound THEN wtfDisk ELSE "empty"
    /\ phase' = "wtfLoaded"
    /\ UNCHANGED <<bindings, ioState, memState>>

LoadInitial ==
    /\ phase = "wtfLoaded"
    /\ LET image == IF safeStoreBound /\ safeDisk # "empty" THEN safeDisk ELSE savedImage IN
       /\ savedImage' = image /\ memState' = image
    /\ phase' = "initial"
    /\ UNCHANGED <<bindings, ioState>>

AddonMutate ==
    /\ phase \in Ready
    /\ memState' \in {"editA", "editB"} \ {memState}
    /\ phase' = "active"
    /\ UNCHANGED <<bindings, ioState, savedImage>>

\* service_ui_reload and shutdown_response capture after PLAYER_LOGOUT.
\* A token stands for the serializable image at that boundary.
RequestReloadUI ==
    /\ phase \in Ready
    /\ savedImage' = memState
    /\ phase' = "reloading"
    /\ UNCHANGED <<bindings, ioState, memState>>

RequestStop ==
    /\ phase \in Ready
    /\ phase' = "stopping"
    /\ savedImage' = IF mode = "start" /\ safeStoreBound THEN memState ELSE savedImage
    /\ UNCHANGED <<bindings, ioState, memState>>

\* Only serve_host_args binds an output; run also scopes is_read_only_mode.
\* save_to_dir skips empty images. Neither guard constrains read-only input.
CanFlush == mode = "start" /\ safeStoreBound
NeedsWrite == CanFlush /\ savedImage # "empty"
AwaitingOpen == phase \in Saving /\ NeedsWrite /\ stagingTmp = "none"

\* validate_dir, validate_name, safe_output_path and check_unlinked precede
\* create_new. writeTarget records the most recent tmp or rename destination.
Admits(target) == target = "safe"
BeginSaveTmp(target) ==
    /\ AwaitingOpen /\ Admits(target)
    /\ stagingTmp' = "partial" /\ writeTarget' = target
    /\ UNCHANGED <<bindings, disks, phase, memState, savedImage>>

\* An already invalid path at validation makes save_to_dir return an error.
\* On rejection no tmp or candidate is published. The host can retry or exit.
ExternalSymlinkOrGameRootAttempt ==
    \E target \in {"linked", "game"} :
        IF Admits(target) THEN BeginSaveTmp(target)
        ELSE /\ AwaitingOpen
             /\ phase' \in {"active", "stopped"}
             /\ UNCHANGED <<bindings, ioState, memState, savedImage>>

SyncTmp ==
    /\ phase \in Saving /\ stagingTmp = "partial"
    /\ stagingTmp' = "synced"
    /\ UNCHANGED <<bindings, disks, writeTarget, phase, memState, savedImage>>

CommitRename ==
    /\ phase \in Saving /\ stagingTmp = "synced"
    /\ LET dest == writeTarget IN
       /\ writeTarget' = dest
       /\ safeDisk' = IF dest = "safe" THEN savedImage ELSE safeDisk
       /\ wtfDisk' = IF dest = "game" THEN savedImage ELSE wtfDisk
    /\ stagingTmp' = "none"
    /\ phase' = IF phase = "reloading" THEN "reloadSaved" ELSE "stopSaved"
    /\ UNCHANGED <<bindings, memState, savedImage>>

\* A process can die before or after sync_all, before rename. "none" means
\* no live writer owns the tmp. A killed process can leave an orphan on disk.
CrashDuringWrite ==
    /\ phase \in Saving /\ stagingTmp \in {"partial", "synced"}
    /\ phase' = "crashed" /\ stagingTmp' = "none"
    /\ UNCHANGED <<bindings, disks, writeTarget, memState, savedImage>>

FinishReloadSwap ==
    /\ phase = "reloadSaved" \/ (phase = "reloading" /\ ~NeedsWrite)
    /\ memState' = savedImage
    /\ phase' = "reloaded"
    /\ UNCHANGED <<bindings, ioState, savedImage>>

\* Watch uses reload_atomic/build_reload_candidate: seed the VM from its last
\* imported/captured image. This path does not capture edited Lua globals.
WatchReload ==
    /\ mode = "start" /\ phase \in Ready
    /\ memState' = savedImage /\ phase' = "active"
    /\ UNCHANGED <<bindings, ioState, savedImage>>

GracefulStop ==
    /\ phase = "stopSaved" \/ (phase = "stopping" /\ ~NeedsWrite)
    /\ phase' = "stopped"
    /\ UNCHANGED <<bindings, ioState, memState, savedImage>>

Done == phase \in Terminal /\ UNCHANGED vars

Next ==
    \/ ImportWtf \/ LoadInitial \/ AddonMutate \/ RequestReloadUI \/ RequestStop
    \/ BeginSaveTmp("safe") \/ ExternalSymlinkOrGameRootAttempt \/ SyncTmp
    \/ CommitRename \/ CrashDuringWrite \/ FinishReloadSwap \/ WatchReload
    \/ GracefulStop \/ Done

Spec == Init /\ [][Next]_vars

NeverWriteToGameWtf ==
    wtfDisk = WtfInitialVersion /\ writeTarget \in {"none", "safe"}

HeadlessRunNeverWrites ==
    mode = "run" => stagingTmp = "none" /\ safeDisk = InitialSafeDisk /\ writeTarget = "none"

\* Compare both sides of every step, including a crash with a synced tmp.
\* Testing the old stage also detects premature rename of identical contents.
AtomicWriteNoTornFile ==
    [][IF phase \in Saving /\ phase' \in AfterRename
       THEN stagingTmp = "synced" /\ stagingTmp' = "none"
            /\ safeDisk' = (IF writeTarget' = "safe" THEN savedImage ELSE safeDisk)
       ELSE safeDisk' = safeDisk]_vars

ReloadPreservesInMemoryState ==
    [][(phase \in {"reloading", "reloadSaved"} /\ phase' = "reloaded")
       => memState' = memState /\ memState' = savedImage]_vars

PrecedenceSafeOverWtf ==
    phase = "initial" =>
        /\ savedImage = memState
        /\ memState = IF safeStoreBound /\ InitialSafeDisk # "empty" THEN InitialSafeDisk
                      ELSE IF wtfBound THEN WtfInitialVersion ELSE "empty"

=============================================================================
