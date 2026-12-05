//! Concrete `Host` backed directly by `engine/core` (`CoreEngine`), with zero
//! dependency on `exact-engine-interim` or `exact-session-host-interim`
//! (LLP 1210.000 D1, D5).
//!
//! Each `CoreHost` owns a dedicated worker thread holding its `CoreEngine`,
//! scene `Snapshot`, outstanding capabilities, and app copy. Nothing mutable
//! is process-wide (P12), and `CoreHost` satisfies `Host: Send` cleanly under
//! `#![forbid(unsafe_code)]`.

use crate::{
    About, Answer, Answered, Applied, CapabilityInfo, Diagnostic, Host, JournalDisposition,
    JournalReceipt, Record, Revisions, Through, Unrouted, Verdict, Work, ENGINE,
};
use exact_core_engine::{Capability, CoreEngine, HostInputs};
use exact_diag::{ids, Applicability, Fix, Id};
use exact_engine_api::{
    Acknowledgement, Answered as Asked, Cause, Engine, Event, Metrics, Question, StyledPlatform,
    Ticket, Viewport,
};
use exact_scene::{Side, Snapshot, TextColour};
use exact_style_api::metrics::Column;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::{self, JoinHandle};

type Done<T> = Result<T, Box<Diagnostic>>;
type HostEngine = CoreEngine<true, true, true, { u16::MAX }>;

const REFUSED_VERBS: &[&str] = &[
    "why",
    "style",
    "select",
    "inspect",
    "lookup",
    "wait",
    "set-style",
];

/// Deterministic monospace text measurer for headless engine hosts.
struct Monospace;

impl StyledPlatform for Monospace {
    fn measure(&self, request: &exact_scene::text::Measurement<'_>) -> Metrics {
        let size = request
            .runs
            .first()
            .map_or(16.0, |run| run.style.font_size.max(1.0));
        let chars: usize = request.runs.iter().map(|r| r.text.chars().count()).sum();
        let advance = size * 0.6;
        let width = (chars as f32) * advance;
        let line_height = size * 1.2;
        if let exact_scene::text::AxisOffer::Definite(max_w) = request.width {
            if max_w > 0.0 && width > max_w {
                let per_line = (max_w / advance).floor().max(1.0);
                let lines = ((chars as f32) / per_line).ceil().max(1.0);
                return Metrics::new(max_w.min(width), lines * line_height, size * 0.8);
            }
        }
        Metrics::new(width, line_height, size * 0.8)
    }
}

/// Concrete [`Host`] implementation running directly on `exact_core_engine::CoreEngine`.
pub struct CoreHost {
    about: About,
    copy: PathBuf,
    source: Vec<u8>,
    launch_designs: Vec<(PathBuf, Vec<u8>)>,
    tx: Option<Sender<Command>>,
    worker: Option<JoinHandle<()>>,
}

enum Command {
    Send {
        record: Record,
        reply: Sender<(JournalReceipt, Option<String>)>,
    },
    Shutdown,
}

struct Worker {
    copy: PathBuf,
    source: Vec<u8>,
    launch_designs: Vec<(PathBuf, Vec<u8>)>,
    session_id: u64,
    engine: Option<HostEngine>,
    scene: Snapshot,
    at: Revisions,
    outstanding: Vec<(Work<CapabilityInfo>, Capability)>,
    issued: Vec<(CapabilityInfo, Capability)>,
    cancelled: Vec<Ticket>,
    journal: Vec<(Record, Option<Verdict>)>,
    closed: bool,
    about: About,
}

impl CoreHost {
    /// Launch a `CoreHost` on a copy of the app at `app`, stored under `dir`.
    pub fn launch(app: &Path, dir: &Path) -> Result<Self, String> {
        let copy = dir.join("app");
        copy_app_files(app, &copy)?;
        Self::start(copy)
    }

