use exact_engine_interim::Links;
use exact_kernel::StyleId;
use exact_motion::{Animations, Keyframes, Property::*, Transitions};
use exact_plan::{BindingKind, Opcode, Plan, StrId};
use sha2::{Digest, Sha256};
use std::{env, fs, path::PathBuf};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    if env::var("CARGO_CFG_TARGET_OS")? != "android" {
        return Ok(());
    }
    println!("cargo::rerun-if-env-changed=EXACT_ANDROID_PLAN");
    let file = env::var_os("EXACT_ANDROID_PLAN").ok_or("build Hello with exact-android-tool")?;
    // Cargo reruns for a missing input. A source file cannot contain this path.
    let name = file.to_str().filter(|s| !s.contains(['\n', '\r']));
    let watched = name.unwrap_or("build.rs/unwatchable-plan");
    println!("cargo::rerun-if-changed={watched}");
    let bytes = fs::read(&file)?;
    // The tool signs the plan it staged only if it is the one this script admitted.
    let digest = Sha256::digest(&bytes);
    println!("cargo::rustc-env=EXACT_ANDROID_PLAN_SHA256={digest:x}");
    let plan = Plan::decode(&bytes).map_err(|e| format!("decode the compiled Hello plan: {e}"))?;
    let mut required = Links::required(&plan);
    // The runner's roster leaves out its font-axis engine, which plays the font rows a
    // transition or a played keyframes rule moves.
    if moves_font(&plan) {
        required.runner.text_axes = Links::ALL.runner.text_axes;
    }
    let mut selected = Links::CORE;
    let mut source = String::new();
    macro_rules! select {
        ($($($field:ident).+),+) => {$(
            if required.$($field).+.is_some() {
                selected.$($field).+ = required.$($field).+;
                source.push_str(concat!("links.", stringify!($($field).+), " = exact_engine_interim::Links::ALL.", stringify!($($field).+), ";\n"));
            }
        )+};
    }
    select!(router, runner.components, runner.format);
    select!(runner.geometry, runner.keyframes, runner.text_axes);
    if required.runner.text_axes.is_some() && selected.runner.text_axes.is_none() {
        return Err("Hello's product links do not admit its plan: missing links: text_axes; supply these capability links".into());
    }
    selected
        .check(&plan)
        .map_err(|e| format!("Hello's product links do not admit its plan: {e}"))?;
    let links = if source.is_empty() {
        "exact_engine_interim::Links::CORE".into()
    } else {
        format!("{{ let mut links = exact_engine_interim::Links::CORE;\n{source}links }}\n")
    };
    let dir = PathBuf::from(env::var_os("OUT_DIR").ok_or("Cargo did not supply OUT_DIR")?);
    fs::write(dir.join("links.rs"), links).map_err(Into::into)
}

/// Whether a transition or a played `@keyframes` rule can move a font row. Non-constant or
/// unparseable bindings are treated conservatively.
fn moves_font(plan: &Plan) -> bool {
    let font = [FontWeight, FontStretch, FontVariationSettings];
    let kf_font = |name: Option<&str>| {
        plan.keyframes.iter().any(|r| {
            name.is_none_or(|n| plan.str(r.name) == n)
                && Keyframes::parse(plan.str(r.css))
                    .map_or(true, |k| k.properties().iter().any(|p| font.contains(p)))
        })
    };
    plan.bindings.iter().any(|b| {
        let val = match plan.read_code(plan.code(b.expr)).0 {
            [op, a, b, c, d, r] if *op == Opcode::Str as u8 && *r == Opcode::Return as u8 => {
                let id = u32::from_le_bytes([*a, *b, *c, *d]);
                plan.strings.get(id as usize).map(|_| plan.str(StrId(id)))
            }
            _ => None,
        };
        match (b.kind, StyleId::from_bit(u32::from(b.id))) {
            (BindingKind::Style, Some(StyleId::Transition)) => val.is_none_or(|s| {
                Transitions::parse(s).map_or(true, |l| {
                    l.0.iter()
                        .any(|t| font.iter().any(|p| t.property.covers(*p)))
                })
            }),
            (BindingKind::Style, Some(StyleId::Animation | StyleId::ExitAnimation)) => match val {
                None => kf_font(None),
                Some(s) => Animations::parse(s)
                    .map_or(true, |l| l.0.iter().any(|a| kf_font(Some(&a.name)))),
            },
            _ => false,
        }
    })
}
