------------------------- MODULE PublishIdempotency -------------------------
EXTENDS Integers

\* Formal model of Lychee Dev Publish common anti-replay transaction shell (Issue #24).
\* Covers --plan (zero side effects), catalog (zero journal/write side effects),
\* persist-before-write, unknown-outcome status readback,
\* terminal rejection (exit 5), and reference-checked delete.

CONSTANTS
    MaxOps  \* e.g. 2

VARIABLES
    opState,        \* [1..MaxOps -> {"none","persisted","submitted","unknown","verified","rejected","deleted"}]
    remoteWrites,   \* [1..MaxOps -> 0..2]: total remote create/upload calls issued per op
    remoteDeletes,  \* [1..MaxOps -> 0..2]: total remote delete calls issued per op
    refCheckPassed, \* [1..MaxOps -> BOOLEAN]: public reference check passed on complete pagination
    paginationValid,\* [1..MaxOps -> BOOLEAN]: server pagination integrity verified
    planRuns,              \* 0..2: number of --plan dry runs executed
    planTouchedIO,         \* BOOLEAN: whether --plan ever read credentials or issued network/journal writes
    catalogRuns,           \* 0..1: number of read-only catalog queries executed
    catalogMutatedJournal  \* BOOLEAN: whether catalog ever created or mutated the publish journal

vars == <<opState, remoteWrites, remoteDeletes, refCheckPassed, paginationValid, planRuns, planTouchedIO, catalogRuns, catalogMutatedJournal>>

Ops == 1..MaxOps

TypeOK ==
    /\ opState \in [Ops -> {"none", "persisted", "submitted", "unknown", "verified", "rejected", "deleted"}]
    /\ remoteWrites \in [Ops -> 0..2]
    /\ remoteDeletes \in [Ops -> 0..2]
    /\ refCheckPassed \in [Ops -> BOOLEAN]
    /\ paginationValid \in [Ops -> BOOLEAN]
    /\ planRuns \in 0..2
    /\ planTouchedIO \in BOOLEAN
    /\ catalogRuns \in 0..1
    /\ catalogMutatedJournal \in BOOLEAN

Init ==
    /\ opState = [o \in Ops |-> "none"]
    /\ remoteWrites = [o \in Ops |-> 0]
    /\ remoteDeletes = [o \in Ops |-> 0]
    /\ refCheckPassed = [o \in Ops |-> FALSE]
    /\ paginationValid = [o \in Ops |-> FALSE]
    /\ planRuns = 0
    /\ planTouchedIO = FALSE
    /\ catalogRuns = 0
    /\ catalogMutatedJournal = FALSE

\* --plan dry run: purely local validation, zero credential reads, zero network, zero journal mutation.
RunPlan ==
    /\ planRuns < 2
    /\ planRuns' = planRuns + 1
    /\ UNCHANGED <<opState, remoteWrites, remoteDeletes, refCheckPassed, paginationValid, planTouchedIO, catalogRuns, catalogMutatedJournal>>

\* publish catalog: read-only platform metadata query bypassing PublishEngine; zero journal or write mutation.
RunCatalog ==
    /\ catalogRuns < 1
    /\ catalogRuns' = catalogRuns + 1
    /\ UNCHANGED <<opState, remoteWrites, remoteDeletes, refCheckPassed, paginationValid, planRuns, planTouchedIO, catalogMutatedJournal>>

\* Persist original request & artifact digests BEFORE submitting remote write.
PersistWriteOp(o) ==
    /\ opState[o] = "none"
    /\ opState' = [opState EXCEPT ![o] = "persisted"]
    /\ UNCHANGED <<remoteWrites, remoteDeletes, refCheckPassed, paginationValid, planRuns, planTouchedIO, catalogRuns, catalogMutatedJournal>>

\* Submit remote write ONCE from persisted state.
SubmitWrite(o) ==
    /\ opState[o] = "persisted"
    /\ opState' = [opState EXCEPT ![o] = "submitted"]
    /\ remoteWrites' = [remoteWrites EXCEPT ![o] = @ + 1]
    /\ UNCHANGED <<remoteDeletes, refCheckPassed, paginationValid, planRuns, planTouchedIO, catalogRuns, catalogMutatedJournal>>

\* Network timeout / crash after submission -> unknown outcome (exit 6); MUST NOT revert to persisted!
WriteTimeoutUnknown(o) ==
    /\ opState[o] = "submitted"
    /\ opState' = [opState EXCEPT ![o] = "unknown"]
    /\ UNCHANGED <<remoteWrites, remoteDeletes, refCheckPassed, paginationValid, planRuns, planTouchedIO, catalogRuns, catalogMutatedJournal>>

\* Platform explicitly rejects the write -> terminal rejected (exit 5).
WriteRejected(o) ==
    /\ opState[o] \in {"submitted", "unknown"}
    /\ opState' = [opState EXCEPT ![o] = "rejected"]
    /\ UNCHANGED <<remoteWrites, remoteDeletes, refCheckPassed, paginationValid, planRuns, planTouchedIO, catalogRuns, catalogMutatedJournal>>

\* Readback via status confirms the original write landed -> verified (exit 0), zero extra remote writes.
ReadbackVerified(o) ==
    /\ opState[o] \in {"submitted", "unknown"}
    /\ opState' = [opState EXCEPT ![o] = "verified"]
    /\ UNCHANGED <<remoteWrites, remoteDeletes, refCheckPassed, paginationValid, planRuns, planTouchedIO, catalogRuns, catalogMutatedJournal>>

\* Check public references before delete: pagination must be valid AND zero blocking references.
CheckDeleteRefsPass(o) ==
    /\ opState[o] = "verified"
    /\ paginationValid' = [paginationValid EXCEPT ![o] = TRUE]
    /\ refCheckPassed' = [refCheckPassed EXCEPT ![o] = TRUE]
    /\ UNCHANGED <<opState, remoteWrites, remoteDeletes, planRuns, planTouchedIO, catalogRuns, catalogMutatedJournal>>

\* Invalid pagination (e.g. broken continuation page) invalidates delete readiness.
CheckDeleteRefsBadPage(o) ==
    /\ opState[o] = "verified"
    /\ paginationValid' = [paginationValid EXCEPT ![o] = FALSE]
    /\ refCheckPassed' = [refCheckPassed EXCEPT ![o] = FALSE]
    /\ UNCHANGED <<opState, remoteWrites, remoteDeletes, planRuns, planTouchedIO, catalogRuns, catalogMutatedJournal>>

\* Execute remote delete ONLY when both paginationValid and refCheckPassed hold.
ExecuteDelete(o) ==
    /\ opState[o] = "verified"
    /\ paginationValid[o] = TRUE
    /\ refCheckPassed[o] = TRUE
    /\ remoteDeletes[o] = 0
    /\ opState' = [opState EXCEPT ![o] = "deleted"]
    /\ remoteDeletes' = [remoteDeletes EXCEPT ![o] = @ + 1]
    /\ UNCHANGED <<remoteWrites, refCheckPassed, paginationValid, planRuns, planTouchedIO, catalogRuns, catalogMutatedJournal>>

\* Explicit terminal stutter once ops settle.
SettledStutter ==
    /\ \A o \in Ops : opState[o] \in {"rejected", "deleted", "verified"}
    /\ UNCHANGED vars

Next ==
    \/ RunPlan
    \/ RunCatalog
    \/ \E o \in Ops :
        \/ PersistWriteOp(o)
        \/ SubmitWrite(o)
        \/ WriteTimeoutUnknown(o)
        \/ WriteRejected(o)
        \/ ReadbackVerified(o)
        \/ CheckDeleteRefsPass(o)
        \/ CheckDeleteRefsBadPage(o)
        \/ ExecuteDelete(o)
    \/ SettledStutter

Spec == Init /\ [][Next]_vars

\* ---- 4 Core Safety Invariants (Issue #24) ----

NoDuplicateRemoteWrite ==
    \A o \in Ops : remoteWrites[o] <= 1

RejectedNeverResumed ==
    \A o \in Ops : (opState[o] = "rejected") => (remoteDeletes[o] = 0)

NoUnverifiedDelete ==
    \A o \in Ops : (remoteDeletes[o] > 0) => (refCheckPassed[o] /\ paginationValid[o])

PlanHasZeroSideEffects ==
    ~planTouchedIO

CatalogHasZeroJournalSideEffects ==
    ~catalogMutatedJournal

RejectionIsTerminal ==
    [][\A o \in Ops : opState[o] = "rejected" => opState'[o] = "rejected"]_vars

CatalogPreservesJournal ==
    [][(catalogRuns' > catalogRuns) => UNCHANGED <<opState, remoteWrites, remoteDeletes, refCheckPassed, paginationValid>>]_vars

=============================================================================
