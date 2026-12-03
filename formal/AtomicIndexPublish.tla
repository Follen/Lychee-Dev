------------------------- MODULE AtomicIndexPublish -------------------------
EXTENDS Integers

\* Formal model of concurrent immutable commit-index builds and mmap reads
\* (crates/lychee-source/src/index.rs: write_snapshot, verify_archive,
\*  verify_symbol_fst, publish_verified).
\* Proves:
\*   1. Readers never observe a torn or unverified archive (NoTornRead, PublishedNeverTorn).
\*   2. Every writer finishing as "done" matches the exact published digest even under
\*      concurrent AlreadyExists races (DoneMatchesPublishedDigest).
\*   3. Neither commit nor abort/conflict leaks scratch temp files (NoTempLeakWhenFinished).

CONSTANTS
    MaxWriters, \* e.g. 2 concurrent builders
    MaxReaders  \* e.g. 2 concurrent mmap readers

Digests == {"d1", "d2"}

VARIABLES
    writerPhase,     \* [1..MaxWriters -> {"idle","writing_tmp","verified_tmp","done","aborted"}]
    writerDigest,    \* [1..MaxWriters -> {"none"} \cup Digests]
    tmpExists,       \* [1..MaxWriters -> BOOLEAN]
    tmpRowsOk,       \* [1..MaxWriters -> BOOLEAN]: parallel row validation ground truth
    tmpFstOk,        \* [1..MaxWriters -> BOOLEAN]: streaming FST body comparison ground truth
    tmpCrcOk,        \* [1..MaxWriters -> BOOLEAN]: FST trailer CRC ground truth
    tmpComplete,     \* [1..MaxWriters -> BOOLEAN]: verifier accepted temp archive
    published,       \* {"none"} \cup Digests: live target archive digest at index path
    publishedValid,  \* BOOLEAN: whether live target archive passed full validity ground truth
    readerView       \* [1..MaxReaders -> {"none", "miss", "torn"} \cup Digests]

vars == <<writerPhase, writerDigest, tmpExists, tmpRowsOk, tmpFstOk, tmpCrcOk,
          tmpComplete, published, publishedValid, readerView>>

Writers == 1..MaxWriters
Readers == 1..MaxReaders

TmpActuallyValid(w) ==
    tmpRowsOk[w] /\ tmpFstOk[w] /\ tmpCrcOk[w]

TypeOK ==
    /\ writerPhase \in [Writers -> {"idle", "writing_tmp", "verified_tmp", "done", "aborted"}]
    /\ writerDigest \in [Writers -> {"none"} \cup Digests]
    /\ tmpExists \in [Writers -> BOOLEAN]
    /\ tmpRowsOk \in [Writers -> BOOLEAN]
    /\ tmpFstOk \in [Writers -> BOOLEAN]
    /\ tmpCrcOk \in [Writers -> BOOLEAN]
    /\ tmpComplete \in [Writers -> BOOLEAN]
    /\ published \in {"none"} \cup Digests
    /\ publishedValid \in BOOLEAN
    /\ readerView \in [Readers -> {"none", "miss", "torn"} \cup Digests]

Init ==
    /\ writerPhase = [w \in Writers |-> "idle"]
    /\ writerDigest = [w \in Writers |-> "none"]
    /\ tmpExists = [w \in Writers |-> FALSE]
    /\ tmpRowsOk = [w \in Writers |-> FALSE]
    /\ tmpFstOk = [w \in Writers |-> FALSE]
    /\ tmpCrcOk = [w \in Writers |-> FALSE]
    /\ tmpComplete = [w \in Writers |-> FALSE]
    /\ published = "none"
    /\ publishedValid = TRUE
    /\ readerView = [r \in Readers |-> "none"]

\* Stage temp archive with chosen digest and independent row, FST body, and trailer CRC validity.
StartWriteTmp(w, d, rowsOk, fstOk, crcOk) ==
    /\ writerPhase[w] = "idle"
    /\ writerPhase' = [writerPhase EXCEPT ![w] = "writing_tmp"]
    /\ writerDigest' = [writerDigest EXCEPT ![w] = d]
    /\ tmpExists' = [tmpExists EXCEPT ![w] = TRUE]
    /\ tmpRowsOk' = [tmpRowsOk EXCEPT ![w] = rowsOk]
    /\ tmpFstOk' = [tmpFstOk EXCEPT ![w] = fstOk]
    /\ tmpCrcOk' = [tmpCrcOk EXCEPT ![w] = crcOk]
    /\ tmpComplete' = [tmpComplete EXCEPT ![w] = FALSE]
    /\ UNCHANGED <<published, publishedValid, readerView>>

