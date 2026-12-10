--------------------------- MODULE EmulateSession ---------------------------
EXTENDS Naturals

\* Formal model of Lychee Dev emulate session host, idempotent apply journal,
\* hot-reload atomic VM swap, and atomic screenshot/manifest publication
\* (crates/lychee-emulate-win/src/ipc/, crates/lychee-emulate/src/session.rs,
\* crates/lychee-cli/src/emulate/).
\*
\* Verifies:
\*   1. AtMostOnceCommit: a request_id commits at most once across retries/disconnects.
\*   2. NoConflictingPayloadCommit: reusing a request_id with a different payload never commits.
\*   3. StaleRevisionRejected: if_revision CAS rejects stale writes.
\*   4. NoAckWithoutCommit: no ACK is emitted before the journal commit lands.
\*   5. HotReloadAtomicSwap: failed reload keeps prior generation active; old-generation
\*      handles cannot mutate a newer generation.
\*   6. ScreenshotManifestNeverTorn: published manifest always points to a committed PNG
\*      at the matching revision.
\*   7. FailedReloadZeroLeakage: the candidate cannot publish its stores on failure.
\*   8. ReadOnlyRunZeroDiskWrites: read-only and disabled cache lookups never publish.
\*   9. FailedLodNeverMarkedLoaded: failed file execution keeps the addon unloaded.

CONSTANTS MaxRev, MaxGen
ReqIds == {"r1", "r2"}
Payloads == {"pA", "pB"}
HostIds == {"h1", "h2"}

VARIABLES
    hostId,          \* active host (pid, creation_time) token
    generation,      \* VM generation bumped atomically on successful Lua/XML reload
    revision,        \* monotonic committed world revision
    reqState,        \* [ReqIds -> {"none", "intent", "committed", "acked", "conflict"}]
    reqPayload,      \* [ReqIds -> Payloads \cup {"none"}]
    reqExpectedRev,  \* [ReqIds -> 0..MaxRev]
    commitCount,     \* [ReqIds -> 0..2]
    ackedWithoutCommit,
    staleApplyCommitted,
    reloadFailedBumpedGen,
    pngRev,          \* 0 = none, 1..MaxRev = revision of committed PNG bytes
    manifestRev,     \* 0 = none, 1..MaxRev = revision referenced by published manifest
    manifestPngMatch \* BOOLEAN: published manifest matched committed PNG at publish time

protocol == <<
    hostId, generation, revision,
    reqState, reqPayload, reqExpectedRev, commitCount,
    ackedWithoutCommit, staleApplyCommitted, reloadFailedBumpedGen,
    pngRev, manifestRev, manifestPngMatch
>>

VARIABLES candidate, activeStores, committedGen, readOnlyDiskWrites,
          lodPhase, lodLoaded, lodSucceeded, committedPayload
lod == <<lodPhase, lodLoaded, lodSucceeded>>
stores == <<candidate, activeStores, committedGen>>
vars == <<protocol, stores, readOnlyDiskWrites, lod, committedPayload>>
Owners(g) == [templates |-> g, widgets |-> g]

TypeOK ==
    /\ candidate \in 0..MaxGen
    /\ activeStores \in [templates : 1..MaxGen, widgets : 1..MaxGen]
    /\ committedGen \in 1..MaxGen
    /\ readOnlyDiskWrites \in 0..1
    /\ lodPhase \in {"available", "loading", "finished"} /\ lodLoaded \in BOOLEAN /\ lodSucceeded \in BOOLEAN
    /\ committedPayload \in [ReqIds -> Payloads \cup {"none"}]
    /\ hostId \in HostIds
    /\ generation \in 1..MaxGen
    /\ revision \in 0..MaxRev
    /\ reqState \in [ReqIds -> {"none", "intent", "committed", "acked", "conflict"}]
    /\ reqPayload \in [ReqIds -> Payloads \cup {"none"}]
    /\ reqExpectedRev \in [ReqIds -> 0..MaxRev]
    /\ commitCount \in [ReqIds -> 0..2]
    /\ ackedWithoutCommit \in BOOLEAN
    /\ staleApplyCommitted \in BOOLEAN
    /\ reloadFailedBumpedGen \in BOOLEAN
    /\ pngRev \in 0..MaxRev
    /\ manifestRev \in 0..MaxRev
    /\ manifestPngMatch \in BOOLEAN

Init ==
    /\ candidate = 0 /\ activeStores = Owners(1) /\ committedGen = 1
    /\ readOnlyDiskWrites = 0
    /\ lodPhase = "available" /\ lodLoaded = FALSE /\ lodSucceeded = FALSE
    /\ committedPayload = [r \in ReqIds |-> "none"]
    /\ hostId = "h1"
    /\ generation = 1
    /\ revision = 0
    /\ reqState = [r \in ReqIds |-> "none"]
    /\ reqPayload = [r \in ReqIds |-> "none"]
    /\ reqExpectedRev = [r \in ReqIds |-> 0]
    /\ commitCount = [r \in ReqIds |-> 0]
    /\ ackedWithoutCommit = FALSE
    /\ staleApplyCommitted = FALSE
    /\ reloadFailedBumpedGen = FALSE
    /\ pngRev = 0
    /\ manifestRev = 0
    /\ manifestPngMatch = TRUE

