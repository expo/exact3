use super::{literal_string, scene_table};
use crate::{tool_command, Result};

pub(crate) struct CanvasSelection {
    pub drawers: Vec<String>,
    pub has_undrawn: bool,
    pub refusals: Vec<(usize, String)>,
    pub single_refusal: Option<String>,
}

/// Select drawer admission without consulting or building the app data crate.
pub(crate) fn app_drawers_requested(
    plan: &exact_plan::Plan,
    app: &std::path::Path,
    compile_only: bool,
) -> bool {
    !compile_only
        && app.join("data/Cargo.toml").is_file()
        && plan
            .nodes
            .iter()
            .any(|node| node.node_type == exact_schema::NodeType::Canvas as u8)
}

pub(crate) fn app_canvas(
    plan: &exact_plan::Plan,
    app: &std::path::Path,
    compile_only: bool,
) -> Result<Vec<String>> {
    if !app_drawers_requested(plan, app, compile_only) {
        return Ok(Vec::new());
    }
    canvas(plan, app)
}

pub(crate) fn canvas(plan: &exact_plan::Plan, app: &std::path::Path) -> Result<Vec<String>> {
    let selected = canvas_selection(plan, app, false)?;
    if selected.refusals.is_empty() {
        Ok(selected.drawers)
    } else if selected.refusals.len() == 1 && selected.single_refusal.is_some() {
        Err(selected.single_refusal.unwrap().into())
    } else {
        Err(selected
            .refusals
            .into_iter()
            .map(|(_, message)| message)
            .collect::<Vec<_>>()
            .join("\n")
            .into())
    }
}

pub(crate) fn resident_canvas(
    plan: &exact_plan::Plan,
    app: &std::path::Path,
) -> Result<CanvasSelection> {
    canvas_selection(plan, app, true)
}

pub(crate) fn drawing_worker(app: &std::path::Path) -> Result<std::path::PathBuf> {
    crate::raise_open_file_limit();
    let Some(target) = std::env::var_os("EXACT_HOURLY_PRIVATE_TARGET") else {
        return Ok(exact_engine_carrier::built_drawing(app)?);
    };
    let worker = stage_drawing_worker(app, std::path::Path::new(&target))?;
    Ok(exact_engine_carrier::built_drawing(&worker)?)
}

pub(super) fn stage_drawing_worker(
    app: &std::path::Path,
    target: &std::path::Path,
) -> Result<std::path::PathBuf> {
    use sha2::{Digest, Sha256};
    use std::fs;

    let app = app.canonicalize().map_err(|error| error.to_string())?;
    let data = app
        .join("data")
        .canonicalize()
        .map_err(|error| error.to_string())?;
    let key = Sha256::new()
        .chain_update(app.as_os_str().as_encoded_bytes())
        .chain_update([0])
        .chain_update(data.as_os_str().as_encoded_bytes())
        .finalize();
    let worker = target.join("canvas-workers").join(format!("{key:x}"));
    fs::create_dir_all(&worker).map_err(|error| error.to_string())?;
    let linked_data = worker.join("data");
    if let Err(error) = crate::symlink_dir(&data, &linked_data) {
        if error.kind() != std::io::ErrorKind::AlreadyExists
            || fs::read_link(&linked_data).as_ref().ok() != Some(&data)
        {
            return Err(format!(
                "link Canvas worker data at {}: {error}",
                linked_data.display()
            )
            .into());
        }
    }
    Ok(worker)
}

