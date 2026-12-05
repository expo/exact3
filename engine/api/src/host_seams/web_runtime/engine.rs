//! Lightweight [`crate::Engine`] adapter over [`WebRunner`] for web test suites
//! (LLP 1210.004 D4).

use super::dom::WebDom;
use super::eval::WebRunner;
use super::events::{ControlValue, WebEvent};
use crate::host_seams::request::{FailureKind as HostFailure, Outcome, Response};
use crate::host_seams::router::{routing, Routing};
use crate::host_seams::source::{DataError, DataSource};
use crate::host_seams::viewport::Viewport as HostViewport;
use crate::{
    Acknowledgement, Answered, CapabilityInfo, Cause, Engine, Event, FailureKind, Kind, Platform,
    Question, Refusal, Reply, Revision, Source, Ticket, Turn, Verdict, Viewport, Work,
};
use exact_plan::{Plan, Value};
use exact_scene::{Facts, Producer, Tables};
use exact_scene_schema::dom::Offer;
use exact_scene_schema::PropId;
use std::collections::{HashSet, VecDeque};
use std::path::{Path, PathBuf};

/// Empty data source whose declared fetches are answered by [`WebRunner`] itself.
#[derive(Debug, Default, Clone, Copy)]
pub struct Declared;

impl DataSource for Declared {
    fn query(&mut self, name: &str, _: &[Value]) -> Result<Value, DataError> {
        Err(DataError::UnknownSource(name.into()))
    }
}

/// Link-set token matching `Interim`'s constructor shape.
#[derive(Debug, Default, Clone, Copy)]
pub struct Links;

impl Links {
    /// All features linked.
    pub const ALL: Self = Self;
}

/// Checked router constructor over `exact-route` / `host_seams::router::routing`.
pub fn checked_router(plan: &Plan) -> Result<Option<Box<dyn Routing>>, String> {
    routing(plan).map_err(|e| format!("{e:?}"))
}

/// Capability token issued for a pending HTTP request on [`WebEngine`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WebCapability {
    /// Request ticket number.
    pub ticket: u64,
    /// Issuing session id.
    pub session: u64,
    /// Request target name.
    pub target: String,
}

/// Lightweight [`Engine`] backed by [`WebRunner<Declared>`].
pub struct WebEngine {
    plan: Plan,
    session: u64,
    viewport: HostViewport,
    runner: Option<WebRunner<Declared>>,
    app_dir: Option<PathBuf>,
    url: String,
    queue: VecDeque<Event>,
    live_tickets: HashSet<u64>,
    consumed_tickets: HashSet<u64>,
    cancelled_tickets: Vec<Ticket>,
    turns: Vec<Turn>,
    producer: Producer,
}

impl WebEngine {
    /// Construct an engine from encoded plan bytes (matching `Interim::from_plan`).
    pub fn from_plan(
        bytes: &[u8],
        session: u64,
        _platform: Box<dyn Platform>,
        viewport: Viewport,
        _links: Links,
    ) -> Result<Self, String> {
        let plan = Plan::decode(bytes).map_err(|e| e.to_string())?;
        Ok(Self::from_decoded_plan(plan, session, viewport))
    }

    /// Construct an engine from an already decoded [`Plan`].
    pub fn from_decoded_plan(plan: Plan, session: u64, viewport: Viewport) -> Self {
        let mut hv = HostViewport::default();
        hv.width = f64::from(viewport.width);
        hv.height = f64::from(viewport.height);
        Self {
            plan,
            session,
            viewport: hv,
            runner: None,
            app_dir: None,
            url: String::new(),
            queue: VecDeque::new(),
            live_tickets: HashSet::new(),
            consumed_tickets: HashSet::new(),
            cancelled_tickets: Vec::new(),
            turns: Vec::new(),
            producer: Producer::new(session.max(1), 1).expect("nonzero session"),
        }
    }

    fn layout_current(&mut self) {
        let offer = Offer::definite(self.viewport.width as f32, self.viewport.height as f32);
        if let Some(runner) = self.runner.as_mut() {
            let roots = runner.kernel().roots();
            for root in roots {
                let _ = runner.kernel_mut().compute_layout(root, offer);
            }
        }
    }

    /// Walk the current settled DOM as full [`Tables`] (matching `Interim::walk`).
    pub fn walk(&mut self) -> Result<Option<Tables>, String> {
        self.layout_current();
        let Some(runner) = self.runner.as_ref() else {
            return Ok(None);
        };
        let visits = runner.router_visits();
        let routes = runner.router_routes();
        let facts = Facts {
            visits: &visits,
            routes: &routes,
            ..Facts::default()
        };
        exact_scene::walk(runner.kernel(), &facts).map(Some)
    }

    /// Attach the app directory (for development provenance lookups).
    pub fn with_app_dir(mut self, dir: PathBuf) -> Self {
        self.app_dir = Some(dir);
        self
    }

