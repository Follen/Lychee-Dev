------------------------- MODULE MemoryIpcSnapshot -------------------------
EXTENDS Integers

\* Formal model of Lychee Live memory IPC single-record head/body coherence and bounded
\* monotonic sequence discipline (crates/lychee-live/src/memory.rs:344-365,660-701 and
\* addon/Bridge/MemoryProtocol.lua, InputState.lua).
\* Scope note: models frame-level head/body sequence equality and bounded monotonic
\* sequencing; byte-level reverse rereads of physical memory are outside this abstraction.
\* Proves:
\*   1. NoTornFrameAccepted: accepted receipts come from one coherent immutable Lua generation
\*      with matching head/body sequence and valid checksum.
\*   2. AcceptedMatchesQuery: accepted receipts match both queried runtime and exact ticket.
\*   3. SequenceNeverWraps: writer halts capture before exceeding the u32 sequence ceiling.
\*   4. SequenceMonotone: writer sequence never resets or wraps downward.

CONSTANTS
    MaxSeq  \* e.g. 3

Runtimes == {"rt1", "rt2"}
Tickets == {"t1", "t2"}

VARIABLES
    luaSeq,             \* 0..(MaxSeq + 1)
    luaRuntime,         \* Runtimes
    luaTicket,          \* Tickets
    captureStopped,     \* BOOLEAN: writer halted at MaxSeq before u32 wraparound
    readerPhase,        \* "idle" | "read_head" | "read_body" | "accepted" | "retried"
    queryRuntime,       \* Runtimes
    queryTicket,        \* Tickets
    headSeq,            \* 0..(MaxSeq + 1)
    headRuntime,        \* Runtimes
    headTicket,         \* Tickets
    bodySeq,            \* 0..(MaxSeq + 1)
    bodyChecksumOk,     \* BOOLEAN
    recheckSeq          \* 0..(MaxSeq + 1)

vars == <<luaSeq, luaRuntime, luaTicket, captureStopped, readerPhase,
          queryRuntime, queryTicket, headSeq, headRuntime, headTicket,
          bodySeq, bodyChecksumOk, recheckSeq>>

TypeOK ==
    /\ luaSeq \in 0..(MaxSeq + 1)
    /\ luaRuntime \in Runtimes
    /\ luaTicket \in Tickets
    /\ captureStopped \in BOOLEAN
    /\ readerPhase \in {"idle", "read_head", "read_body", "accepted", "retried"}
    /\ queryRuntime \in Runtimes
    /\ queryTicket \in Tickets
    /\ headSeq \in 0..(MaxSeq + 1)
    /\ headRuntime \in Runtimes
    /\ headTicket \in Tickets
    /\ bodySeq \in 0..(MaxSeq + 1)
    /\ bodyChecksumOk \in BOOLEAN
    /\ recheckSeq \in 0..(MaxSeq + 1)

Init ==
    /\ luaSeq = 1
    /\ luaRuntime = "rt1"
    /\ luaTicket = "t1"
    /\ captureStopped = FALSE
    /\ readerPhase = "idle"
    /\ queryRuntime = "rt1"
    /\ queryTicket = "t1"
    /\ headSeq = 0
    /\ headRuntime = "rt1"
    /\ headTicket = "t1"
    /\ bodySeq = 0
    /\ bodyChecksumOk = FALSE
    /\ recheckSeq = 0

\* Lua atomically publishes the next immutable framed string while below the sequence bound.
LuaPublish(rt, t) ==
    /\ ~captureStopped
    /\ luaSeq < MaxSeq
    /\ luaSeq' = luaSeq + 1
    /\ luaRuntime' = rt
    /\ luaTicket' = t
    /\ UNCHANGED <<captureStopped, readerPhase, queryRuntime, queryTicket,
                   headSeq, headRuntime, headTicket, bodySeq, bodyChecksumOk, recheckSeq>>

