------------------------ MODULE PublishUploadStages ------------------------
EXTENDS Integers

\* Formal model of multi-stage publish upload and failure recovery across
\* crates/lychee-publish/src/engine.rs and platform adapters (dd, blackbox, modus).
\* Separates journal submit-claim, remote allocation, object PUT, release registration,
\* crash/timeout to Unknown, token expiration/renewal, and readback convergence.
\* Proves:
\*   1. NoDuplicateSubmitAfterClaim: a claimed op_id never replays claim/allocate/PUT/register.
\*   2. FailedPutBlocksRegister: release registration never fires unless object PUT succeeded.
\*   3. VerifiedRequiresRemoteLanding: readback settles Verified only if remote registration landed.
\*   4. DurableRejectionTerminal: once durably Rejected, no transition ever reopens the op.

CONSTANTS
    MaxOps  \* e.g. 2

Ops == 1..MaxOps

VARIABLES
    stage,          \* [Ops -> {"none","claimed","allocated","put_ok","put_failed","registered","unknown","verified","rejected"}]
    submitClaims,   \* [Ops -> 0..2]
    allocateCalls,  \* [Ops -> 0..2]
    putCalls,       \* [Ops -> 0..2]
    putSucceeded,   \* [Ops -> BOOLEAN]
    registerCalls,  \* [Ops -> 0..2]
    remoteLanded,   \* [Ops -> BOOLEAN]: true only after RegisterRelease completes on server
    tokenFresh      \* BOOLEAN

vars == <<stage, submitClaims, allocateCalls, putCalls, putSucceeded,
          registerCalls, remoteLanded, tokenFresh>>

TypeOK ==
    /\ stage \in [Ops -> {"none", "claimed", "allocated", "put_ok", "put_failed", "registered", "unknown", "verified", "rejected"}]
    /\ submitClaims \in [Ops -> 0..2]
    /\ allocateCalls \in [Ops -> 0..2]
    /\ putCalls \in [Ops -> 0..2]
    /\ putSucceeded \in [Ops -> BOOLEAN]
    /\ registerCalls \in [Ops -> 0..2]
    /\ remoteLanded \in [Ops -> BOOLEAN]
    /\ tokenFresh \in BOOLEAN

Init ==
    /\ stage = [o \in Ops |-> "none"]
    /\ submitClaims = [o \in Ops |-> 0]
    /\ allocateCalls = [o \in Ops |-> 0]
    /\ putCalls = [o \in Ops |-> 0]
    /\ putSucceeded = [o \in Ops |-> FALSE]
    /\ registerCalls = [o \in Ops |-> 0]
    /\ remoteLanded = [o \in Ops |-> FALSE]
    /\ tokenFresh = TRUE

ClaimSubmit(o) ==
    /\ tokenFresh = TRUE
    /\ stage[o] = "none"
    /\ stage' = [stage EXCEPT ![o] = "claimed"]
    /\ submitClaims' = [submitClaims EXCEPT ![o] = @ + 1]
    /\ UNCHANGED <<allocateCalls, putCalls, putSucceeded, registerCalls, remoteLanded, tokenFresh>>

AllocateRemote(o) ==
    /\ tokenFresh = TRUE
    /\ stage[o] = "claimed"
    /\ stage' = [stage EXCEPT ![o] = "allocated"]
    /\ allocateCalls' = [allocateCalls EXCEPT ![o] = @ + 1]
    /\ UNCHANGED <<submitClaims, putCalls, putSucceeded, registerCalls, remoteLanded, tokenFresh>>

PutObjectSuccess(o) ==
    /\ stage[o] = "allocated"
    /\ stage' = [stage EXCEPT ![o] = "put_ok"]
    /\ putCalls' = [putCalls EXCEPT ![o] = @ + 1]
    /\ putSucceeded' = [putSucceeded EXCEPT ![o] = TRUE]
    /\ UNCHANGED <<submitClaims, allocateCalls, registerCalls, remoteLanded, tokenFresh>>

PutObjectFail(o) ==
    /\ stage[o] = "allocated"
    /\ stage' = [stage EXCEPT ![o] = "put_failed"]
    /\ putCalls' = [putCalls EXCEPT ![o] = @ + 1]
    /\ UNCHANGED <<submitClaims, allocateCalls, putSucceeded, registerCalls, remoteLanded, tokenFresh>>

RegisterRelease(o) ==
    /\ tokenFresh = TRUE
    /\ stage[o] = "put_ok"
    /\ stage' = [stage EXCEPT ![o] = "registered"]
    /\ registerCalls' = [registerCalls EXCEPT ![o] = @ + 1]
    /\ remoteLanded' = [remoteLanded EXCEPT ![o] = TRUE]
    /\ UNCHANGED <<submitClaims, allocateCalls, putCalls, putSucceeded, tokenFresh>>

CrashOrTimeoutUnknown(o) ==
    /\ stage[o] \in {"claimed", "allocated", "put_ok", "registered"}
    /\ stage' = [stage EXCEPT ![o] = "unknown"]
    /\ UNCHANGED <<submitClaims, allocateCalls, putCalls, putSucceeded, registerCalls, remoteLanded, tokenFresh>>

TokenExpire ==
    /\ tokenFresh = TRUE
    /\ tokenFresh' = FALSE
    /\ UNCHANGED <<stage, submitClaims, allocateCalls, putCalls, putSucceeded, registerCalls, remoteLanded>>

RenewToken ==
    /\ tokenFresh = FALSE
    /\ tokenFresh' = TRUE
    /\ UNCHANGED <<stage, submitClaims, allocateCalls, putCalls, putSucceeded, registerCalls, remoteLanded>>

ReadbackVerify(o) ==
    /\ tokenFresh = TRUE
    /\ stage[o] \in {"registered", "unknown"}
    /\ remoteLanded[o] = TRUE
    /\ stage' = [stage EXCEPT ![o] = "verified"]
    /\ UNCHANGED <<submitClaims, allocateCalls, putCalls, putSucceeded, registerCalls, remoteLanded, tokenFresh>>

SettleRejected(o) ==
    /\ stage[o] \in {"allocated", "put_failed", "registered", "unknown"}
    /\ stage' = [stage EXCEPT ![o] = "rejected"]
    /\ UNCHANGED <<submitClaims, allocateCalls, putCalls, putSucceeded, registerCalls, remoteLanded, tokenFresh>>

SettledStutter ==
    /\ \A o \in Ops : stage[o] \in {"verified", "rejected"}
    /\ UNCHANGED vars

Next ==
    \/ TokenExpire
    \/ RenewToken
    \/ \E o \in Ops :
        \/ ClaimSubmit(o)
        \/ AllocateRemote(o)
        \/ PutObjectSuccess(o)
        \/ PutObjectFail(o)
        \/ RegisterRelease(o)
        \/ CrashOrTimeoutUnknown(o)
        \/ ReadbackVerify(o)
        \/ SettleRejected(o)
    \/ SettledStutter

Spec == Init /\ [][Next]_vars

NoDuplicateSubmitAfterClaim ==
    \A o \in Ops :
        /\ submitClaims[o] <= 1
        /\ allocateCalls[o] <= 1
        /\ putCalls[o] <= 1
        /\ registerCalls[o] <= 1

FailedPutBlocksRegister ==
    \A o \in Ops : (registerCalls[o] > 0) => putSucceeded[o]

VerifiedRequiresRemoteLanding ==
    \A o \in Ops : (stage[o] = "verified") => remoteLanded[o]

DurableRejectionTerminal ==
    [][\A o \in Ops : stage[o] = "rejected" => stage'[o] = "rejected"]_vars

=============================================================================
