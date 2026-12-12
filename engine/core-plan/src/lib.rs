//! Static admission and hostless boot of a validated format-7 plan.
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
pub use code::{closed_words, display_toggles, optional_displays};
mod computed;
pub mod paint;
mod paint_field;
pub use computed::{
    bind_border, bind_guarded_border, bind_guarded_style, bind_painted_style, bind_scalar_style,
    bind_selected_style, bind_style, display_forms, flex_columns, forms, guard_calls,
    guarded_forms, literal_value, open_style_supported, parse_scalar_open, solvers, BoundStyle,
    Declaration, GridLink, StyleLink, StyleUnit, SCALAR_STYLES,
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
    list_seek_required, needs_dialogs, never_wakes, root_font_command_required,
    surface_resource_reads,
};
mod regions;
mod sites;
mod state;
pub use exact_core::layout_seam::read_border;
pub use exact_core::style_ir::named::NAMED_STYLES;
pub use sites::{button_box, needs_clips, Site};
pub mod visibility;
#[cfg(not(exact_core_no_std))]
pub use state::hooks::{ActionHook, CanonicalPlanOptions};
pub use state::{
    boot_linked, boot_product, boot_selected, direct, needs_session, types_compatible, ActionError,
    Admitted, CarryReport, OwnerBlock, Session, TabGuardVerdict, TerminalCarry, WindowFeedback,
    MAX_CLOCK,
};
pub use vocab::Column as StyleColumn;

mod columns;
mod links;
pub use columns::{carried_kind, needs_columns, ColumnLink, COLUMNS};
pub use exact_core_data::host_facts;
pub use exact_core_data::kept;
pub use exact_core_data::terminal_surface;
pub use exact_core_data::viewport as viewport_data;
pub(crate) use links::{forest, held};
pub use links::{
    keyed_regions_with, needs_layout, regions_with, BodyLink, ClipUnit, IntoPlan, KeptLinks,
    LaunchRoute, PlanRef, Product, RegionOccurrence, RegionOccurrences, RegionRender, RegionShape,
    Repeated, RouteLinks, RouterCheck, RunLink, SourceLinks, ThemeLink, BORDERS, BOUND_STYLE,
    CALL_SENDS, CARRIED, CENTERED_CAPTION, CLIPS, COMPONENTS, CONTROLS, DECODE_COMPONENTS,
    DISPLAY_TOGGLE, GUARD_CALLS, HIDDEN_TEXT, HOST_COMMANDS, HTTP_SENDS, IMAGES, KEYED_REGIONS,
    LAUNCH_ROOTED, LISTS, LITERAL_COLOURS, MOUNTED_STYLE, NATIVE_BAR, OPTIONAL_DISPLAY,
    PAINT_ORDER, PROPERTY_WORDS, READS, REGIONS, ROOT_FONT, ROUTES, SCHEDULED,
    SCHEDULED_HTTP_SENDS, SOURCES, STATEFUL, STYLED, TABS, THEME, TIMERS, UNREAD_ROWS,
    VIEWPORT_MINIMA, WINDOWS,
};
pub use regions::RegionLinks;
pub use theme::{family as theme_family, fixed_literal as theme_fixed_literal, FULL_THEME};
mod theme;
use columns::rule_of;