\* Re-open temp archive and verify rows, streaming canonical FST bytes, and trailer CRC.
\* Failing verification removes the temp file and aborts without touching the live target.
VerifyTmp(w) ==
    /\ writerPhase[w] = "writing_tmp"
    /\ tmpExists[w] = TRUE
    /\ LET rowsPass == tmpRowsOk[w]
           fstPass == tmpFstOk[w]
           crcPass == tmpCrcOk[w]
           passed == rowsPass /\ fstPass /\ crcPass
       IN
       /\ writerPhase' = [writerPhase EXCEPT ![w] = IF passed THEN "verified_tmp" ELSE "aborted"]
       /\ tmpExists' = [tmpExists EXCEPT ![w] = passed]
       /\ tmpComplete' = [tmpComplete EXCEPT ![w] = passed]
    /\ UNCHANGED <<writerDigest, tmpRowsOk, tmpFstOk, tmpCrcOk, published, publishedValid, readerView>>

\* Non-clobbering atomic install: first verified writer publishes; losing writer succeeds
\* only if the existing winner has the identical digest, otherwise aborts with conflict.
AtomicRename(w) ==
    /\ writerPhase[w] = "verified_tmp"
    /\ tmpExists[w] = TRUE
    /\ tmpComplete[w] = TRUE
    /\ LET firstWinner == (published = "none")
           sameWinner == (published = writerDigest[w])
       IN
       /\ published' = IF firstWinner THEN writerDigest[w] ELSE published
       /\ publishedValid' = IF firstWinner THEN TmpActuallyValid(w) ELSE publishedValid
       /\ writerPhase' = [writerPhase EXCEPT ![w] = IF firstWinner \/ sameWinner THEN "done" ELSE "aborted"]
    /\ tmpExists' = [tmpExists EXCEPT ![w] = FALSE]
    /\ tmpComplete' = [tmpComplete EXCEPT ![w] = FALSE]
    /\ UNCHANGED <<writerDigest, tmpRowsOk, tmpFstOk, tmpCrcOk, readerView>>

\* Build fails or cancels before rename -> removes own temp file, never touches live target.
AbortWrite(w) ==
    /\ writerPhase[w] \in {"writing_tmp", "verified_tmp"}
    /\ writerPhase' = [writerPhase EXCEPT ![w] = "aborted"]
    /\ tmpExists' = [tmpExists EXCEPT ![w] = FALSE]
    /\ tmpComplete' = [tmpComplete EXCEPT ![w] = FALSE]
    /\ UNCHANGED <<writerDigest, tmpRowsOk, tmpFstOk, tmpCrcOk, published, publishedValid, readerView>>

\* Reader opens target path (mmap): sees ENOENT ("miss"), "torn" if corrupt, or intact digest.
ReaderOpen(r) ==
    /\ readerView[r] = "none"
    /\ readerView' = [readerView EXCEPT ![r] =
        IF published = "none" THEN "miss"
        ELSE IF ~publishedValid THEN "torn"
        ELSE published]
    /\ UNCHANGED <<writerPhase, writerDigest, tmpExists, tmpRowsOk, tmpFstOk, tmpCrcOk,
                   tmpComplete, published, publishedValid>>

SettledStutter ==
    /\ \A w \in Writers : writerPhase[w] \in {"done", "aborted"}
    /\ \A r \in Readers : readerView[r] # "none"
    /\ UNCHANGED vars

Next ==
    \/ \E w \in Writers, d \in Digests, rowsOk \in BOOLEAN, fstOk \in BOOLEAN, crcOk \in BOOLEAN :
        StartWriteTmp(w, d, rowsOk, fstOk, crcOk)
    \/ \E w \in Writers :
        \/ VerifyTmp(w)
        \/ AtomicRename(w)
        \/ AbortWrite(w)
    \/ \E r \in Readers : ReaderOpen(r)
    \/ SettledStutter

Spec == Init /\ [][Next]_vars

NoTornRead ==
    \A r \in Readers : readerView[r] # "torn"

PublishedNeverTorn ==
    (published # "none") => publishedValid

NoTempLeakWhenFinished ==
    \A w \in Writers : (writerPhase[w] \in {"done", "aborted"}) => ~tmpExists[w]

DoneMatchesPublishedDigest ==
    \A w \in Writers : (writerPhase[w] = "done") => (published = writerDigest[w])

=============================================================================
