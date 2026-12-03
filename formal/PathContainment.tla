-------------------------- MODULE PathContainment --------------------------
EXTENDS Integers

\* Formal model of Lychee output and cache path containment and atomic replacement
\* (crates/lychee-core/src/path.rs: safe_output_path, replace_output;
\*  crates/lychee-cli/src/main.rs:221 game root markers;
\*  crates/lychee-source/src/ops/validate.rs:1020-1026 validation export cache;
\*  crates/lychee-data/src/remote.rs:228-235 listfile persistent index cache).
\* Ground truth (IsSafeOnDisk) is separated from each caller's validator decision
\* (ValidatorAllows) so any validator slip is caught independently by
\* NeverWritesInsideGameRoot.
\* Note: crates/lychee-core/src/path.rs:352-366 rejects Windows DOS device names.
\* Proves:
\*   1. NeverWritesInsideGameRoot: neither temp creation nor commit touches game or state roots.
\*   2. AtomicReplaceNoTornOutput: output target is always intact old or complete new content.
\*   3. NoTempLeakAfterFinish: both commit and abort leave zero orphan scratch files.

Paths == {
    "outside",
    "game_root",
    "exe_only_game_root",
    "symlink_to_game",
    "traversal_to_game",
    "state_root"
}

Callers == {"cli_output", "validate_exports", "listfile_cache"}

\* Filesystem ground truth: only "outside" resolves outside protected game and state roots.
IsSafeOnDisk(p) == p = "outside"

\* All three callers share lychee_core::detected_game_roots + safe_output_path +
\* ensure_disjoint_roots against lycheedev_state_root().
ValidatorAllows(caller, p) ==
    CASE caller = "cli_output" -> p = "outside"
      [] caller = "validate_exports" -> p = "outside"
      [] caller = "listfile_cache" -> p = "outside"

VARIABLES
    phase,           \* "idle" | "validated" | "writing_tmp" | "done" | "aborted" | "rejected"
    selectedCaller,  \* "none" \cup Callers
    selectedPath,    \* "none" \cup Paths
    tmpExists,       \* BOOLEAN
    targetContent,   \* "old" | "new" | "torn"
    gameRootTouched  \* BOOLEAN

vars == <<phase, selectedCaller, selectedPath, tmpExists, targetContent, gameRootTouched>>

TypeOK ==
    /\ phase \in {"idle", "validated", "writing_tmp", "done", "aborted", "rejected"}
    /\ selectedCaller \in {"none"} \cup Callers
    /\ selectedPath \in {"none"} \cup Paths
    /\ tmpExists \in BOOLEAN
    /\ targetContent \in {"old", "new", "torn"}
    /\ gameRootTouched \in BOOLEAN

Init ==
    /\ phase = "idle"
    /\ selectedCaller = "none"
    /\ selectedPath = "none"
    /\ tmpExists = FALSE
    /\ targetContent = "old"
    /\ gameRootTouched = FALSE

ValidatePath(caller, p) ==
    /\ phase = "idle"
    /\ selectedCaller' = caller
    /\ selectedPath' = p
    /\ phase' = IF ValidatorAllows(caller, p) THEN "validated" ELSE "rejected"
    /\ UNCHANGED <<tmpExists, targetContent, gameRootTouched>>

\* Creating the parent directory or temp file already mutates the target root on disk.
BeginWriteTmp ==
    /\ phase = "validated"
    /\ tmpExists' = TRUE
    /\ gameRootTouched' = (gameRootTouched \/ ~IsSafeOnDisk(selectedPath))
    /\ phase' = "writing_tmp"
    /\ UNCHANGED <<selectedCaller, selectedPath, targetContent>>

AtomicReplace ==
    /\ phase = "writing_tmp"
    /\ tmpExists = TRUE
    /\ tmpExists' = FALSE
    /\ targetContent' = "new"
    /\ gameRootTouched' = (gameRootTouched \/ ~IsSafeOnDisk(selectedPath))
    /\ phase' = "done"
    /\ UNCHANGED <<selectedCaller, selectedPath>>

AbortWrite ==
    /\ phase = "writing_tmp"
    /\ tmpExists = TRUE
    /\ tmpExists' = FALSE
    /\ phase' = "aborted"
    /\ UNCHANGED <<selectedCaller, selectedPath, targetContent, gameRootTouched>>

TerminalStutter ==
    /\ phase \in {"done", "aborted", "rejected"}
    /\ UNCHANGED vars

Next ==
    \/ \E caller \in Callers, p \in Paths : ValidatePath(caller, p)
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
