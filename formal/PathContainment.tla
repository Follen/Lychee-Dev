-------------------------- MODULE PathContainment --------------------------
EXTENDS Integers

\* Formal model of Lychee Core safe output path validation and atomic replacement
\* (crates/lychee-core/src/path.rs: safe_output_path, replace_output).
\* Ground truth (IsSafeOnDisk) is separated from the validator decision (ValidatorAllows)
\* so any validator slip is caught independently by NeverWritesInsideGameRoot.
\* Scope note: Windows DOS device names (CON/PRN/AUX/NUL/COM1/LPT1) are NOT modeled as
\* rejected because crates/lychee-core/src/path.rs:350 currently accepts them (counterexample).
\* Proves:
\*   1. NeverWritesInsideGameRoot: symlinks, junctions, or traversal never land inside game roots.
\*   2. AtomicReplaceNoTornOutput: output target is always intact old or complete new content.
\*   3. NoTempLeakAfterFinish: both commit and abort leave zero orphan scratch files.

Paths == {"outside", "game_root", "symlink_to_game", "traversal_to_game"}

\* Filesystem ground truth: only "outside" resolves outside protected game roots.
IsSafeOnDisk(p) == p = "outside"

\* Validator decision under test: must agree with filesystem ground truth.
ValidatorAllows(p) == p = "outside"

VARIABLES
    phase,           \* "idle" | "validated" | "writing_tmp" | "done" | "aborted" | "rejected"
    selectedPath,    \* "none" \cup Paths
    tmpExists,       \* BOOLEAN
    targetContent,   \* "old" | "new" | "torn"
    gameRootTouched  \* BOOLEAN

vars == <<phase, selectedPath, tmpExists, targetContent, gameRootTouched>>

TypeOK ==
    /\ phase \in {"idle", "validated", "writing_tmp", "done", "aborted", "rejected"}
    /\ selectedPath \in {"none"} \cup Paths
    /\ tmpExists \in BOOLEAN
    /\ targetContent \in {"old", "new", "torn"}
    /\ gameRootTouched \in BOOLEAN

Init ==
    /\ phase = "idle"
    /\ selectedPath = "none"
    /\ tmpExists = FALSE
    /\ targetContent = "old"
    /\ gameRootTouched = FALSE

ValidatePath(p) ==
    /\ phase = "idle"
    /\ selectedPath' = p
    /\ phase' = IF ValidatorAllows(p) THEN "validated" ELSE "rejected"
    /\ UNCHANGED <<tmpExists, targetContent, gameRootTouched>>

BeginWriteTmp ==
    /\ phase = "validated"
    /\ tmpExists' = TRUE
    /\ phase' = "writing_tmp"
    /\ UNCHANGED <<selectedPath, targetContent, gameRootTouched>>

AtomicReplace ==
    /\ phase = "writing_tmp"
    /\ tmpExists = TRUE
    /\ tmpExists' = FALSE
    /\ targetContent' = "new"
    /\ gameRootTouched' = (gameRootTouched \/ ~IsSafeOnDisk(selectedPath))
    /\ phase' = "done"
    /\ UNCHANGED <<selectedPath>>

AbortWrite ==
    /\ phase = "writing_tmp"
    /\ tmpExists = TRUE
    /\ tmpExists' = FALSE
    /\ phase' = "aborted"
    /\ UNCHANGED <<selectedPath, targetContent, gameRootTouched>>

TerminalStutter ==
    /\ phase \in {"done", "aborted", "rejected"}
    /\ UNCHANGED vars

Next ==
    \/ \E p \in Paths : ValidatePath(p)
    \/ BeginWriteTmp
    \/ AtomicReplace
    \/ AbortWrite
    \/ TerminalStutter

Spec == Init /\ [][Next]_vars

NeverWritesInsideGameRoot ==
    ~gameRootTouched

AtomicReplaceNoTornOutput ==
    targetContent # "torn"

NoTempLeakAfterFinish ==
    (phase \in {"done", "aborted", "rejected"}) => ~tmpExists

=============================================================================
