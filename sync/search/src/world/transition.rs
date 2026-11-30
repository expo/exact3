use std::borrow::Cow;

use super::*;
use crate::judge::ledger::{AppliedBatch, Effect};
use exact_sync_api::{
    CoreCalls, Edit, Inadmissible, Intent, NotInstalled, NotKept, NotSaved, Port, WrongPeer,
};

#[path = "copied.rs"]
mod copied;
pub(crate) use copied::CopiedStore;

const UNCERTIFIED: &str = "§3.1: An uncertified owner answers first_view(), and poll with uncertified; every other call but certify returns uncertified and does nothing.";

impl<C: Core> World<C> {
    pub fn transition(
        &self,
        menu: &Menu,
        event: Event,
        log: &mut Option<String>,
    ) -> Option<Result<Self, Refusal>> {
        let mut next = self.clone();
        let result = next.apply(menu, event, log)?;
        Some(result.map(|()| next))
    }

    fn apply(&mut self, menu: &Menu, event: Event, log: &mut Option<String>) -> Option<Judged> {
        let setup = &menu.setup;
        let report = match event {
            Event::Open { durable } if matches!(self.stage(), Stage::Closed | Stage::Fenced) => {
                let port = self.port();
                if durable != port.durable() {
                    return None;
                }
                self.open_owner(menu, port, durable).map(|()| {
                    format_call(log, || format!("open(durable: {durable}) -> owner"));
                })
            }
            Event::OpenOther if matches!(self.stage(), Stage::Closed | Stage::Fenced) => {
                let port = self.port();
                port.contents().stored.head.as_ref()?;
                let result = ClientOwner::<C>::open_observed(
                    port.clone(),
                    setup.incarnation + 1,
                    setup.installation,
                    setup.limits,
                    CountCalls::default(),
                );
                judge_open_other(&port, result, log).map(|returned| {
                    self.partition = Partition::Closed(returned);
                })
            }
            Event::OpenNewOther if self.port().contents().stored.head.is_none() => {
                self.open_new_other(menu, log)
            }
            Event::Probe(call) if matches!(self.stage(), Stage::Uncertified | Stage::Fenced) => {
                self.probe(menu, call, log)
            }
            Event::Certify(fate) if self.stage() == Stage::Uncertified => {
                return self.certify(menu, fate, log);
            }
            Event::Recertify if self.stage() == Stage::Certified => self.recertify(log),
            Event::Act { intent, fate } if self.stage() == Stage::Certified => {
                return self.act(menu, intent, fate, log);
            }
            Event::Dismiss { number, edit, fate } if self.stage() == Stage::Certified => {
                let handle = Handle {
                    installation: setup.installation,
                    number,
                };
                let edits = if edit {
                    menu.dismiss_edit.as_slice()
                } else {
                    &[]
                };
                return self.dismiss(menu, handle, edits, fate, log);
            }
            Event::DismissForeign if self.stage() == Stage::Certified => {
                let handle = Handle {
                    installation: setup.observer,
                    number: 1,
                };
                return self.dismiss(menu, handle, &[], Fate::Returned, log);
            }
            Event::DismissOversized(number) if self.stage() == Stage::Certified => {
                let edit = menu.oversized_edit.as_ref()?;
                let handle = Handle {
                    installation: setup.installation,
                    number,
                };
                return self.dismiss(
                    menu,
                    handle,
                    std::slice::from_ref(edit),
                    Fate::Returned,
                    log,
                );
            }
            Event::Install { reply, fate } if self.stage() == Stage::Certified => {
                return self.install(menu, reply, fate, log);
            }
            Event::EditEmpty if self.stage() != Stage::Closed => self.empty_edit(menu, log),
            Event::Edit(fate) if self.stage() == Stage::Certified => {
                self.edit(&menu.dismiss_edit, fate, log)
            }
            Event::EditOversized if self.stage() == Stage::Certified => {
                let edit = menu.oversized_edit.as_ref()?;
                self.edit(std::slice::from_ref(edit), Fate::Returned, log)
            }
            Event::Take
                if self.stage() == Stage::Certified && self.packets.requests.len() < menu.held =>
            {
                self.take_request(menu, log)
            }
            Event::Deliver(i) if self.packets.replies.len() < menu.held => {
                let i = i as usize;
                let (request, _) = self.packets.requests.get(i)?;
                let request = request.clone();
                match self.deliver(menu, &request) {
                    Ok(reply) => {
                        format_call(log, || {
                            format!(
                                "deliver request #{i}, {} -> {}",
                                show_request(menu, &request),
                                show_reply(menu, &reply)
                            )
                        });
                        let mut packets = self.packets.edit();
                        packets.requests[i].1 += 1;
                        if packets.requests[i].1 == 2 {
                            packets.requests.remove(i);
                        }
                        packets.replies.push(HeldReply::original(reply));
                        Ok(())
                    }
                    Err(error) => Err(error),
                }
            }
            Event::DropRequest(i) if usize::from(i) < self.packets.requests.len() => {
                self.packets.edit().requests.remove(usize::from(i));
                Ok(())
            }
            Event::DropReply(i) if usize::from(i) < self.packets.replies.len() => {
                self.packets.edit().replies.remove(usize::from(i));
                Ok(())
            }
            Event::Stop if self.stage() != Stage::Closed => {
                self.partition = Partition::Closed(self.port());
                format_call(log, || "process stop".into());
                Ok(())
            }
            Event::PowerCut(keep) => {
                return self.recover(usize::from(keep), ModelPort::power_cut, log)
            }
            Event::Flush if self.stage() == Stage::Closed && self.ledger.cut_points() > 1 => {
                let mut port = self.port();
                if !port.flush() {
                    return Some(Err(refusal(
                        judge::P3,
                        "flush lost the tentative batches".into(),
                    )));
                }
                self.ledger.edit().flush();
                format_call(log, || "store flush".into());
                let result = self
                    .judge_cut_points(&port)
                    .and_then(|()| judge::judge_cut(&self.facts, port.contents(), &self.ledger));
                self.partition = Partition::Closed(port);
                result
            }
            Event::Other(writer) => {
                let operation = menu.others.get(usize::from(writer))?;
                let result = self.server.edit().other(operation);
                if let Some(twin) = &mut self.twin {
                    twin.edit().other(operation);
                }
                format_call(log, || {
                    format!("another writer: {} -> {result:?}", judge::show(operation))
                });
                if result.first() == Some(&1) {
                    self.record(menu);
                }
                Ok(())
            }
            Event::Restart => {
                self.server.edit().restart();
                if let Some(twin) = &mut self.twin {
                    twin.edit().restart();
                }
                format_call(log, || "server restart".into());
                Ok(())
            }
            Event::Register if menu.register_event && !self.registered => {
                self.server.edit().register(setup.installation);
                if let Some(twin) = &mut self.twin {
                    twin.edit().register(setup.installation);
                }
                self.registered = true;
                Ok(())
            }
            Event::Alter { reply, how } if menu.alter => {
                let reply = usize::from(reply);
                if self.packets.replies.len() == menu.held {
                    return None;
                }
                let packet = self.packets.replies.get(reply)?;
                let bytes = super::alter::alter(menu, &packet.bytes, how)?;
                let altered = packet.change(bytes);
                format_call(log, || {
                    format!("alter reply #{reply}: {}", ALTERATIONS[usize::from(how)])
                });
                self.packets.edit().replies.push(altered);
                Ok(())
            }
            Event::CopyMake
            | Event::CopyOpen
            | Event::CopyAct
            | Event::CopyRequest
            | Event::CopyDeliver
            | Event::CopyInstall => return self.copy_step(menu, event, log),
            _ => return None,
        };
        Some(report)
    }

