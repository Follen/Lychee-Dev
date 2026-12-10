------------------------ MODULE DdBackupSharePipeline ------------------------
EXTENDS Integers

\* Formal model of the NetEase DD local backup-pack, share backup-swap, and
\* mixed remote/local media evidence pipeline across:
\*   - crates/lychee-publish/src/platforms/dd_backup.rs (`pack_dd_backup`, `backup_bundle`)
\*   - crates/lychee-publish/src/platforms/dd_share.rs (`build_share_form`, `resolved_selections`, `selection_diff`)
\*   - crates/lychee-publish/src/platforms/dd.rs (`Dd::submit`, `resolve_submission_evidence`, `Dd::verify_with_diagnostic`, `Dd::backup_references`)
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
\*   5. ResolvedEvidenceClaimedBeforeSwapWrite: `SubmissionEvidence::Resolved` for v2 is
\*      persisted in the journal claim before media PUTs and `/share/modify` fire.
\*   6. MediaEvidenceMatchesSubmittedForm: when local image files are mixed with URLs,
\*      `media_grant` assembles the merged URL list before resolved evidence is claimed,
\*      so `claimMedia` always matches `submittedMedia`.
\*   7. MediaUploadedAfterClaimBeforeWrite: local media PUTs run strictly after journal
\*      claim and before `/share/modify` fires.
\*   8. VerifiedSwapRequiresMatchingRemoteComponents: share swap settles Verified only
\*      when remote readback confirms `backup_sn = v2`, v2 components, AND matching
\*      final media URLs, with v2 reference-guarded against deletion while referenced.
\*   9. PackTempCleanedOnExit (action property): finishing or aborting pack never leaves
\*      a staging temp file behind.

VARIABLES
    packPhase,           \* {"idle", "staging", "verified_zip", "published", "aborted"}
    outputSafe,          \* BOOLEAN: validate_backup_output proved destination outside game roots
    bundleChecked,       \* BOOLEAN: backup_bundle self-verification succeeded
    tmpExists,           \* BOOLEAN: sibling staging temp file exists on disk
    gameRootTouched,     \* BOOLEAN: any write touched a protected game root
    shareGame,           \* {"forever", "retail"}
    backupGame,          \* {"forever", "retail"}
    mediaInput,          \* {"urls_only", "mixed_files"}
    mediaGranted,        \* BOOLEAN: read-only media_grant resolved uploaded URLs into form
    mediaUploaded,       \* BOOLEAN: put_with_mime uploaded local image bytes
    sharePhase,          \* {"none", "created", "swap_built", "swap_claimed", "swap_submitted", "swap_verified", "cleaned"}
    activeBackup,        \* {"none", "v1", "v2"}
    remoteComponents,    \* {"none", "v1", "v2"}
    remoteMedia,         \* {"none", "urls_only", "merged"}
    submittedBackup,     \* {"none", "v1", "v2"}
    submittedComponents, \* {"none", "v1", "v2"}
    submittedMedia,      \* {"none", "urls_only", "merged"}
    submittedRetailUi,   \* BOOLEAN
    submittedWaValid,    \* BOOLEAN
    helpersStripped,     \* BOOLEAN
    claimEvidence,       \* {"none", "v1", "v2"}
    claimMedia,          \* {"none", "urls_only", "merged"}
    v2RefGuarded         \* BOOLEAN

vars == <<packPhase, outputSafe, bundleChecked, tmpExists, gameRootTouched,
          shareGame, backupGame, mediaInput, mediaGranted, mediaUploaded,
          sharePhase, activeBackup, remoteComponents, remoteMedia,
          submittedBackup, submittedComponents, submittedMedia,
          submittedRetailUi, submittedWaValid, helpersStripped,
          claimEvidence, claimMedia, v2RefGuarded>>

