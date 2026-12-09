//! Engine-independent origin collection state machine, fold/window/paging algorithms,
//! and host launch time context (LLP 1172.026.006, LLP 1230 D3).

#![forbid(unsafe_code)]
#![deny(missing_docs)]

use exact_plan::collection::{Declaration, SERVED};
use exact_plan::{ActionsId, Plan, SlotsId, Value};
use std::cell::RefCell;
use std::collections::{BTreeMap, VecDeque};

mod answers;
mod capture;
mod fold;
mod paged;
pub mod time;

use fold::{Moved, Order, Run, Shape, Step};
#[cfg(debug_assertions)]
#[doc(hidden)]
pub use paged::PageSeed;
pub use paged::{PageLinks, PageWindow};
pub use time::MAX_CLOCK_MS;

/// Whether an admitted plan selects Notebook's increasing write stamps.
pub use exact_plan::collection::notebook_write_stamps;

/// The settled origin head, in the runner's own terms (LLP 1172.026.006 §3).
#[derive(Clone, Copy, Default, PartialEq, Eq)]
#[allow(missing_docs)]
pub struct Head {
    pub seq: u64,
    pub last_op: Option<Op>,
}

/// An operation identity: the writer epoch and a checked counter (§4).
#[derive(Clone, Copy, PartialEq, Eq)]
#[allow(missing_docs)]
pub struct Op {
    pub epoch: u64,
    pub counter: u64,
}

/// One field of a captured row, of the kind its declaration names.
#[derive(Clone, PartialEq)]
#[allow(missing_docs)]
pub enum Field {
    Text(String),
    Number(f64),
    Bool(bool),
}

impl Field {
    /// The field as a row holds it.
    #[inline]
    pub(crate) fn value(&self) -> Value {
        match self {
            Field::Text(s) => Value::str(s),
            Field::Number(n) => Value::Number(*n),
            Field::Bool(b) => Value::Bool(*b),
        }
    }
}

/// One captured point, in execution order, checked against the row's declared fields.
/// An `Add` row already holds its made key. A `Set` names its fields as `(place, value)`:
/// places in the row, ascending, never the key's (LLP 1203.001 §3). Only the port turns a
/// place into a field's number.
#[derive(Clone, PartialEq)]
#[allow(missing_docs)]
pub enum Point {
    Add(Vec<Field>),
    Put(Vec<Field>),
    Set {
        key: String,
        fields: Vec<(u32, Field)>,
    },
    Remove(String),
}

/// The most points one turn admits as one edit (§4).
pub const MAX_POINTS: usize = 8;

/// What the runner asks of the origin port, in issue order.
#[derive(Clone, PartialEq)]
#[allow(missing_docs)]
pub enum OriginWork {
    Open,
    Edit {
        op: Op,
        expected: Head,
        points: Vec<Point>,
    },
    /// Read from the start, forward, up to `limit` rows at the settled head. `read` names
    /// this demand; a newer one supersedes it.
    Read {
        read: u64,
        limit: usize,
    },
}

/// The failure code of a collection whose stored rows this session no longer knows: an edit
/// or a served reply whose outcome is unknown, or a store another writer took.
pub const RECOVERY: &str = "collection-recovery";

/// A port refusal or remedy as the app reads it: `failure(x)`'s code, message and reason.
#[derive(Clone, PartialEq, Eq)]
#[allow(missing_docs)]
pub struct PortRefusal {
    pub code: &'static str,
    pub message: String,
    pub reason: String,
}

/// A port answer, delivered through the selected door as its own turn.
#[derive(Clone, PartialEq)]
#[allow(missing_docs)]
pub enum OriginAnswer {
    Opened(Result<Head, PortRefusal>),
    Committed {
        op: Op,
        head: Head,
    },
    Refused {
        op: Op,
        why: PortRefusal,
    },
    Reconcile {
        op: Op,
    },
    /// The answer to read `read`: rows in ascending key order at `head`.
    Window {
        read: u64,
        rows: Result<(Head, Vec<Value>), PortRefusal>,
    },
    /// A served collection's source answered and its rows are posted to be committed: the
    /// reply's own turn, which writes nothing.
    Sourced,
    /// A served collection's source answered: its rows committed at the source's head, or
    /// why its reply was refused (the request, its decoding, its rows or their commit).
    Served(Result<Head, PortRefusal>),
    /// A page of a paged served collection committed at `head`: `more` while its load has
    /// pages to come, and `rows`, the page's rows as the window shows them, applied to the
    /// window shown (LLP 1172.026 §1.2) by the entries [`PageLinks`] selects.
    Paged {
        head: Head,
        more: bool,
        rows: Vec<Value>,
    },
}

/// Where the 16-byte draws for made keys come from (LLP 1172.026.006 §3).
#[allow(missing_docs)]
pub enum Draws {
    /// A live source, consumed once per reached `add`.
    Live(Box<dyn FnMut() -> [u8; 16]>),
    /// A recorded session's draws, consumed in the order they were recorded.
    Replay(VecDeque<RecordedDraw>),
}

