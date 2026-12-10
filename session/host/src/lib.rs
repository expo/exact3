//! The records a resident session and a running host exchange (LLP 1172.025 A2a). A host
//! holds one running app; the session sends it one record at a time and takes one answer.
//! The records are serializable, so a carrier sends them over a socket or DevTools; nothing
//! here names the carrier. The session's own engine is the host [`ENGINE`], with no platform.
//!
//! Not here yet, and where each attaches:
//! - waits: the session evaluates them over these answers, so they need no record;
//! - plan swap: a record that carries a new plan, once a host can swap one (LLP 1177 §2
//!   item 1), answered like `Open`;
//! - the presentation protocol (resize, acknowledge, refuse) and platform observations,
//!   which stay between a host and its own engine;
//! - the lease (LLP 1172.025 A7), which a carrier takes before it launches a host.
#![forbid(unsafe_code)]
pub mod edit_timing;
pub mod lease;
pub mod stage;
pub use exact_diag::Diagnostic;
use exact_diag::{ids, Applicability, Fix};
use exact_engine_api::Refusal;
pub use exact_engine_api::{CapabilityInfo, Reply as Completion, Site, Ticket, Verdict, Work};
pub use exact_engine_api::{ScrollMotion, ScrollPosition};
use exact_location::Reason;
use serde::{Deserialize, Serialize};
use std::io::{self, BufRead};
mod build;
mod launch;
#[cfg(not(target_os = "ios"))]
pub use build::BuildPublication;
pub use build::{splice_range, BuildInput, BuildRecord, BuildStatus, BuildStep};
pub use launch::{
    revision, revision_of, superseded_edit, CandidateStyle, CheckedStyle, CheckedToken,
    CompiledStyle, Copy, HostWake, HostedCalls, Hosts, InPlaceStyle, JournalDisposition,
    JournalReceipt, Launch, Launched, Reopened, ReplayCheck, ReplayHost, ReplayPoint, ScopedStyle,
    SourceSplice, StagedStyle, StagedStyleAt, StyleAccepted,
};

/// Compare released requests across worlds whose capabilities are minted separately.
pub fn same_request<C, D>(before: &Work<C>, after: &Work<D>) -> bool {
    let Work {
        capability: _,
        target,
        method,
        url,
        headers,
        body,
        forced,
        cacheable: _,
    } = before;
    target == &after.target
        && method == &after.method
        && url == &after.url
        && headers == &after.headers
        && body == &after.body
        && forced == &after.forced
}

/// The session's own engine as a host: the one with no platform, named when none is.
pub const ENGINE: &str = "engine";

/// Read one reply of at most 16 MiB, including its newline. A partial line can
/// be resumed after an interrupted watch without starting its limit over.
pub fn read_reply(from: &mut impl BufRead, line: &mut Vec<u8>) -> io::Result<usize> {
    const LIMIT: usize = 16 * 1024 * 1024;
    let start = line.len();
    loop {
        let chunk = match from.fill_buf() {
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            result => result?,
        };
        let end = chunk.iter().position(|&byte| byte == b'\n');
        let count = end.map_or(chunk.len(), |at| at + 1);
        if count > LIMIT.saturating_sub(line.len()) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Host reply exceeds 16 MiB.",
            ));
        }
        line.extend_from_slice(&chunk[..count]);
        from.consume(count);
        if count == 0 || end.is_some() {
            return Ok(line.len() - start);
        }
    }
}

/// A literal style value or removal of its authored attribute.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum StyleChange<S = String> {
    /// Replace or insert this literal.
    Set(S),
    /// Remove the authored attribute.
    Remove,
}

impl<S> From<S> for StyleChange<S> {
    fn from(value: S) -> Self {
        Self::Set(value)
    }
}

impl From<&str> for StyleChange {
    fn from(value: &str) -> Self {
        Self::Set(value.into())
    }
}

impl<'a> From<&'a String> for StyleChange<&'a str> {
    fn from(value: &'a String) -> Self {
        Self::Set(value.as_str())
    }
}

impl<'a> From<&'a StyleChange> for StyleChange<&'a str> {
    fn from(change: &'a StyleChange) -> Self {
        match change {
            StyleChange::Set(value) => Self::Set(value.as_str()),
            StyleChange::Remove => Self::Remove,
        }
    }
}

pub mod selection;

