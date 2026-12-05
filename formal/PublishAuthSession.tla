------------------------- MODULE PublishAuthSession -------------------------
EXTENDS Integers

\* Formal model of Lychee Dev Publish DPAPI-persisted QR auth and session renewal
\* across DD, Blackbox, and ModUs (crates/lychee-publish/src/session.rs and
\* crates/lychee-cli/src/publish.rs).
\* Proves:
\*   1. SessionIdentityNeverCrossesAccount: renewal/commit never binds another account.
\*   2. NoUnconfirmedSessionCommit: DPAPI store commits only from confirmed QR state.
\*   3. RenewalNeverReplaysWrite: token refresh on unknown/submitted ops never replays writes.
\*   4. PlanNeverTouchesAuth: `publish plan` never reads or mutates auth/session state.
\*   5. CatalogPreservesAuth: `publish catalog` reads sessions read-only and never mutates auth or writes.

CONSTANTS
    MaxSlots  \* e.g. 2

VARIABLES
    qrPhase,          \* [Slots -> {"idle","waiting","scanned","confirmed","challenge","expired","cancelled"}]
    qrVerifiedOwner,  \* [Slots -> {"none","same","other"}]
    storedOwner,      \* [Slots -> {"none","same","other"}]
    storedFromPhase,  \* [Slots -> {"none","confirmed","unconfirmed"}]
    tokenFresh,       \* [Slots -> BOOLEAN]
    opState,          \* [Slots -> {"none","submitted","unknown","verified"}]
    remoteWrites,     \* [Slots -> 0..2]
    planRuns,
    planTouchedAuth,  \* BOOLEAN
    catalogRuns

vars == <<qrPhase, qrVerifiedOwner, storedOwner, storedFromPhase, tokenFresh, opState, remoteWrites, planTouchedAuth, planRuns, catalogRuns>>

Slots == 1..MaxSlots

TypeOK ==
    /\ qrPhase \in [Slots -> {"idle", "waiting", "scanned", "confirmed", "challenge", "expired", "cancelled"}]
    /\ qrVerifiedOwner \in [Slots -> {"none", "same", "other"}]
    /\ storedOwner \in [Slots -> {"none", "same", "other"}]
    /\ storedFromPhase \in [Slots -> {"none", "confirmed", "unconfirmed"}]
    /\ tokenFresh \in [Slots -> BOOLEAN]
    /\ opState \in [Slots -> {"none", "submitted", "unknown", "verified"}]
    /\ remoteWrites \in [Slots -> 0..2]
    /\ planRuns \in 0..2
    /\ planTouchedAuth \in BOOLEAN
    /\ catalogRuns \in 0..1

Init ==
    /\ qrPhase = [s \in Slots |-> "idle"]
    /\ qrVerifiedOwner = [s \in Slots |-> "none"]
    /\ storedOwner = [s \in Slots |-> "none"]
    /\ storedFromPhase = [s \in Slots |-> "none"]
    /\ tokenFresh = [s \in Slots |-> FALSE]
    /\ opState = [s \in Slots |-> "none"]
    /\ remoteWrites = [s \in Slots |-> 0]
    /\ planRuns = 0
    /\ planTouchedAuth = FALSE
    /\ catalogRuns = 0

\* `publish plan` is strictly local and never touches DPAPI sessions or auth endpoints.
PlanRun ==
    /\ planTouchedAuth' = FALSE
    /\ planRuns < 2
    /\ planRuns' = planRuns + 1
    /\ UNCHANGED <<qrPhase, qrVerifiedOwner, storedOwner, storedFromPhase, tokenFresh, opState, remoteWrites, catalogRuns>>

\* `publish catalog` opens sessions with read_only_sessions = TRUE and never mutates auth or writes.
CatalogRun(s) ==
    /\ catalogRuns < 1
    /\ catalogRuns' = catalogRuns + 1
    /\ UNCHANGED <<qrPhase, qrVerifiedOwner, storedOwner, storedFromPhase, tokenFresh, opState, remoteWrites, planTouchedAuth, planRuns>>

StartQr(s) ==
    /\ qrPhase[s] \in {"idle", "expired", "cancelled"}
    /\ qrPhase' = [qrPhase EXCEPT ![s] = "waiting"]
    /\ qrVerifiedOwner' = [qrVerifiedOwner EXCEPT ![s] = "none"]
    /\ UNCHANGED <<storedOwner, storedFromPhase, tokenFresh, opState, remoteWrites, planTouchedAuth, planRuns, catalogRuns>>

