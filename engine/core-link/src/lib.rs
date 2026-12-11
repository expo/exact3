//! The build-time and dynamic side of the core: emit a plan's selected links at build
//! time, and admit and boot any plan with every link. The kernel's style parser is a
//! dependency of this crate only, so a generated product, which names only
//! `exact-core-plan` and its own links, compiles neither.
#![forbid(unsafe_code)]
use exact_core::layout_seam::Constraints;
use exact_core_plan::{
    Admission, Declaration, Direction, GridLink, Links, Session, StyleColumn, StyleUnit,
    StyleValue, CLIPS, ROUTES,
};
use exact_plan::{Plan, Value};
use std::{collections::BTreeSet, fmt::Write};

use exact_core_plan::{
    grid_literal, grid_literals, paint, style_operand, theme_fixed_literal, THEME,
};
mod fonts;
mod grid;
mod style;
pub mod tier2;

pub use fonts::{plan_uses_custom_fonts, plan_uses_font_typography, serialize_custom_font_stacks};

pub use tier2::{
    format_tier2_promotion_diagnostic, plan_needs_tier2_text, plan_tier2_text_promotions,
    Tier2Promotion,
};

/// Emit the native collection entries named by the admitted plan's census, the page loop
/// among them when the plan was read from a paged envelope.
pub fn emit_collection(plan: &exact_plan::collection::CollectionPlan) -> String {
    if exact_plan::collection::notebook_write_stamps(plan) {
        return String::from("exact_engine_origin::CollectionLinks::NOTEBOOK");
    }
    let declaration = plan.declaration();
    let mut links = String::from("exact_engine_origin::CollectionLinks::FLAT");
    if declaration.has_mapped_fields() {
        links.push_str(".with_mapped_fields()");
    }
    if declaration.is_in_served_order() {
        links.push_str(".with_served_order()");
    } else if declaration.has_composite_key() {
        links.push_str(".with_composite_window()");
    }
    if declaration.projected_order().is_some() {
        links.push_str(".with_projected_order()");
    }
    // Only a paged envelope's reader leaves paging in the plan.
    if plan.paging().is_some() {
        links.push_str(".with_paging()");
    }
    links
}
/// Shared Tier-2 promotion predicate re-exported from `exact-core-plan` (`LLP 1236.000` D1/D4).
pub use exact_core_plan::{
    dialog_commands_required, needs_tier2_text, tier2_carried_style, tier2_text_promotions,
};
/// The current engine's rule for a binding written as a literal: a field's value policy.
pub use exact_plan::is_literal;
/// Lower a sequence of interned `StyleValue::Math` IDs into `#![no_std]` `MathTable` buffers.
pub use style::math::build_table as build_math_table;
/// Look up an interned CSS math / environment dimension by its `StyleValue::Math` id.
pub use style::math::dimension as math_dimension;
/// Lower a single `Dimension` into `#![no_std]` `MathOp` instructions (`P11`).
pub use style::math::lower_dimension;
/// Dynamic `StyleValue::Math` evaluator (for parity tests against static `MathTable`).
pub use style::math::resolve as resolve_math;
/// The current engine's style parser for one declaration.
pub use style::parse as parse_style;

/// Every link, each answering at run time: the dynamic loader's. Its style parser is given
/// no metric column and refuses a value one decides; [`dynamic`] is these links for a
/// session in a column.
pub const DYNAMIC: Links = Links {
    product: None,
    opcodes: exact_core_eval::supports,
    property_mask: exact_core_plan::PROPERTY_WORDS
        | exact_core_plan::LISTS
        | exact_core_plan::WINDOWS
        | exact_core_plan::DELIVERED
        | exact_core_plan::UNREAD_ROWS
        | exact_core_plan::GUARD_CALLS
        | exact_core_plan::NATIVE_BAR
        | exact_core_plan::TABS
        | exact_core_plan::PAINT_ORDER
        | exact_core_plan::TIMERS
        | exact_core_plan::IMAGES
        | exact_core_plan::DECODE_COMPONENTS
        | exact_core_plan::COMPONENTS,
    style_column: None,
    layout: Some(exact_core_layout::driver_all_without_inline),
    body: exact_core_eval::lower,
    run: Some(exact_core_eval::run),
    styles: Some(&StyleUnit {
        borders: Some(exact_core_plan::read_border),
        grid: Some(grid::LINK),
        math: Some(style::math::attach),
        typography: Some(exact_core_layout::with_typography),
        insets: Some(exact_core::layout_seam::enable_insets),
        named: Some(exact_core_plan::NAMED_STYLES),
        metric: Some(style::metric),
        baked: Some(exact_core_plan::baked::prepare_guarded),
        paint: Some(&BOUND_PAINT),
        parse: style::parse,
        bind: Some(exact_core_plan::bind_painted_style),
    }),
    routes: Some(ROUTES),
    regions: Some(exact_core_plan::delivering(
        exact_core_plan::tab_regions_with::<
            {
                exact_core_plan::UNREAD_ROWS
                    | exact_core_plan::GUARD_CALLS
                    | exact_core_plan::IMAGES
            },
        >(),
        |program, p, region, scope, kept| {
            exact_core_plan::delivered_tabs(program, p, region, scope, kept, |p, region| {
                Some(delivered(p).find(|fed| fed.0 == region)?.1)
            })
        },
    )),
    clips: Some(CLIPS),
    data: Some(
        &exact_core_plan::SOURCES
            .with_members()
            .with_viewport()
            .with_host_facts(),
    ),
    fetches: Some(exact_core_fetch::listing(
        exact_core_fetch::FAILURE_RECORDS,
        |p, row, ty, body, held| {
            exact_core_fetch::listed(p, row, ty, body, held, |p, resource| {
                delivered(p).any(|fed| fed.1 == resource)
            })
        },
    )),
    theme: Some(exact_core_plan::THEME),
    columns: Some(&exact_core_plan::TAB_COLUMNS),
    native: Some(const { &exact_core_plan::native_tables::NativeTables::select::<{ u8::MAX }>() }),
};

/// Dynamic links rejecting platform colour roles for literal-colour product admission
/// (`LLP 1252` D2.2).
const DYNAMIC_LITERAL_COLOURS: Links = Links {
    styles: Some(&StyleUnit {
        borders: Some(exact_core_plan::read_border),
        grid: Some(grid::LINK),
        math: Some(style::math::attach),
        typography: Some(exact_core_layout::with_typography),
        insets: Some(exact_core::layout_seam::enable_insets),
        named: Some(exact_core_plan::NAMED_STYLES),
        metric: Some(style::metric_literal_colours),
        baked: Some(exact_core_plan::baked::prepare_guarded),
        paint: Some(&BOUND_PAINT),
        parse: style::parse_literal_colours,
        bind: Some(exact_core_plan::bind_painted_style),
    }),
    ..DYNAMIC
};

/// The regions of a delivered list and their resources, found in the plan as it runs: the
/// links of a product name its plan's own.
fn delivered(p: &Plan) -> impl Iterator<Item = (u32, u32)> {
    exact_core_plan::delivered_regions(p).into_iter()
}

/// The paint unit of a session that can load any plan: its walk passes by every row of
/// the admission table with no unit.
const BOUND_PAINT: paint::PaintUnit =
    paint::dynamic_bound_with::<{ exact_core_plan::UNREAD_ROWS | exact_core_plan::GUARD_CALLS }>();

/// The columns a session may be given.
const METRIC_COLUMNS: [StyleColumn; 6] = [
    StyleColumn::Web,
    StyleColumn::Ios,
    StyleColumn::Mac,
    StyleColumn::Neutral,
    StyleColumn::Material,
    StyleColumn::Terminal,
];

