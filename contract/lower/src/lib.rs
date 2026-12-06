//! Lowering: the typed, analyzed AST → a plan.
//!
//! @ref LLP 1004 D2 (tables and bytecode, byte-identically, in the kernel's
//! vocabulary) / D4 (a `resource` names a source and its arguments) / D6
//! (the corpus compares canonical bytes)
//!
//! Input: the type-checked expansion, where every component use is replaced by the used
//! component's view with its props substituted by the use's argument
//! expressions and its bound names renamed apart, so the plan has one
//! component and no prop table — a child component is a view over its props
//! (LLP 1004 D3 as scoped by analysis). **Tables**: shapes, slots, derives,
//! resources, actions, timers, then the view as nodes, regions, arms,
//! bindings, and handlers through the tag/attribute table ([`tags`]).
//! **Code**: every expression through one assembler ([`expr`]).
//!
//! Row order is source order everywhere, so two compilations of one source
//! are byte-identical.

#![forbid(unsafe_code)]
#![deny(missing_docs)]

mod alert_parts;
pub mod anatomy;
mod atoms;
mod box_transform;
mod bundled;
pub use bundled::image_svg_paths;
mod buttons;
mod cells;
mod class;
mod collection;
mod components;
pub use collection::check_collection_port;
mod color_profile;
mod contain;
mod containment;
mod control_roles;
pub mod controls;
pub mod dataset;
mod decorations;
mod disabled_look;
pub mod editor_grammar;
mod edits;
mod entry;
pub use entry::{
    lower, lower_all, lower_all_inline, lower_inline, lower_with_collection_port,
    lower_with_collection_port_captured, lower_with_collection_port_mapped, LoweredPlan,
};
mod error;
pub mod expr;
mod fetches;
mod fields;
mod font_axes;
mod fonts;
pub mod formats;
mod frames;
mod grouped;
mod handlers;
mod headings;
mod icon_svg;
pub mod icons;
mod identity;
mod images;
mod intersect;
mod keyframes;
mod lint;
mod live_time;
mod media;
mod menu_rows;
mod menus;
mod metrics;
mod module_sources;
pub mod motion;
mod native;
mod native_typed;
mod nodes;
mod origin;
mod overflow;
pub mod params;
mod popover_surface;
mod resource_args;
mod roles;
mod root_names;
mod routes;
mod row_look;
mod scale;
mod scroll_bounds;
mod selection;
mod shape_types;
mod sharing;
mod shorthands;
mod sites;
mod sounds;
mod spelling;
mod states;
mod stmts;
mod strings;
mod style_hosts;
pub mod style_names;
mod surface_signatures;
pub use surface_signatures::SurfaceType;
mod svg;
mod swipe_rows;
mod symbols;
mod tables;
mod tagged_enums;
pub mod tags;
pub mod termination;
mod theme;
mod timers;
mod tips;
mod tools;
mod type_tokens;
mod values;
pub mod var_tokens;
pub mod warning_rank;
pub use shorthands::style_values;
pub mod vocab;
mod warnings;
pub use dataset::{data_words, hatch_words};
pub(crate) use error::{err, err_one, next_local, operand};
pub use error::{LowerError, OPERAND_LIMIT};
pub use fields::Profile;
pub use identity::compiler_identity;
pub use lint::{lint, lint_unused};
use lint::{unknown_attr, unknown_tag};
pub use native::{is_module_tag, module_tags, names_tokens_outside_views};
pub use native_typed::{DeclaredView, DeclaredViews, EVENT_MARKER};
pub use selection::{AttributeArms, Selection};
pub use sites::{ButtonSite, CaptureSites, Declared, NodeSite, Origin, Sites, Written};
pub use states::PRESS_OPACITY_TO;
pub use swipe_rows::expand_row_deletes;
pub use theme::vocab as forma_vocab;

/// The base scale's names.
pub const BASE_SCALE: [&str; 9] = theme::packages::BASE;

/// A line of a design joined with its packages' (LLP 1121 D11): the
/// package design's index and its line in that file; none for the app's.
pub fn package_line(line: u32) -> Option<(usize, u32)> {
    theme::packages::band(line)
}

/// `design` (the app's, or none) with its packages' designs' tokens joined,
/// as the build folds them (LLP 1121 D11); what it refuses of them is the
/// build's to say.
pub fn with_package_designs(
    design: Option<exact_forma::Design>,
    packages: &[contract_syntax::DesignSource],
) -> Option<exact_forma::Design> {
    theme::packages::merge(design, packages).0
}

/// [`with_package_designs`], and what the build refuses of the packages'
/// designs before the fold (each at its line in its file).
pub fn join_package_designs(
    design: Option<exact_forma::Design>,
    packages: &[contract_syntax::DesignSource],
) -> (Option<exact_forma::Design>, Vec<LowerError>) {
    theme::packages::merge(design, packages)
}
/// What the build refuses of a folded joined design's package tokens: a
/// name, a pair or a dial that isn't theirs to name (LLP 1121 D11).
pub fn package_references(
    folding: &exact_forma::Folding,
    packages: &[contract_syntax::DesignSource],
    all: &[params::ParamToken],
    identities: &[String],
) -> Vec<LowerError> {
    theme::packages::references(folding, packages, all, identities)
}
/// Package `band`'s `line` as a joined design numbers it, and a message's
/// `line N` in a band as its file's line (LLP 1121 D11).
pub fn package_band_line(band: usize, line: u32) -> u32 {
    theme::packages::banded(band, line)
}

/// A message with each `line N` in a package's band as that file's line.
pub fn package_unband(message: &str) -> String {
    theme::packages::unband(message)
}
pub use termination::{
    termination_bounds, Assumptions, Bound, Input, Inputs, Site, SiteBound, LIST_STEP_LIMIT,
};
/// What a design is checked against (LLP 1121 D2): the schema's roles.
pub use theme::retained::{
    before_view, first_refusal, offer_design_scan, retention_only, take_design_scan,
    with_design_scan, DesignScan,
};
pub use theme::rows;
pub use theme::{retention, synthetic_candidates};
pub use warnings::{warnings, MAX_WARNINGS};

use contract_syntax::{Attr, Expr, File, FnDecl, Node, Owner, Span};
use contract_types::{Checked, Ref, Scope, Ty, Types};
use exact_kernel::{NodeType, StyleId};
use exact_plan::asm::Asm;
use exact_plan::builder::PlanBuilder;
use exact_plan::{
    ArmsId, BindingKind, BindingsRow, Code, EventKind, NodesId, Plan, RegionKind, StacksId,
    TypeKind, TypesId, Value,
};
use std::collections::BTreeMap;
use std::path::Path;

/// A row the compiler implies, which no author wrote (LLP 1115.000 D2): a
/// tag's fixed row, a heading's style, a sheet's row, one derived from
/// another. Whether a row is written is said where it is emitted, never
/// worked out afterwards: an attribute's row takes [`Attr::written`].
pub(crate) const IMPLIED: bool = false;

/// A style row, `written` when its author wrote it on this node.
pub(crate) fn style_row(id: StyleId, expr: Code, written: bool) -> BindingsRow {
    let (kind, id) = (BindingKind::Style, id as u16);
    BindingsRow {
        kind,
        id,
        expr,
        written,
    }
}

/// A prop row, `written` as a style row is.
pub(crate) fn prop_row(id: exact_kernel::PropId, expr: Code, written: bool) -> BindingsRow {
    let (kind, id) = (BindingKind::Prop, id as u16);
    BindingsRow {
        kind,
        id,
        expr,
        written,
    }
}

