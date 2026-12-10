------------------------ MODULE DdBackupSharePipeline ------------------------
EXTENDS Integers

\* Formal model of the NetEase DD local backup-pack and share backup-swap
\* pipeline across:
\*   - crates/lychee-publish/src/platforms/dd_backup.rs (`pack_dd_backup`, `backup_bundle`)
\*   - crates/lychee-publish/src/platforms/dd_share.rs (`build_share_form`, `resolved_evidence`, `selection_diff`)
\*   - crates/lychee-publish/src/platforms/dd.rs (`Dd::submit`, `Dd::verify_with_diagnostic`, `Dd::backup_references`)
\*   - crates/lychee-publish/src/engine.rs (`PublishEngine::outcome`)
\*
\* Proves:
\*   1. PackNeverTouchesGameRoot: backup packing never writes inside a game root.
\*   2. PackPublishedOnlyAfterSelfVerify: outer ZIP is published only after outside-root
\*      validation, `backup_bundle` self-verification, and atomic temp cleanup.
\*   3. NoStaleComponentOnBackupSwap: swapping `backup_sn` to v2 never submits v1's
\*      components, unstripped selector helpers, or invalid WA account bindings.
\*   4. CrossGameAndRetailScopeSafe: backup swaps require matching `game_type`, and
\*      non-retail shares (e.g. game_type 7) never submit `retail_ui_config`.
\*   5. ResolvedEvidenceClaimedBeforeSwapWrite: `SubmissionEvidence::DdShare` for v2 is
\*      persisted in the journal claim before `/share/modify` fires.
\*   6. VerifiedSwapRequiresMatchingRemoteComponents: share swap settles Verified only
\*      when remote readback confirms BOTH `backup_sn = v2` and v2 components, and v2
\*      is reference-guarded against deletion while referenced.
\*   7. PackTempCleanedOnExit (action property): finishing or aborting pack never leaves
\*      a staging temp file behind.

VARIABLES
    packPhase,           \* {"idle", "staging", "verified_zip", "published", "aborted"}
    outputSafe,          \* BOOLEAN: validate_backup_output proved destination outside game roots
    bundleChecked,       \* BOOLEAN: backup_bundle self-verification succeeded
    tmpExists,           \* BOOLEAN: sibling staging temp file exists on disk
    gameRootTouched,     \* BOOLEAN: any write touched a protected game root
    shareGame,           \* {"forever", "retail"}
    backupGame,          \* {"forever", "retail"}
    sharePhase,          \* {"none", "created", "swap_built", "swap_claimed", "swap_submitted", "swap_verified", "cleaned"}
    activeBackup,        \* {"none", "v1", "v2"}
    remoteComponents,    \* {"none", "v1", "v2"}
    submittedBackup,     \* {"none", "v1", "v2"}
    submittedComponents, \* {"none", "v1", "v2"}
    submittedRetailUi,   \* BOOLEAN
    submittedWaValid,    \* BOOLEAN
    helpersStripped,     \* BOOLEAN
    claimEvidence,       \* {"none", "v1", "v2"}
    v2RefGuarded         \* BOOLEAN

vars == <<packPhase, outputSafe, bundleChecked, tmpExists, gameRootTouched,
          shareGame, backupGame, sharePhase, activeBackup, remoteComponents,
          submittedBackup, submittedComponents, submittedRetailUi,
          submittedWaValid, helpersStripped, claimEvidence, v2RefGuarded>>

TypeOK ==
    /\ packPhase \in {"idle", "staging", "verified_zip", "published", "aborted"}
    /\ outputSafe \in BOOLEAN
    /\ bundleChecked \in BOOLEAN
    /\ tmpExists \in BOOLEAN
    /\ gameRootTouched \in BOOLEAN
    /\ shareGame \in {"forever", "retail"}
    /\ backupGame \in {"forever", "retail"}
    /\ sharePhase \in {"none", "created", "swap_built", "swap_claimed", "swap_submitted", "swap_verified", "cleaned"}
    /\ activeBackup \in {"none", "v1", "v2"}
    /\ remoteComponents \in {"none", "v1", "v2"}
    /\ submittedBackup \in {"none", "v1", "v2"}
    /\ submittedComponents \in {"none", "v1", "v2"}
    /\ submittedRetailUi \in BOOLEAN
    /\ submittedWaValid \in BOOLEAN
    /\ helpersStripped \in BOOLEAN
    /\ claimEvidence \in {"none", "v1", "v2"}
    /\ v2RefGuarded \in BOOLEAN

Init ==
    /\ packPhase = "idle"
    /\ outputSafe = FALSE
    /\ bundleChecked = FALSE
    /\ tmpExists = FALSE
    /\ gameRootTouched = FALSE
    /\ shareGame \in {"forever", "retail"}
    /\ backupGame \in {"forever", "retail"}
    /\ sharePhase = "none"
    /\ activeBackup = "none"
    /\ remoteComponents = "none"
    /\ submittedBackup = "none"
    /\ submittedComponents = "none"
    /\ submittedRetailUi = FALSE
    /\ submittedWaValid = TRUE
    /\ helpersStripped = TRUE
    /\ claimEvidence = "none"
    /\ v2RefGuarded = FALSE

