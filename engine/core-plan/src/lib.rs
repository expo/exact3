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
pub mod frames;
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
pub use state::hooks::{
    evaluate_reopen_verdict, CollectionEditDelivery, CollectionPort, HeldBarrierCompletion,
    OriginHead, ReconcileCapability, ReconcileVerdict, ReopenOutcome,
};
#[cfg(not(exact_core_no_std))]
pub use state::hooks::{ActionHook, CanonicalPlanOptions};
pub use state::{
    boot_linked, boot_product, boot_selected, direct, needs_session, ActionError, Admitted,
    Session, TabGuardVerdict, WindowFeedback, MAX_CLOCK,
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

mod codec;
pub use codec::{DecodeLink, PlanCodec};

#[derive(Clone, Copy)]
pub struct Links {
    pub product: Option<&'static Product>,
    /// Product-specialized Plan wire decoder and validator admitting only this product's tables.
    pub decode: PlanCodec,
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
    /// Present when the plan carries compiled-once PIC `ComponentDef`s (`def_id >= 1`);
    /// `None` on root-only plans so `apps/hello` links zero `FrameArena` symbols (`P9`).
    pub frames: Option<FrameLinks>,
}

/// Erased product-link constructor for [`frames::FrameArena`] (`LLP 1229.003` D4.2).
#[derive(Clone, Copy)]
pub struct FrameLinks {
    pub create: fn(PlanRef) -> Result<Box<dyn core::any::Any>, exact_plan::PlanError>,
    pub mounted_count: fn(&dyn core::any::Any) -> usize,
}

pub const FRAMES: FrameLinks = FrameLinks {
    create: |plan| Ok(Box::new(frames::FrameArena::new(plan)?)),
    mounted_count: |a| {
        use frames::ComponentHost as _;
        a.downcast_ref::<frames::FrameArena>()
            .map_or(0, |f| f.mounted_frame_count())
    },
};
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
mod inspect;
pub mod lists;
mod rows;
mod support;
mod tags;
mod terminal;
mod translate;
use inspect::{inspect, inspect_selected};
pub use translate::mount_order;

use exact_core::layout_seam::Constraints;
#[cfg(test)]
use exact_plan::Opcode;
use exact_plan::{BindingKind, Plan};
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
    grid_literal, grid_literals, needs_paint_order, style_operand, unread_rows, unread_style,
};
pub use translate::{linked_literal, names_text_style};
mod style_selection;

pub use style_selection::measures_typography;
use style_selection::{binding_name, ordinal};
pub(crate) use terminal::style as terminal_style;

mod admission_support;
pub(crate) use admission_support::boot_refused;
pub use admission_support::{needs_data, translate, uses_data};

mod tabs;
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
