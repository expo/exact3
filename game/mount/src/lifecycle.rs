use super::*;

pub(super) struct ClosedWindow {
    after: u64,
    at: WallTime,
    lost: bool,
}

impl<E, D: Device, H: FrameHost<D>> Mount<E, D, H> {
    fn visibility(&mut self, at: WallTime) -> Result<(), Refusal> {
        let hidden = !self.shown || self.window_id.is_none();
        if hidden == self.hidden {
            return Ok(());
        }
        self.hidden = hidden;
        self.world
            .as_mut()
            .unwrap()
            .state(if hidden { Event::Hide } else { Event::Show }, at)?;
        self.set_visible()?;
        Ok(())
    }
    fn set_visible(&mut self) -> Result<(), Refusal> {
        let visible = !self.hidden && self.active;
        if self.window.is_some() && !self.lost {
            self.host
                .executor()
                .visible(self.device.as_mut().unwrap(), visible)
                .map_err(Refusal)?;
        }
        if !visible {
            self.updates(false)?;
        }
        if visible {
            self.next = Next::Frame;
            self.host.output(Output::FreshPresses);
        }
        Ok(())
    }
    fn save(&mut self, at: WallTime) -> Result<(), Refusal> {
        let bytes = self.world.as_mut().unwrap().save(at)?;
        self.host.envelope(&bytes, None)
    }

    fn end_window(&mut self) -> Result<bool, Refusal> {
        self.updates(false)?;
        let mut loss = self.drain_replies();
        let terminal = self.notices.shared.ended();
        if !self.lost && !loss {
            if terminal {
                // What the closing window showed is measured before it goes.
                self.settle_buffered_presentations(true);
                self.ledger
                    .settle_known_omissions(|r| self.host.output(Output::Reading(r)));
            }
            let closure = self.host.detach(self.device.as_mut().unwrap())?;
            loss = self.drain_replies() || closure == Closure::DeviceLost;
        }
        if self.lost || loss {
            self.close_generation();
        } else if terminal {
            self.settle_buffered_presentations(true);
        }
        self.hz = None;
        Ok(loss)
    }

    fn close_generation(&mut self) {
        let mut replies = if let Some(device) = self.device.as_mut() {
            self.host.executor().end_generation(device)
        } else {
            self.host.executor().close_retained_generation()
        };
        self.settle_retired_replies(&mut replies);
        self.settle_buffered_presentations(true);
        if let Some(device) = self.device.as_mut() {
            self.host.close_lost(device);
        }
        // The device owns the native surface. It closes before the window's end completes,
        // a terminal end included.
        self.device.take();
    }

