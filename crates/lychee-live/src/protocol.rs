//! The wire types shared by the journal, mailbox and slot loader.

use crate::invalid;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{fmt, io, path::PathBuf, time::Duration};

pub const SCHEMA: &str = "Lycheedev mailbox protocol v2";
pub const SLOT_COUNT: u16 = 128;
pub const MAX_CODE: usize = 256 * 1024;
pub(crate) const MAX_BODY: usize = 512 * 1024;
pub(crate) const MAX_FENCE: u64 = (1 << 53) - 1;
pub(crate) const ZERO: &str = "00000000000000000000000000000000";

/// A nonzero lowercase 128-bit wire identifier.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, JsonSchema)]
#[serde(try_from = "String", into = "String")]
pub struct Token(String);

impl Token {
    /// Generate a ticket or owner with the operating system's random source.
    pub fn random() -> io::Result<Self> {
        let mut bytes = [0; 16];
        getrandom::fill(&mut bytes).map_err(io::Error::other)?;
        Self::try_from(hex::encode(bytes))
    }
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl TryFrom<String> for Token {
    type Error = io::Error;
    fn try_from(text: String) -> io::Result<Self> {
        if text.len() != 32
            || text == ZERO
            || !text
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
        {
            return Err(invalid("invalid 32-hex token"));
        }
        Ok(Self(text))
    }
}

impl From<Token> for String {
    fn from(token: Token) -> Self {
        token.0
    }
}

/// Input is tied to a single installation and incarnation of a window.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct WindowIdentity {
    pub installation: PathBuf,
    pub executable: PathBuf,
    pub pid: u32,
    pub creation_time: u64,
    pub hwnd: u64,
}

/// The handler invoked by one effective addon binding.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum AllowedKeyAction {
    Wake,
    Reload,
}

/// Supported key chords: Ctrl+Alt with a function key (`F1`..`F12`) or digit (`0`..`9`).
/// Preserves zero-escape / zero-chat / zero-bare-key safety invariants.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Binding(u16);

impl Binding {
    pub fn parse(chord: &str) -> io::Result<Self> {
        let rest = chord
            .strip_prefix("ALT-CTRL-")
            .ok_or_else(|| invalid("unsupported addon chord"))?;
        if let Some(fnum) = rest.strip_prefix('F') {
            let n: u8 = fnum
                .parse()
                .map_err(|_| invalid("unsupported addon chord"))?;
            if !(1..=12).contains(&n) || fnum != n.to_string() {
                return Err(invalid("unsupported addon chord"));
            }
            return Ok(Self(0x6F + u16::from(n)));
        }
        if rest.len() == 1 {
            let b = rest.as_bytes()[0];
            if b.is_ascii_digit() {
                return Ok(Self(u16::from(b)));
            }
        }
        Err(invalid("unsupported addon chord"))
    }
    pub(crate) fn vk(self) -> u16 {
        self.0
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Bindings {
    pub wake: String,
    pub reload: String,
}

impl Bindings {
    pub fn resolve(&self, action: AllowedKeyAction) -> io::Result<Binding> {
        let wake = Binding::parse(&self.wake)?;
        let reload = Binding::parse(&self.reload)?;
        if wake == reload {
            return Err(invalid("wake and reload bindings overlap"));
        }
        Ok(match action {
            AllowedKeyAction::Wake => wake,
            AllowedKeyAction::Reload => reload,
        })
    }
}

/// Maximum age of an INPUT sample relative to host time once aligned or calibrated.
pub const MAX_INPUT_AGE_MILLIS: u64 = 500;
/// Maximum ahead-of-host clock tolerance before calibration is required.
pub const MAX_INPUT_AHEAD_MILLIS: u64 = 100;
/// Bounded window for proving INPUT liveness when client and host clocks are skewed.
pub const CLOCK_CALIBRATION_WINDOW_MILLIS: u64 = 1_000;
/// Poll cadence during bounded clock-skew liveness calibration.
pub const CLOCK_CALIBRATION_POLL_MILLIS: u64 = 50;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct InputSample {
    pub schema: String,
    pub runtime: Token,
    pub owner: String,
    pub fence: u64,
    pub guid: String,
    pub build: String,
    pub next_slot: u16,
    pub next_challenge: Token,
    pub sample_millis: u64,
    pub input_blocked: bool,
    pub escape_limit: u16,
    pub bindings: Bindings,
    pub reason: String,
    #[serde(default)]
    pub slot_reload_required: bool,
    /// Monotonic LYCMEM06 header sequence populated by memory readers.
    #[serde(skip)]
    pub frame_sequence: Option<u32>,
}

impl InputSample {
    pub fn fresh_at(&self, now: u64) -> bool {
        self.fresh_at_with_offset(now, 0)
    }

    pub fn fresh_at_with_offset(&self, now: u64, offset_millis: i128) -> bool {
        let Some(adjusted) = i128::from(self.sample_millis).checked_add(offset_millis) else {
            return false;
        };
        let age = i128::from(now) - adjusted;
        age <= i128::from(MAX_INPUT_AGE_MILLIS) && age >= -i128::from(MAX_INPUT_AHEAD_MILLIS)
    }
}

/// Per-runtime INPUT freshness tracker that tolerates arbitrary constant offsets
/// between WoW's `GetTime()` clock and the host's `GetTickCount64()` clock by
/// calibrating a conservative lower bound on `host_write_time - sample_millis`
/// whenever a live strictly-advancing INPUT frame is observed within 500 ms.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct InputClock {
    runtime: Option<Token>,
    last_sample_millis: Option<u64>,
    last_frame_sequence: Option<u32>,
    last_seen_host_millis: Option<u64>,
    calibrated_offset_millis: Option<i128>,
}

impl InputClock {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn calibrated_offset_millis(&self) -> Option<i128> {
        self.calibrated_offset_millis
    }

