-------------------------- MODULE CacheLifecycleGC --------------------------
EXTENDS Naturals

\* Formal model of Lychee CLI cache lifecycle, mark-and-sweep GC, and pre-cutover
\* registry safety (crates/lychee-cli/src/cache.rs, crates/lychee-data/src/cdn.rs,
\* and crates/lychee-source/src/ops/validate.rs).
\* Models real storage topology:
\*   - Each source snapshot (.lycsrc) is a self-contained archive.
\*   - Multiple CDN builds share CAS objects ("shared") alongside private blobs.
\*   - `source validate` writes persistent exports/diagnostics under
\*     `cache/validation-exports-v1-<version>/` (ValidationCache), counted by `cache status`.
\*   - Unrelated scoped cleans (e.g. dbd) never fabricate an empty registry over a
\*     pre-cutover cache whose roots are not yet registered.

CONSTANT MaxReaders
Readers == 1..MaxReaders
Snapshots == {"snap"}
Builds == {"buildA", "buildB"}
Blobs == {"shared", "onlyA", "onlyB"}
AuxCache == {"dbd", "emulate_cache"}
ValidationCache == {"validation_exports"}
Cache == Snapshots \cup Builds \cup Blobs \cup AuxCache \cup ValidationCache
StatePaths == {"state/live/hash", "state/publish", "state/emulate"}
Lock == "cache/lockFile"
Paths == Cache \cup StatePaths \cup {Lock}

\* Real storage topology: snapshots are self-contained; CDN builds share CAS blobs.
Closure(s) == IF s \in Snapshots THEN {s} ELSE {s, "shared", IF s = "buildA" THEN "onlyA" ELSE "onlyB"}
Reachable(roots) == UNION {Closure(s) : s \in roots}

