//! Host-portable pacing core over [`super::machine::Machine`] and a pluggable [`ClockSource`].
use super::machine::{Effects, Machine, Refusal, Step, Token, UpdateInput};
use exact_gpu_device::{NoticeWake, TargetKind, Wait};
use std::cell::{Cell, RefCell};
use std::num::NonZeroU32;
use std::rc::Rc;

/// Platform or test clock driving display callbacks and wakeable waits.
pub(crate) trait ClockSource {
    fn now_ns(&self) -> u64;
    fn wire(&self, wake: &NoticeWake) -> Result<(), String>;
    fn drain_wake(&self);
    fn request_update(&mut self) -> Result<(), String>;
    fn callback_pending(&self) -> bool;
    /// Waits up to `until` (or indefinitely if `None`), forwarding any received display update
    /// into `deliver`.
    fn poll_once(
        &mut self,
        until: Option<u64>,
        deliver: &mut dyn FnMut(u64, u64, u64, Option<u64>, TargetKind),
    ) -> Result<(), String>;
}

/// Core orchestrator shared between `VulkanFrameExecutor` and hostless scripted tests.
pub(crate) struct Core<S: ClockSource> {
    pub machine: RefCell<Machine>,
    pub clock: RefCell<S>,
    tokens: Cell<u64>,
}

impl<S: ClockSource> Core<S> {
    pub fn new(clock: S) -> Rc<Self> {
        Rc::new(Self {
            machine: RefCell::new(Machine::new()),
            clock: RefCell::new(clock),
            tokens: Cell::new(0),
        })
    }

    fn next_token(&self) -> Token {
        let next = self.tokens.get().wrapping_add(1).max(1);
        self.tokens.set(next);
        Token(next)
    }

    fn deliver_update(&self, now: u64, target: u64, due: u64, hint: Option<u64>, kind: TargetKind) {
        let Some(source) = self.machine.borrow().followed() else {
            return;
        };
        let token = self.next_token();
        let _effects: Effects = self.machine.borrow_mut().update(
            source,
            now,
            UpdateInput {
                target,
                due,
                period_hint: hint,
                kind,
            },
            token,
        );
    }

    fn request_if_needed(&self, request: bool) -> Result<(), String> {
        if !request {
            return Ok(());
        }
        let mut clock = self.clock.borrow_mut();
        match clock.request_update() {
            Ok(()) => {
                self.machine.borrow_mut().set_callback_pending(true);
                Ok(())
            }
            Err(why) => Err(Refusal::Source(why).to_string()),
        }
    }

    pub fn follow(&self, surface: u32) -> Result<u32, String> {
        let now = self.clock.borrow().now_ns();
        self.machine
            .borrow_mut()
            .follow(now, surface)
            .map_err(|r| r.to_string())
    }

    pub fn stop_source(&self, source: u32) {
        self.machine.borrow_mut().stop(source);
    }

    pub fn wait(
        self: &Rc<Self>,
        wake: &NoticeWake,
        deadline: Option<u64>,
        bound_ns: u64,
    ) -> Result<Wait<Binding<S>>, String> {
        self.clock.borrow().wire(wake)?;
        let mut entering = true;
        loop {
            self.clock.borrow().drain_wake();
            let interrupted = wake.interrupted();
            let now = self.clock.borrow().now_ns();
            let looked = {
                let mut machine = self.machine.borrow_mut();
                let res = if entering {
                    machine.enter(now, interrupted, deadline, bound_ns)
                } else {
                    machine.pass(now, interrupted)
                };
                res.map_err(|r| r.to_string())
            };
            entering = false;
            let (step, effects) = looked?;
            match step {
                Step::Wake => return Ok(Wait::Wake),
                Step::Deadline => return Ok(Wait::Deadline),
                Step::Rest => return Ok(Wait::Rest),
                Step::Update {
                    token,
                    target,
                    period,
                    kind,
                } => {
                    return Ok(Wait::Update {
                        target,
                        period,
                        kind,
                        binding: Binding {
                            core: self.clone(),
                            token,
                        },
                    });
                }
                Step::Park(until) => {
                    if let Err(why) = self.request_if_needed(effects.request_callback) {
                        self.machine.borrow_mut().cancel_wait();
                        return Err(why);
                    }
                    let poll_res = {
                        let mut clock = self.clock.borrow_mut();
                        clock.poll_once(until, &mut |at, target, due, hint, kind| {
                            self.deliver_update(at, target, due, hint, kind);
                        })
                    };
                    if let Err(why) = poll_res {
                        self.machine.borrow_mut().cancel_wait();
                        return Err(Refusal::Source(why).to_string());
                    }
                    if !self.clock.borrow().callback_pending() {
                        self.machine.borrow_mut().set_callback_pending(false);
                    }
                }
            }
        }
    }

    pub fn updates(&self, enabled: bool) -> Result<(), String> {
        let now = self.clock.borrow().now_ns();
        let effects = self
            .machine
            .borrow_mut()
            .updates(now, enabled)
            .map_err(|r| r.to_string())?;
        if enabled && let Err(why) = self.request_if_needed(effects.request_callback) {
            let _ = self.machine.borrow_mut().updates(now, false);
            return Err(why);
        }
        Ok(())
    }

    pub fn visible(&self, shown: bool) -> Result<(), String> {
        let now = self.clock.borrow().now_ns();
        let effects = self
            .machine
            .borrow_mut()
            .visible(now, shown)
            .map_err(|r| r.to_string())?;
        self.request_if_needed(effects.request_callback)
    }

    pub fn rate(&self, hz: NonZeroU32) -> Result<(), String> {
        self.machine
            .borrow_mut()
            .rate(hz.get())
            .map(|_| ())
            .map_err(|r| r.to_string())
    }
}

/// Binding returned by [`Core::wait`]; dropping it releases the update slot.
pub struct Binding<S: ClockSource> {
    core: Rc<Core<S>>,
    token: Token,
}

impl<S: ClockSource> std::fmt::Debug for Binding<S> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Binding")
            .field("token", &self.token)
            .finish()
    }
}

impl<S: ClockSource> Drop for Binding<S> {
    fn drop(&mut self) {
        self.core.machine.borrow_mut().dropped(self.token);
    }
}
