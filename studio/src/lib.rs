//! Exact Studio's board of named states, demand-driven (LLP 1172.020 E2), over the session's
//! host interface (LLP 1172.025 A2a).
//!
//! A [`Board`] holds the app's scenarios and launches a host only for a copy that is live
//! (selected or interacted with, at most [`Bounds::live`]) or for a refresh the scheduler
//! runs (at most [`Bounds::refreshes`] at once, each on its own thread, each closing its
//! host when its preview is read). A design edit is checked and written as `exact set-token`
//! writes it, once every live copy has taken it; a preview made at another revision is
//! stale until a refresh replaces it. The revision is a digest of the files a launch reads,
//! so a preview a descriptor caches is judged against the files as they stand.
#![forbid(unsafe_code)]
use api::{Board as Shown, Code, Input, Made, Op, Read, Refused, Reply, Revision, Said};
use api::{Bounds, Card, Preview, Scenario, Seen, Studio};
use exact_engine_api::FailureKind;
use exact_session_host::{Answered, Completion, Host, Record, Verdict, Work};
pub use exact_studio_api as api;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::Arc;
use std::time::Duration;

pub use exact_session_host::{Copy, Hosts};

/// The longest run of fixture answers a replay gives before it calls the scenario unsettled.
const ANSWERS: usize = 64;

struct Entry {
    scenario: Scenario,
    copy: Option<Copy>,
    made: Option<Made>,
    /// Monotonic identity for preview changes and background refreshes on this entry.
    generation: u64,
    /// Generation of the active background refresh when one matches the current state.
    refreshing: Option<u64>,
    /// Why its last refresh failed, and at which revision; not retried at that revision.
    refused: Option<(Revision, String)>,
}

/// A refresh's end: the scenario, launch identity, and its preview or why there is none.
struct Done {
    name: String,
    design: Revision,
    generation: u64,
    made: Result<Made, String>,
    kept: Option<Copy>,
}

pub struct Board {
    /// The app's directory: `app.contract` beside `app.forma`.
    app: PathBuf,
    /// Each launch gets a new directory under it.
    scratch: PathBuf,
    launched: u64,
    launcher: Arc<Hosts>,
    bounds: Bounds,
    design: Revision,
    entries: Vec<Entry>,
    done: (Sender<Done>, Receiver<Done>),
    running: usize,
    /// Copies a seeded refresh left running.
    #[cfg(test)]
    kept: Vec<Copy>,
    #[cfg(test)]
    fault: Fault,
}

impl Board {
    pub fn new(
        app: &Path,
        scratch: &Path,
        launcher: Arc<Hosts>,
        bounds: Bounds,
    ) -> Result<Board, Refused> {
        let design = exact_session_host::revision(app).map_err(|e| {
            Refused::new(
                Code::NotReproduced,
                e,
                "Restore the source and design before declaring the board",
            )
        })?;
        Ok(Board {
            app: app.into(),
            scratch: scratch.into(),
            launched: 0,
            launcher,
            bounds,
            design,
            entries: vec![],
            done: channel(),
            running: 0,
            #[cfg(test)]
            kept: vec![],
            #[cfg(test)]
            fault: Fault::None,
        })
    }

    fn find(&mut self, name: &str) -> Result<usize, Refused> {
        let at = self.entries.iter().position(|e| e.scenario.name == name);
        let fix = "Declare it, or read the board for the names it holds";
        at.ok_or_else(|| Refused::new(Code::Unknown, format!("no scenario `{name}`"), fix))
    }

    /// A new directory's path for a launch; its parent exists, and a failure to make it is
    /// the launch's to report.
    fn dir(&mut self) -> PathBuf {
        self.launched += 1;
        let _ = std::fs::create_dir_all(&self.scratch);
        self.scratch.join(self.launched.to_string())
    }

