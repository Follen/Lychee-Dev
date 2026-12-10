-------------------------- MODULE CascBlteIntegrity --------------------------
EXTENDS Naturals, Sequences

\* Local::read_local and the CLI's SharedStorage select the source before
\* Data::content/db2 decodes it. For one requested encoding, only absent or
\* sparse local data opens the CDN route. Each route checks the full EKey.
\* An absent optional frame digest still permits complete content-key reads.
\* Checksum values are abstract comparisons, not a collision-resistance proof.
CONSTANTS MaxBytes, MaxDepth
Local == {"present", "absent", "sparse", "sparseUnchecked", "corrupt"}
Kinds == {"checked", "unchecked", "missingKey", "uncheckedKey", "badDigest",
          "sparse", "incompleteStream"}
MissingKey(k) == k \in {"missingKey", "uncheckedKey"}
HasDigest(k) == k \notin {"unchecked", "uncheckedKey"}

VARIABLES phase, local, source, ekey, available, inputs, parts, contentOK, sizeOK, window
casc == <<phase, local, source, ekey, available, inputs, parts, contentOK, sizeOK>>
vars == <<casc, window>>
CascInit ==
    /\ phase = "route" /\ local \in Local /\ source = "none"
    /\ ekey \in BOOLEAN /\ available \in BOOLEAN
    /\ inputs = <<>> /\ parts = <<>> /\ contentOK \in BOOLEAN /\ sizeOK \in BOOLEAN
    /\ window = [digest |-> FALSE, identity |-> FALSE, chain |-> FALSE, pages |-> 1,
                 hasNext |-> FALSE, fresh |-> FALSE, offline |-> FALSE]

\* wago::window::lookup_with_base_url is a separate provider. For a request
\* for two pages, an earlier terminal page is also a complete window.
\* chain abstracts Page::validate and check_sequence across the stored pages.
Windows == [digest: BOOLEAN, identity: BOOLEAN, chain: BOOLEAN, pages: 1..2,
            hasNext: BOOLEAN, fresh: BOOLEAN, offline: BOOLEAN]
WindowInit ==
    /\ phase = "cache" /\ window \in Windows /\ local = "present" /\ source = "none"
    /\ ekey = FALSE /\ available = FALSE /\ inputs = <<>> /\ parts = <<>>
    /\ contentOK = FALSE /\ sizeOK = FALSE
Init == CascInit \/ WindowInit

NeedsRemote == local \in {"absent", "sparse", "sparseUnchecked"}
Route ==
    /\ phase = "route"
    /\ source' = IF NeedsRemote THEN "cdn" ELSE "local"
    /\ phase' = IF local = "corrupt" THEN "reject" ELSE "open"
    /\ UNCHANGED <<local, ekey, available, inputs, parts, contentOK, sizeOK>>

Open ==
    /\ phase = "open"
    /\ phase' = IF ekey THEN "chunk" ELSE "reject"
    /\ UNCHANGED <<local, source, ekey, available, inputs, parts, contentOK, sizeOK>>

EndOffset == IF Len(parts) = 0 THEN 0 ELSE parts[Len(parts)].end
Chunk(k, n, d) ==
    LET intact == k \notin {"badDigest", "sparse", "incompleteStream"}
        fits == EndOffset + n <= MaxBytes
        shallow == d <= MaxDepth
        readable == available \/ ~MissingKey(k)
        ok == intact /\ fits /\ shallow /\ readable
        label == IF MissingKey(k) THEN "gap" ELSE "plain"
        part == [start |-> EndOffset, end |-> EndOffset + n, label |-> label]
    IN  /\ phase = "chunk" /\ Len(parts) < 2
        /\ (source = "cdn" \/ k # "sparse")
        /\ inputs' = Append(inputs, [kind |-> k, n |-> n, depth |-> d])
        /\ parts' = IF ok THEN Append(parts, part) ELSE parts
        /\ phase' = IF ~ok THEN "reject" ELSE IF Len(parts') = 2 THEN "finish" ELSE "chunk"
        /\ UNCHANGED <<local, source, ekey, available, contentOK, sizeOK>>

HasGap == \E i \in 1..Len(parts) : parts[i].label = "gap"
AllCovered == \A i \in 1..Len(inputs) : HasDigest(inputs[i].kind)
Finish ==
    /\ phase = "finish"
    /\ phase' = IF ~sizeOK THEN "reject"
                ELSE IF HasGap THEN IF AllCovered THEN "partial" ELSE "reject"
                ELSE IF contentOK THEN "full" ELSE "reject"
    /\ UNCHANGED <<local, source, ekey, available, inputs, parts, contentOK, sizeOK>>

ReadWindow ==
    /\ phase = "cache"
    /\ LET valid == window.digest /\ window.identity /\ window.chain
           complete == window.pages = 2 \/ ~window.hasNext
       IN phase' = IF valid /\ complete /\ (window.fresh \/ window.offline) THEN "replay"
                   ELSE IF window.offline THEN "reject" ELSE "refetch"
    /\ UNCHANGED <<local, source, ekey, available, inputs, parts, contentOK, sizeOK>>
Terminal == phase \in {"reject", "full", "partial", "replay", "refetch"}
Next == /\ UNCHANGED window
        /\ \/ Route \/ Open \/ Finish
           \/ \E k \in Kinds, n \in 1..2, d \in 0..(MaxDepth+1) : Chunk(k,n,d)
           \/ ReadWindow \/ (Terminal /\ UNCHANGED casc)
Spec == Init /\ [][Next]_vars

TypeOK ==
    /\ phase \in {"route","open","chunk","finish","full","partial","reject","cache","replay","refetch"}
    /\ window \in Windows
    /\ local \in Local /\ source \in {"none","local","cdn"}
    /\ {ekey, available, contentOK, sizeOK} \subseteq BOOLEAN
    /\ Len(inputs) <= 2 /\ Len(parts) <= Len(inputs)
    /\ \A i \in 1..Len(inputs) : inputs[i] \in [kind: Kinds, n: 1..2, depth: 0..(MaxDepth+1)]
    /\ \A i \in 1..Len(parts) : parts[i] \in [start: 0..4, end: 1..4, label: {"plain","gap"}]

FallbackOnlyForMissing == phase = "route" \/
    ((source = "cdn") = (local \in {"absent","sparse","sparseUnchecked"}))
EncodingKeyBeforeDecode == phase \in {"chunk","finish","partial","full"} => ekey
OnlyIntactChunks == \A i \in 1..Len(parts) :
    inputs[i].kind \in {"checked","unchecked","missingKey","uncheckedKey"}
DecodeBounds == EndOffset <= MaxBytes /\ \A i \in 1..Len(parts) : inputs[i].depth <= MaxDepth
GapIsolation == \A i \in 1..Len(parts) :
    /\ (parts[i].label = "gap") = MissingKey(inputs[i].kind)
    /\ parts[i].label = "gap" => available
    /\ parts[i].start = (IF i=1 THEN 0 ELSE inputs[1].n)
    /\ parts[i].end = parts[i].start + inputs[i].n
PartialCoverage == phase = "partial" => HasGap /\ AllCovered /\ sizeOK
CompleteContent == phase = "full" => ~HasGap /\ contentOK /\ sizeOK
VerifiedWindowReplay == phase = "replay" =>
    /\ window.digest /\ window.identity /\ window.chain
    /\ window.hasNext => window.pages = 2
    /\ ~window.fresh => window.offline
OfflineNeverRefetch == phase = "refetch" => ~window.offline
=============================================================================