pub(crate) struct Lowerer<'a> {
    authored_choices: Option<selection::Authored<'a>>,
    pub b: PlanBuilder,
    pub theme: Vec<theme::ThemeEntry>,
    inherited_dials: Vec<(String, exact_forma::Kind)>,
    sites: Option<Sites>,
    origin: Option<&'a mut origin::Origin>,
    text_styles: Option<&'a mut warnings::TextStyles>,
    pub types: &'a Types,
    sharing: sharing::Sharing<'a>,
    pub root: &'a contract_syntax::Component,
    pub canvas_targets: std::collections::BTreeSet<String>,
    pub ty_ids: BTreeMap<String, TypesId>,
    pub slots: Vec<exact_plan::SlotsId>,
    pub derives: Vec<exact_plan::DerivesId>,
    pub resources: Vec<exact_plan::ResourcesId>,
    pub mutations: Vec<exact_plan::MutationsId>,
    /// Each mutation's `option<T>` slot, by mutation index.
    pub mutation_slots: Vec<exact_plan::SlotsId>,
    /// The root's states (`Ok`) and mutations (`Err`) by name ([`root_names`]).
    pub(crate) slot_names: std::collections::HashMap<&'a str, Result<usize, usize>>,
    pub(crate) action_names: std::collections::HashMap<&'a str, usize>,
    pub(crate) mutation_names: std::collections::HashMap<&'a str, usize>,
    pub(crate) source_params: BTreeMap<String, Vec<Ty>>,
    /// Each declared source whose request names a kept secret, with the first it names: a
    /// resource of one cannot say `keep` (LLP 1162.000 D2).
    pub(crate) source_secrets: BTreeMap<String, String>,
    pub actions: Vec<exact_plan::ActionsId>,
    /// The file's `style` declarations, by name (LLP 1017 P6).
    pub styles: BTreeMap<String, Vec<Attr>>,
    omitted_styles: BTreeMap<String, Vec<Attr>>,
    /// Literal decoration rows and the aliases visible to each source file.
    pub decorations: BTreeMap<String, serde_json::Value>,
    pub decoration_scopes: BTreeMap<u32, Vec<(String, String)>>,
    /// The `atom` declarations by name, and the aliases each source file sees
    /// (LLP 1045.000 D3).
    pub(crate) atoms: BTreeMap<String, atoms::Declared>,
    pub atom_scopes: BTreeMap<u32, Vec<(String, String)>>,
    /// The `keyframes` declarations, by name, with what each animates (LLP 1055 D5).
    pub keyframes: BTreeMap<String, Vec<exact_motion::Property>>,
    /// The file's `fn` declarations, by name, expanded inline at each call
    /// (LLP 1017 P5), each with its body's repeated calls bound once.
    pub fns: BTreeMap<&'a str, (&'a FnDecl, &'a Expr)>,
    /// The arm each region arm lowered to, by the inliner's tag and arm
    /// index, with the scope in force inside it: what a lifted child state
    /// owned by that arm is initialized in (LLP 1017 P4c).
    pub arm_scopes: BTreeMap<(u32, u8), (exact_plan::ArmsId, Scope)>,
    /// Every generic and declared family name to its stack id.
    pub font_stacks: BTreeMap<String, StacksId>,
    /// Declared families, for the literal weight/style synthesis diagnostic.
    declared_fonts: BTreeMap<String, DeclaredFont>,
    /// Each font file whose faces' weights `declare_fonts` read from it, as
    /// it was then (the design server's write check, `theme::rows`).
    font_files: Vec<theme::rows::FontFile>,
    /// How many `fn` bodies are being expanded right now (a guard; the type
    /// pass already refuses a cycle).
    pub fn_depth: u32,
    /// Tags' fixed row values already built (`Lowerer::fixed`).
    fixed: BTreeMap<(bool, &'static str), Code>,
    /// Refusals so far: an element or attribute that fails is recorded and
    /// its siblings are lowered anyway.
    errors: Vec<LowerError>,
    /// The locale slot, once a `t` call made it (LLP 1060 D4).
    locale: Option<exact_plan::SlotsId>,
    /// The format locale's slot, once the first localized formatter's call
    /// decided it: `Some(None)` when no table formats otherwise than `en`
    /// (LLP 1054.000.003 D6).
    format: Option<Option<exact_plan::SlotsId>>,
    /// Every key a `t` call names, the only ones baked.
    texts_used: std::collections::BTreeSet<String>,
    /// The surface the plan is for: a terminal entry's block link is not tinted.
    profile: Profile,
    /// Each native button named as a part with the `control` group (LLP
    /// 1139 D6), by its node's span: one lowering draws as a bare box is
    /// refused where it is lowered, in its instance's context.
    pub(crate) control_parts: Vec<anatomy::ControlPart>,
    /// Each library `button` with a control's role, refused where it is drawn
    /// as a bare box (LLP 1139 D6).
    pub(crate) library_buttons: Vec<LowerError>,
    /// Each node named as a part, by its span, with the part's name: the
    /// source map's (LLP 1139 D5).
    pub(crate) part_names: Vec<(Span, String)>,
    /// Each element of an exported library component's own view, by its
    /// span, with the component's identity: the source map's (LLP 1139 D5).
    pub(crate) library_nodes: Vec<(Span, String)>,
    /// How many `svg` elements enclose the node being lowered: `text`
    /// inside one is SVG text, outside a box (LLP 1055.000 D11).
    pub(crate) svg_depth: u32,
    /// The node's parent is a `div` (`view`, `column`, `row`) in a `dl`: one of its groups.
    pub(crate) in_dl_group: bool,
    /// The element whose attributes are lowered has element children, which
    /// inherit its text rows (stage 6 C: no type token that varies there).
    pub(crate) element_children: bool,
    /// How many element levels below the node being lowered a list's rows
    /// are: 1 says it is one (LLP 1121 D8, `ElementStep::rows`).
    pub(crate) row_depth: u8,
    /// Whether the enclosing element contains its exclusions (LLP 1043.000).
    parent_positioned: bool,
    /// The element whose children are being lowered, through any region arms between (an arm's root has no plan
    /// parent): the node a site is placed under, as a page's tree has it (`NodeSite::parent`, stage 15 D3).
    site_parent: Option<u32>,
    parent_bounded_column: bool,
    parent_stacks: bool,
    parent_horizontal_flex: Option<bool>,
    /// Where a native button may not be, from the nearest ancestor that says.
    pub(crate) button_context: Option<&'static str>,
    /// Whether the element being lowered is a popover's direct child.
    pub(crate) popover_child: bool,
    /// Where the element being lowered sits relative to a navigation root.
    nav_place: routes::NavPlace,
    /// Declarative `routes` metadata for implicit navigation IR synthesis (LLP 1212 D2/D3).
    declared_routes: Option<routes::DeclaredRoutesMeta>,
    /// Active stack loop entry variable when lowering direct children of `for e in stack(nav)`.
    route_entry_var: Option<String>,
    /// Active route arm name when lowering `if e.name == "<route>"` inside a route stack loop.
    route_arm_name: Option<String>,
    host_transforms: std::collections::BTreeSet<(Span, u32)>,
    pub(crate) components: components::Compiled<'a>,
}

#[derive(Debug, Clone, PartialEq)]
struct DeclaredFont {
    stack: StacksId,
    /// Each face's heaviest weight (a variable face's range reaches it) and
    /// whether it is italic.
    faces: Vec<(u16, bool)>,
}