/// One consumed draw: the evaluation that consumed it, the placement, and its bytes.
#[derive(Clone, PartialEq, Eq)]
#[allow(missing_docs)]
pub struct RecordedDraw {
    pub turn: u64,
    pub site: u32,
    pub bytes: Vec<u8>,
}

/// Why a replayed session's draws do not fit what it reaches.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[allow(missing_docs)]
pub enum DrawRefusal {
    /// A reached `add` has no recorded draw for its turn.
    Missing { turn: u64, site: u32 },
    /// A recorded draw for this turn was not consumed.
    Extra { turn: u64, site: u32 },
    /// A recorded draw is not 16 bytes.
    Truncated { turn: u64, site: u32, len: usize },
    /// The next recorded draw belongs to another placement.
    Order { turn: u64, site: u32, recorded: u32 },
}

impl DrawRefusal {
    /// Capability requirement violated by this replay refusal.
    #[inline]
    pub fn capability(self) -> &'static str {
        match self {
            Self::Missing { .. } => "a recorded draw for this add: replay the whole session",
            Self::Extra { .. } => "no further recorded draw in this turn: replay the whole session",
            Self::Truncated { .. } => "a 16-byte recorded draw: record draws, not a launch seed",
            Self::Order { .. } => "the recorded draw order: replay draws as recorded",
        }
    }
}

/// Development counts of the collection's work, read by the cost law's check.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
#[allow(missing_docs)]
pub struct OriginCounts {
    pub edits: usize,
    pub head_uses: usize,
    pub reads: usize,
    pub read_rows: usize,
    pub entering: usize,
    pub changed: usize,
    pub leaving: usize,
    pub captures: usize,
    /// Generated add keys materialized as VM values for write-result locals.
    #[cfg(debug_assertions)]
    pub add_result_values: usize,
    #[cfg(debug_assertions)]
    pub stamp_floor_reads: usize,
    #[cfg(debug_assertions)]
    pub stamped_points: usize,
    /// Rows a point's searches or cutoff check read.
    pub probes: usize,
    /// Retained row references moved to another slot by an effective point.
    pub shifts: usize,
    /// Rows a window's diff visited: each row of the old base, each row of the edits it
    /// covers and each incoming row, once.
    pub diffed: usize,
    /// Row references copied: into the run a fold or an admission starts from, into a
    /// window slot's list, and into the base a window builds.
    pub copied: usize,
    /// Keys a window's validation visited.
    pub validated: usize,
    /// Changes to the presented run: an admission, a refusal or a window.
    pub updates: usize,
    /// Commits that published owed projections, accepted or refused.
    pub publications: usize,
}

/// Where the collection stands with its port.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    /// The open is outstanding.
    Opening,
    /// The first window's read is outstanding.
    Reading,
    /// Writes are admitted while fewer than [`MAX_WAITING`] admitted edits have no
    /// outcome; one is posted at a time.
    Open,
    /// The open or a window was refused; writes are refused at admission.
    Failed,
    /// The port could not say whether the posted edit applied. Final in this slice:
    /// the collection has failed by name (`collection-recovery`), the edit stays pending
    /// (only reconciliation settles it, LLP 1172.026.006 §6, a later slice), and every
    /// later answer, for that operation or any other, is refused before it is spent and
    /// changes nothing.
    Reconciling,
}

/// A named write reached in a turn: its pending and result slots, and their values when
/// the turn began, which a discarded edit restores.
struct Named {
    pending: SlotsId,
    result: SlotsId,
    before: (Value, Value),
}

/// What a refused admission journals. A flat or unstamped origin holds at most one line; a
/// stamped origin's reached unnamed sites, with the refusal they report, take one box that
/// only a stamped write allocates.
#[derive(Default)]
enum AdmissionJournal {
    #[default]
    None,
    Line(Box<str>),
    Unnamed(Box<Unnamed>),
}

/// A stamped origin's unnamed sites reached in a public turn, and the refusal that stopped it.
struct Unnamed {
    sites: Vec<(ActionsId, u32)>,
    refusal: Option<(&'static str, &'static str)>,
}

impl AdmissionJournal {
    /// The refusal a stamped commit recorded, which later commits of its public turn share.
    fn stamp_refusal(&self) -> Option<(&'static str, &'static str)> {
        match self {
            Self::Unnamed(unnamed) => unnamed.refusal,
            Self::None | Self::Line(_) => None,
        }
    }
}

/// Points staged by one commit, or kept by a public turn's commits that stood. An empty
/// record admits: only a commit refused at admission clears `admit`.
struct Staged {
    points: Vec<Point>,
    named: Vec<Named>,
    admit: bool,
    journal: AdmissionJournal,
    /// The points as the fold applies them, and the run they present.
    steps: Vec<Step>,
    run: Option<Run>,
}

