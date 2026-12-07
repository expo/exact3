//! The engine's side: every app source answers `Later` (LLP 1172.005 step 7), its call leaves
//! as work for the host's carrier, and its value lands through the door, checked against the
//! source row's type.
use exact_engine_api::{Call, CallFailure, CallFailureKind, Reply, Ticket, Verdict, Write};
use exact_engine_interim::{http, Answering, Application, Capability, TicketHistory};
use exact_plan::{Plan, Value};
use exact_runner::{
    agent, Answer, DataError, DataSource, FailureKind, Outcome, Request, RequestOut, Response,
    Runner, Store,
};
use std::collections::BTreeMap;

#[derive(Default)]
pub struct AppSources {
    token: u64,
    /// Asked in a turn and not yet handed out, by continuation token.
    asked: BTreeMap<u64, (String, Vec<u8>)>,
    /// Handed out and not yet answered: the source and target, by ticket.
    issued: BTreeMap<Ticket, (String, String)>,
    released: Vec<Call<Capability>>,
    /// The checked answer the runner's parse takes, set just before the runner hears it.
    landing: Option<Result<Value, DataError>>,
    /// Targets a value landed in, since the turn's record last read them.
    landed: Vec<String>,
    refused: BTreeMap<Ticket, String>,
    finished: BTreeMap<Ticket, Verdict>,
    #[cfg(exact_app_calls)]
    keep_finished: std::cell::Cell<bool>,
    #[cfg(exact_app_calls)]
    ticket_visits: std::cell::Cell<usize>,
}

impl TicketHistory for AppSources {
    fn finished_ticket(&mut self, ticket: Ticket, verdict: Verdict) {
        if verdict == Verdict::Cancelled {
            self.issued.remove(&ticket);
        }
        self.finished.insert(ticket, verdict);
    }
    fn ticket_verdict(&self, ticket: Ticket) -> Option<Verdict> {
        self.finished.get(&ticket).copied()
    }
    #[cfg(exact_app_calls)]
    fn keep_finished_tickets(&self) -> bool {
        self.keep_finished.get()
    }

    #[cfg(exact_app_calls)]
    fn visit_ticket(&self) {
        self.ticket_visits.set(self.ticket_visits.get() + 1);
    }
}

impl Application for AppSources {
    fn wrote_from<S: DataSource>(
        runner: &mut Runner<S>,
        application: fn(&mut S) -> &mut Self,
        verdict: Verdict,
        writes: &mut Vec<Write>,
    ) {
        let source = application(runner.data());
        source.landing = None;
        let targets = std::mem::take(&mut source.landed);
        write_landed(runner, verdict, targets, writes);
    }
}

impl AppSources {
    #[cfg(exact_app_calls)]
    pub fn take_ticket_visits(&self, seed: bool) -> usize {
        self.keep_finished.set(seed);
        self.ticket_visits.take()
    }

    /// Why the delivery to `ticket` was refused, when its answer did not fit its call.
    pub fn refusal(&self, ticket: Ticket) -> Option<&str> {
        self.refused.get(&ticket).map(String::as_str)
    }
    /// The runner's parse fails the target with `why`, and the commit is refused.
    fn refuse(&mut self, ticket: Ticket, why: String) -> String {
        self.landing = Some(Err(DataError::Interface(why.clone())));
        self.refused.insert(ticket, why.clone());
        why
    }
}

impl DataSource for AppSources {
    fn query(&mut self, name: &str, _: &[Value]) -> Result<Value, DataError> {
        let why = format!("{name} answers only as a call: the engine runs no app code");
        Err(DataError::UnknownSource(why))
    }
    fn answer(&mut self, _: &mut Store, source: &str, args: &[Value]) -> Result<Answer, DataError> {
        self.token += 1;
        let args = Value::list(args.to_vec()).to_bytes();
        self.asked.insert(self.token, (source.into(), args));
        Ok(Answer::Later(Request::continuation(self.token)))
    }
    fn parse(
        &mut self,
        _: &mut Store,
        source: &str,
        _: &[Value],
        _: Outcome,
    ) -> Result<Answer, DataError> {
        let landed = self.landing.take();
        let missing = || Err(DataError::Interface(format!("{source}: no answer landed")));
        landed.unwrap_or_else(missing).map(Answer::Now)
    }
    fn discard(&mut self, token: u64) {
        self.asked.remove(&token);
    }
}