    pub(super) fn windows(&mut self, through: u64) -> Result<(), Refusal> {
        loop {
            let end = crate::lock(&self.notices.windows).take_end();
            if let Some((id, at, after, unused)) = end {
                let attached = self.window_id == Some(id) && self.window.is_some();
                let owner = if attached { self.window.take() } else { unused };
                let result = if attached {
                    self.end_window()
                } else {
                    Ok(false)
                };
                if result.is_err() {
                    self.close_generation();
                }
                // The native end jumps the mailbox. Its world transition stays at
                // its publication position, before the next window can attach.
                if attached || id == WindowId::INITIAL {
                    self.closed = Some(ClosedWindow {
                        after,
                        at,
                        lost: result.as_ref() == Ok(&true),
                    });
                }
                let terminal_owner = if self.notices.shared.ended() {
                    owner
                } else {
                    drop(owner);
                    None
                };
                if crate::lock(&self.notices.windows).complete(id) {
                    self.host.output(Output::WindowTimeout(id));
                }
                drop(terminal_owner);
                result?;
                continue;
            }
            if self.closed.as_ref().is_some_and(|end| end.after <= through) {
                let end = self.closed.take().unwrap();
                self.window_id = None;
                self.visibility(end.at)?;
                if end.lost {
                    self.lose()?;
                }
            }
            let arrival = crate::lock(&self.notices.windows).take_arrival(through);
            let Some((id, w, facts, at)) = arrival else {
                return Ok(());
            };
            self.pixels = self.world.as_mut().unwrap().view(facts)?;
            self.viewed = true;
            if crate::lock(&self.notices.windows).pending() {
                continue;
            }
            if !self.lost {
                self.surface = self
                    .host
                    .attach(self.device.as_mut().unwrap(), &w, self.pixels)?;
            }
            self.window = Some(w);
            self.window_id = Some(id);
            if self.lost {
                self.recover()?;
            }
            self.visibility(at)?;
            if self.hidden {
                self.host
                    .executor()
                    .visible(self.device.as_mut().unwrap(), false)
                    .map_err(Refusal)?;
            }
            self.next = Next::Frame;
        }
    }
    pub(super) fn close(&mut self, at: WallTime, save: bool) -> Result<(), Refusal> {
        self.notices.shared.end();
        crate::lock(&self.notices.windows).seal(at);
        let mut ended = self.windows(u64::MAX);
        while crate::lock(&self.notices.windows).pending() {
            ended = ended.and(self.windows(u64::MAX));
        }
        // A window that ended cleanly can leave a receipt waiting for its commit, and a
        // loss can leave an omitted present measured by its successor.
        self.settle_buffered_presentations(true);
        self.ledger.lose(|r| self.host.output(Output::Reading(r)));
        let saved = if save { self.save(at) } else { Ok(()) };
        let detached = if self.viewed {
            self.world.as_mut().unwrap().state(Event::Detach, at)
        } else {
            Ok(())
        };
        self.world.take();
        self.device.take();
        self.window.take();
        self.ledger.retire();
        self.notices.retire();
        ended.and(saved).and(detached)
    }
    fn admit(&mut self, input: Posted<E>) -> Result<(), Refusal> {
        let (at, bytes) = input.charge();
        let world = self.world.as_mut().unwrap();
        let answer = match input {
            Posted::Device { event, .. } => world.admit(Input::Device { at, event }),
            Posted::Post { text, .. } => world.admit(Input::Post { at, text: &text }),
            Posted::Focus { focused, .. } => world.admit(Input::Focus { at, focused }),
        };
        match answer {
            Ok(()) => {
                self.occupancy.entries += 1;
                self.occupancy.post_bytes += bytes;
                self.ledger.accept(at);
                self.next = Next::Frame;
                Ok(())
            }
            Err(why) => {
                self.notices.shared.consumed(1, bytes);
                Err(why)
            }
        }
    }
    pub(super) fn drain(&mut self) -> Result<(), Refusal> {
        // A continuously posting producer cannot monopolize a scheduling turn.
        for _ in 0..=self.notices.pending() {
            let before = self.notices.taken;
            let notice = match self.notices.recv() {
                Ok(n) => n,
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => return self.close(self.host.wall(), false),
            };
            // A callback can publish a window and then a notice while this thread is receiving.
            self.windows(before)?;
            match notice {
                Notice::Input(input) => {
                    if let Posted::Focus {
                        wall,
                        focused: false,
                        ..
                    } = input
                    {
                        self.admit(input)?;
                        self.save(wall)?;
                    } else if let Err(why) = self.admit(input) {
                        self.host.output(Output::Refused(why));
                    }
                }
                Notice::Size(id, slot) => {
                    if self.window_id != Some(id) {
                        continue;
                    }
                    let facts = crate::lock(&slot).take().unwrap();
                    self.pixels = self.world.as_mut().unwrap().view(facts)?;
                    if self.window.is_some() && !self.lost {
                        self.host
                            .resize(self.device.as_mut().unwrap(), self.pixels)?;
                    }
                    self.next = Next::Frame;
                }
                Notice::Visibility(shown, at) => {
                    self.shown = shown;
                    self.visibility(at)?;
                }
                Notice::Active(active, at) => {
                    if self.active != active {
                        self.active = active;
                        self.world.as_mut().unwrap().state(
                            if active {
                                Event::Restore
                            } else {
                                Event::Interrupt
                            },
                            at,
                        )?;
                        if !active {
                            self.save(at)?;
                        }
                        self.set_visible()?;
                    }
                }
                Notice::Pressure(m, t) => {
                    self.world.as_mut().unwrap().pressure(m, t);
                    self.next = Next::Frame;
                }
                Notice::Detach(at, save) => return self.close(at, save),
            }
        }
        self.windows(self.notices.taken)
    }
}

impl<E, D: Device, H: FrameHost<D>> Drop for Mount<E, D, H> {
    fn drop(&mut self) {
        if self.world.is_some() {
            if let Err(why) = self.close(self.host.wall(), false) {
                self.host.output(Output::Refused(why));
            }
        }
    }
}
