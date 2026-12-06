//! The incremental core as a second subject of the E18 measurements (LLP 1172.005 E18,
//! LLP 1190 C9): the same plans, inputs, measurer and counter `engine/cost` uses on the
//! current engine, through `engine/api`.
#![forbid(unsafe_code)]
pub mod calibrate;
pub mod classes;
pub mod drive;
pub mod judge;
pub mod notes;
mod sources;
pub use sources::keyed as keyed_source;
pub use sources::list as list_source;
pub use sources::parent as parent_source;
pub use sources::repeated as repeated_source;
pub use sources::scroll as scroll_source;
pub use sources::signed_nan as signed_nan_source;

use exact_core_engine::{CoreEngine, HostInputs};
use exact_engine_api::*;
use exact_plan::Plan;
use std::rc::Rc;

pub use exact_engine_cost::Font;

/// A compiled plan, shared: each subject built on it holds a count and no copy, so a
/// reading of a core engine's construction holds none of the plan's own cost.
pub fn decode(bytes: &[u8]) -> Rc<Plan> {
    Rc::new(Plan::decode(bytes).expect("a compiled plan decodes"))
}

/// The keys the core's admission still refuses for a plan, with their counts.
pub fn missing(plan: &Plan) -> Vec<(String, usize)> {
    match exact_core_link::DYNAMIC.admit(plan) {
        Ok(a) => a.missing.into_iter().collect(),
        Err(e) => vec![(e, 1)],
    }
}

/// `engine/cost`'s viewport at a body font; the comparison reads both engines at 16 points,
/// `engine/cost` reads the current engine at 17.
pub const fn viewport(font: f32) -> Viewport {
    Viewport {
        font,
        ..exact_engine_interim::DEFAULT_VIEWPORT
    }
}
/// The viewport both subjects share in the comparison.
pub const VIEWPORT: Viewport = viewport(16.);

/// The current engine as `engine/cost` constructs it (every link), at a body font.
pub fn interim_at(plan: &[u8], font: f32) -> exact_engine_interim::Interim {
    let links = exact_engine_interim::Links::ALL;
    let v = viewport(font);
    exact_engine_interim::Interim::from_plan(plan, 7, Box::new(Font), v, links).unwrap()
}
/// The current engine on the shared viewport.
pub fn interim(plan: &[u8]) -> exact_engine_interim::Interim {
    interim_at(plan, 16.)
}

fn host() -> HostInputs {
    HostInputs {
        viewport: VIEWPORT,
        platform: Box::new(Font),
        column: exact_kernel::style::metrics::column(),
    }
}
/// The core with every link answering at run time, as a delivered plan runs: the
/// selection the earlier readings measured, which walks the theme on every region render
/// of a plan that has none.
pub fn core(plan: &Rc<Plan>) -> Result<CoreEngine, String> {
    CoreEngine::new(plan, 7, host())
}

/// Each measured plan as its product runs it: the plan bytes the build compiled and the
/// links generated for them, so nothing the generated product omits is linked or run.
pub mod product {
    use super::*;
    macro_rules! product {
        ($name:ident, $plan:literal, $links:literal) => {
            pub mod $name {
                use super::*;
                pub const BYTES: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), $plan));
                pub const LINKS: exact_core_plan::Links =
                    include!(concat!(env!("OUT_DIR"), $links));
                pub type Core = CoreEngine<
                    { LINKS.data.is_some() },
                    { exact_core_engine::edits(&LINKS) },
                    { exact_core_engine::routes(&LINKS) },
                    { LINKS.selection() },
                >;
                pub fn core(plan: &Rc<Plan>) -> Core {
                    Core::product(plan, 7, host(), LINKS).unwrap()
                }
                pub fn core_with_layout(
                    plan: &Rc<Plan>,
                    layout: exact_core::layout_seam::LayoutDriverFactory,
                ) -> Core {
                    let links = exact_core_plan::Links {
                        layout: Some(layout),
                        ..LINKS
                    };
                    Core::product(plan, 7, host(), links).unwrap()
                }
            }
        };
    }
    product!(hello, "/hello.plan", "/hello.links.rs");
    product!(press, "/press.plan", "/press.links.rs");
    product!(rows, "/rows.plan", "/rows.links.rs");
    product!(scroll, "/scroll.plan", "/scroll.links.rs");
    product!(parent, "/parent.plan", "/parent.links.rs");
    product!(list, "/list.plan", "/list.links.rs");
    product!(window, "/window.plan", "/window.links.rs");
    product!(notes, "/notes.plan", "/notes.links.rs");
}

/// The plan the current engine's Notes measurements compile, from the same source.
pub fn notes_plan() -> Vec<u8> {
    compiled("apps/notes/app.contract")
}
pub fn hello_plan() -> Vec<u8> {
    compiled("apps/hello/app.contract")
}
fn compiled(path: &str) -> Vec<u8> {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    contract::compile_path(&root.join(path)).unwrap().encode()
}

/// Every named work counter of a core engine, from its development counters' fields, as
/// `scene.`, `layout.` and `demand.` names.
pub fn counts<const DATA: bool, const EDITS: bool, const ROUTES: bool, const SELECT: u32>(
    e: &CoreEngine<DATA, EDITS, ROUTES, SELECT>,
) -> Vec<(String, u64)>
where
    CoreEngine<DATA, EDITS, ROUTES, SELECT>: exact_core_engine::DataPath,
{
    let Some((scene, layout, demand)) = e.work() else {
        return vec![];
    };
    let mut out = vec![];
    for (group, text) in [
        ("scene", format!("{scene:?}")),
        ("layout", format!("{layout:?}")),
        ("demand", format!("{demand:?}")),
    ] {
        out.extend(text.split(['{', '}', ',']).filter_map(|field| {
            let (name, value) = field.split_once(':')?;
            Some((
                format!("{group}.{}", name.trim()),
                value.trim().parse().ok()?,
            ))
        }));
    }
    out
}

/// The counted work between two readings of [`counts`], nonzero fields only. Layout
/// counters describe the session's last layout turn, so theirs is the later reading.
pub fn delta(before: &[(String, u64)], after: &[(String, u64)]) -> Vec<(String, i64)> {
    after
        .iter()
        .zip(before)
        .map(|((name, a), (_, b))| {
            let b = if name.starts_with("layout.") { 0 } else { *b };
            (name.clone(), *a as i64 - b as i64)
        })
        .filter(|(_, d)| *d != 0)
        .collect()
}
