//! Form controls by their HTML names (LLP 1069.001): which widget a
//! `Control` node is, the size a host shows before it reports its own, and a
//! `select`'s options as every host reads them.
//!
//! The rules here are HTML's, so the runner can hold every host to them: a
//! select's value is one of its enabled options' values.

use crate::generated::{NodeType, PropId, StyleId};
use crate::id::ViewId;
use crate::kernel::{Kernel, NodeRef};
use crate::props::PropList;

/// Which platform control a `Control` node is, by its `type` prop (and a
/// checkbox's role).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ControlKind {
    /// `input type="checkbox"`.
    Checkbox,
    /// `input type="checkbox" switch`.
    Switch,
    /// `input type="radio"`: one of the radios of its
    /// `name` ([`Kernel::radio_group`]).
    Radio,
    /// `input type="file"` (LLP 1069.002).
    File,
    /// `select`, its options the node's children.
    Select,
    /// `input type="range"`.
    Range,
    /// `input type="date"`: `yyyy-mm-dd`.
    Date,
    /// `input type="time"`: `hh:mm`, or with seconds.
    Time,
    /// `input type="datetime-local"`: a date, `T`, a time; no zone.
    DateTimeLocal,
    /// `button appearance="auto"`: the platform's button (LLP 1069.011),
    /// its title and image its children.
    Button,
    /// `progress` with no `value`: HTML's indeterminate progress, shown as
    /// the platform's activity indicator (LLP 1069.001).
    Progress,
    /// `progress` with a `value`: HTML's determinate progress bar, the
    /// platform's own ([`Progress`]; LLP 1116 D8).
    ProgressBar,
}

impl From<ControlKind> for exact_schema::ControlKind {
    fn from(kind: ControlKind) -> Self {
        match kind {
            ControlKind::Checkbox => Self::Checkbox,
            ControlKind::Switch => Self::Switch,
            ControlKind::Radio => Self::Radio,
            ControlKind::File => Self::File,
            ControlKind::Select => Self::Select,
            ControlKind::Range => Self::Range,
            ControlKind::Date => Self::Date,
            ControlKind::Time => Self::Time,
            ControlKind::DateTimeLocal => Self::DateTimeLocal,
            ControlKind::Button => Self::Button,
            ControlKind::Progress => Self::Progress,
            ControlKind::ProgressBar => Self::ProgressBar,
        }
    }
}

impl From<exact_schema::ControlKind> for ControlKind {
    fn from(kind: exact_schema::ControlKind) -> Self {
        match kind {
            exact_schema::ControlKind::Checkbox => Self::Checkbox,
            exact_schema::ControlKind::Switch => Self::Switch,
            exact_schema::ControlKind::Radio => Self::Radio,
            exact_schema::ControlKind::File => Self::File,
            exact_schema::ControlKind::Select => Self::Select,
            exact_schema::ControlKind::Range => Self::Range,
            exact_schema::ControlKind::Date => Self::Date,
            exact_schema::ControlKind::Time => Self::Time,
            exact_schema::ControlKind::DateTimeLocal => Self::DateTimeLocal,
            exact_schema::ControlKind::Button => Self::Button,
            exact_schema::ControlKind::Progress => Self::Progress,
            exact_schema::ControlKind::ProgressBar => Self::ProgressBar,
        }
    }
}

impl ControlKind {
    /// The kind of a node, or `None` when it is not a `Control`.
    pub fn of(node_type: NodeType, props: &PropList) -> Option<ControlKind> {
        exact_schema::ControlKind::from_parts(
            node_type,
            props.str(PropId::Type),
            props.str(PropId::AccessibilityRole),
            props.get(PropId::Value).is_some() || props.get(PropId::Start).is_some(),
        )
        .map(Into::into)
    }

    /// The content size a host that reports none shows (LLP 1069.001 D3),
    /// for a control whose font size is `em`.
    ///
    /// A checkbox, a radio, a switch and a range's height are the look's
    /// this process draws, rows of the schema's `metrics` (LLP 1115.000
    /// D17). Under the neutral look they follow the control's font size (a
    /// mark is the line's height, 20 px at 16), as the page's sheet sizes
    /// them, so the kernel and a page lay the same box out. In every other
    /// column they are Chrome's bare control under the web reset, and the
    /// switch WebKit's own box, 38 × 22: an Apple host shows them until it
    /// reports its control's size, and Android's reader paints them.
    ///
    /// The rest are the same in every look: an empty select, the page's
    /// 36 px tall select (its line, padding and line), and a date, time or
    /// local date-time control in the same field look (LLP 1116.001 D1),
    /// Chrome's on macOS with an empty value. A host that knows any
    /// control's size reports it.
    pub fn default_size(self, em: f32) -> (f32, f32) {
        use crate::generated::metric;
        // None of these rows is in `rem`, and each has a value in every column.
        let look = |index| crate::style::metrics::length(index, em, em).unwrap_or(0.0);
        match self {
            ControlKind::Checkbox | ControlKind::Radio => {
                (look(metric::MARK_SIZE), look(metric::MARK_SIZE))
            }
            ControlKind::Switch => (look(metric::SWITCH_WIDTH), look(metric::SWITCH_HEIGHT)),
            ControlKind::File => (347.0, 25.0),
            ControlKind::Select => (46.0, 36.0),
            ControlKind::Range => (129.0, look(metric::RANGE_HEIGHT)),
            ControlKind::Date => (164.0, 36.0),
            ControlKind::Time => (131.796_88, 36.0),
            ControlKind::DateTimeLocal => (247.0, 36.0),
            // UIKit's medium button, rounded (LLP 1069.011 §2: 63.33 × 34.33
            // for a short title): frame one until the host reports.
            ControlKind::Button => exact_schema::metrics::BUTTON_DEFAULT_SIZE,
            // UIKit's medium activity indicator, 20 × 20, on every host: it
            // is the size, not a host's report (LLP 1069.001, amended
            // 2026-10-07).
            ControlKind::Progress => (20.0, 20.0),
            // `10em` by `1em` at CSS's 16 px. Layout reads the node's own
            // font size ([`progress_size`]), never this.
            ControlKind::ProgressBar => (160.0, 16.0),
        }
    }