    fn open_owner(&mut self, menu: &Menu, before: ModelPort, durable: bool) -> Judged {
        let setup = &menu.setup;
        let port = exact_sync_api::Fork::fork(&before);
        let driver = port.driver();
        let calls = CountCalls::default();
        let owner = ClientOwner::<C>::open_observed(
            port,
            setup.incarnation,
            setup.installation,
            setup.limits,
            calls.clone(),
        )
        .map_err(|(_, error)| refusal(judge::P10, format!("open answered {error:?}")))?;
        let after = owner.fork().into_port();
        require!(
            after.history == before.history && after.attempt == before.attempt,
            judge::P2_NONE,
            "open changed the store or attempted a batch"
        );
        require!(
            after.loads == before.loads + 1 && after.loaded.is_some(),
            judge::OPEN_CALL,
            "open did not load the store exactly once"
        );
        let loaded = after.loaded.unwrap();
        require!(
            loaded.durable == durable,
            judge::CERTIFIED,
            "open loaded durability {}; the store was scheduled to report {durable}",
            loaded.durable
        );
        judge::judge_load(loaded, &after.contents().stored, &self.ledger)?;
        self.partition = Partition::Live {
            owner,
            driver,
            calls,
            stage: Stage::Uncertified,
            durable: loaded.durable,
        };
        Ok(())
    }