    /// Launch a `CoreHost` from inline Contract source written into `dir`.
    pub fn from_source(source: &str, dir: &Path) -> Result<Self, String> {
        let copy = dir.join("app");
        std::fs::create_dir_all(&copy).map_err(|e| format!("create {}: {e}", copy.display()))?;
        std::fs::write(copy.join("app.contract"), source.as_bytes())
            .map_err(|e| format!("write app.contract: {e}"))?;
        Self::start(copy)
    }

    fn start(copy: PathBuf) -> Result<Self, String> {
        let contract_path = copy.join("app.contract");
        let source = std::fs::read(&contract_path)
            .map_err(|e| format!("{}: {e}", contract_path.display()))?;
        let mut launch_designs = Vec::new();
        collect_designs(&copy, &copy, &mut launch_designs)?;
        let design = crate::revision(&copy)?;
        let session_id = session_id_for(&copy);
        let about = About {
            host: ENGINE.into(),
            design,
            platform: None,
            refuses: REFUSED_VERBS.iter().map(|s| (*s).to_owned()).collect(),
        };
        let (tx, rx) = mpsc::channel();
        let (ready_tx, ready_rx) = mpsc::channel::<Result<(), String>>();
        let w_copy = copy.clone();
        let w_source = source.clone();
        let w_designs = launch_designs.clone();
        let w_about = about.clone();
        let handle = thread::Builder::new()
            .name("exact-core-host".into())
            .spawn(move || {
                let engine = match build_engine(&w_copy.join("app.contract"), session_id) {
                    Ok(engine) => {
                        let _ = ready_tx.send(Ok(()));
                        engine
                    }
                    Err(err) => {
                        let _ = ready_tx.send(Err(err));
                        return;
                    }
                };
                let worker_state = Worker {
                    copy: w_copy,
                    source: w_source,
                    launch_designs: w_designs,
                    session_id,
                    engine: Some(engine),
                    scene: Snapshot::default(),
                    at: Revisions::default(),
                    outstanding: Vec::new(),
                    issued: Vec::new(),
                    cancelled: Vec::new(),
                    journal: Vec::new(),
                    closed: false,
                    about: w_about,
                };
                worker_loop(worker_state, rx);
            })
            .map_err(|e| format!("spawn core host worker: {e}"))?;
        match ready_rx.recv() {
            Ok(Ok(())) => {}
            Ok(Err(err)) => {
                let _ = handle.join();
                return Err(err);
            }
            Err(_) => {
                let _ = handle.join();
                return Err("core host worker exited before startup".into());
            }
        }
        Ok(Self {
            about,
            copy,
            source,
            launch_designs,
            tx: Some(tx),
            worker: Some(handle),
        })
    }
    fn replay_start(&self, dir: &Path) -> Result<Self, String> {
        let copy = dir.join("app");
        copy_app_files(&self.copy, &copy)?;
        std::fs::write(copy.join("app.contract"), &self.source)
            .map_err(|e| format!("write app.contract: {e}"))?;
        for (rel, bytes) in &self.launch_designs {
            let target = copy.join(rel);
            if let Some(parent) = target.parent() {
                std::fs::create_dir_all(parent)
                    .map_err(|e| format!("{}: {e}", parent.display()))?;
            }
            std::fs::write(&target, bytes).map_err(|e| format!("{}: {e}", target.display()))?;
        }
        Self::start(copy)
    }
}

impl Drop for CoreHost {
    fn drop(&mut self) {
        if let Some(tx) = self.tx.take() {
            let _ = tx.send(Command::Shutdown);
        }
        if let Some(handle) = self.worker.take() {
            let _ = handle.join();
        }
    }
}

impl Host for CoreHost {
    fn about(&self) -> &About {
        &self.about
    }

    fn send(&mut self, record: Record) -> Answer {
        self.send_journaled(record).answer
    }

    fn replay_copy(&self, dir: &Path) -> Result<Option<Box<dyn Host>>, String> {
        self.replay_start(dir)
            .map(|host| Some(Box::new(host) as Box<dyn Host>))
    }

