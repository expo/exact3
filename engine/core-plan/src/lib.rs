//! Static admission and hostless boot of a validated format-6 plan.
//! A use is one row, one instruction per referring row, or one active feature.
//! Pools count strings or bytes. A positive mapping can have a separate value
//! or ownership restriction, so a partially supported binding is never lost.
#![cfg_attr(exact_core_no_std, no_std)]
extern crate alloc;
#[doc(hidden)]
pub mod vocab;
#[cfg(exact_core_no_std)]
#[allow(unused_imports)]
use vocab::no_std_prelude::*;
mod catalog;
pub mod native_tables;
/// The suffix of the census and ledger recorded for the selected admission catalogue.
pub use catalog::CATALOGUE;
/// Whether the selected scene catalogue publishes image nodes.
pub use catalog::IMAGE_NODES;
pub mod baked;
mod code;
pub use code::closed_words;
mod computed;
pub mod paint;
mod paint_field;
pub use computed::{
    bind_border, bind_guarded_border, bind_guarded_style, bind_painted_style, bind_style,
    display_forms, flex_columns, forms, guard_calls, guarded_forms, literal_value, solvers,
    BoundStyle, Declaration, GridLink, StyleLink, StyleUnit, SCALAR_STYLES,
};
pub use exact_core::style_ir::{Direction, StyleValue};
pub use exact_core_data::{
    Capability as WorkCapability, Due, Events as WorkEvents, Failure as WorkFailure,
    Issued as IssuedCall, IssuedHttp, Target as WorkTarget, TicketState,
};
pub use exact_core_eval::{untyped, ReadSite, Trap};
mod field;
pub mod live_time;
mod panels;
pub use panels::{native_bar, tabs};
#[cfg(not(exact_core_no_std))]
mod queries;
#[cfg(not(exact_core_no_std))]
pub use queries::{
    app_source_names, app_sources, back_guards_required, dialog_commands_required, has_app_sources,
    list_seek_required, never_wakes, surface_resource_reads,
};
mod regions;
mod sites;
mod state;
pub use exact_core::layout_seam::read_border;
pub use exact_core::style_ir::named::NAMED_STYLES;
pub use sites::{button_box, needs_clips, Site};
#[cfg(not(exact_core_no_std))]
pub use state::hooks::{ActionHook, CanonicalPlanOptions};
pub use state::{
    boot_linked, boot_product, boot_selected, direct, needs_session, types_compatible, ActionError,
    Admitted, CarryReport, Session, TabGuardVerdict, TerminalCarry, WindowFeedback, MAX_CLOCK,
};
pub use vocab::Column as StyleColumn;

/// Shared plan reference: `Arc<Plan>` on `std` targets (supporting `ExactApp` multi-window
/// sharing per `LLP 1212.000` D1), `Rc<Plan>` on `no_std` targets.
#[cfg(not(exact_core_no_std))]
pub type PlanRef = alloc::sync::Arc<Plan>;
#[cfg(exact_core_no_std)]
pub type PlanRef = alloc::rc::Rc<Plan>;

/// The plan a session holds for as long as it lives, shared by reference count with the
/// engine and the sites built on it. A caller that hands its plan over, or shares it, is
/// not copied; a caller that only lends its plan keeps it, and the session holds a copy.
pub trait IntoPlan {
    fn into_plan(self) -> PlanRef;
}
impl IntoPlan for PlanRef {
    fn into_plan(self) -> PlanRef {
        self
    }
}
impl IntoPlan for &PlanRef {
    fn into_plan(self) -> PlanRef {
        self.clone()
    }
}
#[cfg(not(exact_core_no_std))]
impl IntoPlan for alloc::rc::Rc<Plan> {
    fn into_plan(self) -> PlanRef {
        alloc::sync::Arc::new((*self).clone())
    }
}
#[cfg(not(exact_core_no_std))]
impl IntoPlan for &alloc::rc::Rc<Plan> {
    fn into_plan(self) -> PlanRef {
        alloc::sync::Arc::new((**self).clone())
    }
}
impl IntoPlan for Plan {
    fn into_plan(self) -> PlanRef {
        PlanRef::new(self)
    }
}
impl IntoPlan for &Plan {
    fn into_plan(self) -> PlanRef {
        PlanRef::new(self.clone())
    }
}
/// The source book and optional current-time scheduler named by a generated product.
#[derive(Clone, Copy)]
pub struct SourceLinks {
    viewport: Option<exact_core_data::viewport::Project>,
    terminal_surface: Option<exact_core_data::terminal_surface::Project>,
    host_facts: Option<exact_core_data::host_facts::Project>,
    accounts: bool,
    members: bool,
    lower: exact_core_data::DataLink,
    sends: bool,
    calls: bool,
    schedule: bool,
}

impl SourceLinks {
    /// Select synchronous projection in the destination's field order.
    pub const fn with_viewport(&self) -> Self {
        Self {
            viewport: Some(exact_core_data::viewport::project),
            ..*self
        }
    }

    /// Select synchronous `exactSurface("terminal")` host surface projection
    /// (LLP 1211 D6; linked only by terminal hosts).
    pub const fn with_terminal_surface(&self) -> Self {
        Self {
            terminal_surface: Some(exact_core_data::terminal_surface::project),
            ..*self
        }
    }

    /// Select synchronous host-owned fact resources (`exactTime`, `exactDelivery`,
    /// `exactActivities`, `exactSurface`) and activity mutations.
    pub const fn with_host_facts(&self) -> Self {
        Self {
            host_facts: Some(exact_core_data::host_facts::project),
            ..*self
        }
    }

    /// Select account partition sources (`exactAccount`, `exactSignIn`, `exactSignOut`)
    /// and sealed credential header handles.
    pub const fn with_accounts(&self) -> Self {
        Self {
            accounts: true,
            ..*self
        }
    }

    /// Select member reconciliation only for a product that declares a family.
    pub const fn with_members(&self) -> Self {
        Self {
            members: true,
            lower: match (self.sends, self.calls) {
                (false, _) => exact_core_data::MEMBER_READS,
                (true, true) => exact_core_data::MEMBER_SOURCES,
                (true, false) => exact_core_data::MEMBER_HTTP_SENDS,
            },
            ..*self
        }
    }
    pub const fn has_schedule(&self) -> bool {
        self.schedule
    }
}

pub const READS: &SourceLinks = &SourceLinks {
    viewport: None,
    terminal_surface: None,
    host_facts: None,
    accounts: false,
    members: false,
    lower: exact_core_data::READS,
    sends: false,
    calls: false,
    schedule: false,
};
pub const CALL_SENDS: &SourceLinks = &SourceLinks {
    viewport: None,
    terminal_surface: None,
    host_facts: None,
    accounts: false,
    members: false,
    lower: exact_core_data::SOURCES,
    sends: true,
    calls: true,
    schedule: false,
};
pub const HTTP_SENDS: &SourceLinks = &SourceLinks {
    viewport: None,
    terminal_surface: None,
    host_facts: None,
    accounts: false,
    members: false,
    lower: exact_core_data::HTTP_SENDS,
    sends: true,
    calls: false,
    schedule: false,
};
pub const SOURCES: &SourceLinks = &SourceLinks {
    schedule: true,
    ..*CALL_SENDS
};
pub const SCHEDULED_HTTP_SENDS: &SourceLinks = &SourceLinks {
    schedule: true,
    ..*HTTP_SENDS
};