    pub(crate) fn recover(
        &mut self,
        keep: usize,
        cut: impl FnOnce(&mut ModelPort, usize) -> bool,
        log: &mut Option<String>,
    ) -> Option<Judged> {
        if keep >= self.ledger.cut_points() {
            return None;
        }
        let mut port = self.port();
        if !cut(&mut port, keep) {
            return Some(Err(refusal(
                judge::P3,
                format!("power cut rejected prefix length {keep}"),
            )));
        }
        format_call(log, || {
            format!("power cut keeping {keep} non-durable batches")
        });
        self.ledger.edit().cut(keep);
        let last = self.ledger.current().last;
        if self
            .facts
            .assigned
            .last_key_value()
            .is_some_and(|(&n, _)| n > last)
        {
            self.facts.edit().assigned.retain(|&n, _| n <= last);
        }
        let judgment = self
            .judge_cut_points(&port)
            .and_then(|()| judge::judge_cut(&self.facts, port.contents(), &self.ledger));
        self.partition = Partition::Closed(port);
        Some(judgment)
    }

    fn open_new_other(&self, menu: &Menu, log: &mut Option<String>) -> Judged {
        let setup = &menu.setup;
        let incarnation = setup.incarnation + 1;
        let mut owner = ClientOwner::<C>::open_observed(
            ModelPort::new(setup.limits, menu.device_edit_bytes),
            incarnation,
            setup.installation,
            setup.limits,
            CountCalls::default(),
        )
        .map_err(|(_, error)| refusal(judge::OPEN_CALL, format!("new store answered {error:?}")))?;
        let before_owner = owner.fork();
        let before = before_owner.fork().into_port();
        let certified = owner.certify();
        let after = owner.fork().into_port();
        judge_admission(&before, &after, &certified, judge::CERTIFIED)?;
        if certified == Err(CallError::TooLarge) {
            judge_fate(&before, &after, Fate::Returned, &certified)?;
            return judge_refused_owner(&before_owner, &owner);
        }
        require!(
            certified == Ok(0),
            judge::CERTIFIED,
            "new store could not be certified"
        );
        let attempt = judge_fate(&before, &after, Fate::Returned, &certified)?;
        let other = judge::Setup {
            incarnation,
            ..setup.clone()
        };
        judge::judge_certify(
            &other,
            before.contents(),
            false,
            attempt.map(|attempt| attempt.strict),
            attempt
                .filter(|attempt| attempt.applied())
                .map(|_| after.contents()),
        )?;
        let request = owner.request().map_err(|error| {
            refusal(
                judge::OPEN_CALL,
                format!("certified owner's request answered {error:?}"),
            )
        })?;
        let port = owner.fork().into_port();
        judge::judge_request(&port.contents().stored, 0, setup.limits, &request)?;
        let response = (*self.server).clone().request(&request);
        require!(
            wire::decode_reply(&response, setup.limits.rows, setup.limits.kept)
                == Reply::Refusal(2),
            judge::OPEN_CALL_PEER,
            "a request made under another incarnation was accepted"
        );
        let before_owner = owner.fork();
        let before = before_owner.fork().into_port();
        let answer = owner.install(&response);
        let after = owner.fork().into_port();
        judge_admission(&before, &after, &answer, judge::INSTALL_TABLE)?;
        if answer == Err(CallError::TooLarge) {
            judge_fate(&before, &after, Fate::Returned, &answer)?;
            return judge_refused_owner(&before_owner, &owner);
        }
        judge::judge_install_answer(
            setup,
            &self.facts,
            &Fields::of(before.contents()),
            &response,
            refusal_reason(&answer),
        )?;
        judge_fate(&before, &after, Fate::Returned, &answer)?;
        let port = owner.into_port();
        judge_open_other(
            &port,
            ClientOwner::<C>::open_observed(
                port.clone(),
                setup.incarnation,
                setup.installation,
                setup.limits,
                CountCalls::default(),
            ),
            log,
        )
        .map(|_| ())
    }

    fn take_request(&mut self, menu: &Menu, log: &mut Option<String>) -> Judged {
        let bytes = self.owner().unwrap().request().unwrap();
        format_call(log, || {
            format!("request() -> {}", show_request(menu, &bytes))
        });
        judge::judge_request(
            &self.port().contents().stored,
            self.ledger.current().acknowledged,
            menu.setup.limits,
            &bytes,
        )?;
        self.packets.edit().requests.push((bytes, 0));
        Ok(())
    }

