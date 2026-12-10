//! The fresh walk: the settled kernel as the scene's tables. It records facts (kind, flags,
//! frame, child list, and the side rows a node has) and nothing a consumer derives from
//! them (tier, name, hit region, inertness).
use crate::*;
#[cfg(exact_native)]
#[path = "native_dialogs.rs"]
mod native_dialogs;
#[cfg(exact_native)]
pub use native_dialogs::read_dialog_popover;
#[cfg(exact_native)]
type DialogPopoverReader = fn(&Kernel, &NodeRef<'_>) -> (bool, Option<u32>);
#[cfg(exact_native)]
#[path = "native_effects.rs"]
mod native_effects;
#[cfg(exact_native)]
#[path = "native_fields.rs"]
mod native_fields;
#[cfg(exact_native)]
#[path = "native_navigation.rs"]
pub(crate) mod native_navigation;
#[cfg(exact_vectors)]
#[path = "vector.rs"]
mod vector;
use exact_kernel::generated::StyleId;
use exact_kernel::{ControlKind, Kernel, NodeRef, PropId, StyleMask, TextAlign};
use scroll_work::text;
/// The selected reader of a node's accessibility state and progress (R11).
pub type Access = fn(&exact_kernel::PropList, Kind) -> Refused<(u32, u32)>;
#[cfg(exact_native)]
pub type InputFlags<'a> = dyn Fn(&NodeRef<'_>, u32) -> u32 + 'a;
#[cfg(debug_assertions)]
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum InputSeed {
    #[default]
    None,
    IgnoreCoverage,
    IgnoreAncestry,
    IgnoreFlags,
    StaleBindings,
    RebuildBindings,
    ReadArena,
    AdmitAttached,
    IgnoreAuthoredInert,
    InheritThroughSheet,
    CutAtPush,
    StaleAuthoredInert,
    RereadAuthoredInert,
    PublishBeforeScroll,
    KeepBlockedComposition,
    SkipDialogControl,
    /// The covered-header cache reads a node's bar facts without its computed `visibility`.
    HeaderFacts,
    /// A press or text input reaches a control whose computed `visibility` hides it.
    AcceptHidden,
}

/// What the engine knows beside the kernel.
#[derive(Clone, Copy, Default)]
pub struct Facts<'a> {
    /// The router's retained visits in stack order, each with its canonical URL.
    pub visits: &'a [(u64, String)],
    /// The route each retained visit names, by visit: its position in the plan's routes table
    /// plus one, as the router names it.
    pub routes: &'a [(u64, u32)],
    /// The host's cached reading for the committed kernel epoch being published.
    #[doc(hidden)]
    pub authored_inert: Option<bool>,
    #[doc(hidden)]
    pub routes_changed: bool,
    /// Development builds: the plan site a node came from.
    pub site: Option<&'a dyn Fn(u32) -> Option<u32>>,
    #[cfg(exact_vectors)]
    pub vector_site: Option<&'a dyn Fn(u32) -> Option<u32>>,
    /// The reader of accessibility state, for an app that presents it; without it no node's
    /// state is read, and its `Authored` row carries only an authored role.
    pub access: Option<Access>,
    #[cfg(exact_native)]
    pub pressed: Option<&'a dyn Fn(u32) -> bool>,
    /// Whether a realised entry and its outlet have an enabled authored Back press.
    pub back_guard: Option<&'a dyn Fn(u32, u32) -> bool>,
    #[cfg(exact_native)]
    pub presented: Option<crate::PresentedStack<'a>>,
    #[cfg(exact_native)]
    pub input_flags: Option<&'a InputFlags<'a>>,
    /// The selected action carrier presents alert popovers as modal dialogs.
    #[cfg(exact_native)]
    pub dialog_popovers: Option<DialogPopoverReader>,
    #[cfg(debug_assertions)]
    pub work: Option<&'a std::cell::Cell<[usize; 3]>>,
    #[cfg(debug_assertions)]
    #[doc(hidden)]
    pub input_seed: InputSeed,
}
#[cfg(debug_assertions)]
#[doc(hidden)]
impl Facts<'_> {
    pub const IGNORE_COVERAGE: InputSeed = InputSeed::IgnoreCoverage;
    pub const IGNORE_ANCESTRY: InputSeed = InputSeed::IgnoreAncestry;
    pub const IGNORE_FLAGS: InputSeed = InputSeed::IgnoreFlags;
    pub const STALE_BINDINGS: InputSeed = InputSeed::StaleBindings;
    pub const REBUILD_BINDINGS: InputSeed = InputSeed::RebuildBindings;
    pub const READ_ARENA: InputSeed = InputSeed::ReadArena;
    pub const ADMIT_ATTACHED: InputSeed = InputSeed::AdmitAttached;
    pub const IGNORE_AUTHORED_INERT: InputSeed = InputSeed::IgnoreAuthoredInert;
    pub const INHERIT_THROUGH_SHEET: InputSeed = InputSeed::InheritThroughSheet;
    pub const CUT_AT_PUSH: InputSeed = InputSeed::CutAtPush;
    pub const STALE_AUTHORED_INERT: InputSeed = InputSeed::StaleAuthoredInert;
    pub const REREAD_AUTHORED_INERT: InputSeed = InputSeed::RereadAuthoredInert;
    pub const PUBLISH_BEFORE_SCROLL: InputSeed = InputSeed::PublishBeforeScroll;
    pub const KEEP_BLOCKED_COMPOSITION: InputSeed = InputSeed::KeepBlockedComposition;
    pub const SKIP_DIALOG_CONTROL: InputSeed = InputSeed::SkipDialogControl;
    pub const HEADER_FACTS: InputSeed = InputSeed::HeaderFacts;
    pub const ACCEPT_HIDDEN: InputSeed = InputSeed::AcceptHidden;
}

