-------------------------- MODULE DaemonLifecycle --------------------------
EXTENDS Naturals, FiniteSets

\* Two competing process incarnations for one runtime key, one client request.
\* The descriptor value denotes a complete (pid, port, token, fingerprint) tuple.
\* Disk renames and OS lock release on process death are atomic. A crash can
\* leave the previous descriptor on disk. Time is the watchdog's expiry event.
Processes == {"A", "B"}
VARIABLES phase, descriptor, client, peer, kind, fingerprintOK, tokenOK, pathsOK
VARIABLES diskRoot, cachedRoot, observed, raw, file
inputs == <<kind, fingerprintOK, tokenOK, pathsOK, raw>>
server == <<phase, descriptor>>
request == <<client, peer>>
vars == <<server, request, inputs, diskRoot, cachedRoot, observed, file>>

\* A single DBD/listfile replacement from generation 0 to 1; 2 means absent.
EmptyFile(g) == [generation |-> g, stamp |-> 2, parsed |-> 2, key |-> 2, value |-> 2]

Init ==
    /\ phase = [p \in Processes |-> "down"]
    /\ descriptor = "none" /\ client = "new" /\ peer = "none"
    /\ kind \in {"read", "write", "emulate"}
    /\ fingerprintOK \in BOOLEAN /\ tokenOK \in BOOLEAN /\ pathsOK \in BOOLEAN
    /\ diskRoot \in BOOLEAN /\ cachedRoot = [p \in Processes |-> "empty"]
    /\ observed = "none" /\ raw \in BOOLEAN
    /\ file = EmptyFile(0)

Owners == {p \in Processes : phase[p] # "down"}
Acquire(p) ==
    /\ phase[p] = "down" /\ Owners = {} /\ pathsOK
    /\ phase' = [phase EXCEPT ![p] = "locked"]
    /\ UNCHANGED <<descriptor, request, inputs>>

Stage(p) ==
    /\ phase[p] = "locked"
    /\ phase' = [phase EXCEPT ![p] = "staged"]
    /\ UNCHANGED <<descriptor, request, inputs>>

Publish(p) ==
    /\ phase[p] = "staged"
    /\ descriptor' = p
    /\ phase' = [phase EXCEPT ![p] = "idle"]
    /\ UNCHANGED <<request, inputs>>

\* Check the descriptor's fingerprint before sending. Detached cold starts
\* and failed connects take Local without submitting a request.
Connect(p) ==
    /\ client = "new" /\ descriptor = p /\ phase[p] = "idle"
    /\ raw \/ (pathsOK /\ fingerprintOK /\ kind = "read")
    /\ peer' = p /\ client' = "sent"
    /\ phase' = [phase EXCEPT ![p] = "busy"]
    /\ UNCHANGED <<descriptor, inputs>>

Dispatch ==
    /\ client = "sent" /\ tokenOK /\ kind = "read"
    /\ client' = "executing"
    /\ UNCHANGED <<server, peer, inputs>>

Finish(result) ==
    /\ client = "executing"
    /\ client' = result
    /\ phase' = [phase EXCEPT ![peer] = "idle"]
    /\ UNCHANGED <<descriptor, peer, inputs>>

Lost ==
    /\ client \in {"sent", "executing"}
    /\ client' = "uncertain"
    /\ phase' = [phase EXCEPT ![peer] = "idle"]
    /\ UNCHANGED <<descriptor, peer, inputs>>

Local ==
    /\ client \in {"new", "readonlyMiss"}
    /\ client' = "local" /\ UNCHANGED <<server, peer, inputs>>

Stop(p) ==
    /\ phase[p] \in {"idle"}
    /\ phase' = [phase EXCEPT ![p] = "down"]
    /\ descriptor' = IF descriptor = p THEN "none" ELSE descriptor
    /\ UNCHANGED <<request, inputs>>

Crash(p) ==
    /\ phase[p] # "down"
    /\ phase' = [phase EXCEPT ![p] = "down"]
    /\ client' = IF phase[p] = "busy" THEN "uncertain" ELSE client
    /\ UNCHANGED <<descriptor, peer, inputs>>

NextRequest ==
    /\ client \in {"local", "done", "uncertain", "readonlyMiss"}
    /\ client' = "new" /\ peer' = "none"
    /\ UNCHANGED <<server, inputs>>

Lifecycle == (\E p \in Processes : Acquire(p) \/ Stage(p) \/ Publish(p)
             \/ Connect(p) \/ Stop(p) \/ Crash(p))
        \/ Dispatch \/ Finish("done") \/ Finish("readonlyMiss") \/ Lost \/ Local \/ NextRequest

\* One auto-discovered root. A positive entry checks .build.info again.
\* A miss leaves no entry, so the next lookup checks the filesystem again.
Discover ==
    /\ client = "executing"
    /\ observed' = IF cachedRoot[peer] # "missing" /\ diskRoot THEN "found" ELSE "absent"
    /\ cachedRoot' = [cachedRoot EXCEPT ![peer] = IF diskRoot THEN "found" ELSE "empty"]
    /\ UNCHANGED <<server, request, inputs, diskRoot>>

FileStep ==
    \/ (file.generation = 0 /\ file' = [file EXCEPT !.generation = 1])
    \/ (client = "executing" /\ file.stamp = 2 /\ file.key # file.generation
          /\ file' = [file EXCEPT !.stamp = file.generation])
    \/ (client = "executing" /\ file.stamp # 2 /\ file.parsed = 2
          /\ file' = [file EXCEPT !.parsed = file.generation])
    \/ (client = "executing" /\ file.parsed # 2 /\ file.stamp = file.generation
          /\ file' = [file EXCEPT !.key = file.stamp, !.value = file.parsed, !.stamp = 2, !.parsed = 2])

Next == (Lifecycle /\ UNCHANGED diskRoot /\ observed' = "none"
          /\ file' = (IF Owners = {} \/ (\E p \in Owners : phase'[p] = "down")
                     THEN EmptyFile(file.generation)
                     ELSE IF client' # "executing" THEN [file EXCEPT !.stamp = 2, !.parsed = 2] ELSE file)
          /\ cachedRoot' = [p \in Processes |-> IF phase'[p] = "down" THEN "empty" ELSE cachedRoot[p]])
        \/ (Discover /\ UNCHANGED file)
        \/ (diskRoot' = ~diskRoot /\ observed' = "none" /\ UNCHANGED <<server, request, inputs, cachedRoot, file>>)
        \/ (FileStep /\ UNCHANGED <<server, request, inputs, cachedRoot, observed, diskRoot>>)
Spec == Init /\ [][Next]_vars

SingleLockOwner == Cardinality(Owners) <= 1
AtomicPublication == \A p \in Processes : phase[p] \in {"idle", "busy"} => descriptor = p
SafeRuntimePath == ~pathsOK => Owners = {}
VerifiedDescriptor == client \in {"sent", "executing"} /\ ~raw => fingerprintOK
AuthenticatedExecution == client = "executing" => tokenOK
ReadOnlyRouting == client = "executing" \/ (client = "sent" /\ ~raw) => kind = "read"
DrainAccepted == client \in {"sent", "executing"} => phase[peer] = "busy"
DiscoveryMatchesDisk == observed = "none" \/ (observed = "found") = diskRoot
CachedBytesMatchStamp == file.key = file.value
NoUncertainRetry == [][client = "uncertain" => client' # "local"]_vars
=============================================================================