    pub(crate) fn invoke<T, R>(
        &mut self,
        fate: Fate,
        sentence: &'static str,
        call: impl FnOnce(&mut ClientOwner<C>) -> Result<T, CallError<StoreFailure, R>>,
    ) -> Result<Invocation<T, R>, Refusal> {
        let before = self.port();
        let before_owner = self.owner().unwrap().fork();
        let Partition::Live { owner, driver, .. } = &mut self.partition else {
            unreachable!("an invocation has an owner");
        };
        driver.choose(fate);
        let answer = call(owner);
        driver.choose(Fate::Returned);
        let after = self.port();
        judge_admission(&before, &after, &answer, sentence)?;
        let attempt = judge_fate(&before, &after, fate, &answer)?;
        if let Some(attempt) = attempt {
            if attempt.refused {
                judge_refused_owner(&before_owner, self.owner().unwrap())?;
            } else if attempt.fate == Fate::Busy {
                let after_owner = self.owner().unwrap();
                require!(
                    after_owner.first_view() != Err(CallError::LostAuthority),
                    judge::BUSY_AUTHORITY,
                    "the owner lost authority after a busy commit"
                );
                require!(
                    after_owner.identity() == before_owner.identity(),
                    judge::BUSY_FORM,
                    "the owner changed its form or consumed an action number after a busy commit"
                );
            } else if attempt.fate != Fate::Returned {
                let Partition::Live { stage, .. } = &mut self.partition else {
                    unreachable!("an invocation has an owner");
                };
                *stage = Stage::Fenced;
                self.check_probe(
                    Call::FirstView,
                    |owner| observed(owner.first_view()),
                    &mut None,
                )?;
            }
        }
        Ok(Invocation {
            answer,
            before,
            after,
            attempt,
            fate,
        })
    }

    fn applied(&mut self, batch: AppliedBatch, port: &ModelPort) -> Judged {
        self.ledger.edit().applied(batch);
        let contents = port.contents();
        judge::judge_records(&self.facts, contents, self.ledger.current())?;
        self.judge_cut_points(port)?;
        judge::judge_image(&self.facts, self.ledger.current(), &Fields::of(contents))
    }

    fn judge_cut_points(&self, port: &ModelPort) -> Judged {
        require!(
            self.ledger.cut_points() == port.cut_points(),
            judge::P3,
            "the model offers {} cut points; the call history gives {}",
            port.cut_points(),
            self.ledger.cut_points()
        );
        Ok(())
    }

    fn certify(&mut self, menu: &Menu, fate: Fate, log: &mut Option<String>) -> Option<Judged> {
        let Partition::Live { durable, .. } = self.partition else {
            return None;
        };
        let call = match self.invoke(fate, judge::CERTIFIED, Owner::certify) {
            Ok(call) => call,
            Err(error) => return Some(Err(error)),
        };
        if call.only_returned() && fate != Fate::Returned {
            return None;
        }
        format_call(log, || format!("certify() [{fate:?}] -> {:?}", call.answer));
        Some((|| {
            judge::judge_certify(
                &menu.setup,
                call.before.contents(),
                durable,
                call.strict(),
                call.written(),
            )?;
            if call.applied().is_some() {
                self.applied(
                    AppliedBatch::new(Effect::Certify, &[], call.fate),
                    &call.after,
                )?;
            }
            if let Ok(last) = call.answer {
                let Partition::Live { stage, .. } = &mut self.partition else {
                    unreachable!("a certified owner is live");
                };
                *stage = Stage::Certified;
                self.certified(last, call.after.contents())?;
            } else {
                require!(
                    call.attempt.is_some(),
                    judge::CERTIFIED,
                    "certify refused an owner of this incarnation"
                );
            }
            Ok(())
        })())
    }

    fn recertify(&mut self, log: &mut Option<String>) -> Judged {
        self.recertify_with(Owner::certify, log)
    }

    pub(crate) fn recertify_with(
        &mut self,
        call: impl FnOnce(&mut ClientOwner<C>) -> Result<u64, CallError<StoreFailure, WrongPeer>>,
        log: &mut Option<String>,
    ) -> Judged {
        let call = self.invoke(Fate::Returned, judge::RECERTIFY, call)?;
        format_call(log, || format!("certify() -> {:?}", call.answer));
        judge_recertify(&call.before, call.attempt, &call.answer)
    }

