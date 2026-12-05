------------------------ MODULE PublishUploadStages ------------------------
EXTENDS Integers

\* Formal model of multi-stage publish upload and failure recovery across
\* crates/lychee-publish/src/engine.rs and platform adapters (dd, blackbox, modus).
\* Separates journal submit-claim, remote allocation, archive object PUT, media object PUT,
\* release registration, crash/timeout to Unknown, token expiration/renewal, and readback
\* convergence (unique match vs ambiguous multi-candidate readback under server repack).
\* Proves:
\*   1. NoDuplicateSubmitAfterClaim: a claimed op_id never replays claim/allocate/PUT/mediaPUT/register.
\*   2. FailedPutBlocksRegister: release registration never fires unless archive PUT succeeded.
\*   3. FailedMediaPutBlocksRegister: release registration never fires unless media PUT succeeded.
\*   4. VerifiedRequiresRemoteLanding: readback settles Verified only if remote registration landed.
\*   5. AmbiguousReadbackNeverVerifies: readback settles Verified only on a unique non-baseline match.
\*   6. DurableRejectionTerminal: once durably Rejected, no transition ever reopens the op.

CONSTANTS
    MaxOps  \* e.g. 2

Ops == 1..MaxOps

VARIABLES
    stage,              \* [Ops -> {"none","claimed","allocated","put_ok","put_failed","media_ok","media_failed","registered","unknown","verified","rejected"}]
    submitClaims,       \* [Ops -> 0..2]
    allocateCalls,      \* [Ops -> 0..2]
    putCalls,           \* [Ops -> 0..2]
    putSucceeded,       \* [Ops -> BOOLEAN]
    mediaPutCalls,      \* [Ops -> 0..2]
    mediaPutSucceeded,  \* [Ops -> BOOLEAN]
    registerCalls,      \* [Ops -> 0..2]
    remoteLanded,       \* [Ops -> BOOLEAN]: true only after RegisterRelease completes on server
    readbackCandidates, \* [Ops -> {"none","unique","ambiguous"}]
    tokenFresh          \* BOOLEAN

vars == <<stage, submitClaims, allocateCalls, putCalls, putSucceeded,
          mediaPutCalls, mediaPutSucceeded, registerCalls, remoteLanded,
          readbackCandidates, tokenFresh>>

TypeOK ==
    /\ stage \in [Ops -> {"none", "claimed", "allocated", "put_ok", "put_failed", "media_ok", "media_failed", "registered", "unknown", "verified", "rejected"}]
    /\ submitClaims \in [Ops -> 0..2]
    /\ allocateCalls \in [Ops -> 0..2]
    /\ putCalls \in [Ops -> 0..2]
    /\ putSucceeded \in [Ops -> BOOLEAN]
    /\ mediaPutCalls \in [Ops -> 0..2]
    /\ mediaPutSucceeded \in [Ops -> BOOLEAN]
    /\ registerCalls \in [Ops -> 0..2]
    /\ remoteLanded \in [Ops -> BOOLEAN]
    /\ readbackCandidates \in [Ops -> {"none", "unique", "ambiguous"}]
    /\ tokenFresh \in BOOLEAN

Init ==
    /\ stage = [o \in Ops |-> "none"]
    /\ submitClaims = [o \in Ops |-> 0]
    /\ allocateCalls = [o \in Ops |-> 0]
    /\ putCalls = [o \in Ops |-> 0]
    /\ putSucceeded = [o \in Ops |-> FALSE]
    /\ mediaPutCalls = [o \in Ops |-> 0]
    /\ mediaPutSucceeded = [o \in Ops |-> FALSE]
    /\ registerCalls = [o \in Ops |-> 0]
    /\ remoteLanded = [o \in Ops |-> FALSE]
    /\ readbackCandidates = [o \in Ops |-> "none"]
    /\ tokenFresh = TRUE

ClaimSubmit(o) ==
    /\ tokenFresh = TRUE
    /\ stage[o] = "none"
    /\ stage' = [stage EXCEPT ![o] = "claimed"]
    /\ submitClaims' = [submitClaims EXCEPT ![o] = @ + 1]
    /\ UNCHANGED <<allocateCalls, putCalls, putSucceeded, mediaPutCalls, mediaPutSucceeded, registerCalls, remoteLanded, readbackCandidates, tokenFresh>>

AllocateRemote(o) ==
    /\ tokenFresh = TRUE
    /\ stage[o] = "claimed"
    /\ stage' = [stage EXCEPT ![o] = "allocated"]
    /\ allocateCalls' = [allocateCalls EXCEPT ![o] = @ + 1]
    /\ UNCHANGED <<submitClaims, putCalls, putSucceeded, mediaPutCalls, mediaPutSucceeded, registerCalls, remoteLanded, readbackCandidates, tokenFresh>>

PutObjectSuccess(o) ==
    /\ stage[o] = "allocated"
    /\ stage' = [stage EXCEPT ![o] = "put_ok"]
    /\ putCalls' = [putCalls EXCEPT ![o] = @ + 1]
    /\ putSucceeded' = [putSucceeded EXCEPT ![o] = TRUE]
    /\ UNCHANGED <<submitClaims, allocateCalls, mediaPutCalls, mediaPutSucceeded, registerCalls, remoteLanded, readbackCandidates, tokenFresh>>

PutObjectFail(o) ==
    /\ stage[o] = "allocated"
    /\ stage' = [stage EXCEPT ![o] = "put_failed"]
    /\ putCalls' = [putCalls EXCEPT ![o] = @ + 1]
    /\ UNCHANGED <<submitClaims, allocateCalls, putSucceeded, mediaPutCalls, mediaPutSucceeded, registerCalls, remoteLanded, readbackCandidates, tokenFresh>>