#[derive(Clone, Copy)]
pub struct Links {
    pub product: Option<&'static Product>,
    /// The host may name a metric column distinct from its typography column.
    pub style_column: Option<StyleColumn>,
    /// The plan sets a property whose words select layout, publication or secure input, has a
    /// list, a region at a delivered list's places ([`delivers`]) or a row of the admission
    /// table with no unit, makes a call in a guard, toggles display or matches an option, sets a
    /// native bar, or declares a tab. The bits are [`PROPERTY_WORDS`], [`LISTS`], [`WINDOWS`],
    /// [`DELIVERED`], [`UNREAD_ROWS`], [`GUARD_CALLS`], [`DISPLAY_TOGGLE`], [`OPTIONAL_DISPLAY`], [`NATIVE_BAR`], [`TABS`] and [`HIDDEN_TEXT`].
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

pub fn sets_root_font(used: &Counts) -> bool {
    used.contains_key(support::ROOT_FONT_KEY)
}

impl Links {
    /// The Format-7 admitted-table mask for this product (`LLP 1248` D4).
    /// Admits `BASE_MASK` on plain products and adds `COMPONENT_MASK | FRAMES_MASK`
    /// whenever `DECODE_COMPONENTS` is set on `property_mask` (typed routes OR
    /// compiled components), independently of `COMPONENTS` execution linking.
    pub const fn admitted_tables_mask(&self) -> u128 {
        if self.property_mask & DECODE_COMPONENTS != 0 {
            exact_plan::table_id::BASE_MASK
                | exact_plan::table_id::COMPONENT_MASK
                | exact_plan::table_id::FRAMES_MASK
        } else {
            exact_plan::table_id::BASE_MASK
        }
    }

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
                    | CENTERED_CAPTION
                    | IMAGES
                    | ROOT_FONT
                    | TIMERS
                    | CONTROLS
                    | HOST_COMMANDS
                    | HIDDEN_TEXT
                    | UNREAD_ROWS
                    | DELIVERED
                    | GUARD_CALLS
                    | DISPLAY_TOGGLE
                    | OPTIONAL_DISPLAY
                    | NATIVE_BAR
                    | PAINT_ORDER
                    | VIEWPORT_MINIMA
                    | TABS
                    | DECODE_COMPONENTS
                    | COMPONENTS))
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
                    (SELECT & self.property_mask & ROOT_FONT != 0 && key == support::ROOT_FONT_KEY)
                        .then_some(Lower::Metadata)
                })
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
                .or_else(|| {
                    (SELECT & self.property_mask & HIDDEN_TEXT != 0
                        && key == support::VISIBILITY_KEY)
                        .then_some(Lower::Metadata)
                })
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
use rows::Sources;
pub use translate::mount_order;