impl Facts<'_> {
    pub(crate) fn write_entries(
        &self,
        mut binding: impl FnMut(u64) -> Option<(u32, u32, Presentation)>,
        mut write: impl FnMut(Entry, &str) -> Refusal,
    ) -> Refusal {
        #[cfg(exact_native)]
        let presented = self.presented.map(|s| s.index()).transpose()?;
        for (order, (visit, url)) in self.visits.iter().enumerate() {
            let (node, outlet, presentation) =
                binding(*visit).unwrap_or((0, 0, Presentation::Push));
            let entry = Entry::new(
                *visit,
                node,
                outlet,
                entry_order(order)?,
                presentation as u32,
                self.route(*visit),
                0,
                0,
            );
            #[cfg(exact_native)]
            let entry = entry.with_indexed_selection(presented.as_ref());
            let entry = if self.back_guard.is_some_and(|read| node != 0 && read(node, outlet)) {
                entry.with_back_guarded(true)
            } else {
                entry
            };
            write(entry, url)?;
        }
        Ok(())
    }

    /// The route `visit` names, or 0 when the engine gave none.
    pub(crate) fn route(&self, visit: u64) -> u32 {
        self.routes.iter().find(|(v, _)| *v == visit).map_or(0, |(_, r)| *r)
    }
}
impl Role {
    /// The role an authored `role` value names: its first token the table names, compared
    /// ASCII case-insensitively and with ARIA's other spellings (WAI-ARIA 1.2 §7.1, role
    /// fallback); none for an empty value, which names no role.
    pub fn authored(value: &str) -> Refused<Option<Role>> {
        if value.trim().is_empty() {
            return Ok(None);
        }
        let named = |token: &str| {
            let alias = ROLE_ALIASES.iter().find(|(a, _)| a.eq_ignore_ascii_case(token));
            Role::named(token).or(alias.map(|(_, r)| *r))
        };
        match value.split_ascii_whitespace().find_map(named) {
            Some(role) => Ok(Some(role)),
            None => Err(format!("role `{value}` is not in scene/tables/scene.json; add it there")),
        }
    }
}