    /// Whether `value` is one a date control's kind takes, in HTML's value
    /// format (a valid date, time or local date and time string): the
    /// empty string, a cleared control's, included. Other kinds take any.
    pub fn valid_value(self, value: &str) -> bool {
        if value.is_empty() {
            return true;
        }
        match self {
            ControlKind::Date | ControlKind::Time | ControlKind::DateTimeLocal => {
                self.date_value(value).is_some()
            }
            _ => true,
        }
    }

    /// HTML's numeric date/time value: milliseconds since 1970-01-01,
    /// or since midnight for `time`, without a time-zone conversion.
    /// Empty or invalid strings and other control kinds have no number.
    /// `i128` holds milliseconds for every year the date parser accepts.
    pub fn date_value(self, value: &str) -> Option<i128> {
        match self {
            ControlKind::Date => date_value(value),
            ControlKind::Time => time_value(value),
            ControlKind::DateTimeLocal => {
                let (date, time) = value.split_once(['T', ' '])?;
                Some(date_value(date)? + time_value(time)?)
            }
            _ => None,
        }
    }
}

/// The kind and font size of a mark its host draws one size for every node
/// of a font size: a checkbox's, a radio's and a switch's, shown natively.
pub(crate) fn mark_key(arena: &crate::arena::NodeArena, slot: u32) -> Option<(ControlKind, u32)> {
    let kind = ControlKind::of(arena.node_type(slot), arena.props(slot))?;
    let mark = matches!(
        kind,
        ControlKind::Checkbox | ControlKind::Radio | ControlKind::Switch
    );
    let font = arena.computed_source(slot, StyleId::FontSize).font_size;
    (mark && arena.style(slot).appearance != crate::Appearance::None)
        .then(|| (kind, font.to_bits()))
}

/// The size `slot`'s host last reported for a mark of its kind and font
/// size, which stands for it until it reports its own. The kind's default
/// (LLP 1069.001 D3) is the look's, and an Apple host's checkbox is not:
/// every new list row with one was laid out at 13 points, reported 22 and
/// laid out again, in a batch of its own.
pub(crate) fn shared_size(arena: &crate::arena::NodeArena, slot: u32) -> Option<(f32, f32)> {
    let key = mark_key(arena, slot)?;
    arena
        .mark_sizes
        .iter()
        .find(|(k, _)| *k == key)
        .map(|&(_, size)| size)
}

fn digits(s: &str, n: usize) -> Option<u32> {
    (s.len() == n && s.bytes().all(|b| b.is_ascii_digit()))
        .then(|| s.parse().ok())
        .flatten()
}

/// `yyyy-mm-dd`, the year four or more digits and never 0, the day one the
/// month has (February's 29th in a leap year).
fn date_value(s: &str) -> Option<i128> {
    let mut parts = s.rsplitn(3, '-');
    let (d, m, y) = (parts.next()?, parts.next()?, parts.next()?);
    let (d, m) = (digits(d, 2)?, digits(m, 2)?);
    let y = (y.len() >= 4)
        .then(|| digits(y, y.len()))
        .flatten()
        .filter(|y| *y > 0)?;
    let leap = y % 4 == 0 && (y % 100 != 0 || y % 400 == 0);
    let months = [
        31,
        28 + u32::from(leap),
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ];
    if !(1..=12).contains(&m) || !(1..=months[(m - 1) as usize]).contains(&d) {
        return None;
    }
    let years = i128::from(y - 1);
    let days = 365 * years + years / 4 - years / 100
        + years / 400
        + i128::from(months[..(m - 1) as usize].iter().sum::<u32>() + d - 1);
    // 719162 days precede 1970-01-01 in the proleptic Gregorian calendar.
    Some((days - 719_162) * 86_400_000)
}

/// `hh:mm`, `hh:mm:ss` or `hh:mm:ss.sss` (one to three fraction digits).
fn time_value(s: &str) -> Option<i128> {
    let mut parts = s.splitn(3, ':');
    let h = digits(parts.next()?, 2).filter(|h| *h < 24)?;
    let m = digits(parts.next()?, 2).filter(|m| *m < 60)?;
    let seconds = match parts.next() {
        None => 0,
        Some(sec) => {
            let (whole, fraction) = sec.split_once('.').unwrap_or((sec, ""));
            let whole = digits(whole, 2).filter(|s| *s < 60)?;
            let fraction = if fraction.is_empty() && !sec.ends_with('.') {
                0
            } else if (1..=3).contains(&fraction.len()) {
                digits(fraction, fraction.len())? * 10_u32.pow(3 - fraction.len() as u32)
            } else {
                return None;
            };
            whole * 1000 + fraction
        }
    };
    Some(i128::from((h * 60 + m) * 60_000 + seconds))
}

/// A range's `min`, `max` and `step` by HTML's rules (the value
/// sanitization algorithm of `input type=range`): `min` 0 and `max` 100 by
/// default, a `max` below `min` is `min`, `step` 1 by default and none for
/// `any`, an unusable one the default.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Range {
    /// The least value.
    pub min: f64,
    /// The greatest value.
    pub max: f64,
    /// The step from `min`; `None` for `any`.
    pub step: Option<f64>,
}

fn number(s: Option<&str>) -> Option<f64> {
    s.and_then(|s| exact_num::parse_f64(s.trim()).ok())
        .filter(|n| n.is_finite())
}

impl Range {
    /// A range's bounds from its props.
    pub fn of(props: &PropList) -> Range {
        let min = number(props.str(PropId::Min)).unwrap_or(0.0);
        let max = number(props.str(PropId::Max)).unwrap_or(100.0).max(min);
        let step = match props.str(PropId::Step) {
            Some(s) if s.trim().eq_ignore_ascii_case("any") => None,
            s => Some(number(s).filter(|n| *n > 0.0).unwrap_or(1.0)),
        };
        Range { min, max, step }
    }

