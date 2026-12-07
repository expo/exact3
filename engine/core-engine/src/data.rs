use super::*;
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use crate::no_std_prelude::*;
use exact_core::door::DoorVerdict;
use exact_core::CoreVerdict;
use exact_core_plan::{ActionError, TicketState, WorkCapability};

#[derive(Clone, Debug)]
pub struct Capability {
    record: WorkCapability,
    info: CapabilityInfo,
    stamp: reply_authority::ReplyStamp,
}

impl Capability {
    pub fn info(&self) -> CapabilityInfo {
        self.info.clone()
    }
}

/// What a delivery, a release and a turn record need of the product's sources. A
/// product without sources answers each with nothing, so it links none of them.
pub trait DataPath {
    fn deliver_reply(&mut self, cap: &Capability, reply: Reply) -> Verdict;
    fn issued_deadline(&self) -> Option<Deadline>;
    fn clock_due(&mut self, by_ms: Option<f64>) -> Option<Verdict>;
    #[cfg(not(exact_core_no_std))]
    fn clock_due_armed(
        &mut self,
        arm: &ArmedDeadline,
        end: f64,
        arrival: Option<Arrival>,
    ) -> (Verdict, bool);
    fn live_due(&mut self, arrival_ms: f64);
    fn released_http(&mut self) -> Vec<Work<Capability>>;
    fn released_calls(&mut self) -> Vec<Call<Capability>>;
    fn cancelled_work(&mut self) -> Vec<Ticket>;
    fn work_events(&mut self) -> exact_core_plan::WorkEvents;
}

impl<const EDITS: bool, const ROUTES: bool, const SELECT: u32> DataPath
    for CoreEngine<false, EDITS, ROUTES, SELECT>
{
    fn deliver_reply(&mut self, _: &Capability, _: Reply) -> Verdict {
        Verdict::UnknownCapability
    }
    fn issued_deadline(&self) -> Option<Deadline> {
        if const { SELECT & (exact_core_plan::TIMERS | exact_core_plan::CARRIED) != 0 } {
            self.session_deadline()
        } else {
            None
        }
    }
    fn clock_due(&mut self, by_ms: Option<f64>) -> Option<Verdict> {
        if const { SELECT & (exact_core_plan::TIMERS | exact_core_plan::CARRIED) != 0 } {
            self.run_clock_due(by_ms)
        } else {
            None
        }
    }
    #[cfg(not(exact_core_no_std))]
    fn clock_due_armed(
        &mut self,
        arm: &ArmedDeadline,
        end: f64,
        arrival: Option<Arrival>,
    ) -> (Verdict, bool) {
        if const { SELECT & (exact_core_plan::TIMERS | exact_core_plan::CARRIED) != 0 } {
            self.drive_due_with(end, Some((arm, arrival)))
        } else {
            (Verdict::Accepted, false)
        }
    }
    fn live_due(&mut self, arrival_ms: f64) {
        if const { SELECT & (exact_core_plan::TIMERS | exact_core_plan::CARRIED) != 0 } {
            self.run_live_due(arrival_ms);
        }
    }
    fn released_http(&mut self) -> Vec<Work<Capability>> {
        Vec::new()
    }
    fn released_calls(&mut self) -> Vec<Call<Capability>> {
        Vec::new()
    }
    fn cancelled_work(&mut self) -> Vec<Ticket> {
        Vec::new()
    }
    fn work_events(&mut self) -> exact_core_plan::WorkEvents {
        exact_core_plan::WorkEvents::default()
    }
}

impl<const EDITS: bool, const ROUTES: bool, const SELECT: u32> DataPath
    for CoreEngine<true, EDITS, ROUTES, SELECT>
{
    fn deliver_reply(&mut self, cap: &Capability, reply: Reply) -> Verdict {
        CoreEngine::deliver_reply(self, cap, reply)
    }
    fn issued_deadline(&self) -> Option<Deadline> {
        self.session_deadline()
    }
    fn clock_due(&mut self, by_ms: Option<f64>) -> Option<Verdict> {
        self.run_clock_due(by_ms)
    }
    #[cfg(not(exact_core_no_std))]
    fn clock_due_armed(
        &mut self,
        arm: &ArmedDeadline,
        end: f64,
        arrival: Option<Arrival>,
    ) -> (Verdict, bool) {
        self.drive_due_with(end, Some((arm, arrival)))
    }
    fn live_due(&mut self, arrival_ms: f64) {
        self.run_live_due(arrival_ms);
    }
    fn released_http(&mut self) -> Vec<Work<Capability>> {
        CoreEngine::released_http(self)
    }
    fn released_calls(&mut self) -> Vec<Call<Capability>> {
        Calls::take_calls(self)
    }
    fn cancelled_work(&mut self) -> Vec<Ticket> {
        self.session
            .as_mut()
            .map_or_else(Vec::new, |s| s.take_cancelled())
    }
    fn work_events(&mut self) -> exact_core_plan::WorkEvents {
        self.session
            .as_mut()
            .map_or_else(exact_core_plan::WorkEvents::default, |s| s.work_events())
    }
}