    pub fn is_fresh(&self, sample: &InputSample, now: u64) -> bool {
        if self.runtime.as_ref() == Some(&sample.runtime)
            && let Some(offset) = self.calibrated_offset_millis
        {
            return sample.fresh_at_with_offset(now, offset);
        }
        sample.fresh_at(now)
    }

    pub fn observe(&mut self, sample: &InputSample, now: u64) -> bool {
        if self.runtime.as_ref() != Some(&sample.runtime) {
            self.runtime = Some(sample.runtime.clone());
            self.last_sample_millis = Some(sample.sample_millis);
            self.last_frame_sequence = sample.frame_sequence;
            self.last_seen_host_millis = Some(now);
            self.calibrated_offset_millis = None;
            return sample.fresh_at(now);
        }

        let prev_ms = self.last_sample_millis.unwrap_or(sample.sample_millis);
        let prev_seq = self.last_frame_sequence;
        let prev_host = self.last_seen_host_millis.unwrap_or(now);

        let seq_regressed = prev_seq
            .zip(sample.frame_sequence)
            .is_some_and(|(prev, curr)| curr < prev);
        if sample.sample_millis < prev_ms || seq_regressed {
            self.last_sample_millis = Some(sample.sample_millis);
            self.last_frame_sequence = sample.frame_sequence;
            self.last_seen_host_millis = Some(now);
            self.calibrated_offset_millis = None;
            return false;
        }

        if sample.sample_millis == prev_ms {
            if sample.frame_sequence != prev_seq {
                self.last_frame_sequence = sample.frame_sequence;
            }
            self.last_seen_host_millis = Some(prev_host.max(now));
            return self.is_fresh(sample, now);
        }

        let seq_advanced = prev_seq
            .zip(sample.frame_sequence)
            .is_none_or(|(prev, curr)| curr > prev);
        if seq_advanced
            && now >= prev_host
            && now - prev_host <= MAX_INPUT_AGE_MILLIS
            && (self.calibrated_offset_millis.is_some() || !sample.fresh_at(now))
        {
            let candidate = i128::from(prev_host) - i128::from(sample.sample_millis);
            let updated = match self.calibrated_offset_millis {
                Some(existing) if sample.fresh_at_with_offset(now, existing) => {
                    existing.max(candidate)
                }
                _ => candidate,
            };
            self.calibrated_offset_millis = Some(updated);
        }

        self.last_sample_millis = Some(sample.sample_millis);
        self.last_frame_sequence = sample.frame_sequence;
        self.last_seen_host_millis = Some(now);
        self.is_fresh(sample, now)
    }
}

/// Read the mailbox INPUT record, falling back to a bounded liveness probe when
/// an otherwise healthy sample is skewed relative to the host clock.
pub fn observe_fresh_input<Now, Wait>(
    mailbox: &dyn Mailbox,
    clock: &mut InputClock,
    mut now_millis: Now,
    mut wait: Wait,
    max_wait_millis: u64,
) -> io::Result<Option<(InputSample, bool)>>
where
    Now: FnMut() -> u64,
    Wait: FnMut(Duration),
{
    let Some(mut sample) = mailbox.input()? else {
        return Ok(None);
    };
    let start = now_millis();
    if clock.observe(&sample, start) {
        return Ok(Some((sample, true)));
    }
    if sample.schema != SCHEMA
        || sample.input_blocked
        || sample.slot_reload_required
        || sample.escape_limit != 0
        || max_wait_millis == 0
    {
        return Ok(Some((sample, false)));
    }
    let max_polls = max_wait_millis
        .div_ceil(CLOCK_CALIBRATION_POLL_MILLIS)
        .max(1);
    for _ in 0..max_polls {
        let elapsed = now_millis().saturating_sub(start);
        if elapsed >= max_wait_millis {
            break;
        }
        let step = CLOCK_CALIBRATION_POLL_MILLIS.min(max_wait_millis - elapsed);
        wait(Duration::from_millis(step));
        let Some(next) = mailbox.input()? else {
            return Ok(None);
        };
        sample = next;
        let now = now_millis();
        if clock.observe(&sample, now) {
            return Ok(Some((sample, true)));
        }
        if sample.schema != SCHEMA
            || sample.input_blocked
            || sample.slot_reload_required
            || sample.escape_limit != 0
        {
            return Ok(Some((sample, false)));
        }
    }
    Ok(Some((sample, false)))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct MailboxState {
    pub schema: String,
    pub release: String,
    pub runtime: Token,
    pub owner: String,
    pub fence: u64,
    pub guid: String,
    pub build: String,
    pub product: String,
    pub next_slot: u16,
    pub slots: u16,
    pub inventory: u16,
    pub in_combat: bool,
    pub running: bool,
    #[serde(default)]
    pub reload_required: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct Bootstrap {
    pub schema: String,
    pub release: String,
    pub phase: String,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Diagnostic {
    pub sequence: u32,
    pub stage: String,
    pub reason: String,
    pub slot: u16,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Observation {
    pub state: MailboxState,
    pub errors: Vec<Diagnostic>,
    pub events: Vec<Diagnostic>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ReceiptState {
    Bound,
    Running,
    Reported,
    Rejected,
    ReloadAccepted,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase")]
pub struct ReceiptHead {
    pub runtime: Token,
    pub ticket: Token,
    pub owner: String,
    pub fence: u64,
    pub state: ReceiptState,
    pub reason: Option<String>,
    pub report_bytes: Option<usize>,
    pub report_checksum: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Receipt {
    pub head: ReceiptHead,
    pub report: Option<Value>,
}

impl Receipt {
    /// Verify that the receipt belongs to this connection and has the expected report body.
    ///
    /// # Errors
    ///
    /// Returns invalid data for a different connection, ticket or mismatched body.
    pub fn validate_for(&self, connection: &Connection, ticket: &Token) -> io::Result<()> {
        let head = &self.head;
        if &head.ticket != ticket
            || head.runtime != connection.runtime
            || head.owner != connection.owner.as_str()
            || head.fence != connection.fence
            || (head.state == ReceiptState::Reported) != self.report.is_some()
        {
            return Err(invalid("receipt connection, ticket or body mismatch"));
        }
        Ok(())
    }

    /// Whether a reported probe failed in-game resource cleanup and tainted its runtime.
    pub fn cleanup_failed(&self) -> bool {
        self.head.state == ReceiptState::Reported
            && self
                .report
                .as_ref()
                .and_then(|report| report.get("resourcesReleased"))
                .and_then(Value::as_bool)
                == Some(false)
    }
}

/// Read-only access that never requires a slot or an input driver.
pub trait Mailbox {
    fn input(&self) -> io::Result<Option<InputSample>>;
    fn receipt(&self, runtime: &Token, ticket: &Token) -> io::Result<Option<Receipt>>;
    fn bootstrap(&self) -> io::Result<Option<Bootstrap>>;
    fn state(&self) -> io::Result<Option<MailboxState>>;
    fn errors(&self) -> io::Result<Vec<Diagnostic>>;
    fn events(&self) -> io::Result<Vec<Diagnostic>>;
    fn observe(&self) -> io::Result<Observation> {
        Ok(Observation {
            state: self
                .state()?
                .ok_or_else(|| invalid("mailbox state unavailable"))?,
            errors: self.errors()?,
            events: self.events()?,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum Operation {
    Bind,
    Run { code: String, budget: u8 },
    Reload,
}

impl Operation {
    pub(crate) fn validate(&self) -> io::Result<()> {
        if let Self::Run { code, budget } = self
            && (code.is_empty()
                || code.len() > MAX_CODE
                || code.starts_with('\x1b')
                || !(1..=120).contains(budget))
        {
            return Err(invalid("invalid Lua code or probe budget"));
        }
        Ok(())
    }
}

/// An operation ticket and its original timeout on the host uptime clock.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Request {
    pub ticket: Token,
    pub deadline_millis: u64,
    pub operation: Operation,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Connection {
    pub window: WindowIdentity,
    pub runtime: Token,
    pub owner: Token,
    pub fence: u64,
    pub guid: String,
    pub build: String,
}

/// The immutable fields copied into one load-on-demand slot.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct SlotEnvelope {
    pub connection: Connection,
    pub index: u16,
    pub next_challenge: Token,
    pub ticket: Token,
    pub ack_ticket: Option<Token>,
    pub deadline_millis: u64,
    pub operation: Operation,
}

impl SlotEnvelope {
    pub(crate) fn lua(&self) -> io::Result<Vec<u8>> {
        let (action, code, budget) = match &self.operation {
            Operation::Bind => ("bind", "", 0),
            Operation::Run { code, budget } => ("run", code.as_str(), *budget),
            Operation::Reload => ("reload", "", 0),
        };
        self.operation.validate()?;
        if !(1..=SLOT_COUNT).contains(&self.index)
            || !(1..=MAX_FENCE).contains(&self.connection.fence)
            || !(1..=MAX_FENCE).contains(&self.deadline_millis)
        {
            return Err(invalid("invalid slot index, deadline or fence"));
        }
        let out = format!(
            "{prefix}nextChallenge={challenge},ticket={ticket},ackTicket={ack},deadlineMillis={deadline},action={action},guid={guid},build={build},budget={budget},code={code}}}\n",
            prefix = slot_owner_prefix(&self.connection, self.index),
            challenge = LuaString(self.next_challenge.as_str()), ticket = LuaString(self.ticket.as_str()),
            ack = LuaString(self.ack_ticket.as_ref().map_or(ZERO, Token::as_str)),
            deadline = self.deadline_millis, action = LuaString(action),
            guid = LuaString(&self.connection.guid), build = LuaString(&self.connection.build), code = LuaString(code),
        ).into_bytes();
        Ok(out)
    }
}

struct LuaString<'a>(&'a str);

pub(crate) fn slot_owner_prefix(connection: &Connection, index: u16) -> String {
    format!(
        "LycheeDevSlotEnvelope = {{schema={},index={index},runtime={},owner={},fence={},",
        LuaString(SCHEMA),
        LuaString(connection.runtime.as_str()),
        LuaString(connection.owner.as_str()),
        connection.fence
    )
}

impl fmt::Display for LuaString<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("\"")?;
        for b in self.0.bytes() {
            if (b' '..=b'~').contains(&b) && b != b'"' && b != b'\\' {
                write!(f, "{}", char::from(b))?;
            } else {
                write!(f, "\\{b:03}")?;
            }
        }
        f.write_str("\"")
    }
}

pub(crate) fn checksum(bytes: &[u8]) -> u32 {
    let (mut low, mut high) = (1_u32, 0_u32);
    for &b in bytes {
        low = (low + u32::from(b)) % 65521;
        high = (high + low) % 65521;
    }
    (high << 16) | low
}