/// Capabilities of generated entries that share the same selection bits.
#[derive(Clone, Copy)]
pub struct Product {
    pub flex: bool,
    pub grid: bool,
    pub buttons: bool,
    pub bound_edges: &'static [u16],
}

#[derive(Clone, Copy)]
pub struct Links {
    pub product: Option<&'static Product>,
    /// The host may name a metric column distinct from its typography column.
    pub style_column: Option<StyleColumn>,
    /// The plan sets a property whose words select layout, publication or secure input, has a
    /// list, a region at a delivered list's places ([`delivers`]) or a row of the admission
    /// table with no unit, has a guard that calls, sets a native bar, or declares a tab: the
    /// bits [`PROPERTY_WORDS`], [`LISTS`], [`WINDOWS`], [`DELIVERED`], [`UNREAD_ROWS`], [`GUARD_CALLS`],
    /// [`NATIVE_BAR`] and [`TABS`].
    pub property_mask: u32,
    pub body: BodyLink,
    /// The opcode names admission accepts: the evaluator's own table where admission is
    /// dynamic. A product passes every name and links no table: its bodies are selected
    /// from its own plan's instructions, and an instruction of another plan is in a body
    /// its links do not hold, which is refused whole.
    pub opcodes: fn(&str) -> bool,
    /// The session's layout driver over the solvers of LLP 1186: present exactly when the
    /// plan has a node or a region, and built from the solvers the plan's boxes use.
    pub layout: Option<exact_core::layout_seam::LayoutDriverFactory>,
    /// Present exactly when the plan needs a session.
    pub run: Option<RunLink>,
    pub styles: Option<&'static StyleUnit>,
    /// Present exactly when the plan has a router.
    pub routes: Option<RouteLinks>,
    /// Present exactly when the plan has a keyed region.
    pub regions: Option<RegionLinks>,
    /// Present exactly when the plan has a scroll view or an overflow declaration.
    pub clips: Option<ClipUnit>,
    /// Present for a resource, declared fetch, or action that sends.
    pub data: Option<&'static SourceLinks>,
    pub fetches: Option<exact_core_data::FetchLink>,
    /// Present exactly when the plan has a theme.
    pub theme: Option<ThemeLink>,
    /// Present exactly when a node carries a property as a column.
    pub columns: Option<&'static ColumnLink>,
    pub native: Option<&'static native_tables::NativeTables>,
}
mod columns;
/// A repeated row's or an arm's field, published on its node.
pub type Repeated<'a> = dyn Fn(
        exact_core::scene_delta::Field,
        &mut exact_core::Turn<'_>,
        exact_core::SlotId,
        Option<&exact_plan::Value>,
    ) -> Result<(), exact_core::CoreFault>
    + 'a;
use columns::rule_of;
pub use columns::{carried_kind, needs_columns, ColumnLink, COLUMNS};
pub use exact_core_data::host_facts;
pub use exact_core_data::terminal_surface;
/// A theme's fixed colour entry by name; a product whose plan has no theme names none.
#[derive(Clone, Copy)]
pub struct ThemeLink {
    pub colour: for<'p> fn(&'p Plan, &str) -> Option<&'p str>,
    pub rows: fn(&Plan, &mut [exact_core::keyed::tree::Node<exact_plan::Value>]),
    pub themed: fn(&Plan, exact_core::scene_delta::Field, exact_plan::Value) -> exact_plan::Value,
    pub contextual: bool,
}
pub const THEME: ThemeLink = ThemeLink {
    colour: theme::colour,
    rows: theme::rows,
    themed: theme::themed,
    contextual: false,
};
pub use theme::FULL_THEME;
mod theme;
pub fn needs_layout(p: &Plan) -> bool {
    !p.nodes.is_empty() || !p.regions.is_empty()
}
pub type LaunchRoute =
    fn(&Plan, &str) -> Result<(exact_core_eval::routes::Routes, exact_plan::Value), String>;
/// The router's launch and its check of a written router value; a product without a
/// router names neither.
#[derive(Clone, Copy)]
pub struct RouteLinks {
    pub launch: LaunchRoute,
    /// Whether a turn may commit this router value.
    pub router: RouterCheck,
    /// An engine's check of the same value by its location table. It stands beside the
    /// product's and replaces nothing: a turn commits a router both admit.
    pub location: Option<RouterCheck>,
}
pub type RouterCheck = fn(&Plan, &exact_core_eval::routes::Routes, &exact_plan::Value) -> bool;
pub const ROUTES: RouteLinks = RouteLinks {
    launch: exact_core_eval::routes::Routes::from_launch,
    router: |_, routes, value| routes.router(value).is_some(),
    location: None,
};
/// Secondary-window launcher booting solely at the target route without ancestor or
/// sibling tab history (`LLP 1212.003` D1).
pub const LAUNCH_ROOTED: LaunchRoute = exact_core_eval::routes::Routes::from_launch_rooted;
impl RouteLinks {
    fn admits(
        &self,
        plan: &Plan,
        routes: &exact_core_eval::routes::Routes,
        value: &exact_plan::Value,
    ) -> bool {
        (self.router)(plan, routes, value)
            && self.location.is_none_or(|check| check(plan, routes, value))
    }
}
/// The scroll view's clip lowering: the kernel's overflow names and its rule for two
/// axes. A product whose plan has neither a scroll view nor an overflow names none.
#[derive(Clone, Copy)]
pub struct ClipUnit {
    pub axes: fn(&Plan, &exact_plan::NodesRow) -> [bool; 2],
}
pub const CLIPS: ClipUnit = ClipUnit {
    axes: sites::clip_axes,
};
pub type BodyLink = fn(&[u8]) -> Result<Vec<exact_core_eval::Step>, String>;
/// The evaluator entry; a product whose plan needs no session names none.
pub type RunLink = fn(
    &[exact_core_eval::Step],
    &Plan,
    &mut dyn exact_core_eval::Scope,
) -> Result<exact_plan::Value, exact_core_eval::Trap>;
pub type RegionShape =
    fn(&Plan, Option<&'static StyleUnit>, Option<&'static ColumnLink>) -> Result<(), &'static str>;
pub use regions::RegionLinks;
/// The entries that keep a keyed region's rows one occurrence at a time.
#[derive(Clone, Copy)]
pub struct KeptLinks {
    pub(crate) fns: state::rows::Fns,
    /// The root's keyed region, when it is the root's only content.
    pub rows: fn(&dyn core::any::Any) -> Option<u32>,
    pub occurrences: RegionOccurrences,
    pub occurrence: RegionOccurrence,
}
pub type RegionOccurrences =
    fn(
        &dyn core::any::Any,
        &Plan,
        u32,
        &mut dyn exact_core_eval::Scope,
        &dyn exact_core_regions::template::Kept,
    ) -> Result<exact_core_regions::template::Occurrences, exact_core_eval::Trap>;
