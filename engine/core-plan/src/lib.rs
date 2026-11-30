//! Static admission and hostless boot of a validated format-6 plan.
//! A use is one row, one instruction per referring row, or one active feature.
//! Pools count strings or bytes. A positive mapping can have a separate value
//! or ownership restriction, so a partially supported binding is never lost.
mod catalog;
/// The suffix of the census and ledger recorded for the selected admission catalogue.
pub use catalog::CATALOGUE;
/// Whether the selected scene catalogue publishes image nodes.
pub use catalog::IMAGE_NODES;
pub mod baked;
mod code;
mod computed;
pub mod paint;
mod paint_field;
pub use computed::{
    bind_border, bind_painted_style, bind_style, display_forms, forms, literal_value, BoundStyle,
    Declaration, StyleLink, StyleUnit,
};
pub use exact_core::style_ir::{Direction, StyleValue};
pub use exact_core_data::{
    Capability as WorkCapability, Due, Events as WorkEvents, Issued as IssuedCall, IssuedHttp,
    Target as WorkTarget, TicketState,
};
pub use exact_core_eval::{untyped, ReadSite, Trap};
mod field;
mod panels;
mod regions;
mod sites;
mod state;
pub use exact_kernel::style::metrics::Column as StyleColumn;
pub use sites::{button_box, needs_clips, Site};
pub use state::{
    boot_product, boot_selected, direct, needs_session, ActionError, Session, MAX_CLOCK,
};
/// The source book and optional current-time scheduler named by a generated product.
pub struct SourceLinks {
    lower: exact_core_data::DataLink,
    sends: bool,
    calls: bool,
    schedule: Option<&'static state::scheduled::Schedule>,
}

impl SourceLinks {
    pub fn has_schedule(&self) -> bool {
        self.schedule.is_some()
    }
}

pub const READS: &SourceLinks = &SourceLinks {
    lower: exact_core_data::READS,
    sends: false,
    calls: false,
    schedule: None,
};
pub const CALL_SENDS: &SourceLinks = &SourceLinks {
    lower: exact_core_data::SOURCES,
    sends: true,
    calls: true,
    schedule: None,
};
pub const HTTP_SENDS: &SourceLinks = &SourceLinks {
    lower: exact_core_data::HTTP_SENDS,
    sends: true,
    calls: false,
    schedule: None,
};
pub const SOURCES: &SourceLinks = &SourceLinks {
    schedule: Some(state::scheduled::SCHEDULE),
    ..*CALL_SENDS
};
pub const SCHEDULED_HTTP_SENDS: &SourceLinks = &SourceLinks {
    schedule: Some(state::scheduled::SCHEDULE),
    ..*HTTP_SENDS
};

#[derive(Clone, Copy)]
pub struct Links {
    /// The host may name a metric column distinct from its typography column.
    pub style_column: Option<StyleColumn>,
    pub body: BodyLink,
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
}
mod columns;
/// A repeated row's or an arm's field, published on its node.
pub type Repeated = fn(
    exact_core::scene_delta::Field,
    &mut exact_core::Turn<'_>,
    exact_core::SlotId,
    Option<&exact_plan::Value>,
) -> Result<(), exact_core::CoreFault>;
use columns::rule_of;
pub use columns::{carried_kind, needs_columns, repeated_through, ColumnLink, COLUMNS};
/// A theme's fixed colour entry by name; a product whose plan has no theme names none.
#[derive(Clone, Copy)]
pub struct ThemeLink {
    pub colour: for<'p> fn(&'p Plan, &str) -> Option<&'p str>,
    pub rows: fn(&Plan, &mut [exact_core::keyed::tree::Node<exact_plan::Value>]),
    pub themed: fn(&Plan, exact_core::scene_delta::Field, exact_plan::Value) -> exact_plan::Value,
}
pub const THEME: ThemeLink = ThemeLink {
    colour: theme::colour,
    rows: theme::rows,
    themed: theme::themed,
};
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
/// The keyed region operations; a product without a region names none.
#[derive(Clone, Copy)]
pub struct RegionLinks {
    pub shape: RegionShape,
    /// The child interval the plan's outer regions share, which places the marker.
    pub interval: fn(&Plan) -> Option<exact_core::keyed::schedule::Interval<exact_plan::NodesId>>,
    /// The lowered program, erased so that a product without a region instantiates
    /// none of its drop or render code.
    pub lower: fn(
        &Plan,
        BodyLink,
        Option<&'static StyleUnit>,
        Option<&'static ColumnLink>,
    ) -> Result<Box<dyn std::any::Any>, String>,
    pub render: RegionRender,
    /// Kept rows, selected for a plan with a keyed region only: a product whose regions
    /// are all conditional links and runs none of their code.
    pub kept: Option<KeptLinks>,
}
/// The entries that keep a keyed region's rows one occurrence at a time.
#[derive(Clone, Copy)]
pub struct KeptLinks {
    pub(crate) fns: state::rows::Fns,
    /// The root's keyed region, when it is the root's only content.
    pub rows: fn(&dyn std::any::Any) -> Option<u32>,
    pub occurrences: RegionOccurrences,
    pub occurrence: RegionOccurrence,
}
pub type RegionOccurrences =
    fn(
        &dyn std::any::Any,
        &Plan,
        u32,
        &mut dyn exact_core_eval::Scope,
        &dyn Fn(usize, &exact_plan::Value) -> Option<String>,
    ) -> Result<Vec<exact_core_regions::template::Keyed>, exact_core_eval::Trap>;
