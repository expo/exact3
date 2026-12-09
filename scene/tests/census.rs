//! Hourly inventory of route-produced facts outside the scene vocabulary.
use exact_kernel::ControlKind;
use exact_kernel::{generated::StyleId, Kernel, Offer, PropId};
use exact_plan::Plan;
use exact_scene_images::{kind_of, Role};
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
};

type Missing = BTreeSet<(String, String)>;

fn sources(dir: &Path, out: &mut Vec<PathBuf>) {
    let mut entries: Vec<_> = std::fs::read_dir(dir).unwrap().map(|e| e.unwrap().path()).collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            sources(&path, out);
        } else if path.extension().is_some_and(|e| e == "contract")
            && std::fs::read_to_string(&path).unwrap().lines().any(|l| l.starts_with("routes "))
        {
            out.push(path);
        }
    }
}

fn facts(kernel: &Kernel) -> Missing {
    let mut missing = Missing::new();
    let mut stack = kernel.roots();
    while let Some(id) = stack.pop() {
        let n = kernel.node(id).unwrap();
        stack.extend(n.children());
        let mut add = |category: &str, fact: String| {
            missing.insert((category.into(), fact));
        };
        if kind_of(n.node_type, ControlKind::of(n.node_type, n.props)).is_none() {
            add(
                "kind",
                format!("{} {}", n.node_type.name(), n.props.str(PropId::Type).unwrap_or_default())
                    .trim()
                    .into(),
            );
        }
        if let Some(role) = n.props.str(PropId::AccessibilityRole) {
            if Role::authored(role).is_err() {
                add("role", role.into());
            }
        }
        if n.props.link().is_some() {
            add("side record", "link destination / navigation binding".into());
        }
        // These properties are resolved into geometry, core rows, or engine input bindings.
        // Every other produced property is retained in the census, including future ones.
        for (p, _) in n.props.iter() {
            if !matches!(
                p,
                PropId::Text
                    | PropId::ImageSource
                    | PropId::Type
                    | PropId::Value
                    | PropId::TestId
                    | PropId::Focusable
                    | PropId::Disabled
                    | PropId::AccessibilityRole
                    | PropId::AccessibilityHeadingLevel
                    | PropId::AccessibilityLabel
                    | PropId::NavigationKey
                    | PropId::NavigationBack
                    | PropId::NavigationPresentation
                    | PropId::Href
                    // A list's policy is the engine's; UIKit reports its offset (LLP 1172.005 E6).
                    | PropId::Virtualized
                    | PropId::EstimatedItemHeight
                    | PropId::EstimatedItemWidth
                    | PropId::InitialItemCount
                    | PropId::ListRows
                    | PropId::ReachMargin
            ) {
                add("side record", p.name().into());
            }
        }
        for s in n.style.mask.iter() {
            let name = s.name();
            // Layout styles are already represented by the settled frame and child relation.
            // Paint and text styles require their own facts even when layout also reads them.
            let represented = (n.node_type == exact_kernel::NodeType::Image
                && matches!(s, StyleId::ObjectFit | StyleId::TintColor))
                || (n.props.heading().is_some() && s == StyleId::FontWeight)
                || matches!(
                    s,
                    StyleId::BackgroundColor
                        | StyleId::TextColor
                        | StyleId::FontSize
                        | StyleId::PositionType
                        | StyleId::ZIndex
                        | StyleId::Isolation
                )
                || name.starts_with("border_width_")
                || name.starts_with("border_color_")
                || name.starts_with("border_style_")
                || name.starts_with("border_radius_");
            let geometry = matches!(
                name,
                "display"
                    | "width"
                    | "height"
                    | "min_width"
                    | "min_height"
                    | "max_width"
                    | "max_height"
                    | "top"
                    | "right"
                    | "bottom"
                    | "left"
                    | "box_sizing"
                    | "aspect_ratio"
                    | "flex_direction"
                    | "flex_wrap"
                    | "flex_grow"
                    | "flex_shrink"
                    | "flex_basis"
                    | "align_items"
                    | "align_self"
                    | "align_content"
                    | "justify_content"
                    | "justify_items"
                    | "justify_self"
                    | "gap"
                    | "row_gap"
                    | "column_gap"
                    | "grid_template_columns"
                    | "grid_template_rows"
                    | "grid_auto_columns"
                    | "grid_auto_rows"
                    | "grid_auto_flow"
                    | "grid_column_start"
                    | "grid_column_end"
                    | "grid_row_start"
                    | "grid_row_end"
            ) || name.starts_with("padding_")
                || name.starts_with("margin_");
            if !represented && !geometry {
                add("paint fact", name.into());
            }
        }
        if n.node_type == exact_kernel::NodeType::Text
            && n.text_runs().iter().any(|r| r.inline.is_some() || r.style != n.text_style())
        {
            add("side record", "styled text runs".into());
        }
        // The record carries named roles, fixed colours and light/dark pairs.
        let mut colours = vec![
            n.style.mask.has(StyleId::TextColor).then(|| n.text_color()),
            n.style.background_color,
        ];
        for (width, colour) in n
            .style
            .border_widths_in(&kernel.env_of(id))
            .into_iter()
            .zip(n.style.border_colors(n.text_color()))
        {
            if width != 0. {
                colours.push(Some(colour));
            }
        }
        for colour in colours.into_iter().flatten() {
            if !matches!(
                colour,
                exact_kernel::ColorValue::Fixed(_)
                    | exact_kernel::ColorValue::LightDark(_, _)
                    | exact_kernel::ColorValue::Role(_)
            ) {
                add("paint fact", format!("colour {colour:?}"));
            }
        }
    }
    missing
}

