//! The single-slot, single-chord transaction path.

use crate::{
    delivery::{ConnectionLock, InstallationLease, ManagedInstallation, VERSION},
    desktop::{InputDriver, KeyboardGuard, cancelled},
    invalid,
    journal::{IntentState, Journal, JournalEntry, PublishedSlot},
    pending,
    protocol::{
        AllowedKeyAction, Binding, Connection, InputClock, InputSample, MAX_FENCE, Mailbox,
        Operation, Receipt, ReceiptState, Request, SCHEMA, SLOT_COUNT, SlotEnvelope, Token,
        observe_fresh_input,
    },
};
use std::{io, path::Path, sync::Mutex, time::Duration};

/// Borrow the original connection and the independent read-only and input adapters.
pub struct LiveChannel<'a, D> {
    connection: &'a Connection,
    project_connection: &'a Path,
    mailbox: &'a dyn Mailbox,
    input: &'a D,
    clock: Mutex<InputClock>,
}

/// The capability created by one durable, published slot.
pub struct PendingInputIntent<'a> {
    request: &'a Request,
    action: AllowedKeyAction,
    binding: Binding,
}
/// The consumed intent that can attempt one key chord.
pub struct SubmittedIntent<'a>(PendingInputIntent<'a>);

impl<'a> PendingInputIntent<'a> {
    /// Consume the only send capability, even if emission fails.
    ///
    /// ```compile_fail,E0382
    /// use lychee_live::channel::PendingInputIntent;
    /// fn try_replay(intent: PendingInputIntent<'_>) {
    ///     intent.submit();
    ///     intent.submit();
    /// }
    /// ```
    pub fn submit(self) -> SubmittedIntent<'a> {
        SubmittedIntent(self)
    }
}

impl SubmittedIntent<'_> {
    fn send(
        self,
        input: &impl InputDriver,
        connection: &Connection,
        cancelled: &dyn Fn() -> bool,
    ) -> io::Result<()> {
        let PendingInputIntent {
            request,
            action,
            binding,
        } = self.0;
        input.send(&connection.window, action, binding, &|| {
            cancelled() || input.now_millis() >= request.deadline_millis
        })
    }
}