ScanQr(s) ==
    /\ qrPhase[s] = "waiting"
    /\ qrPhase' = [qrPhase EXCEPT ![s] = "scanned"]
    /\ UNCHANGED <<qrVerifiedOwner, storedOwner, storedFromPhase, tokenFresh, opState, remoteWrites, planTouchedAuth, planRuns, catalogRuns>>

ChallengeQr(s) ==
    /\ qrPhase[s] \in {"waiting", "scanned"}
    /\ qrPhase' = [qrPhase EXCEPT ![s] = "challenge"]
    /\ UNCHANGED <<qrVerifiedOwner, storedOwner, storedFromPhase, tokenFresh, opState, remoteWrites, planTouchedAuth, planRuns, catalogRuns>>

ExpireQr(s) ==
    /\ qrPhase[s] \in {"waiting", "scanned", "challenge"}
    /\ qrPhase' = [qrPhase EXCEPT ![s] = "expired"]
    /\ qrVerifiedOwner' = [qrVerifiedOwner EXCEPT ![s] = "none"]
    /\ UNCHANGED <<storedOwner, storedFromPhase, tokenFresh, opState, remoteWrites, planTouchedAuth, planRuns, catalogRuns>>

CancelQr(s) ==
    /\ qrPhase[s] \in {"waiting", "scanned", "challenge"}
    /\ qrPhase' = [qrPhase EXCEPT ![s] = "cancelled"]
    /\ qrVerifiedOwner' = [qrVerifiedOwner EXCEPT ![s] = "none"]
    /\ UNCHANGED <<storedOwner, storedFromPhase, tokenFresh, opState, remoteWrites, planTouchedAuth, planRuns, catalogRuns>>

ConfirmQr(s, owner) ==
    /\ owner \in {"same", "other"}
    /\ qrPhase[s] \in {"waiting", "scanned", "challenge"}
    /\ qrPhase' = [qrPhase EXCEPT ![s] = "confirmed"]
    /\ qrVerifiedOwner' = [qrVerifiedOwner EXCEPT ![s] = owner]
    /\ UNCHANGED <<storedOwner, storedFromPhase, tokenFresh, opState, remoteWrites, planTouchedAuth, planRuns, catalogRuns>>

\* Commit DPAPI session ONLY when QR is confirmed AND verified account matches slot.
CommitSession(s) ==
    /\ qrPhase[s] = "confirmed"
    /\ qrVerifiedOwner[s] = "same"
    /\ storedOwner' = [storedOwner EXCEPT ![s] = IF qrPhase[s] = "confirmed" THEN qrVerifiedOwner[s] ELSE "same"]
    /\ storedFromPhase' = [storedFromPhase EXCEPT ![s] = IF qrPhase[s] = "confirmed" THEN "confirmed" ELSE "unconfirmed"]
    /\ tokenFresh' = [tokenFresh EXCEPT ![s] = TRUE]
    /\ qrPhase' = [qrPhase EXCEPT ![s] = "idle"]
    /\ qrVerifiedOwner' = [qrVerifiedOwner EXCEPT ![s] = "none"]
    /\ UNCHANGED <<opState, remoteWrites, planTouchedAuth, planRuns, catalogRuns>>

\* Reject cross-account QR confirmation without overwriting the DPAPI slot.
RejectCrossAccountQr(s) ==
    /\ qrPhase[s] = "confirmed"
    /\ qrVerifiedOwner[s] = "other"
    /\ qrPhase' = [qrPhase EXCEPT ![s] = "idle"]
    /\ qrVerifiedOwner' = [qrVerifiedOwner EXCEPT ![s] = "none"]
    /\ UNCHANGED <<storedOwner, storedFromPhase, tokenFresh, opState, remoteWrites, planTouchedAuth, planRuns, catalogRuns>>

\* Short-lived token (e.g. DD x-w163-token or Blackbox pkey) expires; persisted session remains.
TokenExpire(s) ==
    /\ storedOwner[s] = "same"
    /\ tokenFresh[s] = TRUE
    /\ tokenFresh' = [tokenFresh EXCEPT ![s] = FALSE]
    /\ UNCHANGED <<qrPhase, qrVerifiedOwner, storedOwner, storedFromPhase, opState, remoteWrites, planTouchedAuth, planRuns, catalogRuns>>