/// The style parser of a session in the column `METRIC_COLUMNS[COLUMN]`: what that column
/// decides is read there, and the rest as the parser with no column reads it.
fn parse_in<const COLUMN: usize>(
    plan: &Plan,
    binding: &exact_plan::BindingsRow,
    value: &Value,
) -> Option<Declaration> {
    match style::in_column(plan, binding, value, METRIC_COLUMNS[COLUMN]) {
        Some(written) => style::parse(plan, binding, &written),
        None => style::parse(plan, binding, value),
    }
}

/// The dynamic loader's links for a session in `column`: every value a metric column
/// decides is read in that one, at boot and at each later mount, and nothing reads the
/// process's switch (`exact_kernel_style::style::metrics::set_column`).
pub const fn dynamic(column: StyleColumn) -> Links {
    const fn unit<const COLUMN: usize>() -> StyleUnit {
        StyleUnit {
            borders: Some(exact_core_plan::read_border),
            grid: Some(grid::LINK),
            math: Some(style::math::attach),
            typography: Some(exact_core_layout::with_typography),
            insets: Some(exact_core::layout_seam::enable_insets),
            named: Some(exact_core_plan::NAMED_STYLES),
            metric: Some(style::metric),
            baked: Some(exact_core_plan::baked::prepare_guarded),
            paint: Some(&BOUND_PAINT),
            parse: parse_in::<COLUMN>,
            bind: Some(exact_core_plan::bind_painted_style),
        }
    }
    let styles: &'static StyleUnit = match column {
        StyleColumn::Web => &const { unit::<0>() },
        StyleColumn::Ios => &const { unit::<1>() },
        StyleColumn::Mac => &const { unit::<2>() },
        StyleColumn::Neutral => &const { unit::<3>() },
        StyleColumn::Material => &const { unit::<4>() },
        StyleColumn::Terminal => &const { unit::<5>() },
    };
    Links {
        style_column: Some(column),
        styles: Some(styles),
        ..DYNAMIC
    }
}

/// Dynamic links for hosts whose scene catalogue admits image nodes even without
/// `--cfg exact_canvas_images` (such as Apple companion image archives).
pub const fn dynamic_images(column: StyleColumn) -> Links {
    const ROWS: u32 =
        exact_core_plan::UNREAD_ROWS | exact_core_plan::GUARD_CALLS | exact_core_plan::IMAGES;
    const IMAGE_PAINT: paint::PaintUnit = paint::dynamic_bound_with::<ROWS>();
    const fn unit<const COLUMN: usize>() -> StyleUnit {
        StyleUnit {
            borders: Some(exact_core_plan::read_border),
            grid: Some(grid::LINK),
            math: Some(style::math::attach),
            typography: Some(exact_core_layout::with_typography),
            insets: Some(exact_core::layout_seam::enable_insets),
            named: Some(exact_core_plan::NAMED_STYLES),
            metric: Some(style::metric),
            baked: Some(exact_core_plan::baked::prepare_guarded),
            paint: Some(&IMAGE_PAINT),
            parse: parse_in::<COLUMN>,
            bind: Some(exact_core_plan::bind_painted_style),
        }
    }
    let styles: &'static StyleUnit = match column {
        StyleColumn::Web => &const { unit::<0>() },
        StyleColumn::Ios => &const { unit::<1>() },
        StyleColumn::Mac => &const { unit::<2>() },
        StyleColumn::Neutral => &const { unit::<3>() },
        StyleColumn::Material => &const { unit::<4>() },
        StyleColumn::Terminal => &const { unit::<5>() },
    };
    Links {
        property_mask: DYNAMIC.property_mask | exact_core_plan::IMAGES,
        style_column: Some(column),
        styles: Some(styles),
        regions: Some(exact_core_plan::delivering(
            exact_core_plan::tab_regions_with::<ROWS>(),
            |program, p, region, scope, kept| {
                exact_core_plan::delivered_tabs(program, p, region, scope, kept, |p, region| {
                    Some(delivered(p).find(|fed| fed.0 == region)?.1)
                })
            },
        )),
        ..DYNAMIC
    }
}

const TERMINAL_STYLES: StyleUnit = StyleUnit {
    borders: Some(exact_core_plan::read_border),
    grid: Some(grid::TERMINAL_LINK),
    math: Some(style::math::attach),
    typography: Some(exact_core_layout::terminal::with_typography),
    insets: Some(exact_core::layout_seam::enable_insets),
    named: Some(exact_core_plan::NAMED_STYLES),
    metric: Some(style::metric),
    baked: Some(exact_core_plan::baked::prepare_guarded),
    paint: Some(&BOUND_PAINT),
    parse: parse_in::<5>,
    bind: Some(exact_core_plan::bind_painted_style),
};

const TERMINAL_DATA: exact_core_plan::SourceLinks = exact_core_plan::SOURCES
    .with_members()
    .with_viewport()
    .with_terminal_surface();

/// Dynamic links for a terminal session (LLP 1211 D2, D6): selects `StyleColumn::Terminal`,
/// the cell-quantized `driver_terminal` layout driver, and synchronous `exactSurface("terminal")`
/// projection. Kept separate from [`dynamic`] so mobile and web hosts link zero bytes of
/// terminal code (P9).
pub const fn terminal() -> Links {
    Links {
        layout: Some(exact_core_layout::driver_terminal),
        styles: Some(&TERMINAL_STYLES),
        data: Some(&TERMINAL_DATA),
        ..dynamic(StyleColumn::Terminal)
    }
}

/// The column a call that builds no session is in: the one the process shows, read once
/// as the call's input.
fn hostless() -> Links {
    dynamic(exact_kernel_style::style::metrics::column())
}

/// Inspect table rows and referenced bodies, without issuing work or booting.
pub fn admit(plan: &Plan) -> Result<Admission, String> {
    hostless().admit(plan)
}

/// Inspect and require support under iOS literal-colour admission (`StyleColumn::Ios`,
/// `allow_roles = false`, `role_paint = false`) so macOS build hosts reject plans that an
/// iOS archive would refuse at runtime (`P13`).
pub fn admit_ios(plan: &Plan, with_images: bool) -> Result<Admission, String> {
    let mut links = DYNAMIC_LITERAL_COLOURS.in_column(StyleColumn::Ios);
    if with_images {
        links.property_mask |= exact_core_plan::IMAGES;
    }
    let admission = links.admit(plan)?;
    admission.require_supported()?;
    Ok(admission)
}

/// Compile a complete admitted stateless plan to the core wire format. Root
/// constraints are supplied by the host in 1/64 px.
pub fn translate(plan: &Plan, space: Constraints) -> Result<Vec<u8>, String> {
    exact_core_plan::translate(plan, space, hostless())
}

/// Boot under a fresh host-issued session identity, in the column its caller states.
pub fn boot(
    plan: impl exact_core_plan::IntoPlan,
    session_id: u64,
    space: Constraints,
    column: StyleColumn,
) -> Result<Session, String> {
    boot_at(plan, session_id, space, "/", 0.0, column)
}

/// Boot with the location and monotonic clock supplied for this session. A session's
/// column is its caller's input, as an engine's is its host's: the style links and the
/// layout are given that one, and no session reads the process's switch.
pub fn boot_at(
    plan: impl exact_core_plan::IntoPlan,
    session_id: u64,
    space: Constraints,
    location: &str,
    now: f64,
    column: StyleColumn,
) -> Result<Session, String> {
    let index = exact_kernel_style::style::relative::column_index(column);
    let inputs = exact_core::layout_seam::SessionInputs::with_column(session_id, index)
        .ok_or("the column names no text style column")?;
    exact_core_plan::boot_selected(plan, inputs, space, location, now, dynamic(column))
}

/// Boot with explicit location, monotonic clock, style column, and optional host-owned facts.
pub fn boot_at_with_facts(
    plan: impl exact_core_plan::IntoPlan,
    session_id: u64,
    space: Constraints,
    location: &str,
    now: f64,
    column: StyleColumn,
    host_facts: Option<exact_core_plan::host_facts::HostFacts>,
) -> Result<Session, String> {
    let index = exact_kernel_style::style::relative::column_index(column);
    let inputs = exact_core::layout_seam::SessionInputs::with_column(session_id, index)
        .ok_or("the column names no text style column")?;
    let mut links = dynamic(column);
    links.property_mask |= exact_core_plan::CONTROLS;
    let admitted = exact_core_plan::Admitted::<true, { u32::MAX }>::new(plan, links)?;
    admitted.boot_with_facts(inputs, space, location, now, host_facts)
}

