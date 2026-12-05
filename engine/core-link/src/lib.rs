//! The build-time and dynamic side of the core: emit a plan's selected links at build
//! time, and admit and boot any plan with every link. The runner and the kernel's
//! style parser are dependencies of this crate only, so a generated product, which
//! names only `exact-core-plan` and its own links, compiles neither.
#![forbid(unsafe_code)]
use exact_core::layout_seam::Constraints;
use exact_core_plan::{
    Admission, Declaration, Direction, Links, Session, StyleColumn, StyleUnit, StyleValue, CLIPS,
    ROUTES,
};
use exact_plan::{Plan, Value};
use std::{collections::BTreeSet, fmt::Write};

use exact_core_plan::{paint, style_operand, THEME};
mod style;

/// Emit the native collection entries named by the admitted plan's census.
pub fn emit_collection(plan: &exact_plan::collection::CollectionPlan) -> String {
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
    links
}
/// Whether a binding's bytecode evaluates purely to a literal (walking unsettled derives).
pub fn is_literal(plan: &Plan, code: &[u8]) -> bool {
    let mut stack = vec![code];
    let mut seen_derives = BTreeSet::new();
    while let Some(bytes) = stack.pop() {
        let mut r = exact_plan::bytes::Reader::new(bytes);
        while !r.is_empty() {
            let Ok((op, args)) = exact_core_eval::instruction(&mut r) else {
                return false;
            };
            match op {
                exact_plan::Opcode::Number
                | exact_plan::Opcode::Bool
                | exact_plan::Opcode::Str
                | exact_plan::Opcode::None
                | exact_plan::Opcode::Unit
                | exact_plan::Opcode::Some
                | exact_plan::Opcode::Return => {}
                exact_plan::Opcode::LoadDerive => {
                    let id = args[0] as u32;
                    let Some(row) = plan.unsettled_body(id) else {
                        return false;
                    };
                    if seen_derives.insert(id) {
                        stack.push(plan.code(row.body));
                    }
                }
                _ => return false,
            }
        }
    }
    true
}
/// The current engine's style parser for one declaration.
pub use style::parse as parse_style;

/// The run style of a measured text before its own rows: the kernel's initial run style,
/// written out because building it from the style rows links the whole row table.
#[inline(always)]
pub fn initial_measure_style() -> exact_scene::text::TextStyle {
    exact_scene::text::TextStyle {
        font_size: 16.,
        font_weight: 400,
        font_style: Default::default(),
        font_stretch: 100.,
        font_variations: Default::default(),
        font_optical_sizing: Default::default(),
        font_family: 0,
        line_height: None,
        letter_spacing: 0.,
        font_variant_numeric: 0,
        font_variant_ligatures: 0,
        font_features: Default::default(),
        bold_text: false,
    }
}

/// The paragraph of a measured text before its own rows: the initial paragraph,
/// with `strut` as its strut.
#[inline(always)]
pub fn initial_measure_paragraph(
    strut: exact_scene::text::TextStyle,
) -> exact_scene::text::Paragraph {
    exact_scene::text::Paragraph {
        markup: Default::default(),
        strut,
        direction: Default::default(),
        text_align: exact_style_api::TextAlign::Left,
        line_clamp: 0,
        text_overflow: Default::default(),
        overflow_wrap: Default::default(),
        white_space: Default::default(),
        text_wrap_style: Default::default(),
        text_indent: 0.,
        hyphens: Default::default(),
        text_box_trim: Default::default(),
        text_box_edge: Default::default(),
    }
}