// Replies are generated from the plan's declared types, rather than an app-specific list.
struct Shapes(Plan);
fn value(p: &Plan, ty: exact_plan::TypesId) -> exact_plan::Value {
    use exact_plan::{TypeKind as T, Value as V};
    let t = p.type_(ty);
    match t.kind {
        T::Number => V::Number(1.),
        T::Bool => V::Bool(true),
        T::Unit => V::Unit,
        T::String => {
            t.fields.iter().next().map_or_else(|| V::str("1"), |f| V::str(p.str(p.field(f).name)))
        }
        T::Option => V::Option(None),
        T::List => V::list(vec![value(p, t.elem.unwrap())]),
        T::Record => V::record(t.fields.iter().map(|f| value(p, p.field(f).ty)).collect()),
    }
}
fn requires(missing: &Missing) -> Result<(), String> {
    // Every role and kind has a scene row (scene/tests/vocabulary.rs): a link's destination is
    // the fact this inventory still finds.
    let fact = ("side record".into(), "link destination / navigation binding".into());
    if !missing.contains(&fact) {
        return Err(format!("fallback census omitted {fact:?}"));
    }
    Ok(())
}
fn start(plan: &Plan, url: &str) -> Result<Kernel, String> {
    let mut engine = exact_core_engine::CoreEngine::new(
        plan.clone(),
        1,
        exact_core_engine::HostInputs {
            viewport: exact_engine_api::Viewport { width: 390., height: 844., font: 16. },
            platform: Box::new(Mono),
            column: exact_kernel::style::metrics::column(),
        },
    )?;
    use exact_engine_api::{Calls, Engine, Reply};
    engine.open(url).map_err(|e| format!("{e:?}"))?;
    let shapes = Shapes(plan.clone());
    loop {
        let calls = engine.take_calls();
        if calls.is_empty() {
            break;
        }
        for call in calls {
            let ty = shapes
                .0
                .resources
                .iter()
                .find(|r| shapes.0.str(r.source) == call.source)
                .map(|r| r.ty)
                .or_else(|| {
                    shapes
                        .0
                        .sources
                        .iter()
                        .find(|s| shapes.0.str(s.name) == call.source)
                        .map(|s| s.ty)
                });
            if let Some(ty) = ty {
                let bytes = value(&shapes.0, ty).to_bytes();
                let _ = engine.deliver(&call.capability, Reply::Called(Ok(bytes)));
            }
        }
        let _ = engine.run();
    }
    let mut kernel = engine.style_snapshot()?.into_kernel();
    for root in kernel.roots() {
        kernel.compute_layout(root, Offer::definite(390., 844.)).map_err(|e| format!("{e:?}"))?;
    }
    Ok(kernel)
}

