--------------------------- MODULE LuaGcTriColor ---------------------------
EXTENDS Naturals, FiniteSets
\* One rooted table, one rooted upvalue and one optional userdata finalizer.
\* Each can point to the same leaf. Weak mode applies only to the table.
\* The atomic action drains outstanding work before exposing the sweep set.
Parents == {"table", "upvalue"}
Objects == Parents \cup {"leaf", "userdata"}
VARIABLES phase, live, edge, weak, scannedWeak, stack, published, gray, again, black,
          garbage, pending, finalized, calls
vars == <<phase, live, edge, weak, scannedWeak, stack, published, gray, again, black,
          garbage, pending, finalized, calls>>
Bits == BOOLEAN
Children(p) == IF edge[p] /\ (p # "table" \/ ~weak) THEN {"leaf"} ELSE {}
Refs(ps) == UNION {Children(p) : p \in ps}
StackRefs == IF stack THEN {"leaf"} ELSE {}
PublishedRefs == IF published THEN {"userdata"} ELSE {}
Init ==
    /\ phase = "pause" /\ live = Objects /\ edge \in [Objects \ {"leaf"} -> Bits]
    /\ published = FALSE /\ weak \in Bits /\ stack \in Bits /\ scannedWeak = FALSE
    /\ gray = {} /\ again = {} /\ black = {} /\ garbage = {} /\ pending = FALSE
    /\ finalized = FALSE /\ calls = 0

Begin ==
    /\ phase = "pause" /\ phase' = "mark" /\ gray' = Parents \cup StackRefs \cup PublishedRefs
    /\ again' = {} /\ black' = {} /\ scannedWeak' = FALSE
    /\ UNCHANGED <<live, edge, weak, stack, published, garbage, pending, finalized, calls>>

Trace(p) ==
    /\ phase = "mark" /\ p \in gray
    /\ LET kids == IF p = "leaf" THEN {} ELSE Children(p) IN
       /\ gray' = (gray \ {p}) \cup (kids \ black)
       /\ black' = black \cup {p} /\ UNCHANGED again
    /\ scannedWeak' = (scannedWeak \/ (p = "table" /\ weak))
    /\ UNCHANGED <<phase, live, edge, weak, stack, published, garbage, pending, finalized, calls>>

\* A write supplies a live or newly allocated child. A mutable borrow
\* requeues a black parent; a forward barrier would also be sufficient.
Write(p,b) ==
    /\ p \in Parents /\ (b => "leaf" \notin garbage)
    /\ edge' = [edge EXCEPT ![p] = b]
    /\ live' = IF b THEN live \cup {"leaf"} ELSE live
    /\ LET dirty == IF phase = "mark" /\ p \in black THEN {p} ELSE {} IN
       /\ again' = again \cup dirty /\ black' = black \ dirty /\ UNCHANGED gray
    /\ UNCHANGED <<phase, weak, scannedWeak, stack, published, garbage, pending, finalized, calls>>

SetStack(b) ==
    /\ (b => "leaf" \notin garbage) /\ stack' = b
    /\ live' = IF b THEN live \cup {"leaf"} ELSE live
    /\ UNCHANGED <<phase, edge, weak, scannedWeak, published, gray, again, black, garbage, pending, finalized, calls>>

SetWeak(b) ==
    /\ weak' = b
    /\ UNCHANGED <<phase, live, edge, scannedWeak, stack, published, gray, again, black, garbage, pending, finalized, calls>>

Atomic ==
    /\ phase = "mark" /\ gray = {}
    /\ LET queue == "userdata" \in live /\ "userdata" \notin black /\ ~finalized /\ ~pending
           keepFinal == IF queue THEN {"userdata"} \cup Children("userdata") ELSE {}
           rescan == IF scannedWeak THEN Children("table") ELSE {}
           marked == black \cup again \cup Refs(again) \cup StackRefs \cup rescan \cup keepFinal
       IN /\ garbage' = live \ marked
          /\ edge' = [edge EXCEPT !["table"] = @ /\ ~(weak /\ "leaf" \in garbage')]
          /\ pending' = queue /\ finalized' = (finalized \/ queue)
    /\ phase' = "sweep"
    /\ UNCHANGED <<live, weak, scannedWeak, stack, published, gray, again, black, calls>>

Sweep ==
    /\ phase = "sweep" /\ live' = live \ garbage /\ garbage' = {}
    /\ phase' = "finalize"
    /\ UNCHANGED <<edge, weak, scannedWeak, stack, published, gray, again, black, pending, finalized, calls>>

\* A finalizer can publish the userdata as a root or leave it unreachable.
\* One userdata identity is allocated per run, so its callback runs once.
Finish(resurrect) ==
    /\ phase = "finalize" /\ phase' = "pause"
    /\ calls' = IF pending THEN calls + 1 ELSE calls
    /\ published' = IF pending THEN resurrect ELSE published
    /\ UNCHANGED stack
    /\ pending' = FALSE
    /\ UNCHANGED <<live, edge, weak, scannedWeak, gray, again, black, garbage, finalized>>

Next == Begin \/ (\E p \in gray : Trace(p)) \/ Atomic \/ Sweep
        \/ (\E b \in Bits : SetStack(b) \/ SetWeak(b) \/ Finish(b)
                            \/ (\E p \in Parents : Write(p,b)))
Spec == Init /\ [][Next]_vars
Safe == live \ garbage
StrongEdgesSurvive == phase \in {"sweep","finalize"} => Refs(Parents \cup PublishedRefs) \subseteq Safe
StackSurvives == StackRefs \cup PublishedRefs \subseteq Safe
WeakEntriesAreLive == phase \in {"sweep","finalize"} /\ weak /\ edge["table"] => "leaf" \in Safe
FinalizerClosureSurvives == pending => {"userdata"} \cup Children("userdata") \subseteq Safe
FinalizedOnce == calls <= 1 /\ (calls = 1 => ~pending)
=============================================================================
