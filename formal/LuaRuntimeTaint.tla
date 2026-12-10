-------------------------- MODULE LuaRuntimeTaint --------------------------
EXTENDS Naturals, Sequences
CONSTANT MaxDepth
Clean == "clean"
Tags == {Clean,"addon","forced"}
Last(s) == s[Len(s)]
Prefix(s) == SubSeq(s,1,Len(s)-1)
ReplaceTop(s,v) == Append(Prefix(s),v)
TopOrigin(s) == IF \E i \in 1..Len(s) : s[i] # Clean
                THEN s[CHOOSE i \in 1..Len(s) : s[i] # Clean /\
                       \A j \in (i+1)..Len(s) : s[j] = Clean] ELSE Clean

\* frames models per-CallInfo taint. path is the independent visible origin
\* at each call boundary. Revocation is a separate permission on the frame.
VARIABLES frames, saved, path, revoked, slot, stamp, wrote, readOK
VARIABLES expectedStamp, registration, hookDepth, original, returnedOriginal
hook == <<registration,hookDepth,original,returnedOriginal>>
vars == <<frames,saved,path,revoked,slot,stamp,expectedStamp,wrote,readOK,hook>>
Init ==
    /\ frames = <<Clean>> /\ saved = <<>> /\ path = <<Clean>>
    /\ revoked = <<FALSE>> /\ slot = Clean /\ stamp \in {Clean,"addon"}
    /\ expectedStamp = stamp
    /\ wrote = TRUE /\ readOK = TRUE
    /\ registration = "unset" /\ hookDepth = 0 /\ original = FALSE /\ returnedOriginal = TRUE

\* A secure call saves and clears its ancestors but uses the callee stamp.
\* A post-hook is a regular call bearing its registration/closure origin.
Call(isolate,label,contractLabel) ==
    /\ Len(frames) < MaxDepth
    /\ LET caller == IF isolate THEN [i \in 1..Len(frames) |-> Clean] ELSE frames
       IN frames' = Append(caller,label)
    /\ saved' = Append(saved,IF isolate THEN frames ELSE <<>>)
    /\ path' = Append(path,IF contractLabel # Clean \/ isolate THEN contractLabel ELSE Last(path))
    /\ revoked' = Append(revoked,FALSE)
    /\ UNCHANGED <<slot,stamp,expectedStamp,wrote,readOK>>

\* A protected error and a successful return restore the same caller chain.
Return ==
    /\ saved # <<>>
    /\ frames' = IF Last(saved) = <<>> THEN Prefix(frames) ELSE Last(saved)
    /\ saved' = Prefix(saved) /\ path' = Prefix(path) /\ revoked' = Prefix(revoked)
    /\ UNCHANGED <<slot,stamp,expectedStamp,wrote,readOK>>

Force ==
    /\ frames' = IF TopOrigin(frames) = Clean THEN ReplaceTop(frames,"forced") ELSE frames
    /\ path' = IF Last(path) = Clean THEN ReplaceTop(path,"forced") ELSE path
    /\ UNCHANGED <<saved,revoked,slot,stamp,expectedStamp,wrote,readOK>>

WriteSlot ==
    LET writer == TopOrigin(frames) IN
    /\ slot' = IF writer = Clean THEN slot ELSE writer
    /\ wrote' = (slot' = IF Last(path) = Clean THEN slot ELSE Last(path))
    /\ UNCHANGED <<frames,path,saved,revoked,stamp,expectedStamp,readOK>>

ReadSlot ==
    /\ frames' = IF Last(frames) = Clean THEN ReplaceTop(frames,slot) ELSE frames
    /\ path' = IF Last(frames) = Clean /\ slot # Clean THEN ReplaceTop(path,slot) ELSE path
    /\ UNCHANGED <<saved,revoked,slot,stamp,expectedStamp,wrote,readOK>>

CreateClosure ==
    /\ stamp' = TopOrigin(frames) /\ expectedStamp' = Last(path)
    /\ UNCHANGED <<frames,path,saved,revoked,slot,wrote,readOK>>

Revoke ==
    /\ revoked' = ReplaceTop(revoked,TRUE)
    /\ UNCHANGED <<frames,path,saved,slot,stamp,expectedStamp,wrote,readOK>>

Access ==
    LET clean == TopOrigin(frames) = Clean
        denied == \E i \in 1..Len(revoked) : revoked[i]
        allowed == clean /\ ~denied
    IN /\ readOK' = (allowed = (Last(path) = Clean /\ ~denied))
       /\ UNCHANGED <<frames,path,saved,revoked,slot,stamp,expectedStamp,wrote>>

RegisterHook ==
    /\ registration' = TopOrigin(frames)
    /\ UNCHANGED <<frames,saved,path,revoked,slot,stamp,expectedStamp,wrote,readOK,hookDepth,original,returnedOriginal>>

\* Invoke only after a successful original call. A bool stands for its
\* complete result tuple, which remains rooted while the hook runs.
EnterHook(result) ==
    /\ hookDepth = 0 /\ registration # "unset"
    /\ Call(FALSE, IF stamp # Clean THEN stamp ELSE registration,
                  IF expectedStamp # Clean THEN expectedStamp ELSE registration)
    /\ hookDepth' = Len(frames) + 1 /\ original' = result
    /\ UNCHANGED <<registration,returnedOriginal>>

FinishHook(hookResult) ==
    /\ hookDepth = Len(frames) /\ Return
    /\ LET stackResults == <<original,hookResult>>
           delivered == Head(stackResults)
       IN returnedOriginal' = (delivered = original)
    /\ hookDepth' = 0 /\ UNCHANGED <<registration,original>>

Next == (( (\E isolate \in BOOLEAN : Call(isolate,Clean,Clean) \/ Call(isolate,stamp,expectedStamp))
           \/ (hookDepth # Len(frames) /\ Return) \/ Force \/ WriteSlot \/ ReadSlot
           \/ CreateClosure \/ Revoke \/ Access) /\ UNCHANGED hook)
        \/ RegisterHook \/ (\E result \in BOOLEAN : EnterHook(result) \/ FinishHook(result))
Spec == Init /\ [][Next]_vars
VisibleOrigin == TopOrigin(frames) = Last(path)
SlotUsesVisibleOrigin == wrote
AccessHonorsRevocation == readOK
HookPreservesOriginalResults == returnedOriginal
=============================================================================
