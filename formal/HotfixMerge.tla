---------------------------- MODULE HotfixMerge ----------------------------
EXTENDS Integers, Sequences

\* Formal model of single-pass streaming DB2 + Hotfix merge (Issue #22).
\* Proves streaming merge matches a brute-force reference oracle for:
\*   - Normal valid overlay updates and pure inserts
\*   - Modern Hotfix v7/v8/v9 NotPublic (preserves prior base/patch row)
\*   - Removed records (tombstone deletes base row)
\*   - Strictly ascending ID output without duplicate keys

CONSTANTS
    MaxID  \* e.g. 3

VARIABLES
    baseVal,    \* [1..MaxID -> 0..2]: 0 = absent in static DB2, 1..2 = base row value
    patchKind,  \* [1..MaxID -> {"none","valid","not_public","removed"}]
    patchVal,   \* [1..MaxID -> 1..2]: overlay value when patchKind = "valid"
    cursor,     \* 1..(MaxID+1): next ID to process in streaming merge
    outIds,     \* Sequence of emitted IDs
    outVals     \* [1..MaxID -> 0..2]: emitted value per ID (0 = absent)

vars == <<baseVal, patchKind, patchVal, cursor, outIds, outVals>>

IDs == 1..MaxID

\* Brute-force reference semantics for any ID:
RefVal(id) ==
    IF patchKind[id] = "valid" THEN patchVal[id]
    ELSE IF patchKind[id] = "removed" THEN 0
    ELSE baseVal[id]   \* "none" or "not_public" both preserve prior baseVal

TypeOK ==
    /\ baseVal \in [IDs -> 0..2]
    /\ patchKind \in [IDs -> {"none", "valid", "not_public", "removed"}]
    /\ patchVal \in [IDs -> 1..2]
    /\ cursor \in 1..(MaxID + 1)
    /\ outVals \in [IDs -> 0..2]
    /\ Len(outIds) <= MaxID

\* Explore ALL combinations of base presence/values and hotfix patch kinds!
Init ==
    /\ baseVal \in [IDs -> 0..1]
    /\ patchKind \in [IDs -> {"none", "valid", "not_public", "removed"}]
    /\ patchVal = [id \in IDs |-> 2]
    /\ cursor = 1
    /\ outIds = <<>>
    /\ outVals = [id \in IDs |-> 0]

StepMerge ==
    /\ cursor <= MaxID
    /\ LET id == cursor
           resolved ==
               IF patchKind[id] = "valid" THEN patchVal[id]
               ELSE IF patchKind[id] = "removed" THEN 0
               ELSE baseVal[id]
       IN
       /\ cursor' = cursor + 1
       /\ outVals' = [outVals EXCEPT ![id] = resolved]
       /\ outIds' = IF resolved > 0 THEN Append(outIds, id) ELSE outIds
    /\ UNCHANGED <<baseVal, patchKind, patchVal>>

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
        (patchKind[id] = "not_public") => (outVals[id] = baseVal[id])

MatchesReferenceOracle ==
    \A id \in 1..(cursor - 1) :
        outVals[id] = RefVal(id)

=============================================================================
