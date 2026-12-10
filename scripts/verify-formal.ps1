<#
.SYNOPSIS
    Runs TLC model checking across all TLA+ specifications in formal/ plus
    negative mutation proofs to prove every invariant catches real broken variants.
#>
[CmdletBinding()]
param(
    [string]$TlaJar = "",
    [switch]$SkipMutations
)

$ErrorActionPreference = "Stop"
$RepoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
$FormalDir = Join-Path $RepoRoot "formal"

if (-not $TlaJar) {
    $candidates = @(
        (Join-Path $env:LOCALAPPDATA "lycheedev\tools\tla2tools.jar"),
        (Join-Path $env:LOCALAPPDATA "wewe\tools\tla2tools.jar")
    )
    foreach ($c in $candidates) {
        if (Test-Path $c) { $TlaJar = $c; break }
    }
}
if (-not $TlaJar -or -not (Test-Path $TlaJar)) {
    throw "tla2tools.jar not found. Install it to $env:LOCALAPPDATA\lycheedev\tools\tla2tools.jar or pass -TlaJar <path>."
}

$TmpRoot = Join-Path ([System.IO.Path]::GetTempPath()) ("lychee-tlc-" + [Guid]::NewGuid().ToString("N").Substring(0, 8))
New-Item -ItemType Directory -Force -Path $TmpRoot | Out-Null