// The staged and capture records keep the size they had with `admit: bool` and a journal of
// `Option<String>`, so an origin without write stamps pays no byte for them.
const _: () = {
    use std::mem::size_of;
    #[allow(dead_code)]
    struct Unstamped {
        points: Vec<Point>,
        named: Vec<Named>,
        admit: bool,
        journal: Option<String>,
        steps: Vec<Step>,
        run: Option<Run>,
    }
    #[allow(dead_code)]
    struct UnstampedCapture {
        evaluations: u64,
        staged: Unstamped,
        kept: Unstamped,
        draws: Draws,
        record: Vec<RecordedDraw>,
        refusal: Option<DrawRefusal>,
    }
    assert!(size_of::<AdmissionJournal>() == size_of::<Option<String>>());
    assert!(size_of::<Staged>() == size_of::<Unstamped>());
    assert!(size_of::<Capture>() == size_of::<UnstampedCapture>());
};

impl Default for Staged {
    fn default() -> Self {
        Self {
            points: Vec::new(),
            named: Vec::new(),
            admit: true,
            journal: AdmissionJournal::None,
            steps: Vec::new(),
            run: None,
        }
    }
}

impl Staged {
    #[inline]
    fn join(&mut self, later: Staged) {
        // A public turn stands only if every commit it kept was admitted.
        self.admit &= later.admit;
        self.points.extend(later.points);
        for named in later.named {
            if !self.named.iter().any(|n| n.result == named.result) {
                self.named.push(named);
            }
        }
        match (&mut self.journal, later.journal) {
            (_, AdmissionJournal::None) => {}
            (AdmissionJournal::None, other) => self.journal = other,
            (AdmissionJournal::Unnamed(kept), AdmissionJournal::Unnamed(more)) => {
                kept.sites.extend(more.sites);
                kept.refusal = kept.refusal.or(more.refusal);
            }
            (AdmissionJournal::Line(_), _)
            | (AdmissionJournal::Unnamed(_), AdmissionJournal::Line(_)) => {}
        }
        self.steps.extend(later.steps);
        self.run = later.run.or(self.run.take());
    }
}

/// An admitted edit: its operation, its points as the port takes them and as the fold
/// applies them, each named write's pending and result slots with the attempt that
/// admitted it, and where it stands.
struct Admitted {
    op: Op,
    points: Vec<Point>,
    steps: Vec<Step>,
    named: Vec<(SlotsId, SlotsId, u64)>,
    /// The settled head it was stamped with when it was posted.
    posted: Option<Head>,
    /// Its `Committed` reply was delivered: it has its outcome.
    committed: bool,
    /// An accepted window past its stamped head holds it, so it is out of the fold.
    covered: bool,
}

/// The most admitted edits without an outcome (LLP 1172.026.006 §4).
const MAX_WAITING: usize = 8;
/// The most committed edits still in the fold, waiting for a window to hold them (§4).
const MAX_COMMITTED: usize = 64;

/// Per-turn state the capture writes through a shared borrow of the runner.
struct Capture {
    evaluations: u64,
    /// What the commit in progress staged.
    staged: Staged,
    /// What the public turn's commits that stood kept.
    kept: Staged,
    draws: Draws,
    record: Vec<RecordedDraw>,
    refusal: Option<DrawRefusal>,
}

/// Where a served collection's request stands; an origin collection asks nothing.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Ask {
    /// Nothing is asked: `pending` clears with the first window.
    None,
    /// The source's request is out: `pending` stays set.
    Out,
    /// Its reply's rows are released as a replace, unanswered: no window shows the store.
    Replacing,
    /// Its rows are committed at this sequence: the window at it clears `pending`.
    Landed(u64),
}

/// The read a served unit's give-up leaves owed, so the rows shown do not stay older than
/// the store's for the rest of the session: none, owed until the next viewport demand or the
/// next answer that succeeds, or taken as this read. Nothing is scheduled at rest.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Retake {
    None,
    Owed,
    Taken(u64),
}

/// A row's key as a window's order compares it: an origin's text, or a served number.
#[derive(Clone, Copy, PartialEq, PartialOrd)]
pub(crate) enum RowKey<'v> {
    Text(&'v str),
    Number(f64),
}

impl<'v> RowKey<'v> {
    #[inline]
    fn read(row: &'v Value, index: usize) -> Option<Self> {
        let Value::Record(fields) = row else {
            return None;
        };
        Self::from_value(fields.get(index)?)
    }

    #[inline]
    fn from_value(value: &'v Value) -> Option<Self> {
        match value {
            Value::Number(n) => Some(Self::Number(*n)),
            value => value.as_str().map(Self::Text),
        }
    }
}

/// Window checks and row retention selected for composite or served-position windows.
pub struct WindowLinks {
    validate: fn(&OriginState, &[Value]) -> Result<(), &'static str>,
    base: fn(&OriginState, &[Value]) -> Run,
}

type ProjectedBase = fn(&OriginState, Head, Vec<Value>, usize, BTreeMap<String, Value>) -> Run;

/// Entries for a window ordered by a projected field.
pub struct ProjectedOrderLinks {
    fold: fn(Shape, &mut Run, &[Step], Order) -> Moved,
    validate: fn(&OriginState, &[Value], Order) -> Result<(), &'static str>,
    repair: ProjectedBase,
}