/// A Canvas surface is 2D when the app data source registers its name.
fn canvas_selection(
    plan: &exact_plan::Plan,
    app: &std::path::Path,
    resident: bool,
) -> Result<CanvasSelection> {
    let mut names = std::collections::BTreeSet::new();
    let mut surfaces = Vec::new();
    let mut refusals = Vec::new();
    for (site, node) in plan.nodes.iter().enumerate() {
        if node.node_type != exact_schema::NodeType::Canvas as u8 {
            continue;
        }
        let Some(surface) = node.surface else {
            refusals.push((site, format!("UIKit cannot present Canvas without a surface on plan node {site}; name a registered drawer")));
            continue;
        };
        let surface = plan.surface(surface);
        let name = plan.str(surface.name);
        if !resident {
            if let Err(error) = check_canvas_colour(plan, node, site, name) {
                refusals.push((site, error.to_string()));
            }
        }
        surfaces.push((site, node, name, surface.args.len as usize));
        names.insert(name);
    }
    if names.is_empty() || (!resident && !refusals.is_empty()) {
        return Ok(CanvasSelection {
            drawers: Vec::new(),
            has_undrawn: false,
            refusals,
            single_refusal: None,
        });
    }
    let roster = (|| -> Result<Vec<(String, usize)>> {
        if !app.join("data/Cargo.toml").is_file() {
            return Err("no data/Cargo.toml crate in app directory".into());
        }
        let worker = drawing_worker(app)?;
        let output = tool_command(worker)
            .current_dir(app)
            .arg("--drawers")
            .output()
            .map_err(|error| error.to_string())?;
        if !output.status.success() {
            return Err(String::from_utf8_lossy(&output.stderr).into_owned().into());
        }
        serde_json::from_slice(&output.stdout).map_err(|error| {
            format!("the data module supplied an invalid drawer roster: {error}").into()
        })
    })();
    let drawers = match roster {
        Ok(drawers) => drawers,
        Err(error) => {
            let single_refusal = Some(format!("UIKit cannot present Canvas {names:?}: {error}"));
            refusals.extend(surfaces.into_iter().map(|(site, _, name, _)| {
                (
                    site,
                    format!(
                        "UIKit cannot present Canvas surface `{name}` on plan node {site}: {error}"
                    ),
                )
            }));
            return Ok(CanvasSelection {
                drawers: Vec::new(),
                has_undrawn: false,
                refusals,
                single_refusal,
            });
        }
    };
    let drawers: std::collections::BTreeMap<_, _> = drawers
        .iter()
        .map(|(name, arity)| (name.as_str(), *arity))
        .collect();
    let selected: Vec<_> = names
        .iter()
        .filter(|name| drawers.contains_key(**name))
        .map(|name| (*name).to_owned())
        .collect();
    let has_undrawn = names.iter().any(|name| !drawers.contains_key(name));
    for &(site, _, name, bound) in &surfaces {
        if let Some(&declared) = drawers.get(name).filter(|&&declared| declared != bound) {
            refusals.push((site, format!("UIKit cannot present Canvas plan node {site} (surface `{name}`). Bound argument count is {bound}. The drawer declares {declared}.")));
        }
    }
    let scene = scene_table();
    let fallback = scene["kinds"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["name"] == "Canvas")
        .and_then(|row| row["uikit_gpu_children_only"]["diagnostic"].as_str());
    let mut single_refusal = None;
    if has_undrawn && (!resident || selected.is_empty() || fallback.is_none()) {
        let missing: Vec<_> = names
            .iter()
            .filter(|name| !drawers.contains_key(**name))
            .collect();
        single_refusal = Some(format!(
            "UIKit cannot present Canvas surfaces {missing:?}; register each drawer in canvas_surfaces"
        ));
        for (site, _, name, _) in &surfaces {
            if !drawers.contains_key(name) {
                refusals.push((*site, format!("UIKit cannot present Canvas surfaces [\"{name}\"] on plan node {site}; register the drawer in canvas_surfaces")));
            }
        }
    }
    if resident {
        for (site, node, name, _) in surfaces
            .iter()
            .copied()
            .filter(|(_, _, name, _)| drawers.contains_key(name))
        {
            if let Err(error) = check_canvas_colour(plan, node, site, name) {
                refusals.push((site, error.to_string()));
            }
        }
        if let Some(diagnostic) = fallback.filter(|_| !selected.is_empty()) {
            for (site, _, name, _) in surfaces
                .into_iter()
                .filter(|(_, _, name, _)| !drawers.contains_key(name))
            {
                eprintln!("UIKit plan node {site}, GPU surface `{name}`: {diagnostic}");
            }
        }
    }
    if !selected.is_empty() {
        for (site, node) in plan.nodes.iter().enumerate() {
            for b in node
                .bindings
                .iter()
                .map(|id| plan.binding(id))
                .filter(|b| b.kind == exact_plan::BindingKind::Style)
            {
                if let Some(
                    id @ (exact_schema::StyleId::Rotate | exact_schema::StyleId::LayoutTransition),
                ) = exact_schema::StyleId::from_bit(b.id.into())
                {
                    refusals.push((
                        site,
                        format!(
                            "The UIKit canvas drawer cannot present {} on plan node {site}",
                            id.name()
                        ),
                    ));
                }
            }
        }
    }
    Ok(CanvasSelection {
        drawers: selected,
        has_undrawn,
        refusals,
        single_refusal,
    })
}

fn check_canvas_colour(
    plan: &exact_plan::Plan,
    node: exact_plan::NodesRow,
    site: usize,
    name: &str,
) -> Result<()> {
    if let Some(binding) = node
        .bindings
        .iter()
        .map(|id| plan.binding(id))
        .find(|binding| {
            binding.kind == exact_plan::BindingKind::Prop
                && binding.id == exact_schema::PropId::ColorSpace as u16
        })
    {
        let colour = literal_string(plan, binding.expr).unwrap_or("computed");
        if colour != "srgb" {
            return Err(format!("UIKit cannot present Canvas plan node {site} (surface `{name}`): color-space `{colour}`; use `srgb`").into());
        }
    }
    Ok(())
}