    /// `value` clamped and snapped as HTML sanitizes it: to the nearest
    /// step from `min` (half up), within `min` and `max`.
    pub fn sanitize(&self, value: f64) -> f64 {
        let clamped = value.clamp(self.min, self.max);
        let Some(step) = self.step else {
            return clamped;
        };
        let mut snapped = self.min + ((clamped - self.min) / step + 0.5).floor() * step;
        if snapped > self.max {
            snapped -= step;
        }
        // Tidy the float: a step of 0.01 lands on 0.85, not 0.8500000000000001.
        let tidy = (snapped * 1e9).round() / 1e9;
        tidy.clamp(self.min, self.max)
    }

    /// The value a range shows: its `value` sanitized, or with none (or an
    /// unreadable one) the midpoint, as HTML's default is.
    pub fn shown(&self, props: &PropList) -> f64 {
        let value =
            number(props.str(PropId::Value)).unwrap_or(self.min + (self.max - self.min) / 2.0);
        self.sanitize(value)
    }
}

/// A determinate progress's `value` and `max` by HTML's rules (the
/// `progress` element's current value and maximum): `max` is 1 unless it
/// reads as a number above 0; `value` is 0 unless it reads as one, and
/// then held to 0 and `max` (LLP 1116 D8).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Progress {
    /// The current value.
    pub value: f64,
    /// The maximum.
    pub max: f64,
}

impl Progress {
    /// A progress's value and maximum from its props.
    pub fn of(props: &PropList) -> Progress {
        let max = number(props.str(PropId::Max))
            .filter(|m| *m > 0.0)
            .unwrap_or(1.0);
        let value = number(props.str(PropId::Value))
            .unwrap_or(0.0)
            .clamp(0.0, max);
        Progress { value, max }
    }

    /// How much of the bar is filled, 0 to 1 (HTML's `position`).
    pub fn fraction(&self) -> f64 {
        self.value / self.max
    }
}

/// A determinate `progress`'s box (LLP 1116 D8; LLP 1115.000 D10.2). It is
/// HTML's `<progress>` made a block: a box with no content of its own whose
/// intrinsic size is `10em` by `1em` ([`progress_size`]; on the page,
/// `contain-intrinsic-size`), so with `width: auto` it fills a block
/// container as a `<div>` does and is `10em` wide where CSS sizes a box by
/// its content: a flex row's basis, a shrink-to-fit box. It shrinks below
/// that in a flex row (the page's `min-width: 0`), so a bar that is as wide
/// as its row gives way to its neighbours. Lowering writes it `width: 100%`;
/// under no width row at all it keeps the UA sheet's `width: 10em`, and
/// under no height row the UA's `height: 1em`, in a border box (Chrome 154,
/// as Gecko and WebKit). Its font size is a layout row, so a change to it
/// restyles the node. `kernel/tests/it/browser_controls.rs` holds each case
/// to Chrome's boxes.
pub(crate) fn progress_box(
    arena: &crate::arena::NodeArena,
    slot: u32,
    s: &mut crate::taffy::Style,
) {
    let style = arena.style(slot);
    let em = arena.computed_source(slot, StyleId::FontSize).font_size;
    s.item_is_table = false;
    if !style.mask.has(StyleId::Width) {
        s.size.width = crate::taffy::prelude::length(10.0 * em);
    }
    if !style.mask.has(StyleId::Height) {
        s.size.height = crate::taffy::prelude::length(em);
    }
    if !style.mask.has(StyleId::BoxSizing) {
        s.box_sizing = crate::taffy::style::BoxSizing::BorderBox;
    }
    if style.min_width == crate::Dimension::Auto {
        s.min_size.width = crate::taffy::prelude::length(0.0);
    }
}

/// A determinate `progress`'s intrinsic size, `10em` by `1em` of its own
/// font size: what it falls back to where no row sizes an axis, whatever
/// size the host's own bar reports (UIKit's is 4 points tall).
pub(crate) fn progress_size(arena: &crate::arena::NodeArena, slot: u32) -> (f32, f32) {
    let em = arena.computed_source(slot, StyleId::FontSize).font_size;
    (10.0 * em, em)
}

/// A range whose `width` is a percentage shrinks below its intrinsic width
/// in a flex row, as Chrome's does (CSS Sizing 3 §5.2.2: a form control
/// with a percentage width is compressible, its automatic minimum zero): a
/// range is `width: 100%` unless its author says otherwise (LLP 1115.000
/// D10.2), and beside a row's other children it takes what they leave.
/// An authored `min-width` is the author's.
pub(crate) fn range_box(arena: &crate::arena::NodeArena, slot: u32, s: &mut crate::taffy::Style) {
    let style = arena.style(slot);
    if matches!(style.width, crate::Dimension::Percent(_))
        && style.min_width == crate::Dimension::Auto
    {
        s.min_size.width = crate::taffy::prelude::length(0.0);
    }
}

/// One `option` of a `select`, as a menu shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Choice {
    /// The option's node.
    pub view: ViewId,
    /// Its `value`, or its text content with HTML whitespace collapsed, before CSS.
    pub value: String,
    /// Its display text, with HTML whitespace stripped and collapsed.
    pub label: String,
    /// Whether it may not be chosen.
    pub disabled: bool,
}

/// A native face's raster image and its decoded natural size, in points.
#[derive(Debug, Clone, PartialEq)]
pub struct ButtonRasterImage {
    /// The authored image receives intrinsic-size reports even though it has no native view.
    pub view: ViewId,
    /// The authored source, resolved by the host's image pipeline.
    pub source: String,
    /// The decoded natural dimensions; unknown until the host reports them.
    pub size: Option<(f32, f32)>,
}

