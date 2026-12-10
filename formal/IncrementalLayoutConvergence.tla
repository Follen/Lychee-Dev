------------------- MODULE IncrementalLayoutConvergence -------------------
EXTENDS Naturals, FiniteSets

\* Split independent projections: frame allocation and geometry after allocation.
\* ID 1 is UIParent. 2 is its child. 3 stretches to its parent or an anchor.
Ids == 1..3
Dense == {1, 2}
Sparse == Ids \ Dense
Rect(x, w) == [x |-> x, w |-> w]
Zero == Rect(0, 0)
Rects == [x : 0..1, w : 0..3]
Modes == {"parent", "anchor", "cycle"}

VARIABLES slice, lastId, slots, overflow, born, retired, aliasAssigned,
          viewport, offset, target, parent3, shown, dirty, allCleared, rect, finished,
          exhausted, reported, measured, queued, owed, extraCallback
arena == <<lastId, slots, overflow, born, retired, aliasAssigned>>
geometry == <<viewport, offset, target, parent3, shown, dirty, allCleared, rect, finished,
              exhausted, reported, measured, queued, owed, extraCallback>>
vars == <<slice, arena, geometry>>

Init ==
    /\ slice \in {"arena", "layout"}
    /\ lastId = 0 /\ slots = {} /\ overflow = {} /\ born = {} /\ retired = {} /\ aliasAssigned = FALSE
    /\ viewport = 2 /\ offset = 0 /\ parent3 = 1 /\ target = "anchor" /\ shown = TRUE
    /\ dirty = {1} /\ allCleared = TRUE /\ rect = [i \in Ids |-> Zero]
    /\ finished = FALSE /\ exhausted = FALSE
    /\ reported = [i \in Ids |-> 0] /\ measured = reported
    /\ queued = {} /\ owed = {} /\ extraCallback = FALSE

TypeOK ==
    /\ slice \in {"arena","layout"} /\ lastId \in 0..3
    /\ slots \subseteq Ids /\ overflow \subseteq Ids /\ born \subseteq Ids /\ retired \subseteq Ids /\ aliasAssigned \in BOOLEAN
    /\ viewport \in {2,3} /\ offset \in 0..1 /\ parent3 \in {1,2} /\ target \in Modes /\ shown \in BOOLEAN
    /\ dirty \subseteq Ids /\ allCleared \in BOOLEAN /\ rect \in [Ids -> Rects]
    /\ finished \in BOOLEAN /\ exhausted \in BOOLEAN
    /\ reported \in [Ids -> 0..3] /\ measured \in [Ids -> 0..3]
    /\ queued \subseteq Ids /\ owed \subseteq Ids /\ extraCallback \in BOOLEAN

SlotNeverAliased ==
    /\ ~aliasAssigned
    /\ slots \subseteq Dense /\ overflow \subseteq Sparse
    /\ born = 1..lastId /\ (slots \cup overflow) = born \ retired
    /\ retired \subseteq born
Register ==
    LET id == lastId + 1 IN
    /\ lastId < 3 /\ aliasAssigned' = (id \in born)
    /\ lastId' = id /\ born' = born \cup {id}
    /\ slots' = IF id \in Dense THEN slots \cup {id} ELSE slots
    /\ overflow' = IF id \in Sparse THEN overflow \cup {id} ELSE overflow
    /\ UNCHANGED <<slice, retired, geometry>>

\* Registry has no public single-widget deletion today. A hole is an additional
\* allocator stress case: stale handles must remain invalid for its lifetime.
Retire(i) ==
    /\ i \in slots \cup overflow
    /\ slots' = slots \ {i} /\ overflow' = overflow \ {i}
    /\ UNCHANGED aliasAssigned
    /\ retired' = retired \cup {i} /\ UNCHANGED <<slice, lastId, born, geometry>>