try {
    $specs = Get-ChildItem -Path $FormalDir -Filter "*.tla" | Sort-Object Name
    if ($specs.Count -eq 0) { throw "No .tla specs found in $FormalDir" }

    Write-Host "=== Running TLC on $($specs.Count) TLA+ specifications ==="
    foreach ($spec in $specs) {
        $base = [System.IO.Path]::GetFileNameWithoutExtension($spec.Name)
        $cfg = Join-Path $FormalDir "$base.cfg"
        if (-not (Test-Path $cfg)) { throw "Missing config $cfg" }
        $meta = Join-Path $TmpRoot "clean-$base"
        $out = & java -XX:+UseParallelGC -cp $TlaJar tlc2.TLC -workers auto -metadir $meta -config $cfg $spec.FullName 2>&1
        $code = $LASTEXITCODE
        $distinctLine = ($out | Select-String "distinct states found" | Select-Object -Last 1).Line
        if ($code -ne 0) {
            Write-Host ($out -join "`n")
            throw "TLC failed on $base (exit $code)"
        }
        Write-Host ("[PASS] {0,-24} | {1}" -f $base, $distinctLine)
    }

    if (-not $SkipMutations) {
        Write-Host "`n=== Running Negative Mutation Proofs (each must report its expected violation) ==="
        $mutations = @(
            @{
                Name = "BlackboxIconLifecycle"
                Desc = "send an external URL in the module form"
                Find = 'submittedLogo'' = FormLogo'
                Repl = 'submittedLogo'' = "external"'
                Expect = "ExternalIconNeverSubmitted"
            },
            @{
                Name = "BlackboxIconLifecycle"
                Desc = "accept both a local file and a URL"
                Find = 'ValidInput == source # "both"'
                Repl = 'ValidInput == TRUE'
                Expect = "AmbiguousInputRejectedLocally"
            },
            @{
                Name = "BlackboxIconLifecycle"
                Desc = "continue submission after a failed image PUT"
                Find = 'THEN phase = "recorded" ELSE phase'
                Repl = 'THEN phase \in {"recorded", "failed"} ELSE phase'
                Expect = "FailedImageUploadBlocksSubmit"
            },
            @{
                Name = "BlackboxIconLifecycle"
                Desc = "repeat the COS upload before recording its URL"
                Find = 'phase = "claimed" /\ source = "local"'
                Repl = 'phase \in {"claimed", "uploaded"} /\ source = "local"'
                Expect = "NoDuplicateUploadOrSubmit"
            },
            @{
                Name = "BlackboxIconLifecycle"
                Desc = "verify unchanged fields without local icon evidence"
                Find = 'THEN LocalMatch ELSE remoteLogo'
                Repl = 'THEN TRUE ELSE remoteLogo'
                Expect = "LocalIconVerifyRequiresUploadedMatch"
            },
            @{
                Name = "BlackboxIconLifecycle"
                Desc = "claim an update with an external inherited logo"
                Find = 'claimed'' = UsableOriginal'
                Repl = 'claimed'' = TRUE'
                Expect = "PoisonedLegacyModuleNeverClaimedWithoutIcon"
            },
            @{
                Name = "BlackboxIconLifecycle"
                Desc = "reopen a rejected operation"
                Find = 'Next == Validate'
                Repl = 'Next == (phase = "rejected" /\ Stop("input")) \/ Validate'
                Expect = "RejectionIsTerminal"
                ExpectedExit = 13
            },
            @{
                Name = "LiveV2Protocol"
                Desc = "allow retrying an uncertain intent (replay bug)"
                Find = "NoInFlightOp ==`n    \A x \in Ops : intentState[x] \notin {`"waiting`", `"sending`", `"submitted`", `"uncertain`"}"
                Repl = "NoInFlightOp ==`n    \A x \in Ops : intentState[x] \notin {`"waiting`", `"sending`", `"submitted`"}"
                ExtraFind = 'intentState[o] \in {"none", "not_sent"}'
                ExtraRepl = 'intentState[o] \in {"none", "not_sent", "uncertain"}'
                ExtraFind2 = "sendCount[activeOp] = 0"
                ExtraRepl2 = "sendCount[activeOp] < 2"
                Expect = "NoReplayOfSubmittedOrUncertain"
            },
            @{
                Name = "LiveV2Protocol"
                Desc = "do not rotate nextChallenge on execution (double exec bug)"
                Find = "nextChallenge' = nextChallenge + 1"
                Repl = "nextChallenge' = nextChallenge"
                Expect = "SingleUseChallenge"
            },
            @{
                Name = "LiveV2Protocol"
                Desc = "send Esc fallback key (violates zero-Esc rule)"
                Find = 'sentKey'' = "wake"'
                Repl = 'sentKey'' = "esc"'
                Expect = "ZeroEscapeZeroChat"
            },
            @{
                Name = "LiveV2Protocol"
                Desc = "forget to unhook keyboard listener on cancel"
                Find = "CancelMidSendUncertain ==`n    /\ cliPhase = `"sending`"`n    /\ activeOp \in Ops`n    /\ cliPhase' = `"idle`"`n    /\ keysDown' = FALSE`n    /\ hookInstalled' = FALSE"
                Repl = "CancelMidSendUncertain ==`n    /\ cliPhase = `"sending`"`n    /\ activeOp \in Ops`n    /\ cliPhase' = `"idle`"`n    /\ keysDown' = FALSE`n    /\ hookInstalled' = TRUE"
                Expect = "NoOrphanKeyDownOrHook"
            },
            @{
                Name = "LiveV2Protocol"
                Desc = "doctor --fix tears down active connection lock"
                Find = "doctorRan' = TRUE`n    /\ UNCHANGED <<cliPhase, keysDown, hookInstalled, sentKey, intentState,`n                   sendCount, activeOp, connActive"
                Repl = "doctorRan' = TRUE`n    /\ connActive' = FALSE`n    /\ UNCHANGED <<cliPhase, keysDown, hookInstalled, sentKey, intentState,`n                   sendCount, activeOp"
                Expect = "DoctorNonDestructive"
            },
            @{
                Name = "PublishIdempotency"
                Desc = "allow re-submitting unknown publish op (duplicate write bug)"
                Find = 'opState[o] = "persisted"'
                Repl = 'opState[o] \in {"persisted", "unknown"}'
                Expect = "NoDuplicateRemoteWrite"
            },
            @{
                Name = "PublishIdempotency"
                Desc = "allow deleting a rejected op (violates terminal rejection)"
                Find = "ExecuteDelete(o) ==`n    /\ opState[o] = `"verified`""
                Repl = "ExecuteDelete(o) ==`n    /\ opState[o] \in {`"verified`", `"rejected`"}"
                ExtraFind = "CheckDeleteRefsPass(o) ==`n    /\ opState[o] = `"verified`""
                ExtraRepl = "CheckDeleteRefsPass(o) ==`n    /\ opState[o] \in {`"verified`", `"rejected`"}"
                ExtraFind2 = "opState' = [opState EXCEPT ![o] = `"deleted`"]"
                ExtraRepl2 = "opState' = [opState EXCEPT ![o] = IF opState[o] = `"rejected`" THEN `"rejected`" ELSE `"deleted`"]"
                Expect = "RejectedNeverResumed"
            },
            @{
                Name = "PublishIdempotency"
                Desc = "delete without checking paginationValid"
                Find = "CheckDeleteRefsBadPage(o) ==`n    /\ opState[o] = `"verified`"`n    /\ paginationValid' = [paginationValid EXCEPT ![o] = FALSE]`n    /\ refCheckPassed' = [refCheckPassed EXCEPT ![o] = FALSE]"
                Repl = "CheckDeleteRefsBadPage(o) ==`n    /\ opState[o] = `"verified`"`n    /\ paginationValid' = [paginationValid EXCEPT ![o] = FALSE]`n    /\ refCheckPassed' = [refCheckPassed EXCEPT ![o] = TRUE]"
                ExtraFind = "/\ paginationValid[o] = TRUE`n    /\ refCheckPassed[o] = TRUE"
                ExtraRepl = "/\ refCheckPassed[o] = TRUE"
                Expect = "NoUnverifiedDelete"
            },
            @{
                Name = "PublishIdempotency"
                Desc = "--plan mutates external IO state"
                Find = "planRuns' = planRuns + 1`n    /\ UNCHANGED <<opState, remoteWrites, remoteDeletes, refCheckPassed, paginationValid, planTouchedIO, catalogRuns, catalogMutatedJournal>>"
                Repl = "planRuns' = planRuns + 1`n    /\ planTouchedIO' = TRUE`n    /\ UNCHANGED <<opState, remoteWrites, remoteDeletes, refCheckPassed, paginationValid, catalogRuns, catalogMutatedJournal>>"
                Expect = "PlanHasZeroSideEffects"
            },
            @{
                Name = "AtomicIndexPublish"
                Desc = "write directly to target path before verification (torn read bug)"
                Find = "    /\ UNCHANGED <<published, publishedValid, readerView>>"
                Repl = "    /\ published' = d`n    /\ publishedValid' = FALSE`n    /\ UNCHANGED <<readerView>>"
                Expect = "PublishedNeverTorn"
            },
            @{
                Name = "AtomicIndexPublish"
                Desc = "abort without deleting temp file (temp leak bug)"
                Find = "AbortWrite(w) ==`n    /\ writerPhase[w] \in {`"writing_tmp`", `"verified_tmp`"}`n    /\ writerPhase' = [writerPhase EXCEPT ![w] = `"aborted`"]`n    /\ tmpExists' = [tmpExists EXCEPT ![w] = FALSE]"
                Repl = "AbortWrite(w) ==`n    /\ writerPhase[w] \in {`"writing_tmp`", `"verified_tmp`"}`n    /\ writerPhase' = [writerPhase EXCEPT ![w] = `"aborted`"]`n    /\ tmpExists' = [tmpExists EXCEPT ![w] = TRUE]"
                Expect = "NoTempLeakWhenFinished"
            },
            @{
                Name = "AtomicIndexPublish"
                Desc = "ignore streaming FST body mismatch during verification"
                Find = "fstPass == tmpFstOk[w]"
                Repl = "fstPass == TRUE"
                Expect = "PublishedNeverTorn"
            },
            @{
                Name = "AtomicIndexPublish"
                Desc = "ignore FST trailer CRC mismatch during verification"
                Find = "crcPass == tmpCrcOk[w]"
                Repl = "crcPass == TRUE"
                Expect = "PublishedNeverTorn"
            },
            @{
                Name = "AtomicIndexPublish"
                Desc = "accept AlreadyExists winner with a different archive digest"
                Find = "sameWinner == (published = writerDigest[w])"
                Repl = "sameWinner == TRUE"
                Expect = "DoneMatchesPublishedDigest"
            },
            @{
                Name = "HotfixMerge"
                Desc = "NotPublic erases prior row instead of preserving it (v7/v8/v9 bug)"
                Find = "ELSE IF patch2[id] = `"removed`" /\ ~preserveKeys THEN 0`n               ELSE after1"
                Repl = "ELSE IF (patch2[id] = `"removed`" /\ ~preserveKeys) \/ patch2[id] = `"not_public`" THEN 0`n               ELSE after1"
                Expect = "NotPublicPreservesPrior"
            },
            @{
                Name = "HotfixMerge"
                Desc = "NotPublic falls back to static baseVal instead of prior Valid push"
                Find = "ELSE IF patch2[id] = `"removed`" /\ ~preserveKeys THEN 0`n               ELSE after1"
                Repl = "ELSE IF patch2[id] = `"removed`" /\ ~preserveKeys THEN 0`n               ELSE IF patch2[id] = `"not_public`" THEN baseVal[id]`n               ELSE after1"
                Expect = "NotPublicPreservesPrior"
            },
            @{
                Name = "HotfixMerge"
                Desc = "emit duplicate IDs during streaming merge"
                Find = "outIds' = IF inRange /\ resolved > 0 THEN Append(outIds, id) ELSE outIds"
                Repl = "outIds' = IF inRange /\ resolved > 0 THEN Append(Append(outIds, id), id) ELSE outIds"
                Expect = "StrictlyMonotonicIDs"
            },
            @{
                Name = "HotfixMerge"
                Desc = "suppress emitted output IDs while internal outVals still matches"
                Find = "outIds' = IF inRange /\ resolved > 0 THEN Append(outIds, id) ELSE outIds"
                Repl = "outIds' = outIds"
                Expect = "MatchesReferenceOracle"
            },
            @{
                Name = "HotfixMerge"
                Desc = "ignore table-wide preserveKeys on cached-key table during Removed patch"
                Find = "ELSE IF patch2[id] = `"removed`" /\ ~preserveKeys THEN 0`n               ELSE after1"
                Repl = "ELSE IF patch2[id] = `"removed`" THEN 0`n               ELSE after1"
                Expect = "MatchesReferenceOracle"
            },
            @{
                Name = "HotfixMerge"
                Desc = "range scan excludes inclusive upper endpoint rangeHi"
                Find = "inRange == (id >= rangeLo /\ id <= rangeHi)"
                Repl = "inRange == (id >= rangeLo /\ id < rangeHi)"
                Expect = "MatchesReferenceOracle"
            },
            @{
                Name = "SecretFlowSoundness"
                Desc = "silently treat dynamic call result as clean (false negative bug)"
                Find = 'valState'' = [valState EXCEPT ![r] = "unknown"]'
                Repl = 'valState'' = [valState EXCEPT ![r] = "clean"]'
                Expect = "NoSilentSecretDrop"
            },
            @{
                Name = "SecretFlowSoundness"
                Desc = "do not raise finding when unknown value reaches restricted sink"
                Find = 'LET raisesFinding == valState[r] \in {"secret", "unknown"} IN'
                Repl = 'LET raisesFinding == valState[r] = "secret" IN'
                Expect = "NoFalseNegativeAtSink"
            },
            @{
                Name = "SecretFlowSoundness"
                Desc = "mark dynamic call unknown without logging boundary"
                Find = "HitDynamicBoundary(r) ==`n    /\ actualSecret' = [actualSecret EXCEPT ![r] = TRUE]`n    /\ valState' = [valState EXCEPT ![r] = `"unknown`"]`n    /\ guardedChecked' = [guardedChecked EXCEPT ![r] = FALSE]`n    /\ boundaryLogged' = TRUE"
                Repl = "HitDynamicBoundary(r) ==`n    /\ actualSecret' = [actualSecret EXCEPT ![r] = TRUE]`n    /\ valState' = [valState EXCEPT ![r] = `"unknown`"]`n    /\ guardedChecked' = [guardedChecked EXCEPT ![r] = FALSE]`n    /\ boundaryLogged' = boundaryLogged"
                Expect = "UnknownImpliesBoundary"
            },
            @{
                Name = "SecretFlowSoundness"
                Desc = "deferred duplicate-local registration resolves to first initializer A instead of B"
                Find = "DeferredDupLocalRegister ==`n    /\ actualSecret' = [actualSecret EXCEPT ![`"B`"] = TRUE]`n    /\ valState' = [valState EXCEPT ![`"B`"] = `"secret`"]"
                Repl = "DeferredDupLocalRegister ==`n    /\ actualSecret' = [actualSecret EXCEPT ![`"B`"] = TRUE]`n    /\ valState' = [valState EXCEPT ![`"A`"] = `"secret`"]"
                Expect = "NoSilentSecretDrop"
            },
            @{
                Name = "CacheLifecycleGC"
                Desc = "clean includes live state in its deletion scope"
                Find = 'DeleteFiles(scope)'
                Repl = 'DeleteFiles(scope \cup {"state/live/hash"})'
                Expect = "StateNeverTouched"
            },
            @{
                Name = "CacheLifecycleGC"
                Desc = "prune sweeps marked objects as well as garbage"
                Find = 'p \in (Present \cap (Snapshots \cup Builds \cup Blobs)) \ marked'
                Repl = 'p \in (Present \cap (Snapshots \cup Builds \cup Blobs))'
                Expect = "NoLiveRootDeleted"
            },
            @{
                Name = "CacheLifecycleGC"
                Desc = "clean takes the writer lock despite active readers"
                Find = "readers = {}`n    /\ phase' = `"clean`""
                Repl = "TRUE`n    /\ phase' = `"clean`""
                Expect = "NoConcurrentDeleteWhileReading"
            },
            @{
                Name = "CacheLifecycleGC"
                Desc = "prune sweeps after a final enumeration error"
                Find = "Sweep(p) ==`n    /\ phase = `"sweep`""
                Repl = "Sweep(p) ==`n    /\ (phase = `"sweep`" \/ (phase = `"error`" /\ todo = {}))"
                Expect = "GcErrorAbortsDelete"
            },
            @{
                Name = "CacheLifecycleGC"
                Desc = "clean forgets to retire CDN roots"
                Find = 'cdnRoots'' = IF Builds \subseteq scope THEN {} ELSE cdnRoots'
                Repl = 'cdnRoots'' = cdnRoots'
                Expect = "CleanRetiresRoots"
            },
            @{
                Name = "CacheLifecycleGC"
                Desc = "scan trusts registered targets without checking disk"
                Find = 'LET valid == \A o \in Closure(s) : disk[o] = 1 IN'
                Repl = 'LET valid == TRUE IN'
                Expect = "ScanChecksDisk"
            },
            @{
                Name = "CacheLifecycleGC"
                Desc = "unrelated dbd clean fabricates an empty registry on pre-cutover cache"
                Find = 'registryKnown'' = IF kind = "delete_all" THEN TRUE ELSE registryKnown'
                Repl = 'registryKnown'' = TRUE'
                Expect = "UnrelatedCleanNeverFabricatesRegistry"
                ExpectedExit = 13
            },
            @{
                Name = "CacheLifecycleGC"
                Desc = "clean all omits validation-exports managed cache directory"
                Find = '[] OTHER -> Cache'
                Repl = '[] OTHER -> Snapshots \cup Builds \cup Blobs \cup AuxCache'
                Expect = "CleanAllClearsManagedCache"
            },
            @{
                Name = "PublishAuthSession"
                Desc = "commit DPAPI session without verifying account matches slot"
                Find = '    /\ qrVerifiedOwner[s] = "same"'
                Repl = '    /\ qrVerifiedOwner[s] \in {"same", "other"}'
                Expect = "SessionIdentityNeverCrossesAccount"
            },
            @{
                Name = "PublishAuthSession"
                Desc = "commit DPAPI session while QR is still scanned or challenged"
                Find = "CommitSession(s) ==`n    /\ qrPhase[s] = `"confirmed`"`n    /\ qrVerifiedOwner[s] = `"same`""
                Repl = "CommitSession(s) ==`n    /\ qrPhase[s] \in {`"confirmed`", `"scanned`", `"challenge`"}"
                Expect = "NoUnconfirmedSessionCommit"
            },
            @{
                Name = "PublishAuthSession"
                Desc = "session renewal resets unknown op state allowing duplicate remote write"
                Find = "RenewSession(s) ==`n    /\ storedOwner[s] = `"same`"`n    /\ tokenFresh[s] = FALSE`n    /\ tokenFresh' = [tokenFresh EXCEPT ![s] = TRUE]`n    /\ storedOwner' = [storedOwner EXCEPT ![s] = `"same`"]`n    /\ UNCHANGED <<qrPhase, qrVerifiedOwner, storedFromPhase, opState, remoteWrites, planTouchedAuth, planRuns, catalogRuns>>"
                Repl = "RenewSession(s) ==`n    /\ storedOwner[s] = `"same`"`n    /\ tokenFresh[s] = FALSE`n    /\ tokenFresh' = [tokenFresh EXCEPT ![s] = TRUE]`n    /\ storedOwner' = [storedOwner EXCEPT ![s] = `"same`"]`n    /\ opState' = [opState EXCEPT ![s] = IF @ = `"unknown`" THEN `"none`" ELSE @]`n    /\ UNCHANGED <<qrPhase, qrVerifiedOwner, storedFromPhase, remoteWrites, planTouchedAuth, planRuns, catalogRuns>>"
                Expect = "RenewalNeverReplaysWrite"
            },
            @{
                Name = "PublishAuthSession"
                Desc = "publish plan reads or mutates persisted auth state"
                Find = "PlanRun ==`n    /\ planTouchedAuth' = FALSE"
                Repl = "PlanRun ==`n    /\ planTouchedAuth' = TRUE"
                Expect = "PlanNeverTouchesAuth"
            },
            @{
                Name = "PublishIdempotency"
                Desc = "resume a rejected operation during readback"
                Find = "ReadbackVerified(o) ==`n    /\ opState[o] \in {`"submitted`", `"unknown`"}"
                Repl = "ReadbackVerified(o) ==`n    /\ opState[o] \in {`"submitted`", `"unknown`", `"rejected`"}"
                Expect = "RejectionIsTerminal"
                ExpectedExit = 13
            },
            @{
                Name = "PublishAuthSession"
                Desc = "plan clears a fresh token without setting its auth flag"
                Find = "planRuns' = planRuns + 1`n    /\ UNCHANGED <<qrPhase, qrVerifiedOwner, storedOwner, storedFromPhase, tokenFresh, opState, remoteWrites, catalogRuns>>"
                Repl = "planRuns' = planRuns + 1`n    /\ tokenFresh' = [s \in Slots |-> FALSE]`n    /\ UNCHANGED <<qrPhase, qrVerifiedOwner, storedOwner, storedFromPhase, opState, remoteWrites, catalogRuns>>"
                Expect = "PlanPreservesAuth"
                ExpectedExit = 13
            },
            @{
                Name = "PublishAuthSession"
                Desc = "renew credentials into an empty session slot"
                Find = "RenewSession(s) ==`n    /\ storedOwner[s] = `"same`""
                Repl = "RenewSession(s) ==`n    /\ storedOwner[s] \in {`"same`", `"none`"}"
                Expect = "NoUnconfirmedSessionCommit"
            },
            @{
                Name = "PublishDeleteLifecycle"
                Desc = "delete backup while referencing share is still active"
                Find = "CheckBackupRefsClear ==`n    /\ backupState = `"verified`"`n    /\ shareState \in {`"none`", `"deleted`"}"
                Repl = "CheckBackupRefsClear ==`n    /\ backupState = `"verified`""
                ExtraFind = "SubmitBackupDelete ==`n    /\ backupState = `"verified`"`n    /\ backupRefCheckClear = TRUE`n    /\ shareState \in {`"none`", `"deleted`"}"
                ExtraRepl = "SubmitBackupDelete ==`n    /\ backupState = `"verified`"`n    /\ backupRefCheckClear = TRUE"
                Expect = "NoDeleteWhileShareActive"
            },
            @{
                Name = "PublishDeleteLifecycle"
                Desc = "settle backup Deleted on list absence without detail confirmation"
                Find = "SettleBackupDeleted ==`n    /\ backupState = `"delete_submitted`"`n    /\ backupDeleteListAbsent = TRUE`n    /\ backupDeleteDetailAbsent = TRUE"
                Repl = "SettleBackupDeleted ==`n    /\ backupState = `"delete_submitted`"`n    /\ backupDeleteListAbsent = TRUE"
                Expect = "DeleteRequiresListAndDetailProof"
            },
            @{
                Name = "PublishDeleteLifecycle"
                Desc = "replay remote backup delete after delete_submitted"
                Find = "SubmitBackupDelete ==`n    /\ backupState = `"verified`"`n    /\ backupRefCheckClear = TRUE`n    /\ shareState \in {`"none`", `"deleted`"}`n    /\ backupDeleteCalls = 0"
                Repl = "SubmitBackupDelete ==`n    /\ backupState \in {`"verified`", `"delete_submitted`"}`n    /\ backupRefCheckClear = TRUE`n    /\ shareState \in {`"none`", `"deleted`"}`n    /\ backupDeleteCalls < 2"
                Expect = "NoDuplicateDeleteCall"
            },
            @{
                Name = "PublishDeleteLifecycle"
                Desc = "create share before backup is verified"
                Find = "CreateShareFromBackup ==`n    /\ backupState = `"verified`""
                Repl = "CreateShareFromBackup ==`n    /\ backupState \in {`"none`", `"verified`"}"
                Expect = "ShareOnlyFromLiveBackup"
            },
            @{
                Name = "PublishDeleteLifecycle"
                Desc = "resurrect a deleted backup back to verified"
                Find = "VerifyBackup ==`n    /\ backupState = `"none`""
                Repl = "VerifyBackup ==`n    /\ backupState \in {`"none`", `"deleted`"}"
                Expect = "DeletedIsTerminal"
                ExpectedExit = 13
            },
            @{
                Name = "LiveV2Protocol"
                Desc = "execute stale challenge instead of rejecting it"
                Find = "LuaRejectStaleChallenge ==`n    /\ slotPending \in Ops`n    /\ slotChallenge # nextChallenge`n    /\ slotPending' = 0`n    /\ slotChallenge' = 0`n    /\ UNCHANGED <<cliPhase, keysDown, hookInstalled, sentKey, intentState,`n                   sendCount, activeOp, connActive, nextChallenge,`n                   execByChal, bodiesCount, receiptReady, doctorRan>>"
                Repl = "LuaRejectStaleChallenge ==`n    /\ slotPending \in Ops`n    /\ slotChallenge # nextChallenge`n    /\ execByChal' = [execByChal EXCEPT ![slotChallenge] = @ + 1]`n    /\ slotPending' = 0`n    /\ slotChallenge' = 0`n    /\ UNCHANGED <<cliPhase, keysDown, hookInstalled, sentKey, intentState,`n                   sendCount, activeOp, connActive, nextChallenge,`n                   bodiesCount, receiptReady, doctorRan>>"
                Expect = "SingleUseChallenge"
            },
            @{
                Name = "LiveV2Protocol"
                Desc = "ring buffer grows past MaxBodies without evicting oldest"
                Find = "bodiesCount' = IF bodiesCount < MaxBodies THEN bodiesCount + 1 ELSE MaxBodies"
                Repl = "bodiesCount' = bodiesCount + 1"
                Expect = "RingBufferBounded"
            },
            @{
                Name = "PathContainment"
                Desc = "validator accepts symlink escaping into protected game root"
                Find = 'CASE caller = "cli_output" -> p = "outside"'
                Repl = 'CASE caller = "cli_output" -> p \in {"outside", "symlink_to_game"}'
                Expect = "NeverWritesInsideGameRoot"
            },
            @{
                Name = "PathContainment"
                Desc = "validate_exports only checks .build.info and allows exe_only_game_root"
                Find = '[] caller = "validate_exports" -> p = "outside"'
                Repl = '[] caller = "validate_exports" -> p \in {"outside", "exe_only_game_root"}'
                Expect = "NeverWritesInsideGameRoot"
            },
            @{
                Name = "PathContainment"
                Desc = "listfile_cache skips game-root markers and writes into game_root"
                Find = '[] caller = "listfile_cache" -> p = "outside"'
                Repl = '[] caller = "listfile_cache" -> p \in {"outside", "game_root"}'
                Expect = "NeverWritesInsideGameRoot"
            },
            @{
                Name = "PathContainment"
                Desc = "write partial bytes directly to target path before atomic replace"
                Find = "BeginWriteTmp ==`n    /\ phase = `"validated`"`n    /\ tmpExists' = TRUE`n    /\ gameRootTouched' = (gameRootTouched \/ ~IsSafeOnDisk(selectedPath))`n    /\ phase' = `"writing_tmp`"`n    /\ UNCHANGED <<selectedCaller, selectedPath, targetContent>>"
                Repl = "BeginWriteTmp ==`n    /\ phase = `"validated`"`n    /\ tmpExists' = TRUE`n    /\ targetContent' = `"torn`"`n    /\ gameRootTouched' = (gameRootTouched \/ ~IsSafeOnDisk(selectedPath))`n    /\ phase' = `"writing_tmp`"`n    /\ UNCHANGED <<selectedCaller, selectedPath>>"
                Expect = "AtomicReplaceNoTornOutput"
            },
            @{
                Name = "PathContainment"
                Desc = "abort atomic write without removing scratch temp file"
                Find = "AbortWrite ==`n    /\ phase = `"writing_tmp`"`n    /\ tmpExists = TRUE`n    /\ tmpExists' = FALSE"
                Repl = "AbortWrite ==`n    /\ phase = `"writing_tmp`"`n    /\ tmpExists = TRUE`n    /\ tmpExists' = TRUE"
                Expect = "NoTempLeakAfterFinish"
            },
            @{
                Name = "MemoryIpcSnapshot"
                Desc = "accept memory frame without checking head/body sequence match"
                Find = "    /\ headSeq = bodySeq`n    /\ luaSeq = headSeq"
                Repl = "    /\ TRUE"
                Expect = "NoTornFrameAccepted"
            },
            @{
                Name = "MemoryIpcSnapshot"
                Desc = "accept receipt belonging to another ticket"
                Find = "    /\ headTicket = queryTicket"
                Repl = "    /\ TRUE"
                Expect = "AcceptedMatchesQuery"
            },
            @{
                Name = "MemoryIpcSnapshot"
                Desc = "publish past u32 sequence ceiling without halting"
                Find = "    /\ luaSeq < MaxSeq"
                Repl = "    /\ luaSeq <= MaxSeq"
                Expect = "SequenceNeverWraps"
            },
            @{
                Name = "MemoryIpcSnapshot"
                Desc = "wrap sequence counter back to zero at ceiling"
                Find = "LuaHaltAtCeiling ==`n    /\ ~captureStopped`n    /\ luaSeq = MaxSeq`n    /\ captureStopped' = TRUE`n    /\ UNCHANGED <<luaSeq, luaRuntime, luaTicket, readerPhase, queryRuntime, queryTicket,`n                   headSeq, headRuntime, headTicket, bodySeq, bodyChecksumOk, recheckSeq>>"
                Repl = "LuaHaltAtCeiling ==`n    /\ ~captureStopped`n    /\ luaSeq = MaxSeq`n    /\ luaSeq' = 0`n    /\ UNCHANGED <<captureStopped, luaRuntime, luaTicket, readerPhase, queryRuntime, queryTicket,`n                   headSeq, headRuntime, headTicket, bodySeq, bodyChecksumOk, recheckSeq>>"
                Expect = "SequenceMonotone"
                ExpectedExit = 13
            },
            @{
                Name = "PublishUploadStages"
                Desc = "replay ClaimSubmit on unknown operation after crash"
                Find = "    /\ stage[o] = `"none`""
                Repl = "    /\ stage[o] \in {`"none`", `"unknown`"}"
                Expect = "NoDuplicateSubmitAfterClaim"
            },
            @{
                Name = "PublishUploadStages"
                Desc = "proceed to release registration after failed object PUT"
                Find = "RegisterRelease(o) ==`n    /\ tokenFresh = TRUE`n    /\ stage[o] = `"media_ok`""
                Repl = "RegisterRelease(o) ==`n    /\ tokenFresh = TRUE`n    /\ stage[o] \in {`"media_ok`", `"put_failed`"}"
                Expect = "FailedPutBlocksRegister"
            },
            @{
                Name = "PublishUploadStages"
                Desc = "reopen durably rejected upload during readback"
                Find = "ReadbackVerify(o) ==`n    /\ tokenFresh = TRUE`n    /\ stage[o] \in {`"registered`", `"unknown`"}"
                Repl = "ReadbackVerify(o) ==`n    /\ tokenFresh = TRUE`n    /\ stage[o] \in {`"registered`", `"unknown`", `"rejected`"}"
                Expect = "DurableRejectionTerminal"
                ExpectedExit = 13
            },
            @{
                Name = "PublishUploadStages"
                Desc = "verify unknown upload without remote registration landing"
                Find = "    /\ remoteLanded[o] = TRUE"
                Repl = "    /\ TRUE"
                Expect = "VerifiedRequiresRemoteLanding"
            },
            @{
                Name = "SourceContextLookup"
                Desc = "skip builtin typedef table during exact lookup (AuraData 4.0.0 bug)"
                Find = "       ELSE IF hasBuiltinType THEN"
                Repl = "       ELSE IF FALSE THEN"
                Expect = "ExactTypeNeverFallsIntoFuzzy"
            },
            @{
                Name = "SourceContextLookup"
                Desc = "check builtin typedef before snapshot API (violates snapshot precedence)"
                Find = "    /\ IF hasSnapshotApi THEN`n          /\ phase' = `"done`"`n          /\ resolution' = `"exact`"`n          /\ resultSource' = `"snapshot_api`"`n          /\ declLayer' = `"exact`"`n          /\ candidatesPresent' = FALSE`n          /\ nameOverwrittenByCandidate' = FALSE`n          /\ enteredFuzzy' = FALSE`n       ELSE IF hasBuiltinFn THEN`n          /\ phase' = `"done`"`n          /\ resolution' = `"exact`"`n          /\ resultSource' = `"builtin_fn`"`n          /\ declLayer' = IF hasSnapshotDecl THEN `"exact`" ELSE `"none`"`n          /\ candidatesPresent' = FALSE`n          /\ nameOverwrittenByCandidate' = FALSE`n          /\ enteredFuzzy' = FALSE`n       ELSE IF hasBuiltinType THEN"
                Repl = "    /\ IF hasBuiltinType THEN`n          /\ phase' = `"done`"`n          /\ resolution' = `"exact`"`n          /\ resultSource' = `"builtin_type`"`n          /\ declLayer' = IF hasSnapshotDecl THEN `"exact`" ELSE `"none`"`n          /\ candidatesPresent' = FALSE`n          /\ nameOverwrittenByCandidate' = FALSE`n          /\ enteredFuzzy' = FALSE`n       ELSE IF hasSnapshotApi THEN`n          /\ phase' = `"done`"`n          /\ resolution' = `"exact`"`n          /\ resultSource' = `"snapshot_api`"`n          /\ declLayer' = `"exact`"`n          /\ candidatesPresent' = FALSE`n          /\ nameOverwrittenByCandidate' = FALSE`n          /\ enteredFuzzy' = FALSE`n       ELSE IF hasBuiltinFn THEN"
                Expect = "SnapshotApiPrecedesBuiltin"
            },
            @{
                Name = "SourceContextLookup"
                Desc = "tag fuzzy family declarations with MatchLayer::Exact (old context.rs:218 bug)"
                Find = "          /\ resultSource' = `"fuzzy_family`"`n          /\ declLayer' = `"declaration`""
                Repl = "          /\ resultSource' = `"fuzzy_family`"`n          /\ declLayer' = `"exact`""
                Expect = "FuzzyNeverReportedAsExact"
            },
            @{
                Name = "SourceContextLookup"
                Desc = "overwrite data.name with first fuzzy candidate (editModeAuraDataProvider bug)"
                Find = "          /\ resultSource' = `"fuzzy_family`"`n          /\ declLayer' = `"declaration`"`n          /\ candidatesPresent' = TRUE`n          /\ nameOverwrittenByCandidate' = FALSE"
                Repl = "          /\ resultSource' = `"fuzzy_family`"`n          /\ declLayer' = `"declaration`"`n          /\ candidatesPresent' = TRUE`n          /\ nameOverwrittenByCandidate' = TRUE"
                Expect = "FuzzyNeverReportedAsExact"
            },
            @{
                Name = "SourceContextLookup"
                Desc = "resolve wrong-kind Enum/Constants alias without kind validation"
                Find = "    /\ IF hasValidAlias THEN"
                Repl = "    /\ IF hasValidAlias \/ hasInvalidAliasTarget THEN"
                Expect = "InvalidAliasNeverResolvesAsAlias"
            },
            @{
                Name = "SourceContextLookup"
                Desc = "label single bare-member fallback as ambiguous instead of fuzzy"
                Find = "          /\ resolution' = IF bareMembers > 1 THEN `"ambiguous`" ELSE `"fuzzy`""
                Repl = "          /\ resolution' = `"ambiguous`""
                Expect = "OutcomeDistinguishableInJson"
            },
            @{
                Name = "PublishAuthSession"
                Desc = "publish catalog mutates persisted session token (violates read_only_sessions)"
                Find = "CatalogRun(s) ==`n    /\ catalogRuns < 1`n    /\ catalogRuns' = catalogRuns + 1`n    /\ UNCHANGED <<qrPhase, qrVerifiedOwner, storedOwner, storedFromPhase, tokenFresh, opState, remoteWrites, planTouchedAuth, planRuns>>"
                Repl = "CatalogRun(s) ==`n    /\ catalogRuns < 1`n    /\ catalogRuns' = catalogRuns + 1`n    /\ tokenFresh' = [tokenFresh EXCEPT ![s] = TRUE]`n    /\ UNCHANGED <<qrPhase, qrVerifiedOwner, storedOwner, storedFromPhase, opState, remoteWrites, planTouchedAuth, planRuns>>"
                Expect = "CatalogPreservesAuth"
                ExpectedExit = 13
            },
            @{
                Name = "PublishAuthSession"
                Desc = "publish catalog triggers a remote publish write"
                Find = "CatalogRun(s) ==`n    /\ catalogRuns < 1`n    /\ catalogRuns' = catalogRuns + 1`n    /\ UNCHANGED <<qrPhase, qrVerifiedOwner, storedOwner, storedFromPhase, tokenFresh, opState, remoteWrites, planTouchedAuth, planRuns>>"
                Repl = "CatalogRun(s) ==`n    /\ catalogRuns < 1`n    /\ catalogRuns' = catalogRuns + 1`n    /\ remoteWrites' = [remoteWrites EXCEPT ![s] = IF @ < 2 THEN @ + 1 ELSE @]`n    /\ UNCHANGED <<qrPhase, qrVerifiedOwner, storedOwner, storedFromPhase, tokenFresh, opState, planTouchedAuth, planRuns>>"
                Expect = "CatalogPreservesAuth"
                ExpectedExit = 13
            },
            @{
                Name = "PublishIdempotency"
                Desc = "publish catalog creates or mutates publish journal"
                Find = "catalogRuns' = catalogRuns + 1`n    /\ UNCHANGED <<opState, remoteWrites, remoteDeletes, refCheckPassed, paginationValid, planRuns, planTouchedIO, catalogMutatedJournal>>"
                Repl = "catalogRuns' = catalogRuns + 1`n    /\ catalogMutatedJournal' = TRUE`n    /\ UNCHANGED <<opState, remoteWrites, remoteDeletes, refCheckPassed, paginationValid, planRuns, planTouchedIO>>"
                Expect = "CatalogHasZeroJournalSideEffects"
            },
            @{
                Name = "PublishIdempotency"
                Desc = "publish catalog mutates opState without setting journal flag"
                Find = "catalogRuns' = catalogRuns + 1`n    /\ UNCHANGED <<opState, remoteWrites, remoteDeletes, refCheckPassed, paginationValid, planRuns, planTouchedIO, catalogMutatedJournal>>"
                Repl = "catalogRuns' = catalogRuns + 1`n    /\ opState' = [o \in Ops |-> `"persisted`"]`n    /\ UNCHANGED <<remoteWrites, remoteDeletes, refCheckPassed, paginationValid, planRuns, planTouchedIO, catalogMutatedJournal>>"
                Expect = "CatalogPreservesJournal"
                ExpectedExit = 13
            },
            @{
                Name = "PublishUploadStages"
                Desc = "proceed to release registration after failed media PUT"
                Find = "RegisterRelease(o) ==`n    /\ tokenFresh = TRUE`n    /\ stage[o] = `"media_ok`""
                Repl = "RegisterRelease(o) ==`n    /\ tokenFresh = TRUE`n    /\ stage[o] \in {`"media_ok`", `"media_failed`"}"
                Expect = "FailedMediaPutBlocksRegister"
            },
            @{
                Name = "PublishUploadStages"
                Desc = "replay media PUT on unknown upload after archive PUT succeeded"
                Find = "PutMediaSuccess(o) ==`n    /\ stage[o] = `"put_ok`""
                Repl = "PutMediaSuccess(o) ==`n    /\ (stage[o] = `"put_ok`" \/ (stage[o] = `"unknown`" /\ putSucceeded[o] = TRUE))"
                Expect = "NoDuplicateSubmitAfterClaim"
            },
            @{
                Name = "PublishUploadStages"
                Desc = "settle verified on ambiguous multi-candidate readback"
                Find = "    /\ readbackCandidates[o] = `"unique`""
                Repl = "    /\ readbackCandidates[o] \in {`"unique`", `"ambiguous`"}"
                Expect = "AmbiguousReadbackNeverVerifies"
            },
            @{
                Name = "LiveInputClockFreshness"
                Desc = "calibrate offset from current hostNow instead of obsLastSeenHost (overestimates write time)"
                Find = "            candidate == obsLastSeenHost - clientSample"
                Repl = "            candidate == hostNow - clientSample"
                Expect = "OffsetNeverOverestimatesWriteTime"
            },
            @{
                Name = "LiveInputClockFreshness"
                Desc = "accept newly advanced frame across a host poll stall exceeding MaxAge"
                Find = "                /\ (hostNow - obsLastSeenHost) <= MaxAge"
                Repl = "                /\ TRUE"
                ExtraFind = "            freshNow == IF nextCal`n                        THEN FreshWithOffset(clientSample, hostNow, nextOff)`n                        ELSE DirectFresh(clientSample, hostNow)"
                ExtraRepl = "            freshNow == IF canCalibrate THEN TRUE`n                        ELSE IF nextCal`n                        THEN FreshWithOffset(clientSample, hostNow, nextOff)`n                        ELSE DirectFresh(clientSample, hostNow)"
                Expect = "StaleSampleNeverAccepted"
            },
            @{
                Name = "LiveInputClockFreshness"
                Desc = "calibrate on unchanged frozen frame without requiring advance"
                Find = "        /\ acceptedFresh' = IF hasCalibrated`n                            THEN FreshWithOffset(clientSample, hostNow, calibratedOffset)`n                            ELSE DirectFresh(clientSample, hostNow)"
                Repl = "        /\ acceptedFresh' = TRUE"
                Expect = "StaleSampleNeverAccepted"
            },
            @{
                Name = "LiveInputClockFreshness"
                Desc = "retain prior runtime calibration across runtime switch"
                Find = "        /\ hasCalibrated' = FALSE`n        /\ calibratedOffset' = 0`n        /\ calibratedRuntime' = `"none`"`n        /\ acceptedFresh' = DirectFresh(clientSample, hostNow)"
                Repl = "        /\ hasCalibrated' = hasCalibrated`n        /\ calibratedOffset' = calibratedOffset`n        /\ calibratedRuntime' = calibratedRuntime`n        /\ acceptedFresh' = DirectFresh(clientSample, hostNow)"
                Expect = "RuntimeSwitchClearsCalibration"
            },
            @{
                Name = "LiveInputClockFreshness"
                Desc = "accept regressed client timestamp instead of failing closed"
                Find = "        LET acceptOnRegress == FALSE IN"
                Repl = "        LET acceptOnRegress == TRUE IN"
                Expect = "RegressedFrameNeverAccepted"
            },
            @{
                Name = "DdBackupSharePipeline"
                Desc = "pack backup writes inside protected game root"
                Find = "RejectUnsafePackOutput ==`n    /\ packPhase = `"idle`"`n    /\ packPhase' = `"aborted`"`n    /\ outputSafe' = FALSE`n    /\ tmpExists' = FALSE`n    /\ UNCHANGED <<bundleChecked, gameRootTouched, shareGame, backupGame,"
                Repl = "RejectUnsafePackOutput ==`n    /\ packPhase = `"idle`"`n    /\ packPhase' = `"aborted`"`n    /\ outputSafe' = FALSE`n    /\ tmpExists' = FALSE`n    /\ gameRootTouched' = TRUE`n    /\ UNCHANGED <<bundleChecked, shareGame, backupGame,"
                Expect = "PackNeverTouchesGameRoot"
            },
            @{
                Name = "DdBackupSharePipeline"
                Desc = "publish packed backup ZIP without backup_bundle self-verification"
                Find = "AtomicPublishBackupZip ==`n    /\ packPhase = `"verified_zip`"`n    /\ outputSafe = TRUE`n    /\ bundleChecked = TRUE"
                Repl = "AtomicPublishBackupZip ==`n    /\ packPhase \in {`"staging`", `"verified_zip`"}`n    /\ outputSafe = TRUE`n    /\ TRUE"
                Expect = "PackPublishedOnlyAfterSelfVerify"
            },
            @{
                Name = "DdBackupSharePipeline"
                Desc = "submit stale v1 components with new v2 backup_sn (Issue #39 1201 bug)"
                Find = "    /\ submittedBackup' = `"v2`"`n    /\ submittedComponents' = `"v2`""
                Repl = "    /\ submittedBackup' = `"v2`"`n    /\ submittedComponents' = `"v1`""
                Expect = "NoStaleComponentOnBackupSwap"
            },
            @{
                Name = "DdBackupSharePipeline"
                Desc = "allow swapping share to backup from a different game_type"
                Find = "BuildShareSwapForm ==`n    /\ sharePhase = `"created`"`n    /\ backupGame = shareGame"
                Repl = "BuildShareSwapForm ==`n    /\ sharePhase = `"created`"`n    /\ TRUE"
                Expect = "CrossGameAndRetailScopeSafe"
            },
            @{
                Name = "DdBackupSharePipeline"
                Desc = "forward retail_ui_config on non-retail (forever) share"
                Find = "    /\ submittedRetailUi' = (shareGame = `"retail`")"
                Repl = "    /\ submittedRetailUi' = TRUE"
                Expect = "CrossGameAndRetailScopeSafe"
            },
            @{
                Name = "DdBackupSharePipeline"
                Desc = "submit /share/modify before claiming resolved v2 evidence in journal"
                Find = "SubmitSwapLanded ==`n    /\ sharePhase = `"swap_claimed`"`n    /\ claimEvidence = `"v2`""
                Repl = "SubmitSwapLanded ==`n    /\ sharePhase \in {`"swap_built`", `"swap_claimed`"}`n    /\ TRUE"
                Expect = "ResolvedEvidenceClaimedBeforeSwapWrite"
            },
            @{
                Name = "DdBackupSharePipeline"
                Desc = "verify share swap when readback still holds stale v1 components"
                Find = "VerifySwapReadback ==`n    /\ sharePhase = `"swap_submitted`"`n    /\ activeBackup = claimEvidence`n    /\ remoteComponents = claimEvidence"
                Repl = "VerifySwapReadback ==`n    /\ sharePhase = `"swap_submitted`"`n    /\ activeBackup = claimEvidence`n    /\ TRUE"
                Expect = "VerifiedSwapRequiresMatchingRemoteComponents"
            },
            @{
                Name = "DdBackupSharePipeline"
                Desc = "abort backup pack without removing staging temp file"
                Find = "AbortPackCleanup ==`n    /\ packPhase \in {`"staging`", `"verified_zip`"}`n    /\ packPhase' = `"aborted`"`n    /\ tmpExists' = FALSE"
                Repl = "AbortPackCleanup ==`n    /\ packPhase \in {`"staging`", `"verified_zip`"}`n    /\ packPhase' = `"aborted`"`n    /\ tmpExists' = TRUE"
                Expect = "PackTempCleanedOnExit"
                ExpectedExit = 13
            },
            @{
                Name = "DdBackupSharePipeline"
                Desc = "claim resolved evidence before media_grant merges display_img_files (PR #41 mixed-media bug)"
                Find = "ClaimResolvedSwapEvidence ==`n    /\ sharePhase = `"swap_built`"`n    /\ mediaGranted = TRUE"
                Repl = "ClaimResolvedSwapEvidence ==`n    /\ sharePhase = `"swap_built`"`n    /\ TRUE"
                Expect = "MediaEvidenceMatchesSubmittedForm"
            },
            @{
                Name = "DdBackupSharePipeline"
                Desc = "upload media bytes before claiming resolved evidence in journal"
                Find = "UploadMediaBytes ==`n    /\ sharePhase = `"swap_claimed`""
                Repl = "UploadMediaBytes ==`n    /\ sharePhase \in {`"swap_built`", `"swap_claimed`"}"
                Expect = "MediaUploadedAfterClaimBeforeWrite"
            },
            @{
                Name = "DdBackupSharePipeline"
                Desc = "verify share swap when readback still echoes urls_only instead of merged media URLs"
                Find = "VerifySwapReadback ==`n    /\ sharePhase = `"swap_submitted`"`n    /\ activeBackup = claimEvidence`n    /\ remoteComponents = claimEvidence`n    /\ remoteMedia = claimMedia"
                Repl = "VerifySwapReadback ==`n    /\ sharePhase = `"swap_submitted`"`n    /\ activeBackup = claimEvidence`n    /\ remoteComponents = claimEvidence`n    /\ TRUE"
                Expect = "VerifiedSwapRequiresMatchingRemoteComponents"
            }
        )

        # Normalize line endings on match so LF/CRLF never causes false misses
        $mutIndex = 0
        foreach ($m in $mutations) {
            $mutIndex++
            $origTla = Join-Path $FormalDir "$($m.Name).tla"
            $origCfg = Join-Path $FormalDir "$($m.Name).cfg"
            $content = ([System.IO.File]::ReadAllText($origTla)) -replace "`r`n", "`n"
            $mutated = $content
            foreach ($pair in @(
                @{ Find = "Find"; Repl = "Repl" },
                @{ Find = "ExtraFind"; Repl = "ExtraRepl" },
                @{ Find = "ExtraFind2"; Repl = "ExtraRepl2" }
            )) {
                if ($pair.Find -ne "Find" -and -not $m.ContainsKey($pair.Find) -and -not $m.ContainsKey($pair.Repl)) {
                    continue
                }
                $pattern = $m[$pair.Find]
                if ([string]::IsNullOrEmpty($pattern) -or -not $mutated.Contains($pattern) -or -not $m.ContainsKey($pair.Repl)) {
                    throw "Mutation #$mutIndex ($($m.Name) - $($m.Desc)) missing pattern or replacement for $($pair.Find)"
                }
                $mutated = $mutated.Replace($pattern, $m[$pair.Repl])
            }
            $dir = Join-Path $TmpRoot ("mut-$mutIndex-" + $m.Name)
            New-Item -ItemType Directory -Force -Path $dir | Out-Null
            $mutTla = Join-Path $dir "$($m.Name).tla"
            $mutCfg = Join-Path $dir "$($m.Name).cfg"
            [System.IO.File]::WriteAllText($mutTla, $mutated, (New-Object System.Text.UTF8Encoding($false)))
            Copy-Item $origCfg $mutCfg

            $meta = Join-Path $dir "meta"
            $out = & java -XX:+UseParallelGC -cp $TlaJar tlc2.TLC -workers auto -metadir $meta -config $mutCfg $mutTla 2>&1
            $code = $LASTEXITCODE
            $joined = $out -join "`n"
            $expectedExit = $m.ExpectedExit ?? 12
            $kind = if ($expectedExit -eq 13) { "Action property" } else { "Invariant" }
            if ($code -ne $expectedExit) {
                Write-Host $joined
                throw "Mutation #$mutIndex ($($m.Name) - $($m.Desc)) expected TLC exit $expectedExit, got exit $code!"
            }
            if ($joined -notmatch ("(?m)^Error: $kind {0} is violated\.?\r?$" -f [regex]::Escape($m.Expect))) {
                Write-Host $joined
                throw "Mutation #$mutIndex ($($m.Name)) failed with exit $code, but did not report expected $kind $($m.Expect)!"
            }
            Write-Host ("[MUT-RED OK] #{0,-2} {1,-20} | caught {2} ({3})" -f $mutIndex, $m.Name, $m.Expect, $m.Desc)
        }
    }

    Write-Host "`nAll TLA+ specs and negative mutation proofs succeeded."
} finally {
    if (Test-Path $TmpRoot) { Remove-Item -Recurse -Force $TmpRoot -ErrorAction SilentlyContinue }
}