impl<const DATA: bool, const EDITS: bool, const ROUTES: bool, const SELECT: u32>
    CoreEngine<DATA, EDITS, ROUTES, SELECT>
where
    Self: DataPath,
{
    fn session_deadline(&self) -> Option<Deadline> {
        let session = self.session.as_ref()?;
        let (at_ms, _) = session.due()?;
        Some(Deadline {
            at_ms,
            now_ms: session.now(),
            tolerance_ms: 0.,
        })
    }

    fn run_clock_due(&mut self, by_ms: Option<f64>) -> Option<Verdict> {
        let first = self.session_deadline()?;
        if by_ms.is_none() && self.clock.is_some() {
            return None;
        }
        let end = by_ms.map_or(first.at_ms.max(first.now_ms), |delta| first.now_ms + delta);
        if !end.is_finite()
            || end < first.now_ms
            || end > exact_core_plan::MAX_CLOCK
            || first.at_ms > end
        {
            return None;
        }
        let (verdict, halted) = self.drive_due(end);
        if !halted {
            let session = self.session.as_mut().unwrap();
            let remaining = end - session.now();
            if remaining > 0. {
                session
                    .advance(remaining)
                    .expect("validated clock interval");
                self.record(
                    Cause::Event(Event::Clock {
                        by_ms: Some(remaining),
                    }),
                    Verdict::Accepted,
                    Vec::new(),
                );
            }
        }
        Some(verdict)
    }

    fn run_live_due(&mut self, arrival_ms: f64) {
        let Some(first) = self.session_deadline() else {
            return;
        };
        if !(first.at_ms..=exact_core_plan::MAX_CLOCK).contains(&arrival_ms) {
            return;
        }
        let Some(sample) = self.clock.as_mut().map(|clock| clock()) else {
            return;
        };
        let now = if (first.now_ms..=exact_core_plan::MAX_CLOCK).contains(&sample) {
            sample
        } else {
            first.now_ms
        };
        self.drive_due(arrival_ms.min(now));
    }

    fn drive_due(&mut self, end: f64) -> (Verdict, bool) {
        self.drive_due_with(end, None)
    }

    fn drive_due_with(
        &mut self,
        end: f64,
        armed: Option<(&ArmedDeadline, Option<Arrival>)>,
    ) -> (Verdict, bool) {
        let mut result = Verdict::Accepted;
        let mut timer_refused = false;
        let live = self.clock.is_some();
        let mut any_routed = false;
        let mut any_reset = false;
        let mut due_opened = Vec::new();
        let webpage_origin = self.webpage_origin.clone();
        let completed = self
            .session
            .as_mut()
            .unwrap()
            .visit_due(end, |session, at, due| {
                let index = self.forgotten + self.turns.len() as u64;
                let by = (at - session.now()).max(0.);
                session.advance(by).expect("validated clock interval");
                let (verdict, writes) = match session.run_due_at(live, end) {
                    Ok(slots) => {
                        let routed = ROUTES && self.plan.router.is_some_and(|s| slots.contains(&s));
                        if routed {
                            any_routed = true;
                            routing::reproject::<DATA, ROUTES, SELECT>(
                                &self.plan,
                                session,
                                self.viewport,
                                self.dual_screen,
                                self.hinge,
                                &mut self.url,
                                &mut self.entries,
                                &self.covered,
                            );
                        }
                        let (did_reset, opened) =
                            Self::collect_window_commit(session, webpage_origin.as_deref());
                        any_reset |= did_reset;
                        due_opened.extend(opened);
                        self.publication.changed(routed);
                        let writes = slots
                            .into_iter()
                            .map(|id| {
                                journal::write(
                                    &self.plan,
                                    id,
                                    session.slot(id).expect("committed slot"),
                                )
                            })
                            .collect();
                        (Verdict::Accepted, writes)
                    }
                    Err(error) => {
                        let action = match due {
                            exact_core_plan::Due::Then(i) => self.plan.mutations[i].then,
                            exact_core_plan::Due::Queue(_) => None,
                            exact_core_plan::Due::Timer(i) => {
                                timer_refused = true;
                                Some(self.plan.timers[i].action)
                            }
                            exact_core_plan::Due::LiveTime => None,
                        };
                        let (reason, verdict) = refusal::Reason::delivery(action, error);
                        self.refused.push((index, reason));
                        if result == Verdict::Accepted {
                            result = verdict;
                        }
                        (verdict, Vec::new())
                    }
                };
                let (cause, arrival) = match armed {
                    Some((arm, arrival)) => (
                        Cause::ClockFired(Box::new(ClockFiring {
                            arm: *arm,
                            now_ms: at,
                            step: Some(ClockStep {
                                scheduled_ms: Some(at),
                                by_ms: by,
                            }),
                            live: None,
                            arrival,
                        })),
                        arrival,
                    ),
                    None => (Cause::Event(Event::Clock { by_ms: Some(by) }), None),
                };
                journal::record_with_arrival(
                    &mut self.turns,
                    index,
                    &self.url,
                    cause,
                    verdict,
                    writes,
                    session.take_work_events(),
                    arrival,
                );
                verdict == Verdict::Accepted
            });
        self.apply_window_commit(any_routed, any_reset, due_opened);
        if !completed && result == Verdict::Accepted {
            result = Verdict::CommitRefused;
        }
        (result, !completed || timer_refused)
    }
}