Visible == IF shown THEN Ids ELSE {1, 2}
ParentKids(i) == (IF i = 1 THEN {2} ELSE {}) \cup (IF i = parent3 THEN {3} ELSE {})
AnchorKids(i) == (IF i = 2 /\ target # "parent" THEN {3} ELSE {})
                 \cup (IF i = 3 /\ target = "cycle" THEN {2} ELSE {})
Children(front) == UNION {ParentKids(i) \cup AnchorKids(i) : i \in front}
Walk(front) == front \cup Children(front)
\* A simple path in this three-node graph has at most two edges.
Work == IF allCleared THEN Visible ELSE Walk(Walk(dirty)) \cap Visible

\* Independent closed-form oracle for the three supported constraint graphs.
Expected(i) ==
    CASE i = 1 -> Rect(0, viewport)
      [] target = "cycle" -> Zero
      [] i = 3 /\ target = "parent" /\ parent3 = 1 -> Rect(0, viewport)
      [] OTHER -> Rect(offset, viewport - offset)

\* A recursive lookup reads its zero sentinel on re-entry. The explicit fuel
\* records an error if another expansion is needed beyond the node count.
Answer(r, over) == [r |-> r, over |-> over]
RECURSIVE Compute(_, _, _)
Compute(i, visiting, fuel) ==
    IF i \in visiting THEN Answer(Zero, FALSE)
    ELSE IF fuel = 0 THEN Answer(Zero, TRUE)
    ELSE IF i = 1 THEN Answer(Rect(0,viewport), FALSE)
    ELSE LET dep == IF i = 2 THEN (IF target = "cycle" THEN 3 ELSE 1)
                    ELSE (IF target = "parent" THEN parent3 ELSE 2)
             base == Compute(dep, visiting \cup {i}, fuel - 1)
             dx == IF i = 2 /\ target # "cycle" THEN offset ELSE 0
         IN Answer(Rect(base.r.x + dx, base.r.w - dx), base.over)

ResolveLayout ==
    LET result == [i \in Work |-> Compute(i, {}, Cardinality(Ids))]
        nextRect == [i \in Ids |-> IF i \in Work THEN result[i].r ELSE rect[i]]
        changed == {i \in Work : nextRect[i].w # reported[i]}
        actual == {i \in Work : nextRect[i].w # measured[i]}
    IN /\ rect' = nextRect /\ exhausted' = \E i \in Work : result[i].over
       /\ reported' = [i \in Ids |-> IF i \in changed THEN nextRect[i].w ELSE reported[i]]
       /\ measured' = [i \in Ids |-> IF i \in Work THEN nextRect[i].w ELSE measured[i]]
       /\ queued' = queued \cup changed /\ owed' = owed \cup actual
       /\ dirty' = {} /\ allCleared' = FALSE /\ finished' = TRUE
       /\ UNCHANGED <<slice, arena, viewport, offset, target, parent3, shown, extraCallback>>

Resize ==
    /\ viewport' = 5 - viewport /\ allCleared' = TRUE /\ dirty' = {1}
    /\ rect' = [i \in Ids |-> Zero] /\ finished' = FALSE
    /\ UNCHANGED <<slice, arena, offset, target, parent3, shown, exhausted, reported, measured,
                   queued, owed, extraCallback>>

EditGeometry ==
    /\ \/ /\ offset' = 1 - offset /\ dirty' = dirty \cup {2} /\ UNCHANGED <<target, parent3, shown>>
       \/ /\ target' \in Modes \ {target} /\ dirty' = dirty \cup {2,3} /\ UNCHANGED <<offset, parent3, shown>>
       \/ /\ shown' = ~shown /\ dirty' = dirty \cup {3} /\ UNCHANGED <<offset, target, parent3>>
       \/ /\ parent3' = 3 - parent3 /\ dirty' = dirty \cup {3} /\ UNCHANGED <<offset, target, shown>>
    /\ finished' = FALSE
    /\ UNCHANGED <<slice, arena, viewport, allCleared, rect, exhausted, reported,
                   measured, queued, owed, extraCallback>>

Fire(i) ==
    /\ i \in queued /\ queued' = queued \ {i} /\ owed' = owed \ {i}
    /\ extraCallback' = (i \notin owed)
    /\ UNCHANGED <<slice, arena, viewport, offset, target, parent3, shown, dirty, allCleared,
                   rect, finished, exhausted, reported, measured>>

NoStaleVisibleRect == finished => \A i \in Visible : rect[i] = Expected(i)
CycleAlwaysTerminates == ~exhausted
SizeChangeFiresOncePerChange == ~extraCallback

Next == IF slice = "arena" THEN Register \/ (\E i \in Ids : Retire(i)) \/ UNCHANGED vars
        ELSE ResolveLayout \/ Resize \/ EditGeometry \/ (\E i \in Ids : Fire(i))
Spec == Init /\ [][Next]_vars
=============================================================================