    /// App directory, if set.
    pub fn app_dir(&self) -> Option<&Path> {
        self.app_dir.as_deref()
    }

    /// Borrow the underlying [`Plan`].
    pub fn plan(&self) -> &Plan {
        &self.plan
    }

    /// Borrow the active [`WebRunner`], after [`Engine::open`].
    pub fn runner(&self) -> Option<&WebRunner<Declared>> {
        self.runner.as_ref()
    }

    /// Mutably borrow the active [`WebRunner`], after [`Engine::open`].
    pub fn runner_mut(&mut self) -> Option<&mut WebRunner<Declared>> {
        self.runner.as_mut()
    }

    fn drain_queue(&mut self) {
        while let Some(ev) = self.queue.pop_front() {
            let _ = self.dispatch_one(ev);
        }
    }

    fn dispatch_one(&mut self, event: Event) -> Verdict {
        let Some(runner) = self.runner.as_mut() else {
            return Verdict::AppRefused;
        };
        let verdict = match event.clone() {
            Event::Press { node } => match runner.dispatch(node, WebEvent::Press) {
                Ok(()) => Verdict::Accepted,
                Err(_) => Verdict::AppRefused,
            },
            Event::Text { node, text } => {
                match runner.dispatch(node, WebEvent::Change(ControlValue::Text(text))) {
                    Ok(()) => Verdict::Accepted,
                    Err(_) => Verdict::AppRefused,
                }
            }
            Event::Back => match runner.host_back(1) {
                Ok(_) => Verdict::Accepted,
                Err(_) => Verdict::AppRefused,
            },
            Event::Clock { by_ms } => {
                let delta = by_ms.unwrap_or_else(|| runner.timer_due_ms().unwrap_or(0.0));
                let adv = runner.advance(delta);
                if adv.error.is_none() {
                    Verdict::Accepted
                } else {
                    Verdict::AppRefused
                }
            }
            Event::Shown { input, .. } => return self.dispatch_one(*input),
            Event::Scroll { .. } | Event::Observed { .. } => Verdict::Accepted,
            #[cfg(exact_native)]
            Event::Native { .. } | Event::Submit { .. } => Verdict::Accepted,
        };
        if let Some(change) = runner.take_router_change() {
            self.url = change.url;
        }
        self.record_turn(Cause::Event(event), verdict);
        verdict
    }

    fn record_turn(&mut self, cause: Cause, verdict: Verdict) {
        let index = self.turns.len() as u64;
        self.turns.push(Turn {
            index,
            cause,
            reads: Vec::new(),
            writes: Vec::new(),
            verdict,
            released: Vec::new(),
            cancelled: Vec::new(),
            url: self.url.clone(),
            arrival: None,
        });
    }

    fn collect_texts(dom: &WebDom, id: u32, out: &mut Vec<String>) {
        let Some(node) = dom.node(id) else { return };
        if let Some(t) = node.props.str(PropId::Text) {
            out.push(t.to_owned());
        }
        for &child in node.child_ids() {
            Self::collect_texts(dom, child, out);
        }
    }
}

impl Engine for WebEngine {
    type Capability = WebCapability;

    fn info(capability: &Self::Capability) -> CapabilityInfo {
        CapabilityInfo {
            ticket: capability.ticket,
            session: capability.session,
            generation: 0,
            owner: 0,
            kind: Kind::OneShot,
        }
    }

    fn post(&mut self, event: Event) -> Verdict {
        self.queue.push_back(event);
        Verdict::Queued
    }

    fn run(&mut self) -> Verdict {
        let Some(ev) = self.queue.pop_front() else {
            return Verdict::Idle;
        };
        self.dispatch_one(ev)
    }

    fn sync(&mut self, question: Question) -> Result<Answered, Verdict> {
        self.drain_queue();
        let Some(runner) = self.runner.as_ref() else {
            return Err(Verdict::AppRefused);
        };
        match question {
            Question::Find { test_id } => {
                let node = runner
                    .kernel()
                    .find_first_by_test_id(&test_id)
                    .and_then(|key| runner.kernel().node_by_key(key))
                    .map(|n| n.id);
                Ok(Answered::Node(node))
            }
            Question::Text { node } => {
                if runner.kernel().node(node).is_none() {
                    return Err(Verdict::AppRefused);
                }
                let mut out = Vec::new();
                Self::collect_texts(runner.kernel(), node, &mut out);
                Ok(Answered::Texts(out))
            }
            Question::Site { node } => {
                if runner.site_of(node).is_none() {
                    return Err(Verdict::AppRefused);
                }
                Ok(Answered::Site(crate::Site {
                    source: Source {
                        file: 0,
                        start: 0,
                        end: 0,
                    },
                    tokens: Vec::new(),
                }))
            }
            Question::Sources | Question::SetToken { .. } => Ok(Answered::Texts(Vec::new())),
        }
    }