#[derive(Debug, Clone)]
struct FontUse {
    font: DeclaredFont,
    /// `None` when `font-style` computes and the compiler cannot inspect it.
    italic: Option<bool>,
}

/// At most this many refusals from one lowering.
pub const MAX_REFUSALS: usize = 20;

impl From<LowerError> for Vec<LowerError> {
    fn from(e: LowerError) -> Self {
        vec![e]
    }
}

#[rustfmt::skip] // Keep cfg-only hooks from moving linked panic locations.
fn lower_with_sites(
    checked: &Checked<'_>,
    asset_root: Option<&Path>,
    capture: CaptureSites,
    profile: Profile,
    text_styles: Option<&mut warnings::TextStyles>,
    origin: Option<&mut origin::Origin>,
    selective: Option<&components::Prepared>,
    #[cfg(test)] svg_meter: Option<&mut sharing::SvgFold>,
) -> Result<(Plan, Option<Sites>), Vec<LowerError>> {
    // An earlier compile's targets and roles go first: lowering may stop
    // before the design is read, and the warnings still run.
    control_roles::unlowered();
    let Checked {
        file,
        types,
        expanded: full_ex,
    } = checked;
    let ex = selective.map_or(full_ex, |(ex, _, _)| ex);
    let root = &ex.root;
    let is_fn = |name: &str| file.fns.iter().any(|f| f.name == name);
    let shared: Vec<Expr> = file
        .fns
        .iter()
        .map(|f| contract_syntax::share_calls(&f.body, &is_fn))
        .collect();
    let mut l = Lowerer {
        authored_choices: (capture == CaptureSites::Selection).then(|| selection::Authored::new(file)),
        b: PlanBuilder::new(exact_kernel::SCHEMA_DIGEST, compiler_identity()),
        theme: Vec::new(),
        inherited_dials: Vec::new(),
        sites: capture.is_mapped().then(|| Sites::declared(file, full_ex, capture)),
        text_styles,
        origin,
        types,
        sharing: sharing::Sharing::new(ex),
        root,
        canvas_targets: file
            .components
            .iter()
            .flat_map(|c| stmts::canvas_targets(&c.view))
            .collect(),
        ty_ids: BTreeMap::new(),
        slots: Vec::new(),
        derives: Vec::new(),
        resources: Vec::new(),
        mutations: Vec::new(),
        mutation_slots: Vec::new(),
        slot_names: root_names::slots(root),
        action_names: root_names::first(root.actions.iter().map(|a| a.name.as_str())),
        mutation_names: root_names::first(root.mutations.iter().map(|m| m.name.as_str())),
        source_params: BTreeMap::new(),
        source_secrets: BTreeMap::new(),
        actions: Vec::new(),
        styles: BTreeMap::new(),
        omitted_styles: BTreeMap::new(),
        decorations: BTreeMap::new(),
        decoration_scopes: file.decoration_scopes.clone(),
        atoms: BTreeMap::new(),
        atom_scopes: file.atom_scopes.clone(),
        keyframes: BTreeMap::new(),
        fns: file
            .fns
            .iter()
            .zip(&shared)
            .map(|(f, body)| (f.name.as_str(), (f, body)))
            .collect(),
        fn_depth: 0,
        svg_depth: 0,
        in_dl_group: false,
        element_children: false,
        row_depth: 0,
        parent_positioned: true,
        site_parent: None,
        parent_bounded_column: false,
        parent_stacks: true,
        parent_horizontal_flex: Some(false),
        button_context: None,
        popover_child: false,
        nav_place: Default::default(),
        declared_routes: routes::DeclaredRoutesMeta::from_file(file),
        route_entry_var: None,
        route_arm_name: None,
        host_transforms: Default::default(),
        arm_scopes: BTreeMap::new(),
        font_stacks: BTreeMap::new(),
        declared_fonts: BTreeMap::new(),
        font_files: Vec::new(),
        fixed: BTreeMap::new(),
        errors: Vec::new(),
        locale: None,
        format: None,
        texts_used: Default::default(),
        profile,
        control_parts: Vec::new(),
        library_buttons: Vec::new(),
        part_names: Vec::new(),
        library_nodes: Vec::new(),
        components: components::Compiled::default(),
    };
    // A refusal that stops lowering is said after those collected before it
    // (a refused token, then a statement no plan can hold), never in their
    // place.
    #[cfg(test)] if let Some(meter) = &svg_meter { l.sharing.svg_fold.clone_seed = meter.clone_seed; }
    let lowered = lower_body(
        &mut l,
        checked,
        ex,
        selective.map(|(_, c, e)| (c.as_slice(), e)),
        asset_root,
    );
    #[cfg(test)] if let Some(meter) = svg_meter { *meter = std::mem::take(&mut l.sharing.svg_fold); }
    match lowered {
        Ok(()) => {
            let mut plan = std::mem::take(&mut l.b).finish().map_err(|e| LowerError {
                id: "lower-invalid-plan",
                message: format!("{e:?}"),
                span: root.span,
            })?;
            // LLP 1101.003 D9: the plan says which medium it was written for.
            plan.surface = match profile {
                Profile::Terminal => "terminal",
                Profile::Web => "gui",
            }
            .into(); #[cfg(exact_layout_trial)] layout_trial::finish(&mut plan, asset_root).map_err(|message| LowerError { id: "lower-layout-trial", message, span: root.span })?;
            l.selection_program(&plan, file)?;
            Ok((plan, l.sites))
        }
        Err(fatal) => {
            let mut all = std::mem::take(&mut l.errors);
            for e in fatal {
                if !all
                    .iter()
                    .any(|o| o.id == e.id && o.span == e.span && o.message == e.message)
                {
                    all.push(e);
                }
            }
            all.truncate(MAX_REFUSALS);
            Err(all)
        }
    }
}