PutMediaSuccess(o) ==
    /\ stage[o] = "put_ok"
    /\ stage' = [stage EXCEPT ![o] = "media_ok"]
    /\ mediaPutCalls' = [mediaPutCalls EXCEPT ![o] = @ + 1]
    /\ mediaPutSucceeded' = [mediaPutSucceeded EXCEPT ![o] = TRUE]
    /\ UNCHANGED <<submitClaims, allocateCalls, putCalls, putSucceeded, registerCalls, remoteLanded, readbackCandidates, tokenFresh>>

PutMediaFail(o) ==
    /\ stage[o] = "put_ok"
    /\ stage' = [stage EXCEPT ![o] = "media_failed"]
    /\ mediaPutCalls' = [mediaPutCalls EXCEPT ![o] = @ + 1]
    /\ UNCHANGED <<submitClaims, allocateCalls, putCalls, putSucceeded, mediaPutSucceeded, registerCalls, remoteLanded, readbackCandidates, tokenFresh>>

RegisterRelease(o) ==
    /\ tokenFresh = TRUE
    /\ stage[o] = "media_ok"
    /\ stage' = [stage EXCEPT ![o] = "registered"]
    /\ registerCalls' = [registerCalls EXCEPT ![o] = @ + 1]
    /\ remoteLanded' = [remoteLanded EXCEPT ![o] = TRUE]
    /\ UNCHANGED <<submitClaims, allocateCalls, putCalls, putSucceeded, mediaPutCalls, mediaPutSucceeded, readbackCandidates, tokenFresh>>

CrashOrTimeoutUnknown(o) ==
    /\ stage[o] \in {"claimed", "allocated", "put_ok", "media_ok", "registered"}
    /\ stage' = [stage EXCEPT ![o] = "unknown"]
    /\ UNCHANGED <<submitClaims, allocateCalls, putCalls, putSucceeded, mediaPutCalls, mediaPutSucceeded, registerCalls, remoteLanded, readbackCandidates, tokenFresh>>

TokenExpire ==
    /\ tokenFresh = TRUE
    /\ tokenFresh' = FALSE
    /\ UNCHANGED <<stage, submitClaims, allocateCalls, putCalls, putSucceeded, mediaPutCalls, mediaPutSucceeded, registerCalls, remoteLanded, readbackCandidates>>

RenewToken ==
    /\ tokenFresh = FALSE
    /\ tokenFresh' = TRUE
    /\ UNCHANGED <<stage, submitClaims, allocateCalls, putCalls, putSucceeded, mediaPutCalls, mediaPutSucceeded, registerCalls, remoteLanded, readbackCandidates>>

ObserveReadback(o, match) ==
    /\ tokenFresh = TRUE
    /\ stage[o] \in {"registered", "unknown"}
    /\ remoteLanded[o] = TRUE
    /\ match \in {"unique", "ambiguous"}
    /\ readbackCandidates[o] /= match
    /\ readbackCandidates' = [readbackCandidates EXCEPT ![o] = match]
    /\ UNCHANGED <<stage, submitClaims, allocateCalls, putCalls, putSucceeded, mediaPutCalls, mediaPutSucceeded, registerCalls, remoteLanded, tokenFresh>>

ReadbackVerify(o) ==
    /\ tokenFresh = TRUE
    /\ stage[o] \in {"registered", "unknown"}
    /\ remoteLanded[o] = TRUE
    /\ readbackCandidates[o] = "unique"
    /\ stage' = [stage EXCEPT ![o] = "verified"]
    /\ UNCHANGED <<submitClaims, allocateCalls, putCalls, putSucceeded, mediaPutCalls, mediaPutSucceeded, registerCalls, remoteLanded, readbackCandidates, tokenFresh>>

SettleRejected(o) ==
    /\ stage[o] \in {"allocated", "put_failed", "media_failed", "registered", "unknown"}
    /\ stage' = [stage EXCEPT ![o] = "rejected"]
    /\ UNCHANGED <<submitClaims, allocateCalls, putCalls, putSucceeded, mediaPutCalls, mediaPutSucceeded, registerCalls, remoteLanded, readbackCandidates, tokenFresh>>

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
        \/ PutMediaSuccess(o)
        \/ PutMediaFail(o)
        \/ RegisterRelease(o)
        \/ CrashOrTimeoutUnknown(o)
        \/ \E match \in {"unique", "ambiguous"} : ObserveReadback(o, match)
        \/ ReadbackVerify(o)
        \/ SettleRejected(o)
    \/ SettledStutter

Spec == Init /\ [][Next]_vars

NoDuplicateSubmitAfterClaim ==
    \A o \in Ops :
        /\ submitClaims[o] <= 1
        /\ allocateCalls[o] <= 1
        /\ putCalls[o] <= 1
        /\ mediaPutCalls[o] <= 1
        /\ registerCalls[o] <= 1

FailedPutBlocksRegister ==
    \A o \in Ops : (registerCalls[o] > 0) => putSucceeded[o]

FailedMediaPutBlocksRegister ==
    \A o \in Ops : (registerCalls[o] > 0) => mediaPutSucceeded[o]

VerifiedRequiresRemoteLanding ==
    \A o \in Ops : (stage[o] = "verified") => remoteLanded[o]

AmbiguousReadbackNeverVerifies ==
    \A o \in Ops : (stage[o] = "verified") => (readbackCandidates[o] = "unique")

DurableRejectionTerminal ==
    [][\A o \in Ops : stage[o] = "rejected" => stage'[o] = "rejected"]_vars

=============================================================================