/// The layout driver a plan's product links, as the path the generated links name.
/// Each solver is linked where a display form names it: a literal's keyword, or a
/// closed alternative of a computed binding. An open domain names them all.
pub fn layout_link(p: &Plan) -> &'static str {
    let (flex, grid) = exact_core_plan::solvers::<{ exact_core_plan::GUARD_CALLS }>(p);
    let buttons = p.nodes.iter().any(|n| exact_core_plan::button_box(p, &n));
    driver(p, flex, grid, buttons, false)
}

/// Of the flex solver's drivers the plan takes one whose frames lay a column out again from
/// the layout it kept only where a container of it may be a column.
fn driver(p: &Plan, flex: bool, grid: bool, buttons: bool, tier2: bool) -> &'static str {
    if !exact_core_plan::needs_layout(p) {
        return "None";
    }
    if flex && !exact_core_plan::flex_columns(p) {
        return match (tier2, grid, buttons) {
            (false, true, true) => {
                "Some(exact_core_layout::driver_grid_rows_buttons_without_inline)"
            }
            (false, true, false) => "Some(exact_core_layout::driver_grid_rows_without_inline)",
            (false, false, true) => "Some(exact_core_layout::driver_rows_buttons_without_inline)",
            (false, false, false) => "Some(exact_core_layout::driver_rows_without_inline)",
            (true, true, true) => "Some(exact_core_layout::driver_grid_rows_buttons_tier2)",
            (true, true, false) => "Some(exact_core_layout::driver_grid_rows_tier2)",
            (true, false, true) => "Some(exact_core_layout::driver_rows_buttons_tier2)",
            (true, false, false) => "Some(exact_core_layout::driver_rows_tier2)",
        };
    }
    match (tier2, grid, flex, buttons) {
        (false, true, true, true) => "Some(exact_core_layout::driver_all_without_inline)",
        (false, true, true, false) => "Some(exact_core_layout::driver_grid_flex_without_inline)",
        (false, true, false, true) => "Some(exact_core_layout::driver_grid_buttons_without_inline)",
        (false, true, false, false) => "Some(exact_core_layout::driver_grid_without_inline)",
        (false, false, true, true) => "Some(exact_core_layout::driver_flex_buttons_without_inline)",
        (false, false, true, false) => "Some(exact_core_layout::driver_flex_without_inline)",
        (false, false, false, true) => {
            "Some(exact_core_layout::driver_block_buttons_without_inline)"
        }
        (false, false, false, false) => "Some(exact_core_layout::driver_block_without_inline)",
        (true, true, true, true) => "Some(exact_core_layout::driver_all_tier2)",
        (true, true, true, false) => "Some(exact_core_layout::driver_grid_flex_tier2)",
        (true, true, false, true) => "Some(exact_core_layout::driver_grid_buttons_tier2)",
        (true, true, false, false) => "Some(exact_core_layout::driver_grid_tier2)",
        (true, false, true, true) => "Some(exact_core_layout::driver_flex_buttons_tier2)",
        (true, false, true, false) => "Some(exact_core_layout::driver_flex_tier2)",
        (true, false, false, true) => "Some(exact_core_layout::driver_block_buttons_tier2)",
        (true, false, false, false) => "Some(exact_core_layout::driver_block_tier2)",
    }
}

/// A Rust expression for the plan's runtime links. Matching the complete
/// wire body prevents a different plan's operand from selecting stale code.
/// Whether `p` declares any `Image` node (`LLP 1224.000` D2).
pub fn plan_uses_images(p: &Plan) -> bool {
    p.nodes
        .iter()
        .any(|n| n.node_type == exact_kernel_style::generated::NodeType::Image as u8)
}

/// Whether `p` declares >= 2 `tab` routes and may mount a native root `role="tablist"`
/// without `appearance="none"` whose `role="tab"` children carry `symbol:` images
/// (`LLP 1059` / `LLP 1212` native `UITabBarController` projection).
///
/// Conservative for dynamic roles/sources and repeated `for`-generated tab templates so a
/// build never omits `TabBarHost.swift` when the engine projects `Table::TabBar`.
pub fn plan_uses_native_tab_bar(p: &Plan) -> bool {
    use exact_kernel_style::generated::{NodeType, PropId, StyleId};
    use exact_plan::BindingKind;
    if p.routes.iter().filter(|r| r.tab).nth(1).is_none() {
        return false;
    }
    let may_have_role = |n: &exact_plan::NodesRow, expected: &str| {
        n.bindings.iter().any(|id| {
            let b = p.binding(id);
            b.kind == BindingKind::Prop
                && b.id == PropId::AccessibilityRole as u16
                && match exact_core_plan::direct(p.code(b.expr), exact_plan::Opcode::Str) {
                    Some(s) => p.str(exact_plan::StrId(s)) == expected,
                    None => true,
                }
        })
    };
    let is_literal_appearance_none = |n: &exact_plan::NodesRow| {
        n.bindings.iter().any(|id| {
            let b = p.binding(id);
            b.kind == BindingKind::Style
                && b.id == StyleId::Appearance as u16
                && exact_core_plan::direct(p.code(b.expr), exact_plan::Opcode::Str)
                    .is_some_and(|s| p.str(exact_plan::StrId(s)) == "none")
        })
    };
    let may_have_symbol_image = |tab_idx: usize| {
        p.nodes.iter().any(|child| {
            let in_tab = child.parent.is_some_and(|pid| pid.0 as usize == tab_idx)
                || child.arm.is_some_and(|arm_id| {
                    let region = p.region(p.arm(arm_id).region);
                    region.parent.is_some_and(|pid| pid.0 as usize == tab_idx)
                });
            in_tab
                && child.node_type == NodeType::Image as u8
                && child.bindings.iter().any(|id| {
                    let b = p.binding(id);
                    b.kind == BindingKind::Prop
                        && b.id == PropId::ImageSource as u16
                        && match exact_core_plan::direct(p.code(b.expr), exact_plan::Opcode::Str) {
                            Some(s) => p.str(exact_plan::StrId(s)).starts_with("symbol:"),
                            None => true,
                        }
                })
        })
    };
    p.nodes.iter().enumerate().any(|(bar_idx, n)| {
        if !may_have_role(&n, "tablist") || is_literal_appearance_none(&n) {
            return false;
        }
        let mut sym_tabs = 0usize;
        let mut has_repeated_tab = false;
        for (idx, child) in p.nodes.iter().enumerate() {
            let direct_child = child.parent.is_some_and(|pid| pid.0 as usize == bar_idx);
            let region_child = child.arm.is_some_and(|arm_id| {
                let region = p.region(p.arm(arm_id).region);
                region.parent.is_some_and(|pid| pid.0 as usize == bar_idx)
            });
            if (direct_child || region_child)
                && may_have_role(&child, "tab")
                && may_have_symbol_image(idx)
            {
                sym_tabs += 1;
                if region_child {
                    has_repeated_tab = true;
                }
            }
        }
        sym_tabs >= 2 || (has_repeated_tab && sym_tabs >= 1)
    })
}

