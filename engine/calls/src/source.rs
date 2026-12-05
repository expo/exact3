//! Thin app-call adapter over [`CoreEngine`].
use exact_core_engine::{plain_host, Capability, CoreEngine};
use exact_engine_api::{
    Acknowledgement, Answered, ArmedDeadline, Call, Calls, CapabilityInfo, Deadline, Deadlines,
    Engine, Event, Platform, Question, Refusal, Reply, Revision, SessionActivity, SessionLifecycle,
    ShownIdentity, ShownInput, ShownInputs, Ticket, Turn, Verdict, Viewport, Work,
};
use exact_style_api::metrics::Column;
use std::collections::BTreeMap;
use std::ops::{Deref, DerefMut};

/// Per-session call refusal tracker paired with [`Calling`].
#[derive(Default)]
pub struct AppSources {
    issued: BTreeMap<Ticket, String>,
    refused: BTreeMap<Ticket, String>,
    #[cfg(exact_app_calls)]
    keep_finished: std::cell::Cell<bool>,
    #[cfg(exact_app_calls)]
    ticket_visits: std::cell::Cell<usize>,
}

impl AppSources {
    /// Why the delivery to `ticket` was refused, when its answer did not fit its call.
    pub fn refusal(&self, ticket: Ticket) -> Option<&str> {
        self.refused.get(&ticket).map(String::as_str)
    }

    #[cfg(exact_app_calls)]
    pub fn take_ticket_visits(&self, seed: bool) -> usize {
        self.keep_finished.set(seed);
        self.ticket_visits.take()
    }

    pub(crate) fn record_issued(&mut self, calls: &[Call<Capability>]) {
        for call in calls {
            let ticket = <CoreEngine>::info(&call.capability).ticket;
            self.issued.insert(ticket, call.source.clone());
            #[cfg(exact_app_calls)]
            self.ticket_visits.set(self.ticket_visits.get() + 1);
        }
    }

    pub(crate) fn record_delivery(&mut self, ticket: Ticket, verdict: Verdict, reply: &Reply) {
        #[cfg(exact_app_calls)]
        {
            if self.keep_finished.get() {
                self.ticket_visits
                    .set(self.ticket_visits.get() + self.refused.len() + 1);
            } else {
                self.ticket_visits.set(self.ticket_visits.get() + 1);
            }
        }
        if verdict == Verdict::ReplyRefused {
            let source = self
                .issued
                .get(&ticket)
                .map(String::as_str)
                .unwrap_or("source");
            let why = match reply {
                Reply::Called(Ok(_)) => {
                    format!("{source} answered a value that is not its declared type")
                }
                other => format!("{source} is an app call; {other:?} is not its answer"),
            };
            self.refused.insert(ticket, why);
        }
        if matches!(verdict, Verdict::Accepted | Verdict::Cancelled) {
            self.issued.remove(&ticket);
        }
    }
}

/// Core engine wrapper exposing [`Calls`] alongside [`AppSources`] diagnostics.
pub struct Calling<S = AppSources> {
    engine: CoreEngine,
    source: S,
}

impl<S: Default> Calling<S> {
    pub fn new(
        plan: &[u8],
        session: u64,
        host: Box<dyn Platform>,
        viewport: Viewport,
    ) -> Result<Self, String> {
        let engine =
            CoreEngine::from_plan_bytes(plan, session, plain_host(viewport, host, Column::Web))?;
        Ok(Self {
            engine,
            source: S::default(),
        })
    }

    pub fn from_engine(engine: CoreEngine) -> Self {
        Self {
            engine,
            source: S::default(),
        }
    }

    pub fn source(&self) -> Option<&S> {
        Some(&self.source)
    }

    pub fn into_inner(self) -> CoreEngine {
        self.engine
    }
}

impl<S> Deref for Calling<S> {
    type Target = CoreEngine;
    fn deref(&self) -> &CoreEngine {
        &self.engine
    }
}

impl<S> DerefMut for Calling<S> {
    fn deref_mut(&mut self) -> &mut CoreEngine {
        &mut self.engine
    }
}

pub trait CallTracker {
    fn record_issued(&mut self, calls: &[Call<Capability>]);
    fn record_delivery(&mut self, ticket: Ticket, verdict: Verdict, reply: &Reply);
}