struct Mono;
impl exact_engine_api::StyledPlatform for Mono {
    fn measure(&self, r: &exact_engine_api::Measurement<'_>) -> exact_engine_api::Metrics {
        let size = r.runs.first().map_or(16., |run| run.style.font_size);
        exact_engine_api::Metrics::new(40., size * 1.25, size * 0.75)
    }
}

fn sample(plan: &Plan, url: &str) -> Result<Missing, String> {
    Ok(facts(&start(plan, url)?))
}

#[test]
#[ignore = "Hourly route corpus inventory; undeclared facts are reported together, not admitted"]
fn routed_apps_and_generated_fallback_census() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let mut paths = vec![];
    sources(&root.join("apps"), &mut paths);
    // An app the ledger records as ahead of the compiler is held to its refusal there.
    let ahead: Vec<String> = std::fs::read_to_string(root.join("apps/ahead.toml"))
        .unwrap()
        .lines()
        .filter_map(|l| l.strip_prefix("directory = \"")?.strip_suffix('"').map(String::from))
        .collect();
    let mut failures = vec![];
    println!("App | routes sampled | undeclared category: facts");
    for path in paths {
        let name = path.strip_prefix(root).unwrap().display().to_string();
        if ahead.iter().any(|d| Path::new(&name).parent() == Some(Path::new(d))) {
            println!("{name} | 0 | ahead of the compiler, recorded in apps/ahead.toml");
            continue;
        }
        let plan = match contract::compile_path(&path) {
            Ok(p) => p,
            Err(e) => {
                println!("{name} | 0 | source admission refused: {e}");
                failures.push(format!("{name}: {e}"));
                continue;
            }
        };
        let mut urls = BTreeSet::from(["/__scene_census_missing__".to_string()]);
        for route in &plan.routes {
            if route.notfound {
                continue;
            }
            let pattern = plan.str(route.pattern);
            urls.insert(
                pattern
                    .split('/')
                    .map(|s| if s.starts_with(':') { "1" } else { s })
                    .collect::<Vec<_>>()
                    .join("/"),
            );
        }
        let mut all = Missing::new();
        for url in &urls {
            match sample(&plan, url) {
                Ok(m) => all.extend(m),
                Err(e) => failures.push(format!("{name} {url}: {e}")),
            }
        }
        println!(
            "{name} | {} | {}",
            urls.len(),
            all.iter().map(|(c, f)| format!("{c}: {f}")).collect::<Vec<_>>().join("; ")
        );
    }
    let generated = contract::compile("routes nav\n  home \"/\"\ncomponent App\n  view\n    main navigationKey=`${top(nav).id}`\n      for e in stack(nav) key=e.id\n        column navigationKey=`${e.id}`\n          text \"Home\"\n").unwrap();
    let missing = sample(&generated, "/__scene_census_missing__").unwrap();
    println!(
        "compiler fallback | 1 | {}",
        missing.iter().map(|(c, f)| format!("{c}: {f}")).collect::<Vec<_>>().join("; ")
    );
    let kernel = start(&generated, "/__scene_census_missing__").unwrap();
    exact_scene_images::walk(&kernel, &exact_scene_images::Facts::default()).unwrap();
    requires(&missing).unwrap();
    // Each seeded category omission must fail the same acceptance path.
    let seeded = missing.iter().filter(|(c, _)| c != "side record").cloned().collect();
    assert!(requires(&seeded).unwrap_err().contains("side record"));
    assert!(failures.is_empty(), "census could not inspect:\n{}", failures.join("\n"));
}
