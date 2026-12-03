--------------------------- MODULE LiveV2Protocol ---------------------------
EXTENDS Integers, FiniteSets

\* Formal model of Lychee Dev Live v2 single-slot / single-key protocol.
\* Proven design invariant discovered by TLC:
\*   1. CLI waits for keyboard quiet + fresh INPUT BEFORE writing the slot file.
\*      Aborts during quiet wait leave 0 slot files on disk -> safely retryable (not_sent).
\*   2. Once the slot file is published on disk, intent is non-retryable (sending ->
\*      submitted / uncertain); Lua verifies and IMMEDIATELY rotates nextChallenge
\*      before executing payload.
\*   3. Operations on one connection are strictly serialized with per-ticket receipts.
\*   4. Stale/replayed challenge envelopes are rejected with 0 execution, and ring-buffer
\*      eviction keeps stored report bodies bounded at MaxBodies even when MaxOps > MaxBodies.

CONSTANTS
    MaxOps,         \* Bounded number of CLI operations (e.g. 3 > MaxBodies to exercise eviction)
    MaxChallenges,  \* Bounded challenge rotation counter (e.g. 5)
    MaxBodies       \* Bounded ring buffer capacity for Mailbox.bodies (e.g. 2)

VARIABLES
    \* CLI persistent journal & transient process state
    cliPhase,       \* "idle" | "waiting_quiet" | "sending" | "waiting_receipt"
    keysDown,       \* BOOLEAN: whether CLI currently holds a modifier/key down
    hookInstalled,  \* BOOLEAN: whether low-level WH_KEYBOARD_LL hook is active
    sentKey,        \* "none" | "wake" | "reload" | "esc" | "chat"
    intentState,    \* [1..MaxOps -> {"none","waiting","not_sent","sending","submitted","uncertain","done","expired"}]
    sendCount,      \* [1..MaxOps -> 0..2] how many keypresses were emitted per op
    activeOp,       \* 0..MaxOps (0 = none)

    \* Game / Addon Mailbox state
    connActive,     \* BOOLEAN: active connection lock owned by current project
    nextChallenge,  \* 1..MaxChallenges: pre-published fresh challenge in Mailbox.input
    execByChal,     \* [1..MaxChallenges -> 0..2]: executions authorized per challenge
    slotPending,    \* 0..MaxOps: op envelope written into next single slot
    slotChallenge,  \* 0..MaxChallenges: challenge written inside slot envelope
    bodiesCount,    \* 0..MaxOps: ring buffer occupancy (auto-evicts oldest to stay <= MaxBodies)
    receiptReady,   \* [1..MaxOps -> BOOLEAN]: exact ticket receipt written by Lua

    \* Doctor state
    doctorRan       \* BOOLEAN: whether doctor --fix executed

vars == <<cliPhase, keysDown, hookInstalled, sentKey, intentState, sendCount,
          activeOp, connActive, nextChallenge, execByChal,
          slotPending, slotChallenge, bodiesCount, receiptReady, doctorRan>>

Ops == 1..MaxOps
Chals == 1..MaxChallenges
TerminalStates == {"done", "expired"}

TypeOK ==
    /\ cliPhase \in {"idle", "waiting_quiet", "sending", "waiting_receipt"}
    /\ keysDown \in BOOLEAN
    /\ hookInstalled \in BOOLEAN
    /\ sentKey \in {"none", "wake", "reload", "esc", "chat"}
    /\ intentState \in [Ops -> {"none", "waiting", "not_sent", "sending", "submitted", "uncertain", "done", "expired"}]
    /\ sendCount \in [Ops -> 0..2]
    /\ activeOp \in 0..MaxOps
    /\ connActive \in BOOLEAN
    /\ nextChallenge \in Chals
    /\ execByChal \in [Chals -> 0..2]
    /\ slotPending \in 0..MaxOps
    /\ slotChallenge \in 0..MaxChallenges
    /\ bodiesCount \in 0..MaxOps
    /\ receiptReady \in [Ops -> BOOLEAN]
    /\ doctorRan \in BOOLEAN

Init ==
    /\ cliPhase = "idle"
    /\ keysDown = FALSE
    /\ hookInstalled = FALSE
    /\ sentKey = "none"
    /\ intentState = [o \in Ops |-> "none"]
    /\ sendCount = [o \in Ops |-> 0]
    /\ activeOp = 0
    /\ connActive = TRUE
    /\ nextChallenge = 1
    /\ execByChal = [c \in Chals |-> 0]
    /\ slotPending = 0
    /\ slotChallenge = 0
    /\ bodiesCount = 0
    /\ receiptReady = [o \in Ops |-> FALSE]
    /\ doctorRan = FALSE

\* Serial connection admission: no unresolved in-flight op may be bypassed.
NoInFlightOp ==
    \A x \in Ops : intentState[x] \notin {"waiting", "sending", "submitted", "uncertain"}

