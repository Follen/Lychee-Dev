-------------------------- MODULE AudioRingLifecycle --------------------------
EXTENDS Integers, Sequences, FiniteSets
CONSTANTS MaxVoices, Capacity
Handles == 1..(MaxVoices + 1)
Buffers == 1..3
\* Positive = Play, negative = Stop, zero = StopAll. Drop signals separately.
Commands == Handles \cup {-h : h \in Handles} \cup {0}
Members(s) == {s[i] : i \in 1..Len(s)}
AppendVoice(s,h) == Append(IF Len(s) = MaxVoices THEN Tail(s) ELSE s, h)
Without(s,h) == SelectSeq(s, LAMBDA v : v # h)

VARIABLES slice, issued, channel, pending, loading, voices, stopped,
          returned, badMix, wrongEviction, joined, shutdownFlag, wakeSent, exited,
          phase, deviceOpen, ring, cursor, clean, retained, damaged, shuttingDown

worker == <<issued, channel, pending, loading, voices, stopped, returned, badMix,
            wrongEviction, joined, shutdownFlag, wakeSent, exited>>
device == <<phase, deviceOpen, ring, cursor, clean, retained, damaged, shuttingDown>>
vars == <<slice, worker, device>>

\* Check the FIFO/decoder/mixer and the WinMM owner as two projections.
\* Render demand, stop-all, idle timeout and shutdown are inputs on the ring side.
Init ==
    /\ slice \in {"mixer","ring"}
    /\ issued = 0 /\ channel = <<>> /\ pending = <<>> /\ loading = 0
    /\ voices = <<>> /\ stopped = {} /\ returned = TRUE /\ badMix = FALSE
    /\ wrongEviction = FALSE /\ joined = FALSE
    /\ shutdownFlag = FALSE /\ wakeSent = FALSE /\ exited = FALSE
    /\ phase = "idle" /\ deviceOpen = FALSE /\ ring = [b \in Buffers |-> "free"]
    /\ cursor = 1 /\ clean = TRUE /\ retained = FALSE /\ damaged = FALSE
    /\ shuttingDown = FALSE

TypeOK ==
    /\ slice \in {"mixer","ring"} /\ issued \in 0..(MaxVoices+1)
    /\ channel \in Seq(Commands) /\ Len(channel) <= Capacity
    /\ pending \in Seq(Handles) /\ loading \in Handles \cup {0}
    /\ voices \in Seq(Handles) /\ stopped \subseteq Handles
    /\ returned \in BOOLEAN /\ badMix \in BOOLEAN /\ wrongEviction \in BOOLEAN /\ joined \in BOOLEAN
    /\ shutdownFlag \in BOOLEAN /\ wakeSent \in BOOLEAN /\ exited \in BOOLEAN
    /\ phase \in {"idle","prepare","ready","reset","unprepare","close","released","joined"}
    /\ deviceOpen \in BOOLEAN /\ ring \in [Buffers -> {"free","prepared","queued","done"}]
    /\ cursor \in Buffers /\ clean \in BOOLEAN /\ retained \in BOOLEAN
    /\ damaged \in BOOLEAN /\ shuttingDown \in BOOLEAN

VoiceCountBounded == Len(voices) <= MaxVoices /\ ~wrongEviction
StoppedHandleNeverMixes == ~badMix
NoUseAfterFreeWaveHdr ==
    /\ ~damaged
    /\ ((phase \in {"released","joined"} /\ (\E b \in Buffers : ring[b] # "free")) => retained)
NoHandleLeakOnCleanReset ==
    (phase \in {"released","joined"} /\ clean) => (~deviceOpen /\ \A b \in Buffers : ring[b] = "free")
\* Keep the public shutdown property name with its OS success precondition.
NoHandleLeakOnShutdown == NoHandleLeakOnCleanReset

UiSend(cmd) ==
    LET space == Len(channel) < Capacity
        admitted == cmd <= 0 \/ Len(SelectSeq(channel, LAMBDA c : c > 0)) < 1
    IN /\ ~joined
       /\ issued' = IF cmd > 0 THEN cmd ELSE issued
       /\ channel' = IF space /\ admitted THEN Append(channel,cmd) ELSE channel
       /\ returned' = TRUE \* try_send returns on Full as well as Ok
       /\ UNCHANGED <<slice, pending, loading, voices, stopped, badMix, wrongEviction, joined, shutdownFlag, wakeSent, exited, device>>

\* A guard that disables sending on Full also violates the API contract,
\* even if such a call never reaches an explicit "blocked" state.
UiThreadNeverBlocks ==
    /\ returned
    /\ (slice = "mixer" /\ ~shutdownFlag =>
          /\ ENABLED UiSend(0)
          /\ \A h \in 1..issued : ENABLED UiSend(-h)
          /\ issued < MaxVoices + 1 => ENABLED UiSend(issued+1))

ProcessHead ==
    /\ channel # <<>>
    /\ LET cmd == Head(channel) IN
       /\ channel' = Tail(channel)
       /\ pending' = CASE cmd > 0 -> AppendVoice(pending,cmd)
                       [] cmd < 0 -> Without(pending,-cmd) [] OTHER -> <<>>
       /\ loading' = IF cmd = 0 \/ loading = -cmd THEN 0 ELSE loading
       /\ voices' = CASE cmd > 0 -> voices [] cmd < 0 -> Without(voices,-cmd) [] OTHER -> <<>>
       /\ stopped' = CASE cmd < 0 -> stopped \cup {-cmd}
                       [] cmd = 0 -> stopped \cup Members(pending) \cup Members(voices)
                                            \cup ({loading} \ {0})
                       [] OTHER -> stopped
    /\ UNCHANGED <<slice, issued, returned, badMix, wrongEviction, joined, shutdownFlag, wakeSent, exited, device>>

StartDecode ==
    /\ loading = 0 /\ pending # <<>> /\ loading' = Head(pending) /\ pending' = Tail(pending)
    /\ UNCHANGED <<slice, issued, channel, voices, stopped, returned, badMix, wrongEviction, joined, shutdownFlag, wakeSent, exited, device>>

FinishDecode(ok) ==
    LET nextVoices == IF ok THEN AppendVoice(voices,loading) ELSE voices IN
    /\ loading # 0 /\ voices' = nextVoices /\ loading' = 0
    /\ wrongEviction' = (ok /\ Len(voices) = MaxVoices /\
                          nextVoices # Append(SubSeq(voices,2,Len(voices)),loading))
    /\ UNCHANGED <<slice, issued, channel, pending, stopped, returned, badMix, joined, shutdownFlag, wakeSent, exited, device>>

Mix ==
    /\ voices # <<>>
    /\ badMix' = (Members(voices) \cap stopped # {})
    /\ \E ended \in SUBSET Members(voices) : voices' = SelectSeq(voices,LAMBDA h : h \notin ended)
    /\ UNCHANGED <<slice, issued, channel, pending, loading, stopped, returned, wrongEviction, joined, shutdownFlag, wakeSent, exited, device>>

DeviceUnavailable ==
    /\ voices # <<>> /\ voices' = <<>>
    /\ UNCHANGED <<slice, issued, channel, pending, loading, stopped, returned,
                   badMix, wrongEviction, joined, shutdownFlag, wakeSent, exited, device>>

DropWorker ==
    /\ shutdownFlag' = TRUE /\ wakeSent' = (Len(channel) < Capacity)
    /\ UNCHANGED <<slice, issued, channel, pending, loading, voices, stopped,
                   returned, badMix, wrongEviction, joined, exited, device>>

ExitWorker ==
    /\ shutdownFlag /\ ~exited /\ (wakeSent \/ channel # <<>>)
    /\ exited' = TRUE
    /\ UNCHANGED <<slice, issued, channel, pending, loading, voices, stopped, returned,
                   badMix, wrongEviction, joined, shutdownFlag, wakeSent, device>>

JoinWorker ==
    /\ exited /\ joined' = TRUE
    /\ UNCHANGED <<slice, issued, channel, pending, loading, voices, stopped, returned,
                   badMix, wrongEviction, shutdownFlag, wakeSent, exited, device>>

MixerNext == ExitWorker \/ JoinWorker \/ (~shutdownFlag /\
    (UiSend(0) \/ (\E h \in 1..issued : UiSend(-h))
     \/ (issued < MaxVoices + 1 /\ UiSend(issued+1)) \/ ProcessHead
     \/ StartDecode \/ (\E ok \in BOOLEAN : FinishDecode(ok)) \/ Mix \/ DeviceUnavailable \/ DropWorker))

\* A successful open allocates three stable slots. A no-device result stays
\* idle (run_mixer silences voices). Prepare may fail partway through the ring.
Open(ok) ==
    /\ phase = "idle" /\ ~shuttingDown
    /\ phase' = IF ok THEN "prepare" ELSE "idle"
    /\ deviceOpen' = ok
    /\ cursor' = 1
    /\ UNCHANGED <<slice, worker, ring, clean, retained, damaged, shuttingDown>>

Prepare(ok) ==
    /\ phase = "prepare" /\ ~shuttingDown
    /\ ring' = IF ok THEN [ring EXCEPT ![cursor] = "prepared"] ELSE ring
    /\ phase' = IF ~ok THEN "reset" ELSE IF cursor = 3 THEN "ready" ELSE "prepare"
    /\ cursor' = IF ok THEN (cursor % 3) + 1 ELSE cursor
    /\ UNCHANGED <<slice, worker, deviceOpen, clean, retained, damaged, shuttingDown>>

Fill(ok) ==
    /\ phase = "ready" /\ ~shuttingDown
    /\ ring[cursor] \in {"prepared","done"}
    /\ damaged' = (damaged \/ ring[cursor] = "queued")
    /\ ring' = IF ok THEN [ring EXCEPT ![cursor] = "queued"] ELSE ring
    /\ phase' = IF ok THEN "ready" ELSE "reset"
    /\ cursor' = IF ok THEN (cursor % 3) + 1 ELSE cursor
    /\ UNCHANGED <<slice, worker, deviceOpen, clean, retained, shuttingDown>>

DriverDone(b) ==
    /\ deviceOpen /\ ring[b] = "queued" /\ ring' = [ring EXCEPT ![b] = "done"]
    /\ UNCHANGED <<slice, worker, deviceOpen, phase, cursor, clean, retained, damaged, shuttingDown>>

\* Idle timeout, StopAll and worker exit all drop WaveOut on its owner thread.
StopDevice ==
    /\ phase = "ready" /\ phase' = "reset"
    /\ UNCHANGED <<slice, worker, deviceOpen, ring, cursor, clean, retained, damaged, shuttingDown>>

RequestDrop ==
    /\ ~shuttingDown /\ shuttingDown' = TRUE
    /\ phase' = CASE phase \in {"idle","released"} -> "joined"
                  [] phase \in {"prepare","ready"} -> "reset" [] OTHER -> phase
    /\ UNCHANGED <<slice, worker, deviceOpen, ring, cursor, clean, retained, damaged>>

Reset(ok) ==
    /\ phase = "reset" /\ phase' = "unprepare" /\ cursor' = 1
    /\ ring' = [b \in Buffers |-> IF ok /\ ring[b] = "queued" THEN "done" ELSE ring[b]]
    /\ clean' = (clean /\ ok)
    /\ UNCHANGED <<slice, worker, deviceOpen, retained, damaged, shuttingDown>>

Unprepare(ok) ==
    /\ phase = "unprepare"
    /\ IF ring[cursor] = "free" THEN ok ELSE (ok => ring[cursor] # "queued")
    /\ ring' = IF ok THEN [ring EXCEPT ![cursor] = "free"] ELSE ring
    /\ clean' = (clean /\ ok)
    /\ phase' = IF cursor = 3 THEN "close" ELSE "unprepare"
    /\ cursor' = (cursor % 3) + 1
    /\ UNCHANGED <<slice, worker, deviceOpen, retained, damaged, shuttingDown>>

Close(ok) ==
    LET keepRing == \E b \in Buffers : ring[b] # "free" IN
    /\ phase = "close" /\ (ok => \A b \in Buffers : ring[b] # "queued")
    /\ deviceOpen' = ~ok /\ clean' = (clean /\ ok)
    /\ retained' = keepRing
    /\ damaged' = (damaged \/ (~retained' /\ \E b \in Buffers : ring[b] # "free"))
    /\ phase' = IF shuttingDown THEN "joined" ELSE "released"
    /\ UNCHANGED <<slice, worker, ring, cursor, shuttingDown>>

Reopenable ==
    /\ phase = "released" /\ ~retained /\ ~deviceOpen /\ phase' = "idle"
    /\ clean' = TRUE
    /\ UNCHANGED <<slice, worker, deviceOpen, ring, cursor, retained, damaged, shuttingDown>>

RingNext == (\E ok \in BOOLEAN : Open(ok) \/ Prepare(ok) \/ Fill(ok) \/ Reset(ok) \/ Unprepare(ok) \/ Close(ok))
            \/ (\E b \in Buffers : DriverDone(b)) \/ StopDevice \/ RequestDrop \/ Reopenable

Next == (IF slice = "mixer" THEN MixerNext ELSE RingNext) \/ UNCHANGED vars
Spec == Init /\ [][Next]_vars
===============================================================================
