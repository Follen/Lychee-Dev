//! Passive keyboard quiet detection and a single restricted addon chord.

use crate::protocol::{AllowedKeyAction, Binding, WindowIdentity};
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::{
    cell::{Cell, RefCell},
    collections::BTreeSet,
    fmt, io, mem,
    time::Duration,
};

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub(crate) use windows::{WOW_EXECUTABLES, discover_windows, process_liveness};
#[cfg(windows)]
pub use windows::{WindowsInputDriver, WindowsProcess, windows_uptime};

/// Readiness remains false while physical keys are held or activity is recent.
pub trait KeyboardGuard {
    fn quiet(&self) -> io::Result<bool>;
}

/// Input and timing are injectable for deterministic tests of a complete transaction.
pub trait InputDriver {
    type Guard<'a>: KeyboardGuard
    where
        Self: 'a;

    fn verify(&self, target: &WindowIdentity) -> io::Result<()>;
    fn hook(&self) -> io::Result<Self::Guard<'_>>;
    fn now_millis(&self) -> u64;
    fn wait(&self, duration: Duration);
    fn send(
        &self,
        target: &WindowIdentity,
        action: AllowedKeyAction,
        binding: Binding,
        cancelled: &dyn Fn() -> bool,
    ) -> io::Result<()>;
}

pub(crate) fn cancelled() -> io::Error {
    io::Error::new(io::ErrorKind::Interrupted, "operation cancelled")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn audit_persistent_key_up_failure_reports_unconfirmed_keys() {
        let mut down = BTreeSet::new();
        let mut alt_releases = 0;
        let error = KeyPressGuard::send(
            |key, pressed, _alt| {
                if pressed {
                    down.insert(key);
                } else if key == 0x12 || key == 0x7b {
                    if key == 0x12 {
                        alt_releases += 1;
                    }
                    return Err(io::Error::other("queue failure"));
                } else {
                    down.remove(&key);
                }
                Ok(())
            },
            Binding::parse("ALT-CTRL-F12").unwrap(),
            &|| false,
        )
        .unwrap_err();
        assert_eq!(down, BTreeSet::from([0x12, 0x7b]));
        assert_eq!(alt_releases, 3);
        assert!(key_release_failed(&error));
        let reason = error.to_string();
        assert!(reason.contains("key-up cleanup failed"), "{reason}");
        assert!(
            reason.contains("0x12") && reason.contains("0x7b"),
            "{reason}"
        );
    }
}

fn chord(binding: Binding) -> [u16; 3] {
    [0x11, 0x12, binding.vk()]
}

/// One key message emitted by a simulated permitted chord.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct KeyEvent {
    pub action: AllowedKeyAction,
    pub key: u16,
    pub down: bool,
}

struct KeyPressGuard<F: FnMut(u16, bool, bool) -> io::Result<()>> {
    post: F,
    pressed: Vec<u16>,
}

#[derive(Debug)]
struct KeyReleaseError {
    still_down: Vec<u16>,
    send: io::Error,
    release: io::Error,
}

impl fmt::Display for KeyReleaseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "key-up cleanup failed for keys {:#04x?}: {}; input stopped: {}",
            self.still_down, self.release, self.send
        )
    }
}

impl std::error::Error for KeyReleaseError {}

pub(crate) fn key_release_failed(error: &io::Error) -> bool {
    error
        .get_ref()
        .is_some_and(|cause| cause.is::<KeyReleaseError>())
}

impl<F: FnMut(u16, bool, bool) -> io::Result<()>> KeyPressGuard<F> {
    fn send(post: F, binding: Binding, is_cancelled: &dyn Fn() -> bool) -> io::Result<()> {
        let mut pressed = Self {
            post,
            pressed: Vec::with_capacity(3),
        };
        let Err(send) = pressed.try_send(binding, is_cancelled) else {
            return Ok(());
        };
        match pressed.release_remaining() {
            Ok(()) => Err(send),
            Err(release) => Err(io::Error::other(KeyReleaseError {
                still_down: mem::take(&mut pressed.pressed),
                send,
                release,
            })),
        }
    }

    fn try_send(&mut self, binding: Binding, is_cancelled: &dyn Fn() -> bool) -> io::Result<()> {
        for key in chord(binding) {
            if is_cancelled() {
                return Err(cancelled());
            }
            let alt = key == 0x12 || self.pressed.contains(&0x12);
            (self.post)(key, true, alt)?;
            self.pressed.push(key);
        }
        while let Some(&key) = self.pressed.last() {
            if is_cancelled() {
                return Err(cancelled());
            }
            (self.post)(key, false, self.pressed.contains(&0x12))?;
            self.pressed.pop();
        }
        Ok(())
    }