// Three entries: write stamps are selected through the source's action entry, not here.
const _: () =
    assert!(std::mem::size_of::<ProjectedOrderLinks>() == 3 * std::mem::size_of::<usize>());

impl ProjectedOrderLinks {
    /// The product entry for a non-default origin order.
    pub const PROJECTED: Self = Self {
        fold: Shape::apply_projected,
        validate: OriginState::projected_window_fits,
        repair: OriginState::projected_base,
    };
}

/// The collection's state, held by the selecting source.
pub struct OriginState {
    declaration: Declaration,
    window: SlotsId,
    markers: BTreeMap<u32, (Vec<u32>, Vec<usize>)>,
    /// Each `Set` site's field places by its index, read from the plan once at open.
    sets: BTreeMap<usize, Vec<u32>>,
    key_index: usize,
    projected: Option<(Order, &'static ProjectedOrderLinks)>,
    window_links: Option<&'static WindowLinks>,
    /// A paged served collection's entries; none for any other.
    page_links: Option<&'static PageLinks>,
    /// Its window between pages ([`paged::Paged`]), once a window was indexed: boxed apart, so
    /// only the paging entries name its drop.
    paged: Option<Box<dyn std::any::Any>>,
    limit: usize,
    phase: Phase,
    head: Option<Head>,
    epoch: u64,
    counter: u64,
    /// Admitted edits in admission order: those without an outcome, and committed ones
    /// until a window holds them.
    admitted: Vec<Admitted>,
    /// The committed window, each row's object kept across windows.
    base: Run,
    /// The base with every admitted edit not yet held by a window folded over it,
    /// untrimmed: always `fold(base, uncovered edits)`.
    presented: Run,
    work: Vec<OriginWork>,
    capture: RefCell<Capture>,
    first_window: bool,
    counts: std::cell::Cell<OriginCounts>,
    /// Projections the port settled that no standing turn has published yet.
    owed: Vec<(SlotsId, Value)>,
    /// Publishing what is owed presents the first window.
    owed_opens: bool,
    /// The latest attempt of each named write, by its result slot.
    attempts: BTreeMap<u32, u64>,
    /// The live read and its limit; at most one read is live.
    reading: Option<(u64, usize)>,
    /// Reads demanded so far.
    reads: u64,
    /// The reads demanded when a reply's rows were last released as a replace: a window of
    /// one of them, read before the replace settled, never sets `current`.
    fence: u64,
    /// A publication of what is owed was refused, and no turn since owed anything new or
    /// wrote a slot: the same refusal is certain, so none is attempted.
    refused_publication: bool,
    projection_reads: Option<Box<dyn std::any::Any>>,
    reply_status: Option<Box<dyn std::any::Any>>,
    /// Edits the port refused whose rollback is still owed: no accepted turn has left
    /// nothing owed since, so the screen may still show each as made.
    rollbacks_owed: usize,
    /// A served collection's request.
    ask: Ask,
    /// An answer settled the served request and its publication is still owed: the
    /// `pending` it cleared stands through a refused publication.
    settled: bool,
    /// The read a give-up left owed.
    retake: Retake,
    /// The failure slot holds a window's refusal, which a window that shows ends.
    read_failed: bool,
    /// A replace was refused with its rows unstored, and no publication that stood has
    /// shown its failure since.
    unshown_refusal: bool,
    /// The seed (development/tests only): the release of a reply's rows leaves `current` as it was.
    #[cfg(debug_assertions)]
    #[doc(hidden)]
    pub kept_current: bool,
    /// The seed (development/tests only): a window read before a replace settled may set `current`.
    #[cfg(debug_assertions)]
    #[doc(hidden)]
    pub unfenced: bool,
    /// The seed (development/tests only): a give-up leaves no read owed.
    #[cfg(debug_assertions)]
    #[doc(hidden)]
    pub no_retake: bool,
    /// The seed (development/tests only): the owed read stays owed after it is taken.
    #[cfg(debug_assertions)]
    #[doc(hidden)]
    pub retake_kept: bool,
    /// The seed (development/tests only) of the paging entries' checks.
    #[cfg(debug_assertions)]
    #[doc(hidden)]
    pub page_seed: PageSeed,
}

/// The most rows one window holds (LLP 1172.026.006 §5).
pub const MAX_WINDOW: usize = 256;
/// The lead read beyond the viewport's rows (§5).
pub const WINDOW_LEAD: usize = 128;

impl OriginState {
    /// State for `declaration`, whose rows the plan's `window` slot presents. `key_index`
    /// is the key's position among the row's fields; `sets` holds each `Set` site's field
    /// places by the site's index (`CollectionPlan::set_fields`, read once at open, and
    /// empty for a plan with no set); `viewport` bounds the list's height.
    #[inline]
    pub fn new(
        declaration: Declaration,
        window: SlotsId,
        key_index: usize,
        sets: BTreeMap<usize, Vec<u32>>,
        viewport: f64,
        epoch: u64,
        draws: Draws,
    ) -> Self {
        let mut markers: BTreeMap<u32, (Vec<u32>, Vec<usize>)> = BTreeMap::new();
        for (index, site) in declaration.sites.iter().enumerate() {
            let entry = markers.entry(site.action.0).or_default();
            entry.0.push(site.statement_offset);
            entry.1.push(index);
        }
        let mut state = Self {
            declaration,
            window,
            markers,
            sets,
            key_index,
            projected: None,
            window_links: None,
            page_links: None,
            paged: None,
            limit: 0,
            phase: Phase::Opening,
            head: None,
            epoch,
            counter: 0,
            admitted: Vec::new(),
            base: Run::default(),
            presented: Run::default(),
            work: vec![OriginWork::Open],
            capture: RefCell::new(Capture {
                evaluations: 0,
                staged: Staged::default(),
                kept: Staged::default(),
                draws,
                record: Vec::new(),
                refusal: None,
            }),
            first_window: true,
            counts: Default::default(),
            owed: Vec::new(),
            owed_opens: false,
            attempts: BTreeMap::new(),
            reading: None,
            reads: 0,
            refused_publication: false,
            projection_reads: None,
            reply_status: None,
            rollbacks_owed: 0,
            ask: Ask::None,
            fence: 0,
            settled: false,
            retake: Retake::None,
            read_failed: false,
            unshown_refusal: false,
            #[cfg(debug_assertions)]
            unfenced: false,
            #[cfg(debug_assertions)]
            no_retake: false,
            #[cfg(debug_assertions)]
            retake_kept: false,
            #[cfg(debug_assertions)]
            kept_current: false,
            #[cfg(debug_assertions)]
            page_seed: PageSeed::None,
        };
        if state.declaration.authority == SERVED {
            state.ask = Ask::Out;
        }
        state.set_viewport(viewport);
        state
    }

