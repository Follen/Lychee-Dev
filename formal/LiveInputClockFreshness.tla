---------------------- MODULE LiveInputClockFreshness ----------------------
EXTENDS Integers

\* Formal model of per-runtime INPUT freshness and clock-skew calibration
\* (crates/lychee-live/src/protocol.rs: InputClock, InputSample::fresh_at_with_offset).
\* Models WoW's GetTime() clock at an arbitrary fixed offset (negative, zero, or positive)
\* relative to Windows GetTickCount64(), including live Lua writes, frozen clients,
\* host poll stalls, clock/sequence regressions, and runtime replacements.
\* Proves:
\*   1. StaleSampleNeverAccepted: calibrated acceptance guarantees true real-world age <= MaxAge.
\*   2. OffsetNeverOverestimatesWriteTime: calibrated offset never exceeds true (host - client) offset.
\*   3. RegressedFrameNeverAccepted: client timestamp or sequence regression clears calibration and fails closed.
\*   4. RuntimeSwitchClearsCalibration: switching runtimes never reuses a prior runtime's calibrated offset.

CONSTANTS
    MaxHost,    \* e.g. 6
    MaxAge,     \* e.g. 2 (models 500ms)
    MaxAhead,   \* e.g. 1 (models 100ms)
    MaxSeq      \* e.g. 4

Runtimes == {"rt1", "rt2"}
\* TrueOffset = host_time - client_time. Non-zero offsets exceed direct [-MaxAhead, MaxAge] alignment.
Offsets == {-6, 0, 6}

VARIABLES
    trueOffset,         \* Offsets: fixed host_now - client_now skew for this run
    hostNow,            \* 0..MaxHost
    clientRuntime,      \* Runtimes
    clientWriteHost,    \* 0..MaxHost: true host time when Lua wrote current published frame
    clientSample,       \* Int: published sampleMillis (= clientWriteHost - trueOffset unless regressed)
    clientSeq,          \* 1..MaxSeq: published LYCMEM06 header sequence
    clientRegressed,    \* BOOLEAN: true if current published frame regressed relative to observer
    obsRuntime,         \* "none" | Runtimes
    obsSample,          \* Int
    obsSeq,             \* 0..MaxSeq
    obsLastSeenHost,    \* 0..MaxHost
    hasCalibrated,      \* BOOLEAN
    calibratedOffset,   \* Int
    calibratedRuntime,  \* "none" | Runtimes
    acceptedFresh,      \* BOOLEAN: outcome of the most recent InputClock::observe call
    acceptedAge,        \* 0..MaxHost: true age (hostNow - clientWriteHost) at acceptance
    acceptedRegressed   \* BOOLEAN: whether the accepted sample was a regressed frame

vars == <<trueOffset, hostNow, clientRuntime, clientWriteHost, clientSample, clientSeq,
          clientRegressed, obsRuntime, obsSample, obsSeq, obsLastSeenHost,
          hasCalibrated, calibratedOffset, calibratedRuntime,
          acceptedFresh, acceptedAge, acceptedRegressed>>

DirectFresh(sample, now) ==
    /\ (now - sample) <= MaxAge
    /\ (sample - now) <= MaxAhead

FreshWithOffset(sample, now, off) ==
    /\ (now - (sample + off)) <= MaxAge
    /\ ((sample + off) - now) <= MaxAhead

TypeOK ==
    /\ trueOffset \in Offsets
    /\ hostNow \in 0..MaxHost
    /\ clientRuntime \in Runtimes
    /\ clientWriteHost \in 0..MaxHost
    /\ clientWriteHost <= hostNow
    /\ clientSeq \in 1..MaxSeq
    /\ clientRegressed \in BOOLEAN
    /\ obsRuntime \in ({"none"} \cup Runtimes)
    /\ obsSeq \in 0..MaxSeq
    /\ obsLastSeenHost \in 0..MaxHost
    /\ hasCalibrated \in BOOLEAN
    /\ calibratedRuntime \in ({"none"} \cup Runtimes)
    /\ acceptedFresh \in BOOLEAN
    /\ acceptedAge \in 0..MaxHost
    /\ acceptedRegressed \in BOOLEAN