    fn shown(&self) -> Shown {
        let design = self.design.clone();
        let card = |e: &Entry| Card {
            name: e.scenario.name.clone(),
            host: e.scenario.host.clone(),
            live: e.copy.is_some(),
            refreshing: e.refreshing.is_some(),
            current: e.made.as_ref().is_some_and(|m| m.design == design),
            preview: e.made.clone(),
            refused: (e.refused.as_ref())
                .and_then(|(at, why)| (*at == design).then(|| why.clone())),
        };
        let cards = self.entries.iter().map(card).collect();
        let bounds = self.bounds;
        Shown {
            design,
            bounds,
            cards,
        }
    }

    fn declare(&mut self, scenarios: Vec<Scenario>) -> Result<(), Refused> {
        for (n, s) in scenarios.iter().enumerate() {
            let twice = scenarios[..n].iter().any(|t| t.name == s.name);
            if twice || self.find(&s.name).is_ok() {
                let message = format!("`{}` is declared twice", s.name);
                return Err(Refused::new(
                    Code::Declared,
                    message,
                    "Give each a unique name",
                ));
            }
            if !self.launcher.carries(&s.host) {
                let message = format!(
                    "`{}` runs on `{}`, which no launcher carries",
                    s.name, s.host
                );
                let fix = "Name a host the board's launcher carries";
                return Err(Refused::new(Code::NoHost, message, fix));
            }
        }
        let eager = self.faulty(Fault::EagerDeclare);
        for scenario in scenarios {
            let made = scenario.cached.clone();
            let name = scenario.name.clone();
            self.entries.push(Entry {
                scenario,
                copy: None,
                made,
                generation: 0,
                refreshing: None,
                refused: None,
            });
            if eager {
                self.live(&name)?;
            }
        }
        Ok(())
    }

    /// Make a copy of the scenario run, and read its preview.
    fn select(&mut self, name: &str) -> Result<usize, Refused> {
        let at = self.find(name)?;
        if self.entries[at].copy.is_some() {
            return Ok(at);
        }
        let live: Vec<_> = self.entries.iter().filter(|e| e.copy.is_some()).collect();
        if live.len() >= self.bounds.live {
            let names: Vec<_> = live
                .iter()
                .map(|e| format!("`{}`", e.scenario.name))
                .collect();
            let message = format!("{} copies are live, the bound", self.bounds.live);
            let fix = format!("Deselect one of {}, then select `{name}`", names.join(", "));
            return Err(Refused::new(Code::LiveBound, message, fix));
        }
        self.live(name)
    }

    fn live(&mut self, name: &str) -> Result<usize, Refused> {
        let at = self.find(name)?;
        let dir = self.dir();
        let scenario = &self.entries[at].scenario;
        let mut copy = start(&self.launcher, scenario, &self.app, &dir)?;
        let made = preview(&mut *copy, scenario).inspect_err(|_| close(copy.as_mut()))?;
        let entry = &mut self.entries[at];
        entry.generation += 1;
        entry.refreshing = None;
        entry.refused = None;
        entry.made = Some(made);
        entry.copy = Some(copy);
        Ok(at)
    }

    fn deselect(&mut self, name: &str) -> Result<(), Refused> {
        let at = self.find(name)?;
        if let Some(mut copy) = self.entries[at].copy.take() {
            close(copy.as_mut());
        }
        Ok(())
    }

    fn input(&mut self, name: &str, input: &Input) -> Result<(), Refused> {
        let at = self.select(name)?;
        let entry = &mut self.entries[at];
        let (copy, scenario) = (entry.copy.as_mut().expect("selected"), &entry.scenario);
        send(&mut **copy, scenario, record(input))?;
        settle(&mut **copy, scenario)?;
        entry.made = Some(preview(&mut **copy, scenario)?);
        entry.generation += 1;
        entry.refreshing = None;
        entry.refused = None;
        Ok(())
    }

