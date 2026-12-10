//! The check every host passes (LLP 1172.025 A2a). It drives the notes slice on a host
//! through its records and, as the reference, on the session's own engine through the
//! session's API, and compares URL, texts, requests (every field but the capability, the
//! body byte for byte), cancellations, verdicts and revisions after every step. Then it
//! relaunches the host, which must come back as launched, replays the journal through the
//! same records, which must reach the same state, and closes it. Before the relaunch it
//! takes a token edit's round trip ([`round_trip`]) and a typed edit's ([`typed`]), so the
//! replay carries both.
//!
//! The steps are `apps/notes/slice.toml`'s, each taken whose every input is a host record
//! (an open, a press, a typing, a Back, a reply, an inspection); a step with any other input
//! (presentation, platform observations, token edits) is the engine's and is skipped. The
//! check reads a host only through [`Host`], so every carrier runs it as it is.
//!
//! - **Revisions.** A host states its engine's revision numbers. The reference presents
//!   each revision as each record ends, so over a step its numbers advance the most any
//!   host's can before native geometry: where it publishes, the host's applied revision
//!   advances by at least one and no more than the reference's, plus one on an iOS URL
//!   change for UIKit's reported bar insets. A no-op advances none. No answer's applied
//!   or presented revision goes backwards before a relaunch, nor presented passes applied.
//!   A `Replayed` token edit is a relaunch: its revisions must equal an independent fresh
//!   launch replaying the same journal on the edited design, rather than an increment.
//! - **Another session's completion.** At the first reply the host is first handed the
//!   reference's capability for the same request: a session of the same app, so the host
//!   must refuse it as another session's (`WrongSession`) or unknown.
//! - **The platform's path.** The check cannot see a platform. Without a witness, an
//!   answer that says an input went through the platform is unchecked for a host that
//!   declares one. [`conform_with`] takes a witness, a count of the inputs the platform's own
//!   pipeline delivered, read by the carrier's test apart from the host's answers; each
//!   input must move it by one when the answer says the platform's path and by none when it
//!   says the engine. Every host with a platform supplies one.
//! - **Refusals.** A verb the host stated it refuses, refused by name, is recorded as
//!   refused, not as a failure. When it is a verb with an effect (`open`, `press`, `type`,
//!   `back`, `answer`, or `requests`, which names what replies answer), the steps after it
//!   are reported once as not reached, with the verb; a refused `show` leaves texts
//!   uncompared and a refused `reopen` leaves the relaunch and replay unreached. A refusal of
//!   a verb the host did not state, or an answer to one it did, is a failure. A refused
//!   `set-token` leaves the round trip unreached, and a refused `set-style` the typed one.
//! - **Native entry coverage.** The scene identifies covered entries. An iOS text read of
//!   one must refuse it by name; its expected visible text is empty. A successful covered
//!   read, an unnamed refusal or a refusal of a visible entry fails. Other hosts keep their
//!   engine-text comparison.
//! - **The resolved value.** Every observation reads the colour `title-1` presents, on the
//!   host through its `Style` record and on the reference from the scene its engine
//!   published, unless the host refuses `set-token`, which that record serves.
//! - **Token edits.** Either answer is allowed and recorded in [`Report::edits`]. `Kept`
//!   preserves outstanding capabilities; `Replayed` mints new ones, refuses the old ones by
//!   name, and accepts a completion with the new authority. Both preserve URL, texts,
//!   typed drafts and every request field other than replayed capabilities. A refused edit
//!   preserves state, capabilities and revisions.
//! - **The reference** runs on its own copy of the app, so its token edit changes its own
//!   design, and the app's file is what a host must leave as it was.
#![forbid(unsafe_code)]
mod inputs;
mod round_trip;
mod typed;
use exact_engine_api::{Acknowledgement, Answered as Asked, Event, FailureKind, Question};
use exact_scene::{Snapshot, TextColour};
use exact_session::api::{Answer as Said, Op, Unrouted};
use exact_session::client::Client;
use exact_session_host::Through;
use exact_session_host::{Answer, Answered, Applied, Completion, Host, Record, Revisions};
use exact_session_host::{CapabilityInfo as Cap, Diagnostic, Ticket, Verdict, Work};
pub use inputs::conform_inputs;
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Debug;
use std::path::Path;

