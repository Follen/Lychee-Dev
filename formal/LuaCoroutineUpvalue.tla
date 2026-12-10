------------------------- MODULE LuaCoroutineUpvalue ------------------------
EXTENDS Naturals, Sequences, FiniteSets
Threads == {1,2}
Frames == {1,2} \* outer activation and a protected inner activation
Values == {0,1}
VARIABLES chain, terminated, status, depth, stack, cell, open, expected
vars == <<chain, terminated, status, depth, stack, cell, open, expected>>
Active == IF chain = <<>> THEN 0 ELSE chain[Len(chain)]
Owners == {chain[i] : i \in 1..Len(chain)}
Slots == (Threads \X Frames) \cup {<<1,3>>} \* one xpcall handler on thread 1
LiveSlots(t) == IF depth[t] = 3 THEN {<<t,1>>,<<t,3>>} ELSE {<<t,i>> : i \in 1..depth[t]}
Observed(k) == IF k \in open THEN stack[k] ELSE cell[k]

Init ==
    /\ terminated = {} /\ chain = <<>> /\ status = [t \in Threads |-> "initial"]
    /\ depth = [t \in Threads |-> 1]
    /\ stack = [k \in Slots |-> 0] /\ cell = stack /\ expected = stack /\ open = {}

\* The swap implementation parks the current stack and reopens the
\* destination's captures from their cells, including external writes.
Switch(fromSlots, toSlots) ==
    /\ cell' = [k \in Slots |-> IF k \in fromSlots THEN stack[k] ELSE cell[k]]
    /\ stack' = [k \in Slots |-> IF k \in toSlots THEN cell[k] ELSE stack[k]]
    /\ open' = toSlots

Resume(t) ==
    /\ status[t] \in {"initial","suspended"} /\ chain' = Append(chain,t)
    /\ status' = [i \in Threads |-> CASE i = t -> "running"
                         [] i = Active -> "normal" [] OTHER -> status[i]]
    /\ Switch(open, LiveSlots(t))
    /\ UNCHANGED <<terminated,depth,expected>>

Leave(outcome) ==
    /\ chain # <<>> /\ chain' = SubSeq(chain,1,Len(chain)-1)
    /\ LET parent == IF Len(chain) > 1 THEN chain[Len(chain)-1] ELSE 0
       IN /\ status' = [i \in Threads |-> CASE i = Active -> outcome
                       [] i = parent -> "running" [] OTHER -> status[i]]
          /\ Switch(open, IF parent = 0 THEN {} ELSE LiveSlots(parent))
    /\ terminated' = IF outcome = "dead" THEN terminated \cup {Active} ELSE terminated
    /\ UNCHANGED <<depth,expected>>

\* Each active activation has one captured local. A protected return or
\* caught error closes only the inner frame before its slot can be reused.
EnterProtected(v) ==
    /\ chain # <<>> /\ depth[Active] = 1
    /\ LET k == <<Active,2>> IN
       /\ stack' = [stack EXCEPT ![k] = v] /\ expected' = [expected EXCEPT ![k] = v]
       /\ open' = open \cup {k}
    /\ depth' = [depth EXCEPT ![Active] = 2]
    /\ UNCHANGED <<chain,terminated,status,cell>>

\* xpcall closes the failed frame before invoking the handler above it.
\* The handler can return or fail; both leave the failed capture intact.
CatchWithHandler(v) ==
    /\ Active = 1 /\ depth[1] = 2
    /\ cell' = [cell EXCEPT ![<<1,2>>] = stack[<<1,2>>]]
    /\ stack' = [stack EXCEPT ![<<1,3>>] = v]
    /\ expected' = [expected EXCEPT ![<<1,3>>] = v]
    /\ open' = (open \ {<<1,2>>}) \cup {<<1,3>>}
    /\ depth' = [depth EXCEPT ![1] = 3]
    /\ UNCHANGED <<chain,terminated,status>>

Unwind ==
    /\ chain # <<>> /\ depth[Active] \in {2,3}
    /\ LET k == <<Active,depth[Active]>> IN
       /\ cell' = [cell EXCEPT ![k] = stack[k]] /\ open' = open \ {k}
       /\ stack' = [stack EXCEPT ![k] = 1 - @]
    /\ depth' = [depth EXCEPT ![Active] = 1]
    /\ UNCHANGED <<chain,terminated,status,expected>>

Write(k,v) ==
    /\ status[k[1]] # "initial"
    /\ stack' = IF k \in open THEN [stack EXCEPT ![k] = v] ELSE stack
    /\ cell' = IF k \in open THEN cell ELSE [cell EXCEPT ![k] = v]
    /\ expected' = [expected EXCEPT ![k] = v]
    /\ UNCHANGED <<chain,terminated,status,depth,open>>

Next == (\E t \in Threads : Resume(t))
        \/ (chain # <<>> /\ (Leave("dead") \/ (depth[Active] = 1 /\ Leave("suspended"))))
        \/ Unwind \/ (\E v \in Values : EnterProtected(v) \/ CatchWithHandler(v) \/ (\E k \in Slots : Write(k,v)))
        \/ UNCHANGED vars
Spec == Init /\ [][Next]_vars
Lifecycle == /\ Cardinality(Owners) = Len(chain)
             /\ \A t \in Threads : (status[t] = "running" <=> t = Active)
                       /\ (status[t] = "normal" <=> t \in Owners \ {Active})
DeadIsTerminal == \A t \in terminated : status[t] = "dead"
OpenSlotsOwned == open = (IF chain = <<>> THEN {} ELSE LiveSlots(Active))
CaptureCoherence == \A k \in Slots : Observed(k) = expected[k]
=============================================================================