    /// The edit as `exact set-token` makes it: checked against the design, sent to each live
    /// copy, and written once one has taken it. A copy that refuses what the design took, or
    /// whose preview cannot then be read, is closed, so its preview is refreshed like any other.
    fn edit(&mut self, token: &str, value: &str) -> Result<Said, Refused> {
        let (mut copies, mut refused) = (vec![], vec![]);
        let one = self.faulty(Fault::EditOneCopy);
        let live = self.entries.iter_mut().filter(|e| e.copy.is_some());
        let live: Vec<_> = live.take(if one { 1 } else { usize::MAX }).collect();
        let edited = contract::forma_params::edit_design_token(
            &self.app.join("app.contract"),
            token,
            value,
            |_, _| {
                for entry in live {
                    let (name, value) = (token.into(), value.into());
                    let copy = entry.copy.as_mut().expect("live");
                    match copy.send(Record::set_token(name, value)).result {
                        Ok(Answered::TokenSet(applied)) => copies.push((entry, applied)),
                        other => refused.push((entry, format!("{other:?}"))),
                    }
                }
                match (copies.is_empty(), refused.first()) {
                    (true, Some((_, why))) => Err(format!("every live copy refused it: {why}")),
                    _ => Ok(()),
                }
            },
        )
        .and_then(|_| exact_session_host::revision(&self.app));
        let fix = "Name a token the design declares, with a value of its kind";
        self.design = edited.map_err(|e| Refused::new(Code::Edit, e, fix))?;
        for (entry, _) in refused {
            close(entry.copy.take().expect("live").as_mut());
        }
        let design = self.design.clone();
        let mut taken = vec![];
        for (entry, applied) in copies {
            let copy = entry.copy.as_mut().expect("live");
            match preview(&mut **copy, &entry.scenario) {
                Ok(made) => {
                    entry.made = Some(made);
                    entry.refused = None;
                }
                Err(_) => close(entry.copy.take().expect("live").as_mut()),
            }
            taken.push((entry.scenario.name.clone(), applied));
        }
        for entry in &mut self.entries {
            entry.generation += 1;
            entry.refreshing = None;
        }
        if self.faulty(Fault::StaleMarkedCurrent) {
            self.entries
                .iter_mut()
                .flat_map(|e| &mut e.made)
                .for_each(|m| m.design = design.clone());
        }
        Ok(Said::Edited {
            design,
            copies: taken,
        })
    }

    /// Take what finished, then start stale previews' refreshes up to the bound.
    fn tick(&mut self, wait_ms: u64) -> Said {
        let mut finished = self.take(Duration::ZERO);
        let design = self.design.clone();
        let mut started = vec![];
        let past = self.faulty(Fault::PastBound);
        let bound = if past {
            usize::MAX
        } else {
            self.bounds.refreshes
        };
        for at in 0..self.entries.len() {
            let e = &self.entries[at];
            let stale = e.made.as_ref().is_none_or(|m| m.design != design);
            let failed = e.refused.as_ref().is_some_and(|(r, _)| *r == design);
            if self.running >= bound
                || e.copy.is_some()
                || e.refreshing.is_some()
                || !stale
                || failed
            {
                continue;
            }
            let dir = self.dir();
            let (launcher, app, done) =
                (self.launcher.clone(), self.app.clone(), self.done.0.clone());
            let scenario = self.entries[at].scenario.clone();
            let stays = self.faulty(Fault::RefreshStaysLive);
            self.entries[at].generation += 1;
            let generation = self.entries[at].generation;
            let launch_design = design.clone();
            self.entries[at].refreshing = Some(generation);
            self.running += 1;
            started.push(self.entries[at].scenario.name.clone());
            std::thread::spawn(move || {
                let made = refresh(&launcher, &scenario, &app, &dir, stays);
                let _ = done.send(Done {
                    name: scenario.name,
                    design: launch_design,
                    generation,
                    made: made.0,
                    kept: made.1,
                });
            });
        }
        if finished.is_empty() && self.running > 0 {
            finished = self.take(Duration::from_millis(wait_ms));
        }
        let running = self.running;
        Said::Ticked {
            started,
            finished,
            running,
        }
    }

