---------------------------- MODULE HotfixMerge ----------------------------
EXTENDS Integers, Sequences

\* Formal model of multi-push streaming DB2 + Hotfix merge (crates/lychee-data/src/hotfix.rs
\* and crates/lychee-data/src/db2.rs: TableIndex, Overlay::merge_with, Table::range_rows).
\* Proves streaming full-table and [rangeLo, rangeHi] range merges over 2 sequential pushes
\* match a brute-force reference oracle on BOTH values AND emitted ID sequence:
\*   - Normal valid overlay updates and pure inserts across multiple pushes
\*   - Modern Hotfix v7/v8/v9 NotPublic (preserves prior base OR prior push row)
\*   - Removed records (tombstone deletes prior row on ordinary tables; preserved table-wide
\*     when preserveKeys holds on cached-key tables 3744420815 / 35137211; later Valid restores)
\*   - Complete, strictly ascending emitted ID sequence within [rangeLo, rangeHi]

CONSTANTS
    MaxID  \* e.g. 2

VARIABLES
    baseVal,      \* [1..MaxID -> 0..1]: 0 = absent in static DB2, 1 = base row value
    patch1,       \* [1..MaxID -> {"none","valid","not_public","removed"}]: captured table push
    patch2,       \* [1..MaxID -> {"none","valid","not_public","removed"}]: second push / manual overlay
    preserveKeys, \* BOOLEAN: table-wide cached-key preservation (CACHED_KEY_TABLES with push=-1 Valid)
    rangeLo,      \* 1..MaxID: inclusive lower bound of range_rows scan
    rangeHi,      \* rangeLo..MaxID: inclusive upper bound of range_rows scan
    cursor,       \* 1..(MaxID+1): next ID to process in streaming merge
    outIds,       \* Sequence of emitted IDs within [rangeLo, rangeHi]
    outVals       \* [1..MaxID -> 0..3]: emitted value per ID (0 = absent)

vars == <<baseVal, patch1, patch2, preserveKeys, rangeLo, rangeHi, cursor, outIds, outVals>>

IDs == 1..MaxID
PatchKinds == {"none", "valid", "not_public", "removed"}

ApplyPatch(prior, kind, val, keepKeys) ==
    IF kind = "valid" THEN val
    ELSE IF kind = "removed" /\ ~keepKeys THEN 0
    ELSE prior   \* "none", "not_public", and cached-key table "removed" preserve prior row

AfterP1(id) == ApplyPatch(baseVal[id], patch1[id], 2, preserveKeys)

\* Brute-force reference semantics for any ID after sequential pushes 1 then 2:
RefVal(id) == ApplyPatch(AfterP1(id), patch2[id], 3, preserveKeys)

RECURSIVE ExpectedOutIds(_)
ExpectedOutIds(n) ==
    IF n < rangeLo THEN <<>>
    ELSE IF n <= rangeHi /\ RefVal(n) > 0 THEN Append(ExpectedOutIds(n - 1), n)
    ELSE ExpectedOutIds(n - 1)

TypeOK ==
    /\ baseVal \in [IDs -> 0..1]
    /\ patch1 \in [IDs -> PatchKinds]
    /\ patch2 \in [IDs -> PatchKinds]
    /\ preserveKeys \in BOOLEAN
    /\ rangeLo \in IDs
    /\ rangeHi \in IDs
    /\ rangeLo <= rangeHi
    /\ cursor \in 1..(MaxID + 1)
    /\ outVals \in [IDs -> 0..3]
    /\ Len(outIds) <= MaxID

\* Explore ALL combinations of base presence, two-push histories, cached-key preservation, and ranges.
Init ==
    /\ baseVal \in [IDs -> 0..1]
    /\ patch1 \in [IDs -> PatchKinds]
    /\ patch2 \in [IDs -> PatchKinds]
    /\ preserveKeys \in BOOLEAN
    /\ rangeLo \in IDs
    /\ rangeHi \in IDs
    /\ rangeLo <= rangeHi
    /\ cursor = 1
    /\ outIds = <<>>
    /\ outVals = [id \in IDs |-> 0]

StepMerge ==
    /\ cursor <= MaxID
    /\ LET id == cursor
           after1 ==
               IF patch1[id] = "valid" THEN 2
               ELSE IF patch1[id] = "removed" /\ ~preserveKeys THEN 0
               ELSE baseVal[id]
           resolved ==
               IF patch2[id] = "valid" THEN 3
               ELSE IF patch2[id] = "removed" /\ ~preserveKeys THEN 0
               ELSE after1
           inRange == (id >= rangeLo /\ id <= rangeHi)
       IN
       /\ cursor' = cursor + 1
       /\ outVals' = [outVals EXCEPT ![id] = resolved]
       /\ outIds' = IF inRange /\ resolved > 0 THEN Append(outIds, id) ELSE outIds
    /\ UNCHANGED <<baseVal, patch1, patch2, preserveKeys, rangeLo, rangeHi>>

DoneStutter ==
    /\ cursor = MaxID + 1
    /\ UNCHANGED vars

Next ==
    \/ StepMerge
    \/ DoneStutter

Spec == Init /\ [][Next]_vars

StrictlyMonotonicIDs ==
    \A i \in 1..Len(outIds) :
        \A j \in (i+1)..Len(outIds) : outIds[i] < outIds[j]

NotPublicPreservesPrior ==
    \A id \in 1..(cursor - 1) :
        /\ (patch2[id] = "not_public") => (outVals[id] = AfterP1(id))
        /\ (patch1[id] = "not_public" /\ patch2[id] = "none") => (outVals[id] = baseVal[id])

MatchesReferenceOracle ==
    /\ \A id \in 1..(cursor - 1) : outVals[id] = RefVal(id)
    /\ outIds = ExpectedOutIds(cursor - 1)

=============================================================================