impl<D: InputDriver> LiveChannel<'_, D> {
    pub fn new<'a>(
        connection: &'a Connection,
        project_connection: &'a Path,
        mailbox: &'a dyn Mailbox,
        input: &'a D,
    ) -> LiveChannel<'a, D> {
        Self::with_clock(
            connection,
            project_connection,
            mailbox,
            input,
            InputClock::new(),
        )
    }

    pub fn with_clock<'a>(
        connection: &'a Connection,
        project_connection: &'a Path,
        mailbox: &'a dyn Mailbox,
        input: &'a D,
        clock: InputClock,
    ) -> LiveChannel<'a, D> {
        LiveChannel {
            connection,
            project_connection,
            mailbox,
            input,
            clock: Mutex::new(clock),
        }
    }

    fn observe_input(&self, sample: &InputSample, now: u64) -> bool {
        self.clock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .observe(sample, now)
    }

    fn is_input_fresh(&self, sample: &InputSample, now: u64) -> bool {
        self.clock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .is_fresh(sample, now)
    }

    /// Send at most one chord. Call resume with the same ticket to retrieve the receipt.
    pub fn submit(
        &self,
        request: &Request,
        is_cancelled: &dyn Fn() -> bool,
    ) -> io::Result<JournalEntry> {
        request.operation.validate()?;
        if request.deadline_millis <= self.input.now_millis() || request.deadline_millis > MAX_FENCE
        {
            return Err(invalid("request deadline already elapsed or invalid"));
        }
        self.input.verify(&self.connection.window)?;
        let install = ManagedInstallation::new(&self.connection.window.installation)?;
        let lease = install.lease()?;
        let claim = self.lock_identity()?;
        let existing = lease.lock()?;
        if existing.as_ref().is_some_and(|lock| lock != &claim) {
            return Err(pending("installation already owns a connection"));
        }
        let mut journal = Journal::open(
            &claim.project_connection,
            self.connection,
            existing.is_some(),
        )?;
        if !install.addon_current()? {
            return Err(invalid("managed addon is missing or outdated"));
        }
        if request.operation != Operation::Reload
            && let Some(state) = self.mailbox.state()?
        {
            if state.reload_required {
                return Err(pending(
                    "previous probe failed resource cleanup; reload the UI before running another command",
                ));
            }
            if state.next_slot >= SLOT_COUNT {
                return Err(pending(
                    "last slot is reserved for reload; run live reload before running another command",
                ));
            }
        }
        journal.begin(request)?;
        let action = if request.operation == Operation::Reload {
            AllowedKeyAction::Reload
        } else {
            AllowedKeyAction::Wake
        };
        let ready = (|| {
            let guard = self.input.hook()?;
            let sample = self.wait_for_input(
                &request.operation,
                request.deadline_millis,
                &guard,
                is_cancelled,
            )?;
            let binding = sample.bindings.resolve(action)?;
            let envelope = SlotEnvelope {
                connection: self.connection.clone(),
                index: sample.next_slot,
                next_challenge: sample.next_challenge.clone(),
                ticket: request.ticket.clone(),
                ack_ticket: journal.ack_ticket(),
                deadline_millis: request.deadline_millis,
                operation: request.operation.clone(),
            };
            let bytes = envelope.lua()?;
            lease.require_inert_slot(envelope.index)?;
            if is_cancelled() {
                return Err(cancelled());
            }
            self.verify_route(request, &sample, &guard)?;
            Ok((guard, sample, binding, envelope, bytes))
        })();
        let (guard, sample, binding, envelope, bytes) = match ready {
            Ok(ready) => ready,
            Err(error) => {
                journal.not_sent(&request.ticket, &error)?;
                return Ok(journal.entry(&request.ticket)?.clone());
            }
        };
        // Persist the non-retryable state before exposing a file the player could load.
        let new_lock = existing.is_none() && lease.claim(&claim)?;
        if let Err(error) = journal.prepare(
            &request.ticket,
            PublishedSlot {
                index: envelope.index,
                digest: blake3::hash(&bytes).to_hex().to_string(),
            },
        ) {
            if new_lock {
                lease.remove_lock(&claim)?;
            }
            return Err(error);
        }
        let preflight = (|| {
            if is_cancelled() {
                return Err(cancelled());
            }
            lease.require_inert_slot(envelope.index)?;
            self.verify_route(request, &sample, &guard)
        })();
        if let Err(error) = preflight {
            // Publication hasn't been attempted, so this intent can still be retried safely.
            journal.not_sent(&request.ticket, &error)?;
            if new_lock {
                lease.remove_lock(&claim)?;
            }
            return Ok(journal.entry(&request.ticket)?.clone());
        }
        let pending = lease
            .publish(&envelope, &bytes)
            .map(|()| PendingInputIntent {
                request,
                action,
                binding,
            });
        let result = pending.and_then(|intent| {
            let intent = intent.submit();
            self.verify_route(request, &sample, &guard)?;
            // Recheck cancellation before every key message. Once a key is down the driver owns its release.
            intent.send(self.input, self.connection, is_cancelled)
        });
        drop(guard);
        journal.record_send(&request.ticket, result)?;
        Ok(journal.entry(&request.ticket)?.clone())
    }

    /// Read an exact receipt or retain the operation's original pending state.
    /// This recovery path never installs a keyboard hook or emits input.
    pub fn resume(&self, ticket: &Token) -> io::Result<JournalEntry> {
        let install = ManagedInstallation::new(&self.connection.window.installation)?;
        let lease = install.lease()?;
        if lease.lock()?.as_ref() != Some(&self.lock_identity()?) {
            return Err(pending("original connection lock unavailable"));
        }
        let mut journal = self.open_journal()?;
        let entry = journal.entry(ticket)?.clone();
        if matches!(entry.state, IntentState::Done | IntentState::Expired) {
            complete_cleanup(&lease, &mut journal, &entry)?;
            return Ok(journal.entry(ticket)?.clone());
        }
        if !matches!(entry.state, IntentState::Submitted | IntentState::Uncertain) {
            return Ok(entry);
        }
        let readback_error;
        let readback_result = {
            let mut clock = self
                .clock
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            readback_with_clock(
                self.connection,
                &entry,
                self.mailbox,
                self.input,
                &mut clock,
                0,
            )
        };
        let reason = match readback_result {
            Err(error) if self.input.now_millis() >= entry.deadline_millis => {
                readback_error = format!("original deadline elapsed; receipt unavailable: {error}");
                &readback_error
            }
            Err(error) => return Err(error),
            Ok(Some(Readback::Receipt(receipt)))
                if receipt.head.state == ReceiptState::ReloadAccepted =>
            {
                journal.record_acceptance(ticket, receipt)?;
                "reload accepted but replacement runtime was not verified before the deadline"
            }
            Ok(Some(Readback::Receipt(receipt))) if receipt.head.state != ReceiptState::Running => {
                journal.finish(ticket, receipt)?;
                complete_cleanup(&lease, &mut journal, &entry)?;
                return Ok(journal.entry(ticket)?.clone());
            }
            Ok(Some(Readback::RuntimeReplaced(runtime))) => {
                journal.finish_reload(ticket, runtime)?;
                complete_cleanup(&lease, &mut journal, &entry)?;
                return Ok(journal.entry(ticket)?.clone());
            }
            Ok(Some(Readback::Receipt(_))) => {
                "original deadline elapsed with a running receipt; execution outcome unknown"
            }
            Ok(None) => "original deadline elapsed without a receipt; execution outcome unknown",
        };
        if self.input.now_millis() >= entry.deadline_millis {
            journal.transition(ticket, IntentState::Expired, Some(reason.into()))?;
            complete_cleanup(&lease, &mut journal, &entry)?;
        }
        Ok(journal.entry(ticket)?.clone())
    }

    /// Release disk ownership after diagnostics prove the original runtime has
    /// been replaced. Unresolved requests and all prior journals stay intact.
    pub fn release_replaced_runtime(&self) -> io::Result<()> {
        self.input.verify(&self.connection.window)?;
        let install = ManagedInstallation::new(&self.connection.window.installation)?;
        let lease = install.lease()?;
        let lock = self.lock_identity()?;
        if lease.lock()?.as_ref() != Some(&lock) {
            return Err(pending("original connection lock unavailable"));
        }
        let journal = self.open_journal()?;
        if journal.has_in_flight() || journal.has_pending_cleanup() {
            return Err(pending(
                "original connection still has an in-flight operation or pending slot cleanup",
            ));
        }
        let current = self
            .mailbox
            .state()?
            .ok_or_else(|| pending("replacement runtime unavailable"))?;
        if current.schema != SCHEMA
            || current.runtime == self.connection.runtime
            || current.build != self.connection.build
        {
            return Err(pending("runtime replacement not verified"));
        }
        lease.remove_lock(&lock)
    }

    /// Read the original project journal even if the process or installation is unavailable.
    pub fn journal_entry(&self, ticket: &Token) -> io::Result<JournalEntry> {
        Ok(self.open_journal()?.entry(ticket)?.clone())
    }

    fn open_journal(&self) -> io::Result<Journal> {
        Journal::open(&self.checked_project_path()?, self.connection, true)
    }

    fn lock_identity(&self) -> io::Result<ConnectionLock> {
        Ok(ConnectionLock {
            connection: self.connection.clone(),
            project_connection: self.checked_project_path()?,
        })
    }

    fn checked_project_path(&self) -> io::Result<std::path::PathBuf> {
        lychee_core::safe_output_path(
            self.project_connection,
            std::slice::from_ref(&self.connection.window.installation),
        )
        .map_err(io::Error::other)
    }

    fn wait_for_input(
        &self,
        operation: &Operation,
        deadline: u64,
        guard: &D::Guard<'_>,
        is_cancelled: &dyn Fn() -> bool,
    ) -> io::Result<InputSample> {
        loop {
            if is_cancelled() {
                return Err(cancelled());
            }
            let now = self.input.now_millis();
            if now >= deadline {
                return Err(pending("keyboard quiet and fresh INPUT deadline elapsed"));
            }
            if guard.quiet()? {
                match self.checked_input(operation) {
                    Ok(sample) => return Ok(sample),
                    Err(error) if error.kind() == io::ErrorKind::WouldBlock => {}
                    Err(error) => return Err(error),
                }
            }
            self.input
                .wait(Duration::from_millis(20.min(deadline - now)));
        }
    }

    fn verify_route(
        &self,
        request: &Request,
        expected: &InputSample,
        guard: &D::Guard<'_>,
    ) -> io::Result<()> {
        let current = self.checked_input(&request.operation)?;
        if current.next_challenge != expected.next_challenge
            || current.next_slot != expected.next_slot
            || current.bindings != expected.bindings
        {
            return Err(pending("slot route or binding changed before input"));
        }
        if !guard.quiet()? {
            return Err(pending("keyboard activity before input"));
        }
        let now = self.input.now_millis();
        if now >= request.deadline_millis {
            return Err(pending("original deadline elapsed before input"));
        }
        if !self.is_input_fresh(&current, now) {
            return Err(pending("INPUT stale before input"));
        }
        Ok(())
    }

    fn checked_input(&self, operation: &Operation) -> io::Result<InputSample> {
        self.input.verify(&self.connection.window)?;
        let sample = self
            .mailbox
            .input()?
            .ok_or_else(|| pending("INPUT unavailable"))?;
        let connection = self.connection;
        let already_bound =
            sample.owner == connection.owner.as_str() && sample.fence == connection.fence;
        let unbound = sample.owner.is_empty() && sample.fence == 0;
        if sample.schema != SCHEMA
            || sample.runtime != connection.runtime
            || sample.guid != connection.guid
            || sample.build != connection.build
            || !(already_bound || (*operation == Operation::Bind && unbound))
        {
            return Err(invalid("INPUT connection identity or protocol changed"));
        }
        let slot_limit = if *operation == Operation::Reload {
            SLOT_COUNT
        } else {
            SLOT_COUNT - 1
        };
        if !(1..=slot_limit).contains(&sample.next_slot)
            || sample.escape_limit != 0
            || sample.slot_reload_required
        {
            return Err(invalid("INPUT does not authorize the next v2 slot"));
        }
        if !self.observe_input(&sample, self.input.now_millis()) || sample.input_blocked {
            return Err(pending("INPUT stale or blocked"));
        }
        Ok(sample)
    }
}