VARIABLES disk, stateImage, readers, registryKnown, sourceRoots, cdnRoots, registration, phase, todo, marked, beforePrune, cleanAllDone
vars == <<disk, stateImage, readers, registryKnown, sourceRoots, cdnRoots, registration, phase, todo, marked, beforePrune, cleanAllDone>>
roots == sourceRoots \cup cdnRoots
Present == {p \in Cache : disk[p] # 0}
lockFilePresent == disk[Lock] # 0
CleanPhases == {"delete_snapshots", "delete_cdn", "delete_dbd", "delete_emulate", "delete_all"}
\* Reflects crates/lychee-cli/src/cache.rs clean(Scope::All), covering CDN, snapshots,
\* mirrors, listfile, dbd, tact, globalstrings, emulate, and validation-exports*.
Scope(kind) == CASE kind = "delete_snapshots" -> Snapshots
                 [] kind = "delete_cdn" -> Builds \cup Blobs
                 [] kind = "delete_dbd" -> {"dbd"}
                 [] kind = "delete_emulate" -> {"emulate_cache"}
                 [] OTHER -> Cache
PrunePhases == {"scan", "sweep", "error"}

TypeOK ==
    /\ disk \in [Paths -> 0..2]
    /\ stateImage \in [StatePaths -> 1..2]
    /\ readers \subseteq Readers
    /\ registryKnown \in BOOLEAN
    /\ sourceRoots \subseteq Snapshots
    /\ cdnRoots \subseteq Builds
    /\ registration \subseteq Snapshots \cup Builds
    /\ phase \in {"idle", "clean", "register"} \cup PrunePhases \cup CleanPhases
    /\ todo \subseteq Snapshots \cup Builds
    /\ marked \subseteq Cache
    /\ beforePrune \subseteq Cache
    /\ cleanAllDone \in BOOLEAN

Init ==
    /\ disk = [p \in Paths |-> 1]
    /\ stateImage = [p \in StatePaths |-> 1]
    /\ readers = {}
    /\ registryKnown = FALSE
    /\ sourceRoots = {} /\ cdnRoots = {} /\ registration = {}
    /\ phase = "idle"
    /\ todo = {}
    /\ marked = {}
    /\ beforePrune = {}
    /\ cleanAllDone = FALSE

ReadLock(r) ==
    /\ phase = "idle" /\ lockFilePresent /\ r \notin readers
    /\ readers' = readers \cup {r}
    /\ UNCHANGED <<disk, stateImage, registryKnown, sourceRoots, cdnRoots, registration, phase, todo, marked, beforePrune, cleanAllDone>>

\* Registration reads the registry under the exclusive lock, then writes it back.
BeginRegister(s) ==
    /\ phase = "idle" /\ readers = {} /\ lockFilePresent
    /\ \A o \in Closure(s) : disk[o] = 1
    /\ registration' = roots \cup {s}
    /\ phase' = "register"
    /\ UNCHANGED <<disk, stateImage, readers, registryKnown, sourceRoots, cdnRoots, todo, marked, beforePrune, cleanAllDone>>

CommitRegister ==
    /\ phase = "register"
    /\ registryKnown' = TRUE
    /\ sourceRoots' = registration \cap Snapshots
    /\ cdnRoots' = registration \cap Builds
    /\ registration' = {}
    /\ phase' = "idle"
    /\ UNCHANGED <<disk, stateImage, readers, todo, marked, beforePrune, cleanAllDone>>

ReadUnlock(r) ==
    /\ r \in readers
    /\ readers' = readers \ {r}
    /\ UNCHANGED <<disk, stateImage, registryKnown, sourceRoots, cdnRoots, registration, phase, todo, marked, beforePrune, cleanAllDone>>

\* The independent writer records its last committed payload (1 or 2).
\* disk[p] = 0 represents an unlinked file.
StateWrite(p) ==
    LET v == 3 - stateImage[p] IN
    /\ disk' = [disk EXCEPT ![p] = v]
    /\ stateImage' = [stateImage EXCEPT ![p] = v]
    /\ UNCHANGED <<readers, registryKnown, sourceRoots, cdnRoots, registration, phase, todo, marked, beforePrune, cleanAllDone>>

BeginClean ==
    /\ phase = "idle" /\ lockFilePresent
    /\ readers = {}
    /\ phase' = "clean"
    /\ cleanAllDone' = FALSE
    /\ UNCHANGED <<disk, stateImage, readers, registryKnown, sourceRoots, cdnRoots, registration, todo, marked, beforePrune>>

DeleteFiles(victims) == [p \in Paths |-> IF p \in victims THEN 0 ELSE disk[p]]

\* Unrelated scoped clean (delete_dbd) never fabricates a registry over a pre-cutover cache.
RetireForClean(kind) ==
    /\ phase = "clean"
    /\ LET scope == Scope(kind) IN
        /\ sourceRoots' = IF Snapshots \subseteq scope THEN {} ELSE sourceRoots
        /\ cdnRoots' = IF Builds \subseteq scope THEN {} ELSE cdnRoots
        /\ registryKnown' = IF kind = "delete_all" THEN TRUE ELSE registryKnown
    /\ phase' = kind
    /\ UNCHANGED <<disk, stateImage, readers, registration, todo, marked, beforePrune, cleanAllDone>>

Clean(scope) ==
    /\ phase \in CleanPhases /\ scope = Scope(phase)
    /\ disk' = DeleteFiles(scope)
    /\ cleanAllDone' = (phase = "delete_all")
    /\ phase' = "idle"
    /\ UNCHANGED <<stateImage, readers, registryKnown, sourceRoots, cdnRoots, registration, todo, marked, beforePrune>>

\* Prune requires an established root registry; pre-cutover caches refuse sweep.
BeginPrune ==
    /\ phase = "idle" /\ lockFilePresent /\ readers = {}
    /\ registryKnown = TRUE
    /\ phase' = "scan"
    /\ todo' = roots
    /\ beforePrune' = Present
    /\ cleanAllDone' = FALSE
    /\ UNCHANGED <<disk, stateImage, readers, registryKnown, sourceRoots, cdnRoots, registration, marked>>

ScanRoot(s) ==
    /\ phase = "scan" /\ s \in todo
    /\ LET valid == \A o \in Closure(s) : disk[o] = 1 IN
        /\ phase' = IF valid THEN "scan" ELSE "error"
        /\ marked' = IF valid THEN marked \cup Closure(s) ELSE marked
    /\ todo' = todo \ {s}
    /\ UNCHANGED <<disk, stateImage, readers, registryKnown, sourceRoots, cdnRoots, registration, beforePrune, cleanAllDone>>

EndScan(result) ==
    /\ phase = "scan"
    /\ result = "error" \/ todo = {}
    /\ phase' = result
    /\ UNCHANGED <<disk, stateImage, readers, registryKnown, sourceRoots, cdnRoots, registration, todo, marked, beforePrune, cleanAllDone>>

\* Prune sweeps only snapshots and CDN blobs outside marked; AuxCache and ValidationCache are outside prune scope.
Sweep(p) ==
    /\ phase = "sweep"
    /\ p \in (Present \cap (Snapshots \cup Builds \cup Blobs)) \ marked
    /\ disk' = DeleteFiles({p})
    /\ UNCHANGED <<stateImage, readers, registryKnown, sourceRoots, cdnRoots, registration, phase, todo, marked, beforePrune, cleanAllDone>>

ReleaseWriter ==
    /\ phase \in {"sweep", "error"}
    /\ phase = "sweep" => (Present \cap (Snapshots \cup Builds \cup Blobs)) \subseteq marked
    /\ phase' = "idle"
    /\ todo' = {}
    /\ marked' = {}
    /\ beforePrune' = {}
    /\ UNCHANGED <<disk, stateImage, readers, registryKnown, sourceRoots, cdnRoots, registration, cleanAllDone>>

Next ==
    \/ \E r \in Readers : ReadLock(r) \/ ReadUnlock(r)
    \/ \E s \in Snapshots \cup Builds : BeginRegister(s)
    \/ CommitRegister
    \* A shared CDN CAS blob can be damaged after its build entry was committed.
    \/ \E damage \in {0, 2} :
       /\ phase = "idle" /\ disk["shared"] = 1
       /\ disk' = [disk EXCEPT !["shared"] = damage]
       /\ UNCHANGED <<stateImage, readers, registryKnown, sourceRoots, cdnRoots, registration, phase, todo, marked, beforePrune, cleanAllDone>>
    \/ \E p \in StatePaths : StateWrite(p)
    \/ BeginClean
    \/ \E kind \in CleanPhases : RetireForClean(kind) \/ Clean(Scope(kind))
    \/ BeginPrune
    \/ \E s \in Snapshots \cup Builds : ScanRoot(s)
    \/ \E result \in {"sweep", "error"} : EndScan(result)
    \/ \E p \in Cache : Sweep(p)
    \/ ReleaseWriter

ScanChecksDisk == phase = "sweep" => \A o \in Reachable(roots) : disk[o] = 1

CleanRetiresRoots == roots \subseteq Present

\* Completing `cache clean --scope all` must remove every managed cache class counted by `cache status`.
CleanAllClearsManagedCache == cleanAllDone => Present = {}

Spec == Init /\ [][Next]_vars

StateNeverTouched == \A p \in StatePaths : disk[p] = stateImage[p]

\* Compare actual files at lock acquisition with the live registry, independent
\* of the scanner's mark set. A scoped clean may have removed older cache data.
NoLiveRootDeleted ==
    phase \in PrunePhases => beforePrune \cap Reachable(roots) \subseteq Present

NoConcurrentDeleteWhileReading ==
    lockFilePresent /\ (phase # "idle" => readers = {})

GcErrorAbortsDelete ==
    phase \in {"scan", "error"} => Present = beforePrune

\* Pre-cutover cache without an established root registry never enters prune.
PreCutoverNeverSweeps ==
    (~registryKnown) => (phase \notin PrunePhases)

UnrelatedCleanNeverFabricatesRegistry ==
    [][(~registryKnown /\ phase = "clean" /\ phase' = "delete_dbd") => ~registryKnown']_vars

=============================================================================