    /// Install the product's window links before the first read.
    pub fn with_window_links(mut self, links: Option<&'static WindowLinks>) -> Self {
        self.window_links = links;
        self
    }

    /// Install a paged served collection's entries before its first read.
    pub fn with_paging(mut self, links: Option<&'static PageLinks>) -> Self {
        self.page_links = links;
        self
    }

    /// Install the checked product's projected-order entries before its first read.
    #[inline]
    pub fn with_projected_order(
        mut self,
        selection: Option<(usize, bool, &'static ProjectedOrderLinks)>,
    ) -> Self {
        self.projected =
            selection.map(|(index, descending, links)| (Order { index, descending }, links));
        self
    }

    /// The window limit: the viewport's rows at the declared pitch and the lead, at most
    /// [`MAX_WINDOW`]. When the rows the list presents change with it, the window is owed
    /// at the new limit; `true` when that publication is due.
    #[inline]
    pub fn set_viewport(&mut self, height: f64) -> bool {
        let rows = (height.max(0.0) / self.declaration.pitch).ceil() as usize;
        let limit = rows.saturating_add(WINDOW_LEAD).min(MAX_WINDOW);
        let changed = self.presented.shown(limit).len() != self.presented.shown(self.limit).len();
        self.limit = limit;
        self.take_owed_read();
        if changed {
            let window = (self.window, self.presented_value());
            self.owe(vec![window]);
        }
        changed
    }

    /// A demand of the window (a viewport, a scroll): the read a give-up left owed is
    /// taken now, once. `true` when it was.
    #[inline]
    pub fn take_owed_read(&mut self) -> bool {
        let owed = self.retake == Retake::Owed;
        #[cfg(debug_assertions)]
        let taken = owed && !self.retake_kept;
        #[cfg(not(debug_assertions))]
        let taken = owed;
        if owed {
            self.demand_read();
        }
        if taken {
            self.retake = Retake::Taken(self.reads);
        }
        owed
    }

    /// How many replaces were refused with their rows unstored and no publication that
    /// stood has shown the failure: zero or one, as one reply is asked for.
    #[inline]
    pub fn unshown_refusals(&self) -> usize {
        usize::from(self.unshown_refusal)
    }

    /// The window limit in force.
    #[inline]
    pub fn limit(&self) -> usize {
        self.limit
    }

    /// Released work, in issue order.
    #[inline]
    pub fn take_work(&mut self) -> Vec<OriginWork> {
        std::mem::take(&mut self.work)
    }

    /// Every draw consumed so far, with its turn and placement.
    #[inline]
    pub fn draws(&self) -> Vec<RecordedDraw> {
        self.capture.borrow().record.clone()
    }

    /// The replay refusal that stopped a turn, if one did.
    #[inline]
    pub fn draw_refusal(&self) -> Option<DrawRefusal> {
        self.capture.borrow().refusal
    }

    /// A replay that ends with recorded draws left over refuses by name.
    #[inline]
    pub fn finish_replay(&self) -> Result<(), DrawRefusal> {
        match &self.capture.borrow().draws {
            Draws::Replay(left) => match left.front() {
                Some(draw) => Err(DrawRefusal::Extra {
                    turn: draw.turn,
                    site: draw.site,
                }),
                None => Ok(()),
            },
            Draws::Live(_) => Ok(()),
        }
    }

    /// The settled head.
    #[inline]
    pub fn head(&self) -> Option<Head> {
        self.head
    }

    /// The declaration this state serves.
    #[inline]
    pub fn declaration(&self) -> &Declaration {
        &self.declaration
    }

    /// Development counts since construction.
    #[inline]
    pub fn counts(&self) -> OriginCounts {
        self.counts.get()
    }

    #[inline]
    fn count(&self, f: impl FnOnce(&mut OriginCounts)) {
        let mut counts = self.counts.get();
        f(&mut counts);
        self.counts.set(counts);
    }

    /// Whether read `read` was demanded and a newer demand superseded it. Its answer
    /// changes nothing and fails nothing.
    #[inline]
    pub fn superseded(&self, read: u64) -> bool {
        read <= self.reads && self.reading.map(|(live, _)| live) != Some(read)
    }

    /// Where the fold reads a row's key, and the window's limit.
    #[inline]
    fn shape(&self) -> Shape {
        Shape {
            key: self.key_index,
            limit: self.limit,
            projected: self.projected,
        }
    }

    /// The rows the list presents, as the window slot holds them.
    #[inline]
    fn presented_value(&self) -> Value {
        let shown = self.presented.shown(self.limit);
        self.count(|c| c.copied += shown.len());
        Value::list(shown.to_vec())
    }

    /// The incremental path's invariant: the kept run equals the base folded over every
    /// admitted edit no window holds. Checked in development builds after each admission,
    /// reply and window.
    #[inline]
    fn fold_holds(&self) -> bool {
        let edits = (self.admitted.iter())
            .filter(|e| !e.covered)
            .map(|e| e.steps.as_slice());
        let (run, _) = self.shape().fold(&self.base, edits);
        run.end() == self.presented.end()
            && run.shown(self.limit).len() == self.presented.shown(self.limit).len()
            && run.rows.len() == self.presented.rows.len()
            && (run.rows.iter().zip(&self.presented.rows))
                .all(|(a, b)| exact_core_eval::equivalent(a, b))
    }

    /// The posted edit, while it has no outcome.
    #[inline]
    fn posted_edit(&self) -> Option<&Admitted> {
        (self.admitted.iter()).find(|e| e.posted.is_some() && !e.committed)
    }

    /// How many admitted edits have no outcome.
    #[inline]
    pub fn waiting(&self) -> usize {
        self.admitted.iter().filter(|e| !e.committed).count()
    }

    /// How many admitted edits were posted and answered without an outcome: the posted
    /// edit, once the port could not say whether it applied.
    #[inline]
    pub fn unconfirmed(&self) -> usize {
        usize::from(self.phase == Phase::Reconciling && self.posted_edit().is_some())
    }

    /// How many edits the port refused have a rollback still owed, which no turn that stood
    /// has published.
    #[inline]
    pub fn rollbacks_owed(&self) -> usize {
        self.rollbacks_owed
    }

    /// How many committed edits are still in the fold, waiting for a window to hold them.
    #[inline]
    fn committed_in_fold(&self) -> usize {
        (self.admitted.iter())
            .filter(|e| e.committed && !e.covered)
            .count()
    }

    /// Post the oldest admitted edit not yet posted, stamped with the settled head, unless
    /// a posted edit has no outcome yet.
    #[inline]
    fn post_next(&mut self) {
        if self.posted_edit().is_some() {
            return;
        }
        let head = self.head.expect("an open collection has a settled head");
        let Some(next) = self.admitted.iter_mut().find(|e| e.posted.is_none()) else {
            return;
        };
        next.posted = Some(head);
        self.work.push(OriginWork::Edit {
            op: next.op,
            expected: head,
            points: std::mem::take(&mut next.points),
        });
        self.count(|c| {
            c.edits += 1;
            c.head_uses += 1;
        });
    }

    /// Fold the base again over every admitted edit no window holds (after a refusal or a
    /// window), and the window write that presents it.
    #[inline]
    fn refold(&mut self) -> (SlotsId, Value) {
        let edits = (self.admitted.iter())
            .filter(|e| !e.covered)
            .map(|e| e.steps.as_slice());
        let (run, moved) = self.shape().fold(&self.base, edits);
        self.presented = run;
        self.count(|c| {
            c.updates += 1;
            c.probes += moved.probes;
            c.shifts += moved.shifts;
            c.copied += moved.copied;
        });
        (self.window, self.presented_value())
    }

    /// A window row's key as the order compares it: text, or a served number.
    #[inline]
    fn row_key<'v>(&self, row: &'v Value) -> Option<RowKey<'v>> {
        RowKey::read(row, self.key_index)
    }