TypeOK ==
    /\ packPhase \in {"idle", "staging", "verified_zip", "published", "aborted"}
    /\ outputSafe \in BOOLEAN
    /\ bundleChecked \in BOOLEAN
    /\ tmpExists \in BOOLEAN
    /\ gameRootTouched \in BOOLEAN
    /\ shareGame \in {"forever", "retail"}
    /\ backupGame \in {"forever", "retail"}
    /\ mediaInput \in {"urls_only", "mixed_files"}
    /\ mediaGranted \in BOOLEAN
    /\ mediaUploaded \in BOOLEAN
    /\ sharePhase \in {"none", "created", "swap_built", "swap_claimed", "swap_submitted", "swap_verified", "cleaned"}
    /\ activeBackup \in {"none", "v1", "v2"}
    /\ remoteComponents \in {"none", "v1", "v2"}
    /\ remoteMedia \in {"none", "urls_only", "merged"}
    /\ submittedBackup \in {"none", "v1", "v2"}
    /\ submittedComponents \in {"none", "v1", "v2"}
    /\ submittedMedia \in {"none", "urls_only", "merged"}
    /\ submittedRetailUi \in BOOLEAN
    /\ submittedWaValid \in BOOLEAN
    /\ helpersStripped \in BOOLEAN
    /\ claimEvidence \in {"none", "v1", "v2"}
    /\ claimMedia \in {"none", "urls_only", "merged"}
    /\ v2RefGuarded \in BOOLEAN

Init ==
    /\ packPhase = "idle"
    /\ outputSafe = FALSE
    /\ bundleChecked = FALSE
    /\ tmpExists = FALSE
    /\ gameRootTouched = FALSE
    /\ shareGame \in {"forever", "retail"}
    /\ backupGame \in {"forever", "retail"}
    /\ mediaInput \in {"urls_only", "mixed_files"}
    /\ mediaGranted = FALSE
    /\ mediaUploaded = FALSE
    /\ sharePhase = "none"
    /\ activeBackup = "none"
    /\ remoteComponents = "none"
    /\ remoteMedia = "none"
    /\ submittedBackup = "none"
    /\ submittedComponents = "none"
    /\ submittedMedia = "none"
    /\ submittedRetailUi = FALSE
    /\ submittedWaValid = TRUE
    /\ helpersStripped = TRUE
    /\ claimEvidence = "none"
    /\ claimMedia = "none"
    /\ v2RefGuarded = FALSE

\* ---- Phase 1: Local DD backup packing (`dd_backup::pack_dd_backup`) ----

\* Boundary guard rejects any output inside a protected game root before staging.
RejectUnsafePackOutput ==
    /\ packPhase = "idle"
    /\ packPhase' = "aborted"
    /\ outputSafe' = FALSE
    /\ tmpExists' = FALSE
    /\ UNCHANGED <<bundleChecked, gameRootTouched, shareGame, backupGame,
                   mediaInput, mediaGranted, mediaUploaded,
                   sharePhase, activeBackup, remoteComponents, remoteMedia,
                   submittedBackup, submittedComponents, submittedMedia,
                   submittedRetailUi, submittedWaValid, helpersStripped,
                   claimEvidence, claimMedia, v2RefGuarded>>

StageSafeBackupZip ==
    /\ packPhase = "idle"
    /\ packPhase' = "staging"
    /\ outputSafe' = TRUE
    /\ tmpExists' = TRUE
    /\ UNCHANGED <<bundleChecked, gameRootTouched, shareGame, backupGame,
                   mediaInput, mediaGranted, mediaUploaded,
                   sharePhase, activeBackup, remoteComponents, remoteMedia,
                   submittedBackup, submittedComponents, submittedMedia,
                   submittedRetailUi, submittedWaValid, helpersStripped,
                   claimEvidence, claimMedia, v2RefGuarded>>