/// Evidence observed for the original ticket.
#[derive(Debug)]
pub enum Readback {
    Receipt(Receipt),
    RuntimeReplaced(Token),
}

/// Look up a receipt or verify a reload's replacement runtime without writing or sending input.
///
/// # Errors
///
/// Returns an error if the bound window or the mailbox evidence cannot be validated.
pub fn readback(
    connection: &Connection,
    entry: &JournalEntry,
    mailbox: &dyn Mailbox,
    input: &impl InputDriver,
) -> io::Result<Option<Readback>> {
    let mut clock = InputClock::new();
    readback_with_clock(connection, entry, mailbox, input, &mut clock, 0)
}

/// Look up a receipt or verify a reload's replacement runtime using a shared
/// [`InputClock`] and an optional bounded liveness calibration window.
///
/// # Errors
///
/// Returns an error if the bound window or the mailbox evidence cannot be validated.
pub fn readback_with_clock(
    connection: &Connection,
    entry: &JournalEntry,
    mailbox: &dyn Mailbox,
    input: &impl InputDriver,
    clock: &mut InputClock,
    max_wait_millis: u64,
) -> io::Result<Option<Readback>> {
    input.verify(&connection.window)?;
    let receipt = mailbox.receipt(&connection.runtime, &entry.ticket)?;
    if let Some(observed) = &receipt {
        observed.validate_for(connection, &entry.ticket)?;
        if observed.head.state != ReceiptState::ReloadAccepted {
            if entry.is_reload()
                && !matches!(
                    observed.head.state,
                    ReceiptState::Running | ReceiptState::Rejected
                )
            {
                return Err(invalid("unexpected receipt for reload ticket"));
            }
            return Ok(receipt.map(Readback::Receipt));
        }
        if !entry.is_reload() {
            return Err(invalid("reload acceptance for a non-reload ticket"));
        }
    }
    if receipt.is_none()
        && let Some(saved) = &entry.receipt
    {
        saved.validate_for(connection, &entry.ticket)?;
    }
    let accepted = receipt
        .as_ref()
        .or(entry.receipt.as_ref())
        .is_some_and(|r| r.head.state == ReceiptState::ReloadAccepted);
    if entry.is_reload()
        && accepted
        && input.now_millis() < entry.deadline_millis
        && let Some(runtime) = replacement_runtime(
            connection,
            entry.deadline_millis,
            mailbox,
            input,
            clock,
            max_wait_millis,
        )?
    {
        return Ok(Some(Readback::RuntimeReplaced(runtime)));
    }
    Ok(receipt.map(Readback::Receipt))
}

