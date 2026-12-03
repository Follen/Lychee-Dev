---------------------------- MODULE HotfixMerge ----------------------------
EXTENDS Integers, Sequences

\* Formal model of multi-push streaming DB2 + Hotfix merge (crates/lychee-data/src/hotfix.rs
\* and crates/lychee-data/src/db2.rs).
\* Proves streaming merge over 2 sequential pushes per ID matches a brute-force reference
\* oracle on BOTH values AND emitted ID sequence:
\*   - Normal valid overlay updates and pure inserts across multiple pushes
\*   - Modern Hotfix v7/v8/v9 NotPublic (preserves prior base OR prior push row)
\*   - Removed records (tombstone deletes prior row; later Valid can restore)
\*   - Complete, strictly ascending emitted ID sequence (missing/duplicate rows fail)

CONSTANTS
    MaxID  \* e.g. 2

VARIABLES
    baseVal,    \* [1..MaxID -> 0..1]: 0 = absent in static DB2, 1 = base row value
    patch1,     \* [1..MaxID -> {"none","valid","not_public","removed"}]: first push
    patch2,     \* [1..MaxID -> {"none","valid","not_public","removed"}]: second push
    cursor,     \* 1..(MaxID+1): next ID to process in streaming merge
    outIds,     \* Sequence of emitted IDs
    outVals     \* [1..MaxID -> 0..3]: emitted value per ID (0 = absent)

vars == <<baseVal, patch1, patch2, cursor, outIds, outVals>>

IDs == 1..MaxID
PatchKinds == {"none", "valid", "not_public", "removed"}

ApplyPatch(prior, kind, val) ==
    IF kind = "valid" THEN val
    ELSE IF kind = "removed" THEN 0
    ELSE prior   \* "none" or "not_public" both preserve prior row

AfterP1(id) == ApplyPatch(baseVal[id], patch1[id], 2)

\* Brute-force reference semantics for any ID after sequential pushes 1 then 2:
RefVal(id) == ApplyPatch(AfterP1(id), patch2[id], 3)

RECURSIVE ExpectedOutIds(_)
ExpectedOutIds(n) ==
    IF n = 0 THEN <<>>
    ELSE IF RefVal(n) > 0 THEN Append(ExpectedOutIds(n - 1), n)
    ELSE ExpectedOutIds(n - 1)

TypeOK ==
    /\ baseVal \in [IDs -> 0..1]
    /\ patch1 \in [IDs -> PatchKinds]
    /\ patch2 \in [IDs -> PatchKinds]
    /\ cursor \in 1..(MaxID + 1)
    /\ outVals \in [IDs -> 0..3]
    /\ Len(outIds) <= MaxID

\* Explore ALL combinations of base presence and two-push hotfix histories!
Init ==
    /\ baseVal \in [IDs -> 0..1]
    /\ patch1 \in [IDs -> PatchKinds]
    /\ patch2 \in [IDs -> PatchKinds]
    /\ cursor = 1
    /\ outIds = <<>>
    /\ outVals = [id \in IDs |-> 0]

StepMerge ==
    /\ cursor <= MaxID
    /\ LET id == cursor
           after1 ==
               IF patch1[id] = "valid" THEN 2
               ELSE IF patch1[id] = "removed" THEN 0
               ELSE baseVal[id]
           resolved ==
               IF patch2[id] = "valid" THEN 3
               ELSE IF patch2[id] = "removed" THEN 0
               ELSE after1
       IN
       /\ cursor' = cursor + 1
       /\ outVals' = [outVals EXCEPT ![id] = resolved]
       /\ outIds' = IF resolved > 0 THEN Append(outIds, id) ELSE outIds
    /\ UNCHANGED <<baseVal, patch1, patch2>>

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
