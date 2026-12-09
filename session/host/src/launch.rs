//! Carriers shared by the resident session and its board (LLP 1172.025 A2a).
use crate::{About, Answer, Applied, CapabilityInfo, Diagnostic, Host, Record, Revisions, Work};
use std::{collections::BTreeMap, path::Path, sync::Arc};

pub type Copy = Box<dyn Host>;
pub type BoundLaunch = Box<dyn Fn(&Path) -> Result<Copy, String> + Send>;
/// Launch on the app's current files, holding resources under the given directory.
pub type Launch = Arc<dyn Fn(&Path, &Path) -> Result<Copy, String> + Send + Sync>;

/// How a carrier's event belongs in the enclosing session journal.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum JournalDisposition {
    /// Use the outer journal's ordinary admission rule.
    Keep,
    /// Keep one accepted secure type without its record. The answer can carry an error
    /// from work that followed acceptance.
    SecureType,
    /// Leave this event out of the journal.
    Omit,
}

/// The host answer and its in-process journal disposition.
pub struct JournalReceipt {
    pub answer: Answer,
    pub disposition: JournalDisposition,
}

impl JournalReceipt {
    pub fn keep(answer: Answer) -> Self {
        Self {
            answer,
            disposition: JournalDisposition::Keep,
        }
    }
}

/// A local carrier can validate its candidate and let the source owner commit before adoption.
pub trait StagedStyle: Host {
    fn staged_style(
        &mut self,
        record: Record,
        source_digest: &str,
        commit: Box<dyn FnOnce() -> Result<(), String> + '_>,
    ) -> Result<StyleAccepted, (Revisions, Box<Diagnostic>)>;
}

/// A staged host that checks a typed edit on a fresh copy of itself before adopting it.
pub trait CandidateStyle: StagedStyle {
    /// [`Host::replay_copy`], kept as a candidate host so an adopted replay still stages.
    fn replay_candidate(&self, dir: &Path) -> Result<Box<dyn CandidateStyle>, String>;
}

/// A staged carrier uses the authored place for a selected edit and its replay.
pub trait StagedStyleAt: StagedStyle {
    fn staged_style_at(
        &mut self,
        record: Record,
        place: &crate::selection::Place,
        source_digest: &str,
        commit: Box<dyn FnOnce() -> Result<(), String> + '_>,
    ) -> Result<StyleAccepted, (Revisions, Box<Diagnostic>)>;
    fn replay_style_at(&mut self, record: Record, place: &crate::selection::Place) -> Answer;
    /// A scoped carrier retains the place in its own replay journal.
    fn scoped_calls(&mut self) -> Option<&mut dyn HostedCalls>;
}

/// The in-place carrier receives the exact source and compilation the session checked.
pub trait InPlaceStyle: Host {
    fn edit_holder(&self) -> &crate::lease::Holder;
    fn send_style(&mut self, record: Record, source: CheckedStyle<'_>) -> Answer;
    fn send_token(&mut self, record: Record, checked: CheckedToken<'_>) -> Answer;
    fn send_inverse(&mut self, record: Record, splice: &SourceSplice) -> Answer;
    /// Complete any pending recovery before preparing another edit.
    fn ready(&mut self) -> Result<(), String>;
    /// Settle the offer and report the presentation if settlement reloaded the page.
    fn decide_edit(&mut self, accept: bool) -> Result<Option<Revisions>, String>;
    /// Read one frame, matching the pending offer while its write is staged, or the preceding
    /// selection when requested.
    fn position(&mut self, selection: bool) -> Result<Reopened, String>;
    fn replay_checkpoint(&mut self, replay: &mut ReplayHost<'_>) -> Result<(), String>;
    fn replay_style_at(&mut self, record: Record, place: &crate::selection::Place) -> Answer;
}

pub type ReplayHost<'a> = dyn FnMut(&mut dyn InPlaceStyle) -> Result<(), String> + 'a;

pub struct CheckedStyle<'a> {
    pub before: &'a str,
    pub after: &'a str,
    pub compiled: &'a CompiledStyle,
    pub range: [u32; 2],
    pub selected: bool,
    /// At the document boundary, claim publication if a newer value has not superseded it.
    pub claim: &'a dyn Fn() -> bool,
}

/// The candidate compilation and the authored file changed by it.
pub struct CompiledStyle {
    pub path: std::path::PathBuf,
    plan: Box<dyn std::any::Any + Send + Sync>,
}

impl CompiledStyle {
    pub fn new<T: Send + Sync + 'static>(path: std::path::PathBuf, plan: T) -> Self {
        Self {
            path,
            plan: Box::new(plan),
        }
    }

    pub fn plan<T: 'static>(&self) -> Option<&T> {
        self.plan.downcast_ref::<T>()
    }
}

fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// The exact bytes of one accepted write. The preimage range is `start..start + was.len()`.
#[derive(Clone, Debug)]
pub struct SourceSplice {
    pub file: String,
    pub start: usize,
    pub was: String,
    pub written: String,
    pub after_sha256: String,
}

impl SourceSplice {
    pub fn apply(&self, before: &str) -> Result<String, String> {
        let range = self.start..self.start + self.was.len();
        if before.get(range.clone()) != Some(&self.was) {
            return Err(format!(
                "{} changed; re-read or revert it before undoing",
                self.file
            ));
        }
        let mut after = before.to_owned();
        after.replace_range(range, &self.written);
        if sha256_hex(after.as_bytes()) != self.after_sha256 {
            return Err(format!(
                "{} changed; re-read or revert it before undoing",
                self.file
            ));
        }
        Ok(after)
    }
}

pub struct CheckedToken<'a> {
    /// Stage the checked design against the same preimage the page holds.
    pub stage: &'a mut dyn FnMut(&str, &str) -> Result<(), String>,
    pub claim: &'a dyn Fn() -> bool,
}

pub fn superseded_edit(at: Revisions, verb: &str) -> Answer {
    let id = exact_diag::ids::SESSION_REFUSED;
    let refusal = Diagnostic::new(id, "A newer value superseded this edit")
        .lost("Nothing ran.")
        .fix(exact_diag::Fix::command(
            "Use the latest value",
            exact_diag::Applicability::None,
            ["exact", "help", verb],
        ));
    Answer {
        at,
        result: Err(Box::new(refusal)),
    }
}

/// A staged launch can opt in to scoped replay with a reply journal.
pub trait ScopedStyle: StagedStyle {
    fn calls(&mut self) -> &mut dyn HostedCalls;
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReplayPoint {
    pub events: usize,
    pub edits: usize,
    pub answer: u64,
    pub pending_calls: bool,
}

pub type CheckReached<'a> = dyn Fn(String, &[Work<CapabilityInfo>]) -> Result<(), String> + 'a;

pub struct ReplayCheck<'a> {
    pub reached: &'a CheckReached<'a>,
    pub texts: &'a [(usize, String, Vec<String>)],
}

#[derive(serde::Deserialize)]
pub struct Reopened {
    pub at: Revisions,
    pub url: String,
    pub work: Vec<Work<CapabilityInfo>>,
}

/// Post a wake to the session owner.
pub type HostWake = Arc<dyn Fn() + Send + Sync>;

pub trait HostedCalls {
    fn replay_point(&self) -> ReplayPoint;
    fn observe(&mut self) -> Result<Reopened, String>;
    /// Rebuild a candidate from a held journal prefix. The live host remains authoritative
    /// until the candidate reproduces the recorded outcomes and observations.
    fn reopen(&mut self, point: ReplayPoint, check: ReplayCheck<'_>) -> Result<Reopened, String>;
    /// The session owner posts this host back to itself when a carrier notice arrives.
    fn set_wake(&mut self, wake: Option<HostWake>);
    /// Deliver from the carrier mailbox without waiting for another notice.
    fn wake(&mut self) -> Result<(), String>;
}

pub struct StyleAccepted {
    pub at: Revisions,
    pub applied: Applied,
    pub url: String,
    pub work: Vec<Work<CapabilityInfo>>,
}

type InPlaceLaunch =
    Arc<dyn Fn(&Path, &Path) -> Result<Box<dyn InPlaceStyle>, String> + Send + Sync>;

type CandidateLaunch =
    Arc<dyn Fn(&Path, &Path) -> Result<Box<dyn CandidateStyle>, String> + Send + Sync>;

type StagedLaunch<T> = Arc<dyn Fn(&Path, &Path) -> Result<T, String> + Send + Sync>;

#[derive(Clone)]
enum Carrier {
    Plain(Launch),
    InPlace(InPlaceLaunch),
    Candidate(CandidateLaunch),
    Staged(StagedLaunch<Launched>),
}

pub enum Launched {
    Plain(Copy),
    InPlace(Box<dyn InPlaceStyle>),
    Candidate(Box<dyn CandidateStyle>),
    Staged(Box<dyn StagedStyle>),
    Scoped(Box<dyn ScopedStyle>),
    StagedAt(Box<dyn StagedStyleAt>),
}

impl<T: StagedStyle + 'static> From<Box<T>> for Launched {
    fn from(host: Box<T>) -> Self {
        Self::Staged(host)
    }
}

