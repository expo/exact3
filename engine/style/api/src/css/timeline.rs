//! Animation timelines: a scroller's offset, a node's progress through its
//! scroller, or a drag (LLP 1057.003 D1, D4, D5).
//!
//! CSS scroll-driven animations (CSS Animations 2; Scroll-driven
//! Animations 1) bind a node's `animation`s to a timeline
//! (`animation-timeline`) over a stretch of it (`animation-range`) instead
//! of the clock:
//!
//! - `scroll-timeline-name` and `-axis` on a scroll container: a scroll
//!   progress timeline, its scroll offset on the axis from the start of its
//!   scroll range to the end.
//! - `view-timeline-name`, `-axis` and `-inset` on any node: a view progress
//!   timeline, the node's border box crossing the scrollport of its nearest
//!   ancestor scroll container.
//! - `animation-timeline: auto | <dashed-ident> | scroll() | view()` on a
//!   consumer: a named timeline, or an anonymous one the consumer's own
//!   place gives ([`Anonymous`]). Its fifth value, `-exact-clock(<ident>)`,
//!   keeps the animations on the clock and only syncs their starts (LLP
//!   1055.002); the lookup never sees it.
//! - `animation-range` on the consumer: where on the timeline its
//!   animations are at 0% and 100% ([`AnimationRange`]).
//! - `timeline-scope: none | all | <dashed-ident>#`: names declared below a
//!   node, in scope for the node's subtree.
//!
//! A drag has no CSS timeline. `-exact-drag-timeline: none | <dashed-ident>
//! [x | y]?` on the node whose held translate a drag moves is the same shape
//! with the drag as the source, a deviation LLP 1001 declares: the
//! timeline's position is that translate on the axis (`y` if unsaid), as
//! presented, so a release's spring moves it too. Its consumers take two
//! lengths in `animation-range`, since a drag has no length to take a
//! percentage of and no named ranges.
//!
//! The engine evaluates a consumer in the frame its source moves (D2); no
//! app code runs per frame. Names resolve as CSS resolves them, in the
//! kernel ([`lookup`], D4), so the engine hears a node, never a name. A
//! scroll or view timeline's stretch of scroll offsets comes from layout:
//! after each layout a host places them ([`place`]) and gives the engine
//! each scroller's offset as it presents it, so a consumer moves in the
//! frame its scroller does.
//!
//! The grammar and the lookup are linked by use (LLP 1047 D2): until a host
//! calls [`link`], a text value for any of the rows is refused as a bad
//! value and no name resolves. The compiler and the native hosts link it at
//! start; a web artifact links it when its plan sets one of the rows, which
//! a plan that sets none never reaches (D6).

mod range;
mod scroll;
/// What a name resolves to, as the engine takes it ([`crate::Kernel::timeline_of`]).
pub use exact_motion::NamedTimeline;
pub use range::{AnimationRange, Offset, RangeEdge, RangeName};
pub use scroll::{reads_x, Anonymous, Scroller, TimelineName, ViewTimelineInset};

/// The rows' grammar, the name lookup and the placement, once linked
/// ([`link`]).
static LINKED: std::sync::OnceLock<Grammar> = std::sync::OnceLock::new();

struct Grammar {
    drag: fn(&str) -> Option<DragTimeline>,
    timeline: fn(&str) -> Option<AnimationTimeline>,
    range: fn(&str) -> Option<AnimationRange>,
    scope: fn(&str) -> Option<TimelineScope>,
    name: fn(&str) -> Option<TimelineName>,
    inset: fn(&str) -> Option<ViewTimelineInset>,
}

/// Link the rows' grammar into this artifact.
pub fn link() {
    let _ = LINKED.set(Grammar {
        drag: DragTimeline::parse_text,
        timeline: AnimationTimeline::parse_text,
        range: AnimationRange::parse_text,
        scope: TimelineScope::parse_text,
        name: TimelineName::parse_text,
        inset: ViewTimelineInset::parse_text,
    });
}

/// The axis of a held translate a drag timeline reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Axis {
    /// The horizontal translate.
    X,
    /// The vertical translate.
    #[default]
    Y,
}

/// `-exact-drag-timeline`: the timeline a node's held translate drives.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DragTimeline {
    /// The timeline's name, a `<dashed-ident>`; `None` is `none`.
    pub name: Option<String>,
    /// The axis it reads.
    pub axis: Axis,
}

/// The clock timeline function, with its kind (LLP 1081 D8): Exact's, as
/// CSS has no clock timeline.
pub const CLOCK_FUNCTION: (&str, &str) = ("-exact-clock(", "exact LLP 1055.002");

