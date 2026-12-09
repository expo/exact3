use super::*;

impl Sim {
    /// Queues an input for the tick it names. A change of arguments is decoded
    /// here: bytes that are not the game's `Args` are refused, and queue nothing.
    pub fn input(&mut self, event: InputEvent) -> Result<(), Refused> {
        self.whole();
        if event.at.0 < self.world.tick {
            return Err(Refused::InputBeforeNow {
                at: event.at,
                now: self.tick(),
            });
        }
        if crate::development::reserved(&event) {
            if crate::development::DELIVERY {
                return Err(Refused::Content(crate::development::delivery()));
            }
            let trace = self.trace.borrow();
            if trace.active && trace.capsule {
                return Err(Refused::Content(crate::development::recording()));
            }
        }
        self.input.check_press(&event)?;
        let at = event.at;
        let args = match &event.kind {
            InputKind::Arguments(bytes) => match self.decode_args(bytes, &Wire::default()) {
                Ok(args) => Some((at, args.clone(), self.pause_value(&*args))),
                Err(_) if self.world.store.work().fault(Fault::AcceptAnyArguments) => return Ok(()),
                Err(error) => return Err(Refused::Arguments(error)),
            },
            _ => None,
        };
        if let InputKind::Content { resource, digest } = event.kind {
            let ops = self.world.schema.registration.content_ops.ok_or_else(|| {
                Refused::Content(crate::content::not_content(
                    resource,
                    self.world.schema.name(resource).unwrap_or("unknown"),
                ))
            })?;
            (ops.edit)(self, resource, digest, at)?;
        }
        self.trace_input(&event);
        let before = self.input.push(event);
        args.into_iter()
            .for_each(|args| self.queued.insert(before, args));
        self.refresh_pause();
        Ok(())
    }

    /// Changes the game's arguments, as an input admitted at the next tick: the
    /// value is queued as an event of its canonical bytes is, so a tick reads
    /// what a save of it holds.
    ///
    /// # Panics
    /// When `A` is not the game's `Args`, or its `decode` refuses what its
    /// `encode` wrote.
    pub fn set_args<A: Data + 'static>(&mut self, args: A) {
        self.whole();
        assert!(
            self.args.is::<A>(),
            "`set_args` takes the game's own `Args` type"
        );
        let kind = InputKind::Arguments(data::encode(&args));
        let event = InputEvent {
            at: self.tick(),
            player: Player(0),
            kind,
        };
        if self.world.store.work().fault(Fault::KeepGivenArguments) {
            let before = self.input.push(event);
            return self
                .queued
                .insert(before, (self.tick(), Rc::new(args), false));
        }
        match self.input(event) {
            Err(Refused::Arguments(error)) => panic!(
                "`set_args` was given a value that `Args::decode` refuses ({error}): make it \
                 read what `Args::encode` writes"
            ),
            admitted => admitted.expect("an event for the next tick is admitted"),
        }
    }

    /// Sends a message for the first unpaused tick. Returns the input door's refusal
    /// before queueing a reserved topic in a delivery or capsule recording.
    pub fn send(&mut self, topic: &str, value: impl Data) -> Result<(), Refused> {
        self.whole();
        let (topic, payload) = (topic.into(), data::encode(&value));
        let kind = InputKind::Message(Inbound { topic, payload });
        let (at, player) = (self.tick(), Player(0));
        self.input(InputEvent { at, player, kind })
    }

    /// Whether the game's declared pause argument is currently set.
    pub fn is_paused(&self) -> bool {
        self.whole();
        #[cfg(debug_assertions)]
        if self.input.fault == Some(crate::input::InputFault::PauseReencodes) {
            let _ = self.pause_value(&*self.args);
        }
        self.paused
    }

    #[doc(hidden)]
    #[cfg(debug_assertions)]
    pub fn inject_input_fault(&mut self, fault: crate::input::InputFault) {
        self.whole();
        match fault {
            crate::input::InputFault::UnsavedPressBuffer => self.input.volatile = Some(Vec::new()),
            crate::input::InputFault::PausePlaysBacklog => self.pause_backlog = Some(0),
            fault => self.input.fault = Some(fault),
        }
    }

    /// Enables tracing until the returned guard is dropped; refuses a second owner.
    pub fn record_inputs(&self) -> InputRecording {
        let mut trace = self.trace.borrow_mut();
        assert!(
            !trace.active,
            "input recording already owned; finish that recorder first"
        );
        trace.next_generation = trace
            .next_generation
            .checked_add(1)
            .expect("recordings exhausted");
        trace.generation = trace.next_generation;
        trace.active = true;
        trace.capsule = false;
        #[cfg(all(test, debug_assertions))]
        if self.trace_fault == 6 {
            trace.generation = 1;
        }
        InputRecording::new(self.trace.clone())
    }

    fn trace_input(&self, event: &InputEvent) {
        let mut trace = self.trace.borrow_mut();
        let active = trace.active;
        #[cfg(test)]
        let active = active || self.trace_fault == 1;
        if active {
            trace.serial = trace.serial.checked_add(1).expect("input cursor exhausted");
            let serial = trace.serial;
            Rc::make_mut(&mut trace.log).push((serial, self.tick(), event.clone()));
        }
    }

    /// The last queued event's opaque cursor; zero means the log's beginning.
    pub fn input_cursor(&self) -> usize {
        self.trace.borrow().log.last().map_or(0, |e| e.0)
    }

    /// Retained events and their canonical enqueue/event bytes.
    #[cfg(debug_assertions)]
    pub fn input_log_usage(&self) -> (usize, usize) {
        log_usage(&self.trace.borrow().log)
    }

    /// Events after a cursor, in enqueue order. A restored or drained cursor is
    /// refused; restart at zero, the log's beginning. Open and load start empty.
    pub fn inputs_queued(&self, since: usize) -> Result<Vec<(Tick, InputEvent)>, &'static str> {
        self.whole();
        let trace = self.trace.borrow();
        #[cfg(test)]
        if self.trace_fault == 3 && since != 0 && !trace.log.iter().any(|e| e.0 == since) {
            panic!("stale cursor");
        }
        let start = if since == 0 {
            0
        } else {
            trace
                .log
                .iter()
                .position(|e| e.0 == since)
                .ok_or("stale input cursor; start again from the log's beginning (0)")?
                + 1
        };
        Ok(trace.log[start..]
            .iter()
            .map(|(_, t, e)| (*t, e.clone()))
            .collect())
    }

    /// Releases the confirmed enqueue prefix after the recorder has consumed it.
    pub fn release_inputs(&self, through: Tick) {
        #[cfg(test)]
        if self.trace_fault == 4 {
            return;
        }
        assert!(
            through.0 < self.confirmed,
            "confirm input before releasing its log"
        );
        Rc::make_mut(&mut self.trace.borrow_mut().log).retain(|e| e.1 > through);
    }
}