/// One observation the host answered otherwise than the reference.
#[derive(Debug, PartialEq)]
pub struct Failure {
    pub step: String,
    pub what: &'static str,
    pub host: String,
    pub reference: String,
}

/// A verb the host stated it refuses, refused by name at a step (LLP 1172.025 A4).
#[derive(Debug, PartialEq)]
pub struct Refusal {
    pub step: String,
    pub verb: &'static str,
}

/// The steps not taken because they depend on what a refused verb would have done.
#[derive(Debug, PartialEq)]
pub struct Unreached {
    pub verb: &'static str,
    pub steps: Vec<String>,
}

/// What the check found: none failed means the host conforms, over the steps reached.
#[derive(Debug, Default, PartialEq)]
pub struct Report {
    pub failures: Vec<Failure>,
    pub refused: Vec<Refusal>,
    pub unreached: Vec<Unreached>,
    /// The answer to each round-trip edit, so a caller can require an in-place edit.
    pub edits: Vec<Applied>,
}

/// The inputs (a press, a typing, a Back) the platform's own pipeline has delivered to the
/// app since launch, as the carrier's test counts them, apart from the host's answers.
pub type Witness<'w> = &'w mut dyn FnMut() -> u64;

#[derive(Deserialize)]
struct Slice {
    step: Vec<Step>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Step {
    name: String,
    construction: Option<String>,
    open: Option<String>,
    events: Vec<Input>,
    reply: Option<ReplyTo>,
    inspect: Option<String>,
    work: Vec<Label>,
    shows: BTreeMap<String, Vec<String>>,
    set_token: Option<toml::Value>,
    resize: Option<toml::Value>,
    acknowledge: bool,
    refuse: bool,
    shown: Option<u32>,
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Input {
    Press(String),
    Text(String, String),
    Back(bool),
    /// A platform observation: the engine's, not a record.
    Observed(serde::de::IgnoredAny),
}

#[derive(Deserialize)]
struct ReplyTo {
    to: String,
    status: Option<u16>,
    body: Option<String>,
    failed: Option<String>,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct Label {
    label: String,
}

/// An external event, as the journal keeps it: a reply names the reference's ticket.
#[derive(Clone)]
enum Act {
    Send(Record),
    Reply(Ticket, Completion),
}

/// A step's acts, each reply with the slice's label for its request.
type Acts = Vec<(Act, Option<String>)>;

/// What is read after a step, on either side; requests by order, without capabilities.
/// `None` is a read the host refuses by name, which compares with anything.
#[derive(Debug, PartialEq)]
struct Seen {
    url: String,
    texts: Vec<Option<Vec<String>>>,
    requests: Option<Vec<Work<()>>>,
    style: Option<Option<String>>,
}

impl Seen {
    /// What the host shows otherwise than `want`, by name.
    fn differs(&self, want: &Seen) -> Vec<&'static str> {
        let mut texts = self.texts.iter().zip(&want.texts);
        let texts = texts.any(|(h, w)| h.is_some() && h != w);
        let requests = self.requests.is_some() && self.requests != want.requests;
        let style = self.style.is_some() && self.style != want.style;
        let what = [
            (self.url != want.url, "url"),
            (texts, "texts"),
            (requests, "requests"),
            (style, "style"),
        ];
        what.into_iter().filter(|w| w.0).map(|w| w.1).collect()
    }
}

fn revision_advance(host: u64, reference: u64, native_navigation: bool) -> bool {
    (host == 0) == (reference == 0) && host <= reference + u64::from(native_navigation)
}

/// The step's acts, or `None` when it has an input no host record carries.
fn acts(step: &Step, app: &Path) -> Result<Option<Acts>, String> {
    let engine_only = step.set_token.is_some() || step.resize.is_some() || step.shown.is_some();
    if engine_only
        || step.acknowledge
        || step.refuse
        || step.construction.as_deref() == Some("delivered")
    {
        return Ok(None);
    }
    let mut acts: Acts = step
        .open
        .iter()
        .map(|u| (Act::Send(Record::Open(u.clone())), None))
        .collect();
    for input in &step.events {
        acts.push((
            Act::Send(match input {
                Input::Press(id) => Record::Press(id.clone()),
                Input::Text(id, text) => Record::Type {
                    test_id: id.clone(),
                    text: text.clone(),
                },
                Input::Back(true) => Record::Back,
                Input::Back(false) => return Err("slice.toml: write back = true".into()),
                Input::Observed(_) => return Ok(None),
            }),
            None,
        ));
    }
    if let Some(r) = &step.reply {
        let completion = match (&r.failed, &r.body) {
            (Some(message), _) => Completion::Failed {
                kind: FailureKind::Network,
                message: message.clone(),
            },
            (None, body) => {
                let body = body.as_ref().map_or(Ok(vec![]), |b| {
                    std::fs::read(app.join(b)).map_err(|e| format!("{b}: {e}"))
                })?;
                Completion::Response {
                    status: r.status.unwrap_or(200),
                    headers: vec![],
                    body,
                }
            }
        };
        acts.push((Act::Reply(0, completion), Some(r.to.clone())));
    }
    acts.extend(
        step.inspect
            .iter()
            .map(|id| (Act::Send(Record::Inspect(id.clone())), None)),
    );
    Ok((!acts.is_empty()).then_some(acts))
}

struct Run<'h, 'w, H: Host> {
    host: &'h mut H,
    reference: Client,
    witness: Option<Witness<'w>>,
    failures: Vec<Failure>,
    refused: Vec<Refusal>,
    /// The refused verb whose effect the steps after it depend on.
    stopped: Option<&'static str>,
    /// Whether the host has been handed another session's completion.
    crossed: bool,
    step: String,
    ids: Vec<String>,
    /// The host's last answer's revisions, and its applied revision at the last step.
    at: Revisions,
    stepped: u64,
    /// The reference's last presented revision, and that at the last step.
    referenced: u64,
    /// The scene the reference presented.
    scene: Snapshot,
    referenced_stepped: u64,
    observed_url: String,
    /// The slice's labels, each the reference's ticket.
    labels: BTreeMap<String, Ticket>,
    /// Released requests in their order of release: the reference's, and the host's.
    order: Vec<Cap>,
    hosted: Vec<Cap>,
    journal: Vec<Act>,
    edits: Vec<Applied>,
}

impl<H: Host> Run<'_, '_, H> {
    fn fail(&mut self, what: &'static str, host: impl Debug, reference: impl Debug) {
        let (host, reference) = (format!("{host:?}"), format!("{reference:?}"));
        let step = self.step.clone();
        self.failures.push(Failure {
            step,
            what,
            host,
            reference,
        });
    }

    fn said(&self, op: Op) -> Said {
        self.reference
            .call(op)
            .unwrap_or_else(|r| panic!("the reference session refused: {r:?}"))
    }

    /// One record to the host. A verb the host refuses must be refused by name and nothing
    /// else; every answer's revisions only advance, presented never ahead of applied.
    fn send(&mut self, record: Record) -> Result<Answered, Box<Diagnostic>> {
        let about = self.host.about().clone();
        let refused = record
            .verb()
            .filter(|v| about.refuses.iter().any(|r| r == v));
        let Answer { at, result } = self.host.send(record.clone());
        let replayed = matches!(
            result,
            Ok(Answered::TokenSet(Applied::Replayed) | Answered::StyleSet(Applied::Replayed))
        );
        let relaunch = record == Record::Relaunch || replayed;
        let back = at.applied < self.at.applied || at.presented < self.at.presented;
        if at.presented > at.applied || (back && !relaunch) {
            self.fail("revisions", at, self.at);
        }
        self.at = at;
        let by_name = |d: &Diagnostic, v: &str| {
            let host = d.host_fact.as_ref().map(|f| f.host.as_str());
            d.id == "cli.host-unsupported"
                && host == Some(about.host.as_str())
                && d.message.contains(&format!("`{v}`"))
        };
        match (result, refused) {
            (Err(d), Some(verb)) if by_name(&d, verb) => {
                let refusal = Refusal {
                    step: self.step.clone(),
                    verb,
                };
                if !self.refused.iter().any(|r| r.verb == verb) {
                    self.refused.push(refusal);
                }
                Err(d)
            }
            (result, Some(v)) => {
                self.fail(
                    "refuses",
                    result.as_ref().map(|_| "an answer"),
                    format!("`{v}` refused by name"),
                );
                Err(Box::new(about.refusal(v)))
            }
            (Err(d), None) if d.id == "cli.host-unsupported" => {
                self.fail(
                    "refuses",
                    &d.message,
                    "an answer: the host does not state it refuses this",
                );
                Err(d)
            }
            (result, None) => result,
        }
    }

    /// Whether the host states it refuses this record's verb.
    fn refuses(&self, record: &Record) -> bool {
        let refuses = &self.host.about().refuses;
        record
            .verb()
            .is_some_and(|v| refuses.iter().any(|r| r == v))
    }

    fn native_covered(&self, id: &str) -> bool {
        self.at.applied != 0
            && self.host.about().platform.as_deref() == Some("ios")
            && self.node(id).is_some_and(|node| self.scene.inert(node))
    }

    fn texts(&mut self, id: &str) -> Option<Vec<String>> {
        let covered = self.native_covered(id);
        let refused = self.refuses(&Record::Texts(id.into()));
        match self.send(Record::Texts(id.into())) {
            Err(d)
                if covered
                    && d.id == "session.refused"
                    && d.message.contains(&format!("`{id}`"))
                    && d.message.contains("not visible") =>
            {
                Some(vec![])
            }
            other if covered => Some(vec![format!(
                "covered target needs a named visibility refusal: {other:?}"
            )]),
            Ok(Answered::Texts(texts)) => Some(texts),
            _ if refused => None,
            other => Some(vec![format!("{other:?}")]),
        }
    }

    fn requests(&mut self) -> Option<Vec<Work<Cap>>> {
        let refused = self.refuses(&Record::Requests);
        match self.send(Record::Requests) {
            Ok(Answered::Requests(work)) => {
                let fresh: Vec<Cap> = work
                    .iter()
                    .map(|w| w.capability.clone())
                    .filter(|c| !self.hosted.contains(c))
                    .collect();
                self.hosted.extend(fresh);
                Some(work)
            }
            _ if refused => None,
            other => {
                self.fail("requests", other, "requests");
                Some(vec![])
            }
        }
    }

    /// The host's state, read through its records.
    fn seen(&mut self) -> Seen {
        let url = match self.send(Record::Url) {
            Ok(Answered::Url(url)) => url,
            other => format!("{other:?}"),
        };
        let ids = self.ids.clone();
        let texts = ids.iter().map(|id| self.texts(id)).collect();
        let requests = self.requests().map(|w| w.iter().map(described).collect());
        let style = self.style();
        Seen {
            url,
            texts,
            requests,
            style,
        }
    }

    /// The colour `title-1` presents, as the host answers; `None` when it refuses to say.
    fn style(&mut self) -> Option<Option<String>> {
        let record = round_trip::style();
        if self.refuses(&record) {
            return None;
        }
        Some(match self.send(record) {
            Ok(Answered::Style(value)) => value,
            other => Some(format!("{other:?}")),
        })
    }

    /// The colour `title-1` presents in the scene the reference published.
    fn reference_style(&self) -> Option<String> {
        let row = self
            .node(round_trip::NODE)
            .and_then(|n| self.scene.row::<TextColour>(n));
        row.map(|(c, _)| format!("#{:08x}", c.light))
    }

    fn node(&self, test_id: &str) -> Option<u32> {
        match self.said(Op::Sync(Question::Find {
            test_id: test_id.into(),
        })) {
            Said::Answered(Asked::Node(node)) => node,
            _ => None,
        }
    }

    /// The reference's state, read through the session's API.
    fn reference_seen(&mut self) -> Seen {
        let Said::Url(url) = self.said(Op::Url) else {
            unreachable!()
        };
        let texts = (self.ids.clone().iter())
            .map(|id| {
                if self.native_covered(id) {
                    return Some(vec![]);
                }
                match self
                    .node(id)
                    .map(|node| self.said(Op::Sync(Question::Text { node })))
                {
                    Some(Said::Answered(Asked::Texts(t))) => Some(t),
                    Some(other) => Some(vec![format!("{other:?}")]),
                    None => Some(vec![]),
                }
            })
            .collect();
        let Said::Work(work) = self.said(Op::Outstanding) else {
            unreachable!()
        };
        for w in &work {
            if !self.order.contains(&w.capability) {
                self.order.push(w.capability.clone());
            }
        }
        Seen {
            url,
            texts,
            requests: Some(work.iter().map(described).collect()),
            style: Some(self.reference_style()),
        }
    }

    /// Present every revision the reference has published, as a record's end does.
    fn reference_present(&mut self) {
        while let Said::Revision(Ok(Some(r))) = self.said(Op::TakeRevision) {
            let h = r.header;
            self.scene
                .apply(&r)
                .expect("the reference's scene applies its revisions");
            self.said(Op::Acknowledge(Acknowledgement::new(
                h.session,
                h.revision,
                h.generation,
            )));
            self.referenced = h.revision;
        }
    }

    /// One act on both sides, each presenting what it publishes.
    fn act(&mut self, act: Act, label: Option<String>) {
        match &act {
            Act::Send(record) if self.refuses(record) => self.refuse(record.clone()),
            _ => self.act_on_both(act, label),
        }
        self.reference_present();
    }

    /// Send a record the host states it refuses, so that its refusal by name is checked;
    /// the reference does not act on it. Every verb but `inspect` has an effect that what
    /// follows depends on.
    fn refuse(&mut self, record: Record) {
        let verb = record.verb();
        let _ = self.send(record);
        if verb != Some("inspect") {
            self.stopped = verb;
        }
    }

    fn act_on_both(&mut self, act: Act, label: Option<String>) {
        match act.clone() {
            Act::Send(Record::Open(url)) => {
                let host = match self.send(Record::Open(url.clone())) {
                    Ok(Answered::Opened(o)) => format!("{:?}", o.map_err(|u| u.reason)),
                    other => format!("{other:?}"),
                };
                let Said::Opened(o) = self.said(Op::Open(url)) else {
                    unreachable!()
                };
                let reference = format!("{:?}", o.map_err(|u: Unrouted| u.reason));
                if host != reference {
                    self.fail("opened", host, reference);
                }
            }
            Act::Send(Record::Inspect(id)) => {
                let host = match self.send(Record::Inspect(id.clone())) {
                    Ok(Answered::Inspected { file, site }) => {
                        Some((file, site.source.start, site.source.end, site.tokens))
                    }
                    _ => None,
                };
                let reference = self.node(&id).and_then(|node| {
                    let Said::Answered(Asked::Site(site)) =
                        self.said(Op::Sync(Question::Site { node }))
                    else {
                        return None;
                    };
                    let Said::Answered(Asked::Texts(files)) =
                        self.said(Op::Sync(Question::Sources))
                    else {
                        return None;
                    };
                    Some((
                        files.get(site.source.file as usize)?.clone(),
                        site.source.start,
                        site.source.end,
                        site.tokens,
                    ))
                });
                if host != reference {
                    self.fail("inspected", host, reference);
                }
            }
            Act::Send(record) => {
                let event = match &record {
                    Record::Press(id) => self.node(id).map(|node| Event::Press { node }),
                    Record::Type { test_id, text } => self.node(test_id).map(|node| Event::Text {
                        node,
                        text: text.clone(),
                    }),
                    _ => Some(Event::Back),
                };
                let platform = self.host.about().platform.is_some();
                let before = self.witness.as_mut().map(|w| w());
                let mut took = None;
                let host = match self.send(record) {
                    Ok(Answered::Input { verdict, through }) => {
                        took = Some(through.clone());
                        let wrong = match &through {
                            Through::Platform if !platform => {
                                Some("the engine: this host has no platform")
                            }
                            Through::Engine(why) if why.trim().is_empty() => {
                                Some("the engine, and why")
                            }
                            _ => None,
                        };
                        if let Some(want) = wrong {
                            self.fail("through", &through, want);
                        }
                        Some(verdict)
                    }
                    _ => None,
                };
                if let (Some(before), Some(witness)) = (before, self.witness.as_mut()) {
                    let delivered = witness().checked_sub(before);
                    let want = matches!(took, Some(Through::Platform)) as u64;
                    if delivered != Some(want) {
                        let host = (took, delivered);
                        self.fail("witness", host, format!("{want} delivered by the platform"));
                    }
                }
                let reference = event.map(|e| match self.said(Op::Input(e)) {
                    Said::Verdict(v) => v,
                    _ => Verdict::Ended,
                });
                if host != reference {
                    self.fail("verdict", host, reference);
                }
            }
            Act::Reply(_, completion) => {
                let ticket = label.as_ref().and_then(|l| self.labels.get(l)).copied();
                let at = self.order.iter().position(|c| Some(c.ticket) == ticket);
                let (Some(reference), Some(capability)) = (
                    at.map(|i| self.order[i].clone()),
                    at.and_then(|i| self.hosted.get(i)).cloned(),
                ) else {
                    if self.refuses(&Record::Requests) {
                        self.stopped = Some("requests");
                        return;
                    }
                    return self.fail("reply", label, "a request the host released");
                };
                let refused = Record::Reply {
                    capability: capability.clone(),
                    reply: completion.clone(),
                };
                if self.refuses(&refused) {
                    return self.refuse(refused);
                }
                if !self.crossed {
                    self.crossed = true;
                    let crossed = Record::Reply {
                        capability: reference.clone(),
                        reply: completion.clone(),
                    };
                    let verdict = match self.send(crossed) {
                        Ok(Answered::Replied(v)) => Some(v),
                        _ => None,
                    };
                    use Verdict::{UnknownCapability, WrongSession};
                    if !matches!(verdict, Some(WrongSession | UnknownCapability)) {
                        let want = "refused: WrongSession or UnknownCapability";
                        self.fail("another session's completion", verdict, want);
                    }
                }
                let reference_ticket = reference.ticket;
                let host = match self.send(Record::Reply {
                    capability,
                    reply: completion.clone(),
                }) {
                    Ok(Answered::Replied(v)) => Some(v),
                    _ => None,
                };
                let Said::Verdict(v) = self.said(Op::Answer {
                    capability: reference,
                    reply: completion.clone(),
                }) else {
                    unreachable!()
                };
                if host != Some(v) {
                    self.fail("verdict", host, v);
                }
                return self.journal.push(Act::Reply(reference_ticket, completion));
            }
        }
        if !matches!(act, Act::Send(Record::Inspect(_))) {
            self.journal.push(act);
        }
    }

    /// Compare what both sides show after a step; label the reference's new requests.
    fn observe(&mut self, labels: &[Label]) {
        self.reference_present();
        let Ok(Answered::Revisions) = self.send(Record::Revisions) else {
            return self.fail("revisions", "no answer", "revisions");
        };
        let applied = self.at.applied;
        let host = applied.saturating_sub(self.stepped);
        let reference = self.referenced - self.referenced_stepped;
        let url = match self.said(Op::Url) {
            Said::Url(url) => url,
            _ => unreachable!(),
        };
        let native_navigation =
            self.host.about().platform.as_deref() == Some("ios") && url != self.observed_url;
        self.observed_url = url;
        if !revision_advance(host, reference, native_navigation) {
            let maximum = reference + u64::from(native_navigation);
            let want = format!("advanced 1 to {maximum}, including one native viewport revision on navigation, or 0 where the reference advanced 0");
            self.fail("revisions", format!("applied advanced {host}"), want);
        }
        (self.stepped, self.referenced_stepped) = (applied, self.referenced);
        let Said::Work(released) = self.said(Op::TakeWork) else {
            unreachable!()
        };
        for (w, l) in released.iter().zip(labels) {
            self.labels.insert(l.label.clone(), w.capability.ticket);
        }
        let (seen, reference) = (self.seen(), self.reference_seen());
        if self.at.applied != applied {
            self.fail("texts", "read at another revision", applied);
        }
        if seen.url != reference.url {
            self.fail("url", &seen.url, &reference.url);
        }
        for ((id, host), want) in self
            .ids
            .clone()
            .iter()
            .zip(&seen.texts)
            .zip(&reference.texts)
        {
            if host.is_some() && host != want {
                self.fail("texts", (id, host), want);
            }
        }
        if seen.requests.is_some() && seen.requests != reference.requests {
            self.fail("requests", &seen.requests, &reference.requests);
        }
        if seen.style.is_some() && seen.style != reference.style {
            self.fail("style", &seen.style, &reference.style);
        }
        let cancelled = match self.send(Record::Cancelled) {
            Ok(Answered::Cancelled(tickets)) => tickets,
            other => return self.fail("cancelled", other, "cancellations"),
        };
        // Each host ticket as the reference's ticket released in the same place.
        let paired = |t: &Ticket| {
            let at = self.hosted.iter().position(|c| c.ticket == *t);
            at.and_then(|i| self.order.get(i)).map(|c| c.ticket)
        };
        let host: Vec<Option<Ticket>> = cancelled.iter().map(paired).collect();
        let Said::Tickets(reference) = self.said(Op::TakeCancelled) else {
            unreachable!()
        };
        if host != reference.iter().copied().map(Some).collect::<Vec<_>>() {
            self.fail("cancelled", cancelled, reference);
        }
    }
}

/// Every field of a released request but its capability, which a fresh app mints.
fn described<C>(w: &Work<C>) -> Work<()> {
    Work {
        capability: (),
        target: w.target.clone(),
        method: w.method.clone(),
        url: w.url.clone(),
        headers: w.headers.clone(),
        body: w.body.clone(),
        forced: w.forced,
        cacheable: w.cacheable,
    }
}

/// Run the check on `host`, launched on the app at `app` and not yet sent a record. The
/// reference session keeps its state under `scratch`, which must be short enough for a
/// socket's path. Every failure is listed; none means the host conforms without refusing
/// verbs or leaving steps unreached. A host with a platform is refused here and must run
/// [`conform_with`] with its platform witness instead.
pub fn conform<H: Host>(host: &mut H, app: &Path, scratch: &Path) -> Result<Vec<Failure>, String> {
    if let Some(platform) = &host.about().platform {
        return Err(format!(
            "host `{}` declares platform `{platform}`; run conform_with with a platform witness",
            host.about().host
        ));
    }
    let mut report = conform_with(host, app, scratch, None)?;
    for refusal in report.refused {
        report.failures.push(Failure {
            step: refusal.step,
            what: "refused",
            host: format!("refused `{}`", refusal.verb),
            reference: "all verbs supported".into(),
        });
    }
    for unreached in report.unreached {
        report.failures.push(Failure {
            step: unreached.steps.join(", "),
            what: "unreached",
            host: format!("unreached after refusing `{}`", unreached.verb),
            reference: "all steps reached".into(),
        });
    }
    Ok(report.failures)
}

/// [`conform`], with the platform's witness of the inputs it delivered when one is given,
/// and the verbs the host refused by name and the steps that left unreached.
pub fn conform_with<H: Host>(
    host: &mut H,
    app: &Path,
    scratch: &Path,
    witness: Option<Witness>,
) -> Result<Report, String> {
    let text =
        std::fs::read_to_string(app.join("slice.toml")).map_err(|e| format!("slice.toml: {e}"))?;
    let slice: Slice = toml::from_str(&text).map_err(|e| format!("slice.toml: {e}"))?;
    let ids: BTreeSet<String> = slice
        .step
        .iter()
        .flat_map(|s| s.shows.keys().cloned())
        .collect();
    let copy = scratch.join("reference-app");
    exact_session::copy_app(app, &copy).map_err(|e| format!("copy {}: {e}", app.display()))?;
    // Under the copy's `.exact`, so the reference acts for the copy, whose source it edits.
    let dir = exact_session::default_dir(&copy).map_err(|e| e.to_string())?;
    match exact_session::start(&dir, exact_session::core_engine_for(&copy, &dir))? {
        exact_session::Started::New(_) => {}
        exact_session::Started::Attached => {
            return Err(format!("a session already answers at {}", dir.display()))
        }
    }
    let reference = Client::connect(&dir).map_err(|e| e.to_string())?;
    let (step, at, journal) = ("launch".to_string(), Revisions::default(), vec![]);
    let mut run = Run {
        host,
        reference,
        witness,
        failures: vec![],
        refused: vec![],
        stopped: None,
        crossed: false,
        step,
        ids: ids.into_iter().collect(),
        at,
        stepped: 0,
        referenced: 0,
        scene: Snapshot::default(),
        referenced_stepped: 0,
        observed_url: String::new(),
        labels: BTreeMap::new(),
        order: vec![],
        hosted: vec![],
        journal,
        edits: vec![],
    };
    let launched = (run.seen(), run.at);
    let mut unreached = vec![];
    for step in &slice.step {
        let Some(acts) = acts(step, app)? else {
            continue;
        };
        if let Some(verb) = run.stopped {
            match unreached.last_mut() {
                Some(Unreached { steps, .. }) => steps.push(step.name.clone()),
                None => unreached.push(Unreached {
                    verb,
                    steps: vec![step.name.clone()],
                }),
            }
            continue;
        }
        run.step = step.name.clone();
        for (act, label) in acts {
            if run.stopped.is_none() {
                run.act(act, label);
            }
        }
        run.observe(&step.work);
    }
    run.round_trip(app, &mut unreached)?;
    run.typed_trip(app, &mut unreached)?;
    let last = run.reference_seen();
    run.step = "relaunch".into();
    if run.refuses(&Record::Relaunch) {
        let _ = run.send(Record::Relaunch);
        let steps = vec!["relaunch".into(), "replay".into()];
        unreached.push(Unreached {
            verb: "reopen",
            steps,
        });
        return run.close(unreached);
    }
    if !matches!(run.send(Record::Relaunch), Ok(Answered::Relaunched)) {
        run.fail("relaunch", "no relaunch", "relaunched");
    }
    run.hosted.clear();
    let fresh = (run.seen(), run.at);
    if fresh != launched {
        run.fail("relaunch", &fresh, &launched);
    }
    run.step = "replay".into();
    run.replay(&run.journal.clone());
    let replayed = run.seen();
    if !replayed.differs(&last).is_empty() {
        run.fail("replay", &replayed, &last);
    }
    run.close(unreached)
}

impl<H: Host> Run<'_, '_, H> {
    /// Replay through the host's records, pairing each newly released capability by order.
    fn replay(&mut self, journal: &[Act]) {
        for act in journal.iter().cloned() {
            let record = match act {
                Act::Send(record) => record,
                Act::Reply(ticket, reply) => {
                    let at = self.order.iter().position(|c| c.ticket == ticket);
                    match at.and_then(|i| self.hosted.get(i)).cloned() {
                        Some(capability) => Record::Reply { capability, reply },
                        None => {
                            self.fail("replay", "no such request", ticket);
                            continue;
                        }
                    }
                }
            };
            let held = matches!(record, Record::SetToken { .. } | Record::SetStyle { .. })
                .then(|| self.requests())
                .flatten();
            let answer = self.send(record);
            let work = self.requests();
            let replayed = Applied::Replayed;
            if matches!(answer, Ok(Answered::TokenSet(a) | Answered::StyleSet(a)) if a == replayed)
            {
                for (old, new) in held.iter().flatten().zip(work.iter().flatten()) {
                    if let Some(at) = self.hosted.iter().position(|c| *c == old.capability) {
                        self.hosted[at] = new.capability.clone();
                    }
                }
            }
        }
    }

    /// Close the host, which must refuse what follows, and the reference.
    fn close(mut self, unreached: Vec<Unreached>) -> Result<Report, String> {
        self.step = "close".into();
        let closed = matches!(self.send(Record::Close), Ok(Answered::Closed));
        let after = self.host.send(Record::Url).result;
        if !closed || after.is_ok() {
            self.fail("close", (closed, after.is_ok()), "closed, then refused");
        }
        let _ = self.reference.call(Op::Close);
        let (failures, refused) = (self.failures, self.refused);
        Ok(Report {
            failures,
            refused,
            unreached,
            edits: self.edits,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn released(body: &[u8]) -> Work<()> {
        let capability = ();
        let (target, method, url) = ("t".into(), "PUT".into(), "https://a.example/b".into());
        let (headers, body, forced) = (vec![], body.to_vec(), false);
        Work {
            capability,
            target,
            method,
            url,
            headers,
            body,
            forced,
            cacheable: false,
        }
    }

    #[test]
    fn seeded_native_viewport_allowance_is_bounded_to_navigation() {
        assert!(revision_advance(2, 1, true));
        assert!(
            !revision_advance(3, 1, true),
            "a second extra revision escapes the native viewport bound"
        );
        assert!(
            !revision_advance(2, 1, false),
            "a non-navigation cannot spend the viewport allowance"
        );
        assert!(
            !revision_advance(1, 0, true),
            "a no-op publishes no native revision"
        );
    }

    /// Seeded: two bodies that differ only in bytes no UTF-8 decoding keeps.
    #[test]
    fn seeded_a_request_body_changed_in_bytes_that_are_not_text() {
        assert_ne!(described(&released(&[0xff])), described(&released(&[0xfe])));
    }
}