/// Whether `p` declares any active `backgroundMaterial`, `glassGroup`, `glassInteractive`,
/// `-exact-glass-tint`, or `buttonStyle` binding (`LLP 1053.000`, `LLP 1069.011`).
///
/// Bindings whose compile-time values are statically known to be inactive (such as
/// `backgroundMaterial="none"` or `""`, or `glassInteractive=false` without an active
/// material) do not require native material support. Dynamic bindings whose values cannot
/// be proved statically inactive remain conservatively treated as active.
pub fn plan_uses_material(p: &Plan) -> bool {
    use exact_kernel_style::generated::{PropId, StyleId};
    use exact_plan::BindingKind;
    let is_active_material = |name: &str| exact_kernel_style::generated::material(name).is_some();
    let is_active_button_style =
        |name: &str| exact_kernel_style::generated::button_style(name).is_some();
    let is_active_glass_tint = |text: &str| {
        let t = text.trim();
        !t.is_empty()
            && !t.eq_ignore_ascii_case("none")
            && !t.eq_ignore_ascii_case("unset")
            && !t.eq_ignore_ascii_case("initial")
    };
    let is_literal_none = |b: &exact_plan::BindingsRow| {
        p.code(b.expr)
            == [
                exact_plan::Opcode::None as u8,
                exact_plan::Opcode::Return as u8,
            ]
    };
    let word_binding_active = |b: &exact_plan::BindingsRow, pred: fn(&str) -> bool| -> bool {
        if is_literal_none(b) {
            return false;
        }
        if let Some(val) = exact_core_plan::literal_value(p, b) {
            return val.as_str().is_some_and(pred);
        }
        let mut active = false;
        let closed = exact_core_plan::closed_words(p, b, |w| active |= pred(w));
        !closed || active
    };
    p.bindings.iter().any(|b| match b.kind {
        BindingKind::Prop => match PropId::from_wire(b.id) {
            Some(PropId::BackgroundMaterial) => word_binding_active(&b, is_active_material),
            Some(PropId::GlassGroup) => {
                if is_literal_none(&b) {
                    false
                } else {
                    match exact_core_plan::literal_value(p, &b) {
                        Some(Value::Number(n)) => n.is_finite(),
                        Some(_) => false,
                        None => true,
                    }
                }
            }
            Some(PropId::GlassInteractive) => {
                if is_literal_none(&b) {
                    false
                } else {
                    match exact_core_plan::literal_value(p, &b) {
                        Some(Value::Bool(v)) => v,
                        Some(_) => false,
                        None => true,
                    }
                }
            }
            Some(PropId::ButtonStyle) => word_binding_active(&b, is_active_button_style),
            _ => false,
        },
        BindingKind::Style => {
            b.id == StyleId::GlassTint as u16 && word_binding_active(&b, is_active_glass_tint)
        }
    })
}

/// Whether `p` declares any `box-shadow` binding whose value is not statically `"none"`.
pub fn plan_uses_box_shadow(p: &Plan) -> bool {
    let box_shadow = exact_kernel_style::StyleId::BoxShadow as u16;
    p.bindings.iter().any(|b| {
        if b.kind != exact_plan::BindingKind::Style || b.id != box_shadow {
            return false;
        }
        if p.code(b.expr)
            == [
                exact_plan::Opcode::None as u8,
                exact_plan::Opcode::Return as u8,
            ]
        {
            return false;
        }
        if let Some(val) = exact_core_plan::literal_value(p, &b) {
            return val.as_str().is_some_and(|text| {
                let t = text.trim();
                !t.is_empty()
                    && !t.eq_ignore_ascii_case("none")
                    && !t.eq_ignore_ascii_case("unset")
                    && !t.eq_ignore_ascii_case("initial")
            });
        }
        true
    })
}

/// Whether `p` declares any `color-scheme` binding (`Table::ColourScope` scheme override).
pub fn plan_uses_color_scheme(p: &Plan) -> bool {
    let color_scheme = exact_kernel_style::StyleId::ColorScheme as u16;
    p.bindings
        .iter()
        .any(|b| b.kind == exact_plan::BindingKind::Style && b.id == color_scheme)
}

/// Whether `p` declares any `<dialog>`, `role="alertdialog"`, `popover`, `commandfor`,
/// `popovertarget`, or imperative `showModal`/`close` dialog commands (`P9`, `P11`).
pub fn plan_uses_dialogs(p: &Plan) -> bool {
    exact_core_plan::dialog_commands_required(p) || exact_core_plan::needs_dialogs(p)
}

pub use fonts::plan_uses_select;

/// Whether `p` declares any `Video` node (excluding `<audio>`, which carries `SemanticTag = "audio"`).
pub fn plan_uses_video(p: &Plan) -> bool {
    let video_type = exact_kernel_style::generated::NodeType::Video as u8;
    let semantic_tag = exact_kernel_style::generated::PropId::SemanticTag as u16;
    p.nodes.iter().any(|n| {
        if n.node_type != video_type {
            return false;
        }
        let is_audio = n.bindings.iter().any(|id| {
            let b = p.binding(id);
            b.kind == exact_plan::BindingKind::Prop
                && b.id == semantic_tag
                && exact_core_plan::direct(p.code(b.expr), exact_plan::Opcode::Str)
                    .is_some_and(|s| p.str(exact_plan::StrId(s)) == "audio")
        });
        !is_audio
    })
}

pub fn emit(p: &Plan) -> Result<String, String> {
    emit_for(p, false, exact_core_plan::IMAGE_NODES, false, None, false).map(|(src, _)| src)
}

/// Emit product-scoped runtime links for a host whose scene catalogue carries
/// image nodes and sources (`exact_canvas_images`), even when the build tool
/// itself is compiled without that cfg.
pub fn emit_images(p: &Plan) -> Result<String, String> {
    emit_for(p, false, true, false, None, false).map(|(src, _)| src)
}

/// Emit product-scoped Tier-2 runtime links selecting `driver_*_tier2` for `p`'s exact
/// solver set (`LLP 1236.000` D1, `P9`, `P18`).
pub fn emit_tier2(p: &Plan) -> Result<String, String> {
    emit_for(p, false, exact_core_plan::IMAGE_NODES, true, None, false).map(|(src, _)| src)
}

/// Emit product-scoped Tier-2 runtime links with image nodes enabled (`LLP 1236.000` D1).
pub fn emit_images_tier2(p: &Plan) -> Result<String, String> {
    emit_for(p, false, true, true, None, false).map(|(src, _)| src)
}

/// Emit product-scoped links for a target native archive whose `exact_native` /
/// `exact_scene_admission` cfgs are known at build time (independent of the host tool's cfgs).
pub fn emit_native(
    p: &Plan,
    with_images: bool,
    tier2: bool,
    native: bool,
    scene_admission: bool,
) -> Result<String, String> {
    emit_native_with_colours(p, with_images, tier2, native, scene_admission, false)
}

/// Like [`emit_native`], optionally forcing literal-colour admission (`literal_colours = true`)
/// for target archives compiled with `--cfg exact_no_scene_colours` (`LLP 1252` D2.2).
pub fn emit_native_with_colours(
    p: &Plan,
    with_images: bool,
    tier2: bool,
    native: bool,
    scene_admission: bool,
    literal_colours: bool,
) -> Result<String, String> {
    let native_cfg = native.then_some(scene_admission);
    emit_for(p, false, with_images, tier2, native_cfg, literal_colours).map(|(src, _)| src)
}

/// Emit product-scoped terminal [`Links`] for `p` (LLP 1211): selects
/// `StyleColumn::Terminal`, `exact_core_layout::driver_terminal`, and only the
/// evaluators, styles, regions, clips, and sources `p` actually uses so shipped TUI
/// binaries omit `exact-core-link` and the runtime style parser (P9).
pub fn emit_terminal(p: &Plan) -> Result<String, String> {
    emit_for(p, true, false, false, None, false).map(|(src, _)| src)
}