    fn release_remaining(&mut self) -> io::Result<()> {
        let mut result = Ok(());
        for index in (0..self.pressed.len()).rev() {
            let key = self.pressed[index];
            let alt = self.pressed.contains(&0x12);
            let mut release = (self.post)(key, false, alt);
            for _ in 1..3 {
                if release.is_ok() {
                    break;
                }
                release = (self.post)(key, false, alt);
            }
            match release {
                Ok(()) => {
                    self.pressed.remove(index);
                }
                Err(error) => result = Err(error),
            }
        }
        result
    }
}

impl<F: FnMut(u16, bool, bool) -> io::Result<()>> Drop for KeyPressGuard<F> {
    fn drop(&mut self) {
        // Best effort during panic unwinding. Normal send failures return cleanup errors.
        let _ = self.release_remaining();
    }
}

/// A clock, keyboard and simulated window with deterministic error injection.
pub struct MockInputDriver {
    target: WindowIdentity,
    clock: Cell<u64>,
    activity: Cell<u64>,
    physical_held: Cell<bool>,
    hook_installed: Cell<bool>,
    fail_after: Cell<Option<usize>>,
    fail_key_up: Cell<bool>,
    down: RefCell<BTreeSet<u16>>,
    events: RefCell<Vec<KeyEvent>>,
}

impl MockInputDriver {
    pub fn new(target: WindowIdentity, now_millis: u64) -> Self {
        Self {
            target,
            clock: Cell::new(now_millis),
            activity: Cell::new(now_millis),
            physical_held: Cell::new(false),
            hook_installed: Cell::new(false),
            fail_after: Cell::new(None),
            fail_key_up: Cell::new(false),
            down: RefCell::default(),
            events: RefCell::default(),
        }
    }
    pub fn set_physical_key_down(&self, down: bool) {
        self.activity.set(self.clock.get());
        self.physical_held.set(down);
    }
    pub fn fail_next_send_after(&self, messages: usize) {
        self.fail_after.set(Some(messages));
    }
    pub fn fail_key_releases(&self, fail: bool) {
        self.fail_key_up.set(fail);
    }
    pub fn keys_down(&self) -> usize {
        self.down.borrow().len()
    }
    pub fn hook_installed(&self) -> bool {
        self.hook_installed.get()
    }
    pub fn events(&self) -> Vec<KeyEvent> {
        self.events.borrow().clone()
    }
}

pub struct MockKeyboardGuard<'a>(&'a MockInputDriver);

impl KeyboardGuard for MockKeyboardGuard<'_> {
    fn quiet(&self) -> io::Result<bool> {
        let driver = self.0;
        Ok(!driver.physical_held.get()
            && driver.clock.get().saturating_sub(driver.activity.get()) >= 500)
    }
}

impl Drop for MockKeyboardGuard<'_> {
    fn drop(&mut self) {
        self.0.hook_installed.set(false);
    }
}

impl InputDriver for MockInputDriver {
    type Guard<'a> = MockKeyboardGuard<'a>;

    fn verify(&self, target: &WindowIdentity) -> io::Result<()> {
        if target == &self.target {
            Ok(())
        } else {
            Err(crate::invalid("window identity changed"))
        }
    }

    fn hook(&self) -> io::Result<Self::Guard<'_>> {
        if self.hook_installed.replace(true) {
            return Err(crate::pending("keyboard hook already active"));
        }
        self.activity.set(self.clock.get());
        Ok(MockKeyboardGuard(self))
    }

    fn now_millis(&self) -> u64 {
        self.clock.get()
    }

    fn wait(&self, duration: Duration) {
        self.clock
            .set(self.clock.get().saturating_add(duration.as_millis() as u64));
    }

    fn send(
        &self,
        target: &WindowIdentity,
        action: AllowedKeyAction,
        binding: Binding,
        is_cancelled: &dyn Fn() -> bool,
    ) -> io::Result<()> {
        self.verify(target)?;
        let mut posted = 0;
        KeyPressGuard::send(
            |key, down, _alt| {
                if !down && self.fail_key_up.get() {
                    return Err(io::Error::other("injected key release failure"));
                }
                if self.fail_after.get() == Some(posted) {
                    self.fail_after.set(None);
                    return Err(io::Error::other("injected key message failure"));
                }
                self.events
                    .borrow_mut()
                    .push(KeyEvent { action, key, down });
                if down {
                    self.down.borrow_mut().insert(key);
                } else {
                    self.down.borrow_mut().remove(&key);
                }
                posted += 1;
                Ok(())
            },
            binding,
            is_cancelled,
        )
    }
}