\* ---- Phase 1: Local DD backup packing (`dd_backup::pack_dd_backup`) ----

\* Boundary guard rejects any output inside a protected game root before staging.
RejectUnsafePackOutput ==
    /\ packPhase = "idle"
    /\ packPhase' = "aborted"
    /\ outputSafe' = FALSE
    /\ tmpExists' = FALSE
    /\ UNCHANGED <<bundleChecked, gameRootTouched, shareGame, backupGame,
                   sharePhase, activeBackup, remoteComponents, submittedBackup,
                   submittedComponents, submittedRetailUi, submittedWaValid,
                   helpersStripped, claimEvidence, v2RefGuarded>>

StageSafeBackupZip ==
    /\ packPhase = "idle"
    /\ packPhase' = "staging"
    /\ outputSafe' = TRUE
    /\ tmpExists' = TRUE
    /\ UNCHANGED <<bundleChecked, gameRootTouched, shareGame, backupGame,
                   sharePhase, activeBackup, remoteComponents, submittedBackup,
                   submittedComponents, submittedRetailUi, submittedWaValid,
                   helpersStripped, claimEvidence, v2RefGuarded>>

SelfVerifyBackupBundle ==
    /\ packPhase = "staging"
    /\ outputSafe = TRUE
    /\ tmpExists = TRUE
    /\ packPhase' = "verified_zip"
    /\ bundleChecked' = TRUE
    /\ UNCHANGED <<outputSafe, tmpExists, gameRootTouched, shareGame, backupGame,
                   sharePhase, activeBackup, remoteComponents, submittedBackup,
                   submittedComponents, submittedRetailUi, submittedWaValid,
                   helpersStripped, claimEvidence, v2RefGuarded>>

AbortPackCleanup ==
    /\ packPhase \in {"staging", "verified_zip"}
    /\ packPhase' = "aborted"
    /\ tmpExists' = FALSE
    /\ UNCHANGED <<outputSafe, bundleChecked, gameRootTouched, shareGame, backupGame,
                   sharePhase, activeBackup, remoteComponents, submittedBackup,
                   submittedComponents, submittedRetailUi, submittedWaValid,
                   helpersStripped, claimEvidence, v2RefGuarded>>

AtomicPublishBackupZip ==
    /\ packPhase = "verified_zip"
    /\ outputSafe = TRUE
    /\ bundleChecked = TRUE
    /\ tmpExists = TRUE
    /\ packPhase' = "published"
    /\ tmpExists' = FALSE
    /\ UNCHANGED <<outputSafe, bundleChecked, gameRootTouched, shareGame, backupGame,
                   sharePhase, activeBackup, remoteComponents, submittedBackup,
                   submittedComponents, submittedRetailUi, submittedWaValid,
                   helpersStripped, claimEvidence, v2RefGuarded>>

\* ---- Phase 2: Initial share on v1, then swap to packed v2 (`dd_share::build_share_form`) ----

CreateShareOnV1 ==
    /\ packPhase = "published"
    /\ sharePhase = "none"
    /\ sharePhase' = "created"
    /\ activeBackup' = "v1"
    /\ remoteComponents' = "v1"
    /\ claimEvidence' = "v1"
    /\ UNCHANGED <<packPhase, outputSafe, bundleChecked, tmpExists, gameRootTouched,
                   shareGame, backupGame, submittedBackup, submittedComponents,
                   submittedRetailUi, submittedWaValid, helpersStripped, v2RefGuarded>>

\* Pure form build against `/backup/detail?sn=v2`: requires matching game_type,
\* rebuilds all component groups from v2, enforces single-account WA invariant,
\* strips non-retail `retail_ui_config`, and strips helper selector keys.
BuildShareSwapForm ==
    /\ sharePhase = "created"
    /\ backupGame = shareGame
    /\ sharePhase' = "swap_built"
    /\ submittedBackup' = "v2"
    /\ submittedComponents' = "v2"
    /\ submittedRetailUi' = (shareGame = "retail")
    /\ submittedWaValid' = TRUE
    /\ helpersStripped' = TRUE
    /\ UNCHANGED <<packPhase, outputSafe, bundleChecked, tmpExists, gameRootTouched,
                   shareGame, backupGame, activeBackup, remoteComponents,
                   claimEvidence, v2RefGuarded>>

\* Persist resolved v2 component evidence (`SubmissionEvidence::DdShare`) before POST /share/modify.
ClaimResolvedSwapEvidence ==
    /\ sharePhase = "swap_built"
    /\ sharePhase' = "swap_claimed"
    /\ claimEvidence' = "v2"
    /\ UNCHANGED <<packPhase, outputSafe, bundleChecked, tmpExists, gameRootTouched,
                   shareGame, backupGame, activeBackup, remoteComponents,
                   submittedBackup, submittedComponents, submittedRetailUi,
                   submittedWaValid, helpersStripped, v2RefGuarded>>