impl CallTracker for AppSources {
    fn record_issued(&mut self, calls: &[Call<Capability>]) {
        AppSources::record_issued(self, calls);
    }
    fn record_delivery(&mut self, ticket: Ticket, verdict: Verdict, reply: &Reply) {
        AppSources::record_delivery(self, ticket, verdict, reply);
    }
}

impl<S: CallTracker> Engine for Calling<S> {
    type Capability = Capability;

    fn info(capability: &Capability) -> CapabilityInfo {
        <CoreEngine>::info(capability)
    }
    fn post(&mut self, event: Event) -> Verdict {
        self.engine.post(event)
    }
    fn run(&mut self) -> Verdict {
        self.engine.run()
    }
    fn sync(&mut self, question: Question) -> Result<Answered, Verdict> {
        self.engine.sync(question)
    }
    fn completions_held(&self) -> bool {
        self.engine.completions_held()
    }
    fn deliver(&mut self, capability: &Capability, reply: Reply) -> Verdict {
        let ticket = <CoreEngine>::info(capability).ticket;
        let snapshot = match &reply {
            Reply::Called(Ok(_)) => Reply::Called(Ok(Vec::new())),
            Reply::Called(Err(e)) => Reply::Called(Err(e.clone())),
            Reply::Response { status, .. } => Reply::Response {
                status: *status,
                headers: Vec::new(),
                body: Vec::new(),
            },
            Reply::Failed { kind, message } => Reply::Failed {
                kind: *kind,
                message: message.clone(),
            },
            Reply::Durable(d) => Reply::Durable(d.clone()),
        };
        let verdict = self.engine.deliver(capability, reply);
        self.source.record_delivery(ticket, verdict, &snapshot);
        verdict
    }
    fn take_work(&mut self) -> Vec<Work<Capability>> {
        self.engine.take_work()
    }
    fn take_cancelled(&mut self) -> Vec<Ticket> {
        self.engine.take_cancelled()
    }
    fn resize(&mut self, viewport: Viewport) -> Verdict {
        self.engine.resize(viewport)
    }
    fn acknowledge(&mut self, shown: Acknowledgement) -> Verdict {
        self.engine.acknowledge(shown)
    }
    fn refuse(&mut self, shown: Acknowledgement) -> Verdict {
        self.engine.refuse(shown)
    }
    fn take_revision(&mut self) -> Result<Option<Revision>, String> {
        self.engine.take_revision()
    }
    fn open(&mut self, url: &str) -> Result<String, Refusal> {
        self.engine.open(url)
    }
    fn url(&self) -> String {
        self.engine.url()
    }
    fn turns(&self, from: u64) -> Vec<Turn> {
        self.engine.turns(from)
    }
    fn next_turn_index(&self) -> u64 {
        self.engine.next_turn_index()
    }
    fn forget_turns(&mut self, before: u64) {
        self.engine.forget_turns(before)
    }
}

impl<S: CallTracker> Calls for Calling<S> {
    fn take_calls(&mut self) -> Vec<Call<Capability>> {
        let calls = self.engine.take_calls();
        self.source.record_issued(&calls);
        calls
    }
}

impl<S: CallTracker> Deadlines for Calling<S> {
    fn live_clock(&mut self, clock: Box<dyn FnMut() -> f64>) -> Verdict {
        self.engine.live_clock(clock)
    }
    fn deadline(&self) -> Option<Deadline> {
        self.engine.deadline()
    }
    fn armed_deadline(&mut self) -> Option<ArmedDeadline> {
        self.engine.armed_deadline()
    }
    fn post_deadline(&mut self, deadline: ArmedDeadline, now_ms: f64) -> Verdict {
        self.engine.post_deadline(deadline, now_ms)
    }
}

impl<S: CallTracker> ShownInputs for Calling<S> {
    fn shown_identity(&mut self) -> ShownIdentity {
        self.engine.shown_identity()
    }
    fn post_shown(
        &mut self,
        identity: ShownIdentity,
        revision: u64,
        generation: u32,
        input: impl Into<ShownInput>,
    ) -> Verdict {
        self.engine
            .post_shown(identity, revision, generation, input)
    }
}

impl<S: CallTracker> SessionLifecycle for Calling<S> {
    fn post_session_activity(&mut self, activity: SessionActivity) -> Verdict {
        self.engine.post_session_activity(activity)
    }
    fn post_viewport(&mut self, viewport: Viewport) -> Verdict {
        self.engine.post_viewport(viewport)
    }
}