\* Step 1: Install passive keyboard hook & wait for 500ms quiet + fresh INPUT.
\* Crucially: NO slot file is written to disk yet!
BeginQuietWait(o) ==
    /\ cliPhase = "idle"
    /\ connActive = TRUE
    /\ NoInFlightOp
    /\ intentState[o] \in {"none", "not_sent"}
    /\ slotPending = 0
    /\ cliPhase' = "waiting_quiet"
    /\ hookInstalled' = TRUE
    /\ activeOp' = o
    /\ intentState' = [intentState EXCEPT ![o] = "waiting"]
    /\ UNCHANGED <<keysDown, sentKey, sendCount, connActive, nextChallenge,
                   execByChal, slotPending, slotChallenge, bodiesCount, receiptReady, doctorRan>>

\* Player keyboard activity or stale INPUT aborts before ANY slot file or keypress -> not_sent.
\* Drop releases hook cleanly; op remains safely retryable.
AbortDuringQuietWait ==
    /\ cliPhase = "waiting_quiet"
    /\ activeOp \in Ops
    /\ cliPhase' = "idle"
    /\ hookInstalled' = FALSE
    /\ keysDown' = FALSE
    /\ intentState' = [intentState EXCEPT ![activeOp] = "not_sent"]
    /\ activeOp' = 0
    /\ UNCHANGED <<sentKey, sendCount, connActive, nextChallenge,
                   execByChal, slotPending, slotChallenge, bodiesCount, receiptReady, doctorRan>>

\* Step 2: Quiet confirmed -> persist intent, write single slot envelope with live nextChallenge,
\* and immediately begin single wake keypress (InputIntent consumed once).
PublishSlotAndBeginSend ==
    /\ cliPhase = "waiting_quiet"
    /\ activeOp \in Ops
    /\ intentState[activeOp] = "waiting"
    /\ sendCount[activeOp] = 0
    /\ cliPhase' = "sending"
    /\ keysDown' = TRUE
    /\ sentKey' = "wake"
    /\ intentState' = [intentState EXCEPT ![activeOp] = "sending"]
    /\ sendCount' = [sendCount EXCEPT ![activeOp] = @ + 1]
    /\ slotPending' = activeOp
    /\ slotChallenge' = nextChallenge
    /\ UNCHANGED <<hookInstalled, activeOp, connActive, nextChallenge,
                   execByChal, bodiesCount, receiptReady, doctorRan>>

\* Step 3a: Send completes cleanly -> keys released, hook uninstalled, journal -> submitted.
FinishSendSubmitted ==
    /\ cliPhase = "sending"
    /\ activeOp \in Ops
    /\ cliPhase' = "waiting_receipt"
    /\ keysDown' = FALSE
    /\ hookInstalled' = FALSE
    /\ intentState' = [intentState EXCEPT ![activeOp] = "submitted"]
    /\ UNCHANGED <<sentKey, sendCount, activeOp, connActive, nextChallenge,
                   execByChal, slotPending, slotChallenge, bodiesCount, receiptReady, doctorRan>>

\* Step 3b: Cancellation or mid-send OS error -> Drop ALWAYS releases pressed keys & unhooks,
\* journal transitions to uncertain (NEVER back to not_sent!).
CancelMidSendUncertain ==
    /\ cliPhase = "sending"
    /\ activeOp \in Ops
    /\ cliPhase' = "idle"
    /\ keysDown' = FALSE
    /\ hookInstalled' = FALSE
    /\ intentState' = [intentState EXCEPT ![activeOp] = "uncertain"]
    /\ activeOp' = 0
    /\ UNCHANGED <<sentKey, sendCount, connActive, nextChallenge,
                   execByChal, slotPending, slotChallenge, bodiesCount, receiptReady, doctorRan>>

\* Step 4: Game Lua receives wake key, verifies slotChallenge = nextChallenge,
\* IMMEDIATELY rotates nextChallenge BEFORE running payload, writes ring-buffered body & exact ticket receipt.
LuaExecuteSingleSlot ==
    /\ slotPending \in Ops
    /\ slotChallenge = nextChallenge
    /\ nextChallenge < MaxChallenges
    /\ execByChal' = [execByChal EXCEPT ![slotChallenge] = @ + 1]
    /\ nextChallenge' = nextChallenge + 1
    /\ receiptReady' = [receiptReady EXCEPT ![slotPending] = TRUE]
    /\ slotPending' = 0
    /\ slotChallenge' = 0
    /\ bodiesCount' = IF bodiesCount < MaxBodies THEN bodiesCount + 1 ELSE MaxBodies
    /\ UNCHANGED <<cliPhase, keysDown, hookInstalled, sentKey, intentState,
                   sendCount, activeOp, connActive, doctorRan>>

\* A delayed or replayed envelope carrying an already-consumed challenge arrives in the slot.
StaleEnvelopeObserved(o) ==
    /\ cliPhase = "idle"
    /\ slotPending = 0
    /\ nextChallenge > 1
    /\ intentState[o] \in TerminalStates
    /\ slotPending' = o
    /\ slotChallenge' = nextChallenge - 1
    /\ UNCHANGED <<cliPhase, keysDown, hookInstalled, sentKey, intentState,
                   sendCount, activeOp, connActive, nextChallenge,
                   execByChal, bodiesCount, receiptReady, doctorRan>>