    fn deliver(&mut self, capability: &Self::Capability, reply: Reply) -> Verdict {
        if capability.session != self.session {
            return Verdict::WrongSession;
        }
        if self.consumed_tickets.contains(&capability.ticket) {
            return Verdict::Consumed;
        }
        if !self.live_tickets.remove(&capability.ticket) {
            return Verdict::UnknownCapability;
        }
        self.consumed_tickets.insert(capability.ticket);
        let outcome = match reply {
            Reply::Response {
                status,
                headers,
                body,
            } => Outcome::Response(Response {
                status,
                headers,
                body,
            }),
            Reply::Failed { kind, message } => {
                let mapped = match kind {
                    FailureKind::Network => HostFailure::Network,
                    FailureKind::Timeout => HostFailure::Timeout,
                    FailureKind::Refused | FailureKind::Status | FailureKind::Decode => {
                        HostFailure::Refused
                    }
                };
                Outcome::Failed {
                    kind: mapped,
                    message,
                }
            }
            _ => return Verdict::AppRefused,
        };
        let verdict = match self.runner.as_mut() {
            Some(runner) => match runner.fulfill(capability.ticket, outcome) {
                Ok(()) => {
                    let adv = runner.land_then();
                    if adv.error.is_none() {
                        Verdict::Accepted
                    } else {
                        Verdict::AppRefused
                    }
                }
                Err(_) => Verdict::AppRefused,
            },
            None => Verdict::AppRefused,
        };
        self.record_turn(Cause::Deliver(capability.ticket), verdict);
        verdict
    }

    fn take_work(&mut self) -> Vec<Work<Self::Capability>> {
        let Some(runner) = self.runner.as_mut() else {
            return Vec::new();
        };
        let reqs = runner.take_requests();
        let mut out = Vec::with_capacity(reqs.len());
        for r in reqs {
            self.live_tickets.insert(r.ticket);
            let target = r.target;
            let capability = WebCapability {
                ticket: r.ticket,
                session: self.session,
                target: target.clone(),
            };
            out.push(Work {
                capability,
                target,
                method: r.request.method,
                url: r.request.url,
                headers: r.request.headers,
                body: r.request.body,
                forced: r.forced,
            });
        }
        out
    }

    fn take_cancelled(&mut self) -> Vec<Ticket> {
        std::mem::take(&mut self.cancelled_tickets)
    }

    fn resize(&mut self, viewport: Viewport) -> Verdict {
        if !(viewport.width.is_finite()
            && viewport.width > 0.0
            && viewport.height.is_finite()
            && viewport.height > 0.0
            && viewport.font.is_finite()
            && viewport.font > 0.0)
        {
            return Verdict::AppRefused;
        }
        self.viewport.width = f64::from(viewport.width);
        self.viewport.height = f64::from(viewport.height);
        Verdict::Accepted
    }

    fn acknowledge(&mut self, shown: Acknowledgement) -> Verdict {
        match self.producer.acknowledge(&shown) {
            Ok(()) => Verdict::Accepted,
            Err(_) => Verdict::AppRefused,
        }
    }

    fn refuse(&mut self, _shown: Acknowledgement) -> Verdict {
        self.producer.refused();
        Verdict::Accepted
    }

    fn take_revision(&mut self) -> Result<Option<Revision>, String> {
        self.layout_current();
        let Some(runner) = self.runner.as_ref() else {
            return Ok(None);
        };
        let visits = runner.router_visits();
        let routes = runner.router_routes();
        let facts = Facts {
            visits: &visits,
            routes: &routes,
            ..Facts::default()
        };
        self.producer.publish(runner.kernel(), &facts)
    }

    fn open(&mut self, url: &str) -> Result<String, Refusal> {
        if let Some(runner) = self.runner.as_mut() {
            let _ = runner.host_go(url);
            if let Some(change) = runner.take_router_change() {
                self.url = change.url.clone();
                return Ok(change.url);
            }
            self.url = url.to_owned();
            return Ok(self.url.clone());
        }
        let mut runner = WebRunner::boot(
            self.plan.clone(),
            Declared,
            WebDom::with_monospace(),
            self.viewport.clone(),
            url,
        )
        .map_err(|e| Refusal {
            reason: exact_location::Reason::Table,
            detail: format!("{e:?}"),
            fix: "boot failed",
        })?;
        let canonical = runner
            .take_router_change()
            .map(|c| c.url)
            .unwrap_or_else(|| url.to_owned());
        self.url = canonical.clone();
        self.runner = Some(runner);
        self.record_turn(Cause::Open(canonical.clone()), Verdict::Accepted);
        Ok(canonical)
    }

    fn url(&self) -> String {
        self.url.clone()
    }

    fn turns(&self, from: u64) -> Vec<Turn> {
        self.turns
            .iter()
            .filter(|t| t.index >= from)
            .cloned()
            .collect()
    }
}