pub type RegionOccurrence =
    fn(
        &dyn core::any::Any,
        &Plan,
        u32,
        &str,
        &exact_core::keyed::instances::Context<exact_plan::Value>,
        &mut dyn exact_core_eval::Scope,
        &exact_core::keyed::instances::Instances<exact_plan::Value>,
        &exact_core::keyed::instances::LocalWrites<exact_plan::Value>,
        &mut exact_core::keyed::instances::Instances<exact_plan::Value>,
        &exact_core_regions::template::Keyed,
        usize,
        &mut exact_core_regions::template::Hook<'_>,
    ) -> Result<exact_core_regions::template::Rendered, exact_core_eval::Trap>;
fn forest(
    program: &dyn core::any::Any,
) -> Result<&exact_core_regions::template::Forest, exact_core_eval::Trap> {
    program
        .downcast_ref()
        .ok_or(exact_core_eval::Trap::Malformed { pc: 0 })
}
pub type RegionRender = fn(
    &dyn core::any::Any,
    &Plan,
    &mut dyn exact_core_eval::Scope,
    &exact_core::keyed::instances::Instances<exact_plan::Value>,
    &exact_core::keyed::instances::LocalWrites<exact_plan::Value>,
    &mut exact_core_regions::template::Hook<'_>,
) -> Result<
    (
        Vec<exact_core::keyed::tree::Node<exact_plan::Value>>,
        exact_core::keyed::instances::Instances<exact_plan::Value>,
    ),
    exact_core_eval::Trap,
>;
/// A row's field as its cache holds it is the field rendered again: equal as an operator
/// compares the two, or the same bits, since the cache holds a NaN as the wire does, as the
/// one NaN, which no operator finds equal to itself.
pub(crate) fn held(a: &exact_plan::Value, b: &exact_plan::Value) -> bool {
    a == b || exact_core_eval::equivalent(a, b)
}
pub const REGIONS: RegionLinks = RegionLinks {
    attach: exact_core::keyed::tree::attach,
    reconcile: |turn, parent, rows, old, live, publish| {
        exact_core::keyed::tree::reconcile(
            turn,
            parent,
            rows,
            old,
            live,
            exact_plan::Value::text,
            held,
            publish,
        )
    },
    shape: regions::check::<false, { UNREAD_ROWS | GUARD_CALLS }>,
    interval: exact_core_regions::template::interval,
    lower: regions::lower::<{ UNREAD_ROWS | GUARD_CALLS }>,
    render: |program, p, scope, live, locals, hook| {
        let forest: &exact_core_regions::template::Forest = program
            .downcast_ref()
            .ok_or(exact_core_eval::Trap::Malformed { pc: 0 })?;
        forest.render(p, scope, live, locals, hook)
    },
    kept: None,
};
/// The region link with kept rows, for a plan with a keyed region.
pub const KEYED_REGIONS: RegionLinks = RegionLinks {
    kept: Some(KeptLinks {
        fns: state::rows::FNS,
        rows: |program| forest(program).ok()?.rows_region(),
        occurrences: |program, p, region, scope, kept| {
            forest(program)?.occurrences(region, p, scope, kept)
        },
        occurrence: |program,
                     p,
                     region,
                     path,
                     context,
                     scope,
                     previous,
                     writes,
                     live,
                     keyed,
                     index,
                     hook| {
            forest(program)?.occurrence(
                region, path, context, p, scope, previous, writes, live, keyed, index, hook,
            )
        },
    }),
    ..REGIONS
};
/// [`REGIONS`] for a plan that declares the rows with no unit `ROWS` names and no other
/// ([`unread_rows`]): an arm that holds one is shaped, and publishes nothing of it.
/// [`REGIONS`] itself, [`KEYED_REGIONS`] and [`TAB_REGIONS`] shape an arm with any row of
/// the table; the product generator names these, with the rows of its plan.
pub const fn regions_with<const ROWS: u32>() -> RegionLinks {
    REGIONS.with_rows::<ROWS>()
}
/// [`KEYED_REGIONS`] for a plan that declares the rows with no unit `ROWS` names.
pub const fn keyed_regions_with<const ROWS: u32>() -> RegionLinks {
    KEYED_REGIONS.with_rows::<ROWS>()
}

/// Bits of the generated product's entry, shared by admission, mount and settlement.
pub const CARRIED: u32 = 1;
pub const SCHEDULED: u32 = 2;
pub const STATEFUL: u32 = 4;

pub const STYLED: u32 = 8;
pub const BOUND_STYLE: u32 = 16;
pub const MOUNTED_STYLE: u32 = 32;
pub const BORDERS: u32 = 64;
pub const PROPERTY_WORDS: u32 = 128;
pub const LISTS: u32 = 256;
/// A list whose plan declares a virtual window.
pub const WINDOWS: u32 = 1 << 16;
/// A product whose scene catalogue carries image nodes and sources.
pub const IMAGES: u32 = 1 << 17;
/// A product whose plan declares interval timers.
pub const TIMERS: u32 = 1 << 18;
/// The bits of the admission table's rows with no unit, one a row. A product's links hold
/// the bit of each row its plan declares ([`unread_rows`]), and the dynamic loader's hold
/// them all; an entry compiled without a row's bit holds nothing of the row.
pub const UNREAD_ROWS: u32 = support::UNREAD_ROWS;
/// The bit of the admission table's `guards` block: a guard that chooses between a style's
/// two closed values may make the calls the block names. A product's links hold it where
/// its plan has such a guard ([`guard_calls`]), and the dynamic loader's hold it; an entry
/// compiled without it refuses the guard and holds nothing that reads one.
pub const GUARD_CALLS: u32 = 1 << 15;
/// The bit of a plan that sets a navigation key, bar mode or bar scroller, from which a
/// native host draws a bar. An entry compiled without it never asks what a bar covers.
pub const NATIVE_BAR: u32 = 1 << 14;
/// The bit of a plan that declares a tab among its routes. An entry compiled without it reads
/// no route declaration to learn which entries its scrollers are under.
pub const TABS: u32 = 1 << 13;
/// The plan needs subtree stacking ranks in the scene.
pub const PAINT_ORDER: u32 = 1 << 12;
const _: () = assert!(
    (UNREAD_ROWS | GUARD_CALLS | NATIVE_BAR | TABS | PAINT_ORDER | WINDOWS | IMAGES | TIMERS)
        & (CARRIED
            | SCHEDULED
            | STATEFUL
            | STYLED
            | BOUND_STYLE
            | MOUNTED_STYLE
            | BORDERS
            | PROPERTY_WORDS
            | LISTS)
        == 0
        && (UNREAD_ROWS | DELIVERED)
            & (GUARD_CALLS | NATIVE_BAR | TABS | PAINT_ORDER | WINDOWS | IMAGES | TIMERS)
            == 0
);

fn word_property(b: &exact_plan::BindingsRow) -> bool {
    use crate::vocab::PropId;
    b.kind == BindingKind::Prop
        && (b.id == PropId::AccessibilityRole as u16
            || b.id == PropId::SemanticTag as u16
            || b.id == PropId::Type as u16
            || cfg!(exact_native) && b.id == PropId::NavigationBar as u16)
}
pub fn needs_property_words(p: &Plan) -> bool {
    p.bindings.iter().any(|b| word_property(&b))
}