\* Server accepts `/share/modify` with v2 backup_sn, either fully updated or transiently stale on readback.
SubmitSwapPartialReadback ==
    /\ sharePhase = "swap_claimed"
    /\ claimEvidence = "v2"
    /\ sharePhase' = "swap_submitted"
    /\ activeBackup' = "v2"
    /\ remoteComponents' = "v1"
    /\ v2RefGuarded' = TRUE
    /\ UNCHANGED <<packPhase, outputSafe, bundleChecked, tmpExists, gameRootTouched,
                   shareGame, backupGame, submittedBackup, submittedComponents,
                   submittedRetailUi, submittedWaValid, helpersStripped, claimEvidence>>

SubmitSwapLanded ==
    /\ sharePhase = "swap_claimed"
    /\ claimEvidence = "v2"
    /\ sharePhase' = "swap_submitted"
    /\ activeBackup' = "v2"
    /\ remoteComponents' = "v2"
    /\ v2RefGuarded' = TRUE
    /\ UNCHANGED <<packPhase, outputSafe, bundleChecked, tmpExists, gameRootTouched,
                   shareGame, backupGame, submittedBackup, submittedComponents,
                   submittedRetailUi, submittedWaValid, helpersStripped, claimEvidence>>

RemoteReadbackConverges ==
    /\ sharePhase = "swap_submitted"
    /\ activeBackup = "v2"
    /\ remoteComponents = "v1"
    /\ remoteComponents' = "v2"
    /\ UNCHANGED <<packPhase, outputSafe, bundleChecked, tmpExists, gameRootTouched,
                   shareGame, backupGame, sharePhase, activeBackup,
                   submittedBackup, submittedComponents, submittedRetailUi,
                   submittedWaValid, helpersStripped, claimEvidence, v2RefGuarded>>

\* Readback settles Verified only when BOTH backup_sn AND component selections match claimEvidence.
VerifySwapReadback ==
    /\ sharePhase = "swap_submitted"
    /\ activeBackup = claimEvidence
    /\ remoteComponents = claimEvidence
    /\ sharePhase' = "swap_verified"
    /\ UNCHANGED <<packPhase, outputSafe, bundleChecked, tmpExists, gameRootTouched,
                   shareGame, backupGame, activeBackup, remoteComponents,
                   submittedBackup, submittedComponents, submittedRetailUi,
                   submittedWaValid, helpersStripped, claimEvidence, v2RefGuarded>>

DeleteShareThenBackups ==
    /\ sharePhase = "swap_verified"
    /\ sharePhase' = "cleaned"
    /\ activeBackup' = "none"
    /\ remoteComponents' = "none"
    /\ v2RefGuarded' = FALSE
    /\ UNCHANGED <<packPhase, outputSafe, bundleChecked, tmpExists, gameRootTouched,
                   shareGame, backupGame, submittedBackup, submittedComponents,
                   submittedRetailUi, submittedWaValid, helpersStripped, claimEvidence>>

SettledStutter ==
    /\ (packPhase = "aborted"
        \/ sharePhase = "cleaned"
        \/ (sharePhase = "created" /\ backupGame /= shareGame))
    /\ UNCHANGED vars

Next ==
    \/ RejectUnsafePackOutput
    \/ StageSafeBackupZip
    \/ SelfVerifyBackupBundle
    \/ AbortPackCleanup
    \/ AtomicPublishBackupZip
    \/ CreateShareOnV1
    \/ BuildShareSwapForm
    \/ ClaimResolvedSwapEvidence
    \/ SubmitSwapPartialReadback
    \/ SubmitSwapLanded
    \/ RemoteReadbackConverges
    \/ VerifySwapReadback
    \/ DeleteShareThenBackups
    \/ SettledStutter

Spec == Init /\ [][Next]_vars

\* ---- Safety Invariants & Action Properties ----

PackNeverTouchesGameRoot ==
    ~gameRootTouched

PackPublishedOnlyAfterSelfVerify ==
    (packPhase = "published") => (outputSafe /\ bundleChecked /\ ~tmpExists)

NoStaleComponentOnBackupSwap ==
    (submittedBackup = "v2") =>
        (submittedComponents = "v2" /\ helpersStripped /\ submittedWaValid)

CrossGameAndRetailScopeSafe ==
    (submittedBackup = "v2") =>
        (backupGame = shareGame /\ ((shareGame = "forever") => ~submittedRetailUi))

ResolvedEvidenceClaimedBeforeSwapWrite ==
    (sharePhase \in {"swap_submitted", "swap_verified"}) => (claimEvidence = "v2")

VerifiedSwapRequiresMatchingRemoteComponents ==
    (sharePhase = "swap_verified") =>
        (activeBackup = "v2" /\ remoteComponents = "v2" /\ v2RefGuarded)

PackTempCleanedOnExit ==
    [][(packPhase' \in {"published", "aborted"}) => ~tmpExists']_vars

=============================================================================