/// [`lower_with_sites`]'s declarations, bodies and view into `l`, for its
/// plan: a refusal of its own as `Err`, those collected left in `l.errors`
/// (an empty `Err` when only those stop it).
fn lower_body<'a>(
    l: &mut Lowerer<'a>,
    checked: &'a Checked<'a>,
    ex: &'a contract_syntax::Expanded,
    compiled: Option<(&'a [contract_syntax::Component], &BTreeMap<String, bool>)>,
    asset_root: Option<&Path>,
) -> Result<(), Vec<LowerError>> {
    let Checked {
        file,
        types,
        expanded: full_ex,
    } = checked;
    let root = &ex.root;
    let root_types = &types.components[0];
    l.declare_fonts(file, asset_root)?;
    l.declare_sounds(file, asset_root)?;
    // Bound before any style is parsed, the profiles first: an entry may be
    // a profile's colour.
    let _profiles = l.declare_color_profiles(file);
    let _theme = l.declare_theme(
        file,
        root,
        names_tokens_outside_views(file, root_types),
        asset_root,
    );
    // The design server's build: what it reads is known (`retention_only`).
    if theme::retained::stops_at_retention() {
        return Err(Vec::new());
    }
    if theme::retained::stops_at_refusal() && !l.errors.is_empty() {
        return Err(Vec::new());
    }
    l.declare_decorations(file)?;
    l.declare_atoms(file)?;
    // Styles: rows only, literal only (the parser holds the second), by name.
    for s in &file.styles {
        for a in &s.attrs {
            // A state part's row is checked as the row it is; `:active`
            // targets resolve directly, and which rows a state takes is the
            // fold's (`states`, LLP 1121 D8).
            let target = if a.name == states::PRESS_OPACITY_TO {
                None
            } else {
                tags::attr_valued(&a.name, &a.value).or_else(|| {
                    contract_syntax::state::state_of(&a.name)
                        .filter(|(_, row)| *row != states::PRESS_OPACITY_TO)
                        .and_then(|(_, row)| tags::attr_valued(row, &a.value))
                })
            };
            let hidden_press_opacity = contract_syntax::state::state_of(&a.name)
                .map_or(a.name.as_str(), |(_, row)| row)
                == states::PRESS_OPACITY_TO;
            match target {
                Some(tags::AttrTarget::Styles(_) | tags::AttrTarget::Flex | tags::AttrTarget::Shorthand) => {}
                Some(tags::AttrTarget::Prop(p)) if p.styleable() => {} // LLP 1069.011 D12, 1081 Q3
                // A list's projection, chosen when the view compiles from its class's rows
                // with its own; `grouped::style` keeps it to a `list` after the expansion.
                Some(tags::AttrTarget::Prop(exact_kernel::PropId::ListStyle)) => {}
                Some(_) => l.errors.push(LowerError {
                    id: "lower-style-attr",
                    message: format!(
                        "`{}` cannot be in `style {}`: a style holds style rows and styleable props (`backgroundMaterial`, `glassGroup`, `buttonStyle`, a list's `listStyle`) only — no `testId`, no handlers, no other props",
                        a.name, s.name
                    ),
                    span: a.span,
                }),
                None => {
                    let hint = hidden_press_opacity
                        .then(|| "; the press's opacity is `opacity` in an `:active` part (LLP 1121 D8)".to_string())
                        .or_else(|| fields::placeholder_hint(&a.name))
                        .or_else(|| lint::css_hint(&a.name))
                        .or_else(|| tags::renamed(&a.name).map(|n| {
                            if n.starts_with(":active ") { lint::active_migration_hint(&a.name, n) }
                            else { format!("; `{}` is spelled `{n}` here", a.name) }
                        }))
                        .or_else(|| tags::similar_attr(&a.name, true).map(|n| format!("; did you mean `{n}`?")))
                        .unwrap_or_default();
                    l.errors.push(LowerError {
                        id: "lower-unknown-attr",
                        message: format!("`style {}` has no attribute `{}`{hint}", s.name, a.name),
                        span: a.span,
                    });
                }
            }
        }
        let capture = l
            .sites
            .as_ref()
            .is_some_and(|sites| sites.capture_omissions);
        let (kept, omitted) = l.partition_inherited(&s.attrs, capture);
        if omitted.is_empty() {
            l.omitted_styles.remove(&s.name);
        } else {
            l.omitted_styles.insert(s.name.clone(), omitted);
        }
        if l.styles.insert(s.name.clone(), kept).is_some() {
            l.errors.push(LowerError {
                id: "lower-style-duplicate",
                message: format!("`style {}` is declared twice", s.name),
                span: s.span,
            });
        }
    }
    // Each component's parts and the rows its classes bring them (LLP 1139 D2).
    l.check_anatomy(file);
    let refused = l.declare_keyframes(file);
    l.errors.extend(refused);
    l.declare_shapes(file)?;
    l.declare_origin()?;
    // Ids for every declaration before any body, so bodies may reference any
    // of them; each starts with the one placeholder body its own replaces.
    let placeholder = l.b.constant(&Value::Unit);
    for (i, s) in root.states.iter().enumerate() {
        let ty = l.ty_id(&root_types.slots[i])?;
        let id = l.b.slot(&s.name, ty, placeholder);
        l.b.set_slot_persist(id, root.persists(&s.name));
        l.slots.push(id);
    }
    l.declare_routes(file);
    for (i, d) in root.derives.iter().enumerate() {
        let ty = l.ty_id(&root_types.derives[i])?;
        let id = l.b.derive(&d.name, ty, placeholder);
        l.derives.push(id);
    }
    for (i, r) in root.resources.iter().enumerate() {
        let ty = l.ty_id(&root_types.resources[i])?;
        let id = l.b.resource(&r.name, &r.source, &[], ty, None);
        if r.transient {
            l.b.set_resource_transient(id);
        }
        l.resources.push(id);
    }
    l.declare_module_sources(file, root_types, &full_ex.root.view)?;
    // A mutation is a slot of `option<T>`, `none` at boot, plus its row.
    for (i, m) in root.mutations.iter().enumerate() {
        let t = l.ty_id(&root_types.mutations[i])?;
        let ot = l.b.option(t);
        let init = l.b.constant(&Value::Option(None));
        let slot = l.b.slot(&m.name, ot, init);
        let id = l.b.mutation(&m.name, slot, t);
        l.mutation_slots.push(slot);
        l.mutations.push(id);
        // @ref LLP 1054.000.000 D1 — the type check named only resources.
        let refreshes: Vec<_> = m
            .refreshes
            .iter()
            .map(|(name, _)| {
                l.resources[root.resources.iter().position(|r| &r.name == name).unwrap()]
            })
            .collect();
        if !refreshes.is_empty() {
            l.b.mutation_refreshes(id, &refreshes);
        }
    }
    for (i, a) in root.actions.iter().enumerate() {
        let params: Vec<(String, TypesId)> = a
            .params
            .iter()
            .enumerate()
            .map(|(pi, p)| Ok((p.name.clone(), l.ty_id(&root_types.actions[i][pi])?)))
            .collect::<Result<_, LowerError>>()?;
        let params_ref: Vec<(&str, TypesId)> =
            params.iter().map(|(n, t)| (n.as_str(), *t)).collect();
        // @ref LLP 1035.005.000 D1 — the VM's allowlist is exactly what the
        // body assigns or sends through every branch, in slot order.
        let mut writes: Vec<_> = a.effects().iter().map(|e| l.slot_named(e.target)).collect();
        writes.sort_unstable_by_key(|slot| slot.0);
        writes.dedup();
        let id = l.b.action(&a.name, &params_ref, &writes, placeholder);
        l.actions.push(id);
    }
    // Bodies.
    let scope = types.component_scope(root, root_types);
    l.sharing.root_scope = scope.clone();
    for (i, s) in root.states.iter().enumerate() {
        if ex.owners[i] == Owner::Root && !(i == 0 && file.routes.is_some()) {
            let code = l.expr_code(&s.expr, &scope, 0)?;
            l.b.set_slot_init(l.slots[i], code);
        }
    }
    for (i, d) in root.derives.iter().enumerate() {
        let code = l.expr_code(&d.expr, &scope, 0)?;
        l.b.set_derive_body(l.derives[i], code);
    }
    l.resource_args(root, &scope)?;
    // @ref LLP 1048.003 D6 — a declared placeholder is a row of its own,
    // after every authored row; its arguments read no state.
    for (i, r) in root.resources.iter().enumerate() {
        let Some(p) = &r.placeholder else { continue };
        // @ref LLP 1054.000.002 D3 — `empty(…)` rides the resource's row.
        if p.source == contract_types::placeholder::EMPTY {
            let value = contract_types::placeholder::materialize(
                &root_types.resources[i],
                &p.args,
                &l.types.shapes,
                &r.name,
                p.span,
            )
            .map_err(|errors| LowerError {
                id: errors[0].id,
                message: errors[0].message.clone(),
                span: errors[0].span,
            })?;
            l.b.set_resource_placeholder_value(l.resources[i], &value);
            continue;
        }
        let ty = l.ty_id(&root_types.resources[i])?;
        let mut args = Vec::new();
        for a in &p.args {
            args.push(l.expr_code(a, &Scope::default(), 0)?);
        }
        let row =
            l.b.resource(&format!("{}#else", r.name), &p.source, &[], ty, None);
        let range = l.b.args(&args);
        l.b.set_resource_args(row, range);
        l.b.set_resource_placeholder(l.resources[i], row);
    }
    l.compile_route_guards(file, &scope)?;
    for (i, a) in root.actions.iter().enumerate() {
        let mut inner = scope.clone();
        let mut params = Vec::with_capacity(a.params.len());
        for (pi, p) in a.params.iter().enumerate() {
            let at: u16 = operand(pi, p.span, |most| {
                format!("parameter `{}` is number {pi} of action `{}`, past {most}, the last an instruction reads: pass a record instead", p.name, a.name)
            })?;
            let ty = root_types.actions[i][pi].clone();
            params.push((p.name.clone(), Ref::Param(u32::from(at)), ty));
        }
        inner.push(params);
        let mut asm = Asm::new();
        let mut locals = 0u16;
        let first = l.sites.as_ref().map_or(0, |s| s.writes.len());
        if let Some(origin) = &mut l.origin {
            origin.set_action(l.actions[i]);
        }
        l.block(&mut asm, &a.body, &inner, &mut locals)?;
        let code = l.b.code(asm);
        if let Some(sites) = &mut l.sites {
            for (pc, _) in &mut sites.writes[first..] {
                *pc |= u64::from(l.actions[i].0) << 32;
            }
        }
        l.b.set_action_body(l.actions[i], code);
    }
    for (i, m) in root.mutations.iter().enumerate() {
        let mode = match m.mode {
            contract_syntax::MutationMode::Newest => exact_plan::MutationMode::Newest,
            contract_syntax::MutationMode::Queue => exact_plan::MutationMode::Queue,
            contract_syntax::MutationMode::Parallel => exact_plan::MutationMode::Parallel,
        };
        l.b.set_mutation_mode(l.mutations[i], mode);
        if let Some((name, _)) = &m.then {
            let action = l.actions[l.action_names[name.as_str()]];
            l.b.set_mutation_then(l.mutations[i], action);
        }
    }
    // Each module event the root hears, and the action it runs (LLP 1133.004 D6).
    for m in &file.modules {
        let Some(name) = &m.handler else { continue };
        let Some(&i) = l.action_names.get(name.as_str()) else {
            continue;
        };
        l.b.module_event(
            (&m.extension, &m.package),
            &m.declared,
            l.actions[i],
            &m.raised,
            m.hold,
            m.budget,
        );
    }
    l.tools(file)?;
    l.timers(&root.tasks, &scope)?;
    l.sequences(&root.sequences, &scope)?;
    // The view, inlined (by `expand`, above).
    let view = &root.view;
    if view.is_empty() {
        return Err(err_one(
            "lower-one-root",
            "the view is empty: the root view is exactly one node",
            root.span,
        ));
    }
    if view.len() != 1 {
        // LLP 1116.018: a message that names no edit lets a repair regroup
        // the screen and drop what does not fit; this one keeps every node.
        let names: Vec<String> = view
            .iter()
            .map(|n| match n {
                Node::Element { tag, .. } => format!("`{tag}`"),
                Node::Use { name, .. } => format!("`{name}`"),
                _ => "a region".into(),
            })
            .collect();
        return Err(err_one(
            "lower-one-root",
            format!(
                "wrap the view's {} top-level nodes ({}) in one `column` to stack them, or one `row` to put them side by side, each node unchanged under it: the root view is exactly one node",
                view.len(),
                names.join(", ")
            ),
            view.get(1).map_or(root.span, Node::span),
        ));
    }
    if !matches!(view[0], Node::Element { .. }) {
        return Err(err_one(
            "lower-root-region",
            "the root of a view is a node; an `if`, `for`, or `match` cannot be the root (LLP 1010 §1: a keyed root could not reorder) — put it inside a `column` or a `main`",
            view[0].span(),
        ));
    }
    if theme::retained::stops_before_view() {
        return Err(Vec::new());
    }
    l.host_transforms = tags::host_transform_recipients(l, view);
    if let Some((called_comps, eligible)) = compiled {
        l.declare_component_defs(called_comps, eligible, &full_ex.instances)?;
    }
    l.nodes(view, None, None, &scope, 0, None)?;
    if !l.errors.is_empty() {
        // Row slots name regions a refused element may not have lowered.
        return Err(Vec::new());
    }
    // Child state (LLP 1017 P4c): each lifted state is initialized where its
    // instance is created — in its owning arm's scope, now that the arms
    // exist, or, for a use outside every region, at the boot render.
    for (i, owner) in ex.owners.iter().enumerate() {
        l.sharing.instance = ex.state_instances[i];
        let state = &root.states[i];
        match *owner {
            Owner::Root => {}
            Owner::Instance => {
                let init = l.expr_code(&state.expr, &scope, 0)?;
                l.b.set_slot_init(l.slots[i], init);
                l.b.set_slot_late(l.slots[i]);
            }
            Owner::Arm { tag, arm } => {
                let (id, arm_scope) =
                    l.arm_scopes
                        .get(&(tag, arm))
                        .cloned()
                        .ok_or_else(|| LowerError {
                            id: "lower-row-slot",
                            message: format!(
                                "child state `{}` names a region that was not lowered",
                                state.name
                            ),
                            span: state.span,
                        })?;
                l.sharing.arm = Some(id);
                let init = l.expr_code(&state.expr, &arm_scope, 0)?;
                l.sharing.arm = None;
                l.b.set_slot_init(l.slots[i], init);
                l.b.set_slot_owner(l.slots[i], id);
            }
        }
    }
    l.lower_component_bodies()?;
    l.bake_texts()?;
    // A refusal said after the elements' (none yet): never a plan beside it.
    if !l.errors.is_empty() {
        return Err(Vec::new());
    }
    // @ref LLP 1121 D10 — the icons a computed source may name.
    for icon in icons::kept() {
        l.b.icon(&icon.name, &icon.sf, &icon.view_box, &icon.path, &icon.svg);
    }
    Ok(())
}