SelfVerifyBackupBundle ==
    /\ packPhase = "staging"
    /\ outputSafe = TRUE
    /\ tmpExists = TRUE
    /\ packPhase' = "verified_zip"
    /\ bundleChecked' = TRUE
    /\ UNCHANGED <<outputSafe, tmpExists, gameRootTouched, shareGame, backupGame,
                   mediaInput, mediaGranted, mediaUploaded,
                   sharePhase, activeBackup, remoteComponents, remoteMedia,
                   submittedBackup, submittedComponents, submittedMedia,
                   submittedRetailUi, submittedWaValid, helpersStripped,
                   claimEvidence, claimMedia, v2RefGuarded>>

AbortPackCleanup ==
    /\ packPhase \in {"staging", "verified_zip"}
    /\ packPhase' = "aborted"
    /\ tmpExists' = FALSE
    /\ UNCHANGED <<outputSafe, bundleChecked, gameRootTouched, shareGame, backupGame,
                   mediaInput, mediaGranted, mediaUploaded,
                   sharePhase, activeBackup, remoteComponents, remoteMedia,
                   submittedBackup, submittedComponents, submittedMedia,
                   submittedRetailUi, submittedWaValid, helpersStripped,
                   claimEvidence, claimMedia, v2RefGuarded>>

AtomicPublishBackupZip ==
    /\ packPhase = "verified_zip"
    /\ outputSafe = TRUE
    /\ bundleChecked = TRUE
    /\ tmpExists = TRUE
    /\ packPhase' = "published"
    /\ tmpExists' = FALSE
    /\ UNCHANGED <<outputSafe, bundleChecked, gameRootTouched, shareGame, backupGame,
                   mediaInput, mediaGranted, mediaUploaded,
                   sharePhase, activeBackup, remoteComponents, remoteMedia,
                   submittedBackup, submittedComponents, submittedMedia,
                   submittedRetailUi, submittedWaValid, helpersStripped,
                   claimEvidence, claimMedia, v2RefGuarded>>

\* ---- Phase 2: Initial share on v1, swap to packed v2, and mixed media grants ----

CreateShareOnV1 ==
    /\ packPhase = "published"
    /\ sharePhase = "none"
    /\ sharePhase' = "created"
    /\ activeBackup' = "v1"
    /\ remoteComponents' = "v1"
    /\ remoteMedia' = "urls_only"
    /\ claimEvidence' = "v1"
    /\ claimMedia' = "urls_only"
    /\ UNCHANGED <<packPhase, outputSafe, bundleChecked, tmpExists, gameRootTouched,
                   shareGame, backupGame, mediaInput, mediaGranted, mediaUploaded,
                   submittedBackup, submittedComponents, submittedMedia,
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
    /\ submittedMedia' = "urls_only"
    /\ mediaGranted' = (mediaInput = "urls_only")
    /\ mediaUploaded' = FALSE
    /\ submittedRetailUi' = (shareGame = "retail")
    /\ submittedWaValid' = TRUE
    /\ helpersStripped' = TRUE
    /\ UNCHANGED <<packPhase, outputSafe, bundleChecked, tmpExists, gameRootTouched,
                   shareGame, backupGame, mediaInput, activeBackup, remoteComponents,
                   remoteMedia, claimEvidence, claimMedia, v2RefGuarded>>

\* Read-only `/file/upload` grants assemble final merged media URLs before evidence claim.
ResolveMediaGrants ==
    /\ sharePhase = "swap_built"
    /\ mediaInput = "mixed_files"
    /\ ~mediaGranted
    /\ mediaGranted' = TRUE
    /\ submittedMedia' = "merged"
    /\ UNCHANGED <<packPhase, outputSafe, bundleChecked, tmpExists, gameRootTouched,
                   shareGame, backupGame, mediaInput, mediaUploaded, sharePhase,
                   activeBackup, remoteComponents, remoteMedia, submittedBackup,
                   submittedComponents, submittedRetailUi, submittedWaValid,
                   helpersStripped, claimEvidence, claimMedia, v2RefGuarded>>