impl Links {
    pub const fn selection(&self) -> u32 {
        (match self.styles {
            None => 0,
            Some(s) => {
                STYLED
                    | (if s.bind.is_some() || matches!(s.paint, Some(p) if p.bind.is_some()) {
                        BOUND_STYLE
                    } else {
                        0
                    })
                    | (if s.baked.is_some() || s.paint.is_some() {
                        MOUNTED_STYLE
                    } else {
                        0
                    })
                    | (if s.borders.is_some() { BORDERS } else { 0 })
            }
        }) | (if self.run.is_some() { STATEFUL } else { 0 })
            | (if self.columns.is_some() { CARRIED } else { 0 })
            | (self.property_mask
                & (PROPERTY_WORDS
                    | LISTS
                    | WINDOWS
                    | IMAGES
                    | TIMERS
                    | UNREAD_ROWS
                    | DELIVERED
                    | GUARD_CALLS
                    | NATIVE_BAR
                    | PAINT_ORDER
                    | TABS))
            | (if matches!(self.data, Some(d) if d.schedule) {
                SCHEDULED
            } else {
                0
            })
    }

    #[inline]
    fn selected_columns<const SELECT: u32>(&self) -> Option<&'static ColumnLink> {
        if SELECT & CARRIED != 0 {
            self.columns
        } else {
            None
        }
    }
    pub const fn in_column(self, column: StyleColumn) -> Self {
        Self {
            style_column: Some(column),
            ..self
        }
    }

    fn lookup<const SELECT: u32>(self) -> impl Fn(&str) -> Option<Lower> {
        move |key| {
            support::lookup(key)
                .or_else(|| {
                    (self.style_column == Some(StyleColumn::Terminal))
                        .then(|| terminal::lookup(key))
                        .flatten()
                })
                .or_else(|| {
                    if SELECT & LISTS != 0 && self.property_mask & LISTS != 0 {
                        lists::lookup(key)
                    } else {
                        None
                    }
                })
                .or_else(|| theme::lookup_extra::<SELECT>(self, key))
                // A row with no unit is in the table of the links that select it.
                .or_else(|| {
                    support::unread_key::<SELECT>(self.property_mask, key)
                        .then_some(Lower::Metadata)
                })
        }
    }

    pub fn admit(self, p: &Plan) -> Result<Admission, String> {
        inspect(
            p,
            self.lookup::<{ u32::MAX }>(),
            &mut code::Scan::default(),
            self,
        )
    }

    /// Admission as a product with this source selection inspects it.
    pub fn admit_selected<const DATA: bool>(self, p: &Plan) -> Result<Admission, String> {
        self.admit_linked::<DATA, { u32::MAX }>(p)
    }

    pub fn admit_linked<const DATA: bool, const SELECT: u32>(
        self,
        p: &Plan,
    ) -> Result<Admission, String> {
        inspect_selected::<DATA, SELECT>(
            p,
            self.lookup::<SELECT>(),
            &mut code::Scan::default(),
            self,
        )
    }

    /// Check that a standalone bytecode unit (such as a collection write-site argument)
    /// uses only opcodes and stdlib entries admitted by these links.
    pub fn check_code(self, p: &Plan, code: exact_plan::Code) -> Result<(), String> {
        let mut admission = Admission::default();
        let lookup = self.lookup::<{ u32::MAX }>();
        code::Scan::default().walk(p.code(code), |i| {
            let name = alloc::format!("{:?}", i.op);
            if !(self.opcodes)(&name) {
                *admission
                    .missing
                    .entry(alloc::format!("opcode.{name}"))
                    .or_default() += 1;
            }
            if let Some(f) = i.function {
                let key = alloc::format!("stdlib.{}", f.name());
                if lookup(&key).is_none() {
                    *admission.missing.entry(key).or_default() += 1;
                }
            }
        });
        admission.require_supported()
    }
}
pub mod lists;
mod rows;
mod support;
mod tags;
mod terminal;
mod translate;
use rows::{Rows, Sources};
pub use translate::mount_order;

use exact_core::layout_seam::Constraints;
use exact_plan::{BindingKind, Opcode, Plan, SlotsId};
use support::Lower;

pub use exact_core::vm::{Admission, Counts};

/// The unsupported keys, with the repair for a product's list selection.
pub fn require_supported<const SELECT: u32>(admission: &Admission) -> Result<(), String> {
    admission.require_supported().map_err(|mut reason| {
        let gaps = &admission.missing;
        if SELECT & LISTS == 0 && gaps.contains_key("node.List") {
            reason.push_str(". Regenerate the product links with the list entry");
        }
        if SELECT & LISTS != 0 {
            lists::repair(&admission.missing, &mut reason);
        }
        reason
    })
}

pub use style_selection::{
    grid_literal, grid_literals, measures_typography, needs_paint_order, style_operand,
    unread_rows, unread_style,
};
pub use translate::{linked_literal, names_text_style};
mod style_selection;
use style_selection::{binding_name, ordinal};
pub(crate) use terminal::style as terminal_style;

fn inspect(
    p: &Plan,
    lookup: impl Fn(&str) -> Option<Lower>,
    scan: &mut code::Scan,
    links: Links,
) -> Result<Admission, String> {
    inspect_selected::<true, { u32::MAX }>(p, lookup, scan, links)
}