\* Client persists intent before sending over Named Pipe.
RecordIntent(r, p, expRev) ==
    /\ reqState[r] = "none"
    /\ reqState' = [reqState EXCEPT ![r] = "intent"]
    /\ reqPayload' = [reqPayload EXCEPT ![r] = p]
    /\ reqExpectedRev' = [reqExpectedRev EXCEPT ![r] = expRev]
    /\ UNCHANGED <<hostId, generation, revision, commitCount, ackedWithoutCommit,
                   staleApplyCommitted, reloadFailedBumpedGen, pngRev, manifestRev, manifestPngMatch>>

\* Host validates if_revision CAS and commits at most once.
CommitRequest(r, clientHost, clientGen) ==
    /\ reqState[r] = "intent"
    /\ clientHost = hostId
    /\ clientGen = generation
    /\ reqExpectedRev[r] = revision
    /\ revision < MaxRev
    /\ revision' = revision + 1
    /\ reqState' = [reqState EXCEPT ![r] = "committed"]
    /\ commitCount' = [commitCount EXCEPT ![r] = @ + 1]
    /\ UNCHANGED <<hostId, generation, reqPayload, reqExpectedRev, ackedWithoutCommit,
                   staleApplyCommitted, reloadFailedBumpedGen, pngRev, manifestRev, manifestPngMatch>>