/// Emit a self-contained Rust module defining `LINKS`, `DATA`, `EDITS`, `ROUTES`,
/// `SELECT`, `TerminalHost`, and `boot` for a product-linked terminal binary.
pub fn emit_terminal_module(p: &Plan) -> Result<String, String> {
    let (links, uses_data) = emit_for(p, true, false, false, None, false)?;
    let mut out = String::new();
    writeln!(
        out,
        "// Generated at build time by exact_core_link::emit_terminal_module.\n\
         #[allow(unused_imports)]\n\
         use exact_terminal::__links::{{\n\
             exact_core, exact_core_engine, exact_core_eval, exact_core_fetch,\n\
             exact_core_layout, exact_core_plan, exact_plan,\n\
         }};\n\n\
         pub const LINKS: exact_core_plan::Links = {links};\n\
         pub const DATA: bool = {uses_data};\n\
         pub const EDITS: bool = exact_core_engine::edits(&LINKS);\n\
         pub const ROUTES: bool = exact_core_engine::routes(&LINKS);\n\
         pub const SELECT: u32 = LINKS.selection();\n\n\
         pub type TerminalHost<C, H = ()> =\n\
             exact_terminal::Host<C, H, DATA, EDITS, ROUTES, SELECT>;\n\n\
         pub fn boot<C: exact_terminal::CallHandler, H: exact_terminal::HttpHandler>(\n\
             plan: exact_plan::Plan,\n\
             url: &str,\n\
             calls: C,\n\
             http: H,\n\
             mode: exact_terminal::Mode,\n\
             cols: usize,\n\
             rows: usize,\n\
         ) -> Result<TerminalHost<C, H>, String> {{\n\
             exact_terminal::Host::boot_product(plan, url, calls, http, mode, cols, rows, LINKS)\n\
         }}"
    )
    .unwrap();
    Ok(out)
}

fn emit_for(
    p: &Plan,
    terminal_surface: bool,
    with_images: bool,
    tier2: bool,
    native_target: Option<bool>,
    literal_colours: bool,
) -> Result<(String, bool), String> {
    // Admitted as a product carries it: a literal a column decides by its answer for each
    // column, and no other value a column decides. The column is the building process's
    // (or `StyleColumn::Terminal` for terminal products).
    let mut base_links = if terminal_surface {
        terminal()
    } else if literal_colours {
        DYNAMIC_LITERAL_COLOURS.in_column(StyleColumn::Ios)
    } else {
        DYNAMIC.in_column(exact_kernel_style::style::metrics::column())
    };
    if with_images {
        base_links.property_mask |= exact_core_plan::IMAGES;
        base_links.regions = Some(exact_core_plan::delivering(
            exact_core_plan::tab_regions_with::<
                {
                    exact_core_plan::UNREAD_ROWS
                        | exact_core_plan::GUARD_CALLS
                        | exact_core_plan::IMAGES
                },
            >(),
            |program, p, region, scope, kept| {
                exact_core_plan::delivered_tabs(program, p, region, scope, kept, |p, region| {
                    Some(delivered(p).find(|fed| fed.0 == region)?.1)
                })
            },
        ));
    }
    let admission = base_links.admit(p)?;
    admission.require_supported()?;
    let session = exact_core_plan::needs_session(p, &admission.used, base_links.opcodes);
    let mut out = String::from("exact_core_plan::Links {\n    body: |wire| match wire {\n");
    if session {
        let mut bodies = BTreeSet::new();
        p.each_code(&mut |row| {
            if row.len > 0 {
                bodies.insert(p.code(row));
            }
        });
        for bytes in bodies {
            let code = exact_core_eval::linked_body(bytes)?;
            writeln!(
                out,
                "        {bytes:?} => Ok(({}).to_vec()),",
                code.trim_end()
            )
            .unwrap();
        }
    }
    out.push_str("        _ => Err(\"unlinked Contract body; regenerate the evaluator links\".into()),\n    },\n");
    // A product's bodies are its admission of instructions: it names no opcode.
    out.push_str("    opcodes: |_| true,\n");
    let (flex, grid) = exact_core_plan::solvers::<{ exact_core_plan::GUARD_CALLS }>(p);
    let buttons = p.nodes.iter().any(|n| exact_core_plan::button_box(p, &n));
    let layout = if terminal_surface {
        "Some(exact_core_layout::driver_terminal)"
    } else {
        driver(p, flex, grid, buttons, tier2)
    };
    let routes = if p.router.is_some() {
        "Some(exact_core_plan::ROUTES)"
    } else {
        "None"
    };
    let run = if session {
        "Some(exact_core_eval::run)"
    } else {
        "None"
    };
    let clips = if p.nodes.iter().any(|n| exact_core_plan::needs_clips(p, &n)) {
        "Some(exact_core_plan::CLIPS)"
    } else {
        "None"
    };
    // Kept rows serve a keyed region; a plan whose regions are all conditional links none.
    // A navigation tab's panel beside a carried property is made by the panel link.
    let panels = exact_core_plan::needs_columns(p) && exact_core_plan::tab_panels(p) > 0;
    let windows = exact_core_plan::lists::uses_window(p);
    // The rows of the admission table with no unit that the plan declares: the product
    // selects those, in its table and in each link that walks a node's style bindings.
    let unread = exact_core_plan::unread_rows(p);
    // The table's `guards` block, where a guard of the plan makes a call it names.
    let uses_images = with_images && admission.used.contains_key("node.Image");
    let rows = unread
        | exact_core_plan::guard_calls(p)
        | if uses_images {
            exact_core_plan::IMAGES
        } else {
            0
        };
    // The keyed regions that match at the places of a fetched list, and the resources they
    // read, are named here, in the decoder and the occurrences: a plan that has none selects
    // neither, and no product decides which it has.
    let delivered = exact_core_plan::delivered_regions(p);
    let resources: BTreeSet<_> = delivered.iter().map(|fed| fed.1.to_string()).collect();
    let delivers = !delivered.is_empty();
    let has_non_component_regions = p
        .regions
        .iter()
        .enumerate()
        .any(|(i, _)| !p.is_component_region(exact_plan::RegionsId(i as u32)));
    let has_components = !p.component_defs.is_empty();
    let regions = if !has_non_component_regions && !has_components {
        None
    } else if panels {
        Some(if windows {
            "tab_regions_with"
        } else {
            "tab_regions_without_windows"
        })
    } else if p.regions.iter().enumerate().any(|(i, r)| {
        !p.is_component_region(exact_plan::RegionsId(i as u32))
            && r.kind == exact_plan::RegionKind::Each
    }) {
        Some("keyed_regions_with")
    } else {
        Some("regions_with")
    };
    // The region links by their public names shape an arm with every such row.
    let regions = match regions {
        None => "None".to_owned(),
        Some(with) if delivers => {
            let occurrences = if panels { "tabs" } else { "rows" };
            let fed = (delivered.iter())
                .map(|(region, resource)| format!("{region} => Some({resource}), "))
                .collect::<String>();
            let own = (delivered.iter())
                .map(|(region, _)| {
                    let row = &p.regions[*region as usize];
                    let (subject, key) = (p.code(row.subject), p.code(row.key));
                    format!("({region}, &{subject:?}, &{key:?}), ")
                })
                .collect::<String>();
            format!(
                "Some(exact_core_plan::delivering(exact_core_plan::RegionLinks {{ interval: |p| exact_core_plan::delivered_interval(p, &[{own}]), ..exact_core_plan::{with}::<{rows}>() }}, |program, p, region, scope, kept| exact_core_plan::delivered_{occurrences}(program, p, region, scope, kept, |_, region| match region {{ {fed}_ => None }})))"
            )
        }
        Some(with) => format!("Some(exact_core_plan::{with}::<{rows}>())"),
    };
    let mut edges = BTreeSet::new();
    let styles = style_entries(p, &mut edges, unread, terminal_surface, literal_colours)
        .unwrap_or_else(|| "None".into());
    let uses_data = exact_core_plan::uses_data(p, &admission.used);
    let mut data = "None".to_owned();
    if uses_data {
        let link = if !admission.used.contains_key("opcode.Send") {
            "READS"
        } else {
            let call_sends = admission.used.contains_key("send.sources")
                || admission.used.contains_key("send.startActivity")
                || admission.used.contains_key("send.updateActivity")
                || admission.used.contains_key("send.endActivity");
            match (call_sends, admission.used.contains_key("send.scheduled")) {
                (true, true) => "SOURCES",
                (true, false) => "CALL_SENDS",
                (false, true) => "SCHEDULED_HTTP_SENDS",
                (false, false) => "HTTP_SENDS",
            }
        };
        let mut selectors = String::new();
        if p.resources.iter().any(|r| r.each.len != 0) {
            selectors.push_str(".with_members()");
        }
        if admission.used.contains_key("resource.exactViewport") {
            selectors.push_str(".with_viewport()");
        }
        if terminal_surface && admission.used.contains_key("resource.exactSurface") {
            selectors.push_str(".with_terminal_surface()");
        }
        if admission.used.contains_key("resource.exactTime")
            || admission.used.contains_key("resource.exactDelivery")
            || admission.used.contains_key("resource.exactActivities")
            || admission.used.contains_key("resource.exactPage")
            || (!terminal_surface && admission.used.contains_key("resource.exactSurface"))
            || admission.used.contains_key("send.startActivity")
            || admission.used.contains_key("send.updateActivity")
            || admission.used.contains_key("send.endActivity")
        {
            selectors.push_str(".with_host_facts()");
        }
        data = if !selectors.is_empty() {
            format!("Some(const {{ &exact_core_plan::{link}{selectors} }})")
        } else {
            format!("Some(exact_core_plan::{link})")
        };
    }
    let failures = admission.used.contains_key("opcode.FailureMutation")
        || admission.used.contains_key("opcode.FailureResource");
    let link = match failures {
        true => "exact_core_fetch::FAILURE_RECORDS",
        false => "exact_core_fetch::FETCHES",
    };
    let fetches = match (p.fetches.is_empty(), delivers) {
        (true, _) => "None".to_owned(),
        (_, false) => format!("Some({link})"),
        (_, true) => {
            let asks = Vec::from_iter(resources).join(" | ");
            format!(
                "Some(exact_core_fetch::listing({link}, |p, row, ty, body, held| exact_core_fetch::listed(p, row, ty, body, held, |_, resource| matches!(resource, {asks}))))"
            )
        }
    };
    let theme = if p.theme.is_empty() {
        "None"
    } else {
        "Some(exact_core_plan::THEME)"
    };
    let native_mask = match native_target {
        Some(scene_admission) => {
            exact_core_plan::native_tables::selection_for_native(p, scene_admission)
        }
        None => exact_core_plan::native_tables::selection(p),
    };
    let native = match native_mask {
        0 => "None".to_owned(),
        mask => format!(
            "Some(const {{ &exact_core_plan::native_tables::NativeTables::select::<{mask}>() }})"
        ),
    };
    let columns = if panels {
        "exact_core_plan::TAB_COLUMNS"
    } else {
        "exact_core_plan::COLUMNS"
    };
    let columns = if exact_core_plan::needs_columns(p) {
        format!("Some(&{columns})")
    } else {
        "None".into()
    };
    let style_column = if terminal_surface {
        "Some(exact_core_plan::StyleColumn::Terminal)"
    } else {
        "None"
    };
    let edges: Vec<_> = edges.into_iter().collect();
    let mut property_mask = 0;
    if exact_core_plan::needs_property_words(p) {
        property_mask |= exact_core_plan::PROPERTY_WORDS;
    }
    if admission.used.contains_key("node.List") {
        property_mask |= exact_core_plan::LISTS;
    }
    if windows {
        property_mask |= exact_core_plan::WINDOWS;
    }
    if uses_images {
        property_mask |= exact_core_plan::IMAGES;
    }
    if delivers {
        property_mask |= exact_core_plan::DELIVERED;
    }
    // The navigation choices, by what the plan sets and declares.
    property_mask |= rows | exact_core_plan::native_bar(p) | exact_core_plan::tabs(p);
    if exact_core_plan::needs_paint_order(&admission.used) {
        property_mask |= exact_core_plan::PAINT_ORDER;
    }
    if !p.timers.is_empty() {
        property_mask |= exact_core_plan::TIMERS;
    }
    if p.uses_components_format() {
        property_mask |= exact_core_plan::DECODE_COMPONENTS;
    }
    if has_components {
        property_mask |= exact_core_plan::COMPONENTS;
    }
    writeln!(
        out,
        "    product: Some(&exact_core_plan::Product {{ flex: {flex}, grid: {grid}, buttons: {buttons}, bound_edges: &{edges:?} }}),\n    property_mask: {property_mask},\n    style_column: {style_column},\n    run: {run},\n    layout: {layout},\n    routes: {routes},\n    regions: {regions},\n    clips: {clips},\n    styles: {styles},\n    data: {data},\n    fetches: {fetches},\n    theme: {theme},\n    columns: {columns},\n    native: {native},\n}}"
    )
    .unwrap();
    Ok((out, uses_data))
}