    pub(crate) fn drawn_intent<'a>(&self, menu: &Menu, intent: &'a Intent) -> Cow<'a, Intent> {
        menu.drawn_intent(intent, self.ledger.current().last.saturating_add(1))
    }

    fn act(
        &mut self,
        menu: &Menu,
        intent: u8,
        fate: Fate,
        log: &mut Option<String>,
    ) -> Option<Judged> {
        let (intent, edits) = menu.intents.get(usize::from(intent))?;
        let intent = self.drawn_intent(menu, intent);
        let call = match self.invoke(fate, judge::NOT_SAVED, |owner| owner.act(&intent, edits)) {
            Ok(call) => call,
            Err(error) => return Some(Err(error)),
        };
        if call.only_returned() && fate != Fate::Returned {
            return None;
        }
        format_call(log, || {
            format!(
                "act({intent:?}, {} edits) [{fate:?}] -> {:?}",
                edits.len(),
                call.answer
            )
        });
        Some(self.judge_act(menu, &intent, edits, call))
    }

    pub(crate) fn judge_act(
        &mut self,
        menu: &Menu,
        intent: &Intent,
        edits: &[Edit],
        call: Invocation<exact_sync_api::Saved, NotSaved>,
    ) -> Judged {
        let before = Fields::of(call.before.contents());
        let summary = self.ledger.current();
        let bytes = judge::judge_act(
            &menu.setup,
            &before,
            summary,
            intent,
            edits,
            call.strict(),
            call.written(),
            &call.answer,
        )?;
        let number = before.last + 1;
        if let Err(CallError::Unknown { number: told, .. }) = call.answer {
            require!(
                told == Some(number),
                judge::P2_ACT,
                "act returned unknown {told:?}; it was action {number}"
            );
            self.facts.edit().unknown_act = Some(number);
        }
        if call.applied().is_some() {
            let mut facts = self.facts.edit();
            facts
                .assigned
                .insert(number, bytes.expect("an applied act has operation bytes"));
            if call.answer.is_ok() {
                facts.saved.insert(number);
            }
            drop(facts);
            self.applied(
                AppliedBatch::new(Effect::Act, edits, call.fate),
                &call.after,
            )?;
        }
        Ok(())
    }

    fn dismiss(
        &mut self,
        menu: &Menu,
        handle: Handle,
        edits: &[Edit],
        fate: Fate,
        log: &mut Option<String>,
    ) -> Option<Judged> {
        let call = match self.invoke(fate, judge::P2_NONE, |owner| owner.dismiss(handle, edits)) {
            Ok(call) => call,
            Err(error) => return Some(Err(error)),
        };
        if call.only_returned() && fate != Fate::Returned {
            return None;
        }
        format_call(log, || {
            format!(
                "dismiss({handle:?}, {} edits) [{fate:?}] -> {:?}",
                edits.len(),
                call.answer
            )
        });
        Some(self.judge_dismiss(menu, handle, edits, call))
    }

    fn judge_dismiss(
        &mut self,
        menu: &Menu,
        handle: Handle,
        edits: &[Edit],
        call: Invocation<(), NotKept>,
    ) -> Judged {
        let before = Fields::of(call.before.contents());
        let summary = self.ledger.current();
        judge::judge_dismiss(
            &menu.setup,
            &before,
            summary,
            &handle,
            edits,
            call.strict(),
            call.written(),
        )?;
        if matches!(call.answer, Err(CallError::TooLarge | CallError::Busy)) {
            return Ok(());
        }
        if call.attempt.is_none() {
            require!(
                call.answer == Err(CallError::Refused(NotKept)),
                judge::DISMISS_CALL,
                "dismiss of {} without a batch gave {:?}; expected not kept",
                handle.number,
                call.answer
            );
        }
        let number = handle.number;
        if matches!(call.answer, Err(CallError::Unknown { .. })) {
            self.facts.edit().unknown_dismiss.insert(number);
        } else if call.answer.is_ok() {
            let mut facts = self.facts.edit();
            facts.unknown_dismiss.remove(&number);
            facts.dismiss_returned.insert(number);
        } else if call.attempt.is_some() && self.facts.unknown_dismiss.contains(&number) {
            self.facts.edit().unknown_dismiss.remove(&number);
        }
        if call.applied().is_some() {
            self.applied(
                AppliedBatch::new(Effect::Dismiss(number), edits, call.fate),
                &call.after,
            )?;
        }
        Ok(())
    }

    fn install(
        &mut self,
        menu: &Menu,
        reply: u8,
        fate: Fate,
        log: &mut Option<String>,
    ) -> Option<Judged> {
        let i = usize::from(reply);
        let packet = self.packets.replies.get(i)?;
        let bytes = packet.bytes.clone();
        let altered = packet.altered_from.is_some();
        let call = match self.invoke(fate, judge::INSTALL_TABLE, |owner| owner.install(&bytes)) {
            Ok(call) => call,
            Err(error) => return Some(Err(error)),
        };
        if call.only_returned() && fate != Fate::Returned {
            return None;
        }
        format_call(log, || {
            format!(
                "install(reply #{i}, {}) [{fate:?}] -> {:?}",
                show_reply(menu, &bytes),
                call.answer
            )
        });
        if !matches!(call.answer, Err(CallError::TooLarge | CallError::Busy)) {
            let mut packets = self.packets.edit();
            packets.replies[i].deliveries += 1;
            if packets.replies[i].deliveries == 2 {
                packets.replies.remove(i);
            }
        }
        Some(self.judge_install(menu, &bytes, altered, call))
    }

    pub(crate) fn judge_install(
        &mut self,
        menu: &Menu,
        bytes: &[u8],
        altered: bool,
        call: Invocation<(), NotInstalled>,
    ) -> Judged {
        let setup = &menu.setup;
        let before = Fields::of(call.before.contents());
        if menu.install_table {
            judge::judge_install_answer(
                setup,
                &self.facts,
                &before,
                bytes,
                refusal_reason(&call.answer),
            )?;
        }
        require!(
            call.answer.is_err() || call.applied().is_some(),
            judge::P11,
            "install answered installed without applying a batch"
        );
        if menu.copy
            && refusal_reason(&call.answer) == Some(NotInstalled::CopiedStore)
            && !self.facts.told_copied
        {
            self.facts.edit().told_copied = true;
        }
        if let Some(attempt) = call.applied() {
            let after = call.after.contents();
            judge::judge_install(
                setup,
                &before,
                bytes,
                Some((after, attempt.strict)),
                !altered && !self.facts.outside(self.ledger.current()),
                menu.install_rows,
            )?;
            let Reply::Response(reply) =
                wire::decode_reply(bytes, setup.limits.rows, setup.limits.kept)
            else {
                return Err(refusal(judge::P11, "applied an unreadable reply".into()));
            };
            if menu.copy {
                judge::judge_copy_install(&self.facts, &before, &reply)?;
            }
            if call.answer.is_ok() {
                let kept = judge::keeps(&reply, self.ledger.current().frontier);
                if !kept.is_empty() {
                    self.facts.edit().covered.extend(kept);
                }
            }
            self.applied(
                AppliedBatch::new(Effect::Install { reply, altered }, &[], call.fate),
                &call.after,
            )?;
        }
        Ok(())
    }

    fn empty_edit(&mut self, menu: &Menu, log: &mut Option<String>) -> Judged {
        if self.stage() != Stage::Certified {
            return self.probe(menu, Call::EditEmpty, log);
        }
        let call = self.invoke(Fate::Returned, judge::P3, |owner| owner.edit(&[]))?;
        require!(
            call.answer == Ok(())
                && call.attempt.is_none()
                && call.before.loads == call.after.loads,
            judge::P3,
            "an empty certified edit answered {:?} or used the port",
            call.answer
        );
        format_call(log, || "edit([]) -> Ok(())".into());
        Ok(())
    }

    fn edit(&mut self, edits: &[Edit], fate: Fate, log: &mut Option<String>) -> Judged {
        let call = self.invoke(fate, judge::P3, |owner| owner.edit(edits))?;
        format_call(log, || {
            format!("edit({edits:?}) [{fate:?}] -> {:?}", call.answer)
        });
        require!(
            call.strict() == Some(true),
            judge::P3,
            "edit must make one strict batch"
        );
        if call.applied().is_some() {
            let before = call.before.contents();
            let after = call.after.contents();
            let mut stored = before.stored.clone();
            if let Some(head) = &mut stored.head {
                head.strict_frontier = head.frontier;
            }
            require!(
                after.stored == stored
                    && after.device_only == judge::apply_edits(&before.device_only, edits),
                judge::P3,
                "edit changed other records or did not apply the device-only edits"
            );
            self.applied(
                AppliedBatch::new(Effect::Edit, edits, call.fate),
                &call.after,
            )?;
        }
        Ok(())
    }

    fn probe(&mut self, menu: &Menu, kind: Call, log: &mut Option<String>) -> Judged {
        let handle = Handle {
            installation: menu.setup.installation,
            number: 1,
        };
        let (intent, edits) = &menu.intents[0];
        self.check_probe(
            kind,
            |owner| match kind {
                Call::FirstView => observed(owner.first_view()),
                Call::Certify => observed(owner.certify()),
                Call::Act => observed(owner.act(intent, edits)),
                Call::Dismiss => observed(owner.dismiss(handle, &menu.dismiss_edit)),
                Call::Install => observed(owner.install(&[])),
                Call::Poll => observed(owner.poll(handle)),
                Call::Writes => observed(owner.writes()),
                Call::Window => observed(owner.window()),
                Call::Request => observed(owner.request()),
                Call::Edit => observed(owner.edit(&menu.dismiss_edit)),
                Call::EditEmpty => observed(owner.edit(&[])),
            },
            log,
        )
    }

    pub(crate) fn check_probe(
        &mut self,
        kind: Call,
        call: impl FnOnce(&mut ClientOwner<C>) -> Observed,
        log: &mut Option<String>,
    ) -> Judged {
        let stage = self.stage();
        let before = self.port();
        let Partition::Live { calls, owner, .. } = &mut self.partition else {
            unreachable!("a probe has a live owner");
        };
        let start = calls.count();
        let answer = call(owner);
        let count = calls.count() - start;
        format_call(log, || format!("{kind:?} on {stage:?} owner -> {answer:?}"));
        judge_probe(stage, kind, answer, &before, &self.port())?;
        if matches!(answer, Observed::Lost | Observed::Uncertified) {
            let sentence = if stage == Stage::Fenced {
                judge::P10
            } else {
                UNCERTIFIED
            };
            require!(count == 0, sentence,
                "{kind:?} on a {stage:?} owner returned {answer:?} after {count} calls into the logic"
            );
        }
        Ok(())
    }
}