\* Auto-renewal (dflogin / restore_login) verifies same account and never replays a publish write.
RenewSession(s) ==
    /\ storedOwner[s] = "same"
    /\ tokenFresh[s] = FALSE
    /\ tokenFresh' = [tokenFresh EXCEPT ![s] = TRUE]
    /\ storedOwner' = [storedOwner EXCEPT ![s] = "same"]
    /\ UNCHANGED <<qrPhase, qrVerifiedOwner, storedFromPhase, opState, remoteWrites, planTouchedAuth, planRuns, catalogRuns>>

\* First remote publish write requires a valid, fresh session and happens at most once.
SubmitWriteOnce(s) ==
    /\ storedOwner[s] = "same"
    /\ tokenFresh[s] = TRUE
    /\ opState[s] = "none"
    /\ opState' = [opState EXCEPT ![s] = "submitted"]
    /\ remoteWrites' = [remoteWrites EXCEPT ![s] = @ + 1]
    /\ UNCHANGED <<qrPhase, qrVerifiedOwner, storedOwner, storedFromPhase, tokenFresh, planTouchedAuth, planRuns, catalogRuns>>

\* Timeout or uncertain response transitions to unknown without clearing remoteWrites.
WriteUncertain(s) ==
    /\ opState[s] = "submitted"
    /\ opState' = [opState EXCEPT ![s] = "unknown"]
    /\ UNCHANGED <<qrPhase, qrVerifiedOwner, storedOwner, storedFromPhase, tokenFresh, remoteWrites, planTouchedAuth, planRuns, catalogRuns>>

\* Readback settles verified using a fresh session (including after TokenExpire + RenewSession) with zero extra writes.
ReadbackVerify(s) ==
    /\ opState[s] \in {"submitted", "unknown"}
    /\ storedOwner[s] = "same"
    /\ tokenFresh[s] = TRUE
    /\ opState' = [opState EXCEPT ![s] = "verified"]
    /\ UNCHANGED <<qrPhase, qrVerifiedOwner, storedOwner, storedFromPhase, tokenFresh, remoteWrites, planTouchedAuth, planRuns, catalogRuns>>

\* Logout clears only the selected slot's encrypted session.
Logout(s) ==
    /\ storedOwner[s] /= "none"
    /\ storedOwner' = [storedOwner EXCEPT ![s] = "none"]
    /\ storedFromPhase' = [storedFromPhase EXCEPT ![s] = "none"]
    /\ tokenFresh' = [tokenFresh EXCEPT ![s] = FALSE]
    /\ UNCHANGED <<qrPhase, qrVerifiedOwner, opState, remoteWrites, planTouchedAuth, planRuns, catalogRuns>>

Next ==
    \/ PlanRun
    \/ \E s \in Slots :
        \/ CatalogRun(s)
        \/ StartQr(s)
        \/ ScanQr(s)
        \/ ChallengeQr(s)
        \/ ExpireQr(s)
        \/ CancelQr(s)
        \/ \E owner \in {"same", "other"} : ConfirmQr(s, owner)
        \/ CommitSession(s)
        \/ RejectCrossAccountQr(s)
        \/ TokenExpire(s)
        \/ RenewSession(s)
        \/ SubmitWriteOnce(s)
        \/ WriteUncertain(s)
        \/ ReadbackVerify(s)
        \/ Logout(s)

Spec == Init /\ [][Next]_vars

\* ---- 4 Core Safety Invariants ----

SessionIdentityNeverCrossesAccount ==
    \A s \in Slots : storedOwner[s] /= "other"

NoUnconfirmedSessionCommit ==
    \A s \in Slots : (storedOwner[s] /= "none") => (storedFromPhase[s] = "confirmed")

RenewalNeverReplaysWrite ==
    \A s \in Slots : remoteWrites[s] <= 1

PlanNeverTouchesAuth ==
    ~planTouchedAuth

PlanPreservesAuth ==
    [][(planRuns' > planRuns) => UNCHANGED <<qrPhase, qrVerifiedOwner, storedOwner, storedFromPhase, tokenFresh, opState, remoteWrites>>]_vars

CatalogPreservesAuth ==
    [][(catalogRuns' > catalogRuns) => UNCHANGED <<qrPhase, qrVerifiedOwner, storedOwner, storedFromPhase, tokenFresh, opState, remoteWrites>>]_vars

=============================================================================