    fn send_journaled(&mut self, record: Record) -> JournalReceipt {
        let Some(tx) = &self.tx else {
            return JournalReceipt::keep(Answer {
                at: Revisions::default(),
                result: Err(explained(ids::SESSION_NOT_RUNNING, "the host is closed")),
            });
        };
        let (reply_tx, reply_rx) = mpsc::channel();
        if tx
            .send(Command::Send {
                record,
                reply: reply_tx,
            })
            .is_err()
        {
            return JournalReceipt::keep(Answer {
                at: Revisions::default(),
                result: Err(explained(ids::SESSION_NOT_RUNNING, "the host is closed")),
            });
        }
        match reply_rx.recv() {
            Ok((receipt, updated_design)) => {
                if let Some(design) = updated_design {
                    self.about.design = design;
                }
                receipt
            }
            Err(_) => JournalReceipt::keep(Answer {
                at: Revisions::default(),
                result: Err(explained(ids::SESSION_NOT_RUNNING, "the host stopped")),
            }),
        }
    }
}

fn worker_loop(mut worker: Worker, rx: Receiver<Command>) {
    while let Ok(cmd) = rx.recv() {
        match cmd {
            Command::Send { record, reply } => {
                let before_design = worker.about.design.clone();
                let receipt = worker.handle(record);
                let design =
                    (worker.about.design != before_design).then(|| worker.about.design.clone());
                let _ = reply.send((receipt, design));
            }
            Command::Shutdown => break,
        }
    }
}

impl Worker {
    fn handle(&mut self, record: Record) -> JournalReceipt {
        if self.closed {
            return JournalReceipt::keep(Answer {
                at: self.at,
                result: Err(explained(ids::SESSION_NOT_RUNNING, "the host is closed")),
            });
        }
        let closing = record == Record::Close;
        let effect = matches!(
            record,
            Record::Open(_)
                | Record::Press(_)
                | Record::Type { .. }
                | Record::Back
                | Record::Scroll { .. }
                | Record::Clock { .. }
                | Record::Reply { .. }
                | Record::SetToken { .. }
        );
        let kept = effect.then(|| record.clone());
        let result = self.act(record);
        let applied = result.as_ref().is_ok_and(Answered::admits_event);
        if let (Some(record), true) = (kept, applied) {
            let verdict = result.as_ref().ok().and_then(Answered::reply_verdict);
            self.journal.push((record, verdict));
        }
        let result = if result.is_ok() && !closing {
            self.present().and(result)
        } else {
            result
        };
        JournalReceipt {
            answer: Answer {
                at: self.at,
                result,
            },
            disposition: JournalDisposition::Keep,
        }
    }

    fn engine(&mut self) -> Done<&mut HostEngine> {
        self.engine
            .as_mut()
            .ok_or_else(|| explained(ids::SESSION_NOT_RUNNING, "the host is closed"))
    }

    fn drain_work(&mut self) -> Done<()> {
        let (work, cancelled) = {
            let engine = self.engine()?;
            (engine.take_work(), engine.take_cancelled())
        };
        for w in work {
            let info = HostEngine::info(&w.capability);
            let converted = Work {
                capability: info.clone(),
                target: w.target,
                method: w.method,
                url: w.url,
                headers: w.headers,
                body: w.body,
                forced: w.forced,
            };
            self.issued.push((info, w.capability.clone()));
            self.outstanding.push((converted, w.capability));
        }
        if !cancelled.is_empty() {
            self.outstanding
                .retain(|(w, _)| !cancelled.contains(&w.capability.ticket));
            self.cancelled.extend(cancelled);
        }
        Ok(())
    }