use exact_core::layout_seam::Constraints;
use exact_plan::{BindingKind, Opcode, Plan, SlotsId, Stdlib};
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
    grid_column_count, grid_guard_in_scope, grid_style_links, grid_template_id, grid_templates,
    measures_typography, needs_paint_order, plain_text_style, style_operand, unread_rows,
    unread_style, POSITIONED_VIEWPORT_GEOMETRY,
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
        .map_err(|e| format!("invalid format-7 plan: {e}"))?;
    if p.kernel_schema_digest != catalog::KERNEL_DIGEST {
        return Err("kernel schema digest differs; recompile the plan".into());
    }
    let mut a = Admission::default();
    let sources = DATA.then(|| Sources::new(p));
    let viewport = links.data.and_then(|data| data.viewport);
    let terminal_surface = links.data.and_then(|data| data.terminal_surface);
    let host_facts = links.data.and_then(|data| data.host_facts);
    // Support depends on the key and links, so check it once after the census.
    let mut mapped = |key, n| a.count(key, n, true);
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
                        .and_then(|project| {
                            project(p, r.ty, &exact_core_data::viewport::Sample::default())
                        })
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
    // An entry that varies by app tuple or names a value the core reads as no literal
    // changes what every node shows; fixed colour (including fixed literal role overrides
    // such as `AccentColor` in `app.forma`, `LLP 1258.003` D3), family, length, and number
    // entries translate.
    if let (false, Some(theme)) = (p.theme.is_empty(), links.theme) {
        if !theme.contextual {
            let contextual = |r: &exact_plan::ThemeRow| {
                r.slices.len != 0
                    || if !p.str(r.role).is_empty() {
                        (theme.colour)(p, p.str(r.name)).is_none()
                    } else {
                        (theme.colour)(p, p.str(r.name)).is_none()
                            && theme::family(p, p.str(r.name)).is_none()
                            && theme::fixed_scalar(p, p.str(r.name)).is_none()
                    }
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
    // Wire ordinals index the generated tables. Format one key per distinct
    // instruction and call while charging every reference to shared bodies.
    let mut opcodes = [0; Opcode::ALL.len()];
    let mut calls = [0; Stdlib::ALL.len()];
    p.each_code(&mut |body| {
        scan.walk(p.code(body), |i| {
            opcodes[i.op as usize] += 1;
            if let Some(f) = i.function {
                calls[f as usize] += 1;
            }
            if i.op == exact_plan::Opcode::Command {
                let name = p.str(i.string.unwrap());
                if SELECT & links.property_mask & CONTROLS == 0
                    || name == support::ROOT_FONT_COMMAND
                {
                    mapped(format!("command.{name}"), 1);
                }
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
    for (op, n) in Opcode::ALL.into_iter().zip(opcodes) {
        if n != 0 {
            mapped(format!("opcode.{op:?}"), n);
        }
    }
    for (f, n) in Stdlib::ALL.into_iter().zip(calls) {
        if n != 0 {
            mapped(format!("stdlib.{}", f.name()), n);
        }
    }
    if p.surface == "terminal" {
        if links.style_column != Some(StyleColumn::Terminal) {
            mapped("surface.non-gui".into(), 1);
        }
    } else if !matches!(p.surface.as_str(), "" | "gui") {
        mapped("surface.non-gui".into(), 1);
    }
    // Custom font stacks and members (`plan.stacks`, `plan.stack_members`, `plan.families`,
    // `plan.faces`) are carried directly to hosts by stack ordinal (`LLP 1019`).
    if let (true, Some(sources)) = (DATA, sources.as_ref()) {
        for r in &p.resources {
            let kind = sources.kind(p.str(r.source));
            mapped(format!("resource.{kind}"), 1);
            mapped(format!("completion.{kind}"), 1);
            if p.str(p.type_(r.ty).name) == "Entry" && (links.property_mask & CONTROLS == 0) {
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
    if !p.component_defs.is_empty()
        && (SELECT & COMPONENTS == 0 || links.property_mask & COMPONENTS == 0)
    {
        mapped("components.unlinked".into(), p.component_defs.len());
    }
    if !p.regions.is_empty() || !p.component_uses.is_empty() {
        if links.regions.is_some_and(|r| r.kept.is_none())
            && p.regions.iter().enumerate().any(|(i, r)| {
                !p.is_component_region(exact_plan::RegionsId(i as u32))
                    && r.kind == exact_plan::RegionKind::Each
            })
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
    // Only the kind and ordinal select a lowering. Values and ownership
    // still need checking at each use, including implied declarations.
    let mut rules = alloc::collections::BTreeMap::new();
    for b in p.bindings.iter() {
        let (_, _, count) = rules.entry((b.kind, b.id)).or_insert_with(|| {
            let key = binding_name(&b);
            let rule =
                lookup(&key).or_else(|| columns::column(&b, links.selected_columns::<SELECT>()));
            (key, rule, 0)
        });
        *count += 1;
    }
    for (key, _, n) in rules.values() {
        mapped(key.clone(), *n);
    }
    let mut bindings = Vec::with_capacity(p.bindings.len());
    let grid_guard = styles.and_then(|unit| unit.grid?.guard_in_scope);
    let mut refused_grids = 0;
    let mut duplicate_grid = false;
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
        let (key, rule, _) = &rules[&(b.kind, b.id)];
        if b.kind == BindingKind::Style && !b.written {
            mapped("style-binding.implied".into(), 1);
        }
        let rule = *rule;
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
                    use translate::Binding::Linked;
                    if matches!(
                        rule,
                        Lower::Style(
                            exact_core::style_ir::StylePropId::COLOR
                                | exact_core::style_ir::StylePropId::FONT_FAMILY
                        )
                    ) && links.theme.is_none()
                        && word.is_some_and(|s| p.theme.iter().any(|t| p.str(t.name) == s))
                    {
                        // The token takes its colour or family from the missing theme.
                    } else if styles.and_then(|s| s.named).is_none()
                        && (matches!(constant, Some(Linked(_, v)) if v.named_font().is_some())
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
                    // Explicit lines and spans can leave holes in an automatic row.
                    let placed = |id| rules.contains_key(&(BindingKind::Style, id as u16));
                    let grid_missing = SELECT & BOUND_STYLE != 0
                        && style == Some(exact_core::style_ir::StylePropId::GRID_COLUMNS)
                        && (grid_guard.is_none()
                            || placed(crate::vocab::StyleId::GridColumn)
                            || placed(crate::vocab::StyleId::GridRow)
                            || styles
                                .and_then(|unit| (unit.grid?.columns)(p, &b))
                                .is_none());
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
                        && !grid_missing
                        && SELECT & BOUND_STYLE != 0
                        && (rule.style().is_some_and(|prop| {
                            closed || crate::computed::open_style_supported(prop)
                        }) || paint)
                        && styles.and_then(|unit| unit.prepare(p, &b, paint)).is_some();
                    let dynamic_field_type = matches!(rule, Lower::ControlType)
                        && SELECT & PROPERTY_WORDS != 0
                        && links.selected_columns::<SELECT>().is_some()
                        && theme::dynamic_text_input_type(p, &b);
                    if !computed_style
                        && style == Some(exact_core::style_ir::StylePropId::GRID_COLUMNS)
                        && links.property_mask & CONTROLS != 0
                    {
                        refused_grids += 1;
                    } else if !computed_style
                        && !dynamic_field_type
                        && !matches!(rule, Lower::Property(_) | Lower::Column(..))
                        && !(matches!(rule, Lower::Metadata)
                            && b.kind == BindingKind::Style
                            && (theme::contextual(links)
                                || (SELECT & COMPONENTS != 0 && !p.component_defs.is_empty())))
                        && !(matches!(rule, Lower::ControlType) && theme::contextual(links))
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
    let mut hidden_span = None;
    for (i, n) in p.nodes.iter().enumerate() {
        if SELECT & BOUND_STYLE != 0
            && control_ancestors.contains(&(i as u32))
            && n.bindings.iter().any(|id| {
                use exact_core::style_ir::StylePropId as P;
                let (_, rule, _, computed) = &bindings[id.0 as usize];
                *computed
                    && match rule.and_then(Lower::style) {
                        Some(P::DIRECTION) => true,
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
        if name == Some("Video") {
            for id in n.bindings.iter() {
                let b = p.binding(id);
                if b.kind != BindingKind::Prop {
                    continue;
                }
                if b.id == crate::vocab::PropId::SemanticTag as u16
                    && direct(p.code(b.expr), Opcode::Str)
                        .is_some_and(|s| p.str(exact_plan::StrId(s)) == "audio")
                {
                    mapped("node.Audio".into(), 1);
                }
                if b.id == crate::vocab::PropId::Controls as u16
                    && literal_value(p, &b) != Some(exact_plan::Value::Bool(false))
                {
                    mapped("value.prop.controls".into(), 1);
                }
            }
        }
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
        // The core sizes native buttons, progress indicators, and form control marks from
        // schema metrics (`LLP 1069.001`).
        let button = sites::button(p, &n);
        let progress = sites::progress(p, &n).is_some();
        let form_control = sites::form_control(p, &n).is_some();
        sites::timed_progress(p, &n, &mut mapped);
        let button_box = sites::button_box(p, &n);
        if name == Some("Control")
            && !button
            && !progress
            && !form_control
            && (links.property_mask & CONTROLS == 0)
        {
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
            let b = p.binding(id);
            if const { SELECT & support::PLAIN_TEXT_NONE != 0 }
                && bindings[id.0 as usize].1.is_some()
                && plain_text_style(p, &n, &b) == Some(false)
            {
                mapped(format!("value.{}", bindings[id.0 as usize].0), 1);
            }
            if SELECT & BOUND_STYLE != 0
                && bindings[id.0 as usize].3
                && b.kind == BindingKind::Style
                && b.id == crate::vocab::StyleId::GridTemplateColumns as u16
            {
                duplicate_grid = duplicate_grid
                    || n.bindings.iter().any(|other| {
                        let row = p.binding(other);
                        other != id && row.kind == b.kind && row.id == b.id
                    });
                // A wire binding may be shared by nodes in different arms.
                scan.walk(p.code(b.expr), |step| {
                    if step.op == Opcode::LoadSlot {
                        let owner = p.slot(SlotsId(step.operand as u32)).owner;
                        if owner
                            .is_some_and(|id| !grid_guard.is_some_and(|check| check(p, n.arm, id)))
                        {
                            refused_grids += 1;
                        }
                    }
                });
            }
            if let Some(translate::Binding::Paint(paint::PaintField::Border(side), is_current)) =
                bindings[id.0 as usize].2
            {
                if is_current {
                    box_style.fixed_border_colours &= !(1 << side);
                } else {
                    box_style.fixed_border_colours |= 1 << side;
                }
            } else if bindings[id.0 as usize].3
                && b.kind == BindingKind::Style
                && styles.is_some_and(|unit| {
                    crate::vocab::StyleId::from_bit(u32::from(b.id))
                        .and_then(|sid| paint::field(sid.name()))
                        .is_some_and(|f| {
                            if let paint::PaintField::Border(side) = f {
                                let all_explicit = code::guarded_values::<SELECT>(p, &b, |v| {
                                    matches!(
                                        (unit.parse)(p, &b, &v),
                                        Some(Declaration::Paint(op))
                                            if !matches!(op.value, paint::PaintValue::Current)
                                    )
                                    .then_some(())
                                })
                                .is_some();
                                if all_explicit {
                                    box_style.fixed_border_colours |= 1 << side;
                                }
                                all_explicit
                            } else {
                                false
                            }
                        })
                })
            {
            }
            if SELECT & links.property_mask & HIDDEN_TEXT != 0 && visibility::declaration(&b) {
                let node = exact_plan::NodesId(i as u32);
                let span =
                    hidden_span.get_or_insert_with(|| links.regions.and_then(|r| (r.interval)(p)));
                if !visibility::hidden_label(p, &n)
                    || children[i] != 0
                    || regions::in_forest(p, *span, n)
                    || p.regions.iter().any(|r| r.parent == Some(node))
                    || p.component_uses.iter().any(|u| u.parent == Some(node))
                    || p.component_slots.iter().any(|s| s.parent == Some(node))
                {
                    mapped(format!("value.{}", support::VISIBILITY_KEY), 1);
                }
            }
        }
        boxes.push(box_style);
    }
    let layout_parent = |i: usize| {
        let n = p.node(exact_plan::NodesId(i as u32));
        exact_core_regions::template::layout_parent(p, &n).map(|id| id.0 as usize)
    };
    let zero_minima = style_selection::positioned_gaps::<SELECT>(
        p,
        links,
        &boxes,
        &children,
        layout_parent,
        |key| mapped(key.into(), 1),
    );
    if missing_stacking {
        mapped(style_selection::paint_order_key::<SELECT>(links).into(), 1);
    }
    // Keep the ordinary refusal separate so products without the caption check
    // share the existing row lookup and link none of the alignment proof.
    if SELECT & CENTERED_CAPTION == 0 {
        caption_gaps(&boxes, layout_parent, |_, _| {
            mapped("layout.button-text-direction".into(), 1)
        });
    }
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
        cfg!(not(any(target_os = "ios", exact_no_scene_colours)))
            && links.style_column != Some(StyleColumn::Ios)
            && links.property_mask & LITERAL_COLOURS == 0,
        |key| mapped(key.into(), 1),
    );
    for (key, &n) in &a.used {
        if (duplicate_grid && key == "style-binding.duplicate-computed")
            || !links.supports::<DATA>(key, &lookup, p.router.is_some())
        {
            a.missing.insert(key.clone(), n);
        }
    }
    // Host controls can supply style rows, but cannot prove a grid's placement or scope.
    if refused_grids != 0 {
        a.count("style-binding.computed".into(), refused_grids, false);
    }
    // Only unproved children count as missing. The generator also needs the proved uses.
    if zero_minima != 0 {
        a.count(POSITIONED_VIEWPORT_GEOMETRY.into(), zero_minima, true);
    }
    if SELECT & CENTERED_CAPTION != 0 {
        caption_gaps(&boxes, layout_parent, |button, text| {
            let centered = links.property_mask & CENTERED_CAPTION != 0
                && boxes[button].button
                && children[button] == 1
                && children[text] == 0
                && style_selection::centered_caption(p, button, text, |id| {
                    bindings[id.0 as usize].2.as_ref()
                });
            a.count("layout.button-text-direction".into(), 1, centered);
        });
    }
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
