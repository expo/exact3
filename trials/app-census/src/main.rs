//! Read-only pipeline trial; counts plan sites, never repairs an app.
use exact_core_engine::{CoreEngine, HostInputs};
use exact_engine_api::{Engine, Measurement, Metrics, StyledPlatform, DEFAULT_VIEWPORT};
use exact_plan::{BindingKind, Code, Opcode, Plan, StrId};
use exact_scene::text::AxisOffer;
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};
struct Fixed;
impl StyledPlatform for Fixed {
    fn measure(&self, request: &Measurement<'_>) -> Metrics {
        let size = request.runs.first().map_or(16., |r| r.style.font_size);
        let chars: usize = request.runs.iter().map(|r| r.text.chars().count()).sum();
        let width = match request.width {
            AxisOffer::Definite(w) => w,
            AxisOffer::MinContent => 0.,
            AxisOffer::MaxContent => f32::INFINITY,
        };
        let natural = chars as f32 * size * 0.5;
        let lines = if width.is_finite() && width > 0. {
            (natural / width).ceil().max(1.)
        } else {
            1.
        };
        Metrics {
            width: natural.min(width),
            height: size * lines,
            baseline: size * 0.8,
        }
    }
}
fn root() -> PathBuf {
    Path::new(std::env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .unwrap()
}
fn public(s: &str) -> String {
    s.replace(&format!("{}/", root().display()), "")
}
fn loc(path: &Path, line: u32, col: u32) -> String {
    format!("{}:{line}:{col}", public(&path.display().to_string()))
}
#[cfg(test)]
fn survey(app: &Path) -> Value {
    survey_mode(app, false)
}
fn survey_mode(app: &Path, apple: bool) -> Value {
    let mut out =
        json!({"app": public(&app.display().to_string()), "compiler": {}, "engine": {}, "web": {}});
    match contract::compile_path_all(&app.join("app.contract"), true) {
        Err(errors) => {
            let mut counts = BTreeMap::<String, usize>::new();
            let sites: Vec<_> = errors.iter().map(|e| {
                *counts.entry(e.id.clone()).or_default() += 1;
                json!({"class": e.id, "location": loc(e.file.as_deref().unwrap_or(&app.join("app.contract")), e.span.line, e.span.col), "message": public(&e.message)})
            }).collect();
            out["compiler"] = json!({"method":"compile_path_all", "counts":counts, "sites":sites});
        }
        Ok((plan, map)) => {
            let map = map.unwrap();
            out["audit"] = audit(&plan, &map, app);
            let bytes = plan.encode();
            out["compiler"] = json!({"method":"compile_path_all", "counts":{}, "nodes":plan.nodes.len(), "bytes":bytes.len()});
            if apple || cfg!(test) {
                let links = exact_runner::RunnerLinks::required(&plan);
                let mut names = vec![];
                let exact_runner::RunnerLinks {
                    requests: _,
                    transport: _,
                    router: _,
                    lists: _,
                    components: _,
                    canvas: _,
                    format: _,
                    geometry: _,
                    keyframes: _,
                    surface_answer: _,
                    grants: _,
                    text_axes: _,
                } = links;
                macro_rules! fields { ($($f:ident),*) => { $(if links.$f.is_some() { names.push(stringify!($f)); })* }; }
                fields!(
                    requests,
                    transport,
                    router,
                    lists,
                    components,
                    canvas,
                    format,
                    geometry,
                    keyframes,
                    surface_answer,
                    grants,
                    text_axes
                );
                let host = HostInputs {
                    viewport: DEFAULT_VIEWPORT,
                    platform: Box::new(Fixed),
                    column: exact_core_plan::StyleColumn::Web,
                };
                let opened =
                    CoreEngine::new_origin(plan.clone(), 1, host, false).and_then(|mut e| {
                        e.open("/").map_err(|e| format!("{e:?}"))?;
                        e.take_revision()
                            .map(|r| r.map(|r| format!("{:?}", r.header)))
                    });
                let raw_boot = exact_runner::Runner::boot(
                    plan.clone(),
                    (),
                    exact_kernel::Kernel::with_monospace(),
                    Default::default(),
                    "/",
                )
                .map(|_| "opened")
                .map_err(|error| format!("Static settlement failed: {error:?}"));
                out["engine"] = json!({"capabilities":names.iter().map(|n|json!({"name":n,"available":true,"implementation":"copied runner; selected by required_links"})).collect::<Vec<_>>(),"sources":plan.resources.iter().map(|r|json!({"resource":plan.str(r.name),"source":plan.str(r.source),"seeded_bytes":r.initial.len,"carrier":if ["exactActivities","exactDelivery","exactViewport","exactTime","exactPage","exactTransport"].contains(&plan.str(r.source)){"copied built-in"}else if plan.fetches.iter().any(|f|plan.str(plan.sources[f.source.0 as usize].name)==plan.str(r.source)){"declared fetch"}else{"no interim app-data carrier"}})).collect::<Vec<_>>(),"links":names,"first_scene": opened, "raw_boot": raw_boot});
            }
        }
    }
    if let Ok(m) = contract::Manifest::read(app) {
        if let Ok(Some(entry)) = m.watch() {
            out["watch-compiler"] = match contract::compile_watch(app, &entry) {
                Ok(p) => json!({"nodes":p.nodes.len(),"bytes":p.encode().len(),"counts":{}}),
                Err(all) => {
                    let mut counts = BTreeMap::<String, usize>::new();
                    for e in all {
                        *counts.entry(e.id).or_default() += 1;
                    }
                    json!({"counts":counts})
                }
            };
        }
    }
    let scratch = root().join("target/app-census");
    std::fs::create_dir_all(&scratch).unwrap();
    let tmp = scratch.join(format!(
        "{}-{}",
        app.file_name().unwrap().to_string_lossy(),
        std::process::id()
    ));
    let built = exact_static_web::build(&exact_static_web::Build {
        app: app.into(),
        out: tmp.clone(),
        development: true,
        fragment: None,
    });
    let mut reported = Findings::default();
    for d in &built.findings {
        let at = d
            .range
            .as_ref()
            .map(|r| format!("{}:{}:{}", r.file, r.line, r.column))
            .unwrap_or_else(|| "plan".into());
        reported.add(
            "web",
            d.message.clone(),
            d.actual.clone().unwrap_or_else(|| "plan".into()),
            at,
            "emitter refusal",
        );
    }
    out["audit"]["web"] = reported.value().get("web").cloned().unwrap_or(json!({}));
    out["web"] = json!({"exit":built.exit_code,"first_findings":built.findings, "session_surface": tmp.join("index.html").exists() && std::fs::read_to_string(tmp.join("index.html")).unwrap().contains("r.sessionHost=")});
    if tmp.exists() {
        std::fs::remove_dir_all(tmp).unwrap();
    }
    if out["web"]["exit"] != 0 {
        out["session-web"] = json!({"class":"development publication refused","location":line("session/web/src/lib.rs","if built.exit_code")});
    } else if out["web"]["session_surface"] == false {
        out["session-web"] = json!({"class":"no session development surface","location":line("session/web/helper.mjs","const surface=")});
    }
    if !apple {
        return out;
    }
    if app == root().join("apps/caltrain") {
        out["copied-data-probe"] = match caltrain::build() {
            Ok(baked) => {
                let host = HostInputs {
                    viewport: DEFAULT_VIEWPORT,
                    platform: Box::new(Fixed),
                    column: exact_core_plan::StyleColumn::Web,
                };
                let opened =
                    CoreEngine::new_origin(baked.clone(), 2, host, false).and_then(|mut e| {
                        e.open("/").map_err(|e| format!("{e:?}"))?;
                        e.take_revision().map(|r| r.is_some())
                    });
                json!({"bake":"copied caltrain::build; not the host build path","bytes":baked.encode().len(),"first_scene":opened})
            }
            Err(e) => json!({"bake_refusal":public(&e.to_string())}),
        };
    }
    let mut builds = json!({});
    for development in [true, false] {
        let mode = if development {
            "development"
        } else {
            "release"
        };
        let apps_root = root().join("apps");
        let Some(name) = app.strip_prefix(&apps_root).ok().and_then(|n| n.to_str()) else {
            builds[mode] = json!({"built":false,"first_refusal":"Apple build_app accepts only repository apps; arbitrary source entry is resident notes only"});
            continue;
        };
        builds[mode] = match exact_apple_tool::build::build_app(
            exact_apple_tool::build::Options {
                simulator: true,
                development,
                reference: false,
            },
            name,
        ) {
            Ok(product) => {
                let mut result = json!({"built":true,"bytes":product.executable_bytes});
                if development && name == "caltrain" {
                    result["simulator"] = launch(&product);
                }
                result
            }
            Err(e) => json!({"built":false,"first_refusal":public(&e.to_string())}),
        };
    }
    out["apple-builds"] = builds;
    out["coverage"] = json!({
        "compiler":"compile_path_all, all diagnostics; blocked plans have no downstream table counts",
        "engine":"open and first scene; named link roster and resource carriers audited across the plan",
        "web":"real development publication; refusals collected by the emitter",
        "apple":"real simulator development/release builds to first refusal; scene kinds and carried fields audited across the plan",
        "session":"launch prerequisites read from host implementations; no session or browser launched",
        "simulator":"Caltrain development product launches once if built; result and cleanup are recorded under apple-builds"
    });
    out["session-assumptions"] = json!([
        {"class":"resident identity comes from manifest","location":line("apple/tool/src/build/prebuilt.rs","let manifest = contract::Manifest::read")},
        {"class":"app sources are selected from the plan","location":line("engine/core-plan/src/queries.rs","pub fn app_sources")},
        {"class":"web needs index.html","location":line("session/web/helper.mjs","document:'index.html'")},
        {"class":"web needs sessionHost","location":line("session/web/helper.mjs","const surface=")},
        {"class":"web fetches wait for session replies","location":line("session/web/helper.mjs","self.fetch=")}
    ]);
    out
}
fn discover(app: &Path, found: &mut Vec<PathBuf>) {
    if app.join("app.contract").is_file() {
        found.push(app.into());
    }
    let mut children: Vec<_> = std::fs::read_dir(app)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.is_dir() && p.file_name().unwrap() != "target")
        .collect();
    children.sort();
    for p in children {
        discover(&p, found);
    }
}
fn workloads(args: &[String]) -> Vec<PathBuf> {
    let mut found = vec![];
    if args.is_empty() {
        discover(&root().join("apps"), &mut found);
    } else {
        for app in args {
            let p = root().join(app);
            if p == root().join("apps/web-fixture") {
                discover(&p, &mut found);
            } else {
                found.push(p);
            }
        }
    }
    found.sort();
    found.dedup();
    found
}
fn main() {
    let mut args: Vec<_> = std::env::args().skip(1).collect();
    let web_only = args.first().is_some_and(|a| a == "--web-only");
    if web_only {
        args.remove(0);
    }
    let found = workloads(&args);
    let prebuild = if web_only {
        Ok(())
    } else {
        exact_apple_tool::build::prebuild(true).map_err(|e| public(&e.to_string()))
    };
    let mut reading = json!({"commit":git(&["rev-parse","HEAD"]),"entries":[]});
    for app in found {
        eprintln!("Census {}", public(&app.display().to_string()));
        let mut value = survey_mode(&app, !web_only);
        if !web_only {
            value["apple-prebuild"] = json!(prebuild);
        }
        let text = public(&serde_json::to_string_pretty(&value).unwrap());
        let name = value["app"]
            .as_str()
            .unwrap()
            .strip_prefix("apps/")
            .unwrap_or(app.file_name().unwrap().to_str().unwrap())
            .replace('/', "--");
        if web_only {
            let path = format!("trials/app-census/data/{name}.json");
            let stored: Value = std::fs::read(root().join(&path))
                .ok()
                .map(|b| serde_json::from_slice(&b).unwrap())
                .unwrap_or(Value::Null);
            reading["entries"].as_array_mut().unwrap().push(json!({"now":value,"stored":stored,"stored_commit":git(&["log","-1","--format=%H","--",&path])}));
        } else {
            std::fs::write(
                Path::new(std::env!("CARGO_MANIFEST_DIR")).join(format!("data/{name}.json")),
                text + "\n",
            )
            .unwrap();
        }
        println!("{}", serde_json::to_string(&value).unwrap());
    }
    if web_only {
        std::fs::write(
            Path::new(std::env!("CARGO_MANIFEST_DIR")).join("data/web-now.json"),
            public(&serde_json::to_string_pretty(&reading).unwrap()) + "\n",
        )
        .unwrap();
    }
}
fn git(args: &[&str]) -> String {
    let o = std::process::Command::new("git")
        .args(args)
        .current_dir(root())
        .output()
        .unwrap();
    assert!(o.status.success(), "git reading failed");
    String::from_utf8(o.stdout).unwrap().trim().into()
}
#[derive(Default)]
struct Findings(BTreeMap<String, BTreeMap<String, Vec<Value>>>);
impl Findings {
    fn add(
        &mut self,
        stage: &str,
        class: impl Into<String>,
        site: impl Into<String>,
        location: String,
        evidence: &str,
    ) {
        let sites = self
            .0
            .entry(stage.into())
            .or_default()
            .entry(class.into())
            .or_default();
        let value = json!({"site":site.into(),"location":location,"evidence":evidence});
        if !sites
            .iter()
            .any(|existing| existing["site"] == value["site"])
        {
            sites.push(value);
        }
    }
    fn value(self) -> Value {
        let mut value = json!({});
        for (stage, classes) in self.0 {
            for (class, sites) in classes {
                value[&stage][class] =
                    json!({"count":sites.len(),"example":sites[0]["location"],"sites":sites});
            }
        }
        value
    }
}
fn node_loc(map: &contract::SourceMap, id: usize) -> String {
    map.node(id)
        .map(|(p, (s, _))| loc(p, s.line, s.col))
        .unwrap_or_else(|| format!("plan:node:{id}"))
}
fn decl_loc(map: &contract::SourceMap, name: &str) -> String {
    map.declared(name)
        .map(|(p, s)| loc(p, s.line, s.col))
        .unwrap_or_else(|| format!("plan:declaration:{name}"))
}
fn line(path: &str, needle: &str) -> String {
    let text = std::fs::read_to_string(root().join(path)).unwrap();
    let n = text
        .lines()
        .position(|l| l.contains(needle))
        .expect("source assumption moved; update census")
        + 1;
    format!("{path}:{n}")
}
fn literal_text(plan: &Plan, code: Code) -> Option<&str> {
    let mut instructions = exact_runner::vm::instructions(plan.read_code(plan.code(code)).0);
    let literal = instructions.next()?.ok()?;
    let end = instructions.next()?.ok()?;
    (literal.op == Opcode::Str && end.op == Opcode::Return && instructions.next().is_none())
        .then(|| plan.str(StrId(literal.args[0] as u32)))
}

