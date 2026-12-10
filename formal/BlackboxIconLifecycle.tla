---------------------- MODULE BlackboxIconLifecycle ----------------------
EXTENDS Naturals

VARIABLES resource, source, original, phase, claimed, uploads, putResult,
          recordedLogo, submits, submittedLogo, remoteLogo
vars == <<resource, source, original, phase, claimed, uploads, putResult,
          recordedLogo, submits, submittedLogo, remoteLogo>>
inputs == <<resource, source, original>>
Absent == "none"
Hosted == {"existing", "hosted", "uploaded", "rehosted", "different"}
Logos == Hosted \cup {Absent, "external"}

Init ==
    /\ resource \in {"plugin_create", "project_update"}
    /\ source \in {Absent, "local", "hosted", "external", "both"}
    /\ original \in IF resource = "project_update" THEN {"existing", "external"} ELSE {Absent}
    /\ phase = "input" /\ claimed = FALSE
    /\ uploads = 0 /\ putResult = Absent /\ recordedLogo = Absent
    /\ submits = 0 /\ submittedLogo = Absent /\ remoteLogo = original

ValidInput == source # "both" /\ source # "external"
              /\ (source # Absent \/ resource = "project_update")
Validate ==
    /\ phase = "input"
    /\ phase' = IF ValidInput THEN "validated" ELSE "rejected"
    /\ UNCHANGED <<inputs, claimed, uploads, putResult, recordedLogo, submits, submittedLogo, remoteLogo>>

UsableOriginal == source # Absent \/ original \in Hosted
Claim ==
    /\ phase = "validated"
    /\ claimed' = UsableOriginal
    /\ phase' = IF claimed' THEN "claimed" ELSE "rejected"
    /\ UNCHANGED <<inputs, uploads, putResult, recordedLogo, submits, submittedLogo, remoteLogo>>

Upload ==
    /\ phase = "claimed" /\ source = "local" /\ claimed
    /\ uploads' = uploads + 1
    /\ putResult' \in {"ok", "failed"}
    /\ phase' = IF putResult' = "ok" THEN "uploaded" ELSE "failed"
    /\ UNCHANGED <<inputs, claimed, recordedLogo, submits, submittedLogo, remoteLogo>>

Record ==
    /\ phase = "uploaded" /\ recordedLogo = Absent
    /\ recordedLogo' = "uploaded" /\ phase' = "recorded"
    /\ UNCHANGED <<inputs, claimed, uploads, putResult, submits, submittedLogo, remoteLogo>>

FormLogo == CASE source = Absent -> original
              [] source = "local" -> recordedLogo
              [] OTHER -> source

Submit ==
    /\ claimed /\ (IF source = "local" THEN phase = "recorded" ELSE phase = "claimed")
    /\ submits' = submits + 1 /\ submittedLogo' = FormLogo
    /\ phase' \in {"submitted", "rejected", "unknown"}
    /\ UNCHANGED <<inputs, claimed, uploads, putResult, recordedLogo, remoteLogo>>

Stop(nextPhase) ==
    /\ phase' = nextPhase
    /\ UNCHANGED <<inputs, claimed, uploads, putResult, recordedLogo, submits, submittedLogo, remoteLogo>>

\* A delayed server commit can become visible after a lost response.
Observe ==
    /\ phase \in {"submitted", "unknown"} /\ submits = 1
    /\ remoteLogo' \in IF submittedLogo = "uploaded"
                       THEN {"uploaded", "rehosted", "different"} ELSE {submittedLogo}
    /\ UNCHANGED <<inputs, phase, claimed, uploads, putResult, recordedLogo, submits, submittedLogo>>

\* "rehosted" represents a different hosted URL whose bytes match the input digest.
LocalMatch == recordedLogo = "uploaded" /\ remoteLogo \in {recordedLogo, "rehosted"}
Verify ==
    /\ phase \in {"submitted", "unknown"}
    /\ IF source = "local" THEN LocalMatch ELSE remoteLogo = FormLogo
    /\ Stop("verified")

Next == Validate \/ Claim \/ Upload \/ Record \/ Submit \/ Observe \/ Verify
        \/ (phase = "failed" /\ Stop("rejected"))
        \/ (phase \in {"claimed", "uploaded", "recorded", "submitted"} /\ Stop("unknown"))
        \/ (phase \in {"unknown", "verified", "rejected"} /\ UNCHANGED vars)
Spec == Init /\ [][Next]_vars

TypeOK ==
    /\ resource \in {"plugin_create", "project_update"}
    /\ source \in {Absent, "local", "hosted", "external", "both"} /\ original \in Logos
    /\ phase \in {"input", "validated", "claimed", "uploaded", "recorded", "failed",
                 "submitted", "unknown", "verified", "rejected"}
    /\ claimed \in BOOLEAN /\ uploads \in 0..2 /\ submits \in 0..2
    /\ putResult \in {Absent, "ok", "failed"} /\ recordedLogo \in {Absent, "uploaded"}
    /\ submittedLogo \in Logos /\ remoteLogo \in Logos
ExternalIconNeverSubmitted == submits > 0 => submittedLogo # "external"
AmbiguousInputRejectedLocally == source = "both" => phase \in {"input", "rejected"}
FailedImageUploadBlocksSubmit == putResult = "failed" => submits = 0
NoDuplicateUploadOrSubmit == uploads <= 1 /\ submits <= 1 /\ ((uploads + submits > 0) => claimed)
LocalIconVerifyRequiresUploadedMatch == (source = "local" /\ phase = "verified") => LocalMatch
PoisonedLegacyModuleNeverClaimedWithoutIcon ==
    (resource = "project_update" /\ original = "external" /\ source = Absent) => ~claimed
RejectionIsTerminal == [][phase = "rejected" => phase' = "rejected"]_vars
=============================================================================