/// A button's face (LLP 1069.011.000 D1): what every host projection shows
/// of it — a toolbar item, a tab, a menu row, a swipe action, a shortcut —
/// read live from its direct children, a custom `button` (`Pressable`) and a
/// native one (`ControlKind::Button`) alike.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct PressFace {
    /// Its first `text` child's text, processed by its effective `white-space`
    /// style; none when empty.
    pub title: Option<String>,
    /// The second text, the platform's semantic subtitle (LLP 1069.011.001 D3).
    pub subtitle: Option<String>,
    /// Axis and child order resolved to the platform's image placement.
    pub placement: crate::ButtonImagePlacement,
    /// Its one `image` child's symbol (`send`, or `sf/paperplane` for an SF
    /// Symbol by name), without `symbol:`.
    pub symbol: Option<String>,
    /// Whether that image child is a raster instead (the projection keeps its
    /// own path for it).
    pub raster: bool,
    /// Raster source and geometry beside the projection's raster flag.
    pub image: Option<ButtonRasterImage>,
    /// Whether the image comes before the title (the inline start).
    pub leading: bool,
    /// Its `aria-label`.
    pub label: Option<String>,
    /// Whether projections can show its direct children: at most one `text`
    /// and one `image`, with nothing else (LLP 1069.011.000 D1). A native
    /// button can additionally carry `subtitle` without fitting a projection.
    pub fits: bool,
    /// A tab's badge (LLP 1075.003 §9.9): the text of the one shown, filled
    /// box beside a tab's face that holds only a text, which a tab bar shows
    /// as its item's badge. None for every other button, and where a tab has
    /// no such box or two.
    pub badge: Option<String>,
}

/// Whether `node` is an `option`: a text node the `option` tag made.
pub fn is_option(node: &NodeRef<'_>) -> bool {
    is_option_node(node.node_type, node.props)
}

/// [`is_option`], from a node's type and props.
pub fn is_option_node(node_type: NodeType, props: &crate::PropList) -> bool {
    node_type == NodeType::Text && props.str(PropId::SemanticTag) == Some("option")
}

/// Collapse HTML's ASCII whitespace in an option's text.
pub fn option_label(text: &str) -> String {
    text.split_ascii_whitespace().collect::<Vec<_>>().join(" ")
}

/// Where an arrow, Home or End at a member of a painted group goes
/// (`Kernel::role_step_order`, LLP 1166.000 D2): to the first of `order` the
/// host can focus; with none, the key is consumed where it is. For a host
/// the kernel cannot ask while it decides: the Apple host's views live on
/// the main thread, its runtime on another.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoleStep {
    /// The group whose key it is.
    pub group: ViewId,
    /// The group's role, a row of the `roles` table.
    pub role: &'static str,
    /// The eligible members the key moves to, in the order they are tried.
    /// Home's and End's hold the focused member in its place when it is
    /// eligible: reached first, it is that end and the key moves nothing.
    pub order: Vec<ViewId>,
    /// Whether a move presses the member it reaches.
    pub press: bool,
}

/// A painted group's one Tab stop (`Kernel::role_tab_order`, LLP 1166.000
/// D2). A menu has no stop.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoleStop {
    /// The member's group.
    pub group: ViewId,
    /// The group's role, a row of the `roles` table.
    pub role: &'static str,
    /// A member has the focus: the first of `order` is the stop whatever
    /// the host can focus, and none when that member's `tabindex` is negative.
    pub held: bool,
    /// The members that can be the stop, in the order they are tried: the
    /// first the host can focus is the stop.
    pub order: Vec<ViewId>,
}

impl Kernel {
    /// A select's options in order, from its children (LLP 1069.001 D2);
    /// empty for any other node.
    pub fn select_choices(&self, view: ViewId) -> Vec<Choice> {
        let Some(select) = self.node(view) else {
            return Vec::new();
        };
        if ControlKind::of(select.node_type, select.props) != Some(ControlKind::Select) {
            return Vec::new();
        }
        let disabled = select.props.bool(PropId::Disabled) == Some(true);
        select
            .children()
            .into_iter()
            .filter_map(|id| self.node(id))
            .filter(is_option)
            .map(|option| Choice {
                view: option.id,
                value: option
                    .props
                    .str(PropId::Value)
                    .map_or_else(|| self.option_text(option.id, false), str::to_owned),
                label: self.option_text(option.id, true),
                disabled: disabled || option.props.bool(PropId::Disabled) == Some(true),
            })
            .collect()
    }

    // HTML's option text: the text content of the option and its
    // descendants, whitespace collapsed. Its value reads it before CSS
    // transforms; its label (`shown`) as each node's `text-transform` shows it.
    fn option_text(&self, view: ViewId, shown: bool) -> String {
        let mut text = String::new();
        let mut pending = vec![view];
        while let Some(id) = pending.pop() {
            if let Some(node) = self.node(id) {
                let own = node.props.str(PropId::Text).unwrap_or("");
                match node.shown_text().filter(|_| shown) {
                    Some(transformed) => text.push_str(&transformed),
                    None => text.push_str(own),
                }
                pending.extend(node.children().into_iter().rev());
            }
        }
        option_label(&text)
    }

    /// A radio's group, HTML's radio button group: every attached radio of
    /// its non-empty `name`, in tree order, itself included; itself alone
    /// when its name is empty or it is not attached. Empty for a node that
    /// is not a radio.
    pub fn radio_group(&self, view: ViewId) -> Vec<ViewId> {
        let Some(radio) = self.node(view) else {
            return Vec::new();
        };
        if ControlKind::of(radio.node_type, radio.props) != Some(ControlKind::Radio) {
            return Vec::new();
        }
        let name = radio.props.str(PropId::Name).unwrap_or("");
        if name.is_empty() {
            return vec![view];
        }
        let mut group = Vec::new();
        let mut stack: Vec<ViewId> = self.roots().into_iter().rev().collect();
        while let Some(id) = stack.pop() {
            let Some(node) = self.node(id) else { continue };
            if ControlKind::of(node.node_type, node.props) == Some(ControlKind::Radio)
                && node.props.str(PropId::Name) == Some(name)
            {
                group.push(id);
            }
            stack.extend(node.children().into_iter().rev());
        }
        if !group.contains(&view) {
            return vec![view];
        }
        group
    }