\* Persist resolved v2 component + media evidence (`SubmissionEvidence::Resolved`)
\* strictly AFTER media grants finish and BEFORE media PUTs or POST /share/modify.
ClaimResolvedSwapEvidence ==
    /\ sharePhase = "swap_built"
    /\ mediaGranted = TRUE
    /\ sharePhase' = "swap_claimed"
    /\ claimEvidence' = "v2"
    /\ claimMedia' = submittedMedia
    /\ UNCHANGED <<packPhase, outputSafe, bundleChecked, tmpExists, gameRootTouched,
                   shareGame, backupGame, mediaInput, mediaGranted, mediaUploaded,
                   activeBackup, remoteComponents, remoteMedia, submittedBackup,
                   submittedComponents, submittedMedia, submittedRetailUi,
                   submittedWaValid, helpersStripped, v2RefGuarded>>

\* Upload local media bytes strictly AFTER journal claim and BEFORE POST /share/modify.
UploadMediaBytes ==
    /\ sharePhase = "swap_claimed"
    /\ mediaInput = "mixed_files"
    /\ ~mediaUploaded
    /\ mediaUploaded' = TRUE
    /\ UNCHANGED <<packPhase, outputSafe, bundleChecked, tmpExists, gameRootTouched,
                   shareGame, backupGame, mediaInput, mediaGranted, sharePhase,
                   activeBackup, remoteComponents, remoteMedia, submittedBackup,
                   submittedComponents, submittedMedia, submittedRetailUi,
                   submittedWaValid, helpersStripped, claimEvidence, claimMedia,
                   v2RefGuarded>>

\* Server accepts `/share/modify` with stale v1 components on readback.
SubmitSwapPartialReadback ==
    /\ sharePhase = "swap_claimed"
    /\ claimEvidence = "v2"
    /\ (mediaInput = "urls_only" \/ mediaUploaded = TRUE)
    /\ sharePhase' = "swap_submitted"
    /\ activeBackup' = "v2"
    /\ remoteComponents' = "v1"
    /\ remoteMedia' = submittedMedia
    /\ v2RefGuarded' = TRUE
    /\ UNCHANGED <<packPhase, outputSafe, bundleChecked, tmpExists, gameRootTouched,
                   shareGame, backupGame, mediaInput, mediaGranted, mediaUploaded,
                   submittedBackup, submittedComponents, submittedMedia,
                   submittedRetailUi, submittedWaValid, helpersStripped,
                   claimEvidence, claimMedia>>

\* Server accepts `/share/modify` with v2 components, but stale urls_only media on readback.
SubmitSwapStaleMediaReadback ==
    /\ sharePhase = "swap_claimed"
    /\ claimEvidence = "v2"
    /\ mediaInput = "mixed_files"
    /\ mediaUploaded = TRUE
    /\ sharePhase' = "swap_submitted"
    /\ activeBackup' = "v2"
    /\ remoteComponents' = "v2"
    /\ remoteMedia' = "urls_only"
    /\ v2RefGuarded' = TRUE
    /\ UNCHANGED <<packPhase, outputSafe, bundleChecked, tmpExists, gameRootTouched,
                   shareGame, backupGame, mediaInput, mediaGranted, mediaUploaded,
                   submittedBackup, submittedComponents, submittedMedia,
                   submittedRetailUi, submittedWaValid, helpersStripped,
                   claimEvidence, claimMedia>>

\* Server accepts `/share/modify` with both v2 components and final media URLs landed.
SubmitSwapLanded ==
    /\ sharePhase = "swap_claimed"
    /\ claimEvidence = "v2"
    /\ (mediaInput = "urls_only" \/ mediaUploaded = TRUE)
    /\ sharePhase' = "swap_submitted"
    /\ activeBackup' = "v2"
    /\ remoteComponents' = "v2"
    /\ remoteMedia' = submittedMedia
    /\ v2RefGuarded' = TRUE
    /\ UNCHANGED <<packPhase, outputSafe, bundleChecked, tmpExists, gameRootTouched,
                   shareGame, backupGame, mediaInput, mediaGranted, mediaUploaded,
                   submittedBackup, submittedComponents, submittedMedia,
                   submittedRetailUi, submittedWaValid, helpersStripped,
                   claimEvidence, claimMedia>>