    fn present(&mut self) -> Done<()> {
        loop {
            let revision = self
                .engine()?
                .take_revision()
                .map_err(|e| explained(ids::CLI_INTERNAL, e))?;
            let Some(revision) = revision else {
                break;
            };
            let header = revision.header;
            self.scene
                .apply(&revision)
                .map_err(|e| explained(ids::CLI_INTERNAL, e))?;
            self.at.applied = header.revision;
            let ack = Acknowledgement::new(header.session, header.revision, header.generation);
            let verdict = self.engine()?.acknowledge(ack);
            if verdict != Verdict::Accepted {
                return Err(explained(
                    ids::CLI_INTERNAL,
                    format!("engine refused acknowledgement: {verdict:?}"),
                ));
            }
            self.at.presented = header.revision;
        }
        self.drain_work()?;
        Ok(())
    }

    fn find_node(&mut self, test_id: &str) -> Done<Option<u32>> {
        let answer = self
            .engine()?
            .sync(Question::Find {
                test_id: test_id.to_owned(),
            })
            .map_err(|v| explained(ids::SESSION_REFUSED, format!("find failed: {v:?}")))?;
        match answer {
            Asked::Node(node) => Ok(node),
            _ => Err(explained(ids::CLI_INTERNAL, "unexpected sync answer")),
        }
    }

    fn target(&mut self, test_id: &str) -> Done<u32> {
        self.find_node(test_id)?.ok_or_else(|| {
            explained(
                ids::SESSION_NO_TARGET,
                format!("no node has test id `{test_id}`"),
            )
        })
    }

    fn dispatch(&mut self, event: Event) -> Done<Verdict> {
        let posted = self.engine()?.post(event);
        if posted != Verdict::Queued {
            return Ok(posted);
        }
        let verdict = self.engine()?.run();
        self.drain_work()?;
        Ok(verdict)
    }