/// Where a walk puts what it finds.
pub(crate) trait Sink {
    /// The side tables this sink takes, one bit each. The walk's code for any other is not
    /// reached for it, and a node with a fact for one is refused.
    const TABLES: u64;
    fn roots(&mut self, roots: Vec<u32>) -> Refusal;
    fn item(&mut self, item: Item) -> Refusal;
    fn row<R: Side>(&mut self, row: R, text: String) -> Refusal;
    #[cfg(all(test, exact_scene_colours))]
    fn read_colour(
        &mut self,
        read: impl Fn() -> exact_kernel::ColorValue,
    ) -> exact_kernel::ColorValue {
        read()
    }
}

pub(crate) fn takes<S: Sink, R: Side>() -> bool {
    S::TABLES & (1u64 << R::TABLE as u32) != 0
}

pub(crate) fn row<S: Sink, R: Side>(
    sink: &mut S,
    row: R,
    text: impl FnOnce() -> String,
) -> Refusal {
    if !takes::<S, R>() {
        let (key, table) = (row.key(), R::TABLE.name());
        return Err(format!(
            "{key} has a {table} row, which these tables leave out; publish it through a producer"
        ));
    }
    row.validate()?;
    sink.row(row, text())
}

/// Authored presence and nearest alignment, in one walk for all inherited text rows.
/// Compiler-implied rows (`!written`) and native control/link boundaries stop inheritance
/// from enclosing containers so platform controls keep their platform defaults.
fn text_authors(kernel: &Kernel, n: &NodeRef<'_>) -> (StyleMask, TextAlign) {
    use exact_kernel::{Appearance, NodeType};
    let control_rows = StyleMask::of(StyleId::TextColor)
        .union(StyleMask::of(StyleId::FontSize))
        .union(StyleMask::of(StyleId::FontWeight))
        .union(StyleMask::of(StyleId::TextAlign));
    let text_rows = control_rows.union(StyleMask::of(StyleId::Direction));
    let (mut authored, mut decided, mut alignment) =
        (StyleMask::EMPTY, StyleMask::EMPTY, TextAlign::Start);
    let mut at = Some(*n);
    while let Some(cur) = at {
        let open = text_rows.minus(decided);
        if open.is_empty() {
            break;
        }
        let present = cur.style.mask.intersect(open);
        let written = present.intersect(cur.style.written);
        if written.has(StyleId::TextAlign) {
            alignment = cur.style.text_align;
        }
        authored = authored.union(written);
        decided = decided.union(present);
        let control = cur.node_type == NodeType::Control
            || (cur.node_type == NodeType::TextInput && cur.style.appearance != Appearance::None);
        if control {
            decided = decided.union(control_rows.minus(cur.style.written));
        }
        if cur.node_type == NodeType::Text
            && cur.props.link().is_some()
            && !cur.style.written.has(StyleId::TextColor)
        {
            decided.set(StyleId::TextColor);
        }
        at = cur.parent.and_then(|id| kernel.node(id));
    }
    (authored, alignment)
}
pub(crate) fn record_node<S: Sink>(
    kernel: &Kernel,
    n: &NodeRef<'_>,
    facts: &Facts,
    authored_inert: bool,
    sink: &mut S,
) -> Refused<Node> {
    #[cfg(debug_assertions)]
    facts.count_record();
    let (node, props) = (n.id, &n.props);
    let control = ControlKind::of(n.node_type, props);
    let kind = kind_of(n.node_type, control);
    let text_kind = matches!(kind, Some(Kind::Text | Kind::Field));
    let (authored, alignment) =
        if text_kind { text_authors(kernel, n) } else { (StyleMask::EMPTY, TextAlign::Start) };
    crate::paint::record(kernel, n, sink, text_kind && authored.has(StyleId::TextColor))?;
    let kind = kind.ok_or_else(|| {
        let what = format!("{:?}", n.node_type);
        format!("the scene has no kind for {what}; add its row to scene/tables/scene.json")
    })?;
    #[cfg(exact_native)]
    native_fields::record(kernel, n, sink)?;
    #[cfg(exact_native)]
    native_dialogs::record(kernel, n, facts, sink)?;
    #[cfg(exact_native)]
    native_effects::record_selected(kernel, n, sink)?;
    #[cfg(exact_native)]
    native_navigation::record(kernel, n, facts, sink)?;
    #[cfg(exact_vectors)]
    vector::record(n, facts, sink)?;
    let mut flags = kind.flags();
    #[cfg(exact_native)]
    if props.link().is_some() {
        flags |= flag::PRESSABLE | flag::FOCUSABLE;
    }
    match props.bool(PropId::Focusable) {
        Some(true) => flags |= flag::FOCUSABLE,
        Some(false) => flags &= !flag::FOCUSABLE,
        None => {}
    }
    if props.bool(PropId::Disabled) == Some(true) {
        flags |= flag::DISABLED;
    }
    if authored_inert && props.bool(PropId::Inert) == Some(true) {
        flags |= flag::AUTHOREDINERT;
    }
    if authored.has(StyleId::Direction)
        && text!(facts, n.paragraph()).direction == exact_kernel::Direction::Rtl
    {
        flags |= flag::LAYOUTRTL;
    }
    if kind == Kind::Field && props.str(PropId::SemanticTag) == Some("textarea") {
        flags |= flag::FIELDMULTILINE;
    }
    let role = props.str(PropId::AccessibilityRole).map(Role::authored).transpose()?.flatten();
    #[cfg(exact_native)]
    let role = role.or_else(|| props.link().map(|_| Role::Link));
    let role = if kind.decorative_when_unnamed()
        && role.is_none_or(|r| r == kind.role())
        && props.str(PropId::AccessibilityLabel).is_none_or(str::is_empty)
    {
        Some(Role::None)
    } else {
        role
    };
    let mut authored_role =
        role.filter(|&r| r != kind.role()).map(|r| Authored::new(node, r as u32, 0, 0));
    if let Some(read) = facts.access {
        let (state, value) = read(props, kind)?;
        if authored_role.is_some() || state != 0 {
            let role = authored_role.map_or(kind.role() as u32, |a| a.role);
            authored_role = Some(Authored::new(node, role, state, value));
        }
    }
    if let Some(r) = authored_role {
        row(sink, r, String::new)?;
    }
    if let Some(default) = props.heading() {
        let level = match props.get(PropId::AccessibilityHeadingLevel) {
            Some(exact_kernel::PropValue::Int(level)) => *level,
            None => default,
            _ => {
                return Err("heading aria-level is not an integer; publish an integer level".into());
            }
        };
        let level = u32::try_from(level)
            .map_err(|_| "heading level overflows u32; publish a valid level")?;
        let style = text!(facts, n.text_style());
        row(
            sink,
            Heading::new(node, level, style.font_size, u32::from(style.font_weight)),
            String::new,
        )?;
    }
    if let Some(label) = props.str(PropId::AccessibilityLabel) {
        row(sink, Label::new(node), || label.to_string())?;
    }
    let text = match kind {
        Kind::Text => text!(facts, n.text_runs()).iter().map(|r| r.text.as_ref()).collect(),
        Kind::Field => props.str(PropId::Value).unwrap_or_default().to_string(),
        _ => String::new(),
    };
    if matches!(kind, Kind::Text | Kind::Field)
        && props.heading().is_none()
        && authored.has(StyleId::FontSize)
    {
        row(sink, Font::new(node, text!(facts, n.text_style()).font_size), String::new)?;
    }
    let weight = props.heading().is_none() && authored.has(StyleId::FontWeight);
    let directed = authored.has(StyleId::Direction);
    let aligns = authored.has(StyleId::TextAlign) || directed;
    let geometry = false;
    #[cfg(exact_typography)]
    // The optional catalogue retains natural metrics too, including after class removal.
    let geometry = text_kind;
    if weight || aligns || geometry {
        let alignment = if directed || alignment == TextAlign::End {
            text!(facts, n.paragraph()).text_align
        } else {
            alignment
        };
        let own_weight = (n.style.mask.has(StyleId::FontWeight)
            && n.style.written.has(StyleId::FontWeight))
        .into();
        #[cfg(not(exact_typography))]
        let typography = TextStyle::new(
            node,
            if weight { text!(facts, n.text_style()).font_weight.into() } else { 0 },
            if aligns { alignment as u32 + 1 } else { 0 },
            own_weight,
        );
        #[cfg(exact_typography)]
        let typography = TextStyle::new(
            node,
            if weight { text!(facts, n.text_style()).font_weight.into() } else { 0 },
            if aligns { alignment as u32 + 1 } else { 0 },
            own_weight,
            text!(facts, n.text_style()).line_height.is_some().into(),
            text!(facts, n.text_style()).line_height.unwrap_or(0.),
            kernel.text_measurement(node).and_then(|m| m.first_baseline).unwrap_or(0.),
            text!(facts, n.paragraph()).line_clamp,
            text!(facts, n.paragraph()).text_overflow as u32,
            text!(facts, n.paragraph()).white_space as u32,
            text!(facts, n.text_style()).letter_spacing,
            text!(facts, n.text_style()).font_style as u32,
            text!(facts, n.text_style()).font_variant_numeric.into(),
            text_decoration(kernel, node),
            if directed { text!(facts, n.paragraph()).direction as u32 + 1 } else { 0 },
        );
        row(sink, typography, String::new)?;
    }
    if !text.is_empty() {
        row(sink, Text::new(node), || text)?;
    }
    if flags & (flag::PRESSABLE | flag::EDITABLE) != 0 {
        let [top, right, bottom, left] = n.style.hit_slop(kernel.arena().env());
        if [top, right, bottom, left] != [0.; 4] {
            row(sink, Slop::new(node, top, right, bottom, left), String::new)?;
        }
    }
    if let Some(site) = facts.site.and_then(|site| site(node)) {
        row(sink, Site::new(node, site), String::new)?;
    }
    if flags & flag::SCROLLS != 0 && !n.children().is_empty() {
        let env = kernel.env_of(node);
        let s = n.style;
        let overflow_y =
            if !s.mask.has(exact_kernel::StyleId::OverflowY) && n.node_type.scrolls_by_default() {
                exact_kernel::Overflow::Auto
            } else {
                s.overflow_y
            };
        let overflow_x = s.overflow_x.computed(overflow_y);
        let overflow_y = overflow_y.computed(s.overflow_x);
        // The kernel's solver default is visible; Clip also clips without scrolling.
        let clips = [overflow_x, overflow_y].map(|v| v != exact_kernel::Overflow::Visible);
        if clips[0] != clips[1] {
            return Err(format!(
                "node {node} has one-axis overflow clipping; add an axis-aware clip record before publishing it"
            ));
        }
        if clips[0] {
            let [top, right, bottom, left] = n.style.border_widths_in(&env);
            let (width, height) =
                ((n.frame.width - left - right).max(0.), (n.frame.height - top - bottom).max(0.));
            row(sink, ClipRect::new(node, left, top, width, height), String::new)?;
        }
    }
    let (f, parent) = (n.frame, n.parent.and_then(|p| kernel.node(p)));
    let (x, y) = parent.map_or((f.x, f.y), |p| (f.x - p.frame.x, f.y - p.frame.y));
    #[cfg(exact_native)]
    if let Some(read) = facts.input_flags {
        flags |= read(n, flags);
    }
    Ok(Node::new(node, n.key.generation, kind as u32, flags, x, y, f.width, f.height))
}
pub(crate) fn record<S: Sink>(
    kernel: &Kernel,
    n: &NodeRef<'_>,
    facts: &Facts,
    authored_inert: bool,
    sink: &mut S,
) -> Refused<Item> {
    let record = record_node(kernel, n, facts, authored_inert, sink)?;
    let inline = |c: &u32| kernel.node(*c).is_some_and(|c| c.is_inline_run());
    let children = n.children().into_iter().filter(|c| !inline(c)).collect();
    Ok(Item { node: record, children })
}