impl<const EDITS: bool, const ROUTES: bool, const SELECT: u32>
    CoreEngine<true, EDITS, ROUTES, SELECT>
{
    pub(super) fn capability(&mut self, record: WorkCapability) -> Capability {
        let (info, stamp) = self
            .reply_epoch
            .as_mut()
            .expect("selected data carrier")
            .issue_for_owner(self.scene.session(), record.ticket(), record.ticket());
        Capability {
            record,
            info,
            stamp,
        }
    }

    pub(super) fn deliver_reply(&mut self, cap: &Capability, reply: Reply) -> Verdict {
        let ticket = cap.record.ticket();
        let (verdict, writes) = self.land_reply(cap, reply);
        #[cfg(test)]
        if verdict == Verdict::CommitRefused && self.seed == crate::Seed::RefusalDropsProjection {
            self.last = None;
        }
        #[cfg(all(test, not(exact_native)))]
        match (self.seed, verdict, &mut self.last) {
            (crate::Seed::RefusalForgetsRoot, Verdict::CommitRefused, Some(last)) => {
                last.rows.remove(self.sites.roots[0]);
            }
            (crate::Seed::SpentDropsProjection, Verdict::Consumed, last) => *last = None,
            _ => {}
        }
        self.record(Cause::Deliver(ticket), verdict, writes);
        verdict
    }

    pub(super) fn released_http(&mut self) -> Vec<Work<Capability>> {
        let work = self
            .session
            .as_mut()
            .map_or_else(Vec::new, |s| s.take_http());
        work.into_iter()
            .map(|issued| Work {
                capability: self.capability(issued.capability),
                target: issued.work.target,
                method: issued.work.request.method,
                url: issued.work.request.url,
                headers: issued.work.request.headers,
                body: issued.work.request.body,
                forced: issued.work.forced,
            })
            .collect()
    }

    fn land_reply(&mut self, cap: &Capability, reply: Reply) -> (Verdict, Vec<Write>) {
        let mut writes = Vec::new();
        let empty = |verdict| (verdict, Vec::new());
        if cap.info.session != self.scene.session() {
            return empty(Verdict::WrongSession);
        }
        let (Some(session), Some(epoch)) = (&mut self.session, &self.reply_epoch) else {
            return empty(Verdict::StaleGeneration);
        };
        let verdict = epoch.admit(self.scene.session(), &cap.info, &cap.stamp, |ticket| {
            let verdict = match session.work_state(cap.record) {
                TicketState::Live => Verdict::Queued,
                TicketState::Consumed => Verdict::Consumed,
                TicketState::Cancelled => Verdict::Cancelled,
                TicketState::Unknown => return None,
            };
            Some((ticket, verdict))
        });
        if verdict != Verdict::Queued {
            return empty(verdict);
        }
        let http = session.is_http(cap.record);
        use exact_core_plan::{WorkFailure, WorkTarget};
        let target = session.work_target(cap.record).expect("admitted ticket");
        let (source, resource) = match target {
            WorkTarget::Resource(index) => (self.plan.resources[index].source, Some(index)),
            WorkTarget::Member { family, .. } => (self.plan.resources[family].source, None),
            WorkTarget::Mutation { source, .. } => (source, None),
        };
        let source = self.plan.str(source);
        let mut invalid = false;
        let answer = match (http, reply) {
            (true, Reply::Response { status, body, .. }) if (200..300).contains(&status) => session
                .decode_http(cap.record, &body)
                .ok_or_else(|| session.body_failure(target, &body)),
            (true, Reply::Response { status, .. }) => {
                let row = self.plan.fetch_named(source).expect("declared HTTP source");
                Err(WorkFailure::new(
                    "error",
                    &format!("{source}: HTTP {status} from {}", self.plan.str(row.origin)),
                    "",
                ))
            }
            (true, Reply::Failed { kind, message }) => {
                let code = match kind {
                    FailureKind::Network => "offline",
                    FailureKind::Timeout => "timeout",
                    FailureKind::Refused => "refused",
                    FailureKind::Status | FailureKind::Decode => "error",
                };
                Err(WorkFailure::new(code, &message, ""))
            }
            (false, Reply::Called(Err(error))) => {
                Err(WorkFailure::new("error", &error.message, ""))
            }
            (false, Reply::Called(Ok(bytes))) => {
                let ty = session
                    .call_type(cap.record)
                    .expect("live source signature");
                match exact_plan::Value::from_bytes(&bytes) {
                    Ok(value) if value.conforms(&self.plan, ty) => Ok(value),
                    other => {
                        invalid = true;
                        let seen = other.map_or_else(
                            |e| e.to_string(),
                            |v| {
                                let mut text = String::new();
                                exact_core_plan::untyped(&v, &mut text);
                                text
                            },
                        );
                        Err(WorkFailure::new(
                            "error",
                            &format!(
                                "{source} answered a value that is not its declared type: {seen}"
                            ),
                            "",
                        ))
                    }
                }
            }
            (_, other) => {
                invalid = true;
                let why = if !http {
                    format!("{source} is an app call; {other:?} is not its answer")
                } else {
                    match other {
                        Reply::Called(_) => "an app call's answer was delivered to HTTP work",
                        Reply::Durable(_) => "a durable completion was delivered to HTTP work",
                        _ => "a canvas draw's answer was delivered to HTTP work",
                    }
                    .into()
                };
                Err(WorkFailure::new("error", &why, ""))
            }
        };
        let value = answer.as_ref().ok().cloned();
        let now = self.clock.as_mut().map(|clock| clock());
        let receipt = match session.deliver_answer_at(cap.record, answer, now) {
            Ok(receipt) => receipt,
            Err(error) if matches!(session.work_state(cap.record), TicketState::Live) => {
                return empty(match error {
                    ActionError::Core(CoreVerdict::Door(DoorVerdict::Suspended)) => {
                        Verdict::Suspended
                    }
                    ActionError::Core(CoreVerdict::Door(_)) => Verdict::UnknownCapability,
                    _ => Verdict::QueueFull,
                });
            }
            Err(error) => {
                let (reason, _) = refusal::Reason::delivery(None, error);
                self.refused.push((self.recorded(), reason));
                return empty(if invalid {
                    Verdict::ReplyRefused
                } else {
                    Verdict::CommitRefused
                });
            }
        };
        for &slot in &receipt.writes {
            writes.push(journal::write(
                &self.plan,
                slot,
                session.slot(slot).expect("committed slot"),
            ));
        }
        if let Some(answer) = value.as_ref().filter(|_| !http && receipt.answer_committed) {
            let landed = match target {
                WorkTarget::Member { family, .. } => {
                    session.member_call_write(family).map(|v| (family, v))
                }
                _ => resource.map(|i| (i, answer)),
            };
            if let Some((index, value)) = landed {
                let mut text = String::new();
                exact_core_plan::untyped(value, &mut text);
                writes.push(Write {
                    slot: self.plan.str(self.plan.resources[index].name).into(),
                    value: text,
                    source: None,
                });
            }
        }
        let routed =
            ROUTES && (self.plan.router).is_some_and(|slot| receipt.writes.contains(&slot));
        if routed {
            routing::reproject::<true, ROUTES, SELECT>(
                &self.plan,
                session,
                self.viewport,
                self.dual_screen,
                self.hinge,
                &mut self.url,
                &mut self.entries,
                &self.covered,
            );
        }
        let (did_reset, opened) =
            Self::collect_window_commit(session, self.webpage_origin.as_deref());
        self.publication.changed(routed);
        self.apply_window_commit(routed, did_reset, opened);
        let verdict = receipt
            .refused
            .map_or(Verdict::Accepted, |(action, error)| {
                let (reason, verdict) = refusal::Reason::delivery(action, error);
                self.refused.push((self.recorded(), reason));
                verdict
            });
        let verdict = if invalid {
            Verdict::ReplyRefused
        } else {
            verdict
        };
        (verdict, writes)
    }

    /// Transactionally update host-owned facts (`exactTime`, `exactDelivery`,
    /// `exactActivities`, `exactSurface`, and `<time datetime=...>` context) and
    /// re-settle any observing resources or live time elements.
    pub fn update_host_facts(
        &mut self,
        update: impl FnOnce(&mut exact_core_plan::host_facts::HostFacts),
    ) -> Verdict {
        let mut next = self
            .host_facts
            .as_deref()
            .or_else(|| self.session.as_ref().and_then(|s| s.host_facts()))
            .cloned()
            .unwrap_or_default();
        update(&mut next);
        let Some(session) = self.session.as_mut() else {
            self.host_facts = Some(Box::new(next));
            return Verdict::Accepted;
        };
        match session.update_host_facts(next.clone()) {
            Ok(changed) => {
                self.host_facts = Some(Box::new(next));
                if changed {
                    self.publication.changed(false);
                }
                Verdict::Accepted
            }
            Err(_) => Verdict::CommitRefused,
        }
    }

    /// Update or clear one `exactSurface(name)` JSON record.
    pub fn set_surface_record(&mut self, name: &str, json: Option<&str>) -> Verdict {
        self.update_host_facts(|facts| match json {
            Some(text) => {
                facts.surfaces.insert(name.into(), text.into());
            }
            None => {
                facts.surfaces.remove(name);
            }
        })
    }

    /// Update the wall-clock origin (`exactTime`).
    pub fn set_time(&mut self, epoch_at_zero: f64, utc_offset: f64) -> Verdict {
        if !(epoch_at_zero.is_finite()
            && epoch_at_zero >= 0.0
            && utc_offset.is_finite()
            && utc_offset.abs() <= 18.0 * 60.0)
        {
            return Verdict::AppRefused;
        }
        self.update_host_facts(|facts| {
            facts.epoch_at_zero = epoch_at_zero;
            facts.utc_offset = utc_offset;
        })
    }

    /// Update locale, time zone, and launch seed (`exactTime`).
    pub fn set_place(
        &mut self,
        locale: &str,
        format_locale: &str,
        time_zone: &str,
        seed: f64,
    ) -> Verdict {
        let whole_seed = exact_core_plan::vocab::f64_fract_is_zero(seed);
        if !(seed.is_finite() && seed >= 0.0 && whole_seed) {
            return Verdict::AppRefused;
        }
        self.update_host_facts(|facts| {
            facts.locale = locale.into();
            facts.format_locale = format_locale.into();
            facts.resolved_locale = locale.into();
            facts.time_zone = time_zone.into();
            facts.seed = seed;
        })
    }

    /// Update delivery metadata (`exactDelivery`).
    pub fn set_delivery(
        &mut self,
        delivery: exact_core_plan::host_facts::DeliveryFacts,
    ) -> Verdict {
        self.update_host_facts(|facts| facts.delivery = delivery)
    }

    /// Update activity linkage and live snapshot JSON (`exactActivities`).
    pub fn set_activities(&mut self, linked: bool, json: Option<&str>) -> Verdict {
        self.update_host_facts(|facts| {
            facts.activities_linked = linked;
            facts.activities_json = json.map(Into::into);
        })
    }
}

impl<const EDITS: bool, const ROUTES: bool, const SELECT: u32> Calls
    for CoreEngine<true, EDITS, ROUTES, SELECT>
{
    fn take_calls(&mut self) -> Vec<Call<Self::Capability>> {
        let calls = self
            .session
            .as_mut()
            .map_or_else(Vec::new, |s| s.take_calls());
        calls
            .into_iter()
            .map(|issued| Call {
                capability: self.capability(issued.capability),
                target: issued.call.target,
                source: issued.call.source,
                args: issued.call.args,
            })
            .collect()
    }
}