pub(crate) struct Invocation<T, R> {
    answer: Result<T, CallError<StoreFailure, R>>,
    before: ModelPort,
    after: ModelPort,
    attempt: Option<Attempt>,
    fate: Fate,
}

impl<T, R> Invocation<T, R> {
    fn only_returned(&self) -> bool {
        self.attempt.is_none_or(|attempt| attempt.refused)
    }

    fn strict(&self) -> Option<bool> {
        self.attempt.map(|attempt| attempt.strict)
    }

    fn applied(&self) -> Option<Attempt> {
        self.attempt.filter(|attempt| attempt.applied())
    }

    fn written(&self) -> Option<&Contents> {
        self.applied().map(|_| self.after.contents())
    }
}

pub(crate) fn judge_recertify(
    before: &ModelPort,
    attempt: Option<Attempt>,
    answer: &Result<u64, CallError<StoreFailure, WrongPeer>>,
) -> Judged {
    let last = before.contents().stored.last_saved();
    require!(
        *answer == Ok(last) && attempt.is_none(),
        judge::RECERTIFY,
        "recertify answered {answer:?}, attempted {attempt:?}; expected L = {last} without a commit"
    );
    Ok(())
}

pub(crate) fn judge_refused_owner<C: Core, P: Port, O: CoreCalls>(
    before: &Owner<C, P, O>,
    after: &Owner<C, P, O>,
) -> Judged
where
    P::Error: PartialEq,
{
    require!(
        after.first_view() != Err(CallError::LostAuthority)
            || before.first_view() == Err(CallError::LostAuthority),
        judge::REFUSED_AUTHORITY,
        "the owner was fenced after too large"
    );
    let handle = Handle {
        installation: [0; 16],
        number: 0,
    };
    require!(
        after.first_view() == before.first_view()
            && after.poll(handle) == before.poll(handle)
            && after.writes() == before.writes()
            && after.window() == before.window()
            && after.request() == before.request(),
        judge::P2_NONE,
        "too large changed the owner's form or certification as seen through its reads"
    );
    Ok(())
}