    /// Every refresh that has finished, waiting up to `wait` for the first.
    fn take(&mut self, wait: Duration) -> Vec<String> {
        let mut finished = vec![];
        let mut next = self.done.1.recv_timeout(wait).ok();
        while let Some(Done {
            name,
            design,
            generation,
            made,
            kept: _kept,
        }) = next
        {
            #[cfg(test)]
            self.kept.extend(_kept);
            self.running -= 1;
            if let Some(entry) = self.entries.iter_mut().find(|e| e.scenario.name == name) {
                if entry.refreshing == Some(generation) {
                    entry.refreshing = None;
                }
                let current =
                    design == self.design && generation == entry.generation && entry.copy.is_none();
                if current {
                    match made {
                        Ok(made) if made.design == self.design => {
                            entry.made = Some(made);
                            entry.refused = None;
                        }
                        Ok(_) => {}
                        Err(why) => entry.refused = Some((design, why)),
                    }
                }
            }
            finished.push(name);
            next = self.done.1.try_recv().ok();
        }
        finished
    }
}

impl Studio for Board {
    fn call(&mut self, op: Op) -> Result<Said, Refused> {
        match op {
            Op::Declare(scenarios) => self.declare(scenarios)?,
            Op::Select(name) => drop(self.select(&name)?),
            Op::Deselect(name) => self.deselect(&name)?,
            Op::Input { scenario, input } => self.input(&scenario, &input)?,
            Op::Edit { token, value } => return self.edit(&token, &value),
            Op::Tick { wait_ms } => return Ok(self.tick(wait_ms)),
            Op::Read => {}
        }
        Ok(Said::Board(self.shown()))
    }
}

impl Drop for Board {
    /// Close every live copy, and wait for every refresh to close its own.
    fn drop(&mut self) {
        for entry in &mut self.entries {
            if let Some(mut copy) = entry.copy.take() {
                close(copy.as_mut());
            }
        }
        while self.running > 0 {
            self.take(Duration::from_secs(600));
        }
        let _ = std::fs::remove_dir_all(&self.scratch);
    }
}

/// A refresh on its own thread: a copy launched, replayed, read and closed. The preview is
/// kept only if the files did not change while it ran.
fn refresh(
    launcher: &Hosts,
    s: &Scenario,
    app: &Path,
    dir: &Path,
    stays: bool,
) -> (Result<Made, String>, Option<Copy>) {
    let mut copy = match start(launcher, s, app, dir) {
        Ok(copy) => copy,
        Err(r) => return (Err(r.message), None),
    };
    let made = preview(&mut *copy, s).map_err(|r| r.message);
    if stays {
        return (made, Some(copy));
    }
    close(copy.as_mut());
    (made, None)
}

/// A copy of the scenario: launched, opened at its URL, its prefix replayed with its
/// fixture's answers.
fn start(launcher: &Hosts, s: &Scenario, app: &Path, dir: &Path) -> Result<Copy, Refused> {
    let launched = launcher.launch(&s.host, app, dir);
    let mut copy =
        launched.map_err(|e| unreproduced(s, format!("`{}` did not launch: {e}", s.host)))?;
    let replayed = (|| {
        match send(&mut *copy, s, Record::Open(s.url.clone()))? {
            Answered::Opened(Ok(_)) => {}
            other => return Err(unreproduced(s, format!("its URL opened as {other:?}"))),
        }
        settle(&mut *copy, s)?;
        for input in &s.prefix {
            send(&mut *copy, s, record(input))?;
            settle(&mut *copy, s)?;
        }
        Ok(())
    })();
    match replayed {
        Ok(()) => Ok(copy),
        Err(r) => {
            close(copy.as_mut());
            Err(r)
        }
    }
}