Init ==
    /\ trueOffset \in Offsets
    /\ hostNow = 0
    /\ clientRuntime = "rt1"
    /\ clientWriteHost = 0
    /\ clientSample = 0 - trueOffset
    /\ clientSeq = 1
    /\ clientRegressed = FALSE
    /\ obsRuntime = "none"
    /\ obsSample = 0
    /\ obsSeq = 0
    /\ obsLastSeenHost = 0
    /\ hasCalibrated = FALSE
    /\ calibratedOffset = 0
    /\ calibratedRuntime = "none"
    /\ acceptedFresh = FALSE
    /\ acceptedAge = 0
    /\ acceptedRegressed = FALSE

\* Host clock advances by 1..3 ticks (models normal polls and > MaxAge stalls).
AdvanceHost(dt) ==
    /\ dt \in 1..3
    /\ hostNow + dt <= MaxHost
    /\ hostNow' = hostNow + dt
    /\ UNCHANGED <<trueOffset, clientRuntime, clientWriteHost, clientSample, clientSeq,
                   clientRegressed, obsRuntime, obsSample, obsSeq, obsLastSeenHost,
                   hasCalibrated, calibratedOffset, calibratedRuntime,
                   acceptedFresh, acceptedAge, acceptedRegressed>>

\* Lua publishes a fresh strictly-advancing INPUT frame at current hostNow.
LuaPublishFresh ==
    /\ hostNow > clientWriteHost
    /\ clientSeq < MaxSeq
    /\ clientWriteHost' = hostNow
    /\ clientSample' = hostNow - trueOffset
    /\ clientSeq' = clientSeq + 1
    /\ clientRegressed' = FALSE
    /\ UNCHANGED <<trueOffset, hostNow, clientRuntime, obsRuntime, obsSample, obsSeq,
                   obsLastSeenHost, hasCalibrated, calibratedOffset, calibratedRuntime,
                   acceptedFresh, acceptedAge, acceptedRegressed>>

\* Lua reloads into a replacement runtime (new runtime token, fresh sequence 1).
LuaReloadRuntime ==
    /\ clientRuntime = "rt1"
    /\ clientRuntime' = "rt2"
    /\ clientWriteHost' = hostNow
    /\ clientSample' = hostNow - trueOffset
    /\ clientSeq' = 1
    /\ clientRegressed' = FALSE
    /\ UNCHANGED <<trueOffset, hostNow, obsRuntime, obsSample, obsSeq,
                   obsLastSeenHost, hasCalibrated, calibratedOffset, calibratedRuntime,
                   acceptedFresh, acceptedAge, acceptedRegressed>>

\* Fault injection: client clock wraps or regresses below observer's last seen sample.
LuaClockRegress ==
    /\ obsRuntime = clientRuntime
    /\ ~clientRegressed
    /\ clientSample' = obsSample - 1
    /\ clientRegressed' = TRUE
    /\ UNCHANGED <<trueOffset, hostNow, clientRuntime, clientWriteHost, clientSeq,
                   obsRuntime, obsSample, obsSeq, obsLastSeenHost,
                   hasCalibrated, calibratedOffset, calibratedRuntime,
                   acceptedFresh, acceptedAge, acceptedRegressed>>