    /// Demand a read of the window at the settled head; it supersedes any live read.
    #[inline]
    fn demand_read(&mut self) {
        // Wrapping would take 2^64 demands.
        self.reads += 1;
        self.reading = Some((self.reads, self.limit));
        self.count(|c| c.reads += 1);
        self.work.push(OriginWork::Read {
            read: self.reads,
            limit: self.limit,
        });
    }

    /// The end of one runner commit: a commit that stood keeps its staged points for the
    /// public turn; a refused one drops them with its other effects (its draws stay
    /// recorded).
    #[inline]
    pub fn concluded(&mut self, refused: bool) {
        let capture = self.capture.get_mut();
        let staged = std::mem::take(&mut capture.staged);
        if !refused {
            capture.kept.join(staged);
        }
    }

    /// Byte offsets (ascending) of marked write sites in `action`, if any.
    #[inline]
    pub fn markers(&self, action: ActionsId) -> Option<&[u32]> {
        self.markers
            .get(&action.0)
            .map(|(offsets, _)| offsets.as_slice())
    }

    /// The synthetic root slot holding this collection's presented window.
    #[inline]
    pub fn window_slot(&self) -> SlotsId {
        self.window
    }

    /// Whether any projection slot writes are currently owed.
    #[inline]
    pub fn has_owed(&self) -> bool {
        !self.owed.is_empty()
    }

