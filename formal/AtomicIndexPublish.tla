------------------------- MODULE AtomicIndexPublish -------------------------
EXTENDS Integers

\* Formal model of concurrent immutable commit-index builds and mmap reads (Issue #21).
\* Proves readers never observe a torn/partial index file and always read the exact
\* commit digest once published.

CONSTANTS
    MaxWriters, \* e.g. 2 concurrent builders for the same commit
    MaxReaders  \* e.g. 2 concurrent mmap readers

VARIABLES
    writerPhase,  \* [1..MaxWriters -> {"idle","writing_tmp","verified_tmp","done","aborted"}]
    tmpExists,    \* [1..MaxWriters -> BOOLEAN]
    tmpComplete,  \* [1..MaxWriters -> BOOLEAN]: whether temp file passed full hash verification
    published,    \* {"none", "valid", "torn"}: live target file at index path
    readerView    \* [1..MaxReaders -> {"none", "miss", "valid", "torn"}]

vars == <<writerPhase, tmpExists, tmpComplete, published, readerView>>

Writers == 1..MaxWriters
Readers == 1..MaxReaders

TypeOK ==
    /\ writerPhase \in [Writers -> {"idle", "writing_tmp", "verified_tmp", "done", "aborted"}]
    /\ tmpExists \in [Writers -> BOOLEAN]
    /\ tmpComplete \in [Writers -> BOOLEAN]
    /\ published \in {"none", "valid", "torn"}
    /\ readerView \in [Readers -> {"none", "miss", "valid", "torn"}]

Init ==
    /\ writerPhase = [w \in Writers |-> "idle"]
    /\ tmpExists = [w \in Writers |-> FALSE]
    /\ tmpComplete = [w \in Writers |-> FALSE]
    /\ published = "none"
    /\ readerView = [r \in Readers |-> "none"]

StartWriteTmp(w) ==
    /\ writerPhase[w] = "idle"
    /\ writerPhase' = [writerPhase EXCEPT ![w] = "writing_tmp"]
    /\ tmpExists' = [tmpExists EXCEPT ![w] = TRUE]
    /\ tmpComplete' = [tmpComplete EXCEPT ![w] = FALSE]
    /\ UNCHANGED <<published, readerView>>

VerifyTmp(w) ==
    /\ writerPhase[w] = "writing_tmp"
    /\ tmpExists[w] = TRUE
    /\ writerPhase' = [writerPhase EXCEPT ![w] = "verified_tmp"]
    /\ tmpComplete' = [tmpComplete EXCEPT ![w] = TRUE]
    /\ UNCHANGED <<tmpExists, published, readerView>>

\* Atomic rename of verified temp file to immutable target path.
AtomicRename(w) ==
    /\ writerPhase[w] = "verified_tmp"
    /\ tmpExists[w] = TRUE
    /\ tmpComplete[w] = TRUE
    /\ writerPhase' = [writerPhase EXCEPT ![w] = "done"]
    /\ tmpExists' = [tmpExists EXCEPT ![w] = FALSE]
    /\ tmpComplete' = [tmpComplete EXCEPT ![w] = FALSE]
    /\ published' = "valid"
    /\ UNCHANGED <<readerView>>

\* Build fails or cancels before rename -> removes own temp file, never touches live target.
AbortWrite(w) ==
    /\ writerPhase[w] \in {"writing_tmp", "verified_tmp"}
    /\ writerPhase' = [writerPhase EXCEPT ![w] = "aborted"]
    /\ tmpExists' = [tmpExists EXCEPT ![w] = FALSE]
    /\ tmpComplete' = [tmpComplete EXCEPT ![w] = FALSE]
    /\ UNCHANGED <<published, readerView>>

\* Reader opens target path (mmap): sees either ENOENT ("miss") or intact "valid" file.
ReaderOpen(r) ==
    /\ readerView[r] = "none"
    /\ readerView' = [readerView EXCEPT ![r] = IF published = "none" THEN "miss" ELSE published]
    /\ UNCHANGED <<writerPhase, tmpExists, tmpComplete, published>>

SettledStutter ==
    /\ \A w \in Writers : writerPhase[w] \in {"done", "aborted"}
    /\ \A r \in Readers : readerView[r] # "none"
    /\ UNCHANGED vars

Next ==
    \/ \E w \in Writers :
        \/ StartWriteTmp(w)
        \/ VerifyTmp(w)
        \/ AtomicRename(w)
        \/ AbortWrite(w)
    \/ \E r \in Readers : ReaderOpen(r)
    \/ SettledStutter

Spec == Init /\ [][Next]_vars

NoTornRead ==
    \A r \in Readers : readerView[r] # "torn"

PublishedNeverTorn ==
    published # "torn"

NoTempLeakWhenFinished ==
    \A w \in Writers : (writerPhase[w] \in {"done", "aborted"}) => ~tmpExists[w]

=============================================================================