impl<'a> Lowerer<'a> {
    /// The plan type id for a checked type.
    pub(crate) fn ty_id(&mut self, t: &Ty) -> Result<TypesId, LowerError> {
        Ok(match t {
            Ty::Number => self.b.primitive(TypeKind::Number),
            Ty::String => self.b.primitive(TypeKind::String),
            Ty::Enum(values) => self.b.string_enum(values),
            Ty::Id(_, contract_syntax::IdCarrier::Number) => self.b.primitive(TypeKind::Number),
            Ty::Id(_, contract_syntax::IdCarrier::String) => self.b.primitive(TypeKind::String),
            Ty::TaggedEnum(name) => tagged_enums::enum_ty_id(self, name)?,
            Ty::Bool => self.b.primitive(TypeKind::Bool),
            Ty::Unit => self.b.primitive(TypeKind::Unit),
            Ty::Option(inner) => {
                let e = self.ty_id(inner)?;
                self.b.option(e)
            }
            Ty::List(inner) | Ty::BoundedList(inner, _) => {
                let e = self.ty_id(inner)?;
                self.b
                    .list_with_maximum(e, t.list_maximum().and_then(std::num::NonZeroU32::new))
            }
            Ty::Record(name) => {
                if let Some(id) = self.ty_ids.get(name) {
                    return Ok(*id);
                }
                let fields = self.types.shapes.map.get(name).cloned().unwrap_or_default();
                let mut resolved = Vec::new();
                for (fname, fty) in &fields {
                    resolved.push((fname.clone(), self.ty_id(fty)?));
                }
                let refs: Vec<(&str, TypesId)> =
                    resolved.iter().map(|(n, t)| (n.as_str(), *t)).collect();
                let id = self.b.record(name, &refs);
                self.ty_ids.insert(name.clone(), id);
                id
            }
            Ty::Action(_) | Ty::Unknown => {
                return err(
                    "lower-unlowerable-type",
                    format!("`{t}` has no plan type"),
                    Span::default(),
                )
            }
        })
    }
    /// A tag's fixed row value as a constant body, built once per compile.
    fn fixed(&mut self, style: bool, value: &'static str) -> Code {
        if let Some(code) = self.fixed.get(&(style, value)) {
            return *code;
        }
        // A fixed style is an enum's name or a number in points.
        let v = match value.parse::<f64>() {
            Ok(n) if style => Value::Number(n),
            _ => Value::str(value),
        };
        let code = self.b.constant(&v);
        self.fixed.insert((style, value), code);
        code
    }