/// What the session asks of a host.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Record {
    /// The build record already kept by this host; reading performs no build.
    Build,
    /// The committed values of these root state paths, in the persisted text form.
    State(StateRead),
    /// Boot the app at a URL, or navigate it there.
    StyleTrace {
        test_id: String,
        property: String,
    },
    Open(String),
    /// Press the first node with this test id.
    Press(String),
    /// Type `text` as the whole value of the field with this test id.
    Type {
        test_id: String,
        text: String,
    },
    Back,
    Scroll {
        test_id: String,
        motion: ScrollMotion,
    },
    Clock {
        by_ms: Option<f64>,
    },
    /// The texts under the first node with this test id, in tree order; none when no node
    /// has it.
    Texts(String),
    Url,
    /// Released requests not yet answered or cancelled, in release order.
    Requests,
    /// Requests cancelled since the last `Cancelled`, in order.
    Cancelled,
    /// Deliver a completion to a request, named as `Requests` named it.
    Reply {
        capability: CapabilityInfo,
        reply: Completion,
    },
    /// Where the first node with this test id came from.
    Inspect(String),
    PublishedSite(String),
    SelectNode(selection::Candidate),
    /// Read a node only while its presentation and mounted identity still match.
    Selected {
        expected: selection::PresentedNode,
        property: Option<String>,
    },
    /// Every node presented now that one of these plan sites made: `lookup`'s answer.
    Mounted(Vec<u64>),
    /// Resolve a source position against the mounted plan. A browser uses the supplied
    /// sites only while its active document has their source revision.
    MountedAt {
        place: SourcePosition,
        sites: Vec<u64>,
        source_revision: String,
    },
    /// Apply a design token's new value, in place or by relaunch and journal replay.
    /// The design file is the session's: a host changes only its running app.
    SetToken {
        name: String,
        value: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        range: Option<DialRange>,
    },
    /// Set the value the app's source writes for `property` on the element whose `testId`
    /// it writes as this literal: a typed edit, in place or by relaunch and journal replay.
    /// The source is the session's, which checked the edit before sending it: a host
    /// changes only its running app.
    SetStyle {
        test_id: String,
        property: String,
        value: StyleChange,
    },
    /// The value `property` resolves to on the first node with this test id, as presented.
    /// It serves `set-token`, whose edits it observes, and so `set-style`'s.
    Style {
        test_id: String,
        property: String,
    },
    /// Nothing but the revisions every answer states.
    Revisions,
    /// Mounted native field values for the carrier's pre-commit replay comparison.
    ReplayDrafts,
    /// End the app and start the one it launched with: nothing it held survives.
    Relaunch,
    /// End the app and release its lease; every later record is refused.
    Close,
}

/// A one-based position in a publicly named source file.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourcePosition {
    pub file: String,
    pub line: u32,
    /// Omit the column to use the line's first nonblank character.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub col: Option<u32>,
}

impl SourcePosition {
    /// Read an omitted column from the source snapshot, leaving an explicit one intact.
    pub fn resolve_column<'a>(
        &mut self,
        source: impl FnOnce(&str) -> Option<&'a str>,
    ) -> Option<u32> {
        self.col = self.col.or_else(|| {
            let line = source(&self.file)?
                .lines()
                .nth(self.line.checked_sub(1)? as usize)?;
            u32::try_from(line.len() - line.trim_start().len() + 1).ok()
        });
        self.col
    }
}

/// A position resolved against a carrier's development table.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Located {
    pub file: String,
    pub range: [u32; 2],
    pub position: [u32; 4],
    pub sites: Vec<u64>,
    pub nodes: Vec<exact_engine_api::Mounted>,
}

/// The closed range to install with a numeric dial's first authored value.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct DialRange {
    pub bounds: String,
    pub step: Option<String>,
}

impl Record {
    pub fn set_token(name: String, value: String) -> Self {
        Self::SetToken {
            name,
            value,
            range: None,
        }
    }