fn inspect_selected<const DATA: bool, const SELECT: u32>(
    p: &Plan,
    lookup: impl Fn(&str) -> Option<Lower>,
    scan: &mut code::Scan,
    links: Links,
) -> Result<Admission, String> {
    #[cfg(exact_native)]
    let native_tables = links.native.map_or(0, |unit| unit.mask());
    let (shape, styles, clips) = (
        links.selected_regions::<SELECT>(p).map(|r| r.shape),
        links.styles,
        links.clips,
    );
    p.validate()
        .map_err(|e| format!("invalid format-6 plan: {e}"))?;
    if p.kernel_schema_digest != catalog::KERNEL_DIGEST {
        return Err("kernel schema digest differs; recompile the plan".into());
    }
    let mut a = Admission::default();
    let sources = DATA.then(|| Sources::new(p));
    let viewport = links.data.and_then(|data| data.viewport);
    let terminal_surface = links.data.and_then(|data| data.terminal_surface);
    let host_facts = links.data.and_then(|data| data.host_facts);
    let mut rows = Rows {
        admission: &mut a,
        lookup: &lookup,
        opcodes: links.opcodes,
        work: DATA,
        viewport: DATA && viewport.is_some(),
        terminal_surface: DATA && terminal_surface.is_some(),
        host_facts: DATA && host_facts.is_some(),
        accounts: DATA && links.data.is_some_and(|d| d.accounts),
        routed: p.router.is_some(),
    };
    let mut mapped = |key: String, n| rows.count(key, n);
    if (!DATA || links.data.is_none()) && needs_data(p) {
        mapped("resources.unlinked".into(), 1);
    }
    if DATA {
        if links.fetches.is_none() && !p.fetches.is_empty() {
            mapped("fetches.unlinked".into(), 1);
        }
        for row in &p.fetches {
            let params = p.sources.get(row.source.0 as usize).map(|s| s.params.len);
            if params != Some(row.params.len) {
                mapped("fetches.signature".into(), 1);
            }
        }
        // A reply settles its destination's type: a resource declared unlike its
        // source, or a type too deep or too large for its stand-in, is refused here.
        for r in &p.resources {
            let signature = p.sources.iter().find(|s| s.name == r.source);
            if r.each.len != 0 && !links.data.is_some_and(|link| link.members) {
                mapped("resources.members-unlinked".into(), 1);
            }
            // A member settles the element type. The aggregate itself asks nothing.
            let answer = if r.each.len == 0 {
                Some(r.ty)
            } else {
                p.type_(r.ty).elem
            };
            let sampled_viewport = viewport.is_some() && p.str(r.source) == "exactViewport";
            let sampled_surface = terminal_surface.is_some() && p.str(r.source) == "exactSurface";
            let sampled_host = !sampled_surface
                && host_facts.is_some()
                && exact_core_data::host_facts::is_host_resource(p.str(r.source));
            let sampled = sampled_viewport || sampled_surface || sampled_host;
            if sampled_viewport
                && (r.args.len != 0
                    || r.each.len != 0
                    || viewport
                        .and_then(|project| project(p, r.ty, [0.; 2]))
                        .is_none())
            {
                mapped("resources.viewport-fields".into(), 1);
            }
            if sampled_surface && !terminal::surface_fields_ok(p, r, terminal_surface) {
                mapped("resources.terminal-surface-fields".into(), 1);
            }
            if sampled_host
                && host_facts
                    .and_then(|project| {
                        project(p, r, &exact_core_data::host_facts::HostFacts::default())
                    })
                    .is_none()
            {
                mapped("resources.host-fact-fields".into(), 1);
            }
            if signature.is_some_and(|s| {
                (!sampled && !answer.is_some_and(|a| exact_core_data::same_type(p, s.ty, a)))
                    || s.params.len != r.args.len
            }) {
                mapped("resources.signature".into(), 1);
            }
            if !exact_core_data::stand_in_fits(p, r.ty) {
                mapped("resources.stand-in".into(), 1);
            }
        }
        for m in &p.mutations {
            if !exact_core_data::stand_in_fits(p, m.ty) {
                mapped("resources.stand-in".into(), 1);
            }
        }
    }
    for (key, n) in catalog::section_counts(p) {
        if n != 0 && !theme::skips_table(links, key) {
            mapped(key.into(), n);
        }
    }
    // An entry that varies by app tuple, overrides a role or names a value the core
    // reads as no literal changes what every node shows; only fixed literals translate.
    if let (false, Some(theme)) = (p.theme.is_empty(), links.theme) {
        if !theme.contextual {
            let contextual = |r: &exact_plan::ThemeRow| {
                r.slices.len != 0
                    || !p.str(r.role).is_empty()
                    || (theme.colour)(p, p.str(r.name)).is_none()
            };
            if !p.axes.is_empty() || p.theme.iter().any(contextual) {
                mapped("theme.contextual".into(), 1);
            }
        }
    } else if !p.theme.is_empty() {
        mapped("theme.unlinked".into(), 1);
    }
    catalog::header(p, &mut |key| {
        if !(theme::contextual(links) && key.starts_with("sequences.")) {
            mapped(key.into(), 1);
        }
    });
    catalog::features(p, &mut |prefix, value| {
        if !(theme::contextual(links) && prefix.starts_with("sequences.")) {
            mapped(catalog::qualified(prefix, value), 1);
        }
    });
    let mutation_slots: alloc::collections::BTreeSet<_> = if DATA {
        p.mutations.iter().map(|m| m.slot).collect()
    } else {
        Default::default()
    };
    p.each_code(&mut |body| {
        scan.walk(p.code(body), |i| {
            mapped(format!("opcode.{:?}", i.op), 1);
            if let Some(f) = i.function {
                mapped(format!("stdlib.{}", f.name()), 1);
            }
            if i.op == exact_plan::Opcode::Command {
                mapped(format!("command.{}", p.str(i.string.unwrap())), 1);
            }
            if DATA
                && i.op == Opcode::StoreSlot
                && mutation_slots.contains(&SlotsId(i.operand as u32))
            {
                mapped("mutations.assigned".into(), 1);
            }
            if i.op == exact_plan::Opcode::Send {
                let (true, Some(sources)) = (DATA, sources.as_ref()) else {
                    mapped("resources.unlinked".into(), 1);
                    return;
                };
                if i.operand >= 1 << 24 || i.string.unwrap().0 >= 1 << 24 {
                    mapped("send.operand-range".into(), 1);
                }
                let kind = sources.kind(p.str(i.string.unwrap()));
                let mutation = p.mutations.get(i.operand as usize);
                if matches!(kind, "sources" | "fetches") {
                    let signature = p.sources.iter().find(|s| Some(s.name) == i.string);
                    if signature.is_none_or(|s| {
                        u64::from(s.params.len) != i.third || mutation.is_none_or(|m| m.ty != s.ty)
                    }) {
                        mapped("send.signature".into(), 1);
                    }
                }
                let scheduled = mutation
                    .is_some_and(|m| m.then.is_some() || m.mode == exact_plan::MutationMode::Queue);
                if scheduled {
                    mapped("send.scheduled".into(), 1);
                }
                if links.data.is_none_or(|d| !d.sends) {
                    mapped("send.unlinked".into(), 1);
                } else if kind == "sources" && links.data.is_some_and(|d| !d.calls) {
                    mapped("send.call-unlinked".into(), 1);
                } else if scheduled
                    && (SELECT & SCHEDULED == 0 || links.data.is_some_and(|d| !d.schedule))
                {
                    mapped("send.schedule-unlinked".into(), 1);
                }
                for prefix in ["send", "completion"] {
                    mapped(format!("{prefix}.{kind}"), 1);
                }
            }
        });
    });
    if p.surface == "terminal" {
        if links.style_column != Some(StyleColumn::Terminal) {
            mapped("surface.non-gui".into(), 1);
        }
    } else if !matches!(p.surface.as_str(), "" | "gui") {
        mapped("surface.non-gui".into(), 1);
    }
    // The eight required generic stacks have no effect without a font binding.
    if !theme::contextual(links) {
        let generic = exact_plan::StackMemberKind::ALL.len() - 1;
        mapped(
            "stacks.custom".into(),
            p.stacks
                .iter()
                .enumerate()
                .filter(|(i, r)| *i >= generic || r.members.len != 1)
                .count(),
        );
        mapped(
            "stack_members.custom".into(),
            p.stack_members.len().saturating_sub(generic),
        );
    }
    if let (true, Some(sources)) = (DATA, sources.as_ref()) {
        for r in &p.resources {
            let kind = sources.kind(p.str(r.source));
            mapped(format!("resource.{kind}"), 1);
            mapped(format!("completion.{kind}"), 1);
            if p.str(p.type_(r.ty).name) == "Entry" {
                mapped("resources.entry".into(), 1);
            }
        }
    }
    if !p.timers.is_empty() && (SELECT & TIMERS == 0 || links.property_mask & TIMERS == 0) {
        mapped("timers.unlinked".into(), p.timers.len());
    }
    for timer in &p.timers {
        let kind = if timer.frame {
            "timers.frame"
        } else if timer.change {
            "timers.change"
        } else {
            "timers.interval_ms"
        };
        mapped(format!("completion.{kind}"), 1);
    }
    mapped("completion.module_events".into(), p.module_events.len());
    if !theme::contextual(links) {
        let ended = p.sequences.iter().filter(|r| r.ended.is_some()).count();
        mapped("completion.sequences.ended".into(), ended);
    }
    if let Some(router) = p.router {
        if links.routes.is_none() {
            mapped("routes.unlinked".into(), 1);
        }
        let writes = p.writes.iter().filter(|r| r.slot == router).count();
        mapped("routes.navigation-effect".into(), writes);
    }
    for r in &p.routes {
        if p.str(r.pattern) == "/" {
            mapped("routes.pattern.root".into(), 1);
        }
        for segment in p.str(r.pattern).split('/').filter(|s| !s.is_empty()) {
            mapped(
                if segment.starts_with(':') {
                    "routes.pattern.parameter"
                } else {
                    "routes.pattern.literal"
                }
                .into(),
                1,
            );
        }
    }
    let nodes = p.nodes.len();
    let limit = exact_core::vm::VmBudget::default().mount_limit();
    mapped("nodes.empty-revision".into(), usize::from(nodes == 0));
    mapped("nodes.boot-budget".into(), nodes.saturating_sub(limit));
    for row in &p.derives {
        let alias = state::direct(p.code(row.body), Opcode::LoadSlot).map(SlotsId);
        if row.unsettled && row.owner.is_none() {
            scan.walk(p.code(row.body), |i| {
                if matches!(
                    i.op,
                    Opcode::LoadItem | Opcode::LoadIndex | Opcode::LoadBound
                ) {
                    mapped("derives.computed-or-scoped".into(), 1);
                }
            });
        } else if let Some(slot) = alias.filter(|_| !row.unsettled) {
            if p.slot(slot).ty != row.ty {
                mapped("derives.alias-type".into(), 1);
            }
        }
    }
    if code::derive_order::<DATA>(p, false).is_err() {
        mapped("derives.cycle".into(), 1);
    }
    if !p.regions.is_empty() {
        if links.regions.is_some_and(|r| r.kept.is_none())
            && p.regions
                .iter()
                .any(|r| r.kind == exact_plan::RegionKind::Each)
        {
            mapped("regions.kept-unlinked".into(), 1);
        }
        if let Err(reason) = shape
            .ok_or("regions.unlinked")
            .and_then(|check| check(p, styles, links.selected_columns::<SELECT>()))
        {
            mapped(reason.into(), 1);
        }
    }
    let mut bindings = Vec::with_capacity(p.bindings.len());
    let mut need_typography = styles.and_then(|unit| unit.typography).is_none();
    let mut need_stacking = SELECT & links.property_mask & PAINT_ORDER == 0;
    let (mut missing_typography, mut missing_stacking) = (false, false);
    #[cfg(exact_native)]
    let mut native_required = 0;
    for b in p.bindings.iter() {
        if need_typography && style_selection::typography_style(&b) {
            missing_typography = true;
            need_typography = false;
        }
        if need_stacking && style_selection::stacking_style(&b) {
            missing_stacking = true;
            need_stacking = false;
        }
        #[cfg(exact_native)]
        {
            native_required |= native_tables::binding(&b);
        }
        let key = binding_name(&b);
        mapped(key.clone(), 1);
        if b.kind == BindingKind::Style && !b.written {
            mapped("style-binding.implied".into(), 1);
        }
        let rule = lookup(&key).or_else(|| columns::column(&b, links.selected_columns::<SELECT>()));
        let style = rule.and_then(Lower::style);
        // A style row nothing lowers asks no style link of its product.
        let unread = matches!(rule, Some(Lower::Metadata));
        let lowered = b.kind == BindingKind::Style && !unread;
        let unlinked = if SELECT & STYLED == 0 && (lowered || style.is_some()) {
            Some("style.unlinked")
        } else if SELECT & BORDERS == 0 && style.is_some_and(|p| p.border_style_side().is_some()) {
            Some("style.border-unlinked")
        } else if SELECT & PROPERTY_WORDS == 0 && word_property(&b) {
            Some("property-words.unlinked")
        } else {
            None
        };
        if let Some(reason) = unlinked {
            mapped(reason.into(), 1);
            bindings.push((key, rule, None, false));
            continue;
        }
        let mut constant = None;
        let mut computed_style = false;
        if let Some(rule) = rule {
            match scan.literal(p.code(b.expr)) {
                Ok(value) => {
                    constant = translate::binding::<SELECT>(p, &b, rule, value, links);
                    let word = match value {
                        code::Value::Str(id) => Some(p.str(id)),
                        _ => None,
                    };
                    use exact_core::style_ir::StyleValue::NamedFont;
                    use translate::Binding::Linked;
                    if matches!(rule, Lower::Style(exact_core::style_ir::StylePropId::COLOR))
                        && links.theme.is_none()
                        && word.is_some_and(|s| p.theme.iter().any(|t| p.str(t.name) == s))
                    {
                        // The token takes its colour from the missing theme.
                    } else if styles.and_then(|s| s.named).is_none()
                        && (matches!(constant, Some(Linked(_, NamedFont(_))))
                            || constant.is_none()
                                && matches!(
                                    rule,
                                    Lower::Style(exact_core::style_ir::StylePropId::FONT_SIZE)
                                )
                                && word.is_some_and(|s| s.trim_start().starts_with('-')))
                    {
                        // A literal that names a text style has no value without the
                        // names' link: every name and alias begins `-`, as no other
                        // font size a literal gives does.
                        mapped("style.named-unlinked".into(), 1);
                    } else if SELECT & STYLED != 0
                        && links.product.is_some()
                        && !b.written
                        && constant.is_none()
                        && matches!(rule, Lower::Style(_))
                        && word.is_some_and(|name| name.starts_with("-exact-"))
                    {
                        mapped("style.metric-unlinked".into(), 1);
                    } else if matches!(rule, Lower::Style(_))
                        && ((matches!(constant, Some(translate::Binding::Linked(..)))
                            || links.product.is_some() && constant.is_none())
                            && styles.and_then(|s| s.baked).is_none()
                            || SELECT & MOUNTED_STYLE == 0
                                && !matches!(constant, Some(translate::Binding::Style(..))))
                    {
                        mapped("style-literal.unlinked".into(), 1);
                    } else if (matches!(rule, Lower::Paint(_))
                        && !matches!(constant, Some(translate::Binding::NoLayout))
                        || matches!(rule, Lower::PlaceholderColour))
                        && (SELECT & MOUNTED_STYLE == 0 || styles.and_then(|s| s.paint).is_none())
                    {
                        mapped("paint.unlinked".into(), 1);
                    } else if constant.is_none() {
                        if theme::contextual(links)
                            && matches!(rule, Lower::Paint(_))
                            && word.is_some_and(|s| s.trim_start().starts_with("color("))
                        {
                            // Deferred to scene projection when mounted.
                        } else if SELECT & STYLED != 0
                            && links.product.is_some()
                            && b.kind == BindingKind::Style
                        {
                            mapped("style.value-unlinked".into(), 1);
                        } else {
                            mapped(format!("value.{key}"), 1);
                        }
                    }
                }
                Err(code::ExpressionError::Shape) => mapped("expression.literal-shape".into(), 1),
                Err(code::ExpressionError::Opcode(op)) => {
                    if SELECT & PROPERTY_WORDS != 0
                        && matches!(
                            rule,
                            Lower::Property(
                                support::Field::Role
                                    | support::Field::String(
                                        exact_core::scene_delta::StringProperty::NavigationBar
                                    )
                            )
                        )
                    {
                        let initial = state::direct(p.code(b.expr), Opcode::LoadSlot)
                            .and_then(|id| scan.literal(p.code(p.slot(SlotsId(id)).init)).ok());
                        if let Some(code::Value::Str(word)) = initial {
                            if !translate::first_word(rule, p.str(word)) {
                                mapped(format!("value.{key}"), 1);
                            }
                        }
                    }
                    let paint = matches!(rule, Lower::Paint(_) | Lower::PlaceholderColour);
                    let edge_missing = SELECT & BOUND_STYLE != 0
                        && links.product.is_some_and(|product| {
                            rule.style().is_some_and(|p| {
                                p.border_width_side().is_some() || p.border_style_side().is_some()
                            }) && !product.bound_edges.contains(&b.id)
                        });
                    // The entry's own selection reads the guard, whatever binder its links name.
                    let without_insets =
                        styles.filter(|unit| rule.style().is_some() && unit.insets.is_none());
                    let mut inset = false;
                    let closed = SELECT & BOUND_STYLE != 0
                        && code::guarded_values::<SELECT>(p, &b, |v| {
                            inset |= without_insets.is_some_and(|unit| {
                                matches!(
                                    (unit.parse)(p, &b, &v),
                                    Some(Declaration::Set(
                                        exact_core::style_ir::StyleValue::Inset(_)
                                    ))
                                )
                            });
                            Some(())
                        })
                        .is_some();
                    if closed && inset {
                        mapped("style.inset-unlinked".into(), 1);
                    }
                    computed_style = !edge_missing
                        && SELECT & BOUND_STYLE != 0
                        && (rule.style().is_some() && (closed || links.product.is_none()) || paint)
                        && styles.and_then(|unit| unit.prepare(p, &b, paint)).is_some();
                    if !computed_style
                        && !matches!(rule, Lower::Property(_) | Lower::Column(..))
                        && !(matches!(rule, Lower::ControlType | Lower::Metadata)
                            && theme::contextual(links))
                        && exact_core_eval::supported_opcode(op)
                    {
                        mapped(
                            if matches!(rule, Lower::ControlType) {
                                format!("value.{key}")
                            } else if edge_missing {
                                "style.border-binding-unlinked".into()
                            } else if SELECT & BOUND_STYLE != 0
                                && links.product.is_some()
                                && (paint || rule.style().is_some())
                            {
                                if paint && styles.and_then(|s| s.paint?.bind).is_none() {
                                    "paint.binding-unlinked".into()
                                } else if !paint && styles.and_then(|s| s.bind).is_none() {
                                    "style.binding-unlinked".into()
                                } else if closed {
                                    "style.value-unlinked".into()
                                } else {
                                    "style-binding.computed".into()
                                }
                            } else {
                                "style-binding.computed".into()
                            },
                            1,
                        );
                    }
                }
            }
        }
        bindings.push((key, rule, constant, computed_style));
    }
    if missing_typography {
        mapped("layout.typography-unlinked".into(), 1);
    }
    #[cfg(exact_native)]
    if native_required & !native_tables != 0 {
        mapped(
            "prop.native-tables-unlinked".into(),
            (native_required & !native_tables).count_ones() as usize,
        );
    }
    use exact_core::layout_seam::eligibility::{
        caption_gaps, tree_gaps, BindingUse, BoxKind, BoxStyle,
    };
    if links.layout.is_none() && needs_layout(p) {
        mapped("layout.container-unlinked".into(), 1);
    }

    if SELECT & STYLED != 0 {
        if let Some(product) = links.product.filter(|g| !g.flex || !g.grid) {
            let (flex, grid) = if SELECT & links.property_mask & LISTS != 0 {
                computed::solvers::<SELECT>(p)
            } else {
                computed::declared_solvers::<SELECT>(p)
            };
            use exact_core::layout_seam::LayoutRefusalKey::*;
            if flex && !product.flex {
                mapped(UnlinkedFlex.key().into(), 1);
            }
            if grid && !product.grid {
                mapped(UnlinkedGrid.key().into(), 1);
            }
        }
    }
    let mut boxes = Vec::with_capacity(p.nodes.len());
    let mut children = vec![0usize; p.nodes.len()];
    for (index, n) in p.nodes.iter().enumerate() {
        if SELECT & LISTS != 0 && links.property_mask & LISTS != 0 {
            lists::inspect::<SELECT>(p, exact_plan::NodesId(index as u32), links, &mut mapped);
        }
        if let Some(parent) = n.parent {
            children[parent.0 as usize] += 1;
        }
    }
    let control_ancestors = if SELECT & BOUND_STYLE != 0 && bindings.iter().any(|b| b.3) {
        computed::control_ancestors(p)
    } else {
        Default::default()
    };
    for (i, n) in p.nodes.iter().enumerate() {
        if SELECT & BOUND_STYLE != 0
            && control_ancestors.contains(&(i as u32))
            && n.bindings.iter().any(|id| {
                use exact_core::style_ir::StylePropId as P;
                let (_, rule, _, computed) = &bindings[id.0 as usize];
                *computed
                    && match rule.and_then(Lower::style) {
                        Some(P::COLOR) => !style_selection::plain_button_colour(p, i as u32, &n),
                        Some(
                            P::WEIGHT
                            | P::TEXT_ALIGN
                            | P::DIRECTION
                            | P::LINE_HEIGHT
                            | P::FONT_STYLE
                            | P::FONT_VARIANT_NUMERIC
                            | P::FONT_FAMILY,
                        ) => true,
                        Some(P::APPEARANCE) => matches!(
                            catalog::name(catalog::NODES, n.node_type.into()),
                            Some("Control" | "Pressable" | "TextInput")
                        ),
                        _ => false,
                    }
            })
        {
            mapped("style-binding.control-inheritance".into(), 1);
        }
        #[cfg(exact_native)]
        if p.router.is_some()
            && n.parent.is_some_and(|id| {
                p.node(id).bindings.iter().any(|id| {
                    let b = p.binding(id);
                    b.kind == BindingKind::Prop
                        && b.id == crate::vocab::PropId::NavigationKey as u16
                })
            })
            && n.bindings.iter().any(|id| {
                let b = p.binding(id);
                b.kind == BindingKind::Prop
                    && b.id == crate::vocab::PropId::SemanticTag as u16
                    && direct(p.code(b.expr), Opcode::Str).is_none()
                    && code::closed_values(p, &b, |v| (v.as_str()? != "header").then_some(()))
                        .is_none()
            })
        {
            mapped("layout.covered-header".into(), 1);
        }
        if SELECT & PROPERTY_WORDS != 0 {
            tags::inspect(p, &n, &mut mapped);
        }
        let key = ordinal("node", catalog::NODES, n.node_type.into());
        let text = matches!(lookup(&key), Some(Lower::Node(k)) if k.is_text());
        let name = catalog::name(catalog::NODES, n.node_type.into());
        #[cfg(exact_native)]
        if SELECT & PROPERTY_WORDS != 0 && name == Some("TextInput") {
            for id in n.bindings.iter() {
                let b = p.binding(id);
                if b.kind == BindingKind::Prop
                    && b.id == crate::vocab::PropId::Type as u16
                    && direct(p.code(b.expr), Opcode::Str).is_some_and(|s| {
                        let word = p.str(exact_plan::StrId(s));
                        !word.eq_ignore_ascii_case("password")
                            && !catalog::KEYBOARDS
                                .iter()
                                .any(|k| k.eq_ignore_ascii_case(word))
                    })
                {
                    if bindings[id.0 as usize].2.is_some() {
                        mapped("value.prop.type".into(), 1);
                    }
                }
            }
        }
        mapped(key, 1);
        mapped("nodes.arm".into(), usize::from(n.arm.is_some()));
        if !theme::contextual(links) {
            mapped("nodes.surface".into(), usize::from(n.surface.is_some()));
        }
        if clips.is_none() && sites::needs_clips(p, &n) {
            mapped("layout.clips-unlinked".into(), 1);
        }
        // The scene clips a node on both axes or neither.
        if name == Some("ScrollView") || SELECT & LISTS != 0 && name == Some("List") {
            let [x, y] = sites::axes(clips, p, &n);
            if x != y {
                mapped("layout.overflow-axis".into(), 1);
            }
        }
        // The core sizes native buttons and progress controls; other control marks
        // (checkbox, radio, switch, range, select, date/time) are still refused here.
        let button = sites::button(p, &n);
        let progress = sites::progress(p, &n).is_some();
        sites::timed_progress(p, &n, &mut mapped);
        let button_box = sites::button_box(p, &n);
        if name == Some("Control") && !button && !progress {
            mapped("layout.control-metrics".into(), 1);
        }
        for h in n.handlers.iter().map(|id| p.handler(id)) {
            if h.event == exact_plan::EventKind::Submit
                && lookup("handlers.event.submit").is_some()
                && (name != Some("TextInput")
                    || n.bindings.iter().map(|id| p.binding(id)).any(|b| {
                        b.kind == BindingKind::Prop
                            && catalog::name(catalog::PROPS, b.id) == Some("semanticTag")
                            && direct(p.code(b.expr), Opcode::Str)
                                .is_none_or(|id| p.str(exact_plan::StrId(id)) == "textarea")
                    }))
            {
                mapped("handlers.submit-target".into(), 1);
            }
        }
        let kind = BoxKind {
            plain_text: name == Some("Text")
                && n.bindings.iter().any(|id| {
                    matches!(bindings[id.0 as usize].2, Some(translate::Binding::Text(_)))
                }),
            text,
            button,
            button_box,
            control: name == Some("Control"),
            field: name == Some("TextInput"),
            image: name == Some("Image"),
            metadata: name == Some("Head"),
        };
        if kind.button_box && links.product.is_some_and(|g| !g.buttons) {
            mapped("layout.button-frame-unlinked".into(), 1);
        }
        let declarations = n.bindings.iter().map(|id| {
            let (key, rule, literal, computed) = &bindings[id.0 as usize];
            let binding = p.binding(id);
            let value = match literal {
                Some(translate::Binding::Style(_, v) | translate::Binding::Linked(_, v)) => {
                    Some(*v)
                }
                _ => None,
            };
            BindingUse {
                name: key,
                computed: matches!(
                    rule,
                    Some(Lower::Style(_) | Lower::Paint(_) | Lower::PlaceholderColour)
                )
                .then_some(literal.is_none()),
                computed_block_offset: *computed
                    && style_selection::percent_block_offset::<SELECT>(p, &binding, styles),
                style: rule.and_then(|r| r.style()).map(|p| (p, value)),
                text: matches!(rule, Some(Lower::Property(support::Field::Text))),
                written: binding.written,
            }
        });
        let parent = exact_core_regions::template::layout_parent;
        let direct_child = parent(p, &n).is_none_or(|id| parent(p, &p.node(id)).is_none());
        let mut box_style =
            BoxStyle::inspect(kind, direct_child, declarations, |key| mapped(key, 1));
        for id in n.bindings.iter() {
            if let Some(translate::Binding::Paint(paint::PaintField::Border(side))) =
                bindings[id.0 as usize].2
            {
                box_style.fixed_border_colours |= 1 << side;
            }
        }
        boxes.push(box_style);
    }
    let layout_parent = |i: usize| {
        let n = p.node(exact_plan::NodesId(i as u32));
        exact_core_regions::template::layout_parent(p, &n).map(|id| id.0 as usize)
    };
    style_selection::positioned_gaps::<SELECT>(p, links, &boxes, &children, layout_parent, |key| {
        mapped(key.into(), 1)
    });
    if missing_stacking {
        mapped(style_selection::paint_order_key::<SELECT>(links).into(), 1);
    }
    caption_gaps(&boxes, layout_parent, |_| {
        mapped("layout.button-text-direction".into(), 1)
    });
    style_selection::solver_gaps(p, styles, &boxes, layout_parent, |key| {
        mapped(key.into(), 1)
    });
    tree_gaps(
        &boxes,
        |i| {
            p.node(exact_plan::NodesId(i as u32))
                .parent
                .map(|n| n.0 as usize)
        },
        p.regions
            .iter()
            .filter_map(|r| r.parent.map(|n| n.0 as usize)),
        cfg!(not(target_os = "ios")),
        |key| mapped(key.into(), 1),
    );
    if let Some(columns) = links.selected_columns::<SELECT>() {
        (columns.admit)(p, &mut a);
    }
    #[cfg(exact_native)]
    if let Some(native) = links.native.filter(|_| native_required != 0) {
        native.admit(p, &mut a);
    }
    if DATA
        && !p.fetches.is_empty()
        && (a.used.contains_key("opcode.FailureMutation")
            || a.used.contains_key("opcode.FailureResource"))
        && links.fetches.is_some_and(|fetch| fetch.failure.is_none())
    {
        a.count("fetches.failure-unlinked".into(), 1, false);
    }
    if (SELECT & STATEFUL == 0 || links.product.is_some())
        && needs_session(p, &a.used, links.opcodes)
    {
        if SELECT & STATEFUL == 0 {
            a.count("evaluator.unlinked".into(), 1, false);
        } else if links.product.is_some() && a.missing.is_empty() {
            p.each_code(&mut |row| {
                if row.len != 0 && (links.body)(p.code(row)).is_err() {
                    a.count("evaluator.body-unlinked".into(), 1, false);
                }
            });
        }
    }
    Ok(state::delivered::admitted::<SELECT>(p, &links, a))
}

mod admission_support;
pub(crate) use admission_support::boot_refused;
pub use admission_support::{needs_data, translate, uses_data};

mod tabs;
mod tier2;
pub use tier2::*;
#[cfg(test)]
mod tests;
pub use columns::TAB_COLUMNS;
pub use state::{
    delivered_interval, delivered_regions, delivered_rows, delivered_tabs, delivering, delivers,
    DeliveredRegion, DELIVERED,
};
pub use tabs::{tab_panels, tab_regions_with, tab_regions_without_windows, TAB_REGIONS};
#[cfg(test)]
use tests::{admit, boot, DYNAMIC};
