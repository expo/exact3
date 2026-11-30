use super::*;

pub(crate) struct CopiedStore<C> {
    partition: Partition<C>,
    pub(crate) ledger: Shared<Ledger>,
    pub(crate) facts: Facts,
    pub(crate) request: Option<Vec<u8>>,
    pub(crate) reply: Option<Vec<u8>>,
}

impl<C: Core> Clone for CopiedStore<C> {
    fn clone(&self) -> Self {
        Self {
            partition: self.partition.clone(),
            ledger: self.ledger.clone(),
            facts: self.facts.clone(),
            request: self.request.clone(),
            reply: self.reply.clone(),
        }
    }
}

impl<C: Core> CopiedStore<C> {
    pub(crate) fn port(&self) -> ModelPort {
        self.partition.port()
    }

    pub(crate) fn owner_identity(&self) -> Option<(OwnerIdentity, Stage, bool)> {
        self.partition.owner_identity()
    }

    fn events(&self) -> impl Iterator<Item = Event> {
        let opened = matches!(self.partition, Partition::Live { .. });
        [
            (!opened).then_some(Event::CopyOpen),
            opened.then_some(Event::CopyAct),
            (opened && self.request.is_none()).then_some(Event::CopyRequest),
            (self.request.is_some() && self.reply.is_none()).then_some(Event::CopyDeliver),
            self.reply.is_some().then_some(Event::CopyInstall),
        ]
        .into_iter()
        .flatten()
    }
}

impl<C: Core> World<C> {
    pub(crate) fn copy_events(&self, events: &mut Vec<Event>) {
        match &self.copy {
            Some(copy) => events.extend(copy.events()),
            None if self.port().contents().stored.head.is_some() => events.push(Event::CopyMake),
            None => {}
        }
    }

    pub(super) fn copy_step(
        &mut self,
        menu: &Menu,
        event: Event,
        log: &mut Option<String>,
    ) -> Option<Judged> {
        if !menu.copy {
            return None;
        }
        if event == Event::CopyMake && self.copy.is_none() {
            let port = self.port();
            port.contents().stored.head.as_ref()?;
            let summary = self.ledger.current().clone();
            let mut facts = self.facts.clone();
            {
                let mut facts = facts.edit();
                facts.saved.retain(|n| *n <= summary.last);
                facts.assigned.retain(|n, _| *n <= summary.last);
                facts.unknown_act = None;
                facts.unknown_dismiss.clear();
                facts
                    .covered
                    .retain(|n, reason| summary.kept.get(n) == Some(reason));
                facts
                    .dismiss_returned
                    .retain(|n| summary.dismissed.contains(n));
            }
            self.copy = Some(CopiedStore {
                partition: Partition::Closed(port.copy_image()),
                ledger: Shared::new(Ledger::import(summary)),
                facts,
                request: None,
                reply: None,
            });
            format_call(log, || "copy the store's current image".into());
            return Some(Ok(()));
        }

        let mut copy = self.copy.take()?;
        let result = self.take_copy_step(menu, event, &mut copy, log);
        self.copy = Some(copy);
        result
    }

    fn take_copy_step(
        &mut self,
        menu: &Menu,
        event: Event,
        copy: &mut CopiedStore<C>,
        log: &mut Option<String>,
    ) -> Option<Judged> {
        if !copy.events().any(|offered| offered == event) {
            return None;
        }
        if event == Event::CopyDeliver {
            return Some(self.deliver_copy(menu, copy, log));
        }

        copy.facts.history = self.facts.history.clone();
        if copy.facts.verdicts != self.facts.verdicts
            || copy.facts.decided != self.facts.decided
            || copy.facts.told_copied != self.facts.told_copied
        {
            let mut facts = copy.facts.edit();
            facts.verdicts.clone_from(&self.facts.verdicts);
            facts.decided.clone_from(&self.facts.decided);
            facts.told_copied = self.facts.told_copied;
        }
        std::mem::swap(&mut self.partition, &mut copy.partition);
        std::mem::swap(&mut self.ledger, &mut copy.ledger);
        std::mem::swap(&mut self.facts, &mut copy.facts);
        let result = self.run_copy_call(menu, event, copy, log);
        std::mem::swap(&mut self.facts, &mut copy.facts);
        std::mem::swap(&mut self.ledger, &mut copy.ledger);
        std::mem::swap(&mut self.partition, &mut copy.partition);
        if result.is_ok() && (event == Event::CopyOpen || copy.facts.told_copied) {
            let mut facts = self.facts.edit();
            facts.copied |= event == Event::CopyOpen;
            facts.told_copied |= copy.facts.told_copied;
        }
        Some(result)
    }

    fn deliver_copy(
        &mut self,
        menu: &Menu,
        copy: &mut CopiedStore<C>,
        log: &mut Option<String>,
    ) -> Judged {
        let request = copy.request.take().unwrap();
        let reply = self.deliver(menu, &request)?;
        format_call(log, || {
            format!(
                "deliver the copy's {} -> {}",
                show_request(menu, &request),
                show_reply(menu, &reply)
            )
        });
        copy.reply = Some(reply);
        Ok(())
    }

    fn run_copy_call(
        &mut self,
        menu: &Menu,
        event: Event,
        copy: &mut CopiedStore<C>,
        log: &mut Option<String>,
    ) -> Judged {
        let setup = &menu.setup;
        match event {
            Event::CopyOpen => {
                self.open_owner(menu, self.port(), false)?;
                self.facts.edit().copied = true;
                format_call(log, || "open the copy and ".into());
                self.certify(menu, Fate::Returned, log).unwrap()?;
            }
            Event::CopyAct => {
                let (intent, edits) = &menu.copy_intent;
                let intent = self.drawn_intent(menu, intent);
                let call = self.invoke(Fate::Returned, judge::NOT_SAVED, |owner| {
                    owner.act(&intent, edits)
                })?;
                format_call(log, || {
                    format!("the copy: act({intent:?}) -> {:?}", call.answer)
                });
                self.judge_act(menu, &intent, edits, call)?;
            }
            Event::CopyRequest => {
                let bytes = self.owner().unwrap().request().unwrap();
                format_call(log, || {
                    format!("the copy: request() -> {}", show_request(menu, &bytes))
                });
                judge::judge_request(
                    &self.port().contents().stored,
                    self.ledger.current().acknowledged,
                    setup.limits,
                    &bytes,
                )?;
                copy.request = Some(bytes);
            }
            Event::CopyInstall => {
                let bytes = copy.reply.take().unwrap();
                let call = self.invoke(Fate::Returned, judge::INSTALL_TABLE, |owner| {
                    owner.install(&bytes)
                })?;
                format_call(log, || {
                    format!(
                        "the copy: install({}) -> {:?}",
                        show_reply(menu, &bytes),
                        call.answer
                    )
                });
                self.judge_install(menu, &bytes, false, call)?;
            }
            _ => unreachable!("only the copy's calls are offered"),
        }
        self.judge_state(menu)
    }
}