/// Answer every outstanding request the fixture names, in release order, until none is.
fn settle(copy: &mut dyn Host, s: &Scenario) -> Result<(), Refused> {
    for _ in 0..ANSWERS {
        let Answered::Requests(work) = send(copy, s, Record::Requests)? else {
            return Err(unreproduced(
                s,
                "the host answered `requests` with another kind",
            ));
        };
        let named = |w: &Work<_>| {
            s.fixture
                .iter()
                .find(|a| a.method == w.method && a.url == w.url)
        };
        let Some((w, a)) = work.iter().find_map(|w| named(w).map(|a| (w, a))) else {
            return Ok(());
        };
        let reply = match &a.reply {
            Reply::Response { status, body } => {
                let (status, body) = (*status, body.clone().into_bytes());
                Completion::Response {
                    status,
                    headers: vec![],
                    body,
                }
            }
            Reply::Failed(message) => {
                let message = message.clone();
                Completion::Failed {
                    kind: FailureKind::Network,
                    message,
                }
            }
        };
        let capability = w.capability.clone();
        send(copy, s, Record::Reply { capability, reply })?;
    }
    Err(unreproduced(
        s,
        format!("its fixture answered {ANSWERS} requests and more followed"),
    ))
}

/// One record of a replay; a refusal, or an input or answer the engine did not accept,
/// means the scenario did not reproduce.
fn send(copy: &mut dyn Host, s: &Scenario, record: Record) -> Result<Answered, Refused> {
    let said = format!("{record:?}");
    let answered = copy
        .send(record)
        .result
        .map_err(|d| unreproduced(s, format!("{said}: {}", d.message)))?;
    match &answered {
        Answered::Input { verdict, .. } | Answered::Replied(verdict)
            if *verdict != Verdict::Accepted =>
        {
            Err(unreproduced(
                s,
                format!("{said}: the engine answered {verdict:?}"),
            ))
        }
        _ => Ok(answered),
    }
}

fn preview(copy: &mut dyn Host, s: &Scenario) -> Result<Made, Refused> {
    let design = copy.about().design.clone();
    let Answered::Url(url) = send(copy, s, Record::Url)? else {
        return Err(unreproduced(s, "the host answered `url` with another kind"));
    };
    let mut seen = vec![];
    for read in &s.reads {
        seen.push(match read.clone() {
            Read::Texts(test_id) => match send(copy, s, Record::Texts(test_id.clone()))? {
                Answered::Texts(texts) => Seen::Texts { test_id, texts },
                _ => return Err(unreproduced(s, "the host answered texts with another kind")),
            },
            Read::Style { test_id, property } => {
                let (t, p) = (test_id.clone(), property.clone());
                match send(
                    copy,
                    s,
                    Record::Style {
                        test_id: t,
                        property: p,
                    },
                )? {
                    Answered::Style(value) => Seen::Style {
                        test_id,
                        property,
                        value,
                    },
                    _ => {
                        return Err(unreproduced(
                            s,
                            "the host answered a style with another kind",
                        ))
                    }
                }
            }
        });
    }
    let preview = Preview { url, seen };
    Ok(Made { preview, design })
}

fn record(input: &Input) -> Record {
    match input.clone() {
        Input::Press(test_id) => Record::Press(test_id),
        Input::Type { test_id, text } => Record::Type { test_id, text },
        Input::Back => Record::Back,
    }
}

fn close(copy: &mut dyn Host) {
    let _ = copy.send(Record::Close);
}

fn unreproduced(s: &Scenario, why: impl std::fmt::Display) -> Refused {
    let message = format!("`{}` did not reproduce: {why}", s.name);
    let fix = "Open its URL and replay its prefix by hand to see where it differs";
    Refused::new(Code::NotReproduced, message, fix)
}

/// One mutation of a behaviour the board claims, each refused by the check (LLP 1177.010
/// W1). Only the test build can set one.
#[cfg_attr(not(test), allow(dead_code))]
#[derive(Clone, Copy, Debug, PartialEq)]
enum Fault {
    None,
    EagerDeclare,
    StaleMarkedCurrent,
    EditOneCopy,
    PastBound,
    RefreshStaysLive,
}

impl Board {
    fn faulty(&self, fault: Fault) -> bool {
        #[cfg(test)]
        return self.fault == fault;
        #[cfg(not(test))]
        return fault == Fault::None;
    }
}

#[cfg(test)]
#[path = "../tests/board.rs"]
mod tests;