    /// The radio an arrow key moves the check to from `view` (HTML: the
    /// next or previous enabled radio of its group, wrapping): `None` when
    /// no other enabled radio is in its group.
    pub fn radio_step(&self, view: ViewId, forward: bool) -> Option<ViewId> {
        let group = self.radio_group(view);
        let at = group.iter().position(|id| *id == view)?;
        let n = group.len();
        (1..n)
            .map(|i| {
                group[if forward {
                    (at + i) % n
                } else {
                    (at + n - i) % n
                }]
            })
            .find(|id| {
                self.node(*id)
                    .is_some_and(|r| r.props.bool(PropId::Disabled) != Some(true))
            })
    }

    fn role_member(&self, view: ViewId, row: &crate::RoleKeys) -> bool {
        let Some(node) = self.node(view) else {
            return false;
        };
        // A native radio's role is the lowering's; its group is HTML's, by
        // `name` (`radio_group`), and its keys `radio_step`'s.
        if ControlKind::of(node.node_type, node.props) == Some(ControlKind::Radio) {
            return false;
        }
        let role = node.props.str(PropId::AccessibilityRole).unwrap_or("");
        // A member tag names the element the web makes of the node
        // (`host/web/src/element.rs`, `element`): a pressable or an inline
        // run with an `href` is an `a`; any other pressable, and a native
        // button, a `button`.
        let link = node.props.str(PropId::Href).is_some()
            && (node.node_type == NodeType::Pressable || node.is_inline_run());
        row.member_roles.iter().any(|member| {
            member
                .strip_suffix('*')
                .map_or(role == *member, |prefix| role.starts_with(prefix))
        }) || row.member_tags.iter().any(|tag| match *tag {
            "button" => {
                !link
                    && (node.node_type == NodeType::Pressable
                        && node
                            .props
                            .str(PropId::SemanticTag)
                            .is_none_or(|t| t == "button")
                        || ControlKind::of(node.node_type, node.props) == Some(ControlKind::Button))
            }
            "a[href]" => link,
            _ => false,
        })
    }

    fn role_group(
        &self,
        view: ViewId,
        children: bool,
    ) -> Option<(ViewId, &'static crate::RoleKeys)> {
        let member = self.node(view)?;
        let mut at = member.parent;
        if children {
            let parent = at.and_then(|id| self.node(id))?;
            return crate::ROLE_KEYS
                .iter()
                .find(|r| {
                    !r.descendants
                        && parent.props.str(PropId::AccessibilityRole) == Some(r.role)
                        && self.role_member(view, r)
                })
                .map(|row| (parent.id, row));
        }
        if crate::ROLE_KEYS
            .iter()
            .any(|r| r.descendants && member.props.str(PropId::AccessibilityRole) == Some(r.role))
        {
            return None;
        }
        while let Some(id) = at {
            let node = self.node(id)?;
            if let Some(row) = crate::ROLE_KEYS.iter().find(|r| {
                r.descendants && node.props.str(PropId::AccessibilityRole) == Some(r.role)
            }) {
                return self.role_member(view, row).then_some((id, row));
            }
            at = node.parent;
        }
        None
    }

    fn role_members(&self, group: ViewId, row: &crate::RoleKeys) -> Vec<ViewId> {
        let Some(node) = self.node(group) else {
            return Vec::new();
        };
        let candidates = if row.descendants {
            self.preorder_where(&node.children(), |_, _| true)
        } else {
            node.children()
        };
        candidates
            .into_iter()
            .filter(|id| {
                self.role_group(*id, !row.descendants)
                    .is_some_and(|(owner, _)| owner == group)
            })
            .collect()
    }

    /// Eligibility from what the kernel holds (LLP 1166.000 D1); the host's
    /// "can focus" is applied to the orders below.
    fn role_eligible(&self, view: ViewId) -> bool {
        let Some(node) = self.node(view) else {
            return false;
        };
        if node.props.bool(PropId::Disabled) == Some(true)
            || node.props.bool(PropId::AccessibilityDisabled) == Some(true)
            || node.computed_row(StyleId::Visibility, |s| s.visibility)
                != crate::Visibility::Visible
        {
            return false;
        }
        let mut at = Some(view);
        while let Some(id) = at {
            let Some(node) = self.node(id) else {
                return false;
            };
            if node.style.display == crate::Display::None
                || node.props.bool(PropId::Inert) == Some(true)
            {
                return false;
            }
            at = node.parent;
        }
        true
    }

    /// A painted group's key destination and whether to press it (LLP 1166.000 D2).
    /// `axis` overrides orientation for a host's sidebar. Direction is the group's
    /// computed CSS direction. `None` means the view or key is not the group's;
    /// a destination equal to `view` consumes the key without a press.
    pub fn role_step(
        &self,
        view: ViewId,
        key: &str,
        axis: Option<crate::RoleAxis>,
        mut can_focus: impl FnMut(ViewId) -> bool,
    ) -> Option<(ViewId, bool)> {
        let step = self.role_step_order(view, key, axis)?;
        let to = step
            .order
            .into_iter()
            .find(|id| can_focus(*id))
            .unwrap_or(view);
        Some((to, step.press && to != view))
    }