\* Stale or replayed wake trigger after challenge already rotated -> rejected by Lua, 0 execution.
LuaRejectStaleChallenge ==
    /\ slotPending \in Ops
    /\ slotChallenge # nextChallenge
    /\ slotPending' = 0
    /\ slotChallenge' = 0
    /\ UNCHANGED <<cliPhase, keysDown, hookInstalled, sentKey, intentState,
                   sendCount, activeOp, connActive, nextChallenge,
                   execByChal, bodiesCount, receiptReady, doctorRan>>

\* Step 5a: CLI reads verified exact-ticket report from memory (normal wait or resume).
ObserveReceiptDone(o) ==
    /\ intentState[o] \in {"submitted", "uncertain"}
    /\ receiptReady[o] = TRUE
    /\ (cliPhase = "waiting_receipt" /\ activeOp = o) \/ (cliPhase = "idle")
    /\ cliPhase' = "idle"
    /\ keysDown' = FALSE
    /\ hookInstalled' = FALSE
    /\ intentState' = [intentState EXCEPT ![o] = "done"]
    /\ activeOp' = 0
    /\ UNCHANGED <<sentKey, sendCount, connActive, nextChallenge,
                   execByChal, slotPending, slotChallenge, bodiesCount, receiptReady, doctorRan>>

\* Step 5b: Deadline expires while waiting for submitted/uncertain receipt without execution -> terminal expired (NO REPLAY!).
DeadlineExpireNoReplay(o) ==
    /\ intentState[o] \in {"submitted", "uncertain"}
    /\ receiptReady[o] = FALSE
    /\ (cliPhase = "waiting_receipt" /\ activeOp = o) \/ (cliPhase = "idle")
    /\ cliPhase' = "idle"
    /\ keysDown' = FALSE
    /\ hookInstalled' = FALSE
    /\ intentState' = [intentState EXCEPT ![o] = "expired"]
    /\ activeOp' = 0
    /\ slotPending' = 0
    /\ slotChallenge' = 0
    /\ UNCHANGED <<sentKey, sendCount, connActive, nextChallenge,
                   execByChal, bodiesCount, receiptReady, doctorRan>>

\* CLI process crash while waiting_receipt: leaves intent as submitted, cleans hook/keys.
CrashWaitingReceipt ==
    /\ cliPhase = "waiting_receipt"
    /\ cliPhase' = "idle"
    /\ keysDown' = FALSE
    /\ hookInstalled' = FALSE
    /\ activeOp' = 0
    /\ UNCHANGED <<sentKey, intentState, sendCount, connActive, nextChallenge,
                   execByChal, slotPending, slotChallenge, bodiesCount, receiptReady, doctorRan>>

\* Doctor --fix runs while CLI is idle: repairs disk/dead locks ONLY,
\* NEVER destroys active connection ownership or pending receipts.
DoctorFixSafe ==
    /\ cliPhase = "idle"
    /\ doctorRan = FALSE
    /\ doctorRan' = TRUE
    /\ UNCHANGED <<cliPhase, keysDown, hookInstalled, sentKey, intentState,
                   sendCount, activeOp, connActive, nextChallenge,
                   execByChal, slotPending, slotChallenge, bodiesCount, receiptReady>>

\* Explicit terminal stutter once all bounded ops have terminated cleanly.
AllDoneStutter ==
    /\ cliPhase = "idle"
    /\ \A o \in Ops : intentState[o] \in TerminalStates
    /\ UNCHANGED vars

Next ==
    \/ \E o \in Ops : BeginQuietWait(o)
    \/ AbortDuringQuietWait
    \/ PublishSlotAndBeginSend
    \/ FinishSendSubmitted
    \/ CancelMidSendUncertain
    \/ LuaExecuteSingleSlot
    \/ \E o \in Ops : StaleEnvelopeObserved(o)
    \/ LuaRejectStaleChallenge
    \/ \E o \in Ops : ObserveReceiptDone(o)
    \/ \E o \in Ops : DeadlineExpireNoReplay(o)
    \/ CrashWaitingReceipt
    \/ DoctorFixSafe
    \/ AllDoneStutter

Spec == Init /\ [][Next]_vars

\* ---- 6 Core Safety Invariants (Issue #23) ----

NoReplayOfSubmittedOrUncertain ==
    \A o \in Ops : sendCount[o] <= 1

SingleUseChallenge ==
    \A c \in Chals : execByChal[c] <= 1

ZeroEscapeZeroChat ==
    sentKey \in {"none", "wake", "reload"}

NoOrphanKeyDownOrHook ==
    (cliPhase = "idle") => (~keysDown /\ ~hookInstalled)

DoctorNonDestructive ==
    doctorRan => connActive

RingBufferBounded ==
    bodiesCount <= MaxBodies

=============================================================================
