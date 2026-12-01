//! An ask for request bytes starts a cycle. Between cycles, readiness or a
//! timer starts one immediately. A saved edit starts one unless a retry timer
//! is armed. The timer holds through saves so a series of edits cannot cause
//! a connection attempt per save when the server is unreachable.
//! During a cycle, a save or readiness is remembered and a timer has no effect.
//! The first door answer keeps the cycle open if it supplied bytes. No bytes,
//! a failed exchange, or an install answer closes the cycle. Door answers,
//! failures and installs outside a cycle, and duplicate door answers, are ignored.
//!
//! A new install or a successful reopen clears the retry delay and asks again
//! immediately. Nothing new also clears the delay, then asks again if a save
//! or readiness arrived during the cycle or sets the idle timer otherwise. A
//! stopping install ends all scheduling. Every other close sets the retry
//! timer, doubling the previous delay if there was one and capping it at the
//! host's maximum.

use std::time::Duration;

use crate::{session::InstallEffect, Installed};

/// The times a host chooses.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PaceSettings {
    /// The wait after an exchange that brought nothing new.
    pub idle: Duration,
    /// The wait after the first failure. Each failure after it doubles the wait.
    pub retry_first: Duration,
    /// The longest wait after a failure.
    pub retry_most: Duration,
}

/// What the host tells the pace.
pub enum Happened<'a, E> {
    /// An edit's answer said its action was saved.
    Wanted,
    /// The door became ready or the host learned that its network came back.
    Ready,
    /// The door answered an ask. If it gave bytes, the host handed them to its sender.
    Asked { bytes: bool },
    /// The exchange failed before a whole reply arrived.
    Failed,
    /// The door answered the install of the reply.
    Installed(&'a Installed<E>),
    /// The host's one timer fired.
    Timer,
}

/// What the host does next.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Next {
    /// Keep the current schedule.
    Hold,
    /// Ask the door for a request now.
    Ask,
    /// Set the one timer to this long, in place of any earlier setting.
    Wait(Duration),
}

/// The schedule for one session.
pub struct Pace {
    settings: PaceSettings,
    state: State,
    retry: Option<Duration>,
}

enum State {
    BetweenCycles,
    RetryWait,
    Open { answered: bool, wanted: bool },
    Stopped,
}

impl Pace {
    pub fn new(settings: PaceSettings) -> Self {
        Self {
            settings,
            state: State::BetweenCycles,
            retry: None,
        }
    }

    pub fn on<E>(&mut self, happened: Happened<'_, E>) -> Next {
        match (&mut self.state, happened) {
            (State::BetweenCycles | State::RetryWait, Happened::Ready | Happened::Timer)
            | (State::BetweenCycles, Happened::Wanted) => self.ask(),
            (State::Open { wanted, .. }, Happened::Wanted | Happened::Ready) => {
                *wanted = true;
                Next::Hold
            }
            (
                State::Open {
                    answered: answered @ false,
                    ..
                },
                Happened::Asked { bytes: true },
            ) => {
                *answered = true;
                Next::Hold
            }
            (
                State::Open {
                    answered: false, ..
                },
                Happened::Asked { bytes: false },
            )
            | (State::Open { .. }, Happened::Failed) => self.fail(),
            (State::Open { wanted, .. }, Happened::Installed(installed)) => {
                match installed.effect() {
                    InstallEffect::Progress => {
                        self.retry = None;
                        self.ask()
                    }
                    InstallEffect::Idle => {
                        self.retry = None;
                        if *wanted {
                            self.ask()
                        } else {
                            self.state = State::BetweenCycles;
                            Next::Wait(self.settings.idle)
                        }
                    }
                    InstallEffect::Retry => self.fail(),
                    InstallEffect::Stop(_) => {
                        self.state = State::Stopped;
                        Next::Hold
                    }
                }
            }
            _ => Next::Hold,
        }
    }

    fn ask(&mut self) -> Next {
        self.state = State::Open {
            answered: false,
            wanted: false,
        };
        Next::Ask
    }

    fn fail(&mut self) -> Next {
        let delay = self
            .retry
            .map_or(self.settings.retry_first, |last| last.saturating_mul(2))
            .min(self.settings.retry_most);
        self.retry = Some(delay);
        self.state = State::RetryWait;
        Next::Wait(delay)
    }
}