    /// The operation table's verb this record serves (LLP 1172.025 A4); `None` for a record
    /// every host answers.
    pub fn verb(&self) -> Option<&'static str> {
        Some(match self {
            Record::Build => "why",
            Record::StyleTrace { .. } => "style",
            Record::Open(_) => "open",
            Record::Press(_) => "press",
            Record::Type { .. } => "type",
            Record::Back => "back",
            Record::Scroll { .. } => "scroll",
            Record::Clock { .. } => "clock",
            Record::Texts(_) => "show",
            Record::State(_) => "wait",
            Record::Requests => "requests",
            Record::Reply { .. } => "answer",
            Record::Inspect(_) | Record::PublishedSite(_) => "inspect",
            Record::SelectNode(_) => "select",
            Record::Selected { property: None, .. } => "inspect",
            Record::Selected { .. } => "style",
            Record::Mounted(_) | Record::MountedAt { .. } => "lookup",
            Record::SetToken { .. } | Record::Style { .. } => "set-token",
            Record::SetStyle { .. } => "set-style",
            Record::Relaunch => "reopen",
            Record::Url
            | Record::Cancelled
            | Record::Revisions
            | Record::ReplayDrafts
            | Record::Close => return None,
        })
    }
}

/// State paths addressed by the schema in which the wait was compiled.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StateRead {
    pub paths: Vec<String>,
    pub schema: String,
}

impl StateRead {
    pub fn check_schema(&self, held: &str) -> Result<(), String> {
        if self.schema == held {
            Ok(())
        } else {
            Err("state schema mismatch. Close and open the app on the current source.".into())
        }
    }
}

/// One answer per record, of the record's own kind.
#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Answered {
    Build(BuildRecord),
    /// Each asked state path's committed value, or why the host cannot read one.
    State(Result<Vec<String>, String>),
    /// The canonical URL, or the router's refusal.
    StyleTrace(exact_style_api::StyleTrace),
    Opened(Result<String, Unrouted>),
    /// A press, a typing or a Back: the engine's verdict on its turn, and how it got there.
    Input {
        verdict: Verdict,
        through: Through,
    },
    Scrolled {
        position: ScrollPosition,
        through: Through,
    },
    Clocked {
        now_ms: f64,
    },
    Texts(Vec<String>),
    Url(String),
    Requests(Vec<Work<CapabilityInfo>>),
    Cancelled(Vec<Ticket>),
    /// The completion door's verdict.
    Replied(Verdict),
    /// A delivered reply whose commit was refused, with the engine's recorded cause.
    ReplyCommitRefused {
        cause: String,
    },
    /// A spent invalid reply, with the engine's recorded cause.
    ReplyRefused {
        cause: String,
    },
    /// The node's source range and winning tokens, and the name of the file the range is in.
    Inspected {
        file: String,
        site: Site,
    },
    PublishedSite {
        file: String,
        site: Site,
        source_revision: String,
    },
    SelectionRead(Result<selection::Found, selection::Absence>),
    SelectionStale(selection::StaleSelection),
    /// The nodes presented now that the asked plan sites made, in tree order.
    Mounted(Vec<exact_engine_api::Mounted>),
    /// An interim carrier resolves the position against its mounted table.
    Located(Option<Located>),
    /// A token edit applied, and how.
    TokenSet(Applied),
    /// A typed edit applied, and how.
    StyleSet(Applied),
    /// `#rrggbbaa` for a colour, `<n>px` for a length; none where no node has the test id
    /// or it presents none.
    Style(Option<String>),
    Revisions,
    /// Field text and any native value that differs from the applied scene.
    ReplayDrafts(ReplayDrafts),
    Relaunched,
    Closed,
}

impl Answered {
    pub fn reply_verdict(&self) -> Option<Verdict> {
        match self {
            Self::Replied(verdict) => Some(*verdict),
            Self::ReplyCommitRefused { .. } => Some(Verdict::CommitRefused),
            Self::ReplyRefused { .. } => Some(Verdict::ReplyRefused),
            _ => None,
        }
    }

    /// Whether this answer admits an external event to a replay journal.
    pub fn admits_event(&self) -> bool {
        match self {
            Self::Opened(opened) => opened.is_ok(),
            Self::Replied(_) | Self::ReplyCommitRefused { .. } | Self::ReplyRefused { .. } => {
                self.reply_verdict().is_some_and(Verdict::delivered)
            }
            _ => true,
        }
    }
}

#[derive(Debug, Serialize, Deserialize)]
pub struct ReplayDrafts {
    pub fields: std::collections::BTreeMap<u32, String>,
    pub uncommitted: Option<u32>,
}

/// How a host applied a token or typed edit, since a person watching sees the difference.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Applied {
    /// In place: state and outstanding capabilities stay; applied advances by at least
    /// one and by no more than the reference presenting every revision as each record ends.
    Kept,
    /// The source is saved and the web page opens its URL on a new publication.
    Reopen,
    /// Relaunch on the edited source and replay the journal. Revisions restart. Inputs
    /// sent through the session reproduce their visible values, URL and outstanding work.
    /// Direct platform edits, first responder and scroll position outside those records
    /// are outside the journal. A carrier can refuse an observed mismatch before adoption.
    /// Outstanding requests receive fresh capabilities.
    /// Old capabilities are refused; completions using the new capabilities can land.
    Replayed,
}

