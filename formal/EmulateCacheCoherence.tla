----------------------- MODULE EmulateCacheCoherence -----------------------
EXTENDS Naturals

\* One tracked file and one in-memory entry. Other cache keys are misses.
\* The projection refresh on generation change is the target protocol. Replacing
\* it with shared OnceLock ownership replays the implementation finding.
Kinds == {"projection", "bytecode", "xml"}
Modes == {"prepare", "run", "start"}
Base == [build |-> 0, hotfix |-> 0, content |-> 0]
Keys == {Base, [Base EXCEPT !.build = 1], [Base EXCEPT !.hotfix = 1],
               [Base EXCEPT !.content = 1]}
None == [build |-> 2, hotfix |-> 2, content |-> 2]
Forms == {"empty", "complete", "truncated", "badDigest", "partial"}
Images == Keys \cup {None}

VARIABLES kind, mode, installed, source, memory, fileKey, fileBytes, form, tmp, staged,
          lastRead, runWrote, seededValue
vars == <<kind, mode, installed, source, memory, fileKey, fileBytes, form, tmp, staged,
          lastRead, runWrote, seededValue>>

\* Read evidence records the key at lookup time. A later source edit does not
\* retrospectively turn an earlier successful read into a stale hit.
Read(path, bytes, wanted, damaged) ==
    [path |-> path, bytes |-> bytes, wanted |-> wanted, damaged |-> damaged]

Init ==
    /\ kind \in Kinds /\ mode \in Modes /\ source = Base
    /\ installed = Base /\ memory = None /\ fileBytes = None /\ fileKey = None /\ form = "empty"
    /\ tmp = "none" /\ staged = None
    /\ lastRead = Read("source", Base, Base, FALSE)
    /\ runWrote = FALSE /\ seededValue = "empty"

TypeOK ==
    /\ kind \in Kinds /\ mode \in Modes /\ installed \in Keys /\ source \in Keys
    /\ memory \in Images /\ fileBytes \in Images /\ fileKey \in Images /\ form \in Forms
    /\ tmp \in {"none", "writing", "synced"} /\ staged \in Images
    /\ lastRead \in [path : {"memory","disk","source"}, bytes : Keys,
                     wanted : Keys, damaged : BOOLEAN]
    /\ runWrote \in BOOLEAN /\ seededValue \in {"empty","bytecode","xml","closure","table"}

NoStaleCacheHit == lastRead.bytes = lastRead.wanted
HeadlessRunNeverWritesCache == ~runWrote /\ (mode = "run" => tmp = "none")
AtomicCachePublish == form # "partial"
CorruptCacheSafeFallback == lastRead.damaged => lastRead.path = "source"
CrossGenerationNoLiveValueLeak == seededValue \in {"empty","bytecode","xml"}

\* OnceLock in one provider needs no second test during its bound generation.
\* Immutable VM packs are indexed again for every source lookup.
MemoryHit == memory # None /\ (kind = "projection" \/ memory = source)
FileMatches == fileKey = source
AcceptFile == form = "complete"

Lookup ==
    LET damaged == form \in {"truncated", "badDigest"}
        consult == ~MemoryHit /\ FileMatches
        path == IF MemoryHit THEN "memory"
                ELSE IF consult /\ AcceptFile THEN "disk" ELSE "source"
        bytes == CASE path = "memory" -> memory [] path = "disk" -> fileBytes
                      [] OTHER -> source
    IN /\ lastRead' = Read(path, bytes, source, consult /\ damaged)
       /\ memory' = bytes
       /\ UNCHANGED <<kind, mode, installed, source, fileKey, fileBytes, form, staged, tmp, runWrote, seededValue>>

\* The source binding is sampled at boot/reload. Keys are snapshot identities.
\* A cold CLI command has a fresh provider and VM even when a file survives.
BeginCommand(m) ==
    /\ tmp = "none" /\ mode' = m /\ source' = installed /\ memory' = None
    /\ seededValue' = "empty"
    /\ UNCHANGED <<kind, installed, fileKey, fileBytes, form, tmp, staged, lastRead, runWrote>>

SwapGeneration(key) ==
    /\ source' = key
    /\ memory' = IF kind = "projection" THEN None ELSE memory
    /\ seededValue' = IF memory = None \/ kind = "projection" THEN "empty" ELSE kind
    /\ UNCHANGED <<kind, mode, installed, fileKey, fileBytes, form, tmp, staged, lastRead, runWrote>>

EditInstallation ==
    /\ installed' \in Keys \ {installed}
    /\ UNCHANGED <<kind, mode, source, memory, fileKey, fileBytes, form, tmp, staged,
                   lastRead, runWrote, seededValue>>

ReloadUI == SwapGeneration(installed)
WatchEdit == mode = "start" /\ installed # source /\ SwapGeneration(installed)

BeginWrite ==
    /\ tmp = "none" /\ memory # None /\ mode \in {"prepare", "start"}
    /\ tmp' = "writing" /\ staged' = memory
    /\ runWrote' = (runWrote \/ mode = "run")
    /\ UNCHANGED <<kind, mode, installed, source, memory, fileKey, fileBytes, form, lastRead, seededValue>>

SyncTemp ==
    /\ tmp = "writing" /\ tmp' = "synced"
    /\ UNCHANGED <<kind, mode, installed, source, memory, fileKey, fileBytes, form, staged,
                   lastRead, runWrote, seededValue>>

Publish ==
    /\ tmp = "synced"
    /\ fileKey' = staged /\ fileBytes' = staged
    /\ form' = IF tmp = "synced" THEN "complete" ELSE "partial"
    /\ tmp' = "none" /\ staged' = None
    /\ UNCHANGED <<kind, mode, installed, source, memory, lastRead, runWrote, seededValue>>

Crash ==
    /\ tmp # "none" /\ tmp' = "none" /\ staged' = None /\ memory' = None
    /\ UNCHANGED <<kind, mode, installed, source, fileKey, fileBytes, form, lastRead, runWrote, seededValue>>

DamageDisk ==
    /\ form = "complete" /\ form' \in {"badDigest", "truncated"}
    /\ UNCHANGED <<kind, mode, installed, source, memory, fileKey, fileBytes, tmp, staged, lastRead,
                   runWrote, seededValue>>

Next == EditInstallation \/ Lookup \/ ReloadUI \/ WatchEdit \/ BeginWrite \/ SyncTemp \/ Publish
        \/ Crash \/ DamageDisk \/ \E m \in Modes : BeginCommand(m)
Spec == Init /\ [][Next]_vars
=============================================================================
