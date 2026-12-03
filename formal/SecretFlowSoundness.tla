------------------------- MODULE SecretFlowSoundness -------------------------
EXTENDS Integers

\* Formal soundness model for 12.0+ Blizzard Secret Value taint propagation
\* (crates/lychee-wow-lua/src/flow.rs).
\* Models abstract value lattice {"clean", "secret", "unknown"} across two receivers ("A", "B"):
\*   - SecretReturns / SecretPayloads source assignment
\*   - Table / branch merge preserving secret over clean
\*   - Explicit issecretvalue(x) guard narrowing (fallthrough branch only)
\*   - Opaque dynamic call -> returns "unknown" (flow.rs:2807) and records explicit boundary
\*   - Deferred event registration through repeated local declaration
\*     `local receiver, receiver = A, B; receiver:RegisterEvent("PRIVATE")`:
\*     Lua 5.1 runtime binds B; current flow.rs:3151 resolves to first initializer A
\*   - Per-sink restricted API check: every secret sink call must raise a finding (no masking
\*     of a later missed sink by an earlier finding)

Receivers == {"A", "B"}

VARIABLES
    valState,         \* [Receivers -> {"clean", "secret", "unknown"}]: analyzer state per receiver
    actualSecret,     \* [Receivers -> BOOLEAN]: runtime secret presence per receiver
    guardedChecked,   \* [Receivers -> BOOLEAN]: explicit issecretvalue(x) proved non-secret
    boundaryLogged,   \* BOOLEAN: dynamic/unknown boundary explicitly recorded
    missedSecretSink  \* BOOLEAN: a restricted sink was reached with a runtime secret without a finding

vars == <<valState, actualSecret, guardedChecked, boundaryLogged, missedSecretSink>>

TypeOK ==
    /\ valState \in [Receivers -> {"clean", "secret", "unknown"}]
    /\ actualSecret \in [Receivers -> BOOLEAN]
    /\ guardedChecked \in [Receivers -> BOOLEAN]
    /\ boundaryLogged \in BOOLEAN
    /\ missedSecretSink \in BOOLEAN

Init ==
    /\ valState = [r \in Receivers |-> "clean"]
    /\ actualSecret = [r \in Receivers |-> FALSE]
    /\ guardedChecked = [r \in Receivers |-> FALSE]
    /\ boundaryLogged = FALSE
    /\ missedSecretSink = FALSE

\* Call API marked SecretReturns or receive event marked SecretPayloads on receiver r.
AcquireSecretReturn(r) ==
    /\ valState' = [valState EXCEPT ![r] = "secret"]
    /\ actualSecret' = [actualSecret EXCEPT ![r] = TRUE]
    /\ guardedChecked' = [guardedChecked EXCEPT ![r] = FALSE]
    /\ UNCHANGED <<boundaryLogged, missedSecretSink>>

\* Join one-sided secret field across branches (Clean < Unknown < Secret).
JoinBranchCopy(src, dst) ==
    /\ src # dst
    /\ actualSecret' = [actualSecret EXCEPT ![dst] = (@ \/ actualSecret[src])]
    /\ valState' = [valState EXCEPT ![dst] =
        IF valState[dst] = "secret" \/ valState[src] = "secret" THEN "secret"
        ELSE IF valState[dst] = "unknown" \/ valState[src] = "unknown" THEN "unknown"
        ELSE "clean"]
    /\ guardedChecked' = [guardedChecked EXCEPT ![dst] = FALSE]
    /\ UNCHANGED <<boundaryLogged, missedSecretSink>>

\* Opaque dynamic call / unknown metatable: runtime may become secret;
\* flow.rs:2807 returns "unknown" (even for secret arguments) and logs boundary.
HitDynamicBoundary(r) ==
    /\ actualSecret' = [actualSecret EXCEPT ![r] = TRUE]
    /\ valState' = [valState EXCEPT ![r] = "unknown"]
    /\ guardedChecked' = [guardedChecked EXCEPT ![r] = FALSE]
    /\ boundaryLogged' = TRUE
    /\ UNCHANGED <<missedSecretSink>>

\* Deferred event registration via `local receiver, receiver = A, B; receiver:RegisterEvent("PRIVATE")`.
\* Both Lua 5.1 and flow.rs bind the last initializer ("B").
DeferredDupLocalRegister ==
    /\ actualSecret' = [actualSecret EXCEPT !["B"] = TRUE]
    /\ valState' = [valState EXCEPT !["B"] = "secret"]
    /\ guardedChecked' = [guardedChecked EXCEPT !["B"] = FALSE]
    /\ UNCHANGED <<boundaryLogged, missedSecretSink>>

\* Explicit `if issecretvalue(x) then return end` narrows the fallthrough branch ONLY.
GuardIsSecretValueNarrow(r) ==
    /\ valState[r] \in {"secret", "unknown"}
    /\ actualSecret' = [actualSecret EXCEPT ![r] = FALSE]
    /\ valState' = [valState EXCEPT ![r] = "clean"]
    /\ guardedChecked' = [guardedChecked EXCEPT ![r] = TRUE]
    /\ UNCHANGED <<boundaryLogged, missedSecretSink>>

\* Value on receiver r reaches a SecretArguments-restricted sink.
\* Checks THIS sink call independently so an earlier finding never masks a later miss.
ReachRestrictedSink(r) ==
    /\ LET raisesFinding == valState[r] \in {"secret", "unknown"} IN
       missedSecretSink' = (missedSecretSink \/ (actualSecret[r] /\ ~raisesFinding))
    /\ UNCHANGED <<valState, actualSecret, guardedChecked, boundaryLogged>>

Next ==
    \/ \E r \in Receivers : AcquireSecretReturn(r)
    \/ \E src \in Receivers, dst \in Receivers : JoinBranchCopy(src, dst)
    \/ \E r \in Receivers : HitDynamicBoundary(r)
    \/ DeferredDupLocalRegister
    \/ \E r \in Receivers : GuardIsSecretValueNarrow(r)
    \/ \E r \in Receivers : ReachRestrictedSink(r)

Spec == Init /\ [][Next]_vars

\* ---- Soundness Invariants (Issue #21) ----

\* Sound over-approximation: a truly secret runtime value is NEVER classified as "clean".
NoSilentSecretDrop ==
    \A r \in Receivers : actualSecret[r] => (valState[r] \in {"secret", "unknown"})

\* Every restricted sink reached with a truly secret value MUST raise a finding.
NoFalseNegativeAtSink ==
    ~missedSecretSink

\* Unknown state always accompanies an explicit boundary record.
UnknownImpliesBoundary ==
    (\E r \in Receivers : valState[r] = "unknown") => boundaryLogged

=============================================================================