    /// Runner-independent public turn conclusion: admits kept points on acceptance or owes
    /// restored statuses/window on refusal, appending any admission-refusal log lines to `logs`.
    /// Returns `true` when an owed projection should be published.
    #[inline]
    pub fn turn_ended_pure(
        &mut self,
        plan: &Plan,
        accepted: bool,
        wrote: bool,
        logs: &mut Vec<String>,
    ) -> bool {
        let capture = self.capture.get_mut();
        capture.staged = Staged::default();
        let kept = std::mem::take(&mut capture.kept);
        if !accepted {
            let mut newly = false;
            for Named {
                pending,
                result,
                before,
            } in kept.named
            {
                for (slot, value) in [(pending, before.0), (result, before.1)] {
                    if !self.owed.iter().any(|(owed, _)| *owed == slot) {
                        self.owed.push((slot, value));
                        newly = true;
                    }
                }
            }
            let window = self.window;
            if kept.run.is_some() && !self.owed.iter().any(|(owed, _)| *owed == window) {
                self.owed.push((window, self.presented_value()));
                newly = true;
            }
            self.refused_publication &= !newly;
            return newly;
        }
        self.refused_publication &= !wrote;
        self.unshown_refusal = false;
        let mut attempts = Vec::new();
        for &Named {
            pending, result, ..
        } in &kept.named
        {
            let attempt = self.attempts.entry(result.0).or_default();
            *attempt += 1;
            attempts.push((pending, result, *attempt));
            let admit = kept.admit;
            self.owed
                .retain(|(slot, _)| *slot != result && !(admit && *slot == pending));
        }
        let mut line = None;
        let mut unnamed_refusal = None;
        if kept.points.is_empty() {
            // Nothing was reached.
        } else if kept.admit {
            self.counter += 1;
            let op = Op {
                epoch: self.epoch,
                counter: self.counter,
            };
            self.presented = kept.run.expect("an admitting commit presents its run");
            let window = self.window;
            self.owed.retain(|(slot, _)| *slot != window);
            self.admitted.push(Admitted {
                op,
                points: kept.points,
                steps: kept.steps,
                named: attempts,
                posted: None,
                committed: false,
                covered: false,
            });
            self.post_next();
            debug_assert!(self.fold_holds(), "an admission keeps fold(base, edits)");
        } else {
            match kept.journal {
                AdmissionJournal::None => {}
                AdmissionJournal::Line(text) => line = Some(text),
                AdmissionJournal::Unnamed(unnamed) => {
                    let Unnamed { sites, refusal } = *unnamed;
                    let why = refusal.expect("a refused stamped turn records its refusal");
                    unnamed_refusal = Some((self.declaration.name.clone(), why, sites));
                }
            }
        }
        if self.owed.is_empty() {
            self.rollbacks_owed = 0;
        }
        let due = !self.owed.is_empty() && !self.refused_publication;
        if self.owed.is_empty() {
            self.reply_status = None;
        }
        if let Some(line) = line {
            logs.push(line.into_string());
        }
        if let Some((name, (code, fix), sites)) = unnamed_refusal {
            for (action, offset) in sites {
                let action = plan.str(plan.action(action).name);
                logs.push(format!(
                    "write to {name} at {action} byte {offset} refused at admission ({code}): {fix}"
                ));
            }
        }
        due
    }

    /// Owe `writes`, each replacing what is owed for its slot.
    #[doc(hidden)]
    #[inline]
    pub fn owe(&mut self, writes: Vec<(SlotsId, Value)>) {
        self.refused_publication &= writes.is_empty();
        for (slot, value) in writes {
            self.owed.retain(|(owed, _)| *owed != slot);
            self.owed.push((slot, value));
        }
    }
}

#[inline]
fn failure_value(code: &str, message: &str, reason: &str) -> Value {
    Value::some(Value::record(vec![
        Value::str(code),
        Value::str(message),
        Value::str(reason),
    ]))
}

#[inline]
fn refusal_value(why: &PortRefusal) -> Value {
    failure_value(why.code, &why.message, &why.reason)
}