/// How an input reached the app (LLP 1172.010 E8).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Through {
    /// The platform's own path: its hit test, its editor, its navigation.
    Platform,
    /// Straight to the engine, and why.
    Engine(String),
}

/// A host's revisions as it answers: `presented <= applied`, texts are read at `applied`,
/// and `applied` advances exactly when the app's engine publishes a revision. Both are the
/// engine's revision numbers, zero at launch and never going backwards before a relaunch;
/// over records whose turns publish, `applied` advances by at least one and by no more than
/// the engine's numbers do when each revision is presented as its record ends. A replayed
/// token edit has a fresh launch's revisions, checked by relaunch and replay on that design.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Revisions {
    pub applied: u64,
    pub presented: u64,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Answer {
    pub at: Revisions,
    /// A refusal is the diagnostic record (LLP 1172.025 A5).
    pub result: Result<Answered, Box<Diagnostic>>,
}

impl Answer {
    pub fn edit_reloaded(&mut self, at: Revisions) {
        if let Ok(Answered::StyleSet(applied) | Answered::TokenSet(applied)) = &mut self.result {
            *applied = Applied::Reopen;
            self.at = at;
        }
    }
}

/// What a host states when it is launched.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct About {
    /// What a command names it by: [`ENGINE`], or a host of the operation table.
    pub host: String,
    /// Digest of the source and design held by this running host.
    pub design: String,
    /// The platform whose own input path it takes; `None` for the engine.
    pub platform: Option<String>,
    /// The verbs it refuses by name.
    pub refuses: Vec<String>,
}

impl About {
    /// The refusal of `verb` by name, as every host spells it.
    pub fn refusal(&self, verb: &str) -> Diagnostic {
        let host = &self.host;
        let fact = format!("`{verb}` is not done on `{host}`");
        let title = format!("See where `{verb}` runs");
        let fix = Fix::command(title, Applicability::None, ["exact", "help", verb]);
        let message = format!("`{verb}` does not run on `{host}`");
        let d = Diagnostic::new(ids::CLI_HOST_UNSUPPORTED, message).lost("Nothing ran.");
        d.host_fact(host, fact).fix(fix)
    }
}

/// A running host. A carrier launches one for a session, on resources the session leases
/// (LLP 1172.025 A7), and it states its [`About`]; launching is the carrier's constructor.
/// A carrier cannot implement the host interface with thread-local mutable state.
/// ```compile_fail
/// use exact_session_host::{About, Answer, Host, Record};
/// struct Local(std::rc::Rc<()>);
/// impl Host for Local {
///     fn about(&self) -> &About { unreachable!() }
///     fn send(&mut self, _: Record) -> Answer { unreachable!() }
/// }
/// ```
pub trait Host: Send {
    fn about(&self) -> &About;
    /// Act on one record and answer it.
    fn send(&mut self, record: Record) -> Answer;
    /// Launch a replay candidate from private captured files, when the carrier holds them.
    fn replay_copy(&self, _dir: &std::path::Path) -> Result<Option<Box<dyn Host>>, String> {
        Ok(None)
    }
    /// Act on one record and report how the enclosing session should journal it.
    fn send_journaled(&mut self, record: Record) -> JournalReceipt {
        JournalReceipt::keep(self.send(record))
    }
}

/// A URL no route matched: the router's refusal, its fix as owned text, since the engine
/// keeps it as static text.
#[derive(Debug, Serialize, Deserialize)]
pub struct Unrouted {
    pub reason: Reason,
    pub detail: String,
    pub fix: String,
}

impl From<Refusal> for Unrouted {
    fn from(
        Refusal {
            reason,
            detail,
            fix,
        }: Refusal,
    ) -> Self {
        let fix = fix.to_string();
        Self {
            reason,
            detail,
            fix,
        }
    }
}

impl Unrouted {
    /// The refusal again. A client keeps its fix for as long as it runs, one per refused
    /// open it reads.
    pub fn refusal(self) -> Refusal {
        let (reason, detail, fix) = (self.reason, self.detail, self.fix.leak());
        Refusal {
            reason,
            detail,
            fix,
        }
    }
}