    fn act(&mut self, record: Record) -> Done<Answered> {
        if let Some(verb) = record.verb() {
            if self.about.refuses.iter().any(|v| v == verb) {
                return Err(Box::new(self.about.refusal(verb)));
            }
        }
        Ok(match record {
            Record::Open(url) => {
                let opened = self.engine()?.open(&url).map_err(Unrouted::from);
                self.drain_work()?;
                Answered::Opened(opened)
            }
            Record::Press(test_id) => {
                let node = self.target(&test_id)?;
                let verdict = self.dispatch(Event::Press { node })?;
                engine_input(verdict)
            }
            Record::Type { test_id, text } => {
                let node = self.target(&test_id)?;
                let verdict = self.dispatch(Event::Text { node, text })?;
                engine_input(verdict)
            }
            Record::Back => {
                let verdict = self.dispatch(Event::Back)?;
                engine_input(verdict)
            }
            Record::Scroll { test_id, motion } => {
                let node = self.target(&test_id)?;
                let verdict = self.dispatch(Event::Scroll {
                    node,
                    motion,
                    position: None,
                })?;
                if verdict != Verdict::Accepted {
                    return Err(explained(
                        ids::SESSION_REFUSED,
                        format!("`{test_id}` must be a scroll container: {verdict:?}"),
                    ));
                }
                let turns = self.engine()?.turns(0);
                let position = turns
                    .last()
                    .and_then(|t| match &t.cause {
                        Cause::Event(Event::Scroll { position, .. }) => *position,
                        _ => None,
                    })
                    .ok_or_else(|| {
                        explained(ids::CLI_INTERNAL, "scroll turn recorded no position")
                    })?;
                Answered::Scrolled {
                    position,
                    through: engine_through(),
                }
            }
            Record::Clock { by_ms } => {
                let verdict = self.dispatch(Event::Clock { by_ms })?;
                if verdict != Verdict::Accepted {
                    return Err(explained(ids::SESSION_REFUSED, "clock advance refused"));
                }
                let turns = self.engine()?.turns(0);
                Answered::Clocked {
                    now_ms: clock_time(&turns),
                }
            }
            Record::Texts(id) if id.is_empty() => {
                let roots = self.scene.tables().roots.clone();
                let mut texts = Vec::new();
                for root in roots {
                    if let Ok(Asked::Texts(mut part)) =
                        self.engine()?.sync(Question::Text { node: root })
                    {
                        texts.append(&mut part);
                    }
                }
                Answered::Texts(texts)
            }
            Record::Texts(id) => {
                let texts = match self.find_node(&id)? {
                    None => Vec::new(),
                    Some(node) => match self.engine()?.sync(Question::Text { node }) {
                        Ok(Asked::Texts(texts)) => texts,
                        Ok(_) => {
                            return Err(explained(ids::CLI_INTERNAL, "unexpected text answer"))
                        }
                        Err(v) => {
                            return Err(explained(
                                ids::SESSION_REFUSED,
                                format!("text query failed: {v:?}"),
                            ))
                        }
                    },
                };
                Answered::Texts(texts)
            }
            Record::Url => Answered::Url(self.engine()?.url()),
            Record::Requests => {
                self.drain_work()?;
                Answered::Requests(self.outstanding.iter().map(|(w, _)| w.clone()).collect())
            }
            Record::Cancelled => {
                self.drain_work()?;
                Answered::Cancelled(std::mem::take(&mut self.cancelled))
            }
            Record::Reply { capability, reply } => {
                self.drain_work()?;
                if capability.session != self.session_id {
                    return Ok(Answered::Replied(Verdict::WrongSession));
                }
                let cap = self
                    .issued
                    .iter()
                    .find(|(info, _)| {
                        info.ticket == capability.ticket
                            && info.generation == capability.generation
                            && info.owner == capability.owner
                            && info.kind == capability.kind
                    })
                    .map(|(_, c)| c.clone());
                let Some(cap) = cap else {
                    return Ok(Answered::Replied(Verdict::UnknownCapability));
                };
                let verdict = self.engine()?.deliver(&cap, reply);
                if verdict.delivered() {
                    self.outstanding.retain(|(w, _)| {
                        !(w.capability.ticket == capability.ticket
                            && w.capability.generation == capability.generation
                            && w.capability.owner == capability.owner
                            && w.capability.kind == capability.kind)
                    });
                }
                self.drain_work()?;
                match verdict {
                    Verdict::CommitRefused => Answered::ReplyCommitRefused {
                        cause: "commit refused".into(),
                    },
                    Verdict::ReplyRefused => Answered::ReplyRefused {
                        cause: "reply refused".into(),
                    },
                    other => Answered::Replied(other),
                }
            }
            Record::Style { test_id, property } => {
                let node = self.find_node(&test_id)?;
                let tables = self.scene.tables();
                let shown = node
                    .map(|n| resolved_style(&tables, n, &property))
                    .transpose()
                    .map_err(|e| explained(ids::SESSION_NO_TARGET, e))?
                    .flatten();
                Answered::Style(shown)
            }
            Record::SetToken { name, value, range } => {
                if range.is_some() {
                    return Err(explained(
                        ids::SESSION_REFUSED,
                        format!("`{name}`: dial range edits are web-only"),
                    ));
                }
                let copy = self.copy.clone();
                let (_, new_design) = crate::edit_token(&copy, &name, &value, || {
                    self.rebuild_and_replay().map_err(|d| d.message)
                })
                .map_err(|e| explained(ids::SESSION_REFUSED, e))?;
                self.about.design = new_design;
                Answered::TokenSet(Applied::Replayed)
            }
            Record::Revisions => Answered::Revisions,
            Record::ReplayDrafts => Answered::ReplayDrafts(crate::ReplayDrafts {
                fields: BTreeMap::new(),
                uncommitted: None,
            }),
            Record::Relaunch => {
                self.restore_launch_files()?;
                self.reset_engine()?;
                self.journal.clear();
                self.about.design =
                    crate::revision(&self.copy).map_err(|e| explained(ids::CLI_INTERNAL, e))?;
                Answered::Relaunched
            }
            Record::Close => {
                self.engine = None;
                self.closed = true;
                self.outstanding.clear();
                self.issued.clear();
                self.cancelled.clear();
                Answered::Closed
            }
            Record::Build
            | Record::State(_)
            | Record::StyleTrace { .. }
            | Record::Inspect(_)
            | Record::PublishedSite(_)
            | Record::SelectNode(_)
            | Record::Selected { .. }
            | Record::Mounted(_)
            | Record::SetStyle { .. } => {
                return Err(Box::new(
                    self.about.refusal(record.verb().unwrap_or("unsupported")),
                ));
            }
        })
    }