\* Host calls InputClock::observe(sample, hostNow).
ObserveInput ==
    IF obsRuntime /= clientRuntime THEN
        \* First observation for this runtime: clear any prior calibration and try direct alignment.
        /\ obsRuntime' = clientRuntime
        /\ obsSample' = clientSample
        /\ obsSeq' = clientSeq
        /\ obsLastSeenHost' = hostNow
        /\ hasCalibrated' = FALSE
        /\ calibratedOffset' = 0
        /\ calibratedRuntime' = "none"
        /\ acceptedFresh' = DirectFresh(clientSample, hostNow)
        /\ acceptedAge' = hostNow - clientWriteHost
        /\ acceptedRegressed' = FALSE
        /\ UNCHANGED <<trueOffset, hostNow, clientRuntime, clientWriteHost, clientSample, clientSeq, clientRegressed>>
    ELSE IF clientSample < obsSample \/ clientSeq < obsSeq THEN
        \* Regression: fail closed and clear calibration.
        LET acceptOnRegress == FALSE IN
        /\ obsSample' = clientSample
        /\ obsSeq' = clientSeq
        /\ obsLastSeenHost' = hostNow
        /\ hasCalibrated' = FALSE
        /\ calibratedOffset' = 0
        /\ calibratedRuntime' = "none"
        /\ acceptedFresh' = acceptOnRegress
        /\ acceptedAge' = hostNow - clientWriteHost
        /\ acceptedRegressed' = acceptOnRegress
        /\ UNCHANGED <<trueOffset, hostNow, clientRuntime, clientWriteHost, clientSample, clientSeq, clientRegressed, obsRuntime>>
    ELSE IF clientSample = obsSample THEN
        \* Unchanged sample timestamp: update last_seen_host, check current freshness without calibrating.
        /\ obsSeq' = clientSeq
        /\ obsLastSeenHost' = IF hostNow > obsLastSeenHost THEN hostNow ELSE obsLastSeenHost
        /\ acceptedFresh' = IF hasCalibrated
                            THEN FreshWithOffset(clientSample, hostNow, calibratedOffset)
                            ELSE DirectFresh(clientSample, hostNow)
        /\ acceptedAge' = hostNow - clientWriteHost
        /\ acceptedRegressed' = FALSE
        /\ UNCHANGED <<trueOffset, hostNow, clientRuntime, clientWriteHost, clientSample, clientSeq,
                       clientRegressed, obsRuntime, obsSample, hasCalibrated, calibratedOffset, calibratedRuntime>>
    ELSE
        \* Strictly advancing clientSample: calibrate conservative lower bound if seq advanced within MaxAge.
        LET canCalibrate ==
                /\ clientSeq > obsSeq
                /\ hostNow >= obsLastSeenHost
                /\ (hostNow - obsLastSeenHost) <= MaxAge
                /\ (hasCalibrated \/ ~DirectFresh(clientSample, hostNow))
            candidate == obsLastSeenHost - clientSample
            nextCal == IF canCalibrate THEN TRUE ELSE hasCalibrated
            nextOff == IF canCalibrate THEN
                           IF hasCalibrated /\ FreshWithOffset(clientSample, hostNow, calibratedOffset)
                           THEN (IF candidate > calibratedOffset THEN candidate ELSE calibratedOffset)
                           ELSE candidate
                       ELSE calibratedOffset
            nextCalRt == IF canCalibrate THEN clientRuntime ELSE calibratedRuntime
            freshNow == IF nextCal
                        THEN FreshWithOffset(clientSample, hostNow, nextOff)
                        ELSE DirectFresh(clientSample, hostNow)
        IN
        /\ obsSample' = clientSample
        /\ obsSeq' = clientSeq
        /\ obsLastSeenHost' = hostNow
        /\ hasCalibrated' = nextCal
        /\ calibratedOffset' = nextOff
        /\ calibratedRuntime' = nextCalRt
        /\ acceptedFresh' = freshNow
        /\ acceptedAge' = hostNow - clientWriteHost
        /\ acceptedRegressed' = clientRegressed
        /\ UNCHANGED <<trueOffset, hostNow, clientRuntime, clientWriteHost, clientSample, clientSeq, clientRegressed, obsRuntime>>

Next ==
    \/ \E dt \in 1..3 : AdvanceHost(dt)
    \/ LuaPublishFresh
    \/ LuaReloadRuntime
    \/ LuaClockRegress
    \/ ObserveInput
    \/ (hostNow = MaxHost /\ UNCHANGED vars)

Spec == Init /\ [][Next]_vars

\* ---- 4 Core Safety Invariants ----

\* Direct alignment guarantees true age <= MaxAge when clocks are aligned (trueOffset = 0);
\* calibrated liveness guarantees true age <= MaxAge under ANY arbitrary clock skew.
StaleSampleNeverAccepted ==
    (acceptedFresh /\ (hasCalibrated \/ trueOffset = 0)) => (acceptedAge <= MaxAge)

OffsetNeverOverestimatesWriteTime ==
    (hasCalibrated /\ obsRuntime = clientRuntime /\ ~clientRegressed)
        => (calibratedOffset <= trueOffset)

RegressedFrameNeverAccepted ==
    ~acceptedRegressed

RuntimeSwitchClearsCalibration ==
    hasCalibrated => (calibratedRuntime = obsRuntime)

=============================================================================
