------------------------- MODULE SecretFlowSoundness -------------------------
EXTENDS Integers

\* Formal soundness model for 12.0+ Blizzard Secret Value taint propagation (Issue #21).
\* Models abstract value lattice: {"clean", "secret", "unknown"} across:
\*   - SecretReturns / SecretPayloads source assignment
\*   - Variable / table / ns copy propagation
\*   - Explicit issecretvalue(x) guard narrowing (only fallthrough branch narrows)
\*   - Dynamic call / unknown metatable -> must record explicit boundary, never clean!
\*   - Restricted Sink (SecretArguments) check -> must raise finding whenever value is secret or unknown!

VARIABLES
    valState,        \* {"clean", "secret", "unknown"}: abstract state tracked by analyzer
    actualSecret,    \* BOOLEAN: whether runtime value can actually be a Blizzard secret value
    guardedChecked,  \* BOOLEAN: whether explicit issecretvalue(x) guard proved non-secret on this path
    boundaryLogged,  \* BOOLEAN: whether dynamic/unknown boundary was explicitly reported
    secretAtSink,    \* BOOLEAN: whether a truly secret value ever reached a restricted sink
    findingRaised    \* BOOLEAN: whether analyzer raised a finding or boundary warning

vars == <<valState, actualSecret, guardedChecked, boundaryLogged, secretAtSink, findingRaised>>

TypeOK ==
    /\ valState \in {"clean", "secret", "unknown"}
    /\ actualSecret \in BOOLEAN
    /\ guardedChecked \in BOOLEAN
    /\ boundaryLogged \in BOOLEAN
    /\ secretAtSink \in BOOLEAN
    /\ findingRaised \in BOOLEAN

Init ==
    /\ valState = "clean"
    /\ actualSecret = FALSE
    /\ guardedChecked = FALSE
    /\ boundaryLogged = FALSE
    /\ secretAtSink = FALSE
    /\ findingRaised = FALSE

\* Call API marked SecretReturns or receive event marked SecretPayloads.
AcquireSecretReturn ==
    /\ valState' = "secret"
    /\ actualSecret' = TRUE
    /\ guardedChecked' = FALSE
    /\ UNCHANGED <<boundaryLogged, secretAtSink, findingRaised>>

\* Propagate through local assignment, table field, ns shared table, or function return.
PropagateCopy ==
    /\ valState \in {"clean", "secret", "unknown"}
    /\ UNCHANGED vars

\* Encounter dynamic call, loadstring, or unknown metatable:
\* runtime MAY become secret -> analyzer MUST mark unknown and log boundary!
HitDynamicBoundary ==
    /\ actualSecret' = TRUE
    /\ valState' = IF valState = "secret" THEN "secret" ELSE "unknown"
    /\ guardedChecked' = FALSE
    /\ boundaryLogged' = TRUE
    /\ UNCHANGED <<secretAtSink, findingRaised>>

\* Explicit `if issecretvalue(x) then return end` narrows the fallthrough branch ONLY.
GuardIsSecretValueNarrow ==
    /\ valState \in {"secret", "unknown"}
    /\ actualSecret' = FALSE
    /\ valState' = "clean"
    /\ guardedChecked' = TRUE
    /\ UNCHANGED <<boundaryLogged, secretAtSink, findingRaised>>

\* Value reaches a SecretArguments-restricted API or comparison/arithmetic sink.
ReachRestrictedSink ==
    /\ secretAtSink' = (secretAtSink \/ actualSecret)
    /\ findingRaised' = (findingRaised \/ valState \in {"secret", "unknown"})
    /\ UNCHANGED <<valState, actualSecret, guardedChecked, boundaryLogged>>

Next ==
    \/ AcquireSecretReturn
    \/ PropagateCopy
    \/ HitDynamicBoundary
    \/ GuardIsSecretValueNarrow
    \/ ReachRestrictedSink

Spec == Init /\ [][Next]_vars

\* ---- Soundness Invariants (Issue #21) ----

\* Sound over-approximation: a truly secret runtime value is NEVER classified as "clean".
NoSilentSecretDrop ==
    actualSecret => (valState \in {"secret", "unknown"})

\* Every restricted sink reached with a truly secret value MUST raise a finding.
NoFalseNegativeAtSink ==
    secretAtSink => findingRaised

\* Unknown state always accompanies an explicit boundary record.
UnknownImpliesBoundary ==
    (valState = "unknown") => boundaryLogged

=============================================================================