    fn restore_launch_files(&self) -> Done<()> {
        let path = self.copy.join("app.contract");
        std::fs::write(&path, &self.source)
            .map_err(|e| explained(ids::CLI_INTERNAL, format!("{}: {e}", path.display())))?;
        for (rel, bytes) in &self.launch_designs {
            let target = self.copy.join(rel);
            std::fs::write(&target, bytes)
                .map_err(|e| explained(ids::CLI_INTERNAL, format!("{}: {e}", target.display())))?;
        }
        Ok(())
    }

    fn reset_engine(&mut self) -> Done<()> {
        self.session_id = self.session_id.wrapping_add(1).max(1);
        let engine = build_engine(&self.copy.join("app.contract"), self.session_id)
            .map_err(|e| explained(ids::SESSION_REFUSED, e))?;
        self.engine = Some(engine);
        self.scene = Snapshot::default();
        self.at = Revisions::default();
        self.outstanding.clear();
        self.issued.clear();
        self.cancelled.clear();
        Ok(())
    }

    fn rebuild_and_replay(&mut self) -> Done<()> {
        let journal = self.journal.clone();
        self.reset_engine()?;
        for (record, expected) in journal {
            let mut record = record;
            if let Record::SetToken { .. } = &record {
                continue;
            }
            if let Record::Reply { capability, .. } = &mut record {
                self.drain_work()?;
                let live = self
                    .outstanding
                    .iter()
                    .map(|(w, _)| &w.capability)
                    .find(|live| {
                        live.ticket == capability.ticket
                            && live.owner == capability.owner
                            && live.kind == capability.kind
                    })
                    .cloned();
                *capability = live.ok_or_else(|| {
                    explained(
                        ids::SESSION_REFUSED,
                        format!("replay did not reissue request {}", capability.ticket),
                    )
                })?;
            }
            let answered = self.act(record)?;
            if let Some(expected) = expected {
                if answered.reply_verdict() != Some(expected) {
                    return Err(explained(
                        ids::SESSION_REFUSED,
                        format!("replayed reply answered {answered:?}, expected {expected:?}"),
                    ));
                }
            }
            self.present()?;
        }
        self.present()?;
        self.cancelled.clear();
        Ok(())
    }
}

fn build_engine(contract_path: &Path, session_id: u64) -> Result<HostEngine, String> {
    let (plan, _) = contract::compile_path_mapped(contract_path).map_err(|e| e.to_string())?;
    let host = HostInputs {
        viewport: Viewport {
            width: 390.0,
            height: 844.0,
            font: 16.0,
        },
        platform: Box::new(Monospace),
        column: Column::Ios,
    };
    CoreEngine::new(Rc::new(plan), session_id, host)
}

fn resolved_style(
    scene: &exact_scene::Tables,
    node: u32,
    property: &str,
) -> Result<Option<String>, String> {
    let item = |n: u32| scene.items.iter().find(|i| i.node.node == n);
    match property {
        "text_color" => {
            let row = TextColour::of(&scene.sides).get(&u64::from(node));
            Ok(row.map(|(c, _)| format!("#{:08x}", c.light)))
        }
        "row_gap" => {
            let children = item(node).map_or(&[][..], |i| &i.children[..]);
            let mut frames = children.iter().filter_map(|&c| item(c)).map(|i| i.node);
            Ok(match (frames.next(), frames.next()) {
                (Some(a), Some(b)) => Some(format!("{}px", b.y - (a.y + a.height))),
                _ => None,
            })
        }
        _ => Err(format!(
            "no property `{property}` is read; read `text_color` or `row_gap`"
        )),
    }
}

