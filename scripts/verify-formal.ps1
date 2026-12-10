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

$TmpRoot = Join-Path (Join-Path $RepoRoot ".tmp") ("lychee-tlc-" + [Guid]::NewGuid().ToString("N").Substring(0, 8))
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
        $out = & java "-Djava.io.tmpdir=$TmpRoot" -XX:+UseParallelGC -cp $TlaJar tlc2.TLC -workers auto -metadir $meta -config $cfg $spec.FullName 2>&1
        $code = $LASTEXITCODE
        $distinctLine = ($out | Select-String "distinct states found" | Select-Object -Last 1).Line
        if ($code -ne 0) {
            Write-Host ($out -join "`n")
            throw "TLC failed on $base (exit $code)"
        }
        Write-Host ("[PASS] {0,-24} | {1}" -f $base, $distinctLine)
    }

    $mutIndex = 0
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
                Name = "CacheLifecycleGC"
                Desc = "emulate cache clean deletes durable state/emulate"
                Find = '[] kind = "delete_emulate" -> {"emulate_cache"}'
                Repl = '[] kind = "delete_emulate" -> {"emulate_cache", "state/emulate"}'
                Expect = "StateNeverTouched"
            },
            @{
                Name = "EmulateSession"
                Desc = "retry of committed request_id commits a second time"
                Find = "RetrySamePayload(r, p) ==`n    /\ reqState[r] \in {`"committed`", `"acked`"}`n    /\ p = reqPayload[r]`n    /\ reqState' = [reqState EXCEPT ![r] = `"acked`"]`n    /\ UNCHANGED <<hostId, generation, revision, reqPayload, reqExpectedRev, commitCount,"
                Repl = "RetrySamePayload(r, p) ==`n    /\ reqState[r] \in {`"committed`", `"acked`"}`n    /\ p = reqPayload[r]`n    /\ reqState' = [reqState EXCEPT ![r] = `"acked`"]`n    /\ commitCount' = [commitCount EXCEPT ![r] = IF @ < 2 THEN @ + 1 ELSE @]`n    /\ UNCHANGED <<hostId, generation, revision, reqPayload, reqExpectedRev,"
                Expect = "AtMostOnceCommit"
            },
            @{
                Name = "EmulateSession"
                Desc = "emit ACK before request has committed"
                Find = "AckCommitted(r) ==`n    /\ reqState[r] = `"committed`""
                Repl = "AckCommitted(r) ==`n    /\ reqState[r] \in {`"intent`", `"committed`"}"
                Expect = "NoAckWithoutCommit"
            },
            @{
                Name = "EmulateSession"
                Desc = "commit stale if_revision without CAS rejection"
                Find = "    /\ reqExpectedRev[r] = revision`n    /\ revision < MaxRev`n    /\ revision' = revision + 1`n    /\ reqState' = [reqState EXCEPT ![r] = `"committed`"]`n    /\ commitCount' = [commitCount EXCEPT ![r] = @ + 1]`n    /\ UNCHANGED <<hostId, generation, reqPayload, reqExpectedRev, ackedWithoutCommit,`n                   staleApplyCommitted, reloadFailedBumpedGen, pngRev, manifestRev, manifestPngMatch>>"
                Repl = "    /\ revision < MaxRev`n    /\ revision' = revision + 1`n    /\ reqState' = [reqState EXCEPT ![r] = `"committed`"]`n    /\ commitCount' = [commitCount EXCEPT ![r] = @ + 1]`n    /\ staleApplyCommitted' = (reqExpectedRev[r] # revision)`n    /\ UNCHANGED <<hostId, generation, reqPayload, reqExpectedRev, ackedWithoutCommit,`n                   reloadFailedBumpedGen, pngRev, manifestRev, manifestPngMatch>>"
                Expect = "StaleRevisionRejected"
            },
            @{
                Name = "EmulateSession"
                Desc = "failed hot reload bumps generation"
                Find = "HotReloadFail ==`n    /\ UNCHANGED protocol"
                Repl = "HotReloadFail ==`n    /\ generation < MaxGen`n    /\ generation' = generation + 1`n    /\ reloadFailedBumpedGen' = TRUE`n    /\ UNCHANGED <<hostId, revision, reqState, reqPayload, reqExpectedRev, commitCount, ackedWithoutCommit, staleApplyCommitted, pngRev, manifestRev, manifestPngMatch>>"
                Expect = "HotReloadAtomicSwap"
            },
            @{
                Name = "EmulateSession"
                Desc = "publish screenshot manifest before PNG bytes commit"
                Find = "PublishScreenshotManifest ==`n    /\ pngRev > 0`n    /\ manifestRev' = pngRev`n    /\ manifestPngMatch' = (pngRev > 0)"
                Repl = "PublishScreenshotManifest ==`n    /\ revision > 0`n    /\ manifestRev' = revision`n    /\ manifestPngMatch' = (pngRev = revision)"
                Expect = "ScreenshotManifestNeverTorn"
            },
            @{
                Name = "EmulateSession"
                Desc = "overwrite PNG at reused path without clearing stale manifest"
                Find = "WriteScreenshotPng ==`n    /\ revision > 0`n    /\ pngRev' = revision`n    /\ manifestRev' = 0`n    /\ UNCHANGED <<hostId, generation, revision, reqState, reqPayload, reqExpectedRev, commitCount,`n                   ackedWithoutCommit, staleApplyCommitted, reloadFailedBumpedGen,`n                   manifestPngMatch>>"
                Repl = "WriteScreenshotPng ==`n    /\ revision > 0`n    /\ pngRev' = revision`n    /\ UNCHANGED <<hostId, generation, revision, reqState, reqPayload, reqExpectedRev, commitCount,`n                   ackedWithoutCommit, staleApplyCommitted, reloadFailedBumpedGen,`n                   manifestRev, manifestPngMatch>>"
                Expect = "ScreenshotManifestNeverTorn"
            },
            @{
                Name = "EmulateSession"
                Desc = "publish candidate XML and widget stores during failed reload"
                Find = "/\ activeStores' = activeStores"
                Repl = "/\ activeStores' = Owners(candidate)"
                Expect = "FailedReloadZeroLeakage"
            },
            @{
                Name = "EmulateSession"
                Desc = "publish a read-only cache miss"
                Find = 'IF ~hit /\ policy = "ReadWrite"'
                Repl = 'IF ~hit /\ policy # "Disabled"'
                Expect = "ReadOnlyRunZeroDiskWrites"
            },
            @{
                Name = "EmulateSession"
                Desc = "mark a failed on-demand execution as loaded"
                Find = "lodLoaded' = ok"
                Repl = "lodLoaded' = TRUE"
                Expect = "FailedLodNeverMarkedLoaded"
            },
            @{
                Name = "RenderPipelineState"
                Desc = "serve cached HitGrid without checking hitEpoch"
                Find = "LET cacheHit == cacheValid /\ cacheEpoch = hitEpoch /\ cacheViewport = viewport IN"
                Repl = "LET cacheHit == cacheValid /\ cacheViewport = viewport IN"
                Expect = "NoStaleHitGrid"
            },
            @{
                Name = "RenderPipelineState"
                Desc = "resolve only direct dirty roots without dependent BFS closure"
                Find = "LET visited == IF rectDirty[1] THEN {1, 2}"
                Repl = "LET visited == IF rectDirty[1] THEN {1}"
                Expect = "DirtyLayoutClosureComplete"
            },
            @{
                Name = "RenderPipelineState"
                Desc = "user texture upload forgets to clear colliding GPU text atlas page"
                Find = "atlasIds' = IF id \in atlasIds THEN {} ELSE atlasIds"
                Repl = "atlasIds' = atlasIds"
                Expect = "AtlasPageNoIdCollision"
            },
            @{
                Name = "RenderPipelineState"
                Desc = "skip Wow.exe blend promotion for semi-transparent AlphaKey"
                Find = 'LET promoted == IF ~opaque /\ mode \in {"Disable", "AlphaKey"} THEN "Blend" ELSE mode IN'
                Repl = 'LET promoted == IF ~opaque /\ mode = "Disable" THEN "Blend" ELSE mode IN'
                Expect = "BlendPromotionExact"
            },
            @{
                Name = "RenderPipelineState"
                Desc = "run fullscreen post-process pass even when CVar config is identity"
                Find = "postPassRan' = ~isIdentity"
                Repl = "postPassRan' = TRUE"
                Expect = "PostProcessBypassWhenIdentity"
            },
            @{
                Name = "SavedVarsWtfIsolation"
                Desc = "wtf_write_leak"
                Find = 'LET dest == writeTarget IN'
                Repl = 'LET dest == IF wtfBound THEN "game" ELSE writeTarget IN'
                Expect = "NeverWriteToGameWtf"
            },
            @{
                Name = "SavedVarsWtfIsolation"
                Desc = "headless_run_writes_on_reload"
                Find = 'CanFlush == mode = "start" /\ safeStoreBound'
                Repl = 'CanFlush == (mode = "start" \/ phase = "reloading") /\ safeStoreBound'
                Expect = "HeadlessRunNeverWrites"
            },
            @{
                Name = "SavedVarsWtfIsolation"
                Desc = "non_atomic_partial_commit"
                Find = 'phase \in Saving /\ stagingTmp = "synced"'
                Repl = 'phase \in Saving /\ stagingTmp \in {"partial", "synced"}'
                Expect = "AtomicWriteNoTornFile"
                ExpectedExit = 13
            },
            @{
                Name = "SavedVarsWtfIsolation"
                Desc = "crash_overwrites_committed_file"
                Find = 'UNCHANGED <<bindings, disks, writeTarget, memState, savedImage>>'
                Repl = "safeDisk' = savedImage /\ UNCHANGED <<bindings, wtfDisk, writeTarget, memState, savedImage>>"
                Expect = "AtomicWriteNoTornFile"
                ExpectedExit = 13
            },
            @{
                Name = "SavedVarsWtfIsolation"
                Desc = "reload_drops_captured_mem"
                Find = "memState' = savedImage`n    /\ phase' = `"reloaded`""
                Repl = "memState' = `"empty`"`n    /\ phase' = `"reloaded`""
                Expect = "ReloadPreservesInMemoryState"
                ExpectedExit = 13
            },
            @{
                Name = "SavedVarsWtfIsolation"
                Desc = "wtf_overrides_safe_store"
                Find = 'THEN safeDisk ELSE savedImage IN'
                Repl = 'THEN (IF wtfBound THEN wtfDisk ELSE safeDisk) ELSE savedImage IN'
                Expect = "PrecedenceSafeOverWtf"
            },
            @{
                Name = "SavedVarsWtfIsolation"
                Desc = "symlink_store_bypass"
                Find = 'Admits(target) == target = "safe"'
                Repl = 'Admits(target) == target \in {"safe", "linked"}'
                Expect = "NeverWriteToGameWtf"
            },
            @{
                Name = "SavedVarsWtfIsolation"
                Desc = "invalid_staging_state"
                Find = "stagingTmp' = `"synced`""
                Repl = "stagingTmp' = `"syncing`""
                Expect = "TypeOK"
            },
            @{
                Name = "SavedVarsWtfIsolation"
                Desc = "reload_clones_stale_image"
                Find = "savedImage' = memState`n    /\ phase' = `"reloading`""
                Repl = "savedImage' = savedImage`n    /\ phase' = `"reloading`""
                Expect = "ReloadPreservesInMemoryState"
                ExpectedExit = 13
            },
            @{
                Name = "EmulateCacheCoherence"
                Desc = 'stale_oncelock_across_reload'
                Find = 'memory'' = IF kind = "projection" THEN None ELSE memory'
                Repl = 'memory'' = memory'
                Expect = "NoStaleCacheHit"
            },
            @{
                Name = "EmulateCacheCoherence"
                Desc = 'ignore the projection hotfix signature'
                Find = 'FileMatches == fileKey = source'
                Repl = 'FileMatches == fileKey.build = source.build /\ fileKey.content = source.content'
                Expect = "NoStaleCacheHit"
            },
            @{
                Name = "EmulateCacheCoherence"
                Desc = 'write a temp on a headless cache miss'
                Find = 'memory # None /\ mode \in {"prepare", "start"}'
                Repl = 'memory # None /\ mode \in Modes'
                Expect = "HeadlessRunNeverWritesCache"
            },
            @{
                Name = "EmulateCacheCoherence"
                Desc = 'rename before the writer has synced'
                Find = "Publish ==`n    /\ tmp = `"synced`""
                Repl = "Publish ==`n    /\ tmp # `"none`""
                Expect = "AtomicCachePublish"
            },
            @{
                Name = "EmulateCacheCoherence"
                Desc = 'accept a checksum mismatch'
                Find = 'AcceptFile == form = "complete"'
                Repl = 'AcceptFile == form \in {"complete","badDigest"}'
                Expect = "CorruptCacheSafeFallback"
            },
            @{
                Name = "EmulateCacheCoherence"
                Desc = 'seed a new VM with its predecessor closure'
                Find = 'THEN "empty" ELSE kind'
                Repl = 'THEN "empty" ELSE "closure"'
                Expect = "CrossGenerationNoLiveValueLeak"
            },
            @{
                Name = "EmulateCacheCoherence"
                Desc = 'publish under the current key after a source change'
                Find = 'fileKey'' = staged /\ fileBytes'' = staged'
                Repl = 'fileKey'' = source /\ fileBytes'' = staged'
                Expect = "NoStaleCacheHit"
            },
            @{
                Name = "EmulateCacheCoherence"
                Desc = 'omit the edited content from the pack lookup'
                Find = 'kind = "projection" \/ memory = source'
                Repl = 'kind = "projection" \/ (memory.build = source.build /\ memory.hotfix = source.hotfix)'
                Expect = "NoStaleCacheHit"
            },
            @{
                Name = "EmulateCacheCoherence"
                Desc = 'record an unrecognised temp state'
                Find = 'tmp'' = "synced"'
                Repl = 'tmp'' = "flushing"'
                Expect = "TypeOK"
            },
            @{
                Name = "IncrementalLayoutConvergence"
                Desc = 'skip reverse anchor dependents'
                Find = 'ParentKids(i) \cup AnchorKids(i) : i \in front'
                Repl = 'ParentKids(i) : i \in front'
                Expect = "NoStaleVisibleRect"
            },
            @{
                Name = "IncrementalLayoutConvergence"
                Desc = 'restore roots only on viewport resize'
                Find = 'IF allCleared THEN Visible ELSE'
                Repl = 'IF allCleared THEN dirty \cap Visible ELSE'
                Expect = "NoStaleVisibleRect"
            },
            @{
                Name = "IncrementalLayoutConvergence"
                Desc = 'omit the in-progress sentinel'
                Find = 'Compute(dep, visiting \cup {i}, fuel - 1)'
                Repl = 'Compute(dep, visiting, fuel - 1)'
                Expect = "CycleAlwaysTerminates"
            },
            @{
                Name = "IncrementalLayoutConvergence"
                Desc = 'store the first overflow ID in the dense arena'
                Find = 'IF id \in Dense THEN slots'
                Repl = 'IF id \in Ids THEN slots'
                Expect = "SlotNeverAliased"
            },
            @{
                Name = "IncrementalLayoutConvergence"
                Desc = 'rewind the allocation counter after retirement'
                Find = 'retired'' = retired \cup {i} /\ UNCHANGED <<slice, lastId, born, geometry>>'
                Repl = 'retired'' = retired \cup {i} /\ lastId'' = lastId - 1 /\ UNCHANGED <<slice, born, geometry>>'
                Expect = "SlotNeverAliased"
            },
            @{
                Name = "IncrementalLayoutConvergence"
                Desc = 'leave a delivered callback queued'
                Find = 'queued'' = queued \ {i}'
                Repl = 'queued'' = queued'
                Expect = "SizeChangeFiresOncePerChange"
            },
            @{
                Name = "IncrementalLayoutConvergence"
                Desc = 'queue unchanged widths'
                Find = 'queued'' = queued \cup changed'
                Repl = 'queued'' = queued \cup Work'
                Expect = "SizeChangeFiresOncePerChange"
            },
            @{
                Name = "IncrementalLayoutConvergence"
                Desc = 'store an invalid allocator counter'
                Find = 'lastId'' = id /\ born'''
                Repl = 'lastId'' = 4 /\ born'''
                Expect = "TypeOK"
            },
            @{
                Name = "AudioRingLifecycle"
                Desc = 'block the UI sender on a full channel'
                Find = 'returned'' = TRUE'
                Repl = 'returned'' = space'
                Expect = "UiThreadNeverBlocks"
            },
            @{
                Name = "AudioRingLifecycle"
                Desc = 'omit voice eviction when full'
                Find = 'IF ok THEN AppendVoice(voices,loading) ELSE voices'
                Repl = 'IF ok THEN Append(voices,loading) ELSE voices'
                Expect = "VoiceCountBounded"
            },
            @{
                Name = "AudioRingLifecycle"
                Desc = 'evict the newest active voice'
                Find = 'IF ok THEN AppendVoice(voices,loading) ELSE voices'
                Repl = 'IF ok THEN Append(IF Len(voices) = MaxVoices THEN SubSeq(voices,1,MaxVoices-1) ELSE voices,loading) ELSE voices'
                Expect = "VoiceCountBounded"
            },
            @{
                Name = "AudioRingLifecycle"
                Desc = 'allow a stopped decoder to finish'
                Find = 'IF cmd = 0 \/ loading = -cmd THEN 0 ELSE loading'
                Repl = 'IF cmd = 0 THEN 0 ELSE loading'
                Expect = "StoppedHandleNeverMixes"
            },
            @{
                Name = "AudioRingLifecycle"
                Desc = 'keep the stopped mixer voice'
                Find = 'cmd < 0 -> Without(voices,-cmd)'
                Repl = 'cmd < 0 -> voices'
                Expect = "StoppedHandleNeverMixes"
            },
            @{
                Name = "AudioRingLifecycle"
                Desc = 'refill an in-queue PCM buffer'
                Find = 'ring[cursor] \in {"prepared","done"}'
                Repl = 'ring[cursor] \in {"prepared","done","queued"}'
                Expect = "NoUseAfterFreeWaveHdr"
            },
            @{
                Name = "AudioRingLifecycle"
                Desc = 'free buffers after failed unprepare'
                Find = 'retained'' = keepRing'
                Repl = 'retained'' = FALSE'
                Expect = "NoUseAfterFreeWaveHdr"
            },
            @{
                Name = "AudioRingLifecycle"
                Desc = 'omit the successful waveOutClose'
                Find = 'deviceOpen'' = ~ok'
                Repl = 'deviceOpen'' = TRUE'
                Expect = "NoHandleLeakOnShutdown"
            },
            @{
                Name = "AudioRingLifecycle"
                Desc = 'advance the ring cursor past slot three'
                Find = '(cursor % 3) + 1'
                Repl = '(cursor % 3) + 4'
                Expect = "TypeOK"
            },
            @{
                Name = "AudioRingLifecycle"
                Desc = "disable sending altogether when Full"
                Find = 'IN /\ ~joined'
                Repl = 'IN /\ ~joined /\ space'
                Expect = "UiThreadNeverBlocks"
            },
            @{
                Name = "EmulateCacheCoherence"
                Desc = "reuse content-identical immutable bytes from another build or hotfix"
                Find = 'kind = "projection" \/ memory = source'
                Repl = 'kind = "projection" \/ memory.content = source.content'
                Expect = "NoStaleCacheHit"
            },
            @{
                Name = "EmulateCacheCoherence"
                Desc = "reuse a projection path after an undetected dependency edit"
                Find = 'FileMatches == fileKey = source'
                Repl = 'FileMatches == fileKey.build = source.build /\ fileKey.hotfix = source.hotfix'
                Expect = "NoStaleCacheHit"
            },
            @{
                Name = "IncrementalLayoutConvergence"
                Desc = "overwrite the last live allocation with a new frame"
                Find = 'LET id == lastId + 1 IN'
                Repl = 'LET id == IF lastId = 0 THEN 1 ELSE lastId IN'
                Expect = "SlotNeverAliased"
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
            },
            @{ Name = 'LuaGcTriColor'; Desc = 'omit the black parent write barrier'; Find = 'phase = "mark" /\ p \in black'; Repl = 'FALSE'; Expect = 'StrongEdgesSurvive' },
            @{ Name = 'LuaGcTriColor'; Desc = 'ignore newly installed stack roots at atomic'; Find = 'Refs(again) \cup StackRefs'; Repl = 'Refs(again)'; Expect = 'StackSurvives' },
            @{ Name = 'LuaGcTriColor'; Desc = 'skip weak mode reclassification'; Find = 'IF scannedWeak THEN Children("table") ELSE {}'; Repl = '{}'; Expect = 'StrongEdgesSurvive' },
            @{ Name = 'LuaGcTriColor'; Desc = 'retain a dying weak value'; Find = '@ /\ ~(weak /\ "leaf" \in garbage'')'; Repl = '@'; Expect = 'WeakEntriesAreLive' },
            @{ Name = 'LuaGcTriColor'; Desc = 'discard pending finalizer children'; Find = '{"userdata"} \cup Children("userdata") ELSE {}'; Repl = '{"userdata"} ELSE {}'; Expect = 'FinalizerClosureSurvives' },
            @{ Name = 'LuaGcTriColor'; Desc = 'schedule the same finalizer again'; Find = '/\ ~finalized /\ ~pending'; Repl = '/\ ~pending'; Expect = 'FinalizedOnce' },
            @{ Name = 'LuaCoroutineUpvalue'; Desc = 'leave parent marked running'; Find = 'i = Active -> "normal"'; Repl = 'i = Active -> "running"'; Expect = 'Lifecycle' },
            @{ Name = 'LuaCoroutineUpvalue'; Desc = 'permit resurrection of dead thread'; Find = 'status[t] \in {"initial","suspended"}'; Repl = 'status[t] \in {"initial","suspended","dead"}'; Expect = 'DeadIsTerminal' },
            @{ Name = 'LuaCoroutineUpvalue'; Desc = 'omit parking a captured value'; Find = 'IF k \in fromSlots THEN stack[k] ELSE cell[k]'; Repl = 'cell[k]'; Expect = 'CaptureCoherence' },
            @{ Name = 'LuaCoroutineUpvalue'; Desc = 'reopen the stale stack value'; Find = 'IF k \in toSlots THEN cell[k] ELSE stack[k]'; Repl = 'stack[k]'; Expect = 'CaptureCoherence' },
            @{ Name = 'LuaCoroutineUpvalue'; Desc = 'close the protected callers captures'; Find = 'open'' = open \ {k}'; Repl = 'open'' = {}'; Expect = 'OpenSlotsOwned' },
            @{ Name = 'LuaCoroutineUpvalue'; Desc = 'discard the inner value before unwind'; Find = '![k] = stack[k]'; Repl = '![k] = cell[k]'; Expect = 'CaptureCoherence' },
            @{ Name = 'LuaCoroutineUpvalue'; Desc = 'lose the failed capture on xpcall handler entry'; Find = '![<<1,2>>] = stack[<<1,2>>]'; Repl = '![<<1,2>>] = cell[<<1,2>>]'; Expect = 'CaptureCoherence' },
            @{ Name = 'LuaRuntimeTaint'; Desc = 'expose suspended caller taint inside securecall'; Find = 'Append(caller,label)'; Repl = 'Append(frames,label)'; Expect = 'VisibleOrigin' },
            @{ Name = 'LuaRuntimeTaint'; Desc = 'discard the callee stamp'; Find = 'Append(caller,label)'; Repl = 'Append(caller,Clean)'; Expect = 'VisibleOrigin' },
            @{ Name = 'LuaRuntimeTaint'; Desc = 'drop saved taints on protected return'; Find = 'THEN Prefix(frames) ELSE Last(saved)'; Repl = 'THEN Prefix(frames) ELSE Prefix(frames)'; Expect = 'VisibleOrigin' },
            @{ Name = 'LuaRuntimeTaint'; Desc = 'label slots from the innermost frame only'; Find = 'writer == TopOrigin(frames)'; Repl = 'writer == Last(frames)'; Expect = 'SlotUsesVisibleOrigin' },
            @{ Name = 'LuaRuntimeTaint'; Desc = 'forget revocation at the access boundary'; Find = 'allowed == clean /\ ~denied'; Repl = 'allowed == clean'; Expect = 'AccessHonorsRevocation' },
            @{ Name = 'LuaRuntimeTaint'; Desc = 'return hook output as original results'; Find = 'delivered == Head(stackResults)'; Repl = 'delivered == Last(stackResults)'; Expect = 'HookPreservesOriginalResults' },
            @{ Name = 'LuaRuntimeTaint'; Desc = 'create an unstamped closure in a tainted chain'; Find = 'stamp'' = TopOrigin(frames)'; Repl = 'stamp'' = Clean'; Expect = 'VisibleOrigin' },
            @{ Name = 'LuaRuntimeTaint'; Desc = 'drop forceinsecure when its native frame returns'; Find = 'THEN ReplaceTop(frames,"forced") ELSE frames'; Repl = 'THEN frames ELSE frames'; Expect = 'VisibleOrigin' },
            @{ Name = 'LuaRuntimeTaint'; Desc = 'discard the origin of a tainted slot read'; Find = 'THEN ReplaceTop(frames,slot) ELSE frames'; Repl = 'THEN frames ELSE frames'; Expect = 'VisibleOrigin' },
            @{ Name = 'DaemonLifecycle'; Desc = 'permit a second lock owner'; Find = '/\ Owners = {} /\ pathsOK'; Repl = '/\ pathsOK'; Expect = 'SingleLockOwner' },
            @{ Name = 'DaemonLifecycle'; Desc = 'advertise the wrong process'; Find = 'descriptor'' = p'; Repl = 'descriptor'' = "none"'; Expect = 'AtomicPublication' },
            @{ Name = 'DaemonLifecycle'; Desc = 'open a linked runtime path'; Find = '/\ Owners = {} /\ pathsOK'; Repl = '/\ Owners = {}'; Expect = 'SafeRuntimePath' },
            @{ Name = 'DaemonLifecycle'; Desc = 'ignore the descriptor fingerprint'; Find = 'pathsOK /\ fingerprintOK /\ kind'; Repl = 'pathsOK /\ kind'; Expect = 'VerifiedDescriptor' },
            @{ Name = 'DaemonLifecycle'; Desc = 'dispatch before checking the token'; Find = 'client = "sent" /\ tokenOK'; Repl = 'client = "sent"'; Expect = 'AuthenticatedExecution' },
            @{ Name = 'DaemonLifecycle'; Desc = 'shut down while a request is active'; Find = 'phase[p] \in {"idle"}'; Repl = 'phase[p] \in {"idle", "busy"}'; Expect = 'DrainAccepted' },
            @{ Name = 'DaemonLifecycle'; Desc = 'retry an uncertain RPC request'; Find = '{"new", "readonlyMiss"}'; Repl = '{"new", "readonlyMiss", "uncertain"}'; Expect = 'NoUncertainRetry'; ExpectedExit = 13 },
            @{ Name = 'DaemonLifecycle'; Desc = 'route write request on read-only path'; Find = 'client = "sent" /\ tokenOK /\ kind = "read"'; Repl = 'client = "sent" /\ tokenOK'; Expect = 'ReadOnlyRouting' },
            @{ Name = 'DaemonLifecycle'; Desc = 'cache a missing root discovery'; Find = 'IF diskRoot THEN "found" ELSE "empty"'; Repl = 'IF diskRoot THEN "found" ELSE "missing"'; Expect = 'DiscoveryMatchesDisk' },
            @{ Name = 'DaemonLifecycle'; Desc = 'serve cached file after stamp change'; Find = 'file.parsed # 2 /\ file.stamp = file.generation'; Repl = 'file.parsed # 2'; Expect = 'CachedBytesMatchStamp' },
            @{ Name = 'ManagedAddonDelivery'; Desc = 'overwrite a manual addon folder'; Find = 'p \in installers /\ addon = "absent"'; Repl = 'p \in installers'; Expect = 'ManualAddonPreserved' },
            @{ Name = 'ManagedAddonDelivery'; Desc = 'commit marker before payload'; Find = 'addon = "old" /\ payload = "current"'; Repl = 'addon = "old"'; Expect = 'MarkerCommitsLast' },
            @{ Name = 'ManagedAddonDelivery'; Desc = 'drop rollback backup during swap'; Find = 'backup'' = slot'; Repl = 'backup'' = "none"'; Expect = 'BackupRetained' },
            @{ Name = 'ManagedAddonDelivery'; Desc = 'remove manual excess folder'; Find = 'CanRepair /\ excess = "managed"'; Repl = 'CanRepair'; Expect = 'ManualExcessPreserved' },
            @{ Name = 'ManagedAddonDelivery'; Desc = 'publish slot before journal write'; Find = 'owner = guard /\ journal = guard /\ slot = "inert"'; Repl = 'owner = guard /\ slot = "inert"'; Expect = 'JournalBeforePublication' },
            @{ Name = 'ManagedAddonDelivery'; Desc = 'release lock from non-owner'; Find = 'owner = guard /\ journal = "none"'; Repl = 'owner # "none" /\ journal = "none"'; Expect = 'OnlyOwnerReleases'; ExpectedExit = 13 },
            @{ Name = 'CascBlteIntegrity'; Desc = 'treat unchecked sparse local block as corrupt'; Find = 'NeedsRemote == local \in {"absent", "sparse", "sparseUnchecked"}'; Repl = 'NeedsRemote == local \in {"absent", "sparse"}'; Expect = 'FallbackOnlyForMissing' },
            @{ Name = 'CascBlteIntegrity'; Desc = 'decode BLTE chunk without encoding key'; Find = 'IF ekey THEN "chunk"'; Repl = 'IF TRUE THEN "chunk"'; Expect = 'EncodingKeyBeforeDecode' },
            @{ Name = 'CascBlteIntegrity'; Desc = 'accept chunk with mismatched digest'; Find = 'intact == k \notin {"badDigest", "sparse", "incompleteStream"}'; Repl = 'intact == k \notin {"sparse", "incompleteStream"}'; Expect = 'OnlyIntactChunks' },
            @{ Name = 'CascBlteIntegrity'; Desc = 'check chunk size without cumulative end offset'; Find = 'fits == EndOffset + n <= MaxBytes'; Repl = 'fits == n <= MaxBytes'; Expect = 'DecodeBounds' },
            @{ Name = 'CascBlteIntegrity'; Desc = 'permit nested BLTE beyond max depth'; Find = 'shallow == d <= MaxDepth'; Repl = 'shallow == d <= MaxDepth+1'; Expect = 'DecodeBounds' },
            @{ Name = 'CascBlteIntegrity'; Desc = 'label missing encryption key gap as plain bytes'; Find = 'label == IF MissingKey(k) THEN "gap" ELSE "plain"'; Repl = 'label == "plain"'; Expect = 'GapIsolation' },
            @{ Name = 'CascBlteIntegrity'; Desc = 'return partial decode without checking coverage'; Find = 'IF AllCovered THEN "partial"'; Repl = 'IF TRUE THEN "partial"'; Expect = 'PartialCoverage' },
            @{ Name = 'CascBlteIntegrity'; Desc = 'return full decode without content checksum'; Find = 'IF contentOK THEN "full"'; Repl = 'IF TRUE THEN "full"'; Expect = 'CompleteContent' },
            @{ Name = 'CascBlteIntegrity'; Desc = 'replay cached window without digest check'; Find = 'valid == window.digest /\ window.identity /\ window.chain'; Repl = 'valid == window.identity /\ window.chain'; Expect = 'VerifiedWindowReplay' },
            @{ Name = 'EmulateEventLockdown'; Desc = 'leave frame on dispatch stack after return'; Find = 'stack'' = SubSeq(stack,1,Len(stack)-1)'; Repl = 'stack'' = stack'; Expect = 'StackRestored' },
            @{ Name = 'EmulateEventLockdown'; Desc = 'deliver hook before resuming outer handler'; Find = 'Append(trace,"A.resume")'; Repl = 'Append(trace,"hook")'; Expect = 'NestedHookOrder' },
            @{ Name = 'EmulateEventLockdown'; Desc = 'read live hooks instead of snapshot'; Find = 'trace \o Top.chain'; Repl = 'trace \o hooks'; Expect = 'HookSnapshot' },
            @{ Name = 'EmulateEventLockdown'; Desc = 'deliver event when frame was not in tail snapshot'; Find = 'deliver == Top.tail /\ eligible'; Repl = 'deliver == eligible'; Expect = 'TailMatchesLiveBinding' },
            @{ Name = 'EmulateEventLockdown'; Desc = 'deliver event after handler was unbound'; Find = 'eligible == registered /\ bound'; Repl = 'eligible == registered'; Expect = 'TailMatchesLiveBinding' },
            @{ Name = 'EmulateEventLockdown'; Desc = 'gate event delivery on frame visibility'; Find = 'eligible == registered /\ bound'; Repl = 'eligible == registered /\ bound /\ shown'; Expect = 'TailMatchesLiveBinding' },
            @{ Name = 'EmulateEventLockdown'; Desc = 'allow protected frame write during combat lockdown'; Find = 'value'' = (allowed /\ op # "release")'; Repl = 'value'' = (op # "release")'; Expect = 'ProtectedWriteDenied' },
            @{ Name = 'EmulateEventLockdown'; Desc = 'keep stale drag active across combat lockdown'; Find = 'dragging'' = (dragging /\ allowed /\ op # "release")'; Repl = 'dragging'' = (dragging /\ op # "release")'; Expect = 'NoStaleDrag' }
        )

        # Normalize line endings on match so LF/CRLF never causes false misses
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
            $out = & java "-Djava.io.tmpdir=$TmpRoot" -XX:+UseParallelGC -cp $TlaJar tlc2.TLC -workers auto -metadir $meta -config $mutCfg $mutTla 2>&1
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

    Write-Host "`n$($specs.Count) clean models passed, $([int]$mutIndex) negative mutations caught."
} finally {
    $scratch = (Resolve-Path -LiteralPath $TmpRoot).Path
    if ((Split-Path $scratch -Parent) -ne (Join-Path $RepoRoot ".tmp") -or
        (Split-Path $scratch -Leaf) -notmatch '^lychee-tlc-[0-9a-f]{8}$') {
        throw "Unexpected TLC scratch path $scratch"
    }
    Remove-Item -LiteralPath $scratch -Recurse -Force
}