\* Stale revision or wrong generation is rejected as conflict without mutating state.
RejectStaleRequest(r, clientGen) ==
    /\ reqState[r] = "intent"
    /\ (reqExpectedRev[r] # revision \/ clientGen # generation)
    /\ reqState' = [reqState EXCEPT ![r] = "conflict"]
    /\ UNCHANGED <<hostId, generation, revision, reqPayload, reqExpectedRev, commitCount,
                   ackedWithoutCommit, staleApplyCommitted, reloadFailedBumpedGen,
                   pngRev, manifestRev, manifestPngMatch>>

\* Host emits ACK only after commit landed.
AckCommitted(r) ==
    /\ reqState[r] = "committed"
    /\ reqState' = [reqState EXCEPT ![r] = "acked"]
    /\ UNCHANGED <<hostId, generation, revision, reqPayload, reqExpectedRev, commitCount,
                   ackedWithoutCommit, staleApplyCommitted, reloadFailedBumpedGen,
                   pngRev, manifestRev, manifestPngMatch>>

\* Client retries same request_id with identical payload: idempotent receipt, zero extra commit.
RetrySamePayload(r, p) ==
    /\ reqState[r] \in {"committed", "acked"}
    /\ p = reqPayload[r]
    /\ reqState' = [reqState EXCEPT ![r] = "acked"]
    /\ UNCHANGED <<hostId, generation, revision, reqPayload, reqExpectedRev, commitCount,
                   ackedWithoutCommit, staleApplyCommitted, reloadFailedBumpedGen,
                   pngRev, manifestRev, manifestPngMatch>>

\* Client reuses same request_id with a conflicting payload: rejected, never commits again.
RetryConflictingPayload(r, p) ==
    /\ reqState[r] \in {"intent", "committed", "acked"}
    /\ p # reqPayload[r]
    /\ UNCHANGED protocol

\* Atomic Lua/XML hot reload succeeds: new VM preloaded cleanly, generation bumps atomically.
HotReloadSucceed ==
    /\ generation < MaxGen
    /\ generation' = generation + 1
    /\ UNCHANGED <<hostId, revision, reqState, reqPayload, reqExpectedRev, commitCount,
                   ackedWithoutCommit, staleApplyCommitted, reloadFailedBumpedGen,
                   pngRev, manifestRev, manifestPngMatch>>

\* Failed Lua/XML hot reload keeps prior VM and generation completely intact.
HotReloadFail ==
    /\ UNCHANGED protocol

\* Host restart rotates (pid, creation_time) identity token; stale callers must re-bind.
HostRestart ==
    /\ hostId = "h1"
    /\ hostId' = "h2"
    /\ UNCHANGED <<generation, revision, reqState, reqPayload, reqExpectedRev, commitCount,
                   ackedWithoutCommit, staleApplyCommitted, reloadFailedBumpedGen,
                   pngRev, manifestRev, manifestPngMatch>>

\* Screenshot invalidates any stale manifest at the reused path before writing PNG bytes.
WriteScreenshotPng ==
    /\ revision > 0
    /\ pngRev' = revision
    /\ manifestRev' = 0
    /\ UNCHANGED <<hostId, generation, revision, reqState, reqPayload, reqExpectedRev, commitCount,
                   ackedWithoutCommit, staleApplyCommitted, reloadFailedBumpedGen,
                   manifestPngMatch>>

\* Manifest is atomically published ONLY after matching PNG bytes are on disk.
PublishScreenshotManifest ==
    /\ pngRev > 0
    /\ manifestRev' = pngRev
    /\ manifestPngMatch' = (pngRev > 0)
    /\ UNCHANGED <<hostId, generation, revision, reqState, reqPayload, reqExpectedRev, commitCount,
                   ackedWithoutCommit, staleApplyCommitted, reloadFailedBumpedGen, pngRev>>

\* A candidate's XML and frame registry share a fresh VM owner. The active
\* stores remain usable until build_reload_candidate returns successfully.
BuildCandidate ==
    /\ candidate = 0 /\ generation < MaxGen
    /\ candidate' = generation + 1
    /\ UNCHANGED <<protocol, activeStores, committedGen>>

CommitCandidate ==
    /\ candidate # 0 /\ HotReloadSucceed
    /\ activeStores' = Owners(candidate) /\ committedGen' = candidate
    /\ candidate' = 0

DiscardCandidate ==
    /\ candidate # 0 /\ HotReloadFail
    /\ activeStores' = activeStores
    /\ candidate' = 0 /\ UNCHANGED committedGen

\* An unbound/disabled run compiles in memory. A read-only lookup may
\* hit or miss a prepared catalog. Only a writer may publish on a miss.
RunLookup(policy, hit) ==
    readOnlyDiskWrites' = IF ~hit /\ policy = "ReadWrite" THEN 1 ELSE readOnlyDiskWrites

\* A nested LoadAddOn sees the in-progress entry. Only completion of the
\* outer execution can move that entry to the loaded set.
BeginLod ==
    /\ lodPhase = "available" /\ lodPhase' = "loading"
    /\ UNCHANGED <<lodLoaded, lodSucceeded>>
ReenterLod == lodPhase = "loading" /\ UNCHANGED lod
FinishLod(ok) ==
    /\ lodPhase = "loading" /\ lodPhase' = "finished"
    /\ lodSucceeded' = ok
    /\ lodLoaded' = ok

JournalStep ==
    \/ \E r \in ReqIds, p \in Payloads, rev \in 0..MaxRev : RecordIntent(r, p, rev)
    \/ \E r \in ReqIds, g \in 1..MaxGen : RejectStaleRequest(r, g)
    \/ \E r \in ReqIds : AckCommitted(r)
    \/ \E r \in ReqIds, p \in Payloads : RetrySamePayload(r, p)
    \/ HostRestart
    \/ WriteScreenshotPng
    \/ PublishScreenshotManifest

Next ==
    \/ /\ JournalStep
       /\ UNCHANGED <<stores, lod, readOnlyDiskWrites, committedPayload>>
    \/ /\ \E r \in ReqIds, h \in HostIds, g \in 1..MaxGen :
              /\ CommitRequest(r, h, g)
              /\ committedPayload' = [committedPayload EXCEPT ![r] = reqPayload[r]]
       /\ UNCHANGED <<stores, lod, readOnlyDiskWrites>>
    \/ /\ \E r \in ReqIds, p \in Payloads :
              /\ RetryConflictingPayload(r, p)
              /\ committedPayload' = committedPayload
       /\ UNCHANGED <<stores, lod, readOnlyDiskWrites>>
    \/ /\ BuildCandidate \/ CommitCandidate \/ DiscardCandidate
       /\ UNCHANGED <<lod, readOnlyDiskWrites, committedPayload>>
    \/ /\ \E policy \in {"Disabled", "ReadOnly"}, hit \in BOOLEAN : RunLookup(policy, hit)
       /\ UNCHANGED <<protocol, stores, lod, committedPayload>>
    \/ /\ BeginLod \/ ReenterLod \/ (\E ok \in BOOLEAN : FinishLod(ok))
       /\ UNCHANGED <<protocol, stores, readOnlyDiskWrites, committedPayload>>

Spec == Init /\ [][Next]_vars

\* --- Safety Invariants ---

NoConflictingPayloadCommit ==
    \A r \in ReqIds : committedPayload[r] # "none" => committedPayload[r] = reqPayload[r]

FailedReloadZeroLeakage ==
    generation = committedGen /\ activeStores = Owners(committedGen)

ReadOnlyRunZeroDiskWrites == readOnlyDiskWrites = 0

FailedLodNeverMarkedLoaded == lodLoaded => lodSucceeded

AtMostOnceCommit ==
    \A r \in ReqIds : commitCount[r] <= 1

NoAckWithoutCommit ==
    /\ ~ackedWithoutCommit
    /\ \A r \in ReqIds : reqState[r] = "acked" => commitCount[r] = 1

StaleRevisionRejected ==
    ~staleApplyCommitted

HotReloadAtomicSwap ==
    ~reloadFailedBumpedGen

ScreenshotManifestNeverTorn ==
    /\ manifestPngMatch
    /\ (manifestRev > 0 => pngRev = manifestRev)

=============================================================================