impl OriginState {
    /// Marker site indices for `action` (used by runner action-unit scans).
    #[doc(hidden)]
    #[inline]
    pub fn marker_sites(&self, action: ActionsId) -> Option<&[usize]> {
        self.markers
            .get(&action.0)
            .map(|(_, sites)| sites.as_slice())
    }

    /// Borrow the opaque projection-reads tracker (used by runner's legacy projection module).
    #[doc(hidden)]
    #[inline]
    pub fn projection_reads_ref<T: 'static>(&self) -> Option<&T> {
        self.projection_reads.as_deref()?.downcast_ref::<T>()
    }

    /// Install an opaque projection-reads tracker.
    #[doc(hidden)]
    #[inline]
    pub fn set_projection_reads<T: 'static>(&mut self, reads: Option<Box<T>>) {
        self.projection_reads = reads.map(|b| b as Box<dyn std::any::Any>);
    }

    /// Take the opaque projection-reads tracker.
    #[doc(hidden)]
    #[inline]
    pub fn take_projection_reads<T: 'static>(&mut self) -> Option<Box<T>> {
        self.projection_reads
            .take()
            .and_then(|b| b.downcast::<T>().ok())
    }

    /// Borrow the opaque reply-status tracker.
    #[doc(hidden)]
    #[inline]
    pub fn reply_status_ref<T: 'static>(&self) -> Option<&T> {
        self.reply_status.as_deref()?.downcast_ref::<T>()
    }

    /// Install an opaque reply-status tracker.
    #[doc(hidden)]
    #[inline]
    pub fn set_reply_status<T: 'static>(&mut self, status: Option<Box<T>>) {
        self.reply_status = status.map(|b| b as Box<dyn std::any::Any>);
    }

    /// Clear the refused-publication latch and report whether any projection remains owed.
    #[doc(hidden)]
    #[inline]
    pub fn clear_refused_publication(&mut self) -> bool {
        self.refused_publication = false;
        !self.owed.is_empty()
    }

    /// The live read id and limit, if any (used by origin tests).
    #[cfg(debug_assertions)]
    #[doc(hidden)]
    pub fn live_read(&self) -> Option<(u64, usize)> {
        self.reading
    }

    /// Replace window links in place (used by origin tests).
    #[cfg(debug_assertions)]
    #[doc(hidden)]
    pub fn set_window_links(&mut self, links: Option<&'static WindowLinks>) {
        self.window_links = links;
    }

    /// Replace page links in place (used by origin tests).
    #[cfg(debug_assertions)]
    #[doc(hidden)]
    pub fn set_page_links(&mut self, links: Option<&'static PageLinks>) {
        self.page_links = links;
    }

    /// Set window row limit in place (used by origin tests).
    #[cfg(debug_assertions)]
    #[doc(hidden)]
    pub fn set_limit(&mut self, limit: usize) {
        self.limit = limit;
    }

    /// Demand a read immediately (used by origin tests).
    #[cfg(debug_assertions)]
    #[doc(hidden)]
    pub fn force_demand_read(&mut self) {
        self.demand_read();
    }

    /// Whether a served collection's request is currently outstanding (used by origin tests).
    #[cfg(debug_assertions)]
    #[doc(hidden)]
    pub fn ask_is_out(&self) -> bool {
        self.ask == Ask::Out
    }
}

#[cfg(test)]
mod seeded_tests {
    use super::*;

    #[test]
    fn seeded_invalid_wall_time_and_place_are_refused() {
        assert!(time::WallTime {
            epoch_at_zero: f64::NAN,
            utc_offset: 0.0
        }
        .validate()
        .is_err());
        assert!(time::WallTime {
            epoch_at_zero: 0.0,
            utc_offset: 24.0 * 60.0
        }
        .validate()
        .is_err());
        assert!(time::Place {
            locale: String::new(),
            ..Default::default()
        }
        .validate()
        .is_err());
        assert!(time::Place {
            seed: time::SEED_LIMIT,
            ..Default::default()
        }
        .validate()
        .is_err());
    }

    #[test]
    fn seeded_replay_extra_draw_is_refused() {
        let mut draws = VecDeque::new();
        draws.push_back(RecordedDraw {
            turn: 1,
            site: 0,
            bytes: vec![1; 16],
        });
        let declaration = Declaration {
            name: "notes".into(),
            authority: 0,
            shape: exact_plan::TypesId(0),
            key: exact_plan::FieldsId(0),
            order: Vec::new(),
            region: exact_plan::RegionsId(0),
            pitch: 48.0,
            pending: SlotsId(1),
            current: SlotsId(2),
            failure: SlotsId(3),
            sites: vec![],
            entities: vec![],
            served: None,
        };
        let state = OriginState::new(
            declaration,
            SlotsId(0),
            0,
            BTreeMap::new(),
            384.0,
            1,
            Draws::Replay(draws),
        );
        assert_eq!(
            state.finish_replay(),
            Err(DrawRefusal::Extra { turn: 1, site: 0 })
        );
    }
}
