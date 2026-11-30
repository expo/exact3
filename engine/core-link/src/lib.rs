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
use exact_plan::{Opcode, Plan, Value};
use std::{collections::BTreeSet, fmt::Write};

mod style;
/// The current engine's rule for a binding written as a literal: a field's value policy.
pub use exact_runner::vm::is_literal;
/// The current engine's style parser for one declaration.
pub use style::parse as parse_style;

/// Every link, each answering at run time: the dynamic loader's.
pub const DYNAMIC: Links = Links {
    layout: Some(exact_core_layout::driver_all_without_inline),
    body: exact_core_eval::lower,
    run: Some(exact_core_eval::run),
    styles: Some(StyleUnit {
        parse: style::parse,
        bind: Some(exact_core_plan::bind_style),
    }),
    routes: Some(ROUTES),
    regions: Some(KEYED_REGIONS),
    clips: Some(CLIPS),
    data: Some(exact_core_plan::SOURCES),
    fetches: Some(exact_core_fetch::FETCHES),
    theme: Some(exact_core_plan::THEME),
};

/// Inspect table rows and referenced bodies, without issuing work or booting.
pub fn admit(plan: &Plan) -> Result<Admission, String> {
    DYNAMIC.admit(plan)
}

/// Compile a complete admitted stateless plan to the core wire format. Root
/// constraints are supplied by the host in 1/64 px.
pub fn translate(plan: &Plan, space: Constraints) -> Result<Vec<u8>, String> {
    exact_core_plan::translate(plan, space, DYNAMIC)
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
    exact_core_plan::boot_selected(plan, session_id, space, location, now, DYNAMIC)
}

/// The layout driver a plan's product links, as the path the generated links name.
/// Each solver is linked where a display form names it: a literal's keyword, or a
/// closed alternative of a computed binding. An open domain names them all.
pub fn layout_link(p: &Plan) -> &'static str {
    let forms = exact_core_plan::display_forms(p);
    let names = |solver: fn(&str) -> bool| {
        forms
            .as_ref()
            .is_none_or(|forms| forms.iter().any(|form| solver(form)))
    };
    let grid = names(|form| form == "grid");
    let flex = names(|form| !matches!(form, "block" | "none" | "grid"));
    let buttons = p.nodes.iter().any(|n| exact_core_plan::button_box(p, &n));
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
    let layout = layout_link(p);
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
    let styles = linked_styles(p).unwrap_or_else(|| "None".into());
    let data = if !exact_core_plan::uses_data(p, &admission.used) {
        "None"
    } else if !admission.used.contains_key("opcode.Send") {
        "Some(exact_core_plan::READS)"
    } else {
        match (
            admission.used.contains_key("send.sources"),
            admission.used.contains_key("send.scheduled"),
        ) {
            (true, true) => "Some(exact_core_plan::SOURCES)",
            (true, false) => "Some(exact_core_plan::CALL_SENDS)",
            (false, true) => "Some(exact_core_plan::SCHEDULED_HTTP_SENDS)",
            (false, false) => "Some(exact_core_plan::HTTP_SENDS)",
        }
    };
    let fetches = if p.fetches.is_empty() {
        "None"
    } else {
        "Some(exact_core_fetch::FETCHES)"
    };
    let theme = if p.theme.is_empty() {
        "None"
    } else {
        "Some(exact_core_plan::THEME)"
    };
    writeln!(
        out,
        "    run: {run},\n    layout: {layout},\n    routes: {routes},\n    regions: {regions},\n    clips: {clips},\n    styles: {styles},\n    data: {data},\n    fetches: {fetches},\n    theme: {theme},\n}}"
    )
    .unwrap();
    Ok(out)
}

/// The styles reached by the plan's computed bindings, lowered before product link.
pub fn linked_styles(p: &Plan) -> Option<String> {
    use std::fmt::Write;
    let mut arms = std::collections::BTreeSet::new();
    let mut computed = false;
    for b in p.bindings.iter() {
        if b.kind != exact_plan::BindingKind::Style {
            continue;
        }
        let mut arm = |guard: String, d: Declaration| {
            let expr = match d {
                Declaration::Set(StyleValue::Direction(d)) => format!("Set(Direction(Dir::{d:?}))"),
                Declaration::Set(v) => format!("Set({v:?})"),
                Declaration::Clear => "Clear".into(),
                Declaration::EmptyShadow => "EmptyShadow".into(),
                Declaration::PlaceholderColour(pair) => format!("PlaceholderColour({pair:?})"),
                Declaration::Invalid(s) => format!("Invalid({s:?}.into())"),
            };
            arms.insert(format!(
                "{} if b.written == {} && {guard} => Some({expr}),",
                b.id, b.written
            ));
        };
        if matches!(
            exact_kernel::StyleId::from_bit(u32::from(b.id)),
            Some(exact_kernel::StyleId::BoxShadow | exact_kernel::StyleId::PlaceholderColor)
        ) {
            if let Some(id) = exact_core_plan::direct(p.code(b.expr), Opcode::Str) {
                let s = p.str(exact_plan::StrId(id));
                arm(
                    format!("v.as_str() == Some({s:?})"),
                    parse_style(p, &b, &Value::str(s))?,
                );
            }
            continue;
        }
        let Some(forms) = exact_core_plan::forms(p, &b, parse_style) else {
            continue;
        };
        computed = true;
        for (v, d) in forms {
            let guard = match v {
                Value::Number(n) => format!(
                    "matches!(v, exact_plan::Value::Number(n) if n.to_bits() == {})",
                    n.to_bits()
                ),
                v => format!("v.as_str() == Some({:?})", v.as_str()?),
            };
            arm(guard, d);
        }
    }
    if arms.is_empty() {
        return None;
    }
    let mut out = String::from("Some(exact_core_plan::StyleUnit { parse: |_, b, v| { #[allow(unused_imports)] use exact_core_plan::{Declaration::*, StyleValue::*, Direction as Dir}; match b.id {\n");
    for arm in arms {
        writeln!(out, "        {arm}").unwrap();
    }
    out.push_str("        _ => None, } }, bind: ");
    out.push_str(if computed {
        "Some(exact_core_plan::bind_style)"
    } else {
        "None"
    });
    out.push_str(" })");
    Some(out)
}