    /// `role_step` for a host that applies its "can focus" itself: the
    /// eligible members the key moves to, in the order they are tried.
    pub fn role_step_order(
        &self,
        view: ViewId,
        key: &str,
        axis: Option<crate::RoleAxis>,
    ) -> Option<RoleStep> {
        use crate::{Direction, RoleAxis};
        let (group, row, forward) = [true, false].into_iter().find_map(|children| {
            let (group, row) = self.role_group(view, children)?;
            let node = self.node(group)?;
            let vertical = row.orientation
                && node.props.str(PropId::AccessibilityOrientation) == Some("vertical");
            let axis = axis.unwrap_or(if vertical {
                RoleAxis::Vertical
            } else {
                row.axis
            });
            let rtl = node.computed_row(StyleId::Direction, |s| s.direction) == Direction::Rtl;
            let forward = match key {
                "ArrowDown" if axis != RoleAxis::Horizontal => Some(true),
                "ArrowUp" if axis != RoleAxis::Horizontal => Some(false),
                "ArrowRight" if axis != RoleAxis::Vertical => Some(!rtl),
                "ArrowLeft" if axis != RoleAxis::Vertical => Some(rtl),
                "Home" | "End" if row.ends => None,
                _ => return None,
            };
            Some((group, row, forward))
        })?;
        let members = self.role_members(group, row);
        let at = members.iter().position(|id| *id == view)?;
        let (before, after) = (&members[..at], &members[at + 1..]);
        // Past one end, around from the other when the row wraps.
        let around = |part: &[ViewId]| if row.wraps { part.to_vec() } else { Vec::new() };
        let order: Vec<ViewId> = match forward {
            Some(true) => after.iter().copied().chain(around(before)).collect(),
            Some(false) => before
                .iter()
                .rev()
                .copied()
                .chain(around(after).into_iter().rev())
                .collect(),
            // Home and End go to the first and last eligible member the host
            // can focus (D1), which only the host's predicate settles: every
            // member from that end, the focused one in its place. Reached
            // first, it is that end and the key moves nothing.
            None if key == "Home" => members,
            None => members.into_iter().rev().collect(),
        };
        Some(RoleStep {
            group,
            role: row.role,
            order: order
                .into_iter()
                .filter(|id| self.role_eligible(*id))
                .collect(),
            press: row.press && forward.is_some(),
        })
    }

    /// Whether a painted member is its group's one Tab stop (LLP 1166.000 D2).
    /// `None` leaves the Tab rule to the host: for a nonmember, and for a
    /// member of a group that sets no stop (a menu).
    /// A focused member suppresses the others even when it is ineligible or
    /// has an authored negative `tabindex`, which never becomes a stop.
    pub fn role_tab_stop(
        &self,
        view: ViewId,
        focused: Option<ViewId>,
        mut can_focus: impl FnMut(ViewId) -> bool,
    ) -> Option<bool> {
        let stop = self.role_tab_order(view, focused)?;
        let stop = if stop.held {
            stop.order.first().copied()
        } else {
            stop.order.into_iter().find(|id| can_focus(*id))
        };
        Some(stop == Some(view))
    }

    /// `role_tab_stop` for a host that applies its "can focus" itself:
    /// `view`'s group and the members that can be its stop, in the order
    /// they are tried.
    pub fn role_tab_order(&self, view: ViewId, focused: Option<ViewId>) -> Option<RoleStop> {
        let (group, row) = self
            .role_group(view, true)
            .or_else(|| self.role_group(view, false))?;
        let stop = |held, order| RoleStop {
            group,
            role: row.role,
            held,
            order,
        };
        // A row with no entry (a menu) sets no stop: its members keep the host's rule.
        let entry = row.tab_entry?;
        let allowed = |id| {
            self.node(id).is_some_and(|n| {
                n.props
                    .get(PropId::TabIndex)
                    .and_then(|v| v.as_int())
                    .is_none_or(|i| i >= 0)
            })
        };
        let all = self.role_members(group, row);
        if let Some(at) = focused.filter(|at| all.contains(at)) {
            return Some(stop(true, allowed(at).then_some(at).into_iter().collect()));
        }
        // The named member first, then the rest in tree order.
        let (named, rest): (Vec<_>, Vec<_>) = all
            .into_iter()
            .filter(|id| allowed(*id) && self.role_eligible(*id))
            .partition(|id| {
                self.node(*id)
                    .is_some_and(|n| n.props.bool(entry) == Some(true))
            });
        Some(stop(false, named.into_iter().chain(rest).collect()))
    }

    /// A radio's value, HTML's: its `value`, or `on` when it has none.
    pub fn radio_value(&self, view: ViewId) -> String {
        self.node(view)
            .and_then(|r| r.props.str(PropId::Value).map(str::to_owned))
            .unwrap_or_else(|| "on".into())
    }

    /// A button's face (LLP 1069.011.000 D1), its children read as they now
    /// stand (an `if` between them included); `None` for a node that is not
    /// a custom or native button.
    pub fn press_face(&self, view: ViewId) -> Option<PressFace> {
        let slot = self.arena().slot_of(view)?;
        self.arena().press_face(slot)
    }

    /// Computed native face rows, with masks recording only authored rows.
    /// A live query beside `press_face`, shared with measurement, avoids a
    /// second style snapshot that a host could read from a different epoch.
    pub fn button_face_style(&self, view: ViewId) -> Option<crate::ButtonFaceStyle> {
        self.arena().button_face_style(self.arena().slot_of(view)?)
    }

    /// The option a select shows: the one whose value its `value` names;
    /// with no `value`, the first enabled option, as an uncontrolled HTML
    /// select starts. `None` when its value names no option.
    pub fn select_chosen(&self, view: ViewId) -> Option<Choice> {
        let choices = self.select_choices(view);
        match self.node(view)?.props.str(PropId::Value) {
            Some(value) => choices.into_iter().find(|c| c.value == value),
            None => choices.into_iter().find(|c| !c.disabled),
        }
    }
}

/// HTML's maxlength applies to text field types and textarea, not number or controls.
pub fn text_maxlength(props: &crate::PropList) -> Option<usize> {
    if props.str(PropId::SemanticTag) != Some("textarea")
        && !matches!(
            props.str(PropId::Type).unwrap_or("text"),
            "text" | "search" | "url" | "tel" | "email" | "password"
        )
    {
        return None;
    }
    props
        .get(PropId::Maxlength)
        .and_then(crate::PropValue::as_int)
        .and_then(|n| usize::try_from(n).ok())
}