impl From<Box<dyn StagedStyle>> for Launched {
    fn from(host: Box<dyn StagedStyle>) -> Self {
        Self::Staged(host)
    }
}

impl Launched {
    pub fn calls(&mut self) -> Option<&mut dyn HostedCalls> {
        match self {
            Self::Scoped(host) => Some(host.calls()),
            Self::StagedAt(host) => host.scoped_calls(),
            Self::Plain(_) | Self::InPlace(_) | Self::Candidate(_) | Self::Staged(_) => None,
        }
    }

    pub fn staged(&mut self) -> Option<&mut dyn StagedStyle> {
        match self {
            Self::Plain(_) | Self::InPlace(_) => None,
            Self::Candidate(host) => Some(host.as_mut()),
            Self::Staged(host) => Some(host.as_mut()),
            Self::Scoped(host) => Some(host.as_mut()),
            Self::StagedAt(host) => Some(host.as_mut()),
        }
    }

    pub fn staged_at(&mut self) -> Option<&mut dyn StagedStyleAt> {
        match self {
            Self::StagedAt(host) => Some(host.as_mut()),
            _ => None,
        }
    }

    /// A fresh copy of this host for a replay, as the same kind of host; `None` when the
    /// carrier launches its replay itself.
    pub fn replay_candidate(&self, dir: &Path) -> Result<Option<Launched>, String> {
        match self {
            Self::Plain(host) => Ok(host.replay_copy(dir)?.map(Self::Plain)),
            Self::Candidate(host) => host.replay_candidate(dir).map(Self::Candidate).map(Some),
            Self::InPlace(_) | Self::Staged(_) | Self::Scoped(_) | Self::StagedAt(_) => Ok(None),
        }
    }
}

impl Host for Launched {
    fn about(&self) -> &About {
        match self {
            Self::Plain(host) => host.about(),
            Self::InPlace(host) => host.about(),
            Self::Candidate(host) => host.about(),
            Self::Staged(host) => host.about(),
            Self::Scoped(host) => host.about(),
            Self::StagedAt(host) => host.about(),
        }
    }

    fn send(&mut self, record: Record) -> Answer {
        match self {
            Self::Plain(host) => host.send(record),
            Self::InPlace(host) => host.send(record),
            Self::Candidate(host) => host.send(record),
            Self::Staged(host) => host.send(record),
            Self::Scoped(host) => host.send(record),
            Self::StagedAt(host) => host.send(record),
        }
    }

    fn replay_copy(&self, dir: &Path) -> Result<Option<Copy>, String> {
        if let Self::Plain(host) = self {
            return host.replay_copy(dir);
        }
        Ok(None)
    }

    fn send_journaled(&mut self, record: Record) -> JournalReceipt {
        match self {
            Self::Plain(host) => host.send_journaled(record),
            Self::InPlace(host) => host.send_journaled(record),
            Self::Candidate(host) => host.send_journaled(record),
            Self::Staged(host) => host.send_journaled(record),
            Self::Scoped(host) => host.send_journaled(record),
            Self::StagedAt(host) => host.send_journaled(record),
        }
    }
}

