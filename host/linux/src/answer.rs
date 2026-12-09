//! What reaches a session from outside its turn (LLP 1231 D8): an app function's answer
//! and the text a person typed on the system's keyboard. Either may be given later and
//! from another thread; the session's loop delivers it.

use exact_engine_api::{CallFailure, CallFailureKind};
use exact_plan::Value;
use std::sync::{Arc, Mutex, MutexGuard};

/// What arrived and is not yet delivered.
pub(crate) enum Mail {
    /// The answer to the call with this number.
    Called(u64, Result<Vec<u8>, CallFailure>),
    /// What was typed for this field, or nothing if the keyboard was put away.
    Typed(u32, Option<String>),
}

/// The mail of one session, and how to wake the loop that delivers it.
#[derive(Default)]
pub(crate) struct Mailbox {
    mail: Mutex<Vec<Mail>>,
    wake: Mutex<Option<Box<dyn Fn() + Send>>>,
}

/// A lock a panicking thread held is still the mailbox: its contents are whole values.
fn held<T>(lock: &Mutex<T>) -> MutexGuard<'_, T> {
    lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

impl Mailbox {
    pub(crate) fn take(&self) -> Vec<Mail> {
        std::mem::take(&mut held(&self.mail))
    }

    pub(crate) fn wake_with(&self, wake: Box<dyn Fn() + Send>) {
        *held(&self.wake) = Some(wake);
    }

    fn put(&self, mail: Mail) {
        held(&self.mail).push(mail);
        if let Some(wake) = held(&self.wake).as_ref() {
            wake();
        }
    }
}

/// The answer to one call of an app function. Give it once, now or later, from any
/// thread. One dropped without an answer fails its call, so that no call waits for ever.
pub struct Answer {
    call: u64,
    mailbox: Arc<Mailbox>,
    given: bool,
}

impl Answer {
    pub(crate) fn to(call: u64, mailbox: Arc<Mailbox>) -> Self {
        Self {
            call,
            mailbox,
            given: false,
        }
    }

    /// The function's value, or why it has none.
    pub fn give(self, value: Result<Value, String>) {
        let encoded = value.map(|value| {
            let mut writer = exact_plan::bytes::Writer::default();
            value.encode(&mut writer);
            writer.into_vec()
        });
        self.fail_or(encoded, CallFailureKind::Unavailable);
    }

    pub(crate) fn fail_or(mut self, value: Result<Vec<u8>, String>, kind: CallFailureKind) {
        self.given = true;
        let reply = value.map_err(|message| CallFailure { kind, message });
        self.mailbox.put(Mail::Called(self.call, reply));
    }
}

impl Drop for Answer {
    fn drop(&mut self) {
        if !self.given {
            let message = "the function dropped its answer without giving one".to_string();
            let kind = CallFailureKind::Unavailable;
            let failure = CallFailure { kind, message };
            self.mailbox.put(Mail::Called(self.call, Err(failure)));
        }
    }
}

/// The text for one field from the system's keyboard. Give it once the keyboard is put
/// away, from any thread. One dropped without a text is a keyboard put away with none.
pub struct Typed {
    field: u32,
    mailbox: Arc<Mailbox>,
    given: bool,
}

impl Typed {
    pub(crate) fn into(field: u32, mailbox: Arc<Mailbox>) -> Self {
        Self {
            field,
            mailbox,
            given: false,
        }
    }

    /// The text the person left in the keyboard, or `None` if they cancelled.
    pub fn give(mut self, text: Option<String>) {
        self.given = true;
        self.mailbox.put(Mail::Typed(self.field, text));
    }
}

impl Drop for Typed {
    fn drop(&mut self) {
        if !self.given {
            self.mailbox.put(Mail::Typed(self.field, None));
        }
    }
}

/// Each crosses to the thread that does the work.
const _: fn() = || {
    fn crosses<T: Send>() {}
    crosses::<Answer>();
    crosses::<Typed>();
};