/// Build the single-run `TextMeasureRequest` for `r` and pass it to `measure`.
#[inline(always)]
pub fn measure_text<R>(
    r: &exact_core::layout_seam::TextRequest<'_>,
    measure: impl FnOnce(&exact_scene::text::TextMeasureRequest<'_>) -> R,
) -> R {
    use exact_scene::text::{AxisOffer, Paragraph, TextMeasureRequest, TextRun, TextStyle};
    let base = initial_measure_style();
    let plain = initial_measure_paragraph(base);
    let style = TextStyle {
        font_size: r.size,
        font_weight: r.weight,
        font_style: exact_style_api::FontStyle::from_wire(r.face.slant).unwrap_or_default(),
        font_family: r.face.family,
        font_variant_numeric: r.face.numeric,
        line_height: r.leading,
        letter_spacing: r.letter_spacing,
        ..base
    };
    let direction = match r.direction {
        exact_core_plan::Direction::Ltr => exact_style_api::Direction::Ltr,
        exact_core_plan::Direction::Rtl => exact_style_api::Direction::Rtl,
    };
    let alignment = r
        .alignment
        .checked_sub(1)
        .and_then(exact_style_api::TextAlign::from_wire)
        .unwrap_or(exact_style_api::TextAlign::Start);
    let white_space = if r.field {
        exact_style_api::WhiteSpace::PreWrap
    } else {
        match r.white_space {
            1 => exact_style_api::WhiteSpace::Nowrap,
            2 => exact_style_api::WhiteSpace::Pre,
            3 => exact_style_api::WhiteSpace::PreWrap,
            4 => exact_style_api::WhiteSpace::PreLine,
            _ => plain.white_space,
        }
    };
    let text_overflow = if r.text_overflow == 1 {
        exact_style_api::TextOverflow::Ellipsis
    } else {
        plain.text_overflow
    };
    let runs = [TextRun::new(r.text, style)];
    measure(&TextMeasureRequest {
        runs: &runs,
        paragraph: Paragraph {
            strut: style,
            direction,
            text_align: alignment.physical(direction),
            line_clamp: u32::from(r.line_clamp),
            text_overflow,
            white_space,
            ..plain
        },
        width: if r.min_content {
            AxisOffer::MinContent
        } else if r.width.is_finite() {
            AxisOffer::Definite(r.width)
        } else {
            AxisOffer::MaxContent
        },
        height: AxisOffer::MaxContent,
        exclusions: &[],
        atoms: Default::default(),
    })
}

/// Every link, each answering at run time: the dynamic loader's. Its style parser is given
/// no metric column and refuses a value one decides; [`dynamic`] is these links for a
/// session in a column.
pub const DYNAMIC: Links = Links {
    product: None,
    opcodes: exact_core_eval::supports,
    property_mask: exact_core_plan::PROPERTY_WORDS
        | exact_core_plan::LISTS
        | exact_core_plan::DELIVERED
        | exact_core_plan::UNREAD_ROWS
        | exact_core_plan::GUARD_CALLS
        | exact_core_plan::NATIVE_BAR
        | exact_core_plan::TABS,
    style_column: None,
    layout: Some(exact_core_layout::driver_all_without_inline),
    body: exact_core_eval::lower,
    run: Some(exact_core_eval::run),
    styles: Some(&StyleUnit {
        borders: Some(exact_core_plan::read_border),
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
            { exact_core_plan::UNREAD_ROWS | exact_core_plan::GUARD_CALLS },
        >(),
        |program, p, region, scope, kept| {
            exact_core_plan::delivered_tabs(program, p, region, scope, kept, |p, region| {
                Some(delivered(p).find(|fed| fed.0 == region)?.1)
            })
        },
    )),
    clips: Some(CLIPS),
    data: Some(&exact_core_plan::SOURCES.with_members().with_viewport()),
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
};

/// The regions of a delivered list and their resources, found in the plan as it runs: the
/// links of a product name its plan's own.
fn delivered(p: &Plan) -> impl Iterator<Item = (u32, u32)> {
    exact_core_plan::delivered_regions(p).into_iter()
}

/// The paint unit of a session that can load any plan: its walk passes by every row of
/// the admission table with no unit.
const BOUND_PAINT: paint::PaintUnit = paint::bound_with::<{ exact_core_plan::UNREAD_ROWS }>();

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
/// process's switch (`exact_kernel::style::metrics::set_column`).
pub const fn dynamic(column: StyleColumn) -> Links {
    const fn unit<const COLUMN: usize>() -> StyleUnit {
        StyleUnit {
            borders: Some(exact_core_plan::read_border),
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

/// The column a call that builds no session is in: the one the process shows, read once
/// as the call's input.
fn hostless() -> Links {
    dynamic(exact_style_api::css::metrics::column())
}

/// Inspect table rows and referenced bodies, without issuing work or booting.
pub fn admit(plan: &Plan) -> Result<Admission, String> {
    hostless().admit(plan)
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
    let index = exact_style_api::css::relative::column_index(column);
    let inputs = exact_core::layout_seam::SessionInputs::with_column(session_id, index)
        .ok_or("the column names no text style column")?;
    exact_core_plan::boot_selected(plan, inputs, space, location, now, dynamic(column))
}

/// The layout driver a plan's product links, as the path the generated links name.
/// Each solver is linked where a display form names it: a literal's keyword, or a
/// closed alternative of a computed binding. An open domain names them all.
pub fn layout_link(p: &Plan) -> &'static str {
    let (flex, grid) = exact_core_plan::solvers::<{ exact_core_plan::GUARD_CALLS }>(p);
    let buttons = p.nodes.iter().any(|n| exact_core_plan::button_box(p, &n));
    driver(p, flex, grid, buttons)
}

/// Of the flex solver's drivers the plan takes one whose frames lay a column out again from
/// the layout it kept only where a container of it may be a column.
fn driver(p: &Plan, flex: bool, grid: bool, buttons: bool) -> &'static str {
    if flex && exact_core_plan::needs_layout(p) && !exact_core_plan::flex_columns(p) {
        return match (grid, buttons) {
            (true, true) => "Some(exact_core_layout::driver_grid_rows_buttons_without_inline)",
            (true, false) => "Some(exact_core_layout::driver_grid_rows_without_inline)",
            (false, true) => "Some(exact_core_layout::driver_rows_buttons_without_inline)",
            (false, false) => "Some(exact_core_layout::driver_rows_without_inline)",
        };
    }
    match (exact_core_plan::needs_layout(p), grid, flex, buttons) {
        (false, ..) => "None",
        (true, true, true, true) => "Some(exact_core_layout::driver_all_without_inline)",
        (true, true, true, false) => "Some(exact_core_layout::driver_grid_flex_without_inline)",
        (true, true, false, true) => "Some(exact_core_layout::driver_grid_buttons_without_inline)",
        (true, true, false, false) => "Some(exact_core_layout::driver_grid_without_inline)",
        (true, false, true, true) => "Some(exact_core_layout::driver_flex_buttons_without_inline)",
        (true, false, true, false) => "Some(exact_core_layout::driver_flex_without_inline)",
        (true, false, false, true) => {
            "Some(exact_core_layout::driver_block_buttons_without_inline)"
        }
        (true, false, false, false) => "Some(exact_core_layout::driver_block_without_inline)",
    }
}

/// A Rust expression for the plan's runtime links. Matching the complete
/// wire body prevents a different plan's operand from selecting stale code.
pub fn emit(p: &Plan) -> Result<String, String> {
    // Admitted as a product carries it: a literal a column decides by its answer for each
    // column, and no other value a column decides. The column is the building process's.
    let admission = DYNAMIC
        .in_column(exact_style_api::css::metrics::column())
        .admit(p)?;
    admission.require_supported()?;
    let session = exact_core_plan::needs_session(p, &admission.used, DYNAMIC.opcodes);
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
    let layout = driver(p, flex, grid, buttons);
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
    // The rows of the admission table with no unit that the plan declares: the product
    // selects those, in its table and in each link that walks a node's style bindings.
    let unread = exact_core_plan::unread_rows(p);
    // The table's `guards` block, where a guard of the plan makes a call it names.
    let rows = unread | exact_core_plan::guard_calls(p);
    // The keyed regions that match at the places of a fetched list, and the resources they
    // read, are named here, in the decoder and the occurrences: a plan that has none selects
    // neither, and no product decides which it has.
    let delivered = exact_core_plan::delivered_regions(p);
    let resources: BTreeSet<_> = delivered.iter().map(|fed| fed.1.to_string()).collect();
    let delivers = !delivered.is_empty();
    let regions = if p.regions.is_empty() {
        None
    } else if panels {
        Some("tab_regions_with")
    } else if p
        .regions
        .iter()
        .any(|r| r.kind == exact_plan::RegionKind::Each)
    {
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
            format!("Some(exact_core_plan::delivering(exact_core_plan::RegionLinks {{ interval: |p| exact_core_plan::delivered_interval(p, &[{own}]), ..exact_core_plan::{with}::<{rows}>() }}, |program, p, region, scope, kept| exact_core_plan::delivered_{occurrences}(program, p, region, scope, kept, |_, region| match region {{ {fed}_ => None }})))")
        }
        Some(with) => format!("Some(exact_core_plan::{with}::<{rows}>())"),
    };
    let mut edges = BTreeSet::new();
    let styles = style_entries(p, &mut edges, unread).unwrap_or_else(|| "None".into());
    let mut data = "None".to_owned();
    if exact_core_plan::uses_data(p, &admission.used) {
        let link = if !admission.used.contains_key("opcode.Send") {
            "READS"
        } else {
            match (
                admission.used.contains_key("send.sources"),
                admission.used.contains_key("send.scheduled"),
            ) {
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
            format!("Some(exact_core_fetch::listing({link}, |p, row, ty, body, held| exact_core_fetch::listed(p, row, ty, body, held, |_, resource| matches!(resource, {asks}))))")
        }
    };
    let theme = if p.theme.is_empty() {
        "None"
    } else {
        "Some(exact_core_plan::THEME)"
    };
    let columns = if panels {
        "Some(&exact_core_plan::TAB_COLUMNS)"
    } else if exact_core_plan::needs_columns(p) {
        "Some(&exact_core_plan::COLUMNS)"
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
    if delivers {
        property_mask |= exact_core_plan::DELIVERED;
    }
    // The navigation choices, by what the plan sets and declares.
    property_mask |= rows | exact_core_plan::native_bar(p) | exact_core_plan::tabs(p);
    writeln!(
        out,
        "    product: Some(&exact_core_plan::Product {{ flex: {flex}, grid: {grid}, buttons: {buttons}, bound_edges: &{edges:?} }}),\n    property_mask: {property_mask},\n    style_column: None,\n    run: {run},\n    layout: {layout},\n    routes: {routes},\n    regions: {regions},\n    clips: {clips},\n    styles: {styles},\n    data: {data},\n    fetches: {fetches},\n    theme: {theme},\n    columns: {columns},\n}}"
    )
    .unwrap();
    Ok(out)
}

/// The styles reached by the plan's computed bindings, lowered before product link.
pub fn linked_styles(p: &Plan) -> Option<String> {
    style_entries(p, &mut BTreeSet::new(), exact_core_plan::unread_rows(p))
}

fn style_entries(p: &Plan, painted_edges: &mut BTreeSet<u16>, unread: u16) -> Option<String> {
    use std::fmt::Write;
    let mut arms = std::collections::BTreeSet::new();
    let mut metrics = BTreeSet::new();
    let mut styled = false;
    let mut borders = false;
    let mut computed = false;
    let mut paints = false;
    let mut bound_paint = false;
    let mut baked = false;
    // A declaration that can name a text style: the product links the styles' reader.
    let mut named = false;
    // A product whose plan has a guard that calls reads each binding's alternatives, and
    // bakes them, by the links that admit the call.
    let guarded = exact_core_plan::guard_calls(p) != 0;
    for b in p.bindings.iter() {
        named |= exact_core_plan::names_text_style(p, &b, DYNAMIC);
        if b.kind != exact_plan::BindingKind::Style {
            styled |= b.kind == exact_plan::BindingKind::Prop
                && b.id == exact_scene_schema::PropId::FontShorthand as u16;
            continue;
        }
        let mut arm = |guard: String, d: Declaration| {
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
                Declaration::Set(StyleValue::GridRepeat(r)) => {
                    format!("Set(GridRepeat(exact_core::style_ir::grid::{r:?}))")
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
                        (F::Tint, V::Current) => {
                            "tint(exact_core_plan::paint::Tint::Current)".into()
                        }
                        (F::Tint, V::Role(r)) => {
                            format!("tint(exact_core_plan::paint::Tint::Role({r}))")
                        }
                        (F::Tint, V::Pair(c)) => {
                            format!("tint(exact_core_plan::paint::Tint::Pair({c:?}))")
                        }
                        (F::ObjectFit, V::Fit(i)) => format!("fit({i})"),
                        (F::Corner(i), V::Em(n)) => format!("em({i}, {n})"),
                        (F::Corner(i), V::Points(n)) => format!("points({i}, {n})"),
                        (F::Corner(i), V::Percent(n)) => format!("percent({i}, {n})"),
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
        };
        let id = exact_style_api::StyleId::from_bit(u32::from(b.id))?;
        if exact_core_plan::unread_style(id) {
            continue;
        }
        styled = true;
        borders |= style_operand(id).is_some_and(|p| p.border_style_side().is_some());
        let paint =
            paint::field(id.name()).is_some() || id == exact_style_api::StyleId::PlaceholderColor;
        // A literal a metric column decides has an answer for each column that gives it
        // one, and none from the column this process shows.
        if let Some(v) = exact_core_plan::literal_value(p, &b) {
            let mut decided = false;
            for col in METRIC_COLUMNS {
                if let Some(value) = style::metric(p, &b, &v, col) {
                    named |= matches!(value, StyleValue::NamedFont(_));
                    let (guard, not) = (style_guard(&v)?, if b.written { "" } else { "!" });
                    metrics.insert(format!("({}, {col:?}) if {not}b.written && {guard} => Some(exact_core_plan::StyleValue::{value:?}),", b.id));
                    decided = true;
                }
            }
            if decided {
                baked = true;
                continue;
            }
        }
        if let Some(value) = exact_core_plan::linked_literal(p, &b, DYNAMIC) {
            let v = exact_core_plan::literal_value(p, &b)?;
            arm(style_guard(&v)?, Declaration::Set(value));
            baked = true;
            continue;
        }
        if paint || id == exact_style_api::StyleId::BoxShadow {
            if let Some(v) = exact_core_plan::literal_value(p, &b) {
                let declaration = parse_style(p, &b, &v)?;
                paints |= paint && !matches!(declaration, Declaration::EmptyShadow);
                arm(style_guard(&v)?, declaration);
                continue;
            }
            if !paint {
                continue;
            }
        }
        let forms = exact_core_plan::guarded_forms::<{ exact_core_plan::GUARD_CALLS }>;
        let Some(forms) = forms(p, &b, parse_style) else {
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
            let guard = style_guard(&v)?;
            arm(guard, d);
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
    if arms.is_empty() && metrics.is_empty() {
        return Some(format!("Some(&exact_core_plan::StyleUnit {{ borders: {borders}, {named}..exact_core_plan::SCALAR_STYLES }})"));
    }
    let named = if named.is_empty() {
        "named: None, "
    } else {
        named
    };
    let mut out = format!("Some(&exact_core_plan::StyleUnit {{ borders: {borders}, {named}");
    // A unit whose every literal is a column's has no arm to read the value.
    let value = if arms.is_empty() { "_" } else { "v" };
    write!(out, "parse: |_, b, {value}| {{ #[allow(unused_imports)] use exact_core_plan::{{Declaration::*, StyleValue::*, Direction as Dir, paint::{{ShadowLayer, ShadowColour::*}}}}; match b.id {{\n").unwrap();
    for arm in arms {
        writeln!(out, "        {arm}").unwrap();
    }
    out.push_str("        _ => None, } }, bind: ");
    let bind = if guarded {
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
        write!(out, "Some(|p,b,parse| match b.id {{ {fields} => exact_core_plan::bind_border(p,b,parse), _ => exact_core_plan::{bind}(p,b,parse) }})").unwrap();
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
    let paint = match (bound_paint, paints, unread) {
        (false, false, _) => "None".to_owned(),
        (true, _, 0) => "Some(&exact_core_plan::paint::BOUND)".to_owned(),
        (false, true, 0) => "Some(&exact_core_plan::paint::FIXED)".to_owned(),
        (true, ..) => {
            format!("Some(const {{ &exact_core_plan::paint::bound_with::<{unread}>() }})")
        }
        (false, ..) => {
            format!("Some(const {{ &exact_core_plan::paint::fixed_with::<{unread}>() }})")
        }
    };
    write!(out, ", paint: {paint} }})").unwrap();
    Some(out)
}

fn style_guard(v: &Value) -> Option<String> {
    Some(match v {
        Value::Number(n) => format!(
            "matches!(v, exact_plan::Value::Number(n) if n.to_bits() == {})",
            n.to_bits()
        ),
        s => format!("v.as_str() == Some({:?})", s.as_str()?),
    })
}