    pub(crate) fn expr_code(
        &mut self,
        e: &Expr,
        scope: &Scope,
        locals: u16,
    ) -> Result<Code, LowerError> {
        self.typed_code(e, scope, locals).map(|(code, _)| code)
    }

    /// A code body and the type of the value it leaves.
    pub(crate) fn typed_code(
        &mut self,
        e: &Expr,
        scope: &Scope,
        locals: u16,
    ) -> Result<(Code, Ty), LowerError> {
        let mut asm = Asm::new();
        let mut locals = locals;
        let ty = expr::compile(self, &mut asm, e, scope, &mut locals)?;
        Ok((self.b.code(asm), ty))
    }

    /// Lower sibling nodes under (`parent`, `arm`); `parent_tag` is the
    /// nearest enclosing element's tag (a region does not change it).
    #[allow(clippy::too_many_arguments)]
    fn node(
        &mut self,
        n: &Node,
        parent: Option<NodesId>,
        arm: Option<ArmsId>,
        order: u32,
        scope: &Scope,
        locals: u16,
        parent_tag: Option<&str>,
        svg_limit: Option<keyframes::Limit>,
    ) -> Result<(), LowerError> {
        match n {
            Node::Element { .. } => {
                let step = self
                    .prepare_element(n, parent, arm, order, scope, locals, parent_tag)
                    .map_err(|e| native::name_the_fix(n, e))?;
                self.svg_depth += step.enters as u32;
                let parent_positioned =
                    std::mem::replace(&mut self.parent_positioned, step.positioned);
                let new_button_context = step.button_context.or(self.button_context);
                let button_context =
                    std::mem::replace(&mut self.button_context, new_button_context);
                let popover_child = std::mem::replace(&mut self.popover_child, step.popover_child);
                let bounded = std::mem::replace(&mut self.parent_bounded_column, step.bounded);
                let stacks = std::mem::replace(&mut self.parent_stacks, step.stacks);
                let nav_place = std::mem::replace(&mut self.nav_place, step.nav_place);
                let parent_axis =
                    std::mem::replace(&mut self.parent_horizontal_flex, step.horizontal_flex);
                // A grouped list's rows are its sections' group's (a
                // `column`), not a header's or footer's text.
                let below = match step.rows {
                    0 if self.row_depth == 2 && step.tag != "column" => 0,
                    0 => self.row_depth.saturating_sub(1),
                    n => n,
                };
                let row_depth = std::mem::replace(&mut self.row_depth, below);
                let site_parent = self.site_parent.replace(step.id.0);
                let group = parent_tag == Some("dl") && tables::is_div(step.tag);
                let in_dl_group = std::mem::replace(&mut self.in_dl_group, group);
                let route_entry_var = self.route_entry_var.take();
                let lowered = self.nodes(
                    step.children.as_ref(),
                    Some(step.id),
                    arm,
                    scope,
                    locals,
                    Some(step.tag),
                );
                self.route_entry_var = route_entry_var;
                self.site_parent = site_parent;
                self.in_dl_group = in_dl_group;
                self.parent_horizontal_flex = parent_axis;
                self.nav_place = nav_place;
                self.row_depth = row_depth;
                self.parent_bounded_column = bounded;
                self.parent_stacks = stacks;
                self.button_context = button_context;
                self.popover_child = popover_child;
                self.parent_positioned = parent_positioned;
                self.svg_depth -= step.enters as u32;
                lowered
            }
            Node::Use {
                name, args, span, ..
            } => self.lower_component_use(name, args, *span, parent, arm, order, scope, locals),
            Node::Children { span } => err(
                "lower-uninlined-use",
                "`children` is inlined away before lowering",
                *span,
            ),
            Node::When {
                tag,
                cond,
                then,
                otherwise,
                span,
            } => {
                let subject = self.expr_code(cond, scope, locals)?;
                let key = self.when_key(svg_limit, cond);
                let (_r, arms) =
                    self.b
                        .region(RegionKind::When, parent, arm, order, subject, key, 2);
                if let Some(sites) = &mut self.sites {
                    sites.region(*tag, *span, self.components.active_instance);
                }
                let mut inner = scope.clone();
                inner.push_none();
                self.arm_scopes.insert((*tag, 0), (arms[0], inner.clone()));
                self.arm_scopes.insert((*tag, 1), (arms[1], inner.clone()));
                let prev_arm = if self.route_entry_var.is_some() {
                    routes::route_arm_match(cond).map(|name| self.route_arm_name.replace(name))
                } else {
                    None
                };
                let then_res = self.nodes(then, None, Some(arms[0]), &inner, locals, parent_tag);
                if let Some(old) = prev_arm {
                    self.route_arm_name = old;
                }
                then_res?;
                self.nodes(otherwise, None, Some(arms[1]), &inner, locals, parent_tag)
            }
            Node::Each {
                tag,
                var,
                index,
                list,
                key,
                body,
                span,
            } => {
                let (subject, list_ty) = self.origin_subject(list, scope, locals)?;
                let mut inner = scope.clone();
                inner.push_each_of(var, index.as_deref(), list_ty);
                let key = self.expr_code(key, &inner, locals)?;
                let (region, arms) =
                    self.b
                        .region(RegionKind::Each, parent, arm, order, subject, key, 1);
                if let Some(origin) = &mut self.origin {
                    origin.set_region(list, region);
                }
                if let Some(sites) = &mut self.sites {
                    sites.region(*tag, *span, self.components.active_instance);
                }
                self.arm_scopes.insert((*tag, 0), (arms[0], inner.clone()));
                let is_stack = self
                    .declared_routes
                    .as_ref()
                    .is_some_and(|m| routes::is_stack_list(list, &m.slot));
                let prev_entry = is_stack.then(|| self.route_entry_var.replace(var.clone()));
                let res = self.nodes(body, None, Some(arms[0]), &inner, locals, parent_tag);
                if let Some(old) = prev_entry {
                    self.route_entry_var = old;
                }
                res
            }
            Node::Match {
                tag,
                subject,
                some,
                none,
                span,
            } => {
                let (code, subject_ty) = self.typed_code(subject, scope, locals)?;
                let unit = self.b.constant(&Value::Unit);
                let (_r, arms) =
                    self.b
                        .region(RegionKind::Match, parent, arm, order, code, unit, 2);
                if let Some(sites) = &mut self.sites {
                    sites.region(*tag, *span, self.components.active_instance);
                }
                let mut some_scope = scope.clone();
                some_scope.push_some_of(&some.0, subject_ty);
                self.arm_scopes
                    .insert((*tag, 0), (arms[0], some_scope.clone()));
                self.nodes(
                    &some.1,
                    None,
                    Some(arms[0]),
                    &some_scope,
                    locals,
                    parent_tag,
                )?;
                let mut none_scope = scope.clone();
                none_scope.push_none();
                self.arm_scopes
                    .insert((*tag, 1), (arms[1], none_scope.clone()));
                self.nodes(none, None, Some(arms[1]), &none_scope, locals, parent_tag)
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn attr(
        &mut self,
        tag: &str,
        control: Option<&str>,
        a: &Attr,
        scope: &Scope,
        locals: u16,
        bindings: &mut Vec<BindingsRow>,
        handlers: &mut Vec<(EventKind, exact_plan::ActionsId, Vec<Code>)>,
        surface: &mut Option<exact_plan::SurfacesId>,
        surface_instance: Option<u32>,
        font: &[FontUse],
    ) -> Result<(), LowerError> {
        match a.name.as_str() {
            "decorations" => return self.bind_decorations(tag, a, scope, locals, bindings),
            "atoms" => return self.bind_atoms(a, scope, locals, bindings),
            "atomFaces" => return self.bind_atom_faces(a, scope, locals, bindings),
            "keep-mounted" => return self.bind_keep_mounted(a, scope, locals, bindings),
            _ => {}
        }
        let Some(mut target) = tags::attr_valued(&a.name, &a.value) else {
            return Err(unknown_attr(tag, a));
        };
        // A reset that writes no row (`tags::attr_valued`).
        if matches!(target, tags::AttrTarget::Styles([])) {
            return Ok(());
        }
        if self.inherited_attr(a) {
            return Ok(());
        }
        crate::var_tokens::carried(a)?;
        // @ref LLP 1021 §5.3, LLP 1133.025 D11 item 4 — stable menu ids,
        // never localized titles.
        if a.name == "-exact-menu" {
            menus::check_menu_placement(tag, a)?;
        }
        // HTML's global `title` on any element but `head`: advisory text, the platform's
        // tooltip; `head`'s is the document's.
        if a.name == "title" && tag != "head" {
            target = tags::AttrTarget::Prop(exact_kernel::PropId::Title);
        }
        // @ref LLP 1024 D1 — `load` and `message` are a module's too.
        let module = native::is_module_tag(tag) && a.name != "sandbox";
        if (tag != "iframe"
            && matches!(a.name.as_str(), "sandbox" | "load" | "message")
            && !(tag == "canvas" && a.name == "message")
            && !(tag == "image" && a.name == "load")
            && !module)
            || (!matches!(tag, "iframe" | "video" | "audio") && a.name == "src")
        {
            // HTML's `img src`: an `image`'s source is its argument.
            if tag == "image" && a.name == "src" {
                return err(
                    "lower-attr-tag",
                    "write the source as the image's first argument, `image url`: an `image` takes no `src`",
                    a.span,
                );
            }
            return err(
                "lower-attr-tag",
                format!(
                    "`{}` belongs to {}, not `{tag}`",
                    a.name,
                    match a.name.as_str() {
                        "message" => "`iframe` or `canvas`",
                        "load" => "`iframe`, `image` or a native module",
                        _ => "`iframe`",
                    }
                ),
                a.span,
            );
        }
        // An SVG element's own attribute (a filter primitive's `mode`, `in`,
        // `values`…) does nothing on a box: refused by name rather than kept
        // as a prop no host reads.
        let svg_tag = svg::is_element(tag) || matches!(tag, "svg" | "text" | "tspan");
        if !svg_tag && !module && svg::svg_only_prop(&a.name) {
            return err(
                "lower-attr-tag",
                format!(
                    "`{}` is an SVG element's attribute; it does nothing on `{tag}`{}",
                    a.name,
                    lint::react_native(&a.name).unwrap_or_default()
                ),
                a.span,
            );
        }
        if let Some(why) = shorthands::text_box_trim_refusal(&a.name, tag, module)
            .or_else(|| fields::placeholder_refusal(&a.name, tag, control))
        {
            return err("lower-attr-tag", why, a.span);
        }
        if a.name == "alt" && tag != "image" {
            return err(
                "lower-attr-tag",
                format!("`alt` belongs to `image`, not `{tag}`; another element's accessible name is `aria-label`"),
                a.span,
            );
        }
        if !svg_tag && !module && a.name == "mask" {
            return err(
                "lower-attr-tag",
                "`mask` masks SVG elements so far; a box takes `mask-image` (a gradient)",
                a.span,
            );
        }
        // @ref LLP 1048.003 D1 — a document's metadata, and nothing else.
        let head_field =
            tags::HEAD_FIELDS.contains(&a.name.as_str()) && !(a.name == "title" && tag != "head");
        if head_field != (tag == "head") {
            return err(
                "lower-attr-tag",
                if head_field {
                    format!("`{}` belongs to `head`, not `{tag}`", a.name)
                } else {
                    format!(
                        "`head` takes only {}; `{}` is not one",
                        tags::HEAD_FIELDS.join(", "),
                        a.name
                    )
                },
                a.span,
            );
        }
        if a.name == "document" && tag != "scroll" {
            return err(
                "lower-attr-tag",
                format!("`document` belongs to `scroll`, not `{tag}`"),
                a.span,
            );
        }
        // The page's HTTP status, known at compile time: a not-found view's
        // 404 or 410, or a view of failed data's 503 (LLP 1048.003 D1, LLP
        // 1048.000 D11).
        if a.name == "status"
            && !matches!(a.value, Expr::Number(n, _) if n == 404.0 || n == 410.0 || n == 503.0)
        {
            return err(
                "lower-attr-value",
                "`status` is 404, 410 or 503, as a literal: the page answers with it",
                a.span,
            );
        }
        // @ref LLP 1064 D6 — a native field shows its value as typed.
        if a.name == "text-transform" && matches!(tag, "input" | "textarea") {
            return err(
                "lower-attr-tag",
                format!("`text-transform` does not apply to `{tag}`: a field shows what was typed on every host (the web's form controls reset it too); transform the value instead"),
                a.span,
            );
        }
        if !tags::paragraph(tag)
            && !matches!(tag, "input" | "textarea")
            && a.name == "selectionchange"
        {
            return err(
                "lower-attr-tag",
                format!("`selectionchange` belongs to `text`: it reports the part of the reader's text selection inside one paragraph, not `{tag}`"),
                a.span,
            );
        }
        // @ref LLP 1045 D3 — `none` or `markdown`, styling a `text`'s or a
        // `textarea`'s own string; another word did nothing.
        if a.name == "markup" {
            if !tags::paragraph(tag) && tag != "textarea" {
                let message = format!("`markup` belongs to `text` (the reader) or `textarea` (the editor), not `{tag}`");
                return err("lower-attr-tag", message, a.span);
            }
            if matches!(&a.value, Expr::Str(s, _) if s != "markdown" && s != "none") {
                return err(
                    "lower-attr-value",
                    "`markup` is \"markdown\" or \"none\"",
                    a.span,
                );
            }
        }
        match target {
            tags::AttrTarget::Shorthand => self.bind_shorthand(a, scope, locals, font, bindings)?,
            tags::AttrTarget::Flex => {
                for (index, row) in [StyleId::FlexGrow, StyleId::FlexShrink, StyleId::FlexBasis]
                    .into_iter()
                    .enumerate()
                {
                    let value = values::flex_component(&a.value, index)?;
                    let component = Attr { value, ..a.clone() };
                    let (code, ty) = self.typed_code(&component.value, scope, locals)?;
                    if index < 2 && ty.is_string() {
                        return err("lower-attr-type", "a computed `flex` must be a number, a literal CSS shorthand or a choice of literal shorthands; for a computed basis write the longhands, as in `flex-grow=1 flex-shrink=1 flex-basis=w`", a.span);
                    }
                    self.check_style(&component, &[row], &ty, font, scope)?;
                    bindings.push(style_row(row, code, a.written));
                }
            }
            tags::AttrTarget::Styles(rows) => {
                if rows == [StyleId::FontFamily] {
                    if self.family_token(a, scope, locals, bindings)? {
                        return Ok(());
                    }
                    let stacks = self.family_stacks(&a.value)?;
                    let (code, ty) = self.typed_code(&stacks, scope, locals)?;
                    // Validated literal choices contain stack ids or string clears.
                    let literal = Self::literal_family_arms(&a.value);
                    if ty != Ty::String
                        && !(literal && matches!(ty, Ty::Number | Ty::Unknown))
                        && !matches!(ty, Ty::Option(ref inner) if **inner == Ty::String)
                    {
                        return err("lower-attr-type", "`font-family` needs a string", a.span);
                    }
                    bindings.push(style_row(StyleId::FontFamily, code, a.written));
                    return Ok(());
                }
                // CSS's one-to-four-value box shorthands: a binding a side.
                if values::four_sided(rows) {
                    let fns = &self.fns;
                    shorthands::computed_list(&a.name, &a.value, &|f| fns.get(f).map(|(_, b)| *b))?;
                    if let Some(sides) = shorthands::sides(&a.name, &a.value)? {
                        for (&row, value) in rows.iter().zip(sides) {
                            let (code, ty) = expr::style_code(self, &value, scope, locals)?;
                            let side = Attr { value, ..a.clone() };
                            self.check_style(&side, &[row], &ty, font, scope)?;
                            bindings.push(style_row(row, code, a.written));
                        }
                        return Ok(());
                    }
                }
                // @ref LLP 1121 D3 — a duration or easing token is written into its `transition` or
                // `animation` before the codec reads it (the loader wrote a literal's in; this is an
                // expansion's), and a length token into grid tracks.
                let written = rows
                    .iter()
                    .any(|r| {
                        matches!(
                            r,
                            StyleId::Transition
                                | StyleId::Animation
                                | StyleId::ExitAnimation
                                | StyleId::LayoutTransition
                        )
                    })
                    .then(|| {
                        crate::motion::attrs(
                            std::slice::from_ref(a),
                            &crate::theme::motion_tokens(),
                        )
                    })
                    .flatten()
                    .or_else(|| values::grid_tokens(a, rows).map(|g| vec![g]));
                let a = written.as_ref().map_or(a, |m| &m[0]);
                let code = if rows == [StyleId::ContainIntrinsicHeight] {
                    let ty = contract_types::infer(&a.value, scope, &self.types.shapes)
                        .unwrap_or(Ty::Unknown);
                    self.check_style(a, rows, &ty, font, scope)?;
                    let wire_value = crate::containment::contain_intrinsic_height_wire(
                        &a.value, &a.name, a.span,
                    )?;
                    self.typed_code(&wire_value, scope, locals)?.0
                } else {
                    let (code, ty) = expr::style_code(self, &a.value, scope, locals)?;
                    self.check_style(a, rows, &ty, font, scope)?;
                    code
                };
                for &row in rows {
                    bindings.push(style_row(row, code, a.written));
                }
            }
            tags::AttrTarget::InvertedBoolProp(prop) => {
                // `not value`, compiled from the value itself.
                let (mut asm, mut depth) = (Asm::new(), locals);
                let ty = expr::compile(self, &mut asm, &a.value, scope, &mut depth)?;
                asm.simple(exact_plan::Opcode::Not);
                let code = self.b.code(asm);
                values::check_prop_value(&a.name, &a.value, a.span, prop, &ty)?;
                bindings.push(prop_row(prop, code, a.written));
            }
            tags::AttrTarget::Prop(prop) => {
                let glass;
                let aria_bool = values::aria_bool_literal(&a.name, prop, &a.value);
                let value = if prop == exact_kernel::PropId::GlassGroup {
                    glass = values::glass_group(&a.value)?;
                    &glass
                } else if prop == exact_kernel::PropId::IntersectMargin {
                    glass = crate::intersect::margin(&a.value, a.span)?;
                    &glass
                } else if let Some(width) = values::split_width(prop, &a.value) {
                    glass = width;
                    &glass
                // @ref LLP 1116.007 D3.1 — a symbol by another spelling is its role.
                } else if let Some(role) = matches!(
                    prop,
                    exact_kernel::PropId::ImageSource | exact_kernel::PropId::TipImage
                )
                .then(|| symbols::roles(&a.value))
                .flatten()
                {
                    glass = role;
                    &glass
                } else {
                    aria_bool.as_ref().unwrap_or(&a.value)
                };
                let (mut asm, mut depth) = (Asm::new(), locals);
                let mut ty = expr::compile(self, &mut asm, value, scope, &mut depth)?;
                // @ref LLP 1125 D8 — `midiinputs=[…]` as the prop carries it, joined by newlines.
                if prop == exact_kernel::PropId::MidiInputs
                    && matches!(&ty, Ty::List(t) | Ty::BoundedList(t, _) if matches!(**t, Ty::String | Ty::Unknown))
                {
                    asm.str(self.b.str("\n"));
                    asm.call(exact_plan::Stdlib::Join);
                    ty = Ty::String;
                }
                values::check_prop_value(&a.name, value, a.span, prop, &ty)?;
                // ARIA's word-valued states; a bool is written as `true`/`false`.
                if values::aria_words(prop).is_some_and(|(_, w)| values::aria_takes_bool(w))
                    && ty == Ty::Bool
                {
                    asm.call(exact_plan::Stdlib::ToString);
                }
                // An enumerated attribute whose IDL attribute is a bool takes one, as its
                // words.
                if let (Ty::Bool, Some((yes, no))) = (&ty, values::bool_words(prop)) {
                    let word = |w: &str| Box::new(Expr::Str(w.into(), a.span));
                    let words = Expr::Ternary(Box::new(value.clone()), word(yes), word(no), a.span);
                    (asm, depth) = (Asm::new(), locals);
                    expr::compile(self, &mut asm, &words, scope, &mut depth)?;
                }
                let code = self.b.code(asm);
                bindings.push(prop_row(prop, code, a.written));
            }
            tags::AttrTarget::Surface => {
                if tag != "canvas" {
                    return err(
                        "lower-surface-tag",
                        format!("`surface` belongs to `canvas`, not `{tag}`"),
                        a.span,
                    );
                }
                *surface = Some(self.surface(&a.value, scope, locals, a.span, surface_instance)?);
            }
            tags::AttrTarget::Handler(event) => {
                self.handler(tag, event, control, a, scope, locals, handlers)?;
            }
            tags::AttrTarget::MediaMetadata => self.media_metadata(a, scope, locals, bindings)?,
        }
        Ok(())
    }
}
/// The isolated defaults preparation; absent from ordinary builds.
#[cfg(exact_layout_trial)]
pub mod layout_trial;
