------------------------ MODULE EmulateEventLockdown ------------------------
EXTENDS Naturals, Sequences

\* A dispatches to frame 1 and optionally frame 2. Frame 1 fires B inside
\* its OnEvent main script. B's handler edits frame 2's registration,
\* script binding and visibility before A reaches its second candidate.
\* Clearing the binding represents a retired handler. The Rust widget arena
\* has no per-frame destruction operation. Hiding a frame keeps its OnEvent.
\* HookScript copies the list. Rebinding during the main script affects
\* later invocations. Writes run in an ordinary tainted addon without a private delegate capability.
Ops == {"geometry","attribute","visibility","drag","release"}
VARIABLES pc, original, registered, bound, shown, stack, hooks, trace,
          protected, forbidden, combat, op, value, dragging
vars == <<pc, original, registered, bound, shown, stack, hooks, trace,
          protected, forbidden, combat, op, value, dragging>>
Init ==
    /\ pc = "start" /\ original \in BOOLEAN /\ registered = original
    /\ bound = TRUE /\ shown = TRUE /\ stack = <<>> /\ hooks = <<"hook">> /\ trace = <<>>
    /\ protected \in BOOLEAN /\ forbidden = FALSE /\ combat = FALSE /\ op \in Ops /\ value = FALSE
    /\ dragging = (op \in {"drag","release"})

Call(evt, tail, chain) == [event |-> evt, tail |-> tail, chain |-> chain]
Top == stack[Len(stack)]
BeginA ==
    /\ pc = "start" /\ pc' = "main"
    /\ stack' = <<Call("A", registered, hooks)>>
    /\ UNCHANGED <<original, registered, bound, shown, hooks, trace, protected, forbidden, combat, op, value, dragging>>
Main ==
    /\ pc = "main" /\ pc' = "inner"
    /\ trace' = Append(trace,"A.main") /\ hooks' = Append(hooks,"late")
    /\ stack' = Append(stack, Call("B", FALSE, <<>>))
    /\ UNCHANGED <<original, registered, bound, shown, protected, forbidden, combat, op, value, dragging>>
Inner ==
    /\ pc = "inner" /\ Top.event = "B" /\ pc' = "write"
    /\ trace' = Append(trace,"B.main")
    /\ registered' \in BOOLEAN /\ bound' \in BOOLEAN /\ shown' \in BOOLEAN
    /\ combat' \in BOOLEAN /\ forbidden' \in BOOLEAN
    /\ UNCHANGED <<original, stack, hooks, protected, op, value, dragging>>
Write ==
    LET allowed == ~forbidden /\ ~(protected /\ combat)
    IN  /\ pc = "write" /\ pc' = "resume"
        /\ value' = (allowed /\ op # "release")
        /\ dragging' = (dragging /\ allowed /\ op # "release")
        /\ stack' = SubSeq(stack,1,Len(stack)-1)
        /\ UNCHANGED <<original, registered, bound, shown, hooks, trace, protected, forbidden, combat, op>>
Resume ==
    /\ pc = "resume" /\ Top.event = "A" /\ pc' = "hooks"
    /\ trace' = Append(trace,"A.resume")
    /\ UNCHANGED <<original, registered, bound, shown, stack, hooks, protected, forbidden, combat, op, value, dragging>>
RunHooks ==
    /\ pc = "hooks" /\ pc' = "tail"
    /\ trace' = trace \o Top.chain
    /\ UNCHANGED <<original, registered, bound, shown, stack, hooks, protected, forbidden, combat, op, value, dragging>>
VisitTail ==
    LET eligible == registered /\ bound
        deliver == Top.tail /\ eligible
    IN  /\ pc = "tail" /\ pc' = "done"
        /\ trace' = IF deliver THEN Append(trace,"A.tail") ELSE trace
        /\ stack' = <<>>
        /\ UNCHANGED <<original, registered, bound, shown, hooks, protected, forbidden, combat, op, value, dragging>>
Next == BeginA \/ Main \/ Inner \/ Write \/ Resume \/ RunHooks \/ VisitTail
        \/ (pc = "done" /\ UNCHANGED vars)
Spec == Init /\ [][Next]_vars

TypeOK ==
    /\ pc \in {"start","main","inner","write","resume","hooks","tail","done"}
    /\ {original, registered, bound, shown, protected, forbidden, combat, value, dragging} \subseteq BOOLEAN
    /\ op \in Ops /\ Len(stack) <= 2 /\ Len(trace) <= 6 /\ Len(hooks) <= 2
    /\ \A i \in 1..Len(stack) : stack[i].event \in {"A","B"} /\ stack[i].tail \in BOOLEAN
    /\ \A i \in 1..Len(trace) : trace[i] \in {"A.main","B.main","A.resume","hook","late","A.tail"}
StackRestored == CASE pc \in {"start","done"} -> Len(stack)=0
                     [] pc \in {"inner","write"} -> Len(stack)=2 /\ Top.event="B"
                     [] OTHER -> Len(stack)=1 /\ Top.event="A"
Prefix == <<"A.main","B.main","A.resume","hook">>
NestedHookOrder == pc \in {"tail","done"} => SubSeq(trace,1,4) = Prefix
HookSnapshot == \A i \in 1..Len(trace) : trace[i] # "late"
TailMatchesLiveBinding == pc = "done" =>
    trace = (IF original /\ registered /\ bound THEN Append(Prefix,"A.tail") ELSE Prefix)
Acted == pc \in {"resume","hooks","tail","done"}
Blocked == forbidden \/ (protected /\ combat)
ProtectedWriteDenied == Acted /\ Blocked => ~value
AllowedWriteWorks == Acted /\ ~Blocked => value = (op # "release")
NoStaleDrag == Acted => dragging = (op = "drag" /\ ~Blocked)
=============================================================================