#[derive(Clone, Default)]
pub struct Hosts(BTreeMap<String, Carrier>);
impl Hosts {
    pub fn carrier(mut self, name: &str, launch: Launch) -> Self {
        self.0.insert(name.into(), Carrier::Plain(launch));
        self
    }
    pub fn carrier_with_in_place_style(mut self, name: &str, launch: InPlaceLaunch) -> Self {
        self.0.insert(name.into(), Carrier::InPlace(launch));
        self
    }
    pub fn carrier_with_candidate_style(mut self, name: &str, launch: CandidateLaunch) -> Self {
        self.0.insert(name.into(), Carrier::Candidate(launch));
        self
    }
    pub fn carrier_with_staged_style<T: Into<Launched> + 'static>(
        mut self,
        name: &str,
        launch: StagedLaunch<T>,
    ) -> Self {
        let launch = Arc::new(move |app: &Path, dir: &Path| launch(app, dir).map(Into::into));
        self.0.insert(name.into(), Carrier::Staged(launch));
        self
    }
    /// A carrier already bound to its app, for callers holding one session's files.
    pub fn with(self, name: &str, launch: BoundLaunch) -> Self {
        let launch = std::sync::Mutex::new(launch);
        self.carrier(
            name,
            Arc::new(move |_, dir| launch.lock().map_err(|e| e.to_string())?(dir)),
        )
    }
    pub fn carries_in_place_style(&self, host: &str) -> bool {
        matches!(self.0.get(host), Some(Carrier::InPlace(_)))
    }
    pub fn carries(&self, host: &str) -> bool {
        self.0.contains_key(host)
    }
    /// `name` is independent of the carrier, so `web#detail` can run beside `web#list`.
    pub fn launch(&self, host: &str, app: &Path, dir: &Path) -> Result<Copy, String> {
        Ok(match self.launch_resident(host, app, dir)? {
            Launched::Plain(host) => host,
            Launched::InPlace(host) => host,
            Launched::Candidate(host) => host,
            Launched::Staged(host) => host,
            Launched::Scoped(host) => host,
            Launched::StagedAt(host) => host,
        })
    }
    pub fn launch_resident(&self, host: &str, app: &Path, dir: &Path) -> Result<Launched, String> {
        let launch = self
            .0
            .get(host)
            .ok_or_else(|| format!("no carrier `{host}`; register it before launching"))?;
        let copy = match launch {
            Carrier::Plain(launch) => Launched::Plain(launch(app, dir)?),
            Carrier::InPlace(launch) => Launched::InPlace(launch(app, dir)?),
            Carrier::Candidate(launch) => Launched::Candidate(launch(app, dir)?),
            Carrier::Staged(launch) => launch(app, dir)?,
        };
        if copy.about().host != host {
            return Err(format!("`{host}` states it is `{}`", copy.about().host));
        }
        Ok(copy)
    }
}

fn design_path(app: &Path) -> Option<std::path::PathBuf> {
    let manifest: Option<serde_json::Value> = std::fs::read_to_string(app.join("app.json"))
        .ok()
        .and_then(|text| serde_json::from_str(&text).ok());
    manifest
        .and_then(|json| json.get("forma")?.as_str().map(|p| app.join(p)))
        .or_else(|| {
            let beside = app.join("app.forma");
            beside.is_file().then_some(beside)
        })
}

/// The revision a launch reads. A missing optional design is distinct from an empty one;
/// an unreadable source or design refuses launch rather than manufacturing a revision.
pub fn revision(app: &Path) -> Result<String, String> {
    let entry = app.join("app.contract");
    let read = |path: &Path| {
        std::fs::read(path)
            .map_err(|e| format!("Cannot read {} ({e}). Restore it.", path.display()))
    };
    let design = design_path(app)
        .as_deref()
        .map(read)
        .transpose()?
        .unwrap_or_default();
    Ok(revision_of(&design, &read(&entry)?))
}

/// A carrier's in-memory design and source use the same revision as a fresh launch.
pub fn revision_of(design: &[u8], source: &[u8]) -> String {
    let mut hash: u64 = 0xcbf29ce484222325;
    for bytes in [design, source] {
        for byte in bytes.iter().chain(&[0xff]) {
            hash = (hash ^ *byte as u64).wrapping_mul(0x100000001b3);
        }
    }
    format!("{hash:016x}")
}