/// The styles reached by the plan's computed bindings, lowered before product link.
pub fn linked_styles(p: &Plan) -> Option<String> {
    style_entries(
        p,
        &mut BTreeSet::new(),
        exact_core_plan::unread_rows(p),
        false,
        false,
    )
}

fn style_entries(
    p: &Plan,
    painted_edges: &mut BTreeSet<u16>,
    unread: u32,
    terminal_surface: bool,
    literal_colours: bool,
) -> Option<String> {
    use std::fmt::Write;
    let base_links = if terminal_surface {
        terminal()
    } else if literal_colours {
        DYNAMIC_LITERAL_COLOURS
    } else {
        DYNAMIC
    };
    let parse_fn: fn(&Plan, &exact_plan::BindingsRow, &Value) -> Option<Declaration> =
        if terminal_surface {
            parse_in::<5>
        } else if literal_colours {
            style::parse_literal_colours
        } else {
            parse_style
        };
    let allow_roles = !literal_colours && style::DEFAULT_ALLOW_ROLES;
    let metric_cols: &[StyleColumn] = if terminal_surface {
        &[StyleColumn::Terminal]
    } else {
        &METRIC_COLUMNS
    };
    let mut arms = std::collections::BTreeSet::new();
    let mut templates = BTreeSet::new();
    let mut insets = false;
    let mut math_ids: Vec<u32> = Vec::new();
    let mut math_roots: Vec<u16> = Vec::new();
    let mut math_ops: Vec<exact_core_layout::math::MathOp> = Vec::new();
    let mut metrics = BTreeSet::new();
    let mut styled = false;
    let mut borders = false;
    let mut computed = false;
    let mut open_scalar = false;
    let mut paints = false;
    let mut bound_paint = false;
    let mut open_paint = false;
    let mut baked = false;
    // A declaration that can name a text style: the product links the styles' reader.
    let mut named = false;
    // A product whose plan has a guard that calls reads each binding's alternatives, and
    // bakes them, by the links that admit the call.
    let guarded = exact_core_plan::guard_calls(p) != 0;
    for b in p.bindings.iter() {
        named |= exact_core_plan::names_text_style(p, &b, base_links);
        if b.kind != exact_plan::BindingKind::Style {
            styled |= b.kind == exact_plan::BindingKind::Prop
                && b.id == exact_kernel_style::PropId::FontShorthand as u16;
            continue;
        }
        if let Some((_, word)) = exact_core_plan::grid_literal(p, &b) {
            let tracks = grid::tracks(word)?;
            templates.insert(format!("{word:?} => Some(&{tracks:?}),"));
            arms.insert(format!("{} if b.written == {} && v.as_str() == Some({word:?}) => exact_core_plan::grid_literal(p, b).map(|(id, _)| Set(GridColumns(id))),", b.id, b.written));
            baked = true;
            styled = true;
            continue;
        }
        let mut arm = |guard: String, d: Declaration| -> Option<()> {
            let expr = match d {
                Declaration::Set(StyleValue::Direction(d)) => format!("Set(Direction(Dir::{d:?}))"),
                Declaration::Set(StyleValue::FlexDirection(d)) => {
                    format!("Set(FlexDirection(exact_core::style_ir::FlexDirection::{d:?}))")
                }
                Declaration::Set(StyleValue::Align(a)) => {
                    format!("Set(Align(exact_core::style_ir::Align::{a:?}))")
                }
                Declaration::Set(StyleValue::Display(d)) => {
                    format!("Set(Display(exact_core::style_ir::Display::{d:?}))")
                }
                Declaration::Set(StyleValue::Calc(c)) => {
                    format!("Set(Calc(exact_core::style_ir::{c:?}))")
                }
                Declaration::Set(StyleValue::Inset(v)) => {
                    insets = true;
                    format!("Set(Inset(exact_core::style_ir::{v:?}))")
                }
                Declaration::Set(StyleValue::Math(orig_id)) => {
                    let local_id = if let Some(pos) = math_ids.iter().position(|&id| id == orig_id)
                    {
                        (pos + 1) as u32
                    } else {
                        let dim = style::math::dimension(orig_id)?;
                        let start = math_ops.len();
                        let root = style::math::lower_dimension(&dim, &mut math_ops)?;
                        if style::math::reads_env(&math_ops[start..]) {
                            insets = true;
                        }
                        math_ids.push(orig_id);
                        math_roots.push(root);
                        math_ids.len() as u32
                    };
                    format!("Set(Math({local_id}))")
                }
                Declaration::Set(v) => format!("Set({v:?})"),
                Declaration::Paint(op) => {
                    use paint::{PaintField as F, PaintValue as V};
                    let constructor = match (op.field, op.value) {
                        (F::Background, V::Role(role)) => {
                            format!("role(exact_core_plan::paint::PaintField::Background, {role})")
                        }
                        (F::Border(i), V::Role(role)) => {
                            format!("role(exact_core_plan::paint::PaintField::Border({i}), {role})")
                        }
                        (F::Background, V::Pair(c)) => format!("background({c:?})"),
                        (F::Border(i), V::Pair(c)) => format!("border({i}, {c:?})"),
                        (F::Border(i), V::Current) => format!("border_current({i})"),
                        (F::Fill, V::None) => {
                            "fill(exact_core_plan::paint::VectorColor::None)".into()
                        }
                        (F::Fill, V::Current) => {
                            "fill(exact_core_plan::paint::VectorColor::Current)".into()
                        }
                        (F::Fill, V::Pair(c)) => {
                            format!("fill(exact_core_plan::paint::VectorColor::Pair({c:?}))")
                        }
                        (F::Fill, V::Role(r)) => {
                            format!("fill(exact_core_plan::paint::VectorColor::Role({r}))")
                        }
                        (F::Stroke, V::None) => {
                            "stroke(exact_core_plan::paint::VectorColor::None)".into()
                        }
                        (F::Stroke, V::Current) => {
                            "stroke(exact_core_plan::paint::VectorColor::Current)".into()
                        }
                        (F::Stroke, V::Pair(c)) => {
                            format!("stroke(exact_core_plan::paint::VectorColor::Pair({c:?}))")
                        }
                        (F::Stroke, V::Role(r)) => {
                            format!("stroke(exact_core_plan::paint::VectorColor::Role({r}))")
                        }
                        (F::Tint, V::Current) => {
                            "tint(exact_core_plan::paint::Tint::Current)".into()
                        }
                        (F::Tint, V::Role(r)) => {
                            format!("tint(exact_core_plan::paint::Tint::Role({r}))")
                        }
                        (F::Tint, V::Pair(c)) => {
                            format!("tint(exact_core_plan::paint::Tint::Pair({c:?}))")
                        }
                        (F::ZIndex, V::Index(z)) => format!("z_index({z:?})"),
                        (F::Opacity, V::Opacity(bits)) => format!("opacity({bits})"),
                        (F::ObjectFit, V::Fit(i)) => format!("fit({i})"),
                        (F::Corner(i), V::Em(n)) => format!("em({i}, {n})"),
                        (F::Corner(i), V::Points(n)) => format!("points({i}, {n})"),
                        (F::Corner(i), V::Percent(n)) => format!("percent({i}, {n})"),
                        (F::Translate, V::Pair(p)) => format!("translate({p:?})"),
                        (F::TranslatePercent, V::Pair(p)) => format!("translate_percent({p:?})"),
                        (F::TranslateZ, V::Points(n)) => format!("translate_z({n})"),
                        (F::Scale, V::Points(n)) => format!("scale({n})"),
                        (F::ColorScheme, V::Fit(c)) => format!("color_scheme({c})"),
                        (F::AccentColor, V::None) => {
                            "accent_color(exact_core_plan::paint::AccentColor::Auto)".into()
                        }
                        (F::AccentColor, V::Current) => {
                            "accent_color(exact_core_plan::paint::AccentColor::Inherit)".into()
                        }
                        (F::AccentColor, V::Pair(p)) => {
                            format!(
                                "accent_color(exact_core_plan::paint::AccentColor::Pair({p:?}))"
                            )
                        }
                        (F::GlassTint, V::Pair(p)) => format!("glass_tint({p:?})"),
                        _ => unreachable!("a paint operand has its field's type"),
                    };
                    format!("Paint(exact_core_plan::paint::PaintOp::{constructor})")
                }
                Declaration::Clear => "Clear".into(),
                Declaration::Shadows(s) => format!(
                    "Shadows(exact_core_plan::paint::ShadowList::new(Box::new({:?})))",
                    s.layers()
                ),
                Declaration::EmptyShadow => "EmptyShadow".into(),
                Declaration::PlaceholderColour(pair) => format!("PlaceholderColour({pair:?})"),
                Declaration::Invalid(s) => format!("Invalid({s:?}.into())"),
            };
            arms.insert(format!(
                "{} if b.written == {} && {guard} => Some({expr}),",
                b.id, b.written
            ));
            Some(())
        };
        let id = exact_kernel_style::StyleId::from_bit(u32::from(b.id))?;
        if exact_core_plan::unread_style(id) {
            continue;
        }
        styled = true;
        borders |= style_operand(id).is_some_and(|p| p.border_style_side().is_some());
        let paint = paint::field(id.name()).is_some()
            || id == exact_kernel_style::StyleId::PlaceholderColor;
        // A literal a metric column decides has an answer for each column that gives it
        // one, and none from the column this process shows.
        if let Some(v) = exact_core_plan::literal_value(p, &b) {
            let mut decided = false;
            for &col in metric_cols {
                if let Some(value) = style::metric_with_roles(p, &b, &v, col, allow_roles) {
                    named |= matches!(value, StyleValue::NamedFont(_));
                    let (guard, not) = (style_guard_for(p, &v)?, if b.written { "" } else { "!" });
                    metrics.insert(format!("({}, {col:?}) if {not}b.written && {guard} => Some(exact_core_plan::StyleValue::{value:?}),", b.id));
                    decided = true;
                }
            }
            if decided {
                baked = true;
                continue;
            }
        }
        if let Some(value) = exact_core_plan::linked_literal(p, &b, base_links) {
            let v = exact_core_plan::literal_value(p, &b)?;
            arm(style_guard_for(p, &v)?, Declaration::Set(value))?;
            baked = true;
            continue;
        }
        if paint || id == exact_kernel_style::StyleId::BoxShadow {
            if let Some(v) = exact_core_plan::literal_value(p, &b) {
                let declaration = parse_fn(p, &b, &v)?;
                paints |= paint && !matches!(declaration, Declaration::EmptyShadow);
                arm(style_guard_for(p, &v)?, declaration)?;
                continue;
            }
            if !paint {
                continue;
            }
        }
        let forms = exact_core_plan::guarded_forms::<{ exact_core_plan::GUARD_CALLS }>;
        let Some(forms) = forms(p, &b, parse_fn) else {
            if exact_core_plan::literal_value(p, &b).is_none() {
                if paint
                    && paint::field(id.name()).is_some_and(paint::PaintField::supports_open_scalar)
                {
                    paints = true;
                    bound_paint = true;
                    open_paint = true;
                    open_scalar = true;
                } else if !paint
                    && style_operand(id).is_some_and(exact_core_plan::open_style_supported)
                {
                    computed = true;
                    open_scalar = true;
                    if style_operand(id).is_some_and(|p| {
                        p.border_width_side().is_some() || p.border_style_side().is_some()
                    }) {
                        painted_edges.insert(b.id);
                    }
                }
            }
            continue;
        };
        computed |= !paint;
        paints |= paint;
        bound_paint |= paint;
        if style_operand(id)
            .is_some_and(|p| p.border_width_side().is_some() || p.border_style_side().is_some())
        {
            painted_edges.insert(b.id);
        }
        for (v, d) in forms {
            if !p.regions.is_empty()
                && style_operand(id)
                    .is_some_and(|prop| exact_core_plan::baked::selected(prop, &v, &d).is_some())
            {
                baked = true;
            }
            let guard = style_guard_for(p, &v)?;
            arm(guard, d)?;
        }
    }
    if !styled {
        return None;
    }
    let borders = if borders {
        "Some(exact_core_plan::read_border)"
    } else {
        "None"
    };
    let named = if named {
        "named: Some(exact_core_plan::NAMED_STYLES), "
    } else {
        ""
    };
    let typography_fn = if exact_core_plan::measures_typography(p) {
        if terminal_surface {
            Some("exact_core_layout::terminal::with_typography")
        } else {
            Some("exact_core_layout::with_typography")
        }
    } else {
        None
    };
    if arms.is_empty() && metrics.is_empty() && !open_scalar {
        let typo = match typography_fn {
            Some(f) => format!("typography: Some({f}), "),
            None => String::new(),
        };
        return Some(format!(
            "Some(&exact_core_plan::StyleUnit {{ borders: {borders}, {named}{typo}..exact_core_plan::SCALAR_STYLES }})"
        ));
    }
    let named = if named.is_empty() {
        "named: None, "
    } else {
        named
    };
    let mut out = format!("Some(&exact_core_plan::StyleUnit {{ borders: {borders}, {named}");
    // A unit whose every literal is a column's has no arm to read the value.
    let value = if arms.is_empty() && !open_scalar {
        "_"
    } else {
        "v"
    };
    let plan = if templates.is_empty() && !open_scalar {
        "_"
    } else {
        "p"
    };
    write!(out, "parse: |{plan}, b, {value}| {{ #[allow(unused_imports)] use exact_core_plan::{{Declaration::*, StyleValue::*, Direction as Dir, paint::{{ShadowLayer, ShadowColour::*}}}}; match b.id {{\n").unwrap();
    for arm in arms {
        writeln!(out, "        {arm}").unwrap();
    }
    if open_scalar {
        out.push_str("        _ => exact_core_plan::parse_scalar_open(p, b, v), } }, bind: ");
    } else {
        out.push_str("        _ => None, } }, bind: ");
    }
    let bind = if open_scalar {
        "bind_scalar_style"
    } else if guarded {
        "bind_guarded_style"
    } else {
        "bind_style"
    };
    if painted_edges.is_empty() {
        if computed {
            write!(out, "Some(exact_core_plan::{bind})").unwrap();
        } else {
            out.push_str("None");
        }
    } else {
        let fields = painted_edges
            .iter()
            .map(u16::to_string)
            .collect::<Vec<_>>()
            .join(" | ");
        let edge = if guarded {
            "bind_guarded_border"
        } else {
            "bind_border"
        };
        write!(out, "Some(|p,b,parse| match b.id {{ {fields} => exact_core_plan::{edge}(p,b,parse), _ => exact_core_plan::{bind}(p,b,parse) }})").unwrap();
    }
    if metrics.is_empty() {
        out.push_str(", metric: None");
    } else {
        out.push_str(", metric: Some(|_, b, v, column| { use exact_core_plan::StyleColumn::*; match (b.id, column) {\n");
        for arm in metrics {
            writeln!(out, "        {arm}").unwrap();
        }
        out.push_str("        _ => None, } })");
    }
    out.push_str(match (baked, guarded) {
        (true, true) => ", baked: Some(exact_core_plan::baked::prepare_guarded)",
        (true, false) => ", baked: Some(exact_core_plan::baked::prepare)",
        (false, _) => ", baked: None",
    });
    let paint_guards = if guarded && bound_paint {
        exact_core_plan::GUARD_CALLS
    } else {
        0
    };
    let paint = if open_paint {
        let selection = unread | paint_guards;
        format!("Some(const {{ &exact_core_plan::paint::dynamic_bound_with::<{selection}>() }})")
    } else {
        match (bound_paint, paints, unread | paint_guards) {
            (false, false, _) => "None".to_owned(),
            (true, _, 0) => "Some(&exact_core_plan::paint::BOUND)".to_owned(),
            (false, true, 0) => "Some(&exact_core_plan::paint::FIXED)".to_owned(),
            (true, _, selection) => {
                format!("Some(const {{ &exact_core_plan::paint::bound_with::<{selection}>() }})")
            }
            (false, ..) => {
                format!("Some(const {{ &exact_core_plan::paint::fixed_with::<{unread}>() }})")
            }
        }
    };
    write!(out, ", paint: {paint}, grid: ").unwrap();
    if templates.is_empty() {
        out.push_str("None");
    } else {
        let install = if terminal_surface {
            "exact_core_layout::terminal::install_grid_templates"
        } else {
            "exact_core_layout::templates::install"
        };
        out.push_str("Some({ const TRACKS: fn(&str) -> Option<&'static [exact_core_layout::templates::Track]> = |word| { use exact_core_layout::templates::{Breadth::*, Track::*}; match word {");
        for template in templates {
            out.push_str(&template);
        }
        write!(
            out,
            "_ => None, }} }}; exact_core_plan::GridLink {{ columns: |word| TRACKS(word).map(|t| t.len()), configure: |p, driver| {{ let rows = exact_core_plan::grid_literals(p).map(|(id, word)| Ok((id, TRACKS(word).ok_or(\"unlinked grid-template-columns value\")?.to_vec()))).collect::<Result<_, String>>()?; {install}(driver, rows) }} }} }})"
        )
        .unwrap();
    }
    let math = if math_roots.is_empty() {
        "None".to_owned()
    } else {
        let ops_src = math_ops
            .iter()
            .copied()
            .map(style::math::format_op)
            .collect::<Vec<_>>()
            .join(", ");
        format!(
            "Some(|d| {{ const MATH_TABLE: &exact_core_layout::math::MathTable = &{{ use exact_core_layout::math::{{MathOp as Op, ViewportAxis as Axis}}; exact_core_layout::math::MathTable {{ roots: &{math_roots:?}, ops: &[{ops_src}] }} }}; exact_core_layout::with_math(d, |id, env, signed, intern| exact_core_layout::math::eval_table(MATH_TABLE, id, env, signed, intern)) }})"
        )
    };
    let insets = if insets {
        "Some(exact_core::layout_seam::enable_insets)"
    } else {
        "None"
    };
    let typography = match typography_fn {
        Some(f) => format!("Some({f})"),
        None => "None".to_owned(),
    };
    write!(
        out,
        ", math: {math}, insets: {insets}, typography: {typography} }})"
    )
    .unwrap();
    Some(out)
}

fn style_guard_for(p: &Plan, v: &Value) -> Option<String> {
    Some(match v {
        Value::Option(None) => "matches!(v, exact_plan::Value::Option(None))".into(),
        Value::Number(n) => format!(
            "matches!(v, exact_plan::Value::Number(n) if n.to_bits() == {})",
            n.to_bits()
        ),
        s => {
            let raw = s.as_str()?;
            match theme_fixed_literal(p, raw).filter(|&resolved| resolved != raw) {
                Some(resolved) => format!("matches!(v.as_str(), Some({raw:?} | {resolved:?}))"),
                None => format!("v.as_str() == Some({raw:?})"),
            }
        }
    })
}