fn string_prop<'a>(
    plan: &'a Plan,
    node: &exact_plan::NodesRow,
    id: exact_kernel::PropId,
) -> Option<&'a str> {
    let binding = node
        .bindings
        .iter()
        .map(|binding| plan.binding(binding))
        .find(|binding| binding.kind == BindingKind::Prop && binding.id == id as u16)?;
    literal_text(plan, binding.expr)
}

fn audit(p: &Plan, map: &contract::SourceMap, app: &Path) -> Value {
    use exact_kernel::{NodeType as N, PropId as P};
    use exact_plan::BindingKind as B;
    let mut f = Findings::default();
    let vectors = exact_apple_tool::selection::vector_sites(p);
    let schema: Value =
        serde_json::from_slice(&std::fs::read(root().join("kernel/tables/schema.json")).unwrap())
            .unwrap();
    let scene: Value =
        serde_json::from_slice(&std::fs::read(root().join("scene/tables/scene.json")).unwrap())
            .unwrap();
    let node_name = |id: u8| {
        schema["nodeTypes"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["id"] == id)
            .unwrap()["name"]
            .as_str()
            .unwrap()
            .to_string()
    };
    let styles = schema["styles"].as_array().unwrap();
    let props = schema["props"].as_array().unwrap();
    let add = |f: &mut Findings, stage: &str, class: String, site: String, location: String| {
        f.add(
            stage,
            class,
            site,
            location,
            "refusal-table audit; all plan sites, including unmounted arms",
        )
    };
    let style_refusals = exact_apple_tool::selection::style_refusals(p);
    for (i, n) in p.nodes.iter().enumerate() {
        let at = node_loc(map, i);
        let name = node_name(n.node_type);
        let control = string_prop(p, &n, P::Type);
        let mut kind_props = exact_kernel::PropList::default();
        for prop in [P::Type, P::AccessibilityRole] {
            if let Some(value) = string_prop(p, &n, prop) {
                kind_props.set(prop, exact_kernel::PropValue::Str(value.into()));
            }
        }
        for prop in [P::Value, P::Start] {
            if n.bindings
                .iter()
                .map(|b| p.binding(b))
                .any(|b| b.kind == B::Prop && b.id == prop as u16)
            {
                kind_props.set(prop, exact_kernel::PropValue::Float(0.));
            }
        }
        let node_type = N::from_wire(n.node_type).unwrap();
        let has_kind = exact_scene_images::kind_of(
            node_type,
            exact_kernel::ControlKind::of(node_type, &kind_props),
        )
        .is_some_and(|kind| kind.presented(exact_scene_images::Host::Uikit));
        if !has_kind && !vectors.contains(&(i as u32)) {
            add(
                &mut f,
                "apple",
                format!(
                    "scene.kind:{name}{}",
                    control.map_or(String::new(), |c| format!(":{c}"))
                ),
                format!("node:{i}"),
                at.clone(),
            );
        }
        for id in n.bindings.iter() {
            let b = p.binding(id);
            let site = format!("binding:{}", id.0);
            if b.kind == B::Style {
                let row = styles.iter().find(|r| r["bit"] == b.id).unwrap();
                let field = row["field"].as_str().unwrap();
                if style_refusals.contains(&(i as u32, field)) {
                    add(
                        &mut f,
                        "apple",
                        format!("style not carried:{field}"),
                        site.clone(),
                        at.clone(),
                    );
                }
            } else if b.kind == B::Prop {
                let name = props.iter().find(|r| r["id"] == b.id).unwrap()["name"]
                    .as_str()
                    .unwrap();
                if name == "presentation" {
                    if let Some(value) = literal_text(p, b.expr).filter(|value| {
                        !scene["presentations"]
                            .as_array()
                            .unwrap()
                            .iter()
                            .flat_map(|r| r["from"].as_array().unwrap())
                            .any(|r| r == *value)
                    }) {
                        add(
                            &mut f,
                            "apple",
                            format!("presentation:{value}"),
                            site.clone(),
                            at.clone(),
                        );
                    }
                }
            }
        }
        for id in n.handlers.iter() {
            let h = p.handler(id);
            let site = format!("handler:{}", id.0);
            let event = format!("{:?}", h.event);
            // A list's `reachend` runs in the engine from UIKit's scroll report (LLP 1172.005 E6).
            if !["Press", "Input", "Reachend", "Navigate", "Close", "Cancel"]
                .contains(&event.as_str())
            {
                add(
                    &mut f,
                    "apple",
                    format!("gesture/event not carried:{event}"),
                    site.clone(),
                    at.clone(),
                );
            }
        }
    }
    for (i, r) in p.resources.iter().enumerate() {
        let at = decl_loc(map, p.str(r.name));
        let site = format!("resource:{i}:{}", p.str(r.name));
        let fetch = p
            .fetches
            .iter()
            .find(|q| p.str(p.sources[q.source.0 as usize].name) == p.str(r.source));
        if fetch.is_none() {
            for stage in ["apple", "engine"] {
                let builtin = [
                    "exactActivities",
                    "exactDelivery",
                    "exactViewport",
                    "exactTime",
                    "exactPage",
                    "exactTransport",
                ]
                .contains(&p.str(r.source));
                if stage == "web" || !builtin {
                    add(
                        &mut f,
                        stage,
                        "resource needs a declared source".into(),
                        site.clone(),
                        at.clone(),
                    );
                }
            }
        }
    }
    for (i, r) in p.sequences.iter().enumerate() {
        add(
            &mut f,
            "apple",
            "a sequence clock".into(),
            format!("sequence:{i}"),
            decl_loc(map, p.str(r.name)),
        );
    }
    let links = exact_runner::RunnerLinks::required(p);
    for (name, missing) in [
        ("grants", links.grants.is_some()),
        ("text_axes", links.text_axes.is_some()),
    ] {
        if missing {
            add(
                &mut f,
                "apple",
                format!("registry missing:{name}"),
                name.into(),
                line("apple/link_table.rs", "router =>"),
            );
        }
    }
    if p.resources
        .iter()
        .any(|r| !p.str(r.source).starts_with("exact"))
        && app.join("data/Cargo.toml").exists()
    {
        for stage in ["apple"] {
            add(
                &mut f,
                stage,
                "Rust data crate not linked".into(),
                "data/Cargo.toml".into(),
                public(&app.join("data/Cargo.toml").display().to_string()),
            );
        }
    }
    if app.join("logic/Cargo.toml").exists() {
        for stage in ["apple"] {
            add(
                &mut f,
                stage,
                "Rust logic crate not linked".into(),
                "logic/Cargo.toml".into(),
                public(&app.join("logic/Cargo.toml").display().to_string()),
            );
        }
    }
    let manifest_path = app.join("app.json");
    let manifest = std::fs::read(&manifest_path)
        .map_err(|error| error.to_string())
        .and_then(|bytes| {
            serde_json::from_slice::<Value>(&bytes).map_err(|error| error.to_string())
        });
    match manifest {
        Ok(manifest) => {
            for key in ["widgets", "watch", "live_activities"] {
                if manifest.get(key).is_some() {
                    add(
                        &mut f,
                        "apple",
                        format!("manifest not carried:{key}"),
                        key.into(),
                        public(&manifest_path.display().to_string()),
                    );
                }
            }
        }
        Err(error) => {
            add(
                &mut f,
                "apple",
                format!("manifest unavailable: {error}"),
                "app.json".into(),
                public(&manifest_path.display().to_string()),
            );
        }
    }
    for d in exact_static_web::check(&exact_static_web::Build {
        app: app.into(),
        out: app.join("unused-check-output"),
        development: true,
        fragment: None,
    }) {
        let at = d
            .range
            .as_ref()
            .map(|r| format!("{}:{}:{}", r.file, r.line, r.column))
            .unwrap_or_else(|| "plan".into());
        f.add(
            "web",
            d.message,
            d.actual.unwrap_or_else(|| "plan".into()),
            at,
            "emitter refusal",
        );
    }
    f.value()
}
fn launch(product: &exact_apple_tool::build::Product) -> Value {
    use exact_apple_tool::simulator::Simulator;
    let mut device = match Simulator::named(&format!("census-{}", std::process::id())) {
        Ok(d) => d,
        Err(e) => return json!({"refusal":public(&e.to_string())}),
    };
    let result = device
        .install(product)
        .and_then(|_| device.launch(product, "census-first", &[]))
        .map(|(tree, _)| tree)
        .map_err(|e| public(&e.to_string()));
    let screenshot = device
        .screenshot("census-first.png")
        .and_then(|p| {
            let destination =
                Path::new(std::env!("CARGO_MANIFEST_DIR")).join("data/caltrain-first.png");
            std::fs::copy(p, &destination).map_err(|e| e.to_string())?;
            Ok(public(&destination.display().to_string()))
        })
        .map_err(|e| public(&e.to_string()));
    let deleted = device.delete().map_err(|e| public(&e.to_string()));
    json!({"first_scene":result,"screenshot":screenshot,"deleted":deleted})
}
#[cfg(test)]
mod tests;
