//! Finite test domains, not sound abstractions of unbounded app data.
use crate::*;
#[allow(unused_imports)]
use alloc::{
    format,
    string::{String, ToString},
    vec,
    vec::Vec,
};

pub const SOURCE: Source = Source {
    file: 1,
    start: 0,
    end: 1,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u16)]
pub enum Fixture {
    Counter,
    RetiredReply,
    MutationRefetch,
    Overlap,
    Subscription,
    Timer,
    Durable,
    RefusedCommit,
    Unrecoverable,
    DurableOrdered,
}

impl Fixture {
    pub const ALL: [Self; 10] = [
        Self::Counter,
        Self::RetiredReply,
        Self::MutationRefetch,
        Self::Overlap,
        Self::Subscription,
        Self::Timer,
        Self::Durable,
        Self::RefusedCommit,
        Self::Unrecoverable,
        Self::DurableOrdered,
    ];
    pub fn from_id(id: u16) -> Result<Self, String> {
        Self::ALL
            .get(usize::from(id))
            .copied()
            .ok_or_else(|| "Unknown scenario; use 0 through 9.".into())
    }
    pub fn setup(self) -> Vec<Command> {
        let mut commands = vec![
            Command::Create {
                parent: 0,
                kind: OwnerKind::Visit,
                key: 1,
            },
            Command::Create {
                parent: 1,
                kind: OwnerKind::Component,
                key: 2,
            },
            Command::Create {
                parent: 2,
                kind: OwnerKind::Argument,
                key: 3,
            },
        ];
        if self != Self::Counter && self != Self::RefusedCommit {
            commands.push(Command::Call {
                call: Call::Posted,
                owner: 3,
                action: 0,
            });
            commands.push(Command::Drain);
        }
        commands
    }
    pub fn model(self) -> Model<Self> {
        Model::new(self, 100, PressMode::Posted)
    }
}

fn write(key: u16, value: i64) -> Write {
    Write {
        key,
        value,
        source: SOURCE,
    }
}
fn effect(owner: OwnerId, kind: Kind, handler: u16, ordering: Ordering) -> Intent {
    Intent {
        owner,
        kind,
        handler,
        ordering,
        source: SOURCE,
    }
}

impl App for Fixture {
    fn initial(&self) -> State {
        State::from([(0, 0), (1, 0), (2, 0)])
    }
    fn durable_keys(&self) -> Vec<u16> {
        if matches!(
            self,
            Self::Durable | Self::Unrecoverable | Self::DurableOrdered
        ) {
            vec![0, 2]
        } else {
            vec![]
        }
    }
    fn propose(&self, input: Input, reads: &mut Reads<'_>) -> Result<Proposal, Verdict> {
        let mut p = Proposal::default();
        match input {
            Input::Action { owner, action } => match (self, action) {
                (_, 2) => {} // Explicit no-op has no reads, writes or effects.
                (Self::Counter, 0) => p.writes.push(write(
                    0,
                    reads.get(0).checked_add(1).ok_or(Verdict::AppRefused)?,
                )),
                (Self::Counter, 1) => return Err(Verdict::AppRefused),
                (Self::Counter, 3) => {
                    let value = reads.get(0);
                    p.writes
                        .push(write(0, value.checked_add(1).ok_or(Verdict::AppRefused)?));
                    p.writes.push(write(0, value));
                }
                (Self::Counter, 4) => p.writes.push(write(
                    0,
                    reads
                        .get(0)
                        .checked_mul(10)
                        .and_then(|v| v.checked_add(2))
                        .ok_or(Verdict::AppRefused)?,
                )),
                (Self::Subscription, 0) => {
                    p.effects
                        .push(effect(owner, Kind::Subscription, 0, Ordering::Independent))
                }
                (Self::Durable, 0) => p.effects.push(effect(
                    0,
                    Kind::Durable(Recovery::Idempotent),
                    0,
                    Ordering::Independent,
                )),
                (Self::DurableOrdered, action @ (0 | 1)) => p.effects.push(effect(
                    0,
                    Kind::Durable(Recovery::Idempotent),
                    0,
                    if action == 0 {
                        Ordering::Send(0)
                    } else {
                        Ordering::Read(0)
                    },
                )),
                (Self::Unrecoverable, 0) => p.effects.push(effect(
                    0,
                    Kind::Durable(Recovery::Unknown),
                    0,
                    Ordering::Independent,
                )),
                (Self::MutationRefetch, 0) => {
                    p.writes.push(write(
                        1,
                        reads.get(1).checked_add(1).ok_or(Verdict::AppRefused)?,
                    ));
                    p.effects
                        .push(effect(owner, Kind::OneShot, 1, Ordering::Send(0)));
                }
                (Self::Overlap, 0) => {
                    p.effects
                        .push(effect(owner, Kind::OneShot, 0, Ordering::Read(0)));
                    p.effects
                        .push(effect(owner, Kind::OneShot, 0, Ordering::Read(0)));
                }
                (Self::RefusedCommit, 0) => {
                    p.writes.push(write(
                        0,
                        reads.get(0).checked_add(1).ok_or(Verdict::AppRefused)?,
                    ));
                    p.effects
                        .push(effect(owner, Kind::OneShot, 0, Ordering::Independent));
                }
                (_, 0) => p
                    .effects
                    .push(effect(owner, Kind::OneShot, 0, Ordering::Independent)),
                (_, 1) => p
                    .effects
                    .push(effect(owner, Kind::OneShot, 0, Ordering::Read(0))),
                _ => return Err(Verdict::AppRefused),
            },
            Input::Completion {
                owner,
                handler,
                completion,
            } => match completion.answer {
                Answer::Failed(_) => p.writes.push(write(
                    2,
                    reads.get(2).checked_add(1).ok_or(Verdict::AppRefused)?,
                )),
                Answer::Value(value) => {
                    p.writes.push(write(
                        0,
                        reads.get(0).checked_add(value).ok_or(Verdict::AppRefused)?,
                    ));
                    if *self == Self::Subscription {
                        p.writes.push(write(
                            1,
                            reads
                                .get(1)
                                .checked_mul(10)
                                .and_then(|v| {
                                    v.checked_add(
                                        i64::try_from(completion.sequence).ok()?.checked_add(1)?,
                                    )
                                })
                                .ok_or(Verdict::AppRefused)?,
                        ));
                    }
                    if *self == Self::MutationRefetch && handler == 1 {
                        p.effects
                            .push(effect(owner, Kind::OneShot, 0, Ordering::Read(0)));
                    }
                }
            },
        }
        Ok(p)
    }
    fn laws(&self, state: State) -> Result<(), String> {
        if state.len() != 3 {
            return Err("The fixture's declared state slots must remain present.".into());
        }
        Ok(())
    }
}