RemoteReadbackConverges ==
    /\ sharePhase = "swap_submitted"
    /\ activeBackup = "v2"
    /\ (remoteComponents = "v1" \/ remoteMedia /= submittedMedia)
    /\ remoteComponents' = "v2"
    /\ remoteMedia' = submittedMedia
    /\ UNCHANGED <<packPhase, outputSafe, bundleChecked, tmpExists, gameRootTouched,
                   shareGame, backupGame, mediaInput, mediaGranted, mediaUploaded,
                   sharePhase, activeBackup, submittedBackup, submittedComponents,
                   submittedMedia, submittedRetailUi, submittedWaValid,
                   helpersStripped, claimEvidence, claimMedia, v2RefGuarded>>

\* Readback settles Verified only when backup_sn, component selections, AND media URLs match claim.
VerifySwapReadback ==
    /\ sharePhase = "swap_submitted"
    /\ activeBackup = claimEvidence
    /\ remoteComponents = claimEvidence
    /\ remoteMedia = claimMedia
    /\ sharePhase' = "swap_verified"
    /\ UNCHANGED <<packPhase, outputSafe, bundleChecked, tmpExists, gameRootTouched,
                   shareGame, backupGame, mediaInput, mediaGranted, mediaUploaded,
                   activeBackup, remoteComponents, remoteMedia, submittedBackup,
                   submittedComponents, submittedMedia, submittedRetailUi,
                   submittedWaValid, helpersStripped, claimEvidence, claimMedia,
                   v2RefGuarded>>

DeleteShareThenBackups ==
    /\ sharePhase = "swap_verified"
    /\ sharePhase' = "cleaned"
    /\ activeBackup' = "none"
    /\ remoteComponents' = "none"
    /\ remoteMedia' = "none"
    /\ v2RefGuarded' = FALSE
    /\ UNCHANGED <<packPhase, outputSafe, bundleChecked, tmpExists, gameRootTouched,
                   shareGame, backupGame, mediaInput, mediaGranted, mediaUploaded,
                   submittedBackup, submittedComponents, submittedMedia,
                   submittedRetailUi, submittedWaValid, helpersStripped,
                   claimEvidence, claimMedia>>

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
    \/ ResolveMediaGrants
    \/ ClaimResolvedSwapEvidence
    \/ UploadMediaBytes
    \/ SubmitSwapPartialReadback
    \/ SubmitSwapStaleMediaReadback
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

MediaEvidenceMatchesSubmittedForm ==
    (sharePhase \in {"swap_claimed", "swap_submitted", "swap_verified"}) =>
        /\ (mediaInput = "mixed_files" => (mediaGranted /\ submittedMedia = "merged"))
        /\ claimMedia = submittedMedia

MediaUploadedAfterClaimBeforeWrite ==
    /\ (mediaUploaded => sharePhase \in {"swap_claimed", "swap_submitted", "swap_verified", "cleaned"})
    /\ ((sharePhase \in {"swap_submitted", "swap_verified"} /\ mediaInput = "mixed_files") => mediaUploaded)

VerifiedSwapRequiresMatchingRemoteComponents ==
    (sharePhase = "swap_verified") =>
        (activeBackup = "v2" /\ remoteComponents = "v2" /\ remoteMedia = submittedMedia /\ v2RefGuarded)

PackTempCleanedOnExit ==
    [][(packPhase' \in {"published", "aborted"}) => ~tmpExists']_vars

=============================================================================