fn replacement_runtime(
    connection: &Connection,
    deadline: u64,
    mailbox: &dyn Mailbox,
    input: &impl InputDriver,
    clock: &mut InputClock,
    max_wait_millis: u64,
) -> io::Result<Option<Token>> {
    let Some(current) = mailbox.state()? else {
        return Ok(None);
    };
    if current.runtime == connection.runtime
        || current.schema != SCHEMA
        || current.release != VERSION
        || current.guid != connection.guid
        || current.build != connection.build
        || current.slots != SLOT_COUNT
    {
        return Ok(None);
    }
    let budget = max_wait_millis.min(deadline.saturating_sub(input.now_millis()));
    let Some((sample, fresh)) = observe_fresh_input(
        mailbox,
        clock,
        || input.now_millis(),
        |duration| input.wait(duration),
        budget,
    )?
    else {
        return Ok(None);
    };
    input.verify(&connection.window)?;
    let now = input.now_millis();
    Ok((now < deadline
        && fresh
        && sample.schema == SCHEMA
        && sample.runtime == current.runtime
        && sample.guid == current.guid
        && sample.build == current.build)
        .then_some(current.runtime))
}

fn complete_cleanup(
    lease: &InstallationLease<'_>,
    journal: &mut Journal,
    entry: &JournalEntry,
) -> io::Result<()> {
    if entry.slot.is_some() {
        let error = retire(lease, entry).err().map(|error| error.to_string());
        journal.record_cleanup(&entry.ticket, error)?;
    }
    Ok(())
}

fn retire(lease: &InstallationLease<'_>, entry: &JournalEntry) -> io::Result<()> {
    if let Some(slot) = entry.slot.as_ref() {
        lease.retire(slot)?;
    }
    Ok(())
}