impl Answering for AppSources {
    type Clock = ();
    const CALLS: bool = true;
    fn fresh() -> Self {
        Self::default()
    }
    fn issued(&mut self, out: &RequestOut, capability: &Capability) -> bool {
        let asked = out.request.continuation.and_then(|t| self.asked.remove(&t));
        let Some((source, args)) = asked else {
            return false;
        };
        self.issued
            .insert(out.ticket, (source.clone(), out.target.clone()));
        self.released.push(Call {
            capability: capability.clone(),
            target: out.target.clone(),
            source,
            args,
        });
        true
    }
    fn canonical_source(
        &self,
        ticket_map: &BTreeMap<u64, u64>,
        out: &mut Vec<u8>,
        _opaque: &mut Vec<&'static str>,
        boundary_violations: &mut Vec<&'static str>,
    ) {
        let AppSources {
            token,
            asked,
            issued,
            released,
            landing,
            landed,
            refused,
            finished,
            #[cfg(exact_app_calls)]
            keep_finished,
            #[cfg(exact_app_calls)]
            ticket_visits,
        } = self;
        let _ = (token, finished);
        #[cfg(exact_app_calls)]
        let _ = (keep_finished, ticket_visits);
        if !asked.is_empty() || landing.is_some() || !landed.is_empty() {
            boundary_violations.push("AppSources.inflight");
        }
        out.extend_from_slice(&(issued.len() as u64).to_le_bytes());
        let mut live: Vec<(u64, &str, &str)> = issued
            .iter()
            .map(|(&t, (src, tgt))| {
                (
                    ticket_map.get(&t).copied().unwrap_or(t),
                    src.as_str(),
                    tgt.as_str(),
                )
            })
            .collect();
        live.sort_by_key(|(ct, _, _)| *ct);
        for (ct, src, tgt) in live {
            out.extend_from_slice(&ct.to_le_bytes());
            out.extend_from_slice(&(src.len() as u64).to_le_bytes());
            out.extend_from_slice(src.as_bytes());
            out.extend_from_slice(&(tgt.len() as u64).to_le_bytes());
            out.extend_from_slice(tgt.as_bytes());
        }
        out.extend_from_slice(&(released.len() as u64).to_le_bytes());
        for call in released {
            let raw_ticket = exact_engine_interim::Interim::info(&call.capability).ticket;
            let ct = ticket_map.get(&raw_ticket).copied().unwrap_or(raw_ticket);
            out.extend_from_slice(&ct.to_le_bytes());
            out.extend_from_slice(&(call.target.len() as u64).to_le_bytes());
            out.extend_from_slice(call.target.as_bytes());
            out.extend_from_slice(&(call.source.len() as u64).to_le_bytes());
            out.extend_from_slice(call.source.as_bytes());
            out.extend_from_slice(&(call.args.len() as u64).to_le_bytes());
            out.extend_from_slice(&call.args);
        }
        let mut live_refused: Vec<(u64, &str)> = refused
            .iter()
            .filter(|(t, _)| issued.contains_key(t))
            .map(|(&t, why)| (ticket_map.get(&t).copied().unwrap_or(t), why.as_str()))
            .collect();
        live_refused.sort_by_key(|(ct, _)| *ct);
        out.extend_from_slice(&(live_refused.len() as u64).to_le_bytes());
        for (ct, why) in live_refused {
            out.extend_from_slice(&ct.to_le_bytes());
            out.extend_from_slice(&(why.len() as u64).to_le_bytes());
            out.extend_from_slice(why.as_bytes());
        }
    }
    fn released(&mut self) -> Vec<Call<Capability>> {
        std::mem::take(&mut self.released)
    }
    fn land(&mut self, plan: &Plan, ticket: Ticket, reply: Reply) -> Result<Outcome, String> {
        let Some((source, target)) = self.issued.remove(&ticket) else {
            return http(reply);
        };
        let (landing, outcome) = match reply {
            Reply::Called(Ok(body)) => {
                let row = plan.sources.iter().find(|s| plan.str(s.name) == source);
                match (row, Value::from_bytes(&body)) {
                    (Some(row), Ok(value)) if value.conforms(plan, row.ty) => {
                        self.landed.push(target);
                        let reply = Response {
                            status: 200,
                            headers: vec![],
                            body,
                        };
                        (Ok(value), Outcome::Response(reply))
                    }
                    (_, value) => {
                        let seen = value.map_or_else(|e| e.to_string(), |v| json(&v));
                        let why = format!(
                            "{source} answered a value that is not its declared type: {seen}"
                        );
                        return Err(self.refuse(ticket, why));
                    }
                }
            }
            Reply::Called(Err(CallFailure { kind, message })) => {
                let error = match kind {
                    CallFailureKind::UnknownSource => DataError::UnknownSource(message.clone()),
                    CallFailureKind::BadArguments => DataError::BadArguments(message.clone()),
                    CallFailureKind::Unavailable => DataError::Unavailable(message.clone()),
                };
                (
                    Err(error),
                    Outcome::Failed {
                        kind: FailureKind::Unsupported,
                        message,
                    },
                )
            }
            other => {
                let why = format!("{source} is an app call; {other:?} is not its answer");
                return Err(self.refuse(ticket, why));
            }
        };
        self.landing = Some(landing);
        Ok(outcome)
    }
    fn wrote(runner: &mut Runner<Self>, verdict: Verdict, writes: &mut Vec<Write>) {
        Self::wrote_from(runner, |source| source, verdict, writes);
    }
}

fn json(value: &Value) -> String {
    let mut out = String::new();
    agent::untyped_json(value, &mut out);
    out
}

#[inline(always)]
fn write_landed<S: DataSource>(
    runner: &Runner<S>,
    verdict: Verdict,
    targets: Vec<String>,
    writes: &mut Vec<Write>,
) {
    if verdict != Verdict::Accepted || targets.is_empty() {
        return;
    }
    let failed = runner.failed_resources();
    for target in targets {
        if failed.iter().any(|(name, _)| *name == target) {
            continue;
        }
        if let Some(value) = runner.resource(&target) {
            let value = json(value);
            writes.push(Write {
                slot: target,
                value,
                source: None,
            });
        }
    }
}

#[path = "account.rs"]
pub(super) mod account;

pub(super) mod captured {
    include!("captured.rs");

    impl<const CLOCK: bool, const SHOWN: bool> Application for CapturedAppSources<CLOCK, SHOWN>
    where
        CapturedInputs<CLOCK, SHOWN>: Answering,
    {
        fn wrote_from<S: DataSource>(
            runner: &mut Runner<S>,
            application: fn(&mut S) -> &mut Self,
            verdict: Verdict,
            writes: &mut Vec<Write>,
        ) {
            let source = &mut application(runner.data()).0;
            source.landing = None;
            let targets = std::mem::take(&mut source.landed);
            write_landed(runner, verdict, targets, writes);
        }
    }
}
