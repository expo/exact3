//! Standalone Canvas 2D selection and projection (LLP 1172.011 E10).
use crate::{
    census::Census,
    drawing_layout::{Layout, Writer},
    expr::Scope,
    plan::Plan,
    resource::quote,
};
use exact_kernel_style::NodeType;
use exact_plan::{Code, NodesRow};

#[path = "drawing_module.rs"]
mod module;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
};

pub(crate) const WRAPPER: &str = "position:relative;isolation:isolate;";
const STYLE: &str = "position:absolute;z-index:-1;pointer-events:none;border-radius:inherit;";

#[derive(Clone)]
struct Drawer {
    index: usize,
    layout: String,
    pixels: bool,
}

#[derive(Clone, Copy)]
pub(crate) enum Transport {
    Worker,
    PageTrial,
}

#[derive(Clone, Default)]
pub(crate) struct Drawings {
    by_name: BTreeMap<String, Drawer>,
    carrier: String,
}

impl Drawings {
    pub(crate) fn read(
        manifest: Option<&Value>,
        plan: &exact_plan::Plan,
        map: &contract::SourceMap,
        app: &Path,
        inputs: &mut BTreeMap<String, Vec<u8>>,
        assets: &mut BTreeMap<String, Vec<u8>>,
        transport: Transport,
        resolve: &mut crate::ResolveInput<'_>,
    ) -> Result<Self, String> {
        let Some(manifest) = manifest else {
            return Ok(Self::default());
        };
        let rows = manifest
            .as_object()
            .ok_or("web_drawers needs an object keyed by surface name")?;
        let mut drawings = BTreeMap::new();
        let mut modules = BTreeMap::new();
        let layouts = Layout::selected(plan, map, |name| rows.contains_key(name))?;
        let mut writers = BTreeSet::from([Writer::Number]);
        for layout in layouts.values() {
            layout.writers(&mut writers);
        }
        let writer_args = Writer::arguments(&writers);
        for (name, layout) in layouts {
            let row = &rows[name];
            if row.get("args").is_some() {
                return Err(format!("Drawer {name}: remove args from web_drawers; the Contract call supplies the layout"));
            }
            let path = row["wasm"]
                .as_str()
                .ok_or("web_drawers needs a wasm file")?;
            let path = PathBuf::from(path);
            let file = resolve(&app.join(&path)).map_err(|e| format!("Drawer {name}: {e}"))?;
            let relative = file
                .strip_prefix(app)
                .map_err(|_| "Keep the drawer inside the app")?;
            let bytes = std::fs::read(&file).map_err(|e| format!("Drawer {name}: {e}"))?;
            let pages = row["memory_pages"]
                .as_u64()
                .filter(|pages| (1..=65536).contains(pages))
                .ok_or_else(|| {
                    format!("Drawer {name}: declare the fixed memory in memory_pages")
                })?;
            let served = module::check(&bytes, pages, &layout)
                .map_err(|error| format!("Drawer {name}: {error}"))?;
            inputs.insert(crate::provenance::key(relative).into_owned(), bytes);
            modules.insert(name, served.bytes);
            drawings.insert(
                name.to_owned(),
                Drawer {
                    index: 0,
                    layout: layout.javascript(&writer_args),
                    pixels: served.pixels,
                },
            );
        }
        if drawings.is_empty() {
            return Ok(Self::default());
        }
        let pixels = drawings.values().any(|drawer| drawer.pixels);
        let select = |source| crate::routes::select_template(source, "pixels", pixels);
        let wasm = select(include_str!("drawing-wasm.js"));
        let mut carrier = match transport {
            Transport::Worker => format!(
                "const drawingWorker={},",
                quote(&(wasm.clone() + include_str!("drawing-worker.js")))
            ),
            Transport::PageTrial => "const ".into(),
        };
        carrier.push_str(&format!("drawingStyle='{STYLE}',drawLayouts=["));
        for (index, (name, drawer)) in drawings.iter_mut().enumerate() {
            drawer.index = index;
            let mode = if drawer.pixels { ",true" } else { "" };
            carrier.push_str(&format!("[{},{}{mode}],", quote(name), drawer.layout));
        }
        carrier.push_str("];");
        Writer::emit(&mut carrier, &writers, &writer_args);
        let adapter = match transport {
            Transport::Worker => include_str!("drawing-transport.js"),
            Transport::PageTrial => {
                carrier.push_str(&wasm);
                include_str!("../tests/caltrain-home/drawing-on-page.js")
            }
        };
        carrier.push_str(adapter);
        carrier.push_str(&select(include_str!("drawing.js")));
        let mut hash = Sha256::new();
        hash.update(Sha256::digest(carrier.as_bytes()));
        for module in modules.values() {
            hash.update(Sha256::digest(module));
        }
        let encoded = exact_data_seam::encoding::base64(&hash.finalize()[..16]);
        let stem = encoded
            .trim_end_matches('=')
            .replace('+', "-")
            .replace('/', "_");
        let address = format!("drawers/{stem}");
        for (index, module) in modules.into_values().enumerate() {
            assets.insert(format!("{address}{index}.wasm"), module);
        }
        assets.insert(format!("{address}.js"), carrier.into_bytes());
        Ok(Self {
            by_name: drawings,
            carrier: format!("/{address}"),
        })
    }