/// `-exact-clock(<ident>)`'s ident: a Contract name, `[A-Za-z_][A-Za-z0-9_-]*`.
fn clock_name(token: &str) -> Option<&str> {
    let name = token
        .strip_prefix(CLOCK_FUNCTION.0)?
        .strip_suffix(')')?
        .trim();
    let mut chars = name.chars();
    (chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-'))
    .then_some(name)
}

fn dashed(token: &str) -> Option<String> {
    let rest = token.strip_prefix("--")?;
    (!rest.is_empty()
        && rest
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'))
    .then(|| token.to_string())
}

impl DragTimeline {
    /// `none`, or a `<dashed-ident>` and an optional axis; `None` also
    /// while the grammar is unlinked ([`link`]).
    pub fn parse(css: &str) -> Option<Self> {
        (LINKED.get()?.drag)(css)
    }

    fn parse_text(css: &str) -> Option<Self> {
        let mut tokens = css.split_ascii_whitespace();
        let first = tokens.next()?;
        if first.eq_ignore_ascii_case("none") {
            return tokens.next().is_none().then(Self::default);
        }
        let name = dashed(first)?;
        let axis = match tokens.next() {
            None => Axis::Y,
            Some(a) if a.eq_ignore_ascii_case("y") || a.eq_ignore_ascii_case("block") => Axis::Y,
            Some(a) if a.eq_ignore_ascii_case("x") || a.eq_ignore_ascii_case("inline") => Axis::X,
            Some(_) => return None,
        };
        tokens.next().is_none().then_some(Self {
            name: Some(name),
            axis,
        })
    }

    /// The declaration's value.
    pub fn css(&self) -> String {
        match &self.name {
            None => "none".into(),
            Some(n) => format!("{n} {}", if self.axis == Axis::X { "x" } else { "y" }),
        }
    }
}

/// `animation-timeline`: `auto` (the clock), a named timeline, or a clock
/// timeline, `-exact-clock(<ident>)`: the clock, from a start every animation on
/// the same one shares (LLP 1055.002 D2, a deviation LLP 1001 declares).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AnimationTimeline(pub Option<String>);

impl AnimationTimeline {
    /// `auto`, a `<dashed-ident>` or `-exact-clock(<ident>)`; `None` also while
    /// unlinked.
    pub fn parse(css: &str) -> Option<Self> {
        (LINKED.get()?.timeline)(css)
    }

    fn parse_text(css: &str) -> Option<Self> {
        let t = css.trim();
        if t.eq_ignore_ascii_case("auto") {
            return Some(Self(None));
        }
        if let Some(name) = clock_name(t) {
            return Some(Self(Some(format!("-exact-clock({name})"))));
        }
        if let Some(anonymous) = Anonymous::parse(t) {
            return Some(Self(Some(anonymous.css())));
        }
        dashed(t).map(|n| Self(Some(n)))
    }

    /// The named timeline's `<dashed-ident>`, which the lookup resolves.
    pub fn name(&self) -> Option<&str> {
        self.0.as_deref().filter(|t| t.starts_with("--"))
    }

    /// The anonymous timeline, `scroll()` or `view()`.
    pub fn anonymous(&self) -> Option<Anonymous> {
        self.0
            .as_deref()
            .filter(|t| t.ends_with(')') && !t.starts_with('-'))
            .and_then(Anonymous::parse)
    }

    /// The clock timeline's name.
    pub fn clock(&self) -> Option<&str> {
        self.0.as_deref().and_then(clock_name)
    }

    /// The declaration's value.
    pub fn css(&self) -> String {
        self.0.clone().unwrap_or_else(|| "auto".into())
    }
}
/// `timeline-scope` (Scroll-driven Animations 1 §4.2): the timeline names a
/// node declares in scope for its subtree.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub enum TimelineScope {
    /// `none`: no change in scope.
    #[default]
    None,
    /// `all`: every name a descendant declares.
    All,
    /// A list of `<dashed-ident>`s, as its canonical text: `--a, --b`. One
    /// string, not a list of them, is less code in every artifact that
    /// carries the row and sets none (LLP 1047 D9).
    Names(String),
}

impl TimelineScope {
    /// `none`, `all`, or a comma-separated list of `<dashed-ident>`s;
    /// `None` also while unlinked.
    pub fn parse(css: &str) -> Option<Self> {
        (LINKED.get()?.scope)(css)
    }

    fn parse_text(css: &str) -> Option<Self> {
        let t = css.trim();
        if t.eq_ignore_ascii_case("none") {
            return Some(Self::None);
        }
        if t.eq_ignore_ascii_case("all") {
            return Some(Self::All);
        }
        let mut names = String::new();
        for name in t.split(',') {
            if !names.is_empty() {
                names.push_str(", ");
            }
            names.push_str(&dashed(name.trim())?);
        }
        Some(Self::Names(names))
    }

    /// The declaration's value.
    pub fn css(&self) -> String {
        match self {
            Self::None => "none".into(),
            Self::All => "all".into(),
            Self::Names(names) => names.clone(),
        }
    }

    /// Whether it scopes `name`: `all` scopes every name.
    pub fn scopes(&self, name: &str) -> bool {
        match self {
            Self::None => false,
            Self::All => true,
            Self::Names(names) => names.split(", ").any(|n| n == name),
        }
    }
}