/// A user-entered replacement truncated on a scalar boundary to the HTML UTF-16 limit.
/// Authored value updates never call this; they may be longer than maxlength.
pub fn limit_text<'a>(props: &crate::PropList, text: &'a str) -> &'a str {
    let Some(limit) = text_maxlength(props) else {
        return text;
    };
    let mut length = 0;
    for (index, scalar) in text.char_indices() {
        length += scalar.len_utf16();
        if length > limit {
            return &text[..index];
        }
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::wire::Op;
    use crate::PropValue;

    fn select() -> Kernel {
        let mut k = Kernel::with_monospace();
        let mut ops = vec![
            Op::CreateView {
                id: 1,
                node_type: NodeType::View,
            },
            Op::CreateView {
                id: 2,
                node_type: NodeType::Control,
            },
            Op::SetProp {
                id: 2,
                prop: PropId::Type,
                value: PropValue::Str("select".into()),
            },
        ];
        for (id, value, text) in [(3, Some("s"), "  System\n default "), (4, None, "Dark")] {
            ops.push(Op::CreateView {
                id,
                node_type: NodeType::Text,
            });
            ops.push(Op::SetProp {
                id,
                prop: PropId::SemanticTag,
                value: PropValue::Str("option".into()),
            });
            ops.push(Op::SetProp {
                id,
                prop: PropId::Text,
                value: PropValue::Str(text.into()),
            });
            if let Some(v) = value {
                ops.push(Op::SetProp {
                    id,
                    prop: PropId::Value,
                    value: PropValue::Str(v.into()),
                });
            }
        }
        ops.push(Op::SetProp {
            id: 4,
            prop: PropId::Disabled,
            value: PropValue::Bool(true),
        });
        ops.push(Op::SetChildren {
            id: 2,
            children: vec![3, 4],
        });
        ops.push(Op::SetChildren {
            id: 1,
            children: vec![2],
        });
        ops.push(Op::AttachRoot { id: 1 });
        k.apply(0, 1, &ops).unwrap();
        k
    }

    #[test]
    fn date_values_are_htmls_formats() {
        use ControlKind::*;
        for (kind, ok) in [
            (Date, "2026-09-27"),
            (Date, "2024-02-29"),
            (Date, ""),
            (Time, "14:30"),
            (Time, "14:30:15"),
            (Time, "14:30:15.5"),
            (DateTimeLocal, "2026-09-27T14:30"),
            (DateTimeLocal, "2026-09-27 14:30"),
            (DateTimeLocal, "2026-09-27T14:30:45.500"),
        ] {
            assert!(kind.valid_value(ok), "{kind:?} {ok}");
        }
        for (kind, bad) in [
            (Date, "2026-13-01"),
            (Date, "2025-02-29"),
            (Date, "26-09-27"),
            (Date, "0000-01-01"),
            (Time, "24:00"),
            (Time, "9:30"),
            (Time, "14:30:15."),
            (DateTimeLocal, "2026-09-27  14:30"),
            (DateTimeLocal, "2026-09-27"),
        ] {
            assert!(!kind.valid_value(bad), "{kind:?} {bad}");
        }
    }

    #[test]
    fn date_numbers_are_milliseconds_without_a_time_zone() {
        use ControlKind::*;
        for (kind, text, number) in [
            (Date, "0001-01-01", -62_135_596_800_000),
            (Date, "1969-12-31", -86_400_000),
            (Date, "1970-01-01", 0),
            (Date, "10000-01-01", 253_402_300_800_000),
            (Date, "010000-01-01", 253_402_300_800_000),
            (Time, "09:00", 32_400_000),
            (Time, "09:00:00", 32_400_000),
            (Time, "09:00:00.1", 32_400_100),
            (Time, "09:00:00.10", 32_400_100),
            (Time, "09:00:00.100", 32_400_100),
            (Time, "23:59:59.999", 86_399_999),
            (DateTimeLocal, "1969-12-31T23:59:59.999", -1),
            (DateTimeLocal, "1970-01-01T00:00:00.001", 1),
        ] {
            assert_eq!(kind.date_value(text), Some(number), "{kind:?} {text}");
        }
        for (year, days) in [(1900, 1), (2000, 2), (2024, 2), (2100, 1), (u32::MAX, 1)] {
            let before = Date.date_value(&format!("{year}-02-28")).unwrap();
            let after = Date.date_value(&format!("{year}-03-01")).unwrap();
            assert_eq!(after - before, days * 86_400_000, "{year}");
        }
        for kind in [Date, Time, DateTimeLocal, Range] {
            assert_eq!(kind.date_value(""), None);
            assert_eq!(kind.date_value("invalid"), None);
        }
    }

    #[test]
    fn a_range_clamps_and_snaps_as_html_does() {
        let mut props = PropList::default();
        let r = Range::of(&props);
        assert_eq!((r.min, r.max, r.step), (0.0, 100.0, Some(1.0)));
        assert_eq!(r.shown(&props), 50.0);
        assert_eq!(r.sanitize(40.5), 41.0);
        assert_eq!(r.sanitize(140.0), 100.0);
        props.set(PropId::Min, PropValue::Str("0.85".into()));
        props.set(PropId::Max, PropValue::Str("1.25".into()));
        props.set(PropId::Step, PropValue::Str("0.01".into()));
        let r = Range::of(&props);
        assert_eq!(r.sanitize(1.123), 1.12);
        assert_eq!(r.sanitize(0.1), 0.85);
        props.set(PropId::Step, PropValue::Str("any".into()));
        assert_eq!(Range::of(&props).sanitize(1.123), 1.123);
        props.set(PropId::Step, PropValue::Str("0.3".into()));
        props.set(PropId::Min, PropValue::Str("0".into()));
        props.set(PropId::Max, PropValue::Str("1".into()));
        assert_eq!(
            Range::of(&props).sanitize(1.0),
            0.9,
            "a step past max steps back"
        );
    }

    #[test]
    fn a_progress_holds_its_value_to_htmls_bounds() {
        let mut props = PropList::default();
        props.set(PropId::Type, PropValue::Str("progress".into()));
        assert_eq!(
            ControlKind::of(NodeType::Control, &props),
            Some(ControlKind::Progress),
            "no value: the activity indicator"
        );
        props.set(PropId::Value, PropValue::Str("0.25".into()));
        assert_eq!(
            ControlKind::of(NodeType::Control, &props),
            Some(ControlKind::ProgressBar)
        );
        let p = Progress::of(&props);
        assert_eq!((p.value, p.max, p.fraction()), (0.25, 1.0, 0.25));
        props.set(PropId::Max, PropValue::Str("8".into()));
        props.set(PropId::Value, PropValue::Str("3".into()));
        assert_eq!(Progress::of(&props).fraction(), 0.375);
        props.set(PropId::Value, PropValue::Str("9".into()));
        assert_eq!(Progress::of(&props).value, 8.0, "above max: max");
        props.set(PropId::Value, PropValue::Str("-1".into()));
        assert_eq!(Progress::of(&props).value, 0.0, "below 0: 0");
        props.set(PropId::Value, PropValue::Str("lots".into()));
        assert_eq!(Progress::of(&props).value, 0.0, "unreadable: 0");
        props.set(PropId::Max, PropValue::Str("0".into()));
        props.set(PropId::Value, PropValue::Str("0.5".into()));
        assert_eq!(Progress::of(&props).max, 1.0, "a max of 0 or less: 1");
    }

    #[test]
    fn a_selects_options_are_its_children_by_htmls_rules() {
        let k = select();
        let choices = k.select_choices(2);
        assert_eq!(choices.len(), 2);
        assert_eq!(choices[0].value, "s");
        assert_eq!(choices[0].label, "System default");
        assert_eq!(choices[1].value, "Dark", "no value: the label");
        assert!(choices[1].disabled);
        assert_eq!(k.select_chosen(2).map(|c| c.value), Some("s".into()));
        assert!(k.select_choices(1).is_empty());
        assert_eq!(
            ControlKind::of(NodeType::Control, k.node(2).unwrap().props),
            Some(ControlKind::Select)
        );
    }

    #[test]
    fn option_labels_collapse_only_html_whitespace() {
        let mut k = select();
        let label = "\u{a0}b\u{a0}c\u{b}\u{2003}";
        k.apply(
            0,
            2,
            &[
                Op::SetProp {
                    id: 4,
                    prop: PropId::Text,
                    value: PropValue::Str(format!("\t\n {label}\r\u{c}").into()),
                },
                Op::SetProp {
                    id: 2,
                    prop: PropId::Value,
                    value: PropValue::Str(label.into()),
                },
            ],
        )
        .unwrap();
        let choices = k.select_choices(2);
        assert_eq!(choices[1].label, label);
        assert_eq!(choices[1].value, label);
        assert_eq!(k.select_chosen(2).map(|c| c.view), Some(4));
    }

    #[test]
    fn option_values_ignore_text_transform() {
        let mut k = select();
        let mut style = crate::StyleProps::default();
        style
            .set_dynamic(
                StyleId::TextTransform,
                &crate::StyleValue::Text("uppercase".into()),
            )
            .unwrap();
        k.apply(
            0,
            2,
            &[
                Op::SetStyle {
                    id: 1,
                    patch: Box::new(style),
                },
                Op::SetProp {
                    id: 2,
                    prop: PropId::Value,
                    value: "Dark".into(),
                },
            ],
        )
        .unwrap();
        let choices = k.select_choices(2);
        assert_eq!(choices[0].value, "s");
        assert_eq!(choices[1].label, "DARK");
        assert_eq!(choices[1].value, "Dark");
        assert_eq!(k.select_chosen(2).map(|c| c.view), Some(4));
    }

    #[test]
    fn option_values_include_own_text_and_descendants() {
        let mut k = select();
        k.apply(
            0,
            2,
            &[
                Op::CreateView {
                    id: 5,
                    node_type: NodeType::Text,
                },
                Op::SetProp {
                    id: 5,
                    prop: PropId::Text,
                    value: "er".into(),
                },
                Op::SetChildren {
                    id: 4,
                    children: vec![5],
                },
                Op::SetProp {
                    id: 2,
                    prop: PropId::Value,
                    value: "Darker".into(),
                },
            ],
        )
        .unwrap();
        let choices = k.select_choices(2);
        assert_eq!(choices[1].value, "Darker");
        assert_eq!(choices[1].label, "Darker", "the label reads the same text");
        assert_eq!(k.select_chosen(2).map(|c| c.view), Some(4));
    }

    #[test]
    fn a_radios_group_is_its_name_in_tree_order() {
        let mut k = Kernel::with_monospace();
        let mut ops = vec![Op::CreateView {
            id: 1,
            node_type: NodeType::View,
        }];
        for (id, name, disabled) in [
            (2, "a", false),
            (3, "b", false),
            (4, "a", true),
            (5, "a", false),
            (6, "", false),
        ] {
            ops.push(Op::CreateView {
                id,
                node_type: NodeType::Control,
            });
            ops.push(Op::SetProp {
                id,
                prop: PropId::Type,
                value: PropValue::Str("radio".into()),
            });
            ops.push(Op::SetProp {
                id,
                prop: PropId::Name,
                value: PropValue::Str(name.into()),
            });
            if disabled {
                ops.push(Op::SetProp {
                    id,
                    prop: PropId::Disabled,
                    value: PropValue::Bool(true),
                });
            }
        }
        ops.push(Op::SetChildren {
            id: 1,
            children: vec![2, 3, 4, 5, 6],
        });
        ops.push(Op::AttachRoot { id: 1 });
        k.apply(0, 1, &ops).unwrap();
        assert_eq!(k.radio_group(2), vec![2, 4, 5]);
        assert_eq!(k.radio_group(3), vec![3]);
        assert_eq!(k.radio_group(6), vec![6], "no name: a group of its own");
        assert!(k.radio_group(1).is_empty());
        // The arrows skip a disabled radio and wrap.
        assert_eq!(k.radio_step(2, true), Some(5));
        assert_eq!(k.radio_step(5, true), Some(2));
        assert_eq!(k.radio_step(2, false), Some(5));
        assert_eq!(k.radio_step(3, true), None);
        assert_eq!(k.radio_value(2), "on");
    }
}

mod focus;
pub use focus::{
    resolve_focus_gaps, FocusGap, FocusHistory, FocusIdentity, FocusMembers, FocusOrder,
    FocusPolicy, FocusQuery, FormerFocusTree,
};