    pub(crate) fn enabled(&self) -> bool {
        !self.by_name.is_empty()
    }

    pub(crate) fn any_surface(plan: &Plan) -> bool {
        Self::has_other_surface(plan) || plan.facts.modules.enabled()
    }

    pub(crate) fn can_share_data(plan: &Plan) -> bool {
        !Self::has_other_surface(plan) && plan.facts.modules.can_share_data()
    }

    fn has_other_surface(plan: &Plan) -> bool {
        plan.facts.drawings.enabled()
            || plan.facts.worlds.enabled()
            || plan.facts.motion.enabled()
            || plan.facts.media.enabled()
    }

    pub(crate) fn on_route(
        &self,
        plan: &Plan,
        runner: &exact_core_engine::DevStyleSnapshot,
    ) -> bool {
        if !self.enabled() {
            return false;
        }
        let mut route = Plan::new(plan);
        route.facts.route_arms = Some(crate::regions::selection(plan, runner));
        route.nodes.iter().any(|node| {
            self.admits(plan, &node) && crate::regions::included(&route, node.parent, node.arm)
        })
    }

    pub(crate) fn admits(&self, plan: &Plan, node: &NodesRow) -> bool {
        node.node_type == NodeType::Canvas as u8
            && node.surface.is_some_and(|id| {
                let surface = &plan.surfaces[id.0 as usize];
                self.by_name.contains_key(plan.str(surface.name))
            })
    }
}

pub(crate) fn codes<'a>(plan: &'a Plan<'_>, node: &NodesRow) -> impl Iterator<Item = Code> + 'a {
    node.surface
        .filter(|_| plan.facts.drawings.admits(plan, node))
        .into_iter()
        .flat_map(|id| plan.surfaces[id.0 as usize].args.iter())
        .map(|id| plan.surface_args[id.0 as usize].expr)
        .chain(plan.facts.worlds.scale(plan, node))
}

pub(crate) fn children(
    plan: &Plan,
    node: &NodesRow,
    site: usize,
    scope: &Scope,
    census: &mut Census,
    children: String,
) -> String {
    if !plan.facts.drawings.admits(plan, node) {
        return crate::world::children(plan, node, site, scope, census, children);
    }
    let surface = &plan.surfaces[node.surface.unwrap().0 as usize];
    let name = plan.str(surface.name);
    let drawer = &plan.facts.drawings.by_name[name];
    let args = codes(plan, node)
        .map(|code| census.expression(plan, code, scope, &format!("node:{site}")))
        .collect::<Vec<_>>()
        .join(",");
    let index = drawer.index;
    format!("[{{tag:'canvas',key:'c{site}'+k,attrs:{{}},children:[],draw:[{index},[{args}]]}},...{children}]")
}

pub(crate) fn runtime(drawings: &Drawings) -> String {
    format!(
        "const drawURL={};{}",
        quote(&drawings.carrier),
        include_str!("drawing-stub.js")
            .lines()
            .map(str::trim)
            .collect::<String>(),
    )
}

const TURN_HOOKS: [(&str, &str); 2] = [
    (
        "/*draw.begin*/",
        "const drawStart=drawBatch.length;drawDepth++;",
    ),
    ("/*draw.abort*/", "drawBatch.length=drawStart;"),
];
const RUNTIME_HOOK: &str = "/*draw.runtime*/";
const END_HOOK: &str = "/*draw.end*/";

pub(crate) fn turn(source: &str, runtime: Option<(&str, bool)>) -> Result<String, String> {
    let (script, viewport) = runtime.unwrap_or_default();
    let end = match (runtime.is_some(), viewport) {
        (true, true) => "finally{viewportEnd();drawDepth--;finishDraw();}",
        (true, false) => "finally{drawDepth--;finishDraw();}",
        (false, _) => "",
    };
    let source = crate::events::replace_once(source, RUNTIME_HOOK, script)?;
    let source = crate::events::replace_once(&source, END_HOOK, end)?;
    TURN_HOOKS.iter().try_fold(source, |text, (at, code)| {
        crate::events::replace_once(&text, at, if runtime.is_some() { code } else { "" })
    })
}

#[test]
fn seeded_drawing_hooks_refuse_a_missing_or_duplicate_anchor() {
    let source = include_str!("mutation.js");
    assert!(turn(source, Some(("", true)))
        .unwrap()
        .contains("finally{viewportEnd();"));
    assert!(turn(source, Some(("", false))).is_ok());
    for anchor in [RUNTIME_HOOK, END_HOOK]
        .into_iter()
        .chain(TURN_HOOKS.map(|(at, _)| at))
    {
        for replacement in [String::new(), anchor.repeat(2)] {
            assert!(
                turn(&source.replace(anchor, &replacement), Some(("", false)))
                    .unwrap_err()
                    .contains(anchor)
            );
        }
    }
}