/// The settled kernel's tables, in preorder.
pub fn walk(kernel: &Kernel, facts: &Facts) -> Refused<Tables> {
    let header = Header { whole: 1, ..Header::default() };
    let mut pack = Pack::<{ !0 }>(Revision { header, ..Revision::default() });
    walk_into(kernel, facts, &mut pack)?;
    Tables::of(&pack.0)
}

/// The walk into a sink. Entries are the router's visits, each bound to the node that
/// realises it by carrying its navigation key below an outlet (a node naming a Back).
pub(crate) fn walk_into<S: Sink>(kernel: &Kernel, facts: &Facts, sink: &mut S) -> Refusal {
    crate::paint::order(kernel, sink)?;
    let roots = kernel.roots();
    let entries = takes::<S, Entry>();
    if !entries && !facts.visits.is_empty() {
        return Err("these tables leave out entries; publish visits through a producer".into());
    }
    let mut realised = entries.then(BTreeMap::new);
    let mut stack: Vec<(u32, u32)> = roots.iter().rev().map(|&r| (r, 0)).collect();
    sink.roots(roots)?;
    let authored_inert = facts.read_authored_inert(kernel);
    while let Some((id, outlet)) = stack.pop() {
        let n = kernel.node(id).ok_or("a settled node disappeared; publish after the commit")?;
        let item = record_selected(kernel, &n, facts, authored_inert, sink)?;
        let key = n.props.str(PropId::NavigationKey).filter(|_| entries && outlet != 0);
        let visit = key.and_then(|k| k.parse::<u64>().ok());
        if let (Some(visit), Some(realised)) = (visit, &mut realised) {
            let p = n.props.str(PropId::NavigationPresentation).unwrap_or_default();
            let fix = "add it to scene/tables/scene.json";
            let presentation = Presentation::from_kernel(p)
                .ok_or_else(|| format!("presentation {p} is not in the scene's table; {fix}"))?;
            realised.entry(visit).or_insert((id, outlet, presentation));
        }
        let below = if n.props.contains(PropId::NavigationBack) { id } else { outlet };
        stack.extend(item.children.iter().rev().map(|&c| (c, below)));
        sink.item(item)?;
    }
    facts.write_entries(
        |visit| realised.as_ref().and_then(|entries| entries.get(&visit).copied()),
        |entry, url| row(sink, entry, || url.to_owned()),
    )
}
#[cfg(exact_typography)]
pub(crate) fn text_decoration(kernel: &Kernel, node: u32) -> u32 {
    // Decoration propagates through ancestors even when the child specifies none.
    let mut at = Some(node);
    let mut lines = 0;
    while let Some(id) = at {
        lines |=
            kernel.node(id).expect("decoration node is live").style.text_decoration_line as u32;
        at = kernel.node(id).expect("decoration node is live").parent;
    }
    lines
}

