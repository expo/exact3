//! The build-time and dynamic side of the core: emit a plan's selected links at build
//! time, and admit and boot any plan with every link. The runner and the kernel's
//! style parser are dependencies of this crate only, so a generated product, which
//! names only `exact-core-plan` and its own links, compiles neither.
#![forbid(unsafe_code)]
use exact_core::layout_seam::Constraints;
use exact_core_plan::{
    Admission, Declaration, Direction, Links, Session, StyleUnit, StyleValue, CLIPS, KEYED_REGIONS,
    ROUTES,
};
use exact_plan::{Plan, Value};
use std::{collections::BTreeSet, fmt::Write};

use exact_core_plan::{paint, style_operand, THEME};
mod style;
/// The current engine's rule for a binding written as a literal: a field's value policy.
pub use exact_runner::vm::is_literal;
/// The current engine's style parser for one declaration.
pub use style::parse as parse_style;

/// Every link, each answering at run time: the dynamic loader's.
pub const DYNAMIC: Links = Links {
    product: None,
    property_mask: exact_core_plan::PROPERTY_WORDS | exact_core_plan::LISTS,
    style_column: None,
    layout: Some(exact_core_layout::driver_all_without_inline),
    body: exact_core_eval::lower,
    run: Some(exact_core_eval::run),
    styles: Some(&StyleUnit {
        borders: Some(exact_core_plan::read_border),
        metric: Some(style::metric),
        baked: Some(exact_core_plan::baked::prepare),
        paint: Some(&paint::BOUND),
        parse: style::parse,
        bind: Some(exact_core_plan::bind_painted_style),
    }),
    routes: Some(ROUTES),
    regions: Some(KEYED_REGIONS),
    clips: Some(CLIPS),
    data: Some(&exact_core_plan::SOURCES.with_members().with_viewport()),
    fetches: Some(exact_core_fetch::FAILURE_RECORDS),
    theme: Some(exact_core_plan::THEME),
    columns: Some(&exact_core_plan::COLUMNS),
};

/// Inspect table rows and referenced bodies, without issuing work or booting.
pub fn admit(plan: &Plan) -> Result<Admission, String> {
    DYNAMIC
        .in_column(exact_kernel::style::metrics::column())
        .admit(plan)
}

/// Compile a complete admitted stateless plan to the core wire format. Root
/// constraints are supplied by the host in 1/64 px.
pub fn translate(plan: &Plan, space: Constraints) -> Result<Vec<u8>, String> {
    exact_core_plan::translate(
        plan,
        space,
        DYNAMIC.in_column(exact_kernel::style::metrics::column()),
    )
}

/// Boot under a fresh host-issued session identity.
pub fn boot(plan: &Plan, session_id: u64, space: Constraints) -> Result<Session<'_>, String> {
    boot_at(plan, session_id, space, "/", 0.0)
}

/// Boot with the location and monotonic clock supplied for this session.
pub fn boot_at<'p>(
    plan: &'p Plan,
    session_id: u64,
    space: Constraints,
    location: &str,
    now: f64,
) -> Result<Session<'p>, String> {
    exact_core_plan::boot_selected(
        plan,
        session_id,
        space,
        location,
        now,
        DYNAMIC.in_column(exact_kernel::style::metrics::column()),
    )
}

/// The layout driver a plan's product links, as the path the generated links name.
/// Each solver is linked where a display form names it: a literal's keyword, or a
/// closed alternative of a computed binding. An open domain names them all.
pub fn layout_link(p: &Plan) -> &'static str {
    let (flex, grid) = exact_core_plan::solvers(p);
    let buttons = p.nodes.iter().any(|n| exact_core_plan::button_box(p, &n));
    driver(p, flex, grid, buttons)
}

fn driver(p: &Plan, flex: bool, grid: bool, buttons: bool) -> &'static str {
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
    let admission = admit(p)?;
    admission.require_supported()?;
    let session = exact_core_plan::needs_session(p, &admission.used);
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
    let (flex, grid) = exact_core_plan::solvers(p);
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
    let regions = if p.regions.is_empty() {
        "None"
    } else if p
        .regions
        .iter()
        .any(|r| r.kind == exact_plan::RegionKind::Each)
    {
        "Some(exact_core_plan::KEYED_REGIONS)"
    } else {
        "Some(exact_core_plan::REGIONS)"
    };
    let mut edges = BTreeSet::new();
    let styles = style_entries(p, &mut edges).unwrap_or_else(|| "None".into());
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
    let fetches = if p.fetches.is_empty() {
        "None"
    } else if admission.used.contains_key("opcode.FailureMutation")
        || admission.used.contains_key("opcode.FailureResource")
    {
        "Some(exact_core_fetch::FAILURE_RECORDS)"
    } else {
        "Some(exact_core_fetch::FETCHES)"
    };
    let theme = if p.theme.is_empty() {
        "None"
    } else {
        "Some(exact_core_plan::THEME)"
    };
    let columns = if exact_core_plan::needs_columns(p) {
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
    writeln!(
        out,
        "    product: Some(&exact_core_plan::Product {{ flex: {flex}, grid: {grid}, buttons: {buttons}, bound_edges: &{edges:?} }}),\n    property_mask: {property_mask},\n    style_column: None,\n    run: {run},\n    layout: {layout},\n    routes: {routes},\n    regions: {regions},\n    clips: {clips},\n    styles: {styles},\n    data: {data},\n    fetches: {fetches},\n    theme: {theme},\n    columns: {columns},\n}}"
    )
    .unwrap();
    Ok(out)
}