pub(crate) fn judge_fate<T, R>(
    before: &ModelPort,
    after: &ModelPort,
    fate: Fate,
    answer: &Result<T, CallError<StoreFailure, R>>,
) -> Result<Option<Attempt>, Refusal> {
    if before.attempt == after.attempt {
        require!(
            matches!(answer, Ok(_) | Err(CallError::Refused(_))) && before.history == after.history,
            judge::P2_NONE,
            "the owner reported a store outcome without a store call"
        );
        return Ok(None);
    }
    let attempt = after
        .attempt
        .expect("a commit attempt is recorded by the model");
    let previous = before.attempt.map_or(0, |attempt| attempt.serial);
    require!(
        attempt.serial == previous + 1,
        judge::P2_NONE,
        "the owner tried more than one batch"
    );
    require!(
        attempt.fate == fate,
        judge::P2_NONE,
        "port returned {:?} for scheduled fate {fate:?}",
        attempt.fate
    );
    if attempt.refused {
        require!(
            matches!(answer, Err(CallError::TooLarge)) && before.history == after.history,
            judge::P2_NONE,
            "a batch the port could not hold did not answer too large with the store unchanged"
        );
        return Ok(Some(attempt));
    }
    match fate {
        Fate::Returned => require!(
            answer.is_ok(),
            judge::P2_NONE,
            "owner did not report an applied batch as successful"
        ),
        Fate::Busy => require!(
            matches!(answer, Err(CallError::Busy)),
            judge::P2_NONE,
            "owner did not return busy for a definitely absent batch"
        ),
        Fate::Failed => require!(
            matches!(answer, Err(CallError::Store(StoreFailure::Injected))),
            judge::P10,
            "owner did not return the store's failure"
        ),
        Fate::AppliedLost | Fate::NotAppliedLost => require!(
            matches!(answer, Err(CallError::Unknown { .. })),
            judge::P2_NONE,
            "owner reported saved or refused after the port returned unknown"
        ),
    }
    require!(
        attempt.applied() || before.history == after.history,
        judge::P2_NONE,
        "an absent or refused batch changed the store"
    );
    Ok(Some(attempt))
}