// Keep the shared writer's panic locations stable across catalogue selection.
#[cfg(not(exact_scene_admission))]
pub(crate) use record as record_selected;

#[cfg(exact_scene_admission)]
pub(crate) fn record_selected<S: Sink>(
    kernel: &Kernel,
    n: &NodeRef<'_>,
    facts: &Facts,
    authored_inert: bool,
    sink: &mut S,
) -> Refused<Item> {
    if n.node_type.is_metadata() {
        #[cfg(debug_assertions)]
        facts.count_record();
        return native_navigation::metadata(n, sink);
    }
    record(kernel, n, facts, authored_inert, sink)
}

mod scroll_work {
    #[cfg(debug_assertions)]
    macro_rules! text {
        ($facts:expr, $read:expr) => {{
            if let Some(work) = $facts.work {
                work.update(|[visits, records, text]| [visits, records, text + 1]);
            }
            $read
        }};
    }
    #[cfg(not(debug_assertions))]
    macro_rules! text {
        ($facts:expr, $read:expr) => {
            $read
        };
    }
    pub(super) use text;
}

#[cfg(debug_assertions)]
impl Facts<'_> {
    fn count_record(&self) {
        if let Some(work) = self.work {
            work.update(|[visits, records, text]| [visits + 1, records + 1, text]);
        }
    }
}

impl Facts<'_> {
    pub(crate) fn read_authored_inert(&self, kernel: &Kernel) -> bool {
        self.authored_inert.unwrap_or_else(|| kernel.has_prop(PropId::Inert))
    }

    #[doc(hidden)]
    #[inline(always)]
    pub fn count_input(&self) {
        #[cfg(debug_assertions)]
        if let Some(work) = self.work {
            work.update(|[visits, records, text]| [visits + 1, records, text]);
        }
    }
}