\* InputState halts sampling once the bounded u32 sequence ceiling is reached.
LuaHaltAtCeiling ==
    /\ ~captureStopped
    /\ luaSeq = MaxSeq
    /\ captureStopped' = TRUE
    /\ UNCHANGED <<luaSeq, luaRuntime, luaTicket, readerPhase, queryRuntime, queryTicket,
                   headSeq, headRuntime, headTicket, bodySeq, bodyChecksumOk, recheckSeq>>

\* Reader begins a query for a specific runtime and ticket, sampling the current head frame.
ReaderReadHead(rt, t) ==
    /\ readerPhase \in {"idle", "retried"}
    /\ queryRuntime' = rt
    /\ queryTicket' = t
    /\ headSeq' = luaSeq
    /\ headRuntime' = luaRuntime
    /\ headTicket' = luaTicket
    /\ readerPhase' = "read_head"
    /\ UNCHANGED <<luaSeq, luaRuntime, luaTicket, captureStopped,
                   bodySeq, bodyChecksumOk, recheckSeq>>

\* Reader fetches the body (possibly after a concurrent LuaPublish or with checksum corruption).
ReaderReadBody(checksumOk) ==
    /\ readerPhase = "read_head"
    /\ checksumOk \in BOOLEAN
    /\ bodySeq' = luaSeq
    /\ bodyChecksumOk' = checksumOk
    /\ readerPhase' = "read_body"
    /\ UNCHANGED <<luaSeq, luaRuntime, luaTicket, captureStopped,
                   queryRuntime, queryTicket, headSeq, headRuntime, headTicket, recheckSeq>>

\* Reverse-evidence re-read confirms head == body == current seq, checksum valid, runtime & ticket exact.
ReaderVerifyAndAccept ==
    /\ readerPhase = "read_body"
    /\ bodyChecksumOk = TRUE
    /\ headSeq = bodySeq
    /\ luaSeq = headSeq
    /\ headRuntime = queryRuntime
    /\ headTicket = queryTicket
    /\ recheckSeq' = luaSeq
    /\ readerPhase' = "accepted"
    /\ UNCHANGED <<luaSeq, luaRuntime, luaTicket, captureStopped,
                   queryRuntime, queryTicket, headSeq, headRuntime, headTicket,
                   bodySeq, bodyChecksumOk>>

\* Any mismatch, concurrent generation shift, or bad checksum forces retry without accepting.
ReaderRetry ==
    /\ readerPhase = "read_body"
    /\ (bodyChecksumOk = FALSE \/ headSeq # bodySeq \/ luaSeq # headSeq
        \/ headRuntime # queryRuntime \/ headTicket # queryTicket)
    /\ readerPhase' = "retried"
    /\ UNCHANGED <<luaSeq, luaRuntime, luaTicket, captureStopped,
                   queryRuntime, queryTicket, headSeq, headRuntime, headTicket,
                   bodySeq, bodyChecksumOk, recheckSeq>>

AcceptedStutter ==
    /\ readerPhase = "accepted"
    /\ UNCHANGED vars

Next ==
    \/ \E rt \in Runtimes, t \in Tickets : LuaPublish(rt, t)
    \/ LuaHaltAtCeiling
    \/ \E rt \in Runtimes, t \in Tickets : ReaderReadHead(rt, t)
    \/ \E ok \in BOOLEAN : ReaderReadBody(ok)
    \/ ReaderVerifyAndAccept
    \/ ReaderRetry
    \/ AcceptedStutter

Spec == Init /\ [][Next]_vars

NoTornFrameAccepted ==
    (readerPhase = "accepted") => (headSeq = bodySeq /\ recheckSeq = headSeq /\ bodyChecksumOk)

AcceptedMatchesQuery ==
    (readerPhase = "accepted") => (headRuntime = queryRuntime /\ headTicket = queryTicket)

SequenceNeverWraps ==
    luaSeq <= MaxSeq

SequenceMonotone ==
    [][luaSeq' >= luaSeq]_vars

=============================================================================