/// The styles reached by the plan's computed bindings, lowered before product link.
pub fn linked_styles(p: &Plan) -> Option<String> {
    style_entries(p, &mut BTreeSet::new())
}

fn style_entries(p: &Plan, painted_edges: &mut BTreeSet<u16>) -> Option<String> {
    use std::fmt::Write;
    let mut arms = std::collections::BTreeSet::new();
    let mut metrics = BTreeSet::new();
    let mut styled = false;
    let mut borders = false;
    let mut computed = false;
    let mut paints = false;
    let mut bound_paint = false;
    let mut baked = false;
    for b in p.bindings.iter() {
        if b.kind != exact_plan::BindingKind::Style {
            styled |= b.kind == exact_plan::BindingKind::Prop
                && b.id == exact_kernel::PropId::FontShorthand as u16;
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
                Declaration::Set(StyleValue::Calc(c)) => {
                    format!("Set(Calc(exact_core::style_ir::{c:?}))")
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
        let id = exact_kernel::StyleId::from_bit(u32::from(b.id))?;
        styled = true;
        borders |= style_operand(id).is_some_and(|p| p.border_style_side().is_some());
        let paint =
            paint::field(id.name()).is_some() || id == exact_kernel::StyleId::PlaceholderColor;
        if let Some(v) = exact_core_plan::literal_value(p, &b).filter(|v| {
            !b.written
                && v.as_str()
                    .and_then(exact_kernel::style::metrics::named)
                    .is_some()
        }) {
            use exact_core_plan::StyleColumn::*;
            let guard = style_guard(&v)?;
            for col in [Web, Ios, Mac, Neutral, Material, Terminal] {
                if let Some(value) = style::metric(p, &b, &v, col) {
                    metrics.insert(format!("({}, {col:?}) if !b.written && {guard} => Some(exact_core_plan::StyleValue::{value:?}),", b.id));
                    baked = true;
                }
            }
            if baked && exact_core_plan::linked_literal(p, &b, DYNAMIC).is_some() {
                continue;
            }
        }
        if let Some(value) = exact_core_plan::linked_literal(p, &b, DYNAMIC) {
            let v = exact_core_plan::literal_value(p, &b)?;
            arm(style_guard(&v)?, Declaration::Set(value));
            baked = true;
            continue;
        }
        if paint || id == exact_kernel::StyleId::BoxShadow {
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
        let Some(forms) = exact_core_plan::forms(p, &b, parse_style) else {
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
    if arms.is_empty() && metrics.is_empty() {
        return Some(format!("Some(&exact_core_plan::StyleUnit {{ borders: {borders}, ..exact_core_plan::SCALAR_STYLES }})"));
    }
    let mut out = format!("Some(&exact_core_plan::StyleUnit {{ borders: {borders}, ");
    out.push_str("parse: |_, b, v| { #[allow(unused_imports)] use exact_core_plan::{Declaration::*, StyleValue::*, Direction as Dir, paint::{ShadowLayer, ShadowColour::*}}; match b.id {\n");
    for arm in arms {
        writeln!(out, "        {arm}").unwrap();
    }
    out.push_str("        _ => None, } }, bind: ");
    if painted_edges.is_empty() {
        out.push_str(if computed {
            "Some(exact_core_plan::bind_style)"
        } else {
            "None"
        });
    } else {
        let fields = painted_edges
            .iter()
            .map(u16::to_string)
            .collect::<Vec<_>>()
            .join(" | ");
        write!(out, "Some(|p,b,parse| match b.id {{ {fields} => exact_core_plan::bind_border(p,b,parse), _ => exact_core_plan::bind_style(p,b,parse) }})").unwrap();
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
    out.push_str(if baked {
        ", baked: Some(exact_core_plan::baked::prepare)"
    } else {
        ", baked: None"
    });
    out.push_str(if bound_paint {
        ", paint: Some(&exact_core_plan::paint::BOUND) })"
    } else if paints {
        ", paint: Some(&exact_core_plan::paint::FIXED) })"
    } else {
        ", paint: None })"
    });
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