fn clock_time(turns: &[exact_engine_api::Turn]) -> f64 {
    turns.iter().fold(0.0, |now, t| match &t.cause {
        Cause::ClockFired(firing) => firing.now_ms,
        Cause::Event(Event::Clock { by_ms: Some(ms) }) if t.verdict == Verdict::Accepted => {
            now + ms
        }
        _ => now,
    })
}

fn session_id_for(path: &Path) -> u64 {
    let bytes = path.to_string_lossy();
    let mut hash = 0xcbf2_9ce4_8422_2325u64;
    for byte in bytes.as_bytes() {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    hash.max(1)
}

fn copy_app_files(from: &Path, to: &Path) -> Result<(), String> {
    std::fs::create_dir_all(to).map_err(|e| format!("create {}: {e}", to.display()))?;
    for entry in std::fs::read_dir(from).map_err(|e| format!("read {}: {e}", from.display()))? {
        let entry = entry.map_err(|e| e.to_string())?;
        let path = entry.path();
        let name = entry.file_name();
        if name == ".exact" || name == "target" {
            continue;
        }
        let dest = to.join(&name);
        if path.is_dir() {
            copy_app_files(&path, &dest)?;
        } else if path.is_file() {
            std::fs::copy(&path, &dest)
                .map_err(|e| format!("copy {} to {}: {e}", path.display(), dest.display()))?;
        }
    }
    Ok(())
}

fn collect_designs(
    root: &Path,
    dir: &Path,
    out: &mut Vec<(PathBuf, Vec<u8>)>,
) -> Result<(), String> {
    for entry in std::fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))? {
        let path = entry.map_err(|e| e.to_string())?.path();
        if path.is_dir() {
            if !path.ends_with(".exact") {
                collect_designs(root, &path, out)?;
            }
        } else if path.extension().and_then(|ext| ext.to_str()) == Some("forma") {
            let rel = path.strip_prefix(root).unwrap_or(&path).to_path_buf();
            let bytes = std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
            out.push((rel, bytes));
        }
    }
    Ok(())
}

impl crate::StagedStyle for CoreHost {
    fn staged_style(
        &mut self,
        record: Record,
        _source_digest: &str,
        _commit: Box<dyn FnOnce() -> Result<(), String> + '_>,
    ) -> Result<crate::StyleAccepted, (Revisions, Box<Diagnostic>)> {
        let receipt = self.send_journaled(record);
        match receipt.answer.result {
            Ok(Answered::StyleSet(applied)) => Ok(crate::StyleAccepted {
                at: receipt.answer.at,
                applied,
                url: String::new(),
                work: Vec::new(),
            }),
            Ok(_) => Err((
                receipt.answer.at,
                explained(ids::CLI_INTERNAL, "the session answered another kind"),
            )),
            Err(error) => Err((receipt.answer.at, error)),
        }
    }
}

impl crate::CandidateStyle for CoreHost {
    fn replay_candidate(&self, dir: &Path) -> Result<Box<dyn crate::CandidateStyle>, String> {
        self.replay_start(dir)
            .map(|host| Box::new(host) as Box<dyn crate::CandidateStyle>)
    }
}

fn engine_through() -> Through {
    Through::Engine("the core engine host has no platform".into())
}

fn engine_input(verdict: Verdict) -> Answered {
    Answered::Input {
        verdict,
        through: engine_through(),
    }
}

fn explained(id: Id, message: impl Into<String>) -> Box<Diagnostic> {
    let title = format!("Read the rule for {}", id.name);
    let fix = Fix::command(title, Applicability::None, ["exact", "explain", id.name]);
    Box::new(Diagnostic::new(id, message).lost("Nothing ran.").fix(fix))
}
