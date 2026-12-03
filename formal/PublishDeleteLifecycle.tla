----------------------- MODULE PublishDeleteLifecycle -----------------------
EXTENDS Integers

\* Formal model of multi-resource Backup -> Share reference-guarded deletion and
\* two-stage delete readback convergence across DD, Blackbox, and ModUs.
\* Proves:
\*   1. NoDeleteWhileShareActive: a backup delete call never fires while a referencing share is active.
\*   2. NoDuplicateDeleteCall: uncertain delete outcomes never replay remote delete calls.
\*   3. DeleteRequiresListAndDetailProof: backup deletion settles Deleted only after list absence AND detail/tombstone confirmation.
\*   4. ShareOnlyFromLiveBackup: no verified share ever references a deleting or deleted backup.
\*   5. DeletedIsTerminal: confirmed deletion never resurrects a backup or share.

VARIABLES
    backupState,             \* {"none", "verified", "delete_submitted", "deleted"}
    shareState,              \* {"none", "verified", "delete_submitted", "deleted"}
    backupRefCheckClear,     \* BOOLEAN: complete share pagination proved zero active references
    backupDeleteListAbsent,  \* BOOLEAN: owned list readback confirms backup absent
    backupDeleteDetailAbsent,\* BOOLEAN: detail readback confirms 404 / not-found / tombstone
    backupDeleteCalls,       \* 0..2
    shareDeleteCalls         \* 0..2

vars == <<backupState, shareState, backupRefCheckClear, backupDeleteListAbsent,
          backupDeleteDetailAbsent, backupDeleteCalls, shareDeleteCalls>>

TypeOK ==
    /\ backupState \in {"none", "verified", "delete_submitted", "deleted"}
    /\ shareState \in {"none", "verified", "delete_submitted", "deleted"}
    /\ backupRefCheckClear \in BOOLEAN
    /\ backupDeleteListAbsent \in BOOLEAN
    /\ backupDeleteDetailAbsent \in BOOLEAN
    /\ backupDeleteCalls \in 0..2
    /\ shareDeleteCalls \in 0..2

Init ==
    /\ backupState = "none"
    /\ shareState = "none"
    /\ backupRefCheckClear = FALSE
    /\ backupDeleteListAbsent = FALSE
    /\ backupDeleteDetailAbsent = FALSE
    /\ backupDeleteCalls = 0
    /\ shareDeleteCalls = 0

VerifyBackup ==
    /\ backupState = "none"
    /\ backupState' = "verified"
    /\ UNCHANGED <<shareState, backupRefCheckClear, backupDeleteListAbsent,
                   backupDeleteDetailAbsent, backupDeleteCalls, shareDeleteCalls>>

CreateShareFromBackup ==
    /\ backupState = "verified"
    /\ shareState = "none"
    /\ shareState' = "verified"
    /\ backupRefCheckClear' = FALSE
    /\ UNCHANGED <<backupState, backupDeleteListAbsent, backupDeleteDetailAbsent,
                   backupDeleteCalls, shareDeleteCalls>>

SubmitShareDelete ==
    /\ shareState = "verified"
    /\ shareDeleteCalls = 0
    /\ shareState' = "delete_submitted"
    /\ shareDeleteCalls' = shareDeleteCalls + 1
    /\ UNCHANGED <<backupState, backupRefCheckClear, backupDeleteListAbsent,
                   backupDeleteDetailAbsent, backupDeleteCalls>>

ConfirmShareDeleted ==
    /\ shareState = "delete_submitted"
    /\ shareState' = "deleted"
    /\ UNCHANGED <<backupState, backupRefCheckClear, backupDeleteListAbsent,
                   backupDeleteDetailAbsent, backupDeleteCalls, shareDeleteCalls>>

\* Complete paginated check of referencing shares passes only when no share is active or mid-delete.
CheckBackupRefsClear ==
    /\ backupState = "verified"
    /\ shareState \in {"none", "deleted"}
    /\ backupRefCheckClear' = TRUE
    /\ UNCHANGED <<backupState, shareState, backupDeleteListAbsent,
                   backupDeleteDetailAbsent, backupDeleteCalls, shareDeleteCalls>>

\* Issue backup delete at most once and only after ref check passed with no active share.
SubmitBackupDelete ==
    /\ backupState = "verified"
    /\ backupRefCheckClear = TRUE
    /\ shareState \in {"none", "deleted"}
    /\ backupDeleteCalls = 0
    /\ backupState' = "delete_submitted"
    /\ backupDeleteCalls' = backupDeleteCalls + 1
    /\ UNCHANGED <<shareState, backupRefCheckClear, backupDeleteListAbsent,
                   backupDeleteDetailAbsent, shareDeleteCalls>>

\* Stage 1 delete readback: resource is absent from complete author list.
ObserveBackupListAbsent ==
    /\ backupState = "delete_submitted"
    /\ backupDeleteListAbsent' = TRUE
    /\ UNCHANGED <<backupState, shareState, backupRefCheckClear,
                   backupDeleteDetailAbsent, backupDeleteCalls, shareDeleteCalls>>

\* Stage 2 delete readback: detail endpoint returns authoritative 404 / not-found / tombstone.
ObserveBackupDetailAbsent ==
    /\ backupState = "delete_submitted"
    /\ backupDeleteListAbsent = TRUE
    /\ backupDeleteDetailAbsent' = TRUE
    /\ UNCHANGED <<backupState, shareState, backupRefCheckClear,
                   backupDeleteListAbsent, backupDeleteCalls, shareDeleteCalls>>

\* Settle backup Deleted only when both list absence and detail confirmation hold.
SettleBackupDeleted ==
    /\ backupState = "delete_submitted"
    /\ backupDeleteListAbsent = TRUE
    /\ backupDeleteDetailAbsent = TRUE
    /\ backupState' = "deleted"
    /\ UNCHANGED <<shareState, backupRefCheckClear, backupDeleteListAbsent,
                   backupDeleteDetailAbsent, backupDeleteCalls, shareDeleteCalls>>

SettledStutter ==
    /\ backupState = "deleted"
    /\ shareState \in {"none", "deleted"}
    /\ UNCHANGED vars

Next ==
    \/ VerifyBackup
    \/ CreateShareFromBackup
    \/ SubmitShareDelete
    \/ ConfirmShareDeleted
    \/ CheckBackupRefsClear
    \/ SubmitBackupDelete
    \/ ObserveBackupListAbsent
    \/ ObserveBackupDetailAbsent
    \/ SettleBackupDeleted
    \/ SettledStutter

Spec == Init /\ [][Next]_vars

\* ---- Core Safety Invariants & Action Properties ----

NoDeleteWhileShareActive ==
    (backupDeleteCalls > 0) => (shareState \in {"none", "deleted"})

NoDuplicateDeleteCall ==
    backupDeleteCalls <= 1 /\ shareDeleteCalls <= 1

DeleteRequiresListAndDetailProof ==
    (backupState = "deleted") => (backupDeleteListAbsent /\ backupDeleteDetailAbsent)

ShareOnlyFromLiveBackup ==
    (shareState = "verified") => (backupState = "verified")

DeletedIsTerminal ==
    [][(backupState = "deleted" => backupState' = "deleted")
       /\ (shareState = "deleted" => shareState' = "deleted")]_vars

=============================================================================