pub type RegionOccurrence =
    fn(
        &dyn std::any::Any,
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
    program: &dyn std::any::Any,
) -> Result<&exact_core_regions::template::Forest, exact_core_eval::Trap> {
    program
        .downcast_ref()
        .ok_or(exact_core_eval::Trap::Malformed { pc: 0 })
}
pub type RegionRender = fn(
    &dyn std::any::Any,
    &Plan,
    &mut dyn exact_core_eval::Scope,
    &exact_core::keyed::instances::Instances<exact_plan::Value>,
    &exact_core::keyed::instances::LocalWrites<exact_plan::Value>,
) -> Result<
    (
        Vec<exact_core::keyed::tree::Node<exact_plan::Value>>,
        exact_core::keyed::instances::Instances<exact_plan::Value>,
    ),
    exact_core_eval::Trap,
>;
pub const REGIONS: RegionLinks = RegionLinks {
    shape: |p, styles, columns| regions::shape(p, styles, columns).map(drop),
    interval: exact_core_regions::template::interval,
    lower: |p, body, styles, columns| {
        Ok(Box::new(
            regions::shape(p, styles, columns)?.lower_forest(p, body)?,
        ))
    },
    render: |program, p, scope, live, locals| {
        let forest: &exact_core_regions::template::Forest = program
            .downcast_ref()
            .ok_or(exact_core_eval::Trap::Malformed { pc: 0 })?;
        forest.render(p, scope, live, locals)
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

impl Links {
    pub const fn in_column(self, column: StyleColumn) -> Self {
        Self {
            style_column: Some(column),
            ..self
        }
    }

    pub fn admit(self, p: &Plan) -> Result<Admission, String> {
        inspect(p, support::lookup, &mut code::Scan::default(), self)
    }

    /// Admission as a product with this source selection inspects it.
    pub fn admit_selected<const DATA: bool>(self, p: &Plan) -> Result<Admission, String> {
        inspect_selected::<DATA>(p, support::lookup, &mut code::Scan::default(), self)
    }
}
mod support;
mod translate;
pub use translate::mount_order;

use exact_core::layout_seam::Constraints;
use exact_plan::{BindingKind, BindingsRow, Opcode, Plan, SlotsId};
use std::collections::BTreeMap;
use support::Lower;

pub use exact_core::vm::{Admission, Counts};

/// The core operand for a schema style row, from the same table admission and mount read.
pub use translate::linked_literal;

pub fn style_operand(id: exact_kernel::StyleId) -> Option<exact_core::style_ir::StylePropId> {
    support::lookup(&format!("style.{}", id.name()))?.style()
}

fn binding_name(b: &BindingsRow) -> String {
    let (kind, rows) = match b.kind {
        BindingKind::Prop => ("prop", catalog::PROPS),
        BindingKind::Style => ("style", catalog::STYLES),
    };
    ordinal(kind, rows, b.id)
}

fn ordinal(kind: &str, rows: &[(u16, &'static str)], id: u16) -> String {
    match catalog::name(rows, id) {
        Some(name) => format!("{kind}.{name}"),
        None => format!("{kind}.unknown-{id}"),
    }
}

fn inspect(
    p: &Plan,
    lookup: impl Fn(&str) -> Option<Lower>,
    scan: &mut code::Scan,
    links: Links,
) -> Result<Admission, String> {
    inspect_selected::<true>(p, lookup, scan, links)
}

fn inspect_selected<const DATA: bool>(
    p: &Plan,
    lookup: impl Fn(&str) -> Option<Lower>,
    scan: &mut code::Scan,
    links: Links,
) -> Result<Admission, String> {
    let (shape, styles, clips) = (links.regions.map(|r| r.shape), links.styles, links.clips);
    p.validate()
        .map_err(|e| format!("invalid format-6 plan: {e}"))?;
    if p.kernel_schema_digest != catalog::KERNEL_DIGEST {
        return Err("kernel schema digest differs; recompile the plan".into());
    }
    let mut a = Admission::default();
    let sources = DATA.then(|| Sources::new(p));
    let mut mapped = |key: String, n| {
        let supported =
            lookup(&key).is_some() || (DATA && support::MUTATION_WORK.contains(&key.as_str()));
        a.count(key, n, supported);
    };
    if DATA {
        if links.data.is_none() && needs_data(p) {
            mapped("resources.unlinked".into(), 1);
        }
        if links.fetches.is_none() && !p.fetches.is_empty() {
            mapped("fetches.unlinked".into(), 1);
        }
        for row in &p.fetches {
            if p.fetch_parts(row.headers)
                .any(|(_, value)| value.contains("{secret:"))
            {
                mapped("fetches.kept-header".into(), 1);
            }
            let params = p.sources.get(row.source.0 as usize).map(|s| s.params.len);
            if params != Some(row.params.len) {
                mapped("fetches.signature".into(), 1);
            }
        }
        // A reply settles its destination's type: a resource declared unlike its
        // source, or a type too deep or too large for its stand-in, is refused here.
        for r in &p.resources {
            let signature = p.sources.iter().find(|s| s.name == r.source);
            // A per-row resource's arity is the row's; its own key refuses it.
            let arity = |s: &exact_plan::SourcesRow| r.each.len != 0 || s.params.len == r.args.len;
            if signature.is_some_and(|s| s.ty != r.ty || !arity(s)) {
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
    for (key, n) in catalog::tables(p) {
        mapped(format!("table.{key}"), n);
    }
    // An entry that varies by app tuple, overrides a role or names a value the core
    // reads as no literal changes what every node shows; only fixed literals translate.
    if let (false, Some(theme)) = (p.theme.is_empty(), links.theme) {
        let contextual = |r: &exact_plan::ThemeRow| {
            r.slices.len != 0
                || !p.str(r.role).is_empty()
                || (theme.colour)(p, p.str(r.name)).is_none()
        };
        if !p.axes.is_empty() || p.theme.iter().any(contextual) {
            mapped("theme.contextual".into(), 1);
        }
    } else if !p.theme.is_empty() {
        mapped("theme.unlinked".into(), 1);
    }
    for (key, n) in [
        ("strings", p.strings.len()),
        ("code", p.code.len()),
        ("data", p.data.len()),
    ] {
        mapped(format!("pool.{key}"), n);
    }
    catalog::header(p, &mut |key| mapped(format!("header.{key}"), 1));
    catalog::features(p, &mut |key| mapped(key, 1));
    let mutation_slots: std::collections::BTreeSet<_> = if DATA {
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
                if links
                    .data
                    .is_none_or(|d| !d.sends || (kind == "sources" && !d.calls))
                {
                    mapped("send.unlinked".into(), 1);
                } else if scheduled && links.data.is_some_and(|d| d.schedule.is_none()) {
                    mapped("send.schedule-unlinked".into(), 1);
                }
                for prefix in ["send", "completion"] {
                    mapped(format!("{prefix}.{kind}"), 1);
                }
            }
        });
    });
    if !matches!(p.surface.as_str(), "" | "gui") {
        mapped("surface.non-gui".into(), 1);
    }
    // The eight required generic stacks have no effect without a font binding.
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
    let ended = p.sequences.iter().filter(|r| r.ended.is_some()).count();
    mapped("completion.sequences.ended".into(), ended);
    if let Some(router) = p.router {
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
    let fields_selected = p.handlers.iter().any(|h| {
        matches!(
            h.event,
            exact_plan::EventKind::Submit
                | exact_plan::EventKind::Focus
                | exact_plan::EventKind::Blur
        ) && lookup(&format!("handlers.event.{}", h.event.name())).is_some()
    });
    let nodes = p.nodes.len();
    let limit = exact_core::vm::VmBudget::default().mount_limit();
    mapped("nodes.empty-revision".into(), usize::from(nodes == 0));
    mapped("nodes.boot-budget".into(), nodes.saturating_sub(limit));
    for row in &p.derives {
        let alias = state::direct(p.code(row.body), Opcode::LoadSlot).map(SlotsId);
        if row.unsettled && row.owner.is_none() {
            scan.walk(p.code(row.body), |i| {
                if matches!(i.op, Opcode::LoadItem | Opcode::LoadIndex) {
                    mapped("derives.computed-or-scoped".into(), 1);
                }
            });
        } else if let Some(slot) = alias.filter(|_| !row.unsettled) {
            if p.slot(slot).ty != row.ty {
                mapped("derives.alias-type".into(), 1);
            }
        }
    }
    if code::derive_order::<DATA>(p).is_err() {
        mapped("derives.cycle".into(), 1);
    }
    if !p.regions.is_empty() {
        if let Err(reason) = shape
            .ok_or("regions.unlinked")
            .and_then(|check| check(p, styles, links.columns))
        {
            mapped(reason.into(), 1);
        }
    }
    let mut bindings = Vec::with_capacity(p.bindings.len());
    for b in p.bindings.iter() {
        let key = binding_name(&b);
        mapped(key.clone(), 1);
        if b.kind == BindingKind::Style && !b.written {
            mapped("style-binding.implied".into(), 1);
        }
        let rule = lookup(&key).or_else(|| columns::column(&b, links.columns));
        let mut constant = None;
        let mut computed_style = false;
        if let Some(rule) = rule {
            match scan.literal(p.code(b.expr)) {
                Ok(value) => {
                    constant = translate::binding(p, &b, rule, value, links);
                    if matches!(constant, Some(translate::Binding::Linked(..)))
                        && styles.and_then(|s| s.baked).is_none()
                    {
                        mapped("style-literal.unlinked".into(), 1);
                    }
                    if (matches!(rule, Lower::Paint(_))
                        && !matches!(constant, Some(translate::Binding::NoLayout))
                        || matches!(rule, Lower::PlaceholderColour))
                        && styles.and_then(|s| s.paint).is_none()
                    {
                        mapped("paint.unlinked".into(), 1);
                    }
                    if constant.is_none() {
                        mapped(format!("value.{key}"), 1);
                    }
                }
                Err(code::ExpressionError::Shape) => mapped("expression.literal-shape".into(), 1),
                Err(code::ExpressionError::Opcode(op)) => {
                    if matches!(
                        rule,
                        Lower::Property(support::Field::String(
                            exact_core::scene_delta::StringProperty::Href
                        ))
                    ) && code::closed_values(p, &b, |v| {
                        translate::href(v.as_str()?).then_some(())
                    })
                    .is_none()
                    {
                        mapped("value.prop.href".into(), 1);
                    }
                    let paint = matches!(rule, Lower::Paint(_));
                    computed_style = (rule.style().is_some() || paint)
                        && styles.and_then(|unit| unit.prepare(p, &b, paint)).is_some();
                    if !computed_style
                        && !matches!(rule, Lower::Property(_) | Lower::Column(..))
                        && exact_core_eval::supported_opcode(op)
                    {
                        mapped("style-binding.computed".into(), 1);
                    }
                }
            }
        }
        bindings.push((key, rule, constant, computed_style));
    }
    use exact_core::layout_seam::eligibility::{
        caption_gaps, paint_gaps, solver_gaps, tree_gaps, BindingUse, BoxKind, BoxStyle,
    };
    if links.layout.is_none() && needs_layout(p) {
        mapped("layout.container-unlinked".into(), 1);
    }

    let mut boxes = Vec::with_capacity(p.nodes.len());
    let mut children = vec![0usize; p.nodes.len()];
    for n in p.nodes.iter() {
        if let Some(parent) = n.parent {
            children[parent.0 as usize] += 1;
        }
    }
    // Native controls can restart inherited text metrics and alignment. A computed
    // declaration above one cannot use the ordinary text inheritance path.
    let mut control_ancestors = std::collections::BTreeSet::new();
    for (i, node) in p.nodes.iter().enumerate() {
        if matches!(
            catalog::name(catalog::NODES, node.node_type.into()),
            Some("Control" | "TextInput" | "Pressable")
        ) {
            let mut at = Some(exact_plan::NodesId(i as u32));
            while let Some(id) = at {
                if !control_ancestors.insert(id.0) {
                    break;
                }
                at = exact_core_regions::template::layout_parent(p, &p.node(id));
            }
        }
    }
    for (i, n) in p.nodes.iter().enumerate() {
        if control_ancestors.contains(&(i as u32))
            && n.bindings.iter().any(|id| {
                use exact_core::style_ir::StylePropId as P;
                let (_, rule, _, computed) = &bindings[id.0 as usize];
                *computed
                    && match rule.and_then(Lower::style) {
                        Some(
                            P::COLOR
                            | P::FONT_SIZE
                            | P::WEIGHT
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
                        && b.id == exact_kernel::PropId::NavigationKey as u16
                })
            })
            && n.bindings.iter().any(|id| {
                let b = p.binding(id);
                b.kind == BindingKind::Prop
                    && b.id == exact_kernel::PropId::SemanticTag as u16
                    && direct(p.code(b.expr), Opcode::Str).is_none()
                    && code::closed_values(p, &b, |v| (v.as_str()? != "header").then_some(()))
                        .is_none()
            })
        {
            mapped("layout.covered-header".into(), 1);
        }
        let key = ordinal("node", catalog::NODES, n.node_type.into());
        let text = matches!(lookup(&key), Some(Lower::Node(k)) if k.is_text());
        let name = catalog::name(catalog::NODES, n.node_type.into());
        mapped(key, 1);
        mapped("nodes.arm".into(), usize::from(n.arm.is_some()));
        mapped("nodes.surface".into(), usize::from(n.surface.is_some()));
        if clips.is_none() && sites::needs_clips(p, &n) {
            mapped("layout.clips-unlinked".into(), 1);
        }
        // The scene clips a node on both axes or neither.
        if name == Some("ScrollView") {
            let [x, y] = sites::axes(clips, p, &n);
            if x != y {
                mapped("layout.overflow-axis".into(), 1);
            }
        }
        // The core sizes no control mark; only a native button has its fixed face.
        if name == Some("Control") && !sites::button(p, &n) {
            mapped("layout.control-metrics".into(), 1);
        }
        // A pressable without a destination is a button box and one with a destination
        // a link: two layouts. One whose destination is computed is either at run time,
        // and the seam fixes a node's kind when it mounts.
        if name == Some("Pressable")
            && !sites::button_box(p, &n)
            && sites::literal_prop(p, &n, "href").is_none()
        {
            mapped("layout.button-table-item".into(), 1);
        }
        for h in n.handlers.iter().map(|id| p.handler(id)) {
            if fields_selected
                && name == Some("TextInput")
                && h.event == exact_plan::EventKind::Change
            {
                mapped("handlers.field-completion".into(), 1);
            }
            if matches!(
                h.event,
                exact_plan::EventKind::Submit
                    | exact_plan::EventKind::Focus
                    | exact_plan::EventKind::Blur
            ) && lookup(&format!("handlers.event.{}", h.event.name())).is_some()
                && (name != Some("TextInput")
                    || h.event == exact_plan::EventKind::Submit
                        && n.bindings.iter().map(|id| p.binding(id)).any(|b| {
                            b.kind == BindingKind::Prop
                                && catalog::name(catalog::PROPS, b.id) == Some("semanticTag")
                                && direct(p.code(b.expr), Opcode::Str)
                                    .is_none_or(|id| p.str(exact_plan::StrId(id)) == "textarea")
                        }))
            {
                mapped(format!("handlers.{}-target", h.event.name()), 1);
            }
        }
        let kind = BoxKind {
            plain_text: name == Some("Text")
                && n.bindings.iter().any(|id| {
                    matches!(bindings[id.0 as usize].2, Some(translate::Binding::Text(_)))
                }),
            text,
            button: sites::button(p, &n),
            button_box: sites::button_box(p, &n),
            control: name == Some("Control"),
            field: name == Some("TextInput"),
            image: name == Some("Image"),
        };
        let declarations = n.bindings.iter().map(|id| {
            let (key, rule, literal, _) = &bindings[id.0 as usize];
            let value = match literal {
                Some(translate::Binding::Style(_, v) | translate::Binding::Linked(_, v)) => {
                    Some(*v)
                }
                _ => None,
            };
            BindingUse {
                name: key,
                computed: matches!(rule, Some(Lower::Style(_) | Lower::Paint(_)))
                    .then_some(literal.is_none()),
                style: rule.and_then(|r| r.style()).map(|p| (p, value)),
                text: matches!(rule, Some(Lower::Property(support::Field::Text))),
                written: p.binding(id).written,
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
    paint_gaps(&boxes, layout_parent, |node| {
        // Along a chain of only children a positioned box has no box outside its
        // parent to lie under.
        if p.regions.is_empty() {
            let mut at = p.node(exact_plan::NodesId(node as u32)).parent;
            let mut depth = 0;
            while let Some(parent) = at {
                at = p.node(parent).parent;
                if at.is_some_and(|id| children[id.0 as usize] != 1) {
                    break;
                }
                if at.is_none() {
                    return;
                }
                depth += 1;
                if depth >= exact_core::layout_seam::MAX_LAYOUT_DEPTH {
                    break;
                }
            }
        }
        mapped("layout.positioned-paint-order".into(), 1)
    });
    caption_gaps(&boxes, layout_parent, |_| {
        mapped("layout.button-text-direction".into(), 1)
    });
    solver_gaps(&boxes, layout_parent, |key| mapped(key.into(), 1));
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
    if let Some(columns) = links.columns {
        (columns.admit)(p, &mut a);
    }
    Ok(a)
}

struct Sources<'a>(BTreeMap<&'a str, &'static str>);

/// A refused boot's detail: a solver's or the style's refusal by its public name, which the
/// host maps to its fix, and any other by its verdict.
pub(crate) fn boot_refused(e: exact_core::CoreVerdict) -> String {
    use exact_core::{CoreFault, CoreVerdict, RefusalCause};
    match e {
        CoreVerdict::Refused(RefusalCause::Fault(CoreFault::LayoutRefused(key))) => {
            key.key().into()
        }
        e => format!("core boot refused: {e:?}"),
    }
}

/// A resource or fetch declaration needs a work book independently of action bodies.
pub fn needs_data(plan: &Plan) -> bool {
    !plan.resources.is_empty() || !plan.fetches.is_empty()
}

/// The work book is also needed when a decoded action sends to an app source.
pub fn uses_data(plan: &Plan, used: &Counts) -> bool {
    needs_data(plan) || used.contains_key("opcode.Send")
}

impl<'a> Sources<'a> {
    fn new(p: &'a Plan) -> Self {
        let mut kinds = BTreeMap::new();
        for f in &p.fetches {
            kinds.insert(p.str(p.sources[f.source.0 as usize].name), "fetches");
        }
        for m in &p.modules {
            let kind = if m.live { "modules.live" } else { "modules" };
            kinds.insert(p.str(p.sources[m.source.0 as usize].name), kind);
        }
        Self(kinds)
    }

    fn kind<'b>(&self, source: &'b str) -> &'b str {
        if exact_plan::runner_owned_source(source) {
            source
        } else {
            self.0.get(source).copied().unwrap_or("sources")
        }
    }
}

/// Compile a complete admitted stateless plan to the core wire format with the
/// product's links. Root constraints are supplied by the host in 1/64 px.
pub fn translate(plan: &Plan, space: Constraints, links: Links) -> Result<Vec<u8>, String> {
    translate::with_support(
        plan,
        space,
        support::lookup,
        &mut code::Scan::default(),
        links,
    )
}

#[cfg(test)]
#[path = "../../core-link/src/style.rs"]
mod dynamic_style;
/// The dynamic loader's links, for this crate's own tests.
#[cfg(test)]
const DYNAMIC: Links = Links {
    style_column: Some(StyleColumn::Web),
    layout: Some(exact_core_layout::driver_all_without_inline),
    body: exact_core_eval::lower,
    run: Some(exact_core_eval::run),
    styles: Some(&StyleUnit {
        metric: Some(dynamic_style::metric),
        baked: Some(baked::prepare),
        paint: Some(&paint::BOUND),
        parse: dynamic_style::parse,
        bind: Some(bind_painted_style),
    }),
    routes: Some(ROUTES),
    regions: Some(KEYED_REGIONS),
    clips: Some(CLIPS),
    data: Some(SOURCES),
    fetches: None,
    theme: Some(THEME),
    columns: Some(&COLUMNS),
};
#[cfg(test)]
fn admit(plan: &Plan) -> Result<Admission, String> {
    DYNAMIC.admit(plan)
}
#[cfg(test)]
fn boot(plan: &Plan, session_id: u64, space: Constraints) -> Result<Session<'_>, String> {
    boot_selected(plan, session_id, space, "/", 0.0, DYNAMIC)
}
#[cfg(test)]
mod tests;