pub(crate) fn judge_admission<T, R>(
    before: &ModelPort,
    after: &ModelPort,
    answer: &Result<T, CallError<StoreFailure, R>>,
    sentence: &'static str,
) -> Judged {
    let Err(CallError::InvalidBatch(rule) | CallError::Store(StoreFailure::InvalidBatch(rule))) =
        answer
    else {
        return Ok(());
    };
    let calls = after.attempt.map_or(0, |a| a.serial) - before.attempt.map_or(0, |a| a.serial);
    require!(
        calls == 0,
        judge::P2_NONE,
        "inadmissible batch (rule {}: {rule:?}) reached the port; port calls: {calls}",
        rule.rule()
    );
    let sentence = match *rule {
        Inadmissible::Position {
            expected,
            actual,
            next,
        } if expected == actual && next < actual => judge::P8_MONO,
        _ => sentence,
    };
    Err(refusal(
        sentence,
        format!(
            "inadmissible batch (rule {}: {rule:?}); port calls: {calls}",
            rule.rule()
        ),
    ))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Observed {
    Success,
    Uncertified,
    Lost,
    InvalidBatch(Inadmissible),
    Other,
}

pub(crate) fn observed<T, R>(answer: Result<T, CallError<StoreFailure, R>>) -> Observed {
    match answer {
        Ok(_) => Observed::Success,
        Err(CallError::Uncertified) => Observed::Uncertified,
        Err(CallError::LostAuthority) => Observed::Lost,
        Err(CallError::InvalidBatch(rule) | CallError::Store(StoreFailure::InvalidBatch(rule))) => {
            Observed::InvalidBatch(rule)
        }
        Err(_) => Observed::Other,
    }
}

pub(crate) fn judge_probe(
    stage: Stage,
    call: Call,
    got: Observed,
    before: &ModelPort,
    after: &ModelPort,
) -> Judged {
    let (want, sentence) = if stage == Stage::Fenced {
        (Observed::Lost, judge::P10)
    } else if call == Call::FirstView {
        (Observed::Success, UNCERTIFIED)
    } else {
        (Observed::Uncertified, UNCERTIFIED)
    };
    if let Observed::InvalidBatch(rule) = got {
        return judge_admission::<(), ()>(
            before,
            after,
            &Err(CallError::InvalidBatch(rule)),
            sentence,
        );
    }
    require!(
        before.loads == after.loads,
        sentence,
        "{call:?} loaded the port on a {stage:?} owner"
    );
    require!(
        before.attempt == after.attempt && before.history == after.history,
        sentence,
        "{call:?} tried to commit on a {stage:?} owner"
    );
    require!(
        want == got,
        sentence,
        "{call:?} on a {stage:?} owner gave {got:?}, expected {want:?}"
    );
    Ok(())
}

fn refusal_reason<T, R: Copy>(answer: &Result<T, CallError<StoreFailure, R>>) -> Option<R> {
    match answer {
        Err(CallError::Refused(reason)) => Some(*reason),
        _ => None,
    }
}

pub(crate) fn judge_open_other<C>(
    before: &ModelPort,
    answer: Result<ClientOwner<C>, (ModelPort, CallError<StoreFailure, WrongPeer>)>,
    log: &mut Option<String>,
) -> Result<ModelPort, Refusal> {
    let Err((port, CallError::Refused(WrongPeer))) = answer else {
        return Err(refusal(
            judge::OPEN_CALL_PEER,
            "open under another incarnation did not answer wrong peer".into(),
        ));
    };
    require!(
        port.history == before.history && port.attempt == before.attempt,
        judge::P2_NONE,
        "wrong-peer open changed the store or attempted a batch"
    );
    format_call(log, || {
        "open under another incarnation -> wrong peer".into()
    });
    Ok(port)
}

fn refusal(sentence: &'static str, detail: String) -> Refusal {
    Refusal {
        promise: judge::promise_of(sentence),
        sentence,
        detail,
    }
}

fn format_call(log: &mut Option<String>, message: impl FnOnce() -> String) {
    if let Some(log) = log {
        log.push_str(&message());
    }
}
